//! `loom-settings`: text-preserving settings for niri's KDL config.
//!
//! The model never re-serializes the config. It scans the original text,
//! remembers where each `key value` lives inside its block, and rewrites only
//! the lines it needs to change. Comments, blank lines, indentation and
//! unrelated settings survive untouched, which keeps diffs minimal and lets
//! users keep hand-written config files in version control.
//!
//! Two entry points share this model:
//!
//! - `loom-settings` (GTK4, feature `gui`) renders a small settings window.
//! - `loom-settingsctl` applies single settings from a script.

use std::fmt;
use std::path::{Path, PathBuf};

pub mod arrange;
pub mod catalog;
pub mod cli;
pub mod configset;
pub mod diff;
pub mod integrations;
pub mod model;
pub mod nodes;

pub use arrange::{
    Arrangement, DisplayBox, DragState, GRID, MAX_COORDINATE, SNAP_THRESHOLD, SnapResult, Viewport,
};
pub use catalog::{
    CATALOG, Kind, OUTPUT_TEMPLATES, OutputTemplate, OwnedSetting, SettingSpec, catalog_for, find,
    keyboard_names, normalize, output_names,
};
pub use configset::{ConfigFile, ConfigSet, FilePatch, paired_switch, switch_edits};
pub use diff::unified_diff;
pub use model::{Model, SettingValue, export_model, import_model};
pub use nodes::{
    Bind, Node, RuleKind, RuleSpec, StickyOrderEntry, StickyStripKind, Validation,
    add_preset_column_width, add_preset_window_height, add_rule, add_startup,
    add_sticky_order_entry, binds, default_column_width, environment, move_sticky_order_entry,
    nodes, preset_column_widths, preset_window_heights, remove_bind, remove_preset_column_width,
    remove_preset_window_height, remove_rule, remove_startup, remove_sticky_order_entry, rules,
    set_bind, set_default_column_width, spawn_at_startup, sticky_order_entries, validate,
};

/// One segment of a KDL path: a node name plus optional arguments.
///
/// `output "eDP-1"` → `Segment { name: "output", args: ["eDP-1"] }`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Segment {
    pub name: String,
    pub args: Vec<String>,
}

impl Segment {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            args: Vec::new(),
        }
    }

    pub fn with_arg(name: impl Into<String>, arg: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            args: vec![arg.into()],
        }
    }

    /// Parses `name`, `name "arg"` or `name arg`.
    pub fn parse(text: &str) -> Result<Self, PatchError> {
        let tokens = tokens(text);
        let Some((name, rest)) = tokens.split_first() else {
            return Err(PatchError::Syntax(format!("empty path segment `{text}`")));
        };
        Ok(Self {
            name: name.clone(),
            args: rest.to_vec(),
        })
    }
}

impl fmt::Display for Segment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.name)?;
        for arg in &self.args {
            write!(
                formatter,
                " \"{}\"",
                arg.replace('\\', "\\\\").replace('"', "\\\"")
            )?;
        }
        Ok(())
    }
}

/// Parses a dotted path such as `layout.gaps` or `output "eDP-1".scale`.
///
/// Dots inside quoted arguments are preserved.
pub fn parse_path(text: &str) -> Result<Vec<Segment>, PatchError> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote = false;
    let mut escaped = false;
    for ch in text.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if quote => {
                current.push(ch);
                escaped = true;
            }
            '"' => {
                quote = !quote;
                current.push(ch);
            }
            '.' if !quote => {
                let segment = current.trim();
                if segment.is_empty() {
                    return Err(PatchError::Syntax(format!(
                        "empty path segment in `{text}`"
                    )));
                }
                segments.push(Segment::parse(segment)?);
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    let segment = current.trim();
    if segment.is_empty() {
        return Err(PatchError::Syntax(format!(
            "empty path segment in `{text}`"
        )));
    }
    segments.push(Segment::parse(segment)?);
    Ok(segments)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchError {
    Syntax(String),
    Unterminated(String),
    MissingClosingBrace(String),
}

impl fmt::Display for PatchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(message) => write!(formatter, "{message}"),
            Self::Unterminated(message) => write!(formatter, "unterminated string: {message}"),
            Self::MissingClosingBrace(path) => {
                write!(formatter, "block `{path}` has no closing brace")
            }
        }
    }
}

impl std::error::Error for PatchError {}

/// A block (`layout { … }`) found in the config.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockInfo {
    pub path: Vec<Segment>,
    pub header_line: usize,
    pub close_line: Option<usize>,
    pub header_indent: usize,
    pub key_indent: Option<usize>,
}

/// A `key value` line found in the config.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyLine {
    /// Full path including the key as its last segment.
    pub path: Vec<Segment>,
    pub line: usize,
    pub value: String,
    pub indent: usize,
    /// Text after the value on the same line (`;`, comments, …).
    pub tail: String,
    /// True for bare flags such as `prefer-no-csd`; their value is
    /// `true` while the line exists.
    pub flag: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Scan {
    pub blocks: Vec<BlockInfo>,
    pub keys: Vec<KeyLine>,
}

/// A requested segment without arguments matches any block argument list, so
/// `hdr` finds `hdr mode="on"`. A requested segment *with* arguments still
/// matches exactly, keeping `output "eDP-1"` distinct from `output "DP-1"`.
///
/// `keyboard` is the exception: the unnamed block is the global fallback and
/// the named blocks are separate devices, so an arg-less `keyboard` matches
/// only the unnamed block. Named devices are addressed with their argument.
fn segment_matches(requested: &Segment, actual: &Segment) -> bool {
    if !requested.name.eq_ignore_ascii_case(&actual.name) {
        return false;
    }
    // Device names are matched case-insensitively by niri
    // (`keyboard_named` uses `eq_ignore_ascii_case`); other arguments, such
    // as workspace names, stay exact.
    let device = requested.name.eq_ignore_ascii_case("keyboard");
    if requested.args.is_empty() {
        return actual.args.is_empty() || !device;
    }
    if device {
        requested.args.len() == actual.args.len()
            && requested
                .args
                .iter()
                .zip(&actual.args)
                .all(|(requested, actual)| requested.eq_ignore_ascii_case(actual))
    } else {
        requested.args == actual.args
    }
}

fn path_matches(requested: &[Segment], actual: &[Segment]) -> bool {
    requested.len() == actual.len()
        && requested
            .iter()
            .zip(actual)
            .all(|(requested, actual)| segment_matches(requested, actual))
}

impl Scan {
    pub fn block(&self, path: &[Segment]) -> Option<&BlockInfo> {
        self.blocks
            .iter()
            .find(|block| path_matches(path, &block.path))
    }

    pub fn last_block(&self, path: &[Segment]) -> Option<&BlockInfo> {
        self.blocks
            .iter()
            .rev()
            .find(|block| path_matches(path, &block.path))
    }

    pub fn key(&self, path: &[Segment]) -> Option<&KeyLine> {
        self.keys.iter().find(|key| path_matches(path, &key.path))
    }

    /// The last definition wins, matching niri's repeated-key semantics.
    pub fn last_key(&self, path: &[Segment]) -> Option<&KeyLine> {
        self.keys
            .iter()
            .rev()
            .find(|key| path_matches(path, &key.path))
    }

    pub fn value(&self, path: &[Segment]) -> Option<&str> {
        self.key(path).map(|key| key.value.as_str())
    }

    /// How many key lines define `path` in this text.
    pub fn count(&self, path: &[Segment]) -> usize {
        self.keys
            .iter()
            .filter(|key| path_matches(path, &key.path))
            .count()
    }
}

/// Replaces every comment with spaces so indices match the original line.
fn strip_comments(line: &str, in_block_comment: &mut bool) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut index = 0;
    while index < bytes.len() {
        if *in_block_comment {
            if bytes[index..].starts_with(b"*/") {
                out.push_str("  ");
                index += 2;
                *in_block_comment = false;
            } else {
                out.push(' ');
                index += char_len(line, index);
            }
            continue;
        }
        if bytes[index..].starts_with(b"/*") {
            out.push_str("  ");
            index += 2;
            *in_block_comment = true;
            continue;
        }
        if bytes[index..].starts_with(b"//") {
            out.extend(std::iter::repeat_n(' ', line.len() - index));
            break;
        }
        let ch = line[index..].chars().next().unwrap();
        if ch == '"' {
            // Copy the string verbatim so comment markers inside it survive.
            out.push('"');
            index += 1;
            while index < bytes.len() {
                let inner = line[index..].chars().next().unwrap();
                out.push(inner);
                index += inner.len_utf8();
                if inner == '\\' && index < bytes.len() {
                    let escaped = line[index..].chars().next().unwrap();
                    out.push(escaped);
                    index += escaped.len_utf8();
                    continue;
                }
                if inner == '"' {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn char_len(line: &str, byte_index: usize) -> usize {
    line[byte_index..].chars().next().map_or(1, char::len_utf8)
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Splits `name "arg"` / `name arg` into tokens, unquoting strings.
pub fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote = false;
    let mut escaped = false;
    for ch in text.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if quote => {
                escaped = true;
                current.push(ch);
            }
            '"' => {
                quote = !quote;
                // Keep quotes out of the token value.
                if quote {
                    // Starting a new quoted token: flush any bare prefix.
                    if !current.trim().is_empty() {
                        out.push(current.trim().to_owned());
                        current.clear();
                    }
                } else {
                    out.push(current.clone());
                    current.clear();
                }
            }
            ch if ch.is_whitespace() && !quote => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        out.push(current.trim().to_owned());
    }
    out
}

/// Quotes a value unless it is a plain KDL number or identifier.
///
/// Deliberately conservative: paths (`~/…`, `a/b`), colors (`#rrggbb`),
/// modes (`1920x1080@120.030`) and anything with spaces are quoted, because
/// they are not valid bare KDL identifiers.
///
/// This is only for boolean and numeric edits. niri decodes string and enum
/// settings from string literals, so [`Edit::string`] must be used for
/// [`Kind::Text`] and [`Kind::Choice`] values even when they look like bare
/// identifiers (`"normal"`) or numbers (`"90"`).
pub fn quote_if_needed(value: &str) -> String {
    let number = value.parse::<f64>().is_ok_and(|number| number.is_finite())
        && value
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '-' | '+' | '.' | 'e' | 'E'));
    let mut chars = value.chars();
    let identifier = !value.is_empty()
        && chars
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'));
    if number || identifier {
        value.to_owned()
    } else {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// Scans `text` and records blocks and key lines.
pub fn scan(text: &str) -> Result<Scan, PatchError> {
    let mut scan = Scan::default();
    let mut stack: Vec<Segment> = Vec::new();
    let mut in_block_comment = false;
    let mut key_indents: Vec<Option<usize>> = Vec::new();

    for (index, original) in text.lines().enumerate() {
        let analysis = strip_comments(original, &mut in_block_comment);
        let trimmed = analysis.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Closing braces (one or more per line).
        let closers = trimmed.chars().take_while(|ch| *ch == '}').count();
        for _ in 0..closers {
            if let Some(popped) = stack.pop() {
                let mut path = stack.clone();
                path.push(popped);
                if let Some(block) = scan
                    .blocks
                    .iter_mut()
                    .rev()
                    .find(|block| block.path == path)
                {
                    block.close_line = Some(index);
                }
                key_indents.pop();
            }
        }
        if closers > 0 && trimmed.chars().all(|ch| ch == '}' || ch.is_whitespace()) {
            continue;
        }

        // `header_parts` skips quoted strings, so a `{` inside an inline
        // shader source is content, not a block delimiter.
        let (header, rest) = header_parts(trimmed);
        if !rest.is_empty() {
            let header = header.trim();
            let rest = rest.strip_prefix('{').unwrap_or(rest).trim();
            let parsed = tokens(header);
            let Some((name, args)) = parsed.split_first() else {
                continue;
            };
            let segment = Segment {
                name: name.clone(),
                args: args.to_vec(),
            };
            if rest.is_empty() {
                let mut path = stack.clone();
                path.push(segment.clone());
                scan.blocks.push(BlockInfo {
                    path,
                    header_line: index,
                    close_line: None,
                    header_indent: indent_of(original),
                    key_indent: None,
                });
                stack.push(segment);
                key_indents.push(None);
                continue;
            }
            // Children can sit on the header line (`workspace "chat" { hidden
            // true`). A block that opens and closes on the same line stays
            // opaque: it has no line of its own to insert a child into, so
            // tracking it would make `patch` insert a line above the whole
            // block. Named workspaces are expanded by
            // `expand_workspace_block` before scanning, so they still edit
            // correctly. Multi-line header children are tracked so a later
            // `}` closes the block and `patch` edits it instead of appending a
            // duplicate stanza; the children themselves stay opaque. A nested
            // block after the brace (`binds { Mod+Left { … } }`) is left
            // entirely opaque, as before, so the brace stack cannot drift.
            if unquoted_contains(rest, '{') || unquoted_contains(rest, '}') {
                continue;
            }
            let mut path = stack.clone();
            path.push(segment.clone());
            scan.blocks.push(BlockInfo {
                path,
                header_line: index,
                close_line: None,
                header_indent: indent_of(original),
                key_indent: None,
            });
            stack.push(segment);
            key_indents.push(None);
            continue;
        }

        let (key, value, tail, flag) = match split_key_line(&analysis, original) {
            Some((key, value, tail)) => (key, value, tail, false),
            None => match split_flag(&analysis, original) {
                Some((key, tail)) => (key, "true".to_owned(), tail, true),
                None => continue,
            },
        };
        let indent = indent_of(original);
        if stack.is_empty() {
            // Top-level settings live in the root "block".
            scan.keys.push(KeyLine {
                path: vec![Segment::new(key.clone())],
                line: index,
                value,
                indent,
                tail,
                flag,
            });
            continue;
        }
        if let Some(slot) = key_indents.last_mut()
            && slot.is_none()
        {
            *slot = Some(indent);
        }
        if let Some(block) = scan
            .blocks
            .iter_mut()
            .rev()
            .find(|block| block.path == stack)
            && block.key_indent.is_none()
        {
            block.key_indent = Some(indent);
        }
        let mut path = stack.clone();
        path.push(Segment::new(key));
        scan.keys.push(KeyLine {
            path,
            line: index,
            value,
            indent,
            tail,
            flag,
        });
    }

    Ok(scan)
}

/// Splits a key line into `(key, value, tail)` using the comment-free view for
/// positions and the original text for content.
fn split_key_line(analysis: &str, original: &str) -> Option<(String, String, String)> {
    let trimmed_start = analysis.len() - analysis.trim_start().len();
    let body = &analysis[trimmed_start..];
    let mut name_end = 0;
    for (index, ch) in body.char_indices() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            name_end = index + ch.len_utf8();
        } else {
            break;
        }
    }
    if name_end == 0 {
        return None;
    }
    let key = &body[..name_end];
    let after = &body[name_end..];
    let after_start = trimmed_start + name_end;
    if after.trim().is_empty() {
        // Flag without a value (`prefer-no-csd`).
        return None;
    }
    // Find where the value starts.
    let value_offset = after.len() - after.trim_start().len();
    let value_start = after_start + value_offset;
    // The value may have several tokens (`position x=0 y=5`,
    // `scroll-factor vertical=1.0 horizontal=-2.0`). Take everything up to a
    // terminating semicolon or trailing comment.
    let mut value_end = analysis.len();
    while value_end > value_start && analysis.as_bytes()[value_end - 1].is_ascii_whitespace() {
        value_end -= 1;
    }
    if value_end > value_start && analysis.as_bytes()[value_end - 1] == b';' {
        value_end -= 1;
        while value_end > value_start && analysis.as_bytes()[value_end - 1].is_ascii_whitespace() {
            value_end -= 1;
        }
    }
    let raw_value = &original[value_start..value_end];
    let value = unquote_single(raw_value).unwrap_or_else(|| raw_value.to_owned());
    // `tail` keeps the semicolon and any trailing comment. It must be read
    // from the original line: `analysis` has comments blanked out.
    let tail = original
        .get(value_end..)
        .map(str::trim_end)
        .unwrap_or_default()
        .to_owned();
    Some((key.to_owned(), value, tail))
}

/// Unquotes `raw` only when the whole value is one quoted string.
fn unquote_single(raw: &str) -> Option<String> {
    if !raw.starts_with('"') {
        return None;
    }
    let mut escaped = false;
    for (index, ch) in raw.char_indices().skip(1) {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => {
                return (index + ch.len_utf8() == raw.len())
                    .then(|| raw[1..index].replace("\\\"", "\"").replace("\\\\", "\\"));
            }
            _ => {}
        }
    }
    None
}

