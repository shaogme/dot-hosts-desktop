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
    #[serde(rename = "document-portal")]
    DocumentPortal,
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
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum BusBackendAddress {
    Session,
    Unix { address: String },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusBackend {
    pub name: String,
    pub address: BusBackendAddress,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct BusNamePattern {
    pub kind: String,
    pub base: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BusNameSelector {
    Exact { base: String },
    Namespace { base: String },
    PidId { base: String },
    Unique {},
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialOrd, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BusActivationRule {
    Exact { base: String, backend: String },
    Namespace { base: String, backend: String },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusActivation {
    pub start: Vec<BusActivationRule>,
    pub list: Vec<BusActivationRule>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct BusPathPattern {
    pub kind: String,
    pub value: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusRoute {
    pub name: BusNamePattern,
    pub backend: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusAlias {
    pub backend: String,
    pub source: String,
    pub visible: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusMethodRule {
    pub name: BusNameSelector,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<BusPathPattern>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusClientBroadcastSignalRule {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<BusPathPattern>,
    pub interface: String,
    pub member: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusInboundRule {
    pub sender: BusNameSelector,
    pub destination: BusNameSelector,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<BusPathPattern>,
    pub interface: String,
    pub member: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusPeerMessageRule {
    pub sender: BusNameSelector,
    pub destination: BusNameSelector,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<BusPathPattern>,
    pub interface: String,
    pub member: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusBackendInboundPolicy {
    pub method_calls: Vec<BusInboundRule>,
    pub unicast_signals: Vec<BusInboundRule>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusPeerInboundPolicy {
    pub method_calls: Vec<BusPeerMessageRule>,
    pub unicast_signals: Vec<BusPeerMessageRule>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusInboundPolicy {
    pub backend: BusBackendInboundPolicy,
    pub peer: BusPeerInboundPolicy,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BusProxyPolicy {
    pub see: Vec<BusNameSelector>,
    pub talk: Vec<BusNameSelector>,
    pub activation: BusActivation,
    pub own: Vec<BusNamePattern>,
    pub client_calls: Vec<BusMethodRule>,
    pub backend_broadcast_signals: Vec<BusMethodRule>,
    pub client_broadcast_signals: Vec<BusClientBroadcastSignalRule>,
    pub inbound: BusInboundPolicy,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusProxyPlan {
    pub backends: Vec<BusBackend>,
    pub default_backend: String,
    pub routes: Vec<BusRoute>,
    pub deny: Vec<BusNamePattern>,
    pub aliases: Vec<BusAlias>,
    pub policy: BusProxyPolicy,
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
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Off,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    Json,
    Text,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoggingPlan {
    pub enabled: bool,
    pub max_bytes: u64,
    pub level: LogLevel,
    pub format: LogFormat,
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
    pub bus_proxy: Nullable<BusProxyPlan>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logging: Option<LoggingPlan>,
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
