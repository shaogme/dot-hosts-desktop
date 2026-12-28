use crate::{
    format::Formatter,
    model::{ModuleState, MODULES},
};
use std::{
    collections::HashMap,
    sync::{Condvar, Mutex, MutexGuard},
    time::Duration,
};

struct Snapshot {
    state: ModuleState,
    revision: u64,
}

struct Channel {
    snapshot: Mutex<Snapshot>,
    changed: Condvar,
}

impl Channel {
    fn new() -> Self {
        Self {
            snapshot: Mutex::new(Snapshot {
                state: Formatter::plain_state("…", "Collector is initializing", "initializing"),
                revision: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Snapshot> {
        self.snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn publish(&self, state: ModuleState) {
        let mut snapshot = self.lock();
        if snapshot.state == state {
            return;
        }
        snapshot.state = state;
        snapshot.revision = snapshot.revision.wrapping_add(1);
        drop(snapshot);
        self.changed.notify_all();
    }

    fn wait(&self, revision: u64, timeout: Duration) -> Option<(ModuleState, u64)> {
        let (snapshot, _) = self
            .changed
            .wait_timeout_while(self.lock(), timeout, |value| value.revision == revision)
            .unwrap_or_else(|error| error.into_inner());
        (snapshot.revision != revision).then(|| (snapshot.state.clone(), snapshot.revision))
    }
}

pub(super) struct Hub {
    modules: HashMap<&'static str, Channel>,
}

impl Hub {
    pub(super) fn new() -> Self {
        Self {
            modules: MODULES.iter().map(|&name| (name, Channel::new())).collect(),
        }
    }

    pub(super) fn publish(&self, module: &str, state: ModuleState) {
        if let Some(channel) = self.modules.get(module) {
            channel.publish(state);
        }
    }

    pub(super) fn current(&self, module: &str) -> Option<(ModuleState, u64)> {
        let snapshot = self.modules.get(module)?.lock();
        Some((snapshot.state.clone(), snapshot.revision))
    }

    pub(super) fn wait_for_change(
        &self,
        module: &str,
        after_revision: u64,
        timeout: Duration,
    ) -> Option<(ModuleState, u64)> {
        self.modules.get(module)?.wait(after_revision, timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::Hub;
    use crate::format::Formatter;
    use std::time::Duration;

    #[test]
    fn only_changed_snapshots_advance_their_channel() {
        let hub = Hub::new();
        let state = Formatter::plain_state("1", "test", "normal");
        hub.publish("clock", state.clone());
        hub.publish("clock", state.clone());
        assert_eq!(hub.current("clock"), Some((state, 1)));
        assert!(hub.wait_for_change("clock", 1, Duration::ZERO).is_none());
        assert!(hub.wait_for_change("cpu", 0, Duration::ZERO).is_none());
    }
}
