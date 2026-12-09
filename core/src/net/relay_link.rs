//! Maya's link to a relay: the TLS WebSocket (this part), and the relay
//! client built on it.
use super::client::{resolve_with, TIMED_OUT};
use super::group::GroupCopy;
use super::identity::Keypair;
use super::protocol::PRE_AUTH_FRAME;
use super::relay_proto::{decode, encode, relay_url, Decoded, RelayInfo, RelayMsg, RELAY_VERSION};
use super::secure::{self, Fail};
use super::{guarded, tcp_clone, tcp_of, Stream};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Connector, HandshakeError, Message, WebSocket};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a join may take: the relay checks the password with Argon2.
const JOIN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a forget, or a hand-over of the main role, may take.
const FORGET_TIMEOUT: Duration = Duration::from_secs(15);

/// The relay refused the password or the account name.
pub const LOGIN_REFUSED: &str = "The relay refused the login.";
/// The relay locked the account after wrong passwords.
pub const LOCKED: &str = "Too many wrong passwords; try again in 15 minutes.";
/// This Maya's key is not a live member of the relay's group.
pub const NOT_IN_RELAY_GROUP: &str = "This device isn't in the relay's group.";
pub const TOO_MANY_SOCKETS: &str = "The relay has too many connections for this account.";
/// This Maya's key is a member, but the relay holds another as the main:
/// a Make main whose hand-over has not reached the relay (yet).
pub const NOT_THE_MAIN: &str = "This Maya isn't the main on the relay. Join the relay again from Settings → Devices.";
/// The relay speaks a newer relay protocol.
pub const UPDATE_MAYA: &str = "Update Maya";
/// The relay speaks an older relay protocol.
pub const UPDATE_RELAY: &str = "Update the relay";
/// The read timeout of an open link, the LAN client's tick.
const READ_TICK: Duration = Duration::from_millis(100);

/// Roots the tests trust instead of the web's, set by `trust_for_tests`.
#[cfg(feature = "test-hooks")]
static TEST_ROOTS: std::sync::OnceLock<Arc<rustls::RootCertStore>> = std::sync::OnceLock::new();

/// Makes `open` trust `roots` instead of the web's roots, for the rest of the process.
#[cfg(feature = "test-hooks")]
pub fn trust_for_tests(roots: rustls::RootCertStore) {
    let _ = TEST_ROOTS.set(Arc::new(roots));
}

fn roots() -> Arc<rustls::RootCertStore> {
    #[cfg(feature = "test-hooks")]
    if let Some(r) = TEST_ROOTS.get() {
        return r.clone();
    }
    Arc::new(rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() })
}

/// `address` with the https port added when it names none.
fn with_port(address: &str) -> String {
    let after = address.rsplit_once(']').map_or(address, |(_, r)| r);
    if after.contains(':') || (address.contains(':') && !address.starts_with('[')) {
        address.to_string()
    } else {
        format!("{address}:443")
    }
}

/// A TLS WebSocket to the relay at `address` (a host name with an optional
/// `:port`), checked against the web's roots. The upgrade polls `stop` and
/// `deadline`; the socket comes back blocking, with the LAN client's timeouts.
pub fn open(address: &str, deadline: Instant, stop: &AtomicBool) -> Result<WebSocket<Stream>, String> {
    open_with(address, deadline, stop, roots())
}

