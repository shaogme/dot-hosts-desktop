use app_instance_protocol::{types::FileChooserInvocation, FileChooserTransport};
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    io::Errno,
    process::{kill_process_group, setsid, Pid, Signal},
};
use std::{
    env, fs,
    io::{Error, ErrorKind, Result},
    os::unix::net::UnixStream,
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Child, Command, ExitStatus, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

const LAUNCHER_PATH: &str = "/run/app-bin/managed-filechooser-launcher";
const TERMINATION_GRACE_PERIOD: Duration = Duration::from_millis(500);

pub(super) struct FileChooserSession {
    pub(super) app_id: String,
    pub(super) entry: String,
    pub(super) session_id: String,
    pub(super) home: String,
}

pub(super) struct FileChooserRunner;

impl FileChooserRunner {
    pub(super) fn serve(
        connection: UnixStream,
        session_id: &str,
        allowed_roots: &[String],
    ) -> Result<()> {
        let request = FileChooserTransport::receive_invocation(&connection).map_err(|error| {
            Error::other(format!("receive FileChooser invocation failed: {error}"))
        })?;
        let session = Self::active_session(session_id)?;
        if !Self::request_matches_session(&request, &session, allowed_roots) {
            let _ = FileChooserTransport::send_completion(&connection, -1);
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "FileChooser request does not match the active session",
            ));
        }
        let mut child = Self::spawn_launcher_at(&request, LAUNCHER_PATH)?;
        let status = match Self::wait_for_child(&mut child, &connection) {
            Ok(status) => status,
            Err(error) => {
                Self::terminate_process_group(&mut child);
                return Err(error);
            }
        };
        Self::complete_directory_selection(&request, status.success())?;
        FileChooserTransport::send_completion(&connection, Self::exit_code(status))
            .map_err(|error| Error::other(format!("send FileChooser completion failed: {error}")))
    }

    fn active_session(session_id: &str) -> Result<FileChooserSession> {
        let app_id = env::var("MANAGED_APP_ID")
            .map_err(|_| Error::new(ErrorKind::PermissionDenied, "active app ID is missing"))?;
        let entry = env::var("MANAGED_APP_ENTRY")
            .map_err(|_| Error::new(ErrorKind::PermissionDenied, "active app entry is missing"))?;
        let active_session = env::var("MANAGED_APP_SESSION_ID").map_err(|_| {
            Error::new(
                ErrorKind::PermissionDenied,
                "active FileChooser session is missing",
            )
        })?;
        if active_session != session_id {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "FileChooser session does not match the sandbox environment",
            ));
        }
        let home = env::var("HOME")
            .map_err(|_| Error::new(ErrorKind::PermissionDenied, "sandbox HOME is missing"))?;
        Ok(FileChooserSession {
            app_id,
            entry,
            session_id: active_session,
            home,
        })
    }

    fn request_matches_session(
        request: &FileChooserInvocation,
        session: &FileChooserSession,
        allowed_roots: &[String],
    ) -> bool {
        let result_prefix = format!("{}/.local/state/managed-app-filechooser/", session.home);
        request.app_id == session.app_id
            && request.entry == session.entry
            && request.session_id == session.session_id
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

    fn spawn_launcher_at(request: &FileChooserInvocation, launcher_path: &str) -> Result<Child> {
        let mut command = Command::new(launcher_path);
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
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // The terminal launcher and its Yazi child share a process group so cancellation stops both.
        unsafe {
            command.pre_exec(|| setsid().map(|_| ()).map_err(Error::from));
        }
        command
            .spawn()
            .map_err(|error| Error::other(format!("start FileChooser launcher failed: {error}")))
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
                    if flags.intersects(PollFlags::HUP | PollFlags::ERR) {
                        return Err(Error::new(
                            ErrorKind::Interrupted,
                            "FileChooser dispatcher disconnected",
                        ));
                    }
                    if flags.contains(PollFlags::IN) {
                        return Err(Error::new(
                            ErrorKind::InvalidData,
                            "FileChooser dispatcher sent data after its invocation",
                        ));
                    }
                }
                Err(error) if error == Errno::INTR => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn terminate_process_group(child: &mut Child) {
        let Some(group) = Pid::from_raw(child.id() as i32) else {
            let _ = child.kill();
            let _ = child.wait();
            return;
        };
        let _ = kill_process_group(group, Signal::TERM);
        let deadline = Instant::now() + TERMINATION_GRACE_PERIOD;
        while Instant::now() < deadline {
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            sleep(Duration::from_millis(10));
        }
        let _ = kill_process_group(group, Signal::KILL);
        let _ = child.wait();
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

#[cfg(test)]
mod tests {
    use super::{FileChooserRunner, FileChooserSession};
    use app_instance_protocol::types::{FileChooserInvocation, PROTOCOL_VERSION};
    use rustix::process::setsid;
    use std::{
        env, io::Error, os::unix::net::UnixStream, os::unix::process::CommandExt, process::Command,
    };

    fn invocation() -> FileChooserInvocation {
        FileChooserInvocation {
            version: PROTOCOL_VERSION,
            app_id: "demo".to_owned(),
            entry: "app".to_owned(),
            session_id: "0123456789abcdef0123456789abcdef".to_owned(),
            request_id: "fedcba9876543210fedcba9876543210".to_owned(),
            mode: "open".to_owned(),
            multiple: false,
            path: "/home/app/Documents".to_owned(),
            result:
                "/home/app/.local/state/managed-app-filechooser/fedcba9876543210fedcba9876543210"
                    .to_owned(),
        }
    }

    fn session() -> FileChooserSession {
        FileChooserSession {
            app_id: "demo".to_owned(),
            entry: "app".to_owned(),
            session_id: "0123456789abcdef0123456789abcdef".to_owned(),
            home: "/home/app".to_owned(),
        }
    }

    #[test]
    fn accepts_only_the_bound_session_and_allowed_initial_path() {
        let request = invocation();
        let active_session = session();
        assert!(FileChooserRunner::request_matches_session(
            &request,
            &active_session,
            &["/home/app".to_owned(), "/grants/input".to_owned()],
        ));

        let mut wrong_identity = request.clone();
        wrong_identity.app_id = "other".to_owned();
        assert!(!FileChooserRunner::request_matches_session(
            &wrong_identity,
            &active_session,
            &["/home/app".to_owned()],
        ));
        assert!(!FileChooserRunner::request_matches_session(
            &request,
            &active_session,
            &["/home/app/Documents/private".to_owned()],
        ));
    }

    #[test]
    fn reports_the_launcher_failure_status() {
        let (runner, dispatcher) = UnixStream::pair().expect("create chooser socket pair");
        let test_executable = env::current_exe().expect("locate the current test executable");
        let mut child = FileChooserRunner::spawn_launcher_at(
            &invocation(),
            test_executable
                .to_str()
                .expect("test executable path is UTF-8"),
        )
        .expect("spawn failing launcher");
        drop(dispatcher);
        let status = child.wait().expect("wait for failing launcher");
        assert!(
            !status.success(),
            "test executable unexpectedly acted as a launcher"
        );
        drop(runner);
    }

    #[test]
    fn stops_the_launcher_process_group_when_the_dispatcher_disconnects() {
        let (runner, dispatcher) = UnixStream::pair().expect("create chooser socket pair");
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg("trap '' TERM; sleep 30");
        unsafe {
            command.pre_exec(|| setsid().map(|_| ()).map_err(Error::from));
        }
        let mut child = command.spawn().expect("spawn blocking launcher");
        drop(dispatcher);

        assert!(FileChooserRunner::wait_for_child(&mut child, &runner).is_err());
        FileChooserRunner::terminate_process_group(&mut child);
        assert!(child.try_wait().expect("inspect launcher status").is_some());
    }
}
