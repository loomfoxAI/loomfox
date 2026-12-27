//! The phone's end of a connection: pairs with a code, connects again with the pinned key, and
//! asks.
//!
//! Blocking, one request at a time: the apps run it on a thread of their own. The phone's
//! private key is the app's to keep (Keychain, Keystore): this crate only uses it.
//!
//! A computer can have several routes (LAN addresses, tailnet addresses, MagicDNS names). Each
//! is tried in turn with a whole handshake, never a bare probe: the computer makes an address
//! wait after each connection that doesn't prove itself, so probing would lock the phone out.
//! A route whose handshake fails (a stale address now used by another device) moves on to the
//! next. Once a handshake succeeds the pinned key has answered, so nothing else is tried.

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;
use tungstenite::Message;
use tungstenite::protocol::WebSocketConfig;

use crate::code::PairCode;
use crate::proto::{self, Call, Hello, Reply, Request};
use crate::route::{Route, dial_order};
use crate::view::About;

/// How long the computer gets to answer the handshake, once it has taken the connection: the
/// WebSocket upgrade and the Noise reply together, however the bytes arrive. It answers at
/// once, or ends it.
const HANDSHAKE: Duration = Duration::from_secs(5);

/// Bytes the computer may send before the handshake is done (its upgrade answer and Noise
/// reply are a few hundred), and the Pings and Pongs it may send meanwhile.
const HANDSHAKE_BYTES: usize = 32 * 1024;
const HANDSHAKE_CONTROL: usize = 4;

/// How long to wait for the computer to answer: for the first piece of an answer, and for each
/// piece after it. Pings and Pongs don't count as an answer.
const ANSWER: Duration = Duration::from_secs(15);

/// Bytes an answer may take on the wire (the longest answer plus its framing), and the Pings
/// and Pongs taken while waiting for each piece of it.
const ANSWER_BYTES: usize = proto::MAX_REPLY + 64 * 1024;
const ANSWER_CONTROL: usize = 8;

/// How often a phone connected over Tailscale tries its computer's LAN addresses, to move to
/// the Wi-Fi they share ([`Roam`]).
pub const ROAM_EVERY: Duration = Duration::from_secs(45);
/// The longest [`Roam`] waits between tries after LAN addresses that took the connection and
/// didn't work: each such try costs that address a wait on the computer it reached.
const ROAM_MOST: Duration = Duration::from_secs(10 * 60);

/// The phone's static key pair.
#[derive(Clone)]
pub struct Keys {
    pub private: [u8; 32],
    pub public: [u8; 32],
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keys").field("public", &crate::code::hex(&self.public)).finish_non_exhaustive()
    }
}

impl Keys {
    /// A new key pair, made once when the app first pairs.
    pub fn generate() -> Result<Self, String> {
        let pair = builder()?.generate_keypair().map_err(|error| error.to_string())?;
        Ok(Self {
            private: pair.private.try_into().map_err(|_| "a key of the wrong length")?,
            public: pair.public.try_into().map_err(|_| "a key of the wrong length")?,
        })
    }
}

/// Why pairing or connecting didn't work, sorted by what the phone should tell its owner.
///
/// With several routes, each is tried until one works; when none does, the most telling
/// failure among them is reported: Refused, then Busy, then Lost, then Unreachable. A route
/// that answered as some other web server counts as Unreachable: it isn't Loomfox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No route took the connection: not on the same Wi-Fi, Tailscale off, or the computer
    /// asleep or not running Loomfox.
    Unreachable,
    /// A route took the connection, went through the WebSocket upgrade as Loomfox does, then
    /// ended it without an answer, and no route worked. When pairing: the code ran out, was
    /// used, or was replaced. When connecting: this phone was signed out there, or the
    /// computer's key changed (or the only Loomfox reached is another computer).
    Refused,
    /// A route took the connection and ended it before reading anything from this phone: it
    /// turns an address away for a moment after a code that didn't work, and while too many
    /// phones are connecting. Nothing was checked, so try the same code again in a moment.
    Busy,
    /// A connection broke, or stalled, after it was up. A handshake that isn't done within
    /// [`HANDSHAKE`] of the connection being taken (however slowly the bytes come, however many
    /// Pings), or that sends too much first, is Lost too.
    Lost(String),
}

