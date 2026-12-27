mod identity;
#[cfg(test)]
mod tests;

pub use self::identity::{ScopeIdentity, IDENTITY_MARKER};

use app_plan::ManifestValidator;
use rustix::{
    fd::{AsFd, OwnedFd},
    fs::{
        flock, fstat, fstatfs, fsync, mkdirat, openat, renameat_with, statat, unlinkat, AtFlags,
        FileType, FlockOperation, Mode, OFlags, RawDir, RenameFlags, Stat, CWD,
    },
    io::{dup, Errno},
    process::getuid,
    rand::{getrandom, GetRandomFlags},
};
use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM},
    iterator::Signals,
};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{read_to_string, File},
    io::{Error, ErrorKind, Read, Result, Write},
    mem::MaybeUninit,
    os::unix::process::ExitStatusExt,
    path::{Component, Path, PathBuf},
    process::{Child, Command, ExitStatus},
    str::from_utf8,
    thread,
    time::Duration,
};

const MAX_DESKTOP_FILE_BYTES: usize = 16 * 1024;

pub struct ScopeCoordinator;

pub struct ScopeArguments {
    manifest: PathBuf,
    systemd_run: PathBuf,
    systemctl: PathBuf,
    launcher: PathBuf,
    launcher_arguments: Vec<OsString>,
}

pub struct ApplicationsDirectory {
    descriptor: OwnedFd,
    name_max: usize,
}

struct FileInode {
    device: u64,
    inode: u64,
}

pub struct DesktopIdentityFile {
    directory: OwnedFd,
    descriptor: File,
    file_name: String,
    unit_name: String,
    systemctl: PathBuf,
    inode: FileInode,
    scope_was_started: bool,
    preserve: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnitState {
    Stopped,
    Active,
    Unknown,
}

impl ScopeCoordinator {
    pub fn run() -> i32 {
        let signals = Signals::new([SIGINT, SIGTERM, SIGHUP]);
        match signals.and_then(Self::run_inner) {
            Ok(status) => status,
            Err(error) => {
                eprintln!("managed FileChooser scope startup failed: {error}");
                1
            }
        }
    }

    fn run_inner(mut signals: Signals) -> Result<i32> {
        let arguments = ScopeArguments::parse(env::args_os().skip(1))?;
        if let Some(signal) = signals.pending().next() {
            return Ok(128 + signal);
        }
        let manifest_text = read_to_string(&arguments.manifest)?;
        let manifest = ManifestValidator::parse_json(&manifest_text)
            .map_err(|error| Error::new(ErrorKind::InvalidData, error.to_string()))?;
        let run = manifest.run();
        if !run
            .permissions
            .as_ref()
            .and_then(|permissions| permissions.get("fileChooser"))
            .is_some_and(|permission| permission == "desktop")
        {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "scope helper requires desktop FileChooser permission",
            ));
        }
        ScopeArguments::validate_launcher_manifest(&arguments)?;
        let session_id = Self::random_hex(16)?;
        let unit_nonce = Self::random_hex(8)?;
        let identity = ScopeIdentity::new(&run.id, &run.entry, &session_id, &unit_nonce)?;
        let applications = ApplicationsDirectory::open()?;
        identity.validate_name_max(applications.name_max)?;
        applications.scavenge(&arguments.systemctl)?;
        let launcher_arguments = arguments.launcher_arguments_with_session(&session_id)?;
        let desktop_file = DesktopIdentityFile::publish(
            &applications,
            &identity,
            &arguments.launcher,
            &arguments.systemctl,
        )?;
        Self::start_scope(
            &arguments,
            &identity,
            launcher_arguments,
            desktop_file,
            signals,
        )
    }

    pub fn random_hex(byte_count: usize) -> Result<String> {
        let mut bytes = vec![0_u8; byte_count];
        getrandom(&mut bytes, GetRandomFlags::empty())?;
        Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    fn start_scope(
        arguments: &ScopeArguments,
        identity: &ScopeIdentity,
        launcher_arguments: Vec<OsString>,
        mut desktop_file: DesktopIdentityFile,
        mut signals: Signals,
    ) -> Result<i32> {
        if let Some(signal) = signals.pending().next() {
            return Ok(128 + signal);
        }
        let mut command = Command::new(&arguments.systemd_run);
        command.args(Self::systemd_run_argv(
            identity,
            &arguments.launcher,
            launcher_arguments,
        ));
        let mut child = command.spawn()?;
        desktop_file.mark_scope_started();
        Self::wait_for_scope(
            &mut child,
            &mut signals,
            &arguments.systemctl,
            identity.unit_name(),
            &mut desktop_file,
        )
    }

    fn wait_for_scope(
        child: &mut Child,
        signals: &mut Signals,
        systemctl: &Path,
        unit_name: &str,
        desktop_file: &mut DesktopIdentityFile,
    ) -> Result<i32> {
        loop {
            if let Some(signal) = signals.pending().next() {
                let stop = Command::new(systemctl)
                    .args(["--user", "stop", unit_name])
                    .status();
                if !stop.is_ok_and(|status| status.success()) {
                    desktop_file.preserve = true;
                    return Err(Error::other("could not stop the FileChooser systemd scope"));
                }
                let _ = child.wait()?;
                return Ok(128 + signal);
            }
            if let Some(status) = child.try_wait()? {
                return Ok(Self::exit_code(status));
            }
            thread::sleep(Duration::from_millis(40));
        }
    }

    fn exit_code(status: ExitStatus) -> i32 {
        status
            .code()
            .unwrap_or_else(|| status.signal().map_or(1, |signal| 128 + signal))
    }

    pub fn systemd_run_argv(
        identity: &ScopeIdentity,
        launcher: &Path,
        launcher_arguments: Vec<OsString>,
    ) -> Vec<OsString> {
        let mut arguments = [
            "--user".into(),
            "--scope".into(),
            "--collect".into(),
            format!("--unit={}", identity.unit_name()).into(),
            "--".into(),
            launcher.as_os_str().to_owned(),
        ]
        .to_vec();
        arguments.extend(launcher_arguments);
        arguments
    }
}

