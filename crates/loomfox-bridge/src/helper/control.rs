//! How the app talks to the phone helper: one JSON line each way over the helper's socket
//! (`phone-helper.sock` in Loomfox's private state folder), as host.sock is kept: a folder only
//! you can open, and each peer's user checked. The app asks how it stands, shows and cancels a
//! code, signs a phone out and removes all phones; everything else a phone does goes through the
//! listener, as when the app listens.
//!
//! A code shown through the helper lasts while the connection that asked for it stays open:
//! when the app closes it (it quit, or the code was put away) the helper cancels that code.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use loomfox_host::local_socket::{self, Stream};
use serde::{Deserialize, Serialize};

use crate::tailscale::Tailnet;

/// The longest request line the helper reads.
pub const MAX_REQUEST: u64 = 4 * 1024;
/// The longest answer line the app reads.
pub const MAX_ANSWER: u64 = 256 * 1024;

/// How long the app waits for an answer. Remove all phones may wait for another Loomfox's lock.
const ANSWER: Duration = Duration::from_secs(20);

/// What the app may ask the helper.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Ask {
    Status,
    /// Starts the listener if it isn't running, and shows a new code (replacing any shown).
    /// The code lasts while this connection stays open.
    ShowCode,
    CancelCode,
    SignOut { key: String },
    Reset,
}

/// How the helper stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    /// The build it runs (`loomfox_host::BUILD`): the app restarts a helper of another build.
    pub build: String,
    pub pid: u32,
    /// It holds the listener now.
    pub listening: bool,
    /// The addresses it listens on.
    pub bound: Vec<String>,
    /// The routes a code shown now would name: addresses, then MagicDNS names.
    pub routes: Vec<String>,
    /// The keys (hex) of the phones connected now.
    pub connected: Vec<String>,
    /// A code is shown and still works.
    pub code: bool,
    pub tailnet: Option<Tailnet>,
    /// Why it isn't listening when it should (another Loomfox listens, the record is damaged).
    pub error: Option<String>,
    /// It keeps the computer from sleeping now, because a bot is working.
    pub awake: bool,
}

/// A code the helper shows: the QR's text, how long it has left, and the connection that keeps
/// it. Dropping it closes the connection, and the helper cancels the code.
pub struct Code {
    pub uri: String,
    pub left: Duration,
    _held: Stream,
}

impl std::fmt::Debug for Code {
    // The text pairs a phone: never in logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Code").field("left", &self.left).finish_non_exhaustive()
    }
}

/// Why a question to the helper got no good answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unanswered {
    /// Nothing answered: no socket, a write that failed, no answer in time, or one unreadable.
    NoAnswer(String),
    /// It answered, with this error.
    Failed(String),
}

impl Unanswered {
    pub fn message(self) -> String {
        match self {
            Unanswered::NoAnswer(error) | Unanswered::Failed(error) => error,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Answer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ok: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// The app's end: one connection per question.
#[derive(Clone, Debug)]
pub struct Client {
    socket: PathBuf,
    /// How long it waits for an answer ([`ANSWER`] unless set).
    wait: Duration,
}

impl Client {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self { socket: socket.into(), wait: ANSWER }
    }

    /// The same client, waiting at most `wait` for each answer.
    pub fn waiting(mut self, wait: Duration) -> Self {
        self.wait = wait;
        self
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn status(&self) -> Result<Status, String> {
        let (value, _) = self.ask(&Ask::Status)?;
        serde_json::from_value(value).map_err(|error| error.to_string())
    }

    /// Shows a new code. Keep the [`Code`] while it is on screen.
    pub fn show_code(&self) -> Result<Code, String> {
        let (value, stream) = self.ask(&Ask::ShowCode)?;
        let uri = value["uri"].as_str().ok_or("The helper sent no code.")?.to_string();
        let left = Duration::from_secs(value["secs"].as_u64().unwrap_or(0));
        // Nothing more is read; the helper only waits for it to close.
        stream.set_read_timeout(None).map_err(|error| error.to_string())?;
        Ok(Code { uri, left, _held: stream })
    }

    pub fn cancel_code(&self) -> Result<(), String> {
        self.ask(&Ask::CancelCode).map(drop)
    }

    /// Signs out the phone with key `key` (hex): true when it was paired.
    pub fn sign_out(&self, key: &str) -> Result<bool, String> {
        let (value, _) = self.ask(&Ask::SignOut { key: key.into() })?;
        Ok(value.as_bool().unwrap_or(false))
    }

    pub fn reset(&self) -> Result<(), String> {
        self.reset_or_why().map_err(Unanswered::message)
    }

    /// Remove all phones, saying whether the helper answered at all.
    pub fn reset_or_why(&self) -> Result<(), Unanswered> {
        self.ask_or_why(&Ask::Reset).map(drop)
    }

    fn ask(&self, ask: &Ask) -> Result<(serde_json::Value, Stream), String> {
        self.ask_or_why(ask).map_err(Unanswered::message)
    }

    fn ask_or_why(&self, ask: &Ask) -> Result<(serde_json::Value, Stream), Unanswered> {
        let none = Unanswered::NoAnswer;
        let mut stream = local_socket::connect(&self.socket).map_err(|error| none(format!("The phone helper isn't running ({error}).")))?;
        stream.set_read_timeout(Some(self.wait)).map_err(|error| none(error.to_string()))?;
        stream.set_write_timeout(Some(self.wait)).map_err(|error| none(error.to_string()))?;
        let mut line = serde_json::to_vec(ask).map_err(|error| none(error.to_string()))?;
        line.push(b'\n');
        stream.write_all(&line).map_err(|error| none(format!("The phone helper went away ({error}).")))?;
        let mut answer = Vec::new();
        BufReader::new((&stream).take(MAX_ANSWER)).read_until(b'\n', &mut answer).map_err(|error| none(format!("The phone helper didn't answer ({error}).")))?;
        let answer: Answer = serde_json::from_slice(&answer).map_err(|_| none("The phone helper's answer can't be read.".to_string()))?;
        match answer {
            Answer { error: Some(error), .. } => Err(Unanswered::Failed(error)),
            Answer { ok, .. } => Ok((ok.unwrap_or(serde_json::Value::Null), stream)),
        }
    }
}

/// Reads one request from `stream`: None when it isn't one ([`MAX_REQUEST`] at most, one line).
pub(super) fn read_ask(stream: &Stream) -> Option<Ask> {
    let mut line = Vec::new();
    BufReader::new(stream.take(MAX_REQUEST)).read_until(b'\n', &mut line).ok()?;
    if line.last() != Some(&b'\n') {
        return None;
    }
    serde_json::from_slice(&line).ok()
}

/// Writes the answer line.
pub(super) fn answer(mut stream: &Stream, answer: Result<serde_json::Value, String>) -> std::io::Result<()> {
    let answer = match answer {
        Ok(ok) => Answer { ok: Some(ok), error: None },
        Err(error) => Answer { ok: None, error: Some(error) },
    };
    let mut line = serde_json::to_vec(&answer)?;
    line.push(b'\n');
    stream.write_all(&line)
}
