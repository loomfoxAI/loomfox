//! What a run's current turn answers: which conversation of yours (its direct chat, a task's
//! chat, a channel's thread). Kept beside the run's mail (`mail/dispatch-{n}/turn.json`) when the
//! run starts and each time mail is handed to it, so a new message of yours can stop the turn
//! that is answering the same conversation, and never the bot's other work.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::dispatch::Run;
use crate::mail::{self, Mail, Mailbox};

/// The conversation of your direct messages with a bot.
pub const DM: &str = "dm";
/// Mail about none of your conversations (another bot's, a held message).
const OTHER: &str = "other";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    /// The conversation the run was started for.
    #[serde(default)]
    pub home: String,
    /// The conversations the mail last handed to it was about; empty while it is on its first
    /// prompt, which is about `home`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<String>,
    /// The newest of your direct messages it was given ([`message_key`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// When (seconds since the epoch), and how many lines its session file had by then: a turn's
    /// end counts only after them ([`Turn::over`]), however quick it was.
    #[serde(default)]
    pub at: u64,
    #[serde(default)]
    pub lines: usize,
}

impl Turn {
    /// The conversations its current turn answers.
    pub fn conversations(&self) -> Vec<&str> {
        if self.about.is_empty() { vec![self.home.as_str()] } else { self.about.iter().map(String::as_str).collect() }
    }

    /// Whether its agent has said a turn ended since this was handed to it, by its session file.
    pub fn over(&self, session_file: &Path) -> bool {
        self.said(session_file, |status| matches!(status, "ready" | "idle" | "failed"))
    }

    /// Whether its session has had any status since this was handed to it.
    pub fn heard(&self, session_file: &Path) -> bool {
        self.said(session_file, |_| true)
    }

    fn said(&self, session_file: &Path, wanted: impl Fn(&str) -> bool) -> bool {
        let text = std::fs::read_to_string(session_file).unwrap_or_default();
        text.lines().skip(self.lines).filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()).any(|value| {
            value.get("event").and_then(serde_json::Value::as_str) == Some("status")
                && value.get("status").and_then(serde_json::Value::as_str).is_some_and(&wanted)
        })
    }

    /// Which of your direct messages a reply answers, `named` being the one its command names
    /// (each message is given with its own command). Never guessed from what the run is on now: a
    /// command of the turn before may still be running when the next message goes in. Without a
    /// name, only a run still on its first message is sure.
    pub fn answered(&self, named: Option<&str>) -> Option<String> {
        match named {
            Some(named) => self.message.as_deref().filter(|given| covers(given, named)).map(|_| named.to_string()),
            None => self.message.clone().filter(|_| self.about.is_empty()),
        }
    }
}

/// The conversation of a channel's thread (`thread` is its first post's id).
pub fn channel(name: &str, thread: &str) -> String {
    format!("channel:{name}/{thread}")
}

/// The conversation of a task's chat, as `run` names the task.
fn task(run: &Run) -> Option<String> {
    run.task.as_ref().map(|task| format!("task:{}/{task}", run.project))
}

/// Your direct message `key` ([`message_key`]), as mail names what it is about.
pub fn dm_message(key: &str) -> String {
    format!("{DM}@{key}")
}

/// The conversation mail names in its `about`.
pub fn conversation(about: &str) -> &str {
    if about.starts_with("dm@") { DM } else { about }
}

/// The newest of your messages in a direct conversation: its time, and which of yours it is.
pub fn message_key(turns: &[crate::workflow_chat::Turn]) -> Option<String> {
    let mine = turns.iter().filter(|turn| turn.yours());
    let last = mine.clone().next_back()?;
    Some(format!("{}#{}", last.ts, mine.count()))
}

/// Whether a run given your message `given` has `message` too: that one, or an earlier one (a
/// later one is handed over with those before it still unanswered).
pub fn covers(given: &str, message: &str) -> bool {
    let order = |key: &str| key.rsplit_once('#').and_then(|(ts, nth)| Some((ts.to_string(), nth.parse::<usize>().ok()?)));
    order(given) >= order(message)
}

fn file(company: &Path, n: u32) -> PathBuf {
    mail::box_dir(company, &Mailbox::Dispatch(n)).join("turn.json")
}

pub fn read(company: &Path, n: u32) -> Option<Turn> {
    serde_json::from_str(&crate::read_regular(&file(company, n))?).ok()
}

/// What `run` is on: as noted, else by what it was started for (a run from before this was kept).
pub fn of(company: &Path, run: &Run) -> Turn {
    read(company, run.n).unwrap_or_else(|| Turn { home: home_of(company, run), ..Turn::default() })
}

fn home_of(company: &Path, run: &Run) -> String {
    match (task(run), &run.channel) {
        (Some(task), _) => task,
        (None, Some(name)) => channel(name, ""),
        (None, None) if crate::workflow_chat::is_dm_run(company, run) => DM.to_string(),
        (None, None) => OTHER.to_string(),
    }
}

fn write(company: &Path, n: u32, turn: &Turn) {
    let path = file(company, n);
    let saved = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| crate::write_atomic(&path, &serde_json::to_vec(turn).unwrap_or_default()));
    if let Err(error) = saved {
        eprintln!("loomfox: {}: {error}", path.display());
    }
}

/// `run` starts, on its first prompt: for `thread` of its channel, or your direct message `message`.
pub fn begin(company: &Path, run: &Run, thread: Option<&str>, message: Option<String>) {
    let home = match (&run.task, &run.channel, thread) {
        (None, Some(name), Some(thread)) => channel(name, thread),
        _ => home_of(company, run),
    };
    write(company, run.n, &Turn { home, about: Vec::new(), message, at: crate::time::now_secs(), lines: 0 });
}

/// `mails` were handed to `run`: its next turn answers them.
pub fn handed(company: &Path, run: &Run, mails: &[Mail]) {
    let before = of(company, run);
    let mut about: Vec<String> = mails.iter().map(|mail| conversation(mail.about.as_deref().unwrap_or(OTHER)).to_string()).collect();
    about.sort();
    about.dedup();
    let message = mails.iter().rev().find_map(|mail| mail.about.as_deref()?.strip_prefix("dm@")).map(str::to_string);
    // Never back to an older one.
    let message = match (message, before.message) {
        (Some(message), Some(before)) if !covers(&message, &before) => Some(before),
        (message, before) => message.or(before),
    };
    let lines = std::fs::read_to_string(&run.session_file).map(|text| text.lines().count()).unwrap_or(0);
    write(company, run.n, &Turn { home: before.home, about, message, at: crate::time::now_secs(), lines });
}
