//! The effective compositor configuration: the root KDL file plus every
//! `include` it reaches, in the order niri substitutes them.
//!
//! Settings are read from the effective document (the last definition wins)
//! and written back to the file that owns the definition, so a split config
//! keeps its layout and unrelated bytes stay untouched. New settings go to the
//! file that already owns the enclosing block, falling back to the root.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use crate::catalog::{Kind, normalize};
use crate::{
    Edit, PatchError, Segment, current, parse_path, patch, patch_occurrence, quote_if_needed,
    remove_key, scan, tokens,
};

/// One KDL file participating in the effective configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigFile {
    pub path: PathBuf,
    pub text: String,
}

/// A changed file produced by [`ConfigSet::apply`].
#[derive(Debug, Clone, PartialEq)]
pub struct FilePatch {
    pub index: usize,
    pub path: PathBuf,
    pub before: String,
    pub after: String,
}

/// Appends a setting as a fresh top-level block at the end of the root, so it
/// is effective after every include and leaves the generated palette intact.
fn append_override(text: &str, edit: &Edit) -> Result<String, PatchError> {
    let segments = parse_path(&edit.path)?;
    // This is a creation path too: validate a raw header before writing it.
    if edit.header && !edit.flag {
        crate::validate_header(&segments, edit.value.trim())?;
    }
    let value = if edit.flag {
        normalize(Kind::Flag, &edit.value).map_err(PatchError::Syntax)?
    } else if edit.raw {
        edit.value.trim().to_owned()
    } else {
        quote_if_needed(&edit.value)
    };
    let mut lines = Vec::new();
    for segment in &segments[..segments.len() - 1] {
        lines.push(format!("{} {{", segment));
    }
    let last = segments.last().unwrap();
    if edit.list {
        // One line per list entry, so the override keeps the whole order.
        for entry in edit
            .value
            .lines()
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
        {
            lines.push(format!("{} {}", last.name, quote_if_needed(entry)));
        }
    } else if !edit.flag || value == "true" {
        lines.push(if edit.flag {
            last.name.clone()
        } else {
            format!("{} {}", last.name, value)
        });
    }
    for _ in 0..segments.len() - 1 {
        lines.push("}".to_owned());
    }
    if lines.is_empty() {
        return Ok(text.to_owned());
    }
    let mut out = text.trim_end().to_owned();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&lines.join("\n"));
    out.push('\n');
    Ok(out)
}

fn is_generated_palette(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "noctalia.kdl")
}

/// The root file and its includes, in effective order.
#[derive(Debug, Clone)]
pub struct ConfigSet {
    pub files: Vec<ConfigFile>,
    /// The root file with each include replaced by the included text.
    merged: String,
    /// File index for every line of `merged`.
    merged_owners: Vec<usize>,
}

impl ConfigSet {
    /// Reads `root` and resolves every `include` relative to its file.
    pub fn load(root: &Path) -> io::Result<Self> {
        let mut files = Vec::new();
        let mut merged = Vec::new();
        let mut merged_owners = Vec::new();
        let mut seen = BTreeSet::new();
        load_file(root, &mut files, &mut merged, &mut merged_owners, &mut seen)?;
        Ok(Self {
            files,
            merged: merged.join("\n"),
            merged_owners,
        })
    }

    /// A set with no includes; used by tests and by callers editing one file.
    pub fn single(path: PathBuf, text: String) -> Self {
        let line_count = text.lines().count();
        Self {
            merged: text.clone(),
            files: vec![ConfigFile { path, text }],
            merged_owners: vec![0; line_count],
        }
    }

    /// Builds a set from already ordered files. Include lines are blanked.
    pub fn from_files(files: Vec<ConfigFile>) -> Self {
        let mut merged = Vec::new();
        let mut merged_owners = Vec::new();
        for (index, file) in files.iter().enumerate() {
            for line in file.text.lines() {
                merged.push(if include_directive(line).is_some() {
                    String::new()
                } else {
                    line.to_owned()
                });
                merged_owners.push(index);
            }
        }
        Self {
            files,
            merged: merged.join("\n"),
            merged_owners,
        }
    }

    pub fn root(&self) -> &ConfigFile {
        &self.files[0]
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.files.iter().map(|file| file.path.clone()).collect()
    }

