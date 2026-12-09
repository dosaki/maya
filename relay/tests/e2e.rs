//! A main Maya and its devices through a real relay behind TLS: joining,
//! staying reachable, removal, Make main, tampering, forgetting.

mod support;

use maya_core::config::{NetworkConfig, NetworkRole};
use maya_core::net::client::{self, ClientNotify};
use maya_core::net::group::GroupCopy;
use maya_core::net::identity::Keypair;
use maya_core::net::relay_link;
use maya_core::net::relay_proto::{decode, encode, RelayInfo, RelayMsg};
use maya_core::net::secure::{self, Fail};
use maya_core::net::RelayState;
use maya_relay::server::Limits;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use support::*;
use tungstenite::Message;

/// A relay, a main joined to it with `device` in its group and the relay
/// set, its control socket held.
fn joined(limits: Limits, device: &Keypair) -> (TestRelay, Main) {
    let r = relay(limits);
    let main_kp = Keypair::generate();
    let members = vec![member(device, "phone")];
    join(&r, &main_kp, members.clone(), 1);
    let main = start_main(main_config("Mac", members, 1, None), main_kp);
    main.handle.set_relay(Some(r.info.clone())).unwrap();
    wait_until("the main is reachable through the relay", || r.reachable(&main.key.public_b64()));
    (r, main)
}

#[test]
fn join_then_a_device_reaches_the_main_through_the_relay() {
    let phone = Keypair::generate();
    let (r, main) = joined(Limits::default(), &phone);
    wait_until("the relay holds the group with the relay set", || r.stored().group(ACCOUNT).is_some_and(|g| g.relay.as_ref() == Some(&r.info)));
    // The client falls back to the relay by itself: its LAN address is dead.
    let d = dial(&phone, device_config(&main.key, &r.info));
    assert_eq!(d.welcomed_by(), "Mac");
    assert_eq!(*d.notes.via.lock().unwrap(), vec![true]);
    wait_until("the main shows the device connected", || main.handle.status().assistants.iter().any(|a| a.connected));
}

#[test]
fn a_join_the_relay_refuses_says_it_stored_nothing() {
    let r = relay(Limits::default());
    let me = Keypair::generate();
    let copy = GroupCopy { version: 1, members: vec![], removed: vec![], relay: None };
    let f = relay_link::join(&r.info, "not the password", &me, &copy).unwrap_err();
    assert_eq!(f, relay_link::JoinFailed { message: relay_link::LOGIN_REFUSED.into(), maybe_stored: false });
    assert!(r.stored().group(ACCOUNT).is_none());
    // A relay that cannot be reached got nothing either.
    let gone = maya_core::net::relay_proto::RelayInfo { address: format!("127.0.0.1:{}", closed_port()), account: ACCOUNT.into() };
    assert!(!relay_link::join(&gone, PW, &me, &copy).unwrap_err().maybe_stored);
}

#[test]
fn a_reconnect_prefers_the_lan_when_it_answers() {
    let phone = Keypair::generate();
    let (r, main) = joined(Limits::default(), &phone);
    let mut config = device_config(&main.key, &r.info);
    config.main_port = main.handle.port();
    let d = dial(&phone, config);
    assert_eq!(d.welcomed_by(), "Mac");
    assert_eq!(*d.notes.via.lock().unwrap(), vec![false], "the LAN answered, so the relay was not used");
    // The same device with the LAN port closed goes through the relay.
    let d = dial(&phone, device_config(&main.key, &r.info));
    assert_eq!(d.welcomed_by(), "Mac");
    assert_eq!(*d.notes.via.lock().unwrap(), vec![true]);
}

/// A Maya at the main's LAN address that is not the main: it upgrades,
/// then answers the handshake with a key of its own.
fn impostor() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        while let Ok((tcp, _)) = l.accept() {
            std::thread::spawn(move || {
                let Ok(mut ws) = tungstenite::accept(tcp) else { return };
                let _ = secure::accept(&mut ws, &Keypair::generate(), Instant::now() + Duration::from_secs(5), &|| false, &mut || Err("no code".into()));
                let _ = ws.read();
            });
        }
    });
    port
}

#[test]
fn a_lan_maya_that_cannot_prove_the_mains_key_sends_the_device_to_the_relay() {
    let phone = Keypair::generate();
    let (r, main) = joined(Limits::default(), &phone);
    let mut config = device_config(&main.key, &r.info);
    config.main_port = impostor();
    let d = dial(&phone, config);
    assert_eq!(d.welcomed_by(), "Mac");
    assert_eq!(*d.notes.via.lock().unwrap(), vec![true]);
}

