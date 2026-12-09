//! The relay server: plain WebSocket behind Caddy, one blocking thread per
//! socket, as in `core/src/net`. A socket logs in (the join) or says hello
//! and proves its key; a member's socket then becomes a device asking for
//! its main or a main's data socket for one such request; only the main's
//! may become a control socket, hand the main role over or forget the group. A device's socket and the data socket
//! that answers it are spliced: every WebSocket message is copied
//! unchanged until either side closes.

use crate::accounts::{lock_file, Accounts, LoginError, SaveError};
use maya_core::config::PairedAssistant;
use maya_core::net::group::{merge_copy, GroupCopy};
use maya_core::net::identity::encode_key;
use maya_core::net::protocol::{MAX_FRAME, PRE_AUTH_FRAME};
use maya_core::net::relay_proto::{decode, encode, Decoded, RelayMsg, RELAY_VERSION};
use maya_core::net::secure::{check_key, Fail};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};
use tungstenite::handshake::HandshakeError;
use tungstenite::protocol::{Role, WebSocketConfig};
use tungstenite::{Message, WebSocket};

/// How long a blocking read waits before the thread looks at its flags.
const TICK: Duration = Duration::from_millis(50);
/// How often a WebSocket upgrade still waiting on its peer looks again.
const HANDSHAKE_POLL: Duration = Duration::from_millis(10);
/// How long a write may make no progress before the socket is given up.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// Sockets that have not yet proven a member's key, at once.
const MAX_PRE_AUTH: usize = 64;
/// How long a closing socket waits for its peer's close.
const CLOSE_GRACE: Duration = Duration::from_millis(500);
/// Argon2 checks at once. Each takes about 19 MiB, and as many sockets as
/// `MAX_PRE_AUTH` may log in together on an instance with 512 MB.
const ARGON2_AT_ONCE: usize = 2;

/// The password or the account name is wrong.
const WRONG_LOGIN: &str = "wrong login";
/// Too many wrong passwords: the account's login is locked for a while.
const LOCKED: &str = "locked";
/// The key is not a live member of the account's group.
const NOT_A_MEMBER: &str = "not a member";
/// The key is a member, but not the account's main: it may not be
/// reachable, hand the main role over or forget the group.
const NOT_THE_MAIN: &str = "not the main";
/// No main holds a control socket for that key, or it did not answer.
const NOT_REACHABLE: &str = "not reachable";
/// The account, or the relay, holds as many sockets as it allows.
const TOO_MANY: &str = "too many sockets";
/// The Maya speaks an older relay protocol.
const UPDATE_MAYA: &str = "update maya";
/// The Maya speaks a newer relay protocol.
const UPDATE_RELAY: &str = "update the relay";
/// A step did not finish in time, or an accept came for nothing waiting.
const TIMED_OUT: &str = "timed out";
/// A message that is not one the relay expects here.
const MALFORMED: &str = "malformed";
/// The accounts file could not be read again or written.
const NOT_SAVED: &str = "could not save";
/// How far ahead of the relay's version a control socket's copy may be and
/// still be taken whole (older and equal copies are too); a copy further
/// ahead gives only its removals, so one member cannot freeze the version
/// out of the main's reach.
const MAX_STEP: u64 = 1024;

/// The relay's limits. `Limits::default()` is what `start` uses; tests
/// lower them.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Sockets one account may hold once admitted.
    pub per_account: usize,
    /// Admitted sockets the relay holds in all.
    pub total: usize,
    /// Time to finish the WebSocket upgrade, `login`/`hello` and the key proof.
    pub pre_auth: Duration,
    /// How long a `connect` waits for the main's `accept`.
    pub incoming_wait: Duration,
    /// How often a control socket is pinged.
    pub ping_every: Duration,
    /// How long an admitted socket may say nothing before it is dropped.
    pub silent_after: Duration,
    /// Tests only: flips one bit of the first binary message after this
    /// many spliced messages, as a tampering relay would.
    #[doc(hidden)]
    pub flip_byte_after: Option<usize>,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            per_account: 32,
            total: 256,
            pre_auth: Duration::from_secs(10),
            incoming_wait: Duration::from_secs(10),
            ping_every: Duration::from_secs(30),
            silent_after: Duration::from_secs(90),
            flip_byte_after: None,
        }
    }
}

/// A running relay. Dropping it stops it.
pub struct RelayHandle {
    /// The address it listens on (the real port when started on port 0).
    pub addr: SocketAddr,
    /// What its threads share.
    ctx: Arc<Ctx>,
}

impl RelayHandle {
    /// Stops accepting and closes every socket within a tick; does not wait.
    pub fn stop(&self) {
        self.ctx.stop.store(true, Ordering::SeqCst);
    }

    /// The admitted sockets `account` holds (for tests).
    pub fn sockets(&self, account: &str) -> usize {
        lock(&self.ctx.live).sockets.values().filter(|e| e.account == account).count()
    }

    /// The admitted sockets the relay holds (for tests).
    pub fn total(&self) -> usize {
        lock(&self.ctx.live).sockets.len()
    }

    /// Whether a control socket holds `key` in `account` (for tests).
    pub fn reachable(&self, account: &str, key: &str) -> bool {
        lock(&self.ctx.live).control.contains_key(&(account.to_string(), key.to_string()))
    }
}

impl Drop for RelayHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What every thread of one relay shares.
struct Ctx {
    /// The accounts and when their file was last read or written. Never
    /// held during socket I/O or an Argon2 check, and never together with
    /// `live`.
    store: Mutex<Store>,
    /// The admitted sockets, control sockets and waiting `connect`s.
    live: Mutex<Live>,
    limits: Limits,
    /// Set by `stop`.
    stop: AtomicBool,
    /// Sockets accepted that have not yet been admitted or ended.
    pre_auth: AtomicUsize,
    /// Lets `ARGON2_AT_ONCE` logins check their password at a time.
    argon2: Gate,
}

/// A counting semaphore: at most `room` holders of a `Permit` at once.
struct Gate {
    room: usize,
    /// Permits held now.
    held: Mutex<usize>,
    /// Signalled whenever a permit is given back.
    freed: Condvar,
    /// The most permits ever held at once (for tests).
    #[cfg(test)]
    most: AtomicUsize,
}

impl Gate {
    fn new(room: usize) -> Gate {
        Gate {
            room,
            held: Mutex::new(0),
            freed: Condvar::new(),
            #[cfg(test)]
            most: AtomicUsize::new(0),
        }
    }

    /// A permit, waiting for one until `deadline`; `None` once the deadline
    /// passes or `stopped` says so first.
    fn enter(&self, deadline: Instant, stopped: impl Fn() -> bool) -> Option<Permit<'_>> {
        let mut held = lock(&self.held);
        loop {
            if stopped() {
                return None;
            }
            if *held < self.room {
                *held += 1;
                #[cfg(test)]
                self.most.fetch_max(*held, Ordering::SeqCst);
                return Some(Permit(self));
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            held = self.freed.wait_timeout(held, (deadline - now).min(TICK)).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// One place in a `Gate`, given back when dropped.
struct Permit<'a>(&'a Gate);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *lock(&self.0.held) -= 1;
        self.0.freed.notify_one();
    }
}

impl Ctx {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

/// The accounts, kept in step with their file: `maya-relay account add`
/// writes it while the relay runs.
struct Store {
    accounts: Accounts,
    /// The file's modification time and length when last read or written.
    seen: Option<(SystemTime, u64)>,
    /// The accounts or a group changed: sockets may have lost their place.
    dirty: bool,
}

/// The modification time and length of `path`, if it exists.
fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

impl Store {
    /// Reads the file again if it changed since it was last read or
    /// written; the lockout counters stay, unless the account's password
    /// changed. A file that is gone is no accounts: every key they let in
    /// goes. An error when it changed but cannot be read: nothing may be
    /// saved over it then, or an account just added with the CLI would be
    /// lost.
    fn refresh(&mut self) -> Result<(), String> {
        let path = self.accounts.path().to_path_buf();
        let now = stamp(&path);
        let gone = now.is_none() && matches!(std::fs::exists(&path), Ok(false));
        // For a missing file `load` gives no accounts.
        let unchanged = if gone { self.seen.is_none() && self.accounts.list().is_empty() } else { now.is_none() || now == self.seen };
        if unchanged {
            return Ok(());
        }
        match Accounts::load(&path) {
            Ok(fresh) => {
                self.accounts.reload_from(fresh);
                self.seen = now;
                self.dirty = true;
                log("accounts reloaded");
                Ok(())
            }
            Err(e) => {
                log(format!("accounts not reloaded: {e}"));
                Err(e)
            }
        }
    }

    /// `refresh`, then `change`, then writes the file if `change` says it
    /// changed something, all under the file's lock, so `maya-relay
    /// account` cannot write in between. Nothing is changed or written when
    /// the file could not be read again, and a change that cannot be written
    /// is undone, so the relay never acts on what is not on the disk.
    fn change<R>(&mut self, change: impl FnOnce(&mut Accounts) -> (R, bool)) -> Result<R, String> {
        let _lock = lock_file(self.accounts.path())?;
        self.refresh()?;
        let before = self.accounts.clone();
        let (r, changed) = change(&mut self.accounts);
        if changed {
            let saved = self.accounts.save();
            if let Err(SaveError::Unchanged(e)) = saved {
                self.accounts = before;
                return Err(e);
            }
            // Replaced, if not yet for sure: the relay acts on what the file
            // now says, but the change is not acknowledged.
            self.dirty = true;
            self.seen = stamp(self.accounts.path());
            saved?;
        }
        Ok(r)
    }

    /// Each account's live member keys, and its main's key.
    fn places(&self) -> HashMap<String, Place> {
        let keys = |name: &str| self.accounts.group(name).map(|g| g.members.iter().map(|m| m.key.clone()).collect()).unwrap_or_default();
        self.accounts.list().into_iter().map(|n| (n.clone(), Place { members: keys(&n), main: self.accounts.main(&n).map(str::to_string) })).collect()
    }
}

/// Who may hold a socket of one account.
struct Place {
    /// The live members' keys.
    members: HashSet<String>,
    /// The main's key: only it may hold a control socket.
    main: Option<String>,
}

/// Runs `f` on the accounts. Then, if the file was read again or a group
/// changed, closes every socket whose account is gone or whose key is no
/// longer a live member, and every control socket whose key is no longer
/// the main; `live` is locked only once `store` is released.
fn with_store<R>(ctx: &Ctx, f: impl FnOnce(&mut Store) -> R) -> R {
    let (r, places) = {
        let mut s = lock(&ctx.store);
        let r = f(&mut s);
        let places = std::mem::take(&mut s.dirty).then(|| s.places());
        (r, places)
    };
    if let Some(places) = places {
        let live = lock(&ctx.live);
        for e in live.sockets.values() {
            let stays = places.get(&e.account).is_some_and(|p| p.members.contains(&e.key) && (e.to.is_none() || p.main.as_deref() == Some(e.key.as_str())));
            if !stays {
                e.kill.store(true, Ordering::SeqCst);
            }
        }
    }
    r
}

/// The relay's sockets, in memory only.
#[derive(Default)]
struct Live {
    /// The next socket id.
    next: u64,
    /// Every admitted socket, by id.
    sockets: HashMap<u64, Entry>,
    /// The control socket for each (account, key).
    control: HashMap<(String, String), u64>,
    /// The `connect`s waiting for an `accept`, by incoming id.
    pending: HashMap<String, Pending>,
}

/// One admitted socket.
struct Entry {
    account: String,
    /// The key it proved (base64).
    key: String,
    /// Set to close it: a newer control socket, `forget`, a removal, a
    /// hand-over of the main role.
    kill: Arc<AtomicBool>,
    /// For a control socket (or one asking to be): the messages to send on it.
    to: Option<mpsc::Sender<RelayMsg>>,
}

/// A device's `connect`, waiting for the main's data socket.
struct Pending {
    account: String,
    /// The main's key the device asked for: only it may accept.
    main: String,
    /// Where the data socket goes.
    hand: mpsc::SyncSender<(Ws, Slot)>,
}

/// An admitted socket's place in `Live`, freed when dropped, on every path.
struct Slot {
    ctx: Arc<Ctx>,
    id: u64,
    account: String,
    key: String,
    kill: Arc<AtomicBool>,
}

impl Slot {
    /// It should close now.
    fn ended(&self) -> bool {
        self.kill.load(Ordering::SeqCst) || self.ctx.stopped()
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut live = lock(&self.ctx.live);
        live.sockets.remove(&self.id);
        let at = (self.account.clone(), self.key.clone());
        if live.control.get(&at) == Some(&self.id) {
            live.control.remove(&at);
        }
    }
}

/// Counts a socket as not yet admitted until dropped.
struct PreAuth(Arc<Ctx>);

impl PreAuth {
    /// A place among the `MAX_PRE_AUTH` sockets not yet admitted, taken in
    /// one step so no two sockets can both get the last place.
    fn take(ctx: &Arc<Ctx>) -> Option<PreAuth> {
        ctx.pre_auth.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < MAX_PRE_AUTH).then_some(n + 1)).ok()?;
        Some(PreAuth(ctx.clone()))
    }
}

