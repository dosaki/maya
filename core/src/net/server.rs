//! The main Maya's server: a WebSocket listener that pairs assistants, keeps
//! their board snapshots and sends them commands.
//!
//! Threads: one accept loop, and one thread per connection that owns its
//! socket. A main whose group has a relay also keeps a control socket there
//! on a thread of its own (`relay_host`); each device the relay puts through
//! gets a connection thread as a LAN peer does, capped per key, not address. The socket's read timeout (`TICK`, `LIVE_TICK` while a live
//! terminal streams on the link) is the loop's tick: each turn
//! writes the `Down` frames queued on the connection's channel, then tries
//! one read. A separate deadline (`SILENCE`) drops a peer that sends nothing,
//! and the stop flag ends every thread within a tick. Before `welcome` a
//! connection has `PRE_AUTH_DEADLINE` in all, and at most `MAX_PRE_AUTH`
//! such connections are open at once, `MAX_PRE_AUTH_PER_ADDRESS` of them
//! from any one address and `MAX_PRE_AUTH_RELAYED` through the relay.
//! Dropping a
//! connection's sender (a newer connection for the same assistant, or its
//! removal) ends that connection too; one that streams a live terminal,
//! whose sinks hold a copy of the sender, ends once it is no longer current.
//!
//! Locks: `Server` sits behind one mutex held only for bookkeeping. `Notify`
//! is never called with it held, so the Tauri adapter may take the app's own
//! locks (network, then server, then store) without a cycle, with one
//! exception: the saves, `Notify::paired` and `Notify::paired_list_changed`,
//! are made with it held, so they land in the order the list changed and an
//! older snapshot can never overwrite a newer one. Their adapter takes only
//! `store`, which comes after the server's mutex in that order (`AppState`
//! in the app's lib.rs), and nothing takes the server's mutex while holding `store`.
//! `LiveTerms` takes `store` too, so it is never called with the server's
//! mutex held; its sinks only queue on a connection's channel.
//!
//! Relays: the main passes an assistant's live terminal on to a viewer, a
//! mirroring Maya or its own page, under a sub of its own with the assistant
//! (`Server::relays`). A mirroring Maya's frames are queued on its channel
//! with the mutex held, so none lands after its view ended; the page's sink
//! is called only once the mutex is let go.

use super::group::{self, GroupCopy};
use super::relay_proto::{decode as decode_relay, Decoded, RelayInfo, RelayMsg};
use super::{relay_link, RelayState, RelayStatus};
use super::{tcp_of, Stream};
use super::merge::{display_names, RemoteBoard};
use super::identity::{encode_key, Keypair};
use super::live::{self, FrameSink, LiveTerms, TermEvent, TermFrame, TermView};
use super::protocol::{decode_up, encode, new_id, Attempts, CommandKind, Down, PairingWindow, Request, Up, CAP_ASK_BRAIN, CAP_CHAT, CAP_CUSTOM_AGENTS, CAP_CUSTOM_RESUME, CAP_FOLLOW, CAP_IMAGES, CAP_LEAD, CAP_MIRROR, CAP_PICK_TERMINAL, CAP_REPLIES, CAP_ROUTINES, CAP_TERMINAL, CAP_WORK, CAP_WORKTREE, MAX_FRAME, PRE_AUTH_FRAME, PROTOCOL};
use super::secure::{self, Channel, ChannelError, Fail, Got};
use super::routing::MachineInfo;
use super::{AssistantStatus, NetworkStatus, PairingCode};
use crate::config::{NetworkConfig, NetworkRole, PairedAssistant};
use crate::log;
use crate::model::Card;
use crate::remembered::{Key, RememberedRow};
use crate::store::now_ms;
use crate::routine::view::{for_peer, RoutineOp, RoutinesSnapshot};
use crate::work::WorkSnapshot;
use base64::Engine;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tungstenite::handshake::HandshakeError;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

/// How long one read waits; the connection loop's tick.
const TICK: Duration = Duration::from_millis(100);
/// Mirrors go out at most this often per connection; the last change still goes.
const MIRROR_GAP: Duration = Duration::from_millis(300);
/// A peer silent this long is dropped (assistants ping every 10 s).
const SILENCE: Duration = Duration::from_secs(15);
/// Connections beyond this are closed at once.
const MAX_CONNECTIONS: usize = 32;
/// Connections not yet through `welcome` beyond this are closed at once, so
/// strangers cannot hold every slot.
const MAX_PRE_AUTH: usize = 8;
/// And beyond this from one address, so one stranger cannot take them all.
const MAX_PRE_AUTH_PER_ADDRESS: usize = 2;
/// And beyond this through the relay, all keys together, so a hostile
/// relay cannot take the slots the LAN's handshakes need.
const MAX_PRE_AUTH_RELAYED: usize = MAX_PRE_AUTH / 2;
/// A connection must get through `welcome` within this, from accept.
const PRE_AUTH_DEADLINE: Duration = Duration::from_secs(10);
/// What `fail_pending` answers; `send_command_with` names the machine.
const DISCONNECTED: &str = "assistant disconnected";
/// The `bye` reason when the main could not save a pairing; the assistant
/// keeps nothing and says "The main could not save the pairing."
pub(crate) const PAIRING_NOT_SAVED: &str = "could not save the pairing";
/// Why `remove_member` refuses the main's own key.
pub const MAIN_NOT_REMOVABLE: &str = "The main cannot be removed; make another Maya the main first.";
/// Why `remove_member` refuses while the main role is being handed over.
pub const HANDOVER_RUNNING: &str = "A handover is running; try again in a moment.";
/// Why `remove_member` refuses once the server is stopping.
pub const MAIN_STOPPING: &str = "The main Maya is stopping; try again in a moment.";

/// What the server tells the app; the Tauri adapter lives in the app's `lib.rs`.
/// `paired` and `paired_list_changed` are called with the server's mutex
/// held (see the module docs) and must not take it; the others never are.
/// Both saves say whether they reached the disk: a pairing or a removal
/// that could not be saved is not made; a refresh on connect or disconnect
/// (address, last seen) that could not be saved is only logged. Both get
/// the whole group as it is stored (the main's own entry is not in it).
pub trait Notify: Send + Sync {
    fn board_changed(&self);
    /// An assistant's first board when this run of the main holds none for
    /// it (it just paired, or the main just started), before it joins the
    /// boards: nothing on it is announced. Later changes are.
    fn board_seeded(&self, cards: &[crate::model::Card]);
    fn status_changed(&self, status: NetworkStatus);
    fn paired(&self, assistant: &PairedAssistant, group: &GroupCopy) -> Result<(), String>;
    fn paired_list_changed(&self, group: &GroupCopy) -> Result<(), String>;
    /// A mirroring Maya's request, run on a worker thread with no lock held.
    /// `machine` is `None` for this main itself. The result is what this
    /// main's own page would get for the same action.
    fn request(&self, _machine: Option<&str>, _request: Request) -> Result<Option<Value>, String> {
        Err("This Maya cannot answer requests.".into())
    }
    /// What this main offers a mirroring Maya, sent in `welcome`.
    fn main_caps(&self) -> Vec<String> {
        vec![]
    }
    /// The terminals this main hosts and streams to a mirroring Maya; `None`
    /// from a main with none (a phone). Asked once, when the server starts.
    fn live_terms(&self) -> Option<Arc<dyn LiveTerms>> {
        None
    }
    /// The link to the group's relay changed (`NetworkStatus::relay` too).
    fn relay_status(&self, _status: RelayStatus) {}
    /// An assistant's routines were stored (`Up::Routines`); read them with
    /// the boards.
    fn routines_changed(&self) {}
    /// The relay at `info` took this main's hand-over (Make main): it holds
    /// another key as its main now, so it owes this Maya's key no release.
    fn relay_handed_over(&self, _info: &RelayInfo) {}
}

struct Conn {
    tx: Sender<Down>,
    serial: u64,
    /// The encoded `Down::Work` last sent on this connection; None before
    /// any, and always for a Maya without `CAP_WORK`.
    work_sent: Option<Arc<str>>,
    /// The encoded `Down::Routines` last sent on this connection; None before
    /// any, and always for a Maya without `CAP_ROUTINES`.
    routines_sent: Option<Arc<str>>,
    /// It came through the relay: it ends when the group's relay changes.
    relayed: bool,
}

struct Pending {
    conn: u64,
    tx: Sender<Result<Option<Value>, String>>,
}

/// What the main knows of a connected (or once connected) assistant beyond
/// its paired entry, which holds its name, hostname, platform and address.
struct Peer {
    /// The Maya version it runs.
    app: String,
    /// What it can do (`CAP_FOLLOW`, `CAP_LEAD`); empty for an older Maya.
    caps: Vec<String>,
    last_seen: u64,
    /// Its last board failed to decode; the one before it is kept.
    unreadable_board: bool,
    /// When its brain went dormant, as its `hello` said; None when it never
    /// ran one (or is an older Maya). Kept in memory only.
    brain_dormant_since: Option<u64>,
    /// The terminals it can open a session in, as its `hello` or its last
    /// `terminals` said; None for an older Maya. Kept in memory only.
    terminals: Option<crate::terminal_choice::TerminalChoices>,
    /// Its machine-wide slash commands, as its last `commands` said; None
    /// until it sends them, and always from an older Maya. Kept in memory only.
    commands: Option<Vec<crate::commands::AgentCommands>>,
    /// Its routines, as its last `routines` said, as it sent them; None until
    /// it sends them, and always from an older Maya. Kept in memory only.
    routines: Option<crate::routine::view::MachineRoutines>,
}

pub(crate) const UNREADABLE_BOARD: &str = "sent a board this version cannot read; update Maya on both machines";

impl Peer {
    /// What the assistants list says beside its name, if anything.
    fn note(&self) -> Option<String> {
        let ours = env!("CARGO_PKG_VERSION");
        let mut parts = vec![];
        if !self.app.is_empty() && self.app != ours {
            parts.push(format!("runs Maya {}; this Mac runs {ours}", self.app));
        }
        if self.unreadable_board {
            parts.push(UNREADABLE_BOARD.to_string());
        }
        Some(parts.join("; ")).filter(|n| !n.is_empty())
    }
}

/// Why a frame that did not decode matters: a board this version cannot
/// read (a newer Maya's session state…) is worth telling the user about;
/// any other bad frame is only logged.
fn unreadable_board(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| v.get("type").and_then(Value::as_str) == Some("board"))
}

pub struct Server {
    /// Every paired assistant's last snapshot, `machine` set to its display name.
    pub boards: Vec<RemoteBoard>,
    pub pairing: Option<PairingWindow>,
    by_id: HashMap<String, RemoteBoard>,
    conns: HashMap<String, Conn>,
    pending: HashMap<u64, Pending>,
    next_id: u64,
    attempts: Attempts,
    /// The last code took its three tries without a pairing.
    code_used_up: bool,
    /// The live members of the group, this main left out.
    paired: Vec<PairedAssistant>,
    /// The group's tombstones: removed keys, refused like unknown ones.
    removed: Vec<PairedAssistant>,
    /// The group's version, raised at every change of who is in it.
    version: u64,
    /// The group's relay, if it has one.
    relay: Option<RelayInfo>,
    /// Raised whenever `set_relay` changes the relay: a socket the relay
    /// put through carries the one it came under, and is let in only while
    /// it is still current.
    relay_gen: u64,
    /// How this main's link to that relay stands; `None` without one.
    relay_status: Option<RelayStatus>,
    /// This main's own entry, which the group it sends carries.
    own: PairedAssistant,
    peers: HashMap<String, Peer>,
    /// A handover to a new main is running; no second one may start.
    handover: bool,
    /// Pairings recorded but not yet registered as connections: a handover
    /// would hand them over without moving them, so it waits for none.
    pairings_in_flight: HashSet<String>,
    /// The main's last board for mirroring Mayas: one board and the serial it was taken at.
    mirror: Option<MirrorBoard>,
    mirror_serial: u64,
    /// The word this main listens for, sent with its board; `None` sends none.
    wake_word: Option<String>,
    /// This main's name, so an assistant with the same name gets a label of
    /// its own (the main's own name means the main in a request).
    main_name: String,
    /// This main hosts live terminals (`Notify::live_terms`), so it can
    /// stream its own and relay its assistants'. A phone acting as main cannot.
    terminals: bool,
    /// Assistants' live terminals this main relays to a viewer, by the sub
    /// the main chose with the assistant (from `next`, never reused).
    relays: HashMap<u64, Relay>,
    /// A redirect listener's new main: members that come back are sent there.
    redirect: Option<MoveTarget>,
    /// The latest My Work and its encoding, for the Mayas with `CAP_WORK`.
    work: Option<(WorkSnapshot, Arc<str>)>,
    /// The latest routines of every machine, for the Mayas with `CAP_ROUTINES`
    /// (each is sent it without its own entry).
    routines: Option<RoutinesSnapshot>,
}

/// An assistant's live terminal the main relays to one viewer.
struct Relay {
    assistant: String,
    /// The assistant's connection the relay was made on.
    assistant_serial: u64,
    to: RelayTo,
}

/// Who views a relayed terminal.
enum RelayTo {
    /// A mirroring Maya's connection, under the sub it chose.
    Mirror { id: String, serial: u64, sub: u64 },
    /// The main's own page. Shared, so the assistant's connection can call it
    /// once it has let go of the server's mutex.
    Page(PageSink),
}

type PageSink = Arc<Mutex<FrameSink>>;

/// What a viewer reads for a Maya that is away, or that this main does not know.
const NOT_CONNECTED: &str = "That Maya is not connected.";
/// What a viewer reads for a Maya too old to stream its terminals.
const CANNOT_SHARE: &str = "That Maya cannot share a live terminal. Update it.";

/// Relays `session`'s live terminal on the assistant shown as `machine` to
/// `to`, under a new sub of the main's (the relay's id). The assistant hears
/// `term_attach` and answers with frames; nothing is sent when it is refused.
fn relay_attach(s: &mut Server, machine: &str, session: &str, to: RelayTo) -> Result<u64, &'static str> {
    let conn = s.id_for(machine).and_then(|id| s.conns.get(&id).map(|c| (c.tx.clone(), c.serial, id)));
    let Some((tx, assistant_serial, assistant)) = conn else { return Err(NOT_CONNECTED) };
    if !s.peers.get(&assistant).is_some_and(|p| p.caps.iter().any(|c| c == CAP_TERMINAL)) {
        return Err(CANNOT_SHARE);
    }
    let rid = s.next();
    if tx.send(Down::TermAttach { sub: rid, session: session.into() }).is_err() {
        return Err(NOT_CONNECTED);
    }
    s.relays.insert(rid, Relay { assistant, assistant_serial, to });
    Ok(rid)
}

/// The main's board as its page shows it; local cards have no `machine`.
struct MirrorBoard {
    serial: u64,
    cards: Vec<Card>,
    remembered: Vec<RememberedRow>,
}

impl Server {
    fn new(group: GroupCopy, own: PairedAssistant, main_name: String) -> Server {
        Server { boards: vec![], pairing: None, by_id: HashMap::new(), conns: HashMap::new(), pending: HashMap::new(), next_id: 0, attempts: Attempts::default(), code_used_up: false, paired: group.members, removed: group.removed, version: group.version, relay: group.relay, relay_gen: 0, relay_status: None, own, peers: HashMap::new(), handover: false, pairings_in_flight: HashSet::new(), mirror: None, mirror_serial: 0, wake_word: None, main_name, terminals: false, relays: HashMap::new(), redirect: None, work: None, routines: None }
    }

    /// The group as it is saved: no entry for this main.
    fn stored(&self) -> GroupCopy {
        GroupCopy { version: self.version, members: self.paired.clone(), removed: self.removed.clone(), relay: self.relay.clone() }
    }

    /// The group as the members get it: with this main's own entry.
    fn wire(&self) -> GroupCopy {
        let mut g = self.stored();
        g.members.push(self.own.clone());
        g
    }

    /// Takes `g` as the group.
    fn set_group(&mut self, g: GroupCopy) {
        self.paired = g.members;
        self.removed = g.removed;
        self.version = g.version;
        self.relay = g.relay;
    }

    /// Queues the group on every connection.
    fn send_group_to_all(&self) {
        let down = Down::Group(self.wire());
        for c in self.conns.values() {
            let _ = c.tx.send(down.clone());
        }
    }

    /// Ends the connection of a member just removed (`bye removed`) and
    /// drops its board; the caller syncs the boards.
    fn forget_removed(&mut self, id: &str) {
        if let Some(c) = self.conns.remove(id) {
            let _ = c.tx.send(Down::Bye { reason: "removed".into() });
        }
        self.by_id.remove(id);
        self.peers.remove(id);
    }

    /// The entry `id` lets its Maya mirror.
    fn may_mirror(&self, id: &str) -> bool {
        self.paired.iter().any(|p| p.id == id && p.mirror)
    }

    /// The machines a mirroring Maya can pick: this main first, then every
    /// paired assistant but `receiver`.
    fn mirror_machines(&self, main_name: &str, receiver: &str) -> Vec<MachineInfo> {
        let me = MachineInfo { name: main_name.into(), hostname: super::local_hostname(), platform: std::env::consts::OS.into(), connected: true };
        let others = self.paired.iter().zip(self.labels()).filter(|(p, _)| p.id != receiver).map(|(p, (id, label))| MachineInfo { name: label, hostname: p.hostname.clone(), platform: p.platform.clone(), connected: self.conns.contains_key(&id) });
        std::iter::once(me).chain(others).collect()
    }

    /// Makes the next tick send the board again to every mirroring Maya.
    fn bump_mirror(&mut self) {
        if let Some(board) = self.mirror.take() {
            self.mirror_serial += 1;
            self.mirror = Some(MirrorBoard { serial: self.mirror_serial, cards: board.cards, remembered: board.remembered });
        }
    }

    fn next(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn is_paired(&self, id: &str) -> bool {
        self.paired.iter().any(|p| p.id == id)
    }

    /// Each paired assistant's id and label: its name, with its address
    /// when another entry has the same name.
    fn labels(&self) -> Vec<(String, String)> {
        // The main joins the comparison but not the result: an assistant
        // named like it carries its address too.
        let entries: Vec<(String, String)> = std::iter::once((self.main_name.clone(), String::new())).chain(self.paired.iter().map(|p| (p.name.clone(), p.address.clone()))).collect();
        self.paired.iter().zip(display_names(&entries).into_iter().skip(1)).map(|(p, label)| (p.id.clone(), label)).collect()
    }

    /// Records a pairing by the Maya with `key`, through `group::add`. A
    /// live entry with that key is the same machine pairing again: it keeps
    /// its id, takes the names just given, and its old board goes.
    /// Otherwise it is a new entry, and a tombstone with that key goes.
    /// Returns the entry, what it was before and the tombstone it replaced
    /// (for `undo_pairing`).
    fn record_pairing(&mut self, key: &str, address: &str, name: &str, hostname: &str, platform: &str, mirror: bool) -> (PairedAssistant, Option<PairedAssistant>, Option<PairedAssistant>) {
        let previous = self.paired.iter().find(|p| p.key == key).cloned();
        let tomb = self.removed.iter().find(|r| r.key == key).cloned();
        let base = previous.clone().unwrap_or_else(|| PairedAssistant { id: new_id(), name: String::new(), hostname: String::new(), platform: String::new(), key: key.into(), address: String::new(), last_seen: None, mirror: false, generation: 0 });
        let entry = PairedAssistant { name: name.into(), hostname: hostname.into(), platform: platform.into(), address: address.into(), mirror, ..base };
        let mut g = self.stored();
        let a = group::add(&mut g, entry);
        self.set_group(g);
        self.pairings_in_flight.insert(a.id.clone());
        if previous.is_some() {
            self.by_id.remove(&a.id);
            self.peers.remove(&a.id);
            self.sync_boards();
        }
        (a, previous, tomb)
    }

    /// Takes back a pairing the assistant never completed: a new entry goes
    /// (and the tombstone it replaced comes back), an existing one gets its
    /// old names back. The version is left to the caller (`NewPairing::undo`).
    fn undo_pairing(&mut self, id: &str, previous: Option<PairedAssistant>, tomb: Option<PairedAssistant>) {
        self.pairings_in_flight.remove(id);
        match previous {
            Some(p) => {
                if let Some(e) = self.paired.iter_mut().find(|e| e.id == id) {
                    *e = p;
                }
            }
            None => {
                self.paired.retain(|e| e.id != id);
                self.by_id.remove(id);
                if let Some(t) = tomb.filter(|t| !self.paired.iter().any(|p| p.key == t.key)) {
                    self.removed.retain(|r| r.key != t.key);
                    self.removed.push(t);
                }
            }
        }
        self.peers.remove(id);
        self.sync_boards();
    }

    /// Brings a paired entry up to date as its machine connects: the address
    /// it connected from (kept when it came through the relay), the names
    /// it just gave, and when that was.
    fn refresh_entry(&mut self, id: &str, address: Option<&str>, name: &str, hostname: &str, platform: &str, now_ms: u64) {
        if let Some(p) = self.paired.iter_mut().find(|p| p.id == id) {
            if let Some(address) = address {
                p.address = address.into();
            }
            p.name = name.into();
            p.hostname = hostname.into();
            p.platform = platform.into();
            p.last_seen = Some(now_ms);
        }
    }

    fn label(&self, id: &str) -> String {
        self.labels().into_iter().find(|(i, _)| i == id).map(|(_, l)| l).unwrap_or_else(|| id.to_string())
    }

    /// The assistant shown as `machine`; a connected one wins should labels ever tie.
    fn id_for(&self, machine: &str) -> Option<String> {
        let ids: Vec<String> = self.labels().into_iter().filter(|(_, l)| l == machine).map(|(i, _)| i).collect();
        ids.iter().find(|i| self.conns.contains_key(*i)).or(ids.first()).cloned()
    }

    fn touch(&mut self, id: &str) {
        if let Some(p) = self.peers.get_mut(id) {
            p.last_seen = now_ms();
        }
    }

    /// Rebuilds `boards` from the snapshots, relabelled, with each machine's
    /// hostname, platform and address, and sorted by machine.
    fn sync_boards(&mut self) {
        let labels = self.labels();
        let mut boards: Vec<RemoteBoard> = self
            .paired
            .iter()
            .zip(labels)
            .filter_map(|(p, (id, label))| {
                self.by_id.get(&id).map(|b| {
                    let can = |cap: &str| self.peers.get(&id).is_some_and(|p| p.caps.iter().any(|c| c == cap));
                    RemoteBoard { machine: label.clone(), hostname: p.hostname.clone(), platform: p.platform.clone(), address: p.address.clone(), worktrees: can(CAP_WORKTREE), terminals: self.terminals && can(CAP_TERMINAL), terminal_choices: self.peers.get(&id).and_then(|p| p.terminals.clone()).filter(|_| b.connected && can(CAP_PICK_TERMINAL)), commands: self.peers.get(&id).and_then(|p| p.commands.clone()), custom_agents: b.custom_agents.clone().filter(|_| can(CAP_CUSTOM_AGENTS)), custom_resume: can(CAP_CUSTOM_RESUME), images: can(CAP_IMAGES), replies: can(CAP_REPLIES), routines: self.peers.get(&id).and_then(|p| p.routines.clone()).map(|r| crate::routine::view::MachineRoutines { machine: label.clone(), away: !b.connected, ..r }), ..b.clone() }
                })
            })
            .collect();
        boards.sort_by(|a, b| a.machine.cmp(&b.machine));
        self.boards = boards;
    }

    /// Ends the relay `rid` from the viewer's side: the assistant is told to
    /// stop streaming it, if that connection is still the current one.
    fn end_relay(&mut self, rid: u64) -> Option<Relay> {
        let relay = self.relays.remove(&rid)?;
        if let Some(c) = self.conns.get(&relay.assistant).filter(|c| c.serial == relay.assistant_serial) {
            let _ = c.tx.send(Down::TermDetach { sub: rid });
        }
        Some(relay)
    }

    /// Passes keys, base64, on to the assistant that streams the relay `rid`.
    /// While that connection is being replaced the keys are dropped and the
    /// relay kept: its `leave` soon tells the viewer it is `Lost`, and the
    /// viewer attaches again to the new one.
    fn relay_input(&self, rid: u64, data: String) -> Result<(), String> {
        let relay = self.relays.get(&rid).ok_or(super::client::NO_SUCH_TERMINAL)?;
        if let Some(c) = self.conns.get(&relay.assistant).filter(|c| c.serial == relay.assistant_serial) {
            let _ = c.tx.send(Down::TermInput { sub: rid, data });
        }
        Ok(())
    }

    /// Ends every relay the assistant's connection `serial` streamed: each
    /// viewer hears it is `Lost`. A mirroring Maya's frame is queued here,
    /// while its connection still holds the sub; the page's sinks come back,
    /// to be called once the mutex is let go.
    fn lose_relays(&mut self, serial: u64) -> Vec<PageSink> {
        let lost: Vec<u64> = self.relays.iter().filter(|(_, r)| r.assistant_serial == serial).map(|(rid, _)| *rid).collect();
        let mut pages = vec![];
        for relay in lost.into_iter().filter_map(|rid| self.relays.remove(&rid)) {
            match relay.to {
                RelayTo::Mirror { id, serial, sub } => {
                    if let Some(c) = self.conns.get(&id).filter(|c| c.serial == serial) {
                        let _ = c.tx.send(Down::TermFrame { sub, frame: TermFrame { seq: 0, event: TermEvent::Lost } });
                    }
                }
                RelayTo::Page(sink) => pages.push(sink),
            }
        }
        pages
    }

    fn fail_pending(&mut self, serial: u64) {
        self.pending.retain(|_, p| {
            if p.conn == serial {
                let _ = p.tx.send(Err(DISCONNECTED.into()));
                false
            } else {
                true
            }
        });
    }

    pub fn status(&self, now_ms: u64) -> NetworkStatus {
        let code = self.pairing.as_ref().filter(|w| now_ms <= w.expires_at_ms).map(|w| PairingCode { code: w.code.clone(), expires_at: w.expires_at_ms });
        let labels = self.labels();
        let assistants = self
            .paired
            .iter()
            .zip(labels)
            .map(|(p, (_, name))| {
                let peer = self.peers.get(&p.id);
                let connected = self.conns.contains_key(&p.id);
                let can = |cap: &str| connected && peer.is_some_and(|x| x.caps.iter().any(|c| c == cap));
                AssistantStatus { id: p.id.clone(), name, hostname: p.hostname.clone(), platform: p.platform.clone(), address: p.address.clone(), connected, last_seen: peer.map(|x| x.last_seen).or(p.last_seen), note: peer.and_then(Peer::note), can_lead: can(CAP_LEAD), can_follow: can(CAP_FOLLOW), mirror: p.mirror, wants_mirror: can(CAP_MIRROR), can_ask: can(CAP_ASK_BRAIN) }
            })
            .collect();
        NetworkStatus { role: NetworkRole::Main, code, assistants, addresses: super::local_addresses(), code_used_up: self.code_used_up, relay: self.relay_status.clone(), ..Default::default() }
    }
}

/// The server's mutex, recovered if a thread panicked while holding it.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Ctx {
    shared: Arc<Mutex<Server>>,
    notify: Arc<dyn Notify>,
    stop: Arc<AtomicBool>,
    main_name: String,
    /// This main's key pair: assistants pin its public half.
    identity: Arc<Keypair>,
    live: AtomicUsize,
    /// Connections accepted and not yet through `welcome`.
    pre_auth: Mutex<HandshakeSlots>,
    /// The terminals this main hosts, as `Notify::live_terms` gave them at start.
    terms: Option<Arc<dyn LiveTerms>>,
    /// How long the relay may say nothing before the control socket is
    /// given up, in ms: `RELAY_SILENCE`, shorter in tests.
    relay_silence_ms: AtomicU64,
    /// Set by `retry_relay`: the relay host opens a new control socket now, not after its backoff.
    relay_retry: AtomicBool,
}

/// Where a connection comes from: a peer on the LAN, or a device the relay
/// put through, known by the key it proved to the relay. Every device
/// through the relay arrives from the relay's one address, so those are
/// told apart by key instead.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Source {
    Address(IpAddr),
    Relayed(String),
}

impl Source {
    /// How log lines name it: the IP address, or `relay:` and the key's first 8 characters.
    fn who(&self) -> String {
        match self {
            Source::Address(ip) => ip.to_string(),
            Source::Relayed(key) => format!("relay:{}", key.chars().filter(|c| !c.is_control()).take(8).collect::<String>()),
        }
    }

    /// The address a paired entry records; none through the relay, which
    /// keeps the one last seen on the LAN.
    fn address(&self) -> Option<String> {
        match self {
            Source::Address(ip) => Some(ip.to_string()),
            Source::Relayed(_) => None,
        }
    }
}

/// Connections not yet through `welcome`, in all and per source.
#[derive(Default)]
struct HandshakeSlots {
    total: usize,
    /// Those through the relay, whatever their key.
    relayed: usize,
    by_address: HashMap<Source, usize>,
}

impl HandshakeSlots {
    /// Takes a slot for a connection from `source`, or says why there is
    /// none. A device through the relay is capped per key as a LAN peer is
    /// per address, and all of them together at `MAX_PRE_AUTH_RELAYED`.
    fn take(&mut self, source: &Source) -> Result<(), &'static str> {
        if self.total >= MAX_PRE_AUTH {
            return Err("too many connections still in their handshake");
        }
        let relayed = matches!(source, Source::Relayed(_));
        if relayed && self.relayed >= MAX_PRE_AUTH_RELAYED {
            return Err("too many connections through the relay still in their handshake");
        }
        let n = self.by_address.get(source).copied().unwrap_or(0);
        if n >= MAX_PRE_AUTH_PER_ADDRESS {
            return Err(match source {
                Source::Address(_) => "too many connections from this address still in their handshake",
                Source::Relayed(_) => "too many connections from this key still in their handshake",
            });
        }
        self.by_address.insert(source.clone(), n + 1);
        self.total += 1;
        if relayed {
            self.relayed += 1;
        }
        Ok(())
    }

    /// Gives back the slot `take` gave a connection from `source`.
    fn release(&mut self, source: &Source) {
        self.total = self.total.saturating_sub(1);
        if matches!(source, Source::Relayed(_)) {
            self.relayed = self.relayed.saturating_sub(1);
        }
        if let Some(n) = self.by_address.get_mut(source) {
            *n -= 1;
            if *n == 0 {
                self.by_address.remove(source);
            }
        }
    }
}

impl Ctx {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn announce(&self) {
        if self.stopped() {
            return;
        }
        let status = lock(&self.shared).status(now_ms());
        self.notify.status_changed(status);
    }
}

#[derive(Clone)]
pub struct ServerHandle {
    pub shared: Arc<Mutex<Server>>,
    stop: Arc<AtomicBool>,
    port: u16,
    ctx: Arc<Ctx>,
}

impl ServerHandle {
    /// Opens a fresh pairing window (a new code even when one is open).
    pub fn open_pairing(&self, now_ms: u64) -> Result<(String, u64), String> {
        let (code, expires, status) = {
            let mut s = lock(&self.shared);
            if s.redirect.is_some() {
                return Err("This Maya is no longer the main.".into());
            }
            if s.handover {
                log::line("network", "pairing stays closed during a handover");
                return Err("A handover is already running.".into());
            }
            let w = PairingWindow::new(now_ms);
            let out = (w.code.clone(), w.expires_at_ms);
            s.code_used_up = false;
            s.pairing = Some(w);
            (out.0, out.1, s.status(now_ms))
        };
        log::line("network", "pairing open for five minutes");
        self.ctx.notify.status_changed(status);
        Ok((code, expires))
    }

    /// Forgets the assistant `id`: see `remove_member`. An id no longer
    /// paired is already gone.
    pub fn remove_assistant(&self, id: &str) -> Result<(), String> {
        let key = lock(&self.shared).paired.iter().find(|p| p.id == id).map(|p| p.key.clone());
        match key {
            Some(key) => self.remove_member(&key),
            None => Ok(()),
        }
    }

    /// Removes the member with `key` from the group: it is told `bye
    /// removed`, its cards go, its key no longer opens a connection, and
    /// every other member gets the group with its tombstone. The new group
    /// is saved first; if that fails nothing changes and the error comes
    /// back. The main's own key is refused.
    pub fn remove_member(&self, key: &str) -> Result<(), String> {
        remove_member(&self.ctx, key)
    }

    /// Sets the group's relay, or clears it with `None`: saved first (if
    /// that fails nothing changes), then every member gets the group. The
    /// relay host opens or closes the control socket within a tick.
    /// Refused during a handover, as `remove_member` is.
    pub fn set_relay(&self, relay: Option<RelayInfo>) -> Result<(), String> {
        let status = {
            let mut s = lock(&self.ctx.shared);
            if s.redirect.is_some() {
                return Err("This Maya is no longer the main.".into());
            }
            if s.handover {
                return Err(HANDOVER_RUNNING.into());
            }
            if self.ctx.stopped() {
                return Err(MAIN_STOPPING.into());
            }
            let mut after = s.stored();
            if !group::set_relay(&mut after, relay.clone()) {
                return Ok(());
            }
            self.ctx.notify.paired_list_changed(&after)?;
            s.set_group(after);
            s.relay_gen += 1;
            s.send_group_to_all();
            // The connections through the old relay end here, whether or
            // not that relay is ever told: after the group, so they know.
            // One still in its handshake is refused when it registers.
            for c in s.conns.values().filter(|c| c.relayed) {
                let _ = c.tx.send(Down::Bye { reason: RELAY_LEFT.into() });
            }
            s.status(now_ms())
        };
        match &relay {
            Some(r) => log::line("network", format!("the group now uses the relay at {}", r.address)),
            None => log::line("network", "the group no longer uses a relay"),
        }
        self.ctx.notify.status_changed(status);
        Ok(())
    }

    /// Stops using the group's relay in this run only, without a save:
    /// for when the relay has dropped the group and the config cannot be
    /// saved. The control socket closes within a tick, the connections
    /// through the relay end (after their `bye`), and one still in its
    /// handshake is refused. The group's version stays, and the members are
    /// not sent a group: none was saved. The next save of the group (any
    /// change to it) saves it without the relay.
    pub fn leave_relay_for_now(&self) {
        let status = {
            let mut s = lock(&self.ctx.shared);
            if s.relay.is_none() {
                return;
            }
            s.relay = None;
            s.relay_gen += 1;
            for c in s.conns.values().filter(|c| c.relayed) {
                let _ = c.tx.send(Down::Bye { reason: RELAY_LEFT.into() });
            }
            s.status(now_ms())
        };
        log::line("network", "the group no longer uses its relay in this run; that could not be saved");
        self.ctx.notify.status_changed(status);
    }

    /// Has the relay host start afresh now: a join from Settings has just
    /// made this Maya the main there, with a copy of the group taken before
    /// the login. A held control socket is closed and a waiting retry cut
    /// short, and the new control socket sends the current group, with the
    /// backoff from the start.
    pub fn retry_relay(&self) {
        self.ctx.relay_retry.store(true, Ordering::SeqCst);
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Gives up the relay's control socket after `silence` without a word,
    /// instead of `RELAY_SILENCE`.
    #[cfg(feature = "test-hooks")]
    pub fn set_relay_silence_for_tests(&self, silence: Duration) {
        self.ctx.relay_silence_ms.store(silence.as_millis() as u64, Ordering::SeqCst);
    }

    /// This main's public key, as its assistants pin it.
    pub fn public_key(&self) -> [u8; 32] {
        self.ctx.identity.public
    }

    pub fn status(&self) -> NetworkStatus {
        lock(&self.shared).status(now_ms())
    }

    /// The group as the members get it, with this main's own entry: what a
    /// relay is handed on a join.
    pub fn wire_group(&self) -> GroupCopy {
        lock(&self.shared).wire()
    }

    pub fn boards(&self) -> Vec<RemoteBoard> {
        lock(&self.shared).boards.clone()
    }

    /// The main's board as its page shows it (local cards with no machine),
    /// for every mirroring Maya; each connection sends it on its next tick.
    pub fn mirror(&self, cards: Vec<Card>) {
        let mut s = lock(&self.shared);
        s.mirror_serial += 1;
        let remembered = s.mirror.as_ref().map(|b| b.remembered.clone()).unwrap_or_default();
        s.mirror = Some(MirrorBoard { serial: s.mirror_serial, cards, remembered });
    }

    /// Sends a Chat frame to every connected Maya that mirrors, asked for
    /// Chat and is allowed; the rest hear nothing.
    pub fn to_mirrors(&self, frame: Down) {
        let s = lock(&self.shared);
        for (id, conn) in &s.conns {
            let asked = s.peers.get(id).is_some_and(|p| p.caps.iter().any(|c| c == CAP_MIRROR) && p.caps.iter().any(|c| c == CAP_CHAT));
            if asked && s.may_mirror(id) {
                let _ = conn.tx.send(frame.clone());
            }
        }
    }

    /// The main's My Work for every connected Maya with `CAP_WORK`, mirroring
    /// or not: each is sent it unless it holds this snapshot already. Kept,
    /// so a Maya that connects later gets it right after `welcome`.
    pub fn work(&self, snap: WorkSnapshot) {
        let text: Arc<str> = encode(&snap).into();
        let mut guard = lock(&self.shared);
        let s = &mut *guard;
        for (id, conn) in s.conns.iter_mut() {
            let wants = s.peers.get(id).is_some_and(|p| p.caps.iter().any(|c| c == CAP_WORK));
            if wants && conn.work_sent.as_deref() != Some(&*text) && conn.tx.send(Down::Work(snap.clone())).is_ok() {
                conn.work_sent = Some(text.clone());
            }
        }
        s.work = Some((snap, text));
    }

    /// Every machine's routines for every connected Maya with `CAP_ROUTINES`:
    /// each is sent the snapshot without its own entry, unless that exact
    /// encoding went last. Kept, so a Maya that connects later gets it right
    /// after `welcome`.
    pub fn routines(&self, snap: RoutinesSnapshot) {
        let mut guard = lock(&self.shared);
        let s = &mut *guard;
        let labels: HashMap<String, String> = s.labels().into_iter().collect();
        for (id, conn) in s.conns.iter_mut() {
            let wants = s.peers.get(id).is_some_and(|p| p.caps.iter().any(|c| c == CAP_ROUTINES));
            if !wants {
                continue;
            }
            let mine = for_peer(&snap, labels.get(id).map(String::as_str).unwrap_or_default());
            let text: Arc<str> = encode(&mine).into();
            if conn.routines_sent.as_deref() != Some(&*text) && conn.tx.send(Down::Routines(mine)).is_ok() {
                conn.routines_sent = Some(text);
            }
        }
        s.routines = Some(snap);
    }

    /// The word this main listens for, which mirroring Mayas answer to as
    /// well; a change goes out with the board on the next tick.
    pub fn mirror_wake_word(&self, word: Option<String>) {
        let mut s = lock(&self.shared);
        if s.wake_word != word {
            s.wake_word = word;
            s.bump_mirror();
        }
    }

    /// The merged "was running" list for mirroring Mayas; it goes out with
    /// the board on the next tick when it changed.
    pub fn mirror_remembered(&self, rows: Vec<RememberedRow>) {
        let mut s = lock(&self.shared);
        match &s.mirror {
            Some(b) if b.remembered == rows => return,
            None if rows.is_empty() => return,
            _ => {}
        }
        s.mirror_serial += 1;
        let cards = s.mirror.as_ref().map(|b| b.cards.clone()).unwrap_or_default();
        s.mirror = Some(MirrorBoard { serial: s.mirror_serial, cards, remembered: rows });
    }

    /// Forgets `keys` from the list the assistant shown as `machine` last
    /// sent, so a Dismiss clears the banner even for one that is away. It
    /// sends its own list again when it reconnects. Whether that assistant
    /// is connected now, so a `Forget` can follow.
    pub fn drop_remembered(&self, machine: &str, keys: &[Key]) -> bool {
        let mut s = lock(&self.shared);
        let Some(id) = s.id_for(machine) else { return false };
        if let Some(list) = s.by_id.get_mut(&id).and_then(|b| b.remembered.as_mut()) {
            list.retain(|e| !keys.contains(&e.key()));
        }
        s.sync_boards();
        s.conns.contains_key(&id)
    }

    /// Lets the Maya `id` see and control every session, or stops it. Saved
    /// first; if that fails nothing changes. Off tells a connected Maya at
    /// once; on sends it the board again.
    pub fn set_mirror(&self, id: &str, on: bool) -> Result<(), String> {
        let (label, status) = {
            let mut s = lock(&self.shared);
            let mut after = s.stored();
            let entry = after.members.iter_mut().find(|p| p.id == id).ok_or("That Maya is no longer paired.")?;
            entry.mirror = on;
            self.ctx.notify.paired_list_changed(&after)?;
            s.set_group(after);
            if on {
                s.bump_mirror();
            } else if let Some(c) = s.conns.get(id) {
                let _ = c.tx.send(Down::Mirror { allowed: false, cards: vec![], machines: vec![], remembered: vec![], wake_word: None });
            }
            (s.label(id), s.status(now_ms()))
        };
        log::line("network", format!("{label}: {}", if on { "may see and control every session" } else { "no longer sees the sessions" }));
        self.ctx.notify.status_changed(status);
        // The app refreshes and mirrors the board (it may hold none yet).
        if on {
            self.ctx.notify.board_changed();
        }
        Ok(())
    }

    /// Stops accepting and closes every connection within a tick; does not wait.
    pub fn stop(&self) {
        if !self.stop.swap(true, Ordering::SeqCst) {
            log::line("network", "server stopped");
        }
    }
}

/// What assistants see as the main's name in `welcome`: the configured
/// name, or this computer's hostname when it is blank.
pub fn main_name_of(c: &NetworkConfig) -> String {
    let n = c.name.trim();
    if n.is_empty() { super::local_hostname() } else { n.to_string() }
}

/// Binds `port` on every interface (0 picks a free one) and starts accepting.
/// `config_view` supplies the group (members, tombstones, version) at start;
/// from then on the server's own group is the truth and `Notify` reports
/// changes to it.
pub fn start_with(notify: Arc<dyn Notify>, config_view: Arc<Mutex<NetworkConfig>>, port: u16, identity: Arc<Keypair>) -> Result<ServerHandle, String> {
    start(notify, config_view, port, identity, None)
}

/// Where the main is now: what a redirect sends in `Move`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveTarget {
    pub host: String,
    pub port: u16,
    pub key: String,
}

