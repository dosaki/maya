//! The network's Tauri side: starting the server and the client from the
//! app's state, and the adapters that let the main's commands and the
//! client's status reach this Maya's own functions and page.
//!
//! Locks: the adapters take `network` or `store` one at a time, never one
//! while holding the other.

use crate::actions;
use crate::listener::{self, Interpreted, VoiceContext};
use crate::net::client::{pair_with, reconnect, reply_with_attachments, ClientHandle, ClientNotify, Executor, RequestLane, NOT_PAIRED, REMOVED};
use crate::net::promote;
use crate::net::merge;
use crate::net::protocol::{CommandKind, Down, Request, CAP_ASK_BRAIN, CAP_CUSTOM_AGENTS, CAP_CUSTOM_RESUME, CAP_FOLLOW, CAP_IMAGES, CAP_LEAD, CAP_PICK_TERMINAL, CAP_ROUTINES, CAP_TERMINAL, CAP_WORK, CAP_WORKTREE};
use maya_core::net::live::LiveTerms;
use maya_core::net::routing::{agent_of, agents_reply, check_remote_agent, check_remote_commands, check_remote_images, check_remote_resume, check_remote_start, check_remote_terminal, check_remote_worktree, target_of, Target, ROUTE_TIMEOUT};
use crate::net::server::{send_command_with, start_with, ServerHandle};
use crate::net::AssistantLink;
use crate::config::{self, NetworkRole};
use maya_core::config::GitProvider;
use crate::log;
use crate::model::Card;
use crate::store::now_ms;
use crate::AppState;
use maya_core::net::identity::Keypair;
use maya_core::net::relay_link::JoinFailed;
use maya_core::net::relay_proto::RelayInfo;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

const KEY_STORE: &str = "Could not reach the key store: ";

/// The key pair from `load`, or a new one saved with `store` when none is
/// stored. A value that is not a key, or a store that cannot be read, is an
/// error: a new key would silently drop every pairing.
pub fn identity_from(load: impl FnOnce() -> Result<Option<String>, String>, store: impl FnOnce(&str) -> Result<(), String>) -> Result<Keypair, String> {
    match load().map_err(|e| format!("{KEY_STORE}{e}"))? {
        Some(secret) => Keypair::from_secret(&secret).map_err(|e| format!("{KEY_STORE}{e}")),
        None => {
            let k = Keypair::generate();
            store(&k.to_secret()).map_err(|e| format!("{KEY_STORE}{e}"))?;
            Ok(k)
        }
    }
}

/// What New key adds to a local failure once a relay has already dropped
/// the group: the relay is no longer used here.
pub const RELAY_DROPPED: &str = "The relay has already dropped the group, so it is no longer used here: once this is fixed, join the relay again.";

/// `RELAY_DROPPED`, when that the relay is no longer used could not be saved either.
pub const RELAY_DROPPED_UNSAVED: &str = "The relay has already dropped the group, so this Maya has stopped using it for now, but could not save that: after a restart it will try the relay again and show \"Login no longer valid\" until this is fixed and the relay is joined again.";

/// A new key pair for New key: `drop_old` has the relays let the old key
/// go (`drop_old_key`; `true` when the group's relay dropped the group),
/// `clear` drops the pairings, then the key is saved with `store`. A failed
/// `drop_old` changes nothing. A failed `clear` changes nothing either,
/// unless the relay has dropped the group: then `drop_relay` stops using
/// it here (in this run whatever happens, and saved when it can be) and
/// the error says so, and says when it could not be saved. A failed `store` keeps the old key, and
/// `restore` puts the pairings back, the relay left out (`true`) when it
/// dropped the group: that cannot be undone.
pub fn new_key_with(drop_old: impl FnOnce() -> Result<bool, String>, clear: impl FnOnce() -> Result<(), String>, store: impl FnOnce(&str) -> Result<(), String>, restore: impl FnOnce(bool), drop_relay: impl FnOnce() -> Result<(), String>) -> Result<Keypair, String> {
    let dropped = drop_old()?;
    let told = |e: String| if dropped { format!("{} {RELAY_DROPPED}", e.trim_end()) } else { e };
    if let Err(e) = clear() {
        if dropped && drop_relay().is_err() {
            return Err(format!("{} {RELAY_DROPPED_UNSAVED}", e.trim_end()));
        }
        return Err(told(e));
    }
    let k = Keypair::generate();
    if let Err(e) = store(&k.to_secret()) {
        restore(dropped);
        return Err(told(format!("{KEY_STORE}{e}")));
    }
    Ok(k)
}

/// `forget`'s answer, with "this device isn't in the relay's group" as
/// done: the relay holds no group, or no account, for the key, so the key
/// gets in there no more. Any other failure stays one.
pub fn forgotten(answer: Result<(), String>) -> Result<(), String> {
    match answer {
        Err(e) if e == maya_core::net::relay_link::NOT_IN_RELAY_GROUP => Ok(()),
        other => other,
    }
}

/// Before New key: every relay that may still let the old key in drops the
/// group, through `forget` (which reads the old key only when it asks).
/// Those are the relays still owed a forget (any role), then the relays
/// that may still hold the key as their main (`relay_main_held`), then, on
/// a main, the group's relay. `told` hears of each that did. The first
/// that cannot be told stops New key, since the old key must then stay:
/// its error is what New key shows. `Ok(true)` when the group's relay
/// dropped the group.
pub fn drop_old_key(net: &config::NetworkConfig, forget: impl Fn(&RelayInfo) -> Result<(), String>, mut told: impl FnMut(&RelayInfo)) -> Result<bool, String> {
    let current = net.relay.as_ref().filter(|_| net.role == NetworkRole::Main);
    let not_current = |p: &&RelayInfo| !current.is_some_and(|c| c.same(p));
    for info in net.relay_forget_pending.iter().filter(not_current) {
        forgotten(forget(info)).map_err(|e| format!("Couldn't tell the relay at {}, which this Maya used before, to drop the old key ({}). Try again once it can be reached.", info.address, e.trim_end_matches('.')))?;
        told(info);
    }
    // Asked above already: told once is enough.
    for info in net.relay_main_held.iter().filter(not_current).filter(|h| !net.relay_forget_pending.iter().any(|p| p.same(h))) {
        released(forget(info)).map_err(|e| format!("Couldn't tell the relay at {}, where this Maya was the main, to drop the old key ({}). Try again once it can be reached.", info.address, e.trim_end_matches('.')))?;
        told(info);
    }
    let Some(info) = current else { return Ok(false) };
    forgotten(forget(info)).map_err(|e| format!("Couldn't tell the relay to drop the old key ({}). Try again, or stop using the relay first.", e.trim_end_matches('.')))?;
    told(info);
    Ok(true)
}

/// `forget`'s answer at a relay that may still hold the old key as its
/// main: done too when another Maya is the main there now, since this key
/// then holds no main's rights there.
fn released(answer: Result<(), String>) -> Result<(), String> {
    match forgotten(answer) {
        Err(e) if e == maya_core::net::relay_link::NOT_THE_MAIN => Ok(()),
        other => other,
    }
}

/// Asks each relay in `pending` to forget the group through `forget`;
/// returns those that still could not be told.
pub fn retry_forgets(pending: &[RelayInfo], forget: impl Fn(&RelayInfo) -> Result<(), String>) -> Vec<RelayInfo> {
    pending.iter().filter(|info| forgotten(forget(info)).is_err()).cloned().collect()
}

/// A Join through `join`. A Join of a relay the group does not use yet
/// (`fresh`) first owes that relay a forget through `owe`, which says
/// whether it was owed one already: a reply lost after the relay stored
/// the group, and this key as its main, still leaves a record of it, for
/// the retries and New key. If that cannot be saved, no Join goes out. A
/// Join that failed in a way that proves the relay stored nothing takes
/// back the debt it added (`unowe`); any other failure keeps it. On
/// success the save that adopts the relay clears it (`put_group`). Joining
/// again the relay in use owes nothing: its group is in use.
pub fn join_owing(fresh: bool, owe: impl FnOnce() -> Result<bool, String>, join: impl FnOnce() -> Result<(), JoinFailed>, unowe: impl FnOnce()) -> Result<(), String> {
    let owed_before = if fresh { owe().map_err(|e| format!("Maya could not save that it is joining the relay, so it did not join ({}).", e.trim_end_matches('.')))? } else { true };
    join().map_err(|f| {
        if !owed_before && !f.maybe_stored {
            unowe();
        }
        f.message
    })
}

/// The relays owed a forget that a retry asks: never the relay the group
/// uses (its group is in use), nor `keep`, about to be used.
pub fn forgets_to_retry(net: &config::NetworkConfig, keep: Option<&RelayInfo>) -> Vec<RelayInfo> {
    let used = |p: &RelayInfo| net.relay.as_ref().is_some_and(|r| r.same(p)) || keep.is_some_and(|k| k.same(p));
    net.relay_forget_pending.iter().filter(|p| !used(p)).cloned().collect()
}

/// Records that `info` is owed a forget, once however it is spelled.
pub fn owe_forget(pending: &mut Vec<RelayInfo>, info: &RelayInfo) {
    if !pending.iter().any(|p| p.same(info)) {
        pending.push(info.clone());
    }
}

