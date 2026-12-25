mod file_chooser;
mod serve;

pub use serve::{Runner, RunnerError};

use app_instance_protocol::types::Invocation;
use std::{
    ffi::OsString,
    time::{Duration, SystemTime},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunnerArguments {
    pub bridge_socket_path: Option<String>,
    pub chooser_session_id: Option<String>,
    pub chooser_socket_path: Option<String>,
    pub chooser_roots: Vec<String>,
    pub command: Vec<OsString>,
    pub initial_arguments: Vec<OsString>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunnerLifecycleState {
    Connecting,
    StartingApplication,
    ServingRequests,
    WaitingForChildren,
    ShuttingDown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunnerState {
    pub state: RunnerLifecycleState,
    pub application_process_id: Option<u32>,
    pub active_forwarded_processes: Vec<u32>,
    pub application_exit_code: Option<i32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunnerTiming {
    pub startup_grace_period: Duration,
    pub request_poll_interval: Duration,
    pub child_wait_interval: Duration,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForwardedCommand {
    pub invocation: Invocation,
    pub command: Vec<OsString>,
    pub arguments: Vec<OsString>,
    pub received_at: SystemTime,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunnerStatus {
    pub state: RunnerLifecycleState,
    pub application_process_id: Option<u32>,
    pub active_forwarded_processes: Vec<u32>,
    pub application_exit_code: Option<i32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunnerErrorContext {
    pub socket_path: String,
    pub command_display: String,
    pub received_request_count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunnerLifecycle {
    pub started_at: SystemTime,
    pub ready_at: Option<SystemTime>,
    pub shutdown_started_at: Option<SystemTime>,
    pub accepted_request_count: u64,
    pub rejected_request_count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunnerChildState {
    pub process_id: u32,
    pub forwarded: bool,
    pub started_at: SystemTime,
    pub last_observed_at: SystemTime,
    pub exit_code: Option<i32>,
    pub standard_streams_redirected: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunnerProcessTree {
    pub primary_process_id: u32,
    pub forwarded_process_ids: Vec<u32>,
    pub live_process_count: usize,
    pub primary_exit_code: Option<i32>,
    pub bridge_closed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunnerProtocolState {
    pub version: u16,
    pub connection_ready: bool,
    pub last_acknowledgement: Option<u8>,
    pub closed_after_error: bool,
}
