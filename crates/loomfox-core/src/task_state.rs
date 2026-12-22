//! Where a task stands, from the task and its agent sessions: the one answer every surface
//! (Business mode's Home, tasks and worker cards, Code mode's cards and rows) shows, so none of
//! them guesses and none disagrees.
//!
//! [`derive`] reads only facts: the task's status, its latest session file (what the agent's
//! hooks last said, whether the program exited and how), whether the session host still runs
//! that program, the background jobs its transcript left open, and the clock. [`TaskState::face`]
//! is the one mapping from a state to its label, tone and the two questions every count asks:
//! does it need you, and is something running.
//!
//! A turn that ended without `loomfox done` is [`TaskState::StoppedNoReport`], not still in
//! progress; a program that is gone without saying so (a crash, a kill, the app restarting) is
//! [`TaskState::Interrupted`]; one that went with the session host waits in its place to resume
//! when opened, so it is [`TaskState::Idle`]; working evidence older than [`STALE_AFTER`] says
//! only when it last heard ("No update in 1h"), never that it still works.
//!
//! A session you ended on purpose (closed its tab, or dismissed it) is no longer linked to its
//! task: it doesn't speak for the task, and the task's status stays as it was. A task is formed
//! from any number of sessions, by any bots and you; [`for_session`] is one session's own state,
//! with no task status in it.

use crate::task::{Blocked, TaskStatus};
use crate::usage::Session;

/// Working evidence older than this no longer says the agent works.
pub const STALE_AFTER: u64 = 30 * 60;
/// A task in progress with no agent session on it and no change for this long: no update.
pub const QUIET_TASK_AFTER: u64 = 2 * 60 * 60;

/// What the session host says of a session's program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Liveness {
    /// The host runs it.
    Alive,
    /// The host answered and doesn't run it.
    Gone,
    /// No answer from the host (yet): only the session file counts.
    Unknown,
    /// No answer from the host for longer than a short grace (it is gone, or this app can't
    /// reach it): its session is no longer told as running or asking.
    Unreachable,
}

/// A task's session, as [`derive`] reads it.
#[derive(Clone, Debug)]
pub struct SessionFacts<'a> {
    pub session: &'a Session,
    pub liveness: Liveness,
    /// Background commands its agent left running (Claude Code's `run_in_background` jobs).
    pub open_jobs: Vec<String>,
    /// When the turn its transcript tells of began, while a step of it still runs after its
    /// agent last said its turn ended ([`run_trace::turn_runs`](crate::run_trace::turn_runs)):
    /// a message typed in began it, and its agent (Codex says only when a turn ends) hasn't told
    /// its hooks. None while nothing there runs.
    pub turn_runs: Option<u64>,
}

impl SessionFacts<'_> {
    /// The host's word on its program, `now`: a program started within
    /// [`SPAWN_GRACE`](crate::run_end::SPAWN_GRACE) may not be in the host's latest list yet (it
    /// was taken before the program was spawned, or by another process), so its absence there
    /// says nothing yet: Unknown, never Gone.
    pub fn liveness_at(&self, now: u64) -> Liveness {
        let young = now < self.session.started.saturating_add(crate::run_end::SPAWN_GRACE);
        if self.liveness == Liveness::Gone && young { Liveness::Unknown } else { self.liveness }
    }
}

/// Where a task stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskState {
    /// Not started: no session yet, or none since it went back to the queue.
    Queued,
    /// In progress with no session linked to it: its plain status, Doing.
    NoSession,
    /// The agent is working; `detail` is what its hooks last said.
    Working { detail: Option<String> },
    /// The agent asks: a choice, or permission for a tool.
    NeedsYou { question: String, since: u64 },
    /// Its turn ended (or its program exited cleanly) and no report came: `loomfox done` was
    /// never run.
    StoppedNoReport { since: u64, last_message: Option<String> },
    /// Its turn ended and the commands it left in the background still run.
    Monitoring { commands: Vec<String> },
    /// The agent said its turn failed, or its program exited with an error.
    Failed { why: String, since: u64 },
    /// Its program is gone mid-work: killed, crashed, or the app or host restarted. Nothing
    /// resumes it yet: its terminal is where to start it again.
    Interrupted { since: u64 },
    /// Working evidence is old (`after_restart`: from before this app started, not heard from
    /// since) while its program may still run. Only the last fact is told.
    Unverified { since: u64, after_restart: bool },
    /// Nothing stands behind it to say: no agent session on a task quiet for hours, or a
    /// session whose host can't be reached. Not counted as running, and it doesn't ask.
    Unheard { since: u64 },
    /// A report arrived; it waits for review.
    Review,
    /// Done or discarded.
    Done,
    /// Marked as waiting on you (`blocked.by` is you): it needs you, though no agent asks.
    /// `reason`: what it waits for, if said.
    WaitingOnYou { reason: String },
    /// It waits on other work: open tasks it depends on, or a bot it was marked waiting on
    /// (`on`: "KTS-4", "KTS-4, KTS-7" or the bot's name).
    WaitingOn { on: String },
    /// Its bot is paused (`paused_reason` in its `fox.toml`).
    Paused { reason: Option<String> },
    /// A bot with nothing to do: no task, no session.
    Idle,
}

/// What holds an open task up besides its own session: the task's `blocked` and `deps`, and
/// its bot's pause. [`TaskState::held_by`] reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Holds {
    /// The task's own flag: who it waits on (`you`, GOD, a bot's name or a task's short id).
    pub blocked: Option<Blocked>,
    /// The tasks it depends on that aren't done, by short id.
    pub open_deps: Vec<String>,
    /// Its bot's `paused_reason`, when the bot is paused.
    pub paused: Option<String>,
}

/// `by` in a task's `blocked`: you.
pub fn by_you(by: &str) -> bool {
    matches!(by, "you" | crate::fox::GOD)
}

/// The kinds of [`TaskState`], so tests can hold every one to a label and a classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Queued,
    NoSession,
    Working,
    NeedsYou,
    StoppedNoReport,
    Monitoring,
    Failed,
    Interrupted,
    Unverified,
    Unheard,
    Review,
    Done,
    WaitingOnYou,
    WaitingOn,
    Paused,
    Idle,
}

impl Kind {
    pub const ALL: [Kind; 16] = [
        Kind::Queued,
        Kind::NoSession,
        Kind::Working,
        Kind::NeedsYou,
        Kind::StoppedNoReport,
        Kind::Monitoring,
        Kind::Failed,
        Kind::Interrupted,
        Kind::Unverified,
        Kind::Unheard,
        Kind::Review,
        Kind::Done,
        Kind::WaitingOnYou,
        Kind::WaitingOn,
        Kind::Paused,
        Kind::Idle,
    ];
}

/// How a state is drawn: each surface picks its colour from this, never from the state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Something runs.
    Live,
    /// A person has to act.
    Attention,
    /// It went wrong.
    Failed,
    /// A report waits for review.
    Review,
    /// Nothing happens and nothing is wrong.
    Quiet,
    /// Finished.
    Finished,
}

/// What a person can do from a state's row, in the order shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Answer the agent's question in its terminal.
    Answer,
    /// Write to the agent: its next turn.
    Reply,
    /// Look at the work so far.
    Review,
    /// Finish the task as `loomfox done` would, with what there is.
    MarkDone,
    /// Bring the session's terminal up (for an interrupted one: where to start it again).
    OpenTerminal,
    /// End the agent's session (a row's one button while it works).
    Stop,
    /// Look in on a task that went quiet: its terminal, else its page.
    CheckIn,
    /// Let a paused bot's sessions run again.
    Resume,
}

/// The word on a task's badge and in the Tasks counts, for a state that holds the task up.
/// "blocked" is not one of them: a task marked waiting on you needs you, and one waiting on
/// other work is [`TaskState::WaitingOn`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Badge {
    NeedsYou,
    Interrupted,
    Failed,
}

