//! The phone link end to end: a phone written here (WebSocket + Noise IK, as the real app does)
//! pairs with a listener on 127.0.0.1, lists what waits, allows a command and posts, and is
//! refused everything else. Fixtures only: made-up companies and bots, a scratch state folder,
//! no session host.

use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use loomfox_bridge::listen::{Config, Listener};
use loomfox_bridge::proto::{self, Hello};
use loomfox_bridge::{NoEnv, store};
use loomfox_core::approval;
use serde_json::{Value, json};
use tungstenite::Message;

/// One scratch home, state and host folder for this test binary: the listener's threads read
/// command records through `LOOMFOX_STATE_DIR`, never the user's own folders. (Each fixture's
/// Loomfox folder is its own, given to the listener directly.)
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
    co: PathBuf,
    listener: Listener,
    dir: PathBuf,
}

fn fixture(pairing: bool) -> Fixture {
    state();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("loomfox");
    let co = root.join("globes/me/companies/kitsune");
    for (id, bot) in [("mira", "Mira"), ("nadia", "Nadia")] {
        let fox = co.join("foxes").join(id);
        std::fs::create_dir_all(&fox).unwrap();
        std::fs::write(fox.join("fox.toml"), format!("name = \"{bot}\"\nreports_to = \"GOD\"\n")).unwrap();
    }
    std::fs::write(co.join("company.toml"), "name = \"Kitsune Studio\"\n").unwrap();
    loomfox_core::channel::create(&co, &loomfox_core::channel::NewChannel { name: "general".into(), ..Default::default() }).unwrap();
    let dir = tmp.path().join("state/bridge");
    let listener = Listener::start(Config { root, dir: dir.clone(), addrs: vec!["127.0.0.1".parse().unwrap()], port: 0, pairing, follow_network: false }, NoEnv).unwrap();
    Fixture { _tmp: tmp, co, listener, dir }
}

fn command(co: &Path, target: &str) -> approval::Approval {
    approval::ask_command(co, &approval::NewCommandAsk {
        fox: "mira".into(),
        name: "Mira".into(),
        agent: "Claude Code".into(),
        tool: "Bash".into(),
        input: json!({ "command": target }),
        target: target.into(),
        cwd: co.display().to_string(),
        cwd_usual: true,
        place: "#general".into(),
        session: Some("s1".into()),
        wait_secs: 600,
        ..approval::NewCommandAsk::default()
    })
    .unwrap()
}

/// A phone: its own static key, and the QR it scanned.
struct Phone {
    private: Vec<u8>,
    public: Vec<u8>,
}

impl Phone {
    fn new() -> Self {
        let pair = snow::Builder::new(proto::NOISE.parse().unwrap()).generate_keypair().unwrap();
        Self { private: pair.private, public: pair.public }
    }
}

/// What the QR code says.
struct Qr {
    key: [u8; 32],
    token: String,
    at: SocketAddr,
}

fn scan(uri: &str) -> Qr {
    let query = uri.strip_prefix("loomfox://pair?").unwrap();
    let get = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(&format!("{name}="))).unwrap().to_string();
    let at = get("at").replace("%3A", ":").replace("%2C", ",").replace("%5B", "[").replace("%5D", "]");
    Qr { key: store::unhex32(&get("key")).unwrap(), token: get("token"), at: at.split(',').next().unwrap().parse().unwrap() }
}

type Socket = tungstenite::WebSocket<TcpStream>;

/// None when the Mac ends the connection before the WebSocket is up (an address waiting after
/// a failure, too many connections).
fn open(at: SocketAddr) -> Option<Socket> {
    let stream = TcpStream::connect(at).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    Some(tungstenite::client(format!("ws://{at}/"), stream).ok()?.0)
}

fn read(socket: &mut Socket) -> Option<Vec<u8>> {
    loop {
        match socket.read() {
            Ok(Message::Binary(bytes)) => return Some(bytes.to_vec()),
            Ok(Message::Ping(_) | Message::Pong(_)) => continue,
            _ => return None,
        }
    }
}

struct Link {
    socket: Socket,
    noise: snow::TransportState,
    next: u32,
}

