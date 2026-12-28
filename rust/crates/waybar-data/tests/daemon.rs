use serde_json::{from_str, Value};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    process::{self, Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Daemon {
    child: Child,
    runtime: PathBuf,
}

impl Daemon {
    fn start() -> Self {
        let runtime = env::temp_dir().join(format!("waybar-test-{}", process::id()));
        fs::create_dir(&runtime).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_waybar-data"))
            .arg("daemon")
            .env_clear()
            .env("PATH", &runtime)
            .env("XDG_RUNTIME_DIR", &runtime)
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self { child, runtime }
    }

    fn connect(&self) -> UnixStream {
        let path = self.runtime.join("waybar-data/collector.sock");
        let start = Instant::now();
        loop {
            if let Ok(socket) = UnixStream::connect(&path) {
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                return socket;
            }
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.runtime);
    }
}

#[test]
fn clock_stream_and_one_shot_request() {
    let daemon = Daemon::start();
    let mut socket = daemon.connect();
    writeln!(socket, r#"{{"version":1,"module":"clock"}}"#).unwrap();
    let mut reader = BufReader::new(socket);
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let state: Value = from_str(&line).unwrap();
        if state["class"] != "initializing" {
            assert_eq!(state["class"], "normal");
            assert_eq!(state["text"].as_str().unwrap().lines().count(), 2);
            break;
        }
    }
    let mut socket = daemon.connect();
    writeln!(socket, r#"{{"version":1,"module":"clock","once":true}}"#).unwrap();
    let lines = BufReader::new(socket)
        .lines()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(lines.len(), 1);
    let state: Value = from_str(&lines[0]).unwrap();
    assert_eq!(state["class"], "normal");
}
