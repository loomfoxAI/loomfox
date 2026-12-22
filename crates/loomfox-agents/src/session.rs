//! Session records: `projects/{project}/sessions/{YYYY-MM-DD-HHMMSS}-{id}.jsonl`.
//!
//! One file per session, one JSON object per line, append-only. Times are UTC. Each line has
//! `ts` (RFC 3339, UTC) and `event`:
//!
//! ```text
//! {"ts":"2026-12-03T14:05:09Z","event":"start","session":"2026-12-03-140509-3fa2c1","agent":"claude",
//!  "fox":"ren","company":"Kitsune Studio","project":"booking","worktree":"/…/worktrees/ren-fix-auth",
//!  "task":null,"cmd":"claude --settings …"}
//! {"ts":"2026-12-03T14:05:12Z","event":"status","status":"working","detail":"UserPromptSubmit"}
//! {"ts":"2026-12-03T14:06:40Z","event":"status","status":"needs_you","detail":"Claude needs your permission"}
//! {"ts":"2026-12-03T14:09:02Z","event":"exit","code":0}
//! ```
//!
//! `{"event":"relinked","task":null}` changes the task the session belongs to (Loomfox writes it
//! when a task is deleted, and again on its Undo); it says nothing about the session itself.
//!
//! `status` is `working`, `needs_you`, `ready` or `idle`; `detail` is optional. `code` is null
//! when a signal ended the process. The exit line may say `how` it ended (`"how":"closed"`):
//! it is written by [`loomfox_core::run_end`], which also ends the session's dispatch: once, but
//! for `closed` after another end (you closed or dismissed one that had ended), which follows it
//! and is the one read. `{"event":"closed"}`, from files before end reasons, reads the same. The app and the agent hooks both append; each line is one
//! `write` on a file opened for appending, so lines from the two don't interleave.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::SessionStatus;

/// What happened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SessionEvent {
    Start {
        session: String,
        /// `claude`, `codex`, `shell`, ...
        agent: String,
        fox: Option<String>,
        company: Option<String>,
        project: Option<String>,
        worktree: String,
        task: Option<String>,
        cmd: String,
        /// The agent's own arguments as first started, before Loomfox's hooks and without a first
        /// prompt: what recovery starts it with again ([`SessionEvent::Resumed`]).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        /// The agent's conversation id, when Loomfox chose it at launch (Claude Code's
        /// `--session-id`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<String>,
    },
    /// The agent's conversation id as it reported it (Codex's `thread-id`), once.
    Conversation {
        id: String,
    },
    /// The program went with the session host and was started again in its place, in this same
    /// session (and run): an exit line before this one doesn't count. `restored`: it resumed its
    /// own conversation. Files from before [`SessionEvent::Restarted`] also have `false` here for
    /// a fresh start.
    Resumed {
        cmd: String,
        restored: bool,
        /// A fresh start's new conversation id, when Loomfox chose it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<String>,
    },
    /// Like [`SessionEvent::Resumed`], but no conversation id was known: its agent started a
    /// new conversation in its place (`conversation`, when Loomfox chose its id).
    Restarted {
        cmd: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<String>,
    },
    Status {
        status: SessionStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    Exit {
        code: Option<i32>,
        /// How it ended, when Loomfox knows more than the code: `exited`, `closed` (by you),
        /// `host_lost`, `folder_gone` ([`loomfox_core::run_end::How::word`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        how: Option<String>,
    },
    /// You ended it on purpose. Read only: files from before end reasons have it; what Loomfox
    /// writes now is the exit line's `how: closed` ([`loomfox_core::run_end::How::Closed`]).
    Closed,
    /// The agent's own transcript (Claude Code's `transcript_path`), where its token usage is
    /// read from. Written once per path.
    Transcript {
        path: String,
    },
    /// The task the session belongs to from here on, instead of its start's (None: none).
    /// Loomfox writes it, never the agent: deleting a task unlinks its sessions, and Undo links
    /// them again. Not something the session did.
    Relinked {
        task: Option<String>,
    },
    /// The call the permission prompt on the next line is about: its tool and whole input as a
    /// key (`loomfox_core::approval::command::call_key`), which the chat finds the call by.
    Asked {
        key: String,
    },
}

