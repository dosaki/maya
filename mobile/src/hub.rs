//! The phone's side of a joined main, with the page and the Android service
//! behind traits: the config, the client, the notifier diff and the alert
//! state. The Tauri layer (`lib.rs`, `commands.rs`) is thin on purpose, so
//! this is what the integration test drives.

use crate::alerts::{self, Action, Alerts, Kind, Post, Posted, Pressed, Switches};
use maya_core::brain::chat::KEEP;
use maya_core::config::{self, Config, NetworkRole};
use maya_core::log;
use maya_core::model::Card;
use maya_core::net::identity::{self, Keypair};
use maya_core::net::client::{check_pair_args, pair_with, reconnect, ClientHandle, ClientNotify, Executor, RequestLane, NOT_CONNECTED, NOT_PAIRED, NO_SUCH_TERMINAL, REMOVED, REQUEST_TIMEOUT};
use maya_core::net::live::{FrameSink, TermEvent, TermFrame};
use maya_core::net::protocol::{new_id, CommandKind, Request, Up, CAP_CHAT, CAP_FOLLOW, CAP_IMAGES, CAP_MIRROR, CAP_REPLIES, CAP_ROUTINES, CAP_WORK, DEFAULT_PORT};
use maya_core::net::routing::MachineInfo;
use maya_core::remembered::{self, RememberedRow, ResumeOutcome};
use maya_core::net::{AssistantLink, MirrorAccess, NetworkStatus};
use maya_core::notify::Notifier;
use maya_core::reviews::ReviewPr;
use maya_core::store::now_ms;
use maya_core::transcript::{Turn, TurnKind};
use maya_core::config::GitProvider;
use maya_core::work::reminder::{self, Fired};
use maya_core::work::action::{self, unseen_agent_items, ActionItem, CloseHow, CreatedBy, Op, OpKind, LAST_LIST, ON_THE_MAIN, WORK_TOO_OLD};
use maya_core::routine::view::{RoutinesSnapshot, SeenAlerts};
use maya_core::work::WorkSnapshot;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// What the hub tells the outside: the page's events and the service.
pub trait Sink: Send + Sync {
    fn sessions(&self, cards: &[Card]);
    /// The "was running" list for the banner.
    fn remembered(&self, _rows: &[RememberedRow]) {}
    fn network(&self, status: &NetworkStatus);
    fn service_start(&self, line: &str);
    fn service_stop(&self);
    /// A turn of the main's Chat.
    fn chat(&self, _turn: &Value) {}
    /// The main's brain status, or why this phone cannot chat.
    fn brain(&self, _status: &Value) {}
    /// The main's whole Chat, in place of what the page shows.
    fn chat_reset(&self, _turns: &[Value]) {}
    /// My Work as the page shows it.
    fn work(&self, _view: &WorkView) {}
    /// Every machine's routines, in the desktop page's `RoutinesView` shape.
    fn routines(&self, _view: &Value) {}
}

/// The config and where it is saved.
pub struct Settings {
    pub path: PathBuf,
    pub config: Config,
    /// Whether the file existed when the app started, before anything
    /// could save it: a brand-new install shows no What's new.
    pub existed: bool,
}

/// Where the config lives under the app's data directory.
pub fn settings_path(maya_dir: &Path) -> PathBuf {
    maya_dir.join("config.json")
}

/// Loads the config, filling a blank name with the device's so the main's
/// `welcome` never says "localhost". A phone saved as a main (before 0.35)
/// loads as Off with no paired assistants, and that is saved: it now only
/// joins a main.
pub fn load_settings(maya_dir: &Path, model: &str) -> Settings {
    let path = settings_path(maya_dir);
    let existed = path.exists();
    let mut config = config::load(&path);
    maya_core::whats_new::mark_new_install(&mut config, existed, env!("CARGO_PKG_VERSION"));
    if config.network.role == NetworkRole::Main {
        config.network.role = NetworkRole::Off;
        config.network.assistants.clear();
        if let Err(e) = config::save(&path, &config) {
            log::line("network", format!("could not save the settings: {e}"));
        }
        log::line("network", "this phone is no longer a main: join a main computer");
    }
    if config.network.name.trim().is_empty() {
        config.network.name = alerts::default_name(model);
    }
    Settings { path, config, existed }
}

/// The main's board while this phone has joined it.
#[derive(Default, Clone)]
pub struct MirrorView {
    pub cards: Vec<Card>,
    pub machines: Vec<MachineInfo>,
    pub remembered: Vec<RememberedRow>,
}

/// The joined main's Chat, as the page shows it.
#[derive(Default)]
pub struct ChatView {
    pub turns: Vec<Value>,
    /// The main's brain status; `None` until it says.
    pub status: Option<Value>,
    /// The turns that came while the history was on its way, which it may
    /// not hold; `None` when no history is being fetched.
    live: Option<Vec<Value>>,
}

/// Keeps as many turns as the main does.
fn keep_last(turns: &mut Vec<Value>) {
    if turns.len() > KEEP {
        turns.drain(..turns.len() - KEEP);
    }
}

/// What this phone says it can do: follow a moved main, mirror the main's
/// board, show its Chat and its My Work.
fn phone_caps() -> Vec<String> {
    vec![CAP_FOLLOW.into(), CAP_MIRROR.into(), CAP_CHAT.into(), CAP_WORK.into(), CAP_ROUTINES.into(), CAP_IMAGES.into()]
}

/// What the page gets over `"work"` and `work_state`, in the desktop page's
/// shape: the phone is always an assistant of its main.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkView {
    pub snapshot: WorkSnapshot,
    /// Connected to a main whose `welcome` lacked `CAP_WORK`: it keeps no list.
    pub main_too_old: bool,
    pub role: &'static str,
    /// The main lets this phone mirror, which answering a deployment needs.
    pub can_answer_deployments: bool,
    /// The link is down and the list is the last one the main sent.
    pub notice: Option<String>,
}

/// The joined main's routines on every machine, and the banners already posted.
#[derive(Default)]
struct RoutinesHeld {
    snapshot: RoutinesSnapshot,
    seen: SeenAlerts,
    /// The notification ids posted for routine banners, so a tap on one opens Routines.
    posted: HashSet<i32>,
}

/// The joined main's My Work.
#[derive(Default)]
struct WorkHeld {
    snapshot: WorkSnapshot,
    /// Whether the main's `welcome` listed `CAP_WORK`; `None` until it says.
    main_work: Option<bool>,
    /// The items seen on this connection; `None` until its first list,
    /// which seeds it, so what already waits is not announced.
    seen: Option<HashSet<String>>,
    /// The main sent a list since this link began: `snapshot` is its.
    has_list: bool,
    /// `(main_too_old, can_answer_deployments, notice)` as the page last got them.
    shown: Option<(bool, bool, Option<String>)>,
}


/// A change the user made on the phone.
fn by_you(kind: OpKind) -> Op {
    Op { id: new_id(), at: now_ms(), by: CreatedBy::You, kind, origin: None }
}

/// A blank box is no value.
fn given(v: Option<String>) -> Option<String> {
    v.filter(|s| !s.trim().is_empty())
}

/// What opening a live terminal says for a card that cannot show one here.
const NOT_LIVE: &str = "This session's live terminal can't be opened from here.";

/// The main's name while the link has not said it yet.
const SOME_MAIN: &str = "the main Maya";

/// Why this phone cannot chat over `link` now, or `None` when it can.
fn chat_dormant(link: &AssistantLink) -> Option<String> {
    let main = link.main_name.as_deref().unwrap_or(SOME_MAIN);
    if !link.connected {
        Some(format!("Reconnecting to {main}…"))
    } else if !link.chat {
        Some(format!("Update {main} to chat from the phone."))
    } else {
        None
    }
}

pub struct Hub {
    /// `<app data dir>/maya`: the config, the log and saved attachments.
    pub maya_dir: PathBuf,
    /// Serializes `refresh`, so a stale snapshot never overtakes a newer one.
    /// Lock order: `refresh` first, alone (its callers hold no other lock);
    /// `settings`, `notifier`, `posted`, `client`, `client_error`, `link`,
    /// `mirror`, `work`, `chat` and `terms` are taken alone, never while holding another hub lock. `stop_client`
    /// joins the client thread, which may be in a callback that calls
    /// `refresh`, so it holds no hub lock while it joins. `lane` has its own
    /// lock, never held here.
    refresh: Mutex<()>,
    pub settings: Mutex<Settings>,
    /// The client that listens to the main.
    pub client: Mutex<Option<ClientHandle>>,
    /// Why the client could not start (the key file cannot be read…);
    /// `None` once it runs. The Off status carries it to the page.
    client_error: Mutex<Option<String>>,
    /// How that client stands with the main.
    pub link: Mutex<AssistantLink>,
    /// The joined main's last board; empty otherwise.
    pub mirror: Mutex<MirrorView>,
    /// The joined main's My Work, taken alone.
    work: Mutex<WorkHeld>,
    routines: Mutex<RoutinesHeld>,
    /// The due times already reminded of, in memory only; taken alone.
    fired: Mutex<Fired>,
    /// The reminder ticker runs.
    ticker: AtomicBool,
    /// The joined main's Chat. The page's `chat` and `chat-reset` events are
    /// sent while it is held, so they reach the page in the order it changed.
    pub chat: Mutex<ChatView>,
    /// The latest history fetch; an answer to an older one is dropped.
    chat_fetch: AtomicU64,
    /// Where the page's commands go while joined.
    pub lane: Arc<RequestLane>,
    /// The live terminals the page views through the main, by sub. Never
    /// held while a viewer's sink runs or the lane sends: each sink has its
    /// own lock, taken alone, which keeps its frames in order.
    terms: Mutex<HashMap<u64, Arc<Mutex<FrameSink>>>>,
    /// The next sub; never reused, so a late frame for an old one is dropped.
    next_term: AtomicU64,
    /// This phone's key pair, read from `identity.key` once and kept.
    identity: Mutex<Option<Arc<Keypair>>>,
    /// The first mirror of the current link was seeded into the notifier.
    /// A reconnect keeps it, so an ask that began while away still notifies.
    mirror_seeded: AtomicBool,
    pub notifier: Mutex<Notifier>,
    pub posted: Mutex<Posted>,
    pub alerts: Arc<dyn Alerts>,
    pub sink: Arc<dyn Sink>,
    /// The phone's voice conversation, once the app has made it. Taken
    /// alone: `refresh` calls into it with only its own serial lock held,
    /// and it never calls back into a hub lock while it holds its own (its
    /// event gate, `events_may_speak`, runs with the voice's lock released).
    pub voice: OnceLock<Arc<crate::voice::Voice>>,
    /// On silent, vibrate or Do Not Disturb (the voice plugin's `quiet`).
    pub silenced: OnceLock<Box<dyn Fn() -> bool + Send + Sync>>,
    /// This hub, for work it hands to a thread of its own.
    me: Weak<Hub>,
    /// What `joined` answers in a test, so it needs no running client.
    #[cfg(test)]
    joined_override: Mutex<Option<bool>>,
    /// What `send_up` was given, in a test: the lane has no link there. Taken alone.
    #[cfg(test)]
    sent: Mutex<Vec<Up>>,
    /// What `request` was given, in a test. Taken alone.
    #[cfg(test)]
    pub(crate) requested: Mutex<Vec<Request>>,
    /// The joined main's `welcome` listed `CAP_IMAGES`: only then is a `ChatImage` sent.
    main_images: AtomicBool,
    /// The joined main's `welcome` listed `CAP_REPLIES`: only then is a session's replies asked.
    main_replies: AtomicBool,
}

/// Whether board events may be spoken at all: Speak is on and the phone is
/// not on silent, vibrate or Do Not Disturb. Replies are always spoken.
/// `silenced` is a call into Android, made only when Speak is on.
pub(crate) fn speaks_events(speak_on: bool, silenced: impl FnOnce() -> bool) -> bool {
    speak_on && !silenced()
}

impl Hub {
    pub fn new(maya_dir: PathBuf, settings: Settings, alerts: Arc<dyn Alerts>, sink: Arc<dyn Sink>) -> Arc<Hub> {
        Arc::new_cyclic(|me| Hub {
            me: me.clone(),
            maya_dir, settings: Mutex::new(settings), client: Mutex::new(None), client_error: Mutex::new(None), link: Mutex::new(AssistantLink::default()), refresh: Mutex::new(()), mirror: Mutex::new(MirrorView::default()), work: Mutex::new(WorkHeld::default()), routines: Mutex::new(RoutinesHeld::default()), fired: Mutex::new(Fired::default()), ticker: AtomicBool::new(false), chat: Mutex::new(ChatView::default()), chat_fetch: AtomicU64::new(0), lane: Arc::new(RequestLane::default()), terms: Mutex::new(HashMap::new()), next_term: AtomicU64::new(1), identity: Mutex::new(None), mirror_seeded: AtomicBool::new(false), notifier: Mutex::new(Notifier::default()), posted: Mutex::new(Posted::default()), alerts, sink, voice: OnceLock::new(), silenced: OnceLock::new(),
            #[cfg(test)]
            joined_override: Mutex::new(None),
            #[cfg(test)]
            sent: Mutex::new(Vec::new()),
            #[cfg(test)]
            requested: Mutex::new(Vec::new()),
            main_images: AtomicBool::new(false),
            main_replies: AtomicBool::new(false),
        })
    }

    /// The board: the joined main's mirror, greyed while the link is down.
    /// Empty until this phone joins a main; it never has cards of its own.
    pub fn cards(&self) -> Vec<Card> {
        let connected = self.link.lock().unwrap().connected;
        let mut cards = self.mirror.lock().unwrap().cards.clone();
        for c in &mut cards {
            c.stale |= !connected;
        }
        cards
    }

