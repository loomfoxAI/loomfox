//! The listener phones connect to. Off until a phone is paired (or a code is shown); bound to
//! this Mac's private LAN and Tailscale addresses only, on [`proto::PORT`]. See docs/BRIDGE.md.
//!
//! A connection goes: WebSocket upgrade, Noise IK handshake (the phone proves its static key,
//! the Mac proves the key the phone pinned), then the phone's first request. Only that first
//! request, which a replayed handshake can't produce, makes the connection count: a new phone
//! is paired then (its code burned), and a known one is let in. Until then nothing is changed
//! (a wrong code doesn't even cancel the one shown), and anything wrong ends the
//! connection with no answer.
//!
//! A connection on a tailnet address is let as far as the upgrade only when Tailscale names the
//! device it comes from as yours: this computer's Tailscale user, with no tags ([`Gate`]). Any
//! other is closed before the upgrade and costs its address a wait, as a failed handshake does.
//!
//! One listener per state folder, whoever starts first: the app, or the phone helper that keeps
//! it while the app is closed ([`crate::helper`]). [`Listener::start`] takes the state folder's
//! `phone-listener.lock` for the listener's life and fails with [`ANOTHER`] while another
//! process holds it.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use loomfox_host::actions::Env;
use tungstenite::Message;
use tungstenite::protocol::WebSocketConfig;

use crate::pairing::{self, Offer};
use crate::tailscale::{self, Answer, Owners, Tailnet};
use crate::proto::{self, Hello, Reply};
use crate::store::{self, MacKey, Store};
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

/// Requests a phone may make in [`BURST_WINDOW`], over all its connections together.
pub const BURST: usize = 60;
pub const BURST_WINDOW: Duration = Duration::from_secs(10);

/// Connections at once from one phone. A new one past this ends the phone's oldest: a phone
/// moving between Wi-Fi and Tailscale leaves connections behind that would otherwise lock it
/// out until they idle out.
pub const MAX_PER_PHONE: usize = 2;

/// The longest an address waits after failing, doubling from a second.
pub const MAX_BACKOFF: Duration = Duration::from_secs(5 * 60);

/// What [`Listener::start`] says while another process (the app or the phone helper) listens
/// for this state folder's phones.
pub const ANOTHER: &str = "Another Loomfox is already listening for your phones.";

/// The lock file, in the state folder beside `bridge/`, held by the one process that listens.
pub const LOCK_FILE: &str = "phone-listener.lock";

/// How often a listener asks Tailscale how it stands ([`Config::tailnet`]).
const TAILNET_EVERY: Duration = Duration::from_secs(30);

/// How long what Tailscale said about who owns which device is trusted: a poll missed, and its
/// time limit, and a little more.
const OWNERS_FOR: Duration = Duration::from_secs(TAILNET_EVERY.as_secs() + tailscale::TIMEOUT.as_secs() + 5);

/// The least time between two asks for a device Tailscale didn't name, so a storm of
/// connections starts one `tailscale status` at most this often.
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(5);

/// How long a connection from a device Tailscale didn't name waits for its answer: well within
/// the 5 seconds a phone gives the handshake.
const ASK_WITHIN: Duration = Duration::from_secs(3);

/// Asks Tailscale how it stands and who owns which device ([`crate::tailscale::ask`]); it may
/// take seconds.
pub type AskTailnet = Arc<dyn Fn() -> Answer + Send + Sync>;

/// What to listen with.
#[derive(Clone)]
pub struct Config {
    /// The folder of globes.
    pub root: PathBuf,
    /// The Mac's key and the paired phones (shared with Settings › Phones).
    pub store: Arc<Store>,
    /// The addresses to bind ([`addresses`]).
    pub addrs: Vec<IpAddr>,
    pub port: u16,
    /// Whether to follow the Mac's addresses as its networks change (joining Wi-Fi after
    /// launch, a new address, Tailscale coming up): every few seconds new ones are bound and
    /// gone ones dropped. Off in tests, which bind loopback.
    pub follow_network: bool,
    /// How to ask Tailscale how it stands, at start and every half minute: a code names this
    /// computer's tailnet addresses (and its MagicDNS name) only while Tailscale says it is
    /// running, and a connection on a tailnet address is let in only from a device it names as
    /// yours (asked again, at most every few seconds, for one it doesn't name). None: never
    /// asked, no code names a tailnet route, and every connection on a tailnet address is
    /// refused.
    pub tailnet: Option<AskTailnet>,
    /// Tests only: called at named points of a connection ("pair", "act") so a test can make
    /// something happen right there.
    #[doc(hidden)]
    pub pause: Option<Pause>,
}

