use rustix::fd::OwnedFd;
use serde::{Deserialize, Serialize};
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
    pub(super) registry: BTreeMap<String, ManagedEntry>,
    pub(super) fallback_command: Option<Vec<String>>,
    #[serde(rename = "clientCommand")]
    pub(super) client_command: Vec<String>,
    pub(super) capabilities: Capabilities,
}

pub(super) type RequestId = String;

pub(super) struct Candidate {
    pub(super) internal: String,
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

pub(super) type RequestPath = String;

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ChooserRequest {
    pub(super) app_id: String,
    pub(super) entry: String,
    pub(super) session_id: String,
    pub(super) request_id: String,
    pub(super) mode: String,
    pub(super) multiple: bool,
    pub(super) path: String,
    pub(super) result: RequestPath,
}
