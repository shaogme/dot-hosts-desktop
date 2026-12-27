use crate::types::{LauncherArguments, ParsedCommandLine, WrapperPaths};
use std::{
    ffi::OsString,
    io::{Error, ErrorKind, Result},
    iter::Peekable,
};

struct PathOptions {
    manifest: Option<String>,
    bubblewrap: Option<String>,
    proxy: Option<String>,
    chooser: Option<String>,
    wrapper_root: Option<String>,
    niri: Option<String>,
    file_chooser_session_id: Option<String>,
}

pub(super) struct Cli;

impl Cli {
    pub(super) fn parse(
        arguments: impl IntoIterator<Item = OsString>,
    ) -> Result<ParsedCommandLine> {
        let mut arguments = arguments.into_iter().peekable();
        let mut paths = PathOptions {
            manifest: None,
            bubblewrap: None,
            proxy: None,
            chooser: None,
            wrapper_root: None,
            niri: None,
            file_chooser_session_id: None,
        };
        loop {
            let option = arguments.next().ok_or_else(Self::usage_error)?;
            if option == "--" {
                let application_arguments = arguments.collect();
                return Self::finish(paths, application_arguments);
            }
            let option = option.into_string().map_err(|_| Self::usage_error())?;
            let value = Self::next_value(&mut arguments, &option)?;
            match option.as_str() {
                "--manifest" if paths.manifest.is_none() => paths.manifest = Some(value),
                "--bubblewrap" if paths.bubblewrap.is_none() => paths.bubblewrap = Some(value),
                "--proxy" if paths.proxy.is_none() => paths.proxy = Some(value),
                "--chooser" if paths.chooser.is_none() => paths.chooser = Some(value),
                "--wrapper-root" if paths.wrapper_root.is_none() => {
                    paths.wrapper_root = Some(value)
                }
                "--niri" if paths.niri.is_none() => paths.niri = Some(value),
                "--filechooser-session-id" if paths.file_chooser_session_id.is_none() => {
                    paths.file_chooser_session_id = Some(value)
                }
                _ => return Err(Self::usage_error()),
            }
        }
    }

    fn next_value(
        arguments: &mut Peekable<impl Iterator<Item = OsString>>,
        option: &str,
    ) -> Result<String> {
        arguments
            .next()
            .ok_or_else(Self::usage_error)?
            .into_string()
            .map_err(|_| {
                Error::new(
                    ErrorKind::InvalidInput,
                    format!("{option} requires a UTF-8 store path"),
                )
            })
    }

    fn finish(
        paths: PathOptions,
        application_arguments: Vec<OsString>,
    ) -> Result<ParsedCommandLine> {
        Ok(ParsedCommandLine {
            paths: WrapperPaths {
                manifest: paths.manifest.ok_or_else(Self::usage_error)?,
                bubblewrap: paths.bubblewrap.ok_or_else(Self::usage_error)?,
                proxy: paths.proxy.ok_or_else(Self::usage_error)?,
                chooser: paths.chooser.ok_or_else(Self::usage_error)?,
                wrapper_root: paths.wrapper_root.ok_or_else(Self::usage_error)?,
                niri: paths.niri,
            },
            arguments: LauncherArguments {
                application_arguments,
            },
            file_chooser_session_id: paths.file_chooser_session_id,
        })
    }

    fn usage_error() -> Error {
        Error::new(
            ErrorKind::InvalidInput,
            "usage: app-launcher --manifest PLAN --bubblewrap BWRAP --proxy PROXY --chooser CHOOSER --wrapper-root STORE-PATH [--niri NIRI] [--filechooser-session-id ID] -- [ARG ...]",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use std::ffi::OsString;

    #[test]
    fn keeps_application_arguments_after_the_separator() {
        let parsed = Cli::parse([
            "--manifest".into(),
            "/nix/store/plan.json".into(),
            "--bubblewrap".into(),
            "/nix/store/bwrap/bin/bwrap".into(),
            "--proxy".into(),
            "/nix/store/proxy/bin/xdg-dbus-proxy".into(),
            "--chooser".into(),
            "/nix/store/chooser/bin/app-host-chooser".into(),
            "--wrapper-root".into(),
            "/nix/store/wrapper".into(),
            "--".into(),
            OsString::from("--window"),
            OsString::from("app title"),
        ])
        .expect("parse wrapper options");
        assert_eq!(parsed.arguments.application_arguments[0], "--window");
        assert_eq!(parsed.arguments.application_arguments[1], "app title");
    }

    #[test]
    fn rejects_a_missing_separator_and_duplicate_store_paths() {
        assert!(Cli::parse(["--manifest".into(), "/plan".into()]).is_err());
        assert!(Cli::parse([
            "--manifest".into(),
            "/first".into(),
            "--manifest".into(),
            "/second".into(),
        ])
        .is_err());
    }

    #[test]
    fn accepts_an_optional_niri_path_before_application_arguments() {
        let parsed = Cli::parse([
            "--manifest".into(),
            "/nix/store/plan.json".into(),
            "--bubblewrap".into(),
            "/nix/store/bwrap/bin/bwrap".into(),
            "--proxy".into(),
            "/nix/store/proxy/bin/xdg-dbus-proxy".into(),
            "--chooser".into(),
            "/nix/store/chooser/bin/app-host-chooser".into(),
            "--wrapper-root".into(),
            "/nix/store/wrapper".into(),
            "--niri".into(),
            "/nix/store/niri/bin/niri".into(),
            "--".into(),
            "tray".into(),
        ])
        .expect("parse the Niri wrapper option");
        assert_eq!(
            parsed.paths.niri.as_deref(),
            Some("/nix/store/niri/bin/niri")
        );
        assert_eq!(parsed.arguments.application_arguments, ["tray"]);
    }

    #[test]
    fn parses_a_filechooser_session_id_before_application_arguments() {
        let parsed = Cli::parse([
            "--manifest".into(),
            "/nix/store/plan.json".into(),
            "--bubblewrap".into(),
            "/nix/store/bwrap/bin/bwrap".into(),
            "--proxy".into(),
            "/nix/store/proxy/bin/xdg-dbus-proxy".into(),
            "--chooser".into(),
            "/nix/store/chooser/bin/app-host-chooser".into(),
            "--wrapper-root".into(),
            "/nix/store/wrapper".into(),
            "--filechooser-session-id".into(),
            "0123456789abcdef0123456789abcdef".into(),
            "--".into(),
            "--window".into(),
        ])
        .expect("parse internal FileChooser session ID");
        assert_eq!(
            parsed.file_chooser_session_id.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(parsed.arguments.application_arguments, ["--window"]);
        assert!(Cli::parse([
            "--manifest".into(),
            "/nix/store/plan.json".into(),
            "--bubblewrap".into(),
            "/nix/store/bwrap/bin/bwrap".into(),
            "--proxy".into(),
            "/nix/store/proxy/bin/xdg-dbus-proxy".into(),
            "--chooser".into(),
            "/nix/store/chooser/bin/app-host-chooser".into(),
            "--wrapper-root".into(),
            "/nix/store/wrapper".into(),
            "--filechooser-session-id".into(),
            "first".into(),
            "--filechooser-session-id".into(),
            "second".into(),
            "--".into(),
        ])
        .is_err());
    }
}
