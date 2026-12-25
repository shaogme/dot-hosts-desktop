use app_instance_protocol::{
    types::{FileChooserInvocation, PROTOCOL_VERSION},
    FileChooserTransport, LocalSocket,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fd::{BorrowedFd, OwnedFd},
    fs::{fcntl_getfl, fcntl_setfl, OFlags},
    io::{read, write, Errno},
    process::getuid,
    termios::{tcgetattr, tcgetwinsize, tcsetattr, tcsetwinsize, OptionalActions, Termios},
};
use serde::Deserialize;
use serde_json::from_slice;
use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM},
    flag,
};
use std::{
    env,
    io::{stderr, stdin, stdout, Error, ErrorKind, IsTerminal, Result, Write},
    os::fd::AsRawFd,
    os::unix::net::UnixStream,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

const TOKEN_PREFIX: &str = "--managed-filechooser-request=";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClientRequest {
    app_id: String,
    entry: String,
    session_id: String,
    request_id: String,
    mode: String,
    multiple: bool,
    path: String,
    result: String,
}

pub(super) struct Client;

struct TerminalMode {
    original: Termios,
    descriptor: i32,
}

impl Client {
    pub(super) fn run() -> Result<i32> {
        let request = Self::request_from_arguments()?;
        let endpoint = format!(
            "/run/user/{}/managed-app-filechooser/{}/endpoint.sock",
            getuid().as_raw(),
            request.session_id
        );
        let connection = LocalSocket::connect(&endpoint)?;
        if LocalSocket::peer_user_id(&connection).map_err(Self::transport_error)?
            != getuid().as_raw()
        {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "active FileChooser endpoint belongs to another user",
            ));
        }
        let invocation = FileChooserInvocation {
            version: PROTOCOL_VERSION,
            app_id: request.app_id.clone(),
            entry: request.entry.clone(),
            session_id: request.session_id.clone(),
            request_id: request.request_id.clone(),
            mode: request.mode.clone(),
            multiple: request.multiple,
            path: request.path.clone(),
            result: request.result.clone(),
        };
        FileChooserTransport::send_invocation(&connection, &invocation)
            .map_err(Self::transport_error)?;
        let terminal = FileChooserTransport::receive_terminal(&connection)
            .map_err(Self::transport_error)?
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::PermissionDenied,
                    "active FileChooser session rejected the request",
                )
            })?;
        Self::relay_terminal(&connection, terminal)
    }

    fn request_from_arguments() -> Result<ClientRequest> {
        let arguments = env::args().skip(1).collect::<Vec<_>>();
        if arguments.len() != 1 || !arguments[0].starts_with(TOKEN_PREFIX) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid FileChooser client arguments",
            ));
        }
        let token = &arguments[0][TOKEN_PREFIX.len()..];
        let bytes = URL_SAFE_NO_PAD
            .decode(token)
            .map_err(|error| Error::new(ErrorKind::InvalidData, error.to_string()))?;
        from_slice(&bytes).map_err(|error| Error::new(ErrorKind::InvalidData, error.to_string()))
    }

    fn relay_terminal(connection: &UnixStream, terminal: OwnedFd) -> Result<i32> {
        let input = unsafe { BorrowedFd::borrow_raw(0) };
        let output = unsafe { BorrowedFd::borrow_raw(1) };
        if !stdin().is_terminal() || !stdout().is_terminal() || !stderr().is_terminal() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "FileChooser client requires a terminal",
            ));
        }
        let original = tcgetattr(input)?;
        let mut raw = original.clone();
        raw.make_raw();
        tcsetattr(input, OptionalActions::Now, &raw)?;
        let _terminal_mode = TerminalMode {
            original,
            descriptor: input.as_raw_fd(),
        };
        let mut master_flags = fcntl_getfl(&terminal)?;
        master_flags |= OFlags::NONBLOCK;
        fcntl_setfl(&terminal, master_flags)?;
        let mut last_size = tcgetwinsize(output).ok();
        if let Some(size) = last_size {
            tcsetwinsize(&terminal, size)?;
        }
        let interrupted = Self::register_signals()?;
        let mut pending_input = [0_u8; 8192];
        let mut pending_start = 0;
        let mut pending_end = 0;
        loop {
            if interrupted
                .iter()
                .any(|raised| raised.load(Ordering::Acquire))
            {
                return Err(Error::new(
                    ErrorKind::Interrupted,
                    "FileChooser terminal was interrupted",
                ));
            }
            let size = tcgetwinsize(output).ok();
            if size.is_some() && size != last_size {
                if let Some(size) = size {
                    tcsetwinsize(&terminal, size)?;
                }
                last_size = size;
            }
            if pending_start < pending_end {
                match write(&terminal, &pending_input[pending_start..pending_end]) {
                    Ok(count) => pending_start += count,
                    Err(error) if error == Errno::AGAIN || error == Errno::WOULDBLOCK => {}
                    Err(error) => return Err(error.into()),
                }
                if pending_start == pending_end {
                    pending_start = 0;
                    pending_end = 0;
                }
            }
            let input_events = if pending_start == pending_end {
                PollFlags::IN
            } else {
                PollFlags::empty()
            };
            let timeout = Timespec {
                tv_sec: 0,
                tv_nsec: 50_000_000,
            };
            let (terminal_events, input_events) = {
                let mut descriptors = [
                    PollFd::new(&terminal, PollFlags::IN | PollFlags::HUP | PollFlags::ERR),
                    PollFd::new(&input, input_events),
                ];
                match poll(&mut descriptors, Some(&timeout)) {
                    Ok(_) => (descriptors[0].revents(), descriptors[1].revents()),
                    Err(error) if error == Errno::INTR => continue,
                    Err(error) => return Err(error.into()),
                }
            };
            if terminal_events.contains(PollFlags::IN) {
                let mut output_bytes = [0_u8; 8192];
                match read(&terminal, &mut output_bytes) {
                    Ok(0) => break,
                    Ok(count) => stdout().write_all(&output_bytes[..count])?,
                    Err(error) if error == Errno::IO => break,
                    Err(error) if error == Errno::AGAIN || error == Errno::WOULDBLOCK => {}
                    Err(error) => return Err(error.into()),
                }
            } else if terminal_events.intersects(PollFlags::HUP | PollFlags::ERR) {
                break;
            }
            if input_events.contains(PollFlags::IN) {
                match read(input, &mut pending_input) {
                    Ok(0) => {
                        return Err(Error::new(
                            ErrorKind::UnexpectedEof,
                            "terminal input closed",
                        ))
                    }
                    Ok(count) => pending_end = count,
                    Err(error) if error == Errno::INTR => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        let status =
            FileChooserTransport::receive_exit_status(connection).map_err(Self::transport_error)?;
        if status < 0 {
            Ok(128 + status.unsigned_abs() as i32)
        } else {
            Ok(status)
        }
    }

    fn register_signals() -> Result<Vec<Arc<AtomicBool>>> {
        let mut signals = Vec::new();
        for number in [SIGHUP, SIGINT, SIGQUIT, SIGTERM] {
            let raised = Arc::new(AtomicBool::new(false));
            flag::register(number, Arc::clone(&raised))?;
            signals.push(raised);
        }
        Ok(signals)
    }

    fn transport_error(error: impl ToString) -> Error {
        Error::new(ErrorKind::InvalidData, error.to_string())
    }
}

impl Drop for TerminalMode {
    fn drop(&mut self) {
        // SAFETY: stdin remains open for the lifetime of the client process.
        let input = unsafe { BorrowedFd::borrow_raw(self.descriptor) };
        let _ = tcsetattr(input, OptionalActions::Now, &self.original);
    }
}
