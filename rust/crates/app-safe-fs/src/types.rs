use crate::path::FsRoot;
use rustix::{
    fd::OwnedFd,
    fs::{fchmod, Mode},
};
use std::io::Result;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileIdentity {
    pub device: u64,
    pub inode: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MountIdentity {
    pub id: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceNumber {
    pub major: u32,
    pub minor: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ObjectKind {
    RegularFile,
    Directory,
    CharacterDevice,
    Socket,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileMetadata {
    pub owner: u32,
    pub group: u32,
    pub mode: u32,
    pub link_count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PathExpectation {
    pub owner: Option<u32>,
    pub mode: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WalkOptions {
    pub allow_mount_crossing: bool,
    pub create_missing_directories: bool,
    pub require_directory: bool,
    pub readable: bool,
    pub expectation: PathExpectation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeEntry {
    pub name: Vec<u8>,
    pub kind: ObjectKind,
    pub identity: FileIdentity,
    pub mount: MountIdentity,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeInspection {
    pub root_mount: MountIdentity,
    pub entries: Vec<TreeEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VolumeRequest {
    pub domain: String,
    pub path: String,
    pub owner: u32,
    pub create: bool,
    pub mode: u32,
}

#[derive(Debug)]
pub struct VolumeHandle {
    descriptor: OwnedFd,
    path: String,
    identity: FileIdentity,
    mount: MountIdentity,
}

impl VolumeHandle {
    pub fn descriptor(&self) -> &OwnedFd {
        &self.descriptor
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn identity(&self) -> &FileIdentity {
        &self.identity
    }

    pub fn mount(&self) -> &MountIdentity {
        &self.mount
    }

    pub fn open(root: &FsRoot, request: &VolumeRequest) -> Result<Self> {
        let verified = root.walk(
            &request.path,
            WalkOptions {
                allow_mount_crossing: false,
                create_missing_directories: request.create,
                require_directory: true,
                readable: true,
                expectation: PathExpectation {
                    owner: Some(request.owner),
                    mode: None,
                },
            },
        )?;
        let directory = FsRoot::from_verified(&verified)?;
        directory.reject_submounts()?;
        fchmod(verified.descriptor(), Mode::from_raw_mode(request.mode))?;
        let path = verified.display_path().to_owned();
        let identity = verified.identity().clone();
        let mount = verified.mount().clone();
        Ok(Self {
            descriptor: verified.into_descriptor(),
            path,
            identity,
            mount,
        })
    }
}
