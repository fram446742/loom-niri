use std::process::Command;

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_loom-wallpaper"))
}

#[test]
fn version_flag_prints_name_and_version() {
    let output = binary().arg("--version").output().expect("run --version");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains(env!("CARGO_PKG_VERSION")),
        "expected version in {text:?}"
    );
}

#[test]
fn empty_and_disabled_state_applies_without_a_compositor() {
    let dir = std::env::temp_dir().join(format!("loom-wallpaper-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state = dir.join("scenes.json");
    let socket = dir.join("absent.sock");
    std::fs::write(
        &state,
        r#"{"active":"default","scenes":{"default":{"default":"/moon.png"}}}"#,
    )
    .unwrap();

    let disable = binary()
        .env("LOOM_WALLPAPER_STATE", &state)
        .args(["scene", "disable"])
        .output()
        .unwrap();
    assert!(
        disable.status.success(),
        "{}",
        String::from_utf8_lossy(&disable.stderr)
    );
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    assert!(stored.get("active").is_none(), "{stored}");

    // No active scene means an empty plan; the fake socket must not be used.
    let apply = binary()
        .env("LOOM_WALLPAPER_STATE", &state)
        .env("NIRI_SOCKET", &socket)
        .args(["apply", "--dry-run"])
        .output()
        .unwrap();
    assert!(
        apply.status.success(),
        "{}",
        String::from_utf8_lossy(&apply.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&apply.stdout).unwrap();
    assert_eq!(plan["images"], serde_json::json!({}));

    // A real (non-dry-run) command apply is a successful no-op too.
    let apply_now = binary()
        .env("LOOM_WALLPAPER_STATE", &state)
        .env("NIRI_SOCKET", &socket)
        .args(["--backend=command", "apply"])
        .output()
        .unwrap();
    assert!(
        apply_now.status.success(),
        "{}",
        String::from_utf8_lossy(&apply_now.stderr)
    );
    let applied: serde_json::Value = serde_json::from_slice(&apply_now.stdout).unwrap();
    assert!(applied["image"].is_null(), "{applied}");

    // An empty (zero-byte) state file is also accepted as no scenes, and a
    // disabled store needs no niri socket at all (GUI-launched apply).
    std::fs::write(&state, "").unwrap();
    for args in [
        &["apply", "--dry-run"][..],
        &["--backend=command", "apply"][..],
    ] {
        let empty = binary()
            .env("LOOM_WALLPAPER_STATE", &state)
            .env_remove("NIRI_SOCKET")
            .args(args)
            .output()
            .unwrap();
        assert!(
            empty.status.success(),
            "{}: {}",
            args.join(" "),
            String::from_utf8_lossy(&empty.stderr)
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
