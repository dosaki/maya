//! Routines on this machine: what the user asked Maya to run on a schedule,
//! the state that says which slots are used up, each routine's run history
//! and the questions its runs are waiting on. The files live under
//! `~/.claude/maya/routines/`; the schedule maths is in `schedule`.

pub mod brain;
pub mod inbox;
pub mod run;
pub mod schedule;
pub mod view;

use crate::config::write_private_atomic;
use crate::model::Harness;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// How many runs a routine's history keeps.
pub const KEEP_RUNS: usize = 50;
/// The time limit of a new routine, in minutes.
pub const DEFAULT_LIMIT_MIN: u32 = 30;
/// How long a routine's instructions may be, in characters.
pub const INSTRUCTIONS_MAX: usize = 20_000;

fn default_limit() -> u32 {
    DEFAULT_LIMIT_MIN
}

/// Days of the week as a mask: bit 0 is Monday, bit 6 is Sunday. `0` means every day.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(transparent)]
pub struct Days(pub u8);

impl Days {
    pub const WEEKDAYS: Days = Days(0b001_1111);
    pub const WEEKENDS: Days = Days(0b110_0000);

    /// Whether the day (0 = Monday … 6 = Sunday) is chosen.
    pub fn has(self, weekday: u32) -> bool {
        let mask = self.0 & 0b111_1111;
        mask == 0 || weekday < 7 && mask & (1 << weekday) != 0
    }
}

/// A time of day window, in minutes after midnight. Slots include `to`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub from: u16,
    pub to: u16,
}

/// When a routine runs, in this machine's local time.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Schedule {
    /// Every `minutes` minutes, counted from the window's start (or midnight).
    /// The count restarts each day, at the window start (or midnight).
    Every {
        minutes: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<Window>,
        #[serde(default)]
        days: Days,
    },
    /// At fixed times of day (minutes after midnight).
    At {
        times: Vec<u16>,
        #[serde(default)]
        days: Days,
    },
    /// Once, at a unix ms time.
    Once { at: u64 },
    /// Only when the user asks.
    Manual,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub instructions: String,
    pub agent: Harness,
    /// The custom agent's id, when `agent` is one the user made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// `None` is the routine's own folder (see `work_folder`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub schedule: Schedule,
    #[serde(default = "default_limit")]
    pub limit_min: u32,
    pub enabled: bool,
    pub created_at: u64,
    /// "Maya (herself)": at its time Maya hands the instructions to her brain; no agent runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub herself: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Running,
    Done,
    Failed,
    TimedOut,
    Stopped,
    Skipped,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Trigger {
    Schedule,
    RunNow,
    Answer,
}

/// A routine's bookkeeping, kept beside its definition.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    /// Slots up to here (unix ms) are used up.
    #[serde(default)]
    pub since: u64,
    /// Failed or timed-out runs in a row.
    #[serde(default)]
    pub failures: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub id: String,
    pub routine: String,
    pub started: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Started more than 2 minutes after its slot.
    #[serde(default)]
    pub late: bool,
    pub trigger: Trigger,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// A question a run asked the user and is waiting on.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub id: String,
    pub routine: String,
    pub run: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    pub at: u64,
}

/// The newest `routines.json` version this Maya can read.
pub const VERSION: u32 = 1;

fn current_version() -> u32 {
    VERSION
}

/// `routines.json`: every routine and its state.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoutinesFile {
    #[serde(default = "current_version")]
    pub version: u32,
    #[serde(default)]
    pub routines: Vec<Routine>,
    #[serde(default)]
    pub state: BTreeMap<String, State>,
}

impl Default for RoutinesFile {
    fn default() -> Self {
        RoutinesFile { version: VERSION, routines: vec![], state: BTreeMap::new() }
    }
}

/// `~/.claude/maya/routines`, given the claude folder.
pub fn dir(claude_dir: &Path) -> PathBuf {
    claude_dir.join("maya").join("routines")
}

/// The folder the user chose for the routine's runs, trimmed; None for
/// the routine's own.
pub fn chosen_folder(routine: &Routine) -> Option<&str> {
    routine.folder.as_deref().map(str::trim).filter(|f| !f.is_empty())
}

/// Where a routine's runs work: the folder the user chose, or the
/// routine's own (`<id>/work/`, beside its runs and logs) when they chose none.
pub fn work_folder(dir: &Path, routine: &Routine) -> PathBuf {
    match chosen_folder(routine) {
        Some(folder) => crate::config::expand_home(folder),
        None => dir.join(&routine.id).join("work"),
    }
}