fn open_with(address: &str, deadline: Instant, stop: &AtomicBool, roots: Arc<rustls::RootCertStore>) -> Result<WebSocket<Stream>, String> {
    let unreachable = || format!("Can't reach {address}");
    // Looked up on a helper thread, so a stuck resolver cannot outlast `deadline`.
    let target = with_port(address);
    let lookup = CONNECT_TIMEOUT.min(deadline.saturating_duration_since(Instant::now()));
    let addrs = resolve_with(address, lookup, move || target.to_socket_addrs().map(|a| a.collect())).map_err(|_| unreachable())?;
    let mut tcp = None;
    for a in addrs {
        if stop.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        if let Ok(s) = TcpStream::connect_timeout(&a, CONNECT_TIMEOUT.min(left)) {
            tcp = Some(s);
            break;
        }
    }
    let tcp = tcp.ok_or_else(unreachable)?;
    let _ = tcp.set_nodelay(true);
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS is not available: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    // Small until the relay is trusted with more, as on the LAN.
    let ws_config = WebSocketConfig::default().max_message_size(Some(PRE_AUTH_FRAME)).max_frame_size(Some(PRE_AUTH_FRAME));
    // Non-blocking for the upgrade, as on the LAN (`client::connect`): the loop
    // below checks `stop` and `deadline` on every turn.
    tcp.set_nonblocking(true).map_err(|_| unreachable())?;
    let mut attempt = tungstenite::client_tls_with_config(relay_url(address), tcp, Some(ws_config), Some(Connector::Rustls(Arc::new(cfg))));
    loop {
        match attempt {
            Ok((ws, _)) => {
                if let Some(t) = tcp_of(ws.get_ref()) {
                    t.set_nonblocking(false).map_err(|_| unreachable())?;
                    let _ = t.set_read_timeout(Some(READ_TICK));
                    let _ = t.set_write_timeout(Some(Duration::from_secs(5)));
                }
                return Ok(ws);
            }
            Err(HandshakeError::Interrupted(mid)) => {
                if stop.load(Ordering::Relaxed) {
                    return Err("stopped".into());
                }
                if Instant::now() > deadline {
                    return Err(format!("{address} did not answer as a relay."));
                }
                std::thread::sleep(super::secure::HANDSHAKE_POLL);
                attempt = mid.handshake();
            }
            Err(HandshakeError::Failure(e)) => return Err(failure(address, e)),
        }
    }
}

/// What a failed upgrade means to the person: a bad certificate, or a server that is no relay.
fn failure(address: &str, e: tungstenite::Error) -> String {
    let tls = match &e {
        tungstenite::Error::Tls(_) => Some(e.to_string()),
        tungstenite::Error::Io(io) => io.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>()).map(|r| r.to_string()),
        _ => None,
    };
    match tls {
        Some(t) => format!("{address}'s certificate is not valid: {t}"),
        None => format!("{address} did not answer as a relay: {e}"),
    }
}

/// What a device calls a main it knows no name for.
pub const THE_MAIN: &str = "The main Maya";

/// What a device reads when the relay holds no connection from its main.
pub fn not_connected(main: &str) -> String {
    format!("{main} isn't connected to the relay right now.")
}

/// `e`, a `connect_to` error, with the main named when it says the main is not on the relay.
pub fn name_the_main(e: String, main: &str) -> String {
    if e == not_connected(THE_MAIN) { not_connected(main) } else { e }
}

/// What the user reads for a relay's `refused` reason.
pub fn refusal_message(reason: &str) -> String {
    match reason {
        "wrong login" => LOGIN_REFUSED.into(),
        "locked" => LOCKED.into(),
        "not a member" => NOT_IN_RELAY_GROUP.into(),
        "too many sockets" => TOO_MANY_SOCKETS.into(),
        "update maya" => UPDATE_MAYA.into(),
        "update the relay" => UPDATE_RELAY.into(),
        "timed out" => TIMED_OUT.into(),
        "not reachable" => not_connected(THE_MAIN),
        "not the main" => NOT_THE_MAIN.into(),
        other => format!("The relay refused: {}", other.chars().filter(|c| !c.is_control()).take(80).collect::<String>()),
    }
}

/// What the user reads for a relay message of relay protocol `v`.
pub fn version_message(v: u32) -> String {
    if v > RELAY_VERSION { UPDATE_MAYA.into() } else { UPDATE_RELAY.into() }
}

fn not_a_relay(address: &str) -> String {
    format!("{address} did not answer as a relay.")
}

fn say(ws: &mut WebSocket<Stream>, msg: &RelayMsg, address: &str) -> Result<(), String> {
    ws.send(Message::text(encode(msg))).map_err(|_| format!("Can't reach {address}"))
}

