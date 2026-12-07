//! Maya's link to a relay: the TLS WebSocket (this part), and the relay
//! client built on it.
use super::protocol::PRE_AUTH_FRAME;
use super::relay_proto::relay_url;
use super::{tcp_of, Stream};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Connector, HandshakeError, WebSocket};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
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
    let addrs = with_port(address).to_socket_addrs().map_err(|_| unreachable())?;
    let mut tcp = None;
    for a in addrs {
        if stop.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        if let Ok(s) = TcpStream::connect_timeout(&a, CONNECT_TIMEOUT) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;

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

    /// A server that takes the TCP connection and never says a word.
    fn silent_server() -> (u16, TcpListener) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        (l.local_addr().unwrap().port(), l)
    }

    #[test]
    fn a_relay_that_never_answers_ends_at_the_deadline() {
        let (port, _l) = silent_server();
        let t = Instant::now();
        let e = open(&format!("localhost:{port}"), Instant::now() + Duration::from_millis(500), &AtomicBool::new(false)).unwrap_err();
        assert!(e.contains("did not answer"), "{e}");
        assert!(t.elapsed() < Duration::from_millis(1500), "{:?}", t.elapsed());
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
        let e = open(&format!("localhost:{port}"), Instant::now() + Duration::from_secs(30), &stop).unwrap_err();
        assert_eq!(e, "stopped");
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    }
}
