//! Routines on this machine, the app side: the service that keeps the
//! routines, their runs and the questions they wait on; the scheduler loop
//! that starts what is due and takes what runs send (`notify`, `tell_maya`,
//! `ask_user`); and the Routines tab's commands.

use crate::AppState;
use maya_core::config::NetworkRole;
use maya_core::custom_agent::CustomAgent;
use maya_core::log;
use maya_core::model::Harness;
use maya_core::net::protocol::new_id;
use maya_core::notify;
use maya_core::program::{self, Program};
use maya_core::routine::inbox::{self, Note, NoteKind};
use maya_core::routine::run::{self, McpServer, RunSpec};
use maya_core::net::protocol::{CommandKind, Request};
use maya_core::net::routing::ROUTE_TIMEOUT;
use maya_core::routine::view::{merged, LiveRun, MachineRoutines, MayaNote, RoutineAlert, RoutineOp, RoutineRow, RoutinesSnapshot, SeenAlerts, Told, ALERTS_KEPT, ALERT_FRESH_MS, TOLD_KEPT};
use serde_json::Value;
use maya_core::routine::{self, schedule, Outcome, Question, Routine, RoutinesFile, RunRecord, State, Trigger};
use maya_core::store::now_ms;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

/// How often the runs' notes are taken.
const POLL: Duration = Duration::from_secs(1);
/// How often the schedules are checked.
const CHECK_EVERY: Duration = Duration::from_secs(15);
/// Notes taken a tick at most; the rest wait for the next.
const NOTES_PER_TICK: usize = 50;
/// Banners a run's notes raise at most; the rest are kept on its record.
const BANNERS_PER_RUN: u32 = 5;
/// Questions a run asks at most; the rest are kept on its record as "Asked: …".
const QUESTIONS_PER_RUN: u32 = 5;
/// Notes a run's record keeps at most; later ones are dropped.
const NOTES_PER_RUN: usize = 50;
/// How much of a run's log the Routines tab is sent.
const LOG_TAIL: u64 = 256 * 1024;
/// How long a quitting Maya waits for its runs to end.
const QUIT_WAIT: Duration = Duration::from_secs(3);

/// A run under way.
pub struct Live {
    pub run: String,
    pub started: u64,
    pub stop: Arc<AtomicBool>,
    /// Banners its notes raised so far.
    banners: u32,
    /// Questions it asked so far.
    questions: u32,
}

/// What a note from a run asks the app to do once the lock is released.
#[derive(Debug, PartialEq)]
pub enum Effect {
    Banner { title: String, body: String, speak: Option<String> },
    Nothing,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoutinesView {
    pub routines: Vec<RoutineRow>,
    pub waiting: Vec<Question>,
    /// This Maya runs the routines; false when another Maya on this machine does.
    pub scheduler: bool,
    /// This machine's name on the network.
    pub machine: String,
    /// The other machines' routines: on a main from the assistants, on an
    /// assistant the main's last snapshot.
    pub others: Vec<MachineRoutines>,
    /// This Maya can answer a question and read a log of another machine's
    /// routine; false on an assistant, which the main refuses without the
    /// control switch only a phone has.
    pub answers_others: bool,
    /// This Maya runs Maya's brain, so a routine can be "Maya (herself)" here.
    pub herself: bool,
}

/// The routines of the other machines, and this machine's copy for them.
/// Lock rule: never held with another lock, nor across a send, a banner or speech.
#[derive(Default)]
pub(crate) struct RoutinesNet {
    /// The copy `emit` last built.
    pub own: Option<MachineRoutines>,
    /// On a main, from the remote boards; on an assistant, the main's last snapshot.
    pub others: Vec<MachineRoutines>,
    pub seen: SeenAlerts,
    /// The notes for the brain already posted to her, apart from the banners' `seen`.
    pub told_seen: SeenAlerts,
    /// The page's view `emit` last built, with no `others`: shown again when
    /// only the other machines changed, with no file read.
    view: Option<RoutinesView>,
    /// The number `next_copy` gave the copy kept in `own`.
    built: u64,
}

impl RoutinesNet {
    /// Keeps `own` (and `view`, when given) built as copy number `n`, unless
    /// a later copy is kept already: a slow `emit` must not put back an
    /// older one.
    fn keep(&mut self, n: u64, own: MachineRoutines, view: Option<RoutinesView>) {
        if n < self.built {
            return;
        }
        self.built = n;
        self.own = Some(own);
        if view.is_some() {
            self.view = view;
        }
    }