#[test]
fn the_device_says_the_main_is_not_on_the_relay() {
    let r = relay(Limits::default());
    let (main_kp, phone) = (Keypair::generate(), Keypair::generate());
    join(&r, &main_kp, vec![member(&phone, "phone")], 1);
    // The main is in the group, named, but holds no connection to the relay.
    let mut config = device_config(&main_kp, &r.info);
    config.assistants = vec![member(&main_kp, "Mac")];
    let e = dial(&phone, config).ended().expect_err("not reachable");
    assert_eq!(e, "Mac isn't connected to the relay right now.");
    let e = dial(&phone, device_config(&main_kp, &r.info)).ended().expect_err("not reachable");
    assert_eq!(e, "The main Maya isn't connected to the relay right now.", "a main the group does not name");
}

#[test]
fn a_removed_device_is_refused_by_the_relay() {
    let phone = Keypair::generate();
    let (r, main) = joined(Limits::default(), &phone);
    main.handle.remove_member(&phone.public_b64()).unwrap();
    let end = Instant::now() + Duration::from_secs(2);
    while r.has_member(&phone.public_b64()) {
        assert!(Instant::now() < end, "the relay's copy still holds the device after 2 s");
        std::thread::sleep(Duration::from_millis(20));
    }
    let e = device(&r.info, &phone, &main.key).err().expect("refused");
    assert_eq!(e, "This device isn't in the relay's group.");
}

#[test]
fn a_device_newer_than_the_relays_copy_gets_in_once_the_main_pushes() {
    let r = relay(Limits::default());
    let (main_kp, phone) = (Keypair::generate(), Keypair::generate());
    // The relay's copy predates the phone.
    join(&r, &main_kp, vec![], 1);
    assert_eq!(device(&r.info, &phone, &main_kp).err().expect("refused"), "This device isn't in the relay's group.");
    let main = start_main(main_config("Mac", vec![member(&phone, "phone")], 2, Some(r.info.clone())), main_kp);
    wait_until("the main pushed its newer group", || r.has_member(&phone.public_b64()));
    let d = device(&r.info, &phone, &main.key).unwrap();
    assert_eq!(d.welcomed_by(), "Mac");
}

#[test]
fn make_main_moves_the_control_socket() {
    let r = relay(Limits::default());
    let (a, b, phone) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
    join(&r, &a, vec![member(&b, "mini"), member(&phone, "phone")], 2);
    let first = start_main(main_config("Mac", vec![member(&b, "mini"), member(&phone, "phone")], 2, Some(r.info.clone())), a.clone());
    wait_until("the first main is reachable", || r.reachable(&a.public_b64()));
    // Until the relay is handed over, it refuses another main, which keeps trying.
    let second = start_main(main_config("Mini", vec![member(&a, "Mac"), member(&phone, "phone")], 2, Some(r.info.clone())), b.clone());
    wait_until("the second main is told it is not the main", || second.notes.relay.lock().unwrap().iter().any(|s| s.error.as_deref() == Some(relay_link::NOT_THE_MAIN)));
    assert!(!r.reachable(&b.public_b64()));
    assert!(second.notes.relay.lock().unwrap().iter().all(|s| s.state != RelayState::LoginInvalid), "a retry, not a login to redo");
    assert!(!second.notes.states().contains(&RelayState::Connected), "refused, so never shown as connected");
    relay_link::hand_over(&r.info, &a, 2, &b.public_b64()).unwrap();
    assert_eq!(r.stored().main(ACCOUNT), Some(b.public_b64().as_str()));
    wait_until("the first main's control socket is gone", || !r.reachable(&a.public_b64()));
    wait_until("the second main is reachable", || r.reachable(&b.public_b64()));
    let d = device(&r.info, &phone, &b).unwrap();
    assert_eq!(d.welcomed_by(), "Mini");
    // The first main keeps asking, and is refused.
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!r.reachable(&a.public_b64()));
    first.handle.stop();
    assert!(r.reachable(&b.public_b64()));
    drop(second);
}

