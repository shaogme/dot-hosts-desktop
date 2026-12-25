mod environment;
mod helpers;

use crate::types::{
    BubblewrapArgs, BubblewrapRequest, DataDescriptor, InstanceDescriptors, OpenMountSource,
    SessionMode,
};
use app_plan::{AccessMode, Mount, MountKind, MountSource, Nullable, PhaseKind, PhasePlan};
use app_safe_fs::{
    FileIdentity, FsRoot, GraphicsDevicePath, ObjectKind, PathExpectation, ResolvedGrantSet,
    VerifiedPath, VolumeHandle, VolumeRequest, WalkOptions,
};
use environment::Environment;
use helpers::BuilderHelpers;
use rustix::{
    fd::OwnedFd,
    fs::{fstat, major, memfd_create, minor, seek, Dev, MemfdFlags, SeekFrom},
    io::{dup, write},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{read, read_to_string},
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

struct MountContext<'a> {
    phase: &'a PhasePlan,
    mount: &'a Mount,
    target: &'a str,
    grants: &'a BTreeMap<String, OpenMountSource>,
    home: &'a FsRoot,
    environment: &'a Environment<'a>,
    proxy_socket: Option<&'a str>,
    user_id: u32,
    group_id: u32,
}

struct GeneratedContext<'a> {
    phase: &'a PhasePlan,
    target: &'a str,
    environment: &'a Environment<'a>,
    user_id: u32,
    group_id: u32,
}

struct SocketContext<'a> {
    target: &'a str,
    environment: &'a Environment<'a>,
    proxy_socket: Option<&'a str>,
    user_id: u32,
}

