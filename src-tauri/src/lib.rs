pub use maya_core::{actions, answer, antigravity, attachments, codex, config, context, deployments, events, foreign, grok, hook_install, inbox, interpreter, kiro, launch, log, mcp_install, model, net, notify, opencode, pr, registry, resume, reviews, state, store, terminal, transcript, tty, wake, watcher};

pub mod badge;
#[cfg(target_os = "macos")]
pub mod dock;
pub mod ear;
#[cfg(target_os = "macos")]
pub mod focus;
pub mod listener;
pub mod models;
pub mod native;
mod quit_guard;
pub mod net_app;
mod brain_app;
mod brain_ask;
mod brain_route;
mod native_app;
mod remembered_app;
mod routines_app;
#[cfg(target_os = "macos")]
pub mod terminal_app;
#[cfg(target_os = "macos")]
pub mod terminal_iterm;
#[cfg(target_os = "linux")]
pub mod terminal_linux;
#[cfg(windows)]
pub mod terminal_win;
pub mod updater;
mod whats_new_app;
mod work_items_app;
mod work_app;
pub mod git;
pub mod keystore;
mod last_sent;
pub mod voice;

/// This platform's terminal: `TERMINAL`, `open_terminal_with` and `focus_pid`.
#[cfg(target_os = "macos")]
pub(crate) use terminal_app as term;
#[cfg(windows)]
pub(crate) use terminal_win as term;
#[cfg(target_os = "linux")]
pub(crate) use terminal_linux as term;

/// This platform's terminal with Maya's own in front of it, as the core's seam.
fn terminal() -> &'static dyn terminal::Terminal {
    &*native::route::TERMINAL
}

/// Where Settings says new sessions open: read on each use, so a change
/// counts at once. Terminal when there is no choice or it cannot be read.
fn saved_new_session_terminal() -> config::NewSessionTerminal {
    config::load(&maya_core::claude_dir().join("maya/config.json")).new_session_terminal
}

/// Where a new session opens now: the terminal picked for this thread's open,
/// else where Settings says.
pub(crate) fn new_session_terminal() -> config::NewSessionTerminal {
    native::route::picked().unwrap_or_else(saved_new_session_terminal)
}

/// Runs `f` (an open) in the terminal `pick` names, when it names one this
/// machine has; refuses before anything opens when it does not. Settings is
/// read here directly, so the check sees this machine's own choice.
pub(crate) fn open_with_pick<T>(pick: Option<config::NewSessionTerminal>, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    maya_core::terminal_choice::check_pick(pick, &maya_core::terminal_choice::local(saved_new_session_terminal()), "this machine")?;
    native::route::with_terminal(pick, f)
}

/// Opens an http(s) URL in the default browser.
#[cfg(target_os = "macos")]
fn open_in_browser(url: &str) -> Result<(), String> {
    let ok = std::process::Command::new("open").arg(url).status().map_err(|e| format!("could not open the browser: {e}"))?;
    if ok.success() {
        Ok(())
    } else {
        Err("The browser refused to open the link.".into())
    }
}

/// Opens an http(s) URL in the default browser. The URL is one argument to
/// `xdg-open`; no shell reads it. A browser started here outlives Maya, so
/// it starts without the AppImage's environment.
#[cfg(target_os = "linux")]
fn open_in_browser(url: &str) -> Result<(), String> {
    let mut cmd = std::process::Command::new("xdg-open");
    maya_core::launch::scrub_appimage_env(&mut cmd);
    let ok = cmd.arg(url).stdin(std::process::Stdio::null()).status().map_err(|e| format!("could not open the browser: {e}"))?;
    if ok.success() {
        Ok(())
    } else {
        Err("The browser refused to open the link.".into())
    }
}

/// Opens an http(s) URL in the default browser. ShellExecute takes the URL
/// as one argument; no shell reads it, so `&` and the like stay literal.
#[cfg(windows)]
fn open_in_browser(url: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("open"), wide(url));
    // SAFETY: NUL-terminated strings that outlive the call.
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    // Values above 32 mean success.
    if r as isize > 32 {
        Ok(())
    } else {
        Err("The browser refused to open the link.".into())
    }
}

use config::Config;
use listener::VoiceState;
use maya_core::agents;
use maya_core::config::GitProvider;
use maya_core::net::routing::{agents_reply, check_remote_agent, check_remote_resume, check_remote_start, check_remote_terminal, check_remote_worktree, machines_of, remote_attachments, AgentsReply, MachineInfo, ROUTE_TIMEOUT};
use model::{Card, Harness};
use net::merge;
use net::protocol::CommandKind;
use net::server::Notify;
use net::{NetChange, NetworkStatus};
use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use store::{now_ms, Store};
use tauri::{AppHandle, Emitter, Manager, State as TauriState};

/// A remote session's machine, when this Maya is the main and the session
/// belongs to one of its connected assistants; else `None` for a local one.
/// A live local session with the id wins, as it does on the board.
pub(crate) fn remote_machine_of(state: &AppState, session_id: &str) -> Option<String> {
    let local_ids = state.store.lock().unwrap().live_session_ids();
    merge::route(&local_ids, &remote_boards(state), session_id, now_ms())
}

/// Sends `kind` to `machine` and discards its (empty) result.
fn route_done(app: &AppHandle, machine: &str, kind: CommandKind) -> Result<(), String> {
    net_app::send_command(app, machine, kind, ROUTE_TIMEOUT).map(|_| ())
}

/// Sends `kind` to `machine` and deserialises its result into `T`.
fn route_data<T: for<'de> serde::Deserialize<'de>>(app: &AppHandle, machine: &str, kind: CommandKind) -> Result<T, String> {
    let value = net_app::send_command(app, machine, kind, ROUTE_TIMEOUT)?;
    let value = value.ok_or("The assistant sent no result.")?;
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// Builds the `Start` command a "+" dialog on a remote machine sends.
fn start_kind_for(dir: Option<String>, prompt: String, options: launch::LaunchOptions) -> CommandKind {
    CommandKind::Start { dir, prompt, options }
}

#[tauri::command(async)]
fn list_machines(state: TauriState<AppState>) -> Vec<MachineInfo> {
    machines_of(&network_status_of(&state))
}

pub struct AppState {
    pub store: Mutex<Store>,
    pub notifier: Mutex<notify::Notifier>,
    pub reviews: Mutex<ReviewState>,
    /// The Work Items tab. Lock rule: never held across a network call, and never with another lock.
    pub work_items: Mutex<work_items_app::WorkItemsState>,
    /// Held while the started issues' file is read, changed and written, so
    /// there is one writer at a time (see `work_items_app::update_started`).
    /// Lock rule: never held across a network call, and never with another lock.
    pub started_file: Mutex<()>,
    /// Who each service's token belongs to, for Start. Lock rule: never held
    /// across a network call, and never with another lock.
    pub forge_me: Mutex<work_items_app::MeCache>,
    /// Who the Coral token belongs to, and the `git_generation` it was asked
    /// under. Lock rule: never held across a network call, and never with another lock.
    pub coral_me: Mutex<Option<(u64, maya_core::work_items::coral::CoralMe)>>,
    /// Lock rule: never held across a network call, and never with another lock.
    pub deployments: Mutex<DeploymentState>,
    pub deployment_repos: Mutex<deployments::ApprovalRepos>,
    pub pr_notifier: Mutex<reviews::PrNotifier>,
    pub voice: Mutex<VoiceState>,
    /// One conversation for voice and Chat. Lock rule: never held with the
    /// voice or store lock.
    pub chat: Mutex<maya_core::brain::chat::ChatLog>,
    /// The batch Maya announced and runs once its window has passed.
    pub window: Mutex<maya_core::window::Window>,
    /// Her resident session. Lock rule: never held with another lock (see `brain_app`).
    pub(crate) brain: Mutex<brain_app::BrainState>,
    /// Lock order: `network`, then the server's own mutex, then `store`.
    pub network: Mutex<net::NetworkState>,
    /// My Work: the action items and the To do lists. Lock rule: never held
    /// with another lock, nor across a network call, a banner or speech
    /// (see `work_app`).
    pub work: Mutex<work_app::WorkService>,
    /// Routines on this machine. Lock rule: never held with another lock,
    /// nor across spawning, waiting, a banner or speech (see `routines_app`).
    pub(crate) routines: Mutex<routines_app::RoutineService>,
    /// The other machines' routines and this machine's copy for them. Lock
    /// rule: never held with another lock, nor across a send, a banner or speech.
    pub(crate) routines_net: Mutex<routines_app::RoutinesNet>,
    /// The session list the window was last sent. Lock rule: never held with another lock.
    pub sessions_sent: Mutex<last_sent::LastSent>,
    /// This Maya's network key pair, read from the key store at first use.
    pub identity: Mutex<Option<std::sync::Arc<maya_core::net::identity::Keypair>>>,
    /// Held by Join, Join again, Stop using the relay, New key, Make main
    /// and the retry of owed forgets, across their calls to the relay and
    /// their config changes, so they run one at a time. Lock rule: taken
    /// first, before any other lock, and held across network calls.
    pub relay_ops: Mutex<()>,
    /// The assistant's requests to the main (Remove a device); the client
    /// attaches its connection to it. Holds its own mutex briefly.
    pub lane: std::sync::Arc<net::client::RequestLane>,
    /// Bumped whenever a Git setting or token changes, so a poll that began
    /// under the old settings can tell its answers are stale and drop them.
    pub git_generation: std::sync::atomic::AtomicU64,
    /// Whether `maya/config.json` existed when Maya started, before anything
    /// could save it: a brand-new install shows no What's new.
    pub config_existed: bool,
}

/// The server's line to the app: repaints the board, tells the page about
/// pairing and connections, and keeps the paired list in the config file.
pub(crate) struct TauriNetNotify {
    pub app: AppHandle,
}

impl TauriNetNotify {
    fn save_assistants(&self, f: impl FnOnce(&mut Vec<config::PairedAssistant>)) -> Result<(), String> {
        let state = self.app.state::<AppState>();
        let mut store = state.store.lock().unwrap();
        let path = store.config_path();
        save_paired(&path, &mut store.config, f)
    }
}

impl TauriNetNotify {
    /// The relay took the hand-over of Make main: it no longer holds this
    /// Maya's key as its main. Waits for the Make main that started it
    /// (`relay_ops`), which saved the release it owed first.
    fn handed_over(&self, info: &net::relay_proto::RelayInfo) {
        let state = self.app.state::<AppState>();
        let _turn = relay_turn(&state);
        if let Err(e) = update_config(&self.app, |c| c.network.relay_main_held.retain(|h| !h.same(info))) {
            log::line("network", format!("could not save that the relay at {} took the hand-over: {e}", info.address));
        }
    }

    /// Saves the group the server holds: its members, tombstones and version.
    fn save_group(&self, group: &net::group::GroupCopy, end_pair_again: bool) -> Result<(), String> {
        let state = self.app.state::<AppState>();
        let mut store = state.store.lock().unwrap();
        let path = store.config_path();
        save_network(&path, &mut store.config, |n| put_group(n, group, end_pair_again))
    }
}

/// Puts the group the server holds into `n`: its members, tombstones,
/// version and relay. When the relay changes, the relay the group leaves
/// is owed a forget in this same save, before any call to it, so no exit
/// or failure can lose that; the relay the group now uses is owed none.
/// Relays are compared as `RelayInfo::same` does: the same relay spelled
/// another way is no change.
fn put_group(n: &mut config::NetworkConfig, group: &net::group::GroupCopy, end_pair_again: bool) {
    if end_pair_again {
        n.pair_again = false;
    }
    n.assistants = group.members.clone();
    n.removed = group.removed.clone();
    n.group_version = group.version;
    if let Some(left) = n.relay.as_ref().filter(|left| !group.relay.as_ref().is_some_and(|used| used.same(left))) {
        net_app::owe_forget(&mut n.relay_forget_pending, left);
    }
    if let Some(used) = &group.relay {
        n.relay_forget_pending.retain(|p| !p.same(used));
    }
    n.relay = group.relay.clone();
    net::group::main_on_relay(n);
}

/// After asking `info` to forget the group: the debt goes once it did, or
/// found no group for the key; a failure leaves it.
fn settle_forget(pending: &mut Vec<net::relay_proto::RelayInfo>, info: &net::relay_proto::RelayInfo, answer: Result<(), String>) {
    if net_app::forgotten(answer).is_ok() {
        pending.retain(|p| !p.same(info));
    }
}

/// Changes the paired list with `f` and saves the config to `path`; the
/// config in memory changes only once the save succeeded. An assistant has
/// no paired list: a late save from the server this Maya just handed its
/// role away from would put the old list back, so it is skipped.
fn save_paired(path: &std::path::Path, config: &mut Config, f: impl FnOnce(&mut Vec<config::PairedAssistant>)) -> Result<(), String> {
    save_network(path, config, |n| f(&mut n.assistants))
}

/// `save_paired` for a change to any of the network fields the server owns.
fn save_network(path: &std::path::Path, config: &mut Config, f: impl FnOnce(&mut config::NetworkConfig)) -> Result<(), String> {
    if config.network.role == config::NetworkRole::Assistant {
        log::line("network", "not saving the paired assistants: this Maya is an assistant now");
        return Ok(());
    }
    let mut next = config.clone();
    f(&mut next.network);
    if let Err(e) = config::save(path, &next) {
        log::line("network", format!("could not save the paired assistants: {e}"));
        return Err(format!("Could not save the paired assistants: {e}"));
    }
    *config = next;
    Ok(())
}

impl Notify for TauriNetNotify {
    fn board_changed(&self) {
        refresh_and_emit(&self.app);
        // A link that went down turns its machine's routines away.
        routines_app::network_changed(&self.app);
    }

    fn routines_changed(&self) {
        routines_app::network_changed(&self.app);
    }

    fn board_seeded(&self, cards: &[Card]) {
        self.app.state::<AppState>().notifier.lock().unwrap().seed(cards);
    }

    fn status_changed(&self, status: NetworkStatus) {
        let mut status = status;
        status.with_config(&self.app.state::<AppState>().store.lock().unwrap().config.network);
        let _ = self.app.emit("network", &status);
    }

    fn paired(&self, _assistant: &config::PairedAssistant, group: &net::group::GroupCopy) -> Result<(), String> {
        // The group holds the pairing (a machine pairing again keeps its
        // entry and its place). A new pairing also ends "pair again": the
        // dropped ones are being redone.
        self.save_group(group, true)
    }

    fn paired_list_changed(&self, group: &net::group::GroupCopy) -> Result<(), String> {
        self.save_group(group, false)
    }

    fn request(&self, machine: Option<&str>, request: net::protocol::Request) -> Result<Option<serde_json::Value>, String> {
        net_app::serve_request(&self.app, machine, request)
    }

    fn main_caps(&self) -> Vec<String> {
        // Voice needs Maya's agent on this machine to interpret.
        let pick = self.app.state::<AppState>().store.lock().unwrap().config.brain_pick();
        let voice = pick.program().is_ok();
        // A main always runs a brain, so it always has Chat to give.
        let mut caps = vec![net::protocol::CAP_CHAT.to_string()];
        if voice {
            caps.push(net::protocol::CAP_VOICE.to_string());
        }
        caps.push(net::protocol::CAP_PICK_TERMINAL.to_string());
        // My Work: action items and deployment answers from any member.
        caps.push(net::protocol::CAP_WORK.to_string());
        // A custom agent's start: on this machine, or relayed to one that can.
        caps.push(net::protocol::CAP_CUSTOM_AGENTS.to_string());
        // A custom agent's resume: on this machine, or relayed to one that can.
        caps.push(net::protocol::CAP_CUSTOM_RESUME.to_string());
        // Routines: any member's request on a machine's routines, through this main.
        caps.push(net::protocol::CAP_ROUTINES.to_string());
        // Images: this main answers `Image` (a session's, for the phone) and `ChatImage` (its Chat's), read from its own disk.
        caps.push(net::protocol::CAP_IMAGES.to_string());
        // Replies: this main answers `Replies` for the phone, from its own sessions' transcripts or relayed.
        caps.push(net::protocol::CAP_REPLIES.to_string());
        caps
    }
    fn live_terms(&self) -> Option<std::sync::Arc<dyn net::live::LiveTerms>> {
        // Asked once, when the server starts.
        Some(std::sync::Arc::new(crate::native::live_terms::NativeTerms::new(self.app.clone())))
    }
    fn relay_handed_over(&self, info: &net::relay_proto::RelayInfo) {
        self.handed_over(info);
    }
}

/// The assistants' last snapshots when this Maya is the main; else none.
pub(crate) fn remote_boards(state: &AppState) -> Vec<merge::RemoteBoard> {
    let server = state.network.lock().unwrap().server.clone();
    server.map(|s| s.boards()).unwrap_or_default()
}

/// The runs waiting for the user's approval or queued behind another run,
/// and why the last check failed.
#[derive(Default, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentState {
    pub runs: Vec<deployments::DeploymentRun>,
    /// Rows the user dismissed: still waiting, left to someone else.
    pub dismissed: Vec<deployments::DeploymentRun>,
    /// The last check failed, or GitHub has no token; the runs are the last good ones.
    pub error: Option<String>,
    /// GitHub is switched off.
    pub off: bool,
    /// An assistant leaves this to its main.
    pub assistant: bool,
    pub fetched_at: Option<u64>,
}

