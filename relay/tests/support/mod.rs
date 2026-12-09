//! What the end-to-end tests share: a relay on localhost behind a
//! TLS-terminating proxy (standing in for Caddy), a main Maya's server and a
//! device that reaches it through the relay.
#![allow(dead_code)]

use maya_core::config::{NetworkConfig, NetworkRole, PairedAssistant};
use maya_core::model::Card;
use maya_core::net::client::{self, ClientNotify, Executor};
use maya_core::net::group::GroupCopy;
use maya_core::net::identity::Keypair;
use maya_core::net::protocol::CommandKind;
use maya_core::net::relay_link;
use maya_core::net::relay_proto::RelayInfo;
use maya_core::net::server::{self, Notify, ServerHandle};
use maya_core::net::{NetworkStatus, RelayState, RelayStatus};
use maya_relay::accounts::Accounts;
use maya_relay::server::{start_with, Limits, RelayHandle};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConnection;
use serde_json::Value;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const ACCOUNT: &str = "t";
pub const PW: &str = "correct horse battery";

/// The proxy's TLS config. One certificate for the whole test process:
/// `trust_for_tests` takes the first roots it is given.
fn tls() -> Arc<rustls::ServerConfig> {
    static TLS: OnceLock<Arc<rustls::ServerConfig>> = OnceLock::new();
    TLS.get_or_init(|| {
        let ck = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let cert: CertificateDer<'static> = ck.cert.der().clone();
        let key = PrivateKeyDer::try_from(ck.signing_key.serialize_der()).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.clone()).unwrap();
        relay_link::trust_for_tests(roots);
        let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap();
        Arc::new(cfg)
    })
    .clone()
}

/// A TLS-terminating proxy in front of `upstream`; returns its port.
pub fn proxy(upstream: SocketAddr) -> u16 {
    let cfg = tls();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        while let Ok((tcp, _)) = l.accept() {
            let cfg = cfg.clone();
            std::thread::spawn(move || {
                if let Ok(up) = TcpStream::connect(upstream) {
                    pass(tcp, up, cfg);
                }
            });
        }
    });
    port
}

fn pause() {
    std::thread::sleep(Duration::from_millis(1));
}