struct DeviceContext<'a> {
    phase: &'a PhasePlan,
    mount: &'a Mount,
    target: &'a str,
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
        for mount in &phase.mounts {
            let target = environment.expand(&mount.target);
            Self::add_mount(
                &mut state,
                MountContext {
                    phase: &phase,
                    mount,
                    target: &target,
                    grants: &grants,
                    home: &home,
                    environment: &environment,
                    proxy_socket: proxy_socket.as_deref(),
                    user_id,
                    group_id,
                },
            )?;
        }
        if let Nullable::Value(seccomp) = &phase.seccomp {
            let filter = Self::open_path(seccomp, false, true)?;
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
            Self::add_instance_mounts(&mut state, instance)?;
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

    fn add_mount(state: &mut BuilderState, context: MountContext<'_>) -> Result<()> {
        let MountContext {
            phase,
            mount,
            target,
            grants,
            home,
            environment,
            proxy_socket,
            user_id,
            group_id,
        } = context;
        let source = match &mount.source {
            MountSource::Text(source) => Some(source.as_str()),
            MountSource::Grant(_) | MountSource::Null(()) => None,
        };
        match &mount.kind {
            MountKind::Tmpfs => {
                state.pair("--tmpfs", target);
                if target == "/run" {
                    state.pair("--perms", "0700");
                    state.pair("--dir", environment.runtime_directory());
                }
            }
            MountKind::Kernel => match source {
                Some("dev") => state.pair("--dev", target),
                Some("proc") => state.pair("--proc", target),
                Some("cgroup") => state.arguments.extend([
                    OsString::from("--ro-bind"),
                    OsString::from("/sys/fs/cgroup"),
                    OsString::from(target),
                ]),
                Some("store") => state.arguments.extend([
                    OsString::from("--ro-bind"),
                    OsString::from(target),
                    OsString::from(target),
                ]),
                _ => return Err(BuilderHelpers::invalid_mount_source()),
            },
            MountKind::DocumentPortal => {
                let runtime_directory = environment.runtime_directory();
                if source != Some("doc")
                    || runtime_directory != format!("/run/user/{user_id}")
                    || target != format!("{runtime_directory}/doc")
                    || mount.access != AccessMode::ReadWrite
                {
                    return Err(Error::new(
                        ErrorKind::PermissionDenied,
                        "document portal mount is outside the current runtime directory",
                    ));
                }
                let runtime = FsRoot::open_absolute(runtime_directory, Some(user_id))?;
                let document_portal = runtime.walk(
                    "doc",
                    WalkOptions {
                        allow_mount_crossing: true,
                        create_missing_directories: false,
                        require_directory: true,
                        readable: true,
                        expectation: PathExpectation {
                            owner: Some(user_id),
                            mode: None,
                        },
                    },
                )?;
                state.bind(dup(document_portal.descriptor())?, target, &mount.access)?;
            }
            MountKind::Closure => Self::add_closure(
                state,
                source.ok_or_else(BuilderHelpers::invalid_mount_source)?,
                target,
            )?,
            MountKind::Link => {
                let source = source.ok_or_else(BuilderHelpers::invalid_mount_source)?;
                state.arguments.extend([
                    OsString::from("--symlink"),
                    OsString::from(source),
                    OsString::from(target),
                ]);
            }
            MountKind::Executable => {
                let path = source.ok_or_else(BuilderHelpers::invalid_mount_source)?;
                let file = Self::open_path(path, false, false)?;
                if file.kind() != &ObjectKind::RegularFile || file.metadata().mode & 0o111 == 0 {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        "expected executable file",
                    ));
                }
                state.pair("--dir", &BuilderHelpers::parent_path(target)?);
                state.bind(dup(file.descriptor())?, target, &AccessMode::ReadOnly)?;
            }
            MountKind::Volume => {
                let source = source.ok_or_else(BuilderHelpers::invalid_mount_source)?;
                let path = format!(".sandboxes/{source}");
                let volume = VolumeHandle::open(
                    home,
                    &VolumeRequest {
                        domain: phase.domain.clone(),
                        path: path.clone(),
                        owner: user_id,
                        create: true,
                        mode: 0o700,
                    },
                )?;
                if source == phase.domain {
                    let volume_root = FsRoot::open_absolute(volume.path(), Some(user_id))?;
                    for directory in phase.home_dirs.as_deref().unwrap_or_default() {
                        let _ = volume_root.walk(
                            directory,
                            WalkOptions {
                                allow_mount_crossing: false,
                                create_missing_directories: true,
                                require_directory: true,
                                readable: true,
                                expectation: PathExpectation {
                                    owner: Some(user_id),
                                    mode: None,
                                },
                            },
                        )?;
                    }
                }
                state.bind(dup(volume.descriptor())?, target, &mount.access)?;
            }
            MountKind::Grant => {
                let grant = grants.get(&mount.id).ok_or_else(|| {
                    Error::new(ErrorKind::InvalidData, "grant mount was not pinned")
                })?;
                state.bind(dup(&grant.descriptor)?, target, &mount.access)?;
            }
            MountKind::Generated => Self::add_generated(
                state,
                source.ok_or_else(BuilderHelpers::invalid_mount_source)?,
                GeneratedContext {
                    phase,
                    target,
                    environment,
                    user_id,
                    group_id,
                },
            )?,
            MountKind::Socket => Self::add_socket(
                state,
                source.ok_or_else(BuilderHelpers::invalid_mount_source)?,
                SocketContext {
                    target,
                    environment,
                    proxy_socket,
                    user_id,
                },
            )?,
            MountKind::Device => Self::add_device(
                state,
                source.ok_or_else(BuilderHelpers::invalid_mount_source)?,
                DeviceContext {
                    phase,
                    mount,
                    target,
                },
            )?,
        }
        Ok(())
    }

    fn add_closure(state: &mut BuilderState, path: &str, target: &str) -> Result<()> {
        if !BuilderHelpers::is_valid_closure_view(path) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "invalid closure view path",
            ));
        }
        let store_root = FsRoot::open_absolute("/nix/store", None)?;
        Self::add_closure_at_store_root(state, &store_root, path, target)
    }

    fn add_closure_at_store_root(
        state: &mut BuilderState,
        store_root: &FsRoot,
        path: &str,
        target: &str,
    ) -> Result<()> {
        if !BuilderHelpers::is_valid_closure_view(path) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "invalid closure view path",
            ));
        }
        let relative_path = path
            .strip_prefix("/nix/store/")
            .ok_or_else(BuilderHelpers::invalid_mount_source)?;
        let closure_view = store_root.walk(
            relative_path,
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
        )?;
        Self::bind_closure_view(state, dup(closure_view.descriptor())?, target)
    }

    fn bind_closure_view(state: &mut BuilderState, directory: OwnedFd, target: &str) -> Result<()> {
        state.bind(directory, target, &AccessMode::ReadOnly)
    }

    fn add_generated(
        state: &mut BuilderState,
        source: &str,
        context: GeneratedContext<'_>,
    ) -> Result<()> {
        let GeneratedContext {
            phase,
            target,
            environment,
            user_id,
            group_id,
        } = context;
        let content = match source {
            "passwd" => {
                let user = phase.environment.get("USER").ok_or_else(|| {
                    Error::new(ErrorKind::InvalidData, "manifest has no USER value")
                })?;
                let home = phase.environment.get("HOME").ok_or_else(|| {
                    Error::new(ErrorKind::InvalidData, "manifest has no HOME value")
                })?;
                format!("{user}:x:{user_id}:{group_id}::{home}:/bin/bash\n").into_bytes()
            }
            "group" => {
                let user = phase.environment.get("USER").ok_or_else(|| {
                    Error::new(ErrorKind::InvalidData, "manifest has no USER value")
                })?;
                format!("{user}:x:{group_id}:\n").into_bytes()
            }
            "xauth" => match environment.xauthority() {
                Some(record) => record.encode_for_sandbox()?,
                None => return Ok(()),
            },
            "hosts" => read("/etc/hosts")?,
            "resolv.conf" => read("/etc/resolv.conf")?,
            _ => {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "unsupported generated mount",
                ))
            }
        };
        let descriptor = state.data(content, target, true, None)?;
        state.arguments.extend([
            OsString::from("--ro-bind-data"),
            descriptor,
            OsString::from(target),
        ]);
        Ok(())
    }

    fn add_socket(
        state: &mut BuilderState,
        source: &str,
        context: SocketContext<'_>,
    ) -> Result<()> {
        let SocketContext {
            target,
            environment,
            proxy_socket,
            user_id,
        } = context;
        let path = match source {
            "wayland" => {
                let display = environment
                    .inherited("WAYLAND_DISPLAY")
                    .unwrap_or("wayland-0");
                if display.starts_with('/') {
                    display.to_owned()
                } else {
                    format!("{}/{display}", environment.runtime_directory())
                }
            }
            "pulse" => format!("{}/pulse/native", environment.runtime_directory()),
            "x11" if !environment.has_x11_display() => return Ok(()),
            "x11" => target.to_owned(),
            "proxy" => proxy_socket
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "bus proxy socket is unavailable"))?
                .to_owned(),
            _ => {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "unsupported socket mount",
                ))
            }
        };
        let socket = match Self::open_path(&path, false, false) {
            Ok(socket) => socket,
            Err(error)
                if source == "x11"
                    && environment.x11_is_optional()
                    && error.kind() == ErrorKind::NotFound =>
            {
                return Ok(())
            }
            Err(error) => return Err(error),
        };
        let allowed_owners = if source == "x11" {
            vec![0, user_id]
        } else {
            vec![user_id]
        };
        if socket.kind() != &ObjectKind::Socket
            || !allowed_owners.contains(&socket.metadata().owner)
        {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "wrong socket type or owner",
            ));
        }
        state.bind(dup(socket.descriptor())?, target, &AccessMode::ReadOnly)
    }

    fn add_device(
        state: &mut BuilderState,
        source: &str,
        context: DeviceContext<'_>,
    ) -> Result<()> {
        let DeviceContext {
            phase,
            mount,
            target,
        } = context;
        let device = Self::open_path(source, false, false)?;
        if device.kind() != &ObjectKind::CharacterDevice {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "expected character device",
            ));
        }
        let stat = fstat(device.descriptor())?;
        if mount.owner == "gamepad" {
            let udev_path = format!(
                "/run/udev/data/c{}:{}",
                major(stat.st_rdev),
                minor(stat.st_rdev)
            );
            let properties = read_to_string(udev_path)?;
            let serial = match &phase.gamepad {
                Nullable::Value(gamepad) => &gamepad.serial,
                Nullable::Null(()) => {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "gamepad mount has no identity",
                    ))
                }
            };
            if !properties
                .lines()
                .any(|line| line == "E:ID_INPUT_JOYSTICK=1")
                || properties
                    .lines()
                    .any(|line| line == "E:ID_INPUT_KEYBOARD=1")
                || !properties
                    .lines()
                    .any(|line| line == format!("E:ID_SERIAL={serial}"))
            {
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "unrecognized controller",
                ));
            }
        }
        let descriptor = state.pass(dup(device.descriptor())?);
        state.arguments.extend([
            OsString::from("--dev-bind"),
            OsString::from(format!("/proc/self/fd/{}", descriptor.to_string_lossy())),
            OsString::from(target),
            OsString::from("--sync-fd"),
            descriptor,
        ]);
        if mount.owner == "graphics" {
            Self::add_graphics_sysfs(state, stat.st_rdev)?;
        }
        Ok(())
    }

    fn add_graphics_sysfs(state: &mut BuilderState, device_number: Dev) -> Result<()> {
        let sys_root = FsRoot::open_absolute("/sys", None)?;
        let device_path = GraphicsDevicePath::resolve(
            &sys_root,
            state.passed_descriptors.last().ok_or_else(|| {
                Error::new(ErrorKind::InvalidData, "graphics descriptor is missing")
            })?,
            major(device_number),
            minor(device_number),
        )?;
        let mut directories = BTreeSet::from([
            "/sys/dev".to_owned(),
            "/sys/dev/char".to_owned(),
            "/sys/devices".to_owned(),
            "/sys/fs".to_owned(),
            "/sys/fs/cgroup".to_owned(),
        ]);
        BuilderHelpers::add_graphics_directories(
            &mut directories,
            device_path.physical_target(),
            device_path.driver_target(),
            device_path.pci_link(),
        )?;
        state.pair("--tmpfs", "/sys");
        let mut ordered = directories.into_iter().collect::<Vec<_>>();
        ordered.sort_by_key(|path| (path.matches('/').count(), path.clone()));
        for directory in ordered {
            state.pair("--dir", directory);
        }
        let physical = Self::open_path(device_path.physical_target(), true, false)?;
        state.bind(
            dup(physical.descriptor())?,
            device_path.physical_target(),
            &AccessMode::ReadOnly,
        )?;
        let node_link = BuilderHelpers::relative_path(device_path.node_target(), "/sys/dev/char")?;
        let node_name = format!(
            "/sys/dev/char/{}:{}",
            device_path.device_number().major,
            device_path.device_number().minor
        );
        state.arguments.extend([
            OsString::from("--symlink"),
            OsString::from(node_link),
            OsString::from(node_name),
        ]);
        if let Some(link) = device_path.pci_link() {
            state.arguments.extend([
                OsString::from("--symlink"),
                OsString::from(&link.source),
                OsString::from(&link.destination),
            ]);
        }
        Ok(())
    }

    fn add_instance_mounts(state: &mut BuilderState, instance: InstanceDescriptors) -> Result<()> {
        let bridge_target = format!("{}/app-control.sock", instance.runtime_directory);
        let placeholder = state.data(Vec::new(), &bridge_target, false, None)?;
        state.arguments.extend([
            OsString::from("--file"),
            placeholder,
            OsString::from(&bridge_target),
        ]);
        state.bind(instance.bridge, &bridge_target, &AccessMode::ReadOnly)?;
        if let Some(inbox) = instance.inbox {
            state.pair("--dir", "/tmp/app-import-inbox");
            state.bind(inbox, "/tmp/app-import-inbox", &AccessMode::ReadOnly)?;
        }
        Ok(())
    }

    fn open_path(path: &str, directory: bool, readable: bool) -> Result<VerifiedPath> {
        let relative = path
            .strip_prefix('/')
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "mount source must be absolute"))?;
        FsRoot::open_absolute("/", None)?.walk(
            relative,
            WalkOptions {
                allow_mount_crossing: true,
                create_missing_directories: false,
                require_directory: directory,
                readable,
                expectation: PathExpectation {
                    owner: None,
                    mode: None,
                },
            },
        )
    }
}

