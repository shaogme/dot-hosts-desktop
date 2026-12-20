use crate::types::{LauncherArguments, ParsedCommandLine, WrapperPaths};
use std::{
    ffi::OsString,
    io::{Error, ErrorKind, Result},
    iter::Peekable,
};

pub(super) struct Cli;

impl Cli {
    pub(super) fn parse(
        arguments: impl IntoIterator<Item = OsString>,
    ) -> Result<ParsedCommandLine> {
        let mut arguments = arguments.into_iter().peekable();
        let mut manifest = None;
        let mut bubblewrap = None;
        let mut proxy = None;
        let mut selector = None;
        loop {
            let option = arguments.next().ok_or_else(Self::usage_error)?;
            if option == "--" {
                let application_arguments = arguments.collect();
                return Self::finish(manifest, bubblewrap, proxy, selector, application_arguments);
            }
            let option = option.into_string().map_err(|_| Self::usage_error())?;
            let value = Self::next_value(&mut arguments, &option)?;
            match option.as_str() {
                "--manifest" if manifest.is_none() => manifest = Some(value),
                "--bubblewrap" if bubblewrap.is_none() => bubblewrap = Some(value),
                "--proxy" if proxy.is_none() => proxy = Some(value),
                "--selector" if selector.is_none() => selector = Some(value),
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
        manifest: Option<String>,
        bubblewrap: Option<String>,
        proxy: Option<String>,
        selector: Option<String>,
        application_arguments: Vec<OsString>,
    ) -> Result<ParsedCommandLine> {
        Ok(ParsedCommandLine {
            paths: WrapperPaths {
                manifest: manifest.ok_or_else(Self::usage_error)?,
                bubblewrap: bubblewrap.ok_or_else(Self::usage_error)?,
                proxy: proxy.ok_or_else(Self::usage_error)?,
                selector: selector.ok_or_else(Self::usage_error)?,
            },
            arguments: LauncherArguments {
                application_arguments,
            },
        })
    }

    fn usage_error() -> Error {
        Error::new(
            ErrorKind::InvalidInput,
            "usage: app-launcher --manifest PLAN --bubblewrap BWRAP --proxy PROXY --selector SELECTOR -- [ARG ...]",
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
            "--selector".into(),
            "/nix/store/selector/bin/zenity".into(),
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
}
