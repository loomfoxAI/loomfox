//! What happened in a company, newest last: `companies/{co}/activity.jsonl`, one JSON object a
//! line, only ever appended to. Home's Recent activity and the task page read it.
//!
//! ```text
//! {"ts":"2026-12-07T04:12:00Z","by":"GOD","verb":"started","task":"ALX-4","title":"Draft the shop page","fox":"sam"}
//! ```
//!
//! `by` is who did it: the worker whose agent ran the command (`LOOMFOX_FOX`), else `GOD` (you,
//! in the app or a shell of your own). Writing it is best effort: a failed append never fails
//! the change it describes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::time;

/// What happened. Stored as its lowercase name.
pub mod verb {
    pub const CREATED: &str = "created";
    pub const STARTED: &str = "started";
    pub const REVIEW: &str = "review";
    pub const DONE: &str = "done";
    pub const DISCARDED: &str = "discarded";
    pub const TODO: &str = "todo";
    pub const ASSIGNED: &str = "assigned";
    /// A task's title or description was changed (`detail`: `title`, `description` or `title and
    /// description`; what it was before is in the task's edits).
    pub const EDITED: &str = "edited";
    pub const HIRE_PROPOSED: &str = "hire_proposed";
    pub const HIRED: &str = "hired";
    pub const REMOVED: &str = "removed";
    pub const BUDGET_ALERT: &str = "budget_alert";
    /// A worker reached its hard monthly budget and Loomfox paused it (`fox`: the worker,
    /// `detail`: the limit, "$60").
    pub const BUDGET_PAUSED: &str = "budget_paused";
    /// A workflow's scheduled run came and went while Loomfox was closed (`task`: the
    /// workflow's id, `title`: its name, `detail`: the slot).
    pub const WORKFLOW_MISSED: &str = "workflow_missed";
    /// A task's agent asks (`detail`: the question).
    pub const ASKED: &str = "asked";
    /// A task's agent ended its turn without `loomfox done`.
    pub const STOPPED: &str = "stopped";
    /// A task's agent program went away mid-work.
    pub const INTERRUPTED: &str = "interrupted";
    /// A task's agent failed (`detail`: why).
    pub const FAILED: &str = "failed";
    /// A worker's manager changed (`fox`: the worker, `detail`: "{old}>{new}", worker ids or
    /// `GOD`).
    pub const REPORTS_TO: &str = "reports_to";
    /// You marked a bot's answer on a task (`task`, `fox`: the bot, `detail`: "good <ts>
    /// <session>", "bad …" or "cleared …", `ts` the answer's in the task's chat, `session` the
    /// id of the session that gave it, when it came from one). For an answer in a direct
    /// message: no `task`, `fox` the bot, `ts` the answer's in the conversation.
    pub const RATED: &str = "rated";
    /// You reset a task's worktree to a commit its bot made (`task`, `fox`: the bot, `detail`:
    /// [`crate::checkpoint::Saved::detail`]).
    pub const RESTORED: &str = "restored";
    /// You sent your message on a task again with Retry (`task`, `detail`: the time of the
    /// message it sent, as the task's chat has it). In a direct message: no `task`, `fox` the
    /// bot, `detail` the time of the message it sent there.
    pub const RETRIED: &str = "retried";
    /// You took a restore back (`task`, `detail`: the same as its `restored` line's).
    pub const UNRESTORED: &str = "unrestored";
    /// You deleted a task: it is in the Trash (`task`, `title`).
    pub const DELETED: &str = "deleted";
    /// You brought a deleted task back with Undo (`task`, `title`).
    pub const UNDELETED: &str = "undeleted";
}

/// The `detail` of a status line you made from your phone. Bots can write this file too, so a
/// line saying it is yours counts only when [`resolve`] finds it kept as yours.
pub const PHONE: &str = "phone";

/// The verbs of a task's status moves.
const STATUS: [&str; 5] = [verb::STARTED, verb::REVIEW, verb::DONE, verb::TODO, verb::DISCARDED];

/// Where your own status moves are kept, as Loomfox wrote them in-process when you made them
/// (the status picker, Start, the phone): the app's own state folder (`LOOMFOX_STATE_DIR`),
/// never a folder a bot works in. Each is its whole line, with its own random `mv` id.
fn yours_file(company: &Path) -> Option<PathBuf> {
    // FNV-1a: stable across runs, unlike the std hasher.
    let hash = company.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    Some(crate::git::state_file("your-moves")?.join(format!("{hash:016x}.jsonl")))
}

/// A fresh move id: random, so a bot can't guess the next one.
fn move_id() -> Option<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Gives `event`, a status move of yours written in this process, a move id and keeps it where
/// bots can't write, before it goes into `activity.jsonl`. Best effort, as the line itself is:
/// a move that can't be kept is written without an id, and reads as no one's.
pub(crate) fn keep_yours(company: &Path, event: &mut Event) {
    if event.by != crate::fox::GOD || !STATUS.contains(&event.verb.as_str()) {
        return;
    }
    let (Some(file), Some(id)) = (yours_file(company), move_id()) else { return };
    event.mv = Some(id);
    let kept = serde_json::to_string(event).ok().and_then(|mut line| {
        line.push('\n');
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        crate::fs::append_line(&file, line.as_bytes()).ok()
    });
    if kept.is_none() {
        event.mv = None;
    }
}

