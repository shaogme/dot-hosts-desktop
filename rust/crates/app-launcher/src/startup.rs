mod bubblewrap;
mod file_chooser;

use crate::{
    bootstrap::BootstrapStore,
    cli::Cli,
    logging::{LogWriter, OutputRelay},
    repeat_open::{ActivationDecision, RepeatOpenController},
    route::RouteController,
    transfer::TransferController,
    types::{AccountContext, ActiveRule, PreparedArguments, StartupFailure, WrapperPaths},
};
use app_instance_host::{ClaimOutcome, ClaimRequest, HostLimits, InstanceManager};
use app_logging::{self, EventSink, LogFormat, LogLevel, LoggingConfig};
use app_plan::{
    LogFormat as PlanLogFormat, LogLevel as PlanLogLevel, ManifestValidator, Nullable, PhasePlan,
    RepeatOpenStrategy,
};
use app_safe_fs::{FsRoot, GrantResolver, ResolvedGrantSet};
use app_sandbox::{BubblewrapRequest, BusProxy};
use app_transfer::PreparedImport;
use file_chooser::ActiveChooserSession;
use rustix::{
    fs::{flock, fstat, FlockOperation, Mode},
    io::dup,
    process::{getegid, getuid, umask},
};
use std::{
    env::{self, vars_os},
    ffi::{OsStr, OsString},
    fs::read_to_string,
    io::{Error, ErrorKind, Result},
    os::unix::process::ExitStatusExt,
    process::{Child, ExitStatus},
    result::Result as StdResult,
    sync::Arc,
    time::{Duration, Instant},
};
use tracing::{error, info, warn};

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

pub(super) struct RunContext<'a> {
    pub(super) phase: &'a PhasePlan,
    pub(super) account: &'a AccountContext,
    pub(super) inherited_environment: &'a [(String, String)],
    pub(super) prepared: PreparedArguments,
    pub(super) manager: Option<&'a InstanceManager>,
    pub(super) proxy: Option<&'a BusProxy>,
    file_chooser: Option<&'a ActiveChooserSession>,
    pub(super) grants: ResolvedGrantSet,
}

pub(super) struct BubblewrapChild {
    pub(super) child: Child,
    pub(super) relay: Option<OutputRelay>,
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

