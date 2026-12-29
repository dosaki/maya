//! The wire protocol between a main Maya and its assistants: JSON messages
//! with a `type`, each sealed in a `secure::Channel`, plus the pairing code.

use crate::launch::LaunchOptions;
use crate::model::Card;
use crate::net::live::TermFrame;
use base64::Engine;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

pub const PROTOCOL: u32 = 2;
pub const DEFAULT_PORT: u16 = 4127;
pub const CODE_TTL_MS: u64 = 5 * 60_000;
pub const LOCKOUT_MS: u64 = 5 * 60_000;
pub const LOCKOUT_AFTER: u32 = 3;
pub const PAIR_TRIES: u32 = 3;
/// Larger frames are refused unparsed (a board with attachments stays well under).
pub const MAX_FRAME: usize = 64 * 1024 * 1024;
/// Frames before `welcome` are small; a stranger cannot make a Maya buffer more.
pub const PRE_AUTH_FRAME: usize = 64 * 1024;
/// A Maya with this cap follows the main to a new host on `move`.
pub const CAP_FOLLOW: &str = "follow";
/// A Maya with this cap can become a main when sent `promote`.
pub const CAP_LEAD: &str = "lead";
/// A Maya with this cap wants the main's board (`mirror`) and sends `request`s.
pub const CAP_MIRROR: &str = "mirror";
/// A main with this cap interprets voice commands for a mirroring Maya
/// (`Request::Interpret`, `Request::Execute`).
pub const CAP_VOICE: &str = "voice";
/// A Maya with this cap wants the main's Chat (`chat`, `brain`) and sends the chat requests.
pub const CAP_CHAT: &str = "chat";
/// A Maya with this cap starts a session in a new worktree when asked (`LaunchOptions::worktree`).
pub const CAP_WORKTREE: &str = "worktree";
/// A Maya with this cap can show the live terminal of a Native session it hosts
/// (`term_attach`, `term_input`, `term_detach`, `term_frame`).
pub const CAP_TERMINAL: &str = "terminal";
/// From an assistant in `hello`: it honours a terminal pick in Start and Resume.
/// From a main in `welcome.caps`: it reads `Up::Terminals`.
pub const CAP_PICK_TERMINAL: &str = "pick-terminal";
/// From an assistant in `hello`: it answers `ask_brain`.
pub const CAP_ASK_BRAIN: &str = "ask-brain";
/// From an assistant or a phone in `hello`: it wants the main's My Work
/// (`Down::Work`). From a main in `welcome.caps`: it accepts
/// `Request::Action` and `Request::Deployment`.
pub const CAP_WORK: &str = "work";
/// From an assistant in `hello`: it starts a session with one of its custom
/// agents (`LaunchOptions::custom`), which its board lists. From a main in
/// `welcome.caps`: it starts one on itself or relays one to a machine that can.
pub const CAP_CUSTOM_AGENTS: &str = "custom-agents";
/// From an assistant in `hello`: it resumes and lists sessions with one of its
/// custom agents (`custom` in Resume and ListResumable). Without it, it would
/// read `~/.claude` and ignore the custom agent. From a main in `welcome.caps`:
/// it resumes with one on itself or relays one to a machine that can.
pub const CAP_CUSTOM_RESUME: &str = "custom-resume";
/// From an assistant or a phone in `hello`: it wants `Down::Routines` and takes
/// `CommandKind::Routine`. From a main in `welcome.caps`: it reads
/// `Up::Routines` and answers `Request::Routine`.
pub const CAP_ROUTINES: &str = "routines";
/// From an assistant in `hello`: it answers `CommandKind::Image`. From a main
/// in `welcome.caps`: it answers `Request::ChatImage`. Nothing sends either to
/// a Maya that did not announce it.
pub const CAP_IMAGES: &str = "images";
/// From an assistant in `hello`: it answers `CommandKind::Replies`. From a
/// main in `welcome.caps`: it answers a phone's `Replies`. Nothing sends one
/// to a Maya that did not announce it.
pub const CAP_REPLIES: &str = "replies";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    /// The file's path on the main, exactly as the reply's `Attached file:`
    /// line gives it; the assistant saves the copy under its file name and
    /// points that line at the copy.
    pub name: String,
    /// The file's bytes, base64.
    pub bytes: String,
}

