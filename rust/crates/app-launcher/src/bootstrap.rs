use app_plan::PhasePlan;
use app_safe_fs::{FsRoot, PathExpectation, VolumeHandle, VolumeRequest, WalkOptions};
use rustix::{
    fd::OwnedFd,
    fs::{
        fchmod, fstat, fsync, openat, readlinkat, renameat, statat, symlinkat, unlinkat, AtFlags,
        FileType, Mode, OFlags,
    },
    io::{read, write, Errno},
};
use std::{
    io::{Error, ErrorKind, Result},
    os::fd::AsFd,
    process::id,
    str::from_utf8,
    time::{SystemTime, UNIX_EPOCH},
};

const GENERATION_MARKER: &str = "bootstrap-generation";
const GC_ROOT_DIRECTORY: &str = "var/nix/gcroots";

pub(super) struct BootstrapStore {
    volume: VolumeHandle,
    owner: u32,
}

impl BootstrapStore {
    pub(super) fn open(home: &FsRoot, phase: &PhasePlan, owner: u32) -> Result<Self> {
        let volume = VolumeHandle::open(
            home,
            &VolumeRequest {
                domain: phase.domain.clone(),
                path: format!(".sandboxes/{}-nix", phase.domain),
                owner,
                create: true,
                mode: 0o700,
            },
        )?;
        Ok(Self { volume, owner })
    }

    pub(super) fn descriptor(&self) -> &OwnedFd {
        self.volume.descriptor()
    }

    pub(super) fn is_ready(&self, phase: &PhasePlan) -> Result<bool> {
        let (generation, roots) = Self::plan_values(phase)?;
        if self.read_generation()?.as_deref() != Some(generation) {
            return Ok(false);
        }
        let Some(store) = self.open_store()? else {
            return Ok(false);
        };
        if !Self::roots_exist(&store, roots)? {
            return Ok(false);
        }
        self.ensure_gc_roots(&store, generation, roots)?;
        Ok(true)
    }