    /// The "was running" list the banner shows: the joined main's.
    pub fn remembered(&self) -> Vec<RememberedRow> {
        self.mirror.lock().unwrap().remembered.clone()
    }

    /// Resumes `rows`, each on its own machine, one at a time,
    /// `RESUME_GAP_MS` apart; a waiting machine's rows are skipped.
    pub fn resume_remembered(&self, rows: &[RememberedRow]) -> Vec<ResumeOutcome> {
        let plan = remembered::plan(rows);
        let mut out = Vec::new();
        for e in &plan.here {
            out.push(ResumeOutcome::of(None, e, &Err("This phone runs no sessions.".into())));
        }
        for (machine, entries) in &plan.remote {
            for (i, e) in entries.iter().enumerate() {
                if i > 0 {
                    std::thread::sleep(Duration::from_millis(remembered::RESUME_GAP_MS));
                }
                let kind = CommandKind::Resume { dir: e.dir.clone(), session: e.session_id.clone(), agent: e.agent, terminal: None, custom: None };
                out.push(ResumeOutcome::of(Some(machine), e, &self.send_to(machine, kind).map(|_| ())));
            }
        }
        for w in &plan.waiting {
            let machine = w.machine.clone().unwrap_or_default();
            out.push(ResumeOutcome::of(Some(&machine), &w.entry, &Err(remembered::waiting_for(&machine))));
        }
        self.refresh();
        out
    }

    /// Forgets `rows` on their machines. The banner updates first; the
    /// `Forget` commands follow, every group through the main, a waiting
    /// machine's too: the main drops what it holds for that machine, or its
    /// next mirror would list it again. An older assistant that never
    /// answers one is logged and ignored.
    pub fn forget_remembered(&self, rows: &[RememberedRow]) {
        let groups: Vec<_> = remembered::keys_by_machine(rows).into_iter().filter_map(|(m, _, k)| m.map(|m| (m, k))).collect();
        // The main's next mirror says so too; until then do not list them again.
        self.mirror.lock().unwrap().remembered.retain(|r| !rows.iter().any(|f| f.machine == r.machine && f.entry.key() == r.entry.key()));
        self.refresh();
        for (machine, keys) in groups {
            if let Err(e) = self.send_to(&machine, CommandKind::Forget { sessions: keys }) {
                log::line("remembered", format!("{machine} did not forget its sessions: {e}"));
            }
        }
    }

    /// This phone listens to a main.
    pub fn joined(&self) -> bool {
        #[cfg(test)]
        if let Some(joined) = *self.joined_override.lock().unwrap() {
            return joined;
        }
        self.client.lock().unwrap().is_some()
    }

    /// Sets the link and what `joined` answers, with no client running.
    #[cfg(test)]
    pub(crate) fn set_link_for_test(&self, link: AssistantLink, joined: bool) {
        *self.link.lock().unwrap() = link;
        *self.joined_override.lock().unwrap() = Some(joined);
    }

    /// Why voice is not offered, or `None` when it is: the phone must have
    /// joined a main that interprets (`CAP_VOICE`) and lets it control
    /// sessions, and be connected to it now. Withdrawn on a disconnect, it
    /// resets the conversation; `HubClientNotify` refreshes on every link
    /// change, so it comes back with the link.
    pub fn voice_offer(&self) -> Option<String> {
        if !self.joined() {
            return Some(crate::voice::NO_MAIN.into());
        }
        let link = self.link.lock().unwrap();
        let main = link.main_name.clone().unwrap_or_else(|| SOME_MAIN.into());
        if !link.connected {
            return Some(format!("Reconnecting to {main}…"));
        }
        if link.mirror != Some(MirrorAccess::Allowed) {
            return Some(format!("{main} has not allowed this phone to control its sessions."));
        }
        if !link.voice {
            return Some(format!("Update {main} to talk to Maya."));
        }
        None
    }

    /// The Chat's status: the main's, or, in its shape, why this phone
    /// cannot chat now (the page shows `dormant` in place of the input).
    pub fn chat_status(&self) -> Value {
        // `link` is released at the end of this statement, before `chat`.
        let dormant = chat_dormant(&self.link.lock().unwrap());
        if dormant.is_none() {
            if let Some(status) = self.chat.lock().unwrap().status.clone() {
                return status;
            }
        }
        serde_json::json!({"dot": "idle", "pending": null, "job": null, "ready": false, "dormant": dormant})
    }