impl ScopeArguments {
    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Self> {
        let mut arguments = arguments.into_iter();
        let mut manifest = None;
        let mut systemd_run = None;
        let mut systemctl = None;
        let mut launcher = None;
        loop {
            let option = arguments.next().ok_or_else(Self::usage_error)?;
            if option == "--" {
                let launcher_arguments = arguments.collect::<Vec<_>>();
                let parsed = Self {
                    manifest: manifest.ok_or_else(Self::usage_error)?,
                    systemd_run: systemd_run.ok_or_else(Self::usage_error)?,
                    systemctl: systemctl.ok_or_else(Self::usage_error)?,
                    launcher: launcher.ok_or_else(Self::usage_error)?,
                    launcher_arguments,
                };
                Self::validate_launcher_manifest(&parsed)?;
                return Ok(parsed);
            }
            let option_text = option.into_string().map_err(|_| Self::usage_error())?;
            let value = arguments.next().ok_or_else(Self::usage_error)?;
            match option_text.as_str() {
                "--manifest" if manifest.is_none() => manifest = Some(PathBuf::from(value)),
                "--systemd-run" if systemd_run.is_none() => {
                    systemd_run = Some(PathBuf::from(value));
                }
                "--systemctl" if systemctl.is_none() => systemctl = Some(PathBuf::from(value)),
                "--launcher" if launcher.is_none() => launcher = Some(PathBuf::from(value)),
                _ => return Err(Self::usage_error()),
            }
        }
    }

    fn validate_launcher_manifest(arguments: &Self) -> Result<()> {
        let separator = arguments
            .launcher_arguments
            .iter()
            .position(|argument| argument == "--")
            .ok_or_else(Self::usage_error)?;
        let launcher_options = &arguments.launcher_arguments[..separator];
        let mut manifest_argument = None;
        let mut options = launcher_options.iter();
        while let Some(option) = options.next() {
            if option == "--filechooser-session-id" {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "launcher argv already contains a FileChooser session ID",
                ));
            }
            if option == "--manifest" {
                if manifest_argument.is_some() {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        "launcher argv contains duplicate manifests",
                    ));
                }
                manifest_argument = options.next();
            }
        }
        if manifest_argument.map(PathBuf::from).as_ref() != Some(&arguments.manifest) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "launcher manifest does not match scope manifest",
            ));
        }
        Ok(())
    }

    pub fn launcher_arguments_with_session(&self, session_id: &str) -> Result<Vec<OsString>> {
        ScopeIdentity::validate_session_id(session_id)?;
        let mut launcher_arguments = self.launcher_arguments.clone();
        let separator = launcher_arguments
            .iter()
            .position(|argument| argument == "--")
            .ok_or_else(Self::usage_error)?;
        launcher_arguments.splice(
            separator..separator,
            [
                OsString::from("--filechooser-session-id"),
                OsString::from(session_id),
            ],
        );
        Ok(launcher_arguments)
    }

    fn usage_error() -> Error {
        Error::new(
            ErrorKind::InvalidInput,
            "usage: app-launcher-scope --manifest PLAN --systemd-run SYSTEMD-RUN --systemctl SYSTEMCTL --launcher APP-LAUNCHER -- APP-LAUNCHER-ARGS...",
        )
    }
}

