use super::ManifestError;
use crate::types::{
    AccessMode, ConflictGrant, GrantKind, GrantSource, Mount, MountKind, MountSource, Nullable,
};
use std::collections::BTreeSet;

pub(super) struct MountValidator;

impl MountValidator {
    pub(super) fn validate_mount(mount: &Mount) -> Result<(), ManifestError> {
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
                | (MountKind::DocumentPortal, MountSource::Text(_))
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
                MountKind::DocumentPortal => {
                    if source != "doc"
                        || mount.target != "/run/user/@uid@/doc"
                        || mount.access != AccessMode::ReadWrite
                    {
                        return Err(ManifestError::Invalid(
                            "document portal mount must use the current runtime doc view"
                                .to_owned(),
                        ));
                    }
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

    pub(super) fn validate_store_roots(roots: &[String], field: &str) -> Result<(), ManifestError> {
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

    pub(super) fn require_store_executable(value: &str, field: &str) -> Result<(), ManifestError> {
        Self::require_absolute_path(value, field)?;
        Self::store_object(value)?;
        if !value.ends_with("/bin/nix-store") {
            return Err(ManifestError::Invalid(format!(
                "{field} must be a Nix store nix-store executable"
            )));
        }
        Ok(())
    }

    pub(super) fn store_object(path: &str) -> Result<&str, ManifestError> {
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

    pub(super) fn validate_grant(grant: &GrantSource) -> Result<(), ManifestError> {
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

    pub(super) fn validate_conflict(conflict: &ConflictGrant) -> Result<(), ManifestError> {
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

    pub(super) fn validate_strings(values: &[String], field: &str) -> Result<(), ManifestError> {
        if values.iter().any(|value| value.contains('\0')) {
            return Err(ManifestError::Invalid(format!(
                "{field} contains a NUL byte"
            )));
        }
        Ok(())
    }

    pub(super) fn validate_unique_strings(
        values: &[String],
        field: &str,
    ) -> Result<(), ManifestError> {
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

    pub(super) fn require_identifier(value: &str, field: &str) -> Result<(), ManifestError> {
        if value.is_empty() || Self::has_control(value) {
            return Err(ManifestError::Invalid(format!("{field} is invalid")));
        }
        Ok(())
    }

    pub(super) fn require_safe_name(value: &str, field: &str) -> Result<(), ManifestError> {
        let mut bytes = value.bytes();
        let first = bytes.next();
        let valid = first.is_some_and(|byte| byte.is_ascii_alphanumeric())
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
        if !valid {
            return Err(ManifestError::Invalid(format!("{field} is invalid")));
        }
        Ok(())
    }

    pub(super) fn require_absolute_path(value: &str, field: &str) -> Result<(), ManifestError> {
        if !value.starts_with('/') || !Self::canonical_components(value, true) {
            return Err(ManifestError::Invalid(format!("{field} is not canonical")));
        }
        Ok(())
    }

    pub(super) fn require_relative_path(value: &str, field: &str) -> Result<(), ManifestError> {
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

    pub(super) fn has_control(value: &str) -> bool {
        value.chars().any(char::is_control)
    }
}