/// Works out once, over `events` in file order (the whole of `activity.jsonl`), which status
/// lines are yours: a line by GOD counts only when it carries a move id kept as yours with
/// every field the same, and only the first such line of each id. Every view shows events as
/// this left them ([`Event::shown`]) and never decides it again.
pub fn resolve(company: &Path, events: &mut [Event]) {
    let text = yours_file(company).and_then(|file| crate::read_regular(&file)).unwrap_or_default();
    let mut kept: std::collections::HashMap<String, Event> = std::collections::HashMap::new();
    for event in text.lines().filter_map(|line| serde_json::from_str::<Event>(line).ok()) {
        if let Some(id) = event.mv.clone() {
            kept.entry(id).or_insert(event);
        }
    }
    for event in events.iter_mut() {
        event.yours = false;
        if event.by != crate::fox::GOD || !STATUS.contains(&event.verb.as_str()) {
            continue;
        }
        if let Some(id) = &event.mv
            && kept.get(id).is_some_and(|mine| mine == event)
        {
            kept.remove(id.as_str());
            event.yours = true;
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub ts: String,
    pub by: String,
    pub verb: String,
    /// The task's short id (`ALX-4`), or its number where it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The worker it is about: the task's, the one hired, removed or near its budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fox: Option<String>,
    /// A few more words: a percentage, a month.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// A status move of yours: its id, as kept where bots can't write ([`keep_yours`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mv: Option<String>,
    /// Set by [`resolve`] only, never read from the file: the line is a status move of yours.
    #[serde(skip)]
    pub yours: bool,
}

impl Event {
    pub fn new(verb: &str) -> Self {
        Self { ts: time::now(), by: actor(), verb: verb.to_string(), ..Self::default() }
    }

    pub fn task(mut self, id: Option<String>, title: &str) -> Self {
        self.task = id;
        self.title = Some(title.to_string());
        self
    }

    pub fn fox(mut self, fox: Option<&str>) -> Self {
        self.fox = fox.map(str::to_string).filter(|fox| !fox.is_empty());
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// This event as a view shows it: a status move that says it is yours but that [`resolve`]
    /// didn't find yours is no one's (`by` empty, no phone), since a bot may have written it.
    pub fn shown(&self) -> Event {
        let mut shown = self.clone();
        if self.by == crate::fox::GOD && STATUS.contains(&self.verb.as_str()) && !self.yours {
            shown.by = String::new();
            if shown.detail.as_deref() == Some(PHONE) {
                shown.detail = None;
            }
        }
        shown
    }
}

/// Who is acting: the worker an agent runs as, else you.
pub fn actor() -> String {
    std::env::var("LOOMFOX_FOX").ok().map(|fox| fox.trim().to_string()).filter(|fox| !fox.is_empty()).unwrap_or_else(
        || crate::fox::GOD.to_string(),
    )
}

pub fn file(company: &Path) -> PathBuf {
    company.join("activity.jsonl")
}

/// Appends `event`. One `write` of one line in append mode, so lines from several writers don't
/// interleave.
pub fn append(company: &Path, event: &Event) {
    let Ok(mut line) = serde_json::to_string(event) else { return };
    line.push('\n');
    let path = file(company);
    let _ = crate::fs::append_line(&path, line.as_bytes());
}

/// The latest `limit` events, newest first. Lines that don't parse are skipped.
pub fn recent(company: &Path, limit: usize) -> Vec<Event> {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    // Which lines are yours is worked out over the whole file, in its order, before any is left out.
    let mut events: Vec<Event> = text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
    resolve(company, &mut events);
    events.into_iter().rev().take(limit).collect()
}

/// Whether an event with `verb` about `fox` was written at or after `since` (RFC 3339).
pub fn has_since(company: &Path, verb: &str, fox: &str, since: &str) -> bool {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    text.lines().rev().filter_map(|line| serde_json::from_str::<Event>(line).ok()).take_while(|event| event.ts.as_str() >= since).any(
        |event| event.verb == verb && event.fox.as_deref() == Some(fox),
    )
}

/// The newest event with `verb` about `fox`.
pub fn latest(company: &Path, verb: &str, fox: &str) -> Option<Event> {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    text.lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Event>(line).ok())
        .find(|event| event.verb == verb && event.fox.as_deref() == Some(fox))
}

/// How many events with `verb` about `fox` were written at or after `since` (RFC 3339).
pub fn count_since(company: &Path, verb: &str, fox: &str, since: &str) -> usize {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    text.lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Event>(line).ok())
        .take_while(|event| event.ts.as_str() >= since)
        .filter(|event| event.verb == verb && event.fox.as_deref() == Some(fox))
        .count()
}

/// Whether an event with `verb` about task `task` was written at or after `since` (RFC 3339).
pub fn has_task_since(company: &Path, verb: &str, task: &str, since: &str) -> bool {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    text.lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Event>(line).ok())
        .take_while(|event| event.ts.as_str() >= since)
        .any(|event| event.verb == verb && event.task.as_deref() == Some(task))
}

