//! The listener phones connect to. Off until a phone is paired (or a code is shown); bound to
//! this Mac's private LAN and Tailscale addresses only, on [`proto::PORT`]. See docs/BRIDGE.md.
//!
//! A connection goes: WebSocket upgrade, Noise IK handshake (the phone proves its static key,
//! the Mac proves the key the phone pinned), then the phone's first request. Only that first
//! request, which a replayed handshake can't produce, makes the connection count: a new phone
//! is paired then (its code burned), and a known one is let in. Until then nothing is read or
//! changed, and anything wrong ends the connection with no answer.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use loomfox_host::actions::Env;
use tungstenite::Message;
use tungstenite::protocol::WebSocketConfig;

use crate::pairing::{self, Offer, Refused};
use crate::proto::{self, Hello, Reply};
use crate::store::{self, MacKey, Phones};
use crate::Service;

/// Connections at once, and of those, ones not yet past the handshake.
pub const MAX_CONNECTIONS: usize = 16;
pub const MAX_UNPROVEN: usize = 4;

/// Bytes a connection may send before it has proved itself (the HTTP upgrade and the
/// handshake), and how long it has to do so.
pub const PROVE_BYTES: usize = 32 * 1024;
pub const PROVE_WITHIN: Duration = Duration::from_secs(10);

/// A connected phone with nothing to ask for this long is let go (it reconnects).
pub const IDLE: Duration = Duration::from_secs(10 * 60);

/// Requests a phone may make in [`BURST_WINDOW`].
pub const BURST: usize = 60;
pub const BURST_WINDOW: Duration = Duration::from_secs(10);

/// The longest an address waits after failing, doubling from a second.
pub const MAX_BACKOFF: Duration = Duration::from_secs(5 * 60);

/// How often the listener re-reads the paired phones, so one signed out elsewhere (another
/// Loomfox process) is cut off too.
const WATCH_EVERY: Duration = Duration::from_millis(500);

/// What to listen with.
#[derive(Clone, Debug)]
pub struct Config {
    /// The folder of globes.
    pub root: PathBuf,
    /// Where the Mac's key and the paired phones are kept ([`store::dir`]).
    pub dir: PathBuf,
    /// The addresses to bind ([`addresses`]).
    pub addrs: Vec<IpAddr>,
    pub port: u16,
    /// Whether codes may be shown: the app's listener only. `loomfox bridge --listen` serves
    /// phones already paired and never pairs one.
    pub pairing: bool,
    /// Whether to follow the Mac's addresses as its networks change (joining Wi-Fi after
    /// launch, a new address, Tailscale coming up): every few seconds new ones are bound and
    /// gone ones dropped. Off in tests, which bind loopback.
    pub follow_network: bool,
}

/// How often a listener that follows the network looks at the Mac's addresses.
const ADDRESSES_EVERY: Duration = Duration::from_secs(5);

/// A running listener. Dropping it stops it and ends every connection.
pub struct Listener {
    shared: Arc<Shared>,
    watcher: Option<std::thread::JoinHandle<()>>,
}

struct Live {
    id: u64,
    stream: TcpStream,
}

struct Shared {
    key: MacKey,
    phones: Phones,
    pairing: bool,
    port: u16,
    follow_network: bool,
    /// The addresses listened on now, and their accept loops.
    bound: Mutex<Vec<SocketAddr>>,
    accepting: Mutex<Vec<std::thread::JoinHandle<()>>>,
    offer: Mutex<Option<Offer>>,
    live: Mutex<HashMap<[u8; 32], Vec<Live>>>,
    stop: AtomicBool,
    connections: AtomicUsize,
    unproven: AtomicUsize,
    next_id: AtomicU64,
    backoff: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    /// One phone action at a time.
    acting: Mutex<()>,
    answer: Box<dyn Fn(proto::Request) -> Result<serde_json::Value, String> + Send + Sync>,
}

