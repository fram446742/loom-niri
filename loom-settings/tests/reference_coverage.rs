//! Coverage harness for the maximal reference config.
//!
//! `fixtures/niri-maximal.kdl` collects real niri KDL for every domain. Each
//! domain task extends it with that module's fields and fills the catalog until
//! this test is green again, so a setting the parser accepts cannot silently
//! stay unreachable from `loom-settings`.

/// Every key path the reference config contains, in file order. The exact list
/// keeps the coverage assertion from passing vacuously when the scanner stops
/// seeing the fixture's keys.
const EXPECTED_PATHS: &[&str] = &[
    "layout.gaps",
    "layout.main-axis",
    "layout.center-focused-column",
    "layout.always-center-single-column",
    "layout.empty-workspace-above-first",
    "layout.focused-window-above-floating",
    "layout.default-column-display",
    "layout.background-color",
    "layout.fullscreen-backdrop-color",
    "layout.default-column-width",
    "layout.preset-window-heights",
    "layout.focus-ring.off",
    "layout.focus-ring.on",
    "layout.focus-ring.width",
    "layout.focus-ring.active-color",
    "layout.focus-ring.inactive-color",
    "layout.focus-ring.urgent-color",
    "layout.focus-ring.active-gradient",
    "layout.focus-ring.inactive-gradient",
    "layout.focus-ring.urgent-gradient",
    "layout.focus-ring.rainbow-ripple",
    "layout.border.off",
    "layout.border.on",
    "layout.border.width",
    "layout.border.active-color",
    "layout.border.inactive-color",
    "layout.border.urgent-color",
    "layout.border.active-gradient",
    "layout.border.inactive-gradient",
    "layout.border.urgent-gradient",
    "layout.border.rainbow-ripple",
    "layout.shadow.off",
    "layout.shadow.on",
    "layout.shadow.softness",
    "layout.shadow.spread",
    "layout.shadow.offset",
    "layout.shadow.draw-behind-window",
    "layout.shadow.color",
    "layout.shadow.inactive-color",
    "layout.tab-indicator.off",
    "layout.tab-indicator.on",
    "layout.tab-indicator.hide-when-single-tab",
    "layout.tab-indicator.place-within-column",
    "layout.tab-indicator.hide-titles",
    "layout.tab-indicator.title-font-size",
    "layout.tab-indicator.gap",
    "layout.tab-indicator.width",
    "layout.tab-indicator.length",
    "layout.tab-indicator.position",
    "layout.tab-indicator.gaps-between-tabs",
    "layout.tab-indicator.corner-radius",
    "layout.tab-indicator.active-color",
    "layout.tab-indicator.inactive-color",
    "layout.tab-indicator.urgent-color",
    "layout.tab-indicator.active-gradient",
    "layout.tab-indicator.inactive-gradient",
    "layout.tab-indicator.urgent-gradient",
    "layout.insert-hint.off",
    "layout.insert-hint.on",
    "layout.insert-hint.color",
    "layout.insert-hint.gradient",
    "layout.struts.left",
    "layout.struts.right",
    "layout.struts.top",
    "layout.struts.bottom",
    r#"output "eDP-1".scale"#,
    r#"workspace "chat".hidden"#,
    r#"workspace "chat".layout.gaps"#,
    r#"workspace "chat".layout.main-axis"#,
    r#"workspace "chat".layout.center-focused-column"#,
    r#"workspace "chat".layout.always-center-single-column"#,
    r#"workspace "chat".layout.focused-window-above-floating"#,
    r#"workspace "chat".layout.default-column-display"#,
    r#"workspace "chat".layout.background-color"#,
    r#"workspace "chat".layout.default-column-width"#,
    r#"workspace "chat".layout.focus-ring.on"#,
    r#"workspace "chat".layout.focus-ring.width"#,
    r#"workspace "chat".layout.focus-ring.active-gradient"#,
    r#"workspace "chat".layout.focus-ring.rainbow-ripple"#,
    r#"workspace "chat".layout.border.on"#,
    r#"workspace "chat".layout.border.width"#,
    r#"workspace "chat".layout.border.off"#,
    r#"workspace "chat".layout.shadow.on"#,
    r#"workspace "chat".layout.shadow.softness"#,
    r#"workspace "chat".layout.shadow.inactive-color"#,
    r#"workspace "chat".layout.tab-indicator.on"#,
    r#"workspace "chat".layout.tab-indicator.hide-when-single-tab"#,
    r#"workspace "chat".layout.tab-indicator.position"#,
    r#"workspace "chat".layout.tab-indicator.length"#,
    r#"workspace "chat".layout.struts.left"#,
    r#"workspace "chat".layout.struts.right"#,
    r#"window-shaders.preset "video".path"#,
];

/// True when `line` opens and closes a block on itself, outside strings and
/// comments. The scanner treats such a block as opaque, so its children would
/// silently escape the coverage check.
fn has_one_line_block(line: &str) -> bool {
    let mut quoted = false;
    let mut escaped = false;
    let mut depth = 0usize;
    let mut opened = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '/' if !quoted && chars.peek() == Some(&'/') => break,
            '{' if !quoted => {
                depth += 1;
                opened = true;
            }
            '}' if !quoted => {
                depth = depth.saturating_sub(1);
                if opened && depth == 0 {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

#[test]
fn the_reference_config_has_no_one_line_blocks() {
    let text = include_str!("fixtures/niri-maximal.kdl");
    for (index, line) in text.lines().enumerate() {
        assert!(
            !has_one_line_block(line),
            "line {} is a one-line block; the scanner cannot see inside it: {line}",
            index + 1
        );
    }
}

#[test]
fn the_reference_config_parses_and_is_fully_catalogued() {
    let text = include_str!("fixtures/niri-maximal.kdl");
    niri_config::Config::parse_mem(text).expect("the reference config must be valid niri KDL");
    let paths = loom_settings::catalog::config_paths(text).unwrap();
    assert_eq!(paths, EXPECTED_PATHS, "the reference config's key paths");
    let missing = loom_settings::catalog::uncatalogued_paths(text).unwrap();
    assert!(missing.is_empty(), "uncatalogued paths: {missing:#?}");
}