/// A redirect's notifier: it saves nothing and has no page to tell.
struct Quiet;

impl Notify for Quiet {
    fn board_changed(&self) {}
    fn board_seeded(&self, _: &[Card]) {}
    fn status_changed(&self, _: NetworkStatus) {}
    fn paired(&self, _: &PairedAssistant, _: &GroupCopy) -> Result<(), String> {
        Ok(())
    }
    fn paired_list_changed(&self, _: &GroupCopy) -> Result<(), String> {
        Ok(())
    }
}

/// The old main's redirect listener, on the port it listened on as main:
/// a live member of the group that comes back gets the group and a `Move`
/// to `to`, then the connection ends. It pairs nobody, refuses unknown and
/// removed keys as a main does, merges nothing and keeps no boards.
pub fn start_redirect(config_view: Arc<Mutex<NetworkConfig>>, port: u16, identity: Arc<Keypair>, to: MoveTarget) -> Result<ServerHandle, String> {
    start(Arc::new(Quiet), config_view, port, identity, Some(to))
}

fn start(notify: Arc<dyn Notify>, config_view: Arc<Mutex<NetworkConfig>>, port: u16, identity: Arc<Keypair>, redirect: Option<MoveTarget>) -> Result<ServerHandle, String> {
    let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| format!("Could not listen on port {port}: {e}. Choose another port."))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let (group, own, main_name) = {
        let c = lock(&config_view);
        (group::of_config(&c), group::me(&c, &identity.public_b64()), main_name_of(&c))
    };
    let what = match &redirect {
        Some(to) => format!("redirecting on port {port} to {}:{}", to.host, to.port),
        None => format!("listening on port {port}"),
    };
    let terms = notify.live_terms();
    let redirect_only = redirect.is_some();
    let mut server = Server::new(group, own, main_name.clone());
    server.terminals = terms.is_some();
    server.redirect = redirect;
    let shared = Arc::new(Mutex::new(server));
    let stop = Arc::new(AtomicBool::new(false));
    let ctx = Arc::new(Ctx { shared: shared.clone(), notify, stop: stop.clone(), main_name, identity, live: AtomicUsize::new(0), pre_auth: Mutex::new(HandshakeSlots::default()), terms, relay_silence_ms: AtomicU64::new(RELAY_SILENCE.as_millis() as u64), relay_retry: AtomicBool::new(false) });
    let c = ctx.clone();
    std::thread::Builder::new().name("net-accept".into()).spawn(move || accept_loop(listener, c)).map_err(|e| e.to_string())?;
    // A redirect is no longer the main: it holds no control socket.
    if !redirect_only {
        let c = ctx.clone();
        if let Err(e) = std::thread::Builder::new().name("net-relay".into()).spawn(move || relay_host(c)) {
            stop.store(true, Ordering::SeqCst);
            return Err(e.to_string());
        }
    }
    log::line("network", what);
    Ok(ServerHandle { shared, stop, port, ctx })
}

/// `ServerHandle::remove_member`, also run for a member's `RemoveMember`.
fn remove_member(ctx: &Ctx, key: &str) -> Result<(), String> {
    let (label, status) = {
        let mut s = lock(&ctx.shared);
        if key == s.own.key {
            return Err(MAIN_NOT_REMOVABLE.into());
        }
        // The group already went to the new main, or a new server may be
        // running: a removal now would not reach it.
        if s.handover {
            return Err(HANDOVER_RUNNING.into());
        }
        if ctx.stopped() {
            return Err(MAIN_STOPPING.into());
        }
        let Some(id) = s.paired.iter().find(|p| p.key == key).map(|p| p.id.clone()) else {
            // Already gone.
            return Ok(());
        };
        let label = s.label(&id);
        let mut after = s.stored();
        group::remove(&mut after, key);
        ctx.notify.paired_list_changed(&after)?;
        s.set_group(after);
        s.forget_removed(&id);
        s.sync_boards();
        s.send_group_to_all();
        (label, s.status(now_ms()))
    };
    log::line("network", format!("{label}: removed"));
    ctx.notify.status_changed(status);
    ctx.notify.board_changed();
    Ok(())
}

/// Takes the removals of a member's copy of the group (`group::merge_copy`:
/// never an addition), with the server's lock held. When the group changed
/// it is saved, the removed members' connections end and every member gets
/// it. A copy that cannot be saved changes nothing. Whether it changed.
fn take_removals(ctx: &Ctx, s: &mut Server, theirs: &GroupCopy) -> bool {
    // A stopped server's group is no longer the truth.
    if ctx.stopped() {
        return false;
    }
    let mut after = s.stored();
    if !group::merge_copy(&mut after, theirs) {
        return false;
    }
    if let Err(e) = ctx.notify.paired_list_changed(&after) {
        log::line("network", format!("could not save the removals a member's group carried: {e}"));
        return false;
    }
    let gone: Vec<(String, String)> = s.paired.iter().filter(|p| !after.members.iter().any(|m| m.key == p.key)).map(|p| (p.id.clone(), s.label(&p.id))).collect();
    s.set_group(after);
    for (id, label) in &gone {
        s.forget_removed(id);
        log::line("network", format!("{label}: removed by the group a member carried"));
    }
    s.sync_boards();
    s.send_group_to_all();
    true
}

/// How long the relay has to let one of this main's sockets in.
const RELAY_DEADLINE: Duration = Duration::from_secs(10);
/// A relay that says nothing this long is gone: three of its 30 s pings
/// missed. The control socket is given up and opened again.
const RELAY_SILENCE: Duration = Duration::from_secs(90);
/// How long a connection through a relay the group has left is given to
/// take its `bye` before its socket is shut down under it.
const RELAY_LEFT_GRACE: Duration = Duration::from_secs(1);
/// How often the main pings the relay on its control socket. After a sleep
/// the clock behind `RELAY_SILENCE` has not moved, so the main's own ping
/// is what finds a socket the relay dropped meanwhile: the write fails and
/// the socket is opened again.
const RELAY_PING_EVERY: Duration = Duration::from_secs(30);

/// The main's side of the group's relay, on its own thread until the server
/// stops: while the group has a relay it holds a control socket there,
/// pushes the group when its own is newer, and opens a data socket for
/// every device the relay puts through. It reconnects with the client's
/// backoff and reports every change of state (`Notify::relay_status`).
/// It never holds the server's mutex during socket I/O.
fn relay_host(ctx: Arc<Ctx>) {
    let mut attempt = 0u32;
    while !ctx.stopped() {
        let current = {
            let s = lock(&ctx.shared);
            s.relay.clone().map(|info| (info, s.relay_gen))
        };
        let Some((info, gen)) = current else {
            report_relay(&ctx, None);
            attempt = 0;
            std::thread::sleep(TICK);
            continue;
        };
        // The first try at this relay says so; a retry keeps the last failure shown.
        let fresh = lock(&ctx.shared).relay_status.as_ref().is_none_or(|r| (&r.address, &r.account) != (&info.address, &info.account));
        if fresh {
            attempt = 0;
            report_relay(&ctx, Some(relay_status(&info, RelayState::Connecting, None)));
        }
        // A retry asked for before this try is answered by it.
        ctx.relay_retry.store(false, Ordering::SeqCst);
        let Err(e) = control_socket(&ctx, &info, gen, &mut attempt) else { continue };
        if ctx.stopped() {
            break;
        }
        // "Not the main" stays retryable: right after Make main the new main
        // may ask before the old main's hand-over reaches the relay.
        let state = if e == relay_link::NOT_IN_RELAY_GROUP || e == relay_link::LOGIN_REFUSED { RelayState::LoginInvalid } else { RelayState::Unreachable };
        report_relay(&ctx, Some(relay_status(&info, state, Some(e.clone()))));
        let wait = super::client::backoff_ms(attempt);
        attempt = attempt.saturating_add(1);
        log::line("network", format!("relay {}: {e} Retrying in {} s.", info.address, wait / 1_000));
        let end = Instant::now() + Duration::from_millis(wait);
        while Instant::now() < end && !ctx.stopped() && lock(&ctx.shared).relay.as_ref() == Some(&info) && !ctx.relay_retry.load(Ordering::SeqCst) {
            std::thread::sleep(TICK);
        }
        if ctx.relay_retry.load(Ordering::SeqCst) {
            attempt = 0;
        }
    }
}

fn relay_status(info: &RelayInfo, state: RelayState, error: Option<String>) -> RelayStatus {
    RelayStatus { address: info.address.clone(), account: info.account.clone(), state, error }
}

/// Records how the link to the relay stands and, when that changed, tells the app.
fn report_relay(ctx: &Ctx, status: Option<RelayStatus>) {
    let changed = {
        let mut s = lock(&ctx.shared);
        let changed = s.relay_status != status;
        s.relay_status = status.clone();
        changed
    };
    if !changed || ctx.stopped() {
        return;
    }
    if let Some(status) = status {
        ctx.notify.relay_status(status);
    }
    ctx.announce();
}

/// One control socket to `info`'s relay, the group's relay at `gen`: `Ok`
/// once the server stops or the group's relay changes, else why it failed
/// or ended.
fn control_socket(ctx: &Arc<Ctx>, info: &RelayInfo, gen: u64, attempt: &mut u32) -> Result<(), String> {
    let deadline = Instant::now() + RELAY_DEADLINE;
    let version = lock(&ctx.shared).version;
    let mut ws = relay_link::open(&info.address, deadline, &ctx.stop)?;
    let out = watch_control(ctx, info, gen, &mut ws, version, deadline, attempt);
    relay_link::close(&mut ws);
    out
}

/// `hold_control` on `ws`, ended even while the relay keeps a read busy
/// (a frame sent a few bytes at a time): the TCP connection is shut down
/// once the server stops, the group's relay changes, a join asks for a new
/// control socket, the relay has not let the main in by `deadline`, or it
/// has sent no whole frame for the silence limit since.
#[allow(clippy::too_many_arguments)]
fn watch_control(ctx: &Arc<Ctx>, info: &RelayInfo, gen: u64, ws: &mut Ws, version: u64, deadline: Instant, attempt: &mut u32) -> Result<(), String> {
    let heard = Mutex::new(None);
    let cancel = || moved_on(ctx, info, gen) || silent(ctx, &heard, deadline);
    let tcp = super::tcp_clone(ws);
    super::watched(tcp, None, &cancel, || hold_control(ctx, info, gen, ws, version, deadline, attempt, &heard))
}

/// The control socket to `info`'s relay at `gen` is no longer wanted: the
/// server stops, the group's relay changed, or a join asks for a new one.
fn moved_on(ctx: &Ctx, info: &RelayInfo, gen: u64) -> bool {
    if ctx.stopped() || ctx.relay_retry.load(Ordering::SeqCst) {
        return true;
    }
    let s = lock(&ctx.shared);
    s.relay.as_ref() != Some(info) || s.relay_gen != gen
}

/// The relay is too late: not yet reachable by `deadline`, or reachable
/// and without a whole frame since `heard` for the silence limit.
fn silent(ctx: &Ctx, heard: &Mutex<Option<Instant>>, deadline: Instant) -> bool {
    let limit = match *lock(heard) {
        Some(at) => at + Duration::from_millis(ctx.relay_silence_ms.load(Ordering::SeqCst)),
        None => deadline,
    };
    Instant::now() > limit
}

fn send_relay(ws: &mut Ws, msg: &RelayMsg, info: &RelayInfo) -> Result<(), String> {
    ws.send(Message::text(super::relay_proto::encode(msg))).map_err(|_| format!("Lost the connection to {}.", info.address))
}

/// The control socket once open: `hello`, `reachable`, then a read each
/// tick until it ends. Only the relay's yes to `reachable` counts as
/// connected and starts the backoff over: a refusal ends it before. The group goes to the relay once on every new
/// control socket, then whenever this main's version differs from the one
/// last sent, newer or not: the relay may have moved past it, or to the
/// same version with other members, by taking a member's removals, and a
/// member this main adds must still get in. A relay silent for
/// `RELAY_SILENCE` (half-open, or gone without a word) ends it, and so does
/// a WebSocket ping, sent every `RELAY_PING_EVERY`, that cannot be written.
/// `heard` is when the relay's last whole frame came, for `watch_control`.
#[allow(clippy::too_many_arguments)]
fn hold_control(ctx: &Arc<Ctx>, info: &RelayInfo, gen: u64, ws: &mut Ws, version: u64, deadline: Instant, attempt: &mut u32, heard: &Mutex<Option<Instant>>) -> Result<(), String> {
    // The watchdog shut the socket down because it is no longer wanted: no failure.
    let wanted = |e: String| if moved_on(ctx, info, gen) { Ok(()) } else { Err(e) };
    if let Err(e) = relay_link::hello(ws, info, &ctx.identity, version, deadline, &ctx.stop) {
        return wanted(e);
    }
    // No version yet: the first tick sends the group whatever the relay holds.
    let mut sent = None;
    if let Err(e) = relay_link::reachable(ws, info, deadline, &ctx.stop) {
        return wanted(e);
    }
    *lock(heard) = Some(Instant::now());
    *attempt = 0;
    log::line("network", format!("reachable through the relay at {}", info.address));
    report_relay(ctx, Some(relay_status(info, RelayState::Connected, None)));
    let lost = || format!("Lost the connection to {}.", info.address);
    let mut pinged = Instant::now();
    loop {
        if ctx.stopped() {
            return Ok(());
        }
        // Joined again: the relay took the copy the join sent, which may be
        // older than this main's. A new control socket sends the current one.
        if ctx.relay_retry.load(Ordering::SeqCst) {
            log::line("network", format!("relay {}: joined again; opening a new control socket", info.address));
            return Ok(());
        }
        if pinged.elapsed() >= RELAY_PING_EVERY {
            pinged = Instant::now();
            if ws.send(Message::Ping(Default::default())).is_err() {
                return wanted(lost());
            }
        }
        let changed = {
            let s = lock(&ctx.shared);
            if s.relay.as_ref() != Some(info) || s.relay_gen != gen {
                return Ok(());
            }
            (sent != Some(s.version)).then(|| s.wire())
        };
        if let Some(copy) = changed {
            sent = Some(copy.version);
            if let Err(e) = send_relay(ws, &RelayMsg::Group { copy }, info) {
                return wanted(e);
            }
        }
        let got = ws.read();
        if !matches!(&got, Err(e) if secure::is_timeout(e)) {
            *lock(heard) = Some(Instant::now());
        }
        match got {
            Ok(Message::Text(t)) => match decode_relay(&t) {
                Ok(RelayMsg::Ping) => send_relay(ws, &RelayMsg::Ping, info).or_else(wanted)?,
                Ok(RelayMsg::Incoming { id, key }) => incoming(ctx, info, gen, id, key),
                Ok(RelayMsg::Refused { reason }) => return Err(relay_link::refusal_message(&reason)),
                Ok(_) => {}
                Err(Decoded::OtherVersion(v)) => return Err(relay_link::version_message(v)),
                Err(Decoded::Malformed) => log::line("network", format!("relay {}: ignored a message", info.address)),
            },
            Ok(Message::Close(_)) => return Err(lost()),
            Ok(_) => {}
            Err(e) if secure::is_timeout(&e) => {
                if silent(ctx, heard, deadline) {
                    log::line("network", format!("relay {}: silent, giving up the control socket", info.address));
                    return Err(lost());
                }
            }
            Err(_) if silent(ctx, heard, deadline) => {
                log::line("network", format!("relay {}: no whole message within the silence limit, giving up the control socket", info.address));
                return Err(lost());
            }
            Err(_) => return wanted(lost()),
        }
    }
}

/// The relay's `incoming` from the device with `key`: a data socket on a
/// thread of its own, counted and capped as a LAN connection is, per key.
/// `gen` is the group's relay the control socket was opened for.
fn incoming(ctx: &Arc<Ctx>, info: &RelayInfo, gen: u64, id: String, key: String) {
    let source = Source::Relayed(key);
    let who = source.who();
    if ctx.live.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
        log::line("network", format!("{who}: refused, too many connections"));
        return;
    }
    if let Err(why) = lock(&ctx.pre_auth).take(&source) {
        log::line("network", format!("{who}: refused, {why}"));
        return;
    }
    ctx.live.fetch_add(1, Ordering::SeqCst);
    let (c, info, s) = (ctx.clone(), info.clone(), source.clone());
    let spawned = std::thread::Builder::new().name("net-relayed".into()).spawn(move || {
        data_socket(&c, &info, gen, &id, s);
        c.live.fetch_sub(1, Ordering::SeqCst);
    });
    if let Err(e) = spawned {
        ctx.live.fetch_sub(1, Ordering::SeqCst);
        lock(&ctx.pre_auth).release(&source);
        log::line("network", format!("{who}: no thread for the connection: {e}"));
    }
}

/// Opens the data socket for incoming `id` and serves the device on it.
/// `source`'s handshake slot is taken; it is freed however this ends.
fn data_socket(ctx: &Ctx, info: &RelayInfo, gen: u64, id: &str, source: Source) {
    let pre_auth = PreAuth(ctx, source);
    let deadline = Instant::now() + PRE_AUTH_DEADLINE;
    let version = lock(&ctx.shared).version;
    match relay_link::accept(info, &ctx.identity, id, version, deadline, &ctx.stop) {
        Ok(ws) => serve_relayed(ctx, ws, pre_auth, deadline, gen),
        Err(e) => log::line("network", format!("{}: no data socket from the relay: {e}", pre_auth.1.who())),
    }
}

/// A device's connection the relay put through: from here on exactly as
/// a LAN connection after its upgrade, capped per key and never pairing,
/// and let in only while the group's relay is still the one at `gen`.
fn serve_relayed(ctx: &Ctx, ws: Ws, pre_auth: PreAuth, deadline: Instant, gen: u64) {
    // A stop ends it even while the relay keeps a read busy, and so does
    // leaving the relay (Stop, or a switch to another), once the `bye`
    // that says so has had `RELAY_LEFT_GRACE` to go out.
    let left = std::sync::OnceLock::new();
    let cancel = || ctx.stopped() || (lock(&ctx.shared).relay_gen != gen && left.get_or_init(Instant::now).elapsed() >= RELAY_LEFT_GRACE);
    let tcp = super::tcp_clone(&ws);
    super::watched(tcp, None, &cancel, || serve_ws(ctx, ws, pre_auth, deadline, Some(gen)));
}

fn accept_loop(listener: TcpListener, ctx: Arc<Ctx>) {
    while !ctx.stopped() {
        match listener.accept() {
            Ok((stream, addr)) => {
                if ctx.live.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                    log::line("network", format!("{addr}: refused, too many connections"));
                    continue;
                }
                // Refused before the WebSocket upgrade: dropping the stream closes it.
                if let Err(why) = lock(&ctx.pre_auth).take(&Source::Address(addr.ip())) {
                    log::line("network", format!("{addr}: refused, {why}"));
                    continue;
                }
                ctx.live.fetch_add(1, Ordering::SeqCst);
                let c = ctx.clone();
                let spawned = std::thread::Builder::new().name("net-conn".into()).spawn(move || {
                    serve(&c, stream, addr);
                    c.live.fetch_sub(1, Ordering::SeqCst);
                });
                if let Err(e) = spawned {
                    ctx.live.fetch_sub(1, Ordering::SeqCst);
                    lock(&ctx.pre_auth).release(&Source::Address(addr.ip()));
                    log::line("network", format!("{addr}: no thread for the connection: {e}"));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(TICK),
            Err(e) => {
                log::line("network", format!("accept failed: {e}"));
                std::thread::sleep(TICK);
            }
        }
    }
}

type Ws = WebSocket<Stream>;
type Chan = Channel<Stream>;

/// A connection that got through its handshake and `hello`.
struct Link {
    id: String,
    serial: u64,
    label: String,
    rx: Receiver<Down>,
    /// No board has arrived on this connection yet.
    first_board: std::cell::Cell<bool>,
    /// Its `hello` asked for the main's board.
    wants_mirror: bool,
    /// The serial of the last mirror sent on this connection, and when.
    mirror_sent: std::cell::Cell<u64>,
    mirror_at: std::cell::Cell<Option<Instant>>,
    /// The live terminals this connection's Maya views, by the `sub` it chose.
    /// Frames go out only for a sub held here.
    terms: std::cell::RefCell<HashMap<u64, LinkTerm>>,
    /// The terminals this main hosts, to detach the views it held.
    host: Option<Arc<dyn LiveTerms>>,
    /// Its `hello` said it streams live terminals (`CAP_TERMINAL`), so the
    /// main may relay them.
    streams: bool,
    /// The server, to end the relays it held.
    shared: Arc<Mutex<Server>>,
    /// The last relay this connection's frames came for after it ended, so
    /// the log says so once.
    dropped: std::cell::Cell<u64>,
}

/// A live terminal a mirroring Maya views through this connection.
#[derive(Clone, Copy, Debug)]
enum LinkTerm {
    /// One of this main's own terminals.
    Local(TermView),
    /// An assistant's terminal, relayed under the main's own sub to it.
    Relayed(u64),
}

impl Link {
    /// Forgets `sub`, detaching its view or ending its relay; true when it was held.
    /// Never called with the server's mutex held.
    fn end_term(&self, sub: u64) -> bool {
        let Some(term) = self.terms.borrow_mut().remove(&sub) else { return false };
        match (term, &self.host) {
            (LinkTerm::Local(view), Some(host)) => host.detach(&view),
            // Unless it already ended (its last frame, or the assistant left).
            (LinkTerm::Relayed(rid), _) => {
                lock(&self.shared).end_relay(rid);
            }
            (LinkTerm::Local(_), None) => {}
        }
        log::line("network", format!("{}: terminal {sub} detached", self.label));
        true
    }

    /// Whether the main relays a terminal this connection's assistant streams.
    fn relaying(&self) -> bool {
        self.streams && lock(&self.shared).relays.values().any(|r| r.assistant_serial == self.serial)
    }

    /// Forgets every sub, detaching their views.
    fn end_terms(&self) {
        let subs: Vec<u64> = self.terms.borrow().keys().copied().collect();
        for sub in subs {
            self.end_term(sub);
        }
    }
}

/// However the connection ends, the views it held are detached and its
/// relays ended; never with the server's mutex held, as `LiveTerms` takes
/// the app's `store` and a relay takes the mutex.
impl Drop for Link {
    fn drop(&mut self) {
        self.end_terms();
    }
}

/// Counts a connection as pre-auth until dropped (`welcome` sent, or it failed).
struct PreAuth<'a>(&'a Ctx, Source);

impl Drop for PreAuth<'_> {
    fn drop(&mut self) {
        lock(&self.0.pre_auth).release(&self.1);
    }
}

/// One try at the open code for a pairing that is starting from `ip`, or
/// the reason to refuse it.
fn take_try(ctx: &Ctx, ip: &str) -> Result<String, String> {
    let mut s = lock(&ctx.shared);
    let now = now_ms();
    if s.attempts.locked(ip, now) {
        return Err("too many attempts".into());
    }
    s.pairing.as_mut().and_then(|w| w.take_try(now).then(|| w.code.clone())).ok_or_else(|| secure::WRONG_CODE_REASON.into())
}

/// A pairing that took a try did not reach `welcome`: the address counts a
/// failure, and the code goes once its tries are gone. A code another
/// pairing already used is left alone.
fn pairing_failed(ctx: &Ctx, ip: &str) {
    {
        let mut s = lock(&ctx.shared);
        let Some(tries_left) = s.pairing.as_ref().map(|w| w.tries_left) else { return };
        s.attempts.failed(ip, now_ms());
        if tries_left == 0 {
            s.pairing = None;
            s.code_used_up = true;
            log::line("network", "pairing code used up after 3 wrong tries");
        }
    }
    ctx.announce();
}

fn serve(ctx: &Ctx, stream: TcpStream, addr: SocketAddr) {
    let pre_auth = PreAuth(ctx, Source::Address(addr.ip()));
    let deadline = Instant::now() + PRE_AUTH_DEADLINE;
    // Read once `upgrade` makes the socket blocking again.
    let _ = stream.set_read_timeout(Some(TICK));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_nodelay(true);
    let ws = match upgrade(ctx, stream, deadline) {
        Ok(ws) => ws,
        Err(e) => {
            log::line("network", format!("{addr}: no WebSocket handshake: {e}"));
            return;
        }
    };
    serve_ws(ctx, ws, pre_auth, deadline, None);
}

/// A connection after its WebSocket upgrade, from the LAN (`serve`) or
/// through the relay (`serve_relayed`), as `pre_auth` says: the handshake,
/// `hello`, then its frames until it ends.
fn serve_ws(ctx: &Ctx, mut ws: Ws, pre_auth: PreAuth, deadline: Instant, relay_gen: Option<u64>) {
    let source = pre_auth.1.clone();
    let ip = source.who();
    let mut took_try = false;
    let shook = secure::accept(&mut ws, &ctx.identity, deadline, &|| ctx.stopped(), &mut || {
        // Through the relay a pairing is refused, and takes no try.
        if matches!(source, Source::Relayed(_)) {
            return Err(secure::WRONG_CODE_REASON.into());
        }
        let code = take_try(ctx, &ip);
        took_try = code.is_ok();
        code
    });
    let (noise, accepted) = match shook {
        Ok(done) => done,
        Err(f) => {
            if f == Fail::OldPeer {
                // A protocol 1 Maya reads this as "runs a different version".
                let _ = ws.send(Message::text(encode(&Down::Bye { reason: "protocol".into() })));
            }
            if took_try {
                pairing_failed(ctx, &ip);
            }
            log::line("network", format!("{ip}: handshake failed: {f:?}"));
            drop(pre_auth);
            finish_ws(&mut ws);
            return;
        }
    };
    let mut ch = Channel::new(ws, noise);
    let admitted = admit(ctx, &mut ch, &source, relay_gen, &accepted, deadline);
    if admitted.is_none() && took_try {
        pairing_failed(ctx, &ip);
    }
    drop(pre_auth);
    let Some(link) = admitted else {
        finish_ws(&mut ch.ws);
        return;
    };
    let reason = pump(ctx, &mut ch, &link);
    // Forgotten before the close completes: an assistant that waits for its
    // close to be answered (a client stopped for "Pair again") finds the
    // main already counting it as gone.
    leave(ctx, &link, &reason);
    // Its views are detached now, not a second later once the close is done.
    drop(link);
    finish_ws(&mut ch.ws);
}

/// The WebSocket upgrade, on a non-blocking socket: tungstenite resumes it
/// only after WouldBlock, and a read timeout is TimedOut on Windows, which
/// would end an upgrade whose request is a read tick late.
fn upgrade(ctx: &Ctx, stream: TcpStream, deadline: Instant) -> Result<Ws, String> {
    stream.set_nonblocking(true).map_err(|e| e.to_string())?;
    let config = WebSocketConfig::default().max_message_size(Some(PRE_AUTH_FRAME)).max_frame_size(Some(PRE_AUTH_FRAME));
    let mut attempt = tungstenite::accept_with_config(Stream::Plain(stream), Some(config));
    loop {
        match attempt {
            Ok(ws) => {
                if let Some(t) = tcp_of(ws.get_ref()) {
                    t.set_nonblocking(false).map_err(|e| e.to_string())?;
                }
                return Ok(ws);
            }
            Err(HandshakeError::Interrupted(mid)) => {
                if ctx.stopped() || Instant::now() > deadline {
                    return Err("timed out".into());
                }
                std::thread::sleep(secure::HANDSHAKE_POLL);
                attempt = mid.handshake();
            }
            Err(HandshakeError::Failure(e)) => return Err(e.to_string()),
        }
    }
}

fn send_down(ch: &mut Chan, down: &Down) -> Result<(), String> {
    ch.send(&encode(down)).map_err(|e| format!("write failed: {e}"))
}

fn bye(ch: &mut Chan, reason: &str) {
    let _ = send_down(ch, &Down::Bye { reason: reason.into() });
}

/// Closes the WebSocket and waits up to a second for the peer to agree, so
/// a `bye` just sent is read before the socket goes.
fn finish_ws(ws: &mut Ws) {
    let _ = ws.close(None);
    let end = Instant::now() + Duration::from_secs(1);
    while Instant::now() < end {
        match ws.read() {
            Ok(_) => {}
            Err(e) if secure::is_timeout(&e) => {}
            Err(_) => break,
        }
    }
}

/// The next message that parses, by `deadline`; garbage is logged and skipped.
fn read_up(ctx: &Ctx, ch: &mut Chan, who: &str, deadline: Instant) -> Result<Up, String> {
    loop {
        if ctx.stopped() {
            return Err("the main stopped".into());
        }
        // Checked on every frame, not only on a quiet read, so pings cannot hold it open.
        if Instant::now() > deadline {
            return Err("no answer within 10 s of connecting".into());
        }
        match ch.read() {
            Ok(Got::Text(t)) => match decode_up(&t) {
                Ok(up) => return Ok(up),
                Err(e) => log::line("network", format!("{who}: ignored a message: {e}")),
            },
            Ok(Got::Closed) => return Err("closed".into()),
            Ok(Got::Control | Got::Idle) => {}
            Err(ChannelError::Forged) => {
                log::line("network", format!("{who}: {}", secure::FORGED));
                return Err(secure::FORGED.into());
            }
            Err(ChannelError::Io(e)) => return Err(e),
        }
    }
}

/// Names from the peer, trimmed of control characters and kept short.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(64).collect()
}

fn admit(ctx: &Ctx, ch: &mut Chan, source: &Source, relay_gen: Option<u64>, accepted: &secure::Accepted, deadline: Instant) -> Option<Link> {
    let ip = source.who();
    let hello = match read_up(ctx, ch, &ip, deadline) {
        Ok(up) => up,
        Err(e) => {
            log::line("network", format!("{ip}: no hello: {e}"));
            return None;
        }
    };
    let Up::Hello { protocol, app, name, hostname, platform, caps, brain_dormant_since, terminals, group: copy } = hello else {
        log::line("network", format!("{ip}: first message was not a hello"));
        bye(ch, "protocol");
        return None;
    };
    if protocol != PROTOCOL {
        log::line("network", format!("{ip}: protocol {protocol}, expected {PROTOCOL}"));
        bye(ch, "protocol");
        return None;
    }
    let (hostname, platform, app) = (clean(&hostname), clean(&platform), clean(&app));
    if app != env!("CARGO_PKG_VERSION") {
        log::line("network", format!("{ip}: runs Maya {app}; this Mac runs {}", env!("CARGO_PKG_VERSION")));
    }
    let name = Some(clean(&name)).filter(|n| !n.is_empty()).or_else(|| Some(hostname.clone()).filter(|h| !h.is_empty())).unwrap_or_else(|| "assistant".into());
    let wants_mirror = caps.iter().any(|c| c == CAP_MIRROR);
    let wants_work = caps.iter().any(|c| c == CAP_WORK);
    let wants_routines = caps.iter().any(|c| c == CAP_ROUTINES);
    let streams = caps.iter().any(|c| c == CAP_TERMINAL);
    let key = encode_key(&accepted.key);
    let (id, pairing) = if accepted.paired {
        // A redirect opens no pairing window, and a relayed connection
        // gets no code, so no pairing gets this far.
        if lock(&ctx.shared).redirect.is_some() || matches!(source, Source::Relayed(_)) {
            bye(ch, secure::WRONG_CODE_REASON);
            return None;
        }
        let p = pair(ctx, ch, &key, &ip, &name, &hostname, &platform, wants_mirror)?;
        (p.entry.id.clone(), Some(p))
    } else {
        // Only a live member's copy is read, and only for its removals,
        // which may include the member itself. A redirect reads none: the
        // group is no longer its to change.
        let (known, merged, redirect) = {
            let mut s = lock(&ctx.shared);
            let redirect = s.redirect.clone().map(|to| (to, s.wire()));
            match s.paired.iter().find(|p| p.key == key).map(|p| p.id.clone()) {
                Some(id) if redirect.is_some() => (Some(id), false, redirect),
                Some(id) => {
                    let merged = copy.as_ref().is_some_and(|theirs| take_removals(ctx, &mut s, theirs));
                    (s.paired.iter().any(|p| p.key == key).then_some(id), merged, None)
                }
                None => (None, false, None),
            }
        };
        if merged {
            ctx.announce();
            ctx.notify.board_changed();
        }
        let Some(id) = known else {
            // A key this main does not know: removed, or paired with another main.
            log::line("network", format!("{name}: unknown key; told it was removed"));
            bye(ch, "removed");
            return None;
        };
        if let Some((to, wire)) = redirect {
            send_to_new_main(ctx, ch, &name, wire, to);
            return None;
        }
        (id, None)
    };
    let (tx, rx) = channel();
    // `Err(None)`: no longer paired; `Err(Some(e))`: a fresh pairing that
    // could not be saved, or `RELAY_LEFT` for a socket through a relay the
    // group no longer uses (checked under the lock that registers it).
    let registered: Result<Registered, Option<String>> = {
        let mut s = lock(&ctx.shared);
        // Registered or refused below: either way no longer in flight.
        s.pairings_in_flight.remove(&id);
        if relay_gen.is_some_and(|g| g != s.relay_gen) {
            Err(Some(RELAY_LEFT.into()))
        } else if s.is_paired(&id) {
            // The entry follows the machine: its address, and the names it just gave.
            let now = now_ms();
            s.refresh_entry(&id, source.address().as_deref(), &name, &hostname, &platform, now);
            // Saved here, under the lock, before `welcome`: a fresh pairing
            // that cannot be saved is answered with `bye` instead, so neither
            // side keeps it. A refresh that cannot be saved is only logged,
            // and a stopped server's list is no longer the truth.
            let stored = s.stored();
            let saved = match &pairing {
                Some(_) => stored.members.iter().find(|p| p.id == id).map_or(Ok(()), |entry| ctx.notify.paired(entry, &stored)),
                None if !ctx.stopped() => {
                    let _ = ctx.notify.paired_list_changed(&stored);
                    Ok(())
                }
                None => Ok(()),
            };
            match saved {
                Ok(()) => {
                    // The others learn of the pairing; this one gets the
                    // group after `welcome`.
                    if pairing.is_some() {
                        s.send_group_to_all();
                    }
                    let serial = s.next();
                    // The routines of the connection before stay until the new one sends its own.
                    let kept_routines = s.peers.get(&id).and_then(|p| p.routines.clone());
                    s.peers.insert(id.clone(), Peer { app, caps: caps.into_iter().map(|c| clean(&c)).collect(), last_seen: now, unreadable_board: false, brain_dormant_since, terminals, commands: None, routines: kept_routines });
                    // Sent after `welcome`; a change from now on is queued behind it.
                    let work = s.work.clone().filter(|_| wants_work);
                    let routines = s.routines.as_ref().filter(|_| wants_routines).map(|snap| {
                        let mine = for_peer(snap, &s.label(&id));
                        let text: Arc<str> = encode(&mine).into();
                        (mine, text)
                    });
                    // A newer connection replaces an older one; dropping its sender ends it.
                    s.conns.insert(id.clone(), Conn { tx, serial, work_sent: work.as_ref().map(|w| w.1.clone()), routines_sent: routines.as_ref().map(|r| r.1.clone()), relayed: matches!(source, Source::Relayed(_)) });
                    if let Some(b) = s.by_id.get_mut(&id) {
                        b.connected = true;
                    }
                    s.sync_boards();
                    let offer = wants_mirror.then(|| s.may_mirror(&id));
                    Ok(Registered { serial, label: s.label(&id), offer, wire: s.wire(), work: work.map(|w| w.0), routines: routines.map(|r| r.0) })
                }
                Err(e) => Err(Some(e)),
            }
        } else {
            Err(None)
        }
    };
    let Registered { serial, label, offer, wire, work, routines } = match registered {
        Ok(r) => r,
        Err(None) => {
            bye(ch, "removed");
            return None;
        }
        Err(Some(e)) if e == RELAY_LEFT => {
            log::line("network", format!("{name}: refused, {RELAY_LEFT}"));
            bye(ch, RELAY_LEFT);
            return None;
        }
        Err(Some(e)) => {
            if let Some(p) = pairing {
                p.undo(ctx, &format!("could not save it: {e}"), false);
            }
            bye(ch, PAIRING_NOT_SAVED);
            return None;
        }
    };
    let link = Link { id, serial, label, rx, first_board: std::cell::Cell::new(true), wants_mirror, mirror_sent: std::cell::Cell::new(0), mirror_at: std::cell::Cell::new(None), terms: Default::default(), host: ctx.terms.clone(), streams, shared: ctx.shared.clone(), dropped: std::cell::Cell::new(0) };
    // Authenticated: boards and results may now be large. Sealing adds a
    // little to each frame, which `open_frame` caps at `MAX_FRAME`.
    ch.ws.set_config(|c| {
        c.max_message_size = Some(MAX_FRAME + MAX_FRAME / 1024);
        c.max_frame_size = Some(MAX_FRAME + MAX_FRAME / 1024);
    });
    // A newer group queued meanwhile follows from the connection's queue.
    let welcomed = send_down(ch, &Down::Welcome { name: ctx.main_name.clone(), mirror: offer, caps: ctx.notify.main_caps() })
        .and_then(|()| send_down(ch, &Down::Group(wire)))
        .and_then(|()| work.map_or(Ok(()), |w| send_down(ch, &Down::Work(w))))
        .and_then(|()| routines.map_or(Ok(()), |r| send_down(ch, &Down::Routines(r))));
    if let Err(e) = welcomed {
        // Undone first, so the list `leave` saves no longer holds the
        // pairing it takes back.
        if let Some(p) = pairing {
            p.undo(ctx, &e, true);
        }
        leave(ctx, &link, &e);
        return None;
    }
    log::line("network", format!("{}: connected from {ip}", link.label));
    ctx.announce();
    ctx.notify.board_changed();
    Some(link)
}