    /// An image a session names: asked of the main only when it announced
    /// `CAP_IMAGES`, since an older one never answers a request it cannot decode.
    pub fn session_image(&self, session_id: &str, path: String) -> Result<maya_core::image::ImageData, String> {
        if !self.main_images.load(Ordering::SeqCst) {
            return Err(maya_core::net::routing::NO_IMAGES.into());
        }
        let value = self.send(session_id, |session| CommandKind::Image { session, path })?.ok_or("The assistant sent no result.")?;
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    /// A session's recent replies: asked of the main only when it announced
    /// `CAP_REPLIES`; otherwise none, not an error.
    pub fn session_replies(&self, session_id: &str, after: Option<String>) -> Result<Vec<maya_core::transcript::Reply>, String> {
        if !self.main_replies.load(Ordering::SeqCst) {
            return Ok(vec![]);
        }
        let value = self.send(session_id, |session| CommandKind::Replies { session, after })?.ok_or("The assistant sent no result.")?;
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    /// An image the main's Chat names: asked only of a main that announced
    /// `CAP_IMAGES`, since an older one would not know the request.
    pub fn chat_image(&self, path: String) -> Result<maya_core::image::ImageData, String> {
        if !self.main_images.load(Ordering::SeqCst) {
            return Err(maya_core::net::routing::NO_IMAGES.into());
        }
        let value = self.chat_request(Request::ChatImage { path })?.ok_or("The main sent no result.")?;
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    /// Sends a Chat request (`ChatSend`, `ChatSeen`, `WindowCancel`,
    /// `BrainStop`) to the joined main, only if it said it has Chat
    /// (`CAP_CHAT`): an older main never gets one. Takes `link` alone.
    pub fn chat_request(&self, request: Request) -> Result<Option<Value>, String> {
        let refused = {
            let link = self.link.lock().unwrap();
            if link.chat { None } else { chat_dormant(&link) }
        };
        if let Some(why) = refused {
            return Err(why);
        }
        self.request(None, request)
    }

    /// Empties the Chat, here and on the page; a history on its way is
    /// dropped. The ticket moves under `chat`, as `chat_fetched` reads it.
    /// Drops what the main mirrored to this phone: its board and its Chat.
    fn forget_mirror(&self) {
        *self.mirror.lock().unwrap() = MirrorView::default();
        self.forget_chat();
    }

    fn forget_chat(&self) {
        let mut c = self.chat.lock().unwrap();
        self.chat_fetch.fetch_add(1, Ordering::SeqCst);
        *c = ChatView::default();
        self.sink.chat_reset(&[]);
    }

    /// Starts a history fetch; the turns and the status that come from now
    /// on are kept for it. Returns its ticket.
    pub(crate) fn begin_chat_fetch(&self) -> u64 {
        let mut c = self.chat.lock().unwrap();
        let ticket = self.chat_fetch.fetch_add(1, Ordering::SeqCst) + 1;
        c.live = Some(vec![]);
        c.status = None;
        ticket
    }

    /// The main's answer to `ChatHistory` (`{turns, status}`) replaces the
    /// turns and the page's list, keeping the turns and the status that came
    /// after the main read its history. An answer to an older fetch is dropped.
    pub(crate) fn chat_fetched(&self, ticket: u64, answer: Result<Option<Value>, String>) {
        let history = answer.and_then(|v| v.ok_or_else(|| "no answer".to_string())).and_then(|mut v| {
            let turns = serde_json::from_value::<Vec<Value>>(v["turns"].take()).map_err(|e| e.to_string())?;
            Ok((turns, v["status"].take()))
        });
        {
            let mut c = self.chat.lock().unwrap();
            if self.chat_fetch.load(Ordering::SeqCst) != ticket {
                return;
            }
            let live = c.live.take().unwrap_or_default();
            let (mut turns, status) = match history {
                Ok(h) => h,
                Err(e) => {
                    log::line("network", format!("could not fetch the main's Chat: {e}"));
                    return;
                }
            };
            for t in live {
                if !turns.contains(&t) {
                    turns.push(t);
                }
            }
            keep_last(&mut turns);
            c.turns = turns;
            c.status = c.status.take().or(Some(status).filter(|s| !s.is_null()));
            self.sink.chat_reset(&c.turns);
        }
        self.sink.brain(&self.chat_status());
    }

    /// Fetches the main's Chat on a thread of its own: the client thread,
    /// which calls this, is the one that carries the answer. The lane opens
    /// just after the callbacks that start this, so a fetch made before it
    /// is tried again.
    fn fetch_chat(self: &Arc<Self>) {
        let ticket = self.begin_chat_fetch();
        let hub = self.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + REQUEST_TIMEOUT;
            let answer = loop {
                match hub.request(None, Request::ChatHistory) {
                    Err(e) if e == NOT_CONNECTED && Instant::now() < deadline && hub.chat_fetch.load(Ordering::SeqCst) == ticket => std::thread::sleep(Duration::from_millis(25)),
                    answer => break answer,
                }
            };
            hub.chat_fetched(ticket, answer);
        });
    }

    /// Puts a finished turn's whole last message in its notification: the
    /// board carries only its first 200 characters. Asked on a thread of its
    /// own after the post, and dropped if the notification is gone by then.
    fn fill_finished(&self, post: Post) {
        let Some(hub) = self.me.upgrade() else { return };
        std::thread::spawn(move || {
            let turns = hub.send(&post.session_id, |session| CommandKind::History { session }).and_then(|d| serde_json::from_value::<Vec<Turn>>(d.unwrap_or_default()).map_err(|e| e.to_string()));
            let last = match turns {
                Ok(turns) => turns.into_iter().rev().find(|t| t.kind == TurnKind::Assistant && !t.text.trim().is_empty()),
                Err(e) => return log::line("notify", format!("last message of {}: {e}", post.session_id)),
            };
            let Some(last) = last else { return };
            let long_body = alerts::finished_text(&last.text);
            if long_body == post.long_body {
                return;
            }
            // Held across the post, so a clear cannot slip in between.
            let posted = hub.posted.lock().unwrap();
            if posted.has(&post.session_id, Kind::Finished) {
                hub.alerts.post(&Post { long_body, update: true, ..post });
            }
        });
    }

    /// Sends what a notification's button answered, as the card would. When
    /// it fails, the notification comes back with why and its buttons, as
    /// long as the card still waits on it.
    pub fn answer_pressed(&self, pressed: &Pressed) {
        let Err(e) = self.request(None, Request::Command(alerts::command_for(pressed))) else { return };
        log::line("notify", format!("answer from a notification for {}: {e}", pressed.session_id));
        let Some(card) = self.cards().into_iter().find(|c| c.session_id == pressed.session_id) else { return };
        let kind = match card.state {
            maya_core::model::State::Awaiting => Kind::Decision,
            maya_core::model::State::Completed => Kind::Finished,
            _ => return,
        };
        let posted = self.posted.lock().unwrap();
        if posted.has(&card.session_id, kind) {
            self.alerts.post(&alerts::failed_post(&card, kind, &e));
        }
    }

    /// `speaks_events` now, for a board event that waited behind a
    /// conversation: the voice asks this as it is about to speak it, with
    /// none of its locks held. Takes `settings` alone and briefly; the
    /// `silenced` call into Android runs after it is released.
    pub fn events_may_speak(&self) -> bool {
        let speak_on = self.settings.lock().unwrap().config.speak_notifications;
        speaks_events(speak_on, || self.silenced.get().is_some_and(|f| f()))
    }

    /// Sends a request to the joined main and waits for its answer.
    pub fn request(&self, machine: Option<&str>, request: Request) -> Result<Option<Value>, String> {
        {
            let link = self.link.lock().unwrap();
            if link.mirror == Some(MirrorAccess::Unsupported) {
                let main = link.main_name.clone().unwrap_or_else(|| "The main Maya".into());
                return Err(format!("{main} runs an older Maya that cannot share its sessions. Update it."));
            }
        }
        #[cfg(test)]
        self.requested.lock().unwrap().push(request.clone());
        self.lane.request(machine.map(str::to_string), request, REQUEST_TIMEOUT)
    }

    /// `(main_too_old, can_answer_deployments)` now. Takes `link`, then `work`, each alone.
    fn work_flags(&self) -> (bool, bool) {
        let (too_old, mirror, _) = self.work_state();
        (too_old, mirror)
    }

    /// `(main_too_old, can_answer_deployments, notice)` now: the notice
    /// while the link is down and the main's last list is shown. Takes
    /// `link`, then `work`, each alone.
    fn work_state(&self) -> (bool, bool, Option<String>) {
        let (connected, mirror) = {
            let l = self.link.lock().unwrap();
            (l.connected, l.mirror == Some(MirrorAccess::Allowed))
        };
        let w = self.work.lock().unwrap();
        let notice = (!connected && w.has_list).then(|| LAST_LIST.to_string());
        (connected && w.main_work == Some(false), mirror, notice)
    }

    /// My Work as the page shows it.
    pub fn work_view(&self) -> WorkView {
        let (main_too_old, can_answer_deployments, notice) = self.work_state();
        let snapshot = self.work.lock().unwrap().snapshot.clone();
        WorkView { snapshot, main_too_old, role: "assistant", can_answer_deployments, notice }
    }

    /// Tells the page My Work.
    fn show_work(&self) {
        let view = self.work_view();
        self.work.lock().unwrap().shown = Some((view.main_too_old, view.can_answer_deployments, view.notice.clone()));
        self.sink.work(&view);
    }

    /// Tells the page My Work when a change of the link moved what it says
    /// about the main (a link that goes down or comes back included); the
    /// list itself comes with `take_work`.
    fn work_flags_moved(&self) {
        let state = Some(self.work_state());
        if self.work.lock().unwrap().shown != state {
            self.show_work();
        }
    }

    /// Drops the last main's My Work, here and on the page.
    fn forget_work(&self) {
        *self.work.lock().unwrap() = WorkHeld::default();
        self.show_work();
        self.forget_routines();
    }

    /// The routines of every machine, as the desktop page's `RoutinesView`:
    /// the phone has none of its own, so every row is another machine's.
    pub fn routines_view(&self) -> Value {
        let others = self.routines.lock().unwrap().snapshot.machines.clone();
        serde_json::json!({ "routines": [], "waiting": [], "scheduler": true, "phone": true, "answersOthers": true, "others": others })
    }

    /// Drops the last main's routines and the banners seen, here and on the page.
    fn forget_routines(&self) {
        *self.routines.lock().unwrap() = RoutinesHeld::default();
        self.sink.routines(&self.routines_view());
    }

    /// Keeps the main's `Down::Routines`, posts each banner not posted yet
    /// (never spoken), and tells the page. Takes `routines` alone.
    pub(crate) fn take_routines(&self, snap: RoutinesSnapshot) {
        let fresh = {
            let mut held = self.routines.lock().unwrap();
            let h = &mut *held;
            let fresh = h.seen.fresh(&snap.machines, now_ms());
            h.snapshot = snap;
            fresh
        };
        for (machine, alert) in &fresh {
            let post = alerts::routine_post(machine, alert);
            self.routines.lock().unwrap().posted.insert(post.id);
            self.alerts.post(&post);
        }
        self.sink.routines(&self.routines_view());
    }

    /// Keeps the main's `Down::Work`, shows it, and announces each open
    /// item an agent added since the connection's first list.
    pub(crate) fn take_work(&self, snap: WorkSnapshot) {
        let fresh: Vec<ActionItem> = {
            let mut held = self.work.lock().unwrap();
            let w = &mut *held;
            let fresh = if let Some(seen) = w.seen.as_mut() {
                unseen_agent_items(seen, &snap.actions)
            } else {
                w.seen = Some(snap.actions.iter().map(|i| i.id.clone()).collect());
                vec![]
            };
            w.snapshot = snap;
            w.has_list = true;
            fresh
        };
        self.announce_work(&fresh);
        self.show_work();
    }

    /// A notification for the items agents added (one for several that
    /// came at once), behind the switch and spoken as an ask's
    /// notification is. Takes `settings` alone.
    fn announce_work(&self, fresh: &[ActionItem]) {
        if fresh.is_empty() {
            return;
        }
        let (awaiting, speak_on) = {
            let s = self.settings.lock().unwrap();
            (s.config.notify_on_awaiting, s.config.speak_notifications)
        };
        let Some(added) = action::added(fresh) else { return };
        log::line("work", added.headline());
        if !awaiting {
            return;
        }
        let may_speak = speaks_events(speak_on, || self.silenced.get().is_some_and(|f| f()));
        let mut p = alerts::work_post(&added, fresh);
        if let (true, Some(v), Some(line)) = (may_speak, self.voice.get(), p.spoken.as_deref()) {
            p.quiet = v.announce(line);
        }
        self.alerts.post(&p);
    }

    /// Sends a change of the list to the main, as the user's.
    fn work_action(&self, kind: OpKind) -> Result<(), String> {
        if self.work_flags().0 {
            return Err(WORK_TOO_OLD.into());
        }
        self.request(None, Request::Action(by_you(kind))).map(|_| ())
    }

    pub fn work_add(&self, title: String, detail: Option<String>, link: Option<String>) -> Result<(), String> {
        let (detail, link) = (given(detail), given(link));
        action::validate(&title, detail.as_deref(), link.as_deref())?;
        self.work_action(OpKind::Add { title, detail, link, source: None, title_by: None, due: None })
    }

    /// Saves the Edit form: every field as it stands, a blank one cleared.
    pub fn work_edit(&self, id: String, title: String, detail: Option<String>, link: Option<String>, due: Option<u64>) -> Result<(), String> {
        let (detail, link) = (given(detail), given(link));
        action::validate(&title, detail.as_deref(), link.as_deref())?;
        self.work_action(OpKind::Edit { item: id, title: Some(title), detail: Some(detail), link: Some(link), due: Some(due) })
    }

    /// Moves an item's due time (Snooze).
    pub fn work_due(&self, id: String, due: u64) -> Result<(), String> {
        self.work_action(OpKind::Edit { item: id, title: None, detail: None, link: None, due: Some(Some(due)) })
    }

    /// Posts a notification for the held items that have come due since
    /// the last check, and repaints My Work so they show as due. Nothing
    /// before the main's first list of this link. Takes `work`, then
    /// `fired`, each alone.
    pub fn check_due(&self, now: u64) {
        let items = {
            let w = self.work.lock().unwrap();
            if !w.has_list {
                return;
            }
            w.snapshot.actions.clone()
        };
        let fire = reminder::to_fire(&items, &mut self.fired.lock().unwrap(), now);
        if fire.is_empty() {
            return;
        }
        log::line("work", reminder::lines(&fire).spoken);
        self.alerts.post(&alerts::reminder_post(&fire));
        self.show_work();
    }

    /// Starts the thread that checks for due reminders every 15 s, once
    /// for this hub; it ends with the hub.
    fn start_ticker(&self) {
        if self.ticker.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.me.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(15));
            let Some(hub) = me.upgrade() else { break };
            hub.check_due(now_ms());
        });
    }

    pub fn work_close(&self, id: String, how: CloseHow) -> Result<(), String> {
        self.work_action(OpKind::Close { item: id, how })
    }

    pub fn work_reopen(&self, id: String) -> Result<(), String> {
        self.work_action(OpKind::Reopen { item: id })
    }

    /// Approve or Reject on a deployment row, answered by the main.
    pub fn work_deployment(&self, repo: String, run_id: u64, environment_ids: Vec<u64>, approve: bool) -> Result<(), String> {
        let (too_old, may_mirror) = self.work_flags();
        if too_old {
            return Err(WORK_TOO_OLD.into());
        }
        if !may_mirror {
            return Err(ON_THE_MAIN.into());
        }
        self.request(None, Request::Deployment { run_id, repo, environment_ids, approve }).map(|_| ())
    }

    /// Review on a review row: the main starts the review.
    pub fn work_review(&self, pr: ReviewPr) -> Result<(), String> {
        if self.work_flags().0 {
            return Err(WORK_TOO_OLD.into());
        }
        self.request(None, Request::Review { pr }).map(|_| ())
    }

    /// A listed pull request's page, from the main's list, never from the
    /// page; no forge is GitHub, as on the desktop.
    pub fn work_pr_url(&self, forge: Option<GitProvider>, repo: &str, number: u64) -> Result<String, String> {
        let forge = forge.unwrap_or_default();
        let w = self.work.lock().unwrap();
        w.snapshot.prs.iter().find(|p| p.forge == forge && p.repo == repo && p.number == number).map(|p| p.url.clone()).ok_or_else(|| "That pull request is no longer listed.".into())
    }

    /// Opens the live terminal of the board's `session` to `sink`, through
    /// the main; its frames come back to `sink` (`term_frame`). Returns the
    /// sub for `term_input` and `term_detach`. While the main is not
    /// connected the sub is told `Lost` at once, so the viewer tries again
    /// as it does after any dropped link.
    pub fn term_attach(&self, session: &str, sink: FrameSink) -> Result<u64, String> {
        let card = self.cards().into_iter().find(|c| c.session_id == session && c.live).ok_or(NOT_LIVE)?;
        let sub = self.next_term.fetch_add(1, Ordering::SeqCst);
        // In before the attach goes out, so no frame for it is dropped.
        self.terms.lock().unwrap().insert(sub, Arc::new(Mutex::new(sink)));
        // Checked once the sub is in: a link that goes after this tells it
        // `Lost` (`lose_terms` follows the link's reset), so no sub outlives it.
        let connected = self.link.lock().unwrap().connected;
        let sent = if connected { self.send_up(Up::TermAttach { sub, machine: card.machine, session: session.into() }) } else { Err(NOT_CONNECTED.into()) };
        if sent.is_err() {
            // Out of the map before it is told: the sink may attach again.
            let taken = self.terms.lock().unwrap().remove(&sub);
            if let Some(sink) = taken {
                (sink.lock().unwrap_or_else(|e| e.into_inner()))(TermFrame { seq: 0, event: TermEvent::Lost });
            }
        }
        Ok(sub)
    }

    /// Types `data`, base64, into the live terminal `sub`.
    pub fn term_input(&self, sub: u64, data: String) -> Result<(), String> {
        if !self.terms.lock().unwrap().contains_key(&sub) {
            return Err(NO_SUCH_TERMINAL.into());
        }
        self.send_up(Up::TermInput { sub, data })
    }

    /// Stops viewing the live terminal `sub`. A frame already on its way may
    /// still reach its sink just after.
    pub fn term_detach(&self, sub: u64) {
        let open = self.terms.lock().unwrap().remove(&sub).is_some();
        if open {
            let _ = self.send_up(Up::TermDetach { sub });
        }
    }

    /// Sends `up` to the main on the lane; a test keeps it too.
    fn send_up(&self, up: Up) -> Result<(), String> {
        #[cfg(test)]
        self.sent.lock().unwrap().push(up.clone());
        self.lane.send(up)
    }

    /// Tells every live viewer its link is gone (`Lost`, so it attaches
    /// again) and forgets them all.
    fn lose_terms(&self) {
        let sinks: Vec<_> = self.terms.lock().unwrap().drain().map(|(_, s)| s).collect();
        for sink in sinks {
            (sink.lock().unwrap_or_else(|e| e.into_inner()))(TermFrame { seq: 0, event: TermEvent::Lost });
        }
    }

    /// Adds a viewer as an attach would, with nothing sent to the main.
    #[cfg(test)]
    pub(crate) fn insert_term_for_test(&self, sink: FrameSink) -> u64 {
        let sub = self.next_term.fetch_add(1, Ordering::SeqCst);
        self.terms.lock().unwrap().insert(sub, Arc::new(Mutex::new(sink)));
        sub
    }

    /// The session whose notification has this id, if its card is on the
    /// board; `MY_WORK_TAP` for an action item's.
    pub fn session_for_notification(&self, id: i32) -> Option<String> {
        if alerts::is_work_notification(id) {
            let routine = self.routines.lock().unwrap().posted.contains(&id);
            return Some(if routine { alerts::ROUTINES_TAP } else { alerts::MY_WORK_TAP }.into());
        }
        self.cards().into_iter().map(|c| c.session_id).find(|s| alerts::notification_id(s) == id)
    }

    /// `session_for_notification`, waiting up to `timeout` for the card.
    pub fn wait_for_notification(&self, id: i32, timeout: Duration) -> Option<String> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(s) = self.session_for_notification(id) {
                return Some(s);
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Repaints the page and posts or clears notifications for what changed.
    /// Runs on every new mirror and every change of the link.
    pub fn refresh(&self) {
        let _serial = self.refresh.lock().unwrap();
        let cards = self.cards();
        let (fresh, finished) = {
            let mut n = self.notifier.lock().unwrap();
            // The main sends its judging cards as Working: nothing is held here.
            (n.take_new(&cards), n.take_finished(&cards, &std::collections::HashSet::new()))
        };
        let (switches, speak_on) = {
            let s = self.settings.lock().unwrap();
            (Switches { awaiting: s.config.notify_on_awaiting, completed: s.config.notify_on_completed }, s.config.speak_notifications)
        };
        let actions = alerts::plan(&cards, &fresh, &finished, &mut self.posted.lock().unwrap(), switches);
        // First, so an event arriving as voice comes or goes sees the new
        // offer. No hub lock but the serial one is held here: the voice's
        // callbacks (the page event, the plugin queue) take none.
        if let Some(v) = self.voice.get() {
            v.set_offer(self.voice_offer());
        }
        // Asked only when there is something to post: it is a call into Android.
        let mut events_spoken = None;
        for a in actions {
            match a {
                Action::Post(mut p) => {
                    let may_speak = *events_spoken.get_or_insert_with(|| speaks_events(speak_on, || self.silenced.get().is_some_and(|f| f())));
                    if let (true, Some(v), Some(line)) = (may_speak, self.voice.get(), p.spoken.as_deref()) {
                        // Spoken (now or once the conversation is idle): post without a sound.
                        p.quiet = v.announce(line);
                    }
                    self.alerts.post(&p);
                    if p.kind == Kind::Finished {
                        self.fill_finished(p);
                    }
                }
                Action::Clear(id) => self.alerts.clear(id),
            }
        }
        self.sink.sessions(&cards);
        self.sink.remembered(&self.remembered());
    }

    /// The status as the Network screen shows it: the link while this phone
    /// listens to a main, Off otherwise, with why the client could not start.
    pub fn status(&self) -> NetworkStatus {
        if self.client.lock().unwrap().is_some() {
            let assistant = self.link.lock().unwrap().clone();
            return self.with_pair_again(NetworkStatus { role: NetworkRole::Assistant, assistant, ..Default::default() });
        }
        let main_error = self.client_error.lock().unwrap().clone();
        self.with_pair_again(NetworkStatus { role: NetworkRole::Off, main_error, ..Default::default() })
    }

    /// The group's devices for the page, this phone first. Only while the
    /// config's role is not Off, so a status never makes a key.
    fn devices(&self) -> Vec<maya_core::net::group::DeviceRow> {
        let network = self.settings.lock().unwrap().config.network.clone();
        if network.role == NetworkRole::Off {
            return vec![];
        }
        match self.identity() {
            Ok(id) => maya_core::net::group::device_rows(&network, &maya_core::net::group::me(&network, &id.public_b64())),
            Err(_) => vec![],
        }
    }

    /// Asks the main to remove a device from the group.
    pub fn remove_member(&self, key: &str) -> Result<NetworkStatus, String> {
        self.request(None, Request::RemoveMember { key: key.to_string() }).map_err(|e| if e == NOT_CONNECTED { "Connect to the main Maya to remove a device.".to_string() } else { e })?;
        Ok(self.status())
    }

    /// Makes this phone an assistant of another device of the group and
    /// listens to it. Nothing is saved when the device cannot be the main.
    pub fn join_member(self: &Arc<Self>, key: &str, host: &str, port: u16) -> Result<NetworkStatus, String> {
        let my_key = self.identity()?.public_b64();
        let mut probe = self.settings.lock().unwrap().config.network.clone();
        maya_core::net::group::join(&mut probe, &my_key, key, host, port)?;
        self.update_config(|c| {
            let _ = maya_core::net::group::join(&mut c.network, &my_key, key, host, port);
        })?;
        self.start_client();
        Ok(self.status())
    }

    /// The core never fills `pair_again`; it is the config's, so every
    /// status that reaches the page goes through here.
    fn with_pair_again(&self, mut status: NetworkStatus) -> NetworkStatus {
        status.with_config(&self.settings.lock().unwrap().config.network);
        status.devices = self.devices();
        status
    }

    /// This phone's key pair, from `identity.key` beside its config.
    pub fn identity(&self) -> Result<Arc<Keypair>, String> {
        let mut held = self.identity.lock().unwrap();
        if let Some(k) = held.as_ref() {
            return Ok(k.clone());
        }
        let k = Arc::new(identity::load_or_create(&self.maya_dir.join(identity::FILE))?);
        *held = Some(k.clone());
        Ok(k)
    }

    /// Drops every pairing and makes a fresh key: the link stops and the
    /// role goes Off. Nothing stops or changes unless both the config and
    /// the key file are written.
    pub fn new_key(&self) -> Result<NetworkStatus, String> {
        let before = self.settings.lock().unwrap().config.clone();
        self.update_config(|c| maya_core::net::group::start_afresh(&mut c.network))?;
        let mut held = self.identity.lock().unwrap();
        match identity::replace(&self.maya_dir.join(identity::FILE)) {
            Ok(k) => *held = Some(Arc::new(k)),
            Err(e) => {
                drop(held);
                let _ = self.update_config(|c| *c = before);
                return Err(e);
            }
        }
        drop(held);
        self.stop_client();
        let status = self.status();
        self.sink.network(&status);
        Ok(status)
    }

    /// Changes the config with `f` and saves it; the config in memory
    /// changes only once the save succeeded.
    pub fn update_config(&self, f: impl FnOnce(&mut Config)) -> Result<Config, String> {
        let mut s = self.settings.lock().unwrap();
        let mut next = s.config.clone();
        f(&mut next);
        config::save(&s.path, &next).map_err(|e| format!("Could not save the settings: {e}"))?;
        s.config = next.clone();
        Ok(next)
    }

    /// Listens to the main in the config and mirrors its board; the keep-awake
    /// service runs meanwhile.
    pub fn start_client(self: &Arc<Self>) {
        self.start_ticker();
        // The old client and the last link's state go before the new client
        // starts, so its first mirror is never wiped behind it. A new link
        // seeds the notifier afresh and shows none of the last one's cards.
        let old = self.client.lock().unwrap().take();
        if let Some(old) = old {
            old.stop();
        }
        *self.link.lock().unwrap() = AssistantLink { retrying: true, ..Default::default() };
        self.mirror_seeded.store(false, Ordering::SeqCst);
        *self.mirror.lock().unwrap() = MirrorView::default();
        // The new link's main knows none of the old one's subs. After the
        // link and the board go, so a viewer told `Lost` that attaches again
        // is refused, not sent on the old link, which may still be up: its
        // client is stopped, not joined, and its `disconnected` is silenced.
        self.lose_terms();
        self.forget_chat();
        self.forget_work();
        let key = match self.identity() {
            Ok(k) => k,
            Err(e) => {
                log::line("network", format!("not listening to the main: {e}"));
                *self.client_error.lock().unwrap() = Some(e);
                self.sink.network(&self.status());
                return;
            }
        };
        let weak = Arc::downgrade(self);
        let handle = ClientHandle::spawn(move |stop| {
            let notify: Arc<dyn ClientNotify> = Arc::new(HubClientNotify { hub: weak.clone(), stop: stop.clone() });
            let config_of = move || weak.upgrade().map(|h| h.settings.lock().unwrap().config.network.clone()).unwrap_or_default();
            reconnect(&config_of, key, Arc::new(NoSessions), notify, &stop);
        });
        *self.client.lock().unwrap() = Some(handle);
        *self.client_error.lock().unwrap() = None;
        // A mirror that landed before the handle was in shows now.
        self.refresh();
        self.sink.service_start(&alerts::service_line(SOME_MAIN, false));
        self.sink.network(&self.status());
    }

    /// Stops listening: the role goes Off and the link is forgotten.
    pub fn stop_listening(&self) -> Result<NetworkStatus, String> {
        // Saved first: if the save fails, the phone keeps listening as before.
        self.update_config(|c| {
            c.network.role = NetworkRole::Off;
            c.network.main_host.clear();
            c.network.main_port = 0;
            c.network.main_key.clear();
        })?;
        self.stop_client();
        let status = self.status();
        self.sink.network(&status);
        Ok(status)
    }

    /// Pairs with a running main and listens to it. A phone that was joined
    /// to another main listens to that one again if the pairing fails.
    pub fn join(self: &Arc<Self>, host: &str, port: u16, name: &str, code: &str) -> Result<NetworkStatus, String> {
        let (host, code) = check_pair_args(host, code)?;
        let port = if port == 0 { DEFAULT_PORT } else { port };
        let name = match name.trim() {
            "" => self.settings.lock().unwrap().config.network.name.clone(),
            n => n.to_string(),
        };
        let identity = self.identity()?;
        let was_joined = self.joined();
        self.stop_client();
        let paired = pair_with(Arc::new(NoSessions), identity, &host, port, &name, &code, phone_caps()).and_then(|(main, main_key)| {
            self.update_config(|c| {
                c.network.role = NetworkRole::Assistant;
                c.network.main_host = host.clone();
                c.network.main_port = port;
                c.network.name = name.clone();
                c.network.main_key = main_key;
                c.network.pair_again = false;
            })
            .map(|_| main)
        });
        match paired {
            Ok(main) => {
                log::line("network", format!("joined {main}"));
                self.start_client();
                Ok(self.status())
            }
            Err(e) => {
                // The config is unchanged, so this reconnects to the main it had.
                if was_joined {
                    self.start_client();
                }
                Err(e)
            }
        }
    }

    /// Stops listening to the main without changing the config; the board
    /// and the link are forgotten. Holds no hub lock while it joins the
    /// client thread, which may be inside a callback that refreshes.
    pub fn stop_client(&self) {
        let client = self.client.lock().unwrap().take();
        if let Some(c) = client {
            c.stop_and_join();
            self.sink.service_stop();
        }
        *self.link.lock().unwrap() = AssistantLink::default();
        *self.mirror.lock().unwrap() = MirrorView::default();
        self.forget_chat();
        self.forget_work();
        self.lose_terms();
        self.refresh();
    }

    /// Sends a session command to the main, which routes it to the machine
    /// that lists the session. There are no local sessions.
    pub fn send(&self, session_id: &str, kind: impl FnOnce(String) -> CommandKind) -> Result<Option<Value>, String> {
        self.request(None, Request::Command(kind(session_id.to_string())))
    }

    /// Sends a command to a machine by its label (start, resume, listings),
    /// through the main.
    pub fn send_to(&self, machine: &str, kind: CommandKind) -> Result<Option<Value>, String> {
        self.request(Some(machine), Request::Command(kind))
    }
}

