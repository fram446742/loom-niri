//! `loom-wallpaper`: per-workspace wallpaper scenes for niri.
//!
//! Scenes map workspace names (or `default`) to image paths. Two backends can
//! render them:
//!
//! - **native** (`native`): one `zwlr_layer_shell_v1` background surface per output, filled through
//!   `wl_shm` — no external wallpaper program needed.
//! - **command** (`command`): the original behaviour, an external command template (`swaybg`/`ssww`
//!   style) run per output, with `{image}`, `{workspace}` and `{output}` placeholders.
//!
//! `auto` (the default) uses the native backend when the compositor supports
//! it and degrades to the command template otherwise. `watch` follows niri's
//! event stream and reapplies on workspace focus changes; `apply` renders once.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};

use niri_ipc::{Event, Request, Response, Workspace};
use serde::{Deserialize, Serialize};

pub mod backend;
pub mod color;
pub mod geom;
pub mod hdr;
pub mod images;
pub mod native;
pub mod schedule;
pub mod video;

use geom::{Color, Fit};
use schedule::{Playlist, TimeRule, TransitionSpec};

pub const DEFAULT_COMMAND: &str = "swaybg -i {image}";

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
pub struct Scene {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(default)]
    pub wallpapers: BTreeMap<String, String>,
    /// How the image is fitted to each output (native backend; omitted when
    /// `cover`, the default).
    #[serde(default, skip_serializing_if = "Fit::is_cover")]
    pub fit: Fit,
    /// Colour painted behind the image (letterboxing, tiling) and on outputs
    /// with no image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<Color>,
    /// Cross-fade used by the native backend (command backends have their own
    /// flags; see the README).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<TransitionSpec>,
    /// Ordered/shuffled rotation used when the workspace has no exact image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist: Option<Playlist>,
    /// Rotations per target key (`workspace:<name>`, `output:<connector>`,
    /// `output:<connector>/workspace:<name>` or `default`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub playlists: BTreeMap<String, Playlist>,
    /// Day/night ranges; the first matching range wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub time_rules: Vec<TimeRule>,
    /// Pick a random scene image (stable for a five-minute slot).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub random: bool,
    /// Colour space, transfer, bit depth and alpha of native-backend
    /// buffers; omitted when it keeps the default sRGB/8-bit/opaque encoding.
    #[serde(default, skip_serializing_if = "color::ColorSpec::is_default")]
    pub color: color::ColorSpec,
    /// ICC source profile applied to native-backend image pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icc: Option<PathBuf>,
    /// Free-form metadata kept across import/export.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Store {
    /// Whether `apply`/`watch` paint anything at all. Missing in older files,
    /// where it means `true`.
    #[serde(
        default = "enabled_default",
        skip_serializing_if = "is_enabled_default"
    )]
    pub enabled: bool,
    /// Colour used on outputs with no image when a scene has no `backdrop`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
    #[serde(default)]
    pub scenes: BTreeMap<String, Scene>,
    /// Per-session scene selection, e.g. `work` -> `office`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub session_scenes: BTreeMap<String, String>,
}

fn enabled_default() -> bool {
    true
}

fn is_enabled_default(enabled: &bool) -> bool {
    *enabled
}

impl Default for Store {
    fn default() -> Self {
        Self {
            enabled: true,
            fallback: None,
            active: None,
            scenes: BTreeMap::new(),
            session_scenes: BTreeMap::new(),
        }
    }
}

pub fn state_path() -> PathBuf {
    loom_state::state_path("loom-wallpaper/scenes.json")
}

impl Store {
    pub fn load(path: &Path) -> std::io::Result<Self> {
        match std::fs::read(path) {
            // An empty file means "no scenes": it is what an editor leaves
            // behind after everything is removed.
            Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => Ok(Self::default()),
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, path)
    }

    pub fn active_scene(&self) -> Option<&Scene> {
        self.active
            .as_deref()
            .and_then(|name| self.scenes.get(name))
    }

    /// Scene selection for a babysitting session (`None` = the normal active
    /// scene). Unknown session names fall back to the active scene.
    pub fn scene_for_session(&self, session: Option<&str>) -> Option<&Scene> {
        session
            .and_then(|session| self.session_scenes.get(session))
            .and_then(|name| self.scenes.get(name))
            .or_else(|| self.active_scene())
    }

    /// Name of the scene selected for a session.
    pub fn scene_name_for_session(&self, session: Option<&str>) -> Option<&str> {
        session
            .and_then(|session| self.session_scenes.get(session))
            .map(String::as_str)
            .filter(|name| self.scenes.contains_key(*name))
            .or(self
                .active
                .as_deref()
                .filter(|name| self.scenes.contains_key(*name)))
    }

    /// Binds a session name to a scene.
    pub fn use_scene_for_session(&mut self, session: &str, scene: &str) -> Result<(), String> {
        if !self.scenes.contains_key(scene) {
            return Err(format!("unknown scene `{scene}`"));
        }
        self.session_scenes
            .insert(session.to_owned(), scene.to_owned());
        Ok(())
    }

    /// Exports one scene as a JSON document with its name.
    pub fn export_scene(&self, name: &str) -> Result<String, String> {
        let scene = self
            .scenes
            .get(name)
            .ok_or_else(|| format!("unknown scene `{name}`"))?;
        serde_json::to_string_pretty(&serde_json::json!({
            "name": name,
            "scene": scene,
        }))
        .map_err(|err| format!("cannot serialize scene: {err}"))
    }

    /// Imports a scene exported by [`Self::export_scene`] (or a bare scene
    /// object) under `name`, defaulting to the exported name.
    pub fn import_scene(&mut self, text: &str, name: Option<&str>) -> Result<String, String> {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|err| format!("invalid scene JSON: {err}"))?;
        let (exported_name, scene_value) = match value.get("scene") {
            Some(scene) => (
                value.get("name").and_then(serde_json::Value::as_str),
                scene.clone(),
            ),
            None => (None, value),
        };
        let name = name
            .map(str::to_owned)
            .or_else(|| exported_name.map(str::to_owned))
            .ok_or_else(|| "imported scene has no name; pass one explicitly".to_owned())?;
        let scene: Scene =
            serde_json::from_value(scene_value).map_err(|err| format!("invalid scene: {err}"))?;
        scene_validate(&scene)?;
        self.scenes.insert(name.clone(), scene);
        Ok(name)
    }
}

/// Resolves the image for a workspace: exact name, then scene default.
pub fn resolve<'a>(scene: &'a Scene, workspace: Option<&str>) -> Option<&'a String> {
    workspace
        .and_then(|workspace| scene.wallpapers.get(workspace))
        .or(scene.default.as_ref())
}

/// Colour painted behind images and on outputs with no image: the scene
/// `backdrop` wins, then the store-wide fallback (`None` = built-in colour).
pub fn backdrop_color(scene: &Scene, fallback: Option<Color>) -> Option<Color> {
    scene.backdrop.or(fallback)
}