/// A connection `admit` registered: what it sends after `welcome` with.
struct Registered {
    serial: u64,
    label: String,
    /// The mirror offer, for a Maya that asked to mirror.
    offer: Option<bool>,
    wire: GroupCopy,
    /// The latest My Work, for a Maya with `CAP_WORK`.
    work: Option<WorkSnapshot>,
    /// The latest routines without this Maya's own, for a Maya with `CAP_ROUTINES`.
    routines: Option<RoutinesSnapshot>,
}

/// A redirect's answer to a returning member: `welcome`, the group (which
/// holds the new main, so the member may follow it), then `Move`. The
/// connection ends after it; nothing is registered.
fn send_to_new_main(ctx: &Ctx, ch: &mut Chan, who: &str, wire: GroupCopy, to: MoveTarget) {
    let (host, port) = (to.host.clone(), to.port);
    let sent = send_down(ch, &Down::Welcome { name: ctx.main_name.clone(), mirror: None, caps: vec![] })
        .and_then(|()| send_down(ch, &Down::Group(wire)))
        .and_then(|()| send_down(ch, &Down::Move { host: to.host, port: to.port, key: to.key }));
    match sent {
        Ok(()) => log::line("network", format!("{who}: sent to the new main at {host}:{port}")),
        Err(e) => log::line("network", format!("{who}: could not send it to the new main: {e}")),
    }
}

/// A pairing recorded but not yet saved: it is saved just before `welcome`,
/// and undone if the save fails or `welcome` cannot be sent, so a Maya that
/// was never welcomed leaves no entry behind.
struct NewPairing {
    entry: PairedAssistant,
    previous: Option<PairedAssistant>,
    /// The tombstone with the same key the pairing replaced.
    tomb: Option<PairedAssistant>,
}

impl NewPairing {
    /// `saved`: the pairing reached the disk and the group went out with it.
    /// Otherwise, unless another change saved or sent the group meanwhile
    /// (its version moved past the one `group::add` gave the pairing),
    /// nothing went out: the group goes back to exactly what was saved,
    /// version included, and nothing is sent. When something did go out the
    /// undone group is saved, one version newer, and sent only once saved.
    fn undo(self, ctx: &Ctx, why: &str, saved: bool) {
        log::line("network", format!("{}: pairing not completed ({why}); nothing kept", self.entry.name));
        {
            let mut s = lock(&ctx.shared);
            let went_out = saved || s.version != self.entry.generation;
            s.undo_pairing(&self.entry.id, self.previous, self.tomb);
            if !went_out {
                s.version = s.version.saturating_sub(1);
            } else if !ctx.stopped() {
                s.version = s.version.saturating_add(1);
                match ctx.notify.paired_list_changed(&s.stored()) {
                    Ok(()) => s.send_group_to_all(),
                    Err(e) => {
                        s.version = s.version.saturating_sub(1);
                        log::line("network", format!("could not save the group without the pairing: {e}"));
                    }
                }
            }
        }
        ctx.announce();
    }
}

/// Records the pairing of a Maya that proved the code, unless the code
/// was used in the meantime (one code, one machine).
#[allow(clippy::too_many_arguments)]
fn pair(ctx: &Ctx, ch: &mut Chan, key: &str, ip: &str, name: &str, hostname: &str, platform: &str, mirror: bool) -> Option<NewPairing> {
    let outcome = {
        let mut s = lock(&ctx.shared);
        if s.pairing.is_none() {
            None
        } else {
            let pairing = s.record_pairing(key, ip, name, hostname, platform, mirror);
            s.pairing = None;
            Some(pairing)
        }
    };
    let Some((entry, previous, tomb)) = outcome else {
        log::line("network", format!("{ip}: pairing refused: the code was used meanwhile"));
        bye(ch, secure::WRONG_CODE_REASON);
        return None;
    };
    log::line("network", format!("{name}: {} from {ip}", if previous.is_some() { "paired again (same key)" } else { "paired" }));
    Some(NewPairing { entry, previous, tomb })
}

/// The `bye` of a connection through a relay the group no longer uses.
const RELAY_LEFT: &str = "the group no longer uses that relay";

/// Why a connection ends when the main no longer counts it: a newer
/// connection replaced it, or the assistant was removed (`bye` queued).
const NOT_CURRENT: &str = "replaced by a newer connection";

/// Writes the frames queued for this connection, up to a `bye` or `move`. `Some(why)`
/// when the connection ends: the `bye` went out, a write failed, or the
/// sender is gone (a newer connection replaced this one).
fn send_queued(ch: &mut Chan, link: &Link) -> Option<String> {
    loop {
        match link.rx.try_recv() {
            // A frame of a view since ended (detached, or after its `Error`).
            Ok(Down::TermFrame { sub, .. }) if !link.terms.borrow().contains_key(&sub) => {}
            Ok(down) => {
                // A view's last frame lets it go, so the link's tick can drop
                // back: a relay has ended already; the main's own view is
                // detached (harmless once its terminal ended). Never under
                // the server's mutex.
                if let Down::TermFrame { sub, frame } = &down {
                    if frame.event.ends() {
                        let ended = link.terms.borrow_mut().remove(sub);
                        if let (Some(LinkTerm::Local(view)), Some(host)) = (ended, &link.host) {
                            host.detach(&view);
                        }
                    }
                }
                let why = match &down {
                    Down::Move { .. } => Some("moved".to_string()),
                    Down::Bye { reason } if reason == RELAY_LEFT => Some(RELAY_LEFT.to_string()),
                    Down::Bye { .. } => Some("removed".to_string()),
                    _ => None,
                };
                if let Err(e) = send_down(ch, &down) {
                    return Some(e);
                }
                if why.is_some() {
                    return why;
                }
            }
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => return Some(NOT_CURRENT.into()),
        }
    }
}

/// The mirror this connection is owed, if any: a newer board than the last
/// one sent, no sooner than `MIRROR_GAP` after it, to a Maya allowed it.
fn mirror_due(ctx: &Ctx, link: &Link) -> Option<Down> {
    if !link.wants_mirror || link.mirror_at.get().is_some_and(|t| t.elapsed() < MIRROR_GAP) {
        return None;
    }
    let s = lock(&ctx.shared);
    let board = s.mirror.as_ref().filter(|b| b.serial != link.mirror_sent.get())?;
    if !s.may_mirror(&link.id) {
        return None;
    }
    let cards = board
        .cards
        .iter()
        .filter(|c| c.machine.as_deref() != Some(link.label.as_str()))
        .map(|c| {
            let mut c = c.clone();
            if c.machine.is_none() {
                c.machine = Some(ctx.main_name.clone());
                c.machine_platform = Some(std::env::consts::OS.into());
                c.live = c.native && s.terminals;
            }
            c
        })
        .collect();
    let remembered = board
        .remembered
        .iter()
        .cloned()
        .map(|mut r| {
            r.machine.get_or_insert_with(|| ctx.main_name.clone());
            r
        })
        .collect();
    link.mirror_sent.set(board.serial);
    link.mirror_at.set(Some(Instant::now()));
    Some(Down::Mirror { allowed: true, cards, machines: s.mirror_machines(&ctx.main_name, &link.id), remembered, wake_word: s.wake_word.clone() })
}

/// Runs a registered connection until it closes; returns why.
fn pump(ctx: &Ctx, ch: &mut Chan, link: &Link) -> String {
    let mut deadline = Instant::now() + SILENCE;
    let mut tick = TICK;
    loop {
        if ctx.stopped() {
            return "the main stopped".into();
        }
        // Checked on every turn, so pings cannot keep a silent peer connected.
        if Instant::now() > deadline {
            return "silent for 15 s".into();
        }
        match check_terms(ctx, ch, link) {
            Ok(()) => {}
            // A `bye` queued for a removed Maya still goes out.
            Err(e) if e == NOT_CURRENT => return send_queued(ch, link).unwrap_or(e),
            Err(e) => return e,
        }
        if let Some(why) = send_queued(ch, link) {
            return why;
        }
        if let Some(mirror) = mirror_due(ctx, link) {
            if let Err(e) = send_down(ch, &mirror) {
                return e;
            }
        }
        // A live terminal on the link, viewed or relayed, has its frames go out within `LIVE_TICK`.
        let want = live::tick_for(!link.terms.borrow().is_empty() || link.relaying(), TICK);
        if want != tick && tcp_of(ch.ws.get_ref()).is_some_and(|t| t.set_read_timeout(Some(want)).is_ok()) {
            tick = want;
        }
        match ch.read() {
            Ok(Got::Text(t)) => {
                deadline = Instant::now() + SILENCE;
                match decode_up(&t) {
                    Ok(up) => match handle(ctx, ch, link, up) {
                        Ok(()) => {}
                        // Removed while this frame was in flight: the `bye`
                        // `remove_assistant` queued (under the same lock
                        // `handle` checked) goes out before the close.
                        Err(e) if e == NOT_CURRENT => return send_queued(ch, link).unwrap_or(e),
                        Err(e) => return e,
                    },
                    Err(e) if unreadable_board(&t) => {
                        // Keep the last good board; say why it no longer updates.
                        log::line("network", format!("{}: could not read its board: {e}", link.label));
                        keep_board_fresh(ctx, link);
                        mark_board(ctx, link, true);
                    }
                    Err(e) => log::line("network", format!("{}: ignored a message: {e}", link.label)),
                }
            }
            Ok(Got::Closed) => return "closed by the assistant".into(),
            // Unauthenticated, so never proof the assistant is alive.
            Ok(Got::Control | Got::Idle) => {}
            Err(ChannelError::Forged) => {
                log::line("network", format!("{}: {}", link.label, secure::FORGED));
                return secure::FORGED.into();
            }
            Err(ChannelError::Io(e)) => return e,
        }
    }
}

fn handle(ctx: &Ctx, ch: &mut Chan, link: &Link, up: Up) -> Result<(), String> {
    match up {
        Up::Board { cards, dirs, agents, remembered, custom_agents } => {
            // The first board of a connection is seeded, not announced, only
            // when this run of the main holds no board for the assistant: it
            // just paired, or the main just started. A reconnect's first board
            // is compared with the held one, so what began while it was away
            // is announced. Decided under the lock, seeded outside it (no
            // `Notify` call with `shared` held) and before the board is
            // visible, so no refresh in between announces it. Only this
            // connection's thread inserts this id's board.
            if link.first_board.replace(false) && !lock(&ctx.shared).by_id.contains_key(&link.id) {
                ctx.notify.board_seeded(&cards);
            }
            let current = {
                let mut s = lock(&ctx.shared);
                let current = s.conns.get(&link.id).is_some_and(|c| c.serial == link.serial);
                if current {
                    s.touch(&link.id);
                    // `sync_boards` fills in the label, hostname, platform and address.
                    s.by_id.insert(link.id.clone(), RemoteBoard { machine: String::new(), hostname: String::new(), platform: String::new(), address: String::new(), cards, dirs, agents, remembered, worktrees: false, terminals: false, terminal_choices: None, commands: None, received_at: now_ms(), connected: true, custom_agents, custom_resume: false, images: false, replies: false, routines: None });
                    s.sync_boards();
                }
                current
            };
            if !current {
                return Err(NOT_CURRENT.into());
            }
            mark_board(ctx, link, false);
            ctx.notify.board_changed();
        }
        Up::Result { id, ok, error, data } => {
            let waiter = {
                let mut s = lock(&ctx.shared);
                s.touch(&link.id);
                match s.pending.get(&id) {
                    Some(p) if p.conn == link.serial => s.pending.remove(&id),
                    _ => None,
                }
            };
            match waiter {
                Some(p) => {
                    let _ = p.tx.send(if ok { Ok(data) } else { Err(error.unwrap_or_else(|| "The command failed.".into())) });
                }
                None => log::line("network", format!("{}: result for unknown or expired command {id}", link.label)),
            }
        }
        Up::Ping => {
            lock(&ctx.shared).touch(&link.id);
            send_down(ch, &Down::Pong)?;
        }
        Up::TermAttach { sub, machine, session } => link_attach(ctx, ch, link, sub, machine, &session)?,
        Up::TermInput { sub, data } => link_input(ctx, ch, link, sub, &data)?,
        Up::TermDetach { sub } => {
            lock(&ctx.shared).touch(&link.id);
            link.end_term(sub);
        }
        Up::TermFrame { sub, frame } => relay_frame(ctx, link, sub, frame),
        // Any member may remove one, mirroring or not; answered here, before
        // the mirror gate.
        Up::Request { id, request: Request::RemoveMember { key }, .. } => {
            let current = {
                let mut s = lock(&ctx.shared);
                s.touch(&link.id);
                s.conns.get(&link.id).is_some_and(|c| c.serial == link.serial)
            };
            if !current {
                return Err(NOT_CURRENT.into());
            }
            let down = match remove_member(ctx, &key) {
                Ok(()) => Down::Response { id, ok: true, error: None, data: None },
                Err(e) => {
                    log::line("network", format!("{}: request {id} failed: {e}", link.label));
                    Down::Response { id, ok: false, error: Some(e), data: None }
                }
            };
            send_down(ch, &down)?;
        }
        // Any member may change the action items, mirroring or not: a
        // desktop assistant does not mirror, and its agents' items must
        // still reach the list. Also before the gate. Answering a deployment
        // acts on GitHub as the main's user, so it stays behind the gate.
        Up::Request { id, request: request @ Request::Action(_), .. } => {
            let tx = {
                let mut s = lock(&ctx.shared);
                s.touch(&link.id);
                s.conns.get(&link.id).filter(|c| c.serial == link.serial).map(|c| c.tx.clone())
            };
            let Some(tx) = tx else { return Err(NOT_CURRENT.into()) };
            answer_off_thread(ctx, ch, link, tx, id, None, request)?;
        }
        // Likewise any member may run, pause or stop a routine, or answer its
        // question, on any machine: group membership is the trust line.
        // An answer (text for an unattended agent) and a log (a run's whole
        // output) need the control switch, like the gated requests below.
        Up::Request { id, machine, request: request @ Request::Routine(_) } => {
            let (tx, allowed) = {
                let mut s = lock(&ctx.shared);
                s.touch(&link.id);
                let tx = s.conns.get(&link.id).filter(|c| c.serial == link.serial).map(|c| c.tx.clone());
                (tx, link.wants_mirror && s.may_mirror(&link.id))
            };
            let Some(tx) = tx else { return Err(NOT_CURRENT.into()) };
            if matches!(request, Request::Routine(RoutineOp::Create { .. })) {
                let error = format!("New routines are made on their own machine, or by Maya on {}.", ctx.main_name);
                send_down(ch, &Down::Response { id, ok: false, error: Some(error), data: None })?;
                return Ok(());
            }
            if !allowed && matches!(request, Request::Routine(RoutineOp::Answer { .. } | RoutineOp::Log { .. })) {
                let error = format!("Answering or reading the log of another machine's routine works on {}, on the machine that runs it, or on the phone.", ctx.main_name);
                send_down(ch, &Down::Response { id, ok: false, error: Some(error), data: None })?;
                return Ok(());
            }
            let machine = machine.map(|m| clean(&m)).filter(|m| !m.is_empty() && *m != ctx.main_name);
            answer_off_thread(ctx, ch, link, tx, id, machine, request)?;
        }
        Up::Request { id, machine, request } => {
            let (allowed, tx, boards) = {
                let mut s = lock(&ctx.shared);
                s.touch(&link.id);
                let tx = s.conns.get(&link.id).filter(|c| c.serial == link.serial).map(|c| c.tx.clone());
                let boards = if matches!(request, Request::Command(CommandKind::Image { .. } | CommandKind::Replies { .. })) { s.boards.clone() } else { Vec::new() };
                (link.wants_mirror && s.may_mirror(&link.id), tx, boards)
            };
            let Some(tx) = tx else { return Err(NOT_CURRENT.into()) };
            let refusal = if !allowed {
                Some(format!("{} has not allowed this Maya to control its sessions.", ctx.main_name))
            } else if matches!(request, Request::Command(CommandKind::Promote { .. } | CommandKind::AskBrain { .. } | CommandKind::Routine { .. })) {
                Some("That cannot be requested.".to_string())
            } else if let Request::Command(CommandKind::Image { session, .. }) = &request {
                // Routed by session, as the app does: the board that lists it is its machine.
                boards.iter().find(|b| b.cards.iter().any(|c| c.session_id == *session)).and_then(|b| super::routing::check_remote_images(&boards, &b.machine).err())
            } else if let Request::Command(CommandKind::Replies { session, .. }) = &request {
                boards.iter().find(|b| b.cards.iter().any(|c| c.session_id == *session)).and_then(|b| super::routing::check_remote_replies(&boards, &b.machine).err())
            } else {
                None
            };
            if let Some(error) = refusal {
                send_down(ch, &Down::Response { id, ok: false, error: Some(error), data: None })?;
                return Ok(());
            }
            // The main's own name, like none, means the main.
            let machine = machine.map(|m| clean(&m)).filter(|m| !m.is_empty() && *m != ctx.main_name);
            answer_off_thread(ctx, ch, link, tx, id, machine, request)?;
        }
        Up::Hello { .. } => log::line("network", format!("{}: ignored a hello after welcome", link.label)),
        Up::Routines(routines) => {
            let stored = {
                let mut s = lock(&ctx.shared);
                let current = s.conns.get(&link.id).is_some_and(|c| c.serial == link.serial);
                if current {
                    if let Some(p) = s.peers.get_mut(&link.id) {
                        p.routines = Some(routines);
                    }
                    s.sync_boards();
                }
                current
            };
            if stored {
                ctx.notify.routines_changed();
            }
        }
        Up::Terminals { terminals } => {
            let mut s = lock(&ctx.shared);
            if s.conns.get(&link.id).is_some_and(|c| c.serial == link.serial) {
                if let Some(p) = s.peers.get_mut(&link.id) {
                    p.terminals = Some(terminals);
                }
                s.sync_boards();
                drop(s);
                ctx.announce();
            }
        }
        Up::Commands { agents } => {
            let mut s = lock(&ctx.shared);
            if s.conns.get(&link.id).is_some_and(|c| c.serial == link.serial) {
                if let Some(p) = s.peers.get_mut(&link.id) {
                    p.commands = Some(agents);
                }
                // Read when a reply box asks, so nothing is announced.
                s.sync_boards();
            }
        }
    }
    Ok(())
}

/// Runs `request` through `Notify::request` on a thread of its own, so a
/// slow one does not hold up the connection; the answer goes out through
/// the connection's queue (`tx`).
fn answer_off_thread(ctx: &Ctx, ch: &mut Chan, link: &Link, tx: Sender<Down>, id: u64, machine: Option<String>, request: Request) -> Result<(), String> {
    let (notify, label) = (ctx.notify.clone(), link.label.clone());
    let spawned = std::thread::Builder::new().name("net-request".into()).spawn(move || {
        let down = match notify.request(machine.as_deref(), request) {
            Ok(data) => Down::Response { id, ok: true, error: None, data },
            Err(e) => {
                log::line("network", format!("{label}: request {id} failed: {e}"));
                Down::Response { id, ok: false, error: Some(e), data: None }
            }
        };
        let _ = tx.send(down);
    });
    match spawned {
        Ok(_) => Ok(()),
        Err(e) => send_down(ch, &Down::Response { id, ok: false, error: Some(format!("no thread for the request: {e}")), data: None }),
    }
}

/// What a Maya reads for a terminal when it may not mirror this main.
const MAY_NOT_SEE: &str = "This Maya may not see the main's sessions.";

/// Tells this connection's Maya `sub` cannot be shown; nothing follows it.
/// Sent at once, not queued: by then `sub` is no longer held, so frames
/// still queued for it are dropped.
fn term_error(ch: &mut Chan, sub: u64, message: String) -> Result<(), String> {
    send_down(ch, &Down::TermFrame { sub, frame: TermFrame { seq: 0, event: TermEvent::Error { message } } })
}

/// Streams the terminal of `session` to the connection's Maya as `sub`, in
/// place of whatever `sub` showed before: this main's own, or one it relays
/// from the assistant shown as `machine`. A refusal or a failure answers
/// with an `Error` frame. `LiveTerms` is called with no lock held.
fn link_attach(ctx: &Ctx, ch: &mut Chan, link: &Link, sub: u64, machine: Option<String>, session: &str) -> Result<(), String> {
    // The old view's frames still queued go with it, so none follows the new snapshot.
    if link.end_term(sub) {
        if let Some(why) = send_queued(ch, link) {
            return Err(why);
        }
    }
    let (allowed, tx) = {
        let mut s = lock(&ctx.shared);
        s.touch(&link.id);
        let tx = s.conns.get(&link.id).filter(|c| c.serial == link.serial).map(|c| c.tx.clone());
        (link.wants_mirror && s.may_mirror(&link.id), tx)
    };
    let Some(tx) = tx else { return Err(NOT_CURRENT.into()) };
    if !allowed {
        return term_error(ch, sub, MAY_NOT_SEE.into());
    }
    // The main's own name, like none, means the main.
    if let Some(machine) = machine.map(|m| clean(&m)).filter(|m| !m.is_empty() && *m != ctx.main_name) {
        // Inserted before this connection drains its queue again, so the
        // relay's first frame finds the sub held.
        let to = RelayTo::Mirror { id: link.id.clone(), serial: link.serial, sub };
        let relayed = relay_attach(&mut lock(&ctx.shared), &machine, session, to);
        return match relayed {
            Ok(rid) => {
                log::line("network", format!("{}: terminal {sub} relayed from {machine} as {rid}", link.label));
                link.terms.borrow_mut().insert(sub, LinkTerm::Relayed(rid));
                Ok(())
            }
            // Away, or unknown: the Maya tries again until it is back.
            Err(NOT_CONNECTED) => send_down(ch, &Down::TermFrame { sub, frame: TermFrame { seq: 0, event: TermEvent::Lost } }),
            Err(e) => {
                log::line("network", format!("{}: terminal {sub} not relayed from {machine}: {e}", link.label));
                term_error(ch, sub, e.into())
            }
        };
    }
    let Some(terms) = &ctx.terms else {
        return term_error(ch, sub, super::client::NO_TERMINALS.into());
    };
    // The host calls it from its own threads, holding its locks: it only
    // queues, and is false once the connection has ended.
    let sink: FrameSink = Box::new(move |frame| tx.send(Down::TermFrame { sub, frame }).is_ok());
    match live::open(&**terms, session, sink) {
        Ok(view) => {
            log::line("network", format!("{}: terminal {sub} attached", link.label));
            link.terms.borrow_mut().insert(sub, LinkTerm::Local(view));
            Ok(())
        }
        Err(e) => {
            log::line("network", format!("{}: terminal {sub} not attached: {e}", link.label));
            term_error(ch, sub, e)
        }
    }
}

/// Types `data`, base64, into `sub`'s terminal; a relayed one's assistant
/// reads the keys itself. A refusal or a failure ends the view: its `Error`
/// frame is the last the Maya hears of it.
fn link_input(ctx: &Ctx, ch: &mut Chan, link: &Link, sub: u64, data: &str) -> Result<(), String> {
    let allowed = {
        let mut s = lock(&ctx.shared);
        s.touch(&link.id);
        link.wants_mirror && s.may_mirror(&link.id)
    };
    let held = link.terms.borrow().get(&sub).copied();
    let typed = match (held, &ctx.terms) {
        _ if !allowed => Err(MAY_NOT_SEE.to_string()),
        (Some(LinkTerm::Local(view)), Some(terms)) => base64::engine::general_purpose::STANDARD.decode(data.as_bytes()).map_err(|_| super::client::UNREADABLE_KEYS.to_string()).and_then(|bytes| terms.input(&view, &bytes)),
        (Some(LinkTerm::Relayed(rid)), _) => {
            let forwarded = lock(&ctx.shared).relay_input(rid, data.into());
            if forwarded.is_err() {
                // The relay's last frame (`Exit`, `Error`, `Lost`) may be
                // queued: it goes out first, and the Maya knows it ended.
                if let Some(why) = send_queued(ch, link) {
                    return Err(why);
                }
                if !link.terms.borrow().contains_key(&sub) {
                    return Ok(());
                }
            }
            forwarded
        }
        _ => return term_error(ch, sub, super::client::NO_SUCH_TERMINAL.into()),
    };
    if let Err(e) = typed {
        log::line("network", format!("{}: terminal {sub} ended: {e}", link.label));
        link.end_term(sub);
        term_error(ch, sub, e)?;
    }
    Ok(())
}

/// Ends the views this connection holds once its Maya may no longer see
/// them, with an `Error` frame each. `Err` when a newer connection replaced
/// this one: the views' senders no longer let that end it.
fn check_terms(ctx: &Ctx, ch: &mut Chan, link: &Link) -> Result<(), String> {
    if link.terms.borrow().is_empty() {
        return Ok(());
    }
    let (current, allowed) = {
        let s = lock(&ctx.shared);
        (s.conns.get(&link.id).is_some_and(|c| c.serial == link.serial), link.wants_mirror && s.may_mirror(&link.id))
    };
    if !current {
        return Err(NOT_CURRENT.into());
    }
    if !allowed {
        let subs: Vec<u64> = link.terms.borrow().keys().copied().collect();
        for sub in subs {
            link.end_term(sub);
            term_error(ch, sub, MAY_NOT_SEE.into())?;
        }
    }
    Ok(())
}

/// Passes on a frame an assistant streams as the relay `rid` to the relay's
/// viewer, unchanged. A frame for a relay this main no longer knows, or
/// one another connection of that assistant made, is dropped. A last frame
/// (`TermEvent::ends`) ends the relay, as does a viewer that is gone; the
/// assistant is told to stop. A page's sink is called with no lock held.
fn relay_frame(ctx: &Ctx, link: &Link, rid: u64, frame: TermFrame) {
    let ends = frame.event.ends();
    let page = {
        let mut s = lock(&ctx.shared);
        s.touch(&link.id);
        let Some(relay) = s.relays.get(&rid).filter(|r| r.assistant_serial == link.serial) else {
            // Once per relay: frames still on their way after a detach come in bursts.
            if link.dropped.replace(rid) != rid {
                log::line("network", format!("{}: dropped frames for terminal {rid}, which is not relayed", link.label));
            }
            return;
        };
        // A mirroring Maya's is queued under the lock: once the relay is
        // ended and that connection's queue flushed, none can follow.
        let to = match &relay.to {
            RelayTo::Mirror { id, serial, sub } => Ok(s.conns.get(id).filter(|c| c.serial == *serial).is_some_and(|c| c.tx.send(Down::TermFrame { sub: *sub, frame: frame.clone() }).is_ok())),
            RelayTo::Page(sink) => Err(sink.clone()),
        };
        match to {
            Ok(sent) => {
                if ends || !sent {
                    s.end_relay(rid);
                }
                return;
            }
            Err(sink) => {
                if ends {
                    s.end_relay(rid);
                }
                sink
            }
        }
    };
    let alive = (*lock(&page))(frame);
    if !alive && !ends {
        let gone = lock(&ctx.shared).end_relay(rid);
        drop(gone);
    }
}

/// An unreadable board still says the assistant is alive: the kept board
/// counts as just received, so its cards neither grey nor expire.
fn keep_board_fresh(ctx: &Ctx, link: &Link) {
    let kept = {
        let mut s = lock(&ctx.shared);
        let current = s.conns.get(&link.id).is_some_and(|c| c.serial == link.serial);
        s.touch(&link.id);
        match s.by_id.get_mut(&link.id) {
            Some(b) if current => {
                b.received_at = now_ms();
                s.sync_boards();
                true
            }
            _ => false,
        }
    };
    if kept {
        ctx.notify.board_changed();
    }
}

/// Records whether the assistant's last board was unreadable; the status
/// goes out only when that changed.
fn mark_board(ctx: &Ctx, link: &Link, unreadable: bool) {
    let changed = {
        let mut s = lock(&ctx.shared);
        let current = s.conns.get(&link.id).is_some_and(|c| c.serial == link.serial);
        match s.peers.get_mut(&link.id) {
            Some(p) if current && p.unreadable_board != unreadable => {
                p.unreadable_board = unreadable;
                true
            }
            _ => false,
        }
    };
    if changed {
        ctx.announce();
    }
}

/// Forgets a closed connection: its board greys, its commands fail, its
/// relays' viewers hear they are lost, and when it was last seen is saved.
fn leave(ctx: &Ctx, link: &Link, reason: &str) {
    let (current, pages) = {
        let mut s = lock(&ctx.shared);
        let current = s.conns.get(&link.id).is_some_and(|c| c.serial == link.serial);
        if current {
            s.conns.remove(&link.id);
            if let Some(b) = s.by_id.get_mut(&link.id) {
                b.connected = false;
            }
            s.sync_boards();
            let seen = s.peers.get(&link.id).map_or_else(now_ms, |p| p.last_seen);
            if let Some(p) = s.paired.iter_mut().find(|p| p.id == link.id) {
                p.last_seen = Some(seen);
            }
            // Saved under the lock; a stopped server's list is no longer
            // the truth (a new one may be running).
            if !ctx.stopped() {
                let _ = ctx.notify.paired_list_changed(&s.stored());
            }
        }
        s.fail_pending(link.serial);
        (current, s.lose_relays(link.serial))
    };
    let lost = TermFrame { seq: 0, event: TermEvent::Lost };
    for page in pages {
        (*lock(&page))(lost.clone());
    }
    log::line("network", format!("{}: disconnected ({reason})", link.label));
    if current && !ctx.stopped() {
        ctx.announce();
        ctx.notify.board_changed();
    }
}

pub(crate) fn kind_name(kind: &CommandKind) -> &'static str {
    match kind {
        CommandKind::Reply { .. } => "reply",
        CommandKind::Answer { .. } => "answer",
        CommandKind::Stop { .. } => "stop",
        CommandKind::Pick { .. } => "pick",
        CommandKind::Compact { .. } => "compact",
        CommandKind::Close { .. } => "close",
        CommandKind::Forget { .. } => "forget",
        CommandKind::Rename { .. } => "rename",
        CommandKind::SetOption { .. } => "set_option",
        CommandKind::CycleMode { .. } => "cycle_mode",
        CommandKind::Slash { .. } => "slash",
        CommandKind::Start { .. } => "start",
        CommandKind::Resume { .. } => "resume",
        CommandKind::ListResumable { .. } => "list_resumable",
        CommandKind::History { .. } => "history",
        CommandKind::Image { .. } => "image",
        CommandKind::Replies { .. } => "replies",
        CommandKind::ListCommands { .. } => "list_commands",
        CommandKind::Promote { .. } => "promote",
        CommandKind::AskBrain { .. } => "ask_brain",
        CommandKind::Routine { .. } => "routine",
    }
}

/// Shows this main's page the live terminal of `session` on the assistant
/// shown as `machine`. Its frames go to `sink`, the snapshot as `seq` 0 and
/// then in order, from that assistant's connection thread with no lock
/// held; `false` from it ends the relay. An `Exit`, `Error` or `Lost` frame
/// is the last. Returns the sub for `term_input` and `term_detach`.
pub fn term_attach(shared: &Arc<Mutex<Server>>, machine: &str, session: &str, sink: FrameSink) -> Result<u64, String> {
    let rid = relay_attach(&mut lock(shared), machine, session, RelayTo::Page(Arc::new(Mutex::new(sink))))?;
    log::line("network", format!("terminal {rid} relayed from {machine} to this Maya"));
    Ok(rid)
}

/// The page's relay `sub`, if it is one.
fn page_relay(s: &Server, sub: u64) -> bool {
    s.relays.get(&sub).is_some_and(|r| matches!(r.to, RelayTo::Page(_)))
}

/// Types `data`, base64, into the page's relayed terminal `sub`; while its
/// assistant reconnects the keys are dropped (`Lost` follows).
pub fn term_input(shared: &Arc<Mutex<Server>>, sub: u64, data: String) -> Result<(), String> {
    let s = lock(shared);
    if !page_relay(&s, sub) {
        return Err(super::client::NO_SUCH_TERMINAL.into());
    }
    s.relay_input(sub, data)
}

/// Stops showing the page the relayed terminal `sub`. A frame already on its
/// way may still reach the sink just after.
pub fn term_detach(shared: &Arc<Mutex<Server>>, sub: u64) {
    let gone = {
        let mut s = lock(shared);
        if page_relay(&s, sub) { s.end_relay(sub) } else { None }
    };
    if gone.is_some() {
        log::line("network", format!("terminal {sub} no longer relayed to this Maya"));
    }
}

/// The end of the error when an assistant does not answer a command in time.
pub(crate) const NO_ANSWER: &str = "did not answer in time";
const LEFT_BEFORE_ANSWER: &str = "disconnected before answering.";
/// How long the new main has to answer `promote`.
const PROMOTE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the old main waits for moved connections to close.
const MOVE_WAIT: Duration = Duration::from_secs(3);

/// Sends `kind` to the assistant shown as `machine` and waits for its result.
pub fn send_command_with(shared: &Arc<Mutex<Server>>, machine: &str, kind: CommandKind, timeout: Duration) -> Result<Option<Value>, String> {
    let Some(id) = lock(shared).id_for(machine) else {
        return Err(format!("{machine} is not connected"));
    };
    send_command_to(shared, &id, kind, timeout)
}

/// Sends `kind` to the assistant `id` and waits for its result.
pub fn send_command_to(shared: &Arc<Mutex<Server>>, id: &str, kind: CommandKind, timeout: Duration) -> Result<Option<Value>, String> {
    let name = kind_name(&kind);
    let (rx, cmd, machine) = {
        let mut s = lock(shared);
        let machine = s.label(id);
        let conn = s.conns.get(id).map(|c| (c.tx.clone(), c.serial));
        let Some((tx, serial)) = conn else {
            return Err(format!("{machine} is not connected"));
        };
        let cmd = s.next();
        let (rtx, rrx) = channel();
        s.pending.insert(cmd, Pending { conn: serial, tx: rtx });
        if tx.send(Down::Command { id: cmd, kind }).is_err() {
            s.pending.remove(&cmd);
            return Err(format!("{machine} is not connected"));
        }
        (rrx, cmd, machine)
    };
    log::line("network", format!("{machine}: command {cmd} {name}"));
    let out = match rx.recv_timeout(timeout) {
        Ok(Err(e)) if e == DISCONNECTED => Err(format!("{machine} {LEFT_BEFORE_ANSWER}")),
        Ok(r) => r,
        Err(RecvTimeoutError::Timeout) => {
            lock(shared).pending.remove(&cmd);
            Err(format!("{machine} {NO_ANSWER}"))
        }
        Err(RecvTimeoutError::Disconnected) => Err(format!("{machine} {LEFT_BEFORE_ANSWER}")),
    };
    if let Err(e) = &out {
        log::line("network", format!("{machine}: command {cmd} {name} failed: {e}"));
    }
    out
}

/// What the old main needs once its assistant became the main: where the
/// new main is, its key, and who followed.
#[derive(Debug, Clone, PartialEq)]
pub struct Promotion {
    pub host: String,
    pub port: u16,
    /// The new main's public key, for the old main to pin.
    pub main_key: String,
    pub moved: Vec<String>,
    pub left_behind: Vec<String>,
}

/// Clears `handover` when the handover ends, however it ends.
struct HandoverTurn<'a>(&'a Arc<Mutex<Server>>);

impl Drop for HandoverTurn<'_> {
    fn drop(&mut self) {
        lock(self.0).handover = false;
    }
}

/// The Maya a handover goes to, for its summary.
#[derive(Clone, Debug, PartialEq)]
pub struct HandoverTo {
    pub label: String,
    /// When its brain went dormant; None when it never ran one.
    pub brain_dormant_since: Option<u64>,
}

impl ServerHandle {
    /// Makes the assistant `id` the main: closes pairing, sends it the group
    /// (the paired list with this main's own entry, the tombstones and the
    /// version), and once
    /// it answers with its port, sends `move` to every other connected
    /// assistant that can follow and waits for those connections to close.
    /// The caller then saves this Maya as an assistant of `host:port`.
    pub fn promote(&self, id: &str) -> Result<Promotion, String> {
        self.promote_with_timeout(id, PROMOTE_TIMEOUT)
    }

    /// `promote`, with a handover summary from `summary`: called once the
    /// handover is checked and begun, with no lock held, before `promote`
    /// goes out. It must bound its own wait.
    pub fn promote_with_summary(&self, id: &str, summary: impl FnOnce(&HandoverTo) -> Option<String>) -> Result<Promotion, String> {
        self.promote_inner(id, PROMOTE_TIMEOUT, summary)
    }

    pub fn promote_with_timeout(&self, id: &str, timeout: Duration) -> Result<Promotion, String> {
        self.promote_inner(id, timeout, |_| None)
    }

    /// Tells the group's relay that the Maya with `new_main` is the main
    /// now, on a thread of its own: best effort, the promotion stands
    /// either way. The new main's control socket, refused until this lands,
    /// retries with its backoff; if it never lands, the new main says so and
    /// joining the relay again from it fixes it.
    fn hand_over_relay(&self, info: RelayInfo, version: u64, new_main: &str, label: &str) {
        let (me, new_main, label, notify) = (self.ctx.identity.clone(), new_main.to_string(), label.to_string(), self.ctx.notify.clone());
        let spawned = std::thread::Builder::new().name("relay-hand-over".into()).spawn(move || match relay_link::hand_over(&info, &me, version, &new_main) {
            Ok(()) => {
                log::line("network", format!("relay {}: {label} is the main there now", info.address));
                notify.relay_handed_over(&info);
            }
            Err(e) => log::line("network", format!("relay {}: could not hand the main role to {label}: {e}", info.address)),
        });
        if let Err(e) = spawned {
            log::line("network", format!("no thread to hand the relay over: {e}"));
        }
    }

