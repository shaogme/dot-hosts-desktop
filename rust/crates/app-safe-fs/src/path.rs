use crate::types::{
    FileIdentity, FileMetadata, MountIdentity, ObjectKind, PathExpectation, TreeEntry,
    TreeInspection, WalkOptions,
};
use rustix::{
    fd::{AsFd, OwnedFd},
    fs::{
        fchmod, fstat, mkdirat, openat, readlinkat, statat, statx, AtFlags, FileType, Mode, OFlags,
        RawDir, StatxFlags, CWD,
    },
    io::{dup, Errno},
    process::getuid,
};
use std::{
    io::{Error, ErrorKind, Result},
    mem::MaybeUninit,
};

#[derive(Debug)]
pub struct VerifiedPath {
    display_path: String,
    descriptor: OwnedFd,
    identity: FileIdentity,
    mount: MountIdentity,
    kind: ObjectKind,
    metadata: FileMetadata,
}

impl VerifiedPath {
    pub fn display_path(&self) -> &str {
        &self.display_path
    }

    pub fn descriptor(&self) -> &OwnedFd {
        &self.descriptor
    }

    pub fn identity(&self) -> &FileIdentity {
        &self.identity
    }

    pub fn mount(&self) -> &MountIdentity {
        &self.mount
    }

    pub fn kind(&self) -> &ObjectKind {
        &self.kind
    }

    pub fn metadata(&self) -> &FileMetadata {
        &self.metadata
    }

    pub(crate) fn into_descriptor(self) -> OwnedFd {
        self.descriptor
    }
}

#[derive(Debug)]
pub struct FsRoot {
    descriptor: OwnedFd,
    display_path: String,
}

impl FsRoot {
    pub(crate) fn from_verified(path: &VerifiedPath) -> Result<Self> {
        Ok(Self {
            descriptor: dup(&path.descriptor)?,
            display_path: path.display_path.clone(),
        })
    }

