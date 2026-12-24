use crate::types::{
    ExportRequest, FileChooserMode, FileChooserRequest, ImportedFile, PortalDocumentRequest,
    TransferEnvironment, TransferPurpose,
};
use app_plan::PhasePlan;
use app_safe_fs::{FsRoot, ObjectKind, PathExpectation, VerifiedPath, WalkOptions};
use rustix::{
    fd::OwnedFd,
    fs::{
        fstat, fsync, memfd_create, openat, renameat_with, seek, statat, unlinkat, AtFlags,
        FileType, MemfdFlags, Mode, OFlags, RenameFlags, SeekFrom,
    },
    io::{dup, read, write, Errno},
    process::getuid,
    rand::{getrandom, GetRandomFlags},
};
use std::{
    env::temp_dir,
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
    chooser_path: String,
}

impl TransferService {
    pub fn new(chooser_path: String) -> Self {
        Self { chooser_path }
    }

    pub fn chooser_request(
        &self,
        purpose: TransferPurpose,
        mode: FileChooserMode,
        initial_path: String,
        inherited_environment: &[(String, String)],
    ) -> FileChooserRequest {
        FileChooserRequest {
            purpose,
            mode,
            initial_path,
            environment: TransferEnvironment::filter(inherited_environment)
                .approved_values()
                .to_vec(),
        }
    }

