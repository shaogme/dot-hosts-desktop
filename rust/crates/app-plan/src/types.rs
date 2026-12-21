use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum AccessMode {
    #[serde(rename = "ro")]
    ReadOnly,
    #[serde(rename = "rw")]
    ReadWrite,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Nullable<T> {
    Null(()),
    Value(T),
}

impl<T> Default for Nullable<T> {
    fn default() -> Self {
        Self::Null(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MountKind {
    Tmpfs,
    Kernel,
    Volume,
    Closure,
    Link,
    Generated,
    Grant,
    Socket,
    Executable,
    Device,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MountPresence {
    Required,
    Optional,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GrantKind {
    File,
    Directory,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GrantTarget {
    pub home: Nullable<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantSource {
    pub base: String,
    pub path: String,
    pub kind: GrantKind,
    pub mode: AccessMode,
    pub purpose: String,
    pub reason: String,
    pub share: Nullable<String>,
    pub target: GrantTarget,
    pub device: Nullable<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConflictGrant {
    pub ids: Vec<String>,
    pub source: GrantSource,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Gamepad {
    pub event: String,
    pub serial: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepeatOpenStrategy {
    ReuseSandbox,
    ActivateWindow,
    Independent,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepeatOpenPlan {
    pub strategy: RepeatOpenStrategy,
    #[serde(default)]
    pub window_app_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstancePlan {
    pub runner: String,
    pub key: String,
    pub commands: Vec<Vec<String>>,
    pub active_key: String,
    pub nix_store: String,
    pub runtime_roots: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum MountSource {
    Grant(GrantSource),
    Text(String),
    Null(()),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    pub id: String,
    pub owner: String,
    pub kind: MountKind,
    pub source: MountSource,
    pub target: String,
    pub access: AccessMode,
    pub reason: String,
    pub presence: MountPresence,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PhaseKind {
    Run,
    Bootstrap,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhasePlan {
    pub version: u32,
    pub id: String,
    pub entry: String,
    pub domain: String,
    pub phase: PhaseKind,
    pub capabilities: Vec<String>,
    pub descriptors: Vec<String>,
    pub namespaces: Vec<String>,
    pub mounts: Vec<Mount>,
    pub environment: BTreeMap<String, String>,
    pub cwd: String,
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_entry_count: Option<u32>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub repeat_open: Option<RepeatOpenPlan>,
    #[serde(default)]
    pub required: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub selected: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub permissions: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub reasons: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub grants: Option<BTreeMap<String, GrantSource>>,
    #[serde(default)]
    pub deny: Option<Vec<String>>,
    #[serde(default)]
    pub gamepad: Nullable<Gamepad>,
    #[serde(default)]
    pub schemes: Option<Vec<String>>,
    #[serde(default)]
    pub transfers: Option<Vec<String>>,
    #[serde(default)]
    pub bypass_gid: Nullable<u32>,
    #[serde(default)]
    pub home_dirs: Option<Vec<String>>,
    #[serde(default)]
    pub services: Option<BTreeMap<String, Vec<String>>>,
    #[serde(default)]
    pub alias_commands: Option<BTreeMap<String, Vec<String>>>,
    #[serde(default)]
    pub package_environment: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub instance: Nullable<InstancePlan>,
    #[serde(default)]
    pub seccomp: Nullable<String>,
    #[serde(default)]
    pub conflict_grants: Option<Vec<ConflictGrant>>,
    #[serde(default)]
    pub generation: Option<String>,
    #[serde(default)]
    pub roots: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawManifest {
    pub run: PhasePlan,
    #[serde(default)]
    pub bootstrap: Option<PhasePlan>,
}
