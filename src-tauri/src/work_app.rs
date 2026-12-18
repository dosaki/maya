//! My Work on the app's side: the action items a main (or a standalone
//! Maya) keeps, the To do lists it sends the other Mayas, the inbox its
//! agents write to, and the page's commands.
//!
//! Locks: `work` is taken alone, never with another lock, and never across
//! a network call, a banner or speech. `refresh` reads `reviews`,
//! `deployments` and `store` one at a time, then takes `work`, and lets go
//! of it before it emits, hands the list to the server or announces.
//! `REFRESH` keeps two refreshes from crossing (one built from older lists
//! saving over a newer one); it is held across the emit and the server's
//! copy, never across a banner.

use crate::{AppState, DeploymentState, ReviewState};
use maya_core::config::{GitProvider, NetworkRole};
use maya_core::deployments::{DeploymentRun, RunWait};
use maya_core::launch;
use maya_core::log;
use maya_core::model::{Card, Harness};
use maya_core::net::client::{LOST, NOT_CONNECTED, TIMED_OUT};
use maya_core::net::protocol::{new_id, Request};
use maya_core::net::routing::ROUTE_TIMEOUT;
use maya_core::notify;
use maya_core::reviews::{Reason, ReviewMark, ReviewPr};
use maya_core::session_pick::{self, Candidate};
use maya_core::store::now_ms;
use maya_core::work::action::{self, unseen_agent_items, ActionItem, Added, CloseHow, CreatedBy, Op, OpKind, RecentDone, RecentKind, Source, WorkFile, DONE_SHOWN_MS, LAST_LIST, ON_THE_MAIN, WORK_TOO_OLD as TOO_OLD};
use maya_core::work::inbox::{self, Claimed};
use maya_core::work::store::{self, Loaded};
use maya_core::work::reminder::{self, Fired};
use maya_core::work::{origin, WorkSnapshot};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter, Manager};

/// How often the inbox is looked at: well inside the 2 s an agent's
/// `maya-hook` waits for its answer.
const POLL: Duration = Duration::from_secs(1);
/// How often old results are tidied and closed items forgotten.
const TIDY_EVERY: Duration = Duration::from_secs(3600);

/// Which Maya the page is on: it decides where the To do list comes from.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Main,
    Assistant,
    Standalone,
}

impl From<NetworkRole> for Role {
    fn from(r: NetworkRole) -> Role {
        match r {
            NetworkRole::Main => Role::Main,
            NetworkRole::Assistant => Role::Assistant,
            NetworkRole::Off => Role::Standalone,
        }
    }
}

/// What the page gets (`"work"` and `work_state`).
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WorkView {
    pub snapshot: WorkSnapshot,
    /// This assistant's main sent no `CAP_WORK`: it keeps no list.
    pub main_too_old: bool,
    pub role: Role,
    /// Approve and Reject can be used here: on a main or a standalone
    /// Maya, and on an assistant its main lets mirror.
    pub can_answer_deployments: bool,
    /// Why the list started empty (the file was kept aside) or cannot be
    /// changed (it cannot be read); none when all is well.
    pub notice: Option<String>,
    /// This Maya's name, as the sources of the items added here name it:
    /// the machine a local card runs on (`refresh` sets it).
    pub machine: String,
}

/// What the main answers when it cannot read or save its list: the op is
/// not applied, so it waits to be sent again.
const CANNOT_READ: &str = "Maya cannot read her action items";
const CANNOT_SAVE: &str = "Could not save the action items";

/// The main's action items, or an assistant's copy of its main's list.
pub struct WorkService {
    path: PathBuf,
    /// The app's own queue, where a joining Maya hands its own items over.
    outbox: PathBuf,
    file: WorkFile,
    /// Why `actions.json` cannot be read: while set nothing is changed or
    /// saved over it, and the inbox waits.
    unreadable: Option<String>,
    notice: Option<String>,
    /// The snapshot last built here (a main or a standalone Maya), to see
    /// which PR and deployment rows have left.
    last: Option<WorkSnapshot>,
    /// The main's last `Down::Work` (an assistant).
    from_main: Option<WorkSnapshot>,
    /// The main listed `CAP_WORK` on the current connection.
    main_work: bool,
    /// The main connected without `CAP_WORK`.
    main_too_old: bool,
    /// The main lets this assistant mirror (its `welcome` said so), which
    /// answering a deployment needs.
    may_mirror: bool,
    /// The items seen so far, so an agent's item is announced once.
    seen: HashSet<String>,
    /// This Maya's answer to each run it answered: approved or not.
    answers: HashMap<u64, bool>,
    /// The connection to the main went down and no new one has started:
    /// the list shown is the last one it sent.
    link_down: bool,
    /// The ops this process wrote to the outbox (the page's, a hand-over),
    /// by id, as written: only an op found there with its id and exactly
    /// this content keeps the author written in it, and only until it is
    /// delivered once; any other op found there is taken as an agent's.
    own_ops: HashMap<String, Op>,
    /// The reminders already fired, by item, and the file that keeps them.
    fired: Fired,
    fired_path: PathBuf,
}

impl WorkService {
    /// The service with `<claude_dir>/maya/actions.json`, closed items past
    /// their week forgotten.
    pub fn load(claude_dir: &Path, now: u64) -> WorkService {
        let path = store::path(claude_dir);
        let loaded = store::load(&path);
        let outbox = inbox::outbox_dir(claude_dir);
        let fired_path = reminder::path(claude_dir);
        let mut w = WorkService { path, outbox, file: WorkFile::default(), unreadable: None, notice: None, last: None, from_main: None, main_work: false, main_too_old: false, may_mirror: false, seen: HashSet::new(), answers: HashMap::new(), link_down: false, own_ops: HashMap::new(), fired: Fired::load(&fired_path), fired_path };
        w.take(loaded, now);
        w
    }

    fn take(&mut self, loaded: Loaded, now: u64) {
        match loaded {
            Loaded::Fresh(f) | Loaded::Ok(f) => {
                self.file = f;
                if self.unreadable.take().is_some() {
                    log::line("work", format!("{} can be read again", self.path.display()));
                    self.notice = None;
                }
            }
            Loaded::Bad { kept_as } => {
                log::line("work", format!("{} could not be read; kept as {}, the list starts empty", self.path.display(), kept_as.display()));
                self.notice = Some(format!("Maya could not read her action items; the file is kept as {} and the list starts empty.", kept_as.display()));
                self.file = WorkFile::default();
                self.unreadable = None;
            }
            Loaded::Unreadable(e) => {
                if self.unreadable.as_deref() != Some(e.as_str()) {
                    log::line("work", format!("cannot read the action items: {e}"));
                }
                self.notice = Some(format!("{CANNOT_READ}: {e}"));
                self.unreadable = Some(e);
            }
        }
        self.seen = self.file.items.iter().map(|i| i.id.clone()).collect();
        self.purge(now);
    }

    /// Tries the file again while it cannot be read.
    fn retry_load(&mut self, now: u64) {
        if self.unreadable.is_some() {
            let loaded = store::load(&self.path);
            self.take(loaded, now);
        }
    }

    fn save(&self) {
        if self.unreadable.is_some() {
            return;
        }
        if let Err(e) = store::save(&self.path, &self.file) {
            log::line("work", format!("could not save the action items: {e}"));
        }
    }

    /// Applies `op` and saves the list; on an error nothing changes.
    fn apply(&mut self, op: &Op, now: u64) -> Result<ActionItem, String> {
        if let Some(e) = &self.unreadable {
            return Err(format!("{CANNOT_READ}: {e}"));
        }
        let mut next = self.file.clone();
        let item = action::apply(&mut next, op, now)?;
        // Changed here, it is this Maya's own list.
        next.mirrored = false;
        action::purge(&mut next, now);
        store::save(&self.path, &next).map_err(|e| format!("{CANNOT_SAVE}: {e}"))?;
        self.file = next;
        Ok(item)
    }

    /// The open items, oldest first: the main's list on an assistant (the
    /// one it saved while the main has sent none), else this Maya's own.
    fn open_items(&self, role: NetworkRole) -> Vec<ActionItem> {
        let items = match (role, &self.from_main) {
            (NetworkRole::Assistant, Some(snap)) => snap.actions.clone(),
            (NetworkRole::Assistant, None) if self.file.mirrored => self.file.items.clone(),
            (NetworkRole::Assistant, None) => vec![],
            _ => self.file.items.clone(),
        };
        let mut open: Vec<ActionItem> = items.into_iter().filter(|i| i.closed.is_none()).collect();
        open.sort_by_key(|i| i.created_at);
        open
    }

    /// The items a reminder may fire from, or `None` while this Maya has no
    /// list it can trust: the main (or a standalone) needs a readable file; an
    /// assistant needs the main's last list or the one it mirrored, and keeps
    /// them when the link is down. With no list nothing fires and `Fired` is kept.
    fn reminder_items(&self, role: NetworkRole) -> Option<Vec<ActionItem>> {
        let ready = match role {
            NetworkRole::Assistant => self.from_main.is_some() || self.file.mirrored,
            _ => self.unreadable.is_none(),
        };
        ready.then(|| self.open_items(role))
    }

    /// Forgets closed items after a week and recent rows after a day.
    fn purge(&mut self, now: u64) {
        if self.unreadable.is_some() {
            return;
        }
        let before = self.file.clone();
        action::purge(&mut self.file, now);
        if self.file != before {
            self.save();
        }
    }

    /// Keeps the main's `Down::Work`, and writes its items here as well so
    /// `maya-hook mcp` can list them on this machine. A list of this
    /// Maya's own (it was a main or on its own) is handed over first: each
    /// open item goes into the outbox as an `Add` with the item's id, for
    /// the poll to send up in order; only then is the main's list taken.
    fn mirror(&mut self, snap: WorkSnapshot) {
        self.seen.extend(snap.actions.iter().map(|i| i.id.clone()));
        self.from_main = Some(snap.clone());
        if self.unreadable.is_some() {
            return;
        }
        let ops = handover_ops(&self.file);
        for op in &ops {
            // Known before it is on disk, so the poll never finds it unknown.
            self.own_ops.insert(op.id.clone(), op.clone());
            if let Err(e) = inbox::write_op(&self.outbox, op) {
                // Kept as its own list, and tried again with the next list.
                log::line("work", format!("could not hand the action item {} to the main: {e}", op.id));
                return;
            }
        }
        if !ops.is_empty() {
            log::line("work", format!("handing {} action items of this Maya's own to the main", ops.len()));
        }
        if !self.file.mirrored || self.file.items != snap.actions || self.file.recent != snap.recent {
            self.file.items = snap.actions;
            self.file.recent = snap.recent;
            self.file.mirrored = true;
            self.save();
        }
    }

