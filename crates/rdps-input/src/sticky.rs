use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScancodeKey {
    pub code: u8,
    pub extended: bool,
}

/// Tracks currently pressed keyboard scancodes so intercepted server hotkeys
/// (e.g. `Ctrl+Alt+Shift+R`) or abrupt disconnects can synthesize `KEY_UP`
/// for all held keys, preventing sticky modifiers on Android.
#[derive(Debug, Default, Clone)]
pub struct PressedKeyTracker {
    held: BTreeSet<ScancodeKey>,
}

impl PressedKeyTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_key_down(&mut self, key: ScancodeKey) {
        self.held.insert(key);
    }

    pub fn on_key_up(&mut self, key: ScancodeKey) -> bool {
        self.held.remove(&key)
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// Drains and returns all currently held keys so the caller can emit `KEY_UP` events.
    pub fn drain_for_release(&mut self) -> Vec<ScancodeKey> {
        let keys: Vec<ScancodeKey> = self.held.iter().copied().rev().collect();
        self.held.clear();
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flushes_held_modifiers_on_hotkey_intercept() {
        let mut tracker = PressedKeyTracker::new();
        let ctrl = ScancodeKey {
            code: 0x1D,
            extended: false,
        };
        let alt = ScancodeKey {
            code: 0x38,
            extended: false,
        };
        let shift = ScancodeKey {
            code: 0x2A,
            extended: false,
        };

        tracker.on_key_down(ctrl);
        tracker.on_key_down(alt);
        tracker.on_key_down(shift);

        let released = tracker.drain_for_release();
        assert_eq!(released.len(), 3);
        assert!(tracker.is_empty());
    }
}
