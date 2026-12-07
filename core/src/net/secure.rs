//! The secure channel between two Mayas (protocol 2). Pairing is SPAKE2
//! over the six-digit code, then a Noise `XXpsk3` handshake keyed by it;
//! every later connection is a Noise `IK` handshake against the main's
//! pinned key. After either, each WebSocket binary frame holds one or more
//! Noise transport messages, `[u16 length][message]`, and each message's
//! plaintext starts with a flag saying whether more follow in its frame. So
//! every byte is encrypted and authenticated, and a changed, replayed,
//! reordered, injected, merged or cut frame fails to open.

use super::identity::{Keypair, KEY_LEN};
use super::protocol::MAX_FRAME;
use snow::{Builder, HandshakeState, TransportState};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::io::{Read, Write};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

const PAIR_PATTERN: &str = "Noise_XXpsk3_25519_ChaChaPoly_SHA256";
const CONNECT_PATTERN: &str = "Noise_IK_25519_ChaChaPoly_SHA256";
const PROLOGUE: &[u8] = b"maya protocol 2";
/// Noise's limit on one message, its 16-byte tag included.
const NOISE_MAX: usize = 65_535;
const TAG: usize = 16;
/// The most frame data one Noise message carries, past its flag byte.
const CHUNK: usize = NOISE_MAX - TAG - 1;
/// The first byte of every Noise message's plaintext: more messages follow
/// in this frame, or this is the frame's last.
const MORE: u8 = 0x01;
const LAST: u8 = 0x00;

/// The joining Maya's first frame starts with one of these.
pub const MODE_PAIR: u8 = 1;
pub const MODE_CONNECT: u8 = 2;
/// Every frame the main sends during the handshake starts with one of these.
pub const KIND_MESSAGE: u8 = 0x00;
/// A plain refusal, its reason as UTF-8 after it. Never authenticated, so
/// it only ever becomes an error message.
pub const KIND_REFUSAL: u8 = 0xFF;
pub const WRONG_CODE_REASON: &str = "wrong or expired pairing code";
pub const UNKNOWN_KEY_REASON: &str = "unknown key";
/// The main's last word in a pairing, sealed: it proves the main knows the code.
const PAIRED: &str = "paired";
pub const FORGED: &str = "A frame failed authentication; connection closed.";
const SPAKE_LEN: usize = 33;
const JOINER: &[u8] = b"maya-join";
const MAIN: &[u8] = b"maya-main";

#[derive(Debug, Clone, PartialEq)]
pub enum ChannelError {
    /// A frame did not open: changed, replayed, reordered, injected or garbled.
    Forged,
    Io(String),
}

impl std::fmt::Display for ChannelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChannelError::Forged => f.write_str(FORGED),
            ChannelError::Io(e) => f.write_str(e),
        }
    }
}

/// What one read of a `Channel` gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Got {
    Text(String),
    /// A WebSocket ping or pong: unauthenticated, so never proof the peer is alive.
    Control,
    /// The read timed out (the connection loop's tick).
    Idle,
    Closed,
}

/// Why a handshake did not complete.
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    /// The other side spoke plain text first: a protocol 1 Maya.
    OldPeer,
    /// The main refused, in plain text, with this reason.
    Refused(String),
    /// A handshake message did not decrypt: a wrong code, a changed key, tampering.
    Crypto,
    /// Timed out, closed, stopped or an I/O error.
    Io(String),
    /// A frame of no known shape.
    Malformed,
}

/// What the main learned from a handshake.
#[derive(Debug, Clone, PartialEq)]
pub struct Accepted {
    /// The other Maya's public key.
    pub key: [u8; KEY_LEN],
    /// It paired (with the code) rather than connected (with its key).
    pub paired: bool,
}

/// How often a WebSocket upgrade still waiting on its peer looks again.
pub(crate) const HANDSHAKE_POLL: Duration = Duration::from_millis(10);

