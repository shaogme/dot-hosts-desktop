use super::{BubblewrapChild, RunContext};
use crate::{
    logging::{LogWriter, OutputRelay, TerminalRelay},
    types::{AccountContext, WrapperPaths},
};
use app_plan::{Nullable, PhasePlan};
use app_sandbox::{
    BubblewrapArgs, BubblewrapBuilder, BubblewrapRequest, BusProxy, ImportedDescriptor,
    InstanceDescriptors, ProxySettings, SessionMode,
};
use rustix::{
    fd::{AsRawFd, BorrowedFd},
    fs::{open, Mode, OFlags, RawDir},
    io::{dup, fcntl_setfd, Errno, FdFlags},
    process::{ioctl_tiocsctty, setsid},
};
use std::{
    ffi::OsString,
    io::{Error, ErrorKind, Result},
    mem::MaybeUninit,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    str::from_utf8,
    sync::Arc,
};

struct InvocationParts {
    command: Vec<OsString>,
    arguments: Vec<OsString>,
    imports: Vec<ImportedDescriptor>,
    instance: Option<InstanceDescriptors>,
}

pub(super) struct Bubblewrap;

impl Bubblewrap {
    pub(super) fn start_proxy(
        paths: &WrapperPaths,
        account: &AccountContext,
        phase: &PhasePlan,
    ) -> Result<Option<BusProxy>> {
        let Nullable::Value(bus_proxy) = &phase.bus_proxy else {
            return Ok(None);
        };
        BusProxy::start(
            ProxySettings {
                executable: paths.proxy.clone(),
                bus_proxy: bus_proxy.clone(),
                managed_app_id: phase.id.clone(),
                managed_app_entry: phase.entry.clone(),
                timeout_millis: 10_000,
            },
            &account.runtime_directory,
            account.user_id,
        )
    }

