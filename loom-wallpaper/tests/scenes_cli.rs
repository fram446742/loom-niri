use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn run(state: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_loom-wallpaper"))
        .env("LOOM_WALLPAPER_STATE", state)
        .env_remove("NIRI_SOCKET")
        .args(args)
        .output()
        .unwrap()
}

fn ok(state: &Path, args: &[&str]) -> serde_json::Value {
    let output = run(state, args);
    assert!(
        output.status.success(),
        "`{}` failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn fail(state: &Path, args: &[&str]) -> String {
    let output = run(state, args);
    assert!(
        !output.status.success(),
        "`{}` unexpectedly succeeded",
        args.join(" ")
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn show(state: &Path, scene: &str) -> serde_json::Value {
    ok(state, &["scene", "show", scene])
}

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("loom-wallpaper-cli-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn scene_extras_edit_round_trip_and_validate() {
    let dir = temp_dir("extras");
    let state = dir.join("scenes.json");
    // Old schema without any of the new fields must load unchanged.
    std::fs::write(
        &state,
        r#"{"active":"work","scenes":{"work":{"default":"/old.png"}}}"#,
    )
    .unwrap();

    let fit = ok(&state, &["scene", "fit", "work", "contain"]);
    assert_eq!(fit["fit"], "contain");

    let backdrop = ok(&state, &["scene", "backdrop", "work", "#112233"]);
    assert_eq!(backdrop["backdrop"], "#112233");

    ok(&state, &["scene", "playlist", "work", "add", "/a.png"]);
    ok(&state, &["scene", "playlist", "work", "add", "/b.png"]);
    // Adding the same image twice must not duplicate it.
    let playlist = ok(&state, &["scene", "playlist", "work", "add", "/a.png"]);
    assert_eq!(
        playlist["playlist"]["images"],
        serde_json::json!(["/a.png", "/b.png"])
    );
    ok(&state, &["scene", "playlist", "work", "interval", "30"]);
    ok(&state, &["scene", "playlist", "work", "shuffle", "on"]);
    let list = ok(&state, &["scene", "playlist", "work", "list"]);
    assert_eq!(list["playlist"]["interval_secs"], 30);
    assert_eq!(list["playlist"]["shuffle"], true);
    ok(&state, &["scene", "playlist", "work", "remove", "/b.png"]);
    assert_eq!(
        show(&state, "work")["playlist"]["images"],
        serde_json::json!(["/a.png"])
    );

    ok(
        &state,
        &["scene", "rule", "work", "add", "07:00", "19:00", "/day.png"],
    );
    ok(
        &state,
        &[
            "scene",
            "rule",
            "work",
            "add",
            "19:00",
            "07:00",
            "/night.png",
        ],
    );
    let rules = ok(&state, &["scene", "rule", "work", "list"]);
    assert_eq!(rules["time_rules"].as_array().unwrap().len(), 2);
    let removed = ok(&state, &["scene", "rule", "work", "remove", "1"]);
    assert_eq!(removed["removed"]["start"], "07:00");

    let transition = ok(&state, &["scene", "transition", "work", "250", "out"]);
    assert_eq!(transition["transition"]["duration_ms"], 250);
    assert_eq!(transition["transition"]["easing"], "out");
    ok(&state, &["scene", "random", "work", "on"]);

    // Colour space, transfer, depth, alpha and an ICC source profile.
    assert_eq!(
        ok(&state, &["scene", "color", "work", "space", "display-p3"])["color"]["space"],
        "display-p3"
    );
    ok(&state, &["scene", "color", "work", "transfer", "pq"]);
    ok(&state, &["scene", "color", "work", "depth", "10"]);
    ok(&state, &["scene", "color", "work", "alpha", "true"]);
    let profile = dir.join("srgb.icc");
    let mut lcms = lcms2::Profile::new_srgb();
    lcms.save_profile_to_file(&profile).unwrap();
    ok(&state, &["scene", "icc", "work", profile.to_str().unwrap()]);

    let scene = show(&state, "work");
    assert_eq!(scene["default"], "/old.png");
    assert_eq!(scene["fit"], "contain");
    assert_eq!(scene["backdrop"], "#112233");
    assert_eq!(scene["playlist"]["images"], serde_json::json!(["/a.png"]));
    assert_eq!(scene["playlist"]["interval_secs"], 30);
    assert_eq!(scene["playlist"]["shuffle"], true);
    assert_eq!(scene["time_rules"].as_array().unwrap().len(), 1);
    assert_eq!(scene["time_rules"][0]["start"], "19:00");
    assert_eq!(scene["transition"]["duration_ms"], 250);
    assert_eq!(scene["transition"]["easing"], "out");
    assert_eq!(scene["random"], true);
    assert_eq!(
        scene["color"],
        serde_json::json!({
            "space": "display-p3",
            "transfer": "pq",
            "depth": 10,
            "alpha": true
        })
    );
    assert_eq!(scene["icc"], profile.to_str().unwrap());

    // Export/import round-trips every new field.
    let exported = dir.join("work.json");
    ok(
        &state,
        &["scene", "export", "work", exported.to_str().unwrap()],
    );
    ok(
        &state,
        &["scene", "import", exported.to_str().unwrap(), "copy"],
    );
    assert_eq!(show(&state, "copy"), scene);

    // Transition, backdrop and ICC profile can be removed again.
    ok(&state, &["scene", "transition", "work", "none"]);
    ok(&state, &["scene", "backdrop", "work", "none"]);
    let removed = ok(&state, &["scene", "icc", "work", "none"]);
    assert!(removed["icc"].is_null(), "{removed}");
    let scene = show(&state, "work");
    assert!(scene.get("transition").is_none(), "{scene}");
    assert!(scene.get("backdrop").is_none(), "{scene}");
    assert!(scene.get("icc").is_none(), "{scene}");

    // Invalid values are rejected before anything is written.
    assert!(fail(&state, &["scene", "fit", "work", "fill"]).contains("cover"));
    assert!(fail(&state, &["scene", "backdrop", "work", "#12345"]).contains("#RRGGBB"));
    assert!(fail(&state, &["scene", "playlist", "work", "interval", "0"]).contains("1 second"));
    assert!(
        fail(
            &state,
            &["scene", "rule", "work", "add", "25:00", "07:00", "/x"]
        )
        .contains("HH:MM")
    );
    assert!(fail(&state, &["scene", "rule", "work", "remove", "9"]).contains("out of range"));
    assert!(fail(&state, &["scene", "transition", "work", "slow"]).contains("milliseconds"));
    assert!(fail(&state, &["scene", "transition", "work", "10", "bounce"]).contains("easing"));
    assert!(fail(&state, &["scene", "random", "work", "maybe"]).contains("on or off"));
    assert!(fail(&state, &["scene", "color", "work", "space", "adobe"]).contains("display-p3"));
    assert!(
        fail(&state, &["scene", "color", "work", "transfer", "gamma22"]).contains("extended-srgb")
    );
    assert!(fail(&state, &["scene", "color", "work", "depth", "12"]).contains("8 or 10"));
    assert!(fail(&state, &["scene", "color", "work", "alpha", "maybe"]).contains("true or false"));
    assert!(fail(&state, &["scene", "color", "work", "gamma", "1"]).contains("unknown colour"));
    let garbage = dir.join("garbage.icc");
    std::fs::write(&garbage, b"not a profile").unwrap();
    let err = fail(&state, &["scene", "icc", "work", garbage.to_str().unwrap()]);
    assert!(err.contains("ICC profile rejected"), "{err}");
    // Unknown scenes are not created by a typo.
    assert!(fail(&state, &["scene", "fit", "wrok", "tile"]).contains("unknown scene"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn non_ascii_backdrop_is_a_clean_error_not_a_panic() {
    let dir = temp_dir("nonascii");
    let state = dir.join("scenes.json");
    std::fs::write(
        &state,
        r#"{"active":"work","scenes":{"work":{"default":"/old.png"}}}"#,
    )
    .unwrap();

    for value in ["aéxxxxx", "ééé", "#ééé"] {
        let output = run(&state, &["scene", "backdrop", "work", value]);
        assert_eq!(
            output.status.code(),
            Some(1),
            "`{value}` did not fail cleanly: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("backdrop must be"), "{stderr}");
        assert!(!stderr.contains("panicked"), "{stderr}");
    }
    // Rejected values leave the state untouched.
    assert_eq!(show(&state, "work")["default"], "/old.png");

    // A hand-edited state containing the same value fails to load with an
    // error; the apply/watch path reports it instead of aborting.
    std::fs::write(
        &state,
        r#"{"active":"work","scenes":{"work":{"backdrop":"aéxxxxx"}}}"#,
    )
    .unwrap();
    let output = run(&state, &["apply", "--dry-run"]);
    assert!(!output.status.success());
    assert_ne!(output.status.code(), Some(101));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot load state"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");

    // Restoring a valid file makes the scene available again.
    std::fs::write(
        &state,
        r##"{"active":"work","scenes":{"work":{"backdrop":"#112233"}}}"##,
    )
    .unwrap();
    assert_eq!(show(&state, "work")["backdrop"], "#112233");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deleting_a_scene_removes_session_bindings_and_rejects_empty_images() {
    let dir = temp_dir("bindings");
    let state = dir.join("scenes.json");
    ok(&state, &["scene", "set", "work", "default", "/a.png"]);
    ok(&state, &["scene", "session", "office", "work"]);
    let status = ok(&state, &["status"]);
    assert_eq!(status["session_scenes"]["office"], "work");

    // Empty image paths must not create a scene or a playlist entry.
    assert!(fail(&state, &["scene", "set", "empty", "main", ""]).contains("must not be empty"));
    assert!(fail(&state, &["scene", "show", "empty"]).contains("unknown scene"));
    assert!(fail(&state, &["scene", "playlist", "work", "add", ""]).contains("must not be empty"));

    ok(&state, &["scene", "delete", "work"]);
    let status = ok(&state, &["status"]);
    assert!(
        status["session_scenes"]
            .as_object()
            .is_some_and(|bindings| bindings.is_empty()),
        "{status}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unknown_options_are_rejected_instead_of_ignored() {
    let dir = temp_dir("unknown-option");
    let state = dir.join("scenes.json");
    let stderr = fail(&state, &["status", "--bogus"]);
    assert!(stderr.contains("unknown option `--bogus`"), "{stderr:?}");
}