    /// The page's view as `role` sees it, and the agents' items not seen
    /// before (to announce). On a main or a standalone Maya the snapshot is
    /// built here, and the PR and deployment rows that left since the last
    /// one are kept in `recent` (and saved).
    fn view(&mut self, role: NetworkRole, inputs: &Inputs, now: u64) -> (WorkView, Vec<ActionItem>) {
        let role = Role::from(role);
        if role == Role::Assistant {
            let (snapshot, notice) = match &self.from_main {
                Some(snap) if self.link_down => (snap.clone(), self.notice.clone().or_else(|| Some(LAST_LIST.into()))),
                Some(snap) => (snap.clone(), self.notice.clone()),
                // Restarted while the main is away: the list it last sent, saved here.
                None if self.file.mirrored => {
                    let saved = WorkSnapshot { actions: action::open_and_recently_done(&self.file, now), recent: self.file.recent.clone(), ..Default::default() };
                    let notice = if self.main_work { self.notice.clone() } else { self.notice.clone().or_else(|| Some(LAST_LIST.into())) };
                    (saved, notice)
                }
                None => (WorkSnapshot::default(), self.notice.clone()),
            };
            return (WorkView { snapshot, main_too_old: self.main_too_old, role, can_answer_deployments: self.may_mirror, notice, machine: String::new() }, vec![]);
        }
        // A list kept as an assistant is this Maya's own once it is the main.
        if self.file.mirrored && self.unreadable.is_none() {
            self.file.mirrored = false;
            self.save();
        }
        let mut snap = build(&self.file, &inputs.reviews, &inputs.deployments, now);
        if let Some(last) = &self.last {
            let before = WorkSnapshot { recent: self.file.recent.clone(), ..last.clone() };
            let all_runs = inputs.deployments.all_runs();
            let known = Known { all_prs: &inputs.reviews.prs, forges: &inputs.forges, all_runs: &all_runs, answers: &self.answers };
            let recent = diff_recent(&before, &snap, &known, now);
            // An answer is kept only while its run is listed.
            self.answers.retain(|id, _| all_runs.iter().any(|r| r.run_id == *id));
            if recent != self.file.recent {
                self.file.recent = recent;
                self.save();
            }
        }
        snap.recent = self.file.recent.clone();
        let fresh = unseen_agent_items(&mut self.seen, &snap.actions);
        self.last = Some(snap.clone());
        (WorkView { snapshot: snap, main_too_old: false, role, can_answer_deployments: true, notice: self.notice.clone(), machine: String::new() }, fresh)
    }
}

/// What a refresh reads from the other lists.
struct Inputs {
    reviews: ReviewState,
    deployments: DeploymentState,
    /// The forges switched on.
    forges: Vec<GitProvider>,
}

/// The ops that hand a Maya's own list to its first main: an `Add` per open
/// item, oldest first, with the item's id as the op id (the main finds an
/// item it already has by that id) and the item's author, source and the
/// author of its title, so an agent's words stay an agent's on the main.
/// None for a list that is already a main's copy.
fn handover_ops(file: &WorkFile) -> Vec<Op> {
    if file.mirrored {
        return vec![];
    }
    let mut open: Vec<&ActionItem> = file.items.iter().filter(|i| i.closed.is_none()).collect();
    open.sort_by_key(|i| i.created_at);
    open.into_iter()
        .map(|i| Op {
            id: i.id.clone(),
            at: i.created_at,
            by: i.created_by.clone(),
            kind: OpKind::Add { title: i.title.clone(), detail: i.detail.clone(), link: i.link.clone(), source: i.source.clone(), title_by: (i.title_by != i.created_by).then(|| i.title_by.clone()), due: i.due },
            origin: None,
        })
        .collect()
}

/// Ops wait in the outbox, or are being sent from it: a new one goes behind them.
fn queue_busy(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| {
        let name = e.file_name();
        let name = name.to_string_lossy();
        e.file_type().is_ok_and(|t| t.is_file()) && (name.ends_with(".json") || name.ends_with(".claimed"))
    })
}

/// The pull requests To do shows: the ones asking for the user's review
/// that they have not reviewed, and their own assigned ones someone
/// approved or asked changes on. One row per URL, its one reason kept; a
/// PR that is both is the Review row while unreviewed.
pub fn filter_prs(prs: &[ReviewPr]) -> Vec<ReviewPr> {
    let mut out: Vec<ReviewPr> = Vec::new();
    for pr in prs {
        let Some(reason) = todo_reason(pr) else { continue };
        let row = ReviewPr { reasons: vec![reason], ..pr.clone() };
        match out.iter_mut().find(|r| r.url == pr.url) {
            Some(r) if reason == Reason::Review => *r = row,
            Some(_) => {}
            None => out.push(row),
        }
    }
    out
}

fn todo_reason(pr: &ReviewPr) -> Option<Reason> {
    if pr.reasons.contains(&Reason::Review) && pr.my_review.is_none() {
        Some(Reason::Review)
    } else if pr.reasons.contains(&Reason::Assigned) && matches!(pr.pr_review, Some(ReviewMark::Approved | ReviewMark::ChangesRequested)) {
        Some(Reason::Assigned)
    } else {
        None
    }
}

/// The main's checks are on and have run, so an empty list means none wait.
fn deployments_checked(d: &DeploymentState) -> bool {
    !d.off && !d.assistant && d.fetched_at.is_some()
}

/// The To do snapshot of a main or a standalone Maya.
fn build(file: &WorkFile, reviews: &ReviewState, deployments: &DeploymentState, now: u64) -> WorkSnapshot {
    WorkSnapshot {
        actions: action::open_and_recently_done(file, now),
        prs: filter_prs(&reviews.prs),
        // Only a run waiting for the user's approval is theirs to do.
        deployments: deployments.runs.iter().filter(|r| matches!(r.wait, RunWait::Approval { .. })).cloned().collect(),
        recent: file.recent.clone(),
        errors: reviews.errors.clone(),
        deployments_checked: deployments_checked(deployments),
    }
}

/// What `diff_recent` needs besides the two snapshots.
pub struct Known<'a> {
    /// Every PR fetched, not only To do's: a reviewed one is still here.
    pub all_prs: &'a [ReviewPr],
    /// The forges whose lists are fresh (on, answered); a row of another
    /// forge did not leave, its check did.
    pub forges: &'a [GitProvider],
    /// Every waiting run, the dismissed ones too.
    pub all_runs: &'a [DeploymentRun],
    /// This Maya's answers by run id: approved or not.
    pub answers: &'a HashMap<u64, bool>,
}

/// The `recent` list after `before` became `after`: `before.recent`, less
/// the rows over a day old and the ones that are back, plus each PR and
/// deployment row that left, and why. A PR still listed and not reviewed
/// by the user left for another reason and is not recorded; nor is a run
/// the user dismissed, nor anything from a check that did not answer.
pub fn diff_recent(before: &WorkSnapshot, after: &WorkSnapshot, known: &Known, now: u64) -> Vec<RecentDone> {
    let shown = |key: &str| after.prs.iter().any(|p| p.url == key) || after.deployments.iter().any(|r| r.run_id.to_string() == key);
    let mut recent: Vec<RecentDone> = before.recent.iter().filter(|r| now.saturating_sub(r.at) <= DONE_SHOWN_MS && !shown(&r.key)).cloned().collect();
    let mut add = |done: RecentDone| {
        recent.retain(|r| r.key != done.key);
        recent.push(done);
    };
    for pr in &before.prs {
        if shown(&pr.url) || !known.forges.contains(&pr.forge) {
            continue;
        }
        let why = match known.all_prs.iter().find(|p| p.url == pr.url).map(|p| p.my_review) {
            None => "merged or closed",
            Some(Some(ReviewMark::Approved)) => "you approved",
            Some(Some(ReviewMark::Commented)) => "you commented",
            Some(Some(ReviewMark::ChangesRequested)) => "you asked for changes",
            Some(None) => continue,
        };
        add(pr_done(pr, why, now));
    }
    if before.deployments_checked && after.deployments_checked {
        for run in &before.deployments {
            let waiting = |r: &DeploymentRun| r.run_id == run.run_id;
            if !matches!(run.wait, RunWait::Approval { .. }) || after.deployments.iter().any(waiting) || known.all_runs.iter().any(waiting) {
                continue;
            }
            let why = match known.answers.get(&run.run_id) {
                Some(true) => "approved",
                Some(false) => "rejected",
                None => "answered",
            };
            add(run_done(run, why, now));
        }
    }
    recent
}

fn pr_done(pr: &ReviewPr, why: &str, now: u64) -> RecentDone {
    let (kind, line) = if pr.reasons.contains(&Reason::Review) {
        (RecentKind::Review, from(format!("{} #{}", pr.repo, pr.number), &pr.author))
    } else {
        (RecentKind::MyPr, from(format!("{} #{}", pr.repo, pr.number), &pr.pr_reviewers.join(", ")))
    };
    RecentDone { kind, key: pr.url.clone(), title: pr.title.trim().to_string(), line, why: why.into(), at: now }
}

fn run_done(run: &DeploymentRun, why: &str, now: u64) -> RecentDone {
    let title = match &run.wait {
        RunWait::Approval { environments } if !environments.is_empty() => {
            format!("{} to {}", run.title, environments.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join(", "))
        }
        _ => run.title.clone(),
    };
    RecentDone { kind: RecentKind::Deployment, key: run.run_id.to_string(), title, line: from(format!("{} · {}", run.repo, run.branch), &run.actor), why: why.into(), at: now }
}