impl Badge {
    pub fn word(self) -> &'static str {
        match self {
            Badge::NeedsYou => "Needs you",
            Badge::Interrupted => "Interrupted",
            Badge::Failed => "Failed",
        }
    }

    /// "1 needs you", "2 need you", "2 failed": lower case, as it runs on in a line.
    pub fn counted(self, n: usize) -> String {
        match self {
            Badge::NeedsYou if n != 1 => format!("{n} need you"),
            badge => format!("{n} {}", badge.word().to_lowercase()),
        }
    }

    pub fn tone(self) -> Tone {
        match self {
            Badge::NeedsYou | Badge::Interrupted => Tone::Attention,
            Badge::Failed => Tone::Failed,
        }
    }
}

/// A state as every surface shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    /// "Working", "Needs you: Allow Bash?", "Stopped without reporting", "No update in 1h", …
    pub label: String,
    pub tone: Tone,
    /// Belongs in Needs you.
    pub needs_you: bool,
    /// An agent's program is on it: counted in "N running".
    pub running: bool,
    pub actions: &'static [Action],
    /// What its task's badge says, when the state holds the task up.
    pub badge: Option<Badge>,
}

impl TaskState {
    pub fn kind(&self) -> Kind {
        match self {
            TaskState::Queued => Kind::Queued,
            TaskState::NoSession => Kind::NoSession,
            TaskState::Working { .. } => Kind::Working,
            TaskState::NeedsYou { .. } => Kind::NeedsYou,
            TaskState::StoppedNoReport { .. } => Kind::StoppedNoReport,
            TaskState::Monitoring { .. } => Kind::Monitoring,
            TaskState::Failed { .. } => Kind::Failed,
            TaskState::Interrupted { .. } => Kind::Interrupted,
            TaskState::Unverified { .. } => Kind::Unverified,
            TaskState::Unheard { .. } => Kind::Unheard,
            TaskState::Review => Kind::Review,
            TaskState::Done => Kind::Done,
            TaskState::WaitingOnYou { .. } => Kind::WaitingOnYou,
            TaskState::WaitingOn { .. } => Kind::WaitingOn,
            TaskState::Paused { .. } => Kind::Paused,
            TaskState::Idle => Kind::Idle,
        }
    }

    /// The state's name, as its badge says it, the same on every surface. A task waiting on
    /// you says Needs you, as a question from its agent does.
    pub fn name(&self) -> &'static str {
        match self {
            TaskState::Queued => "Queued",
            TaskState::NoSession => "Doing",
            TaskState::Working { .. } => "Working",
            TaskState::Monitoring { .. } => "Monitoring",
            TaskState::Unverified { after_restart: false, .. } => "No update",
            TaskState::Unverified { after_restart: true, .. } => "After restart",
            TaskState::Unheard { .. } => "No update",
            TaskState::NeedsYou { .. } => "Needs you",
            TaskState::StoppedNoReport { .. } => "Stopped without reporting",
            TaskState::Interrupted { .. } => "Interrupted",
            TaskState::Failed { .. } => "Failed",
            TaskState::Review => "In review",
            TaskState::Done => "Done",
            TaskState::WaitingOnYou { .. } => "Needs you",
            TaskState::WaitingOn { .. } => "Waiting on",
            TaskState::Paused { .. } => "Paused",
            TaskState::Idle => "Idle",
        }
    }

    /// What its badge says: its [`name`](Self::name), and for one waiting on other work, what
    /// ("Waiting on KTS-4").
    pub fn badge_word(&self) -> String {
        match self {
            TaskState::WaitingOn { on } => format!("Waiting on {on}"),
            state => state.name().to_string(),
        }
    }

    /// The state with what else holds its task up: a session that runs, asks, failed or was
    /// cut off speaks first (and Review and Done are settled); then the task marked waiting on
    /// you (Needs you), its bot paused, its open dependencies, and a bot it was marked waiting
    /// on.
    pub fn held_by(self, holds: &Holds) -> TaskState {
        if matches!(self, TaskState::Review | TaskState::Done) {
            return self;
        }
        let face = self.face(0);
        if face.running || face.badge.is_some() {
            return self;
        }
        let blocked = holds.blocked.as_ref().filter(|blocked| !blocked.by.trim().is_empty());
        if let Some(blocked) = blocked.filter(|blocked| by_you(&blocked.by)) {
            return TaskState::WaitingOnYou { reason: blocked.reason.clone() };
        }
        if let Some(reason) = &holds.paused {
            return TaskState::Paused { reason: Some(reason.clone()).filter(|reason| !reason.is_empty()) };
        }
        if !holds.open_deps.is_empty() {
            return TaskState::WaitingOn { on: holds.open_deps.join(", ") };
        }
        if let Some(blocked) = blocked {
            return TaskState::WaitingOn { on: blocked.by.clone() };
        }
        self
    }

    /// The one button a task's row shows: Stop while its agent works, Check in once it went
    /// quiet, else the first of [`Face::actions`]. None when there is nothing to do.
    pub fn row_action(&self, now: u64) -> Option<Action> {
        let face = self.face(now);
        if face.running && !face.needs_you {
            return Some(if face.tone == Tone::Live { Action::Stop } else { Action::CheckIn });
        }
        face.actions.first().copied()
    }

    /// The one mapping from a state to what is shown and counted.
    pub fn face(&self, now: u64) -> Face {
        use Action::*;
        let face = |label: String, tone, needs_you, running, actions| Face { label, tone, needs_you, running, actions, badge: None };
        let badge = match self {
            TaskState::NeedsYou { .. } | TaskState::StoppedNoReport { .. } | TaskState::WaitingOnYou { .. } => Some(Badge::NeedsYou),
            TaskState::Interrupted { .. } => Some(Badge::Interrupted),
            TaskState::Failed { .. } => Some(Badge::Failed),
            _ => None,
        };
        let face = match self {
            TaskState::Queued => face("Queued".into(), Tone::Quiet, false, false, &[]),
            TaskState::NoSession => face("Doing".into(), Tone::Quiet, false, false, &[]),
            TaskState::Working { .. } => face("Working".into(), Tone::Live, false, true, &[OpenTerminal]),
            TaskState::NeedsYou { question, .. } => {
                let label = if question.is_empty() { "Needs you".to_string() } else { format!("Needs you: {question}") };
                face(label, Tone::Attention, true, true, &[Answer, OpenTerminal])
            },
            TaskState::StoppedNoReport { .. } => {
                face("Stopped without reporting".into(), Tone::Attention, true, false, &[Reply, Review, MarkDone])
            },
            TaskState::Monitoring { commands } => {
                let label = match commands.as_slice() {
                    [one] => format!("Monitoring: {one}"),
                    many => format!("Monitoring {} background jobs", many.len()),
                };
                face(label, Tone::Live, false, true, &[OpenTerminal, Review])
            },
            TaskState::Failed { why, .. } => face(format!("Failed: {why}"), Tone::Failed, true, false, &[Reply, OpenTerminal]),
            TaskState::Interrupted { since } => face(
                format!("Interrupted {}", crate::time::ago(*since, now)),
                Tone::Attention,
                true,
                false,
                &[OpenTerminal, Review],
            ),
            TaskState::Unverified { since, after_restart: true } => {
                face(format!("Working {}, after restart", crate::time::ago(*since, now)), Tone::Quiet, false, true, &[OpenTerminal])
            },
            TaskState::Unverified { since, after_restart: false } => face(
                format!("No update in {}", crate::time::age(*since, now)),
                Tone::Quiet,
                false,
                true,
                &[OpenTerminal],
            ),
            TaskState::Unheard { since } => {
                face(format!("No update in {}", crate::time::age(*since, now)), Tone::Quiet, false, false, &[CheckIn])
            },
            TaskState::Review => face("In review".into(), Tone::Review, false, false, &[Review]),
            TaskState::Done => face("Done".into(), Tone::Finished, false, false, &[]),
            TaskState::WaitingOnYou { reason } => {
                let label = if reason.is_empty() { "Needs you".to_string() } else { format!("Needs you: {reason}") };
                face(label, Tone::Attention, true, false, &[Answer])
            },
            TaskState::WaitingOn { on } => face(format!("Waiting on {on}"), Tone::Quiet, false, false, &[]),
            TaskState::Paused { reason } => face(paused_line(reason.as_deref()), Tone::Quiet, false, false, &[Resume]),
            TaskState::Idle => face("Idle · no task".into(), Tone::Quiet, false, false, &[]),
        };
        Face { badge, ..face }
    }
}