impl ApplicationsDirectory {
    fn open() -> Result<Self> {
        let owner = getuid().as_raw();
        let data_home = Self::data_home()?;
        let data_directory = Self::open_or_create_absolute(&data_home, owner)?;
        let applications =
            Self::open_or_create_child(&data_directory, OsStr::new("applications"), owner)?;
        Self::verify_owned_directory(&applications, owner)?;
        let name_max = usize::try_from(fstatfs(&applications)?.f_namelen)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "invalid applications NAME_MAX"))?;
        if name_max == 0 {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "applications filesystem has no NAME_MAX",
            ));
        }
        Ok(Self {
            descriptor: applications,
            name_max,
        })
    }

    fn data_home() -> Result<PathBuf> {
        if let Some(data_home) = env::var_os("XDG_DATA_HOME") {
            if !data_home.is_empty() {
                let path = PathBuf::from(data_home);
                if path.is_absolute() {
                    return Ok(path);
                }
            }
        }
        let home = env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "HOME is unavailable"))?;
        let home = PathBuf::from(home);
        if !home.is_absolute() {
            return Err(Error::new(ErrorKind::InvalidInput, "HOME must be absolute"));
        }
        Ok(home.join(".local").join("share"))
    }

    fn open_or_create_absolute(path: &Path, owner: u32) -> Result<OwnedFd> {
        if !path.is_absolute() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "absolute path required",
            ));
        }
        let mut directory = openat(
            CWD,
            "/",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )?;
        for component in path.components() {
            match component {
                Component::RootDir | Component::CurDir => {}
                Component::Normal(name) => {
                    directory = Self::open_or_create_child(&directory, name, owner)?;
                }
                Component::ParentDir | Component::Prefix(_) => {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        "noncanonical data path",
                    ));
                }
            }
        }
        Self::verify_owned_directory(&directory, owner)?;
        Ok(directory)
    }

    #[cfg(test)]
    pub fn open_directory(path: &Path, owner: u32) -> Result<Self> {
        let descriptor = Self::open_or_create_absolute(path, owner)?;
        let name_max = usize::try_from(fstatfs(&descriptor)?.f_namelen)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "invalid applications NAME_MAX"))?;
        if name_max == 0 {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "applications filesystem has no NAME_MAX",
            ));
        }
        Ok(Self {
            descriptor,
            name_max,
        })
    }

    fn open_or_create_child(parent: &OwnedFd, name: &OsStr, owner: u32) -> Result<OwnedFd> {
        let created = match mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
            Ok(()) => true,
            Err(Errno::EXIST) => false,
            Err(error) => return Err(error.into()),
        };
        let directory = openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )?;
        let metadata = fstat(&directory)?;
        if !FileType::from_raw_mode(metadata.st_mode).is_dir()
            || (created && metadata.st_uid != owner)
        {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "applications path contains an unsafe directory",
            ));
        }
        Ok(directory)
    }

    fn verify_owned_directory<Fd: AsFd>(directory: Fd, owner: u32) -> Result<()> {
        let metadata = fstat(directory)?;
        if !FileType::from_raw_mode(metadata.st_mode).is_dir() || metadata.st_uid != owner {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "applications directory has unsafe ownership",
            ));
        }
        Ok(())
    }

    pub fn scavenge(&self, systemctl: &Path) -> Result<()> {
        let scan_directory = openat(
            &self.descriptor,
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let mut buffer = [MaybeUninit::<u8>::uninit(); 8192];
        let mut entries = RawDir::new(&scan_directory, &mut buffer);
        let mut names = Vec::new();
        while let Some(entry) = entries.next() {
            let entry = entry?;
            let bytes = entry.file_name().to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            if let Ok(name) = from_utf8(bytes) {
                if ScopeIdentity::stale_identity_file_name(name).is_some() {
                    names.push(name.to_owned());
                }
            }
        }
        for name in names {
            self.scavenge_one(systemctl, &name)?;
        }
        Ok(())
    }

    fn scavenge_one(&self, systemctl: &Path, file_name: &str) -> Result<()> {
        let metadata = match statat(&self.descriptor, file_name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(metadata) => metadata,
            Err(Errno::NOENT) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        if FileType::from_raw_mode(metadata.st_mode) != FileType::RegularFile
            || metadata.st_uid != getuid().as_raw()
            || metadata.st_nlink != 1
            || metadata.st_mode & 0o7777 != 0o600
            || metadata.st_size < 0
            || metadata.st_size as usize > MAX_DESKTOP_FILE_BYTES
        {
            return Ok(());
        }
        let descriptor = match openat(
            &self.descriptor,
            file_name,
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        ) {
            Ok(descriptor) => descriptor,
            Err(Errno::NOENT | Errno::LOOP) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let inode = FileInode::from_fd(&descriptor)?;
        if !inode.matches_metadata(&metadata) {
            return Ok(());
        }
        let mut file = File::from(descriptor);
        let mut content = String::new();
        if Read::by_ref(&mut file)
            .take((MAX_DESKTOP_FILE_BYTES + 1) as u64)
            .read_to_string(&mut content)
            .is_err()
        {
            return Ok(());
        }
        let Some(unit_name) = ScopeIdentity::marked_unit(file_name, &content) else {
            return Ok(());
        };
        if query_unit(systemctl, &unit_name) != UnitState::Stopped {
            return Ok(());
        }
        if flock(&file, FlockOperation::NonBlockingLockExclusive).is_err() {
            return Ok(());
        }
        if query_unit(systemctl, &unit_name) != UnitState::Stopped {
            return Ok(());
        }
        if self.path_matches(file_name, &inode)? {
            unlinkat(&self.descriptor, file_name, AtFlags::empty())?;
            fsync(&self.descriptor)?;
        }
        Ok(())
    }

    fn path_matches(&self, name: &str, inode: &FileInode) -> Result<bool> {
        path_inode_matches(&self.descriptor, name, inode)
    }
}

fn path_inode_matches(directory: &OwnedFd, name: &str, inode: &FileInode) -> Result<bool> {
    match statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) => Ok(inode.matches_metadata(&metadata)
            && FileType::from_raw_mode(metadata.st_mode) == FileType::RegularFile),
        Err(Errno::NOENT) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

impl DesktopIdentityFile {
    pub fn publish(
        applications: &ApplicationsDirectory,
        identity: &ScopeIdentity,
        launcher: &Path,
        systemctl: &Path,
    ) -> Result<Self> {
        let executable = launcher
            .to_str()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "launcher path must be UTF-8"))?;
        if !safe_exec_path(executable) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "launcher path is not safe for a Desktop Entry Exec value",
            ));
        }
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=Managed Application\nExec={executable}\nTerminal=false\nNoDisplay=true\n{IDENTITY_MARKER}\nX-Dotbase-Unit={}\n",
            identity.unit_name()
        );
        let directory = dup(&applications.descriptor)?;
        for _ in 0..8 {
            let temporary_name = format!(
                ".dotbase-identity-{}.tmp",
                ScopeCoordinator::random_hex(12)?
            );
            let descriptor = match openat(
                &directory,
                temporary_name.as_str(),
                OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::from_raw_mode(0o600),
            ) {
                Ok(descriptor) => descriptor,
                Err(Errno::EXIST) => continue,
                Err(error) => return Err(error.into()),
            };
            let result = Self::write_and_publish(
                &directory,
                descriptor,
                &temporary_name,
                identity.desktop_file_name(),
                &content,
            );
            return result.map(|(descriptor, inode)| Self {
                directory,
                descriptor,
                file_name: identity.desktop_file_name().to_owned(),
                unit_name: identity.unit_name().to_owned(),
                systemctl: systemctl.to_path_buf(),
                inode,
                scope_was_started: false,
                preserve: false,
            });
        }
        Err(Error::new(
            ErrorKind::AlreadyExists,
            "could not allocate a temporary managed desktop file",
        ))
    }

    pub fn mark_scope_started(&mut self) {
        self.scope_was_started = true;
    }

    #[cfg(test)]
    pub fn query_unit(systemctl: &Path, unit_name: &str) -> UnitState {
        query_unit(systemctl, unit_name)
    }

    fn write_and_publish(
        directory: &OwnedFd,
        descriptor: OwnedFd,
        temporary_name: &str,
        target_name: &str,
        content: &str,
    ) -> Result<(File, FileInode)> {
        let mut file = File::from(descriptor);
        let inode = (|| {
            let metadata = fstat(&file)?;
            if FileType::from_raw_mode(metadata.st_mode) != FileType::RegularFile
                || metadata.st_uid != getuid().as_raw()
                || metadata.st_nlink != 1
                || metadata.st_mode & 0o7777 != 0o600
            {
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "temporary desktop file has unsafe identity or permissions",
                ));
            }
            flock(&file, FlockOperation::LockExclusive)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            FileInode::from_fd(&file)
        })();
        let inode = match inode {
            Ok(inode) => inode,
            Err(error) => {
                let _ = unlinkat(directory, temporary_name, AtFlags::empty());
                return Err(error);
            }
        };
        if let Err(error) = renameat_with(
            directory,
            temporary_name,
            directory,
            target_name,
            RenameFlags::NOREPLACE,
        ) {
            let _ = unlinkat(directory, temporary_name, AtFlags::empty());
            return Err(error.into());
        }
        let publication = (|| {
            fsync(directory)?;
            let published = statat(directory, target_name, AtFlags::SYMLINK_NOFOLLOW)?;
            if !inode.matches_metadata(&published)
                || FileType::from_raw_mode(published.st_mode) != FileType::RegularFile
            {
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "published desktop file was replaced",
                ));
            }
            Ok(())
        })();
        if let Err(error) = publication {
            if path_inode_matches(directory, target_name, &inode).unwrap_or(false) {
                let _ = unlinkat(directory, target_name, AtFlags::empty());
                let _ = fsync(directory);
            }
            return Err(error);
        }
        Ok((file, inode))
    }

    fn cleanup_if_stopped(&self) {
        if self.preserve {
            return;
        }
        if self.scope_was_started
            && query_unit(&self.systemctl, &self.unit_name) != UnitState::Stopped
        {
            return;
        }
        let descriptor_matches = FileInode::from_fd(&self.descriptor)
            .is_ok_and(|descriptor_inode| self.inode.matches(&descriptor_inode));
        if descriptor_matches
            && path_inode_matches(&self.directory, &self.file_name, &self.inode).unwrap_or(false)
        {
            let _ = unlinkat(&self.directory, self.file_name.as_str(), AtFlags::empty());
            let _ = fsync(&self.directory);
        }
    }
}

