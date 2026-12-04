use std::process::{Command, Stdio};

fn run(args: &[&str], config: &std::path::Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_loom-settingsctl"))
        .env("LOOM_SETTINGS_CONFIG", config)
        .env_remove("NIRI_SOCKET")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run loom-settingsctl")
}

#[test]
fn list_rejects_extra_arguments() {
    let dir = std::env::temp_dir().join(format!("loom-settingsctl-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config.kdl");
    std::fs::write(&config, "layout {\n    gaps 16\n}\n").unwrap();

    let output = run(&["list", "--bogus"], &config);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("list takes no arguments"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = run(&["list"], &config);
    assert!(output.status.success());

    let output = run(&["--dry-run", "integrations"], &config);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("loom-monitor"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gui_rejects_unknown_arguments_without_starting_gtk() {
    let output = Command::new(env!("CARGO_BIN_EXE_loom-settings"))
        .arg("--definitely-invalid")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("run loom-settings");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unexpected argument"), "{stderr:?}");
}
