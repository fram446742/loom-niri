//! Node-level editing for constructs that are not a single `key value` line:
//! `binds`, `window-rule`/`layer-rule`, `spawn-at-startup`, `environment`, and
//! the layout settings written as blocks (`default-column-width`,
//! `preset-column-widths` and `preset-window-heights`).
//!
//! Everything here is line-oriented and text-preserving: helpers only replace
//! the span of the node they own, leaving comments, ordering and unrelated
//! bytes untouched.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::catalog::{Kind, catalog_for};
use crate::{
    Edit, PatchError, Segment, current, indent_of, join_lines_with, patch, quote_if_needed, scan,
    tokens,
};

/// One KDL node found by [`nodes`].
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub name: String,
    /// Non-property arguments, unquoted.
    pub args: Vec<String>,
    /// `key=value` properties, unquoted.
    pub properties: Vec<(String, String)>,
    pub depth: usize,
    pub parent: Option<usize>,
    pub start_line: usize,
    pub end_line: usize,
    pub block: bool,
    /// True when the node's block closes on its header line.
    pub inline: bool,
    pub closed: bool,
    /// Original header text without the opening brace.
    pub raw_header: String,
}

impl Node {
    pub fn property(&self, name: &str) -> Option<&str> {
        self.properties
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Returns two length-preserving views of `line`:
///
/// - the first blanks comments *and* string contents, for brace/`;` scanning;
/// - the second blanks only comments, so header text can be sliced from the original while trailing
///   comments are ignored.
fn blank_code(line: &str, in_block_comment: &mut bool) -> (String, String, bool) {
    let mut code = String::with_capacity(line.len());
    let mut content = String::with_capacity(line.len());
    let mut index = 0;
    let mut unterminated = false;
    while index < line.len() {
        if *in_block_comment {
            if line[index..].starts_with("*/") {
                code.push_str("  ");
                content.push_str("  ");
                index += 2;
                *in_block_comment = false;
            } else {
                let ch = line[index..].chars().next().unwrap();
                let spaces = " ".repeat(ch.len_utf8());
                code.push_str(&spaces);
                content.push_str(&spaces);
                index += ch.len_utf8();
            }
            continue;
        }
        if line[index..].starts_with("//") {
            let spaces = " ".repeat(line.len() - index);
            code.push_str(&spaces);
            content.push_str(&spaces);
            break;
        }
        if line[index..].starts_with("/*") {
            code.push_str("  ");
            content.push_str("  ");
            index += 2;
            *in_block_comment = true;
            continue;
        }
        let ch = line[index..].chars().next().unwrap();
        if ch != '"' {
            code.push(ch);
            content.push(ch);
            index += ch.len_utf8();
            continue;
        }
        // String: blank it fully in `code`; keep it verbatim in `content`.
        code.push(' ');
        content.push('"');
        index += 1;
        let mut closed = false;
        while index < line.len() {
            let inner = line[index..].chars().next().unwrap();
            if inner == '\\' {
                code.push_str(&" ".repeat(inner.len_utf8()));
                content.push(inner);
                index += inner.len_utf8();
                if index < line.len() {
                    let escaped = line[index..].chars().next().unwrap();
                    code.push_str(&" ".repeat(escaped.len_utf8()));
                    content.push(escaped);
                    index += escaped.len_utf8();
                }
                continue;
            }
            if inner == '"' {
                code.push(' ');
                content.push('"');
                index += 1;
                closed = true;
                break;
            }
            code.push_str(&" ".repeat(inner.len_utf8()));
            content.push(inner);
            index += inner.len_utf8();
        }
        if !closed {
            unterminated = true;
        }
    }
    (code, content, unterminated)
}

fn trim_bounds(code: &str, start: usize, end: usize) -> (usize, usize) {
    let slice = &code[start..end];
    let trimmed = slice.trim_start();
    let leading = slice.len() - trimmed.len();
    let trimmed = trimmed.trim_end();
    (start + leading, start + leading + trimmed.len())
}

/// Reads one token, keeping quoted spaces and unescaping quoted characters.
/// Returns the token and the output index where its first quoted section began.
fn read_token(raw: &str, index: &mut usize) -> (String, Option<usize>) {
    let mut out = String::new();
    let mut quote_start = None;
    let mut quoted = false;
    while *index < raw.len() {
        let ch = raw[*index..].chars().next().unwrap();
        if quoted {
            if ch == '\\' {
                *index += 1;
                if *index < raw.len() {
                    let escaped = raw[*index..].chars().next().unwrap();
                    out.push(escaped);
                    *index += escaped.len_utf8();
                }
                continue;
            }
            if ch == '"' {
                quoted = false;
            } else {
                out.push(ch);
            }
            *index += ch.len_utf8();
            continue;
        }
        if ch == '"' {
            quoted = true;
            quote_start.get_or_insert(out.len());
            *index += 1;
            continue;
        }
        if ch.is_whitespace() {
            break;
        }
        out.push(ch);
        *index += ch.len_utf8();
    }
    (out, quote_start)
}

fn parse_header(raw: &str) -> (String, Vec<String>, Vec<(String, String)>) {
    let mut index = 0;
    let mut tokens = Vec::new();
    while index < raw.len() {
        while index < raw.len() && raw[index..].chars().next().unwrap().is_whitespace() {
            index += raw[index..].chars().next().unwrap().len_utf8();
        }
        if index >= raw.len() {
            break;
        }
        let (token, quote_start) = read_token(raw, &mut index);
        if !token.is_empty() {
            tokens.push((token, quote_start));
        }
    }
    let mut tokens = tokens.into_iter();
    let name = tokens.next().map(|(token, _)| token).unwrap_or_default();
    let mut args = Vec::new();
    let mut properties = Vec::new();
    for (token, quote_start) in tokens {
        let property = token
            .find('=')
            .filter(|equals| quote_start.is_none_or(|quote| *equals < quote));
        match property {
            Some(equals) => {
                properties.push((token[..equals].to_owned(), token[equals + 1..].to_owned()))
            }
            None => args.push(token),
        }
    }
    (name, args, properties)
}

fn make_node(
    raw_header: &str,
    depth: usize,
    parent: Option<usize>,
    start_line: usize,
    end_line: usize,
    block: bool,
) -> Node {
    let raw_header = raw_header.trim().to_owned();
    let (name, args, properties) = parse_header(&raw_header);
    Node {
        name,
        args,
        properties,
        depth,
        parent,
        start_line,
        end_line,
        block,
        inline: block && start_line == end_line,
        closed: !block,
        raw_header,
    }
}

/// Parses all nodes (including inline blocks) in `text`.
pub fn nodes(text: &str) -> Vec<Node> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    let mut stack: Vec<Option<usize>> = Vec::new();
    let mut in_block_comment = false;

    for (line_index, line) in lines.iter().enumerate() {
        let (code, content, _) = blank_code(line, &mut in_block_comment);
        let mut segment = 0;
        let mut index = 0;
        while index < code.len() {
            let ch = code[index..].chars().next().unwrap();
            match ch {
                '{' => {
                    let (start, end) = trim_bounds(&content, segment, index);
                    if start < end {
                        let parent = stack.iter().rev().find_map(|slot| *slot);
                        let node = make_node(
                            &line[start..end],
                            stack.len(),
                            parent,
                            line_index,
                            usize::MAX,
                            true,
                        );
                        found.push(node);
                        stack.push(Some(found.len() - 1));
                    } else {
                        stack.push(None);
                    }
                    index += 1;
                    segment = index;
                }
                '}' => {
                    if let Some(Some(node)) = stack.pop() {
                        found[node].end_line = line_index;
                        found[node].closed = true;
                        found[node].inline = found[node].start_line == line_index;
                    }
                    index += 1;
                    segment = index;
                }
                ';' => {
                    let (start, end) = trim_bounds(&content, segment, index);
                    if start < end {
                        let parent = stack.iter().rev().find_map(|slot| *slot);
                        found.push(make_node(
                            &line[start..end],
                            stack.len(),
                            parent,
                            line_index,
                            line_index,
                            false,
                        ));
                    }
                    index += 1;
                    segment = index;
                }
                other => index += other.len_utf8(),
            }
        }
        let (start, end) = trim_bounds(&content, segment, code.len());
        if start < end {
            let parent = stack.iter().rev().find_map(|slot| *slot);
            found.push(make_node(
                &line[start..end],
                stack.len(),
                parent,
                line_index,
                line_index,
                false,
            ));
        }
    }

    let last_line = lines.len().saturating_sub(1);
    for node in stack.into_iter().flatten() {
        if found[node].end_line == usize::MAX {
            found[node].end_line = last_line;
        }
    }
    for node in &mut found {
        if node.end_line == usize::MAX {
            node.end_line = node.start_line;
        }
    }
    found
}

pub(crate) fn node_path(found: &[Node], mut index: usize) -> Vec<Segment> {
    let mut path = Vec::new();
    loop {
        let node = &found[index];
        path.push(Segment {
            name: node.name.clone(),
            args: node.args.clone(),
        });
        match node.parent {
            Some(parent) => index = parent,
            None => break,
        }
    }
    path.reverse();
    path
}

fn find_node(found: &[Node], path: &[Segment]) -> Option<usize> {
    found
        .iter()
        .enumerate()
        .position(|(index, _)| node_path(found, index) == path)
}

fn split_text(text: &str) -> (Vec<String>, bool) {
    (
        text.lines().map(str::to_owned).collect(),
        text.ends_with('\n'),
    )
}

fn replace_span(
    text: &str,
    start: usize,
    end: usize,
    replacement: &[String],
) -> Result<String, PatchError> {
    let (mut lines, trailing) = split_text(text);
    if start > end || end >= lines.len() {
        return Err(PatchError::Syntax(format!(
            "line span {start}..={end} is outside the file"
        )));
    }
    lines.splice(start..=end, replacement.iter().cloned());
    Ok(join_lines_with(lines, trailing, crate::line_ending(text)))
}

fn remove_span_with_blank(text: &str, start: usize, end: usize) -> Result<String, PatchError> {
    let (lines, _) = split_text(text);
    let start = if start > 0
        && lines
            .get(start - 1)
            .is_some_and(|line| line.trim().is_empty())
    {
        start - 1
    } else {
        start
    };
    replace_span(text, start, end, &[])
}

fn insert_lines(text: &str, at: usize, inserted: &[String]) -> String {
    let (mut lines, trailing) = split_text(text);
    let at = at.min(lines.len());
    for (offset, line) in inserted.iter().enumerate() {
        lines.insert(at + offset, line.clone());
    }
    join_lines_with(lines, trailing, crate::line_ending(text))
}

fn append_lines(text: &str, inserted: &[String]) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if !lines.is_empty() {
        lines.push(String::new());
    }
    lines.extend(inserted.iter().cloned());
    let trailing = text.is_empty() || text.ends_with('\n');
    join_lines_with(lines, trailing, crate::line_ending(text))
}

