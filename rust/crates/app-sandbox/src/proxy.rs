use crate::types::ProxySettings;
use app_plan::BusBackendAddress;
use app_safe_fs::{FsRoot, ObjectKind, PathExpectation, WalkOptions};
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fd::{AsRawFd, BorrowedFd},
    io::{fcntl_setfd, read, FdFlags},
    pipe::pipe,
};
use serde_json::{json, to_vec, Value};
use std::{
    fs::{remove_dir_all, OpenOptions},
    io::Write,
    io::{Error, ErrorKind, Result},
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    process::{id, Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_PROXY_DIRECTORY: AtomicU64 = AtomicU64::new(0);

pub type ProxyError = Error;

pub struct BusProxy {
    child: Child,
    directory: String,
    socket_path: String,
}

impl BusProxy {
    pub fn start(
        settings: ProxySettings,
        runtime_directory: &str,
        owner: u32,
    ) -> Result<Option<Self>> {
        let directory = Self::create_directory(runtime_directory, owner)?;
        let socket_path = format!("{directory}/bus");
        let config_path = format!("{directory}/proxy.json");
        let config = Self::configuration(&settings, runtime_directory, &socket_path);
        if let Err(error) = Self::write_config(&config_path, &config) {
            let _ = remove_dir_all(directory);
            return Err(error);
        }
        let (read_descriptor, write_descriptor) = match pipe() {
            Ok(descriptors) => descriptors,
            Err(error) => {
                let _ = remove_dir_all(directory);
                return Err(error.into());
            }
        };
        let mut command = Command::new(&settings.executable);
        command
            .arg(format!("--config={config_path}"))
            .arg(format!("--fd={}", write_descriptor.as_raw_fd()))
            .env_clear()
            .env("MANAGED_APP_ID", &settings.managed_app_id)
            .env("MANAGED_APP_ENTRY", &settings.managed_app_entry)
            .stdin(Stdio::null());
        if let Some(session_id) = &settings.managed_app_session_id {
            command.env("MANAGED_APP_SESSION_ID", session_id);
        }
        let raw_write_descriptor = write_descriptor.as_raw_fd();
        // The proxy readiness protocol needs the write end to survive exec; all other descriptors stay close-on-exec.
        unsafe {
            command.pre_exec(move || {
                fcntl_setfd(
                    BorrowedFd::borrow_raw(raw_write_descriptor),
                    FdFlags::empty(),
                )
                .map_err(Error::from)
            });
        }
        let child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = remove_dir_all(directory);
                return Err(error);
            }
        };
        drop(write_descriptor);
        let mut poll_descriptor = [PollFd::new(&read_descriptor, PollFlags::IN)];
        let ready = poll(
            &mut poll_descriptor,
            Some(&Timespec {
                tv_sec: i64::try_from(settings.timeout_millis / 1000).unwrap_or(i64::MAX),
                tv_nsec: i64::try_from((settings.timeout_millis % 1000) * 1_000_000)
                    .unwrap_or(i64::MAX),
            }),
        );
        let mut byte = [0_u8; 1];
        let ready_byte = match ready {
            Ok(count) if count > 0 => read(&read_descriptor, &mut byte).unwrap_or(0) > 0,
            Ok(_) | Err(_) => false,
        };
        if !ready_byte {
            let mut child = child;
            let _ = child.kill();
            let _ = child.wait();
            let _ = remove_dir_all(directory);
            return Err(Error::new(ErrorKind::TimedOut, "bus proxy unavailable"));
        }
        if let Err(error) = Self::validate_socket(&socket_path, owner) {
            let mut child = child;
            let _ = child.kill();
            let _ = child.wait();
            let _ = remove_dir_all(directory);
            return Err(error);
        }
        Ok(Some(Self {
            child,
            directory,
            socket_path,
        }))
    }

    fn configuration(
        settings: &ProxySettings,
        runtime_directory: &str,
        socket_path: &str,
    ) -> Value {
        let plan = &settings.bus_proxy;
        let backends = plan
            .backends
            .iter()
            .map(|backend| {
                let address = match &backend.address {
                    BusBackendAddress::Session => {
                        format!("unix:path={runtime_directory}/bus")
                    }
                    BusBackendAddress::Unix { address } => address.clone(),
                };
                json!({ "name": backend.name, "address": address })
            })
            .collect::<Vec<_>>();
        json!({
            "version": 1,
            "backends": backends,
            "proxies": [{
                "name": "session",
                "listener": { "kind": "path", "path": socket_path },
                "mode": "filter",
                "default_backend": plan.default_backend,
                "auth_identity": "proxy",
                "routes": plan.routes,
                "deny": plan.deny,
                "aliases": plan.aliases,
                "policy": plan.policy,
            }],
        })
    }

    fn write_config(config_path: &str, config: &Value) -> Result<()> {
        let bytes = to_vec(config).map_err(Error::other)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(config_path)?;
        file.write_all(&bytes)?;
        file.sync_all()
    }

    pub fn socket_path(&self) -> &str {
        &self.socket_path
    }

    pub fn stop(mut self) -> Result<()> {
        self.stop_child()?;
        remove_dir_all(&self.directory)
    }

    fn create_directory(runtime_directory: &str, owner: u32) -> Result<String> {
        let runtime = FsRoot::open_absolute(runtime_directory, Some(owner))?;
        let attempt = NEXT_PROXY_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let name = format!(".managed-bus-{}-{attempt}", id());
        let directory = runtime.walk(
            &name,
            WalkOptions {
                allow_mount_crossing: false,
                create_missing_directories: true,
                require_directory: true,
                readable: true,
                expectation: PathExpectation {
                    owner: Some(owner),
                    mode: Some(0o700),
                },
            },
        )?;
        Ok(directory.display_path().to_owned())
    }

    fn validate_socket(socket_path: &str, owner: u32) -> Result<()> {
        let parent_end = socket_path.rfind('/').ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidInput,
                "proxy socket path must be absolute",
            )
        })?;
        let parent_path = &socket_path[..parent_end];
        let socket_name = &socket_path[parent_end + 1..];
        let parent = FsRoot::open_absolute(parent_path, Some(owner))?;
        let socket = parent.walk(
            socket_name,
            WalkOptions {
                allow_mount_crossing: true,
                create_missing_directories: false,
                require_directory: false,
                readable: false,
                expectation: PathExpectation {
                    owner: Some(owner),
                    mode: None,
                },
            },
        )?;
        if socket.kind() != &ObjectKind::Socket {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "invalid bus proxy socket",
            ));
        }
        Ok(())
    }

    fn stop_child(&mut self) -> Result<()> {
        if self.child.try_wait()?.is_none() {
            self.child.kill()?;
        }
        self.child.wait().map(|_| ())
    }
}

