//! The commands the page calls, by the names the desktop's page uses, so
//! the board, card, modal and dialogs run unchanged. Every session command
//! goes to the joined main, which routes it to the assistant that lists the
//! session; nothing runs here.

use crate::hub::Hub;
use crate::android;
use maya_core::actions::{Route, StartResult};
use maya_core::answer::Pick;
use maya_core::commands::{AgentCommands, CommandInfo};
use maya_core::config::{Config, GitProvider, NewSessionTerminal};
use maya_core::launch::LaunchOptions;
use maya_core::model::{Card, Harness};
use maya_core::net::live::TermFrame;
use maya_core::net::protocol::{CommandKind, Request};
use maya_core::net::routing::{agents_reply, remote_attachments, AgentsReply, MachineInfo};
use maya_core::net::NetworkStatus;
use maya_core::resume::ResumableSession;
use maya_core::reviews::ReviewPr;
use maya_core::work::action::CloseHow;
use maya_core::store::now_ms;
use maya_core::transcript::Turn;
use maya_core::{attachments, log};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::Arc;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

type H<'a> = State<'a, Arc<Hub>>;

fn data<T: DeserializeOwned>(value: Option<Value>) -> Result<T, String> {
    serde_json::from_value(value.ok_or("The assistant sent no result.")?).map_err(|e| e.to_string())
}

/// The pickers always name a machine on the phone; a blank one is a page bug.
fn machine_arg(machine: Option<String>) -> Result<String, String> {
    machine.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).ok_or_else(|| "Choose a machine first.".into())
}

#[tauri::command(async)]
pub fn list_sessions(hub: H) -> Vec<Card> {
    hub.cards()
}

#[tauri::command(async)]
pub fn session_history(hub: H, session_id: String) -> Result<Vec<Turn>, String> {
    data(hub.send(&session_id, |session| CommandKind::History { session })?)
}

/// An image a session's reply names, from the machine that runs it.
#[tauri::command(async)]
pub fn session_image(hub: H, session_id: String, path: String) -> Result<maya_core::image::ImageData, String> {
    hub.session_image(&session_id, path)
}

/// The recent replies of a session, from the machine that runs it; none when the main cannot ask.
#[tauri::command(async)]
pub fn session_replies(hub: H, session_id: String, after: Option<String>) -> Result<Vec<maya_core::transcript::Reply>, String> {
    hub.session_replies(&session_id, after)
}

/// An image the main's Chat names.
#[tauri::command(async)]
pub fn chat_image(hub: H, path: String) -> Result<maya_core::image::ImageData, String> {
    hub.chat_image(path)
}

/// The slash commands a session can run, from the machine that runs it.
#[tauri::command(async)]
pub fn session_commands(hub: H, session_id: String) -> Result<Vec<CommandInfo>, String> {
    data(hub.send(&session_id, |session| CommandKind::ListCommands { session })?)
}

/// Every agent's built-in commands, from this phone's own copy: the page
/// shows them at once, while `list_commands` waits on the main, which an
/// older main never answers until the request times out.
#[tauri::command]
pub fn builtin_commands() -> Vec<AgentCommands> {
    maya_core::commands::builtin_lists()
}

/// The slash commands the machine's agents offer everywhere; the built-ins
/// when the main cannot say.
#[tauri::command(async)]
pub fn list_commands(hub: H, machine: Option<String>) -> Vec<AgentCommands> {
    let machine = machine.filter(|m| !m.is_empty());
    hub.request(machine.as_deref(), Request::ListCommands).and_then(data).unwrap_or_else(|e| {
        log::line("network", format!("could not list the commands: {e}"));
        maya_core::commands::builtin_lists()
    })
}

#[tauri::command(async)]
pub fn send_reply(hub: H, session_id: String, text: String, attachments: Vec<String>) -> Result<Option<Route>, String> {
    let attachments = remote_attachments(&attachments)?;
    hub.send(&session_id, |session| CommandKind::Reply { session, text, attachments }).map(|d| Route::from_data(d.as_ref()))
}

/// Opens the live terminal of `session_id`, a card the main shows, through
/// the main; its frames go to `on_frame`. Returns the sub.
#[tauri::command(async)]
pub fn live_attach_remote(hub: H, session_id: String, on_frame: Channel<TermFrame>) -> Result<u64, String> {
    hub.term_attach(&session_id, Box::new(move |frame| on_frame.send(frame).is_ok()))
}