/// Writes `bytes` whole to a non-blocking socket.
fn write_all(s: &mut TcpStream, mut bytes: &[u8]) -> std::io::Result<()> {
    while !bytes.is_empty() {
        match s.write(bytes) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == ErrorKind::WouldBlock => pause(),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Sends what TLS has queued for the client.
fn flush_tls(conn: &mut ServerConnection, client: &mut TcpStream) -> std::io::Result<()> {
    while conn.wants_write() {
        match conn.write_tls(client) {
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => pause(),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Copies bytes both ways, TLS on the client's side, plain on the relay's,
/// until either side closes.
fn pass(mut client: TcpStream, mut up: TcpStream, cfg: Arc<rustls::ServerConfig>) {
    let _ = client.set_nonblocking(true);
    let _ = up.set_nonblocking(true);
    let _ = client.set_nodelay(true);
    let _ = up.set_nodelay(true);
    let mut conn = ServerConnection::new(cfg).unwrap();
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let mut busy = false;
        match conn.read_tls(&mut client) {
            Ok(0) => break,
            Ok(_) => {
                busy = true;
                if conn.process_new_packets().is_err() {
                    let _ = flush_tls(&mut conn, &mut client);
                    break;
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(_) => break,
        }
        loop {
            match conn.reader().read(&mut buf) {
                Ok(0) => return,
                Ok(n) => {
                    busy = true;
                    if write_all(&mut up, &buf[..n]).is_err() {
                        return;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return,
            }
        }
        match up.read(&mut buf) {
            Ok(0) => {
                conn.send_close_notify();
                let _ = flush_tls(&mut conn, &mut client);
                break;
            }
            Ok(n) => {
                busy = true;
                let mut rest = &buf[..n];
                while !rest.is_empty() {
                    match conn.writer().write(rest) {
                        Ok(k) => rest = &rest[k..],
                        Err(_) => return,
                    }
                    if flush_tls(&mut conn, &mut client).is_err() {
                        return;
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(_) => break,
        }
        if flush_tls(&mut conn, &mut client).is_err() {
            break;
        }
        if !busy {
            pause();
        }
    }
    let _ = client.shutdown(std::net::Shutdown::Both);
    let _ = up.shutdown(std::net::Shutdown::Both);
}

/// A relay with the account `ACCOUNT` (password `PW`, no group), behind
/// the TLS proxy.
pub struct TestRelay {
    pub handle: RelayHandle,
    pub info: RelayInfo,
    pub path: PathBuf,
    _dir: tempfile::TempDir,
}

impl TestRelay {
    /// The accounts as the relay last saved them.
    pub fn stored(&self) -> Accounts {
        Accounts::load(&self.path).unwrap()
    }

    /// Whether the relay's copy of the group holds `key` as a live member.
    pub fn has_member(&self, key: &str) -> bool {
        self.stored().is_member(ACCOUNT, key)
    }

    /// Whether a control socket holds `key`.
    pub fn reachable(&self, key: &str) -> bool {
        self.handle.reachable(ACCOUNT, key)
    }
}

pub fn relay(limits: Limits) -> TestRelay {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    let mut a = Accounts::load(&path).unwrap();
    a.add(ACCOUNT, PW).unwrap();
    a.save().unwrap();
    let handle = start_with("127.0.0.1:0".parse().unwrap(), a, limits).unwrap();
    let port = proxy(handle.addr);
    TestRelay { handle, info: RelayInfo { address: format!("localhost:{port}"), account: ACCOUNT.into() }, path, _dir: dir }
}

pub fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < end, "timed out waiting until {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `kp`'s entry in a group, named `name`, added at generation 1.
pub fn member(kp: &Keypair, name: &str) -> PairedAssistant {
    PairedAssistant { id: format!("id-{name}"), name: name.into(), hostname: name.into(), platform: "macos".into(), key: kp.public_b64(), address: String::new(), last_seen: None, mirror: false, generation: 1 }
}

/// A main's config named `name` whose group holds `members` (itself left out).
pub fn main_config(name: &str, members: Vec<PairedAssistant>, version: u64, relay: Option<RelayInfo>) -> NetworkConfig {
    NetworkConfig { role: NetworkRole::Main, name: name.into(), assistants: members, group_version: version, relay, ..Default::default() }
}

/// What a main's server told the app.
#[derive(Default)]
pub struct MainNotes {
    pub relay: Mutex<Vec<RelayStatus>>,
    pub saved: Mutex<Option<GroupCopy>>,
    /// The relays that took this main's hand-over (Make main).
    pub handed_over: Mutex<Vec<RelayInfo>>,
}

impl MainNotes {
    pub fn states(&self) -> Vec<RelayState> {
        self.relay.lock().unwrap().iter().map(|s| s.state).collect()
    }
}

impl Notify for MainNotes {
    fn board_changed(&self) {}
    fn board_seeded(&self, _: &[Card]) {}
    fn status_changed(&self, _: NetworkStatus) {}
    fn paired(&self, _: &PairedAssistant, group: &GroupCopy) -> Result<(), String> {
        *self.saved.lock().unwrap() = Some(group.clone());
        Ok(())
    }
    fn paired_list_changed(&self, group: &GroupCopy) -> Result<(), String> {
        *self.saved.lock().unwrap() = Some(group.clone());
        Ok(())
    }
    fn relay_status(&self, status: RelayStatus) {
        self.relay.lock().unwrap().push(status);
    }
    fn relay_handed_over(&self, info: &RelayInfo) {
        self.handed_over.lock().unwrap().push(info.clone());
    }
}

pub struct Main {
    pub handle: ServerHandle,
    pub key: Keypair,
    pub notes: Arc<MainNotes>,
}

impl Drop for Main {
    fn drop(&mut self) {
        self.handle.stop();
    }
}

pub fn start_main(config: NetworkConfig, key: Keypair) -> Main {
    let notes = Arc::new(MainNotes::default());
    let handle = server::start_with(notes.clone(), Arc::new(Mutex::new(config)), 0, Arc::new(key.clone())).unwrap();
    Main { handle, key, notes }
}

/// A port nothing listens on.
pub fn closed_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// A device paired with the main `main`: its LAN address goes nowhere, so
/// only the relay reaches the main.
pub fn device_config(main: &Keypair, relay: &RelayInfo) -> NetworkConfig {
    NetworkConfig { role: NetworkRole::Assistant, name: "phone".into(), main_host: "127.0.0.1".into(), main_port: closed_port(), main_key: main.public_b64(), group_version: 1, relay: Some(relay.clone()), ..Default::default() }
}

pub struct NoWork;

impl Executor for NoWork {
    fn execute(&self, _: CommandKind) -> Result<Option<Value>, String> {
        Ok(None)
    }
    fn board(&self) -> (Vec<Card>, Vec<String>) {
        (vec![], vec![])
    }
}

/// What a device's client told the app.
#[derive(Default)]
pub struct DeviceNotes {
    pub connected: Mutex<Vec<String>>,
    /// What `via_relay` said before each `connected`.
    pub via: Mutex<Vec<bool>>,
    pub errors: Mutex<Vec<String>>,
}

impl ClientNotify for DeviceNotes {
    fn paired(&self, _: &str) {}
    fn via_relay(&self, yes: bool) {
        self.via.lock().unwrap().push(yes);
    }
    fn connected(&self, main_name: &str) {
        self.connected.lock().unwrap().push(main_name.into());
    }
    fn disconnected(&self, error: &str) {
        self.errors.lock().unwrap().push(error.into());
    }
    fn removed(&self) {}
}

/// A device's connection through the relay, running on a thread.
pub struct Device {
    pub notes: Arc<DeviceNotes>,
    stop: Arc<AtomicBool>,
    run: Option<JoinHandle<Result<(), String>>>,
}

impl Device {
    /// The main's name once welcomed.
    pub fn welcomed_by(&self) -> String {
        wait_until("the device is welcomed", || !self.notes.connected.lock().unwrap().is_empty());
        self.notes.connected.lock().unwrap()[0].clone()
    }

    /// How the connection ended, once it does.
    pub fn ended(mut self) -> Result<(), String> {
        self.run.take().unwrap().join().unwrap()
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(run) = self.run.take() {
            let _ = run.join();
        }
    }
}

/// Opens a socket to `main_key` through the relay.
pub fn through_relay(info: &RelayInfo, me: &Keypair, main_key: &str) -> Result<tungstenite::WebSocket<maya_core::net::Stream>, String> {
    relay_link::connect_to(info, me, main_key, 1, Instant::now() + Duration::from_secs(20), &AtomicBool::new(false))
}

/// The device `me` connects to `main` through the relay and runs the
/// protocol over that socket.
pub fn device(info: &RelayInfo, me: &Keypair, main: &Keypair) -> Result<Device, String> {
    let ws = through_relay(info, me, &main.public_b64())?;
    let config = device_config(main, info);
    let notes = Arc::new(DeviceNotes::default());
    let stop = Arc::new(AtomicBool::new(false));
    let (n, s, k) = (notes.clone(), stop.clone(), me.clone());
    let run = std::thread::spawn(move || client::run_once_over(ws, &config, &k, Arc::new(NoWork), n, &s));
    Ok(Device { notes, stop, run: Some(run) })
}

/// A device that dials like the app: `client::run_once` with `config`
/// (the LAN first, then the relay), as `me`.
pub fn dial(me: &Keypair, config: NetworkConfig) -> Device {
    let notes = Arc::new(DeviceNotes::default());
    let stop = Arc::new(AtomicBool::new(false));
    let (n, s, k) = (notes.clone(), stop.clone(), me.clone());
    let run = std::thread::spawn(move || client::run_once(&config, &k, Arc::new(NoWork), n, &s, None));
    Device { notes, stop, run: Some(run) }
}

/// The relay's account holds a group with `members` (the joiner is added),
/// uploaded by `joiner` with the password.
pub fn join(r: &TestRelay, joiner: &Keypair, members: Vec<PairedAssistant>, version: u64) {
    let copy = GroupCopy { version, members, removed: vec![], relay: None };
    relay_link::join(&r.info, PW, joiner, &copy).unwrap();
}
