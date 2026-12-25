use app_instance_host::InstancePaths;
use app_plan::{AccessMode, BusProxyPlan, MountKind, PhasePlan};
use app_safe_fs::{FileIdentity, MountIdentity, ResolvedGrantSet};
use app_transfer::ImportedFile;
use rustix::fd::OwnedFd;
use std::ffi::OsString;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionMode {
    Isolated,
    InteractiveTerminal,
}

#[derive(Debug)]
pub struct OpenMountSource {
    pub descriptor: OwnedFd,
    pub identity: FileIdentity,
    pub mount: MountIdentity,
    pub access: AccessMode,
    pub source_path: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MountOperation {
    pub kind: MountKind,
    pub source: Option<String>,
    pub target: String,
    pub access: AccessMode,
    pub owner: String,
}

#[derive(Debug)]
pub struct DataDescriptor {
    pub descriptor: OwnedFd,
    pub target: String,
    pub read_only: bool,
    pub source_identity: Option<FileIdentity>,
}

#[derive(Debug)]
pub struct ImportedDescriptor {
    pub descriptor: OwnedFd,
    pub target_path: String,
}

#[derive(Debug)]
pub struct InstanceDescriptors {
    pub bridge: OwnedFd,
    pub inbox: Option<OwnedFd>,
    pub runtime_directory: String,
}

#[derive(Debug)]
pub struct FileChooserDescriptors {
    pub directory: OwnedFd,
    pub session_id: String,
}

#[derive(Debug)]
pub struct BubblewrapRequest {
    pub phase: PhasePlan,
    pub command: Vec<OsString>,
    pub arguments: Vec<OsString>,
    pub home_path: String,
    pub runtime_directory: String,
    pub user_id: u32,
    pub group_id: u32,
    pub inherited_environment: Vec<(String, String)>,
    pub proxy_socket: Option<String>,
    pub imports: Vec<ImportedDescriptor>,
    pub instance: Option<InstanceDescriptors>,
    pub file_chooser: Option<FileChooserDescriptors>,
    pub grants: ResolvedGrantSet,
}

#[derive(Debug)]
pub struct BubblewrapArgs {
    pub arguments: Vec<OsString>,
    pub passed_descriptors: Vec<OwnedFd>,
    pub data_descriptors: Vec<DataDescriptor>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProxySettings {
    pub executable: String,
    pub bus_proxy: BusProxyPlan,
    pub managed_app_id: String,
    pub managed_app_entry: String,
    pub managed_app_session_id: Option<String>,
    pub timeout_millis: u64,
}

#[derive(Debug)]
pub struct SandboxInvocation {
    pub executable: String,
    pub arguments: Vec<OsString>,
    pub environment: Vec<(String, String)>,
    pub current_directory: String,
    pub passed_descriptors: Vec<OwnedFd>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeMountSet {
    pub mounts: Vec<MountOperation>,
    pub imported_files: Vec<ImportedFile>,
    pub instance_paths: Option<InstancePaths>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SandboxLimits {
    pub maximum_mount_count: usize,
    pub maximum_argument_bytes: usize,
    pub maximum_environment_entries: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GraphicsSysfsMounts {
    pub render_device: String,
    pub sysfs_node: String,
    pub physical_device: String,
    pub pci_device_link: Option<String>,
    pub driver_link: Option<String>,
}
