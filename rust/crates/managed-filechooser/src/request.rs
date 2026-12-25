use crate::types::{Capabilities, PortalArguments};
use std::io::{Error, ErrorKind, Result};

const PORTAL_ARGUMENT_COUNT: usize = 7;

pub(super) struct PortalArgumentParser;

impl PortalArgumentParser {
    pub(super) fn parse(values: &[String]) -> Result<PortalArguments> {
        if values.len() < PORTAL_ARGUMENT_COUNT {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "expected seven portal arguments",
            ));
        }
        // termfilechooser appends expanded TERMCMD words after the portal fields.
        let values = &values[..PORTAL_ARGUMENT_COUNT];
        let multiple = Self::parse_flag(&values[0], "multiple")?;
        let directory = Self::parse_flag(&values[1], "directory")?;
        let save = Self::parse_flag(&values[2], "save")?;
        let debug = Self::parse_flag(&values[5], "debug")?;
        if values[3..].iter().any(|value| value.contains('\0')) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "portal arguments contain a NUL byte",
            ));
        }
        Ok(PortalArguments {
            multiple,
            directory,
            save,
            initial_path: values[3].clone(),
            output_path: values[4].clone(),
            debug,
            app_id: values[6].clone(),
        })
    }

    fn parse_flag(value: &str, name: &str) -> Result<bool> {
        match value {
            "0" => Ok(false),
            "1" => Ok(true),
            _ => Err(Error::new(
                ErrorKind::InvalidInput,
                format!("{name} flag must be 0 or 1"),
            )),
        }
    }
}

pub(super) struct RequestValidator;

impl RequestValidator {
    pub(super) fn validate(request: &PortalArguments, capabilities: &Capabilities) -> Result<()> {
        if request.multiple && !capabilities.multiple {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "backend does not support multiple selection",
            ));
        }
        if request.directory && !capabilities.directory {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "backend does not support directory selection",
            ));
        }
        if request.save && !capabilities.save {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "backend does not support SaveFile",
            ));
        }
        if (request.directory && request.save)
            || (request.directory && request.multiple)
            || (request.save && request.multiple)
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "unsupported FileChooser mode combination",
            ));
        }
        Ok(())
    }

    pub(super) fn validate_result_count(request: &PortalArguments, count: usize) -> Result<()> {
        if count == 0 || (!request.multiple && count != 1) || (request.save && count != 1) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "chooser returned an invalid result count",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{PortalArgumentParser, RequestValidator};
    use crate::types::{Capabilities, PortalArguments};
    use std::io::ErrorKind;

    fn values() -> Vec<String> {
        [
            "0",
            "0",
            "0",
            "/home/app",
            "/tmp/portal-output",
            "0",
            "demo",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    }

    fn capabilities() -> Capabilities {
        Capabilities {
            multiple: true,
            directory: true,
            save: true,
            initial_directory: true,
        }
    }

    #[test]
    fn requires_seven_arguments_and_binary_flags() {
        assert!(PortalArgumentParser::parse(&values()).is_ok());
        assert_eq!(
            PortalArgumentParser::parse(&values()[..6])
                .expect_err("short argument list must fail")
                .kind(),
            ErrorKind::InvalidInput
        );
        let mut invalid = values();
        invalid[2] = "yes".to_owned();
        assert!(PortalArgumentParser::parse(&invalid).is_err());
    }

    #[test]
    fn ignores_terminal_command_words_after_portal_arguments() {
        let mut arguments = values();
        arguments.extend([
            "/nix/store/rio/bin/rio".to_owned(),
            "--app-id=termfilechooser".to_owned(),
            "--title-placeholder=termfilechooser".to_owned(),
            "-e".to_owned(),
        ]);

        let request = PortalArgumentParser::parse(&arguments)
            .expect("trailing terminal command words must not change portal fields");
        assert_eq!(request.app_id, "demo");
        assert_eq!(request.initial_path, "/home/app");
    }

    #[test]
    fn validates_capabilities_and_incompatible_modes() {
        let mut request = PortalArguments {
            multiple: true,
            directory: false,
            save: false,
            initial_path: "/home/app".to_owned(),
            output_path: "/tmp/result".to_owned(),
            debug: false,
            app_id: "demo".to_owned(),
        };
        assert!(RequestValidator::validate(&request, &capabilities()).is_ok());
        request.directory = true;
        assert_eq!(
            RequestValidator::validate(&request, &capabilities())
                .expect_err("directory and multiple are incompatible")
                .kind(),
            ErrorKind::InvalidInput
        );
        let mut capabilities = capabilities();
        capabilities.multiple = false;
        request.directory = false;
        assert_eq!(
            RequestValidator::validate(&request, &capabilities)
                .expect_err("unsupported capabilities must fail")
                .kind(),
            ErrorKind::Unsupported
        );
    }

    #[test]
    fn validates_single_multiple_and_save_result_counts() {
        let single = PortalArguments {
            multiple: false,
            directory: false,
            save: false,
            initial_path: "/home/app".to_owned(),
            output_path: "/tmp/result".to_owned(),
            debug: false,
            app_id: "demo".to_owned(),
        };
        assert!(RequestValidator::validate_result_count(&single, 1).is_ok());
        assert!(RequestValidator::validate_result_count(&single, 2).is_err());
        assert!(RequestValidator::validate_result_count(&single, 0).is_err());

        let multiple = PortalArguments {
            multiple: true,
            ..single
        };
        assert!(RequestValidator::validate_result_count(&multiple, 2).is_ok());
        assert!(RequestValidator::validate_result_count(&multiple, 0).is_err());

        let save = PortalArguments {
            multiple: true,
            save: true,
            ..multiple
        };
        assert!(RequestValidator::validate_result_count(&save, 2).is_err());
    }
}
