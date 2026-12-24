use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SelectionMode {
    Unknown,
    Empty,
    Local { owner: u32 },
    Remote,
}

#[derive(Debug)]
pub(crate) struct SelectionSnapshot {
    proxy_window: u32,
    generation: u64,
    mode: SelectionMode,
}

pub(crate) type SharedSelection = Arc<Mutex<SelectionSnapshot>>;

impl SelectionSnapshot {
    pub(crate) fn lock(selection: &SharedSelection) -> MutexGuard<'_, Self> {
        selection.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn new() -> Self {
        Self {
            proxy_window: 0,
            generation: 0,
            mode: SelectionMode::Unknown,
        }
    }

    pub(crate) fn set_proxy_window(&mut self, window: u32) {
        self.proxy_window = window;
    }

    pub(crate) fn proxy_window(&self) -> u32 {
        self.proxy_window
    }

    pub(crate) fn mode(&self) -> SelectionMode {
        self.mode.clone()
    }

    pub(crate) fn is_remote(&self) -> bool {
        matches!(self.mode, SelectionMode::Remote)
    }

    pub(crate) fn is_local_owner(&self, owner: u32) -> bool {
        matches!(self.mode, SelectionMode::Local { owner: current } if current == owner)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn update_from_x11(&mut self, owner: u32) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.mode = if owner == 0 {
            SelectionMode::Empty
        } else {
            SelectionMode::Local { owner }
        };
        self.generation
    }

    pub(crate) fn set_local(&mut self, owner: u32, generation: u64) {
        if self.generation == generation {
            self.mode = SelectionMode::Local { owner };
        }
    }

    pub(crate) fn set_remote(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.mode = SelectionMode::Remote;
    }

    pub(crate) fn set_empty(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.mode = SelectionMode::Empty;
    }

    pub(crate) fn set_unknown(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.mode = SelectionMode::Unknown;
    }
}

#[cfg(test)]
mod tests {
    use super::{SelectionMode, SelectionSnapshot};

    #[test]
    fn stale_owner_updates_cannot_replace_a_newer_wayland_selection() {
        let mut selection = SelectionSnapshot::new();
        let generation = selection.update_from_x11(42);
        selection.set_local(42, generation);
        selection.set_remote();
        selection.set_local(42, generation);
        assert_eq!(selection.mode(), SelectionMode::Remote);
    }

    #[test]
    fn owner_removal_marks_the_selection_empty() {
        let mut selection = SelectionSnapshot::new();
        selection.update_from_x11(0);
        assert_eq!(selection.mode(), SelectionMode::Empty);
    }
}
