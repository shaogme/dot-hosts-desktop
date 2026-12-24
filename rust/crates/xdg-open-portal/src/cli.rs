use crate::{
    portal::PortalClient,
    target::{OpenTarget, TargetResolver},
};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::metadata,
    path::{Path, PathBuf},
    process::Command,
};
use tracing::{debug, error};
use zbus::block_on;

const USAGE: &str = "Usage: xdg-open [--local-handler PATH] URI|FILE [URI|FILE ...]";
const MISSING_TARGET: &str = "expected at least one URI or file path";
const INVALID_HANDLER: &str = "local file handler must be an absolute path";

pub(super) enum Invocation {
    Help,
    Targets {
        local_handler: Option<PathBuf>,
        targets: Vec<OsString>,
    },
}

pub(super) enum TargetRoute {
    LocalHandler(PathBuf),
    Portal(OpenTarget),
}

pub struct Cli;

impl Cli {
    pub fn run() -> i32 {
        let invocation = match Self::parse(env::args_os().skip(1)) {
            Ok(invocation) => invocation,
            Err(_) => {
                error!(message = "invalid Portal opener arguments");
                eprintln!("xdg-open: expected at least one URI or file path");
                return 2;
            }
        };
        let Invocation::Targets {
            local_handler,
            targets,
        } = invocation
        else {
            println!("{USAGE}");
            return 0;
        };
        let target_count = targets.len();
        match block_on(Self::open_targets(targets, local_handler)) {
            Ok(()) => 0,
            Err(_) => {
                error!(target_count, message = "open request failed");
                eprintln!("xdg-open: unable to open target");
                1
            }
        }
    }

    fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Invocation, &'static str> {
        let arguments: Vec<OsString> = arguments.into_iter().collect();
        if arguments.len() == 1
            && (arguments[0] == OsStr::new("--help") || arguments[0] == OsStr::new("-h"))
        {
            return Ok(Invocation::Help);
        }
        let (local_handler, mut targets) = if arguments
            .first()
            .is_some_and(|value| value == OsStr::new("--local-handler"))
        {
            if arguments.len() < 3 {
                return Err(MISSING_TARGET);
            }
            let local_handler = PathBuf::from(arguments[1].clone());
            if !local_handler.is_absolute() {
                return Err(INVALID_HANDLER);
            }
            (Some(local_handler), arguments.into_iter().skip(2).collect())
        } else {
            (None, arguments)
        };
        if targets
            .first()
            .is_some_and(|value| value == OsStr::new("--"))
        {
            targets.remove(0);
        }
        if local_handler.is_some()
            && targets.len() == 1
            && (targets[0] == OsStr::new("--help") || targets[0] == OsStr::new("-h"))
        {
            return Ok(Invocation::Help);
        }
        if targets.is_empty() {
            Err(MISSING_TARGET)
        } else {
            Ok(Invocation::Targets {
                local_handler,
                targets,
            })
        }
    }

    async fn open_targets(
        targets: Vec<OsString>,
        local_handler: Option<PathBuf>,
    ) -> Result<(), String> {
        debug!(
            target_count = targets.len(),
            message = "open request started"
        );
        let mut portal = None;
        for argument in targets {
            match Self::route_target(argument, local_handler.is_some())? {
                TargetRoute::LocalHandler(path) => {
                    let handler = local_handler
                        .as_deref()
                        .ok_or_else(|| "local file handler is unavailable".to_owned())?;
                    Self::open_with_handler(handler, &path)?;
                }
                TargetRoute::Portal(target) => {
                    if portal.is_none() {
                        portal = Some(PortalClient::connect().await.map_err(|error| {
                            format!("cannot connect to the desktop session: {error}")
                        })?);
                    }
                    portal
                        .as_ref()
                        .expect("Portal client was connected")
                        .open(target)
                        .await?;
                }
            }
        }
        Ok(())
    }

    fn route_target(argument: OsString, has_local_handler: bool) -> Result<TargetRoute, String> {
        match TargetResolver::parse(argument)? {
            OpenTarget::LocalPath(path) if has_local_handler => Ok(TargetRoute::LocalHandler(path)),
            target => Ok(TargetRoute::Portal(target)),
        }
    }

    fn open_with_handler(handler: &Path, path: &Path) -> Result<(), String> {
        let metadata =
            metadata(path).map_err(|error| format!("cannot inspect local path: {error}"))?;
        if !metadata.is_file() && !metadata.is_dir() {
            return Err("local path must refer to a regular file or directory".to_owned());
        }
        let status = Command::new(handler)
            .arg(path)
            .status()
            .map_err(|error| format!("cannot start local file handler: {error}"))?;
        if !status.success() {
            return Err(format!("local file handler exited with status {status}"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Cli, Invocation, TargetRoute};
    use crate::target::OpenTarget;
    use std::{ffi::OsString, path::Path};

    #[test]
    fn help_is_special_only_as_the_only_argument() {
        assert!(matches!(
            Cli::parse([OsString::from("--help")]).expect("parse help"),
            Invocation::Help
        ));
        assert!(matches!(
            Cli::parse([OsString::from("-h")]).expect("parse help"),
            Invocation::Help
        ));
        assert!(matches!(
            Cli::parse([OsString::from("--help"), OsString::from("target")])
                .expect("parse targets"),
            Invocation::Targets { .. }
        ));
    }

    #[test]
    fn accepts_one_separator_and_rejects_empty_target_lists() {
        assert!(Cli::parse([OsString::from("--"), OsString::from("target")]).is_ok());
        assert!(Cli::parse([]).is_err());
        assert!(Cli::parse([OsString::from("--")]).is_err());
    }

    #[test]
    fn parses_an_absolute_local_handler_before_targets() {
        assert!(matches!(
            Cli::parse([
                OsString::from("--local-handler"),
                OsString::from("/run/app-bin/opener"),
                OsString::from("--"),
                OsString::from("/tmp/file"),
            ])
            .expect("parse local handler"),
            Invocation::Targets {
                local_handler: Some(handler),
                targets,
            } if handler == Path::new("/run/app-bin/opener")
                && targets == [OsString::from("/tmp/file")]
        ));
        assert!(Cli::parse([
            OsString::from("--local-handler"),
            OsString::from("relative-handler"),
            OsString::from("/tmp/file"),
        ])
        .is_err());
        assert!(matches!(
            Cli::parse([
                OsString::from("--local-handler"),
                OsString::from("/run/app-bin/opener"),
                OsString::from("--"),
                OsString::from("--help"),
            ])
            .expect("parse help after internal options"),
            Invocation::Help
        ));
    }

    #[test]
    fn routes_local_paths_and_file_uris_to_the_handler_in_mixed_order() {
        let routes = [
            "https://example.invalid/path",
            "/tmp/a/../b",
            "file://localhost/tmp/a%20b",
        ]
        .into_iter()
        .map(|target| Cli::route_target(OsString::from(target), true).expect("route target"))
        .collect::<Vec<_>>();
        assert!(matches!(
            &routes[0],
            TargetRoute::Portal(OpenTarget::Uri(uri)) if uri == "https://example.invalid/path"
        ));
        assert!(matches!(
            &routes[1],
            TargetRoute::LocalHandler(path) if path == Path::new("/tmp/b")
        ));
        assert!(matches!(
            &routes[2],
            TargetRoute::LocalHandler(path) if path == Path::new("/tmp/a b")
        ));
    }

    #[test]
    fn keeps_local_files_on_the_portal_without_a_handler_and_rejects_remote_file_uris() {
        assert!(matches!(
            Cli::route_target(OsString::from("/tmp/file"), false),
            Ok(TargetRoute::Portal(OpenTarget::LocalPath(path))) if path == Path::new("/tmp/file")
        ));
        assert!(Cli::route_target(OsString::from("file://remote/tmp/file"), true).is_err());
    }
}
