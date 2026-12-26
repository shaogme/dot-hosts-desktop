use crate::types::{DispatcherConfig, ManagedEntry};
use serde_json::from_slice;
use std::{
    collections::BTreeMap,
    fs,
    io::{Error, ErrorKind, Result},
    path::Path,
};

pub(super) struct ConfigLoader;

impl ConfigLoader {
    pub(super) fn load(path: &str) -> Result<DispatcherConfig> {
        if !Path::new(path).is_absolute() || path.contains('\0') {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "configuration path must be absolute",
            ));
        }
        let contents = fs::read(path)?;
        Self::parse(&contents)
    }

    fn parse(contents: &[u8]) -> Result<DispatcherConfig> {
        let config: DispatcherConfig = from_slice(contents)
            .map_err(|error| Error::new(ErrorKind::InvalidData, error.to_string()))?;
        Self::validate(&config)?;
        Ok(config)
    }

    fn validate(config: &DispatcherConfig) -> Result<()> {
        if config.version != 4 {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "unsupported configuration version",
            ));
        }
        if config.result_path_namespace != "caller-sandbox" {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "unsupported managed result path namespace",
            ));
        }
        if let Some(command) = &config.fallback_command {
            Self::validate_command(command, "fallback command")?;
        }
        for (app_id, entry) in &config.registry {
            if !app_id.starts_with("managed-app-filechooser-") || app_id.contains('\0') {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "registry contains an invalid managed app id",
                ));
            }
            if app_id != &format!("managed-app-filechooser-{}-{}", entry.app_id, entry.entry) {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "registry app identity does not match its entry",
                ));
            }
            Self::validate_entry(entry)?;
        }
        Ok(())
    }

    fn validate_entry(entry: &ManagedEntry) -> Result<()> {
        Self::validate_component(&entry.app_id, "application ID")?;
        Self::validate_component(&entry.entry, "entry")?;
        Self::validate_absolute(&entry.home, "entry HOME", true)?;
        Self::validate_component(&entry.domain, "domain")?;
        let mut mappings = BTreeMap::new();
        let home_source = format!("HOME/.sandboxes/{}", entry.domain);
        Self::insert_mapping(&mut mappings, &entry.home, &home_source)?;
        for grant in &entry.grants {
            Self::validate_absolute(&grant.internal, "grant internal path", true)?;
            if grant.base != "HOME" {
                Self::validate_absolute(&grant.base, "grant base", false)?;
            }
            Self::validate_relative(&grant.path, "grant path", true)?;
            if grant.mode != "ro" && grant.mode != "rw" {
                return Err(Error::new(ErrorKind::InvalidData, "invalid grant mode"));
            }
            if grant.kind != "file" && grant.kind != "directory" {
                return Err(Error::new(ErrorKind::InvalidData, "invalid grant kind"));
            }
            let source = format!("{}/{}", grant.base, grant.path);
            Self::insert_mapping(&mut mappings, &grant.internal, &source)?;
        }
        Ok(())
    }

    fn validate_command(command: &[String], label: &str) -> Result<()> {
        let Some(executable) = command.first() else {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("{label} must not be empty"),
            ));
        };
        Self::validate_absolute(executable, label, false)?;
        if command.iter().any(|argument| argument.contains('\0')) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("{label} contains a NUL byte"),
            ));
        }
        Ok(())
    }

    fn validate_absolute(value: &str, label: &str, canonical: bool) -> Result<()> {
        if !value.starts_with('/') || value.contains('\0') || value.chars().any(char::is_control) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("{label} must be an absolute path"),
            ));
        }
        if canonical && value != "/" {
            Self::validate_relative(&value[1..], label, false)?;
        }
        Ok(())
    }

    fn validate_relative(value: &str, label: &str, empty_allowed: bool) -> Result<()> {
        if value.contains('\0') || value.chars().any(char::is_control) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("{label} contains a control character"),
            ));
        }
        if value.is_empty() && empty_allowed {
            return Ok(());
        }
        if value.is_empty()
            || value
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("{label} must be a canonical path"),
            ));
        }
        Ok(())
    }

    fn validate_component(value: &str, label: &str) -> Result<()> {
        if value.is_empty()
            || value == "."
            || value == ".."
            || value.contains('/')
            || value.contains('\0')
            || value.chars().any(char::is_control)
        {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("{label} must be one safe path component"),
            ));
        }
        Ok(())
    }

    fn insert_mapping(
        mappings: &mut BTreeMap<String, String>,
        internal: &str,
        source: &str,
    ) -> Result<()> {
        if let Some(existing) = mappings.insert(internal.to_owned(), source.to_owned()) {
            if existing != source {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "ambiguous internal grant prefix",
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::ConfigLoader;
    use serde_json::{json, to_vec, Value};
    use std::io::ErrorKind;

    fn config_json() -> Value {
        json!({
            "version": 4,
            "resultPathNamespace": "caller-sandbox",
            "registry": {
                "managed-app-filechooser-demo-app": {
                    "appId": "demo",
                    "entry": "app",
                    "domain": "demo",
                    "home": "/home/app",
                    "grants": [{
                        "internal": "/grants/input",
                        "base": "HOME",
                        "path": "Documents/input.txt",
                        "mode": "ro",
                        "kind": "file"
                    }]
                }
            },
            "fallbackCommand": ["/nix/store/demo/bin/fallback", "--fixed"],
            "capabilities": {
                "multiple": true,
                "directory": true,
                "save": true,
                "initialDirectory": true
            }
        })
    }

    #[test]
    fn accepts_version_four_and_fallback_command() {
        let contents = to_vec(&config_json()).expect("valid test JSON");
        assert!(ConfigLoader::parse(&contents).is_ok());
    }

    #[test]
    fn rejects_unknown_fields_and_versions() {
        let mut value = config_json();
        value["unexpected"] = json!(true);
        let contents = to_vec(&value).expect("valid test JSON");
        assert_eq!(
            ConfigLoader::parse(&contents)
                .expect_err("unknown fields must be rejected")
                .kind(),
            ErrorKind::InvalidData
        );

        let mut value = config_json();
        value["version"] = json!(3);
        let contents = to_vec(&value).expect("valid test JSON");
        assert_eq!(
            ConfigLoader::parse(&contents)
                .expect_err("version three must be rejected")
                .kind(),
            ErrorKind::InvalidData
        );

        let mut value = config_json();
        value["version"] = json!(2);
        let contents = to_vec(&value).expect("valid test JSON");
        assert_eq!(
            ConfigLoader::parse(&contents)
                .expect_err("unknown versions must be rejected")
                .kind(),
            ErrorKind::InvalidData
        );

        let mut value = config_json();
        value["resultPathNamespace"] = json!("host");
        let contents = to_vec(&value).expect("valid test JSON");
        assert_eq!(
            ConfigLoader::parse(&contents)
                .expect_err("only the caller sandbox namespace is supported")
                .kind(),
            ErrorKind::InvalidData
        );

        let mut value = config_json();
        value["clientCommand"] = json!(["/nix/store/demo/bin/managed-filechooser-client"]);
        let contents = to_vec(&value).expect("valid test JSON");
        assert_eq!(
            ConfigLoader::parse(&contents)
                .expect_err("old client command field must be rejected")
                .kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn rejects_ambiguous_grants_and_invalid_modes() {
        let mut value = config_json();
        value["registry"]["managed-app-filechooser-demo-app"]["grants"][0]["internal"] =
            json!("/home/app");
        let contents = to_vec(&value).expect("valid test JSON");
        assert!(ConfigLoader::parse(&contents).is_err());

        let mut value = config_json();
        value["registry"]["managed-app-filechooser-demo-app"]["grants"][0]["mode"] =
            json!("read-write-ish");
        let contents = to_vec(&value).expect("valid test JSON");
        assert!(ConfigLoader::parse(&contents).is_err());
    }
}