/// One line of a session file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub ts: String,
    #[serde(flatten)]
    pub event: SessionEvent,
}

impl Record {
    pub fn now(event: SessionEvent) -> Self {
        Self { ts: rfc3339(SystemTime::now()), event }
    }
}

/// Appends `event` to the session file at `path`, as one line.
pub fn append(path: &Path, event: SessionEvent) -> io::Result<()> {
    append_record(path, &Record::now(event))
}

/// [`append`], for something that happened at the record's own time.
pub fn append_record(path: &Path, record: &Record) -> io::Result<()> {
    let mut line = serde_json::to_string(record).map_err(io::Error::other)?;
    line.push('\n');
    let mut file = OpenOptions::new().append(true).create(true).open(path)?;
    file.write_all(line.as_bytes())
}

/// Every record of a session file. Lines that don't parse are skipped.
pub fn read(path: &Path) -> io::Result<Vec<Record>> {
    let file = File::open(path)?;
    Ok(BufReader::new(file).lines().map_while(Result::ok).filter_map(|line| serde_json::from_str(&line).ok()).collect())
}

/// The task a session belongs to now: the last [`SessionEvent::Relinked`]'s, else its start's.
pub fn task_of(records: &[Record]) -> Option<String> {
    records
        .iter()
        .rev()
        .find_map(|record| match &record.event {
            SessionEvent::Relinked { task } => Some(task.clone()),
            SessionEvent::Start { task, .. } => Some(task.clone()),
            _ => None,
        })
        .flatten()
}

/// The last status a session reported, if any.
pub fn latest_status(records: &[Record]) -> Option<SessionStatus> {
    records.iter().rev().find_map(|record| match record.event {
        SessionEvent::Status { status, .. } => Some(status),
        _ => None,
    })
}

/// The agent's conversation id, the newest word on it first: the one it reported (Codex's
/// thread id), its transcript's name (Claude Code's `{id}.jsonl`, which also follows a
/// `/clear`), the one Loomfox chose for a fresh start after the host went, else the one at its
/// start: chosen then, or given as `--session-id` in its arguments or command line (files from
/// before the start kept it).
pub fn conversation(records: &[Record]) -> Option<String> {
    newest_conversation(records).filter(|id| loomfox_core::agents::valid_conversation_id(id))
}

/// [`conversation`], whatever it reads as: what the file says now, a valid id or not.
pub fn newest_conversation(records: &[Record]) -> Option<String> {
    for record in records.iter().rev() {
        match &record.event {
            SessionEvent::Conversation { id } => return Some(id.clone()),
            SessionEvent::Transcript { path } => {
                if let Some(id) = Path::new(path).file_stem().and_then(|stem| stem.to_str()).filter(|id| !id.is_empty()) {
                    return Some(id.to_string());
                }
            },
            SessionEvent::Restarted { conversation, .. } | SessionEvent::Resumed { restored: false, conversation, .. } => {
                return conversation.clone();
            },
            SessionEvent::Start { conversation, args, cmd, .. } => {
                return conversation.clone().or_else(|| session_id_in(args.iter().map(String::as_str)).or_else(|| session_id_in(words(cmd))));
            },
            _ => {},
        }
    }
    None
}

/// The value after `--session-id` among `args`.
fn session_id_in<'a>(args: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut args = args;
    while let Some(arg) = args.next() {
        if arg == "--session-id" {
            return args.next().filter(|id| !id.is_empty()).map(str::to_string);
        }
        if let Some(id) = arg.strip_prefix("--session-id=").filter(|id| !id.is_empty()) {
            return Some(id.to_string());
        }
    }
    None
}

/// The words of a recorded command line, each without the single quotes Loomfox puts around it.
fn words(cmd: &str) -> impl Iterator<Item = &str> {
    cmd.split_whitespace().map(|word| word.trim_matches('\''))
}

/// A new session file in `sessions_dir`.
#[derive(Clone, Debug)]
pub struct SessionFile {
    /// `{YYYY-MM-DD-HHMMSS}-{id}`, also the file stem.
    pub id: String,
    pub path: PathBuf,
}