/// This Maya's key pair, read once and kept for the app's life.
pub fn identity(app: &AppHandle) -> Result<Arc<Keypair>, String> {
    identity_of(&app.state::<AppState>())
}

/// `identity` from the state alone.
pub fn identity_of(state: &AppState) -> Result<Arc<Keypair>, String> {
    let mut held = state.identity.lock().unwrap();
    if let Some(k) = held.as_ref() {
        return Ok(k.clone());
    }
    let k = Arc::new(identity_from(|| crate::keystore::load(&crate::keystore::NETWORK_KEY), |s| crate::keystore::store(&crate::keystore::NETWORK_KEY, s))?);
    *held = Some(k.clone());
    Ok(k)
}

/// Starts the server with the Tauri adapter and the store's paired list.
pub fn start_server(app: AppHandle, port: u16, id: Arc<Keypair>) -> Result<ServerHandle, String> {
    let view = app.state::<AppState>().store.lock().unwrap().config.network.clone();
    start_with(Arc::new(crate::TauriNetNotify { app }), Arc::new(Mutex::new(view)), port, id)
}

/// `send_command_with` against the running server; an error when this Maya is not the main.
pub fn send_command(app: &AppHandle, machine: &str, kind: CommandKind, timeout: Duration) -> Result<Option<Value>, String> {
    let shared = app.state::<AppState>().network.lock().unwrap().server.as_ref().map(|s| s.shared.clone());
    let shared = shared.ok_or_else(|| format!("{machine} is not connected"))?;
    send_command_with(&shared, machine, kind, timeout)
}

/// Starts the client with the stored config, reconnecting until stopped.
pub fn start(app: AppHandle) -> ClientHandle {
    let board_due = Arc::new(AtomicBool::new(false));
    let exec: Arc<dyn Executor> = Arc::new(TauriExecutor::new(app.clone(), board_due.clone()));
    let notify_app = app.clone();
    let mut handle = ClientHandle::spawn(move |stop| {
        let notify: Arc<dyn ClientNotify> = Arc::new(TauriClientNotify { app: notify_app, stop: stop.clone() });
        match identity(&app) {
            Ok(id) => reconnect(&move || app.state::<AppState>().store.lock().unwrap().config.network.clone(), id, exec, notify, &stop),
            Err(e) => notify.disconnected(&e),
        }
    });
    handle.board_due = board_due;
    handle
}

/// Asks the running client, if any, to send the board (throttled there to one a second).
pub fn push_board(app: &AppHandle) {
    if let Some(c) = app.state::<AppState>().network.lock().unwrap().client.as_ref() {
        c.board_due.store(true, Ordering::SeqCst);
    }
}

/// Pairs with the main at `host:port` using its six-digit code, stores the
/// main's key and the link in the config (which starts the client), and
/// returns the main's name. One blocking connection, at most `SILENCE` long
/// once connected.
pub fn pair(app: &AppHandle, host: &str, port: u16, name: &str, code: &str) -> Result<String, String> {
    // The connection ends at `welcome`, so no command reaches this executor.
    let exec: Arc<dyn Executor> = Arc::new(TauriExecutor::new(app.clone(), Arc::new(AtomicBool::new(false))));
    let (main, main_key) = pair_with(exec, identity(app)?, host, port, name, code, vec![])?;
    crate::update_config(app, |c| {
        c.network.role = NetworkRole::Assistant;
        c.network.main_host = host.trim().into();
        c.network.main_port = port;
        c.network.name = name.trim().into();
        c.network.main_key = main_key;
        c.network.pair_again = false;
        c.network.end_redirect();
        c.listen = false;
    })?;
    log::line("network", format!("paired with {main}"));
    Ok(main)
}

/// Keeps `NetworkState.status.assistant` and tells the page (`network`).
struct TauriClientNotify {
    app: AppHandle,
    /// Its client's stop flag: a stopped client no longer reports.
    stop: Arc<AtomicBool>,
}

impl TauriClientNotify {
    fn set(&self, f: impl FnOnce(&mut AssistantLink)) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        {
            let state = self.app.state::<AppState>();
            let mut n = state.network.lock().unwrap();
            f(&mut n.status.assistant);
        }
        let _ = self.app.emit("network", crate::network_status_of(&self.app.state::<AppState>()));
    }
}

impl ClientNotify for TauriClientNotify {
    fn paired(&self, _: &str) {}
    fn via_relay(&self, yes: bool) {
        self.set(|l| l.via_relay = yes);
    }
    fn connected(&self, main_name: &str) {
        MAIN_IMAGES.store(false, Ordering::SeqCst);
        let name = main_name.to_string();
        // `via_relay` was told just before this and stays.
        self.set(|l| *l = AssistantLink { connected: true, main_name: Some(name), error: None, retrying: false, mirror: None, voice: false, chat: false, wake_word: None, via_relay: l.via_relay });
        // The read-only Chat names the main that is awake.
        crate::brain_app::emit_status(&self.app);
    }
    fn disconnected(&self, error: &str) {
        log::line("network", format!("disconnected: {error}"));
        MAIN_IMAGES.store(false, Ordering::SeqCst);
        if !self.stop.load(Ordering::SeqCst) {
            crate::work_app::link_lost(&self.app);
            crate::routines_app::link_lost(&self.app);
        }
        // `reconnect` tries again after every failure but these two, and
        // the key store failing before it starts is final too.
        let retrying = error != NOT_PAIRED && error != REMOVED && !error.starts_with(KEY_STORE);
        self.set(|l| {
            l.connected = false;
            l.via_relay = false;
            l.error = Some(error.to_string());
            l.retrying = retrying;
        });
    }
    fn removed(&self) {
        log::line("network", "removed by the main Maya");
        self.set(|l| {
            l.connected = false;
            l.via_relay = false;
            l.error = Some(REMOVED.into());
            l.retrying = false;
        });
        // No longer in the group: nobody is to be sent anywhere from here.
        // Only the redirect stops; the role and the link stay as they are.
        let redirecting = self.app.state::<AppState>().store.lock().unwrap().config.network.redirect_port != 0;
        if redirecting && !self.stop.load(Ordering::SeqCst) {
            if let Err(e) = crate::update_config(&self.app, |c| c.network.end_redirect()) {
                log::line("network", format!("could not stop the redirect: {e}"));
            }
        }
    }

    fn caps(&self) -> Vec<String> {
        caps_list()
    }

    /// A main that lets this Maya mirror lets it answer deployments through it.
    fn mirror_offer(&self, offered: Option<bool>) {
        if !self.stop.load(Ordering::SeqCst) {
            crate::work_app::mirror_offer(&self.app, offered);
        }
    }

    /// Changes to the action items go up only to a main that keeps them.
    fn main_caps(&self, caps: &[String]) {
        if !self.stop.load(Ordering::SeqCst) {
            MAIN_IMAGES.store(caps.iter().any(|c| c == CAP_IMAGES), Ordering::SeqCst);
            crate::work_app::main_caps(&self.app, caps.iter().any(|c| c == CAP_WORK));
        }
    }

    /// The main's My Work. Takes `work` briefly, saves the copy and tells the page.
    fn work(&self, snap: maya_core::work::WorkSnapshot) {
        if !self.stop.load(Ordering::SeqCst) {
            crate::work_app::from_main(&self.app, snap);
        }
    }

    /// Every other machine's routines, from the main. Takes `routines_net`
    /// briefly and tells the page; their new banners show here, unspoken.
    fn routines(&self, snap: maya_core::routine::view::RoutinesSnapshot) {
        if !self.stop.load(Ordering::SeqCst) {
            crate::routines_app::from_main(&self.app, snap);
        }
    }

    /// Keeps the group the main sent. Takes no lock of its own: the save
    /// goes through `update_config` (store, briefly), and a changed group
    /// restarts a redirect through `network_change`.
    fn group(&self, group: maya_core::net::group::GroupCopy, from: &str) {
        let Ok(id) = identity(&self.app) else { return };
        let my_key = id.public_b64();
        // Only a group that changes the saved one is saved, and only for an
        // assistant of the main that sent it.
        let now = self.app.state::<AppState>().store.lock().unwrap().config.network.clone();
        let mut probe = now;
        if !maya_core::net::group::adopt_from_main(&mut probe, &my_key, from, &group) {
            return;
        }
        let saved = crate::update_config(&self.app, |c| {
            maya_core::net::group::adopt_from_main(&mut c.network, &my_key, from, &group);
        });
        if let Err(e) = saved {
            log::line("network", format!("could not save the group: {e}"));
        }
    }

    fn lane(&self) -> Option<Arc<RequestLane>> {
        Some(self.app.state::<AppState>().lane.clone())
    }

    /// From her record: None when this Maya never ran a brain.
    fn brain_dormant_since(&self) -> Option<u64> {
        let claude_dir = self.app.state::<AppState>().store.lock().unwrap().claude_dir().to_path_buf();
        maya_core::brain::record::dormant_since(maya_core::brain::record::load(&claude_dir.join("maya").join("brain").join("record.json")).as_ref(), now_ms())
    }

