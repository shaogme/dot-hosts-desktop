use crate::types::{
    ExportRequest, FileChooserRequest, ImportedFile, PortalDocumentRequest, TransferEnvironment,
    TransferPurpose,
};
use app_plan::PhasePlan;
use app_safe_fs::{FsRoot, ObjectKind, PathExpectation, VerifiedPath, WalkOptions};
use rustix::{
    fd::OwnedFd,
    fs::{
        fsync, memfd_create, open, openat, renameat_with, seek, unlinkat, AtFlags, MemfdFlags,
        Mode, OFlags, RenameFlags, SeekFrom,
    },
    io::{dup, read, write},
    rand::{getrandom, GetRandomFlags},
};
use std::{
    io::{Error, ErrorKind, Result},
    process::{Command, Stdio},
};
use tracing::debug;

#[derive(Debug)]
pub struct PreparedImport {
    descriptor: OwnedFd,
    file: ImportedFile,
}

impl PreparedImport {
    pub fn descriptor(&self) -> &OwnedFd {
        &self.descriptor
    }

    pub fn file(&self) -> &ImportedFile {
        &self.file
    }
}

pub struct TransferService {
    selector_path: String,
}

impl TransferService {
    pub fn new(selector_path: String) -> Self {
        Self { selector_path }
    }

    pub fn chooser_request(
        &self,
        purpose: TransferPurpose,
        initial_path: Option<String>,
        inherited_environment: &[(String, String)],
    ) -> FileChooserRequest {
        let title = match purpose {
            TransferPurpose::Import => "Select a file to import",
            TransferPurpose::Export => "Select a file to export",
        };
        let mut environment = TransferEnvironment::filter(inherited_environment)
            .approved_values()
            .to_vec();
        environment.push(("GTK_USE_PORTAL".to_owned(), "0".to_owned()));
        FileChooserRequest {
            purpose,
            title: title.to_owned(),
            initial_path,
            environment,
        }
    }