impl Listener {
    /// Binds `config.addrs` and starts serving. Fails when none can be bound: another Loomfox
    /// is listening already, or (unless it follows the network, and waits for one) there is no
    /// LAN or Tailscale address.
    pub fn start<E: Env + Send + Sync + 'static>(config: Config, env: E) -> Result<Self, String> {
        let key = MacKey::load_or_make(&config.dir)?;
        let phones = Phones::in_dir(&config.dir);
        phones.list()?;
        let service = Service::new(config.root.clone(), env);
        let shared = Arc::new(Shared {
            key,
            phones,
            pairing: config.pairing,
            port: config.port,
            follow_network: config.follow_network,
            bound: Mutex::new(Vec::new()),
            accepting: Mutex::new(Vec::new()),
            offer: Mutex::new(None),
            live: Mutex::new(HashMap::new()),
            stop: AtomicBool::new(false),
            connections: AtomicUsize::new(0),
            unproven: AtomicUsize::new(0),
            next_id: AtomicU64::new(0),
            backoff: Mutex::new(HashMap::new()),
            acting: Mutex::new(()),
            answer: Box::new(move |request| proto::answer(&service, request)),
        });
        let errors: Vec<String> = config.addrs.iter().filter_map(|ip| bind(&shared, *ip).err().map(|error| format!("{ip}: {error}"))).collect();
        if shared.bound_now().is_empty() && (!errors.is_empty() || !config.follow_network) {
            shared.stop.store(true, Ordering::SeqCst);
            return Err(if errors.is_empty() {
                "This Mac has no Wi-Fi or Tailscale address for a phone to reach.".into()
            } else {
                format!("Loomfox couldn't listen for your phone ({}).", errors.join("; "))
            });
        }
        let watching = shared.clone();
        let watcher = Some(std::thread::spawn(move || watch(&watching)));
        Ok(Self { shared, watcher })
    }

    /// The addresses it listens on now.
    pub fn bound(&self) -> Vec<SocketAddr> {
        self.shared.bound_now()
    }

    /// The Mac's public key, hex (what a phone pins).
    pub fn mac_key(&self) -> String {
        store::hex(&self.shared.key.public)
    }

    /// Shows a new code (replacing any shown): the QR code's text and when it runs out.
    pub fn show_code(&self) -> Result<(String, Instant), String> {
        self.show_code_for(pairing::LIFETIME)
    }

    /// [`Listener::show_code`] with a code that lasts `lifetime` (tests: one that runs out).
    #[doc(hidden)]
    pub fn show_code_for(&self, lifetime: Duration) -> Result<(String, Instant), String> {
        if !self.shared.pairing {
            return Err("Pair a phone from Settings › Phones in the Loomfox app.".into());
        }
        let bound = self.shared.bound_now();
        if bound.is_empty() {
            return Err("This Mac has no Wi-Fi or Tailscale address for a phone to reach. Join a network, then show a code.".into());
        }
        let offer = Offer::new_for(Instant::now(), lifetime)?;
        let uri = offer.uri(&self.shared.key.public, &bound);
        let expires = offer.expires();
        *self.shared.offer.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(offer);
        Ok((uri, expires))
    }

    /// Cancels the code shown, if any.
    pub fn cancel_code(&self) {
        *self.shared.offer.lock().unwrap_or_else(|poison| poison.into_inner()) = None;
    }

    /// Whether a code is shown and still works.
    pub fn code_shown(&self) -> bool {
        self.shared.offer.lock().unwrap_or_else(|poison| poison.into_inner()).as_ref().is_some_and(|offer| offer.expires() > Instant::now())
    }

    /// Signs out the phone with key `key` (hex): it is forgotten and its connections end now.
    pub fn sign_out(&self, key: &str) -> Result<bool, String> {
        let removed = self.shared.phones.remove(key)?;
        if let Some(key) = store::unhex32(key) {
            self.shared.cut(&key);
        }
        Ok(removed)
    }

    /// The keys (hex) of the phones connected now.
    pub fn connected(&self) -> Vec<String> {
        self.shared.live.lock().unwrap_or_else(|poison| poison.into_inner()).iter().filter(|(_, live)| !live.is_empty()).map(|(key, _)| store::hex(key)).collect()
    }

    /// The paired phones.
    pub fn phones(&self) -> Result<Vec<store::Phone>, String> {
        self.shared.phones.list()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let all: Vec<[u8; 32]> = self.shared.live.lock().unwrap_or_else(|poison| poison.into_inner()).keys().copied().collect();
        for key in all {
            self.shared.cut(&key);
        }
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
        let accepting: Vec<_> = self.shared.accepting.lock().unwrap_or_else(|poison| poison.into_inner()).drain(..).collect();
        for thread in accepting {
            let _ = thread.join();
        }
    }
}

/// Listens on `ip` too.
fn bind(shared: &Arc<Shared>, ip: IpAddr) -> std::io::Result<()> {
    let listener = TcpListener::bind(SocketAddr::new(ip, shared.port))?;
    listener.set_nonblocking(true)?;
    let at = listener.local_addr()?;
    shared.bound.lock().unwrap_or_else(|poison| poison.into_inner()).push(at);
    let accepting = shared.clone();
    let thread = std::thread::spawn(move || accept_loop(&accepting, &listener, at));
    shared.accepting.lock().unwrap_or_else(|poison| poison.into_inner()).push(thread);
    Ok(())
}