/// The relay's next message by `deadline`, its `Ping`s skipped. The
/// deadline and `stop` hold even while a frame is still arriving.
fn read_msg(ws: &mut WebSocket<Stream>, deadline: Instant, stop: &AtomicBool, address: &str) -> Result<RelayMsg, String> {
    let tcp = tcp_clone(ws);
    guarded(tcp, Some(deadline), stop, || next_msg(ws, deadline, stop, address))
}

fn next_msg(ws: &mut WebSocket<Stream>, deadline: Instant, stop: &AtomicBool, address: &str) -> Result<RelayMsg, String> {
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        if Instant::now() > deadline {
            return Err(TIMED_OUT.into());
        }
        match ws.read() {
            Ok(Message::Text(t)) => match decode(&t) {
                Ok(RelayMsg::Ping) => {}
                Ok(m) => return Ok(m),
                Err(Decoded::OtherVersion(v)) => return Err(version_message(v)),
                Err(Decoded::Malformed) => return Err(not_a_relay(address)),
            },
            Ok(Message::Binary(_)) => return Err(not_a_relay(address)),
            Ok(Message::Close(_)) => return Err(format!("{address} closed the connection.")),
            Ok(_) => {}
            Err(e) if secure::is_timeout(&e) => {}
            Err(_) => return Err(format!("Can't reach {address}")),
        }
    }
}

/// The relay's answer to a request: `Ok`'s version, or its refusal as the user reads it.
fn answer(ws: &mut WebSocket<Stream>, deadline: Instant, stop: &AtomicBool, address: &str) -> Result<u64, String> {
    match read_msg(ws, deadline, stop, address)? {
        RelayMsg::Ok { version } => Ok(version),
        RelayMsg::Refused { reason } => Err(refusal_message(&reason)),
        _ => Err(not_a_relay(address)),
    }
}

/// Proves `me` to the relay for `account`; a refusal the relay sent
/// meanwhile becomes its message. The deadline and `stop` hold even while
/// a frame is still arriving.
fn prove(ws: &mut WebSocket<Stream>, me: &Keypair, account: &str, deadline: Instant, stop: &AtomicBool, address: &str) -> Result<(), String> {
    let tcp = tcp_clone(ws);
    let proved = guarded(tcp, Some(deadline), stop, || secure::prove_key(ws, me, account, deadline, &|| stop.load(Ordering::Relaxed)));
    proved.map_err(|f| match f {
        Fail::Refused(text) => match decode(&text) {
            Ok(RelayMsg::Refused { reason }) => refusal_message(&reason),
            Err(Decoded::OtherVersion(v)) => version_message(v),
            _ => not_a_relay(address),
        },
        Fail::Io(e) if e == "stopped" => e,
        Fail::Io(e) if e == "timed out" => TIMED_OUT.into(),
        Fail::Io(_) => format!("Can't reach {address}"),
        Fail::Crypto | Fail::Malformed | Fail::OldPeer => not_a_relay(address),
    })
}

/// Says `hello` for `info`'s account with this Maya's group `version`,
/// proves `me` and waits for the relay to let it in. Returns the version
/// of the group the relay holds.
pub fn hello(ws: &mut WebSocket<Stream>, info: &RelayInfo, me: &Keypair, version: u64, deadline: Instant, stop: &AtomicBool) -> Result<u64, String> {
    say(ws, &RelayMsg::Hello { account: info.account.clone(), version }, &info.address)?;
    prove(ws, me, &info.account, deadline, stop, &info.address)?;
    answer(ws, deadline, stop, &info.address)
}

/// Asks the relay, on a socket it let in, to make this main reachable, and
/// waits for its yes by `deadline`. Returns the version of the group the
/// relay holds; a refusal (another Maya is the main) as the user reads it.
pub fn reachable(ws: &mut WebSocket<Stream>, info: &RelayInfo, deadline: Instant, stop: &AtomicBool) -> Result<u64, String> {
    say(ws, &RelayMsg::Reachable, &info.address)?;
    answer(ws, deadline, stop, &info.address)
}