pub fn log_path(dir: &Path, id: &str, run: &str) -> PathBuf {
    dir.join(id).join("logs").join(format!("{run}.log"))
}

fn runs_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(id).join("runs.json")
}

fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    write_private_atomic(path, &bytes)
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

impl RoutinesFile {
    /// Reads `routines.json`; a missing one is empty. A file that doesn't
    /// parse, or is from a newer Maya, is renamed to `routines.json.bad`
    /// (the bytes are kept), a line is logged and the list starts empty, so
    /// a later save can't wipe it. Err (logged) when the file can't be read
    /// or set aside: it is left as it is, and nothing may save over it.
    pub fn load(dir: &Path) -> Result<RoutinesFile, String> {
        let path = dir.join("routines.json");
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(RoutinesFile::default()),
            Err(e) => {
                let e = format!("cannot read {}: {e}", path.display());
                crate::log::line("routines", &e);
                return Err(e);
            }
        };
        match serde_json::from_slice::<RoutinesFile>(&bytes) {
            Ok(f) if f.version <= VERSION => Ok(f),
            parsed => {
                let why = if parsed.is_ok() { "is from a newer Maya" } else { "could not be read" };
                match crate::work::store::set_aside(&path) {
                    crate::work::store::Loaded::Unreadable(e) => {
                        let e = format!("{} {why}: {e}", path.display());
                        crate::log::line("routines", &e);
                        Err(e)
                    }
                    crate::work::store::Loaded::Bad { kept_as } => {
                        crate::log::line("routines", format!("{} {why}; kept as {} and starting empty", path.display(), kept_as.display()));
                        Ok(RoutinesFile::default())
                    }
                    _ => Ok(RoutinesFile::default()),
                }
            }
        }
    }

    pub fn save(dir: &Path, file: &RoutinesFile) -> Result<(), String> {
        write_json(&dir.join("routines.json"), file)
    }
}

pub fn load_runs(dir: &Path, id: &str) -> Vec<RunRecord> {
    read_json(&runs_path(dir, id))
}

/// Saves a routine's runs, keeping the newest `KEEP_RUNS` (by start time, the
/// order given is kept) and deleting the logs of the rest. A `Running` record
/// is never dropped and doesn't count towards the 50.
pub fn save_runs(dir: &Path, id: &str, runs: &[RunRecord]) -> Result<(), String> {
    let mut by_age: Vec<usize> = (0..runs.len()).filter(|&i| runs[i].outcome != Outcome::Running).collect();
    by_age.sort_by_key(|&i| std::cmp::Reverse(runs[i].started));
    let dropped: std::collections::HashSet<usize> = by_age.into_iter().skip(KEEP_RUNS).collect();
    let kept: Vec<&RunRecord> = runs.iter().enumerate().filter(|(i, _)| !dropped.contains(i)).map(|(_, r)| r).collect();
    write_json(&runs_path(dir, id), &kept)?;
    for i in dropped {
        let _ = std::fs::remove_file(log_path(dir, id, &runs[i].id));
    }
    Ok(())
}

pub fn load_waiting(dir: &Path) -> Vec<Question> {
    read_json(&dir.join("waiting.json"))
}

pub fn save_waiting(dir: &Path, questions: &[Question]) -> Result<(), String> {
    write_json(&dir.join("waiting.json"), questions)
}

fn check_days(d: Days) -> Result<(), String> {
    if d.0 & 0b1000_0000 != 0 {
        return Err("The days are Monday to Sunday.".into());
    }
    Ok(())
}