    /// Starts this Maya's server with the list, then saves the config as a
    /// main without `apply_config_change`: that would stop this very client
    /// before its answer is out. The client ends by itself once it is.
    /// Nothing is saved when the server cannot start, and the server stops
    /// again when the save fails, so either way this Maya stays an assistant.
    fn promoted(&self, group: maya_core::net::group::GroupCopy, summary: Option<String>) -> Result<u16, String> {
        let state = self.app.state::<AppState>();
        let (mut after, path) = {
            let store = state.store.lock().unwrap();
            (store.config.clone(), store.config_path())
        };
        let handed = group.members.len().saturating_sub(1);
        promote::as_main(&mut after, group);
        // This Maya's own redirect (it handed over once before) may hold
        // the port it is to listen on: it stops first, and comes back if
        // this Maya stays an assistant.
        let redirect = state.network.lock().unwrap().redirect.take();
        if let Some(r) = &redirect {
            r.stop();
        }
        let restore = || {
            if redirect.is_some() {
                crate::start_redirect(&self.app);
            }
        };
        let view = Arc::new(Mutex::new(after.network.clone()));
        let started = identity(&self.app).and_then(|id| crate::bind_retrying(|| start_with(Arc::new(crate::TauriNetNotify { app: self.app.clone() }), view.clone(), after.listen_port(), id.clone())));
        let handle = match started {
            Ok(h) => h,
            Err(e) => {
                restore();
                return Err(e);
            }
        };
        if let Err(e) = config::save(&path, &after) {
            handle.stop();
            restore();
            return Err(format!("Could not save the settings: {e}"));
        }
        let port = handle.port();
        state.store.lock().unwrap().config.network = after.network.clone();
        let by = {
            let mut net = state.network.lock().unwrap();
            let by = net.status.assistant.main_name.take().unwrap_or_else(|| "the main Maya".into());
            if let Some(old) = net.server.replace(handle) {
                old.stop();
            }
            net.status.main_error = None;
            net.status.assistant = Default::default();
            // Dropped, not stopped: stopping would end the connection before the answer is written.
            net.client.take();
            by
        };
        log::line("network", format!("promoted to main by {by}; {handed} assistants handed over"));
        let _ = self.app.emit("network", crate::network_status_of(&state));
        crate::refresh_and_emit(&self.app);
        // The list this Maya kept as an assistant is now the one it keeps.
        crate::work_app::refresh(&self.app);
        // A main runs her brain: she wakes on her own session, and the old
        // main's summary is her first turn.
        let handle = self.app.clone();
        std::thread::spawn(move || crate::brain_app::wake_as_main(&handle, &by, summary));
        Ok(port)
    }

    /// Saves the new main's host and port. The config change restarts the
    /// client against it (`RestartAssistant`), which stops this one.
    fn moved(&self, host: &str, port: u16, key: &str) -> Result<(), String> {
        crate::update_config(&self.app, |c| {
            c.network.main_host = host.into();
            c.network.main_port = port;
            c.network.main_key = key.into();
        })
        .map(|_| ())
    }
}

/// Runs the main's commands through the same functions this Maya's own buttons use.
struct TauriExecutor {
    app: AppHandle,
    board_due: Arc<AtomicBool>,
    terms: Arc<dyn LiveTerms>,
}

impl TauriExecutor {
    fn new(app: AppHandle, board_due: Arc<AtomicBool>) -> TauriExecutor {
        let terms = Arc::new(crate::native::live_terms::NativeTerms::new(app.clone()));
        TauriExecutor { app, board_due, terms }
    }
}

impl Executor for TauriExecutor {
    fn execute(&self, kind: CommandKind) -> Result<Option<Value>, String> {
        execute(&self.app, kind)
    }

    fn remembered(&self) -> Option<Vec<maya_core::remembered::Remembered>> {
        Some(self.app.state::<AppState>().store.lock().unwrap().was_running())
    }

    fn board(&self) -> (Vec<Card>, Vec<String>) {
        let (cards, root) = {
            let state = self.app.state::<AppState>();
            let cards = crate::local_cards(&state.store);
            let store = state.store.lock().unwrap();
            (maya_core::notify::mask_judging(&cards, &store.judging_sessions()), store.config.projects_dir_path())
        };
        let dirs = root.filter(|r| r.is_dir()).map(|r| crate::launch::list_project_dirs(&r)).unwrap_or_default();
        (cards, dirs)
    }

    fn board_requested(&self) -> bool {
        self.board_due.swap(false, Ordering::SeqCst)
    }

    fn agents(&self) -> Option<Vec<maya_core::agents::AgentInfo>> {
        Some(maya_core::agents::snapshot())
    }

    fn custom_agents(&self) -> Option<Vec<maya_core::custom_agent::CustomAgent>> {
        Some(self.app.state::<AppState>().store.lock().unwrap().config.custom_agents.clone())
    }

    fn commands(&self) -> Option<Vec<maya_core::commands::AgentCommands>> {
        Some(maya_core::commands::shared())
    }

    fn terminals(&self) -> Option<maya_core::terminal_choice::TerminalChoices> {
        Some(maya_core::terminal_choice::local(self.app.state::<AppState>().store.lock().unwrap().config.new_session_terminal))
    }
    fn live_terms(&self) -> Option<Arc<dyn LiveTerms>> {
        Some(self.terms.clone())
    }

    /// The copy `emit` last built, so it holds still between board turns.
    fn routines(&self) -> Option<maya_core::routine::view::MachineRoutines> {
        Some(crate::routines_app::own_copy(&self.app))
    }
}

/// What a phone's `Interpret` gets back: the line to say, and the announced
/// actions it runs when its window ends when there are any.
pub(crate) fn interpret_data(outcome: &Interpreted) -> Value {
    match outcome {
        Interpreted::Say(s) => serde_json::json!({ "say": s }),
        // The phone waits out the window and then sends one `Execute` per action;
        // `action` is the first, for a phone on an older Maya.
        Interpreted::Announce { say, actions } => serde_json::json!({ "say": say, "pending": { "say": say, "actions": actions, "action": actions.first() } }),
        // Run is executed before answering; see `serve_voice`.
        Interpreted::Run(_) => serde_json::json!({ "say": "" }),
    }
}

/// Her session's reply to a phone, in the shape `interpret_data` gives: what
/// she said, then the announcement of the actions that wait (built from the
/// actions, as the desktop's is), which the phone waits out and runs. The
/// phone says `pending.say` when there is one, so it carries both.
pub(crate) fn phone_reply(said: &str, waiting: Vec<Value>) -> Value {
    if waiting.is_empty() {
        return said_data(said);
    }
    let announced = crate::brain_route::announcement(&waiting);
    let say = [said.trim(), announced.as_str()].iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" ");
    serde_json::json!({ "say": say, "pending": { "say": say, "actions": waiting, "action": waiting.first() } })
}

/// Her reply to a phone's request: actions that run at once (compact) run
/// here and say what they did, focus and open are refused, and the rest
/// wait on the phone.
fn brain_reply_data(app: &AppHandle, say: &str, actions: Vec<Value>) -> Value {
    let (waiting, now): (Vec<Value>, Vec<Value>) = actions.into_iter().partition(maya_core::interpreter::waits);
    let mut lines: Vec<String> = Vec::new();
    // The phone speaks it: the words, not her markdown.
    lines.extend(Some(maya_core::speech::from_markdown(say)).filter(|s| !s.is_empty()));
    let mut results = Vec::new();
    for action in now {
        if let Some(why) = refuse_remote(&action) {
            lines.push(why);
            continue;
        }
        let (action, outcome) = listener::run_action(app, action);
        lines.push(match &outcome {
            Ok(ok) => listener::spoken_for(&action).unwrap_or_else(|| ok.clone()),
            Err(e) => e.clone(),
        });
        results.push((action, outcome));
    }
    crate::brain_app::batch_done(app, &results);
    phone_reply(&lines.join(" "), waiting)
}

pub(crate) fn said_data(say: &str) -> Value {
    serde_json::json!({ "say": say })
}

/// Why an action that runs at once cannot run for a phone: focus brings a
/// window forward and open opens a browser, both on this machine, which the
/// user holding the phone cannot see.
pub(crate) fn refuse_remote(action: &Value) -> Option<String> {
    match action["kind"].as_str() {
        Some("focus") => Some("I can only bring a window forward when you're at the computer.".into()),
        Some("open") => Some("I can only open a pull request on the computer itself.".into()),
        _ => None,
    }
}