/// Recognizes a bare flag line (`prefer-no-csd`, `tap`) and its trailing text.
fn split_flag(analysis: &str, original: &str) -> Option<(String, String)> {
    let trimmed = analysis.trim_start();
    let start = analysis.len() - trimmed.len();
    let mut end = 0;
    for (index, ch) in trimmed.char_indices() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            end = index + ch.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    let rest = trimmed[end..].trim();
    if !rest.is_empty() && !rest.starts_with(';') {
        return None;
    }
    let key = &trimmed[..end];
    let tail = original
        .get(start + end..)
        .map(str::trim_end)
        .unwrap_or_default()
        .to_owned();
    Some((key.to_owned(), tail))
}

/// Every occurrence of a repeated key as one newline-joined value.
fn repeatable_current(text: &str, path: &[Segment]) -> Result<Option<String>, PatchError> {
    let path = path
        .iter()
        .map(Segment::to_string)
        .collect::<Vec<_>>()
        .join(".");
    let values = nodes::repeated_values(text, &path)?;
    Ok((!values.is_empty()).then(|| values.join("\n")))
}

/// The current value at `path`, if the config sets it.
pub fn current(text: &str, path: &str) -> Result<Option<String>, PatchError> {
    let path = parse_path(path)?;
    if let Some(parent) = pass_chain_parent(&path) {
        return chain_text(text, parent);
    }
    if let Some((parent, kind)) = special_block(&path) {
        return match kind {
            "default-column-width" => nodes::default_column_width_at(text, parent),
            "preset-column-widths" => nodes::preset_column_widths_at(text, parent)
                .map(|sizes| (!sizes.is_empty()).then(|| sizes.join(", "))),
            "preset-window-heights" => nodes::preset_window_heights_at(text, parent)
                .map(|sizes| (!sizes.is_empty()).then(|| sizes.join(", "))),
            _ => Ok(None),
        };
    }
    if let Some((block, row)) = custom_shader_row(&path) {
        let mut node = block.to_vec();
        node.push(Segment::new("custom-shader"));
        let file = header_property_at(text, &node, "path")?;
        match row {
            CustomShaderRow::Inline if file.is_some() => return Ok(None),
            CustomShaderRow::Path => return Ok(file),
            _ => {}
        }
    }
    if let Some(parent) = hdr_mode_parent(&path) {
        return hdr_mode_at(text, parent);
    }
    if let Some(parent) = vrr_on_demand_parent(&path) {
        return vrr_on_demand_at(text, parent);
    }
    if catalog::is_repeatable(&path) {
        return repeatable_current(text, &path);
    }
    Ok(scan(text)?.value(&path).map(str::to_owned))
}

/// Like [`current`], but a repeated key resolves to the last definition.
///
/// This is the effective value of a config with includes: niri substitutes
/// the included text at the include point, so the last occurrence wins.
pub fn current_last(text: &str, path: &str) -> Result<Option<String>, PatchError> {
    let path = parse_path(path)?;
    if let Some(parent) = pass_chain_parent(&path) {
        return chain_text(text, parent);
    }
    if let Some((parent, kind)) = special_block(&path) {
        return match kind {
            "default-column-width" => nodes::default_column_width_at(text, parent),
            "preset-column-widths" => nodes::preset_column_widths_at(text, parent)
                .map(|sizes| (!sizes.is_empty()).then(|| sizes.join(", "))),
            "preset-window-heights" => nodes::preset_window_heights_at(text, parent)
                .map(|sizes| (!sizes.is_empty()).then(|| sizes.join(", "))),
            _ => Ok(None),
        };
    }
    if let Some((block, row)) = custom_shader_row(&path) {
        let mut node = block.to_vec();
        node.push(Segment::new("custom-shader"));
        let file = header_property_at(text, &node, "path")?;
        match row {
            CustomShaderRow::Inline if file.is_some() => return Ok(None),
            CustomShaderRow::Path => return Ok(file),
            _ => {}
        }
    }
    if let Some(parent) = hdr_mode_parent(&path) {
        return hdr_mode_at(text, parent);
    }
    if let Some(parent) = vrr_on_demand_parent(&path) {
        return vrr_on_demand_at(text, parent);
    }
    if catalog::is_repeatable(&path) {
        return repeatable_current(text, &path);
    }
    Ok(scan(text)?.last_key(&path).map(|key| key.value.clone()))
}

/// Detects the layout settings that are KDL blocks rather than key/value
/// lines (`default-column-width`, `preset-column-widths` and
/// `preset-window-heights`).
pub(crate) fn special_block(path: &[Segment]) -> Option<(&[Segment], &str)> {
    let last = path.last()?;
    if last.name != "default-column-width"
        && last.name != "preset-column-widths"
        && last.name != "preset-window-heights"
    {
        return None;
    }
    let parent = &path[..path.len() - 1];
    if parent.last().map(|segment| segment.name.as_str()) != Some("layout") {
        return None;
    }
    Some((parent, last.name.as_str()))
}

/// True for the HDR mode, which niri models as the `mode` property on the
/// `hdr` node header (`hdr mode="on" { … }`) rather than a child key.
pub(crate) fn hdr_mode_parent(path: &[Segment]) -> Option<&[Segment]> {
    let last = path.last()?;
    if last.name != "mode" {
        return None;
    }
    let parent = &path[..path.len() - 1];
    (parent.last()?.name == "hdr").then_some(parent)
}

/// True for the VRR `on-demand` property, which niri models on the
/// `variable-refresh-rate` node header rather than as a child key.
pub(crate) fn vrr_on_demand_parent(path: &[Segment]) -> Option<&[Segment]> {
    let last = path.last()?;
    if last.name != "on-demand" {
        return None;
    }
    let parent = &path[..path.len() - 1];
    (parent.last()?.name == "variable-refresh-rate").then_some(parent)
}

/// The two forms an animation row can write.
#[derive(Clone, Copy, PartialEq)]
enum AnimationForm {
    Spring,
    Easing,
}

/// The animation block and form of `animations.<block>.{spring,duration-ms,curve}`.
fn animation_form(path: &[Segment]) -> Option<(&[Segment], AnimationForm)> {
    if path.len() != 3 || path[0].name != "animations" {
        return None;
    }
    let form = match path[2].name.as_str() {
        "spring" => AnimationForm::Spring,
        "duration-ms" | "curve" => AnimationForm::Easing,
        _ => return None,
    };
    Some((&path[..2], form))
}

/// True for an `animations.<block>.curve` row.
fn animation_curve(path: &[Segment]) -> bool {
    path.len() == 3 && path[0].name == "animations" && path[2].name == "curve"
}

/// Removes the animation parameters that cannot coexist with `form`.
///
/// niri rejects `spring` together with `duration-ms`/`curve`, so writing one
/// form replaces the other instead of leaving both in the block.
fn remove_other_animation_form(
    text: &str,
    block: &[Segment],
    form: AnimationForm,
) -> Result<String, PatchError> {
    let prefix = block
        .iter()
        .map(Segment::to_string)
        .collect::<Vec<_>>()
        .join(".");
    let others: &[&str] = match form {
        AnimationForm::Spring => &["duration-ms", "curve"],
        AnimationForm::Easing => &["spring"],
    };
    let mut text = text.to_owned();
    for other in others {
        text = remove_key(&text, &format!("{prefix}.{other}"))?;
    }
    Ok(text)
}

/// The KDL tail a curve edit writes.
///
/// Named curves stay quoted strings. A multi-token value keeps its arguments,
/// so `cubic-bezier` coordinates survive an edit; a bare `cubic-bezier` is
/// quoted like the parser's own examples.
fn animation_curve_value(edit: &Edit) -> String {
    let tail = unquote_single(edit.value.trim()).unwrap_or_else(|| edit.value.trim().to_owned());
    let mut tokens = tail.split_whitespace();
    let first = tokens.next().unwrap_or_default();
    if first == "cubic-bezier" {
        let rest: Vec<&str> = tokens.collect();
        if rest.is_empty() {
            // The GUI offers cubic-bezier as a bare choice; give it a valid
            // default curve instead of writing a value niri rejects.
            return format!("{} 0.4 0.0 0.2 1.0", nodes::quote_always(first));
        }
        return format!("\"{first}\" {}", rest.join(" "));
    }
    if tail.split_whitespace().count() > 1 {
        return tail;
    }
    nodes::quote_always(&tail)
}

/// The two catalog rows of an animation `custom-shader`: inline GLSL source or
/// a `path="…"` file reference.
#[derive(Clone, Copy)]
enum CustomShaderRow {
    Inline,
    Path,
}

/// The parent block and row of a `custom-shader` catalog path.
fn custom_shader_row(path: &[Segment]) -> Option<(&[Segment], CustomShaderRow)> {
    let last = path.last()?;
    if last.name == "custom-shader" {
        return Some((&path[..path.len() - 1], CustomShaderRow::Inline));
    }
    if last.name == "path" && path.len() >= 2 && path[path.len() - 2].name == "custom-shader" {
        return Some((&path[..path.len() - 2], CustomShaderRow::Path));
    }
    None
}

