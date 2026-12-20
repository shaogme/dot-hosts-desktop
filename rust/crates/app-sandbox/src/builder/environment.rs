use app_plan::PhasePlan;
use app_safe_fs::XauthorityRecord;
use rustix::system::uname;
use std::io::{Error, ErrorKind, Result};

pub(super) struct Environment<'a> {
    inherited: &'a [(String, String)],
    runtime_directory: String,
    uid: String,
    display: String,
    display_number: String,
    xauthority: Option<XauthorityRecord>,
}

impl<'a> Environment<'a> {
    pub(super) fn new(
        phase: &PhasePlan,
        inherited: &'a [(String, String)],
        user_id: u32,
        home_path: &str,
        runtime_directory: String,
    ) -> Result<Self> {
        let display = Self::inherited_value(inherited, "DISPLAY").unwrap_or_default();
        let display_number = if phase.permissions.as_ref().is_some_and(|permissions| {
            permissions
                .get("display")
                .is_some_and(|value| value == "x11")
        }) {
            Self::parse_display_number(display)?
        } else {
            String::new()
        };
        let xauthority = if display_number.is_empty() {
            None
        } else {
            Self::read_xauthority(inherited, user_id, home_path, &display_number)?
        };
        Ok(Self {
            inherited,
            runtime_directory,
            uid: user_id.to_string(),
            display: display.to_owned(),
            display_number,
            xauthority,
        })
    }

    pub(super) fn inherited(&self, name: &str) -> Option<&str> {
        Self::inherited_value(self.inherited, name)
    }

    pub(super) fn runtime_directory(&self) -> &str {
        &self.runtime_directory
    }

    pub(super) fn has_xauthority(&self) -> bool {
        self.xauthority.is_some()
    }

    pub(super) fn xauthority(&self) -> Option<&XauthorityRecord> {
        self.xauthority.as_ref()
    }

    pub(super) fn expand(&self, value: &str) -> String {
        value
            .replace("@uid@", &self.uid)
            .replace("@number@", &self.display_number)
            .replace("@display@", &self.display)
    }

    fn inherited_value<'b>(environment: &'b [(String, String)], name: &str) -> Option<&'b str> {
        environment
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.as_str())
    }

    fn parse_display_number(display: &str) -> Result<String> {
        let number = display
            .strip_prefix(':')
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "local DISPLAY required"))?;
        let (number, screen) = match number.split_once('.') {
            Some((number, screen)) => (number, screen),
            None => (number, "0"),
        };
        if number.is_empty()
            || !number.bytes().all(|byte| byte.is_ascii_digit())
            || screen.is_empty()
            || !screen.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "local DISPLAY required",
            ));
        }
        Ok(number.to_owned())
    }

    fn read_xauthority(
        inherited: &[(String, String)],
        user_id: u32,
        home_path: &str,
        display_number: &str,
    ) -> Result<Option<XauthorityRecord>> {
        let hostname = uname().nodename().to_string_lossy().into_owned();
        if let Some(path) = Self::inherited_value(inherited, "XAUTHORITY") {
            return XauthorityRecord::read_for_display(path, display_number, &hostname, user_id)
                .map(Some)
                .map_err(|error| {
                    if error.kind() == ErrorKind::NotFound {
                        Error::new(
                            ErrorKind::NotFound,
                            format!("XAUTHORITY file not found: {path}"),
                        )
                    } else {
                        error
                    }
                });
        }
        match XauthorityRecord::read_for_display(
            &format!("{home_path}/.Xauthority"),
            display_number,
            &hostname,
            user_id,
        ) {
            Ok(record) => Ok(Some(record)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}
