use std::process::Command;

#[test]
fn rejects_unknown_arguments_without_starting_the_service() {
    let output = Command::new(env!("CARGO_BIN_EXE_loom-portal"))
        .arg("--definitely-invalid")
        .output()
        .expect("run loom-portal");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unexpected argument"), "{stderr:?}");
}

#[test]
fn help_and_version_do_not_accept_extra_arguments() {
    for args in [["--help", "extra"], ["--version", "extra"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_loom-portal"))
            .args(args)
            .output()
            .expect("run loom-portal");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn picker_rejects_unknown_arguments_before_connecting() {
    let output = Command::new(env!("CARGO_BIN_EXE_loom-portal-picker"))
        .arg("--definitely-invalid")
        .output()
        .expect("run loom-portal-picker");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unexpected argument"), "{stderr:?}");

    let output = Command::new(env!("CARGO_BIN_EXE_loom-portal-picker"))
        .args(["--help", "extra"])
        .output()
        .expect("run loom-portal-picker");
    assert_eq!(output.status.code(), Some(2));
}
