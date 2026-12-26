//! The phone apps' own client (`loomfox-link`) against the real listener on 127.0.0.1: it pairs
//! with a code, connects again with no code, and tells a used, expired or replaced code and a
//! computer it can't reach apart, which is what the phone's pairing screens show. It also tries
//! every route it knows (a stale address, a name) and moves to a LAN address without dropping
//! the session. Fixtures only, on 127.0.0.1.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::net::{SocketAddr, TcpListener};
use std::time::{Duration, Instant};

use loomfox_bridge::listen::{Config, Listener};
use loomfox_bridge::proto::Request;
use loomfox_bridge::{NoEnv, store};
use loomfox_link::{Failure, Keys, Link, PairCode, Paired, Roam, Route};

/// A scratch home, state and host folder for this test binary, so the listener's threads never
/// read the user's own folders.
fn state() -> &'static Path {
    static STATE: OnceLock<tempfile::TempDir> = OnceLock::new();
    STATE
        .get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            for sub in ["home", "state", "host"] {
                std::fs::create_dir_all(dir.path().join(sub)).unwrap();
            }
            // SAFETY: set once, before any listener thread starts reading them.
            unsafe {
                std::env::set_var("HOME", dir.path().join("home"));
                std::env::set_var("LOOMFOX_STATE_DIR", dir.path().join("state"));
                std::env::set_var("LOOMFOX_HOST_DIR", dir.path().join("host"));
            }
            dir
        })
        .path()
}

struct Fixture {
    _tmp: tempfile::TempDir,
    listener: Listener,
    store: Arc<store::Store>,
}

fn fixture() -> Fixture {
    state();
    let tmp = tempfile::tempdir().unwrap();
    let root: PathBuf = tmp.path().join("loomfox");
    let co = root.join("globes/me/companies/kitsune");
    let fox = co.join("foxes/mira");
    std::fs::create_dir_all(&fox).unwrap();
    std::fs::write(fox.join("fox.toml"), "name = \"Mira\"\nreports_to = \"GOD\"\n").unwrap();
    std::fs::write(co.join("company.toml"), "name = \"Kitsune Studio\"\n").unwrap();
    let store = store::Store::new(tmp.path().join("state/bridge"));
    let config = Config { root, store: store.clone(), addrs: vec!["127.0.0.1".parse().unwrap()], port: 0, follow_network: false, tailnet: None, pause: None };
    let listener = Listener::start(config, NoEnv).unwrap();
    Fixture { _tmp: tmp, listener, store }
}

fn code(fixture: &Fixture) -> PairCode {
    PairCode::parse(&fixture.listener.show_code().unwrap().0).unwrap()
}

#[test]
fn the_phone_client_pairs_then_connects_with_no_code() {
    let fixture = fixture();
    let keys = Keys::generate().unwrap();
    let code = code(&fixture);
    assert_eq!(code.mac_key, store::unhex32(&fixture.listener.mac_key()).unwrap());
    assert_eq!(code.name, loomfox_bridge::pairing::computer_name());
    let (link, companies) = Link::pair(&code, &keys, "Test iPhone").unwrap();
    assert!(companies.as_array().is_some_and(|all| !all.is_empty()), "{companies}");
    let phones = fixture.store.list().unwrap();
    assert_eq!((phones.len(), phones[0].key.as_str(), phones[0].name.as_str()), (1, store::hex(&keys.public).as_str(), "Test iPhone"));
    drop(link);

    let mut again = Link::connect(&code.routes(), &code.mac_key, &keys, "Test iPhone").unwrap();
    assert!(again.call(Request::Needs {}).unwrap().is_array());
    // A request the computer turns down comes back as words, and the link stays up.
    assert!(matches!(again.call(Request::Tasks { company: "me/nowhere".into() }), Err(loomfox_link::CallError::Declined(_))));
    assert!(again.call(Request::Companies {}).is_ok());
}

#[test]
fn a_phone_signs_itself_out_and_is_refused_after() {
    let fixture = fixture();
    let keys = Keys::generate().unwrap();
    let code = code(&fixture);
    let (mut link, _) = Link::pair(&code, &keys, "Test iPhone").unwrap();
    let about = link.call(Request::About {}).unwrap();
    assert_eq!(about["revision"], loomfox_link::view::REVISION);
    assert_eq!(link.call(Request::SignOut {}), Ok(serde_json::Value::Null));
    assert!(fixture.store.list().unwrap().is_empty());
    assert!(link.call(Request::Needs {}).is_err(), "the connection ends");
    assert_eq!(Link::connect(&code.routes(), &code.mac_key, &keys, "Test iPhone").err(), Some(Failure::Refused));
}