    pub fn run_file_chooser(
        &self,
        phase: &PhasePlan,
        request: &FileChooserRequest,
    ) -> Result<String> {
        Self::require_allowed(phase, &request.purpose)?;
        let result_file = ChooserResultFile::create()?;
        let environment = TransferEnvironment::filter(&request.environment);
        let mut command = Command::new(&self.chooser_path);
        command
            .arg("--mode")
            .arg(match request.mode {
                FileChooserMode::File => "file",
                FileChooserMode::Directory => "directory",
            })
            .arg("--initial-path")
            .arg(&request.initial_path)
            .arg("--result-file")
            .arg(&result_file.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env_clear()
            .envs(
                environment
                    .approved_values()
                    .iter()
                    .map(|(name, value)| (name, value)),
            );
        let status = command.status()?;
        if !status.success() {
            return Err(Error::new(
                ErrorKind::Interrupted,
                "file selection cancelled",
            ));
        }
        let metadata = fstat(&result_file.descriptor)?;
        let path_metadata = statat(
            result_file.directory.descriptor(),
            result_file.name.as_str(),
            AtFlags::SYMLINK_NOFOLLOW,
        )?;
        if FileType::from_raw_mode(metadata.st_mode) != FileType::RegularFile
            || metadata.st_uid != getuid().as_raw()
            || metadata.st_nlink != 1
            || metadata.st_mode & 0o077 != 0
            || path_metadata.st_dev != metadata.st_dev
            || path_metadata.st_ino != metadata.st_ino
            || FileType::from_raw_mode(path_metadata.st_mode) != FileType::RegularFile
        {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "chooser result file changed identity",
            ));
        }
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let length = read(&result_file.descriptor, &mut buffer)?;
            if length == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..length]);
            if bytes.len() > 1024 * 1024 {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "file chooser result is too large",
                ));
            }
        }
        if bytes.is_empty() {
            return Err(Error::new(
                ErrorKind::Interrupted,
                "file selection cancelled",
            ));
        }
        let selected = String::from_utf8(bytes).map_err(|_| {
            Error::new(
                ErrorKind::InvalidData,
                "file chooser returned invalid UTF-8",
            )
        })?;
        let selected = selected.strip_suffix('\n').unwrap_or(&selected);
        if !selected.starts_with('/')
            || selected.is_empty()
            || selected.contains(['\n', '\r'])
            || selected.chars().any(char::is_control)
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "file chooser must return exactly one absolute UTF-8 path",
            ));
        }
        Ok(selected.to_owned())
    }

    fn confirm_export(
        &self,
        phase: &PhasePlan,
        source_path: &str,
        destination_path: &str,
        inherited_environment: &[(String, String)],
    ) -> Result<()> {
        Self::require_allowed(phase, &TransferPurpose::Export)?;
        let environment = TransferEnvironment::filter(inherited_environment);
        let status = Command::new(&self.chooser_path)
            .arg("--confirm-export")
            .arg("--source")
            .arg(source_path)
            .arg("--destination")
            .arg(destination_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env_clear()
            .envs(
                environment
                    .approved_values()
                    .iter()
                    .map(|(name, value)| (name, value)),
            )
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::Interrupted, "export cancelled"))
        }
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
        let filename = source_components
            .last()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "export source has no filename"))?;
        let parent_components = Self::optional_path_components(&request.destination_directory)?;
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
        Ok(Self::join_home_path(
            host_home.display_path(),
            &parent_components,
            filename,
        ))
    }

    pub fn export_interactive(
        &self,
        phase: &PhasePlan,
        private_home: &FsRoot,
        host_home: &FsRoot,
        inherited_environment: &[(String, String)],
    ) -> Result<String> {
        Self::require_allowed(phase, &TransferPurpose::Export)?;
        let source_path = self.run_file_chooser(
            phase,
            &self.chooser_request(
                TransferPurpose::Export,
                FileChooserMode::File,
                private_home.display_path().to_owned(),
                inherited_environment,
            ),
        )?;
        let source_relative = Self::relative_to_root(private_home, &source_path, false)?;
        let source_components = Self::path_components(&source_relative, false)?;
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
        let destination_path = self.run_file_chooser(
            phase,
            &self.chooser_request(
                TransferPurpose::Export,
                FileChooserMode::Directory,
                host_home.display_path().to_owned(),
                inherited_environment,
            ),
        )?;
        let destination_relative = Self::relative_to_root(host_home, &destination_path, true)?;
        let destination_components = Self::optional_path_components(&destination_relative)?;
        let destination_directory = if destination_components.is_empty() {
            host_home.display_path().to_owned()
        } else {
            host_home
                .walk(
                    &destination_components.join("/"),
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
                .display_path()
                .to_owned()
        };
        let filename = source_components
            .last()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "export source has no filename"))?;
        let destination = Self::join_home_path(&destination_directory, &[], filename);
        self.confirm_export(phase, &source_path, &destination, inherited_environment)?;
        self.export_file(
            phase,
            private_home,
            host_home,
            &ExportRequest {
                source_path: source_relative,
                destination_directory: destination_relative,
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

    fn optional_path_components(path: &str) -> Result<Vec<String>> {
        if path.is_empty() {
            Ok(Vec::new())
        } else {
            Self::path_components(path, false)
        }
    }

    fn relative_to_root(root: &FsRoot, selected: &str, allow_root: bool) -> Result<String> {
        if allow_root && selected == root.display_path() {
            return Ok(String::new());
        }
        let relative = selected
            .strip_prefix(root.display_path())
            .and_then(|suffix| suffix.strip_prefix('/'))
            .ok_or_else(|| {
                Error::new(ErrorKind::PermissionDenied, "selected path is outside HOME")
            })?;
        if relative.is_empty() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "file selection returned a directory",
            ));
        }
        Self::path_components(relative, false)?;
        Ok(relative.to_owned())
    }

    fn join_home_path(home: &str, directory: &[String], filename: &str) -> String {
        if directory.is_empty() {
            format!("{home}/{filename}")
        } else {
            format!("{home}/{}/{filename}", directory.join("/"))
        }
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

struct ChooserResultFile {
    directory: FsRoot,
    name: String,
    path: String,
    descriptor: OwnedFd,
}

impl ChooserResultFile {
    fn create() -> Result<Self> {
        let path = temp_dir();
        let path_text = path.to_str().ok_or_else(|| {
            Error::new(ErrorKind::InvalidInput, "temporary directory is not UTF-8")
        })?;
        let directory = FsRoot::open_absolute(path_text, None)?;
        loop {
            let name = format!(".managed-app-chooser-{}", TransferService::random_suffix()?);
            match openat(
                directory.descriptor(),
                name.as_str(),
                OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::from_raw_mode(0o600),
            ) {
                Ok(descriptor) => {
                    let result_path = format!("{}/{name}", directory.display_path());
                    return Ok(Self {
                        directory,
                        name,
                        path: result_path,
                        descriptor,
                    });
                }
                Err(Errno::EXIST) => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }
}

impl Drop for ChooserResultFile {
    fn drop(&mut self) {
        let _ = unlinkat(
            self.directory.descriptor(),
            self.name.as_str(),
            AtFlags::empty(),
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        types::{
            ExportRequest, FileChooserMode, FileChooserRequest, PortalDocumentRequest,
            TransferPurpose,
        },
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
            version: 8,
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
            FileChooserMode::File,
            "/home/user".to_owned(),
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
            .iter()
            .all(|(name, _)| name != "GTK_USE_PORTAL"));
        assert!(request
            .environment
            .iter()
            .all(|(name, _)| name != "AWS_SECRET_ACCESS_KEY"));
    }

    #[test]
    fn chooser_execution_filters_caller_environment_again() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        let chooser = directory.0.join("chooser.sh");
        write(
            &chooser,
            "#!/bin/sh\n[ \"${DISPLAY-}\" = \":test\" ] || exit 11\n[ -z \"${AWS_SECRET_ACCESS_KEY+x}\" ] || exit 12\n[ \"$1\" = --mode ] && [ \"$2\" = file ] || exit 13\n[ \"$3\" = --initial-path ] && [ \"$4\" = /tmp ] || exit 14\n[ \"$5\" = --result-file ] || exit 15\nprintf '/tmp/selected\\n' > \"$6\"\n",
        )?;
        set_permissions(&chooser, Permissions::from_mode(0o700))?;
        let service = TransferService::new(chooser.to_string_lossy().into_owned());
        let request = FileChooserRequest {
            purpose: TransferPurpose::Import,
            mode: FileChooserMode::File,
            initial_path: "/tmp".to_owned(),
            environment: vec![
                ("DISPLAY".to_owned(), ":test".to_owned()),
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
        create_dir(host.0.join("Exports"))?;
        write(private.0.join("source"), b"export bytes")?;
        let private_home = FsRoot::open_absolute(private.path(), None)?;
        let host_home = FsRoot::open_absolute(host.path(), None)?;
        let service = TransferService::new("/bin/false".to_owned());
        let request = ExportRequest {
            source_path: "source".to_owned(),
            destination_directory: "Exports".to_owned(),
        };
        let exported =
            service.export_file(&phase(&["export"]), &private_home, &host_home, &request)?;
        assert_eq!(read(exported)?, b"export bytes");
        write(private.0.join("existing"), b"replacement")?;
        write(host.0.join("Exports/existing"), b"original")?;
        let occupied = ExportRequest {
            source_path: "existing".to_owned(),
            ..request.clone()
        };
        assert!(service
            .export_file(&phase(&["export"]), &private_home, &host_home, &occupied)
            .is_err());
        assert_eq!(read(host.0.join("Exports/existing"))?, b"original");
        hard_link(private.0.join("source"), private.0.join("second-link"))?;
        let linked = ExportRequest {
            source_path: "second-link".to_owned(),
            ..request
        };
        assert!(service
            .export_file(&phase(&["export"]), &private_home, &host_home, &linked)
            .is_err());
        Ok(())
    }
}
