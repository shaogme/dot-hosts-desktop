use crate::types::PreparedArguments;
use app_plan::{GrantKind, MountKind, MountSource, PhasePlan};
use app_safe_fs::{FsRoot, VolumeHandle, VolumeRequest};
use app_transfer::{
    FileChooserMode, ImportedFile, PortalDocumentRequest, PreparedImport, RewriteEngine,
    RewriteGrant, RewriteOutcome, RewriteRequest, TransferPurpose, TransferService, UriClass,
};
use rustix::process::getuid;
use std::{
    env::current_dir,
    ffi::{OsStr, OsString},
    fs::symlink_metadata,
    io::{Error, ErrorKind, Result},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

pub(super) struct TransferController {
    service: TransferService,
    home_path: String,
    runtime_directory: String,
    inherited_environment: Vec<(String, String)>,
}

struct ImportContext<'a> {
    phase: &'a PhasePlan,
    grants: &'a [RewriteGrant],
    index: usize,
    allow_ungranted_import: bool,
}

enum NonUtf8Rewrite {
    Ready(OsString),
    ImportRequired,
}

impl TransferController {
    pub(super) fn new(
        chooser_path: String,
        home_path: String,
        runtime_directory: String,
        inherited_environment: Vec<(String, String)>,
    ) -> Self {
        Self {
            service: TransferService::new(chooser_path),
            home_path,
            runtime_directory,
            inherited_environment,
        }
    }