    fn promote_inner(&self, id: &str, timeout: Duration, summary: impl FnOnce(&HandoverTo) -> Option<String>) -> Result<Promotion, String> {
        let (label, host, main_key, handed, to) = {
            let mut s = lock(&self.shared);
            if s.handover {
                return Err("A handover is already running.".into());
            }
            let label = s.label(id);
            let entry = s.paired.iter().find(|p| p.id == id).cloned().ok_or_else(|| format!("{label} is no longer paired."))?;
            if crate::net::identity::decode_key(&entry.key).is_err() {
                return Err(format!("{label} has no key; pair it again."));
            }
            if !s.conns.contains_key(id) {
                return Err(format!("{label} is not connected."));
            }
            // A phone only mirrors a main; an older one may still say it can lead.
            if entry.mirror || s.peers.get(id).is_some_and(|p| p.caps.iter().any(|c| c == CAP_MIRROR)) {
                return Err("A phone cannot be the main.".into());
            }
            if !s.peers.get(id).is_some_and(|p| p.caps.iter().any(|c| c == CAP_LEAD)) {
                return Err(format!("{label} cannot become a main."));
            }
            if !s.pairings_in_flight.is_empty() {
                return Err("A Maya is pairing right now; try again in a moment.".into());
            }
            s.handover = true;
            s.pairing = None;
            // The group but the new main, with this main's own entry.
            let group = super::promote::handover(&s.stored(), id, &s.own);
            let peer = s.peers.get(id);
            let to = HandoverTo { label: label.clone(), brain_dormant_since: peer.and_then(|p| p.brain_dormant_since) };
            (label, entry.address, entry.key, group, to)
        };
        let super::group::GroupCopy { version, members: list, removed, relay } = handed;
        let group_relay = relay.clone();
        let _turn = HandoverTurn(&self.shared);
        self.ctx.announce();
        let summary = summary(&to);
        log::line("network", format!("{label}: handing over the main role ({} assistants{})", list.len(), if summary.is_some() { ", with a summary" } else { "" }));
        let data = send_command_to(&self.shared, id, CommandKind::Promote { list, summary, removed, version, relay }, timeout).map_err(|e| {
            // A dropped connection leaves the same doubt as silence: G may already be a main.
            if e.ends_with(NO_ANSWER) || e.ends_with(LEFT_BEFORE_ANSWER) {
                format!("{label} did not answer; it may have become a main on its own. Check it before trying again.")
            } else {
                format!("{label} could not become the main: {}.", e.trim_end_matches('.'))
            }
        })?;
        let port = data.as_ref().and_then(|d| d.get("port")).and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).ok_or_else(|| format!("{label} could not become the main: it did not say its port."))?;
        if let Some(info) = group_relay {
            self.hand_over_relay(info, version, &main_key, &label);
        }
        let (mut moved, mut left_behind, mut moving) = (vec![], vec![], vec![]);
        {
            let s = lock(&self.shared);
            for (other, conn) in s.conns.iter().filter(|(other, _)| other.as_str() != id) {
                let follows = s.peers.get(other).is_some_and(|p| p.caps.iter().any(|c| c == CAP_FOLLOW));
                if follows && conn.tx.send(Down::Move { host: host.clone(), port, key: main_key.clone() }).is_ok() {
                    moved.push(s.label(other));
                    moving.push(other.clone());
                } else {
                    left_behind.push(s.label(other));
                }
            }
        }
        // `move` ends each connection once written; the server must not stop before.
        let end = Instant::now() + MOVE_WAIT;
        while Instant::now() < end && moving.iter().any(|m| lock(&self.shared).conns.contains_key(m)) {
            std::thread::sleep(TICK);
        }
        moved.sort();
        left_behind.sort();
        log::line("network", format!("{label} is the main now at {host}:{port}; moved {}", if moved.is_empty() { "nobody".to_string() } else { moved.join(", ") }));
        Ok(Promotion { host, port, main_key, moved, left_behind })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{NetworkConfig, NetworkRole};
    use crate::model::{Card, Harness, State};
    use crate::net::client;
    use std::sync::atomic::AtomicBool;
    use crate::net::identity::Keypair;
    use crate::net::live::{EventSink, LiveTerms, TermEvent, TermFrame, TermOpened, TermView};
    use crate::net::protocol::{decode_down, encode, CommandKind, Down, Request, Up, CAP_VOICE, CAP_WORK, PROTOCOL};
    use crate::net::secure::{self, Channel, Got};
    use std::net::TcpStream;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tungstenite::stream::MaybeTlsStream;
    use tungstenite::{Message, WebSocket};

    pub(crate) type Client = Channel<MaybeTlsStream<TcpStream>>;
    pub(crate) type RawWs = WebSocket<MaybeTlsStream<TcpStream>>;

    /// Counts what the server tells the app, and announces what the app
    /// would: the notifier runs over the merged boards on every change.
    #[derive(Default)]
    pub(crate) struct Counter {
        pub boards: AtomicUsize,
        pub statuses: AtomicUsize,
        /// `routines_changed` calls.
        pub routines: AtomicUsize,
        pub paired: AtomicUsize,
        /// Session ids announced (asks and finished turns), in order.
        pub announced: Mutex<Vec<String>>,
        /// The paired list as last saved.
        pub saved: Mutex<Vec<crate::config::PairedAssistant>>,
        /// The group as last saved.
        pub saved_group: Mutex<crate::net::group::GroupCopy>,
        /// Saves made without the server's lock held (there should be none).
        pub saves_outside_lock: AtomicUsize,
        /// Every save fails while set (a full disk, a read-only config).
        pub fail_saves: AtomicBool,
        /// What `main_caps` answers (`CAP_VOICE` for a main that interprets).
        pub caps: Mutex<Vec<String>>,
        /// Requests a mirroring Maya made, with the machine asked.
        pub requests: Mutex<Vec<(Option<String>, Request)>>,
        /// The live terminals this main hosts; none when unset.
        terms: Option<Arc<FakeTerms>>,
        notifier: Mutex<crate::notify::Notifier>,
        server: std::sync::OnceLock<Arc<Mutex<Server>>>,
    }

    impl Notify for Counter {
        fn board_changed(&self) {
            self.boards.fetch_add(1, Ordering::SeqCst);
            let Some(shared) = self.server.get() else { return };
            let boards = shared.lock().unwrap().boards.clone();
            let cards = super::super::merge::merged(vec![], &boards, now_ms());
            let mut n = self.notifier.lock().unwrap();
            let fresh: Vec<Card> = n.take_new(&cards).into_iter().chain(n.take_finished(&cards, &HashSet::new())).collect();
            self.announced.lock().unwrap().extend(fresh.into_iter().map(|c| c.session_id));
        }
        fn board_seeded(&self, cards: &[Card]) {
            self.notifier.lock().unwrap().seed(cards);
        }
        fn status_changed(&self, _: NetworkStatus) {
            self.statuses.fetch_add(1, Ordering::SeqCst);
        }
        fn routines_changed(&self) {
            self.routines.fetch_add(1, Ordering::SeqCst);
        }
        fn paired(&self, assistant: &crate::config::PairedAssistant, group: &crate::net::group::GroupCopy) -> Result<(), String> {
            self.check_under_lock();
            if self.fail_saves.load(Ordering::SeqCst) {
                return Err("disk full".into());
            }
            assert!(group.members.iter().any(|m| m.id == assistant.id), "the group holds the pairing");
            self.paired.fetch_add(1, Ordering::SeqCst);
            self.save(group);
            Ok(())
        }
        fn paired_list_changed(&self, group: &crate::net::group::GroupCopy) -> Result<(), String> {
            self.check_under_lock();
            if self.fail_saves.load(Ordering::SeqCst) {
                return Err("disk full".into());
            }
            self.save(group);
            Ok(())
        }
        fn main_caps(&self) -> Vec<String> {
            self.caps.lock().unwrap().clone()
        }
        fn live_terms(&self) -> Option<Arc<dyn LiveTerms>> {
            self.terms.clone().map(|t| t as Arc<dyn LiveTerms>)
        }
        fn request(&self, machine: Option<&str>, request: Request) -> Result<Option<Value>, String> {
            if let Request::Command(CommandKind::Compact { session }) = &request {
                if session == "slow" {
                    std::thread::sleep(Duration::from_millis(800));
                }
            }
            let answer = serde_json::json!(format!("{request:?}"));
            self.requests.lock().unwrap().push((machine.map(str::to_string), request));
            Ok(Some(answer))
        }
    }

    impl Counter {
        fn save(&self, group: &crate::net::group::GroupCopy) {
            *self.saved.lock().unwrap() = group.members.clone();
            *self.saved_group.lock().unwrap() = group.clone();
        }

