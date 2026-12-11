//! Native background renderer: one `zwlr_layer_shell_v1` background surface per
//! output, drawn into `wl_shm` buffers.
//!
//! Each surface is anchored to all four edges with an exclusive zone of `0`, so
//! the compositor makes it cover exactly the output (including scale and
//! rotation, which the compositor applies to the surface). Images are fitted
//! with the scene's `fit` mode (cover by default) and centered; the scene
//! `backdrop` is painted behind images and on outputs without one. The image
//! for an output is the one resolved for that output's active workspace,
//! falling back to the scene `default`.
//!
//! Images and SDR video use 8-bit `Xrgb8888`. When niri reports the output as
//! HDR-active and the compositor advertises `wp_color_manager_v1` with a
//! parametric PQ/BT.2020 description, HDR video is decoded to 10-bit
//! `Xrgb2101010` and that description is attached to the surface; everything
//! else keeps the SDR path, which the compositor tone-maps itself.
//!
//! niri events arrive on a dedicated thread that reconnects on its own and
//! feeds a calloop channel, so the Wayland event loop never blocks on IPC. A
//! one-second timer catches image file changes, output HDR toggles and retries
//! draws that could not use a buffer because the compositor still had it.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use calloop::EventLoop;
use calloop::channel::{Event as ChannelEvent, Sender, channel};
use calloop::timer::{TimeoutAction, Timer};
use calloop_wayland_source::WaylandSource;
use niri_ipc::{Event, Request, Response};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::slot::{Buffer, SlotPool};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_registry, registry_handlers};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_output::Transform;
use wayland_client::protocol::{wl_output, wl_registry, wl_shm, wl_surface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::color_management::v1::client::wp_color_management_surface_v1::WpColorManagementSurfaceV1;
use wayland_protocols::wp::color_management::v1::client::wp_color_manager_v1::{
    self, Feature, Primaries, RenderIntent, TransferFunction, WpColorManagerV1,
};
use wayland_protocols::wp::color_management::v1::client::wp_image_description_creator_params_v1::WpImageDescriptionCreatorParamsV1;
use wayland_protocols::wp::color_management::v1::client::wp_image_description_v1::{
    self, WpImageDescriptionV1,
};

use crate::color::{self, ColorSpec, IccProfile, PixelFormat};
use crate::geom::{Rotation, Size};
use crate::images::{self, FileStamp, ImageCache, needs_reload};
use crate::schedule::{FRAME_MS, TransitionState};
use crate::video::{self, DecodeFormat, Video};
use crate::{Scene, Store, active_workspaces, hdr, resolve_at};

/// Layer-shell namespace, visible in compositor debugging tools.
pub const NAMESPACE: &str = "loom-wallpaper";
/// Colour shown while an output has no image (or its image cannot be decoded).
const FALLBACK_COLOR: [u8; 3] = [0x10, 0x10, 0x14];
/// How often image files and deferred redraws are checked.
const TICK: Duration = Duration::from_secs(1);
/// Delay before reconnecting to niri IPC or the compositor.
const RETRY: Duration = Duration::from_secs(1);
/// Buffers kept per surface: a redraw must not write into the buffer the
/// compositor may still be displaying, so a second one absorbs the redraw.
const MAX_BUFFERS: usize = 2;

/// Verbose diagnostics for a wallpaper that does not show up, enabled with
/// `LOOM_WALLPAPER_DEBUG=1`.
fn debug_log(args: std::fmt::Arguments<'_>) {
    if std::env::var_os("LOOM_WALLPAPER_DEBUG").is_some() {
        eprintln!("loom-wallpaper: {args}");
    }
}

/// Paces frame callbacks for transitions and videos.
///
/// An immediate wake is coalesced, and a frame callback never wakes the loop
/// itself: it only reports whether the host must arm the next timer. The timer
/// is the single pacer, so a video cannot turn into a busy loop.
struct FrameClock {
    sender: Sender<()>,
    pending: bool,
}

impl FrameClock {
    fn new(sender: Sender<()>) -> Self {
        Self {
            sender,
            pending: false,
        }
    }

    /// Requests one immediate frame, coalescing while one is outstanding.
    fn wake(&mut self) {
        if self.pending {
            return;
        }
        self.pending = true;
        let _ = self.sender.send(());
    }

    /// Ends a frame-channel tick: clears the outstanding wake and returns
    /// whether the callback must arm the next timer. Never sends a message.
    fn next(&mut self, active: bool) -> bool {
        self.pending = false;
        active
    }

    fn sender(&self) -> Sender<()> {
        self.sender.clone()
    }
}

/// Which `wp_image_description_v1` a surface commit attaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageDesc {
    /// The shared PQ/BT.2020 description used by the HDR video path.
    Hdr,
    /// The description built from the scene's colour specification.
    Scene,
}

/// How one still-image draw encodes its pixels.
struct DrawPlan {
    format: PixelFormat,
    desc: Option<ImageDesc>,
    spec: ColorSpec,
}

/// What a scene-description change requires of one surface.
///
/// Kept separate from the Wayland calls so the lifecycle rules are testable:
/// a description that was attached must be unset eagerly (the next commit may
/// carry no description at all, in which case a lazy comparison would skip the
/// unset), and an in-flight cross-fade must not continue across descriptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SceneDescriptionActions {
    detach: bool,
    abort_transition: bool,
}

impl SceneDescriptionActions {
    fn for_change(attached: Option<ImageDesc>, in_transition: bool) -> Self {
        Self {
            detach: attached.is_some(),
            abort_transition: in_transition,
        }
    }
}

/// Which image descriptions are currently usable for a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DescriptionReadiness {
    hdr: bool,
    scene: bool,
}

impl DescriptionReadiness {
    fn usable(self, desc: Option<ImageDesc>) -> bool {
        match desc {
            None => true,
            Some(ImageDesc::Hdr) => self.hdr,
            Some(ImageDesc::Scene) => self.scene,
        }
    }
}

/// Whether the session should follow niri's focus changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Render every output once and keep the surfaces mapped (like `swaybg`).
    Apply,
    /// Keep following niri events.
    Watch,
}

#[derive(Debug)]
pub enum NativeError {
    /// The compositor cannot host a native background; another backend is needed.
    Unsupported(String),
    /// The session started but could not continue (usually a lost connection).
    Failed(String),
}

impl fmt::Display for NativeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(reason) => write!(f, "the native backend is unavailable: {reason}"),
            Self::Failed(reason) => write!(f, "native wallpaper session failed: {reason}"),
        }
    }
}

impl std::error::Error for NativeError {}

/// Checks whether this compositor can host the native backend without
/// rendering anything: a Wayland connection plus `wl_compositor`, `wl_shm` and
/// `zwlr_layer_shell_v1` must all exist.
pub fn probe() -> Result<(), String> {
    let conn = Connection::connect_to_env()
        .map_err(|err| format!("cannot connect to a Wayland compositor: {err}"))?;
    let (globals, mut queue) = registry_queue_init::<Probe>(&conn)
        .map_err(|err| format!("cannot list Wayland globals: {err}"))?;
    queue
        .roundtrip(&mut Probe)
        .map_err(|err| format!("Wayland roundtrip failed: {err}"))?;
    let mut missing = Vec::new();
    globals.contents().with_list(|list| {
        for interface in ["wl_compositor", "wl_shm", "zwlr_layer_shell_v1"] {
            if !list.iter().any(|global| global.interface == interface) {
                missing.push(interface);
            }
        }
    });
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("missing Wayland globals: {}", missing.join(", ")))
    }
}