    /// The effective document: includes replaced by their contents at the
    /// include point. Use it for reading and validating, never for writing.
    pub fn merged_text(&self) -> String {
        self.merged.clone()
    }

    /// The last value defined for `path`, or `None` when no file sets it.
    pub fn value(&self, path: &str) -> Result<Option<String>, PatchError> {
        let segments = parse_path(path)?;
        if crate::special_block(&segments).is_some()
            && let Some(owner) = self.owner(path)?
        {
            // The blocks live in one file; read them there instead of picking
            // the first block from the whole merged document.
            return current(&self.files[owner].text, path);
        }
        crate::current_last(&self.merged, path)
    }

    /// Effective state of the paired enable/disable switches.
    ///
    /// niri accepts both `on` and `off` inside these blocks; the merge rules
    /// differ per block, so reading only the `on` key would misreport a
    /// config that uses `off`.
    pub fn switch_value(&self, path: &str) -> Result<Option<String>, PatchError> {
        let Some((off_path, default, off_wins)) = paired_switch(path) else {
            return self.value(path);
        };
        let on = self.value(path)?;
        let off = self.value(off_path)?;
        Ok(Some(
            enabled_state(default, on.as_deref(), off.as_deref(), off_wins).to_string(),
        ))
    }

    /// The file index that owns the effective definition of `path`.
    pub fn owner(&self, path: &str) -> Result<Option<usize>, PatchError> {
        let segments = parse_path(path)?;
        let scan = scan(&self.merged)?;
        let line = if let Some((parent, _)) = crate::special_block(&segments) {
            scan.last_block(parent).map(|block| block.header_line)
        } else if let Some(parent) = crate::hdr_mode_parent(&segments) {
            scan.last_block(parent).map(|block| block.header_line)
        } else {
            scan.last_key(&segments).map(|key| key.line)
        };
        Ok(line.and_then(|line| self.merged_owners.get(line).copied()))
    }

    /// Where a new value for `path` would be written: the owner, else the
    /// file that already contains the enclosing block, else the root.
    ///
    /// Generated palette files are avoided for new keys: Noctalia rewrites
    /// them, so a new unrelated setting must live in a user-owned file.
    pub fn target(&self, path: &str) -> Result<usize, PatchError> {
        if let Some(owner) = self.owner(path)? {
            return Ok(owner);
        }
        let segments = parse_path(path)?;
        for length in (1..segments.len()).rev() {
            let block = &segments[..length];
            if let Some(index) = self.block_owner(&self.files, block, true) {
                return Ok(index);
            }
            if let Some(index) = self.block_owner(&self.files, block, false) {
                return Ok(index);
            }
        }
        Ok(0)
    }

    fn block_owner(
        &self,
        files: &[ConfigFile],
        block: &[Segment],
        user_owned_only: bool,
    ) -> Option<usize> {
        files.iter().enumerate().rev().find_map(|(index, file)| {
            if user_owned_only && is_generated_palette(&file.path) {
                return None;
            }
            scan(&file.text)
                .ok()
                .filter(|scan| scan.block(block).is_some())
                .map(|_| index)
        })
    }

