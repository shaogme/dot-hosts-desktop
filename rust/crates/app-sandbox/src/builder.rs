mod environment;
mod helpers;
mod mounts;

pub(super) use mounts::MountBuilder;

use crate::types::{
    BubblewrapArgs, BubblewrapRequest, DataDescriptor, FileChooserDescriptors, OpenMountSource,
    SessionMode,
};
use app_plan::{AccessMode, Mount, MountKind, Nullable, PhaseKind, PhasePlan};
use app_safe_fs::{FileIdentity, FsRoot, ResolvedGrantSet};
use environment::Environment;
use helpers::BuilderHelpers;
use rustix::{
    fd::OwnedFd,
    fs::{fstat, memfd_create, seek, MemfdFlags, SeekFrom},
    io::{dup, write},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    io::{Error, ErrorKind, Result},
    os::fd::AsRawFd,
};
use tracing::debug;

pub(super) struct BuilderState {
    arguments: Vec<OsString>,
    passed_descriptors: Vec<OwnedFd>,
    data_descriptors: Vec<DataDescriptor>,
    bound_sources: BTreeSet<(u64, u64)>,
}

pub struct BubblewrapBuilder;

impl BubblewrapBuilder {
    pub fn build(request: BubblewrapRequest, session_mode: SessionMode) -> Result<BubblewrapArgs> {
        let BubblewrapRequest {
            phase,
            command,
            arguments,
            home_path,
            runtime_directory,
            user_id,
            group_id,
            inherited_environment,
            proxy_socket,
            imports,
            instance,
            file_chooser,
            grants: resolved_grants,
        } = request;
        debug!(
            phase = ?phase.phase,
            mount_count = phase.mounts.len(),
            import_count = imports.len(),
            message = "building bubblewrap arguments"
        );
        let environment = Environment::new(
            &phase,
            &inherited_environment,
            user_id,
            &home_path,
            runtime_directory,
        )?;
        let home = FsRoot::open_absolute(&home_path, Some(user_id))?;
        let grants = Self::grant_map(&phase.mounts, resolved_grants)?;
        let mut state = BuilderState {
            arguments: Vec::new(),
            passed_descriptors: Vec::new(),
            data_descriptors: Vec::new(),
            bound_sources: BTreeSet::new(),
        };
        Self::add_namespace_arguments(&mut state, &phase, session_mode)?;
        Self::add_environment(&mut state, &phase, &environment)?;
        MountBuilder::add_mounts(
            &mut state,
            mounts::MountsContext {
                phase: &phase,
                grants: &grants,
                home: &home,
                environment: &environment,
                proxy_socket: proxy_socket.as_deref(),
                user_id,
                group_id,
            },
        )?;
        if let Nullable::Value(seccomp) = &phase.seccomp {
            let filter = MountBuilder::open_path(seccomp, false, true)?;
            let descriptor = state.pass(dup(filter.descriptor())?);
            state.pair("--seccomp", descriptor);
        }
        if phase.phase == PhaseKind::Run {
            for import in imports {
                let descriptor = state.pass(import.descriptor);
                state.arguments.extend([
                    OsString::from("--ro-bind-data"),
                    descriptor,
                    OsString::from(import.target_path),
                ]);
            }
        } else {
            state.pair("--dir", "/nix/var/nix");
        }
        if let Some(instance) = instance {
            MountBuilder::add_instance_mounts(&mut state, instance)?;
        }
        if let Some(file_chooser) = file_chooser {
            state.add_file_chooser(file_chooser)?;
        }
        state.pair("--chdir", &phase.cwd);
        let batch = BuilderHelpers::arguments_blob(&state.arguments)?;
        let batch_descriptor = state.data(batch, "/proc/self/fd/0", true, None)?;
        let mut final_arguments = vec![OsString::from("--args"), batch_descriptor];
        final_arguments.push(OsString::from("--"));
        final_arguments.extend(command);
        final_arguments.extend(arguments);
        let result = BubblewrapArgs {
            arguments: final_arguments,
            passed_descriptors: state.passed_descriptors,
            data_descriptors: state.data_descriptors,
        };
        debug!(
            phase = ?phase.phase,
            descriptor_count = result.passed_descriptors.len(),
            message = "bubblewrap arguments ready"
        );
        Ok(result)
    }

