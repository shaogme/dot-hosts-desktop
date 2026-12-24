use crate::target::OpenTarget;
use serde::ser::{Serialize, SerializeTuple, Serializer};
use std::{collections::HashMap, fs::File, os::fd::AsFd, path::Path, time::Duration};
use tracing::{debug, info};
use zbus::{
    connection::Builder,
    wire::{DynamicType, Fd, OwnedObjectPath, Signature, Variant},
    Connection, Result as ZbusResult,
};

struct PortalBody<'a, Target> {
    parent_window: &'a str,
    target: Target,
    options: HashMap<&'a str, Variant<'a>>,
    signature: &'static str,
}

impl<'a, Target> PortalBody<'a, Target> {
    fn new(parent_window: &'a str, target: Target, signature: &'static str) -> Self {
        Self {
            parent_window,
            target,
            options: HashMap::new(),
            signature,
        }
    }
}

impl<Target: Serialize> Serialize for PortalBody<'_, Target> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut body = serializer.serialize_tuple(3)?;
        body.serialize_element(&self.parent_window)?;
        body.serialize_element(&self.target)?;
        body.serialize_element(&self.options)?;
        body.end()
    }
}

impl<Target> DynamicType for PortalBody<'_, Target> {
    fn signature(&self) -> Signature {
        Signature::try_from(self.signature).expect("Portal method body signature is valid")
    }
}

const PORTAL_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const OPEN_URI_INTERFACE: &str = "org.freedesktop.portal.OpenURI";
const PORTAL_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct PortalClient {
    connection: Connection,
}

impl PortalClient {
    pub(super) async fn connect() -> ZbusResult<Self> {
        debug!(message = "connecting to desktop Portal");
        let connection = Builder::session()
            .method_timeout(PORTAL_TIMEOUT)
            .build()
            .await?;
        Ok(Self { connection })
    }

    pub(super) async fn open(&self, target: OpenTarget) -> Result<(), String> {
        match target {
            OpenTarget::Uri(uri) => self.open_uri(&uri).await,
            OpenTarget::LocalPath(path) => self.open_local_path(&path).await,
        }
    }

    async fn open_uri(&self, uri: &str) -> Result<(), String> {
        debug!(target_kind = "uri", message = "sending OpenURI request");
        let body = PortalBody::new("", uri, "ssa{sv}");
        let reply = self
            .connection
            .call_method(
                Some(PORTAL_NAME),
                PORTAL_PATH,
                Some(OPEN_URI_INTERFACE),
                "OpenURI",
                &body,
            )
            .await
            .map_err(|error| error.to_string())?;
        let _: (OwnedObjectPath,) = reply
            .body()
            .deserialize()
            .map_err(|error| error.to_string())?;
        info!(target_kind = "uri", message = "Portal request completed");
        Ok(())
    }

    async fn open_local_path(&self, path: &Path) -> Result<(), String> {
        debug!(target_kind = "local", message = "sending OpenFile request");
        let file = File::open(path).map_err(|error| format!("cannot open local file: {error}"))?;
        let metadata = file
            .metadata()
            .map_err(|error| format!("cannot inspect local file: {error}"))?;
        if !metadata.is_file() && !metadata.is_dir() {
            return Err("local path must refer to a regular file or directory".to_owned());
        }
        self.open_file(&file).await
    }

    async fn open_file(&self, file: &File) -> Result<(), String> {
        let descriptor = Fd::from(file.as_fd());
        let body = PortalBody::new("", descriptor, "sha{sv}");
        let reply = self
            .connection
            .call_method(
                Some(PORTAL_NAME),
                PORTAL_PATH,
                Some(OPEN_URI_INTERFACE),
                "OpenFile",
                &body,
            )
            .await
            .map_err(|error| error.to_string())?;
        let _: (OwnedObjectPath,) = reply
            .body()
            .deserialize()
            .map_err(|error| error.to_string())?;
        info!(target_kind = "local", message = "Portal request completed");
        Ok(())
    }
}