/// Types `data` (base64) into the live terminal `sub`. It stays on the main
/// thread, which runs commands in the order they come, so keys keep their order.
#[tauri::command]
pub fn live_input_remote(hub: H, sub: u64, data: String) -> Result<(), String> {
    hub.term_input(sub, data)
}

#[tauri::command(async)]
pub fn live_detach_remote(hub: H, sub: u64) {
    hub.term_detach(sub);
}

#[tauri::command(async)]
pub fn answer_question(hub: H, session_id: String, ask_id: u64, question_index: usize, option_index: usize) -> Result<(), String> {
    hub.send(&session_id, |session| CommandKind::Answer { session, ask_id, question: question_index, option: option_index }).map(|_| ())
}

#[tauri::command(async)]
pub fn answer_pick(hub: H, session_id: String, ask_id: u64, question_index: usize, pick: Pick) -> Result<(), String> {
    hub.send(&session_id, |session| CommandKind::Pick { session, ask_id, question: question_index, pick }).map(|_| ())
}

#[tauri::command(async)]
pub fn stop_session(hub: H, session_id: String) -> Result<(), String> {
    hub.send(&session_id, |session| CommandKind::Stop { session }).map(|_| ())
}

#[tauri::command(async)]
pub fn set_session_option(hub: H, session_id: String, setting: String, value: String) -> Result<(), String> {
    hub.send(&session_id, |session| CommandKind::SetOption { session, setting, value }).map(|_| ())
}

#[tauri::command(async)]
pub fn cycle_session_mode(hub: H, session_id: String) -> Result<(), String> {
    hub.send(&session_id, |session| CommandKind::CycleMode { session }).map(|_| ())
}

#[tauri::command(async)]
pub fn send_slash_command(hub: H, session_id: String, text: String) -> Result<(), String> {
    hub.send(&session_id, |session| CommandKind::Slash { session, text }).map(|_| ())
}

#[tauri::command(async)]
pub fn rename_session(hub: H, session_id: String, name: String) -> Result<(), String> {
    hub.send(&session_id, |session| CommandKind::Rename { session, name }).map(|_| ())
}

#[tauri::command(async)]
pub fn compact_session(hub: H, session_id: String) -> Result<(), String> {
    hub.send(&session_id, |session| CommandKind::Compact { session }).map(|_| ())
}

#[tauri::command(async)]
pub fn close_session(hub: H, session_id: String) -> Result<(), String> {
    hub.send(&session_id, |session| CommandKind::Close { session }).map(|_| ())
}

/// Saves a picked file under the app's data so a reply can carry it.
#[tauri::command(async)]
pub fn save_attachment(hub: H, name: String, bytes: Vec<u8>) -> Result<String, String> {
    let path = attachments::save(&hub.maya_dir, &name, &bytes, now_ms())?;
    Ok(path.to_string_lossy().into_owned())
}