pub(crate) fn is_timeout(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

/// `plain` as one frame: Noise messages of at most `CHUNK` bytes of
/// plaintext each, each flagged `MORE` or `LAST` and each after its length.
/// Empty plaintext is one message holding only `LAST`.
pub fn seal_frame(noise: &mut TransportState, plain: &[u8]) -> Result<Vec<u8>, String> {
    let chunks: Vec<&[u8]> = if plain.is_empty() { vec![&[][..]] } else { plain.chunks(CHUNK).collect() };
    let last = chunks.len() - 1;
    let mut out = Vec::with_capacity(plain.len() + chunks.len() * (TAG + 3));
    let mut buf = vec![0u8; NOISE_MAX];
    for (i, chunk) in chunks.into_iter().enumerate() {
        let mut body = vec![if i == last { LAST } else { MORE }];
        body.extend_from_slice(chunk);
        let n = noise.write_message(&body, &mut buf).map_err(|e| format!("could not encrypt: {e}"))?;
        out.extend_from_slice(&(n as u16).to_be_bytes());
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

/// The text a frame holds; anything that does not open is `Forged`. The
/// frame must end exactly at its `LAST` message.
pub fn open_frame(noise: &mut TransportState, frame: &[u8]) -> Result<String, ChannelError> {
    if frame.is_empty() {
        return Err(ChannelError::Forged);
    }
    let mut plain = Vec::new();
    let mut buf = vec![0u8; NOISE_MAX];
    let mut rest = frame;
    loop {
        let len = rest.get(..2).ok_or(ChannelError::Forged)?;
        let n = u16::from_be_bytes([len[0], len[1]]) as usize;
        let body = rest.get(2..2 + n).ok_or(ChannelError::Forged)?;
        rest = &rest[2 + n..];
        let k = noise.read_message(body, &mut buf).map_err(|_| ChannelError::Forged)?;
        let (flag, data) = buf[..k].split_first().ok_or(ChannelError::Forged)?;
        plain.extend_from_slice(data);
        if plain.len() > MAX_FRAME {
            return Err(ChannelError::Io(format!("frame too large ({} bytes)", plain.len())));
        }
        match *flag {
            LAST if rest.is_empty() => return String::from_utf8(plain).map_err(|_| ChannelError::Forged),
            MORE if !rest.is_empty() => {}
            _ => return Err(ChannelError::Forged),
        }
    }
}

/// A WebSocket after its handshake: JSON text in, JSON text out, sealed.
pub struct Channel<S> {
    pub ws: WebSocket<S>,
    noise: TransportState,
    /// A read failed: nothing after it is trusted, nor sent.
    dead: bool,
}

impl<S: Read + Write> Channel<S> {
    pub fn new(ws: WebSocket<S>, noise: TransportState) -> Channel<S> {
        Channel { ws, noise, dead: false }
    }

    pub fn send(&mut self, text: &str) -> Result<(), String> {
        let frame = self.seal(text)?;
        self.ws.send(Message::binary(frame)).map_err(|e| e.to_string())
    }

    /// Queues a frame without flushing; `flush` sends what is queued.
    pub fn write(&mut self, text: &str) -> Result<(), String> {
        let frame = self.seal(text)?;
        self.ws.write(Message::binary(frame)).map_err(|e| e.to_string())
    }

    fn seal(&mut self, text: &str) -> Result<Vec<u8>, String> {
        if self.dead {
            return Err(FORGED.into());
        }
        seal_frame(&mut self.noise, text.as_bytes())
    }

    pub fn flush(&mut self) -> Result<(), String> {
        self.ws.flush().map_err(|e| e.to_string())
    }

    /// One read. A text frame after the handshake is never genuine. After
    /// a failed read the channel is dead: every read is `Forged`, since a
    /// genuine frame after a forged one would still open.
    pub fn read(&mut self) -> Result<Got, ChannelError> {
        if self.dead {
            return Err(ChannelError::Forged);
        }
        let got = match self.ws.read() {
            Ok(Message::Binary(b)) => open_frame(&mut self.noise, &b).map(Got::Text),
            Ok(Message::Text(_)) => Err(ChannelError::Forged),
            Ok(Message::Close(_)) => Ok(Got::Closed),
            Ok(_) => Ok(Got::Control),
            Err(e) if is_timeout(&e) => Ok(Got::Idle),
            Err(e) => Err(ChannelError::Io(e.to_string())),
        };
        self.dead = got.is_err();
        got
    }
}

fn builder<'a>(pattern: &str, me: &'a Keypair) -> Result<Builder<'a>, Fail> {
    let params = pattern.parse().map_err(|_| Fail::Malformed)?;
    Builder::new(params).local_private_key(me.private()).and_then(|b| b.prologue(PROLOGUE)).map_err(|_| Fail::Malformed)
}

fn send_frame<S: Read + Write>(ws: &mut WebSocket<S>, bytes: Vec<u8>) -> Result<(), Fail> {
    ws.send(Message::binary(bytes)).map_err(|e| Fail::Io(e.to_string()))
}

/// The main's handshake message: `KIND_MESSAGE` then `body`.
fn send_message<S: Read + Write>(ws: &mut WebSocket<S>, body: &[u8]) -> Result<(), Fail> {
    let mut frame = vec![KIND_MESSAGE];
    frame.extend_from_slice(body);
    send_frame(ws, frame)
}

/// The main's plain refusal, during the handshake only.
pub fn refuse<S: Read + Write>(ws: &mut WebSocket<S>, reason: &str) {
    let mut frame = vec![KIND_REFUSAL];
    frame.extend_from_slice(reason.as_bytes());
    let _ = send_frame(ws, frame);
}

/// The next binary frame by `deadline`; a text frame is a protocol 1 peer.
fn read_frame<S: Read + Write>(ws: &mut WebSocket<S>, deadline: Instant, stopped: &dyn Fn() -> bool) -> Result<Vec<u8>, Fail> {
    read_frame_or(ws, deadline, stopped, |_| Fail::OldPeer)
}

/// The next binary frame by `deadline`; a text frame ends it with `text`'s failure.
fn read_frame_or<S: Read + Write>(ws: &mut WebSocket<S>, deadline: Instant, stopped: &dyn Fn() -> bool, text: fn(String) -> Fail) -> Result<Vec<u8>, Fail> {
    loop {
        if stopped() {
            return Err(Fail::Io("stopped".into()));
        }
        // Checked on every frame, not only on a quiet read, so pings cannot hold it open.
        if Instant::now() > deadline {
            return Err(Fail::Io("timed out".into()));
        }
        match ws.read() {
            Ok(Message::Binary(b)) => return Ok(b.to_vec()),
            Ok(Message::Text(t)) => return Err(text(t.to_string())),
            Ok(Message::Close(_)) => return Err(Fail::Io("closed".into())),
            Ok(_) => {}
            Err(e) if is_timeout(&e) => {}
            Err(e) => return Err(Fail::Io(e.to_string())),
        }
    }
}

/// The main's next handshake frame: its message, or its refusal as `Refused`.
fn from_main<S: Read + Write>(ws: &mut WebSocket<S>, deadline: Instant, stopped: &dyn Fn() -> bool) -> Result<Vec<u8>, Fail> {
    let frame = read_frame(ws, deadline, stopped)?;
    match frame.split_first() {
        Some((&KIND_MESSAGE, body)) => Ok(body.to_vec()),
        Some((&KIND_REFUSAL, reason)) => Err(Fail::Refused(String::from_utf8_lossy(reason).chars().filter(|c| !c.is_control()).take(80).collect())),
        _ => Err(Fail::Malformed),
    }
}

/// `hs`'s next message, empty payload.
fn message(hs: &mut HandshakeState) -> Result<Vec<u8>, Fail> {
    let mut buf = vec![0u8; NOISE_MAX];
    let n = hs.write_message(&[], &mut buf).map_err(|_| Fail::Crypto)?;
    buf.truncate(n);
    Ok(buf)
}

fn absorb(hs: &mut HandshakeState, msg: &[u8]) -> Result<(), Fail> {
    let mut buf = vec![0u8; NOISE_MAX];
    hs.read_message(msg, &mut buf).map(|_| ()).map_err(|_| Fail::Crypto)
}

/// The transport and the other side's static key, once the handshake is done.
fn finish(hs: HandshakeState) -> Result<(TransportState, [u8; KEY_LEN]), Fail> {
    let key: [u8; KEY_LEN] = hs.get_remote_static().and_then(|k| k.try_into().ok()).ok_or(Fail::Malformed)?;
    let t = hs.into_transport_mode().map_err(|_| Fail::Crypto)?;
    Ok((t, key))
}

fn spake_key(spake: Spake2<Ed25519Group>, theirs: &[u8]) -> Result<[u8; 32], Fail> {
    let key = spake.finish(theirs).map_err(|_| Fail::Crypto)?;
    key.try_into().map_err(|_| Fail::Crypto)
}

fn password(code: &str) -> Password {
    Password::new(code.trim().as_bytes())
}

/// The joining Maya's pairing: SPAKE2 over `code`, then `XXpsk3` keyed by
/// it, then the main's sealed `paired`, which only a main that knew the code
/// can send. Returns the transport and the main's public key once the main
/// has proved it knows the code.
pub fn pair<S: Read + Write>(ws: &mut WebSocket<S>, me: &Keypair, code: &str, deadline: Instant, stopped: &dyn Fn() -> bool) -> Result<(TransportState, [u8; KEY_LEN]), Fail> {
    let (spake, ours) = Spake2::<Ed25519Group>::start_a(&password(code), &Identity::new(JOINER), &Identity::new(MAIN));
    let mut first = vec![MODE_PAIR];
    first.extend_from_slice(&ours);
    send_frame(ws, first)?;
    let psk = spake_key(spake, &from_main(ws, deadline, stopped)?)?;
    let mut hs = builder(PAIR_PATTERN, me)?.psk(3, &psk).and_then(|b| b.build_initiator()).map_err(|_| Fail::Malformed)?;
    send_frame(ws, message(&mut hs)?)?;
    absorb(&mut hs, &from_main(ws, deadline, stopped)?)?;
    send_frame(ws, message(&mut hs)?)?;
    // The main checks the code with that last message and says so, sealed.
    let confirm = from_main(ws, deadline, stopped)?;
    let (mut t, key) = finish(hs)?;
    if open_frame(&mut t, &confirm).map_err(|_| Fail::Crypto)? != PAIRED {
        return Err(Fail::Crypto);
    }
    Ok((t, key))
}

/// An assistant's connection: `IK` against the main's pinned key.
pub fn connect<S: Read + Write>(ws: &mut WebSocket<S>, me: &Keypair, main: &[u8; KEY_LEN], deadline: Instant, stopped: &dyn Fn() -> bool) -> Result<TransportState, Fail> {
    let mut hs = builder(CONNECT_PATTERN, me)?.remote_public_key(main).and_then(|b| b.build_initiator()).map_err(|_| Fail::Malformed)?;
    let mut first = vec![MODE_CONNECT];
    first.extend_from_slice(&message(&mut hs)?);
    send_frame(ws, first)?;
    absorb(&mut hs, &from_main(ws, deadline, stopped)?)?;
    finish(hs).map(|(t, _)| t)
}

/// The main's side of either handshake. `code` gives the open pairing code
/// (or why there is none) and is called only for a pairing, before SPAKE2.
pub fn accept<S: Read + Write>(ws: &mut WebSocket<S>, me: &Keypair, deadline: Instant, stopped: &dyn Fn() -> bool, code: &mut dyn FnMut() -> Result<String, String>) -> Result<(TransportState, Accepted), Fail> {
    let first = read_frame(ws, deadline, stopped)?;
    match first.split_first() {
        Some((&MODE_PAIR, theirs)) if theirs.len() == SPAKE_LEN => {
            let code = match code() {
                Ok(c) => c,
                Err(reason) => {
                    refuse(ws, &reason);
                    return Err(Fail::Refused(reason));
                }
            };
            let (spake, ours) = Spake2::<Ed25519Group>::start_b(&password(&code), &Identity::new(JOINER), &Identity::new(MAIN));
            send_message(ws, &ours)?;
            let psk = spake_key(spake, theirs)?;
            let mut hs = builder(PAIR_PATTERN, me)?.psk(3, &psk).and_then(|b| b.build_responder()).map_err(|_| Fail::Malformed)?;
            absorb(&mut hs, &read_frame(ws, deadline, stopped)?)?;
            send_message(ws, &message(&mut hs)?)?;
            // Only here does the joiner prove it knows the code (`psk3`).
            if let Err(f) = read_frame(ws, deadline, stopped).and_then(|m| absorb(&mut hs, &m)) {
                if f == Fail::Crypto {
                    refuse(ws, WRONG_CODE_REASON);
                }
                return Err(f);
            }
            let (mut t, key) = finish(hs)?;
            // Sealed, so the joiner knows this main holds the code too.
            let mut frame = vec![KIND_MESSAGE];
            frame.extend(seal_frame(&mut t, PAIRED.as_bytes()).map_err(Fail::Io)?);
            send_frame(ws, frame)?;
            Ok((t, Accepted { key, paired: true }))
        }
        Some((&MODE_CONNECT, msg)) => {
            let mut hs = builder(CONNECT_PATTERN, me)?.build_responder().map_err(|_| Fail::Malformed)?;
            if absorb(&mut hs, msg).is_err() {
                // Sealed to another key: the assistant pinned someone else.
                refuse(ws, UNKNOWN_KEY_REASON);
                return Err(Fail::Crypto);
            }
            send_message(ws, &message(&mut hs)?)?;
            let (t, key) = finish(hs)?;
            Ok((t, Accepted { key, paired: false }))
        }
        _ => Err(Fail::Malformed),
    }
}

/// The Noise pattern of a Maya's proof of its key to a relay: `XN`, so the
/// Maya's static key travels sealed and the relay needs none of its own.
const PROOF_PATTERN: &str = "Noise_XN_25519_ChaChaPoly_SHA256";
/// What the proof's prologue starts with; the account name follows, so a
/// proof made for one account does not hold for another.
const PROOF_PROLOGUE: &[u8] = b"maya relay 1\n";

fn proof_prologue(account: &str) -> Vec<u8> {
    let mut p = PROOF_PROLOGUE.to_vec();
    p.extend_from_slice(account.as_bytes());
    p
}

/// A Maya's proof to a relay that it holds the private half of `me`, for
/// `account`: three `XN` messages, each one binary frame. A text frame
/// meanwhile is the relay's refusal: `Refused` with the frame's raw text,
/// for the caller to decode.
pub fn prove_key<S: Read + Write>(ws: &mut WebSocket<S>, me: &Keypair, account: &str, deadline: Instant, stopped: &dyn Fn() -> bool) -> Result<(), Fail> {
    let params = PROOF_PATTERN.parse().map_err(|_| Fail::Malformed)?;
    let prologue = proof_prologue(account);
    let mut hs = Builder::new(params)
        .local_private_key(me.private())
        .and_then(|b| b.prologue(&prologue))
        .and_then(|b| b.build_initiator())
        .map_err(|_| Fail::Malformed)?;
    send_frame(ws, message(&mut hs)?)?;
    absorb(&mut hs, &read_frame_or(ws, deadline, stopped, Fail::Refused)?)?;
    send_frame(ws, message(&mut hs)?)
}

/// The relay's side of `prove_key`: the key the Maya proved to hold, for
/// `account`. The relay has no static key, so the responder is built
/// without one and `XN` needs none.
pub fn check_key<S: Read + Write>(ws: &mut WebSocket<S>, account: &str, deadline: Instant, stopped: &dyn Fn() -> bool) -> Result<[u8; KEY_LEN], Fail> {
    let params = PROOF_PATTERN.parse().map_err(|_| Fail::Malformed)?;
    let prologue = proof_prologue(account);
    let mut hs = Builder::new(params).prologue(&prologue).and_then(|b| b.build_responder()).map_err(|_| Fail::Malformed)?;
    absorb(&mut hs, &read_frame(ws, deadline, stopped)?)?;
    send_frame(ws, message(&mut hs)?)?;
    absorb(&mut hs, &read_frame(ws, deadline, stopped)?)?;
    finish(hs).map(|(_, key)| key)
}

#[cfg(test)]
pub(crate) fn transport_pair() -> (TransportState, TransportState) {
    let (a, m) = (Keypair::generate(), Keypair::generate());
    let mut i = builder(CONNECT_PATTERN, &a).unwrap().remote_public_key(&m.public).unwrap().build_initiator().unwrap();
    let mut r = builder(CONNECT_PATTERN, &m).unwrap().build_responder().unwrap();
    absorb(&mut r, &message(&mut i).unwrap()).unwrap();
    absorb(&mut i, &message(&mut r).unwrap()).unwrap();
    (i.into_transport_mode().unwrap(), r.into_transport_mode().unwrap())
}

#[cfg(test)]
mod frame_tests {
    use super::*;

    #[test]
    fn a_frame_round_trips_small_empty_and_twenty_megabytes() {
        let (mut a, mut b) = transport_pair();
        for text in [String::new(), "hello".to_string(), "x".repeat(20 * 1024 * 1024)] {
            let frame = seal_frame(&mut a, text.as_bytes()).unwrap();
            assert_eq!(open_frame(&mut b, &frame).unwrap(), text);
        }
    }

    #[test]
    fn a_changed_byte_a_replay_and_a_reorder_are_forged() {
        let (mut a, mut b) = transport_pair();
        let mut flipped = seal_frame(&mut a, b"one").unwrap();
        *flipped.last_mut().unwrap() ^= 1;
        assert_eq!(open_frame(&mut b, &flipped), Err(ChannelError::Forged));

        let (mut a, mut b) = transport_pair();
        let first = seal_frame(&mut a, b"one").unwrap();
        assert_eq!(open_frame(&mut b, &first).unwrap(), "one");
        assert_eq!(open_frame(&mut b, &first), Err(ChannelError::Forged), "a replay");

        let (mut a, mut b) = transport_pair();
        let _first = seal_frame(&mut a, b"one").unwrap();
        let second = seal_frame(&mut a, b"two").unwrap();
        assert_eq!(open_frame(&mut b, &second), Err(ChannelError::Forged), "out of order");
    }

    #[test]
    fn garbled_frames_are_forged_not_panics() {
        let (mut a, mut b) = transport_pair();
        assert_eq!(open_frame(&mut b, &[]), Err(ChannelError::Forged), "empty");
        assert_eq!(open_frame(&mut b, &[0x00]), Err(ChannelError::Forged), "half a length");
        assert_eq!(open_frame(&mut b, &[0xFF, 0xFF, 1, 2, 3]), Err(ChannelError::Forged), "a length past the end");
        let bad_utf8 = seal_frame(&mut a, &[0xC3, 0x28]).unwrap();
        assert_eq!(open_frame(&mut b, &bad_utf8), Err(ChannelError::Forged), "not UTF-8");
    }

    #[test]
    fn a_large_frame_is_split_into_noise_sized_messages() {
        let (mut a, _) = transport_pair();
        let frame = seal_frame(&mut a, &vec![b'x'; CHUNK * 2 + 10]).unwrap();
        let first = u16::from_be_bytes([frame[0], frame[1]]) as usize;
        assert_eq!(first, NOISE_MAX, "a full chunk, its flag byte and its tag");
        assert_eq!(frame.len(), 3 * 2 + (CHUNK * 2 + 10) + 3 * (TAG + 1), "a length, a flag and a tag per message");
    }

    #[test]
    fn merged_frames_are_forged() {
        let (mut a, mut b) = transport_pair();
        let mut merged = seal_frame(&mut a, b"one").unwrap();
        merged.extend(seal_frame(&mut a, b"two").unwrap());
        assert_eq!(open_frame(&mut b, &merged), Err(ChannelError::Forged));
    }

    #[test]
    fn a_frame_cut_at_a_chunk_boundary_is_forged() {
        let (mut a, mut b) = transport_pair();
        let frame = seal_frame(&mut a, &vec![b'x'; CHUNK + 10]).unwrap();
        let first = 2 + u16::from_be_bytes([frame[0], frame[1]]) as usize;
        assert_eq!(open_frame(&mut b, &frame[..first]), Err(ChannelError::Forged));
    }
}

#[cfg(test)]
mod handshake_tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    type Ws = WebSocket<TcpStream>;

    /// A WebSocket pair over loopback: (joiner side, main side).
    fn ws_pair() -> (Ws, Ws) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let joiner = std::thread::spawn(move || {
            let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
            tungstenite::client::client(format!("ws://127.0.0.1:{port}/"), stream).unwrap().0
        });
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let main = tungstenite::accept(stream).unwrap();
        (joiner.join().unwrap(), main)
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    type MainOut = (Ws, Result<(TransportState, Accepted), Fail>);

    /// The main's side on a thread, with `code` as the open code or the refusal.
    fn main_side(mut ws: Ws, me: Keypair, code: Result<String, String>) -> std::thread::JoinHandle<MainOut> {
        std::thread::spawn(move || {
            let mut code = Some(code);
            let out = accept(&mut ws, &me, soon(), &|| false, &mut || code.take().expect("asked once"));
            (ws, out)
        })
    }

    fn read_text<S: Read + Write>(c: &mut Channel<S>) -> String {
        let end = soon();
        loop {
            match c.read().unwrap() {
                Got::Text(t) => return t,
                _ if Instant::now() > end => panic!("nothing within 5 s"),
                _ => {}
            }
        }
    }

    #[test]
    fn the_same_code_pairs_and_both_learn_each_others_key() {
        let (mut j, m) = ws_pair();
        let (joiner, main) = (Keypair::generate(), Keypair::generate());
        let t = main_side(m, main.clone(), Ok("123456".into()));
        let (jt, main_key) = pair(&mut j, &joiner, " 123456 ", soon(), &|| false).unwrap();
        let (m, out) = t.join().unwrap();
        let (mt, accepted) = out.unwrap();
        assert_eq!(main_key, main.public);
        assert_eq!(accepted, Accepted { key: joiner.public, paired: true });
        let (mut jc, mut mc) = (Channel::new(j, jt), Channel::new(m, mt));
        jc.send("hello").unwrap();
        assert_eq!(read_text(&mut mc), "hello");
        mc.send("welcome").unwrap();
        assert_eq!(read_text(&mut jc), "welcome");
    }

    #[test]
    fn a_wrong_code_fails_on_the_main_and_the_joiner_hears_why() {
        let (mut j, m) = ws_pair();
        let t = main_side(m, Keypair::generate(), Ok("654321".into()));
        assert_eq!(pair(&mut j, &Keypair::generate(), "123456", soon(), &|| false).unwrap_err(), Fail::Refused(WRONG_CODE_REASON.into()));
        assert_eq!(t.join().unwrap().1.unwrap_err(), Fail::Crypto);
    }

    #[test]
    fn no_open_code_is_refused_before_any_spake() {
        let (mut j, m) = ws_pair();
        let t = main_side(m, Keypair::generate(), Err(WRONG_CODE_REASON.into()));
        assert_eq!(pair(&mut j, &Keypair::generate(), "123456", soon(), &|| false).unwrap_err(), Fail::Refused(WRONG_CODE_REASON.into()));
        assert_eq!(t.join().unwrap().1.unwrap_err(), Fail::Refused(WRONG_CODE_REASON.into()));
    }

    #[test]
    fn connecting_with_the_pinned_key_works_and_the_main_learns_who() {
        let (mut j, m) = ws_pair();
        let (assistant, main) = (Keypair::generate(), Keypair::generate());
        let t = main_side(m, main.clone(), Err("not pairing".into()));
        let jt = connect(&mut j, &assistant, &main.public, soon(), &|| false).unwrap();
        let (m, out) = t.join().unwrap();
        let (mt, accepted) = out.unwrap();
        assert_eq!(accepted, Accepted { key: assistant.public, paired: false });
        let (mut jc, mut mc) = (Channel::new(j, jt), Channel::new(m, mt));
        jc.send("hello").unwrap();
        assert_eq!(read_text(&mut mc), "hello");
    }

    #[test]
    fn a_main_without_the_pinned_key_refuses_by_name() {
        let (mut j, m) = ws_pair();
        let t = main_side(m, Keypair::generate(), Err("not pairing".into()));
        let pinned = Keypair::generate().public;
        assert_eq!(connect(&mut j, &Keypair::generate(), &pinned, soon(), &|| false).unwrap_err(), Fail::Refused(UNKNOWN_KEY_REASON.into()));
        assert_eq!(t.join().unwrap().1.unwrap_err(), Fail::Crypto);
    }

    #[test]
    fn a_text_frame_first_is_an_old_peer_both_ways() {
        let (mut j, mut m) = ws_pair();
        j.send(Message::text(r#"{"type":"hello","protocol":1}"#)).unwrap();
        assert_eq!(accept(&mut m, &Keypair::generate(), soon(), &|| false, &mut || panic!("no code for an old peer")).unwrap_err(), Fail::OldPeer);
        let (mut j, mut m) = ws_pair();
        let t = std::thread::spawn(move || {
            let end = soon();
            while Instant::now() < end && !matches!(m.read(), Ok(Message::Binary(_))) {}
            m.send(Message::text(r#"{"type":"challenge","nonce":"n"}"#)).unwrap();
            m
        });
        assert_eq!(connect(&mut j, &Keypair::generate(), &Keypair::generate().public, soon(), &|| false).unwrap_err(), Fail::OldPeer);
        drop(t.join());
    }

    #[test]
    fn silence_is_an_io_failure_by_the_deadline() {
        let (mut j, _m) = ws_pair();
        let out = connect(&mut j, &Keypair::generate(), &Keypair::generate().public, Instant::now() + Duration::from_millis(300), &|| false);
        assert!(matches!(out, Err(Fail::Io(_))), "{out:?}");
    }

    #[test]
    fn a_text_frame_after_the_handshake_is_forged() {
        let (mut j, m) = ws_pair();
        let main = Keypair::generate();
        let t = main_side(m, main.clone(), Err("not pairing".into()));
        let jt = connect(&mut j, &Keypair::generate(), &main.public, soon(), &|| false).unwrap();
        let (mut m, out) = t.join().unwrap();
        let _mt = out.unwrap().0;
        m.send(Message::text(r#"{"type":"command","id":1,"kind":"compact","session":"s"}"#)).unwrap();
        let mut jc = Channel::new(j, jt);
        let end = soon();
        let got = loop {
            match jc.read() {
                Ok(Got::Idle) if Instant::now() < end => {}
                other => break other,
            }
        };
        assert_eq!(got, Err(ChannelError::Forged));
    }

    #[test]
    fn after_a_forged_frame_the_channel_is_dead() {
        let (mut j, m) = ws_pair();
        let main = Keypair::generate();
        let t = main_side(m, main.clone(), Err("not pairing".into()));
        let jt = connect(&mut j, &Keypair::generate(), &main.public, soon(), &|| false).unwrap();
        let (mut m, out) = t.join().unwrap();
        let mut mt = out.unwrap().0;
        m.send(Message::binary(vec![0xFF, 0xFF, 1, 2, 3])).unwrap();
        m.send(Message::binary(seal_frame(&mut mt, b"genuine").unwrap())).unwrap();
        let mut jc = Channel::new(j, jt);
        let mut next = || {
            let end = soon();
            loop {
                match jc.read() {
                    Ok(Got::Idle) if Instant::now() < end => {}
                    other => break other,
                }
            }
        };
        assert_eq!(next(), Err(ChannelError::Forged));
        assert_eq!(next(), Err(ChannelError::Forged), "the genuine frame after it does not open");
        assert!(jc.send("hello").is_err());
        assert!(jc.write("hello").is_err());
    }

    #[test]
    fn a_main_that_does_not_know_the_code_is_not_trusted() {
        let (mut j, mut m) = ws_pair();
        let main = Keypair::generate();
        let fake = std::thread::spawn(move || {
            // The joiner's first frame, then its SPAKE2 with a different code.
            let first = read_frame(&mut m, soon(), &|| false).unwrap();
            let (spake, ours) = Spake2::<Ed25519Group>::start_b(&password("654321"), &Identity::new(JOINER), &Identity::new(MAIN));
            send_message(&mut m, &ours).unwrap();
            let psk = spake_key(spake, &first[1..]).unwrap();
            let mut hs = builder(PAIR_PATTERN, &main).unwrap().psk(3, &psk).and_then(|b| b.build_responder()).unwrap();
            absorb(&mut hs, &read_frame(&mut m, soon(), &|| false).unwrap()).unwrap();
            send_message(&mut m, &message(&mut hs).unwrap()).unwrap();
            // Message 3 is sealed under the wrong psk, so it is not read.
            read_frame(&mut m, soon(), &|| false).unwrap();
            let mut frame = vec![KIND_MESSAGE];
            frame.extend(crate::net::protocol::random(40));
            send_frame(&mut m, frame).unwrap();
            m
        });
        let out = pair(&mut j, &Keypair::generate(), "123456", soon(), &|| false);
        assert_eq!(out.unwrap_err(), Fail::Crypto);
        drop(fake.join());
    }

    #[test]
    fn pings_do_not_stretch_the_deadline() {
        let (mut j, mut m) = ws_pair();
        let pinger = std::thread::spawn(move || {
            read_frame(&mut m, soon(), &|| false).unwrap();
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end {
                if m.send(Message::Ping(Default::default())).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            m
        });
        let start = Instant::now();
        let out = connect(&mut j, &Keypair::generate(), &Keypair::generate().public, Instant::now() + Duration::from_millis(300), &|| false);
        assert!(matches!(out, Err(Fail::Io(_))), "{out:?}");
        assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
        drop(pinger.join());
    }

    #[test]
    fn an_unknown_mode_is_malformed() {
        let (mut j, mut m) = ws_pair();
        j.send(Message::binary(vec![9, 1, 2, 3])).unwrap();
        assert_eq!(accept(&mut m, &Keypair::generate(), soon(), &|| false, &mut || panic!("no code for an unknown mode")).unwrap_err(), Fail::Malformed);
    }

    #[test]
    fn the_relay_learns_the_key_the_maya_proves() {
        let (mut j, mut r) = ws_pair();
        let me = Keypair::generate();
        let t = std::thread::spawn(move || {
            let out = check_key(&mut r, "acct", soon(), &|| false);
            (r, out)
        });
        prove_key(&mut j, &me, "acct", soon(), &|| false).unwrap();
        assert_eq!(t.join().unwrap().1.unwrap(), me.public);
    }

    #[test]
    fn a_proof_for_another_account_fails() {
        let (mut j, mut r) = ws_pair();
        let t = std::thread::spawn(move || {
            let out = check_key(&mut r, "b", Instant::now() + Duration::from_millis(500), &|| false);
            (r, out)
        });
        // The relay's reply already fails to open on the Maya's side (the
        // accounts differ in the prologue), so it never sends its third message.
        assert_eq!(prove_key(&mut j, &Keypair::generate(), "a", soon(), &|| false).unwrap_err(), Fail::Crypto);
        assert!(t.join().unwrap().1.is_err(), "the relay learns no key");
    }

    #[test]
    fn a_text_frame_during_a_proof_is_a_refusal_with_its_text() {
        let (mut j, mut r) = ws_pair();
        let t = std::thread::spawn(move || {
            let _ = r.read();
            r.send(Message::text(r#"{"relay":1,"t":"refused","reason":"update maya"}"#)).unwrap();
            r
        });
        let out = prove_key(&mut j, &Keypair::generate(), "a", soon(), &|| false);
        assert_eq!(out, Err(Fail::Refused(r#"{"relay":1,"t":"refused","reason":"update maya"}"#.into())));
        drop(t.join());
    }

    #[test]
    fn a_proof_nobody_answers_times_out() {
        let (mut j, _r) = ws_pair();
        let out = prove_key(&mut j, &Keypair::generate(), "a", Instant::now() + Duration::from_millis(300), &|| false);
        assert!(matches!(out, Err(Fail::Io(_))), "{out:?}");
    }
}