/// A confirmed action checked again against the board as it is now: the
/// ask may have been answered at the desk while the phone waited for yes.
/// The action keeps the session id `validate` gave it: an id matches one
/// card exactly, where the name could match another session by then.
/// A pull request is looked up by the `repo#number` it resolved to, and a
/// remote project by `"<dir> (on <machine>)"`, the way the lists spell them.
pub(crate) fn revalidate(action: &Value, ctx: &VoiceContext) -> Result<Value, String> {
    if action["kind"] == "resume_all" {
        return maya_core::interpreter::validate_resume_all(action, &ctx.remembered);
    }
    // Checked again against the list as it is now: what comes back is built
    // from the stored item, so no title or trust mark the request carries is kept.
    if matches!(action["kind"].as_str(), Some("todo_done" | "todo_list")) {
        return maya_core::interpreter::validate_todo(action, &ctx.cards, &ctx.open);
    }
    // Checked again on its own fields (name, machine, question, answer, and a
    // create's instructions, agent and schedule) against the routines now:
    // what runs is what `routine_check` resolves, never what the phone sent.
    if action["kind"].as_str().is_some_and(|k| k.starts_with("routine_")) {
        // `validate` drops `machine` for a routine on this machine: without it,
        // the same name on another machine would make the check ask which.
        let mut asked = action.clone();
        if action["kind"] != "routine_create" && action["machine"].as_str().map_or(true, |m| m.trim().is_empty()) {
            asked["machine"] = Value::String(ctx.here.clone());
        }
        let fresh = listener::routine_check(&asked, ctx)?;
        // The same name may now be another routine: never run that one.
        if action["kind"] != "routine_create" && fresh["id"] != action["id"] {
            return Err("The routine has changed; ask me again.".into());
        }
        return Ok(fresh);
    }
    let mut asked = action.clone();
    match action["kind"].as_str() {
        Some("review") => {
            if let (Some(repo), Some(number)) = (action["repo"].as_str(), action["number"].as_u64()) {
                let forge: GitProvider = serde_json::from_value(action["forge"].clone()).unwrap_or_default();
                asked["pr"] = Value::String(format!("{repo}{}{number}", forge.sigil()));
            }
        }
        Some("start" | "resume") => {
            // `validate` adds the machine back when the dir list still has it there.
            if let Some(obj) = asked.as_object_mut() {
                obj.remove("machine");
            }
            if let (Some(dir), Some(m)) = (action["dir"].as_str(), action["machine"].as_str().filter(|m| !m.is_empty())) {
                asked["dir"] = Value::String(format!("{dir} (on {m})"));
            }
        }
        _ => {}
    }
    let fresh = maya_core::interpreter::validate(&asked, &ctx.cards, &ctx.dirs, &ctx.machines, &ctx.prs)?;
    // An answer, or words for an own-words row, must still be for the ask the user heard read back.
    if matches!(action["kind"].as_str(), Some("answer" | "reply")) && fresh["askId"] != action["askId"] {
        return Err("The question has changed; ask me again.".into());
    }
    // A pull request that has gone must not resolve to another with its number.
    let forge_of = |v: &Value| v["forge"].as_str().unwrap_or("github").to_string();
    if action["kind"] == "review" && (fresh["repo"] != action["repo"] || fresh["number"] != action["number"] || forge_of(&fresh) != forge_of(action)) {
        return Err("The pull request has changed; ask me again.".into());
    }
    Ok(fresh)
}

/// A phone's voice request: her session answers it when it runs (the
/// request and her reply join her Chat), else the one-shot interpreter does
/// (running a compact at once) and the desktop's conversation is untouched;
/// or run a confirmed action. Nothing is spoken here.
fn serve_voice(app: &AppHandle, request: Request) -> Result<Option<Value>, String> {
    match request {
        Request::Interpret { command, history } => {
            // Her session, when it runs, remembers the conversation itself.
            if crate::brain_app::ready(app) {
                return Ok(Some(match crate::brain_app::ask_and_wait(app, &command, maya_core::interpreter::TIMEOUT) {
                    Some((say, actions)) => brain_reply_data(app, &say, actions),
                    // She carries on: her answer will be in Chat.
                    None => said_data(crate::brain_route::PHONE_STILL_WORKING),
                }));
            }
            let pairs = listener::exchanges(history.iter().map(|t| (t.who.as_str(), t.text.as_str())));
            let outcome = listener::interpret_text(app, &command, &pairs);
            if let Interpreted::Run(action) = &outcome {
                if let Some(why) = refuse_remote(action) {
                    return Ok(Some(said_data(&why)));
                }
                let said = listener::execute_action(app, action).map(|s| listener::spoken_for(action).unwrap_or(s)).unwrap_or_else(|e| e);
                return Ok(Some(said_data(&said)));
            }
            Ok(Some(interpret_data(&outcome)))
        }
        Request::Execute { action } => {
            let fresh = revalidate(&action, &listener::voice_context(app))?;
            // An error, not a line: the phone speaks only what went wrong.
            if let Some(why) = refuse_remote(&fresh) {
                return Err(why);
            }
            let (fresh, outcome) = listener::run_action(app, fresh);
            // She learns how an action she gave the phone ended, and a failure
            // is left in Chat too.
            let results = [(fresh, outcome.clone())];
            crate::brain_app::batch_done(app, &results);
            listener::report_failures(app, &results, maya_core::window::Via::Phone);
            Ok(Some(said_data(&outcome?)))
        }
        _ => unreachable!("serve_voice is only called for voice requests"),
    }
}

/// Whether the followed main announced `CAP_IMAGES`.
pub(crate) fn main_announced_images() -> bool {
    MAIN_IMAGES.load(Ordering::SeqCst)
}

/// Answers a mirroring Maya's request as this Maya's own page would:
/// a session's command goes to whichever machine lists it, a machine's
/// command to the machine named (`None` is this Mac), and the listings
/// come from the same places the page reads.
pub fn serve_request(app: &AppHandle, machine: Option<&str>, request: Request) -> Result<Option<Value>, String> {
    let state = app.state::<AppState>();
    match request {
        voice @ (Request::Interpret { .. } | Request::Execute { .. }) => serve_voice(app, voice),
        Request::ChatHistory => to_data(serde_json::json!({ "turns": listener::chat_history(app.state()), "status": crate::brain_app::status(app) })),
        Request::ChatSend { text } => listener::chat_send(app.clone(), text).map(|()| None),
        Request::ChatImage { path } => to_data(chat_image_for_peer(&listener::chat_history(app.state()), &path)?),
        Request::ChatSeen => {
            listener::chat_seen(app.clone());
            Ok(None)
        }
        Request::WindowCancel => {
            listener::window_cancel(app.clone());
            Ok(None)
        }
        Request::BrainStop => {
            crate::brain_app::brain_stop(app.clone());
            Ok(None)
        }
        // The main's server answers this itself, before any request reaches here.
        Request::RemoveMember { .. } => Err("The main Maya answers this itself.".into()),
        // My Work: any member's change to the action items, and its answer to a run.
        Request::Action(op) => crate::work_app::serve_action(app, op),
        Request::Deployment { run_id, repo, environment_ids, approve } => crate::review_deployment_cmd(app, &repo, run_id, &environment_ids, approve).map(|()| None),
        // A mirroring Maya's Review: the Pull Requests tab's, from this main's own list.
        Request::Review { pr } => to_data(crate::start_review_of(&state, Some(pr.forge), &pr.repo, pr.number)?),
        Request::Routine(op) => crate::routines_app::route(app, machine, op),
        Request::ListCommands => to_data(match machine {
            Some(m) => merge::commands_of(&crate::remote_boards(&state), m).unwrap_or_else(maya_core::commands::builtin_lists),
            None => maya_core::commands::shared(),
        }),
        Request::ListDirs => match machine {
            Some(m) => to_data(merge::dirs_of(&crate::remote_boards(&state), m)),
            None => to_data(actions::list_project_dirs(&crate::local(&state))?),
        },
        Request::ListAgents => match machine {
            Some(m) => {
                let boards = crate::remote_boards(&state);
                to_data(agents_reply(false, merge::agents_of(&boards, m), merge::worktrees_of(&boards, m), merge::terminal_choices_of(&boards, m), Vec::new, merge::custom_agents_of(&boards, m).unwrap_or_default(), merge::custom_resume_of(&boards, m)))
            }
            None => {
                let (saved, custom) = {
                    let store = state.store.lock().unwrap();
                    (store.config.new_session_terminal, store.config.custom_agents.clone())
                };
                to_data(agents_reply(true, None, false, Some(maya_core::terminal_choice::local(saved)), maya_core::agents::current, custom, true))
            }
        },
        Request::Command(kind) => match target_of(&kind) {
            Target::Session(session) => match crate::remote_machine_of(&state, &session) {
                Some(m) => {
                    if matches!(kind, CommandKind::ListCommands { .. }) {
                        check_remote_commands(&crate::remote_boards(&state), &m)?;
                    }
                    if matches!(kind, CommandKind::Image { .. }) {
                        check_remote_images(&crate::remote_boards(&state), &m)?;
                    }
                    send_command(app, &m, kind, ROUTE_TIMEOUT)
                }
                None => execute(app, kind),
            },
            Target::Machine => match machine {
                Some(m) => {
                    if let (Some(agent), false) = (agent_of(&kind), matches!(kind, CommandKind::Start { .. })) {
                        check_remote_agent(agent, &merge::agents_of(&crate::remote_boards(&state), m), m)?;
                    }
                    if let CommandKind::Start { options, .. } = &kind {
                        let boards = crate::remote_boards(&state);
                        check_remote_start(options, &merge::agents_of(&boards, m), &merge::custom_agents_of(&boards, m), m)?;
                        check_remote_worktree(options, merge::worktrees_of(&boards, m), m)?;
                        check_remote_terminal(options.terminal, &merge::terminal_choices_of(&boards, m), merge::is_connected(&boards, m), m)?;
                    }
                    if let CommandKind::Resume { custom, .. } | CommandKind::ListResumable { custom, .. } = &kind {
                        let boards = crate::remote_boards(&state);
                        check_remote_resume(custom.as_deref(), &merge::custom_agents_of(&boards, m), merge::custom_resume_of(&boards, m), m)?;
                    }
                    if let CommandKind::Resume { terminal, .. } = &kind {
                        let boards = crate::remote_boards(&state);
                        check_remote_terminal(*terminal, &merge::terminal_choices_of(&boards, m), merge::is_connected(&boards, m), m)?;
                    }
                    if let CommandKind::Forget { sessions } = &kind {
                        // Dropped here first, so the next mirror leaves the
                        // rows out; an away assistant is not waited for.
                        let server = state.network.lock().unwrap().server.clone();
                        let connected = server.is_some_and(|s| s.drop_remembered(m, sessions));
                        crate::refresh_and_emit(app);
                        if !connected {
                            return Ok(None);
                        }
                    }
                    send_command(app, m, kind, ROUTE_TIMEOUT)
                }
                None => execute(app, kind),
            },
        },
    }
}

