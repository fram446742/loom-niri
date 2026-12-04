use std::io::{BufRead, BufReader, Write};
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

fn wait_for_socket(path: &Path) -> UnixStream {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match UnixStream::connect(path) {
            Ok(stream) => return stream,
            Err(err) if Instant::now() < deadline => {
                let _ = err;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => panic!("daemon did not listen on {}: {err}", path.display()),
        }
    }
}

#[test]
fn once_serves_a_list_request_over_a_private_socket() {
    let dir = std::env::temp_dir().join(format!("loom-companion-protocol-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("companion.sock");

    let child = Command::new(env!("CARGO_BIN_EXE_loom-companion-daemon"))
        .arg("--socket")
        .arg(&socket)
        .arg("--config")
        .arg(dir.join("config.json"))
        .args(["--no-track", "--once"])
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
    let _guard = KillOnDrop(child);

    let stream = wait_for_socket(&socket);
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut writer = stream.try_clone().unwrap();
    writeln!(writer, "{{\"kind\":\"list\"}}").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();

    assert!(
        line.contains("\"kind\":\"contexts\""),
        "unexpected response: {line:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