/// A paused bot's line: "Paused by you" (`manual`), "Paused · over budget" (`budget`), else
/// its reason as written.
pub fn paused_line(reason: Option<&str>) -> String {
    match reason.map(str::trim) {
        Some("manual") => "Paused by you".into(),
        Some("budget") => "Paused · over budget".into(),
        Some(reason) if !reason.is_empty() => format!("Paused · {reason}"),
        _ => "Paused".into(),
    }
}

/// Where a task stands. `sessions`: the task's sessions in any order, by any bots and you; the
/// one that most needs saying speaks for it ([`urgency`], the latest started among equals), and
/// one you closed is unlinked and never does; `app_started`: when this app started (Unix
/// seconds), so evidence from before it is told as such. With none linked, its plain status.
pub fn derive(status: TaskStatus, sessions: &[SessionFacts], app_started: u64, now: u64) -> TaskState {
    match status {
        TaskStatus::Done | TaskStatus::Discarded => return TaskState::Done,
        TaskStatus::Review => return TaskState::Review,
        TaskStatus::Todo | TaskStatus::Doing => {},
    }
    let Some(state) = sessions
        .iter()
        // A program known gone (its end not recorded yet) is as good as ended.
        .filter(|facts| linked(facts.session) && facts.liveness_at(now) != Liveness::Gone)
        .map(|facts| (session_state(facts, app_started, now), facts.session.started, facts.session.last))
        .max_by_key(|(state, started, last)| (urgency(state, now), *started, *last))
        .map(|(state, ..)| state)
    else {
        return if status == TaskStatus::Doing { TaskState::NoSession } else { TaskState::Queued };
    };
    // Sent back to the queue: a session that is over no longer speaks for it.
    if status == TaskStatus::Todo && !state.face(now).running {
        return TaskState::Queued;
    }
    // At its prompt with nothing to say (Idle, or a plain session's finished turn): the task
    // shows its own status.
    if matches!(state, TaskState::Idle | TaskState::Done) {
        return if status == TaskStatus::Doing { TaskState::NoSession } else { TaskState::Queued };
    }
    state
}

/// [`derive`] for a task as listed: `updated` is when the task itself last changed (Unix
/// seconds, 0 if unknown), `holds` what else holds it up ([`TaskState::held_by`]). One in
/// progress with no session on it that hasn't changed for [`QUIET_TASK_AFTER`] says only when
/// it was last heard of.
pub fn for_task(
    status: TaskStatus,
    sessions: &[SessionFacts],
    holds: &Holds,
    updated: u64,
    app_started: u64,
    now: u64,
) -> TaskState {
    let state = match derive(status, sessions, app_started, now) {
        // Nothing runs on it: no update, never "running".
        TaskState::NoSession if updated > 0 && now.saturating_sub(updated) >= QUIET_TASK_AFTER => TaskState::Unheard { since: updated },
        state => state,
    };
    // Quiet for hours is no update; quiet because it waits is the wait.
    match state {
        TaskState::Unheard { .. } if !sessions.iter().any(|facts| linked(facts.session)) => {
            let held = TaskState::NoSession.held_by(holds);
            if held == TaskState::NoSession { state } else { held }
        },
        state => state.held_by(holds),
    }
}

/// How much a session's state needs saying for its task: a question asked now first, then
/// what runs, then what ended badly or without a report, then the rest. A session that ended
/// doesn't outshout one still at work on the task.
pub fn urgency(state: &TaskState, now: u64) -> u8 {
    let face = state.face(now);
    match state {
        TaskState::NeedsYou { .. } => 5,
        _ if face.running => 4,
        TaskState::Failed { .. } => 3,
        _ if face.badge.is_some() => 2,
        _ => 1,
    }
}

/// Whether a session still belongs to its task: until you close it. One that ended by itself
/// (exited, failed, cut off with the host) keeps its row and final state, and speaks for its
/// task, until you press Close. Its file keeps its task for history and spend either way.
pub fn linked(session: &Session) -> bool {
    !session.closed
}

/// A bot's session dispatched on a task, expected to say `loomfox done`; every other session
/// (yours, or a bot's with no task) is a plain one.
pub fn worker_run(session: &Session) -> bool {
    session.fox.as_deref().is_some_and(|fox| !fox.is_empty()) && session.task.is_some()
}

/// One session's own state, whatever its task's status: Done once its agent ran `loomfox done`
/// (`reported`), else what its program and hooks last said ([`session_state`]: a plain session
/// whose program exited cleanly is done, a worker run that exited without a report stopped
/// without reporting).
pub fn for_session(facts: &SessionFacts, reported: bool, app_started: u64, now: u64) -> TaskState {
    if reported {
        return TaskState::Done;
    }
    session_state(facts, app_started, now)
}

/// What one session says of itself, how it ended included (Failed, Interrupted, Stopped without
/// reporting), as its task would have shown it before it ended.
pub fn of_session(facts: &SessionFacts, app_started: u64, now: u64) -> TaskState {
    session_state(facts, app_started, now)
}

/// A status detail's words, if it has any: a hook with nothing to say writes its event's name
/// ("Stop", "UserPromptSubmit"), which is never shown.
pub fn said(detail: Option<&str>) -> Option<&str> {
    detail.map(str::trim).filter(|detail| !detail.is_empty() && !detail.chars().all(|ch| ch.is_ascii_alphabetic()))
}

/// A session that went with the host comes back in its place unless you closed it or its
/// folder is gone.
fn waits_to_resume(session: &Session) -> bool {
    !session.closed && session.worktree.as_deref().is_none_or(std::path::Path::is_dir)
}