    pub fn run_file_chooser(
        &self,
        phase: &PhasePlan,
        request: &FileChooserRequest,
    ) -> Result<String> {
        Self::require_allowed(phase, &request.purpose)?;
        let environment = TransferEnvironment::filter(&request.environment);
        let mut command = Command::new(&self.selector_path);
        command
            .arg("--file-selection")
            .arg(format!("--title={}", request.title))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_clear()
            .envs(
                environment
                    .approved_values()
                    .iter()
                    .map(|(name, value)| (name, value)),
            )
            .env("GTK_USE_PORTAL", "0");
        if let Some(initial_path) = &request.initial_path {
            command.arg(format!("--filename={initial_path}"));
        }
        let output = command.output()?;
        if !output.status.success() {
            return Err(Error::new(
                ErrorKind::Interrupted,
                "file selection cancelled",
            ));
        }
        let selected = String::from_utf8(output.stdout).map_err(|_| {
            Error::new(
                ErrorKind::InvalidData,
                "file chooser returned invalid UTF-8",
            )
        })?;
        let selected = selected.trim_end_matches('\n');
        if !selected.starts_with('/') {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "file chooser returned a non-local path",
            ));
        }
        Ok(selected.to_owned())
    }

    pub fn import_file(
        &self,
        phase: &PhasePlan,
        source_path: &str,
        target_name: &str,
        descriptor_index: usize,
    ) -> Result<PreparedImport> {
        debug!(message = "preparing granted file import");
        Self::require_allowed(phase, &TransferPurpose::Import)?;
        let source_path = Self::validate_absolute_import_path(source_path)?;
        let name = Self::validate_target_name(target_name)?;
        let root = FsRoot::open_absolute("/", None)?;
        let source = root.walk(
            source_path.trim_start_matches('/'),
            WalkOptions {
                allow_mount_crossing: true,
                create_missing_directories: false,
                require_directory: false,
                readable: true,
                expectation: PathExpectation {
                    owner: None,
                    mode: None,
                },
            },
        )?;
        Self::make_import(source, name, descriptor_index, "selected-file")
    }

    pub fn import_portal_document(
        &self,
        phase: &PhasePlan,
        request: &PortalDocumentRequest,
        descriptor_index: usize,
    ) -> Result<PreparedImport> {
        Self::require_allowed(phase, &TransferPurpose::Import)?;
        let runtime = request.runtime_directory.trim_end_matches('/');
        let prefix = format!("{runtime}/doc/");
        let relative = request.document_path.strip_prefix(&prefix).ok_or_else(|| {
            Error::new(
                ErrorKind::PermissionDenied,
                "not an XDG document-portal path",
            )
        })?;
        let components = Self::path_components(relative, false)?;
        if components.len() < 2 {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid XDG document-portal path",
            ));
        }
        let name = Self::validate_target_name(&request.target_name)?;
        let root = FsRoot::open_absolute("/", None)?;
        let source = root.walk(
            request.document_path.trim_start_matches('/'),
            WalkOptions {
                allow_mount_crossing: true,
                create_missing_directories: false,
                require_directory: false,
                readable: true,
                expectation: PathExpectation {
                    owner: None,
                    mode: None,
                },
            },
        )?;
        Self::make_import(source, name, descriptor_index, "portal-import")
    }

    pub fn random_import_name(prefix: &str) -> Result<String> {
        let prefix = Self::validate_target_name(prefix)?;
        Ok(format!("{prefix}-{}", Self::random_suffix()?))
    }

    pub fn export_file(
        &self,
        phase: &PhasePlan,
        private_home: &FsRoot,
        host_home: &FsRoot,
        request: &ExportRequest,
    ) -> Result<String> {
        Self::require_allowed(phase, &TransferPurpose::Export)?;
        let source_components = Self::path_components(&request.source_path, false)?;
        let source = private_home.walk(
            &source_components.join("/"),
            WalkOptions {
                allow_mount_crossing: false,
                create_missing_directories: false,
                require_directory: false,
                readable: true,
                expectation: PathExpectation {
                    owner: None,
                    mode: None,
                },
            },
        )?;
        if source.kind() != &ObjectKind::RegularFile || source.metadata().link_count != 1 {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "expected a single regular file",
            ));
        }
        let destination = request
            .destination_path
            .as_deref()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "missing export destination"))?;
        let destination_components = Self::path_components(destination, true)?;
        let (filename, parent_components) = destination_components
            .split_last()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "empty export destination"))?;
        let parent = if parent_components.is_empty() {
            dup(host_home.descriptor())?
        } else {
            dup(host_home
                .walk(
                    &parent_components.join("/"),
                    WalkOptions {
                        allow_mount_crossing: false,
                        create_missing_directories: false,
                        require_directory: true,
                        readable: true,
                        expectation: PathExpectation {
                            owner: None,
                            mode: None,
                        },
                    },
                )?
                .descriptor())?
        };
        let temporary_name = format!(".managed-export-{}", Self::random_suffix()?);
        let output = openat(
            &parent,
            temporary_name.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::from_raw_mode(0o600),
        )?;
        let copy_result = Self::copy_descriptor(source.descriptor(), &output);
        if let Err(error) = copy_result {
            let _ = unlinkat(&parent, temporary_name.as_str(), AtFlags::empty());
            return Err(error);
        }
        if let Err(error) = fsync(&output) {
            let _ = unlinkat(&parent, temporary_name.as_str(), AtFlags::empty());
            return Err(error.into());
        }
        if let Err(error) = renameat_with(
            &parent,
            temporary_name.as_str(),
            &parent,
            filename.as_str(),
            RenameFlags::NOREPLACE,
        ) {
            let _ = unlinkat(&parent, temporary_name.as_str(), AtFlags::empty());
            return Err(error.into());
        }
        if parent_components.is_empty() {
            Ok(format!("{}/{}", host_home.display_path(), filename))
        } else {
            Ok(format!(
                "{}/{}/{}",
                host_home.display_path(),
                parent_components.join("/"),
                filename
            ))
        }
    }

    pub fn export_interactive(
        &self,
        phase: &PhasePlan,
        private_home: &FsRoot,
        host_home: &FsRoot,
        application_id: &str,
    ) -> Result<String> {
        Self::require_allowed(phase, &TransferPurpose::Export)?;
        let input = open(
            "/dev/tty",
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )?;
        let output = open(
            "/dev/tty",
            OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )?;
        let source_path = Self::ask(
            &input,
            &output,
            "Export one file relative to the application's private HOME",
        )?;
        let destination_path = Self::ask(
            &input,
            &output,
            "New destination relative to your home directory",
        )?;
        let confirmation = Self::ask(
            &input,
            &output,
            &format!(
                "Copy {application_id} file {source_path:?} to {destination_path:?}? Type yes"
            ),
        )?;
        if confirmation != "yes" {
            return Err(Error::new(ErrorKind::Interrupted, "cancelled"));
        }
        self.export_file(
            phase,
            private_home,
            host_home,
            &ExportRequest {
                source_path,
                suggested_name: String::new(),
                destination_path: Some(destination_path),
            },
        )
    }

    fn make_import(
        source: VerifiedPath,
        target_name: &str,
        descriptor_index: usize,
        memfd_name: &str,
    ) -> Result<PreparedImport> {
        if source.kind() != &ObjectKind::RegularFile {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "expected a single regular file",
            ));
        }
        let descriptor = memfd_create(memfd_name, MemfdFlags::CLOEXEC)?;
        Self::copy_descriptor(source.descriptor(), &descriptor)?;
        seek(&descriptor, SeekFrom::Start(0))?;
        let display_name = target_name.to_owned();
        Ok(PreparedImport {
            descriptor,
            file: ImportedFile {
                descriptor_index,
                target_path: format!("/tmp/import/{target_name}"),
                display_name,
                source_path: Some(source.display_path().to_owned()),
                source_identity: Some(source.identity().clone()),
            },
        })
    }

    fn copy_descriptor(input: &OwnedFd, output: &OwnedFd) -> Result<()> {
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let length = read(input, &mut buffer[..])?;
            if length == 0 {
                return Ok(());
            }
            let mut written = 0;
            while written < length {
                let count = write(output, &buffer[written..length])?;
                if count == 0 {
                    return Err(Error::new(ErrorKind::WriteZero, "file copy stopped early"));
                }
                written += count;
            }
        }
    }

    fn validate_absolute_import_path(path: &str) -> Result<String> {
        if !path.starts_with('/') {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "file selection returned a non-local path",
            ));
        }
        let relative = path.strip_prefix('/').ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidInput,
                "file selection returned a non-local path",
            )
        })?;
        let components = Self::path_components(relative, true)?;
        if components
            .iter()
            .any(|component| component.starts_with('.'))
        {
            return Err(Error::new(ErrorKind::PermissionDenied, "private path"));
        }
        Ok(format!("/{}", components.join("/")))
    }

    fn validate_target_name(name: &str) -> Result<&str> {
        if name.is_empty()
            || name.starts_with('.')
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.chars().any(char::is_control)
        {
            return Err(Error::new(ErrorKind::InvalidInput, "invalid import name"));
        }
        Ok(name)
    }

    fn random_suffix() -> Result<String> {
        let mut random = [0_u8; 16];
        getrandom(&mut random, GetRandomFlags::empty())?;
        Ok(random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>())
    }

    fn path_components(path: &str, reject_private: bool) -> Result<Vec<String>> {
        let components = path.split('/').collect::<Vec<_>>();
        if components.iter().any(|component| {
            component.is_empty()
                || *component == "."
                || *component == ".."
                || component.chars().any(char::is_control)
                || (reject_private && component.starts_with('.'))
        }) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "noncanonical or private path",
            ));
        }
        Ok(components.into_iter().map(str::to_owned).collect())
    }

    fn ask(input: &OwnedFd, output: &OwnedFd, question: &str) -> Result<String> {
        Self::write_all(output, format!("{question}\n").as_bytes())?;
        let mut line = Vec::new();
        loop {
            let mut byte = [0_u8; 1];
            if read(input, &mut byte[..])? == 0 {
                return Err(Error::new(ErrorKind::UnexpectedEof, "terminal input ended"));
            }
            match byte[0] {
                b'\n' => break,
                b'\r' => {}
                _ => {
                    if line.len() == 4096 {
                        return Err(Error::new(
                            ErrorKind::InvalidInput,
                            "terminal input is too long",
                        ));
                    }
                    line.push(byte[0]);
                }
            }
        }
        String::from_utf8(line)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "terminal input is not UTF-8"))
    }

    fn write_all(output: &OwnedFd, bytes: &[u8]) -> Result<()> {
        let mut written = 0;
        while written < bytes.len() {
            let count = write(output, &bytes[written..])?;
            if count == 0 {
                return Err(Error::new(
                    ErrorKind::WriteZero,
                    "terminal write stopped early",
                ));
            }
            written += count;
        }
        Ok(())
    }

    fn require_allowed(phase: &PhasePlan, purpose: &TransferPurpose) -> Result<()> {
        let name = match purpose {
            TransferPurpose::Import => "import",
            TransferPurpose::Export => "export",
        };
        if phase
            .transfers
            .as_ref()
            .is_some_and(|transfers| transfers.iter().any(|candidate| candidate == name))
        {
            Ok(())
        } else {
            Err(Error::new(
                ErrorKind::PermissionDenied,
                "file transfer forbidden by policy",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        types::{ExportRequest, FileChooserRequest, PortalDocumentRequest, TransferPurpose},
        TransferService,
    };
    use app_plan::{Nullable, PhaseKind, PhasePlan};
    use app_safe_fs::FsRoot;
    use rustix::io::dup;
    use std::{
        collections::BTreeMap,
        env::temp_dir,
        fs::{
            create_dir, hard_link, read, remove_dir_all, set_permissions, write, File, Permissions,
        },
        io::{Read, Result},
        os::unix::fs::{symlink, PermissionsExt},
        path::PathBuf,
        process::id,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    struct TemporaryDirectory(PathBuf);

    impl TemporaryDirectory {
        fn new() -> Result<Self> {
            let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path = temp_dir().join(format!("app-transfer-{}-{sequence}", id()));
            create_dir(&path)?;
            Ok(Self(path))
        }

        fn path(&self) -> &str {
            self.0.to_str().expect("temporary path must be UTF-8")
        }
    }

    impl Drop for TemporaryDirectory {
        fn drop(&mut self) {
            let _ = remove_dir_all(&self.0);
        }
    }

    fn phase(transfers: &[&str]) -> PhasePlan {
        PhasePlan {
            version: 6,
            id: "test-app".to_owned(),
            entry: "app".to_owned(),
            domain: "test-domain".to_owned(),
            phase: PhaseKind::Run,
            capabilities: Vec::new(),
            descriptors: Vec::new(),
            namespaces: Vec::new(),
            mounts: Vec::new(),
            environment: BTreeMap::new(),
            cwd: "/".to_owned(),
            command: vec!["/bin/true".to_owned()],
            enabled_entry_count: None,
            enabled: None,
            repeat_open: None,
            required: None,
            selected: None,
            permissions: None,
            reasons: None,
            grants: None,
            deny: None,
            gamepad: Nullable::Null(()),
            schemes: None,
            transfers: Some(transfers.iter().map(|value| (*value).to_owned()).collect()),
            bypass_gid: Nullable::Null(()),
            home_dirs: None,
            bus_proxy: Nullable::Null(()),
            alias_commands: None,
            package_environment: None,
            instance: Nullable::Null(()),
            seccomp: Nullable::Null(()),
            conflict_grants: None,
            logging: None,
            generation: None,
            roots: None,
        }
    }

    fn imported_bytes(service: &TransferService, path: &str) -> Result<Vec<u8>> {
        let prepared = service.import_file(&phase(&["import"]), path, "imported.bin", 0)?;
        let mut file = File::from(dup(prepared.descriptor())?);
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    #[test]
    fn chooser_environment_contains_only_the_allowlist() {
        let service = TransferService::new("/bin/false".to_owned());
        let request = service.chooser_request(
            TransferPurpose::Import,
            Some("/home/user/file".to_owned()),
            &[
                ("DISPLAY".to_owned(), ":0".to_owned()),
                ("AWS_SECRET_ACCESS_KEY".to_owned(), "hidden".to_owned()),
            ],
        );
        assert!(request
            .environment
            .contains(&("DISPLAY".to_owned(), ":0".to_owned())));
        assert!(request
            .environment
            .contains(&("GTK_USE_PORTAL".to_owned(), "0".to_owned())));
        assert!(request
            .environment
            .iter()
            .all(|(name, _)| name != "AWS_SECRET_ACCESS_KEY"));
    }

    #[test]
    fn chooser_execution_filters_caller_environment_again() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        let selector = directory.0.join("selector.sh");
        write(
            &selector,
            "#!/bin/sh\n[ \"${DISPLAY-}\" = \":test\" ] || exit 11\n[ \"${GTK_USE_PORTAL-}\" = \"0\" ] || exit 12\n[ -z \"${AWS_SECRET_ACCESS_KEY+x}\" ] || exit 13\nprintf '/tmp/selected\\n'\n",
        )?;
        set_permissions(&selector, Permissions::from_mode(0o700))?;
        let service = TransferService::new(selector.to_string_lossy().into_owned());
        let request = FileChooserRequest {
            purpose: TransferPurpose::Import,
            title: "Select a file".to_owned(),
            initial_path: None,
            environment: vec![
                ("DISPLAY".to_owned(), ":test".to_owned()),
                ("GTK_USE_PORTAL".to_owned(), "1".to_owned()),
                ("AWS_SECRET_ACCESS_KEY".to_owned(), "secret".to_owned()),
            ],
        };
        assert_eq!(
            service.run_file_chooser(&phase(&["import"]), &request)?,
            "/tmp/selected"
        );
        Ok(())
    }

    #[test]
    fn import_copies_regular_files_and_rejects_hidden_or_symlink_sources() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        write(directory.0.join("source"), b"imported contents")?;
        write(directory.0.join(".secret"), b"private")?;
        symlink("source", directory.0.join("link"))?;
        let service = TransferService::new("/bin/false".to_owned());
        let source = directory.0.join("source");
        let source_path = source.to_str().expect("temporary path must be UTF-8");
        assert_eq!(imported_bytes(&service, source_path)?, b"imported contents");
        assert!(service
            .import_file(
                &phase(&["import"]),
                directory.0.join(".secret").to_str().unwrap(),
                "private",
                0
            )
            .is_err());
        assert!(service
            .import_file(
                &phase(&["import"]),
                directory.0.join("link").to_str().unwrap(),
                "link",
                0
            )
            .is_err());
        assert!(service
            .import_file(&phase(&[]), source_path, "source", 0)
            .is_err());
        Ok(())
    }

    #[test]
    fn portal_document_import_checks_root_and_copies_data() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        create_dir(directory.0.join("doc"))?;
        create_dir(directory.0.join("doc/document-id"))?;
        write(directory.0.join("doc/document-id/file"), b"portal bytes")?;
        let root = directory.path();
        let request = PortalDocumentRequest {
            runtime_directory: root.to_owned(),
            document_path: format!("{root}/doc/document-id/file"),
            target_name: "portal-file".to_owned(),
        };
        let service = TransferService::new("/bin/false".to_owned());
        let prepared = service.import_portal_document(&phase(&["import"]), &request, 2)?;
        let mut file = File::from(dup(prepared.descriptor())?);
        let mut contents = Vec::new();
        file.read_to_end(&mut contents)?;
        assert_eq!(contents, b"portal bytes");
        assert_eq!(prepared.file().descriptor_index, 2);
        let invalid = PortalDocumentRequest {
            document_path: format!("{root}/doc/../outside/file"),
            ..request
        };
        assert!(service
            .import_portal_document(&phase(&["import"]), &invalid, 0)
            .is_err());
        Ok(())
    }

    #[test]
    fn export_is_atomic_non_overwriting_and_rejects_hard_links() -> Result<()> {
        let private = TemporaryDirectory::new()?;
        let host = TemporaryDirectory::new()?;
        write(private.0.join("source"), b"export bytes")?;
        let private_home = FsRoot::open_absolute(private.path(), None)?;
        let host_home = FsRoot::open_absolute(host.path(), None)?;
        let service = TransferService::new("/bin/false".to_owned());
        let request = ExportRequest {
            source_path: "source".to_owned(),
            suggested_name: "suggested".to_owned(),
            destination_path: Some("copy".to_owned()),
        };
        let exported =
            service.export_file(&phase(&["export"]), &private_home, &host_home, &request)?;
        assert_eq!(read(exported)?, b"export bytes");
        write(host.0.join("existing"), b"original")?;
        let occupied = ExportRequest {
            destination_path: Some("existing".to_owned()),
            ..request.clone()
        };
        assert!(service
            .export_file(&phase(&["export"]), &private_home, &host_home, &occupied)
            .is_err());
        assert_eq!(read(host.0.join("existing"))?, b"original");
        hard_link(private.0.join("source"), private.0.join("second-link"))?;
        let linked = ExportRequest {
            source_path: "second-link".to_owned(),
            destination_path: Some("linked-copy".to_owned()),
            ..request
        };
        assert!(service
            .export_file(&phase(&["export"]), &private_home, &host_home, &linked)
            .is_err());
        Ok(())
    }
}