/// The handshake's first message for `phone` to the Mac with key `mac`, and the state to go on.
fn first_message(phone: &Phone, mac: &[u8; 32], hello: &Hello) -> (snow::HandshakeState, Vec<u8>) {
    let mut noise = snow::Builder::new(proto::NOISE.parse().unwrap())
        .local_private_key(&phone.private)
        .unwrap()
        .remote_public_key(mac)
        .unwrap()
        .prologue(proto::PROLOGUE)
        .unwrap()
        .build_initiator()
        .unwrap();
    let mut buf = vec![0u8; proto::MAX_NOISE];
    let n = noise.write_message(&serde_json::to_vec(hello).unwrap(), &mut buf).unwrap();
    (noise, buf[..n].to_vec())
}

/// Connects; None when the Mac ends the connection instead of answering the handshake.
fn connect(phone: &Phone, at: SocketAddr, mac: &[u8; 32], token: Option<&str>) -> Option<Link> {
    let mut socket = open(at)?;
    let (mut noise, first) = first_message(phone, mac, &Hello { name: "Test phone".into(), token: token.map(str::to_string) });
    socket.send(Message::binary(first)).ok()?;
    let second = read(&mut socket)?;
    let mut buf = vec![0u8; proto::MAX_NOISE];
    noise.read_message(&second, &mut buf).ok()?;
    Some(Link { socket, noise: noise.into_transport_mode().unwrap(), next: 1 })
}

impl Link {
    fn send_raw(&mut self, plain: &[u8]) -> bool {
        let mut buf = vec![0u8; proto::MAX_NOISE];
        let n = self.noise.write_message(plain, &mut buf).unwrap();
        self.socket.send(Message::binary(buf[..n].to_vec())).is_ok()
    }

    fn reply(&mut self) -> Option<Value> {
        let mut json = Vec::new();
        let mut buf = vec![0u8; proto::MAX_NOISE];
        loop {
            let message = read(&mut self.socket)?;
            let n = self.noise.read_message(&message, &mut buf).ok()?;
            json.extend_from_slice(&buf[1..n]);
            if buf[0] == proto::LAST {
                return serde_json::from_slice(&json).ok();
            }
        }
    }

    /// Sends `request` and returns the reply (`ok` or `error`); None when the connection ended.
    fn ask(&mut self, request: Value) -> Option<Value> {
        let id = self.next;
        self.next += 1;
        let mut plain = vec![proto::LAST];
        plain.extend_from_slice(&serde_json::to_vec(&json!({ "id": id, "request": request })).unwrap());
        if !self.send_raw(&plain) {
            return None;
        }
        let reply = self.reply()?;
        assert_eq!(reply["id"], json!(id));
        Some(reply)
    }
}

fn paired(fixture: &Fixture) -> Vec<store::Phone> {
    store::Phones::in_dir(&fixture.dir).list().unwrap()
}

/// Shows a code, pairs `phone` with it and returns the link.
fn pair(fixture: &Fixture, phone: &Phone) -> (Link, Qr) {
    let (uri, _) = fixture.listener.show_code().unwrap();
    let qr = scan(&uri);
    let mut link = connect(phone, qr.at, &qr.key, Some(&qr.token)).expect("handshake");
    assert!(link.ask(json!({ "op": "companies" })).unwrap()["ok"].is_array());
    (link, qr)
}

#[test]
fn a_phone_pairs_then_lists_approves_and_posts() {
    let fixture = fixture(true);
    let push = command(&fixture.co, "git push origin main");
    let phone = Phone::new();
    let (mut link, qr) = pair(&fixture, &phone);
    assert_eq!(qr.key, store::unhex32(&fixture.listener.mac_key()).unwrap());
    let phones = paired(&fixture);
    assert_eq!(phones.len(), 1);
    assert_eq!(phones[0].key, store::hex(&phone.public));
    assert_eq!(phones[0].name, "Test phone");
    assert!(!fixture.listener.code_shown(), "the code is used up");

    let needs = link.ask(json!({ "op": "needs" })).unwrap()["ok"].clone();
    let asked = needs.as_array().unwrap().iter().find(|need| need["n"] == json!(push.n)).unwrap().clone();
    assert_eq!(asked["type"], "command");
    assert_eq!(asked["call"], "git push origin main");
    let allowed = link.ask(json!({ "op": "allow_command", "company": "me/kitsune", "n": push.n, "hash": asked["hash"] })).unwrap();
    assert!(allowed["ok"].is_object(), "{allowed}");
    assert_eq!(approval::get(&fixture.co, &push.n.to_string()).unwrap().status, approval::Status::Approved);

    let posted = link.ask(json!({ "op": "post", "company": "me/kitsune", "channel": "general", "text": "Who can look at the failing build?", "thread": null })).unwrap();
    assert!(posted["ok"].is_object(), "{posted}");
    let posts = link.ask(json!({ "op": "posts", "company": "me/kitsune", "channel": "general", "limit": 10 })).unwrap()["ok"].clone();
    assert!(posts.as_array().unwrap().iter().any(|post| post["text"] == "Who can look at the failing build?" && post["by"] == "you"), "{posts}");

    // Again later, with no code: the paired key is enough.
    drop(link);
    let mut again = connect(&phone, qr.at, &qr.key, None).expect("a paired phone connects");
    assert!(again.ask(json!({ "op": "tasks", "company": "me/kitsune" })).unwrap()["ok"].is_array());
}