impl Failure {
    /// How much it says about the computer, for picking one to report among several routes.
    fn weight(&self) -> u8 {
        match self {
            Failure::Unreachable => 0,
            Failure::Lost(_) => 1,
            Failure::Busy => 2,
            Failure::Refused => 3,
        }
    }

    /// The more telling of two (the first on a tie). Refused outranks Busy: a refusal on one
    /// route makes the computer turn this phone's address away on the next.
    fn or(self, other: Failure) -> Failure {
        if other.weight() > self.weight() { other } else { self }
    }
}

/// What a request got back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallError {
    /// The computer answered no, and why, in words to show.
    Declined(String),
    /// The connection broke; connect again.
    Lost(String),
}

type Socket = tungstenite::WebSocket<Timed>;

/// A TCP stream that, until lifted, gives every read and write only the time left before one
/// deadline, and refuses to read more than a budget: a computer that trickles its handshake
/// a byte at a time can't hold the phone longer than [`HANDSHAKE`].
struct Timed {
    stream: TcpStream,
    budget: Option<(usize, Instant)>,
}

impl Timed {
    /// The time left, or an error once it has run out. Never a zero timeout: the system takes
    /// that as an error of its own.
    fn left(&self) -> std::io::Result<Option<Duration>> {
        let Some((_, deadline)) = self.budget else { return Ok(None) };
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::new(ErrorKind::TimedOut, "the handshake took too long"));
        }
        Ok(Some(left))
    }

    /// Gives what follows `bytes` and `within`.
    fn arm(&mut self, bytes: usize, within: Duration) {
        self.budget = Some((bytes, Instant::now() + within));
    }

    /// Moves the deadline to `within` from now, keeping what is left of the budget.
    fn extend(&mut self, within: Duration) {
        if let Some((bytes, _)) = self.budget {
            self.budget = Some((bytes, Instant::now() + within));
        }
    }

    /// Lifts the deadline and the budget, for the time between requests.
    fn lift(&mut self) -> std::io::Result<()> {
        self.budget = None;
        self.stream.set_read_timeout(Some(ANSWER))?;
        self.stream.set_write_timeout(Some(ANSWER))
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let (Some(left), Some((bytes, deadline))) = (self.left()?, self.budget) else { return self.stream.read(buf) };
        if bytes == 0 {
            return Err(std::io::Error::other(TooMuch));
        }
        self.stream.set_read_timeout(Some(left))?;
        let take = buf.len().min(bytes);
        let n = self.stream.read(&mut buf[..take])?;
        self.budget = Some((bytes - n, deadline));
        Ok(n)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(left) = self.left()? {
            self.stream.set_write_timeout(Some(left))?;
        }
        self.stream.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

/// The computer sent more than [`HANDSHAKE_BYTES`] before its handshake was done.
#[derive(Debug)]
struct TooMuch;

impl std::fmt::Display for TooMuch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("too much before the handshake")
    }
}

impl std::error::Error for TooMuch {}

/// A link over a LAN address, and the `about` asked on it (None from a computer before
/// revision 2).
pub type Nearer = (Link, Option<About>);

/// A connection that has finished its handshake.
pub struct Link {
    socket: Socket,
    noise: snow::TransportState,
    next: u32,
    route: Route,
    at: SocketAddr,
    buf: Vec<u8>,
}

impl Link {
    /// Pairs with the computer that shows `code`: connects, proves this phone with the code's
    /// token, and asks for the companies, the request that completes pairing on the computer.
    /// Returns the link and the companies.
    ///
    /// Tries every route the code names. The computer burns the code only on the first request
    /// after a handshake, so a route whose handshake failed burned nothing. Once a handshake
    /// works, no other route is tried.
    pub fn pair(code: &PairCode, keys: &Keys, name: &str) -> Result<(Self, Value), Failure> {
        let mut link = Self::open(&code.routes(), &code.mac_key, keys, &Hello { name: name.into(), token: Some(code.token.clone()) })?;
        // An answer here means the computer burned the code and stored this phone; no answer
        // means another phone used it first, or it ran out meanwhile.
        match link.call(Request::Companies {}) {
            Ok(companies) => Ok((link, companies)),
            Err(CallError::Declined(why)) => Err(Failure::Lost(why)),
            Err(CallError::Lost(_)) => Err(Failure::Refused),
        }
    }