    pub(super) fn prepare(
        &self,
        phase: &PhasePlan,
        arguments: Vec<OsString>,
        mut imports: Vec<PreparedImport>,
        singleton: bool,
    ) -> Result<PreparedArguments> {
        if phase.entry != "app" {
            let instance_import_names = imports
                .iter()
                .map(|import| import.file().display_name.clone())
                .collect();
            return Ok(PreparedArguments {
                arguments,
                imports,
                instance_import_names,
            });
        }
        let grants = Self::rewrite_grants(phase, &self.home_path)?;
        let mut rewritten = Vec::with_capacity(arguments.len() + imports.len());
        let mut working_directory = None;
        for argument in arguments {
            let argument_working_directory = if Self::needs_working_directory(&argument) {
                if working_directory.is_none() {
                    working_directory = Self::resolve_working_directory(&argument, current_dir)?;
                }
                working_directory.as_deref()
            } else {
                None
            };
            let context = ImportContext {
                phase,
                grants: &grants,
                index: imports.len(),
                allow_ungranted_import: phase
                    .transfers
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .any(|purpose| purpose == "import"),
            };
            if let Some(rewrite) =
                self.rewrite_non_utf8(&argument, argument_working_directory, &context)?
            {
                match rewrite {
                    NonUtf8Rewrite::Ready(value) => rewritten.push(value),
                    NonUtf8Rewrite::ImportRequired => {
                        let imported =
                            self.import_argument(None, UriClass::LocalPath, context, singleton)?;
                        rewritten.push(Self::sandbox_import_path(imported.file(), singleton));
                        imports.push(imported);
                    }
                }
                continue;
            }
            let value = argument.to_str().ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidData,
                    "non-UTF-8 path cannot be authorized",
                )
            })?;
            let request = RewriteRequest {
                argument: value.to_owned(),
                working_directory: argument_working_directory.unwrap_or_default().to_owned(),
                runtime_directory: self.runtime_directory.clone(),
                grants: grants.clone(),
                allowed_schemes: phase.schemes.clone().unwrap_or_default(),
                allow_ungranted_import: context.allow_ungranted_import,
            };
            match RewriteEngine::rewrite(&request)? {
                RewriteOutcome::Ready(value) => rewritten.push(OsString::from(value.value)),
                RewriteOutcome::ImportRequired(value) => {
                    let index = imports.len();
                    let context = ImportContext {
                        phase,
                        grants: &grants,
                        index,
                        allow_ungranted_import: context.allow_ungranted_import,
                    };
                    let imported = self.import_argument(
                        Some(value.value),
                        value.classification,
                        context,
                        singleton,
                    )?;
                    rewritten.push(Self::sandbox_import_path(imported.file(), singleton));
                    imports.push(imported);
                }
            }
        }
        if rewritten.is_empty() {
            rewritten.extend(
                imports
                    .iter()
                    .map(|import| Self::sandbox_import_path(import.file(), singleton)),
            );
        }
        let instance_import_names = imports
            .iter()
            .map(|import| import.file().display_name.clone())
            .collect();
        Ok(PreparedArguments {
            arguments: rewritten,
            imports,
            instance_import_names,
        })
    }

    pub(super) fn import_from_chooser(
        &self,
        phase: &PhasePlan,
        index: usize,
        singleton: bool,
    ) -> Result<PreparedImport> {
        let request = self.service.chooser_request(
            TransferPurpose::Import,
            FileChooserMode::File,
            self.home_path.clone(),
            &self.inherited_environment,
        );
        let selected = self.service.run_file_chooser(phase, &request)?;
        let name = Self::target_import_name(index, &selected, singleton)?;
        self.service.import_file(phase, &selected, &name, index)
    }

    pub(super) fn export_interactive(&self, phase: &PhasePlan) -> Result<String> {
        let owner = getuid().as_raw();
        let host_home = FsRoot::open_absolute(&self.home_path, Some(owner))?;
        let private_home = Self::private_home(&host_home, phase, owner)?;
        self.service.export_interactive(
            phase,
            &private_home,
            &host_home,
            &self.inherited_environment,
        )
    }

    fn rewrite_grants(phase: &PhasePlan, home_path: &str) -> Result<Vec<RewriteGrant>> {
        phase
            .mounts
            .iter()
            .filter(|mount| mount.kind == MountKind::Grant)
            .map(|mount| {
                let MountSource::Grant(source) = &mount.source else {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "grant mount has no grant source",
                    ));
                };
                let host_path = if source.base == "HOME" {
                    format!("{}/{}", home_path.trim_end_matches('/'), source.path)
                } else {
                    format!("{}/{}", source.base.trim_end_matches('/'), source.path)
                };
                Ok(RewriteGrant {
                    host_path,
                    sandbox_target: mount.target.clone(),
                    is_directory: source.kind == GrantKind::Directory,
                })
            })
            .collect()
    }

    fn rewrite_non_utf8(
        &self,
        argument: &OsStr,
        working_directory: Option<&str>,
        context: &ImportContext<'_>,
    ) -> Result<Option<NonUtf8Rewrite>> {
        let Some(value) = argument.to_str() else {
            let bytes = argument.as_bytes();
            if bytes.first() == Some(&b'-') {
                return Ok(Some(NonUtf8Rewrite::Ready(argument.to_owned())));
            }
            let path_like = bytes.starts_with(b"/")
                || bytes.starts_with(b"./")
                || bytes.starts_with(b"../")
                || bytes.contains(&b'/')
                || symlink_metadata(argument).is_ok();
            if !path_like {
                return Ok(Some(NonUtf8Rewrite::Ready(argument.to_owned())));
            }
            let path = Self::canonical_non_utf8_path(bytes, working_directory)?;
            for grant in context.grants {
                let source = grant.host_path.as_bytes();
                if path == source
                    || (grant.is_directory
                        && path
                            .strip_prefix(source)
                            .is_some_and(|suffix| suffix.starts_with(b"/")))
                {
                    let suffix = &path[source.len()..];
                    let mut rewritten = grant.sandbox_target.as_bytes().to_vec();
                    rewritten.extend_from_slice(suffix);
                    return Ok(Some(NonUtf8Rewrite::Ready(OsString::from_vec(rewritten))));
                }
            }
            if context.allow_ungranted_import && symlink_metadata(argument).is_ok() {
                return Ok(Some(NonUtf8Rewrite::ImportRequired));
            }
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "non-UTF-8 path is outside grants",
            ));
        };
        if value.is_empty() {
            return Ok(Some(NonUtf8Rewrite::Ready(argument.to_owned())));
        }
        Ok(None)
    }

    fn canonical_non_utf8_path(path: &[u8], working_directory: Option<&str>) -> Result<Vec<u8>> {
        let absolute = if path.starts_with(b"/") {
            path.to_vec()
        } else if let Some(relative) = path.strip_prefix(b"./") {
            let working_directory = working_directory.ok_or_else(|| {
                Error::new(ErrorKind::InvalidData, "working directory is unavailable")
            })?;
            [working_directory.as_bytes(), b"/", relative].concat()
        } else if path.starts_with(b"../") {
            return Err(Error::new(ErrorKind::InvalidInput, "noncanonical path"));
        } else {
            let working_directory = working_directory.ok_or_else(|| {
                Error::new(ErrorKind::InvalidData, "working directory is unavailable")
            })?;
            [working_directory.as_bytes(), b"/", path].concat()
        };
        if absolute.iter().any(|byte| *byte < 0x20 || *byte == 0x7f) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "control character in argument",
            ));
        }
        if absolute
            .split(|byte| *byte == b'/')
            .skip(1)
            .any(|component| component.is_empty() || component == b"." || component == b"..")
        {
            return Err(Error::new(ErrorKind::InvalidInput, "noncanonical path"));
        }
        Ok(absolute)
    }

    fn needs_working_directory(argument: &OsStr) -> bool {
        let bytes = argument.as_bytes();
        if bytes.is_empty() || bytes.first() == Some(&b'-') || bytes.starts_with(b"/") {
            return false;
        }
        if let Some(value) = argument.to_str() {
            return !Self::has_uri_scheme(value);
        }
        bytes.starts_with(b"./")
            || bytes.starts_with(b"../")
            || bytes.contains(&b'/')
            || symlink_metadata(argument).is_ok()
    }

    fn has_uri_scheme(value: &str) -> bool {
        let Some(colon) = value.find(':') else {
            return false;
        };
        let boundary = value.find(['/', '?', '#']).unwrap_or(usize::MAX);
        if colon > boundary {
            return false;
        }
        let mut bytes = value[..colon].bytes();
        bytes
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
    }

    fn resolve_working_directory(
        argument: &OsStr,
        current_directory: impl FnOnce() -> Result<PathBuf>,
    ) -> Result<Option<String>> {
        if !Self::needs_working_directory(argument) {
            return Ok(None);
        }
        let path = current_directory()?
            .into_os_string()
            .into_string()
            .map_err(|_| Error::new(ErrorKind::InvalidData, "working directory is not UTF-8"))?;
        Ok(Some(path))
    }

    fn import_argument(
        &self,
        path: Option<String>,
        classification: UriClass,
        context: ImportContext<'_>,
        singleton: bool,
    ) -> Result<PreparedImport> {
        if classification == UriClass::PortalDocument {
            let path = path.ok_or_else(|| {
                Error::new(ErrorKind::InvalidInput, "missing portal document path")
            })?;
            let name = Self::target_import_name(context.index, &path, singleton)?;
            return self.service.import_portal_document(
                context.phase,
                &PortalDocumentRequest {
                    runtime_directory: self.runtime_directory.clone(),
                    document_path: path,
                    target_name: name,
                },
                context.index,
            );
        }
        if let Some(path) = path {
            let name = Self::target_import_name(context.index, &path, singleton)?;
            return self
                .service
                .import_file(context.phase, &path, &name, context.index);
        }
        let request = self.service.chooser_request(
            TransferPurpose::Import,
            FileChooserMode::File,
            self.home_path.clone(),
            &self.inherited_environment,
        );
        let selected = self.service.run_file_chooser(context.phase, &request)?;
        let selected_name = Self::target_import_name(context.index, &selected, singleton)?;
        self.service
            .import_file(context.phase, &selected, &selected_name, context.index)
    }

    fn selected_import_name(index: usize, path: &str) -> Result<String> {
        let name = Path::new(path)
            .file_name()
            .and_then(OsStr::to_str)
            .filter(|name| !name.is_empty() && !name.starts_with('.'))
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid import name"))?;
        Ok(format!("{index}-{name}"))
    }

    fn target_import_name(index: usize, path: &str, singleton: bool) -> Result<String> {
        if !singleton {
            return Self::selected_import_name(index, path);
        }
        let random = TransferService::random_import_name("import")?;
        Ok(format!("{random}{}", Self::suffix(path)))
    }

    fn sandbox_import_path(file: &ImportedFile, singleton: bool) -> OsString {
        if singleton {
            OsString::from(format!("/tmp/app-import-inbox/{}", file.display_name))
        } else {
            OsString::from(&file.target_path)
        }
    }

    fn suffix(name: &str) -> String {
        let mut parts = name.split('.');
        let _stem = parts.next();
        let suffixes = parts.collect::<Vec<_>>();
        if suffixes.is_empty()
            || suffixes.len() > 4
            || suffixes.iter().any(|suffix| {
                suffix.is_empty()
                    || suffix.len() > 32
                    || !suffix
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_+-".contains(&byte))
            })
        {
            String::new()
        } else {
            format!(".{}", suffixes.join("."))
        }
    }

    fn private_home(host_home: &FsRoot, phase: &PhasePlan, owner: u32) -> Result<FsRoot> {
        let volume = VolumeHandle::open(
            host_home,
            &VolumeRequest {
                domain: phase.domain.clone(),
                path: format!(".sandboxes/{}", phase.domain),
                owner,
                create: true,
                mode: 0o700,
            },
        )?;
        FsRoot::open_absolute(volume.path(), Some(owner))
    }
}