/// Validates scene-specific extras (time ranges and playlist intervals).
pub fn scene_validate(scene: &Scene) -> Result<(), String> {
    for rule in &scene.time_rules {
        rule.validate()?;
    }
    if scene
        .wallpapers
        .values()
        .any(|image| image.trim().is_empty())
    {
        return Err("scene wallpaper image must not be empty".to_owned());
    }
    if let Some(default) = scene.default.as_deref()
        && default.trim().is_empty()
    {
        return Err("scene default image must not be empty".to_owned());
    }
    Ok(())
}

/// Local minute of day (0..1440) for a Unix timestamp.
pub fn local_minute_of_day(unix: i64) -> u32 {
    #[cfg(unix)]
    {
        let time = unix as libc::time_t;
        // SAFETY: `localtime_r` writes into a `tm` we own and does not retain
        // the pointer; only the hour/minute fields are read immediately.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&time, &mut tm).is_null() {
                return (unix.rem_euclid(86_400) / 60) as u32;
            }
            ((tm.tm_hour as u32) * 60 + tm.tm_min as u32) % 1440
        }
    }
    #[cfg(not(unix))]
    {
        (unix.rem_euclid(86_400) / 60) as u32
    }
}

/// Current Unix time and local minute of day.
pub fn local_now() -> (i64, u32) {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    (unix, local_minute_of_day(unix))
}

/// The most specific target key for a workspace/output pair.
///
/// `default` means everything; `workspace:<name>` and `output:<connector>`
/// narrow it to one workspace or monitor, and
/// `output:<connector>/workspace:<name>` to one workspace on one monitor.
pub fn target_key(workspace: Option<&str>, output: Option<&str>) -> Option<String> {
    // Empty names count as absent, matching `target_candidates`: otherwise a
    // key like `output:/workspace:` could be written that resolution never
    // looks up.
    let workspace = workspace.filter(|name| !name.is_empty());
    let output = output.filter(|name| !name.is_empty());
    match (workspace, output) {
        (Some(workspace), Some(output)) => Some(format!("output:{output}/workspace:{workspace}")),
        (Some(workspace), None) => Some(format!("workspace:{workspace}")),
        (None, Some(output)) => Some(format!("output:{output}")),
        (None, None) => Some("default".to_owned()),
    }
}

/// Target keys to try, most specific first.
///
/// A bare key means `workspace:<key>` for scenes written before target keys
/// existed. Empty workspace/output names count as absent.
fn target_candidates(workspace: Option<&str>, output: Option<&str>) -> Vec<String> {
    let workspace = workspace.filter(|name| !name.is_empty());
    let output = output.filter(|name| !name.is_empty());
    let mut candidates: Vec<String> = Vec::new();
    let mut push = |key: String| {
        if !candidates.contains(&key) {
            candidates.push(key);
        }
    };
    if let (Some(workspace), Some(output)) = (workspace, output) {
        push(format!("output:{output}/workspace:{workspace}"));
    }
    if let Some(workspace) = workspace {
        push(format!("workspace:{workspace}"));
        push(workspace.to_owned());
    }
    if let Some(output) = output {
        push(format!("output:{output}"));
    }
    push("default".to_owned());
    candidates
}

/// Resolves the image including time rules, playlists and random selection.
///
/// Priority: first matching time rule, then the most specific image target
/// (combined, workspace, output, `default`), the same priority for playlists,
/// the legacy scene playlist, a random scene image, and finally the scene
/// default. `now` is Unix seconds; the seed for a shuffled or random choice
/// comes from the same value, so redraws within one interval are stable.
pub fn resolve_at<'a>(
    scene: &'a Scene,
    workspace: Option<&str>,
    output: Option<&str>,
    minute_of_day: u32,
    now: u64,
) -> Option<&'a String> {
    if let Some(rule) = scene
        .time_rules
        .iter()
        .find(|rule| rule.matches(minute_of_day))
    {
        return Some(&rule.image);
    }
    let targets = target_candidates(workspace, output);
    if let Some(image) = targets
        .iter()
        .find_map(|target| scene.wallpapers.get(target))
    {
        return Some(image);
    }
    if let Some(image) = targets
        .iter()
        .filter_map(|target| scene.playlists.get(target))
        .find_map(|playlist| playlist.image_at(now, now / playlist.interval()))
    {
        return Some(image);
    }
    if let Some(image) = scene
        .playlist
        .as_ref()
        .and_then(|playlist| playlist.image_at(now, now / playlist.interval()))
    {
        return Some(image);
    }
    if scene.random {
        let candidates = scene_candidates(scene);
        let slot = now / 300;
        if let Some(index) = schedule::random_index(candidates.len(), slot)
            && let Some(image) = candidates.get(index)
            && let Some(image) = scene_image(scene, image)
        {
            return Some(image);
        }
    }
    scene.default.as_ref()
}

/// Finds the borrowed original of an image chosen from [`scene_candidates`].
fn scene_image<'a>(scene: &'a Scene, image: &str) -> Option<&'a String> {
    if let Some(image) = scene
        .playlist
        .as_ref()
        .and_then(|playlist| playlist.images.iter().find(|candidate| *candidate == image))
    {
        return Some(image);
    }
    if let Some(image) = scene
        .wallpapers
        .values()
        .find(|candidate| *candidate == image)
    {
        return Some(image);
    }
    scene
        .default
        .as_ref()
        .filter(|default| default.as_str() == image)
}

/// Every image a random scene can choose from (playlist first, then named
/// wallpapers and the default), deduplicated deterministically.
pub fn scene_candidates(scene: &Scene) -> Vec<String> {
    let mut candidates = Vec::new();
    let push_playlist = |playlist: &Playlist, candidates: &mut Vec<String>| {
        for image in &playlist.images {
            if !candidates.contains(image) {
                candidates.push(image.clone());
            }
        }
    };
    if let Some(playlist) = &scene.playlist {
        push_playlist(playlist, &mut candidates);
    }
    // Per-target playlists are images a random scene can show too.
    for playlist in scene.playlists.values() {
        push_playlist(playlist, &mut candidates);
    }
    for image in scene.wallpapers.values() {
        if !candidates.contains(image) {
            candidates.push(image.clone());
        }
    }
    if let Some(default) = &scene.default
        && !candidates.contains(default)
    {
        candidates.push(default.clone());
    }
    candidates
}

/// Session name from loom-session's hook environment or a session file.
///
/// `LOOM_SESSION_CONTEXT` is set by loom-session's restore hooks;
/// `LOOM_WALLPAPER_SESSION` overrides it, and
/// `LOOM_WALLPAPER_SESSION_FILE` can name a file whose first line is the
/// session (useful when pairing with an external session manager).
pub fn session_name() -> Option<String> {
    for name in ["LOOM_WALLPAPER_SESSION", "LOOM_SESSION_CONTEXT"] {
        if let Some(value) = std::env::var_os(name)
            && let Some(value) = value.to_str().map(str::trim).filter(|v| !v.is_empty())
        {
            return Some(value.to_owned());
        }
    }
    if let Some(path) = std::env::var_os("LOOM_WALLPAPER_SESSION_FILE") {
        return std::fs::read_to_string(path).ok().and_then(|text| {
            text.lines()
                .next()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
        });
    }
    None
}

pub fn command_template() -> String {
    std::env::var("LOOM_WALLPAPER_COMMAND").unwrap_or_else(|_| DEFAULT_COMMAND.to_owned())
}