    pub fn open_absolute(path: &str, owner: Option<u32>) -> Result<Self> {
        let components = Self::absolute_components(path)?;
        let descriptor = openat(
            CWD,
            "/",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )?;
        let root = Self {
            descriptor,
            display_path: "/".to_owned(),
        };
        if components.is_empty() {
            root.verify_owner(owner)?;
            return Ok(root);
        }
        let (leaf, parents) = components
            .split_last()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "absolute path is empty"))?;
        let parent = if parents.is_empty() {
            root
        } else {
            let verified = root.walk(
                &parents.join("/"),
                WalkOptions {
                    allow_mount_crossing: true,
                    create_missing_directories: false,
                    require_directory: true,
                    readable: true,
                    expectation: PathExpectation {
                        owner: None,
                        mode: None,
                    },
                },
            )?;
            Self {
                descriptor: verified.descriptor,
                display_path: verified.display_path,
            }
        };
        let verified = parent.walk(
            leaf,
            WalkOptions {
                allow_mount_crossing: true,
                create_missing_directories: false,
                require_directory: true,
                readable: true,
                expectation: PathExpectation { owner, mode: None },
            },
        )?;
        Ok(Self {
            descriptor: verified.descriptor,
            display_path: verified.display_path,
        })
    }

    pub fn walk(&self, path: &str, options: WalkOptions) -> Result<VerifiedPath> {
        let components = Self::relative_components(path)?;
        if components.is_empty() {
            return Self::verified(
                dup(&self.descriptor)?,
                self.display_path.clone(),
                options.expectation.owner,
                options.expectation.mode,
                options.require_directory,
            );
        }
        let mut parent = dup(&self.descriptor)?;
        let mut display_path = self.display_path.clone();
        let mut parent_mount = Self::mount_identity(&parent)?;
        for (index, component) in components.iter().enumerate() {
            let final_component = index + 1 == components.len();
            let wants_directory = !final_component || options.require_directory;
            if options.create_missing_directories && wants_directory {
                match mkdirat(&parent, component.as_str(), Mode::from_raw_mode(0o700)) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            let flags = OFlags::CLOEXEC | OFlags::NOFOLLOW;
            let child = if wants_directory {
                openat(
                    &parent,
                    component.as_str(),
                    flags | OFlags::RDONLY | OFlags::DIRECTORY,
                    Mode::empty(),
                )?
            } else if options.readable {
                let path_descriptor = openat(
                    &parent,
                    component.as_str(),
                    flags | OFlags::PATH,
                    Mode::empty(),
                )?;
                let path_stat = fstat(&path_descriptor)?;
                let path_type = FileType::from_raw_mode(path_stat.st_mode);
                if path_type.is_symlink() {
                    return Err(Error::new(ErrorKind::PermissionDenied, "symbolic link"));
                }
                if path_type.is_file() || path_type.is_dir() {
                    let readable_flags = if path_type.is_dir() {
                        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NONBLOCK
                    } else {
                        OFlags::RDONLY | OFlags::NONBLOCK
                    };
                    let readable_descriptor = openat(
                        &parent,
                        component.as_str(),
                        flags | readable_flags,
                        Mode::empty(),
                    )?;
                    let readable_stat = fstat(&readable_descriptor)?;
                    let path_mount = Self::mount_identity(&path_descriptor)?;
                    let readable_mount = Self::mount_identity(&readable_descriptor)?;
                    if path_stat.st_dev != readable_stat.st_dev
                        || path_stat.st_ino != readable_stat.st_ino
                        || path_mount != readable_mount
                    {
                        return Err(Error::new(
                            ErrorKind::PermissionDenied,
                            "path changed during open",
                        ));
                    }
                    readable_descriptor
                } else {
                    path_descriptor
                }
            } else {
                openat(
                    &parent,
                    component.as_str(),
                    flags | OFlags::PATH,
                    Mode::empty(),
                )?
            };
            let stat = fstat(&child)?;
            if FileType::from_raw_mode(stat.st_mode).is_symlink() {
                return Err(Error::new(ErrorKind::PermissionDenied, "symbolic link"));
            }
            if wants_directory && !FileType::from_raw_mode(stat.st_mode).is_dir() {
                return Err(Error::new(ErrorKind::InvalidInput, "expected directory"));
            }
            let mount = Self::mount_identity(&child)?;
            if !options.allow_mount_crossing && mount != parent_mount {
                return Err(Error::new(ErrorKind::PermissionDenied, "mount boundary"));
            }
            if options.create_missing_directories {
                if stat.st_uid != getuid().as_raw() {
                    return Err(Error::new(
                        ErrorKind::PermissionDenied,
                        "foreign private directory",
                    ));
                }
                fchmod(&child, Mode::from_raw_mode(0o700))?;
            }
            if let Some(expected_owner) = options.expectation.owner {
                if stat.st_uid != expected_owner {
                    return Err(Error::new(ErrorKind::PermissionDenied, "unexpected owner"));
                }
            }
            if final_component {
                if let Some(expected_mode) = options.expectation.mode {
                    if stat.st_mode & 0o7777 != expected_mode & 0o7777 {
                        return Err(Error::new(ErrorKind::PermissionDenied, "unexpected mode"));
                    }
                }
            }
            if display_path == "/" {
                display_path.push_str(component);
            } else {
                display_path.push('/');
                display_path.push_str(component);
            }
            parent = child;
            parent_mount = mount;
        }
        Self::verified(
            parent,
            display_path,
            options.expectation.owner,
            options.expectation.mode,
            options.require_directory,
        )
    }

    pub fn path_exists_absolute(path: &str) -> Result<bool> {
        let components = Self::absolute_components(path)?;
        let root = Self::open_absolute("/", None)?;
        let Some((leaf, parent)) = components.split_last() else {
            return Ok(true);
        };
        let parent_descriptor = if parent.is_empty() {
            dup(root.descriptor())?
        } else {
            root.walk(
                &parent.join("/"),
                WalkOptions {
                    allow_mount_crossing: true,
                    create_missing_directories: false,
                    require_directory: true,
                    readable: true,
                    expectation: PathExpectation {
                        owner: None,
                        mode: None,
                    },
                },
            )?
            .descriptor
        };
        match statat(&parent_descriptor, leaf.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(true),
            Err(Errno::NOENT) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub fn descriptor(&self) -> &OwnedFd {
        &self.descriptor
    }

    pub fn display_path(&self) -> &str {
        &self.display_path
    }

    pub fn tree_entries(&self) -> Result<TreeInspection> {
        self.inspect_tree(true)
    }

    fn inspect_tree(&self, reject_special_endpoints: bool) -> Result<TreeInspection> {
        let mount = Self::mount_identity(&self.descriptor)?;
        let mut entries = Vec::new();
        Self::scan_tree(
            &self.descriptor,
            &mount,
            &mut entries,
            reject_special_endpoints,
        )?;
        Ok(TreeInspection {
            root_mount: mount,
            entries,
        })
    }

    pub fn reject_submounts(&self) -> Result<()> {
        let root_mount = Self::mount_identity(&self.descriptor)?;
        let inspection = self.inspect_tree(false)?;
        if inspection.root_mount != root_mount
            || inspection
                .entries
                .iter()
                .any(|entry| entry.mount != root_mount)
        {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "nested mount in private volume",
            ));
        }
        Ok(())
    }

    pub fn read_symlink(&self, name: &str) -> Result<String> {
        let components = Self::relative_components(name)?;
        let (leaf, parent) = components
            .split_last()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "empty symlink path"))?;
        let directory = if parent.is_empty() {
            dup(&self.descriptor)?
        } else {
            self.walk(
                &parent.join("/"),
                WalkOptions {
                    allow_mount_crossing: true,
                    create_missing_directories: false,
                    require_directory: true,
                    readable: true,
                    expectation: PathExpectation {
                        owner: None,
                        mode: None,
                    },
                },
            )?
            .descriptor
        };
        let value = readlinkat(directory, leaf.as_str(), Vec::new())?;
        String::from_utf8(value.into_bytes())
            .map_err(|_| Error::new(ErrorKind::InvalidData, "non-UTF-8 symlink target"))
    }

    pub fn resolve_link_target(&self, link_path: &str) -> Result<String> {
        let components = Self::relative_components(link_path)?;
        let (leaf, parent) = components
            .split_last()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "empty symlink path"))?;
        let parent_path = parent.join("/");
        let parent_root = if parent.is_empty() {
            Self {
                descriptor: dup(&self.descriptor)?,
                display_path: self.display_path.clone(),
            }
        } else {
            let opened = self.walk(
                &parent_path,
                WalkOptions {
                    allow_mount_crossing: true,
                    create_missing_directories: false,
                    require_directory: true,
                    readable: true,
                    expectation: PathExpectation {
                        owner: None,
                        mode: None,
                    },
                },
            )?;
            Self {
                descriptor: opened.descriptor,
                display_path: opened.display_path,
            }
        };
        let target = readlinkat(&parent_root.descriptor, leaf.as_str(), Vec::new())?;
        let target = String::from_utf8(target.into_bytes())
            .map_err(|_| Error::new(ErrorKind::InvalidData, "non-UTF-8 symlink target"))?;
        let normalized = Self::normalize_link(&parent_root.display_path, &target)?;
        let relative = normalized
            .strip_prefix(&self.display_path)
            .and_then(|suffix| suffix.strip_prefix('/'))
            .ok_or_else(|| Error::new(ErrorKind::PermissionDenied, "symlink escapes sysfs root"))?;
        self.walk(
            relative,
            WalkOptions {
                allow_mount_crossing: true,
                create_missing_directories: false,
                require_directory: true,
                readable: true,
                expectation: PathExpectation {
                    owner: None,
                    mode: None,
                },
            },
        )?;
        Ok(normalized)
    }

    pub fn identity_chain(
        &self,
        path: &str,
        directory: bool,
    ) -> Result<(VerifiedPath, Vec<FileIdentity>)> {
        let components = Self::relative_components(path)?;
        let mut parent = dup(&self.descriptor)?;
        let mut chain = vec![Self::file_identity(&parent)?];
        let mut display_path = self.display_path.clone();
        for (index, component) in components.iter().enumerate() {
            let final_component = index + 1 == components.len();
            let wants_directory = !final_component || directory;
            let flags = OFlags::CLOEXEC
                | OFlags::NOFOLLOW
                | if wants_directory {
                    OFlags::RDONLY | OFlags::DIRECTORY
                } else {
                    OFlags::PATH
                };
            let child = openat(&parent, component.as_str(), flags, Mode::empty())?;
            let stat = fstat(&child)?;
            if FileType::from_raw_mode(stat.st_mode).is_symlink() {
                return Err(Error::new(ErrorKind::PermissionDenied, "symbolic link"));
            }
            let parent_mount = Self::mount_identity(&parent)?;
            let mount = Self::mount_identity(&child)?;
            if parent_mount != mount {
                return Err(Error::new(ErrorKind::PermissionDenied, "mount boundary"));
            }
            chain.push(FileIdentity {
                device: stat.st_dev,
                inode: stat.st_ino,
            });
            if display_path == "/" {
                display_path.push_str(component);
            } else {
                display_path.push('/');
                display_path.push_str(component);
            }
            parent = child;
        }
        let verified = Self::verified(parent, display_path, None, None, directory)?;
        Ok((verified, chain))
    }

    fn verify_owner(&self, owner: Option<u32>) -> Result<()> {
        if let Some(owner) = owner {
            if fstat(&self.descriptor)?.st_uid != owner {
                return Err(Error::new(ErrorKind::PermissionDenied, "unexpected owner"));
            }
        }
        Ok(())
    }

    fn absolute_components(path: &str) -> Result<Vec<String>> {
        if !path.starts_with('/') {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "absolute path required",
            ));
        }
        if path == "/" {
            return Ok(Vec::new());
        }
        Self::components(&path[1..])
    }

    fn relative_components(path: &str) -> Result<Vec<String>> {
        Self::components(path)
    }

    fn components(path: &str) -> Result<Vec<String>> {
        let components = path.split('/').collect::<Vec<_>>();
        if components.iter().any(|component| {
            component.is_empty()
                || *component == "."
                || *component == ".."
                || component.chars().any(char::is_control)
        }) {
            return Err(Error::new(ErrorKind::InvalidInput, "noncanonical path"));
        }
        Ok(components.into_iter().map(str::to_owned).collect())
    }

    fn verified(
        descriptor: OwnedFd,
        display_path: String,
        expected_owner: Option<u32>,
        expected_mode: Option<u32>,
        require_directory: bool,
    ) -> Result<VerifiedPath> {
        let stat = fstat(&descriptor)?;
        let file_type = FileType::from_raw_mode(stat.st_mode);
        if file_type.is_symlink() {
            return Err(Error::new(ErrorKind::PermissionDenied, "symbolic link"));
        }
        if require_directory && !file_type.is_dir() {
            return Err(Error::new(ErrorKind::InvalidInput, "expected directory"));
        }
        if let Some(owner) = expected_owner {
            if stat.st_uid != owner {
                return Err(Error::new(ErrorKind::PermissionDenied, "unexpected owner"));
            }
        }
        if let Some(mode) = expected_mode {
            if stat.st_mode & 0o7777 != mode & 0o7777 {
                return Err(Error::new(ErrorKind::PermissionDenied, "unexpected mode"));
            }
        }
        Ok(VerifiedPath {
            display_path,
            identity: FileIdentity {
                device: stat.st_dev,
                inode: stat.st_ino,
            },
            mount: Self::mount_identity(&descriptor)?,
            kind: Self::object_kind(file_type)?,
            metadata: FileMetadata {
                owner: stat.st_uid,
                group: stat.st_gid,
                mode: stat.st_mode,
                link_count: stat.st_nlink,
            },
            descriptor,
        })
    }

    fn object_kind(file_type: FileType) -> Result<ObjectKind> {
        if file_type.is_file() {
            Ok(ObjectKind::RegularFile)
        } else if file_type.is_dir() {
            Ok(ObjectKind::Directory)
        } else if file_type.is_char_device() {
            Ok(ObjectKind::CharacterDevice)
        } else if file_type.is_socket() {
            Ok(ObjectKind::Socket)
        } else {
            Err(Error::new(
                ErrorKind::InvalidInput,
                "special endpoint in grant",
            ))
        }
    }

    fn file_identity<Fd: AsFd>(descriptor: Fd) -> Result<FileIdentity> {
        let stat = fstat(descriptor)?;
        Ok(FileIdentity {
            device: stat.st_dev,
            inode: stat.st_ino,
        })
    }

    pub(crate) fn mount_identity<Fd: AsFd>(descriptor: Fd) -> Result<MountIdentity> {
        let info = statx(
            descriptor,
            "",
            AtFlags::EMPTY_PATH,
            StatxFlags::BASIC_STATS | StatxFlags::MNT_ID,
        )?;
        if info.stx_mask & StatxFlags::MNT_ID.bits() == 0 {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "mount ID is unavailable",
            ));
        }
        Ok(MountIdentity {
            id: info.stx_mnt_id,
        })
    }

    fn scan_tree<Fd: AsFd>(
        descriptor: Fd,
        root_mount: &MountIdentity,
        output: &mut Vec<TreeEntry>,
        reject_special_endpoints: bool,
    ) -> Result<()> {
        let directory_descriptor = openat(
            descriptor,
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let mut buffer = [MaybeUninit::<u8>::uninit(); 8192];
        let mut directory = RawDir::new(&directory_descriptor, &mut buffer);
        while let Some(entry) = directory.next() {
            let entry = entry?;
            let name = entry.file_name().to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            let stat = match statat(
                &directory_descriptor,
                entry.file_name(),
                AtFlags::SYMLINK_NOFOLLOW,
            ) {
                Ok(stat) => stat,
                Err(Errno::NOENT) => {
                    return Err(Error::new(
                        ErrorKind::PermissionDenied,
                        "grant tree changed during inspection",
                    ));
                }
                Err(error) => return Err(error.into()),
            };
            let file_type = FileType::from_raw_mode(stat.st_mode);
            if file_type.is_symlink() {
                continue;
            }
            let child = match openat(
                &directory_descriptor,
                entry.file_name(),
                OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            ) {
                Ok(child) => child,
                Err(Errno::NOENT) => {
                    return Err(Error::new(
                        ErrorKind::PermissionDenied,
                        "grant tree changed during inspection",
                    ));
                }
                Err(error) => return Err(error.into()),
            };
            let child_stat = fstat(&child)?;
            let child_type = FileType::from_raw_mode(child_stat.st_mode);
            if child_type.is_symlink()
                || child_stat.st_dev != stat.st_dev
                || child_stat.st_ino != stat.st_ino
                || child_stat.st_mode != stat.st_mode
            {
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "grant tree changed during inspection",
                ));
            }
            let mount = Self::mount_identity(&child)?;
            if &mount != root_mount {
                return Err(Error::new(ErrorKind::PermissionDenied, "mount boundary"));
            }
            if !file_type.is_dir() && !file_type.is_file() {
                if reject_special_endpoints {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        "special endpoint in grant",
                    ));
                }
                continue;
            }
            if file_type.is_dir() {
                let child_directory = match openat(
                    &directory_descriptor,
                    entry.file_name(),
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                    Mode::empty(),
                ) {
                    Ok(child_directory) => child_directory,
                    Err(Errno::NOENT) => {
                        return Err(Error::new(
                            ErrorKind::PermissionDenied,
                            "grant tree changed during inspection",
                        ));
                    }
                    Err(error) => return Err(error.into()),
                };
                let directory_stat = fstat(&child_directory)?;
                if directory_stat.st_dev != child_stat.st_dev
                    || directory_stat.st_ino != child_stat.st_ino
                    || !FileType::from_raw_mode(directory_stat.st_mode).is_dir()
                {
                    return Err(Error::new(
                        ErrorKind::PermissionDenied,
                        "grant tree changed during inspection",
                    ));
                }
                Self::scan_tree(
                    &child_directory,
                    root_mount,
                    output,
                    reject_special_endpoints,
                )?;
            }
            output.push(TreeEntry {
                name: name.to_vec(),
                kind: Self::object_kind(file_type)?,
                identity: FileIdentity {
                    device: stat.st_dev,
                    inode: stat.st_ino,
                },
                mount,
            });
        }
        Ok(())
    }

    pub(crate) fn normalize_link(parent: &str, target: &str) -> Result<String> {
        let mut components = if target.starts_with('/') {
            Vec::new()
        } else {
            parent
                .trim_start_matches('/')
                .split('/')
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect()
        };
        for component in target.split('/') {
            match component {
                "" | "." => {}
                ".." => {
                    if components.pop().is_none() {
                        return Err(Error::new(
                            ErrorKind::PermissionDenied,
                            "symlink escapes sysfs root",
                        ));
                    }
                }
                value if value.chars().any(char::is_control) => {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "control character in symlink",
                    ));
                }
                value => components.push(value.to_owned()),
            }
        }
        Ok(format!("/{}", components.join("/")))
    }
}

