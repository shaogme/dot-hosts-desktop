use crate::{portal::PortalClient, target::TargetResolver};
use std::{
    env,
    ffi::{OsStr, OsString},
};
use tracing::{debug, error};
use zbus::block_on;

const USAGE: &str = "Usage: xdg-open URI|FILE [URI|FILE ...]";
const MISSING_TARGET: &str = "expected at least one URI or file path";

enum Invocation {
    Help,
    Targets(Vec<OsString>),
}

impl Invocation {
    fn into_targets(self) -> Option<Vec<OsString>> {
        match self {
            Self::Help => None,
            Self::Targets(targets) => Some(targets),
        }
    }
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
        let Some(targets) = invocation.into_targets() else {
            println!("{USAGE}");
            return 0;
        };
        let target_count = targets.len();
        match block_on(Self::open_targets(targets)) {
            Ok(()) => 0,
            Err(_) => {
                error!(target_count, message = "Portal request failed");
                eprintln!("xdg-open: unable to open target through the desktop Portal");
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
        let targets = if arguments
            .first()
            .is_some_and(|value| value == OsStr::new("--"))
        {
            arguments.into_iter().skip(1).collect()
        } else {
            arguments
        };
        if targets.is_empty() {
            Err(MISSING_TARGET)
        } else {
            Ok(Invocation::Targets(targets))
        }
    }

    async fn open_targets(targets: Vec<OsString>) -> Result<(), String> {
        debug!(
            target_count = targets.len(),
            message = "Portal request started"
        );
        let portal = PortalClient::connect()
            .await
            .map_err(|error| format!("cannot connect to the desktop session: {error}"))?;
        for argument in targets {
            let target = TargetResolver::parse(argument)?;
            portal.open(target).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use std::ffi::OsString;

    #[test]
    fn help_is_special_only_as_the_only_argument() {
        assert!(Cli::parse([OsString::from("--help")])
            .expect("parse help")
            .into_targets()
            .is_none());
        assert!(Cli::parse([OsString::from("-h")])
            .expect("parse help")
            .into_targets()
            .is_none());
        assert!(
            Cli::parse([OsString::from("--help"), OsString::from("target")])
                .expect("parse targets")
                .into_targets()
                .is_some()
        );
    }

    #[test]
    fn accepts_one_separator_and_rejects_empty_target_lists() {
        assert!(Cli::parse([OsString::from("--"), OsString::from("target")]).is_ok());
        assert!(Cli::parse([]).is_err());
        assert!(Cli::parse([OsString::from("--")]).is_err());
    }
}