    fn grant_map(
        mounts: &[Mount],
        trees: ResolvedGrantSet,
    ) -> Result<BTreeMap<String, OpenMountSource>> {
        let grant_mount_count = mounts
            .iter()
            .filter(|mount| mount.kind == MountKind::Grant)
            .count();
        if trees.len() != grant_mount_count {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "grant resolver returned an unexpected mount set",
            ));
        }
        let mut grants = BTreeMap::new();
        for mount in mounts.iter().filter(|mount| mount.kind == MountKind::Grant) {
            let tree = trees.mount(&mount.id).ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidData,
                    "grant resolver returned too few mounts",
                )
            })?;
            grants.insert(
                mount.id.clone(),
                OpenMountSource {
                    descriptor: dup(tree.root().descriptor())?,
                    identity: tree.root().identity().clone(),
                    mount: tree.root().mount().clone(),
                    access: match tree.access() {
                        AccessMode::ReadOnly => AccessMode::ReadOnly,
                        AccessMode::ReadWrite => AccessMode::ReadWrite,
                    },
                    source_path: tree.root().display_path().to_owned(),
                },
            );
        }
        if grants.len() != grant_mount_count {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "grant resolver returned an unexpected mount set",
            ));
        }
        Ok(grants)
    }

    fn add_namespace_arguments(
        state: &mut BuilderState,
        phase: &PhasePlan,
        session_mode: SessionMode,
    ) -> Result<()> {
        state.arguments.extend([
            OsString::from("--unshare-all"),
            OsString::from("--unshare-user"),
            OsString::from("--die-with-parent"),
            OsString::from("--cap-drop"),
            OsString::from("ALL"),
            OsString::from("--clearenv"),
        ]);
        if session_mode == SessionMode::Isolated {
            state.arguments.push(OsString::from("--new-session"));
        }
        if !phase.namespaces.iter().any(|name| name == "net") {
            state.arguments.push(OsString::from("--share-net"));
        }
        if phase
            .permissions
            .as_ref()
            .is_none_or(|permissions| !permissions.contains_key("nested"))
        {
            state.arguments.push(OsString::from("--disable-userns"));
        }
        Ok(())
    }

    fn add_environment(
        state: &mut BuilderState,
        phase: &PhasePlan,
        environment: &Environment,
    ) -> Result<()> {
        let mut variables = phase.environment.clone();
        if let Some(package_environment) = &phase.package_environment {
            variables.extend(package_environment.clone());
        }
        for name in [
            "MANAGED_APP_ID",
            "MANAGED_APP_ENTRY",
            "MANAGED_APP_LOG_LEVEL",
            "MANAGED_APP_LOG_FORMAT",
        ] {
            if let Some(value) = phase.environment.get(name) {
                variables.insert(name.to_owned(), value.clone());
            }
        }
        for (name, value) in &variables {
            if name == "XAUTHORITY" && !environment.has_xauthority() {
                continue;
            }
            state.arguments.extend([
                OsString::from("--setenv"),
                OsString::from(name),
                OsString::from(environment.expand(value)),
            ]);
        }
        Ok(())
    }
}

impl BuilderState {
    fn pair(&mut self, flag: &str, value: impl Into<OsString>) {
        self.arguments.push(OsString::from(flag));
        self.arguments.push(value.into());
    }

    fn add_file_chooser(&mut self, chooser: FileChooserDescriptors) -> Result<()> {
        self.pair("--setenv", "MANAGED_APP_SESSION_ID");
        self.arguments.push(OsString::from(chooser.session_id));
        self.pair("--dir", "/run/app-filechooser");
        self.bind(
            chooser.directory,
            "/run/app-filechooser",
            &AccessMode::ReadWrite,
        )
    }