    /// Forgets the other machines' routines; whether there were any.
    fn forget_others(&mut self) -> bool {
        !std::mem::take(&mut self.others).is_empty()
    }
}

/// A run `begin` let start: what its thread needs.
pub struct Start {
    pub routine: Routine,
    pub record: RunRecord,
    pub stop: Arc<AtomicBool>,
    pub program: Program,
    pub prompt: String,
}

pub enum Begun {
    Run(Box<Start>),
    /// The agent could not start: the run is recorded as failed.
    Failed { record: RunRecord, banner: Option<String> },
}

pub struct RoutineService {
    /// `~/.claude/maya/routines`.
    pub dir: PathBuf,
    pub file: RoutinesFile,
    pub waiting: Vec<Question>,
    /// The run under way for each routine, by routine id.
    pub running: HashMap<String, Live>,
    /// Maya is quitting: no run starts.
    pub quitting: bool,
    /// Why the routines can't be saved: `routines.json` couldn't be read,
    /// so saving would overwrite it.
    unreadable: Option<String>,
    /// `scheduler.lock`, held while this Maya runs the routines: one Maya
    /// on a machine does. None in the others, which change nothing.
    scheduler: Option<std::fs::File>,
    /// The banners raised lately, newest last, at most `ALERTS_KEPT`: they
    /// travel in this machine's copy so every Maya shows them.
    pub alerts: VecDeque<RoutineAlert>,
    /// The notes for Maya's brain made lately, newest last, at most
    /// `TOLD_KEPT`: they travel in this machine's copy like `alerts`.
    pub told: VecDeque<MayaNote>,
    /// When this Maya started and the alerts made since: an alert's id.
    born: u64,
    made: u64,
    /// The copies built for the others so far (`next_copy`).
    copies: u64,
}

/// The title of a routine's third failure's banner.
const FAILING: &str = "A routine keeps failing";

/// How a routine's agent starts: its custom agent's command, or its kind's
/// binary. Err with the reason when the custom agent is gone (or is now of
/// another kind) or the binary can't be found.
pub fn resolve(r: &Routine, custom: Option<&CustomAgent>) -> Result<Program, String> {
    let custom = match r.custom.as_deref() {
        None => None,
        Some(id) => Some(custom.filter(|c| c.id == id && c.kind == r.agent).ok_or_else(|| format!("The custom agent this routine runs with ({id}) is gone."))?),
    };
    program::program_for(r.agent, custom)
}

/// The Harness's serde name, as `MAYA_AGENT` carries it.
fn agent_name(agent: Harness) -> String {
    serde_json::to_value(agent).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
}

/// What `run::run` needs for `start`: the routine's folder, the log, the
/// time limit, `MAYA_ROUTINE`, `MAYA_RUN`, `MAYA_ROUTINE_NAME` and
/// `MAYA_AGENT`, and Maya's tool server (`hook`) when it is installed. A
/// built-in agent also gets `user_path`, the user's own `PATH` (a custom
/// agent's login shell sets its own).
pub fn spec_for(dir: &Path, hook: Option<PathBuf>, user_path: Option<&str>, start: &Start) -> RunSpec {
    let r = &start.routine;
    let mut env = vec![
        ("MAYA_ROUTINE".to_string(), r.id.clone()),
        ("MAYA_RUN".to_string(), start.record.id.clone()),
        ("MAYA_ROUTINE_NAME".to_string(), r.name.clone()),
        ("MAYA_AGENT".to_string(), agent_name(r.agent)),
    ];
    let mcp = hook.map(|command| McpServer { command, env: env.clone() });
    if let (Program::Binary(_), Some(path)) = (&start.program, user_path) {
        env.push(("PATH".to_string(), path.to_string()));
    }
    RunSpec {
        agent: r.agent,
        program: start.program.clone(),
        model: r.model.clone(),
        name: r.name.clone(),
        prompt: start.prompt.clone(),
        cwd: routine::work_folder(dir, r),
        mcp,
        env,
        log: routine::log_path(dir, &r.id, &start.record.id),
        limit: Duration::from_secs(u64::from(r.limit_min) * 60),
        own_cwd: routine::chosen_folder(r).is_none(),
    }
}

/// Whether `id` is `routine-<digits>`, so `dir/<id>` is one of ours.
fn routine_id(id: &str) -> bool {
    id.strip_prefix("routine-").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `id` is a run id Maya made: `run-` and URL-safe characters.
fn run_id(id: &str) -> bool {
    id.strip_prefix("run-").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
}

/// `title` as a sentence: a full stop unless it ends with one already.
fn sentence(title: &str) -> String {
    let t = title.trim();
    if t.ends_with(['.', '!', '?']) { t.to_string() } else { format!("{t}.") }
}

impl RoutineService {
    /// Reads the routines and the questions waiting. It runs none of them
    /// until `claim` says this Maya runs the routines.
    pub fn load(dir: PathBuf) -> RoutineService {
        let (file, unreadable) = match RoutinesFile::load(&dir) {
            Ok(file) => (file, None),
            Err(_) => (RoutinesFile::default(), Some(format!("Maya couldn't read your routines file; fix or move {} and restart.", dir.join("routines.json").display()))),
        };
        let waiting = routine::load_waiting(&dir);
        RoutineService { dir, file, waiting, running: HashMap::new(), quitting: false, unreadable, scheduler: None, alerts: VecDeque::new(), told: VecDeque::new(), born: now_ms(), made: 0, copies: 0 }
    }

    /// Whether this Maya runs the routines, taking `scheduler.lock` when no
    /// other Maya on this machine holds it. On taking it the routines are
    /// read again (the Maya that had them may have changed them), and a run
    /// still marked running was cut short when that Maya ended: it reads as
    /// stopped.
    pub fn claim(&mut self) -> bool {
        if self.scheduler.is_some() {
            return true;
        }
        if self.quitting {
            return false;
        }
        let Some(lock) = scheduler_lock(&self.dir) else { return false };
        let fresh = RoutineService::load(self.dir.clone());
        (self.file, self.waiting, self.unreadable, self.scheduler) = (fresh.file, fresh.waiting, fresh.unreadable, Some(lock));
        for r in &self.file.routines {
            let mut runs = routine::load_runs(&self.dir, &r.id);
            let mut cut = false;
            for run in runs.iter_mut().filter(|x| x.outcome == Outcome::Running) {
                run.outcome = Outcome::Stopped;
                run.error = Some("Maya quit while it ran.".into());
                cut = true;
            }
            if cut {
                if let Err(e) = routine::save_runs(&self.dir, &r.id, &runs) {
                    log::line("routines", format!("could not save {}'s runs: {e}", r.id));
                }
            }
        }
        true
    }

    /// Err when another Maya on this machine runs the routines.
    fn here(&self) -> Result<(), String> {
        if self.scheduler.is_none() {
            return Err(ELSEWHERE.into());
        }
        Ok(())
    }

    pub fn routine(&self, id: &str) -> Option<&Routine> {
        self.file.routines.iter().find(|r| r.id == id)
    }

    /// Saves `file` and, once it is on disk, keeps it.
    fn commit(&mut self, file: RoutinesFile) -> Result<(), String> {
        self.here()?;
        if let Some(why) = &self.unreadable {
            return Err(why.clone());
        }
        RoutinesFile::save(&self.dir, &file).map_err(|e| format!("Could not save the routines: {e}"))?;
        self.file = file;
        Ok(())
    }

    fn save_waiting(&self) {
        if let Err(e) = routine::save_waiting(&self.dir, &self.waiting) {
            log::line("routines", format!("could not save the questions waiting: {e}"));
        }
    }

    /// `routine-<now>`, one more on a clash with a routine or a folder
    /// left by one, so an id is never used twice.
    fn next_id(&self, now: u64) -> String {
        let taken = |id: &str| self.routine(id).is_some() || self.dir.join(id).exists();
        (now..).map(|n| format!("routine-{n}")).find(|id| !taken(id)).unwrap_or_default()
    }

    /// Adds a routine (an empty id) or changes one. A new one, one turned
    /// on, and one with a new schedule count slots from `now` only.
    pub fn save_routine(&mut self, mut r: Routine, now: u64) -> Result<Routine, String> {
        routine::normalize_herself(&mut r);
        routine::validate(&r)?;
        let mut file = self.file.clone();
        if r.id.is_empty() {
            r.id = self.next_id(now);
            r.created_at = now;
            file.state.insert(r.id.clone(), State { since: now, failures: 0 });
            file.routines.push(r.clone());
        } else {
            let i = file.routines.iter().position(|x| x.id == r.id).ok_or(GONE)?;
            let old = &file.routines[i];
            r.created_at = old.created_at;
            if old.schedule != r.schedule || (!old.enabled && r.enabled) {
                file.state.entry(r.id.clone()).or_default().since = now;
            }
            file.routines[i] = r.clone();
        }
        self.commit(file)?;
        Ok(r)
    }

    /// Removes a routine: its run is told to stop and its questions are
    /// dropped. Returns its folder (runs, logs and its own work folder) for
    /// the caller to remove with no lock held. A folder the user chose is
    /// not it.
    pub fn delete(&mut self, id: &str) -> Result<Option<PathBuf>, String> {
        let mut file = self.file.clone();
        let before = file.routines.len();
        file.routines.retain(|r| r.id != id);
        if file.routines.len() == before {
            return Err(GONE.into());
        }
        file.state.remove(id);
        self.commit(file)?;
        if let Some(live) = self.running.remove(id) {
            live.stop.store(true, Ordering::SeqCst);
        }
        if self.waiting.iter().any(|q| q.routine == id) {
            self.waiting.retain(|q| q.routine != id);
            self.save_waiting();
        }
        Ok(self.leftover(id))
    }

    /// `dir/<id>` (the runs, the logs and the default work folder) when the
    /// routine is gone and the folder is there.
    pub fn leftover(&self, id: &str) -> Option<PathBuf> {
        let folder = self.dir.join(id);
        (routine_id(id) && self.routine(id).is_none() && folder.exists()).then_some(folder)
    }

    /// Turns a routine on or off; turned on, it counts slots from `now`.
    pub fn set_enabled(&mut self, id: &str, on: bool, now: u64) -> Result<Routine, String> {
        let r = self.routine(id).ok_or(GONE)?;
        self.save_routine(Routine { enabled: on, ..r.clone() }, now)
    }

    /// The routines with a slot due now, each once: (id, late, skip). Skip
    /// is set when the routine is running. Their slots up to `now` are
    /// used up. A `since` in the future (the clock went back) becomes now.
    /// Nothing is due while Maya quits or another Maya runs the routines,
    /// and no slot is used up.
    pub fn due_now<Tz: chrono::TimeZone>(&mut self, now: u64, tz: &Tz) -> Vec<(String, bool, bool)> {
        if self.quitting || self.scheduler.is_none() {
            return vec![];
        }
        let mut file = self.file.clone();
        let mut due = Vec::new();
        for r in file.routines.iter().filter(|r| r.enabled) {
            // A routine with no state (a hand-written one) starts from now.
            let state = file.state.entry(r.id.clone()).or_insert(State { since: now, failures: 0 });
            state.since = state.since.min(now);
            if let Some((_, late)) = schedule::due(&r.schedule, state, now, tz) {
                state.since = now;
                due.push((r.id.clone(), late, self.running.contains_key(&r.id)));
            }
        }
        if file != self.file {
            if let Err(e) = self.commit(file) {
                log::line("routines", e);
            }
        }
        due
    }

    fn record(id: &str, outcome: Outcome, trigger: Trigger, late: bool, now: u64) -> RunRecord {
        RunRecord { id: format!("run-{}", new_id()), routine: id.to_string(), started: now, ended: None, outcome, summary: None, cost_usd: None, error: None, late, trigger, notes: vec![] }
    }

    /// Records the slot that came while the routine was running.
    pub fn skip(&mut self, id: &str, late: bool, now: u64) {
        let Some(name) = self.routine(id).map(|r| r.name.clone()) else { return };
        let record = RunRecord { ended: Some(now), error: Some(format!("{name} was still running.")), ..Self::record(id, Outcome::Skipped, Trigger::Schedule, late, now) };
        self.end_run(id, record);
    }

    /// Starts a run of the routine: a running record on its history and
    /// the routine marked running. When `program` is Err the agent can't
    /// start: the run is recorded as failed with that reason, and counts
    /// towards the three failures. `r` is the routine as `program` was
    /// resolved from, so the run's agent and program agree. Err when the
    /// routine is gone or running, Maya is quitting, or another Maya runs
    /// the routines.
    pub fn begin(&mut self, r: &Routine, trigger: Trigger, late: bool, now: u64, answered: Option<(String, String)>, program: Result<Program, String>) -> Result<Begun, String> {
        let (r, id) = (r.clone(), r.id.as_str());
        if self.routine(id).is_none() {
            return Err(GONE.into());
        }
        self.here()?;
        if self.quitting {
            return Err("Maya is quitting.".into());
        }
        if self.running.contains_key(id) {
            return Err(format!("{} is already running.", r.name));
        }
        let record = Self::record(id, Outcome::Running, trigger, late, now);
        let program = match program {
            Ok(p) => p,
            Err(reason) => {
                let record = RunRecord { ended: Some(now), outcome: Outcome::Failed, error: Some(reason), ..record };
                let banner = self.end_run(id, record.clone());
                return Ok(Begun::Failed { record, banner });
            }
        };
        let mut runs = routine::load_runs(&self.dir, id);
        runs.push(record.clone());
        routine::save_runs(&self.dir, id, &runs).map_err(|e| format!("Could not save {}'s runs: {e}", r.name))?;
        let stop = Arc::new(AtomicBool::new(false));
        self.running.insert(id.to_string(), Live { run: record.id.clone(), started: now, stop: stop.clone(), banners: 0, questions: 0 });
        let prompt = run::prompt(&r, answered.as_ref().map(|(q, a)| (q.as_str(), a.as_str())));
        Ok(Begun::Run(Box::new(Start { routine: r, record, stop, program, prompt })))
    }

    /// A run's thread has ended with `record`. Nothing is written when the
    /// run is no longer the routine's live one (the routine was deleted:
    /// see `leftover` for the folder the run may have made again).
    /// Some(banner body) on the third failure in a row.
    pub fn finished(&mut self, id: &str, record: RunRecord) -> Option<String> {
        self.routine(id)?;
        if self.running.get(id).is_none_or(|live| live.run != record.id) {
            return None;
        }
        self.running.remove(id);
        self.end_run(id, record)
    }

    /// Puts `record` on the history (in place of its running record, whose
    /// notes it keeps) and counts it towards the three failures.
    fn end_run(&mut self, id: &str, mut record: RunRecord) -> Option<String> {
        let (name, herself) = {
            let r = self.routine(id)?;
            (r.name.clone(), r.herself)
        };
        let mut runs = routine::load_runs(&self.dir, id);
        match runs.iter_mut().find(|x| x.id == record.id) {
            Some(old) => {
                let mut notes = std::mem::take(&mut old.notes);
                notes.append(&mut record.notes);
                notes.truncate(NOTES_PER_RUN);
                record.notes = notes;
                *old = record.clone();
            }
            None => runs.push(record.clone()),
        }
        if let Err(e) = routine::save_runs(&self.dir, id, &runs) {
            log::line("routines", format!("could not save {name}'s runs: {e}"));
        }
        let mut file = self.file.clone();
        // As in `due_now`: a routine with no state counts slots from now.
        let now = record.ended.unwrap_or(record.started);
        let state = file.state.entry(id.to_string()).or_insert(State { since: now, failures: 0 });
        let mut banner = None;
        match record.outcome {
            Outcome::Failed | Outcome::TimedOut => {
                state.failures += 1;
                if state.failures == 3 {
                    banner = Some(format!("{name} has failed 3 times: {}", record.error.as_deref().unwrap_or("no reason was given")));
                }
            }
            Outcome::Done => state.failures = 0,
            Outcome::Running | Outcome::Stopped | Outcome::Skipped => {}
        }
        if file != self.file {
            if let Err(e) = self.commit(file) {
                log::line("routines", e);
            }
        }
        if let Some(body) = &banner {
            self.alert(FAILING.into(), body.clone(), None, now);
            // Her own routine's failure is a banner only: she is the one that failed it.
            if !herself {
                self.tell(&name, Told::Failing { reason: record.error.clone().unwrap_or_else(|| "no reason was given".into()) }, now);
            }
        }
        banner
    }

    /// Keeps a banner as an alert for the other machines, dropping the
    /// oldest past `ALERTS_KEPT`.
    fn alert(&mut self, title: String, body: String, speak: Option<String>, at: u64) {
        self.made += 1;
        self.alerts.push_back(RoutineAlert { id: format!("{}-{}", self.born, self.made), at, title, body, speak });
        while self.alerts.len() > ALERTS_KEPT {
            self.alerts.pop_front();
        }
    }

    /// Keeps a note for Maya's brain, dropping the oldest past `TOLD_KEPT`.
    fn tell(&mut self, routine: &str, what: Told, at: u64) {
        self.made += 1;
        self.told.push_back(MayaNote { id: format!("{}-{}", self.born, self.made), at, routine: routine.to_string(), what });
        while self.told.len() > TOLD_KEPT {
            self.told.pop_front();
        }
    }

    /// Records a finished run of a "Maya (herself)" routine at once: `Ok`
    /// is `Done` ("Sent to Maya."), an `Err` that outcome with its reason.
    /// Some(banner body) on the third failure in a row, as `finished`.
    pub fn handed(&mut self, r: &Routine, trigger: Trigger, late: bool, now: u64, outcome: Result<(), (Outcome, String)>) -> Option<String> {
        let base = RunRecord { ended: Some(now), ..Self::record(&r.id, Outcome::Done, trigger, late, now) };
        let record = match outcome {
            Ok(()) => RunRecord { summary: Some("Sent to Maya.".into()), ..base },
            Err((outcome, why)) => RunRecord { outcome, error: Some(why), ..base },
        };
        self.end_run(&r.id, record)
    }

    /// Adds `text` to the run's record, unless it has `NOTES_PER_RUN` already.
    fn add_note(&self, id: &str, run: &str, text: String) {
        let mut runs = routine::load_runs(&self.dir, id);
        let Some(record) = runs.iter_mut().find(|x| x.id == run) else { return };
        if record.notes.len() >= NOTES_PER_RUN {
            return;
        }
        record.notes.push(text);
        if let Err(e) = routine::save_runs(&self.dir, id, &runs) {
            log::line("routines", format!("could not save a note on {id}'s run: {e}"));
        }
    }

    /// Takes a note a run's tools sent. One whose routine is unknown, or
    /// whose run isn't the routine's live one, is dropped. A run raises at
    /// most `BANNERS_PER_RUN` banners; past that a notify is only kept on
    /// its record and a question waits with no banner. A run asks at most
    /// `QUESTIONS_PER_RUN` questions; past that one is only kept on its
    /// record. A question is kept as asked at `now`.
    pub fn note(&mut self, n: Note, now: u64) -> Effect {
        let effect = self.take_note(n, now);
        if let Effect::Banner { title, body, speak } = &effect {
            self.alert(title.clone(), body.clone(), speak.clone(), now);
        }
        effect
    }

    fn take_note(&mut self, n: Note, now: u64) -> Effect {
        let Some(name) = self.routine(&n.routine).map(|r| r.name.clone()) else { return Effect::Nothing };
        let Some(live) = self.running.get_mut(&n.routine).filter(|l| l.run == n.run) else { return Effect::Nothing };
        let banner = live.banners < BANNERS_PER_RUN;
        let mut raise = |title: String, body: String, speak: Option<String>| {
            live.banners += 1;
            Effect::Banner { title, body, speak }
        };
        match n.kind {
            NoteKind::Notify { title, body } if banner => {
                let speak = Some(format!("{name}: {}", sentence(&title)));
                raise(title, body, speak)
            }
            NoteKind::Notify { title, body } => {
                self.add_note(&n.routine, &n.run, format!("{title}: {body}"));
                Effect::Nothing
            }
            NoteKind::TellMaya { text, urgent } => {
                let effect = if urgent && banner { raise(name.clone(), text.clone(), None) } else { Effect::Nothing };
                self.add_note(&n.routine, &n.run, text.clone());
                self.tell(&name, Told::Says { text }, now);
                effect
            }
            NoteKind::AskUser { question, .. } if live.questions >= QUESTIONS_PER_RUN => {
                self.add_note(&n.routine, &n.run, format!("Asked: {question}"));
                Effect::Nothing
            }
            // Past the banner cap the question still waits, with no banner.
            NoteKind::AskUser { question, options } => {
                live.questions += 1;
                let effect = if banner { raise(format!("{name} asks"), question.clone(), None) } else { Effect::Nothing };
                self.tell(&name, Told::Asks { question: n.id.clone(), text: question.clone(), options: options.clone() }, now);
                self.waiting.push(Question { id: n.id, routine: n.routine, run: n.run, question, options, at: now });
                self.save_waiting();
                effect
            }
        }
    }

    /// Starts the run an answer starts: `r` (the question's routine, as
    /// `program` was resolved from) with the question and the answer added.
    /// The question leaves Waiting for you only once the run has started;
    /// on an Err, or an agent that can't start, it stays.
    pub fn answer(&mut self, question: &str, answer: &str, r: &Routine, now: u64, program: Result<Program, String>) -> Result<Begun, String> {
        let q = self.waiting.iter().find(|q| q.id == question && q.routine == r.id).ok_or("That question is gone.")?.question.clone();
        let begun = self.begin(r, Trigger::Answer, false, now, Some((q, answer.to_string())), program)?;
        if matches!(begun, Begun::Run(_)) {
            self.dismiss(question)?;
        }
        Ok(begun)
    }

    /// Drops a question unanswered; whether it was there.
    pub fn dismiss(&mut self, question: &str) -> Result<bool, String> {
        self.here()?;
        let before = self.waiting.len();
        self.waiting.retain(|q| q.id != question);
        let gone = self.waiting.len() != before;
        if gone {
            self.save_waiting();
        }
        Ok(gone)
    }

    /// Tells the routine's run to stop.
    pub fn stop(&self, id: &str) -> Result<(), String> {
        let r = self.routine(id).ok_or(GONE)?;
        let live = self.running.get(id).ok_or_else(|| format!("{} is not running.", r.name))?;
        live.stop.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// The routine's runs, newest first.
    pub fn history(&self, id: &str) -> Vec<RunRecord> {
        if self.routine(id).is_none() {
            return vec![];
        }
        let mut runs = routine::load_runs(&self.dir, id);
        runs.sort_by_key(|r| std::cmp::Reverse(r.started));
        runs
    }

    /// The Routines tab's view. `hook` is whether maya-hook is installed:
    /// without it no run is given Maya's tools.
    pub fn view(&self, now: u64, hook: bool) -> RoutinesView {
        let routines = self
            .file
            .routines
            .iter()
            .map(|r| {
                let last = routine::load_runs(&self.dir, &r.id).into_iter().filter(|x| x.outcome != Outcome::Running).max_by_key(|x| x.started);
                RoutineRow {
                    routine: r.clone(),
                    schedule_text: schedule::words(&r.schedule),
                    next: if r.enabled { schedule::next_slot(&r.schedule, now, &chrono::Local) } else { None },
                    last,
                    running: self.running.get(&r.id).map(|l| LiveRun { run: l.run.clone(), started: l.started }),
                    failures: self.file.state.get(&r.id).map_or(0, |s| s.failures),
                    reaches_maya: r.herself || (hook && run::reaches_maya_by_itself(r.agent)),
                }
            })
            .collect();
        RoutinesView { routines, waiting: self.waiting.clone(), scheduler: self.scheduler.is_some(), machine: String::new(), others: vec![], answers_others: true, herself: false }
    }

    /// The number of the next copy built, taken under the lock that reads
    /// what it is built from, so a later number means a later copy.
    pub fn next_copy(&mut self) -> u64 {
        self.copies += 1;
        self.copies
    }

    /// This machine's copy for the others, named `name`: the view's rows,
    /// waiting and scheduler, and the alerts and notes younger than `ALERT_FRESH_MS`.
    pub fn machine_routines(&self, now: u64, hook: bool, name: &str) -> MachineRoutines {
        self.copy_of(&self.view(now, hook), now, name)
    }

    /// `machine_routines` from a view already built.
    fn copy_of(&self, view: &RoutinesView, now: u64, name: &str) -> MachineRoutines {
        let alerts = self.alerts.iter().filter(|a| now.saturating_sub(a.at) <= ALERT_FRESH_MS).cloned().collect();
        let told = self.told.iter().filter(|n| now.saturating_sub(n.at) <= ALERT_FRESH_MS).cloned().collect();
        MachineRoutines { machine: name.to_string(), away: false, routines: view.routines.clone(), waiting: view.waiting.clone(), scheduler: view.scheduler, alerts, told, creates: true, ..Default::default() }
    }
}

const GONE: &str = "That routine is gone.";
const ELSEWHERE: &str = "Another Maya on this machine runs the routines.";

/// `scheduler.lock` in `dir`, locked for this Maya; None when another Maya
/// holds it (or it can't be opened, which is logged). The lock lasts as
/// long as the file is open.
fn scheduler_lock(dir: &Path) -> Option<std::fs::File> {
    let path = dir.join("scheduler.lock");
    let opened = std::fs::create_dir_all(dir).and_then(|_| std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path));
    let file = match opened {
        Ok(f) => f,
        Err(e) => {
            log::line("routines", format!("could not open {}: {e}", path.display()));
            return None;
        }
    };
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(std::fs::TryLockError::Error(e)) => {
            log::line("routines", format!("could not lock {}: {e}", path.display()));
            None
        }
    }
}

/// Removes a deleted routine's folder; called with no lock held.
fn remove_folder(folder: Option<PathBuf>) {
    let Some(folder) = folder else { return };
    if let Err(e) = std::fs::remove_dir_all(&folder) {
        if e.kind() != std::io::ErrorKind::NotFound {
            log::line("routines", format!("could not remove {}: {e}", folder.display()));
        }
    }
}

/// Claims up to `NOTES_PER_TICK` notes from the runs' tools and applies
/// them; one effect per note. The inbox is left to the Maya that runs the
/// routines.
fn apply_notes(routines: &Mutex<RoutineService>) -> Vec<Effect> {
    let inbox_dir = {
        let s = routines.lock().unwrap();
        if s.scheduler.is_none() {
            return vec![];
        }
        s.dir.join("inbox")
    };
    let notes = inbox::claim_at_most(&inbox_dir, NOTES_PER_TICK);
    if notes.is_empty() {
        return vec![];
    }
    let mut s = routines.lock().unwrap();
    notes.into_iter().map(|n| s.note(n, now_ms())).collect()
}

/// What a run's end leaves to do with no lock held.
struct WrapUp {
    effects: Vec<Effect>,
    banner: Option<String>,
    leftover: Option<PathBuf>,
}

/// A run has ended with `record`: the notes its tools wrote just before it
/// ended are taken while it is still the live run, then it is recorded.
fn wrap_up(routines: &Mutex<RoutineService>, id: &str, record: RunRecord) -> WrapUp {
    let mut effects = Vec::new();
    for _ in 0..4 {
        let taken = apply_notes(routines);
        let more = taken.len() == NOTES_PER_TICK;
        effects.extend(taken);
        if !more {
            break;
        }
    }
    let mut s = routines.lock().unwrap();
    let banner = s.finished(id, record);
    WrapUp { effects, banner, leftover: s.leftover(id) }
}

// ---- The app: the loop, the runs' threads, banners and the commands. ----

/// Whether maya-hook is installed, as `launch` checks before passing it;
/// the store lock is held only to read the claude folder.
fn hook_installed(app: &AppHandle) -> bool {
    let claude_dir = app.state::<AppState>().store.lock().unwrap().claude_dir().to_path_buf();
    crate::mcp_command(&claude_dir).exists()
}

fn role(app: &AppHandle) -> NetworkRole {
    app.state::<AppState>().store.lock().unwrap().config.network.role
}

/// Builds the page's view and this machine's copy, keeps the copy for the
/// main (`own`), and tells the page with the other machines' routines. Then
/// the copy goes on its way: up with the next board from an assistant, out
/// with the snapshot from a main.
fn emit(app: &AppHandle) -> RoutinesView {
    let state = app.state::<AppState>();
    let hook = hook_installed(app);
    let name = crate::work_app::this_name(&state);
    let now = now_ms();
    let (number, mut view, own) = {
        let mut s = state.routines.lock().unwrap();
        let view = s.view(now, hook);
        let own = s.copy_of(&view, now, &name);
        (s.next_copy(), view, own)
    };
    view.machine = name;
    let assistant = role(app) == NetworkRole::Assistant;
    view.answers_others = !assistant;
    view.herself = crate::brain_route::runs_brain(&state.store.lock().unwrap().config);
    // The latest view kept, which is this one unless a later emit got there
    // first. On a main, this machine's new notes for the brain, from the
    // copy kept only: an older copy would forget a note already posted.
    let (view, told) = {
        let mut n = state.routines_net.lock().unwrap();
        let told = if !assistant && number >= n.built { n.told_seen.fresh_told(&[own.clone()], now) } else { vec![] };
        n.keep(number, own, Some(view.clone()));
        (RoutinesView { others: n.others.clone(), ..n.view.clone().unwrap_or(view) }, told)
    };
    let _ = app.emit("routines", &view);
    if assistant {
        crate::net_app::push_board(app);
    } else {
        share(app);
    }
    tell_brain(app, told);
    view
}

/// Every machine's routines as her brain sees them: this machine's last
/// copy first, then the others. Each lock is taken alone.
pub(crate) fn all(app: &AppHandle) -> Vec<MachineRoutines> {
    let own = own_copy(app);
    let others = app.state::<AppState>().routines_net.lock().unwrap().others.clone();
    std::iter::once(own).chain(others).collect()
}

/// Routines' new notes, to her brain as restricted notes. The caller holds no lock.
fn tell_brain(app: &AppHandle, told: Vec<(String, MayaNote)>) {
    if told.is_empty() {
        return;
    }
    crate::brain_app::routine_notes(app, told.iter().filter_map(|(m, n)| maya_core::routine::brain::note_line(m, n)).collect());
}

/// Tells the page again with the other machines' routines as they now are,
/// from the view `emit` last built; `emit` when there is none yet.
fn emit_others(app: &AppHandle) {
    let state = app.state::<AppState>();
    let shown = {
        let n = state.routines_net.lock().unwrap();
        n.view.clone().map(|v| RoutinesView { others: n.others.clone(), ..v })
    };
    match shown {
        Some(view) => {
            let _ = app.emit("routines", &view);
        }
        None => {
            emit(app);
        }
    }
}

/// On a main: every machine's routines to every Maya and phone that takes
/// them, when a server runs. Each lock is taken alone; the send holds none.
pub(crate) fn share(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Some(server) = state.network.lock().unwrap().server.clone() else { return };
    let others = maya_core::net::merge::routines_of(&crate::remote_boards(&state));
    let own = state.routines_net.lock().unwrap().own.clone();
    server.routines(merged(own, others));
}

/// This machine's copy as the main is sent it: the one `emit` last built,
/// or, before it ran, one built now and kept.
pub(crate) fn own_copy(app: &AppHandle) -> MachineRoutines {
    let state = app.state::<AppState>();
    if let Some(own) = state.routines_net.lock().unwrap().own.clone() {
        return own;
    }
    let hook = hook_installed(app);
    let name = crate::work_app::this_name(&state);
    let (number, own) = {
        let mut s = state.routines.lock().unwrap();
        (s.next_copy(), s.machine_routines(now_ms(), hook, &name))
    };
    let mut n = state.routines_net.lock().unwrap();
    n.keep(number, own, None);
    n.own.clone().unwrap_or_default()
}

/// On a main, after the assistants' boards or routines changed (a link that
/// went down turns its machine away): the other machines' routines are read
/// again from memory, and the page and every Maya are told when they
/// changed. Their new banners are shown either way.
pub(crate) fn network_changed(app: &AppHandle) {
    if role(app) == NetworkRole::Assistant {
        return;
    }
    let state = app.state::<AppState>();
    let others = maya_core::net::merge::routines_of(&crate::remote_boards(&state));
    let (changed, fresh, told) = {
        let mut n = state.routines_net.lock().unwrap();
        let now = now_ms();
        let fresh = n.seen.fresh(&others, now);
        let told = n.told_seen.fresh_told(&others, now);
        let changed = n.others != others;
        if changed {
            n.others = others;
        }
        (changed, fresh, told)
    };
    if changed {
        emit_others(app);
        share(app);
    }
    alerts(app, fresh);
    tell_brain(app, told);
}

/// On an assistant, the main's `Down::Routines`: the other machines'
/// routines, shown with their new banners. A late one from a main this Maya
/// no longer follows is dropped.
pub(crate) fn from_main(app: &AppHandle, snap: RoutinesSnapshot) {
    if role(app) != NetworkRole::Assistant {
        return;
    }
    let state = app.state::<AppState>();
    let fresh = {
        let mut n = state.routines_net.lock().unwrap();
        let fresh = n.seen.fresh(&snap.machines, now_ms());
        n.others = snap.machines;
        fresh
    };
    emit_others(app);
    alerts(app, fresh);
}

/// The link to the main is down, or this Maya's role changed: with no fresh
/// view of the other machines, only this one's routines show.
pub(crate) fn link_lost(app: &AppHandle) {
    let state = app.state::<AppState>();
    let cleared = state.routines_net.lock().unwrap().forget_others();
    if cleared {
        emit_others(app);
    }
}

/// The other machines' new banners, titled with the machine, under the
/// reminders' rules: spoken only on the main, and only an alert's own line.
fn alerts(app: &AppHandle, fresh: Vec<(String, RoutineAlert)>) {
    if fresh.is_empty() {
        return;
    }
    let a = crate::reminder_rules(app);
    for (machine, alert) in fresh {
        notify::banner(&format!("{} ({machine})", alert.title), "", &alert.body, a.banner_sound, notify::BannerClick::Routines);
        if let (true, Some(line)) = (a.speak, alert.speak) {
            a.say(line);
        }
    }
}

/// Banners (and, where reminders speak, the spoken lines) for `effects`,
/// with no lock held.
fn show(app: &AppHandle, effects: Vec<Effect>) {
    let banners: Vec<(String, String, Option<String>)> = effects
        .into_iter()
        .filter_map(|e| match e {
            Effect::Banner { title, body, speak } => Some((title, body, speak)),
            Effect::Nothing => None,
        })
        .collect();
    if banners.is_empty() {
        return;
    }
    let a = crate::reminder_rules(app);
    for (title, body, speak) in banners {
        notify::banner(&title, "", &body, a.banner_sound, notify::BannerClick::Routines);
        if let (true, Some(line)) = (a.speak, speak) {
            a.say(line);
        }
    }
}

/// The banner for a routine's third failure in a row.
fn failing(app: &AppHandle, body: Option<String>) {
    let Some(body) = body else { return };
    log::line("routines", &body);
    let a = crate::reminder_rules(app);
    notify::banner(FAILING, "", &body, a.banner_sound, notify::BannerClick::Routines);
}

/// The program for `r`, and the claude folder; the store lock is held only
/// to read the custom agent, and the program is looked up after.
fn program_here(app: &AppHandle, r: &Routine) -> (Result<Program, String>, PathBuf) {
    let (custom, claude_dir) = {
        let state = app.state::<AppState>();
        let store = state.store.lock().unwrap();
        (r.custom.as_deref().and_then(|id| store.config.custom_agent(id).cloned()), store.claude_dir().to_path_buf())
    };
    (resolve(r, custom.as_ref()), claude_dir)
}

/// Starts a run of routine `id`. A scheduled one that finds it running
/// records a skipped run instead.
fn start(app: &AppHandle, id: &str, trigger: Trigger, late: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    let r = state.routines.lock().unwrap().routine(id).cloned().ok_or(GONE)?;
    if r.herself {
        return hand_to_maya(app, &r, trigger, late);
    }
    let (program, claude_dir) = program_here(app, &r);
    let begun = {
        let mut s = state.routines.lock().unwrap();
        if trigger == Trigger::Schedule && s.running.contains_key(id) {
            s.skip(id, late, now_ms());
            None
        } else {
            Some(s.begin(&r, trigger, late, now_ms(), None, program)?)
        }
    };
    if let Some(begun) = begun {
        launch(app, begun, &claude_dir);
    }
    emit(app);
    Ok(())
}

/// What happens to a "Maya (herself)" run: handed over, skipped where her
/// brain doesn't run, or failed while it isn't ready.
fn hand_outcome(runs_brain: bool, ready: bool) -> Result<(), (Outcome, String)> {
    if !runs_brain {
        Err((Outcome::Skipped, "Maya (herself) runs where Maya's brain runs, and it doesn't run here.".to_string()))
    } else if !ready {
        Err((Outcome::Failed, "Maya's brain isn't running right now.".to_string()))
    } else {
        Ok(())
    }
}

/// The run's outcome once the brain was called: it is only sent when her
/// session took the request, and not when it went to the quick interpreter
/// because her session had stopped in between.
fn sent_outcome(took: bool) -> Result<(), (Outcome, String)> {
    if took {
        Ok(())
    } else {
        Err((Outcome::Failed, "Maya's brain isn't running right now.".to_string()))
    }
}

/// Runs a "Maya (herself)" routine: its instructions go to the brain as a
/// request, and the run is recorded at once. No lock is held while the
/// brain is called.
fn hand_to_maya(app: &AppHandle, r: &Routine, trigger: Trigger, late: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    {
        let s = state.routines.lock().unwrap();
        s.here()?;
        if s.quitting {
            return Err("Maya is quitting.".into());
        }
    }
    let runs = crate::brain_route::runs_brain(&state.store.lock().unwrap().config);
    let ready = runs && crate::brain_app::ready(app);
    let mut outcome = hand_outcome(runs, ready);
    if outcome.is_ok() {
        outcome = sent_outcome(crate::brain_app::scheduled(app, &r.name, &r.instructions));
    }
    let banner = state.routines.lock().unwrap().handed(r, trigger, late, now_ms(), outcome);
    emit(app);
    failing(app, banner);
    Ok(())
}

/// After `begin`: a run's own thread, or the failure's banner.
fn launch(app: &AppHandle, begun: Begun, claude_dir: &Path) {
    let start = match begun {
        Begun::Failed { record, banner } => {
            log::line("routines", format!("{} could not start: {}", record.routine, record.error.as_deref().unwrap_or("")));
            failing(app, banner);
            return;
        }
        Begun::Run(start) => *start,
    };
    let dir = app.state::<AppState>().routines.lock().unwrap().dir.clone();
    let hook = crate::mcp_command(claude_dir);
    let hook = hook.exists().then_some(hook);
    log::line("routines", format!("{} started run {}", start.routine.id, start.record.id));
    let handle = app.clone();
    let (id, record, stop) = (start.routine.id.clone(), start.record.clone(), start.stop.clone());
    let (failed_id, failed_record) = (id.clone(), record.clone());
    let spawned = std::thread::Builder::new().name(format!("routine {id}")).spawn(move || {
        // A Maya opened from the Dock has launchd's bare PATH. Asking the
        // login shell for the user's can take seconds the first time, so on
        // the run's own thread.
        #[cfg(unix)]
        let user_path = matches!(start.program, Program::Binary(_)).then(maya_core::user_path::get);
        #[cfg(not(unix))]
        let user_path = None;
        let spec = spec_for(&dir, hook, user_path, &start);
        let f = run::run(&spec, &stop);
        let done = RunRecord { ended: Some(now_ms()), outcome: f.outcome, summary: f.summary, cost_usd: f.cost_usd, error: f.error, ..record };
        log::line("routines", format!("{id} run {} ended: {:?}", done.id, done.outcome));
        let end = wrap_up(&handle.state::<AppState>().routines, &id, done);
        remove_folder(end.leftover);
        emit(&handle);
        show(&handle, end.effects);
        failing(&handle, end.banner);
    });
    if let Err(e) = spawned {
        let done = RunRecord { ended: Some(now_ms()), outcome: Outcome::Failed, error: Some(format!("Could not start the run: {e}")), ..failed_record };
        let banner = app.state::<AppState>().routines.lock().unwrap().finished(&failed_id, done);
        failing(app, banner);
    }
}

/// Applies up to `NOTES_PER_TICK` notes from the runs' tools.
fn take_notes(app: &AppHandle) {
    let effects = apply_notes(&app.state::<AppState>().routines);
    if effects.is_empty() {
        return;
    }
    emit(app);
    show(app, effects);
}

/// Starts what is due; a slot that comes while its routine runs is
/// recorded as skipped. Whether it runs is checked again as each is
/// applied: a run may have ended (or started) since `due_now`.
fn start_due(app: &AppHandle) {
    let state = app.state::<AppState>();
    let due = state.routines.lock().unwrap().due_now(now_ms(), &chrono::Local);
    for (id, late, _) in due {
        let skipped = {
            let mut s = state.routines.lock().unwrap();
            let running = s.running.contains_key(&id);
            if running {
                s.skip(&id, late, now_ms());
            }
            running
        };
        if skipped {
            emit(app);
        } else if let Err(e) = start(app, &id, Trigger::Schedule, late) {
            log::line("routines", format!("{id} could not start: {e}"));
        }
    }
}

/// Every `CHECK_EVERY`, until it does: whether this Maya now runs the
/// routines (the Maya that did may have quit).
fn take_over(app: &AppHandle, told: &mut bool) {
    let state = app.state::<AppState>();
    let (claimed, was) = {
        let mut s = state.routines.lock().unwrap();
        let was = s.scheduler.is_some();
        (s.claim(), was)
    };
    if claimed && !was {
        log::line("routines", "this Maya runs this machine's routines");
        emit(app);
    } else if !claimed && !*told {
        *told = true;
        log::line("routines", "another Maya on this machine runs the routines");
    }
}

/// The routines' thread: every second the runs' notes, every 15 s what is due.
pub(crate) fn poll(app: &AppHandle) {
    // This machine's copy, early, for the main.
    emit(app);
    let mut checked: Option<Instant> = None;
    let mut told = false;
    loop {
        if checked.is_none_or(|t| t.elapsed() >= CHECK_EVERY) {
            checked = Some(Instant::now());
            take_over(app, &mut told);
            start_due(app);
        }
        take_notes(app);
        std::thread::sleep(POLL);
    }
}

/// Maya is quitting: no run starts from now on, and every run is told to
/// stop and given a moment to end what it started and be recorded.
pub(crate) fn quit(app: &AppHandle) {
    let state = app.state::<AppState>();
    {
        let mut s = state.routines.lock().unwrap();
        s.quitting = true;
        for live in s.running.values() {
            live.stop.store(true, Ordering::SeqCst);
        }
    }
    let until = Instant::now() + QUIT_WAIT;
    while Instant::now() < until && !state.routines.lock().unwrap().running.is_empty() {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[tauri::command(async)]
pub(crate) fn routines_view(app: AppHandle) -> RoutinesView {
    let hook = hook_installed(&app);
    let state = app.state::<AppState>();
    let view = state.routines.lock().unwrap().view(now_ms(), hook);
    let machine = crate::work_app::this_name(&state);
    let others = state.routines_net.lock().unwrap().others.clone();
    let herself = crate::brain_route::runs_brain(&state.store.lock().unwrap().config);
    RoutinesView { machine, others, answers_others: role(&app) != NetworkRole::Assistant, herself, ..view }
}

#[tauri::command(async)]
pub(crate) fn routine_save(app: AppHandle, routine: Routine) -> Result<Routine, String> {
    let saved = app.state::<AppState>().routines.lock().unwrap().save_routine(routine, now_ms())?;
    emit(&app);
    Ok(saved)
}

#[tauri::command(async)]
pub(crate) fn routine_delete(app: AppHandle, id: String) -> Result<(), String> {
    let folder = app.state::<AppState>().routines.lock().unwrap().delete(&id)?;
    remove_folder(folder);
    emit(&app);
    Ok(())
}

#[tauri::command(async)]
pub(crate) fn routine_run_now(app: AppHandle, id: String) -> Result<(), String> {
    run_now(&app, &id)
}

fn run_now(app: &AppHandle, id: &str) -> Result<(), String> {
    start(app, id, Trigger::RunNow, false)
}

#[tauri::command(async)]
pub(crate) fn routine_set_enabled(app: AppHandle, id: String, enabled: bool) -> Result<Routine, String> {
    set_enabled(&app, &id, enabled)
}

fn set_enabled(app: &AppHandle, id: &str, enabled: bool) -> Result<Routine, String> {
    let saved = app.state::<AppState>().routines.lock().unwrap().set_enabled(id, enabled, now_ms())?;
    emit(app);
    Ok(saved)
}

#[tauri::command(async)]
pub(crate) fn routine_stop(app: AppHandle, id: String) -> Result<(), String> {
    stop(&app, &id)
}

fn stop(app: &AppHandle, id: &str) -> Result<(), String> {
    app.state::<AppState>().routines.lock().unwrap().stop(id)
}

#[tauri::command(async)]
pub(crate) fn routine_history(app: AppHandle, id: String) -> Vec<RunRecord> {
    history(&app, &id)
}

fn history(app: &AppHandle, id: &str) -> Vec<RunRecord> {
    app.state::<AppState>().routines.lock().unwrap().history(id)
}

/// The last `LOG_TAIL` bytes of a run's log.
#[tauri::command(async)]
pub(crate) fn routine_log(app: AppHandle, id: String, run: String) -> Result<String, String> {
    log_of(&app, &id, &run)
}

fn log_of(app: &AppHandle, id: &str, run: &str) -> Result<String, String> {
    let state = app.state::<AppState>();
    let path = {
        let s = state.routines.lock().unwrap();
        if s.routine(id).is_none() || !routine_id(id) || !run_id(run) {
            return Err("That run is gone.".into());
        }
        routine::log_path(&s.dir, id, run)
    };
    tail(&path, LOG_TAIL).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "That run left no log.".into() } else { format!("Could not read the log: {e}") })
}

/// The last `max` bytes of the file, as text.
fn tail(path: &Path, max: u64) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(max)))?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Answers a question: a new run of its routine starts with the question
/// and the answer, and the question leaves Waiting for you.
#[tauri::command(async)]
pub(crate) fn routine_answer(app: AppHandle, id: String, answer: String) -> Result<(), String> {
    answer_question(&app, &id, &answer)
}

