use crate::{
    format::Formatter,
    model::{ModuleState, Protocol},
};
use serde_json::to_writer;
use std::{
    env,
    io::{self, BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

const MIN_RETRY: Duration = Duration::from_millis(200);
const MAX_RETRY: Duration = Duration::from_secs(5);

pub(super) struct Client;

impl Client {
    pub(super) fn target(module: &str) -> Result<(), String> {
        let mut reader = subscribe(&socket_path()?, module, true)?;
        reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
        let mut line = String::new();
        reader.read_line(&mut line).map_err(|e| e.to_string())?;
        let state = ModuleState::parse_json_line(&line)?;
        let target = state
            .target()
            .ok_or_else(|| format!("no active {module} target"))?;
        println!("{target}");
        Ok(())
    }

    pub(super) fn run(module: &str) -> Result<(), String> {
        if !Protocol::supports(module) {
            return Err(format!("unknown module '{module}'"));
        }
        let socket = socket_path()?;
        let mut output = io::stdout().lock();
        let mut retry = MIN_RETRY;
        loop {
            match stream_once(&socket, module, &mut output, &mut retry) {
                Ok(()) => retry = MIN_RETRY,
                Err(error) => {
                    write_state(&mut output, &Formatter::unavailable(&error))?;
                    eprintln!("waybar-data stream {module}: {error}; retrying in {retry:?}");
                    thread::sleep(retry);
                    retry = next_retry(retry);
                }
            }
        }
    }
}

fn subscribe(socket: &Path, module: &str, once: bool) -> Result<BufReader<UnixStream>, String> {
    let stream = UnixStream::connect(socket).map_err(|error| error.to_string())?;
    let mut writer = stream.try_clone().map_err(|error| error.to_string())?;
    let request_line = Protocol::request_line(module, once)?;
    writer
        .write_all(&request_line)
        .and_then(|()| writer.flush())
        .map_err(|error| error.to_string())?;

    Ok(BufReader::new(stream))
}

fn stream_once(
    socket: &Path,
    module: &str,
    output: &mut impl Write,
    retry: &mut Duration,
) -> Result<(), String> {
    let mut reader = subscribe(socket, module, false)?;
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        if bytes == 0 {
            return Err("daemon closed the stream".to_owned());
        }
        let state = ModuleState::parse_json_line(line.trim_end())?;
        write_state(output, &state)?;
        *retry = MIN_RETRY;
    }
}

fn write_state(output: &mut impl Write, state: &ModuleState) -> Result<(), String> {
    to_writer(&mut *output, state).map_err(|error| error.to_string())?;
    output
        .write_all(b"\n")
        .and_then(|()| output.flush())
        .map_err(|error| error.to_string())
}

fn socket_path() -> Result<PathBuf, String> {
    let runtime =
        env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| "XDG_RUNTIME_DIR is not set".to_owned())?;
    Ok(PathBuf::from(runtime)
        .join("waybar-data")
        .join("collector.sock"))
}

fn next_retry(current: Duration) -> Duration {
    current.saturating_mul(2).min(MAX_RETRY)
}