#[test]
fn joining_again_makes_a_refused_main_reachable_at_once() {
    let r = relay(Limits::default());
    let (a, b) = (Keypair::generate(), Keypair::generate());
    join(&r, &a, vec![member(&b, "mini")], 1);
    // The relay holds `a` as the main: `b` is refused, and backs off (tries at 0, 1 and 3 s, then waits 4 s).
    let second = start_main(main_config("Mini", vec![member(&a, "Mac")], 1, Some(r.info.clone())), b.clone());
    wait_until("the second main is told it is not the main", || second.notes.relay.lock().unwrap().iter().any(|s| s.error.as_deref() == Some(relay_link::NOT_THE_MAIN)));
    std::thread::sleep(Duration::from_millis(3300));
    // Join again from Settings: the join, then the nudge.
    relay_link::join(&r.info, PW, &b, &GroupCopy { version: 1, members: vec![member(&a, "Mac")], removed: vec![], relay: None }).unwrap();
    second.handle.retry_relay();
    let since = Instant::now();
    wait_until("the second main is reachable", || r.reachable(&b.public_b64()));
    assert!(since.elapsed() < Duration::from_secs(2), "not after the backoff: {:?}", since.elapsed());
    wait_until("the second main says it is connected", || second.notes.states().last() == Some(&RelayState::Connected));
}

#[test]
fn joining_again_sends_the_mains_current_group_after_the_login() {
    let phone = Keypair::generate();
    let (r, main) = joined(Limits::default(), &phone);
    wait_until("the relay holds the main's group", || r.stored().group(ACCOUNT).is_some_and(|g| g.relay.is_some()));
    let current = r.stored().group(ACCOUNT).unwrap().version;
    // The join's login stores a copy taken before it: older, without the phone.
    relay_link::join(&r.info, PW, &main.key, &GroupCopy { version: 1, members: vec![], removed: vec![], relay: None }).unwrap();
    assert!(!r.has_member(&phone.public_b64()));
    main.handle.retry_relay();
    wait_until("the main's current group is back on the relay", || r.has_member(&phone.public_b64()));
    assert!(r.stored().group(ACCOUNT).unwrap().version >= current);
}

/// An assistant that can lead: when promoted it starts a main with the
/// group it was handed, as the app does.
struct Leader {
    me: Keypair,
    became: Mutex<Option<Main>>,
}

impl ClientNotify for Leader {
    fn paired(&self, _: &str) {}
    fn connected(&self, _: &str) {}
    fn disconnected(&self, _: &str) {}
    fn removed(&self) {}
    fn caps(&self) -> Vec<String> {
        vec!["follow".into(), "lead".into()]
    }
    fn promoted(&self, group: GroupCopy, _summary: Option<String>) -> Result<u16, String> {
        let mine = self.me.public_b64();
        let members = group.members.into_iter().filter(|m| m.key != mine).collect();
        let main = start_main(main_config("Mini", members, group.version, group.relay), self.me.clone());
        let port = main.handle.port();
        *self.became.lock().unwrap() = Some(main);
        Ok(port)
    }
}

#[test]
fn make_main_hands_the_relay_to_the_new_main() {
    let r = relay(Limits::default());
    let (a, b, phone) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
    let members = vec![member(&b, "mini"), member(&phone, "phone")];
    join(&r, &a, members.clone(), 1);
    let first = start_main(main_config("Mac", members, 1, Some(r.info.clone())), a.clone());
    wait_until("the first main is reachable", || r.reachable(&a.public_b64()));
    // The laptop is an assistant of the first main, on the LAN.
    let leader = Arc::new(Leader { me: b.clone(), became: Mutex::new(None) });
    let config = NetworkConfig { role: NetworkRole::Assistant, name: "mini".into(), main_host: "127.0.0.1".into(), main_port: first.handle.port(), main_key: a.public_b64(), group_version: 1, relay: Some(r.info.clone()), ..Default::default() };
    let stop = Arc::new(AtomicBool::new(false));
    let (l, s, k) = (leader.clone(), stop.clone(), b.clone());
    let run = std::thread::spawn(move || client::run_once(&config, &k, Arc::new(NoWork), l, &s, None));
    wait_until("the laptop is connected and can lead", || first.handle.status().assistants.iter().any(|x| x.id == "id-mini" && x.connected && x.can_lead));
    first.handle.promote("id-mini").unwrap();
    wait_until("the relay knows the new main", || r.stored().main(ACCOUNT) == Some(b.public_b64().as_str()));
    wait_until("the old main hears that the relay took the hand-over", || first.notes.handed_over.lock().unwrap().contains(&r.info));
    wait_until("the new main is reachable through the relay", || r.reachable(&b.public_b64()));
    wait_until("the old main's control socket is gone", || !r.reachable(&a.public_b64()));
    // The app stops the old main's server once it is an assistant.
    first.handle.stop();
    let d = device(&r.info, &phone, &b).unwrap();
    assert_eq!(d.welcomed_by(), "Mini");
    stop.store(true, Ordering::SeqCst);
    let _ = run.join();
    drop(leader.became.lock().unwrap().take());
}

