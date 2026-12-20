use crate::{
    path::FsRoot,
    types::{FileIdentity, ObjectKind},
    VerifiedPath,
};
use app_plan::{
    AccessMode, ConflictGrant, GrantKind, GrantSource, Mount, MountKind, MountSource, Nullable,
};
use rustix::fs::{fstat, major, minor};
use std::io::{Error, ErrorKind, Result};

#[derive(Debug)]
pub struct GrantTree {
    source: GrantSource,
    root: VerifiedPath,
    directory: bool,
    chain: Vec<FileIdentity>,
    descendants: Vec<FileIdentity>,
    access: AccessMode,
    mount_kind: MountKind,
}

impl GrantTree {
    pub fn source(&self) -> &GrantSource {
        &self.source
    }

    pub fn root(&self) -> &VerifiedPath {
        &self.root
    }

    pub fn is_directory(&self) -> bool {
        self.directory
    }

    pub fn mount_kind(&self) -> &MountKind {
        &self.mount_kind
    }
}

#[derive(Debug)]
pub struct GrantResolver {
    home: FsRoot,
    home_path: String,
}

impl GrantResolver {
    pub fn new(home_path: &str, owner: u32) -> Result<Self> {
        let home = FsRoot::open_absolute(home_path, Some(owner))?;
        Ok(Self {
            home,
            home_path: home_path.to_owned(),
        })
    }

    pub fn resolve(&self, source: &GrantSource, inspect_tree: bool) -> Result<GrantTree> {
        let directory = source.kind == GrantKind::Directory;
        let (root, source_path) = if source.base == "HOME" {
            (&self.home, source.path.as_str())
        } else {
            if Self::paths_overlap(&source.base, &self.home_path) {
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "registered root overlaps HOME",
                ));
            }
            let external = FsRoot::open_absolute(&source.base, None)?;
            let parent_path = Self::parent_path(&source.base)?;
            let parent = FsRoot::open_absolute(parent_path, None)?;
            let root_mount = FsRoot::mount_identity(external.descriptor())?;
            let parent_mount = FsRoot::mount_identity(parent.descriptor())?;
            let separate_mount = root_mount != parent_mount;
            let stat = fstat(external.descriptor())?;
            let device = format!("{}:{}", major(stat.st_dev), minor(stat.st_dev));
            match &source.device {
                Nullable::Value(expected) => {
                    if expected != &device || !separate_mount {
                        return Err(Error::new(
                            ErrorKind::PermissionDenied,
                            "expected registered mount and device",
                        ));
                    }
                }
                Nullable::Null(()) if separate_mount => {
                    return Err(Error::new(
                        ErrorKind::PermissionDenied,
                        "external mount requires registered device identity",
                    ));
                }
                Nullable::Null(()) => {}
            }
            let result =
                Self::resolve_from_root(source, &external, &source.path, directory, inspect_tree)?;
            return Ok(result);
        };
        Self::resolve_from_root(source, root, source_path, directory, inspect_tree)
    }

    pub fn resolve_mounts(
        &self,
        mounts: &[Mount],
        conflicts: &[ConflictGrant],
    ) -> Result<Vec<GrantTree>> {
        let mut pinned = Vec::new();
        let mut other_own = Vec::new();
        for mount in mounts {
            if mount.kind != MountKind::Grant {
                continue;
            }
            let MountSource::Grant(source) = &mount.source else {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "grant mount has no grant source",
                ));
            };
            let mut tree = self.resolve(source, true)?;
            tree.access = mount.access.clone();
            for (previous_id, previous) in &pinned {
                Self::require_no_overlap(previous, &tree, false).map_err(|_| {
                    Error::new(
                        ErrorKind::PermissionDenied,
                        format!(
                            "overlapping grants after resolution: {previous_id} and {}",
                            mount.id
                        ),
                    )
                })?;
            }
            pinned.push((mount.id.clone(), tree));
        }
        for conflict in conflicts {
            let candidate = match self.resolve(&conflict.source, true) {
                Ok(candidate) => candidate,
                Err(_) => continue,
            };
            other_own.push((conflict.id.as_str(), candidate));
        }
        for (own_id, own) in &pinned {
            for (other_id, other) in &other_own {
                Self::require_no_overlap(own, other, true).map_err(|_| {
                    Error::new(
                        ErrorKind::PermissionDenied,
                        format!("overlapping grants after resolution: {own_id} and {other_id}"),
                    )
                })?;
            }
        }
        Ok(pinned.into_iter().map(|(_, tree)| tree).collect())
    }

    fn resolve_from_root(
        source: &GrantSource,
        root: &FsRoot,
        source_path: &str,
        directory: bool,
        inspect_tree: bool,
    ) -> Result<GrantTree> {
        let (verified, chain) = root.identity_chain(source_path, directory)?;
        if !directory && verified.kind() != &ObjectKind::RegularFile {
            return Err(Error::new(ErrorKind::InvalidInput, "expected regular file"));
        }
        let descendants = if inspect_tree && directory {
            let scan_root = FsRoot::from_verified(&verified)?;
            scan_root
                .tree_entries()?
                .entries
                .into_iter()
                .map(|entry| entry.identity)
                .collect()
        } else {
            Vec::new()
        };
        Ok(GrantTree {
            source: source.clone(),
            root: verified,
            directory,
            chain,
            descendants,
            access: source.mode.clone(),
            mount_kind: MountKind::Grant,
        })
    }

    fn require_no_overlap(left: &GrantTree, right: &GrantTree, permit_shared: bool) -> Result<()> {
        let overlaps = left.root.identity() == right.root.identity()
            || (left.directory
                && (right.chain.contains(left.root.identity())
                    || left.descendants.contains(right.root.identity())))
            || (right.directory
                && (left.chain.contains(right.root.identity())
                    || right.descendants.contains(left.root.identity())));
        if !overlaps {
            return Ok(());
        }
        let shared = permit_shared
            && left.directory
            && right.directory
            && left.root.identity() == right.root.identity()
            && left.access == right.access
            && matches!((&left.source.share, &right.source.share), (Nullable::Value(a), Nullable::Value(b)) if a == b);
        if shared {
            Ok(())
        } else {
            Err(Error::new(
                ErrorKind::PermissionDenied,
                "overlapping grants after resolution",
            ))
        }
    }

    fn paths_overlap(left: &str, right: &str) -> bool {
        left == "/"
            || right == "/"
            || left == right
            || left
                .strip_prefix(right)
                .is_some_and(|rest| rest.starts_with('/'))
            || right
                .strip_prefix(left)
                .is_some_and(|rest| rest.starts_with('/'))
    }

    fn parent_path(path: &str) -> Result<&str> {
        path.rsplit_once('/')
            .map(|(parent, _)| if parent.is_empty() { "/" } else { parent })
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "external root must be absolute"))
    }
}

