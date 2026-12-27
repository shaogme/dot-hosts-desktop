use app_safe_fs::FsRoot;
use rustix::{
    fd::OwnedFd,
    fs::{fstat, mkdirat, openat, unlinkat, AtFlags, FileType, Mode, OFlags},
    io::Errno,
};
use std::io::{Error, ErrorKind, Result};

const ENDPOINT_NAME: &str = "endpoint.sock";

pub(super) struct ActiveChooserSession {
    session_id: String,
    parent: OwnedFd,
    directory: OwnedFd,
}

impl ActiveChooserSession {
    pub(super) fn create(runtime_directory: &str, owner: u32, session_id: &str) -> Result<Self> {
        Self::validate_session_id(session_id)?;
        let runtime = FsRoot::open_absolute(runtime_directory, Some(owner))?;
        let parent =
            Self::open_or_create_directory(runtime.descriptor(), "managed-app-filechooser", owner)?;
        mkdirat(&parent, session_id, Mode::from_raw_mode(0o700))?;
        let directory = match Self::open_directory(&parent, session_id, owner) {
            Ok(directory) => directory,
            Err(error) => {
                let _ = unlinkat(&parent, session_id, AtFlags::REMOVEDIR);
                return Err(error);
            }
        };
        Ok(Self {
            session_id: session_id.to_owned(),
            parent,
            directory,
        })
    }

    pub(super) fn session_id(&self) -> &str {
        &self.session_id
    }

    pub(super) fn directory(&self) -> &OwnedFd {
        &self.directory
    }

    pub(super) fn validate_session_id(session_id: &str) -> Result<()> {
        if session_id.len() != 32
            || !session_id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid FileChooser session ID",
            ));
        }
        Ok(())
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
    fn creates_private_session_directory_and_removes_it_on_drop() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock should be after the epoch")
            .as_nanos();
        let runtime = temp_dir().join(format!("managed-filechooser-session-{}{nonce}", id()));
        fs::create_dir(&runtime).expect("create test runtime directory");
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700))
            .expect("protect test runtime directory");
        let runtime_path = runtime.to_str().expect("runtime path should be UTF-8");
        let session_id = "0123456789abcdef0123456789abcdef";
        let session = ActiveChooserSession::create(runtime_path, getuid().as_raw(), session_id)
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

    #[test]
    fn rejects_invalid_session_ids_and_existing_session_directories() {
        let runtime = temp_dir().join(format!("managed-filechooser-session-conflict-{}", id()));
        fs::create_dir(&runtime).expect("create test runtime directory");
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700))
            .expect("protect test runtime directory");
        let runtime_path = runtime.to_str().expect("temporary path should be UTF-8");
        let owner = getuid().as_raw();

        assert!(ActiveChooserSession::create(
            runtime_path,
            owner,
            "A23456789abcdef0123456789abcdef"
        )
        .is_err());
        let session_id = "fedcba9876543210fedcba9876543210";
        let sessions = runtime.join("managed-app-filechooser");
        fs::create_dir(&sessions).expect("create session parent");
        fs::set_permissions(&sessions, fs::Permissions::from_mode(0o700))
            .expect("protect session parent");
        fs::create_dir(sessions.join(session_id)).expect("create colliding session directory");
        fs::set_permissions(sessions.join(session_id), fs::Permissions::from_mode(0o700))
            .expect("protect colliding session directory");
        assert!(ActiveChooserSession::create(runtime_path, owner, session_id).is_err());
        fs::remove_dir_all(runtime).expect("remove test runtime directory");
    }

    #[test]
    fn drop_removes_the_endpoint_before_removing_the_session_directory() {
        let runtime = temp_dir().join(format!("managed-filechooser-endpoint-{}", id()));
        fs::create_dir(&runtime).expect("create test runtime directory");
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700))
            .expect("protect test runtime directory");
        let session_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let session = ActiveChooserSession::create(
            runtime.to_str().expect("temporary path should be UTF-8"),
            getuid().as_raw(),
            session_id,
        )
        .expect("create chooser session");
        let endpoint = runtime
            .join("managed-app-filechooser")
            .join(session_id)
            .join("endpoint.sock");
        fs::write(&endpoint, b"endpoint fixture").expect("create endpoint fixture");

        drop(session);

        assert!(!endpoint.exists());
        assert!(!endpoint.parent().expect("session path has parent").exists());
        fs::remove_dir_all(runtime).expect("remove test runtime directory");
    }
}