struct Probe;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Probe {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: <wl_registry::WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Runs the native backend, reconnecting after a compositor restart.
///
/// `Unsupported` is returned before anything is rendered, so callers can fall
/// back to the command backend; once a session has started, lost connections
/// are retried here instead of failing the daemon.
pub fn run(
    store: &Store,
    state: Option<&Path>,
    session: Option<&str>,
    socket: Option<&Path>,
    mode: Mode,
) -> Result<(), NativeError> {
    let mut attempt = 0u32;
    loop {
        match session_run(store, state, session, socket, mode) {
            Ok(()) => return Ok(()),
            Err(NativeError::Unsupported(reason)) => {
                return Err(NativeError::Unsupported(reason));
            }
            Err(NativeError::Failed(reason)) => {
                attempt += 1;
                eprintln!(
                    "loom-wallpaper: {reason}; reconnecting (attempt {attempt}) in {}s",
                    RETRY.as_secs()
                );
                std::thread::sleep(RETRY);
            }
        }
    }
}

struct Wallpaper {
    registry_state: RegistryState,
    compositor: CompositorState,
    shm: Shm,
    layer_shell: LayerShell,
    output_state: OutputState,
    scene: Scene,
    /// Daemon-level switch: `false` releases every layer surface.
    enabled: bool,
    /// Store-wide colour for outputs without an image (scene backdrop wins).
    fallback: Option<crate::geom::Color>,
    /// Scenes JSON followed while watching; `None` for a one-shot apply.
    state: Option<PathBuf>,
    /// Session whose scene selection the reload keeps using.
    session: Option<String>,
    /// niri IPC socket, used to poll per-output HDR state.
    socket: Option<PathBuf>,
    /// Workspace name that is active on each output name.
    active: BTreeMap<String, String>,
    /// Whether niri reports the output as currently signalling HDR.
    hdr: BTreeMap<String, bool>,
    /// `wp_color_manager_v1` state, `None` when the compositor lacks it.
    color: Option<Color>,
    /// Handle used to create image descriptions from draw callbacks.
    qh: QueueHandle<Wallpaper>,
    /// Warnings already printed, so per-draw fallbacks do not spam the log.
    warned: Vec<String>,
    cache: ImageCache,
    surfaces: Vec<Surface>,
    frame_clock: FrameClock,
    exit: bool,
}

/// `wp_color_manager_v1` and the shared parametric PQ/BT.2020 description.
struct Color {
    manager: WpColorManagerV1,
    /// Whether the compositor supports the exact description we need.
    perceptual: bool,
    parametric: bool,
    luminances: bool,
    pq: bool,
    bt2020: bool,
    /// Transfer functions and primaries the compositor accepts (fatal to
    /// request anything else, so every description is checked first).
    transfers: Vec<TransferFunction>,
    primaries: Vec<Primaries>,
    done: bool,
    /// Shared PQ/BT.2020 description for the HDR video path.
    description: Option<WpImageDescriptionV1>,
    ready: bool,
    /// Description for the scene's colour specification.
    scene: Option<WpImageDescriptionV1>,
    scene_key: Option<(Primaries, TransferFunction)>,
    scene_ready: bool,
    scene_failed: bool,
}

impl Color {
    fn new(manager: WpColorManagerV1) -> Self {
        Self {
            manager,
            perceptual: false,
            parametric: false,
            luminances: false,
            pq: false,
            bt2020: false,
            transfers: Vec::new(),
            primaries: Vec::new(),
            done: false,
            description: None,
            ready: false,
            scene: None,
            scene_key: None,
            scene_ready: false,
            scene_failed: false,
        }
    }

    /// The compositor advertised everything the PQ/BT.2020 description needs.
    fn supported(&self) -> bool {
        self.done && self.perceptual && self.parametric && self.pq && self.bt2020
    }

