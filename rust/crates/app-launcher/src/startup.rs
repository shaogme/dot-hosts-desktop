use crate::{
    bootstrap::BootstrapStore,
    cli::Cli,
    repeat_open::{ActivationDecision, RepeatOpenController},
    route::RouteController,
    transfer::TransferController,
    types::{AccountContext, ActiveRule, PreparedArguments, StartupFailure, WrapperPaths},
};
use app_instance_host::{ClaimOutcome, ClaimRequest, HostLimits, InstanceManager};
use app_plan::{ManifestValidator, Nullable, PhasePlan, RepeatOpenStrategy};
use app_safe_fs::{FsRoot, GrantResolver, ResolvedGrantSet};
use app_sandbox::{
    BubblewrapArgs, BubblewrapBuilder, BubblewrapRequest, BusProxy, ImportedDescriptor,
    InstanceDescriptors, ProxySettings,
};
use app_transfer::PreparedImport;
use rustix::{
    fd::{AsRawFd, BorrowedFd},
    fs::{flock, fstat, open, FlockOperation, Mode, OFlags, RawDir},
    io::{dup, fcntl_setfd, Errno, FdFlags},
    process::{getegid, getuid, umask},
};
use std::{
    env::{self, vars_os},
    ffi::{OsStr, OsString},
    fs::read_to_string,
    io::{Error, ErrorKind, Result},
    mem::MaybeUninit,
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Child, Command, ExitStatus},
    result::Result as StdResult,
    str::from_utf8,
    time::{Duration, Instant},
};

pub struct Launcher;

enum InstanceClaim {
    Forwarded,
    Primary(Option<Box<InstanceManager>>),
}

enum ShortcutResult {
    Completed,
    Launch {
        arguments: Vec<OsString>,
        imports: Vec<PreparedImport>,
    },
}

struct RunContext<'a> {
    phase: &'a PhasePlan,
    account: &'a AccountContext,
    inherited_environment: &'a [(String, String)],
    prepared: PreparedArguments,
    manager: Option<&'a InstanceManager>,
    proxy: Option<&'a BusProxy>,
    grants: ResolvedGrantSet,
}

struct InvocationParts {
    command: Vec<OsString>,
    arguments: Vec<OsString>,
    imports: Vec<ImportedDescriptor>,
    instance: Option<InstanceDescriptors>,
}

struct LauncherFailure {
    application_id: String,
    entry_name: String,
    failure: StartupFailure,
}

struct StartupTimings {
    enabled_entry_count: Option<u32>,
    transfer_forward_micros: u128,
    authorization_micros: u128,
    tree_scan_count: usize,
    tree_entry_count: usize,
    bootstrap_micros: u128,
    bootstrap_mode: &'static str,
    bubblewrap_prepare_spawn_micros: u128,
}

impl StartupTimings {
    fn new(phase: &PhasePlan) -> Self {
        Self {
            enabled_entry_count: phase.enabled_entry_count,
            transfer_forward_micros: 0,
            authorization_micros: 0,
            tree_scan_count: 0,
            tree_entry_count: 0,
            bootstrap_micros: 0,
            bootstrap_mode: "none",
            bubblewrap_prepare_spawn_micros: 0,
        }
    }

    fn emit(&self, phase: &PhasePlan, outcome: &str) {
        if env::var_os("APP_LAUNCHER_TIMING").is_none() {
            return;
        }
        let enabled_entries = self
            .enabled_entry_count
            .map_or_else(|| "unknown".to_owned(), |count| count.to_string());
        eprintln!(
            "managed-app-timing app={:?} entry={:?} outcome={} enabled_entries={} \
             tree_scans={} tree_entries={} transfer_forward_us={} authorization_us={} \
             bootstrap_mode={} bootstrap_us={} bubblewrap_prepare_spawn_us={}",
            phase.id,
            phase.entry,
            outcome,
            enabled_entries,
            self.tree_scan_count,
            self.tree_entry_count,
            self.transfer_forward_micros,
            self.authorization_micros,
            self.bootstrap_mode,
            self.bootstrap_micros,
            self.bubblewrap_prepare_spawn_micros,
        );
    }
}