/// The last PR list fetched, and why a forge could not be asked.
#[derive(Default, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewState {
    pub prs: Vec<reviews::ReviewPr>,
    /// One line per forge whose last check failed or that has no token.
    pub errors: Vec<maya_core::forge::ForgeError>,
    /// Neither GitHub nor GitLab is switched on.
    pub off: bool,
    pub fetched_at: Option<u64>,
}

pub(crate) fn poll_reviews(app: &AppHandle) {
    let generation = app.state::<AppState>().git_generation.load(std::sync::atomic::Ordering::SeqCst);
    let conns = app.state::<AppState>().store.lock().unwrap().config.git_connections();
    let (forges, missing) = git::forges(&conns);
    let off = forges.is_empty() && missing.is_empty();
    let fetched = reviews::fetch(&forges, git::http());
    for f in &fetched {
        if let Err(e) = &f.result {
            log::line("app", format!("pull requests: {}: {e}", f.forge.label()));
        }
    }
    let answered: Vec<_> = fetched.iter().filter(|f| f.result.is_ok()).map(|f| f.forge).collect();
    let state = app.state::<AppState>();
    let decided;
    let snapshot = {
        let mut r = state.reviews.lock().unwrap();
        if state.git_generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
            log::line("app", "pull requests: the Git settings changed during the check; its answers are dropped");
            return;
        }
        let (prs, errors) = reviews::combine(&r.prs, fetched, missing);
        decided = state.pr_notifier.lock().unwrap().take_changes(&prs, &answered);
        r.prs = prs;
        r.errors = errors;
        r.off = off;
        r.fetched_at = Some(now_ms());
        r.clone()
    };
    // Announced with no lock held: the banner and the voice take a moment.
    announce_pr_reviews(app, &decided);
    let _ = app.emit("reviews", &snapshot);
    work_app::refresh(app);
}

impl DeploymentState {
    /// Every row, shown or dismissed, ordered.
    fn all_runs(&self) -> Vec<deployments::DeploymentRun> {
        deployments::order(self.runs.iter().chain(&self.dismissed).cloned().collect())
    }

    /// Sorts `all` into the shown and the dismissed rows.
    fn set_runs(&mut self, all: Vec<deployments::DeploymentRun>, dismissals: &[config::DismissedRun]) {
        (self.runs, self.dismissed) = deployments::split_dismissed(all, dismissals);
    }
}

/// Stores `next` as the deployments state and tells the page.
fn publish_deployments(app: &AppHandle, next: DeploymentState) {
    *app.state::<AppState>().deployments.lock().unwrap() = next.clone();
    let _ = app.emit("deployments", &next);
    work_app::refresh(app);
}

pub(crate) fn poll_deployments(app: &AppHandle) {
    let state = app.state::<AppState>();
    let generation = state.git_generation.load(std::sync::atomic::Ordering::SeqCst);
    let (role, conns) = {
        let store = state.store.lock().unwrap();
        (store.config.network.role, store.config.git_connections())
    };
    if role == config::NetworkRole::Assistant {
        publish_deployments(app, DeploymentState { assistant: true, fetched_at: Some(now_ms()), ..Default::default() });
        return;
    }
    let conns: Vec<_> = conns.into_iter().filter(|c| c.provider == GitProvider::Github).collect();
    if !conns.iter().any(|c| c.enabled) {
        publish_deployments(app, DeploymentState { off: true, fetched_at: Some(now_ms()), ..Default::default() });
        return;
    }
    let (mut forges, missing) = git::forges(&conns);
    let Some(forge) = forges.pop() else {
        let mut next = state.deployments.lock().unwrap().clone();
        next.error = missing.first().map(|e| e.message.clone());
        next.off = false;
        next.assistant = false;
        next.fetched_at = Some(now_ms());
        publish_deployments(app, next);
        return;
    };
    let mut cache = state.deployment_repos.lock().unwrap().clone();
    let result = deployments::fetch(git::http(), &forge, &mut cache, now_ms());
    // The generation is checked under the lock that stores the result, so a settings change cannot slip in between.
    let mut current = state.deployments.lock().unwrap();
    if state.git_generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
        log::line("app", "deployments: the Git settings changed during the check; its answers are dropped");
        return;
    }
    *state.deployment_repos.lock().unwrap() = cache;
    let mut next = current.clone();
    match result {
        Ok(fetched) => {
            // Read and saved under the deployments lock, as a dismiss does, so neither undoes the other.
            let kept = {
                let mut store = state.store.lock().unwrap();
                let kept = deployments::keep_dismissed(&store.config.dismissed_deployments, &fetched.rows, &fetched.answered);
                if kept != store.config.dismissed_deployments {
                    let mut after = store.config.clone();
                    after.dismissed_deployments = kept.clone();
                    match config::save(&store.config_path(), &after) {
                        Ok(()) => store.config = after,
                        Err(e) => log::line("app", format!("deployments: could not forget the finished dismissed runs: {e}")),
                    }
                }
                kept
            };
            next.set_runs(fetched.rows, &kept);
            next.error = None;
        }
        Err(e) => {
            log::line("app", format!("deployments: GitHub check failed: {e}"));
            next.error = Some(format!("GitHub check failed: {e}"));
        }
    }
    next.off = false;
    next.assistant = false;
    next.fetched_at = Some(now_ms());
    *current = next.clone();
    drop(current);
    let _ = app.emit("deployments", &next);
    work_app::refresh(app);
}

/// A click on one of Maya's banners: her window comes forward and, for a
/// session's banner, the page opens that session.
fn banner_clicked(app: &AppHandle, click: &notify::BannerClick) {
    let (handle, click) = (app.clone(), click.clone());
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = handle.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        match click {
            notify::BannerClick::Session { session_id, machine } => {
                let _ = handle.emit("open-card", serde_json::json!({ "sessionId": session_id, "machine": machine }));
            }
            notify::BannerClick::MyWork => {
                let _ = handle.emit("open-tab", "mywork");
            }
            notify::BannerClick::Routines => {
                let _ = handle.emit("open-tab", "routines");
            }
            notify::BannerClick::Maya => {}
        }
    });
}

/// Banners (and the spoken line) for assigned PRs that were just approved
/// or had changes requested, under the same rules as a session's ask: under
/// a Focus mode the banner is left to macOS and nothing is said, muted it is
/// silent, and an assistant leaves it to its main.
fn announce_pr_reviews(app: &AppHandle, decided: &[reviews::ReviewPr]) {
    if decided.is_empty() {
        return;
    }
    let Some(a) = quiet_rules(app, |c| c.notify_on_pr_review, "pull request announcements") else { return };
    for pr in decided {
        let (title, subtitle, body) = reviews::pr_banner(pr);
        log::line("app", format!("pull request {title}: {subtitle}"));
        notify::banner(&title, &subtitle, &body, a.banner_sound, notify::BannerClick::Maya);
        if a.speak {
            if let Some(line) = reviews::pr_spoken_line(pr) {
                a.say(line);
            }
        }
    }
}

/// How an announcement is made now: whether it is spoken, with which
/// voices and how loud, and whether its banner plays a sound.
pub(crate) struct Announce {
    pub speak: bool,
    pub banner_sound: bool,
    voices: Vec<notify::RemoteVoice>,
    volume: u8,
}

impl Announce {
    /// Says `line` with the voices found for this announcement.
    pub(crate) fn say(&self, line: String) {
        notify::speak(notify::Utterance { volume: self.volume, ..notify::Utterance::new(line, self.voices.clone()) });
    }
}

/// The rules a session's ask is announced under, for any other banner:
/// nothing when `wanted` says its switch is off or this Maya is an
/// assistant (its main announces); under a Focus mode the banner is left
/// to macOS and nothing is said; muted, it is silent. Takes the store lock
/// briefly, and looks up the voices' keys after releasing it. `what` names
/// the announcements in the log line a Focus mode writes.
pub(crate) fn quiet_rules(app: &AppHandle, wanted: impl FnOnce(&Config) -> bool, what: &str) -> Option<Announce> {
    let (wanted, speak, muted, wanted_voices, assistant, volume) = {
        let state = app.state::<AppState>();
        let store = state.store.lock().unwrap();
        let c = &store.config;
        let chain = if c.speak_notifications && !c.muted { voices_wanted(c, store.claude_dir()) } else { vec![] };
        (wanted(c), c.speak_notifications, c.muted, chain, c.network.role == config::NetworkRole::Assistant, c.voice_loudness())
    };
    if !wanted || assistant {
        return None;
    }
    let focus = notify::focus_active();
    if focus {
        log::line("app", format!("focus mode is on: {what} stay silent"));
    }
    let (speak, banner_sound) = announcement(speak, muted, focus);
    let voices = if speak { voice_chain(wanted_voices) } else { vec![] };
    Some(Announce { speak, banner_sound, voices, volume })
}

/// How a reminder is announced: spoken only on the main (or a standalone
/// Maya), and only when voice is on, not muted and no Focus mode is on.
/// As `announcement`: speaking drops the banner's sound. Reminders ignore
/// `notify_on_awaiting` (the user asked for them by name).
fn reminder_announcement(assistant: bool, speak_on: bool, muted: bool, focus: bool) -> (bool, bool) {
    announcement(speak_on && !assistant, muted, focus)
}

/// The rules a reminder is announced under: as `quiet_rules`, but never
/// nothing, and never spoken on an assistant (its main speaks).
pub(crate) fn reminder_rules(app: &AppHandle) -> Announce {
    let (speak, muted, wanted_voices, assistant, volume) = {
        let state = app.state::<AppState>();
        let store = state.store.lock().unwrap();
        let c = &store.config;
        let assistant = c.network.role == config::NetworkRole::Assistant;
        let chain = if c.speak_notifications && !c.muted && !assistant { voices_wanted(c, store.claude_dir()) } else { vec![] };
        (c.speak_notifications, c.muted, chain, assistant, c.voice_loudness())
    };
    let focus = notify::focus_active();
    if focus && speak && !assistant {
        log::line("app", "focus mode is on: reminders are not spoken");
    }
    let (speak, banner_sound) = reminder_announcement(assistant, speak, muted, focus);
    let voices = if speak { voice_chain(wanted_voices) } else { vec![] };
    Announce { speak, banner_sound, voices, volume }
}

/// The lines kept for the Debug tab, oldest first.
#[tauri::command]
fn log_lines() -> Vec<log::Line> {
    log::lines()
}

/// Adds a line from swap, the formatted-replies page code, to the log; the
/// source is fixed, so the page cannot name its own.
#[tauri::command(async)]
fn log_line(text: String) {
    log::line("swap", log::page_text(&text));
}

/// Forgets the lines shown on the Debug tab; the file keeps everything.
#[tauri::command]
fn log_clear() {
    log::clear();
}

/// A saved custom agent, with a note when its sessions will not show on the board.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedCustomAgent {
    agent: maya_core::custom_agent::CustomAgent,
    note: Option<String>,
}

/// Checks the command in the user's shell, finds the config folder a Claude
/// Code alias sets, and saves the agent. The shell work runs outside any lock.
#[tauri::command(async)]
fn save_custom_agent(app: AppHandle, command: String, kind: Harness) -> Result<SavedCustomAgent, String> {
    use maya_core::custom_agent as ca;
    let command = command.trim().to_string();
    let shell = maya_core::program::custom_shell()?;
    ca::check_command(&shell, &command, ca::SHELL_TIMEOUT)?;
    let claude = app.state::<AppState>().store.lock().unwrap().claude_dir().to_path_buf();
    let found = if kind == Harness::ClaudeCode { ca::probe_config_dir(&shell, &command, ca::SHELL_TIMEOUT) } else { None };
    // The Claude dir itself is not kept: the board reads it anyway.
    let config_dir = ca::own_config_dir(found, &claude);
    let mut saved = None;
    let mut failed = None;
    update_config(&app, |c| match ca::add(c, &command, kind, config_dir, now_ms()) {
        Ok(a) => saved = Some(a),
        Err(e) => failed = Some(e),
    })?;
    match (saved, failed) {
        (Some(agent), _) => {
            // A folder of its own gets Maya's hooks when they are on in ~/.claude.
            let note = ca::usable_config_dir(&agent, &claude).and_then(|dir| {
                if !matches!(hook_install::status(&claude), Ok(true)) {
                    return None;
                }
                hook_install::install_in_folder(&dir)
                    .err()
                    .map(|e| format!("Maya could not add her hooks to {}: {e}", dir.display()))
            });
            Ok(SavedCustomAgent { agent, note })
        }
        (None, e) => Err(e.unwrap_or_else(|| "Could not save the agent.".to_string())),
    }
}

/// Deletes a custom agent, unless Maya's brain runs on it.
#[tauri::command(async)]
fn delete_custom_agent(app: AppHandle, id: String) -> Result<(), String> {
    let mut failed = None;
    update_config(&app, |c| {
        if let Err(e) = maya_core::custom_agent::remove(c, &id) {
            failed = Some(e);
        }
    })?;
    failed.map_or(Ok(()), Err)
}

/// Where this launch's log file is.
#[tauri::command(async)]
fn log_path(state: TauriState<AppState>) -> String {
    state.store.lock().unwrap().claude_dir().join("maya").join("maya.log").display().to_string()
}

