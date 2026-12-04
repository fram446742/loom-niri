//! Reservation values for the panel edges.
//!
//! The values are applied through transparent layer-shell spacers owned by the
//! `listen` daemon (`crate::spacer`), so they die with the client and never
//! touch the user's niri config. The KDL editor below survives only for the
//! one-time migration that zeroes struts written by older releases.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use kdl::{KdlDocument, KdlDocumentFormat, KdlEntry};
use niri_ipc::Action;

use crate::config::{Panel, Side};
use crate::niri::NiriClient;

/// Marker in the stack cache dir recording that old managed KDL struts were
/// cleaned up. Migration runs at most once per user.
const MIGRATION_MARKER: &str = "struts-migrated-v1";

/// Apply strut updates to a niri KDL config string and return the new string.
///
/// Preserves everything else — top/bottom struts, comments, ordering, the
/// user's other `layout` settings, etc. Each `(Side, value)` is upserted into
/// `layout > struts > <left|right> N`, with our marker comment as the trailing
/// annotation so the values are obviously tool-managed.
///
/// If the document has no `layout` node we add one. Same for `struts`. If
/// either or both already exist we edit in place.
pub fn update_struts_in_kdl(kdl_text: &str, updates: &[(Side, i32)]) -> Result<String> {
    if updates.is_empty() {
        return Ok(kdl_text.to_string());
    }

    // Prefer a line-based edit of an existing `struts { ... }` block. A full
    // KDL round trip reflows trailing comments (it moves `gaps 16 // note` to
    // the next line), so we only parse/reformat when there is no block yet.
    if let Some(edited) = update_existing_struts_block(kdl_text, updates) {
        return Ok(edited);
    }

    // niri uses KDL v1 syntax (via the `knuffel` crate), not the v2 default
    // of the `kdl` crate. Use `parse_v1` for the input and `ensure_v1` +
    // `to_string` for the output so the round-trip stays in v1 form niri
    // can parse.
    let mut doc = KdlDocument::parse_v1(kdl_text)
        .map_err(|e| anyhow::anyhow!("failed to parse niri config as KDL: {e}"))?;

    // Ensure `layout > struts` exists with reasonable formatting. We seed any
    // missing scaffolding from a parsed template — that way KDL's own parser
    // gives us the right whitespace, terminator, and `before_children` glue
    // (constructing nested `KdlNode::new(...)`s manually produces ugly output
    // like `layout{` with no space).
    if doc.get("layout").is_none() {
        let scaffold = KdlDocument::parse_v1("layout {\n    struts {\n    }\n}\n")
            .expect("layout scaffold must be valid KDL");
        for node in scaffold.nodes() {
            doc.nodes_mut().push(node.clone());
        }
    }
    let layout = doc.get_mut("layout").expect("just ensured");
    let layout_children = layout.ensure_children();
    if layout_children.get("struts").is_none() {
        let scaffold = KdlDocument::parse_v1("    struts {\n    }\n")
            .expect("struts scaffold must be valid KDL");
        for node in scaffold.nodes() {
            layout_children.nodes_mut().push(node.clone());
        }
    }
    let struts = layout_children.get_mut("struts").expect("just ensured");
    let struts_children = struts.ensure_children();

    // When the struts block was just scaffolded its inner KdlDocument carries
    // whitespace in `leading`/`trailing` representing the gap between `{` and
    // `}`. Replace it with an explicit shape so per-node leading is the only
    // indentation that takes effect inside, and the closing `}` lines up with
    // the parent (`struts {` is itself indented 4 spaces, so `}` matches).
    if struts_children.nodes().is_empty() {
        struts_children.set_format(KdlDocumentFormat {
            leading: "\n".to_string(),
            trailing: "    ".to_string(),
        });
    }

    for (side, value) in updates {
        let key = match side {
            Side::Left => "left",
            Side::Right => "right",
        };
        upsert_managed_strut(struts_children, key, *value);
    }

    // Convert the document representation back to v1 syntax before
    // serializing, so niri (which only parses v1) can read the result.
    doc.ensure_v1();
    Ok(doc.to_string())
}

/// Splits a KDL line into (code, comment) at the first `//` outside a
/// string. Brace counting and key matching must ignore comments: a `}` in a
/// comment would otherwise end the block scan early and a `{` would inflate
/// its depth.
fn split_line_comment(line: &str) -> (&str, &str) {
    let bytes = line.as_bytes();
    let mut in_string = false;
    let mut escaped = false;
    for (index, byte) in bytes.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                in_string = false;
            }
        } else if *byte == b'"' {
            in_string = true;
        } else if *byte == b'/' && bytes.get(index + 1) == Some(&b'/') {
            return (&line[..index], &line[index..]);
        }
    }
    (line, "")
}

