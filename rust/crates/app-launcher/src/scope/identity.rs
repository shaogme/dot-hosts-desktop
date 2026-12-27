use std::io::{Error, ErrorKind, Result};

const MAX_UNIT_NAME_BYTES: usize = 255;
pub const IDENTITY_MARKER: &str = "X-Dotbase-Managed-Identity=true";

pub struct ScopeIdentity {
    desktop_file_name: String,
    unit_name: String,
}

impl ScopeIdentity {
    pub fn new(application: &str, entry: &str, session_id: &str, nonce: &str) -> Result<Self> {
        Self::validate_identifier(application, "application id")?;
        Self::validate_identifier(entry, "entry name")?;
        Self::validate_session_id(session_id)?;
        Self::validate_nonce(nonce)?;
        let registry_id = format!("managed-app-filechooser-{application}-{entry}");
        let portal_app_id = format!("{registry_id}-{session_id}");
        let desktop_file_name = format!("{portal_app_id}.desktop");
        let unit_name = format!("app-dotbase-{portal_app_id}-u{nonce}.scope");
        if unit_name.len() > MAX_UNIT_NAME_BYTES {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "managed FileChooser unit name exceeds systemd limit",
            ));
        }
        if !Self::unit_matches_app_id(&unit_name, &portal_app_id) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "generated unit name does not match the managed identity format",
            ));
        }
        Ok(Self {
            desktop_file_name,
            unit_name,
        })
    }

    pub fn desktop_file_name(&self) -> &str {
        &self.desktop_file_name
    }

    pub fn unit_name(&self) -> &str {
        &self.unit_name
    }

    pub fn validate_name_max(&self, name_max: usize) -> Result<()> {
        if self.desktop_file_name.len() > name_max {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "managed desktop file name exceeds applications NAME_MAX",
            ));
        }
        Ok(())
    }

    pub fn unit_matches_app_id(unit_name: &str, portal_app_id: &str) -> bool {
        let prefix = format!("app-dotbase-{portal_app_id}-u");
        unit_name
            .strip_prefix(&prefix)
            .and_then(|value| value.strip_suffix(".scope"))
            .is_some_and(Self::valid_nonce)
    }

    pub fn validate_identifier(value: &str, label: &str) -> Result<()> {
        if value.is_empty()
            || value == "."
            || value == ".."
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("invalid managed {label}"),
            ));
        }
        Ok(())
    }

    pub fn validate_session_id(session_id: &str) -> Result<()> {
        if !Self::valid_session_id(session_id) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid FileChooser session ID",
            ));
        }
        Ok(())
    }

    pub fn valid_session_id(session_id: &str) -> bool {
        session_id.len() == 32
            && session_id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }

    fn validate_nonce(nonce: &str) -> Result<()> {
        if !Self::valid_nonce(nonce) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid managed unit nonce",
            ));
        }
        Ok(())
    }

    fn valid_nonce(nonce: &str) -> bool {
        nonce.len() == 16
            && nonce
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }

    pub fn stale_identity_file_name(file_name: &str) -> Option<&str> {
        let portal_app_id = file_name.strip_suffix(".desktop")?;
        let (registry_id, session_id) = portal_app_id.rsplit_once('-')?;
        if !registry_id.starts_with("managed-app-filechooser-")
            || !Self::valid_session_id(session_id)
        {
            return None;
        }
        Some(portal_app_id)
    }

    pub fn marked_unit(file_name: &str, content: &str) -> Option<String> {
        let portal_app_id = Self::stale_identity_file_name(file_name)?;
        let mut marker_count = 0;
        let mut unit_value = None;
        for line in content.lines() {
            if line == IDENTITY_MARKER {
                marker_count += 1;
            }
            if let Some(value) = line.strip_prefix("X-Dotbase-Unit=") {
                if unit_value.replace(value).is_some() {
                    return None;
                }
            }
        }
        let unit_name = unit_value?;
        if marker_count != 1 || !Self::unit_matches_app_id(unit_name, portal_app_id) {
            return None;
        }
        Some(unit_name.to_owned())
    }
}