fn line_indent(line: &str) -> usize {
    indent_of(line)
}

pub(crate) fn quote_always(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // Other control characters are not allowed verbatim in a KDL
            // string; write them as a unicode escape.
            ch if ch.is_control() => out.push_str(&format!("\\u{{{:x}}}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn child_indent(text: &str, found: &[Node], index: usize, fallback: usize) -> usize {
    let lines: Vec<&str> = text.lines().collect();
    found
        .iter()
        .filter(|node| node.parent == Some(index))
        .map(|node| node.start_line)
        .min()
        .and_then(|line| lines.get(line))
        .map_or(fallback, |line| line_indent(line))
}

// ------------------------------------------------------------------- binds

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bind {
    pub key: String,
    pub actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_when_locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_inhibiting: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey_overlay_title: Option<String>,
}

impl Bind {
    pub fn new(key: impl Into<String>, actions: Vec<String>) -> Self {
        Self {
            key: key.into(),
            actions,
            repeat: None,
            cooldown_ms: None,
            allow_when_locked: None,
            allow_inhibiting: None,
            hotkey_overlay_title: None,
        }
    }

    fn header(&self) -> String {
        let mut header = self.key.clone();
        if let Some(repeat) = self.repeat {
            header.push_str(if repeat {
                " repeat=true"
            } else {
                " repeat=false"
            });
        }
        if let Some(cooldown) = self.cooldown_ms {
            header.push_str(&format!(" cooldown-ms={cooldown}"));
        }
        if let Some(allow) = self.allow_when_locked {
            header.push_str(if allow {
                " allow-when-locked=true"
            } else {
                " allow-when-locked=false"
            });
        }
        if let Some(allow) = self.allow_inhibiting {
            header.push_str(if allow {
                " allow-inhibiting=true"
            } else {
                " allow-inhibiting=false"
            });
        }
        if let Some(title) = &self.hotkey_overlay_title {
            header.push_str(&format!(" hotkey-overlay-title={}", quote_if_needed(title)));
        }
        header
    }

    fn lines(&self, indent: usize) -> Vec<String> {
        let pad = " ".repeat(indent);
        let header = self.header();
        let mut lines = Vec::new();
        if self.actions.len() == 1 {
            let action = self.actions[0].trim().trim_end_matches(';').trim();
            lines.push(format!("{pad}{header} {{ {action}; }}"));
        } else {
            lines.push(format!("{pad}{header} {{"));
            for action in &self.actions {
                lines.push(format!(
                    "{pad}    {};",
                    action.trim().trim_end_matches(';').trim()
                ));
            }
            lines.push(format!("{pad}}}"));
        }
        lines
    }

    /// One-line summary used by the GUI and `list`.
    pub fn summary(&self) -> String {
        format!("{} → {}", self.key, self.actions.join("; "))
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// Keeps the action's original spelling (quoting, numeric arguments, …).
fn serialize_node(node: &Node) -> String {
    node.raw_header.trim().to_owned()
}

/// All binds in file order.
pub fn binds(text: &str) -> Vec<Bind> {
    let found = nodes(text);
    let Some(binds_index) = found
        .iter()
        .position(|node| node.depth == 0 && node.name == "binds" && node.block && node.closed)
    else {
        return Vec::new();
    };

    found
        .iter()
        .enumerate()
        .filter(|(_, node)| node.parent == Some(binds_index) && node.block)
        .map(|(index, node)| {
            let actions = found
                .iter()
                .enumerate()
                .filter(|(_, child)| child.parent == Some(index))
                .map(|(_, child)| serialize_node(child))
                .collect();
            Bind {
                key: node.name.clone(),
                actions,
                repeat: node.property("repeat").and_then(parse_bool),
                cooldown_ms: node
                    .property("cooldown-ms")
                    .and_then(|value| value.parse().ok()),
                allow_when_locked: node.property("allow-when-locked").and_then(parse_bool),
                allow_inhibiting: node.property("allow-inhibiting").and_then(parse_bool),
                hotkey_overlay_title: node
                    .property("hotkey-overlay-title")
                    .filter(|value| *value != "null")
                    .map(str::to_owned),
            }
        })
        .collect()
}

fn validate_bind(bind: &Bind) -> Result<(), PatchError> {
    if bind.key.trim().is_empty() {
        return Err(PatchError::Syntax("bind needs a key".to_owned()));
    }
    if bind.actions.is_empty() {
        return Err(PatchError::Syntax(format!(
            "bind `{}` needs at least one action",
            bind.key
        )));
    }
    if bind.actions.iter().any(|action| action.trim().is_empty()) {
        return Err(PatchError::Syntax(format!(
            "bind `{}` has an empty action",
            bind.key
        )));
    }
    Ok(())
}

/// Adds or replaces a bind, preserving everything outside its span.
pub fn set_bind(text: &str, bind: &Bind) -> Result<String, PatchError> {
    validate_bind(bind)?;
    let found = nodes(text);
    if let Some(binds_index) = found
        .iter()
        .position(|node| node.depth == 0 && node.name == "binds" && node.block && node.closed)
    {
        if let Some((_, node)) = found
            .iter()
            .enumerate()
            .find(|(_, node)| node.parent == Some(binds_index) && node.name == bind.key)
        {
            let indent = text
                .lines()
                .nth(node.start_line)
                .map_or(node.depth * 4, line_indent);
            return replace_span(text, node.start_line, node.end_line, &bind.lines(indent));
        }
        let close = found[binds_index].end_line;
        let indent = child_indent(text, &found, binds_index, 4);
        return Ok(insert_lines(text, close, &bind.lines(indent)));
    }

    // No binds block: create one at the end of the file.
    let mut inserted = vec!["binds {".to_owned()];
    inserted.extend(bind.lines(4));
    inserted.push("}".to_owned());
    Ok(append_lines(text, &inserted))
}

/// Removes a bind by key. Missing keys are a no-op.
pub fn remove_bind(text: &str, key: &str) -> Result<String, PatchError> {
    let found = nodes(text);
    let Some(binds_index) = found
        .iter()
        .position(|node| node.depth == 0 && node.name == "binds" && node.block && node.closed)
    else {
        return Ok(text.to_owned());
    };
    let Some(node) = found
        .iter()
        .find(|node| node.parent == Some(binds_index) && node.name == key)
    else {
        return Ok(text.to_owned());
    };
    replace_span(text, node.start_line, node.end_line, &[])
}

// ------------------------------------------------------------------- rules

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RuleKind {
    #[default]
    Window,
    Layer,
}

impl RuleKind {
    pub fn node_name(self) -> &'static str {
        match self {
            Self::Window => "window-rule",
            Self::Layer => "layer-rule",
        }
    }
}

/// A rule's body, as dedented raw KDL lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSpec {
    #[serde(skip)]
    pub kind: RuleKind,
    #[serde(default)]
    pub lines: Vec<String>,
}

impl RuleSpec {
    pub fn window(matches: Vec<String>, properties: Vec<String>) -> Self {
        let mut lines = matches
            .into_iter()
            .map(|line| normalize_match_line(&line))
            .collect::<Vec<_>>();
        lines.extend(properties);
        Self {
            kind: RuleKind::Window,
            lines,
        }
    }

    pub fn layer(matches: Vec<String>, properties: Vec<String>) -> Self {
        let mut lines = matches
            .into_iter()
            .map(|line| normalize_match_line(&line))
            .collect::<Vec<_>>();
        lines.extend(properties);
        Self {
            kind: RuleKind::Layer,
            lines,
        }
    }

    pub fn matches(&self) -> impl Iterator<Item = &str> {
        self.lines
            .iter()
            .map(String::as_str)
            .filter(|line| line.starts_with("match ") || line.starts_with("exclude "))
    }

    pub fn summary(&self) -> String {
        if self.lines.is_empty() {
            return "(empty rule)".to_owned();
        }
        self.lines.join("; ")
    }
}

fn normalize_match_line(line: &str) -> String {
    let line = line.trim();
    if line.starts_with("match ") || line.starts_with("exclude ") {
        line.to_owned()
    } else {
        format!("match {line}")
    }
}

/// All rules of `kind`, in file order.
pub fn rules(text: &str, kind: RuleKind) -> Vec<RuleSpec> {
    let found = nodes(text);
    let all_lines: Vec<&str> = text.lines().collect();
    found
        .iter()
        .enumerate()
        .filter(|(_, node)| node.depth == 0 && node.name == kind.node_name() && node.block)
        .map(|(index, node)| {
            let mut body: Vec<String> = if node.start_line == node.end_line {
                // Inline rule: reconstruct its direct children.
                found
                    .iter()
                    .filter(|child| child.parent == Some(index))
                    .map(|child| child.raw_header.trim().to_owned())
                    .collect()
            } else {
                all_lines
                    .iter()
                    .take(node.end_line)
                    .skip(node.start_line + 1)
                    .map(|line| line.to_string())
                    .collect()
            };
            let indent = body
                .iter()
                .filter(|line| !line.trim().is_empty())
                .map(|line| line_indent(line))
                .min()
                .unwrap_or(0);
            for line in &mut body {
                if line.len() >= indent {
                    line.drain(..indent);
                }
                while line.ends_with(' ') {
                    line.pop();
                }
            }
            while body.last().is_some_and(|line| line.is_empty()) {
                body.pop();
            }
            RuleSpec { kind, lines: body }
        })
        .collect()
}

/// Appends a rule at the end of the file (later rules win in niri).
pub fn add_rule(text: &str, rule: &RuleSpec) -> Result<String, PatchError> {
    let name = rule.kind.node_name();
    let mut inserted = vec![format!("{name} {{")];
    for line in &rule.lines {
        if line.is_empty() {
            inserted.push(String::new());
        } else {
            inserted.push(format!("    {line}"));
        }
    }
    inserted.push("}".to_owned());
    Ok(append_lines(text, &inserted))
}

/// Removes the `index`-th rule of `kind` (zero based).
pub fn remove_rule(text: &str, kind: RuleKind, index: usize) -> Result<String, PatchError> {
    let found = nodes(text);
    let Some(node) = found
        .iter()
        .filter(|node| node.depth == 0 && node.name == kind.node_name() && node.block)
        .nth(index)
    else {
        return Err(PatchError::Syntax(format!(
            "no {} at index {index}",
            kind.node_name()
        )));
    };
    remove_span_with_blank(text, node.start_line, node.end_line)
}

// ------------------------------------------------------- sticky strip order

/// Which overview's sticky strip a `custom-order` entry belongs to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StickyStripKind {
    #[default]
    Overview,
    GridOverview,
}

impl StickyStripKind {
    pub fn node_name(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::GridOverview => "grid-overview",
        }
    }

    fn path(self) -> String {
        format!("{}.sticky-strip.custom-order.match", self.node_name())
    }
}