/// Edit the numbers inside an already multi-line `struts { ... }` block
/// without reparsing the whole document. Returns `None` when there is no such
/// block or it is written on one line; the caller then falls back to the KDL
/// path, which can scaffold.
fn update_existing_struts_block(kdl_text: &str, updates: &[(Side, i32)]) -> Option<String> {
    // Split on `\n` only: `str::lines` drops the `\r` of CRLF files and the
    // join would rewrite the whole file with LF endings.
    let lines: Vec<&str> = kdl_text.split('\n').collect();
    let start = lines.iter().position(|line| {
        let code = split_line_comment(line).0;
        code.trim_start().starts_with("struts") && code.contains('{')
    })?;
    // One-line `struts { ... }`: leave it to the KDL path, which rewrites the
    // node properly instead of inserting into the middle of the line.
    if split_line_comment(lines[start]).0.contains('}') {
        return None;
    }

    let mut depth = 0i32;
    let mut end = None;
    for (index, line) in lines.iter().enumerate().skip(start) {
        let code = split_line_comment(line).0;
        depth += code.matches('{').count() as i32;
        depth -= code.matches('}').count() as i32;
        if depth == 0 && index > start {
            end = Some(index);
            break;
        }
    }
    let mut end = end?;
    let crlf = lines[end].ends_with('\r');

    let mut out: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
    let child_indent = out[start + 1..end]
        .iter()
        .find_map(|line| {
            let code = split_line_comment(line).0;
            let trimmed = code.trim_start();
            (!trimmed.trim().is_empty()).then(|| code[..code.len() - trimmed.len()].to_owned())
        })
        .unwrap_or_else(|| {
            let code = split_line_comment(&out[start]).0;
            let trimmed = code.trim_start();
            format!("{}{}", &code[..code.len() - trimmed.len()], "    ")
        });

    for (side, value) in updates {
        let key = match side {
            Side::Left => "left",
            Side::Right => "right",
        };
        let mut replaced = false;
        for line in out.iter_mut().take(end).skip(start + 1) {
            let code = split_line_comment(line).0;
            let trimmed = code.trim_start();
            let Some(rest) = trimmed.strip_prefix(key) else {
                continue;
            };
            // The name must be followed by whitespace and a numeric token.
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let rest = rest.trim_start();
            if !rest.starts_with(|c: char| c == '-' || c == '+' || c.is_ascii_digit()) {
                continue;
            }
            // Replace the whole token (`264.5`, `-3`, `0x10`) rather than only
            // its digit prefix, keeping any trailing whitespace/comment.
            let value_start = code.len() - rest.len();
            let token_len = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let value_end = value_start + token_len;
            *line = format!("{}{value}{}", &line[..value_start], &line[value_end..]);
            replaced = true;
            break;
        }
        if !replaced {
            let ending = if crlf { "\r" } else { "" };
            out.insert(end, format!("{child_indent}{key} {value}{ending}"));
            end += 1;
        }
    }

    Some(out.join("\n"))
}

/// Set or replace the value of a `left`/`right` strut node. New nodes are
/// parsed from a marker-commented template (so KDL handles formatting). For
/// nodes that already exist we update only the integer value, leaving the
/// user's existing whitespace and any comments they wrote in place.
fn upsert_managed_strut(doc: &mut KdlDocument, key: &str, value: i32) {
    if let Some(existing) = doc.get_mut(key) {
        existing.entries_mut().clear();
        existing.push(KdlEntry::new(value as i128));
        return;
    }

    // New node: parse a template so spacing and terminator are handled by
    // KDL's own parser/serializer round-trip. v1 syntax for consistency
    // with niri's expectations (see `update_struts_in_kdl`).
    let template = format!("{key} {value}\n");
    let parsed = KdlDocument::parse_v1(&template)
        .expect("our own managed-strut template must always be valid KDL");
    let mut new_node = parsed
        .nodes()
        .first()
        .expect("template must contain exactly one node")
        .clone();

    // Match the leading indentation of an existing sibling so we line up with
    // siblings like `top 30` / `bottom 30`. KDL's `leading` field captures
    // *everything* between the previous terminator and the node — including
    // any leading newlines — so we want only the trailing run of spaces/tabs.
    // Default to 8 spaces (struts contents are at depth 2: layout > struts > X).
    let indent = doc
        .nodes()
        .iter()
        .find_map(|n| n.format().map(|f| f.leading.clone()))
        .as_deref()
        .map(line_indent_only)
        .unwrap_or_else(|| "        ".to_string());
    if let Some(format) = new_node.format_mut() {
        format.leading = indent;
    }

    doc.nodes_mut().push(new_node);
}

/// Strip everything up to (and including) the last newline in `s`, returning
/// just the trailing run of spaces/tabs that represents the line's indent.
fn line_indent_only(s: &str) -> String {
    s.rsplit('\n').next().unwrap_or(s).to_string()
}

/// Locate the compositor config file, Loom naming first. Honors
/// `LOOM_NIRI_CONFIG`/`NIRI_CONFIG`, then the first existing of
/// `<config>/loom-niri/config.kdl` and `<config>/niri/config.kdl`; defaults to
/// the Loom path so struts are not written into the upstream niri config.
pub fn locate_niri_config() -> Result<PathBuf> {
    if let Some(path) =
        std::env::var_os("LOOM_NIRI_CONFIG").or_else(|| std::env::var_os("NIRI_CONFIG"))
    {
        return Ok(PathBuf::from(path));
    }
    let base = dirs::config_dir().context("could not resolve XDG config dir")?;
    Ok(locate_in(&base))
}

fn locate_in(base: &Path) -> PathBuf {
    let loom = base.join("loom-niri/config.kdl");
    let root = if loom.exists() {
        loom
    } else {
        let niri = base.join("niri/config.kdl");
        if niri.exists() { niri } else { return loom }
    };
    config_with_struts(&root).unwrap_or(root)
}

/// Follow `include` lines to the file that actually holds the `struts` node,
/// so split configs are edited where niri reads them instead of appending a
/// second `layout` block to the top-level file (which niri rejects).
///
/// Preference: a file with `struts`, then a file with a `layout` node (the
/// KDL path appends `struts` inside it), then the root.
fn config_with_struts(root: &Path) -> Option<PathBuf> {
    fn visit(path: &Path, depth: usize, layout_fallback: &mut Option<PathBuf>) -> Option<PathBuf> {
        if depth > 8 {
            return None;
        }
        let doc = KdlDocument::parse_v1(&fs::read_to_string(path).ok()?).ok()?;
        let has_struts = doc.get("struts").is_some()
            || doc
                .get("layout")
                .and_then(|layout| layout.children())
                .is_some_and(|children| children.get("struts").is_some());
        if has_struts {
            return Some(path.to_path_buf());
        }
        if layout_fallback.is_none() && doc.get("layout").is_some() {
            *layout_fallback = Some(path.to_path_buf());
        }
        let parent = path.parent()?;
        for node in doc.nodes() {
            if node.name().value() != "include" {
                continue;
            }
            let Some(target) = node
                .entries()
                .first()
                .and_then(|entry| entry.value().as_string())
            else {
                continue;
            };
            if let Some(found) = visit(&parent.join(target), depth + 1, layout_fallback) {
                return Some(found);
            }
        }
        None
    }
    let mut layout_fallback = None;
    visit(root, 0, &mut layout_fallback).or(layout_fallback)
}