    /// Applies `edits` to the owning files.
    ///
    /// A disabled flag is removed from every file that defines it, so an
    /// earlier duplicate cannot silently become the effective value again.
    /// Other repeated keys are edited at their effective (last) occurrence;
    /// the shadowed definitions are left exactly as written.
    pub fn apply(&self, edits: &[Edit]) -> Result<Vec<FilePatch>, PatchError> {
        let before: Vec<String> = self.files.iter().map(|file| file.text.clone()).collect();
        let mut texts = before.clone();
        for edit in edits {
            let parsed = parse_path(&edit.path)?;
            // Refuse an ambiguous preset edit before any duplicate collapse.
            for text in &texts {
                crate::check_preset_target(text, &parsed)?;
            }
            let disable = edit.flag && edit.value == "false";
            let owners = self.owners_with(&before, &edit.path)?;
            if disable {
                for index in owners {
                    while crate::current(&texts[index], &edit.path)?.is_some() {
                        texts[index] = remove_key(&texts[index], &edit.path)?;
                    }
                }
                continue;
            }
            let owner = self.owner(&edit.path)?;
            if self.files.len() > 1
                && owner.is_some_and(|index| is_generated_palette(&self.files[index].path))
            {
                // The value comes from Noctalia's generated palette: add an
                // override at the end of the root instead of rewriting the
                // generated file.
                texts[0] = append_override(&texts[0], edit)?;
                continue;
            }
            let target = match owner {
                Some(owner) if !owners.is_empty() => owner,
                _ => self.target_with(&before, &parsed)?,
            };
            if crate::catalog::is_repeatable(&parsed) {
                // The ordered list has one owner on disk: drop every
                // occurrence from the whole include tree, then write the
                // complete list into the owner file. Otherwise an earlier
                // include keeps entries the edit meant to replace (duplicating
                // them) or removes nothing when the edited entry lived there.
                for text in texts.iter_mut() {
                    if scan(text)?.count(&parsed) > 0 {
                        *text = remove_key(text, &edit.path)?;
                    }
                }
                texts[target] = patch(&texts[target], edit)?;
                continue;
            }
            // A repeated key is only effective at its last occurrence: edit
            // that occurrence and keep every shadowed definition as written.
            let count = scan(&texts[target])?.count(&parsed);
            texts[target] = patch_occurrence(&texts[target], edit, count.saturating_sub(1))?;
        }
        Ok(self
            .files
            .iter()
            .enumerate()
            .zip(texts)
            .filter(|((index, _), after)| before[*index] != *after)
            .map(|((index, file), after)| FilePatch {
                index,
                path: file.path.clone(),
                before: before[index].clone(),
                after,
            })
            .collect())
    }

    fn owners_with(&self, texts: &[String], path: &str) -> Result<Vec<usize>, PatchError> {
        let mut owners = Vec::new();
        for (index, text) in texts.iter().enumerate() {
            if current(text, path)?.is_some() {
                owners.push(index);
            }
        }
        Ok(owners)
    }

    fn target_with(&self, texts: &[String], path: &[Segment]) -> Result<usize, PatchError> {
        for length in (1..path.len()).rev() {
            let block = &path[..length];
            let files = self
                .files
                .iter()
                .zip(texts)
                .map(|(file, text)| ConfigFile {
                    path: file.path.clone(),
                    text: text.clone(),
                })
                .collect::<Vec<_>>();
            if let Some(index) = self.block_owner(&files, block, true) {
                return Ok(index);
            }
            if let Some(index) = self.block_owner(&files, block, false) {
                return Ok(index);
            }
        }
        Ok(0)
    }
}

fn load_file(
    path: &Path,
    files: &mut Vec<ConfigFile>,
    merged: &mut Vec<String>,
    merged_owners: &mut Vec<usize>,
    seen: &mut BTreeSet<PathBuf>,
) -> io::Result<()> {
    let canonical = std::fs::canonicalize(path)?;
    if !seen.insert(canonical) {
        return Ok(());
    }
    let text = std::fs::read_to_string(path)?;
    files.push(ConfigFile {
        path: path.to_path_buf(),
        text: text.clone(),
    });

    let file_index = files.len() - 1;
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    for line in text.lines() {
        let Some((optional, target)) = include_directive(line) else {
            merged.push(line.to_owned());
            merged_owners.push(file_index);
            continue;
        };
        let target = expand_home(&target);
        let resolved = if target.is_absolute() {
            target
        } else {
            base.join(target)
        };
        match load_file(&resolved, files, merged, merged_owners, seen) {
            Ok(()) => {}
            Err(err) if optional && err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(io::Error::new(
                    err.kind(),
                    format!("{}: {err}", resolved.display()),
                ));
            }
        }
        // The include line itself is not part of the effective document.
        merged.push(String::new());
        merged_owners.push(file_index);
    }
    Ok(())
}

fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

/// Parses `include [optional=true] "path"` and ignores trailing comments.
fn include_directive(line: &str) -> Option<(bool, String)> {
    let tokens = tokens(line.trim());
    if tokens.first().map(String::as_str) != Some("include") {
        return None;
    }
    let mut optional = false;
    for token in tokens.iter().skip(1) {
        if token == "optional=true" {
            optional = true;
            continue;
        }
        if token.contains('=') {
            continue;
        }
        return Some((optional, token.clone()));
    }
    None
}