#[test]
fn a_relay_that_flips_a_byte_is_caught() {
    let phone = Keypair::generate();
    // Spliced messages 0-2 are the device's handshake, the main's answer and
    // the device's hello; 3 is the main's welcome.
    let (r, main) = joined(Limits { flip_byte_after: Some(3), ..Limits::default() }, &phone);
    let d = device(&r.info, &phone, &main.key).unwrap();
    assert_eq!(d.ended(), Err(secure::FORGED.into()));
}

#[test]
fn forget_deletes_the_group_and_closes_the_sockets() {
    let phone = Keypair::generate();
    let (r, main) = joined(Limits::default(), &phone);
    // Joined at 1, then the relay set: version 2.
    relay_link::forget(&r.info, &main.key, 2).unwrap();
    assert!(r.stored().group(ACCOUNT).is_none(), "the group is gone");
    assert!(r.stored().list().contains(&ACCOUNT.to_string()), "the account stays");
    main.handle.set_relay(None).unwrap();
    wait_until("every socket of the account is closed", || r.handle.sockets(ACCOUNT) == 0);
    assert!(!r.reachable(&main.key.public_b64()));
}

#[test]
fn pairing_is_refused_through_the_relay() {
    let phone = Keypair::generate();
    let (r, main) = joined(Limits::default(), &phone);
    let (code, _) = main.handle.open_pairing(maya_core::now_ms()).unwrap();
    let mut ws = through_relay(&r.info, &phone, &main.key.public_b64()).unwrap();
    let out = secure::pair(&mut ws, &Keypair::generate(), &code, Instant::now() + Duration::from_secs(10), &|| false);
    assert_eq!(out.err(), Some(Fail::Refused(secure::WRONG_CODE_REASON.into())));
    let tries = main.handle.shared.lock().unwrap().pairing.as_ref().map(|w| w.tries_left);
    assert_eq!(tries, Some(3), "a relayed pairing takes no try");
}

#[test]
fn the_main_reports_connected_then_login_invalid_once_the_account_is_removed() {
    let phone = Keypair::generate();
    let (r, main) = joined(Limits::default(), &phone);
    wait_until("the main says it is connected", || main.notes.states().last() == Some(&RelayState::Connected));
    // The relay has saved the group the main pushed: in this one process
    // its save and this one would share a temporary file.
    wait_until("the relay holds the main's group", || r.stored().group(ACCOUNT).is_some_and(|g| g.relay.is_some()));
    let mut accounts = r.stored();
    accounts.remove(ACCOUNT).unwrap();
    accounts.save().unwrap();
    // The relay reads its file again at the next hello.
    let _ = through_relay(&r.info, &phone, &main.key.public_b64());
    wait_until("the main says its login is no longer valid", || main.notes.states().last() == Some(&RelayState::LoginInvalid));
    let last = main.notes.relay.lock().unwrap().last().cloned().unwrap();
    assert_eq!((last.address, last.account), (r.info.address.clone(), ACCOUNT.to_string()));
    assert!(main.handle.status().relay.is_some_and(|s| s.state == RelayState::LoginInvalid));
}

/// A stand-in relay that lets a main in as reachable, then never says another word.
fn silent_relay() -> RelayInfo {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = proxy(l.local_addr().unwrap());
    std::thread::spawn(move || {
        while let Ok((tcp, _)) = l.accept() {
            std::thread::spawn(move || {
                let Ok(mut ws) = tungstenite::accept(tcp) else { return };
                let Ok(Message::Text(t)) = ws.read() else { return };
                assert!(matches!(decode(&t), Ok(RelayMsg::Hello { .. })));
                if secure::check_key(&mut ws, ACCOUNT, Instant::now() + Duration::from_secs(5), &|| false).is_err() {
                    return;
                }
                let _ = ws.send(Message::text(encode(&RelayMsg::Ok { version: 0 })));
                let Ok(Message::Text(t)) = ws.read() else { return };
                assert!(matches!(decode(&t), Ok(RelayMsg::Reachable)));
                let _ = ws.send(Message::text(encode(&RelayMsg::Ok { version: 0 })));
                // Silent from here on: reads what comes, sends nothing, not even pings.
                while ws.read().is_ok() {}
            });
        }
    });
    RelayInfo { address: format!("localhost:{port}"), account: ACCOUNT.into() }
}

