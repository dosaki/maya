//! Which session an operation came from.

use crate::model::{Card, Harness};
use crate::work::action::{CreatedBy, Origin, Source};
use std::path::Path;

/// Turns the process an MCP call came from into the session that added an
/// item: the card whose agent pid is `origin.pid`; failing that, the only
/// card in `origin.cwd`; failing that, just the folder.
pub fn source_for(origin: &Origin, machine: &str, cards: &[Card]) -> (Source, CreatedBy) {
    let by_pid = i32::try_from(origin.pid).ok().and_then(|pid| cards.iter().find(|c| c.pid == pid));
    let mut in_folder = cards.iter().filter(|c| Path::new(&c.cwd) == Path::new(&origin.cwd));
    let by_folder = match (in_folder.next(), in_folder.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    };
    match by_pid.or(by_folder) {
        Some(card) => {
            let label = Some(card.name.clone()).filter(|n| !n.is_empty());
            let source = Source {
                machine: machine.to_string(),
                dir: card.cwd.clone(),
                harness: card.harness,
                session: Some(card.session_id.clone()).filter(|s| !s.is_empty()),
                label: label.clone(),
            };
            (source, CreatedBy::Agent { harness: card.harness, label })
        }
        None => (
            Source { machine: machine.to_string(), dir: origin.cwd.clone(), harness: Harness::Other, session: None, label: None },
            CreatedBy::Agent { harness: Harness::Other, label: None },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(pid: i32, cwd: &str, name: &str, session: &str, harness: Harness) -> Card {
        let mut c = Card::test_default();
        c.pid = pid;
        c.cwd = cwd.into();
        c.name = name.into();
        c.session_id = session.into();
        c.harness = harness;
        c
    }
    fn origin(pid: u32, cwd: &str) -> Origin {
        Origin { pid, cwd: cwd.into() }
    }

    #[test]
    fn source_for_a_known_pid_names_the_card() {
        let cards = vec![card(10, "/a", "other", "s0", Harness::Codex), card(42, "/work/maya", "maya-fix", "sess-42", Harness::ClaudeCode)];
        let (source, by) = source_for(&origin(42, "/work/maya"), "Laptop", &cards);
        assert_eq!(
            source,
            Source {
                machine: "Laptop".into(),
                dir: "/work/maya".into(),
                harness: Harness::ClaudeCode,
                session: Some("sess-42".into()),
                label: Some("maya-fix".into())
            }
        );
        assert_eq!(by, CreatedBy::Agent { harness: Harness::ClaudeCode, label: Some("maya-fix".into()) });
    }

    #[test]
    fn source_for_an_unknown_pid_keeps_only_the_folder() {
        let cards = vec![card(1, "/a", "a", "s1", Harness::Codex), card(2, "/b", "b", "s2", Harness::Codex)];
        let (source, by) = source_for(&origin(99, "/elsewhere"), "Mac", &cards);
        assert_eq!(source, Source { machine: "Mac".into(), dir: "/elsewhere".into(), harness: Harness::Other, session: None, label: None });
        assert_eq!(by, CreatedBy::Agent { harness: Harness::Other, label: None });
        let (none, _) = source_for(&origin(99, "/x"), "Mac", &[]);
        assert_eq!(none.session, None);
    }

    #[test]
    fn a_lone_card_in_the_folder_matches_when_no_pid_does() {
        let cards = vec![card(1, "/a", "a", "s1", Harness::Grok), card(2, "/b", "b", "s2", Harness::Codex)];
        let (source, by) = source_for(&origin(99, "/b"), "Mac", &cards);
        assert_eq!(source.session.as_deref(), Some("s2"));
        assert_eq!(source.harness, Harness::Codex);
        assert_eq!(by, CreatedBy::Agent { harness: Harness::Codex, label: Some("b".into()) });
    }

    #[test]
    fn a_trailing_slash_does_not_hide_the_folder() {
        let cards = vec![card(1, "/work/maya", "m", "s1", Harness::Codex)];
        let (source, _) = source_for(&origin(99, "/work/maya/"), "Mac", &cards);
        assert_eq!(source.session.as_deref(), Some("s1"));
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_separator_does_not_hide_the_folder() {
        let cards = vec![card(1, "C:\\x", "m", "s1", Harness::Codex)];
        let (source, _) = source_for(&origin(99, "C:/x"), "PC", &cards);
        assert_eq!(source.session.as_deref(), Some("s1"));
    }

    #[test]
    fn two_cards_in_the_folder_are_not_guessed_between() {
        let cards = vec![card(1, "/b", "x", "s1", Harness::Grok), card(2, "/b", "y", "s2", Harness::Codex)];
        let (source, _) = source_for(&origin(99, "/b"), "Mac", &cards);
        assert_eq!((source.harness, source.session), (Harness::Other, None));
    }

    #[test]
    fn a_pid_match_wins_over_the_folder() {
        let cards = vec![card(1, "/b", "x", "s1", Harness::Grok), card(2, "/c", "y", "s2", Harness::Codex)];
        let (source, _) = source_for(&origin(2, "/b"), "Mac", &cards);
        assert_eq!(source.session.as_deref(), Some("s2"));
        assert_eq!(source.dir, "/c");
    }
}