impl LauncherFailure {
    fn new(
        application_id: &str,
        entry_name: &str,
        rule: ActiveRule,
        message: impl ToString,
    ) -> Self {
        Self {
            application_id: application_id.to_owned(),
            entry_name: entry_name.to_owned(),
            failure: StartupFailure::new(rule, message),
        }
    }
}

impl Launcher {
    pub fn run() -> i32 {
        umask(Mode::from_raw_mode(0o077));
        match Self::run_inner() {
            Ok(status) => status,
            Err(failure) => {
                eprintln!(
                    "managed-app {}.{} {}: {}",
                    failure.application_id,
                    failure.entry_name,
                    failure.failure.rule().label(),
                    failure.failure.message()
                );
                1
            }
        }
    }

    fn run_inner() -> StdResult<i32, LauncherFailure> {
        let parsed = Cli::parse(env::args_os().skip(1)).map_err(|error| {
            LauncherFailure::new("unknown", "unknown", ActiveRule::new("arguments"), error)
        })?;
        let manifest_text = read_to_string(&parsed.paths.manifest).map_err(|error| {
            LauncherFailure::new("unknown", "unknown", ActiveRule::new("manifest"), error)
        })?;
        let manifest = ManifestValidator::parse_json(&manifest_text).map_err(|error| {
            LauncherFailure::new("unknown", "unknown", ActiveRule::new("manifest"), error)
        })?;
        let run = manifest.run();
        let mut timings = StartupTimings::new(run);
        if matches!(run.instance, Nullable::Value(_)) {
            Self::validate_store_root(&parsed.paths.wrapper_root)
                .map_err(|error| Self::failure(run, "instance", error))?;
        }
        let routed_arguments =
            RouteController::prepare(run, &parsed.paths, parsed.arguments.application_arguments)
                .map_err(|error| Self::failure(run, "route.bypass", error))?;
        let account =
            Self::account_context().map_err(|error| Self::failure(run, "account", error))?;
        let inherited_environment = Self::inherited_environment();
        let transfer = TransferController::new(
            parsed.paths.selector.clone(),
            account.home_path.clone(),
            account.runtime_directory.clone(),
            inherited_environment.clone(),
        );
        let (arguments, initial_imports) =
            match Self::transfer_shortcut(run, routed_arguments, &transfer)
                .map_err(|error| Self::failure(run, "transfer", error))?
            {
                ShortcutResult::Completed => return Ok(0),
                ShortcutResult::Launch { arguments, imports } => (arguments, imports),
            };
        if Self::requires_runtime_directory(run) {
            Self::validate_runtime_directory(&account, &inherited_environment)
                .map_err(|error| Self::failure(run, "runtime", error))?;
        }
        let reuse_sandbox = matches!(run.instance, Nullable::Value(_));
        let mut active_rule = ActiveRule::new("transfer");
        let transfer_forward_started = Instant::now();
        let prepared = transfer
            .prepare(run, arguments, initial_imports, reuse_sandbox)
            .map_err(|error| Self::failure(run, &active_rule.label(), error))?;
        let activation = RepeatOpenController::start(
            run,
            !prepared.arguments.is_empty() || !prepared.imports.is_empty(),
            &account.runtime_directory,
            parsed.paths.niri.as_deref(),
        );
        let activation_guard = match activation {
            ActivationDecision::Focused => return Ok(0),
            ActivationDecision::Launch(guard) => guard,
        };
        active_rule = ActiveRule::new("instance");
        let manager =
            match Self::claim_instance(run, &account, &prepared, &parsed.paths.wrapper_root)
                .map_err(|error| Self::failure(run, &active_rule.label(), error))?
            {
                InstanceClaim::Forwarded => {
                    timings.transfer_forward_micros =
                        transfer_forward_started.elapsed().as_micros();
                    timings.emit(run, "forwarded");
                    Self::warn_if_old_instance(run);
                    return Ok(0);
                }
                InstanceClaim::Primary(manager) => manager,
            };
        timings.transfer_forward_micros = transfer_forward_started.elapsed().as_micros();
        active_rule = ActiveRule::new("grants");
        let authorization_started = Instant::now();
        let grants = GrantResolver::new(&account.home_path, account.user_id)
            .and_then(|resolver| {
                resolver.resolve_mounts(
                    &run.mounts,
                    run.conflict_grants.as_deref().unwrap_or_default(),
                )
            })
            .map_err(|error| Self::failure(run, &active_rule.label(), error))?;
        timings.authorization_micros = authorization_started.elapsed().as_micros();
        timings.tree_scan_count = grants.tree_scan_count();
        timings.tree_entry_count = grants.tree_entry_count();
        let bootstrap_result = if let Some(bootstrap) = manifest.bootstrap() {
            active_rule = ActiveRule::new("bootstrap");
            let bootstrap_started = Instant::now();
            let result = Self::execute_bootstrap(&parsed.paths, &account, bootstrap)
                .map_err(|error| Self::failure(run, &active_rule.label(), error))?;
            timings.bootstrap_micros = bootstrap_started.elapsed().as_micros();
            timings.bootstrap_mode = if result.1 { "warm" } else { "executed" };
            result
        } else {
            (0, false)
        };
        let bootstrap_status = bootstrap_result.0;
        if bootstrap_status != 0 {
            return Err(Self::failure(
                run,
                "bootstrap",
                "offline private Store bootstrap failed",
            ));
        }
        active_rule = ActiveRule::new("busProxy");
        let proxy = Self::start_proxy(&parsed.paths, &account, run)
            .map_err(|error| Self::failure(run, &active_rule.label(), error))?;
        active_rule = ActiveRule::new("run");
        let request = Self::run_request(RunContext {
            phase: run,
            account: &account,
            inherited_environment: &inherited_environment,
            prepared,
            manager: manager.as_deref(),
            proxy: proxy.as_ref(),
            grants,
        })
        .map_err(|error| Self::failure(run, &active_rule.label(), error))?;
        let bubblewrap_started = Instant::now();
        let mut child = Self::spawn_bubblewrap(&parsed.paths, request)
            .map_err(|error| Self::failure(run, &active_rule.label(), error))?;
        timings.bubblewrap_prepare_spawn_micros = bubblewrap_started.elapsed().as_micros();
        timings.emit(run, "primary");
        if let Some(guard) = activation_guard {
            guard.wait_for_window();
        }
        let status = match manager {
            Some(manager) => manager
                .run(child)
                .map_err(|error| Self::failure(run, &active_rule.label(), error))?,
            None => child
                .wait()
                .map_err(|error| Self::failure(run, &active_rule.label(), error))?,
        };
        Ok(Self::exit_code(status))
    }