fn open_web(app: &AppHandle, url: &str) -> Result<(), String> {
    if !attachments::is_web_url(url) {
        return Err("Only web links can be opened.".into());
    }
    app.opener().open_url(url.trim(), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn open_url(app: AppHandle, url: String) -> Result<(), String> {
    open_web(&app, &url)
}

/// The phone cannot install an APK by itself, so it only ever says that a
/// new version is out. A debug build never checks.
#[tauri::command]
pub fn update_kind() -> String {
    if cfg!(debug_assertions) { "off" } else { "notice" }.to_string()
}

/// The newer release, if any, linking to its APK.
#[tauri::command(async)]
pub fn update_check() -> Result<Option<maya_core::update::UpdateInfo>, String> {
    if cfg!(debug_assertions) {
        return Ok(None);
    }
    maya_core::update::notice(env!("CARGO_PKG_VERSION"), maya_core::update::apk_url)
}

/// The session's pull request, from the assistant's card, never from the page.
#[tauri::command(async)]
pub fn open_pr(app: AppHandle, hub: H, session_id: String) -> Result<(), String> {
    let card = hub.cards().into_iter().find(|c| c.session_id == session_id).ok_or("Session is no longer running.")?;
    let pr = card.pr.ok_or("No pull request is known for this session yet.")?;
    open_web(&app, &pr.url)
}

#[tauri::command(async)]
pub fn list_machines(hub: H) -> Vec<MachineInfo> {
    hub.mirror.lock().unwrap().machines.clone()
}

#[tauri::command(async)]
pub fn list_project_dirs(hub: H, machine: Option<String>) -> Result<Vec<String>, String> {
    let machine = machine_arg(machine)?;
    data(hub.request(Some(&machine), Request::ListDirs)?)
}

#[tauri::command(async)]
pub fn list_agents(hub: H, machine: Option<String>) -> AgentsReply {
    let machine = machine.filter(|m| !m.is_empty());
    hub.request(machine.as_deref(), Request::ListAgents).and_then(data).unwrap_or_else(|e| {
        log::line("network", format!("could not list the agents: {e}"));
        agents_reply(false, None, false, None, Vec::new, vec![], false)
    })
}

#[tauri::command(async)]
pub fn list_resumable_sessions(hub: H, dir: String, machine: Option<String>, agent: Option<Harness>, custom: Option<String>) -> Result<Vec<ResumableSession>, String> {
    let machine = machine_arg(machine)?;
    let agent = agent.unwrap_or_default();
    data(hub.send_to(&machine, CommandKind::ListResumable { dir, agent, custom })?)
}

#[tauri::command(async)]
pub fn resume_session(hub: H, dir: String, session_id: String, machine: Option<String>, agent: Option<Harness>, terminal: Option<NewSessionTerminal>, custom: Option<String>) -> Result<(), String> {
    let machine = machine_arg(machine)?;
    let agent = agent.unwrap_or_default();
    hub.send_to(&machine, CommandKind::Resume { dir, session: session_id, agent, terminal, custom }).map(|_| ())
}

#[tauri::command(async)]
pub fn start_session(hub: H, dir: Option<String>, prompt: String, options: LaunchOptions, machine: Option<String>) -> Result<StartResult, String> {
    let machine = machine_arg(machine)?;
    if prompt.trim().is_empty() {
        return Err("Type a prompt first.".into());
    }
    options.validate_shape()?;
    data(hub.send_to(&machine, CommandKind::Start { dir, prompt, options })?)
}

/// My Work as the hub holds it: the main's last list.
#[tauri::command(async)]
pub fn work_state(hub: H) -> crate::hub::WorkView {
    hub.work_view()
}

/// Every machine's routines as the hub holds them, in the desktop page's shape.
#[tauri::command(async)]
pub fn routines_state(hub: H) -> serde_json::Value {
    hub.routines_view()
}

/// A request on a machine's routine, sent through the main.
#[tauri::command(async)]
pub fn routine_on(hub: H, machine: String, op: maya_core::routine::view::RoutineOp) -> Result<Option<serde_json::Value>, String> {
    hub.request(Some(&machine), maya_core::net::protocol::Request::Routine(op))
}

/// The phone has no folder picker: an item added here names no folder.
#[tauri::command(async)]
pub fn work_add(hub: H, title: String, detail: Option<String>, link: Option<String>) -> Result<(), String> {
    hub.work_add(title, detail, link)
}

#[tauri::command(async)]
pub fn work_edit(hub: H, id: String, title: String, detail: Option<String>, link: Option<String>, due: Option<u64>) -> Result<(), String> {
    hub.work_edit(id, title, detail, link, due)
}

/// Snooze: moves an item's due time.
#[tauri::command(async)]
pub fn work_due(hub: H, id: String, due: u64) -> Result<(), String> {
    hub.work_due(id, due)
}

#[tauri::command(async)]
pub fn work_close(hub: H, id: String, how: CloseHow) -> Result<(), String> {
    hub.work_close(id, how)
}

#[tauri::command(async)]
pub fn work_reopen(hub: H, id: String) -> Result<(), String> {
    hub.work_reopen(id)
}

#[tauri::command(async)]
pub fn work_deployment(hub: H, repo: String, run_id: u64, environment_ids: Vec<u64>, approve: bool) -> Result<(), String> {
    hub.work_deployment(repo, run_id, environment_ids, approve)
}

/// Review on a To do row: the main starts the review, as its Pull Requests tab does.
#[tauri::command(async)]
pub fn work_review(hub: H, pr: ReviewPr) -> Result<(), String> {
    hub.work_review(pr)
}

/// Opens a listed pull request on its forge, from the main's list.
#[tauri::command(async)]
pub fn open_review_pr(app: AppHandle, hub: H, forge: Option<GitProvider>, repo: String, number: u64) -> Result<(), String> {
    open_web(&app, &hub.work_pr_url(forge, &repo, number)?)
}

/// The main's Chat as the hub holds it: fetched on connect, then live.
#[tauri::command(async)]
pub fn chat_history(hub: H) -> Vec<Value> {
    hub.chat.lock().unwrap().turns.clone()
}

#[tauri::command(async)]
pub fn brain_status(hub: H) -> Value {
    hub.chat_status()
}

#[tauri::command(async)]
pub fn chat_send(hub: H, text: String) -> Result<(), String> {
    hub.chat_request(Request::ChatSend { text }).map(|_| ())
}

/// The next three are best effort, as on the desktop: the page waits for nothing.
#[tauri::command(async)]
pub fn chat_seen(hub: H) {
    let _ = hub.chat_request(Request::ChatSeen);
}

#[tauri::command(async)]
pub fn window_cancel(hub: H) {
    let _ = hub.chat_request(Request::WindowCancel);
}

#[tauri::command(async)]
pub fn brain_stop(hub: H) {
    let _ = hub.chat_request(Request::BrainStop);
}

#[tauri::command(async)]
pub fn network_status(hub: H) -> NetworkStatus {
    hub.status()
}

#[tauri::command(async)]
pub fn listen_stop(hub: H) -> Result<NetworkStatus, String> {
    hub.stop_listening()
}

/// What's new at start, if anything (`maya_core::whats_new` decides). A
/// brand-new install shows none and saves the version it started on.
#[tauri::command(async)]
pub fn whats_new(hub: H) -> Result<Option<maya_core::whats_new::Offer>, String> {
    let (saved, existed) = {
        let s = hub.settings.lock().unwrap();
        (s.config.last_shown_version.clone(), s.existed)
    };
    let (offer, save) = maya_core::whats_new::at_start(saved.as_deref(), env!("CARGO_PKG_VERSION"), existed);
    if let Some(v) = save {
        hub.update_config(|c| c.last_shown_version = Some(v))?;
    }
    Ok(offer)
}

/// The What's new window was closed: this version's notes have been shown.
#[tauri::command(async)]
pub fn whats_new_seen(hub: H) -> Result<(), String> {
    hub.update_config(|c| c.last_shown_version = Some(env!("CARGO_PKG_VERSION").into())).map(|_| ())
}

#[tauri::command(async)]
pub fn get_config(hub: H) -> Config {
    hub.settings.lock().unwrap().config.clone()
}

/// What the Network screen edits, from the page's config onto the saved one.
fn apply_settings(c: &mut Config, from: &Config) {
    if !from.network.name.trim().is_empty() {
        c.network.name = from.network.name.trim().to_string();
    }
    c.network.port = from.network.port;
    c.notify_on_awaiting = from.notify_on_awaiting;
    c.notify_on_completed = from.notify_on_completed;
    c.speak_notifications = from.speak_notifications;
    c.wake_word = from.wake_word;
    c.viewer_theme = from.viewer_theme;
    c.format_terminal_replies = from.format_terminal_replies;
}

/// Saves what the Network screen edits: name, port, the notification switches
/// and voice. The role and the link stay as joining left them. Turning the
/// wake word on asks for the microphone the first time.
#[tauri::command(async)]
pub fn set_config(app: AppHandle, hub: H, config: Config) -> Result<Config, String> {
    let before = hub.settings.lock().unwrap().config.clone();
    let saved = hub.update_config(|c| apply_settings(c, &config))?;
    // Only a change of the wake word reaches the voice: an unrelated save
    // must not restart a wake loop that gave up, or clear why.
    if let Some(v) = hub.voice.get().filter(|_| saved.wake_word != before.wake_word) {
        if saved.wake_word && !android::microphone_allowed(&app) {
            microphone_refused(&hub, v)?;
            return Ok(hub.settings.lock().unwrap().config.clone());
        }
        v.set_wake(saved.wake_word);
    }
    Ok(saved)
}

fn voice(hub: &H) -> Result<Arc<crate::voice::Voice>, String> {
    hub.voice.get().cloned().ok_or_else(|| "Voice is not ready.".into())
}

/// The microphone was refused: the wake word turns off and the bar says why.
fn microphone_refused(hub: &H, v: &crate::voice::Voice) -> Result<(), String> {
    hub.update_config(|c| c.wake_word = false)?;
    v.set_wake(false);
    v.failed(crate::voice::MIC_OFF, true);
    Ok(())
}

#[tauri::command(async)]
pub fn voice_view(hub: H) -> Result<crate::voice::VoiceView, String> {
    let v = voice(&hub)?;
    v.set_offer(hub.voice_offer());
    Ok(v.view())
}

/// Asks for the microphone the first time, then listens for one command.
#[tauri::command(async)]
pub fn voice_tap(app: AppHandle, hub: H) -> Result<(), String> {
    let v = voice(&hub)?;
    if !android::microphone_allowed(&app) {
        return microphone_refused(&hub, &v);
    }
    v.tap();
    Ok(())
}

/// Opens the app's page in Android's settings, where a refused microphone
/// is allowed again.
#[tauri::command(async)]
pub fn voice_open_settings(app: AppHandle) -> Result<(), String> {
    android::open_app_settings(&app)
}

#[tauri::command(async)]
pub fn voice_cancel(hub: H) -> Result<(), String> {
    voice(&hub)?.cancel();
    Ok(())
}

#[tauri::command]
pub fn log_lines() -> Vec<log::Line> {
    log::lines()
}

/// Adds a line from swap, the formatted-replies page code, to the log; the
/// source is fixed, so the page cannot name its own.
#[tauri::command(async)]
pub fn log_line(text: String) {
    log::line("swap", log::page_text(&text));
}

#[tauri::command]
pub fn log_clear() {
    log::clear()
}

#[tauri::command]
pub fn log_path(hub: H) -> String {
    hub.maya_dir.join("maya.log").to_string_lossy().into_owned()
}

/// Pairs this phone with a running main and listens to it.
#[tauri::command(async)]
pub fn network_pair(hub: H, host: String, port: u16, name: String, code: String) -> Result<NetworkStatus, String> {
    hub.join(&host, port, &name, &code)
}

/// Drops every pairing and makes this phone a new key pair.
#[tauri::command(async)]
pub fn network_new_key(hub: H) -> Result<NetworkStatus, String> {
    hub.new_key()
}

/// Asks the main to remove a device from the group.
#[tauri::command(async)]
pub fn network_remove_member(hub: H, key: String) -> Result<NetworkStatus, String> {
    hub.remove_member(&key)
}

/// Makes this phone an assistant of another device of the group.
#[tauri::command(async)]
pub fn network_join(hub: H, key: String, host: String, port: u16) -> Result<NetworkStatus, String> {
    hub.join_member(&key, &host, port)
}

#[tauri::command(async)]
pub fn local_addresses(app: AppHandle) -> Vec<String> {
    android::local_addresses(&app)
}

#[tauri::command(async)]
pub fn request_battery_exemption(app: AppHandle) -> Result<(), String> {
    android::request_battery_exemption(&app)
}

#[tauri::command(async)]
pub fn notifications_allowed(app: AppHandle) -> bool {
    android::notifications_allowed(&app)
}

/// The session of the last tapped notification, once. The id Android hands
/// back is matched to a card; after Android killed the app the card comes
/// back only once its assistant reconnects, so this waits for it a while.
#[tauri::command(async)]
pub fn pending_tap(app: AppHandle, hub: H) -> Option<String> {
    let id = android::pending_tap(&app)?;
    let found = hub.wait_for_notification(id, TAP_WAIT);
    if found.is_none() {
        log::line("android", format!("tapped notification {id}: no card for it"));
    }
    found
}

/// How long a tapped notification waits for its card.
const TAP_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_leave_the_last_version_shown_alone() {
        let mut c = Config { last_shown_version: Some("0.50.0".into()), ..Config::default() };
        apply_settings(&mut c, &Config::default());
        assert_eq!(c.last_shown_version.as_deref(), Some("0.50.0"));
    }

    #[test]
    fn settings_carry_the_viewer_look() {
        let mut c = Config::default();
        apply_settings(&mut c, &Config { viewer_theme: maya_core::config::ViewerTheme::Terminal, ..Config::default() });
        assert_eq!(c.viewer_theme, maya_core::config::ViewerTheme::Terminal);
    }

    #[test]
    fn settings_carry_formatting_the_terminal_replies() {
        let mut c = Config::default();
        apply_settings(&mut c, &Config { format_terminal_replies: false, ..Config::default() });
        assert!(!c.format_terminal_replies);
        apply_settings(&mut c, &Config::default());
        assert!(c.format_terminal_replies);
    }

    #[test]
    fn a_machine_must_be_named() {
        assert_eq!(machine_arg(None).unwrap_err(), "Choose a machine first.");
        assert_eq!(machine_arg(Some("  ".into())).unwrap_err(), "Choose a machine first.");
        assert_eq!(machine_arg(Some(" laptop ".into())).unwrap(), "laptop");
    }

    #[test]
    fn missing_data_is_an_error_not_a_panic() {
        assert_eq!(data::<Vec<Turn>>(None).unwrap_err(), "The assistant sent no result.");
        assert!(data::<Vec<Turn>>(Some(serde_json::json!([]))).unwrap().is_empty());
    }

    #[test]
    fn settings_carry_speak_and_the_wake_word() {
        let mut c = Config::default();
        let from = Config { speak_notifications: false, wake_word: true, ..Config::default() };
        apply_settings(&mut c, &from);
        assert!(!c.speak_notifications);
        assert!(c.wake_word);
    }

    #[test]
    fn the_builtins_need_no_main() {
        let all = builtin_commands();
        assert!(all.iter().any(|a| a.harness == Harness::ClaudeCode && a.commands.iter().any(|c| c.name == "compact")));
    }

    #[test]
    fn the_phone_only_ever_shows_a_notice() {
        assert_eq!(super::update_kind(), if cfg!(debug_assertions) { "off" } else { "notice" });
    }
}

#[tauri::command(async)]
pub fn remembered_sessions(hub: H) -> Vec<maya_core::remembered::RememberedRow> {
    hub.remembered()
}

#[tauri::command(async)]
pub fn resume_remembered(hub: H, rows: Vec<maya_core::remembered::RememberedRow>) -> Vec<maya_core::remembered::ResumeOutcome> {
    hub.resume_remembered(&rows)
}

/// Off the page's path: an older assistant never answers `Forget`, and the
/// send waits for it.
#[tauri::command(async)]
pub fn forget_remembered(hub: H, rows: Vec<maya_core::remembered::RememberedRow>) {
    let hub = hub.inner().clone();
    std::thread::spawn(move || hub.forget_remembered(&rows));
}

/// Tauri runs a command that is neither `async fn` nor marked `async` on
/// the app's main thread, where a wait on one of the hub's locks, the
/// settings file or a call into Android freezes the whole page. These few
/// stay there on purpose.
#[cfg(test)]
mod main_thread_tests {
    /// The commands that may run on the main thread, and why.
    const ON_MAIN_THREAD: &[(&str, &str)] = &[
        // The main thread runs commands in the order they come.
        ("live_input_remote", "keystrokes keep their order; it only hands them to the link"),
        ("update_kind", "a constant"),
        ("builtin_commands", "the phone's own copy, no lock"),
        ("log_lines", "the log's own lock, held for one line at a time"),
        ("log_clear", "the log's own lock, held for one line at a time"),
        ("log_path", "a path the hub holds, no lock"),
    ];

    /// The `#[tauri::command]` functions in `text` that are not async.
    fn sync_commands(text: &str) -> Vec<String> {
        let mut out = Vec::new();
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
        out
    }

    #[test]
    fn only_the_listed_commands_run_on_the_main_thread() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "rs") {
                found.extend(sync_commands(&std::fs::read_to_string(&path).unwrap()));
            }
        }
        found.sort();
        let mut allowed: Vec<String> = ON_MAIN_THREAD.iter().map(|(n, _)| n.to_string()).collect();
        allowed.sort();
        assert_eq!(found, allowed, "a sync command runs on the main thread: mark it #[tauri::command(async)], or list it with the reason");
    }
}