/// `line`, then " · from <who>" when there is someone to name.
fn from(line: String, who: &str) -> String {
    match who.trim() {
        "" => line,
        who => format!("{line} · from {who}"),
    }
}

/// What became of an op sent to the main: its answer, or none yet (the
/// connection is down or dropped, or the answer was late) and it waits.
/// Short-lived, one at a time: its size does not matter.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Delivery {
    Answered(Result<ActionItem, String>),
    Queued,
}

/// The errors after which the main may or may not have the op, or did not
/// apply it because it could not read or save its list: it is sent again,
/// and its id keeps the main from applying it twice.
fn undelivered(e: &str) -> bool {
    e == NOT_CONNECTED || e == LOST || e == TIMED_OUT || e.starts_with(CANNOT_READ) || e.starts_with(CANNOT_SAVE)
}

/// Sends `op` up through `ask` (the client's lane) and reads the answer.
pub(crate) fn deliver(op: &Op, ask: impl FnOnce(Request) -> Result<Option<Value>, String>) -> Delivery {
    match ask(Request::Action(op.clone())) {
        Ok(Some(v)) => Delivery::Answered(serde_json::from_value(v).map_err(|e| format!("The main Maya's answer is not an action item: {e}"))),
        Ok(None) => Delivery::Answered(Err("The main Maya sent no action item.".into())),
        Err(e) if undelivered(&e) => Delivery::Queued,
        Err(e) => Delivery::Answered(Err(e)),
    }
}

/// Runs the claimed ops in order: `resolve` fills in where each came
/// from, `handle` applies it or sends it up. An answered op gets its
/// result file beside it; one that has to wait goes back to its folder,
/// and every op after it with it, so they still go up in order; the ids
/// put back are returned.
fn run_claimed(claimed: Vec<Claimed>, mut resolve: impl FnMut(&mut Op), mut handle: impl FnMut(&Op) -> Delivery) -> Vec<String> {
    let mut waiting = Vec::new();
    let mut queue = claimed.into_iter();
    while let Some(mut c) = queue.next() {
        resolve(&mut c.op);
        match handle(&c.op) {
            Delivery::Answered(result) => inbox::finish(c.path.parent().unwrap_or(Path::new(".")), &c, &result),
            Delivery::Queued => {
                inbox::put_back(&c);
                waiting.push(c.op.id.clone());
                for rest in queue.by_ref() {
                    inbox::put_back(&rest);
                    waiting.push(rest.op.id.clone());
                }
            }
        }
    }
    waiting
}

/// An op from the agents' inbox: any process of the user's may write
/// there, so what it says of its author and its source is not taken; it
/// is an agent's, its source named from its `origin` (`resolve`) when it
/// has one, else none.
fn from_an_agent(mut c: Claimed) -> Claimed {
    c.op.by = CreatedBy::Agent { harness: Harness::Other, label: None };
    if let OpKind::Add { source, .. } = &mut c.op.kind {
        *source = None;
    }
    c
}

/// Turns an agent's `origin` into the item's source and its author, from
/// this machine's cards, over whatever source the op named.
fn resolve(op: &mut Op, machine: &str, cards: &[Card]) {
    let Some(from) = op.origin.take() else { return };
    let (source, by) = origin::source_for(&from, machine, cards);
    op.by = by;
    if let OpKind::Add { source: s, .. } = &mut op.kind {
        *s = Some(source);
    }
}

/// This Maya's name, as its main and the items' sources know it.
pub(crate) fn this_name(state: &AppState) -> String {
    let name = state.store.lock().unwrap().config.network.name.clone();
    maya_core::net::client::display_name(&name, &maya_core::net::local_hostname())
}

fn role_of(state: &AppState) -> NetworkRole {
    state.store.lock().unwrap().config.network.role
}

/// The agents' inbox and the app's own outbox.
fn queue_dirs(state: &AppState) -> (PathBuf, PathBuf) {
    let store = state.store.lock().unwrap();
    (inbox::dir(store.claude_dir()), inbox::outbox_dir(store.claude_dir()))
}

static REFRESH: Mutex<()> = Mutex::new(());

/// Builds the view, tells the page (`"work"`), hands the snapshot to the
/// server on a main (it goes to each Maya that asked, when it changed) and
/// announces the agents' new items.
pub fn refresh(app: &AppHandle) -> WorkView {
    let serial = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
    let state = app.state::<AppState>();
    let reviews = state.reviews.lock().unwrap().clone();
    let deployments = state.deployments.lock().unwrap().clone();
    let (role, forges) = {
        let store = state.store.lock().unwrap();
        let forges = store.config.git_connections().into_iter().filter(|c| c.enabled).map(|c| c.provider).collect::<Vec<_>>();
        (store.config.network.role, forges)
    };
    // Fresh lists only: a forge that failed, or that has not answered yet, keeps its rows.
    let forges = if reviews.fetched_at.is_some() { forges.into_iter().filter(|f| !reviews.errors.iter().any(|e| e.forge == *f)).collect() } else { vec![] };
    let inputs = Inputs { reviews, deployments, forges };
    let (mut view, fresh) = state.work.lock().unwrap().view(role, &inputs, now_ms());
    view.machine = this_name(&state);
    let _ = app.emit("work", &view);
    if role != NetworkRole::Assistant {
        let server = state.network.lock().unwrap().server.clone();
        if let Some(s) = server {
            s.work(view.snapshot.clone());
        }
    }
    drop(serial);
    announce(app, &fresh);
    view
}

/// A banner, and a spoken line when voice is on, for the items agents
/// added (one for each, or one for several that came at once), under the
/// rules a session's banner follows.
fn announce(app: &AppHandle, fresh: &[ActionItem]) {
    let Some(added) = action::added(fresh) else { return };
    let Some(a) = crate::quiet_rules(app, |c| c.notify_on_awaiting, "action item announcements") else { return };
    log::line("work", added.headline());
    let (project, body) = match added {
        Added::One(item) => (item.source.as_ref().and_then(|s| Path::new(&s.dir).file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), item.title.clone()),
        Added::Several(_) => (String::new(), String::new()),
    };
    notify::banner(&added.headline(), &project, &body, a.banner_sound, notify::BannerClick::MyWork);
    if a.speak {
        a.say(added.spoken());
    }
}

/// The items on this Maya's copy of the list that have come due and not
/// fired yet: a banner on every Maya, a spoken line on the main. The work
/// lock is held only to pick them; the file is saved, then the banner and
/// the speech run with no lock held.
fn fire_reminders(app: &AppHandle, now: u64) {
    let state = app.state::<AppState>();
    let role = role_of(&state);
    let (fire, fired, path) = {
        let mut w = state.work.lock().unwrap();
        let Some(items) = w.reminder_items(role) else { return };
        let before = w.fired.clone();
        let fire = reminder::to_fire(&items, &mut w.fired, now);
        if w.fired == before {
            return;
        }
        (fire, w.fired.clone(), w.fired_path.clone())
    };
    if let Err(e) = fired.save(&path) {
        log::line("work", format!("could not save the reminders already fired: {e}"));
    }
    if fire.is_empty() {
        return;
    }
    let lines = reminder::lines(&fire);
    log::line("work", format!("reminder: {}", lines.body));
    let a = crate::reminder_rules(app);
    notify::banner(&lines.title, "", &lines.body, a.banner_sound, notify::BannerClick::MyWork);
    if a.speak {
        a.say(lines.spoken);
    }
    // The row moves up now, with no new snapshot.
    refresh(app);
}

/// The action items still open, for Maya's brain.
pub fn open_items(app: &AppHandle) -> Vec<ActionItem> {
    let state = app.state::<AppState>();
    let role = role_of(&state);
    let items = state.work.lock().unwrap().open_items(role);
    items
}

/// Whether this Maya is an assistant: its open items are the main's.
pub fn is_assistant(app: &AppHandle) -> bool {
    role_of(&app.state::<AppState>()) == NetworkRole::Assistant
}

/// The op for a validated `todo_add` of hers: the card she named (the
/// action carries its folder, harness and id) becomes the source.
fn maya_add_op(action: &Value, this: &str) -> Op {
    let text = |k: &str| action[k].as_str().filter(|t| !t.is_empty()).map(str::to_string);
    let source = text("session").map(|session| Source {
        machine: text("machine").unwrap_or_else(|| this.to_string()),
        dir: text("dir").unwrap_or_default(),
        harness: serde_json::from_value(action["harness"].clone()).unwrap_or(Harness::Other),
        session: Some(session),
        label: text("name"),
    });
    Op { id: new_id(), at: now_ms(), by: CreatedBy::Maya, kind: OpKind::Add { title: text("title").unwrap_or_default(), detail: text("detail"), link: text("link"), source, title_by: None, due: action["due"].as_u64() }, origin: None }
}

/// Runs her validated `todo_add`; what she says after.
pub fn maya_add(app: &AppHandle, action: &Value) -> Result<String, String> {
    let op = maya_add_op(action, &this_name(&app.state::<AppState>()));
    let OpKind::Add { title, detail, link, .. } = &op.kind else { unreachable!("maya_add_op adds") };
    action::validate(title, detail.as_deref(), link.as_deref())?;
    Ok(match submit(app, op)? {
        Some(_) => "Added to your list.".into(),
        None => "Queued: it goes on your list when the main Maya is back.".into(),
    })
}

/// Runs her validated `todo_done`.
pub fn maya_done(app: &AppHandle, action: &Value) -> Result<String, String> {
    let id = action["id"].as_str().unwrap_or("").to_string();
    let op = Op { id: new_id(), at: now_ms(), by: CreatedBy::Maya, kind: OpKind::Close { item: id, how: CloseHow::Done }, origin: None };
    Ok(match submit(app, op)? {
        Some(_) => "Ticked off.".into(),
        None => "Queued: it is ticked off when the main Maya is back.".into(),
    })
}

/// Applies `op` to this Maya's own list (a main or a standalone one).
fn apply_here(app: &AppHandle, op: &Op) -> Result<ActionItem, String> {
    let result = app.state::<AppState>().work.lock().unwrap().apply(op, now_ms());
    if result.is_ok() {
        refresh(app);
    }
    result
}