/// Why a question of `r` can't be answered by starting a run.
fn answer_refusal(r: &Routine) -> Option<&'static str> {
    r.herself.then_some("Maya (herself) routines don't take answers.")
}

fn answer_question(app: &AppHandle, id: &str, answer: &str) -> Result<(), String> {
    let answer = answer.trim().to_string();
    if answer.is_empty() {
        return Err("Type an answer.".into());
    }
    let state = app.state::<AppState>();
    let r = {
        let s = state.routines.lock().unwrap();
        let q = s.waiting.iter().find(|q| q.id == id).ok_or("That question is gone.")?;
        s.routine(&q.routine).cloned().ok_or(GONE)?
    };
    if let Some(why) = answer_refusal(&r) {
        return Err(why.into());
    }
    let (program, claude_dir) = program_here(app, &r);
    let begun = state.routines.lock().unwrap().answer(id, &answer, &r, now_ms(), program)?;
    launch(app, begun, &claude_dir);
    emit(app);
    Ok(())
}

#[tauri::command(async)]
pub(crate) fn routine_dismiss(app: AppHandle, id: String) -> Result<(), String> {
    dismiss(&app, &id)
}

fn dismiss(app: &AppHandle, id: &str) -> Result<(), String> {
    app.state::<AppState>().routines.lock().unwrap().dismiss(id)?;
    emit(app);
    Ok(())
}