        /// Saves must happen with the server's lock held, so they land in the
        /// order the list changed. A save made without it finds the lock free.
        fn check_under_lock(&self) {
            if self.server.get().is_some_and(|s| s.try_lock().is_ok()) {
                self.saves_outside_lock.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    pub(crate) fn test_server_with(counter: Arc<Counter>) -> (ServerHandle, u16) {
        let handle = start_with(counter.clone(), Arc::new(Mutex::new(NetworkConfig::default())), 0, Arc::new(Keypair::generate())).unwrap();
        let _ = counter.server.set(handle.shared.clone());
        let port = handle.port();
        (handle, port)
    }

    pub(crate) fn test_server() -> (ServerHandle, u16) {
        test_server_with(Arc::new(Counter::default()))
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    /// A WebSocket to the test main, with a 5 s read timeout.
    pub(crate) fn connect(port: u16) -> RawWs {
        let (ws, _) = tungstenite::connect(format!("ws://127.0.0.1:{port}/")).unwrap();
        if let MaybeTlsStream::Plain(s) = ws.get_ref() {
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        }
        ws
    }

    #[test]
    fn welcome_names_what_the_main_can_do() {
        let counter = Arc::new(Counter::default());
        *counter.caps.lock().unwrap() = vec![CAP_VOICE.into()];
        let (handle, port) = test_server_with(counter.clone());
        let (ch, id, me) = pair_client(&handle, port, "Pixel");
        drop(ch);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        let mut ch = connect_as(&handle, port, &me, "Pixel", &["mirror"]);
        let Down::Welcome { caps, .. } = recv(&mut ch) else { panic!("expected welcome") };
        assert_eq!(caps, vec![CAP_VOICE.to_string()]);
        handle.stop();
    }

    pub(crate) fn hello_up(name: &str, caps: &[&str]) -> Up {
        Up::Hello { protocol: PROTOCOL, app: "t".into(), name: name.into(), hostname: "h".into(), platform: "macos".into(), caps: caps.iter().map(|c| c.to_string()).collect(), brain_dormant_since: None, terminals: None, group: None }
    }

    /// Pairs a new Maya (key `me`) whose `hello` carries `caps`; returns its
    /// open channel, its entry id and the welcome's mirror offer.
    pub(crate) fn pair_as(handle: &ServerHandle, port: u16, me: &Keypair, name: &str, caps: &[&str]) -> (Client, String, Option<bool>) {
        let (code, _) = handle.open_pairing(crate::store::now_ms()).unwrap();
        let mut ws = connect(port);
        let (noise, main_key) = secure::pair(&mut ws, me, &code, soon(), &|| false).unwrap();
        assert_eq!(main_key, handle.public_key(), "the joiner learns the main's key");
        let mut ch = Channel::new(ws, noise);
        send(&mut ch, &hello_up(name, caps));
        let Down::Welcome { mirror, .. } = recv(&mut ch) else { panic!("expected welcome") };
        let key = crate::net::identity::encode_key(&me.public);
        let id = lock(&handle.shared).paired.iter().find(|p| p.key == key).map(|p| p.id.clone()).expect("an entry with this key");
        (ch, id, mirror)
    }

    /// Pairs a new Maya with a fresh key; returns its channel, id, key and offer.
    pub(crate) fn pair_client_caps(handle: &ServerHandle, port: u16, name: &str, caps: &[&str]) -> (Client, String, Keypair, Option<bool>) {
        let me = Keypair::generate();
        let (ch, id, offer) = pair_as(handle, port, &me, name, caps);
        (ch, id, me, offer)
    }

    pub(crate) fn pair_client(handle: &ServerHandle, port: u16, name: &str) -> (Client, String, Keypair) {
        let (ch, id, me, _) = pair_client_caps(handle, port, name, &[]);
        (ch, id, me)
    }

    /// Connects a paired Maya with its key and says `hello`; returns the
    /// channel before `welcome` is read.
    pub(crate) fn connect_as(handle: &ServerHandle, port: u16, me: &Keypair, name: &str, caps: &[&str]) -> Client {
        connect_hello(handle, port, me, &hello_up(name, caps))
    }

    /// Connects a paired Maya with its key and says `hello`.
    fn connect_hello(handle: &ServerHandle, port: u16, me: &Keypair, hello: &Up) -> Client {
        let mut ws = connect(port);
        let noise = secure::connect(&mut ws, me, &handle.public_key(), soon(), &|| false).unwrap();
        let mut ch = Channel::new(ws, noise);
        send(&mut ch, hello);
        ch
    }

    /// Pairs, then reconnects with caps; returns the welcomed channel, id and key.
    fn pair_with_caps(handle: &ServerHandle, port: u16, name: &str, caps: &[&str]) -> (Client, String, Keypair) {
        let (ch, id, me) = pair_client(handle, port, name);
        drop(ch);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        let mut ch = connect_as(handle, port, &me, name, caps);
        assert!(matches!(recv(&mut ch), Down::Welcome { .. }));
        (ch, id, me)
    }

    /// Pairs, then reconnects with a `hello` that carries `caps` and `terminals`.
    fn pair_with_terminals(handle: &ServerHandle, port: u16, name: &str, caps: &[&str], terminals: Option<crate::terminal_choice::TerminalChoices>) -> (Client, String) {
        let (ch, id, me) = pair_client(handle, port, name);
        drop(ch);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        let mut ws = connect(port);
        let noise = secure::connect(&mut ws, &me, &handle.public_key(), soon(), &|| false).unwrap();
        let mut ch = Channel::new(ws, noise);
        let Up::Hello { protocol, app, name, hostname, platform, caps, brain_dormant_since, .. } = hello_up(name, caps) else { panic!() };
        send(&mut ch, &Up::Hello { protocol, app, name, hostname, platform, caps, brain_dormant_since, terminals, group: None });
        assert!(matches!(recv(&mut ch), Down::Welcome { .. }));
        (ch, id)
    }

    pub(crate) fn send(ch: &mut Client, up: &Up) {
        ch.send(&encode(up)).unwrap();
    }

    /// The next frame, whatever it is.
    pub(crate) fn recv_raw(ch: &mut Client) -> Down {
        let end = soon();
        loop {
            match ch.read().unwrap() {
                Got::Text(t) => return decode_down(&t).unwrap(),
                Got::Closed => panic!("closed"),
                _ if Instant::now() > end => panic!("nothing within 5 s"),
                _ => {}
            }
        }
    }

    /// The next frame that is not the group, which the main sends after
    /// `welcome` and at every change of it.
    pub(crate) fn recv(ch: &mut Client) -> Down {
        loop {
            match recv_raw(ch) {
                Down::Group(_) => continue,
                other => return other,
            }
        }
    }

    /// The next group the main sends, skipping other frames.
    fn recv_group(ch: &mut Client) -> crate::net::group::GroupCopy {
        loop {
            if let Down::Group(g) = recv_raw(ch) {
                return g;
            }
        }
    }

    fn empty_board() -> Up {
        Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None }
    }

    #[test]
    fn an_assistant_s_terminals_reach_its_board() {
        use crate::config::NewSessionTerminal::Native;
        let (handle, port) = test_server();
        let choices = crate::terminal_choice::describe("linux", Native);
        let (mut ch, _) = pair_with_terminals(&handle, port, "desk", &[CAP_PICK_TERMINAL], Some(choices.clone()));
        send(&mut ch, &empty_board());
        wait_until(|| super::super::merge::terminal_choices_of(&handle.boards(), "desk") == Some(choices.clone()));
        handle.stop();
    }

    #[test]
    fn a_terminals_update_replaces_them() {
        use crate::config::NewSessionTerminal::{Native, Terminal};
        let (handle, port) = test_server();
        let (mut ch, _) = pair_with_terminals(&handle, port, "desk", &[CAP_PICK_TERMINAL], Some(crate::terminal_choice::describe("linux", Native)));
        send(&mut ch, &empty_board());
        wait_until(|| super::super::merge::terminal_choices_of(&handle.boards(), "desk").is_some_and(|t| t.default == Native));
        send(&mut ch, &Up::Terminals { terminals: crate::terminal_choice::describe("linux", Terminal) });
        wait_until(|| super::super::merge::terminal_choices_of(&handle.boards(), "desk").is_some_and(|t| t.default == Terminal));
        handle.stop();
    }

    #[test]
    fn an_assistant_without_the_cap_has_none() {
        use crate::config::NewSessionTerminal::Native;
        let (handle, port) = test_server();
        let (mut ch, _) = pair_with_terminals(&handle, port, "desk", &[], Some(crate::terminal_choice::describe("linux", Native)));
        send(&mut ch, &empty_board());
        wait_until(|| handle.boards().iter().any(|b| b.machine == "desk" && b.connected));
        assert_eq!(super::super::merge::terminal_choices_of(&handle.boards(), "desk"), None);
        handle.stop();
    }

    #[test]
    fn a_disconnected_assistant_has_none() {
        use crate::config::NewSessionTerminal::Native;
        let (handle, port) = test_server();
        let (mut ch, _) = pair_with_terminals(&handle, port, "desk", &[CAP_PICK_TERMINAL], Some(crate::terminal_choice::describe("linux", Native)));
        send(&mut ch, &empty_board());
        wait_until(|| super::super::merge::terminal_choices_of(&handle.boards(), "desk").is_some());
        drop(ch);
        wait_until(|| handle.boards().iter().any(|b| b.machine == "desk" && !b.connected));
        assert_eq!(super::super::merge::terminal_choices_of(&handle.boards(), "desk"), None);
        handle.stop();
    }

    #[test]
    fn a_main_keeps_an_assistants_commands_on_its_board() {
        use crate::commands::{AgentCommands, CommandInfo, CommandSource};
        use crate::model::Harness;
        let (handle, port) = test_server();
        let (mut ch, _) = pair_with_terminals(&handle, port, "desk", &[], None);
        send(&mut ch, &empty_board());
        wait_until(|| handle.boards().iter().any(|b| b.machine == "desk" && b.connected));
        assert_eq!(super::super::merge::commands_of(&handle.boards(), "desk"), None, "none before it says");
        let list = vec![AgentCommands { harness: Harness::ClaudeCode, commands: vec![CommandInfo::new("compact", "Compact the chat", CommandSource::Builtin)] }];
        send(&mut ch, &Up::Commands { agents: list.clone() });
        wait_until(|| super::super::merge::commands_of(&handle.boards(), "desk") == Some(list.clone()));
        // A later board keeps them: wait until it is the one held, then look.
        send(&mut ch, &Up::Board { cards: vec![card("r1", "x")], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| handle.boards().iter().any(|b| b.machine == "desk" && b.cards.iter().any(|c| c.session_id == "r1")));
        assert_eq!(super::super::merge::commands_of(&handle.boards(), "desk"), Some(list.clone()), "a board does not drop them");
        let later = vec![AgentCommands { harness: Harness::Codex, commands: vec![] }];
        send(&mut ch, &Up::Commands { agents: later.clone() });
        wait_until(|| super::super::merge::commands_of(&handle.boards(), "desk") == Some(later.clone()));
        handle.stop();
    }

    #[test]
    fn a_maya_that_asks_to_mirror_is_allowed_at_pairing_and_told_so_in_welcome() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (_phone, phone_id, _, offer) = pair_client_caps(&handle, port, "Pixel", &["follow", "lead", "mirror"]);
        assert_eq!(offer, Some(true));
        let (_laptop, laptop_id, _, offer) = pair_client_caps(&handle, port, "laptop", &["follow", "lead"]);
        assert_eq!(offer, None, "a Maya that did not ask is told nothing");
        wait_until(|| handle.status().assistants.iter().filter(|a| a.connected).count() == 2);
        let status = handle.status();
        let phone = status.assistants.iter().find(|a| a.id == phone_id).unwrap();
        assert!(phone.mirror && phone.wants_mirror);
        let laptop = status.assistants.iter().find(|a| a.id == laptop_id).unwrap();
        assert!(!laptop.mirror && !laptop.wants_mirror);
        assert!(counter.saved.lock().unwrap().iter().any(|a| a.id == phone_id && a.mirror), "the permission is saved");
        handle.stop();
    }

    #[test]
    fn an_assistant_named_like_the_main_carries_its_address_so_requests_reach_it() {
        let counter = Arc::new(Counter::default());
        let handle = start_with(counter.clone(), Arc::new(Mutex::new(NetworkConfig { name: "desk".into(), ..Default::default() })), 0, Arc::new(Keypair::generate())).unwrap();
        let _ = counter.server.set(handle.shared.clone());
        let port = handle.port();
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror"]);
        let (_twin, twin_id, _) = pair_client(&handle, port, "desk");
        wait_until(|| handle.status().assistants.iter().any(|a| a.id == twin_id && a.connected));
        assert_eq!(handle.status().assistants.iter().find(|a| a.id == twin_id).unwrap().name, "desk (127.0.0.1)");
        handle.mirror(vec![]);
        let Down::Mirror { machines, .. } = recv(&mut phone) else { panic!("expected a mirror") };
        let names: Vec<&str> = machines.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["desk", "desk (127.0.0.1)"]);
        send(&mut phone, &Up::Request { id: 1, machine: Some("desk (127.0.0.1)".into()), request: Request::ListDirs });
        assert!(matches!(recv(&mut phone), Down::Response { id: 1, ok: true, .. }));
        assert_eq!(counter.requests.lock().unwrap()[0].0.as_deref(), Some("desk (127.0.0.1)"), "the twin is not taken for the main");
        handle.stop();
    }

    #[test]
    fn the_main_mirrors_its_board_with_its_own_cards_named_and_the_receiver_left_out() {
        let (handle, port) = test_server();
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror"]);
        let (_laptop, _, _) = pair_client(&handle, port, "laptop");
        wait_until(|| handle.status().assistants.iter().filter(|a| a.connected).count() == 2);
        let mut remote = card("r1", "fix");
        remote.machine = Some("laptop".into());
        handle.mirror(vec![card("l1", "local"), remote]);
        let Down::Mirror { allowed, cards, machines, .. } = recv(&mut phone) else { panic!("expected a mirror") };
        let main = main_name_of(&NetworkConfig::default());
        assert!(allowed);
        assert_eq!(cards[0].machine.as_deref(), Some(main.as_str()), "the main's own cards carry its name");
        assert_eq!(cards[1].machine.as_deref(), Some("laptop"));
        assert_eq!(machines[0].name, main);
        assert!(machines[0].connected);
        assert!(machines.iter().any(|m| m.name == "laptop"));
        assert!(!machines.iter().any(|m| m.name == "Pixel"), "the receiver is not a machine to pick");
        handle.stop();
    }

    #[test]
    fn chat_frames_reach_only_allowed_mirrors_that_asked_for_chat() {
        let (handle, port) = test_server();
        let (mut phone, phone_id, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror", "chat"]);
        let (mut old, _, _, _) = pair_client_caps(&handle, port, "Old", &["mirror"]);
        let (mut laptop, _, _, _) = pair_client_caps(&handle, port, "laptop", &["lead"]);
        wait_until(|| handle.status().assistants.iter().filter(|a| a.connected).count() == 3);
        handle.to_mirrors(Down::Chat { turn: serde_json::json!({"text": "a"}) });
        let turn = loop {
            match recv(&mut phone) {
                Down::Mirror { .. } => continue,
                other => break other,
            }
        };
        assert_eq!(turn, Down::Chat { turn: serde_json::json!({"text": "a"}) });
        for quiet in [&mut old, &mut laptop] {
            let end = Instant::now() + Duration::from_millis(300);
            while Instant::now() < end {
                match quiet.read() {
                    Ok(Got::Text(t)) => assert!(!matches!(decode_down(&t).unwrap(), Down::Chat { .. }), "no chat for this Maya"),
                    Ok(Got::Closed) => panic!("closed"),
                    _ => {}
                }
            }
        }
        handle.set_mirror(&phone_id, false).unwrap();
        handle.to_mirrors(Down::Chat { turn: serde_json::json!({"text": "b"}) });
        let end = Instant::now() + Duration::from_millis(300);
        let mut seen = vec![];
        while Instant::now() < end {
            if let Ok(Got::Text(t)) = phone.read() {
                seen.push(decode_down(&t).unwrap());
            }
        }
        assert!(seen.iter().any(|d| matches!(d, Down::Mirror { allowed: false, .. })), "{seen:?}");
        assert!(!seen.iter().any(|d| matches!(d, Down::Chat { .. })), "{seen:?}");
        handle.stop();
    }

    #[test]
    fn the_main_sends_its_wake_word_with_the_board_and_again_when_it_changes() {
        let (handle, port) = test_server();
        let (mut phone, id, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror"]);
        wait_until(|| handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        handle.mirror_wake_word(Some("Jarvis".into()));
        handle.mirror(vec![]);
        let Down::Mirror { wake_word, .. } = recv(&mut phone) else { panic!("expected a mirror") };
        assert_eq!(wake_word.as_deref(), Some("Jarvis"));
        handle.mirror_wake_word(Some("Jarvis".into()));
        handle.mirror_wake_word(Some("Friday".into()));
        let Down::Mirror { wake_word, .. } = recv(&mut phone) else { panic!("expected a mirror") };
        assert_eq!(wake_word.as_deref(), Some("Friday"), "a new word goes out without a board change");
        handle.stop();
    }

    #[test]
    fn turning_the_switch_off_tells_the_maya_and_refuses_its_requests_and_on_mirrors_again() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut phone, id, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror"]);
        wait_until(|| handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        handle.set_mirror(&id, false).unwrap();
        assert!(!counter.saved.lock().unwrap().iter().find(|a| a.id == id).unwrap().mirror, "the switch is saved");
        assert_eq!(recv(&mut phone), Down::Mirror { allowed: false, cards: vec![], machines: vec![], remembered: vec![], wake_word: None });
        send(&mut phone, &Up::Request { id: 1, machine: None, request: Request::Command(CommandKind::Compact { session: "s1".into() }) });
        let Down::Response { id: 1, ok: false, error: Some(e), .. } = recv(&mut phone) else { panic!("expected a refusal") };
        assert!(e.ends_with("has not allowed this Maya to control its sessions."), "{e}");
        assert!(counter.requests.lock().unwrap().is_empty());
        handle.mirror(vec![card("l1", "local")]);
        handle.set_mirror(&id, true).unwrap();
        assert!(matches!(recv(&mut phone), Down::Mirror { allowed: true, .. }));
        assert_eq!(handle.set_mirror("nobody", true).unwrap_err(), "That Maya is no longer paired.");
        handle.stop();
    }

    #[test]
    fn a_maya_that_reconnects_without_the_mirror_cap_gets_no_board_and_no_requests() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (ws, id, key, _) = pair_client_caps(&handle, port, "Pixel", &["mirror"]);
        drop(ws);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        assert!(handle.status().assistants.iter().any(|a| a.id == id && a.mirror), "the permission is still saved");
        let mut ws = connect_as(&handle, port, &key, "Pixel", &[]);
        assert!(matches!(recv(&mut ws), Down::Welcome { .. }));
        send(&mut ws, &Up::Request { id: 1, machine: None, request: Request::ListDirs });
        let Down::Response { id: 1, ok: false, error: Some(e), .. } = recv(&mut ws) else { panic!("expected a refusal") };
        assert!(e.ends_with("has not allowed this Maya to control its sessions."), "{e}");
        assert!(counter.requests.lock().unwrap().is_empty());
        handle.mirror(vec![card("l1", "local")]);
        send(&mut ws, &Up::Ping);
        assert_eq!(recv(&mut ws), Down::Pong, "no board came before the pong");
        handle.stop();
    }

    #[test]
    fn an_allowed_maya_s_requests_reach_the_app_off_the_connection_thread() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror"]);
        let main = main_name_of(&NetworkConfig::default());
        send(&mut phone, &Up::Request { id: 1, machine: None, request: Request::Command(CommandKind::Compact { session: "slow".into() }) });
        send(&mut phone, &Up::Ping);
        assert_eq!(recv(&mut phone), Down::Pong, "a slow request does not hold up the connection");
        assert_eq!(recv(&mut phone), Down::Response { id: 1, ok: true, error: None, data: Some(serde_json::json!(format!("{:?}", Request::Command(CommandKind::Compact { session: "slow".into() })))) });
        send(&mut phone, &Up::Request { id: 2, machine: Some(main.clone()), request: Request::ListDirs });
        assert!(matches!(recv(&mut phone), Down::Response { id: 2, ok: true, .. }));
        send(&mut phone, &Up::Request { id: 3, machine: Some("laptop".into()), request: Request::ListAgents });
        assert!(matches!(recv(&mut phone), Down::Response { id: 3, ok: true, .. }));
        let seen: Vec<Option<String>> = counter.requests.lock().unwrap().iter().map(|(m, _)| m.clone()).collect();
        assert_eq!(seen, [None, None, Some("laptop".to_string())], "the main's own name means the main");
        send(&mut phone, &Up::Request { id: 4, machine: None, request: Request::Command(CommandKind::Promote { list: vec![], summary: None, removed: vec![], version: 0, relay: None }) });
        assert_eq!(recv(&mut phone), Down::Response { id: 4, ok: false, error: Some("That cannot be requested.".into()), data: None });
        handle.stop();
    }

    #[test]
    fn a_phone_cannot_request_ask_brain() {
        let (handle, port) = test_server();
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror"]);
        send(&mut phone, &Up::Request { id: 4, machine: None, request: Request::Command(CommandKind::AskBrain { question: "q".into() }) });
        assert_eq!(recv(&mut phone), Down::Response { id: 4, ok: false, error: Some("That cannot be requested.".into()), data: None });
        handle.stop();
    }

    #[test]
    fn status_says_which_assistants_can_be_asked() {
        let (handle, port) = test_server();
        let (_a, ida, _) = pair_with_caps(&handle, port, "laptop", &[CAP_ASK_BRAIN]);
        let (_b, idb, _) = pair_with_caps(&handle, port, "nas", &[]);
        wait_until(|| handle.status().assistants.iter().filter(|a| a.connected).count() == 2);
        let st = handle.status().assistants;
        assert!(st.iter().find(|a| a.id == ida).unwrap().can_ask);
        assert!(!st.iter().find(|a| a.id == idb).unwrap().can_ask);
        handle.stop();
    }

    #[test]
    fn promote_refuses_a_maya_that_mirrors() {
        let (handle, port) = test_server();
        let (_phone, id, _, _) = pair_client_caps(&handle, port, "Pixel", &["follow", "lead", "mirror"]);
        wait_until(|| handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        assert_eq!(handle.promote(&id).err().as_deref(), Some("A phone cannot be the main."));
        let a = handle.status().assistants.into_iter().find(|a| a.id == id).expect("still paired");
        assert!(a.connected, "nothing was handed over");
        handle.stop();
    }

    #[test]
    fn promote_asks_for_a_summary_with_the_assistant_s_dormant_time_and_sends_it() {
        let (handle, port) = test_server();
        let (ch, g_id, me) = pair_client(&handle, port, "laptop");
        drop(ch);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.id == g_id && a.connected));
        let mut ws = connect(port);
        let noise = secure::connect(&mut ws, &me, &handle.public_key(), soon(), &|| false).unwrap();
        let mut g = Channel::new(ws, noise);
        let Up::Hello { protocol, app, name, hostname, platform, caps, .. } = hello_up("laptop", &["follow", "lead"]) else { panic!() };
        send(&mut g, &Up::Hello { protocol, app, name, hostname, platform, caps, brain_dormant_since: Some(77), terminals: None, group: None });
        assert!(matches!(recv(&mut g), Down::Welcome { .. }));
        let h = handle.clone();
        let asked = Arc::new(Mutex::new(None));
        let seen = asked.clone();
        let t = std::thread::spawn(move || {
            h.promote_with_summary(&g_id, |to| {
                *seen.lock().unwrap() = Some(to.clone());
                Some("User asked for #52.".into())
            })
        });
        let Down::Command { id: cmd, kind: CommandKind::Promote { summary, .. } } = recv(&mut g) else { panic!("expected promote") };
        assert_eq!(summary.as_deref(), Some("User asked for #52."));
        assert_eq!(*asked.lock().unwrap(), Some(HandoverTo { label: "laptop".into(), brain_dormant_since: Some(77) }));
        send(&mut g, &Up::Result { id: cmd, ok: true, error: None, data: Some(serde_json::json!({ "port": 5001 })) });
        assert!(t.join().unwrap().is_ok());
        handle.stop();
    }

    #[test]
    fn caps_show_as_can_lead_and_can_follow_while_connected() {
        let (handle, port) = test_server();
        let (ws, id, _) = pair_with_caps(&handle, port, "laptop", &["follow", "lead"]);
        wait_until(|| handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        let a = handle.status().assistants.into_iter().find(|a| a.id == id).unwrap();
        assert!(a.can_lead && a.can_follow);
        let json = serde_json::to_value(&a).unwrap();
        assert_eq!((json["canLead"].as_bool(), json["canFollow"].as_bool()), (Some(true), Some(true)));
        drop(ws);
        wait_until(|| !handle.status().assistants[0].connected);
        let a = &handle.status().assistants[0];
        assert!(!a.can_lead && !a.can_follow, "a disconnected Maya can do nothing");
        handle.stop();
    }

    #[test]
    fn promote_hands_the_keys_over_moves_followers_with_the_new_key_and_names_the_rest() {
        let (handle, port) = test_server();
        let (mut g, g_id, g_key) = pair_with_caps(&handle, port, "laptop", &["follow", "lead"]);
        let (mut b, b_id, b_key) = pair_with_caps(&handle, port, "mini", &["follow"]);
        let (_old, old_id, _) = pair_with_caps(&handle, port, "old", &[]);
        handle.open_pairing(crate::store::now_ms()).unwrap();
        let h = handle.clone();
        let t = std::thread::spawn(move || h.promote(&g_id));
        let Down::Command { id: cmd, kind: CommandKind::Promote { list, .. } } = recv(&mut g) else { panic!("expected promote") };
        assert!(handle.status().code.is_none(), "pairing closes for the handover");
        let key_of = |k: &Keypair| crate::net::identity::encode_key(&k.public);
        assert!(list.iter().all(|p| !p.key.is_empty()), "every entry carries its key");
        assert!(!encode(&list).contains("token"), "nothing secret is handed over");
        assert!(list.iter().any(|p| p.id == b_id && p.key == key_of(&b_key)), "B keeps its key");
        assert!(list.iter().any(|p| p.id == old_id));
        assert!(!list.iter().any(|p| p.key == key_of(&g_key)), "the new main is not in its own list");
        assert_eq!(list.last().unwrap().key, crate::net::identity::encode_key(&handle.public_key()), "the old main connects with its own key");
        send(&mut g, &Up::Result { id: cmd, ok: true, error: None, data: Some(serde_json::json!({ "port": 5001 })) });
        assert_eq!(recv(&mut b), Down::Move { host: "127.0.0.1".into(), port: 5001, key: key_of(&g_key) });
        let out = t.join().unwrap().unwrap();
        assert_eq!((out.host.as_str(), out.port), ("127.0.0.1", 5001));
        assert_eq!(out.main_key, key_of(&g_key), "the old main pins the new main's key");
        assert_eq!(out.moved, ["mini"]);
        assert_eq!(out.left_behind, ["old"], "a Maya without follow is not moved");
        assert!(!handle.status().assistants.iter().any(|a| a.id == b_id && a.connected), "a moved connection is closed");
        handle.stop();
    }

    #[test]
    fn promote_succeeds_when_the_relay_cannot_be_told() {
        let (handle, port) = test_server();
        let (mut g, g_id, _) = pair_with_caps(&handle, port, "laptop", &["follow", "lead"]);
        let _ = recv_group(&mut g);
        // Nothing listens there: the hand-over to the relay fails, the promotion stands.
        let info = crate::net::relay_proto::RelayInfo { address: "127.0.0.1:1".into(), account: "t".into() };
        handle.set_relay(Some(info.clone())).unwrap();
        let h = handle.clone();
        let t = std::thread::spawn(move || h.promote(&g_id));
        let cmd = loop {
            match recv(&mut g) {
                Down::Command { id, kind: CommandKind::Promote { relay, .. } } => {
                    assert_eq!(relay, Some(info.clone()), "the new main learns the relay");
                    break id;
                }
                Down::Group(_) => {}
                other => panic!("expected promote, got {other:?}"),
            }
        };
        send(&mut g, &Up::Result { id: cmd, ok: true, error: None, data: Some(serde_json::json!({ "port": 5001 })) });
        let out = t.join().unwrap().unwrap();
        assert_eq!(out.port, 5001);
        handle.stop();
    }

    #[test]
    fn promote_refuses_an_entry_without_a_key() {
        let (handle, port) = test_server();
        let (_g, g_id, _) = pair_with_caps(&handle, port, "laptop", &["follow", "lead"]);
        handle.shared.lock().unwrap().paired.iter_mut().for_each(|p| p.key.clear());
        assert_eq!(handle.promote(&g_id).unwrap_err(), "laptop has no key; pair it again.");
        assert!(!lock(&handle.shared).handover);
        handle.stop();
    }

    #[test]
    fn promote_refuses_a_second_handover_and_one_that_cannot_lead() {
        let (handle, port) = test_server();
        let (mut g, g_id, _) = pair_with_caps(&handle, port, "laptop", &["follow", "lead"]);
        let (_c, c_id, _) = pair_with_caps(&handle, port, "cli", &["follow"]);
        assert_eq!(handle.promote(&c_id).unwrap_err(), "cli cannot become a main.");
        let h = handle.clone();
        let first = std::thread::spawn(move || h.promote(&g_id));
        let Down::Command { id: cmd, .. } = recv(&mut g) else { panic!("expected promote") };
        assert_eq!(handle.promote(&c_id).unwrap_err(), "A handover is already running.");
        send(&mut g, &Up::Result { id: cmd, ok: false, error: Some("Could not listen on port 4127: in use".into()), data: None });
        assert_eq!(first.join().unwrap().unwrap_err(), "laptop could not become the main: Could not listen on port 4127: in use.");
        assert!(handle.status().assistants.iter().all(|a| a.connected), "a failed handover moves nobody");
        handle.stop();
    }

    #[test]
    fn a_promote_nobody_answers_says_so_and_moves_nobody() {
        let (handle, port) = test_server();
        let (mut g, g_id, _) = pair_with_caps(&handle, port, "laptop", &["follow", "lead"]);
        let (_b, _, _) = pair_with_caps(&handle, port, "mini", &["follow"]);
        let err = handle.promote_with_timeout(&g_id, Duration::from_millis(300)).unwrap_err();
        assert_eq!(err, "laptop did not answer; it may have become a main on its own. Check it before trying again.");
        assert!(matches!(recv(&mut g), Down::Command { kind: CommandKind::Promote { .. }, .. }));
        assert!(handle.status().assistants.iter().all(|a| a.connected));
        handle.stop();
    }

    #[test]
    fn a_promote_whose_assistant_disconnects_reads_like_one_nobody_answers() {
        let (handle, port) = test_server();
        let (mut g, g_id, _) = pair_with_caps(&handle, port, "laptop", &["follow", "lead"]);
        let h = handle.clone();
        let t = std::thread::spawn(move || h.promote_with_timeout(&g_id, Duration::from_secs(5)));
        assert!(matches!(recv(&mut g), Down::Command { kind: CommandKind::Promote { .. }, .. }));
        drop(g);
        assert_eq!(t.join().unwrap().unwrap_err(), "laptop did not answer; it may have become a main on its own. Check it before trying again.");
        handle.stop();
    }

    #[test]
    fn an_assistant_error_reaches_the_caller() {
        // What an older Maya sends back for a command it cannot decode.
        let (handle, port) = test_server();
        let (mut g, _, _) = pair_with_caps(&handle, port, "laptop", &["follow", "lead"]);
        let shared = handle.shared.clone();
        let t = std::thread::spawn(move || send_command_with(&shared, "laptop", CommandKind::Stop { session: "r1".into() }, Duration::from_secs(5)));
        let Down::Command { id: cmd, kind: CommandKind::Stop { .. } } = recv(&mut g) else { panic!("expected stop") };
        send(&mut g, &Up::Result { id: cmd, ok: false, error: Some("unknown variant `stop`".into()), data: None });
        assert_eq!(t.join().unwrap(), Err("unknown variant `stop`".to_string()));
        handle.stop();
    }

    #[test]
    fn pairing_stays_closed_during_a_handover() {
        let (handle, port) = test_server();
        let (mut g, g_id, _) = pair_with_caps(&handle, port, "laptop", &["follow", "lead"]);
        let h = handle.clone();
        let t = std::thread::spawn(move || h.promote(&g_id));
        let Down::Command { id: cmd, .. } = recv(&mut g) else { panic!("expected promote") };
        assert_eq!(handle.open_pairing(crate::store::now_ms()).unwrap_err(), "A handover is already running.");
        assert!(handle.status().code.is_none());
        send(&mut g, &Up::Result { id: cmd, ok: false, error: Some("no".into()), data: None });
        t.join().unwrap().unwrap_err();
        assert!(handle.open_pairing(crate::store::now_ms()).is_ok(), "pairing opens again once the handover ended");
        handle.stop();
    }

    #[test]
    fn a_handover_waits_for_a_pairing_that_is_still_in_flight() {
        let (handle, port) = test_server();
        let (_g, g_id, _) = pair_with_caps(&handle, port, "laptop", &["follow", "lead"]);
        assert!(lock(&handle.shared).pairings_in_flight.is_empty(), "a finished pairing is no longer in flight");
        // A machine past `record_pairing` but not yet registered: it would be
        // handed over without being moved.
        let (entry, previous, tomb) = lock(&handle.shared).record_pairing("a2V5", "10.0.0.9", "mini", "h", "macos", false);
        assert_eq!(handle.promote(&g_id).unwrap_err(), "A Maya is pairing right now; try again in a moment.");
        assert!(!lock(&handle.shared).handover, "a refused handover leaves no turn behind");
        lock(&handle.shared).undo_pairing(&entry.id, previous, tomb);
        assert!(lock(&handle.shared).pairings_in_flight.is_empty());
        handle.stop();
    }

    pub(crate) fn wait_until(mut f: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < end, "condition not met within 5 s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub(crate) fn card(id: &str, name: &str) -> Card {
        Card { session_id: id.into(), pid: 1, name: name.into(), cwd: "/x/p".into(), state: State::Idle, state_since: 0, snippet: "".into(), awaiting: None, has_inbox: true, harness: Harness::ClaudeCode, pr: None, context: None, machine: None, machine_address: None, machine_platform: None, terminal: None, stale: false, model: None, branch: None, brain: false, native: false, shell: false, usage: None, limits: None, status_line: None, live: false, transcript_size: None, config_dir: None }
    }

    #[test]
    fn pairs_snapshots_and_round_trips_a_command() {
        let (handle, port) = test_server();
        let (mut ws, id, key) = pair_client(&handle, port, "laptop");
        send(&mut ws, &Up::Board { cards: vec![card("r1", "remote")], dirs: vec!["proj".into()], agents: Some(vec![crate::agents::claude()]), remembered: None, custom_agents: None });
        wait_until(|| handle.shared.lock().unwrap().boards.iter().any(|b| b.machine == "laptop" && b.cards.len() == 1));
        assert_eq!(handle.boards().iter().find(|b| b.machine == "laptop").unwrap().agents.as_ref().unwrap().len(), 1);
        // A command from the main reaches the client and its result comes back.
        let shared = handle.shared.clone();
        let t = std::thread::spawn(move || send_command_with(&shared, "laptop", CommandKind::Compact { session: "r1".into() }, Duration::from_secs(5)));
        let Down::Command { id: cmd, kind } = recv(&mut ws) else { panic!("expected command") };
        assert_eq!(kind, CommandKind::Compact { session: "r1".into() });
        send(&mut ws, &Up::Result { id: cmd, ok: true, error: None, data: None });
        assert!(t.join().unwrap().is_ok());
        // Reconnect with the key: IK, no code, the same entry.
        drop(ws);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        let mut ws = connect_as(&handle, port, &key, "laptop", &[]);
        assert!(matches!(recv(&mut ws), Down::Welcome { .. }));
        assert_eq!(handle.status().assistants.len(), 1);
        handle.stop();
    }

    #[test]
    fn a_board_says_whether_its_maya_takes_worktrees() {
        let (handle, port) = test_server();
        let (mut new, _, _, _) = pair_client_caps(&handle, port, "new", &[CAP_WORKTREE]);
        let (mut old, _, _, _) = pair_client_caps(&handle, port, "old", &[]);
        send(&mut new, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        send(&mut old, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| handle.boards().len() == 2);
        let boards = handle.boards();
        assert!(boards.iter().find(|b| b.machine == "new").unwrap().worktrees);
        assert!(!boards.iter().find(|b| b.machine == "old").unwrap().worktrees);
        handle.stop();
    }

    #[test]
    fn a_boards_custom_agents_count_only_with_the_cap() {
        let (handle, port) = test_server();
        let (mut new, _, _, _) = pair_client_caps(&handle, port, "new", &[super::CAP_CUSTOM_AGENTS]);
        let (mut old, _, _, _) = pair_client_caps(&handle, port, "old", &[]);
        let max = crate::custom_agent::CustomAgent { id: "agent-1".into(), command: "claude-max".into(), kind: crate::model::Harness::ClaudeCode, config_dir: None };
        send(&mut new, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: Some(vec![max.clone()]) });
        send(&mut old, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: Some(vec![max.clone()]) });
        wait_until(|| handle.boards().len() == 2);
        let boards = handle.boards();
        assert_eq!(crate::net::merge::custom_agents_of(&boards, "new"), Some(vec![max]));
        assert_eq!(crate::net::merge::custom_agents_of(&boards, "old"), None, "no cap: it may not start one");
        handle.stop();
    }

    #[test]
    fn a_boards_custom_resume_counts_only_with_the_cap() {
        let (handle, port) = test_server();
        let (mut new, _, _, _) = pair_client_caps(&handle, port, "new", &[CAP_CUSTOM_RESUME]);
        let (mut old, _, _, _) = pair_client_caps(&handle, port, "old", &[]);
        send(&mut new, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        send(&mut old, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| handle.boards().len() == 2);
        let boards = handle.boards();
        assert!(crate::net::merge::custom_resume_of(&boards, "new"));
        assert!(!crate::net::merge::custom_resume_of(&boards, "old"), "no cap: it would resume from ~/.claude");
        handle.stop();
    }

    #[test]
    fn a_boards_images_counts_only_with_the_cap() {
        let (handle, port) = test_server();
        let (mut new, _, _, _) = pair_client_caps(&handle, port, "new", &[CAP_IMAGES]);
        let (mut old, _, _, _) = pair_client_caps(&handle, port, "old", &[]);
        send(&mut new, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        send(&mut old, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| handle.boards().len() == 2);
        let boards = handle.boards();
        assert!(crate::net::merge::images_of(&boards, "new"));
        assert!(!crate::net::merge::images_of(&boards, "old"), "no cap: it would not know the request");
        handle.stop();
    }

    #[test]
    fn a_phone_image_request_to_an_older_assistant_is_refused() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror"]);
        let (mut old, _, _, _) = pair_client_caps(&handle, port, "old", &[]);
        send(&mut old, &Up::Board { cards: vec![card("s9", "work")], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| handle.boards().len() == 1);
        let image = Request::Command(CommandKind::Image { session: "s9".into(), path: "/x/a.png".into() });
        send(&mut phone, &Up::Request { id: 7, machine: None, request: image });
        let Down::Response { id: 7, ok: false, error: Some(e), .. } = recv(&mut phone) else { panic!("expected a refusal") };
        assert!(e.contains(crate::net::routing::NO_IMAGES), "{e}");
        assert!(counter.requests.lock().unwrap().is_empty(), "nothing went on");
        handle.stop();
    }

    #[test]
    fn a_phone_replies_request_to_an_older_assistant_is_refused() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror"]);
        let (mut old, _, _, _) = pair_client_caps(&handle, port, "old", &[]);
        send(&mut old, &Up::Board { cards: vec![card("s9", "work")], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| handle.boards().len() == 1);
        let replies = Request::Command(CommandKind::Replies { session: "s9".into(), after: None });
        send(&mut phone, &Up::Request { id: 7, machine: None, request: replies });
        let Down::Response { id: 7, ok: false, error: Some(e), .. } = recv(&mut phone) else { panic!("expected a refusal") };
        assert!(e.contains(crate::net::routing::NO_REPLIES), "{e}");
        assert!(counter.requests.lock().unwrap().is_empty(), "nothing went on");
        handle.stop();
    }

    #[test]
    fn a_boards_replies_count_only_with_the_cap() {
        let (handle, port) = test_server();
        let (mut new, _, _, _) = pair_client_caps(&handle, port, "new", &[CAP_REPLIES]);
        let (mut old, _, _, _) = pair_client_caps(&handle, port, "old", &[]);
        send(&mut new, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        send(&mut old, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| handle.boards().len() == 2);
        let boards = handle.boards();
        assert!(crate::net::merge::replies_of(&boards, "new"));
        assert!(!crate::net::merge::replies_of(&boards, "old"));
        handle.stop();
    }

    #[test]
    fn an_unknown_key_is_told_it_was_removed_and_a_wrong_code_is_refused() {
        let (handle, port) = test_server();
        let mut ws = connect_as(&handle, port, &Keypair::generate(), "x", &[]);
        assert!(matches!(recv(&mut ws), Down::Bye { reason } if reason == "removed"), "unknown key");
        let (code, _) = handle.open_pairing(now_ms()).unwrap();
        let wrong = if code == "000000" { "111111" } else { "000000" };
        let mut raw = connect(port);
        assert_eq!(secure::pair(&mut raw, &Keypair::generate(), wrong, soon(), &|| false).unwrap_err(), secure::Fail::Refused(secure::WRONG_CODE_REASON.into()));
        let err = send_command_with(&handle.shared, "ghost", CommandKind::Compact { session: "r".into() }, Duration::from_millis(300)).unwrap_err();
        assert!(err.contains("not connected"), "{err}");
        handle.stop();
    }

    /// One pairing attempt with `code`; true when it was welcomed.
    fn try_code(port: u16, code: &str) -> bool {
        let mut raw = connect(port);
        let Ok((noise, _)) = secure::pair(&mut raw, &Keypair::generate(), code, soon(), &|| false) else { return false };
        let mut ch = Channel::new(raw, noise);
        send(&mut ch, &hello_up("guesser", &[]));
        let end = soon();
        loop {
            match ch.read() {
                Ok(Got::Text(t)) => return matches!(decode_down(&t), Ok(Down::Welcome { .. })),
                Ok(Got::Idle) if Instant::now() < end => {}
                _ => return false,
            }
        }
    }

    #[test]
    fn a_code_is_used_up_after_three_wrong_tries_from_any_address() {
        let (handle, port) = test_server();
        let (code, _) = handle.open_pairing(now_ms()).unwrap();
        let wrong = if code == "000000" { "111111" } else { "000000" };
        for _ in 0..3 {
            assert!(!try_code(port, wrong));
        }
        wait_until(|| handle.status().code_used_up);
        assert!(handle.status().code.is_none());
        // The address's lockout goes, so the refusal is the used-up code's.
        lock(&handle.shared).attempts = Attempts::default();
        assert_eq!(secure::pair(&mut connect(port), &Keypair::generate(), &code, soon(), &|| false).unwrap_err(), secure::Fail::Refused(secure::WRONG_CODE_REASON.into()), "the right code no longer works");
        handle.open_pairing(now_ms()).unwrap();
        assert!(!handle.status().code_used_up, "a new code clears it");
        handle.stop();
    }

    #[test]
    fn an_abandoned_pairing_uses_a_try() {
        let (handle, port) = test_server();
        handle.open_pairing(now_ms()).unwrap();
        for _ in 0..3 {
            let mut raw = connect(port);
            // SPAKE2's first message, then gone.
            let (_, ours) = spake2::Spake2::<spake2::Ed25519Group>::start_a(&spake2::Password::new(b"123456"), &spake2::Identity::new(b"maya-join"), &spake2::Identity::new(b"maya-main"));
            let mut first = vec![secure::MODE_PAIR];
            first.extend(ours);
            raw.send(Message::binary(first)).unwrap();
            let _ = raw.read();
            drop(raw);
        }
        wait_until(|| handle.status().code_used_up);
        handle.stop();
    }

    #[test]
    fn two_joiners_with_the_right_code_pair_one_machine() {
        let (handle, port) = test_server();
        let (code, _) = handle.open_pairing(now_ms()).unwrap();
        let mut a = connect(port);
        let mut b = connect(port);
        let (na, _) = secure::pair(&mut a, &Keypair::generate(), &code, soon(), &|| false).unwrap();
        let (nb, _) = secure::pair(&mut b, &Keypair::generate(), &code, soon(), &|| false).unwrap();
        let (mut a, mut b) = (Channel::new(a, na), Channel::new(b, nb));
        send(&mut a, &hello_up("first", &[]));
        assert!(matches!(recv(&mut a), Down::Welcome { .. }));
        send(&mut b, &hello_up("second", &[]));
        assert!(matches!(recv(&mut b), Down::Bye { reason } if reason == secure::WRONG_CODE_REASON));
        assert_eq!(handle.status().assistants.len(), 1);
        handle.stop();
    }

    #[test]
    fn a_protocol_1_maya_is_answered_in_plain_text_that_it_can_show() {
        let (handle, port) = test_server();
        let mut raw = connect(port);
        raw.send(Message::text(r#"{"type":"hello","protocol":1,"app":"0.21.0","name":"old","hostname":"h","platform":"macos"}"#)).unwrap();
        let reason = loop {
            match raw.read().unwrap() {
                Message::Text(t) => break decode_down(&t).unwrap(),
                _ => continue,
            }
        };
        assert_eq!(reason, Down::Bye { reason: "protocol".into() });
        handle.stop();
    }

    #[test]
    fn garbage_disconnects_lockouts_removal_and_stop() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut ws, id, key) = pair_client(&handle, port, "desk");
        // Saved once `welcome` is out, which the client may read first.
        wait_until(|| counter.paired.load(Ordering::SeqCst) == 1);
        assert!(handle.status().code.is_none(), "a code pairs one assistant");
        // Sealed garbage is skipped; the next good message still lands.
        ws.send("not json").unwrap();
        ws.send(r#"{"type":"dance"}"#).unwrap();
        send(&mut ws, &Up::Ping);
        assert_eq!(recv(&mut ws), Down::Pong);
        send(&mut ws, &Up::Board { cards: vec![card("r1", "x")], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| handle.boards().iter().any(|b| b.machine == "desk" && b.connected));
        assert!(counter.boards.load(Ordering::SeqCst) >= 1);
        // A command in flight fails when its assistant goes away, and the
        // board greys: a frame that is not sealed ends the connection.
        let shared = handle.shared.clone();
        let t = std::thread::spawn(move || send_command_with(&shared, "desk", CommandKind::Compact { session: "r1".into() }, Duration::from_secs(5)));
        assert!(matches!(recv(&mut ws), Down::Command { .. }));
        ws.ws.send(Message::binary(vec![1, 2, 3])).unwrap();
        let err = t.join().unwrap().unwrap_err();
        assert_eq!(err, "desk disconnected before answering.");
        wait_until(|| handle.boards().iter().any(|b| b.machine == "desk" && !b.connected));
        assert!(!handle.status().assistants[0].connected);
        drop(ws);
        // Three wrong tries lock the address out, even with a new code after.
        let (code, _) = handle.open_pairing(now_ms()).unwrap();
        let wrong = if code == "000000" { "111111" } else { "000000" };
        for _ in 0..3 {
            assert!(!try_code(port, wrong));
        }
        wait_until(|| handle.status().code_used_up);
        let (new_code, _) = handle.open_pairing(now_ms()).unwrap();
        assert_eq!(secure::pair(&mut connect(port), &Keypair::generate(), &new_code, soon(), &|| false).unwrap_err(), secure::Fail::Refused("too many attempts".into()));
        // Removal says bye, drops the cards, and the key no longer opens a connection.
        let mut ws = connect_as(&handle, port, &key, "desk", &[]);
        assert!(matches!(recv(&mut ws), Down::Welcome { .. }));
        handle.remove_assistant(&id).unwrap();
        assert!(matches!(recv(&mut ws), Down::Bye { reason } if reason == "removed"));
        assert!(handle.boards().is_empty());
        assert!(handle.status().assistants.is_empty());
        assert!(counter.saved.lock().unwrap().is_empty(), "the removal is saved");
        let mut again = connect_as(&handle, port, &key, "desk", &[]);
        assert!(matches!(recv(&mut again), Down::Bye { reason } if reason == "removed"));
        // Stop closes live connections and frees the port.
        let (mut live, _, _) = {
            // The lockout is per address, so pair through a fresh server.
            let (h2, p2) = test_server();
            let c = pair_client(&h2, p2, "other");
            h2.stop();
            wait_until(|| TcpStream::connect(("127.0.0.1", p2)).is_err());
            c
        };
        let closed = loop {
            match live.read() {
                Ok(Got::Closed) | Err(_) => break true,
                Ok(Got::Idle) => break false,
                Ok(_) => continue,
            }
        };
        assert!(closed, "the connection closes when the server stops");
        handle.stop();
        wait_until(|| TcpStream::connect(("127.0.0.1", port)).is_err());
    }

    #[test]
    fn a_maya_pairing_again_with_its_key_keeps_its_entry() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let me = Keypair::generate();
        let (ws, first, _) = pair_as(&handle, port, &me, "desk", &[]);
        drop(ws);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.connected));
        let (_ws, again, _) = pair_as(&handle, port, &me, "desk2", &[]);
        assert_eq!(again, first, "the same key: the same entry");
        assert_eq!(handle.status().assistants.len(), 1);
        assert_eq!(handle.status().assistants[0].name, "desk2", "names follow the machine");
        handle.stop();
    }

    #[test]
    fn two_mayas_at_one_address_are_two_entries_and_equal_names_carry_it() {
        let (handle, port) = test_server();
        let (_a, a, _) = pair_client(&handle, port, "laptop");
        let (_b, b, _) = pair_client(&handle, port, "laptop");
        assert_ne!(a, b);
        let names: Vec<String> = handle.status().assistants.iter().map(|s| s.name.clone()).collect();
        assert!(names.iter().all(|n| n.contains("127.0.0.1")), "{names:?}");
        handle.stop();
    }

    #[test]
    fn a_server_keeps_the_groups_relay_through_stored_wire_and_set_group() {
        let info = crate::net::relay_proto::RelayInfo { address: "r:1".into(), account: "a".into() };
        let mut s = Server::new(GroupCopy { version: 2, relay: Some(info.clone()), ..Default::default() }, group::me(&NetworkConfig::default(), "bWFpbg=="), "desk".into());
        assert_eq!(s.stored().relay, Some(info.clone()));
        assert_eq!(s.wire().relay, Some(info.clone()));
        let other = crate::net::relay_proto::RelayInfo { address: "r:2".into(), account: "b".into() };
        s.set_group(GroupCopy { version: 3, relay: Some(other.clone()), ..Default::default() });
        assert_eq!(s.stored().relay, Some(other));
        s.set_group(GroupCopy { version: 4, ..Default::default() });
        assert_eq!(s.wire().relay, None);
    }

    #[test]
    fn a_pairing_finds_the_machine_by_its_key_and_an_undo_gives_the_entry_back() {
        let mut s = Server::new(GroupCopy::default(), group::me(&NetworkConfig::default(), "bWFpbg=="), "desk".into());
        let (first, previous, _) = s.record_pairing("a2V5", "192.168.55.70", "Gnowee", "TKC-0176", "macos", false);
        assert!(previous.is_none());
        s.by_id.insert(first.id.clone(), RemoteBoard { machine: String::new(), hostname: String::new(), platform: String::new(), address: String::new(), cards: vec![card("r1", "x")], dirs: vec![], agents: None, remembered: None, worktrees: false, terminals: false, terminal_choices: None, commands: None, received_at: 0, connected: false, custom_agents: None, custom_resume: false, images: false, replies: false, routines: None });
        // The same key from another address: the same machine, at its new address.
        let (second, previous, _) = s.record_pairing("a2V5", "192.168.55.80", "Gnowee", "TKC-0176", "macos", false);
        assert_eq!(previous.as_ref(), Some(&first));
        assert_eq!(second.id, first.id);
        assert_eq!(second.address, "192.168.55.80");
        assert_eq!(s.paired.len(), 1);
        assert!(s.by_id.is_empty(), "its old board is dropped");
        // Another key from the same address is another machine.
        let (other, previous, _) = s.record_pairing("b3RoZXI=", "192.168.55.80", "Gnowee", "TKC-0199", "macos", false);
        assert!(previous.is_none());
        assert_ne!(other.id, first.id);
        let names: Vec<String> = s.status(0).assistants.into_iter().map(|a| a.name).collect();
        assert_eq!(names, ["Gnowee (192.168.55.80)", "Gnowee (192.168.55.80)"]);
        // A connection brings the entry up to date: a new address, a new name.
        s.refresh_entry(&first.id, Some("192.168.55.81"), "Gnowee", "TKC-0176", "macos", 7);
        assert_eq!((s.paired[0].address.as_str(), s.paired[0].last_seen), ("192.168.55.81", Some(7)));
        // A pairing the Maya never completed is taken back.
        s.undo_pairing(&other.id, None, None);
        assert_eq!(s.paired.len(), 1);
        let (again, previous, tomb) = s.record_pairing("a2V5", "192.168.55.90", "Renamed", "TKC-0176", "macos", false);
        s.undo_pairing(&again.id, previous, tomb);
        assert_eq!((s.paired[0].name.as_str(), s.paired[0].address.as_str()), ("Gnowee", "192.168.55.81"), "an entry paired again gets its old self back");
    }

    #[test]
    fn a_first_board_is_quiet_but_a_reconnect_announces_what_began_while_away() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let state = |id: &str, state: State, since: u64| Card { state, state_since: since, ..card(id, "x") };
        let (mut ws, _, key) = pair_client(&handle, port, "desk");
        // Open when it paired: an ask and a finished turn. Nothing is announced.
        send(&mut ws, &Up::Board { cards: vec![state("r1", State::Awaiting, 100), state("r2", State::Completed, 100)], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| handle.boards().iter().any(|b| b.cards.len() == 2));
        // A new ask after that is announced, and only it.
        send(&mut ws, &Up::Board { cards: vec![state("r1", State::Awaiting, 100), state("r2", State::Completed, 100), state("r3", State::Awaiting, 200)], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| !counter.announced.lock().unwrap().is_empty());
        assert_eq!(*counter.announced.lock().unwrap(), ["r3"]);
        // It drops; while it is away r1 asks something new and r2 finishes again.
        drop(ws);
        wait_until(|| handle.status().assistants.iter().all(|a| !a.connected));
        let mut ws = connect_as(&handle, port, &key, "desk", &[]);
        assert!(matches!(recv(&mut ws), Down::Welcome { .. }));
        // The main still holds its board, so the reconnect's first board is news.
        send(&mut ws, &Up::Board { cards: vec![state("r1", State::Awaiting, 300), state("r2", State::Completed, 300), state("r3", State::Awaiting, 200)], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| counter.announced.lock().unwrap().len() == 3);
        assert_eq!(*counter.announced.lock().unwrap(), ["r3", "r1", "r2"], "what began while away is announced; r3 is not repeated");
        handle.stop();
    }

    #[test]
    fn a_main_started_afresh_is_quiet_about_a_known_assistants_first_board() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (ws, _, key) = pair_client(&handle, port, "desk");
        drop(ws);
        wait_until(|| handle.status().assistants.iter().all(|a| !a.connected));
        handle.stop();
        // A new run of the main, with its key: the assistant is paired but no board is held yet.
        let saved = handle.shared.lock().unwrap().paired.clone();
        let counter = Arc::new(Counter::default());
        let restarted = start_with(counter.clone(), Arc::new(Mutex::new(NetworkConfig { assistants: saved, ..Default::default() })), 0, handle.ctx.identity.clone()).unwrap();
        let _ = counter.server.set(restarted.shared.clone());
        let mut ws = connect_as(&restarted, restarted.port(), &key, "desk", &[]);
        assert!(matches!(recv(&mut ws), Down::Welcome { .. }));
        send(&mut ws, &Up::Board { cards: vec![Card { state: State::Awaiting, state_since: 100, ..card("r1", "x") }], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| restarted.boards().iter().any(|b| b.cards.len() == 1));
        send(&mut ws, &Up::Board { cards: vec![Card { state: State::Awaiting, state_since: 100, ..card("r1", "x") }, Card { state: State::Awaiting, state_since: 200, ..card("r2", "x") }], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| !counter.announced.lock().unwrap().is_empty());
        assert_eq!(*counter.announced.lock().unwrap(), ["r2"]);
        restarted.stop();
    }

    /// Closes `ws` with a reset rather than a FIN, so the main's next write fails.
    #[cfg(windows)]
    fn reset(ws: Client) {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{setsockopt, LINGER, SOL_SOCKET, SO_LINGER};
        let MaybeTlsStream::Plain(s) = ws.ws.get_ref() else { panic!("plain socket") };
        let linger = LINGER { l_onoff: 1, l_linger: 0 };
        // SAFETY: a valid socket, and a linger struct of the size given.
        let rc = unsafe { setsockopt(s.as_raw_socket() as usize, SOL_SOCKET, SO_LINGER, &linger as *const _ as *const u8, std::mem::size_of::<LINGER>() as i32) };
        assert_eq!(rc, 0);
        drop(ws);
    }

    /// Closes `ws` with a reset rather than a FIN, so the main's next write fails.
    #[cfg(unix)]
    fn reset(ws: Client) {
        use std::os::fd::AsRawFd;
        let MaybeTlsStream::Plain(s) = ws.ws.get_ref() else { panic!("plain socket") };
        let linger = libc::linger { l_onoff: 1, l_linger: 0 };
        // SAFETY: a valid socket, and a linger struct of the size given.
        let rc = unsafe { libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, &linger as *const _ as *const libc::c_void, std::mem::size_of::<libc::linger>() as libc::socklen_t) };
        assert_eq!(rc, 0);
        drop(ws);
    }

    #[test]
    fn an_assistant_gone_right_after_its_hello_leaves_no_entry() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (code, _) = handle.open_pairing(now_ms()).unwrap();
        let mut raw = connect(port);
        let (noise, _) = secure::pair(&mut raw, &Keypair::generate(), &code, soon(), &|| false).unwrap();
        let mut ch = Channel::new(raw, noise);
        // `hello`, then the socket goes.
        ch.write(&encode(&hello_up("ghost", &[]))).unwrap();
        ch.flush().unwrap();
        reset(ch);
        wait_until(|| handle.ctx.live.load(Ordering::SeqCst) == 0);
        let status = handle.status();
        assert!(status.assistants.iter().all(|a| !a.connected), "a Maya that is gone is never left connected");
        // Only macOS reliably fails the main's one `welcome` write after the
        // reset. Linux may take that write into the socket buffer (the error
        // shows on a later write) and keep a disconnected entry, which the
        // same key pairing again reuses; Windows may discard the `hello`
        // unread, leaving the code open. Both are as safe.
        if cfg!(target_os = "macos") {
            assert!(status.assistants.is_empty(), "no paired entry is left behind");
            // Saved just before `welcome`, then taken back when `welcome` could not be sent.
            assert!(counter.saved.lock().unwrap().is_empty(), "the saved list does not keep it");
            assert!(status.code.is_none(), "the main read the hello and paired, then took the pairing back");
        }
        handle.stop();
    }

    #[test]
    fn the_paired_list_is_saved_under_the_server_lock_so_no_older_snapshot_wins() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let reconnect = |key: &Keypair| {
            let mut ws = connect_as(&handle, port, key, "desk", &[]);
            assert!(matches!(recv(&mut ws), Down::Welcome { .. }));
            ws
        };
        // Every kind of save: a pairing, a disconnect, a connect, a removal.
        let (desk, id, key) = pair_client(&handle, port, "desk");
        let (_twin, twin, _) = pair_client(&handle, port, "twin");
        wait_until(|| counter.paired.load(Ordering::SeqCst) == 2);
        drop(desk);
        wait_until(|| counter.saved.lock().unwrap().iter().any(|a| a.id == id && a.last_seen.is_some()) && !handle.status().assistants[0].connected);
        let desk = reconnect(&key);
        handle.remove_assistant(&twin).unwrap();
        drop(desk);
        wait_until(|| handle.status().assistants.iter().all(|a| !a.connected));
        // Each save was made with the lock held, so saves land in the order
        // the list changed and the last one is the current list.
        assert_eq!(counter.saves_outside_lock.load(Ordering::SeqCst), 0, "every save is made under the server lock");
        let ids = |l: &[crate::config::PairedAssistant]| l.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
        wait_until(|| ids(&counter.saved.lock().unwrap()) == ids(&handle.shared.lock().unwrap().paired));
        assert_eq!(ids(&counter.saved.lock().unwrap()), [id]);
        handle.stop();
    }

    #[test]
    fn when_an_assistant_was_last_seen_is_saved_and_shown_after_a_restart() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (ws, id, _) = pair_client(&handle, port, "desk");
        drop(ws);
        wait_until(|| !handle.status().assistants[0].connected && counter.saved.lock().unwrap().iter().any(|p| p.id == id && p.last_seen.is_some()));
        let saved = counter.saved.lock().unwrap().clone();
        assert_eq!(handle.status().assistants[0].last_seen, saved[0].last_seen);
        handle.stop();
        let restarted = start_with(Arc::new(Counter::default()), Arc::new(Mutex::new(NetworkConfig { assistants: saved.clone(), ..Default::default() })), 0, Arc::new(Keypair::generate())).unwrap();
        let status = restarted.status();
        assert!(!status.assistants[0].connected);
        assert_eq!(status.assistants[0].last_seen, saved[0].last_seen, "a restarted main still says when it last saw it");
        restarted.stop();
    }

    #[test]
    fn a_version_mismatch_and_an_unreadable_board_are_noted_and_the_last_good_board_kept() {
        let (handle, port) = test_server();
        // The test clients say they run Maya "t".
        let (mut ws, id, _) = pair_client(&handle, port, "desk");
        let note = |handle: &ServerHandle| handle.status().assistants.iter().find(|a| a.id == id).unwrap().note.clone();
        let ours = env!("CARGO_PKG_VERSION");
        assert_eq!(note(&handle), Some(format!("runs Maya t; this Mac runs {ours}")));
        send(&mut ws, &Up::Board { cards: vec![card("r1", "x")], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| handle.boards().iter().any(|b| b.cards.len() == 1));
        // A newer Maya's board: a card state this version does not know. (An
        // unknown harness is readable since 0.11.0: it decodes to Other.)
        let mut future = serde_json::to_value(Up::Board { cards: vec![card("r2", "y")], dirs: vec![], agents: None, remembered: None, custom_agents: None }).unwrap();
        future["cards"][0]["state"] = "future-state".into();
        ws.send(&future.to_string()).unwrap();
        wait_until(|| note(&handle).is_some_and(|n| n.ends_with(UNREADABLE_BOARD)));
        assert_eq!(note(&handle).unwrap(), format!("runs Maya t; this Mac runs {ours}; {UNREADABLE_BOARD}"));
        assert_eq!(handle.boards()[0].cards[0].session_id, "r1", "the last good board stays");
        // It stays fresh too: the assistant is alive, only its board is unreadable.
        {
            let mut s = handle.shared.lock().unwrap();
            s.by_id.get_mut(&id).unwrap().received_at = 1;
            s.sync_boards();
        }
        ws.send(&future.to_string()).unwrap();
        wait_until(|| handle.boards()[0].received_at > 1);
        let cards = super::super::merge::merged(vec![], &handle.boards(), now_ms());
        assert_eq!(cards.len(), 1);
        assert!(!cards[0].stale, "the kept cards stay un-stale while the note explains why they do not change");
        assert!(note(&handle).unwrap().ends_with(UNREADABLE_BOARD));
        // A readable board clears the note.
        send(&mut ws, &Up::Board { cards: vec![card("r3", "z")], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| note(&handle).is_some_and(|n| !n.contains(UNREADABLE_BOARD)));
        // The same version says nothing.
        let (code, _) = handle.open_pairing(now_ms()).unwrap();
        let twin_key = Keypair::generate();
        let mut raw = connect(port);
        let (noise, _) = secure::pair(&mut raw, &twin_key, &code, soon(), &|| false).unwrap();
        let mut same = Channel::new(raw, noise);
        send(&mut same, &Up::Hello { protocol: PROTOCOL, app: ours.into(), name: "twin".into(), hostname: "h2".into(), platform: "macos".into(), caps: vec![], brain_dormant_since: None, terminals: None, group: None });
        assert!(matches!(recv(&mut same), Down::Welcome { .. }));
        let twin = lock(&handle.shared).paired.iter().find(|p| p.key == crate::net::identity::encode_key(&twin_key.public)).unwrap().id.clone();
        assert_eq!(handle.status().assistants.iter().find(|a| a.id == twin).unwrap().note, None);
        handle.stop();
    }

    #[test]
    fn only_an_unreadable_board_is_worth_a_note() {
        assert!(unreadable_board(r#"{"type":"board","cards":[{"harness":"future"}],"dirs":[]}"#));
        assert!(!unreadable_board(r#"{"type":"dance"}"#));
        assert!(!unreadable_board("not json"));
    }

    #[test]
    fn strangers_in_their_handshake_cannot_take_every_slot() {
        let (handle, port) = test_server();
        let (desk, _, key) = pair_client(&handle, port, "desk");
        let in_handshake = |handle: &ServerHandle| handle.ctx.pre_auth.lock().unwrap().total;
        wait_until(|| in_handshake(&handle) == 0);
        // Two sockets from this address that never even start the WebSocket handshake.
        let strangers: Vec<TcpStream> = (0..MAX_PRE_AUTH_PER_ADDRESS).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
        wait_until(|| in_handshake(&handle) == MAX_PRE_AUTH_PER_ADDRESS);
        assert!(tungstenite::connect(format!("ws://127.0.0.1:{port}/")).is_err(), "a third from the same address is closed at once");
        assert!(handle.status().assistants[0].connected, "an assistant through welcome holds no slot");
        drop(strangers);
        wait_until(|| in_handshake(&handle) == 0);
        // The assistant reconnects with its key, and is through welcome.
        drop(desk);
        wait_until(|| !handle.status().assistants[0].connected);
        let mut ws = connect_as(&handle, port, &key, "desk", &[]);
        assert!(matches!(recv(&mut ws), Down::Welcome { .. }));
        wait_until(|| in_handshake(&handle) == 0);
        assert_eq!(handle.ctx.live.load(Ordering::SeqCst), 1);
        handle.stop();
    }

    #[test]
    fn handshake_slots_cap_each_address_and_all_of_them() {
        let ip = |n: u8| Source::Address(IpAddr::from([10, 0, 0, n]));
        let mut slots = HandshakeSlots::default();
        assert!(slots.take(&ip(1)).is_ok() && slots.take(&ip(1)).is_ok());
        assert!(slots.take(&ip(1)).is_err(), "a third from one address");
        for n in 2..=(MAX_PRE_AUTH as u8 - 1) {
            assert!(slots.take(&ip(n)).is_ok());
        }
        assert_eq!(slots.total, MAX_PRE_AUTH);
        assert!(slots.take(&ip(100)).is_err(), "a ninth from anywhere");
        slots.release(&ip(1));
        assert!(slots.take(&ip(100)).is_ok(), "a freed slot is free for anyone");
        for n in [1, 100] {
            slots.release(&ip(n));
        }
        for n in 2..=(MAX_PRE_AUTH as u8 - 1) {
            slots.release(&ip(n));
        }
        assert_eq!(slots.total, 0);
        assert!(slots.by_address.is_empty(), "addresses with no slot are forgotten");
    }

    #[test]
    fn devices_through_the_relay_are_capped_per_key_and_count_toward_all() {
        let key = |k: &str| Source::Relayed(k.into());
        let mut slots = HandshakeSlots::default();
        assert!(slots.take(&key("a")).is_ok() && slots.take(&key("a")).is_ok());
        assert_eq!(slots.take(&key("a")), Err("too many connections from this key still in their handshake"));
        assert!(slots.take(&key("b")).is_ok(), "another key has its own");
        assert!(slots.take(&Source::Address(IpAddr::from([10, 0, 0, 1]))).is_ok(), "the LAN is apart");
        assert_eq!(slots.total, 4);
        slots.release(&key("a"));
        assert!(slots.take(&key("a")).is_ok());
        assert_eq!(key("QUJDREVGR0hJSktM").who(), "relay:QUJDREVG");
        assert_eq!(key("QUJD\n").who(), "relay:QUJD", "no control characters reach the log");
        assert_eq!(key("QUJD").address(), None, "an entry keeps its LAN address");
    }

    #[test]
    fn the_relay_cannot_take_the_slots_the_lan_needs() {
        let key = |n: usize| Source::Relayed(format!("key{n}"));
        let mut slots = HandshakeSlots::default();
        for n in 0..MAX_PRE_AUTH_RELAYED {
            assert!(slots.take(&key(n)).is_ok(), "relayed {n}");
        }
        assert_eq!(slots.take(&key(99)), Err("too many connections through the relay still in their handshake"));
        let lan = Source::Address(IpAddr::from([10, 0, 0, 1]));
        assert!(slots.take(&lan).is_ok(), "the LAN still gets a slot");
        assert_eq!(slots.take(&key(99)), Err("too many connections through the relay still in their handshake"), "a further relayed one is still refused");
        slots.release(&key(0));
        assert!(slots.take(&key(99)).is_ok(), "a freed relayed slot is free again");
        assert_eq!(slots.relayed, MAX_PRE_AUTH_RELAYED);
    }

    #[test]
    fn a_busy_port_is_an_error_that_names_the_port() {
        let taken = std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        let Err(err) = start_with(Arc::new(Counter::default()), Arc::new(Mutex::new(NetworkConfig::default())), port, Arc::new(Keypair::generate())) else { panic!("the port is taken") };
        assert!(err.starts_with(&format!("Could not listen on port {port}: ")) && err.ends_with("Choose another port."), "{err}");
    }

    #[test]
    fn frames_are_small_until_welcome_and_large_after() {
        let (handle, port) = test_server();
        let mut ws = connect(port);
        ws.send(Message::text("x".repeat(PRE_AUTH_FRAME + 1))).unwrap();
        let refused = loop {
            match ws.read() {
                Ok(Message::Text(_)) => break false,
                Ok(Message::Close(_)) => break true,
                Ok(_) => continue,
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => break false,
                Err(_) => break true,
            }
        };
        assert!(refused, "an oversized frame before hello closes the connection");
        let (mut ws, _, _) = pair_client(&handle, port, "desk");
        let mut big = card("r1", "x");
        big.snippet = "y".repeat(4 * PRE_AUTH_FRAME);
        send(&mut ws, &Up::Board { cards: vec![big], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| handle.boards().iter().any(|b| b.cards.len() == 1));
        handle.stop();
    }

    /// The client's executor: records each command and serves one card.
    #[derive(Default)]
    pub(crate) struct FakeExec {
        pub(crate) kinds: Mutex<Vec<CommandKind>>,
    }

    impl client::Executor for FakeExec {
        fn execute(&self, kind: CommandKind) -> Result<Option<Value>, String> {
            self.kinds.lock().unwrap().push(kind);
            Ok(None)
        }
        fn board(&self) -> (Vec<Card>, Vec<String>) {
            (vec![card("r1", "remote")], vec!["proj".into()])
        }
    }

    /// What the client tells the app.
    #[derive(Default)]
    pub(crate) struct FakeClientNotify {
        main: Mutex<Option<String>>,
        /// The main's key, as pairing learned it.
        key: Mutex<Option<String>>,
        errors: Mutex<Vec<String>>,
        removed: AtomicUsize,
        groups: Mutex<Vec<super::group::GroupCopy>>,
    }

    impl client::ClientNotify for FakeClientNotify {
        fn paired(&self, main_key: &str) {
            *self.key.lock().unwrap() = Some(main_key.into());
        }
        fn connected(&self, main_name: &str) {
            *self.main.lock().unwrap() = Some(main_name.into());
        }
        fn disconnected(&self, error: &str) {
            self.errors.lock().unwrap().push(error.into());
        }
        fn removed(&self) {
            self.removed.fetch_add(1, Ordering::SeqCst);
        }
        fn group(&self, group: super::group::GroupCopy, _from: &str) {
            self.groups.lock().unwrap().push(group);
        }
    }

    /// A client-side notifier that records `moved` and answers `promoted`.
    #[derive(Default)]
    struct Leader {
        caps: Vec<String>,
        moved: Mutex<Option<(String, u16, String)>>,
        promoted: Mutex<Option<Vec<crate::config::PairedAssistant>>>,
        promote_result: Mutex<Option<Result<u16, String>>>,
        disconnects: Mutex<Vec<String>>,
        groups: Mutex<Vec<super::group::GroupCopy>>,
    }

    impl client::ClientNotify for Leader {
        fn group(&self, group: super::group::GroupCopy, _from: &str) {
            self.groups.lock().unwrap().push(group);
        }
        fn paired(&self, _: &str) {}
        fn connected(&self, _: &str) {}
        fn disconnected(&self, e: &str) {
            self.disconnects.lock().unwrap().push(e.into());
        }
        fn removed(&self) {}
        fn caps(&self) -> Vec<String> {
            self.caps.clone()
        }
        fn promoted(&self, group: super::group::GroupCopy, _summary: Option<String>) -> Result<u16, String> {
            *self.promoted.lock().unwrap() = Some(group.members);
            self.promote_result.lock().unwrap().clone().unwrap_or(Ok(6000))
        }
        fn moved(&self, host: &str, port: u16, key: &str) -> Result<(), String> {
            *self.moved.lock().unwrap() = Some((host.into(), port, key.into()));
            Ok(())
        }
    }

    struct NoSessions;
    impl client::Executor for NoSessions {
        fn execute(&self, _: CommandKind) -> Result<Option<Value>, String> {
            Err("no".into())
        }
        fn board(&self) -> (Vec<Card>, Vec<String>) {
            (vec![], vec![])
        }
    }

    pub(crate) fn assistant_config(port: u16, main: &ServerHandle) -> NetworkConfig {
        NetworkConfig { role: NetworkRole::Assistant, main_host: "127.0.0.1".into(), main_port: port, main_key: crate::net::identity::encode_key(&main.public_key()), ..Default::default() }
    }

    #[test]
    fn a_client_says_its_caps_opens_promote_answers_with_its_port_and_ends() {
        let (handle, port) = test_server();
        let (ws, id, key) = pair_client(&handle, port, "laptop");
        drop(ws);
        wait_until(|| !handle.status().assistants[0].connected);
        let notify = Arc::new(Leader { caps: vec!["follow".into(), "lead".into()], ..Default::default() });
        let (config, n, stop, k) = (assistant_config(port, &handle), notify.clone(), Arc::new(AtomicBool::new(false)), key.clone());
        let s = stop.clone();
        let run = std::thread::spawn(move || client::run_once(&config, &k, Arc::new(NoSessions), n, &s, None));
        wait_until(|| handle.status().assistants[0].can_lead);
        let out = handle.promote(&id).unwrap();
        assert_eq!(out.port, 6000, "the port the new main gave");
        assert_eq!(out.main_key, crate::net::identity::encode_key(&key.public), "the promoted Maya's own key");
        assert_eq!(notify.promoted.lock().unwrap().as_ref().unwrap().last().unwrap().key, crate::net::identity::encode_key(&handle.public_key()));
        assert_eq!(run.join().unwrap(), Ok(()), "a promoted client ends without an error");
        assert!(notify.disconnects.lock().unwrap().is_empty());
        handle.stop();
    }

    #[test]
    fn a_client_that_cannot_become_the_main_says_why_and_stays() {
        let (handle, port) = test_server();
        let (ws, id, key) = pair_client(&handle, port, "laptop");
        drop(ws);
        wait_until(|| !handle.status().assistants[0].connected);
        let notify = Arc::new(Leader { caps: vec!["follow".into(), "lead".into()], promote_result: Mutex::new(Some(Err("Could not listen on port 6000: in use".into()))), ..Default::default() });
        let (config, n, stop) = (NetworkConfig { name: "laptop".into(), ..assistant_config(port, &handle) }, notify.clone(), Arc::new(AtomicBool::new(false)));
        let s = stop.clone();
        let run = std::thread::spawn(move || client::run_once(&config, &key, Arc::new(NoSessions), n, &s, None));
        wait_until(|| handle.status().assistants[0].can_lead);
        assert_eq!(handle.promote(&id).unwrap_err(), "laptop could not become the main: Could not listen on port 6000: in use.");
        assert!(handle.status().assistants[0].connected, "still an assistant of this main");
        stop.store(true, Ordering::SeqCst);
        let _ = run.join();
        handle.stop();
    }

    #[test]
    fn a_client_told_to_move_saves_the_new_host_and_reconnects_at_once() {
        let (handle, port) = test_server();
        let (ws, id, key) = pair_client(&handle, port, "mini");
        drop(ws);
        wait_until(|| !handle.status().assistants[0].connected);
        let notify = Arc::new(Leader { caps: vec!["follow".into()], ..Default::default() });
        let (config, n, stop) = (assistant_config(port, &handle), notify.clone(), Arc::new(AtomicBool::new(false)));
        let s = stop.clone();
        let run = std::thread::spawn(move || client::run_once(&config, &key, Arc::new(NoSessions), n, &s, None));
        wait_until(|| handle.status().assistants[0].connected);
        let new_key = Keypair::generate().public_b64();
        // The new main is a member of the group the main sent.
        let tx = lock(&handle.shared).conns.get(&id).unwrap().tx.clone();
        let mut g = super::group::GroupCopy { version: 99, ..Default::default() };
        g.members.push(a_member(&key_of_main(&handle), "main"));
        g.members.push(a_member(&new_key, "mini"));
        tx.send(Down::Group(g)).unwrap();
        tx.send(Down::Move { host: "10.0.0.9".into(), port: 5001, key: new_key.clone() }).unwrap();
        assert_eq!(run.join().unwrap(), Err(client::MOVED.into()));
        assert_eq!(*notify.moved.lock().unwrap(), Some(("10.0.0.9".into(), 5001, new_key)));
        handle.stop();
    }

    #[test]
    fn an_older_client_without_caps_cannot_be_promoted() {
        let (handle, port) = test_server();
        let (ws, _, key) = pair_client(&handle, port, "old");
        drop(ws);
        wait_until(|| !handle.status().assistants[0].connected);
        let (config, stop) = (assistant_config(port, &handle), Arc::new(AtomicBool::new(false)));
        let s = stop.clone();
        let run = std::thread::spawn(move || client::run_once(&config, &key, Arc::new(NoSessions), Arc::new(Leader::default()), &s, None));
        wait_until(|| handle.status().assistants[0].connected);
        assert!(!handle.status().assistants[0].can_lead && !handle.status().assistants[0].can_follow);
        stop.store(true, Ordering::SeqCst);
        let _ = run.join();
        handle.stop();
    }

    /// A stranger at the main's address: takes the first frame, answers it
    /// with `answer`, then sends a plain-text command. Returns its port.
    fn fake_main(answer: fn(&mut WebSocket<TcpStream>)) -> u16 {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            let _ = ws.read();
            answer(&mut ws);
            let _ = ws.send(Message::text(encode(&Down::Command { id: 1, kind: CommandKind::Compact { session: "r1".into() } })));
            let _ = ws.read();
        });
        port
    }

    #[test]
    fn the_client_keeps_nothing_from_a_main_that_does_not_know_the_code() {
        // It answers SPAKE2 with its own guess, then garbage where the
        // handshake goes on.
        let port = fake_main(|ws| {
            let (_, ours) = spake2::Spake2::<spake2::Ed25519Group>::start_b(&spake2::Password::new(b"999999"), &spake2::Identity::new(b"maya-join"), &spake2::Identity::new(b"maya-main"));
            let mut b = vec![secure::KIND_MESSAGE];
            b.extend(ours);
            let _ = ws.send(Message::binary(b));
            let _ = ws.read();
            let mut garbage = vec![secure::KIND_MESSAGE];
            garbage.extend([7u8; 96]);
            let _ = ws.send(Message::binary(garbage));
        });
        let exec = Arc::new(FakeExec::default());
        let notify = Arc::new(FakeClientNotify::default());
        let config = NetworkConfig { role: NetworkRole::Assistant, main_host: "127.0.0.1".into(), main_port: port, ..Default::default() };
        let out = client::run_once(&config, &Keypair::generate(), exec.clone(), notify.clone(), &AtomicBool::new(false), Some("123456"));
        assert_eq!(out, Err(client::PAIRING_FAILED.to_string()));
        assert!(notify.key.lock().unwrap().is_none(), "nothing is saved");
        assert!(notify.main.lock().unwrap().is_none(), "never reported as connected");
        assert!(exec.kinds.lock().unwrap().is_empty());
    }

    #[test]
    fn the_client_refuses_a_main_that_does_not_hold_the_pinned_key() {
        let port = fake_main(|ws| {
            let mut garbage = vec![secure::KIND_MESSAGE];
            garbage.extend([7u8; 48]);
            let _ = ws.send(Message::binary(garbage));
        });
        let exec = Arc::new(FakeExec::default());
        let notify = Arc::new(FakeClientNotify::default());
        let config = NetworkConfig { role: NetworkRole::Assistant, main_host: "127.0.0.1".into(), main_port: port, main_key: crate::net::identity::encode_key(&Keypair::generate().public), ..Default::default() };
        let out = client::run_once(&config, &Keypair::generate(), exec.clone(), notify.clone(), &AtomicBool::new(false), None);
        assert_eq!(out, Err(client::KEY_CHANGED.to_string()));
        assert!(exec.kinds.lock().unwrap().is_empty(), "no command from an impostor runs");
        assert!(notify.main.lock().unwrap().is_none());
        assert_eq!(*notify.errors.lock().unwrap(), [client::KEY_CHANGED]);
    }

    #[test]
    fn the_client_says_the_main_is_older_when_it_speaks_plain_text() {
        let port = fake_main(|ws| {
            let _ = ws.send(Message::text(r#"{"type":"challenge","nonce":"n"}"#));
        });
        let config = NetworkConfig { role: NetworkRole::Assistant, main_host: "127.0.0.1".into(), main_port: port, main_key: crate::net::identity::encode_key(&Keypair::generate().public), ..Default::default() };
        let out = client::run_once(&config, &Keypair::generate(), Arc::new(FakeExec::default()), Arc::new(FakeClientNotify::default()), &AtomicBool::new(false), None);
        assert_eq!(out, Err(client::OLD_MAIN.to_string()));
    }

    fn a_member(key: &str, name: &str) -> crate::config::PairedAssistant {
        crate::config::PairedAssistant { id: key.into(), name: name.into(), hostname: "h".into(), platform: "macos".into(), key: key.into(), address: String::new(), last_seen: None, mirror: false, generation: 0 }
    }

    /// Runs a client of `handle` on a thread; returns its notifier, stop flag, thread and the main's tx to it.
    fn linked_client(handle: &ServerHandle, port: u16) -> (Arc<Leader>, Arc<AtomicBool>, std::thread::JoinHandle<Result<(), String>>, Sender<Down>, Keypair) {
        let me = Keypair::generate();
        let (ws, id, _) = pair_as(handle, port, &me, "laptop", &["follow"]);
        drop(ws);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.connected));
        let leader = Arc::new(Leader { caps: vec!["follow".into()], ..Default::default() });
        let stop = Arc::new(AtomicBool::new(false));
        let config = assistant_config(port, handle);
        let (l, s, k) = (leader.clone(), stop.clone(), me.clone());
        let run = std::thread::spawn(move || client::run_once(&config, &k, Arc::new(FakeExec::default()), l, &s, None));
        wait_until(|| handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        let tx = handle.shared.lock().unwrap().conns.get(&id).unwrap().tx.clone();
        wait_until(|| !leader.groups.lock().unwrap().is_empty());
        (leader, stop, run, tx, me)
    }

    #[test]
    fn the_device_saves_the_group_it_is_sent() {
        let (handle, port) = test_server();
        let (leader, stop, run, _tx, _) = linked_client(&handle, port);
        let groups = leader.groups.lock().unwrap().clone();
        assert_eq!(groups.len(), 1);
        assert!(groups[0].members.iter().any(|m| m.key == key_of_main(&handle)), "the main's own entry is in it");
        stop.store(true, Ordering::SeqCst);
        let _ = run.join();
        handle.stop();
    }

    #[test]
    fn a_group_that_removes_me_stops_the_link() {
        let (handle, port) = test_server();
        let (_leader, _stop, run, tx, me) = linked_client(&handle, port);
        let mut g = super::group::GroupCopy { version: 99, ..Default::default() };
        g.members.push(a_member(&key_of_main(&handle), "main"));
        g.removed.push(a_member(&key_of(&me), "laptop"));
        tx.send(Down::Group(g)).unwrap();
        assert_eq!(run.join().unwrap(), Err(client::REMOVED.into()));
        handle.stop();
    }

    #[test]
    fn a_move_to_an_unknown_key_is_refused() {
        let (handle, port) = test_server();
        let (leader, _stop, run, tx, _) = linked_client(&handle, port);
        tx.send(Down::Move { host: "10.0.0.9".into(), port: 5001, key: Keypair::generate().public_b64() }).unwrap();
        assert_eq!(run.join().unwrap(), Err(client::NOT_IN_GROUP.into()));
        assert!(leader.moved.lock().unwrap().is_none(), "the old main is kept");
        handle.stop();
    }

    #[test]
    fn a_move_to_a_member_of_the_group_is_followed() {
        let (handle, port) = test_server();
        let (leader, _stop, run, tx, _) = linked_client(&handle, port);
        let new_key = Keypair::generate().public_b64();
        let mut g = super::group::GroupCopy { version: 99, ..Default::default() };
        g.members.push(a_member(&key_of_main(&handle), "main"));
        g.members.push(a_member(&new_key, "mini"));
        tx.send(Down::Group(g)).unwrap();
        tx.send(Down::Move { host: "10.0.0.9".into(), port: 5001, key: new_key.clone() }).unwrap();
        assert_eq!(run.join().unwrap(), Err(client::MOVED.into()));
        assert_eq!(*leader.moved.lock().unwrap(), Some(("10.0.0.9".into(), 5001, new_key)));
        handle.stop();
    }

    #[test]
    fn reconnect_stops_on_not_in_group() {
        let (handle, port) = test_server();
        let me = Keypair::generate();
        let (ws, id, _) = pair_as(&handle, port, &me, "laptop", &["follow"]);
        drop(ws);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.connected));
        let leader = Arc::new(Leader { caps: vec!["follow".into()], ..Default::default() });
        let stop = Arc::new(AtomicBool::new(false));
        let config = assistant_config(port, &handle);
        let (l, s) = (leader.clone(), stop.clone());
        let run = std::thread::spawn(move || client::reconnect(&move || config.clone(), Arc::new(me), Arc::new(FakeExec::default()), l, &s));
        wait_until(|| handle.status().assistants.iter().any(|a| a.id == id && a.connected) && !leader.groups.lock().unwrap().is_empty());
        let tx = handle.shared.lock().unwrap().conns.get(&id).unwrap().tx.clone();
        tx.send(Down::Move { host: "10.0.0.9".into(), port: 5001, key: Keypair::generate().public_b64() }).unwrap();
        wait_until(|| run.is_finished());
        run.join().unwrap();
        assert_eq!(*leader.disconnects.lock().unwrap(), [client::NOT_IN_GROUP]);
        handle.stop();
    }

    #[test]
    fn a_move_from_an_old_main_with_no_group_is_followed() {
        struct Rec(Mutex<Option<String>>);
        impl client::ClientNotify for Rec {
            fn paired(&self, _: &str) {}
            fn connected(&self, _: &str) {}
            fn disconnected(&self, _: &str) {}
            fn removed(&self) {}
            fn moved(&self, _: &str, _: u16, key: &str) -> Result<(), String> {
                *self.0.lock().unwrap() = Some(key.into());
                Ok(())
            }
        }
        let rec = Arc::new(Rec(Mutex::new(None)));
        let (exec, notify): (Arc<dyn client::Executor>, Arc<dyn client::ClientNotify>) = (Arc::new(FakeExec::default()), rec.clone());
        let (tx, _rx) = std::sync::mpsc::channel();
        let key = Keypair::generate().public_b64();
        let out = client::handle_for_test(Down::Move { host: "10.0.0.9".into(), port: 5001, key: key.clone() }, &exec, &notify, &tx, &NetworkConfig::default(), "me");
        assert_eq!(out, Err(client::MOVED.into()));
        assert_eq!(*rec.0.lock().unwrap(), Some(key));
    }

    #[test]
    fn a_move_from_an_old_main_is_followed_whatever_group_is_held() {
        struct Rec(Mutex<Option<String>>);
        impl client::ClientNotify for Rec {
            fn paired(&self, _: &str) {}
            fn connected(&self, _: &str) {}
            fn disconnected(&self, _: &str) {}
            fn removed(&self) {}
            fn moved(&self, _: &str, _: u16, key: &str) -> Result<(), String> {
                *self.0.lock().unwrap() = Some(key.into());
                Ok(())
            }
        }
        let rec = Arc::new(Rec(Mutex::new(None)));
        let (exec, notify): (Arc<dyn client::Executor>, Arc<dyn client::ClientNotify>) = (Arc::new(FakeExec::default()), rec.clone());
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut config = NetworkConfig::default();
        config.assistants.push(PairedAssistant { id: "i".into(), name: "Desk".into(), hostname: "d".into(), platform: "macos".into(), key: Keypair::generate().public_b64(), address: String::new(), last_seen: None, mirror: false, generation: 0 });
        let key = Keypair::generate().public_b64();
        let out = client::handle_for_test(Down::Move { host: "10.0.0.9".into(), port: 5001, key: key.clone() }, &exec, &notify, &tx, &config, "me");
        assert_eq!(out, Err(client::MOVED.into()));
        assert_eq!(*rec.0.lock().unwrap(), Some(key));
    }

    #[test]
    fn a_move_with_a_bad_key_is_not_followed() {
        let (handle, port) = test_server();
        let me = Keypair::generate();
        let (ws, id, _) = pair_as(&handle, port, &me, "laptop", &["follow"]);
        drop(ws);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.connected));
        let leader = Arc::new(Leader { caps: vec!["follow".into()], ..Default::default() });
        let stop = Arc::new(AtomicBool::new(false));
        let config = assistant_config(port, &handle);
        let (l, s, k) = (leader.clone(), stop.clone(), me.clone());
        let run = std::thread::spawn(move || client::run_once(&config, &k, Arc::new(FakeExec::default()), l, &s, None));
        wait_until(|| handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        let tx = handle.shared.lock().unwrap().conns.get(&id).unwrap().tx.clone();
        tx.send(Down::Move { host: "10.0.0.9".into(), port: 4127, key: "not a key".into() }).unwrap();
        let out = run.join().unwrap();
        assert!(out.unwrap_err().starts_with("Could not follow the main Maya to 10.0.0.9"));
        assert!(leader.moved.lock().unwrap().is_none(), "the old main is kept");
        stop.store(true, Ordering::SeqCst);
        handle.stop();
    }

    #[test]
    fn a_pairing_the_main_cannot_save_is_undone_and_the_assistant_keeps_nothing() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        counter.fail_saves.store(true, Ordering::SeqCst);
        // On the wire: the handshake, then `bye` instead of `welcome`.
        let (code, _) = handle.open_pairing(now_ms()).unwrap();
        let mut raw = connect(port);
        let (noise, _) = secure::pair(&mut raw, &Keypair::generate(), &code, soon(), &|| false).unwrap();
        let mut ws = Channel::new(raw, noise);
        send(&mut ws, &hello_up("desk", &[]));
        assert!(matches!(recv(&mut ws), Down::Bye { reason } if reason == PAIRING_NOT_SAVED));
        wait_until(|| handle.ctx.live.load(Ordering::SeqCst) == 0);
        assert!(handle.status().assistants.is_empty(), "no entry on the main");
        assert!(counter.saved.lock().unwrap().is_empty());
        // The real client reports it and keeps no key.
        let (code, _) = handle.open_pairing(now_ms()).unwrap();
        let notify = Arc::new(FakeClientNotify::default());
        let config = NetworkConfig { role: NetworkRole::Assistant, main_host: "127.0.0.1".into(), main_port: port, name: "desk".into(), ..Default::default() };
        let out = client::run_once(&config, &Keypair::generate(), Arc::new(FakeExec::default()), notify.clone(), &AtomicBool::new(false), Some(&code));
        assert_eq!(out, Err("The main could not save the pairing.".to_string()));
        assert!(notify.key.lock().unwrap().is_none(), "nothing is stored on the assistant");
        assert!(notify.main.lock().unwrap().is_none(), "never reported as connected");
        wait_until(|| handle.ctx.live.load(Ordering::SeqCst) == 0);
        assert!(handle.status().assistants.is_empty());
        // A machine pairing again whose save fails keeps its old entry.
        counter.fail_saves.store(false, Ordering::SeqCst);
        let me = Keypair::generate();
        let (first, id, _) = pair_as(&handle, port, &me, "desk", &[]);
        wait_until(|| counter.paired.load(Ordering::SeqCst) == 1);
        drop(first);
        wait_until(|| handle.status().assistants.iter().all(|a| !a.connected));
        counter.fail_saves.store(true, Ordering::SeqCst);
        let (code, _) = handle.open_pairing(now_ms()).unwrap();
        let mut raw = connect(port);
        let (noise, _) = secure::pair(&mut raw, &me, &code, soon(), &|| false).unwrap();
        let mut ws = Channel::new(raw, noise);
        send(&mut ws, &hello_up("renamed", &[]));
        assert!(matches!(recv(&mut ws), Down::Bye { reason } if reason == PAIRING_NOT_SAVED));
        wait_until(|| handle.ctx.live.load(Ordering::SeqCst) == 0);
        let kept = handle.shared.lock().unwrap().paired.clone();
        let key = crate::net::identity::encode_key(&me.public);
        assert_eq!(kept.iter().map(|a| (a.id.as_str(), a.name.as_str(), a.key.as_str())).collect::<Vec<_>>(), [(id.as_str(), "desk", key.as_str())]);
        handle.stop();
    }

    #[test]
    fn a_removal_the_main_cannot_save_changes_nothing() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut ws, id, _) = pair_client(&handle, port, "desk");
        send(&mut ws, &Up::Board { cards: vec![card("r1", "remote")], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        wait_until(|| !handle.boards().is_empty());
        counter.fail_saves.store(true, Ordering::SeqCst);
        let err = handle.remove_assistant(&id).unwrap_err();
        assert!(err.contains("disk full"), "{err}");
        let status = handle.status();
        assert_eq!(status.assistants.len(), 1, "still paired");
        assert!(status.assistants[0].connected, "still connected: no bye went out");
        assert_eq!(handle.boards().len(), 1, "its cards stay");
        counter.fail_saves.store(false, Ordering::SeqCst);
        assert_eq!(handle.remove_assistant(&id), Ok(()));
        assert!(matches!(recv(&mut ws), Down::Bye { reason } if reason == "removed"));
        assert!(handle.status().assistants.is_empty());
        assert!(counter.saved.lock().unwrap().is_empty());
        handle.stop();
    }

    #[test]
    fn pair_again_stops_the_running_client_first_and_keeps_the_entry() {
        let (handle, port) = test_server();
        let exec = Arc::new(FakeExec::default());
        let me = Keypair::generate();
        let config = NetworkConfig { role: NetworkRole::Assistant, main_host: "127.0.0.1".into(), main_port: port, name: "Gnowee".into(), ..Default::default() };
        let entry_of = |handle: &ServerHandle| lock(&handle.shared).paired.iter().find(|p| p.key == me.public_b64()).map(|p| p.id.clone());
        // Pairing on its own connection, ended once the main's key is kept.
        let pair = |notify: Arc<FakeClientNotify>| {
            let (code, _) = handle.open_pairing(now_ms()).unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let (c, k, e, n, s) = (config.clone(), me.clone(), exec.clone(), notify.clone(), stop.clone());
            let t = std::thread::spawn(move || client::run_once(&c, &k, e, n, &s, Some(&code)));
            wait_until(|| notify.key.lock().unwrap().is_some());
            stop.store(true, Ordering::SeqCst);
            assert_eq!(t.join().unwrap(), Ok(()));
            notify.key.lock().unwrap().clone().unwrap()
        };
        let main_key = pair(Arc::new(FakeClientNotify::default()));
        assert_eq!(main_key, crate::net::identity::encode_key(&handle.public_key()));
        let id = entry_of(&handle).expect("paired");
        // The client runs with that key pinned and is connected as that entry.
        let linked = NetworkConfig { main_key, ..config.clone() };
        let (k, e, n) = (me.clone(), exec.clone(), Arc::new(FakeClientNotify::default()));
        let running = client::ClientHandle::spawn(move |stop| {
            let _ = client::run_once(&linked, &k, e, n, &stop, None);
        });
        wait_until(|| handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        // "Pair again": the running client is stopped and gone before the pairing starts.
        client::pair_after_stopping(Some(running), || Ok::<_, String>(pair(Arc::new(FakeClientNotify::default())))).unwrap();
        assert_eq!(entry_of(&handle), Some(id), "the same machine keeps its entry");
        let status = handle.status();
        assert_eq!(status.assistants.len(), 1, "no twin");
        assert_eq!(status.assistants[0].name, "Gnowee");
        handle.stop();
    }

    #[test]
    fn the_client_pairs_sends_its_board_runs_a_command_reconnects_and_is_removed() {
        let (handle, port) = test_server();
        let exec = Arc::new(FakeExec::default());
        let notify = Arc::new(FakeClientNotify::default());
        let stop = Arc::new(AtomicBool::new(false));
        let config = NetworkConfig { role: NetworkRole::Assistant, main_host: "127.0.0.1".into(), main_port: port, name: "laptop".into(), ..Default::default() };
        let me = Keypair::generate();
        let run = |config: NetworkConfig, code: Option<String>| {
            let (k, e, n, s) = (me.clone(), exec.clone(), notify.clone(), stop.clone());
            std::thread::spawn(move || client::run_once(&config, &k, e, n, &s, code.as_deref()))
        };
        // No pairing window is open, so any code is wrong.
        let err = run(config.clone(), Some("123456".into())).join().unwrap().unwrap_err();
        assert_eq!(err, "Wrong or expired pairing code.");
        let (code, _) = handle.open_pairing(now_ms()).unwrap();
        let t = run(config.clone(), Some(code));
        wait_until(|| handle.boards().iter().any(|b| b.machine == "laptop" && b.cards.len() == 1 && b.dirs == ["proj"]));
        assert_eq!(notify.main.lock().unwrap().clone(), Some(crate::net::local_hostname()));
        let mut named = NetworkConfig::default();
        named.name = "  desk  ".into();
        assert_eq!(main_name_of(&named), "desk", "a configured name is what assistants see");
        assert_eq!(main_name_of(&NetworkConfig::default()), crate::net::local_hostname());
        let main_key = notify.key.lock().unwrap().clone().expect("the client was paired");
        let id = lock(&handle.shared).paired.iter().find(|p| p.key == me.public_b64()).unwrap().id.clone();
        // A command from the main runs on the client's executor and its result comes back.
        let out = send_command_with(&handle.shared, "laptop", CommandKind::Compact { session: "r1".into() }, Duration::from_secs(5));
        assert_eq!(out, Ok(None));
        assert_eq!(*exec.kinds.lock().unwrap(), [CommandKind::Compact { session: "r1".into() }]);
        stop.store(true, Ordering::SeqCst);
        assert_eq!(t.join().unwrap(), Ok(()), "a stop ends the connection cleanly");
        wait_until(|| handle.status().assistants.iter().all(|a| !a.connected));
        // With the main's key pinned it reconnects by IK; removal ends it for good.
        stop.store(false, Ordering::SeqCst);
        let t = run(NetworkConfig { main_key, ..config }, None);
        wait_until(|| handle.status().assistants.iter().any(|a| a.connected));
        handle.remove_assistant(&id).unwrap();
        assert_eq!(t.join().unwrap().unwrap_err(), client::REMOVED);
        assert_eq!(notify.removed.load(Ordering::SeqCst), 1);
        handle.stop();
    }
    /// The client's executor that holds its first board until told: the
    /// connection is welcomed and the main's pump is reading when it goes.
    struct GatedExec {
        gate: Mutex<Receiver<()>>,
        holding: AtomicBool,
    }

    impl client::Executor for GatedExec {
        fn execute(&self, _: CommandKind) -> Result<Option<Value>, String> {
            Ok(None)
        }
        fn board(&self) -> (Vec<Card>, Vec<String>) {
            self.holding.store(true, Ordering::SeqCst);
            let _ = self.gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
            (vec![card("r1", "remote")], vec![])
        }
    }

    #[test]
    fn a_websocket_handshake_slower_than_a_read_tick_still_completes() {
        let (handle, port) = test_server();
        let stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        // The request comes after the main's first read has timed out.
        std::thread::sleep(TICK * 3);
        assert!(tungstenite::client(format!("ws://127.0.0.1:{port}/"), stream).is_ok(), "the main answered the upgrade");
        handle.stop();
    }

    #[test]
    fn a_client_removed_while_its_board_is_on_the_way_is_told_it_was_removed() {
        let (handle, port) = test_server();
        let config = NetworkConfig { role: NetworkRole::Assistant, main_host: "127.0.0.1".into(), main_port: port, name: "laptop".into(), ..Default::default() };
        for round in 0..25 {
            let (code, _) = handle.open_pairing(now_ms()).unwrap();
            let (go, gate) = channel();
            let exec = Arc::new(GatedExec { gate: Mutex::new(gate), holding: AtomicBool::new(false) });
            let notify = Arc::new(FakeClientNotify::default());
            let me = Keypair::generate();
            let (c, k, e, n) = (config.clone(), me.clone(), exec.clone(), notify.clone());
            let t = std::thread::spawn(move || client::run_once(&c, &k, e, n, &AtomicBool::new(false), Some(&code)));
            // Welcomed, its first board not yet sent.
            wait_until(|| exec.holding.load(Ordering::SeqCst));
            assert!(notify.key.lock().unwrap().is_some(), "the client was paired");
            let id = lock(&handle.shared).paired.iter().find(|p| p.key == me.public_b64()).unwrap().id.clone();
            handle.remove_assistant(&id).unwrap();
            // The board reaches a main that no longer counts the connection.
            go.send(()).unwrap();
            assert_eq!(t.join().unwrap(), Err(client::REMOVED.to_string()), "round {round}");
            assert_eq!(notify.removed.load(Ordering::SeqCst), 1, "round {round}");
            wait_until(|| handle.ctx.live.load(Ordering::SeqCst) == 0);
        }
        handle.stop();
    }

    /// A Maya that plays either side: its client hands `promoted` a real
    /// server, and `moved` rewrites the config `reconnect` reads.
    struct Mobile {
        config: Arc<Mutex<NetworkConfig>>,
        /// Its key pair, for its client and, once promoted, its server.
        identity: Arc<Keypair>,
        server: Mutex<Option<ServerHandle>>,
        counter: Arc<Counter>,
        /// Fails `promoted` as a taken port would.
        port_taken: bool,
    }

    impl client::ClientNotify for Mobile {
        fn paired(&self, _: &str) {}
        fn connected(&self, _: &str) {}
        fn disconnected(&self, _: &str) {}
        fn removed(&self) {}
        fn caps(&self) -> Vec<String> {
            vec!["follow".into(), "lead".into()]
        }
        fn promoted(&self, group: super::group::GroupCopy, _summary: Option<String>) -> Result<u16, String> {
            if self.port_taken {
                return Err("Could not listen on port 4127: Address already in use. Choose another port.".into());
            }
            let mut c = crate::config::Config::default();
            c.network = self.config.lock().unwrap().clone();
            crate::net::promote::as_main(&mut c, group);
            let view = Arc::new(Mutex::new(c.network.clone()));
            let handle = start_with(self.counter.clone(), view, 0, self.identity.clone())?;
            let _ = self.counter.server.set(handle.shared.clone());
            *self.config.lock().unwrap() = c.network;
            let port = handle.port();
            *self.server.lock().unwrap() = Some(handle);
            Ok(port)
        }
        fn moved(&self, host: &str, port: u16, key: &str) -> Result<(), String> {
            let mut c = self.config.lock().unwrap();
            c.main_host = host.into();
            c.main_port = port;
            c.main_key = key.into();
            Ok(())
        }
    }

    /// Pairs a `Mobile` with `handle` and runs its client until `stop`;
    /// returns it, its entry id, its stop flag and its thread.
    fn run_mobile(handle: &ServerHandle, port: u16, name: &str, port_taken: bool) -> (Arc<Mobile>, String, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
        let (ws, id, key) = pair_client(handle, port, name);
        drop(ws);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        let config = Arc::new(Mutex::new(NetworkConfig { name: name.into(), ..assistant_config(port, handle) }));
        let identity = Arc::new(key);
        let m = Arc::new(Mobile { config: config.clone(), identity: identity.clone(), server: Mutex::new(None), counter: Arc::new(Counter::default()), port_taken });
        let stop = Arc::new(AtomicBool::new(false));
        let (n, s) = (m.clone(), stop.clone());
        let t = std::thread::spawn(move || client::reconnect(&move || config.lock().unwrap().clone(), identity, Arc::new(NoSessions), n, &s));
        wait_until(|| handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        (m, id, stop, t)
    }

    #[test]
    fn a_promoted_assistant_becomes_the_main_and_everyone_follows_it_with_their_own_keys() {
        let (handle, port) = test_server();
        let (g, g_id, g_stop, g_thread) = run_mobile(&handle, port, "laptop", false);
        let (b, _, b_stop, b_thread) = run_mobile(&handle, port, "mini", false);
        let out = handle.promote(&g_id).unwrap();
        g_thread.join().unwrap();
        let new_main = g.server.lock().unwrap().clone().expect("the laptop runs a server");
        assert_eq!(out.port, new_main.port());
        assert_eq!(out.moved, ["mini"]);
        assert_eq!(out.main_key, crate::net::identity::encode_key(&new_main.public_key()), "the new main serves with the key it paired with");
        // B reconnects to the laptop by itself, with the key it always had, pinning the laptop's.
        wait_until(|| new_main.status().assistants.iter().any(|a| a.name == "mini" && a.connected));
        assert_eq!(b.config.lock().unwrap().main_port, out.port);
        assert_eq!(b.config.lock().unwrap().main_key, out.main_key);
        // The old main joins as an assistant with its own key.
        let mut old = crate::config::Config::default();
        crate::net::promote::as_assistant_of(&mut old, &out.host, out.port, &out.main_key);
        let old_key = handle.ctx.identity.clone();
        let me = lock(&new_main.shared).paired.iter().find(|p| p.key == old_key.public_b64()).map(|p| p.id.clone()).expect("the old main's entry");
        handle.stop();
        let (m_stop, m_cfg) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(old.network)));
        let s = m_stop.clone();
        let m_thread = std::thread::spawn(move || client::reconnect(&move || m_cfg.lock().unwrap().clone(), old_key, Arc::new(NoSessions), Arc::new(Leader::default()), &s));
        wait_until(|| new_main.status().assistants.iter().any(|a| a.id == me && a.connected));
        assert!(g.counter.announced.lock().unwrap().is_empty(), "nothing on the first boards is announced");
        for s in [&b_stop, &m_stop, &g_stop] {
            s.store(true, Ordering::SeqCst);
        }
        let _ = (b_thread.join(), m_thread.join());
        new_main.stop();
    }

    #[test]
    fn an_assistant_whose_port_is_taken_stays_an_assistant_and_nobody_moves() {
        let (handle, port) = test_server();
        let (g, g_id, g_stop, g_thread) = run_mobile(&handle, port, "laptop", true);
        let (_b, _, b_stop, b_thread) = run_mobile(&handle, port, "mini", false);
        let err = handle.promote(&g_id).unwrap_err();
        assert!(err.starts_with("laptop could not become the main: Could not listen on port 4127"), "{err}");
        assert!(g.server.lock().unwrap().is_none());
        assert!(handle.status().assistants.iter().all(|a| a.connected), "both still assist this main");
        for s in [&g_stop, &b_stop] {
            s.store(true, Ordering::SeqCst);
        }
        let _ = (g_thread.join(), b_thread.join());
        handle.stop();
    }

    #[derive(Default)]
    struct Mirrorer {
        lane: Arc<client::RequestLane>,
        offers: Mutex<Vec<Option<bool>>>,
        mirrors: Mutex<Vec<(bool, Vec<Card>)>>,
    }

    impl client::ClientNotify for Mirrorer {
        fn paired(&self, _: &str) {}
        fn connected(&self, _: &str) {}
        fn disconnected(&self, _: &str) {}
        fn removed(&self) {}
        fn caps(&self) -> Vec<String> {
            vec!["mirror".into()]
        }
        fn mirror_offer(&self, offered: Option<bool>) {
            self.offers.lock().unwrap().push(offered);
        }
        fn mirrored(&self, allowed: bool, cards: Vec<Card>, _: Vec<MachineInfo>) {
            self.mirrors.lock().unwrap().push((allowed, cards));
        }
        fn lane(&self) -> Option<Arc<client::RequestLane>> {
            Some(self.lane.clone())
        }
    }

    /// Pairs a mirroring client with `handle` and runs it until `stop`.
    fn run_mirrorer(handle: &ServerHandle, port: u16) -> (Arc<Mirrorer>, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
        let (code, _) = handle.open_pairing(crate::store::now_ms()).unwrap();
        let me = Arc::new(Keypair::generate());
        let (_, main_key) = client::pair_with(Arc::new(NoSessions), me.clone(), "127.0.0.1", port, "Pixel", &code, vec!["mirror".into()]).unwrap();
        assert_eq!(main_key, crate::net::identity::encode_key(&handle.public_key()));
        let m = Arc::new(Mirrorer::default());
        let stop = Arc::new(AtomicBool::new(false));
        let config = assistant_config(port, handle);
        let (n, s) = (m.clone(), stop.clone());
        let t = std::thread::spawn(move || client::reconnect(&move || config.clone(), me, Arc::new(NoSessions), n, &s));
        wait_until(|| m.offers.lock().unwrap().as_slice() == [Some(true)]);
        (m, stop, t)
    }

    #[test]
    fn a_mirroring_client_hears_the_offer_gets_the_board_and_its_requests_answered() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (m, stop, t) = run_mirrorer(&handle, port);
        handle.mirror(vec![card("l1", "local")]);
        wait_until(|| m.mirrors.lock().unwrap().iter().any(|(ok, cards)| *ok && cards.iter().any(|c| c.session_id == "l1")));
        let lane = m.lane.clone();
        let slow = {
            let l = lane.clone();
            std::thread::spawn(move || l.request(None, Request::Command(CommandKind::Compact { session: "slow".into() }), Duration::from_secs(5)))
        };
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(lane.request(Some("laptop".into()), Request::ListAgents, Duration::from_secs(5)), Ok(Some(serde_json::json!(format!("{:?}", Request::ListAgents)))));
        let slow_answer = format!("{:?}", Request::Command(CommandKind::Compact { session: "slow".into() }));
        assert_eq!(slow.join().unwrap(), Ok(Some(serde_json::json!(slow_answer))), "each answer reaches its own caller");
        stop.store(true, Ordering::SeqCst);
        t.join().unwrap();
        assert_eq!(lane.request(None, Request::ListDirs, Duration::from_secs(1)).unwrap_err(), client::NOT_CONNECTED);
        handle.stop();
    }

    #[test]
    fn a_request_waiting_when_the_main_goes_away_fails_at_once() {
        let (handle, port) = test_server();
        let (m, stop, t) = run_mirrorer(&handle, port);
        let lane = m.lane.clone();
        let began = Instant::now();
        let waiting = std::thread::spawn(move || lane.request(None, Request::Command(CommandKind::Compact { session: "slow".into() }), Duration::from_secs(30)));
        std::thread::sleep(Duration::from_millis(100));
        handle.stop();
        assert_eq!(waiting.join().unwrap().unwrap_err(), client::LOST);
        assert!(began.elapsed() < Duration::from_secs(5), "not left to time out");
        stop.store(true, Ordering::SeqCst);
        t.join().unwrap();
    }

    fn was(id: &str) -> crate::remembered::Remembered {
        crate::remembered::Remembered { agent: crate::model::Harness::ClaudeCode, session_id: id.into(), dir: "/Users/x/dev/calibre".into(), name: format!("{id}-name"), first_seen_ms: 1, last_seen_ms: 2, gone_at_ms: None, offered: true, offered_at_ms: None, error: None, native: false, config_dir: None }
    }

    #[test]
    fn an_assistant_s_remembered_list_is_kept_while_it_is_away_and_a_dismiss_drops_it() {
        let (handle, port) = test_server();
        let (mut ws, _, _) = pair_client(&handle, port, "desk");
        send(&mut ws, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: Some(vec![was("r9"), was("r8")]), custom_agents: None });
        wait_until(|| handle.boards().iter().any(|b| b.remembered.as_ref().is_some_and(|l| l.len() == 2)));
        assert!(handle.drop_remembered("desk", &[was("r8").key()]), "connected: the Forget can follow");
        drop(ws);
        wait_until(|| handle.boards().iter().any(|b| !b.connected));
        assert_eq!(handle.boards()[0].remembered.as_ref().map(Vec::len), Some(1), "kept while it is away");
        assert!(!handle.drop_remembered("desk", &[was("r9").key()]), "away: nothing to send it to");
        assert_eq!(handle.boards()[0].remembered.as_ref().map(Vec::len), Some(0));
        assert!(!handle.drop_remembered("nobody", &[was("r9").key()]));
        handle.stop();
    }

    #[test]
    fn the_mirror_carries_the_remembered_rows_with_the_main_s_own_named() {
        let (handle, port) = test_server();
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror"]);
        wait_until(|| handle.status().assistants.iter().any(|a| a.connected));
        handle.mirror(vec![]);
        let Down::Mirror { remembered, .. } = recv(&mut phone) else { panic!("expected a mirror") };
        assert!(remembered.is_empty());
        let local = crate::remembered::RememberedRow { machine: None, waiting: false, entry: was("l1") };
        let away = crate::remembered::RememberedRow { machine: Some("laptop".into()), waiting: true, entry: was("r1") };
        handle.mirror_remembered(vec![local, away]);
        let Down::Mirror { remembered, cards, .. } = recv(&mut phone) else { panic!("expected a mirror") };
        let main = main_name_of(&NetworkConfig::default());
        assert!(cards.is_empty(), "the board it already had");
        assert_eq!(remembered[0].machine.as_deref(), Some(main.as_str()), "the main's own rows carry its name");
        assert_eq!((remembered[1].machine.as_deref(), remembered[1].waiting), (Some("laptop"), true));
        handle.stop();
    }

    /// A host that records what the network asks of it and keeps the sink it is given.
    #[derive(Default)]
    struct FakeTerms {
        sink: Mutex<Option<EventSink>>,
        inputs: Mutex<Vec<(TermView, Vec<u8>)>>,
        detached: Mutex<Vec<TermView>>,
        /// Attaching fails while set, as for a session not running in Maya.
        fail: AtomicBool,
    }

    const VIEW: TermView = TermView { term: 1, viewer: 2 };
    const NOT_RUNNING: &str = "This session is not running in Maya.";

    impl LiveTerms for FakeTerms {
        fn attach(&self, _session: &str, sink: EventSink) -> Result<TermOpened, String> {
            if self.fail.load(Ordering::SeqCst) {
                return Err(NOT_RUNNING.into());
            }
            *self.sink.lock().unwrap() = Some(sink);
            Ok(TermOpened { view: VIEW, snapshot: b"hi".to_vec(), rows: 40, cols: 120 })
        }
        fn input(&self, view: &TermView, data: &[u8]) -> Result<(), String> {
            self.inputs.lock().unwrap().push((*view, data.to_vec()));
            Ok(())
        }
        fn detach(&self, view: &TermView) {
            self.detached.lock().unwrap().push(*view);
        }
    }

    /// A main hosting `terms`, and a phone that mirrors it with Chat.
    fn hosting(terms: Arc<FakeTerms>) -> (ServerHandle, Client, String) {
        let (handle, port) = test_server_with(Arc::new(Counter { terms: Some(terms), ..Default::default() }));
        let (phone, id, _, _) = pair_client_caps(&handle, port, "Pixel", &[CAP_MIRROR, CAP_CHAT]);
        wait_until(|| handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        (handle, phone, id)
    }

    /// The next terminal frame the main sent; boards and the like are skipped.
    fn next_term(ch: &mut Client) -> (u64, TermFrame) {
        let end = soon();
        loop {
            assert!(Instant::now() < end, "no terminal frame within 5 s");
            if let Down::TermFrame { sub, frame } = recv(ch) {
                return (sub, frame);
            }
        }
    }

    fn term_error(message: &str) -> TermFrame {
        TermFrame { seq: 0, event: TermEvent::Error { message: message.into() } }
    }

    #[test]
    fn the_main_streams_its_own_live_terminal_to_a_mirror() {
        let terms = Arc::new(FakeTerms::default());
        let (handle, mut phone, _) = hosting(terms.clone());
        let main = main_name_of(&NetworkConfig::default());
        send(&mut phone, &Up::TermAttach { sub: 1, machine: Some(main), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (1, TermFrame { seq: 0, event: TermEvent::Attached { snapshot: "aGk=".into(), rows: 40, cols: 120 } }));
        assert!(terms.sink.lock().unwrap().as_ref().unwrap()(TermEvent::Output { data: "eA==".into() }));
        assert_eq!(next_term(&mut phone), (1, TermFrame { seq: 1, event: TermEvent::Output { data: "eA==".into() } }));
        send(&mut phone, &Up::TermInput { sub: 1, data: "aGk=".into() });
        wait_until(|| !terms.inputs.lock().unwrap().is_empty());
        assert_eq!(*terms.inputs.lock().unwrap(), [(VIEW, b"hi".to_vec())]);
        send(&mut phone, &Up::TermDetach { sub: 1 });
        wait_until(|| !terms.detached.lock().unwrap().is_empty());
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW]);
        // Output the host sends after the detach never reaches the phone.
        terms.sink.lock().unwrap().as_ref().unwrap()(TermEvent::Output { data: "eQ==".into() });
        send(&mut phone, &Up::Ping);
        loop {
            match recv(&mut phone) {
                Down::Pong => break,
                Down::TermFrame { .. } => panic!("a frame for a sub the phone let go"),
                _ => {}
            }
        }
        // No machine, like the main's own name, means the main; attaching a sub again replaces its view.
        send(&mut phone, &Up::TermAttach { sub: 2, machine: None, session: "s1".into() });
        assert_eq!(next_term(&mut phone).1.seq, 0);
        send(&mut phone, &Up::TermAttach { sub: 2, machine: None, session: "s1".into() });
        assert_eq!(next_term(&mut phone).1.seq, 0);
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW, VIEW], "the old view went before the new one came");
        // Closing the phone's connection detaches the view still open.
        drop(phone);
        wait_until(|| terms.detached.lock().unwrap().len() == 3);
        handle.stop();
    }

