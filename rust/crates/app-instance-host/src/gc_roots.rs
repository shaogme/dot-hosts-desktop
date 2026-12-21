use rustix::process::getuid;
use std::{
    collections::BTreeSet,
    fs::{create_dir, read_dir, remove_dir, remove_file, set_permissions, symlink_metadata},
    io::ErrorKind,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

pub(super) struct GcRootGuard {
    directory: PathBuf,
    roots: Vec<PathBuf>,
}

impl GcRootGuard {
    pub(super) fn create(
        nix_store: &str,
        directory: &Path,
        runtime_roots: &[String],
        wrapper_root: &str,
    ) -> Result<Self, String> {
        Self::validate_store_object(wrapper_root)?;
        let mut store_roots = runtime_roots.iter().cloned().collect::<BTreeSet<_>>();
        store_roots.insert(wrapper_root.to_owned());
        if store_roots.is_empty() {
            return Err("runtime root list is empty".to_owned());
        }
        for root in &store_roots {
            Self::validate_store_object(root)?;
        }
        Self::prepare_directory(directory)?;
        Self::remove_stale_roots(directory)?;
        let mut guard = Self {
            directory: directory.to_owned(),
            roots: Vec::new(),
        };
        for (index, store_root) in store_roots.iter().enumerate() {
            let root_path = directory.join(format!("root-{index:04}"));
            guard.roots.push(root_path.clone());
            let result = Command::new(nix_store)
                .arg("--add-root")
                .arg(&root_path)
                .arg("--indirect")
                .arg("--realise")
                .arg(store_root)
                .output()
                .map_err(|error| format!("could not create Nix GC root: {error}"))?;
            if !result.status.success() {
                let diagnostic = String::from_utf8_lossy(&result.stderr);
                return Err(format!(
                    "could not create Nix GC root for {store_root}: {} {diagnostic}",
                    result.status
                ));
            }
        }
        Ok(guard)
    }

    fn validate_store_object(path: &str) -> Result<(), String> {
        let Some(name) = path.strip_prefix("/nix/store/") else {
            return Err("runtime GC root is not a Nix store object".to_owned());
        };
        if name.is_empty()
            || name.contains('/')
            || name == "."
            || name == ".."
            || name.chars().any(char::is_control)
        {
            return Err("runtime GC root must name one complete store object".to_owned());
        }
        Ok(())
    }

    fn prepare_directory(directory: &Path) -> Result<(), String> {
        match create_dir(directory) {
            Ok(()) => set_permissions(directory, PermissionsExt::from_mode(0o700))
                .map_err(|error| format!("could not protect GC root directory: {error}"))?,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("could not create GC root directory: {error}")),
        }
        let metadata = symlink_metadata(directory)
            .map_err(|error| format!("could not inspect GC root directory: {error}"))?;
        if !metadata.is_dir() || metadata.uid() != getuid().as_raw() {
            return Err("GC root directory has unsafe ownership or type".to_owned());
        }
        if metadata.mode() & 0o077 != 0 {
            return Err("GC root directory has unsafe permissions".to_owned());
        }
        Ok(())
    }

    fn remove_stale_roots(directory: &Path) -> Result<(), String> {
        for entry in read_dir(directory)
            .map_err(|error| format!("could not inspect stale GC roots: {error}"))?
        {
            let entry =
                entry.map_err(|error| format!("could not inspect stale GC root: {error}"))?;
            if !entry.file_name().to_string_lossy().starts_with("root-") {
                return Err("GC root directory contains an unexpected entry".to_owned());
            }
            let metadata = symlink_metadata(entry.path())
                .map_err(|error| format!("could not inspect stale GC root: {error}"))?;
            if !metadata.file_type().is_file() && !metadata.file_type().is_symlink() {
                return Err("stale GC root is not a file or symlink".to_owned());
            }
            remove_file(entry.path())
                .map_err(|error| format!("could not remove stale GC root: {error}"))?;
        }
        Ok(())
    }
}

impl Drop for GcRootGuard {
    fn drop(&mut self) {
        for root in &self.roots {
            let _ = remove_file(root);
        }
        let _ = remove_dir(&self.directory);
    }
}
