//! The phone link's wire format, version 1. See docs/BRIDGE.md.
//!
//! A connection is a WebSocket carrying binary messages only. The first two are a Noise
//! handshake ([`NOISE`], with [`PROLOGUE`] as its prologue); every message after it is one
//! Noise transport message. Inside, each message starts with one byte, [`MORE`] or [`LAST`],
//! then a piece of a JSON document: a long reply is sent in pieces, the last marked [`LAST`].
//!
//! The phone sends a [`Call`] and the Mac answers with a [`Reply`] carrying the same `id`. A
//! [`Request`] is the whole list of what a phone may ask: anything that doesn't parse as one
//! is refused, so the allowlist is the type itself.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use loomfox_host::actions::Env;

use crate::Service;

/// The protocol's name and version, mixed into the handshake: a phone speaking another version
/// fails the handshake rather than being misread.
pub const PROLOGUE: &[u8] = b"loomfox-bridge/1";

/// The Noise pattern: the phone knows the Mac's static key from the pairing code (IK), both
/// sides prove their static keys, and each connection has fresh ephemeral keys.
pub const NOISE: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";

/// The TCP port the Mac listens on, on its LAN and Tailscale addresses only.
pub const PORT: u16 = 7468;

/// The largest Noise message (the spec's limit).
pub const MAX_NOISE: usize = 65_535;

/// Noise's tag on each transport message.
pub const TAG: usize = 16;

/// The largest piece of JSON one transport message carries: the Noise limit less its tag and
/// the piece marker.
pub const MAX_PIECE: usize = MAX_NOISE - TAG - 1;

/// The largest request a phone may send, in bytes of JSON: one piece.
pub const MAX_REQUEST: usize = 16 * 1024;

/// The largest reply the Mac sends, in bytes of JSON, across its pieces.
pub const MAX_REPLY: usize = 4 * 1024 * 1024;

/// A piece with more to follow.
pub const MORE: u8 = 0;

/// The last (or only) piece.
pub const LAST: u8 = 1;

/// What the phone puts in its first handshake message (encrypted to the Mac's key): which
/// phone it is and, the first time, the pairing token from the code it scanned.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    /// The phone's name as its owner knows it ("iPhone"): shown in Settings › Phones.
    #[serde(default)]
    pub name: String,
    /// The pairing token (base64url, no padding), only when pairing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// One request and the number its reply carries.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub id: u32,
    pub request: Request,
}

/// Everything a phone may ask, and nothing else. Each is answered by the [`Service`] method of
/// the same name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    // Braces, not unit variants: serde lets a unit variant carry unknown fields.
    Companies {},
    Needs {},
    AllowCommand { company: String, n: u32, hash: String },
    DeclineCommand { company: String, n: u32 },
    FolderNotNow { company: String, n: u32 },
    Reply { company: String, mail: String, text: String },
    Channels { company: String },
    Posts { company: String, channel: String, limit: usize },
    Post { company: String, channel: String, text: String, thread: Option<String> },
    Bots { company: String },
    Dm { company: String, bot: String, limit: usize },
    DmSend { company: String, bot: String, text: String },
    Tasks { company: String },
}

/// The answer to a [`Call`]: `ok` with the result, or `error` with why, in words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Reply {
    pub fn ok(id: u32, value: Value) -> Self {
        Self { id, ok: Some(value), error: None }
    }

    pub fn error(id: u32, error: impl Into<String>) -> Self {
        Self { id, ok: None, error: Some(error.into()) }
    }
}