#[tauri::command(async)]
fn list_whisper_models(state: TauriState<AppState>) -> Vec<models::ModelInfo> {
    let claude = state.store.lock().unwrap().claude_dir().to_path_buf();
    models::list(&claude)
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ModelProgress {
    id: String,
    received: u64,
    total: u64,
}

/// Downloads one model, reporting progress as `voice-model` events.
#[tauri::command(async)]
fn download_whisper_model(app: AppHandle, state: TauriState<AppState>, id: String) -> Result<(), String> {
    if models::is_in_flight(&id) {
        return Err("That model is already downloading.".into());
    }
    let claude = state.store.lock().unwrap().claude_dir().to_path_buf();
    log::line("app", format!("downloading whisper model {id}"));
    let handle = app.clone();
    let name = id.clone();
    models::download(&claude, &id, &move |received, total| {
        let _ = handle.emit("voice-model", ModelProgress { id: name.clone(), received, total });
    })
    .map(|_| {
        log::line("app", format!("whisper model {id} ready"));
        let config = state.store.lock().unwrap().config.clone();
        if listener::should_start_after_download(&config, &id) {
            log::line("app", "model downloaded; starting the listener");
            state.voice.lock().unwrap().failures = 0;
            let handle = app.clone();
            std::thread::spawn(move || {
                let _ = listener::start_listening(&handle);
            });
        }
    })
    .map_err(|e| {
        log::line("app", format!("whisper model {id}: {e}"));
        e
    })
}

#[tauri::command(async)]
fn remove_whisper_model(state: TauriState<AppState>, id: String) -> Result<(), String> {
    let (claude, in_use) = {
        let store = state.store.lock().unwrap();
        (store.claude_dir().to_path_buf(), store.config.recognizer == config::Recognizer::Builtin && store.config.whisper_model == id)
    };
    if in_use {
        return Err("That model is in use; pick another first.".into());
    }
    models::remove(&claude, &id)
}

/// The clones directory with `~` expanded, so the page can recognise review clones.
#[tauri::command(async)]
fn clones_dir(state: TauriState<AppState>) -> String {
    state.store.lock().unwrap().config.clones_dir_path().to_string_lossy().into_owned()
}

#[tauri::command(async)]
fn list_review_prs(state: TauriState<AppState>) -> ReviewState {
    state.reviews.lock().unwrap().clone()
}

#[tauri::command(async)]
fn list_deployments(state: TauriState<AppState>) -> DeploymentState {
    state.deployments.lock().unwrap().clone()
}

/// The environment ids of a listed run that waits for approval.
fn approval_environment_ids(runs: &[deployments::DeploymentRun], repo: &str, run_id: u64) -> Option<Vec<u64>> {
    runs.iter().find(|r| r.repo == repo && r.run_id == run_id).and_then(|r| match &r.wait {
        deployments::RunWait::Approval { environments } => Some(environments.iter().map(|e| e.id).collect()),
        deployments::RunWait::Blocked { .. } => None,
    })
}

/// The page to open for a listed run: its own, or the run blocking it.
fn deployment_url(runs: &[deployments::DeploymentRun], repo: &str, run_id: u64, blocker: bool) -> Option<String> {
    let run = runs.iter().find(|r| r.repo == repo && r.run_id == run_id)?;
    if !blocker {
        return Some(run.url.clone());
    }
    match &run.wait {
        deployments::RunWait::Blocked { by: Some(b) } => Some(b.url.clone()),
        _ => None,
    }
}

const DEPLOYMENT_GONE: &str = "That deployment is no longer waiting.";
const DEPLOYMENT_CHANGED: &str = "That deployment changed; check it again.";

/// Answers a waiting run, then looks at its repository again whatever GitHub
/// said, so the list shows what is true now. No lock is held across a call.
/// Only the environments the row showed are answered.
pub(crate) fn review_deployment_cmd(app: &AppHandle, repo: &str, run_id: u64, shown: &[u64], approve: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    let ids = approval_environment_ids(&state.deployments.lock().unwrap().runs, repo, run_id).ok_or(DEPLOYMENT_GONE)?;
    if !deployments::same_environments(shown, &ids) {
        return Err(DEPLOYMENT_CHANGED.to_string());
    }
    let conns: Vec<_> = state.store.lock().unwrap().config.git_connections().into_iter().filter(|c| c.provider == GitProvider::Github).collect();
    let (mut forges, missing) = git::forges(&conns);
    let forge = forges.pop().ok_or_else(|| missing.first().map(|e| e.message.clone()).unwrap_or_else(|| "GitHub is switched off.".to_string()))?;
    let answered = maya_core::forge::github::review_deployment(git::http(), &forge, repo, run_id, &ids, approve);
    if answered.is_ok() {
        work_app::answered(app, run_id, approve);
    }
    match deployments::check_repo(git::http(), &forge, repo) {
        Ok(fresh) => {
            let next = {
                let mut d = state.deployments.lock().unwrap();
                let all = deployments::replace_repo(&d.all_runs(), repo, fresh);
                let dismissals = state.store.lock().unwrap().config.dismissed_deployments.clone();
                d.set_runs(all, &dismissals);
                d.clone()
            };
            let _ = app.emit("deployments", &next);
            work_app::refresh(app);
        }
        Err(e) => log::line("app", format!("deployments: checking {repo} again failed: {e}")),
    }
    answered
}

#[tauri::command(async)]
fn deployment_approve(app: AppHandle, repo: String, run_id: u64, environment_ids: Vec<u64>) -> Result<(), String> {
    review_deployment_cmd(&app, &repo, run_id, &environment_ids, true)
}

#[tauri::command(async)]
fn deployment_reject(app: AppHandle, repo: String, run_id: u64, environment_ids: Vec<u64>) -> Result<(), String> {
    review_deployment_cmd(&app, &repo, run_id, &environment_ids, false)
}

/// Takes a listed run off the list, or puts a dismissed one back, without
/// telling GitHub anything: the run stays for someone else to answer.
fn dismiss_deployment_cmd(app: &AppHandle, repo: &str, run_id: u64, dismiss: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    let next = {
        let mut d = state.deployments.lock().unwrap();
        let all = d.all_runs();
        if !all.iter().any(|r| r.repo == repo && r.run_id == run_id) {
            return Err(DEPLOYMENT_GONE.to_string());
        }
        let dismissals = {
            let mut store = state.store.lock().unwrap();
            let mut after = store.config.clone();
            after.dismissed_deployments.retain(|x| !(x.repo == repo && x.run_id == run_id));
            if dismiss {
                after.dismissed_deployments.push(config::DismissedRun { repo: repo.to_string(), run_id });
            }
            config::save(&store.config_path(), &after).map_err(|e| format!("Could not save the dismissed deployments: {e}"))?;
            store.config = after;
            store.config.dismissed_deployments.clone()
        };
        d.set_runs(all, &dismissals);
        d.clone()
    };
    let _ = app.emit("deployments", &next);
    work_app::refresh(app);
    Ok(())
}

#[tauri::command(async)]
fn deployment_dismiss(app: AppHandle, repo: String, run_id: u64) -> Result<(), String> {
    dismiss_deployment_cmd(&app, &repo, run_id, true)
}

#[tauri::command(async)]
fn deployment_undismiss(app: AppHandle, repo: String, run_id: u64) -> Result<(), String> {
    dismiss_deployment_cmd(&app, &repo, run_id, false)
}

/// Opens a listed run, or the run holding it back, in the browser.
#[tauri::command(async)]
fn open_deployment(state: TauriState<AppState>, repo: String, run_id: u64, blocker: bool) -> Result<(), String> {
    let url = deployment_url(&state.deployments.lock().unwrap().all_runs(), &repo, run_id, blocker).ok_or(DEPLOYMENT_GONE)?;
    open_in_browser(&url)
}

fn review_pr_for(state: &AppState, forge: Option<GitProvider>, repo: &str, number: u64) -> Result<reviews::ReviewPr, String> {
    let forge = forge.unwrap_or_default();
    state.reviews.lock().unwrap().prs.iter().find(|p| p.forge == forge && p.repo == repo && p.number == number).cloned().ok_or("That pull request is no longer on the list.".into())
}

/// The review prompt for a listed PR, for a session that is already running:
/// the Settings template, without the built-in sentence that says the pull
/// request is checked out in the folder.
#[tauri::command(async)]
fn review_prompt(state: TauriState<AppState>, forge: Option<GitProvider>, repo: String, number: u64) -> Result<String, String> {
    let pr = review_pr_for(&state, forge, &repo, number)?;
    let template = state.store.lock().unwrap().config.review_prompt.clone();
    Ok(reviews::render_prompt(&template, &pr, false))
}

/// Opens a listed PR in the browser; the URL comes from the fetched list.
#[tauri::command(async)]
fn open_review_pr(state: TauriState<AppState>, forge: Option<GitProvider>, repo: String, number: u64) -> Result<(), String> {
    let pr = review_pr_for(&state, forge, &repo, number)?;
    open_in_browser(&pr.url)
}

/// Merges a listed PR's base branch into it, as GitHub's own Update branch
/// button does, then looks the list up again so the row stops saying the
/// branch is behind. The merge GitHub starts may not have finished by then;
/// the next poll settles it either way.
#[tauri::command(async)]
fn update_pr_branch(app: AppHandle, state: TauriState<AppState>, forge: Option<GitProvider>, repo: String, number: u64) -> Result<(), String> {
    let pr = review_pr_for(&state, forge, &repo, number)?;
    let conns = state.store.lock().unwrap().config.git_connections();
    let (forges, _) = git::forges(&conns);
    let f = forges.iter().find(|f| f.site.provider == pr.forge).ok_or("That forge is switched off.")?;
    maya_core::forge::update_branch(git::http(), f, &pr.repo, pr.number)?;
    let handle = app.clone();
    std::thread::spawn(move || poll_reviews(&handle));
    Ok(())
}

/// A review just started: its folder, and the Native terminal it runs in
/// when it runs in one, for the page to open at once.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reviewing {
    dir: String,
    native_term: Option<u64>,
}

/// Opens a terminal that reviews a listed PR with Maya's agent and the
/// review prompt from Settings, in a worktree of one clone per repository
/// under the clones dir.
#[tauri::command(async)]
fn review_pr(state: TauriState<AppState>, forge: Option<GitProvider>, repo: String, number: u64) -> Result<Reviewing, String> {
    start_review_of(&state, forge, &repo, number)
}

/// Starts the review of a listed PR: the Pull Requests tab's Review, and a
/// mirroring Maya's `Request::Review`.
pub(crate) fn start_review_of(state: &AppState, forge: Option<GitProvider>, repo: &str, number: u64) -> Result<Reviewing, String> {
    let pr = review_pr_for(state, forge, repo, number)?;
    let (dir, native_term) = native::route::opening(|| actions::start_review(&local(state), &pr));
    Ok(Reviewing { dir: dir?, native_term })
}

/// The store's folder: the same rule as the slash lists' (`maya_core::claude_dir`).
fn claude_dir() -> std::path::PathBuf {
    maya_core::claude_dir()
}

/// A remote voice the config asks for, before any key is looked up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WantedVoice {
    Elevenlabs { maya_dir: std::path::PathBuf, voice_id: String },
    Server { maya_dir: std::path::PathBuf, base: String, voice: String, model: String },
}

/// The remote voices the config asks for, in the order they are tried:
/// ElevenLabs, then the voice server (whatever its voice: blank leaves the
/// server's default). Read under the store lock, so it looks
/// up no key; `voice_chain` does, after the lock is released.
pub(crate) fn voices_wanted(cfg: &Config, claude_dir: &std::path::Path) -> Vec<WantedVoice> {
    let maya_dir = claude_dir.join("maya");
    let mut wanted = Vec::new();
    if cfg.elevenlabs_on() {
        if let Some(voice_id) = cfg.elevenlabs_voice_id.as_deref().filter(|v| !v.trim().is_empty()) {
            wanted.push(WantedVoice::Elevenlabs { maya_dir: maya_dir.clone(), voice_id: voice_id.to_string() });
        }
    }
    let s = &cfg.voice_server;
    if s.enabled {
        if let Some(base) = maya_core::voice_server::base_url(&s.url) {
            wanted.push(WantedVoice::Server { maya_dir, base, voice: s.voice.clone(), model: s.model.clone() });
        }
    }
    wanted
}

/// The remote voices for one utterance, from what `voices_wanted` said: each
/// with its key. ElevenLabs is dropped when no key is stored; the server's
/// key is optional. Never call it holding the store lock: a key lookup can
/// block (on Linux a locked GNOME keyring asks to be unlocked).
pub(crate) fn voice_chain(wanted: Vec<WantedVoice>) -> Vec<notify::RemoteVoice> {
    wanted
        .into_iter()
        .filter_map(|w| match w {
            WantedVoice::Elevenlabs { maya_dir, voice_id } => Some(notify::RemoteVoice::Elevenlabs { maya_dir, key: voice::load_key()?, voice_id }),
            WantedVoice::Server { maya_dir, base, voice, model } => Some(notify::RemoteVoice::Server { maya_dir, base, voice, model, key: voice::load_server_key() }),
        })
        .collect()
}

/// The local cards as the board shows them, refreshed: on Linux each
/// carries the name of the tmux session it runs in, so the page knows which
/// ones a terminal window can attach to. The processes and OpenCode's server
/// are read without the store's lock, which is held only to merge them.
pub(crate) fn local_cards(store: &Mutex<store::Store>) -> Vec<Card> {
    let now = now_ms();
    let gatherer = store.lock().unwrap().gatherer();
    let outside = gatherer.gather(now);
    #[cfg(target_os = "linux")]
    let tree = outside.procs.tree.clone();
    let mut s = store.lock().unwrap();
    #[allow(unused_mut)]
    let mut cards = s.refresh_with(now, outside);
    #[cfg(target_os = "linux")]
    {
        // The tty from the registry (or the foreign session), looked up under the lock.
        let known: Vec<Option<String>> = cards.iter().map(|c| s.session(&c.session_id).and_then(|r| r.tty).or_else(|| s.foreign(&c.session_id).and_then(|f| f.tty))).collect();
        drop(s);
        fill_terminal_names(&tree, known, &mut cards);
    }
    cards
}

/// Forgets the tty of every pid no longer on the board: a pid that is gone
/// may come back as another process.
#[cfg(any(test, target_os = "linux"))]
fn prune_ttys(cache: &mut std::collections::HashMap<i32, Option<String>>, live_pids: &std::collections::HashSet<i32>) {
    cache.retain(|pid, _| live_pids.contains(pid));
}

/// Sets each card's `terminal` to its tmux session's name, as the CLI's
/// board does: the `known` tty (from the registry or the foreign session,
/// one per card), else the pid's in `tree`, cached per pid (a pid with no
/// terminal too, so it is not asked again each refresh); then one
/// `tmux list-panes` for them all.
#[cfg(target_os = "linux")]
fn fill_terminal_names(tree: &[maya_core::foreign::Proc], known: Vec<Option<String>>, cards: &mut [Card]) {
    static TTYS: Mutex<Option<std::collections::HashMap<i32, Option<String>>>> = Mutex::new(None);
    let mut cache = TTYS.lock().unwrap();
    let cache = cache.get_or_insert_with(Default::default);
    prune_ttys(cache, &cards.iter().map(|c| c.pid).collect());
    let mut ttys = Vec::with_capacity(cards.len());
    for (c, known) in cards.iter().zip(known) {
        let tty = match known {
            Some(t) => Some(t),
            None => cache.entry(c.pid).or_insert_with(|| tty::tty_for_pid_in(tree, c.pid).ok()).clone(),
        };
        ttys.push(tty);
    }
    let wanted: Vec<String> = ttys.iter().flatten().cloned().collect();
    let names = terminal().names_for_ttys(&wanted);
    for (c, tty) in cards.iter_mut().zip(ttys) {
        c.terminal = tty.and_then(|t| names.get(&t).cloned());
    }
}

/// How an announcement is made: whether it is spoken, and whether its
/// banner plays a sound. A Focus mode or mute keeps Maya from speaking.
/// The voice replaces the banner's sound rather than doubling it; under a
/// Focus mode the sound is left to macOS, which filters banners by the
/// Focus's own rules; muted, there is none.
fn announcement(speak_notifications: bool, muted: bool, focus: bool) -> (bool, bool) {
    let spoken = speak_notifications && !muted && !focus;
    (spoken, !spoken && !muted)
}

/// The whole board: this machine's cards, refreshed, then the assistants'.
/// The remote cards join after the store lock is released (lock order).
pub(crate) fn board_cards(app: &AppHandle) -> Vec<Card> {
    let state = app.state::<AppState>();
    let cards = local_cards(&state.store);
    merge::merged(cards, &remote_boards(&state), now_ms())
}

pub(crate) fn refresh_and_emit(app: &AppHandle) {
    // The remote cards are in, so the notifier below announces remote decisions too.
    let mut cards = board_cards(app);
    let (judging, wants_notify, speak, muted, wanted_voices, assistant, volume, wake_word) = {
        let state = app.state::<AppState>();
        let store = state.store.lock().unwrap();
        let c = &store.config;
        let chain = if c.speak_notifications && !c.muted { voices_wanted(c, store.claude_dir()) } else { vec![] };
        (store.judging_sessions(), c.notify_on_awaiting, c.speak_notifications, c.muted, chain, c.network.role == config::NetworkRole::Assistant, c.voice_loudness(), c.listen_word())
    };
    // Due names are typed into the terminals with no lock held.
    actions::run_due_renames(&local(&app.state::<AppState>()));
    // Maya's own brain card is never announced, counted or mirrored: it only
    // joins the list the window gets, which shows it in debug mode.
    cards.retain(|c| !c.brain);
    // What changed becomes her notes; a watched change wakes her.
    brain_app::board_changed(app, &cards);
    // Track every refresh so a toggle-on later does not replay old events.
    let (fresh, finished) = {
        let state = app.state::<AppState>();
        let mut n = state.notifier.lock().unwrap();
        (n.take_new(&cards), n.take_finished(&cards, &judging))
    };
    // A Focus mode (Do Not Disturb and friends) keeps Maya quiet; banners are
    // left to macOS, which filters them by the Focus's own rules.
    // An assistant stays quiet: its main notifies and speaks for it.
    let focus = !assistant && (!fresh.is_empty() || !finished.is_empty()) && notify::focus_active();
    if focus {
        log::line("app", "focus mode is on: announcements stay silent");
    }
    let (speak, banner_sound) = announcement(speak, muted, focus);
    // The app icon shows how many sessions wait, and asks for a look (a
    // Dock bounce) under the same rules as the banner.
    badge::show(app, badge::awaiting_count(&cards));
    if wants_notify && !assistant && !focus && !fresh.is_empty() {
        badge::bounce(app);
    }
    if wants_notify && !assistant {
        // The key is looked up only when there is something to say.
        let voices = if speak && (!fresh.is_empty() || !finished.is_empty()) { voice_chain(wanted_voices) } else { vec![] };
        for c in &fresh {
            notify::notify(c, banner_sound);
            if speak {
                if let Some(line) = notify::spoken_line(c) {
                    notify::speak(notify::Utterance { volume, ..notify::Utterance::new(line, voices.clone()) });
                }
            }
        }
        if speak {
            for c in &finished {
                if let Some(line) = notify::spoken_line(c) {
                    notify::speak(notify::Utterance { volume, ..notify::Utterance::new(line, voices.clone()) });
                }
            }
        }
    }
    let mut shown = cards.clone();
    shown.extend(brain_app::card(&app.state::<AppState>()));
    // The window repaints on every list it is sent. Most refreshes change
    // nothing it shows (a status line rewrote its file): those send nothing.
    let changed = app.state::<AppState>().sessions_sent.lock().unwrap().cards_changed(&shown);
    if changed {
        let _ = app.emit("sessions", &shown);
    }
    // Mirroring Mayas see what this page shows, and answer to the same word.
    let server = app.state::<AppState>().network.lock().unwrap().server.clone();
    if let Some(s) = server {
        s.mirror_wake_word(Some(wake_word));
        s.mirror(notify::mask_judging(&cards, &judging));
    }
    remembered_app::publish(app);
    if assistant {
        net_app::push_board(app);
    }
}

/// Local and remote cards merged: what the board shows and what the voice
/// interpreter reasons about. Locks `store` only long enough to refresh it,
/// releasing it before `remote_boards` takes `network` (lock order: never
/// hold `store` while taking `network`).
pub(crate) fn merged_cards(state: &AppState) -> Vec<Card> {
    let cards = local_cards(&state.store);
    merge::merged(cards, &remote_boards(state), now_ms())
}

#[tauri::command(async)]
fn list_sessions(state: TauriState<AppState>) -> Vec<Card> {
    let mut cards = merged_cards(&state);
    cards.extend(brain_app::card(&state));
    cards
}

/// What the Network section of Settings shows.
pub(crate) fn network_status_of(state: &AppState) -> NetworkStatus {
    let (server, stored) = {
        let n = state.network.lock().unwrap();
        (n.server.clone(), n.status.clone())
    };
    let mut status = match server {
        Some(s) => s.status(),
        None => {
            let (role, paired) = {
                let store = state.store.lock().unwrap();
                (store.config.network.role, store.config.network.assistants.clone())
            };
            let main = role == config::NetworkRole::Main;
            // A main whose server is down still lists its assistants, disconnected.
            let assistants = if main { net::paired_offline(&paired) } else { vec![] };
            let main_error = if main { stored.main_error.clone() } else { None };
            let addresses = if main { net::local_addresses() } else { vec![] };
            NetworkStatus { role, code: None, assistants, main_error, addresses, ..stored }
        }
    };
    let network = {
        let store = state.store.lock().unwrap();
        status.with_config(&store.config.network);
        store.config.network.clone()
    };
    // Empty when the role is Off (status never makes a key) or the key
    // store failed; the roles' own errors say why.
    status.devices = if network.role == config::NetworkRole::Off { vec![] } else { net_app::identity_of(state).map(|id| net::group::device_rows(&network, &net::group::me(&network, &id.public_b64()))).unwrap_or_default() };
    status
}

