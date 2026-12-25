use rustix::fd::OwnedFd;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;

pub const PROTOCOL_VERSION: u16 = 4;
pub const MAX_FRAME_SIZE: usize = 1024 * 1024;
pub const MAX_IMPORT_DESCRIPTORS: usize = 32;
pub const OUTPUT_DESCRIPTORS: usize = 2;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileChooserInvocation {
    pub version: u16,
    pub app_id: String,
    pub entry: String,
    pub session_id: String,
    pub request_id: String,
    pub mode: String,
    pub multiple: bool,
    pub path: String,
    pub result: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileChooserCompletion {
    pub version: u16,
    pub status: i32,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Invocation {
    pub version: u16,
    pub command: Vec<String>,
    pub arguments: Vec<String>,
    pub imports: Vec<String>,
    #[serde(rename = "captureOutput")]
    pub capture_output: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BridgeInvocation {
    pub version: u16,
    pub command: Vec<String>,
    pub arguments: Vec<String>,
    #[serde(rename = "captureOutput")]
    pub capture_output: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecodedInvocation {
    pub command: Vec<OsString>,
    pub arguments: Vec<OsString>,
    pub imports: Vec<String>,
    pub capture_output: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecodedBridgeInvocation {
    pub command: Vec<OsString>,
    pub arguments: Vec<OsString>,
    pub capture_output: bool,
}

#[derive(Debug)]
pub struct BridgeMessage {
    pub invocation: BridgeInvocation,
    pub output_descriptors: Vec<OwnedFd>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Acknowledgement {
    Rejected,
    Accepted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrameHeader {
    pub payload_length: u32,
}

#[derive(Debug)]
pub struct DescriptorBatch {
    pub import_names: Vec<String>,
    pub descriptors: Vec<OwnedFd>,
}

#[derive(Debug)]
pub struct RequestMessage {
    pub invocation: Invocation,
    pub import_descriptors: Vec<OwnedFd>,
    pub output_descriptors: Vec<OwnedFd>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProtocolLimits {
    pub maximum_payload_bytes: usize,
    pub maximum_import_descriptors: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProtocolVersion {
    pub current: u16,
    pub peer: u16,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProtocolPeer {
    pub process_id: u32,
    pub user_id: u32,
    pub group_id: u32,
    pub protocol_version: u16,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvocationMetadata {
    pub command_count: usize,
    pub argument_count: usize,
    pub import_count: usize,
    pub payload_bytes: usize,
    pub received_file_descriptors: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProtocolCapabilities {
    pub supports_import_descriptors: bool,
    pub preserves_non_utf8_argv: bool,
    pub maximum_frame_bytes: usize,
    pub maximum_import_descriptors: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RequestValidationState {
    pub version_checked: bool,
    pub command_checked: bool,
    pub argument_encoding_checked: bool,
    pub import_names_checked: bool,
    pub descriptor_count_checked: bool,
}
