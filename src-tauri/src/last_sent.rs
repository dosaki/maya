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

    /// `changed` for the session list, leaving out each card's transcript
    /// size: it moves with every tool result, which the window shows only
    /// in an open session's history, and that reads it again on its own.
    pub fn cards_changed(&mut self, cards: &[maya_core::model::Card]) -> bool {
        let shown: Vec<maya_core::model::Card> = cards.iter().map(|c| maya_core::model::Card { transcript_size: None, ..c.clone() }).collect();
        self.changed(&shown)
    }
}

#[cfg(test)]
mod tests {
    use super::LastSent;
    use serde_json::json;

    #[test]
    fn a_session_list_whose_transcripts_alone_moved_is_not_sent_again() {
        use maya_core::model::Card;
        let card = |size: Option<u64>, snippet: &str| {
            let mut c: Card = serde_json::from_value(json!({"sessionId": "a", "pid": 1, "name": "a", "cwd": "/a", "state": "working", "stateSince": 1, "snippet": snippet, "awaiting": null, "hasInbox": false, "harness": "claude-code", "pr": null, "context": null})).unwrap();
            c.transcript_size = size;
            c
        };
        let mut last = LastSent::default();
        assert!(last.cards_changed(&[card(Some(10), "hi")]));
        // A tool result grew the transcript: nothing the window shows moved.
        assert!(!last.cards_changed(&[card(Some(20), "hi")]));
        // The next change it shows goes out, with the size as it is now.
        assert!(last.cards_changed(&[card(Some(30), "done")]));
    }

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