impl SessionFile {
    /// Picks a name in `sessions_dir` (creating that folder, but not its parent: a project
    /// folder that is gone stays gone) without writing the file yet.
    pub fn new(sessions_dir: &Path) -> io::Result<Self> {
        match std::fs::create_dir(sessions_dir) {
            Ok(()) => {},
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && sessions_dir.is_dir() => {},
            Err(error) => return Err(error),
        }
        let now = SystemTime::now();
        let since_epoch = now.duration_since(UNIX_EPOCH).unwrap_or_default();
        let (date, time) = civil(since_epoch.as_secs());
        // Short and unique enough within one second: nanoseconds mixed with the process id.
        let entropy = since_epoch.subsec_nanos() ^ std::process::id().rotate_left(16);
        let id = format!("{date}-{}-{:06x}", time.replace(':', ""), entropy & 0xff_ffff);
        Ok(Self { path: sessions_dir.join(format!("{id}.jsonl")), id })
    }
}

/// Follows a session file as other processes append to it.
#[derive(Debug)]
pub struct Tail {
    path: PathBuf,
    offset: u64,
}

impl Tail {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), offset: 0 }
    }

    /// Records appended since the last call. Only whole lines are read, so a line still being
    /// written is picked up next time.
    pub fn poll(&mut self) -> Vec<Record> {
        let Ok(mut file) = File::open(&self.path) else {
            return Vec::new();
        };
        let Ok(len) = file.metadata().map(|meta| meta.len()) else {
            return Vec::new();
        };
        if len <= self.offset || file.seek(SeekFrom::Start(self.offset)).is_err() {
            return Vec::new();
        }
        let mut text = String::new();
        if file.read_to_string(&mut text).is_err() {
            return Vec::new();
        }
        let Some(end) = text.rfind('\n') else {
            return Vec::new();
        };
        self.offset += end as u64 + 1;
        text[..end].lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }
}

/// When a session's age counts from: the last time it finished a turn (it reported ready or
/// failed, or its program exited), else when it started. Feed it the session's records in order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TurnClock {
    started: Option<u64>,
    finished: Option<u64>,
}

impl TurnClock {
    pub fn feed(&mut self, record: &Record) {
        let Some(at) = loomfox_core::time::parse_rfc3339(&record.ts) else { return };
        match &record.event {
            SessionEvent::Start { .. } => {
                self.started.get_or_insert(at);
            },
            // Codex reports every finished turn as ready, with nothing in between.
            SessionEvent::Status { status: SessionStatus::Ready | SessionStatus::Failed, .. } | SessionEvent::Exit { .. } => {
                self.finished = Some(at);
            },
            SessionEvent::Status { .. }
            | SessionEvent::Transcript { .. }
            | SessionEvent::Closed
            | SessionEvent::Conversation { .. }
            | SessionEvent::Resumed { .. }
            | SessionEvent::Restarted { .. }
            | SessionEvent::Relinked { .. }
            | SessionEvent::Asked { .. } => {},
        }
    }

    /// Unix seconds, or None before the start record is read.
    pub fn since(&self) -> Option<u64> {
        self.finished.or(self.started)
    }
}