/// The phone while it listens: no sessions, so every command is refused.
pub(crate) struct NoSessions;

impl Executor for NoSessions {
    fn execute(&self, _: CommandKind) -> Result<Option<Value>, String> {
        Err("This phone runs no sessions.".into())
    }
    fn board(&self) -> (Vec<Card>, Vec<String>) {
        (vec![], vec![])
    }
}

/// The client's line to the hub.
struct HubClientNotify {
    hub: Weak<Hub>,
    stop: Arc<AtomicBool>,
}

impl HubClientNotify {
    /// Repaints the board, so its cards grey or come back with the link.
    fn refresh(&self) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Some(h) = self.hub.upgrade() {
            h.refresh();
        }
    }

    /// Tells the page the Chat's status, so its note follows the link.
    fn brain(&self) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Some(h) = self.hub.upgrade() {
            h.sink.brain(&h.chat_status());
        }
    }

    fn set(&self, f: impl FnOnce(&mut AssistantLink)) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let Some(h) = self.hub.upgrade() else { return };
        let line = {
            let mut l = h.link.lock().unwrap();
            f(&mut l);
            alerts::service_line(l.main_name.as_deref().unwrap_or(SOME_MAIN), l.connected)
        };
        h.alerts.service_line(&line);
        h.sink.network(&h.status());
        h.work_flags_moved();
    }
}