impl Shared {
    fn bound_now(&self) -> Vec<SocketAddr> {
        self.bound.lock().unwrap_or_else(|poison| poison.into_inner()).clone()
    }

    /// Ends every connection of the phone with `key`.
    fn cut(&self, key: &[u8; 32]) {
        let gone = self.live.lock().unwrap_or_else(|poison| poison.into_inner()).remove(key).unwrap_or_default();
        for live in gone {
            let _ = live.stream.shutdown(Shutdown::Both);
        }
    }

    fn forget(&self, key: &[u8; 32], id: u64) {
        let mut live = self.live.lock().unwrap_or_else(|poison| poison.into_inner());
        if let Some(list) = live.get_mut(key) {
            list.retain(|each| each.id != id);
            if list.is_empty() {
                live.remove(key);
            }
        }
    }

    fn waiting(&self, ip: IpAddr) -> bool {
        self.backoff.lock().unwrap_or_else(|poison| poison.into_inner()).get(&ip).is_some_and(|(_, until)| Instant::now() < *until)
    }

    fn failed(&self, ip: IpAddr) {
        let mut backoff = self.backoff.lock().unwrap_or_else(|poison| poison.into_inner());
        let now = Instant::now();
        backoff.retain(|_, (_, until)| *until + MAX_BACKOFF > now);
        let entry = backoff.entry(ip).or_insert((0, now));
        entry.0 = entry.0.saturating_add(1);
        let wait = Duration::from_secs(1u64 << (entry.0 - 1).min(9)).min(MAX_BACKOFF);
        entry.1 = now + wait;
    }
}

fn accept_loop(shared: &Arc<Shared>, listener: &TcpListener, at: SocketAddr) {
    // Until stopped, or until its address is gone from the Mac.
    while !shared.stop.load(Ordering::SeqCst) && shared.bound_now().contains(&at) {
        match listener.accept() {
            Ok((stream, peer)) => {
                let ip = peer.ip();
                if shared.waiting(ip)
                    || shared.connections.load(Ordering::SeqCst) >= MAX_CONNECTIONS
                    || shared.unproven.load(Ordering::SeqCst) >= MAX_UNPROVEN
                {
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                }
                shared.connections.fetch_add(1, Ordering::SeqCst);
                shared.unproven.fetch_add(1, Ordering::SeqCst);
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let mut proven = false;
                    if serve(&shared, stream, peer, &mut proven).is_err() && !proven {
                        shared.failed(ip);
                    }
                    if !proven {
                        shared.unproven.fetch_sub(1, Ordering::SeqCst);
                    }
                    shared.connections.fetch_sub(1, Ordering::SeqCst);
                });
            },
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// Cuts off phones signed out elsewhere and, when it follows the network, keeps the bound
/// addresses in step with the Mac's.
fn watch(shared: &Arc<Shared>) {
    let mut last = Instant::now();
    let mut looked = Instant::now();
    while !shared.stop.load(Ordering::SeqCst) {
        // Short sleeps, so stopping never waits long.
        std::thread::sleep(Duration::from_millis(50));
        if shared.follow_network && looked.elapsed() >= ADDRESSES_EVERY {
            looked = Instant::now();
            follow(shared);
        }
        if last.elapsed() < WATCH_EVERY {
            continue;
        }
        last = Instant::now();
        // A list that can't be read cuts nobody off here; requests are refused meanwhile.
        let Ok(phones) = shared.phones.list() else { continue };
        let keys: Vec<[u8; 32]> = shared.live.lock().unwrap_or_else(|poison| poison.into_inner()).keys().copied().collect();
        for key in keys {
            let hex = store::hex(&key);
            if !phones.iter().any(|phone| phone.key == hex) {
                shared.cut(&key);
            }
        }
    }
}

/// Binds the Mac's new addresses and drops the ones it no longer has.
fn follow(shared: &Arc<Shared>) {
    let now = addresses();
    shared.bound.lock().unwrap_or_else(|poison| poison.into_inner()).retain(|at| now.contains(&at.ip()));
    let bound: Vec<IpAddr> = shared.bound_now().iter().map(SocketAddr::ip).collect();
    for ip in now.into_iter().filter(|ip| !bound.contains(ip)) {
        let _ = bind(shared, ip);
    }
    // Loops whose address went have ended: let them go.
    shared.accepting.lock().unwrap_or_else(|poison| poison.into_inner()).retain(|thread| !thread.is_finished());
}

/// A TCP stream that, until lifted, refuses to read more than a budget or past a deadline.
struct Capped {
    stream: TcpStream,
    budget: Option<(usize, Instant)>,
}

impl Read for Capped {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let Some((left, deadline)) = self.budget else { return self.stream.read(buf) };
        if left == 0 || Instant::now() >= deadline {
            return Err(std::io::Error::other("too much or too slow before the handshake"));
        }
        let take = buf.len().min(left);
        let n = self.stream.read(&mut buf[..take])?;
        self.budget = Some((left - n, deadline));
        Ok(n)
    }
}