#[test]
fn a_used_expired_or_wrong_code_and_an_unknown_phone_are_refused() {
    let fixture = fixture(true);
    let (_link, qr) = pair(&fixture, &Phone::new());
    // Used: a second phone with the same code gets no answer at all.
    assert!(connect(&Phone::new(), qr.at, &qr.key, Some(&qr.token)).and_then(|mut link| link.ask(json!({ "op": "needs" }))).is_none());
    assert_eq!(paired(&fixture).len(), 1);

    // Unknown and no code.
    std::thread::sleep(Duration::from_millis(1100));
    assert!(connect(&Phone::new(), qr.at, &qr.key, None).and_then(|mut link| link.ask(json!({ "op": "needs" }))).is_none());

    // A wrong code cancels the code shown: the right one no longer works.
    std::thread::sleep(Duration::from_millis(2100));
    let (uri, _) = fixture.listener.show_code().unwrap();
    let right = scan(&uri);
    assert!(connect(&Phone::new(), qr.at, &qr.key, Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")).and_then(|mut link| link.ask(json!({ "op": "needs" }))).is_none());
    assert!(!fixture.listener.code_shown());
    std::thread::sleep(Duration::from_millis(4100));
    assert!(connect(&Phone::new(), right.at, &right.key, Some(&right.token)).and_then(|mut link| link.ask(json!({ "op": "needs" }))).is_none());
    assert_eq!(paired(&fixture).len(), 1);

    // A phone that doesn't know this Mac's key can't even finish the handshake.
    std::thread::sleep(Duration::from_millis(8100));
    assert!(connect(&Phone::new(), qr.at, &[7u8; 32], None).is_none());
}

#[test]
fn a_code_that_ran_out_pairs_nobody() {
    let fixture = fixture(true);
    let (uri, _) = fixture.listener.show_code_for(Duration::from_millis(300)).unwrap();
    let qr = scan(&uri);
    std::thread::sleep(Duration::from_millis(400));
    assert!(!fixture.listener.code_shown());
    assert!(connect(&Phone::new(), qr.at, &qr.key, Some(&qr.token)).and_then(|mut link| link.ask(json!({ "op": "needs" }))).is_none());
    assert!(paired(&fixture).is_empty());
}

#[test]
fn a_replayed_first_message_changes_nothing() {
    let fixture = fixture(true);
    let (uri, _) = fixture.listener.show_code().unwrap();
    let qr = scan(&uri);
    let phone = Phone::new();
    // Someone on the network captured the phone's first message and sends it themselves: the
    // Mac answers the handshake, but without the phone's ephemeral key nothing follows, so
    // nothing is paired and the code still works.
    let (_, first) = first_message(&phone, &qr.key, &Hello { name: "Test phone".into(), token: Some(qr.token.clone()) });
    for _ in 0..2 {
        let mut socket = open(qr.at).unwrap();
        socket.send(Message::binary(first.clone())).unwrap();
        assert!(read(&mut socket).is_some(), "the handshake is answered");
        socket.send(Message::binary(vec![0u8; 64])).unwrap();
        assert!(read(&mut socket).is_none());
        // Each counts as a failure from that address, which then waits a moment.
        std::thread::sleep(Duration::from_millis(1100));
    }
    assert!(paired(&fixture).is_empty());
    assert!(fixture.listener.code_shown());
    std::thread::sleep(Duration::from_millis(2100));
    let mut link = connect(&phone, qr.at, &qr.key, Some(&qr.token)).unwrap();
    assert!(link.ask(json!({ "op": "needs" })).unwrap()["ok"].is_array());
    assert_eq!(paired(&fixture).len(), 1);
}

#[test]
fn signing_out_ends_the_link_now_and_for_good() {
    let fixture = fixture(true);
    let phone = Phone::new();
    let (mut link, qr) = pair(&fixture, &phone);
    assert_eq!(fixture.listener.connected(), vec![store::hex(&phone.public)]);
    assert!(fixture.listener.sign_out(&store::hex(&phone.public)).unwrap());
    assert!(link.ask(json!({ "op": "needs" })).is_none(), "its open connection is cut");
    assert!(fixture.listener.connected().is_empty());
    assert!(connect(&phone, qr.at, &qr.key, None).and_then(|mut link| link.ask(json!({ "op": "needs" }))).is_none());
    assert!(paired(&fixture).is_empty());
}

#[test]
fn terminal_input_and_anything_unlisted_is_refused() {
    let fixture = fixture(true);
    let (mut link, _) = pair(&fixture, &Phone::new());
    for request in [
        json!({ "op": "input", "session": 1, "text": "rm -rf ~\r" }),
        json!({ "op": "inject", "session": 1, "bytes": "ls\r" }),
        json!({ "op": "read_file", "path": "/etc/hosts" }),
        json!({ "op": "allow_folder", "company": "me/kitsune", "n": 1 }),
        json!({ "op": "set", "key": "language", "value": "ko" }),
    ] {
        let reply = link.ask(request.clone()).unwrap();
        assert!(reply["ok"].is_null(), "{request}: {reply}");
        assert_eq!(reply["error"], "That isn't something a phone can ask.");
    }
    // Always allow isn't something a phone can do either, even naming a real request.
    let push = command(&fixture.co, "git push");
    let reply = link.ask(json!({ "op": "allow_command", "company": "me/kitsune", "n": push.n, "hash": "", "always": true })).unwrap();
    assert!(reply["error"].is_string());
    assert_eq!(approval::get(&fixture.co, &push.n.to_string()).unwrap().status, approval::Status::Pending);
}

#[test]
fn an_oversized_frame_or_a_request_in_pieces_ends_the_link() {
    let fixture = fixture(true);
    let phone = Phone::new();
    let (mut link, qr) = pair(&fixture, &phone);
    // Larger than a Noise message can be: the WebSocket refuses it before any decryption.
    let _ = link.socket.send(Message::binary(vec![0u8; proto::MAX_NOISE + 1024]));
    assert!(read(&mut link.socket).is_none());

    let mut link = connect(&phone, qr.at, &qr.key, None).unwrap();
    let mut piece = vec![proto::MORE];
    piece.extend_from_slice(br#"{"id":1,"#);
    assert!(link.send_raw(&piece));
    assert!(link.reply().is_none());
    std::thread::sleep(Duration::from_millis(1100));

    // A request too long for one piece of the protocol is answered with why.
    let mut link = connect(&phone, qr.at, &qr.key, None).unwrap();
    // Too long to be read at all, so its id isn't either: the answer carries 0.
    let mut plain = vec![proto::LAST];
    plain.extend_from_slice(&serde_json::to_vec(&json!({ "id": 5, "request": { "op": "post", "company": "me/kitsune", "channel": "general", "text": "x".repeat(proto::MAX_REQUEST), "thread": null } })).unwrap());
    assert!(link.send_raw(&plain));
    let reply = link.reply().unwrap();
    assert_eq!(reply, json!({ "id": 0, "error": "That request is too long." }));
    assert!(link.ask(json!({ "op": "needs" })).unwrap()["ok"].is_array(), "the link goes on");
}

#[test]
fn the_terminal_listener_serves_paired_phones_and_never_pairs() {
    let fixture = fixture(false);
    assert!(fixture.listener.show_code().is_err());
    let phone = Phone::new();
    let key = store::unhex32(&fixture.listener.mac_key()).unwrap();
    let at = fixture.listener.bound()[0];
    assert!(connect(&phone, at, &key, Some("AAAA")).and_then(|mut link| link.ask(json!({ "op": "needs" }))).is_none());
    std::thread::sleep(Duration::from_millis(1100));
    store::Phones::in_dir(&fixture.dir).add(&phone.public.clone().try_into().unwrap(), "Test phone").unwrap();
    let mut link = connect(&phone, at, &key, None).unwrap();
    assert!(link.ask(json!({ "op": "needs" })).unwrap()["ok"].is_array());
    // Signed out from the app (another process) while connected: cut off within a moment.
    store::Phones::in_dir(&fixture.dir).remove(&store::hex(&phone.public)).unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    assert!(link.ask(json!({ "op": "needs" })).is_none());
}