#[doc(hidden)]
pub type Pause = Arc<dyn Fn(&str) + Send + Sync>;

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config").field("root", &self.root).field("addrs", &self.addrs).field("port", &self.port).finish_non_exhaustive()
    }
}

/// How often a listener that follows the network looks at the Mac's addresses.
const ADDRESSES_EVERY: Duration = Duration::from_secs(5);

/// A running listener. Dropping it stops it and ends every connection.
pub struct Listener {
    shared: Arc<Shared>,
    watcher: Option<std::thread::JoinHandle<()>>,
    asking: Option<std::thread::JoinHandle<()>>,
    /// `phone-listener.lock`, held while it listens (None for a store in memory). A field of the
    /// listener, not of what its connections share, so it goes when the listener stops (after
    /// its addresses are let go), not when the last connection's thread ends.
    _lock: Option<std::fs::File>,
}

struct Live {
    id: u64,
    stream: TcpStream,
}

struct Shared {
    /// What Tailscale said last.
    tailnet: Mutex<Tailnet>,
    /// Who it said owns which tailnet device.
    gate: Gate,
    key: MacKey,
    /// The store's reset generation when this listener started (before it read its key): a
    /// pairing is written only while it is still the store's, so a listener that a reset by any
    /// process left with an old key pairs nothing ([`Store::add_if`]).
    generation: u64,
    /// This computer's name, as the pairing code tells the phone.
    name: String,
    phones: Arc<Store>,
    port: u16,
    follow_network: bool,
    /// The addresses listened on now, and their accept loops.
    bound: Mutex<Vec<SocketAddr>>,
    accepting: Mutex<Vec<std::thread::JoinHandle<()>>>,
    offer: Mutex<Option<Offer>>,
    live: Mutex<HashMap<[u8; 32], Vec<Live>>>,
    /// Connections not yet proven, so stopping can end them too.
    pending: Mutex<HashMap<u64, TcpStream>>,
    /// Each phone's recent requests, over all its connections.
    recent: Mutex<HashMap<[u8; 32], std::collections::VecDeque<Instant>>>,
    /// Set (with the offer cleared) under the offer's lock, so no phone is paired after.
    stop: AtomicBool,
    connections: AtomicUsize,
    unproven: AtomicUsize,
    next_id: AtomicU64,
    backoff: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    /// One phone action at a time, and none while a phone is being signed out.
    acting: Mutex<()>,
    /// Held through a pairing (stop check, burn, write), and by sign-out, reset and stopping,
    /// so none of those lands in the middle of one. Never taken by the UI thread's reads.
    pairing: Mutex<()>,
    /// Pairings that have burned their code and not yet finished writing the phone's record
    /// (raised under the offer's lock, so a code gone and this count never both read as idle).
    burned: AtomicUsize,
    pause: Option<Pause>,
    answer: Box<dyn Fn(proto::Request) -> Result<serde_json::Value, String> + Send + Sync>,
}