/// One `match` entry of a sticky strip's `custom-order`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickyOrderEntry {
    /// One app id or a comma-separated list, as the KDL property carries it.
    pub app_id: String,
    pub title: Option<String>,
    pub exclude_title: Option<String>,
    pub floating: Option<bool>,
    pub output: Option<String>,
}

impl StickyOrderEntry {
    /// The node header properties (`app-id="zen" title="…"`), without `match`.
    pub fn properties(&self) -> String {
        let mut out = Vec::new();
        if !self.app_id.trim().is_empty() {
            out.push(format!("app-id={}", quote_always(self.app_id.trim())));
        }
        if let Some(title) = &self.title {
            out.push(format!("title={}", quote_always(title)));
        }
        if let Some(title) = &self.exclude_title {
            out.push(format!("exclude-title={}", quote_always(title)));
        }
        if let Some(floating) = self.floating {
            out.push(format!("floating={floating}"));
        }
        if let Some(output) = &self.output {
            out.push(format!("output={}", quote_always(output)));
        }
        out.join(" ")
    }

    pub fn summary(&self) -> String {
        let properties = self.properties();
        if properties.is_empty() {
            "match".to_owned()
        } else {
            format!("match {properties}")
        }
    }
}

fn entry_from_node(node: &Node) -> StickyOrderEntry {
    let mut entry = StickyOrderEntry::default();
    for (key, value) in &node.properties {
        match key.as_str() {
            "app-id" => {
                if !entry.app_id.is_empty() {
                    entry.app_id.push(',');
                }
                entry.app_id.push_str(value);
            }
            "title" => entry.title = Some(value.clone()),
            "exclude-title" => entry.exclude_title = Some(value.clone()),
            "floating" => entry.floating = value.parse().ok(),
            "output" => entry.output = Some(value.clone()),
            _ => {}
        }
    }
    entry
}

/// True when `node` is a `match` directly under the kind's custom-order block.
fn is_sticky_match(found: &[Node], node: &Node, kind: StickyStripKind) -> bool {
    if node.name != "match" || node.block {
        return false;
    }
    let mut names = Vec::new();
    let mut parent = node.parent;
    while let Some(index) = parent {
        names.push(found[index].name.as_str());
        parent = found[index].parent;
    }
    names == ["custom-order", "sticky-strip", kind.node_name()]
}

fn sticky_matches(found: &[Node], kind: StickyStripKind) -> Vec<&Node> {
    found
        .iter()
        .filter(|node| is_sticky_match(found, node, kind))
        .collect()
}

/// Rejects edits to entries whose `custom-order` block is written on one line:
/// rewriting that line would also rewrite its siblings.
fn check_multiline(found: &[Node], node: &Node, kind: StickyStripKind) -> Result<(), PatchError> {
    let inline = node.parent.is_some_and(|parent| found[parent].inline);
    if inline {
        return Err(PatchError::Syntax(format!(
            "the {}.sticky-strip.custom-order block is written on one line; expand it to edit entries",
            kind.node_name()
        )));
    }
    Ok(())
}

/// The `custom-order` match entries of `kind`'s sticky strip, in file order.
pub fn sticky_order_entries(text: &str, kind: StickyStripKind) -> Vec<StickyOrderEntry> {
    let found = nodes(text);
    sticky_matches(&found, kind)
        .into_iter()
        .map(entry_from_node)
        .collect()
}

/// Appends a `match` entry to `kind`'s custom-order block, creating the block
/// (and its parents) when they do not exist yet.
pub fn add_sticky_order_entry(
    text: &str,
    kind: StickyStripKind,
    entry: &StickyOrderEntry,
) -> Result<String, PatchError> {
    let properties = entry.properties();
    if properties.is_empty() {
        return Err(PatchError::Syntax(
            "a custom-order match needs at least one of app-id, title, exclude-title, floating or output"
                .to_owned(),
        ));
    }
    let path = crate::parse_path(&kind.path())?;
    crate::validate_header(&path, &properties)?;
    let found = nodes(text);
    let Some(last) = sticky_matches(&found, kind).into_iter().last() else {
        return patch(text, &Edit::raw(kind.path(), properties));
    };
    check_multiline(&found, last, kind)?;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let indent = lines
        .get(last.start_line)
        .map(|line| line.len() - line.trim_start().len())
        .unwrap_or(4);
    lines.insert(
        last.end_line + 1,
        format!("{}match {properties}", " ".repeat(indent)),
    );
    Ok(join_lines_with(
        lines,
        text.ends_with('\n'),
        crate::line_ending(text),
    ))
}

/// Removes the `index`-th `custom-order` match entry of `kind` (zero based).
pub fn remove_sticky_order_entry(
    text: &str,
    kind: StickyStripKind,
    index: usize,
) -> Result<String, PatchError> {
    let found = nodes(text);
    let matches = sticky_matches(&found, kind);
    let Some(node) = matches.get(index) else {
        return Err(PatchError::Syntax(format!(
            "no {} custom-order match at index {index}",
            kind.node_name()
        )));
    };
    check_multiline(&found, node, kind)?;
    remove_span_with_blank(text, node.start_line, node.end_line)
}

/// Moves the `from`-th `custom-order` match entry of `kind` to `to`.
pub fn move_sticky_order_entry(
    text: &str,
    kind: StickyStripKind,
    from: usize,
    to: usize,
) -> Result<String, PatchError> {
    let found = nodes(text);
    let matches = sticky_matches(&found, kind);
    let len = matches.len();
    if from >= len || to >= len {
        return Err(PatchError::Syntax(format!(
            "cannot move {} custom-order match {from} to {to}: {len} entries",
            kind.node_name()
        )));
    }
    check_multiline(&found, matches[from], kind)?;
    check_multiline(&found, matches[to], kind)?;
    if from == to {
        return Ok(text.to_owned());
    }
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let from_line = matches[from].start_line;
    let to_line = matches[to].start_line;
    let from_indent = indent_of(&lines[from_line]);
    let to_indent = indent_of(&lines[to_line]);
    let body = lines[from_line][from_indent..].to_owned();
    lines.remove(from_line);
    lines.insert(to_line, format!("{}{body}", " ".repeat(to_indent)));
    Ok(join_lines_with(
        lines,
        text.ends_with('\n'),
        crate::line_ending(text),
    ))
}

// --------------------------------------------------------------- startup

/// `spawn-at-startup` commands in file order, one vector per node.
pub fn spawn_at_startup(text: &str) -> Vec<Vec<String>> {
    nodes(text)
        .into_iter()
        .filter(|node| node.depth == 0 && node.name == "spawn-at-startup" && !node.block)
        .map(|node| node.args)
        .collect()
}

