//! Coverage harness for the maximal reference config.
//!
//! `fixtures/niri-maximal.kdl` collects real niri KDL for every domain. Each
//! domain task extends it with that module's fields and fills the catalog until
//! this test is green again, so a setting the parser accepts cannot silently
//! stay unreachable from `loom-settings`.

#[test]
fn the_reference_config_parses_and_is_fully_catalogued() {
    let text = include_str!("fixtures/niri-maximal.kdl");
    niri_config::Config::parse_mem(text).expect("the reference config must be valid niri KDL");
    let missing = loom_settings::catalog::uncatalogued_paths(text).unwrap();
    assert!(missing.is_empty(), "uncatalogued paths: {missing:#?}");
}
