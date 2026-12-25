use app_logging::{init_from_env, EventSink};
use app_safe_fs::{FsRoot, PathExpectation, WalkOptions};
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
    fs::{
        fchmod, fcntl_getfl, flock, fstat, open, openat, renameat, unlinkat, AtFlags, FileType,
        FlockOperation, Mode, OFlags,
    },
    io::{dup, fcntl_setfd, Errno, FdFlags},
    pipe::{pipe_with, PipeFlags},
    process::{getpid, getuid, kill_process_group, setsid, Pid, Signal},
    pty::{grantpt, openpt, ptsname, unlockpt, OpenptFlags},
    termios::{tcgetattr, tcgetwinsize, tcsetattr, tcsetwinsize, OptionalActions, Termios},
};
use signal_hook::{
    consts::{SIGCONT, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP, SIGWINCH},
    flag,
};
use std::{
    env,
    ffi::OsString,
    fs::{read_to_string, File},
    io::{self, Error, ErrorKind, IsTerminal, Read, Result, Seek, SeekFrom, Write},
    mem::take,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{SystemTime, UNIX_EPOCH},
};
use tracing::{error, warn};

const TRUNCATION_MARKER: &[u8] = b"[managed-app log truncated: older output removed]\n";

static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

pub struct LogWriter {
    directory: OwnedFd,
    lock: OwnedFd,
    file_name: String,
    temporary_prefix: String,
    application_id: String,
    entry_name: String,
    max_bytes: u64,
    local_lock: Mutex<()>,
}

struct CopyContext {
    writer: Arc<LogWriter>,
    standard_output: bool,
    completed: Arc<AtomicU64>,
    wrote_output: Arc<AtomicBool>,
    finish_on_eof: bool,
}

struct ForwardSignal {
    signal: Signal,
    raised: Arc<AtomicBool>,
}

struct RelaySignals {
    forward: Vec<ForwardSignal>,
    resize: Arc<AtomicBool>,
}

pub struct OutputRelay {
    threads: Vec<JoinHandle<()>>,
}

pub(super) struct TerminalRelay {
    master: Option<OwnedFd>,
    original: Option<Termios>,
    writer: Option<Arc<LogWriter>>,
    signals: RelaySignals,
}

struct TerminalRestore {
    original: Option<Termios>,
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