    pub(super) fn commit(&self, phase: &PhasePlan) -> Result<()> {
        let (generation, roots) = Self::plan_values(phase)?;
        let store = self
            .open_store()?
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "private Store directory is missing"))?;
        if !Self::roots_exist(&store, roots)? {
            return Err(Error::new(
                ErrorKind::NotFound,
                "bootstrap completed without all declared Store roots",
            ));
        }
        self.ensure_gc_roots(&store, generation, roots)?;
        self.write_generation(generation)
    }

    fn plan_values(phase: &PhasePlan) -> Result<(&str, &[String])> {
        let generation = phase.generation.as_deref().ok_or_else(|| {
            Error::new(ErrorKind::InvalidInput, "bootstrap generation is missing")
        })?;
        let roots = phase
            .roots
            .as_deref()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "bootstrap roots are missing"))?;
        Ok((generation, roots))
    }

    fn read_generation(&self) -> Result<Option<String>> {
        let descriptor = match openat(
            self.volume.descriptor(),
            GENERATION_MARKER,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        ) {
            Ok(descriptor) => descriptor,
            Err(error) if error == Errno::NOENT || error == Errno::LOOP => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let stat = fstat(&descriptor)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_uid != self.owner
            || stat.st_mode & 0o7777 != 0o600
            || stat.st_nlink != 1
            || stat.st_size > 128
        {
            return Ok(None);
        }
        let mut bytes = [0_u8; 128];
        let mut count = 0;
        loop {
            let size = read(&descriptor, &mut bytes[count..])?;
            if size == 0 {
                break;
            }
            count += size;
            if count > 65 {
                return Ok(None);
            }
        }
        if count != 65 || bytes[count - 1] != b'\n' {
            return Ok(None);
        }
        let Some(value) = from_utf8(&bytes[..count - 1]).ok() else {
            return Ok(None);
        };
        Ok(Some(value.to_owned()))
    }

    fn open_store(&self) -> Result<Option<FsRoot>> {
        let path = format!("{}/nix", self.volume.path());
        match FsRoot::open_absolute(&path, Some(self.owner)) {
            Ok(store) => Ok(Some(store)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn roots_exist(store: &FsRoot, roots: &[String]) -> Result<bool> {
        let object_path = format!("{}/store", store.display_path());
        let objects = match FsRoot::open_absolute(&object_path, None) {
            Ok(objects) => objects,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        for root in roots {
            let name = root.strip_prefix("/nix/store/").ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidInput,
                    "bootstrap root is outside the Nix Store",
                )
            })?;
            match objects.walk(
                name,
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
            ) {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        Ok(true)
    }

    fn ensure_gc_roots(&self, store: &FsRoot, generation: &str, roots: &[String]) -> Result<()> {
        let directory = store.walk(
            GC_ROOT_DIRECTORY,
            WalkOptions {
                allow_mount_crossing: false,
                create_missing_directories: true,
                require_directory: true,
                readable: true,
                expectation: PathExpectation {
                    owner: Some(self.owner),
                    mode: None,
                },
            },
        )?;
        fchmod(directory.descriptor(), Mode::from_raw_mode(0o700))?;
        for (index, root) in roots.iter().enumerate() {
            let name = format!("managed-app-launcher-{generation}-{index:04}");
            match statat(directory.descriptor(), &name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::Symlink => {
                    let existing = readlinkat(directory.descriptor(), &name, Vec::new())?;
                    if existing.into_bytes() != root.as_bytes() {
                        return Err(Error::new(
                            ErrorKind::PermissionDenied,
                            "managed Store GC root has an unexpected target",
                        ));
                    }
                }
                Ok(_) => {
                    return Err(Error::new(
                        ErrorKind::PermissionDenied,
                        "managed Store GC root is not a symlink",
                    ));
                }
                Err(error) if error == Errno::NOENT => {
                    symlinkat(root, directory.descriptor(), &name)?;
                }
                Err(error) => return Err(error.into()),
            }
        }
        fsync(directory.descriptor())?;
        Ok(())
    }

    fn write_generation(&self, generation: &str) -> Result<()> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| Error::other(error.to_string()))?
            .as_nanos();
        let temporary = format!(".bootstrap-generation-{}-{time}", id());
        let descriptor = openat(
            self.volume.descriptor(),
            &temporary,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::from_raw_mode(0o600),
        )?;
        let data = format!("{generation}\n");
        let result = Self::write_all(&descriptor, data.as_bytes())
            .and_then(|()| fsync(descriptor.as_fd()).map_err(Error::from))
            .and_then(|()| {
                renameat(
                    self.volume.descriptor(),
                    &temporary,
                    self.volume.descriptor(),
                    GENERATION_MARKER,
                )
                .map_err(Error::from)
            })
            .and_then(|()| fsync(self.volume.descriptor()).map_err(Error::from));
        if result.is_err() {
            let _ = unlinkat(self.volume.descriptor(), &temporary, AtFlags::empty());
        }
        result
    }

    fn write_all(descriptor: &OwnedFd, bytes: &[u8]) -> Result<()> {
        let mut written = 0;
        while written < bytes.len() {
            match write(descriptor, &bytes[written..]) {
                Ok(0) => {
                    return Err(Error::new(
                        ErrorKind::WriteZero,
                        "bootstrap marker write made no progress",
                    ));
                }
                Ok(count) => written += count,
                Err(error) if error == Errno::INTR => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::BootstrapStore;
    use app_plan::PhasePlan;
    use app_safe_fs::FsRoot;
    use rustix::process::getuid;
    use serde_json::{from_value, json};
    use std::{
        env::temp_dir,
        fs::{self, Permissions},
        io::Result,
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        process::id,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

    struct FixtureDirectory(PathBuf);

    impl FixtureDirectory {
        fn new() -> Result<Self> {
            let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
            let path = temp_dir().join(format!("app-launcher-bootstrap-{}-{sequence}", id()));
            fs::create_dir(&path)?;
            fs::set_permissions(&path, Permissions::from_mode(0o700))?;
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

    fn phase() -> PhasePlan {
        from_value(json!({
            "version": 11,
            "id": "fixture-app",
            "entry": "app",
            "domain": "fixture-app",
            "phase": "bootstrap",
            "capabilities": [],
            "descriptors": [],
            "namespaces": [],
            "mounts": [],
            "environment": {},
            "cwd": "/",
            "command": ["/bin/true"],
            "permissions": {},
            "grants": {},
            "busProxy": null,
            "generation": "a".repeat(64),
            "roots": ["/nix/store/fixture-root"]
        }))
        .expect("bootstrap phase fixture")
    }

    #[test]
    fn bootstrap_generation_requires_roots_and_preserves_old_roots() -> Result<()> {
        let fixture = FixtureDirectory::new()?;
        let object = fixture
            .0
            .join(".sandboxes/fixture-app-nix/nix/store/fixture-root");
        let home = FsRoot::open_absolute(fixture.path(), Some(getuid().as_raw()))?;
        let first_phase = phase();
        let store = BootstrapStore::open(&home, &first_phase, getuid().as_raw())?;
        fs::create_dir_all(object.parent().expect("store root has a parent"))?;

        assert!(!store.is_ready(&first_phase)?);
        assert!(store.commit(&first_phase).is_err());
        assert!(!fixture
            .0
            .join(".sandboxes/fixture-app-nix/bootstrap-generation")
            .exists());

        fs::create_dir_all(&object)?;
        store.commit(&first_phase)?;
        assert!(store.is_ready(&first_phase)?);

        let second_object = fixture
            .0
            .join(".sandboxes/fixture-app-nix/nix/store/fixture-root-new");
        fs::create_dir_all(&second_object)?;
        let second_phase = PhasePlan {
            generation: Some("b".repeat(64)),
            roots: Some(vec!["/nix/store/fixture-root-new".to_owned()]),
            ..first_phase
        };
        store.commit(&second_phase)?;
        assert!(store.is_ready(&second_phase)?);

        let old_gc_root = fixture.0.join(format!(
            ".sandboxes/fixture-app-nix/nix/var/nix/gcroots/managed-app-launcher-{}-0000",
            "a".repeat(64)
        ));
        assert_eq!(
            fs::read_link(old_gc_root)?,
            PathBuf::from("/nix/store/fixture-root")
        );

        fs::remove_dir_all(&second_object)?;
        assert!(!store.is_ready(&second_phase)?);
        Ok(())
    }
}