    /// Connects again as a phone the computer with `mac_key` already knows, over the first of
    /// `routes` that works: the first given (the one that worked last), then in
    /// [`dial_order`]. Ask something on it before dropping it: the computer counts a link
    /// dropped before its first request as one that didn't prove itself, and makes the address
    /// wait.
    pub fn connect(routes: &[Route], mac_key: &[u8; 32], keys: &Keys, name: &str) -> Result<Self, Failure> {
        Self::open(&dial_order(routes), mac_key, keys, &Hello { name: name.into(), token: None })
    }

    /// Connects over the first LAN address among `routes` that works, and asks `about` on it,
    /// so the computer counts the link as proven (one dropped before its first request costs
    /// the address a wait). The about is None from a computer before revision 2.
    pub fn nearer(routes: &[Route], mac_key: &[u8; 32], keys: &Keys, name: &str) -> Result<Nearer, Failure> {
        let lan: Vec<Route> = routes.iter().filter(|route| route.lan()).cloned().collect();
        let mut link = Self::connect(&lan, mac_key, keys, name)?;
        match link.about() {
            Ok(about) => Ok((link, Some(about))),
            Err(CallError::Declined(_)) => Ok((link, None)),
            Err(CallError::Lost(why)) => Err(Failure::Lost(why)),
        }
    }

    /// While this link goes over Tailscale, a link over a LAN address among `routes` when one
    /// works now, to swap in for this one (see [`Roam`] to try it off the request path). None
    /// on a LAN route already, or when none works.
    pub fn better(&self, routes: &[Route], mac_key: &[u8; 32], keys: &Keys, name: &str) -> Option<Nearer> {
        if !self.route.tailnet() {
            return None;
        }
        Self::nearer(routes, mac_key, keys, name).ok()
    }

    /// The address this link reached.
    pub fn at(&self) -> SocketAddr {
        self.at
    }

    /// The route this link went over: a MagicDNS name stays a name.
    pub fn route(&self) -> &Route {
        &self.route
    }

    /// Asks `about`: the computer's name, revision and routes now.
    pub fn about(&mut self) -> Result<About, CallError> {
        let value = self.call(Request::About {})?;
        serde_json::from_value(value).map_err(lost)
    }

    /// Asks `request` and waits for its answer.
    pub fn call(&mut self, request: Request) -> Result<Value, CallError> {
        let id = self.next;
        self.next = self.next.wrapping_add(1).max(1);
        let json = serde_json::to_vec(&Call { id, request }).map_err(|error| CallError::Lost(error.to_string()))?;
        if json.len() > proto::MAX_REQUEST {
            return Err(CallError::Declined("That's too long to send from a phone.".into()));
        }
        let mut plain = Vec::with_capacity(json.len() + 1);
        plain.push(proto::LAST);
        plain.extend_from_slice(&json);
        // One deadline for sending it and for each piece of the answer, and a cap on what comes
        // meanwhile: Pings and Pongs aren't inside Noise, so anyone on the path can send them.
        self.socket.get_mut().arm(ANSWER_BYTES, ANSWER);
        let answered = self.exchange(id, &plain);
        if self.socket.get_mut().lift().is_err() && answered.is_ok() {
            return Err(CallError::Lost("the connection broke".into()));
        }
        answered
    }

    fn exchange(&mut self, id: u32, plain: &[u8]) -> Result<Value, CallError> {
        let n = self.noise.write_message(plain, &mut self.buf).map_err(lost)?;
        self.socket.send(Message::binary(self.buf[..n].to_vec())).map_err(lost)?;

        let mut reply = Vec::new();
        loop {
            let message = read_binary(&mut self.socket).map_err(CallError::Lost)?;
            let n = self.noise.read_message(&message, &mut self.buf).map_err(lost)?;
            // Only a piece from the computer itself (it decrypted) earns more time.
            self.socket.get_mut().extend(ANSWER);
            let (&marker, piece) = self.buf[..n].split_first().ok_or_else(|| CallError::Lost("an empty message".into()))?;
            if reply.len() + piece.len() > proto::MAX_REPLY {
                return Err(CallError::Lost("an answer too long for a phone".into()));
            }
            reply.extend_from_slice(piece);
            if marker == proto::LAST {
                break;
            }
        }
        let reply: Reply = serde_json::from_slice(&reply).map_err(lost)?;
        if reply.id != id {
            return Err(CallError::Lost("an answer to another request".into()));
        }
        match (reply.ok, reply.error) {
            (_, Some(error)) => Err(CallError::Declined(error)),
            (Some(value), None) => Ok(value),
            (None, None) => Ok(Value::Null),
        }
    }