/// Closes a socket to the relay, giving the relay a moment to agree,
/// and no more even while a frame is still arriving.
pub fn close(ws: &mut WebSocket<Stream>) {
    let end = Instant::now() + Duration::from_millis(500);
    let tcp = tcp_clone(ws);
    guarded(tcp, Some(end), &AtomicBool::new(false), || {
        let _ = ws.close(None);
        while Instant::now() < end {
            match ws.read() {
                Ok(_) => {}
                Err(e) if secure::is_timeout(&e) => {}
                Err(_) => break,
            }
        }
    });
}

/// Runs `f` on a fresh socket to the relay, then closes it, all by `deadline`.
fn with_socket<T>(info: &RelayInfo, deadline: Instant, stop: &AtomicBool, f: impl FnOnce(&mut WebSocket<Stream>) -> Result<T, String>) -> Result<T, String> {
    let mut ws = open(&info.address, deadline, stop)?;
    exchange(&mut ws, deadline, stop, f)
}

/// Runs `f` on `ws`, then closes it. The deadline and `stop` hold for the
/// whole of it, writes included: a relay that takes what is sent slowly,
/// or sends a frame in small pieces, cannot keep it going past either.
fn exchange<R>(ws: &mut WebSocket<Stream>, deadline: Instant, stop: &AtomicBool, f: impl FnOnce(&mut WebSocket<Stream>) -> R) -> R {
    let tcp = tcp_clone(ws);
    guarded(tcp, Some(deadline), stop, || {
        let out = f(ws);
        close(ws);
        out
    })
}

/// What a person typed as the relay's address, as the relay is dialled:
/// trimmed, without a leading `https://`, `wss://`, `http://` or `ws://`
/// (the relay is always dialled over TLS) and without a trailing `/`.
pub fn normalise_address(typed: &str) -> String {
    let t = typed.trim();
    let t = ["https://", "wss://", "http://", "ws://"].iter().find_map(|p| t.strip_prefix(p)).unwrap_or(t);
    t.trim_end_matches('/').trim().to_string()
}

/// The relay `address` reaches, in one spelling, for telling whether two
/// addresses are the same relay: tidied as `normalise_address` does, the
/// host in lower case without a trailing dot, and without the default
/// `:443`. Dialling still uses the address as it was typed.
pub fn canonical_address(address: &str) -> String {
    let a = normalise_address(address).to_ascii_lowercase();
    let (host, port) = match a.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((h, p)) => (format!("[{h}]"), p.strip_prefix(':').map(str::to_string)),
            None => (a.clone(), None),
        },
        // One colon: a port. More: a bare IPv6 address, which has none.
        None if a.matches(':').count() == 1 => a.split_once(':').map(|(h, p)| (h.to_string(), Some(p.to_string()))).unwrap_or_default(),
        None => (a.clone(), None),
    };
    let host = host.trim_end_matches('.');
    match port.as_deref() {
        None | Some("") | Some("443") => host.to_string(),
        Some(p) => format!("{host}:{p}"),
    }
}

/// A join that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinFailed {
    /// What the person reads.
    pub message: String,
    /// The relay may have stored the group, and this key as its main, all
    /// the same: the whole group reached it, and then its answer was lost,
    /// was no answer, or was "could not save" (whose file may have changed).
    /// `false` when the group never fully left, or the relay refused before
    /// storing anything.
    pub maybe_stored: bool,
}

impl From<JoinFailed> for String {
    fn from(f: JoinFailed) -> String {
        f.message
    }
}

/// The relay's refusal when a change could not be saved: the only refusal
/// a join can get after the relay began to store the group.
const NOT_SAVED_REASON: &str = "could not save";

/// The join: logs in to `info`'s account with `password`, proves `me` and
/// hands the relay `wire_group`, which it stores in place of any group it
/// held (with `me` in it). The password is not kept.
pub fn join(info: &RelayInfo, password: &str, me: &Keypair, wire_group: &GroupCopy) -> Result<(), JoinFailed> {
    let stop = AtomicBool::new(false);
    let deadline = Instant::now() + JOIN_TIMEOUT;
    let mut ws = open(&info.address, deadline, &stop).map_err(|message| JoinFailed { message, maybe_stored: false })?;
    exchange(&mut ws, deadline, &stop, |ws| join_on(ws, info, password, me, wire_group, deadline, &stop))
}