#[test]
fn a_silent_relay_is_noticed() {
    let main = start_main(main_config("Mac", vec![], 1, Some(silent_relay())), Keypair::generate());
    main.handle.set_relay_silence_for_tests(Duration::from_millis(300));
    wait_until("the main says it is connected", || main.notes.states().contains(&RelayState::Connected));
    let since = Instant::now();
    wait_until("the main notices the silence", || {
        let states = main.notes.states();
        let connected = states.iter().position(|s| *s == RelayState::Connected).unwrap();
        states[connected..].contains(&RelayState::Unreachable)
    });
    assert!(since.elapsed() < Duration::from_secs(2), "{:?}", since.elapsed());
}

#[test]
fn a_member_the_main_pairs_gets_through_a_relay_whose_copy_is_ahead() {
    let r = relay(Limits::default());
    let (main_kp, phone, gone, tablet) = (Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate());
    let members = vec![member(&phone, "phone"), member(&gone, "gone")];
    join(&r, &main_kp, members.clone(), 1);
    // The phone's copy removes `gone`: the relay's copy moves to 2, past the main's 1.
    let stop = AtomicBool::new(false);
    let soon = Instant::now() + Duration::from_secs(10);
    let mut ws = relay_link::open(&r.info.address, soon, &stop).unwrap();
    relay_link::hello(&mut ws, &r.info, &phone, 1, soon, &stop).unwrap();
    let mut tomb = member(&gone, "gone");
    tomb.generation = 1;
    ws.send(Message::text(encode(&RelayMsg::Group { copy: GroupCopy { version: 1, members: vec![], removed: vec![tomb], relay: None } }))).unwrap();
    wait_until("the relay takes the removal", || !r.has_member(&gone.public_b64()));
    relay_link::close(&mut ws);
    assert_eq!(r.stored().group(ACCOUNT).unwrap().version, 2);
    let main = start_main(main_config("Mac", members, 1, Some(r.info.clone())), main_kp);
    wait_until("the main is reachable", || r.reachable(&main.key.public_b64()));
    let (code, _) = main.handle.open_pairing(maya_core::now_ms()).unwrap();
    client::pair_with(Arc::new(NoWork), Arc::new(tablet.clone()), "127.0.0.1", main.handle.port(), "tablet", &code, vec![]).unwrap();
    let end = Instant::now() + Duration::from_secs(3);
    while !r.has_member(&tablet.public_b64()) {
        assert!(Instant::now() < end, "the relay still refuses the tablet after 3 s");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!r.has_member(&gone.public_b64()), "the removal the relay knew stays");
    let d = device(&r.info, &tablet, &main.key).unwrap();
    assert_eq!(d.welcomed_by(), "Mac");
}

#[test]
fn a_main_at_the_relays_version_with_other_members_still_sends_its_group() {
    let r = relay(Limits::default());
    let (main_kp, phone, gone, tablet) = (Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate());
    join(&r, &main_kp, vec![member(&phone, "phone"), member(&gone, "gone")], 1);
    // The phone's copy removes `gone`: the relay moves to 2 without the main.
    let stop = AtomicBool::new(false);
    let soon = Instant::now() + Duration::from_secs(10);
    let mut ws = relay_link::open(&r.info.address, soon, &stop).unwrap();
    relay_link::hello(&mut ws, &r.info, &phone, 1, soon, &stop).unwrap();
    let mut tomb = member(&gone, "gone");
    tomb.generation = 1;
    ws.send(Message::text(encode(&RelayMsg::Group { copy: GroupCopy { version: 1, members: vec![], removed: vec![tomb], relay: None } }))).unwrap();
    wait_until("the relay takes the removal", || !r.has_member(&gone.public_b64()));
    relay_link::close(&mut ws);
    assert_eq!(r.stored().group(ACCOUNT).unwrap().version, 2);
    // Meanwhile the main paired the tablet: also version 2, other members.
    let members = vec![member(&phone, "phone"), member(&gone, "gone"), member(&tablet, "tablet")];
    let main = start_main(main_config("Mac", members, 2, Some(r.info.clone())), main_kp);
    wait_until("the relay learns the tablet", || r.has_member(&tablet.public_b64()));
    assert!(!r.has_member(&gone.public_b64()), "the removal the relay knew stays");
    drop(main);
}