    /// Tries `routes` in order, each address a name resolves to in turn (an address already
    /// tried this time isn't dialled again), until a handshake works.
    fn open(routes: &[Route], mac_key: &[u8; 32], keys: &Keys, hello: &Hello) -> Result<Self, Failure> {
        let mut failure = Failure::Unreachable;
        let mut dialled: Vec<SocketAddr> = Vec::new();
        for route in routes {
            for at in route.resolve() {
                if dialled.contains(&at) {
                    continue;
                }
                dialled.push(at);
                match Self::open_at(route, at, mac_key, keys, hello) {
                    Ok(link) => return Ok(link),
                    Err(next) => failure = failure.or(next),
                }
            }
        }
        Err(failure)
    }

    fn open_at(route: &Route, at: SocketAddr, mac_key: &[u8; 32], keys: &Keys, hello: &Hello) -> Result<Self, Failure> {
        let stream = TcpStream::connect_timeout(&at, route.patience()).map_err(|_| Failure::Unreachable)?;
        // From here on something took the connection: a close is a refusal, not distance. The
        // upgrade and the Noise exchange share one deadline, however the bytes come.
        let _ = stream.set_nodelay(true);
        let stream = Timed { stream, budget: Some((HANDSHAKE_BYTES, Instant::now() + HANDSHAKE)) };
        let config = WebSocketConfig::default().max_message_size(Some(proto::MAX_NOISE)).max_frame_size(Some(proto::MAX_NOISE));
        let (mut socket, _) = tungstenite::client::client_with_config(format!("ws://{at}/"), stream, Some(config)).map_err(|error| match error {
            // Some other web server answered: not Loomfox, so this route doesn't reach it.
            tungstenite::HandshakeError::Failure(tungstenite::Error::Http(_) | tungstenite::Error::HttpFormat(_)) => Failure::Unreachable,
            // Its answer came in too many small pieces: a stall, not a refusal.
            tungstenite::HandshakeError::Failure(tungstenite::Error::AttackAttempt) => Failure::Lost("the handshake came in too many pieces".into()),
            // The listener ends a connection it won't serve before the WebSocket handshake, and
            // checks a code or a phone only after it.
            tungstenite::HandshakeError::Failure(error) => busy_or_lost(&error),
            tungstenite::HandshakeError::Interrupted(_) => Failure::Lost("the handshake stalled".into()),
        })?;

        let mut noise = builder()
            .and_then(|builder| builder.local_private_key(&keys.private).map_err(|error| error.to_string()))
            .and_then(|builder| builder.remote_public_key(mac_key).map_err(|error| error.to_string()))
            .and_then(|builder| builder.prologue(proto::PROLOGUE).map_err(|error| error.to_string()))
            .and_then(|builder| builder.build_initiator().map_err(|error| error.to_string()))
            .map_err(Failure::Lost)?;
        let mut buf = vec![0u8; proto::MAX_NOISE];
        let hello = serde_json::to_vec(hello).map_err(|error| Failure::Lost(error.to_string()))?;
        let n = noise.write_message(&hello, &mut buf).map_err(|error| Failure::Lost(error.to_string()))?;
        socket.send(Message::binary(buf[..n].to_vec())).map_err(|error| refused_or_lost(&error))?;
        // The computer answers the handshake only for a phone it knows or a token it shows.
        // A stall is a connection lost, not a refusal: so is a stream of Pings in its place.
        let mut control = 0;
        let second = loop {
            match socket.read() {
                Ok(Message::Binary(bytes)) => break bytes.to_vec(),
                Ok(Message::Ping(_) | Message::Pong(_)) => {
                    control += 1;
                    if control > HANDSHAKE_CONTROL {
                        return Err(Failure::Lost("too many pings before the handshake".into()));
                    }
                },
                Ok(_) => return Err(Failure::Refused),
                Err(error) => return Err(refused_or_lost(&error)),
            }
        };
        noise.read_message(&second, &mut buf).map_err(|_| Failure::Refused)?;
        let noise = noise.into_transport_mode().map_err(|error| Failure::Lost(error.to_string()))?;
        socket.get_mut().lift().map_err(|error| Failure::Lost(error.to_string()))?;
        Ok(Self { socket, noise, next: 1, route: route.clone(), at, buf })
    }
}