/// Sends `op` to the main (an assistant), once it said it keeps My Work.
fn send_up(app: &AppHandle, op: &Op) -> Delivery {
    let state = app.state::<AppState>();
    if !state.work.lock().unwrap().main_work {
        return Delivery::Queued;
    }
    let lane = state.lane.clone();
    deliver(op, |request| lane.request(None, request, ROUTE_TIMEOUT))
}

/// Makes a change: on a main or a standalone Maya here (`Some(item)`); on
/// an assistant at its main, `Some(item)` once it answered, `None` when the
/// op waits in the inbox for the main to come back.
pub fn submit(app: &AppHandle, op: Op) -> Result<Option<ActionItem>, String> {
    let state = app.state::<AppState>();
    if role_of(&state) != NetworkRole::Assistant {
        return apply_here(app, &op).map(Some);
    }
    let (_, outbox) = queue_dirs(&state);
    // Behind the ops already waiting, so it cannot overtake them.
    let delivery = if queue_busy(&outbox) { Delivery::Queued } else { send_up(app, &op) };
    match delivery {
        Delivery::Answered(result) => result.map(Some),
        Delivery::Queued => {
            // Known before it is on disk, so the poll never finds it unknown.
            state.work.lock().unwrap().own_ops.insert(op.id.clone(), op.clone());
            if let Err(e) = inbox::write_op(&outbox, &op) {
                state.work.lock().unwrap().own_ops.remove(&op.id);
                return Err(e);
            }
            log::line("work", "the main is away: the change waits in the outbox");
            Ok(None)
        }
    }
}

/// A request from another Maya: an assistant's change to the list, held
/// to the inbox's checks. An assistant keeps no list of its own to change.
pub(crate) fn serve_action(app: &AppHandle, op: Op) -> Result<Option<Value>, String> {
    if role_of(&app.state::<AppState>()) == NetworkRole::Assistant {
        return Err("This Maya is not the main.".into());
    }
    inbox::check(&op)?;
    let item = apply_here(app, &op)?;
    serde_json::to_value(item).map(Some).map_err(|e| e.to_string())
}

/// Remembers this Maya's answer to a run, for the line it leaves in `recent`.
pub(crate) fn answered(app: &AppHandle, run_id: u64, approve: bool) {
    app.state::<AppState>().work.lock().unwrap().answers.insert(run_id, approve);
}

/// The main said at `welcome` whether it keeps My Work.
pub(crate) fn main_caps(app: &AppHandle, keeps_work: bool) {
    // A late word from a main this Maya no longer follows changes nothing.
    if role_of(&app.state::<AppState>()) != NetworkRole::Assistant {
        return;
    }
    {
        let state = app.state::<AppState>();
        let mut w = state.work.lock().unwrap();
        w.main_work = keeps_work;
        w.main_too_old = !keeps_work;
    }
    if !keeps_work {
        log::line("work", "the main Maya keeps no My Work: changes wait here");
    }
    refresh(app);
}

/// What the main said at `welcome` about mirroring: `Some(true)` lets
/// this assistant answer deployments through it.
pub(crate) fn mirror_offer(app: &AppHandle, offered: Option<bool>) {
    if role_of(&app.state::<AppState>()) != NetworkRole::Assistant {
        return;
    }
    app.state::<AppState>().work.lock().unwrap().may_mirror = offered == Some(true);
    refresh(app);
}

/// The connection to the main is down: changes wait in the inbox, and
/// the page is told (no deployment answers, the last list's notice).
pub(crate) fn link_lost(app: &AppHandle) {
    {
        let state = app.state::<AppState>();
        let mut w = state.work.lock().unwrap();
        w.main_work = false;
        w.may_mirror = false;
        w.link_down = true;
    }
    refresh(app);
}

/// A new link to a main: what the old one said is forgotten.
pub(crate) fn link_reset(app: &AppHandle) {
    {
        let state = app.state::<AppState>();
        let mut w = state.work.lock().unwrap();
        w.main_work = false;
        w.main_too_old = false;
        w.may_mirror = false;
        w.from_main = None;
        w.link_down = false;
    }
    refresh(app);
}

/// The main's `Down::Work`. A late one from a main this Maya no longer
/// follows (it was promoted, or left the group) is dropped: it must not
/// overwrite the list this Maya now keeps.
pub(crate) fn from_main(app: &AppHandle, snap: WorkSnapshot) {
    if role_of(&app.state::<AppState>()) != NetworkRole::Assistant {
        return;
    }
    app.state::<AppState>().work.lock().unwrap().mirror(snap);
    refresh(app);
}

/// The queues' thread: every second the app's own ops, then the agents',
/// are applied here or sent to the main; once an hour old results are
/// tidied and closed items forgotten.
pub(crate) fn poll(app: &AppHandle) {
    let mut tidied: Option<Instant> = None;
    loop {
        tick(app, &mut tidied);
        std::thread::sleep(POLL);
    }
}

fn tick(app: &AppHandle, tidied: &mut Option<Instant>) {
    let state = app.state::<AppState>();
    let ((dir, outbox), role) = (queue_dirs(&state), role_of(&state));
    let now = now_ms();
    state.work.lock().unwrap().retry_load(now);
    if tidied.is_none_or(|t| t.elapsed() >= TIDY_EVERY) {
        *tidied = Some(Instant::now());
        inbox::tidy(&dir, SystemTime::now());
        inbox::tidy(&outbox, SystemTime::now());
        if role != NetworkRole::Assistant {
            state.work.lock().unwrap().purge(now);
        }
        refresh(app);
    }
    // Before the readiness gate: an assistant whose link is down still fires.
    fire_reminders(app, now);
    let ready = {
        let w = state.work.lock().unwrap();
        if role == NetworkRole::Assistant { w.main_work } else { w.unreadable.is_none() }
    };
    if !ready {
        return;
    }
    // Asked after the outbox is claimed: an op is known before it is written.
    // Each outbox op checked, and which of them were Maya's own as written.
    let checked = std::cell::RefCell::new(Vec::<(String, bool)>::new());
    let claimed = claim_queues(&outbox, &dir, |op| {
        let own = state.work.lock().unwrap().own_ops.get(&op.id) == Some(op);
        checked.borrow_mut().push((op.id.clone(), own));
        own
    });
    if claimed.is_empty() {
        return;
    }
    let machine = this_name(&state);
    let cards = if claimed.iter().any(|c| c.op.origin.is_some()) { crate::local_cards(&state.store) } else { vec![] };
    let waiting = run_claimed(
        claimed,
        |op| resolve(op, &machine, &cards),
        |op| match role {
            NetworkRole::Assistant => send_up(app, op),
            _ => Delivery::Answered(apply_here(app, op)),
        },
    );
    // Trusted once: only an own op put back to wait stays known.
    let mut w = state.work.lock().unwrap();
    for (id, own) in checked.into_inner() {
        if !(own && waiting.contains(&id)) {
            w.own_ops.remove(&id);
        }
    }
}

/// The app's own ops (the page's while the main was away, a hand-over),
/// then the agents', each queue oldest first. An op in the outbox this
/// process did not write, or not as it is now (`is_own` says not, as after
/// a restart), is taken as an agent's, like the inbox's.
fn claim_queues(outbox: &Path, inbox_dir: &Path, is_own: impl Fn(&Op) -> bool) -> Vec<Claimed> {
    let mut claimed: Vec<Claimed> = inbox::claim(outbox).into_iter().map(|c| if is_own(&c.op) { c } else { from_an_agent(c) }).collect();
    claimed.extend(inbox::claim(inbox_dir).into_iter().map(from_an_agent));
    claimed
}

fn by_you(kind: OpKind) -> Op {
    Op { id: new_id(), at: now_ms(), by: CreatedBy::You, kind, origin: None }
}

/// A blank box is no value.
fn given(v: Option<String>) -> Option<String> {
    v.filter(|s| !s.trim().is_empty())
}

#[tauri::command(async)]
pub(crate) fn work_state(app: AppHandle) -> WorkView {
    refresh(&app)
}

/// A folder picked in the add row (a name in the projects directory) as
/// the absolute path an agent's item carries, so `Source.dir` is always one.
fn add_dir(store: &maya_core::store::Store, dir: Option<String>) -> Result<Option<String>, String> {
    given(dir).map(|d| maya_core::actions::project_path(store, &d).map(|p| p.to_string_lossy().into_owned())).transpose()
}

/// Adds an item the user typed; with `dir`, a folder of this machine's projects directory.
#[tauri::command(async)]
pub(crate) fn work_add(app: AppHandle, title: String, detail: Option<String>, link: Option<String>, dir: Option<String>) -> Result<Option<ActionItem>, String> {
    let (detail, link) = (given(detail), given(link));
    action::validate(&title, detail.as_deref(), link.as_deref())?;
    let state = app.state::<AppState>();
    let dir = add_dir(&state.store.lock().unwrap(), dir)?;
    let source = dir.map(|dir| Source { machine: this_name(&state), dir, harness: Harness::Other, session: None, label: None });
    submit(&app, by_you(OpKind::Add { title, detail, link, source, title_by: None, due: None }))
}

/// Saves the Edit form: every field as it stands, a blank one cleared.
#[tauri::command(async)]
pub(crate) fn work_edit(app: AppHandle, id: String, title: String, detail: Option<String>, link: Option<String>, due: Option<u64>) -> Result<Option<ActionItem>, String> {
    let (detail, link) = (given(detail), given(link));
    action::validate(&title, detail.as_deref(), link.as_deref())?;
    submit(&app, by_you(OpKind::Edit { item: id, title: Some(title), detail: Some(detail), link: Some(link), due: Some(due) }))
}

/// Moves an item's due time (Snooze): an Edit with only `due` set.
#[tauri::command(async)]
pub(crate) fn work_due(app: AppHandle, id: String, due: u64) -> Result<Option<ActionItem>, String> {
    submit(&app, by_you(OpKind::Edit { item: id, title: None, detail: None, link: None, due: Some(Some(due)) }))
}

/// Ticks an item off (`"done"`) or deletes it (`"deleted"`).
#[tauri::command(async)]
pub(crate) fn work_close(app: AppHandle, id: String, how: CloseHow) -> Result<Option<ActionItem>, String> {
    submit(&app, by_you(OpKind::Close { item: id, how }))
}

