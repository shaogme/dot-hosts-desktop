use crate::{
    collectors::CollectorSet,
    hub::Hub,
    model::{ModuleState, Protocol},
};
use libc::geteuid;
use std::{
    env,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};

pub(super) struct Daemon;

impl Daemon {
    pub(super) fn run(hub: Arc<Hub>) -> Result<(), String> {
        let socket = socket_path()?;
        let _lock = prepare_socket_path(&socket)?;
        let listener = UnixListener::bind(&socket).map_err(|error| error.to_string())?;
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))
            .map_err(|error| error.to_string())?;
        CollectorSet::start(Arc::clone(&hub));
        eprintln!(
            "waybar-data daemon listening at {} for {} module streams",
            socket.display(),
            Protocol::module_count()
        );
        for accepted in listener.incoming() {
            match accepted {
                Ok(stream) => {
                    let subscriber_hub = Arc::clone(&hub);
                    thread::Builder::new()
                        .name("waybar-data-client".to_owned())
                        .spawn(move || handle_client(stream, subscriber_hub))
                        .map_err(|error| error.to_string())?;
                }
                Err(error) => eprintln!("waybar-data: socket accept failed: {error}"),
            }
        }
        Ok(())
    }
}

fn handle_client(stream: UnixStream, hub: Arc<Hub>) {
    if let Err(error) = serve_client(stream, hub) {
        eprintln!("waybar-data: subscriber disconnected: {error}");
    }
}

fn serve_client(stream: UnixStream, hub: Arc<Hub>) -> Result<(), String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .and_then(|()| stream.set_write_timeout(Some(Duration::from_secs(5))))
        .map_err(|error| error.to_string())?;
    let mut reader = BufReader::new(stream).take(4097);
    let mut request_line = String::new();
    let read = reader
        .read_line(&mut request_line)
        .map_err(|error| error.to_string())?;
    if read == 0 || request_line.len() > 4096 {
        return Err("invalid or oversized subscription request".to_owned());
    }
    let request = Protocol::parse_request(request_line.trim_end())?;
    let module = request.module;
    let mut stream = reader.into_inner().into_inner();
    let (state, mut revision) = hub
        .current(&module)
        .ok_or_else(|| "module snapshot is missing".to_owned())?;
    write_snapshot(&mut stream, &state)?;
    if request.once {
        return Ok(());
    }
    loop {
        if let Some((state, next_revision)) =
            hub.wait_for_change(&module, revision, Duration::from_secs(5))
        {
            write_snapshot(&mut stream, &state)?;
            revision = next_revision;
        } else {
            stream.set_nonblocking(true).map_err(|e| e.to_string())?;
            let probe = stream.read(&mut [0]);
            stream.set_nonblocking(false).map_err(|e| e.to_string())?;
            match probe {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Ok(0) => return Ok(()),
                Ok(_) => return Err("unexpected subscription data".to_owned()),
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}

fn write_snapshot(stream: &mut UnixStream, state: &ModuleState) -> Result<(), String> {
    let encoded = state.json_line()?;
    stream
        .write_all(&encoded)
        .and_then(|()| stream.flush())
        .map_err(|error| error.to_string())
}

fn socket_path() -> Result<PathBuf, String> {
    let runtime =
        env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| "XDG_RUNTIME_DIR is not set".to_owned())?;
    let runtime_path = PathBuf::from(runtime);
    if !runtime_path.is_absolute() {
        return Err("XDG_RUNTIME_DIR must be an absolute path".to_owned());
    }
    Ok(runtime_path.join("waybar-data").join("collector.sock"))
}

fn prepare_socket_path(socket: &Path) -> Result<File, String> {
    let parent = socket
        .parent()
        .ok_or_else(|| "socket path has no parent directory".to_owned())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let directory = fs::symlink_metadata(parent).map_err(|error| error.to_string())?;
    let current_user = unsafe { geteuid() };
    if !directory.file_type().is_dir() || directory.uid() != current_user {
        return Err("runtime socket directory is not owned by this user".to_owned());
    }
    fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
        .map_err(|error| error.to_string())?;
    // Lock the directory inode across replacement of a stale socket.
    let lock = File::open(parent).map_err(|error| error.to_string())?;
    lock.try_lock()
        .map_err(|error| format!("cannot lock daemon directory: {error}"))?;
    match fs::symlink_metadata(socket) {
        Ok(metadata) if metadata.file_type().is_socket() && metadata.uid() == current_user => {
            match UnixStream::connect(socket) {
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {}
                Err(error) => return Err(error.to_string()),
                Ok(_) => return Err("daemon is already listening".to_owned()),
            }
            fs::remove_file(socket).map_err(|error| error.to_string())?;
        }
        Ok(_) => return Err("refusing to replace a non-owned socket path".to_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    Ok(lock)
}