pub fn render_command(template: &str, image: &str, workspace: &str, output: &str) -> String {
    template
        .replace("{image}", image)
        .replace("{workspace}", workspace)
        .replace("{output}", output)
}

fn spawn(command: &str) -> Result<Child, String> {
    Command::new("sh")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("cannot run wallpaper command: {err}"))
}

/// Stops a wallpaper process: gives short-lived commands a brief grace period
/// so a just-spawned command is not killed before it runs, then kills it.
fn stop_child(mut child: Child) {
    for _ in 0..10 {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Maps each output name to the name of the workspace currently active on it.
///
/// The native backend renders per output, so it needs the active workspace of
/// every output, not just the globally focused one. Unnamed workspaces and
/// outputs without a name are skipped; those outputs fall back to the scene
/// `default`.
pub fn active_workspaces(workspaces: &[Workspace]) -> BTreeMap<String, String> {
    workspaces
        .iter()
        .filter(|ws| ws.is_active)
        .filter_map(|ws| {
            Some((
                ws.output.clone()?,
                ws.name.clone().unwrap_or_else(|| "default".to_owned()),
            ))
        })
        .collect()
}

/// Resolves the image to show on every output given the active workspace map.
pub fn plan_for_outputs(
    scene: &Scene,
    active: &BTreeMap<String, String>,
) -> BTreeMap<String, Option<String>> {
    let (now, minute) = local_now();
    plan_for_outputs_at(scene, active, minute, now as u64)
}

/// Time-aware variant of [`plan_for_outputs`].
pub fn plan_for_outputs_at(
    scene: &Scene,
    active: &BTreeMap<String, String>,
    minute_of_day: u32,
    now: u64,
) -> BTreeMap<String, Option<String>> {
    active
        .iter()
        .map(|(output, workspace)| {
            (
                output.clone(),
                resolve_at(scene, Some(workspace), Some(output), minute_of_day, now).cloned(),
            )
        })
        .collect()
}

/// Queries niri once and resolves the image for every output. Used by
/// `--dry-run` (no compositor surface is created) and by the native backend's
/// startup message.
pub fn workspace_plan(
    socket: &Path,
    store: &Store,
) -> Result<BTreeMap<String, Option<String>>, String> {
    // A disabled store or missing active scene means "wallpaper off": no
    // images and no niri query.
    if !store.enabled {
        return Ok(BTreeMap::new());
    }
    let Some(scene) = store.active_scene() else {
        return Ok(BTreeMap::new());
    };
    let workspaces = match send(socket, Request::Workspaces)? {
        Response::Workspaces(workspaces) => workspaces,
        other => return Err(format!("unexpected niri response: {other:?}")),
    };
    Ok(plan_for_outputs(scene, &active_workspaces(&workspaces)))
}

#[derive(Debug, Default)]
pub struct Watcher {
    template: String,
    dry_run: bool,
    applied: HashMap<String, String>,
    children: HashMap<String, Child>,
}

impl Watcher {
    pub fn new(template: impl Into<String>, dry_run: bool) -> Self {
        Self {
            template: template.into(),
            dry_run,
            applied: HashMap::new(),
            children: HashMap::new(),
        }
    }

    pub fn apply(
        &mut self,
        scene: &Scene,
        workspace: Option<&str>,
        output: &str,
    ) -> Result<Option<String>, String> {
        let (now, minute) = local_now();
        let Some(image) = resolve_at(scene, workspace, Some(output), minute, now as u64) else {
            // The image may have just been removed from the store: stop the
            // old process instead of leaving it on screen.
            if let Some(child) = self.children.remove(output) {
                stop_child(child);
            }
            self.applied.remove(output);
            return Ok(None);
        };
        if self.applied.get(output) == Some(image) {
            return Ok(Some(image.clone()));
        }
        let workspace = workspace.unwrap_or("default");
        let command = render_command(&self.template, image, workspace, output);
        if !self.dry_run {
            if let Some(old) = self.children.remove(output) {
                stop_child(old);
            }
            let child = spawn(&command)?;
            self.children.insert(output.to_owned(), child);
        }
        self.applied.insert(output.to_owned(), image.clone());
        Ok(Some(image.clone()))
    }

    pub fn finish(&mut self) {
        for (_, child) in self.children.drain() {
            stop_child(child);
        }
        // A disabled daemon that is re-enabled must repaint even when the
        // image did not change.
        self.applied.clear();
    }
}

pub(crate) fn send(socket: &Path, request: Request) -> Result<Response, String> {
    use niri_ipc::socket::Socket;
    let mut socket =
        Socket::connect_to(socket).map_err(|err| format!("cannot connect to niri IPC: {err}"))?;
    let reply = socket
        .send(request)
        .map_err(|err| format!("niri IPC error: {err}"))?;
    reply.map_err(|err| format!("niri returned an error: {err}"))
}

/// Applies the active scene once to the currently focused workspace.
pub fn apply_once(socket: &Path, store: &Store, dry_run: bool) -> Result<Option<String>, String> {
    if !store.enabled {
        return Ok(None);
    }
    let Some(scene) = store.active_scene() else {
        return Ok(None);
    };
    let workspaces = match send(socket, Request::Workspaces)? {
        Response::Workspaces(workspaces) => workspaces,
        other => return Err(format!("unexpected niri response: {other:?}")),
    };
    let focused = workspaces
        .iter()
        .find(|ws| ws.is_focused)
        .ok_or_else(|| "no focused workspace".to_owned())?;
    let mut watcher = Watcher::new(command_template(), dry_run);
    let result = watcher.apply(
        scene,
        focused.name.as_deref(),
        focused.output.as_deref().unwrap_or(""),
    );
    // Deliberately no `finish()`: `apply` is fire-and-forget for the command
    // backend, so a long-lived `swaybg` must outlive this process. Dropping the
    // `Child` handles does not kill the processes.
    result
}

/// How often `watch` re-reads the state file while waiting for events.
const WATCH_RELOAD: std::time::Duration = std::time::Duration::from_secs(1);

enum WatchEvent {
    Focused {
        workspace: Option<String>,
        output: String,
    },
    Closed,
    Failed(String),
}

/// Follows niri's event stream on a thread and reports the focused workspace.
fn spawn_watch_thread(socket: PathBuf, sender: mpsc::Sender<WatchEvent>) {
    use niri_ipc::socket::Socket;
    std::thread::spawn(move || {
        let mut stream = match Socket::connect_to(&socket) {
            Ok(stream) => stream,
            Err(err) => {
                let _ = sender.send(WatchEvent::Failed(format!(
                    "cannot connect to niri IPC: {err}"
                )));
                return;
            }
        };
        match stream.send(Request::EventStream) {
            Ok(Ok(Response::Handled)) => (),
            Ok(Ok(other)) => {
                let _ = sender.send(WatchEvent::Failed(format!(
                    "unexpected niri response: {other:?}"
                )));
                return;
            }
            Ok(Err(message)) => {
                let _ = sender.send(WatchEvent::Failed(message));
                return;
            }
            Err(err) => {
                let _ = sender.send(WatchEvent::Failed(format!("niri IPC error: {err}")));
                return;
            }
        }
        let mut read_event = stream.read_events();
        loop {
            match read_event() {
                Ok(Event::WorkspacesChanged { workspaces }) => {
                    if let Some(ws) = workspaces.iter().find(|ws| ws.is_focused)
                        && sender
                            .send(WatchEvent::Focused {
                                workspace: ws.name.clone(),
                                output: ws.output.clone().unwrap_or_default(),
                            })
                            .is_err()
                    {
                        return;
                    }
                }
                Ok(Event::WorkspaceActivated { id, focused: true }) => {
                    if let Ok(Response::Workspaces(workspaces)) = send(&socket, Request::Workspaces)
                        && let Some(ws) = workspaces.iter().find(|ws| ws.id == id)
                        && sender
                            .send(WatchEvent::Focused {
                                workspace: ws.name.clone(),
                                output: ws.output.clone().unwrap_or_default(),
                            })
                            .is_err()
                    {
                        return;
                    }
                }
                Ok(_) => {}
                Err(err)
                    if err.kind() == std::io::ErrorKind::UnexpectedEof
                        || err.kind() == std::io::ErrorKind::ConnectionReset =>
                {
                    let _ = sender.send(WatchEvent::Closed);
                    return;
                }
                Err(err) => {
                    let _ = sender.send(WatchEvent::Failed(format!("event stream: {err}")));
                    return;
                }
            }
        }
    });
}

/// Watches the niri event stream, reapplying on focus changes.
///
/// `state` is re-read every second, so `loom-wallpaper enable`/`disable` and
/// scene edits take effect without restarting the daemon. While disabled the
/// process stays alive, spawns nothing and keeps no wallpaper command running.
pub fn watch(
    socket_path: &Path,
    state: &Path,
    session: Option<&str>,
    template: &str,
    dry_run: bool,
) -> Result<usize, String> {
    let mut store = Store::load(state).map_err(|err| format!("cannot load state: {err}"))?;
    let mut watcher = Watcher::new(template, dry_run);
    let mut applied = 0;
    let mut reader: Option<mpsc::Receiver<WatchEvent>> = None;
    let mut focus: Option<(Option<String>, String)> = None;
    let mut was_enabled = store.enabled && store.scene_for_session(session).is_some();
    loop {
        let scene = if store.enabled {
            store.scene_for_session(session)
        } else {
            None
        };
        let Some(scene) = scene else {
            // Disabled: stop any wallpaper command, keep the process alive and
            // poll the store for re-enabling.
            watcher.finish();
            match reader
                .as_ref()
                .map(|reader| reader.recv_timeout(WATCH_RELOAD))
            {
                Some(Ok(WatchEvent::Focused { workspace, output })) => {
                    focus = Some((workspace, output));
                }
                Some(Ok(WatchEvent::Failed(err))) => {
                    // niri may be restarting: drop the reader and keep polling
                    // the store so a re-enabled scene can reconnect.
                    eprintln!("loom-wallpaper: {err}; retrying while suspended");
                    reader = None;
                }
                Some(Ok(WatchEvent::Closed)) | Some(Err(RecvTimeoutError::Disconnected)) => {
                    reader = None;
                }
                Some(Err(RecvTimeoutError::Timeout)) => {}
                None => std::thread::sleep(WATCH_RELOAD),
            }
            // Keep the last good store: a half-written file must not kill the
            // daemon while it is suspended.
            if let Ok(next) = Store::load(state) {
                store = next;
            }
            if store.enabled && store.scene_for_session(session).is_some() {
                was_enabled = false;
            }
            continue;
        };
        if reader.is_none() {
            if !was_enabled {
                // Re-enabled while niri was quiet: resolve the focus once.
                if let Ok(Response::Workspaces(workspaces)) = send(socket_path, Request::Workspaces)
                    && let Some(ws) = workspaces.iter().find(|ws| ws.is_focused)
                {
                    focus = Some((ws.name.clone(), ws.output.clone().unwrap_or_default()));
                }
            }
            let (sender, receiver) = mpsc::channel();
            spawn_watch_thread(socket_path.to_path_buf(), sender);
            reader = Some(receiver);
            was_enabled = true;
        }
        if let Some((workspace, output)) = &focus
            && watcher
                .apply(scene, workspace.as_deref(), output)
                .map_err(|err| format!("event stream: {err}"))?
                .is_some()
        {
            applied += 1;
        }
        match reader
            .as_ref()
            .expect("watch reader")
            .recv_timeout(WATCH_RELOAD)
        {
            Ok(WatchEvent::Focused { workspace, output }) => {
                focus = Some((workspace, output));
            }
            Ok(WatchEvent::Closed) => break,
            Ok(WatchEvent::Failed(err)) => {
                // niri may be restarting: drop this reader and let the next
                // tick spawn a new one instead of exiting the daemon.
                eprintln!(
                    "loom-wallpaper: {err}; retrying in {}s",
                    WATCH_RELOAD.as_secs()
                );
                reader = None;
                std::thread::sleep(WATCH_RELOAD);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        // Re-read the store so edits and the enable switch apply live. A
        // malformed file keeps the previous scene, like the native backend.
        if let Ok(next) = Store::load(state)
            && (next.enabled != store.enabled
                || next.scene_for_session(session) != store.scene_for_session(session))
        {
            if !next.enabled || next.scene_for_session(session).is_none() {
                watcher.finish();
            }
            store = next;
        }
    }
    watcher.finish();
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use serde_json::json;

    use super::*;

    /// Waits until the file content matches `predicate` (commands run in
    /// detached processes, so completion is not synchronous).
    fn wait_for(path: &Path, predicate: impl Fn(&str) -> bool, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(text) = std::fs::read_to_string(path)
                && predicate(&text)
            {
                return;
            }
            if Instant::now() > deadline {
                panic!("timed out waiting for {what}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("loom-wallpaper-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn focused_workspace() -> serde_json::Value {
        json!({
            "id": 7,
            "idx": 1,
            "name": "main",
            "output": "eDP-1",
            "is_urgent": false,
            "is_active": true,
            "is_focused": true,
            "active_window_id": null,
            "is_hidden": false
        })
    }

    fn event_server(path: &PathBuf) -> std::thread::JoinHandle<()> {
        let listener = UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request: Request = serde_json::from_str(line.trim()).unwrap();
            assert!(matches!(request, Request::EventStream));
            let mut stream = stream;
            stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
            let event = json!({ "WorkspacesChanged": { "workspaces": [focused_workspace()] } });
            stream
                .write_all(serde_json::to_string(&event).unwrap().as_bytes())
                .unwrap();
            stream.write_all(b"\n").unwrap();
            stream.flush().unwrap();
        })
    }

    #[test]
    fn resolves_named_and_default_images() {
        let scene = Scene {
            default: Some("/default.png".to_owned()),
            wallpapers: BTreeMap::from([("main".to_owned(), "/main.png".to_owned())]),
            ..Scene::default()
        };
        assert_eq!(resolve(&scene, Some("main")).unwrap(), "/main.png");
        assert_eq!(resolve(&scene, Some("other")).unwrap(), "/default.png");
        assert_eq!(resolve(&scene, None).unwrap(), "/default.png");
        let empty = Scene::default();
        assert!(resolve(&empty, Some("main")).is_none());
    }

    #[test]
    fn empty_workspace_or_output_names_count_as_absent() {
        assert_eq!(target_key(Some(""), Some("")), Some("default".to_owned()));
        assert_eq!(
            target_key(Some("chat"), Some("")),
            Some("workspace:chat".to_owned())
        );
        assert_eq!(
            target_key(Some(""), Some("DP-1")),
            Some("output:DP-1".to_owned())
        );
        // The key written for empty names is one resolution actually tries.
        assert_eq!(target_candidates(Some(""), Some("")), ["default"]);
    }

    #[test]
    fn resolution_prefers_the_most_specific_target() {
        let mut scene = Scene::default();
        scene
            .wallpapers
            .insert("default".into(), "/default.png".into());
        scene
            .wallpapers
            .insert("output:DP-1".into(), "/dp1.png".into());
        scene
            .wallpapers
            .insert("workspace:chat".into(), "/chat.png".into());
        scene
            .wallpapers
            .insert("output:DP-1/workspace:chat".into(), "/chat-dp1.png".into());
        assert_eq!(
            resolve_at(&scene, Some("chat"), Some("DP-1"), 0, 0).unwrap(),
            "/chat-dp1.png"
        );
        assert_eq!(
            resolve_at(&scene, Some("chat"), Some("HDMI-1"), 0, 0).unwrap(),
            "/chat.png"
        );
        assert_eq!(
            resolve_at(&scene, Some("web"), Some("DP-1"), 0, 0).unwrap(),
            "/dp1.png"
        );
        assert_eq!(
            resolve_at(&scene, Some("web"), Some("HDMI-1"), 0, 0).unwrap(),
            "/default.png"
        );
    }

    #[test]
    fn an_image_target_beats_a_playlist_at_the_same_target() {
        let mut scene = Scene::default();
        scene.playlists.insert(
            "workspace:chat".into(),
            Playlist {
                images: vec!["/play.png".into()],
                interval_secs: 10,
                shuffle: false,
            },
        );
        scene
            .wallpapers
            .insert("workspace:chat".into(), "/image.png".into());
        assert_eq!(
            resolve_at(&scene, Some("chat"), Some("DP-1"), 0, 0).unwrap(),
            "/image.png",
            "a target image must win over a playlist of the same target"
        );

        scene.wallpapers.remove("workspace:chat");
        assert_eq!(
            resolve_at(&scene, Some("chat"), Some("DP-1"), 0, 0).unwrap(),
            "/play.png",
            "without the image the same target's playlist applies"
        );
    }

    #[test]
    fn legacy_scene_playlist_is_the_last_fallback() {
        let mut scene = Scene {
            playlist: Some(Playlist {
                images: vec!["/p1.png".into()],
                interval_secs: 10,
                shuffle: false,
            }),
            ..Scene::default()
        };
        assert_eq!(
            resolve_at(&scene, Some("chat"), Some("DP-1"), 0, 0).unwrap(),
            "/p1.png"
        );
        scene.playlists.insert(
            "workspace:chat".into(),
            Playlist {
                images: vec!["/p2.png".into()],
                interval_secs: 10,
                shuffle: false,
            },
        );
        assert_eq!(
            resolve_at(&scene, Some("chat"), Some("DP-1"), 0, 0).unwrap(),
            "/p2.png"
        );
    }

    #[test]
    fn random_scene_candidates_include_per_target_playlists() {
        let mut scene = Scene {
            random: true,
            ..Scene::default()
        };
        scene.playlists.insert(
            "workspace:chat".into(),
            Playlist {
                images: vec!["/target.png".into()],
                ..Playlist::default()
            },
        );
        assert_eq!(scene_candidates(&scene), ["/target.png"]);
    }

    #[test]
    fn serialises_without_the_new_map_when_empty() {
        let json = serde_json::to_string(&Scene::default()).unwrap();
        assert!(!json.contains("playlists"));
    }

    #[test]
    fn renders_all_placeholders() {
        assert_eq!(
            render_command(
                "swaybg -i {image} --output {output} --workspace {workspace}",
                "/img.png",
                "main",
                "eDP-1"
            ),
            "swaybg -i /img.png --output eDP-1 --workspace main"
        );
    }

    #[test]
    fn store_round_trips() {
        let path = temp_dir("store").join("scenes.json");
        let mut store = Store::default();
        let mut scene = Scene::default();
        scene
            .wallpapers
            .insert("main".to_owned(), "/main.png".to_owned());
        store.scenes.insert("work".to_owned(), scene);
        store.active = Some("work".to_owned());
        store.save(&path).unwrap();

        let reloaded = Store::load(&path).unwrap();
        assert_eq!(reloaded.active.as_deref(), Some("work"));
        assert_eq!(
            reloaded.active_scene().unwrap().wallpapers["main"],
            "/main.png"
        );
    }

    #[test]
    fn old_scenes_json_loads_with_default_fit_and_backdrop() {
        let dir = temp_dir("oldschema");
        let path = dir.join("scenes.json");
        std::fs::write(
            &path,
            br#"{"active":"work","scenes":{"work":{"default":"/old.png","wallpapers":{"main":"/main.png"}}},"session_scenes":{"game":"work"}}"#,
        )
        .unwrap();
        let store = Store::load(&path).unwrap();
        let scene = &store.scenes["work"];
        assert_eq!(scene.fit, crate::geom::Fit::Cover);
        assert!(scene.backdrop.is_none());
        assert_eq!(scene.default.as_deref(), Some("/old.png"));
        // Saving an untouched old scene keeps its shape: cover/None are omitted.
        store.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("\"fit\""), "{text}");
        assert!(!text.contains("\"backdrop\""), "{text}");
        assert_eq!(Store::load(&path).unwrap().scenes["work"], *scene);
    }

    #[test]
    fn scene_export_round_trips_fit_and_backdrop() {
        use crate::geom::{Color, Fit};
        let mut store = Store::default();
        let scene = Scene {
            fit: Fit::Contain,
            backdrop: Some(Color::new(0x11, 0x22, 0x33, 0x80)),
            ..Scene::default()
        };
        store.scenes.insert("work".to_owned(), scene.clone());
        let exported = store.export_scene("work").unwrap();
        assert!(exported.contains("\"fit\": \"contain\""), "{exported}");
        assert!(exported.contains("\"#11223380\""), "{exported}");

        let mut other = Store::default();
        other.import_scene(&exported, None).unwrap();
        assert_eq!(other.scenes["work"], scene);
    }

    #[test]
    fn watcher_applies_images_and_dry_run_spawns_nothing() {
        let dir = temp_dir("watcher");
        let log = dir.join("log");
        let template = format!("printf '%s\\n' {{image}} >> {}", log.display());
        let scene = Scene {
            default: None,
            wallpapers: BTreeMap::from([
                ("main".to_owned(), "/a.png".to_owned()),
                ("web".to_owned(), "/b.png".to_owned()),
            ]),
            ..Scene::default()
        };

        let mut dry = Watcher::new(&template, true);
        assert_eq!(
            dry.apply(&scene, Some("main"), "eDP-1").unwrap(),
            Some("/a.png".to_owned())
        );
        dry.finish();
        assert!(!log.exists());

        // Different outputs keep independent processes; the same output would
        // replace the previous wallpaper (covered by `replaces_same_output`).
        let mut watcher = Watcher::new(&template, false);
        watcher.apply(&scene, Some("main"), "eDP-1").unwrap();
        watcher.apply(&scene, Some("web"), "HDMI-1").unwrap();
        wait_for(&log, |text| text.lines().count() == 2, "both images");
        watcher.finish();
        // Both detached commands run concurrently, so their appends can land in
        // either order; each image must appear exactly once.
        let mut lines: Vec<_> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        lines.sort();
        assert_eq!(lines, ["/a.png", "/b.png"]);
    }

    #[test]
    fn watcher_replaces_previous_process_on_same_output() {
        let dir = temp_dir("replace");
        let log = dir.join("log");
        let pids = dir.join("pids");
        let template = format!(
            "printf '%s\\n' {{image}} >> {}; printf '%s\\n' $$ >> {}; sleep 0.2",
            log.display(),
            pids.display()
        );
        let scene = Scene {
            default: None,
            wallpapers: BTreeMap::from([
                ("main".to_owned(), "/a.png".to_owned()),
                ("web".to_owned(), "/b.png".to_owned()),
            ]),
            ..Scene::default()
        };
        let mut watcher = Watcher::new(&template, false);
        watcher.apply(&scene, Some("main"), "eDP-1").unwrap();
        watcher.apply(&scene, Some("web"), "eDP-1").unwrap();
        // The second apply must have killed the first process: only the second
        // image is current for the output.
        assert_eq!(watcher.applied["eDP-1"], "/b.png");
        assert_eq!(watcher.children.len(), 1);
        wait_for(&log, |text| text.lines().count() == 2, "replaced images");
        watcher.finish();
        let lines = std::fs::read_to_string(&log).unwrap();
        assert_eq!(lines.lines().count(), 2);
        assert!(lines.ends_with("/b.png\n"));
    }

    #[test]
    fn watcher_stops_previous_process_when_image_disappears() {
        let dir = temp_dir("unresolved");
        let log = dir.join("log");
        let template = format!("printf '%s\\n' {{image}} >> {}; sleep 0.2", log.display());
        let scene = Scene {
            default: Some("/a.png".to_owned()),
            ..Scene::default()
        };
        let mut watcher = Watcher::new(&template, false);
        assert_eq!(
            watcher.apply(&scene, Some("main"), "eDP-1").unwrap(),
            Some("/a.png".to_owned())
        );
        wait_for(&log, |text| text.contains("/a.png"), "initial image");

        // The image was removed from the store while the daemon was running.
        let empty = Scene::default();
        assert_eq!(watcher.apply(&empty, Some("main"), "eDP-1").unwrap(), None);
        assert!(watcher.children.is_empty());
        assert!(!watcher.applied.contains_key("eDP-1"));
        watcher.finish();
    }

    #[test]
    fn watch_stream_applies_focused_workspace() {
        let dir = temp_dir("watch");
        let log = dir.join("log");
        let socket = dir.join("niri.sock");
        let server = event_server(&socket);
        let template = format!("printf '%s' {{image}} >> {}", log.display());
        let store = Store {
            active: Some("work".to_owned()),
            scenes: BTreeMap::from([(
                "work".to_owned(),
                Scene {
                    default: None,
                    wallpapers: BTreeMap::from([("main".to_owned(), "/main.png".to_owned())]),
                    ..Scene::default()
                },
            )]),
            ..Store::default()
        };

        let applied = {
            let state = dir.join("scenes.json");
            store.save(&state).unwrap();
            watch(&socket, &state, None, &template, false).unwrap()
        };
        assert_eq!(applied, 1);
        server.join().unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "/main.png");
    }

    #[test]
    fn apply_once_queries_focused_workspace() {
        let dir = temp_dir("once");
        let socket = dir.join("niri.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request: Request = serde_json::from_str(line.trim()).unwrap();
            assert!(matches!(request, Request::Workspaces));
            let response = json!({ "Ok": { "Workspaces": [focused_workspace()] } });
            let mut stream = stream;
            stream
                .write_all(serde_json::to_string(&response).unwrap().as_bytes())
                .unwrap();
            stream.write_all(b"\n").unwrap();
            stream.flush().unwrap();
        });
        let store = Store {
            active: Some("work".to_owned()),
            scenes: BTreeMap::from([(
                "work".to_owned(),
                Scene {
                    default: Some("/default.png".to_owned()),
                    wallpapers: BTreeMap::new(),
                    ..Scene::default()
                },
            )]),
            ..Store::default()
        };
        // Dry run: verifies the IPC query + resolution without spawning a
        // wallpaper process (spawning is covered by the watcher test).
        let image = apply_once(&socket, &store, true).unwrap();
        server.join().unwrap();
        assert_eq!(image.as_deref(), Some("/default.png"));
    }

    #[test]
    fn command_executable_bit_is_preserved() {
        // Sanity check for the fake-command helpers: a script must be executable.
        let dir = temp_dir("exec");
        let script = dir.join("cmd");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let meta = std::fs::metadata(&script).unwrap();
        assert_eq!(meta.permissions().mode() & 0o111, 0o111);
    }

    fn workspace(id: u64, name: Option<&str>, output: Option<&str>, active: bool) -> Workspace {
        Workspace {
            id,
            idx: id as u8,
            name: name.map(str::to_owned),
            output: output.map(str::to_owned),
            is_urgent: false,
            is_active: active,
            is_focused: false,
            active_window_id: None,
            is_hidden: false,
        }
    }

    #[test]
    fn active_workspaces_maps_every_output() {
        let workspaces = vec![
            workspace(1, Some("main"), Some("eDP-1"), true),
            workspace(2, Some("web"), Some("eDP-1"), false),
            workspace(3, Some("scratch"), Some("HDMI-1"), true),
            workspace(4, None, Some("DP-1"), true),
            workspace(5, Some("ghost"), None, true),
        ];
        let active = active_workspaces(&workspaces);
        assert_eq!(active.len(), 3);
        assert_eq!(active["eDP-1"], "main");
        assert_eq!(active["HDMI-1"], "scratch");
        assert_eq!(active["DP-1"], "default");
        assert!(!active.contains_key(""));
    }

    #[test]
    fn plan_for_outputs_resolves_each_active_workspace() {
        let scene = Scene {
            default: Some("/default.png".to_owned()),
            wallpapers: BTreeMap::from([
                ("main".to_owned(), "/main.png".to_owned()),
                ("web".to_owned(), "/web.png".to_owned()),
            ]),
            ..Scene::default()
        };
        let active = BTreeMap::from([
            ("eDP-1".to_owned(), "main".to_owned()),
            ("HDMI-1".to_owned(), "games".to_owned()),
        ]);
        let plan = plan_for_outputs(&scene, &active);
        assert_eq!(plan["eDP-1"].as_deref(), Some("/main.png"));
        assert_eq!(plan["HDMI-1"].as_deref(), Some("/default.png"));

        let empty = Scene::default();
        let plan = plan_for_outputs(&empty, &active);
        assert!(plan["eDP-1"].is_none());
    }

    #[test]
    fn scene_parses_partial_json_and_rejects_bad_values() {
        let scene: Scene = serde_json::from_str(r#"{"wallpapers":{"main":"/m.png"}}"#).unwrap();
        assert_eq!(scene.wallpapers["main"], "/m.png");
        assert!(scene.default.is_none());
        assert!(
            serde_json::from_str::<Scene>("{}")
                .unwrap()
                .wallpapers
                .is_empty()
        );
        assert!(serde_json::from_str::<Scene>(r#"{"wallpapers":{"main":7}}"#).is_err());
    }

    #[test]
    fn store_load_reports_malformed_json() {
        let dir = temp_dir("badjson");
        let path = dir.join("scenes.json");
        std::fs::write(&path, b"{not json").unwrap();
        let err = Store::load(&path).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        // A missing file is an empty store, not an error.
        let missing = Store::load(&dir.join("absent.json")).unwrap();
        assert!(missing.scenes.is_empty());
    }

    #[test]
    fn store_load_treats_an_empty_file_as_no_scenes() {
        let dir = temp_dir("emptystore");
        for (name, bytes) in [("blank", ""), ("whitespace", " \n\t\n")] {
            let path = dir.join(format!("{name}.json"));
            std::fs::write(&path, bytes).unwrap();
            let store = Store::load(&path).unwrap();
            assert!(store.scenes.is_empty(), "{name}");
            assert!(store.active.is_none(), "{name}");
        }
    }

    #[test]
    fn disabled_store_plans_and_applies_nothing() {
        // A missing/disabled active scene must not need a compositor socket.
        let socket = Path::new("/nonexistent/loom-wallpaper.sock");
        let store = Store::default();
        assert!(workspace_plan(socket, &store).unwrap().is_empty());
        assert_eq!(apply_once(socket, &store, true).unwrap(), None);

        // The daemon-level switch gates a configured scene too.
        let mut suspended = Store {
            active: Some("work".to_owned()),
            ..Store::default()
        };
        suspended.scenes.insert(
            "work".to_owned(),
            Scene {
                default: Some("/a.png".to_owned()),
                ..Scene::default()
            },
        );
        suspended.enabled = false;
        assert!(workspace_plan(socket, &suspended).unwrap().is_empty());
        assert_eq!(apply_once(socket, &suspended, true).unwrap(), None);

        // The historical `"active": "none"` sentinel disables the wallpaper too.
        let none: Store = serde_json::from_str(r#"{"active": "none"}"#).unwrap();
        assert_eq!(none.scene_name_for_session(None), None);
        assert!(workspace_plan(socket, &none).unwrap().is_empty());
    }

    #[test]
    fn store_toggle_fields_default_and_round_trip() {
        let dir = temp_dir("toggle");
        let path = dir.join("scenes.json");
        std::fs::write(
            &path,
            br#"{"active":"work","scenes":{"work":{"default":"/a.png"}}}"#,
        )
        .unwrap();
        let mut store = Store::load(&path).unwrap();
        assert!(store.enabled, "missing enabled defaults to true");
        assert!(store.fallback.is_none());

        // Saving an untouched old file keeps the historical shape.
        store.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("\"enabled\""), "{text}");
        assert!(!text.contains("\"fallback\""), "{text}");

        store.enabled = false;
        store.fallback = Some(Color::new(0x10, 0x20, 0x30, 0xFF));
        store.save(&path).unwrap();
        let reloaded = Store::load(&path).unwrap();
        assert!(!reloaded.enabled);
        assert_eq!(reloaded.fallback, store.fallback);
    }

    #[test]
    fn backdrop_wins_over_the_store_fallback() {
        let scene = Scene {
            backdrop: Some(Color::new(1, 2, 3, 0xFF)),
            ..Scene::default()
        };
        assert_eq!(
            backdrop_color(&scene, Some(Color::new(9, 9, 9, 0xFF))),
            Some(Color::new(1, 2, 3, 0xFF))
        );
        let plain = Scene::default();
        assert_eq!(
            backdrop_color(&plain, Some(Color::new(9, 9, 9, 0xFF))),
            Some(Color::new(9, 9, 9, 0xFF))
        );
        assert_eq!(backdrop_color(&plain, None), None);
    }

    #[test]
    fn workspace_plan_resolves_every_output_from_niri() {
        let dir = temp_dir("plan");
        let socket = dir.join("niri.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request: Request = serde_json::from_str(line.trim()).unwrap();
            assert!(matches!(request, Request::Workspaces));
            let response = json!({ "Ok": { "Workspaces": [
                focused_workspace(),
                {
                    "id": 8,
                    "idx": 1,
                    "name": "web",
                    "output": "HDMI-1",
                    "is_urgent": false,
                    "is_active": true,
                    "is_focused": false,
                    "active_window_id": null,
                    "is_hidden": false
                }
            ] } });
            let mut stream = stream;
            stream
                .write_all(serde_json::to_string(&response).unwrap().as_bytes())
                .unwrap();
            stream.write_all(b"\n").unwrap();
            stream.flush().unwrap();
        });
        let store = Store {
            active: Some("work".to_owned()),
            scenes: BTreeMap::from([(
                "work".to_owned(),
                Scene {
                    default: Some("/default.png".to_owned()),
                    wallpapers: BTreeMap::from([("main".to_owned(), "/main.png".to_owned())]),
                    ..Scene::default()
                },
            )]),
            ..Store::default()
        };
        let plan = workspace_plan(&socket, &store).unwrap();
        server.join().unwrap();
        assert_eq!(plan["eDP-1"].as_deref(), Some("/main.png"));
        assert_eq!(plan["HDMI-1"].as_deref(), Some("/default.png"));
    }

    #[test]
    fn time_rules_take_precedence_over_workspace_images() {
        let scene = Scene {
            default: Some("/default.png".to_owned()),
            wallpapers: BTreeMap::from([("main".to_owned(), "/main.png".to_owned())]),
            time_rules: vec![
                TimeRule {
                    start: "07:00".to_owned(),
                    end: "19:00".to_owned(),
                    image: "/day.png".to_owned(),
                },
                TimeRule {
                    start: "19:00".to_owned(),
                    end: "07:00".to_owned(),
                    image: "/night.png".to_owned(),
                },
            ],
            ..Scene::default()
        };
        assert_eq!(
            resolve_at(&scene, Some("main"), None, 12 * 60, 100).map(String::as_str),
            Some("/day.png")
        );
        assert_eq!(
            resolve_at(&scene, Some("main"), None, 23 * 60, 100).map(String::as_str),
            Some("/night.png")
        );
        // Outside a matching rule the workspace wins.
        let without_rules = Scene {
            time_rules: Vec::new(),
            ..scene
        };
        assert_eq!(
            resolve_at(&without_rules, Some("main"), None, 12 * 60, 100).map(String::as_str),
            Some("/main.png")
        );
    }

    #[test]
    fn playlist_rotates_and_random_selection_is_stable() {
        let mut scene = Scene {
            default: Some("/default.png".to_owned()),
            playlist: Some(Playlist {
                images: vec!["/a.png".to_owned(), "/b.png".to_owned()],
                interval_secs: 10,
                shuffle: false,
            }),
            ..Scene::default()
        };
        assert_eq!(
            resolve_at(&scene, None, None, 0, 0).map(String::as_str),
            Some("/a.png")
        );
        assert_eq!(
            resolve_at(&scene, None, None, 0, 10).map(String::as_str),
            Some("/b.png")
        );

        scene.playlist = None;
        scene.random = true;
        scene
            .wallpapers
            .insert("other".to_owned(), "/c.png".to_owned());
        let first = resolve_at(&scene, None, None, 0, 100).unwrap().clone();
        let same_slot = resolve_at(&scene, None, None, 0, 199).unwrap().clone();
        assert_eq!(first, same_slot);
        let mut seen = std::collections::BTreeSet::new();
        for slot in 0..12 {
            seen.insert(
                resolve_at(&scene, None, None, 0, slot * 300)
                    .unwrap()
                    .clone(),
            );
        }
        assert!(seen.len() > 1);
        assert!(scene_candidates(&scene).contains(&"/c.png".to_owned()));
    }

    #[test]
    fn shuffled_playlist_is_stable_within_an_interval() {
        let scene = Scene {
            playlist: Some(Playlist {
                images: vec![
                    "/a.png".to_owned(),
                    "/b.png".to_owned(),
                    "/c.png".to_owned(),
                ],
                interval_secs: 60,
                shuffle: true,
            }),
            ..Scene::default()
        };
        let first = resolve_at(&scene, None, None, 0, 0).unwrap().clone();
        for now in 1..60 {
            assert_eq!(
                resolve_at(&scene, None, None, 0, now).unwrap(),
                &first,
                "shuffled playlist changed at t={now}"
            );
        }
    }

    #[test]
    fn dropping_the_watcher_leaves_the_command_running() {
        // `apply_once` drops its `Watcher` without `finish()`: a long-lived
        // `swaybg`-style command must survive the CLI exiting.
        let dir = temp_dir("detach");
        let pid_file = dir.join("pid");
        let template = format!("printf '%s' $$ > {}; sleep 5", pid_file.display());
        let scene = Scene {
            default: Some("/a.png".to_owned()),
            ..Scene::default()
        };
        let mut watcher = Watcher::new(&template, false);
        assert!(
            watcher
                .apply(&scene, Some("main"), "eDP-1")
                .unwrap()
                .is_some()
        );
        wait_for(&pid_file, |text| !text.trim().is_empty(), "command pid");
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        drop(watcher);
        std::thread::sleep(Duration::from_millis(100));
        // SAFETY: signal 0 only checks whether the pid exists.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        if alive {
            // SAFETY: the test's own short-lived command.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert!(alive, "dropping the watcher killed the command");
    }

    #[test]
    fn session_scenes_select_a_named_scene() {
        let mut store = Store {
            active: Some("default".to_owned()),
            scenes: BTreeMap::from([
                ("default".to_owned(), Scene::default()),
                (
                    "office".to_owned(),
                    Scene {
                        default: Some("/office.png".to_owned()),
                        ..Scene::default()
                    },
                ),
            ]),
            ..Store::default()
        };
        assert_eq!(store.scene_name_for_session(None), Some("default"));
        store.use_scene_for_session("work", "office").unwrap();
        assert_eq!(store.scene_name_for_session(Some("work")), Some("office"));
        assert_eq!(
            store
                .scene_for_session(Some("work"))
                .and_then(|scene| scene.default.as_deref()),
            Some("/office.png")
        );
        // Unknown sessions fall back to the active scene.
        assert_eq!(
            store.scene_name_for_session(Some("missing")),
            Some("default")
        );
        assert!(store.use_scene_for_session("work", "missing").is_err());
    }

    #[test]
    fn scenes_export_and_import_with_metadata() {
        let mut store = Store::default();
        let scene = Scene {
            default: Some("/a.png".to_owned()),
            metadata: BTreeMap::from([("author".to_owned(), "me".to_owned())]),
            transition: Some(TransitionSpec {
                duration_ms: 250,
                easing: schedule::Easing::Out,
            }),
            ..Scene::default()
        };
        store.scenes.insert("work".to_owned(), scene.clone());
        let exported = store.export_scene("work").unwrap();
        assert!(exported.contains("\"name\": \"work\""), "{exported}");
        assert!(exported.contains("author"), "{exported}");

        let mut other = Store::default();
        let name = other.import_scene(&exported, None).unwrap();
        assert_eq!(name, "work");
        assert_eq!(other.scenes["work"], scene);
        let renamed = other.import_scene(&exported, Some("copy")).unwrap();
        assert_eq!(renamed, "copy");
        assert_eq!(other.scenes["copy"].metadata["author"], "me");
        assert!(other.import_scene("{}", None).is_err());
        assert!(other.import_scene("not json", None).is_err());
        assert!(store.export_scene("missing").is_err());
    }

    #[test]
    fn scene_validation_reports_bad_time_rules_and_empty_images() {
        let scene = Scene {
            default: Some(String::new()),
            time_rules: vec![TimeRule {
                start: "99:99".to_owned(),
                end: "07:00".to_owned(),
                image: "/x".to_owned(),
            }],
            ..Scene::default()
        };
        let error = scene_validate(&scene).unwrap_err();
        assert!(error.contains("HH:MM"), "{error}");
        let empty = Scene {
            time_rules: Vec::new(),
            ..scene
        };
        assert!(scene_validate(&empty).is_err());
    }

    #[test]
    fn local_minute_of_day_is_in_range() {
        let minute = local_minute_of_day(1_709_251_200);
        assert!(minute < 1440);
        let (_now, minute) = local_now();
        assert!(minute < 1440);
    }

    /// Serialises tests that mutate process-wide environment variables, and
    /// restores `XDG_STATE_HOME` and `HOME` afterwards.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct EnvGuard {
        xdg_state_home: Option<std::ffi::OsString>,
        home: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        fn capture() -> Self {
            Self {
                xdg_state_home: std::env::var_os("XDG_STATE_HOME"),
                home: std::env::var_os("HOME"),
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            restore_env("XDG_STATE_HOME", &self.xdg_state_home);
            restore_env("HOME", &self.home);
        }
    }

    fn restore_env(name: &str, value: &Option<std::ffi::OsString>) {
        // SAFETY: the tests hold ENV_LOCK while the variables are changed.
        unsafe {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }

    #[test]
    fn state_path_uses_a_non_empty_xdg_state_home() {
        let _lock = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _guard = EnvGuard::capture();
        // SAFETY: the tests hold ENV_LOCK while the variables are changed.
        unsafe {
            std::env::set_var("XDG_STATE_HOME", "/tmp/loom-wallpaper-xdg");
            std::env::set_var("HOME", "/tmp/loom-wallpaper-home");
        }
        assert_eq!(
            state_path(),
            PathBuf::from("/tmp/loom-wallpaper-xdg/loom-wallpaper/scenes.json")
        );
    }

    #[test]
    fn state_path_falls_back_when_xdg_state_home_is_empty() {
        let _lock = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _guard = EnvGuard::capture();
        // SAFETY: the tests hold ENV_LOCK while the variables are changed.
        unsafe {
            std::env::set_var("XDG_STATE_HOME", "");
            std::env::set_var("HOME", "/tmp/loom-wallpaper-home");
        }
        assert_eq!(
            state_path(),
            PathBuf::from("/tmp/loom-wallpaper-home/.local/state/loom-wallpaper/scenes.json")
        );
    }
}