    /// Whether a parametric description with these properties can be built
    /// without provoking a fatal protocol error.
    fn supports(&self, primaries: Primaries, transfer: TransferFunction) -> bool {
        self.done
            && self.parametric
            && self.transfers.contains(&transfer)
            && self.primaries.contains(&primaries)
    }
}

/// Path, file stamp and decode format of the last failed video; a matching
/// triple means do not retry.
type VideoFailure = (PathBuf, Option<FileStamp>, DecodeFormat);

/// Whether a decoder frame differs from the last committed one.
fn frame_changed(last: Option<&Arc<Vec<u8>>>, frame: &Arc<Vec<u8>>) -> bool {
    last.is_none_or(|last| !Arc::ptr_eq(last, frame))
}

/// Whether the recorded failure is for exactly this video request.
fn video_failure_matches(
    failure: Option<&VideoFailure>,
    path: &Path,
    stamp: Option<&FileStamp>,
    format: DecodeFormat,
) -> bool {
    failure.is_some_and(|(failed_path, failed_stamp, failed_format)| {
        failed_path == path && failed_stamp.as_ref() == stamp && *failed_format == format
    })
}

struct Surface {
    output: wl_output::WlOutput,
    layer: LayerSurface,
    pool: SlotPool,
    buffers: Vec<Buffer>,
    /// Format of the buffers in `buffers`; a change drops them all.
    buffer_format: Option<wl_shm::Format>,
    /// Logical (surface-local) size from the last configure.
    logical: Size,
    configured: bool,
    /// Image currently committed for this surface, if any.
    current: Option<PathBuf>,
    current_buffer: Size,
    current_scale: u32,
    current_stamp: Option<FileStamp>,
    /// Pixels currently on screen (the target of the last completed draw).
    last_pixels: Option<Vec<u8>>,
    /// An active cross-fade towards `current`.
    transition: Option<TransitionState>,
    /// A redraw was requested but could not commit yet.
    pending: bool,
    /// Decoder for a video wallpaper on this output.
    video: Option<Video>,
    /// Decode format of `video`, so a format change restarts it.
    video_format: DecodeFormat,
    /// Last failed video start/exit; retried only when path, stamp or format
    /// changes, so a broken decoder does not respawn every tick.
    video_failure: Option<VideoFailure>,
    /// The 10-bit buffer could not be created; keep this output on SDR.
    hdr_failed: bool,
    /// Buffer layout of the current still image (transitions reuse it).
    image_format: PixelFormat,
    /// Description kind attached to the still image, if any.
    image_desc: Option<ImageDesc>,
    /// The colour management object for this surface, when available.
    color_surface: Option<WpColorManagementSurfaceV1>,
    /// Description currently attached (pending or committed), if any.
    color_set: Option<ImageDesc>,
    /// Last frame committed, so a 30 Hz timer does not recopy a slower video.
    last_frame: Option<Arc<Vec<u8>>>,
}

impl Surface {
    /// Destroys the per-surface colour management object.
    fn destroy_color(&mut self) {
        if let Some(color_surface) = self.color_surface.take() {
            color_surface.destroy();
        }
        self.color_set = None;
    }
}

enum NiriEvent {
    Workspaces(BTreeMap<String, String>),
    Failed(String),
    Disconnected,
}

fn session_run(
    store: &Store,
    state: Option<&Path>,
    session_name: Option<&str>,
    socket: Option<&Path>,
    mode: Mode,
) -> Result<(), NativeError> {
    let conn = Connection::connect_to_env().map_err(|err| {
        NativeError::Failed(format!("cannot connect to the Wayland compositor: {err}"))
    })?;
    let (globals, mut queue) = registry_queue_init::<Wallpaper>(&conn)
        .map_err(|err| NativeError::Failed(format!("cannot list Wayland globals: {err}")))?;
    let qh = queue.handle();

    let compositor = CompositorState::bind(&globals, &qh)
        .map_err(|err| NativeError::Unsupported(format!("wl_compositor: {err}")))?;
    let shm = Shm::bind(&globals, &qh)
        .map_err(|err| NativeError::Unsupported(format!("wl_shm: {err}")))?;
    let layer_shell = LayerShell::bind(&globals, &qh)
        .map_err(|err| NativeError::Unsupported(format!("zwlr_layer_shell_v1: {err}")))?;
    let output_state = OutputState::new(&globals, &qh);
    // Version 1 keeps the original `ready` event; every request used here
    // exists since then. Absent (or refused) means HDR video stays SDR.
    let color = globals
        .bind::<WpColorManagerV1, _, _>(&qh, 1..=1, ())
        .ok()
        .map(Color::new);

    let active = match socket {
        Some(socket) => match query_active(socket) {
            Ok(active) => active,
            Err(err) => {
                eprintln!("loom-wallpaper: {err}; using the scene default for now");
                BTreeMap::new()
            }
        },
        None => BTreeMap::new(),
    };
    let hdr = match socket {
        Some(socket) => match query_hdr(socket) {
            Ok(hdr) => hdr,
            Err(err) => {
                eprintln!("loom-wallpaper: {err}; HDR video will stay on the SDR path");
                BTreeMap::new()
            }
        },
        None => BTreeMap::new(),
    };

    // An invalid source profile must not stop `watch`; start in the scene's
    // declared space without it. A profile added or fixed later is picked up
    // by the reload path.
    let mut scene = store
        .scene_for_session(session_name)
        .cloned()
        .unwrap_or_default();
    if let Some(icc) = &scene.icc
        && let Err(err) = IccProfile::load(icc)
    {
        eprintln!("loom-wallpaper: {err}; rendering without the ICC profile");
        scene.icc = None;
    }

    let (frame_sender, frame_receiver) = channel::<()>();
    let mut state = Wallpaper {
        registry_state: RegistryState::new(&globals),
        compositor,
        shm,
        layer_shell,
        output_state,
        scene,
        enabled: store.enabled,
        fallback: store.fallback,
        state: state.map(Path::to_path_buf),
        session: session_name.map(str::to_owned),
        socket: socket.map(Path::to_path_buf),
        active,
        hdr,
        color,
        qh: qh.clone(),
        warned: Vec::new(),
        cache: ImageCache::new(),
        surfaces: Vec::new(),
        frame_clock: FrameClock::new(frame_sender),
        exit: false,
    };

    queue
        .roundtrip(&mut state)
        .map_err(|err| NativeError::Failed(format!("initial roundtrip: {err}")))?;
    state.setup_color(&qh);
    state.sync_scene_description();
    // The image descriptions become usable only after the compositor answers
    // with `ready`; block here, before anything is drawn, so every later commit
    // can trust them.
    queue
        .roundtrip(&mut state)
        .map_err(|err| NativeError::Failed(format!("colour roundtrip: {err}")))?;
    if !state.hdr_color_ready() {
        if state.color.is_some() {
            debug_log(format_args!(
                "no parametric PQ/BT.2020 image description; HDR video will be tone-mapped"
            ));
        }
        state.drop_hdr_description();
    }
    if state.scene_description_failed() {
        eprintln!(
            "loom-wallpaper: the compositor cannot describe the scene colour; \
             using sRGB 8-bit"
        );
    }
    if state.enabled {
        let outputs: Vec<_> = state.output_state.outputs().collect();
        for output in outputs {
            state.ensure_surface(&qh, output);
        }
    }
    // A second roundtrip picks up output names and scales advertised through
    // xdg-output, which the first one may not have delivered yet.
    queue
        .roundtrip(&mut state)
        .map_err(|err| NativeError::Failed(format!("output roundtrip: {err}")))?;
    state.draw_all();
    debug_log(format_args!(
        "native backend running on {} output(s)",
        state.surfaces.len()
    ));

    let mut event_loop: EventLoop<Wallpaper> = EventLoop::try_new()
        .map_err(|err| NativeError::Failed(format!("cannot create event loop: {err}")))?;
    let handle = event_loop.handle();
    let signal = event_loop.get_signal();

    // Cross-fade and video frames are driven by a self-rearming one-shot
    // timer: while nothing animates, the loop does not wake. The frame channel
    // is never fed from inside its own callback, so a video cannot busy-loop.
    let frame_loop = handle.clone();
    handle
        .insert_source(frame_receiver, move |event, _, state: &mut Wallpaper| {
            if matches!(event, ChannelEvent::Closed) {
                state.exit = true;
                return;
            }
            state.step_transitions();
            state.step_videos();
            let active = state.has_transitions() || state.has_videos();
            if state.frame_clock.next(active) {
                let sender = state.frame_clock.sender();
                if let Err(err) = frame_loop.insert_source(
                    Timer::from_duration(Duration::from_millis(FRAME_MS)),
                    move |_, _, _| {
                        let _ = sender.send(());
                        TimeoutAction::Drop
                    },
                ) {
                    eprintln!("loom-wallpaper: cannot schedule a transition frame: {err}");
                }
            }
        })
        .map_err(|err| NativeError::Failed(format!("cannot register frame source: {err}")))?;

    handle
        .insert_source(
            Timer::from_duration(TICK),
            move |_, _, state: &mut Wallpaper| {
                state.tick();
                TimeoutAction::ToDuration(TICK)
            },
        )
        .map_err(|err| NativeError::Failed(format!("cannot register timer: {err}")))?;

    if mode == Mode::Watch {
        match socket {
            Some(socket) => {
                let (sender, receiver) = channel();
                spawn_niri_thread(socket.to_path_buf(), sender);
                handle
                    .insert_source(receiver, |event, _, state: &mut Wallpaper| {
                        state.on_niri(event);
                    })
                    .map_err(|err| {
                        NativeError::Failed(format!("cannot watch niri events: {err}"))
                    })?;
            }
            None => eprintln!(
                "loom-wallpaper: NIRI_SOCKET is not set; \
                 wallpapers will not follow workspace focus"
            ),
        }
    }

    WaylandSource::new(conn.clone(), queue)
        .insert(handle.clone())
        .map_err(|err| NativeError::Failed(format!("cannot register Wayland source: {err}")))?;

    event_loop
        .run(None, &mut state, move |state| {
            if state.exit {
                signal.stop();
            }
        })
        .map_err(|err| NativeError::Failed(format!("Wayland connection lost: {err}")))?;

    if state.exit {
        Ok(())
    } else {
        Err(NativeError::Failed("Wayland connection closed".to_owned()))
    }
}

/// Thread that follows niri's event stream, reconnecting after niri restarts.
fn spawn_niri_thread(socket: PathBuf, sender: Sender<NiriEvent>) {
    std::thread::spawn(move || {
        loop {
            match event_stream(&socket) {
                Ok(stream) => {
                    if let Ok(active) = query_active(&socket)
                        && sender.send(NiriEvent::Workspaces(active)).is_err()
                    {
                        return;
                    }
                    let mut read_event = stream.read_events();
                    loop {
                        match read_event() {
                            Ok(Event::WorkspacesChanged { workspaces }) => {
                                let active = active_workspaces(&workspaces);
                                if sender.send(NiriEvent::Workspaces(active)).is_err() {
                                    return;
                                }
                            }
                            Ok(Event::WorkspaceActivated { focused: true, .. }) => {
                                if let Ok(active) = query_active(&socket)
                                    && sender.send(NiriEvent::Workspaces(active)).is_err()
                                {
                                    return;
                                }
                            }
                            Ok(_) => {}
                            Err(err)
                                if err.kind() == std::io::ErrorKind::UnexpectedEof
                                    || err.kind() == std::io::ErrorKind::ConnectionReset =>
                            {
                                let _ = sender.send(NiriEvent::Disconnected);
                                break;
                            }
                            Err(err) => {
                                let _ = sender.send(NiriEvent::Failed(format!(
                                    "niri event stream error: {err}"
                                )));
                                break;
                            }
                        }
                    }
                }
                Err(err) => {
                    if sender.send(NiriEvent::Failed(err)).is_err() {
                        return;
                    }
                }
            }
            std::thread::sleep(RETRY);
        }
    });
}

fn event_stream(socket: &Path) -> Result<niri_ipc::socket::Socket, String> {
    let mut stream = niri_ipc::socket::Socket::connect_to(socket)
        .map_err(|err| format!("cannot connect to niri IPC: {err}"))?;
    match stream
        .send(Request::EventStream)
        .map_err(|err| format!("niri IPC error: {err}"))?
    {
        Ok(Response::Handled) => Ok(stream),
        Ok(other) => Err(format!("unexpected niri response: {other:?}")),
        Err(message) => Err(format!("niri returned an error: {message}")),
    }
}

fn query_active(socket: &Path) -> Result<BTreeMap<String, String>, String> {
    match crate::send(socket, Request::Workspaces)? {
        Response::Workspaces(workspaces) => Ok(active_workspaces(&workspaces)),
        other => Err(format!("unexpected niri response: {other:?}")),
    }
}

/// Whether niri is signalling HDR on each output, keyed by output name.
fn query_hdr(socket: &Path) -> Result<BTreeMap<String, bool>, String> {
    match crate::send(socket, Request::Outputs)? {
        Response::Outputs(outputs) => Ok(outputs
            .into_iter()
            .map(|(name, output)| (name, output.hdr_active))
            .collect()),
        other => Err(format!("unexpected niri response: {other:?}")),
    }
}

/// Display settings a running session should switch to after re-reading
/// `path`. `None` means the file could not be read or parsed; the caller keeps
/// what it is already showing.
#[derive(Debug, Clone, PartialEq)]
struct Display {
    enabled: bool,
    fallback: Option<crate::geom::Color>,
    scene: Scene,
}

fn reloaded_display(path: &Path, session: Option<&str>) -> Option<Display> {
    Store::load(path).ok().map(|store| Display {
        enabled: store.enabled,
        fallback: store.fallback,
        scene: store
            .scene_for_session(session)
            .cloned()
            .unwrap_or_default(),
    })
}

impl Wallpaper {
    /// Colour behind images and on outputs without one: the scene backdrop
    /// wins over the store-wide fallback, then the built-in colour.
    fn backdrop(&self) -> [u8; 3] {
        crate::backdrop_color(&self.scene, self.fallback)
            .map_or(FALLBACK_COLOR, |color| color.rgb())
    }