/// Reads `name=value` from the header of the node at `path`, if present.
fn header_property_at(
    text: &str,
    path: &[Segment],
    name: &str,
) -> Result<Option<String>, PatchError> {
    let scan = scan(text)?;
    // The effective definition is the last one, matching niri's
    // repeated-block semantics.
    let line = scan
        .last_block(path)
        .map(|block| block.header_line)
        .or_else(|| scan.last_key(path).map(|key| key.line));
    let Some(line) = line else {
        return Ok(None);
    };
    let text_line = text.lines().nth(line).unwrap_or("");
    let (prefix, _) = header_parts(text_line);
    Ok(property_at(prefix, name).map(|(_, _, value)| value))
}

/// Sets the `path="…"` reference of an animation `custom-shader`, creating the
/// node when it does not exist yet.
fn set_custom_shader_path(
    text: &str,
    block: &[Segment],
    value: &str,
) -> Result<String, PatchError> {
    let quoted = nodes::quote_always(value);
    let mut node = block.to_vec();
    node.push(Segment::new("custom-shader"));
    let scan = scan(text)?;
    if let Some(key) = scan.last_key(&node) {
        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        lines[key.line] = set_header_property(&lines[key.line], "path", &quoted);
        return Ok(join_lines_with(
            lines,
            text.ends_with('\n'),
            line_ending(text),
        ));
    }
    patch(
        text,
        &Edit::raw(
            node.iter()
                .map(Segment::to_string)
                .collect::<Vec<_>>()
                .join("."),
            format!("path={quoted}"),
        ),
    )
}

/// True for the child keys of `hdr` that are valid KDL children.
fn hdr_child_parent(path: &[Segment]) -> Option<&[Segment]> {
    let last = path.last()?;
    if last.name != "reference-luminance" && last.name != "peak-luminance" {
        return None;
    }
    let parent = &path[..path.len() - 1];
    (parent.last()?.name == "hdr").then_some(parent)
}

/// The parent block of a `….pass-chain` catalog row.
pub(crate) fn pass_chain_parent(path: &[Segment]) -> Option<&[Segment]> {
    let last = path.last()?;
    (last.name == "pass-chain").then(|| &path[..path.len() - 1])
}

/// Refuses an edit to a preset name that occurs more than once under its
/// parent block: the write would hit one block while niri resolves another.
pub(crate) fn check_preset_target(text: &str, path: &[Segment]) -> Result<(), PatchError> {
    let Some(index) = path
        .iter()
        .position(|segment| segment.name == "preset" && segment.args.len() == 1)
    else {
        return Ok(());
    };
    let parent = path[..index]
        .iter()
        .map(Segment::to_string)
        .collect::<Vec<_>>()
        .join(".");
    let name = &path[index].args[0];
    if catalog::duplicate_preset_names(text, &parent)?.contains(name) {
        return Err(PatchError::Syntax(format!(
            "preset \"{name}\" is defined more than once under `{parent}`; edit the blocks by hand"
        )));
    }
    Ok(())
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

fn skip_string(bytes: &[u8], mut index: usize) -> usize {
    index += 1;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index += 2;
        } else if bytes[index] == b'"' {
            return index + 1;
        } else {
            index += 1;
        }
    }
    bytes.len()
}

/// Splits a KDL node line into the part before `{`/`//` and the rest. The
/// split ignores braces and comment markers inside quoted strings.
fn header_parts(line: &str) -> (&str, &str) {
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                index = skip_string(bytes, index);
                continue;
            }
            b'{' => return (&line[..index], &line[index..]),
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                return (&line[..index], &line[index..]);
            }
            _ => index += 1,
        }
    }
    (line, "")
}

/// Finds `name=value` in a node header and returns its byte span and value.
fn property_at(prefix: &str, name: &str) -> Option<(usize, usize, String)> {
    let bytes = prefix.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                index = skip_string(bytes, index);
                continue;
            }
            byte if is_ident_byte(byte) => {
                let start = index;
                while index < bytes.len() && is_ident_byte(bytes[index]) {
                    index += 1;
                }
                let ident = &prefix[start..index];
                let mut equals = index;
                while equals < bytes.len() && bytes[equals].is_ascii_whitespace() {
                    equals += 1;
                }
                if equals < bytes.len() && bytes[equals] == b'=' && ident == name {
                    let mut value_start = equals + 1;
                    while value_start < bytes.len() && bytes[value_start].is_ascii_whitespace() {
                        value_start += 1;
                    }
                    let mut end = value_start;
                    if bytes.get(value_start) == Some(&b'"') {
                        end = skip_string(bytes, value_start);
                        let inner = &prefix[value_start + 1..end.saturating_sub(1)];
                        return Some((
                            start,
                            end,
                            inner.replace("\\\"", "\"").replace("\\\\", "\\"),
                        ));
                    }
                    while end < bytes.len()
                        && !bytes[end].is_ascii_whitespace()
                        && bytes[end] != b'{'
                    {
                        end += 1;
                    }
                    return Some((start, end, prefix[value_start..end].to_owned()));
                }
                continue;
            }
            _ => index += 1,
        }
    }
    None
}

fn set_header_property(line: &str, name: &str, quoted: &str) -> String {
    let (prefix, suffix) = header_parts(line);
    if let Some((start, end, _)) = property_at(prefix, name) {
        return format!(
            "{}{}={quoted}{}{suffix}",
            &prefix[..start],
            name,
            &prefix[end..]
        );
    }
    let insert = prefix.trim_end().len();
    // A block header keeps its space before `{`, but a childless node ends
    // right after its name, so one has to be added before the property.
    let space = if prefix[insert..].starts_with(char::is_whitespace) {
        ""
    } else {
        " "
    };
    format!(
        "{}{space}{name}={quoted}{}{suffix}",
        &prefix[..insert],
        &prefix[insert..]
    )
}

/// Byte offset just past the node name in a header prefix.
///
/// With `keep_arguments`, argument tokens (`workspace "chat"`, `preset
/// "video"`) are kept too: they identify the node and are not part of the
/// editable property list. The first `name=value` token stops the walk, since
/// everything from there on is a property.
fn node_name_end(prefix: &str, keep_arguments: bool) -> usize {
    let bytes = prefix.as_bytes();
    let mut index = 0;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
        if bytes[index] == b'"' {
            index = skip_string(bytes, index);
        } else {
            index += 1;
        }
    }
    if !keep_arguments {
        return index;
    }
    loop {
        let mut next = index;
        while next < bytes.len() && bytes[next].is_ascii_whitespace() {
            next += 1;
        }
        if next >= bytes.len() {
            return index;
        }
        let mut end = next;
        let mut property = false;
        while end < bytes.len() && !bytes[end].is_ascii_whitespace() {
            match bytes[end] {
                b'"' => end = skip_string(bytes, end),
                b'=' => {
                    property = true;
                    end += 1;
                }
                _ => end += 1,
            }
        }
        if property {
            return index;
        }
        index = end;
    }
}

/// Replaces everything after the node name on a header, keeping the name,
/// indentation, trailing spaces, `{` and any comment.
///
/// A line that holds several nodes (`a; b`) is refused: replacing the header
/// span would delete the other nodes.
fn replace_header_properties(
    line: &str,
    raw: &str,
) -> Result<(String, Option<Segment>), PatchError> {
    let (prefix, suffix) = header_parts(line);
    if unquoted_contains(prefix, ';') {
        return Err(PatchError::Syntax(
            "cannot edit a header that shares its line with another node".to_owned(),
        ));
    }
    let keep_arguments = is_property_list(raw);
    let start = node_name_end(prefix, keep_arguments);
    let node = if keep_arguments {
        Some(Segment::parse(prefix[..start].trim())?)
    } else {
        None
    };
    let end = prefix.trim_end().len();
    let mut out = String::with_capacity(line.len() + raw.len());
    out.push_str(&prefix[..start]);
    if !raw.is_empty() {
        if out.chars().last().is_some_and(|ch| !ch.is_whitespace()) {
            out.push(' ');
        }
        out.push_str(raw);
    }
    out.push_str(&prefix[end..]);
    out.push_str(suffix);
    Ok((out, node))
}

/// True when a key line's value is a KDL property list (`x=0 y=5`,
/// `mode="on"`): every token carries an unquoted `name=value` pair.
fn is_property_list(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut index = 0;
    let mut seen_token = false;
    while index < bytes.len() {
        if bytes[index].is_ascii_whitespace() {
            index += 1;
            continue;
        }
        seen_token = true;
        let mut has_equals = false;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
            match bytes[index] {
                b'"' => index = skip_string(bytes, index),
                b'=' => {
                    has_equals = true;
                    index += 1;
                }
                _ => index += 1,
            }
        }
        if !has_equals {
            return false;
        }
    }
    seen_token
}

/// True when `needle` occurs in `text` outside a quoted string.
fn unquoted_contains(text: &str, needle: char) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'"' {
            index = skip_string(bytes, index);
            continue;
        }
        let ch = text[index..].chars().next().unwrap();
        if ch == needle {
            return true;
        }
        index += ch.len_utf8();
    }
    false
}

/// True when every `"` in `text` is closed (escapes inside strings count).
fn quotes_balanced(text: &str) -> bool {
    let mut quoted = false;
    let mut escaped = false;
    for ch in text.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            _ => {}
        }
    }
    !quoted
}

/// A minimal config containing the node at `path` with `raw`, so the
/// compositor's parser can judge whether the header is valid in context.
fn header_probe_config(path: &[Segment], raw: &str) -> String {
    let Some((node, parents)) = path.split_last() else {
        return String::new();
    };
    let mut out = String::new();
    for parent in parents {
        out.push_str(&parent.to_string());
        out.push_str(" {\n");
    }
    if parents.last().is_some_and(|parent| parent.name == "shader")
        && !matches!(node.name.as_str(), "source" | "path")
    {
        // A shader block needs a source or path when it is enabled.
        out.push_str("path \"/tmp/loom-settings-probe.frag\"\n");
    }
    out.push_str(&node.to_string());
    if !raw.is_empty() {
        out.push(' ');
        out.push_str(raw);
    }
    out.push('\n');
    for _ in parents {
        out.push_str("}\n");
    }
    out
}

/// Checks that `raw` can be written after the name of the node at `path`:
/// one line, balanced quotes, no braces, semicolons or comments outside
/// strings, scanning back to the same value, and accepted by the compositor's
/// own parser in a minimal parent config.
pub(crate) fn validate_header(path: &[Segment], raw: &str) -> Result<(), PatchError> {
    let name = &path
        .last()
        .ok_or_else(|| PatchError::Syntax("empty header path".to_owned()))?
        .name;
    if raw.contains('\n') || raw.contains('\r') {
        return Err(PatchError::Syntax(
            "a node header must stay on one line".to_owned(),
        ));
    }
    if !quotes_balanced(raw) {
        return Err(PatchError::Syntax(format!(
            "`{raw}` has an unterminated string"
        )));
    }
    if ['{', '}', ';']
        .into_iter()
        .any(|ch| unquoted_contains(raw, ch))
    {
        return Err(PatchError::Syntax(format!(
            "`{raw}` must be a property list without braces or semicolons"
        )));
    }
    if raw.split_whitespace().next() == Some(name.as_str()) {
        return Err(PatchError::Syntax(format!(
            "`{raw}` repeats the node name `{name}`"
        )));
    }
    if !raw.is_empty() {
        let synthetic = format!("{name} {raw}");
        let scan = scan(&synthetic)?;
        let expected = unquote_single(raw).unwrap_or_else(|| raw.to_owned());
        let round_trips = scan.blocks.is_empty()
            && scan.keys.len() == 1
            && scan.keys[0].path.len() == 1
            && scan.keys[0].path[0].name == *name
            && scan.keys[0].value == expected;
        if !round_trips {
            return Err(PatchError::Syntax(format!(
                "`{raw}` is not a KDL property list"
            )));
        }
    }
    let probe = header_probe_config(path, raw);
    niri_config::Config::parse_mem(&probe).map_err(|err| {
        PatchError::Syntax(format!(
            "`{raw}` is not valid for `{}`: {err}",
            path.iter()
                .map(Segment::to_string)
                .collect::<Vec<_>>()
                .join(".")
        ))
    })?;
    Ok(())
}

/// Reads `mode` from the `hdr` node header (block or childless node).
fn hdr_mode_at(text: &str, parent: &[Segment]) -> Result<Option<String>, PatchError> {
    let scan = scan(text)?;
    let line = scan
        .last_block(parent)
        .map(|block| block.header_line)
        .or_else(|| scan.last_key(parent).map(|key| key.line));
    let Some(line) = line else {
        return Ok(None);
    };
    let text_line = text.lines().nth(line).unwrap_or("");
    let (prefix, _) = header_parts(text_line);
    Ok(property_at(prefix, "mode").map(|(_, _, value)| value))
}