#[tauri::command(async)]
fn network_status(state: TauriState<AppState>) -> NetworkStatus {
    network_status_of(&state)
}

/// Opens pairing, or regenerates the code when it is already open.
#[tauri::command(async)]
fn network_pairing_code(state: TauriState<AppState>) -> Result<NetworkStatus, String> {
    let (server, main_error) = {
        let n = state.network.lock().unwrap();
        (n.server.clone(), n.status.main_error.clone())
    };
    let Some(server) = server else {
        let main = state.store.lock().unwrap().config.network.role == config::NetworkRole::Main;
        return Err(match main_error {
            Some(e) if main => e,
            _ => "Turn on \"Act as main Maya\" first.".into(),
        });
    };
    server.open_pairing(now_ms())?;
    Ok(server.status())
}

/// Forgets a paired assistant; a connected one is told and closed. The
/// shorter list is saved first: if that fails, nothing changes and the
/// page gets the error.
#[tauri::command(async)]
fn network_remove_assistant(app: AppHandle, state: TauriState<AppState>, id: String) -> Result<NetworkStatus, String> {
    // The handle is cloned out so the network lock is not held while the
    // server notifies (its adapter takes `network` again to repaint).
    let server = state.network.lock().unwrap().server.clone();
    match server {
        Some(s) => s.remove_assistant(&id)?,
        None => {
            // Down: the removal is a tombstone in the saved group, so it
            // still reaches the others once the server runs again.
            let mut group = net::group::of_config(&state.store.lock().unwrap().config.network);
            let key = group.members.iter().find(|m| m.id == id).map(|m| m.key.clone()).ok_or("That device is not in the group.")?;
            net::group::remove(&mut group, &key);
            TauriNetNotify { app: app.clone() }.save_group(&group, false)?;
            log::line("network", format!("{id}: removed"));
        }
    }
    Ok(network_status_of(&state))
}

/// Removes a device from the group by its key: the main does it itself,
/// an assistant asks the main and needs to be connected to it.
#[tauri::command(async)]
fn network_remove_member(state: TauriState<AppState>, key: String) -> Result<NetworkStatus, String> {
    const NEEDS_MAIN: &str = "Connect to the main Maya to remove a device.";
    // The handle is cloned out: no lock is held while the server or the
    // main answers.
    let server = state.network.lock().unwrap().server.clone();
    let role = state.store.lock().unwrap().config.network.role;
    match (server, role) {
        (Some(s), _) => s.remove_member(&key)?,
        (None, config::NetworkRole::Assistant) => {
            state.lane.request(None, net::protocol::Request::RemoveMember { key }, net::client::REQUEST_TIMEOUT).map_err(|e| if e == net::client::NOT_CONNECTED { NEEDS_MAIN.to_string() } else { e })?;
        }
        _ => return Err(NEEDS_MAIN.into()),
    }
    Ok(network_status_of(&state))
}

/// Joins the group to a relay: logs in to the relay's account, hands it
/// the group, then saves the relay in the group. The password is used for
/// this one call and kept nowhere (not stored, not logged).
#[tauri::command(async)]
fn network_relay_join(app: AppHandle, state: TauriState<AppState>, address: String, account: String, password: String) -> Result<NetworkStatus, String> {
    // One relay action at a time; whether this is still the main is read
    // once it is this one's turn. The handle is cloned out: no other lock
    // is held while the relay answers.
    let _turn = relay_turn(&state);
    let server = state.network.lock().unwrap().server.clone();
    let main = state.store.lock().unwrap().config.network.role == config::NetworkRole::Main;
    let Some(server) = server.filter(|_| main) else { return Err("Only the main Maya joins a relay.".into()) };
    let info = net::relay_proto::RelayInfo { address: net::relay_link::normalise_address(&address), account: account.trim().to_string() };
    if info.address.is_empty() || info.account.is_empty() || password.is_empty() {
        return Err("Type the relay's address, account and password.".into());
    }
    let me = net_app::identity_of(&state)?;
    retry_owed_forgets(&app, Some(&info));
    let group = server.wire_group();
    // The relay the group uses, however it was typed this time: joining
    // again keeps its spelling, so nothing below takes it for another relay.
    let rejoin = group.relay.as_ref().is_some_and(|r| r.same(&info));
    let info = if rejoin { group.relay.clone().unwrap_or(info) } else { info };
    // A new relay is owed a forget before the Join goes out, until it is
    // adopted below or proved to hold nothing (`net_app::join_owing`).
    let owe = || {
        let mut owed = false;
        update_config(&app, |c| {
            owed = c.network.relay_forget_pending.iter().any(|p| p.same(&info));
            net_app::owe_forget(&mut c.network.relay_forget_pending, &info);
        })
        .map(|_| owed)
    };
    let unowe = || {
        let _ = update_config(&app, |c| c.network.relay_forget_pending.retain(|p| !p.same(&info)));
    };
    net_app::join_owing(!rejoin, owe, || net::relay_link::join(&info, &password, &me, &group), unowe)?;
    log::line("network", format!("joined the relay at {}", info.address));
    // The save that adopts the relay also takes it off the forgets owed (`put_group`).
    if let Err(e) = server.set_relay(Some(info.clone())) {
        return Err(unsaved_join(e, rejoin, || {
            let answer = net_app::forgotten(net::relay_link::forget(&info, &me, group.version));
            let _ = update_config(&app, |c| settle_forget(&mut c.network.relay_forget_pending, &info, answer.clone()));
            answer
        }));
    }
    // The save above owes the relay the group left, if another, a forget
    // (`put_group`); it is asked now, and the debt goes once it is done.
    if let Some(old) = group.relay.clone().filter(|old| !old.same(&info)) {
        let answer = net::relay_link::forget(&old, &me, group.version);
        let _ = update_config(&app, |c| settle_forget(&mut c.network.relay_forget_pending, &old, answer));
    }
    // Joining again (the same relay, so nothing above changed): the relay
    // takes this Maya as the main now, so try it at once, not after the backoff.
    server.retry_relay();
    Ok(network_status_of(&state))
}

/// This Maya's turn at a relay action (`AppState::relay_ops`).
fn relay_turn(state: &AppState) -> std::sync::MutexGuard<'_, ()> {
    state.relay_ops.lock().unwrap_or_else(|e| e.into_inner())
}

/// Asks each relay still owed a forget, but the group's relay and `keep`
/// (about to be used again), to forget the group, and stops owing it to
/// those that did (`net_app::forgets_to_retry`). The caller holds `relay_ops`.
fn retry_owed_forgets(app: &AppHandle, keep: Option<&net::relay_proto::RelayInfo>) {
    let state = app.state::<AppState>();
    let (owed, version) = {
        let n = &state.store.lock().unwrap().config.network;
        (net_app::forgets_to_retry(n, keep), n.group_version)
    };
    if owed.is_empty() {
        return;
    }
    let Ok(me) = net_app::identity_of(&state) else { return };
    let left = net_app::retry_forgets(&owed, |info| net::relay_link::forget(info, &me, version));
    let told: Vec<_> = owed.into_iter().filter(|o| !left.contains(o)).collect();
    if !told.is_empty() {
        for info in &told {
            log::line("network", format!("the relay at {} forgot the group it was owed to", info.address));
        }
        let _ = update_config(app, |c| c.network.relay_forget_pending.retain(|p| !told.iter().any(|t| t.same(p))));
    }
}

/// The error of a join the relay took but this Maya could not save. A
/// fresh join (the group used no relay, or another) has the relay forget
/// the group again with `forget`, so it holds nothing this Maya does not
/// use. Joining again a relay the group already uses never does: the
/// group is in use there.
fn unsaved_join(e: String, rejoin: bool, forget: impl FnOnce() -> Result<(), String>) -> String {
    if rejoin {
        return e;
    }
    match forget() {
        Ok(()) => e,
        Err(f) => format!("{e} The relay still holds the group ({f}); join again, then stop using the relay."),
    }
}

/// Stops using the relay: clears the relay here, then asks it to forget
/// the group. When the relay cannot be asked the relay is still cleared
/// here, and the error text comes back as the command's error (the page
/// then reads the status again).
#[tauri::command(async)]
fn network_relay_forget(app: AppHandle, state: TauriState<AppState>) -> Result<NetworkStatus, String> {
    let _turn = relay_turn(&state);
    let server = state.network.lock().unwrap().server.clone();
    let main = state.store.lock().unwrap().config.network.role == config::NetworkRole::Main;
    let Some(server) = server.filter(|_| main) else { return Err("Only the main Maya joins a relay.".into()) };
    let Some(info) = state.store.lock().unwrap().config.network.relay.clone() else { return Ok(network_status_of(&state)) };
    let me = net_app::identity_of(&state)?;
    let version = server.wire_group().version;
    // This Maya lets go first: a relay told to forget while the Maya kept it
    // would leave the Maya retrying a group the relay no longer holds.
    // The same save owes the relay a forget (`put_group`): until it is
    // done it is asked again when the main starts, at the next relay
    // action and by New key, which it stops.
    server.set_relay(None)?;
    retry_owed_forgets(&app, Some(&info));
    let answer = net_app::forgotten(net::relay_link::forget(&info, &me, version));
    let _ = update_config(&app, |c| settle_forget(&mut c.network.relay_forget_pending, &info, answer.clone()));
    match answer {
        Ok(()) => Ok(network_status_of(&state)),
        Err(e) => Err(format!("The relay was not told to forget the group ({e}); it is no longer used here, and Maya will ask it again.")),
    }
}

/// Makes this Maya an assistant of another device of the group; the
/// client starts through the config change. Nothing is saved when the
/// device cannot be the main.
#[tauri::command(async)]
fn network_join(app: AppHandle, state: TauriState<AppState>, key: String, host: String, port: u16) -> Result<NetworkStatus, String> {
    let my_key = net_app::identity_of(&state)?.public_b64();
    let mut joined = state.store.lock().unwrap().config.network.clone();
    net::group::join(&mut joined, &my_key, &key, &host, port)?;
    update_config(&app, |c| {
        let _ = net::group::join(&mut c.network, &my_key, &key, &host, port);
    })?;
    Ok(network_status_of(&state))
}

/// Makes a connected assistant the main with a summary of what her brain
/// did while its brain was dormant, moves the others to it, then saves this
/// Maya as its assistant, which stops the server and starts the client, and
/// puts her brain to sleep.
#[tauri::command(async)]
fn network_promote(app: AppHandle, state: TauriState<AppState>, id: String) -> Result<NetworkStatus, String> {
    // Make main hands the relay over: never at once with a Join or New key.
    let _turn = relay_turn(&state);
    let server = state.network.lock().unwrap().server.clone().ok_or("Turn on \"Act as main Maya\" first.")?;
    let mut new_main = None;
    let out = server.promote_with_summary(&id, |to| {
        new_main = Some(to.label.clone());
        brain_app::handover_summary(&app, to)
    })?;
    update_config(&app, |c| net::promote::as_assistant_of(c, &out.host, out.port, &out.main_key)).map_err(|e| format!("Could not save this Maya as an assistant: {}.", e.trim_end_matches('.')))?;
    log::line("network", format!("now an assistant of {}:{}", out.host, out.port));
    if let Some(name) = new_main {
        brain_app::post_line(&app, &brain_route::dormant_line(&name));
    }
    Ok(network_status_of(&state))
}

/// Drops every pairing and makes a fresh key pair: for a key that may have
/// leaked. The role goes Off; the user turns Main or Assistant on again.
#[tauri::command(async)]
fn network_new_key(app: AppHandle, state: TauriState<AppState>) -> Result<NetworkStatus, String> {
    // The relays that may still let the old key in drop it first; then the
    // pairings go; if the new key cannot be stored, they come back and the
    // old key stays.
    let _turn = relay_turn(&state);
    let before = state.store.lock().unwrap().config.clone();
    let server = state.network.lock().unwrap().server.clone();
    let version = server.as_ref().map_or(before.network.group_version, |s| s.wire_group().version);
    let network = before.network.clone();
    let k = net_app::new_key_with(
        // The old key is read only when a relay is asked: a stored key that
        // cannot be read must not stop New key, which replaces it.
        || {
            net_app::drop_old_key(
                &network,
                |info| net::relay_link::forget(info, &*net_app::identity_of(&state)?, version),
                |told| {
                    let told = told.clone();
                    let _ = update_config(&app, |c| {
                        c.network.relay_forget_pending.retain(|p| !p.same(&told));
                        c.network.relay_main_held.retain(|p| !p.same(&told));
                    });
                },
            )
        },
        || {
            update_config(&app, |c| net::group::start_afresh(&mut c.network)).map(|_| ())
        },
        |secret| {
            // Stored and cached under one lock, so two New keys at once (or
            // a first use) never leave the cache holding a key the store
            // does not. Not held across the restore: restarting Main reads
            // the identity.
            let mut held = state.identity.lock().unwrap();
            keystore::store(&keystore::NETWORK_KEY, secret)?;
            *held = Some(std::sync::Arc::new(maya_core::net::identity::Keypair::from_secret(secret)?));
            Ok(())
        },
        |relay_dropped| {
            let _ = update_config(&app, |c| {
                *c = before;
                // The relay dropped the group: it is no longer used here.
                if relay_dropped {
                    c.network.relay = None;
                }
            });
        },
        || {
            // That relay dropped the group already: it is no longer used in
            // this run whether or not that can be saved (the save that just
            // failed may fail again), and it is owed no forget.
            if let Some(s) = &server {
                s.leave_relay_for_now();
            }
            let saved = update_config(&app, |c| {
                c.network.relay = None;
                if let Some(info) = &network.relay {
                    c.network.relay_forget_pending.retain(|p| !p.same(info));
                }
            });
            saved.map(|_| ()).inspect_err(|e| log::line("network", format!("could not save that the relay is no longer used: {e}")))
        },
    )?;
    log::line("network", format!("new key {} made; every pairing dropped", k.public_b64()));
    Ok(network_status_of(&state))
}

/// Forgets the main: its key, host and port go and the role goes Off.
#[tauri::command(async)]
fn network_forget_main(app: AppHandle, state: TauriState<AppState>) -> Result<NetworkStatus, String> {
    update_config(&app, |c| {
        c.network.role = config::NetworkRole::Off;
        c.network.main_key.clear();
        c.network.main_host.clear();
        c.network.main_port = 0;
        c.network.end_redirect();
    })?;
    Ok(network_status_of(&state))
}

/// Lets a paired Maya see and control every session, or stops it. With the
/// server down only the saved list changes.
#[tauri::command(async)]
fn network_set_mirror(app: AppHandle, state: TauriState<AppState>, id: String, on: bool) -> Result<NetworkStatus, String> {
    let server = state.network.lock().unwrap().server.clone();
    match server {
        Some(s) => s.set_mirror(&id, on)?,
        None => TauriNetNotify { app: app.clone() }.save_assistants(|list| {
            if let Some(a) = list.iter_mut().find(|a| a.id == id) {
                a.mirror = on;
            }
        })?,
    }
    Ok(network_status_of(&state))
}

/// A server just stopped lets go of its port within a tick; `start` is
/// tried again for up to 750 ms.
pub(crate) fn bind_retrying(mut start: impl FnMut() -> Result<net::server::ServerHandle, String>) -> Result<net::server::ServerHandle, String> {
    let mut started = start();
    for _ in 0..5 {
        if started.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
        started = start();
    }
    started
}

/// Starts the old main's redirect listener on the port it listened on as
/// main, replacing any running one; a no-op without a redirect to keep.
/// A port it cannot take is only logged: members it would have moved find
/// the new main when they are moved by hand.
pub(crate) fn start_redirect(app: &AppHandle) {
    stop_redirect(app);
    let (redirect, view) = {
        let state = app.state::<AppState>();
        let store = state.store.lock().unwrap();
        (net::redirect_of(&store.config), store.config.network.clone())
    };
    let Some((port, to)) = redirect else { return };
    let view = std::sync::Arc::new(Mutex::new(view));
    let wanted = Some((port, to.clone()));
    let started = net_app::identity(app).and_then(|id| bind_retrying(|| net::server::start_redirect(view.clone(), port, id.clone(), to.clone())));
    match started {
        Ok(handle) => {
            // The config may have moved on while it bound (a `StopRedirect`
            // ran meanwhile): then this one stops at once.
            let state = app.state::<AppState>();
            let mut n = state.network.lock().unwrap();
            let still = net::redirect_of(&state.store.lock().unwrap().config) == wanted;
            let displaced = if still { n.redirect.replace(handle) } else { Some(handle) };
            drop(n);
            if let Some(old) = displaced {
                old.stop();
            }
        }
        Err(e) => log::line("network", format!("no redirect to the new main: {e}")),
    }
}

/// Stops the redirect listener, if running.
fn stop_redirect(app: &AppHandle) {
    let redirect = app.state::<AppState>().network.lock().unwrap().redirect.take();
    if let Some(r) = redirect {
        r.stop();
    }
}