/// When each task (by id) last moved status (to do, started, review, done, discarded), in Unix
/// seconds: a session that was over before then no longer speaks for it.
pub fn status_moves(company: &Path) -> std::collections::HashMap<String, u64> {
    const MOVES: [&str; 5] = [verb::TODO, verb::STARTED, verb::REVIEW, verb::DONE, verb::DISCARDED];
    let mut moves = std::collections::HashMap::new();
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    for event in text.lines().filter_map(|line| serde_json::from_str::<Event>(line).ok()) {
        let (Some(task), Some(at)) = (event.task, time::parse_rfc3339(&event.ts)) else { continue };
        if MOVES.contains(&event.verb.as_str()) {
            let slot = moves.entry(task).or_insert(at);
            *slot = (*slot).max(at);
        }
    }
    moves
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn status_moves_keep_each_tasks_latest_move_only() {
        let dir = tempfile::tempdir().unwrap();
        let at = |ts: &str, verb: &str, task: &str| Event { ts: ts.into(), ..Event::new(verb).task(Some(task.into()), "T") };
        append(dir.path(), &at("2026-12-09T15:00:00Z", verb::STARTED, "KTS-7"));
        append(dir.path(), &at("2026-12-09T18:40:00Z", verb::REVIEW, "KTS-7"));
        append(dir.path(), &at("2026-12-10T09:00:00Z", verb::ASKED, "KTS-7"));
        append(dir.path(), &at("2026-12-09T10:00:00Z", verb::TODO, "KTS-8"));
        let moves = status_moves(dir.path());
        assert_eq!(moves.get("KTS-7"), time::parse_rfc3339("2026-12-09T18:40:00Z").as_ref());
        assert_eq!(moves.get("KTS-8"), time::parse_rfc3339("2026-12-09T10:00:00Z").as_ref());
        assert_eq!(moves.len(), 2);
    }

    #[test]
    fn events_append_and_read_back_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        append(dir.path(), &Event::new(verb::CREATED).task(Some("ALX-1".into()), "Plan").fox(Some("reed")));
        append(dir.path(), &Event::new(verb::STARTED).task(Some("ALX-1".into()), "Plan").fox(Some("reed")));
        std::fs::OpenOptions::new().append(true).open(file(dir.path())).unwrap().write_all(b"not json\n").unwrap();
        let events = recent(dir.path(), 10);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].verb, "started");
        assert_eq!(events[1].task.as_deref(), Some("ALX-1"));
        assert_eq!(events[0].by, "GOD");
        assert!(has_since(dir.path(), verb::STARTED, "reed", "2000-01-01T00:00:00Z"));
        assert!(!has_since(dir.path(), verb::STARTED, "sam", "2000-01-01T00:00:00Z"));
        assert!(!has_since(dir.path(), verb::STARTED, "reed", "9999-01-01T00:00:00Z"));
        assert!(has_task_since(dir.path(), verb::STARTED, "ALX-1", "2000-01-01T00:00:00Z"));
        assert!(!has_task_since(dir.path(), verb::STARTED, "ALX-2", "2000-01-01T00:00:00Z"));
        assert!(!has_task_since(dir.path(), verb::REVIEW, "ALX-1", "2000-01-01T00:00:00Z"));
    }

    #[test]
    fn a_workers_latest_event_and_count_since() {
        let dir = tempfile::tempdir().unwrap();
        let at = |ts: &str, verb: &str, fox: &str| Event { ts: ts.into(), ..Event::new(verb).fox(Some(fox)) };
        append(dir.path(), &at("2026-11-28T09:00:00Z", verb::HIRED, "wren"));
        append(dir.path(), &at("2026-11-30T09:00:00Z", verb::DONE, "wren"));
        append(dir.path(), &at("2026-12-02T09:00:00Z", verb::DONE, "wren"));
        append(dir.path(), &at("2026-12-03T09:00:00Z", verb::DONE, "fern"));
        append(dir.path(), &at("2026-12-04T09:00:00Z", verb::DONE, "wren"));
        assert_eq!(latest(dir.path(), verb::HIRED, "wren").map(|e| e.ts).as_deref(), Some("2026-11-28T09:00:00Z"));
        assert_eq!(latest(dir.path(), verb::DONE, "wren").map(|e| e.ts).as_deref(), Some("2026-12-04T09:00:00Z"));
        assert_eq!(latest(dir.path(), verb::HIRED, "fern"), None);
        assert_eq!(count_since(dir.path(), verb::DONE, "wren", "2026-12-01T00:00:00Z"), 2);
    }
}