#[test]
fn a_phone_keeps_its_push_token_on_the_computer_until_it_signs_out() {
    let fixture = fixture();
    let keys = Keys::generate().unwrap();
    let (mut link, _) = Link::pair(&code(&fixture), &keys, "Test iPhone").unwrap();
    assert_eq!(link.call(Request::Alerts { token: Some("ab12cd".into()) }), Ok(serde_json::Value::Null));
    assert_eq!(fixture.store.alerts(), vec!["ab12cd".to_string()]);
    // Not a token: refused in words, and the one kept stays.
    assert!(matches!(link.call(Request::Alerts { token: Some("Mira needs you".into()) }), Err(loomfox_link::CallError::Declined(_))));
    assert_eq!(fixture.store.alerts(), vec!["ab12cd".to_string()]);
    assert_eq!(link.call(Request::Alerts { token: None }), Ok(serde_json::Value::Null));
    assert!(fixture.store.alerts().is_empty());
    link.call(Request::Alerts { token: Some("ab12cd".into()) }).unwrap();
    link.call(Request::SignOut {}).unwrap();
    assert!(fixture.store.alerts().is_empty(), "signed out, its token goes too");
}

#[test]
fn a_removed_phones_token_is_never_handed_out() {
    let fixture = fixture();
    let keys = Keys::generate().unwrap();
    let (mut link, _) = Link::pair(&code(&fixture), &keys, "Test iPhone").unwrap();
    link.call(Request::Alerts { token: Some("ab12cd".into()) }).unwrap();
    assert!(fixture.store.remove(&store::hex(&keys.public)).unwrap());
    assert!(fixture.store.alerts().is_empty());
}

#[test]
fn used_expired_and_replaced_codes_are_refused() {
    let fixture = fixture();
    let used = code(&fixture);
    Link::pair(&used, &Keys::generate().unwrap(), "First").unwrap();
    assert_eq!(Link::pair(&used, &Keys::generate().unwrap(), "Second").err(), Some(Failure::Refused));

    // A refusal costs the address a wait, so each case gets a computer of its own.
    let fixture = self::fixture();
    let replaced = code(&fixture);
    let _shown = code(&fixture);
    assert_eq!(Link::pair(&replaced, &Keys::generate().unwrap(), "Third").err(), Some(Failure::Refused));

    let fixture = self::fixture();
    let expired = PairCode::parse(&fixture.listener.show_code_for(Duration::from_millis(1)).unwrap().0).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(Link::pair(&expired, &Keys::generate().unwrap(), "Late").err(), Some(Failure::Refused));
    assert_eq!(fixture.store.list().unwrap().len(), 0);

    // A phone this computer doesn't know, with no code.
    let fixture = self::fixture();
    let code = code(&fixture);
    assert_eq!(Link::connect(&code.routes(), &code.mac_key, &Keys::generate().unwrap(), "Stranger").err(), Some(Failure::Refused));
}

#[test]
fn a_good_code_right_after_a_wrong_one_waits_and_is_never_called_expired() {
    let fixture = fixture();
    let good = code(&fixture);
    let wrong = PairCode { token: "A".repeat(good.token.len()), ..good.clone() };
    assert_eq!(Link::pair(&wrong, &Keys::generate().unwrap(), "Guess").err(), Some(Failure::Refused));
    // Within the wait the computer turns the address away unread: busy, not refused, and the
    // wait doesn't grow with each try.
    assert_eq!(Link::pair(&good, &Keys::generate().unwrap(), "Test iPhone").err(), Some(Failure::Busy));
    assert_eq!(Link::pair(&good, &Keys::generate().unwrap(), "Test iPhone").err(), Some(Failure::Busy));
    std::thread::sleep(Duration::from_millis(1100));
    Link::pair(&good, &Keys::generate().unwrap(), "Test iPhone").expect("the code still works after the wait");
    assert_eq!(fixture.store.list().unwrap().len(), 1);
}

#[test]
fn a_computer_that_stopped_listening_is_unreachable() {
    let fixture = fixture();
    let code = code(&fixture);
    drop(fixture);
    assert_eq!(Link::pair(&code, &Keys::generate().unwrap(), "Test iPhone").err(), Some(Failure::Unreachable));
}

/// A stale address now used by something that isn't Loomfox: it takes the connection and ends
/// it at once.
fn stranger() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            drop(stream);
        }
    });
    at
}

/// The listener's own address.
fn real(code: &PairCode) -> SocketAddr {
    code.addrs[0]
}

#[test]
fn a_stale_address_that_isnt_loomfox_is_passed_over() {
    let fixture = fixture();
    let keys = Keys::generate().unwrap();
    let code = code(&fixture);
    // Pairing tries the stale address first, then the computer's own.
    let stale = PairCode { addrs: vec![stranger(), real(&code)], ..code.clone() };
    let (link, _) = Link::pair(&stale, &keys, "Test iPhone").unwrap();
    assert_eq!(link.at(), real(&code));
    drop(link);
    // And so does connecting again, with the stale one kept first.
    let mut again = Link::connect(&[Route::Addr(stranger()), Route::Addr(real(&code))], &code.mac_key, &keys, "Test iPhone").unwrap();
    assert_eq!(again.route(), &Route::Addr(real(&code)));
    assert!(again.call(Request::Needs {}).unwrap().is_array());
    // A stale address alone was never the computer: not a phone it signed out.
    assert_ne!(Link::connect(&[Route::Addr(stranger())], &code.mac_key, &keys, "Test iPhone").err(), Some(Failure::Refused));
}