impl BuilderState {
    fn pair(&mut self, flag: &str, value: impl Into<OsString>) {
        self.arguments.push(OsString::from(flag));
        self.arguments.push(value.into());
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
    use super::{BubblewrapBuilder, BuilderState};
    use crate::{BubblewrapRequest, ImportedDescriptor, SessionMode};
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
        fs::{self, File},
        io::Result,
        os::unix::fs::PermissionsExt,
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
            BubblewrapBuilder::add_closure_at_store_root(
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

    struct FixtureDirectory(PathBuf);

    impl FixtureDirectory {
        fn new() -> Result<Self> {
            let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
            let path = temp_dir().join(format!("app-sandbox-{}-{sequence}", id()));
            fs::create_dir(&path)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
            fs::write(path.join("readme.txt"), b"authorized grant")?;
            Ok(Self(path))
        }

        fn path(&self) -> &str {
            self.0.to_str().expect("fixture path is UTF-8")
        }
    }

    impl Drop for FixtureDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture_phase() -> PhasePlan {
        from_value(json!({
            "version": 8,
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

    fn namespace_arguments(session_mode: SessionMode) -> Result<Vec<Vec<u8>>> {
        let fixture = FixtureDirectory::new()?;
        let phase = fixture_phase();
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
        let imported_file = File::open(fixture.0.join("readme.txt"))?;
        let phase = fixture_phase();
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
            grants,
        };
        let built = BubblewrapBuilder::build(request, SessionMode::Isolated)
            .expect("build bwrap arguments");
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
        let arguments = content.split(|byte| *byte == 0).collect::<Vec<_>>();
        assert!(arguments.iter().any(|argument| *argument == b"--clearenv"));
        assert!(arguments.iter().any(|argument| *argument == b"--share-net"));
        assert!(arguments.iter().any(|argument| *argument == b"--bind-fd"));
        assert!(arguments.windows(3).any(|argument| {
            argument
                == [
                    b"--ro-bind".as_slice(),
                    b"/sys/fs/cgroup",
                    b"/sys/fs/cgroup",
                ]
        }));
        assert!(arguments
            .iter()
            .any(|argument| *argument == b"--ro-bind-fd"));
        assert!(arguments
            .iter()
            .any(|argument| *argument == b"/tmp/import/0-readme.txt"));

        let retained_descriptors = built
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
        let mut referenced_descriptors = BTreeSet::new();
        for (index, argument) in arguments.iter().enumerate() {
            if [
                b"--bind-fd".as_slice(),
                b"--ro-bind-fd",
                b"--ro-bind-data",
                b"--file",
            ]
            .contains(argument)
            {
                let descriptor = from_utf8(arguments[index + 1])
                    .expect("descriptor argument is UTF-8")
                    .parse::<i32>()
                    .expect("descriptor argument is numeric");
                referenced_descriptors.insert(descriptor);
            }
        }
        assert!(referenced_descriptors.is_subset(&retained_descriptors));

        let passwd = built
            .data_descriptors
            .iter()
            .find(|descriptor| descriptor.target == "/etc/passwd")
            .expect("generated passwd descriptor");
        let mut passwd_content = vec![0; 1024];
        let length = read(&passwd.descriptor, &mut passwd_content)?;
        passwd_content.truncate(length);
        assert!(passwd_content.starts_with(
            format!(
                "app:x:{}:{}::/home/app:/bin/bash\n",
                getuid().as_raw(),
                getegid().as_raw()
            )
            .as_bytes()
        ));
        Ok(())
    }

    #[test]
    fn seccomp_filter_is_passed_through_a_readable_descriptor() -> Result<()> {
        let fixture = FixtureDirectory::new()?;
        let filter_path = fixture.0.join("seccomp.bpf");
        fs::write(&filter_path, b"validated seccomp filter")?;
        let mut phase = fixture_phase();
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
            grants,
        };
        let built = BubblewrapBuilder::build(request, SessionMode::Isolated)?;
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
        let arguments = content.split(|byte| *byte == 0).collect::<Vec<_>>();
        let filter_fd = arguments
            .windows(2)
            .find(|pair| pair[0] == b"--seccomp")
            .map(|pair| {
                from_utf8(pair[1])
                    .expect("seccomp descriptor is UTF-8")
                    .parse::<i32>()
                    .expect("seccomp descriptor is numeric")
            })
            .expect("seccomp descriptor is present in bubblewrap arguments");
        let filter = built
            .passed_descriptors
            .iter()
            .find(|descriptor| descriptor.as_raw_fd() == filter_fd)
            .expect("seccomp descriptor is retained by the builder");
        let mut filter_data = vec![0; b"validated seccomp filter".len()];
        let length = read(filter, &mut filter_data)?;
        filter_data.truncate(length);
        assert_eq!(filter_data, b"validated seccomp filter");
        Ok(())
    }
}
