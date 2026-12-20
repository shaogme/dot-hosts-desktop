use crate::types::ProxySettings;
use app_safe_fs::{FsRoot, ObjectKind, PathExpectation, WalkOptions};
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fd::{AsRawFd, BorrowedFd},
    io::{fcntl_setfd, read, FdFlags},
    pipe::pipe,
};
use std::{
    fs::remove_dir_all,
    io::{Error, ErrorKind, Result},
    os::unix::process::CommandExt,
    process::{id, Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_PROXY_DIRECTORY: AtomicU64 = AtomicU64::new(0);

pub type ProxyError = Error;

pub struct BusProxy {
    child: Child,
    directory: String,
    socket_path: String,
}

impl BusProxy {
    pub fn start(
        settings: ProxySettings,
        runtime_directory: &str,
        owner: u32,
    ) -> Result<Option<Self>> {
        if settings.service_rules.is_empty() {
            return Ok(None);
        }
        let directory = Self::create_directory(runtime_directory, owner)?;
        let socket_path = format!("{directory}/bus");
        let (read_descriptor, write_descriptor) = match pipe() {
            Ok(descriptors) => descriptors,
            Err(error) => {
                let _ = remove_dir_all(directory);
                return Err(error.into());
            }
        };
        let mut command = Command::new(&settings.executable);
        command
            .arg(format!("--fd={}", write_descriptor.as_raw_fd()))
            .arg(&settings.bus_address)
            .arg(&socket_path)
            .arg("--filter")
            .args(&settings.service_rules)
            .env_clear()
            .stdin(Stdio::null());
        let raw_write_descriptor = write_descriptor.as_raw_fd();
        // The proxy readiness protocol needs the write end to survive exec; all other descriptors stay close-on-exec.
        unsafe {
            command.pre_exec(move || {
                fcntl_setfd(
                    BorrowedFd::borrow_raw(raw_write_descriptor),
                    FdFlags::empty(),
                )
                .map_err(Error::from)
            });
        }
        let child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = remove_dir_all(directory);
                return Err(error);
            }
        };
        drop(write_descriptor);
        let mut poll_descriptor = [PollFd::new(&read_descriptor, PollFlags::IN)];
        let ready = poll(
            &mut poll_descriptor,
            Some(&Timespec {
                tv_sec: i64::try_from(settings.timeout_millis / 1000).unwrap_or(i64::MAX),
                tv_nsec: i64::try_from((settings.timeout_millis % 1000) * 1_000_000)
                    .unwrap_or(i64::MAX),
            }),
        );
        let mut byte = [0_u8; 1];
        let ready_byte = match ready {
            Ok(count) if count > 0 => read(&read_descriptor, &mut byte).unwrap_or(0) > 0,
            Ok(_) | Err(_) => false,
        };
        if !ready_byte {
            let mut child = child;
            let _ = child.kill();
            let _ = child.wait();
            let _ = remove_dir_all(directory);
            return Err(Error::new(ErrorKind::TimedOut, "bus proxy unavailable"));
        }
        if let Err(error) = Self::validate_socket(&socket_path, owner) {
            let mut child = child;
            let _ = child.kill();
            let _ = child.wait();
            let _ = remove_dir_all(directory);
            return Err(error);
        }
        Ok(Some(Self {
            child,
            directory,
            socket_path,
        }))
    }

    pub fn socket_path(&self) -> &str {
        &self.socket_path
    }

    pub fn stop(mut self) -> Result<()> {
        self.stop_child()?;
        remove_dir_all(&self.directory)
    }

    fn create_directory(runtime_directory: &str, owner: u32) -> Result<String> {
        let runtime = FsRoot::open_absolute(runtime_directory, Some(owner))?;
        let attempt = NEXT_PROXY_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let name = format!(".managed-bus-{}-{attempt}", id());
        let directory = runtime.walk(
            &name,
            WalkOptions {
                allow_mount_crossing: false,
                create_missing_directories: true,
                require_directory: true,
                readable: true,
                expectation: PathExpectation {
                    owner: Some(owner),
                    mode: Some(0o700),
                },
            },
        )?;
        Ok(directory.display_path().to_owned())
    }

    fn validate_socket(socket_path: &str, owner: u32) -> Result<()> {
        let parent_end = socket_path.rfind('/').ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidInput,
                "proxy socket path must be absolute",
            )
        })?;
        let parent_path = &socket_path[..parent_end];
        let socket_name = &socket_path[parent_end + 1..];
        let parent = FsRoot::open_absolute(parent_path, Some(owner))?;
        let socket = parent.walk(
            socket_name,
            WalkOptions {
                allow_mount_crossing: true,
                create_missing_directories: false,
                require_directory: false,
                readable: false,
                expectation: PathExpectation {
                    owner: Some(owner),
                    mode: None,
                },
            },
        )?;
        if socket.kind() != &ObjectKind::Socket {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "invalid bus proxy socket",
            ));
        }
        Ok(())
    }

    fn stop_child(&mut self) -> Result<()> {
        if self.child.try_wait()?.is_none() {
            self.child.kill()?;
        }
        self.child.wait().map(|_| ())
    }
}

impl Drop for BusProxy {
    fn drop(&mut self) {
        let _ = self.stop_child();
        let _ = remove_dir_all(&self.directory);
    }
}
