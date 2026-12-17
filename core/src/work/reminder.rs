//! Reminders: which items have come due on this Maya's copy of the list,
//! remembering what already fired so each due time fires once.

use crate::work::action::ActionItem;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// An open item whose due time has come.
pub fn is_due(item: &ActionItem, now: u64) -> bool {
    item.closed.is_none() && item.due.is_some_and(|d| d <= now)
}

/// Each item id, with the due time it already fired for.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(transparent)]
pub struct Fired(HashMap<String, u64>);

/// `<claude>/maya/reminders.json`.
pub fn path(claude_dir: &Path) -> PathBuf {
    claude_dir.join("maya").join("reminders.json")
}

impl Fired {
    /// What the file holds; a missing or unreadable file is empty.
    pub fn load(path: &Path) -> Fired {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// Writes the file privately, to a temp name first, then renames it over.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        crate::config::write_private_atomic(path, text.as_bytes()).map_err(std::io::Error::other)
    }

    pub fn has(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }
}

/// The due items not yet fired for their due time, now recorded as fired.
/// Ids no longer in `items` are forgotten.
pub fn to_fire(items: &[ActionItem], fired: &mut Fired, now: u64) -> Vec<ActionItem> {
    fired.0.retain(|id, _| items.iter().any(|i| &i.id == id));
    let mut out = vec![];
    for item in items.iter().filter(|i| is_due(i, now)) {
        let due = item.due.unwrap_or_default();
        if fired.0.get(&item.id) != Some(&due) {
            fired.0.insert(item.id.clone(), due);
            out.push(item.clone());
        }
    }
    out
}

/// What a banner and a spoken line say for items that came due.
#[derive(Debug, PartialEq)]
pub struct Lines {
    pub title: String,
    pub body: String,
    pub spoken: String,
}

pub fn lines(fire: &[ActionItem]) -> Lines {
    match fire {
        [one] => Lines { title: "Reminder".into(), body: one.title.clone(), spoken: format!("Reminder: {}.", one.title) },
        many => {
            let titles = many.iter().map(|i| i.title.as_str()).collect::<Vec<_>>().join(", ");
            Lines { title: format!("{} reminders", many.len()), spoken: format!("You have {} reminders: {titles}.", many.len()), body: titles }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::action::{Closed, CloseHow, CreatedBy};

    fn item(id: &str, due: Option<u64>) -> ActionItem {
        ActionItem { id: id.into(), title: format!("T {id}"), detail: None, link: None, source: None, created_by: CreatedBy::You, title_by: CreatedBy::You, created_at: 1, updated_at: 1, closed: None, due }
    }

    #[test]
    fn a_due_item_fires_once() {
        let items = [item("a", Some(100))];
        let mut f = Fired::default();
        assert!(to_fire(&items, &mut f, 99).is_empty());
        assert_eq!(to_fire(&items, &mut f, 100), items.to_vec());
        assert!(to_fire(&items, &mut f, 101).is_empty());
    }

    #[test]
    fn a_reminder_fires_once_across_a_restart() {
        let t = tempfile::tempdir().unwrap();
        let p = path(t.path());
        assert!(p.ends_with(Path::new("maya").join("reminders.json")));
        let items = [item("a", Some(100))];
        let mut f = Fired::load(&p);
        assert_eq!(to_fire(&items, &mut f, 500).len(), 1);
        f.save(&p).unwrap();
        let mut again = Fired::load(&p);
        assert!(to_fire(&items, &mut again, 600).is_empty());
        assert!(!p.with_file_name("reminders.json.tmp").exists());
    }

    #[test]
    fn a_bad_file_is_empty() {
        let t = tempfile::tempdir().unwrap();
        let p = path(t.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "nope {").unwrap();
        assert_eq!(Fired::load(&p), Fired::default());
    }

    #[test]
    fn a_snoozed_reminder_fires_again_at_its_new_time() {
        let mut f = Fired::default();
        assert_eq!(to_fire(&[item("a", Some(100))], &mut f, 100).len(), 1);
        let snoozed = [item("a", Some(200))];
        assert!(to_fire(&snoozed, &mut f, 150).is_empty());
        assert_eq!(to_fire(&snoozed, &mut f, 200).len(), 1);
    }

    #[test]
    fn a_closed_item_never_fires() {
        let mut i = item("a", Some(100));
        i.closed = Some(Closed { how: CloseHow::Done, by: CreatedBy::You, at: 50 });
        assert!(!is_due(&i, 500));
        assert!(to_fire(&[i], &mut Fired::default(), 500).is_empty());
    }

    #[test]
    fn fired_forgets_items_that_are_gone() {
        let mut f = Fired::default();
        to_fire(&[item("x", Some(1)), item("y", Some(1))], &mut f, 5);
        assert!(f.has("x"));
        to_fire(&[item("y", Some(1))], &mut f, 6);
        assert!(!f.has("x") && f.has("y"));
    }

    #[test]
    fn lines_for_one_and_several() {
        let one = lines(&[item("a", Some(1))]);
        assert_eq!(one, Lines { title: "Reminder".into(), body: "T a".into(), spoken: "Reminder: T a.".into() });
        let two = lines(&[item("a", Some(1)), item("b", Some(1))]);
        assert_eq!(two, Lines { title: "2 reminders".into(), body: "T a, T b".into(), spoken: "You have 2 reminders: T a, T b.".into() });
    }
}
