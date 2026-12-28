use crate::{
    format::Formatter,
    model::{ModuleState, MODULES},
};
use std::{
    collections::HashMap,
    sync::{Condvar, Mutex},
    time::Duration,
};

struct Snapshot {
    state: ModuleState,
    revision: u64,
}

struct HubData {
    modules: HashMap<String, Snapshot>,
    revision: u64,
}

pub(super) struct Hub {
    data: Mutex<HubData>,
    changed: Condvar,
}

impl Hub {
    pub(super) fn new() -> Self {
        let modules = MODULES
            .iter()
            .map(|module| {
                (
                    (*module).to_owned(),
                    Snapshot {
                        state: Formatter::plain_state(
                            "…",
                            "Collector is initializing",
                            "initializing",
                        ),
                        revision: 0,
                    },
                )
            })
            .collect();
        Self {
            data: Mutex::new(HubData {
                modules,
                revision: 0,
            }),
            changed: Condvar::new(),
        }
    }

    pub(super) fn publish(&self, module: &str, state: ModuleState) {
        let mut data = self.data.lock().unwrap_or_else(|error| error.into_inner());
        data.revision = data.revision.wrapping_add(1);
        let revision = data.revision;
        if let Some(snapshot) = data.modules.get_mut(module) {
            snapshot.state = state;
            snapshot.revision = revision;
            self.changed.notify_all();
        }
    }

    pub(super) fn current(&self, module: &str) -> Option<(ModuleState, u64)> {
        let data = self.data.lock().unwrap_or_else(|error| error.into_inner());
        data.modules
            .get(module)
            .map(|snapshot| (snapshot.state.clone(), snapshot.revision))
    }

    pub(super) fn wait_for_change(
        &self,
        module: &str,
        after_revision: u64,
        timeout: Duration,
    ) -> Option<(ModuleState, u64)> {
        let mut data = self.data.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            let snapshot = data.modules.get(module)?;
            if snapshot.revision > after_revision {
                return Some((snapshot.state.clone(), snapshot.revision));
            }
            let result = self.changed.wait_timeout(data, timeout);
            let (next, timed_out) = result.unwrap_or_else(|error| error.into_inner());
            data = next;
            if timed_out.timed_out() {
                return None;
            }
        }
    }
}