use loomfox_core::time::civil;
pub use loomfox_core::time::rfc3339;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_file_never_recreates_a_missing_project() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("booking");
        assert!(SessionFile::new(&project.join("sessions")).is_err());
        assert!(!project.exists());
        std::fs::create_dir(&project).unwrap();
        SessionFile::new(&project.join("sessions")).unwrap();
        SessionFile::new(&project.join("sessions")).unwrap();
        assert!(project.join("sessions").is_dir());
    }

    fn start() -> SessionEvent {
        SessionEvent::Start {
            session: "s1".into(),
            agent: "claude".into(),
            fox: Some("ren".into()),
            company: Some("Kitsune".into()),
            project: Some("booking".into()),
            worktree: "/p/worktrees/ren-x".into(),
            task: None,
            cmd: "claude".into(),
            args: Vec::new(),
            conversation: None,
        }
    }

    #[test]
    fn the_clock_counts_from_the_last_finished_turn_else_the_start() {
        let at = |ts: &str, event| Record { ts: ts.into(), event };
        let status = |status| SessionEvent::Status { status, detail: None };
        let mut clock = TurnClock::default();
        assert_eq!(clock.since(), None);
        clock.feed(&at("2026-12-03T14:05:09Z", start()));
        let started = loomfox_core::time::parse_rfc3339("2026-12-03T14:05:09Z");
        assert_eq!(clock.since(), started);
        clock.feed(&at("2026-12-03T14:05:12Z", status(SessionStatus::Working)));
        clock.feed(&at("2026-12-03T14:06:40Z", status(SessionStatus::NeedsYou)));
        assert_eq!(clock.since(), started, "asking isn't finishing");
        clock.feed(&at("2026-12-03T14:07:00Z", status(SessionStatus::Ready)));
        assert_eq!(clock.since(), loomfox_core::time::parse_rfc3339("2026-12-03T14:07:00Z"));
        clock.feed(&at("2026-12-03T14:08:00Z", status(SessionStatus::Working)));
        clock.feed(&at("2026-12-03T14:09:00Z", status(SessionStatus::Ready)));
        assert_eq!(clock.since(), loomfox_core::time::parse_rfc3339("2026-12-03T14:09:00Z"));
        clock.feed(&at("2026-12-03T14:10:00Z", SessionEvent::Exit { code: Some(1), how: None }));
        assert_eq!(clock.since(), loomfox_core::time::parse_rfc3339("2026-12-03T14:10:00Z"));
        clock.feed(&at("2026-12-03T14:11:00Z", start()));
        assert_eq!(clock.since(), loomfox_core::time::parse_rfc3339("2026-12-03T14:10:00Z"), "only the first start counts");
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), ("1970-01-01".into(), "00:00:00".into()));
        assert_eq!(civil(951_782_400), ("2000-02-29".into(), "00:00:00".into()));
        assert_eq!(civil(1_796_303_109), ("2026-12-03".into(), "13:05:09".into()));
    }

    #[test]
    fn round_trips_records() {
        let dir = tempfile::tempdir().unwrap();
        let file = SessionFile::new(&dir.path().join("sessions")).unwrap();
        assert!(file.path.to_string_lossy().ends_with(".jsonl"));
        append(&file.path, start()).unwrap();
        append(&file.path, SessionEvent::Status { status: SessionStatus::Working, detail: None }).unwrap();
        append(&file.path, SessionEvent::Status { status: SessionStatus::NeedsYou, detail: Some("permission".into()) })
            .unwrap();
        append(&file.path, SessionEvent::Exit { code: Some(0), how: None }).unwrap();

        let records = read(&file.path).unwrap();
        assert_eq!(records.len(), 4);
        assert_eq!(records[0].event, start());
        assert_eq!(latest_status(&records), Some(SessionStatus::NeedsYou));
        assert_eq!(records[3].event, SessionEvent::Exit { code: Some(0), how: None });
        assert!(records[0].ts.ends_with('Z') && records[0].ts.len() == 20);
    }

    #[test]
    fn writes_the_documented_shape() {
        let line = serde_json::to_value(Record {
            ts: "t".into(),
            event: SessionEvent::Status { status: SessionStatus::NeedsYou, detail: None },
        })
        .unwrap();
        assert_eq!(line, serde_json::json!({"ts": "t", "event": "status", "status": "needs_you"}));
        let exit = serde_json::to_value(Record { ts: "t".into(), event: SessionEvent::Exit { code: None, how: None } }).unwrap();
        assert_eq!(exit, serde_json::json!({"ts": "t", "event": "exit", "code": null}));
        let parsed: Record =
            serde_json::from_str(r#"{"ts":"t","event":"status","status":"ready","detail":"Stop"}"#).unwrap();
        assert_eq!(parsed.event, SessionEvent::Status { status: SessionStatus::Ready, detail: Some("Stop".into()) });
    }

    #[test]
    fn tail_reads_only_new_whole_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let mut tail = Tail::new(&path);
        assert!(tail.poll().is_empty());
        append(&path, start()).unwrap();
        assert_eq!(tail.poll().len(), 1);
        assert!(tail.poll().is_empty());
        // Half a line: not read until it ends.
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(br#"{"ts":"t","event":"exit","#).unwrap();
        assert!(tail.poll().is_empty());
        file.write_all(b"\"code\":3}\n").unwrap();
        assert_eq!(tail.poll()[0].event, SessionEvent::Exit { code: Some(3), how: None });
        // Garbage lines are skipped.
        file.write_all(b"not json\n").unwrap();
        assert!(tail.poll().is_empty());
    }
}