fn set_hdr_mode(text: &str, parent: &[Segment], value: &str) -> Result<String, PatchError> {
    let value = unquote_single(value.trim()).unwrap_or_else(|| value.trim().to_owned());
    let value = value.as_str();
    if hdr_mode_at(text, parent)?.as_deref() == Some(value) {
        return Ok(text.to_owned());
    }
    let quoted = nodes::quote_always(value);
    let scan = scan(text)?;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if let Some(block) = scan.last_block(parent) {
        lines[block.header_line] = set_header_property(&lines[block.header_line], "mode", &quoted);
        return Ok(join_lines_with(
            lines,
            text.ends_with('\n'),
            line_ending(text),
        ));
    }
    if let Some(key) = scan.last_key(parent) {
        lines[key.line] = set_header_property(&lines[key.line], "mode", &quoted);
        return Ok(join_lines_with(
            lines,
            text.ends_with('\n'),
            line_ending(text),
        ));
    }
    let parents = &parent[..parent.len() - 1];
    let block = scan.last_block(parents).ok_or_else(|| {
        PatchError::Syntax(format!(
            "cannot create `{}` without its parent block",
            parent
                .iter()
                .map(Segment::to_string)
                .collect::<Vec<_>>()
                .join(".")
        ))
    })?;
    let close = block.close_line.ok_or_else(|| {
        PatchError::MissingClosingBrace(
            parents
                .iter()
                .map(Segment::to_string)
                .collect::<Vec<_>>()
                .join("."),
        )
    })?;
    let indent = block.key_indent.unwrap_or(block.header_indent + 4);
    lines.insert(close, format!("{}hdr mode={quoted}", " ".repeat(indent)));
    Ok(join_lines_with(
        lines,
        text.ends_with('\n'),
        line_ending(text),
    ))
}

/// Reads `on-demand` from the `variable-refresh-rate` node header.
///
/// `None` means the node does not exist; an existing node without the
/// property reads as `false`, its default.
fn vrr_on_demand_at(text: &str, parent: &[Segment]) -> Result<Option<String>, PatchError> {
    let scan = scan(text)?;
    let line = scan
        .last_block(parent)
        .map(|block| block.header_line)
        .or_else(|| scan.last_key(parent).map(|key| key.line));
    let Some(line) = line else {
        return Ok(None);
    };
    let text_line = text.lines().nth(line).unwrap_or("");
    let (prefix, _) = header_parts(text_line);
    Ok(Some(
        property_at(prefix, "on-demand")
            .map(|(_, _, value)| value)
            .unwrap_or_else(|| "false".to_owned()),
    ))
}

fn set_vrr_on_demand(text: &str, parent: &[Segment], value: &str) -> Result<String, PatchError> {
    let value = normalize(Kind::Bool { default: false }, value).map_err(PatchError::Syntax)?;
    if vrr_on_demand_at(text, parent)?.as_deref() == Some(value.as_str()) {
        return Ok(text.to_owned());
    }
    let scan = scan(text)?;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if let Some(block) = scan.last_block(parent) {
        lines[block.header_line] =
            set_header_property(&lines[block.header_line], "on-demand", &value);
        return Ok(join_lines_with(
            lines,
            text.ends_with('\n'),
            line_ending(text),
        ));
    }
    if let Some(key) = scan.last_key(parent) {
        lines[key.line] = set_header_property(&lines[key.line], "on-demand", &value);
        return Ok(join_lines_with(
            lines,
            text.ends_with('\n'),
            line_ending(text),
        ));
    }
    // Turning on-demand off must not create a VRR node: a bare node enables
    // always-on VRR, which is the opposite of what the switch means.
    if value == "false" {
        return Ok(text.to_owned());
    }
    let parents = &parent[..parent.len() - 1];
    let block = scan.last_block(parents).ok_or_else(|| {
        PatchError::Syntax(format!(
            "cannot create `{}` without its parent block",
            parent
                .iter()
                .map(Segment::to_string)
                .collect::<Vec<_>>()
                .join(".")
        ))
    })?;
    let close = block.close_line.ok_or_else(|| {
        PatchError::MissingClosingBrace(
            parents
                .iter()
                .map(Segment::to_string)
                .collect::<Vec<_>>()
                .join("."),
        )
    })?;
    let indent = block.key_indent.unwrap_or(block.header_indent + 4);
    lines.insert(
        close,
        format!(
            "{}variable-refresh-rate on-demand={value}",
            " ".repeat(indent)
        ),
    );
    Ok(join_lines_with(
        lines,
        text.ends_with('\n'),
        line_ending(text),
    ))
}

/// Replaces everything after the node name on the header of the node at
/// `path` with `raw_header`.
///
/// The node may be a block (`hdr mode="on" { … }`) or a childless node
/// (`geometry x=0 y=0 width=100 height=100`). Its name, indentation, body and
/// trailing comment are preserved; the rest of the header is rewritten. Used
/// for catalog rows that expose one node header as a raw value.
///
/// `raw_header` must be a single-line KDL property list: braces, semicolons
/// and comments outside strings, unbalanced quotes and anything the scanner
/// does not read back unchanged are rejected before writing, and the result is
/// probed against the compositor's own parser in a minimal parent config.
pub fn set_block_header(text: &str, path: &str, raw_header: &str) -> Result<String, PatchError> {
    set_block_header_at(text, path, raw_header, None)
}

/// [`set_block_header`] for a node chosen among repeated definitions.
fn set_block_header_at(
    text: &str,
    path: &str,
    raw_header: &str,
    occurrence: Option<usize>,
) -> Result<String, PatchError> {
    let path = parse_path(path)?;
    let raw_header = raw_header.trim();
    let scan = scan(text)?;
    let line = if let Some(block) = scan.block(&path) {
        block.header_line
    } else if let Some(key) = selected_key(&scan, &path, occurrence) {
        key.line
    } else {
        return Err(PatchError::Syntax(format!(
            "`{}` is not present, so its header cannot be edited",
            path.iter()
                .map(Segment::to_string)
                .collect::<Vec<_>>()
                .join(".")
        )));
    };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let (replaced, preserved_node) = replace_header_properties(&lines[line], raw_header)?;
    // Re-applying the value already in the file writes nothing, so there is
    // nothing to validate (the same rule `patch` uses for unchanged keys).
    if replaced == lines[line] {
        return Ok(text.to_owned());
    }
    // When the node's arguments are preserved they must be part of the probe
    // config too, or niri would judge the header without its name.
    let mut validation_path = path.clone();
    if let Some(node) = preserved_node
        && let Some(last) = validation_path.last_mut()
    {
        *last = node;
    }
    validate_header(&validation_path, raw_header)?;
    lines[line] = replaced;
    Ok(join_lines_with(
        lines,
        text.ends_with('\n'),
        line_ending(text),
    ))
}

/// The `pass` blocks edited by a `….pass-chain` row, in file order.
///
/// Every block matching the parent path contributes its direct `pass`
/// children, so a repeatable parent (`region-shader`) exposes the passes of
/// all its blocks. Non-pass lines are never part of the chain.
fn chain_blocks<'a>(scan: &'a Scan, parent: &[Segment]) -> Vec<&'a BlockInfo> {
    let mut pass = parent.to_vec();
    pass.push(Segment::new("pass"));
    scan.blocks
        .iter()
        .filter(|block| path_matches(&pass, &block.path))
        .collect()
}

/// Strips the common leading indentation from `lines`.
fn dedent_lines(lines: &[String]) -> Vec<String> {
    let common = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                line.get(common..).unwrap_or("").to_owned()
            }
        })
        .collect()
}

/// A raw fragment as trimmed, dedented lines.
fn fragment_lines(raw: &str) -> Vec<String> {
    let mut lines: Vec<String> = raw.lines().map(|line| line.trim_end().to_owned()).collect();
    while lines.first().is_some_and(|line| line.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    dedent_lines(&lines)
}

fn indent_lines(lines: &[String], base: usize) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                format!("{}{line}", " ".repeat(base))
            }
        })
        .collect()
}

/// The current raw text of a `….pass-chain` row.
fn chain_text(text: &str, parent: &[Segment]) -> Result<Option<String>, PatchError> {
    let scan = scan(text)?;
    let blocks = chain_blocks(&scan, parent);
    let (Some(first), Some(last)) = (blocks.first(), blocks.last()) else {
        return Ok(None);
    };
    let end = last.close_line.unwrap_or(last.header_line);
    if end < first.header_line {
        return Ok(None);
    }
    let lines: Vec<String> = text
        .lines()
        .skip(first.header_line)
        .take(end + 1 - first.header_line)
        .map(str::to_owned)
        .collect();
    Ok(Some(dedent_lines(&lines).join("\n")))
}

/// A minimal config containing `raw` inside `parent`, for the compositor's
/// parser.
fn chain_probe(parent: &[Segment], raw: &str) -> String {
    let mut probe = String::new();
    for segment in parent {
        probe.push_str(&segment.to_string());
        probe.push_str(" {\n");
    }
    probe.push_str(raw);
    probe.push('\n');
    for _ in parent {
        probe.push_str("}\n");
    }
    probe
}

/// Checks that the chain reads back as written and that niri's own parser
/// accepts it in context.
fn check_chain(out: String, parent: &[Segment], expected: &[String]) -> Result<String, PatchError> {
    let expected = expected.join("\n");
    let read = chain_text(&out, parent)?.unwrap_or_default();
    if read.trim_end() != expected.trim_end() {
        return Err(PatchError::Syntax(format!(
            "the pass chain did not round-trip: wrote `{}`, read `{}`",
            expected.trim_end(),
            read.trim_end()
        )));
    }
    if !expected.trim().is_empty() {
        let probe = chain_probe(parent, &expected);
        niri_config::Config::parse_mem(&probe).map_err(|err| {
            PatchError::Syntax(format!(
                "the pass chain is not valid for `{}`: {err}",
                parent
                    .iter()
                    .map(Segment::to_string)
                    .collect::<Vec<_>>()
                    .join(".")
            ))
        })?;
    }
    Ok(out)
}