/// The `on` path, its `off` counterpart, the niri default and whether `off`
/// wins when both keys are present.
pub fn paired_switch(path: &str) -> Option<(&'static str, bool, bool)> {
    match path {
        "layout.focus-ring.on" => Some(("layout.focus-ring.off", true, false)),
        "layout.border.on" => Some(("layout.border.off", false, false)),
        "layout.shadow.on" => Some(("layout.shadow.off", false, true)),
        "layout.insert-hint.on" => Some(("layout.insert-hint.off", true, false)),
        _ => None,
    }
}

fn enabled_state(default: bool, on: Option<&str>, off: Option<&str>, off_wins: bool) -> bool {
    let on = on.is_some_and(|value| value != "false");
    let off = off.is_some_and(|value| value != "false");
    let mut state = default;
    if off_wins {
        if on {
            state = true;
        }
        if off {
            state = false;
        }
    } else {
        if off {
            state = false;
        }
        if on {
            state = true;
        }
    }
    state
}

/// Edits for turning a paired switch on or off: the enabled key is written
/// and the opposite key is removed, so both spellings never disagree.
pub fn switch_edits(path: &str, enabled: bool) -> Option<Vec<Edit>> {
    let (off_path, _, _) = paired_switch(path)?;
    Some(vec![
        Edit::flag(path, enabled),
        Edit::flag(off_path, !enabled),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Edit;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("loom-configset-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn includes_are_resolved_in_order_and_the_last_value_wins() {
        let dir = temp_dir("order");
        write(
            &dir,
            "layout.kdl",
            "layout {\n    gaps 16\n    background-color \"transparent\"\n    focus-ring {\n        on\n    }\n}\n",
        );
        let root = write(
            &dir,
            "config.kdl",
            "include \"./layout.kdl\"\n\nlayout {\n    gaps 8\n}\n",
        );

        let set = ConfigSet::load(&root).unwrap();
        assert_eq!(set.files.len(), 2);
        assert_eq!(set.value("layout.gaps").unwrap().as_deref(), Some("8"));
        assert_eq!(
            set.value("layout.background-color").unwrap().as_deref(),
            Some("transparent")
        );
        assert_eq!(
            set.value("layout.focus-ring.on").unwrap().as_deref(),
            Some("true")
        );
        assert!(set.value("layout.shadow.on").unwrap().is_none());
        assert!(set.merged_text().contains("gaps 16"));
        assert!(set.merged_text().contains("gaps 8"));
        assert!(!set.merged_text().contains("include"));
    }

    #[test]
    fn edits_are_written_to_the_owning_file_and_preserve_other_bytes() {
        let dir = temp_dir("apply");
        let layout = write(
            &dir,
            "layout.kdl",
            "// keep this comment\nunknown-section {\n    keep me\n}\nlayout {\n    gaps 16 // old\n    background-color \"transparent\"\n}\n",
        );
        let root = write(
            &dir,
            "config.kdl",
            "include \"./layout.kdl\"\n\nlayout {\n    gaps 8\n}\n",
        );
        let set = ConfigSet::load(&root).unwrap();

        let patches = set
            .apply(&[
                Edit::new("layout.gaps", "20"),
                Edit::string("layout.background-color", "#000000"),
            ])
            .unwrap();
        assert_eq!(patches.len(), 2);
        let root_patch = patches.iter().find(|patch| patch.path == root).unwrap();
        assert!(root_patch.after.contains("gaps 20"));
        let layout_patch = patches.iter().find(|patch| patch.path == layout).unwrap();
        assert!(layout_patch.after.contains("// keep this comment"));
        assert!(layout_patch.after.contains("background-color \"#000000\""));
        assert!(layout_patch.after.contains("gaps 16"));
        assert!(
            layout_patch
                .after
                .contains("unknown-section {\n    keep me\n}"),
            "unknown sections must survive"
        );
    }

    #[test]
    fn disabling_a_flag_removes_every_definition() {
        let dir = temp_dir("flag");
        let first = write(
            &dir,
            "first.kdl",
            "prefer-no-csd\nlayout {\n    gaps 2\n}\n",
        );
        let second = write(&dir, "second.kdl", "prefer-no-csd\n");
        let root = write(
            &dir,
            "config.kdl",
            "include \"./first.kdl\"\ninclude \"./second.kdl\"\n",
        );
        let set = ConfigSet::load(&root).unwrap();
        assert_eq!(set.value("prefer-no-csd").unwrap().as_deref(), Some("true"));

        let patches = set.apply(&[Edit::flag("prefer-no-csd", false)]).unwrap();
        assert_eq!(patches.len(), 2);
        assert!(patches.iter().all(|patch| {
            !patch
                .after
                .lines()
                .any(|line| line.trim() == "prefer-no-csd")
        }));
        let _ = (first, second);
    }

    #[test]
    fn a_new_setting_goes_to_the_file_that_owns_the_block() {
        let dir = temp_dir("target");
        let layout = write(&dir, "layout.kdl", "layout {\n    gaps 16\n}\n");
        let root = write(&dir, "config.kdl", "include \"./layout.kdl\"\n");
        let set = ConfigSet::load(&root).unwrap();

        let patches = set.apply(&[Edit::flag("layout.shadow.off", true)]).unwrap();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].path, layout);
        assert!(patches[0].after.contains("shadow"));
    }

    #[test]
    fn missing_includes_fail_unless_they_are_optional() {
        let dir = temp_dir("missing");
        let root = write(&dir, "config.kdl", "include \"./absent.kdl\"\n");
        assert!(ConfigSet::load(&root).is_err());

        let root = write(
            &dir,
            "config.kdl",
            "include optional=true \"./absent.kdl\"\nlayout {\n    gaps 1\n}\n",
        );
        let set = ConfigSet::load(&root).unwrap();
        assert_eq!(set.files.len(), 1);
        assert_eq!(set.value("layout.gaps").unwrap().as_deref(), Some("1"));
    }

    #[test]
    fn animation_springs_are_read_and_written_inside_their_block() {
        let dir = temp_dir("spring");
        let root = write(
            &dir,
            "config.kdl",
            "animations {\n    window-movement {\n        spring damping-ratio=1.0 stiffness=800 epsilon=0.0001\n    }\n}\n",
        );
        let set = ConfigSet::load(&root).unwrap();
        let path = "animations.window-movement.spring";
        assert_eq!(
            set.value(path).unwrap().as_deref(),
            Some("damping-ratio=1.0 stiffness=800 epsilon=0.0001")
        );
        let patches = set
            .apply(&[Edit::raw(
                path,
                "damping-ratio=0.8 stiffness=900 epsilon=0.001",
            )])
            .unwrap();
        assert_eq!(patches.len(), 1);
        let after = &patches[0].after;
        assert!(after.contains("window-movement {"), "{after}");
        assert!(after.contains("damping-ratio=0.8"), "{after}");
        assert!(!after.contains("damping-ratio=1.0"), "{after}");
    }

    #[test]
    fn palette_settings_are_overridden_in_the_root_not_rewritten() {
        let dir = temp_dir("palette-override");
        let palette = write(
            &dir,
            "noctalia.kdl",
            "layout {\n    focus-ring {\n        active-color \"#e4a067\"\n    }\n}\n",
        );
        let root = write(&dir, "config.kdl", "include \"noctalia.kdl\"\n");
        let set = ConfigSet::load(&root).unwrap();
        let patches = set
            .apply(&[Edit::string("layout.focus-ring.active-color", "#112233")])
            .unwrap();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].path, root);
        assert!(
            patches[0].after.contains("active-color \"#112233\""),
            "{}",
            patches[0].after
        );
        let validation = crate::validate(&patches[0].after);
        assert!(validation.ok(), "{:?}", validation.errors);
        assert_eq!(
            std::fs::read_to_string(&palette).unwrap(),
            "layout {\n    focus-ring {\n        active-color \"#e4a067\"\n    }\n}\n"
        );
        std::fs::write(&root, &patches[0].after).unwrap();
        let reloaded = ConfigSet::load(&root).unwrap();
        assert_eq!(
            reloaded
                .value("layout.focus-ring.active-color")
                .unwrap()
                .as_deref(),
            Some("#112233")
        );
    }

    #[test]
    fn new_keys_avoid_the_generated_palette_file() {
        let dir = temp_dir("palette-target");
        let layout = write(&dir, "layout.kdl", "layout {\n    gaps 16\n}\n");
        let palette = write(
            &dir,
            "noctalia.kdl",
            "layout {\n    focus-ring {\n        active-color \"#ffffff\"\n    }\n}\n",
        );
        let root = write(
            &dir,
            "config.kdl",
            "include \"layout.kdl\"\ninclude \"noctalia.kdl\"\n",
        );
        let set = ConfigSet::load(&root).unwrap();
        assert_eq!(
            set.target("layout.empty-workspace-above-first").unwrap(),
            set.files
                .iter()
                .position(|file| file.path == layout)
                .unwrap()
        );
        assert_ne!(
            set.target("layout.empty-workspace-above-first").unwrap(),
            set.files
                .iter()
                .position(|file| file.path == palette)
                .unwrap()
        );
    }

    #[test]
    fn repeatable_edits_rewrite_the_whole_ordered_list() {
        let dir = temp_dir("repeatable");
        let root = write(
            &dir,
            "config.kdl",
            "debug {\n    ignore-drm-device \"/dev/a\"\n    render-drm-device \"/dev/render\"\n    ignore-drm-device \"/dev/b\"\n}\n",
        );
        let set = ConfigSet::load(&root).unwrap();
        assert_eq!(
            set.value("debug.ignore-drm-device").unwrap().as_deref(),
            Some("/dev/a\n/dev/b")
        );

        let patches = set
            .apply(&[Edit::list("debug.ignore-drm-device", ["/dev/x", "/dev/y"])])
            .unwrap();
        assert_eq!(patches.len(), 1);
        let after = &patches[0].after;
        assert!(
            !after.contains("/dev/a") && !after.contains("/dev/b"),
            "{after}"
        );
        assert_eq!(
            crate::nodes::repeated_values(after, "debug.ignore-drm-device").unwrap(),
            ["/dev/x", "/dev/y"]
        );
        assert!(after.contains("/dev/render"));
        niri_config::Config::parse_mem(after).expect("the result parses");
    }

    #[test]
    fn repeatable_edits_across_includes_have_one_owner() {
        let dir = temp_dir("repeatable-includes");
        let included = write(
            &dir,
            "debug.kdl",
            "debug {\n    ignore-drm-device \"/dev/a\"\n    ignore-drm-device \"/dev/b\"\n}\n",
        );
        let root = write(
            &dir,
            "config.kdl",
            "include \"./debug.kdl\"\ndebug {\n    ignore-drm-device \"/dev/c\"\n}\n",
        );
        let path = "debug.ignore-drm-device";
        let set = ConfigSet::load(&root).unwrap();
        assert_eq!(
            set.value(path).unwrap().as_deref(),
            Some("/dev/a\n/dev/b\n/dev/c")
        );

        // Editing an entry that lives in the non-owner file does not duplicate
        // the entries of either file. (niri rejects two `debug` blocks, so the
        // tree is not a valid config; apply must still be exact and idempotent
        // while a user consolidates it.)
        let patches = set
            .apply(&[Edit::list(path, ["/dev/a", "/dev/b9", "/dev/c"])])
            .unwrap();
        assert_eq!(patches.len(), 2, "both files are rewritten");
        let included_patch = patches.iter().find(|patch| patch.path == included).unwrap();
        assert!(!included_patch.after.contains("ignore-drm-device"));
        for patch in &patches {
            std::fs::write(&patch.path, &patch.after).unwrap();
        }
        let reloaded = ConfigSet::load(&root).unwrap();
        assert_eq!(
            reloaded.value(path).unwrap().as_deref(),
            Some("/dev/a\n/dev/b9\n/dev/c")
        );
        assert!(crate::validate(&reloaded.merged_text()).ok());

        // Removing an entry that lived in the non-owner file really removes it.
        let patches = reloaded
            .apply(&[Edit::list(path, ["/dev/b9", "/dev/c"])])
            .unwrap();
        for patch in &patches {
            std::fs::write(&patch.path, &patch.after).unwrap();
        }
        let reloaded = ConfigSet::load(&root).unwrap();
        assert_eq!(
            reloaded.value(path).unwrap().as_deref(),
            Some("/dev/b9\n/dev/c")
        );
        assert!(!reloaded.merged_text().contains("/dev/a"));
    }

    #[test]
    fn repeated_keys_resolve_last_and_edits_touch_only_the_last() {
        let dir = temp_dir("duplicates");
        let root = write(
            &dir,
            "config.kdl",
            "layout {\n    gaps 4\n}\nlayout {\n    gaps 12\n}\n",
        );
        let set = ConfigSet::load(&root).unwrap();
        assert_eq!(set.value("layout.gaps").unwrap().as_deref(), Some("12"));

        let patches = set.apply(&[Edit::new("layout.gaps", "8")]).unwrap();
        assert_eq!(patches.len(), 1);
        let after = &patches[0].after;
        assert_eq!(
            after.matches("gaps 4").count(),
            1,
            "the shadowed definition is kept: {after}"
        );
        assert_eq!(after.matches("gaps 8").count(), 1, "{after}");
        let gaps: Vec<&str> = after
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("gaps "))
            .collect();
        assert_eq!(gaps, ["gaps 4", "gaps 8"], "only the second is edited");
        std::fs::write(&root, after).unwrap();
        let reloaded = ConfigSet::load(&root).unwrap();
        assert_eq!(reloaded.value("layout.gaps").unwrap().as_deref(), Some("8"));
    }

    #[test]
    fn identical_repeated_keys_edit_only_the_second() {
        let dir = temp_dir("duplicates-identical");
        let root = write(&dir, "config.kdl", "layout {\n    gaps 4\n    gaps 4\n}\n");
        let set = ConfigSet::load(&root).unwrap();

        let patches = set.apply(&[Edit::new("layout.gaps", "8")]).unwrap();
        assert_eq!(patches.len(), 1);
        assert_eq!(
            patches[0].after, "layout {\n    gaps 4\n    gaps 8\n}\n",
            "the first occurrence keeps its value"
        );
    }

    #[test]
    fn special_blocks_use_the_last_definition_across_files() {
        let dir = temp_dir("widths");
        write(
            &dir,
            "first.kdl",
            "layout {\n    default-column-width { proportion 0.5; }\n}\n",
        );
        let root = write(
            &dir,
            "config.kdl",
            "include \"first.kdl\"\nlayout {\n    default-column-width { fixed 800; }\n}\n",
        );
        let set = ConfigSet::load(&root).unwrap();
        assert_eq!(
            set.value("layout.default-column-width").unwrap().as_deref(),
            Some("fixed 800")
        );
    }

    #[test]
    fn paired_switches_reflect_off_and_clear_the_opposite_key() {
        let dir = temp_dir("paired");
        let layout = write(
            &dir,
            "layout.kdl",
            "layout {\n    border {\n        off\n        width 4\n    }\n    shadow {\n        on\n        off\n    }\n}\n",
        );
        let root = write(&dir, "config.kdl", "include \"./layout.kdl\"\n");
        let set = ConfigSet::load(&root).unwrap();

        assert_eq!(
            set.switch_value("layout.border.on").unwrap().as_deref(),
            Some("false")
        );
        assert_eq!(
            set.switch_value("layout.shadow.on").unwrap().as_deref(),
            Some("false")
        );
        assert_eq!(
            set.switch_value("layout.focus-ring.on").unwrap().as_deref(),
            Some("true")
        );

        let edits = switch_edits("layout.border.on", true).unwrap();
        let patches = set.apply(&edits).unwrap();
        let after = &patches[0].after;
        assert!(after.contains("on"));
        // Only the shadow block keeps its own off key.
        assert_eq!(after.lines().filter(|line| line.trim() == "off").count(), 1);
        std::fs::write(&layout, after).unwrap();
        let reloaded = ConfigSet::load(&root).unwrap();
        assert_eq!(
            reloaded
                .switch_value("layout.border.on")
                .unwrap()
                .as_deref(),
            Some("true")
        );
    }

    #[test]
    fn outputs_are_discovered_across_included_files() {
        let dir = temp_dir("outputs");
        write(
            &dir,
            "display.kdl",
            "output \"DP-1\" {\n    scale 1.5\n    hdr mode=\"hybrid\" {\n        reference-luminance 300\n    }\n}\n",
        );
        let root = write(&dir, "config.kdl", "include \"./display.kdl\"\n");
        let set = ConfigSet::load(&root).unwrap();

        let names = crate::output_names(&set.merged_text()).unwrap();
        assert!(names.iter().any(|name| name == "DP-1"));
        assert_eq!(
            set.value("output \"DP-1\".scale").unwrap().as_deref(),
            Some("1.5")
        );
        assert_eq!(
            set.value("output \"DP-1\".hdr.mode").unwrap().as_deref(),
            Some("hybrid")
        );
    }
}