/// Answers `request` with `service`: the one place a phone's request turns into an action.
pub fn answer<E: Env>(service: &Service<E>, request: Request) -> Result<Value, String> {
    fn json(value: impl Serialize) -> Result<Value, String> {
        serde_json::to_value(value).map_err(|error| error.to_string())
    }
    match request {
        Request::Companies {} => json(service.companies()),
        Request::Needs {} => json(service.needs()),
        Request::AllowCommand { company, n, hash } => json(service.allow_command(&company, n, &hash)?),
        Request::DeclineCommand { company, n } => json(service.decline_command(&company, n)?),
        Request::FolderNotNow { company, n } => json(service.folder_not_now(&company, n)?),
        Request::Reply { company, mail, text } => json(service.reply(&company, &mail, &text)?),
        Request::Channels { company } => json(service.channels(&company)?),
        Request::Posts { company, channel, limit } => json(service.posts(&company, &channel, limit)?),
        Request::Post { company, channel, text, thread } => json(service.post(&company, &channel, &text, thread.as_deref())?),
        Request::Bots { company } => json(service.bots(&company)?),
        Request::Dm { company, bot, limit } => json(service.dm(&company, &bot, limit)?),
        Request::DmSend { company, bot, text } => json(service.dm_send(&company, &bot, &text)?),
        Request::Tasks { company } => json(service.tasks(&company)?),
    }
}

/// A [`Call`] read from `bytes`, refused when it is too long or isn't one of the requests: the
/// call's id (0 when there is none to read) and its request or why it was refused.
pub fn read_call(bytes: &[u8]) -> (u32, Result<Request, String>) {
    if bytes.len() > MAX_REQUEST {
        return (0, Err("That request is too long.".into()));
    }
    match serde_json::from_slice::<Call>(bytes) {
        Ok(call) => (call.id, Ok(call.request)),
        Err(_) => {
            let id = serde_json::from_slice::<Value>(bytes).ok().and_then(|value| value.get("id")?.as_u64()).and_then(|id| u32::try_from(id).ok()).unwrap_or(0);
            (id, Err("That isn't something a phone can ask.".into()))
        },
    }
}

/// `json` cut into pieces of at most [`MAX_PIECE`] bytes, each led by its marker.
pub fn pieces(json: &[u8]) -> Vec<Vec<u8>> {
    let chunks: Vec<&[u8]> = if json.is_empty() { vec![&[][..]] } else { json.chunks(MAX_PIECE).collect() };
    let last = chunks.len() - 1;
    chunks
        .into_iter()
        .enumerate()
        .map(|(ix, chunk)| {
            let mut piece = Vec::with_capacity(chunk.len() + 1);
            piece.push(if ix == last { LAST } else { MORE });
            piece.extend_from_slice(chunk);
            piece
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_listed_requests_parse() {
        assert_eq!(read_call(br#"{"id":1,"request":{"op":"needs"}}"#), (1, Ok(Request::Needs {})));
        for refused in [
            &br#"{"id":1,"request":{"op":"input","session":3,"text":"rm -rf ~\n"}}"#[..],
            br#"{"id":1,"request":{"op":"inject","session":3}}"#,
            br#"{"id":1,"request":{"op":"read_file","path":"/etc/passwd"}}"#,
            br#"{"id":1,"request":{"op":"allow_folder","company":"me/co","n":1}}"#,
            br#"{"id":1,"request":{"op":"always_allow","company":"me/co","n":1}}"#,
            br#"{"id":1,"request":{"op":"needs","extra":true}}"#,
            br#"{"id":1,"request":{"op":"decline_command","company":"me/co","n":1,"also":"x"}}"#,
            br#"{"id":1}"#,
            b"not json",
        ] {
            assert!(read_call(refused).1.is_err(), "{}", String::from_utf8_lossy(refused));
        }
        let long = format!(r#"{{"id":1,"request":{{"op":"post","company":"me/co","channel":"general","text":"{}"}}}}"#, "x".repeat(MAX_REQUEST));
        assert!(read_call(long.as_bytes()).1.is_err());
        assert_eq!(read_call(br#"{"id":7,"request":{"op":"input"}}"#).0, 7);
    }

    #[test]
    fn a_long_reply_goes_in_marked_pieces() {
        let json = vec![b'x'; MAX_PIECE * 2 + 5];
        let pieces = pieces(&json);
        assert_eq!(pieces.len(), 3);
        assert!(pieces.iter().all(|piece| piece.len() <= MAX_NOISE - TAG));
        assert_eq!(pieces.iter().map(|piece| piece[0]).collect::<Vec<_>>(), vec![MORE, MORE, LAST]);
        assert_eq!(pieces.iter().map(|piece| piece.len() - 1).sum::<usize>(), json.len());
        assert_eq!(super::pieces(b"").len(), 1);
    }
}