impl Write for Capped {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

type Socket = tungstenite::WebSocket<Capped>;

fn read_binary(socket: &mut Socket) -> Result<Vec<u8>, String> {
    loop {
        match socket.read().map_err(|error| error.to_string())? {
            Message::Binary(bytes) => return Ok(bytes.to_vec()),
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => return Err("not a binary message".into()),
        }
    }
}

fn send_binary(socket: &mut Socket, bytes: Vec<u8>) -> Result<(), String> {
    socket.send(Message::binary(bytes)).map_err(|error| error.to_string())
}

/// What the phone's first message proved.
enum Who {
    Paired,
    /// A new phone with the token it sent.
    Pairing(String),
}

fn serve(shared: &Shared, stream: TcpStream, peer: SocketAddr, proven: &mut bool) -> Result<(), String> {
    // Accepted from a non-blocking listener, it is non-blocking itself on macOS.
    stream.set_nonblocking(false).map_err(|error| error.to_string())?;
    let _ = stream.set_nodelay(true);
    stream.set_read_timeout(Some(Duration::from_secs(5))).map_err(|error| error.to_string())?;
    stream.set_write_timeout(Some(Duration::from_secs(10))).map_err(|error| error.to_string())?;
    let control = stream.try_clone().map_err(|error| error.to_string())?;
    let capped = Capped { stream, budget: Some((PROVE_BYTES, Instant::now() + PROVE_WITHIN)) };
    let config = WebSocketConfig::default().max_message_size(Some(proto::MAX_NOISE)).max_frame_size(Some(proto::MAX_NOISE));
    let mut socket = tungstenite::accept_with_config(capped, Some(config)).map_err(|error| error.to_string())?;

    // The handshake's first message: e, es, s, ss, and the phone's hello.
    let first = read_binary(&mut socket)?;
    let mut noise = snow::Builder::new(proto::NOISE.parse().map_err(|_| "pattern")?)
        .local_private_key(&shared.key.private)
        .map_err(|error| error.to_string())?
        .prologue(proto::PROLOGUE)
        .map_err(|error| error.to_string())?
        .build_responder()
        .map_err(|error| error.to_string())?;
    let mut buf = vec![0u8; proto::MAX_NOISE];
    let n = noise.read_message(&first, &mut buf).map_err(|_| "not for this Mac")?;
    let hello: Hello = serde_json::from_slice(&buf[..n]).map_err(|_| "no hello")?;
    let phone: [u8; 32] = noise.get_remote_static().and_then(|key| key.try_into().ok()).ok_or("no phone key")?;
    let who = if shared.phones.find(&phone).is_some() {
        Who::Paired
    } else {
        let token = hello.token.clone().filter(|_| shared.pairing).ok_or("an unknown phone")?;
        let mut offer = shared.offer.lock().unwrap_or_else(|poison| poison.into_inner());
        match pairing::check(&mut offer, &token, Instant::now()) {
            Ok(()) => Who::Pairing(token),
            Err(Refused::Wrong) => return Err("a wrong code (cancelled)".into()),
            Err(_) => return Err("no code".into()),
        }
    };

    // The second: e, ee, se. Then the phone must send a request, which only the holder of the
    // first message's ephemeral key can.
    let n = noise.write_message(&[], &mut buf).map_err(|error| error.to_string())?;
    send_binary(&mut socket, buf[..n].to_vec())?;
    let mut noise = noise.into_transport_mode().map_err(|error| error.to_string())?;
    let mut request = read_request(&mut socket, &mut noise, &mut buf)?;

    if let Who::Pairing(token) = who {
        let burned = pairing::burn(&mut shared.offer.lock().unwrap_or_else(|poison| poison.into_inner()), &token, Instant::now());
        if !burned {
            return Err("the code was used or cancelled meanwhile".into());
        }
        shared.phones.add(&phone, &hello.name)?;
    }
    *proven = true;
    shared.unproven.fetch_sub(1, Ordering::SeqCst);
    socket.get_mut().budget = None;
    socket.get_ref().stream.set_read_timeout(Some(IDLE)).map_err(|error| error.to_string())?;
    let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
    shared.live.lock().unwrap_or_else(|poison| poison.into_inner()).entry(phone).or_default().push(Live { id, stream: control });
    shared.phones.seen(&phone, via(peer.ip()));

    let mut recent: std::collections::VecDeque<Instant> = std::collections::VecDeque::new();
    let result = loop {
        // Signed out (here or elsewhere) since: no more answers.
        if shared.phones.find(&phone).is_none() || shared.stop.load(Ordering::SeqCst) {
            break Ok(());
        }
        let now = Instant::now();
        recent.push_back(now);
        while recent.front().is_some_and(|at| now.duration_since(*at) > BURST_WINDOW) {
            recent.pop_front();
        }
        if recent.len() > BURST {
            break Err("too many requests".to_string());
        }
        let (id, asked) = request;
        let reply = match asked {
            Ok(asked) => {
                let _acting = shared.acting.lock().unwrap_or_else(|poison| poison.into_inner());
                match (shared.answer)(asked) {
                    Ok(value) => Reply::ok(id, value),
                    Err(error) => Reply::error(id, error),
                }
            },
            Err(error) => Reply::error(id, error),
        };
        if let Err(error) = send_reply(&mut socket, &mut noise, &mut buf, &reply) {
            break Err(error);
        }
        request = match read_request(&mut socket, &mut noise, &mut buf) {
            Ok(request) => request,
            Err(error) => break Err(error),
        };
    };
    shared.forget(&phone, id);
    let _ = socket.close(None);
    result.or(Ok(()))
}

/// The next request and its id: Err ends the connection (it can't be read, it isn't Noise, it
/// is in pieces); an inner Err is a request refused, answered with why.
fn read_request(socket: &mut Socket, noise: &mut snow::TransportState, buf: &mut [u8]) -> Result<(u32, Result<proto::Request, String>), String> {
    let message = read_binary(socket)?;
    let n = noise.read_message(&message, buf).map_err(|_| "not this connection's")?;
    match buf[..n].split_first() {
        Some((&proto::LAST, json)) => Ok(proto::read_call(json)),
        _ => Err("a request must come in one piece".into()),
    }
}

fn send_reply(socket: &mut Socket, noise: &mut snow::TransportState, buf: &mut [u8], reply: &Reply) -> Result<(), String> {
    let mut json = serde_json::to_vec(reply).map_err(|error| error.to_string())?;
    if json.len() > proto::MAX_REPLY {
        json = serde_json::to_vec(&Reply::error(reply.id, "That answer is too long for a phone.")).map_err(|error| error.to_string())?;
    }
    for piece in proto::pieces(&json) {
        let n = noise.write_message(&piece, buf).map_err(|error| error.to_string())?;
        send_binary(socket, buf[..n].to_vec())?;
    }
    Ok(())
}

/// How a phone at `ip` reached this Mac, for Settings › Phones.
pub fn via(ip: IpAddr) -> &'static str {
    if is_tailscale(ip) { "Tailscale" } else { "Wi-Fi" }
}