/// The join's exchange on `ws`, open to the relay.
fn join_on(ws: &mut WebSocket<Stream>, info: &RelayInfo, password: &str, me: &Keypair, wire_group: &GroupCopy, deadline: Instant, stop: &AtomicBool) -> Result<(), JoinFailed> {
    let before = |message: String| JoinFailed { message, maybe_stored: false };
    say(ws, &RelayMsg::Login { account: info.account.clone(), password: password.into() }, &info.address).map_err(before)?;
    prove(ws, me, &info.account, deadline, stop, &info.address).map_err(before)?;
    // A group that did not leave whole is no group the relay can store.
    say(ws, &RelayMsg::Group { copy: wire_group.clone() }, &info.address).map_err(before)?;
    let after = |message: String| JoinFailed { message, maybe_stored: true };
    match read_msg(ws, deadline, stop, &info.address).map_err(after)? {
        RelayMsg::Ok { .. } => Ok(()),
        RelayMsg::Refused { reason } => Err(JoinFailed { message: refusal_message(&reason), maybe_stored: reason == NOT_SAVED_REASON }),
        _ => Err(after(not_a_relay(&info.address))),
    }
}

/// Asks the relay to delete the account's group; the account and its
/// password stay. `me` must be a member; `version` is its group's.
pub fn forget(info: &RelayInfo, me: &Keypair, version: u64) -> Result<(), String> {
    let stop = AtomicBool::new(false);
    let deadline = Instant::now() + FORGET_TIMEOUT;
    with_socket(info, deadline, &stop, |ws| {
        hello(ws, info, me, version, deadline, &stop)?;
        say(ws, &RelayMsg::Forget, &info.address)?;
        answer(ws, deadline, &stop, &info.address).map(|_| ())
    })
}

/// Make main on the relay: the main `me` tells the relay that the member
/// with `new_main` (base64) is the main now. The relay then lets only the
/// new main be reachable and closes `me`'s control socket. `version` is
/// `me`'s group version.
pub fn hand_over(info: &RelayInfo, me: &Keypair, version: u64, new_main: &str) -> Result<(), String> {
    let stop = AtomicBool::new(false);
    let deadline = Instant::now() + FORGET_TIMEOUT;
    with_socket(info, deadline, &stop, |ws| {
        hello(ws, info, me, version, deadline, &stop)?;
        say(ws, &RelayMsg::Main { key: new_main.into() }, &info.address)?;
        answer(ws, deadline, &stop, &info.address).map(|_| ())
    })
}

/// A device's socket to the main with `main_key` (base64) through the
/// relay, ready for the protocol 2 handshake. The relay waits up to 10 s
/// for the main to answer, so `deadline` should leave room for that.
pub fn connect_to(info: &RelayInfo, me: &Keypair, main_key: &str, version: u64, deadline: Instant, stop: &AtomicBool) -> Result<WebSocket<Stream>, String> {
    spliced(info, me, version, &RelayMsg::Connect { key: main_key.into() }, deadline, stop)
}

/// A main's data socket for the relay's incoming connection `id`, ready
/// for the protocol 2 handshake.
pub fn accept(info: &RelayInfo, me: &Keypair, id: &str, version: u64, deadline: Instant, stop: &AtomicBool) -> Result<WebSocket<Stream>, String> {
    spliced(info, me, version, &RelayMsg::Accept { id: id.into() }, deadline, stop)
}

