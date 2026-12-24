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
    optional_x11: bool,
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
        let inherited_display = Self::inherited_value(inherited, "DISPLAY").unwrap_or_default();
        let display_mode = phase
            .permissions
            .as_ref()
            .and_then(|permissions| permissions.get("display"))
            .map(String::as_str);
        let display_number = Self::display_number(display_mode, inherited_display)?;
        let display = if display_mode == Some("wayland-x11") && display_number.is_empty() {
            ""
        } else {
            inherited_display
        };
        let xauthority = if display_number.is_empty() {
            None
        } else if display_mode == Some("wayland-x11") {
            Self::read_xauthority(inherited, user_id, home_path, &display_number)
                .ok()
                .flatten()
        } else {
            Self::read_xauthority(inherited, user_id, home_path, &display_number)?
        };
        Ok(Self {
            inherited,
            runtime_directory,
            uid: user_id.to_string(),
            display: display.to_owned(),
            display_number,
            optional_x11: display_mode == Some("wayland-x11"),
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

    pub(super) fn has_x11_display(&self) -> bool {
        !self.display_number.is_empty()
    }

    pub(super) fn x11_is_optional(&self) -> bool {
        self.optional_x11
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

    fn display_number(mode: Option<&str>, display: &str) -> Result<String> {
        match mode {
            Some("x11") => Self::parse_display_number(display),
            Some("wayland-x11") if display.is_empty() => Ok(String::new()),
            Some("wayland-x11") => Ok(Self::parse_display_number(display).unwrap_or_default()),
            _ => Ok(String::new()),
        }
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

#[cfg(test)]
mod tests {
    use super::Environment;

    #[test]
    fn hybrid_display_parses_the_x11_number() {
        assert_eq!(
            Environment::display_number(Some("wayland-x11"), ":88.1").unwrap(),
            "88"
        );
    }

    #[test]
    fn pure_wayland_does_not_require_an_x11_display() {
        assert_eq!(
            Environment::display_number(Some("wayland"), "").unwrap(),
            ""
        );
        assert_eq!(Environment::display_number(None, "").unwrap(), "");
    }

    #[test]
    fn remote_and_malformed_x11_display_names_are_rejected() {
        assert!(Environment::parse_display_number("host:88").is_err());
        assert!(Environment::parse_display_number(":bad").is_err());
        assert!(Environment::display_number(Some("x11"), "").is_err());
        assert_eq!(
            Environment::display_number(Some("wayland-x11"), "").unwrap(),
            ""
        );
        assert_eq!(
            Environment::display_number(Some("wayland-x11"), "host:88").unwrap(),
            ""
        );
    }
}