fn is_tailscale(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 100 && (64..128).contains(&b)
        },
        IpAddr::V6(v6) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

/// The addresses a phone can reach this Mac at: private LAN (IPv4) and Tailscale. Never a
/// public or loopback address. Tailscale's IPv4 range is also carriers' shared NAT range, so
/// an address there counts only on Tailscale's own interface (a `utun` on macOS, `tailscale0`
/// elsewhere).
pub fn addresses() -> Vec<IpAddr> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else { return Vec::new() };
    let mut out: Vec<IpAddr> = interfaces
        .into_iter()
        .filter(|interface| !interface.is_loopback())
        .filter_map(|interface| {
            let ip = interface.ip();
            // Windows names it "Tailscale".
            let name = interface.name.to_lowercase();
            let tailscale_if = name.starts_with("utun") || name.starts_with("tailscale");
            let ok = match ip {
                IpAddr::V4(v4) if v4.is_private() => true,
                IpAddr::V4(_) => is_tailscale(ip) && tailscale_if,
                IpAddr::V6(_) => is_tailscale(ip),
            };
            ok.then_some(ip)
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailscale_and_wifi_are_told_apart() {
        assert_eq!(via("100.101.102.103".parse().unwrap()), "Tailscale");
        assert_eq!(via("fd7a:115c:a1e0::1".parse().unwrap()), "Tailscale");
        assert_eq!(via("192.168.1.4".parse().unwrap()), "Wi-Fi");
        assert_eq!(via("100.128.0.1".parse().unwrap()), "Wi-Fi");
        assert!(addresses().iter().all(|ip| !ip.is_loopback()));
    }
}