/// Starts the main's server on the configured port, replacing any running
/// one; with `show_code` (the role just turned on) it opens pairing at once.
fn start_main(app: &AppHandle, show_code: bool) {
    stop_main(app);
    let port = app.state::<AppState>().store.lock().unwrap().config.listen_port();
    // A server just stopped lets go of the port within a tick; retry briefly.
    // The key store is read once, not at every retry.
    let started = net_app::identity(app).and_then(|id| bind_retrying(|| net_app::start_server(app.clone(), port, id.clone())));
    match started {
        Ok(handle) => {
            // Another start may have finished meanwhile; the displaced server stops.
            let displaced = {
                let state = app.state::<AppState>();
                let mut n = state.network.lock().unwrap();
                n.status.main_error = None;
                n.server.replace(handle)
            };
            if let Some(old) = displaced {
                old.stop();
            }
            // The new server sends the To do lists to each Maya that asks.
            work_app::refresh(app);
            // And every machine's routines.
            routines_app::share(app);
            // A restarted main's page drops the others it no longer has.
            routines_app::network_changed(app);
            // Relays the group left that were never told to forget it are
            // asked again, off this thread: each may take seconds.
            let a = app.clone();
            let _ = std::thread::Builder::new().name("relay-forgets".into()).spawn(move || {
                let state = a.state::<AppState>();
                let _turn = relay_turn(&state);
                retry_owed_forgets(&a, None);
            });
            if show_code {
                let server = app.state::<AppState>().network.lock().unwrap().server.clone();
                if let Some(server) = server {
                    let _ = server.open_pairing(now_ms());
                }
            }
        }
        Err(e) => {
            log::line("network", &e);
            // Shown under the role in Settings until a start succeeds.
            app.state::<AppState>().network.lock().unwrap().status.main_error = Some(e);
        }
    }
    let _ = app.emit("network", network_status_of(&app.state::<AppState>()));
}

/// Stops the main's server, if running, and drops the remote cards.
fn stop_main(app: &AppHandle) {
    let (server, had_error) = {
        let state = app.state::<AppState>();
        let mut n = state.network.lock().unwrap();
        (n.server.take(), n.status.main_error.take().is_some())
    };
    if let Some(s) = &server {
        s.stop();
    }
    if server.is_some() || had_error {
        let _ = app.emit("network", network_status_of(&app.state::<AppState>()));
    }
}

/// Starts the assistant's client with the stored link, replacing any running one.
fn start_assistant(app: &AppHandle) {
    // Before the client starts: what an early `welcome` says must stay.
    work_app::link_reset(app);
    let handle = net_app::start(app.clone());
    let displaced = {
        let state = app.state::<AppState>();
        let mut n = state.network.lock().unwrap();
        n.status.assistant = Default::default();
        n.client.replace(handle)
    };
    if let Some(old) = displaced {
        old.stop();
    }
    let _ = app.emit("network", network_status_of(&app.state::<AppState>()));
}

/// Stops the assistant's client, if running.
fn stop_assistant(app: &AppHandle) {
    let client = {
        let state = app.state::<AppState>();
        let mut n = state.network.lock().unwrap();
        let client = n.client.take();
        if client.is_some() {
            n.status.assistant = Default::default();
        }
        client
    };
    if let Some(c) = client {
        c.stop();
        let _ = app.emit("network", network_status_of(&app.state::<AppState>()));
    }
}

/// Pairs this Maya with a main as its assistant and starts the client.
#[tauri::command(async)]
fn network_pair(app: AppHandle, state: TauriState<AppState>, host: String, port: u16, name: String, code: String) -> Result<NetworkStatus, String> {
    let (host, code) = net::client::check_pair_args(&host, &code)?;
    let host = host.as_str();
    let port = if port == 0 { net::protocol::DEFAULT_PORT } else { port };
    // "Pair again" while connected: the running client goes first, and its
    // connection with it, so the main reuses this machine's entry instead of
    // pairing a second machine at the same address. No lock is held while
    // it winds down (its notifier takes `network`).
    let running = state.network.lock().unwrap().client.take();
    let had_client = running.is_some();
    if let Err(e) = net::client::pair_after_stopping(running, || net_app::pair(&app, host, port, &name, &code)) {
        // The old pairing still stands: its client comes back.
        let assistant = state.store.lock().unwrap().config.network.role == config::NetworkRole::Assistant;
        if had_client && assistant {
            start_assistant(&app);
        }
        return Err(e);
    }
    Ok(network_status_of(&state))
}

/// This Maya's sessions over this platform's terminal, for the core's local actions.
pub(crate) fn local(state: &AppState) -> actions::Local<'_> {
    actions::Local { store: &state.store, terminal: terminal() }
}

/// Brings forward the terminal of the local session running as `pid`: a
/// card on the board (the last refresh's) has one; else the pid's own.
#[tauri::command(async)]
fn focus_session(state: TauriState<AppState>, pid: i32) -> Result<(), String> {
    let session_id = state.store.lock().unwrap().cards().iter().find(|c| c.pid == pid && c.machine.is_none()).map(|c| c.session_id.clone());
    match session_id {
        Some(id) => actions::focus_session(&local(&state), &id),
        None => term::focus_pid(pid),
    }
}

#[tauri::command(async)]
fn session_history(app: AppHandle, state: TauriState<AppState>, session_id: String) -> Result<Vec<transcript::Turn>, String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        return route_data(&app, &machine, CommandKind::History { session: session_id });
    }
    actions::session_history(&local(&state), &session_id)
}

/// An image a session's reply names: read here, or asked of the session's machine.
#[tauri::command(async)]
fn session_image(app: AppHandle, state: TauriState<AppState>, session_id: String, path: String) -> Result<maya_core::image::ImageData, String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        maya_core::net::routing::check_remote_images(&remote_boards(&state), &machine)?;
        return route_data(&app, &machine, CommandKind::Image { session: session_id, path });
    }
    actions::session_image(&local(&state), &session_id, &path)
}

/// The recent replies of a session, read here or asked of the session's
/// machine; none (not an error) when that machine cannot answer.
#[tauri::command(async)]
fn session_replies(app: AppHandle, state: TauriState<AppState>, session_id: String, after: Option<String>) -> Result<Vec<transcript::Reply>, String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        if maya_core::net::routing::check_remote_replies(&remote_boards(&state), &machine).is_err() {
            return Ok(vec![]);
        }
        return route_data(&app, &machine, CommandKind::Replies { session: session_id, after });
    }
    actions::session_replies(&local(&state), &session_id, after.as_deref())
}

/// An image this machine's Chat names. The desktop's Chat is this machine's brain's.
#[tauri::command(async)]
fn chat_image(path: String) -> Result<maya_core::image::ImageData, String> {
    maya_core::image::read(&path, None)
}

/// The slash commands a session can run: its machine's, its project's and the user's.
#[tauri::command(async)]
fn session_commands(app: AppHandle, state: TauriState<AppState>, session_id: String) -> Result<Vec<maya_core::commands::CommandInfo>, String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        maya_core::net::routing::check_remote_commands(&remote_boards(&state), &machine)?;
        return route_data(&app, &machine, CommandKind::ListCommands { session: session_id });
    }
    actions::session_commands(&local(&state), &session_id)
}

/// The slash commands the chosen machine's agents offer everywhere: this
/// machine's own, or what a remote last sent (the built-ins for an older one).
#[tauri::command(async)]
fn list_commands(state: TauriState<AppState>, machine: Option<String>) -> Vec<maya_core::commands::AgentCommands> {
    if is_local(&machine) {
        return maya_core::commands::shared();
    }
    merge::commands_of(&remote_boards(&state), machine.as_deref().unwrap_or_default()).unwrap_or_else(maya_core::commands::builtin_lists)
}

#[tauri::command(async)]
fn send_reply(app: AppHandle, state: TauriState<AppState>, session_id: String, text: String, attachments: Vec<String>) -> Result<Option<actions::Route>, String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        let attachments = remote_attachments(&attachments)?;
        let data = net_app::send_command(&app, &machine, CommandKind::Reply { session: session_id, text, attachments }, ROUTE_TIMEOUT)?;
        return Ok(actions::Route::from_data(data.as_ref()));
    }
    actions::send_reply(&local(&state), &session_id, &text).map(Some)
}

#[tauri::command(async)]
fn answer_question(app: AppHandle, state: TauriState<AppState>, session_id: String, ask_id: u64, question_index: usize, option_index: usize) -> Result<(), String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        return route_done(&app, &machine, CommandKind::Answer { session: session_id, ask_id, question: question_index, option: option_index });
    }
    actions::answer_question(&local(&state), &session_id, ask_id, question_index, option_index)
}

#[tauri::command(async)]
fn answer_pick(app: AppHandle, state: TauriState<AppState>, session_id: String, ask_id: u64, question_index: usize, pick: answer::Pick) -> Result<(), String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        return route_done(&app, &machine, CommandKind::Pick { session: session_id, ask_id, question: question_index, pick });
    }
    actions::answer_pick(&local(&state), &session_id, ask_id, question_index, &pick)
}

#[tauri::command(async)]
fn stop_session(app: AppHandle, state: TauriState<AppState>, session_id: String) -> Result<(), String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        return route_done(&app, &machine, CommandKind::Stop { session: session_id });
    }
    actions::stop_session(&local(&state), &session_id)
}

/// The pull request link to open for `card`: only a web address, since a
/// remote card's link comes from its assistant and `open` also takes file
/// paths and app schemes.
fn pr_link(card: &Card) -> Result<String, String> {
    let pr = card.pr.as_ref().ok_or("No pull request is known for this session yet.")?;
    if !attachments::is_web_url(&pr.url) {
        return Err("That pull request's link is not a web address.".into());
    }
    Ok(pr.url.trim().to_string())
}

/// Opens the session's pull request in the browser, on this Mac. The URL
/// comes from the PR cache (or, for a remote card, the assistant's card),
/// never from the page.
#[tauri::command(async)]
fn open_pr(state: TauriState<AppState>, session_id: String) -> Result<(), String> {
    let card = if remote_machine_of(&state, &session_id).is_some() {
        merged_cards(&state).into_iter().find(|c| c.session_id == session_id && c.machine.is_some()).ok_or("Session is no longer running.")?
    } else {
        let mut store = state.store.lock().unwrap();
        store.card_for(&session_id, now_ms()).ok_or("Session is no longer running.")?
    };
    let url = pr_link(&card)?;
    open_in_browser(&url)
}

/// Looks up PRs for session directories whose result is missing or stale,
/// outside the store lock, and repaints when anything was learned.
pub(crate) fn poll_pull_requests(app: &AppHandle) {
    let (due, conns) = {
        let state = app.state::<AppState>();
        let mut store = state.store.lock().unwrap();
        (store.pr_dirs_due(now_ms()), store.config.git_connections())
    };
    if due.is_empty() {
        return;
    }
    let generation = app.state::<AppState>().git_generation.load(std::sync::atomic::Ordering::SeqCst);
    let (forges, _) = git::forges(&conns);
    let mut said_used_up = false;
    for dir in due {
        // The status line's branch comes from this poll too, forge or not.
        let branch = pr::branch_of(std::path::Path::new(&dir));
        let looked_up = pr::lookup(std::path::Path::new(&dir), &forges, git::http());
        let state = app.state::<AppState>();
        let mut store = state.store.lock().unwrap();
        let pr = match looked_up {
            Ok(pr) => pr,
            // A used-up rate limit says nothing about the PR: the badge stays, and the log hears it once.
            Err(e) if maya_core::forge::is_rate_limit(&e) => {
                if !std::mem::replace(&mut said_used_up, true) {
                    log::line("app", format!("pull requests: {e}"));
                }
                store.pr_of(&dir)
            }
            Err(e) => {
                log::line("app", format!("pull request for {dir}: {e}"));
                None
            }
        };
        if state.git_generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
            log::line("app", "pull requests: the Git settings changed during the lookup; its answers are dropped");
            return;
        }
        store.set_pr(&dir, pr, now_ms());
        store.set_branch(&dir, branch);
    }
    refresh_and_emit(app);
}

/// Runs the usage collectors that are due (`grok usage` and the like),
/// outside the store lock, and repaints when anything was learned.
pub(crate) fn poll_usage(app: &AppHandle) {
    if maya_core::collect::collect(&app.state::<AppState>().store) {
        refresh_and_emit(app);
    }
}

/// Marks the limits of the session's agent due at once when they are stale:
/// its window just opened. A session on another machine is left alone.
#[tauri::command(async)]
fn nudge_limits(state: TauriState<AppState>, session_id: String) {
    if remote_machine_of(&state, &session_id).is_some() {
        return;
    }
    // Only the agents found as processes (Antigravity, Kiro) have limits read on demand.
    let mut store = state.store.lock().unwrap();
    if let Some(s) = store.foreign(&session_id) {
        store.nudge_limits(s.harness, now_ms());
    }
}

/// The model that judges finished messages: Maya's agent's own, or Claude Code's quick one.
fn judge_model(cfg: &Config) -> Option<String> {
    match cfg.brain_model() {
        Some(m) => Some(m.to_string()),
        None if cfg.brain() == Harness::ClaudeCode => Some("haiku".into()),
        None => None,
    }
}

/// What `judge` made of a message; a failure, a panic among them, is logged
/// and answers its key like any other, so the thread lives on.
fn judged(judge: impl FnOnce() -> Result<maya_core::asks::Verdict, maya_core::interpreter::RunError>) -> Result<maya_core::asks::Verdict, ()> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(judge)) {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => {
            log::line("asks", format!("judging a finished message: {e:?}"));
            Err(())
        }
        Err(_) => {
            log::line("asks", "judging a finished message panicked");
            Err(())
        }
    }
}

/// Judges the finished messages the store queued, outside the store lock,
/// and repaints once their verdicts are in.
pub(crate) fn poll_asks(app: &AppHandle) {
    let (due, pick, model, cwd) = {
        let state = app.state::<AppState>();
        let mut store = state.store.lock().unwrap();
        (store.take_due_asks(), store.config.brain_pick(), judge_model(&store.config), store.claude_dir().join("maya"))
    };
    if due.is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(&cwd);
    let brain = pick.agent;
    let binary = pick.program().inspect_err(|e| log::line("asks", format!("cannot judge finished messages: {e}")));
    let answers: Vec<_> = due
        .into_iter()
        .map(|(key, text)| {
            let verdict = match &binary {
                Ok(bin) => judged(|| maya_core::asks::judge(brain, bin, model.as_deref(), &text, &cwd)),
                Err(_) => Err(()),
            };
            (key, text, verdict)
        })
        .collect();
    {
        let state = app.state::<AppState>();
        let mut store = state.store.lock().unwrap();
        for (key, text, verdict) in answers {
            match verdict {
                Ok(v) => store.set_ask_verdict(key, v),
                Err(()) => store.set_ask_failed(key, &text),
            }
        }
    }
    refresh_and_emit(app);
}

/// Saves a pasted file under the Maya directory and returns its path.
#[tauri::command(async)]
fn save_attachment(state: TauriState<AppState>, name: String, bytes: Vec<u8>) -> Result<String, String> {
    let maya_dir = state.store.lock().unwrap().claude_dir().join("maya");
    let path = attachments::save(&maya_dir, &name, &bytes, now_ms())?;
    Ok(path.to_string_lossy().into_owned())
}

/// Opens an http(s) link from a rendered message in the browser.
#[tauri::command(async)]
fn open_url(url: String) -> Result<(), String> {
    if !attachments::is_web_url(&url) {
        return Err("Only web links can be opened.".into());
    }
    open_in_browser(url.trim())
}

/// Types `/model x` or `/effort y` into the session's Terminal tab.
#[tauri::command(async)]
fn set_session_option(app: AppHandle, state: TauriState<AppState>, session_id: String, setting: String, value: String) -> Result<(), String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        return route_done(&app, &machine, CommandKind::SetOption { session: session_id, setting, value });
    }
    actions::set_session_option(&local(&state), &session_id, &setting, &value)
}

/// Types `/rename <name>` into the session's Terminal tab. The new name comes
/// back through the session registry on the next refresh.
#[tauri::command(async)]
fn rename_session(app: AppHandle, state: TauriState<AppState>, session_id: String, name: String) -> Result<(), String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        return route_done(&app, &machine, CommandKind::Rename { session: session_id, name });
    }
    actions::rename_session(&local(&state), &session_id, &name)
}

/// Types `/compact` into the session's Terminal tab.
#[tauri::command(async)]
fn compact_session(app: AppHandle, state: TauriState<AppState>, session_id: String) -> Result<(), String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        return route_done(&app, &machine, CommandKind::Compact { session: session_id });
    }
    actions::compact_session(&local(&state), &session_id)
}

/// Ends an idle or completed session and closes its terminal.
#[tauri::command(async)]
fn close_session(app: AppHandle, state: TauriState<AppState>, session_id: String) -> Result<(), String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        return route_done(&app, &machine, CommandKind::Close { session: session_id });
    }
    actions::close_session(&local(&state), &session_id)
}

/// Types a `/command` or `!` shell line from the composer into the session's terminal.
#[tauri::command(async)]
fn send_slash_command(app: AppHandle, state: TauriState<AppState>, session_id: String, text: String) -> Result<(), String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        return route_done(&app, &machine, CommandKind::Slash { session: session_id, text });
    }
    actions::send_slash_command(&local(&state), &session_id, &text)
}

/// Sends Shift+Tab to the session's Terminal tab, cycling its permission mode.
#[tauri::command(async)]
fn cycle_session_mode(app: AppHandle, state: TauriState<AppState>, session_id: String) -> Result<(), String> {
    if let Some(machine) = remote_machine_of(&state, &session_id) {
        return route_done(&app, &machine, CommandKind::CycleMode { session: session_id });
    }
    actions::cycle_session_mode(&local(&state), &session_id)
}

/// `None` or `""` means the machine argument was not given: this Mac.
fn is_local(machine: &Option<String>) -> bool {
    machine.as_deref().is_none_or(str::is_empty)
}