fn json<T: Serialize>(v: T) -> Result<Option<Value>, String> {
    serde_json::to_value(v).map(Some).map_err(|e| e.to_string())
}

/// Saves a routine Maya made for this machine, which owns it.
fn create(app: &AppHandle, mut routine: Routine) -> Result<Routine, String> {
    routine::normalize_herself(&mut routine);
    let state = app.state::<AppState>();
    let (runs, custom_ok) = {
        let store = state.store.lock().unwrap();
        (crate::brain_route::runs_brain(&store.config), routine.custom.as_deref().is_none_or(|id| store.config.custom_agent(id).is_some_and(|c| c.kind == routine.agent)))
    };
    if let Some(why) = create_refusal(&routine, runs, custom_ok) {
        return Err(why.into());
    }
    let saved = state.routines.lock().unwrap().save_routine(routine, now_ms())?;
    emit(app);
    Ok(saved)
}

/// Why this machine can't take the new routine `r`. `custom_ok`: its custom
/// agent, if any, is on this machine with the routine's kind.
fn create_refusal(r: &Routine, runs_brain: bool, custom_ok: bool) -> Option<&'static str> {
    if !r.id.is_empty() {
        Some("A new routine has no id.")
    } else if r.herself && !runs_brain {
        Some("Routines for Maya herself are made on the main.")
    } else if !custom_ok {
        Some("That agent isn't on this machine.")
    } else {
        None
    }
}