fn parent_label(parent: &BlockInfo) -> String {
    parent
        .path
        .iter()
        .map(Segment::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

/// Refuses to edit a pass that shares a line with its parent's header or
/// closing brace: replacing that line would delete the parent.
fn check_pass_boundaries(parents: &[&BlockInfo], targets: &[&BlockInfo]) -> Result<(), PatchError> {
    for block in targets {
        let end = block.close_line.unwrap_or(block.header_line);
        for parent in parents {
            let header = parent.header_line;
            let overlaps_header = block.header_line <= header && header <= end;
            let overlaps_close = parent
                .close_line
                .is_some_and(|close| block.header_line <= close && close <= end);
            if overlaps_header || overlaps_close {
                return Err(PatchError::Syntax(format!(
                    "a pass block shares a line with `{}`; edit the pass chain by hand",
                    parent_label(parent)
                )));
            }
        }
    }
    Ok(())
}

/// Ensures that replacing `start..=end` with a non-empty fragment only touches
/// `pass` lines: no key, comment or parent boundary may be silently dropped.
fn check_pass_span(
    text: &str,
    parents: &[&BlockInfo],
    targets: &[&BlockInfo],
    start: usize,
    end: usize,
) -> Result<(), PatchError> {
    check_pass_boundaries(parents, targets)?;
    let lines: Vec<&str> = text.lines().collect();
    for index in start..=end {
        let Some(line) = lines.get(index) else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        let inside = targets.iter().any(|block| {
            index >= block.header_line && index <= block.close_line.unwrap_or(block.header_line)
        });
        if !inside {
            return Err(PatchError::Syntax(format!(
                "line {} (`{}`) is not part of a pass block; edit the pass chain by hand to keep it",
                index + 1,
                line.trim()
            )));
        }
    }
    Ok(())
}

/// Replaces the `pass` blocks of `parent_path` with `raw`, a multi-line KDL
/// fragment. Every block matching the parent path contributes its passes, so
/// a repeated `region-shader` exposes all of them.
///
/// An empty fragment removes only the `pass` blocks; the parent keeps its
/// other settings. Re-applying the value the row displays is a no-op. A
/// non-empty fragment is refused when the first-to-last pass span contains
/// anything that is not a pass block. The fragment is re-indented to the
/// parent's own indentation, and the result is validated by reading the chain
/// back and by parsing it with niri's parser.
pub fn set_pass_chain(text: &str, parent_path: &str, raw: &str) -> Result<String, PatchError> {
    let parent = parse_path(parent_path)?;
    set_pass_chain_at(text, &parent, raw)
}

fn set_pass_chain_at(text: &str, parent: &[Segment], raw: &str) -> Result<String, PatchError> {
    let fragment = fragment_lines(raw);
    let scan = scan(text)?;
    let parents: Vec<&BlockInfo> = scan
        .blocks
        .iter()
        .filter(|block| path_matches(parent, &block.path))
        .collect();
    let targets = chain_blocks(&scan, parent);
    let base = parents
        .first()
        .map(|block| block.key_indent.unwrap_or(block.header_indent + 4))
        .unwrap_or(4);

    if fragment.is_empty() {
        // Clearing removes the pass blocks only; geometry, source, mode and
        // everything else in the parent stay where they are.
        if targets.is_empty() {
            return Ok(text.to_owned());
        }
        check_pass_boundaries(&parents, &targets)?;
        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        for block in targets.iter().rev() {
            let end = block.close_line.unwrap_or(block.header_line);
            if block.header_line > end || end >= lines.len() {
                return Err(PatchError::Syntax(format!(
                    "pass block at line {} is outside the file",
                    block.header_line + 1
                )));
            }
            lines.drain(block.header_line..=end);
        }
        let out = join_lines_with(lines, text.ends_with('\n'), line_ending(text));
        return check_chain(out, parent, &fragment);
    }

    // The value the row displays must save back unchanged, even when other
    // settings sit between pass blocks (a real edit of such a span is refused
    // below). `chain_text` is exactly what `current` shows for the row.
    let shown = chain_text(text, parent)?.unwrap_or_default();
    if shown.trim_end() == fragment.join("\n").trim_end() {
        return Ok(text.to_owned());
    }

    if targets.is_empty() {
        if let Some(block) = parents.first() {
            // No chain yet: add it at the end of the existing parent block.
            let close = block.close_line.ok_or_else(|| {
                PatchError::MissingClosingBrace(
                    parent
                        .iter()
                        .map(Segment::to_string)
                        .collect::<Vec<_>>()
                        .join("."),
                )
            })?;
            let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
            lines.splice(close..close, indent_lines(&fragment, base));
            let out = join_lines_with(lines, text.ends_with('\n'), line_ending(text));
            return check_chain(out, parent, &fragment);
        }
        // No parent block either: let `patch` create it with a valid child,
        // fill in the chain, then drop the child again.
        let placeholder = format!(
            "{}.path",
            parent
                .iter()
                .map(Segment::to_string)
                .collect::<Vec<_>>()
                .join(".")
        );
        let expanded = patch(
            text,
            &Edit::string(placeholder.clone(), "/tmp/loom-settings-pass-chain.frag"),
        )?;
        let filled = set_pass_chain_at(&expanded, parent, &fragment.join("\n"))?;
        return remove_key(&filled, &placeholder);
    }

    let start = targets[0].header_line;
    let end = targets
        .last()
        .unwrap()
        .close_line
        .unwrap_or(targets.last().unwrap().header_line);
    check_pass_span(text, &parents, &targets, start, end)?;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines.splice(start..=end, indent_lines(&fragment, base));
    let out = join_lines_with(lines, text.ends_with('\n'), line_ending(text));
    check_chain(out, parent, &fragment)
}

/// Expands a childless `hdr mode="on"` node into a block so a child key such
/// as `reference-luminance` can be added without creating a second `hdr` node.
fn expand_hdr_node(
    text: &str,
    key: &KeyLine,
    name: &str,
    value: &str,
) -> Result<String, PatchError> {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let (header, _) = header_parts(&lines[key.line]);
    let header = header.trim_end().to_owned();
    let indent = key.indent;
    let replacement = vec![
        format!("{header} {{"),
        format!("{}{name} {value}", " ".repeat(indent + 4)),
        format!("{}}}", " ".repeat(indent)),
    ];
    lines.splice(key.line..=key.line, replacement);
    Ok(join_lines_with(
        lines,
        text.ends_with('\n'),
        line_ending(text),
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub path: String,
    pub value: String,
    /// When set, the setting is a bare flag and `value` is a boolean.
    pub flag: bool,
    /// When set, `value` is written verbatim instead of being quoted.
    pub raw: bool,
    /// When set, `value` is a whole node header (properties or arguments),
    /// so creating the node must pass the compositor's header validation.
    /// [`Edit::string`] writes a raw quoted string but is not a header.
    pub header: bool,
    /// When set, `value` holds one entry per line and replaces every
    /// occurrence of a repeated key as one ordered list.
    pub list: bool,
}

impl Edit {
    pub fn new(path: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            value: value.into(),
            flag: false,
            raw: false,
            header: false,
            list: false,
        }
    }

    pub fn flag(path: impl Into<String>, enabled: bool) -> Self {
        Self {
            path: path.into(),
            value: if enabled { "true" } else { "false" }.to_owned(),
            flag: true,
            raw: false,
            header: false,
            list: false,
        }
    }

    pub fn raw(path: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            value: value.into(),
            flag: false,
            raw: true,
            header: true,
            list: false,
        }
    }

    /// Writes a quoted KDL string. niri's string and enum settings require a
    /// string literal, so `Choice`/`Text` values must not be written bare even
    /// when they look like identifiers or numbers (`"normal"`, `"90"`).
    pub fn string(path: impl Into<String>, value: impl Into<String>) -> Self {
        let value = value.into();
        Self {
            path: path.into(),
            value: nodes::quote_always(value.trim()),
            flag: false,
            raw: true,
            header: false,
            list: false,
        }
    }

    /// Replaces a repeated key with `values`, in order. An empty list removes
    /// every occurrence.
    pub fn list(
        path: impl Into<String>,
        values: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        let values: Vec<String> = values.into_iter().map(Into::into).collect();
        Self {
            path: path.into(),
            value: values.join("\n"),
            flag: false,
            raw: false,
            header: false,
            list: true,
        }
    }
}

/// Applies one edit to `text`, returning the new text.
///
/// Only the target line (or the insertion point for a missing key/block) is
/// rewritten; everything else, including comments, is preserved byte for byte.
pub fn patch(text: &str, edit: &Edit) -> Result<String, PatchError> {
    patch_inner(text, edit, true, None)
}

/// Applies one edit to the `occurrence`-th definition (zero based) of the
/// edit's path.
///
/// A repeated key is only effective at its last occurrence, so callers that
/// know which definition niri resolves edit exactly that one and leave the
/// shadowed definitions untouched. When the path has no definition yet, the
/// edit creates one exactly like [`patch`].
pub(crate) fn patch_occurrence(
    text: &str,
    edit: &Edit,
    occurrence: usize,
) -> Result<String, PatchError> {
    patch_inner(text, edit, true, Some(occurrence))
}

/// [`patch`] without the repeated-key expansion, for the list helpers that
/// create the first occurrence themselves.
pub(crate) fn patch_plain(text: &str, edit: &Edit) -> Result<String, PatchError> {
    patch_inner(text, edit, false, None)
}

/// The key line selected by `occurrence`, or the first definition.
fn selected_key<'a>(
    scan: &'a Scan,
    path: &[Segment],
    occurrence: Option<usize>,
) -> Option<&'a KeyLine> {
    let mut keys = scan.keys.iter().filter(|key| path_matches(path, &key.path));
    match occurrence {
        Some(index) => keys.nth(index),
        None => keys.next(),
    }
}

fn patch_inner(
    text: &str,
    edit: &Edit,
    allow_repeatable: bool,
    occurrence: Option<usize>,
) -> Result<String, PatchError> {
    let path = parse_path(&edit.path)?;
    check_preset_target(text, &path)?;
    // A repeated key is one ordered list: every occurrence is read and
    // rewritten together, so no caller can edit only the first one.
    if allow_repeatable && catalog::is_repeatable(&path) {
        if edit.flag {
            return Err(PatchError::Syntax(format!(
                "`{}` is a list, not a flag",
                edit.path
            )));
        }
        let values: Vec<String> = edit
            .value
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| unquote_single(line).unwrap_or_else(|| line.to_owned()))
            .collect();
        return nodes::set_repeated_values(text, &edit.path, &values);
    }
    // Writing one animation form replaces the other: niri rejects a spring
    // together with easing parameters in the same block.
    let cleaned = if let Some((block, form)) = animation_form(&path) {
        if edit.flag {
            return Err(PatchError::Syntax(format!(
                "`{}` is an animation parameter, not a flag",
                edit.path
            )));
        }
        Some(remove_other_animation_form(text, block, form)?)
    } else {
        None
    };
    let text = cleaned.as_deref().unwrap_or(text);
    let curve = animation_curve(&path).then(|| animation_curve_value(edit));
    if let Some((block, row)) = custom_shader_row(&path) {
        let mut node = block.to_vec();
        node.push(Segment::new("custom-shader"));
        let file = header_property_at(text, &node, "path")?;
        match row {
            CustomShaderRow::Inline => {
                if file.is_some() {
                    return Err(PatchError::Syntax(format!(
                        "`{}` is a path reference; edit `{}.path` instead",
                        edit.path, edit.path
                    )));
                }
            }
            CustomShaderRow::Path => {
                let inline = scan(text)?
                    .key(&node)
                    .is_some_and(|key| !is_property_list(&key.value) && !key.value.is_empty());
                if inline {
                    return Err(PatchError::Syntax(format!(
                        "`{}` is inline shader source; edit `{}` instead",
                        edit.path,
                        node.iter()
                            .map(Segment::to_string)
                            .collect::<Vec<_>>()
                            .join(".")
                    )));
                }
                let value = unquote_single(edit.value.trim())
                    .unwrap_or_else(|| edit.value.trim().to_owned());
                return set_custom_shader_path(text, block, &value);
            }
        }
    }
    if let Some(parent) = pass_chain_parent(&path) {
        if edit.flag {
            return Err(PatchError::Syntax(format!(
                "`{}` is a multi-line block, not a flag",
                edit.path
            )));
        }
        return set_pass_chain_at(text, parent, &edit.value);
    }
    if let Some((parent, kind)) = special_block(&path) {
        if edit.flag {
            return Err(PatchError::Syntax(format!(
                "`{}` is a block and cannot be set as a flag",
                edit.path
            )));
        }
        return match kind {
            "default-column-width" => {
                nodes::set_default_column_width_at(text, parent, edit.value.trim())
            }
            "preset-column-widths" => {
                let sizes = split_size_list(&edit.value)?;
                nodes::set_preset_column_widths_at(text, parent, &sizes)
            }
            "preset-window-heights" => {
                let sizes = split_size_list(&edit.value)?;
                nodes::set_preset_window_heights_at(text, parent, &sizes)
            }
            _ => Ok(text.to_owned()),
        };
    }
    if let Some(parent) = hdr_mode_parent(&path) {
        if edit.flag {
            return Err(PatchError::Syntax(format!(
                "`{}` is a property, not a flag",
                edit.path
            )));
        }
        return set_hdr_mode(text, parent, edit.value.trim());
    }
    if let Some(parent) = vrr_on_demand_parent(&path) {
        if edit.flag {
            return Err(PatchError::Syntax(format!(
                "`{}` is a property, not a flag",
                edit.path
            )));
        }
        return set_vrr_on_demand(text, parent, edit.value.trim());
    }
    // A `workspace "<name>"` written childless or inline must become a real
    // block before a child key is patched into it; otherwise the scan cannot
    // see it and the patch would append a duplicate workspace stanza.
    if path.len() > 1
        && path[0].name == "workspace"
        && let Some(expanded) = nodes::expand_workspace_block(text, &path[0])?
    {
        let patched = patch(&expanded, edit)?;
        // Keep the original form when the edit changes nothing.
        return Ok(if patched == expanded {
            text.to_owned()
        } else {
            patched
        });
    }
    let value = if let Some(curve) = &curve {
        curve.clone()
    } else if edit.flag {
        normalize(Kind::Flag, &edit.value).map_err(PatchError::Syntax)?
    } else if edit.raw {
        edit.value.trim().to_owned()
    } else {
        quote_if_needed(&edit.value)
    };
    let scan = scan(text)?;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let trailing_newline = text.ends_with('\n');

    // A childless `hdr mode="on"` node must become a block before a valid
    // child (`reference-luminance`) can be added.
    if let Some(parent) = hdr_child_parent(&path)
        && scan.block(parent).is_none()
        && let Some(key) = scan.key(parent)
    {
        return expand_hdr_node(text, key, &path.last().unwrap().name, &value);
    }

    // A raw row that names an existing node edits that node's header instead
    // of a `key value` line: `geometry x=… y=…`, `light spread=…`, or a
    // property-bearing block such as `hdr mode="on" { … }`.
    if edit.raw && !edit.flag {
        let key_has_properties =
            selected_key(&scan, &path, occurrence).is_some_and(|key| is_property_list(&key.value));
        if scan.block(&path).is_some() || key_has_properties {
            return set_block_header_at(text, &edit.path, edit.value.trim(), occurrence);
        }
    }

    if let Some(curve) = &curve
        && let Some(key) = selected_key(&scan, &path, occurrence)
    {
        let unchanged =
            key.value == *curve || unquote_single(curve).is_some_and(|plain| plain == key.value);
        if unchanged {
            return Ok(text.to_owned());
        }
        let key_name = &path.last().unwrap().name;
        lines[key.line] = format!("{}{} {curve}{}", " ".repeat(key.indent), key_name, key.tail);
        return Ok(join_lines_with(lines, trailing_newline, line_ending(text)));
    }
    if let Some(key) = selected_key(&scan, &path, occurrence) {
        if edit.flag {
            // A present flag is already enabled; keep any properties it has
            // (for example `variable-refresh-rate on-demand=true`).
            if value == "true" {
                return Ok(text.to_owned());
            }
            lines.remove(key.line);
            return Ok(join_lines_with(lines, trailing_newline, line_ending(text)));
        }
        let logical = if edit.raw {
            unquote_single(edit.value.trim()).unwrap_or_else(|| edit.value.trim().to_owned())
        } else {
            edit.value.clone()
        };
        if key.value == logical {
            return Ok(text.to_owned());
        }
        let key_name = &path.last().unwrap().name;
        lines[key.line] = format!("{}{} {value}{}", " ".repeat(key.indent), key_name, key.tail);
        return Ok(join_lines_with(lines, trailing_newline, line_ending(text)));
    }
    // A flag that is not present is already disabled.
    if edit.flag && value == "false" {
        return Ok(text.to_owned());
    }
    // Creating a raw node header is a write like any other: run the same
    // validation `set_block_header` uses for existing nodes, so an invalid
    // `geometry x=0`, `light bogus=1` or preset reference is rejected before
    // it reaches the file (the later `validate` pass re-applies the same bytes
    // and cannot catch it).
    if edit.header && !edit.flag {
        validate_header(&path, edit.value.trim())?;
    }
    if path.len() == 1 {
        let key = &path[0].name;
        let mut line = " ".repeat(0) + key;
        if !edit.flag {
            line.push(' ');
            line.push_str(&value);
        }
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(line);
        return Ok(join_lines_with(lines, trailing_newline, line_ending(text)));
    }

    let (blocks, key) = (&path[..path.len() - 1], path.last().unwrap());
    // Longest existing block prefix of the requested path.
    let mut prefix_len = blocks.len();
    while prefix_len > 0 && scan.block(&blocks[..prefix_len]).is_none() {
        prefix_len -= 1;
    }

    let (insert_at, base_indent) = if prefix_len == 0 {
        (lines.len(), 0usize)
    } else {
        let block = scan.block(&blocks[..prefix_len]).unwrap();
        let close = block.close_line.ok_or_else(|| {
            PatchError::MissingClosingBrace(
                blocks[..prefix_len]
                    .iter()
                    .map(Segment::to_string)
                    .collect::<Vec<_>>()
                    .join("."),
            )
        })?;
        (close, block.key_indent.unwrap_or(block.header_indent + 4))
    };

    let mut block_lines = Vec::new();
    for (depth, segment) in blocks[prefix_len..].iter().enumerate() {
        block_lines.push(format!(
            "{}{} {{",
            " ".repeat(base_indent + depth * 4),
            segment
        ));
    }
    let key_indent = base_indent + (blocks.len() - prefix_len) * 4;
    block_lines.push(if edit.flag {
        format!("{}{key}", " ".repeat(key_indent))
    } else {
        format!("{}{key} {value}", " ".repeat(key_indent))
    });
    for depth in (0..blocks.len() - prefix_len).rev() {
        block_lines.push(format!("{}}}", " ".repeat(base_indent + depth * 4)));
    }

    let mut inserted = block_lines;
    if prefix_len == 0 && !lines.is_empty() {
        inserted.insert(0, String::new());
    }
    for (offset, line) in inserted.into_iter().enumerate() {
        lines.insert(insert_at + offset, line);
    }
    Ok(join_lines_with(lines, trailing_newline, line_ending(text)))
}