/// Appends a `spawn-at-startup` line.
pub fn add_startup(text: &str, command: &[String]) -> Result<String, PatchError> {
    if command.is_empty() {
        return Err(PatchError::Syntax(
            "spawn-at-startup needs a command".to_owned(),
        ));
    }
    let mut line = "spawn-at-startup".to_owned();
    for arg in command {
        line.push(' ');
        line.push_str(&quote_always(arg));
    }
    Ok(append_lines(text, &[line]))
}

/// Removes the `index`-th `spawn-at-startup` node.
pub fn remove_startup(text: &str, index: usize) -> Result<String, PatchError> {
    let found = nodes(text);
    let Some(node) = found
        .iter()
        .filter(|node| node.depth == 0 && node.name == "spawn-at-startup" && !node.block)
        .nth(index)
    else {
        return Err(PatchError::Syntax(format!(
            "no spawn-at-startup at index {index}"
        )));
    };
    remove_span_with_blank(text, node.start_line, node.end_line)
}

// ------------------------------------------------------------- environment

/// Environment variables set by the `environment` block.
pub fn environment(text: &str) -> BTreeMap<String, Option<String>> {
    let mut out = BTreeMap::new();
    let Ok(scan) = scan(text) else {
        return out;
    };
    for key in &scan.keys {
        if key.path.len() == 2 && key.path[0].name == "environment" && key.path[1].args.is_empty() {
            let value = (key.value != "null").then(|| key.value.clone());
            out.insert(key.path[1].name.clone(), value);
        }
    }
    out
}

// ------------------------------------------------------------ named blocks

/// Expands a top-level `workspace "<name>"` written as a childless node or an
/// inline block into a multi-line block, so a child key can be patched into it
/// instead of appending a duplicate workspace stanza. Returns `None` when the
/// workspace is missing or already a multi-line block.
pub(crate) fn expand_workspace_block(
    text: &str,
    workspace: &Segment,
) -> Result<Option<String>, PatchError> {
    let found = nodes(text);
    let Some(node) = found
        .iter()
        .find(|node| node.depth == 0 && node.name == "workspace" && node.args == workspace.args)
    else {
        return Ok(None);
    };
    if node.block && !node.inline {
        return expand_header_children(text, node);
    }
    let lines: Vec<&str> = text.lines().collect();
    let line = lines.get(node.start_line).copied().unwrap_or("");
    let pad = " ".repeat(line_indent(line));

    let replacement = if node.block {
        // Inline block: move the braces apart, keeping their contents verbatim.
        let mut in_block_comment = false;
        let (code, _, _) = blank_code(line, &mut in_block_comment);
        let open = code
            .find('{')
            .ok_or_else(|| PatchError::Syntax(format!("`{workspace}` has no opening brace")))?;
        let mut depth = 0usize;
        let mut close = None;
        for (offset, ch) in code.char_indices().skip(open) {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(offset);
                        break;
                    }
                }
                _ => {}
            }
        }
        let close = close.ok_or_else(|| PatchError::MissingClosingBrace(workspace.to_string()))?;
        let inner = line[open + 1..close].trim();
        let mut replacement = vec![line[..=open].to_owned()];
        if !inner.is_empty() {
            replacement.push(format!("{pad}    {inner}"));
        }
        replacement.push(format!("{pad}{}", &line[close..]));
        replacement
    } else {
        // Childless node: keep the header and any trailing comment.
        let header = node.raw_header.trim();
        let Some(rest) = line.trim_start().strip_prefix(header) else {
            // The node shares its line with something before it; replacing
            // the whole line would delete that text.
            return Err(PatchError::Syntax(format!(
                "cannot expand `{workspace}`: it shares a line with other content"
            )));
        };
        let rest = rest.trim();
        let rest = rest.strip_prefix(';').unwrap_or(rest).trim();
        let (comment, following) = if rest.starts_with("//") || rest.starts_with("/*") {
            (rest, "")
        } else {
            ("", rest)
        };
        let mut opening = format!("{pad}{header} {{");
        if !comment.is_empty() {
            opening.push(' ');
            opening.push_str(comment);
        }
        let mut replacement = vec![opening, format!("{pad}}}")];
        if !following.is_empty() {
            replacement.push(format!("{pad}{following}"));
        }
        replacement
    };

    replace_span(text, node.start_line, node.end_line, &replacement).map(Some)
}

/// Splits children that share a block's header line (`workspace "chat" {
/// hidden true`) onto their own lines, so `patch` edits the child instead of
/// inserting a duplicate key. The header and any trailing comment stay put;
/// a header with nested blocks is left alone.
fn expand_header_children(text: &str, node: &Node) -> Result<Option<String>, PatchError> {
    let lines: Vec<&str> = text.lines().collect();
    let line = lines.get(node.start_line).copied().unwrap_or("");
    let mut in_block_comment = false;
    let (code, _, _) = blank_code(line, &mut in_block_comment);
    let Some(open) = code.find('{') else {
        return Ok(None);
    };
    let rest_code = &code[open + 1..];
    let content_end = open + 1 + rest_code.trim_end().len();
    if content_end <= open + 1 || rest_code.contains('{') {
        return Ok(None);
    }
    let children = line[open + 1..content_end].trim();
    let comment = line[content_end..].trim();
    let pad = " ".repeat(line_indent(line));
    let mut replacement = vec![line[..=open].trim_end().to_owned()];
    if !comment.is_empty() {
        replacement[0].push(' ');
        replacement[0].push_str(comment);
    }
    for child in children.split(';') {
        let child = child.trim();
        if !child.is_empty() {
            replacement.push(format!("{pad}    {child}"));
        }
    }
    replace_span(text, node.start_line, node.start_line, &replacement).map(Some)
}

fn workspace_index(found: &[Node], name: &str) -> Option<usize> {
    found.iter().position(|node| {
        node.depth == 0 && node.name == "workspace" && node.args.len() == 1 && node.args[0] == name
    })
}

/// Appends an empty `workspace "<name>" { }`, unless the workspace exists.
pub fn add_workspace(text: &str, name: &str) -> Result<String, PatchError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(PatchError::Syntax("workspace needs a name".to_owned()));
    }
    if workspace_index(&nodes(text), name).is_some() {
        return Ok(text.to_owned());
    }
    // niri only accepts workspace names as strings, so always quote.
    let inserted = vec![
        format!("workspace {} {{", quote_always(name)),
        "}".to_owned(),
    ];
    Ok(append_lines(text, &inserted))
}

/// Removes the top-level workspace named `name`. A missing name is a no-op.
pub fn remove_workspace(text: &str, name: &str) -> Result<String, PatchError> {
    let found = nodes(text);
    let Some(index) = workspace_index(&found, name.trim()) else {
        return Ok(text.to_owned());
    };
    let node = &found[index];
    remove_span_with_blank(text, node.start_line, node.end_line)
}

fn preset_index(found: &[Node], parent: &[Segment], name: &str) -> Option<usize> {
    found.iter().enumerate().position(|(index, _)| {
        let path = node_path(found, index);
        path.len() == parent.len() + 1
            && path[..parent.len()] == parent[..]
            && path[parent.len()].name == "preset"
            && path[parent.len()].args.len() == 1
            && path[parent.len()].args[0] == name
    })
}

/// True when deleting `index` by lines would also delete an ancestor's header
/// or closing brace, as with `parent { preset "x" { } }` written inline.
fn shares_a_line_with_an_ancestor(found: &[Node], index: usize) -> bool {
    let node = &found[index];
    let mut parent = node.parent;
    while let Some(ancestor) = parent {
        let ancestor = &found[ancestor];
        if ancestor.start_line == node.start_line || ancestor.end_line == node.end_line {
            return true;
        }
        parent = ancestor.parent;
    }
    false
}

/// Adds an empty `preset "<name>" { }` under `parent`, creating the parent
/// block when it is missing. An existing preset is left alone.
pub fn add_shader_preset(text: &str, parent: &str, name: &str) -> Result<String, PatchError> {
    if !crate::catalog::PRESET_TEMPLATES
        .iter()
        .any(|(candidate, _)| *candidate == parent)
    {
        return Err(PatchError::Syntax(format!(
            "`{parent}` is not a shader preset parent"
        )));
    }
    let name = name.trim();
    if name.is_empty() {
        return Err(PatchError::Syntax("shader preset needs a name".to_owned()));
    }
    let mut path = crate::parse_path(parent)?;
    if preset_index(&nodes(text), &path, name).is_some() {
        return Ok(text.to_owned());
    }
    // Write a placeholder through the patcher so the parent and preset blocks
    // are created with the file's own indentation, then drop the placeholder.
    path.push(Segment::with_arg("preset", name));
    path.push(Segment::new("__loom_settings_preset__"));
    let path_text = path
        .iter()
        .map(Segment::to_string)
        .collect::<Vec<_>>()
        .join(".");
    let expanded = patch(text, &Edit::new(path_text.clone(), "1"))?;
    crate::remove_key(&expanded, &path_text)
}

/// Removes `preset "<name>"` from under `parent`. Missing is a no-op.
pub fn remove_shader_preset(text: &str, parent: &str, name: &str) -> Result<String, PatchError> {
    let parent = crate::parse_path(parent)?;
    let found = nodes(text);
    let Some(index) = preset_index(&found, &parent, name.trim()) else {
        return Ok(text.to_owned());
    };
    if shares_a_line_with_an_ancestor(&found, index) {
        return Err(PatchError::Syntax(format!(
            "cannot remove preset `{name}`: it shares a line with its parent block"
        )));
    }
    let node = &found[index];
    remove_span_with_blank(text, node.start_line, node.end_line)
}