    #[test]
    fn the_main_lets_its_own_view_go_once_its_terminal_exits() {
        let terms = Arc::new(FakeTerms::default());
        let (handle, mut phone, _) = hosting(terms.clone());
        send(&mut phone, &Up::TermAttach { sub: 1, machine: None, session: "s1".into() });
        assert_eq!(next_term(&mut phone).1.seq, 0);
        assert!(terms.sink.lock().unwrap().as_ref().unwrap()(TermEvent::Exit));
        assert_eq!(next_term(&mut phone), (1, TermFrame { seq: 1, event: TermEvent::Exit }));
        // The view went with its last frame: nothing is held, so the link's tick drops back.
        send(&mut phone, &Up::TermInput { sub: 1, data: "aGk=".into() });
        assert_eq!(next_term(&mut phone), (1, term_error("This terminal is not open here.")));
        assert!(terms.inputs.lock().unwrap().is_empty(), "the keys never reached the ended terminal");
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW]);
        // Closing the connection detaches nothing more.
        drop(phone);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW]);
        handle.stop();
    }

    #[test]
    fn a_mirror_that_may_not_mirror_gets_an_error_frame() {
        let terms = Arc::new(FakeTerms::default());
        let (handle, mut phone, id) = hosting(terms.clone());
        send(&mut phone, &Up::TermAttach { sub: 1, machine: Some("laptop".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (1, TermFrame { seq: 0, event: TermEvent::Lost }), "a Maya that is not connected may come back");
        send(&mut phone, &Up::TermInput { sub: 1, data: "aGk=".into() });
        assert_eq!(next_term(&mut phone), (1, term_error("This terminal is not open here.")));
        send(&mut phone, &Up::TermAttach { sub: 2, machine: None, session: "s1".into() });
        assert_eq!(next_term(&mut phone).1.seq, 0);
        // Switched off, the open view ends at once, and its keys are refused.
        handle.set_mirror(&id, false).unwrap();
        assert_eq!(next_term(&mut phone), (2, term_error("This Maya may not see the main's sessions.")));
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW]);
        send(&mut phone, &Up::TermInput { sub: 2, data: "aGk=".into() });
        assert_eq!(next_term(&mut phone), (2, term_error("This Maya may not see the main's sessions.")));
        assert!(terms.inputs.lock().unwrap().is_empty(), "the keys were refused");
        send(&mut phone, &Up::TermAttach { sub: 3, machine: None, session: "s1".into() });
        assert_eq!(next_term(&mut phone), (3, term_error("This Maya may not see the main's sessions.")));
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW], "only the view that was open");
        handle.stop();
    }

    #[test]
    fn the_main_marks_its_own_native_cards_live_for_a_mirror_only_when_it_hosts_terminals() {
        let mut native = card("l1", "native");
        native.native = true;
        let mut remote = card("r1", "remote");
        remote.native = true;
        remote.live = true;
        remote.machine = Some("laptop".into());
        let board = vec![native, card("l2", "plain"), remote];
        let live_of = |cards: &[Card]| cards.iter().map(|c| (c.session_id.clone(), c.live)).collect::<Vec<_>>();
        let want = |l1: bool| vec![("l1".to_string(), l1), ("l2".to_string(), false), ("r1".to_string(), true)];

        let (handle, mut phone, _) = hosting(Arc::new(FakeTerms::default()));
        handle.mirror(board.clone());
        let Down::Mirror { cards, .. } = recv(&mut phone) else { panic!("expected a mirror") };
        assert_eq!(live_of(&cards), want(true), "a native card of a main with terminals is live; a remote card keeps its own");
        handle.stop();

        let (handle, port) = test_server();
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &[CAP_MIRROR, CAP_CHAT]);
        wait_until(|| handle.status().assistants.iter().any(|a| a.connected));
        handle.mirror(board);
        let Down::Mirror { cards, .. } = recv(&mut phone) else { panic!("expected a mirror") };
        assert_eq!(live_of(&cards), want(false), "a main with no terminals marks none of its own live");
        handle.stop();
    }

    #[test]
    fn a_maya_that_reconnects_while_it_watches_lets_its_old_view_go_at_once() {
        let terms = Arc::new(FakeTerms::default());
        let (handle, port) = test_server_with(Arc::new(Counter { terms: Some(terms.clone()), ..Default::default() }));
        let (mut phone, _, me, _) = pair_client_caps(&handle, port, "Pixel", &[CAP_MIRROR, CAP_CHAT]);
        send(&mut phone, &Up::TermAttach { sub: 1, machine: None, session: "s1".into() });
        assert_eq!(next_term(&mut phone).1.seq, 0);
        // The old connection stays open and silent; the new one replaces it.
        let replaced = Instant::now();
        let mut again = connect_as(&handle, port, &me, "Pixel", &[CAP_MIRROR, CAP_CHAT]);
        assert!(matches!(recv(&mut again), Down::Welcome { .. }));
        wait_until(|| !terms.detached.lock().unwrap().is_empty());
        assert!(replaced.elapsed() < Duration::from_secs(2), "detached well before SILENCE, not when it ran out");
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW]);
        drop(phone);
        handle.stop();
    }

    #[test]
    fn a_main_without_terminals_or_a_failed_attach_answers_with_an_error_and_holds_nothing() {
        let (handle, port) = test_server();
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &[CAP_MIRROR, CAP_CHAT]);
        send(&mut phone, &Up::TermAttach { sub: 1, machine: None, session: "s1".into() });
        assert_eq!(next_term(&mut phone), (1, term_error("This Maya has no live terminals.")));
        handle.stop();

        let terms = Arc::new(FakeTerms { fail: AtomicBool::new(true), ..Default::default() });
        let (handle, mut phone, _) = hosting(terms.clone());
        send(&mut phone, &Up::TermAttach { sub: 1, machine: None, session: "gone".into() });
        assert_eq!(next_term(&mut phone), (1, term_error(NOT_RUNNING)));
        send(&mut phone, &Up::TermInput { sub: 1, data: "aGk=".into() });
        assert_eq!(next_term(&mut phone), (1, term_error("This terminal is not open here.")), "nothing was held for it");
        assert!(terms.inputs.lock().unwrap().is_empty());
        assert!(terms.detached.lock().unwrap().is_empty(), "nothing was attached");
        handle.stop();
    }

    #[test]
    fn keys_that_do_not_decode_end_the_main_s_own_view() {
        let terms = Arc::new(FakeTerms::default());
        let (handle, mut phone, _) = hosting(terms.clone());
        send(&mut phone, &Up::TermAttach { sub: 1, machine: None, session: "s1".into() });
        assert_eq!(next_term(&mut phone).1.seq, 0);
        send(&mut phone, &Up::TermInput { sub: 1, data: "not base64!".into() });
        assert_eq!(next_term(&mut phone), (1, term_error("The keys could not be read.")));
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW]);
        send(&mut phone, &Up::TermInput { sub: 1, data: "aGk=".into() });
        assert_eq!(next_term(&mut phone), (1, term_error("This terminal is not open here.")), "the view was forgotten");
        assert!(terms.inputs.lock().unwrap().is_empty());
        handle.stop();
    }

    /// An assistant with no sessions that streams `terms`.
    struct Hosting(Arc<FakeTerms>);

    impl client::Executor for Hosting {
        fn execute(&self, _: CommandKind) -> Result<Option<Value>, String> {
            Ok(None)
        }
        fn board(&self) -> (Vec<Card>, Vec<String>) {
            (vec![], vec![])
        }
        fn live_terms(&self) -> Option<Arc<dyn LiveTerms>> {
            Some(self.0.clone())
        }
    }

    /// A main, an assistant "laptop" run by the real client that hosts
    /// `terms` (and says so with `CAP_TERMINAL` when `live`), and a phone
    /// that mirrors the main.
    struct Relaying {
        handle: ServerHandle,
        phone: Client,
        stop: Arc<AtomicBool>,
        run: std::thread::JoinHandle<Result<(), String>>,
        /// The assistant's key, to connect it again.
        key: Keypair,
        port: u16,
    }

    fn relaying(terms: Arc<FakeTerms>, live: bool) -> Relaying {
        let (handle, port) = test_server();
        let (ch, laptop, key) = pair_client(&handle, port, "laptop");
        drop(ch);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.id == laptop && a.connected));
        let notify = Arc::new(Leader { caps: if live { vec![CAP_TERMINAL.into()] } else { vec![] }, ..Default::default() });
        let config = NetworkConfig { name: "laptop".into(), ..assistant_config(port, &handle) };
        let stop = Arc::new(AtomicBool::new(false));
        let (s, k) = (stop.clone(), key.clone());
        let run = std::thread::spawn(move || client::run_once(&config, &k, Arc::new(Hosting(terms)), notify, &s, None));
        let (phone, pixel, _, _) = pair_client_caps(&handle, port, "Pixel", &[CAP_MIRROR, CAP_CHAT]);
        wait_until(|| {
            let s = lock(&handle.shared);
            s.conns.contains_key(&laptop) && s.conns.contains_key(&pixel)
        });
        Relaying { handle, phone, stop, run, key, port }
    }

    /// The main's page: a sink that keeps every frame it is sent.
    fn page() -> (FrameSink, Arc<Mutex<Vec<TermFrame>>>) {
        let got = Arc::new(Mutex::new(vec![]));
        let g = got.clone();
        (Box::new(move |f| { g.lock().unwrap().push(f); true }), got)
    }

    /// The snapshot `FakeTerms` gives.
    fn attached() -> TermFrame {
        TermFrame { seq: 0, event: TermEvent::Attached { snapshot: "aGk=".into(), rows: 40, cols: 120 } }
    }

    /// A round trip through the assistant: what it sent before its answer
    /// has reached the main, and what the main sent it before has reached it.
    fn through_laptop(handle: &ServerHandle) {
        assert_eq!(send_command_with(&handle.shared, "laptop", CommandKind::Compact { session: "s1".into() }, Duration::from_secs(5)), Ok(None));
    }

    /// The phone hears nothing of its terminals before its next `Pong`.
    fn no_term_frame(phone: &mut Client) {
        send(phone, &Up::Ping);
        loop {
            match recv(phone) {
                Down::Pong => break,
                Down::TermFrame { sub, frame } => panic!("an unexpected frame for {sub}: {frame:?}"),
                _ => {}
            }
        }
    }

    #[test]
    fn a_mirror_watches_an_assistant_s_terminal_through_the_main() {
        let terms = Arc::new(FakeTerms::default());
        let Relaying { handle, mut phone, stop, run, .. } = relaying(terms.clone(), true);
        send(&mut phone, &Up::TermAttach { sub: 1, machine: Some("laptop".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (1, attached()));
        assert!(terms.sink.lock().unwrap().as_ref().unwrap()(TermEvent::Output { data: "eA==".into() }));
        assert_eq!(next_term(&mut phone), (1, TermFrame { seq: 1, event: TermEvent::Output { data: "eA==".into() } }));
        send(&mut phone, &Up::TermInput { sub: 1, data: "aGk=".into() });
        wait_until(|| !terms.inputs.lock().unwrap().is_empty());
        assert_eq!(*terms.inputs.lock().unwrap(), [(VIEW, b"hi".to_vec())]);
        send(&mut phone, &Up::TermDetach { sub: 1 });
        wait_until(|| !terms.detached.lock().unwrap().is_empty());
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW]);
        assert!(lock(&handle.shared).relays.is_empty(), "a detach removes the relay");
        // Attaching a sub again replaces its relay: the old one goes first.
        send(&mut phone, &Up::TermAttach { sub: 2, machine: Some("laptop".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (2, attached()));
        send(&mut phone, &Up::TermAttach { sub: 2, machine: Some("laptop".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (2, attached()));
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW, VIEW], "the old relay was detached before the new one came");
        assert_eq!(lock(&handle.shared).relays.len(), 1);
        stop.store(true, Ordering::SeqCst);
        assert_eq!(run.join().unwrap(), Ok(()));
        handle.stop();
    }

    #[test]
    fn the_main_s_page_watches_an_assistant_s_terminal() {
        let terms = Arc::new(FakeTerms::default());
        let Relaying { handle, stop, run, .. } = relaying(terms.clone(), true);
        let (sink, got) = page();
        let sub = term_attach(&handle.shared, "laptop", "s1", sink).unwrap();
        wait_until(|| !got.lock().unwrap().is_empty());
        assert_eq!(*got.lock().unwrap(), [attached()]);
        assert!(terms.sink.lock().unwrap().as_ref().unwrap()(TermEvent::Output { data: "eA==".into() }));
        wait_until(|| got.lock().unwrap().len() == 2);
        assert_eq!(got.lock().unwrap()[1], TermFrame { seq: 1, event: TermEvent::Output { data: "eA==".into() } });
        assert_eq!(term_input(&handle.shared, sub, "aGk=".into()), Ok(()));
        wait_until(|| !terms.inputs.lock().unwrap().is_empty());
        assert_eq!(*terms.inputs.lock().unwrap(), [(VIEW, b"hi".to_vec())]);
        term_detach(&handle.shared, sub);
        wait_until(|| !terms.detached.lock().unwrap().is_empty());
        assert!(lock(&handle.shared).relays.is_empty());
        assert_eq!(term_input(&handle.shared, sub, "aGk=".into()), Err("This terminal is not open here.".into()));
        // A page that is gone says so at its first frame, and its relay goes.
        let gone: FrameSink = Box::new(|_| false);
        let sub = term_attach(&handle.shared, "laptop", "s1", gone).unwrap();
        wait_until(|| terms.detached.lock().unwrap().len() == 2);
        assert!(!lock(&handle.shared).relays.contains_key(&sub));
        stop.store(true, Ordering::SeqCst);
        assert_eq!(run.join().unwrap(), Ok(()));
        handle.stop();
    }

    #[test]
    fn a_relay_to_a_maya_without_live_terminals_is_refused() {
        const CANNOT: &str = "That Maya cannot share a live terminal. Update it.";
        const NOT_CONNECTED: &str = "That Maya is not connected.";
        let terms = Arc::new(FakeTerms::default());
        let Relaying { handle, mut phone, stop, run, .. } = relaying(terms.clone(), false);
        let (sink, got) = page();
        assert_eq!(term_attach(&handle.shared, "laptop", "s1", sink).unwrap_err(), CANNOT);
        assert_eq!(term_attach(&handle.shared, "nowhere", "s1", page().0).unwrap_err(), NOT_CONNECTED);
        send(&mut phone, &Up::TermAttach { sub: 1, machine: Some("laptop".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (1, term_error(CANNOT)));
        // A Maya that is not connected may come back: the phone tries again.
        let lost = TermFrame { seq: 0, event: TermEvent::Lost };
        send(&mut phone, &Up::TermAttach { sub: 2, machine: Some("nowhere".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (2, lost.clone()));
        through_laptop(&handle);
        assert!(terms.sink.lock().unwrap().is_none(), "the assistant was asked for nothing");
        assert!(got.lock().unwrap().is_empty());
        assert!(lock(&handle.shared).relays.is_empty());
        stop.store(true, Ordering::SeqCst);
        assert_eq!(run.join().unwrap(), Ok(()));
        wait_until(|| !handle.status().assistants.iter().any(|a| a.name == "laptop" && a.connected));
        assert_eq!(term_attach(&handle.shared, "laptop", "s1", page().0).unwrap_err(), NOT_CONNECTED, "a paired Maya that is away");
        send(&mut phone, &Up::TermAttach { sub: 3, machine: Some("laptop".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (3, lost));
        assert!(lock(&handle.shared).relays.is_empty());
        handle.stop();
    }

    #[test]
    fn an_assistant_that_leaves_tells_its_viewers_they_are_lost() {
        let terms = Arc::new(FakeTerms::default());
        let Relaying { handle, mut phone, stop, run, .. } = relaying(terms.clone(), true);
        send(&mut phone, &Up::TermAttach { sub: 1, machine: Some("laptop".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (1, attached()));
        let (sink, got) = page();
        let sub = term_attach(&handle.shared, "laptop", "s1", sink).unwrap();
        wait_until(|| !got.lock().unwrap().is_empty());
        stop.store(true, Ordering::SeqCst);
        assert_eq!(run.join().unwrap(), Ok(()));
        let lost = TermFrame { seq: 0, event: TermEvent::Lost };
        assert_eq!(next_term(&mut phone), (1, lost.clone()));
        wait_until(|| got.lock().unwrap().len() == 2);
        assert_eq!(got.lock().unwrap()[1], lost);
        assert!(lock(&handle.shared).relays.is_empty());
        // Both let the sub go: its keys have nowhere to go.
        assert_eq!(term_input(&handle.shared, sub, "aGk=".into()), Err("This terminal is not open here.".into()));
        send(&mut phone, &Up::TermInput { sub: 1, data: "aGk=".into() });
        assert_eq!(next_term(&mut phone), (1, term_error("This terminal is not open here.")));
        handle.stop();
    }

    #[test]
    fn an_ended_session_ends_its_relay() {
        let terms = Arc::new(FakeTerms::default());
        let Relaying { handle, mut phone, stop, run, .. } = relaying(terms.clone(), true);
        send(&mut phone, &Up::TermAttach { sub: 1, machine: Some("laptop".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (1, attached()));
        let sink = terms.sink.lock().unwrap().take().unwrap();
        assert!(sink(TermEvent::Exit));
        assert_eq!(next_term(&mut phone), (1, TermFrame { seq: 1, event: TermEvent::Exit }));
        assert!(lock(&handle.shared).relays.is_empty());
        // The assistant is told to let go of it.
        wait_until(|| !terms.detached.lock().unwrap().is_empty());
        // What the assistant still sends for it goes nowhere.
        sink(TermEvent::Output { data: "eQ==".into() });
        through_laptop(&handle);
        no_term_frame(&mut phone);
        send(&mut phone, &Up::TermInput { sub: 1, data: "aGk=".into() });
        assert_eq!(next_term(&mut phone), (1, term_error("This terminal is not open here.")), "the phone's sub ended with it");
        assert!(terms.inputs.lock().unwrap().is_empty());
        stop.store(true, Ordering::SeqCst);
        assert_eq!(run.join().unwrap(), Ok(()));
        handle.stop();
    }

    #[test]
    fn an_assistant_s_error_ends_the_relay() {
        let terms = Arc::new(FakeTerms { fail: AtomicBool::new(true), ..Default::default() });
        let Relaying { handle, mut phone, stop, run, .. } = relaying(terms.clone(), true);
        send(&mut phone, &Up::TermAttach { sub: 1, machine: Some("laptop".into()), session: "gone".into() });
        assert_eq!(next_term(&mut phone), (1, term_error(NOT_RUNNING)));
        assert!(lock(&handle.shared).relays.is_empty());
        terms.fail.store(false, Ordering::SeqCst);
        send(&mut phone, &Up::TermAttach { sub: 2, machine: Some("laptop".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (2, attached()));
        // The assistant cannot read the keys: it ends its view, and so does every relay.
        send(&mut phone, &Up::TermInput { sub: 2, data: "not base64!".into() });
        assert_eq!(next_term(&mut phone), (2, term_error("The keys could not be read.")));
        assert!(lock(&handle.shared).relays.is_empty());
        send(&mut phone, &Up::TermInput { sub: 2, data: "aGk=".into() });
        assert_eq!(next_term(&mut phone), (2, term_error("This terminal is not open here.")));
        through_laptop(&handle);
        assert!(terms.inputs.lock().unwrap().is_empty());
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW], "the assistant let it go on its own");
        stop.store(true, Ordering::SeqCst);
        assert_eq!(run.join().unwrap(), Ok(()));
        handle.stop();
    }

    #[test]
    fn an_assistant_that_reconnects_tells_its_viewers_they_are_lost_so_they_attach_again() {
        let terms = Arc::new(FakeTerms::default());
        let Relaying { handle, mut phone, stop, run, key, port } = relaying(terms.clone(), true);
        send(&mut phone, &Up::TermAttach { sub: 1, machine: Some("laptop".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (1, attached()));
        let (sink, got) = page();
        let sub = term_attach(&handle.shared, "laptop", "s1", sink).unwrap();
        wait_until(|| !got.lock().unwrap().is_empty());
        // The same Maya connects again; the old connection goes.
        let mut again = connect_as(&handle, port, &key, "laptop", &[CAP_TERMINAL]);
        assert!(matches!(recv(&mut again), Down::Welcome { .. }));
        let lost = TermFrame { seq: 0, event: TermEvent::Lost };
        assert_eq!(next_term(&mut phone), (1, lost.clone()));
        wait_until(|| got.lock().unwrap().len() == 2);
        assert_eq!(got.lock().unwrap()[1], lost);
        assert!(lock(&handle.shared).relays.is_empty());
        // Attaching again reaches the new connection.
        assert!(term_attach(&handle.shared, "laptop", "s1", page().0).is_ok());
        let Down::TermAttach { sub: again_sub, session } = recv(&mut again) else { panic!("expected term_attach") };
        assert!(again_sub > sub, "a new relay");
        assert_eq!(session, "s1");
        stop.store(true, Ordering::SeqCst);
        assert!(run.join().is_ok());
        handle.stop();
    }

    #[test]
    fn keys_for_a_relay_whose_assistant_is_being_replaced_wait_for_its_lost() {
        let (tx, rx) = channel();
        let mut s = Server::new(GroupCopy::default(), group::me(&NetworkConfig::default(), "bWFpbg=="), "main".into());
        // The assistant's new connection is in; the old one, the relay's, has not left yet.
        s.conns.insert("a".into(), Conn { tx, serial: 2, work_sent: None, routines_sent: None, relayed: false });
        s.relays.insert(7, Relay { assistant: "a".into(), assistant_serial: 1, to: RelayTo::Page(Arc::new(Mutex::new(page().0))) });
        let shared = Arc::new(Mutex::new(s));
        assert_eq!(term_input(&shared, 7, "aGk=".into()), Ok(()), "not an error: that would end the view");
        assert!(rx.try_recv().is_err(), "the new connection never streamed it");
        assert!(lock(&shared).relays.contains_key(&7), "kept, for its Lost");
        lock(&shared).conns.clear();
        assert_eq!(term_input(&shared, 7, "aGk=".into()), Ok(()));
        assert!(lock(&shared).relays.contains_key(&7));
    }

    #[test]
    fn a_mirror_that_leaves_detaches_from_the_assistant() {
        let terms = Arc::new(FakeTerms::default());
        let Relaying { handle, mut phone, stop, run, .. } = relaying(terms.clone(), true);
        send(&mut phone, &Up::TermAttach { sub: 1, machine: Some("laptop".into()), session: "s1".into() });
        assert_eq!(next_term(&mut phone), (1, attached()));
        drop(phone);
        wait_until(|| !terms.detached.lock().unwrap().is_empty());
        assert_eq!(*terms.detached.lock().unwrap(), [VIEW]);
        assert!(lock(&handle.shared).relays.is_empty());
        stop.store(true, Ordering::SeqCst);
        assert_eq!(run.join().unwrap(), Ok(()));
        handle.stop();
    }

    fn key_of(k: &Keypair) -> String {
        crate::net::identity::encode_key(&k.public)
    }

    /// The next group the main sends for which `f` holds.
    fn group_where(ch: &mut Client, f: impl Fn(&crate::net::group::GroupCopy) -> bool) -> crate::net::group::GroupCopy {
        loop {
            let g = recv_group(ch);
            if f(&g) {
                return g;
            }
        }
    }

    fn hello_with_group(name: &str, copy: crate::net::group::GroupCopy) -> Up {
        let mut hello = hello_up(name, &[]);
        if let Up::Hello { group, .. } = &mut hello {
            *group = Some(copy);
        }
        hello
    }

    fn entry_of(handle: &ServerHandle, key: &str) -> crate::config::PairedAssistant {
        lock(&handle.shared).paired.iter().find(|p| p.key == key).cloned().expect("a live entry with this key")
    }

    #[test]
    fn a_member_gets_the_group_after_welcome() {
        let (handle, port) = test_server();
        let (mut a, _, a_key) = pair_client(&handle, port, "laptop");
        let Down::Group(g) = recv_raw(&mut a) else { panic!("expected the group right after welcome") };
        assert!(g.members.iter().any(|m| m.key == key_of(&a_key)), "{g:?}");
        let main = key_of_main(&handle);
        let own = g.members.iter().find(|m| m.key == main).expect("the main's own entry");
        assert_eq!(own.id, main, "the main's own entry has its key as its id");
        handle.stop();
    }

    fn key_of_main(handle: &ServerHandle) -> String {
        crate::net::identity::encode_key(&handle.public_key())
    }

    #[test]
    fn pairing_sends_the_group_to_everyone_connected() {
        let (handle, port) = test_server();
        let (mut a, _, _) = pair_client(&handle, port, "laptop");
        recv_group(&mut a);
        let (_b, _, b_key) = pair_client(&handle, port, "mini");
        let g = recv_group(&mut a);
        assert!(g.members.iter().any(|m| m.key == key_of(&b_key)), "{g:?}");
        handle.stop();
    }

    #[test]
    fn remove_member_tombstones_and_tells_the_others() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut a, _, a_key) = pair_client(&handle, port, "laptop");
        let (mut b, _, _) = pair_client(&handle, port, "mini");
        let a_key = key_of(&a_key);
        handle.remove_member(&a_key).unwrap();
        assert_eq!(recv(&mut a), Down::Bye { reason: "removed".into() });
        let g = group_where(&mut b, |g| g.removed.iter().any(|r| r.key == a_key));
        assert!(!g.members.iter().any(|m| m.key == a_key));
        let saved = counter.saved_group.lock().unwrap().clone();
        assert!(saved.removed.iter().any(|r| r.key == a_key), "the tombstone is saved: {saved:?}");
        assert!(!saved.members.iter().any(|m| m.key == a_key));
        assert!(!handle.status().assistants.iter().any(|x| x.name == "laptop"));
        assert_eq!(counter.saves_outside_lock.load(Ordering::SeqCst), 0);
        handle.stop();
    }

    #[test]
    fn a_removed_key_is_refused_after_a_restart() {
        let a = Keypair::generate();
        let tomb = crate::config::PairedAssistant { id: "a1".into(), name: "laptop".into(), hostname: "h".into(), platform: "macos".into(), key: key_of(&a), address: String::new(), last_seen: None, mirror: false, generation: 2 };
        let config = NetworkConfig { removed: vec![tomb], group_version: 2, ..Default::default() };
        let handle = start_with(Arc::new(Counter::default()), Arc::new(Mutex::new(config)), 0, Arc::new(Keypair::generate())).unwrap();
        let mut ch = connect_as(&handle, handle.port(), &a, "laptop", &[]);
        assert_eq!(recv_raw(&mut ch), Down::Bye { reason: "removed".into() });
        assert!(handle.status().assistants.is_empty());
        handle.stop();
    }

    #[test]
    fn a_member_removed_while_away_is_told_on_return() {
        let (handle, port) = test_server();
        let (a, a_id, a_kp) = pair_client(&handle, port, "laptop");
        let a_key = key_of(&a_kp);
        let live = entry_of(&handle, &a_key);
        drop(a);
        wait_until(|| !handle.status().assistants.iter().any(|x| x.id == a_id && x.connected));
        handle.remove_member(&a_key).unwrap();
        // It still holds itself as a live member, at the generation it paired with.
        let stale = crate::net::group::GroupCopy { version: live.generation, members: vec![live], removed: vec![], ..Default::default() };
        let mut ch = connect_hello(&handle, port, &a_kp, &hello_with_group("laptop", stale));
        assert_eq!(recv_raw(&mut ch), Down::Bye { reason: "removed".into() });
        assert!(handle.status().assistants.is_empty(), "its copy does not bring it back");
        handle.stop();
    }

    #[test]
    fn a_copy_from_a_member_removes_but_never_adds() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut a, _, a_kp) = pair_client(&handle, port, "laptop");
        let (b, b_id, b_kp) = pair_client(&handle, port, "mini");
        drop(b);
        wait_until(|| !handle.status().assistants.iter().any(|x| x.id == b_id && x.connected));
        let a_key = key_of(&a_kp);
        let mut tomb = entry_of(&handle, &a_key);
        tomb.generation += 5;
        let stranger = crate::config::PairedAssistant { id: "c1".into(), name: "stranger".into(), hostname: "h".into(), platform: "macos".into(), key: key_of(&Keypair::generate()), address: String::new(), last_seen: None, mirror: false, generation: 1 };
        let before = lock(&handle.shared).version;
        let copy = crate::net::group::GroupCopy { version: 50, members: vec![stranger.clone()], removed: vec![tomb], ..Default::default() };
        let mut b = connect_hello(&handle, port, &b_kp, &hello_with_group("mini", copy));
        assert!(matches!(recv(&mut b), Down::Welcome { .. }));
        assert_eq!(recv(&mut a), Down::Bye { reason: "removed".into() });
        {
            let s = lock(&handle.shared);
            assert!(!s.paired.iter().any(|p| p.key == a_key), "A is removed");
            assert!(s.removed.iter().any(|r| r.key == a_key));
            assert!(!s.paired.iter().any(|p| p.key == stranger.key), "a member the main never had is not added");
            assert_eq!(s.version, before + 1, "the main's own next version, never the copy's");
        }
        let g = recv_group(&mut b);
        assert!(g.removed.iter().any(|r| r.key == a_key) && !g.members.iter().any(|m| m.key == stranger.key), "{g:?}");
        assert!(counter.saved_group.lock().unwrap().removed.iter().any(|r| r.key == a_key), "the removal is saved");
        handle.stop();
    }

    #[test]
    fn remove_member_request_works_without_mirroring() {
        let (handle, port) = test_server();
        let (mut x, _, _) = pair_client(&handle, port, "laptop");
        let (mut b, _, b_kp) = pair_client(&handle, port, "mini");
        let b_key = key_of(&b_kp);
        send(&mut x, &Up::Request { id: 1, machine: None, request: Request::RemoveMember { key: b_key.clone() } });
        assert_eq!(recv(&mut x), Down::Response { id: 1, ok: true, error: None, data: None });
        assert_eq!(recv(&mut b), Down::Bye { reason: "removed".into() });
        assert!(!lock(&handle.shared).paired.iter().any(|p| p.key == b_key));
        handle.stop();
    }

    #[test]
    fn a_pairing_that_cannot_be_saved_leaves_the_group_as_it_was_saved_and_sends_nothing() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut a, _, _) = pair_client(&handle, port, "laptop");
        recv_group(&mut a);
        let before = lock(&handle.shared).version;
        assert_eq!(counter.saved_group.lock().unwrap().version, before);
        counter.fail_saves.store(true, Ordering::SeqCst);
        let (code, _) = handle.open_pairing(now_ms()).unwrap();
        let mut raw = connect(port);
        let (noise, _) = secure::pair(&mut raw, &Keypair::generate(), &code, soon(), &|| false).unwrap();
        let mut ws = Channel::new(raw, noise);
        send(&mut ws, &hello_up("desk", &[]));
        assert!(matches!(recv(&mut ws), Down::Bye { reason } if reason == PAIRING_NOT_SAVED));
        wait_until(|| handle.ctx.live.load(Ordering::SeqCst) == 1);
        assert_eq!(lock(&handle.shared).version, before, "the version is the one saved");
        let end = Instant::now() + Duration::from_millis(400);
        while Instant::now() < end {
            if let Ok(Got::Text(t)) = a.read() {
                assert!(!matches!(decode_down(&t).unwrap(), Down::Group(_)), "a group that was never saved went out");
            }
        }
        handle.stop();
    }

    /// `me`, paired with the test main, connected to it as if through the
    /// relay: the main serves a loopback socket as a relayed one. Returns
    /// the device's run, which ends when its connection does.
    fn relayed_device(handle: &ServerHandle, me: &Keypair) -> std::thread::JoinHandle<Result<(), String>> {
        let gen = lock(&handle.shared).relay_gen;
        relayed_device_of(handle, me, gen)
    }

    /// `relayed_device`, for a socket opened while the group's relay was at `gen`.
    fn relayed_device_of(handle: &ServerHandle, me: &Keypair, gen: u64) -> std::thread::JoinHandle<Result<(), String>> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let device = std::thread::spawn(move || {
            let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream.set_read_timeout(Some(TICK)).unwrap();
            tungstenite::client::client(format!("ws://127.0.0.1:{port}/"), Stream::Plain(stream)).unwrap().0
        });
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(TICK)).unwrap();
        let ws = tungstenite::accept(Stream::Plain(stream)).unwrap();
        let source = Source::Relayed(me.public_b64());
        lock(&handle.ctx.pre_auth).take(&source).unwrap();
        let ctx = handle.ctx.clone();
        std::thread::spawn(move || serve_relayed(&ctx, ws, PreAuth(&ctx, source), Instant::now() + PRE_AUTH_DEADLINE, gen));
        let ws = device.join().unwrap();
        let config = NetworkConfig { role: NetworkRole::Assistant, main_key: key_of(&handle.ctx.identity), ..Default::default() };
        let me = me.clone();
        std::thread::spawn(move || client::run_once_over(ws, &config, &me, Arc::new(FakeExec::default()), Arc::new(FakeClientNotify::default()), &AtomicBool::new(false)))
    }

    #[test]
    fn clearing_the_relay_ends_the_connections_that_came_through_it() {
        let (handle, port) = test_server();
        let (lan, _, a_kp) = pair_client(&handle, port, "laptop");
        drop(lan);
        let (mut b, _, _) = pair_client(&handle, port, "desk");
        wait_until(|| handle.status().assistants.iter().filter(|x| x.connected).count() == 1);
        let info = crate::net::relay_proto::RelayInfo { address: "127.0.0.1:1".into(), account: "t".into() };
        handle.set_relay(Some(info)).unwrap();
        let run = relayed_device(&handle, &a_kp);
        wait_until(|| handle.status().assistants.iter().filter(|x| x.connected).count() == 2);
        handle.set_relay(None).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while !run.is_finished() {
            assert!(Instant::now() < end, "the relayed connection is still up");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(run.join().unwrap(), Err("The main Maya closed the connection (the group no longer uses that relay).".into()), "the main closed it, and the device tries again");
        // The LAN connection stays.
        let _ = recv_group(&mut b);
        assert!(handle.status().assistants.iter().any(|x| x.name == "desk" && x.connected));
        handle.stop();
    }

    /// Writes a 1000-byte frame header (`masked` for a client's) on `tcp`,
    /// then its body a byte every 20 ms, well within a read tick: 20 s in all.
    fn dribble(tcp: TcpStream, first: u8, masked: bool) {
        use std::io::Write;
        std::thread::spawn(move || {
            let mut tcp = tcp;
            let header: &[u8] = if masked { &[first, 0xFE, 0x03, 0xE8, 1, 2, 3, 4] } else { &[first, 126, 0x03, 0xE8] };
            if tcp.write_all(header).is_err() {
                return;
            }
            for _ in 0..1000 {
                if tcp.write_all(b"x").is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
    }

    /// Waits up to 5 s for `t` to end; returns how long it took.
    fn ends_within<T>(t: &std::thread::JoinHandle<T>, what: &str) -> Duration {
        let since = Instant::now();
        while !t.is_finished() {
            assert!(since.elapsed() < Duration::from_secs(5), "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
        since.elapsed()
    }

    #[test]
    fn a_relayed_device_dribbling_a_frame_is_cut_off_once_the_relay_is_left() {
        let (handle, port) = test_server();
        let (lan, _, a_kp) = pair_client(&handle, port, "laptop");
        drop(lan);
        wait_until(|| !handle.status().assistants.iter().any(|x| x.connected));
        let info = crate::net::relay_proto::RelayInfo { address: "127.0.0.1:1".into(), account: "t".into() };
        handle.set_relay(Some(info)).unwrap();
        let gen = lock(&handle.shared).relay_gen;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let device = std::thread::spawn(move || {
            let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream.set_read_timeout(Some(TICK)).unwrap();
            tungstenite::client::client(format!("ws://127.0.0.1:{port}/"), Stream::Plain(stream)).unwrap().0
        });
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(TICK)).unwrap();
        let ws = tungstenite::accept(Stream::Plain(stream)).unwrap();
        let source = Source::Relayed(a_kp.public_b64());
        lock(&handle.ctx.pre_auth).take(&source).unwrap();
        let ctx = handle.ctx.clone();
        let serving = std::thread::spawn(move || serve_relayed(&ctx, ws, PreAuth(&ctx, source), Instant::now() + PRE_AUTH_DEADLINE, gen));
        let mut raw = device.join().unwrap();
        let tcp = super::super::tcp_clone(&raw).unwrap();
        let noise = secure::connect(&mut raw, &a_kp, &handle.public_key(), soon(), &|| false).unwrap();
        let mut ch = Channel::new(raw, noise);
        send(&mut ch, &hello_up("laptop", &[]));
        assert!(matches!(recv(&mut ch), Down::Welcome { .. }));
        wait_until(|| handle.status().assistants.iter().any(|x| x.connected));
        // The main is reading a frame it will not have for 20 s when the relay is left.
        dribble(tcp, 0x82, true);
        std::thread::sleep(Duration::from_millis(200));
        handle.set_relay(None).unwrap();
        let took = ends_within(&serving, "the relayed connection is still served");
        assert!(took < Duration::from_secs(3), "{took:?}");
        handle.stop();
    }

    /// A stand-in relay on plain TCP that lets the main in as reachable,
    /// then dribbles a frame; returns the main's socket to it.
    fn dribbling_control_relay() -> Ws {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (tcp, _) = l.accept().unwrap();
            let raw = tcp.try_clone().unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let Ok(Message::Text(_)) = ws.read() else { return };
            if secure::check_key(&mut ws, "t", soon(), &|| false).is_err() {
                return;
            }
            let ok = Message::text(crate::net::relay_proto::encode(&RelayMsg::Ok { version: 0 }));
            let _ = ws.send(ok.clone());
            let Ok(Message::Text(_)) = ws.read() else { return };
            let _ = ws.send(ok);
            dribble(raw, 0x81, false);
            while ws.read().is_ok() {}
        });
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        tcp.set_read_timeout(Some(TICK)).unwrap();
        tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        tungstenite::client::client(format!("ws://127.0.0.1:{port}/"), Stream::Plain(tcp)).unwrap().0
    }

    /// Holds a control socket to a dribbling relay on its own thread, as
    /// the relay host would for the group's relay `info` at `gen`.
    fn hold_dribbling(handle: &ServerHandle, info: &crate::net::relay_proto::RelayInfo) -> std::thread::JoinHandle<Result<(), String>> {
        let gen = lock(&handle.shared).relay_gen;
        let mut ws = dribbling_control_relay();
        let (ctx, info) = (handle.ctx.clone(), info.clone());
        std::thread::spawn(move || watch_control(&ctx, &info, gen, &mut ws, 1, Instant::now() + RELAY_DEADLINE, &mut 0))
    }

    #[test]
    fn a_control_socket_whose_relay_dribbles_a_frame_ends_at_the_silence_limit_or_when_the_relay_is_left() {
        let (handle, _) = test_server();
        let info = crate::net::relay_proto::RelayInfo { address: "127.0.0.1:1".into(), account: "t".into() };
        handle.set_relay(Some(info.clone())).unwrap();
        // The silence limit: no whole frame for 300 ms.
        handle.ctx.relay_silence_ms.store(300, Ordering::SeqCst);
        let held = hold_dribbling(&handle, &info);
        let took = ends_within(&held, "the control socket outlived its silence limit");
        assert!(took < Duration::from_secs(2), "{took:?}");
        assert!(held.join().unwrap().is_err(), "a silent relay is a lost one");
        // Stop using the relay: the control socket ends at once.
        handle.ctx.relay_silence_ms.store(RELAY_SILENCE.as_millis() as u64, Ordering::SeqCst);
        let held = hold_dribbling(&handle, &info);
        std::thread::sleep(Duration::from_millis(300));
        handle.set_relay(None).unwrap();
        let took = ends_within(&held, "the control socket outlived its relay");
        assert!(took < Duration::from_secs(1), "{took:?}");
        assert_eq!(held.join().unwrap(), Ok(()), "a relay left is no failure");
        handle.stop();
    }

    #[test]
    fn the_relay_can_be_left_for_now_without_a_save() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (lan, _, a_kp) = pair_client(&handle, port, "laptop");
        drop(lan);
        wait_until(|| !handle.status().assistants.iter().any(|x| x.connected));
        let info = crate::net::relay_proto::RelayInfo { address: "127.0.0.1:1".into(), account: "t".into() };
        handle.set_relay(Some(info.clone())).unwrap();
        let run = relayed_device(&handle, &a_kp);
        wait_until(|| handle.status().assistants.iter().any(|x| x.connected));
        let (gen, version) = {
            let s = lock(&handle.shared);
            (s.relay_gen, s.version)
        };
        // Nothing can be saved (a read-only disk): the relay is left all the same.
        counter.fail_saves.store(true, Ordering::SeqCst);
        handle.leave_relay_for_now();
        assert_eq!(lock(&handle.shared).relay, None);
        assert!(lock(&handle.shared).relay_gen > gen, "its sockets are no longer let in");
        assert_eq!(lock(&handle.shared).version, version, "nothing was saved, so the group's version stays");
        assert_eq!(counter.saved_group.lock().unwrap().relay, Some(info), "and nothing saved");
        let took = ends_within(&run, "the relayed connection is still up");
        assert!(took < Duration::from_secs(3), "{took:?}");
        assert_eq!(run.join().unwrap(), Err("The main Maya closed the connection (the group no longer uses that relay).".into()));
        wait_until(|| handle.status().relay.is_none());
        handle.stop();
    }

    #[test]
    fn a_relayed_socket_opened_before_the_relay_changed_is_not_let_in() {
        let (handle, port) = test_server();
        let (lan, _, a_kp) = pair_client(&handle, port, "laptop");
        drop(lan);
        let info = crate::net::relay_proto::RelayInfo { address: "127.0.0.1:1".into(), account: "t".into() };
        handle.set_relay(Some(info.clone())).unwrap();
        let opened = lock(&handle.shared).relay_gen;
        // Stop using the relay, then use it again: either way the socket's relay is gone.
        handle.set_relay(None).unwrap();
        handle.set_relay(Some(info)).unwrap();
        assert!(lock(&handle.shared).relay_gen > opened);
        // A socket the old relay put through finishes its handshake only now.
        let run = relayed_device_of(&handle, &a_kp, opened);
        let end = Instant::now() + Duration::from_secs(5);
        while !run.is_finished() {
            assert!(Instant::now() < end, "the socket of the old relay got in");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(run.join().unwrap(), Err("The main Maya closed the connection (the group no longer uses that relay).".into()));
        assert!(!handle.status().assistants.iter().any(|x| x.connected), "never counted as connected");
        // One opened under the current relay gets in.
        let _run = relayed_device(&handle, &a_kp);
        wait_until(|| handle.status().assistants.iter().any(|x| x.connected));
        handle.stop();
    }

    #[test]
    fn set_relay_saves_raises_the_version_and_tells_every_member() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut a, _, _) = pair_client(&handle, port, "laptop");
        let _ = recv_group(&mut a);
        let before = lock(&handle.shared).version;
        // Nothing listens there: the relay host only reports it unreachable.
        let info = crate::net::relay_proto::RelayInfo { address: "127.0.0.1:1".into(), account: "t".into() };
        lock(&handle.shared).handover = true;
        assert_eq!(handle.set_relay(Some(info.clone())), Err(HANDOVER_RUNNING.into()));
        lock(&handle.shared).handover = false;
        counter.fail_saves.store(true, Ordering::SeqCst);
        assert_eq!(handle.set_relay(Some(info.clone())), Err("disk full".into()));
        assert_eq!(lock(&handle.shared).relay, None, "nothing changes when it cannot be saved");
        counter.fail_saves.store(false, Ordering::SeqCst);
        handle.set_relay(Some(info.clone())).unwrap();
        assert_eq!(counter.saved_group.lock().unwrap().relay, Some(info.clone()));
        assert_eq!(lock(&handle.shared).version, before + 1);
        let g = recv_group(&mut a);
        assert_eq!((g.version, g.relay), (before + 1, Some(info.clone())));
        handle.set_relay(Some(info)).unwrap();
        assert_eq!(lock(&handle.shared).version, before + 1, "the same relay changes nothing");
        wait_until(|| handle.status().relay.is_some_and(|r| r.state == RelayState::Unreachable));
        handle.set_relay(None).unwrap();
        wait_until(|| handle.status().relay.is_none());
        handle.stop();
        assert_eq!(handle.set_relay(None), Err(MAIN_STOPPING.into()));
    }

    #[test]
    fn no_member_is_removed_during_a_handover_or_once_the_main_stops() {
        let (handle, port) = test_server();
        let (_a, _, a_kp) = pair_client(&handle, port, "laptop");
        let a_key = key_of(&a_kp);
        lock(&handle.shared).handover = true;
        assert_eq!(handle.remove_member(&a_key), Err(HANDOVER_RUNNING.into()));
        assert!(lock(&handle.shared).paired.iter().any(|p| p.key == a_key), "still a member");
        lock(&handle.shared).handover = false;
        handle.stop();
        assert_eq!(handle.remove_member(&a_key), Err(MAIN_STOPPING.into()));
        assert!(lock(&handle.shared).paired.iter().any(|p| p.key == a_key), "still a member");
    }

    #[test]
    fn the_main_cannot_be_removed() {
        let (handle, port) = test_server();
        let (mut x, _, _) = pair_client(&handle, port, "laptop");
        send(&mut x, &Up::Request { id: 2, machine: None, request: Request::RemoveMember { key: key_of_main(&handle) } });
        assert_eq!(recv(&mut x), Down::Response { id: 2, ok: false, error: Some(MAIN_NOT_REMOVABLE.into()), data: None });
        assert_eq!(handle.remove_member(&key_of_main(&handle)), Err(MAIN_NOT_REMOVABLE.into()));
        handle.stop();
    }

    #[test]
    fn promote_hands_over_the_tombstones_and_the_version() {
        let (handle, port) = test_server();
        let (mut g, g_id, _) = pair_with_caps(&handle, port, "laptop", &["follow", "lead"]);
        let (gone, _, gone_kp) = pair_client(&handle, port, "old");
        drop(gone);
        handle.remove_member(&key_of(&gone_kp)).unwrap();
        let version = lock(&handle.shared).version;
        let h = handle.clone();
        let t = std::thread::spawn(move || h.promote_with_timeout(&g_id, Duration::from_millis(500)));
        let Down::Command { kind: CommandKind::Promote { list, removed, version: sent, .. }, .. } = recv(&mut g) else { panic!("expected promote") };
        assert!(removed.iter().any(|r| r.key == key_of(&gone_kp)), "{removed:?}");
        assert_eq!(sent, version);
        assert_eq!(list.last().unwrap().id, key_of_main(&handle), "the old main's own entry has its key as its id");
        let _ = t.join();
        handle.stop();
    }

    /// The old main's redirect listener: its group holds `members` and the
    /// tombstones `removed`, and it points to `to`.
    fn redirect_server(members: Vec<crate::config::PairedAssistant>, removed: Vec<crate::config::PairedAssistant>, to: MoveTarget) -> (ServerHandle, u16) {
        let view = NetworkConfig { role: NetworkRole::Assistant, assistants: members, removed, group_version: 5, ..Default::default() };
        let handle = start_redirect(Arc::new(Mutex::new(view)), 0, Arc::new(Keypair::generate()), to).unwrap();
        let port = handle.port();
        (handle, port)
    }

    /// `run_once` for a client of the redirect, stopped (and failed) if it
    /// has not ended within 5 s.
    fn run_bounded(config: NetworkConfig, key: &Keypair, notify: Arc<Leader>) -> Result<(), String> {
        let (stop, k) = (Arc::new(AtomicBool::new(false)), key.clone());
        let s = stop.clone();
        let run = std::thread::spawn(move || client::run_once(&config, &k, Arc::new(NoSessions), notify, &s, None));
        let end = Instant::now() + Duration::from_secs(5);
        while !run.is_finished() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        let ended = run.is_finished();
        stop.store(true, Ordering::SeqCst);
        let out = run.join().unwrap();
        assert!(ended, "the client was still connected after 5 s");
        out
    }

    fn new_main_at(key: &str) -> MoveTarget {
        MoveTarget { host: "10.0.0.9".into(), port: 5001, key: key.into() }
    }

    #[test]
    fn a_returning_member_is_moved_to_the_new_main() {
        let (a, t, g) = (Keypair::generate(), Keypair::generate().public_b64(), Keypair::generate().public_b64());
        let (handle, port) = redirect_server(vec![a_member(&a.public_b64(), "laptop"), a_member(&t, "new main"), a_member(&g, "gone")], vec![], new_main_at(&t));
        // A pinned the old main's key, and its copy says G was removed.
        let mut tomb = a_member(&g, "gone");
        tomb.generation = 9;
        let config = NetworkConfig { assistants: vec![a_member(&t, "new main"), a_member(&key_of_main(&handle), "old main")], removed: vec![tomb], ..assistant_config(port, &handle) };
        let notify = Arc::new(Leader { caps: vec!["follow".into()], ..Default::default() });
        let out = run_bounded(config, &a, notify.clone());
        assert_eq!(out, Err(client::MOVED.into()));
        assert_eq!(*notify.moved.lock().unwrap(), Some(("10.0.0.9".into(), 5001, t.clone())));
        let groups = notify.groups.lock().unwrap().clone();
        assert!(groups.last().is_some_and(|g| g.members.iter().any(|m| m.key == t)), "the group came before the move");
        let s = lock(&handle.shared);
        assert!(s.paired.iter().any(|p| p.key == g), "a redirect merges nothing");
        assert!(s.boards.is_empty() && s.conns.is_empty(), "and keeps no boards or connections");
        drop(s);
        handle.stop();
    }

    #[test]
    fn the_redirect_hands_over_a_main_paired_after_the_device_left() {
        let (a, t) = (Keypair::generate(), Keypair::generate().public_b64());
        let (handle, port) = redirect_server(vec![a_member(&a.public_b64(), "laptop"), a_member(&t, "new main")], vec![], new_main_at(&t));
        // A's own copy has never heard of T.
        let config = NetworkConfig { assistants: vec![a_member(&key_of_main(&handle), "old main"), a_member(&Keypair::generate().public_b64(), "mini")], ..assistant_config(port, &handle) };
        let notify = Arc::new(Leader { caps: vec!["follow".into()], ..Default::default() });
        let out = run_bounded(config, &a, notify.clone());
        assert_eq!(out, Err(client::MOVED.into()));
        assert_eq!(*notify.moved.lock().unwrap(), Some(("10.0.0.9".into(), 5001, t)));
        handle.stop();
    }

    #[test]
    fn a_stranger_gets_no_redirect() {
        let (a, t, x) = (Keypair::generate(), Keypair::generate().public_b64(), Keypair::generate());
        let (handle, port) = redirect_server(vec![a_member(&t, "new main")], vec![a_member(&a.public_b64(), "laptop")], new_main_at(&t));
        for (who, k) in [("a tombstoned key", &a), ("an unknown key", &x)] {
            let notify = Arc::new(Leader { caps: vec!["follow".into()], ..Default::default() });
            let out = run_bounded(assistant_config(port, &handle), k, notify.clone());
            assert_eq!(out, Err(client::REMOVED.into()), "{who}");
            assert_eq!(*notify.moved.lock().unwrap(), None, "{who}");
            assert!(notify.groups.lock().unwrap().is_empty(), "{who} gets no group");
        }
        // Nor does a code pair anything.
        assert!(handle.open_pairing(crate::store::now_ms()).is_err(), "a redirect opens no pairing");
        let config = NetworkConfig { role: NetworkRole::Assistant, main_host: "127.0.0.1".into(), main_port: port, ..Default::default() };
        let out = client::run_once(&config, &x, Arc::new(NoSessions), Arc::new(FakeClientNotify::default()), &AtomicBool::new(false), Some("123456"));
        assert_eq!(out, Err(client::WRONG_CODE.into()));
        assert!(lock(&handle.shared).paired.iter().all(|p| p.key == t), "nobody was paired");
        handle.stop();
    }

    fn close_op(id: &str) -> crate::work::action::Op {
        use crate::work::action::{CloseHow, CreatedBy, Op, OpKind};
        Op { id: id.into(), at: 5, by: CreatedBy::You, kind: OpKind::Close { item: "i1".into(), how: CloseHow::Done }, origin: None }
    }

    /// Every frame the main sent or queued for this Maya before the call.
    /// A pong goes out at once, ahead of frames still queued; the queue is
    /// emptied before the next read, so the second pong comes after them.
    fn until_pong(ch: &mut Client) -> Vec<Down> {
        let mut seen = vec![];
        for _ in 0..2 {
            send(ch, &Up::Ping);
            loop {
                match recv(ch) {
                    Down::Pong => break,
                    other => seen.push(other),
                }
            }
        }
        seen
    }

    #[test]
    fn an_older_peer_ignores_work() {
        // An older Maya does not know the type, so the frame fails to decode
        // into the error path its client logs and ignores.
        let s = encode(&Down::Work(crate::work::testing::snapshot(1)));
        assert!(s.starts_with(r#"{"type":"work""#), "{s}");
        assert!(decode_down(&s.replacen(r#""type":"work""#, r#""type":"work_v2""#, 1)).is_err(), "an unknown type does not decode");
        // A peer without `CAP_WORK` is never sent one, mirroring or not.
        let (handle, port) = test_server();
        handle.work(crate::work::testing::snapshot(1));
        let (mut old, _, _, _) = pair_client_caps(&handle, port, "old", &["mirror"]);
        let (mut plain, _, _, _) = pair_client_caps(&handle, port, "plain", &[]);
        handle.work(crate::work::testing::snapshot(2));
        for ch in [&mut old, &mut plain] {
            assert!(until_pong(ch).iter().all(|d| !matches!(d, Down::Work(_))), "no work for a peer without the cap");
        }
        handle.stop();
    }

    #[test]
    fn a_work_peer_gets_it_on_connect_and_on_change_only() {
        use crate::work::testing::snapshot;
        let (handle, port) = test_server();
        handle.work(snapshot(1));
        let (mut ch, id, me, _) = pair_client_caps(&handle, port, "laptop", &[CAP_WORK]);
        assert_eq!(recv(&mut ch), Down::Work(snapshot(1)), "the stored snapshot right after welcome");
        handle.work(snapshot(1));
        handle.work(snapshot(2));
        handle.work(snapshot(2));
        assert_eq!(until_pong(&mut ch), [Down::Work(snapshot(2))], "one frame per change, none for the same snapshot");
        // A Maya that connects later gets the latest one, once.
        drop(ch);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        let mut ch = connect_as(&handle, port, &me, "laptop", &[CAP_WORK]);
        assert!(matches!(recv(&mut ch), Down::Welcome { .. }));
        assert_eq!(recv(&mut ch), Down::Work(snapshot(2)));
        handle.work(snapshot(2));
        assert!(until_pong(&mut ch).is_empty(), "the snapshot it got on connect is not sent again");
        handle.stop();
    }

    fn mr(machine: &str) -> crate::routine::view::MachineRoutines {
        crate::routine::view::MachineRoutines { machine: machine.into(), ..Default::default() }
    }

    fn names(d: &Down) -> Vec<String> {
        let Down::Routines(s) = d else { panic!("expected routines, got {d:?}") };
        s.machines.iter().map(|m| m.machine.clone()).collect()
    }

    #[test]
    fn an_assistants_routines_reach_the_boards_and_tell_the_app() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut ch, _, _, _) = pair_client_caps(&handle, port, "laptop", &[CAP_ROUTINES]);
        send(&mut ch, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        until_pong(&mut ch);
        assert!(handle.boards().iter().all(|b| b.routines.is_none()), "none until it sends them");
        send(&mut ch, &Up::Routines(mr("ignored")));
        until_pong(&mut ch);
        let boards = handle.boards();
        let r = boards.iter().find(|b| b.machine == "laptop").and_then(|b| b.routines.clone()).expect("its routines");
        assert_eq!(r.machine, "laptop");
        assert!(!r.away);
        assert_eq!(counter.routines.load(Ordering::SeqCst), 1);
        handle.stop();
    }

    #[test]
    fn a_peers_routines_turn_away_when_it_disconnects_and_survive_a_reconnect() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut ch, id, me, _) = pair_client_caps(&handle, port, "laptop", &[CAP_ROUTINES]);
        send(&mut ch, &Up::Board { cards: vec![], dirs: vec![], agents: None, remembered: None, custom_agents: None });
        send(&mut ch, &Up::Routines(mr("laptop")));
        until_pong(&mut ch);
        let routines = |h: &ServerHandle| h.boards().iter().find(|b| b.machine == "laptop").and_then(|b| b.routines.clone());
        assert_eq!(routines(&handle).map(|r| r.away), Some(false));
        drop(ch);
        wait_until(|| !handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        assert_eq!(routines(&handle).map(|r| r.away), Some(true), "kept, and marked away");
        let mut ch = connect_as(&handle, port, &me, "laptop", &[CAP_ROUTINES]);
        assert!(matches!(recv(&mut ch), Down::Welcome { .. }));
        let back = routines(&handle).expect("kept across the reconnect, before its first board");
        assert!(!back.away);
        handle.stop();
    }

    #[test]
    fn a_peer_is_not_sent_its_own_routines() {
        let (handle, port) = test_server();
        let (mut laptop, _, _, _) = pair_client_caps(&handle, port, "laptop", &[CAP_ROUTINES]);
        let (mut pixel, _, _, _) = pair_client_caps(&handle, port, "Pixel", &[CAP_ROUTINES]);
        let snap = crate::routine::view::RoutinesSnapshot { machines: vec![mr("Mac"), mr("laptop"), mr("Pixel")] };
        handle.routines(snap.clone());
        let got = until_pong(&mut laptop);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(names(&got[0]), ["Mac", "Pixel"]);
        assert_eq!(names(&until_pong(&mut pixel)[0]), ["Mac", "laptop"]);
        handle.routines(snap);
        assert!(until_pong(&mut laptop).is_empty(), "the same snapshot is not sent again");
        handle.stop();
    }

    #[test]
    fn the_stored_routines_follow_welcome() {
        let (handle, port) = test_server();
        handle.routines(crate::routine::view::RoutinesSnapshot { machines: vec![mr("Mac"), mr("laptop")] });
        let (mut ch, _, _, _) = pair_client_caps(&handle, port, "laptop", &[CAP_ROUTINES]);
        assert_eq!(names(&recv(&mut ch)), ["Mac"], "right after welcome, without its own entry");
        let (mut plain, _, _, _) = pair_client_caps(&handle, port, "plain", &[CAP_WORK]);
        assert!(until_pong(&mut plain).iter().all(|d| !matches!(d, Down::Routines(_))));
        handle.routines(crate::routine::view::RoutinesSnapshot { machines: vec![mr("Mac")] });
        assert!(until_pong(&mut plain).iter().all(|d| !matches!(d, Down::Routines(_))), "never for a peer without the cap");
        handle.stop();
    }

    #[test]
    fn a_routine_request_is_answered_without_mirroring() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut ch, _, _, _) = pair_client_caps(&handle, port, "laptop", &[CAP_ROUTINES]);
        let run = Request::Routine(crate::routine::view::RoutineOp::RunNow { id: "routine-1".into() });
        send(&mut ch, &Up::Request { id: 1, machine: Some("laptop".into()), request: run.clone() });
        assert!(matches!(recv(&mut ch), Down::Response { id: 1, ok: true, .. }));
        assert_eq!(*counter.requests.lock().unwrap(), [(Some("laptop".to_string()), run)]);
        send(&mut ch, &Up::Request { id: 2, machine: None, request: Request::ListDirs });
        assert!(matches!(recv(&mut ch), Down::Response { id: 2, ok: false, .. }), "the gate still refuses the rest");
        handle.stop();
    }

    #[test]
    fn answering_or_reading_a_routines_log_needs_the_control_switch() {
        use crate::routine::view::RoutineOp;
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut plain, _, _, _) = pair_client_caps(&handle, port, "laptop", &[CAP_ROUTINES]);
        let answer = Request::Routine(RoutineOp::Answer { id: "q1".into(), answer: "yes".into() });
        let log = Request::Routine(RoutineOp::Log { id: "routine-1".into(), run: "r1".into() });
        for (id, request) in [(1, answer.clone()), (2, log)] {
            send(&mut plain, &Up::Request { id, machine: Some("laptop".into()), request });
            let Down::Response { id: got, ok: false, error: Some(e), .. } = recv(&mut plain) else { panic!("expected a refusal") };
            assert_eq!(got, id);
            assert!(e.starts_with("Answering or reading the log of another machine's routine works on ") && e.ends_with(", on the machine that runs it, or on the phone."), "{e}");
        }
        assert!(counter.requests.lock().unwrap().is_empty(), "never asked");
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror", CAP_ROUTINES]);
        send(&mut phone, &Up::Request { id: 3, machine: Some("laptop".into()), request: answer.clone() });
        let resp = loop {
            match recv(&mut phone) {
                r @ Down::Response { .. } => break r,
                _ => continue,
            }
        };
        assert!(matches!(resp, Down::Response { id: 3, ok: true, .. }), "{resp:?}");
        assert_eq!(*counter.requests.lock().unwrap(), [(Some("laptop".to_string()), answer)]);
        handle.stop();
    }

    #[test]
    fn a_member_cannot_create_a_routine_through_the_main() {
        use crate::routine::view::RoutineOp;
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let main = main_name_of(&NetworkConfig::default());
        let routine = crate::routine::Routine {
            id: String::new(),
            name: "Gmail check".into(),
            instructions: "Check my mail.".into(),
            agent: crate::model::Harness::ClaudeCode,
            custom: None,
            model: None,
            folder: None,
            schedule: crate::routine::Schedule::Manual,
            limit_min: 30,
            enabled: true,
            created_at: 0,
            herself: false,
        };
        let create = Request::Routine(RoutineOp::Create { routine });
        let (mut plain, _, _, _) = pair_client_caps(&handle, port, "laptop", &[CAP_ROUTINES]);
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror", CAP_ROUTINES]);
        for (ch, id) in [(&mut plain, 1), (&mut phone, 2)] {
            send(ch, &Up::Request { id, machine: Some("laptop".into()), request: create.clone() });
            let resp = loop {
                match recv(ch) {
                    r @ Down::Response { .. } => break r,
                    _ => continue,
                }
            };
            let Down::Response { id: got, ok: false, error: Some(e), .. } = resp else { panic!("expected a refusal: {resp:?}") };
            assert_eq!(got, id);
            assert_eq!(e, format!("New routines are made on their own machine, or by Maya on {main}."));
        }
        assert!(counter.requests.lock().unwrap().is_empty(), "never asked");
        handle.stop();
    }

    #[test]
    fn a_member_cannot_send_a_routine_command_past_the_gate() {
        use crate::routine::view::RoutineOp;
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let routine = crate::routine::Routine {
            id: String::new(),
            name: "Gmail check".into(),
            instructions: "Check my mail.".into(),
            agent: crate::model::Harness::ClaudeCode,
            custom: None,
            model: None,
            folder: None,
            schedule: crate::routine::Schedule::Manual,
            limit_min: 30,
            enabled: true,
            created_at: 0,
            herself: false,
        };
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror", CAP_ROUTINES]);
        let request = Request::Command(CommandKind::Routine { op: RoutineOp::Create { routine } });
        send(&mut phone, &Up::Request { id: 1, machine: Some("laptop".into()), request });
        let resp = loop {
            match recv(&mut phone) {
                r @ Down::Response { .. } => break r,
                _ => continue,
            }
        };
        let Down::Response { id: 1, ok: false, error: Some(e), .. } = resp else { panic!("expected a refusal: {resp:?}") };
        assert_eq!(e, "That cannot be requested.");
        assert!(counter.requests.lock().unwrap().is_empty(), "never asked");
        handle.stop();
    }

    #[test]
    fn an_assistant_without_mirror_may_send_actions_only() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut ch, _, _, offer) = pair_client_caps(&handle, port, "laptop", &[CAP_WORK]);
        assert_eq!(offer, None, "it did not ask to mirror");
        send(&mut ch, &Up::Request { id: 1, machine: None, request: Request::Action(close_op("op1")) });
        assert!(matches!(recv(&mut ch), Down::Response { id: 1, ok: true, .. }));
        // Answering a deployment, or starting a review, needs the mirror switch.
        let deploy = Request::Deployment { run_id: 99, repo: "Org/bedrock".into(), environment_ids: vec![11], approve: true };
        for (id, request) in [(2, deploy), (3, Request::Review { pr: crate::work::testing::pr(451) })] {
            send(&mut ch, &Up::Request { id, machine: None, request });
            let Down::Response { id: got, ok: false, error: Some(e), .. } = recv(&mut ch) else { panic!("expected a refusal") };
            assert_eq!(got, id);
            assert!(e.ends_with("has not allowed this Maya to control its sessions."), "{e}");
        }
        let asked: Vec<Request> = counter.requests.lock().unwrap().iter().map(|(_, r)| r.clone()).collect();
        assert_eq!(asked, [Request::Action(close_op("op1"))]);
        handle.stop();
    }

    #[test]
    fn a_mirroring_phones_deployment_answer_is_answered() {
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut phone, _, _, _) = pair_client_caps(&handle, port, "Pixel", &["mirror", CAP_WORK]);
        let deploy = Request::Deployment { run_id: 99, repo: "Org/bedrock".into(), environment_ids: vec![11], approve: false };
        send(&mut phone, &Up::Request { id: 1, machine: None, request: deploy.clone() });
        let resp = loop {
            match recv(&mut phone) {
                r @ Down::Response { .. } => break r,
                _ => continue,
            }
        };
        assert!(matches!(resp, Down::Response { id: 1, ok: true, .. }), "{resp:?}");
        assert_eq!(counter.requests.lock().unwrap().iter().map(|(_, r)| r.clone()).collect::<Vec<_>>(), [deploy]);
        handle.stop();
    }

    #[test]
    fn an_old_main_ignores_the_new_requests() {
        // What a main without these kinds does with them: the request fails to
        // decode, is logged and ignored, and the link stays up.
        let counter = Arc::new(Counter::default());
        let (handle, port) = test_server_with(counter.clone());
        let (mut ch, id, _, _) = pair_client_caps(&handle, port, "laptop", &["mirror"]);
        let unknown = r#"{"type":"request","id":1,"request":{"a_kind_from_the_future":{"x":1}}}"#;
        assert!(crate::net::protocol::decode_up(unknown).is_err());
        ch.send(unknown).unwrap();
        assert!(until_pong(&mut ch).is_empty(), "no answer and no bye for it");
        send(&mut ch, &Up::Request { id: 2, machine: None, request: Request::ListDirs });
        assert!(matches!(recv(&mut ch), Down::Response { id: 2, ok: true, .. }), "a later request is answered");
        assert!(handle.status().assistants.iter().any(|a| a.id == id && a.connected));
        assert_eq!(counter.requests.lock().unwrap().len(), 1);
        handle.stop();
    }

    mod tamper {
        include!("tamper_tests.rs");
    }
}
