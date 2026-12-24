use crate::{
    bus_proxy::BusProxyValidator,
    types::{
        ConflictGrant, GrantKind, GrantSource, LoggingPlan, Mount, MountKind, MountSource,
        Nullable, PhaseKind, PhasePlan, RawManifest, RepeatOpenStrategy,
    },
};
use serde_json::{from_str, from_value, to_vec, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use thiserror::Error;
use tracing::debug;

const RUN_FIELDS: &[&str] = &[
    "version",
    "id",
    "entry",
    "domain",
    "phase",
    "capabilities",
    "descriptors",
    "namespaces",
    "mounts",
    "environment",
    "cwd",
    "command",
    "enabled",
    "repeatOpen",
    "required",
    "selected",
    "permissions",
    "reasons",
    "grants",
    "deny",
    "gamepad",
    "schemes",
    "transfers",
    "bypassGid",
    "homeDirs",
    "busProxy",
    "aliasCommands",
    "packageEnvironment",
    "instance",
    "seccomp",
    "conflictGrants",
    "logging",
];

const BOOTSTRAP_FIELDS: &[&str] = &[
    "version",
    "id",
    "entry",
    "domain",
    "phase",
    "capabilities",
    "descriptors",
    "namespaces",
    "mounts",
    "environment",
    "cwd",
    "command",
    "permissions",
    "grants",
    "busProxy",
    "generation",
    "roots",
];

#[derive(Debug, Error, Eq, PartialEq)]
pub enum ManifestError {
    #[error("invalid manifest JSON: {0}")]
    Json(String),
    #[error("invalid manifest: {0}")]
    Invalid(String),
}

pub struct Manifest {
    run: PhasePlan,
    bootstrap: Option<PhasePlan>,
}

impl Manifest {
    pub fn run(&self) -> &PhasePlan {
        &self.run
    }

    pub fn bootstrap(&self) -> Option<&PhasePlan> {
        self.bootstrap.as_ref()
    }
}

pub struct ManifestValidator;

impl ManifestValidator {
    pub fn parse_json(input: &str) -> Result<Manifest, ManifestError> {
        debug!(
            manifest_bytes = input.len(),
            message = "validating application plan"
        );
        let value: Value =
            from_str(input).map_err(|error| ManifestError::Json(error.to_string()))?;
        let root = value
            .as_object()
            .ok_or_else(|| ManifestError::Invalid("manifest must be an object".to_owned()))?;
        Self::validate_root_fields(root)?;

        let run_value = root
            .get("run")
            .ok_or_else(|| ManifestError::Invalid("missing run phase".to_owned()))?
            .clone();
        Self::require_fields(&run_value, RUN_FIELDS, &["enabledEntryCount"], "run")?;
        if let Some(bootstrap) = root.get("bootstrap") {
            Self::require_fields(
                bootstrap,
                BOOTSTRAP_FIELDS,
                &["enabledEntryCount"],
                "bootstrap",
            )?;
        }

        let manifest: RawManifest =
            from_value(value).map_err(|error| ManifestError::Json(error.to_string()))?;
        Self::validate_raw(&manifest)?;
        Self::validate_repeat_open_identity(&run_value)?;
        let manifest = Manifest {
            run: manifest.run,
            bootstrap: manifest.bootstrap,
        };
        debug!(message = "application plan validated");
        Ok(manifest)
    }

    fn validate_raw(manifest: &RawManifest) -> Result<(), ManifestError> {
        Self::validate_phase(&manifest.run, PhaseKind::Run)?;
        if let Some(bootstrap) = &manifest.bootstrap {
            Self::validate_phase(bootstrap, PhaseKind::Bootstrap)?;
            if bootstrap.id != manifest.run.id
                || bootstrap.entry != manifest.run.entry
                || bootstrap.domain != manifest.run.domain
                || bootstrap.version != manifest.run.version
            {
                return Err(ManifestError::Invalid(
                    "bootstrap identity must match the run phase".to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn validate_root_fields(root: &Map<String, Value>) -> Result<(), ManifestError> {
        if root.keys().any(|key| key != "run" && key != "bootstrap") {
            return Err(ManifestError::Invalid(
                "manifest has an unknown top-level field".to_owned(),
            ));
        }
        Ok(())
    }

    fn require_fields(
        value: &Value,
        required: &[&str],
        optional: &[&str],
        phase: &str,
    ) -> Result<(), ManifestError> {
        let object = value
            .as_object()
            .ok_or_else(|| ManifestError::Invalid(format!("{phase} phase must be an object")))?;
        if object
            .keys()
            .any(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()))
        {
            return Err(ManifestError::Invalid(format!(
                "{phase} phase has an unknown field"
            )));
        }
        if required.iter().any(|key| !object.contains_key(*key)) {
            return Err(ManifestError::Invalid(format!(
                "{phase} phase is missing a required field"
            )));
        }
        Ok(())
    }

    fn validate_phase(phase: &PhasePlan, expected_kind: PhaseKind) -> Result<(), ManifestError> {
        if phase.version != 7 {
            return Err(ManifestError::Invalid(
                "unsupported plan version".to_owned(),
            ));
        }
        if phase.phase != expected_kind {
            return Err(ManifestError::Invalid(
                "phase label does not match its manifest position".to_owned(),
            ));
        }
        Self::require_identifier(&phase.id, "application id")?;
        Self::require_identifier(&phase.entry, "entry name")?;
        Self::require_identifier(&phase.domain, "sandbox domain")?;
        Self::require_safe_name(&phase.id, "application id")?;
        Self::require_safe_name(&phase.entry, "entry name")?;
        Self::require_safe_name(&phase.domain, "sandbox domain")?;
        Self::require_absolute_path(&phase.cwd, "working directory")?;
        Self::validate_strings(&phase.command, "command")?;
        Self::validate_unique_strings(&phase.capabilities, "capabilities")?;
        Self::validate_unique_strings(&phase.descriptors, "descriptors")?;
        Self::validate_unique_strings(&phase.namespaces, "namespaces")?;
        if phase.namespaces.iter().any(|name| {
            !["user", "pid", "ipc", "uts", "mount", "cgroup", "net"].contains(&name.as_str())
        }) {
            return Err(ManifestError::Invalid(
                "namespace list contains an unsupported namespace".to_owned(),
            ));
        }
        if phase.command.is_empty() || phase.command[0].is_empty() {
            return Err(ManifestError::Invalid(
                "command must include a non-empty executable".to_owned(),
            ));
        }
        Self::require_absolute_path(&phase.command[0], "command executable")?;
        for key in phase.environment.keys() {
            if key.is_empty() || key.contains('=') || Self::has_control(key) {
                return Err(ManifestError::Invalid(
                    "environment contains an invalid variable name".to_owned(),
                ));
            }
        }
        for value in phase.environment.values() {
            if value.contains('\0') {
                return Err(ManifestError::Invalid(
                    "environment contains a NUL byte".to_owned(),
                ));
            }
        }

        let mut ids = BTreeSet::new();
        let mut targets = BTreeSet::new();
        for mount in &phase.mounts {
            Self::validate_mount(mount)?;
            if !ids.insert(&mount.id) || !targets.insert(&mount.target) {
                return Err(ManifestError::Invalid(
                    "mount identifiers and targets must be unique".to_owned(),
                ));
            }
        }

        if expected_kind == PhaseKind::Run {
            Self::validate_run_fields(phase)?;
        } else {
            Self::validate_bootstrap_fields(phase)?;
        }
        Ok(())
    }

    fn validate_bootstrap_fields(phase: &PhasePlan) -> Result<(), ManifestError> {
        if phase.permissions.is_none()
            || phase.grants.is_none()
            || !matches!(&phase.bus_proxy, Nullable::Null(()))
            || phase.generation.is_none()
            || phase.roots.is_none()
            || phase.logging.is_some()
        {
            return Err(ManifestError::Invalid(
                "bootstrap phase is missing a policy field".to_owned(),
            ));
        }
        let generation = phase.generation.as_deref().unwrap_or_default();
        if generation.len() != 64
            || !generation
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(ManifestError::Invalid(
                "bootstrap generation must be a lowercase SHA-256 digest".to_owned(),
            ));
        }
        Self::validate_store_roots(
            phase.roots.as_deref().unwrap_or_default(),
            "bootstrap roots",
        )
    }

    fn validate_run_fields(phase: &PhasePlan) -> Result<(), ManifestError> {
        if phase.enabled != Some(true)
            || phase.repeat_open.is_none()
            || phase.required.is_none()
            || phase.selected.is_none()
            || phase.permissions.is_none()
            || phase.reasons.is_none()
            || phase.grants.is_none()
            || phase.deny.is_none()
            || phase.schemes.is_none()
            || phase.transfers.is_none()
            || phase.home_dirs.is_none()
            || phase.alias_commands.is_none()
            || phase.package_environment.is_none()
            || phase.conflict_grants.is_none()
            || phase.logging.is_none()
        {
            return Err(ManifestError::Invalid(
                "run phase is missing a policy field".to_owned(),
            ));
        }
        Self::validate_logging(phase.logging.as_ref())?;
        if let Nullable::Value(proxy) = &phase.bus_proxy {
            BusProxyValidator::validate(proxy).map_err(ManifestError::Invalid)?;
        }
        Self::validate_run_commands(phase)?;
        for mount in &phase.mounts {
            if let MountSource::Grant(source) = &mount.source {
                Self::validate_grant(source)?;
            }
        }
        if let Some(grants) = &phase.grants {
            for source in grants.values() {
                Self::validate_grant(source)?;
            }
        }
        for conflict in phase.conflict_grants.as_ref().into_iter().flatten() {
            Self::validate_conflict(conflict)?;
        }
        Ok(())
    }

    fn validate_logging(logging: Option<&LoggingPlan>) -> Result<(), ManifestError> {
        let logging = logging.ok_or_else(|| {
            ManifestError::Invalid("run phase is missing logging settings".to_owned())
        })?;
        if !(4096..=1_073_741_824).contains(&logging.max_bytes) {
            return Err(ManifestError::Invalid(
                "logging maxBytes must be between 4 KiB and 1 GiB".to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_run_commands(phase: &PhasePlan) -> Result<(), ManifestError> {
        let instance = match &phase.instance {
            Nullable::Null(()) => None,
            Nullable::Value(instance) => Some(instance),
        };
        let repeat_open = phase.repeat_open.as_ref().ok_or_else(|| {
            ManifestError::Invalid("run phase is missing a repeat-open policy".to_owned())
        })?;
        let valid_repeat_open = match &repeat_open.strategy {
            RepeatOpenStrategy::ReuseSandbox => {
                repeat_open.window_app_ids.is_none() && instance.is_some()
            }
            RepeatOpenStrategy::ActivateWindow => {
                repeat_open.window_app_ids.is_some() && instance.is_none()
            }
            RepeatOpenStrategy::Independent => {
                repeat_open.window_app_ids.is_none() && instance.is_none()
            }
        };
        if !valid_repeat_open {
            return Err(ManifestError::Invalid(
                "repeat-open strategy does not match its window IDs or instance configuration"
                    .to_owned(),
            ));
        }
        if let Some(window_app_ids) = &repeat_open.window_app_ids {
            Self::validate_unique_strings(window_app_ids, "window app IDs")?;
            if window_app_ids.is_empty() {
                return Err(ManifestError::Invalid(
                    "window app ID list must not be empty".to_owned(),
                ));
            }
            for app_id in window_app_ids {
                Self::require_safe_name(app_id, "window app ID")?;
            }
        }
        if let Nullable::Value(gamepad) = &phase.gamepad {
            let event_number = gamepad.event.strip_prefix("event");
            let valid_event = event_number.is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
            });
            if !valid_event
                || gamepad.serial.is_empty()
                || !gamepad
                    .serial
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_+.-".contains(&byte))
            {
                return Err(ManifestError::Invalid(
                    "gamepad identity is invalid".to_owned(),
                ));
            }
        }
        if let Some(instance) = instance {
            Self::require_absolute_path(&instance.runner, "instance runner")?;
            Self::require_absolute_path(&instance.active_key, "active instance key")?;
            if instance.active_key
                != format!(
                    "/run/current-system/sw/share/managed-apps/{}/{}.key",
                    phase.id, phase.entry
                )
            {
                return Err(ManifestError::Invalid(
                    "active instance key path does not match the run identity".to_owned(),
                ));
            }
            Self::require_store_executable(&instance.nix_store, "nix-store executable")?;
            if instance.key.len() != 24
                || !instance
                    .key
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            {
                return Err(ManifestError::Invalid(
                    "instance key must be 24 lowercase hexadecimal characters".to_owned(),
                ));
            }
            if instance.commands.is_empty() {
                return Err(ManifestError::Invalid(
                    "instance command allowlist must not be empty".to_owned(),
                ));
            }
            let mut command_set = BTreeSet::new();
            for command in &instance.commands {
                Self::validate_strings(command, "instance command")?;
                if command.is_empty() || command[0].is_empty() {
                    return Err(ManifestError::Invalid(
                        "instance allowlist contains an empty command".to_owned(),
                    ));
                }
                Self::require_absolute_path(&command[0], "instance command executable")?;
                if !command_set.insert(command) {
                    return Err(ManifestError::Invalid(
                        "instance command allowlist contains duplicates".to_owned(),
                    ));
                }
            }
            Self::validate_store_roots(&instance.runtime_roots, "runtime roots")?;
            for path in [&instance.runner, &instance.nix_store, &phase.command[0]] {
                let root = Self::store_object(path)?;
                if !instance
                    .runtime_roots
                    .iter()
                    .any(|candidate| candidate == root)
                {
                    return Err(ManifestError::Invalid(
                        "runtime roots do not cover the launcher runtime".to_owned(),
                    ));
                }
            }
            if !instance.commands.contains(&phase.command) {
                return Err(ManifestError::Invalid(
                    "run command is absent from the instance allowlist".to_owned(),
                ));
            }
            if let Some(aliases) = &phase.alias_commands {
                if aliases
                    .values()
                    .any(|command| !instance.commands.contains(command))
                {
                    return Err(ManifestError::Invalid(
                        "alias command is absent from the instance allowlist".to_owned(),
                    ));
                }
            }
        }
        if let Some(aliases) = &phase.alias_commands {
            for (name, command) in aliases {
                Self::require_safe_name(name, "alias name")?;
                Self::validate_strings(command, "alias command")?;
                if command.is_empty() || command[0].is_empty() {
                    return Err(ManifestError::Invalid(
                        "alias command must include an executable".to_owned(),
                    ));
                }
                Self::require_absolute_path(&command[0], "alias executable")?;
            }
        }
        if let Some(home_dirs) = &phase.home_dirs {
            Self::validate_unique_strings(home_dirs, "home directories")?;
            for directory in home_dirs {
                Self::require_relative_path(directory, "home directory")?;
            }
        }
        if let Some(schemes) = &phase.schemes {
            Self::validate_unique_strings(schemes, "schemes")?;
            for scheme in schemes {
                Self::require_safe_name(scheme, "scheme")?;
            }
        }
        if let Some(transfers) = &phase.transfers {
            Self::validate_unique_strings(transfers, "transfers")?;
            if transfers
                .iter()
                .any(|purpose| purpose != "import" && purpose != "export")
            {
                return Err(ManifestError::Invalid(
                    "transfer list contains an unsupported purpose".to_owned(),
                ));
            }
        }
        if let Nullable::Value(seccomp) = &phase.seccomp {
            Self::require_absolute_path(seccomp, "seccomp filter")?;
        }
        Ok(())
    }

    fn validate_repeat_open_identity(run: &Value) -> Result<(), ManifestError> {
        let object = run
            .as_object()
            .ok_or_else(|| ManifestError::Invalid("run phase must be an object".to_owned()))?;
        let Some(repeat_open) = object.get("repeatOpen") else {
            return Err(ManifestError::Invalid(
                "run phase is missing a repeat-open policy".to_owned(),
            ));
        };
        if repeat_open.get("strategy").and_then(Value::as_str) != Some("reuse-sandbox") {
            return Ok(());
        }
        let instance = object
            .get("instance")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                ManifestError::Invalid("reuse-sandbox requires an instance".to_owned())
            })?;
        let key = instance
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| ManifestError::Invalid("instance key is missing".to_owned()))?;
        let mut identity = run.clone();
        let identity = identity
            .as_object_mut()
            .ok_or_else(|| ManifestError::Invalid("run phase must be an object".to_owned()))?;
        identity.remove("instance");
        identity.remove("enabledEntryCount");
        identity.remove("command");
        identity.insert(
            "repeatOpenCommands".to_owned(),
            instance.get("commands").cloned().ok_or_else(|| {
                ManifestError::Invalid("instance commands are missing".to_owned())
            })?,
        );
        identity.insert(
            "repeatOpenRuntimeRoots".to_owned(),
            instance.get("runtimeRoots").cloned().ok_or_else(|| {
                ManifestError::Invalid("instance runtime roots are missing".to_owned())
            })?,
        );
        let digest = Sha256::digest(
            to_vec(&identity).map_err(|error| ManifestError::Json(error.to_string()))?,
        );
        let calculated = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if key != &calculated[..24] {
            return Err(ManifestError::Invalid(
                "instance key does not match the run-plan identity".to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_mount(mount: &Mount) -> Result<(), ManifestError> {
        Self::require_identifier(&mount.id, "mount id")?;
        Self::require_identifier(&mount.owner, "mount owner")?;
        Self::require_absolute_path(&mount.target, "mount target")?;
        if mount.reason.trim().is_empty() || Self::has_control(&mount.reason) {
            return Err(ManifestError::Invalid("mount reason is invalid".to_owned()));
        }
        let valid_source = matches!(
            (&mount.kind, &mount.source),
            (MountKind::Tmpfs, MountSource::Null(()))
                | (MountKind::Grant, MountSource::Grant(_))
                | (
                    MountKind::Kernel
                        | MountKind::Volume
                        | MountKind::Closure
                        | MountKind::Link
                        | MountKind::Generated
                        | MountKind::Socket
                        | MountKind::Executable
                        | MountKind::Device,
                    MountSource::Text(_)
                )
        );
        if !valid_source {
            return Err(ManifestError::Invalid(
                "mount source does not match its mount kind".to_owned(),
            ));
        }
        if let MountSource::Text(source) = &mount.source {
            if source.is_empty() || source.contains('\0') {
                return Err(ManifestError::Invalid("mount source is empty".to_owned()));
            }
            match mount.kind {
                MountKind::Kernel => {
                    if !["cgroup", "dev", "proc", "store"].contains(&source.as_str()) {
                        return Err(ManifestError::Invalid(
                            "kernel mount source is unsupported".to_owned(),
                        ));
                    }
                }
                MountKind::Volume => {
                    Self::require_relative_path(source, "volume source")?;
                }
                MountKind::Link => {
                    if source.starts_with('/') {
                        Self::require_absolute_path(source, "mount source")?;
                    } else {
                        Self::require_relative_path(source, "mount source")?;
                    }
                }
                MountKind::Closure => Self::require_closure_view_path(source)?,
                MountKind::Executable | MountKind::Device => {
                    Self::require_absolute_path(source, "mount source")?;
                }
                MountKind::Generated => {
                    if !["passwd", "group", "xauth", "hosts", "resolv.conf"]
                        .contains(&source.as_str())
                    {
                        return Err(ManifestError::Invalid(
                            "generated mount source is unsupported".to_owned(),
                        ));
                    }
                }
                MountKind::Socket => {
                    if !["wayland", "pulse", "x11", "proxy"].contains(&source.as_str()) {
                        return Err(ManifestError::Invalid(
                            "socket mount source is unsupported".to_owned(),
                        ));
                    }
                }
                MountKind::Tmpfs | MountKind::Grant => {}
            }
        }
        Ok(())
    }

    fn require_closure_view_path(value: &str) -> Result<(), ManifestError> {
        Self::require_absolute_path(value, "closure view")?;
        let mut components = value.split('/');
        let valid = matches!(components.next(), Some(""))
            && matches!(components.next(), Some("nix"))
            && matches!(components.next(), Some("store"))
            && components
                .next()
                .is_some_and(|name| !name.is_empty() && name != "." && name != "..")
            && matches!(components.next(), Some("store"))
            && components.next().is_none();
        if !valid {
            return Err(ManifestError::Invalid(
                "closure source must be a store view directory".to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_store_roots(roots: &[String], field: &str) -> Result<(), ManifestError> {
        Self::validate_unique_strings(roots, field)?;
        if roots.is_empty() || roots.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(ManifestError::Invalid(format!(
                "{field} must be non-empty and sorted"
            )));
        }
        for root in roots {
            Self::require_absolute_path(root, field)?;
            Self::store_object(root)?;
            if root
                .strip_prefix("/nix/store/")
                .is_none_or(|name| name.contains('/'))
            {
                return Err(ManifestError::Invalid(format!(
                    "{field} must name complete store objects"
                )));
            }
        }
        Ok(())
    }

    fn require_store_executable(value: &str, field: &str) -> Result<(), ManifestError> {
        Self::require_absolute_path(value, field)?;
        Self::store_object(value)?;
        if !value.ends_with("/bin/nix-store") {
            return Err(ManifestError::Invalid(format!(
                "{field} must be a Nix store nix-store executable"
            )));
        }
        Ok(())
    }

    fn store_object(path: &str) -> Result<&str, ManifestError> {
        let Some(suffix) = path.strip_prefix("/nix/store/") else {
            return Err(ManifestError::Invalid(
                "runtime roots must name Nix store objects".to_owned(),
            ));
        };
        let Some(name) = suffix.split('/').next() else {
            return Err(ManifestError::Invalid(
                "runtime roots must name complete store objects".to_owned(),
            ));
        };
        if name.is_empty() || name == "." || name == ".." {
            return Err(ManifestError::Invalid(
                "runtime roots must name complete store objects".to_owned(),
            ));
        }
        Ok(&path[.."/nix/store/".len() + name.len()])
    }

    fn validate_grant(grant: &GrantSource) -> Result<(), ManifestError> {
        if grant.base != "HOME" {
            Self::require_absolute_path(&grant.base, "grant base")?;
        }
        Self::require_relative_path(&grant.path, "grant path")?;
        Self::require_safe_name(&grant.purpose, "grant purpose")?;
        if grant.reason.trim().is_empty() || Self::has_control(&grant.reason) {
            return Err(ManifestError::Invalid(
                "grant metadata is incomplete".to_owned(),
            ));
        }
        if let Nullable::Value(home) = &grant.target.home {
            Self::require_relative_path(home, "grant target")?;
            if grant.kind != GrantKind::Directory {
                return Err(ManifestError::Invalid(
                    "file grants cannot target a home directory".to_owned(),
                ));
            }
        }
        if let Nullable::Value(device) = &grant.device {
            let components = device.split_once(':');
            if components.is_none_or(|(major, minor)| {
                major.is_empty()
                    || minor.is_empty()
                    || !major.bytes().all(|byte| byte.is_ascii_digit())
                    || !minor.bytes().all(|byte| byte.is_ascii_digit())
            }) {
                return Err(ManifestError::Invalid(
                    "grant device number is invalid".to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn validate_conflict(conflict: &ConflictGrant) -> Result<(), ManifestError> {
        Self::validate_unique_strings(&conflict.ids, "conflicting grant ids")?;
        if conflict.ids.is_empty() {
            return Err(ManifestError::Invalid(
                "conflicting grant ids must not be empty".to_owned(),
            ));
        }
        for id in &conflict.ids {
            Self::require_identifier(id, "conflicting grant id")?;
        }
        Self::validate_grant(&conflict.source)
    }

    fn validate_strings(values: &[String], field: &str) -> Result<(), ManifestError> {
        if values.iter().any(|value| value.contains('\0')) {
            return Err(ManifestError::Invalid(format!(
                "{field} contains a NUL byte"
            )));
        }
        Ok(())
    }

    fn validate_unique_strings(values: &[String], field: &str) -> Result<(), ManifestError> {
        Self::validate_strings(values, field)?;
        if values.iter().any(String::is_empty)
            || values.iter().collect::<BTreeSet<_>>().len() != values.len()
        {
            return Err(ManifestError::Invalid(format!(
                "{field} contains empty or duplicate values"
            )));
        }
        Ok(())
    }

    fn require_identifier(value: &str, field: &str) -> Result<(), ManifestError> {
        if value.is_empty() || Self::has_control(value) {
            return Err(ManifestError::Invalid(format!("{field} is invalid")));
        }
        Ok(())
    }

    fn require_safe_name(value: &str, field: &str) -> Result<(), ManifestError> {
        let mut bytes = value.bytes();
        let first = bytes.next();
        let valid = first.is_some_and(|byte| byte.is_ascii_alphanumeric())
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
        if !valid {
            return Err(ManifestError::Invalid(format!("{field} is invalid")));
        }
        Ok(())
    }

    fn require_absolute_path(value: &str, field: &str) -> Result<(), ManifestError> {
        if !value.starts_with('/') || !Self::canonical_components(value, true) {
            return Err(ManifestError::Invalid(format!("{field} is not canonical")));
        }
        Ok(())
    }

    fn require_relative_path(value: &str, field: &str) -> Result<(), ManifestError> {
        if value.is_empty() || !Self::canonical_components(value, false) {
            return Err(ManifestError::Invalid(format!("{field} is not canonical")));
        }
        Ok(())
    }

    fn canonical_components(value: &str, absolute: bool) -> bool {
        if value.contains('\0') || Self::has_control(value) {
            return false;
        }
        if value == "/" {
            return absolute;
        }
        let body = if absolute {
            match value.strip_prefix('/') {
                Some(body) => body,
                None => return false,
            }
        } else {
            value
        };
        !body.is_empty()
            && body
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..")
    }

    fn has_control(value: &str) -> bool {
        value.chars().any(char::is_control)
    }
}

#[cfg(test)]
mod tests {
    use super::{ManifestError, ManifestValidator};
    use crate::{
        types::{AccessMode, MountKind, MountSource, PhaseKind},
        Nullable,
    };
    use serde_json::{from_value, json, to_vec, Value};
    use sha2::{Digest, Sha256};

    fn run_manifest() -> Value {
        json!({
            "run": {
                "version": 7,
                "id": "fixture-app",
                "entry": "app",
                "domain": "fixture-app",
                "phase": "run",
                "capabilities": [],
                "descriptors": ["stdin", "stdout", "stderr"],
                "namespaces": ["user", "pid", "ipc", "uts", "mount", "cgroup", "net"],
                "mounts": [
                    {
                        "id": "baseline:/tmp",
                        "owner": "baseline",
                        "kind": "tmpfs",
                        "source": null,
                        "target": "/tmp",
                        "access": "rw",
                        "reason": "private temporary area",
                        "presence": "required"
                    },
                    {
                        "id": "baseline:/nix/store",
                        "owner": "baseline",
                        "kind": "closure",
                        "source": "/nix/store/fixture-closure-view/store",
                        "target": "/nix/store",
                        "access": "ro",
                        "reason": "runtime closure",
                        "presence": "required"
                    }
                ],
                "environment": {"HOME": "/home/app", "LANG": "C.UTF-8"},
                "cwd": "/",
                "command": ["/nix/store/fixture/bin/app", "--open"],
                "enabled": true,
                "repeatOpen": {"strategy": "independent"},
                "required": {},
                "selected": {},
                "permissions": {},
                "reasons": {},
                "grants": {},
                "deny": [],
                "gamepad": null,
                "schemes": [],
                "transfers": [],
                "bypassGid": null,
                "homeDirs": [],
                "busProxy": null,
                "aliasCommands": {},
                "packageEnvironment": {},
                "instance": null,
                "seccomp": null,
                "conflictGrants": [],
                "logging": {"enabled": true, "maxBytes": 16777216, "level": "info", "format": "json"}
            }
        })
    }

    fn multi_backend_proxy() -> Value {
        json!({
            "backends": [
                {"name": "session", "address": {"kind": "session"}},
                {"name": "container", "address": {"kind": "unix", "address": "unix:path=/run/container/bus"}}
            ],
            "defaultBackend": "session",
            "routes": [{
                "name": {"kind": "namespace", "base": "org.example.Container"},
                "backend": "container"
            }],
            "deny": [],
            "aliases": [],
            "policy": {
                "see": [],
                "talk": [],
                "own": [{"kind": "pid_id", "base": "org.example.StatusNotifierItem"}],
                "calls": [{
                    "name": {"kind": "exact", "base": "org.freedesktop.portal.Desktop"},
                    "path": {"kind": "exact", "value": "/org/freedesktop/portal/desktop"},
                    "interface": "org.freedesktop.portal.OpenURI",
                    "member": "OpenURI"
                }],
                "broadcasts": [],
                "callbacks": [{
                    "sender": {"kind": "unique"},
                    "destination": {"kind": "namespace", "base": "org.example.Client"},
                    "path": {"kind": "exact", "value": "/org/example/Client"},
                    "interface": "org.example.Client",
                    "member": "OpenURL"
                }],
                "unicast_signals": [{
                    "sender": {"kind": "exact", "base": "org.example.Service"},
                    "destination": {"kind": "unique"},
                    "interface": "org.example.Service",
                    "member": "Changed"
                }]
            }
        })
    }

    fn set_reuse_key(input: &mut Value) {
        let run = input["run"].clone();
        let instance = run["instance"].clone();
        let mut identity = run;
        let identity = identity.as_object_mut().expect("run object");
        identity.remove("instance");
        identity.remove("enabledEntryCount");
        identity.remove("command");
        identity.insert(
            "repeatOpenCommands".to_owned(),
            instance["commands"].clone(),
        );
        identity.insert(
            "repeatOpenRuntimeRoots".to_owned(),
            instance["runtimeRoots"].clone(),
        );
        let digest = Sha256::digest(to_vec(&identity).expect("serialize identity"));
        let key = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        input["run"]["instance"]["key"] = json!(&key[..24]);
    }

    #[test]
    fn parses_run_plan_and_keeps_mount_contract_fields() {
        let input = run_manifest().to_string();
        let manifest = ManifestValidator::parse_json(&input).expect("valid run manifest");
        assert_eq!(manifest.run().phase, PhaseKind::Run);
        assert_eq!(manifest.run().mounts[0].kind, MountKind::Tmpfs);
        assert_eq!(manifest.run().mounts[0].source, MountSource::Null(()));
        assert_eq!(manifest.run().mounts[1].target, "/nix/store");
        assert_eq!(manifest.run().mounts[1].access, AccessMode::ReadOnly);
    }

    #[test]
    fn parses_optional_enabled_entry_count_for_startup_timings() {
        let mut input = run_manifest();
        input["run"]["enabledEntryCount"] = json!(7);
        let manifest =
            ManifestValidator::parse_json(&input.to_string()).expect("valid enabled entry count");
        assert_eq!(manifest.run().enabled_entry_count, Some(7));
    }

    #[test]
    fn rejects_missing_or_unknown_manifest_fields() {
        let mut missing = run_manifest();
        missing["run"]
            .as_object_mut()
            .expect("object")
            .remove("mounts");
        assert!(matches!(
            ManifestValidator::parse_json(&missing.to_string()),
            Err(ManifestError::Invalid(_))
        ));

        let mut unknown = run_manifest();
        unknown["run"]["surprise"] = json!(true);
        assert!(matches!(
            ManifestValidator::parse_json(&unknown.to_string()),
            Err(ManifestError::Invalid(_))
        ));
    }

    #[test]
    fn validates_typed_bus_proxy_backends_routes_and_pid_id_policy() {
        let mut input = run_manifest();
        input["run"]["busProxy"] = multi_backend_proxy();
        let parsed = ManifestValidator::parse_json(&input.to_string()).expect("valid proxy plan");
        assert_eq!(
            parsed.run().bus_proxy,
            Nullable::Value(from_value(multi_backend_proxy()).expect("typed proxy plan"))
        );

        let mut missing_backend = input.clone();
        missing_backend["run"]["busProxy"]["routes"][0]["backend"] = json!("missing");
        assert!(ManifestValidator::parse_json(&missing_backend.to_string()).is_err());

        let mut unknown_field = input.clone();
        unknown_field["run"]["busProxy"]["policy"]["extra"] = json!([]);
        assert!(ManifestValidator::parse_json(&unknown_field.to_string()).is_err());

        let mut malformed_pid_id = input.clone();
        malformed_pid_id["run"]["busProxy"]["policy"]["own"][0]["base"] = json!("org.example.*");
        assert!(ManifestValidator::parse_json(&malformed_pid_id.to_string()).is_err());

        let mut invalid_method = input.clone();
        invalid_method["run"]["busProxy"]["policy"]["calls"][0]["member"] = json!("Bad-Method");
        assert!(ManifestValidator::parse_json(&invalid_method.to_string()).is_err());

        let mut invalid_path = input;
        invalid_path["run"]["busProxy"]["policy"]["calls"][0]["path"]["value"] =
            json!("/bad//path");
        assert!(ManifestValidator::parse_json(&invalid_path.to_string()).is_err());

        let mut invalid_callback = run_manifest();
        invalid_callback["run"]["busProxy"] = multi_backend_proxy();
        invalid_callback["run"]["busProxy"]["policy"]["callbacks"][0]["member"] = json!("Open-URL");
        assert!(ManifestValidator::parse_json(&invalid_callback.to_string()).is_err());

        let mut invalid_signal_destination = run_manifest();
        invalid_signal_destination["run"]["busProxy"] = multi_backend_proxy();
        invalid_signal_destination["run"]["busProxy"]["policy"]["unicast_signals"][0]
            ["destination"] = json!({"kind": "unique", "base": "org.example.Client"});
        assert!(ManifestValidator::parse_json(&invalid_signal_destination.to_string()).is_err());
    }

    #[test]
    fn rejects_pre_v7_plans_and_legacy_closure_file_sources() {
        for version in [1, 2, 3, 4, 5, 6] {
            let mut old_version = run_manifest();
            old_version["run"]["version"] = json!(version);
            assert!(ManifestValidator::parse_json(&old_version.to_string()).is_err());
        }

        for source in [
            "/nix/store/fixture-closure/store-paths",
            "/nix/store/fixture-closure-view",
            "/nix/store/fixture-closure-view/other",
            "/tmp/fixture-closure-view/store",
        ] {
            let mut invalid = run_manifest();
            invalid["run"]["mounts"][1]["source"] = json!(source);
            assert!(
                ManifestValidator::parse_json(&invalid.to_string()).is_err(),
                "{source}"
            );
        }
    }

    #[test]
    fn validates_required_logging_settings_and_limits() {
        let mut missing = run_manifest();
        missing["run"]
            .as_object_mut()
            .expect("run object")
            .remove("logging");
        assert!(ManifestValidator::parse_json(&missing.to_string()).is_err());

        for max_bytes in [json!(4095), json!(1073741825), json!(4096.5), json!("4096")] {
            let mut invalid = run_manifest();
            invalid["run"]["logging"]["maxBytes"] = max_bytes;
            assert!(ManifestValidator::parse_json(&invalid.to_string()).is_err());
        }

        let mut unknown = run_manifest();
        unknown["run"]["logging"]["path"] = json!("/tmp/log");
        assert!(ManifestValidator::parse_json(&unknown.to_string()).is_err());

        let mut disabled = run_manifest();
        disabled["run"]["logging"]["enabled"] = json!(false);
        ManifestValidator::parse_json(&disabled.to_string()).expect("disabled logging is valid");

        for (field, value) in [("level", json!("verbose")), ("format", json!("plain"))] {
            let mut invalid = run_manifest();
            invalid["run"]["logging"][field] = value;
            assert!(ManifestValidator::parse_json(&invalid.to_string()).is_err());
        }
    }

    #[test]
    fn rejects_noncanonical_or_duplicate_mount_targets() {
        let mut invalid_path = run_manifest();
        invalid_path["run"]["mounts"][0]["target"] = json!("/tmp/../escape");
        assert!(ManifestValidator::parse_json(&invalid_path.to_string()).is_err());

        let mut duplicate = run_manifest();
        duplicate["run"]["mounts"][1]["target"] = json!("/tmp");
        assert!(ManifestValidator::parse_json(&duplicate.to_string()).is_err());
    }

    #[test]
    fn rejects_mount_kind_source_mismatch_and_wrong_phase_position() {
        let mut mismatch = run_manifest();
        mismatch["run"]["mounts"][0]["kind"] = json!("device");
        assert!(ManifestValidator::parse_json(&mismatch.to_string()).is_err());

        let mut wrong_phase = run_manifest();
        wrong_phase["run"]["phase"] = json!("bootstrap");
        assert!(ManifestValidator::parse_json(&wrong_phase.to_string()).is_err());
    }

    #[test]
    fn rejects_a_reuse_command_outside_its_allowlist() {
        let mut input = run_manifest();
        input["run"]["repeatOpen"] = json!({"strategy": "reuse-sandbox"});
        input["run"]["instance"] = json!({
            "runner": "/nix/store/runner/bin/app-instance-runner",
            "key": "0123456789abcdef01234567",
            "commands": [["/nix/store/fixture/bin/other"]],
            "activeKey": "/run/current-system/sw/share/managed-apps/fixture-app/app.key",
            "nixStore": "/nix/store/nix/bin/nix-store",
            "runtimeRoots": ["/nix/store/fixture", "/nix/store/nix", "/nix/store/runner"]
        });
        set_reuse_key(&mut input);
        assert!(ManifestValidator::parse_json(&input.to_string()).is_err());
    }

    #[test]
    fn verifies_reuse_identity_and_allows_the_declared_command_variants() {
        let mut input = run_manifest();
        input["run"]["repeatOpen"] = json!({"strategy": "reuse-sandbox"});
        input["run"]["instance"] = json!({
            "runner": "/nix/store/runner/bin/app-instance-runner",
            "key": "000000000000000000000000",
            "commands": [
                ["/nix/store/fixture/bin/app", "--open"],
                ["/nix/store/fixture/bin/app", "--second-open"]
            ],
            "activeKey": "/run/current-system/sw/share/managed-apps/fixture-app/app.key",
            "nixStore": "/nix/store/nix/bin/nix-store",
            "runtimeRoots": ["/nix/store/fixture", "/nix/store/nix", "/nix/store/runner"]
        });
        set_reuse_key(&mut input);
        ManifestValidator::parse_json(&input.to_string()).expect("valid reuse plan");

        input["run"]["command"] = json!(["/nix/store/fixture/bin/app", "--second-open"]);
        ManifestValidator::parse_json(&input.to_string())
            .expect("invocation command is excluded from the build identity");

        input["run"]["permissions"]["display"] = json!("wayland");
        assert!(ManifestValidator::parse_json(&input.to_string()).is_err());
    }

    #[test]
    fn rejects_invalid_repeat_open_combinations() {
        for repeat_open in [
            json!({"strategy": "activate-window"}),
            json!({"strategy": "activate-window", "windowAppIds": []}),
            json!({"strategy": "activate-window", "windowAppIds": ["editor", "editor"]}),
            json!({"strategy": "independent", "windowAppIds": ["editor"]}),
            json!({"strategy": "unknown"}),
        ] {
            let mut input = run_manifest();
            input["run"]["repeatOpen"] = repeat_open;
            assert!(ManifestValidator::parse_json(&input.to_string()).is_err());
        }
    }

    #[test]
    fn accepts_each_mount_kind_with_its_contract_source_shape() {
        let cases = [
            ("tmpfs", json!(null)),
            ("kernel", json!("proc")),
            ("kernel", json!("cgroup")),
            ("volume", json!("fixture-app")),
            ("closure", json!("/nix/store/fixture-closure-view/store")),
            ("link", json!("usr/bin")),
            ("generated", json!("passwd")),
            (
                "grant",
                json!({
                    "base": "HOME",
                    "path": "Documents",
                    "kind": "directory",
                    "mode": "rw",
                    "purpose": "import",
                    "reason": "contract test",
                    "share": null,
                    "target": {"home": null},
                    "device": null
                }),
            ),
            ("socket", json!("wayland")),
            ("executable", json!("/nix/store/fixture/bin/app")),
            ("device", json!("/dev/kvm")),
        ];
        let mut input = run_manifest();
        let mounts = cases
            .iter()
            .enumerate()
            .map(|(index, (kind, source))| {
                json!({
                    "id": format!("contract:{index}"),
                    "owner": "baseline",
                    "kind": kind,
                    "source": source,
                    "target": format!("/contract/mount-{index}"),
                    "access": "ro",
                    "reason": "contract test",
                    "presence": "required"
                })
            })
            .collect::<Vec<_>>();
        input["run"]["mounts"] = json!(mounts);
        let manifest = ManifestValidator::parse_json(&input.to_string())
            .expect("all supported mount shapes are valid");
        assert_eq!(manifest.run().mounts.len(), cases.len());
    }

    #[test]
    fn validates_optional_bootstrap_phase_schema_and_identity() {
        let mut run = run_manifest();
        let mut bootstrap = run["run"].clone();
        bootstrap["phase"] = json!("bootstrap");
        bootstrap["command"] = json!(["/nix/store/runtime-shell/bin/bash", "-ec", "true"]);
        bootstrap["generation"] = json!("a".repeat(64));
        bootstrap["roots"] = json!(["/nix/store/fixture-root"]);
        for field in [
            "enabled",
            "repeatOpen",
            "required",
            "selected",
            "reasons",
            "deny",
            "gamepad",
            "schemes",
            "transfers",
            "bypassGid",
            "homeDirs",
            "aliasCommands",
            "packageEnvironment",
            "instance",
            "seccomp",
            "conflictGrants",
            "logging",
        ] {
            bootstrap.as_object_mut().expect("object").remove(field);
        }
        run["bootstrap"] = bootstrap;
        let manifest = ManifestValidator::parse_json(&run.to_string())
            .expect("bootstrap identity and phase schema match");
        assert_eq!(
            manifest.bootstrap().expect("bootstrap phase").phase,
            PhaseKind::Bootstrap
        );

        for roots in [
            json!([]),
            json!(["/nix/store/z", "/nix/store/a"]),
            json!(["/nix/store/a/child"]),
            json!(["/tmp/outside"]),
        ] {
            let mut invalid_roots = run_manifest();
            let mut invalid_bootstrap = invalid_roots["run"].clone();
            invalid_bootstrap["phase"] = json!("bootstrap");
            invalid_bootstrap["command"] = json!(["/nix/store/runtime-shell/bin/bash"]);
            invalid_bootstrap["generation"] = json!("a".repeat(64));
            invalid_bootstrap["roots"] = roots.clone();
            for field in [
                "enabled",
                "repeatOpen",
                "required",
                "selected",
                "reasons",
                "deny",
                "gamepad",
                "schemes",
                "transfers",
                "bypassGid",
                "homeDirs",
                "aliasCommands",
                "packageEnvironment",
                "instance",
                "seccomp",
                "conflictGrants",
                "logging",
            ] {
                invalid_bootstrap
                    .as_object_mut()
                    .expect("object")
                    .remove(field);
            }
            invalid_roots["bootstrap"] = invalid_bootstrap;
            assert!(ManifestValidator::parse_json(&invalid_roots.to_string()).is_err());
        }
    }
}