impl Listener {
    /// Binds `config.addrs` and starts serving. Fails when none can be bound: another Loomfox
    /// is listening already, or (unless it follows the network, and waits for one) there is no
    /// LAN or Tailscale address.
    pub fn start<E: Env + Send + Sync + 'static>(config: Config, env: E) -> Result<Self, String> {
        if let Some(ip) = config.addrs.iter().find(|ip| ip.is_unspecified()) {
            return Err(format!("Loomfox never listens on every address ({ip})."));
        }
        let lock = match config.store.dir().and_then(Path::parent) {
            Some(state) => {
                loomfox_host::private_files::prepare_dir(state).map_err(|error| format!("Loomfox couldn't listen for your phone ({}: {error}).", state.display()))?;
                let path = state.join(LOCK_FILE);
                match loomfox_host::local_socket::try_lock(&path) {
                    Ok(Some(file)) => Some(file),
                    Ok(None) => return Err(ANOTHER.into()),
                    Err(error) => return Err(format!("Loomfox couldn't listen for your phone ({}: {error}).", path.display())),
                }
            },
            None => None,
        };
        let answer = config.tailnet.as_ref().map_or(Answer { tailnet: Tailnet::Missing, owners: None }, |ask| ask());
        let gate = Gate::new(config.tailnet.clone());
        gate.learn(answer.owners);
        // Read before the key: a reset in between leaves this listener with a generation that has
        // moved, so it pairs nothing, rather than an old key it would pair with.
        let generation = config.store.generation()?;
        let key = config.store.mac_key()?;
        let phones = config.store.clone();
        let service = Service::new(config.root.clone(), env);
        let shared = Arc::new(Shared {
            tailnet: Mutex::new(answer.tailnet),
            gate,
            key,
            generation,
            name: pairing::computer_name(),
            phones,
            port: config.port,
            follow_network: config.follow_network,
            bound: Mutex::new(Vec::new()),
            accepting: Mutex::new(Vec::new()),
            offer: Mutex::new(None),
            live: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            recent: Mutex::new(HashMap::new()),
            stop: AtomicBool::new(false),
            connections: AtomicUsize::new(0),
            unproven: AtomicUsize::new(0),
            next_id: AtomicU64::new(0),
            backoff: Mutex::new(HashMap::new()),
            acting: Mutex::new(()),
            pairing: Mutex::new(()),
            burned: AtomicUsize::new(0),
            pause: config.pause,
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
        let asking = config.tailnet.map(|ask| {
            let shared = shared.clone();
            std::thread::spawn(move || ask_tailnet(&shared, &ask))
        });
        Ok(Self { shared, watcher, asking, _lock: lock })
    }

    /// The addresses it listens on now.
    pub fn bound(&self) -> Vec<SocketAddr> {
        self.shared.bound_now()
    }

    /// What Tailscale said last (asked at start and every half minute).
    pub fn tailnet(&self) -> Tailnet {
        self.shared.tailnet.lock().unwrap_or_else(|poison| poison.into_inner()).clone()
    }

    /// The routes a code shown now would name: addresses, then MagicDNS names (`name:port`).
    pub fn routes(&self) -> (Vec<SocketAddr>, Vec<String>) {
        routes(&self.shared.bound_now(), &self.tailnet())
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
        let bound = self.shared.bound_now();
        if bound.is_empty() {
            return Err("This Mac has no Wi-Fi or Tailscale address for a phone to reach. Join a network, then show a code.".into());
        }
        let tailnet = self.tailnet();
        let (addrs, hosts) = routes(&bound, &tailnet);
        if addrs.is_empty() {
            return Err("This Mac has no Wi-Fi or Tailscale address for a phone to reach. Join a network, then show a code.".into());
        }
        let offer = Offer::new_for(Instant::now(), lifetime)?;
        let uri = offer.uri_with(&self.shared.key.public, &self.shared.name, &addrs, &hosts);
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
        // Never waits: while the lock is held the code is being shown, cancelled or used, and
        // the next tick tells.
        match self.shared.offer.try_lock() {
            Ok(offer) => offer.as_ref().is_some_and(|offer| offer.expires() > Instant::now()),
            Err(std::sync::TryLockError::Poisoned(poison)) => poison.into_inner().as_ref().is_some_and(|offer| offer.expires() > Instant::now()),
            Err(std::sync::TryLockError::WouldBlock) => true,
        }
    }

    /// Signs out the phone with key `key` (hex): it is forgotten and its connections end now.
    /// Waits for an action it is taking to finish, and none starts after.
    pub fn sign_out(&self, key: &str) -> Result<bool, String> {
        let _pairing = self.shared.pairing.lock().unwrap_or_else(|poison| poison.into_inner());
        let _acting = self.shared.acting.lock().unwrap_or_else(|poison| poison.into_inner());
        // Its links end even when the change fails or may not last.
        let removed = self.shared.phones.remove(key);
        if let Some(key) = store::unhex32(key) {
            self.shared.cut(&key);
        }
        removed
    }

    /// Remove all phones: every phone is signed out and cut off, the record (tampered or not)
    /// deleted, and the Mac gets a new key the next time it listens.
    pub fn reset(&self) -> Result<(), String> {
        let _pairing = self.shared.pairing.lock().unwrap_or_else(|poison| poison.into_inner());
        let _acting = self.shared.acting.lock().unwrap_or_else(|poison| poison.into_inner());
        self.cancel_code();
        let reset = self.shared.phones.reset();
        let all: Vec<[u8; 32]> = self.shared.live.lock().unwrap_or_else(|poison| poison.into_inner()).keys().copied().collect();
        for key in all {
            self.shared.cut(&key);
        }
        reset
    }

    /// Ends the links of phones that are no longer in the list (removed by another process),
    /// reading the list under the pairing lock. It never writes to the store, so a phone that
    /// paired again meanwhile keeps its new record and its link.
    pub fn cut_unlisted(&self) {
        let _pairing = self.shared.pairing.lock().unwrap_or_else(|poison| poison.into_inner());
        let Ok(phones) = self.shared.phones.list() else { return };
        let live: Vec<[u8; 32]> = self.shared.live.lock().unwrap_or_else(|poison| poison.into_inner()).keys().copied().collect();
        for key in live {
            let hex = store::hex(&key);
            if !phones.iter().any(|phone| phone.key == hex) {
                self.shared.cut(&key);
            }
        }
    }

    /// Whether a phone is being paired now: it has used the code shown, and its record is not
    /// written yet. Stopping then would cut off a phone about to be paired. A connection that
    /// hasn't proved itself never counts.
    pub fn pairing(&self) -> bool {
        self.shared.burned.load(Ordering::SeqCst) > 0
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
        // Set first, so a pairing in progress refuses at its write instead of finishing; then
        // again under the pairing lock, which waits that pairing out.
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.pause("stopping");
        {
            let _pairing = self.shared.pairing.lock().unwrap_or_else(|poison| poison.into_inner());
            let mut offer = self.shared.offer.lock().unwrap_or_else(|poison| poison.into_inner());
            *offer = None;
            self.shared.stop.store(true, Ordering::SeqCst);
        }
        let pending: Vec<TcpStream> = self.shared.pending.lock().unwrap_or_else(|poison| poison.into_inner()).drain().map(|(_, stream)| stream).collect();
        for stream in pending {
            let _ = stream.shutdown(Shutdown::Both);
        }
        let all: Vec<[u8; 32]> = self.shared.live.lock().unwrap_or_else(|poison| poison.into_inner()).keys().copied().collect();
        for key in all {
            self.shared.cut(&key);
        }
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
        if let Some(asking) = self.asking.take() {
            let _ = asking.join();
        }
        let accepting: Vec<_> = self.shared.accepting.lock().unwrap_or_else(|poison| poison.into_inner()).drain(..).collect();
        for thread in accepting {
            let _ = thread.join();
        }
    }
}

/// Listens on `ip` too. Never on every address at once.
fn bind(shared: &Arc<Shared>, ip: IpAddr) -> std::io::Result<()> {
    if ip.is_unspecified() {
        return Err(std::io::Error::other("never every address"));
    }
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

    fn pause(&self, at: &str) {
        if let Some(pause) = &self.pause {
            pause(at);
        }
    }

    /// Counts a request from `phone`: false when it has made too many lately (over all its
    /// connections, so reconnecting doesn't reset it).
    fn allow_request(&self, phone: &[u8; 32]) -> bool {
        let now = Instant::now();
        let mut recent = self.recent.lock().unwrap_or_else(|poison| poison.into_inner());
        recent.retain(|_, times| times.back().is_some_and(|at| now.duration_since(*at) <= BURST_WINDOW));
        let times = recent.entry(*phone).or_default();
        while times.front().is_some_and(|at| now.duration_since(*at) > BURST_WINDOW) {
            times.pop_front();
        }
        if times.len() >= BURST {
            return false;
        }
        times.push_back(now);
        true
    }

    fn learn(&self, answer: Answer) {
        self.gate.learn(answer.owners);
        *self.tailnet.lock().unwrap_or_else(|poison| poison.into_inner()) = answer.tailnet;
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
                let Ok(control) = stream.try_clone() else { continue };
                shared.connections.fetch_add(1, Ordering::SeqCst);
                shared.unproven.fetch_add(1, Ordering::SeqCst);
                let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
                shared.pending.lock().unwrap_or_else(|poison| poison.into_inner()).insert(id, control);
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let mut proven = false;
                    // Stopped while it was being accepted: Drop may have looked at `pending`
                    // before it was added.
                    let result = if shared.stop.load(Ordering::SeqCst) { Err("stopped".into()) } else { serve(&shared, stream, peer, id, &mut proven) };
                    shared.pending.lock().unwrap_or_else(|poison| poison.into_inner()).remove(&id);
                    if result.is_err() && !proven {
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

/// When it follows the network, keeps the bound addresses in step with the Mac's. (Signing out
/// goes through [`Listener::sign_out`], which cuts the phone off; every request checks the list
/// again besides.)
fn watch(shared: &Arc<Shared>) {
    let mut looked = Instant::now();
    while !shared.stop.load(Ordering::SeqCst) {
        // Short sleeps, so stopping never waits long.
        std::thread::sleep(Duration::from_millis(50));
        if shared.follow_network && looked.elapsed() >= ADDRESSES_EVERY {
            looked = Instant::now();
            follow(shared);
        }
    }
}

/// Asks Tailscale how it stands every [`TAILNET_EVERY`] until the listener stops. The ask can take
/// seconds (it runs `tailscale status`), so it has a thread of its own.
fn ask_tailnet(shared: &Arc<Shared>, ask: &AskTailnet) {
    let mut asked = Instant::now();
    while !shared.stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(50));
        if asked.elapsed() >= TAILNET_EVERY {
            let now = ask();
            asked = Instant::now();
            shared.learn(now);
        }
    }
}

/// Who Tailscale said owns which tailnet device, and when; and the one ask that may run for a
/// device it didn't name.
struct Gate {
    ask: Option<AskTailnet>,
    owners: Mutex<Option<(Owners, Instant)>>,
    /// When a connection last asked; held while it waits, so only one asks at a time.
    asked: Mutex<Option<Instant>>,
}

impl Gate {
    fn new(ask: Option<AskTailnet>) -> Self {
        Self { ask, owners: Mutex::new(None), asked: Mutex::new(None) }
    }

    fn learn(&self, owners: Option<Owners>) {
        *self.owners.lock().unwrap_or_else(|poison| poison.into_inner()) = owners.map(|owners| (owners, Instant::now()));
    }

    /// What the last answer says about `ip`, while it is fresh: None when it is old or missing
    /// (Tailscale stopped, unknown, or never asked), or doesn't name `ip`.
    fn yours(&self, ip: IpAddr) -> Option<bool> {
        let owners = self.owners.lock().unwrap_or_else(|poison| poison.into_inner());
        owners.as_ref().filter(|(_, at)| at.elapsed() <= OWNERS_FOR).and_then(|(owners, _)| owners.yours(ip))
    }

    /// Whether a connection from `peer` to `local` may go on to the upgrade. Off the tailnet
    /// (both on the LAN) always; on it (either address in Tailscale's ranges) only from a device
    /// Tailscale names as yours. A device it doesn't name (or an answer that is old or missing)
    /// asks once more, unless one asked within [`ASK_AGAIN_AFTER`], and waits at most
    /// [`ASK_WITHIN`]. Returns what was asked, for the listener to keep.
    fn admits(&self, local: IpAddr, peer: IpAddr) -> (bool, Option<Answer>) {
        let (local, peer) = (local.to_canonical(), peer.to_canonical());
        if !is_tailscale(local) && !is_tailscale(peer) {
            return (true, None);
        }
        if let Some(yours) = self.yours(peer) {
            return (yours, None);
        }
        let Some(ask) = self.ask.clone() else { return (false, None) };
        let answer = {
            let mut asked = self.asked.lock().unwrap_or_else(|poison| poison.into_inner());
            if asked.is_some_and(|at| at.elapsed() < ASK_AGAIN_AFTER) {
                None
            } else {
                *asked = Some(Instant::now());
                // On a thread of its own: a `tailscale` that hangs is cut off at its own time
                // limit, and this connection gives up sooner.
                let (sent, got) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = sent.send(ask());
                });
                got.recv_timeout(ASK_WITHIN).ok()
            }
        };
        if let Some(answer) = &answer {
            self.learn(answer.owners.clone());
        }
        (self.yours(peer) == Some(true), answer)
    }
}

