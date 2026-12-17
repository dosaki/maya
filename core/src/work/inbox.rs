//! The inbox folder: how an MCP server, a separate process, hands an
//! operation to the running Maya.

use crate::work::action::{validate, ActionItem, Op, OpKind};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// An operation Maya has taken from the inbox and not yet finished.
#[derive(Debug, Clone, PartialEq)]
pub struct Claimed {
    pub op: Op,
    pub path: PathBuf,
}

/// Where agents' `maya-hook` writes its ops.
pub fn dir(claude_dir: &Path) -> PathBuf {
    claude_dir.join("maya").join("actions").join("inbox")
}

/// Where the app queues its own ops (the page's, a hand-over) while the
/// main is away: apart from the inbox, so what is claimed from there is
/// always taken as an agent's.
pub fn outbox_dir(claude_dir: &Path) -> PathBuf {
    claude_dir.join("maya").join("actions").join("outbox")
}
/// A file bigger than this is not an operation.
const OP_MAX_BYTES: u64 = 256 * 1024;
const STALE: Duration = Duration::from_secs(3600);

#[derive(Serialize, Deserialize)]
struct ResultFile {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<ActionItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// An id becomes part of a file name, so it may not be a path.
pub(crate) fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Writes `<id>.json` the way a writer should: under a temp name, then renamed.
pub fn write_op(dir: &Path, op: &Op) -> Result<(), String> {
    if !safe_id(&op.id) {
        return Err("the operation id may only hold letters, digits, - and _".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string(op).map_err(|e| e.to_string())?;
    crate::config::write_private_atomic(&dir.join(format!("{}.json", op.id)), text.as_bytes())
}

fn with_ext(path: &Path, ext: &str) -> PathBuf {
    path.with_extension(ext)
}

/// Whether `op` may be applied: an id that can be a file name, the limits
/// on a title, a detail and a link, and no bigger than an inbox file may be.
/// The main holds another Maya's ops to it too.
pub fn check(op: &Op) -> Result<(), String> {
    if !safe_id(&op.id) {
        return Err("the operation id may only hold letters, digits, - and _".into());
    }
    if serde_json::to_vec(op).map_or(true, |b| b.len() as u64 > OP_MAX_BYTES) {
        return Err("the operation is too large".into());
    }
    match &op.kind {
        OpKind::Add { title, detail, link, .. } => validate(title, detail.as_deref(), link.as_deref()),
        OpKind::Edit { title, detail, link, .. } => {
            if let Some(t) = title {
                validate(t, None, None)?;
            }
            // A title that is fine on its own, so only the detail and the link are measured here.
            validate("-", detail.as_ref().and_then(|d| d.as_deref()), link.as_ref().and_then(|l| l.as_deref()))
        }
        OpKind::Close { .. } | OpKind::Reopen { .. } => Ok(()),
    }
}

fn write_result(path: &Path, r: &ResultFile) {
    if let Ok(text) = serde_json::to_string(r) {
        let _ = crate::config::write_private_atomic(path, text.as_bytes());
    }
}

fn failure(error: &str) -> ResultFile {
    ResultFile { ok: false, item: None, error: Some(error.to_string()) }
}

/// Moves a file that is not a good operation into `rejected/`, with the reason.
fn reject(dir: &Path, from: &Path, stem: &str, id: Option<&str>, why: &str) {
    let rejected = dir.join("rejected");
    if std::fs::create_dir_all(&rejected).is_ok() {
        let _ = std::fs::rename(from, rejected.join(format!("{stem}.json")));
        write_result(&rejected.join(format!("{stem}.result")), &failure(why));
    } else {
        let _ = std::fs::remove_file(from);
    }
    // The writer may be waiting for an answer.
    if let Some(id) = id.filter(|i| safe_id(i)) {
        write_result(&dir.join(format!("{id}.result")), &failure(why));
    }
}

/// Takes every `<id>.json` in the folder, oldest first, renaming each to
/// `<id>.claimed`. A file that is not a valid operation goes to `rejected/`.
pub fn claim(dir: &Path) -> Vec<Claimed> {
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
    let mut claimed = Vec::new();
    for (_, json) in found {
        let Some(stem) = json.file_stem().and_then(|s| s.to_str()).map(String::from) else { continue };
        let path = with_ext(&json, "claimed");
        // Losing the rename means someone else claimed it first.
        if std::fs::rename(&json, &path).is_err() {
            continue;
        }
        // Keep a claim from looking stale to `tidy` because the file queued a while.
        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&path) {
            let _ = f.set_modified(SystemTime::now());
        }
        let oversize = std::fs::metadata(&path).map(|m| m.len() > OP_MAX_BYTES).unwrap_or(false);
        if oversize {
            reject(dir, &path, &stem, None, "the file is too large to be an operation");
            continue;
        }
        let parsed = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<Op>(&b).map_err(|e| format!("not an operation: {e}")));
        match parsed {
            Ok(op) => match check(&op) {
                Ok(()) => claimed.push(Claimed { op, path }),
                Err(why) => reject(dir, &path, &stem, Some(&op.id), &why),
            },
            Err(why) => reject(dir, &path, &stem, None, &why),
        }
    }
    claimed
}

/// Records what happened to a claimed operation and removes the claim.
pub fn finish(dir: &Path, c: &Claimed, result: &Result<ActionItem, String>) {
    let file = match result {
        Ok(item) => ResultFile { ok: true, item: Some(item.clone()), error: None },
        Err(e) => failure(e),
    };
    if safe_id(&c.op.id) {
        write_result(&dir.join(format!("{}.result", c.op.id)), &file);
    }
    let _ = std::fs::remove_file(&c.path);
}

/// Returns a claimed operation to the queue, to be tried again.
pub fn put_back(c: &Claimed) {
    let _ = std::fs::rename(&c.path, with_ext(&c.path, "json"));
}

/// What happened to the operation `id`, once Maya has answered.
pub fn read_result(dir: &Path, id: &str) -> Option<Result<ActionItem, String>> {
    if !safe_id(id) {
        return None;
    }
    let file: ResultFile = serde_json::from_slice(&std::fs::read(dir.join(format!("{id}.result"))).ok()?).ok()?;
    match (file.ok, file.item) {
        (true, Some(item)) => Some(Ok(item)),
        (true, None) => None,
        (false, _) => Some(Err(file.error.unwrap_or_else(|| "failed".into()))),
    }
}

/// Deletes answers older than an hour and puts back claims older than an hour
/// (a Maya that crashed while applying them).
pub fn tidy(dir: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("");
        if ext != "result" && ext != "claimed" {
            continue;
        }
        let Some(modified) = e.metadata().ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok()) else { continue };
        if now.duration_since(modified).map_or(true, |age| age <= STALE) {
            continue;
        }
        if ext == "result" {
            let _ = std::fs::remove_file(&path);
        } else {
            let _ = std::fs::rename(&path, with_ext(&path, "json"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Harness;
    use crate::work::action::*;
    use std::time::Duration;

    fn add(id: &str, title: &str) -> Op {
        Op { id: id.into(), at: 1, by: CreatedBy::You, kind: OpKind::Add { title: title.into(), detail: None, link: None, source: None, title_by: None, due: None }, origin: None }
    }
    fn set_mtime(p: &Path, t: SystemTime) {
        std::fs::OpenOptions::new().write(true).open(p).unwrap().set_modified(t).unwrap();
    }
    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }
    fn item(id: &str) -> ActionItem {
        ActionItem { id: id.into(), title: "T".into(), detail: None, link: None, source: None, created_by: CreatedBy::You, title_by: CreatedBy::You, created_at: 1, updated_at: 1, closed: None, due: None }
    }

    #[test]
    fn the_inbox_lives_under_the_maya_folder() {
        assert!(dir(Path::new("/c")).ends_with(Path::new("maya").join("actions").join("inbox")));
    }

    #[test]
    fn claim_takes_ops_oldest_first_and_finish_writes_a_result() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        write_op(d, &add("b", "second")).unwrap();
        write_op(d, &add("a", "first")).unwrap();
        let now = SystemTime::now();
        set_mtime(&d.join("a.json"), now - Duration::from_secs(10));
        set_mtime(&d.join("b.json"), now - Duration::from_secs(5));
        let got = claim(d);
        assert_eq!(got.iter().map(|c| c.op.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(names(d), ["a.claimed", "b.claimed"]);
        assert!(claim(d).is_empty(), "a claimed op is not claimed twice");
        finish(d, &got[0], &Ok(item("a")));
        finish(d, &got[1], &Err("nope".into()));
        assert_eq!(names(d), ["a.result", "b.result"]);
        assert_eq!(read_result(d, "a"), Some(Ok(item("a"))));
        assert_eq!(read_result(d, "b"), Some(Err("nope".into())));
        assert_eq!(read_result(d, "c"), None);
    }

    #[test]
    fn a_temp_file_is_never_claimed() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        let half = serde_json::to_string(&add("x", "half")).unwrap();
        std::fs::write(d.join("x.json.tmp"), &half).unwrap();
        std::fs::write(d.join("y.json.claimed"), &half).unwrap();
        assert!(claim(d).is_empty());
        assert_eq!(names(d), ["x.json.tmp", "y.json.claimed"]);
    }

    #[test]
    fn a_foreign_file_is_rejected() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        let link = serde_json::to_string(&Op {
            kind: OpKind::Add { title: "T".into(), detail: None, link: Some("javascript:alert(1)".into()), source: None, title_by: None, due: None },
            ..add("evil", "T")
        })
        .unwrap();
        std::fs::write(d.join("evil.json"), link).unwrap();
        std::fs::write(d.join("big.json"), serde_json::to_string(&add("big", &"x".repeat(10_000))).unwrap()).unwrap();
        std::fs::write(d.join("empty.json"), "{}").unwrap();
        std::fs::write(d.join("junk.json"), "not json").unwrap();
        assert!(claim(d).is_empty());
        let rejected = d.join("rejected");
        assert_eq!(
            names(&rejected),
            ["big.json", "big.result", "empty.json", "empty.result", "evil.json", "evil.result", "junk.json", "junk.result"]
        );
        let why = |n: &str| std::fs::read_to_string(rejected.join(n)).unwrap();
        assert!(why("evil.result").contains("http"), "{}", why("evil.result"));
        assert!(why("big.result").contains("title"), "{}", why("big.result"));
        assert!(why("empty.result").contains("\"ok\":false"));
        // Nothing is left in the inbox but the results the writers can read.
        assert!(!d.join("evil.json").exists() && !d.join("evil.claimed").exists());
        assert!(matches!(read_result(d, "evil"), Some(Err(e)) if e.contains("http")));
    }

    #[test]
    fn an_id_that_is_a_path_is_refused() {
        let t = tempfile::tempdir().unwrap();
        assert!(write_op(t.path(), &add("../x", "T")).is_err());
        assert!(read_result(t.path(), "../x").is_none());
        let _ = Harness::Other;
    }

    #[test]
    fn the_outbox_is_beside_the_inbox() {
        assert!(outbox_dir(Path::new("/c")).ends_with(Path::new("maya").join("actions").join("outbox")));
        assert_ne!(outbox_dir(Path::new("/c")), dir(Path::new("/c")));
    }

    #[test]
    fn an_op_from_another_maya_is_held_to_the_inbox_checks() {
        assert!(check(&add("ok-1", "T")).is_ok());
        assert!(check(&add("../x", "T")).unwrap_err().contains("id"));
        assert!(check(&add("long", &"x".repeat(201))).unwrap_err().contains("title"));
        let link = Op { kind: OpKind::Add { title: "T".into(), detail: None, link: Some("javascript:alert(1)".into()), source: None, title_by: None, due: None }, ..add("l", "T") };
        assert!(check(&link).unwrap_err().contains("http"));
        // A source has no limits of its own; the size cap holds it.
        let source = Source { machine: "m".into(), dir: "d".repeat(300 * 1024), harness: Harness::Other, session: None, label: None };
        let big = Op { kind: OpKind::Add { title: "T".into(), detail: None, link: None, source: Some(source), title_by: None, due: None }, ..add("big", "T") };
        assert!(check(&big).unwrap_err().contains("too large"));
    }

    #[test]
    fn put_back_returns_an_op_to_the_queue() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        write_op(d, &add("a", "T")).unwrap();
        let got = claim(d);
        put_back(&got[0]);
        assert_eq!(names(d), ["a.json"]);
        assert_eq!(claim(d), got);
    }

    #[test]
    fn tidy_deletes_old_results_and_requeues_stale_claims() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        let now = SystemTime::now();
        let old = now - Duration::from_secs(3601);
        let fresh = now - Duration::from_secs(60);
        for n in ["old.result", "new.result", "stale.claimed", "live.claimed", "keep.json.tmp"] {
            std::fs::write(d.join(n), "{}").unwrap();
        }
        set_mtime(&d.join("old.result"), old);
        set_mtime(&d.join("new.result"), fresh);
        set_mtime(&d.join("stale.claimed"), old);
        set_mtime(&d.join("live.claimed"), fresh);
        tidy(d, now);
        assert_eq!(names(d), ["keep.json.tmp", "live.claimed", "new.result", "stale.json"]);
    }
}
