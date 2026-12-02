//! Keeps the window from being sent a list it already has.
//!
//! Maya refreshes the board whenever a file in its folder changes, and a
//! running session's status line rewrites one there every few seconds. Most
//! of those refreshes change nothing the window shows, yet each one made
//! the page rebuild what it shows.

use std::hash::{Hash, Hasher};

/// A digest of the last value sent on one event.
#[derive(Debug, Default)]
pub struct LastSent(Option<u64>);

impl LastSent {
    /// True when `value` differs from the one last passed here, which it
    /// then remembers. A value that cannot be serialized always counts as
    /// changed, so it is sent and the send reports the fault.
    pub fn changed<T: serde::Serialize>(&mut self, value: &T) -> bool {
        let Ok(bytes) = serde_json::to_vec(value) else {
            self.0 = None;
            return true;
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut h);
        let digest = h.finish();
        if self.0 == Some(digest) {
            return false;
        }
        self.0 = Some(digest);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::LastSent;
    use serde_json::json;

    #[test]
    fn the_first_value_is_always_sent() {
        assert!(LastSent::default().changed(&json!([])));
    }

    #[test]
    fn the_same_value_again_is_not_sent() {
        let mut last = LastSent::default();
        assert!(last.changed(&json!([{"sessionId": "a", "state": "idle"}])));
        assert!(!last.changed(&json!([{"sessionId": "a", "state": "idle"}])));
    }

    #[test]
    fn a_changed_value_is_sent_and_then_remembered() {
        let mut last = LastSent::default();
        assert!(last.changed(&json!([{"sessionId": "a", "state": "idle"}])));
        assert!(last.changed(&json!([{"sessionId": "a", "state": "working"}])));
        assert!(!last.changed(&json!([{"sessionId": "a", "state": "working"}])));
        // Back to the first value: it differs from the last one sent.
        assert!(last.changed(&json!([{"sessionId": "a", "state": "idle"}])));
    }
}