/// Whether `id` is empty (not saved yet) or `routine-<digits>`.
fn id_is_ours(id: &str) -> bool {
    id.is_empty() || id.strip_prefix("routine-").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// A herself routine runs no agent: it takes `Other` and no custom agent, model or folder.
pub fn normalize_herself(r: &mut Routine) {
    if r.herself {
        r.agent = Harness::Other;
        r.custom = None;
        r.model = None;
        r.folder = None;
    }
}

/// Why a routine can't be saved, in words for the user. The name and the
/// instructions are measured as given.
pub fn validate(r: &Routine) -> Result<(), String> {
    if !id_is_ours(&r.id) {
        return Err("That routine id is not one Maya made.".into());
    }
    if r.name.trim().is_empty() || !(1..=80).contains(&r.name.chars().count()) {
        return Err("A routine's name takes 1 to 80 characters.".into());
    }
    if r.instructions.trim().is_empty() {
        return Err("A routine needs instructions.".into());
    }
    if r.instructions.chars().count() > INSTRUCTIONS_MAX {
        return Err(format!("The instructions are longer than {INSTRUCTIONS_MAX} characters."));
    }
    if r.agent == Harness::Other && !r.herself {
        return Err("Pick an agent.".into());
    }
    if chosen_folder(r).is_some_and(|f| !crate::config::expand_home(f).is_absolute()) {
        return Err("The folder must be a full path, like ~/dev/repo or /Users/you/dev/repo.".into());
    }
    if !(1..=720).contains(&r.limit_min) {
        return Err("The time limit is 1 to 720 minutes.".into());
    }
    match &r.schedule {
        Schedule::Every { minutes, window, days } => {
            if !(1..=1440).contains(minutes) {
                return Err("\"Every\" takes 1 to 1440 minutes.".into());
            }
            if window.is_some_and(|w| w.from >= w.to || w.to >= 1440) {
                return Err("The window has to end after it starts, before midnight.".into());
            }
            check_days(*days)?;
        }
        Schedule::At { times, days } => {
            check_days(*days)?;
            if times.is_empty() {
                return Err("Pick at least one time of day.".into());
            }
            if times.iter().any(|&t| t >= 1440) {
                return Err("A time of day is before midnight.".into());
            }
        }
        Schedule::Once { .. } | Schedule::Manual => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routine() -> Routine {
        Routine {
            id: "routine-1".into(),
            name: "Morning digest".into(),
            instructions: "Summarise my inbox.".into(),
            agent: Harness::ClaudeCode,
            custom: None,
            model: None,
            folder: None,
            schedule: Schedule::Every { minutes: 15, window: Some(Window { from: 480, to: 1140 }), days: Days::WEEKDAYS },
            limit_min: 30,
            enabled: true,
            created_at: 1,
            herself: false,
        }
    }

    fn run(id: &str, started: u64) -> RunRecord {
        RunRecord { id: id.into(), routine: "routine-1".into(), started, ended: Some(started + 1), outcome: Outcome::Done, summary: None, cost_usd: None, error: None, late: false, trigger: Trigger::Schedule, notes: vec![] }
    }

    #[test]
    fn a_herself_routine_needs_no_agent() {
        let mut r = routine();
        r.agent = Harness::Other;
        assert_eq!(validate(&r).err().as_deref(), Some("Pick an agent."));
        r.herself = true;
        assert_eq!(validate(&r), Ok(()));
        let mut full = Routine { agent: Harness::Codex, custom: Some("c".into()), model: Some("m".into()), folder: Some("~/x".into()), herself: true, ..routine() };
        normalize_herself(&mut full);
        assert_eq!((full.agent, full.custom, full.model, full.folder), (Harness::Other, None, None, None));
        let mut plain = Routine { agent: Harness::Codex, custom: Some("c".into()), ..routine() };
        normalize_herself(&mut plain);
        assert_eq!((plain.agent, plain.custom.as_deref()), (Harness::Codex, Some("c")), "only a herself routine is changed");
    }

    #[test]
    fn validate_refuses_bad_routines() {
        assert_eq!(validate(&routine()), Ok(()));
        let bad = |f: &dyn Fn(&mut Routine)| {
            let mut r = routine();
            f(&mut r);
            validate(&r).is_err()
        };
        for id in ["r1", "routine-", "routine-1a", "../x"] {
            assert!(bad(&|r| r.id = id.into()), "{id}");
        }
        assert!(!bad(&|r| r.id = String::new()));
        assert!(bad(&|r| r.schedule = Schedule::Every { minutes: 5, window: Some(Window { from: 0, to: 1440 }), days: Days(0) }));
        assert!(!bad(&|r| r.schedule = Schedule::Every { minutes: 5, window: Some(Window { from: 0, to: 1439 }), days: Days(0) }));
        assert!(bad(&|r| r.schedule = Schedule::At { times: vec![540], days: Days(0b1000_0001) }));
        assert!(bad(&|r| r.schedule = Schedule::Every { minutes: 5, window: None, days: Days(128) }));
        assert!(bad(&|r| r.name = String::new()));
        assert!(bad(&|r| r.name = "  ".into()));
        assert!(bad(&|r| r.name = "x".repeat(81)));
        assert!(!bad(&|r| r.name = "x".repeat(80)));
        assert!(bad(&|r| r.instructions = " \n".into()));
        assert!(!bad(&|r| r.instructions = "é".repeat(20_000)));
        let mut long = routine();
        long.instructions = "é".repeat(20_001);
        assert_eq!(validate(&long).err().as_deref(), Some("The instructions are longer than 20000 characters."));
        let mut other = routine();
        other.agent = Harness::Other;
        assert_eq!(validate(&other).err().as_deref(), Some("Pick an agent."));
        assert!(bad(&|r| r.limit_min = 0));
        assert!(bad(&|r| r.limit_min = 721));
        assert!(!bad(&|r| r.limit_min = 720));
        assert!(bad(&|r| r.schedule = Schedule::Every { minutes: 0, window: None, days: Days(0) }));
        assert!(bad(&|r| r.schedule = Schedule::Every { minutes: 1441, window: None, days: Days(0) }));
        assert!(!bad(&|r| r.schedule = Schedule::Every { minutes: 1440, window: None, days: Days(0) }));
        assert!(bad(&|r| r.schedule = Schedule::Every { minutes: 5, window: Some(Window { from: 600, to: 600 }), days: Days(0) }));
        assert!(bad(&|r| r.schedule = Schedule::At { times: vec![], days: Days(0) }));
        assert!(bad(&|r| r.schedule = Schedule::At { times: vec![540, 1440], days: Days(0) }));
        assert!(!bad(&|r| r.schedule = Schedule::At { times: vec![0, 1439], days: Days(0) }));
        assert!(!bad(&|r| r.schedule = Schedule::Manual));
    }

    #[test]
    fn a_chosen_folder_is_a_full_path() {
        let mut r = routine();
        let full = std::env::temp_dir().join("repo").display().to_string();
        for ok in [None, Some("  "), Some("~"), Some("~/dev/repo"), Some(full.as_str())] {
            r.folder = ok.map(String::from);
            assert_eq!(validate(&r), Ok(()), "{ok:?}");
        }
        for relative in ["dev/repo", "./repo", "~user/repo"] {
            r.folder = Some(relative.into());
            assert_eq!(validate(&r).err().as_deref(), Some("The folder must be a full path, like ~/dev/repo or /Users/you/dev/repo."), "{relative}");
        }
    }

    #[test]
    fn runs_keep_the_newest_50_and_drop_old_logs() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let runs: Vec<RunRecord> = (0..53).map(|i| run(&format!("run{i}"), 1000 + i)).collect();
        for r in &runs {
            let log = log_path(dir, "routine-1", &r.id);
            std::fs::create_dir_all(log.parent().unwrap()).unwrap();
            std::fs::write(&log, "x").unwrap();
        }
        save_runs(dir, "routine-1", &runs).unwrap();
        let back = load_runs(dir, "routine-1");
        assert_eq!(back.len(), 50);
        assert_eq!(back.first().unwrap().id, "run3");
        assert_eq!(back.last().unwrap().id, "run52");
        for i in 0..3 {
            assert!(!log_path(dir, "routine-1", &format!("run{i}")).exists(), "run{i}");
        }
        assert!(log_path(dir, "routine-1", "run3").exists());
        assert!(log_path(dir, "routine-1", "run52").exists());
    }

    #[test]
    fn running_records_are_never_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut running = run("live", 1);
        running.outcome = Outcome::Running;
        running.ended = None;
        let mut runs = vec![running];
        runs.extend((0..60).map(|i| {
            let mut r = run(&format!("s{i}"), 1000 + i);
            r.outcome = Outcome::Skipped;
            r
        }));
        for r in &runs {
            let log = log_path(dir, "routine-1", &r.id);
            std::fs::create_dir_all(log.parent().unwrap()).unwrap();
            std::fs::write(&log, "x").unwrap();
        }
        save_runs(dir, "routine-1", &runs).unwrap();
        let back = load_runs(dir, "routine-1");
        assert_eq!(back.len(), 51);
        assert!(back.iter().any(|r| r.id == "live"));
        assert!(log_path(dir, "routine-1", "live").exists());
        assert!(!log_path(dir, "routine-1", "s0").exists());
        assert!(log_path(dir, "routine-1", "s10").exists());
    }

    #[test]
    fn a_bad_or_newer_routines_file_is_set_aside_not_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("routines.json"), "{ not json").unwrap();
        assert_eq!(RoutinesFile::load(dir), Ok(RoutinesFile::default()));
        assert!(!dir.join("routines.json").exists());
        assert_eq!(std::fs::read(dir.join("routines.json.bad")).unwrap(), b"{ not json");
        let newer = br#"{"version":99,"routines":[],"state":{}}"#;
        std::fs::write(dir.join("routines.json"), newer).unwrap();
        assert_eq!(RoutinesFile::load(dir), Ok(RoutinesFile::default()));
        assert!(!dir.join("routines.json").exists());
        assert_eq!(std::fs::read(dir.join("routines.json.bad.1")).unwrap(), newer);
    }

    #[test]
    fn a_routines_file_that_cannot_be_read_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // A folder where the file should be: reading it fails, and not as "not found".
        std::fs::create_dir_all(dir.join("routines.json")).unwrap();
        assert!(RoutinesFile::load(dir).is_err());
        assert!(dir.join("routines.json").is_dir(), "left as it was");
    }

    #[test]
    fn missing_files_read_as_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("nothing");
        assert_eq!(RoutinesFile::load(&dir), Ok(RoutinesFile::default()));
        assert!(load_runs(&dir, "routine-1").is_empty());
        assert!(load_waiting(&dir).is_empty());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("routines.json"), "{ not json").unwrap();
        std::fs::write(dir.join("waiting.json"), "[1,2").unwrap();
        assert_eq!(RoutinesFile::load(&dir), Ok(RoutinesFile::default()));
        assert!(load_waiting(&dir).is_empty());
    }

    #[test]
    fn files_round_trip_and_the_wire_form_is_camel_case() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("routines");
        let mut file = RoutinesFile::default();
        file.routines.push(routine());
        file.state.insert("routine-1".into(), State { since: 5, failures: 2 });
        RoutinesFile::save(&dir, &file).unwrap();
        assert_eq!(RoutinesFile::load(&dir), Ok(file));
        let text = std::fs::read_to_string(dir.join("routines.json")).unwrap();
        assert!(text.contains("\"limitMin\"") && text.contains("\"createdAt\"") && text.contains("\"kind\": \"every\""), "{text}");
        assert!(text.contains("\"days\": 31"), "{text}");

        let q = Question { id: "q1".into(), routine: "routine-1".into(), run: "run1".into(), question: "Which?".into(), options: vec!["a".into()], at: 9 };
        save_waiting(&dir, std::slice::from_ref(&q)).unwrap();
        assert_eq!(load_waiting(&dir), vec![q]);

        let mut r = run("run1", 10);
        r.outcome = Outcome::TimedOut;
        r.cost_usd = Some(0.5);
        r.trigger = Trigger::RunNow;
        save_runs(&dir, "routine-1", std::slice::from_ref(&r)).unwrap();
        let text = std::fs::read_to_string(dir.join("routine-1").join("runs.json")).unwrap();
        assert!(text.contains("\"timedOut\"") && text.contains("\"costUsd\"") && text.contains("\"runNow\""), "{text}");
        assert_eq!(load_runs(&dir, "routine-1"), vec![r]);
    }

    #[test]
    fn the_work_folder_is_the_routines_own_unless_chosen() {
        let dir = Path::new("/c/maya/routines");
        let mut r = routine();
        // Its own work folder sits beside its runs and logs, out of the agent's way.
        assert_eq!(work_folder(dir, &r), dir.join("routine-1").join("work"));
        r.folder = Some("  ".into());
        assert_eq!(work_folder(dir, &r), dir.join("routine-1").join("work"));
        r.folder = Some("/work/repo".into());
        assert_eq!(work_folder(dir, &r), PathBuf::from("/work/repo"));
        r.folder = Some(" ~/dev/repo ".into());
        assert_eq!(work_folder(dir, &r), dirs::home_dir().unwrap().join("dev/repo"));
        assert_eq!(log_path(dir, "routine-1", "run9"), dir.join("routine-1").join("logs").join("run9.log"));
        assert_eq!(super::dir(Path::new("/home/u/.claude")), PathBuf::from("/home/u/.claude/maya/routines"));
    }

    #[test]
    fn days_masks() {
        assert!(Days(0).has(6) && Days(127).has(3));
        assert!(Days::WEEKDAYS.has(0) && Days::WEEKDAYS.has(4) && !Days::WEEKDAYS.has(5));
        assert!(Days::WEEKENDS.has(6) && !Days::WEEKENDS.has(0));
        assert_eq!(serde_json::to_string(&Days(5)).unwrap(), "5");
    }
}
