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
}

/// `<claude dir>/maya/actions.json`.
pub fn path(claude_dir: &Path) -> PathBuf {
    claude_dir.join("maya").join("actions.json")
}

/// Reads the file. One that cannot be read is renamed to `<name>.bad`.
pub fn load(path: &Path) -> Loaded {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::Fresh(WorkFile::default()),
        Err(_) => return set_aside(path),
    };
    match serde_json::from_str::<WorkFile>(&text) {
        Ok(f) => Loaded::Ok(f),
        Err(_) => set_aside(path),
    }
}

fn set_aside(path: &Path) -> Loaded {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".bad");
    let kept_as = path.with_file_name(name);
    let _ = std::fs::rename(path, &kept_as);
    Loaded::Bad { kept_as }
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
        let mut f = WorkFile { version: 1, items: vec![], applied: vec![], recent: vec![] };
        let op = Op {
            id: "o1".into(),
            at: 1,
            by: CreatedBy::You,
            kind: OpKind::Add { title: "T".into(), detail: None, link: None, source: None },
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
}