/// A stand-in relay that lets a main in, then refuses its `reachable` as
/// not the main's; returns it and when each `reachable` came.
fn refusing_relay() -> (RelayInfo, Arc<Mutex<Vec<Instant>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = proxy(l.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let a = asked.clone();
    std::thread::spawn(move || {
        while let Ok((tcp, _)) = l.accept() {
            let a = a.clone();
            std::thread::spawn(move || {
                let Ok(mut ws) = tungstenite::accept(tcp) else { return };
                let Ok(Message::Text(_)) = ws.read() else { return };
                if secure::check_key(&mut ws, ACCOUNT, Instant::now() + Duration::from_secs(5), &|| false).is_err() {
                    return;
                }
                let _ = ws.send(Message::text(encode(&RelayMsg::Ok { version: 0 })));
                let Ok(Message::Text(t)) = ws.read() else { return };
                if matches!(decode(&t), Ok(RelayMsg::Reachable)) {
                    a.lock().unwrap().push(Instant::now());
                    let _ = ws.send(Message::text(encode(&RelayMsg::Refused { reason: "not the main".into() })));
                }
                let _ = ws.close(None);
                while ws.read().is_ok() {}
            });
        }
    });
    (RelayInfo { address: format!("localhost:{port}"), account: ACCOUNT.into() }, asked)
}

#[test]
fn a_main_the_relay_refuses_is_never_connected_and_backs_off() {
    let (info, asked) = refusing_relay();
    let main = start_main(main_config("Mac", vec![], 1, Some(info)), Keypair::generate());
    wait_until("the main asked three times", || asked.lock().unwrap().len() >= 3);
    let times = asked.lock().unwrap().clone();
    // 1 s after the first refusal, 2 s after the second: not every second.
    assert!(times[2] - times[1] >= Duration::from_millis(1800), "{:?}", times[2] - times[1]);
    assert!(!main.notes.states().contains(&RelayState::Connected), "{:?}", main.notes.states());
    assert!(main.notes.relay.lock().unwrap().iter().any(|s| s.error.as_deref() == Some(relay_link::NOT_THE_MAIN)));
}

/// A stand-in relay that lets a Maya prove its key, then answers with a
/// frame it sends a byte at a time, each well within a read tick.
fn dribbling_relay() -> RelayInfo {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = proxy(l.local_addr().unwrap());
    std::thread::spawn(move || {
        while let Ok((tcp, _)) = l.accept() {
            std::thread::spawn(move || {
                let Ok(mut ws) = tungstenite::accept(tcp) else { return };
                let Ok(Message::Text(_)) = ws.read() else { return };
                if secure::check_key(&mut ws, ACCOUNT, Instant::now() + Duration::from_secs(5), &|| false).is_err() {
                    return;
                }
                use std::io::Write;
                let s = ws.get_mut();
                if s.write_all(&[0x81, 126, 0x03, 0xE8]).is_err() {
                    return;
                }
                for _ in 0..1000 {
                    if s.write_all(b"x").is_err() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
        }
    });
    RelayInfo { address: format!("localhost:{port}"), account: ACCOUNT.into() }
}

#[test]
fn a_relay_that_dribbles_its_answer_is_given_up_at_the_deadline_or_a_stop() {
    let info = dribbling_relay();
    let me = Keypair::generate();
    let stop = AtomicBool::new(false);
    let mut ws = relay_link::open(&info.address, Instant::now() + Duration::from_secs(5), &stop).unwrap();
    let t = Instant::now();
    assert!(relay_link::hello(&mut ws, &info, &me, 1, Instant::now() + Duration::from_secs(1), &stop).is_err());
    assert!(t.elapsed() < Duration::from_millis(2500), "the deadline: {:?}", t.elapsed());
    // A stop ends it too, long before the deadline.
    let stop = Arc::new(AtomicBool::new(false));
    let mut ws = relay_link::open(&info.address, Instant::now() + Duration::from_secs(5), &stop).unwrap();
    let s = stop.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        s.store(true, Ordering::SeqCst);
    });
    let t = Instant::now();
    assert!(relay_link::hello(&mut ws, &info, &me, 1, Instant::now() + Duration::from_secs(30), &stop).is_err());
    assert!(t.elapsed() < Duration::from_millis(2000), "the stop: {:?}", t.elapsed());
}
