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

/// Everything a phone may ask, and nothing else. The Mac answers each with the bridge
/// method of the same name.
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
    // Since revision 2 (see `view::REVISION`).
    /// This computer's name and revision.
    About {},
    /// Bot `bot`'s portrait, or null when it has none.
    Portrait { company: String, bot: String },
    /// Signs this phone out: the computer forgets its key and ends the connection.
    SignOut {},
    /// Task `id` in full.
    Task { company: String, id: String },
    /// Makes a channel for task `id`, named `name`, with the task's bots.
    MakeChannel { company: String, task: String, name: String },
    /// Archives channel `channel`: off the list, read only.
    ArchiveChannel { company: String, channel: String },
    /// Keeps channel `channel` when its task is done: no more offer to archive it.
    KeepChannel { company: String, channel: String },
    /// The archived channels.
    Archived { company: String },
    /// Deletes archived channel `channel` and its posts for good.
    DeleteChannel { company: String, channel: String },
    /// Makes the tasks bot `bot`'s DM answer `turn` (its `at`) proposed; nothing starts. Since 3.
    /// `shown` is the card as the phone drew it (since 4): refused unless it is what the answer
    /// proposes now, and when more than one answer has that time.
    MakeTasks {
        company: String,
        bot: String,
        turn: String,
        #[serde(default)]
        shown: Vec<crate::view::ShownTask>,
    },
    /// Starts task `task`, made from a proposal in bot `bot`'s DM, through the same checks as
    /// Start on the Mac. Since 3. `shown` is its row as the phone drew it (since 4): refused
    /// unless the card would show the same title, brief, bot and project.
    StartTask {
        company: String,
        bot: String,
        task: String,
        #[serde(default)]
        shown: crate::view::ShownTask,
    },
    /// Moves task `task` from `from` (the status the phone showed: todo, doing, review, done)
    /// to `to`, as the Mac's status picker does. Since 3. `shown` is the page as the phone drew
    /// it (since 4: title, body as `brief`, bot id as `assignee`, project id): refused unless the
    /// task still says the same.
    SetTaskStatus {
        company: String,
        task: String,
        from: String,
        to: String,
        #[serde(default)]
        shown: crate::view::ShownTask,
    },
    /// Starts To do task `task` on bot `bot`, while it still says `title` and `body` (what the
    /// phone showed), as Start on the Mac's task page does. Since 3. `project_id` (since 4) is
    /// the id of the project the page showed: refused unless the task is still in it.
    StartWork {
        company: String,
        task: String,
        bot: String,
        title: String,
        body: String,
        #[serde(default)]
        project_id: String,
    },
    /// This phone's Apple push token (hex), or null when alerts are off. The computer keeps it
    /// for Loomfox Cloud, which sends only "Mira needs you". Since 3.
    Alerts { token: Option<String> },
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
        assert_eq!(read_call(br#"{"id":2,"request":{"op":"about"}}"#), (2, Ok(Request::About {})));
        assert_eq!(
            read_call(br#"{"id":3,"request":{"op":"delete_channel","company":"me/co","channel":"old"}}"#),
            (3, Ok(Request::DeleteChannel { company: "me/co".into(), channel: "old".into() }))
        );
        assert!(read_call(br#"{"id":4,"request":{"op":"sign_out","key":"someone else"}}"#).1.is_err(), "sign_out names no other phone");
        assert_eq!(
            read_call(br#"{"id":5,"request":{"op":"start_task","company":"me/co","bot":"mira","task":"OPN-7"}}"#),
            (5, Ok(Request::StartTask { company: "me/co".into(), bot: "mira".into(), task: "OPN-7".into(), shown: Default::default() })),
            "an older phone's Start reads, with nothing shown: the computer refuses it"
        );
        let make = read_call(br#"{"id":6,"request":{"op":"make_tasks","company":"me/co","bot":"mira","turn":"t","shown":[{"title":"A","brief":"B","assignee":"mira","project_id":"shop"}]}}"#).1.unwrap();
        let Request::MakeTasks { shown, .. } = make else { panic!("{make:?}") };
        assert_eq!(shown, vec![crate::view::ShownTask { title: "A".into(), brief: "B".into(), assignee: "mira".into(), project_id: "shop".into(), waits_for: Vec::new() }]);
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
