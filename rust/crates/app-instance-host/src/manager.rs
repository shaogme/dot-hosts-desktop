use crate::{gc_roots::GcRootGuard, inbox::ImportInbox, ClaimRequest, HostLimits, InstancePaths};
use app_instance_protocol::{
    types::{Acknowledgement, Invocation},
    FrameCodec, InstanceTransport, LocalListener, LocalSocket, ProtocolError, TransportError,
};
use app_plan::{Nullable, PhasePlan};
use app_safe_fs::{FsRoot, PathExpectation, WalkOptions};
use rustix::{
    fd::OwnedFd,
    fs::{flock, fstat, openat, FileType, FlockOperation, Mode, OFlags},
    io::{dup, Errno},
    process::getuid,
};
use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    io,
    os::unix::{ffi::OsStrExt, net::UnixStream},
    path::Path,
    process::{Child, ExitStatus},
    thread::sleep,
    time::{Duration, Instant},
};
use thiserror::Error;
use tracing::{debug, info, warn};

const FORWARD_CONNECT_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Error)]
pub enum HostError {
    #[error("singleton setup failed: {0}")]
    Io(String),
    #[error("singleton protocol failed: {0}")]
    Protocol(#[from] TransportError),
    #[error("singleton protocol failed: {0}")]
    Frame(#[from] ProtocolError),
    #[error("singleton manifest has no instance configuration")]
    MissingInstance,
    #[error("singleton command is not in the manifest allowlist")]
    CommandNotAllowed,
    #[error("singleton imports are unavailable for this app")]
    ImportsUnavailable,
    #[error("singleton inbox path is not registered by the request")]
    UnregisteredImportPath,
    #[error("singleton lock did not become available before the timeout")]
    LockTimeout,
    #[error("existing application instance rejected the request")]
    RequestRejected,
}

struct PendingRequest {
    connection: UnixStream,
    invocation: Invocation,
    import_descriptors: Vec<OwnedFd>,
    output_descriptors: Vec<OwnedFd>,
}

struct InstanceSetup {
    phase: PhasePlan,
    paths: InstancePaths,
    wrapper_root: String,
    owner: u32,
    directory: OwnedFd,
    lock: OwnedFd,
    limits: HostLimits,
    initial_import_names: Vec<String>,
    initial_descriptors: Vec<OwnedFd>,
}

pub struct InstanceManager {
    phase: PhasePlan,
    paths: InstancePaths,
    owner: u32,
    request_listener: LocalListener,
    bridge_listener: LocalListener,
    bridge_descriptor: OwnedFd,
    inbox: Option<ImportInbox>,
    bridge: Option<UnixStream>,
    pending: VecDeque<PendingRequest>,
    limits: HostLimits,
    gc_roots: Option<GcRootGuard>,
    _lock: OwnedFd,
}

pub enum ClaimOutcome {
    Forwarded,
    Primary { manager: Box<InstanceManager> },
}

impl InstanceManager {
    pub fn claim(request: ClaimRequest) -> Result<ClaimOutcome, HostError> {
        debug!(
            command_elements = request.command.len(),
            argument_count = request.arguments.len(),
            import_count = request.import_names.len(),
            message = "claiming singleton instance"
        );
        if request.user_id != getuid().as_raw() {
            return Err(HostError::Io(
                "singleton user ID does not match the current account".to_owned(),
            ));
        }
        let instance = match &request.phase.instance {
            Nullable::Value(instance) => instance,
            Nullable::Null(()) => return Err(HostError::MissingInstance),
        };
        if !Self::command_is_allowed(instance.commands.as_slice(), &request.command) {
            return Err(HostError::CommandNotAllowed);
        }
        let invocation = FrameCodec::encode_forwarded_arguments(
            &request.command,
            &request.arguments,
            request.import_names.clone(),
            !request.output_descriptors.is_empty(),
        )?;
        FrameCodec::validate_descriptor_count(
            &invocation,
            request.descriptors.len() + request.output_descriptors.len(),
        )?;
        Self::validate_import_paths(&request.arguments, &request.import_names)?;
        if !request.import_names.is_empty()
            && !request
                .phase
                .transfers
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|transfer| transfer == "import")
        {
            return Err(HostError::ImportsUnavailable);
        }
        let paths = Self::open_instance_paths(&request)?;
        let directory = FsRoot::open_absolute(&paths.instance_directory, Some(request.user_id))
            .map_err(Self::io_error)?;
        let directory_fd = dup(directory.descriptor()).map_err(Self::io_error)?;
        let lock = Self::open_lock(&directory_fd, request.user_id)?;
        let deadline = Instant::now() + request.limits.lock_timeout;
        loop {
            match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => {
                    let manager = Self::new(InstanceSetup {
                        phase: request.phase,
                        paths,
                        wrapper_root: request.wrapper_root,
                        owner: request.user_id,
                        directory: directory_fd,
                        lock,
                        limits: request.limits,
                        initial_import_names: request.import_names,
                        initial_descriptors: request.descriptors,
                    })?;
                    info!(message = "singleton primary instance claimed");
                    return Ok(ClaimOutcome::Primary {
                        manager: Box::new(manager),
                    });
                }
                Err(error) if error == Errno::AGAIN || error == Errno::WOULDBLOCK => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(HostError::LockTimeout);
                    }
                    if Self::try_forward(
                        &paths.request_socket_path,
                        &invocation,
                        &request.descriptors,
                        &request.output_descriptors,
                        remaining.min(FORWARD_CONNECT_TIMEOUT),
                    )? {
                        info!(message = "singleton request forwarded");
                        return Ok(ClaimOutcome::Forwarded);
                    }
                    if Instant::now() >= deadline {
                        return Err(HostError::LockTimeout);
                    }
                    sleep(
                        request
                            .limits
                            .bridge_poll_interval
                            .min(deadline.saturating_duration_since(Instant::now())),
                    );
                }
                Err(error) => return Err(Self::io_error(error)),
            }
        }
    }

    pub fn paths(&self) -> &InstancePaths {
        &self.paths
    }

    pub fn bridge_descriptor(&self) -> &OwnedFd {
        &self.bridge_descriptor
    }

    pub fn inbox_descriptor(&self) -> Option<&OwnedFd> {
        self.inbox.as_ref().map(ImportInbox::descriptor)
    }

    pub fn run(mut self, mut child: Child) -> Result<ExitStatus, HostError> {
        loop {
            if let Some(status) = child.try_wait().map_err(Self::io_error)? {
                self.reject_pending();
                return Ok(status);
            }
            self.accept_bridge()?;
            self.dispatch_pending();
            self.accept_requests()?;
            self.dispatch_pending();
            sleep(self.limits.bridge_poll_interval);
        }
    }

    fn new(setup: InstanceSetup) -> Result<Self, HostError> {
        let InstanceSetup {
            phase,
            paths,
            wrapper_root,
            owner,
            directory,
            lock,
            limits,
            initial_import_names,
            initial_descriptors,
        } = setup;
        let instance = match &phase.instance {
            Nullable::Value(instance) => instance,
            Nullable::Null(()) => return Err(HostError::MissingInstance),
        };
        let gc_roots = GcRootGuard::create(
            &instance.nix_store,
            &Path::new(&paths.instance_directory).join("gc-roots"),
            &instance.runtime_roots,
            &wrapper_root,
        )
        .map_err(Self::io_error)?;
        let request_listener = LocalListener::bind_at(
            &directory,
            &paths.instance_directory,
            "requests.sock",
            owner,
        )?;
        let bridge_listener =
            LocalListener::bind_at(&directory, &paths.instance_directory, "bridge.sock", owner)?;
        let bridge_descriptor = openat(
            &directory,
            "bridge.sock",
            OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .map_err(Self::io_error)?;
        let bridge_stat = fstat(&bridge_descriptor).map_err(Self::io_error)?;
        if FileType::from_raw_mode(bridge_stat.st_mode) != FileType::Socket
            || bridge_stat.st_uid != owner
        {
            return Err(HostError::Io("invalid singleton bridge socket".to_owned()));
        }
        let inbox = if phase
            .transfers
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|transfer| transfer == "import")
        {
            Some(ImportInbox::open(&paths.instance_directory, owner).map_err(Self::io_error)?)
        } else {
            None
        };
        if let Some(inbox) = &inbox {
            inbox
                .store(&initial_import_names, &initial_descriptors)
                .map_err(Self::io_error)?;
        } else if !initial_import_names.is_empty() || !initial_descriptors.is_empty() {
            return Err(HostError::ImportsUnavailable);
        }
        Ok(Self {
            phase,
            paths,
            owner,
            _lock: lock,
            request_listener,
            bridge_listener,
            bridge_descriptor,
            inbox,
            bridge: None,
            pending: VecDeque::new(),
            limits,
            gc_roots: Some(gc_roots),
        })
    }

    fn open_instance_paths(request: &ClaimRequest) -> Result<InstancePaths, HostError> {
        let instance = match &request.phase.instance {
            Nullable::Value(instance) => instance,
            Nullable::Null(()) => return Err(HostError::MissingInstance),
        };
        if instance.key.len() != 24
            || !instance
                .key
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(HostError::Io("invalid singleton key".to_owned()));
        }
        let runtime = FsRoot::open_absolute(&request.runtime_directory, Some(request.user_id))
            .map_err(Self::io_error)?;
        let runtime_stat = fstat(runtime.descriptor()).map_err(Self::io_error)?;
        if runtime_stat.st_mode & 0o077 != 0 {
            return Err(HostError::Io(
                "unsafe runtime directory permissions".to_owned(),
            ));
        }
        let relative = format!("managed-apps/{}", instance.key);
        let directory = runtime
            .walk(
                &relative,
                WalkOptions {
                    allow_mount_crossing: false,
                    create_missing_directories: true,
                    require_directory: true,
                    readable: true,
                    expectation: PathExpectation {
                        owner: Some(request.user_id),
                        mode: Some(0o700),
                    },
                },
            )
            .map_err(Self::io_error)?;
        let instance_directory = directory.display_path().to_owned();
        Ok(InstancePaths {
            runtime_directory: runtime.display_path().to_owned(),
            lock_path: format!("{instance_directory}/lock"),
            request_socket_path: format!("{instance_directory}/requests.sock"),
            bridge_socket_path: format!("{instance_directory}/bridge.sock"),
            inbox_path: if request
                .phase
                .transfers
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|transfer| transfer == "import")
            {
                Some(format!("{instance_directory}/imports"))
            } else {
                None
            },
            instance_directory,
        })
    }

    fn open_lock(directory: &OwnedFd, owner: u32) -> Result<OwnedFd, HostError> {
        let lock = openat(
            directory,
            "lock",
            OFlags::RDWR | OFlags::CREATE | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::from_raw_mode(0o600),
        )
        .map_err(Self::io_error)?;
        let stat = fstat(&lock).map_err(Self::io_error)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_uid != owner
            || stat.st_mode & 0o077 != 0
        {
            return Err(HostError::Io("invalid singleton lock file".to_owned()));
        }
        Ok(lock)
    }

    fn command_is_allowed(allowed: &[Vec<String>], command: &[OsString]) -> bool {
        allowed.iter().any(|candidate| {
            candidate.len() == command.len()
                && candidate
                    .iter()
                    .zip(command)
                    .all(|(expected, actual)| actual.as_os_str() == OsStr::new(expected))
        })
    }

    fn validate_import_paths(arguments: &[OsString], names: &[String]) -> Result<(), HostError> {
        let registered: Vec<Vec<u8>> = names
            .iter()
            .map(|name| format!("/tmp/app-import-inbox/{name}").into_bytes())
            .collect();
        for argument in arguments {
            let bytes = argument.as_bytes();
            if bytes.starts_with(b"/tmp/app-import-inbox/")
                && !registered.iter().any(|name| name == bytes)
            {
                return Err(HostError::UnregisteredImportPath);
            }
        }
        Ok(())
    }

    fn try_forward(
        request_path: &str,
        invocation: &Invocation,
        import_descriptors: &[OwnedFd],
        output_descriptors: &[OwnedFd],
        connect_timeout: Duration,
    ) -> Result<bool, HostError> {
        let stream = match LocalSocket::connect_with_timeout(request_path, connect_timeout) {
            Ok(stream) => stream,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(Self::io_error(error)),
        };
        LocalSocket::set_read_timeout(&stream, Duration::from_secs(100))?;
        LocalSocket::set_write_timeout(&stream, Duration::from_secs(100))?;
        InstanceTransport::send_request(
            &stream,
            invocation,
            import_descriptors,
            output_descriptors,
        )?;
        match InstanceTransport::receive_acknowledgement(&stream)? {
            Acknowledgement::Accepted => Ok(true),
            Acknowledgement::Rejected => Err(HostError::RequestRejected),
        }
    }

    fn accept_bridge(&mut self) -> Result<(), HostError> {
        if self.bridge.is_some() {
            return Ok(());
        }
        let Some(stream) = self.bridge_listener.accept()? else {
            return Ok(());
        };
        if !Self::peer_is_owner(&stream, self.owner)? {
            return Ok(());
        }
        LocalSocket::set_read_timeout(&stream, Duration::from_secs(100))?;
        LocalSocket::set_write_timeout(&stream, Duration::from_secs(100))?;
        self.bridge = Some(stream);
        Ok(())
    }

    fn accept_requests(&mut self) -> Result<(), HostError> {
        while let Some(stream) = self.request_listener.accept()? {
            LocalSocket::set_read_timeout(&stream, Duration::from_secs(100))?;
            LocalSocket::set_write_timeout(&stream, Duration::from_secs(100))?;
            if !Self::peer_is_owner(&stream, self.owner)? {
                let _ = InstanceTransport::send_acknowledgement(&stream, Acknowledgement::Rejected);
                continue;
            }
            let message = match InstanceTransport::receive_request(&stream) {
                Ok(request) => request,
                Err(_) => {
                    let _ =
                        InstanceTransport::send_acknowledgement(&stream, Acknowledgement::Rejected);
                    continue;
                }
            };
            let invocation = message.invocation;
            if Self::validate_invocation(&self.phase, &invocation).is_err() {
                let _ = InstanceTransport::send_acknowledgement(&stream, Acknowledgement::Rejected);
                continue;
            }
            if self.bridge.is_none() {
                if self.pending.len() >= self.limits.maximum_pending_requests {
                    let _ =
                        InstanceTransport::send_acknowledgement(&stream, Acknowledgement::Rejected);
                    continue;
                }
                self.pending.push_back(PendingRequest {
                    connection: stream,
                    invocation,
                    import_descriptors: message.import_descriptors,
                    output_descriptors: message.output_descriptors,
                });
            } else {
                self.dispatch(PendingRequest {
                    connection: stream,
                    invocation,
                    import_descriptors: message.import_descriptors,
                    output_descriptors: message.output_descriptors,
                });
            }
        }
        Ok(())
    }

    fn validate_invocation(phase: &PhasePlan, invocation: &Invocation) -> Result<(), HostError> {
        let instance = match &phase.instance {
            Nullable::Value(instance) => instance,
            Nullable::Null(()) => return Err(HostError::MissingInstance),
        };
        let decoded = FrameCodec::decode_arguments(invocation)?;
        if !Self::command_is_allowed(instance.commands.as_slice(), &decoded.command) {
            return Err(HostError::CommandNotAllowed);
        }
        Self::validate_import_paths(&decoded.arguments, &decoded.imports)?;
        if !decoded.imports.is_empty()
            && !phase
                .transfers
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|transfer| transfer == "import")
        {
            return Err(HostError::ImportsUnavailable);
        }
        Ok(())
    }

    fn peer_is_owner(stream: &UnixStream, owner: u32) -> Result<bool, HostError> {
        Ok(LocalSocket::peer_user_id(stream)? == owner)
    }

    fn dispatch(&mut self, request: PendingRequest) {
        let result = self.dispatch_request(&request);
        let acknowledgement = if result.is_ok() {
            debug!(message = "forwarded request acknowledged");
            Acknowledgement::Accepted
        } else {
            warn!(message = "forwarded request rejected at host boundary");
            Acknowledgement::Rejected
        };
        let _ = InstanceTransport::send_acknowledgement(&request.connection, acknowledgement);
    }

    fn dispatch_request(&mut self, request: &PendingRequest) -> Result<(), HostError> {
        if !request.invocation.imports.is_empty() {
            let inbox = self.inbox.as_ref().ok_or(HostError::ImportsUnavailable)?;
            inbox
                .store(&request.invocation.imports, &request.import_descriptors)
                .map_err(Self::io_error)?;
        }
        let bridge_invocation = FrameCodec::to_bridge(&request.invocation)?;
        let bridge = self.bridge.as_ref().ok_or(HostError::MissingInstance)?;
        InstanceTransport::send_bridge(bridge, &bridge_invocation, &request.output_descriptors)?;
        match InstanceTransport::receive_acknowledgement(bridge)? {
            Acknowledgement::Accepted => Ok(()),
            Acknowledgement::Rejected => Err(HostError::RequestRejected),
        }
    }

    fn dispatch_pending(&mut self) {
        while self.bridge.is_some() && !self.pending.is_empty() {
            let request = self
                .pending
                .pop_front()
                .expect("pending queue is not empty");
            self.dispatch(request);
        }
    }

    fn reject_pending(&mut self) {
        for request in self.pending.drain(..) {
            let _ = InstanceTransport::send_acknowledgement(
                &request.connection,
                Acknowledgement::Rejected,
            );
        }
    }

    fn io_error(error: impl ToString) -> HostError {
        HostError::Io(error.to_string())
    }
}

