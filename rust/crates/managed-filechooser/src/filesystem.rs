use crate::types::{
    CallerPath, Candidate, FileIdentity, Grant, LeafLocation, ManagedEntry, RequestId,
};
use rustix::{
    fd::OwnedFd,
    fs::{
        fstat, ftruncate, mkdirat, openat, statat, statx, unlinkat, AtFlags, FileType, Mode,
        OFlags, StatxFlags, CWD,
    },
    io::{dup, write, Errno},
    process::getuid,
    rand::{getrandom, GetRandomFlags},
};
use std::{
    fs::File,
    io::{Error, ErrorKind, Read, Result},
    path::Path,
};

const MAX_RESULT_BYTES: usize = 1_048_576;

pub(super) struct FileSystem;

pub(super) struct RequestResultFile {
    directory: OwnedFd,
    id: RequestId,
    identity: FileIdentity,
}

impl FileSystem {
    pub(super) fn state_directory(host_home: &str, domain: &str) -> Result<OwnedFd> {
        if !Self::canonical_absolute(host_home) || !Self::safe_component(domain) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "host HOME or managed domain is not canonical",
            ));
        }
        let mut current = Self::open_directory(host_home)?;
        if fstat(&current)?.st_uid != getuid().as_raw() {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "host HOME has unexpected ownership",
            ));
        }
        for (name, private) in [
            (".sandboxes", true),
            (domain, true),
            (".local", false),
            ("state", false),
            ("managed-app-filechooser", true),
        ] {
            current = Self::open_or_create_directory(&current, name, private)?;
        }
        Ok(current)
    }

    pub(super) fn initial_path_allowed(entry: &ManagedEntry, path: &str) -> bool {
        if !Self::canonical_absolute(path) {
            return false;
        }
        Self::has_prefix(path, &entry.home)
            || entry
                .grants
                .iter()
                .any(|grant| Self::has_prefix(path, &grant.internal))
    }

    pub(super) fn validate_selection(
        entry: &ManagedEntry,
        host_home: &str,
        selected: &str,
        directory: bool,
        save: bool,
    ) -> Result<CallerPath> {
        let candidate = Self::map_selection(entry, host_home, selected)?;
        let grant_root = Self::open_mount_root(&candidate.root)?;
        let grant_mount_id = Self::mount_id(&grant_root)?;
        if save {
            if candidate.mode != "rw" {
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "SaveFile cannot use a read-only grant",
                ));
            }
            let leaf = Self::locate_leaf(&candidate.root, &candidate.suffix)?;
            let target = Self::open_save_target(&leaf)?;
            let object = target.as_ref().unwrap_or(&leaf.parent);
            Self::validate_mount_id(grant_mount_id, object)?;
        } else {
            let leaf = Self::locate_leaf(&candidate.root, &candidate.suffix)?;
            let flags = if directory {
                OFlags::RDONLY | OFlags::DIRECTORY
            } else {
                OFlags::RDONLY | OFlags::NONBLOCK
            } | OFlags::CLOEXEC
                | OFlags::NOFOLLOW;
            let descriptor = openat(&leaf.parent, leaf.name.as_str(), flags, Mode::empty())?;
            let info = fstat(&descriptor)?;
            Self::validate_mount_id(grant_mount_id, &descriptor)?;
            let kind = FileType::from_raw_mode(info.st_mode);
            if directory && !kind.is_dir() {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "directory chooser returned a non-directory",
                ));
            }
            if !directory && !kind.is_file() {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "file chooser returned a non-regular file",
                ));
            }
        }
        Ok(CallerPath(selected.to_owned()))
    }

    fn open_mount_root(path: &str) -> Result<OwnedFd> {
        if !Self::canonical_absolute(path) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "grant root is not a canonical absolute path",
            ));
        }
        openat(
            CWD,
            path,
            OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .map_err(Into::into)
    }

    fn mount_id(descriptor: &OwnedFd) -> Result<u64> {
        let info = statx(descriptor, "", AtFlags::EMPTY_PATH, StatxFlags::MNT_ID)?;
        if info.stx_mask & StatxFlags::MNT_ID.bits() == 0 {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "kernel did not return mount identity for grant validation",
            ));
        }
        Ok(info.stx_mnt_id)
    }

    fn validate_mount_id(expected: u64, descriptor: &OwnedFd) -> Result<()> {
        if Self::mount_id(descriptor)? != expected {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "chooser selection crossed a grant mount boundary",
            ));
        }
        Ok(())
    }

    pub(super) fn write_output(path: &str, caller_paths: &[CallerPath]) -> Result<()> {
        if !Self::canonical_absolute(path) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "portal output path must be absolute and canonical",
            ));
        }
        let leaf = Self::absolute_leaf(path)?;
        let descriptor = Self::open_output_target(&leaf)?;
        let info = fstat(&descriptor)?;
        if !FileType::from_raw_mode(info.st_mode).is_file() || info.st_uid != getuid().as_raw() {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "portal output file has unsafe identity or type",
            ));
        }
        ftruncate(&descriptor, 0)?;
        let mut payload = Vec::new();
        for caller_path in caller_paths {
            let path = &caller_path.0;
            if path.contains('\n') || path.contains('\0') {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "caller path cannot be represented as one output line",
                ));
            }
            payload.extend_from_slice(path.as_bytes());
            payload.push(b'\n');
        }
        Self::write_all(&descriptor, &payload)
    }

    fn map_selection(entry: &ManagedEntry, host_home: &str, selected: &str) -> Result<Candidate> {
        if !Self::canonical_absolute(selected) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "chooser returned a non-canonical absolute path",
            ));
        }
        let mut candidates = Vec::new();
        if Self::has_prefix(selected, &entry.home) {
            candidates.push((
                entry.home.len(),
                Candidate {
                    root: format!(
                        "{}/.sandboxes/{}",
                        host_home.trim_end_matches('/'),
                        entry.domain
                    ),
                    suffix: Self::suffix(selected, &entry.home),
                    mode: "rw".to_owned(),
                },
            ));
        }
        for grant in &entry.grants {
            if Self::has_prefix(selected, &grant.internal) {
                candidates.push((
                    grant.internal.len(),
                    Self::grant_candidate(grant, host_home, selected),
                ));
            }
        }
        let candidate = candidates
            .into_iter()
            .max_by_key(|(internal_length, _)| *internal_length)
            .map(|(_, candidate)| candidate)
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::PermissionDenied,
                    "chooser returned a path outside the entry HOME and grants",
                )
            })?;
        if !Self::canonical_relative(&candidate.suffix, true) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "chooser returned a path with invalid components",
            ));
        }
        Ok(candidate)
    }

    fn grant_candidate(grant: &Grant, host_home: &str, selected: &str) -> Candidate {
        let base = if grant.base == "HOME" {
            host_home
        } else {
            &grant.base
        };
        let root = if grant.path.is_empty() {
            base.to_owned()
        } else if base == "/" {
            format!("/{0}", grant.path)
        } else {
            format!("{}/{}/", base.trim_end_matches('/'), grant.path)
                .trim_end_matches('/')
                .to_owned()
        };
        Candidate {
            root,
            suffix: Self::suffix(selected, &grant.internal),
            mode: grant.mode.clone(),
        }
    }

    fn suffix(path: &str, prefix: &str) -> String {
        if path == prefix {
            String::new()
        } else if prefix == "/" {
            path.trim_start_matches('/').to_owned()
        } else {
            path[prefix.len() + 1..].to_owned()
        }
    }

    fn locate_leaf(root: &str, suffix: &str) -> Result<LeafLocation> {
        let components = if suffix.is_empty() {
            Vec::new()
        } else {
            suffix.split('/').collect::<Vec<_>>()
        };
        if components.is_empty() {
            return Self::absolute_leaf(root);
        }
        let mut parent = Self::open_directory(root)?;
        for component in &components[..components.len() - 1] {
            parent = openat(&parent, *component, Self::directory_flags(), Mode::empty())?;
        }
        let name = components
            .last()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "empty selected path"))?;
        Ok(LeafLocation {
            parent,
            name: (*name).to_owned(),
        })
    }

    fn absolute_leaf(path: &str) -> Result<LeafLocation> {
        if path == "/" {
            return Ok(LeafLocation {
                parent: Self::open_directory("/")?,
                name: ".".to_owned(),
            });
        }
        let parent_path = Path::new(path)
            .parent()
            .and_then(Path::to_str)
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "path has no parent"))?;
        let name = Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "path has no file name"))?;
        if !Self::safe_component(name) {
            return Err(Error::new(ErrorKind::InvalidInput, "unsafe path leaf"));
        }
        Ok(LeafLocation {
            parent: Self::open_directory(parent_path)?,
            name: name.to_owned(),
        })
    }

    fn open_save_target(leaf: &LeafLocation) -> Result<Option<OwnedFd>> {
        match statat(&leaf.parent, leaf.name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(metadata) if FileType::from_raw_mode(metadata.st_mode).is_file() => openat(
                &leaf.parent,
                leaf.name.as_str(),
                OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map(Some)
            .map_err(Into::into),
            Ok(_) => Err(Error::new(
                ErrorKind::InvalidInput,
                "SaveFile target is not a regular file",
            )),
            Err(Errno::NOENT) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn open_output_target(leaf: &LeafLocation) -> Result<OwnedFd> {
        let existing_flags = OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        loop {
            match openat(
                &leaf.parent,
                leaf.name.as_str(),
                existing_flags,
                Mode::empty(),
            ) {
                Ok(descriptor) => return Ok(descriptor),
                Err(Errno::NOENT) => {
                    let create_flags = OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NONBLOCK
                        | OFlags::CLOEXEC
                        | OFlags::NOFOLLOW;
                    match openat(
                        &leaf.parent,
                        leaf.name.as_str(),
                        create_flags,
                        Mode::from_raw_mode(0o600),
                    ) {
                        Ok(descriptor) => return Ok(descriptor),
                        Err(Errno::EXIST) => continue,
                        Err(error) => return Err(error.into()),
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn open_directory(path: &str) -> Result<OwnedFd> {
        if !Self::canonical_absolute(path) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "authorized root is not a canonical absolute path",
            ));
        }
        let mut descriptor = openat(CWD, "/", Self::directory_flags(), Mode::empty())?;
        if path == "/" {
            return Ok(descriptor);
        }
        for component in path[1..].split('/') {
            descriptor = openat(
                &descriptor,
                component,
                Self::directory_flags(),
                Mode::empty(),
            )?;
        }
        Ok(descriptor)
    }

    fn open_or_create_directory(parent: &OwnedFd, name: &str, private: bool) -> Result<OwnedFd> {
        if !Self::safe_component(name) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "unsafe chooser state path component",
            ));
        }
        let descriptor = match openat(parent, name, Self::directory_flags(), Mode::empty()) {
            Ok(descriptor) => descriptor,
            Err(Errno::NOENT) => {
                match mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
                openat(parent, name, Self::directory_flags(), Mode::empty())?
            }
            Err(error) => return Err(error.into()),
        };
        let info = fstat(&descriptor)?;
        if !FileType::from_raw_mode(info.st_mode).is_dir() || info.st_uid != getuid().as_raw() {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "chooser state directory has unsafe ownership or type",
            ));
        }
        if private && info.st_mode & 0o077 != 0 {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "chooser state directory has unsafe permissions",
            ));
        }
        Ok(descriptor)
    }

    fn canonical_absolute(path: &str) -> bool {
        if !path.starts_with('/') || path.contains('\0') || path.chars().any(char::is_control) {
            return false;
        }
        path == "/" || Self::canonical_relative(&path[1..], false)
    }

    fn directory_flags() -> OFlags {
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW
    }

    fn canonical_relative(path: &str, empty_allowed: bool) -> bool {
        if path.contains('\0') || path.chars().any(char::is_control) {
            return false;
        }
        if path.is_empty() {
            return empty_allowed;
        }
        path.split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
    }

    fn safe_component(value: &str) -> bool {
        !value.is_empty()
            && value != "."
            && value != ".."
            && !value.contains('/')
            && !value.contains('\0')
            && !value.chars().any(char::is_control)
    }

    fn has_prefix(path: &str, root: &str) -> bool {
        if root == "/" {
            path.starts_with('/')
        } else {
            path == root || path.starts_with(&format!("{root}/"))
        }
    }

    fn write_all(descriptor: &OwnedFd, payload: &[u8]) -> Result<()> {
        let mut written = 0;
        while written < payload.len() {
            match write(descriptor, &payload[written..]) {
                Ok(0) => {
                    return Err(Error::new(
                        ErrorKind::WriteZero,
                        "portal output write made no progress",
                    ));
                }
                Ok(count) => written += count,
                Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

impl RequestResultFile {
    pub(super) fn create(state: &OwnedFd) -> Result<Self> {
        let directory = dup(state)?;
        for _ in 0..4 {
            let mut random = [0_u8; 16];
            getrandom(&mut random, GetRandomFlags::empty())?;
            let id = random
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            let descriptor = match openat(
                &directory,
                id.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::from_raw_mode(0o600),
            ) {
                Ok(descriptor) => descriptor,
                Err(Errno::EXIST) => continue,
                Err(error) => return Err(error.into()),
            };
            let info = fstat(&descriptor)?;
            if !FileType::from_raw_mode(info.st_mode).is_file()
                || info.st_uid != getuid().as_raw()
                || info.st_nlink != 1
                || info.st_mode & 0o077 != 0
            {
                let _ = unlinkat(&directory, id.as_str(), AtFlags::empty());
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "created chooser result file has unsafe identity or permissions",
                ));
            }
            return Ok(Self {
                directory,
                id,
                identity: FileIdentity {
                    device: info.st_dev,
                    inode: info.st_ino,
                },
            });
        }
        Err(Error::new(
            ErrorKind::AlreadyExists,
            "could not allocate a unique chooser request id",
        ))
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn read_lines(&self) -> Result<Vec<String>> {
        let before = statat(&self.directory, self.id.as_str(), AtFlags::SYMLINK_NOFOLLOW)?;
        if (FileIdentity {
            device: before.st_dev,
            inode: before.st_ino,
        }) != self.identity
        {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "chooser replaced its request result file",
            ));
        }
        let descriptor = openat(
            &self.directory,
            self.id.as_str(),
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )?;
        let info = fstat(&descriptor)?;
        let identity = FileIdentity {
            device: info.st_dev,
            inode: info.st_ino,
        };
        if !FileType::from_raw_mode(info.st_mode).is_file()
            || info.st_uid != getuid().as_raw()
            || info.st_nlink != 1
            || info.st_mode & 0o077 != 0
            || info.st_size < 0
            || info.st_size as usize > MAX_RESULT_BYTES
            || identity != self.identity
        {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "chooser result file has unsafe identity, size, or permissions",
            ));
        }
        let mut bytes = Vec::new();
        let mut file = File::from(descriptor);
        file.by_ref()
            .take((MAX_RESULT_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_RESULT_BYTES {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "chooser result exceeds one MiB",
            ));
        }
        let output = String::from_utf8(bytes)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "chooser result is not UTF-8"))?;
        if output.contains('\0') {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "chooser result contains a NUL byte",
            ));
        }
        if output.is_empty() {
            return Ok(Vec::new());
        }
        let lines = output.strip_suffix('\n').unwrap_or(&output);
        let values = lines.split('\n').map(str::to_owned).collect::<Vec<_>>();
        if values
            .iter()
            .any(|value| value.is_empty() || value.chars().any(char::is_control))
        {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "chooser result contains an empty or invalid path line",
            ));
        }
        Ok(values)
    }
}

