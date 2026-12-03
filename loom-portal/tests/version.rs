use std::process::Command;

#[test]
fn version_flag_prints_name_and_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_loom-portal"))
        .arg("--version")
        .output()
        .expect("run --version");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains(env!("CARGO_PKG_VERSION")),
        "expected version in {text:?}"
    );
}

#[test]
fn help_flag_prints_usage_without_starting_the_daemon() {
    let output = Command::new(env!("CARGO_BIN_EXE_loom-portal"))
        .arg("--help")
        .output()
        .expect("run --help");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("org.freedesktop.impl.portal.desktop.loom"),
        "expected usage in {text:?}"
    );
}
