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

/// The `detail` of a status line the `loomfox` command line wrote as you. Bots run the same
/// command as the same user, so it reads as no one's until you say in the app that it was you
/// ([`confirm_terminal`]).
pub const TERMINAL: &str = "terminal";

/// How long a move from the command line waits for you to say whether it was you. After that it
/// stays no one's, quietly.
pub const ASK_FOR_SECS: u64 = 24 * 60 * 60;

/// Set once by the `loomfox` command line for the command it runs: its status moves as you are
/// [`TERMINAL`] moves. Never set in the app, the session host or the phone's bridge.
static FROM_TERMINAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Says this process is the `loomfox` command line running a command typed in a shell.
pub fn set_from_terminal() {
    FROM_TERMINAL.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn from_terminal() -> bool {
    FROM_TERMINAL.load(std::sync::atomic::Ordering::Relaxed)
}

/// The verbs of a task's status moves.
const STATUS: [&str; 5] = [verb::STARTED, verb::REVIEW, verb::DONE, verb::TODO, verb::DISCARDED];

/// Where your own status moves are kept, as Loomfox wrote them in-process when you made them
/// (the status picker, Start, the phone): the app's own state folder (`LOOMFOX_STATE_DIR`),
/// never a folder a bot works in. Each is its whole line, with its own random `mv` id.
/// By the company folder as it is on disk ([`crate::fs::folder_key`]): a company removed and
/// made again at the same path starts with no moves kept, so its old ones can't be replayed.
fn yours_file(company: &Path) -> Option<PathBuf> {
    let key = crate::fs::folder_key(company)?;
    Some(crate::git::state_file("your-moves")?.join(format!("{key}.jsonl")))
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

/// Marks `event`, a status move as you from the command line, as a [`TERMINAL`] move from
/// status `from`, with a fresh move id. The id is not kept: only a click in the app keeps it
/// ([`confirm_terminal`]), so until then the line is no one's.
pub(crate) fn stamp_terminal(event: &mut Event, from: &str) {
    if event.by != crate::fox::GOD || !STATUS.contains(&event.verb.as_str()) {
        return;
    }
    let Some(id) = move_id() else { return };
    event.mv = Some(id);
    event.detail = Some(TERMINAL.to_string());
    event.from = Some(from.to_string());
}

/// Where you said a move from the command line wasn't you: beside the kept moves, in the app's
/// own state folder. Each line is the move's whole line.
fn not_yours_file(company: &Path) -> Option<PathBuf> {
    let file = yours_file(company)?;
    Some(file.with_extension("not-yours.jsonl"))
}

fn ids_in(file: Option<PathBuf>) -> std::collections::HashSet<String> {
    let text = file.and_then(|file| crate::read_regular(&file)).unwrap_or_default();
    text.lines().filter_map(|line| serde_json::from_str::<Event>(line).ok()).filter_map(|event| event.mv).collect()
}

/// Whether `event` is a well-formed move from the command line: every field prints as itself
/// (the shared [`crate::visible::needs_escape`] rule: no control, line break or invisible
/// character), a move id as [`move_id`] makes them, a status it left and one it reached that
/// tasks have, and a task in `tasks` (the company's, by short id) whose own record has the
/// line's title and bot. Anything else is never asked about: it stays no one's.
fn well_formed(event: &Event, tasks: &std::collections::HashMap<String, crate::task::Task>) -> bool {
    let fields = [Some(&event.ts), Some(&event.by), Some(&event.verb), event.task.as_ref(), event.title.as_ref(), event.fox.as_ref(), event.detail.as_ref(), event.mv.as_ref(), event.from.as_ref()];
    let plain = fields.iter().flatten().all(|text| !crate::visible::needs_escape(text));
    let id_ok = event.mv.as_deref().is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')));
    let from_ok = event.from.as_deref().is_some_and(|from| crate::task::TaskStatus::parse(from).is_ok());
    let task_ok = event.task.as_ref().and_then(|id| tasks.get(id)).is_some_and(|task| {
        event.title.as_deref() == Some(task.title.as_str())
            && event.fox == task.fox
            && !crate::visible::needs_escape(&task.title)
            && task.fox.as_deref().is_none_or(|fox| !crate::visible::needs_escape(fox))
    });
    plain && id_ok && from_ok && task_ok && STATUS.contains(&event.verb.as_str())
}

/// The company's tasks, by short id.
fn tasks_by_id(company: &Path) -> std::collections::HashMap<String, crate::task::Task> {
    let Some(view) = crate::Company::open(company) else { return Default::default() };
    view.projects()
        .iter()
        .flat_map(|project| crate::task::list(project, &[], &|id: &str| id.to_string()))
        .filter_map(|task| Some((task.id.clone()?, task)))
        .collect()
}

/// The status moves the command line made as you in the last [`ASK_FOR_SECS`] that you haven't
/// said yes or no to, oldest first, each as its line reads. Only a line whose move id is on no
/// other line and isn't kept yet counts: anything else is left alone.
pub fn pending_terminal(company: &Path, now: u64) -> Vec<Event> {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    let mut events: Vec<Event> = text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
    resolve(company, &mut events);
    let kept = ids_in(yours_file(company));
    let declined = ids_in(not_yours_file(company));
    let tasks = tasks_by_id(company);
    let mut lines: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for id in events.iter().filter_map(|event| event.mv.as_deref()) {
        *lines.entry(id).or_default() += 1;
    }
    events
        .iter()
        .filter(|event| event.by == crate::fox::GOD && STATUS.contains(&event.verb.as_str()) && event.detail.as_deref() == Some(TERMINAL))
        .filter(|event| !event.yours && !event.disowned)
        .filter(|event| {
            event.mv.as_deref().is_some_and(|id| lines.get(id) == Some(&1) && !kept.contains(id) && !declined.contains(id))
        })
        .filter(|event| time::parse_rfc3339(&event.ts).is_some_and(|at| at <= now + 60 && now.saturating_sub(at) < ASK_FOR_SECS))
        .filter(|event| well_formed(event, &tasks))
        .cloned()
        .collect()
}

/// You said, with a click in the app, that `shown` (a move as [`pending_terminal`] gave it) was
/// you: it is kept as yours, as a move you made in the app is, and [`resolve`] reads it so. Only
/// while that very line still waits, unchanged; otherwise nothing is written.
pub fn confirm_terminal(company: &Path, shown: &Event, now: u64) -> Result<(), String> {
    answer_terminal(company, shown, now, yours_file(company))
}

/// You said `shown` wasn't you: it stays no one's, stops asking, and the task's history says so.
pub fn decline_terminal(company: &Path, shown: &Event, now: u64) -> Result<(), String> {
    answer_terminal(company, shown, now, not_yours_file(company))
}

fn answer_terminal(company: &Path, shown: &Event, now: u64, into: Option<PathBuf>) -> Result<(), String> {
    let Some(file) = into else { return Err("No state folder to keep it in.".into()) };
    if !pending_terminal(company, now).iter().any(|waiting| waiting == shown) {
        return Err("That move changed or was answered already.".into());
    }
    let mut line = serde_json::to_string(&Event { yours: false, disowned: false, ..shown.clone() }).map_err(|error| error.to_string())?;
    line.push('\n');
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    crate::fs::append_line(&file, line.as_bytes()).map_err(|error| error.to_string())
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
    let records = crate::kept::all(crate::kept::Kind::Activity, company);
    for event in events.iter_mut() {
        event.yours = false;
        event.disowned = false;
        if event.by != crate::fox::GOD || !STATUS.contains(&event.verb.as_str()) {
            // Any other line is by who it names only when Loomfox kept it as written; else it is
            // no one's, as a status move that says it is yours and isn't.
            let (id, digest) = kept_id(event);
            if event.by != crate::orchestrate::UNREGISTERED_HANDLE && records.get(&id) != Some(&digest) {
                event.by = String::new();
            }
            continue;
        }
        if let Some(id) = &event.mv
            && kept.get(id).is_some_and(|mine| mine == event)
        {
            kept.remove(id.as_str());
            event.yours = true;
        }
    }
    // Moves from the command line you said weren't you: still no one's, but marked.
    let declined = ids_in(not_yours_file(company));
    if !declined.is_empty() {
        for event in events.iter_mut().filter(|event| !event.yours && event.detail.as_deref() == Some(TERMINAL)) {
            event.disowned = event.mv.as_ref().is_some_and(|id| declined.contains(id));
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
    /// A status move from the command line ([`TERMINAL`]): the status it moved from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Set by [`resolve`] only, never read from the file: the line is a status move of yours.
    #[serde(skip)]
    pub yours: bool,
    /// Set by [`resolve`] only: a move from the command line you said wasn't you.
    #[serde(skip)]
    pub disowned: bool,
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
            if matches!(shown.detail.as_deref(), Some(PHONE | TERMINAL)) {
                shown.detail = None;
            }
            shown.from = None;
        }
        shown
    }
}

/// Who is acting: as the process that writes says ([`tell_actor`]: the CLI asks the session
/// host); in the app and the host, which bots don't run, the worker in `LOOMFOX_FOX`, else you.
pub fn actor() -> String {
    if let Some(told) = ACTOR.get() {
        return told();
    }
    std::env::var("LOOMFOX_FOX").ok().map(|fox| fox.trim().to_string()).filter(|fox| !fox.is_empty()).unwrap_or_else(
        || crate::fox::GOD.to_string(),
    )
}

/// How this process tells who is acting ([`actor`]), set once at start.
pub fn tell_actor(actor: fn() -> String) {
    let _ = ACTOR.set(actor);
}

static ACTOR: std::sync::OnceLock<fn() -> String> = std::sync::OnceLock::new();

pub fn file(company: &Path) -> PathBuf {
    company.join("activity.jsonl")
}

/// Appends `event`. One `write` of one line in append mode, so lines from several writers don't
/// interleave.
pub fn append(company: &Path, event: &Event) {
    let Ok(mut line) = serde_json::to_string(event) else { return };
    line.push('\n');
    let path = file(company);
    // Its record before it can be read, so it is never seen unverified.
    let (id, digest) = kept_id(event);
    crate::kept::keep(crate::kept::Kind::Activity, company, &id, &digest, &serde_json::json!({ "company": company, "event": event }));
    let _ = crate::fs::append_line(&path, line.as_bytes());
}

/// An activity line's record ([`crate::kept`]): it has no id of its own, so its digest names it.
pub fn kept_id(event: &Event) -> (String, String) {
    let digest = crate::kept::digest(event);
    (digest[..40].to_string(), digest)
}

/// The lines of `text` (activity.jsonl) Loomfox kept a record of, as written.
fn kept_lines(company: &Path, text: &str) -> Vec<Event> {
    let kept = crate::kept::all(crate::kept::Kind::Activity, company);
    text.lines()
        .filter_map(|line| serde_json::from_str::<Event>(line).ok())
        .filter(|event| {
            let (id, digest) = kept_id(event);
            kept.get(&id) == Some(&digest)
        })
        .collect()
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
    said_since(company, since, |event| event.verb == verb && event.fox.as_deref() == Some(fox))
}

/// Whether a line matching `wanted`, at or after `since`, counts as said already, for what is
/// written only once ([`has_since`], [`has_task_since`]): a kept one, or one older than
/// Loomfox's records ([`crate::kept::began`]), so the first look after an update says nothing
/// again. A line a bot wrote since counts for nothing: it can't keep an alert from you. Newest
/// first, up to `since`; only a matching line is checked against the records.
fn said_since(company: &Path, since: &str, wanted: impl Fn(&Event) -> bool) -> bool {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    let mut matching = text
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Event>(line).ok())
        .take_while(|event| event.ts.as_str() >= since)
        .filter(|event| wanted(event))
        .peekable();
    if matching.peek().is_none() {
        return false;
    }
    let kept = crate::kept::all(crate::kept::Kind::Activity, company);
    let began = crate::kept::began();
    matching.any(|event| {
        let (id, digest) = kept_id(&event);
        kept.get(&id) == Some(&digest) || began.as_deref().is_none_or(|began| event.ts.as_str() < began)
    })
}

/// The newest event with `verb` about `fox`.
pub fn latest(company: &Path, verb: &str, fox: &str) -> Option<Event> {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    kept_lines(company, &text)
        .into_iter()
        .rev()
        .find(|event| event.verb == verb && event.fox.as_deref() == Some(fox))
}

/// How many events with `verb` about `fox` were written at or after `since` (RFC 3339).
pub fn count_since(company: &Path, verb: &str, fox: &str, since: &str) -> usize {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    kept_lines(company, &text)
        .into_iter()
        .rev()
        .take_while(|event| event.ts.as_str() >= since)
        .filter(|event| event.verb == verb && event.fox.as_deref() == Some(fox))
        .count()
}

/// Whether an event with `verb` about task `task` was written at or after `since` (RFC 3339).
pub fn has_task_since(company: &Path, verb: &str, task: &str, since: &str) -> bool {
    said_since(company, since, |event| event.verb == verb && event.task.as_deref() == Some(task))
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

    /// A line counts as by who it names only when Loomfox kept it as written: a bot's line in
    /// another's name, or a budget alert put in the file by hand, is unverified, and the checks
    /// that look for an alert already sent never see it.
    #[test]
    fn a_line_is_by_who_it_names_only_when_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Event::new(verb::CREATED).task(Some("ALX-1".into()), "Plan").fox(Some("reed"));
        kept.by = "reed".into();
        append(dir.path(), &kept);
        let mut planted = Event::new(verb::BUDGET_ALERT).fox(Some("reed")).detail("80%");
        planted.by = "kit".into();
        let line = format!("{}\n", serde_json::to_string(&planted).unwrap());
        std::fs::OpenOptions::new().append(true).open(file(dir.path())).unwrap().write_all(line.as_bytes()).unwrap();
        let events = recent(dir.path(), 10);
        assert_eq!((events[0].verb.as_str(), events[0].by.as_str()), (verb::BUDGET_ALERT, ""), "no one's");
        assert_eq!((events[1].verb.as_str(), events[1].by.as_str()), (verb::CREATED, "reed"));
        assert!(!has_since(dir.path(), verb::BUDGET_ALERT, "reed", "2000-01-01T00:00:00Z"), "a planted alert sends none");
        assert!(latest(dir.path(), verb::BUDGET_ALERT, "reed").is_none());
        assert_eq!(count_since(dir.path(), verb::BUDGET_ALERT, "reed", "2000-01-01T00:00:00Z"), 0);
        assert!(has_since(dir.path(), verb::CREATED, "reed", "2000-01-01T00:00:00Z"));
        // A line from before Loomfox kept records was said already: not said again, though it
        // is no one's.
        let mut old = Event::new(verb::BUDGET_ALERT).fox(Some("sam")).detail("80%");
        (old.by, old.ts) = ("sam".into(), "2001-01-01T00:00:00Z".into());
        let line = format!("{}\n", serde_json::to_string(&old).unwrap());
        std::fs::OpenOptions::new().append(true).open(file(dir.path())).unwrap().write_all(line.as_bytes()).unwrap();
        assert!(has_since(dir.path(), verb::BUDGET_ALERT, "sam", "2000-01-01T00:00:00Z"));
        assert!(recent(dir.path(), 10).iter().any(|event| event.fox.as_deref() == Some("sam") && event.by.is_empty()));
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
