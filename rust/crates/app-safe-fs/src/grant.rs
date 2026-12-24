use crate::{
    path::FsRoot,
    types::{FileIdentity, ObjectKind},
    VerifiedPath,
};
use app_plan::{
    AccessMode, ConflictGrant, GrantKind, GrantSource, Mount, MountKind, MountSource, Nullable,
};
use rustix::fs::{fstat, major, minor};
use std::{
    collections::BTreeMap,
    io::{Error, ErrorKind, Result},
};
use tracing::debug;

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

    pub fn access(&self) -> &AccessMode {
        &self.access
    }
}

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
struct GrantCacheKey {
    device: u64,
    inode: u64,
    mount_id: u64,
}

#[derive(Debug, Default)]
struct GrantScanCache {
    trees: BTreeMap<GrantCacheKey, Vec<FileIdentity>>,
    scans: usize,
    tree_entry_count: usize,
}

impl GrantScanCache {
    fn descendants(&mut self, root: &VerifiedPath) -> Result<Vec<FileIdentity>> {
        let key = GrantCacheKey {
            device: root.identity().device,
            inode: root.identity().inode,
            mount_id: root.mount().id,
        };
        if let Some(entries) = self.trees.get(&key) {
            return Ok(entries.clone());
        }
        let scan_root = FsRoot::from_verified(root)?;
        let entries: Vec<FileIdentity> = scan_root
            .tree_entries()?
            .entries
            .into_iter()
            .map(|entry| entry.identity)
            .collect();
        self.scans += 1;
        self.tree_entry_count += entries.len();
        self.trees.insert(key, entries.clone());
        Ok(entries)
    }
}

#[derive(Debug, Default)]
pub struct ResolvedGrantSet {
    mounts: BTreeMap<String, GrantTree>,
    tree_scan_count: usize,
    tree_entry_count: usize,
}

impl ResolvedGrantSet {
    pub fn mount(&self, id: &str) -> Option<&GrantTree> {
        self.mounts.get(id)
    }

    pub fn tree_scan_count(&self) -> usize {
        self.tree_scan_count
    }

    pub fn tree_entry_count(&self) -> usize {
        self.tree_entry_count
    }

    pub fn len(&self) -> usize {
        self.mounts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.mounts.is_empty()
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
        let mut cache = GrantScanCache::default();
        self.resolve_with_cache(source, inspect_tree, &mut cache)
    }

    fn resolve_with_cache(
        &self,
        source: &GrantSource,
        inspect_tree: bool,
        cache: &mut GrantScanCache,
    ) -> Result<GrantTree> {
        let tree = self.resolve_endpoint(source)?;
        Self::inspect_tree(tree, inspect_tree, cache)
    }

    fn resolve_endpoint(&self, source: &GrantSource) -> Result<GrantTree> {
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
            let result = Self::resolve_from_root(source, &external, &source.path, directory)?;
            return Ok(result);
        };
        Self::resolve_from_root(source, root, source_path, directory)
    }

    fn inspect_tree(
        mut tree: GrantTree,
        inspect_tree: bool,
        cache: &mut GrantScanCache,
    ) -> Result<GrantTree> {
        if inspect_tree && tree.directory {
            tree.descendants = cache.descendants(&tree.root)?;
        }
        Ok(tree)
    }

    pub fn resolve_mounts(
        &self,
        mounts: &[Mount],
        conflicts: &[ConflictGrant],
    ) -> Result<ResolvedGrantSet> {
        debug!(
            mount_count = mounts.len(),
            conflict_count = conflicts.len(),
            message = "resolving filesystem grants"
        );
        let mut pinned = Vec::new();
        let mut other_own = Vec::new();
        let mut cache = GrantScanCache::default();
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
            let mut tree = self.resolve_with_cache(source, true, &mut cache)?;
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
            let label = conflict.ids.join(", ");
            let candidate = match self.resolve_endpoint(&conflict.source) {
                Ok(candidate) => candidate,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(Error::new(
                        error.kind(),
                        format!("conflicting grants {label} could not be verified: {error}"),
                    ));
                }
            };
            let candidate = Self::inspect_tree(candidate, true, &mut cache).map_err(|error| {
                Error::new(
                    error.kind(),
                    format!("conflicting grants {label} could not be scanned: {error}"),
                )
            })?;
            other_own.push((label, candidate));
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
        let resolved = ResolvedGrantSet {
            mounts: pinned.into_iter().collect(),
            tree_scan_count: cache.scans,
            tree_entry_count: cache.tree_entry_count,
        };
        debug!(
            resolved_mount_count = resolved.mounts.len(),
            tree_scans = resolved.tree_scan_count,
            tree_entries = resolved.tree_entry_count,
            message = "filesystem grants resolved"
        );
        Ok(resolved)
    }

    fn resolve_from_root(
        source: &GrantSource,
        root: &FsRoot,
        source_path: &str,
        directory: bool,
    ) -> Result<GrantTree> {
        let (verified, chain) = root.identity_chain(source_path, directory)?;
        if !directory && verified.kind() != &ObjectKind::RegularFile {
            return Err(Error::new(ErrorKind::InvalidInput, "expected regular file"));
        }
        Ok(GrantTree {
            source: source.clone(),
            root: verified,
            directory,
            chain,
            descendants: Vec::new(),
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
        os::unix::fs::{symlink, MetadataExt},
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
            ids: vec!["other".to_owned()],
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
            ids: vec!["other".to_owned()],
            source: grant("shared", GrantKind::Directory, share),
        };
        assert!(resolver.resolve_mounts(&[own_mount], &[conflict]).is_err());
        Ok(())
    }

    #[test]
    fn equivalent_conflict_grants_reuse_the_directory_snapshot() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        create_dir(directory.0.join("shared"))?;
        write(directory.0.join("shared/file"), b"same directory")?;
        let owner = metadata(&directory.0)?.uid();
        let resolver = GrantResolver::new(directory.path(), owner)?;
        let share = Nullable::Value("shared-profile".to_owned());
        let own = vec![mount(
            "own",
            grant("shared", GrantKind::Directory, share.clone()),
        )];
        let conflict = ConflictGrant {
            ids: vec!["one".to_owned(), "two".to_owned()],
            source: grant("shared", GrantKind::Directory, share),
        };
        let resolved = resolver.resolve_mounts(&own, &[conflict])?;
        assert_eq!(resolved.tree_scan_count(), 1);
        assert_eq!(resolved.tree_entry_count(), 1);
        assert!(resolved.mount("own").is_some());
        Ok(())
    }

    #[test]
    fn only_missing_conflicts_are_ignored() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        create_dir(directory.0.join("own"))?;
        let owner = metadata(&directory.0)?.uid();
        let resolver = GrantResolver::new(directory.path(), owner)?;
        let own = vec![mount(
            "own",
            grant("own", GrantKind::Directory, Nullable::Null(())),
        )];
        let missing = ConflictGrant {
            ids: vec!["missing".to_owned()],
            source: grant("missing", GrantKind::Directory, Nullable::Null(())),
        };
        assert!(resolver.resolve_mounts(&own, &[missing]).is_ok());

        symlink("own", directory.0.join("linked"))?;
        let linked = ConflictGrant {
            ids: vec!["unsafe.one".to_owned(), "unsafe.two".to_owned()],
            source: grant("linked", GrantKind::Directory, Nullable::Null(())),
        };
        let error = resolver
            .resolve_mounts(&own, &[linked])
            .expect_err("a symlink conflict must fail closed");
        assert!(error.to_string().contains("unsafe.one, unsafe.two"));
        Ok(())
    }
}
