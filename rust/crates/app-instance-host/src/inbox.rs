use app_safe_fs::{FsRoot, PathExpectation, WalkOptions};
use rustix::{
    fd::OwnedFd,
    fs::{fchmod, fstat, openat, statat, unlinkat, AtFlags, FileType, Mode, OFlags, RawDir},
    io::{dup, pread, write, Errno},
};
use std::{
    ffi::OsString,
    io::{Error, ErrorKind, Result},
    mem::MaybeUninit,
    os::unix::ffi::OsStringExt,
};

pub(super) struct ImportInbox {
    descriptor: OwnedFd,
}

impl ImportInbox {
    pub(super) fn open(instance_directory: &str, owner: u32) -> Result<Self> {
        let root = FsRoot::open_absolute(instance_directory, Some(owner))?;
        let directory = root.walk(
            "imports",
            WalkOptions {
                allow_mount_crossing: false,
                create_missing_directories: true,
                require_directory: true,
                readable: true,
                expectation: PathExpectation {
                    owner: Some(owner),
                    mode: Some(0o700),
                },
            },
        )?;
        let descriptor = dup(directory.descriptor())?;
        let inbox = Self { descriptor };
        inbox.clear()?;
        Ok(inbox)
    }

    pub(super) fn descriptor(&self) -> &OwnedFd {
        &self.descriptor
    }

    pub(super) fn store(&self, names: &[String], descriptors: &[OwnedFd]) -> Result<()> {
        if names.len() != descriptors.len() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "singleton import descriptor mismatch",
            ));
        }
        for (name, source) in names.iter().zip(descriptors) {
            self.store_one(name, source)?;
        }
        Ok(())
    }

    fn store_one(&self, name: &str, source: &OwnedFd) -> Result<()> {
        let source_stat = fstat(source)?;
        if FileType::from_raw_mode(source_stat.st_mode) != FileType::RegularFile {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "singleton import requires a regular file",
            ));
        }
        let target = openat(
            &self.descriptor,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::from_raw_mode(0o600),
        )?;
        let result = Self::copy(source, &target)
            .and_then(|()| fchmod(&target, Mode::from_raw_mode(0o400)).map_err(Error::from));
        if result.is_err() {
            let _ = unlinkat(&self.descriptor, name, AtFlags::empty());
        }
        result
    }

    fn clear(&self) -> Result<()> {
        let directory = dup(&self.descriptor)?;
        let mut buffer = [MaybeUninit::uninit(); 8192];
        let mut entries = RawDir::new(directory, &mut buffer);
        let mut names = Vec::new();
        while let Some(entry) = entries.next() {
            let entry = entry?;
            let bytes = entry.file_name().to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            names.push(OsString::from_vec(bytes.to_vec()));
        }
        for name in names {
            let metadata = statat(&self.descriptor, &name, AtFlags::SYMLINK_NOFOLLOW)?;
            let kind = FileType::from_raw_mode(metadata.st_mode);
            if kind != FileType::RegularFile && kind != FileType::Symlink {
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "unexpected singleton import inbox entry",
                ));
            }
            unlinkat(&self.descriptor, &name, AtFlags::empty())?;
        }
        Ok(())
    }

    fn copy(source: &OwnedFd, target: &OwnedFd) -> Result<()> {
        let mut offset = 0_u64;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let count = match pread(source, &mut buffer[..], offset) {
                Ok(count) => count,
                Err(error) if error == Errno::INTR => continue,
                Err(error) => return Err(error.into()),
            };
            if count == 0 {
                return Ok(());
            }
            let mut written = 0;
            while written < count {
                match write(target, &buffer[written..count]) {
                    Ok(0) => {
                        return Err(Error::new(
                            ErrorKind::WriteZero,
                            "singleton import copy made no progress",
                        ));
                    }
                    Ok(count) => written += count,
                    Err(error) if error == Errno::INTR => continue,
                    Err(error) => return Err(error.into()),
                }
            }
            offset += count as u64;
        }
    }
}

impl Drop for ImportInbox {
    fn drop(&mut self) {
        let _ = self.clear();
    }
}