/// The routes a code names, from the addresses bound and what Tailscale says: every LAN
/// address, and the tailnet addresses (and the MagicDNS name, at the same port) only while
/// Tailscale says it is running and names that address as this computer's. An address comes
/// only from what is bound, never from Tailscale's answer.
pub fn routes(bound: &[SocketAddr], tailnet: &Tailnet) -> (Vec<SocketAddr>, Vec<String>) {
    let ours = match tailnet {
        Tailnet::Running { ips, .. } => ips.as_slice(),
        _ => &[],
    };
    let addrs: Vec<SocketAddr> = bound.iter().copied().filter(|at| !is_tailscale(at.ip()) || ours.contains(&at.ip())).collect();
    let tailnet_port = addrs.iter().find(|at| is_tailscale(at.ip())).map(SocketAddr::port);
    let hosts = match (tailnet, tailnet_port) {
        (Tailnet::Running { name: Some(name), .. }, Some(port)) => vec![format!("{name}:{port}")],
        _ => Vec::new(),
    };
    (addrs, hosts)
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

/// One pairing between its burn and its write: counted while it lives.
struct Burned<'a>(&'a AtomicUsize);

impl<'a> Burned<'a> {
    fn raise(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for Burned<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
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

fn serve(shared: &Shared, stream: TcpStream, peer: SocketAddr, id: u64, proven: &mut bool) -> Result<(), String> {
    // On the tailnet, only your own devices get as far as the upgrade.
    let local = stream.local_addr().map_err(|error| error.to_string())?;
    let (admitted, asked) = shared.gate.admits(local.ip(), peer.ip());
    if let Some(answer) = asked {
        *shared.tailnet.lock().unwrap_or_else(|poison| poison.into_inner()) = answer.tailnet;
    }
    if !admitted {
        return Err("not one of your devices on the tailnet".into());
    }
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
    // Only looked at here, never changed: a wrong code (a guess, a griefer on the Wi-Fi)
    // leaves the code shown working, and costs its address a wait.
    let who = if shared.phones.find(&phone).is_some() {
        Who::Paired
    } else {
        let token = hello.token.clone().ok_or("an unknown phone")?;
        let offer = shared.offer.lock().unwrap_or_else(|poison| poison.into_inner());
        pairing::check(&offer, &token, Instant::now()).map_err(|refused| format!("{refused:?}"))?;
        Who::Pairing(token)
    };

    // The second: e, ee, se. Then the phone must send a request, which only the holder of the
    // first message's ephemeral key can.
    let n = noise.write_message(&[], &mut buf).map_err(|error| error.to_string())?;
    send_binary(&mut socket, buf[..n].to_vec())?;
    let mut noise = noise.into_transport_mode().map_err(|error| error.to_string())?;
    let mut request = read_request(&mut socket, &mut noise, &mut buf)?;

    if let Who::Pairing(token) = who {
        shared.pause("pair");
        // The whole pairing under the pairing lock, which sign-out, reset and stopping take
        // too: none of them can land between the burn and the write.
        let _pairing = shared.pairing.lock().unwrap_or_else(|poison| poison.into_inner());
        // Stop check and burn under the offer's lock, held only briefly (the app reads the
        // offer every second): two phones with the same code can't both be paired. Counted as
        // pairing before the lock goes, until the record is written or refused.
        let burned;
        {
            let mut offer = shared.offer.lock().unwrap_or_else(|poison| poison.into_inner());
            if shared.stop.load(Ordering::SeqCst) {
                return Err("stopped".into());
            }
            if !pairing::burn(&mut offer, &token, Instant::now()) {
                return Err("the code was used or cancelled meanwhile".into());
            }
            burned = Burned::raise(&shared.burned);
        }
        shared.pause("burned");
        // Stop and resets (by any process) are checked again under the store's lock, right
        // before the write.
        let still = || !shared.stop.load(Ordering::SeqCst);
        let added = shared.phones.add_if(&phone, &hello.name, shared.generation, still);
        drop(burned);
        shared.pause("added");
        if added?.is_none() {
            return Err("stopped or reset meanwhile".into());
        }
    }
    if shared.stop.load(Ordering::SeqCst) {
        return Err("stopped".into());
    }
    {
        // None while it is over its requests; at most MAX_PER_PHONE each, newest kept.
        if !shared.allow_request(&phone) {
            return Err("too many requests".into());
        }
        let mut live = shared.live.lock().unwrap_or_else(|poison| poison.into_inner());
        let mine = live.entry(phone).or_default();
        while mine.len() >= MAX_PER_PHONE {
            let oldest = mine.remove(0);
            let _ = oldest.stream.shutdown(Shutdown::Both);
        }
        mine.push(Live { id, stream: control });
    }
    *proven = true;
    shared.unproven.fetch_sub(1, Ordering::SeqCst);
    shared.pending.lock().unwrap_or_else(|poison| poison.into_inner()).remove(&id);
    socket.get_mut().budget = None;
    let result = (|| {
        socket.get_ref().stream.set_read_timeout(Some(IDLE)).map_err(|error| error.to_string())?;
        shared.phones.seen(&phone, via(peer.ip()));
        let mut first = true;
        loop {
            if !std::mem::take(&mut first) && !shared.allow_request(&phone) {
                return Err("too many requests".to_string());
            }
            let (call, asked) = request;
            let reply = match asked {
                Ok(asked) => {
                    shared.pause("act");
                    // Under the lock sign_out takes, then checked: a phone signed out (here or
                    // elsewhere) or a listener stopped since the request came gets no answer.
                    let _acting = shared.acting.lock().unwrap_or_else(|poison| poison.into_inner());
                    if shared.stop.load(Ordering::SeqCst) || shared.phones.find(&phone).is_none() {
                        return Ok(());
                    }
                    // Signing itself out: only this phone's own key, never another's. It is
                    // forgotten here and now; the answer is the last this connection sends.
                    if matches!(asked, proto::Request::SignOut {}) {
                        let gone = shared.phones.remove(&store::hex(&phone));
                        let reply = match gone {
                            Ok(_) => Reply::ok(call, serde_json::Value::Null),
                            Err(error) => Reply::error(call, error),
                        };
                        send_reply(&mut socket, &mut noise, &mut buf, &reply)?;
                        // Its other connection (Wi-Fi and Tailscale) ends too.
                        shared.cut(&phone);
                        return Ok(());
                    }
                    // Its own push token, kept beside its record. Answered like any other
                    // request: the lock goes at the end of this arm, before the reply is sent.
                    let answered = match asked {
                        proto::Request::Alerts { token } => shared.phones.set_alert(&phone, token).map(|()| serde_json::Value::Null),
                        // Where this computer can be reached now, so a phone paired before
                        // Tailscale came up (or before this revision) learns its routes.
                        proto::Request::About {} => (shared.answer)(proto::Request::About {}).map(|mut about| {
                            let tailnet = shared.tailnet.lock().unwrap_or_else(|poison| poison.into_inner()).clone();
                            let (addrs, hosts) = routes(&shared.bound_now(), &tailnet);
                            about["routes"] = addrs.iter().map(ToString::to_string).chain(hosts).collect::<Vec<_>>().into();
                            about
                        }),
                        asked => (shared.answer)(asked),
                    };
                    match answered {
                        Ok(value) => Reply::ok(call, value),
                        Err(error) => Reply::error(call, error),
                    }
                },
                Err(error) => Reply::error(call, error),
            };
            send_reply(&mut socket, &mut noise, &mut buf, &reply)?;
            request = read_request(&mut socket, &mut noise, &mut buf)?;
        }
    })();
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
    pick(interfaces.into_iter().map(|interface| {
        let ip = interface.ip();
        (interface.name, ip)
    }))
}

/// [`addresses`] from a list of interfaces and their addresses.
pub fn pick(interfaces: impl IntoIterator<Item = (String, IpAddr)>) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = interfaces
        .into_iter()
        .filter(|(_, ip)| !ip.is_loopback() && !ip.is_unspecified())
        .filter_map(|(name, ip)| {
            // Windows names it "Tailscale".
            let name = name.to_lowercase();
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
        assert!(addresses().iter().all(|ip| !ip.is_loopback() && !ip.is_unspecified()));
    }

    #[test]
    fn never_every_address_loopback_or_public() {
        let interfaces = [
            ("en0", "0.0.0.0"),
            ("en0", "::"),
            ("lo0", "127.0.0.1"),
            ("lo0", "::1"),
            ("en0", "8.8.8.8"),
            ("en0", "2001:db8::1"),
            ("en0", "192.168.1.4"),
            ("en1", "10.0.0.7"),
            ("utun4", "100.101.102.103"),
            // Carriers' shared NAT on a cellular interface, not Tailscale.
            ("pdp_ip0", "100.70.1.2"),
            ("utun4", "fd7a:115c:a1e0::1"),
        ]
        .map(|(name, ip)| (name.to_string(), ip.parse::<IpAddr>().unwrap()));
        let picked = pick(interfaces);
        let want: Vec<IpAddr> = ["10.0.0.7", "100.101.102.103", "192.168.1.4", "fd7a:115c:a1e0::1"].map(|ip| ip.parse().unwrap()).to_vec();
        assert_eq!(picked, want);
        assert!(picked.iter().all(|ip| !ip.is_unspecified()));
    }

    /// This computer (100.101.102.103), your phone (100.64.0.2) and a tagged server (100.64.0.4).
    const TAILNET: &str = r#"{"BackendState":"Running","Self":{"UserID":7001,"TailscaleIPs":["100.101.102.103"]},"Peer":{
        "nodekey:a":{"UserID":7001,"TailscaleIPs":["100.64.0.2"]},
        "nodekey:b":{"UserID":9999,"Tags":["tag:server"],"TailscaleIPs":["100.64.0.4"]}}}"#;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    /// A gate whose asks are counted, each answering `answer` after `delay`.
    fn counted(answer: &'static str, delay: Duration) -> (Gate, Arc<AtomicUsize>) {
        let asks = Arc::new(AtomicUsize::new(0));
        let counting = asks.clone();
        let ask: AskTailnet = Arc::new(move || {
            counting.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(delay);
            tailscale::read(answer.as_bytes())
        });
        (Gate::new(Some(ask)), asks)
    }