    fn pass(&mut self, descriptor: OwnedFd) -> OsString {
        let raw = descriptor.as_raw_fd();
        self.passed_descriptors.push(descriptor);
        OsString::from(raw.to_string())
    }

    fn bind(&mut self, descriptor: OwnedFd, target: &str, access: &AccessMode) -> Result<()> {
        let metadata = fstat(&descriptor)?;
        let identity = FileIdentity {
            device: metadata.st_dev as u64,
            inode: metadata.st_ino as u64,
        };
        if !self.bound_sources.insert((identity.device, identity.inode)) {
            return Err(Error::new(ErrorKind::PermissionDenied, "duplicate source"));
        }
        let flag = match access {
            AccessMode::ReadOnly => "--ro-bind-fd",
            AccessMode::ReadWrite => "--bind-fd",
        };
        let descriptor = self.pass(descriptor);
        self.arguments
            .extend([OsString::from(flag), descriptor, OsString::from(target)]);
        Ok(())
    }

    fn data(
        &mut self,
        content: Vec<u8>,
        target: &str,
        read_only: bool,
        source_identity: Option<FileIdentity>,
    ) -> Result<OsString> {
        let descriptor = memfd_create("app-data", MemfdFlags::CLOEXEC)?;
        let mut written = 0;
        while written < content.len() {
            let count = write(&descriptor, &content[written..])?;
            if count == 0 {
                return Err(Error::new(
                    ErrorKind::WriteZero,
                    "memfd write stopped early",
                ));
            }
            written += count;
        }
        seek(&descriptor, SeekFrom::Start(0))?;
        let raw = descriptor.as_raw_fd();
        self.data_descriptors.push(DataDescriptor {
            descriptor,
            target: target.to_owned(),
            read_only,
            source_identity,
        });
        Ok(OsString::from(raw.to_string()))
    }
}

pub struct SandboxRunner;

impl SandboxRunner {
    pub fn build(request: BubblewrapRequest, session_mode: SessionMode) -> Result<BubblewrapArgs> {
        BubblewrapBuilder::build(request, session_mode)
    }
}