impl Drop for RequestResultFile {
    fn drop(&mut self) {
        let _ = unlinkat(&self.directory, self.id.as_str(), AtFlags::empty());
    }
}

#[cfg(test)]
mod tests {
    use super::{FileSystem, RequestResultFile};
    use crate::types::{CallerPath, Grant, ManagedEntry};
    use std::{
        env::temp_dir,
        fs::{
            create_dir_all, read_to_string, remove_dir_all, remove_file, set_permissions, write,
            Permissions,
        },
        io::Result,
        os::unix::{fs::symlink, fs::PermissionsExt},
        path::PathBuf,
        process::id,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    struct TemporaryDirectory(PathBuf);

    impl TemporaryDirectory {
        fn new() -> Result<Self> {
            let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path = temp_dir().join(format!("managed-filechooser-{}-{sequence}", id()));
            create_dir_all(&path)?;
            set_permissions(&path, Permissions::from_mode(0o700))?;
            Ok(Self(path))
        }

        fn string(&self) -> &str {
            self.0.to_str().expect("temporary path must be UTF-8")
        }
    }

    impl Drop for TemporaryDirectory {
        fn drop(&mut self) {
            let _ = remove_dir_all(&self.0);
        }
    }

    fn entry() -> ManagedEntry {
        ManagedEntry {
            app_id: "demo".to_owned(),
            entry: "app".to_owned(),
            domain: "demo".to_owned(),
            home: "/home/app".to_owned(),
            grants: vec![Grant {
                internal: "/grants/input".to_owned(),
                base: "HOME".to_owned(),
                path: "input.txt".to_owned(),
                mode: "ro".to_owned(),
                kind: "file".to_owned(),
            }],
        }
    }

    #[test]
    fn selected_paths_are_opened_without_following_symlinks() -> Result<()> {
        let home = TemporaryDirectory::new()?;
        let sandbox = home.0.join(".sandboxes/demo");
        create_dir_all(&sandbox)?;
        write(sandbox.join("target"), b"safe")?;
        symlink("target", sandbox.join("link"))?;
        let mut managed = entry();
        managed.grants.clear();
        assert_eq!(
            FileSystem::validate_selection(
                &managed,
                home.string(),
                "/home/app/target",
                false,
                false,
            )?
            .0,
            "/home/app/target"
        );
        assert!(FileSystem::validate_selection(
            &managed,
            home.string(),
            "/home/app/link",
            false,
            false,
        )
        .is_err());
        Ok(())
    }

    #[test]
    fn selections_cannot_cross_a_mount_boundary_inside_a_grant() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        let grant_root = FileSystem::open_mount_root(directory.string())?;
        let proc_root = FileSystem::open_mount_root("/proc")?;
        let grant_mount = FileSystem::mount_id(&grant_root)?;

        assert!(FileSystem::validate_mount_id(grant_mount, &proc_root).is_err());
        Ok(())
    }