    fn scale_of(&self, output: &wl_output::WlOutput) -> u32 {
        self.output_state
            .info(output)
            .map(|info| info.scale_factor.max(1) as u32)
            .unwrap_or(1)
    }

    fn rotation_of(&self, output: &wl_output::WlOutput) -> Rotation {
        match self.output_state.info(output).map(|info| info.transform) {
            Some(Transform::_90) | Some(Transform::Flipped90) => Rotation::Cw90,
            Some(Transform::_180) => Rotation::Cw180,
            Some(Transform::_270) | Some(Transform::Flipped270) => Rotation::Cw270,
            _ => Rotation::Normal,
        }
    }

    fn index_of(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.surfaces
            .iter()
            .position(|entry| entry.layer.wl_surface() == surface)
    }

    fn index_of_output(&self, output: &wl_output::WlOutput) -> Option<usize> {
        self.surfaces
            .iter()
            .position(|entry| entry.output == *output)
    }

    /// Whether niri currently signals HDR on this output.
    fn hdr_active(&self, output: &wl_output::WlOutput) -> bool {
        self.output_state
            .info(output)
            .and_then(|info| info.name)
            .is_some_and(|name| self.hdr.get(&name).copied().unwrap_or(false))
    }

    /// Prints a warning once per distinct message.
    fn warn_once(&mut self, message: String) {
        if self.warned.iter().any(|seen| seen == &message) {
            return;
        }
        eprintln!("loom-wallpaper: {message}");
        self.warned.push(message);
    }

    /// Whether a ready PQ/BT.2020 image description can be attached.
    fn hdr_color_ready(&self) -> bool {
        self.color
            .as_ref()
            .is_some_and(|color| color.supported() && color.ready && color.description.is_some())
    }

    /// Which descriptions may be attached to a surface right now.
    fn description_readiness(&self) -> DescriptionReadiness {
        DescriptionReadiness {
            hdr: self.hdr_color_ready(),
            scene: self
                .color
                .as_ref()
                .is_some_and(|color| color.scene_ready && color.scene.is_some()),
        }
    }

    /// Whether the compositor rejected the description the scene needs.
    fn scene_description_failed(&self) -> bool {
        self.color.as_ref().is_some_and(|color| color.scene_failed)
    }

    /// Resolves the buffer format and description for a still image.
    ///
    /// `None` means the description is still being created; the draw is
    /// retried when its `ready` (or `failed`) event arrives.
    fn scene_plan(&mut self) -> Option<DrawPlan> {
        let requested = self.scene.color;
        let mut spec = requested;
        let needing_description = color::description(requested).is_some();
        let desc = if needing_description {
            let usable = self
                .color
                .as_ref()
                .is_some_and(|color| color.scene_ready && color.scene.is_some());
            if usable {
                Some(ImageDesc::Scene)
            } else if self.color.as_ref().is_none_or(|color| color.scene_failed) {
                self.warn_once(
                    "the compositor cannot describe the requested colour; using sRGB 8-bit"
                        .to_owned(),
                );
                spec = ColorSpec {
                    alpha: requested.alpha,
                    ..ColorSpec::default()
                };
                None
            } else {
                return None;
            }
        } else {
            None
        };
        let (format, warning) = color::select_format(spec, self.shm.formats());
        if let Some(warning) = warning {
            self.warn_once(warning);
        }
        Some(DrawPlan { format, desc, spec })
    }

    /// Creates the shared parametric description once the manager's advertised
    /// capabilities are known. The `ready` event arrives on a later roundtrip.
    fn setup_color(&mut self, qh: &QueueHandle<Self>) {
        let Some(color) = self.color.as_mut() else {
            return;
        };
        if !color.supported() || color.description.is_some() {
            return;
        }
        let creator = color.manager.create_parametric_creator(qh, ());
        creator.set_tf_named(TransferFunction::St2084Pq);
        creator.set_primaries_named(Primaries::Bt2020);
        if color.luminances {
            creator.set_luminances(hdr::MIN_LUMINANCE, hdr::MAX_LUMINANCE, hdr::REFERENCE_WHITE);
        }
        color.description = Some(creator.create(qh, ImageDesc::Hdr));
    }

    /// Drops only the HDR video description, leaving scene colour management
    /// available when the compositor supports that.
    fn drop_hdr_description(&mut self) {
        let Some(color) = self.color.as_mut() else {
            return;
        };
        if let Some(description) = color.description.take() {
            description.destroy();
        }
        color.ready = false;
        for surface in &mut self.surfaces {
            if surface.color_set.is_some() {
                if let Some(color_surface) = surface.color_surface.as_ref() {
                    color_surface.unset_image_description();
                }
                surface.color_set = None;
            }
            surface.pending = true;
        }
    }

    /// Rebuilds the scene description when its colour specification changes.
    /// The `ready` event arrives on a later dispatch; drawing waits for it.
    fn sync_scene_description(&mut self) {
        let desired = color::description(self.scene.color);
        let Some(color) = self.color.as_mut() else {
            return;
        };
        if color.scene_key == desired {
            return;
        }
        if let Some(description) = color.scene.take() {
            description.destroy();
        }
        color.scene_key = desired;
        color.scene_ready = false;
        color.scene_failed = false;
        for surface in &mut self.surfaces {
            let actions = SceneDescriptionActions::for_change(
                surface.color_set,
                surface.transition.is_some(),
            );
            if actions.detach {
                // Unset eagerly: if the next commit carries no description
                // (`None == None`), the lazy attach/unset comparison would
                // otherwise leave the old description in surface state.
                if let Some(color_surface) = surface.color_surface.as_ref() {
                    color_surface.unset_image_description();
                }
                surface.color_set = None;
            }
            surface.image_desc = None;
            if actions.abort_transition {
                // A fade encoded under the old description cannot be committed
                // under the new one, and must not reference a not-yet-ready
                // description.
                surface.transition = None;
                surface.last_pixels = None;
            }
            surface.pending = true;
        }
        let Some((primaries, transfer)) = desired else {
            return;
        };
        if !color.supports(primaries, transfer) {
            color.scene_failed = true;
            return;
        }
        let creator = color.manager.create_parametric_creator(&self.qh, ());
        creator.set_tf_named(transfer);
        creator.set_primaries_named(primaries);
        if color.luminances
            && let Some((min, max, reference)) = color::luminances(transfer)
        {
            creator.set_luminances(min, max, reference);
        }
        color.scene = Some(creator.create(&self.qh, ImageDesc::Scene));
    }

    /// Re-reads per-output HDR state; cheap enough to run with a video active.
    fn refresh_hdr(&mut self) {
        let Some(socket) = self.socket.as_deref() else {
            return;
        };
        let Ok(hdr) = query_hdr(socket) else {
            return;
        };
        if hdr == self.hdr {
            return;
        }
        self.hdr = hdr;
        for surface in &mut self.surfaces {
            surface.pending = true;
        }
    }