/// Splits a comma-separated list of preset sizes and validates each entry.
pub(crate) fn split_size_list(value: &str) -> Result<Vec<String>, PatchError> {
    let mut sizes = Vec::new();
    for part in value.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let tokens = tokens(part);
        let valid = match tokens.as_slice() {
            [kind, amount] if kind == "proportion" => amount.parse::<f64>().is_ok(),
            [kind, amount] if kind == "fixed" => amount.parse::<i64>().is_ok(),
            _ => false,
        };
        if !valid {
            return Err(PatchError::Syntax(format!(
                "`{part}` must be `proportion <0..1>` or `fixed <pixels>`"
            )));
        }
        sizes.push(format!("{} {}", tokens[0], tokens[1]));
    }
    Ok(sizes)
}

/// The dominant line ending of `text`; edits keep it so files do not churn.
pub(crate) fn line_ending(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

pub(crate) fn join_lines_with(
    lines: Vec<String>,
    trailing_newline: bool,
    separator: &str,
) -> String {
    let mut text = lines.join(separator);
    if trailing_newline {
        text.push_str(separator);
    }
    text
}

/// Removes the key line at `path`, leaving every other byte untouched.
///
/// Removing a key that is not present is a no-op.
pub fn remove_key(text: &str, path: &str) -> Result<String, PatchError> {
    let requested = path.to_owned();
    let path = parse_path(path)?;
    if let Some((parent, kind)) = special_block(&path) {
        return match kind {
            "default-column-width" => nodes::remove_block_at(text, parent, kind),
            "preset-column-widths" => nodes::remove_block_at(text, parent, kind),
            "preset-window-heights" => nodes::remove_block_at(text, parent, kind),
            _ => Ok(text.to_owned()),
        };
    }
    // A repeated key is a list: unsetting it drops every entry, not just the
    // first one.
    if catalog::is_repeatable(&path) {
        let mut out = text.to_owned();
        loop {
            let count = scan(&out)?
                .keys
                .iter()
                .filter(|key| path_matches(&path, &key.path))
                .count();
            if count == 0 {
                break;
            }
            out = nodes::remove_repeated_value(&out, &requested, count - 1)?;
        }
        return Ok(out);
    }
    let scan = scan(text)?;
    let Some(key) = scan.key(&path) else {
        return Ok(text.to_owned());
    };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines.remove(key.line);
    Ok(join_lines_with(
        lines,
        text.ends_with('\n'),
        line_ending(text),
    ))
}

/// Applies several edits in order.
pub fn patch_many(text: &str, edits: &[Edit]) -> Result<String, PatchError> {
    let mut current = text.to_owned();
    for edit in edits {
        current = patch(&current, edit)?;
    }
    Ok(current)
}

/// The niri-compatible config path, Loom naming first: `$LOOM_NIRI_CONFIG`,
/// then `$NIRI_CONFIG`, then the first existing of
/// `$XDG_CONFIG_HOME/loom-niri/config.kdl` and `niri/config.kdl` (same under
/// `~/.config`). With neither present the Loom path is returned, so a Loom tool
/// never creates a niri config by accident.
pub fn config_path() -> PathBuf {
    if let Some(path) =
        std::env::var_os("LOOM_NIRI_CONFIG").or_else(|| std::env::var_os("NIRI_CONFIG"))
    {
        return PathBuf::from(path);
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_default();
    pick_config_path(&base)
}

fn pick_config_path(base: &Path) -> PathBuf {
    let loom = base.join("loom-niri/config.kdl");
    if loom.exists() {
        return loom;
    }
    let niri = base.join("niri/config.kdl");
    if niri.exists() {
        return niri;
    }
    loom
}

/// Writes `text` to `path`, copying the previous file to
/// `<name>.bak-<epoch>`. With `dry_run`, nothing is written.
pub fn save(path: &Path, text: &str, dry_run: bool) -> std::io::Result<Option<PathBuf>> {
    if dry_run {
        return Ok(None);
    }
    // Writing through a symlink must update its target, not replace the link:
    // Noctalia's palette is commonly linked between the two config trees.
    let path = &resolved_write_path(path);
    let backup = if path.exists() {
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "config.kdl".to_owned());
        // Two saves in the same second must not overwrite each other.
        let mut backup = path.with_file_name(format!("{file_name}.bak-{epoch}"));
        let mut counter = 1;
        while backup.exists() {
            backup = path.with_file_name(format!("{file_name}.bak-{epoch}-{counter}"));
            counter += 1;
        }
        std::fs::copy(path, &backup)?;
        Some(backup)
    } else {
        None
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_file_name(format!(
        "{}.tmp",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "config.kdl".to_owned())
    ));
    std::fs::write(&temp, text)?;
    std::fs::rename(temp, path)?;
    Ok(backup)
}

/// The file a write should replace: a symlink's target, or `path` itself.
pub fn resolved_write_path(path: &Path) -> PathBuf {
    if std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    } else {
        path.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_path_prefers_loom_config_and_falls_back() {
        let unique = format!(
            "loom-settings-path-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let base = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&base).unwrap();

        assert_eq!(pick_config_path(&base), base.join("loom-niri/config.kdl"));

        std::fs::create_dir_all(base.join("niri")).unwrap();
        std::fs::write(base.join("niri/config.kdl"), "").unwrap();
        assert_eq!(pick_config_path(&base), base.join("niri/config.kdl"));

        std::fs::create_dir_all(base.join("loom-niri")).unwrap();
        std::fs::write(base.join("loom-niri/config.kdl"), "").unwrap();
        assert_eq!(pick_config_path(&base), base.join("loom-niri/config.kdl"));

        std::fs::remove_dir_all(&base).unwrap();
    }

    const CONFIG: &str = r#"// niri config
input {
    keyboard {
        repeat-delay 300 // fast
        repeat-rate 40
    }

    touchpad {
        tap
        natural-scroll
    }
}

layout {
    gaps 16
    center-focused-column "never"
}

output "eDP-1" {
    scale 1.5
}

output "HDMI-A-1" {
    scale 1
}

prefer-no-csd
"#;

    fn value_of(text: &str, path: &str) -> Option<String> {
        current(text, path).unwrap()
    }

    #[test]
    fn scans_nested_blocks_and_outputs() {
        let scan = scan(CONFIG).unwrap();
        assert_eq!(value_of(CONFIG, "layout.gaps").as_deref(), Some("16"));
        assert_eq!(
            value_of(CONFIG, "input.keyboard.repeat-delay").as_deref(),
            Some("300")
        );
        assert_eq!(
            value_of(CONFIG, "output \"eDP-1\".scale").as_deref(),
            Some("1.5")
        );
        assert_eq!(
            value_of(CONFIG, "output \"HDMI-A-1\".scale").as_deref(),
            Some("1")
        );
        assert!(
            scan.block(&parse_path("output \"eDP-1\"").unwrap())
                .is_some()
        );
        // Bare flags are reported as `true` while the line is present.
        assert_eq!(
            value_of(CONFIG, "input.touchpad.tap").as_deref(),
            Some("true")
        );
    }

    #[test]
    fn braces_inside_quoted_values_are_content_not_blocks() {
        let text = "layout {\n    border {\n        shader {\n            source \"vec4 sample(vec2 uv) { return tex2D_screen(uv); }\"\n            enable true\n        }\n    }\n}\n";
        let source = "vec4 sample(vec2 uv) { return tex2D_screen(uv); }";
        assert_eq!(
            value_of(text, "layout.border.shader.source").as_deref(),
            Some(source)
        );
        assert_eq!(
            value_of(text, "layout.border.shader.enable").as_deref(),
            Some("true")
        );
        // Re-applying the shown value is a byte-identical no-op.
        let edit = Edit::string("layout.border.shader.source", source);
        assert_eq!(patch(text, &edit).unwrap(), text);
    }

    #[test]
    fn replaces_a_value_and_keeps_comments() {
        let edit = Edit::new("input.keyboard.repeat-delay", "250");
        let patched = patch(CONFIG, &edit).unwrap();
        assert!(patched.contains("        repeat-delay 250 // fast"));
        assert!(patched.contains("// niri config"));
        assert_eq!(
            value_of(&patched, "input.keyboard.repeat-delay").as_deref(),
            Some("250")
        );
        // Everything else is byte-identical.
        let before: Vec<_> = CONFIG
            .lines()
            .filter(|l| !l.contains("repeat-delay"))
            .collect();
        let after: Vec<_> = patched
            .lines()
            .filter(|l| !l.contains("repeat-delay"))
            .collect();
        assert_eq!(before, after);
    }

    #[test]
    fn repeated_settings_are_patched_as_one_ordered_list() {
        let config = "debug {\n    ignore-drm-device \"/dev/dri/card1\"\n    render-drm-device \"/dev/dri/renderD128\"\n    ignore-drm-device \"/dev/dri/card2\"\n}\n\nworkspace \"chat\" {\n    open-on-output \"eDP-1\"\n    hidden true\n    open-on-output \"DP-1\"\n}\n";
        let path = "debug.ignore-drm-device";

        // Reading joins every occurrence in file order.
        let shown = value_of(config, path).expect("the fixture sets it");
        assert_eq!(shown, "/dev/dri/card1\n/dev/dri/card2");
        // Re-applying what is shown is a byte-identical no-op.
        assert_eq!(patch(config, &Edit::new(path, shown)).unwrap(), config);

        // A plain edit replaces the whole list instead of only the first entry.
        let patched = patch(config, &Edit::new(path, "/dev/dri/card9")).unwrap();
        assert_eq!(
            nodes::repeated_values(&patched, path).unwrap(),
            vec!["/dev/dri/card9"]
        );
        assert!(patched.contains("/dev/dri/renderD128"));

        // A list edit keeps the requested order.
        let patched = patch(config, &Edit::list(path, ["/dev/a", "/dev/b"])).unwrap();
        assert_eq!(
            nodes::repeated_values(&patched, path).unwrap(),
            vec!["/dev/a", "/dev/b"]
        );

        // Workspace lists are edited inside their own block only.
        let workspace = r#"workspace "chat".open-on-output"#;
        let patched = patch(config, &Edit::list(workspace, ["HDMI-A-1", "DP-2"])).unwrap();
        assert_eq!(
            nodes::repeated_values(&patched, workspace).unwrap(),
            vec!["HDMI-A-1", "DP-2"]
        );
        assert!(patched.contains("hidden true"));

        // Unsetting a repeated key removes every occurrence.
        let cleared = remove_key(config, path).unwrap();
        assert!(nodes::repeated_values(&cleared, path).unwrap().is_empty());
        assert!(cleared.contains("render-drm-device"));
    }

    #[test]
    fn edits_only_the_addressed_output() {
        let edit = Edit::new("output \"eDP-1\".scale", "2");
        let patched = patch(CONFIG, &edit).unwrap();
        assert_eq!(
            value_of(&patched, "output \"eDP-1\".scale").as_deref(),
            Some("2")
        );
        assert_eq!(
            value_of(&patched, "output \"HDMI-A-1\".scale").as_deref(),
            Some("1")
        );
    }

    #[test]
    fn edits_only_the_addressed_keyboard_device() {
        let text = "input {\n    keyboard \"first\" {\n        repeat-delay 100\n    }\n    keyboard \"second\" {\n        repeat-delay 200\n    }\n}\n";
        let patched = patch(
            text,
            &Edit::new(r#"input.keyboard "second".repeat-delay"#, "250"),
        )
        .unwrap();
        assert_eq!(
            value_of(&patched, r#"input.keyboard "first".repeat-delay"#).as_deref(),
            Some("100")
        );
        assert_eq!(
            value_of(&patched, r#"input.keyboard "second".repeat-delay"#).as_deref(),
            Some("250")
        );
    }

    #[test]
    fn the_unnamed_keyboard_block_is_the_global_one() {
        let text = "input {\n    keyboard \"first\" {\n        repeat-delay 100\n    }\n}\n";
        // The global row represents the unnamed block only, not the first device.
        assert_eq!(value_of(text, "input.keyboard.repeat-delay"), None);
        let patched = patch(text, &Edit::new("input.keyboard.repeat-delay", "300")).unwrap();
        assert_eq!(
            value_of(&patched, r#"input.keyboard "first".repeat-delay"#).as_deref(),
            Some("100")
        );
        assert_eq!(
            value_of(&patched, "input.keyboard.repeat-delay").as_deref(),
            Some("300")
        );
    }

    #[test]
    fn no_op_when_value_is_already_set() {
        let edit = Edit::new("layout.gaps", "16");
        assert_eq!(patch(CONFIG, &edit).unwrap(), CONFIG);
    }

    #[test]
    fn inserts_missing_key_into_existing_block() {
        let edit = Edit::new("layout.empty-workspace-above-first", "true");
        let patched = patch(CONFIG, &edit).unwrap();
        assert!(patched.contains("    empty-workspace-above-first true\n}"));
        assert_eq!(
            value_of(&patched, "layout.empty-workspace-above-first").as_deref(),
            Some("true")
        );
        // The closing brace position is preserved after the new line.
        assert!(patched.contains(
            "    center-focused-column \"never\"\n    empty-workspace-above-first true\n}"
        ));
    }

    #[test]
    fn inserts_missing_nested_block() {
        let edit = Edit::new("input.touchpad.dwt", "true");
        let patched = patch(CONFIG, &edit).unwrap();
        assert!(patched.contains("        dwt true\n    }"));
        assert_eq!(
            value_of(&patched, "input.touchpad.dwt").as_deref(),
            Some("true")
        );
    }

    #[test]
    fn creates_missing_root_block() {
        let text = "layout {\n    gaps 16\n}\n";
        let edit = Edit::new("animations.slowdown", "2.5");
        let patched = patch(text, &edit).unwrap();
        assert!(patched.ends_with("\n\nanimations {\n    slowdown 2.5\n}\n"));
        assert_eq!(
            value_of(&patched, "animations.slowdown").as_deref(),
            Some("2.5")
        );
    }

    #[test]
    fn creates_missing_output_block() {
        let text = "layout {\n    gaps 16\n}\n";
        let edit = Edit::new("output \"DP-2\".scale", "1.25");
        let patched = patch(text, &edit).unwrap();
        assert!(patched.contains("output \"DP-2\" {\n    scale 1.25\n}"));
        assert_eq!(
            value_of(&patched, "output \"DP-2\".scale").as_deref(),
            Some("1.25")
        );
    }

    #[test]
    fn quotes_values_that_need_it() {
        let edit = Edit::new("screenshot-path", "~/Pictures/Screenshots");
        let patched = patch(CONFIG, &edit).unwrap();
        assert!(patched.contains("screenshot-path \"~/Pictures/Screenshots\""));
        assert_eq!(
            value_of(&patched, "screenshot-path").as_deref(),
            Some("~/Pictures/Screenshots")
        );
    }

    #[test]
    fn ignores_braces_and_keys_inside_comments() {
        let text = r#"// layout { gaps 999 }
layout {
    /* gaps 1 */
    gaps 8
}
"#;
        let scan = scan(text).unwrap();
        assert_eq!(scan.value(&parse_path("layout.gaps").unwrap()), Some("8"));
        let patched = patch(text, &Edit::new("layout.gaps", "10")).unwrap();
        assert!(patched.contains("    gaps 10\n"));
        assert!(patched.contains("// layout { gaps 999 }"));
        assert!(patched.contains("/* gaps 1 */"));
    }

    #[test]
    fn patch_occurrence_edits_only_the_selected_definition() {
        let text = "layout {\n    gaps 4\n    gaps 4\n    gaps 4\n}\n";
        let patched = patch_occurrence(text, &Edit::new("layout.gaps", "8"), 1).unwrap();
        assert_eq!(patched, "layout {\n    gaps 4\n    gaps 8\n    gaps 4\n}\n");
    }

    #[test]
    fn patch_occurrence_edits_the_selected_property_list() {
        let text = "region-shader {\n    geometry x=0 y=0 width=10 height=10\n    geometry x=0 y=0 width=10 height=10\n}\n";
        let patched = patch_occurrence(
            text,
            &Edit::raw("region-shader.geometry", "x=1 y=2 width=20 height=20"),
            1,
        )
        .unwrap();
        assert_eq!(
            patched,
            "region-shader {\n    geometry x=0 y=0 width=10 height=10\n    geometry x=1 y=2 width=20 height=20\n}\n"
        );
    }

    #[test]
    fn patch_many_applies_all_edits() {
        let edits = [
            Edit::new("layout.gaps", "24"),
            Edit::new("input.keyboard.repeat-rate", "60"),
            Edit::new("cursor.hide-after-ms", "2000"),
        ];
        let patched = patch_many(CONFIG, &edits).unwrap();
        assert_eq!(value_of(&patched, "layout.gaps").as_deref(), Some("24"));
        assert_eq!(
            value_of(&patched, "input.keyboard.repeat-rate").as_deref(),
            Some("60")
        );
        assert_eq!(
            value_of(&patched, "cursor.hide-after-ms").as_deref(),
            Some("2000")
        );
        // Re-applying is a no-op.
        assert_eq!(patch_many(&patched, &edits).unwrap(), patched);
    }

    #[test]
    fn set_block_header_replaces_only_the_header() {
        let text = "region-shader {\n    geometry x=0 y=0 width=100 height=100\n}\n";
        let patched = set_block_header(
            text,
            "region-shader.geometry",
            "x=10 y=20 width=200 height=50",
        )
        .unwrap();
        assert_eq!(
            patched,
            "region-shader {\n    geometry x=10 y=20 width=200 height=50\n}\n"
        );
    }

    #[test]
    fn set_block_header_replaces_a_value_argument_too() {
        let text = "global-shader {\n    source \"vec4 x = 1.0;\"\n}\n";
        let patched = set_block_header(text, "global-shader.source", "\"vec4 y = 2.0;\"").unwrap();
        assert_eq!(
            patched,
            "global-shader {\n    source \"vec4 y = 2.0;\"\n}\n"
        );
    }

    #[test]
    fn set_block_header_keeps_argument_bearing_node_names() {
        let text = "output-shaders {\n    preset \"cinema\" {\n        preset \"saturation\" amount=0.5\n    }\n}\n";
        let patched = set_block_header(
            text,
            r#"output-shaders.preset "cinema".preset"#,
            "amount=1.5",
        )
        .unwrap();
        assert_eq!(
            patched,
            "output-shaders {\n    preset \"cinema\" {\n        preset \"saturation\" amount=1.5\n    }\n}\n"
        );
        niri_config::Config::parse_mem(&patched).expect("edited preset reference parses");
    }

    #[test]
    fn set_block_header_refuses_a_line_with_several_nodes() {
        let text = "global-shader {\n    redraw \"auto\"; reads-cursor true\n}\n";
        let err = set_block_header(text, "global-shader.redraw", "\"on\"").unwrap_err();
        assert!(err.to_string().contains("shares its line"), "{err}");
    }

    #[test]
    fn set_block_header_rejects_malformed_headers() {
        let text = "region-shader {\n    geometry x=0 y=0 width=100 height=100\n}\n";
        for raw in [
            "x=0 {",
            "x=0 }",
            "x=0 // note",
            "x=0 /* note */",
            "x=0\ny=0",
            "x=0; y=0",
            "\"unterminated",
        ] {
            assert!(
                set_block_header(text, "region-shader.geometry", raw).is_err(),
                "{raw} was accepted"
            );
        }
    }

    #[test]
    fn set_block_header_rejects_headers_the_compositor_would_reject() {
        let geometry = "region-shader {\n    geometry x=0 y=0 width=100 height=100\n}\n";
        // GeometryPart requires x, y, width and height.
        assert!(set_block_header(geometry, "region-shader.geometry", "x=0").is_err());
        // Clearing it would leave a bare `geometry` node.
        assert!(set_block_header(geometry, "region-shader.geometry", " ").is_err());
        // Repeating the node name would produce `geometry geometry x=0`.
        assert!(set_block_header(geometry, "region-shader.geometry", "geometry x=0").is_err());

        let light = "layout {\n    focus-ring {\n        shader {\n            path \"/tmp/ring.frag\"\n            light spread=80\n        }\n    }\n}\n";
        // DecorationLight has no `bogus` property.
        assert!(set_block_header(light, "layout.focus-ring.shader.light", "bogus=1").is_err());

        // A valid header still succeeds, and clearing a node whose properties
        // all have defaults is allowed.
        assert_eq!(
            set_block_header(
                light,
                "layout.focus-ring.shader.light",
                "enable=false intensity=2"
            )
            .unwrap(),
            "layout {\n    focus-ring {\n        shader {\n            path \"/tmp/ring.frag\"\n            light enable=false intensity=2\n        }\n    }\n}\n"
        );
        assert_eq!(
            set_block_header(light, "layout.focus-ring.shader.light", " ").unwrap(),
            "layout {\n    focus-ring {\n        shader {\n            path \"/tmp/ring.frag\"\n            light\n        }\n    }\n}\n"
        );
    }

    #[test]
    fn set_block_header_keeps_a_block_body_and_comment() {
        let text = "output \"eDP-1\" {\n    hdr mode=\"on\" { // keep\n        reference-luminance 300\n    }\n}\n";
        let patched = set_block_header(text, "output \"eDP-1\".hdr", "mode=\"off\"").unwrap();
        assert_eq!(
            patched,
            "output \"eDP-1\" {\n    hdr mode=\"off\" { // keep\n        reference-luminance 300\n    }\n}\n"
        );
    }

    #[test]
    fn replaces_a_whole_pass_chain() {
        let text = "global-shader {\n    enable\n    pass {\n        path \"/a.frag\"\n    }\n    pass {\n        path \"/b.frag\"\n    }\n    redraw \"auto\"\n}\n";
        let out = set_pass_chain(
            text,
            "global-shader",
            "    pass {\n        path \"/c.frag\"\n    }",
        )
        .unwrap();
        assert!(!out.contains("/a.frag"));
        assert!(!out.contains("/b.frag"));
        assert!(out.contains("/c.frag"));
        assert!(out.contains("redraw \"auto\""));
    }

    #[test]
    fn pass_chain_is_added_to_an_existing_shader_block() {
        let text = "global-shader {\n    enable\n}\n";
        let out = set_pass_chain(text, "global-shader", "pass {\n    path \"/c.frag\"\n}").unwrap();
        assert_eq!(
            out,
            "global-shader {\n    enable\n    pass {\n        path \"/c.frag\"\n    }\n}\n"
        );
        niri_config::Config::parse_mem(&out).expect("added pass chain parses");
    }

    #[test]
    fn pass_chain_creates_a_missing_parent_block() {
        let out = set_pass_chain("", "global-shader", "pass {\n    path \"/a.frag\"\n}").unwrap();
        assert_eq!(
            out,
            "global-shader {\n    pass {\n        path \"/a.frag\"\n    }\n}"
        );
        niri_config::Config::parse_mem(&out).expect("created parent parses");
    }

    #[test]
    fn pass_chain_round_trips_through_current_and_patch() {
        let text = "output \"eDP-1\" {\n    shader {\n        pass {\n            path \"/a.frag\"\n        }\n    }\n}\n";
        let value = current(text, "output \"eDP-1\".shader.pass-chain")
            .unwrap()
            .expect("chain value");
        assert_eq!(value, "pass {\n    path \"/a.frag\"\n}");
        let out = patch(
            text,
            &Edit::raw("output \"eDP-1\".shader.pass-chain", &value),
        )
        .unwrap();
        assert_eq!(out, text);
    }

    #[test]
    fn repeated_region_shaders_are_edited_as_one_fragment() {
        let text = "region-shader {\n    geometry x=0 y=0 width=10 height=10\n    pass {\n        path \"/a.frag\"\n    }\n}\n\nregion-shader {\n    geometry x=0 y=0 width=10 height=10\n    pass {\n        path \"/b.frag\"\n    }\n}\n";
        // The flat rows only reach the first block, so the chain spans them all.
        let value = current(text, "region-shader.pass-chain")
            .unwrap()
            .expect("chain value");
        assert!(
            value.contains("/a.frag") && value.contains("/b.frag"),
            "{value}"
        );
        // Whatever the row displays must save back unchanged.
        assert_eq!(set_pass_chain(text, "region-shader", &value).unwrap(), text);
    }

    #[test]
    fn clearing_a_region_pass_chain_keeps_the_region_fields() {
        let text = "region-shader {\n    geometry x=0 y=0 width=10 height=10\n    output \"eDP-1\"\n    mode \"niri\"\n    pass {\n        path \"/a.frag\"\n    }\n}\nregion-shader {\n    geometry x=20 y=0 width=5 height=5\n    pass {\n        path \"/b.frag\"\n    }\n}\n";
        let out = set_pass_chain(text, "region-shader", "").unwrap();
        assert!(out.contains("geometry x=0 y=0 width=10 height=10"), "{out}");
        assert!(out.contains("output \"eDP-1\""), "{out}");
        assert!(out.contains("mode \"niri\""), "{out}");
        assert!(out.contains("geometry x=20 y=0 width=5 height=5"), "{out}");
        assert!(!out.contains("/a.frag"), "{out}");
        assert!(!out.contains("/b.frag"), "{out}");
        assert_eq!(out.matches("region-shader {").count(), 2, "{out}");
        niri_config::Config::parse_mem(&out).expect("cleared region shaders parse");
    }

    #[test]
    fn replacing_a_pass_span_with_interleaved_keys_errors() {
        let text = "global-shader {\n    pass {\n        path \"/a.frag\"\n    }\n    enable\n    pass {\n        path \"/b.frag\"\n    }\n}\n";
        let err =
            set_pass_chain(text, "global-shader", "pass {\n    path \"/c.frag\"\n}").unwrap_err();
        assert!(
            err.to_string().contains("not part of a pass block"),
            "{err}"
        );
        // Clearing still removes only the passes and keeps `enable`.
        let cleared = set_pass_chain(text, "global-shader", "").unwrap();
        assert!(cleared.contains("enable"), "{cleared}");
        assert!(!cleared.contains("/a.frag"), "{cleared}");
        assert!(!cleared.contains("/b.frag"), "{cleared}");
        niri_config::Config::parse_mem(&cleared).expect("cleared shader parses");
    }

    #[test]
    fn children_on_a_block_header_line_are_seen() {
        let text = "workspace \"chat\" { hidden true\n}\nlayout {\n    gaps 16\n}\n";
        let scan = scan(text).unwrap();
        let block = scan
            .block(&parse_path("workspace \"chat\"").unwrap())
            .expect("header-line block");
        assert_eq!(block.close_line, Some(1));
        // The block is now visible, so the patch goes inside it instead of
        // appending a second workspace stanza.
        let patched = patch(text, &Edit::new("workspace \"chat\".hidden", "false")).unwrap();
        assert_eq!(patched.matches("workspace ").count(), 1);
        assert_eq!(
            current(&patched, "workspace \"chat\".hidden")
                .unwrap()
                .as_deref(),
            Some("false")
        );
        niri_config::Config::parse_mem(&patched).expect("patched workspace parses");
    }

    #[test]
    fn inline_blocks_never_get_a_line_inserted_above_them() {
        let inline = "output \"eDP-1\" { scale 2 }\n";
        let patched = patch(inline, &Edit::new("output \"eDP-1\".scale", "3")).unwrap();
        assert_eq!(
            patched.lines().next(),
            Some("output \"eDP-1\" { scale 2 }"),
            "a line was inserted above the inline block: {patched}"
        );

        let inline_hdr = "output \"eDP-1\" { hdr mode=\"on\" }\n";
        let err = patch(inline_hdr, &Edit::new("output \"eDP-1\".hdr.mode", "off")).unwrap_err();
        assert!(
            err.to_string().contains("cannot create"),
            "an inline hdr edit was not refused: {err}"
        );
    }

    #[test]
    fn raw_creation_validates_the_header() {
        let err = patch(
            "region-shader {\n}\n",
            &Edit::raw("region-shader.geometry", "x=0"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("geometry"), "{err}");

        let text = "layout {\n    focus-ring {\n        shader {\n            path \"/tmp/ring.frag\"\n        }\n    }\n}\n";
        let err = patch(
            text,
            &Edit::raw("layout.focus-ring.shader.light", "bogus=1"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("light"), "{err}");
    }

    #[test]
    fn save_creates_a_backup_and_writes_atomically() {
        let dir = std::env::temp_dir().join(format!("loom-settings-{}-save", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.kdl");
        std::fs::write(&path, "layout {\n    gaps 16\n}\n").unwrap();

        let backup = save(&path, "layout {\n    gaps 24\n}\n", false)
            .unwrap()
            .expect("backup");
        assert_eq!(
            std::fs::read_to_string(&backup).unwrap(),
            "layout {\n    gaps 16\n}\n"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "layout {\n    gaps 24\n}\n"
        );

        let dry = save(&path, "layout {\n    gaps 32\n}\n", true).unwrap();
        assert!(dry.is_none());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "layout {\n    gaps 24\n}\n"
        );
    }

    #[test]
    #[cfg(unix)]
    fn saving_through_a_symlink_keeps_the_link() {
        let dir = std::env::temp_dir().join(format!("loom-settings-{}-link", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("palette.kdl");
        let link = dir.join("noctalia.kdl");
        std::fs::write(&target, "gaps 1\n").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        save(&link, "gaps 2\n", false).unwrap().expect("backup");
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the symlink was replaced"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "gaps 2\n");
    }

    #[test]
    fn saves_in_the_same_second_keep_distinct_backups() {
        let dir =
            std::env::temp_dir().join(format!("loom-settings-{}-backups", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.kdl");
        std::fs::write(&path, "gaps 1\n").unwrap();

        let first = save(&path, "gaps 2\n", false).unwrap().unwrap();
        let second = save(&path, "gaps 3\n", false).unwrap().unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "gaps 1\n");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "gaps 2\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "gaps 3\n");
    }

    #[test]
    fn normalize_validates_and_canonicalizes() {
        assert_eq!(
            normalize(Kind::Bool { default: false }, "yes").unwrap(),
            "true".to_owned()
        );
        assert_eq!(
            normalize(
                Kind::Float {
                    min: 0.0,
                    max: 10.0,
                    default: None
                },
                "1.50"
            )
            .unwrap(),
            "1.5".to_owned()
        );
        assert_eq!(
            normalize(Kind::Choice(&["never", "always"]), "always").unwrap(),
            "always".to_owned()
        );
        assert!(
            normalize(
                Kind::Float {
                    min: 0.0,
                    max: 1.0,
                    default: None
                },
                "5"
            )
            .is_err()
        );
        assert!(
            normalize(
                Kind::Int {
                    min: 0,
                    max: 10,
                    default: None
                },
                "1.5"
            )
            .is_err()
        );
        assert!(normalize(Kind::Choice(&["a", "b"]), "c").is_err());
    }

    #[test]
    fn catalog_paths_parse_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for spec in CATALOG {
            let path = parse_path(spec.path).unwrap();
            assert!(!path.is_empty());
            assert!(seen.insert(spec.path), "duplicate path {}", spec.path);
        }
    }

    #[test]
    fn keyboard_device_arguments_match_case_insensitively() {
        let text = "input {\n    keyboard \"My Keyboard\" {\n        repeat-delay 100\n    }\n}\n";
        assert_eq!(
            current(text, r#"input.keyboard "my keyboard".repeat-delay"#).unwrap(),
            Some("100".to_owned())
        );
        // Other argument-bearing nodes stay exact: workspace names are not
        // device names.
        let workspaces = "workspace \"Main\" {\n    hidden true\n}\n";
        assert_eq!(
            current(workspaces, "workspace \"main\".hidden").unwrap(),
            None
        );
    }

    #[test]
    fn header_properties_resolve_the_last_repeated_node() {
        // Two blocks with the same path: the last one is effective, so both
        // the read and the write must target it.
        let vrr = "output \"eDP-1\" {\n    variable-refresh-rate on-demand=true\n}\noutput \"eDP-1\" {\n    variable-refresh-rate on-demand=false\n}\n";
        assert_eq!(
            current_last(vrr, "output \"eDP-1\".variable-refresh-rate.on-demand").unwrap(),
            Some("false".to_owned())
        );
        let patched = patch(
            vrr,
            &Edit::new(
                "output \"eDP-1\".variable-refresh-rate.on-demand",
                "true",
            ),
        )
        .unwrap();
        // The first block stays byte-identical; only the second changed.
        assert_eq!(
            patched,
            "output \"eDP-1\" {\n    variable-refresh-rate on-demand=true\n}\noutput \"eDP-1\" {\n    variable-refresh-rate on-demand=true\n}\n"
        );
        assert_eq!(
            current_last(&patched, "output \"eDP-1\".variable-refresh-rate.on-demand").unwrap(),
            Some("true".to_owned())
        );

        let hdr = "output \"eDP-1\" {\n    hdr mode=\"on\"\n}\noutput \"eDP-1\" {\n    hdr mode=\"off\"\n}\n";
        assert_eq!(
            current_last(hdr, "output \"eDP-1\".hdr.mode").unwrap(),
            Some("off".to_owned())
        );
        let patched =
            patch(hdr, &Edit::new("output \"eDP-1\".hdr.mode", "on")).unwrap();
        assert_eq!(
            patched,
            "output \"eDP-1\" {\n    hdr mode=\"on\"\n}\noutput \"eDP-1\" {\n    hdr mode=\"on\"\n}\n"
        );
        assert_eq!(
            current_last(&patched, "output \"eDP-1\".hdr.mode").unwrap(),
            Some("on".to_owned())
        );
    }

    #[test]
    fn custom_shader_path_resolves_the_last_block() {
        let text = "layout {\n    focus-ring {\n        shader {\n            custom-shader path=\"/tmp/first.frag\"\n        }\n    }\n}\nlayout {\n    focus-ring {\n        shader {\n            custom-shader path=\"/tmp/second.frag\"\n        }\n    }\n}\n";
        let path = "layout.focus-ring.shader.custom-shader.path";
        assert_eq!(
            current_last(text, path).unwrap(),
            Some("/tmp/second.frag".to_owned())
        );
        let patched = patch(text, &Edit::string(path, "/tmp/third.frag")).unwrap();
        assert!(patched.contains("/tmp/first.frag"));
        assert!(patched.contains("/tmp/third.frag"));
        assert!(!patched.contains("/tmp/second.frag"));
    }
}
