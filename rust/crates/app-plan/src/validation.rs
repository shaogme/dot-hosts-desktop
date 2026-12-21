use crate::types::{
    ConflictGrant, GrantKind, GrantSource, Mount, MountKind, MountSource, Nullable, PhaseKind,
    PhasePlan, RawManifest,
};
use serde_json::{from_str, from_value, Map, Value};
use std::collections::BTreeSet;
use thiserror::Error;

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
    "singleInstance",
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
    "services",
    "aliasCommands",
    "packageEnvironment",
    "instance",
    "seccomp",
    "conflictGrants",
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
    "services",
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
        let value: Value =
            from_str(input).map_err(|error| ManifestError::Json(error.to_string()))?;
        let root = value
            .as_object()
            .ok_or_else(|| ManifestError::Invalid("manifest must be an object".to_owned()))?;
        Self::validate_root_fields(root)?;

        let run_value = root
            .get("run")
            .ok_or_else(|| ManifestError::Invalid("missing run phase".to_owned()))?;
        Self::require_fields(run_value, RUN_FIELDS, &["enabledEntryCount"], "run")?;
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
        Ok(Manifest {
            run: manifest.run,
            bootstrap: manifest.bootstrap,
        })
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
        if phase.version != 3 {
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
            || phase.services.is_none()
            || phase.generation.is_none()
            || phase.roots.is_none()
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
        let roots = phase.roots.as_deref().unwrap_or_default();
        Self::validate_unique_strings(roots, "bootstrap roots")?;
        if roots.is_empty() || roots.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(ManifestError::Invalid(
                "bootstrap roots must be non-empty and sorted".to_owned(),
            ));
        }
        for root in roots {
            Self::require_absolute_path(root, "bootstrap root")?;
            let Some(name) = root.strip_prefix("/nix/store/") else {
                return Err(ManifestError::Invalid(
                    "bootstrap roots must be Nix store paths".to_owned(),
                ));
            };
            if name.contains('/') {
                return Err(ManifestError::Invalid(
                    "bootstrap roots must name complete store objects".to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn validate_run_fields(phase: &PhasePlan) -> Result<(), ManifestError> {
        if phase.enabled != Some(true)
            || phase.single_instance.is_none()
            || phase.required.is_none()
            || phase.selected.is_none()
            || phase.permissions.is_none()
            || phase.reasons.is_none()
            || phase.grants.is_none()
            || phase.deny.is_none()
            || phase.schemes.is_none()
            || phase.transfers.is_none()
            || phase.home_dirs.is_none()
            || phase.services.is_none()
            || phase.alias_commands.is_none()
            || phase.package_environment.is_none()
            || phase.conflict_grants.is_none()
        {
            return Err(ManifestError::Invalid(
                "run phase is missing a policy field".to_owned(),
            ));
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

    fn validate_run_commands(phase: &PhasePlan) -> Result<(), ManifestError> {
        let instance = match &phase.instance {
            Nullable::Null(()) => None,
            Nullable::Value(instance) => Some(instance),
        };
        if phase.single_instance != Some(instance.is_some()) {
            return Err(ManifestError::Invalid(
                "single-instance flag does not match instance configuration".to_owned(),
            ));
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
            for command in &instance.commands {
                Self::validate_strings(command, "instance command")?;
                if command.is_empty() || command[0].is_empty() {
                    return Err(ManifestError::Invalid(
                        "instance allowlist contains an empty command".to_owned(),
                    ));
                }
                Self::require_absolute_path(&command[0], "instance command executable")?;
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
    use crate::types::{AccessMode, MountKind, MountSource, PhaseKind};
    use serde_json::{json, Value};

    fn run_manifest() -> Value {
        json!({
            "run": {
                "version": 3,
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
                "singleInstance": false,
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
                "services": {},
                "aliasCommands": {},
                "packageEnvironment": {},
                "instance": null,
                "seccomp": null,
                "conflictGrants": []
            }
        })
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
    fn rejects_pre_v3_plans_and_legacy_closure_file_sources() {
        for version in [1, 2] {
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
    fn rejects_a_single_instance_command_outside_its_allowlist() {
        let mut input = run_manifest();
        input["run"]["singleInstance"] = json!(true);
        input["run"]["instance"] = json!({
            "runner": "/nix/store/runner/bin/app-instance-runner",
            "key": "0123456789abcdef01234567",
            "commands": [["/nix/store/fixture/bin/other"]]
        });
        assert!(ManifestValidator::parse_json(&input.to_string()).is_err());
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
            "singleInstance",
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
                "singleInstance",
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