/// Runs `op` on this machine, through the code the commands use. `History`
/// gives the runs, `Log` the text, `SetEnabled` the saved routine.
pub(crate) fn serve(app: &AppHandle, op: RoutineOp) -> Result<Option<Value>, String> {
    match op {
        RoutineOp::RunNow { id } => run_now(app, &id).map(|()| None),
        RoutineOp::SetEnabled { id, enabled } => json(set_enabled(app, &id, enabled)?),
        RoutineOp::Stop { id } => stop(app, &id).map(|()| None),
        RoutineOp::Answer { id, answer } => answer_question(app, &id, &answer).map(|()| None),
        RoutineOp::Dismiss { id } => dismiss(app, &id).map(|()| None),
        RoutineOp::History { id } => json(history(app, &id)),
        RoutineOp::Log { id, run } => json(log_of(app, &id, &run)?),
        RoutineOp::Create { routine } => json(create(app, routine)?),
    }
}

/// Runs `op` on the machine shown as `machine` (`None`: this one), on a main:
/// here, or sent to the owner as a command.
pub(crate) fn route(app: &AppHandle, machine: Option<&str>, op: RoutineOp) -> Result<Option<Value>, String> {
    let Some(m) = machine else { return serve(app, op) };
    let state = app.state::<AppState>();
    if m == crate::work_app::this_name(&state) {
        return serve(app, op);
    }
    route_check(&crate::remote_boards(&state), m)?;
    crate::net_app::send_command(app, m, CommandKind::Routine { op }, ROUTE_TIMEOUT)
}

/// A request on a routine of `machine`, from the page: to the main when this
/// Maya is an assistant, otherwise as `route` says.
#[tauri::command(async)]
pub(crate) fn routine_on(app: AppHandle, machine: String, op: RoutineOp) -> Result<Option<Value>, String> {
    let state = app.state::<AppState>();
    if role(&app) == NetworkRole::Assistant {
        let lane = state.lane.clone();
        return lane.request(Some(machine), Request::Routine(op), ROUTE_TIMEOUT).map_err(|e| if e == maya_core::net::client::NOT_CONNECTED { "Maya is not connected to the main.".to_string() } else { e });
    }
    route(&app, Some(&machine), op)
}