/// Write `content` to `path` atomically: write to a sibling temp file then
/// rename over the destination. Avoids leaving a half-written niri config if
/// the process is killed mid-write.
pub fn atomic_write(path: &Path, content: &str) -> Result<()> {
    let parent = path
        .parent()
        .context("config path has no parent directory")?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("config path has no file name")?;
    let tmp = parent.join(format!(".{file_name}.loom-sidepanels-stack.tmp"));
    fs::write(&tmp, content).with_context(|| format!("failed to write temp file {tmp:?}"))?;
    fs::rename(&tmp, path).with_context(|| format!("failed to rename {tmp:?} → {path:?}"))?;
    Ok(())
}

/// Compute the desired reserved-width values for each managed side.
///
/// `visible` counts the panel windows laid out on the *current* workspace, so
/// a non-sticky panel releases its reserved space when you switch away from
/// it instead of leaving a dead gutter on every workspace.
///
/// - Master switch off or side with `panel.enabled == false` → not managed.
/// - Side with `panel.strut == None` → overlay, no entry in result.
/// - Hidden side → the peeking sliver only (`base` or `peek`, whichever is wider), so the tape can
///   expand without running under the peek.
/// - Side with no visible windows → `panel.strut`.
/// - Side with visible windows → `panel.strut + panel.width`.
pub(crate) fn desired_struts(
    config: &crate::config::Config,
    visible: [usize; 2],
    hidden: [bool; 2],
) -> Vec<(Side, i32)> {
    if !config.enabled {
        return Vec::new();
    }
    let mut out = Vec::new();
    for side in Side::ALL {
        let panel: &Panel = config.panel(side);
        if !panel.enabled {
            continue;
        }
        let Some(base) = panel.strut else { continue };
        let index = side as usize;
        let value = if hidden[index] {
            // niri keeps at least a quarter of a floating window (max 75px)
            // on screen, so a smaller `peek` is effectively clamped.
            let min_on_screen = (panel.width as f64 / 4.).clamp(10., 75.) as i32;
            base.max(panel.peek.max(min_on_screen))
        } else if visible[index] == 0 {
            base
        } else {
            base + panel.width
        };
        // A layer-shell zone cannot be negative; such a value used to extend
        // the working area past the edge, which has no layer-shell equivalent.
        if value > 0 {
            out.push((side, value));
        }
    }
    out
}

/// Zero the left/right struts older releases wrote into the user's niri
/// config, once. Only sides the stack manages (`strut` set) are touched;
/// top/bottom and hand-written struts are preserved.
///
/// Returns whether the config file was rewritten.
pub fn migrate_legacy_struts<C: NiriClient>(
    config: &crate::config::Config,
    cache_dir: &Path,
    socket: &mut C,
) -> Result<bool> {
    let path = locate_niri_config()?;
    migrate_legacy_struts_at(config, cache_dir, &path, socket)
}

pub(crate) fn migrate_legacy_struts_at<C: NiriClient>(
    config: &crate::config::Config,
    cache_dir: &Path,
    path: &Path,
    socket: &mut C,
) -> Result<bool> {
    let marker = cache_dir.join(MIGRATION_MARKER);
    if marker.exists() {
        return Ok(false);
    }

    let updates: Vec<(Side, i32)> = Side::ALL
        .iter()
        .filter(|side| config.panel(**side).strut.is_some())
        .map(|side| (*side, 0))
        .collect();
    let mut wrote = false;
    if !updates.is_empty() && path.exists() {
        for file in config_files(path) {
            let Ok(current) = fs::read_to_string(&file) else {
                continue;
            };
            // Only touch an existing multi-line `struts { ... }` block: never
            // scaffold a node, reflow the document, or reload niri for a no-op.
            if let Some(new_content) = update_existing_struts_block(&current, &updates)
                && new_content != current
            {
                atomic_write(&file, &new_content)?;
                wrote = true;
            }
        }
    }

    if wrote && let Err(e) = socket.send_action(Action::LoadConfigFile { path: None }) {
        eprintln!("loom-sidepanels-stack: failed to ask niri to reload config: {e}");
    }

    // Written last so an interrupted migration simply runs again next time.
    fs::write(&marker, b"").with_context(|| format!("failed to write {marker:?}"))?;
    Ok(wrote)
}

