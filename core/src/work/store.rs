//! The action list on disk: `<claude dir>/maya/actions.json`.

use crate::work::action::WorkFile;
use std::path::{Path, PathBuf};

/// What reading the file found.
#[derive(Debug, PartialEq)]
pub enum Loaded {
    /// There was no file: an empty list.
    Fresh(WorkFile),
    Ok(WorkFile),
    /// The file could not be read; it was renamed to `kept_as` and the list starts empty.
    Bad { kept_as: PathBuf },
    /// The file could not be read, or set aside; it is untouched and nothing should overwrite it.
    Unreadable(String),
}

/// `<claude dir>/maya/actions.json`.
pub fn path(claude_dir: &Path) -> PathBuf {
    claude_dir.join("maya").join("actions.json")
}

/// Reads the file. One that is read but does not parse is renamed to
/// `<name>.bad` (or `.bad.1`, `.bad.2` … when one is kept already). One that
/// cannot be read at all, or cannot be set aside, or is of a newer version
/// (whose fields this Maya would drop on saving), is left where it is.
pub fn load(path: &Path) -> Loaded {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::Fresh(WorkFile::default()),
        Err(e) => return Loaded::Unreadable(format!("{}: {e}", path.display())),
    };
    match serde_json::from_slice::<WorkFile>(&bytes) {
        Ok(f) if f.version > VERSION => {
            Loaded::Unreadable(format!("{} is from a newer Maya (version {}); update Maya", path.display(), f.version))
        }
        Ok(f) => Loaded::Ok(f),
        Err(_) => set_aside(path),
    }
}

/// The newest file version this Maya can read.
pub const VERSION: u32 = 1;

/// Reads the file and changes nothing, for a reader beside the app
/// (`maya-hook`): no file is an empty list; one that cannot be read, does
/// not parse or is of a newer version is an error naming it.
pub fn read_only(path: &Path) -> Result<WorkFile, String> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(WorkFile::default()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let file: WorkFile = serde_json::from_slice(&bytes).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if file.version > VERSION {
        return Err(format!("{} is from a newer Maya (version {}); update Maya", path.display(), file.version));
    }
    Ok(file)
}

pub(crate) fn set_aside(path: &Path) -> Loaded {
    let name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    let mut n = 0u32;
    let kept_as = loop {
        let mut candidate = name.clone();
        candidate.push(if n == 0 { ".bad".to_string() } else { format!(".bad.{n}") });
        let candidate = path.with_file_name(candidate);
        if std::fs::symlink_metadata(&candidate).is_err() {
            break candidate;
        }
        n += 1;
    };
    match std::fs::rename(path, &kept_as) {
        Ok(()) => Loaded::Bad { kept_as },
        Err(e) => Loaded::Unreadable(format!("could not set {} aside: {e}", path.display())),
    }
}

/// Writes the file to a temp name beside it, then renames it over.
pub fn save(path: &Path, file: &WorkFile) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
    crate::config::write_private_atomic(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::action::*;

    #[test]
    fn store_round_trip() {
        let t = tempfile::tempdir().unwrap();
        let p = path(t.path());
        assert!(p.ends_with(std::path::Path::new("maya").join("actions.json")));
        assert!(matches!(load(&p), Loaded::Fresh(f) if f.items.is_empty() && f.version == 1));
        let mut f = WorkFile::default();
        let op = Op {
            id: "o1".into(),
            at: 1,
            by: CreatedBy::You,
            kind: OpKind::Add { title: "T".into(), detail: None, link: None, source: None, title_by: None, due: None },
            origin: None,
        };
        apply(&mut f, &op, 1).unwrap();
        save(&p, &f).unwrap();
        assert_eq!(load(&p), Loaded::Ok(f));
        assert!(!p.with_file_name("actions.json.tmp").exists());
    }

    #[test]
    fn a_bad_file_is_kept_aside() {
        let t = tempfile::tempdir().unwrap();
        let p = path(t.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "not json {").unwrap();
        let Loaded::Bad { kept_as } = load(&p) else { panic!("expected Bad") };
        assert!(kept_as.ends_with("actions.json.bad"));
        assert_eq!(std::fs::read_to_string(&kept_as).unwrap(), "not json {");
        assert!(!p.exists());
        assert!(matches!(load(&p), Loaded::Fresh(_)));
    }

    #[test]
    fn an_unreadable_path_is_an_error_not_a_bad_file() {
        let t = tempfile::tempdir().unwrap();
        let p = path(t.path());
        std::fs::create_dir_all(&p).unwrap(); // a folder where the file should be
        assert!(matches!(load(&p), Loaded::Unreadable(_)));
        assert!(p.is_dir(), "nothing was renamed");
        assert!(!p.with_file_name("actions.json.bad").exists());
    }

    #[test]
    fn a_second_bad_file_does_not_overwrite_the_first() {
        let t = tempfile::tempdir().unwrap();
        let p = path(t.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "first {").unwrap();
        let Loaded::Bad { kept_as: one } = load(&p) else { panic!("expected Bad") };
        std::fs::write(&p, "second {").unwrap();
        let Loaded::Bad { kept_as: two } = load(&p) else { panic!("expected Bad") };
        std::fs::write(&p, "third {").unwrap();
        let Loaded::Bad { kept_as: three } = load(&p) else { panic!("expected Bad") };
        assert!(one.ends_with("actions.json.bad"));
        assert!(two.ends_with("actions.json.bad.1"));
        assert!(three.ends_with("actions.json.bad.2"));
        assert_eq!(std::fs::read_to_string(one).unwrap(), "first {");
        assert_eq!(std::fs::read_to_string(two).unwrap(), "second {");
        assert_eq!(std::fs::read_to_string(three).unwrap(), "third {");
    }

    #[test]
    fn read_only_changes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let p = path(t.path());
        assert_eq!(read_only(&p), Ok(WorkFile::default()), "no file is an empty list");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "not json {").unwrap();
        assert!(read_only(&p).unwrap_err().contains("actions.json"));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "not json {", "left where it is");
        assert!(!p.with_file_name("actions.json.bad").exists());
        std::fs::write(&p, r#"{"version":2,"items":[]}"#).unwrap();
        assert!(read_only(&p).unwrap_err().contains("newer"));
        let f = WorkFile { recent: vec![], ..WorkFile::default() };
        save(&p, &f).unwrap();
        assert_eq!(read_only(&p), Ok(f));
    }

    #[test]
    fn a_newer_file_is_left_alone() {
        let t = tempfile::tempdir().unwrap();
        let p = path(t.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let newer = r#"{"version":2,"items":[],"future":true}"#;
        std::fs::write(&p, newer).unwrap();
        let Loaded::Unreadable(why) = load(&p) else { panic!("expected Unreadable") };
        assert!(why.contains("newer"), "{why}");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), newer, "untouched");
        assert!(!p.with_file_name("actions.json.bad").exists(), "not set aside");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_set_aside_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let p = path(t.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "not json {").unwrap();
        let dir = p.parent().unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let got = load(&p);
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        if std::fs::write(dir.join("probe"), "").is_ok() && matches!(got, Loaded::Bad { .. }) {
            return; // running as root: the folder was writable anyway
        }
        assert!(matches!(got, Loaded::Unreadable(_)), "got {got:?}");
        assert!(p.exists());
    }
}