impl Drop for InstanceManager {
    fn drop(&mut self) {
        self.gc_roots.take();
    }
}

#[cfg(test)]
mod tests {
    use super::{ClaimOutcome, HostError, InstanceManager};
    use crate::{ClaimRequest, HostLimits};
    use app_instance_protocol::{
        types::Acknowledgement, BridgeFrameReader, InstanceTransport, LocalSocket,
    };
    use app_plan::{Nullable, PhasePlan};
    use app_safe_fs::FsRoot;
    use rustix::{
        fd::OwnedFd,
        fs::{flock, FlockOperation},
        process::getuid,
    };
    use serde_json::{from_value, json};
    use std::{
        env,
        fs::{self, File},
        io::{self, Write},
        os::unix::{fs::PermissionsExt, net::UnixStream},
        path::Path,
        process::{self, Command},
        sync::atomic::{AtomicUsize, Ordering},
        thread,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    static NEXT_RUNTIME_DIRECTORY: AtomicUsize = AtomicUsize::new(0);

    fn phase() -> PhasePlan {
        from_value(json!({
            "version": 11,
            "id": "fixture-app",
            "entry": "app",
            "domain": "fixture-app",
            "phase": "run",
            "capabilities": [],
            "descriptors": [],
            "namespaces": [],
            "mounts": [],
            "environment": {},
            "cwd": "/",
            "command": ["/usr/bin/echo"],
            "busProxy": null,
            "instance": {
                "runner": "/nix/store/runner/bin/app-instance-runner",
                "key": "111111111111111111111111",
                "commands": [["/usr/bin/echo"]],
                "activeKey": "/run/current-system/sw/share/managed-apps/fixture-app/app.key",
                "nixStore": "/nix/store/nix-store",
                "runtimeRoots": ["/nix/store/runtime-root"]
            },
            "transfers": ["import"]
        }))
        .expect("fixture phase")
    }

    fn runtime_directory() -> String {
        let directory = env::temp_dir().join(format!(
            "app-instance-host-{}-{}-{}-{}",
            getuid().as_raw(),
            process::id(),
            NEXT_RUNTIME_DIRECTORY.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("fixture clock")
                .as_nanos()
        ));
        fs::create_dir(&directory).expect("create runtime fixture");
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .expect("protect runtime fixture");
        directory.to_string_lossy().into_owned()
    }

    fn limits() -> HostLimits {
        HostLimits {
            maximum_pending_requests: 8,
            lock_timeout: Duration::from_secs(2),
            bridge_poll_interval: Duration::from_millis(5),
        }
    }

    fn claim_request(
        runtime_directory: String,
        mut phase: PhasePlan,
        arguments: Vec<String>,
        import_names: Vec<String>,
        descriptors: Vec<OwnedFd>,
    ) -> ClaimRequest {
        let nix_store = Path::new(&runtime_directory).join("nix-store");
        fs::write(
            &nix_store,
            "#!/bin/sh\n[ \"$1\" = --add-root ] && [ \"$3\" = --indirect ] && [ \"$4\" = --realise ] || exit 2\nln -s \"$5\" \"$2\"\n",
        )
        .expect("write Nix GC root fixture");
        fs::set_permissions(&nix_store, fs::Permissions::from_mode(0o700))
            .expect("make Nix GC root fixture executable");
        if let Nullable::Value(instance) = &mut phase.instance {
            instance.nix_store = nix_store.to_string_lossy().into_owned();
        }
        ClaimRequest {
            runtime_directory,
            phase,
            wrapper_root: "/nix/store/wrapper-root".to_owned(),
            command: vec!["/usr/bin/echo".into()],
            arguments: arguments.into_iter().map(Into::into).collect(),
            import_names,
            descriptors,
            output_descriptors: Vec::new(),
            user_id: getuid().as_raw(),
            limits: limits(),
        }
    }

    #[test]
    fn command_outside_manifest_allowlist_is_rejected() {
        let runtime = runtime_directory();
        let mut request =
            claim_request(runtime.clone(), phase(), Vec::new(), Vec::new(), Vec::new());
        request.command = vec!["/usr/bin/touch".into()];
        assert!(matches!(
            InstanceManager::claim(request),
            Err(HostError::CommandNotAllowed)
        ));
        fs::remove_dir_all(runtime).expect("remove runtime fixture");
    }

    #[test]
    fn copies_initial_imports_into_the_singleton_inbox() {
        let runtime = runtime_directory();
        let source_path = env::temp_dir().join(format!(
            "app-instance-initial-import-{}-{}",
            process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("fixture clock")
                .as_nanos()
        ));
        fs::write(&source_path, b"initial import bytes").expect("write initial import");
        let name = format!("import-{}.txt", "a".repeat(32));
        let request = claim_request(
            runtime.clone(),
            phase(),
            vec![format!("/tmp/app-import-inbox/{name}")],
            vec![name.clone()],
            vec![OwnedFd::from(
                File::open(&source_path).expect("open initial import"),
            )],
        );
        let manager = match InstanceManager::claim(request).expect("claim primary instance") {
            ClaimOutcome::Primary { manager } => manager,
            ClaimOutcome::Forwarded => panic!("first caller became a forwarder"),
        };
        let inbox = manager
            .paths()
            .inbox_path
            .as_ref()
            .expect("import-enabled singleton inbox");
        assert_eq!(
            fs::read(format!("{inbox}/{name}")).expect("read inbox import"),
            b"initial import bytes"
        );
        drop(manager);
        fs::remove_file(source_path).expect("remove initial import fixture");
        fs::remove_dir_all(runtime).expect("remove runtime fixture");
    }

    #[test]
    fn forwards_imported_file_through_the_bridge_and_waits_for_ack() {
        let runtime = runtime_directory();
        let initial = claim_request(runtime.clone(), phase(), Vec::new(), Vec::new(), Vec::new());
        let manager = match InstanceManager::claim(initial).expect("claim initial instance") {
            ClaimOutcome::Primary { manager } => manager,
            ClaimOutcome::Forwarded => panic!("first caller became a forwarder"),
        };
        let paths = manager.paths().clone();
        let child = Command::new("sleep")
            .arg("0.8")
            .spawn()
            .expect("spawn fixture process");
        let host = thread::spawn(move || manager.run(child).expect("run instance host"));

        let import_name = format!("import-{}.txt", "a".repeat(32));
        let source_path = env::temp_dir().join(format!("app-instance-import-{}", process::id()));
        let mut source = File::create(&source_path).expect("create import source");
        source
            .write_all(b"forwarded file data")
            .expect("write import source");
        drop(source);
        let source = OwnedFd::from(File::open(&source_path).expect("open import source"));
        let arguments = vec![format!("/tmp/app-import-inbox/{import_name}")];

        let runner_path = paths.bridge_socket_path.clone();
        let inbox_path = paths.inbox_path.clone().expect("import inbox path");
        let runner_import_name = import_name.clone();
        let runner = thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            let mut bridge = LocalSocket::connect(&runner_path).expect("connect runner bridge");
            LocalSocket::set_read_timeout(&bridge, Duration::from_secs(2))
                .expect("set bridge timeout");
            let mut reader = BridgeFrameReader::default();
            let message = loop {
                if let Some(message) = reader.try_receive(&mut bridge).expect("receive bridge") {
                    break message;
                }
            };
            let invocation = message.invocation;
            assert_eq!(invocation.command, vec!["L3Vzci9iaW4vZWNobw=="]);
            assert_eq!(invocation.arguments.len(), 1);
            assert_eq!(
                fs::read(format!("{inbox_path}/{runner_import_name}")).expect("read stored import"),
                b"forwarded file data"
            );
            InstanceTransport::send_acknowledgement(&bridge, Acknowledgement::Accepted)
                .expect("acknowledge forwarded command");
        });