/// Copies a built-in colour-filter preset into a new editable preset block.
///
/// `parent` is one of the preset parents, `window-shaders` or
/// `output-shaders`. An output preset gets a `preset "<name>"` reference that
/// niri resolves against the built-ins; a window preset gets the generated
/// GLSL as its `source`, because window presets cannot reference a preset by
/// name. The new block is named `<name>-copy`, and copying the same preset
/// twice is an error rather than an overwrite.
pub fn copy_builtin_preset(text: &str, parent: &str, name: &str) -> Result<String, PatchError> {
    if !matches!(parent, "window-shaders" | "output-shaders") {
        return Err(PatchError::Syntax(format!(
            "`{parent}` is not a shader preset parent"
        )));
    }
    let name = name.trim();
    let reference = niri_config::shader_presets::ShaderPresetRefPart {
        name: name.to_owned(),
        ..Default::default()
    };
    let source = niri_config::shader_presets::builtin_preset_source(&reference)
        .ok_or_else(|| PatchError::Syntax(format!("unknown built-in shader preset `{name}`")))?;
    let copy_name = format!("{name}-copy");
    if crate::catalog::preset_names(text, parent)?.contains(&copy_name) {
        return Err(PatchError::Syntax(format!(
            "preset \"{copy_name}\" already exists under `{parent}`"
        )));
    }
    let text = add_shader_preset(text, parent, &copy_name)?;
    match parent {
        "output-shaders" => patch(
            &text,
            &Edit::raw(
                format!("{parent}.preset \"{copy_name}\".preset"),
                format!("\"{name}\""),
            ),
        ),
        _ => patch(
            &text,
            &Edit::string(format!("{parent}.preset \"{copy_name}\".source"), source),
        ),
    }
}

// ------------------------------------------- block-valued layout settings

fn layout_node(found: &[Node], parent: &[Segment]) -> Option<usize> {
    find_node(found, parent)
}

fn ensure_parent(text: &str, parent: &[Segment]) -> Result<String, PatchError> {
    let found = nodes(text);
    if layout_node(&found, parent).is_some() {
        return Ok(text.to_owned());
    }
    let placeholder = "__loom_settings_placeholder__";
    let mut path = parent.to_vec();
    path.push(Segment::new(placeholder));
    let path_text = path
        .iter()
        .map(Segment::to_string)
        .collect::<Vec<_>>()
        .join(".");
    let expanded = patch(text, &Edit::new(path_text.clone(), "1"))?;
    crate::remove_key(&expanded, &path_text)
}

fn set_block(
    text: &str,
    parent: &[Segment],
    name: &str,
    sizes: &[String],
    remove_when_empty: bool,
) -> Result<String, PatchError> {
    let text = ensure_parent(text, parent)?;
    let found = nodes(&text);
    let Some(parent_index) = layout_node(&found, parent) else {
        return Err(PatchError::Syntax(format!(
            "cannot create `{}`",
            parent
                .iter()
                .map(Segment::to_string)
                .collect::<Vec<_>>()
                .join(".")
        )));
    };
    let target = found
        .iter()
        .enumerate()
        .find(|(_, node)| node.parent == Some(parent_index) && node.name == name)
        .map(|(index, _)| index);

    if sizes.is_empty() && remove_when_empty {
        if let Some(index) = target {
            let node = &found[index];
            return remove_span_with_blank(&text, node.start_line, node.end_line);
        }
        return Ok(text);
    }

    if let Some(index) = target {
        let existing: Vec<String> = found
            .iter()
            .filter(|node| node.parent == Some(index))
            .filter_map(|node| {
                let amount = node.args.first()?;
                matches!(node.name.as_str(), "proportion" | "fixed")
                    .then(|| format!("{} {amount}", node.name))
            })
            .collect();
        if existing == sizes {
            return Ok(text);
        }
    }

    let lines: Vec<&str> = text.lines().collect();
    let indent = target
        .and_then(|index| lines.get(found[index].start_line))
        .map_or_else(
            || child_indent(&text, &found, parent_index, 4),
            |line| line_indent(line),
        );
    let block = if sizes.is_empty() {
        // `default-column-width {}` is meaningful: windows choose their size.
        vec![format!("{}{name} {{}}", " ".repeat(indent))]
    } else {
        let mut block = vec![format!("{}{name} {{", " ".repeat(indent))];
        for size in sizes {
            block.push(format!("{}{size}", " ".repeat(indent + 4)));
        }
        block.push(format!("{}}}", " ".repeat(indent)));
        block
    };

    match target {
        Some(index) => {
            let node = &found[index];
            replace_span(&text, node.start_line, node.end_line, &block)
        }
        None => {
            let close = found[parent_index].end_line;
            if !found[parent_index].closed {
                return Err(PatchError::MissingClosingBrace(
                    parent
                        .iter()
                        .map(Segment::to_string)
                        .collect::<Vec<_>>()
                        .join("."),
                ));
            }
            Ok(insert_lines(&text, close, &block))
        }
    }
}

/// The global `layout.default-column-width` value (`proportion 0.5`, `fixed 640`, empty).
pub fn default_column_width(text: &str) -> Option<String> {
    default_column_width_at(text, &[Segment::new("layout")]).unwrap_or(None)
}

pub(crate) fn default_column_width_at(
    text: &str,
    parent: &[Segment],
) -> Result<Option<String>, PatchError> {
    let found = nodes(text);
    let Some(parent_index) = layout_node(&found, parent) else {
        return Ok(None);
    };
    let Some(index) = found.iter().enumerate().position(|(_, node)| {
        node.parent == Some(parent_index) && node.name == "default-column-width"
    }) else {
        return Ok(None);
    };
    if !found[index].block {
        return Ok(None);
    }
    let sizes = found
        .iter()
        .enumerate()
        .filter(|(_, node)| node.parent == Some(index))
        .filter_map(|(_, node)| {
            let amount = node.args.first()?;
            matches!(node.name.as_str(), "proportion" | "fixed")
                .then(|| format!("{} {amount}", node.name))
        })
        .collect::<Vec<_>>();
    Ok(Some(sizes.first().cloned().unwrap_or_default()))
}

/// Sets (or clears) the global `layout.default-column-width` block.
pub fn set_default_column_width(text: &str, value: &str) -> Result<String, PatchError> {
    set_default_column_width_at(text, &[Segment::new("layout")], value)
}

pub(crate) fn set_default_column_width_at(
    text: &str,
    parent: &[Segment],
    value: &str,
) -> Result<String, PatchError> {
    let value = value.trim();
    let sizes = if value.is_empty() {
        Vec::new()
    } else {
        crate::split_size_list(value)?
    };
    set_block(text, parent, "default-column-width", &sizes, false)
}

/// Removes a block-valued setting from `parent`.
pub(crate) fn remove_block_at(
    text: &str,
    parent: &[Segment],
    name: &str,
) -> Result<String, PatchError> {
    let found = nodes(text);
    let Some(parent_index) = layout_node(&found, parent) else {
        return Ok(text.to_owned());
    };
    let Some(node) = found
        .iter()
        .find(|node| node.parent == Some(parent_index) && node.name == name)
    else {
        return Ok(text.to_owned());
    };
    remove_span_with_blank(text, node.start_line, node.end_line)
}

/// The global `layout.preset-column-widths` list.
pub fn preset_column_widths(text: &str) -> Vec<String> {
    preset_column_widths_at(text, &[Segment::new("layout")]).unwrap_or_default()
}

pub(crate) fn preset_column_widths_at(
    text: &str,
    parent: &[Segment],
) -> Result<Vec<String>, PatchError> {
    preset_sizes_at(text, parent, "preset-column-widths")
}

/// The global `layout.preset-window-heights` list.
pub fn preset_window_heights(text: &str) -> Vec<String> {
    preset_window_heights_at(text, &[Segment::new("layout")]).unwrap_or_default()
}

pub(crate) fn preset_window_heights_at(
    text: &str,
    parent: &[Segment],
) -> Result<Vec<String>, PatchError> {
    preset_sizes_at(text, parent, "preset-window-heights")
}

/// Reads one `preset-*` size block under `parent` as `"kind amount"` strings.
fn preset_sizes_at(text: &str, parent: &[Segment], name: &str) -> Result<Vec<String>, PatchError> {
    let found = nodes(text);
    let Some(parent_index) = layout_node(&found, parent) else {
        return Ok(Vec::new());
    };
    let Some(index) = found
        .iter()
        .enumerate()
        .position(|(_, node)| node.parent == Some(parent_index) && node.name == name)
    else {
        return Ok(Vec::new());
    };
    Ok(found
        .iter()
        .filter(|node| node.parent == Some(index))
        .filter_map(|node| {
            let amount = node.args.first()?;
            matches!(node.name.as_str(), "proportion" | "fixed")
                .then(|| format!("{} {amount}", node.name))
        })
        .collect())
}

/// Adds one preset column width to the global layout.
pub fn add_preset_column_width(text: &str, value: &str) -> Result<String, PatchError> {
    let mut sizes = preset_column_widths(text);
    let normalized = crate::split_size_list(value)?;
    if normalized.is_empty() {
        return Err(PatchError::Syntax("empty preset size".to_owned()));
    }
    sizes.extend(normalized);
    set_preset_column_widths_at(text, &[Segment::new("layout")], &sizes)
}