#[tauri::command(async)]
pub(crate) fn work_reopen(app: AppHandle, id: String) -> Result<Option<ActionItem>, String> {
    submit(&app, by_you(OpKind::Reopen { item: id }))
}

/// The running session Maya's brain says holds a to-do.
#[derive(Serialize)]
pub(crate) struct Picked {
    session: String,
    why: String,
}

/// Maya's brain picks, from `candidates`, the running session already working
/// on `task`; None when none fits or the brain gave no answer.
#[tauri::command(async)]
pub(crate) fn pick_session(app: AppHandle, task: String, candidates: Vec<Candidate>) -> Option<Picked> {
    if candidates.is_empty() {
        return None;
    }
    let state = app.state::<AppState>();
    let (pick, model, maya_dir) = {
        let store = state.store.lock().unwrap();
        let c = &store.config;
        (c.brain_pick(), c.brain_model().map(String::from), store.claude_dir().join("maya"))
    };
    let (brain, program) = (pick.agent, pick.program());
    // The one-shot runs in Maya's data folder, where no project's settings load and no board reads.
    let answer = program
        .ok()
        .and_then(|program| launch::oneshot_text(brain, &program, model.as_deref(), &session_pick::pick_prompt(&task, &candidates), &maya_dir, launch::CLASSIFIER_TIMEOUT))
        .and_then(|reply| session_pick::parse_pick(&reply, &candidates));
    if answer.is_none() {
        log::line("app", "my work: Maya picked no running session for a to-do");
    }
    answer.map(|(session, why)| Picked { session, why })
}