    fn ensure_surface(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        if self.index_of_output(&output).is_some() {
            return;
        }
        let surface = self.compositor.create_surface(qh);
        let layer = self.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Background,
            Some(NAMESPACE),
            Some(&output),
        );
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        // DontCare (-1) rather than Exclusive(0): exclusive zones from bars are
        // subtracted from the layer area before this surface is arranged, so an
        // exclusive wallpaper would start at the bar edge instead of covering
        // the full output (top and left strips stayed unpainted).
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        // Size 0 with all edges anchored lets the compositor hand us the output
        // size; it is reported back in the first configure.
        layer.set_size(0, 0);
        layer.commit();

        let color_surface = self
            .color
            .as_ref()
            .map(|color| color.manager.get_surface(layer.wl_surface(), qh, ()));
        let pool = match SlotPool::new(1 << 20, &self.shm) {
            Ok(pool) => pool,
            Err(err) => {
                eprintln!("loom-wallpaper: cannot create a shm pool for an output: {err}");
                return;
            }
        };
        self.surfaces.push(Surface {
            output,
            layer,
            pool,
            buffers: Vec::new(),
            buffer_format: None,
            logical: Size::default(),
            configured: false,
            current: None,
            current_buffer: Size::default(),
            current_scale: 0,
            current_stamp: None,
            last_pixels: None,
            transition: None,
            pending: false,
            video: None,
            video_format: DecodeFormat::Sdr,
            video_failure: None,
            hdr_failed: false,
            image_format: PixelFormat::Xrgb8888,
            image_desc: None,
            color_surface,
            color_set: None,
            last_frame: None,
        });
    }

    /// Everything a draw needs, resolved from immutable state.
    fn plan(&self, index: usize) -> Option<(Size, u32, Option<PathBuf>)> {
        let surface = self.surfaces.get(index)?;
        if !surface.configured || surface.logical.is_empty() {
            return None;
        }
        let output_name = self
            .output_state
            .info(&surface.output)
            .and_then(|info| info.name);
        let workspace = output_name
            .as_deref()
            .and_then(|name| self.active.get(name))
            .map(String::as_str);
        let (now, minute) = crate::local_now();
        let path = resolve_at(
            &self.scene,
            workspace,
            output_name.as_deref(),
            minute,
            now as u64,
        )
        .map(PathBuf::from);
        Some((surface.logical, self.scale_of(&surface.output), path))
    }

    fn draw_all(&mut self) {
        self.sync_scene_description();
        for index in 0..self.surfaces.len() {
            let Some((logical, scale, path)) = self.plan(index) else {
                continue;
            };
            let buffer = logical.scaled(scale);
            let surface = &self.surfaces[index];
            if !surface.pending
                && surface.current == path
                && surface.current_buffer == buffer
                && surface.current_scale == scale
            {
                continue;
            }
            self.draw(index);
        }
    }

    fn draw(&mut self, index: usize) {
        let Some((logical, scale, path)) = self.plan(index) else {
            return;
        };
        let buffer = logical.scaled(scale);
        if buffer.is_empty() {
            return;
        }
        let backdrop = self.backdrop();
        if path.as_deref().is_some_and(video::is_video) {
            let video_path = path.clone().expect("video path");
            self.ensure_video(index, &video_path, buffer);
            let format = self.surfaces[index].video_format;
            let frame = self.surfaces[index].video.as_ref().and_then(Video::frame);
            let fallback;
            let pixels: &[u8] = match frame.as_ref() {
                Some(frame) => frame,
                None => {
                    fallback = match format {
                        DecodeFormat::Hdr => hdr::render_solid(buffer, backdrop),
                        DecodeFormat::Sdr => images::render_solid(buffer, backdrop),
                    };
                    &fallback
                }
            };
            let (format, desc) = match format {
                DecodeFormat::Hdr => (PixelFormat::Xrgb2101010, Some(ImageDesc::Hdr)),
                DecodeFormat::Sdr => (PixelFormat::Xrgb8888, None),
            };
            self.commit(index, scale, buffer, pixels, path, format, desc);
            if let Some(surface) = self.surfaces.get_mut(index) {
                surface.transition = None;
                surface.last_pixels = None;
                surface.last_frame = frame;
                surface.current_buffer = buffer;
                surface.current_scale = scale;
                surface.pending = false;
            }
            self.schedule_frames();
            return;
        }
        // Leaving a video workspace stops its decoder.
        if let Some(surface) = self.surfaces.get_mut(index) {
            surface.video = None;
            surface.last_frame = None;
        }
        let Some(plan) = self.scene_plan() else {
            return;
        };
        let icc = match self.scene.icc.as_deref() {
            Some(path) => match IccProfile::load(path) {
                Ok(profile) => Some(profile),
                Err(err) => {
                    // Keep the previous image; the tick retries, so fixing the
                    // profile file recovers without restarting the watch.
                    self.warn_once(format!("{err}; keeping the previous image"));
                    return;
                }
            },
            None => None,
        };
        let fit = self.scene.fit;
        let mut pixels = match path.as_deref() {
            Some(path) => match self.cache.get(path) {
                Ok(image) => match images::render(image, buffer, fit, backdrop, plan.spec.alpha) {
                    Ok(pixels) => pixels,
                    Err(err) => {
                        eprintln!("loom-wallpaper: {err}");
                        images::render_solid(buffer, backdrop)
                    }
                },
                Err(err) => {
                    eprintln!("loom-wallpaper: {err}");
                    images::render_solid(buffer, backdrop)
                }
            },
            None => images::render_solid(buffer, backdrop),
        };
        if icc.is_some() || color::description(plan.spec).is_some() || plan.format.ten_bit() {
            pixels = match color::convert(&pixels, plan.spec, plan.format, icc.as_ref()) {
                Ok(converted) => converted,
                Err(err) => {
                    self.warn_once(format!("{err}; keeping the previous image"));
                    return;
                }
            };
        }
        {
            let surface = &mut self.surfaces[index];
            if surface.image_format != plan.format || surface.image_desc != plan.desc {
                // Encoded bytes, and a description, from another layout are
                // not a valid cross-fade start.
                surface.last_pixels = None;
                surface.transition = None;
            }
            surface.image_format = plan.format;
            surface.image_desc = plan.desc;
        }
        let switching = self.surfaces[index].current != path;
        let transition = if switching {
            self.scene.transition
        } else {
            None
        };
        let previous_pixels = self.surfaces[index].last_pixels.clone();
        if let Some(spec) = transition
            && spec.duration_ms > 0
            && previous_pixels
                .as_ref()
                .is_some_and(|previous| previous.len() == pixels.len())
        {
            let from = previous_pixels.unwrap_or_default();
            if from.len() == pixels.len() {
                // Keep the old image on screen and animate towards the new one.
                let surface = &mut self.surfaces[index];
                surface.transition = Some(TransitionState::new(spec, from, pixels));
                surface.current = path;
                surface.current_buffer = buffer;
                surface.current_scale = scale;
                surface.pending = false;
                self.schedule_frames();
                return;
            }
        }
        self.commit(index, scale, buffer, &pixels, path, plan.format, plan.desc);
        if let Some(surface) = self.surfaces.get_mut(index) {
            surface.last_pixels = Some(pixels);
        }
    }