/// Moves a link that goes over Tailscale to the Wi-Fi the phone shares with its computer,
/// without dropping it: every [`ROAM_EVERY`], between requests, it tries the computer's LAN
/// addresses on a thread of its own with a whole link ([`Link::nearer`]), and hands back the
/// new link to swap in. The old one stays up meanwhile (the computer allows a phone two). LAN
/// addresses that took the connection and didn't work make it wait twice as long each time, up
/// to 10 minutes; ones that didn't take it don't, since the computer never saw them.
pub struct Roam {
    every: Duration,
    wait: Duration,
    next: Instant,
    trying: Option<mpsc::Receiver<Result<Nearer, Failure>>>,
}

impl Default for Roam {
    fn default() -> Self {
        Self::every(ROAM_EVERY)
    }
}

impl Roam {
    /// One that tries every `every` (tests use a short one).
    pub fn every(every: Duration) -> Self {
        Self { every, wait: every, next: Instant::now() + every, trying: None }
    }

    /// Called between requests with the link in use and the routes kept. Never blocks: it
    /// starts a try when one is due, and returns a try's link when it has worked. Swap it in
    /// and drop the old one; take in the about's routes.
    pub fn check(&mut self, link: &Link, routes: &[Route], mac_key: &[u8; 32], keys: &Keys, name: &str) -> Option<Nearer> {
        if let Some(trying) = &self.trying {
            let result = match trying.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => Err(Failure::Lost("the try ended".into())),
            };
            self.trying = None;
            self.wait = match &result {
                Ok(_) | Err(Failure::Unreachable) => self.every,
                Err(_) => (self.wait * 2).min(ROAM_MOST),
            };
            self.next = Instant::now() + self.wait;
            // Connected again over the Wi-Fi meanwhile: the new link isn't needed.
            return result.ok().filter(|_| link.route.tailnet());
        }
        if !link.route.tailnet() || Instant::now() < self.next || !routes.iter().any(Route::lan) {
            return None;
        }
        let (send, receive) = mpsc::channel();
        let (routes, mac_key, keys, name) = (routes.to_vec(), *mac_key, keys.clone(), name.to_string());
        let started = std::thread::Builder::new().name("loomfox-roam".into()).spawn(move || {
            let _ = send.send(Link::nearer(&routes, &mac_key, &keys, &name));
        });
        match started {
            Ok(_) => self.trying = Some(receive),
            Err(_) => self.next = Instant::now() + self.wait,
        }
        None
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.socket.close(None);
        let _ = self.socket.flush();
    }
}

fn builder() -> Result<snow::Builder<'static>, String> {
    Ok(snow::Builder::new(proto::NOISE.parse().map_err(|_| "the Noise pattern")?))
}

/// The next binary message, past at most [`ANSWER_CONTROL`] Pings and Pongs.
fn read_binary(socket: &mut Socket) -> Result<Vec<u8>, String> {
    let mut control = 0;
    loop {
        match socket.read().map_err(|error| error.to_string())? {
            Message::Binary(bytes) => return Ok(bytes.to_vec()),
            Message::Ping(_) | Message::Pong(_) => {
                control += 1;
                if control > ANSWER_CONTROL {
                    return Err("too many pings while waiting for an answer".into());
                }
            },
            _ => return Err("the computer ended the connection".into()),
        }
    }
}

fn lost(error: impl std::fmt::Display) -> CallError {
    CallError::Lost(error.to_string())
}

/// A connection the computer ended during the WebSocket handshake was turned away unread; a
/// timeout is a connection lost.
fn busy_or_lost(error: &tungstenite::Error) -> Failure {
    match refused_or_lost(error) {
        Failure::Refused => Failure::Busy,
        other => other,
    }
}

