//! A main Maya and its devices through a real relay behind TLS: joining,
//! staying reachable, removal, Make main, tampering, forgetting.

mod support;

use maya_core::net::identity::Keypair;
use maya_core::net::relay_link;
use maya_core::net::secure::{self, Fail};
use maya_core::net::RelayState;
use maya_relay::server::Limits;
use std::time::{Duration, Instant};
use support::*;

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
    let d = device(&r.info, &phone, &main.key).unwrap();
    assert_eq!(d.welcomed_by(), "Mac");
    wait_until("the main shows the device connected", || main.handle.status().assistants.iter().any(|a| a.connected));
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
    let second = start_main(main_config("Mini", vec![member(&a, "Mac"), member(&phone, "phone")], 2, Some(r.info.clone())), b.clone());
    wait_until("the second main is reachable", || r.reachable(&b.public_b64()));
    let d = device(&r.info, &phone, &b).unwrap();
    assert_eq!(d.welcomed_by(), "Mini");
    first.handle.stop();
    wait_until("the first main's control socket is gone", || !r.reachable(&a.public_b64()));
    assert!(r.reachable(&b.public_b64()));
    drop(second);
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
