use crate::{
    config::ConfigLoader,
    filesystem::{FileSystem, RequestResultFile},
    request::{PortalArgumentParser, RequestValidator},
    types::{CallerPath, ChooserMode, DispatcherConfig, ManagedEntry, PortalArguments},
};
use app_instance_protocol::{
    types::{FileChooserInvocation, PROTOCOL_VERSION},
    FileChooserTransport, LocalSocket,
};
use rustix::process::getuid;
use std::{
    env,
    fs::symlink_metadata,
    io::{Error, ErrorKind, Result},
    os::unix::fs::{FileTypeExt, MetadataExt},
    os::unix::process::CommandExt,
    path::Path,
    process::Command,
};

const MANAGED_APP_ID_PREFIX: &str = "managed-app-filechooser-";

pub struct ManagedFileChooser {
    config: DispatcherConfig,
}

pub struct ManagedChooserRequest {
    pub app_id: String,
    pub multiple: bool,
    pub directory: bool,
    pub save: bool,
    pub initial_path: Option<String>,
}

pub struct ManagedSelection {
    paths: Vec<String>,
}

pub enum ManagedChooserOutcome {
    Selected(ManagedSelection),
    Cancelled,
}

impl ManagedSelection {
    pub fn into_paths(self) -> Vec<String> {
        self.paths
    }
}

impl ManagedFileChooser {
    pub fn load(config_path: &str) -> Result<Self> {
        if !Path::new(config_path).is_absolute() || config_path.contains('\0') {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "configuration path must be absolute",
            ));
        }
        Ok(Self {
            config: ConfigLoader::load(config_path)?,
        })
    }

    pub fn is_managed_app_id(app_id: &str) -> bool {
        app_id.starts_with(MANAGED_APP_ID_PREFIX)
    }

    pub fn select(&self, request: ManagedChooserRequest) -> Result<ManagedChooserOutcome> {
        if !Self::is_managed_app_id(&request.app_id) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "caller is not a managed application",
            ));
        }
        let mut portal_request = PortalArguments {
            multiple: request.multiple,
            directory: request.directory,
            save: request.save,
            initial_path: request.initial_path.unwrap_or_default(),
            output_path: String::new(),
            debug: false,
            app_id: request.app_id,
        };
        RequestValidator::validate(&portal_request, &self.config.capabilities)?;
        let (registered_id, _) = portal_request.app_id.rsplit_once('-').ok_or_else(|| {
            Error::new(
                ErrorKind::PermissionDenied,
                "managed caller has no active session",
            )
        })?;
        let entry = self.config.registry.get(registered_id).ok_or_else(|| {
            Error::new(
                ErrorKind::PermissionDenied,
                "managed caller is not registered",
            )
        })?;
        let session_id = Dispatcher::session_id(&portal_request.app_id).ok_or_else(|| {
            Error::new(
                ErrorKind::PermissionDenied,
                "managed caller has no active session",
            )
        })?;
        if portal_request.initial_path.is_empty() {
            portal_request.initial_path.clone_from(&entry.home);
        }
        let selected = Dispatcher::run_managed(&self.config, entry, session_id, &portal_request)?;
        match selected {
            Some(paths) => Ok(ManagedChooserOutcome::Selected(ManagedSelection { paths })),
            None => Ok(ManagedChooserOutcome::Cancelled),
        }
    }

    pub fn run_cli() -> Result<()> {
        let (config_path, portal_values) = Dispatcher::parse_cli()?;
        let chooser = Self::load(&config_path)?;
        let request = PortalArgumentParser::parse(&portal_values)?;
        let debug = request.debug;
        if let Err(error) = RequestValidator::validate(&request, &chooser.config.capabilities) {
            return Err(Dispatcher::contextual_error(error, debug));
        }
        Dispatcher::route(&chooser.config, request, &portal_values)
            .map_err(|error| Dispatcher::contextual_error(error, debug))
    }
}

struct Dispatcher;

impl Dispatcher {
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
        config: &DispatcherConfig,
        request: PortalArguments,
        portal_values: &[String],
    ) -> Result<()> {
        if !ManagedFileChooser::is_managed_app_id(&request.app_id) {
            return Self::run_fallback(config, portal_values);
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
        match Self::run_managed(config, entry, session_id, &request)? {
            Some(paths) => FileSystem::write_output(
                &request.output_path,
                &paths.into_iter().map(CallerPath).collect::<Vec<_>>(),
            ),
            None => Err(Error::new(ErrorKind::Interrupted, "chooser was cancelled")),
        }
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
    ) -> Result<Option<Vec<String>>> {
        Self::validate_endpoint(session_id)?;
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
        let mode = ChooserMode::from_portal(request).as_str();
        let invocation = FileChooserInvocation {
            version: PROTOCOL_VERSION,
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
        };
        let connection = LocalSocket::connect(&Self::endpoint_path(session_id))?;
        FileChooserTransport::send_invocation(&connection, &invocation).map_err(|error| {
            Error::other(format!("send FileChooser invocation failed: {error}"))
        })?;
        let status = FileChooserTransport::receive_completion(&connection).map_err(|error| {
            Error::other(format!("receive FileChooser completion failed: {error}"))
        })?;
        if status == 1 {
            return Ok(None);
        }
        if status != 0 {
            return Err(Error::new(
                ErrorKind::Interrupted,
                format!("chooser was cancelled or failed (exit status {status})"),
            ));
        }
        let selected = result_file.read_lines()?;
        RequestValidator::validate_result_count(request, selected.len())?;
        let mut caller_paths = Vec::with_capacity(selected.len());
        for path in selected {
            caller_paths.push(FileSystem::validate_selection(
                entry,
                &host_home,
                &path,
                request.directory,
                request.save,
            )?);
        }
        Ok(Some(caller_paths.into_iter().map(|path| path.0).collect()))
    }

    fn session_id(app_id: &str) -> Option<&str> {
        let (registered, session_id) = app_id.rsplit_once('-')?;
        if !registered.starts_with(MANAGED_APP_ID_PREFIX)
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
    use std::{
        env::temp_dir,
        fs::{remove_file, write},
        path::PathBuf,
        process::id,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{ManagedChooserRequest, ManagedFileChooser};

    #[test]
    fn managed_app_identity_never_uses_the_host_fallback() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock should be after unix epoch")
            .as_nanos();
        let path: PathBuf = temp_dir().join(format!("managed-filechooser-api-{}-{stamp}", id()));
        let config = r#"{"version":4,"resultPathNamespace":"caller-sandbox","registry":{},"fallbackCommand":["/bin/true"],"capabilities":{"multiple":true,"directory":true,"save":true,"initialDirectory":true}}"#;
        write(&path, config).expect("managed chooser configuration should be created");
        let chooser = ManagedFileChooser::load(path.to_str().expect("temporary path is UTF-8"))
            .expect("managed chooser configuration should load");
        let request = ManagedChooserRequest {
            app_id: "managed-app-filechooser-missing-app-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                .to_owned(),
            multiple: false,
            directory: false,
            save: false,
            initial_path: None,
        };

        assert!(chooser.select(request).is_err());
        assert!(ManagedFileChooser::is_managed_app_id(
            "managed-app-filechooser-missing-app-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        ));
        assert!(!ManagedFileChooser::is_managed_app_id("ordinary.desktop"));
        remove_file(path).expect("temporary managed chooser configuration should be removed");
    }
}