    fn ensure_video(&mut self, index: usize, path: &Path, size: Size) {
        let color_ready = self.hdr_color_ready();
        let ten_bit = self.shm.formats().contains(&wl_shm::Format::Xrgb2101010);
        let output = self
            .surfaces
            .get(index)
            .map(|surface| surface.output.clone());
        let hdr_active = output
            .as_ref()
            .is_some_and(|output| self.hdr_active(output));
        let Some(surface) = self.surfaces.get_mut(index) else {
            return;
        };
        let format = if surface.hdr_failed || surface.color_surface.is_none() {
            DecodeFormat::Sdr
        } else {
            video::decode_format(video::source(path), hdr_active, color_ready, ten_bit)
        };
        let stamp = FileStamp::from_path(path);
        if video_failure_matches(surface.video_failure.as_ref(), path, stamp.as_ref(), format) {
            return;
        }
        let matches = surface.video.as_ref().is_some_and(|video| {
            video.path() == path && video.size() == size && video.format() == format
        });
        let mut warning = None;
        if !matches {
            surface.video = Video::start(path, size, format);
            surface.video_format = format;
            surface.last_frame = None;
            match &surface.video {
                Some(_) => {
                    surface.video_failure = None;
                    debug_log(format_args!(
                        "video wallpaper: {} at {}x{} ({format:?})",
                        path.display(),
                        size.width,
                        size.height
                    ));
                }
                None => {
                    surface.video_failure = Some((path.to_path_buf(), stamp, format));
                    warning = Some(format!(
                        "cannot start the video decoder for {} (is ffmpeg installed?); \
                         retrying when the file changes",
                        path.display()
                    ));
                }
            }
        }
        if let Some(message) = warning {
            self.warn_once(message);
        }
    }

    fn has_videos(&self) -> bool {
        self.surfaces.iter().any(|surface| surface.video.is_some())
    }

    fn step_videos(&mut self) {
        if !self.has_videos() {
            return;
        }
        for index in 0..self.surfaces.len() {
            if self.surfaces[index].transition.is_some() {
                continue;
            }
            let (buffer, scale, path, format) = {
                let surface = &self.surfaces[index];
                (
                    surface.current_buffer,
                    surface.current_scale,
                    surface.current.clone(),
                    surface.video_format,
                )
            };
            let Some(frame) = self.surfaces[index].video.as_ref().and_then(Video::frame) else {
                continue;
            };
            // A decoder slower than the timer returns the same frame: do not
            // copy and commit it again.
            if !frame_changed(self.surfaces[index].last_frame.as_ref(), &frame) {
                continue;
            }
            let (format, desc) = match format {
                DecodeFormat::Hdr => (PixelFormat::Xrgb2101010, Some(ImageDesc::Hdr)),
                DecodeFormat::Sdr => (PixelFormat::Xrgb8888, None),
            };
            self.commit(index, scale, buffer, &frame, path, format, desc);
            if let Some(surface) = self.surfaces.get_mut(index) {
                surface.last_frame = Some(frame);
            }
        }
    }

    fn has_transitions(&self) -> bool {
        self.surfaces
            .iter()
            .any(|surface| surface.transition.is_some())
    }

    /// Asks the event loop for a frame if one is not already scheduled.
    fn schedule_frames(&mut self) {
        self.frame_clock.wake();
    }

    /// Advances every active cross-fade by one frame and commits the blend.
    fn step_transitions(&mut self) {
        let readiness = self.description_readiness();
        for index in 0..self.surfaces.len() {
            if self.surfaces[index].transition.is_none() {
                continue;
            }
            let buffer = self.surfaces[index].current_buffer;
            let scale = self.surfaces[index].current_scale;
            let path = self.surfaces[index].current.clone();
            let format = self.surfaces[index].image_format;
            let desc = self.surfaces[index].image_desc;
            let frame = self.surfaces[index]
                .transition
                .as_mut()
                .map(|transition| transition.advance(FRAME_MS));
            let Some(frame) = frame else {
                continue;
            };
            if !readiness.usable(desc) {
                // The description was rebuilt by a colour edit; retry once its
                // `ready` event has been dispatched rather than attaching a
                // non-ready proxy (a fatal protocol error).
                continue;
            }
            self.commit(index, scale, buffer, &frame, path, format, desc);
            let Some(surface) = self.surfaces.get_mut(index) else {
                continue;
            };
            if surface
                .transition
                .as_ref()
                .is_some_and(|transition| transition.done())
            {
                surface.last_pixels = surface.transition.take().map(|transition| transition.to);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn commit(
        &mut self,
        index: usize,
        scale: u32,
        buffer_size: Size,
        pixels: &[u8],
        path: Option<PathBuf>,
        format: PixelFormat,
        desc: Option<ImageDesc>,
    ) {
        if !self.description_readiness().usable(desc) {
            // Never attach a description the compositor has not marked ready.
            if let Some(surface) = self.surfaces.get_mut(index) {
                surface.pending = true;
            }
            return;
        }
        let hdr = desc == Some(ImageDesc::Hdr);
        let shm_format = format.shm();
        let description = match desc {
            Some(ImageDesc::Hdr) => self
                .color
                .as_ref()
                .and_then(|color| color.description.clone()),
            Some(ImageDesc::Scene) => self.color.as_ref().and_then(|color| color.scene.clone()),
            None => None,
        };
        let Some(surface) = self.surfaces.get_mut(index) else {
            return;
        };
        let width = buffer_size.width as i32;
        let height = buffer_size.height as i32;
        let stride = width.saturating_mul(4);

        if surface.buffer_format != Some(shm_format) {
            // Buffers of the other format cannot be attached to this one.
            surface.buffers.clear();
            surface.buffer_format = Some(shm_format);
        }

        // Reuse a buffer the compositor has released, so a redraw never
        // overwrites pixels that may still be on screen.
        let reusable = (0..surface.buffers.len()).find(|&slot| {
            let candidate = &surface.buffers[slot];
            candidate.height() == height
                && candidate.stride() == stride
                && candidate.canvas(&mut surface.pool).is_some()
        });
        let slot = match reusable {
            Some(slot) => {
                if let Some(canvas) = surface.buffers[slot].canvas(&mut surface.pool) {
                    let len = pixels.len().min(canvas.len());
                    canvas[..len].copy_from_slice(&pixels[..len]);
                }
                slot
            }
            None => {
                if surface.buffers.len() >= MAX_BUFFERS {
                    // Dropping an in-use buffer is safe: the compositor keeps
                    // the storage alive until it has released it.
                    surface.buffers.remove(0);
                }
                let created = surface
                    .pool
                    .create_buffer(width, height, stride, shm_format);
                match created {
                    Ok((buffer, canvas)) => {
                        let len = pixels.len().min(canvas.len());
                        canvas[..len].copy_from_slice(&pixels[..len]);
                        surface.buffers.push(buffer);
                        surface.buffers.len() - 1
                    }
                    Err(err) => {
                        eprintln!("loom-wallpaper: cannot create a shm buffer: {err}");
                        if hdr {
                            // Keep the last frame on screen and re-decode this
                            // output through the SDR path on the next draw.
                            surface.hdr_failed = true;
                        }
                        surface.pending = true;
                        return;
                    }
                }
            }
        };

        // The description travels with the surface commit, so switch it in the
        // same commit as the pixel format.
        if surface.color_set != desc {
            match (surface.color_surface.as_ref(), description.as_ref()) {
                (Some(color_surface), Some(description)) => {
                    color_surface.set_image_description(description, RenderIntent::Perceptual);
                    surface.color_set = desc;
                }
                (Some(color_surface), None) if desc.is_none() => {
                    color_surface.unset_image_description();
                    surface.color_set = None;
                }
                _ => {}
            }
        }

        let wl_surface = surface.layer.wl_surface().clone();
        wl_surface.set_buffer_scale(scale as i32);
        wl_surface.damage_buffer(0, 0, width, height);
        if let Err(err) = surface.buffers[slot].attach_to(&wl_surface) {
            eprintln!("loom-wallpaper: cannot attach a shm buffer: {err}");
            surface.pending = true;
            return;
        }
        surface.layer.commit();
        surface.current_stamp = path.as_deref().and_then(FileStamp::from_path);
        debug_log(format_args!(
            "committed {}x{} buffer at scale {} ({})",
            width,
            height,
            scale,
            path.as_deref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "scene fallback colour".to_owned())
        ));
        surface.current = path;
        surface.current_buffer = buffer_size;
        surface.current_scale = scale;
        surface.pending = false;
    }

    /// Picks up edits made by loom-settings, including `enable`/`disable`.
    fn reload_scene(&mut self) {
        let Some(path) = &self.state else {
            return;
        };
        let Some(next) = reloaded_display(path, self.session.as_deref()) else {
            return;
        };
        if next.enabled == self.enabled
            && next.fallback == self.fallback
            && next.scene == self.scene
        {
            return;
        }
        self.scene = next.scene;
        self.fallback = next.fallback;
        if next.enabled != self.enabled {
            self.set_enabled(next.enabled);
        }
        for surface in &mut self.surfaces {
            surface.pending = true;
        }
    }

    /// Releases every layer surface while disabled, and recreates them on
    /// re-enabling; the event loop keeps running throughout.
    fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            // Destroy the per-surface colour objects before dropping the
            // layer surfaces, like `output_destroyed`/`closed`.
            for surface in &mut self.surfaces {
                surface.destroy_color();
            }
            self.surfaces.clear();
            return;
        }
        let qh = self.qh.clone();
        let outputs: Vec<_> = self.output_state.outputs().collect();
        for output in outputs {
            self.ensure_surface(&qh, output);
        }
    }