/// Removes the `index`-th preset column width from the global layout.
pub fn remove_preset_column_width(text: &str, index: usize) -> Result<String, PatchError> {
    let mut sizes = preset_column_widths(text);
    if index >= sizes.len() {
        return Err(PatchError::Syntax(format!(
            "no preset column width at index {index}"
        )));
    }
    sizes.remove(index);
    set_preset_column_widths_at(text, &[Segment::new("layout")], &sizes)
}

/// Replaces the global `layout.preset-column-widths` block.
pub fn set_preset_column_widths(text: &str, sizes: &[String]) -> Result<String, PatchError> {
    set_preset_column_widths_at(text, &[Segment::new("layout")], sizes)
}

pub(crate) fn set_preset_column_widths_at(
    text: &str,
    parent: &[Segment],
    sizes: &[String],
) -> Result<String, PatchError> {
    set_block(text, parent, "preset-column-widths", sizes, true)
}

/// Adds one preset window height to the global layout.
pub fn add_preset_window_height(text: &str, value: &str) -> Result<String, PatchError> {
    let mut sizes = preset_window_heights(text);
    let normalized = crate::split_size_list(value)?;
    if normalized.is_empty() {
        return Err(PatchError::Syntax("empty preset size".to_owned()));
    }
    sizes.extend(normalized);
    set_preset_window_heights_at(text, &[Segment::new("layout")], &sizes)
}

/// Removes the `index`-th preset window height from the global layout.
pub fn remove_preset_window_height(text: &str, index: usize) -> Result<String, PatchError> {
    let mut sizes = preset_window_heights(text);
    if index >= sizes.len() {
        return Err(PatchError::Syntax(format!(
            "no preset window height at index {index}"
        )));
    }
    sizes.remove(index);
    set_preset_window_heights_at(text, &[Segment::new("layout")], &sizes)
}

/// Replaces the global `layout.preset-window-heights` block.
pub fn set_preset_window_heights(text: &str, sizes: &[String]) -> Result<String, PatchError> {
    set_preset_window_heights_at(text, &[Segment::new("layout")], sizes)
}

pub(crate) fn set_preset_window_heights_at(
    text: &str,
    parent: &[Segment],
    sizes: &[String],
) -> Result<String, PatchError> {
    set_block(text, parent, "preset-window-heights", sizes, true)
}

// ------------------------------------------------------------ repeated keys

/// The key lines of `path` in file order.
///
/// Matching is argument-tolerant like every other lookup, so
/// `workspace "chat".open-on-output` finds the lines of that workspace only
/// while a bare `workspace.open-on-output` would find every workspace's.
fn repeated_key_lines(text: &str, path: &[Segment]) -> Result<Vec<crate::KeyLine>, PatchError> {
    let scan = scan(text)?;
    Ok(scan
        .keys
        .into_iter()
        .filter(|key| crate::path_matches(path, &key.path))
        .collect())
}

fn repeated_index_error(path: &[Segment], index: usize) -> PatchError {
    PatchError::Syntax(format!(
        "`{}` has no entry {index}",
        path.iter()
            .map(Segment::to_string)
            .collect::<Vec<_>>()
            .join(".")
    ))
}

/// The values of a repeated key, in file order.
pub fn repeated_values(text: &str, path: &str) -> Result<Vec<String>, PatchError> {
    let path = crate::parse_path(path)?;
    Ok(repeated_key_lines(text, &path)?
        .into_iter()
        .map(|key| key.value)
        .collect())
}

/// Replaces the value of the `index`-th occurrence, keeping its indentation,
/// trailing comment and every other line byte for byte.
pub fn set_repeated_value(
    text: &str,
    path: &str,
    index: usize,
    value: &str,
) -> Result<String, PatchError> {
    let path = crate::parse_path(path)?;
    let keys = repeated_key_lines(text, &path)?;
    let key = keys
        .get(index)
        .ok_or_else(|| repeated_index_error(&path, index))?;
    if key.value == value {
        return Ok(text.to_owned());
    }
    let name = &key.path.last().expect("a key path has a name").name;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines[key.line] = format!(
        "{}{} {}{}",
        " ".repeat(key.indent),
        name,
        quote_always(value),
        key.tail
    );
    Ok(join_lines_with(
        lines,
        text.ends_with('\n'),
        crate::line_ending(text),
    ))
}

/// Appends one occurrence after the last one, creating the enclosing block
/// (and the key) when the config does not have it yet.
pub fn add_repeated_value(text: &str, path: &str, value: &str) -> Result<String, PatchError> {
    let parsed = crate::parse_path(path)?;
    let keys = repeated_key_lines(text, &parsed)?;
    let Some(last) = keys.last() else {
        // No occurrence yet: the normal creator builds the blocks in order.
        return crate::patch_plain(text, &Edit::string(path.to_owned(), value));
    };
    let name = &last.path.last().expect("a key path has a name").name;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines.insert(
        last.line + 1,
        format!(
            "{}{} {}",
            " ".repeat(last.indent),
            name,
            quote_always(value)
        ),
    );
    Ok(join_lines_with(
        lines,
        text.ends_with('\n'),
        crate::line_ending(text),
    ))
}

/// Removes the `index`-th occurrence and nothing else.
pub fn remove_repeated_value(text: &str, path: &str, index: usize) -> Result<String, PatchError> {
    let path = crate::parse_path(path)?;
    let keys = repeated_key_lines(text, &path)?;
    let key = keys
        .get(index)
        .ok_or_else(|| repeated_index_error(&path, index))?;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines.remove(key.line);
    Ok(join_lines_with(
        lines,
        text.ends_with('\n'),
        crate::line_ending(text),
    ))
}

/// Moves the `from`-th occurrence to position `to`, keeping every line's own
/// text (indentation, quoting and trailing comments travel with the entry).
pub fn move_repeated_value(
    text: &str,
    path: &str,
    from: usize,
    to: usize,
) -> Result<String, PatchError> {
    let path = crate::parse_path(path)?;
    let keys = repeated_key_lines(text, &path)?;
    if from >= keys.len() {
        return Err(repeated_index_error(&path, from));
    }
    if to >= keys.len() {
        return Err(repeated_index_error(&path, to));
    }
    if from == to {
        return Ok(text.to_owned());
    }
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let moved = lines.remove(keys[from].line);
    // Inserting at the target's original line index puts the moved entry at
    // position `to`: above the target when moving up, below it when moving
    // down (removal shifted the target up by one).
    lines.insert(keys[to].line, moved);
    Ok(join_lines_with(
        lines,
        text.ends_with('\n'),
        crate::line_ending(text),
    ))
}

/// Replaces every occurrence with `values`, in order.
///
/// Existing entries that already carry the requested value keep their exact
/// bytes; only changed entries are rewritten, extra entries are removed from
/// the end and missing ones are appended.
pub fn set_repeated_values(
    text: &str,
    path: &str,
    values: &[String],
) -> Result<String, PatchError> {
    let parsed = crate::parse_path(path)?;
    let mut out = text.to_owned();
    if values.is_empty() {
        loop {
            let count = repeated_key_lines(&out, &parsed)?.len();
            if count == 0 {
                break;
            }
            out = remove_repeated_value(&out, path, count - 1)?;
        }
        return Ok(out);
    }
    if repeated_key_lines(&out, &parsed)?.is_empty() {
        out = crate::patch_plain(&out, &Edit::string(path.to_owned(), &values[0]))?;
    }
    loop {
        let count = repeated_key_lines(&out, &parsed)?.len();
        if count <= values.len() {
            break;
        }
        out = remove_repeated_value(&out, path, count - 1)?;
    }
    for (index, value) in values
        .iter()
        .take(repeated_key_lines(&out, &parsed)?.len())
        .enumerate()
    {
        out = set_repeated_value(&out, path, index, value)?;
    }
    for value in values.iter().skip(repeated_key_lines(&out, &parsed)?.len()) {
        out = add_repeated_value(&out, path, value)?;
    }
    Ok(out)
}

// ---------------------------------------------------------------- validate

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validation {
    pub blocks: usize,
    pub keys: usize,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl Validation {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

impl fmt::Display for Validation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ok() {
            write!(formatter, "ok: {} blocks, {} keys", self.blocks, self.keys)?;
        } else {
            write!(formatter, "{}", self.errors.join("\n"))?;
        }
        for warning in &self.warnings {
            write!(formatter, "\nwarning: {warning}")?;
        }
        Ok(())
    }
}

