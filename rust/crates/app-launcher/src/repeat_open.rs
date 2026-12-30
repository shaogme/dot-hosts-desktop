use app_plan::{PhasePlan, RepeatOpenStrategy};
use app_safe_fs::{FsRoot, PathExpectation, WalkOptions};
use rustix::{
    fd::OwnedFd,
    fs::{flock, fstat, openat, FileType, FlockOperation, Mode, OFlags},
    io::Errno,
    process::getuid,
};
use serde_json::{from_slice, Value};
use std::{
    collections::BTreeSet,
    process::{Command, ExitStatus, Output, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};
use tracing::warn;

const NIRI_TIMEOUT: Duration = Duration::from_millis(750);
const LOCK_TIMEOUT: Duration = Duration::from_secs(3);
const WINDOW_WAIT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct WindowRecord {
    id: u64,
    app_id: Option<String>,
    focused: bool,
    focus_timestamp: Option<u128>,
}

pub(super) struct ActivationGuard {
    _lock: OwnedFd,
    niri: String,
    app_ids: Vec<String>,
    known_window_ids: BTreeSet<u64>,
    application_id: String,
    entry_name: String,
}

pub(super) enum ActivationDecision {
    Focused,
    Launch(Option<ActivationGuard>),
}

pub(super) struct RepeatOpenController;

impl RepeatOpenController {
    pub(super) fn start(
        phase: &PhasePlan,
        has_arguments: bool,
        runtime_directory: &str,
        niri: Option<&str>,
    ) -> ActivationDecision {
        let Some(policy) = &phase.repeat_open else {
            return ActivationDecision::Launch(None);
        };
        if policy.strategy != RepeatOpenStrategy::ActivateWindow || has_arguments {
            return ActivationDecision::Launch(None);
        }
        let Some(niri) = niri else {
            Self::diagnostic(phase, "Niri executable was not provided");
            return ActivationDecision::Launch(None);
        };
        let Some(app_ids) = &policy.window_app_ids else {
            Self::diagnostic(phase, "window app IDs are missing");
            return ActivationDecision::Launch(None);
        };
        let guard = match ActivationGuard::acquire(phase, runtime_directory, niri, app_ids) {
            Ok(guard) => guard,
            Err(error) => {
                Self::diagnostic(phase, &format!("could not acquire launch lock: {error}"));
                return ActivationDecision::Launch(None);
            }
        };
        let windows = match Self::query_windows(niri) {
            Ok(windows) => windows,
            Err(error) => {
                Self::diagnostic(phase, &format!("Niri window query failed: {error}"));
                return ActivationDecision::Launch(None);
            }
        };
        let known_window_ids = windows.iter().map(|window| window.id).collect();
        let Some(target) = Self::best_window(&windows, app_ids).cloned() else {
            return ActivationDecision::Launch(Some(guard.with_known_windows(known_window_ids)));
        };
        if Self::focus_and_verify(phase, niri, target.id) {
            ActivationDecision::Focused
        } else {
            ActivationDecision::Launch(Some(guard.with_known_windows(known_window_ids)))
        }
    }

    fn focus_and_verify(phase: &PhasePlan, niri: &str, target_id: u64) -> bool {
        for attempt in 0..=1 {
            match Self::focus_window(niri, target_id) {
                Ok(()) => {}
                Err(error) => {
                    Self::diagnostic(phase, &format!("Niri focus action failed: {error}"));
                    return false;
                }
            }
            let windows = match Self::query_windows(niri) {
                Ok(windows) => windows,
                Err(error) => {
                    Self::diagnostic(phase, &format!("Niri focus verification failed: {error}"));
                    return false;
                }
            };
            let Some(target) = windows.iter().find(|window| window.id == target_id) else {
                Self::diagnostic(phase, "matched window closed before focus completed");
                return false;
            };
            if target.focused {
                return true;
            }
            if attempt == 1 {
                Self::diagnostic(phase, "matched window did not become focused after retry");
            }
        }
        false
    }

    fn query_windows(niri: &str) -> Result<Vec<WindowRecord>, String> {
        let output = Self::run_niri(niri, &["msg", "--json", "windows"])?;
        if !output.status.success() {
            return Err(Self::status_error("window query", output.status));
        }
        let json: Value =
            from_slice(&output.stdout).map_err(|error| format!("invalid window JSON: {error}"))?;
        let windows = json
            .as_array()
            .ok_or_else(|| "window response is not an array".to_owned())?;
        windows.iter().map(Self::parse_window).collect()
    }

    fn parse_window(value: &Value) -> Result<WindowRecord, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "window record is not an object".to_owned())?;
        let id = object
            .get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| "window record has no numeric ID".to_owned())?;
        let app_id = match object.get("app_id") {
            Some(Value::String(app_id)) => Some(app_id.clone()),
            Some(Value::Null) | None => None,
            Some(_) => return Err("window app ID is not a string or null".to_owned()),
        };
        let focused = object
            .get("is_focused")
            .and_then(Value::as_bool)
            .ok_or_else(|| "window record has no focus state".to_owned())?;
        let focus_timestamp = object
            .get("focus_timestamp")
            .and_then(Self::parse_timestamp);
        Ok(WindowRecord {
            id,
            app_id,
            focused,
            focus_timestamp,
        })
    }

    fn parse_timestamp(value: &Value) -> Option<u128> {
        match value {
            Value::Number(number) => number
                .as_u64()
                .map(|seconds| u128::from(seconds) * 1_000_000_000),
            Value::String(text) => text
                .parse::<u64>()
                .ok()
                .map(|seconds| u128::from(seconds) * 1_000_000_000),
            Value::Array(parts) => {
                let seconds = parts.first().and_then(Value::as_u64)?;
                let nanoseconds = parts.get(1).and_then(Value::as_u64).unwrap_or(0);
                Some(u128::from(seconds) * 1_000_000_000 + u128::from(nanoseconds))
            }
            Value::Object(parts) => {
                let seconds = ["secs", "seconds", "sec"]
                    .iter()
                    .find_map(|key| parts.get(*key).and_then(Value::as_u64))?;
                let nanoseconds = ["nanos", "nanoseconds", "subsec_nanos"]
                    .iter()
                    .find_map(|key| parts.get(*key).and_then(Value::as_u64))
                    .unwrap_or(0);
                Some(u128::from(seconds) * 1_000_000_000 + u128::from(nanoseconds))
            }
            Value::Null | Value::Bool(_) => None,
        }
    }

    fn best_window<'a>(
        windows: &'a [WindowRecord],
        app_ids: &[String],
    ) -> Option<&'a WindowRecord> {
        windows
            .iter()
            .filter(|window| {
                window
                    .app_id
                    .as_ref()
                    .is_some_and(|app_id| app_ids.contains(app_id))
            })
            .max_by(|left, right| {
                left.focused
                    .cmp(&right.focused)
                    .then_with(|| left.focus_timestamp.cmp(&right.focus_timestamp))
                    .then_with(|| right.id.cmp(&left.id))
            })
    }

    fn focus_window(niri: &str, window_id: u64) -> Result<(), String> {
        let id = window_id.to_string();
        let output = Self::run_niri(niri, &["msg", "action", "focus-window", "--id", &id])?;
        if output.status.success() {
            Ok(())
        } else {
            Err(Self::status_error("focus action", output.status))
        }
    }

    fn run_niri(niri: &str, arguments: &[&str]) -> Result<Output, String> {
        let mut child = Command::new(niri)
            .args(arguments)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + NIRI_TIMEOUT;
        loop {
            match child.try_wait().map_err(|error| error.to_string())? {
                Some(_) => return child.wait_with_output().map_err(|error| error.to_string()),
                None if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Niri command timed out".to_owned());
                }
                None => sleep(Duration::from_millis(10)),
            }
        }
    }

    fn status_error(action: &str, status: ExitStatus) -> String {
        format!("Niri {action} exited with {status}")
    }

    fn diagnostic(phase: &PhasePlan, detail: &str) {
        warn!(
            app_id = phase.id.as_str(),
            entry = phase.entry.as_str(),
            reason = detail,
            message = "repeat-open is starting an independent sandbox"
        );
    }
}