#[test]
fn a_signed_out_phone_is_refused_even_past_a_stale_address() {
    let fixture = fixture();
    let code = code(&fixture);
    let routes = [Route::Addr(stranger()), Route::Addr(real(&code))];
    assert_eq!(Link::connect(&routes, &code.mac_key, &Keys::generate().unwrap(), "Stranger").err(), Some(Failure::Refused));
}

#[test]
fn a_name_route_resolves_and_connects() {
    let fixture = fixture();
    let keys = Keys::generate().unwrap();
    let code = code(&fixture);
    Link::pair(&code, &keys, "Test iPhone").unwrap();
    // `localhost` may resolve to ::1 first, where nothing listens: the next address is tried.
    let name = Route::Host(format!("localhost:{}", real(&code).port()));
    let mut link = Link::connect(std::slice::from_ref(&name), &code.mac_key, &keys, "Test iPhone").unwrap();
    assert_eq!(link.route(), &name, "a name that worked is kept as the name");
    assert_eq!(link.at(), real(&code));
    assert!(link.call(Request::Needs {}).unwrap().is_array());
}

#[test]
fn a_pairing_kept_with_one_address_still_connects() {
    let fixture = fixture();
    let keys = Keys::generate().unwrap();
    let code = code(&fixture);
    Link::pair(&code, &keys, "Test iPhone").unwrap();
    // As a phone built before revision 6 kept it.
    let kept = format!(r#"{{"key":"{}","name":"MacBook Pro","addrs":["{}"]}}"#, loomfox_link::code::hex(&code.mac_key), real(&code));
    let paired: Paired = serde_json::from_str(&kept).unwrap();
    let mut link = Link::connect(&paired.routes(), &paired.mac_key().unwrap(), &keys, "Test iPhone").unwrap();
    let about = link.about().unwrap();
    assert_eq!(about.revision, loomfox_link::view::REVISION);
}

#[test]
fn a_link_over_a_name_moves_to_the_lan_address_without_dropping_the_session() {
    let fixture = fixture();
    let keys = Keys::generate().unwrap();
    let code = code(&fixture);
    Link::pair(&code, &keys, "Test iPhone").unwrap();
    // A name counts as Tailscale; 127.0.0.1 stands in for the Wi-Fi address.
    let name = Route::Host(format!("localhost:{}", real(&code).port()));
    let routes = [name.clone(), Route::Addr(real(&code))];
    let mut far = Link::connect(std::slice::from_ref(&name), &code.mac_key, &keys, "Test iPhone").unwrap();
    // A link proves itself with its first request; one dropped before that costs a wait.
    assert!(far.call(Request::Needs {}).unwrap().is_array());
    let (mut near, about) = far.better(&routes, &code.mac_key, &keys, "Test iPhone").expect("the LAN address works");
    assert_eq!(near.route(), &Route::Addr(real(&code)));
    assert_eq!(about.unwrap().routes, vec![real(&code).to_string()]);
    assert!(near.better(&routes, &code.mac_key, &keys, "Test iPhone").is_none(), "on the LAN already");
    drop(far);
    assert!(near.call(Request::Needs {}).unwrap().is_array());
    assert_eq!(fixture.listener.connected(), vec![loomfox_bridge::store::hex(&keys.public)]);

    // The same off the request path: the old link answers while the try runs.
    let mut far = Link::connect(std::slice::from_ref(&name), &code.mac_key, &keys, "Test iPhone").unwrap();
    drop(near);
    let mut roam = Roam::every(Duration::ZERO);
    let until = Instant::now() + Duration::from_secs(10);
    let (mut near, _) = loop {
        if let Some(found) = roam.check(&far, &routes, &code.mac_key, &keys, "Test iPhone") {
            break found;
        }
        assert!(far.call(Request::Needs {}).unwrap().is_array());
        assert!(Instant::now() < until, "the move never came");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(near.route(), &Route::Addr(real(&code)));
    drop(far);
    assert!(near.call(Request::Needs {}).unwrap().is_array());
    assert!(roam.check(&near, &routes, &code.mac_key, &keys, "Test iPhone").is_none(), "nothing to move to on the LAN");
}

#[test]
fn tests_never_use_your_home_folder() {
    state();
    loomfox_testenv::assert_temporary([loomfox_host::dir(), loomfox_host::shims::dir()]);
}

/// The bridge runs in the app, which vouches for what it writes as you or Loomfox; set before any
/// test runs, so none depends on another having run first.
#[ctor::ctor(unsafe)]
fn vouch() {
    loomfox_core::channel::vouch_for_own_posts();
}
