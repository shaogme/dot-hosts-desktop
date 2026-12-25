use app_instance_protocol::{types::FileChooserInvocation, FileChooserTransport};
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fd::{BorrowedFd, OwnedFd},
    fs::{open, Mode, OFlags},
    io::{dup, read, Errno},
    process::{ioctl_tiocsctty, kill_process_group, setsid, Pid, Signal},
    pty::{grantpt, openpt, ptsname, unlockpt, OpenptFlags},
};
use std::{
    env, fs,
    io::{Error, ErrorKind, Result},
    os::unix::net::UnixStream,
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Child, Command, ExitStatus, Stdio},
};
use tracing::warn;

pub(super) struct FileChooserRunner;

impl FileChooserRunner {
    pub(super) fn serve(
        connection: UnixStream,
        session_id: &str,
        allowed_roots: &[String],
    ) -> Result<()> {
        // The host-side client crosses a user namespace, where SO_PEERCRED can be unmappable.
        // The session directory and endpoint are owner-only, so other UIDs cannot connect.
        let request = FileChooserTransport::receive_invocation(&connection).map_err(|error| {
            Error::other(format!("receive FileChooser invocation failed: {error}"))
        })?;
        if !Self::request_matches_session(&request, session_id, allowed_roots) {
            let _ = FileChooserTransport::send_terminal(&connection, None);
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "FileChooser request does not match the active session",
            ));
        }
        let (mut child, terminal) = Self::spawn_yazi(&request)?;
        FileChooserTransport::send_terminal(&connection, Some(&terminal)).map_err(|error| {
            Error::other(format!("send FileChooser PTY descriptor failed: {error}"))
        })?;
        drop(terminal);
        let status = Self::wait_for_child(&mut child, &connection)?;
        Self::complete_directory_selection(&request, status.success())?;
        FileChooserTransport::send_exit_status(&connection, Self::exit_code(status))
            .map_err(|error| Error::other(format!("send FileChooser exit status failed: {error}")))
    }

    fn request_matches_session(
        request: &FileChooserInvocation,
        session_id: &str,
        allowed_roots: &[String],
    ) -> bool {
        let Ok(app_id) = env::var("MANAGED_APP_ID") else {
            return false;
        };
        let Ok(entry) = env::var("MANAGED_APP_ENTRY") else {
            return false;
        };
        let Ok(active_session) = env::var("MANAGED_APP_SESSION_ID") else {
            return false;
        };
        let Ok(home) = env::var("HOME") else {
            return false;
        };
        let result_prefix = format!("{home}/.local/state/managed-app-filechooser/");
        request.app_id == app_id
            && request.entry == entry
            && request.session_id == session_id
            && active_session == session_id
            && request.path.starts_with('/')
            && allowed_roots
                .iter()
                .any(|root| Self::within_root(root, &request.path))
            && request.result.starts_with(&result_prefix)
            && request.result[result_prefix.len()..] == request.request_id
    }

    fn within_root(root: &str, path: &str) -> bool {
        path == root || path.starts_with(&format!("{}/", root.trim_end_matches('/')))
    }

    fn spawn_yazi(request: &FileChooserInvocation) -> Result<(Child, OwnedFd)> {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)
            .map_err(|error| Error::other(format!("open PTY master failed: {error}")))?;
        grantpt(&master)
            .map_err(|error| Error::other(format!("grant PTY master failed: {error}")))?;
        unlockpt(&master)
            .map_err(|error| Error::other(format!("unlock PTY master failed: {error}")))?;
        let device = ptsname(&master, Vec::new())
            .map_err(|error| Error::other(format!("resolve PTY slave failed: {error}")))?;
        let slave = open(
            device.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| Error::other(format!("open PTY slave failed: {error}")))?;
        let mut command = Command::new("/run/app-bin/yazi");
        command
            .arg(format!("--chooser-file={}", request.result))
            .env("MANAGED_FILECHOOSER_MODE", &request.mode)
            .env(
                "MANAGED_FILECHOOSER_MULTIPLE",
                if request.multiple { "1" } else { "0" },
            );
        if request.mode == "directory" {
            command.arg(format!("--cwd-file={}.cwd", request.result));
        }
        command
            .arg(&request.path)
            .stdin(Stdio::from(dup(&slave)?))
            .stdout(Stdio::from(dup(&slave)?))
            .stderr(Stdio::from(dup(&slave)?));
        unsafe {
            command.pre_exec(|| {
                setsid().map_err(|error| {
                    Error::other(format!("create Yazi session failed: {error}"))
                })?;
                ioctl_tiocsctty(BorrowedFd::borrow_raw(0))
                    .map_err(|error| Error::other(format!("attach Yazi PTY failed: {error}")))
            });
        }
        let child = command
            .spawn()
            .map_err(|error| Error::other(format!("start Yazi chooser failed: {error}")))?;
        Ok((child, master))
    }

    fn wait_for_child(child: &mut Child, connection: &UnixStream) -> Result<ExitStatus> {
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            let mut descriptors = [PollFd::new(
                connection,
                PollFlags::IN | PollFlags::HUP | PollFlags::ERR,
            )];
            let timeout = Timespec {
                tv_sec: 0,
                tv_nsec: 50_000_000,
            };
            match poll(&mut descriptors, Some(&timeout)) {
                Ok(0) => {}
                Ok(_) => {
                    let flags = descriptors[0].revents();
                    if flags.intersects(PollFlags::HUP | PollFlags::ERR)
                        || flags.contains(PollFlags::IN)
                    {
                        let mut unexpected = [0_u8; 1];
                        let received = read(connection, &mut unexpected)?;
                        if received == 0 || flags.intersects(PollFlags::HUP | PollFlags::ERR) {
                            Self::terminate_child(child);
                            return child.wait();
                        }
                        warn!(message = "FileChooser client sent data after its request");
                        Self::terminate_child(child);
                        return child.wait();
                    }
                }
                Err(error) if error == Errno::INTR => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn terminate_child(child: &Child) {
        if let Some(group) = Pid::from_raw(child.id() as i32) {
            let _ = kill_process_group(group, Signal::TERM);
        }
    }

    fn complete_directory_selection(
        request: &FileChooserInvocation,
        successful: bool,
    ) -> Result<()> {
        if request.mode != "directory" {
            return Ok(());
        }
        let cwd_file = format!("{}.cwd", request.result);
        if successful && fs::metadata(&request.result).is_ok_and(|metadata| metadata.len() == 0) {
            if let Ok(contents) = fs::read(&cwd_file) {
                if !contents.is_empty() {
                    fs::write(&request.result, contents)?;
                }
            }
        }
        match fs::remove_file(cwd_file) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn exit_code(status: ExitStatus) -> i32 {
        status
            .code()
            .unwrap_or_else(|| -status.signal().unwrap_or(1))
    }
}
