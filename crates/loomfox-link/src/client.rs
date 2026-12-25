//! The phone's end of a connection: pairs with a code, connects again with the pinned key, and
//! asks.
//!
//! Blocking, one request at a time: the apps run it on a thread of their own. The phone's
//! private key is the app's to keep (Keychain, Keystore): this crate only uses it.

use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use serde_json::Value;
use tungstenite::Message;
use tungstenite::protocol::WebSocketConfig;

use crate::code::PairCode;
use crate::proto::{self, Call, Hello, Reply, Request};

/// How long to try each address before the next.
const CONNECT: Duration = Duration::from_secs(4);

/// How long to wait for the computer to answer.
const ANSWER: Duration = Duration::from_secs(15);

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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No address took the connection: not on the same Wi-Fi, Tailscale off, or the computer
    /// asleep or not running Loomfox.
    Unreachable,
    /// The computer took the connection, then ended it without an answer. When pairing: the
    /// code ran out, was used, or was replaced. When connecting: this phone was signed out
    /// there, or the computer's key changed.
    Refused,
    /// The computer took the connection and ended it before reading anything from this phone:
    /// it turns an address away for a moment after a code that didn't work, and while too many
    /// phones are connecting. Nothing was checked, so try the same code again in a moment.
    Busy,
    /// The connection broke after it was up.
    Lost(String),
}

/// What a request got back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallError {
    /// The computer answered no, and why, in words to show.
    Declined(String),
    /// The connection broke; connect again.
    Lost(String),
}

type Socket = tungstenite::WebSocket<TcpStream>;

/// A connection that has finished its handshake.
pub struct Link {
    socket: Socket,
    noise: snow::TransportState,
    next: u32,
    at: SocketAddr,
    buf: Vec<u8>,
}

impl Link {
    /// Pairs with the computer that shows `code`: connects, proves this phone with the code's
    /// token, and asks for the companies, the request that completes pairing on the computer.
    /// Returns the link and the companies.
    pub fn pair(code: &PairCode, keys: &Keys, name: &str) -> Result<(Self, Value), Failure> {
        let mut link = Self::open(&code.addrs, &code.mac_key, keys, &Hello { name: name.into(), token: Some(code.token.clone()) })?;
        // An answer here means the computer burned the code and stored this phone; no answer
        // means another phone used it first, or it ran out meanwhile.
        match link.call(Request::Companies {}) {
            Ok(companies) => Ok((link, companies)),
            Err(CallError::Declined(why)) => Err(Failure::Lost(why)),
            Err(CallError::Lost(_)) => Err(Failure::Refused),
        }
    }

    /// Connects again as a phone the computer with `mac_key` already knows.
    pub fn connect(addrs: &[SocketAddr], mac_key: &[u8; 32], keys: &Keys, name: &str) -> Result<Self, Failure> {
        Self::open(addrs, mac_key, keys, &Hello { name: name.into(), token: None })
    }

    /// The address this link reached.
    pub fn at(&self) -> SocketAddr {
        self.at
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
        let n = self.noise.write_message(&plain, &mut self.buf).map_err(lost)?;
        self.socket.send(Message::binary(self.buf[..n].to_vec())).map_err(lost)?;

        let mut reply = Vec::new();
        loop {
            let message = read_binary(&mut self.socket).map_err(CallError::Lost)?;
            let n = self.noise.read_message(&message, &mut self.buf).map_err(lost)?;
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

    fn open(addrs: &[SocketAddr], mac_key: &[u8; 32], keys: &Keys, hello: &Hello) -> Result<Self, Failure> {
        let (stream, at) = addrs.iter().find_map(|at| TcpStream::connect_timeout(at, CONNECT).ok().map(|stream| (stream, *at))).ok_or(Failure::Unreachable)?;
        // From here on the computer took the connection: a close is a refusal, not distance.
        let _ = stream.set_nodelay(true);
        stream.set_read_timeout(Some(ANSWER)).map_err(|error| Failure::Lost(error.to_string()))?;
        stream.set_write_timeout(Some(ANSWER)).map_err(|error| Failure::Lost(error.to_string()))?;
        let config = WebSocketConfig::default().max_message_size(Some(proto::MAX_NOISE)).max_frame_size(Some(proto::MAX_NOISE));
        let (mut socket, _) = tungstenite::client::client_with_config(format!("ws://{at}/"), stream, Some(config)).map_err(|error| match error {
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
        let second = read_binary(&mut socket).map_err(|_| Failure::Refused)?;
        noise.read_message(&second, &mut buf).map_err(|_| Failure::Refused)?;
        let noise = noise.into_transport_mode().map_err(|error| Failure::Lost(error.to_string()))?;
        Ok(Self { socket, noise, next: 1, at, buf })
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

fn read_binary(socket: &mut Socket) -> Result<Vec<u8>, String> {
    loop {
        match socket.read().map_err(|error| error.to_string())? {
            Message::Binary(bytes) => return Ok(bytes.to_vec()),
            Message::Ping(_) | Message::Pong(_) => continue,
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
/// serve without a word); a timeout is a connection lost.
fn refused_or_lost(error: &tungstenite::Error) -> Failure {
    match error {
        tungstenite::Error::Io(io) if matches!(io.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Failure::Lost(error.to_string()),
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
        assert!(matches!(Link::connect(&[port], &[7u8; 32], &keys, "Test phone"), Err(Failure::Unreachable)));
    }
}