impl ActivationGuard {
    fn acquire(
        phase: &PhasePlan,
        runtime_directory: &str,
        niri: &str,
        app_ids: &[String],
    ) -> Result<Self, String> {
        let owner = getuid().as_raw();
        let runtime = FsRoot::open_absolute(runtime_directory, Some(owner))
            .map_err(|error| error.to_string())?;
        let managed = runtime
            .walk(
                "managed-apps",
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
            )
            .map_err(|error| error.to_string())?;
        let lock_name = format!("activate-{}-{}.lock", phase.id, phase.entry);
        let lock = openat(
            managed.descriptor(),
            lock_name,
            OFlags::RDWR | OFlags::CREATE | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::from_raw_mode(0o600),
        )
        .map_err(|error| error.to_string())?;
        let metadata = fstat(&lock).map_err(|error| error.to_string())?;
        if FileType::from_raw_mode(metadata.st_mode) != FileType::RegularFile
            || metadata.st_uid != owner
            || metadata.st_mode & 0o077 != 0
        {
            return Err("launch lock has unsafe ownership or permissions".to_owned());
        }
        let deadline = Instant::now() + LOCK_TIMEOUT;
        loop {
            match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => {
                    return Ok(Self {
                        _lock: lock,
                        niri: niri.to_owned(),
                        app_ids: app_ids.to_vec(),
                        known_window_ids: BTreeSet::new(),
                        application_id: phase.id.clone(),
                        entry_name: phase.entry.clone(),
                    });
                }
                Err(error) if error == Errno::AGAIN || error == Errno::WOULDBLOCK => {
                    if Instant::now() >= deadline {
                        return Err("launch lock acquisition timed out".to_owned());
                    }
                    sleep(Duration::from_millis(20));
                }
                Err(error) => return Err(error.to_string()),
            }
        }
    }

    fn with_known_windows(mut self, known_window_ids: BTreeSet<u64>) -> Self {
        self.known_window_ids = known_window_ids;
        self
    }

    pub(super) fn wait_for_window(self) {
        let deadline = Instant::now() + WINDOW_WAIT_TIMEOUT;
        loop {
            match RepeatOpenController::query_windows(&self.niri) {
                Ok(windows)
                    if windows.iter().any(|window| {
                        window
                            .app_id
                            .as_ref()
                            .is_some_and(|app_id| self.app_ids.contains(app_id))
                            && !self.known_window_ids.contains(&window.id)
                    }) =>
                {
                    return;
                }
                Ok(_) if Instant::now() < deadline => sleep(Duration::from_millis(100)),
                Ok(_) => {
                    warn!(
                        app_id = self.application_id.as_str(),
                        entry = self.entry_name.as_str(),
                        message = "no matching Niri window appeared before launch wait expired"
                    );
                    return;
                }
                Err(error) => {
                    warn!(
                        app_id = self.application_id.as_str(),
                        entry = self.entry_name.as_str(),
                        error = %error,
                        message = "Niri window wait failed"
                    );
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ActivationGuard, RepeatOpenController, WindowRecord};
    use app_plan::PhasePlan;
    use rustix::process::getuid;
    use serde_json::{from_value, json};
    use std::{
        env,
        fs::{self, Permissions},
        os::unix::fs::PermissionsExt,
        path::Path,
        process,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn runtime_directory() -> String {
        let directory = env::temp_dir().join(format!(
            "app-activation-{}-{}-{}",
            getuid().as_raw(),
            process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("fixture clock")
                .as_nanos()
        ));
        fs::create_dir_all(&directory).expect("create runtime fixture");
        fs::set_permissions(&directory, Permissions::from_mode(0o700))
            .expect("protect runtime fixture");
        directory.to_string_lossy().into_owned()
    }

    fn activation_phase() -> PhasePlan {
        from_value(json!({
            "version": 11,
            "id": "fixture-app",
            "entry": "app",
            "domain": "fixture-app",
            "phase": "run",
            "capabilities": [],
            "descriptors": [],
            "namespaces": [],
            "mounts": [],
            "environment": {},
            "cwd": "/",
            "command": ["/bin/true"],
            "busProxy": null,
            "repeatOpen": {
                "strategy": "activate-window",
                "windowAppIds": ["fixture-app"]
            }
        }))
        .expect("fixture activation phase")
    }

    #[test]
    fn window_selection_uses_focus_recency_and_stable_ids() {
        let windows = [
            WindowRecord {
                id: 44,
                app_id: Some("editor".to_owned()),
                focused: false,
                focus_timestamp: Some(100),
            },
            WindowRecord {
                id: 90,
                app_id: Some("editor".to_owned()),
                focused: false,
                focus_timestamp: Some(200),
            },
            WindowRecord {
                id: 12,
                app_id: Some("editor".to_owned()),
                focused: true,
                focus_timestamp: Some(1),
            },
            WindowRecord {
                id: 1,
                app_id: Some("other".to_owned()),
                focused: true,
                focus_timestamp: Some(500),
            },
        ];
        let selected = RepeatOpenController::best_window(&windows, &["editor".to_owned()])
            .expect("matching window");
        assert_eq!(selected.id, 12);
    }

    #[test]
    fn equal_or_missing_timestamps_use_the_smallest_window_id() {
        let windows = [
            WindowRecord {
                id: 8,
                app_id: Some("editor".to_owned()),
                focused: false,
                focus_timestamp: None,
            },
            WindowRecord {
                id: 3,
                app_id: Some("editor".to_owned()),
                focused: false,
                focus_timestamp: None,
            },
        ];
        let selected = RepeatOpenController::best_window(&windows, &["editor".to_owned()])
            .expect("matching window");
        assert_eq!(selected.id, 3);
    }

    #[test]
    fn launch_guard_releases_after_the_window_wait() {
        let runtime = runtime_directory();
        let niri = Path::new(&runtime).join("niri");
        fs::write(
            &niri,
            "#!/bin/sh\nprintf '%s\\n' '[{\"id\":1,\"app_id\":\"fixture-app\",\"is_focused\":false}]'\n",
        )
        .expect("write Niri fixture");
        fs::set_permissions(&niri, Permissions::from_mode(0o700))
            .expect("make Niri fixture executable");

        ActivationGuard::acquire(
            &activation_phase(),
            &runtime,
            niri.to_str().expect("Niri fixture path"),
            &["fixture-app".to_owned()],
        )
        .expect("acquire launch guard")
        .wait_for_window();
        let next_guard = ActivationGuard::acquire(
            &activation_phase(),
            &runtime,
            niri.to_str().expect("Niri fixture path"),
            &["fixture-app".to_owned()],
        )
        .expect("reacquire launch guard after window wait");
        drop(next_guard);
        fs::remove_dir_all(runtime).expect("remove runtime fixture");
    }
}
