mod gc_roots;
mod inbox;
mod manager;

pub use manager::{ClaimOutcome, HostError, InstanceManager};

use app_plan::PhasePlan;
use rustix::fd::OwnedFd;
use std::{ffi::OsString, time::Duration};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstancePaths {
    pub runtime_directory: String,
    pub instance_directory: String,
    pub lock_path: String,
    pub request_socket_path: String,
    pub bridge_socket_path: String,
    pub inbox_path: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostLimits {
    pub maximum_pending_requests: usize,
    pub lock_timeout: Duration,
    pub bridge_poll_interval: Duration,
}

#[derive(Debug)]
pub struct ClaimRequest {
    pub runtime_directory: String,
    pub phase: PhasePlan,
    pub wrapper_root: String,
    pub command: Vec<OsString>,
    pub arguments: Vec<OsString>,
    pub import_names: Vec<String>,
    pub descriptors: Vec<OwnedFd>,
    pub output_descriptors: Vec<OwnedFd>,
    pub user_id: u32,
    pub limits: HostLimits,
}