impl Drop for DesktopIdentityFile {
    fn drop(&mut self) {
        self.cleanup_if_stopped();
    }
}

impl FileInode {
    fn from_fd<Fd: AsFd>(descriptor: Fd) -> Result<Self> {
        let metadata = fstat(descriptor)?;
        Ok(Self {
            device: metadata.st_dev,
            inode: metadata.st_ino,
        })
    }

    fn matches_metadata(&self, metadata: &Stat) -> bool {
        self.device == metadata.st_dev && self.inode == metadata.st_ino
    }

    fn matches(&self, other: &Self) -> bool {
        self.device == other.device && self.inode == other.inode
    }
}

fn query_unit(systemctl: &Path, unit_name: &str) -> UnitState {
    let output = match Command::new(systemctl)
        .args([
            "--user",
            "show",
            "--no-pager",
            "--property=LoadState",
            "--property=ActiveState",
            unit_name,
        ])
        .output()
    {
        Ok(output) if output.status.success() => output,
        _ => return UnitState::Unknown,
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut load_state = None;
    let mut active_state = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("LoadState=") {
            load_state = Some(value);
        } else if let Some(value) = line.strip_prefix("ActiveState=") {
            active_state = Some(value);
        }
    }
    match (load_state, active_state) {
        (Some("loaded" | "not-found"), Some("inactive")) => UnitState::Stopped,
        (Some("loaded"), Some("active" | "activating" | "deactivating" | "reloading")) => {
            UnitState::Active
        }
        _ => UnitState::Unknown,
    }
}

fn safe_exec_path(value: &str) -> bool {
    value.starts_with('/')
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'+' | b'-')
        })
}