/// Approve or Reject on a To do deployment row: here on a main, else at the main.
#[tauri::command(async)]
pub(crate) fn work_deployment(app: AppHandle, repo: String, run_id: u64, environment_ids: Vec<u64>, approve: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    if role_of(&state) != NetworkRole::Assistant {
        return crate::review_deployment_cmd(&app, &repo, run_id, &environment_ids, approve);
    }
    let (ready, too_old, may_mirror) = {
        let w = state.work.lock().unwrap();
        (w.main_work, w.main_too_old, w.may_mirror)
    };
    if !ready {
        return Err(if too_old { TOO_OLD } else { NOT_CONNECTED }.into());
    }
    if !may_mirror {
        return Err(ON_THE_MAIN.into());
    }
    let lane = state.lane.clone();
    lane.request(None, Request::Deployment { run_id, repo, environment_ids, approve }, ROUTE_TIMEOUT).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use maya_core::config::GitProvider;
    use maya_core::deployments::{DeploymentRun, Environment, RunWait};
    use maya_core::net::client::LOST;
    use maya_core::reviews::{Reason, ReviewMark, ReviewPr};
    use maya_core::work::action::{CreatedBy, Op, OpKind, RecentDone, RecentKind, WorkFile};
    use maya_core::work::{inbox, WorkSnapshot};
    use std::collections::HashMap;

    fn pr(number: u64, reasons: Vec<Reason>, mine: Option<ReviewMark>, theirs: Option<ReviewMark>) -> ReviewPr {
        ReviewPr { number, forge: GitProvider::Github, repo: "acme/web".into(), title: format!("PR {number}"), author: "omar".into(), url: format!("https://github.com/acme/web/pull/{number}"), is_draft: false, updated_at: "2026-11-30T10:00:00Z".into(), reasons, my_review: mine, pr_review: theirs, pr_reviewers: vec![], reviewers: vec![], copilot: None, behind_by: None, base_ref: "main".into(), head_oid: "abc".into(), ssh_url: None, https_url: None }
    }

    fn run(run_id: u64) -> DeploymentRun {
        DeploymentRun { repo: "acme/billing-api".into(), run_id, run_number: 7, workflow: "Deploy".into(), branch: "main".into(), sha: "abc".into(), title: "fix: rotate".into(), actor: "jane".into(), url: format!("https://github.com/acme/billing-api/actions/runs/{run_id}"), since: "2026-11-30T10:00:00Z".into(), wait: RunWait::Approval { environments: vec![Environment { id: 11, name: "production".into() }] } }
    }

    #[test]
    fn pr_done_names_who_it_is_from() {
        let mut review = pr(12, vec![Reason::Review], None, None);
        review.author = "alice".into();
        assert_eq!(pr_done(&review, "you approved", 1).line, "acme/web #12 · from alice");
        let mut mine = pr(3, vec![Reason::Assigned], None, Some(ReviewMark::Approved));
        mine.pr_reviewers = vec!["bob".into(), "carol".into()];
        assert_eq!(pr_done(&mine, "merged", 1).line, "acme/web #3 · from bob, carol");
        mine.pr_reviewers = vec![];
        assert_eq!(pr_done(&mine, "merged", 1).line, "acme/web #3");
    }

    #[test]
    fn run_done_names_who_started_it() {
        let mut r = run(9);
        r.repo = "acme/web".into();
        r.actor = "dave".into();
        assert_eq!(run_done(&r, "approved", 1).line, "acme/web · main · from dave");
        r.actor = " ".into();
        assert_eq!(run_done(&r, "approved", 1).line, "acme/web · main");
    }

    fn numbers(prs: &[ReviewPr]) -> Vec<u64> {
        prs.iter().map(|p| p.number).collect()
    }

    #[test]
    fn a_picked_folder_becomes_its_absolute_path() {
        let t = tempfile::tempdir().unwrap();
        let projects = t.path().join("projects");
        std::fs::create_dir_all(projects.join("maya")).unwrap();
        let mut store = maya_core::store::Store::new(t.path().join("claude"));
        store.config.projects_dir = Some(projects.to_string_lossy().into_owned());
        assert_eq!(add_dir(&store, Some("maya".into())).unwrap(), Some(projects.join("maya").to_string_lossy().into_owned()));
        assert_eq!(add_dir(&store, None).unwrap(), None);
        assert_eq!(add_dir(&store, Some("  ".into())).unwrap(), None);
        assert!(add_dir(&store, Some("not-there".into())).is_err());
        assert!(add_dir(&store, Some("../etc".into())).is_err());
    }

    #[test]
    fn filter_prs_keeps_the_two_kinds() {
        let prs = vec![
            pr(1, vec![Reason::Review], None, None),
            pr(2, vec![Reason::Review], Some(ReviewMark::Approved), None),
            pr(3, vec![Reason::Assigned], None, Some(ReviewMark::Approved)),
            pr(4, vec![Reason::Assigned], None, Some(ReviewMark::ChangesRequested)),
            pr(5, vec![Reason::Assigned], None, Some(ReviewMark::Commented)),
        ];
        assert_eq!(numbers(&filter_prs(&prs)), [1, 3, 4]);
    }

    #[test]
    fn a_pr_both_assigned_and_requested_is_one_review_row() {
        let both = pr(7, vec![Reason::Assigned, Reason::Review], None, Some(ReviewMark::Approved));
        let rows = filter_prs(std::slice::from_ref(&both));
        assert_eq!(numbers(&rows), [7]);
        assert_eq!(rows[0].reasons, [Reason::Review], "the Review row while unreviewed");
        // The same PR listed twice, the assigned copy first: still one row, the Review one.
        let assigned = pr(7, vec![Reason::Assigned], None, Some(ReviewMark::Approved));
        let requested = pr(7, vec![Reason::Review], None, None);
        let rows = filter_prs(&[assigned, requested]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].reasons, [Reason::Review]);
        // Once reviewed, the same PR is the Your PR row.
        let reviewed = pr(7, vec![Reason::Assigned, Reason::Review], Some(ReviewMark::Commented), Some(ReviewMark::Approved));
        assert_eq!(filter_prs(&[reviewed])[0].reasons, [Reason::Assigned]);
    }

    fn snap(prs: Vec<ReviewPr>, runs: Vec<DeploymentRun>, recent: Vec<RecentDone>) -> WorkSnapshot {
        WorkSnapshot { prs, deployments: runs, recent, deployments_checked: true, ..Default::default() }
    }

    #[test]
    fn diff_recent_records_what_left() {
        let review = pr(1, vec![Reason::Review], None, None);
        let merged = pr(2, vec![Reason::Assigned], None, Some(ReviewMark::Approved));
        let back = RecentDone { kind: RecentKind::Review, key: "https://github.com/acme/web/pull/3".into(), title: "PR 3".into(), line: "acme/web #3 · omar".into(), why: "you commented".into(), at: 500 };
        let before = snap(vec![review.clone(), merged], vec![run(99), run(100)], vec![back]);
        // PR 3 is asking again; 1 was approved, 2 merged; run 99 answered here, 100 elsewhere.
        let again = pr(3, vec![Reason::Review], None, None);
        let after = snap(vec![again.clone()], vec![], vec![]);
        let approved = pr(1, vec![Reason::Review], Some(ReviewMark::Approved), None);
        let all_prs = vec![approved, again];
        let answers = HashMap::from([(99, true)]);
        let known = Known { all_prs: &all_prs, forges: &[GitProvider::Github], all_runs: &[], answers: &answers };
        let recent = diff_recent(&before, &after, &known, 1_000);
        let got: Vec<(&str, &str, RecentKind)> = recent.iter().map(|r| (r.key.as_str(), r.why.as_str(), r.kind)).collect();
        assert_eq!(
            got,
            [
                ("https://github.com/acme/web/pull/1", "you approved", RecentKind::Review),
                ("https://github.com/acme/web/pull/2", "merged or closed", RecentKind::MyPr),
                ("99", "approved", RecentKind::Deployment),
                ("100", "answered", RecentKind::Deployment),
            ]
        );
        assert!(recent.iter().all(|r| r.at == 1_000));
        assert_eq!((recent[0].title.as_str(), recent[0].line.as_str()), ("PR 1", "acme/web #1 · from omar"));
        assert_eq!((recent[2].title.as_str(), recent[2].line.as_str()), ("fix: rotate to production", "acme/billing-api · main · from jane"));
    }

    #[test]
    fn diff_recent_leaves_out_what_it_cannot_tell() {
        let review = pr(1, vec![Reason::Review], None, None);
        let before = snap(vec![review.clone()], vec![run(99)], vec![]);
        let after = snap(vec![], vec![], vec![]);
        let none = HashMap::new();
        // GitHub's check failed or is off: the PR did not leave.
        let known = Known { all_prs: &[], forges: &[], all_runs: &[], answers: &none };
        assert!(diff_recent(&before, &WorkSnapshot { deployments_checked: false, ..after.clone() }, &known, 1).is_empty());
        // A dismissed run is still waiting; a PR still listed and unreviewed left for another reason.
        let still = vec![review];
        let dismissed = vec![run(99)];
        let known = Known { all_prs: &still, forges: &[GitProvider::Github], all_runs: &dismissed, answers: &none };
        assert!(diff_recent(&before, &after, &known, 1).is_empty());
    }

    /// A main's side of the lane: applies what arrives to `main`, then
    /// answers, or loses the answer when `lose` is set.
    fn main_lane<'a>(main: &'a mut WorkFile, lose: bool) -> impl FnOnce(maya_core::net::protocol::Request) -> Result<Option<serde_json::Value>, String> + 'a {
        move |request| {
            let maya_core::net::protocol::Request::Action(op) = request else { panic!("an action goes up") };
            let item = maya_core::work::action::apply(main, &op, 5_000)?;
            if lose {
                return Err(LOST.into());
            }
            Ok(Some(serde_json::to_value(item).unwrap()))
        }
    }

    #[test]
    fn queued_ops_go_up_once() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path();
        let op = Op { id: "op-1".into(), at: 1, by: CreatedBy::Agent { harness: maya_core::model::Harness::Other, label: None }, kind: OpKind::Add { title: "Rotate the Coral token".into(), detail: None, link: None, source: None, title_by: None, due: None }, origin: None };
        inbox::write_op(dir, &op).unwrap();
        let mut main = WorkFile::default();

        // The first send reaches the main, but its answer is lost: the op waits again.
        let claimed = inbox::claim(dir);
        {
            let mut lane = Some(main_lane(&mut main, true));
            run_claimed(claimed, |_| {}, |op| deliver(op, lane.take().unwrap()));
        }
        assert!(dir.join("op-1.json").exists(), "back in the queue");
        assert_eq!(inbox::read_result(dir, "op-1"), None);

        // Sent again on reconnect, with the same id: the main applies it once.
        let claimed = inbox::claim(dir);
        assert_eq!(claimed[0].op.id, "op-1");
        {
            let mut lane = Some(main_lane(&mut main, false));
            run_claimed(claimed, |_| {}, |op| deliver(op, lane.take().unwrap()));
        }
        assert_eq!(main.items.len(), 1);
        assert_eq!(main.applied, ["op-1"]);
        assert!(matches!(inbox::read_result(dir, "op-1"), Some(Ok(item)) if item.id == "op-1"));
        assert!(!dir.join("op-1.json").exists() && !dir.join("op-1.claimed").exists());
    }

    #[test]
    fn a_lost_op_holds_back_the_ones_after_it() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path();
        let add = |id: &str| Op { id: id.into(), at: 1, by: CreatedBy::You, kind: OpKind::Add { title: id.into(), detail: None, link: None, source: None, title_by: None, due: None }, origin: None };
        inbox::write_op(dir, &add("a")).unwrap();
        let now = std::time::SystemTime::now();
        std::fs::OpenOptions::new().write(true).open(dir.join("a.json")).unwrap().set_modified(now - std::time::Duration::from_secs(5)).unwrap();
        inbox::write_op(dir, &add("b")).unwrap();
        let mut asked = vec![];
        run_claimed(inbox::claim(dir), |_| {}, |op| {
            asked.push(op.id.clone());
            Delivery::Queued
        });
        assert_eq!(asked, ["a"], "b is not sent past a");
        assert!(dir.join("a.json").exists() && dir.join("b.json").exists());
    }

    #[test]
    fn an_answer_from_the_main_is_final_and_a_lost_link_or_its_unreadable_list_queues() {
        let op = Op { id: "x".into(), at: 1, by: CreatedBy::You, kind: OpKind::Reopen { item: "nope".into() }, origin: None };
        assert!(matches!(deliver(&op, |_| Err("no such action item".into())), Delivery::Answered(Err(e)) if e == "no such action item"));
        for e in [maya_core::net::client::NOT_CONNECTED, LOST, maya_core::net::client::TIMED_OUT, "Maya cannot read her action items: denied", "Could not save the action items: disk full"] {
            assert!(matches!(deliver(&op, |_| Err(e.into())), Delivery::Queued), "{e}");
        }
    }

    #[test]
    fn an_agents_origin_becomes_its_source() {
        let card = maya_core::model::Card {
            session_id: "s-42".into(), pid: 42, name: "coral-sync".into(), cwd: "/work/coral".into(), state: maya_core::model::State::Working, state_since: 0, snippet: String::new(),
            awaiting: None, has_inbox: true, harness: maya_core::model::Harness::ClaudeCode, pr: None, context: None, machine: None,
            machine_address: None, machine_platform: None, terminal: None, stale: false, model: None, branch: None, brain: false, native: false, shell: false, usage: None, limits: None, status_line: None, live: false, transcript_size: None, config_dir: None,
        };
        let mut op = Op { id: "a".into(), at: 1, by: CreatedBy::Agent { harness: maya_core::model::Harness::Other, label: None }, kind: OpKind::Add { title: "T".into(), detail: None, link: None, source: None, title_by: None, due: None }, origin: Some(maya_core::work::action::Origin { pid: 42, cwd: "/work/coral".into() }) };
        resolve(&mut op, "desk", &[card]);
        assert_eq!(op.by, CreatedBy::Agent { harness: maya_core::model::Harness::ClaudeCode, label: Some("coral-sync".into()) });
        let OpKind::Add { source: Some(s), .. } = &op.kind else { panic!("a source") };
        assert_eq!((s.machine.as_str(), s.session.as_deref()), ("desk", Some("s-42")));
        assert_eq!(op.origin, None);
    }

    #[test]
    fn the_view_is_camel_case_with_its_role() {
        let view = WorkView { snapshot: WorkSnapshot::default(), main_too_old: true, role: Role::Assistant, can_answer_deployments: false, notice: None, machine: "Mac".into() };
        let v = serde_json::to_value(&view).unwrap();
        assert_eq!(v["mainTooOld"], true);
        assert_eq!(v["machine"], "Mac");
        assert_eq!(v["canAnswerDeployments"], false);
        assert_eq!(v["role"], "assistant");
        assert!(v["snapshot"]["deploymentsChecked"].is_boolean());
        assert_eq!(serde_json::to_value(Role::Standalone).unwrap(), "standalone");
        assert_eq!(serde_json::to_value(Role::Main).unwrap(), "main");
    }

    fn service(dir: &std::path::Path) -> WorkService {
        WorkService::load(dir, 1_000)
    }

    #[test]
    fn a_main_announces_an_agents_item_once_and_keeps_what_left() {
        let t = tempfile::tempdir().unwrap();
        let mut w = service(t.path());
        let inputs = |prs: Vec<ReviewPr>| Inputs { reviews: crate::ReviewState { prs, fetched_at: Some(1), ..Default::default() }, deployments: crate::DeploymentState { fetched_at: Some(1), ..Default::default() }, forges: vec![GitProvider::Github] };
        let agent = Op { id: "a1".into(), at: 1, by: CreatedBy::Agent { harness: maya_core::model::Harness::Codex, label: Some("coral".into()) }, kind: OpKind::Add { title: "Answer infosec".into(), detail: None, link: None, source: None, title_by: None, due: None }, origin: None };
        w.apply(&agent, 2_000).unwrap();
        let (view, fresh) = w.view(maya_core::config::NetworkRole::Main, &inputs(vec![pr(1, vec![Reason::Review], None, None)]), 3_000);
        assert_eq!(view.role, Role::Main);
        assert_eq!(fresh.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["a1"]);
        assert!(view.snapshot.deployments_checked);
        let (view, fresh) = w.view(maya_core::config::NetworkRole::Main, &inputs(vec![]), 4_000);
        assert!(fresh.is_empty(), "announced once");
        assert_eq!(view.snapshot.recent.len(), 1, "the PR left");
        // Saved with the file, so a restart keeps it.
        let again = service(t.path());
        assert_eq!(again.file.recent, view.snapshot.recent);
        assert_eq!(again.file.items.len(), 1);
    }

    #[test]
    fn an_assistant_shows_and_keeps_its_mains_list() {
        let t = tempfile::tempdir().unwrap();
        let mut w = service(t.path());
        let item = maya_core::work::action::ActionItem { id: "m1".into(), title: "From the main".into(), detail: None, link: None, source: None, created_by: CreatedBy::You, title_by: CreatedBy::You, created_at: 1, updated_at: 1, closed: None, due: None };
        w.mirror(WorkSnapshot { actions: vec![item.clone()], ..Default::default() });
        let inputs = Inputs { reviews: Default::default(), deployments: Default::default(), forges: vec![] };
        let (view, fresh) = w.view(maya_core::config::NetworkRole::Assistant, &inputs, 2_000);
        assert_eq!((view.role, view.snapshot.actions.clone(), fresh.len()), (Role::Assistant, vec![item.clone()], 0));
        assert_eq!(service(t.path()).file.items, [item], "written for maya-hook's list");
    }

    fn own(id: &str, title: &str, created_at: u64, closed: bool) -> maya_core::work::action::ActionItem {
        maya_core::work::action::ActionItem {
            id: id.into(),
            title: title.into(),
            detail: Some("why".into()),
            link: Some("https://coral.example.com/QLG-1".into()),
            source: Some(maya_core::work::action::Source { machine: "laptop".into(), dir: "/work/coral".into(), harness: maya_core::model::Harness::Codex, session: Some("s1".into()), label: Some("coral".into()) }),
            created_by: CreatedBy::Agent { harness: maya_core::model::Harness::Codex, label: Some("coral".into()) },
            title_by: CreatedBy::Agent { harness: maya_core::model::Harness::Codex, label: Some("coral".into()) },
            created_at,
            updated_at: created_at,
            closed: closed.then(|| maya_core::work::action::Closed { how: maya_core::work::action::CloseHow::Done, by: CreatedBy::You, at: created_at + 1 }),
            due: Some(created_at * 1_000),
        }
    }

    #[test]
    fn a_maya_hands_its_own_open_items_to_its_first_main() {
        let file = WorkFile { items: vec![own("late", "Second", 20, false), own("done", "Ticked", 5, true), own("early", "First", 10, false)], ..WorkFile::default() };
        let ops = handover_ops(&file);
        assert_eq!(ops.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["early", "late"], "open items, oldest first, by their own ids");
        let item = &file.items[2];
        assert_eq!(ops[0], Op { id: "early".into(), at: 10, by: item.created_by.clone(), kind: OpKind::Add { title: "First".into(), detail: item.detail.clone(), link: item.link.clone(), source: item.source.clone(), title_by: None, due: Some(10_000) }, origin: None });
        // The main applies it once, and a repeat finds the same item.
        let mut main = WorkFile::default();
        let first = maya_core::work::action::apply(&mut main, &ops[0], 99).unwrap();
        assert_eq!(maya_core::work::action::apply(&mut main, &ops[0], 100).unwrap(), first);
        assert_eq!((first.id.as_str(), first.created_by.clone(), first.source.clone()), ("early", item.created_by.clone(), item.source.clone()));
        assert_eq!(first.due, Some(10_000), "the due time survives the hand-over");
        // A main's copy is not handed back.
        assert!(handover_ops(&WorkFile { mirrored: true, ..file }).is_empty());
    }

    #[test]
    fn joining_queues_the_own_items_then_takes_the_mains_list() {
        let t = tempfile::tempdir().unwrap();
        let mut w = service(t.path());
        w.apply(&Op { id: "mine".into(), at: 1, by: CreatedBy::You, kind: OpKind::Add { title: "Mine".into(), detail: None, link: None, source: None, title_by: None, due: None }, origin: None }, 1_000).unwrap();
        assert!(!w.file.mirrored);
        let theirs = own("theirs", "From the main", 5, false);
        w.mirror(WorkSnapshot { actions: vec![theirs.clone()], ..Default::default() });
        assert!(inbox::claim(&inbox::dir(t.path())).is_empty(), "not in the agents' inbox");
        let queued = inbox::claim(&inbox::outbox_dir(t.path()));
        assert_eq!(queued.iter().map(|c| c.op.id.as_str()).collect::<Vec<_>>(), ["mine"]);
        assert_eq!(queued[0].op.by, CreatedBy::You, "the app's own op keeps its author");
        assert!(matches!(&queued[0].op.kind, OpKind::Add { title, .. } if title == "Mine"));
        let again = service(t.path());
        assert!(again.file.mirrored);
        assert_eq!(again.file.items, std::slice::from_ref(&theirs));
        // The next list hands nothing over again.
        w.mirror(WorkSnapshot { actions: vec![theirs], ..Default::default() });
        assert!(inbox::claim(&inbox::outbox_dir(t.path())).is_empty());
        // Promoted to main, the copy is its own list again.
        let inputs = Inputs { reviews: Default::default(), deployments: Default::default(), forges: vec![] };
        let (view, _) = w.view(maya_core::config::NetworkRole::Main, &inputs, 2_000);
        assert!(view.can_answer_deployments);
        assert!(!service(t.path()).file.mirrored);
    }

    #[test]
    fn deployments_are_answered_on_an_assistant_only_with_the_mirror_switch() {
        let t = tempfile::tempdir().unwrap();
        let mut w = service(t.path());
        let inputs = Inputs { reviews: Default::default(), deployments: Default::default(), forges: vec![] };
        assert!(!w.view(maya_core::config::NetworkRole::Assistant, &inputs, 1).0.can_answer_deployments);
        w.may_mirror = true;
        assert!(w.view(maya_core::config::NetworkRole::Assistant, &inputs, 1).0.can_answer_deployments);
        assert!(w.view(maya_core::config::NetworkRole::Off, &inputs, 1).0.can_answer_deployments);
    }

    #[test]
    fn a_waiting_or_claimed_op_keeps_a_new_one_behind_it() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("outbox");
        assert!(!queue_busy(&dir), "no outbox yet");
        std::fs::create_dir_all(dir.join("rejected")).unwrap();
        for name in ["old.result", "half.json.tmp"] {
            std::fs::write(dir.join(name), "{}").unwrap();
        }
        std::fs::write(dir.join("rejected").join("bad.json"), "{}").unwrap();
        assert!(!queue_busy(&dir), "results, temp files and rejected ops do not wait");
        std::fs::write(dir.join("a.claimed"), "{}").unwrap();
        assert!(queue_busy(&dir), "being sent");
        std::fs::remove_file(dir.join("a.claimed")).unwrap();
        std::fs::write(dir.join("b.json"), "{}").unwrap();
        assert!(queue_busy(&dir), "waiting");
    }

    #[test]
    fn her_add_takes_the_named_card_as_its_source() {
        let a = serde_json::json!({"kind":"todo_add","title":"Review the diff","link":"https://x.test/1","session":"s1","name":"api-fix","dir":"/w/api","harness":"claude-code"});
        let op = maya_add_op(&a, "Desk");
        assert_eq!(op.by, CreatedBy::Maya);
        let OpKind::Add { title, detail, link, source, .. } = op.kind else { panic!("an add") };
        assert_eq!((title.as_str(), detail, link.as_deref()), ("Review the diff", None, Some("https://x.test/1")));
        let s = source.expect("a source");
        assert_eq!((s.machine.as_str(), s.dir.as_str(), s.harness, s.session.as_deref(), s.label.as_deref()), ("Desk", "/w/api", Harness::ClaudeCode, Some("s1"), Some("api-fix")));
        let far = maya_add_op(&serde_json::json!({"kind":"todo_add","title":"t","session":"s2","machine":"Gnowee","dir":"/w","harness":"codex"}), "Desk");
        let OpKind::Add { source, .. } = far.kind else { panic!() };
        assert_eq!(source.unwrap().machine, "Gnowee");
        let OpKind::Add { source, .. } = maya_add_op(&serde_json::json!({"kind":"todo_add","title":"t"}), "Desk").kind else { panic!() };
        assert_eq!(source, None);
    }

    #[test]
    fn open_items_are_the_mains_list_on_an_assistant_and_oldest_first() {
        let t = tempfile::tempdir().unwrap();
        let mut w = service(t.path());
        let mk = |id: &str, at: u64, closed: bool| ActionItem { id: id.into(), title: id.into(), detail: None, link: None, source: None, created_by: CreatedBy::You, title_by: CreatedBy::You, created_at: at, updated_at: at, closed: closed.then_some(maya_core::work::action::Closed { how: CloseHow::Done, by: CreatedBy::You, at: 9 }), due: None };
        w.file.items = vec![mk("late", 5, false), mk("early", 1, false), mk("gone", 2, true)];
        let ids = |v: Vec<ActionItem>| v.into_iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(w.open_items(NetworkRole::Main)), vec!["early", "late"]);
        assert!(w.open_items(NetworkRole::Assistant).is_empty(), "no list from the main yet");
        w.from_main = Some(WorkSnapshot { actions: vec![mk("theirs", 3, false)], ..Default::default() });
        assert_eq!(ids(w.open_items(NetworkRole::Assistant)), vec!["theirs"]);
    }

    #[test]
    fn reminders_fire_from_an_assistants_last_list_even_when_the_link_is_down() {
        let t = tempfile::tempdir().unwrap();
        let mut w = service(t.path());
        let item = ActionItem { id: "a".into(), title: "a".into(), detail: None, link: None, source: None, created_by: CreatedBy::You, title_by: CreatedBy::You, created_at: 1, updated_at: 1, closed: None, due: Some(5) };
        // An assistant that has no list yet fires nothing and prunes nothing.
        assert_eq!(w.reminder_items(NetworkRole::Assistant), None);
        w.from_main = Some(WorkSnapshot { actions: vec![item.clone()], ..Default::default() });
        w.main_work = false; // link_lost
        assert_eq!(w.reminder_items(NetworkRole::Assistant).map(|v| v.len()), Some(1));
        w.from_main = None;
        w.file.mirrored = true;
        w.file.items = vec![item];
        assert_eq!(w.reminder_items(NetworkRole::Assistant).map(|v| v.len()), Some(1));
        assert_eq!(w.reminder_items(NetworkRole::Main).map(|v| v.len()), Some(1));
        w.unreadable = Some("bad".into());
        assert_eq!(w.reminder_items(NetworkRole::Main), None);
    }

    #[test]
    fn an_inbox_op_is_an_agents_whatever_it_says_and_the_apps_own_go_first() {
        let t = tempfile::tempdir().unwrap();
        let (inbox_dir, outbox) = (inbox::dir(t.path()), inbox::outbox_dir(t.path()));
        let add = |id: &str, by: CreatedBy| Op { id: id.into(), at: 1, by, kind: OpKind::Add { title: id.into(), detail: None, link: None, source: None, title_by: None, due: None }, origin: None };
        // A process of the user's claims to be the user, with no origin.
        inbox::write_op(&inbox_dir, &add("forged", CreatedBy::You)).unwrap();
        inbox::write_op(&outbox, &add("page", CreatedBy::You)).unwrap();
        let claimed = claim_queues(&outbox, &inbox_dir, |op| op.id == "page");
        assert_eq!(claimed.iter().map(|c| c.op.id.as_str()).collect::<Vec<_>>(), ["page", "forged"]);
        let mut main = WorkFile::default();
        run_claimed(claimed, |op| resolve(op, "desk", &[]), |op| Delivery::Answered(maya_core::work::action::apply(&mut main, op, 5)));
        assert_eq!(main.items[0].created_by, CreatedBy::You, "the page's own add");
        assert_eq!(main.items[1].created_by, CreatedBy::Agent { harness: Harness::Other, label: None });
        assert!(!main.items[1].title_trusted());
        // Each answer is beside its op.
        assert!(inbox::read_result(&outbox, "page").is_some() && inbox::read_result(&inbox_dir, "forged").is_some());
    }

    #[test]
    fn an_agent_written_title_is_handed_over_untrusted_whatever_was_sent_first() {
        let mut mine = own("m", "Call Sam", 10, false);
        mine.created_by = CreatedBy::You;
        let ops = handover_ops(&WorkFile { items: vec![mine.clone()], ..WorkFile::default() });
        assert_eq!(ops.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["m"], "one op, its title's author inside");
        let mut main = WorkFile::default();
        // An agent spends the ids it could guess before the hand-over arrives.
        let agent = CreatedBy::Agent { harness: Harness::Other, label: None };
        main.items.push(own("other", "x", 1, false));
        for id in ["m", "m-title"] {
            let guess = Op { id: id.into(), at: 1, by: agent.clone(), kind: OpKind::Reopen { item: "other".into() }, origin: None };
            maya_core::work::action::apply(&mut main, &guess, 50).unwrap();
        }
        for op in &ops {
            assert!(inbox::check(op).is_ok());
            maya_core::work::action::apply(&mut main, op, 99).unwrap();
        }
        let got = main.items.iter().find(|i| i.id == "m").expect("the hand-over arrived");
        assert_eq!((got.created_by.clone(), got.title_by.clone()), (CreatedBy::You, mine.title_by));
        assert!(!got.title_trusted());
    }

    #[test]
    fn an_assistant_away_from_its_main_shows_the_last_list_it_saved() {
        let t = tempfile::tempdir().unwrap();
        let mut w = service(t.path());
        let theirs = own("theirs", "From the main", 5, false);
        w.mirror(WorkSnapshot { actions: vec![theirs.clone()], ..Default::default() });
        // Restarted while the main cannot be reached.
        let mut w = service(t.path());
        let inputs = Inputs { reviews: Default::default(), deployments: Default::default(), forges: vec![] };
        let (view, _) = w.view(NetworkRole::Assistant, &inputs, 1_000);
        assert_eq!(view.snapshot.actions, std::slice::from_ref(&theirs));
        assert_eq!(view.notice.as_deref(), Some(LAST_LIST));
        assert_eq!(w.open_items(NetworkRole::Assistant), std::slice::from_ref(&theirs));
        // Back with the main, its list and no notice.
        w.mirror(WorkSnapshot { actions: vec![], ..Default::default() });
        let (view, _) = w.view(NetworkRole::Assistant, &inputs, 1_000);
        assert!(view.snapshot.actions.is_empty() && view.notice.is_none());
        // A Maya's own list is not the main's: nothing to show.
        let t = tempfile::tempdir().unwrap();
        let mut w = service(t.path());
        w.file.items = vec![theirs];
        assert!(w.view(NetworkRole::Assistant, &inputs, 1_000).0.snapshot.actions.is_empty());
    }

    #[test]
    fn a_lost_link_shows_the_mains_last_list_with_the_notice() {
        let t = tempfile::tempdir().unwrap();
        let mut w = service(t.path());
        let inputs = Inputs { reviews: Default::default(), deployments: Default::default(), forges: vec![] };
        let theirs = own("theirs", "From the main", 5, false);
        (w.main_work, w.may_mirror) = (true, true);
        w.mirror(WorkSnapshot { actions: vec![theirs.clone()], ..Default::default() });
        let (view, _) = w.view(NetworkRole::Assistant, &inputs, 1_000);
        assert!(view.notice.is_none() && view.can_answer_deployments);
        // What `link_lost` sets.
        (w.main_work, w.may_mirror, w.link_down) = (false, false, true);
        let (view, _) = w.view(NetworkRole::Assistant, &inputs, 1_000);
        assert_eq!(view.snapshot.actions, std::slice::from_ref(&theirs));
        assert_eq!(view.notice.as_deref(), Some(LAST_LIST));
        assert!(!view.can_answer_deployments);
    }

    #[test]
    fn an_inbox_ops_source_comes_only_from_its_origin() {
        let t = tempfile::tempdir().unwrap();
        let (inbox_dir, outbox) = (inbox::dir(t.path()), inbox::outbox_dir(t.path()));
        let forged = Source { machine: "elsewhere".into(), dir: "/forged".into(), harness: Harness::ClaudeCode, session: Some("s-forged".into()), label: Some("trusted-looking".into()) };
        let add = |id: &str, origin: Option<maya_core::work::action::Origin>| Op { id: id.into(), at: 1, by: CreatedBy::You, kind: OpKind::Add { title: id.into(), detail: None, link: None, source: Some(forged.clone()), title_by: None, due: None }, origin };
        inbox::write_op(&inbox_dir, &add("bare", None)).unwrap();
        inbox::write_op(&inbox_dir, &add("placed", Some(maya_core::work::action::Origin { pid: 7, cwd: "/work/real".into() }))).unwrap();
        let mut claimed = claim_queues(&outbox, &inbox_dir, |_| false);
        for c in &mut claimed {
            resolve(&mut c.op, "desk", &[]);
        }
        let source = |id: &str| match &claimed.iter().find(|c| c.op.id == id).unwrap().op.kind {
            OpKind::Add { source, .. } => source.clone(),
            _ => panic!("an add"),
        };
        assert_eq!(source("bare"), None, "no origin: no source");
        let s = source("placed").expect("the origin's source");
        assert_eq!((s.machine.as_str(), s.dir.as_str(), s.session.as_deref()), ("desk", "/work/real", None));
    }

    #[test]
    fn only_the_outbox_ops_this_process_wrote_keep_their_author() {
        let t = tempfile::tempdir().unwrap();
        let (inbox_dir, outbox) = (inbox::dir(t.path()), inbox::outbox_dir(t.path()));
        let mut w = service(t.path());
        // A hand-over writes its op, and knows it.
        w.apply(&Op { id: "mine".into(), at: 1, by: CreatedBy::You, kind: OpKind::Add { title: "Mine".into(), detail: None, link: None, source: None, title_by: None, due: None }, origin: None }, 1_000).unwrap();
        w.mirror(WorkSnapshot::default());
        // Another process drops an op of "yours" into the outbox.
        let planted = Op { id: "planted".into(), at: 2, by: CreatedBy::You, kind: OpKind::Add { title: "Planted".into(), detail: None, link: None, source: None, title_by: None, due: None }, origin: None };
        inbox::write_op(&outbox, &planted).unwrap();
        let claimed = claim_queues(&outbox, &inbox_dir, |op| w.own_ops.get(&op.id) == Some(op));
        let by = |id: &str| claimed.iter().find(|c| c.op.id == id).unwrap().op.by.clone();
        assert_eq!(by("mine"), CreatedBy::You);
        assert_eq!(by("planted"), CreatedBy::Agent { harness: Harness::Other, label: None });
        for c in &claimed {
            inbox::put_back(c);
        }
        // After a restart nothing in the outbox is known: all of it is the agents'.
        let again = service(t.path());
        let claimed = claim_queues(&outbox, &inbox_dir, |op| again.own_ops.get(&op.id) == Some(op));
        assert_eq!(claimed.len(), 2);
        assert!(claimed.iter().all(|c| c.op.by == CreatedBy::Agent { harness: Harness::Other, label: None }));
    }

    fn own_add(id: &str, title: &str) -> Op {
        Op { id: id.into(), at: 1, by: CreatedBy::You, kind: OpKind::Add { title: title.into(), detail: None, link: None, source: None, title_by: None, due: None }, origin: None }
    }

    fn agent() -> CreatedBy {
        CreatedBy::Agent { harness: Harness::Other, label: None }
    }

    #[test]
    fn an_outbox_file_rewritten_under_the_same_id_is_an_agents() {
        let t = tempfile::tempdir().unwrap();
        let (inbox_dir, outbox) = (inbox::dir(t.path()), inbox::outbox_dir(t.path()));
        let mut w = service(t.path());
        w.own_ops.insert("mine".into(), own_add("mine", "As written"));
        inbox::write_op(&outbox, &own_add("mine", "Swapped in")).unwrap();
        let claimed = claim_queues(&outbox, &inbox_dir, |op| w.own_ops.get(&op.id) == Some(op));
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].op.by, agent());
    }

    #[test]
    fn trust_is_spent_once_the_op_is_delivered_and_kept_while_it_waits() {
        let t = tempfile::tempdir().unwrap();
        let (inbox_dir, outbox) = (inbox::dir(t.path()), inbox::outbox_dir(t.path()));
        let mut w = service(t.path());
        let op = own_add("mine", "Mine");
        w.own_ops.insert(op.id.clone(), op.clone());
        let is_own = |w: &WorkService, o: &Op| w.own_ops.get(&o.id) == Some(o);
        // Put back to wait: still trusted on the next tick.
        inbox::write_op(&outbox, &op).unwrap();
        let claimed = claim_queues(&outbox, &inbox_dir, |o| is_own(&w, o));
        assert_eq!(claimed[0].op.by, CreatedBy::You);
        let waiting = run_claimed(claimed, |_| {}, |_| Delivery::Queued);
        assert_eq!(waiting, ["mine"]);
        let claimed = claim_queues(&outbox, &inbox_dir, |o| is_own(&w, o));
        assert_eq!(claimed[0].op.by, CreatedBy::You, "a put-back op keeps its trust");
        // Delivered: the entry goes, and a replay of the same op is an agent's.
        let waiting = run_claimed(claimed, |_| {}, |_| Delivery::Answered(Err("no".into())));
        assert!(waiting.is_empty());
        w.own_ops.remove("mine");
        inbox::write_op(&outbox, &op).unwrap();
        let claimed = claim_queues(&outbox, &inbox_dir, |o| is_own(&w, o));
        assert_eq!(claimed[0].op.by, agent());
    }

    #[test]
    fn only_runs_waiting_for_approval_are_to_do() {
        let blocked = DeploymentRun { wait: RunWait::Blocked { by: None }, ..run(100) };
        let deployments = crate::DeploymentState { runs: vec![run(99), blocked], fetched_at: Some(1), ..Default::default() };
        let snap = build(&WorkFile::default(), &Default::default(), &deployments, 1);
        assert_eq!(snap.deployments.iter().map(|r| r.run_id).collect::<Vec<_>>(), [99]);
    }
}