    /// Periodic maintenance: reload the scenes file, redraw changed image
    /// files and retry deferred draws.
    fn tick(&mut self) {
        self.reload_scene();
        // HDR toggles are not part of niri's event stream; poll them while a
        // video is playing so a mode switch is picked up within a second.
        if self.has_videos() {
            self.refresh_hdr();
        }
        let mut video_warnings = Vec::new();
        for index in 0..self.surfaces.len() {
            if self.surfaces[index]
                .video
                .as_mut()
                .is_some_and(|video| !video.alive())
            {
                let surface = &mut self.surfaces[index];
                let path = surface.current.clone();
                let stamp = path.as_deref().and_then(FileStamp::from_path);
                let format = surface.video_format;
                surface.video = None;
                surface.last_frame = None;
                surface.pending = true;
                if let Some(path) = path {
                    surface.video_failure = Some((path.clone(), stamp, format));
                    video_warnings.push(format!(
                        "the video decoder for {} exited; retrying when the file changes",
                        path.display()
                    ));
                }
            }
            let Some(path) = self.surfaces[index].current.clone() else {
                continue;
            };
            let current = FileStamp::from_path(&path);
            if needs_reload(
                self.surfaces[index].current_stamp.as_ref(),
                current.as_ref(),
            ) {
                self.surfaces[index].pending = true;
            }
        }
        for message in video_warnings {
            self.warn_once(message);
        }
        self.draw_all();
        // Drop decoded images that no output displays any more.
        let paths: Vec<PathBuf> = self
            .surfaces
            .iter()
            .filter_map(|surface| surface.current.clone())
            .collect();
        self.cache.retain(paths);
    }

    fn on_niri(&mut self, event: ChannelEvent<NiriEvent>) {
        match event {
            ChannelEvent::Msg(NiriEvent::Workspaces(active)) => {
                if self.active != active {
                    self.active = active;
                    self.draw_all();
                }
            }
            ChannelEvent::Msg(NiriEvent::Failed(err)) => {
                eprintln!("loom-wallpaper: {err}; retrying in {}s", RETRY.as_secs());
            }
            ChannelEvent::Msg(NiriEvent::Disconnected) => {
                eprintln!(
                    "loom-wallpaper: niri event stream closed; reconnecting in {}s",
                    RETRY.as_secs()
                );
            }
            // The watcher thread only stops once this end is gone.
            ChannelEvent::Closed => self.exit = true,
        }
    }

    /// Logical size to use when a configure reports a zero size.
    fn fallback_size(&self, output: &wl_output::WlOutput) -> Size {
        let Some(info) = self.output_state.info(output) else {
            return Size::default();
        };
        if let Some((width, height)) = info.logical_size {
            return Size::new(width.max(0) as u32, height.max(0) as u32);
        }
        let scale = info.scale_factor.max(1) as u32;
        let mode = info
            .modes
            .iter()
            .find(|mode| mode.current)
            .or_else(|| info.modes.first());
        match mode {
            Some(mode) => Size::new(mode.dimensions.0 as u32, mode.dimensions.1 as u32)
                .rotated(self.rotation_of(output))
                .divided(scale),
            None => Size::default(),
        }
    }
}

impl ShmHandler for Wallpaper {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Wallpaper {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState];
}

impl OutputHandler for Wallpaper {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        if self.enabled {
            self.ensure_surface(qh, output);
        }
    }

    fn update_output(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        // A scale change needs a new buffer size and buffer scale; size changes
        // from a mode switch arrive through `configure`.
        let Some(index) = self.index_of_output(&output) else {
            return;
        };
        let scale = self.scale_of(&output);
        if self.surfaces[index].current_scale != scale {
            self.surfaces[index].buffers.clear();
            self.surfaces[index].pending = true;
            self.draw(index);
        }
    }

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if let Some(index) = self.index_of_output(&output) {
            let mut surface = self.surfaces.remove(index);
            surface.destroy_color();
        }
    }
}