        let forwarded = claim_request(
            runtime.clone(),
            phase(),
            arguments,
            vec![import_name.clone()],
            vec![source],
        );
        assert!(matches!(
            InstanceManager::claim(forwarded).expect("forward into existing instance"),
            ClaimOutcome::Forwarded
        ));
        runner.join().expect("runner thread");
        assert_eq!(host.join().expect("host thread").code(), Some(0));
        fs::remove_file(source_path).expect("remove import source");
        fs::remove_dir_all(runtime).expect("remove runtime fixture");
    }

    #[test]
    fn runner_early_exit_releases_the_instance_lock() {
        let runtime = runtime_directory();
        let manager = match InstanceManager::claim(claim_request(
            runtime.clone(),
            phase(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ))
        .expect("claim initial instance")
        {
            ClaimOutcome::Primary { manager, .. } => manager,
            ClaimOutcome::Forwarded => panic!("first caller became a forwarder"),
        };
        let child = Command::new("false").spawn().expect("spawn failing child");
        let status = manager.run(child).expect("host observes runner exit");
        assert_eq!(status.code(), Some(1));
        fs::remove_dir_all(runtime).expect("remove runtime fixture");
    }

    #[test]
    fn dropping_a_primary_claim_removes_sockets_and_allows_recovery() {
        let runtime = runtime_directory();
        let manager = match InstanceManager::claim(claim_request(
            runtime.clone(),
            phase(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ))
        .expect("claim primary instance")
        {
            ClaimOutcome::Primary { manager } => manager,
            ClaimOutcome::Forwarded => panic!("first caller became a forwarder"),
        };
        let paths = manager.paths().clone();
        let gc_root_directory = Path::new(&paths.instance_directory).join("gc-roots");
        assert!(gc_root_directory.is_dir());
        drop(manager);

        assert!(!Path::new(&paths.request_socket_path).exists());
        assert!(!Path::new(&paths.bridge_socket_path).exists());
        assert!(!gc_root_directory.exists());
        assert!(fs::read_dir(paths.inbox_path.expect("import inbox"))
            .expect("read cleaned inbox")
            .next()
            .is_none());
        assert!(matches!(
            InstanceManager::claim(claim_request(
                runtime.clone(),
                phase(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ))
            .expect("claim after failed startup"),
            ClaimOutcome::Primary { .. }
        ));
        fs::remove_dir_all(runtime).expect("remove runtime fixture");
    }

    #[test]
    fn lock_timeout_is_reported_when_no_request_listener_is_ready() {
        let runtime = runtime_directory();
        let request = claim_request(runtime.clone(), phase(), Vec::new(), Vec::new(), Vec::new());
        let paths = InstanceManager::open_instance_paths(&request).expect("prepare instance paths");
        let directory = FsRoot::open_absolute(&paths.instance_directory, Some(request.user_id))
            .expect("open instance directory");
        let lock = InstanceManager::open_lock(directory.descriptor(), request.user_id)
            .expect("open singleton lock");
        flock(&lock, FlockOperation::LockExclusive).expect("hold singleton lock");
        let mut contender =
            claim_request(runtime.clone(), phase(), Vec::new(), Vec::new(), Vec::new());
        contender.limits.lock_timeout = Duration::from_millis(30);
        assert!(matches!(
            InstanceManager::claim(contender),
            Err(HostError::LockTimeout)
        ));
        fs::remove_dir_all(runtime).expect("remove runtime fixture");
    }

    #[test]
    fn request_socket_backlog_cannot_outlive_lock_timeout() {
        let runtime = runtime_directory();
        let manager = match InstanceManager::claim(claim_request(
            runtime.clone(),
            phase(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ))
        .expect("claim primary instance")
        {
            ClaimOutcome::Primary { manager, .. } => manager,
            ClaimOutcome::Forwarded => panic!("first caller became a forwarder"),
        };
        let socket_path = manager.paths().request_socket_path.clone();
        let mut queued_connections = Vec::new();
        let mut backlog_full = false;
        for _ in 0..128 {
            match LocalSocket::connect_with_timeout(&socket_path, Duration::from_millis(10)) {
                Ok(stream) => queued_connections.push(stream),
                Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                    backlog_full = true;
                    break;
                }
                Err(error) => panic!("fill request socket backlog: {error}"),
            }
        }
        assert!(backlog_full, "request socket backlog did not fill");

        let mut contender =
            claim_request(runtime.clone(), phase(), Vec::new(), Vec::new(), Vec::new());
        contender.limits.lock_timeout = Duration::from_millis(40);
        let started = Instant::now();
        assert!(matches!(
            InstanceManager::claim(contender),
            Err(HostError::LockTimeout)
        ));
        assert!(started.elapsed() < Duration::from_secs(1));

        drop(queued_connections);
        drop(manager);
        fs::remove_dir_all(runtime).expect("remove runtime fixture");
    }

    #[test]
    fn peer_with_a_different_user_id_is_rejected() {
        let (left, _right) = UnixStream::pair().expect("socket pair");
        let current_user = getuid().as_raw();
        assert!(InstanceManager::peer_is_owner(&left, current_user).expect("current peer"));
        assert!(!InstanceManager::peer_is_owner(&left, current_user + 1).expect("mismatched peer"));
    }
}