/// Past sessions of a project folder for `agent`, newest first, with running ones marked.
#[tauri::command(async)]
fn list_resumable_sessions(app: AppHandle, state: TauriState<AppState>, dir: String, machine: Option<String>, agent: Option<Harness>, custom: Option<String>) -> Result<Vec<resume::ResumableSession>, String> {
    let agent = agent.unwrap_or_default();
    if !is_local(&machine) {
        let machine = machine.unwrap();
        let boards = remote_boards(&state);
        check_remote_agent(agent, &merge::agents_of(&boards, &machine), &machine)?;
        check_remote_resume(custom.as_deref(), &merge::custom_agents_of(&boards, &machine), merge::custom_resume_of(&boards, &machine), &machine)?;
        return route_data(&app, &machine, CommandKind::ListResumable { dir, agent, custom });
    }
    actions::list_resumable_sessions(&local(&state), agent, custom.as_deref(), &dir)
}

/// Opens a terminal in the folder resuming the session with `agent`.
/// Returns the Native terminal it runs in when it runs in one, for the page
/// to open at once.
#[tauri::command(async)]
fn resume_session(app: AppHandle, state: TauriState<AppState>, dir: String, session_id: String, machine: Option<String>, agent: Option<Harness>, custom: Option<String>, terminal: Option<config::NewSessionTerminal>) -> Result<Option<u64>, String> {
    let agent = agent.unwrap_or_default();
    if !is_local(&machine) {
        let machine = machine.unwrap();
        let boards = remote_boards(&state);
        check_remote_agent(agent, &merge::agents_of(&boards, &machine), &machine)?;
        check_remote_resume(custom.as_deref(), &merge::custom_agents_of(&boards, &machine), merge::custom_resume_of(&boards, &machine), &machine)?;
        check_remote_terminal(terminal, &merge::terminal_choices_of(&boards, &machine), merge::is_connected(&boards, &machine), &machine)?;
        return route_done(&app, &machine, CommandKind::Resume { dir, session: session_id, agent, terminal, custom }).map(|()| None);
    }
    let (resumed, native_term) = native::route::opening(|| open_with_pick(terminal, || actions::resume_session(&local(&state), agent, custom.as_deref(), &dir, &session_id)));
    resumed.map(|()| native_term)
}

/// The projects folder a session's `cwd` lies in, as the Resume dialog
/// names it; None when it lies in none, or on another machine (only folder
/// names come from there, not where they are).
#[tauri::command(async)]
fn project_folder_of(state: TauriState<AppState>, cwd: String, machine: Option<String>) -> Option<String> {
    if !is_local(&machine) {
        return None;
    }
    actions::project_folder(&state.store.lock().unwrap(), &cwd)
}

#[tauri::command(async)]
fn list_project_dirs(state: TauriState<AppState>, machine: Option<String>) -> Result<Vec<String>, String> {
    if !is_local(&machine) {
        let machine = machine.unwrap();
        return Ok(merge::dirs_of(&remote_boards(&state), &machine));
    }
    actions::list_project_dirs(&local(&state))
}

/// The agents the chosen machine can start, with their models. Locally the
/// first call waits for the listing (seconds); a remote's comes with its board.
#[tauri::command(async)]
fn list_agents(state: TauriState<AppState>, machine: Option<String>) -> AgentsReply {
    let local = is_local(&machine);
    let boards = remote_boards(&state);
    let name = machine.as_deref().unwrap_or_default();
    let remote = if local { None } else { merge::agents_of(&boards, name) };
    let terminals = if local { Some(maya_core::terminal_choice::local(saved_new_session_terminal())) } else { merge::terminal_choices_of(&boards, name) };
    let custom = if local { state.store.lock().unwrap().config.custom_agents.clone() } else { merge::custom_agents_of(&boards, name).unwrap_or_default() };
    agents_reply(local, remote, !local && merge::worktrees_of(&boards, name), terminals, agents::current, custom, local || merge::custom_resume_of(&boards, name))
}

/// A session just started, and the Native terminal it runs in when it runs
/// in one, for the page to open at once.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Started {
    #[serde(flatten)]
    result: actions::StartResult,
    native_term: Option<u64>,
}

#[tauri::command(async)]
fn start_session(app: AppHandle, state: TauriState<AppState>, dir: Option<String>, prompt: String, options: launch::LaunchOptions, machine: Option<String>) -> Result<Started, String> {
    if !is_local(&machine) {
        if prompt.trim().is_empty() {
            return Err("Type a prompt first.".into());
        }
        options.validate_shape()?;
        let machine = machine.unwrap();
        let boards = remote_boards(&state);
        check_remote_start(&options, &merge::agents_of(&boards, &machine), &merge::custom_agents_of(&boards, &machine), &machine)?;
        check_remote_worktree(&options, merge::worktrees_of(&boards, &machine), &machine)?;
        check_remote_terminal(options.terminal, &merge::terminal_choices_of(&boards, &machine), merge::is_connected(&boards, &machine), &machine)?;
        return route_data(&app, &machine, start_kind_for(dir, prompt, options)).map(|result| Started { result, native_term: None });
    }
    let (started, native_term) = native::route::opening(|| {
        let pick = options.terminal;
        open_with_pick(pick, || actions::start_session(&local(&state), dir, prompt, options))
    });
    started.map(|result| Started { result, native_term })
}

/// One row of Settings → Sessions → Maya tools (MCP): an agent Maya edits
/// (`snippet` is None) or one the user pastes a snippet into.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct McpRow {
    agent: String,
    installed: bool,
    /// The agent's settings file, as the user would write the path.
    file: String,
    error: Option<String>,
    snippet: Option<String>,
}

/// `maya-hook` as an agent runs it: the copy in the Claude folder.
pub(crate) fn mcp_command(claude_dir: &std::path::Path) -> std::path::PathBuf {
    claude_dir.join("maya").join(hook_install::HOOK_EXE)
}

#[tauri::command(async)]
fn mcp_status(state: TauriState<AppState>) -> Result<Vec<McpRow>, String> {
    let command = mcp_command(state.store.lock().unwrap().claude_dir());
    let mut rows: Vec<McpRow> = [("claude-code", mcp_install::McpAgent::ClaudeCode), ("codex", mcp_install::McpAgent::Codex)]
        .into_iter()
        .map(|(name, agent)| {
            let s = mcp_install::status(agent);
            McpRow { agent: name.into(), installed: s.installed, file: s.file.display().to_string(), error: s.error, snippet: None }
        })
        .collect();
    for agent in mcp_install::OtherAgent::ALL {
        let (file, snippet) = mcp_install::snippet(agent, &command);
        rows.push(McpRow { agent: agent.name().into(), installed: false, file, error: None, snippet: Some(snippet) });
    }
    Ok(rows)
}

/// Copies `maya-hook` into the Claude folder, where every agent's server
/// entry points, and returns where it is.
fn mcp_copy_binary(claude_dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find Maya's own folder: {e}"))?;
    let dir = exe.parent().ok_or("cannot find Maya's own folder")?;
    let source = hook_install::hook_source_in(dir).ok_or("Maya's hook binary (maya-hook) is not next to the app")?;
    hook_install::copy_hook_binary(claude_dir, &source)
}

/// Copies `maya-hook` again at start when Claude Code's or Codex's MCP
/// entry points at it (the copy is skipped when it is already the same),
/// so an update's fixes reach the server. A failure is logged; start goes on.
fn refresh_mcp_hook(claude_dir: &std::path::Path) {
    let installed = [mcp_install::McpAgent::ClaudeCode, mcp_install::McpAgent::Codex].into_iter().any(|a| mcp_install::status(a).installed);
    if !installed {
        return;
    }
    if let Err(e) = mcp_copy_binary(claude_dir) {
        log::line("mcp", format!("could not refresh maya-hook for the MCP server: {e}"));
    }
}

/// Installs the MCP server for Claude Code or Codex. For any other agent it
/// only puts `maya-hook` where its snippet points, so the pasted entry works.
#[tauri::command(async)]
fn mcp_install(state: TauriState<AppState>, agent: String) -> Result<(), String> {
    let claude_dir = state.store.lock().unwrap().claude_dir().to_path_buf();
    let command = mcp_copy_binary(&claude_dir)?;
    match mcp_install::McpAgent::from_name(&agent) {
        Some(a) => mcp_install::install(a, &command),
        None if mcp_install::OtherAgent::from_name(&agent).is_some() => Ok(()),
        None => Err(format!("unknown agent {agent}")),
    }
}

#[tauri::command(async)]
fn mcp_remove(agent: String) -> Result<(), String> {
    let a = mcp_install::McpAgent::from_name(&agent).ok_or_else(|| format!("unknown agent {agent}"))?;
    mcp_install::remove(a)
}

#[tauri::command(async)]
fn codex_hook_status() -> Result<bool, String> {
    maya_core::codex_hooks::status(&maya_core::codex_hooks::dir())
}

#[tauri::command(async)]
fn install_codex_hook() -> Result<bool, String> {
    maya_core::codex_hooks::install_to(&maya_core::codex_hooks::dir())
}

#[tauri::command(async)]
fn remove_codex_hook() -> Result<bool, String> {
    maya_core::codex_hooks::remove_from(&maya_core::codex_hooks::dir())
}

/// `~/.claude` and every custom agent's config folder, read under the lock
/// and returned so the file work runs outside it.
fn hook_dirs(state: &AppState) -> (std::path::PathBuf, Vec<std::path::PathBuf>) {
    let store = state.store.lock().unwrap();
    (store.claude_dir().to_path_buf(), store.config_dirs())
}

#[tauri::command(async)]
fn hook_status(state: TauriState<AppState>) -> Result<bool, String> {
    let (dir, folders) = hook_dirs(&state);
    if !hook_install::status(&dir)? {
        return Ok(false);
    }
    // A custom folder with an unreadable settings.json counts as not installed.
    Ok(folders.iter().all(|f| hook_install::status(f) == Ok(true)))
}

#[tauri::command(async)]
fn install_hook(state: TauriState<AppState>) -> Result<bool, String> {
    let (dir, folders) = hook_dirs(&state);
    hook_install::install_to(&dir)?;
    for f in &folders {
        hook_install::install_in_folder(f).map_err(|e| format!("{}: {e}", f.display()))?;
    }
    hook_status(state)
}

#[tauri::command(async)]
fn remove_hook(state: TauriState<AppState>) -> Result<bool, String> {
    let (dir, folders) = hook_dirs(&state);
    hook_install::remove_from(&dir)?;
    for f in folders.iter().filter(|f| f.join("settings.json").exists()) {
        hook_install::remove_from(f).map_err(|e| format!("{}: {e}", f.display()))?;
    }
    hook_status(state)
}

#[tauri::command(async)]
fn statusline_status(state: TauriState<AppState>) -> Result<maya_core::statusline::Status, String> {
    let dir = state.store.lock().unwrap().claude_dir().to_path_buf();
    maya_core::statusline::status(&dir)
}

#[tauri::command(async)]
fn install_statusline(state: TauriState<AppState>) -> Result<maya_core::statusline::Status, String> {
    let dir = state.store.lock().unwrap().claude_dir().to_path_buf();
    maya_core::statusline::install_to(&dir)
}

#[tauri::command(async)]
fn remove_statusline(state: TauriState<AppState>) -> Result<maya_core::statusline::Status, String> {
    let dir = state.store.lock().unwrap().claude_dir().to_path_buf();
    maya_core::statusline::remove_from(&dir)
}

/// Stores the ElevenLabs key in the Keychain.
#[tauri::command(async)]
fn set_elevenlabs_key(key: String) -> Result<(), String> {
    voice::store_key(&key)
}

#[tauri::command(async)]
fn has_elevenlabs_key() -> bool {
    voice::load_key().is_some()
}

/// The account's voices, needing a stored key.
#[tauri::command(async)]
fn list_elevenlabs_voices() -> Result<Vec<voice::Voice>, String> {
    let key = voice::load_key().ok_or("Save an ElevenLabs API key first.")?;
    voice::list_voices(&key)
}

/// Stores the voice server's API key in the key store.
#[tauri::command(async)]
fn set_voice_server_key(key: String) -> Result<(), String> {
    voice::store_server_key(&key)
}

#[tauri::command(async)]
fn has_voice_server_key() -> bool {
    voice::load_server_key().is_some()
}

/// The voices the configured server offers; an empty list when it has no
/// listing.
#[tauri::command(async)]
fn list_server_voices(state: TauriState<AppState>) -> Result<Vec<String>, String> {
    let url = state.store.lock().unwrap().config.voice_server.url.clone();
    let base = maya_core::voice_server::base_url(&url).ok_or("Not a server address: start it with http:// or https://.")?;
    maya_core::voice_server::list_voices(&base, voice::load_server_key().as_deref())
}

/// Speaks a sample line with the current voice settings, and says which voice
/// spoke and which failed.
#[tauri::command(async)]
fn try_voice(state: TauriState<AppState>) -> Result<String, String> {
    let (wanted, volume) = {
        let store = state.store.lock().unwrap();
        (voices_wanted(&store.config, store.claude_dir()), store.config.voice_loudness())
    };
    let voices = voice_chain(wanted);
    // Through the one speech queue, so listening pauses and she does not
    // wake herself on "Maya here".
    let line = "Maya here. Is my voice ok?".to_string();
    let report = notify::speak_and_wait(notify::Utterance { trial: true, volume, ..notify::Utterance::new(line, voices) })?;
    Ok(report.message())
}

/// Mutes or unmutes Maya: muted, she makes no sound but still notifies.
#[tauri::command(async)]
fn set_muted(app: AppHandle, muted: bool) -> Result<Config, String> {
    log::line("app", if muted { "muted" } else { "unmuted" });
    update_config(&app, |c| c.muted = muted)
}

/// False when Maya cannot tell whether a Focus mode is on: on macOS, when
/// she has no Full Disk Access to read the Focus state.
#[tauri::command(async)]
fn focus_visible() -> bool {
    notify::focus_status().is_some()
}

/// Opens System Settings › Privacy & Security › Full Disk Access, where
/// Maya can be let read the Focus state.
#[tauri::command(async)]
fn open_full_disk_access() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let ok = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
            .status()
            .map_err(|e| format!("could not open System Settings: {e}"))?;
        if ok.success() {
            Ok(())
        } else {
            Err("System Settings did not open.".into())
        }
    }
    #[cfg(not(target_os = "macos"))]
    Err("Full Disk Access is a macOS setting.".into())
}

#[tauri::command(async)]
fn get_config(state: TauriState<AppState>) -> Config {
    state.store.lock().unwrap().config.clone()
}

/// Copies into a config a page sent the fields that are not the page's to
/// change, from the config as it is now: a page holding an older one must
/// not undo them.
fn keep_backend_owned(before: &Config, config: &mut Config) {
    // The paired list belongs to the server and the main's key and
    // "pair again" to pairing.
    config.network.assistants = before.network.assistants.clone();
    config.network.main_key = before.network.main_key.clone();
    config.network.pair_again = before.network.pair_again;
    // So do the group's tombstones, version and relay (a join or Stop
    // using the relay sets it, and the main's group brings it to a
    // device), and the redirect a handover left; switching the role by
    // hand ends that.
    config.network.removed = before.network.removed.clone();
    config.network.group_version = before.network.group_version;
    config.network.relay = before.network.relay.clone();
    config.network.relay_forget_pending = before.network.relay_forget_pending.clone();
    config.network.relay_main_held = before.network.relay_main_held.clone();
    config.network.redirect_port = before.network.redirect_port;
    // Mute belongs to the top-bar button, which may have saved it after
    // the page fetched this config.
    config.muted = before.muted;
    // A page holding a config from before the first-start import must not undo it.
    if config.git.is_none() {
        config.git = before.git.clone();
    }
    // What's new saves the last version it showed.
    config.last_shown_version = before.last_shown_version.clone();
    // The Deployments tab's Dismiss saves these.
    config.dismissed_deployments = before.dismissed_deployments.clone();
}

#[tauri::command(async)]
fn set_config(app: AppHandle, state: TauriState<AppState>, config: Config) -> Result<Config, String> {
    if config.completed_timeout_minutes == 0 {
        return Err("Completed timeout must be at least 1 minute".into());
    }
    if let Some(dir) = config.projects_dir_path() {
        if !dir.is_dir() {
            return Err(format!("Projects directory does not exist: {}.", dir.display()));
        }
    }
    config::validate_git(config.git.as_deref().unwrap_or(&[]))?;
    config::validate_work_items(&config.work_items)?;
    let mut config = config.for_this_platform();
    config.normalize_git();
    config.normalize_work_items();
    config.normalize_custom_agents(now_ms());
    // The main notifies and listens for an assistant.
    if config.network.role == config::NetworkRole::Assistant {
        config.listen = false;
    }
    let before = {
        let mut store = state.store.lock().unwrap();
        let before = store.config.clone();
        keep_backend_owned(&before, &mut config);
        net::settle_role_change(&before.network, &mut config.network);
        net::group::track_relay_main(&before.network, &mut config.network);
        config::save(&store.config_path(), &config)?;
        store.config = config.clone();
        before
    };
    apply_config_change(&app, &before, &config);
    // The voice panel names the word.
    if before.listen_word() != config.listen_word() {
        listener::emit_voice(&app);
    }
    if before.git_connections() != config.git_connections() {
        // Polls the issues too.
        git::settings_changed(&app);
    } else if before.work_items != config.work_items {
        // A poll that began under the old rules drops its answers.
        state.git_generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let handle = app.clone();
        std::thread::spawn(move || work_items_app::poll_work_items(&handle));
    }
    refresh_and_emit(&app);
    Ok(config)
}

