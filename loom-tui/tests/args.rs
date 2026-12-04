use std::process::Command;

#[test]
fn rejects_unknown_arguments_before_touching_the_terminal() {
    let output = Command::new(env!("CARGO_BIN_EXE_loom-tui"))
        .arg("--definitely-invalid")
        .output()
        .expect("run loom-tui");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unexpected argument"), "{stderr:?}");
}