#[cfg(test)]
mod tests {
    use crate::{FsRoot, PathExpectation, WalkOptions};
    use rustix::process::getuid;
    use std::{
        env::temp_dir,
        fs::{create_dir, remove_dir_all, write},
        io::Result,
        os::unix::{fs::symlink, net::UnixListener},
        path::PathBuf,
        process::id,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    struct TemporaryDirectory(PathBuf);

    impl TemporaryDirectory {
        fn new() -> Result<Self> {
            let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path = temp_dir().join(format!("app-safe-fs-{}-{sequence}", id()));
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

    fn file_options() -> WalkOptions {
        WalkOptions {
            allow_mount_crossing: false,
            create_missing_directories: false,
            require_directory: false,
            readable: true,
            expectation: PathExpectation {
                owner: None,
                mode: None,
            },
        }
    }

    #[test]
    fn rejects_traversal_and_symlink_components() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        write(directory.0.join("target"), b"safe")?;
        symlink("target", directory.0.join("link"))?;
        let root = FsRoot::open_absolute(directory.path(), None)?;
        assert!(root.walk("../outside", file_options()).is_err());
        assert!(root.walk("link", file_options()).is_err());
        Ok(())
    }

    #[test]
    fn absolute_owner_expectation_applies_to_the_final_directory() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        let root = FsRoot::open_absolute(directory.path(), Some(getuid().as_raw()))?;
        assert_eq!(root.display_path(), directory.path());
        Ok(())
    }

    #[test]
    fn tree_scan_does_not_follow_symlinks_and_can_be_repeated() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        create_dir(directory.0.join("nested"))?;
        write(directory.0.join("nested/file"), b"safe")?;
        symlink("/etc", directory.0.join("external"))?;
        let root = FsRoot::open_absolute(directory.path(), None)?;
        let first = root.tree_entries()?;
        let second = root.tree_entries()?;
        assert_eq!(first.entries.len(), 2);
        assert_eq!(second.entries.len(), 2);
        assert!(first
            .entries
            .iter()
            .all(|entry| entry.name.as_slice() != b"external"));
        Ok(())
    }