fn session_state(facts: &SessionFacts, app_started: u64, now: u64) -> TaskState {
    let session = facts.session;
    let liveness = facts.liveness_at(now);
    let since = session.last;
    let status = session.status.as_deref();
    let detail = said(session.detail.as_deref()).map(str::to_string);
    let turn_ended = matches!(status, Some("ready") | Some("idle"));
    let failed = |why: Option<String>| TaskState::Failed { why: why.unwrap_or_else(|| "the agent's turn failed".into()), since };
    // A program that ended with its turn over: a worker run that never ran `loomfox done`
    // stopped without reporting; any other session (yours, a bot's with no task) is done.
    let ended_quietly = || if worker_run(session) { TaskState::StoppedNoReport { since, last_message: detail.clone() } } else { TaskState::Done };
    // Gone with the session host, its tab kept and its folder there: it waits in its place,
    // idle, and resumes its conversation when opened (or when its bot gets mail).
    if session.exited && session.exit_how.as_deref() == Some("host_lost") && waits_to_resume(session) {
        return TaskState::Idle;
    }
    if session.exited {
        return match session.exit_code {
            Some(0) => ended_quietly(),
            Some(code) => failed(Some(format!("exited with code {code}"))),
            None if status == Some("failed") => failed(detail),
            // A signal after the turn ended (its tab closed): it stopped, it wasn't cut off.
            None if turn_ended => ended_quietly(),
            None => TaskState::Interrupted { since },
        };
    }
    if status == Some("failed") {
        return failed(detail);
    }
    if liveness == Liveness::Gone {
        return if turn_ended { ended_quietly() } else { TaskState::Interrupted { since } };
    }
    // Nobody can say whether its program still runs: neither running nor asking, whatever it
    // last said. No state outlives the session it came from.
    if liveness == Liveness::Unreachable {
        return TaskState::Unheard { since };
    }
    let age = now.saturating_sub(since);
    match status {
        Some("needs_you") => TaskState::NeedsYou { question: detail.unwrap_or_default(), since },
        // Its turn ended, then its transcript began another that still runs: it works, as its
        // chat says, until its agent says that turn ended too.
        Some("ready") | Some("idle") if facts.turn_runs.is_some() => TaskState::Working { detail: None },
        Some("ready") | Some("idle") if !facts.open_jobs.is_empty() => TaskState::Monitoring { commands: facts.open_jobs.clone() },
        // Started (SessionStart), at its prompt before any turn: waiting for input.
        Some("idle") => TaskState::Idle,
        // Its turn ended (Stop) and its program is at its prompt: yours (or a bot's with no
        // task) has finished and waits for you; a worker run waits for its next message.
        Some("ready") if worker_run(session) => TaskState::Idle,
        Some("ready") => TaskState::Done,
        // Working, or no hooks to say: evidence counts only while it is fresh and from this run.
        _ => {
            let restored = since < app_started && liveness != Liveness::Alive;
            if restored {
                TaskState::Unverified { since, after_restart: true }
            } else if age >= STALE_AFTER {
                TaskState::Unverified { since, after_restart: false }
            } else {
                TaskState::Working { detail }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;
    const HOUR: u64 = 3600;

    fn session(status: Option<&str>, last_ago: u64) -> Session {
        Session {
            id: "2026-12-10-090000-0e".into(),
            agent: "claude".into(),
            task: Some("1-bright-heron".into()),
            started: NOW - 2 * HOUR,
            last: NOW - last_ago,
            status: status.map(str::to_string),
            ..Session::default()
        }
    }

    fn facts(session: &Session, liveness: Liveness) -> SessionFacts<'_> {
        SessionFacts { session, liveness, open_jobs: Vec::new(), turn_runs: None }
    }

    /// What one session says of itself (a task's roll-up leaves out those that ended).
    fn state(session: &Session, liveness: Liveness) -> TaskState {
        session_state(&facts(session, liveness), NOW - 3 * HOUR, NOW)
    }

    #[test]
    fn every_state_has_a_label_and_a_place_in_the_counts() {
        let examples = [
            TaskState::Queued,
            TaskState::NoSession,
            TaskState::Working { detail: None },
            TaskState::NeedsYou { question: "Allow Bash?".into(), since: NOW },
            TaskState::StoppedNoReport { since: NOW, last_message: None },
            TaskState::Monitoring { commands: vec!["npm run dev".into()] },
            TaskState::Failed { why: "rate limited".into(), since: NOW },
            TaskState::Interrupted { since: NOW - HOUR },
            TaskState::Unverified { since: NOW - HOUR, after_restart: false },
            TaskState::Unheard { since: NOW - HOUR },
            TaskState::Review,
            TaskState::Done,
            TaskState::WaitingOnYou { reason: "the final logo".into() },
            TaskState::WaitingOn { on: "KTS-4".into() },
            TaskState::Paused { reason: Some("manual".into()) },
            TaskState::Idle,
        ];
        for kind in Kind::ALL {
            assert!(examples.iter().any(|state| state.kind() == kind), "no example of {kind:?}");
        }
        for state in &examples {
            let face = state.face(NOW);
            assert!(!face.label.is_empty(), "{state:?}");
            // Needing you and running are both answered; nothing that needs you is hidden as quiet.
            if face.needs_you {
                assert!(matches!(face.tone, Tone::Attention | Tone::Failed), "{state:?}");
                assert!(!face.actions.is_empty(), "{state:?} needs you but offers nothing");
            }
            assert!(!face.label.to_lowercase().contains("unverifiable"), "{}", face.label);
            // A state that needs you holds its task up, and its badge says so in the same tone.
            assert_eq!(face.needs_you, face.badge.is_some(), "{state:?}");
            if let Some(badge) = face.badge {
                assert_eq!(badge.tone(), face.tone, "{state:?}");
                assert_ne!(badge.word().to_lowercase(), "blocked");
            }
        }
        let badge = |state: &TaskState| state.face(NOW).badge;
        assert_eq!(badge(&examples[3]), Some(Badge::NeedsYou));
        assert_eq!(badge(&examples[4]), Some(Badge::NeedsYou));
        assert_eq!(badge(&examples[6]), Some(Badge::Failed));
        assert_eq!(badge(&examples[7]), Some(Badge::Interrupted));
        assert_eq!(badge(&examples[8]), None);
        assert_eq!(badge(&examples[9]), None);
        assert_eq!(badge(&examples[12]), Some(Badge::NeedsYou));
        assert_eq!(badge(&examples[13]), None);
        assert_eq!(Badge::NeedsYou.word(), "Needs you");
        assert_eq!(Badge::NeedsYou.counted(1), "1 needs you");
        assert_eq!(Badge::NeedsYou.counted(2), "2 need you");
        assert_eq!(Badge::Failed.counted(2), "2 failed");
    }

    #[test]
    fn a_hooks_bare_name_is_never_words() {
        for name in ["UserPromptSubmit", "PreToolUse", "PostToolUse", "Stop", " SessionEnd ", ""] {
            assert_eq!(said(Some(name)), None, "{name:?}");
        }
        assert_eq!(said(None), None);
        assert_eq!(said(Some("Running cargo test")), Some("Running cargo test"));
        assert_eq!(said(Some("$60")), Some("$60"));
    }

    /// One case per row of the session status table: a real session log (as the hooks, the
    /// host and `run_end` write it), read as the app reads it, for a plain session (yours, no
    /// worker) and a worker run (a bot's session on a task).
    #[test]
    fn each_event_sequence_gives_its_state() {
        let dir = tempfile::tempdir().unwrap();
        let at = |ago: u64| crate::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(NOW - ago));
        let status = |status: &str, detail: &str, ago: u64| {
            serde_json::json!({"ts": at(ago), "event": "status", "status": status, "detail": detail}).to_string()
        };
        let exit = |code: Option<i32>, how: &str, ago: u64| serde_json::json!({"ts": at(ago), "event": "exit", "code": code, "how": how}).to_string();
        let start = |worker: bool| {
            let mut line = serde_json::json!({"ts": at(50 * 60), "event": "start", "agent": "claude"});
            if worker {
                line["fox"] = "test_fox".into();
                line["task"] = "1".into();
            }
            line.to_string()
        };
        let turn = || vec![status("working", "UserPromptSubmit", 230), status("working", "PreToolUse", 220), status("working", "PostToolUse", 210)];
        let mut n = 0;
        // (what happened, worker run, log lines after start, open jobs, `loomfox done` ran, liveness, state)
        let mut check = |what: &str, worker: bool, lines: Vec<String>, jobs: &[&str], reported: bool, liveness: Liveness, want: TaskState| {
            n += 1;
            let file = dir.path().join(format!("{n}.jsonl"));
            let text: Vec<String> = std::iter::once(start(worker)).chain(lines).collect();
            std::fs::write(&file, text.join("\n")).unwrap();
            let session = crate::usage::read_session(&file, "booking").unwrap();
            assert_eq!(worker_run(&session), worker, "{what}");
            let facts = SessionFacts { session: &session, liveness, open_jobs: jobs.iter().map(|job| job.to_string()).collect(), turn_runs: None };
            assert_eq!(for_session(&facts, reported, NOW - 3 * HOUR, NOW), want, "{what} (worker run: {worker})");
        };
        let fresh = || vec![status("idle", "SessionStart", 4 * 60)];
        let alive = Liveness::Alive;
        for worker in [false, true] {
            check("SessionStart, four minutes on", worker, fresh(), &[], false, alive, TaskState::Idle);
            let mut working = fresh();
            working.extend(turn());
            check("prompt and tools", worker, working.clone(), &[], false, alive, TaskState::Working { detail: None });
            let mut asking = working.clone();
            asking.push(status("needs_you", "Claude needs your permission to use Bash", 200));
            let question = TaskState::NeedsYou { question: "Claude needs your permission to use Bash".into(), since: NOW - 200 };
            check("Notification asking permission", worker, asking, &[], false, alive, question);
            let mut finished = working.clone();
            finished.push(status("ready", "Stop", 100));
            let at_prompt = if worker { TaskState::Idle } else { TaskState::Done };
            check("Stop, program alive", worker, finished.clone(), &[], false, alive, at_prompt);
            let monitoring = TaskState::Monitoring { commands: vec!["npm run dev".into()] };
            check("Stop with background jobs", worker, finished.clone(), &["npm run dev"], false, alive, monitoring);
            let mut api = working.clone();
            api.push(status("failed", "API rate limit", 100));
            check("StopFailure", worker, api, &[], false, alive, TaskState::Failed { why: "API rate limit".into(), since: NOW - 100 });
            if worker {
                check("loomfox done", worker, finished.clone(), &[], true, alive, TaskState::Done);
            }
            let mut clean = finished.clone();
            clean.push(exit(Some(0), "exited", 50));
            let ended = if worker { TaskState::StoppedNoReport { since: NOW - 50, last_message: None } } else { TaskState::Done };
            check("program exits 0", worker, clean, &[], false, Liveness::Gone, ended);
            let mut crashed = working.clone();
            crashed.push(exit(Some(2), "exited", 50));
            let failed = TaskState::Failed { why: "exited with code 2".into(), since: NOW - 50 };
            check("program exits non-zero", worker, crashed, &[], false, Liveness::Gone, failed);
            let mut lost = working.clone();
            lost.push(exit(None, "host_lost", 50));
            check("host lost: waits to resume", worker, lost, &[], false, Liveness::Gone, TaskState::Idle);
            let trust = vec![status("needs_you", "Claude Code asks you to trust this folder once", 590)];
            let asked = TaskState::NeedsYou { question: "Claude Code asks you to trust this folder once".into(), since: NOW - 590 };
            check("trust prompt before any hook", worker, trust.clone(), &[], false, alive, asked);
            let mut answered = trust.clone();
            answered.push(status("idle", "SessionStart", 580));
            check("first hook after the trust prompt", worker, answered, &[], false, alive, TaskState::Idle);
            let quiet = vec![status("working", "PreToolUse", 45 * 60)];
            check("alive mid-turn, no event for 30 min", worker, quiet, &[], false, alive, TaskState::Unverified { since: NOW - 45 * 60, after_restart: false });
        }
    }

    /// A bot's run on a task ended its turn an hour ago and its program exited, and no report
    /// came: stopped without reporting, in Needs you. Only a worker run whose program is gone.
    #[test]
    fn a_turn_that_ended_without_a_report_needs_you() {
        let worker = |detail: Option<&str>| {
            let mut run = session(Some("ready"), HOUR);
            run.fox = Some("test_fox".into());
            run.exited = true;
            run.exit_code = Some(0);
            run.detail = detail.map(str::to_string);
            run
        };
        let stopped = state(&worker(None), Liveness::Gone);
        assert_eq!(stopped, TaskState::StoppedNoReport { since: NOW - HOUR, last_message: None });
        assert_eq!(state(&worker(Some("Stop")), Liveness::Gone), stopped, "an event's name is no message");
        let said = worker(Some("The tests pass; the PR is open."));
        assert!(matches!(state(&said, Liveness::Gone), TaskState::StoppedNoReport { last_message: Some(_), .. }));
        // Still at its prompt it waits for its next message; a plain session is done.
        let mut alive = worker(None);
        alive.exited = false;
        alive.exit_code = None;
        assert_eq!(state(&alive, Liveness::Alive), TaskState::Idle);
        assert_eq!(state(&session(Some("ready"), HOUR), Liveness::Alive), TaskState::Done);
        let face = stopped.face(NOW);
        assert!(face.needs_you && !face.running);
        assert_eq!(face.label, "Stopped without reporting");
        assert_eq!(face.actions, &[Action::Reply, Action::Review, Action::MarkDone]);
        // The same with the program gone before its exit was written; before the host answered
        // it may still be at its prompt.
        assert_eq!(state(&alive, Liveness::Gone).kind(), Kind::StoppedNoReport);
        assert_eq!(state(&alive, Liveness::Unknown), TaskState::Idle);
        // A clean exit mid-turn without a report too; a plain session's clean exit is done.
        let mut exited = worker(None);
        exited.status = Some("working".into());
        assert_eq!(state(&exited, Liveness::Gone).kind(), Kind::StoppedNoReport);
        exited.fox = None;
        assert_eq!(state(&exited, Liveness::Gone), TaskState::Done);
    }

    #[test]
    fn every_state_has_one_name_and_one_row_button() {
        let names = [
            (TaskState::Queued, "Queued", None),
            (TaskState::Working { detail: None }, "Working", Some(Action::Stop)),
            (TaskState::Monitoring { commands: vec!["npm run dev".into()] }, "Monitoring", Some(Action::Stop)),
            (TaskState::Unverified { since: NOW - HOUR, after_restart: false }, "No update", Some(Action::CheckIn)),
            (TaskState::Unverified { since: NOW - HOUR, after_restart: true }, "After restart", Some(Action::CheckIn)),
            (TaskState::NeedsYou { question: "Which tone?".into(), since: NOW }, "Needs you", Some(Action::Answer)),
            (TaskState::StoppedNoReport { since: NOW, last_message: None }, "Stopped without reporting", Some(Action::Reply)),
            (TaskState::Interrupted { since: NOW }, "Interrupted", Some(Action::OpenTerminal)),
            (TaskState::Failed { why: "exit 1".into(), since: NOW }, "Failed", Some(Action::Reply)),
            (TaskState::Review, "In review", Some(Action::Review)),
            (TaskState::Done, "Done", None),
            (TaskState::WaitingOn { on: "KTS-4".into() }, "Waiting on", None),
            (TaskState::Paused { reason: Some("budget".into()) }, "Paused", Some(Action::Resume)),
            (TaskState::Idle, "Idle", None),
        ];
        for (state, name, action) in &names {
            assert_eq!(state.name(), *name);
            assert_eq!(state.row_action(NOW), *action, "{state:?}");
            // A state that needs you offers the same first button in its row as in Needs you.
            let face = state.face(NOW);
            if face.needs_you {
                assert_eq!(state.row_action(NOW), face.actions.first().copied());
            }
        }
        let distinct: std::collections::HashSet<&str> = names.iter().map(|(state, _, _)| state.name()).collect();
        assert_eq!(distinct.len(), names.len());
        // A task marked waiting on you says the same word as an agent's question.
        let on_you = TaskState::WaitingOnYou { reason: String::new() };
        assert_eq!(on_you.name(), "Needs you");
        assert_eq!(on_you.row_action(NOW), Some(Action::Answer));
        assert_eq!(TaskState::WaitingOn { on: "KTS-4".into() }.badge_word(), "Waiting on KTS-4");
        assert_eq!(TaskState::Queued.badge_word(), "Queued");
        assert_eq!(TaskState::Review.face(NOW).tone, Tone::Review);
    }

    #[test]
    fn a_task_in_progress_with_no_session_and_no_change_has_no_update() {
        let quiet = for_task(TaskStatus::Doing, &[], &Holds::default(), NOW - 3 * HOUR, 0, NOW);
        assert_eq!(quiet, TaskState::Unheard { since: NOW - 3 * HOUR });
        assert_eq!(quiet.face(NOW).label, "No update in 3h");
        // Nothing runs on it, so it is never counted as running, however long it stays.
        assert!(!quiet.face(NOW).running && !quiet.face(NOW).needs_you);
        assert_eq!(quiet.row_action(NOW), Some(Action::CheckIn));
        assert_eq!(for_task(TaskStatus::Doing, &[], &Holds::default(), NOW - 10 * 60, 0, NOW), TaskState::NoSession);
        assert_eq!(for_task(TaskStatus::Doing, &[], &Holds::default(), 0, 0, NOW), TaskState::NoSession);
        assert_eq!(for_task(TaskStatus::Todo, &[], &Holds::default(), NOW - 3 * HOUR, 0, NOW), TaskState::Queued);
        // A session speaks for the task, however old the task's own change.
        let working = session(Some("working"), 60);
        assert_eq!(for_task(TaskStatus::Doing, &[facts(&working, Liveness::Alive)], &Holds::default(), NOW - 5 * HOUR, 0, NOW).kind(), Kind::Working);
    }

    #[test]
    fn a_question_needs_you_with_its_text() {
        let mut asking = session(Some("needs_you"), 10 * 60);
        asking.detail = Some("Which database: Postgres or SQLite?".into());
        let state = state(&asking, Liveness::Alive);
        let face = state.face(NOW);
        assert_eq!(face.label, "Needs you: Which database: Postgres or SQLite?");
        assert!(face.needs_you && face.running);
        assert_eq!(face.actions, &[Action::Answer, Action::OpenTerminal]);
    }

    #[test]
    fn a_program_gone_mid_work_is_interrupted() {
        let working = session(Some("working"), 2 * 60);
        // The host restarted, crashed or the program was killed without an exit line.
        assert_eq!(state(&working, Liveness::Gone), TaskState::Interrupted { since: NOW - 2 * 60 });
        // Ended by a signal mid-turn.
        let mut killed = session(Some("working"), 2 * 60);
        killed.exited = true;
        assert_eq!(state(&killed, Liveness::Unknown).kind(), Kind::Interrupted);
        let face = state(&killed, Liveness::Unknown).face(NOW);
        assert!(face.needs_you && !face.running);
        assert_eq!(face.actions, &[Action::OpenTerminal, Action::Review]);
    }

    /// A question asked by a session that is over is never shown as Needs you, and nothing a
    /// session last said outlives it: not once the host is gone, nor once the host can't be
    /// reached for longer than its grace.
    #[test]
    fn a_question_on_a_dead_session_does_not_need_you() {
        let asking = session(Some("needs_you"), 3 * HOUR);
        assert_eq!(state(&asking, Liveness::Alive).kind(), Kind::NeedsYou, "its program still asks");
        assert_ne!(state(&asking, Liveness::Gone).kind(), Kind::NeedsYou);
        let unreachable = state(&asking, Liveness::Unreachable);
        assert_eq!(unreachable, TaskState::Unheard { since: NOW - 3 * HOUR });
        assert!(!unreachable.face(NOW).needs_you && !unreachable.face(NOW).running);
        // Reconciled: the exit line says the host was lost, whatever the host says now.
        let mut lost = session(Some("needs_you"), 3 * HOUR);
        lost.exited = true;
        lost.exit_how = Some("host_lost".into());
        for liveness in [Liveness::Alive, Liveness::Unknown, Liveness::Gone, Liveness::Unreachable] {
            let state = state(&lost, liveness);
            assert_ne!(state.kind(), Kind::NeedsYou, "{liveness:?}");
            assert!(!state.face(NOW).running, "{liveness:?}");
        }
        // Stale work evidence with no host to ask: not running.
        let working = session(Some("working"), HOUR);
        assert!(!state(&working, Liveness::Unreachable).face(NOW).running);
    }

    /// A session you closed (its tab, or dismissed it) is unlinked from its task: the task's
    /// status stays, and with no other session it has none speaking for it.
    #[test]
    fn a_session_you_closed_no_longer_speaks_for_its_task() {
        for status in ["working", "ready", "needs_you"] {
            let mut closed = session(Some(status), 5 * 60);
            closed.closed = true;
            closed.exited = true;
            for liveness in [Liveness::Gone, Liveness::Unknown, Liveness::Alive] {
                assert_eq!(derive(TaskStatus::Doing, &[facts(&closed, liveness)], 0, NOW), TaskState::NoSession, "{status} {liveness:?}");
                assert_eq!(derive(TaskStatus::Review, &[facts(&closed, liveness)], 0, NOW), TaskState::Review);
            }
            let task = for_task(TaskStatus::Doing, &[facts(&closed, Liveness::Gone)], &Holds::default(), NOW - 5 * HOUR, NOW - 3 * HOUR, NOW);
            assert_eq!(task.kind(), Kind::Unheard, "a task quiet for hours with no session left");
        }
        // Another session of the task, by another bot, still speaks for it.
        let mut closed = session(Some("working"), 60);
        closed.closed = true;
        closed.exited = true;
        closed.started = NOW - 60;
        let mut other = session(Some("needs_you"), 120);
        other.fox = Some("fern".into());
        other.detail = Some("Allow Bash?".into());
        let both = [facts(&closed, Liveness::Gone), facts(&other, Liveness::Alive)];
        assert_eq!(derive(TaskStatus::Doing, &both, 0, NOW).kind(), Kind::NeedsYou);
        // The same session without the mark is what a crash looks like: the session says
        // Interrupted, its task its plain status.
        let mut cut = session(Some("working"), 5 * 60);
        cut.exited = true;
        assert_eq!(state(&cut, Liveness::Gone).kind(), Kind::Interrupted);
        assert_eq!(derive(TaskStatus::Doing, &[facts(&cut, Liveness::Gone)], 0, NOW), TaskState::NoSession);
    }

    /// A task formed from sessions by several bots says what most needs saying of any of them,
    /// not just its latest one's.
    #[test]
    fn a_tasks_state_rolls_up_all_its_sessions() {
        let mut asking = session(Some("needs_you"), 10 * 60);
        asking.fox = Some("fern".into());
        asking.started = NOW - 3 * HOUR;
        let mut working = session(Some("working"), 60);
        working.fox = Some("reed".into());
        working.started = NOW - 60;
        let both = [facts(&working, Liveness::Alive), facts(&asking, Liveness::Alive)];
        assert_eq!(derive(TaskStatus::Doing, &both, 0, NOW).kind(), Kind::NeedsYou, "an older question still asks");
        let mut failed = session(Some("working"), 60);
        failed.exited = true;
        failed.exit_code = Some(1);
        let two = [facts(&working, Liveness::Alive), facts(&failed, Liveness::Gone)];
        assert_eq!(derive(TaskStatus::Doing, &two, 0, NOW).kind(), Kind::Working, "one still at work speaks over one that ended");
        let mut quiet = session(None, 3 * HOUR);
        quiet.exited = true;
        quiet.exit_code = Some(0);
        quiet.status = Some("ready".into());
        quiet.started = NOW - 30;
        // Sessions that ended (failed, stopped, interrupted, or gone without an exit line yet)
        // say nothing of their task: it shows its plain status.
        let ended = [facts(&failed, Liveness::Gone), facts(&quiet, Liveness::Gone)];
        assert_eq!(derive(TaskStatus::Doing, &ended, 0, NOW).face(NOW).label, "Doing", "only ended sessions");
        let gone = session(Some("working"), 60);
        assert_eq!(derive(TaskStatus::Todo, &[facts(&gone, Liveness::Gone)], 0, NOW), TaskState::Queued);
        assert_eq!(derive(TaskStatus::Doing, &[facts(&gone, Liveness::Gone), facts(&asking, Liveness::Alive)], 0, NOW).kind(), Kind::NeedsYou);
        // No linked session: its plain status.
        assert_eq!(derive(TaskStatus::Doing, &[], 0, NOW).face(NOW).label, "Doing");
        assert_eq!(derive(TaskStatus::Review, &both, 0, NOW), TaskState::Review);
    }

    /// A session's own state never carries its task's status: Review or Done on the task
    /// leaves the session saying what its program does.
    #[test]
    fn a_sessions_state_is_its_own() {
        let at = |session: &Session, liveness, reported| for_session(&facts(session, liveness), reported, NOW - 3 * HOUR, NOW);
        assert_eq!(at(&session(Some("working"), 60), Liveness::Alive, false), TaskState::Working { detail: None });
        let mut asking = session(Some("needs_you"), 60);
        asking.detail = Some("Allow Bash?".into());
        assert_eq!(at(&asking, Liveness::Alive, false).face(NOW).label, "Needs you: Allow Bash?");
        let mut failed = session(Some("working"), 60);
        failed.exited = true;
        failed.exit_code = Some(2);
        assert_eq!(at(&failed, Liveness::Gone, false).face(NOW).label, "Failed: exited with code 2");
        let mut clean = session(Some("ready"), 60);
        clean.exited = true;
        clean.exit_code = Some(0);
        assert_eq!(at(&clean, Liveness::Gone, false), TaskState::Done, "a clean exit is done");
        assert_eq!(at(&session(Some("ready"), 60), Liveness::Alive, true), TaskState::Done, "`loomfox done` ran");
        let quiet = session(Some("ready"), HOUR);
        let jobs = SessionFacts { session: &quiet, liveness: Liveness::Alive, open_jobs: vec!["npm run dev".into()], turn_runs: None };
        assert_eq!(for_session(&jobs, false, 0, NOW).face(NOW).label, "Monitoring: npm run dev");
        assert_eq!(at(&session(Some("working"), HOUR), Liveness::Alive, false).kind(), Kind::Unverified);
        let mut cut = session(Some("working"), 60);
        cut.exited = true;
        assert_eq!(at(&cut, Liveness::Gone, false).kind(), Kind::Interrupted);
        assert_eq!(at(&session(Some("ready"), 60), Liveness::Alive, false), TaskState::Done, "a plain session's turn ended");
    }

    #[test]
    fn failures_say_why() {
        let mut failed = session(Some("failed"), 60);
        failed.detail = Some("API rate limit".into());
        assert_eq!(state(&failed, Liveness::Alive).face(NOW).label, "Failed: API rate limit");
        let mut crashed = session(Some("working"), 60);
        crashed.exited = true;
        crashed.exit_code = Some(2);
        assert_eq!(state(&crashed, Liveness::Gone).face(NOW).label, "Failed: exited with code 2");
    }

    #[test]
    fn background_jobs_after_the_turn_are_monitoring() {
        let quiet = session(Some("ready"), HOUR);
        let facts = SessionFacts { session: &quiet, liveness: Liveness::Alive, open_jobs: vec!["npm run dev".into()], turn_runs: None };
        let state = derive(TaskStatus::Doing, &[facts], NOW - 3 * HOUR, NOW);
        let face = state.face(NOW);
        assert_eq!(face.label, "Monitoring: npm run dev");
        assert!(face.running && !face.needs_you);
    }

    #[test]
    fn old_evidence_tells_only_when_it_was_heard() {
        let working = session(Some("working"), HOUR);
        let face = state(&working, Liveness::Alive).face(NOW);
        assert_eq!(face.label, "No update in 1h");
        assert!(face.running && !face.needs_you);
        assert_eq!(state(&session(Some("working"), 60), Liveness::Alive), TaskState::Working { detail: None });
        // From before this app started and not heard from since: the last fact, after restart.
        let before = session(Some("working"), 60);
        let restarted = derive(TaskStatus::Doing, &[facts(&before, Liveness::Unknown)], NOW, NOW);
        assert_eq!(restarted.face(NOW).label, "Working 1m ago, after restart");
        assert_ne!(restarted.kind(), Kind::Working);
        // The host confirms it runs: fresh evidence counts again.
        assert_eq!(derive(TaskStatus::Doing, &[facts(&before, Liveness::Alive)], NOW, NOW).kind(), Kind::Working);
    }

    #[test]
    fn the_task_status_comes_first_and_the_latest_session_counts() {
        let quiet = session(Some("ready"), HOUR);
        assert_eq!(derive(TaskStatus::Review, &[facts(&quiet, Liveness::Alive)], 0, NOW), TaskState::Review);
        assert_eq!(derive(TaskStatus::Done, &[], 0, NOW), TaskState::Done);
        assert_eq!(derive(TaskStatus::Todo, &[], 0, NOW), TaskState::Queued);
        assert_eq!(derive(TaskStatus::Doing, &[], 0, NOW), TaskState::NoSession);
        // Back in the queue, an old session no longer speaks for it.
        assert_eq!(derive(TaskStatus::Todo, &[facts(&quiet, Liveness::Alive)], 0, NOW), TaskState::Queued);
        let mut newer = session(Some("working"), 60);
        newer.started = NOW - 120;
        let both = [facts(&quiet, Liveness::Alive), facts(&newer, Liveness::Alive)];
        assert_eq!(derive(TaskStatus::Doing, &both, 0, NOW).kind(), Kind::Working);
        // Just started, at its prompt: idle, so the task shows its own status.
        let mut starting = session(Some("idle"), 30);
        starting.started = NOW - 30;
        assert_eq!(state(&starting, Liveness::Alive), TaskState::Idle);
        assert_eq!(derive(TaskStatus::Doing, &[facts(&starting, Liveness::Alive)], 0, NOW).face(NOW).label, "Doing");
    }
    fn held(blocked: Option<(&str, &str)>, open_deps: &[&str], paused: Option<&str>) -> Holds {
        Holds {
            blocked: blocked.map(|(by, reason)| Blocked { by: by.into(), reason: reason.into() }),
            open_deps: open_deps.iter().map(|dep| dep.to_string()).collect(),
            paused: paused.map(str::to_string),
        }
    }

    /// A task waiting on you needs you; one waiting on another task waits on it, quietly.
    /// Neither is ever "blocked".
    #[test]
    fn a_task_marked_waiting_on_you_needs_you_and_one_waiting_on_a_task_waits() {
        let on_you = for_task(TaskStatus::Doing, &[], &held(Some(("you", "Which tone?")), &[], None), 0, 0, NOW);
        assert_eq!(on_you, TaskState::WaitingOnYou { reason: "Which tone?".into() });
        let face = on_you.face(NOW);
        assert_eq!(face.label, "Needs you: Which tone?");
        assert!(face.needs_you && !face.running, "no agent is on it");
        assert_eq!(face.tone, Tone::Attention);
        assert_eq!(face.badge, Some(Badge::NeedsYou));
        assert_eq!(for_task(TaskStatus::Todo, &[], &held(Some(("GOD", "")), &[], None), 0, 0, NOW).face(NOW).label, "Needs you");

        let on_task = for_task(TaskStatus::Todo, &[], &held(None, &["KTS-4"], None), 0, 0, NOW);
        assert_eq!(on_task, TaskState::WaitingOn { on: "KTS-4".into() });
        let face = on_task.face(NOW);
        assert_eq!(face.label, "Waiting on KTS-4");
        assert_eq!(face.tone, Tone::Quiet);
        assert!(!face.needs_you && !face.running && face.badge.is_none());
        assert_eq!(for_task(TaskStatus::Doing, &[], &held(Some(("KTS-2", "")), &[], None), 0, 0, NOW).badge_word(), "Waiting on KTS-2");
        assert_eq!(
            for_task(TaskStatus::Doing, &[], &held(None, &["KTS-4", "KTS-7"], None), 0, 0, NOW),
            TaskState::WaitingOn { on: "KTS-4, KTS-7".into() }
        );
        // Waiting on you comes before its dependencies; quiet for hours, it still waits.
        assert_eq!(for_task(TaskStatus::Doing, &[], &held(Some(("you", "")), &["KTS-4"], None), 0, 0, NOW).kind(), Kind::WaitingOnYou);
        assert_eq!(for_task(TaskStatus::Doing, &[], &held(None, &["KTS-4"], None), NOW - 5 * HOUR, 0, NOW).kind(), Kind::WaitingOn);

        // Its session speaks first, and Review and Done are settled.
        let working = session(Some("working"), 60);
        let holds = held(Some(("you", "")), &["KTS-4"], Some("manual"));
        assert_eq!(for_task(TaskStatus::Doing, &[facts(&working, Liveness::Alive)], &holds, 0, 0, NOW).kind(), Kind::Working);
        let mut failed = session(Some("failed"), 60);
        failed.detail = Some("rate limit".into());
        assert_eq!(for_task(TaskStatus::Doing, &[facts(&failed, Liveness::Alive)], &holds, 0, 0, NOW).kind(), Kind::Failed);
        assert_eq!(for_task(TaskStatus::Review, &[], &holds, 0, 0, NOW), TaskState::Review);
        assert_eq!(for_task(TaskStatus::Done, &[], &holds, 0, 0, NOW), TaskState::Done);
    }

    #[test]
    fn a_paused_bots_task_is_paused_and_offers_resume() {
        let paused = for_task(TaskStatus::Todo, &[], &held(None, &["KTS-4"], Some("manual")), 0, 0, NOW);
        assert_eq!(paused, TaskState::Paused { reason: Some("manual".into()) });
        let face = paused.face(NOW);
        assert_eq!(face.label, "Paused by you");
        assert_eq!(face.tone, Tone::Quiet);
        assert_eq!(face.actions, &[Action::Resume]);
        assert!(!face.needs_you && !face.running);
        assert_eq!(paused_line(Some("budget")), "Paused · over budget");
        assert_eq!(paused_line(Some("vacation")), "Paused · vacation");
        assert_eq!(paused_line(None), "Paused");
        assert_eq!(for_task(TaskStatus::Todo, &[], &held(None, &[], Some("")), 0, 0, NOW), TaskState::Paused { reason: None });
        // Idle: a bot with nothing on it.
        let idle = TaskState::Idle.face(NOW);
        assert_eq!(idle.label, "Idle · no task");
        assert!(idle.actions.is_empty() && idle.tone == Tone::Quiet);
        // Nothing holding it: as before.
        assert_eq!(for_task(TaskStatus::Todo, &[], &Holds::default(), 0, 0, NOW), TaskState::Queued);
    }

    /// OPN-2's real session log (paths made generic): a bot's run started on its task, worked,
    /// moved the task to Review, and its turn ended (Stop). No exit line, no host loss.
    const OPN2_LOG: &str = r#"{"ts":"2026-12-12T23:40:46Z","event":"start","session":"2026-12-12-234046-f7ae69","agent":"claude","fox":"nadia","company":"Opensource contribution, inc","project":"forge","worktree":"/tmp/forge/work/2-write-a-reusable-pr-readiness-checklist","task":"2-write-a-reusable-pr-readiness-checklist"}
{"ts":"2026-12-12T23:40:46Z","event":"status","status":"idle","detail":"SessionStart"}
{"ts":"2026-12-12T23:40:46Z","event":"status","status":"working","detail":"UserPromptSubmit"}
{"ts":"2026-12-12T23:40:50Z","event":"status","status":"working","detail":"PreToolUse"}
{"ts":"2026-12-12T23:40:54Z","event":"status","status":"working","detail":"PostToolUse"}
{"ts":"2026-12-12T23:41:27Z","event":"status","status":"working","detail":"PreToolUse"}
{"ts":"2026-12-12T23:41:27Z","event":"status","status":"working","detail":"PostToolUse"}
{"ts":"2026-12-12T23:41:32Z","event":"status","status":"ready","detail":"Stop"}
"#;

    fn read_log(text: &str) -> (tempfile::TempDir, Session) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("2026-12-12-234046-f7ae69.jsonl");
        std::fs::write(&file, text).unwrap();
        let session = crate::usage::read_session(&file, "forge").unwrap();
        (dir, session)
    }

    /// The bug: OPN-2's run was logged "interrupted" two seconds after it started, because the
    /// app's last list from the session host was taken before the program was spawned. A run
    /// that finished its turn and handed its task in is in review, never interrupted.
    #[test]
    fn a_run_that_handed_its_task_in_is_in_review_not_interrupted() {
        let (_dir, session) = read_log(OPN2_LOG);
        assert!(worker_run(&session) && !session.exited);
        let started = session.started;
        let later = session.last + HOUR;
        // Handed in: the task is in Review, whatever the host says of its program.
        for liveness in [Liveness::Alive, Liveness::Gone, Liveness::Unknown, Liveness::Unreachable] {
            assert_eq!(derive(TaskStatus::Review, &[facts(&session, liveness)], 0, later), TaskState::Review, "{liveness:?}");
        }
        // Its turn ended (Stop): gone afterwards, it stopped, it wasn't cut off.
        assert_ne!(of_session(&facts(&session, Liveness::Gone), 0, later).kind(), Kind::Interrupted);
        // Two seconds in, mid-turn, not yet in the host's list: not interrupted either.
        let (_dir, early) = read_log(&OPN2_LOG.lines().take(3).map(|line| format!("{line}\n")).collect::<String>());
        let at = started + 2;
        assert_eq!(facts(&early, Liveness::Gone).liveness_at(at), Liveness::Unknown);
        assert_eq!(of_session(&facts(&early, Liveness::Gone), 0, at).kind(), Kind::Working);
        assert_eq!(derive(TaskStatus::Doing, &[facts(&early, Liveness::Gone)], 0, at).kind(), Kind::Working);
        // Past the grace, a mid-turn program the host doesn't run is cut off.
        let past = started + crate::run_end::SPAWN_GRACE;
        assert_eq!(facts(&early, Liveness::Gone).liveness_at(past), Liveness::Gone);
        assert_eq!(of_session(&facts(&early, Liveness::Gone), 0, past).kind(), Kind::Interrupted);
    }

    /// A real host loss (the app reinstalled mid-turn): the exit line says host_lost, and the
    /// session waits in its place to resume, however young: idle. Its folder gone, it can't come
    /// back: interrupted.
    #[test]
    fn a_real_host_loss_waits_to_resume() {
        let lost = OPN2_LOG.lines().take(4).map(|line| format!("{line}\n")).collect::<String>()
            + "{\"ts\":\"2026-12-12T23:40:52Z\",\"event\":\"exit\",\"code\":null,\"how\":\"host_lost\"}\n";
        let (_dir, session) = read_log(&lost);
        assert!(session.exited);
        assert_eq!(session.exit_how.as_deref(), Some("host_lost"));
        let mut gone = session.clone();
        gone.worktree = Some(_dir.path().join("removed"));
        let mut waiting = session.clone();
        waiting.worktree = Some(_dir.path().to_path_buf());
        for at in [session.started + 6, session.last + HOUR] {
            for liveness in [Liveness::Gone, Liveness::Unknown] {
                assert_eq!(of_session(&facts(&waiting, liveness), 0, at), TaskState::Idle, "{liveness:?} at {at}");
                assert_eq!(of_session(&facts(&gone, liveness), 0, at), TaskState::Interrupted { since: session.last }, "{liveness:?} at {at}");
            }
        }
        let mut closed = waiting.clone();
        closed.closed = true;
        assert_ne!(of_session(&facts(&closed, Liveness::Gone), 0, session.last), TaskState::Idle, "closed: it doesn't come back");
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    fn liveness_at_upgrades_only_young_gone_without_overflow() {
        let kind: u8 = kani::any();
        kani::assume(kind < 4);
        let liveness = match kind {
            0 => Liveness::Alive,
            1 => Liveness::Gone,
            2 => Liveness::Unknown,
            _ => Liveness::Unreachable,
        };
        let started: u64 = kani::any();
        let now: u64 = kani::any();
        let mut session = Session::default();
        session.started = started;
        let facts = SessionFacts { session: &session, liveness, open_jobs: Vec::new(), turn_runs: None };
        let got = facts.liveness_at(now);
        let young = now < started.saturating_add(crate::run_end::SPAWN_GRACE);
        if liveness == Liveness::Gone && young {
            assert_eq!(got, Liveness::Unknown);
        } else {
            assert_eq!(got, liveness);
        }
    }
}