/// The main config plus every `include` it reaches, resolved relative to the
/// including file. Mirrors niri's include syntax closely enough for migration.
fn config_files(path: &Path) -> Vec<PathBuf> {
    let mut files = vec![path.to_path_buf()];
    let mut seen = std::collections::BTreeSet::new();
    seen.insert(path.to_path_buf());
    let mut index = 0;
    while index < files.len() {
        let current = files[index].clone();
        index += 1;
        let Ok(body) = fs::read_to_string(&current) else {
            continue;
        };
        let base = current.parent().unwrap_or_else(|| Path::new("."));
        for line in body.lines() {
            let line = line.trim();
            let Some(rest) = line.strip_prefix("include") else {
                continue;
            };
            let rest = rest.trim();
            let rest = rest
                .strip_prefix("optional=true")
                .map(str::trim)
                .unwrap_or(rest);
            let token = rest.split_whitespace().next().unwrap_or("");
            let token = token.trim_matches('"');
            if token.is_empty() {
                continue;
            }
            let candidate = base.join(token);
            if candidate.is_file() && seen.insert(candidate.clone()) {
                files.push(candidate);
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn locate_in_prefers_the_loom_config() {
        let dir = tempdir().unwrap();
        let base = dir.path();
        assert_eq!(locate_in(base), base.join("loom-niri/config.kdl"));

        std::fs::create_dir_all(base.join("niri")).unwrap();
        std::fs::write(base.join("niri/config.kdl"), "").unwrap();
        assert_eq!(locate_in(base), base.join("niri/config.kdl"));

        std::fs::create_dir_all(base.join("loom-niri")).unwrap();
        std::fs::write(base.join("loom-niri/config.kdl"), "").unwrap();
        assert_eq!(locate_in(base), base.join("loom-niri/config.kdl"));
    }

    #[test]
    fn locate_in_follows_includes_to_the_file_with_struts() {
        // Given: a split config whose top-level file only includes sections.
        let dir = tempdir().unwrap();
        let base = dir.path();
        let root = base.join("loom-niri");
        fs::create_dir_all(root.join("cfg")).unwrap();
        fs::write(root.join("config.kdl"), "include \"./cfg/layout.kdl\"\n").unwrap();
        fs::write(
            root.join("cfg/layout.kdl"),
            "layout {\n    struts {\n        right 0\n    }\n}\n",
        )
        .unwrap();

        // When: we locate the config to edit.
        let found = locate_in(base);

        // Then: we point at the included file, not the top-level one — a
        // second `layout` node in config.kdl would make niri reject it.
        assert_eq!(found, root.join("cfg/layout.kdl"));
    }

    #[test]
    fn locate_in_falls_back_to_the_included_layout_file() {
        // Given: a split config where the included file has `layout` but no
        // `struts` yet.
        let dir = tempdir().unwrap();
        let base = dir.path();
        let root = base.join("loom-niri");
        fs::create_dir_all(root.join("cfg")).unwrap();
        fs::write(root.join("config.kdl"), "include \"./cfg/layout.kdl\"\n").unwrap();
        fs::write(root.join("cfg/layout.kdl"), "layout {\n    gaps 16\n}\n").unwrap();

        // When/Then: we target the included layout file, so the KDL path can
        // append struts inside its existing `layout` node; the root keeps only
        // its include line.
        assert_eq!(locate_in(base), root.join("cfg/layout.kdl"));
    }

    #[test]
    fn locate_in_prefers_a_struts_file_over_a_layout_fallback() {
        let dir = tempdir().unwrap();
        let base = dir.path();
        let root = base.join("loom-niri");
        fs::create_dir_all(root.join("cfg")).unwrap();
        fs::write(
            root.join("config.kdl"),
            "include \"./cfg/a.kdl\"\ninclude \"./cfg/b.kdl\"\n",
        )
        .unwrap();
        fs::write(root.join("cfg/a.kdl"), "layout {\n    gaps 16\n}\n").unwrap();
        fs::write(
            root.join("cfg/b.kdl"),
            "layout {\n    struts {\n        right 0\n    }\n}\n",
        )
        .unwrap();

        assert_eq!(locate_in(base), root.join("cfg/b.kdl"));
    }

    #[test]
    fn adding_struts_to_a_split_config_edits_the_included_layout_file() {
        let dir = tempdir().unwrap();
        let base = dir.path();
        let root = base.join("loom-niri");
        fs::create_dir_all(root.join("cfg")).unwrap();
        let root_text = "include \"./cfg/layout.kdl\"\n";
        fs::write(root.join("config.kdl"), root_text).unwrap();
        let layout = root.join("cfg/layout.kdl");
        fs::write(&layout, "layout {\n    gaps 16\n}\n").unwrap();

        let target = locate_in(base);
        assert_eq!(target, layout);
        let updated =
            update_struts_in_kdl(&fs::read_to_string(&target).unwrap(), &[(Side::Right, 410)])
                .unwrap();
        let doc = KdlDocument::parse_v1(&updated).unwrap();
        let struts = doc
            .get("layout")
            .unwrap()
            .children()
            .unwrap()
            .get("struts")
            .unwrap();
        assert_eq!(
            struts.children().unwrap().get("right").unwrap().entries()[0]
                .value()
                .as_integer(),
            Some(410)
        );
        // The root file is never touched.
        assert_eq!(
            fs::read_to_string(root.join("config.kdl")).unwrap(),
            root_text
        );
    }

    fn assert_left_right(kdl: &str, expected_left: i32, expected_right: i32) {
        let doc: KdlDocument = kdl.parse().expect("output must reparse cleanly");
        let layout = doc.get("layout").expect("layout block must exist");
        let struts = layout
            .children()
            .expect("layout must have children")
            .get("struts")
            .expect("struts node must exist");
        let struts_doc = struts.children().expect("struts must have children");
        let l = struts_doc.get("left").unwrap().entries()[0]
            .value()
            .as_integer()
            .unwrap();
        let r = struts_doc.get("right").unwrap().entries()[0]
            .value()
            .as_integer()
            .unwrap();
        assert_eq!(l, expected_left as i128);
        assert_eq!(r, expected_right as i128);
    }

    #[test]
    fn test_update_struts_in_empty_config_creates_layout_block() {
        // Given: an empty niri config with no layout block at all.
        let input = "";

        // When: we apply struts for both sides.
        let output = update_struts_in_kdl(input, &[(Side::Left, 100), (Side::Right, 200)]).unwrap();

        // Then: a layout > struts block is created with both values.
        assert_left_right(&output, 100, 200);
    }

    #[test]
    fn test_update_struts_no_updates_returns_input_unchanged() {
        // Given: a config that already has user content.
        let input = "input-binds {\n    Mod+Q { quit; }\n}\n";

        // When: we call with no updates.
        let output = update_struts_in_kdl(input, &[]).unwrap();

        // Then: the output is exactly the input — never touch the file when
        // the caller has nothing to apply.
        assert_eq!(output, input);
    }

    #[test]
    fn test_update_struts_preserves_top_and_bottom_struts() {
        // Given: an existing layout block with the user's own top/bottom struts.
        let input = "layout {\n    struts {\n        top 50\n        bottom 30\n    }\n}\n";

        // When: we set left/right.
        let output = update_struts_in_kdl(input, &[(Side::Left, 400), (Side::Right, 400)]).unwrap();

        // Then: top/bottom survive untouched alongside the new left/right.
        let doc: KdlDocument = output.parse().unwrap();
        let struts = doc
            .get("layout")
            .unwrap()
            .children()
            .unwrap()
            .get("struts")
            .unwrap()
            .children()
            .unwrap();
        assert_eq!(
            struts.get("top").unwrap().entries()[0]
                .value()
                .as_integer()
                .unwrap(),
            50
        );
        assert_eq!(
            struts.get("bottom").unwrap().entries()[0]
                .value()
                .as_integer()
                .unwrap(),
            30
        );
        assert_eq!(
            struts.get("left").unwrap().entries()[0]
                .value()
                .as_integer()
                .unwrap(),
            400
        );
        assert_eq!(
            struts.get("right").unwrap().entries()[0]
                .value()
                .as_integer()
                .unwrap(),
            400
        );
    }

    #[test]
    fn test_update_struts_preserves_unrelated_layout_settings() {
        // Given: a layout block with non-strut settings that we don't manage.
        let input = "layout {\n    gaps 16\n    center-focused-column \"never\"\n}\n";

        // When: we add a strut.
        let output = update_struts_in_kdl(input, &[(Side::Right, 400)]).unwrap();

        // Then: gaps and center-focused-column are still present.
        let doc: KdlDocument = output.parse().unwrap();
        let layout = doc.get("layout").unwrap().children().unwrap();
        assert!(
            layout.get("gaps").is_some(),
            "unrelated layout settings must survive"
        );
        assert!(layout.get("center-focused-column").is_some());
        assert_eq!(
            layout
                .get("struts")
                .unwrap()
                .children()
                .unwrap()
                .get("right")
                .unwrap()
                .entries()[0]
                .value()
                .as_integer()
                .unwrap(),
            400
        );
    }

    #[test]
    fn test_update_struts_replaces_existing_managed_value() {
        // Given: a config where we previously wrote `right 300`.
        let input = "layout {\n    struts {\n        right 300\n    }\n}\n";

        // When: we update right to 500.
        let output = update_struts_in_kdl(input, &[(Side::Right, 500)]).unwrap();

        // Then: the old value is gone, the new one is written, and we don't
        // append a duplicate `right` node.
        let doc: KdlDocument = output.parse().unwrap();
        let struts_doc = doc
            .get("layout")
            .unwrap()
            .children()
            .unwrap()
            .get("struts")
            .unwrap()
            .children()
            .unwrap();
        let right_count = struts_doc
            .nodes()
            .iter()
            .filter(|n| n.name().value() == "right")
            .count();
        assert_eq!(right_count, 1, "must not duplicate the `right` node");
        assert_eq!(
            struts_doc.get("right").unwrap().entries()[0]
                .value()
                .as_integer()
                .unwrap(),
            500
        );
    }

    #[test]
    fn test_update_struts_only_one_side() {
        // Given: an empty config.
        let input = "";

        // When: only the right side is updated (left is omitted from updates).
        let output = update_struts_in_kdl(input, &[(Side::Right, 400)]).unwrap();

        // Then: only the right strut is written; left is absent. We never
        // touch a side the caller didn't ask us to touch.
        let doc: KdlDocument = output.parse().unwrap();
        let struts_doc = doc
            .get("layout")
            .unwrap()
            .children()
            .unwrap()
            .get("struts")
            .unwrap()
            .children()
            .unwrap();
        assert!(struts_doc.get("right").is_some());
        assert!(
            struts_doc.get("left").is_none(),
            "left must remain unmanaged"
        );
    }

    #[test]
    fn test_update_struts_supports_negative_values() {
        // Given: an empty config and a request for a negative strut (extends
        // the workspace area past the screen edge — niri allows this).
        let input = "";

        // When: we apply the negative value.
        let output = update_struts_in_kdl(input, &[(Side::Left, -20)]).unwrap();

        // Then: the value is preserved as-is, including the sign.
        let doc: KdlDocument = output.parse().unwrap();
        let l = doc
            .get("layout")
            .unwrap()
            .children()
            .unwrap()
            .get("struts")
            .unwrap()
            .children()
            .unwrap()
            .get("left")
            .unwrap()
            .entries()[0]
            .value()
            .as_integer()
            .unwrap();
        assert_eq!(l, -20);
    }

    #[test]
    fn test_update_struts_round_trips_complex_config() {
        // Given: a realistic niri config snippet with multiple top-level
        // sections, comments, and existing user struts.
        let input = r#"
// User's niri config

input {
    keyboard {
        xkb {
            layout "us"
        }
    }
}

layout {
    gaps 16
    struts {
        top 30
        bottom 30
    }
    center-focused-column "always"
}

binds {
    Mod+Q { quit; }
}
"#;

        // When: we set left/right struts.
        let output = update_struts_in_kdl(input, &[(Side::Left, 400), (Side::Right, 400)]).unwrap();

        // Then: the entire document still parses and all original sections
        // (input, layout's gaps/center, binds) remain intact, with new
        // struts appended to the existing struts block.
        let doc: KdlDocument = output.parse().expect("output must still parse");
        assert!(
            doc.get("input").is_some(),
            "unrelated `input` section preserved"
        );
        assert!(
            doc.get("binds").is_some(),
            "unrelated `binds` section preserved"
        );
        let layout_children = doc.get("layout").unwrap().children().unwrap();
        assert!(layout_children.get("gaps").is_some());
        assert!(layout_children.get("center-focused-column").is_some());
        assert!(
            output.contains("// User's niri config"),
            "user comments must survive the round trip"
        );
        assert_left_right(&output, 400, 400);
    }

    #[test]
    fn migration_zeroes_only_managed_legacy_struts_once() {
        // Given: the shape an older release left behind, with the right side
        // managed and a hand-written left strut.
        let dir = tempdir().unwrap();
        let cfg = dir.path().join("config.kdl");
        let cache = dir.path().join("cache");
        fs::create_dir_all(&cache).unwrap();
        fs::write(
            &cfg,
            "layout {\n    struts {\n        left 5\n        right 10\n        top 30\n    }\n}\n",
        )
        .unwrap();
        let config = Config {
            right: Panel {
                enabled: true,
                strut: Some(10),
                ..Panel::default()
            },
            ..Config::default()
        };
        let mut socket = crate::test_utils::MockNiri::default();

        // When: the one-time migration runs.
        assert!(migrate_legacy_struts_at(&config, &cache, &cfg, &mut socket).unwrap());

        // Then: right is zeroed, the user's left/top survive, and niri was
        // asked to reload.
        let text = fs::read_to_string(&cfg).unwrap();
        assert!(text.contains("right 0"));
        assert!(text.contains("left 5"));
        assert!(text.contains("top 30"));
        assert_eq!(socket.sent_actions.len(), 1);
        assert!(cache.join(MIGRATION_MARKER).exists());

        // A later user edit is never fought: the marker stops migration.
        fs::write(&cfg, text.replace("right 0", "right 7")).unwrap();
        assert!(!migrate_legacy_struts_at(&config, &cache, &cfg, &mut socket).unwrap());
        assert!(fs::read_to_string(&cfg).unwrap().contains("right 7"));
    }

    #[test]
    fn migration_follows_includes_for_legacy_struts() {
        let dir = tempdir().unwrap();
        let cfg = dir.path().join("config.kdl");
        let include_dir = dir.path().join("cfg");
        fs::create_dir_all(&include_dir).unwrap();
        let layout = include_dir.join("layout.kdl");
        fs::write(&cfg, "include \"cfg/layout.kdl\"\n").unwrap();
        fs::write(
            &layout,
            "layout {\n    struts {\n        right 10\n    }\n}\n",
        )
        .unwrap();
        let cache = dir.path().join("cache");
        fs::create_dir_all(&cache).unwrap();
        let config = Config {
            right: Panel {
                enabled: true,
                strut: Some(10),
                ..Panel::default()
            },
            ..Config::default()
        };
        let mut socket = crate::test_utils::MockNiri::default();

        assert!(migrate_legacy_struts_at(&config, &cache, &cfg, &mut socket).unwrap());
        assert!(fs::read_to_string(&layout).unwrap().contains("right 0"));
        assert_eq!(
            fs::read_to_string(&cfg).unwrap(),
            "include \"cfg/layout.kdl\"\n"
        );
        assert_eq!(socket.sent_actions.len(), 1);
    }

    #[test]
    fn migration_leaves_unmanaged_sides_alone() {
        let dir = tempdir().unwrap();
        let cfg = dir.path().join("config.kdl");
        let cache = dir.path().join("cache");
        fs::create_dir_all(&cache).unwrap();
        let original = "layout {\n    struts {\n        left 40\n        right 40\n    }\n}\n";
        fs::write(&cfg, original).unwrap();
        let config = Config::default(); // no strut configured anywhere
        let mut socket = crate::test_utils::MockNiri::default();

        assert!(!migrate_legacy_struts_at(&config, &cache, &cfg, &mut socket).unwrap());
        assert_eq!(fs::read_to_string(&cfg).unwrap(), original);
        assert!(cache.join(MIGRATION_MARKER).exists());
        assert!(socket.sent_actions.is_empty());
    }

    #[test]
    fn migration_does_not_scaffold_a_config_without_struts() {
        let dir = tempdir().unwrap();
        let cfg = dir.path().join("config.kdl");
        let cache = dir.path().join("cache");
        fs::create_dir_all(&cache).unwrap();
        let original = "layout {\n    gaps 16 // keep me\n    background-color \"transparent\" // trailing\n}\n";
        fs::write(&cfg, original).unwrap();
        let config = Config {
            right: Panel {
                enabled: true,
                strut: Some(10),
                ..Panel::default()
            },
            ..Config::default()
        };
        let mut socket = crate::test_utils::MockNiri::default();

        // No `struts` block exists, so migration must not create one, reflow
        // the document, or reload niri.
        assert!(!migrate_legacy_struts_at(&config, &cache, &cfg, &mut socket).unwrap());
        assert_eq!(fs::read_to_string(&cfg).unwrap(), original);
        assert!(socket.sent_actions.is_empty());
        assert!(cache.join(MIGRATION_MARKER).exists());
    }

    #[test]
    fn migration_is_a_no_op_when_the_managed_strut_is_already_zero() {
        let dir = tempdir().unwrap();
        let cfg = dir.path().join("config.kdl");
        let cache = dir.path().join("cache");
        fs::create_dir_all(&cache).unwrap();
        let original = "layout {\n    struts {\n        right 0 // already clean\n    }\n}\n";
        fs::write(&cfg, original).unwrap();
        let config = Config {
            right: Panel {
                enabled: true,
                strut: Some(10),
                ..Panel::default()
            },
            ..Config::default()
        };
        let mut socket = crate::test_utils::MockNiri::default();

        assert!(!migrate_legacy_struts_at(&config, &cache, &cfg, &mut socket).unwrap());
        assert_eq!(fs::read_to_string(&cfg).unwrap(), original);
        assert!(socket.sent_actions.is_empty());
    }

    #[test]
    fn test_atomic_write_replaces_file_in_place() {
        // Given: an existing file with old contents.
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.kdl");
        fs::write(&path, "old").unwrap();

        // When: we atomic-write new content.
        atomic_write(&path, "new content").unwrap();

        // Then: the destination has the new content and no temp file remains.
        assert_eq!(fs::read_to_string(&path).unwrap(), "new content");
        let leftover_tmp = dir.path().join(".config.kdl.loom-sidepanels-stack.tmp");
        assert!(!leftover_tmp.exists(), "temp file must be renamed away");
    }

    use crate::config::{Config, Panel};

    #[test]
    fn test_desired_struts_no_managed_sides_returns_empty() {
        // Given: a config with `strut = None` on both sides (the user has
        // not opted in to managed struts at all).
        let config = Config::default();

        // When: we compute desired struts.
        let updates = desired_struts(&config, [0, 0], [false, false]);

        // Then: no entries — the helper short-circuits without touching
        // the niri config at all.
        assert!(updates.is_empty());
    }

    #[test]
    fn test_desired_struts_empty_panel_uses_base() {
        // Given: right panel managed with `strut = 20`, no windows visible.
        let mut config = Config::default();
        config.right = Panel {
            enabled: true,
            width: 400,
            strut: Some(20),
            ..Panel::default()
        };

        // When: we compute desired struts.
        let updates = desired_struts(&config, [0, 0], [false, false]);

        // Then: just the base value — no panel.width added because there's
        // nothing in the panel.
        assert_eq!(updates, vec![(Side::Right, 20)]);
    }

    #[test]
    fn test_desired_struts_non_empty_panel_adds_width() {
        // Given: right panel managed with `strut = 20`, one visible window.
        let mut config = Config::default();
        config.right = Panel {
            enabled: true,
            width: 400,
            strut: Some(20),
            ..Panel::default()
        };

        // When: we compute desired struts.
        let updates = desired_struts(&config, [0, 1], [false, false]);

        // Then: 20 + 400 = 420. Panel windows + base padding.
        assert_eq!(updates, vec![(Side::Right, 420)]);
    }

    #[test]
    fn test_desired_struts_only_includes_managed_sides() {
        // Given: left managed (strut Some), right unmanaged (strut None).
        let mut config = Config::default();
        config.left = Panel {
            enabled: true,
            width: 400,
            strut: Some(0),
            ..Panel::default()
        };
        config.right = Panel {
            enabled: true,
            width: 400,
            strut: None,
            ..Panel::default()
        };

        // When: we compute desired struts with windows on both sides.
        let updates = desired_struts(&config, [1, 1], [false, false]);

        // Then: only the left entry. Right is left untouched in niri's
        // config — the user owns it.
        assert_eq!(updates, vec![(Side::Left, 400)]);
    }

    #[test]
    fn test_desired_struts_release_when_no_window_is_on_this_workspace() {
        // Given: right panel managed with one tracked window, but the user
        // switched to a workspace where none of its windows are visible.
        let mut config = Config::default();
        config.right = Panel {
            enabled: true,
            width: 400,
            strut: Some(10),
            ..Panel::default()
        };

        // When: the visible count is zero for this workspace.
        let updates = desired_struts(&config, [0, 0], [false, false]);

        // Then: the gutter collapses to the base instead of reserving
        // 410px on a workspace that has no panel.
        assert_eq!(updates, vec![(Side::Right, 10)]);
    }

    #[test]
    fn test_update_struts_keeps_every_other_byte_of_an_existing_block() {
        // Given: the shape of the live split config — trailing comments on
        // neighbouring nodes and inside the struts block.
        let input = "    layout {\n        gaps 16 // Gap between windows\n        shadow {\n            on\n        }\n\n        struts {\n            left 0\n            right 0 // reserved by the panel\n            top 0\n            bottom 0\n        }\n    }\n";

        // When: we set the right strut.
        let output = update_struts_in_kdl(input, &[(Side::Right, 410)]).unwrap();

        // Then: only the number changed; comments stayed on their lines.
        assert_eq!(
            output,
            input.replace("right 0 // reserved", "right 410 // reserved")
        );
    }

    #[test]
    fn test_update_struts_inserts_missing_side_inside_existing_block() {
        let input = "layout {\n    struts {\n        top 30\n    }\n}\n";

        let output = update_struts_in_kdl(input, &[(Side::Left, 12)]).unwrap();

        assert_eq!(
            output,
            "layout {\n    struts {\n        top 30\n        left 12\n    }\n}\n"
        );
    }

    #[test]
    fn test_struts_editor_ignores_braces_in_comments() {
        // Given: a `}` inside a comment on an earlier node. A naive brace
        // count ends the block there, fails to see the existing `right`, and
        // inserts a duplicate (knuffel rejects duplicates).
        let input = "layout {\n    struts {\n        top 0 // fixed }\n        right 0\n    }\n}\n";

        let output = update_struts_in_kdl(input, &[(Side::Right, 410)]).unwrap();

        assert_eq!(
            output,
            "layout {\n    struts {\n        top 0 // fixed }\n        right 410\n    }\n}\n"
        );
        assert_eq!(output.matches("right").count(), 1);
    }

    #[test]
    fn test_struts_editor_inserts_inside_a_block_with_a_brace_comment() {
        // Given: a comment containing `}` and no managed key yet.
        let input = "layout {\n    struts {\n        top 0 // fixed }\n    }\n}\n";

        let output = update_struts_in_kdl(input, &[(Side::Right, 410)]).unwrap();

        // Then: the new node lands inside the block, before its closing brace.
        assert_eq!(
            output,
            "layout {\n    struts {\n        top 0 // fixed }\n        right 410\n    }\n}\n"
        );
        assert_eq!(output.matches("right").count(), 1);
    }

    #[test]
    fn test_struts_editor_falls_back_for_a_one_line_block() {
        // Given: a `struts { ... }` block written on one line (KDL v1 needs
        // the `;` between the node and the closing brace).
        let input = "layout {\n    struts { top 0; }\n}\n";

        // Then: the surgical path refuses it instead of inserting mid-line.
        assert!(update_existing_struts_block(input, &[(Side::Right, 410)]).is_none());

        // And: the KDL fallback rewrites it without duplicating the node.
        let output = update_struts_in_kdl(input, &[(Side::Right, 410)]).unwrap();
        let doc = KdlDocument::parse_v1(&output).unwrap();
        let struts = doc
            .get("layout")
            .unwrap()
            .children()
            .unwrap()
            .get("struts")
            .unwrap();
        let right: Vec<_> = struts
            .children()
            .unwrap()
            .nodes()
            .iter()
            .filter(|node| node.name().value() == "right")
            .collect();
        assert_eq!(right.len(), 1);
        assert_eq!(right[0].entries()[0].value().as_integer(), Some(410));

        // A genuinely invalid one-liner is rejected rather than corrupted.
        let invalid = "layout { struts { top 0 } }\n";
        assert!(update_existing_struts_block(invalid, &[(Side::Right, 410)]).is_none());
        assert!(update_struts_in_kdl(invalid, &[(Side::Right, 410)]).is_err());
    }

    #[test]
    fn test_struts_editor_replaces_the_whole_numeric_token() {
        // Given: a float value (niri only accepts integers).
        let input = "layout {\n    struts {\n        right 264.5 // keep\n    }\n}\n";

        let output = update_struts_in_kdl(input, &[(Side::Right, 410)]).unwrap();

        // Then: the whole token is replaced, not just its digit prefix.
        assert_eq!(output, input.replace("264.5", "410"));
        assert!(!output.contains("410.5"));
    }

    #[test]
    fn test_struts_editor_preserves_crlf() {
        let input = "layout {\r\n    struts {\r\n        right 0 // keep\r\n    }\r\n}\r\n";

        let output = update_struts_in_kdl(input, &[(Side::Right, 410)]).unwrap();

        assert_eq!(output, input.replace("right 0", "right 410"));
        assert!(output.contains("\r\n"));

        // Inserting a missing side must also use the file's CRLF ending.
        let input = "layout {\r\n    struts {\r\n        top 0\r\n    }\r\n}\r\n";
        let output = update_struts_in_kdl(input, &[(Side::Right, 410)]).unwrap();
        assert_eq!(
            output,
            "layout {\r\n    struts {\r\n        top 0\r\n        right 410\r\n    }\r\n}\r\n"
        );
    }

    #[test]
    fn test_update_struts_lowers_value_when_panel_empties() {
        // Given: niri config where we previously wrote a non-empty-panel
        // strut value of 500 (= 100 base + 400 panel width).
        let input = "layout {\n    struts {\n        left 500\n    }\n}\n";

        // When: we update with the empty-panel value (just the base).
        let output = update_struts_in_kdl(input, &[(Side::Left, 100)]).unwrap();

        // Then: the strut comes down to the base. This is the
        // toggle-window-out → reorder → sync path. Catches a regression
        // where the value would only ever go *up* but not back down.
        let doc: KdlDocument = output.parse().unwrap();
        let l = doc
            .get("layout")
            .unwrap()
            .children()
            .unwrap()
            .get("struts")
            .unwrap()
            .children()
            .unwrap()
            .get("left")
            .unwrap()
            .entries()[0]
            .value()
            .as_integer()
            .unwrap();
        assert_eq!(l, 100, "value must come back down when panel empties");
    }

    #[test]
    fn test_desired_struts_hidden_panel_reserves_only_the_visible_peek() {
        // Given: a hidden right panel with a 10px peek. niri clamps floating
        // windows to keep at least a quarter of their width (max 75px) on
        // screen, so the peek that actually shows is 75px for a 400px panel.
        let mut config = Config::default();
        config.right = Panel {
            enabled: true,
            width: 400,
            peek: 10,
            strut: Some(10),
            ..Panel::default()
        };

        // When/Then: the tape stops where the peeking sliver starts, not at
        // the base 10px (which would run under the sliver).
        assert_eq!(
            desired_struts(&config, [0, 0], [false, true]),
            vec![(Side::Right, 75)]
        );
        // A peek wider than niri's minimum is honoured as-is.
        config.right.peek = 120;
        assert_eq!(
            desired_struts(&config, [0, 0], [false, true]),
            vec![(Side::Right, 120)]
        );
    }

    #[test]
    fn test_desired_struts_supports_zero_and_negative_base() {
        // Given: right panel with strut = 0 (just panel width, no padding)
        // and one visible window. niri allows negative struts too — they
        // extend the working area past the screen edge.
        let mut config = Config::default();
        config.right = Panel {
            enabled: true,
            width: 400,
            strut: Some(0),
            ..Panel::default()
        };

        // When/Then: zero base, non-empty → just panel.width.
        assert_eq!(
            desired_struts(&config, [0, 1], [false, false]),
            vec![(Side::Right, 400)]
        );

        // And: a negative base cannot be a layer-shell zone, so it releases
        // the edge instead of extending past it.
        config.right.strut = Some(-50);
        assert!(desired_struts(&config, [0, 0], [false, false]).is_empty());
    }

    #[test]
    fn test_desired_struts_disabled_panel_releases_the_edge() {
        let mut config = Config::default();
        config.right = Panel {
            enabled: true,
            width: 400,
            strut: Some(10),
            ..Panel::default()
        };
        assert_eq!(
            desired_struts(&config, [0, 1], [false, false]),
            vec![(Side::Right, 410)]
        );

        config.right.enabled = false;
        assert!(desired_struts(&config, [0, 1], [false, false]).is_empty());
    }

    #[test]
    fn test_desired_struts_master_switch_releases_both_edges() {
        let mut config = Config::default();
        config.left = Panel {
            enabled: true,
            width: 400,
            strut: Some(0),
            ..Panel::default()
        };
        config.right = Panel {
            enabled: true,
            width: 400,
            strut: Some(0),
            ..Panel::default()
        };
        assert_eq!(desired_struts(&config, [1, 1], [false, false]).len(), 2);

        config.enabled = false;
        assert!(desired_struts(&config, [1, 1], [false, false]).is_empty());
    }
}
