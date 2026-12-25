use app_safe_fs::FsRoot;
use rustix::{
    fd::OwnedFd,
    fs::{fstat, mkdirat, openat, unlinkat, AtFlags, FileType, Mode, OFlags},
    io::Errno,
    rand::{getrandom, GetRandomFlags},
};
use std::io::{Error, ErrorKind, Result};

const ENDPOINT_NAME: &str = "endpoint.sock";

pub(super) struct ActiveChooserSession {
    session_id: String,
    parent: OwnedFd,
    directory: OwnedFd,
}

impl ActiveChooserSession {
    pub(super) fn create(runtime_directory: &str, owner: u32) -> Result<Self> {
        let runtime = FsRoot::open_absolute(runtime_directory, Some(owner))?;
        let parent =
            Self::open_or_create_directory(runtime.descriptor(), "managed-app-filechooser", owner)?;
        for _ in 0..8 {
            let session_id = Self::random_token()?;
            match mkdirat(&parent, session_id.as_str(), Mode::from_raw_mode(0o700)) {
                Ok(()) => {
                    let directory = Self::open_directory(&parent, session_id.as_str(), owner)?;
                    return Ok(Self {
                        session_id,
                        parent,
                        directory,
                    });
                }
                Err(Errno::EXIST) => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err(Error::new(
            ErrorKind::AlreadyExists,
            "could not allocate a FileChooser session directory",
        ))
    }

    pub(super) fn session_id(&self) -> &str {
        &self.session_id
    }

    pub(super) fn directory(&self) -> &OwnedFd {
        &self.directory
    }

    fn random_token() -> Result<String> {
        let mut bytes = [0_u8; 16];
        getrandom(&mut bytes, GetRandomFlags::empty())?;
        Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    fn open_or_create_directory(parent: &OwnedFd, name: &str, owner: u32) -> Result<OwnedFd> {
        match mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(Errno::EXIST) => Self::open_directory(parent, name, owner),
            Err(error) => Err(error.into()),
        }
    }

    fn open_directory(parent: &OwnedFd, name: &str, owner: u32) -> Result<OwnedFd> {
        let directory = openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let metadata = fstat(&directory)?;
        if FileType::from_raw_mode(metadata.st_mode) != FileType::Directory
            || metadata.st_uid != owner
            || metadata.st_mode & 0o077 != 0
        {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "FileChooser session directory has unsafe ownership or permissions",
            ));
        }
        Ok(directory)
    }
}

impl Drop for ActiveChooserSession {
    fn drop(&mut self) {
        let _ = unlinkat(&self.directory, ENDPOINT_NAME, AtFlags::empty());
        let _ = unlinkat(&self.parent, self.session_id.as_str(), AtFlags::REMOVEDIR);
    }
}

#[cfg(test)]
mod tests {
    use super::ActiveChooserSession;
    use rustix::process::getuid;
    use std::{
        env::temp_dir,
        fs,
        os::unix::fs::PermissionsExt,
        process::id,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn creates_private_random_session_directory_and_removes_it_on_drop() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock should be after the epoch")
            .as_nanos();
        let runtime = temp_dir().join(format!("managed-filechooser-session-{}{nonce}", id()));
        fs::create_dir(&runtime).expect("create test runtime directory");
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700))
            .expect("protect test runtime directory");
        let runtime_path = runtime.to_str().expect("runtime path should be UTF-8");
        let session = ActiveChooserSession::create(runtime_path, getuid().as_raw())
            .expect("create chooser session");
        let session_id = session.session_id().to_owned();
        assert_eq!(session_id.len(), 32);
        assert!(session_id.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let session_path = runtime.join("managed-app-filechooser").join(&session_id);
        let metadata = fs::symlink_metadata(&session_path).expect("session directory exists");
        assert!(metadata.is_dir());
        assert_eq!(metadata.permissions().mode() & 0o777, 0o700);

        drop(session);
        assert!(!session_path.exists());
        fs::remove_dir_all(runtime).expect("remove test runtime directory");
    }
}