    #[test]
    fn longest_internal_prefix_selects_the_grant_source() -> Result<()> {
        let home = TemporaryDirectory::new()?;
        let sandbox = home.0.join(".sandboxes/demo/deep");
        let grant_root = home.0.join("grant-root");
        create_dir_all(&sandbox)?;
        create_dir_all(&grant_root)?;
        write(sandbox.join("chosen.txt"), b"home")?;
        write(grant_root.join("chosen.txt"), b"grant")?;
        let mut managed = entry();
        managed.grants = vec![Grant {
            internal: "/home/app/deep".to_owned(),
            base: home.string().to_owned(),
            path: "grant-root".to_owned(),
            mode: "ro".to_owned(),
            kind: "directory".to_owned(),
        }];
        assert_eq!(
            FileSystem::validate_selection(
                &managed,
                home.string(),
                "/home/app/deep/chosen.txt",
                false,
                false,
            )?
            .0,
            "/home/app/deep/chosen.txt"
        );
        Ok(())
    }

    #[test]
    fn home_target_grants_validate_host_objects_and_return_caller_paths() -> Result<()> {
        let home = TemporaryDirectory::new()?;
        let grant_root = home.0.join("Chooser target");
        create_dir_all(&grant_root)?;
        write(grant_root.join("existing.txt"), b"grant")?;
        let mut managed = entry();
        managed.grants = vec![Grant {
            internal: "/home/app/Chooser target".to_owned(),
            base: "HOME".to_owned(),
            path: "Chooser target".to_owned(),
            mode: "rw".to_owned(),
            kind: "directory".to_owned(),
        }];

        assert_eq!(
            FileSystem::validate_selection(
                &managed,
                home.string(),
                "/home/app/Chooser target/existing.txt",
                false,
                false,
            )?
            .0,
            "/home/app/Chooser target/existing.txt"
        );
        assert_eq!(
            FileSystem::validate_selection(
                &managed,
                home.string(),
                "/home/app/Chooser target/saved.txt",
                false,
                true,
            )?
            .0,
            "/home/app/Chooser target/saved.txt"
        );
        assert!(!grant_root.join("saved.txt").exists());
        Ok(())
    }