/// Whether a request for the assistant shown as `machine` can go: it is
/// connected and its Maya knows routines. Pure, so a test can pin it.
pub(crate) fn route_check(remotes: &[maya_core::net::merge::RemoteBoard], machine: &str) -> Result<(), String> {
    if !maya_core::net::merge::is_connected(remotes, machine) {
        return Err(format!("{machine} is away."));
    }
    if !maya_core::net::merge::takes_routines(remotes, machine) {
        return Err(format!("{machine}'s Maya is too old for routines."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use maya_core::routine::{Days, Schedule};
    use maya_core::routine::inbox::NoteKind;
    use std::sync::atomic::Ordering;

    /// 2026-12-17 10:07 UTC.
    fn t0() -> u64 {
        Utc.with_ymd_and_hms(2026, 12, 17, 10, 7, 0).unwrap().timestamp_millis() as u64
    }

    const MIN: u64 = 60_000;

    fn every_15() -> Schedule {
        Schedule::Every { minutes: 15, window: None, days: Days(0) }
    }

    fn draft(name: &str, schedule: Schedule) -> Routine {
        Routine { id: String::new(), name: name.into(), instructions: "Check my mail.".into(), agent: Harness::ClaudeCode, custom: None, model: None, folder: None, schedule, limit_min: 30, enabled: true, created_at: 0, herself: false }
    }

    /// A service that runs this machine's routines.
    fn service() -> (tempfile::TempDir, RoutineService) {
        let t = tempfile::tempdir().unwrap();
        let mut s = RoutineService::load(t.path().join("routines"));
        assert!(s.claim(), "no other Maya runs them");
        (t, s)
    }

    fn program() -> Result<Program, String> {
        Ok(Program::Binary("/bin/true".into()))
    }

    fn started(s: &mut RoutineService, id: &str, now: u64) -> Start {
        let r = s.routine(id).cloned().unwrap();
        match s.begin(&r, Trigger::RunNow, false, now, None, program()).unwrap() {
            Begun::Run(start) => *start,
            Begun::Failed { record, .. } => panic!("failed: {record:?}"),
        }
    }

    fn ended(start: &Start, outcome: Outcome, error: Option<&str>, at: u64) -> RunRecord {
        RunRecord { ended: Some(at), outcome, error: error.map(String::from), summary: (outcome == Outcome::Done).then(|| "All read.".to_string()), ..start.record.clone() }
    }

    fn note(id: &str, routine: &str, run: &str, kind: NoteKind) -> Note {
        Note { id: id.into(), at: t0(), routine: routine.into(), run: run.into(), kind }
    }

    fn ask(question: &str) -> NoteKind {
        NoteKind::AskUser { question: question.into(), options: vec!["Yes".into(), "No".into()] }
    }

    #[test]
    fn a_new_routine_does_not_run_for_slots_before_it_existed() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        assert_eq!(r.id, format!("routine-{}", t0()));
        assert_eq!(r.created_at, t0());
        assert_eq!(s.file.state[&r.id].since, t0());
        // The 10:00 slot came before it.
        assert!(s.due_now(t0(), &Utc).is_empty());
        assert!(s.due_now(t0() + 7 * MIN, &Utc).is_empty());
        assert_eq!(s.due_now(t0() + 8 * MIN, &Utc), [(r.id.clone(), false, false)]);
        // Used up.
        assert!(s.due_now(t0() + 9 * MIN, &Utc).is_empty());
        // A Once in the past never runs.
        let once = s.save_routine(draft("Once", Schedule::Once { at: t0() - 60 * MIN }), t0()).unwrap();
        assert_eq!(once.id, format!("routine-{}", t0() + 1), "a clash takes the next number");
        assert!(s.due_now(t0() + 60 * MIN, &Utc).iter().all(|(id, ..)| id != &once.id));
        // Saved, and read back by the next Maya.
        let again = RoutineService::load(s.dir.clone());
        assert_eq!(again.file.routines.len(), 2);
    }

    #[test]
    fn enabling_or_a_new_schedule_starts_afresh_and_a_future_since_is_clamped() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        s.set_enabled(&r.id, false, t0()).unwrap();
        // Off: nothing is due, and turning it on later skips what it missed.
        assert!(s.due_now(t0() + 60 * MIN, &Utc).is_empty());
        s.set_enabled(&r.id, true, t0() + 61 * MIN).unwrap();
        assert_eq!(s.file.state[&r.id].since, t0() + 61 * MIN);
        assert!(s.due_now(t0() + 62 * MIN, &Utc).is_empty());
        // A new schedule starts from now too; the same schedule doesn't.
        let mut changed = r.clone();
        changed.schedule = Schedule::Every { minutes: 5, window: None, days: Days(0) };
        s.save_routine(changed.clone(), t0() + 70 * MIN).unwrap();
        assert_eq!(s.file.state[&r.id].since, t0() + 70 * MIN);
        changed.name = "Mail".into();
        s.save_routine(changed, t0() + 72 * MIN).unwrap();
        assert_eq!(s.file.state[&r.id].since, t0() + 70 * MIN);
        // The clock went back: a since in the future is now.
        s.file.state.insert(r.id.clone(), State { since: t0() + 1440 * MIN, failures: 0 });
        assert!(s.due_now(t0() + 80 * MIN, &Utc).is_empty());
        assert_eq!(s.file.state[&r.id].since, t0() + 80 * MIN);
        assert_eq!(s.due_now(t0() + 86 * MIN, &Utc), [(r.id.clone(), true, false)], "the 11:30 slot, 3 min ago: late");
        assert!(s.save_routine(Routine { id: "routine-9".into(), ..draft("Gone", every_15()) }, t0()).is_err());
    }

    #[test]
    fn a_due_slot_while_running_is_skipped() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        let start = started(&mut s, &r.id, t0());
        assert_eq!(start.record.outcome, Outcome::Running);
        assert_eq!(s.history(&r.id)[0].outcome, Outcome::Running, "on record while live");
        let due = s.due_now(t0() + 8 * MIN, &Utc);
        assert_eq!(due, [(r.id.clone(), false, true)]);
        s.skip(&r.id, false, t0() + 8 * MIN);
        let history = s.history(&r.id);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].outcome, Outcome::Skipped);
        assert_eq!(history[0].trigger, Trigger::Schedule);
        assert_eq!(s.file.state[&r.id].failures, 0);
        assert_eq!(s.begin(&r, Trigger::RunNow, false, t0(), None, program()).err().as_deref(), Some("Gmail check is already running."));
    }

    #[test]
    fn deleting_a_routine_stops_its_run_and_drops_its_questions() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        let other = s.save_routine(draft("Slack check", every_15()), t0()).unwrap();
        let start = started(&mut s, &r.id, t0());
        let other_start = started(&mut s, &other.id, t0());
        assert!(matches!(s.note(note("q1", &r.id, &start.record.id, ask("Pay it?")), t0()), Effect::Banner { .. }));
        s.note(note("q2", &other.id, &other_start.record.id, ask("Reply?")), t0());
        assert_eq!(s.waiting.len(), 2);
        assert!(s.dir.join(&r.id).join("runs.json").exists());

        let folder = s.delete(&r.id).unwrap();
        assert_eq!(folder, Some(s.dir.join(&r.id)), "its folder, removed after the lock");
        remove_folder(folder);
        assert!(start.stop.load(Ordering::SeqCst), "its run is told to stop");
        assert!(!other_start.stop.load(Ordering::SeqCst));
        assert_eq!(s.waiting.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(), ["q2"]);
        assert_eq!(maya_core::routine::load_waiting(&s.dir).len(), 1);
        assert!(!s.file.state.contains_key(&r.id));
        assert!(!s.running.contains_key(&r.id));
        assert!(!s.dir.join(&r.id).exists(), "its runs and logs are gone");
        assert!(RoutineService::load(s.dir.clone()).file.routines.iter().all(|x| x.id != r.id));

        // The run's thread ends later: nothing is written for it.
        std::fs::create_dir_all(s.dir.join(&r.id).join("logs")).unwrap();
        assert_eq!(s.finished(&r.id, ended(&start, Outcome::Stopped, None, t0() + MIN)), None);
        assert_eq!(s.leftover(&r.id), Some(s.dir.join(&r.id)), "the folder the run made again");
        assert!(!s.dir.join(&r.id).join("runs.json").exists());
        assert_eq!(s.leftover(&other.id), None);
        assert_eq!(s.note(note("q3", &r.id, &start.record.id, ask("Still there?")), t0()), Effect::Nothing);
        assert_eq!(s.waiting.len(), 1);
        assert!(s.delete(&r.id).is_err());
        // A record for a run that isn't the routine's live one is dropped too.
        let stray = RunRecord { id: "run-stray".into(), ..ended(&other_start, Outcome::Failed, Some("x"), t0()) };
        assert_eq!(s.finished(&other.id, stray), None);
        assert!(s.history(&other.id).iter().all(|h| h.id != "run-stray"));
        assert!(s.running.contains_key(&other.id));
    }

    #[test]
    fn a_chosen_folder_is_never_removed() {
        let (t, mut s) = service();
        let work = t.path().join("repo");
        std::fs::create_dir_all(&work).unwrap();
        let r = s.save_routine(Routine { folder: Some(work.display().to_string()), ..draft("Gmail check", every_15()) }, t0()).unwrap();
        started(&mut s, &r.id, t0());
        remove_folder(s.delete(&r.id).unwrap());
        assert!(work.exists());
        assert!(!s.dir.join(&r.id).exists());
    }

    #[test]
    fn a_run_whose_agent_is_gone_fails_with_the_reason() {
        let (_t, mut s) = service();
        let r = s.save_routine(Routine { custom: Some("agent-7".into()), ..draft("Gmail check", every_15()) }, t0()).unwrap();
        let gone = resolve(&r, None);
        let reason = gone.clone().expect_err("no custom agent, no program");
        assert!(reason.contains("custom agent"), "{reason}");
        // One of another kind is gone too.
        let codex = CustomAgent { id: "agent-7".into(), command: "cx".into(), kind: Harness::Codex, config_dir: None };
        assert!(resolve(&r, Some(&codex)).is_err());
        #[cfg(unix)]
        {
            let claude = CustomAgent { kind: Harness::ClaudeCode, ..codex };
            assert!(matches!(resolve(&r, Some(&claude)), Ok(Program::Shell { .. })));
        }

        match s.begin(&r, Trigger::Schedule, true, t0(), None, gone).unwrap() {
            Begun::Failed { record, banner } => {
                assert_eq!(record.outcome, Outcome::Failed);
                assert_eq!(record.error.as_deref(), Some(reason.as_str()));
                assert!(record.late);
                assert_eq!(banner, None);
                assert_eq!(s.history(&r.id), [record]);
            }
            Begun::Run(_) => panic!("ran without an agent"),
        }
        assert_eq!(s.file.state[&r.id].failures, 1);
        assert!(!s.running.contains_key(&r.id));
        let deleted = Routine { id: "routine-9".into(), ..r.clone() };
        assert_eq!(s.begin(&deleted, Trigger::RunNow, false, t0(), None, program()).err().as_deref(), Some("That routine is gone."));
    }

    #[test]
    fn three_failures_in_a_row_raise_one_banner() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        let go = |s: &mut RoutineService, outcome: Outcome| {
            let start = started(s, &r.id, t0());
            s.finished(&r.id, ended(&start, outcome, Some("Not signed in"), t0() + MIN))
        };
        assert_eq!(go(&mut s, Outcome::Failed), None);
        assert_eq!(go(&mut s, Outcome::Stopped), None, "a stop doesn't count");
        assert_eq!(go(&mut s, Outcome::TimedOut), None);
        assert_eq!(go(&mut s, Outcome::Skipped), None);
        assert_eq!(go(&mut s, Outcome::Failed).as_deref(), Some("Gmail check has failed 3 times: Not signed in"));
        assert_eq!(go(&mut s, Outcome::Failed), None, "one banner");
        assert_eq!(s.file.state[&r.id].failures, 4);
        assert_eq!(go(&mut s, Outcome::Done), None);
        assert_eq!(s.file.state[&r.id].failures, 0);
        assert!(!s.running.contains_key(&r.id));
        go(&mut s, Outcome::Failed);
        go(&mut s, Outcome::Failed);
        assert!(go(&mut s, Outcome::Failed).is_some(), "after a done, three more raise it again");
        let history = s.history(&r.id);
        assert_eq!(history.len(), 10);
        assert!(history.iter().all(|h| h.outcome != Outcome::Running), "each live record was replaced");
    }

    #[test]
    fn an_answer_starts_a_new_run_with_the_question_and_answer() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        let start = started(&mut s, &r.id, t0());
        let effect = s.note(note("q1", &r.id, &start.record.id, ask("Pay the £12 invoice?")), t0());
        assert_eq!(effect, Effect::Banner { title: "Gmail check asks".into(), body: "Pay the £12 invoice?".into(), speak: None });
        assert_eq!(s.waiting[0], Question { id: "q1".into(), routine: r.id.clone(), run: start.record.id.clone(), question: "Pay the £12 invoice?".into(), options: vec!["Yes".into(), "No".into()], at: t0() });
        s.finished(&r.id, ended(&start, Outcome::Done, None, t0() + MIN));

        let next = match s.answer("q1", "Yes, pay it", &r, t0() + 2 * MIN, program()).unwrap() {
            Begun::Run(start) => *start,
            Begun::Failed { .. } => panic!("failed"),
        };
        assert!(s.waiting.is_empty() && maya_core::routine::load_waiting(&s.dir).is_empty());
        assert!(s.answer("q1", "again", &r, t0(), program()).is_err());
        assert_eq!(next.record.trigger, Trigger::Answer);
        assert_ne!(next.record.id, start.record.id);
        assert!(next.prompt.contains("Pay the £12 invoice?") && next.prompt.contains("Yes, pay it"), "{}", next.prompt);
        assert!(next.prompt.contains("Check my mail."));

        s.note(note("q2", &r.id, &next.record.id, ask("And the other one?")), t0());
        // Running, or an agent that can't start: the question stays.
        assert_eq!(s.answer("q2", "Yes", &r, t0(), program()).err().as_deref(), Some("Gmail check is already running."));
        s.finished(&r.id, ended(&next, Outcome::Done, None, t0() + 3 * MIN));
        assert!(matches!(s.answer("q2", "Yes", &r, t0() + 4 * MIN, Err("gone".into())), Ok(Begun::Failed { .. })));
        assert_eq!(s.waiting.len(), 1);
        assert_eq!(maya_core::routine::load_waiting(&s.dir).len(), 1);
        assert_eq!(s.dismiss("q2"), Ok(true));
        assert_eq!(s.dismiss("q2"), Ok(false));
        assert!(s.waiting.is_empty());
    }

    #[test]
    fn notes_for_an_unknown_routine_are_dropped() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        let notify = |i: usize| NoteKind::Notify { title: format!("Mail {i}"), body: "From Ana".into() };
        assert_eq!(s.note(note("n1", "routine-99", "run-1", notify(0)), t0()), Effect::Nothing);
        assert_eq!(s.note(note("n2", &r.id, "run-1", notify(0)), t0()), Effect::Nothing, "not running");
        let start = started(&mut s, &r.id, t0());
        assert_eq!(s.note(note("n3", &r.id, "run-old", notify(0)), t0()), Effect::Nothing, "not its live run");
        assert_eq!(s.note(note("n3", &r.id, &start.record.id, notify(0)), t0()), Effect::Banner { title: "Mail 0".into(), body: "From Ana".into(), speak: Some("Gmail check: Mail 0.".into()) });
        // tell_maya: on the record; a banner only when urgent.
        assert_eq!(s.note(note("t1", &r.id, &start.record.id, NoteKind::TellMaya { text: "3 new mails".into(), urgent: false }), t0()), Effect::Nothing);
        assert_eq!(s.note(note("t2", &r.id, &start.record.id, NoteKind::TellMaya { text: "The server is down".into(), urgent: true }), t0()), Effect::Banner { title: "Gmail check".into(), body: "The server is down".into(), speak: None });
        // At most 5 banners a run; past that a notify is kept on its record
        // and a question waits with no banner.
        let banners = (1..6).filter(|&i| matches!(s.note(note(&format!("m{i}"), &r.id, &start.record.id, notify(i)), t0()), Effect::Banner { .. })).count();
        assert_eq!(banners, 3);
        assert_eq!(s.note(note("q1", &r.id, &start.record.id, ask("Pay?")), t0()), Effect::Nothing);
        assert_eq!(s.waiting.iter().map(|q| q.question.as_str()).collect::<Vec<_>>(), ["Pay?"]);
        let notes = &s.history(&r.id)[0].notes;
        assert_eq!(notes, &["3 new mails", "The server is down", "Mail 4: From Ana", "Mail 5: From Ana"]);
        // The record keeps them when the run ends.
        s.finished(&r.id, ended(&start, Outcome::Done, None, t0() + MIN));
        assert_eq!(s.history(&r.id)[0].notes.len(), 4);
    }

    #[test]
    fn a_run_asks_at_most_5_questions_and_keeps_at_most_50_notes() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        let start = started(&mut s, &r.id, t0());
        for i in 1..=7 {
            s.note(note(&format!("q{i}"), &r.id, &start.record.id, ask(&format!("Q{i}?"))), t0());
        }
        assert_eq!(s.waiting.iter().map(|q| q.question.as_str()).collect::<Vec<_>>(), ["Q1?", "Q2?", "Q3?", "Q4?", "Q5?"]);
        assert_eq!(s.history(&r.id)[0].notes, ["Asked: Q6?", "Asked: Q7?"]);
        for i in 0..60 {
            s.note(note(&format!("t{i}"), &r.id, &start.record.id, NoteKind::TellMaya { text: format!("note {i}"), urgent: false }), t0());
        }
        let notes = s.history(&r.id)[0].notes.clone();
        assert_eq!(notes.len(), 50);
        assert_eq!((notes[2].as_str(), notes[49].as_str()), ("note 0", "note 47"), "the first 50 are kept");
        // The run's own notes when it ends don't take it past 50.
        let mut done = ended(&start, Outcome::Done, None, t0() + MIN);
        done.notes = vec!["late note".into()];
        s.finished(&r.id, done);
        assert_eq!(s.history(&r.id)[0].notes, notes);
        // The next run asks afresh.
        let next = started(&mut s, &r.id, t0() + 2 * MIN);
        s.note(note("q8", &r.id, &next.record.id, ask("Q8?")), t0());
        assert_eq!(s.waiting.len(), 6);
    }

    #[test]
    fn the_view_says_the_schedule_next_run_and_last_outcome() {
        let (_t, mut s) = service();
        let now = maya_core::now_ms();
        let r = s.save_routine(draft("Gmail check", every_15()), now).unwrap();
        let grok = s.save_routine(Routine { agent: Harness::Grok, schedule: Schedule::Manual, ..draft("Grok", every_15()) }, now).unwrap();
        let view = s.view(now, true);
        let row = &view.routines[0];
        assert_eq!(row.routine, r);
        assert_eq!(row.schedule_text, schedule::words(&r.schedule));
        assert_eq!(row.schedule_text, "every 15 min");
        assert!(row.next.is_some_and(|n| n > now && n <= now + 15 * MIN), "{:?}", row.next);
        assert_eq!((row.last.clone(), row.running.clone(), row.failures, row.reaches_maya), (None, None, 0, true));
        assert_eq!((view.routines[1].next, view.routines[1].reaches_maya), (None, false));
        // With no maya-hook to pass, a Claude run gets no tools either.
        assert!(!s.view(now, false).routines[0].reaches_maya);

        let start = started(&mut s, &r.id, now);
        let row = s.view(now, true).routines[0].clone();
        assert_eq!(row.running, Some(LiveRun { run: start.record.id.clone(), started: now }));
        assert_eq!(row.last, None, "a live run isn't the last outcome");
        s.note(note("q1", &r.id, &start.record.id, ask("Pay?")), now);
        s.finished(&r.id, ended(&start, Outcome::Done, None, now + MIN));
        let view = s.view(now + MIN, true);
        let row = &view.routines[0];
        assert_eq!(row.running, None);
        assert_eq!(row.last.as_ref().map(|l| (l.outcome, l.summary.as_deref())), Some((Outcome::Done, Some("All read."))));
        assert_eq!(view.waiting.len(), 1);
        s.set_enabled(&grok.id, false, now).unwrap();
        s.set_enabled(&r.id, false, now).unwrap();
        assert_eq!(s.view(now, true).routines[0].next, None, "off: no next run");
        let v = serde_json::to_value(s.view(now, true)).unwrap();
        assert!(v["routines"][0]["scheduleText"].is_string() && v["routines"][0]["reachesMaya"].is_boolean(), "{v}");
    }

    #[test]
    fn only_one_maya_on_a_machine_runs_the_routines() {
        let (_t, mut first) = service();
        let r = first.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        let start = started(&mut first, &r.id, t0());
        first.note(note("q1", &r.id, &start.record.id, ask("Pay?")), t0());
        assert!(first.view(t0(), true).scheduler);

        // A second Maya on the same machine: it shows the routines, and leaves them alone.
        let mut second = RoutineService::load(first.dir.clone());
        assert!(!second.claim(), "the first holds the lock");
        assert!(!second.claim(), "and still does");
        let view = second.view(t0(), true);
        assert!(!view.scheduler);
        assert_eq!(view.routines.len(), 1);
        assert_eq!(serde_json::to_value(&view).unwrap()["scheduler"], false);
        assert_eq!(second.history(&r.id)[0].outcome, Outcome::Running, "its live run is not marked stopped");
        assert!(second.due_now(t0() + 60 * MIN, &Utc).is_empty());
        let here = Err(ELSEWHERE.to_string());
        assert_eq!(second.begin(&r, Trigger::RunNow, false, t0(), None, program()).err(), here.clone().err());
        assert_eq!(second.save_routine(draft("Slack check", every_15()), t0()).err(), here.clone().err());
        assert_eq!(second.set_enabled(&r.id, false, t0()).err(), here.clone().err());
        assert_eq!(second.delete(&r.id).err(), here.clone().err());
        assert_eq!(second.dismiss("q1"), here.clone());
        assert_eq!(second.answer("q1", "Yes", &r, t0(), program()).err(), here.err());
        let on_disk = RoutineService::load(first.dir.clone());
        assert_eq!((on_disk.file, on_disk.waiting.len()), (first.file.clone(), 1), "nothing was written");

        // The first Maya quits: the second takes over and reads the routines afresh.
        first.finished(&r.id, ended(&start, Outcome::Done, None, t0() + MIN));
        first.save_routine(Routine { name: "Mail".into(), ..r.clone() }, t0() + MIN).unwrap();
        drop(first);
        assert!(second.claim());
        assert!(second.view(t0(), true).scheduler);
        assert_eq!(second.routine(&r.id).map(|x| x.name.as_str()), Some("Mail"));
        assert!(second.save_routine(draft("Slack check", every_15()), t0()).is_ok());
    }

    #[test]
    fn a_routines_file_that_cannot_be_read_is_never_overwritten() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("routines");
        let file = dir.join("routines.json");
        std::fs::create_dir_all(&file).unwrap();
        let mut s = RoutineService::load(dir);
        assert!(s.claim());
        let why = format!("Maya couldn't read your routines file; fix or move {} and restart.", file.display());
        assert_eq!(s.save_routine(draft("Gmail check", every_15()), t0()).err(), Some(why));
        assert!(s.file.routines.is_empty());
        assert!(file.is_dir(), "left as it was");
    }

    #[test]
    fn a_run_left_running_when_maya_quit_reads_as_stopped() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        started(&mut s, &r.id, t0());
        let dir = s.dir.clone();
        drop(s);
        let mut again = RoutineService::load(dir);
        assert_eq!(again.history(&r.id)[0].outcome, Outcome::Running, "only the Maya that runs the routines marks it");
        assert!(again.claim());
        let history = again.history(&r.id);
        assert_eq!(history[0].outcome, Outcome::Stopped);
        assert!(history[0].error.is_some());
        assert!(again.running.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_run_gets_the_routine_env_and_the_tool_server() {
        let (_t, mut s) = service();
        let r = s.save_routine(Routine { agent: Harness::Codex, ..draft("Gmail check", every_15()) }, t0()).unwrap();
        let start = started(&mut s, &r.id, t0());
        let spec = spec_for(&s.dir, Some("/h/.claude/maya/maya-hook".into()), None, &start);
        let env: HashMap<_, _> = spec.env.iter().cloned().collect();
        assert_eq!(env["MAYA_ROUTINE"], r.id);
        assert_eq!(env["MAYA_RUN"], start.record.id);
        assert_eq!(env["MAYA_ROUTINE_NAME"], "Gmail check");
        assert_eq!(env["MAYA_AGENT"], "codex");
        assert_eq!(spec.mcp.as_ref().map(|m| (m.command.clone(), m.env.clone())), Some(("/h/.claude/maya/maya-hook".into(), spec.env.clone())));
        assert_eq!(spec.cwd, s.dir.join(&r.id).join("work"));
        assert!(spec.own_cwd, "Maya makes the routine's own folder");
        let chosen = Start { routine: Routine { folder: Some("~/dev/repo".into()), ..start.routine.clone() }, record: start.record.clone(), stop: start.stop.clone(), program: start.program.clone(), prompt: start.prompt.clone() };
        let spec = spec_for(&s.dir, None, None, &chosen);
        assert_eq!((spec.cwd, spec.own_cwd), (dirs::home_dir().unwrap().join("dev/repo"), false), "a chosen folder must be there");
        let spec = spec_for(&s.dir, Some("/h/.claude/maya/maya-hook".into()), None, &start);
        assert_eq!(spec.log, maya_core::routine::log_path(&s.dir, &r.id, &start.record.id));
        assert_eq!(spec.limit, std::time::Duration::from_secs(30 * 60));
        assert!(spec_for(&s.dir, None, None, &start).mcp.is_none());
    }

    #[test]
    fn a_built_in_agent_gets_the_users_path() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        let start = started(&mut s, &r.id, t0());
        assert!(matches!(start.program, Program::Binary(_)));
        let spec = spec_for(&s.dir, Some("/h/maya-hook".into()), Some("/u/.local/bin:/usr/bin"), &start);
        let path: Vec<_> = spec.env.iter().filter(|(k, _)| k == "PATH").map(|(_, v)| v.as_str()).collect();
        assert_eq!(path, ["/u/.local/bin:/usr/bin"]);
        assert!(spec.mcp.unwrap().env.iter().all(|(k, _)| k != "PATH"), "the tool server keeps the agent's own");
        assert!(spec_for(&s.dir, None, None, &start).env.iter().all(|(k, _)| k != "PATH"));
        // A custom agent's login shell sets its own.
        let shell = Start { program: Program::Shell { shell: "/bin/zsh".into(), command: "claude-max".into() }, ..start };
        assert!(spec_for(&s.dir, None, Some("/u/bin"), &shell).env.iter().all(|(k, _)| k != "PATH"));
    }

    #[test]
    fn notes_written_just_before_a_run_ends_are_taken_before_it_is_recorded() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        let start = started(&mut s, &r.id, t0());
        let inbox_dir = s.dir.join("inbox");
        // Written after the last claim, before the run's thread records it.
        inbox::write(&inbox_dir, &note("q1", &r.id, &start.record.id, ask("Pay?"))).unwrap();
        inbox::write(&inbox_dir, &note("t1", &r.id, &start.record.id, NoteKind::TellMaya { text: "Done reading".into(), urgent: false })).unwrap();
        let routines = Mutex::new(s);
        let end = wrap_up(&routines, &r.id, ended(&start, Outcome::Failed, Some("x"), t0() + MIN));
        assert!(end.effects.contains(&Effect::Banner { title: "Gmail check asks".into(), body: "Pay?".into(), speak: None }), "{:?}", end.effects);
        assert_eq!((end.banner, end.leftover), (None, None));
        let s = routines.into_inner().unwrap();
        assert_eq!(s.waiting.len(), 1);
        let record = &s.history(&r.id)[0];
        assert_eq!((record.outcome, record.notes.clone()), (Outcome::Failed, vec!["Done reading".to_string()]));
        assert!(!s.running.contains_key(&r.id));
        assert!(inbox::claim(&inbox_dir).is_empty());
    }

    #[test]
    fn ids_are_never_used_twice() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        started(&mut s, &r.id, t0());
        // Deleted, but its run made its folder again before it ended.
        s.delete(&r.id).unwrap();
        assert!(s.dir.join(&r.id).exists());
        let again = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        assert_ne!(again.id, r.id);
        remove_folder(s.leftover(&r.id));
        let third = s.save_routine(draft("Gmail check", every_15()), t0() + 5).unwrap();
        assert_eq!(third.id, format!("routine-{}", t0() + 5));
    }

    #[test]
    fn nothing_starts_while_maya_quits() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        s.quitting = true;
        assert!(s.due_now(t0() + 8 * MIN, &Utc).is_empty());
        assert_eq!(s.file.state[&r.id].since, t0(), "no slot is used up");
        assert_eq!(s.begin(&r, Trigger::RunNow, false, t0(), None, program()).err().as_deref(), Some("Maya is quitting."));
        assert!(s.history(&r.id).is_empty());
    }

    #[test]
    fn a_run_of_a_routine_with_no_state_starts_its_count_from_then() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        s.file.state.clear();
        s.skip(&r.id, false, t0() + 20 * MIN);
        assert_eq!(s.file.state[&r.id], State { since: t0() + 20 * MIN, failures: 0 });
    }

    #[test]
    fn a_runs_banners_and_the_failure_banner_become_alerts() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        let start = started(&mut s, &r.id, t0());
        let tell = |text: &str| NoteKind::TellMaya { text: text.into(), urgent: false };
        assert!(matches!(s.note(note("q1", &r.id, &start.record.id, ask("Pay?")), t0()), Effect::Banner { .. }));
        assert_eq!(s.alerts.len(), 1);
        let a = s.alerts[0].clone();
        assert_eq!((a.at, a.title.as_str(), a.body.as_str(), a.speak.as_deref()), (t0(), "Gmail check asks", "Pay?", None));
        s.note(note("n1", &r.id, &start.record.id, NoteKind::Notify { title: "Mail".into(), body: "From Ana".into() }), t0() + 1);
        assert_eq!(s.alerts[1].speak.as_deref(), Some("Gmail check: Mail."), "the effect's speak line");
        s.note(note("t1", &r.id, &start.record.id, tell("3 new mails")), t0());
        assert_eq!(s.alerts.len(), 2, "no banner, no alert");
        s.finished(&r.id, ended(&start, Outcome::Done, None, t0() + MIN));

        // The third failure in a row: one alert, as `failing` banners it.
        for _ in 0..3 {
            let go = started(&mut s, &r.id, t0());
            s.finished(&r.id, ended(&go, Outcome::Failed, Some("Not signed in"), t0() + 2 * MIN));
        }
        assert_eq!(s.alerts.len(), 3);
        let a = s.alerts[2].clone();
        assert_eq!((a.at, a.title.as_str(), a.body.as_str(), a.speak), (t0() + 2 * MIN, "A routine keeps failing", "Gmail check has failed 3 times: Not signed in", None));

        // And when it is `begin` that records the third failure.
        let go = started(&mut s, &r.id, t0());
        s.finished(&r.id, ended(&go, Outcome::Done, None, t0() + 3 * MIN));
        for _ in 0..2 {
            let go = started(&mut s, &r.id, t0());
            s.finished(&r.id, ended(&go, Outcome::Failed, Some("x"), t0() + 3 * MIN));
        }
        assert!(matches!(s.begin(&r, Trigger::RunNow, false, t0() + 4 * MIN, None, Err("No agent.".into())), Ok(Begun::Failed { banner: Some(_), .. })));
        assert_eq!(s.alerts.len(), 4);
        assert_eq!((s.alerts[3].at, s.alerts[3].body.as_str()), (t0() + 4 * MIN, "Gmail check has failed 3 times: No agent."));
        let ids: std::collections::HashSet<_> = s.alerts.iter().map(|a| a.id.clone()).collect();
        assert_eq!(ids.len(), 4, "each alert its own id");
    }

    #[test]
    fn the_alerts_keep_twenty_and_the_copy_drops_old_ones() {
        let (_t, mut s) = service();
        let now = maya_core::now_ms();
        s.save_routine(draft("Gmail check", every_15()), now).unwrap();
        for i in 0..25 {
            let at = if i < 24 { now - ALERT_FRESH_MS - 1 } else { now - ALERT_FRESH_MS };
            s.alert(format!("t{i}"), "b".into(), None, at);
        }
        assert_eq!(s.alerts.len(), ALERTS_KEPT);
        assert_eq!(s.alerts[0].title, "t5", "the oldest go");
        let copy = s.machine_routines(now, true, "laptop");
        assert_eq!(copy.machine, "laptop");
        assert!(!copy.away);
        assert_eq!(copy.alerts.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["t24"]);
        let view = s.view(now, true);
        assert_eq!((copy.routines, copy.waiting, copy.scheduler), (view.routines, view.waiting, view.scheduler));
    }

    fn herself(name: &str) -> Routine {
        Routine { herself: true, agent: Harness::ClaudeCode, model: Some("opus".into()), folder: Some("~/dev".into()), ..draft(name, every_15()) }
    }

    #[test]
    fn told_notes_come_from_tell_ask_and_the_third_failure() {
        let (_t, mut s) = service();
        let r = s.save_routine(draft("Gmail check", every_15()), t0()).unwrap();
        let start = started(&mut s, &r.id, t0());
        let tell = NoteKind::TellMaya { text: "3 new mails".into(), urgent: false };
        assert!(matches!(s.note(note("t1", &r.id, &start.record.id, tell), t0()), Effect::Nothing));
        assert_eq!(s.told.len(), 1);
        let urgent = NoteKind::TellMaya { text: "Server down".into(), urgent: true };
        assert!(matches!(s.note(note("t0", &r.id, &start.record.id, urgent), t0()), Effect::Banner { .. }));
        assert_eq!(s.told.pop_back().unwrap().what, Told::Says { text: "Server down".into() }, "an urgent tell is a Says too");
        assert_eq!((s.told[0].routine.as_str(), s.told[0].at, s.told[0].what.clone()), ("Gmail check", t0(), Told::Says { text: "3 new mails".into() }));
        s.note(note("q1", &r.id, &start.record.id, ask("Pay?")), t0());
        assert_eq!(s.told[1].what, Told::Asks { question: "q1".into(), text: "Pay?".into(), options: vec!["Yes".into(), "No".into()] });
        for i in 2..=QUESTIONS_PER_RUN + 1 {
            s.note(note(&format!("q{i}"), &r.id, &start.record.id, ask("More?")), t0());
        }
        let asks = s.told.iter().filter(|n| matches!(n.what, Told::Asks { .. })).count();
        assert_eq!(asks as u32, QUESTIONS_PER_RUN, "the question past the cap gives no note");
        s.finished(&r.id, ended(&start, Outcome::Done, None, t0() + MIN));
        for _ in 0..3 {
            let go = started(&mut s, &r.id, t0());
            s.finished(&r.id, ended(&go, Outcome::Failed, Some("Not signed in"), t0() + 2 * MIN));
        }
        let last = s.told.back().unwrap();
        assert_eq!((last.at, last.what.clone()), (t0() + 2 * MIN, Told::Failing { reason: "Not signed in".into() }));
        let ids: std::collections::HashSet<_> = s.told.iter().map(|n| n.id.clone()).collect();
        assert_eq!(ids.len(), s.told.len(), "each note its own id");

        let copy = s.machine_routines(t0() + 2 * MIN, true, "laptop");
        assert!(copy.creates);
        assert_eq!(copy.told.len(), s.told.len());
        let later = s.machine_routines(t0() + 2 * MIN + ALERT_FRESH_MS + 1, true, "laptop");
        assert!(later.told.is_empty(), "old notes are dropped from the copy");
        assert!(later.creates);
        for i in 0..TOLD_KEPT + 5 {
            s.tell("Gmail check", Told::Says { text: format!("n{i}") }, t0());
        }
        assert_eq!(s.told.len(), TOLD_KEPT);
    }

    #[test]
    fn a_herself_routine_saves_without_an_agent() {
        let (_t, mut s) = service();
        let saved = s.save_routine(herself("Review start"), t0()).unwrap();
        assert!(saved.herself);
        assert_eq!((saved.agent, saved.custom, saved.model, saved.folder), (Harness::Other, None, None, None));
        let view = s.view(t0(), true);
        assert!(view.routines[0].reaches_maya);
        assert!(s.view(t0(), false).routines[0].reaches_maya, "with or without maya-hook");
    }

    #[test]
    fn create_and_hand_off_decisions() {
        let new = herself("Review start");
        assert_eq!(create_refusal(&new, true, true), None);
        assert_eq!(create_refusal(&new, false, true), Some("Routines for Maya herself are made on the main."));
        assert_eq!(create_refusal(&Routine { herself: false, ..new.clone() }, false, true), None);
        assert_eq!(create_refusal(&Routine { id: "routine-1".into(), ..new.clone() }, true, true), Some("A new routine has no id."));
        assert_eq!(create_refusal(&draft("Mail", every_15()), true, false), Some("That agent isn't on this machine."));
        assert_eq!(hand_outcome(true, true), Ok(()));
        assert_eq!(hand_outcome(true, false), Err((Outcome::Failed, "Maya's brain isn't running right now.".into())));
        assert_eq!(hand_outcome(false, false), Err((Outcome::Skipped, "Maya (herself) runs where Maya's brain runs, and it doesn't run here.".into())));
        assert_eq!(answer_refusal(&new), Some("Maya (herself) routines don't take answers."));
        assert_eq!(answer_refusal(&draft("Mail", every_15())), None);
    }

    #[test]
    fn a_herself_run_is_recorded_at_once() {
        let (_t, mut s) = service();
        let r = s.save_routine(herself("Review start"), t0()).unwrap();
        assert_eq!(s.handed(&r, Trigger::Schedule, false, t0(), Ok(())), None);
        let runs = s.history(&r.id);
        assert_eq!(runs.len(), 1);
        assert_eq!((runs[0].outcome, runs[0].summary.as_deref(), runs[0].ended), (Outcome::Done, Some("Sent to Maya."), Some(t0())));
        assert_eq!(s.file.state[&r.id].failures, 0);
        for i in 0..3 {
            let why = "Maya (herself) runs where Maya's brain runs, and it doesn't run here.";
            assert_eq!(s.handed(&r, Trigger::Schedule, false, t0() + MIN + i, Err((Outcome::Skipped, why.into()))), None);
        }
        assert_eq!(s.file.state[&r.id].failures, 0, "a skip counts no failure");
        assert_eq!(s.history(&r.id)[0].error.as_deref().map(|e| e.starts_with("Maya (herself)")), Some(true));
        assert!(s.alerts.is_empty() && s.told.is_empty());
        let down = "Maya's brain isn't running right now.";
        assert_eq!(s.handed(&r, Trigger::RunNow, false, t0() + 2 * MIN, Err((Outcome::Failed, down.into()))), None);
        assert_eq!(s.handed(&r, Trigger::RunNow, false, t0() + 3 * MIN, Err((Outcome::Failed, down.into()))), None);
        assert_eq!(s.handed(&r, Trigger::RunNow, false, t0() + 4 * MIN, Err((Outcome::Failed, down.into()))), Some(format!("Review start has failed 3 times: {down}")));
        assert!(s.running.is_empty(), "running never holds the routine");
        assert_eq!(s.alerts.len(), 1, "the banner stays");
        assert!(s.told.is_empty(), "her own routine's failure is not a note to her brain");
    }

    #[test]
    fn a_herself_run_is_only_sent_when_her_session_took_it() {
        assert_eq!(sent_outcome(true), Ok(()));
        assert_eq!(sent_outcome(false), Err((Outcome::Failed, "Maya's brain isn't running right now.".into())));
    }

    fn copy(machine: &str) -> MachineRoutines {
        MachineRoutines { machine: machine.into(), ..Default::default() }
    }

    #[test]
    fn leaving_the_network_forgets_the_other_machines() {
        let mut n = RoutinesNet::default();
        assert!(!n.forget_others(), "nothing to forget");
        n.others = vec![copy("laptop")];
        assert!(n.forget_others());
        assert!(n.others.is_empty());
    }

    #[test]
    fn an_older_copy_never_replaces_a_newer_one() {
        let (_t, mut s) = service();
        let mut n = RoutinesNet::default();
        let (first, second) = (s.next_copy(), s.next_copy());
        assert!(second > first);
        let view = |m: &str| RoutinesView { machine: m.into(), ..s.view(t0(), true) };
        n.keep(second, copy("new"), Some(view("new")));
        n.keep(first, copy("old"), Some(view("old")));
        assert_eq!((n.own.as_ref().map(|o| o.machine.as_str()), n.view.as_ref().map(|v| v.machine.as_str())), (Some("new"), Some("new")));
        n.keep(second + 1, copy("newer"), None);
        assert_eq!((n.own.as_ref().map(|o| o.machine.as_str()), n.view.as_ref().map(|v| v.machine.as_str())), (Some("newer"), Some("new")), "no view: the last one stays");
    }

    fn board(machine: &str, connected: bool, routines: Option<maya_core::routine::view::MachineRoutines>) -> maya_core::net::merge::RemoteBoard {
        maya_core::net::merge::RemoteBoard { machine: machine.into(), hostname: String::new(), platform: String::new(), address: String::new(), cards: vec![], dirs: vec![], agents: None, remembered: None, worktrees: false, terminals: false, terminal_choices: None, commands: None, received_at: 0, connected, custom_agents: None, custom_resume: false, images: false, replies: false, routines }
    }

    #[test]
    fn a_request_for_an_away_machine_is_refused_at_once() {
        let remotes = vec![board("laptop", false, Some(Default::default()))];
        assert_eq!(route_check(&remotes, "laptop"), Err("laptop is away.".into()));
        assert_eq!(route_check(&[], "laptop"), Err("laptop is away.".into()), "an unknown machine is away too");
    }

    #[test]
    fn an_older_assistant_is_refused_without_sending() {
        let remotes = vec![board("laptop", true, None)];
        assert_eq!(route_check(&remotes, "laptop"), Err("laptop's Maya is too old for routines.".into()));
    }

    #[test]
    fn a_connected_assistant_that_sends_routines_can_be_asked() {
        let remotes = vec![board("laptop", true, Some(Default::default()))];
        assert_eq!(route_check(&remotes, "laptop"), Ok(()));
    }
}