impl Drop for BusProxy {
    fn drop(&mut self) {
        let _ = self.stop_child();
        let _ = remove_dir_all(&self.directory);
    }
}

#[cfg(test)]
mod tests {
    use super::BusProxy;
    use crate::types::ProxySettings;
    use app_plan::BusProxyPlan;
    use serde_json::{from_value, json};

    #[test]
    fn serializes_multiple_backends_and_routes_as_proxy_v1() {
        let bus_proxy: BusProxyPlan = from_value(json!({
            "backends": [
                {"name": "session", "address": {"kind": "session"}},
                {"name": "container", "address": {"kind": "unix", "address": "unix:path=/run/container/bus"}}
            ],
            "defaultBackend": "session",
            "routes": [{
                "name": {"kind": "namespace", "base": "org.example.Container"},
                "backend": "container"
            }],
            "deny": [],
            "aliases": [],
            "policy": {
                "see": [],
                "talk": [],
                "activation": {
                    "start": [{"kind": "exact", "base": "org.freedesktop.portal.Desktop", "backend": "session"}],
                    "list": [{"kind": "namespace", "base": "org.example.Container", "backend": "container"}]
                },
                "own": [],
                "client_calls": [],
                "backend_broadcast_signals": [{
                    "name": {"kind": "namespace", "base": "org.example.Event"}
                }],
                "client_broadcast_signals": [{
                    "path": {"kind": "exact", "value": "/com/canonical/dbusmenu"},
                    "interface": "com.canonical.dbusmenu",
                    "member": "LayoutUpdated"
                }],
                "inbound": {
                    "backend": {
                        "method_calls": [{
                            "sender": {"kind": "unique"},
                            "destination": {"kind": "namespace", "base": "org.example.Client"},
                            "path": {"kind": "exact", "value": "/org/example/Client"},
                            "interface": "org.example.Client",
                            "member": "OpenURL"
                        }],
                        "unicast_signals": [{
                            "sender": {"kind": "exact", "base": "org.example.Service"},
                            "destination": {"kind": "unique"},
                            "interface": "org.example.Service",
                            "member": "Changed"
                        }]
                    },
                    "peer": {
                        "method_calls": [{
                            "sender": {"kind": "unique"},
                            "destination": {"kind": "namespace", "base": "org.example.Peer"},
                            "path": {"kind": "exact", "value": "/org/example/Peer"},
                            "interface": "org.example.Peer1",
                            "member": "Launch",
                            "signature": "a{sv}"
                        }],
                        "unicast_signals": []
                    }
                }
            }
        }))
        .expect("typed bus proxy plan");
        let settings = ProxySettings {
            executable: "/nix/store/proxy/bin/xdg-dbus-proxy".to_owned(),
            bus_proxy,
            managed_app_id: "fixture".to_owned(),
            managed_app_entry: "app".to_owned(),
            managed_app_session_id: None,
            timeout_millis: 10_000,
        };
        let config = BusProxy::configuration(
            &settings,
            "/run/user/1000",
            "/run/user/1000/.managed-bus-1-0/bus",
        );

        assert_eq!(config["version"], 1);
        assert_eq!(config["proxies"][0]["auth_identity"], "proxy");
        assert_eq!(
            config["backends"][0]["address"],
            "unix:path=/run/user/1000/bus"
        );
        assert_eq!(
            config["backends"][1]["address"],
            "unix:path=/run/container/bus"
        );
        assert_eq!(config["proxies"][0]["default_backend"], "session");
        assert_eq!(
            config["proxies"][0]["policy"],
            json!(settings.bus_proxy.policy)
        );
        assert!(config["proxies"][0]["policy"]
            .get("start_services")
            .is_none());
        assert_eq!(config["proxies"][0]["routes"][0]["backend"], "container");
        assert_eq!(
            config["proxies"][0]["routes"][0]["name"]["base"],
            "org.example.Container"
        );
        assert_eq!(
            config["proxies"][0]["policy"]["inbound"]["backend"]["method_calls"][0]["sender"],
            json!({"kind": "unique"})
        );
        assert_eq!(
            config["proxies"][0]["policy"]["inbound"]["backend"]["method_calls"][0]["destination"]
                ["base"],
            "org.example.Client"
        );
        assert_eq!(
            config["proxies"][0]["policy"]["inbound"]["backend"]["unicast_signals"][0]
                ["destination"],
            json!({"kind": "unique"})
        );
        assert!(
            config["proxies"][0]["policy"]["inbound"]["backend"]["unicast_signals"][0]
                .get("path")
                .is_none()
        );
        assert_eq!(
            config["proxies"][0]["policy"]["inbound"]["peer"]["method_calls"][0]["signature"],
            "a{sv}"
        );
        assert!(
            config["proxies"][0]["policy"]["backend_broadcast_signals"][0]
                .get("interface")
                .is_none()
        );
        assert_eq!(
            config["proxies"][0]["policy"]["client_broadcast_signals"][0]["member"],
            "LayoutUpdated"
        );
    }

