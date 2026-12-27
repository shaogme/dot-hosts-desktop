use super::{environment::Environment, helpers::BuilderHelpers, BuilderState};
use crate::types::{InstanceDescriptors, OpenMountSource};
use app_plan::{AccessMode, Mount, MountKind, MountSource, Nullable, PhasePlan};
use app_safe_fs::{
    FsRoot, GraphicsDevicePath, ObjectKind, PathExpectation, VerifiedPath, VolumeHandle,
    VolumeRequest, WalkOptions,
};
use rustix::{
    fd::OwnedFd,
    fs::{fstat, major, minor, Dev},
    io::dup,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{read, read_to_string},
    io::{Error, ErrorKind, Result},
};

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

pub(super) struct MountsContext<'a> {
    pub(super) phase: &'a PhasePlan,
    pub(super) grants: &'a BTreeMap<String, OpenMountSource>,
    pub(super) home: &'a FsRoot,
    pub(super) environment: &'a Environment<'a>,
    pub(super) proxy_socket: Option<&'a str>,
    pub(super) user_id: u32,
    pub(super) group_id: u32,
}

pub(crate) struct MountBuilder;

impl MountBuilder {
    pub(super) fn add_mounts(state: &mut BuilderState, context: MountsContext<'_>) -> Result<()> {
        let MountsContext {
            phase,
            grants,
            home,
            environment,
            proxy_socket,
            user_id,
            group_id,
        } = context;
        for mount in &phase.mounts {
            let target = environment.expand(&mount.target);
            Self::add_mount(
                state,
                MountContext {
                    phase,
                    mount,
                    target: &target,
                    grants,
                    home,
                    environment,
                    proxy_socket,
                    user_id,
                    group_id,
                },
            )?;
        }
        if Self::read_only_etc(phase) {
            state.pair("--remount-ro", "/etc");
        }
        Ok(())
    }

    fn read_only_etc(phase: &PhasePlan) -> bool {
        phase.mounts.iter().any(|mount| {
            mount.kind == MountKind::Tmpfs
                && mount.target == "/etc"
                && mount.access == AccessMode::ReadOnly
        })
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

    pub(super) fn add_closure_at_store_root(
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
        // --ro-bind-data unlinks its backing file, so a nested bwrap cannot bind it again.
        // Keep named files on the private tmpfs until it is remounted read-only.
        let operation = if target.starts_with("/etc/") && Self::read_only_etc(phase) {
            "--file"
        } else {
            "--ro-bind-data"
        };
        state.arguments.extend([
            OsString::from(operation),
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

    pub(super) fn add_instance_mounts(
        state: &mut BuilderState,
        instance: InstanceDescriptors,
    ) -> Result<()> {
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

    pub(super) fn open_path(path: &str, directory: bool, readable: bool) -> Result<VerifiedPath> {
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