/// Sends `frame` to the phones that mirror and asked for Chat. The caller
/// holds no lock: the server handle is cloned out of `network` first.
pub(crate) fn to_mirrors(app: &AppHandle, frame: Down) {
    let server = app.state::<AppState>().network.lock().unwrap().server.clone();
    if let Some(s) = server {
        s.to_mirrors(frame);
    }
}

fn to_data<T: serde::Serialize>(v: T) -> Result<Option<Value>, String> {
    serde_json::to_value(v).map(Some).map_err(|e| e.to_string())
}

/// Runs one command from the main with this Maya's local session actions:
/// no routing check, since the main already chose this machine.
pub fn execute(app: &AppHandle, kind: CommandKind) -> Result<Option<Value>, String> {
    let state = app.state::<AppState>();
    let l = crate::local(&state);
    let done = |r: Result<(), String>| r.map(|_| None);
    match kind {
        CommandKind::Reply { session, text, attachments } => {
            let (maya_dir, exists) = {
                let mut store = state.store.lock().unwrap();
                (store.claude_dir().join("maya"), store.card_for(&session, now_ms()).is_some())
            };
            // The files are local once saved; nothing further to attach.
            reply_with_attachments(&maya_dir, exists, &text, attachments, now_ms(), |text| actions::send_reply(&l, &session, &text)).map(|route| Some(route.data()))
        }
        CommandKind::Answer { session, ask_id, question, option } => done(actions::answer_question(&l, &session, ask_id, question, option)),
        CommandKind::Stop { session } => done(actions::stop_session(&l, &session)),
        CommandKind::Pick { session, ask_id, question, pick } => done(actions::answer_pick(&l, &session, ask_id, question, &pick)),
        CommandKind::Compact { session } => done(actions::compact_session(&l, &session)),
        CommandKind::Close { session } => done(actions::close_session(&l, &session)),
        CommandKind::Rename { session, name } => done(actions::rename_session(&l, &session, &name)),
        CommandKind::SetOption { session, setting, value } => done(actions::set_session_option(&l, &session, &setting, &value)),
        CommandKind::CycleMode { session } => done(actions::cycle_session_mode(&l, &session)),
        CommandKind::Slash { session, text } => done(actions::send_slash_command(&l, &session, &text)),
        CommandKind::Start { dir, prompt, options } => {
            let pick = options.terminal;
            to_data(crate::open_with_pick(pick, || actions::start_session(&l, dir, prompt, options))?)
        }
        CommandKind::Resume { dir, session, agent, terminal, custom } => done(crate::open_with_pick(terminal, || actions::resume_relayed(&l, agent, custom.as_deref(), &dir, &session))),
        CommandKind::ListResumable { dir, agent, custom } => to_data(actions::list_resumable_sessions(&l, agent, custom.as_deref(), &dir)?),
        CommandKind::History { session } => to_data(actions::remote_history(&l, &session)?),
        CommandKind::ListCommands { session } => to_data(actions::session_commands(&l, &session)?),
        CommandKind::Forget { sessions } => {
            state.store.lock().unwrap().forget_remembered(&sessions);
            // The banner here and the board the main holds catch up at once.
            crate::refresh_and_emit(app);
            Ok(None)
        }
        // The client opens a handover itself (`client::handle`); it never reaches an executor.
        CommandKind::Promote { .. } => Err(maya_core::net::client::CANNOT_LEAD.into()),
        CommandKind::AskBrain { question } => crate::brain_ask::answer(app, &question),
        CommandKind::Routine { op } => crate::routines_app::serve(app, op),
        CommandKind::Image { session, path } => to_data(actions::remote_image(&l, &session, &path)?),
    }
}

/// What an assistant offers the main to ask of it.
fn caps_list() -> Vec<String> {
    vec![CAP_FOLLOW.into(), CAP_LEAD.into(), CAP_WORKTREE.into(), CAP_TERMINAL.into(), CAP_PICK_TERMINAL.into(), CAP_ASK_BRAIN.into(), CAP_WORK.into(), CAP_CUSTOM_AGENTS.into(), CAP_CUSTOM_RESUME.into(), CAP_ROUTINES.into(), CAP_IMAGES.into()]
}

/// The main this assistant follows announced `CAP_IMAGES` in its `welcome`.
/// Cleared when a link begins or ends; an older main never answers an `Image`.
static MAIN_IMAGES: AtomicBool = AtomicBool::new(false);

/// Refuses an image for a session routed through the main when this
/// Maya is an assistant whose main cannot serve one.
pub fn check_main_images(assistant: bool, announced: bool) -> Result<(), String> {
    if assistant && !announced {
        return Err(maya_core::net::routing::NO_IMAGES.into());
    }
    Ok(())
}

