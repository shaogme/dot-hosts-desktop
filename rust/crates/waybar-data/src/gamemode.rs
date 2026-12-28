use niri_ipc::{socket::Socket, Action, Event, Request, Response};
use std::{
    env, fs,
    fs::File,
    io,
    path::{Path, PathBuf},
};

pub(super) struct GameMode;

impl GameMode {
    pub(super) fn active() -> Result<bool, String> {
        Ok(marker()?.is_file())
    }

    pub(super) fn toggle() -> Result<(), String> {
        let state = marker()?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(state.with_extension("lock"))
            .map_err(|error| error.to_string())?;
        lock.try_lock()
            .map_err(|error| format!("cannot lock game mode: {error}"))?;
        let active = state.is_file();
        let path = config_dir()?.join(if active {
            "config.kdl"
        } else {
            "config-gamemode.kdl"
        });
        if !path.is_file() {
            return Err(format!("missing Niri configuration: {}", path.display()));
        }
        let mut events = Socket::connect().map_err(|error| error.to_string())?;
        send(&mut events, Request::EventStream)?;
        let mut next = events.read_events();
        // The first ConfigLoaded describes the previous attempt, not our action.
        wait_for_load(&mut next)?;
        let mut commands = Socket::connect().map_err(|error| error.to_string())?;
        let action = Action::LoadConfigFile {
            path: Some(path.to_str().ok_or("invalid Niri config path")?.to_owned()),
        };
        send(&mut commands, Request::Action(action))?;
        if !wait_for_load(&mut next)? {
            return Err(format!("Niri failed to load {}", path.display()));
        }
        if active {
            fs::remove_file(state)
        } else {
            fs::write(state, [])
        }
        .map_err(|error| error.to_string())
    }
}

fn marker() -> Result<PathBuf, String> {
    let runtime = env::var_os("XDG_RUNTIME_DIR").ok_or("missing XDG_RUNTIME_DIR")?;
    let socket = env::var("NIRI_SOCKET").map_err(|error| error.to_string())?;
    let name = Path::new(&socket)
        .file_name()
        .ok_or("invalid NIRI_SOCKET")?;
    Ok(PathBuf::from(runtime).join(format!("niri_gamemode-{}", name.to_string_lossy())))
}

fn config_dir() -> Result<PathBuf, String> {
    let config = env::var_os("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .ok_or("missing Niri config directory")?
        .join("niri");
    if config.join("config.kdl").is_file() {
        Ok(config)
    } else {
        Ok(PathBuf::from("/etc/xdg/niri"))
    }
}

fn send(socket: &mut Socket, request: Request) -> Result<(), String> {
    match socket.send(request).map_err(|error| error.to_string())?? {
        Response::Handled => Ok(()),
        response => Err(format!("unexpected Niri response: {response:?}")),
    }
}

fn wait_for_load(next: &mut impl FnMut() -> io::Result<Event>) -> Result<bool, String> {
    loop {
        if let Event::ConfigLoaded { failed } = next().map_err(|error| error.to_string())? {
            return Ok(!failed);
        }
    }
}