#[cfg(test)]
mod tests {
    use crate::GrantResolver;
    use app_plan::{
        AccessMode, ConflictGrant, GrantKind, GrantSource, GrantTarget, Mount, MountKind,
        MountPresence, MountSource, Nullable,
    };
    use std::{
        env::temp_dir,
        fs::{create_dir, hard_link, metadata, remove_dir_all, write},
        io::Result,
        os::unix::fs::MetadataExt,
        path::PathBuf,
        process::id,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    struct TemporaryDirectory(PathBuf);

    impl TemporaryDirectory {
        fn new() -> Result<Self> {
            let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path = temp_dir().join(format!("app-safe-grants-{}-{sequence}", id()));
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

    fn grant(path: &str, kind: GrantKind, share: Nullable<String>) -> GrantSource {
        GrantSource {
            base: "HOME".to_owned(),
            path: path.to_owned(),
            kind,
            mode: AccessMode::ReadOnly,
            purpose: "test".to_owned(),
            reason: "test grant".to_owned(),
            share,
            target: GrantTarget {
                home: Nullable::Null(()),
            },
            device: Nullable::Null(()),
        }
    }

    fn mount(id: &str, source: GrantSource) -> Mount {
        Mount {
            id: id.to_owned(),
            owner: "test".to_owned(),
            kind: MountKind::Grant,
            source: MountSource::Grant(source),
            target: format!("/grant/{id}"),
            access: AccessMode::ReadOnly,
            reason: "test grant".to_owned(),
            presence: MountPresence::Required,
        }
    }

    #[test]
    fn hard_linked_grants_are_rejected() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        write(directory.0.join("first"), b"same inode")?;
        hard_link(directory.0.join("first"), directory.0.join("second"))?;
        let owner = metadata(&directory.0)?.uid();
        let resolver = GrantResolver::new(directory.path(), owner)?;
        let grants = vec![
            mount("first", grant("first", GrantKind::File, Nullable::Null(()))),
            mount(
                "second",
                grant("second", GrantKind::File, Nullable::Null(())),
            ),
        ];
        let error = resolver.resolve_mounts(&grants, &[]).unwrap_err();
        assert!(error.to_string().contains("first and second"));
        Ok(())
    }

    #[test]
    fn directory_grants_detect_hard_links_to_other_endpoints() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        create_dir(directory.0.join("shared"))?;
        write(directory.0.join("shared/inside"), b"same inode")?;
        hard_link(
            directory.0.join("shared/inside"),
            directory.0.join("outside-alias"),
        )?;
        let owner = metadata(&directory.0)?.uid();
        let resolver = GrantResolver::new(directory.path(), owner)?;
        let grants = vec![
            mount(
                "directory",
                grant("shared", GrantKind::Directory, Nullable::Null(())),
            ),
            mount(
                "file",
                grant("outside-alias", GrantKind::File, Nullable::Null(())),
            ),
        ];
        let error = resolver.resolve_mounts(&grants, &[]).unwrap_err();
        assert!(error.to_string().contains("directory and file"));
        Ok(())
    }

    #[test]
    fn explicit_shared_directory_is_allowed_only_for_conflict_grants() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        create_dir(directory.0.join("shared"))?;
        let owner = metadata(&directory.0)?.uid();
        let resolver = GrantResolver::new(directory.path(), owner)?;
        let share = Nullable::Value("shared-profile".to_owned());
        let own = vec![mount(
            "own",
            grant("shared", GrantKind::Directory, share.clone()),
        )];
        let conflict = ConflictGrant {
            id: "other".to_owned(),
            domain: "other-domain".to_owned(),
            source: grant("shared", GrantKind::Directory, share),
        };
        assert!(resolver.resolve_mounts(&own, &[conflict]).is_ok());
        Ok(())
    }

    #[test]
    fn shared_conflict_requires_the_effective_mount_access_to_match() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        create_dir(directory.0.join("shared"))?;
        let owner = metadata(&directory.0)?.uid();
        let resolver = GrantResolver::new(directory.path(), owner)?;
        let share = Nullable::Value("shared-profile".to_owned());
        let mut own_mount = mount("own", grant("shared", GrantKind::Directory, share.clone()));
        own_mount.access = AccessMode::ReadWrite;
        let conflict = ConflictGrant {
            id: "other".to_owned(),
            domain: "other-domain".to_owned(),
            source: grant("shared", GrantKind::Directory, share),
        };
        assert!(resolver.resolve_mounts(&[own_mount], &[conflict]).is_err());
        Ok(())
    }
}
