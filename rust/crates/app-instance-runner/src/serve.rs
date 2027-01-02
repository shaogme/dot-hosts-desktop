use crate::{file_chooser::FileChooserRunner, RunnerArguments, RunnerTiming};
use app_instance_protocol::{
    types::{Acknowledgement, BridgeMessage},
    BridgeFrameReader, FileChooserTransport, FrameCodec, InstanceTransport, LocalListener,
    LocalSocket, ProtocolError, TransportError,
};
use app_safe_fs::FsRoot;
use rustix::process::{getuid, setsid};
use std::{
    env,
    io::Error,
    os::unix::process::CommandExt,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread::{self, sleep, JoinHandle},
    time::{Duration, Instant},
};
use thiserror::Error;
use tracing::{debug, info, warn};

#[derive(Debug, Error)]
pub enum RunnerError {
    #[error("instance runner socket failed: {0}")]
    Socket(String),
    #[error("instance runner protocol failed: {0}")]
    Protocol(#[from] TransportError),
    #[error("instance runner protocol failed: {0}")]
    Frame(#[from] ProtocolError),
    #[error("instance runner command is empty")]
    EmptyCommand,
    #[error("instance runner process failed: {0}")]
    Process(String),
}

pub struct Runner;

impl Runner {
    pub fn serve(
        arguments: RunnerArguments,
        timing: RunnerTiming,
    ) -> Result<ExitStatus, RunnerError> {
        if arguments.command.is_empty() || arguments.command[0].as_os_str().is_empty() {
            return Err(RunnerError::EmptyCommand);
        }
        let mut bridge = arguments
            .bridge_socket_path
            .as_deref()
            .map(LocalSocket::connect)
            .transpose()
            .map_err(|error| RunnerError::Socket(error.to_string()))?;
        if let Some(bridge) = bridge.as_ref() {
            info!(message = "instance bridge connected");
            LocalSocket::set_read_timeout(bridge, timing.request_poll_interval)
                .map_err(|error| RunnerError::Socket(error.to_string()))?;
            LocalSocket::set_write_timeout(bridge, Duration::from_secs(100))
                .map_err(|error| RunnerError::Socket(error.to_string()))?;
        }
        let chooser_listener = Self::chooser_listener(&arguments)?;
        let chooser_session_id = arguments.chooser_session_id.clone();
        let chooser_roots = arguments.chooser_roots.clone();
        let active_choosers = Arc::new(AtomicUsize::new(0));
        let mut chooser_workers: Vec<JoinHandle<()>> = Vec::new();
        let mut application = Self::spawn_primary(&arguments)?;
        info!(
            process_id = application.id(),
            message = "primary application started"
        );
        let mut forwarded = Vec::new();
        let mut application_status = None;
        let ready_at = Instant::now() + timing.startup_grace_period;
        let mut frame_reader = BridgeFrameReader::default();
        let mut bridge_open = bridge.is_some();
        loop {
            if application_status.is_none() {
                application_status = application.try_wait().map_err(Self::process_error)?;
            }
            Self::reap_forwarded(&mut forwarded)?;
            if bridge_open && (application_status.is_some() || Instant::now() >= ready_at) {
                match frame_reader.try_receive(bridge.as_mut().expect("open bridge")) {
                    Ok(Some(message)) => {
                        let response = Self::spawn_forwarded(message, &mut forwarded);
                        let acknowledgement = if response.is_ok() {
                            info!(
                                active_forwarded_processes = forwarded.len(),
                                message = "forwarded request accepted"
                            );
                            Acknowledgement::Accepted
                        } else {
                            warn!(message = "forwarded request rejected");
                            Acknowledgement::Rejected
                        };
                        let _ = InstanceTransport::send_acknowledgement(
                            bridge.as_ref().expect("open bridge"),
                            acknowledgement,
                        );
                    }
                    Ok(None) => {}
                    Err(TransportError::Protocol(
                        ProtocolError::PayloadTooLarge | ProtocolError::InvalidFrame,
                    ))
                    | Err(TransportError::Closed) => {
                        warn!(message = "instance bridge closed");
                        let _ = InstanceTransport::send_acknowledgement(
                            bridge.as_ref().expect("open bridge"),
                            Acknowledgement::Rejected,
                        );
                        bridge_open = false;
                    }
                    Err(TransportError::Protocol(_)) => {
                        warn!(message = "instance request protocol rejected");
                        let _ = InstanceTransport::send_acknowledgement(
                            bridge.as_ref().expect("open bridge"),
                            Acknowledgement::Rejected,
                        );
                    }
                    Err(TransportError::Io(_))
                    | Err(TransportError::TruncatedDescriptors)
                    | Err(TransportError::UnsupportedAncillaryMessage) => {
                        warn!(message = "instance bridge transport failed");
                        let _ = InstanceTransport::send_acknowledgement(
                            bridge.as_ref().expect("open bridge"),
                            Acknowledgement::Rejected,
                        );
                        bridge_open = false;
                    }
                }
            }
            if application_status.is_none() {
                if let Some(listener) = &chooser_listener {
                    if let Some(connection) = listener
                        .accept()
                        .map_err(|error| RunnerError::Socket(error.to_string()))?
                    {
                        if active_choosers.load(Ordering::Acquire) >= 16 {
                            let _ = FileChooserTransport::send_completion(&connection, -1);
                        } else {
                            active_choosers.fetch_add(1, Ordering::AcqRel);
                            let active = Arc::clone(&active_choosers);
                            let session_id = chooser_session_id
                                .clone()
                                .expect("listener requires a chooser session");
                            let roots = chooser_roots.clone();
                            chooser_workers.push(thread::spawn(move || {
                                if let Err(error) =
                                    FileChooserRunner::serve(connection, &session_id, &roots)
                                {
                                    warn!(
                                        error = %error,
                                        message = "active FileChooser request failed"
                                    );
                                }
                                active.fetch_sub(1, Ordering::AcqRel);
                            }));
                        }
                    }
                }
            }
            chooser_workers.retain(|worker| !worker.is_finished());
            if let Some(status) = application_status
                .filter(|_| forwarded.is_empty() && active_choosers.load(Ordering::Acquire) == 0)
            {
                info!(
                    process_id = application.id(),
                    exit_code = status.code(),
                    message = "primary application exited"
                );
                for worker in chooser_workers {
                    let _ = worker.join();
                }
                return Ok(status);
            }
            sleep(timing.child_wait_interval);
        }
    }

    fn chooser_listener(arguments: &RunnerArguments) -> Result<Option<LocalListener>, RunnerError> {
        let Some(socket_path) = &arguments.chooser_socket_path else {
            return Ok(None);
        };
        let session_id = arguments
            .chooser_session_id
            .as_ref()
            .ok_or_else(|| RunnerError::Socket("FileChooser session ID is missing".to_owned()))?;
        let active_session = env::var("MANAGED_APP_SESSION_ID")
            .map_err(|_| RunnerError::Socket("active FileChooser session is missing".to_owned()))?;
        if session_id != &active_session || arguments.chooser_roots.is_empty() {
            return Err(RunnerError::Socket(
                "FileChooser session does not match the sandbox environment".to_owned(),
            ));
        }
        let (directory_path, name) = socket_path
            .rsplit_once('/')
            .ok_or_else(|| RunnerError::Socket("invalid FileChooser endpoint path".to_owned()))?;
        let directory = FsRoot::open_absolute(directory_path, Some(getuid().as_raw()))
            .map_err(|error| RunnerError::Socket(error.to_string()))?;
        let listener = LocalListener::bind_at(
            directory.descriptor(),
            directory_path,
            name,
            getuid().as_raw(),
        )
        .map_err(|error| RunnerError::Socket(error.to_string()))?;
        Ok(Some(listener))
    }

    fn spawn_primary(arguments: &RunnerArguments) -> Result<Child, RunnerError> {
        let mut command = Command::new(&arguments.command[0]);
        command
            .args(&arguments.command[1..])
            .args(&arguments.initial_arguments);
        command.spawn().map_err(Self::process_error)
    }

    fn spawn_forwarded(
        message: BridgeMessage,
        children: &mut Vec<Child>,
    ) -> Result<(), RunnerError> {
        let decoded = FrameCodec::decode_bridge_arguments(&message.invocation)?;
        let Some(program) = decoded.command.first() else {
            return Err(RunnerError::EmptyCommand);
        };
        if program.as_os_str().is_empty() {
            return Err(RunnerError::EmptyCommand);
        }
        let mut command = Command::new(program);
        command
            .args(&decoded.command[1..])
            .args(decoded.arguments)
            .stdin(Stdio::null());
        if decoded.capture_output {
            let mut output_descriptors = message.output_descriptors.into_iter();
            let stdout = output_descriptors.next().ok_or_else(|| {
                RunnerError::Process("forwarded stdout descriptor is missing".to_owned())
            })?;
            let stderr = output_descriptors.next().ok_or_else(|| {
                RunnerError::Process("forwarded stderr descriptor is missing".to_owned())
            })?;
            if output_descriptors.next().is_some() {
                return Err(RunnerError::Process(
                    "too many forwarded output descriptors".to_owned(),
                ));
            }
            command
                .stdout(Stdio::from(stdout))
                .stderr(Stdio::from(stderr));
        } else {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
        // SAFETY: the hook runs after fork and calls only the async-signal-safe setsid syscall.
        unsafe {
            command.pre_exec(|| setsid().map(|_| ()).map_err(Error::from));
        }
        children.push(command.spawn().map_err(Self::process_error)?);
        Ok(())
    }

    fn reap_forwarded(children: &mut Vec<Child>) -> Result<(), RunnerError> {
        let mut index = 0;
        while index < children.len() {
            let process_id = children[index].id();
            let status = children[index].try_wait().map_err(Self::process_error)?;
            if let Some(status) = status {
                debug!(
                    process_id,
                    exit_code = status.code(),
                    message = "forwarded process exited"
                );
                drop(children.remove(index));
            } else {
                index += 1;
            }
        }
        Ok(())
    }

    fn process_error(error: impl ToString) -> RunnerError {
        RunnerError::Process(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::Runner;
    use crate::{RunnerArguments, RunnerTiming};
    use app_instance_protocol::{
        types::Acknowledgement, FrameCodec, InstanceTransport, LocalListener,
    };
    use std::{
        env,
        fs::{self, File},
        os::fd::OwnedFd,
        os::unix::fs::MetadataExt,
        process::{self, ExitStatus},
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    struct SocketDirectory {
        path: String,
        descriptor: OwnedFd,
        owner: u32,
    }

    fn socket_directory() -> SocketDirectory {
        let directory = env::temp_dir().join(format!(
            "app-instance-runner-{}-{}",
            process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("fixture clock")
                .as_nanos()
        ));
        fs::create_dir(&directory).expect("create socket directory");
        let owner = fs::metadata(&directory)
            .expect("socket directory metadata")
            .uid();
        SocketDirectory {
            path: directory.to_string_lossy().into_owned(),
            descriptor: OwnedFd::from(File::open(&directory).expect("open socket directory")),
            owner,
        }
    }

    #[test]
    fn forwards_commands_and_waits_for_primary_and_forwarded_children() {
        let directory = socket_directory();
        let listener = LocalListener::bind_at(
            &directory.descriptor,
            &directory.path,
            "bridge.sock",
            directory.owner,
        )
        .expect("bind host bridge");
        let socket_path = format!("{}/bridge.sock", directory.path);
        let host = thread::spawn(move || {
            let bridge = loop {
                if let Some(bridge) = listener.accept().expect("accept runner") {
                    break bridge;
                }
            };
            let invocation = FrameCodec::encode_arguments(
                &["sh".into(), "-c".into()],
                &["sleep 0.2".into()],
                Vec::new(),
            )
            .expect("forward invocation");
            let bridge_invocation = FrameCodec::to_bridge(&invocation).expect("bridge request");
            InstanceTransport::send_bridge(&bridge, &bridge_invocation, &[])
                .expect("send bridge request");
            assert_eq!(
                InstanceTransport::receive_acknowledgement(&bridge)
                    .expect("read bridge acknowledgement"),
                Acknowledgement::Accepted
            );
        });
        let status = Runner::serve(
            RunnerArguments {
                bridge_socket_path: Some(socket_path),
                chooser_session_id: None,
                chooser_socket_path: None,
                chooser_roots: Vec::new(),
                command: vec!["sh".into(), "-c".into()],
                initial_arguments: vec!["sleep 0.1; exit 7".into()],
            },
            RunnerTiming {
                startup_grace_period: Duration::ZERO,
                request_poll_interval: Duration::from_millis(20),
                child_wait_interval: Duration::from_millis(10),
            },
        )
        .expect("run primary instance");
        host.join().expect("host thread");
        assert_eq!(status.code(), Some(7));
        fs::remove_dir_all(directory.path).expect("remove socket directory");
    }

    #[test]
    fn primary_application_exit_status_is_preserved() {
        let directory = socket_directory();
        let listener = LocalListener::bind_at(
            &directory.descriptor,
            &directory.path,
            "bridge.sock",
            directory.owner,
        )
        .expect("bind host bridge");
        let socket_path = format!("{}/bridge.sock", directory.path);
        let host = thread::spawn(move || {
            let _bridge = loop {
                if let Some(bridge) = listener.accept().expect("accept runner") {
                    break bridge;
                }
                thread::sleep(Duration::from_millis(1));
            };
        });
        let status: ExitStatus = Runner::serve(
            RunnerArguments {
                bridge_socket_path: Some(socket_path),
                chooser_session_id: None,
                chooser_socket_path: None,
                chooser_roots: Vec::new(),
                command: vec!["sh".into(), "-c".into()],
                initial_arguments: vec!["exit 9".into()],
            },
            RunnerTiming {
                startup_grace_period: Duration::from_millis(10),
                request_poll_interval: Duration::from_millis(10),
                child_wait_interval: Duration::from_millis(10),
            },
        )
        .expect("run primary application");
        host.join().expect("host thread");
        assert_eq!(status.code(), Some(9));
        fs::remove_dir_all(directory.path).expect("remove socket directory");
    }
}
