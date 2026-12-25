use crate::{
    config::ConfigLoader,
    filesystem::{FileSystem, RequestResultFile},
    request::{PortalArgumentParser, RequestValidator},
    types::{ChooserRequest, DispatcherConfig, ManagedEntry, PortalArguments},
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rustix::process::getuid;
use serde_json::to_vec;
use shlex::split;
use std::{
    env,
    fs::symlink_metadata,
    io::{Error, ErrorKind, Result},
    os::unix::fs::{FileTypeExt, MetadataExt},
    os::unix::process::CommandExt,
    process::Command,
};

pub(super) struct Dispatcher;

impl Dispatcher {
    pub(super) fn run() -> Result<()> {
        let (config_path, portal_values) = Self::parse_cli()?;
        let config = ConfigLoader::load(&config_path)?;
        let request = PortalArgumentParser::parse(&portal_values)?;
        let debug = request.debug;
        if let Err(error) = RequestValidator::validate(&request, &config.capabilities) {
            return Err(Self::contextual_error(error, debug));
        }
        let result = Self::route(config, request, &portal_values);
        result.map_err(|error| Self::contextual_error(error, debug))
    }

    fn parse_cli() -> Result<(String, Vec<String>)> {
        let values = env::args().skip(1).collect::<Vec<_>>();
        if values.len() < 3 || values[0] != "--config" || values[2] != "--" {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "usage: managed-filechooser-dispatcher --config CONFIG -- PORTAL-ARG-1 ... PORTAL-ARG-7",
            ));
        }
        Ok((values[1].clone(), values[3..].to_vec()))
    }

    fn route(
        config: DispatcherConfig,
        request: PortalArguments,
        portal_values: &[String],
    ) -> Result<()> {
        if !request.app_id.starts_with("managed-app-filechooser-") {
            return Self::run_fallback(&config, portal_values);
        }
        let (registered_id, _) = request.app_id.rsplit_once('-').ok_or_else(|| {
            Error::new(
                ErrorKind::PermissionDenied,
                "managed caller has no active session",
            )
        })?;
        let entry = config.registry.get(registered_id).ok_or_else(|| {
            Error::new(
                ErrorKind::PermissionDenied,
                "managed caller is not registered",
            )
        })?;
        let session_id = Self::session_id(&request.app_id).ok_or_else(|| {
            Error::new(
                ErrorKind::PermissionDenied,
                "managed caller has no active session",
            )
        })?;
        Self::run_managed(&config, entry, session_id, &request)
    }

    fn run_fallback(config: &DispatcherConfig, portal_values: &[String]) -> Result<()> {
        let Some(command) = &config.fallback_command else {
            return Err(Error::new(
                ErrorKind::NotFound,
                "no host chooser is configured",
            ));
        };
        let mut process = Command::new(&command[0]);
        process.args(&command[1..]).args(portal_values);
        let error = process.exec();
        Err(error)
    }

    fn run_managed(
        config: &DispatcherConfig,
        entry: &ManagedEntry,
        session_id: &str,
        request: &PortalArguments,
    ) -> Result<()> {
        Self::validate_endpoint(session_id)?;
        let terminal = Self::terminal_command()?;
        let host_home = env::var("HOME").map_err(|_| {
            Error::new(ErrorKind::InvalidInput, "host HOME is missing or not UTF-8")
        })?;
        let state = FileSystem::state_directory(&host_home, &entry.domain)?;
        let result_file = RequestResultFile::create(&state)?;
        let initial_path = if config.capabilities.initial_directory
            && FileSystem::initial_path_allowed(entry, &request.initial_path)
        {
            request.initial_path.clone()
        } else {
            entry.home.clone()
        };
        let mode = if request.save {
            "save"
        } else if request.directory {
            "directory"
        } else {
            "open"
        };
        let token = Self::request_token(ChooserRequest {
            app_id: entry.app_id.clone(),
            entry: entry.entry.clone(),
            session_id: session_id.to_owned(),
            request_id: result_file.id().to_owned(),
            mode: mode.to_owned(),
            multiple: request.multiple,
            path: initial_path,
            result: format!(
                "{}/.local/state/managed-app-filechooser/{}",
                entry.home,
                result_file.id()
            ),
        })?;
        let mut command = Command::new(&terminal[0]);
        command.args(&terminal[1..]);
        command
            .arg(&config.client_command[0])
            .args(&config.client_command[1..])
            .arg(format!("--managed-filechooser-request={token}"));
        let status = command.status()?;
        if !status.success() {
            return Err(Error::new(
                ErrorKind::Interrupted,
                format!("chooser was cancelled or failed (exit status {})", status),
            ));
        }
        let selected = result_file.read_lines()?;
        RequestValidator::validate_result_count(request, selected.len())?;
        let mut resolved = Vec::with_capacity(selected.len());
        for path in selected {
            resolved.push(FileSystem::validate_selection(
                entry,
                &host_home,
                &path,
                request.directory,
                request.save,
            )?);
        }
        FileSystem::write_output(&request.output_path, &resolved)
    }

    fn terminal_command() -> Result<Vec<String>> {
        let value = env::var("TERMCMD")
            .map_err(|_| Error::new(ErrorKind::NotFound, "terminal command is missing"))?;
        let command = split(&value).ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidInput,
                "terminal command has invalid quoting",
            )
        })?;
        if command.is_empty() {
            return Err(Error::new(
                ErrorKind::NotFound,
                "terminal command is missing",
            ));
        }
        if command.iter().any(|argument| argument.contains('\0')) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "terminal command contains a NUL byte",
            ));
        }
        Ok(command)
    }

    fn request_token(request: ChooserRequest) -> Result<String> {
        let json = to_vec(&request)
            .map_err(|error| Error::new(ErrorKind::InvalidData, error.to_string()))?;
        Ok(URL_SAFE_NO_PAD.encode(json))
    }

    fn session_id(app_id: &str) -> Option<&str> {
        let (registered, session_id) = app_id.rsplit_once('-')?;
        if !registered.starts_with("managed-app-filechooser-")
            || session_id.len() != 32
            || !session_id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        Some(session_id)
    }

    fn endpoint_path(session_id: &str) -> String {
        format!(
            "/run/user/{}/managed-app-filechooser/{session_id}/endpoint.sock",
            getuid().as_raw()
        )
    }

    fn validate_endpoint(session_id: &str) -> Result<()> {
        let endpoint = Self::endpoint_path(session_id);
        let metadata = symlink_metadata(&endpoint)?;
        if !metadata.file_type().is_socket()
            || metadata.uid() != getuid().as_raw()
            || metadata.mode() & 0o777 != 0o600
        {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "active FileChooser endpoint has unsafe metadata",
            ));
        }
        Ok(())
    }

    fn contextual_error(error: Error, debug: bool) -> Error {
        if debug {
            Error::new(error.kind(), format!("request dispatch failed: {error}"))
        } else {
            error
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Dispatcher;
    use crate::types::ChooserRequest;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use serde_json::{from_slice, Value};

    #[test]
    fn request_token_is_unpadded_url_safe_json_with_adapter_fields() {
        let token = Dispatcher::request_token(ChooserRequest {
            app_id: "demo".to_owned(),
            entry: "app".to_owned(),
            session_id: "0123456789abcdef0123456789abcdef".to_owned(),
            request_id: "fedcba9876543210fedcba9876543210".to_owned(),
            mode: "open".to_owned(),
            multiple: true,
            path: "/home/app".to_owned(),
            result:
                "/home/app/.local/state/managed-app-filechooser/0123456789abcdef0123456789abcdef"
                    .to_owned(),
        })
        .expect("request token should serialize");
        assert!(!token.contains('='));
        let json = URL_SAFE_NO_PAD
            .decode(token)
            .expect("request token should be base64url");
        let request: Value = from_slice(&json).expect("request token should contain JSON");
        assert_eq!(request["mode"], "open");
        assert_eq!(request["appId"], "demo");
        assert_eq!(request["entry"], "app");
        assert_eq!(request["sessionId"], "0123456789abcdef0123456789abcdef");
        assert_eq!(request["requestId"], "fedcba9876543210fedcba9876543210");
        assert_eq!(request["multiple"], true);
        assert_eq!(request["path"], "/home/app");
        assert_eq!(
            request["result"],
            "/home/app/.local/state/managed-app-filechooser/0123456789abcdef0123456789abcdef"
        );
    }

    #[test]
    fn extracts_only_a_well_formed_active_session_suffix() {
        assert_eq!(
            Dispatcher::session_id(
                "managed-app-filechooser-firefox-app-0123456789abcdef0123456789abcdef"
            ),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            Dispatcher::session_id("managed-app-filechooser-firefox-app"),
            None
        );
        assert_eq!(
            Dispatcher::session_id(
                "managed-app-filechooser-firefox-app-0123456789ABCDEF0123456789ABCDEF"
            ),
            None
        );
    }
}