/// A socket the relay lets in, then splices once it answers `ask` with `ok`.
fn spliced(info: &RelayInfo, me: &Keypair, version: u64, ask: &RelayMsg, deadline: Instant, stop: &AtomicBool) -> Result<WebSocket<Stream>, String> {
    let mut ws = open(&info.address, deadline, stop)?;
    // Under the deadline as a whole, writes included, as `exchange`.
    let tcp = tcp_clone(&ws);
    let joined = guarded(tcp, Some(deadline), stop, || {
        let joined = hello(&mut ws, info, me, version, deadline, stop).and_then(|_| say(&mut ws, ask, &info.address)).and_then(|()| answer(&mut ws, deadline, stop, &info.address));
        if joined.is_err() {
            close(&mut ws);
        }
        joined
    });
    joined.map(|_| ws)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_typed_relay_address_is_tidied() {
        assert_eq!(normalise_address("  https://relay.example.com/ "), "relay.example.com");
        assert_eq!(normalise_address("wss://relay.example.com:7443//"), "relay.example.com:7443");
        assert_eq!(normalise_address("http://relay.example.com/"), "relay.example.com");
        assert_eq!(normalise_address("ws://relay.example.com:7443"), "relay.example.com:7443");
        assert_eq!(normalise_address("relay.example.com"), "relay.example.com");
        assert_eq!(normalise_address("  "), "");
    }

    #[test]
    fn one_relay_has_one_canonical_address() {
        let same = ["relay.example.com", "relay.example.com:443", "Relay.Example.COM", "relay.example.com.", "RELAY.example.com.:443", "https://relay.example.com/", "wss://relay.example.com:443/", " relay.example.com "];
        for a in same {
            assert_eq!(canonical_address(a), "relay.example.com", "{a}");
        }
        assert_eq!(canonical_address("relay.example.com:7443"), "relay.example.com:7443", "another port is another relay");
        assert_eq!(canonical_address("Relay.example.com.:7443"), "relay.example.com:7443");
        assert_eq!(canonical_address("[::1]:443"), "[::1]");
        assert_eq!(canonical_address("[::1]:7443"), "[::1]:7443");
        assert_eq!(canonical_address("10.0.0.2:443"), "10.0.0.2");
        let info = |address: &str, account: &str| RelayInfo { address: address.into(), account: account.into() };
        assert!(info("relay.example.com", "team").same(&info("Relay.Example.com:443", "team")));
        assert!(!info("relay.example.com", "team").same(&info("relay.example.com", "other")), "another account");
        assert!(!info("relay.example.com", "team").same(&info("relay.example.com:8443", "team")));
    }

    /// A TLS WebSocket echo server on localhost with a fresh certificate; returns its port and the certificate.
    fn echo_server() -> (u16, rustls::pki_types::CertificateDer<'static>) {
        let ck = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let cert = ck.cert.der().clone();
        let key = rustls::pki_types::PrivateKeyDer::try_from(ck.signing_key.serialize_der()).unwrap();
        let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key)
            .unwrap();
        let cfg = Arc::new(cfg);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            while let Ok((tcp, _)) = l.accept() {
                let cfg = cfg.clone();
                std::thread::spawn(move || {
                    let conn = rustls::ServerConnection::new(cfg).unwrap();
                    let tls = rustls::StreamOwned::new(conn, tcp);
                    let Ok(mut ws) = tungstenite::accept(tls) else { return };
                    while let Ok(m) = ws.read() {
                        if m.is_binary() {
                            let _ = ws.send(m);
                            let _ = ws.flush();
                        }
                    }
                });
            }
        });
        (port, cert)
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    #[test]
    fn a_refusal_reads_as_the_user_should_see_it() {
        let read = |r: &str| refusal_message(r);
        assert_eq!(read("wrong login"), "The relay refused the login.");
        assert_eq!(read("locked"), "Too many wrong passwords; try again in 15 minutes.");
        assert_eq!(read("not a member"), "This device isn't in the relay's group.");
        assert_eq!(read("too many sockets"), "The relay has too many connections for this account.");
        assert_eq!(read("update maya"), "Update Maya");
        assert_eq!(read("update the relay"), "Update the relay");
        assert_eq!(read("timed out"), TIMED_OUT);
        assert_eq!(read("not reachable"), "The main Maya isn't connected to the relay right now.");
        assert_eq!(read("not the main"), "This Maya isn't the main on the relay. Join the relay again from Settings → Devices.");
        assert_eq!(name_the_main(read("not reachable"), "Mac"), "Mac isn't connected to the relay right now.");
        assert_eq!(name_the_main(read("locked"), "Mac"), read("locked"));
        assert_eq!(read("odd\n\u{1b}[31m"), "The relay refused: odd[31m", "control characters are dropped");
        assert_eq!(version_message(RELAY_VERSION + 1), "Update Maya");
        assert_eq!(version_message(RELAY_VERSION - 1), "Update the relay");
    }

    #[test]
    fn opens_a_tls_websocket_to_a_server_with_a_trusted_certificate() {
        let (port, cert) = echo_server();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert).unwrap();
        let mut ws = open_with(&format!("localhost:{port}"), soon(), &AtomicBool::new(false), Arc::new(roots)).unwrap();
        ws.send(tungstenite::Message::binary(vec![1u8, 2, 3])).unwrap();
        ws.flush().unwrap();
        let m = ws.read().unwrap();
        assert_eq!(m.into_data().as_ref(), &[1u8, 2, 3]);
        let _ = std::io::stdout().flush();
    }

    #[test]
    fn refuses_an_untrusted_certificate() {
        let (port, _cert) = echo_server();
        let e = open(&format!("localhost:{port}"), soon(), &AtomicBool::new(false)).unwrap_err();
        assert!(e.contains("certificate"), "{e}");
    }

    /// A server that takes the TCP connection and never says a word. Tests
    /// reach it as 127.0.0.1: Windows takes 2 s to refuse `localhost`'s ::1.
    fn silent_server() -> (u16, TcpListener) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        (l.local_addr().unwrap().port(), l)
    }

    #[test]
    fn a_relay_that_never_answers_ends_at_the_deadline() {
        let (port, _l) = silent_server();
        let t = Instant::now();
        let e = open(&format!("127.0.0.1:{port}"), Instant::now() + Duration::from_millis(500), &AtomicBool::new(false)).unwrap_err();
        assert!(e.contains("did not answer"), "{e}");
        assert!(t.elapsed() < Duration::from_millis(1500), "{:?}", t.elapsed());
    }

    /// A socket that dribbles a byte every 20 ms for 20 s; returns the reading end.
    fn dribbler() -> TcpStream {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            for _ in 0..1000 {
                if s.write_all(b"x").is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.set_read_timeout(Some(READ_TICK)).unwrap();
        c
    }

    /// Reads until the socket ends: with the dribbler, 20 s unless cut short.
    fn drain(mut c: &TcpStream) {
        use std::io::Read;
        let mut b = [0u8; 16];
        while matches!(c.read(&mut b), Ok(n) if n > 0) {}
    }

    #[test]
    fn a_guarded_read_ends_at_the_deadline_or_a_stop_while_bytes_keep_coming() {
        let c = dribbler();
        let t = Instant::now();
        guarded(c.try_clone().ok(), Some(Instant::now() + Duration::from_millis(300)), &AtomicBool::new(false), || drain(&c));
        assert!(t.elapsed() < Duration::from_secs(2), "the deadline: {:?}", t.elapsed());
        let c = dribbler();
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            s2.store(true, Ordering::SeqCst);
        });
        let t = Instant::now();
        guarded(c.try_clone().ok(), None, &stop, || drain(&c));
        assert!(t.elapsed() < Duration::from_secs(2), "the stop: {:?}", t.elapsed());
    }

    #[test]
    fn a_relay_that_takes_a_large_join_slowly_is_given_up_at_the_deadline() {
        // Lets the key proof through, then reads 4 KB every 50 ms for 15 s.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (tcp, _) = l.accept().unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let _ = ws.read();
            if secure::check_key(&mut ws, "t", Instant::now() + Duration::from_secs(5), &|| false).is_err() {
                return;
            }
            use std::io::Read;
            let mut b = [0u8; 4096];
            for _ in 0..300 {
                if !matches!(ws.get_mut().read(&mut b), Ok(n) if n > 0) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        tcp.set_read_timeout(Some(READ_TICK)).unwrap();
        tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        let (mut ws, _) = tungstenite::client(format!("ws://127.0.0.1:{port}/"), Stream::Plain(tcp)).unwrap();
        let info = RelayInfo { address: format!("127.0.0.1:{port}"), account: "t".into() };
        let big = crate::config::PairedAssistant { id: "a".into(), name: "x".repeat(16 << 20), hostname: String::new(), platform: String::new(), key: String::new(), address: String::new(), last_seen: None, mirror: false, generation: 0 };
        let group = GroupCopy { version: 1, members: vec![big], removed: vec![], relay: None };
        let me = Keypair::generate();
        let stop = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(1);
        let t = Instant::now();
        let out = exchange(&mut ws, deadline, &stop, |ws| join_on(ws, &info, "pw", &me, &group, deadline, &stop));
        assert!(out.is_err());
        assert!(t.elapsed() < Duration::from_millis(2500), "the deadline held while the group was still being sent: {:?}", t.elapsed());
    }

    /// A stand-in relay on plain TCP that takes a join's login and key
    /// proof, then does `then`; returns the joiner's socket to it.
    fn join_stand_in(then: impl FnOnce(&mut WebSocket<TcpStream>) + Send + 'static) -> WebSocket<Stream> {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (tcp, _) = l.accept().unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let _ = ws.read();
            if secure::check_key(&mut ws, "t", Instant::now() + Duration::from_secs(5), &|| false).is_err() {
                return;
            }
            then(&mut ws);
        });
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        tcp.set_read_timeout(Some(READ_TICK)).unwrap();
        tungstenite::client(format!("ws://127.0.0.1:{port}/"), Stream::Plain(tcp)).unwrap().0
    }

    fn join_through(then: impl FnOnce(&mut WebSocket<TcpStream>) + Send + 'static) -> Result<(), JoinFailed> {
        let mut ws = join_stand_in(then);
        let info = RelayInfo { address: "127.0.0.1".into(), account: "t".into() };
        let group = GroupCopy { version: 1, members: vec![], removed: vec![], relay: None };
        let deadline = Instant::now() + Duration::from_secs(5);
        let stop = AtomicBool::new(false);
        exchange(&mut ws, deadline, &stop, |ws| join_on(ws, &info, "pw", &Keypair::generate(), &group, deadline, &stop))
    }

    fn say_to(ws: &mut WebSocket<TcpStream>, msg: &RelayMsg) {
        let _ = ws.send(Message::text(encode(msg)));
        let _ = ws.flush();
    }

    #[test]
    fn a_join_says_whether_the_relay_may_have_stored_the_group() {
        // A refusal the relay sends before it stores anything.
        let out = join_through(|ws| say_to(ws, &RelayMsg::Refused { reason: "wrong login".into() }));
        assert_eq!(out, Err(JoinFailed { message: LOGIN_REFUSED.into(), maybe_stored: false }));
        // The group reached the relay, and its answer was lost.
        let out = join_through(|ws| {
            let _ = ws.read();
        });
        assert!(out.as_ref().is_err_and(|f| f.maybe_stored), "{out:?}");
        // The relay could not save: it may have changed the file all the same.
        let out = join_through(|ws| {
            let _ = ws.read();
            say_to(ws, &RelayMsg::Refused { reason: "could not save".into() });
        });
        assert!(out.as_ref().is_err_and(|f| f.maybe_stored), "{out:?}");
        // A reply that is no answer.
        let out = join_through(|ws| {
            let _ = ws.read();
            say_to(ws, &RelayMsg::Reachable);
        });
        assert!(out.as_ref().is_err_and(|f| f.maybe_stored), "{out:?}");
        // Taken.
        let out = join_through(|ws| {
            let _ = ws.read();
            say_to(ws, &RelayMsg::Ok { version: 1 });
            while ws.read().is_ok() {}
        });
        assert_eq!(out, Ok(()));
    }

    #[test]
    fn stop_ends_the_upgrade_at_once() {
        let (port, _l) = silent_server();
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            s2.store(true, Ordering::Relaxed);
        });
        let t = Instant::now();
        let e = open(&format!("127.0.0.1:{port}"), Instant::now() + Duration::from_secs(30), &stop).unwrap_err();
        assert_eq!(e, "stopped");
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    }
}
