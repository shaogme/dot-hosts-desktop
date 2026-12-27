use app_transfer::PreparedImport;
use std::ffi::OsString;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct WrapperPaths {
    pub(super) manifest: String,
    pub(super) bubblewrap: String,
    pub(super) proxy: String,
    pub(super) chooser: String,
    pub(super) wrapper_root: String,
    pub(super) niri: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct LauncherArguments {
    pub(super) application_arguments: Vec<OsString>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ParsedCommandLine {
    pub(super) paths: WrapperPaths,
    pub(super) arguments: LauncherArguments,
    pub(super) file_chooser_session_id: Option<String>,
}

#[derive(Debug)]
pub(super) struct PreparedArguments {
    pub(super) arguments: Vec<OsString>,
    pub(super) imports: Vec<PreparedImport>,
    pub(super) instance_import_names: Vec<String>,
}

#[derive(Debug)]
pub(super) struct AccountContext {
    pub(super) user_id: u32,
    pub(super) group_id: u32,
    pub(super) home_path: String,
    pub(super) runtime_directory: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ActiveRule {
    name: String,
    detail: Option<String>,
}

impl ActiveRule {
    pub(super) fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            detail: None,
        }
    }

    pub(super) fn label(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{} {detail}", self.name()),
            None => self.name().to_owned(),
        }
    }

    fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Debug)]
pub(super) struct StartupFailure {
    rule: ActiveRule,
    message: String,
}

impl StartupFailure {
    pub(super) fn new(rule: ActiveRule, message: impl ToString) -> Self {
        Self {
            rule,
            message: message.to_string(),
        }
    }

    pub(super) fn rule(&self) -> &ActiveRule {
        &self.rule
    }

    pub(super) fn safe_reason(&self) -> &'static str {
        if self.message.contains("overlapping grants after resolution") {
            "overlapping grants after resolution"
        } else if self.message.contains("mount boundary") {
            "mount boundary"
        } else if self.message.contains("conflicting grants") {
            "conflicting grants could not be verified"
        } else {
            "operation failed"
        }
    }
}
