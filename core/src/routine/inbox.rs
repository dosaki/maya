//! The routines inbox: how a run's tool server, a separate process, hands
//! Maya a note (`notify`, `tell_maya`, `ask_user`). Same shape as the work
//! inbox: a writer drops `<id>.json`, the app claims it.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A file bigger than this is not a note.
const NOTE_MAX_BYTES: u64 = 64 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: String,
    pub at: u64,
    /// The routine's id.
    pub routine: String,
    /// The run's id.
    pub run: String,
    #[serde(flatten)]
    pub kind: NoteKind,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NoteKind {
    Notify { title: String, body: String },
    TellMaya { text: String, #[serde(default)] urgent: bool },
    AskUser { question: String, #[serde(default)] options: Vec<String> },
}

/// Where run tools write their notes.
pub fn dir(claude_dir: &Path) -> PathBuf {
    super::dir(claude_dir).join("inbox")
}

/// Writes `<id>.json` under a temp name, then renames it.
pub fn write(dir: &Path, note: &Note) -> Result<(), String> {
    if !crate::work::inbox::safe_id(&note.id) {
        return Err("the note id may only hold letters, digits, - and _".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string(note).map_err(|e| e.to_string())?;
    crate::config::write_private_atomic(&dir.join(format!("{}.json", note.id)), text.as_bytes())
}

/// Reads and removes every note in the folder, oldest first. A file that is
/// not a note goes to `rejected/`.
pub fn claim(dir: &Path) -> Vec<Note> {
    claim_at_most(dir, usize::MAX)
}

/// As `claim`, but takes at most `max` files, the oldest; the rest wait for
/// the next claim.
pub fn claim_at_most(dir: &Path, max: usize) -> Vec<Note> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let mut found: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.len() > ".json".len() && n.ends_with(".json")))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            meta.is_file().then(|| (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), e.path()))
        })
        .collect();
    found.sort();
    found.truncate(max);
    let mut notes = Vec::new();
    for (_, json) in found {
        let Some(stem) = json.file_stem().and_then(|s| s.to_str()).map(String::from) else { continue };
        // Losing the rename means someone else claimed it first.
        let claimed = json.with_extension("claimed");
        if std::fs::rename(&json, &claimed).is_err() {
            continue;
        }
        let big = std::fs::metadata(&claimed).map(|m| m.len() > NOTE_MAX_BYTES).unwrap_or(false);
        let parsed = if big {
            None
        } else {
            std::fs::read(&claimed).ok().and_then(|b| serde_json::from_slice::<Note>(&b).ok()).filter(|n| crate::work::inbox::safe_id(&n.id))
        };
        match parsed {
            Some(n) => {
                let _ = std::fs::remove_file(&claimed);
                notes.push(n);
            }
            None => {
                let rejected = dir.join("rejected");
                if std::fs::create_dir_all(&rejected).is_ok() {
                    let _ = std::fs::rename(&claimed, rejected.join(format!("{stem}.json")));
                } else {
                    let _ = std::fs::remove_file(&claimed);
                }
            }
        }
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: &str, kind: NoteKind) -> Note {
        Note { id: id.into(), at: 5, routine: "r1".into(), run: "run1".into(), kind }
    }

    #[test]
    fn claim_takes_each_note_once_and_sets_bad_files_aside() {
        let t = tempfile::tempdir().unwrap();
        let d = dir(t.path());
        write(&d, &note("a", NoteKind::Notify { title: "T".into(), body: "B".into() })).unwrap();
        write(&d, &note("b", NoteKind::AskUser { question: "Q?".into(), options: vec!["x".into(), "y".into()] })).unwrap();
        std::fs::write(d.join("junk.json"), "not json").unwrap();
        let mut got = claim(&d);
        got.sort_by(|x, y| x.id.cmp(&y.id));
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].kind, NoteKind::AskUser { question: "Q?".into(), options: vec!["x".into(), "y".into()] });
        assert!(claim(&d).is_empty(), "taken once");
        assert!(d.join("rejected/junk.json").exists());
        assert!(!d.join("a.json").exists() && !d.join("a.claimed").exists());
    }

    #[test]
    fn claim_at_most_takes_the_oldest_and_leaves_the_rest() {
        let t = tempfile::tempdir().unwrap();
        let d = dir(t.path());
        for i in 0..4 {
            write(&d, &note(&format!("n{i}"), NoteKind::TellMaya { text: format!("{i}"), urgent: false })).unwrap();
            let past = SystemTime::now() - std::time::Duration::from_secs(100 - i);
            std::fs::File::options().write(true).open(d.join(format!("n{i}.json"))).unwrap().set_modified(past).unwrap();
        }
        let ids = |v: Vec<Note>| v.into_iter().map(|n| n.id).collect::<Vec<_>>();
        assert_eq!(ids(claim_at_most(&d, 3)), ["n0", "n1", "n2"]);
        assert_eq!(ids(claim_at_most(&d, 3)), ["n3"]);
    }

    #[test]
    fn an_id_that_is_a_path_is_refused() {
        let t = tempfile::tempdir().unwrap();
        assert!(write(&dir(t.path()), &note("../x", NoteKind::TellMaya { text: "t".into(), urgent: false })).is_err());
    }

    #[test]
    fn a_note_round_trips_with_its_kind_tag() {
        let n = note("a", NoteKind::TellMaya { text: "hi".into(), urgent: true });
        let v = serde_json::to_value(&n).unwrap();
        assert_eq!(v["kind"], "tellMaya");
        assert_eq!(serde_json::from_value::<Note>(v).unwrap(), n);
    }
}