    fn transfer_shortcut(
        phase: &PhasePlan,
        arguments: Vec<OsString>,
        transfer: &TransferController,
    ) -> Result<ShortcutResult> {
        if phase.entry != "app" || arguments.len() != 1 {
            return Ok(ShortcutResult::Launch {
                arguments,
                imports: Vec::new(),
            });
        }
        let reuse_sandbox = matches!(phase.instance, Nullable::Value(_));
        if arguments[0] == OsStr::new("--app-export") {
            transfer.export_interactive(phase)?;
            return Ok(ShortcutResult::Completed);
        }
        if arguments[0] == OsStr::new("--app-import") {
            let imported = transfer.import_from_chooser(phase, 0, reuse_sandbox)?;
            return Ok(ShortcutResult::Launch {
                arguments: Vec::new(),
                imports: vec![imported],
            });
        }
        Ok(ShortcutResult::Launch {
            arguments,
            imports: Vec::new(),
        })
    }

    fn requires_runtime_directory(phase: &PhasePlan) -> bool {
        matches!(&phase.bus_proxy, Nullable::Value(_))
            || phase.permissions.as_ref().is_some_and(|permissions| {
                permissions
                    .get("display")
                    .is_some_and(|value| value == "wayland")
            })
            || phase
                .permissions
                .as_ref()
                .is_some_and(|permissions| permissions.contains_key("audio"))
            || matches!(phase.instance, Nullable::Value(_))
            || phase
                .repeat_open
                .as_ref()
                .is_some_and(|policy| policy.strategy == RepeatOpenStrategy::ActivateWindow)
    }