impl Drop for PreAuth {
    fn drop(&mut self) {
        self.0.pre_auth.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A TCP stream whose writes go out whole at each flush, under a lock the
/// two halves of a spliced socket share, so a frame from one half never
/// lands inside a frame from the other.
struct Wire {
    stream: TcpStream,
    out: Vec<u8>,
    lock: Arc<Mutex<()>>,
    /// Until the socket is admitted, the deadline no read may pass, even
    /// while a frame is arriving a byte at a time.
    until: Option<Instant>,
    /// Once admitted, its slot's kill flag and the relay: a read ends as
    /// soon as either says so, even mid-frame.
    revoked: Option<(Arc<AtomicBool>, Arc<Ctx>)>,
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some((kill, ctx)) = &self.revoked {
            if kill.load(Ordering::SeqCst) || ctx.stopped() {
                return Err(std::io::ErrorKind::ConnectionAborted.into());
            }
        }
        if let Some(until) = self.until {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left.min(TICK)))?;
        }
        self.stream.read(buf)
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.out.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if !self.out.is_empty() {
            let _turn = lock(&self.lock);
            write_out(&mut self.out, &mut self.stream)?;
        }
        self.stream.flush()
    }
}

/// Writes `out` to `to`, partial writes and all, then drops what was
/// written from `out` in one go; after an error `out` keeps what was not.
fn write_out(out: &mut Vec<u8>, to: &mut impl Write) -> std::io::Result<()> {
    let mut written = 0;
    let end = loop {
        if written == out.len() {
            break Ok(());
        }
        match to.write(&out[written..]) {
            Ok(0) => break Err(std::io::ErrorKind::WriteZero.into()),
            Ok(n) => written += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => break Err(e),
        }
    };
    out.drain(..written);
    end
}

type Ws = WebSocket<Wire>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One log line on stdout (journald). Never a message's contents.
fn log(line: impl AsRef<str>) {
    println!("{}", line.as_ref());
}

/// How a log line names a socket: the account and the key's first 8
/// characters. The name is the Maya's, unchecked until the proof, so it is
/// cut short and stripped of control characters.
fn who(account: &str, key: &str) -> String {
    let account: String = account.chars().filter(|c| !c.is_control()).take(64).collect();
    let key = who_key(key);
    if key.is_empty() {
        account
    } else {
        format!("{account} {key}")
    }
}

fn is_timeout(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

/// The refusal for a message of another protocol version.
fn version_reason(v: u32) -> &'static str {
    if v < RELAY_VERSION {
        UPDATE_MAYA
    } else {
        UPDATE_RELAY
    }
}

/// Starts a relay on `listen` with the default limits.
pub fn start(listen: SocketAddr, accounts: Accounts) -> Result<RelayHandle, String> {
    start_with(listen, accounts, Limits::default())
}