#[cfg(test)]
mod tests {
    use super::TransferController;
    use app_plan::{
        AccessMode, GrantKind, GrantSource, GrantTarget, Mount, MountKind, MountPresence,
        MountSource, Nullable, PhaseKind, PhasePlan,
    };
    use rustix::io::dup;
    use std::{
        collections::BTreeMap,
        env::temp_dir,
        ffi::{OsStr, OsString},
        fs::{create_dir, remove_dir_all, set_permissions, write, File, Permissions},
        io::{Error, ErrorKind, Read, Result},
        os::unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::PermissionsExt,
        },
        path::PathBuf,
        process::id,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    struct TemporaryDirectory(PathBuf);

    impl TemporaryDirectory {
        fn new() -> Result<Self> {
            let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path = temp_dir().join(format!("app-launcher-transfer-{}-{sequence}", id()));
            create_dir(&path)?;
            set_permissions(&path, Permissions::from_mode(0o700))?;
            Ok(Self(path))
        }
    }

    impl Drop for TemporaryDirectory {
        fn drop(&mut self) {
            let _ = remove_dir_all(&self.0);
        }
    }

    fn phase() -> PhasePlan {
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
            transfers: Some(vec!["import".to_owned()]),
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

    #[test]
    fn imports_ungranted_non_utf8_paths_through_the_file_chooser() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        let selected = directory.0.join("selected.txt");
        write(&selected, b"selected by chooser")?;
        let chooser = directory.0.join("chooser.sh");
        let selected_path = selected.to_string_lossy();
        write(
            &chooser,
            format!(
                "#!/bin/sh\n[ \"$1\" = --mode ] && [ \"$2\" = file ] || exit 11\n[ \"$3\" = --initial-path ] || exit 12\n[ \"$5\" = --result-file ] || exit 13\nprintf '%s\\n' '{}' > \"$6\"\n",
                selected_path
            ),
        )?;
        set_permissions(&chooser, Permissions::from_mode(0o700))?;
        let non_utf8_path = directory
            .0
            .join(OsString::from_vec(b"source-\xff.txt".to_vec()));
        write(&non_utf8_path, b"ungranted non-UTF-8 source")?;
        let controller = TransferController::new(
            chooser.to_string_lossy().into_owned(),
            directory.0.to_string_lossy().into_owned(),
            directory.0.to_string_lossy().into_owned(),
            Vec::new(),
        );
        let prepared = controller.prepare(
            &phase(),
            vec![OsString::from_vec(
                non_utf8_path.as_os_str().as_bytes().to_vec(),
            )],
            Vec::new(),
            false,
        )?;
        assert_eq!(prepared.imports.len(), 1);
        let mut imported = File::from(dup(prepared.imports[0].descriptor())?);
        let mut contents = Vec::new();
        imported.read_to_end(&mut contents)?;
        assert_eq!(contents, b"selected by chooser");
        Ok(())
    }

