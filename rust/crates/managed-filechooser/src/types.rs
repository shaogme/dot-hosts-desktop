use rustix::fd::OwnedFd;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub(super) internal: String,
    pub(super) base: String,
    pub(super) path: String,
    pub(super) mode: String,
    pub(super) kind: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct ManagedEntry {
    #[serde(rename = "appId")]
    pub(super) app_id: String,
    pub(super) entry: String,
    pub(super) domain: String,
    pub(super) home: String,
    pub(super) grants: Vec<Grant>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Capabilities {
    pub(super) multiple: bool,
    pub(super) directory: bool,
    pub(super) save: bool,
    pub(super) initial_directory: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct DispatcherConfig {
    pub(super) version: u32,
    pub(super) result_path_namespace: String,
    pub(super) registry: BTreeMap<String, ManagedEntry>,
    pub(super) fallback_command: Option<Vec<String>>,
    pub(super) capabilities: Capabilities,
}

pub(super) type RequestId = String;

pub(super) struct CallerPath(pub(super) String);

pub(super) struct Candidate {
    pub(super) root: String,
    pub(super) suffix: String,
    pub(super) mode: String,
}

pub(super) struct LeafLocation {
    pub(super) parent: OwnedFd,
    pub(super) name: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FileIdentity {
    pub(super) device: u64,
    pub(super) inode: u64,
}

pub(super) type AppId = String;

#[derive(Debug)]
pub(super) struct PortalArguments {
    pub(super) multiple: bool,
    pub(super) directory: bool,
    pub(super) save: bool,
    pub(super) initial_path: String,
    pub(super) output_path: String,
    pub(super) debug: bool,
    pub(super) app_id: AppId,
}

#[derive(Clone, Copy)]
pub(super) enum ChooserMode {
    Open,
    Directory,
    Save,
}

impl ChooserMode {
    pub(super) fn from_portal(request: &PortalArguments) -> Self {
        if request.save {
            Self::Save
        } else if request.directory {
            Self::Directory
        } else {
            Self::Open
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Directory => "directory",
            Self::Save => "save",
        }
    }
}