    pub(super) fn run_request(context: RunContext<'_>) -> Result<BubblewrapRequest> {
        let RunContext {
            phase,
            account,
            inherited_environment,
            prepared,
            manager,
            proxy,
            grants,
        } = context;
        let invocation = if let Some(manager) = manager {
            let instance = match &phase.instance {
                Nullable::Value(instance) => instance,
                Nullable::Null(()) => {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "instance runner is missing",
                    ))
                }
            };
            let bridge_path = format!("{}/app-control.sock", account.runtime_directory);
            let mut arguments = vec![OsString::from(&bridge_path), OsString::from("--")];
            arguments.extend(phase.command.iter().map(OsString::from));
            arguments.extend(prepared.arguments);
            let descriptors = InstanceDescriptors {
                bridge: dup(manager.bridge_descriptor())?,
                inbox: manager.inbox_descriptor().map(dup).transpose()?,
                runtime_directory: account.runtime_directory.clone(),
            };
            InvocationParts {
                command: vec![OsString::from(&instance.runner)],
                arguments,
                imports: Vec::new(),
                instance: Some(descriptors),
            }
        } else {
            let imports = prepared
                .imports
                .into_iter()
                .map(|import| {
                    Ok(ImportedDescriptor {
                        descriptor: dup(import.descriptor())?,
                        target_path: import.file().target_path.clone(),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            InvocationParts {
                command: phase.command.iter().map(OsString::from).collect(),
                arguments: prepared.arguments,
                imports,
                instance: None,
            }
        };
        Ok(BubblewrapRequest {
            phase: phase.clone(),
            command: invocation.command,
            arguments: invocation.arguments,
            home_path: account.home_path.clone(),
            runtime_directory: account.runtime_directory.clone(),
            user_id: account.user_id,
            group_id: account.group_id,
            inherited_environment: inherited_environment.to_vec(),
            proxy_socket: proxy.map(|running| running.socket_path().to_owned()),
            imports: invocation.imports,
            instance: invocation.instance,
            grants,
        })
    }

    pub(super) fn spawn_bubblewrap(
        paths: &WrapperPaths,
        request: BubblewrapRequest,
        logger: Option<Arc<LogWriter>>,
    ) -> Result<BubblewrapChild> {
        let mut command = Command::new(&paths.bubblewrap);
        command.env_clear().current_dir("/");
        let terminal = TerminalRelay::prepare(&mut command, logger.clone())?;
        let session_mode = if terminal.is_some() {
            SessionMode::InteractiveTerminal
        } else {
            SessionMode::Isolated
        };
        let BubblewrapArgs {
            arguments,
            passed_descriptors,
            data_descriptors,
        } = BubblewrapBuilder::build(request, session_mode)?;
        let descriptors = passed_descriptors
            .iter()
            .map(AsRawFd::as_raw_fd)
            .chain(
                data_descriptors
                    .iter()
                    .map(|descriptor| descriptor.descriptor.as_raw_fd()),
            )
            .collect::<Vec<_>>();
        let inherited_descriptors = open_descriptors()?;
        command.args(arguments);
        if logger.is_some() && terminal.is_none() {
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
        }
        let interactive_terminal = session_mode == SessionMode::InteractiveTerminal;
        // Mark inherited descriptors close-on-exec, then preserve only bubblewrap's explicit inputs.
        unsafe {
            command.pre_exec(move || {
                for descriptor in &inherited_descriptors {
                    if descriptors.contains(descriptor) {
                        continue;
                    }
                    match fcntl_setfd(BorrowedFd::borrow_raw(*descriptor), FdFlags::CLOEXEC) {
                        Ok(()) | Err(Errno::BADF) => {}
                        Err(error) => return Err(Error::from(error)),
                    }
                }
                for descriptor in &descriptors {
                    fcntl_setfd(BorrowedFd::borrow_raw(*descriptor), FdFlags::empty())
                        .map_err(Error::from)?;
                }
                if interactive_terminal {
                    setsid().map_err(Error::from)?;
                    ioctl_tiocsctty(BorrowedFd::borrow_raw(0)).map_err(Error::from)?;
                }
                Ok(())
            });
        }
        let mut child = command.spawn()?;
        let relay = match (terminal, logger) {
            (Some(terminal), _) => Some(terminal.start(child.id())),
            (None, Some(writer)) => Some(OutputRelay::capture(&mut child, writer)?),
            (None, None) => None,
        };
        Ok(BubblewrapChild { child, relay })
    }
}

fn open_descriptors() -> Result<Vec<i32>> {
    let directory = open(
        "/proc/self/fd",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let directory_descriptor = directory.as_raw_fd();
    let mut buffer = [MaybeUninit::<u8>::uninit(); 8192];
    let mut entries = RawDir::new(&directory, &mut buffer);
    let mut descriptors = Vec::new();
    while let Some(entry) = entries.next() {
        let entry = entry?;
        let Some(descriptor) = from_utf8(entry.file_name().to_bytes())
            .ok()
            .and_then(|name| name.parse::<i32>().ok())
        else {
            continue;
        };
        if descriptor > 2 && descriptor != directory_descriptor {
            descriptors.push(descriptor);
        }
    }
    Ok(descriptors)
}

#[cfg(test)]
mod tests {
    use super::Bubblewrap;
    use crate::types::{AccountContext, WrapperPaths};
    use app_plan::PhasePlan;
    use serde_json::{from_value, json};

    #[test]
    fn phase_without_bus_proxy_does_not_start_a_process() {
        let phase: PhasePlan = from_value(json!({
            "version": 8,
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
            "command": ["/bin/true"],
            "busProxy": null
        }))
        .expect("phase without D-Bus policy");
        let paths = WrapperPaths {
            manifest: String::new(),
            bubblewrap: String::new(),
            proxy: "/missing/proxy".to_owned(),
            chooser: String::new(),
            wrapper_root: String::new(),
            niri: None,
        };
        let account = AccountContext {
            user_id: 1,
            group_id: 1,
            home_path: "/missing/home".to_owned(),
            runtime_directory: "/missing/runtime".to_owned(),
        };

        assert!(Bubblewrap::start_proxy(&paths, &account, &phase)
            .expect("proxy absence is allowed")
            .is_none());
    }
}