/// Starts a relay on `listen` with `limits`.
pub fn start_with(listen: SocketAddr, accounts: Accounts, limits: Limits) -> Result<RelayHandle, String> {
    let listener = TcpListener::bind(listen).map_err(|e| format!("Could not listen on {listen}: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    // Not stamped here: the file may have changed since `accounts` was
    // read, so the first refresh reads it again.
    let ctx = Arc::new(Ctx {
        store: Mutex::new(Store { accounts, seen: None, dirty: false }),
        live: Mutex::new(Live::default()),
        limits,
        stop: AtomicBool::new(false),
        pre_auth: AtomicUsize::new(0),
        argon2: Gate::new(ARGON2_AT_ONCE),
    });
    let c = ctx.clone();
    std::thread::Builder::new().name("relay-accept".into()).spawn(move || accept_loop(listener, c)).map_err(|e| e.to_string())?;
    Ok(RelayHandle { addr, ctx })
}

fn accept_loop(listener: TcpListener, ctx: Arc<Ctx>) {
    let mut read = Instant::now();
    while !ctx.stopped() {
        // Every `ping_every` the accounts file is read again if it changed
        // (`maya-relay account remove`, say); the sweep after it closes
        // the sockets of removed accounts and keys, whatever they are doing.
        if read.elapsed() >= ctx.limits.ping_every {
            read = Instant::now();
            with_store(&ctx, |s| {
                let _ = s.refresh();
            });
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let Some(pre) = PreAuth::take(&ctx) else {
                    log("refused a connection: too many logging in at once");
                    continue;
                };
                let c = ctx.clone();
                if let Err(e) = std::thread::Builder::new().name("relay-conn".into()).spawn(move || serve(&c, stream, pre)) {
                    log(format!("no thread for a connection: {e}"));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(TICK),
            Err(e) => {
                log(format!("accept failed: {e}"));
                std::thread::sleep(TICK);
            }
        }
    }
}

/// One socket, from the upgrade to its end.
fn serve(ctx: &Arc<Ctx>, stream: TcpStream, pre: PreAuth) {
    let deadline = Instant::now() + ctx.limits.pre_auth;
    let _ = stream.set_read_timeout(Some(TICK));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let _ = stream.set_nodelay(true);
    let mut ws = match upgrade(ctx, stream, deadline) {
        Ok(ws) => ws,
        Err(e) => {
            log(format!("no WebSocket upgrade: {e}"));
            return;
        }
    };
    let text = match first_text(ctx, &mut ws, deadline) {
        Ok(t) => t,
        Err(Some(reason)) => return refuse(&mut ws, "-", reason),
        Err(None) => return log("closed before its first message"),
    };
    match decode(&text) {
        Ok(RelayMsg::Login { account, password }) => login(ctx, ws, &account, &password, deadline),
        Ok(RelayMsg::Hello { account, .. }) => hello(ctx, ws, &account, deadline, pre),
        Ok(_) | Err(Decoded::Malformed) => refuse(&mut ws, "-", MALFORMED),
        Err(Decoded::OtherVersion(v)) => refuse(&mut ws, "-", version_reason(v)),
    }
}

/// The WebSocket upgrade, on a non-blocking socket as in core's server.
fn upgrade(ctx: &Ctx, stream: TcpStream, deadline: Instant) -> Result<Ws, String> {
    stream.set_nonblocking(true).map_err(|e| e.to_string())?;
    let config = WebSocketConfig::default().max_message_size(Some(PRE_AUTH_FRAME)).max_frame_size(Some(PRE_AUTH_FRAME));
    let wire = Wire { stream, out: Vec::new(), lock: Arc::new(Mutex::new(())), until: Some(deadline), revoked: None };
    let mut attempt = tungstenite::accept_with_config(wire, Some(config));
    loop {
        match attempt {
            Ok(ws) => {
                ws.get_ref().stream.set_nonblocking(false).map_err(|e| e.to_string())?;
                return Ok(ws);
            }
            Err(HandshakeError::Interrupted(mid)) => {
                if ctx.stopped() || Instant::now() > deadline {
                    return Err(TIMED_OUT.into());
                }
                std::thread::sleep(HANDSHAKE_POLL);
                attempt = mid.handshake();
            }
            Err(HandshakeError::Failure(e)) => return Err(e.to_string()),
        }
    }
}

/// The first text message, by `deadline`: else the refusal to send, or
/// `None` when the socket is gone.
fn first_text(ctx: &Ctx, ws: &mut Ws, deadline: Instant) -> Result<String, Option<&'static str>> {
    loop {
        if ctx.stopped() || Instant::now() > deadline {
            return Err(Some(TIMED_OUT));
        }
        match ws.read() {
            Ok(Message::Text(t)) => return Ok(t.to_string()),
            Ok(Message::Binary(_)) => return Err(Some(MALFORMED)),
            Ok(Message::Close(_)) => return Err(None),
            Ok(_) => {}
            Err(e) if is_timeout(&e) => {}
            Err(_) => return Err(None),
        }
    }
}

/// Sends `msg`; false when the socket is gone.
fn say(ws: &mut Ws, msg: &RelayMsg) -> bool {
    ws.send(Message::text(encode(msg))).is_ok()
}

/// Closes the WebSocket, waiting a moment for the peer's close.
fn finish(ws: &mut Ws) {
    let end = Instant::now() + CLOSE_GRACE;
    // Bounded even while a frame arrives a byte at a time; a pre-auth
    // deadline that has passed would end every read at once.
    ws.get_mut().until = Some(end);
    let _ = ws.close(None);
    while Instant::now() < end {
        match ws.read() {
            Ok(_) => {}
            Err(e) if is_timeout(&e) => {}
            Err(_) => break,
        }
    }
}

/// Logs a refusal, sends it and closes.
fn refuse(ws: &mut Ws, who: &str, reason: &str) {
    log(format!("{who}: refused, {reason}"));
    let _ = say(ws, &RelayMsg::Refused { reason: reason.into() });
    finish(ws);
}

/// The key the socket proves for `account`, or the refusal to send: a
/// timeout, else `otherwise`. Any failed proof is a refusal.
fn prove(ctx: &Ctx, ws: &mut Ws, account: &str, deadline: Instant, otherwise: &'static str) -> Result<String, &'static str> {
    match check_key(ws, account, deadline, &|| ctx.stopped()) {
        Ok(key) => Ok(encode_key(&key)),
        Err(Fail::Io(e)) if e == TIMED_OUT => Err(TIMED_OUT),
        Err(_) => Err(otherwise),
    }
}

/// `copy` with `key` as a live member: a Maya's copy leaves itself out.
fn with_member(mut copy: GroupCopy, key: &str) -> GroupCopy {
    if !copy.members.iter().any(|m| m.key == key) {
        copy.removed.retain(|r| r.key != key);
        copy.members.push(PairedAssistant {
            id: key.to_string(),
            name: String::new(),
            hostname: String::new(),
            platform: String::new(),
            key: key.to_string(),
            address: String::new(),
            last_seen: None,
            mirror: false,
            generation: copy.version,
        });
    }
    copy
}

/// The join: the key by `deadline`, the password, then the group, stored
/// whole with the joiner in it and the joiner as the main.
fn login(ctx: &Arc<Ctx>, mut ws: Ws, account: &str, password: &str, deadline: Instant) {
    let key = match prove(ctx, &mut ws, account, deadline, WRONG_LOGIN) {
        Ok(k) => k,
        Err(reason) => return refuse(&mut ws, &who(account, ""), reason),
    };
    let who = who(account, &key);
    // Two Argon2 checks at a time, waited for within the socket's deadline;
    // the attempt is not counted against the account until it gets one.
    let Some(permit) = ctx.argon2.enter(deadline, || ctx.stopped()) else {
        return refuse(&mut ws, &who, TIMED_OUT);
    };
    // The Argon2 check runs outside the lock, so logins do not queue behind it.
    // A file that cannot be read again is logged; the login goes on with
    // the accounts in memory and is refused only when it comes to saving.
    let check = with_store(ctx, |s| {
        let _ = s.refresh();
        s.accounts.begin_login(account, Instant::now())
    });
    // The hash the password matched: the group is stored only while the account still has it.
    let done = check.and_then(|c| {
        let ok = c.verify(password);
        with_store(ctx, |s| s.accounts.finish_login(account, ok, Instant::now())).map(|()| c.hash().to_string())
    });
    drop(permit);
    let verified = match done {
        Ok(hash) => hash,
        Err(LoginError::Locked) => return refuse(&mut ws, &who, LOCKED),
        Err(LoginError::Wrong) => return refuse(&mut ws, &who, WRONG_LOGIN),
    };
    // The group follows the password check, which took its own time, and
    // may be as large as a member's.
    let deadline = Instant::now() + ctx.limits.pre_auth;
    widen(&mut ws, Some(deadline));
    let copy = loop {
        if ctx.stopped() || Instant::now() > deadline {
            return refuse(&mut ws, &who, TIMED_OUT);
        }
        match next(&mut ws) {
            Next::Msg(RelayMsg::Group { copy }) => break copy,
            Next::Msg(_) => return refuse(&mut ws, &who, MALFORMED),
            Next::Bad(reason) => return refuse(&mut ws, &who, reason),
            Next::Idle | Next::Heard => {}
            Next::Gone => return log(format!("{who}: left before its group")),
        }
    };
    let copy = with_member(copy, &key);
    let version = copy.version;
    let saved = with_store(ctx, |s| {
        s.change(|a| {
            // Under the file's lock, read afresh: a password changed or an
            // account removed (and added again) since the check is refused.
            if a.hash(account) != Some(verified.as_str()) {
                return (false, false);
            }
            a.set_group(account, copy);
            a.set_main(account, &key);
            a.set_main_copy(account, version);
            (true, true)
        })
    });
    match saved {
        Ok(true) => {}
        // The account went from the file, or its password changed, while the login ran.
        Ok(false) => return refuse(&mut ws, &who, WRONG_LOGIN),
        Err(e) => {
            log(format!("{who}: {e}"));
            return refuse(&mut ws, &who, NOT_SAVED);
        }
    }
    log(format!("{who}: joined, group version {version}"));
    let _ = say(&mut ws, &RelayMsg::Ok { version });
    finish(&mut ws);
}

/// Lets a socket that proved its place (a member's key, or the account's
/// password) send messages as large as the protocol allows; until then
/// they are kept to `PRE_AUTH_FRAME`. Its reads now answer to `until`
/// instead (`None`: no deadline, as for an admitted socket).
fn widen(ws: &mut Ws, until: Option<Instant>) {
    let w = ws.get_mut();
    w.until = until;
    let _ = w.stream.set_read_timeout(Some(TICK));
    ws.set_config(|c| {
        c.max_message_size = Some(MAX_FRAME + MAX_FRAME / 1024);
        c.max_frame_size = Some(MAX_FRAME + MAX_FRAME / 1024);
    });
}

/// What one read of an admitted socket gave.
enum Next {
    Msg(RelayMsg),
    /// A message to refuse with this reason.
    Bad(&'static str),
    /// The read timed out.
    Idle,
    /// A ping or pong: the peer is alive.
    Heard,
    Gone,
}

fn next(ws: &mut Ws) -> Next {
    match ws.read() {
        Ok(Message::Text(t)) => match decode(&t) {
            Ok(m) => Next::Msg(m),
            Err(Decoded::OtherVersion(v)) => Next::Bad(version_reason(v)),
            Err(Decoded::Malformed) => Next::Bad(MALFORMED),
        },
        Ok(Message::Binary(_)) => Next::Bad(MALFORMED),
        Ok(Message::Close(_)) => Next::Gone,
        Ok(_) => Next::Heard,
        Err(e) if is_timeout(&e) => Next::Idle,
        Err(_) => Next::Gone,
    }
}

/// Every other connection: the key, membership, a slot, then its role.
fn hello(ctx: &Arc<Ctx>, mut ws: Ws, account: &str, deadline: Instant, pre: PreAuth) {
    let key = match prove(ctx, &mut ws, account, deadline, NOT_A_MEMBER) {
        Ok(k) => k,
        Err(reason) => return refuse(&mut ws, &who(account, ""), reason),
    };
    let who = who(account, &key);
    let (slot, version) = match admit(ctx, account, &key, || {}) {
        Ok(admitted) => admitted,
        Err(reason) => return refuse(&mut ws, &who, reason),
    };
    drop(pre);
    // A removal, a forget or a stop ends its reads from here on.
    ws.get_mut().revoked = Some((slot.kill.clone(), ctx.clone()));
    if !say(&mut ws, &RelayMsg::Ok { version }) {
        return;
    }
    widen(&mut ws, None);
    log(format!("{who}: admitted"));
    admitted(ctx, ws, slot, &who);
}

/// A slot for `key`, a live member of `account`, and the version of the
/// group the relay holds; else the refusal. Membership is checked again
/// once the slot is held: a removal whose sweep ran between the first check
/// and the slot never saw the slot, but the second check sees the removal,
/// and a removal after it sweeps the slot. `between` runs between the
/// first check and the slot (tests widen that window).
fn admit(ctx: &Arc<Ctx>, account: &str, key: &str, between: impl FnOnce()) -> Result<(Slot, u64), &'static str> {
    let member = with_store(ctx, |s| {
        let _ = s.refresh();
        s.accounts.is_member(account, key)
    });
    if !member {
        return Err(NOT_A_MEMBER);
    }
    between();
    let slot = take_slot(ctx, account, key).ok_or(TOO_MANY)?;
    // `store` is taken only now that `live` is released (`take_slot`).
    let version = with_store(ctx, |s| s.accounts.is_member(account, key).then(|| s.accounts.group(account).map_or(0, |g| g.version)));
    // A refusal drops the slot, which frees its place.
    version.map(|v| (slot, v)).ok_or(NOT_A_MEMBER)
}

/// A slot for an admitted socket, if the account and the relay have room.
fn take_slot(ctx: &Arc<Ctx>, account: &str, key: &str) -> Option<Slot> {
    let mut live = lock(&ctx.live);
    let held = live.sockets.values().filter(|e| e.account == account).count();
    if held >= ctx.limits.per_account || live.sockets.len() >= ctx.limits.total {
        return None;
    }
    let id = live.next;
    live.next += 1;
    let kill = Arc::new(AtomicBool::new(false));
    live.sockets.insert(id, Entry { account: account.into(), key: key.into(), kill: kill.clone(), to: None });
    Some(Slot { ctx: ctx.clone(), id, account: account.into(), key: key.into(), kill })
}

/// An admitted socket until it says what it is for.
fn admitted(ctx: &Arc<Ctx>, mut ws: Ws, slot: Slot, who: &str) {
    let mut heard = Instant::now();
    loop {
        if slot.ended() {
            return finish(&mut ws);
        }
        if heard.elapsed() > ctx.limits.silent_after {
            log(format!("{who}: silent, dropped"));
            return finish(&mut ws);
        }
        match next(&mut ws) {
            Next::Idle => {}
            Next::Heard => heard = Instant::now(),
            Next::Gone => return,
            Next::Bad(reason) => return refuse(&mut ws, who, reason),
            Next::Msg(m) => {
                heard = Instant::now();
                match m {
                    RelayMsg::Group { copy } => {
                        if let Err(reason) = take_group(ctx, &slot, who, copy, false) {
                            return refuse(&mut ws, who, reason);
                        }
                    }
                    RelayMsg::Ping => {}
                    RelayMsg::Reachable => return control(ctx, ws, slot, who),
                    RelayMsg::Connect { key } => return connect(ctx, ws, slot, who, &key),
                    RelayMsg::Accept { id } => return accept(ctx, ws, slot, who, &id),
                    RelayMsg::Forget => return forget(ctx, ws, &slot, who),
                    RelayMsg::Main { key } => return hand_over(ctx, ws, &slot, who, &key),
                    _ => return refuse(&mut ws, who, MALFORMED),
                }
            }
        }
    }
}

/// A member's group copy. From the main's control socket at most
/// `MAX_STEP` ahead (older and equal included) it is taken whole, then the relay's own
/// tombstones are applied to it again, so a removal the relay already took
/// from another member is never undone by a copy the main made before it
/// knew; a key the main paired again since its copy the relay last took
/// (`Account::main_copy`) stays, so pairing again lets it back in. The relay's copy may have moved
/// past the main's by taking such removals, and the main's next member
/// must still get in. Any other copy gives only its removals, never the
/// main's. The sender must still be a live
/// member once the file is read again: a removed Maya's copy, sent before it
/// learned of its removal, must not bring it back. The refusal to send, if
/// any.
fn take_group(ctx: &Ctx, slot: &Slot, who: &str, copy: GroupCopy, control: bool) -> Result<(), &'static str> {
    let copy = with_member(copy, &slot.key);
    let account = slot.account.as_str();
    let taken = with_store(ctx, |s| {
        s.change(|a| {
            if !a.is_member(account, &slot.key) {
                return (Err(NOT_A_MEMBER), false);
            }
            let held = a.group(account).map_or(0, |g| g.version);
            let whole = control && a.is_main(account, &slot.key) && copy.version <= held.saturating_add(MAX_STEP);
            let changed = if whole {
                let sent = copy.version;
                let base = a.main_copy(account);
                let mut new = copy;
                if let Some(old) = a.group(account) {
                    let mut old = old.clone();
                    // A member the main paired after its copy the relay last
                    // took (a newer generation) is the main's newer word: a
                    // relay tombstone for that key, taken from another
                    // member meanwhile, does not take it out again.
                    if let Some(base) = base {
                        old.removed.retain(|t| !new.members.iter().any(|m| m.key == t.key && m.generation > base));
                    }
                    merge_copy(&mut new, &old);
                }
                let changed = a.group(account) != Some(&new) || base != Some(sent);
                if changed {
                    a.set_group(account, new);
                    a.set_main_copy(account, sent);
                }
                changed
            } else {
                // Only the main removes the main: a lost device must not shut it out.
                let mut copy = copy;
                if let Some(main) = a.main(account) {
                    copy.removed.retain(|r| r.key != main);
                }
                a.merge_removals(account, &copy)
            };
            (Ok(changed.then(|| a.group(account).map_or(0, |g| g.version))), changed)
        })
    });
    let taken = match taken {
        Ok(t) => t?,
        Err(e) => {
            log(format!("{who}: {e}"));
            return Err(NOT_SAVED);
        }
    };
    if let Some(version) = taken {
        log(format!("{who}: group now version {version}"));
    }
    Ok(())
}

/// The main's control socket: answered with `ok` and the group's version
/// once held, then `incoming`s go out on it, pings keep it, silence drops
/// it. A newer one for the same key replaces it. Only the main's key may
/// hold one.
fn control(ctx: &Arc<Ctx>, mut ws: Ws, slot: Slot, who: &str) {
    let (tx, rx) = mpsc::channel();
    // Marked as a control socket before the check, so a hand-over that
    // lands after the check still closes it.
    if let Some(e) = lock(&ctx.live).sockets.get_mut(&slot.id) {
        e.to = Some(tx);
    }
    let version = with_store(ctx, |s| {
        let _ = s.refresh();
        s.accounts.is_main(&slot.account, &slot.key).then(|| s.accounts.group(&slot.account).map_or(0, |g| g.version))
    });
    let Some(version) = version else { return refuse(&mut ws, who, NOT_THE_MAIN) };
    let older = {
        let mut live = lock(&ctx.live);
        let older = live.control.insert((slot.account.clone(), slot.key.clone()), slot.id);
        older.and_then(|id| live.sockets.get(&id)).map(|e| e.kill.clone())
    };
    if let Some(kill) = older {
        kill.store(true, Ordering::SeqCst);
        log(format!("{who}: reachable, replacing an older control socket"));
    } else {
        log(format!("{who}: reachable"));
    }
    // The main counts itself reachable only on this answer. It goes before
    // anything else: an `incoming` waits in `rx` until the loop below.
    if !say(&mut ws, &RelayMsg::Ok { version }) {
        return log(format!("{who}: control socket lost"));
    }
    let mut heard = Instant::now();
    let mut pinged = Instant::now();
    loop {
        if slot.ended() {
            return finish(&mut ws);
        }
        if heard.elapsed() > ctx.limits.silent_after {
            log(format!("{who}: silent, dropped"));
            return finish(&mut ws);
        }
        while let Ok(m) = rx.try_recv() {
            if !say(&mut ws, &m) {
                return log(format!("{who}: control socket lost"));
            }
        }
        if pinged.elapsed() >= ctx.limits.ping_every {
            pinged = Instant::now();
            // The WebSocket ping is answered by the Maya's WebSocket itself.
            if !say(&mut ws, &RelayMsg::Ping) || ws.send(Message::Ping(Default::default())).is_err() {
                return log(format!("{who}: control socket lost"));
            }
        }
        match next(&mut ws) {
            Next::Idle => {}
            Next::Heard => heard = Instant::now(),
            Next::Gone => return log(format!("{who}: control socket closed")),
            Next::Bad(reason) => return refuse(&mut ws, who, reason),
            Next::Msg(m) => {
                heard = Instant::now();
                match m {
                    RelayMsg::Group { copy } => {
                        if let Err(reason) = take_group(ctx, &slot, who, copy, true) {
                            return refuse(&mut ws, who, reason);
                        }
                    }
                    RelayMsg::Ping => {}
                    RelayMsg::Forget => return forget(ctx, ws, &slot, who),
                    RelayMsg::Main { key } => return hand_over(ctx, ws, &slot, who, &key),
                    _ => return refuse(&mut ws, who, MALFORMED),
                }
            }
        }
    }
}

/// A device asks for the main with `main_key`: `incoming` on its control
/// socket, then the main's data socket, then the splice.
fn connect(ctx: &Arc<Ctx>, mut ws: Ws, slot: Slot, who: &str, main_key: &str) {
    let id = format!("{:016x}", rand::random::<u64>());
    let (hand, handed) = mpsc::sync_channel(1);
    let asked = {
        let mut live = lock(&ctx.live);
        let to = live.control.get(&(slot.account.clone(), main_key.to_string())).and_then(|c| live.sockets.get(c)).and_then(|e| e.to.clone());
        // Under the lock, so the `accept` cannot come before the entry.
        let sent = to.is_some_and(|to| to.send(RelayMsg::Incoming { id: id.clone(), key: slot.key.clone() }).is_ok());
        if sent {
            live.pending.insert(id.clone(), Pending { account: slot.account.clone(), main: main_key.to_string(), hand });
        }
        sent
    };
    if !asked {
        return refuse(&mut ws, who, NOT_REACHABLE);
    }
    log(format!("{who}: connect to {}", who_key(main_key)));
    let until = Instant::now() + ctx.limits.incoming_wait;
    let got = loop {
        match handed.recv_timeout(TICK) {
            Ok(h) => break Some(h),
            Err(mpsc::RecvTimeoutError::Disconnected) => break None,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if Instant::now() < until && !slot.ended() {
                    continue;
                }
                if lock(&ctx.live).pending.remove(&id).is_some() {
                    break None;
                }
                // An accept took it a moment ago: its socket is on the way.
                break handed.recv().ok();
            }
        }
    };
    let Some((mut main, main_slot)) = got else {
        if slot.ended() {
            return finish(&mut ws);
        }
        return refuse(&mut ws, who, NOT_REACHABLE);
    };
    if slot.ended() || main_slot.ended() {
        finish(&mut main);
        return finish(&mut ws);
    }
    let version = with_store(ctx, |s| s.accounts.group(&slot.account).map_or(0, |g| g.version));
    if !say(&mut main, &RelayMsg::Ok { version }) || !say(&mut ws, &RelayMsg::Ok { version }) {
        finish(&mut main);
        return finish(&mut ws);
    }
    log(format!("{who}: spliced to {}", who_key(main_key)));
    splice(ctx, ws, slot, main, main_slot);
    log(format!("{who}: splice to {} ended", who_key(main_key)));
}

/// A key's first 8 printable characters, for a log line: a `connect`'s
/// key is whatever the member sent.
fn who_key(key: &str) -> String {
    key.chars().filter(|c| !c.is_control()).take(8).collect()
}

/// The main's data socket for incoming `id`: handed to the waiting device.
/// Only the account's main may take one.
fn accept(ctx: &Arc<Ctx>, mut ws: Ws, slot: Slot, who: &str, id: &str) {
    // A main that has handed over takes no request asked of it before.
    if !with_store(ctx, |s| s.accounts.is_main(&slot.account, &slot.key)) {
        lock(&ctx.live).pending.retain(|_, p| !(p.account == slot.account && p.main == slot.key));
        return refuse(&mut ws, who, NOT_THE_MAIN);
    }
    let pending = {
        let mut live = lock(&ctx.live);
        let ours = live.pending.get(id).is_some_and(|p| p.account == slot.account && p.main == slot.key);
        if ours {
            live.pending.remove(id)
        } else {
            None
        }
    };
    let Some(p) = pending else { return refuse(&mut ws, who, TIMED_OUT) };
    // The channel holds one and only this accept sends on it, so only a
    // device that has just gone can refuse it.
    if let Err(mpsc::TrySendError::Disconnected((mut ws, slot)) | mpsc::TrySendError::Full((mut ws, slot))) = p.hand.try_send((ws, slot)) {
        drop(slot);
        refuse(&mut ws, who, TIMED_OUT);
    }
}

/// The main drops the account's group; `with_store` then closes every
/// socket of the account, this one once its answer is sent.
fn forget(ctx: &Arc<Ctx>, mut ws: Ws, slot: &Slot, who: &str) {
    let forgot = with_store(ctx, |s| {
        s.change(|a| {
            if !a.is_main(&slot.account, &slot.key) {
                return (Err(NOT_THE_MAIN), false);
            }
            a.forget_group(&slot.account);
            (Ok(()), true)
        })
    });
    match forgot {
        Ok(Ok(())) => {}
        Ok(Err(reason)) => return refuse(&mut ws, who, reason),
        Err(e) => {
            log(format!("{who}: {e}"));
            return refuse(&mut ws, who, NOT_SAVED);
        }
    }
    log(format!("{who}: forgot the group"));
    let _ = say(&mut ws, &RelayMsg::Ok { version: 0 });
    finish(&mut ws);
}

/// The main hands the main role to the live member `new_main` (Make main).
/// `with_store` then closes the control sockets of the old main's key,
/// this one too once its answer is sent; the socket ends either way.
fn hand_over(ctx: &Arc<Ctx>, mut ws: Ws, slot: &Slot, who: &str, new_main: &str) {
    let account = slot.account.as_str();
    let moved = with_store(ctx, |s| {
        s.change(|a| {
            if !a.is_main(account, &slot.key) {
                return (Err(NOT_THE_MAIN), false);
            }
            if !a.is_member(account, new_main) {
                return (Err(NOT_A_MEMBER), false);
            }
            let version = a.group(account).map_or(0, |g| g.version);
            let changed = a.main(account) != Some(new_main);
            if changed {
                a.set_main(account, new_main);
            }
            (Ok(version), changed)
        })
    });
    let version = match moved {
        Ok(Ok(v)) => v,
        Ok(Err(reason)) => return refuse(&mut ws, who, reason),
        Err(e) => {
            log(format!("{who}: {e}"));
            return refuse(&mut ws, who, NOT_SAVED);
        }
    };
    log(format!("{who}: handed the main role to {}", who_key(new_main)));
    let _ = say(&mut ws, &RelayMsg::Ok { version });
    finish(&mut ws);
}

/// A spliced pair: both slots, and what the two directions share.
struct Pair {
    slots: [Slot; 2],
    /// Either direction ended: the other ends too.
    done: AtomicBool,
    /// Messages copied so far, both ways.
    copied: AtomicUsize,
    /// The test flip happened.
    flipped: AtomicBool,
}

impl Pair {
    fn ended(&self) -> bool {
        self.done.load(Ordering::SeqCst) || self.slots.iter().any(Slot::ended)
    }

    /// One direction ended: the other ends too, even while it is reading
    /// a frame, since both slots' readers stop at their kill flag.
    fn end(&self) {
        self.done.store(true, Ordering::SeqCst);
        for s in &self.slots {
            s.kill.store(true, Ordering::SeqCst);
        }
    }

    /// `msg` as it goes on: unchanged, but for the test flip.
    fn pass(&self, flip_after: Option<usize>, msg: Message) -> Message {
        let n = self.copied.fetch_add(1, Ordering::SeqCst);
        match (msg, flip_after) {
            (Message::Binary(b), Some(after)) if n >= after && !b.is_empty() && !self.flipped.swap(true, Ordering::SeqCst) => {
                let mut v = b.to_vec();
                let last = v.len() - 1;
                v[last] ^= 1;
                Message::binary(v)
            }
            (m, _) => m,
        }
    }
}

/// A second WebSocket on the same TCP socket, used only to write; frames
/// go out whole under the socket's write lock.
fn writer_of(ws: &Ws) -> std::io::Result<Ws> {
    let w = ws.get_ref();
    let wire = Wire { stream: w.stream.try_clone()?, out: Vec::new(), lock: w.lock.clone(), until: None, revoked: None };
    let config = WebSocketConfig::default().max_message_size(Some(MAX_FRAME + MAX_FRAME / 1024)).max_frame_size(Some(MAX_FRAME + MAX_FRAME / 1024));
    Ok(WebSocket::from_raw_socket(wire, Role::Server, Some(config)))
}

/// Copies every message between `a` and `b` until either ends: this
/// thread copies a to b, a second thread b to a.
fn splice(ctx: &Arc<Ctx>, mut a: Ws, a_slot: Slot, mut b: Ws, b_slot: Slot) {
    let (a_out, b_out) = match (writer_of(&a), writer_of(&b)) {
        (Ok(x), Ok(y)) => (x, y),
        _ => {
            finish(&mut a);
            return finish(&mut b);
        }
    };
    let pair = Arc::new(Pair { slots: [a_slot, b_slot], done: AtomicBool::new(false), copied: AtomicUsize::new(0), flipped: AtomicBool::new(false) });
    let (c, p) = (ctx.clone(), pair.clone());
    if let Err(e) = std::thread::Builder::new().name("relay-splice".into()).spawn(move || pipe(&c, b, a_out, &p)) {
        log(format!("no thread for a splice: {e}"));
        pair.end();
    }
    pipe(ctx, a, b_out, &pair);
}

/// One direction of a splice. Pings are answered by `from` itself and not
/// copied; when `from` ends, `to` is closed.
fn pipe(ctx: &Ctx, mut from: Ws, mut to: Ws, pair: &Pair) {
    while !pair.ended() {
        match from.read() {
            Ok(m @ (Message::Binary(_) | Message::Text(_))) => {
                if to.send(pair.pass(ctx.limits.flip_byte_after, m)).is_err() {
                    break;
                }
            }
            Ok(Message::Close(_)) => {
                let _ = from.flush();
                break;
            }
            Ok(_) => {}
            Err(e) if is_timeout(&e) => {}
            Err(_) => break,
        }
    }
    pair.end();
    let _ = to.close(None);
    let _ = to.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use maya_core::config::PairedAssistant;
    use maya_core::net::identity::Keypair;
    use maya_core::net::secure::prove_key;
    use std::path::PathBuf;

    const PW: &str = "correct horse battery";
    const ACCOUNT: &str = "t";

    type Client = WebSocket<TcpStream>;

    fn member(key: &str, generation: u64) -> PairedAssistant {
        PairedAssistant {
            id: format!("id-{key}"),
            name: key.into(),
            hostname: String::new(),
            platform: "macos".into(),
            key: key.into(),
            address: String::new(),
            last_seen: None,
            mirror: true,
            generation,
        }
    }

    /// A copy whose members came at generation 1 and whose tombstones at `version`.
    fn copy(members: &[&str], removed: &[&str], version: u64) -> GroupCopy {
        GroupCopy {
            version,
            members: members.iter().map(|k| member(k, 1)).collect(),
            removed: removed.iter().map(|k| member(k, version)).collect(),
            relay: None,
        }
    }

    struct Relay {
        _dir: tempfile::TempDir,
        path: PathBuf,
        handle: RelayHandle,
    }

    impl Relay {
        fn addr(&self) -> SocketAddr {
            self.handle.addr
        }

        fn stored(&self) -> Accounts {
            Accounts::load(&self.path).unwrap()
        }
    }

    fn relay(group: Option<GroupCopy>, limits: Limits) -> Relay {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::load(&path).unwrap();
        a.add(ACCOUNT, PW).unwrap();
        if let Some(g) = group {
            // The first member joined: it is the main.
            if let Some(first) = g.members.first() {
                a.set_main(ACCOUNT, &first.key);
            }
            a.set_group(ACCOUNT, g);
        }
        a.save().unwrap();
        let handle = start_with("127.0.0.1:0".parse().unwrap(), a, limits).unwrap();
        Relay { _dir: dir, path, handle }
    }

    fn quick() -> Limits {
        Limits { pre_auth: Duration::from_secs(3), ..Limits::default() }
    }

    fn keys(kps: &[&Keypair]) -> Vec<String> {
        kps.iter().map(|k| k.public_b64()).collect()
    }

    /// A relay whose group holds these Mayas, the first the main.
    fn relay_of(kps: &[&Keypair], limits: Limits) -> Relay {
        let k = keys(kps);
        let names: Vec<&str> = k.iter().map(String::as_str).collect();
        relay(Some(copy(&names, &[], 3)), limits)
    }

    fn open(addr: SocketAddr) -> Client {
        let s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        tungstenite::client(format!("ws://{addr}/"), s).unwrap().0
    }

    fn send(c: &mut Client, m: &RelayMsg) {
        c.send(Message::text(encode(m))).unwrap();
    }

    /// The next relay message, `Ping`s included.
    fn recv(c: &mut Client) -> RelayMsg {
        loop {
            match c.read() {
                Ok(Message::Text(t)) => return decode(&t).unwrap(),
                Ok(Message::Binary(b)) => panic!("binary {b:?} where a message was due"),
                Ok(_) => {}
                Err(e) => panic!("no message: {e}"),
            }
        }
    }

    /// The next relay message that is not a `Ping`.
    fn recv_skipping_pings(c: &mut Client) -> RelayMsg {
        loop {
            match recv(c) {
                RelayMsg::Ping => {}
                m => return m,
            }
        }
    }

    fn binary(c: &mut Client) -> Vec<u8> {
        loop {
            match c.read() {
                Ok(Message::Binary(b)) => return b.to_vec(),
                Ok(Message::Text(t)) => panic!("text {t} where bytes were due"),
                Ok(_) => {}
                Err(e) => panic!("no bytes: {e}"),
            }
        }
    }

    /// Whether the relay closes `c` within the client's read timeout.
    fn ends(c: &mut Client) -> bool {
        loop {
            match c.read() {
                Ok(Message::Close(_)) => return true,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return false,
                Err(_) => return true,
            }
        }
    }

    fn prove(c: &mut Client, me: &Keypair, account: &str) {
        prove_key(c, me, account, Instant::now() + Duration::from_secs(5), &|| false).unwrap();
    }

    fn hello(addr: SocketAddr, me: &Keypair) -> (Client, RelayMsg) {
        let mut c = open(addr);
        send(&mut c, &RelayMsg::Hello { account: ACCOUNT.into(), version: 0 });
        prove(&mut c, me, ACCOUNT);
        let answer = recv(&mut c);
        (c, answer)
    }

    fn admitted(addr: SocketAddr, me: &Keypair) -> Client {
        let (c, answer) = hello(addr, me);
        assert!(matches!(answer, RelayMsg::Ok { .. }), "{answer:?}");
        c
    }

    fn login(addr: SocketAddr, me: &Keypair, account: &str, password: &str, group: GroupCopy) -> RelayMsg {
        let mut c = open(addr);
        send(&mut c, &RelayMsg::Login { account: account.into(), password: password.into() });
        prove(&mut c, me, account);
        send(&mut c, &RelayMsg::Group { copy: group });
        recv(&mut c)
    }

    fn refused(reason: &str) -> RelayMsg {
        RelayMsg::Refused { reason: reason.into() }
    }

    fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !ok() {
            assert!(Instant::now() < end, "timed out waiting until {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A control socket for `main`, once the relay holds it.
    fn reachable(r: &Relay, main: &Keypair) -> Client {
        let mut c = admitted(r.addr(), main);
        send(&mut c, &RelayMsg::Reachable);
        // The relay says yes before anything else, once it holds the socket.
        assert!(matches!(recv(&mut c), RelayMsg::Ok { .. }), "reachable is answered first");
        assert!(r.handle.reachable(ACCOUNT, &main.public_b64()));
        c
    }

    /// The control socket, the main's data socket and the device's socket, spliced.
    fn spliced(r: &Relay, main: &Keypair, device: &Keypair) -> (Client, Client, Client) {
        let mut control = reachable(r, main);
        let mut dev = admitted(r.addr(), device);
        send(&mut dev, &RelayMsg::Connect { key: main.public_b64() });
        let RelayMsg::Incoming { id, key } = recv_skipping_pings(&mut control) else { panic!("no incoming") };
        assert_eq!(key, device.public_b64(), "the key the device proved");
        assert_eq!(id.len(), 16);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()), "{id}");
        let mut data = admitted(r.addr(), main);
        send(&mut data, &RelayMsg::Accept { id });
        assert_eq!(recv(&mut data), RelayMsg::Ok { version: 3 });
        assert_eq!(recv(&mut dev), RelayMsg::Ok { version: 3 });
        (control, data, dev)
    }

    #[test]
    fn login_stores_the_group_with_the_joiner_in_it() {
        let r = relay(None, quick());
        let (main, other) = (Keypair::generate(), Keypair::generate());
        // A Maya's copy leaves itself out.
        let answer = login(r.addr(), &main, ACCOUNT, PW, copy(&[&other.public_b64()], &[], 5));
        assert_eq!(answer, RelayMsg::Ok { version: 5 });
        let stored = r.stored();
        assert!(stored.is_member(ACCOUNT, &main.public_b64()), "the joiner is a member");
        assert!(stored.is_member(ACCOUNT, &other.public_b64()));
        assert_eq!(stored.group(ACCOUNT).unwrap().version, 5);
        assert_eq!(stored.main(ACCOUNT), Some(main.public_b64().as_str()), "the joiner is the main");
        // The main can now come in with its key, and be reachable.
        let _ = reachable(&r, &main);
        // Joining again from another Maya makes it the main.
        assert_eq!(login(r.addr(), &other, ACCOUNT, PW, copy(&[&main.public_b64()], &[], 6)), RelayMsg::Ok { version: 6 });
        assert_eq!(r.stored().main(ACCOUNT), Some(other.public_b64().as_str()));
    }

    /// A login whose password check has passed and been counted, its group not yet sent.
    fn logged_in(r: &Relay, me: &Keypair) -> Client {
        let mut c = open(r.addr());
        send(&mut c, &RelayMsg::Login { account: ACCOUNT.into(), password: PW.into() });
        prove(&mut c, me, ACCOUNT);
        // The Argon2 permit goes back only once the check is counted.
        let gate = &r.handle.ctx.argon2;
        wait_until("the password is checked", || gate.most.load(Ordering::SeqCst) >= 1 && *lock(&gate.held) == 0);
        c
    }

    #[test]
    fn a_login_whose_account_changed_after_its_password_check_is_refused() {
        for readded in [false, true] {
            let (joiner, main) = (Keypair::generate(), Keypair::generate());
            let r = relay_of(&[&main], quick());
            let mut c = logged_in(&r, &joiner);
            // The operator changes the password, or removes and adds the account again, as the CLI does.
            {
                let _lock = lock_file(&r.path).unwrap();
                let mut cli = Accounts::load(&r.path).unwrap();
                if readded {
                    cli.remove(ACCOUNT).unwrap();
                    cli.add(ACCOUNT, PW).unwrap();
                } else {
                    cli.set_password(ACCOUNT, "a brand new password").unwrap();
                }
                cli.save().unwrap();
            }
            send(&mut c, &RelayMsg::Group { copy: copy(&[], &[], 9) });
            assert_eq!(recv(&mut c), refused("wrong login"), "re-added: {readded}");
            let stored = r.stored();
            assert!(!stored.is_member(ACCOUNT, &joiner.public_b64()), "re-added: {readded}");
            if readded {
                assert!(stored.group(ACCOUNT).is_none() && stored.main(ACCOUNT).is_none(), "the new account stays empty");
            } else {
                assert_eq!(stored.group(ACCOUNT).unwrap().version, 3, "the group is unchanged");
                assert_eq!(stored.main(ACCOUNT), Some(main.public_b64().as_str()), "and so is the main");
            }
        }
    }

    #[test]
    fn a_login_may_send_a_group_larger_than_a_pre_auth_frame() {
        let r = relay(None, quick());
        let mut big = copy(&[], &[], 2);
        big.members = (0..200).map(|i| PairedAssistant { name: format!("{i}{}", "x".repeat(500)), ..member(&format!("key{i}"), 1) }).collect();
        assert!(encode(&RelayMsg::Group { copy: big.clone() }).len() > PRE_AUTH_FRAME);
        assert_eq!(login(r.addr(), &Keypair::generate(), ACCOUNT, PW, big), RelayMsg::Ok { version: 2 });
        assert_eq!(r.stored().group(ACCOUNT).unwrap().members.len(), 201);
    }

    #[test]
    fn a_wrong_login_is_refused_and_the_sixth_is_locked() {
        let r = relay(None, quick());
        let main = Keypair::generate();
        for _ in 0..5 {
            assert_eq!(login(r.addr(), &main, ACCOUNT, "wrong wrong wrong", copy(&[], &[], 1)), refused("wrong login"));
        }
        assert_eq!(login(r.addr(), &main, ACCOUNT, PW, copy(&[], &[], 1)), refused("locked"));
        assert_eq!(login(r.addr(), &main, "nobody", PW, copy(&[], &[], 1)), refused("wrong login"), "an unknown name");
        assert!(r.stored().group(ACCOUNT).is_none());
    }

    #[test]
    fn logins_at_once_run_at_most_two_argon2_checks_together() {
        let r = relay(None, Limits { pre_auth: Duration::from_secs(20), ..Limits::default() });
        let addr = r.addr();
        let logins: Vec<_> = (0..6)
            .map(|i| {
                std::thread::spawn(move || {
                    let account = if i == 0 { ACCOUNT.to_string() } else { format!("nobody{i}") };
                    login(addr, &Keypair::generate(), &account, PW, copy(&[], &[], 1))
                })
            })
            .collect();
        let answers: Vec<RelayMsg> = logins.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(answers[0], RelayMsg::Ok { version: 1 });
        assert!(answers[1..].iter().all(|a| *a == refused("wrong login")), "{answers:?}");
        let most = r.handle.ctx.argon2.most.load(Ordering::SeqCst);
        assert!((1..=ARGON2_AT_ONCE).contains(&most), "{most} checks at once");
    }

    #[test]
    fn a_login_with_no_argon2_turn_by_its_deadline_is_refused_with_timed_out() {
        let r = relay(None, Limits { pre_auth: Duration::from_secs(1), ..Limits::default() });
        let gate = &r.handle.ctx.argon2;
        let far = Instant::now() + Duration::from_secs(60);
        let held: Vec<_> = (0..ARGON2_AT_ONCE).map(|_| gate.enter(far, || false).unwrap()).collect();
        assert_eq!(login(r.addr(), &Keypair::generate(), ACCOUNT, PW, copy(&[], &[], 1)), refused("timed out"));
        drop(held);
        assert!(r.stored().group(ACCOUNT).is_none());
        assert_eq!(login(r.addr(), &Keypair::generate(), ACCOUNT, PW, copy(&[], &[], 1)), RelayMsg::Ok { version: 1 }, "not counted as a wrong password");
    }

    #[test]
    fn a_stranger_key_is_refused_with_not_a_member() {
        let (main, stranger) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main], quick());
        assert_eq!(hello(r.addr(), &stranger).1, refused("not a member"));
        let mut c = open(r.addr());
        send(&mut c, &RelayMsg::Hello { account: "nobody".into(), version: 0 });
        prove(&mut c, &main, "nobody");
        assert_eq!(recv(&mut c), refused("not a member"), "no such account");
        assert_eq!(r.handle.total(), 0);
    }

    #[test]
    fn connect_reaches_the_control_socket_and_splices_bytes_both_ways() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let (_control, mut data, mut dev) = spliced(&r, &main, &device);
        dev.send(Message::binary(vec![1, 2, 3])).unwrap();
        assert_eq!(binary(&mut data), vec![1, 2, 3]);
        data.send(Message::binary(vec![4])).unwrap();
        assert_eq!(binary(&mut dev), vec![4]);
        dev.send(Message::text("as is")).unwrap();
        assert!(matches!(data.read().unwrap(), Message::Text(t) if t.as_str() == "as is"));
        assert_eq!(r.handle.sockets(ACCOUNT), 3);
    }

    #[test]
    fn connect_without_a_reachable_main_is_refused() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Connect { key: main.public_b64() });
        assert_eq!(recv(&mut dev), refused("not reachable"));
    }

    #[test]
    fn an_unanswered_incoming_is_refused_after_ten_seconds() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], Limits { incoming_wait: Duration::from_millis(200), ..quick() });
        let mut control = reachable(&r, &main);
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Connect { key: main.public_b64() });
        let RelayMsg::Incoming { id, .. } = recv_skipping_pings(&mut control) else { panic!("no incoming") };
        assert_eq!(recv(&mut dev), refused("not reachable"));
        // An accept that comes too late finds nothing to take.
        let mut data = admitted(r.addr(), &main);
        send(&mut data, &RelayMsg::Accept { id });
        assert_eq!(recv(&mut data), refused("timed out"));
    }

    #[test]
    fn closing_either_side_closes_the_other_and_frees_the_slots() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let (control, mut data, dev) = spliced(&r, &main, &device);
        drop(dev);
        assert!(ends(&mut data), "the main's side closes with the device's");
        wait_until("the pair's slots are free", || r.handle.sockets(ACCOUNT) == 1);
        drop(control);
        wait_until("the control slot is free", || r.handle.sockets(ACCOUNT) == 0);

        let (control, data, mut dev) = spliced(&r, &main, &device);
        drop(data);
        assert!(ends(&mut dev), "the device's side closes with the main's");
        drop(control);
        wait_until("every slot is free", || r.handle.sockets(ACCOUNT) == 0 && r.handle.total() == 0);
    }

    #[test]
    fn a_thirty_third_socket_is_refused() {
        let (a, b, c) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&a, &b, &c], Limits { per_account: 2, incoming_wait: Duration::from_millis(300), ..quick() });
        let first = reachable(&r, &a);
        let mut second = admitted(r.addr(), &b);
        send(&mut second, &RelayMsg::Connect { key: a.public_b64() });
        assert_eq!(hello(r.addr(), &c).1, refused("too many sockets"));
        drop(first);
        drop(second);
        wait_until("the slots are free", || r.handle.sockets(ACCOUNT) == 0);
        let _ = admitted(r.addr(), &c);

        let r = relay_of(&[&a, &b], Limits { total: 1, ..quick() });
        let _held = admitted(r.addr(), &a);
        assert_eq!(hello(r.addr(), &b).1, refused("too many sockets"), "the total cap");
    }

    #[test]
    fn a_newer_copy_from_a_member_only_removes() {
        let (main, device, gone, stranger) = (Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device, &gone], quick());
        let mut gone_socket = admitted(r.addr(), &gone);
        let mut dev = admitted(r.addr(), &device);
        let k = keys(&[&main, &device, &stranger, &gone]);
        send(&mut dev, &RelayMsg::Group { copy: copy(&[&k[0], &k[1], &k[2]], &[&k[3]], 9) });
        wait_until("the removal is taken", || !r.stored().is_member(ACCOUNT, &k[3]));
        let stored = r.stored();
        assert!(!stored.is_member(ACCOUNT, &k[2]), "a member's copy adds no one");
        assert!(stored.is_member(ACCOUNT, &k[0]) && stored.is_member(ACCOUNT, &k[1]));
        assert!(ends(&mut gone_socket), "a removed member's socket is closed");
        assert_eq!(hello(r.addr(), &gone).1, refused("not a member"));
    }

    #[test]
    fn a_member_cannot_remove_the_main() {
        let (main, device, other) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device, &other], quick());
        let _control = reachable(&r, &main);
        let mut dev = admitted(r.addr(), &device);
        let k = keys(&[&main, &device, &other]);
        send(&mut dev, &RelayMsg::Group { copy: copy(&[&k[1]], &[&k[0], &k[2]], 9) });
        wait_until("the other removal is taken", || !r.stored().is_member(ACCOUNT, &k[2]));
        assert!(r.stored().is_member(ACCOUNT, &k[0]), "the main stays a member");
        assert!(r.handle.reachable(ACCOUNT, &k[0]), "and stays reachable");
    }

    #[test]
    fn a_newer_copy_on_the_control_socket_replaces() {
        let (main, device, newcomer, later) = (Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let mut control = reachable(&r, &main);
        let k = keys(&[&main, &device, &newcomer, &later]);
        // The main's copy leaves the main out.
        send(&mut control, &RelayMsg::Group { copy: copy(&[&k[1], &k[2]], &[], 9) });
        wait_until("the copy is taken", || r.stored().is_member(ACCOUNT, &k[2]));
        let stored = r.stored();
        assert!(stored.is_member(ACCOUNT, &k[0]), "the sender stays a member");
        assert_eq!(stored.group(ACCOUNT).unwrap().version, 9);
        // An older copy from the main is the main's group too: taken whole.
        send(&mut control, &RelayMsg::Group { copy: copy(&[&k[2]], &[], 5) });
        wait_until("the older copy is taken", || !r.stored().is_member(ACCOUNT, &k[1]));
        assert_eq!(r.stored().group(ACCOUNT).unwrap().version, 5);
        send(&mut control, &RelayMsg::Group { copy: copy(&[&k[1], &k[2], &k[3]], &[], 10) });
        wait_until("the newer copy is taken", || r.stored().is_member(ACCOUNT, &k[3]));
        assert!(r.stored().is_member(ACCOUNT, &k[1]));
    }

    #[test]
    fn another_version_is_told_to_update_maya() {
        let r = relay(None, quick());
        for (text, reason) in [
            (r#"{"relay":0,"t":"hello","account":"t","version":0}"#, "update maya"),
            (r#"{"relay":2,"t":"hello","account":"t","version":0}"#, "update the relay"),
            ("nope", "malformed"),
        ] {
            let mut c = open(r.addr());
            c.send(Message::text(text)).unwrap();
            assert_eq!(recv(&mut c), refused(reason), "{text}");
        }
    }

    #[test]
    fn a_silent_socket_is_refused_with_timed_out() {
        let r = relay(None, Limits { pre_auth: Duration::from_millis(200), ..Limits::default() });
        let mut c = open(r.addr());
        assert_eq!(recv(&mut c), refused("timed out"));
    }

    #[test]
    fn the_control_socket_is_pinged_and_dropped_when_silent() {
        let main = Keypair::generate();
        let r = relay_of(&[&main], Limits { ping_every: Duration::from_millis(100), silent_after: Duration::from_millis(400), ..quick() });
        let mut control = reachable(&r, &main);
        // Reading answers the relay's WebSocket pings, so the main is not silent.
        let end = Instant::now() + Duration::from_millis(800);
        let mut pings = 0;
        while Instant::now() < end {
            if recv(&mut control) == RelayMsg::Ping {
                pings += 1;
            }
        }
        assert!(pings >= 3, "{pings} pings");
        assert!(r.handle.reachable(ACCOUNT, &main.public_b64()), "a main that answers stays");
        // Now it says nothing.
        wait_until("a silent main is dropped", || r.handle.sockets(ACCOUNT) == 0);
        assert!(!r.handle.reachable(ACCOUNT, &main.public_b64()));
    }

    #[test]
    fn reachable_is_answered_with_the_groups_version_before_any_incoming() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let mut control = admitted(r.addr(), &main);
        send(&mut control, &RelayMsg::Reachable);
        assert_eq!(recv(&mut control), RelayMsg::Ok { version: 3 });
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Connect { key: main.public_b64() });
        assert!(matches!(recv_skipping_pings(&mut control), RelayMsg::Incoming { .. }));
    }

    #[test]
    fn a_newer_control_socket_replaces_the_older() {
        let main = Keypair::generate();
        let r = relay_of(&[&main], quick());
        let mut older = reachable(&r, &main);
        let _newer = reachable(&r, &main);
        assert!(ends(&mut older));
        wait_until("one control socket is left", || r.handle.sockets(ACCOUNT) == 1);
        assert!(r.handle.reachable(ACCOUNT, &main.public_b64()));
    }

    #[test]
    fn forget_drops_the_group_and_closes_the_account_sockets() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let mut control = reachable(&r, &main);
        let mut dev = admitted(r.addr(), &device);
        let mut leaving = admitted(r.addr(), &main);
        send(&mut leaving, &RelayMsg::Forget);
        assert_eq!(recv(&mut leaving), RelayMsg::Ok { version: 0 });
        assert!(r.stored().group(ACCOUNT).is_none());
        assert!(ends(&mut control) && ends(&mut dev));
        wait_until("every slot is free", || r.handle.sockets(ACCOUNT) == 0);
        assert_eq!(hello(r.addr(), &main).1, refused("not a member"));
    }

    #[test]
    fn an_account_added_while_serving_can_log_in_and_survives_a_save() {
        let r = relay(None, quick());
        let mut cli = Accounts::load(&r.path).unwrap();
        cli.add("later", PW).unwrap();
        cli.save().unwrap();
        let main = Keypair::generate();
        assert_eq!(login(r.addr(), &main, "later", PW, copy(&[], &[], 2)), RelayMsg::Ok { version: 2 });
        let stored = r.stored();
        assert_eq!(stored.list(), vec!["later".to_string(), ACCOUNT.to_string()]);
        assert!(stored.is_member("later", &main.public_b64()));
    }

    #[test]
    fn the_test_flip_changes_one_bit_after_n_messages() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], Limits { flip_byte_after: Some(1), ..quick() });
        let (_control, mut data, mut dev) = spliced(&r, &main, &device);
        dev.send(Message::binary(vec![1, 2, 3])).unwrap();
        assert_eq!(binary(&mut data), vec![1, 2, 3]);
        data.send(Message::binary(vec![9, 9])).unwrap();
        assert_eq!(binary(&mut dev), vec![9, 8], "the last byte's low bit");
        dev.send(Message::binary(vec![5])).unwrap();
        assert_eq!(binary(&mut data), vec![5], "only once");
    }

    #[test]
    fn a_removed_member_cannot_bring_itself_back() {
        let (main, gone) = (Keypair::generate(), Keypair::generate());
        // `gone` is the main the relay knows.
        let r = relay_of(&[&gone, &main], quick());
        let mut control = reachable(&r, &gone);
        let k = keys(&[&main, &gone]);
        // Another Maya removes it; the relay learns of it only on its next refresh.
        let mut on_disk = r.stored();
        on_disk.set_group(ACCOUNT, copy(&[&k[0]], &[&k[1]], 4));
        on_disk.save().unwrap();
        // Its copy, newer and leaving itself out, arrives after the removal.
        send(&mut control, &RelayMsg::Group { copy: copy(&[&k[0]], &[], 5) });
        assert_eq!(recv_skipping_pings(&mut control), refused("not a member"));
        let stored = r.stored();
        assert!(!stored.is_member(ACCOUNT, &k[1]), "it stays removed");
        assert_eq!(stored.group(ACCOUNT).unwrap().version, 4);
        assert_eq!(hello(r.addr(), &gone).1, refused("not a member"));
    }

    #[test]
    fn a_file_that_cannot_be_read_again_is_never_saved_over() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let mut control = reachable(&r, &main);
        let mut dev = admitted(r.addr(), &device);
        let k = keys(&[&main, &device]);
        std::fs::write(&r.path, "{ half written").unwrap();
        send(&mut control, &RelayMsg::Group { copy: copy(&[&k[1]], &[], 4) });
        assert_eq!(recv_skipping_pings(&mut control), refused("could not save"), "a group");
        let mut leaving = admitted(r.addr(), &main);
        send(&mut leaving, &RelayMsg::Forget);
        assert_eq!(recv(&mut leaving), refused("could not save"), "a forget");
        send(&mut dev, &RelayMsg::Group { copy: copy(&[], &[&k[0]], 9) });
        assert_eq!(recv(&mut dev), refused("could not save"), "a member's removal");
        assert_eq!(login(r.addr(), &main, ACCOUNT, PW, copy(&[], &[], 9)), refused("could not save"), "a login");
        assert_eq!(std::fs::read_to_string(&r.path).unwrap(), "{ half written", "the file is untouched");
    }

    #[test]
    fn a_control_copy_far_ahead_only_removes() {
        let (main, device, gone, stranger, later) = (Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device, &gone], quick());
        let mut control = reachable(&r, &main);
        let k = keys(&[&main, &device, &gone, &stranger, &later]);
        send(&mut control, &RelayMsg::Group { copy: copy(&[&k[1], &k[3]], &[&k[2]], 3 + 5000) });
        wait_until("the removal is taken", || !r.stored().is_member(ACCOUNT, &k[2]));
        let stored = r.stored();
        assert!(!stored.is_member(ACCOUNT, &k[3]), "nobody is added");
        assert_eq!(stored.group(ACCOUNT).unwrap().version, 4, "the version is not frozen high");
        // The main's next copy still replaces.
        send(&mut control, &RelayMsg::Group { copy: copy(&[&k[1], &k[4]], &[], 5) });
        wait_until("the next copy is taken", || r.stored().is_member(ACCOUNT, &k[4]));
    }

    #[test]
    fn a_control_copy_at_an_older_version_still_removes() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let mut control = reachable(&r, &main);
        let k = keys(&[&main, &device]);
        send(&mut control, &RelayMsg::Group { copy: copy(&[], &[&k[1]], 2) });
        wait_until("the removal is taken", || !r.stored().is_member(ACCOUNT, &k[1]));
        assert!(r.stored().is_member(ACCOUNT, &k[0]));
    }

    #[test]
    fn an_older_control_copy_adds_the_mains_new_member_and_keeps_known_removals() {
        let (main, device, gone, newcomer) = (Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device, &gone], quick());
        let k = keys(&[&main, &device, &gone, &newcomer]);
        // A member's copy removes `gone`: the relay's copy moves to 4, past the main's 3.
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Group { copy: copy(&[&k[0], &k[1]], &[&k[2]], 3) });
        wait_until("the removal is taken", || !r.stored().is_member(ACCOUNT, &k[2]));
        assert_eq!(r.stored().group(ACCOUNT).unwrap().version, 4);
        // The main, unaware of it, pairs a newcomer: its copy is at 4, not newer.
        let mut control = reachable(&r, &main);
        let mut mains = copy(&[&k[1], &k[2]], &[], 4);
        mains.members.push(member(&k[3], 4));
        send(&mut control, &RelayMsg::Group { copy: mains });
        wait_until("the newcomer is a member", || r.stored().is_member(ACCOUNT, &k[3]));
        let stored = r.stored();
        assert!(!stored.is_member(ACCOUNT, &k[2]), "the removal the relay knew stays");
        assert!(stored.is_member(ACCOUNT, &k[0]) && stored.is_member(ACCOUNT, &k[1]));
        assert!(stored.group(ACCOUNT).unwrap().removed.iter().any(|t| t.key == k[2]));
    }

    #[test]
    fn a_key_the_main_pairs_again_after_a_members_removal_gets_back_in() {
        let (main, device, k) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay(None, quick());
        let keys = keys(&[&main, &device, &k]);
        // The main joins at version 1 with `device` and `k`.
        assert_eq!(login(r.addr(), &main, ACCOUNT, PW, copy(&[&keys[1], &keys[2]], &[], 1)), RelayMsg::Ok { version: 1 });
        // A member's copy removes `k`: the relay moves to 2, the main does not know.
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Group { copy: copy(&[&keys[1]], &[&keys[2]], 1) });
        wait_until("the removal is taken", || !r.stored().is_member(ACCOUNT, &keys[2]));
        assert_eq!(r.stored().group(ACCOUNT).unwrap().version, 2);
        // The main's copy from before it knew still lists `k`: the removal stays.
        let mut control = reachable(&r, &main);
        send(&mut control, &RelayMsg::Group { copy: copy(&[&keys[1], &keys[2]], &[], 1) });
        send(&mut control, &RelayMsg::Ping);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!r.stored().is_member(ACCOUNT, &keys[2]), "a stale copy does not undo the removal");
        // Then the main pairs `k` again (version 2, `k` at generation 2): that pairing stands.
        let mut mains = copy(&[&keys[1]], &[], 2);
        mains.members.push(member(&keys[2], 2));
        send(&mut control, &RelayMsg::Group { copy: mains });
        wait_until("k is a member again", || r.stored().is_member(ACCOUNT, &keys[2]));
        assert_eq!(hello(r.addr(), &k).1, RelayMsg::Ok { version: r.stored().group(ACCOUNT).unwrap().version });
    }

    #[test]
    fn a_new_mains_first_copy_cannot_bring_back_a_key_the_relay_removed() {
        let (old, new, device, k) = (Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay(None, quick());
        let keys = keys(&[&old, &new, &device, &k]);
        // The old main joins at version 1: its copy is the relay's baseline.
        assert_eq!(login(r.addr(), &old, ACCOUNT, PW, copy(&[&keys[1], &keys[2], &keys[3]], &[], 1)), RelayMsg::Ok { version: 1 });
        // A member's copy removes `k`: the relay moves to 2, its tombstone at generation 2.
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Group { copy: copy(&[&keys[2]], &[&keys[3]], 1) });
        wait_until("the removal is taken", || !r.stored().is_member(ACCOUNT, &keys[3]));
        // The old main hands over to `new`.
        let mut h = admitted(r.addr(), &old);
        send(&mut h, &RelayMsg::Main { key: keys[1].clone() });
        assert!(matches!(recv(&mut h), RelayMsg::Ok { .. }));
        assert_eq!(r.stored().main_copy(ACCOUNT), None, "the old main's baseline goes with it");
        // The new main's first copy lists `k` at a generation past the old baseline.
        let mut control = reachable(&r, &new);
        let mut theirs = copy(&[&keys[0], &keys[2]], &[], 2);
        theirs.members.push(member(&keys[3], 2));
        send(&mut control, &RelayMsg::Group { copy: theirs });
        wait_until("the new main's copy is taken", || r.stored().main_copy(ACCOUNT) == Some(2));
        assert!(!r.stored().is_member(ACCOUNT, &keys[3]), "the relay's removal stands");
    }

    #[test]
    fn removing_the_account_closes_its_sockets() {
        let (main, device, stranger) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let (mut control, mut data, mut dev) = spliced(&r, &main, &device);
        let mut cli = r.stored();
        cli.remove(ACCOUNT).unwrap();
        cli.save().unwrap();
        // Any login or hello makes the relay read the file again.
        assert_eq!(hello(r.addr(), &stranger).1, refused("not a member"));
        assert!(ends(&mut control), "the control socket");
        assert!(ends(&mut data) && ends(&mut dev), "the spliced pair");
        wait_until("every slot is free", || r.handle.total() == 0);
        assert_eq!(hello(r.addr(), &main).1, refused("not a member"), "the main coming back");
    }

    #[test]
    fn a_removal_between_the_membership_check_and_the_slot_still_refuses() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let ctx = &r.handle.ctx;
        let k = keys(&[&main, &device]);
        // The device passed the check; its removal and the sweep after it
        // come before its slot is held, so the sweep cannot see it.
        let out = admit(ctx, ACCOUNT, &k[1], || {
            let removed = with_store(ctx, |s| s.change(|a| ((), a.merge_removals(ACCOUNT, &copy(&[], &[&k[1]], 3)))));
            assert!(removed.is_ok());
        });
        assert_eq!(out.err(), Some(NOT_A_MEMBER));
        assert_eq!(r.handle.total(), 0, "the slot is given back");
        let (_slot, version) = admit(ctx, ACCOUNT, &k[0], || {}).unwrap();
        assert_eq!(version, 4, "a member still gets in, with the version after the removal");
    }

    /// Takes at most three bytes a write, and fails after `ok` writes.
    struct Dribble {
        got: Vec<u8>,
        ok: usize,
    }

    impl Write for Dribble {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.ok == 0 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            self.ok -= 1;
            let n = buf.len().min(3);
            self.got.extend_from_slice(&buf[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn partial_writes_go_out_whole_and_an_error_keeps_the_rest() {
        let bytes: Vec<u8> = (0..10).collect();
        let mut out = bytes.clone();
        let mut to = Dribble { got: Vec::new(), ok: usize::MAX };
        write_out(&mut out, &mut to).unwrap();
        assert_eq!(to.got, bytes);
        assert!(out.is_empty());
        let mut out = bytes.clone();
        let mut to = Dribble { got: Vec::new(), ok: 2 };
        assert!(write_out(&mut out, &mut to).is_err());
        assert_eq!(to.got, bytes[..6]);
        assert_eq!(out, bytes[6..], "the unwritten rest stays for the next flush");
    }

    #[test]
    fn a_change_to_the_file_before_the_relay_starts_is_read() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::load(&path).unwrap();
        a.add(ACCOUNT, PW).unwrap();
        a.set_group(ACCOUNT, copy(&[&main.public_b64(), &device.public_b64()], &[], 3));
        a.set_main(ACCOUNT, &main.public_b64());
        a.save().unwrap();
        // `serve` loads the file; the CLI removes the account before the relay starts.
        let loaded = Accounts::load(&path).unwrap();
        let mut cli = Accounts::load(&path).unwrap();
        cli.remove(ACCOUNT).unwrap();
        cli.save().unwrap();
        let handle = start_with("127.0.0.1:0".parse().unwrap(), loaded, quick()).unwrap();
        assert_eq!(hello(handle.addr, &device).1, refused("not a member"), "the removal on the disk counts");
    }

    #[test]
    fn a_deleted_accounts_file_is_no_accounts() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let mut control = reachable(&r, &main);
        let mut dev = admitted(r.addr(), &device);
        std::fs::remove_file(&r.path).unwrap();
        // The next read of the file finds none: every socket of the account goes.
        assert_eq!(hello(r.addr(), &main).1, refused("not a member"));
        assert!(ends(&mut control) && ends(&mut dev));
        // Nothing the relay does brings the account back.
        assert_eq!(login(r.addr(), &main, ACCOUNT, PW, copy(&[], &[], 9)), refused("wrong login"));
        assert!(!r.path.exists(), "no file is written");
    }

    #[test]
    fn a_frame_dribbled_byte_by_byte_ends_at_the_pre_auth_deadline() {
        let r = relay(None, Limits { pre_auth: Duration::from_millis(500), ..Limits::default() });
        let mut c = open(r.addr());
        let t = Instant::now();
        // A masked text frame of 1000 bytes, then its bytes one at a time,
        // each well within the read tick, for 20 s if let.
        c.get_mut().write_all(&[0x81, 0x80 | 126, 0x03, 0xE8, 1, 2, 3, 4]).unwrap();
        let mut s = c.get_mut().try_clone().unwrap();
        let dribble = std::thread::spawn(move || {
            for _ in 0..1000 {
                if s.write_all(b"x").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        wait_until("the socket is no longer counted as logging in", || r.handle.ctx.pre_auth.load(Ordering::SeqCst) == 0);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        drop(c);
        let _ = dribble;
    }

    #[test]
    fn a_removed_device_dribbling_a_large_frame_is_cut_off_at_once() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let mut dev = admitted(r.addr(), &device);
        // A masked binary frame of 1 MB, then its bytes one at a time, each within the read tick.
        let mut head = vec![0x82, 0x80 | 127];
        head.extend_from_slice(&(1u64 << 20).to_be_bytes());
        head.extend_from_slice(&[1, 2, 3, 4]);
        dev.get_mut().write_all(&head).unwrap();
        let mut s = dev.get_mut().try_clone().unwrap();
        std::thread::spawn(move || {
            for _ in 0..5000 {
                if s.write_all(b"x").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(r.handle.sockets(ACCOUNT), 1);
        // The device is removed: the sweep marks its slot, and the read in progress ends.
        let k = keys(&[&device]);
        let ctx = &r.handle.ctx;
        assert!(with_store(ctx, |s| s.change(|a| ((), a.merge_removals(ACCOUNT, &copy(&[], &[&k[0]], 3))))).is_ok());
        let t = Instant::now();
        wait_until("the removed device's slot is free", || r.handle.sockets(ACCOUNT) == 0);
        assert!(t.elapsed() < Duration::from_millis(500), "{:?}", t.elapsed());
    }

    #[test]
    fn a_splice_whose_main_leaves_frees_both_slots_while_the_device_dribbles_a_frame() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let (_control, data, mut dev) = spliced(&r, &main, &device);
        // A masked binary frame of 1 MB, then its bytes one at a time, each within the read tick.
        let mut head = vec![0x82, 0x80 | 127];
        head.extend_from_slice(&(1u64 << 20).to_be_bytes());
        head.extend_from_slice(&[1, 2, 3, 4]);
        dev.get_mut().write_all(&head).unwrap();
        let mut s = dev.get_mut().try_clone().unwrap();
        std::thread::spawn(move || {
            for _ in 0..5000 {
                if s.write_all(b"x").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(r.handle.sockets(ACCOUNT), 3);
        // The main's side goes: the device's half, mid-frame, ends with it.
        drop(data);
        let t = Instant::now();
        wait_until("both spliced slots are free", || r.handle.sockets(ACCOUNT) == 1);
        assert!(t.elapsed() < Duration::from_millis(500), "{:?}", t.elapsed());
    }

    #[test]
    fn a_key_in_a_log_line_is_short_and_printable() {
        assert_eq!(who_key("ab\ncd\u{1b}éfghijk"), "abcdéfgh");
        assert_eq!(who_key("abc"), "abc");
        assert_eq!(who("t\nfake line", "\n\nkey"), "tfake line key");
    }

    #[test]
    fn a_member_of_another_account_cannot_reach_this_main() {
        let (main, other) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main], quick());
        let mut cli = r.stored();
        cli.add("b", PW).unwrap();
        cli.set_group("b", copy(&[&other.public_b64()], &[], 1));
        cli.save().unwrap();
        let _control = reachable(&r, &main);
        let mut c = open(r.addr());
        send(&mut c, &RelayMsg::Hello { account: "b".into(), version: 0 });
        prove(&mut c, &other, "b");
        assert!(matches!(recv(&mut c), RelayMsg::Ok { .. }));
        send(&mut c, &RelayMsg::Connect { key: main.public_b64() });
        assert_eq!(recv(&mut c), refused("not reachable"));
    }

    #[test]
    fn an_accept_from_another_member_is_refused() {
        let (main, device, other) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device, &other], quick());
        let mut control = reachable(&r, &main);
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Connect { key: main.public_b64() });
        let RelayMsg::Incoming { id, .. } = recv_skipping_pings(&mut control) else { panic!("no incoming") };
        let mut thief = admitted(r.addr(), &other);
        send(&mut thief, &RelayMsg::Accept { id: id.clone() });
        assert_eq!(recv(&mut thief), refused("not the main"));
        // The main the incoming was for can still take it.
        let mut data = admitted(r.addr(), &main);
        send(&mut data, &RelayMsg::Accept { id });
        assert_eq!(recv(&mut data), RelayMsg::Ok { version: 3 });
        assert_eq!(recv(&mut dev), RelayMsg::Ok { version: 3 });
    }

    #[test]
    fn a_main_that_handed_over_may_not_take_an_older_incoming() {
        let (main, device, next) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device, &next], quick());
        let mut control = reachable(&r, &main);
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Connect { key: main.public_b64() });
        let RelayMsg::Incoming { id, .. } = recv_skipping_pings(&mut control) else { panic!("no incoming") };
        let mut h = admitted(r.addr(), &main);
        send(&mut h, &RelayMsg::Main { key: next.public_b64() });
        assert!(matches!(recv(&mut h), RelayMsg::Ok { .. }));
        let mut data = admitted(r.addr(), &main);
        send(&mut data, &RelayMsg::Accept { id });
        assert_eq!(recv(&mut data), refused("not the main"));
        assert_eq!(recv_skipping_pings(&mut dev), refused("not reachable"), "the device is told");
    }

    #[test]
    fn a_member_that_is_not_the_main_may_not_be_reachable_or_forget() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Reachable);
        assert_eq!(recv(&mut dev), refused("not the main"));
        assert!(!r.handle.reachable(ACCOUNT, &device.public_b64()));
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Forget);
        assert_eq!(recv(&mut dev), refused("not the main"));
        let stored = r.stored();
        assert!(stored.is_member(ACCOUNT, &main.public_b64()) && stored.is_member(ACCOUNT, &device.public_b64()), "the group stays");
        assert_eq!(stored.main(ACCOUNT), Some(main.public_b64().as_str()));
        // The main's own forget still works.
        let mut leaving = admitted(r.addr(), &main);
        send(&mut leaving, &RelayMsg::Forget);
        assert_eq!(recv(&mut leaving), RelayMsg::Ok { version: 0 });
        let stored = r.stored();
        assert!(stored.group(ACCOUNT).is_none());
        assert_eq!(stored.main(ACCOUNT), None, "the main goes with the group");
    }

    #[test]
    fn main_hands_the_main_role_to_a_member() {
        let (old, new, device) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&old, &new, &device], quick());
        let mut old_control = reachable(&r, &old);
        let mut dev = admitted(r.addr(), &device);
        let mut handing = admitted(r.addr(), &old);
        send(&mut handing, &RelayMsg::Main { key: new.public_b64() });
        assert_eq!(recv(&mut handing), RelayMsg::Ok { version: 3 });
        assert_eq!(r.stored().main(ACCOUNT), Some(new.public_b64().as_str()));
        assert!(ends(&mut old_control), "the old main's control socket is closed");
        wait_until("the old main is not reachable", || !r.handle.reachable(ACCOUNT, &old.public_b64()));
        // The new main may now be reachable, and a device reaches it.
        let mut new_control = reachable(&r, &new);
        send(&mut dev, &RelayMsg::Connect { key: new.public_b64() });
        assert!(matches!(recv_skipping_pings(&mut new_control), RelayMsg::Incoming { .. }));
        // The old main is still a member, but no longer the main.
        let mut back = admitted(r.addr(), &old);
        send(&mut back, &RelayMsg::Reachable);
        assert_eq!(recv(&mut back), refused("not the main"));
        assert!(r.handle.reachable(ACCOUNT, &new.public_b64()), "the new main stays reachable");
    }

    #[test]
    fn main_on_the_control_socket_answers_then_closes_it() {
        let (old, new) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&old, &new], quick());
        let mut control = reachable(&r, &old);
        send(&mut control, &RelayMsg::Main { key: new.public_b64() });
        assert_eq!(recv_skipping_pings(&mut control), RelayMsg::Ok { version: 3 });
        assert!(ends(&mut control));
        wait_until("the control socket is gone", || !r.handle.reachable(ACCOUNT, &old.public_b64()));
        assert_eq!(r.stored().main(ACCOUNT), Some(new.public_b64().as_str()));
    }

    #[test]
    fn main_from_a_non_main_or_naming_a_non_member_is_refused() {
        let (main, device, stranger) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let _control = reachable(&r, &main);
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Main { key: device.public_b64() });
        assert_eq!(recv(&mut dev), refused("not the main"), "a member cannot make itself the main");
        let mut c = admitted(r.addr(), &main);
        send(&mut c, &RelayMsg::Main { key: stranger.public_b64() });
        assert_eq!(recv(&mut c), refused("not a member"));
        assert_eq!(r.stored().main(ACCOUNT), Some(main.public_b64().as_str()), "nothing changed");
        assert!(r.handle.reachable(ACCOUNT, &main.public_b64()), "the main stays reachable");
    }

    #[test]
    fn a_member_cannot_have_its_copy_taken_whole() {
        let (main, device, stranger) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], quick());
        let k = keys(&[&main, &device, &stranger]);
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Reachable);
        assert_eq!(recv(&mut dev), refused("not the main"));
        // Its copy on an admitted socket adds no one.
        let mut dev = admitted(r.addr(), &device);
        send(&mut dev, &RelayMsg::Group { copy: copy(&[&k[0], &k[2]], &[], 4) });
        send(&mut dev, &RelayMsg::Ping);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!r.stored().is_member(ACCOUNT, &k[2]));
    }

    #[test]
    fn a_removal_from_the_file_closes_a_control_socket_within_a_ping() {
        let main = Keypair::generate();
        let r = relay_of(&[&main], Limits { ping_every: Duration::from_millis(100), ..quick() });
        let mut control = reachable(&r, &main);
        let mut cli = r.stored();
        cli.remove(ACCOUNT).unwrap();
        cli.save().unwrap();
        // No other socket touches the store: the relay's own tick reads the file.
        wait_until("every slot is free", || r.handle.total() == 0);
        assert!(ends(&mut control), "the control socket is closed");
    }

    #[test]
    fn a_removal_from_the_file_closes_a_device_socket_with_no_main_connected() {
        let (main, device) = (Keypair::generate(), Keypair::generate());
        let r = relay_of(&[&main, &device], Limits { ping_every: Duration::from_millis(100), ..quick() });
        let mut dev = admitted(r.addr(), &device);
        let mut cli = r.stored();
        cli.remove(ACCOUNT).unwrap();
        cli.save().unwrap();
        // No control socket and nothing else touching the store: the relay reads the file on its own.
        wait_until("every slot is free", || r.handle.total() == 0);
        assert!(ends(&mut dev), "the device's socket is closed");
    }

    #[cfg(unix)]
    #[test]
    fn a_change_that_cannot_be_saved_is_undone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::load(&path).unwrap();
        a.add(ACCOUNT, PW).unwrap();
        a.set_group(ACCOUNT, copy(&["A"], &[], 3));
        a.set_main(ACCOUNT, "A");
        a.save().unwrap();
        let seen = stamp(&path);
        let mut store = Store { accounts: a, seen, dirty: false };
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        let out = store.change(|a| {
            a.forget_group(ACCOUNT);
            ((), true)
        });
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(out.is_err(), "the save failed");
        assert!(store.accounts.group(ACCOUNT).is_some(), "the group is back");
        assert_eq!(store.accounts.main(ACCOUNT), Some("A"));
        assert!(!store.dirty, "no socket is closed for a change that never happened");
        assert!(Accounts::load(&path).unwrap().group(ACCOUNT).is_some());
    }

    #[test]
    fn a_change_whose_directory_cannot_be_synced_is_kept_but_not_acknowledged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::load(&path).unwrap();
        a.add(ACCOUNT, PW).unwrap();
        a.set_group(ACCOUNT, copy(&["A"], &[], 3));
        a.set_main(ACCOUNT, "A");
        a.save().unwrap();
        let seen = stamp(&path);
        let mut store = Store { accounts: a, seen, dirty: false };
        crate::accounts::FAIL_DIR_SYNC.with(|f| f.set(true));
        let out = store.change(|a| {
            a.forget_group(ACCOUNT);
            ((), true)
        });
        crate::accounts::FAIL_DIR_SYNC.with(|f| f.set(false));
        assert!(out.is_err(), "the forget is not acknowledged");
        assert!(store.accounts.group(ACCOUNT).is_none(), "the relay holds what the file says");
        assert!(Accounts::load(&path).unwrap().group(ACCOUNT).is_none());
        assert!(store.dirty, "the sockets the change ends are swept");
        assert_eq!(store.seen, stamp(&path), "the file is not read again as someone else's change");
    }
}
