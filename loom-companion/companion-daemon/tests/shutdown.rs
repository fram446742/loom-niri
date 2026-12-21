//! A signal must end the daemon through its normal shutdown path.
//!
//! The daemon only exits successfully when the accept loop is interrupted and
//! the plugin teardown runs; the default SIGTERM disposition would instead
//! kill the process with a signal status.

use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for_socket(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match UnixStream::connect(path) {
            Ok(_) => return,
            Err(err) if Instant::now() < deadline => {
                let _ = err;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => panic!("daemon did not listen on {}: {err}", path.display()),
        }
    }
}

#[test]
fn sigterm_shuts_the_daemon_down_cleanly() {
    let dir = std::env::temp_dir().join(format!("loom-companion-shutdown-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("companion.sock");

    let child = Command::new(env!("CARGO_BIN_EXE_loom-companion-daemon"))
        .arg("--socket")
        .arg(&socket)
        .arg("--config")
        .arg(dir.join("config.json"))
        .arg("--no-track")
        .env_remove("NIRI_SOCKET")
        .env("XDG_RUNTIME_DIR", &dir)
        .env("XDG_STATE_HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .env("XDG_DATA_HOME", &dir)
        .env("XDG_CACHE_HOME", &dir)
        .env("HOME", &dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn daemon");
    let mut guard = KillOnDrop(child);
    wait_for_socket(&socket);

    let status = Command::new("kill")
        .args(["-TERM", &guard.0.id().to_string()])
        .status()
        .expect("run kill");
    assert!(status.success(), "kill -TERM failed");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match guard.0.try_wait().expect("wait for daemon") {
            Some(status) => {
                assert!(
                    status.success(),
                    "the daemon did not exit cleanly after SIGTERM: {status}"
                );
                break;
            }
            None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            None => panic!("the daemon did not exit within 10 s of SIGTERM"),
        }
    }
}
