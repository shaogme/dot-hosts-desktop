use app_instance_runner::{Runner, RunnerArguments, RunnerTiming};
use std::{
    env,
    ffi::OsString,
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{self, ExitStatus},
    time::Duration,
};
use tracing::error;

pub(super) struct ParsedArguments {
    bridge_socket_path: Option<String>,
    chooser_session_id: Option<String>,
    chooser_socket_path: Option<String>,
    chooser_roots: Vec<String>,
    command: Vec<OsString>,
}

impl ParsedArguments {
    pub(super) fn parse(arguments: impl IntoIterator<Item = OsString>) -> Option<Self> {
        let mut arguments = arguments.into_iter();
        let mut bridge_socket_path = None;
        let mut chooser_session_id = None;
        let mut chooser_socket_path = None;
        let mut chooser_roots = Vec::new();
        loop {
            match arguments.next()?.to_str()? {
                "--bridge" => {
                    let path = arguments.next()?.into_string().ok()?;
                    if !Self::is_valid_socket_path(&path) || bridge_socket_path.is_some() {
                        return None;
                    }
                    bridge_socket_path = Some(path);
                }
                "--chooser-session" => {
                    let session = arguments.next()?.into_string().ok()?;
                    if !Self::is_valid_session_id(&session) || chooser_session_id.is_some() {
                        return None;
                    }
                    chooser_session_id = Some(session);
                }
                "--chooser-socket" => {
                    let path = arguments.next()?.into_string().ok()?;
                    if !Self::is_valid_socket_path(&path) || chooser_socket_path.is_some() {
                        return None;
                    }
                    chooser_socket_path = Some(path);
                }
                "--chooser-root" => {
                    let root = arguments.next()?.into_string().ok()?;
                    if !Self::is_valid_root_path(&root) || chooser_roots.contains(&root) {
                        return None;
                    }
                    chooser_roots.push(root);
                }
                "--" => break,
                _ => return None,
            }
        }
        if chooser_session_id.is_some() != chooser_socket_path.is_some()
            || (bridge_socket_path.is_none() && chooser_session_id.is_none())
            || (chooser_session_id.is_none() && !chooser_roots.is_empty())
        {
            return None;
        }
        let command: Vec<OsString> = arguments.collect();
        if command.first().is_none_or(|program| program.is_empty()) {
            return None;
        }
        Some(Self {
            bridge_socket_path,
            chooser_session_id,
            chooser_socket_path,
            chooser_roots,
            command,
        })
    }

    fn is_valid_socket_path(path: &str) -> bool {
        Path::new(path).is_absolute() && !path.as_bytes().contains(&0) && path.len() <= 107
    }

    fn is_valid_root_path(path: &str) -> bool {
        Path::new(path).is_absolute() && !path.as_bytes().contains(&0) && path.len() <= 4096
    }

    fn is_valid_session_id(value: &str) -> bool {
        value.len() == 32
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }

    fn runner_arguments(self) -> RunnerArguments {
        let mut command = self.command.into_iter();
        let program = command.next().expect("parsed command has a program");
        RunnerArguments {
            bridge_socket_path: self.bridge_socket_path,
            chooser_session_id: self.chooser_session_id,
            chooser_socket_path: self.chooser_socket_path,
            chooser_roots: self.chooser_roots,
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
        eprintln!("usage: app-instance-runner [--bridge SOCKET-PATH] [--chooser-session ID --chooser-socket SOCKET-PATH] -- COMMAND [ARG ...]");
        process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::{Cli, ParsedArguments};
    use std::{ffi::OsString, os::unix::process::ExitStatusExt, process::ExitStatus};

    fn args(arguments: &[&str]) -> Option<ParsedArguments> {
        ParsedArguments::parse(arguments.iter().map(OsString::from))
    }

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

    #[test]
    fn parses_active_file_chooser_session_and_long_root_paths() {
        let long_root = format!("/home/app/{}", "a".repeat(180));
        let parsed = args(&[
            "--chooser-session",
            "0123456789abcdef0123456789abcdef",
            "--chooser-socket",
            "/run/app-filechooser/endpoint.sock",
            "--chooser-root",
            &long_root,
            "--",
            "/run/app-bin/app",
            "argument",
        ])
        .expect("valid chooser options should parse");
        assert_eq!(parsed.chooser_roots, vec![long_root]);
        assert_eq!(parsed.command.len(), 2);
    }

    #[test]
    fn rejects_incomplete_duplicate_and_invalid_file_chooser_options() {
        assert!(args(&[
            "--chooser-session",
            "0123456789abcdef0123456789abcdef",
            "--",
            "/bin/true",
        ])
        .is_none());
        assert!(args(&[
            "--chooser-session",
            "0123456789abcdef0123456789abcdef",
            "--chooser-session",
            "fedcba9876543210fedcba9876543210",
            "--chooser-socket",
            "/run/app-filechooser/endpoint.sock",
            "--",
            "/bin/true",
        ])
        .is_none());
        assert!(args(&[
            "--chooser-session",
            "not-a-session",
            "--chooser-socket",
            "/run/app-filechooser/endpoint.sock",
            "--",
            "/bin/true",
        ])
        .is_none());
    }
}
