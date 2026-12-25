mod terminal;
pub(super) use terminal::{OutputRelay, TerminalRelay};

use app_logging::EventSink;
use app_safe_fs::{FsRoot, PathExpectation, WalkOptions};
use rustix::{
    fd::OwnedFd,
    fs::{
        fchmod, flock, fstat, openat, renameat, unlinkat, AtFlags, FileType, FlockOperation, Mode,
        OFlags,
    },
    io::dup,
    process::{getpid, getuid},
};
use std::{
    fs::File,
    io::{Error, ErrorKind, Read, Result, Seek, SeekFrom, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tracing::warn;

const TRUNCATION_MARKER: &[u8] = b"[managed-app log truncated: older output removed]\n";

static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

pub(super) struct LogWriter {
    directory: OwnedFd,
    lock: OwnedFd,
    file_name: String,
    temporary_prefix: String,
    application_id: String,
    entry_name: String,
    max_bytes: u64,
    local_lock: Mutex<()>,
}

impl LogWriter {
    pub fn open(
        home_path: &str,
        application_id: &str,
        entry_name: &str,
        max_bytes: u64,
        owner: u32,
    ) -> Result<Self> {
        let root = FsRoot::open_absolute(home_path, Some(owner))?;
        let path = format!(".local/state/managed-apps/{application_id}");
        let directory = root.walk(
            &path,
            WalkOptions {
                allow_mount_crossing: true,
                create_missing_directories: true,
                require_directory: true,
                readable: true,
                expectation: PathExpectation {
                    owner: Some(owner),
                    mode: Some(0o700),
                },
            },
        )?;
        let directory = dup(directory.descriptor())?;
        let file_name = format!("{entry_name}.log");
        let lock_name = format!(".{entry_name}.log.lock");
        let lock = Self::open_regular(&directory, &lock_name, owner, true)?;
        let temporary_prefix = format!(".{entry_name}.log.tmp.{}.", getpid().as_raw_pid());
        let writer = Self {
            directory,
            lock,
            file_name,
            temporary_prefix,
            application_id: application_id.to_owned(),
            entry_name: entry_name.to_owned(),
            max_bytes,
            local_lock: Mutex::new(()),
        };
        writer.open_log(owner)?;
        Ok(writer)
    }

    pub fn start(&self) -> Result<()> {
        self.append_mark("start", "")
    }

    pub fn finish(&self, status: i32) -> Result<()> {
        self.append_mark("exit", &format!(" status={status}"))
    }

    pub(super) fn report_write_error(&self, error: &Error) {
        warn!(
            app_id = self.application_id.as_str(),
            entry = self.entry_name.as_str(),
            error = %error,
            message = "managed log write failed"
        );
    }

    pub fn append(&self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let _guard = self
            .local_lock
            .lock()
            .map_err(|_| Error::other("log writer lock was poisoned"))?;
        flock(&self.lock, FlockOperation::LockExclusive)?;
        let result = self.append_locked(bytes);
        let unlock_result = flock(&self.lock, FlockOperation::Unlock);
        result.and(unlock_result.map_err(Error::from))
    }

    fn append_event(&self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let _guard = self
            .local_lock
            .lock()
            .map_err(|_| Error::other("log writer lock was poisoned"))?;
        flock(&self.lock, FlockOperation::LockExclusive)?;
        let result = (|| {
            let descriptor = self.open_log(getuid_raw())?;
            let mut file = File::from(descriptor);
            let length = file.seek(SeekFrom::End(0))?;
            let mut event = Vec::with_capacity(bytes.len().saturating_add(2));
            if length > 0 {
                file.seek(SeekFrom::End(-1))?;
                let mut last_byte = [0_u8; 1];
                file.read_exact(&mut last_byte)?;
                if last_byte[0] != b'\n' {
                    event.push(b'\n');
                }
            }
            event.extend_from_slice(bytes);
            if !event.ends_with(b"\n") {
                event.push(b'\n');
            }
            self.append_locked(&event)
        })();
        let unlock_result = flock(&self.lock, FlockOperation::Unlock);
        result.and(unlock_result.map_err(Error::from))
    }

    fn append_mark(&self, kind: &str, suffix: &str) -> Result<()> {
        let mark = format!(
            "\n[managed-app {kind} {}.{} {}{suffix}]\n",
            self.application_id,
            self.entry_name,
            Self::timestamp()
        );
        self.append(mark.as_bytes())
    }

    fn append_locked(&self, bytes: &[u8]) -> Result<()> {
        let descriptor = self.open_log(getuid_raw())?;
        let mut file = File::from(descriptor);
        let length = file.seek(SeekFrom::End(0))?;
        if length.saturating_add(bytes.len() as u64) <= self.max_bytes {
            return file.write_all(bytes);
        }

        let capacity = usize::try_from(self.max_bytes)
            .map_err(|_| Error::new(ErrorKind::InvalidInput, "log size is too large"))?
            .saturating_sub(TRUNCATION_MARKER.len());
        let reserve_bytes = capacity.saturating_mul(3) / 4;
        let keep_bytes = if bytes.len() >= capacity {
            capacity
        } else {
            reserve_bytes.max(bytes.len())
        };
        let mut newest = Vec::with_capacity(keep_bytes);
        if bytes.len() >= keep_bytes {
            newest.extend_from_slice(&bytes[bytes.len() - keep_bytes..]);
        } else {
            file.seek(SeekFrom::Start(0))?;
            let mut previous = Vec::new();
            file.read_to_end(&mut previous)?;
            let needed_previous = keep_bytes - bytes.len();
            if previous.len() > needed_previous {
                previous.drain(..previous.len() - needed_previous);
            }
            newest.extend_from_slice(&previous);
            newest.extend_from_slice(bytes);
        }
        let mut replacement = Vec::with_capacity(TRUNCATION_MARKER.len() + newest.len());
        replacement.extend_from_slice(TRUNCATION_MARKER);
        replacement.extend_from_slice(&newest);
        self.replace_log(&replacement)
    }

    fn open_log(&self, owner: u32) -> Result<OwnedFd> {
        Self::open_regular(&self.directory, &self.file_name, owner, true)
    }

    fn open_regular(directory: &OwnedFd, name: &str, owner: u32, create: bool) -> Result<OwnedFd> {
        let mut flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        if create {
            flags |= OFlags::CREATE;
        }
        let descriptor = openat(directory, name, flags, Mode::from_raw_mode(0o600))?;
        let stat = fstat(&descriptor)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_uid != owner {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "log path must be an owned regular file",
            ));
        }
        fchmod(&descriptor, Mode::from_raw_mode(0o600))?;
        Ok(descriptor)
    }

    fn replace_log(&self, bytes: &[u8]) -> Result<()> {
        let temporary_name = format!(
            "{}{:#x}",
            self.temporary_prefix,
            NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed)
        );
        let temporary = openat(
            &self.directory,
            temporary_name.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::from_raw_mode(0o600),
        )?;
        let result = (|| {
            let stat = fstat(&temporary)?;
            if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
                || stat.st_uid != getuid_raw()
            {
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "temporary log path is not owned by the current user",
                ));
            }
            let mut file = File::from(temporary);
            file.write_all(bytes)?;
            file.sync_all()?;
            renameat(
                &self.directory,
                temporary_name.as_str(),
                &self.directory,
                self.file_name.as_str(),
            )?;
            Ok(())
        })();
        if result.is_err() {
            let _ = unlinkat(&self.directory, temporary_name.as_str(), AtFlags::empty());
        }
        result
    }

    fn timestamp() -> String {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let days = (seconds / 86_400) as i64;
        let day_seconds = seconds % 86_400;
        let shifted = days + 719_468;
        let era = if shifted >= 0 {
            shifted
        } else {
            shifted - 146_096
        } / 146_097;
        let day_of_era = shifted - era * 146_097;
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let mut year = year_of_era + era * 400;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_prime = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
        let month = month_prime + if month_prime < 10 { 3 } else { -9 };
        if month <= 2 {
            year += 1;
        }
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
            day_seconds / 3_600,
            day_seconds % 3_600 / 60,
            day_seconds % 60
        )
    }
}