    #[test]
    fn volume_submount_scan_allows_runtime_sockets() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        let _socket = UnixListener::bind(directory.0.join("runtime.sock"))?;
        let root = FsRoot::open_absolute(directory.path(), None)?;
        assert!(root.reject_submounts().is_ok());
        assert!(root.tree_entries().is_err());
        Ok(())
    }

    #[test]
    fn sysfs_link_resolution_stays_beneath_its_open_root() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        create_dir(directory.0.join("dev"))?;
        create_dir(directory.0.join("dev/char"))?;
        create_dir(directory.0.join("devices"))?;
        create_dir(directory.0.join("devices/device"))?;
        symlink("../../devices/device", directory.0.join("dev/char/1:3"))?;
        symlink("../../../../etc", directory.0.join("dev/char/1:4"))?;
        let root = FsRoot::open_absolute(directory.path(), None)?;
        assert!(root
            .resolve_link_target("dev/char/1:3")?
            .ends_with("/devices/device"));
        assert!(root.resolve_link_target("dev/char/1:4").is_err());
        Ok(())
    }

    #[test]
    fn rejects_crossing_a_mounted_proc_boundary() -> Result<()> {
        let root = FsRoot::open_absolute("/", None)?;
        let root_mount = FsRoot::mount_identity(root.descriptor())?;
        let proc = root.walk(
            "proc",
            WalkOptions {
                allow_mount_crossing: true,
                require_directory: true,
                ..file_options()
            },
        )?;
        if proc.mount != root_mount {
            assert!(root
                .walk(
                    "proc",
                    WalkOptions {
                        allow_mount_crossing: false,
                        require_directory: true,
                        ..file_options()
                    }
                )
                .is_err());
        }
        Ok(())
    }
}