impl ClientNotify for HubClientNotify {
    fn paired(&self, _: &str) {}
    fn via_relay(&self, yes: bool) {
        self.set(|l| l.via_relay = yes);
    }
    fn connected(&self, main_name: &str) {
        // The new connection's main says again whether it keeps My Work,
        // and its first list is what already waits.
        if let Some(h) = self.hub.upgrade().filter(|_| !self.stop.load(Ordering::SeqCst)) {
            let mut w = h.work.lock().unwrap();
            w.main_work = None;
            w.seen = None;
            drop(w);
            h.main_images.store(false, Ordering::SeqCst);
            h.main_replies.store(false, Ordering::SeqCst);
        }
        let name = main_name.to_string();
        // `via_relay` was told just before this and stays.
        self.set(|l| *l = AssistantLink { connected: true, main_name: Some(name), error: None, retrying: false, mirror: None, voice: false, chat: false, wake_word: None, via_relay: l.via_relay });
        self.refresh();
    }
    fn disconnected(&self, error: &str) {
        // Every live viewer's link has gone with it; each attaches again.
        if !self.stop.load(Ordering::SeqCst) {
            if let Some(h) = self.hub.upgrade() {
                h.lose_terms();
            }
        }
        let retrying = error != NOT_PAIRED && error != REMOVED;
        self.set(|l| {
            l.connected = false;
            l.via_relay = false;
            l.error = Some(error.to_string());
            l.retrying = retrying;
        });
        self.refresh();
        self.brain();
    }
    /// Keeps the group the main sent, only from the main this phone follows.
    /// Nothing is saved when it changes nothing.
    fn group(&self, group: maya_core::net::group::GroupCopy, from: &str) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let Some(h) = self.hub.upgrade() else { return };
        let Ok(id) = h.identity() else { return };
        let my_key = id.public_b64();
        let mut probe = h.settings.lock().unwrap().config.network.clone();
        if !maya_core::net::group::adopt_from_main(&mut probe, &my_key, from, &group) {
            return;
        }
        match h.update_config(|c| {
            maya_core::net::group::adopt_from_main(&mut c.network, &my_key, from, &group);
        }) {
            Ok(_) => h.sink.network(&h.status()),
            Err(e) => log::line("network", format!("could not save the group: {e}")),
        }
    }
    fn removed(&self) {
        // A removed phone mirrors nothing: its board and Chat go, and the tab hides.
        if let Some(h) = self.hub.upgrade() {
            h.forget_mirror();
            h.forget_work();
            h.lose_terms();
        }
        self.set(|l| {
            l.connected = false;
            l.via_relay = false;
            l.error = Some(REMOVED.into());
            l.retrying = false;
            l.mirror = None;
        });
        self.refresh();
    }
    fn caps(&self) -> Vec<String> {
        phone_caps()
    }
    fn mirror_offer(&self, offered: Option<bool>) {
        let Some(h) = self.hub.upgrade() else { return };
        let access = match offered {
            Some(true) => MirrorAccess::Allowed,
            Some(false) => MirrorAccess::Refused,
            None => MirrorAccess::Unsupported,
        };
        if access != MirrorAccess::Allowed {
            h.forget_mirror();
        }
        self.set(|l| l.mirror = Some(access));
        h.refresh();
    }
    /// Called just after `connected` (which clears `chat`): a main with
    /// Chat that lets this phone mirror it is asked for its history now.
    fn main_caps(&self, caps: &[String]) {
        let voice = caps.iter().any(|c| c == maya_core::net::protocol::CAP_VOICE);
        let chat = caps.iter().any(|c| c == CAP_CHAT);
        if let Some(h) = self.hub.upgrade().filter(|_| !self.stop.load(Ordering::SeqCst)) {
            h.work.lock().unwrap().main_work = Some(caps.iter().any(|c| c == CAP_WORK));
            h.main_images.store(caps.iter().any(|c| c == CAP_IMAGES), Ordering::SeqCst);
            h.main_replies.store(caps.iter().any(|c| c == CAP_REPLIES), Ordering::SeqCst);
        }
        self.set(|l| {
            l.voice = voice;
            l.chat = chat;
        });
        if !chat {
            // The last main's turns are not this one's.
            if let Some(h) = self.hub.upgrade() {
                h.forget_chat();
            }
        }
        // So the voice's offer follows the link.
        self.refresh();
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let Some(h) = self.hub.upgrade() else { return };
        // The last link's status is stale; the history brings the main's.
        h.chat.lock().unwrap().status = None;
        self.brain();
        if chat && h.link.lock().unwrap().mirror == Some(MirrorAccess::Allowed) {
            h.fetch_chat();
        }
    }
    fn chat_turn(&self, turn: Value) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let Some(h) = self.hub.upgrade() else { return };
        let mut c = h.chat.lock().unwrap();
        if let Some(live) = c.live.as_mut() {
            live.push(turn.clone());
        }
        c.turns.push(turn);
        keep_last(&mut c.turns);
        h.sink.chat(c.turns.last().unwrap());
    }
    fn brain_status(&self, status: Value) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let Some(h) = self.hub.upgrade() else { return };
        h.chat.lock().unwrap().status = Some(status);
        self.brain();
    }
    fn main_wake_word(&self, word: Option<&str>) {
        let Some(h) = self.hub.upgrade() else { return };
        if h.link.lock().unwrap().wake_word.as_deref() == word {
            return;
        }
        self.set(|l| l.wake_word = word.map(String::from));
        if let Some(v) = h.voice.get() {
            v.set_wake_word(&maya_core::wake::wake_word(word));
        }
    }
    fn mirrored_remembered(&self, rows: Vec<RememberedRow>) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Some(h) = self.hub.upgrade() {
            h.mirror.lock().unwrap().remembered = rows;
        }
    }
    fn mirrored(&self, allowed: bool, cards: Vec<Card>, machines: Vec<MachineInfo>) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let Some(h) = self.hub.upgrade() else { return };
        if !allowed {
            *h.mirror.lock().unwrap() = MirrorView::default();
            h.forget_chat();
            self.set(|l| l.mirror = Some(MirrorAccess::Refused));
            h.refresh();
            self.brain();
            return;
        }
        // Allowed again: the Chat was emptied when the switch went off.
        let (was_allowed, chat) = {
            let l = h.link.lock().unwrap();
            (l.mirror == Some(MirrorAccess::Allowed), l.chat)
        };
        if chat && !was_allowed {
            h.fetch_chat();
        }
        // What already waits when the link comes up is not news.
        if !h.mirror_seeded.swap(true, Ordering::SeqCst) {
            h.notifier.lock().unwrap().seed(&cards);
        }
        {
            let mut view = h.mirror.lock().unwrap();
            view.cards = cards;
            view.machines = machines;
        }
        self.set(|l| l.mirror = Some(MirrorAccess::Allowed));
        h.refresh();
    }
    fn lane(&self) -> Option<Arc<RequestLane>> {
        self.hub.upgrade().map(|h| h.lane.clone())
    }
    fn live(&self) -> bool {
        self.hub.upgrade().is_some_and(|h| !h.terms.lock().unwrap().is_empty())
    }
    /// Hands the frame to its viewer. An `Exit`, `Error` or `Lost` is the
    /// last of its sub; a viewer that has gone is detached from the main.
    fn term_frame(&self, sub: u64, frame: TermFrame) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let Some(h) = self.hub.upgrade() else { return };
        let ends = frame.event.ends();
        let sink = {
            let mut terms = h.terms.lock().unwrap();
            if ends { terms.remove(&sub) } else { terms.get(&sub).cloned() }
        };
        // A sub detached or ended since: its late frames are dropped. A
        // snapshot for one is an attach that raced a restart of the client:
        // the main holds a view nobody watches, so it is told to let it go.
        let Some(sink) = sink else {
            if matches!(frame.event, TermEvent::Attached { .. }) {
                let _ = h.send_up(Up::TermDetach { sub });
            }
            return;
        };
        let open = (sink.lock().unwrap_or_else(|e| e.into_inner()))(frame);
        if !open && !ends && h.terms.lock().unwrap().remove(&sub).is_some() {
            let _ = h.send_up(Up::TermDetach { sub });
        }
    }
    fn work(&self, snap: WorkSnapshot) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Some(h) = self.hub.upgrade() {
            h.take_work(snap);
        }
    }
    fn routines(&self, snap: RoutinesSnapshot) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Some(h) = self.hub.upgrade() {
            h.take_routines(snap);
        }
    }
    fn moved(&self, host: &str, port: u16, key: &str) -> Result<(), String> {
        let h = self.hub.upgrade().ok_or("the app is gone")?;
        h.update_config(|c| {
            c.network.main_host = host.into();
            c.network.main_port = port;
            c.network.main_key = key.into();
        })
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use maya_core::config::PairedAssistant;

    #[test]
    fn load_settings_says_whether_the_file_existed() {
        let dir = tempfile::tempdir().unwrap();
        let fresh = load_settings(dir.path(), "Pixel");
        assert!(!fresh.existed, "a brand-new install");
        assert_eq!(fresh.config.last_shown_version.as_deref(), Some(env!("CARGO_PKG_VERSION")), "marked shown, whatever saves first");
        config::save(&settings_path(dir.path()), &Config::default()).unwrap();
        assert!(load_settings(dir.path(), "Pixel").existed);
        let main = tempfile::tempdir().unwrap();
        let mut c = Config::default();
        c.network.role = NetworkRole::Main;
        config::save(&settings_path(main.path()), &c).unwrap();
        assert!(load_settings(main.path(), "Pixel").existed, "a phone saved as a main, which load rewrites");
    }
    use maya_core::net::client::Executor;
    use maya_core::store::now_ms;

    struct NoAlerts;
    impl crate::alerts::Alerts for NoAlerts {
        fn post(&self, _: &crate::alerts::Post) {}
        fn clear(&self, _: i32) {}
        fn service_line(&self, _: &str) {}
    }
    struct NoSink;
    impl Sink for NoSink {
        fn sessions(&self, _: &[Card]) {}
        fn network(&self, _: &NetworkStatus) {}
        fn service_start(&self, _: &str) {}
        fn service_stop(&self) {}
    }

    /// A hub over an empty config in a fresh directory, with no-op alerts and sink.
    pub(crate) fn test_hub() -> Arc<Hub> {
        test_hub_with(Arc::new(NoSink))
    }

    fn test_hub_with(sink: Arc<dyn Sink>) -> Arc<Hub> {
        // Numbered too: two tests may start in the same millisecond, and one that starts the client writes its key there.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("maya-hub-test-{}-{}-{}", std::process::id(), now_ms(), NEXT.fetch_add(1, Ordering::SeqCst)));
        let settings = Settings { path: settings_path(&dir), config: Config::default(), existed: true };
        Hub::new(dir, settings, Arc::new(NoAlerts), sink)
    }

    /// The page's `chat-reset` events.
    #[derive(Default)]
    struct Resets(Mutex<Vec<Vec<Value>>>);
    impl Sink for Resets {
        fn sessions(&self, _: &[Card]) {}
        fn network(&self, _: &NetworkStatus) {}
        fn service_start(&self, _: &str) {}
        fn service_stop(&self) {}
        fn chat_reset(&self, turns: &[Value]) {
            self.0.lock().unwrap().push(turns.to_vec());
        }
    }

    #[test]
    fn a_phone_status_carries_the_groups_relay() {
        let hub = test_hub();
        hub.update_config(|c| c.network.relay = Some(maya_core::net::relay_proto::RelayInfo { address: "r.example".into(), account: "t".into() })).unwrap();
        hub.set_link_for_test(AssistantLink { connected: true, main_name: Some("Yhi".into()), ..Default::default() }, true);
        let status = hub.status();
        assert_eq!(status.relay_info.map(|r| r.address), Some("r.example".into()));
    }

    #[test]
    fn voice_is_offered_only_when_joined_to_a_main_that_interprets() {
        let hub = test_hub();
        assert_eq!(hub.voice_offer().as_deref(), Some("Voice needs a desktop main."));
        hub.set_link_for_test(AssistantLink { connected: true, main_name: Some("Yhi".into()), mirror: Some(MirrorAccess::Allowed), voice: false, ..Default::default() }, true);
        assert_eq!(hub.voice_offer().as_deref(), Some("Update Yhi to talk to Maya."));
        hub.set_link_for_test(AssistantLink { connected: true, main_name: Some("Yhi".into()), mirror: Some(MirrorAccess::Allowed), voice: true, ..Default::default() }, true);
        assert_eq!(hub.voice_offer(), None);
        hub.set_link_for_test(AssistantLink { connected: false, main_name: Some("Yhi".into()), mirror: Some(MirrorAccess::Allowed), voice: true, ..Default::default() }, true);
        assert_eq!(hub.voice_offer().as_deref(), Some("Reconnecting to Yhi…"), "a dropped link cannot carry a command");
    }

    #[test]
    fn a_disconnect_withdraws_voice_and_a_reconnect_brings_it_back() {
        let (hub, _, _) = hub_with_a_new_ask(false);
        let v = hub.voice.get().unwrap().clone();
        let link = |connected| AssistantLink { connected, main_name: Some("Yhi".into()), mirror: Some(MirrorAccess::Allowed), voice: true, ..Default::default() };
        hub.refresh();
        assert_eq!(v.view().offer, None);
        v.tap();
        assert_eq!(v.view().state, "awaiting-command");
        hub.set_link_for_test(link(false), true);
        hub.refresh();
        assert_eq!(v.view().offer.as_deref(), Some("Reconnecting to Yhi…"));
        assert_eq!(v.view().state, "off", "the open window is dropped");
        hub.set_link_for_test(link(true), true);
        hub.refresh();
        assert_eq!(v.view().offer, None);
        assert_eq!(v.view().state, "idle");
    }

    #[test]
    fn events_are_spoken_only_with_speak_on_and_the_phone_not_silenced() {
        assert!(speaks_events(true, || false));
        assert!(!speaks_events(false, || panic!("not asked with Speak off")), "Speak off");
        assert!(!speaks_events(true, || true), "silent, vibrate or Do Not Disturb");
    }

    #[derive(Default)]
    struct Posts(Mutex<Vec<crate::alerts::Post>>);
    impl crate::alerts::Alerts for Posts {
        fn post(&self, p: &crate::alerts::Post) {
            self.0.lock().unwrap().push(p.clone());
        }
        fn clear(&self, _: i32) {}
        fn service_line(&self, _: &str) {}
    }

    #[derive(Default)]
    struct Said(Mutex<Vec<String>>);
    impl crate::voice::VoiceIo for Said {
        fn listen(&self, _: bool) {}
        fn stop_listening(&self) {}
        fn speak(&self, line: &str) {
            self.0.lock().unwrap().push(line.to_string());
        }
        fn stop_speaking(&self) {}
    }

    /// A hub joined to a main that interprets, with Speak as given, the
    /// voice on screen but not yet told it is offered, and a card that has
    /// just started waiting on the mirrored board.
    fn hub_with_a_new_ask(speak: bool) -> (Arc<Hub>, Arc<Posts>, Arc<Said>) {
        let dir = std::env::temp_dir().join(format!("maya-hub-voice-test-{}-{}-{speak}", std::process::id(), now_ms()));
        let config = Config { speak_notifications: speak, ..Config::default() };
        let posts = Arc::new(Posts::default());
        let hub = Hub::new(dir.clone(), Settings { path: settings_path(&dir), config, existed: true }, posts.clone(), Arc::new(NoSink));
        hub.set_link_for_test(AssistantLink { connected: true, main_name: Some("Yhi".into()), mirror: Some(MirrorAccess::Allowed), voice: true, ..Default::default() }, true);
        let said = Arc::new(Said::default());
        let ask: crate::voice::Ask = Arc::new(|_| Err("not asked".into()));
        let v = crate::voice::Voice::new(said.clone(), ask, Arc::new(|_| {}), now_ms);
        v.screen(true);
        let _ = hub.voice.set(v);
        hub.notifier.lock().unwrap().take_new(&[]);
        let card: Card = serde_json::from_value(serde_json::json!({
            "sessionId": "s1", "pid": 0, "name": "hexgrid", "cwd": "/home/u/dev/hexgrid", "state": "awaiting", "stateSince": 5,
            "snippet": "", "hasInbox": true, "harness": "claudeCode", "stale": false
        }))
        .unwrap();
        hub.mirror.lock().unwrap().cards = vec![card];
        (hub, posts, said)
    }

    #[test]
    fn an_ask_arriving_as_voice_comes_up_is_spoken() {
        let (hub, posts, said) = hub_with_a_new_ask(true);
        hub.refresh();
        assert_eq!(said.0.lock().unwrap().as_slice(), ["hexgrid needs a decision"]);
        assert!(posts.0.lock().unwrap()[0].quiet, "posted without a sound, since it is spoken");
    }

    #[test]
    fn an_answer_from_a_notification_that_fails_puts_it_back_with_why() {
        let (hub, posts, _) = hub_with_a_new_ask(false);
        hub.refresh();
        let pressed = Pressed { session_id: "s1".into(), answer: alerts::Answer::Option { ask: 5, question: 0, index: 0 }, text: String::new() };
        // No client runs in the test: the request cannot reach a main.
        hub.answer_pressed(&pressed);
        let posts = posts.0.lock().unwrap();
        assert_eq!(posts.len(), 2, "{posts:?}");
        assert!(posts[1].body.starts_with("Not sent: "), "{}", posts[1].body);
        assert!(posts[1].update, "put back without a sound");
        assert_eq!(posts[1].id, posts[0].id);
    }

    #[test]
    fn an_answer_for_a_notification_already_cleared_is_not_put_back() {
        let (hub, posts, _) = hub_with_a_new_ask(false);
        hub.refresh();
        hub.mirror.lock().unwrap().cards[0].state = maya_core::model::State::Working;
        hub.refresh();
        let pressed = Pressed { session_id: "s1".into(), answer: alerts::Answer::Reply, text: "go".into() };
        hub.answer_pressed(&pressed);
        assert_eq!(posts.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn with_speak_off_the_phone_is_not_asked_whether_it_is_silenced() {
        let (hub, posts, said) = hub_with_a_new_ask(false);
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let a = asked.clone();
        let _ = hub.silenced.set(Box::new(move || {
            a.fetch_add(1, Ordering::SeqCst);
            false
        }));
        hub.refresh();
        assert_eq!(asked.load(Ordering::SeqCst), 0, "a call into Android for nothing");
        assert!(said.0.lock().unwrap().is_empty());
        assert!(!posts.0.lock().unwrap()[0].quiet);
    }

    #[test]
    fn a_queued_event_asks_the_settings_and_the_phone_at_playback() {
        let (hub, _, _) = hub_with_a_new_ask(false);
        let quiet = Arc::new(AtomicBool::new(false));
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (q, a) = (quiet.clone(), asked.clone());
        let _ = hub.silenced.set(Box::new(move || {
            a.fetch_add(1, Ordering::SeqCst);
            q.load(Ordering::SeqCst)
        }));
        assert!(!hub.events_may_speak(), "Speak off");
        assert_eq!(asked.load(Ordering::SeqCst), 0, "not asked with Speak off");
        hub.update_config(|c| c.speak_notifications = true).unwrap();
        assert!(hub.events_may_speak());
        quiet.store(true, Ordering::SeqCst);
        assert!(!hub.events_may_speak(), "silenced since");
    }

    #[test]
    fn a_listening_phone_has_no_sessions_and_runs_no_commands() {
        let e = NoSessions;
        assert_eq!(e.board(), (vec![], vec![]));
        assert_eq!(e.execute(CommandKind::Compact { session: "s".into() }).unwrap_err(), "This phone runs no sessions.");
    }

    fn remembered_row(machine: Option<&str>, waiting: bool, id: &str) -> maya_core::remembered::RememberedRow {
        maya_core::remembered::RememberedRow { machine: machine.map(String::from), waiting, entry: maya_core::remembered::Remembered { agent: maya_core::model::Harness::ClaudeCode, session_id: id.into(), dir: "/x".into(), name: id.into(), first_seen_ms: 1, last_seen_ms: 2, gone_at_ms: None, offered: true, offered_at_ms: None, error: None, native: false, config_dir: None } }
    }

    #[test]
    fn a_joined_phone_shows_the_main_s_rows_and_skips_the_ones_waiting() {
        let hub = test_hub();
        hub.set_link_for_test(AssistantLink { connected: true, main_name: Some("desk".into()), mirror: Some(MirrorAccess::Allowed), voice: true, ..Default::default() }, true);
        let rows = vec![remembered_row(Some("Gnowee"), true, "g1")];
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        notify.mirrored_remembered(rows.clone());
        notify.mirrored(true, vec![], vec![]);
        assert_eq!(hub.remembered(), rows, "the board that follows keeps the rows");
        let out = hub.resume_remembered(&rows);
        assert_eq!(out[0].error.as_deref(), Some("waiting for Gnowee"));
    }

    #[test]
    fn a_joined_phone_asks_the_main_to_forget_a_waiting_machine_s_rows_too() {
        let hub = test_hub();
        hub.set_link_for_test(AssistantLink { connected: true, main_name: Some("desk".into()), mirror: Some(MirrorAccess::Allowed), voice: true, ..Default::default() }, true);
        let machine = format!("Away-{}", now_ms());
        let rows = vec![remembered_row(Some(&machine), true, "w1")];
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        notify.mirrored_remembered(rows.clone());
        notify.mirrored(true, vec![], vec![]);
        hub.forget_remembered(&rows);
        assert!(hub.remembered().is_empty(), "off the banner at once");
        // No main is listening in this test: the attempt is what shows the
        // request went to the main, which forgets the rows it holds for the
        // away machine so its next mirror does not bring them back.
        let tried = maya_core::log::lines().iter().any(|l| l.source == "remembered" && l.text.starts_with(&format!("{machine} did not forget its sessions")));
        assert!(tried, "the Forget was sent through the main, not skipped");
    }

    #[test]
    fn a_joined_phone_shows_the_main_s_wake_word() {
        let hub = test_hub();
        hub.set_link_for_test(AssistantLink { connected: true, main_name: Some("desk".into()), mirror: Some(MirrorAccess::Allowed), voice: true, ..Default::default() }, true);
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        let word = || hub.link.lock().unwrap().wake_word.clone();
        assert_eq!(word(), None, "nothing until the main says");
        notify.main_wake_word(Some("Jarvis"));
        assert_eq!(word().as_deref(), Some("Jarvis"), "the page's status carries the link");
        notify.main_wake_word(None);
        assert_eq!(word(), None, "an older main says nothing");
    }

    #[test]
    fn a_phone_saved_as_main_loads_off_with_no_assistants() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.network.role = NetworkRole::Main;
        config.network.assistants = vec![PairedAssistant { id: "a1".into(), name: "laptop".into(), hostname: "h".into(), platform: "macos".into(), key: "k".into(), address: "10.0.0.5".into(), last_seen: None, mirror: false, generation: 0 }];
        config::save(&settings_path(dir.path()), &config).unwrap();
        let settings = load_settings(dir.path(), "Pixel 8");
        assert_eq!(settings.config.network.role, NetworkRole::Off);
        assert!(settings.config.network.assistants.is_empty());
        let saved = config::load(&settings_path(dir.path()));
        assert_eq!(saved.network.role, NetworkRole::Off, "the change is saved");
        assert!(saved.network.assistants.is_empty());
        assert!(maya_core::log::lines().iter().any(|l| l.source == "network" && l.text == "this phone is no longer a main: join a main computer"));
    }

    #[test]
    fn the_phone_asks_to_follow_mirror_chat_and_my_work_but_not_lead() {
        assert_eq!(phone_caps(), vec![CAP_FOLLOW.to_string(), CAP_MIRROR.into(), maya_core::net::protocol::CAP_CHAT.into(), maya_core::net::protocol::CAP_WORK.into(), CAP_ROUTINES.to_string(), CAP_IMAGES.to_string()]);
    }

    #[test]
    fn a_session_image_goes_only_to_a_main_that_announced_images() {
        let (hub, _, _, notify) = work_hub(true);
        notify.main_caps(&[]);
        assert_eq!(hub.session_image("s1", "a.png".into()), Err(maya_core::net::routing::NO_IMAGES.to_string()));
        assert!(!hub.requested.lock().unwrap().iter().any(|r| matches!(r, Request::Command(CommandKind::Image { .. }))), "nothing was sent");
        notify.main_caps(&[CAP_IMAGES.into()]);
        let _ = hub.session_image("s1", "a.png".into());
        assert!(hub.requested.lock().unwrap().iter().any(|r| matches!(r, Request::Command(CommandKind::Image { .. }))));
    }

    #[test]
    fn session_replies_is_empty_without_the_mains_cap() {
        let (hub, _, _, notify) = work_hub(true);
        notify.main_caps(&[]);
        assert_eq!(hub.session_replies("s1", None), Ok(vec![]));
        assert!(!hub.requested.lock().unwrap().iter().any(|r| matches!(r, Request::Command(CommandKind::Replies { .. }))), "nothing was sent");
        notify.main_caps(&[CAP_REPLIES.into()]);
        let _ = hub.session_replies("s1", Some("r1".into()));
        assert!(hub.requested.lock().unwrap().iter().any(|r| matches!(r, Request::Command(CommandKind::Replies { after: Some(a), .. }) if a == "r1")));
        notify.connected("Yhi");
        assert_eq!(hub.session_replies("s1", None), Ok(vec![]), "a new connection says again");
    }

    #[test]
    fn a_chat_image_goes_only_to_a_main_that_announced_images() {
        let (hub, _, _, notify) = work_hub(true);
        notify.main_caps(&[maya_core::net::protocol::CAP_CHAT.into()]);
        assert_eq!(hub.chat_image("a.png".into()), Err(maya_core::net::routing::NO_IMAGES.to_string()));
        assert!(!hub.requested.lock().unwrap().iter().any(|r| matches!(r, Request::ChatImage { .. })), "nothing was sent");
        notify.main_caps(&[maya_core::net::protocol::CAP_CHAT.into(), CAP_IMAGES.into()]);
        let _ = hub.chat_image("a.png".into());
        assert!(hub.requested.lock().unwrap().contains(&Request::ChatImage { path: "a.png".into() }));
        notify.connected("Yhi");
        assert_eq!(hub.chat_image("a.png".into()), Err(maya_core::net::routing::NO_IMAGES.to_string()), "a new connection says again");
    }

    #[test]
    fn phone_caps_include_routines() {
        assert!(phone_caps().iter().any(|c| c == maya_core::net::protocol::CAP_ROUTINES));
    }

    /// The page's `routines` events.
    #[derive(Default)]
    struct RoutinesSeen(Mutex<Vec<Value>>);
    impl Sink for RoutinesSeen {
        fn sessions(&self, _: &[Card]) {}
        fn network(&self, _: &NetworkStatus) {}
        fn service_start(&self, _: &str) {}
        fn service_stop(&self) {}
        fn routines(&self, view: &Value) {
            self.0.lock().unwrap().push(view.clone());
        }
    }

    #[test]
    fn routines_from_the_main_reach_the_page_and_post_fresh_alerts_once() {
        let dir = std::env::temp_dir().join(format!("maya-hub-routines-test-{}-{}", std::process::id(), now_ms()));
        let (posts, page) = (Arc::new(Posts::default()), Arc::new(RoutinesSeen::default()));
        let hub = Hub::new(dir.clone(), Settings { path: settings_path(&dir), config: Config::default(), existed: true }, posts.clone(), page.clone());
        let machine = maya_core::routine::view::MachineRoutines {
            machine: "laptop".into(),
            scheduler: true,
            alerts: vec![maya_core::routine::view::RoutineAlert { id: "a1".into(), at: now_ms(), title: "Backup done".into(), body: "All 3 steps".into(), speak: Some("Backup done".into()) }],
            ..Default::default()
        };
        let snap = maya_core::routine::view::RoutinesSnapshot { machines: vec![machine] };
        hub.take_routines(snap.clone());
        {
            let seen = page.0.lock().unwrap();
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0]["phone"], true);
            assert_eq!(seen[0]["others"].as_array().unwrap().len(), 1);
        }
        {
            let sent = posts.0.lock().unwrap();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].title, "Backup done (laptop)");
        }
        hub.take_routines(snap);
        assert_eq!(page.0.lock().unwrap().len(), 2, "the page is told again");
        assert_eq!(posts.0.lock().unwrap().len(), 1, "no second banner");
        assert_eq!(hub.routines_view()["others"].as_array().unwrap().len(), 1);
        hub.forget_routines();
        assert!(hub.routines_view()["others"].as_array().unwrap().is_empty(), "losing the main clears them");
        assert_eq!(page.0.lock().unwrap().len(), 3);
    }

    /// The page's `work` events.
    #[derive(Default)]
    struct Works(Mutex<Vec<WorkView>>);
    impl Sink for Works {
        fn sessions(&self, _: &[Card]) {}
        fn network(&self, _: &NetworkStatus) {}
        fn service_start(&self, _: &str) {}
        fn service_stop(&self) {}
        fn work(&self, view: &WorkView) {
            self.0.lock().unwrap().push(view.clone());
        }
    }

    fn work_item(id: &str, by: Value) -> maya_core::work::action::ActionItem {
        serde_json::from_value(serde_json::json!({"id": id, "title": format!("item {id}"), "createdBy": by, "createdAt": 1, "updatedAt": 1})).unwrap()
    }

    fn snapshot(items: Vec<maya_core::work::action::ActionItem>) -> WorkSnapshot {
        WorkSnapshot { actions: items, ..WorkSnapshot::default() }
    }

    fn codex() -> Value {
        serde_json::json!({"kind": "agent", "harness": "codex", "label": "Codex in hexgrid"})
    }

    /// A hub joined to a main that lets it mirror, with Posts for alerts and
    /// Works for the page.
    fn work_hub(awaiting: bool) -> (Arc<Hub>, Arc<Posts>, Arc<Works>, HubClientNotify) {
        let dir = std::env::temp_dir().join(format!("maya-hub-work-test-{}-{}-{awaiting}", std::process::id(), now_ms()));
        let config = Config { notify_on_awaiting: awaiting, speak_notifications: false, ..Config::default() };
        let (posts, page) = (Arc::new(Posts::default()), Arc::new(Works::default()));
        let hub = Hub::new(dir.clone(), Settings { path: settings_path(&dir), config, existed: true }, posts.clone(), page.clone());
        hub.set_link_for_test(AssistantLink { connected: true, main_name: Some("desk".into()), mirror: Some(MirrorAccess::Allowed), ..Default::default() }, true);
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        (hub, posts, page, notify)
    }

    #[test]
    fn work_snapshot_is_kept_and_emitted() {
        let (hub, _, page, notify) = work_hub(true);
        let snap = snapshot(vec![work_item("a", serde_json::json!({"kind": "you"}))]);
        notify.work(snap.clone());
        let view = hub.work_view();
        assert_eq!(view.snapshot, snap);
        assert_eq!((view.role, view.main_too_old, view.can_answer_deployments, view.notice.clone()), ("assistant", false, true, None));
        assert_eq!(page.0.lock().unwrap().last(), Some(&view), "the page is told");
        let json = serde_json::to_value(&view).unwrap();
        for key in ["snapshot", "mainTooOld", "role", "canAnswerDeployments", "notice"] {
            assert!(json.get(key).is_some(), "the page reads {key}: {json}");
        }
        // A new link starts with no list.
        hub.start_client();
        assert!(hub.work_view().snapshot.actions.is_empty());
        hub.stop_client();
    }

    #[test]
    fn a_lost_link_shows_the_last_list_with_a_notice_and_tells_the_page() {
        let (hub, _, page, notify) = work_hub(true);
        notify.disconnected("Lost the connection to the main Maya.");
        assert_eq!(hub.work_view().notice, None, "no list yet: nothing to call the last");
        notify.connected("desk");
        let snap = snapshot(vec![work_item("a", serde_json::json!({"kind": "you"}))]);
        notify.work(snap.clone());
        assert_eq!(hub.work_view().notice, None);
        notify.disconnected("Lost the connection to the main Maya.");
        let told = page.0.lock().unwrap().last().cloned().expect("the page is told");
        assert_eq!((told.snapshot, told.notice.as_deref()), (snap, Some(LAST_LIST)));
        notify.connected("desk");
        assert_eq!(page.0.lock().unwrap().last().unwrap().notice, None, "back: the notice goes");
    }

    fn due_item(id: &str, due: u64) -> maya_core::work::action::ActionItem {
        let mut item = work_item(id, serde_json::json!({"kind": "you"}));
        item.due = Some(due);
        item
    }

    #[test]
    fn the_phone_posts_a_reminder_once_and_says_nothing() {
        let (hub, posts, page, notify) = work_hub(false);
        notify.work(snapshot(vec![due_item("a", 100)]));
        let told = page.0.lock().unwrap().len();
        hub.check_due(99);
        assert!(posts.0.lock().unwrap().is_empty(), "not yet due");
        hub.check_due(100);
        let sent = posts.0.lock().unwrap().clone();
        assert_eq!(sent.len(), 1, "one post, whatever notify_on_awaiting says");
        assert_eq!((sent[0].title.as_str(), sent[0].body.as_str(), sent[0].spoken.clone()), ("Reminder", "item a", None));
        assert_eq!((sent[0].session_id.as_str(), sent[0].id), (crate::alerts::MY_WORK_TAP, crate::alerts::work_notification_id("a")));
        assert!(page.0.lock().unwrap().len() > told, "My Work is repainted");
        hub.check_due(200);
        assert_eq!(posts.0.lock().unwrap().len(), 1, "once per due time");
    }

    #[test]
    fn the_phone_reminds_from_its_last_list_while_away() {
        let (hub, posts, _, notify) = work_hub(true);
        notify.work(snapshot(vec![due_item("a", 100)]));
        notify.disconnected("Lost the connection to the main Maya.");
        hub.check_due(150);
        assert_eq!(posts.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_phone_reminds_of_nothing_before_a_list_arrives() {
        let (hub, posts, _, _) = work_hub(true);
        hub.check_due(150);
        assert!(posts.0.lock().unwrap().is_empty());
    }

    #[test]
    fn a_phone_edit_and_snooze_send_the_due_time() {
        let (hub, _, _, _) = work_hub(true);
        let _ = hub.work_due("a".into(), 500);
        let _ = hub.work_edit("a".into(), "t".into(), None, None, Some(7));
        let sent = hub.requested.lock().unwrap().clone();
        let dues: Vec<_> = sent.iter().map(|r| match r {
            Request::Action(op) => match &op.kind { OpKind::Edit { due, .. } => *due, _ => panic!("not an edit") },
            _ => panic!("not an action"),
        }).collect();
        assert_eq!(dues, vec![Some(Some(500)), Some(Some(7))]);
    }

    #[test]
    fn a_main_without_my_work_is_too_old_while_connected() {
        let (hub, _, page, notify) = work_hub(true);
        notify.main_caps(&[]);
        assert!(hub.work_view().main_too_old);
        assert!(page.0.lock().unwrap().last().is_some_and(|v| v.main_too_old), "the page is told");
        notify.main_caps(&[maya_core::net::protocol::CAP_WORK.into()]);
        assert!(!hub.work_view().main_too_old);
        notify.main_caps(&[]);
        notify.disconnected("Lost the connection to the main Maya.");
        assert!(!hub.work_view().main_too_old, "not while the link is down: it may come back newer");
    }

    #[test]
    fn deployments_are_answered_only_where_the_main_lets_this_phone_mirror() {
        let (hub, _, page, notify) = work_hub(true);
        assert!(hub.work_view().can_answer_deployments);
        notify.mirror_offer(Some(false));
        assert!(!hub.work_view().can_answer_deployments);
        assert!(page.0.lock().unwrap().last().is_some_and(|v| !v.can_answer_deployments), "the page is told");
        assert_eq!(hub.work_deployment("o/r".into(), 9, vec![1], true), Err("Answer it on the main.".to_string()));
        assert!(hub.requested.lock().unwrap().is_empty(), "nothing went to the main");
    }

    #[test]
    fn an_agents_new_item_is_announced_once_and_a_reconnect_announces_nothing() {
        let (hub, posts, _, notify) = work_hub(true);
        // The first list after connecting is what already waits.
        notify.work(snapshot(vec![work_item("old", codex())]));
        assert!(posts.0.lock().unwrap().is_empty());
        notify.work(snapshot(vec![work_item("old", codex()), work_item("new", codex()), work_item("mine", serde_json::json!({"kind": "you"}))]));
        {
            let posts = posts.0.lock().unwrap();
            assert_eq!(posts.len(), 1, "{posts:?}");
            assert_eq!(posts[0].title, "Codex in hexgrid added an action item");
            assert_eq!(posts[0].body, "item new");
            assert_eq!(posts[0].id, alerts::work_notification_id("new"));
            assert_eq!(hub.session_for_notification(posts[0].id).as_deref(), Some(alerts::MY_WORK_TAP), "a tap opens My Work");
        }
        notify.work(snapshot(vec![work_item("old", codex()), work_item("new", codex())]));
        assert_eq!(posts.0.lock().unwrap().len(), 1, "once");
        notify.connected("desk");
        notify.work(snapshot(vec![work_item("old", codex()), work_item("away", codex())]));
        assert_eq!(posts.0.lock().unwrap().len(), 1, "what came while away is not news");
        notify.work(snapshot(vec![work_item("later", serde_json::json!({"kind": "agent", "harness": "other"}))]));
        assert_eq!(posts.0.lock().unwrap().last().unwrap().title, "An agent added an action item");
    }

    #[test]
    fn several_new_items_are_one_notification() {
        // The hub is held: `notify` only has a weak link to it.
        let (_hub, posts, _, notify) = work_hub(true);
        notify.work(snapshot(vec![]));
        notify.work(snapshot(vec![work_item("a", codex()), work_item("b", codex()), work_item("c", codex())]));
        let posts = posts.0.lock().unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert_eq!(posts[0].title, "3 action items added by your agents");
        assert_eq!(posts[0].long_body, "item a\nitem b\nitem c");
        assert_eq!(posts[0].spoken.as_deref(), Some("3 action items added by your agents"));
        assert!(alerts::is_work_notification(posts[0].id));
    }

    #[test]
    fn an_agents_item_is_not_announced_with_the_awaiting_switch_off() {
        let (_hub, posts, _, notify) = work_hub(false);
        notify.work(snapshot(vec![]));
        notify.work(snapshot(vec![work_item("new", codex())]));
        assert!(posts.0.lock().unwrap().is_empty());
    }

    #[test]
    fn the_phones_changes_go_to_the_main_as_yours() {
        use maya_core::work::action::{CloseHow, CreatedBy, OpKind};
        let (hub, _, _, _) = work_hub(true);
        assert!(hub.work_add("  ".into(), None, None).is_err(), "a blank title");
        assert!(hub.work_add("t".into(), None, Some("javascript:alert(1)".into())).is_err(), "a link that is not the web");
        assert!(hub.requested.lock().unwrap().is_empty(), "refused here");
        // No main listens in the test: each reaches the lane, which says so.
        assert_eq!(hub.work_add("Rotate the token".into(), Some(" ".into()), Some("https://x.test".into())), Err(NOT_CONNECTED.to_string()));
        assert_eq!(hub.work_close("a".into(), CloseHow::Done), Err(NOT_CONNECTED.to_string()));
        assert_eq!(hub.work_reopen("a".into()), Err(NOT_CONNECTED.to_string()));
        assert_eq!(hub.work_edit("a".into(), "New".into(), None, None, None), Err(NOT_CONNECTED.to_string()));
        let sent = hub.requested.lock().unwrap().clone();
        let ops: Vec<_> = sent.into_iter().map(|r| match r {
            Request::Action(op) => op,
            other => panic!("not an action: {other:?}"),
        }).collect();
        assert!(ops.iter().all(|o| o.by == CreatedBy::You && !o.id.is_empty() && o.at > 0 && o.origin.is_none()));
        assert_eq!(ops[0].kind, OpKind::Add { title: "Rotate the token".into(), detail: None, link: Some("https://x.test".into()), source: None, title_by: None, due: None });
        assert_eq!(ops[1].kind, OpKind::Close { item: "a".into(), how: CloseHow::Done });
        assert_eq!(ops[2].kind, OpKind::Reopen { item: "a".into() });
        assert_eq!(ops[3].kind, OpKind::Edit { item: "a".into(), title: Some("New".into()), detail: Some(None), link: Some(None), due: Some(None) });
        assert_ne!(ops[0].id, ops[1].id);
        // A deployment and a review go as their own requests.
        assert_eq!(hub.work_deployment("o/r".into(), 9, vec![1, 2], false), Err(NOT_CONNECTED.to_string()));
        let pr: maya_core::reviews::ReviewPr = serde_json::from_value(serde_json::json!({"number": 4, "forge": "github", "repo": "o/r", "title": "t", "author": "a", "url": "https://github.com/o/r/pull/4", "isDraft": false, "updatedAt": "", "reasons": [], "myReview": null, "prReview": null, "prReviewers": []})).unwrap();
        assert_eq!(hub.work_review(pr.clone()), Err(NOT_CONNECTED.to_string()));
        let sent = hub.requested.lock().unwrap();
        assert_eq!(sent[4], Request::Deployment { run_id: 9, repo: "o/r".into(), environment_ids: vec![1, 2], approve: false });
        assert_eq!(sent[5], Request::Review { pr });
    }

    #[test]
    fn a_main_too_old_for_my_work_is_not_sent_a_change() {
        let (hub, _, _, notify) = work_hub(true);
        notify.main_caps(&[]);
        assert_eq!(hub.work_close("a".into(), maya_core::work::action::CloseHow::Done), Err("Your main Maya is too old for My Work.".to_string()));
        assert!(hub.requested.lock().unwrap().is_empty());
    }

    #[test]
    fn a_pull_request_opens_from_the_mains_list_only() {
        let (hub, _, _, notify) = work_hub(true);
        let pr: maya_core::reviews::ReviewPr = serde_json::from_value(serde_json::json!({"number": 4, "forge": "github", "repo": "o/r", "title": "t", "author": "a", "url": "https://github.com/o/r/pull/4", "isDraft": false, "updatedAt": "", "reasons": [], "myReview": null, "prReview": null, "prReviewers": []})).unwrap();
        notify.work(WorkSnapshot { prs: vec![pr], ..WorkSnapshot::default() });
        assert_eq!(hub.work_pr_url(Some(GitProvider::Github), "o/r", 4), Ok("https://github.com/o/r/pull/4".to_string()));
        assert_eq!(hub.work_pr_url(None, "o/r", 4), Ok("https://github.com/o/r/pull/4".to_string()), "no forge is GitHub");
        assert!(hub.work_pr_url(Some(GitProvider::Gitlab), "o/r", 4).is_err(), "another forge's PR of the same name");
        assert!(hub.work_pr_url(Some(GitProvider::Github), "o/r", 5).is_err());
    }

    #[test]
    fn a_key_file_that_cannot_be_read_shows_until_the_client_starts() {
        let hub = test_hub();
        let key_file = hub.maya_dir.join(identity::FILE);
        // A directory where the key file should be: it cannot be read.
        std::fs::create_dir_all(&key_file).unwrap();
        hub.start_client();
        assert!(!hub.joined());
        let status = hub.status();
        assert_eq!(status.role, NetworkRole::Off);
        assert!(status.main_error.is_some_and(|e| !e.is_empty()), "the page is told why");
        std::fs::remove_dir_all(&key_file).unwrap();
        hub.start_client();
        assert!(hub.joined());
        hub.stop_client();
        assert_eq!(hub.status().main_error, None, "cleared once the client started");
    }

    #[test]
    fn the_chat_status_says_why_the_phone_cannot_chat() {
        let hub = test_hub();
        let link = |connected, chat| AssistantLink { connected, chat, main_name: Some("Yhi".into()), mirror: Some(MirrorAccess::Allowed), ..Default::default() };
        let idle = |dormant: Value| serde_json::json!({"dot": "idle", "pending": null, "job": null, "ready": false, "dormant": dormant});
        hub.set_link_for_test(link(false, true), true);
        assert_eq!(hub.chat_status(), idle("Reconnecting to Yhi…".into()));
        hub.set_link_for_test(link(true, false), true);
        assert_eq!(hub.chat_status(), idle("Update Yhi to chat from the phone.".into()));
        hub.set_link_for_test(link(true, true), true);
        assert_eq!(hub.chat_status(), idle(Value::Null), "idle until the main says");
        hub.chat.lock().unwrap().status = Some(serde_json::json!({"dot": "working"}));
        assert_eq!(hub.chat_status(), serde_json::json!({"dot": "working"}));
    }

    #[test]
    fn a_turn_that_comes_while_the_history_is_on_its_way_is_kept() {
        let hub = test_hub();
        hub.set_link_for_test(AssistantLink { connected: true, chat: true, main_name: Some("Yhi".into()), mirror: Some(MirrorAccess::Allowed), ..Default::default() }, true);
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        let turn = |t: &str| serde_json::json!({"text": t});
        notify.chat_turn(turn("before"));
        let ticket = hub.begin_chat_fetch();
        notify.chat_turn(turn("in the history"));
        notify.chat_turn(turn("after the history"));
        notify.brain_status(serde_json::json!({"dot": "working"}));
        let history = serde_json::json!({"turns": [turn("before"), turn("in the history")], "status": {"dot": "idle"}});
        hub.chat_fetched(ticket, Ok(Some(history.clone())));
        assert_eq!(hub.chat.lock().unwrap().turns, [turn("before"), turn("in the history"), turn("after the history")]);
        assert_eq!(hub.chat_status(), serde_json::json!({"dot": "working"}), "the newer status");
        // An answer to an older fetch is not shown over a newer one.
        let older = hub.begin_chat_fetch();
        let _newer = hub.begin_chat_fetch();
        hub.chat_fetched(older, Ok(Some(serde_json::json!({"turns": [], "status": {"dot": "idle"}}))));
        assert_eq!(hub.chat.lock().unwrap().turns.len(), 3);
        // Nor once the Chat was emptied (the switch went off).
        let ticket = hub.begin_chat_fetch();
        hub.forget_chat();
        hub.chat_fetched(ticket, Ok(Some(history)));
        assert!(hub.chat.lock().unwrap().turns.is_empty());
    }

    #[test]
    fn a_main_that_stops_offering_its_board_empties_the_page_chat() {
        let page = Arc::new(Resets::default());
        let hub = test_hub_with(page.clone());
        hub.set_link_for_test(AssistantLink { connected: true, chat: true, main_name: Some("Yhi".into()), mirror: Some(MirrorAccess::Allowed), ..Default::default() }, true);
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        notify.chat_turn(serde_json::json!({"text": "old"}));
        let ticket = hub.begin_chat_fetch();
        notify.mirror_offer(Some(false));
        assert!(hub.chat.lock().unwrap().turns.is_empty());
        assert_eq!(page.0.lock().unwrap().last(), Some(&vec![]), "the page forgets it too");
        // The history on its way is dropped.
        hub.chat_fetched(ticket, Ok(Some(serde_json::json!({"turns": [{"text": "old"}], "status": {"dot": "idle"}}))));
        assert!(hub.chat.lock().unwrap().turns.is_empty());
        assert_eq!(page.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_main_without_chat_empties_the_page_chat() {
        let page = Arc::new(Resets::default());
        let hub = test_hub_with(page.clone());
        hub.set_link_for_test(AssistantLink { connected: true, chat: true, main_name: Some("Yhi".into()), mirror: Some(MirrorAccess::Allowed), ..Default::default() }, true);
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        notify.chat_turn(serde_json::json!({"text": "old"}));
        notify.main_caps(&[]);
        assert!(hub.chat.lock().unwrap().turns.is_empty());
        assert_eq!(page.0.lock().unwrap().last(), Some(&vec![]), "the page forgets it too");
    }

    #[test]
    fn a_removed_phone_forgets_the_mains_chat_and_hides_the_tab() {
        let page = Arc::new(Resets::default());
        let hub = test_hub_with(page.clone());
        hub.set_link_for_test(AssistantLink { connected: true, chat: true, main_name: Some("Yhi".into()), mirror: Some(MirrorAccess::Allowed), ..Default::default() }, true);
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        notify.chat_turn(serde_json::json!({"text": "old"}));
        notify.removed();
        assert!(hub.chat.lock().unwrap().turns.is_empty());
        assert_eq!(page.0.lock().unwrap().last(), Some(&vec![]), "the page forgets it too");
        assert_eq!(hub.link.lock().unwrap().mirror, None, "so the Chat tab hides");
    }

    #[test]
    fn stopping_the_client_empties_the_page_chat() {
        let page = Arc::new(Resets::default());
        let hub = test_hub_with(page.clone());
        HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) }.chat_turn(serde_json::json!({"text": "old"}));
        hub.stop_client();
        assert!(hub.chat.lock().unwrap().turns.is_empty());
        assert_eq!(*page.0.lock().unwrap(), [Vec::<Value>::new()]);
    }

    #[test]
    fn chat_requests_go_only_to_a_main_that_chats() {
        let hub = test_hub();
        let link = |connected, chat| AssistantLink { connected, chat, main_name: Some("Yhi".into()), mirror: Some(MirrorAccess::Allowed), ..Default::default() };
        let requests = || [Request::ChatSend { text: "hi".into() }, Request::ChatSeen, Request::WindowCancel, Request::BrainStop];
        hub.set_link_for_test(link(true, false), true);
        for r in requests() {
            assert_eq!(hub.chat_request(r), Err("Update Yhi to chat from the phone.".to_string()), "never sent to an older main");
        }
        hub.set_link_for_test(link(false, false), true);
        assert_eq!(hub.chat_request(Request::ChatSeen), Err("Reconnecting to Yhi…".to_string()));
        // A main that chats: on to the lane, which has no connection here.
        hub.set_link_for_test(link(true, true), true);
        for r in requests() {
            assert_eq!(hub.chat_request(r), Err(NOT_CONNECTED.to_string()));
        }
    }

    #[test]
    fn the_phone_keeps_the_last_500_turns() {
        let hub = test_hub();
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        for i in 0..501 {
            notify.chat_turn(serde_json::json!({"text": i}));
        }
        let turns = hub.chat.lock().unwrap().turns.clone();
        assert_eq!(turns.len(), 500);
        assert_eq!(turns[0]["text"], 1, "the oldest goes");
    }

    /// A viewer that keeps every frame it is sent and answers `open`.
    fn viewer(open: bool) -> (FrameSink, Arc<Mutex<Vec<TermFrame>>>) {
        let got = Arc::new(Mutex::new(Vec::new()));
        let keep = got.clone();
        (Box::new(move |f| {
            keep.lock().unwrap().push(f);
            open
        }), got)
    }

    fn mirrored_card(id: &str, live: bool) -> Card {
        Card {
            session_id: id.into(), pid: 0, name: "hexgrid".into(), cwd: "/w".into(), state: maya_core::model::State::Working, state_since: 1, snippet: String::new(), awaiting: None, has_inbox: true,
            harness: maya_core::model::Harness::ClaudeCode, pr: None, context: None, machine: Some("laptop".into()), machine_address: None, machine_platform: None, terminal: None, stale: false,
            model: None, branch: None, brain: false, native: true, shell: false, usage: None, limits: None, status_line: None, live, transcript_size: None, config_dir: None,
        }
    }

    #[test]
    fn a_disconnect_tells_every_live_viewer_it_is_lost() {
        let hub = test_hub();
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        let (a, got_a) = viewer(true);
        let (b, got_b) = viewer(true);
        hub.insert_term_for_test(a);
        hub.insert_term_for_test(b);
        assert!(notify.live(), "the link ticks fast while a viewer is open");
        notify.disconnected("Lost the connection to the main Maya.");
        let lost = TermFrame { seq: 0, event: TermEvent::Lost };
        assert_eq!(*got_a.lock().unwrap(), [lost.clone()]);
        assert_eq!(*got_b.lock().unwrap(), [lost]);
        assert!(hub.terms.lock().unwrap().is_empty());
        assert!(!notify.live());
    }

    #[test]
    fn only_a_live_card_s_terminal_opens() {
        let hub = test_hub();
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        hub.set_link_for_test(AssistantLink { connected: true, main_name: Some("desk".into()), mirror: Some(MirrorAccess::Allowed), ..Default::default() }, true);
        notify.mirrored(true, vec![mirrored_card("off", false), mirrored_card("on", true)], vec![]);
        const CANNOT: &str = "This session's live terminal can't be opened from here.";
        assert_eq!(hub.term_attach("off", viewer(true).0), Err(CANNOT.to_string()));
        assert_eq!(hub.term_attach("nowhere", viewer(true).0), Err(CANNOT.to_string()));
        // A live card, but no link carries the attach: the sub is told it is
        // lost, so the viewer tries again, and dropped.
        let (sink, got) = viewer(true);
        assert!(hub.term_attach("on", sink).is_ok());
        assert_eq!(*got.lock().unwrap(), vec![TermFrame { seq: 0, event: TermEvent::Lost }]);
        assert!(hub.terms.lock().unwrap().is_empty());
    }

    #[test]
    fn a_frame_reaches_its_viewer_and_an_exit_ends_it() {
        let hub = test_hub();
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        let (sink, got) = viewer(true);
        let sub = hub.insert_term_for_test(sink);
        let output = TermFrame { seq: 1, event: TermEvent::Output { data: "aGk=".into() } };
        notify.term_frame(sub, output.clone());
        notify.term_frame(sub + 1, TermFrame { seq: 1, event: TermEvent::Output { data: "eA==".into() } });
        assert_eq!(*got.lock().unwrap(), [output.clone()], "another sub's frame is not this viewer's");
        assert!(hub.terms.lock().unwrap().contains_key(&sub));
        notify.term_frame(sub, TermFrame { seq: 2, event: TermEvent::Exit });
        assert_eq!(*got.lock().unwrap(), [output.clone(), TermFrame { seq: 2, event: TermEvent::Exit }]);
        assert!(hub.terms.lock().unwrap().is_empty(), "nothing follows an exit");
        assert_eq!(hub.term_input(sub, "aGk=".into()), Err("This terminal is not open here.".to_string()));

        // An error ends it too; so does a viewer that has gone.
        let (sink, _) = viewer(true);
        let sub = hub.insert_term_for_test(sink);
        notify.term_frame(sub, TermFrame { seq: 0, event: TermEvent::Error { message: "This session is not running in Maya.".into() } });
        assert!(hub.terms.lock().unwrap().is_empty());
        let (sink, got) = viewer(false);
        let sub = hub.insert_term_for_test(sink);
        notify.term_frame(sub, output.clone());
        assert_eq!(*got.lock().unwrap(), [output]);
        assert!(hub.terms.lock().unwrap().is_empty(), "a closed viewer is detached");
    }

    #[test]
    fn a_snapshot_for_a_sub_the_phone_does_not_hold_lets_the_main_s_view_go() {
        let hub = test_hub();
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        let attached = TermFrame { seq: 0, event: TermEvent::Attached { snapshot: "aGk=".into(), rows: 40, cols: 120 } };
        notify.term_frame(7, attached);
        assert_eq!(*hub.sent.lock().unwrap(), [Up::TermDetach { sub: 7 }], "an attach that raced a restart");
        // Any other late frame, as after a detach, sends nothing.
        notify.term_frame(7, TermFrame { seq: 1, event: TermEvent::Output { data: "eA==".into() } });
        notify.term_frame(7, TermFrame { seq: 2, event: TermEvent::Exit });
        assert_eq!(hub.sent.lock().unwrap().len(), 1);
        assert!(hub.terms.lock().unwrap().is_empty());
    }

    #[test]
    fn a_terminal_opened_while_the_main_is_away_is_lost_and_tried_again() {
        let hub = test_hub();
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        hub.set_link_for_test(AssistantLink { connected: true, main_name: Some("desk".into()), mirror: Some(MirrorAccess::Allowed), ..Default::default() }, true);
        notify.mirrored(true, vec![mirrored_card("on", true)], vec![]);
        // The board stays, greyed, while the link is down.
        hub.set_link_for_test(AssistantLink { connected: false, main_name: Some("desk".into()), mirror: Some(MirrorAccess::Allowed), ..Default::default() }, true);
        let (sink, got) = viewer(true);
        assert!(hub.term_attach("on", sink).is_ok(), "not a refusal: the viewer tries again");
        assert_eq!(*got.lock().unwrap(), vec![TermFrame { seq: 0, event: TermEvent::Lost }]);
        assert!(hub.sent.lock().unwrap().is_empty(), "nothing went out");
        assert!(hub.terms.lock().unwrap().is_empty());
        assert!(!notify.live());
    }

    #[test]
    fn a_viewer_that_attaches_again_as_the_client_restarts_is_refused_and_leaves_no_sub() {
        let hub = test_hub();
        let notify = HubClientNotify { hub: Arc::downgrade(&hub), stop: Arc::new(AtomicBool::new(false)) };
        hub.set_link_for_test(AssistantLink { connected: true, main_name: Some("desk".into()), mirror: Some(MirrorAccess::Allowed), ..Default::default() }, true);
        notify.mirrored(true, vec![mirrored_card("on", true)], vec![]);
        // A viewer told it is lost attaches again at once, from inside its sink.
        let again: Arc<Mutex<Vec<Result<u64, String>>>> = Arc::default();
        let (weak, out) = (Arc::downgrade(&hub), again.clone());
        hub.insert_term_for_test(Box::new(move |frame| {
            if frame.event == TermEvent::Lost {
                let h = weak.upgrade().unwrap();
                out.lock().unwrap().push(h.term_attach("on", viewer(true).0));
            }
            true
        }));
        hub.start_client();
        let again = again.lock().unwrap().clone();
        assert_eq!(again.len(), 1, "the viewer was told it is lost");
        assert!(again[0].is_err(), "the old link's state was gone first: {again:?}");
        assert!(hub.sent.lock().unwrap().is_empty(), "no attach went out on the old link");
        assert!(hub.terms.lock().unwrap().is_empty(), "no sub is left behind");
        assert!(!notify.live(), "so the new link does not tick fast");
        hub.stop_client();
    }

    #[test]
    fn the_phone_has_no_sessions_of_its_own_to_resume() {
        let hub = test_hub();
        assert!(hub.remembered().is_empty(), "not joined to a main");
        let out = hub.resume_remembered(&[remembered_row(None, false, "l1")]);
        assert_eq!(out[0].error.as_deref(), Some("This phone runs no sessions."));
    }
}