/// An image another Maya asks of this machine's Chat: only one a reply of
/// Maya's names, so a peer cannot read a file the chat never showed.
fn chat_image_for_peer(turns: &[maya_core::brain::chat::ChatTurn], link: &str) -> Result<maya_core::image::ImageData, String> {
    if !maya_core::image::mentioned(turns.iter().filter(|t| t.who == "maya").map(|t| t.text.as_str()), link) {
        return Err(maya_core::image::NOT_MENTIONED.into());
    }
    maya_core::image::read(link, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn an_assistant_offers_to_be_asked() {
        assert!(caps_list().contains(&CAP_ASK_BRAIN.to_string()));
        assert!(caps_list().contains(&CAP_WORK.to_string()), "the main sends it My Work");
        assert!(caps_list().contains(&CAP_CUSTOM_AGENTS.to_string()), "it starts its custom agents");
        assert!(caps_list().contains(&CAP_CUSTOM_RESUME.to_string()), "it resumes with its custom agents");
    }

    #[test]
    fn an_assistant_asks_a_main_for_images_only_when_it_announced_them() {
        assert_eq!(check_main_images(true, false), Err(maya_core::net::routing::NO_IMAGES.to_string()));
        assert_eq!(check_main_images(true, true), Ok(()));
        assert_eq!(check_main_images(false, false), Ok(()), "a main asks the machine itself");
    }

    #[test]
    fn an_assistant_offers_images() {
        assert!(caps_list().contains(&CAP_IMAGES.to_string()));
    }

    #[test]
    fn a_peer_reads_a_chat_image_only_when_maya_named_it() {
        use maya_core::brain::chat::ChatTurn;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("chart.png");
        std::fs::write(&file, [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4]).unwrap();
        let link = file.to_string_lossy().to_string();
        let turn = |who: &str, text: String| ChatTurn { who: who.into(), text, at: 1, via: maya_core::window::Via::Chat };
        let user_only = vec![turn("user", format!("show {link}"))];
        assert_eq!(chat_image_for_peer(&user_only, &link).unwrap_err(), maya_core::image::NOT_MENTIONED);
        let said = vec![turn("maya", format!("here ![c]({link})"))];
        assert!(chat_image_for_peer(&said, &link).is_ok());
    }

    #[test]
    fn an_assistant_offers_routines() {
        assert!(caps_list().contains(&CAP_ROUTINES.to_string()));
    }

    use crate::model::{AwaitKind, Awaiting, Choice, Harness, Question, State};

    #[test]
    fn interpret_answers_say_and_a_pending_action() {
        let said = interpret_data(&Interpreted::Say("All quiet.".into()));
        assert_eq!(said, serde_json::json!({"say": "All quiet."}));
        let asked = interpret_data(&Interpreted::Announce { say: "Answering hexgrid with \"Yes\".".into(), actions: vec![serde_json::json!({"kind": "answer"})] });
        assert_eq!(asked["say"], "Answering hexgrid with \"Yes\".");
        assert_eq!(asked["pending"]["say"], asked["say"]);
        assert_eq!(asked["pending"]["action"]["kind"], "answer");
        assert_eq!(asked["pending"]["actions"][0]["kind"], "answer");
        let two = interpret_data(&Interpreted::Announce { say: "Two.".into(), actions: vec![serde_json::json!({"kind": "reply"}), serde_json::json!({"kind": "compact"})] });
        assert_eq!(two["pending"]["actions"].as_array().unwrap().len(), 2);
        assert_eq!(two["pending"]["action"]["kind"], "reply", "an older phone gets the first");
    }

    #[test]
    fn her_reply_to_a_phone_says_her_words_then_the_announcement_and_waits_with_the_actions() {
        assert_eq!(phone_reply("All quiet.", vec![]), serde_json::json!({"say": "All quiet."}));
        let a = serde_json::json!({"kind":"reply","name":"api-fix","text":"open the PR"});
        let r = phone_reply("Sure.", vec![a.clone()]);
        assert_eq!(r["say"], "Sure. Telling api-fix: open the PR.");
        assert_eq!(r["pending"]["say"], r["say"], "the phone says pending.say");
        assert_eq!(r["pending"]["actions"], serde_json::json!([a.clone()]));
        assert_eq!(r["pending"]["action"], a);
        assert_eq!(phone_reply("", vec![a])["say"], "Telling api-fix: open the PR.");
    }

    #[test]
    fn focus_and_open_cannot_run_for_a_phone() {
        assert_eq!(refuse_remote(&serde_json::json!({"kind": "focus", "session": "s1"})).as_deref(), Some("I can only bring a window forward when you're at the computer."));
        assert_eq!(refuse_remote(&serde_json::json!({"kind": "open", "repo": "dosaki/collector", "number": 14})).as_deref(), Some("I can only open a pull request on the computer itself."));
        assert!(refuse_remote(&serde_json::json!({"kind": "compact", "session": "s1"})).is_none());
    }

    #[test]
    fn execute_revalidates_against_the_board_now() {
        let gone = VoiceContext { cards: vec![], dirs: vec![], machines: vec![], prs: vec![], remembered: vec![], open: vec![], routines: vec![], here: "Mac".into(), agents: vec![] };
        let err = revalidate(&serde_json::json!({"kind": "reply", "session": "s1", "name": "hexgrid", "text": "ship it"}), &gone).unwrap_err();
        assert!(!err.is_empty(), "a session that has gone fails with a reason");
    }

    fn asking(id: &str, name: &str, state_since: u64) -> Card {
        Card {
            session_id: id.into(), pid: 1, name: name.into(), cwd: format!("/Users/x/dev/{name}"), state: State::Awaiting, state_since, snippet: "".into(),
            awaiting: Some(Awaiting {
                kind: AwaitKind::Question,
                detail: "Ship it?".into(),
                questions: vec![Question { question: "Ship it?".into(), header: "".into(), options: vec![Choice { label: "Yes".into(), description: "".into() }], multi_select: false, own: None, chat_row: None }],
            }),
            has_inbox: true, harness: Harness::ClaudeCode, pr: None, context: None, machine: None, machine_address: None, machine_platform: None, terminal: None, stale: false, model: None, branch: None, brain: false, native: false, shell: false, usage: None, limits: None, status_line: None, live: false, transcript_size: None, config_dir: None
        }
    }

    fn board(cards: Vec<Card>) -> VoiceContext {
        VoiceContext { cards, dirs: vec![], machines: vec![], prs: vec![], remembered: vec![], open: vec![], routines: vec![], here: "Mac".into(), agents: vec![] }
    }

    #[test]
    fn own_words_for_an_ask_answered_at_the_desk_are_refused_and_a_stop_is_revalidated() {
        let own = |since| {
            let mut c = asking("s1", "hexgrid", since);
            c.awaiting.as_mut().unwrap().questions[0].own = Some(maya_core::model::OwnRow { label: "Type something.".into(), row: 2 });
            c
        };
        let action = serde_json::json!({"kind": "reply", "session": "s1", "name": "hexgrid", "text": "MariaDB", "own": true, "askId": 42});
        assert_eq!(revalidate(&action, &board(vec![own(42)])).unwrap()["askId"], 42);
        assert_eq!(revalidate(&action, &board(vec![own(99)])).unwrap_err(), "The question has changed; ask me again.");
        let mut working = asking("s1", "hexgrid", 5);
        working.state = State::Working;
        working.awaiting = None;
        let stop = serde_json::json!({"kind": "stop", "session": "s1", "name": "hexgrid"});
        assert_eq!(revalidate(&stop, &board(vec![working])).unwrap()["session"], "s1");
        assert!(revalidate(&stop, &board(vec![])).is_err());
    }

    #[test]
    fn an_ask_answered_at_the_desk_is_refused_with_the_reason() {
        let action = serde_json::json!({"kind": "answer", "session": "s1", "name": "hexgrid", "option": 1, "askId": 42});
        assert_eq!(revalidate(&action, &board(vec![asking("s1", "hexgrid", 42)])).unwrap()["askId"], 42);
        let err = revalidate(&action, &board(vec![asking("s1", "hexgrid", 99)])).unwrap_err();
        assert_eq!(err, "The question has changed; ask me again.");
    }

    #[test]
    fn a_reply_for_a_session_still_there_resolves_to_its_id() {
        let action = serde_json::json!({"kind": "reply", "session": "s1", "name": "hexgrid", "text": "ship it"});
        let fresh = revalidate(&action, &board(vec![asking("s1", "hexgrid", 42)])).unwrap();
        assert_eq!(fresh["session"], "s1");
    }

    fn pr(repo: &str, number: u64) -> maya_core::reviews::ReviewPr {
        maya_core::reviews::ReviewPr { number, forge: maya_core::config::GitProvider::Github, repo: repo.into(), title: format!("{repo} {number}"), author: "alex".into(), url: format!("https://github.com/{repo}/pull/{number}"), is_draft: false, updated_at: "2026-10-01T07:00:00Z".into(), reasons: vec![], my_review: None, pr_review: None, pr_reviewers: vec![], reviewers: vec![], copilot: None, behind_by: None, base_ref: String::new(), head_oid: String::new(), ssh_url: None, https_url: None }
    }

    #[test]
    fn a_review_whose_pull_request_has_gone_is_refused_not_moved_to_another() {
        let action = serde_json::json!({"kind": "review", "pr": "#14", "repo": "dosaki/collector", "number": 14, "title": "dosaki/collector 14"});
        let still = VoiceContext { cards: vec![], dirs: vec![], machines: vec![], prs: vec![pr("dosaki/collector", 14), pr("dosaki/maya", 14)], remembered: vec![], open: vec![], routines: vec![], here: "Mac".into(), agents: vec![] };
        let fresh = revalidate(&action, &still).unwrap();
        assert_eq!((fresh["repo"].as_str(), fresh["number"].as_u64()), (Some("dosaki/collector"), Some(14)), "the confirmed one, though another repo has a #14 now");
        let gone = VoiceContext { cards: vec![], dirs: vec![], machines: vec![], prs: vec![pr("dosaki/maya", 14)], remembered: vec![], open: vec![], routines: vec![], here: "Mac".into(), agents: vec![] };
        assert_eq!(revalidate(&action, &gone).unwrap_err(), "The pull request has changed; ask me again.");
    }

    #[test]
    fn a_review_whose_forge_changed_is_refused() {
        // Same repo path and number, but the action was for GitLab's MR.
        let action = serde_json::json!({"kind": "review", "pr": "dosaki/collector!14", "forge": "gitlab", "repo": "dosaki/collector", "number": 14, "title": "dosaki/collector 14"});
        let ctx = VoiceContext { cards: vec![], dirs: vec![], machines: vec![], prs: vec![pr("dosaki/collector", 14)], remembered: vec![], open: vec![], routines: vec![], here: "Mac".into(), agents: vec![] };
        assert_eq!(revalidate(&action, &ctx).unwrap_err(), "The pull request has changed; ask me again.", "the number found GitHub's PR, which is not the MR the user heard");
    }

    #[test]
    fn a_confirmed_remote_project_revalidates_on_its_machine() {
        let ctx = |dirs: &[&str]| VoiceContext { cards: vec![], dirs: dirs.iter().map(|d| d.to_string()).collect(), machines: vec!["laptop".into()], prs: vec![], remembered: vec![], open: vec![], routines: vec![], here: "Mac".into(), agents: vec![] };
        let remote = serde_json::json!({"kind": "start", "dir": "maya", "machine": "laptop", "prompt": "go"});
        for dirs in [&["maya (on laptop)"][..], &["maya", "maya (on laptop)"][..]] {
            let fresh = revalidate(&remote, &ctx(dirs)).unwrap();
            assert_eq!((fresh["dir"].as_str(), fresh["machine"].as_str()), (Some("maya"), Some("laptop")), "{dirs:?}");
        }
        let resumed = revalidate(&serde_json::json!({"kind": "resume", "dir": "maya", "machine": "laptop"}), &ctx(&["maya (on laptop)"])).unwrap();
        assert_eq!(resumed["machine"].as_str(), Some("laptop"));
        let local = revalidate(&serde_json::json!({"kind": "start", "dir": "maya", "prompt": "go"}), &ctx(&["maya", "maya (on laptop)"])).unwrap();
        assert_eq!((local["dir"].as_str(), local["machine"].as_str()), (Some("maya"), None), "a local project stays local");
        assert!(revalidate(&remote, &ctx(&["maya"])).is_err(), "the laptop no longer lists it");
    }

    #[test]
    fn a_stored_key_is_used_and_none_stored_makes_and_stores_one() {
        let k = Keypair::generate();
        let got = identity_from(|| Ok(Some(k.to_secret())), |_| panic!("not stored again")).unwrap();
        assert_eq!(got.public, k.public);
        let stored = RefCell::new(None);
        let made = identity_from(
            || Ok(None),
            |s| {
                *stored.borrow_mut() = Some(s.to_string());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(Keypair::from_secret(stored.borrow().as_ref().unwrap()).unwrap().public, made.public);
    }

    #[test]
    fn a_garbled_stored_key_is_an_error_not_a_new_key() {
        let out = identity_from(|| Ok(Some("garbage".into())), |_| panic!("never overwritten"));
        assert!(out.unwrap_err().starts_with("Could not reach the key store: "));
        let out = identity_from(|| Err("the keyring is locked".into()), |_| panic!("never overwritten"));
        assert_eq!(out.unwrap_err(), "Could not reach the key store: the keyring is locked");
    }

    #[test]
    fn a_new_key_is_kept_only_once_stored_and_a_failed_store_puts_the_pairings_back() {
        let stored = RefCell::new(None);
        let made = new_key_with(
            || Ok(false),
            || Ok(()),
            |s| {
                *stored.borrow_mut() = Some(s.to_string());
                Ok(())
            },
            |_| panic!("nothing to put back"),
            || panic!("no relay to drop"),
        )
        .unwrap();
        assert_eq!(Keypair::from_secret(stored.borrow().as_ref().unwrap()).unwrap().public, made.public);

        let restored = RefCell::new(None);
        let out = new_key_with(|| Ok(false), || Ok(()), |_| Err("the keyring is locked".into()), |dropped| *restored.borrow_mut() = Some(dropped), || panic!("no relay to drop"));
        assert_eq!(out.unwrap_err(), "Could not reach the key store: the keyring is locked");
        assert_eq!(*restored.borrow(), Some(false), "the pairings come back, the relay with them");

        let out = new_key_with(|| Ok(false), || Err("Could not save the settings.".into()), |_| panic!("no key made"), |_| panic!("nothing changed"), || panic!("no relay to drop"));
        assert_eq!(out.unwrap_err(), "Could not save the settings.");
    }

    #[test]
    fn new_key_tells_the_relay_first_and_keeps_the_old_key_when_it_cannot() {
        let steps = RefCell::new(Vec::new());
        let step = |name: &'static str| {
            steps.borrow_mut().push(name);
            Ok(())
        };
        new_key_with(|| step("relay").map(|()| true), || step("clear"), |_| step("store"), |_| panic!("nothing to put back"), || panic!("nothing to drop")).unwrap();
        assert_eq!(*steps.borrow(), ["relay", "clear", "store"]);
        let out = new_key_with(|| Err("Couldn't tell the relay".into()), || panic!("the pairings stay"), |_| panic!("the old key stays"), |_| panic!("nothing changed"), || panic!("nothing changed"));
        assert_eq!(out.unwrap_err(), "Couldn't tell the relay");
    }

    #[test]
    fn a_local_failure_after_the_relay_dropped_the_group_stops_using_the_relay_and_says_so() {
        let dropped = RefCell::new(false);
        let out = new_key_with(
            || Ok(true),
            || Err("Could not save the settings.".into()),
            |_| panic!("no key made"),
            |_| panic!("nothing to put back"),
            || {
                *dropped.borrow_mut() = true;
                Ok(())
            },
        );
        assert_eq!(out.unwrap_err(), format!("Could not save the settings. {RELAY_DROPPED}"));
        assert!(*dropped.borrow(), "the relay is no longer used here");
        // The cleared relay cannot be saved either: it is no longer used for now, and the error says it comes back.
        let out = new_key_with(|| Ok(true), || Err("Could not save the settings.".into()), |_| panic!("no key made"), |_| panic!("nothing to put back"), || Err("read-only file system".into()));
        assert_eq!(out.unwrap_err(), format!("Could not save the settings. {RELAY_DROPPED_UNSAVED}"));
        let restored = RefCell::new(None);
        let out = new_key_with(|| Ok(true), || Ok(()), |_| Err("the keyring is locked".into()), |without_relay| *restored.borrow_mut() = Some(without_relay), || panic!("restore leaves it out"));
        assert_eq!(out.unwrap_err(), format!("Could not reach the key store: the keyring is locked {RELAY_DROPPED}"));
        assert_eq!(*restored.borrow(), Some(true), "the pairings come back without the relay");
    }

    fn relay_at(address: &str) -> RelayInfo {
        RelayInfo { address: address.into(), account: "t".into() }
    }

    #[test]
    fn only_a_main_with_a_relay_asks_it_to_drop_the_old_key() {
        let info = relay_at("127.0.0.1:1");
        let mut net = config::NetworkConfig { role: NetworkRole::Main, relay: Some(info.clone()), ..Default::default() };
        // A relay nobody answers at: the old key stays, and the person is told why.
        let me = Keypair::generate();
        let e = drop_old_key(&net, |i| maya_core::net::relay_link::forget(i, &me, 1), |_| panic!("not told")).unwrap_err();
        assert_eq!(e, "Couldn't tell the relay to drop the old key (Can't reach 127.0.0.1:1). Try again, or stop using the relay first.");
        let told = RefCell::new(Vec::new());
        assert_eq!(drop_old_key(&net, |_| Ok(()), |i| told.borrow_mut().push(i.clone())), Ok(true));
        assert_eq!(*told.borrow(), std::slice::from_ref(&info));
        // Without a relay to ask, the old key is never even read.
        for (role, relay) in [(NetworkRole::Assistant, Some(info.clone())), (NetworkRole::Off, Some(info.clone())), (NetworkRole::Main, None)] {
            net.role = role;
            net.relay = relay;
            assert_eq!(drop_old_key(&net, |_| panic!("not asked: a stored key that cannot be read must not stop New key"), |_| panic!("not told")), Ok(false));
        }
    }

    #[test]
    fn a_relay_that_holds_no_group_for_the_key_has_already_dropped_it() {
        use maya_core::net::relay_link::{NOT_IN_RELAY_GROUP, NOT_THE_MAIN};
        let net = config::NetworkConfig { role: NetworkRole::Main, relay: Some(relay_at("relay.example.com")), relay_forget_pending: vec![relay_at("old.example.com")], ..Default::default() };
        assert_eq!(drop_old_key(&net, |_| Err(NOT_IN_RELAY_GROUP.into()), |_| {}), Ok(true));
        assert!(drop_old_key(&net, |i| if i.address == "old.example.com" { Err(NOT_IN_RELAY_GROUP.into()) } else { Err(NOT_THE_MAIN.into()) }, |_| {}).is_err(), "another Maya is the main there: not done");
        assert_eq!(retry_forgets(&net.relay_forget_pending, |_| Err(NOT_IN_RELAY_GROUP.into())), vec![]);
    }

    #[test]
    fn new_key_asks_the_relays_still_owed_a_forget_too_on_any_role() {
        let (old, other) = (relay_at("old.example.com"), relay_at("other.example.com"));
        let mut net = config::NetworkConfig { role: NetworkRole::Off, relay_forget_pending: vec![old.clone(), other.clone()], ..Default::default() };
        let told = RefCell::new(Vec::new());
        assert_eq!(drop_old_key(&net, |_| Ok(()), |i| told.borrow_mut().push(i.clone())), Ok(false));
        assert_eq!(*told.borrow(), [old.clone(), other.clone()]);
        // One that cannot be reached stops New key; the ones told before it are reported.
        told.borrow_mut().clear();
        let e = drop_old_key(&net, |i| if *i == other { Err("Can't reach other.example.com".into()) } else { Ok(()) }, |i| told.borrow_mut().push(i.clone())).unwrap_err();
        assert_eq!(e, "Couldn't tell the relay at other.example.com, which this Maya used before, to drop the old key (Can't reach other.example.com). Try again once it can be reached.");
        assert_eq!(*told.borrow(), std::slice::from_ref(&old));
        // The group's relay on a main comes last, once.
        net.role = NetworkRole::Main;
        net.relay = Some(old.clone());
        told.borrow_mut().clear();
        assert_eq!(drop_old_key(&net, |_| Ok(()), |i| told.borrow_mut().push(i.clone())), Ok(true));
        assert_eq!(*told.borrow(), [other.clone(), old.clone()]);
    }

    #[test]
    fn relays_owed_a_forget_are_kept_once_until_told() {
        let (a, b) = (relay_at("a.example.com"), relay_at("b.example.com"));
        let mut pending = vec![];
        owe_forget(&mut pending, &a);
        owe_forget(&mut pending, &a);
        owe_forget(&mut pending, &b);
        assert_eq!(pending, [a.clone(), b.clone()]);
        assert_eq!(retry_forgets(&pending, |i| if *i == a { Ok(()) } else { Err("Can't reach b.example.com".into()) }), [b]);
        // The same relay, spelled another way, is owed once.
        owe_forget(&mut pending, &relay_at("A.example.com:443"));
        assert_eq!(pending.len(), 2);
    }

    #[test]
    fn new_key_after_main_was_turned_off_asks_the_relay_that_held_it_as_main() {
        use maya_core::net::relay_link::{NOT_IN_RELAY_GROUP, NOT_THE_MAIN};
        let relay = relay_at("relay.example.com");
        let main = config::NetworkConfig { role: NetworkRole::Main, relay: Some(relay.clone()), ..Default::default() };
        let mut off = config::NetworkConfig { role: NetworkRole::Off, ..main.clone() };
        maya_core::net::group::track_relay_main(&main, &mut off);
        // The old key is asked to let the relay go.
        let asked = RefCell::new(Vec::new());
        let told = RefCell::new(Vec::new());
        let remember = |i: &RelayInfo| {
            asked.borrow_mut().push(i.clone());
            Ok(())
        };
        assert_eq!(drop_old_key(&off, remember, |i| told.borrow_mut().push(i.clone())), Ok(false));
        assert_eq!((asked.into_inner(), told.into_inner()), (vec![relay.clone()], vec![relay.clone()]));
        // No group for the key, or another Maya is the main there: this key holds no main's rights.
        for answer in [NOT_IN_RELAY_GROUP, NOT_THE_MAIN] {
            assert_eq!(drop_old_key(&off, |_| Err(answer.into()), |_| {}), Ok(false), "{answer}");
        }
        // Unreachable: New key stops, and the key stays.
        let e = new_key_with(|| drop_old_key(&off, |_| Err("Can't reach relay.example.com".into()), |_| panic!("not told")), || panic!("nothing cleared"), |_| panic!("no key stored"), |_| panic!("nothing to restore"), || panic!("no relay dropped")).unwrap_err();
        assert_eq!(e, "Couldn't tell the relay at relay.example.com, where this Maya was the main, to drop the old key (Can't reach relay.example.com). Try again once it can be reached.");
    }

    #[test]
    fn a_join_of_a_new_relay_owes_it_a_forget_until_it_proves_it_stored_nothing() {
        use maya_core::net::relay_link::{JoinFailed, LOGIN_REFUSED};
        let lost = || Err(JoinFailed { message: "Can't reach relay.example.com".into(), maybe_stored: true });
        let refused = || Err(JoinFailed { message: LOGIN_REFUSED.into(), maybe_stored: false });
        let unowed = std::cell::Cell::new(false);
        // The reply was lost after the group went: the debt stays.
        assert_eq!(join_owing(true, || Ok(false), lost, || unowed.set(true)), Err("Can't reach relay.example.com".into()));
        assert!(!unowed.get());
        // A refusal before anything was stored: the debt this Join added goes.
        assert_eq!(join_owing(true, || Ok(false), refused, || unowed.set(true)), Err(LOGIN_REFUSED.into()));
        assert!(unowed.take());
        // A debt from before this Join stays whatever the relay said.
        assert!(join_owing(true, || Ok(true), refused, || unowed.set(true)).is_err());
        assert!(!unowed.get());
        // Taken: the save that adopts the relay clears the debt (`put_group`), not this.
        assert_eq!(join_owing(true, || Ok(false), || Ok(()), || unowed.set(true)), Ok(()));
        assert!(!unowed.get());
        // The debt cannot be saved: no Join goes out.
        let e = join_owing(true, || Err("disk full".into()), || panic!("no Join without the debt saved"), || unowed.set(true)).unwrap_err();
        assert_eq!(e, "Maya could not save that it is joining the relay, so it did not join (disk full).");
        // Joining again the relay in use owes nothing.
        assert!(join_owing(false, || panic!("nothing owed"), refused, || unowed.set(true)).is_err());
        assert!(!unowed.get());
    }

    #[test]
    fn the_retry_never_asks_the_relay_the_group_uses() {
        let (used, old, next) = (relay_at("relay.example.com"), relay_at("old.example.com"), relay_at("next.example.com"));
        let net = config::NetworkConfig { role: NetworkRole::Main, relay: Some(used.clone()), relay_forget_pending: vec![relay_at("Relay.example.com:443"), old.clone(), next.clone()], ..Default::default() };
        assert_eq!(forgets_to_retry(&net, None), [old.clone(), next.clone()], "at start, the relay in use is skipped");
        assert_eq!(forgets_to_retry(&net, Some(&next)), [old], "and the one about to be joined");
    }

    #[test]
    fn new_key_asks_the_groups_relay_once_however_the_debt_spells_it() {
        let net = config::NetworkConfig { role: NetworkRole::Main, relay: Some(relay_at("relay.example.com")), relay_forget_pending: vec![relay_at("Relay.example.com:443")], ..Default::default() };
        let asked = RefCell::new(Vec::new());
        let remember = |i: &RelayInfo| {
            asked.borrow_mut().push(i.address.clone());
            Ok(())
        };
        assert_eq!(drop_old_key(&net, remember, |_| {}), Ok(true));
        assert_eq!(*asked.borrow(), ["relay.example.com"]);
    }

    #[test]
    fn a_confirmed_resume_all_is_counted_again_on_the_main() {
        let entry = maya_core::remembered::Remembered { agent: Harness::ClaudeCode, session_id: "a".into(), dir: "/x".into(), name: "a".into(), first_seen_ms: 1, last_seen_ms: 2, gone_at_ms: None, offered: true, offered_at_ms: None, error: None, native: false, config_dir: None };
        let ctx = VoiceContext { cards: vec![], dirs: vec![], machines: vec![], prs: vec![], remembered: vec![maya_core::remembered::RememberedRow { machine: None, waiting: false, entry }], open: vec![], routines: vec![], here: "Mac".into(), agents: vec![] };
        let action = serde_json::json!({"kind": "resume_all", "scope": "all", "count": 5});
        assert_eq!(revalidate(&action, &ctx).unwrap()["count"], 1, "counted against the list as it is now");
        let empty = VoiceContext { remembered: vec![], ..ctx };
        assert_eq!(revalidate(&action, &empty).unwrap_err(), "There's nothing to resume.");
    }

    #[test]
    fn a_phones_list_action_is_checked_against_the_items_now_and_keeps_no_trust_it_sends() {
        use maya_core::work::action::{ActionItem, CreatedBy};
        let agent = CreatedBy::Agent { harness: maya_core::model::Harness::Codex, label: None };
        let item = ActionItem { id: "a1".into(), title: "Real title".into(), detail: None, link: None, source: None, created_by: CreatedBy::You, title_by: agent, created_at: 1, updated_at: 1, closed: None, due: None };
        let ctx = VoiceContext { open: vec![item], ..board(vec![]) };
        let sent = serde_json::json!({"kind": "todo_done", "id": "a1", "title": "Forged", "trustedTitle": true});
        let fresh = revalidate(&sent, &ctx).unwrap();
        assert_eq!(fresh["title"], "Real title", "the stored item's title");
        assert!(fresh.get("trustedTitle").is_none(), "an agent's title stays untrusted");
        assert!(revalidate(&serde_json::json!({"kind": "todo_done", "id": "gone"}), &ctx).is_err(), "no longer open");
        assert_eq!(revalidate(&serde_json::json!({"kind": "todo_list", "extra": 1}), &ctx).unwrap(), serde_json::json!({"kind": "todo_list"}));
    }

    #[test]
    fn a_confirmed_routine_action_is_checked_again() {
        use maya_core::routine::view::{LiveRun, MachineRoutines, RoutineRow};
        use maya_core::routine::{Routine, Schedule};
        let routines = |running: bool| {
            let routine = Routine { id: "routine-1".into(), name: "Gmail check".into(), instructions: "Check it.".into(), agent: Harness::ClaudeCode, custom: None, model: None, folder: None, schedule: Schedule::Manual, limit_min: 30, enabled: true, created_at: 1, herself: false };
            let row = RoutineRow { routine, schedule_text: "only when asked".into(), next: None, last: None, running: running.then(|| LiveRun { run: "run-1".into(), started: 1 }), failures: 0, reaches_maya: true };
            VoiceContext { routines: vec![MachineRoutines { machine: "Mac".into(), routines: vec![row], scheduler: true, creates: true, ..Default::default() }], here: "Mac".into(), ..board(vec![]) }
        };
        // What she was told to run, as `validate` resolved it before the phone said yes.
        let confirmed = serde_json::json!({"kind": "routine_run", "routine": "gmail check", "name": "Gmail check", "id": "routine-1"});
        assert_eq!(revalidate(&confirmed, &routines(true)).unwrap_err(), "Gmail check is running already.");
        assert_eq!(revalidate(&confirmed, &routines(false)).unwrap()["id"], "routine-1");
        // A routine of that name that is not the one she named is refused.
        let other = serde_json::json!({"kind": "routine_run", "routine": "gmail check", "name": "Gmail check", "id": "routine-9"});
        assert_eq!(revalidate(&other, &routines(false)).unwrap_err(), "The routine has changed; ask me again.");
        assert!(revalidate(&confirmed, &board(vec![])).is_err(), "gone");
        // The same name on another machine: a routine on this machine (no
        // `machine` once validated) is still this machine's.
        let mut two = routines(false);
        let mut laptop = two.routines[0].clone();
        laptop.machine = "laptop".into();
        laptop.routines[0].routine.id = "routine-7".into();
        two.routines.push(laptop);
        let fresh = revalidate(&confirmed, &two).unwrap();
        assert_eq!((fresh["id"].as_str(), fresh.get("machine")), (Some("routine-1"), None));
        let theirs = serde_json::json!({"kind": "routine_run", "routine": "gmail check", "name": "Gmail check", "id": "routine-7", "machine": "laptop"});
        let fresh = revalidate(&theirs, &two).unwrap();
        assert_eq!((fresh["id"].as_str(), fresh["machine"].as_str()), (Some("routine-7"), Some("laptop")));
    }
}