    #[test]
    fn output_writer_preserves_caller_paths_and_selection_order() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        let output = directory.0.join("output");
        FileSystem::write_output(
            output.to_str().expect("UTF-8 output path"),
            &[
                CallerPath("/grants/coding/a".to_owned()),
                CallerPath("/home/app/document.txt".to_owned()),
            ],
        )?;
        assert_eq!(
            read_to_string(output)?,
            "/grants/coding/a\n/home/app/document.txt\n"
        );
        Ok(())
    }

    #[test]
    fn rejects_read_only_save_and_symlinked_portal_output() -> Result<()> {
        let home = TemporaryDirectory::new()?;
        write(home.0.join("input.txt"), b"read only")?;
        assert!(FileSystem::validate_selection(
            &entry(),
            home.string(),
            "/grants/input",
            false,
            true,
        )
        .is_err());

        let target = home.0.join("target");
        let output = home.0.join("output");
        write(&target, b"keep")?;
        symlink(&target, &output)?;
        assert!(FileSystem::write_output(
            output.to_str().expect("UTF-8 output path"),
            &[CallerPath("/selected/file".to_owned())],
        )
        .is_err());
        assert_eq!(read_to_string(target)?, "keep");
        Ok(())
    }

    #[test]
    fn result_file_replacement_and_oversize_content_are_rejected() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        let descriptor = FileSystem::open_directory(directory.string())?;
        let replaced = RequestResultFile::create(&descriptor)?;
        let path = directory.0.join(replaced.id());
        remove_file(&path)?;
        symlink("target", &path)?;
        assert!(replaced.read_lines().is_err());
        drop(replaced);

        let oversized = RequestResultFile::create(&descriptor)?;
        assert_eq!(oversized.id().len(), 32);
        assert!(oversized
            .id()
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        write(directory.0.join(oversized.id()), vec![b'x'; 1_048_577])?;
        assert!(oversized.read_lines().is_err());
        Ok(())
    }

    #[test]
    fn state_directory_rejects_symlinked_sandbox_parent() -> Result<()> {
        let home = TemporaryDirectory::new()?;
        symlink("/tmp", home.0.join(".sandboxes"))?;
        assert!(FileSystem::state_directory(home.string(), "demo").is_err());
        Ok(())
    }

    #[test]
    fn result_file_permissions_are_checked_before_reading() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        let descriptor = FileSystem::open_directory(directory.string())?;
        let result = RequestResultFile::create(&descriptor)?;
        let path = directory.0.join(result.id());
        set_permissions(&path, Permissions::from_mode(0o644))?;
        assert!(result.read_lines().is_err());
        Ok(())
    }
}
