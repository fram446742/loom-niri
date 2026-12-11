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
    r#"output "eDP-1".scale"#,
    r#"workspace "chat".hidden"#,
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