    #[test]
    fn on_the_tailnet_only_your_own_devices_get_in() {
        let me = ip("100.101.102.103");
        let (gate, asks) = counted(TAILNET, Duration::ZERO);
        gate.learn(tailscale::read(TAILNET.as_bytes()).owners);
        assert!(gate.admits(me, ip("100.64.0.2")).0, "your phone");
        assert!(!gate.admits(me, ip("100.64.0.4")).0, "a tagged server");
        // Either end on the tailnet is enough: a server reaching the LAN address through this
        // computer, or a LAN address arriving on the tailnet one.
        assert!(!gate.admits(ip("192.168.1.4"), ip("100.64.0.4")).0);
        assert!(!gate.admits(me, ip("10.0.0.9")).0);
        assert!(gate.admits(ip("::ffff:100.101.102.103"), ip("::ffff:100.64.0.2")).0);
        // The LAN as before, never asking.
        assert!(gate.admits(ip("192.168.1.4"), ip("192.168.1.9")).0);
        assert_eq!(asks.load(Ordering::SeqCst), 1, "only the unnamed 10.0.0.9 asked");
    }

    #[test]
    fn unknown_stopped_or_never_asked_is_refused_on_the_tailnet_only() {
        let me = ip("100.101.102.103");
        let never = Gate::new(None);
        assert!(!never.admits(me, ip("100.64.0.2")).0);
        assert!(never.admits(ip("192.168.1.4"), ip("192.168.1.9")).0);
        for off in [r#"{"BackendState":"Stopped"}"#, "garbage"] {
            let (gate, _) = counted(off, Duration::ZERO);
            assert!(!gate.admits(me, ip("100.64.0.2")).0, "{off}");
            assert!(gate.admits(ip("192.168.1.4"), ip("192.168.1.9")).0, "{off}");
        }
        // A Tailscale that hangs costs a connection at most ASK_WITHIN, then refuses it.
        let (gate, _) = counted(TAILNET, Duration::from_secs(30));
        let started = Instant::now();
        assert!(!gate.admits(me, ip("100.64.0.2")).0);
        assert!(started.elapsed() < ASK_WITHIN + Duration::from_secs(1), "{:?}", started.elapsed());
    }