    #[test]
    fn pid_id_policies_keep_proxy_authentication() {
        let bus_proxy: BusProxyPlan = from_value(json!({
            "backends": [{"name": "session", "address": {"kind": "session"}}],
            "defaultBackend": "session",
            "routes": [],
            "deny": [],
            "aliases": [],
            "policy": {
                "see": [],
                "talk": [],
                "activation": {"start": [], "list": []},
                "own": [{"kind": "pid_id", "base": "org.kde.StatusNotifierItem"}],
                "client_calls": [],
                "backend_broadcast_signals": [],
                "client_broadcast_signals": [],
                "inbound": {
                    "backend": {"method_calls": [], "unicast_signals": []},
                    "peer": {"method_calls": [], "unicast_signals": []}
                }
            }
        }))
        .expect("typed bus proxy plan");
        let settings = ProxySettings {
            executable: "/nix/store/proxy/bin/xdg-dbus-proxy".to_owned(),
            bus_proxy,
            managed_app_id: "fixture".to_owned(),
            managed_app_entry: "app".to_owned(),
            managed_app_session_id: None,
            timeout_millis: 10_000,
        };
        let config = BusProxy::configuration(
            &settings,
            "/run/user/1000",
            "/run/user/1000/.managed-bus-1-0/bus",
        );

        assert_eq!(config["proxies"][0]["auth_identity"], "proxy");
    }
}