/// Structural validation plus a catalog round-trip check.
pub fn validate(text: &str) -> Validation {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut in_block_comment = false;
    let mut depth: i64 = 0;

    for (line_index, line) in text.lines().enumerate() {
        let (code, content, unterminated) = blank_code(line, &mut in_block_comment);
        if unterminated {
            errors.push(format!("line {}: unterminated string", line_index + 1));
        }
        let mut index = 0;
        let mut segment = 0;
        while index < code.len() {
            let ch = code[index..].chars().next().unwrap();
            match ch {
                '{' => {
                    let (start, end) = trim_bounds(&content, segment, index);
                    let header = if start < end {
                        tokens(&line[start..end])
                            .first()
                            .cloned()
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    stack.push(header);
                    depth += 1;
                    index += 1;
                    segment = index;
                }
                '}' => {
                    depth -= 1;
                    if depth < 0 {
                        errors.push(format!("line {}: unexpected closing brace", line_index + 1));
                        depth = 0;
                    }
                    stack.pop();
                    index += 1;
                    segment = index;
                }
                ';' => {
                    index += 1;
                    segment = index;
                }
                other => index += other.len_utf8(),
            }
        }
    }
    if in_block_comment {
        errors.push("unterminated block comment".to_owned());
    }
    if depth > 0 {
        let names: Vec<_> = stack
            .iter()
            .filter(|name| !name.is_empty())
            .cloned()
            .collect();
        if names.is_empty() {
            errors.push("unclosed block".to_owned());
        } else {
            errors.push(format!("unclosed block `{}`", names.join(" > ")));
        }
    }

    let (blocks, keys) = match scan(text) {
        Ok(scan) => (scan.blocks.len(), scan.keys.len()),
        Err(err) => {
            errors.push(err.to_string());
            (0, 0)
        }
    };

    for &(parent, _) in crate::catalog::PRESET_TEMPLATES {
        for name in crate::catalog::duplicate_preset_names(text, parent).unwrap_or_default() {
            warnings.push(format!(
                "duplicate preset \"{name}\" in {parent}: niri uses the first block; edit the blocks by hand"
            ));
        }
    }

    if errors.is_empty() {
        for spec in catalog_for(text) {
            if let Some(segment) = spec.path.rsplit('.').next()
                && (segment == "default-column-width"
                    || segment == "preset-column-widths"
                    || segment == "preset-window-heights")
            {
                continue;
            }
            let Ok(Some(value)) = current(text, &spec.path) else {
                continue;
            };
            if spec.kind == Kind::Flag && value != "true" {
                continue;
            }
            if spec.kind == Kind::Multiline {
                // `set_pass_chain` validates its own round trip.
                continue;
            }
            let edit = if spec.kind == Kind::Flag {
                Edit::flag(spec.path.clone(), true)
            } else if spec.kind == Kind::Raw {
                Edit::raw(spec.path.clone(), value)
            } else if matches!(spec.kind, Kind::Text | Kind::Choice(_)) {
                Edit::string(spec.path.clone(), value)
            } else {
                Edit::new(spec.path.clone(), value)
            };
            match patch(text, &edit) {
                Ok(patched) if patched == text => {}
                Ok(_) => errors.push(format!("round-trip changed `{}`", spec.path)),
                Err(err) => errors.push(format!("{}: {err}", spec.path)),
            }
        }
    }

    Validation {
        blocks,
        keys,
        errors,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"input {
    keyboard {
        repeat-delay 300 // fast
    }
}

layout {
    gaps 16
    default-column-width { proportion 0.5; }
    preset-column-widths {
        proportion 0.33333
        proportion 0.5
    }
}

binds {
    Mod+Left { focus-column-left; }
    Mod+T repeat=false cooldown-ms=500 {
        spawn "alacritty";
        focus-column-right;
    }
}

window-rule {
    match app-id="Alacritty"
    open-floating true
}

spawn-at-startup "waybar"
environment {
    QT_QPA_PLATFORM "wayland"
}
"#;

    #[test]
    fn parses_binds_with_flags_and_multi_action() {
        let parsed = binds(CONFIG);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].key, "Mod+Left");
        assert_eq!(parsed[0].actions, vec!["focus-column-left"]);
        assert_eq!(parsed[1].key, "Mod+T");
        assert_eq!(parsed[1].repeat, Some(false));
        assert_eq!(parsed[1].cooldown_ms, Some(500));
        assert_eq!(
            parsed[1].actions,
            vec!["spawn \"alacritty\"", "focus-column-right"]
        );
    }

    #[test]
    fn adds_and_removes_binds_without_touching_neighbours() {
        let bind = Bind {
            cooldown_ms: Some(250),
            repeat: Some(false),
            allow_when_locked: Some(true),
            ..Bind::new("Mod+Shift+Q", vec!["spawn \"foot\"".into()])
        };
        let patched = set_bind(CONFIG, &bind).unwrap();
        assert!(
            patched.contains(
                "    Mod+Shift+Q repeat=false cooldown-ms=250 allow-when-locked=true { spawn \"foot\"; }"
            ),
            "{patched}"
        );
        assert!(patched.contains("Mod+Left { focus-column-left; }"));
        assert!(patched.contains("// fast"));
        let removed = remove_bind(&patched, "Mod+Shift+Q").unwrap();
        assert_eq!(removed, CONFIG);
    }

    #[test]
    fn adding_an_existing_bind_replaces_it() {
        let bind = Bind::new("Mod+Left", vec!["focus-column-right".into()]);
        let patched = set_bind(CONFIG, &bind).unwrap();
        assert!(patched.contains("Mod+Left { focus-column-right; }"));
        assert!(!patched.contains("focus-column-left"));
    }

    #[test]
    fn rules_round_trip_and_remove_by_index() {
        let rules_now = rules(CONFIG, RuleKind::Window);
        assert_eq!(rules_now.len(), 1);
        assert_eq!(
            rules_now[0].lines,
            vec!["match app-id=\"Alacritty\"", "open-floating true"]
        );
        let added = add_rule(
            CONFIG,
            &RuleSpec::window(
                vec!["app-id=\"firefox\"".into()],
                vec!["open-maximized true".into()],
            ),
        )
        .unwrap();
        assert!(
            added.contains(
                "window-rule {\n    match app-id=\"firefox\"\n    open-maximized true\n}"
            )
        );
        let removed = remove_rule(&added, RuleKind::Window, 1).unwrap();
        assert_eq!(removed, CONFIG);
    }

    #[test]
    fn startup_and_environment_are_lists() {
        assert_eq!(spawn_at_startup(CONFIG), vec![vec!["waybar".to_owned()]]);
        let added = add_startup(
            CONFIG,
            &["alacritty".into(), "--class".into(), "term".into()],
        )
        .unwrap();
        assert!(added.contains("spawn-at-startup \"alacritty\" \"--class\" \"term\""));
        let removed = remove_startup(&added, 1).unwrap();
        assert_eq!(removed, CONFIG);

        let env = environment(CONFIG);
        assert_eq!(
            env.get("QT_QPA_PLATFORM"),
            Some(&Some("wayland".to_owned()))
        );
    }

    #[test]
    fn preset_and_default_widths_are_editable() {
        assert_eq!(
            default_column_width(CONFIG).as_deref(),
            Some("proportion 0.5")
        );
        assert_eq!(
            preset_column_widths(CONFIG),
            vec!["proportion 0.33333", "proportion 0.5"]
        );
        let patched = set_default_column_width(CONFIG, "fixed 640").unwrap();
        assert!(patched.contains("default-column-width {\n        fixed 640\n    }"));
        assert!(patched.contains("preset-column-widths {"));
        let added = add_preset_column_width(CONFIG, "fixed 800").unwrap();
        assert!(added.contains("fixed 800"));
        let removed = remove_preset_column_width(&added, 2).unwrap();
        assert_eq!(removed, CONFIG);
    }

    #[test]
    fn preset_window_heights_are_editable() {
        let text = "layout {\n    preset-window-heights {\n        proportion 0.5\n    }\n}\n";
        assert_eq!(preset_window_heights(text), vec!["proportion 0.5"]);
        let added = add_preset_window_height(text, "fixed 720").unwrap();
        assert_eq!(
            preset_window_heights(&added),
            vec!["proportion 0.5", "fixed 720"]
        );
        let removed = remove_preset_window_height(&added, 0).unwrap();
        assert_eq!(preset_window_heights(&removed), vec!["fixed 720"]);
        let cleared = set_preset_window_heights(&added, &[]).unwrap();
        assert_eq!(preset_window_heights(&cleared), Vec::<String>::new());
    }

    #[test]
    fn add_and_remove_named_blocks_round_trip() {
        let text = add_workspace("", "scratch").unwrap();
        assert!(text.contains(r#"workspace "scratch""#));
        let text = remove_workspace(&text, "scratch").unwrap();
        assert!(!text.contains("scratch"));
    }

    #[test]
    fn quote_always_escapes_control_characters() {
        let quoted = quote_always("a\nb\tc\rd\"e\\f");
        assert_eq!(quoted, "\"a\\nb\\tc\\rd\\\"e\\\\f\"");
        let config = format!("workspace {quoted}\n");
        niri_config::Config::parse_mem(&config).expect("escaped workspace name parses");
    }

    #[test]
    fn expanding_a_workspace_that_shares_a_line_is_refused() {
        let text = "workspace \"first\" { }; workspace \"media\"\n";
        let err = patch(text, &Edit::new("workspace \"media\".hidden", "true")).unwrap_err();
        assert!(err.to_string().contains("shares a line"), "{err}");
    }

    #[test]
    fn workspace_add_remove_preserve_neighbours_and_parse() {
        let base = "// keep\nworkspace \"chat\" {\n    hidden true\n}\nlayout {\n    gaps 16\n}\n";
        // Adding an existing workspace (block or plain node) is a no-op.
        assert_eq!(add_workspace(base, "chat").unwrap(), base);
        let added = add_workspace(base, "scratch").unwrap();
        assert!(added.contains("workspace \"scratch\" {\n}\n"));
        assert!(added.contains("// keep"));
        niri_config::Config::parse_mem(&added)
            .unwrap_or_else(|err| panic!("added workspace parses: {err}\n---\n{added}---"));
        // Removing one workspace leaves the other nodes byte-identical.
        let removed = remove_workspace(&added, "scratch").unwrap();
        assert_eq!(removed, base);
        assert_eq!(remove_workspace(base, "missing").unwrap(), base);

        // A childless workspace node is removable too.
        let plain = "workspace \"media\"\nlayout {\n    gaps 16\n}\n";
        assert_eq!(
            remove_workspace(plain, "media").unwrap(),
            "layout {\n    gaps 16\n}\n"
        );
    }

    #[test]
    fn shader_presets_are_added_inside_their_parent_and_removed() {
        let base =
            "window-shaders {\n    preset \"crt\" {\n        path \"/tmp/crt.frag\"\n    }\n}\n";
        // An existing preset is left alone.
        assert_eq!(
            add_shader_preset(base, "window-shaders", "crt").unwrap(),
            base
        );
        let added = add_shader_preset(base, "window-shaders", "video").unwrap();
        assert!(added.contains("preset \"video\" {"));
        assert!(added.contains("preset \"crt\" {"));
        niri_config::Config::parse_mem(&added).expect("added preset parses");
        assert_eq!(
            remove_shader_preset(&added, "window-shaders", "video").unwrap(),
            base
        );
        assert_eq!(
            remove_shader_preset(base, "window-shaders", "missing").unwrap(),
            base
        );

        // A missing parent block is created, and stays after the preset goes.
        let created = add_shader_preset("", "output-shaders", "blur").unwrap();
        assert!(created.contains("output-shaders {\n    preset \"blur\" {\n    }\n}"));
        niri_config::Config::parse_mem(&created).expect("created parent parses");
        let removed = remove_shader_preset(&created, "output-shaders", "blur").unwrap();
        assert!(!removed.contains("blur"));
        assert!(niri_config::Config::parse_mem(&removed).is_ok());
    }

    #[test]
    fn builtin_presets_copy_into_each_preset_parent() {
        for parent in ["window-shaders", "output-shaders"] {
            let text = format!("{parent} {{\n}}\n");
            let copied = copy_builtin_preset(&text, parent, "grayscale").unwrap();
            assert!(
                copied.contains("preset \"grayscale-copy\" {"),
                "{parent}: {copied}"
            );
            niri_config::Config::parse_mem(&copied)
                .unwrap_or_else(|err| panic!("{parent}: {err}\n{copied}"));
            if parent == "output-shaders" {
                // Output presets can reference the built-in by name.
                assert!(copied.contains("preset \"grayscale\"\n"), "{copied}");
            } else {
                // Window presets cannot, so the generated GLSL is inlined.
                assert!(copied.contains("source \"vec4 global_color"), "{copied}");
            }

            // Copying the same built-in twice is refused instead of overwriting.
            let err = copy_builtin_preset(&copied, parent, "grayscale").unwrap_err();
            assert!(err.to_string().contains("already exists"), "{err}");
        }

        // Unknown built-ins and non-preset parents are refused.
        assert!(copy_builtin_preset("", "output-shaders", "nope").is_err());
        assert!(copy_builtin_preset("", "layout", "grayscale").is_err());
        // Creating a preset directly under a non-preset block is refused too.
        assert!(add_shader_preset("", "layout", "video").is_err());
    }

    #[test]
    fn childless_and_inline_workspaces_expand_before_editing() {
        // Childless: the node becomes a block instead of a duplicate stanza.
        let text = "workspace \"media\" // keep\nlayout {\n    gaps 16\n}\n";
        let patched = patch(text, &Edit::new("workspace \"media\".hidden", "true")).unwrap();
        assert_eq!(
            patched,
            "workspace \"media\" { // keep\n    hidden true\n}\nlayout {\n    gaps 16\n}\n"
        );
        assert_eq!(patched.matches("workspace ").count(), 1);
        niri_config::Config::parse_mem(&patched).expect("expanded workspace parses");

        // Inline block: children and the trailing comment survive.
        let text = "workspace \"chat\" { hidden true } // keep\n";
        let patched = patch(text, &Edit::new("workspace \"chat\".hidden", "false")).unwrap();
        assert_eq!(
            patched,
            "workspace \"chat\" {\n    hidden false\n} // keep\n"
        );
        niri_config::Config::parse_mem(&patched).expect("expanded workspace parses");

        // A no-op edit leaves the inline form untouched.
        assert_eq!(
            patch(text, &Edit::new("workspace \"chat\".hidden", "true")).unwrap(),
            text
        );
    }

    #[test]
    fn validate_accepts_the_sample_and_rejects_broken_text() {
        assert!(validate(CONFIG).ok(), "{:?}", validate(CONFIG).errors);
        assert!(!validate("layout {\n    gaps 16\n").ok());
        assert!(!validate("layout {\n    gaps \"oops\n}\n").ok());
        assert!(!validate("}\n").ok());
    }

    const REPEATED: &str = r#"debug {
    ignore-drm-device "/dev/dri/card1" // first
    render-drm-device "/dev/dri/renderD128"
    ignore-drm-device "/dev/dri/card2"
}

workspace "chat" {
    open-on-output "eDP-1"
    hidden true
    open-on-output "DP-1"
}
"#;

    #[test]
    fn repeated_keys_are_ordered_lists() {
        let path = "debug.ignore-drm-device";
        assert_eq!(
            repeated_values(REPEATED, path).unwrap(),
            vec!["/dev/dri/card1", "/dev/dri/card2"]
        );

        // Editing the second entry leaves the first (and its comment) alone.
        let edited = set_repeated_value(REPEATED, path, 1, "/dev/dri/card9").unwrap();
        assert_eq!(
            repeated_values(&edited, path).unwrap(),
            vec!["/dev/dri/card1", "/dev/dri/card9"]
        );
        assert!(edited.contains(r#"ignore-drm-device "/dev/dri/card1" // first"#));
        assert!(edited.contains(r#"/dev/dri/renderD128"#));
        assert!(!edited.contains("card2"));

        // Adding appends after the last entry, inside the same block.
        let added = add_repeated_value(&edited, path, "/dev/dri/card3").unwrap();
        assert_eq!(
            repeated_values(&added, path).unwrap(),
            vec!["/dev/dri/card1", "/dev/dri/card9", "/dev/dri/card3"]
        );

        // Moving keeps each line's own text.
        let moved = move_repeated_value(&added, path, 2, 0).unwrap();
        assert_eq!(
            repeated_values(&moved, path).unwrap(),
            vec!["/dev/dri/card3", "/dev/dri/card1", "/dev/dri/card9"]
        );

        // Removing one entry deletes exactly that line.
        let removed = remove_repeated_value(&moved, path, 1).unwrap();
        assert_eq!(
            repeated_values(&removed, path).unwrap(),
            vec!["/dev/dri/card3", "/dev/dri/card9"]
        );
        assert!(removed.contains(r#"ignore-drm-device "/dev/dri/card3""#));
        assert!(!removed.contains("card1"));
    }

    #[test]
    fn repeated_workspace_keys_are_per_workspace() {
        let path = r#"workspace "chat".open-on-output"#;
        assert_eq!(
            repeated_values(REPEATED, path).unwrap(),
            vec!["eDP-1", "DP-1"]
        );
        // Editing the first keeps the second.
        let edited = set_repeated_value(REPEATED, path, 0, "HDMI-A-1").unwrap();
        assert_eq!(
            repeated_values(&edited, path).unwrap(),
            vec!["HDMI-A-1", "DP-1"]
        );
        assert!(edited.contains(r#"open-on-output "DP-1""#));
        // Another workspace does not see these entries.
        let other = format!("{REPEATED}\nworkspace \"media\" {{\n    hidden true\n}}\n");
        assert!(
            repeated_values(&other, r#"workspace "media".open-on-output"#)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn repeated_lists_replace_in_order_and_create_blocks() {
        let path = "debug.ignore-drm-device";
        let values = vec![
            "/dev/a".to_owned(),
            "/dev/b".to_owned(),
            "/dev/c".to_owned(),
        ];
        let replaced = set_repeated_values(REPEATED, path, &values).unwrap();
        assert_eq!(repeated_values(&replaced, path).unwrap(), values);
        // The sibling setting survives.
        assert!(replaced.contains("/dev/dri/renderD128"));

        // A shorter list removes entries from the end.
        let shorter = set_repeated_values(&replaced, path, &values[..1]).unwrap();
        assert_eq!(
            repeated_values(&shorter, path).unwrap(),
            vec!["/dev/a".to_owned()]
        );

        // An empty list removes every occurrence but keeps the block.
        let empty = set_repeated_values(&shorter, path, &[]).unwrap();
        assert!(repeated_values(&empty, path).unwrap().is_empty());
        assert!(empty.contains("debug {"));
        assert!(empty.contains("/dev/dri/renderD128"));

        // With no occurrence at all, the block and the list are created.
        let created = set_repeated_values("", path, &values).unwrap();
        assert_eq!(repeated_values(&created, path).unwrap(), values);
        niri_config::Config::parse_mem(&created).expect("created debug block parses");

        // Workspace entries are created inside the named workspace block.
        let workspace = "workspace \"chat\" {\n    hidden true\n}\n";
        let created = set_repeated_values(
            workspace,
            r#"workspace "chat".open-on-output"#,
            &["eDP-1".to_owned(), "DP-1".to_owned()],
        )
        .unwrap();
        assert_eq!(
            repeated_values(&created, r#"workspace "chat".open-on-output"#).unwrap(),
            vec!["eDP-1", "DP-1"]
        );
        niri_config::Config::parse_mem(&created).expect("workspace list parses");

        // Out-of-range indices are errors, not silent edits of another entry.
        assert!(set_repeated_value(REPEATED, path, 5, "/dev/x").is_err());
        assert!(remove_repeated_value(REPEATED, path, 5).is_err());
        assert!(move_repeated_value(REPEATED, path, 0, 5).is_err());
    }
}