#[cfg(test)]
mod tests {
    use super::{BubblewrapBuilder, BuilderState, MountBuilder};
    use crate::{
        types::{FileChooserDescriptors, ImportedDescriptor},
        BubblewrapRequest, SessionMode,
    };
    use app_plan::{Nullable, PhasePlan};
    use app_safe_fs::{FsRoot, GrantResolver};
    use rustix::{
        fd::{AsRawFd, OwnedFd},
        io::read,
        process::{getegid, getuid},
    };
    use serde_json::{from_value, json};
    use std::{
        collections::BTreeSet,
        env::temp_dir,
        fs,
        io::Result,
        os::unix::fs::PermissionsExt,
        path::Path,
        path::PathBuf,
        process::id,
        str::from_utf8,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn closure_store_binding_count_does_not_depend_on_view_size() -> Result<()> {
        let mut counts = Vec::new();
        for object_count in [1, 24] {
            let fixture = FixtureDirectory::new()?;
            let view_path = fixture
                .0
                .join("0123456789abcdefghijklmnopqrstuv-closure-view/store");
            fs::create_dir_all(&view_path)?;
            for index in 0..object_count {
                fs::create_dir(view_path.join(format!("{index:02}-closure-object")))?;
            }
            let store_root = FsRoot::open_absolute(fixture.path(), None)?;
            let mut state = BuilderState {
                arguments: Vec::new(),
                passed_descriptors: Vec::new(),
                data_descriptors: Vec::new(),
                bound_sources: BTreeSet::new(),
            };
            MountBuilder::add_closure_at_store_root(
                &mut state,
                &store_root,
                "/nix/store/0123456789abcdefghijklmnopqrstuv-closure-view/store",
                "/nix/store",
            )?;
            counts.push(
                state
                    .arguments
                    .iter()
                    .filter(|argument| argument.to_string_lossy() == "--ro-bind-fd")
                    .count(),
            );
            assert!(state
                .arguments
                .iter()
                .any(|argument| argument.to_string_lossy() == "/nix/store"));
        }
        assert_eq!(counts, [1, 1]);
        Ok(())
    }

    pub(super) struct FixtureDirectory(PathBuf);

    impl FixtureDirectory {
        pub(super) fn new() -> Result<Self> {
            let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
            let path = temp_dir().join(format!("app-sandbox-{}-{sequence}", id()));
            fs::create_dir(&path)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
            fs::write(path.join("readme.txt"), b"authorized grant")?;
            Ok(Self(path))
        }

        pub(super) fn path(&self) -> &str {
            self.0.to_str().expect("fixture path is UTF-8")
        }
    }

    impl Drop for FixtureDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl FixtureDirectory {
        pub(super) fn phase() -> PhasePlan {
            from_value(json!({
                "version": 11,
                "id": "fixture-app",
                "entry": "app",
                "domain": "fixture-app",
                "phase": "run",
                "capabilities": [],
                "descriptors": [],
                "namespaces": ["user", "pid", "ipc", "uts", "mount"],
                "mounts": [
                    {
                        "id": "runtime",
                        "owner": "baseline",
                        "kind": "tmpfs",
                        "source": null,
                        "target": "/run",
                        "access": "rw",
                        "reason": "private runtime",
                        "presence": "required"
                    },
                    {
                        "id": "cgroup",
                        "owner": "cgroup",
                        "kind": "kernel",
                        "source": "cgroup",
                        "target": "/sys/fs/cgroup",
                        "access": "ro",
                        "reason": "read-only cgroup view",
                        "presence": "required"
                    },
                    {
                        "id": "home",
                        "owner": "state",
                        "kind": "volume",
                        "source": "fixture-app",
                        "target": "/home/app",
                        "access": "rw",
                        "reason": "private state",
                        "presence": "required"
                    },
                    {
                        "id": "readme",
                        "owner": "files.import",
                        "kind": "grant",
                        "source": {
                            "base": "HOME",
                            "path": "readme.txt",
                            "kind": "file",
                            "mode": "ro",
                            "purpose": "import",
                            "reason": "fixture input",
                            "share": null,
                            "target": {"home": null},
                            "device": null
                        },
                        "target": "/grants/readme",
                        "access": "ro",
                        "reason": "fixture input",
                        "presence": "required"
                    },
                    {
                        "id": "passwd",
                        "owner": "baseline",
                        "kind": "generated",
                        "source": "passwd",
                        "target": "/etc/passwd",
                        "access": "ro",
                        "reason": "sandbox account",
                        "presence": "required"
                    }
                ],
                "environment": {
                    "HOME": "/home/app",
                    "USER": "app",
                    "XDG_RUNTIME_DIR": "/run/user/@uid@"
                },
                "cwd": "/home/app",
                "command": ["/bin/true"],
                "busProxy": null,
                "permissions": {},
                "conflictGrants": [],
                "seccomp": null,
                "instance": null
            }))
            .expect("fixture phase")
        }
    }

    fn namespace_arguments(session_mode: SessionMode) -> Result<Vec<Vec<u8>>> {
        let fixture = FixtureDirectory::new()?;
        let phase = FixtureDirectory::phase();
        let grants = GrantResolver::new(fixture.path(), getuid().as_raw())?.resolve_mounts(
            &phase.mounts,
            phase.conflict_grants.as_deref().unwrap_or_default(),
        )?;
        let request = BubblewrapRequest {
            phase,
            command: vec!["/bin/true".into()],
            arguments: Vec::new(),
            home_path: fixture.path().to_owned(),
            runtime_directory: format!("/run/user/{}", getuid().as_raw()),
            user_id: getuid().as_raw(),
            group_id: getegid().as_raw(),
            inherited_environment: Vec::new(),
            proxy_socket: None,
            imports: Vec::new(),
            instance: None,
            file_chooser: None,
            grants,
        };
        let built = BubblewrapBuilder::build(request, session_mode)?;
        let batch_fd = built
            .arguments
            .get(1)
            .expect("arguments file descriptor")
            .to_string_lossy()
            .parse::<i32>()
            .expect("numeric arguments file descriptor");
        let batch = built
            .data_descriptors
            .iter()
            .find(|descriptor| descriptor.descriptor.as_raw_fd() == batch_fd)
            .expect("arguments descriptor is retained by the builder");
        let mut content = vec![0; 64 * 1024];
        let length = read(&batch.descriptor, &mut content)?;
        content.truncate(length);
        Ok(content
            .split(|byte| *byte == 0)
            .map(<[u8]>::to_vec)
            .collect())
    }

    #[test]
    fn bubblewrap_session_flag_matches_the_requested_session_mode() -> Result<()> {
        let isolated = namespace_arguments(SessionMode::Isolated)?;
        let interactive = namespace_arguments(SessionMode::InteractiveTerminal)?;
        assert!(isolated.iter().any(|argument| argument == b"--new-session"));
        assert!(!interactive
            .iter()
            .any(|argument| argument == b"--new-session"));
        assert!(isolated.iter().any(|argument| argument == b"--unshare-all"));
        assert!(interactive
            .iter()
            .any(|argument| argument == b"--unshare-all"));
        Ok(())
    }

    #[test]
    fn captures_bubblewrap_arguments_and_their_live_descriptors() -> Result<()> {
        let fixture = FixtureDirectory::new()?;
        let root = Path::new(fixture.path());
        let imported_file = fs::File::open(root.join("readme.txt"))?;
        let chooser_directory = root.join("chooser-session");
        fs::create_dir(&chooser_directory)?;
        let phase = FixtureDirectory::phase();
        let grants = GrantResolver::new(fixture.path(), getuid().as_raw())?.resolve_mounts(
            &phase.mounts,
            phase.conflict_grants.as_deref().unwrap_or_default(),
        )?;
        let request = BubblewrapRequest {
            phase,
            command: vec!["/bin/true".into()],
            arguments: vec!["value with spaces".into()],
            home_path: fixture.path().to_owned(),
            runtime_directory: format!("/run/user/{}", getuid().as_raw()),
            user_id: getuid().as_raw(),
            group_id: getegid().as_raw(),
            inherited_environment: Vec::new(),
            proxy_socket: None,
            imports: vec![ImportedDescriptor {
                descriptor: OwnedFd::from(imported_file),
                target_path: "/tmp/import/0-readme.txt".to_owned(),
            }],
            instance: None,
            file_chooser: Some(FileChooserDescriptors {
                directory: OwnedFd::from(fs::File::open(&chooser_directory)?),
                session_id: "0123456789abcdef0123456789abcdef".to_owned(),
            }),
            grants,
        };
        let built = BubblewrapBuilder::build(request, SessionMode::Isolated)?;
        let batch_fd = built.arguments[1]
            .to_string_lossy()
            .parse::<i32>()
            .expect("numeric arguments descriptor");
        let batch = built
            .data_descriptors
            .iter()
            .find(|descriptor| descriptor.descriptor.as_raw_fd() == batch_fd)
            .expect("arguments descriptor is retained");
        let mut content = vec![0; 64 * 1024];
        let length = read(&batch.descriptor, &mut content)?;
        content.truncate(length);
        let arguments = content.split(|byte| *byte == 0).collect::<Vec<_>>();
        assert!(arguments.contains(&b"MANAGED_APP_SESSION_ID".as_slice()));
        assert!(arguments.contains(&b"0123456789abcdef0123456789abcdef".as_slice()));
        assert!(arguments.contains(&b"/run/app-filechooser".as_slice()));
        assert!(arguments.contains(&b"/tmp/import/0-readme.txt".as_slice()));
        assert!(arguments.windows(3).any(|args| args
            == [
                b"--ro-bind".as_slice(),
                b"/sys/fs/cgroup",
                b"/sys/fs/cgroup"
            ]));

        let retained = built
            .passed_descriptors
            .iter()
            .map(AsRawFd::as_raw_fd)
            .chain(
                built
                    .data_descriptors
                    .iter()
                    .map(|descriptor| descriptor.descriptor.as_raw_fd()),
            )
            .collect::<BTreeSet<_>>();
        let mut referenced = BTreeSet::new();
        for (index, argument) in arguments.iter().enumerate() {
            if [
                b"--bind-fd".as_slice(),
                b"--ro-bind-fd",
                b"--ro-bind-data",
                b"--file",
            ]
            .contains(argument)
            {
                referenced.insert(
                    from_utf8(arguments[index + 1])
                        .expect("descriptor argument is UTF-8")
                        .parse::<i32>()
                        .expect("descriptor argument is numeric"),
                );
            }
        }
        assert!(referenced.is_subset(&retained));
        Ok(())
    }

    #[test]
    fn seccomp_filter_is_passed_through_a_readable_descriptor() -> Result<()> {
        let fixture = FixtureDirectory::new()?;
        let filter_path = Path::new(fixture.path()).join("seccomp.bpf");
        fs::write(&filter_path, b"validated seccomp filter")?;
        let mut phase = FixtureDirectory::phase();
        phase.seccomp = Nullable::Value(filter_path.to_string_lossy().into_owned());
        let grants = GrantResolver::new(fixture.path(), getuid().as_raw())?.resolve_mounts(
            &phase.mounts,
            phase.conflict_grants.as_deref().unwrap_or_default(),
        )?;
        let request = BubblewrapRequest {
            phase,
            command: vec!["/bin/true".into()],
            arguments: Vec::new(),
            home_path: fixture.path().to_owned(),
            runtime_directory: format!("/run/user/{}", getuid().as_raw()),
            user_id: getuid().as_raw(),
            group_id: getegid().as_raw(),
            inherited_environment: Vec::new(),
            proxy_socket: None,
            imports: Vec::new(),
            instance: None,
            file_chooser: None,
            grants,
        };
        let built = BubblewrapBuilder::build(request, SessionMode::Isolated)?;
        let batch_fd = built.arguments[1]
            .to_string_lossy()
            .parse::<i32>()
            .expect("numeric arguments descriptor");
        let batch = built
            .data_descriptors
            .iter()
            .find(|descriptor| descriptor.descriptor.as_raw_fd() == batch_fd)
            .expect("arguments descriptor is retained");
        let mut content = vec![0; 64 * 1024];
        let length = read(&batch.descriptor, &mut content)?;
        content.truncate(length);
        let arguments = content.split(|byte| *byte == 0).collect::<Vec<_>>();
        let filter_fd = arguments
            .windows(2)
            .find(|pair| pair[0] == b"--seccomp")
            .map(|pair| {
                from_utf8(pair[1])
                    .expect("UTF-8 seccomp descriptor")
                    .parse::<i32>()
                    .expect("numeric seccomp descriptor")
            })
            .expect("seccomp descriptor is present");
        let filter = built
            .passed_descriptors
            .iter()
            .find(|fd| fd.as_raw_fd() == filter_fd)
            .expect("seccomp descriptor is retained");
        let mut filter_content = vec![0; b"validated seccomp filter".len()];
        let length = read(filter, &mut filter_content)?;
        filter_content.truncate(length);
        assert_eq!(filter_content, b"validated seccomp filter");
        Ok(())
    }
}
