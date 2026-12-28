use serde_json::{from_str, Value};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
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
    fn start(name: &str) -> Self {
        let runtime = env::temp_dir().join(format!("waybar-test-{name}-{}", process::id()));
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
    let daemon = Daemon::start("clock");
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

#[test]
fn duplicate_daemon_preserves_listener() {
    let daemon = Daemon::start("lock");
    let _connection = daemon.connect();
    let status = Command::new(env!("CARGO_BIN_EXE_waybar-data"))
        .arg("daemon")
        .env_clear()
        .env("XDG_RUNTIME_DIR", &daemon.runtime)
        .status()
        .unwrap();
    assert!(!status.success());
    let _new_connection = daemon.connect();
}

#[test]
fn game_mode_commits_only_after_a_successful_reload() {
    let runtime = env::temp_dir().join(format!("waybar-mode-{}", process::id()));
    let config = runtime.join("niri");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("config.kdl"), []).unwrap();
    fs::write(config.join("config-gamemode.kdl"), []).unwrap();
    let socket = runtime.join("niri.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let marker = runtime.join("niri_gamemode-niri.sock");
    for failed in [true, false, true, false] {
        let active = marker.exists();
        let mut toggle = Command::new(env!("CARGO_BIN_EXE_waybar-data"))
            .arg("toggle-gamemode")
            .env("XDG_CONFIG_HOME", &runtime)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("NIRI_SOCKET", &socket)
            .spawn()
            .unwrap();
        let (mut events, request) = accept_request(&listener);
        assert_eq!(request, "EventStream");
        writeln!(events, r#"{{"Ok":"Handled"}}"#).unwrap();
        writeln!(events, r#"{{"ConfigLoaded":{{"failed":{}}}}}"#, !failed).unwrap();
        let (mut commands, action) = accept_request(&listener);
        let target = if active {
            "config.kdl"
        } else {
            "config-gamemode.kdl"
        };
        assert_eq!(
            action["Action"]["LoadConfigFile"]["path"],
            config.join(target).to_str().unwrap()
        );
        writeln!(commands, r#"{{"Ok":"Handled"}}"#).unwrap();
        writeln!(events, r#"{{"ConfigLoaded":{{"failed":{failed}}}}}"#).unwrap();
        drop(events);
        assert_eq!(toggle.wait().unwrap().success(), !failed);
        assert_eq!(marker.exists(), if failed { active } else { !active });
    }
    fs::remove_dir_all(runtime).unwrap();
}

fn accept_request(listener: &UnixListener) -> (UnixStream, Value) {
    let start = Instant::now();
    loop {
        if let Ok((stream, _)) = listener.accept() {
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = String::new();
            BufReader::new(&stream).read_line(&mut request).unwrap();
            return (stream, from_str(&request).unwrap());
        }
        assert!(start.elapsed() < Duration::from_secs(3));
        thread::sleep(Duration::from_millis(10));
    }
}