    fn emit(&self, phase: &PhasePlan, outcome: &str, _logger: Option<&LogWriter>) {
        if env::var_os("APP_LAUNCHER_TIMING").is_none() {
            return;
        }
        info!(
            app_id = phase.id.as_str(),
            entry = phase.entry.as_str(),
            outcome,
            enabled_entries = self.enabled_entry_count,
            tree_scans = self.tree_scan_count,
            tree_entries = self.tree_entry_count,
            transfer_forward_us = self.transfer_forward_micros,
            authorization_us = self.authorization_micros,
            bootstrap_mode = self.bootstrap_mode,
            bootstrap_us = self.bootstrap_micros,
            bubblewrap_prepare_spawn_us = self.bubblewrap_prepare_spawn_micros,
            message = "managed-app-timing"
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
        let arguments = env::args_os().skip(1).collect::<Vec<_>>();
        if arguments
            .first()
            .is_some_and(|argument| argument == OsStr::new("--log-relay"))
        {
            return OutputRelay::run_private(&arguments[1..]);
        }
        match Self::run_inner() {
            Ok(status) => status,
            Err(failure) => {
                if app_logging::is_initialized() {
                    error!(
                        app_id = failure.application_id.as_str(),
                        entry = failure.entry_name.as_str(),
                        rule = failure.failure.rule().label(),
                        reason = failure.failure.safe_reason(),
                        message = "launcher startup failed"
                    );
                } else {
                    eprintln!("managed-app launcher startup failed before logging initialized");
                }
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
        let file_chooser_enabled = Self::file_chooser_enabled(run);
        if file_chooser_enabled != parsed.file_chooser_session_id.is_some() {
            return Err(Self::failure(
                run,
                "fileChooser",
                "FileChooser session ID does not match the run plan",
            ));
        }
        if let Some(session_id) = parsed.file_chooser_session_id.as_deref() {
            ActiveChooserSession::validate_session_id(session_id)
                .map_err(|error| Self::failure(run, "fileChooser", error))?;
        }
        let logging = run
            .logging
            .as_ref()
            .ok_or_else(|| Self::failure(run, "logging", "run plan is missing logging settings"))?;
        let mut logging_warning = None;
        let logger = if logging.enabled {
            let account =
                Self::account_context().map_err(|error| Self::failure(run, "account", error))?;
            match LogWriter::open(
                &account.home_path,
                &run.id,
                &run.entry,
                logging.max_bytes,
                account.user_id,
            ) {
                Ok(logger) => {
                    if logger.start().is_err() {
                        logging_warning = Some("managed log file could not be initialized");
                    }
                    Some(Arc::new(logger))
                }
                Err(_) => {
                    logging_warning = Some("managed log file is unavailable");
                    None
                }
            }
        } else {
            None
        };
        let level = match logging.level {
            PlanLogLevel::Trace => LogLevel::Trace,
            PlanLogLevel::Debug => LogLevel::Debug,
            PlanLogLevel::Info => LogLevel::Info,
            PlanLogLevel::Warn => LogLevel::Warn,
            PlanLogLevel::Error => LogLevel::Error,
            PlanLogLevel::Off => LogLevel::Off,
        };
        let format = match logging.format {
            PlanLogFormat::Json => LogFormat::Json,
            PlanLogFormat::Text => LogFormat::Text,
        };
        let mut logging_config = LoggingConfig::new("launcher", level, format);
        logging_config.set_app_context(run.id.clone(), run.entry.clone());
        if let Nullable::Value(instance) = &run.instance {
            logging_config.set_instance_key(instance.key.clone());
        }
        let event_sink = logger
            .as_ref()
            .map(|logger| Arc::clone(logger) as Arc<dyn EventSink>);
        if app_logging::init(logging_config, event_sink).is_err() {
            eprintln!("managed-app logging subscriber initialization failed");
        }
        if let Some(message) = logging_warning {
            warn!(message = message);
        }
        info!(message = "launcher startup");
        let mut was_forwarded = false;
        let result = (|| {
            let mut timings = StartupTimings::new(run);
            if matches!(run.instance, Nullable::Value(_)) {
                Self::validate_store_root(&parsed.paths.wrapper_root)
                    .map_err(|error| Self::failure(run, "instance", error))?;
            }
            let routed_arguments = RouteController::prepare(
                run,
                &parsed.paths,
                parsed.arguments.application_arguments,
            )
            .map_err(|error| Self::failure(run, "route.bypass", error))?;
            let account =
                Self::account_context().map_err(|error| Self::failure(run, "account", error))?;
            let inherited_environment = Self::inherited_environment();
            let transfer = TransferController::new(
                parsed.paths.chooser.clone(),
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
                match Self::claim_instance(run, &account, &prepared, &parsed.paths, logger.clone())
                    .map_err(|error| Self::failure(run, &active_rule.label(), error))?
                {
                    InstanceClaim::Forwarded => {
                        was_forwarded = true;
                        timings.transfer_forward_micros =
                            transfer_forward_started.elapsed().as_micros();
                        timings.emit(run, "forwarded", logger.as_deref());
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
                let result =
                    Self::execute_bootstrap(&parsed.paths, &account, bootstrap, logger.clone())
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
            active_rule = ActiveRule::new("fileChooser");
            let chooser_session = if Self::file_chooser_enabled(run) {
                Some(
                    ActiveChooserSession::create(
                        &account.runtime_directory,
                        account.user_id,
                        parsed.file_chooser_session_id.as_deref().ok_or_else(|| {
                            Self::failure(
                                run,
                                &active_rule.label(),
                                "FileChooser session ID is missing",
                            )
                        })?,
                    )
                    .map_err(|error| Self::failure(run, &active_rule.label(), error))?,
                )
            } else {
                None
            };
            active_rule = ActiveRule::new("busProxy");
            let proxy = bubblewrap::Bubblewrap::start_proxy(
                &parsed.paths,
                &account,
                run,
                chooser_session
                    .as_ref()
                    .map(ActiveChooserSession::session_id),
            )
            .map_err(|error| Self::failure(run, &active_rule.label(), error))?;
            active_rule = ActiveRule::new("run");
            let request = bubblewrap::Bubblewrap::run_request(RunContext {
                phase: run,
                account: &account,
                inherited_environment: &inherited_environment,
                prepared,
                manager: manager.as_deref(),
                proxy: proxy.as_ref(),
                file_chooser: chooser_session.as_ref(),
                grants,
            })
            .map_err(|error| Self::failure(run, &active_rule.label(), error))?;
            let bubblewrap_started = Instant::now();
            let mut spawned =
                bubblewrap::Bubblewrap::spawn_bubblewrap(&parsed.paths, request, logger.clone())
                    .map_err(|error| Self::failure(run, &active_rule.label(), error))?;
            timings.bubblewrap_prepare_spawn_micros = bubblewrap_started.elapsed().as_micros();
            timings.emit(run, "primary", logger.as_deref());
            if let Some(guard) = activation_guard {
                guard.wait_for_window();
            }
            let status = match manager {
                Some(manager) => manager
                    .run(spawned.child)
                    .map_err(|error| Self::failure(run, &active_rule.label(), error))?,
                None => spawned
                    .child
                    .wait()
                    .map_err(|error| Self::failure(run, &active_rule.label(), error))?,
            };
            if let Some(relay) = spawned.relay {
                relay.child_exited();
                relay.wait();
            }
            Ok(Self::exit_code(status))
        })();
        if let Some(logger) = logger {
            let status = result.as_ref().copied().unwrap_or(1);
            if !was_forwarded {
                if let Err(error) = logger.finish(status) {
                    warn!(
                        app_id = run.id.as_str(),
                        entry = run.entry.as_str(),
                        error = %error,
                        message = "managed log final marker failed"
                    );
                }
            }
        }
        result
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
            || phase
                .permissions
                .as_ref()
                .is_some_and(|permissions| permissions.contains_key("fileChooser"))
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

    fn file_chooser_enabled(phase: &PhasePlan) -> bool {
        phase
            .permissions
            .as_ref()
            .and_then(|permissions| permissions.get("fileChooser"))
            .is_some_and(|value| value == "desktop")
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
        paths: &WrapperPaths,
        logger: Option<Arc<LogWriter>>,
    ) -> Result<InstanceClaim> {
        if !matches!(phase.instance, Nullable::Value(_)) {
            return Ok(InstanceClaim::Primary(None));
        }
        let descriptors = prepared
            .imports
            .iter()
            .map(|import| dup(import.descriptor()).map_err(Error::from))
            .collect::<Result<Vec<_>>>()?;
        let output_descriptors = if logger.is_some() {
            let logging = phase
                .logging
                .as_ref()
                .filter(|settings| settings.enabled)
                .ok_or_else(|| {
                    Error::new(ErrorKind::InvalidData, "logging settings are missing")
                })?;
            OutputRelay::spawn_detached(
                &paths.manifest,
                &account.home_path,
                &phase.id,
                &phase.entry,
                logging.max_bytes,
            )?
        } else {
            Vec::new()
        };
        let result = InstanceManager::claim(ClaimRequest {
            runtime_directory: account.runtime_directory.clone(),
            phase: phase.clone(),
            wrapper_root: paths.wrapper_root.clone(),
            command: phase.command.iter().map(OsString::from).collect(),
            arguments: prepared.arguments.clone(),
            import_names: prepared.instance_import_names.clone(),
            descriptors,
            output_descriptors,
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
            warn!(
                app_id = phase.id.as_str(),
                entry = phase.entry.as_str(),
                instance_key = instance.key.as_str(),
                active_key,
                message = "forwarded to an older build instance"
            );
        }
    }

    fn execute_bootstrap(
        paths: &WrapperPaths,
        account: &AccountContext,
        phase: &PhasePlan,
        logger: Option<Arc<LogWriter>>,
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
            file_chooser: None,
            grants: ResolvedGrantSet::default(),
        };
        let mut spawned = bubblewrap::Bubblewrap::spawn_bubblewrap(paths, request, logger)?;
        let status = spawned.child.wait()?;
        if let Some(relay) = spawned.relay {
            relay.child_exited();
            relay.wait();
        }
        let status = Self::exit_code(status);
        if status == 0 {
            store.commit(phase)?;
        }
        flock(store.descriptor(), FlockOperation::Unlock)?;
        Ok((status, false))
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
    use std::{os::unix::process::ExitStatusExt, process::ExitStatus};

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
