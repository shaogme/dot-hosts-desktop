use crate::types::WrapperPaths;
use app_plan::{Nullable, PhasePlan};
use base64::{engine::general_purpose::STANDARD_NO_PAD, Engine};
use rustix::process::{getegid, getgroups};
use std::{
    env::{current_exe, remove_var, var_os, vars_os},
    ffi::{OsStr, OsString},
    fs::read_to_string,
    io::{Error, ErrorKind, Result},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        process::CommandExt,
    },
    process::Command,
    str::from_utf8,
};

const ROUTE_ARGUMENTS_ENV: &str = "APP_ROUTE_ARGS";
const ROUTE_ARGUMENTS_PREFIX: &str = "v1!";
const MAX_ROUTE_ARGUMENTS_BYTES: usize = 8 * 1024 * 1024;
pub(super) const ROUTE_ENVIRONMENT: &[&str] = &[
    "DISPLAY",
    "XAUTHORITY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "NIRI_SOCKET",
];

pub(super) struct RouteController;

impl RouteController {
    pub(super) fn prepare(
        phase: &PhasePlan,
        paths: &WrapperPaths,
        arguments: Vec<OsString>,
    ) -> Result<Vec<OsString>> {
        let Nullable::Value(route_group) = &phase.bypass_gid else {
            return Ok(arguments);
        };
        Self::require_group_access(*route_group)?;
        if getegid().as_raw() != *route_group {
            return Self::reenter(paths, arguments);
        }
        match var_os(ROUTE_ARGUMENTS_ENV) {
            Some(token) => {
                remove_var(ROUTE_ARGUMENTS_ENV);
                Self::decode_arguments(token)
            }
            None => Ok(arguments),
        }
    }

    fn require_group_access(group_id: u32) -> Result<()> {
        let group_exists = read_to_string("/etc/group")?.lines().any(|line| {
            let fields = line.split(':').collect::<Vec<_>>();
            fields.len() >= 3
                && fields[0] == "proxy-bypass"
                && fields[2].parse::<u32>().ok() == Some(group_id)
        });
        let supplementary = getgroups()?;
        if group_exists && supplementary.iter().any(|group| group.as_raw() == group_id) {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::PermissionDenied, "group unavailable"))
        }
    }

    fn reenter(paths: &WrapperPaths, arguments: Vec<OsString>) -> Result<Vec<OsString>> {
        if var_os(ROUTE_ARGUMENTS_ENV).is_some() {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "group switch failed",
            ));
        }
        let token = Self::encode_arguments(&arguments)?;
        let executable = current_exe()?;
        let executable = executable.to_str().ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidData,
                "launcher executable path is not UTF-8",
            )
        })?;
        if !executable.starts_with("/nix/store/") || executable.chars().any(char::is_control) {
            return Err(Error::new(ErrorKind::PermissionDenied, "invalid launcher"));
        }
        let command = Self::reentry_command(executable, paths);
        let mut switch = Command::new("/run/wrappers/bin/sg");
        switch
            .args(["proxy-bypass", "-c", &format!("exec {command}")])
            .env_clear()
            .env(ROUTE_ARGUMENTS_ENV, token);
        for (name, value) in vars_os() {
            if ROUTE_ENVIRONMENT
                .iter()
                .any(|allowed| name == OsStr::new(allowed))
            {
                switch.env(name, value);
            }
        }
        Err(switch.exec())
    }

    fn reentry_command(executable: &str, paths: &WrapperPaths) -> String {
        let mut words = vec![
            executable,
            "--manifest",
            &paths.manifest,
            "--bubblewrap",
            &paths.bubblewrap,
            "--proxy",
            &paths.proxy,
            "--chooser",
            &paths.chooser,
            "--wrapper-root",
            &paths.wrapper_root,
        ];
        if let Some(niri) = paths.niri.as_deref() {
            words.extend(["--niri", niri]);
        }
        words.push("--");
        words
            .iter()
            .map(|word| Self::shell_quote(word))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn encode_arguments(arguments: &[OsString]) -> Result<String> {
        let mut token = ROUTE_ARGUMENTS_PREFIX.to_owned();
        for (index, argument) in arguments.iter().enumerate() {
            if index > 0 {
                token.push('.');
            }
            let bytes = argument.as_os_str().as_bytes();
            if bytes.is_empty() {
                token.push('!');
            } else {
                token.push_str(&STANDARD_NO_PAD.encode(bytes));
            }
        }
        if token.len() > MAX_ROUTE_ARGUMENTS_BYTES {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "route arguments are too large",
            ));
        }
        Ok(token)
    }

    fn decode_arguments(token: OsString) -> Result<Vec<OsString>> {
        let bytes = token.as_os_str().as_bytes();
        if bytes.len() > MAX_ROUTE_ARGUMENTS_BYTES
            || !bytes.starts_with(ROUTE_ARGUMENTS_PREFIX.as_bytes())
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid route arguments",
            ));
        }
        let encoded = from_utf8(&bytes[ROUTE_ARGUMENTS_PREFIX.len()..])
            .map_err(|_| Error::new(ErrorKind::InvalidData, "invalid route arguments"))?;
        if encoded.is_empty() {
            return Ok(Vec::new());
        }
        encoded
            .split('.')
            .map(|argument| {
                if argument == "!" {
                    return Ok(OsString::new());
                }
                STANDARD_NO_PAD
                    .decode(argument)
                    .map(OsString::from_vec)
                    .map_err(|_| Error::new(ErrorKind::InvalidData, "invalid route arguments"))
            })
            .collect()
    }

    fn shell_quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\"'\"'"))
    }
}

#[cfg(test)]
mod tests {
    use super::{RouteController, ROUTE_ENVIRONMENT};
    use crate::types::WrapperPaths;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    #[test]
    fn round_trips_empty_and_non_utf8_arguments() {
        let input = vec![OsString::new(), OsString::from_vec(vec![b'a', 0xff, b'b'])];
        let token = RouteController::encode_arguments(&input).expect("encode argv");
        let decoded = RouteController::decode_arguments(token.into()).expect("decode argv");
        assert_eq!(decoded, input);
    }

    #[test]
    fn rejects_invalid_route_tokens() {
        assert!(RouteController::decode_arguments("invalid".into()).is_err());
        assert!(RouteController::decode_arguments("v1!not!base64".into()).is_err());
    }

    #[test]
    fn reentry_keeps_required_paths_and_optional_niri_ipc() {
        let paths = WrapperPaths {
            manifest: "/nix/store/plan.json".to_owned(),
            bubblewrap: "/nix/store/bwrap/bin/bwrap".to_owned(),
            proxy: "/nix/store/proxy/bin/xdg-dbus-proxy".to_owned(),
            chooser: "/nix/store/chooser/bin/app-host-chooser".to_owned(),
            wrapper_root: "/nix/store/wrapper".to_owned(),
            niri: Some("/nix/store/niri/bin/niri".to_owned()),
        };
        let command =
            RouteController::reentry_command("/nix/store/runtime/bin/app-launcher", &paths);
        assert!(command.contains("'--wrapper-root' '/nix/store/wrapper'"));
        assert!(command.contains("'--niri' '/nix/store/niri/bin/niri'"));
        assert!(command.ends_with("'--'"));
        assert!(ROUTE_ENVIRONMENT.contains(&"NIRI_SOCKET"));
    }
}