    fn validate_runtime_directory(
        account: &AccountContext,
        inherited_environment: &[(String, String)],
    ) -> Result<()> {
        if inherited_environment
            .iter()
            .find(|(name, _)| name == "XDG_RUNTIME_DIR")
            .is_some_and(|(_, path)| path != &account.runtime_directory)
        {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "invalid XDG_RUNTIME_DIR",
            ));
        }
        let runtime = FsRoot::open_absolute(&account.runtime_directory, Some(account.user_id))?;
        if fstat(runtime.descriptor())?.st_mode & 0o077 != 0 {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "invalid XDG_RUNTIME_DIR",
            ));
        }
        Ok(())
    }

    fn account_context() -> Result<AccountContext> {
        let user_id = getuid().as_raw();
        let group_id = getegid().as_raw();
        let passwd = read_to_string("/etc/passwd")?;
        let home_path = passwd
            .lines()
            .filter_map(|line| {
                let fields = line.split(':').collect::<Vec<_>>();
                if fields.len() < 7 || fields[2].parse::<u32>().ok() != Some(user_id) {
                    return None;
                }
                Some(fields[5].to_owned())
            })
            .next()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "current account is missing"))?;
        if !home_path.starts_with('/') || home_path.chars().any(char::is_control) {
            return Err(Error::new(ErrorKind::InvalidData, "invalid account HOME"));
        }
        let home = FsRoot::open_absolute(&home_path, Some(user_id))?;
        if home.display_path() != home_path {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "invalid account HOME",
            ));
        }
        Ok(AccountContext {
            user_id,
            group_id,
            home_path,
            runtime_directory: format!("/run/user/{user_id}"),
        })
    }

    fn inherited_environment() -> Vec<(String, String)> {
        vars_os()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .collect()
    }

    fn claim_instance(
        phase: &PhasePlan,
        account: &AccountContext,
        prepared: &PreparedArguments,
        wrapper_root: &str,
    ) -> Result<InstanceClaim> {
        if !matches!(phase.instance, Nullable::Value(_)) {
            return Ok(InstanceClaim::Primary(None));
        }
        let descriptors = prepared
            .imports
            .iter()
            .map(|import| dup(import.descriptor()).map_err(Error::from))
            .collect::<Result<Vec<_>>>()?;
        let result = InstanceManager::claim(ClaimRequest {
            runtime_directory: account.runtime_directory.clone(),
            phase: phase.clone(),
            wrapper_root: wrapper_root.to_owned(),
            command: phase.command.iter().map(OsString::from).collect(),
            arguments: prepared.arguments.clone(),
            import_names: prepared.instance_import_names.clone(),
            descriptors,
            user_id: account.user_id,
            limits: HostLimits {
                maximum_pending_requests: 64,
                lock_timeout: Duration::from_secs(95),
                bridge_poll_interval: Duration::from_millis(100),
            },
        })
        .map_err(|error| Error::other(error.to_string()))?;
        match result {
            ClaimOutcome::Forwarded => Ok(InstanceClaim::Forwarded),
            ClaimOutcome::Primary { manager } => Ok(InstanceClaim::Primary(Some(manager))),
        }
    }

    fn validate_store_root(path: &str) -> Result<()> {
        let Some(name) = path.strip_prefix("/nix/store/") else {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "wrapper root must be a Nix store object",
            ));
        };
        if name.is_empty()
            || name.contains('/')
            || name.chars().any(char::is_control)
            || name == "."
            || name == ".."
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "wrapper root must name one complete Nix store object",
            ));
        }
        Ok(())
    }

    fn warn_if_old_instance(phase: &PhasePlan) {
        let Nullable::Value(instance) = &phase.instance else {
            return;
        };
        let Ok(active_key) = read_to_string(&instance.active_key) else {
            return;
        };
        let active_key = active_key.trim();
        let valid_key = active_key.len() == 24
            && active_key
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if valid_key && active_key != instance.key {
            eprintln!(
                "managed-app {}.{} warning: forwarded to old build instance {} while active build is {}",
                phase.id, phase.entry, instance.key, active_key
            );
        }
    }

    fn execute_bootstrap(
        paths: &WrapperPaths,
        account: &AccountContext,
        phase: &PhasePlan,
    ) -> Result<(i32, bool)> {
        let home = FsRoot::open_absolute(&account.home_path, Some(account.user_id))?;
        let store = BootstrapStore::open(&home, phase, account.user_id)?;
        flock(store.descriptor(), FlockOperation::LockExclusive)?;
        if store.is_ready(phase)? {
            flock(store.descriptor(), FlockOperation::Unlock)?;
            return Ok((0, true));
        }
        let request = BubblewrapRequest {
            phase: phase.clone(),
            command: phase.command.iter().map(OsString::from).collect(),
            arguments: Vec::new(),
            home_path: account.home_path.clone(),
            runtime_directory: account.runtime_directory.clone(),
            user_id: account.user_id,
            group_id: account.group_id,
            inherited_environment: Vec::new(),
            proxy_socket: None,
            imports: Vec::new(),
            instance: None,
            grants: ResolvedGrantSet::default(),
        };
        let status = Self::spawn_bubblewrap(paths, request)?.wait()?;
        let status = Self::exit_code(status);
        if status == 0 {
            store.commit(phase)?;
        }
        flock(store.descriptor(), FlockOperation::Unlock)?;
        Ok((status, false))
    }

    fn start_proxy(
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
                timeout_millis: 10_000,
            },
            &account.runtime_directory,
            account.user_id,
        )
    }

    fn run_request(context: RunContext<'_>) -> Result<BubblewrapRequest> {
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

    fn spawn_bubblewrap(paths: &WrapperPaths, request: BubblewrapRequest) -> Result<Child> {
        let BubblewrapArgs {
            arguments,
            passed_descriptors,
            data_descriptors,
        } = BubblewrapBuilder::build(request)?;
        let descriptors = passed_descriptors
            .iter()
            .map(AsRawFd::as_raw_fd)
            .chain(
                data_descriptors
                    .iter()
                    .map(|descriptor| descriptor.descriptor.as_raw_fd()),
            )
            .collect::<Vec<_>>();
        let inherited_descriptors = Self::open_descriptors()?;
        let mut command = Command::new(&paths.bubblewrap);
        command.args(arguments).env_clear().current_dir("/");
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
                Ok(())
            });
        }
        command.spawn()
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

    fn exit_code(status: ExitStatus) -> i32 {
        status
            .code()
            .unwrap_or_else(|| -status.signal().unwrap_or(1))
    }

    fn failure(phase: &PhasePlan, rule: &str, error: impl ToString) -> LauncherFailure {
        LauncherFailure::new(&phase.id, &phase.entry, ActiveRule::new(rule), error)
    }
}

#[cfg(test)]
mod tests {
    use super::Launcher;
    use crate::types::{AccountContext, WrapperPaths};
    use app_plan::PhasePlan;
    use serde_json::{from_value, json};
    use std::{os::unix::process::ExitStatusExt, process::ExitStatus};

    #[test]
    fn phase_without_bus_proxy_does_not_start_a_process() {
        let phase: PhasePlan = from_value(json!({
            "version": 5,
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
            selector: String::new(),
            wrapper_root: String::new(),
            niri: None,
        };
        let account = AccountContext {
            user_id: 1,
            group_id: 1,
            home_path: "/missing/home".to_owned(),
            runtime_directory: "/missing/runtime".to_owned(),
        };

        assert!(Launcher::start_proxy(&paths, &account, &phase)
            .expect("proxy absence is allowed")
            .is_none());
    }

    #[test]
    fn signaled_application_status_remains_negative_for_sys_exit_compatibility() {
        let status = ExitStatus::from_raw(15);

        assert_eq!(Launcher::exit_code(status), -15);
    }

    #[test]
    fn normal_application_status_is_preserved() {
        let status = ExitStatus::from_raw(9 << 8);

        assert_eq!(Launcher::exit_code(status), 9);
    }
}