impl EventSink for LogWriter {
    fn append(&self, bytes: &[u8]) -> Result<()> {
        LogWriter::append_event(self, bytes)
    }
}

fn getuid_raw() -> u32 {
    getuid().as_raw()
}

#[cfg(test)]
mod tests {
    use super::LogWriter;
    use rustix::process::getuid;
    use std::{
        env::temp_dir,
        fs::{create_dir, create_dir_all, metadata, read, remove_dir_all, remove_file, write},
        os::unix::fs::{symlink, MetadataExt, PermissionsExt},
        path::PathBuf,
        process,
        sync::Arc,
        thread,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn temporary_home() -> PathBuf {
        let path = temp_dir().join(format!(
            "managed-app-log-{}-{}",
            process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("test clock")
                .as_nanos()
        ));
        create_dir(&path).expect("create temporary HOME");
        path
    }

    #[test]
    fn trims_logs_and_keeps_private_file_modes() {
        let home = temporary_home();
        let home_text = home.to_string_lossy().into_owned();
        let logger = LogWriter::open(&home_text, "fixture-app", "app", 4096, getuid().as_raw())
            .expect("open managed app log");
        logger.start().expect("write start marker");
        logger
            .append(&vec![b'x'; 6000])
            .expect("append application output");
        logger.finish(7).expect("write exit marker");

        let path = home.join(".local/state/managed-apps/fixture-app/app.log");
        let bytes = read(&path).expect("read managed app log");
        let file_metadata = metadata(&path).expect("log metadata");
        assert!(bytes.len() <= 4096);
        assert!(bytes.starts_with(b"[managed-app log truncated: older output removed]\n"));
        assert!(bytes.ends_with(b" status=7]\n"));
        assert_eq!(file_metadata.uid(), getuid().as_raw());
        assert_eq!(file_metadata.permissions().mode() & 0o777, 0o600);

        let directory = metadata(home.join(".local/state/managed-apps/fixture-app"))
            .expect("log directory metadata");
        assert_eq!(directory.permissions().mode() & 0o777, 0o700);
        remove_dir_all(home).expect("remove temporary HOME");
    }

    #[test]
    fn native_events_start_and_end_on_log_line_boundaries() {
        let home = temporary_home();
        let logger = LogWriter::open(
            home.to_string_lossy().as_ref(),
            "fixture-app",
            "app",
            4096,
            getuid().as_raw(),
        )
        .expect("open managed app log");
        logger.append(b"raw output").expect("append raw output");
        logger
            .append_event(b"{\"message\":\"native event\"}")
            .expect("append native event");
        logger
            .append(b"next app output")
            .expect("append raw output");
        logger
            .append_event(b"{\"message\":\"second event\"}\n")
            .expect("append second native event");

        let bytes = read(home.join(".local/state/managed-apps/fixture-app/app.log"))
            .expect("read managed app log");
        assert_eq!(
            bytes,
            b"raw output\n{\"message\":\"native event\"}\nnext app output\n{\"message\":\"second event\"}\n"
        );
        remove_dir_all(home).expect("remove temporary HOME");
    }

    #[test]
    fn refuses_symlinked_log_directories_and_files() {
        let home = temporary_home();
        let target = home.with_extension("target");
        create_dir(&target).expect("create symlink target");
        symlink(&target, home.join(".local")).expect("create HOME symlink");
        assert!(LogWriter::open(
            home.to_string_lossy().as_ref(),
            "fixture-app",
            "app",
            4096,
            getuid().as_raw()
        )
        .is_err());
        remove_dir_all(&home).expect("remove symlinked HOME");
        remove_dir_all(target).expect("remove symlink target");

        let home = temporary_home();
        let app_directory = home.join(".local/state/managed-apps/fixture-app");
        create_dir_all(&app_directory).expect("create log directory");
        let target = home.with_extension("outside-log");
        write(&target, b"outside").expect("create symlink target file");
        symlink(&target, app_directory.join("app.log")).expect("create log symlink");
        assert!(LogWriter::open(
            home.to_string_lossy().as_ref(),
            "fixture-app",
            "app",
            4096,
            getuid().as_raw()
        )
        .is_err());
        remove_dir_all(&home).expect("remove HOME");
        remove_file(target).expect("remove target file");
    }

    #[test]
    fn concurrent_appends_stay_under_the_configured_limit() {
        let home = temporary_home();
        let logger = Arc::new(
            LogWriter::open(
                home.to_string_lossy().as_ref(),
                "fixture-app",
                "app",
                4096,
                getuid().as_raw(),
            )
            .expect("open managed app log"),
        );
        let workers = (0..4)
            .map(|_| {
                let logger = Arc::clone(&logger);
                thread::spawn(move || {
                    for _ in 0..40 {
                        logger
                            .append(&[b'a'; 512])
                            .expect("append concurrent output");
                    }
                })
            })
            .collect::<Vec<_>>();
        for worker in workers {
            worker.join().expect("join log worker");
        }
        let bytes = read(home.join(".local/state/managed-apps/fixture-app/app.log"))
            .expect("read managed app log");
        assert!(bytes.len() <= 4096);
        assert!(bytes.starts_with(b"[managed-app log truncated: older output removed]\n"));
        remove_dir_all(home).expect("remove temporary HOME");
    }

    #[test]
    fn rollover_releases_reserved_space_for_small_appends() {
        let home = temporary_home();
        let logger = LogWriter::open(
            home.to_string_lossy().as_ref(),
            "fixture-app",
            "app",
            4096,
            getuid().as_raw(),
        )
        .expect("open managed app log");
        let path = home.join(".local/state/managed-apps/fixture-app/app.log");
        logger.append(&vec![b'a'; 4096]).expect("fill managed log");
        logger.append(b"b").expect("trigger log rollover");
        let first_rollover_size = metadata(&path).expect("rolled log metadata").len();
        assert!(first_rollover_size < 4096 * 4 / 5);

        for _ in 0..3 {
            logger
                .append(&[b'c'; 256])
                .expect("append into rollover reserve");
        }
        let filled_reserve_size = metadata(&path).expect("reserved log metadata").len();
        assert_eq!(filled_reserve_size, first_rollover_size + 3 * 256);
        logger
            .append(&[b'd'; 256])
            .expect("trigger the next log rollover");
        let bytes = read(&path).expect("read rolled managed log");
        assert!(bytes.len() < usize::try_from(filled_reserve_size).expect("log size fits usize"));
        assert!(bytes.ends_with(&[b'd'; 256]));
        remove_dir_all(home).expect("remove temporary HOME");
    }
}