/// Assistant → main.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Up {
    Hello {
        protocol: u32,
        app: String,
        name: String,
        hostname: String,
        platform: String,
        /// What this Maya can do (`CAP_FOLLOW`, `CAP_LEAD`); an older Maya sends none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        caps: Vec<String>,
        /// When this Maya's brain went dormant (epoch ms), so a handover
        /// summary covers what she missed; None when she never ran one, or
        /// from an older Maya.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        brain_dormant_since: Option<u64>,
        /// The group of trusted devices this Maya holds; an older Maya sends none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<super::group::GroupCopy>,
        /// The terminals this machine can open a session in; None from an older Maya.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminals: Option<crate::terminal_choice::TerminalChoices>,
    },
    /// This machine's routines, runs and questions: sent when they change, to
    /// a main with `CAP_ROUTINES`. An older main ignores it.
    Routines(crate::routine::view::MachineRoutines),
    /// This machine's terminals changed (a Settings change); sent only to a main with `CAP_PICK_TERMINAL`.
    Terminals { terminals: crate::terminal_choice::TerminalChoices },
    /// This machine's machine-wide slash commands, per agent: sent once on
    /// connecting and again when they change. Needs no cap: an older main
    /// ignores it.
    Commands {
        #[serde(deserialize_with = "known_commands")]
        agents: Vec<crate::commands::AgentCommands>,
    },
    Board {
        cards: Vec<Card>,
        dirs: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "known_agents")]
        agents: Option<Vec<crate::agents::AgentInfo>>,
        /// What was running on this machine when its Maya last stopped; an older Maya sends none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remembered: Option<Vec<crate::remembered::Remembered>>,
        /// The custom agents a new session here can start; an older Maya sends none.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "known_custom_agents")]
        custom_agents: Option<Vec<crate::custom_agent::CustomAgent>>,
    },
    Result { id: u64, ok: bool, #[serde(default)] error: Option<String>, #[serde(default)] data: Option<Value> },
    /// Act on the pool through the main (a mirroring Maya only). `machine`
    /// names the target for kinds that need one; the main's own name, or
    /// none, means the main.
    Request { id: u64, #[serde(default)] machine: Option<String>, request: Request },
    /// Show the live terminal of `session` (on `machine`, or the main's own when none) as `term_frame`s tagged `sub`.
    TermAttach { sub: u64, #[serde(default)] machine: Option<String>, session: String },
    /// Type into the terminal attached as `sub`; `data` is base64.
    TermInput { sub: u64, data: String },
    /// Stop the terminal attached as `sub`.
    TermDetach { sub: u64 },
    /// An event of the terminal a viewer attached as `sub`, relayed up from the Maya hosting it.
    TermFrame { sub: u64, frame: TermFrame },
    Ping,
}

/// A board's agents, without the ones this Maya cannot read. A newer Maya
/// may list an agent this one has never heard of; failing on it would fail
/// the whole board and freeze every card from that machine.
fn known_agents<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<crate::agents::AgentInfo>>, D::Error> {
    let raw: Option<Vec<Value>> = Option::deserialize(d)?;
    Ok(raw.map(|list| list.into_iter().filter_map(|a| serde_json::from_value::<crate::agents::AgentInfo>(a).ok()).filter(|a| a.harness != crate::model::Harness::Other).collect()))
}

/// A board's custom agents, without one of a kind this Maya cannot start
/// or cannot read, as `known_agents` does for the agents.
fn known_custom_agents<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<crate::custom_agent::CustomAgent>>, D::Error> {
    let raw: Option<Vec<Value>> = Option::deserialize(d)?;
    Ok(raw.map(|list| list.into_iter().filter_map(|a| serde_json::from_value::<crate::custom_agent::CustomAgent>(a).ok()).filter(|a| crate::custom_agent::KINDS.contains(&a.kind)).collect()))
}

/// A machine's command lists, without the ones this Maya cannot read: an
/// agent it has never heard of, or an entry it cannot parse, is dropped
/// rather than failing the whole message.
fn known_commands<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<crate::commands::AgentCommands>, D::Error> {
    let raw: Vec<Value> = Vec::deserialize(d)?;
    Ok(raw.into_iter().filter_map(|a| serde_json::from_value::<crate::commands::AgentCommands>(a).ok()).filter(|a| a.harness != crate::model::Harness::Other).collect())
}

/// Main → assistant.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Down {
    /// The main's group of trusted devices, its own entry among the members.
    Group(super::group::GroupCopy),
    /// `mirror` answers a Maya that asked with `CAP_MIRROR`: whether the main
    /// will mirror to it. Absent for anyone else.
    Welcome {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mirror: Option<bool>,
        /// What this main can do for a mirroring Maya (`CAP_VOICE`); an older main sends none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        caps: Vec<String>,
    },
    Bye { reason: String },
    Command { id: u64, #[serde(flatten)] kind: CommandKind },
    /// The main is now at `host:port` with the public key `key`: pin it and
    /// reconnect there. The main closes the connection after it.
    Move { host: String, port: u16, key: String },
    /// The main's board for a mirroring Maya; `allowed: false` (and nothing
    /// else) once the main's switch for it is off.
    Mirror {
        allowed: bool,
        #[serde(default)]
        cards: Vec<Card>,
        #[serde(default)]
        machines: Vec<crate::net::routing::MachineInfo>,
        /// The main's merged "was running" list; its own rows carry its name.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        remembered: Vec<crate::remembered::RememberedRow>,
        /// The word the main listens for, which a mirroring Maya's voice
        /// answers to too; an older main, or a phone main, sends none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wake_word: Option<String>,
    },
    /// One new turn of the main's Chat (`{who, text, at, via}`), for a Maya that
    /// asked with `CAP_MIRROR` and `CAP_CHAT`.
    Chat { turn: Value },
    /// The main's brain status (`{dot, pending, job, ready}`), sent to the same Mayas as `chat`.
    Brain { status: Value },
    /// The answer to the `request` with this id.
    Response { id: u64, ok: bool, #[serde(default)] error: Option<String>, #[serde(default)] data: Option<Value> },
    /// Show the live terminal of `session` as `term_frame`s tagged `sub`.
    TermAttach { sub: u64, session: String },
    /// Type into the terminal attached as `sub`; `data` is base64.
    TermInput { sub: u64, data: String },
    /// Stop the terminal attached as `sub`.
    TermDetach { sub: u64 },
    /// An event of the terminal attached as `sub`.
    TermFrame { sub: u64, frame: TermFrame },
    /// The main's My Work, for a Maya whose `hello` carried `CAP_WORK`: sent
    /// right after `welcome` and whenever it changes.
    Work(crate::work::WorkSnapshot),
    /// Every machine's routines, for a Maya whose `hello` carried
    /// `CAP_ROUTINES`: sent right after `welcome` and whenever they change.
    Routines(crate::routine::view::RoutinesSnapshot),
    Pong,
}

/// One turn of a phone's voice conversation, oldest first.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VoiceTurn {
    /// "user" or "maya".
    pub who: String,
    pub text: String,
}

/// What a mirroring Maya asks of the main: a command on the pool (never
/// `Promote`), or a listing the main's own page reads locally.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Command(CommandKind),
    ListDirs,
    ListAgents,
    /// A spoken command for the main's agent; `history` is the phone's
    /// conversation so far. Answered with `{say, pending?: {say, action}}`.
    Interpret { command: String, #[serde(default)] history: Vec<VoiceTurn> },
    /// A validated action the user confirmed by voice; the main validates it
    /// again against its board before running it. Answered with `{say}`.
    Execute { action: Value },
    /// The main's Chat turns so far, oldest first.
    ChatHistory,
    /// An image file the main's chat named, answered as `image::ImageData`.
    ChatImage { path: String },
    /// A message typed in the main's Chat; the main runs it as a chat turn.
    ChatSend { text: String },
    /// The Chat has been read up to now.
    ChatSeen,
    /// Cancels the main's pending window.
    WindowCancel,
    /// Stops the main's brain working.
    BrainStop,
    /// Removes a device from the group, by its public key.
    RemoveMember { key: String },
    /// The machine-wide slash commands, per agent, of `Up::Request.machine`
    /// (the main's own when none).
    ListCommands,
    /// A change to the main's action items, from any member.
    Action(crate::work::action::Op),
    /// Approves (or rejects) a run waiting for the environments with these
    /// ids, from a Maya the main lets mirror; refused when the run now
    /// waits for others.
    Deployment { run_id: u64, repo: String, environment_ids: Vec<u64>, approve: bool },
    /// Starts a review of the pull request on the main (a mirroring Maya only).
    Review { pr: crate::reviews::ReviewPr },
    /// A request on a routine of `Up::Request.machine` (the main's own when none).
    Routine(crate::routine::view::RoutineOp),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CommandKind {
    Reply { session: String, text: String, #[serde(default)] attachments: Vec<Attachment> },
    Answer { session: String, ask_id: u64, question: usize, option: usize },
    /// Stops the session's turn (Esc, nothing else).
    Stop { session: String },
    /// Answers a question with a pick: an option, several, the user's own words or "chat about this".
    /// `Answer` stays for older peers that only know an option index.
    Pick { session: String, ask_id: u64, question: usize, pick: crate::answer::Pick },
    Compact { session: String },
    Close { session: String },
    Rename { session: String, name: String },
    SetOption { session: String, setting: String, value: String },
    CycleMode { session: String },
    Slash { session: String, text: String },
    Start { dir: Option<String>, prompt: String, options: LaunchOptions },
    Resume {
        dir: String,
        session: String,
        #[serde(default)]
        agent: crate::model::Harness,
        /// Where to open it; None uses the Settings choice.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminal: Option<crate::config::NewSessionTerminal>,
        /// The custom agent (its id) to resume with; None is the built-in agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        custom: Option<String>,
    },
    ListResumable {
        dir: String,
        #[serde(default)]
        agent: crate::model::Harness,
        /// The custom agent (its id) whose sessions to list; None is the built-in agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        custom: Option<String>,
    },
    History { session: String },
    /// An image file a session's reply names, read on the session's machine and
    /// answered as `image::ImageData`; sent only to a Maya with `CAP_IMAGES`.
    Image { session: String, path: String },
    /// The recent replies of a session (`transcript::Reply`s, oldest first),
    /// only those after `after` when it names one in the window; sent only to
    /// a Maya with `CAP_REPLIES`.
    Replies { session: String, after: Option<String> },
    /// The slash commands the session's agent offers there: the machine-wide
    /// ones plus its project's.
    ListCommands { session: String },
    /// A request on one of this machine's routines; sent only to a Maya with `CAP_ROUTINES`.
    Routine { op: crate::routine::view::RoutineOp },
    /// Forget these remembered sessions (Dismiss, Forget unticked).
    Forget { sessions: Vec<(crate::model::Harness, String)> },
    /// Become the main with this paired list (public keys only), and what
    /// the old main's Maya did while this one's brain was dormant (none for
    /// a phone, or from an older main).
    Promote {
        list: Vec<crate::config::PairedAssistant>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        /// Devices removed from the group, so the new main keeps refusing them.
        #[serde(default)]
        removed: Vec<crate::config::PairedAssistant>,
        /// The version of the group this list belongs to.
        #[serde(default)]
        version: u64,
        /// The group's relay, so the new main keeps it (absent from older mains).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        relay: Option<super::relay_proto::RelayInfo>,
    },
    /// Answer this question from this machine's brain notes.
    AskBrain { question: String },
}

pub fn encode<T: Serialize>(m: &T) -> String {
    serde_json::to_string(m).unwrap_or_default()
}

fn decode<T: for<'de> Deserialize<'de>>(s: &str) -> Result<T, String> {
    if s.len() > MAX_FRAME {
        return Err(format!("frame too large ({} bytes)", s.len()));
    }
    serde_json::from_str(s).map_err(|e| format!("bad message: {e}"))
}

pub fn decode_up(s: &str) -> Result<Up, String> {
    decode(s)
}

pub fn decode_down(s: &str) -> Result<Down, String> {
    decode(s)
}

pub(crate) fn random(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    rand::rng().fill_bytes(&mut b);
    b
}

pub fn new_id() -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random(12))
}

/// The six-digit code shown on the main while pairing is open; it allows
/// `PAIR_TRIES` pairings that start, from any address.
pub struct PairingWindow {
    pub code: String,
    pub expires_at_ms: u64,
    pub tries_left: u32,
}

impl PairingWindow {
    pub fn new(now_ms: u64) -> PairingWindow {
        let n = u32::from_le_bytes(random(4).try_into().unwrap()) % 1_000_000;
        PairingWindow { code: format!("{n:06}"), expires_at_ms: now_ms + CODE_TTL_MS, tries_left: PAIR_TRIES }
    }

    /// Takes one try for a pairing that is starting; false once the code
    /// expired or its tries are gone.
    pub fn take_try(&mut self, now_ms: u64) -> bool {
        if now_ms > self.expires_at_ms || self.tries_left == 0 {
            return false;
        }
        self.tries_left -= 1;
        true
    }
}

/// Wrong pairing codes per address; three in five minutes lock it out.
#[derive(Default)]
pub struct Attempts {
    failures: HashMap<String, Vec<u64>>,
}

impl Attempts {
    pub fn failed(&mut self, addr: &str, now_ms: u64) {
        // Old failures age out, and an address with none left is forgotten.
        self.failures.retain(|_, v| {
            v.retain(|t| now_ms.saturating_sub(*t) < LOCKOUT_MS);
            !v.is_empty()
        });
        self.failures.entry(addr.to_string()).or_default().push(now_ms);
    }

    pub fn locked(&self, addr: &str, now_ms: u64) -> bool {
        self.failures.get(addr).map_or(false, |v| v.iter().filter(|t| now_ms.saturating_sub(**t) < LOCKOUT_MS).count() >= LOCKOUT_AFTER as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_responses_and_mirrors_round_trip_and_older_frames_still_decode() {
        use crate::net::routing::MachineInfo;
        let req = Up::Request { id: 7, machine: Some("laptop".into()), request: Request::Command(CommandKind::Compact { session: "s1".into() }) };
        assert_eq!(decode_up(&encode(&req)).unwrap(), req);
        let dirs = Up::Request { id: 8, machine: None, request: Request::ListDirs };
        assert_eq!(decode_up(&encode(&dirs)).unwrap(), dirs);
        let resp = Down::Response { id: 7, ok: false, error: Some("no".into()), data: None };
        assert_eq!(decode_down(&encode(&resp)).unwrap(), resp);
        let mirror = Down::Mirror { allowed: true, cards: vec![], machines: vec![MachineInfo { name: "desk".into(), hostname: "desk".into(), platform: "macos".into(), connected: true }], remembered: vec![], wake_word: None };
        assert_eq!(decode_down(&encode(&mirror)).unwrap(), mirror);
        assert_eq!(decode_down(r#"{"type":"mirror","allowed":false}"#).unwrap(), Down::Mirror { allowed: false, cards: vec![], machines: vec![], remembered: vec![], wake_word: None });
        assert!(!encode(&mirror).contains("wake_word"), "no word, no field");
        let worded = Down::Mirror { allowed: true, cards: vec![], machines: vec![], remembered: vec![], wake_word: Some("Jarvis".into()) };
        assert!(encode(&worded).contains(r#""wake_word":"Jarvis""#));
        assert_eq!(decode_down(&encode(&worded)).unwrap(), worded);
        let offered = Down::Welcome { name: "desk".into(), mirror: Some(true), caps: vec![] };
        assert_eq!(decode_down(&encode(&offered)).unwrap(), offered);
        assert!(!encode(&Down::Welcome { name: "desk".into(), mirror: None, caps: vec![] }).contains("mirror"), "no offer, no field");
        assert_eq!(decode_down(r#"{"type":"welcome","name":"desk"}"#).unwrap(), Down::Welcome { name: "desk".into(), mirror: None, caps: vec![] });
    }

    #[test]
    fn terminal_frames_round_trip_with_their_tags() {
        use crate::net::live::TermEvent;
        let f = TermFrame { seq: 3, event: TermEvent::Output { data: "w6k=".into() } };
        let up = Up::TermFrame { sub: 9, frame: f.clone() };
        let s = encode(&up);
        assert!(s.contains(r#""type":"term_frame""#) && s.contains(r#""seq":3"#) && s.contains(r#""kind":"output""#), "{s}");
        assert_eq!(decode_up(&s).unwrap(), up);
        for up in [Up::TermAttach { sub: 1, machine: Some("laptop".into()), session: "s1".into() }, Up::TermInput { sub: 1, data: "aGk=".into() }, Up::TermDetach { sub: 1 }] {
            assert_eq!(decode_up(&encode(&up)).unwrap(), up);
        }
        for down in [Down::TermAttach { sub: 2, session: "s1".into() }, Down::TermInput { sub: 2, data: "aGk=".into() }, Down::TermDetach { sub: 2 }, Down::TermFrame { sub: 2, frame: TermFrame { seq: 0, event: TermEvent::Lost } }] {
            assert_eq!(decode_down(&encode(&down)).unwrap(), down);
        }
        assert_eq!(decode_up(r#"{"type":"term_attach","sub":1,"session":"s1"}"#).unwrap(), Up::TermAttach { sub: 1, machine: None, session: "s1".into() });
        assert_eq!(CAP_TERMINAL, "terminal");
    }

    #[test]
    fn a_card_says_live_only_when_it_is() {
        use crate::model::{Card, Harness, State};
        let card = Card { session_id: "s1".into(), pid: 1, name: "s1".into(), cwd: "/x".into(), state: State::Idle, state_since: 0, snippet: String::new(), awaiting: None, has_inbox: false, harness: Harness::Kiro, pr: None, context: None, machine: None, machine_address: None, machine_platform: None, terminal: None, stale: false, model: None, branch: None, brain: false, native: false, shell: false, usage: None, limits: None, status_line: None, live: false, transcript_size: None, config_dir: None };
        let plain = serde_json::to_string(&card).unwrap();
        assert!(!plain.contains("live"), "{plain}");
        assert!(!serde_json::from_str::<Card>(&plain).unwrap().live, "a card without the field is not live");
        let live = serde_json::to_string(&Card { live: true, ..card }).unwrap();
        assert!(live.contains(r#""live":true"#), "{live}");
        assert!(serde_json::from_str::<Card>(&live).unwrap().live);
    }

    #[test]
    fn voice_requests_round_trip() {
        let ask = Up::Request { id: 7, machine: None, request: Request::Interpret { command: "what needs me".into(), history: vec![VoiceTurn { who: "user".into(), text: "hi".into() }, VoiceTurn { who: "maya".into(), text: "Hello.".into() }] } };
        assert_eq!(decode_up(&encode(&ask)).unwrap(), ask);
        let run = Up::Request { id: 8, machine: None, request: Request::Execute { action: serde_json::json!({"kind": "answer", "session": "s1", "option": 1}) } };
        assert_eq!(decode_up(&encode(&run)).unwrap(), run);
    }

    #[test]
    fn chat_frames_and_requests_round_trip() {
        let turn = serde_json::json!({"who": "maya", "text": "Done.", "at": 5, "via": "chat"});
        let chat = Down::Chat { turn: turn.clone() };
        assert_eq!(decode_down(&encode(&chat)).unwrap(), chat);
        assert!(encode(&chat).contains(r#""type":"chat""#));
        let brain = Down::Brain { status: serde_json::json!({"dot": "working", "pending": null, "job": "x", "ready": true}) };
        assert_eq!(decode_down(&encode(&brain)).unwrap(), brain);
        for r in [Request::ChatHistory, Request::ChatSend { text: "hi".into() }, Request::ChatSeen, Request::WindowCancel, Request::BrainStop, Request::ChatImage { path: "/x/a.png".into() }] {
            let up = Up::Request { id: 1, machine: None, request: r };
            assert_eq!(decode_up(&encode(&up)).unwrap(), up);
        }
        assert_eq!(CAP_CHAT, "chat");
    }

    #[test]
    fn image_commands_round_trip_and_the_cap_is_named() {
        assert_eq!(CAP_IMAGES, "images");
        let image = CommandKind::Image { session: "s1".into(), path: "/x/a.png".into() };
        let up = Up::Request { id: 2, machine: Some("laptop".into()), request: Request::Command(image) };
        assert_eq!(decode_up(&encode(&up)).unwrap(), up);
    }

    #[test]
    fn replies_commands_round_trip_and_the_cap_is_named() {
        assert_eq!(CAP_REPLIES, "replies");
        for after in [None, Some("u1:0".to_string())] {
            let replies = CommandKind::Replies { session: "s1".into(), after };
            let up = Up::Request { id: 3, machine: Some("laptop".into()), request: Request::Command(replies) };
            assert_eq!(decode_up(&encode(&up)).unwrap(), up);
        }
    }

    #[test]
    fn stop_and_pick_round_trip() {
        let stop = CommandKind::Stop { session: "s1".into() };
        assert_eq!(serde_json::from_str::<CommandKind>(&serde_json::to_string(&stop).unwrap()).unwrap(), stop);
        let pick = CommandKind::Pick { session: "s1".into(), ask_id: 9, question: 1, pick: crate::answer::Pick::Own { text: "use the second, but rename it".into() } };
        let text = serde_json::to_string(&pick).unwrap();
        let CommandKind::Pick { pick: crate::answer::Pick::Own { text: own }, ask_id: 9, question: 1, .. } = serde_json::from_str(&text).unwrap() else { panic!("expected an own-words pick") };
        assert_eq!(own, "use the second, but rename it");
    }

    #[test]
    fn welcome_carries_caps_only_when_there_are_some() {
        let voiced = Down::Welcome { name: "desk".into(), mirror: Some(true), caps: vec![CAP_VOICE.into()] };
        assert_eq!(decode_down(&encode(&voiced)).unwrap(), voiced);
        assert!(!encode(&Down::Welcome { name: "desk".into(), mirror: None, caps: vec![] }).contains("caps"));
    }

    #[test]
    fn an_old_welcome_without_caps_still_decodes() {
        assert_eq!(decode_down(r#"{"type":"welcome","name":"desk","mirror":true}"#).unwrap(), Down::Welcome { name: "desk".into(), mirror: Some(true), caps: vec![] });
    }

    #[test]
    fn resume_without_an_agent_means_claude_code() {
        let k: CommandKind = serde_json::from_str(r#"{"kind":"resume","dir":"maya","session":"abc"}"#).unwrap();
        assert_eq!(k, CommandKind::Resume { dir: "maya".into(), session: "abc".into(), agent: crate::model::Harness::ClaudeCode, terminal: None, custom: None });
        let k: CommandKind = serde_json::from_str(r#"{"kind":"list_resumable","dir":"maya","agent":"grok"}"#).unwrap();
        assert_eq!(k, CommandKind::ListResumable { dir: "maya".into(), agent: crate::model::Harness::Grok, custom: None });
    }

    #[test]
    fn a_resume_with_a_custom_agent_round_trips() {
        let old: CommandKind = serde_json::from_str(r#"{"kind":"resume","dir":"d","session":"s"}"#).unwrap();
        assert!(matches!(old, CommandKind::Resume { custom: None, .. }));
        let new = CommandKind::Resume { dir: "d".into(), session: "s".into(), agent: Default::default(), terminal: None, custom: Some("agent-1".into()) };
        let text = serde_json::to_string(&new).unwrap();
        assert!(text.contains(r#""custom":"agent-1""#), "{text}");
        assert_eq!(serde_json::from_str::<CommandKind>(&text).unwrap(), new);
        let none = CommandKind::Resume { dir: "d".into(), session: "s".into(), agent: Default::default(), terminal: None, custom: None };
        assert!(!serde_json::to_string(&none).unwrap().contains("custom"));

        let old: CommandKind = serde_json::from_str(r#"{"kind":"list_resumable","dir":"d"}"#).unwrap();
        assert!(matches!(old, CommandKind::ListResumable { custom: None, .. }));
        let new = CommandKind::ListResumable { dir: "d".into(), agent: Default::default(), custom: Some("agent-1".into()) };
        let text = serde_json::to_string(&new).unwrap();
        assert!(text.contains(r#""custom":"agent-1""#), "{text}");
        assert_eq!(serde_json::from_str::<CommandKind>(&text).unwrap(), new);
        let none = CommandKind::ListResumable { dir: "d".into(), agent: Default::default(), custom: None };
        assert!(!serde_json::to_string(&none).unwrap().contains("custom"));
        assert_eq!(CAP_CUSTOM_RESUME, "custom-resume");
    }

    #[test]
    fn a_resume_without_a_terminal_reads_as_before_and_one_with_it_round_trips() {
        let old: CommandKind = serde_json::from_str(r#"{"kind":"resume","dir":"d","session":"s"}"#).unwrap();
        assert!(matches!(old, CommandKind::Resume { terminal: None, .. }));
        let new = CommandKind::Resume { dir: "d".into(), session: "s".into(), agent: Default::default(), terminal: Some(crate::config::NewSessionTerminal::Native), custom: None };
        let back: CommandKind = serde_json::from_str(&serde_json::to_string(&new).unwrap()).unwrap();
        assert_eq!(back, new);
    }

    #[test]
    fn messages_round_trip_with_a_type_tag() {
        let up = Up::Hello { protocol: PROTOCOL, app: "0.1.0".into(), name: "laptop".into(), hostname: "tiagos-mbp".into(), platform: "macos".into(), caps: vec![], brain_dormant_since: None, terminals: None, group: None };
        let s = encode(&up);
        assert!(s.contains("\"type\":\"hello\""), "{s}");
        assert_eq!(decode_up(&s).unwrap(), up);
        let down = Down::Command { id: 7, kind: CommandKind::Reply { session: "s1".into(), text: "go".into(), attachments: vec![] } };
        let s = encode(&down);
        assert!(s.contains("\"type\":\"command\"") && s.contains("\"kind\":\"reply\"") && s.contains("\"id\":7"), "{s}");
        assert_eq!(decode_down(&s).unwrap(), down);
        let result = Up::Result { id: 7, ok: false, error: Some("no".into()), data: None };
        assert_eq!(decode_up(&encode(&result)).unwrap(), result);
        let slash = Down::Command { id: 8, kind: CommandKind::Slash { session: "s1".into(), text: "/review".into() } };
        let s = encode(&slash);
        assert!(s.contains("\"kind\":\"slash\"") && s.contains("\"text\":\"/review\""), "{s}");
        assert_eq!(decode_down(&s).unwrap(), slash);
        let welcome = Down::Welcome { name: "desk".into(), mirror: None, caps: vec![] };
        assert_eq!(decode_down(&encode(&welcome)).unwrap(), welcome);
    }

    #[test]
    fn a_board_from_an_older_maya_has_no_agents() {
        let old = r#"{"type":"board","cards":[],"dirs":["proj"]}"#;
        let Up::Board { agents, .. } = serde_json::from_str::<Up>(old).unwrap() else { panic!() };
        assert_eq!(agents, None);
        let new = encode(&Up::Board { cards: vec![], dirs: vec![], agents: Some(vec![crate::agents::claude()]), remembered: None, custom_agents: None });
        assert!(new.contains("\"agents\":[{\"harness\":\"claude-code\""), "{new}");
    }

    #[test]
    fn a_board_without_custom_agents_still_reads() {
        let old = r#"{"type":"board","cards":[],"dirs":["proj"],"agents":[]}"#;
        let Up::Board { custom_agents, .. } = decode_up(old).unwrap() else { panic!() };
        assert_eq!(custom_agents, None, "an older Maya cannot start one");
        assert!(!encode(&Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None }).contains("custom_agents"));
    }

    #[test]
    fn a_board_with_custom_agents_round_trips() {
        let max = crate::custom_agent::CustomAgent { id: "agent-1".into(), command: "claude-max".into(), kind: crate::model::Harness::ClaudeCode, config_dir: Some("/h/.claude-max".into()) };
        let board = Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: Some(vec![max.clone()]) };
        let text = encode(&board);
        assert!(text.contains(r#""custom_agents":[{"id":"agent-1","command":"claude-max","kind":"claude-code","configDir":"/h/.claude-max"}]"#), "{text}");
        assert_eq!(decode_up(&text).unwrap(), board);
        let none = Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: Some(vec![]) };
        assert_eq!(decode_up(&encode(&none)).unwrap(), none, "a newer Maya with none still says so");
        // One of a kind this Maya does not know is dropped, the rest kept.
        let future = text.replacen(r#"[{"id""#, r#"[{"id":"agent-2","command":"x","kind":"future-agent"},{"id""#, 1);
        let Up::Board { custom_agents, .. } = decode_up(&future).unwrap() else { panic!() };
        assert_eq!(custom_agents, Some(vec![max]));
    }

    #[test]
    fn the_custom_agents_cap_is_named() {
        assert_eq!(CAP_CUSTOM_AGENTS, "custom-agents");
    }

    #[test]
    fn a_card_from_an_agent_this_maya_does_not_know_still_decodes() {
        use crate::model::{Card, Harness, State};
        let card = Card { session_id: "s1".into(), pid: 1, name: "s1".into(), cwd: "/x".into(), state: State::Idle, state_since: 0, snippet: String::new(), awaiting: None, has_inbox: false, harness: Harness::Kiro, pr: None, context: None, machine: None, machine_address: None, machine_platform: None, terminal: None, stale: false, model: None, branch: None, brain: false, native: false, shell: false, usage: None, limits: None, status_line: None, live: false, transcript_size: None, config_dir: None };
        let text = encode(&Up::Board { cards: vec![card], dirs: vec![], agents: None, remembered: None, custom_agents: None }).replace("\"harness\":\"kiro\"", "\"harness\":\"future-agent\"");
        let Up::Board { cards, .. } = decode_up(&text).unwrap() else { panic!() };
        assert_eq!(cards[0].harness, Harness::Other);
    }

    #[test]
    fn a_board_listing_an_agent_this_maya_does_not_know_still_decodes() {
        // A newer Maya with one more agent must not freeze every card from its machine.
        let board = r#"{"type":"board","cards":[],"dirs":[],"agents":[{"harness":"future","models":[]},{"harness":"claude-code","models":[]}]}"#;
        let Up::Board { agents, .. } = decode_up(board).unwrap() else { panic!() };
        let claude = crate::agents::AgentInfo { harness: crate::model::Harness::ClaudeCode, models: vec![], efforts: vec![], modes: vec![] };
        assert_eq!(agents, Some(vec![claude]), "the unknown one is dropped, the rest kept");
        let Up::Board { agents, .. } = decode_up(r#"{"type":"board","cards":[],"dirs":[]}"#).unwrap() else { panic!() };
        assert_eq!(agents, None, "an old board still has none");
        let Up::Board { agents, .. } = decode_up(r#"{"type":"board","cards":[],"dirs":[],"agents":null}"#).unwrap() else { panic!() };
        assert_eq!(agents, None);
    }

    #[test]
    fn decode_rejects_garbage_and_wrong_types() {
        assert!(decode_up("not json").is_err());
        assert!(decode_up(r#"{"type":"dance"}"#).is_err());
        assert!(decode_up(r#"{"type":"result","id":"seven"}"#).is_err());
        assert!(decode_down(r#"{"type":"command","id":1,"kind":"explode"}"#).is_err());
        assert!(decode_up(&"x".repeat(MAX_FRAME + 1)).is_err(), "oversized frames are refused before parsing");
    }

    #[test]
    fn pairing_codes_are_six_digits_with_three_tries_until_they_expire() {
        let mut w = PairingWindow::new(1_000);
        assert_eq!(w.code.len(), 6);
        assert!(w.code.chars().all(|c| c.is_ascii_digit()));
        assert!(w.take_try(1_000 + CODE_TTL_MS));
        assert!(w.take_try(2_000));
        assert!(w.take_try(2_000));
        assert!(!w.take_try(2_000), "three tries, then none");
        let mut late = PairingWindow::new(1_000);
        assert!(!late.take_try(1_000 + CODE_TTL_MS + 1), "expired");
        assert_eq!(late.tries_left, PAIR_TRIES, "an expired code takes no try");
    }

    #[test]
    fn three_wrong_codes_lock_an_address_out() {
        let mut a = Attempts::default();
        for _ in 0..2 {
            a.failed("10.0.0.5", 1_000);
        }
        assert!(!a.locked("10.0.0.5", 1_000));
        a.failed("10.0.0.5", 1_000);
        assert!(a.locked("10.0.0.5", 1_000));
        assert!(!a.locked("10.0.0.6", 1_000));
        assert!(!a.locked("10.0.0.5", 1_000 + LOCKOUT_MS + 1));
        a.failed("10.0.0.7", 1_000 + LOCKOUT_MS + 1);
        assert_eq!(a.failures.len(), 1, "addresses whose failures aged out are pruned");
    }

    #[test]
    fn a_hello_without_caps_has_none_and_caps_round_trip() {
        let old = r#"{"type":"hello","protocol":2,"app":"0.15.0","name":"n","hostname":"h","platform":"macos"}"#;
        let Up::Hello { caps, .. } = decode_up(old).unwrap() else { panic!() };
        assert!(caps.is_empty());
        let hello = Up::Hello { protocol: PROTOCOL, app: "x".into(), name: "n".into(), hostname: "h".into(), platform: "macos".into(), caps: vec![CAP_FOLLOW.into(), CAP_LEAD.into()], brain_dormant_since: None, terminals: None, group: None };
        let s = encode(&hello);
        assert!(s.contains(r#""caps":["follow","lead"]"#), "{s}");
        assert_eq!(decode_up(&s).unwrap(), hello);
    }

    #[test]
    fn move_carries_the_new_main_s_key_and_promote_carries_the_list() {
        let mv = Down::Move { host: "192.168.55.70".into(), port: 4127, key: "a2V5".into() };
        let s = encode(&mv);
        assert!(s.contains(r#""type":"move""#) && s.contains(r#""key":"a2V5""#), "{s}");
        assert_eq!(decode_down(&s).unwrap(), mv);
        let entry = crate::config::PairedAssistant { id: "a1".into(), name: "laptop".into(), hostname: "h".into(), platform: "macos".into(), key: "a2V5".into(), address: String::new(), last_seen: None, mirror: false, generation: 0 };
        let p = Down::Command { id: 3, kind: CommandKind::Promote { list: vec![entry], summary: None, removed: vec![], version: 0, relay: None } };
        let s = encode(&p);
        assert!(s.contains(r#""kind":"promote""#) && s.contains(r#""key":"a2V5""#) && !s.contains("token"), "{s}");
        assert_eq!(decode_down(&s).unwrap(), p);
    }

    #[test]
    fn promote_carries_a_summary_only_when_there_is_one_and_an_old_promote_has_none() {
        let with = Down::Command { id: 3, kind: CommandKind::Promote { list: vec![], summary: Some("User asked for #52; done.".into()), removed: vec![], version: 0, relay: None } };
        let s = encode(&with);
        assert!(s.contains(r#""summary":"User asked for #52; done.""#), "{s}");
        assert_eq!(decode_down(&s).unwrap(), with);
        let without = Down::Command { id: 4, kind: CommandKind::Promote { list: vec![], summary: None, removed: vec![], version: 0, relay: None } };
        assert!(!encode(&without).contains("summary"), "no summary, no field");
        assert_eq!(decode_down(&encode(&without)).unwrap(), without);
        let old = r#"{"type":"command","id":5,"kind":"promote","list":[]}"#;
        assert_eq!(decode_down(old).unwrap(), Down::Command { id: 5, kind: CommandKind::Promote { list: vec![], summary: None, removed: vec![], version: 0, relay: None } });
    }

    #[test]
    fn hello_says_when_her_brain_went_dormant_and_an_older_hello_says_never() {
        let hello = Up::Hello { protocol: PROTOCOL, app: "x".into(), name: "n".into(), hostname: "h".into(), platform: "macos".into(), caps: vec![], brain_dormant_since: Some(42), terminals: None, group: None };
        let s = encode(&hello);
        assert!(s.contains(r#""brain_dormant_since":42"#), "{s}");
        assert_eq!(decode_up(&s).unwrap(), hello);
        let never = Up::Hello { protocol: PROTOCOL, app: "x".into(), name: "n".into(), hostname: "h".into(), platform: "macos".into(), caps: vec![], brain_dormant_since: None, terminals: None, group: None };
        assert!(!encode(&never).contains("brain_dormant_since"));
        let old = r#"{"type":"hello","protocol":2,"app":"0.26.0","name":"n","hostname":"h","platform":"macos","caps":["lead"]}"#;
        let Up::Hello { brain_dormant_since, .. } = decode_up(old).unwrap() else { panic!() };
        assert_eq!(brain_dormant_since, None);
    }

    fn a_group() -> super::super::group::GroupCopy {
        let m = |id: &str, key: &str| crate::config::PairedAssistant { id: id.into(), name: id.into(), hostname: "h".into(), platform: "macos".into(), key: key.into(), address: String::new(), last_seen: None, mirror: false, generation: 1 };
        super::super::group::GroupCopy { version: 3, members: vec![m("a1", "a2V5")], removed: vec![m("a2", "b2xk")], relay: None }
    }

    #[test]
    fn group_round_trips() {
        let g = Down::Group(a_group());
        let s = encode(&g);
        assert!(s.contains(r#""type":"group""#), "{s}");
        assert_eq!(decode_down(&s).unwrap(), g);
    }

    #[test]
    fn an_old_hello_decodes_with_no_group() {
        let old = r#"{"type":"hello","protocol":2,"app":"0.26.0","name":"n","hostname":"h","platform":"macos"}"#;
        let Up::Hello { group, .. } = decode_up(old).unwrap() else { panic!() };
        assert_eq!(group, None);
        let with = Up::Hello { protocol: PROTOCOL, app: "x".into(), name: "n".into(), hostname: "h".into(), platform: "macos".into(), caps: vec![], brain_dormant_since: None, terminals: None, group: Some(a_group()) };
        assert_eq!(decode_up(&encode(&with)).unwrap(), with);
    }

    #[test]
    fn an_old_promote_decodes_with_no_tombstones() {
        let old = r#"{"type":"command","id":5,"kind":"promote","list":[]}"#;
        let Down::Command { kind: CommandKind::Promote { removed, version, .. }, .. } = decode_down(old).unwrap() else { panic!() };
        assert!(removed.is_empty());
        assert_eq!(version, 0);
    }

    #[test]
    fn a_promote_with_a_relay_round_trips_and_one_without_still_decodes() {
        let relay = Some(super::super::relay_proto::RelayInfo { address: "r:1".into(), account: "a".into() });
        let with = Down::Command { id: 3, kind: CommandKind::Promote { list: vec![], summary: None, removed: vec![], version: 2, relay: relay.clone() } };
        assert_eq!(decode_down(&encode(&with)).unwrap(), with);
        let old = r#"{"type":"command","id":5,"kind":"promote","list":[],"version":2}"#;
        let Down::Command { kind: CommandKind::Promote { relay, .. }, .. } = decode_down(old).unwrap() else { panic!() };
        assert_eq!(relay, None);
    }

    #[test]
    fn remove_member_request_round_trips() {
        let up = Up::Request { id: 9, machine: None, request: Request::RemoveMember { key: "a2V5".into() } };
        let s = encode(&up);
        assert!(s.contains("remove_member"), "{s}");
        assert_eq!(decode_up(&s).unwrap(), up);
    }

    #[test]
    fn a_hello_from_an_older_maya_has_no_terminals() {
        let old = r#"{"type":"hello","protocol":2,"app":"0.30.0","name":"n","hostname":"h","platform":"macos","caps":["lead"]}"#;
        let Up::Hello { terminals, .. } = decode_up(old).unwrap() else { panic!() };
        assert_eq!(terminals, None);
    }

    #[test]
    fn a_hello_carries_the_terminals() {
        use crate::config::NewSessionTerminal;
        let terminals = Some(crate::terminal_choice::describe("linux", NewSessionTerminal::Terminal));
        let hello = Up::Hello { protocol: PROTOCOL, app: "x".into(), name: "n".into(), hostname: "h".into(), platform: "linux".into(), caps: vec![CAP_PICK_TERMINAL.into()], brain_dormant_since: None, terminals, group: None };
        let s = encode(&hello);
        assert!(s.contains(r#""terminals":{"platform":"linux""#), "{s}");
        assert_eq!(decode_up(&s).unwrap(), hello);
    }

    #[test]
    fn a_terminals_update_round_trips() {
        use crate::config::NewSessionTerminal;
        let up = Up::Terminals { terminals: crate::terminal_choice::describe("macos", NewSessionTerminal::Iterm) };
        let s = encode(&up);
        assert!(s.contains(r#""type":"terminals""#), "{s}");
        assert_eq!(decode_up(&s).unwrap(), up);
        assert_eq!(CAP_PICK_TERMINAL, "pick-terminal");
    }

    #[test]
    fn commands_round_trip_and_drop_unknown_agents() {
        let text = r#"{"type":"commands","agents":[{"harness":"future","commands":[]},{"harness":"claude-code","commands":[{"name":"compact","source":"builtin"}]}]}"#;
        let Up::Commands { agents } = decode_up(text).unwrap() else { panic!() };
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].harness, crate::model::Harness::ClaudeCode);
        assert_eq!(agents[0].commands[0].name, "compact");
        let up = Up::Commands { agents };
        assert_eq!(decode_up(&encode(&up)).unwrap(), up);
        // A broken entry is dropped too, never the whole message.
        let Up::Commands { agents } = decode_up(r#"{"type":"commands","agents":[{"harness":"codex"},{"harness":"codex","commands":[]}]}"#).unwrap() else { panic!() };
        assert_eq!(agents.len(), 1);
    }

    #[test]
    fn list_commands_round_trips_as_a_command_and_a_request() {
        let down = Down::Command { id: 3, kind: CommandKind::ListCommands { session: "s1".into() } };
        let s = encode(&down);
        assert!(s.contains(r#""kind":"list_commands","session":"s1""#), "{s}");
        assert_eq!(decode_down(&s).unwrap(), down);
        let up = Up::Request { id: 4, machine: Some("desk".into()), request: Request::ListCommands };
        let s = encode(&up);
        assert!(s.contains(r#""request":"list_commands""#), "{s}");
        assert_eq!(decode_up(&s).unwrap(), up);
    }

    fn was(id: &str) -> crate::remembered::Remembered {
        crate::remembered::Remembered { agent: crate::model::Harness::ClaudeCode, session_id: id.into(), dir: "/Users/x/dev/calibre".into(), name: "calibre-88".into(), first_seen_ms: 1, last_seen_ms: 2, gone_at_ms: None, offered: true, offered_at_ms: None, error: None, native: false, config_dir: None }
    }

    #[test]
    fn a_board_carries_what_was_running_and_an_older_board_has_none() {
        let board = Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: Some(vec![was("s1")]), custom_agents: None };
        let s = encode(&board);
        assert!(s.contains(r#""remembered":[{"agent":"claude-code","sessionId":"s1""#), "{s}");
        assert_eq!(decode_up(&s).unwrap(), board);
        let Up::Board { remembered, .. } = decode_up(r#"{"type":"board","cards":[],"dirs":[]}"#).unwrap() else { panic!() };
        assert_eq!(remembered, None);
        assert!(!encode(&Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None }).contains("remembered"));
    }

    #[test]
    fn a_board_with_fields_and_agents_this_maya_does_not_know_still_parses() {
        let newer = r#"{"type":"board","cards":[],"dirs":[],"remembered":[{"agent":"future-agent","sessionId":"x","dir":"/x","name":"x","firstSeenMs":1,"lastSeenMs":2,"somethingNew":true}],"alsoNew":1}"#;
        let Up::Board { remembered, .. } = decode_up(newer).unwrap() else { panic!() };
        assert_eq!(remembered.unwrap()[0].agent, crate::model::Harness::Other);
    }

    #[test]
    fn forget_names_each_session_by_agent_and_id() {
        let f = Down::Command { id: 4, kind: CommandKind::Forget { sessions: vec![(crate::model::Harness::Codex, "c1".into())] } };
        let s = encode(&f);
        assert!(s.contains(r#""kind":"forget","sessions":[["codex","c1"]]"#), "{s}");
        assert_eq!(decode_down(&s).unwrap(), f);
    }

    #[test]
    fn a_mirror_carries_the_remembered_rows_only_when_there_are_some() {
        let rows = vec![crate::remembered::RememberedRow { machine: Some("desk".into()), waiting: false, entry: was("s1") }];
        let m = Down::Mirror { allowed: true, cards: vec![], machines: vec![], remembered: rows, wake_word: None };
        assert_eq!(decode_down(&encode(&m)).unwrap(), m);
        assert!(!encode(&Down::Mirror { allowed: false, cards: vec![], machines: vec![], remembered: vec![], wake_word: None }).contains("remembered"));
    }

    #[test]
    fn ask_brain_round_trips() {
        let d = Down::Command { id: 9, kind: CommandKind::AskBrain { question: "Where is the deploy key?".into() } };
        let s = encode(&d);
        assert!(s.contains(r#""kind":"ask_brain""#) && s.contains(r#""question":"Where is the deploy key?""#), "{s}");
        assert_eq!(decode_down(&s).unwrap(), d);
        assert_eq!(CAP_ASK_BRAIN, "ask-brain");
    }
    #[test]
    fn work_round_trips() {
        use crate::work::action::{CreatedBy, Op, OpKind};
        use crate::work::testing::{pr, snapshot};
        assert_eq!(CAP_WORK, "work");
        let down = Down::Work(snapshot(3));
        let s = encode(&down);
        assert!(s.starts_with(r#"{"type":"work""#) && s.contains(r#""deploymentsChecked":true"#), "{s}");
        assert_eq!(decode_down(&s).unwrap(), down);
        // Every field may be missing (an unreadable row is left out alone:
        // see `work::tests`), so an older or newer main's snapshot still reads.
        assert_eq!(decode_down(r#"{"type":"work"}"#).unwrap(), Down::Work(crate::work::WorkSnapshot::default()));
        let op = Op { id: "op1".into(), at: 5, by: CreatedBy::You, kind: OpKind::Close { item: "i1".into(), how: crate::work::action::CloseHow::Done }, origin: None };
        for request in [Request::Action(op), Request::Deployment { run_id: 99, repo: "Org/bedrock".into(), environment_ids: vec![11, 12], approve: true }, Request::Review { pr: pr(451) }] {
            let up = Up::Request { id: 3, machine: None, request };
            assert_eq!(decode_up(&encode(&up)).unwrap(), up);
        }
        let s = encode(&Request::Deployment { run_id: 99, repo: "o/r".into(), environment_ids: vec![], approve: false });
        assert_eq!(s, r#"{"deployment":{"run_id":99,"repo":"o/r","environment_ids":[],"approve":false}}"#);
    }

    #[test]
    fn a_two_hundred_item_snapshot_fits_a_frame() {
        let len = encode(&Down::Work(crate::work::testing::snapshot(200))).len();
        println!("a 200-item Down::Work encodes to {len} bytes");
        assert!(len < MAX_FRAME / 100, "{len} bytes");
    }

    #[test]
    fn routines_messages_round_trip() {
        use crate::routine::view::{MachineRoutines, RoutineAlert, RoutineOp, RoutinesSnapshot};
        assert_eq!(CAP_ROUTINES, "routines");
        let mine = MachineRoutines { machine: "laptop".into(), away: false, scheduler: true, alerts: vec![RoutineAlert { id: "a1".into(), at: 5, title: "t".into(), body: "b".into(), speak: Some("s".into()) }], ..Default::default() };
        let up = Up::Routines(mine.clone());
        assert_eq!(decode_up(&encode(&up)).unwrap(), up);
        let down = Down::Routines(RoutinesSnapshot { machines: vec![mine] });
        assert_eq!(decode_down(&encode(&down)).unwrap(), down);
        let req = Up::Request { id: 4, machine: Some("laptop".into()), request: Request::Routine(RoutineOp::Answer { id: "q1".into(), answer: "yes".into() }) };
        assert_eq!(decode_up(&encode(&req)).unwrap(), req);
        let cmd = Down::Command { id: 1, kind: CommandKind::Routine { op: RoutineOp::Log { id: "routine-1".into(), run: "r1".into() } } };
        assert_eq!(decode_down(&encode(&cmd)).unwrap(), cmd);
        assert_eq!(serde_json::to_value(RoutineOp::SetEnabled { id: "routine-1".into(), enabled: false }).unwrap(), serde_json::json!({"op":"setEnabled","id":"routine-1","enabled":false}));
    }
}