/// A connection the computer took and then ended is a refusal (the listener ends one it won't
/// serve without a word); a timeout, or too much before the handshake, is a connection lost.
fn refused_or_lost(error: &tungstenite::Error) -> Failure {
    match error {
        tungstenite::Error::Io(io) if matches!(io.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Failure::Lost(error.to_string()),
        tungstenite::Error::Io(io) if io.get_ref().is_some_and(|inner| inner.is::<TooMuch>()) => Failure::Lost(error.to_string()),
        _ => Failure::Refused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_listening_is_unreachable() {
        // A port nothing listens on: bind one, note it, let it go.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let keys = Keys::generate().unwrap();
        assert_ne!(keys.private, keys.public);
        assert!(matches!(Link::connect(&[Route::Addr(port)], &[7u8; 32], &keys, "Test phone"), Err(Failure::Unreachable)));
        assert!(matches!(Link::connect(&[], &[7u8; 32], &keys, "Test phone"), Err(Failure::Unreachable)));
    }

    #[test]
    fn the_most_telling_failure_is_reported() {
        use Failure::*;
        assert_eq!(Unreachable.or(Busy), Busy);
        assert_eq!(Refused.or(Busy), Refused, "a refusal makes the next route of the same computer busy");
        assert_eq!(Busy.or(Refused), Refused);
        assert_eq!(Lost("a".into()).or(Unreachable), Lost("a".into()));
        assert_eq!(Lost("a".into()).or(Lost("b".into())), Lost("a".into()));
        assert_eq!(Unreachable.or(Lost("b".into())).or(Busy).or(Unreachable), Busy);
    }

    #[test]
    fn a_web_server_at_a_stale_address_is_not_the_computer() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        let answer = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = server.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n");
        });
        assert_eq!(Link::connect(&[Route::Addr(at)], &[7u8; 32], &Keys::generate().unwrap(), "Test phone").err(), Some(Failure::Unreachable));
        answer.join().unwrap();
    }

    #[test]
    fn a_handshake_that_stalls_is_lost_not_refused() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        let (done, wait) = mpsc::channel::<()>();
        let held = std::thread::spawn(move || {
            let (stream, _) = server.accept().unwrap();
            // Takes the upgrade, then never answers the handshake.
            let _socket = tungstenite::accept(stream).unwrap();
            let _ = wait.recv_timeout(Duration::from_secs(30));
        });
        let failure = Link::connect(&[Route::Addr(at)], &[7u8; 32], &Keys::generate().unwrap(), "Test phone").err();
        assert!(matches!(failure, Some(Failure::Lost(_))), "{failure:?}");
        done.send(()).unwrap();
        held.join().unwrap();
    }

    /// A listener on loopback that hands each connection to `serve` with a way to hear the
    /// test is done, and the address it listens on.
    fn hostile(serve: impl FnOnce(TcpStream, &mpsc::Receiver<()>) + Send + 'static) -> (SocketAddr, mpsc::Sender<()>, std::thread::JoinHandle<()>) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        let (done, wait) = mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let (stream, _) = server.accept().unwrap();
            serve(stream, &wait);
        });
        (at, done, thread)
    }

    /// Connects to `at`, and says how it failed and how long that took.
    fn timed_connect(at: SocketAddr) -> (Option<Failure>, Duration) {
        let started = Instant::now();
        let failure = Link::connect(&[Route::Addr(at)], &[7u8; 32], &Keys::generate().unwrap(), "Test phone").err();
        (failure, started.elapsed())
    }

    /// The deadline plus room for a slow test machine: never a hang.
    const MARGIN: Duration = Duration::from_secs(2);

    #[test]
    fn an_upgrade_trickled_a_byte_at_a_time_is_lost_in_time() {
        let (at, done, server) = hostile(|mut stream, done| {
            // Reads the upgrade request, then answers one byte at a time, each just inside
            // the time a single read would wait.
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
                request.push(byte[0]);
            }
            for &byte in b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" {
                if stream.write_all(&[byte]).is_err() || done.recv_timeout(HANDSHAKE - Duration::from_millis(500)).is_ok() {
                    return;
                }
            }
        });
        let (failure, took) = timed_connect(at);
        assert!(matches!(failure, Some(Failure::Lost(_))), "{failure:?}");
        assert!(took < HANDSHAKE + MARGIN, "{took:?}");
        let _ = done.send(());
        server.join().unwrap();
    }

    /// A listener that takes the upgrade and the phone's first message, then sends a Ping
    /// every `every` in place of the handshake's answer.
    fn pinging(every: Duration) -> (SocketAddr, mpsc::Sender<()>, std::thread::JoinHandle<()>) {
        hostile(move |stream, done| {
            let mut socket = tungstenite::accept(stream).unwrap();
            let _ = socket.read();
            while socket.send(Message::Ping(Vec::new().into())).is_ok() && done.recv_timeout(every).is_err() {}
        })
    }

    #[test]
    fn slow_pings_in_place_of_the_handshake_are_lost_at_the_deadline() {
        // Fewer than the Pings allowed before the deadline (at 0, 1.5, 3 and 4.5 seconds), each
        // well inside a single read's wait.
        let (at, done, server) = pinging(Duration::from_millis(1500));
        let (failure, took) = timed_connect(at);
        assert!(matches!(&failure, Some(Failure::Lost(why)) if !why.contains("pings")), "{failure:?}");
        assert!(took >= HANDSHAKE - Duration::from_millis(500) && took < HANDSHAKE + MARGIN, "{took:?}");
        let _ = done.send(());
        server.join().unwrap();
    }

    #[test]
    fn endless_pings_in_place_of_the_handshake_are_lost_at_once() {
        let (at, done, server) = pinging(Duration::from_millis(10));
        let (failure, took) = timed_connect(at);
        assert_eq!(failure, Some(Failure::Lost("too many pings before the handshake".into())));
        assert!(took < HANDSHAKE, "{took:?}");
        let _ = done.send(());
        server.join().unwrap();
    }

    #[test]
    fn too_much_before_the_handshake_is_lost() {
        let (at, done, server) = hostile(|stream, done| {
            let mut socket = tungstenite::accept(stream).unwrap();
            let _ = socket.read();
            // One frame the WebSocket limits allow, past what a handshake's answer needs.
            let _ = socket.send(Message::binary(vec![0u8; HANDSHAKE_BYTES + 1]));
            let _ = done.recv_timeout(Duration::from_secs(30));
        });
        let (failure, took) = timed_connect(at);
        assert!(matches!(&failure, Some(Failure::Lost(why)) if why.contains("too much")), "{failure:?}");
        assert!(took < HANDSHAKE, "{took:?}");
        let _ = done.send(());
        server.join().unwrap();
    }

    /// A computer with key `mac` that answers the handshake as the listener does, reads the
    /// first request, then sends a Ping every `every` in place of its answer.
    fn pinging_after_the_handshake(mac: Keys, every: Duration) -> (SocketAddr, mpsc::Sender<()>, std::thread::JoinHandle<()>) {
        hostile(move |stream, done| {
            let mut socket = tungstenite::accept(stream).unwrap();
            let Ok(Message::Binary(first)) = socket.read() else { panic!("no handshake") };
            let mut noise = builder().unwrap().local_private_key(&mac.private).unwrap().prologue(proto::PROLOGUE).unwrap().build_responder().unwrap();
            let mut buf = vec![0u8; proto::MAX_NOISE];
            noise.read_message(&first, &mut buf).unwrap();
            let n = noise.write_message(&[], &mut buf).unwrap();
            socket.send(Message::binary(buf[..n].to_vec())).unwrap();
            let _ = socket.read();
            while socket.send(Message::Ping(Vec::new().into())).is_ok() && done.recv_timeout(every).is_err() {}
        })
    }

    /// Connects to a computer that pings instead of answering, asks something, and says how
    /// that failed and how long it took.
    fn timed_call(every: Duration) -> (Result<Value, CallError>, Duration) {
        let mac = Keys::generate().unwrap();
        let (at, done, server) = pinging_after_the_handshake(mac.clone(), every);
        let mut link = Link::connect(&[Route::Addr(at)], &mac.public, &Keys::generate().unwrap(), "Test phone").unwrap();
        let started = Instant::now();
        let answered = link.call(Request::About {});
        let took = started.elapsed();
        let _ = done.send(());
        drop(link);
        server.join().unwrap();
        (answered, took)
    }

    #[test]
    fn endless_pings_in_place_of_an_answer_are_lost_at_once() {
        let (answered, took) = timed_call(Duration::from_millis(10));
        assert_eq!(answered, Err(CallError::Lost("too many pings while waiting for an answer".into())));
        assert!(took < ANSWER, "{took:?}");
    }

    #[test]
    fn slow_pings_in_place_of_an_answer_are_lost_at_the_deadline() {
        // Fewer than the Pings allowed before the deadline, each well inside a single read's wait.
        let every = ANSWER / (ANSWER_CONTROL as u32 - 2);
        let (answered, took) = timed_call(every);
        assert!(matches!(&answered, Err(CallError::Lost(why)) if !why.contains("pings")), "{answered:?}");
        assert!(took >= ANSWER - Duration::from_millis(500) && took < ANSWER + MARGIN, "{took:?}");
    }

    #[test]
    fn links_and_tries_can_move_between_threads() {
        fn send<T: Send>() {}
        send::<Link>();
        send::<Roam>();
    }
}