    #[test]
    fn transfer_rewrite_table_does_not_open_grant_paths() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        let mut phase = phase();
        phase.mounts.push(Mount {
            id: "missing-project".to_owned(),
            owner: "files.project".to_owned(),
            kind: MountKind::Grant,
            source: MountSource::Grant(GrantSource {
                base: "HOME".to_owned(),
                path: "missing-project".to_owned(),
                kind: GrantKind::Directory,
                mode: AccessMode::ReadWrite,
                purpose: "project".to_owned(),
                reason: "test mapping".to_owned(),
                share: Nullable::Null(()),
                target: GrantTarget {
                    home: Nullable::Null(()),
                },
                device: Nullable::Null(()),
            }),
            target: "/grants/project".to_owned(),
            access: AccessMode::ReadWrite,
            reason: "test mapping".to_owned(),
            presence: MountPresence::Required,
        });
        let controller = TransferController::new(
            "/bin/false".to_owned(),
            directory.0.to_string_lossy().into_owned(),
            directory.0.to_string_lossy().into_owned(),
            Vec::new(),
        );

        let prepared = controller.prepare(&phase, Vec::new(), Vec::new(), false)?;

        assert!(prepared.arguments.is_empty());
        assert!(prepared.imports.is_empty());
        Ok(())
    }

    #[test]
    fn skips_current_directory_lookup_for_non_relative_arguments() -> Result<()> {
        assert_eq!(
            TransferController::resolve_working_directory(OsStr::new("/tmp/file"), || {
                Err(Error::other("must not be called"))
            })?,
            None
        );
        assert!(!TransferController::needs_working_directory(OsStr::new(
            "/tmp/file"
        )));
        assert!(!TransferController::needs_working_directory(OsStr::new(
            "--help"
        )));
        assert!(!TransferController::needs_working_directory(OsStr::new("")));
        assert!(!TransferController::needs_working_directory(OsStr::new(
            "https://example.invalid"
        )));
        Ok(())
    }

    #[test]
    fn resolves_current_directory_only_for_relative_paths() -> Result<()> {
        let directory = PathBuf::from("/tmp/relative-working-directory");
        assert_eq!(
            TransferController::resolve_working_directory(OsStr::new("./document.txt"), || {
                Ok(directory.clone())
            })?,
            Some(directory.to_string_lossy().into_owned())
        );
        assert!(TransferController::needs_working_directory(OsStr::new(
            "./document.txt"
        )));
        Ok(())
    }

    #[test]
    fn rejects_non_utf8_current_directory_only_for_relative_paths() {
        let non_utf8_directory = PathBuf::from(OsString::from_vec(b"/tmp/cwd-\xff".to_vec()));

        assert_eq!(
            TransferController::resolve_working_directory(OsStr::new("./document.txt"), || {
                Ok(non_utf8_directory.clone())
            })
            .expect_err("relative path requires a UTF-8 working directory")
            .kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn canonicalizes_absolute_non_utf8_paths_without_a_working_directory() -> Result<()> {
        let path = b"/tmp/document-\xff";

        assert_eq!(
            TransferController::canonical_non_utf8_path(path, None)?,
            path
        );
        assert_eq!(
            TransferController::canonical_non_utf8_path(b"document-\xff", None)
                .expect_err("relative paths require the current directory")
                .kind(),
            ErrorKind::InvalidData
        );
        Ok(())
    }
}