/// Changes the stored config with `f`, saves it, and starts or stops what the change asks for.
pub(crate) fn update_config(app: &AppHandle, f: impl FnOnce(&mut Config)) -> Result<Config, String> {
    let (before, after) = {
        let state = app.state::<AppState>();
        let mut store = state.store.lock().unwrap();
        let before = store.config.clone();
        let mut after = before.clone();
        f(&mut after);
        // A main that stops being one (Make main, joining another main)
        // owes its relay a release in this same save.
        net::group::track_relay_main(&before.network, &mut after.network);
        config::save(&store.config_path(), &after)?;
        store.config = after.clone();
        (before, after)
    };
    apply_config_change(app, &before, &after);
    refresh_and_emit(app);
    Ok(after)
}

/// Starts, stops or restarts the listener, the server, the client and her
/// session after a config change.
fn apply_config_change(app: &AppHandle, before: &Config, config: &Config) {
    let state = app.state::<AppState>();
    // Becoming an assistant puts her to sleep, keeping her record; leaving
    // the role wakes her on it.
    if brain_route::needs_restart(before, config) {
        let handle = app.clone();
        std::thread::spawn(move || brain_app::restart(&handle));
    }
    match listener::listening_change(before, config) {
        listener::ListenChange::Restart => {
            log::line("listener", "settings changed; restarting");
            state.voice.lock().unwrap().failures = 0;
            let handle = app.clone();
            std::thread::spawn(move || {
                let _ = listener::start_listening(&handle);
            });
        }
        listener::ListenChange::Start => {
            state.voice.lock().unwrap().failures = 0;
            let handle = app.clone();
            std::thread::spawn(move || {
                let _ = listener::start_listening(&handle);
            });
        }
        listener::ListenChange::Stop => listener::stop_listening(app),
        listener::ListenChange::None => {}
    }
    // The page's role, and where its To do list comes from.
    if before.network.role != config.network.role {
        work_app::refresh(app);
        // The other machines' routines came with the old role: a new main
        // reads them from its assistants, a new assistant from its main.
        routines_app::link_lost(app);
    }
    for change in net::network_change(before, config) {
        match change {
            NetChange::StartMain | NetChange::RestartMain => {
                log::line("network", "settings changed; starting the main's server");
                // Turning the role on shows a pairing code without a click.
                start_main(app, change == NetChange::StartMain);
            }
            NetChange::StopMain => stop_main(app),
            NetChange::StartAssistant | NetChange::RestartAssistant => {
                log::line("network", "settings changed; starting the assistant's client");
                start_assistant(app);
            }
            NetChange::StopAssistant => stop_assistant(app),
            NetChange::StartRedirect | NetChange::RestartRedirect => start_redirect(app),
            NetChange::StopRedirect => stop_redirect(app),
        }
    }
}