        let keep_bytes = usize::try_from(self.max_bytes)
            .map_err(|_| Error::new(ErrorKind::InvalidInput, "log size is too large"))?
            .saturating_sub(TRUNCATION_MARKER.len());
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

impl RelaySignals {
    fn register() -> Result<Self> {
        let signals = [
            (SIGHUP, Signal::HUP),
            (SIGINT, Signal::INT),
            (SIGQUIT, Signal::QUIT),
            (SIGTERM, Signal::TERM),
            (SIGTSTP, Signal::TSTP),
            (SIGCONT, Signal::CONT),
        ];
        let mut forward = Vec::with_capacity(signals.len());
        for (number, signal) in signals {
            let raised = Arc::new(AtomicBool::new(false));
            flag::register(number, Arc::clone(&raised))?;
            forward.push(ForwardSignal { signal, raised });
        }
        let resize = Arc::new(AtomicBool::new(false));
        flag::register(SIGWINCH, Arc::clone(&resize))?;
        Ok(Self { forward, resize })
    }
}

impl Default for RelaySignals {
    fn default() -> Self {
        Self {
            forward: Vec::new(),
            resize: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl TerminalRelay {
    pub(super) fn prepare(
        command: &mut Command,
        writer: Option<Arc<LogWriter>>,
    ) -> Result<Option<Self>> {
        let input = io::stdin();
        let output = io::stdout();
        let error = io::stderr();
        if !input.is_terminal() || !output.is_terminal() || !error.is_terminal() {
            return Ok(None);
        }
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let device = ptsname(&master, Vec::new())?;
        let slave = open(
            device.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let winsize = tcgetwinsize(output.as_fd())?;
        tcsetwinsize(&master, winsize)?;
        tcsetwinsize(&slave, winsize)?;
        command
            .stdin(Stdio::from(dup(&slave)?))
            .stdout(Stdio::from(dup(&slave)?))
            .stderr(Stdio::from(dup(&slave)?));
        let original = tcgetattr(input.as_fd())?;
        let signals = RelaySignals::register()?;
        let mut raw = original.clone();
        raw.make_raw();
        tcsetattr(input.as_fd(), OptionalActions::Now, &raw)?;
        Ok(Some(Self {
            master: Some(master),
            original: Some(original),
            writer,
            signals,
        }))
    }

    pub(super) fn start(mut self, process_id: u32) -> OutputRelay {
        let master = self.master.take().expect("prepared PTY master");
        let original = self.original.take().expect("saved terminal state");
        let writer = self.writer.take();
        let signals = take(&mut self.signals);
        OutputRelay {
            threads: vec![thread::spawn(move || {
                let _restore = TerminalRestore {
                    original: Some(original),
                };
                Self::relay(master, writer, process_id, signals);
            })],
        }
    }

    fn relay(
        master_descriptor: OwnedFd,
        writer: Option<Arc<LogWriter>>,
        process_id: u32,
        signals: RelaySignals,
    ) {
        let Some(process_group) = Pid::from_raw(process_id as i32) else {
            error!(message = "invalid bubblewrap process ID for PTY relay");
            return;
        };
        let mut master = File::from(master_descriptor);
        let mut input = io::stdin();
        let output = io::stdout();
        let mut input_open = true;
        let mut output_open = true;
        let mut reported_log_error = false;
        let mut last_size = tcgetwinsize(output.as_fd()).ok();
        loop {
            for signal in &signals.forward {
                if signal.raised.swap(false, Ordering::AcqRel) {
                    let _ = kill_process_group(process_group, signal.signal);
                }
            }
            let size = tcgetwinsize(output.as_fd()).ok();
            if size.is_some() && size != last_size {
                if let Some(size) = size {
                    let _ = tcsetwinsize(&master, size);
                    let _ = kill_process_group(process_group, Signal::WINCH);
                }
                last_size = size;
            }
            signals.resize.store(false, Ordering::Release);

            let input_events = if input_open {
                PollFlags::IN
            } else {
                PollFlags::empty()
            };
            let timeout = Timespec {
                tv_sec: 0,
                tv_nsec: 100_000_000,
            };
            let (master_events, input_events) = {
                let mut descriptors = [
                    PollFd::new(&master, PollFlags::IN),
                    PollFd::new(&input, input_events),
                ];
                match poll(&mut descriptors, Some(&timeout)) {
                    Ok(_) => (descriptors[0].revents(), descriptors[1].revents()),
                    Err(error) if error == Errno::INTR => continue,
                    Err(error) => {
                        error!(error = %error, message = "PTY relay poll failed");
                        break;
                    }
                }
            };
            if master_events
                .intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL)
            {
                let mut buffer = [0_u8; 8192];
                match master.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        if let Some(writer) = writer.as_ref() {
                            if let Err(error) = writer.append(&buffer[..count]) {
                                if !reported_log_error {
                                    warn!(
                                        app_id = writer.application_id.as_str(),
                                        entry = writer.entry_name.as_str(),
                                        error = %error,
                                        message = "managed log write failed"
                                    );
                                    reported_log_error = true;
                                }
                            }
                        }
                        if output_open {
                            if let Err(error) = output.lock().write_all(&buffer[..count]) {
                                output_open = false;
                                if error.kind() != ErrorKind::BrokenPipe {
                                    warn!(error = %error, message = "terminal output forwarding failed");
                                }
                            }
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(error) if error.raw_os_error() == Some(5) => break,
                    Err(error) => {
                        error!(error = %error, message = "PTY relay read failed");
                        break;
                    }
                }
            }
            if input_open && input_events.contains(PollFlags::IN) {
                let mut buffer = [0_u8; 8192];
                match input.read(&mut buffer) {
                    Ok(0) => input_open = false,
                    Ok(count) => {
                        if let Err(error) = master.write_all(&buffer[..count]) {
                            if error.raw_os_error() != Some(5) {
                                warn!(error = %error, message = "PTY input forwarding failed");
                            }
                            input_open = false;
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(error) => {
                        warn!(error = %error, message = "terminal input read failed");
                        input_open = false;
                    }
                }
            }
        }
    }
}

impl Drop for TerminalRelay {
    fn drop(&mut self) {
        if let Some(original) = self.original.take() {
            let input = io::stdin();
            let _ = tcsetattr(input.as_fd(), OptionalActions::Now, &original);
        }
    }
}

impl Drop for TerminalRestore {
    fn drop(&mut self) {
        if let Some(original) = self.original.take() {
            let input = io::stdin();
            let _ = tcsetattr(input.as_fd(), OptionalActions::Now, &original);
        }
    }
}

impl OutputRelay {
    pub fn capture(child: &mut Child, writer: Arc<LogWriter>) -> Result<Self> {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::other("bubblewrap stdout pipe is missing"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| Error::other("bubblewrap stderr pipe is missing"))?;
        Ok(Self::capture_streams(stdout, stderr, writer, false))
    }

    pub fn capture_files(
        stdout: File,
        stderr: File,
        writer: Arc<LogWriter>,
        finish_on_eof: bool,
    ) -> Self {
        Self::capture_streams(stdout, stderr, writer, finish_on_eof)
    }

    fn capture_streams<Stdout, Stderr>(
        stdout: Stdout,
        stderr: Stderr,
        writer: Arc<LogWriter>,
        finish_on_eof: bool,
    ) -> Self
    where
        Stdout: Read + Send + 'static,
        Stderr: Read + Send + 'static,
    {
        let stdout_writer = Arc::clone(&writer);
        let stderr_writer = Arc::clone(&writer);
        let completed = Arc::new(AtomicU64::new(0));
        let wrote_output = Arc::new(AtomicBool::new(false));
        let stdout_completed = Arc::clone(&completed);
        let stderr_completed = Arc::clone(&completed);
        let stdout_wrote_output = Arc::clone(&wrote_output);
        let stderr_wrote_output = Arc::clone(&wrote_output);
        Self {
            threads: vec![
                thread::spawn(move || {
                    Self::copy_stream(
                        stdout,
                        CopyContext {
                            writer: stdout_writer,
                            standard_output: true,
                            completed: stdout_completed,
                            wrote_output: stdout_wrote_output,
                            finish_on_eof,
                        },
                    )
                }),
                thread::spawn(move || {
                    Self::copy_stream(
                        stderr,
                        CopyContext {
                            writer: stderr_writer,
                            standard_output: false,
                            completed: stderr_completed,
                            wrote_output: stderr_wrote_output,
                            finish_on_eof,
                        },
                    )
                }),
            ],
        }
    }

    pub fn spawn_detached(
        manifest_path: &str,
        home_path: &str,
        application_id: &str,
        entry_name: &str,
        max_bytes: u64,
    ) -> Result<Vec<OwnedFd>> {
        let (stdout_read, stdout_write) = pipe_with(PipeFlags::CLOEXEC)?;
        let (stderr_read, stderr_write) = pipe_with(PipeFlags::CLOEXEC)?;
        let stdout_descriptor = stdout_read.as_raw_fd();
        let stderr_descriptor = stderr_read.as_raw_fd();
        let executable = env::current_exe()?;
        let mut command = Command::new(executable);
        command
            .env_clear()
            .args([
                "--log-relay",
                manifest_path,
                home_path,
                application_id,
                entry_name,
            ])
            .arg(max_bytes.to_string())
            .arg(stdout_descriptor.to_string())
            .arg(stderr_descriptor.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        // SAFETY: Both inherited pipe descriptors are open in this process and the hook only
        // clears their close-on-exec flags before creating a private relay session.
        unsafe {
            command.pre_exec(move || {
                fcntl_setfd(BorrowedFd::borrow_raw(stdout_descriptor), FdFlags::empty())
                    .map_err(Error::from)?;
                fcntl_setfd(BorrowedFd::borrow_raw(stderr_descriptor), FdFlags::empty())
                    .map_err(Error::from)?;
                setsid().map(|_| ()).map_err(Error::from)
            });
        }
        command.spawn()?;
        drop(stdout_read);
        drop(stderr_read);
        Ok(vec![stdout_write, stderr_write])
    }

    pub fn run_private(arguments: &[OsString]) -> i32 {
        if let Err(error) = init_from_env("launcher-log-relay") {
            eprintln!("managed-app log relay logging initialization failed: {error}");
        }
        match Self::run_private_inner(arguments) {
            Ok(()) => 0,
            Err(_) => {
                error!(message = "managed-app log relay failed");
                1
            }
        }
    }

    fn run_private_inner(arguments: &[OsString]) -> Result<()> {
        use app_plan::ManifestValidator;

        if arguments.len() != 7 {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid log relay arguments",
            ));
        }
        let manifest_path = arguments[0]
            .to_str()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid manifest path"))?;
        let home_path = arguments[1]
            .to_str()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid HOME path"))?;
        let application_id = arguments[2]
            .to_str()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid application ID"))?;
        let entry_name = arguments[3]
            .to_str()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid entry name"))?;
        let max_bytes = arguments[4]
            .to_str()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid log limit"))?
            .parse::<u64>()
            .map_err(|_| Error::new(ErrorKind::InvalidInput, "invalid log limit"))?;
        let stdout_descriptor = arguments[5]
            .to_str()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid stdout descriptor"))?
            .parse::<i32>()
            .map_err(|_| Error::new(ErrorKind::InvalidInput, "invalid stdout descriptor"))?;
        let stderr_descriptor = arguments[6]
            .to_str()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid stderr descriptor"))?
            .parse::<i32>()
            .map_err(|_| Error::new(ErrorKind::InvalidInput, "invalid stderr descriptor"))?;
        let manifest_text = read_to_string(manifest_path)?;
        let manifest = ManifestValidator::parse_json(&manifest_text)
            .map_err(|error| Error::new(ErrorKind::InvalidData, error.to_string()))?;
        let phase = manifest.run();
        let logging = phase
            .logging
            .as_ref()
            .filter(|logging| logging.enabled && logging.max_bytes == max_bytes)
            .ok_or_else(|| Error::new(ErrorKind::InvalidData, "log relay plan mismatch"))?;
        if phase.id != application_id || phase.entry != entry_name || logging.max_bytes != max_bytes
        {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "log relay plan mismatch",
            ));
        }
        let writer = Arc::new(LogWriter::open(
            home_path,
            application_id,
            entry_name,
            max_bytes,
            getuid().as_raw(),
        )?);
        let stdout = Self::owned_pipe_reader(stdout_descriptor)?;
        let stderr = Self::owned_pipe_reader(stderr_descriptor)?;
        Self::capture_files(stdout, stderr, writer, true).wait();
        Ok(())
    }

    fn owned_pipe_reader(descriptor: i32) -> Result<File> {
        if descriptor < 3 {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "invalid log relay descriptor",
            ));
        }
        let file = File::open(format!("/proc/self/fd/{descriptor}"))?;
        let stat = fstat(file.as_fd())?;
        let flags = fcntl_getfl(file.as_fd())?;
        if !FileType::from_raw_mode(stat.st_mode).is_fifo()
            || flags.contains(OFlags::WRONLY)
            || flags.contains(OFlags::RDWR)
        {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "log relay input is not a pipe",
            ));
        }
        Ok(file)
    }

    pub fn wait(self) {
        for thread in self.threads {
            if thread.join().is_err() {
                error!(message = "application output relay thread panicked");
            }
        }
    }

    fn copy_stream<R: Read>(mut input: R, context: CopyContext) {
        let mut buffer = [0_u8; 8192];
        let mut reported_log_error = false;
        let mut output_available = true;
        loop {
            let count = match input.read(&mut buffer) {
                Ok(0) => {
                    if context.finish_on_eof
                        && context.completed.fetch_add(1, Ordering::AcqRel) == 1
                        && context.wrote_output.load(Ordering::Acquire)
                    {
                        if let Err(error) = context.writer.finish(0) {
                            warn!(
                                app_id = context.writer.application_id.as_str(),
                                entry = context.writer.entry_name.as_str(),
                                error = %error,
                                message = "managed log final marker failed"
                            );
                        }
                    }
                    return;
                }
                Ok(count) => count,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => {
                    warn!(error = %error, message = "application output read failed");
                    return;
                }
            };
            context.wrote_output.store(true, Ordering::Release);
            if let Err(error) = context.writer.append(&buffer[..count]) {
                if !reported_log_error {
                    warn!(
                        app_id = context.writer.application_id.as_str(),
                        entry = context.writer.entry_name.as_str(),
                        error = %error,
                        message = "managed log write failed"
                    );
                    reported_log_error = true;
                }
            }
            if output_available {
                let output_result = if context.standard_output {
                    io::stdout().lock().write_all(&buffer[..count])
                } else {
                    io::stderr().lock().write_all(&buffer[..count])
                };
                if let Err(error) = output_result {
                    if error.kind() == ErrorKind::BrokenPipe {
                        output_available = false;
                    } else {
                        warn!(error = %error, message = "application output forwarding failed");
                        output_available = false;
                    }
                }
            }
        }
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
        assert_eq!(bytes.len(), 4096);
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
        assert_eq!(bytes.len(), 4096);
        assert!(bytes.starts_with(b"[managed-app log truncated: older output removed]\n"));
        remove_dir_all(home).expect("remove temporary HOME");
    }
}