    #[test]
    fn a_storm_of_unknown_devices_asks_once() {
        let (gate, asks) = counted(TAILNET, Duration::from_millis(200));
        let gate = Arc::new(gate);
        let threads: Vec<_> = (0..8)
            .map(|n| {
                let gate = gate.clone();
                std::thread::spawn(move || gate.admits(ip("100.101.102.103"), IpAddr::from([100, 64, 1, n])).0)
            })
            .collect();
        assert!(threads.into_iter().all(|thread| !thread.join().unwrap()));
        assert_eq!(asks.load(Ordering::SeqCst), 1);
        // What it learned is used: your phone gets in with no ask.
        assert!(gate.admits(ip("100.101.102.103"), ip("100.64.0.2")).0);
        assert_eq!(asks.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_old_answer_is_asked_again() {
        let (gate, asks) = counted(TAILNET, Duration::ZERO);
        let old = tailscale::read(TAILNET.as_bytes()).owners.unwrap();
        *gate.owners.lock().unwrap() = Instant::now().checked_sub(OWNERS_FOR + Duration::from_secs(1)).map(|at| (old, at));
        assert!(gate.admits(ip("100.101.102.103"), ip("100.64.0.2")).0);
        assert_eq!(asks.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_code_names_tailnet_routes_only_while_tailscale_runs() {
        let bound: Vec<SocketAddr> = ["192.168.1.4:7468", "100.101.102.103:7468", "[fd7a:115c:a1e0::1]:7468"].map(|at| at.parse().unwrap()).to_vec();
        let lan: Vec<SocketAddr> = vec!["192.168.1.4:7468".parse().unwrap()];
        for off in [Tailnet::Missing, Tailnet::Stopped { backend: "NeedsLogin".into() }, Tailnet::Unknown { why: "timed out".into() }] {
            assert_eq!(routes(&bound, &off), (lan.clone(), Vec::new()), "{off:?}");
        }
        let running = Tailnet::Running { ips: vec!["100.101.102.103".parse().unwrap(), "fd7a:115c:a1e0::1".parse().unwrap()], name: Some("studio.tail1234.ts.net".into()), owner: None };
        assert_eq!(routes(&bound, &running), (bound.clone(), vec!["studio.tail1234.ts.net:7468".to_string()]));
        // An address Tailscale names but this computer hasn't bound is never a route; one bound
        // that Tailscale doesn't name as its own isn't either.
        let other = Tailnet::Running { ips: vec!["100.64.0.9".parse().unwrap()], name: Some("studio.tail1234.ts.net".into()), owner: None };
        assert_eq!(routes(&bound, &other), (lan, Vec::new()));
    }
}
