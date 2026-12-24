use app_instance_runner::{Runner, RunnerArguments, RunnerTiming};
use std::{
    env,
    ffi::{OsStr, OsString},
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{self, ExitStatus},
    time::Duration,
};
use tracing::error;

struct ParsedArguments {
    socket_path: String,
    command: Vec<OsString>,
}

impl ParsedArguments {
    fn parse(arguments: impl IntoIterator<Item = OsString>) -> Option<Self> {
        let mut arguments = arguments.into_iter();
        let socket_path = arguments.next()?.into_string().ok()?;
        if !Self::is_valid_socket_path(&socket_path) {
            return None;
        }
        if arguments.next().as_deref() != Some(OsStr::new("--")) {
            return None;
        }
        let command: Vec<OsString> = arguments.collect();
        if command.first().is_none_or(|program| program.is_empty()) {
            return None;
        }
        Some(Self {
            socket_path,
            command,
        })
    }

    fn is_valid_socket_path(path: &str) -> bool {
        Path::new(path).is_absolute() && !path.as_bytes().contains(&0) && path.len() <= 107
    }

    fn runner_arguments(self) -> RunnerArguments {
        let mut command = self.command.into_iter();
        let program = command.next().expect("parsed command has a program");
        RunnerArguments {
            bridge_socket_path: self.socket_path,
            command: vec![program],
            initial_arguments: command.collect(),
        }
    }
}

pub struct Cli;

impl Cli {
    pub fn run() {
        let parsed = match ParsedArguments::parse(env::args_os().skip(1)) {
            Some(parsed) => parsed,
            None => Self::usage(),
        };
        let timing = Self::runner_timing();
        match Runner::serve(parsed.runner_arguments(), timing) {
            Ok(status) => process::exit(Self::exit_code(status)),
            Err(_) => {
                error!(message = "instance runner failed");
                process::exit(1);
            }
        }
    }

    fn runner_timing() -> RunnerTiming {
        RunnerTiming {
            startup_grace_period: Duration::from_secs(2),
            request_poll_interval: Duration::from_millis(50),
            child_wait_interval: Duration::from_millis(50),
        }
    }

    fn exit_code(status: ExitStatus) -> i32 {
        status
            .code()
            .unwrap_or_else(|| -status.signal().unwrap_or(1))
    }

    fn usage() -> ! {
        eprintln!("usage: app-instance-runner SOCKET-PATH -- COMMAND [ARG ...]");
        process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use std::{os::unix::process::ExitStatusExt, process::ExitStatus};

    #[test]
    fn signaled_application_status_remains_negative_for_sys_exit_compatibility() {
        let status = ExitStatus::from_raw(15);

        assert_eq!(Cli::exit_code(status), -15);
    }

    #[test]
    fn normal_application_status_is_preserved() {
        let status = ExitStatus::from_raw(9 << 8);

        assert_eq!(Cli::exit_code(status), 9);
    }
}
