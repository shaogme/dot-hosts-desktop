use super::LogWriter;
use app_logging::init_from_env;
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
    fs::{fcntl_getfl, fcntl_setfl, fstat, open, FileType, Mode, OFlags},
    io::{dup, fcntl_setfd, read, write, Errno, FdFlags},
    pipe::{pipe_with, PipeFlags},
    process::{getuid, kill_process_group, setsid, Pid, Signal},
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
    io::{self, Error, ErrorKind, IsTerminal, Read, Result, Write},
    mem::take,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tracing::{error, warn};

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

struct TerminalState {
    input_stop: Arc<AtomicBool>,
    child_exited: Arc<AtomicBool>,
    original: Option<Termios>,
}

struct RelayPoll {
    count: usize,
    master: PollFlags,
    output: PollFlags,
}

pub struct OutputRelay {
    threads: Vec<JoinHandle<()>>,
    terminal: Option<TerminalState>,
}

pub struct TerminalRelay {
    master: Option<OwnedFd>,
    input_master: Option<OwnedFd>,
    terminal_output: Option<OwnedFd>,
    original: Option<Termios>,
    signals: RelaySignals,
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
    pub fn prepare(command: &mut Command) -> Result<Option<Self>> {
        let input = io::stdin();
        let output = io::stdout();
        let error = io::stderr();
        if !input.is_terminal() || !output.is_terminal() || !error.is_terminal() {
            return Ok(None);
        }
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let input_master = dup(&master)?;
        let master_flags = fcntl_getfl(&master)? | OFlags::NONBLOCK;
        fcntl_setfl(&master, master_flags)?;
        let terminal_output = open(
            "/proc/self/fd/1",
            OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
            Mode::empty(),
        )?;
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
            input_master: Some(input_master),
            terminal_output: Some(terminal_output),
            original: Some(original),
            signals,
        }))
    }

    pub fn start(mut self, process_id: u32) -> OutputRelay {
        let master = self.master.take().expect("prepared PTY master");
        let input_master = self.input_master.take().expect("prepared PTY input master");
        let terminal_output = self
            .terminal_output
            .take()
            .expect("prepared terminal output");
        let original = self.original.take().expect("saved terminal state");
        let signals = take(&mut self.signals);
        let input_stop = Arc::new(AtomicBool::new(false));
        let child_exited = Arc::new(AtomicBool::new(false));
        let input_thread_stop = Arc::clone(&input_stop);
        let input_thread_child_exited = Arc::clone(&child_exited);
        let output_thread_stop = Arc::clone(&input_stop);
        let output_thread_child_exited = Arc::clone(&child_exited);
        OutputRelay {
            threads: vec![
                thread::spawn(move || {
                    Self::relay_output(
                        master,
                        terminal_output,
                        output_thread_stop,
                        output_thread_child_exited,
                    )
                }),
                thread::spawn(move || {
                    Self::relay_input(
                        input_master,
                        process_id,
                        signals,
                        input_thread_stop,
                        input_thread_child_exited,
                    )
                }),
            ],
            terminal: Some(TerminalState {
                input_stop,
                child_exited,
                original: Some(original),
            }),
        }
    }

    fn relay_input(
        master_descriptor: OwnedFd,
        process_id: u32,
        signals: RelaySignals,
        input_stop: Arc<AtomicBool>,
        child_exited: Arc<AtomicBool>,
    ) {
        let Some(process_group) = Pid::from_raw(process_id as i32) else {
            error!(message = "invalid bubblewrap process ID for PTY relay");
            input_stop.store(true, Ordering::Release);
            child_exited.store(true, Ordering::Release);
            return;
        };
        let master = master_descriptor;
        let input = io::stdin();
        let output = io::stdout();
        let mut input_open = true;
        let mut pending = [0_u8; 8192];
        let mut pending_start = 0;
        let mut pending_end = 0;
        let mut last_size = tcgetwinsize(output.as_fd()).ok();
        loop {
            if input_stop.load(Ordering::Acquire) {
                break;
            }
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

            let has_pending = pending_start < pending_end;
            let master_events = if has_pending {
                PollFlags::OUT | PollFlags::HUP | PollFlags::ERR
            } else {
                PollFlags::HUP | PollFlags::ERR
            };
            let input_events = if input_open && !has_pending {
                PollFlags::IN
            } else {
                PollFlags::empty()
            };
            let timeout = Timespec {
                tv_sec: 0,
                tv_nsec: 50_000_000,
            };
            let (master_revents, input_revents) = {
                let mut descriptors = [
                    PollFd::new(&master, master_events),
                    PollFd::new(&input, input_events),
                ];
                match poll(&mut descriptors, Some(&timeout)) {
                    Ok(_) => (descriptors[0].revents(), descriptors[1].revents()),
                    Err(error) if error == Errno::INTR => continue,
                    Err(error) => {
                        error!(error = %error, message = "PTY input relay poll failed");
                        break;
                    }
                }
            };
            if has_pending && master_revents.contains(PollFlags::OUT) {
                match write(&master, &pending[pending_start..pending_end]) {
                    Ok(0) => break,
                    Ok(count) => {
                        pending_start += count;
                        if pending_start == pending_end {
                            pending_start = 0;
                            pending_end = 0;
                        }
                    }
                    Err(error) if error == Errno::AGAIN || error == Errno::WOULDBLOCK => {}
                    Err(error) if error == Errno::INTR => {}
                    Err(error) if error == Errno::IO || error == Errno::PIPE => break,
                    Err(error) => {
                        warn!(error = %error, message = "PTY input forwarding failed");
                        break;
                    }
                }
            }
            if !input_open || has_pending || !input_revents.contains(PollFlags::IN) {
                continue;
            }
            match read(&input, &mut pending) {
                Ok(0) => input_open = false,
                Ok(count) => pending_end = count,
                Err(error) if error == Errno::INTR => {}
                Err(error) if error == Errno::AGAIN || error == Errno::WOULDBLOCK => {}
                Err(error) => {
                    warn!(error = %error, message = "terminal input read failed");
                    input_open = false;
                }
            }
        }
    }

    fn relay_output(
        master_descriptor: OwnedFd,
        terminal_output: OwnedFd,
        input_stop: Arc<AtomicBool>,
        child_exited: Arc<AtomicBool>,
    ) {
        let mut pending = [0_u8; 8192];
        let mut pending_start = 0;
        let mut pending_end = 0;
        let mut shutdown_deadline = None;
        loop {
            if child_exited.load(Ordering::Acquire) && shutdown_deadline.is_none() {
                shutdown_deadline = Some(Instant::now() + Duration::from_millis(500));
            }
            if shutdown_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                break;
            }
            let has_pending = pending_start < pending_end;
            let master_events = if has_pending {
                PollFlags::HUP | PollFlags::ERR
            } else {
                PollFlags::IN | PollFlags::HUP | PollFlags::ERR
            };
            let output_events = if has_pending {
                PollFlags::OUT
            } else {
                PollFlags::empty()
            };
            let timeout = Timespec {
                tv_sec: 0,
                tv_nsec: 50_000_000,
            };
            let poll_result = {
                let mut descriptors = [
                    PollFd::new(&master_descriptor, master_events),
                    PollFd::new(&terminal_output, output_events),
                ];
                match poll(&mut descriptors, Some(&timeout)) {
                    Ok(count) => RelayPoll {
                        count,
                        master: descriptors[0].revents(),
                        output: descriptors[1].revents(),
                    },
                    Err(error) if error == Errno::INTR => continue,
                    Err(error) => {
                        error!(error = %error, message = "PTY output relay poll failed");
                        break;
                    }
                }
            };
            if poll_result.count == 0 && child_exited.load(Ordering::Acquire) && !has_pending {
                break;
            }
            if has_pending && poll_result.output.contains(PollFlags::OUT) {
                match write(&terminal_output, &pending[pending_start..pending_end]) {
                    Ok(0) => {
                        warn!(message = "terminal output forwarding returned zero bytes");
                        break;
                    }
                    Ok(count) => {
                        pending_start += count;
                        if pending_start == pending_end {
                            pending_start = 0;
                            pending_end = 0;
                        }
                    }
                    Err(error) if error == Errno::AGAIN || error == Errno::WOULDBLOCK => {}
                    Err(error) if error == Errno::INTR => {}
                    Err(error) if error == Errno::PIPE || error == Errno::IO => break,
                    Err(error) => {
                        warn!(error = %error, message = "terminal output forwarding failed");
                        break;
                    }
                }
            }
            if !has_pending
                && poll_result
                    .master
                    .intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR)
            {
                match read(&master_descriptor, &mut pending) {
                    Ok(0) => {
                        child_exited.store(true, Ordering::Release);
                        input_stop.store(true, Ordering::Release);
                        break;
                    }
                    Ok(count) => pending_end = count,
                    Err(error) if error == Errno::AGAIN || error == Errno::WOULDBLOCK => {
                        if child_exited.load(Ordering::Acquire) {
                            break;
                        }
                    }
                    Err(error) if error == Errno::INTR => {}
                    Err(error) if error == Errno::IO => {
                        child_exited.store(true, Ordering::Release);
                        input_stop.store(true, Ordering::Release);
                        break;
                    }
                    Err(error) => {
                        error!(error = %error, message = "PTY output relay read failed");
                        break;
                    }
                }
            }
        }
        input_stop.store(true, Ordering::Release);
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

impl Drop for TerminalState {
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
            terminal: None,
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
        let mut relay = self;
        if let Some(terminal) = relay.terminal.as_ref() {
            terminal.input_stop.store(true, Ordering::Release);
            terminal.child_exited.store(true, Ordering::Release);
        }
        relay.join_threads();
    }

    pub fn child_exited(&self) {
        if let Some(terminal) = self.terminal.as_ref() {
            terminal.input_stop.store(true, Ordering::Release);
            terminal.child_exited.store(true, Ordering::Release);
        }
    }

    fn join_threads(&mut self) {
        for thread in take(&mut self.threads) {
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
                            context.writer.report_write_error(&error);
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
                    context.writer.report_write_error(&error);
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

impl Drop for OutputRelay {
    fn drop(&mut self) {
        if let Some(terminal) = self.terminal.as_ref() {
            terminal.input_stop.store(true, Ordering::Release);
            terminal.child_exited.store(true, Ordering::Release);
            self.join_threads();
        }
    }
}