/// The PR badges' poll, whose thread also writes the heartbeat.
const PR_POLL: Duration = Duration::from_secs(10);

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let dir = claude_dir();
    let config_existed = dir.join("maya/config.json").exists();
    let mut store = Store::new(dir.clone());
    maya_core::whats_new::mark_new_install(&mut store.config, config_existed, env!("CARGO_PKG_VERSION"));
    store.judge_asks = true;
    store.set_native_roots(Box::new(|| native::HOST.root_pids()));
    store.set_native_seen(Box::new(|roots| native::HOST.mark_carded(roots)));
    store.compact_events();
    let chat = maya_core::brain::chat::ChatLog::load(store.claude_dir().join("maya").join("brain").join("chat.json"));
    let brain = brain_app::BrainState::new(store.claude_dir());
    let work = work_app::WorkService::load(store.claude_dir(), now_ms());
    let mut routines = routines_app::RoutineService::load(maya_core::routine::dir(store.claude_dir()));
    // Before the window asks: whether this Maya runs the routines (the
    // routines' thread tries again while another Maya does).
    routines.claim();

    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState { store: Mutex::new(store), notifier: Mutex::new(notify::Notifier::default()), reviews: Mutex::new(ReviewState::default()), work_items: Mutex::new(work_items_app::WorkItemsState::default()), started_file: Mutex::new(()), forge_me: Mutex::new(work_items_app::MeCache::default()), coral_me: Mutex::new(None), deployments: Mutex::new(DeploymentState::default()), deployment_repos: Mutex::new(deployments::ApprovalRepos::default()), pr_notifier: Mutex::new(reviews::PrNotifier::default()), voice: Mutex::new(VoiceState::default()), chat: Mutex::new(chat), window: Mutex::new(maya_core::window::Window::default()), brain: Mutex::new(brain), network: Mutex::new(net::NetworkState::default()), work: Mutex::new(work), routines: Mutex::new(routines), routines_net: Mutex::new(routines_app::RoutinesNet::default()), sessions_sent: Mutex::new(last_sent::LastSent::default()), identity: Mutex::new(None), relay_ops: Mutex::new(()), lane: std::sync::Arc::new(net::client::RequestLane::default()), git_generation: std::sync::atomic::AtomicU64::new(0), config_existed })
        .manage(updater::Pending::default())
        // Closing the window quits Maya, so it asks first too; "Quit
        // anyway" then exits the app.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" && quit_guard::ask_if_needed(window.app_handle(), false) {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            save_custom_agent,
            delete_custom_agent,
            native_app::native_attach,
            native_app::native_attach_term,
            native_app::native_input,
            native_app::native_resize,
            native_app::native_detach,
            native_app::live_attach_remote,
            native_app::live_input_remote,
            native_app::live_detach_remote,
            git::get_git_status,
            git::store_git_token,
            git::clear_git_token,
            git::test_git_connection,
            git::get_coral_status,
            git::store_coral_token,
            git::clear_coral_token,
            git::test_coral_connection,
            git::coral_statuses,
            work_items_app::list_work_items,
            work_items_app::work_item_check,
            work_items_app::work_item_start,
            work_items_app::open_work_item,
            set_muted,
            focus_visible,
            open_full_disk_access,
            list_sessions,
            focus_session,
            session_history,
            session_image,
            session_replies,
            chat_image,
            send_reply,
            answer_question,
            answer_pick,
            stop_session,
            set_session_option,
            cycle_session_mode,
            send_slash_command,
            rename_session,
            compact_session,
            close_session,
            save_attachment,
            open_url,
            open_pr,
            nudge_limits,
            list_review_prs,
            update_pr_branch,
            list_deployments,
            deployment_approve,
            deployment_reject,
            deployment_dismiss,
            deployment_undismiss,
            open_deployment,
            clones_dir,
            open_review_pr,
            review_pr,
            review_prompt,
            list_project_dirs,
            project_folder_of,
            list_resumable_sessions,
            resume_session,
            remembered_app::remembered_sessions,
            remembered_app::resume_remembered,
            remembered_app::forget_remembered,
            start_session,
            list_agents,
            list_commands,
            session_commands,
            codex_hook_status,
            install_codex_hook,
            mcp_status,
            mcp_install,
            mcp_remove,
            remove_codex_hook,
            hook_status,
            install_hook,
            remove_hook,
            statusline_status,
            install_statusline,
            remove_statusline,
            get_config,
            set_config,
            set_elevenlabs_key,
            has_elevenlabs_key,
            list_elevenlabs_voices,
            set_voice_server_key,
            has_voice_server_key,
            list_server_voices,
            try_voice,
            listener::voice_listen,
            listener::window_cancel,
            listener::voice_status,
            listener::voice_history,
            listener::chat_history,
            listener::chat_send,
            listener::chat_seen,
            brain_app::brain_status,
            brain_app::brain_stop,
            listener::voice_selftest,
            log_lines,
            log_line,
            log_clear,
            log_path,
            list_whisper_models,
            download_whisper_model,
            remove_whisper_model,
            network_status,
            network_pairing_code,
            network_remove_assistant,
            network_remove_member,
            network_join,
            network_relay_join,
            network_relay_forget,
            network_promote,
            network_set_mirror,
            network_pair,
            network_new_key,
            network_forget_main,
            list_machines,
            updater::update_kind,
            whats_new_app::whats_new,
            whats_new_app::whats_new_seen,
            updater::update_check,
            updater::update_install,
            quit_guard::native_working,
            quit_guard::quit_confirmed,
            work_app::work_state,
            work_app::work_add,
            work_app::work_edit,
            work_app::work_due,
            work_app::work_close,
            work_app::work_reopen,
            work_app::work_deployment,
            work_app::pick_session,
            routines_app::routines_view,
            routines_app::routine_save,
            routines_app::routine_delete,
            routines_app::routine_run_now,
            routines_app::routine_set_enabled,
            routines_app::routine_stop,
            routines_app::routine_history,
            routines_app::routine_log,
            routines_app::routine_answer,
            routines_app::routine_dismiss,
            routines_app::routine_on
        ])
        .setup(move |app| {
            let log_path = dir.join("maya").join("maya.log");
            if let Err(e) = log::init(&log_path) {
                eprintln!("{e}");
            }
            let log_handle = app.handle().clone();
            log::install_emitter(move |l| {
                let _ = log_handle.emit("log", l);
            });
            log::line("app", format!("Maya {} started; log at {}", env!("CARGO_PKG_VERSION"), log_path.display()));
            // Before the first refresh: what the last run left is judged against its heartbeat.
            let offered = app.state::<AppState>().store.lock().unwrap().start_remembering(now_ms());
            log::line("app", format!("{} sessions were running when Maya last stopped", offered.len()));
            #[cfg(target_os = "macos")]
            focus::install_app_handle(app.handle().clone());
            notify::set_remote_speaker(notify::RemoteSpeaker { fetch: voice::fetch_remote, play: voice::play });
            listener::install_speech_hook(app.handle().clone());
            let click_handle = app.handle().clone();
            notify::install_click_hook(move |click| banner_clicked(&click_handle, click));
            native_app::tell_unseen_ends(app.handle().clone());
            // Asks the login shell for the user's PATH now, which can take
            // seconds, so the first Native terminal does not wait for it.
            #[cfg(unix)]
            std::thread::spawn(|| {
                maya_core::user_path::get();
            });
            #[cfg(target_os = "macos")]
            dock::set_dock_icon();
            // Cmd+Q, the Dock's Quit and AppleScript end AppKit directly;
            // the quit guard answers AppKit's question before they do.
            #[cfg(target_os = "macos")]
            {
                quit_guard::guard_terminate(app.handle());
                quit_guard::watch_power_off();
            }
            // Agents saved before hooks reached their folders get them now,
            // when ~/.claude has them. File work, so off the setup thread.
            let hooks_handle = app.handle().clone();
            std::thread::spawn(move || {
                let (dir, folders) = hook_dirs(&hooks_handle.state::<AppState>());
                for f in hook_install::folders_missing_hooks(&dir, &folders) {
                    if let Err(e) = hook_install::install_in_folder(&f) {
                        maya_core::log::line("hooks", format!("could not add Maya's hooks to {}: {e}", f.display()));
                    }
                }
            });
            // Starts the agents' first listing, so the start form finds it ready.
            let _ = agents::snapshot();
            let handle = app.handle().clone();
            let sessions_dir = dir.join("sessions");
            let maya_dir = dir.join("maya");
            std::thread::spawn(move || {
                watcher::run(&sessions_dir, &maya_dir, Duration::from_secs(5), || refresh_and_emit(&handle));
            });
            let pr_handle = app.handle().clone();
            std::thread::spawn(move || {
                let mut tick: u64 = 0;
                loop {
                    poll_pull_requests(&pr_handle);
                    tick += 1;
                    // The heartbeat rides this loop: every third tick, 30 s.
                    if maya_core::remembered::heartbeat_due(tick, PR_POLL.as_millis() as u64) {
                        remembered_app::heartbeat(&pr_handle);
                    }
                    std::thread::sleep(PR_POLL);
                }
            });
            let usage_handle = app.handle().clone();
            std::thread::spawn(move || loop {
                poll_usage(&usage_handle);
                std::thread::sleep(maya_core::collect::COLLECT_EVERY);
            });
            let asks_handle = app.handle().clone();
            std::thread::spawn(move || loop {
                poll_asks(&asks_handle);
                std::thread::sleep(Duration::from_secs(2));
            });
            let review_handle = app.handle().clone();
            std::thread::spawn(move || loop {
                poll_reviews(&review_handle);
                std::thread::sleep(Duration::from_secs(120));
            });
            let work_items_handle = app.handle().clone();
            std::thread::spawn(move || loop {
                work_items_app::poll_work_items(&work_items_handle);
                std::thread::sleep(Duration::from_secs(120));
            });
            let deployments_handle = app.handle().clone();
            std::thread::spawn(move || loop {
                poll_deployments(&deployments_handle);
                std::thread::sleep(Duration::from_secs(120));
            });
            // The agents' action items, every second; old results hourly.
            let work_handle = app.handle().clone();
            std::thread::spawn(move || work_app::poll(&work_handle));
            // Routines: the runs' notes every second, the schedules every 15 s.
            let routines_handle = app.handle().clone();
            std::thread::spawn(move || routines_app::poll(&routines_handle));
            // An update's fixes to maya-hook reach the agents' MCP servers.
            let mcp_claude_dir = app.state::<AppState>().store.lock().unwrap().claude_dir().to_path_buf();
            std::thread::spawn(move || {
                refresh_mcp_hook(&mcp_claude_dir);
                // And to the status line script; a killed older one's files are cleared.
                maya_core::statusline::refresh(&mcp_claude_dir);
            });
            // Its own thread: a slow `gh` or Keychain prompt must not hold up the polls.
            let import_handle = app.handle().clone();
            std::thread::spawn(move || {
                if git::import_if_needed(&import_handle) {
                    git::settings_changed(&import_handle);
                }
            });
            let role = app.state::<AppState>().store.lock().unwrap().config.network.role;
            match role {
                config::NetworkRole::Main => {
                    let net_handle = app.handle().clone();
                    std::thread::spawn(move || start_main(&net_handle, false));
                }
                config::NetworkRole::Assistant => {
                    start_assistant(app.handle());
                    let redirect_handle = app.handle().clone();
                    std::thread::spawn(move || start_redirect(&redirect_handle));
                }
                config::NetworkRole::Off => {}
            }
            // The main listens for an assistant.
            if app.state::<AppState>().store.lock().unwrap().config.listen && role != config::NetworkRole::Assistant {
                let voice_handle = app.handle().clone();
                std::thread::spawn(move || {
                    let _ = listener::start_listening(&voice_handle);
                });
            }
            // Her session; a no-op on an assistant, which keeps the quick interpreter.
            let brain_handle = app.handle().clone();
            std::thread::spawn(move || brain_app::start(&brain_handle));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|app, event| match event {
            // A quit that would stop a working Native session waits for the
            // page's answer.
            tauri::RunEvent::ExitRequested { code, api, .. } => {
                if quit_guard::ask_if_needed(app, quit_guard::agreed(code)) {
                    api.prevent_exit();
                }
            }
            // A stalled model download otherwise keeps its curl child alive
            // under launchd after Maya quits, writing a 60-190 MB `.part`
            // file to nowhere.
            tauri::RunEvent::Exit => {
                models::abort_all();
                native::HOST.kill_all();
                brain_app::quit(app);
                routines_app::quit(app);
            }
            _ => {}
        });
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn a_judge_that_panics_is_a_failed_judgement() {
        let yes = maya_core::asks::Verdict { asks: true, line: None };
        assert_eq!(judged(|| Ok(yes.clone())), Ok(yes));
        assert_eq!(judged(|| Err(maya_core::interpreter::RunError::Failed("no".into()))), Err(()));
        assert_eq!(judged(|| panic!("boom")), Err(()));
        assert!(log::lines().iter().any(|l| l.source == "asks" && l.text == "judging a finished message panicked"));
    }

    #[test]
    fn the_judge_uses_the_agents_model_or_claudes_quick_one() {
        let mut cfg = Config::default();
        assert_eq!(judge_model(&cfg).as_deref(), Some("haiku"));
        cfg.agent_model = " opus ".into();
        assert_eq!(judge_model(&cfg).as_deref(), Some("opus"));
        cfg.agent_model = String::new();
        cfg.agent = Some(Harness::Codex);
        assert_eq!(judge_model(&cfg), None);
    }

    #[test]
    fn the_heartbeat_rides_every_third_pr_poll() {
        let due: Vec<u64> = (1..=9).filter(|t| maya_core::remembered::heartbeat_due(*t, PR_POLL.as_millis() as u64)).collect();
        assert_eq!(due, [3, 6, 9]);
    }

    #[test]
    fn the_wanted_voices_follow_the_switches_in_chain_order() {
        let dir = std::path::Path::new("/home/u/.claude");
        let maya = dir.join("maya");
        let eleven = |voice: &str| WantedVoice::Elevenlabs { maya_dir: maya.clone(), voice_id: voice.into() };
        let server = |base: &str| WantedVoice::Server { maya_dir: maya.clone(), base: base.into(), voice: "default".into(), model: "tts-1".into() };
        let cfg = |provider, voice: Option<&str>, url: &str, server_voice: &str| Config {
            voice_provider: provider,
            elevenlabs_voice_id: voice.map(String::from),
            voice_server: config::VoiceServer { enabled: !url.is_empty(), url: url.into(), voice: server_voice.into(), model: "tts-1".into() },
            ..Default::default()
        };
        assert_eq!(voices_wanted(&Config::default(), dir), vec![]);
        assert_eq!(voices_wanted(&cfg(voice::VoiceProvider::Elevenlabs, Some("v"), "", ""), dir), vec![eleven("v")]);
        assert_eq!(voices_wanted(&cfg(voice::VoiceProvider::Elevenlabs, Some("  "), "", ""), dir), vec![]);
        assert_eq!(voices_wanted(&cfg(voice::VoiceProvider::Builtin, Some("v"), "", ""), dir), vec![]);
        assert_eq!(voices_wanted(&cfg(voice::VoiceProvider::Builtin, None, "http://localhost:8004/", "default"), dir), vec![server("http://localhost:8004")]);
        assert_eq!(voices_wanted(&cfg(voice::VoiceProvider::Builtin, None, "localhost:8004", "default"), dir), vec![]);
        let blank = WantedVoice::Server { maya_dir: maya.clone(), base: "http://localhost:8004".into(), voice: "".into(), model: "tts-1".into() };
        assert_eq!(voices_wanted(&cfg(voice::VoiceProvider::Builtin, None, "http://localhost:8004", ""), dir), vec![blank], "a blank voice keeps the server in the chain");
        let off = Config { voice_server: config::VoiceServer { enabled: false, url: "http://localhost:8004".into(), voice: "default".into(), model: "tts-1".into() }, ..Default::default() };
        assert_eq!(voices_wanted(&off, dir), vec![], "a server that is switched off is not wanted");
        assert_eq!(voices_wanted(&cfg(voice::VoiceProvider::Elevenlabs, Some("v"), "http://localhost:8004", "default"), dir), vec![eleven("v"), server("http://localhost:8004")]);
        assert_eq!(voice_chain(vec![]), vec![], "no key lookup when no voice is wanted");
    }

    #[test]
    fn mute_silences_the_voice_and_the_banner_and_focus_only_the_voice() {
        // (speak setting, muted, focus) -> (spoken, banner sound)
        assert_eq!(announcement(true, false, false), (true, false), "the voice replaces the banner's sound");
        assert_eq!(announcement(false, false, false), (false, true));
        assert_eq!(announcement(true, false, true), (false, true), "a Focus mode leaves banner sounds to macOS");
        assert_eq!(announcement(true, true, false), (false, false));
        assert_eq!(announcement(false, true, false), (false, false));
        assert_eq!(announcement(true, true, true), (false, false));
    }

    #[test]
    fn only_the_main_speaks_a_reminder() {
        assert_eq!(reminder_announcement(true, true, false, false), (false, true));
        assert_eq!(reminder_announcement(false, true, false, false), (true, false));
        assert_eq!(reminder_announcement(false, true, true, false), (false, false));
        assert_eq!(reminder_announcement(false, true, false, true), (false, true));
    }

    #[test]
    fn prune_ttys_forgets_pids_no_longer_on_the_board() {
        let mut cache: std::collections::HashMap<i32, Option<String>> = [(1, Some("/dev/pts/1".to_string())), (2, Some("/dev/pts/2".to_string())), (4, None)].into();
        prune_ttys(&mut cache, &[2, 3, 4].into());
        assert_eq!(cache, [(2, Some("/dev/pts/2".to_string())), (4, None)].into());
    }

    #[test]
    fn a_pull_request_link_opens_only_when_it_is_a_web_address() {
        let card = |url: &str| Card {
            session_id: "r1".into(),
            pid: 1,
            name: "x".into(),
            cwd: "/x".into(),
            state: model::State::Idle,
            state_since: 0,
            snippet: "".into(),
            awaiting: None,
            has_inbox: true,
            harness: model::Harness::ClaudeCode,
            pr: Some(model::PullRequest { number: 7, url: url.into(), state: "open".into(), forge: Default::default() }),
            context: None,
            machine: Some("laptop".into()),
            machine_address: None, machine_platform: None,
            terminal: None,
            stale: false, model: None, branch: None, brain: false, native: false, shell: false, usage: None, limits: None, status_line: None, live: false, transcript_size: None, config_dir: None };
        assert_eq!(pr_link(&card(" https://github.com/o/r/pull/7 ")), Ok("https://github.com/o/r/pull/7".to_string()));
        assert_eq!(pr_link(&card("file:///Applications/Calculator.app")).unwrap_err(), "That pull request's link is not a web address.");
        assert_eq!(pr_link(&card("/Applications/Calculator.app")).unwrap_err(), "That pull request's link is not a web address.");
        assert_eq!(pr_link(&Card { pr: None, ..card("") }).unwrap_err(), "No pull request is known for this session yet.");
    }

    #[test]
    fn a_settings_save_keeps_the_last_version_shown() {
        let mut before = Config { last_shown_version: Some("0.50.0".into()), ..Config::default() };
        before.network.group_version = 7;
        let mut config = Config::default();
        keep_backend_owned(&before, &mut config);
        assert_eq!(config.last_shown_version.as_deref(), Some("0.50.0"));
        assert_eq!(config.network.group_version, 7);
    }

    #[test]
    fn the_save_that_changes_the_relay_records_the_forget_owed_to_the_old_one() {
        let relay = |a: &str| net::relay_proto::RelayInfo { address: a.into(), account: "team".into() };
        let group = |r: Option<net::relay_proto::RelayInfo>| net::group::GroupCopy { version: 3, members: vec![], removed: vec![], relay: r };
        let mut n = config::NetworkConfig { relay: Some(relay("a")), ..Default::default() };
        // A switch: before any call to either relay, the one left is owed a forget.
        put_group(&mut n, &group(Some(relay("b"))), false);
        assert_eq!((n.relay.clone(), n.relay_forget_pending.clone()), (Some(relay("b")), vec![relay("a")]));
        // Stop using the relay: the same.
        put_group(&mut n, &group(None), false);
        assert_eq!((n.relay.clone(), n.relay_forget_pending.clone()), (None, vec![relay("a"), relay("b")]));
        // Joining a relay again (or the save that adopts a relay a Join owed a forget): it is owed nothing any more.
        put_group(&mut n, &group(Some(relay("a"))), false);
        assert_eq!((n.relay.clone(), n.relay_forget_pending.clone()), (Some(relay("a")), vec![relay("b")]));
        // A save that keeps the relay changes nothing.
        put_group(&mut n, &group(Some(relay("a"))), false);
        assert_eq!(n.relay_forget_pending, vec![relay("b")]);
        // A forget that fails leaves the debt; one that is done (or finds no group) clears it.
        let mut pending = n.relay_forget_pending.clone();
        settle_forget(&mut pending, &relay("b"), Err("Can't reach b".into()));
        assert_eq!(pending, vec![relay("b")]);
        settle_forget(&mut pending, &relay("b"), Err(net::relay_link::NOT_IN_RELAY_GROUP.into()));
        assert!(pending.is_empty());
    }

    #[test]
    fn one_relay_spelled_two_ways_is_one_relay_to_the_debts() {
        let relay = |a: &str| net::relay_proto::RelayInfo { address: a.into(), account: "team".into() };
        let group = |r: Option<net::relay_proto::RelayInfo>| net::group::GroupCopy { version: 3, members: vec![], removed: vec![], relay: r };
        let mut n = config::NetworkConfig { relay: Some(relay("relay.example.com")), ..Default::default() };
        // Joining it again as relay.example.com:443 leaves no relay: nothing is owed.
        put_group(&mut n, &group(Some(relay("Relay.Example.com:443"))), false);
        assert!(n.relay_forget_pending.is_empty(), "{:?}", n.relay_forget_pending);
        // Leaving it, then joining it again under another spelling, clears the debt.
        put_group(&mut n, &group(None), false);
        assert_eq!(n.relay_forget_pending.len(), 1);
        put_group(&mut n, &group(Some(relay("relay.example.com."))), false);
        assert!(n.relay_forget_pending.is_empty(), "{:?}", n.relay_forget_pending);
        // A forget that is done clears the debt however it is spelled.
        let mut pending = vec![relay("relay.example.com")];
        settle_forget(&mut pending, &relay("wss://RELAY.example.com:443/"), Ok(()));
        assert!(pending.is_empty());
    }

    #[test]
    fn a_join_that_cannot_be_saved_has_the_relay_forget_only_a_fresh_group() {
        assert_eq!(unsaved_join("disk full".into(), true, || panic!("a group in use is never forgotten")), "disk full");
        assert_eq!(unsaved_join("disk full".into(), false, || Ok(())), "disk full");
        assert_eq!(unsaved_join("disk full".into(), false, || Err("Can't reach relay.example.com".into())), "disk full The relay still holds the group (Can't reach relay.example.com); join again, then stop using the relay.");
    }

    #[test]
    fn a_settings_save_keeps_the_groups_relay() {
        let mut before = Config::default();
        before.network.relay = Some(net::relay_proto::RelayInfo { address: "relay.example.com".into(), account: "team".into() });
        // A page that fetched its config before the join holds no relay.
        let mut config = Config::default();
        before.network.relay_forget_pending = vec![net::relay_proto::RelayInfo { address: "old.example.com".into(), account: "team".into() }];
        before.network.relay_main_held = vec![net::relay_proto::RelayInfo { address: "older.example.com".into(), account: "team".into() }];
        keep_backend_owned(&before, &mut config);
        assert_eq!(config.network.relay, before.network.relay);
        assert_eq!(config.network.relay_forget_pending, before.network.relay_forget_pending, "the forgets still owed stay too");
        assert_eq!(config.network.relay_main_held, before.network.relay_main_held, "and the relays that may hold this key as main");
        // Nor may a page set one: only a join does.
        let mut config = Config::default();
        config.network.relay = Some(net::relay_proto::RelayInfo { address: "elsewhere.example.com".into(), account: "x".into() });
        keep_backend_owned(&Config::default(), &mut config);
        assert_eq!(config.network.relay, None);
    }

    #[test]
    fn a_settings_save_keeps_the_dismissed_deployments() {
        let before = Config { dismissed_deployments: vec![config::DismissedRun { repo: "O/r".into(), run_id: 7 }], ..Config::default() };
        let mut config = Config::default();
        keep_backend_owned(&before, &mut config);
        assert_eq!(config.dismissed_deployments, before.dismissed_deployments);
    }

    #[test]
    fn deployment_state_splits_by_the_dismissals_and_joins_back_in_order() {
        let run = |id: u64, since: &str| deployments::DeploymentRun {
            repo: "O/r".into(), run_id: id, run_number: id, workflow: "Deploy".into(), branch: "main".into(), sha: "s".into(),
            title: "t".into(), actor: "jane".into(), url: "u".into(), since: since.into(),
            wait: deployments::RunWait::Approval { environments: vec![] },
        };
        let mut d = DeploymentState::default();
        d.set_runs(vec![run(1, "t1"), run(2, "t2"), run(3, "t3")], &[config::DismissedRun { repo: "O/r".into(), run_id: 2 }]);
        assert_eq!(d.runs.iter().map(|r| r.run_id).collect::<Vec<_>>(), vec![1, 3]);
        assert_eq!(d.dismissed.iter().map(|r| r.run_id).collect::<Vec<_>>(), vec![2]);
        assert_eq!(d.all_runs().iter().map(|r| r.run_id).collect::<Vec<_>>(), vec![1, 2, 3]);
    }

    #[test]
    fn a_new_pairing_is_saved_with_pair_again_cleared() {
        let dir = std::env::temp_dir().join(format!("maya-save-network-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("maya/config.json");
        let mut config = Config::default();
        config.network.pair_again = true;
        let a = config::PairedAssistant { id: "a1".into(), name: "a1".into(), hostname: "h".into(), platform: "macos".into(), key: "k".into(), address: "10.0.0.5".into(), last_seen: None, mirror: false, generation: 0 };
        let saved_ok = save_network(&path, &mut config, |n| {
            n.pair_again = false;
            n.assistants.push(a);
        });
        assert_eq!(saved_ok, Ok(()));
        assert!(!config.network.pair_again && config.network.assistants.len() == 1);
        let saved = config::load(&path);
        assert!(!saved.network.pair_again && saved.network.assistants.len() == 1, "both are on disk");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_paired_list_that_cannot_be_saved_is_not_changed() {
        let dir = std::env::temp_dir().join(format!("maya-save-paired-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = |id: &str| config::PairedAssistant { id: id.into(), name: id.into(), hostname: "h".into(), platform: "macos".into(), key: "k".into(), address: "10.0.0.5".into(), last_seen: None, mirror: false, generation: 0 };
        let mut config = Config::default();
        config.network.assistants = vec![p("a1"), p("b2")];
        // A file where the config's directory should be: the save fails.
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let err = save_paired(&blocker.join("maya/config.json"), &mut config, |l| l.retain(|a| a.id != "a1")).unwrap_err();
        assert!(err.starts_with("Could not save the paired assistants: "), "{err}");
        assert_eq!(config.network.assistants.len(), 2, "the removal is not made");
        let path = dir.join("maya/config.json");
        assert_eq!(save_paired(&path, &mut config, |l| l.retain(|a| a.id != "a1")), Ok(()));
        assert_eq!(config.network.assistants.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["b2"]);
        assert_eq!(config::load(&path).network.assistants.len(), 1, "and it is on disk");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_late_paired_list_save_leaves_an_assistant_config_alone() {
        let dir = std::env::temp_dir().join(format!("maya-save-paired-late-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("maya/config.json");
        let mut config = Config::default();
        config.network.role = config::NetworkRole::Assistant;
        let late = config::PairedAssistant { id: "a1".into(), name: "a1".into(), hostname: "h".into(), platform: "macos".into(), key: "k".into(), address: "10.0.0.5".into(), last_seen: None, mirror: false, generation: 0 };
        assert_eq!(save_paired(&path, &mut config, |l| *l = vec![late]), Ok(()));
        assert!(config.network.assistants.is_empty());
        assert!(!path.exists(), "nothing is written");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn start_kind_for_builds_a_start_command() {
        let options = launch::LaunchOptions::default();
        let kind = start_kind_for(Some("proj".into()), "do the thing".into(), options.clone());
        match kind {
            CommandKind::Start { dir, prompt, options: got } => {
                assert_eq!(dir.as_deref(), Some("proj"));
                assert_eq!(prompt, "do the thing");
                assert_eq!(got, options);
            }
            other => panic!("expected a Start command, got {other:?}"),
        }
    }

    #[test]
    fn an_older_remote_offers_claude_and_no_name() {
        let r = agents_reply(false, None, false, None, || panic!("not local"), vec![], false);
        assert_eq!(r.agents, vec![maya_core::agents::claude()]);
        assert!(!r.names);
        let r = agents_reply(false, Some(vec![maya_core::agents::claude(), maya_core::agents::info_for(Harness::Grok, None)]), false, None, || panic!("not local"), vec![], false);
        assert_eq!(r.agents.len(), 2);
        assert!(r.names);
        assert!(agents_reply(true, None, false, None, || vec![maya_core::agents::claude()], vec![], false).names);
        assert!(agents_reply(false, None, true, None, || panic!("not local"), vec![], false).worktrees);
    }

    #[test]
    fn a_remote_start_needs_the_agent_on_that_machine() {
        assert!(check_remote_agent(Harness::ClaudeCode, &None, "laptop").is_ok());
        assert!(check_remote_agent(Harness::Codex, &None, "laptop").unwrap_err().contains("laptop"));
        let grok_only = Some(vec![maya_core::agents::claude(), maya_core::agents::info_for(Harness::Grok, None)]);
        assert!(check_remote_agent(Harness::Grok, &grok_only, "laptop").is_ok());
        assert!(check_remote_agent(Harness::Codex, &grok_only, "laptop").unwrap_err().contains("not installed"));
    }
}

/// Tauri 2 runs a command that is neither `async fn` nor marked `async` on
/// the app's main thread, where a wait on a lock or a disk freezes the
/// whole window. These few stay there on purpose.
#[cfg(test)]
mod main_thread_tests {
    use std::path::Path;

    /// The commands that may run on the main thread, and why.
    const ON_MAIN_THREAD: &[(&str, &str)] = &[
        // Keystrokes: the main thread runs commands in the order they come.
        ("native_input", "keystrokes keep their order; it only queues them"),
        ("live_input_remote", "keystrokes keep their order; it only hands them to the server"),
        ("update_kind", "a constant"),
        ("quit_confirmed", "a flag, then the exit"),
        ("log_lines", "the log's own lock, held for one line at a time"),
        ("log_clear", "the log's own lock, held for one line at a time"),
    ];

    /// The `#[tauri::command]` functions in `dir` that are not async.
    fn sync_commands(dir: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sync_commands(&path, out);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let mut lines = text.lines();
            while let Some(line) = lines.next() {
                if line.trim() != "#[tauri::command]" {
                    continue;
                }
                let Some(sig) = lines.by_ref().map(str::trim).find(|l| !l.starts_with("#[") && !l.starts_with("//")) else { break };
                if sig.contains("async fn") {
                    continue;
                }
                let name = sig.split("fn ").nth(1).and_then(|r| r.split(['(', '<']).next()).unwrap_or(sig);
                out.push(name.to_string());
            }
        }
    }

    #[test]
    fn only_the_listed_commands_run_on_the_main_thread() {
        let mut found = Vec::new();
        sync_commands(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        found.sort();
        let mut allowed: Vec<String> = ON_MAIN_THREAD.iter().map(|(n, _)| n.to_string()).collect();
        allowed.sort();
        assert_eq!(found, allowed, "a sync command runs on the main thread: mark it #[tauri::command(async)], or list it with the reason");
    }
}