impl CompositorHandler for Wallpaper {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: i32,
    ) {
        let Some(index) = self.index_of(surface) else {
            return;
        };
        let scale = self.scale_of(&self.surfaces[index].output);
        if self.surfaces[index].current_scale != scale {
            self.surfaces[index].buffers.clear();
            self.surfaces[index].pending = true;
            self.draw(index);
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: Transform,
    ) {
        if let Some(index) = self.index_of(surface) {
            self.surfaces[index].pending = true;
            self.draw(index);
        }
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        // No frame callbacks are requested: redraws are driven by niri events,
        // the timer and configure events, never by the refresh rate.
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for Wallpaper {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        // The compositor dismissed the background surface (for example because
        // its output went away): drop it. A later `new_output` recreates it.
        if let Some(index) = self.index_of(layer.wl_surface()) {
            let mut surface = self.surfaces.remove(index);
            surface.destroy_color();
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(index) = self.index_of(layer.wl_surface()) else {
            return;
        };
        let output = self.surfaces[index].output.clone();
        let logical = match (configure.new_size.0, configure.new_size.1) {
            (width, height) if width > 0 && height > 0 => Size::new(width, height),
            _ => self.fallback_size(&output),
        };
        let scale = self.scale_of(&output);
        let surface = &mut self.surfaces[index];
        let changed = surface.logical != logical || !surface.configured;
        surface.logical = logical;
        surface.configured = !logical.is_empty();
        debug_log(format_args!(
            "configure {}x{} scale {scale} (changed: {changed})",
            logical.width, logical.height
        ));
        if changed {
            // Buffers sized for the old geometry cannot be reused, and a
            // repeated configure with the same size must not re-scale the image.
            surface.buffers.clear();
            surface.pending = true;
            self.draw(index);
        }
    }
}

impl Dispatch<WpColorManagerV1, ()> for Wallpaper {
    fn event(
        state: &mut Self,
        _: &WpColorManagerV1,
        event: <WpColorManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(color) = state.color.as_mut() else {
            return;
        };
        match event {
            wp_color_manager_v1::Event::SupportedIntent { render_intent } => {
                color.perceptual |= matches!(render_intent, WEnum::Value(RenderIntent::Perceptual));
            }
            wp_color_manager_v1::Event::SupportedFeature { feature } => match feature {
                WEnum::Value(Feature::Parametric) => color.parametric = true,
                WEnum::Value(Feature::SetLuminances) => color.luminances = true,
                _ => {}
            },
            wp_color_manager_v1::Event::SupportedTfNamed {
                tf: WEnum::Value(tf),
            } => {
                color.pq |= tf == TransferFunction::St2084Pq;
                if !color.transfers.contains(&tf) {
                    color.transfers.push(tf);
                }
            }
            wp_color_manager_v1::Event::SupportedPrimariesNamed {
                primaries: WEnum::Value(primaries),
            } => {
                color.bt2020 |= primaries == Primaries::Bt2020;
                if !color.primaries.contains(&primaries) {
                    color.primaries.push(primaries);
                }
            }
            wp_color_manager_v1::Event::Done => color.done = true,
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionCreatorParamsV1, ()> for Wallpaper {
    fn event(
        _: &mut Self,
        _: &WpImageDescriptionCreatorParamsV1,
        _: <WpImageDescriptionCreatorParamsV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl smithay_client_toolkit::dispatch2::Dispatch2<WpImageDescriptionV1, Wallpaper> for ImageDesc {
    fn event(
        &self,
        state: &mut Wallpaper,
        _: &WpImageDescriptionV1,
        event: <WpImageDescriptionV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<Wallpaper>,
    ) {
        let mut redraw = false;
        {
            let Some(color) = state.color.as_mut() else {
                return;
            };
            match event {
                wp_image_description_v1::Event::Ready { .. } => match self {
                    Self::Hdr => color.ready = true,
                    Self::Scene => {
                        color.scene_ready = true;
                        redraw = true;
                    }
                },
                wp_image_description_v1::Event::Failed { cause, msg } => match self {
                    Self::Hdr => {
                        eprintln!(
                            "loom-wallpaper: HDR image description rejected ({cause:?}): {msg}"
                        );
                        color.ready = false;
                    }
                    Self::Scene => {
                        eprintln!(
                            "loom-wallpaper: scene colour description rejected ({cause:?}): \
                             {msg}; using sRGB 8-bit"
                        );
                        color.scene_ready = false;
                        color.scene_failed = true;
                        redraw = true;
                    }
                },
                _ => {}
            }
        }
        if redraw {
            for surface in &mut state.surfaces {
                surface.pending = true;
            }
            state.draw_all();
        }
    }
}

impl Dispatch<WpColorManagementSurfaceV1, ()> for Wallpaper {
    fn event(
        _: &mut Self,
        _: &WpColorManagementSurfaceV1,
        _: <WpColorManagementSurfaceV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_registry!(Wallpaper);
smithay_client_toolkit::delegate_dispatch2!(Wallpaper);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Color;

    fn temp_state(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "loom-wallpaper-native-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("scenes.json")
    }

    #[test]
    fn description_change_detaches_eagerly_even_when_going_default() {
        // Leaving a described scene (or disabling it) must unset the attached
        // description before the next commit. Otherwise that commit carries
        // `desc: None`, compares equal to the cleared state, and skips the
        // unset, leaving sRGB bytes under the old PQ/BT.2020 description.
        let leaving = SceneDescriptionActions::for_change(Some(ImageDesc::Scene), false);
        assert!(leaving.detach);
        assert!(!leaving.abort_transition);

        let hdr_to_scene = SceneDescriptionActions::for_change(Some(ImageDesc::Hdr), false);
        assert!(hdr_to_scene.detach);

        let nothing_attached = SceneDescriptionActions::for_change(None, false);
        assert!(!nothing_attached.detach);
    }

    #[test]
    fn colour_change_aborts_a_running_cross_fade() {
        // Frames blended under the old description cannot be committed under
        // the new one, and the new proxy may not be ready yet.
        assert!(SceneDescriptionActions::for_change(Some(ImageDesc::Scene), true).abort_transition);
        assert!(SceneDescriptionActions::for_change(None, true).abort_transition);
        assert!(
            !SceneDescriptionActions::for_change(Some(ImageDesc::Scene), false).abort_transition
        );
    }

    #[test]
    fn commits_never_use_an_unready_description() {
        let pending = DescriptionReadiness {
            hdr: true,
            scene: false,
        };
        assert!(pending.usable(None));
        assert!(pending.usable(Some(ImageDesc::Hdr)));
        assert!(
            !pending.usable(Some(ImageDesc::Scene)),
            "a colour edit during a fade must not attach a non-ready scene description"
        );

        let no_hdr = DescriptionReadiness {
            hdr: false,
            scene: true,
        };
        assert!(!no_hdr.usable(Some(ImageDesc::Hdr)));
        assert!(no_hdr.usable(Some(ImageDesc::Scene)));

        let ready = DescriptionReadiness {
            hdr: true,
            scene: true,
        };
        assert!(ready.usable(Some(ImageDesc::Scene)));
    }

    #[test]
    fn invalid_state_keeps_the_previous_scene_and_valid_state_reloads() {
        let path = temp_state("reload");
        // A non-ASCII backdrop whose byte length lands mid-UTF-8 must be a
        // clean load error, not a panic: `watch` keeps the previous scene.
        std::fs::write(
            &path,
            r#"{"active":"work","scenes":{"work":{"backdrop":"aéxxxxx"}}}"#,
        )
        .unwrap();
        assert!(Store::load(&path).is_err());
        assert!(reloaded_display(&path, None).is_none());

        std::fs::write(
            &path,
            r##"{"active":"work","scenes":{"work":{"backdrop":"#112233"}}}"##,
        )
        .unwrap();
        let display = reloaded_display(&path, None).unwrap();
        assert!(display.enabled);
        assert_eq!(
            display.scene.backdrop,
            Some(Color::new(0x11, 0x22, 0x33, 0xFF))
        );

        // Unknown sessions still fall back to the active scene.
        std::fs::write(
            &path,
            r#"{"active":"work","scenes":{"work":{"default":"/a.png"}}}"#,
        )
        .unwrap();
        assert_eq!(
            reloaded_display(&path, Some("missing"))
                .unwrap()
                .scene
                .default
                .as_deref(),
            Some("/a.png")
        );

        // A store with no active scene swaps in the empty fallback scene and
        // the built-in fallback colour.
        std::fs::write(&path, "{}").unwrap();
        let empty = reloaded_display(&path, None).unwrap();
        assert_eq!(empty.scene, Scene::default());
        assert!(empty.enabled);
        assert!(empty.fallback.is_none());

        // The daemon switch and fallback colour survive the reload.
        std::fs::write(&path, r##"{"enabled":false,"fallback":"#102030"}"##).unwrap();
        let off = reloaded_display(&path, None).unwrap();
        assert!(!off.enabled);
        assert_eq!(off.fallback, Some(Color::new(0x10, 0x20, 0x30, 0xFF)));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn frame_clock_coalesces_wakes_and_never_self_wakes() {
        let (sender, receiver) = channel::<()>();
        let mut clock = FrameClock::new(sender);
        assert!(receiver.try_recv().is_err());

        clock.wake();
        clock.wake();
        assert!(receiver.try_recv().is_ok(), "one coalesced wake expected");
        assert!(receiver.try_recv().is_err());

        // A frame tick reports whether to arm the timer but must not enqueue
        // another message: the timer is the only pacer (regression for the
        // video busy-loop).
        assert!(clock.next(true));
        assert!(
            receiver.try_recv().is_err(),
            "frame tick self-woke the loop"
        );
        assert!(!clock.next(false));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn frame_change_detection_uses_arc_identity() {
        let frame = Arc::new(vec![1u8, 2, 3, 4]);
        let same = Arc::clone(&frame);
        let other = Arc::new(vec![1u8, 2, 3, 4]);
        assert!(!frame_changed(Some(&same), &frame));
        assert!(frame_changed(Some(&other), &frame));
        assert!(frame_changed(None, &frame));
    }

    #[test]
    fn video_failure_backs_off_until_path_stamp_or_format_changes() {
        let stamp = FileStamp {
            modified: None,
            len: 10,
        };
        let failure = (
            PathBuf::from("/clip.mp4"),
            Some(stamp.clone()),
            DecodeFormat::Sdr,
        );
        assert!(video_failure_matches(
            Some(&failure),
            Path::new("/clip.mp4"),
            Some(&stamp),
            DecodeFormat::Sdr
        ));
        assert!(!video_failure_matches(
            Some(&failure),
            Path::new("/other.mp4"),
            Some(&stamp),
            DecodeFormat::Sdr
        ));
        assert!(!video_failure_matches(
            Some(&failure),
            Path::new("/clip.mp4"),
            Some(&FileStamp {
                modified: None,
                len: 11,
            }),
            DecodeFormat::Sdr
        ));
        assert!(!video_failure_matches(
            Some(&failure),
            Path::new("/clip.mp4"),
            Some(&stamp),
            DecodeFormat::Hdr
        ));
        assert!(!video_failure_matches(
            None,
            Path::new("/clip.mp4"),
            Some(&stamp),
            DecodeFormat::Sdr
        ));
    }
}
