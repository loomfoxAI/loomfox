//! What a bot's run shows in chat while it works and after: its thinking, the commands it ran
//! with their output, its plan, the files it read or changed, the pages it used, the commands it
//! asked you about and how full its context is. Read from the agent's own records, never from
//! its screen:
//!
//! - Claude Code's transcript (`transcript_path`, named in the session file): `thinking`,
//!   `tool_use` and `tool_result` blocks, `TodoWrite`'s list and each turn's `usage`.
//! - The session file: the permission prompts its hooks reported (`needs_you` with
//!   "Allow Bash: …?") while a tool call waited.
//!
//! Agents that keep no transcript Loomfox can read (Codex, Devin) have an empty trace: their
//! chat shows only what their hooks say (working, Stop, their reply).
//!
//! The rule the app follows: done work folds into one line, running and failed work stays open
//! ([`Item::open`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::run_diff::{self, ChangedFile, FileChange};
use crate::time;

/// Where a step stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Done,
    Failed,
    /// The run ended before the step did.
    Stopped,
}

/// A permission prompt a tool call waited on: still waiting, or what you answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Waiting,
    Approved,
    Denied,
    /// The run ended while it waited: nobody answered, and it didn't run.
    Unanswered,
    /// Loomfox said no itself, without asking you (too long to show you whole): told by the
    /// whole result of a Claude Code call that failed with no exit code, nobody having been asked.
    /// Never set for Codex.
    Refused,
}

/// What a group of quiet tool calls did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesVerb {
    /// `Read`, `Grep`, `Glob`, `LS`.
    Read,
    /// `Edit`, `MultiEdit`, `Write`, `NotebookEdit`.
    Edit,
}

/// One step of a plan (`TodoWrite`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanStep {
    /// The step as written: "Run the checkout tests".
    pub text: String,
    /// The same step while it runs, when the agent wrote one: "Running the checkout tests".
    pub active: Option<String>,
    pub state: PlanState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanState {
    Pending,
    InProgress,
    Completed,
}

/// A page the agent used: fetched (`WebFetch`) or found by a search (`WebSearch`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub title: Option<String>,
    pub url: String,
}

impl Source {
    /// The page's host without `www.`: "stripe.com".
    pub fn host(&self) -> String {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|url| url.host_str().map(|host| host.trim_start_matches("www.").to_string()))
            .unwrap_or_else(|| self.url.clone())
    }
}

/// One row of a run's trace.
// A trace is a few dozen rows, most of them calls: boxing the call's fields would only add indirection.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// The agent thought: for `secs`, and what it wrote down (empty when it kept it to itself).
    /// Running: the run is live and the agent hasn't answered since its last input.
    Thinking { secs: Option<u64>, text: String, state: State },
    /// A tool call that is its own row: a command (`Bash`), or any call you were asked about.
    Call {
        id: String,
        /// `Bash`, `Edit`, …
        tool: String,
        /// The command, or what the call is about (its file, URL or pattern).
        target: String,
        /// The agent's own words for it, when it gave some ("Run the tests").
        description: Option<String>,
        secs: Option<u64>,
        /// Its result's text, at most [`OUTPUT_LINES`] lines (the last ones), once it came.
        output: Option<String>,
        state: State,
        ask: Option<Ask>,
        /// What a test command's output says ([`crate::test_output`]), when it is a runner's.
        tests: Option<crate::test_output::Run>,
        /// Its whole result's text (its first and last [`LOG_LINES`] lines at most), for Copy log; `output`
        /// keeps only what the row shows.
        log: Option<Box<str>>,
        /// Its exit code, when its result says one.
        exit: Option<i32>,
    },
    /// Calls in a row that only read or only changed files, as one line: "Read 3 files".
    Files {
        verb: FilesVerb,
        targets: Vec<String>,
        state: State,
        /// What its edits changed, a call and a file at a time (empty for files it only read).
        changes: Vec<Arc<FileChange>>,
    },
    /// The agent's plan as it last wrote it.
    Plan { steps: Vec<PlanStep> },
    /// The pages it used, in the order it used them.
    Sources { sources: Vec<Source> },
}

/// A command's output keeps at most this many lines, its last.
pub const OUTPUT_LINES: usize = 12;

/// A command's copied log keeps at most this many lines from each end, with a line saying how
/// many were cut between them ([`ends`]): a bug report needs how it began and how it ended.
pub const LOG_LINES: usize = 200;

impl Item {
    /// Whether the row shows what is under it at first: done work folds, running and failed work
    /// stays open.
    pub fn open(&self) -> bool {
        match self {
            Item::Thinking { state, text, .. } => *state == State::Running && !text.is_empty(),
            Item::Call { state, output, ask, .. } => match state {
                State::Failed => true,
                State::Running => output.is_some() || *ask == Some(Ask::Waiting),
                State::Done | State::Stopped => false,
            },
            Item::Files { state, .. } => *state == State::Failed,
            Item::Plan { steps } => steps.iter().any(|step| step.state != PlanState::Completed),
            Item::Sources { .. } => false,
        }
    }

    /// Whether anything can be shown under the row (it gets a chevron).
    pub fn has_more(&self) -> bool {
        match self {
            Item::Thinking { text, .. } => !text.is_empty(),
            Item::Call { output, state, ask, .. } => {
                output.as_deref().is_some_and(|text| !text.trim().is_empty()) || (*state == State::Failed && !matches!(ask, Some(Ask::Denied | Ask::Unanswered)))
            },
            Item::Files { targets, .. } => !targets.is_empty(),
            Item::Plan { steps } => !steps.is_empty(),
            Item::Sources { sources } => !sources.is_empty(),
        }
    }

    /// The step as plain text for Copy: a command as `$ <full command>`, then its whole output
    /// (or `(no output)`), its exit code and how it ended with how long it took.
    pub fn log(&self) -> String {
        match self {
            Item::Call { tool, target, secs, output, state, ask, log, exit, .. } => {
                let mut out = if tool == "Bash" { format!("$ {target}") } else { format!("{tool} {target}").trim_end().to_string() };
                let ran = !matches!(ask, Some(Ask::Denied | Ask::Unanswered));
                if ran {
                    let text = log.as_deref().or(output.as_deref()).map(str::trim_end).filter(|text| !text.trim().is_empty());
                    out.push('\n');
                    out.push_str(text.unwrap_or("(no output)"));
                }
                // Claude Code's result already starts with "Exit code N"; Codex's doesn't.
                if let Some(code) = exit.filter(|_| !log.as_deref().or(output.as_deref()).is_some_and(|text| text.starts_with("Exit code"))) {
                    out.push_str(&format!("\n[exit code {code}]"));
                }
                let how = match (state, ask) {
                    (_, Some(Ask::Denied)) => "asked to run, denied by you",
                    (_, Some(Ask::Unanswered)) => "asked to run, not answered",
                    (State::Running, _) => "still running",
                    (State::Failed, _) => "failed",
                    (State::Stopped, _) => "stopped",
                    (State::Done, _) => "done",
                };
                match secs.filter(|secs| *secs > 0) {
                    Some(secs) => out.push_str(&format!("\n[{how} in {secs}s]")),
                    None => out.push_str(&format!("\n[{how}]")),
                }
                out
            },
            Item::Thinking { secs, text, .. } => {
                let head = secs.map_or("Thought".to_string(), |secs| format!("Thought for {secs}s"));
                if text.trim().is_empty() { head } else { format!("{head}\n{text}") }
            },
            Item::Files { verb, targets, changes, .. } => {
                let head = if *verb == FilesVerb::Read { "Read" } else { "Edited" };
                let unmade = |target: &str| unmade(changes, target).map(|how| format!(" ({how})")).unwrap_or_default();
                std::iter::once(head.to_string()).chain(targets.iter().map(|target| format!("  {target}{}", unmade(target)))).collect::<Vec<_>>().join("\n")
            },
            Item::Plan { steps } => std::iter::once("Plan".to_string())
                .chain(steps.iter().map(|step| {
                    let mark = match step.state {
                        PlanState::Completed => "[x]",
                        PlanState::InProgress => "[~]",
                        PlanState::Pending => "[ ]",
                    };
                    format!("  {mark} {}", step.text)
                }))
                .collect::<Vec<_>>()
                .join("\n"),
            Item::Sources { sources } => std::iter::once("Sources".to_string())
                .chain(sources.iter().map(|source| format!("  {}", source.url)))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    pub fn state(&self) -> State {
        match self {
            Item::Thinking { state, .. } | Item::Call { state, .. } | Item::Files { state, .. } => *state,
            Item::Plan { steps } => {
                if steps.iter().all(|step| step.state == PlanState::Completed) {
                    State::Done
                } else {
                    State::Running
                }
            },
            Item::Sources { .. } => State::Done,
        }
    }
}

/// How full the agent's context was at its last turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextUse {
    pub model: String,
    /// What the last turn sent: its input, and the cached input it read and wrote.
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    /// The model's context window, when Loomfox knows it ([`window`]).
    pub window: Option<u64>,
}

impl ContextUse {
    /// Every token the last turn's context held.
    pub fn used(&self) -> u64 {
        self.input + self.cached + self.output
    }

    /// The share of the window it held, rounded, at least 1 once anything is in it.
    pub fn percent(&self) -> Option<u64> {
        let window = self.window.filter(|window| *window > 0)?;
        let used = self.used();
        Some(if used == 0 { 0 } else { (used * 100).div_ceil(window).min(100) })
    }
}

/// Claude models' context window: 200k, or 1M once a turn held more than 200k (only the
/// long-context models get there). None for a model this doesn't know.
pub fn window(model: &str, used: u64) -> Option<u64> {
    const STANDARD: u64 = 200_000;
    const LONG: u64 = 1_000_000;
    model.starts_with("claude-").then_some(if used > STANDARD { LONG } else { STANDARD })
}

/// Where and when a row of the trace began: one per item, in the same order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    /// When the record that began it was written.
    pub at: Option<u64>,
    /// The turn it is part of: an index into [`Trace::turns`].
    pub turn: usize,
    /// The step of that turn's plan that was in progress when it began, by its place in the
    /// plan; None without a plan or between steps.
    pub step: Option<usize>,
    /// For an edits row: the lines its edits added and removed, from what the calls sent.
    pub lines: Option<(usize, usize)>,
}

/// A run's trace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    pub items: Vec<Item>,
    /// Each item's [`Meta`], index for index.
    pub meta: Vec<Meta>,
    /// When each turn began (the prompt that started it), oldest first. A run that has rows has
    /// at least one.
    pub turns: Vec<u64>,
    pub context: Option<ContextUse>,
    /// The model the agent last ran with, as its records name it (Claude Code's replies, Codex's
    /// turn context), even before any usage was reported.
    pub model: Option<String>,
    /// When the agent's first and last records were written (Unix seconds).
    pub first: Option<u64>,
    pub last: Option<u64>,
    /// A command's whole text by its call's id, when its row shows less (its first line, cut at
    /// 400 characters): what Copy log gives.
    pub commands: HashMap<String, String>,
}

/// Gives every item without one its [`Meta`] (`at`, `turn`, `step`), opening a first turn at `at`
/// when there is none yet.
fn fill_meta(trace: &mut Trace, at: Option<u64>, turn: usize, step: Option<usize>) {
    if trace.meta.len() < trace.items.len() && trace.turns.is_empty() {
        trace.turns.push(trace.first.or(at).unwrap_or(0));
    }
    while trace.meta.len() < trace.items.len() {
        trace.meta.push(Meta { at, turn, step, lines: None });
    }
}

/// Whether the last row is part of turn `turn` (a row with no [`Meta`] yet began just now): a
/// files row takes in more calls of its own turn only.
fn last_in(trace: &Trace, turn: usize) -> bool {
    trace.items.len().checked_sub(1).and_then(|last| trace.meta.get(last)).is_none_or(|meta| meta.turn == turn)
}

/// Why nothing came of the edits to `target`, when nothing did: how the last of them ended.
pub fn unmade(changes: &[Arc<FileChange>], target: &str) -> Option<&'static str> {
    let of = || changes.iter().filter(|change| change.path == target);
    if of().any(|change| change.shows()) { None } else { of().next_back().and_then(|change| change.unmade()) }
}

/// Each edits row's lines, counted from the edits that were or are being made, and the changes'
/// own lines kept within bounds: once the trace is settled.
fn count_edits(trace: &mut Trace) {
    for (item, meta) in trace.items.iter().zip(&mut trace.meta) {
        if let Item::Files { verb: FilesVerb::Edit, changes, .. } = item {
            let made = changes.iter().filter(|change| change.shows());
            meta.lines = Some(made.fold((0, 0), |(added, removed), change| (added + change.added, removed + change.removed)));
        }
    }
    let changes = trace.items.iter_mut().filter_map(|item| match item {
        Item::Files { changes, .. } => Some(changes),
        _ => None,
    });
    run_diff::trim(changes.flatten());
}

impl Trace {
    /// The items of turn `turn`, with their place in [`Trace::items`].
    pub fn turn_items(&self, turn: usize) -> impl Iterator<Item = (usize, &Item, &Meta)> {
        self.items.iter().zip(&self.meta).enumerate().filter(move |(_, (_, meta))| meta.turn == turn).map(|(ix, (item, meta))| (ix, item, meta))
    }

    /// Every change the edits of turn `turn` (of the whole run when None) made or are making, by
    /// file.
    pub fn changed(&self, turn: Option<usize>) -> Vec<ChangedFile> {
        let of = |ix: usize| turn.is_none_or(|turn| self.meta.get(ix).is_some_and(|meta| meta.turn == turn));
        run_diff::by_file(self.items.iter().enumerate().filter(|(ix, _)| of(*ix)).flat_map(|(_, item)| match item {
            Item::Files { changes, .. } => changes.as_slice(),
            _ => &[],
        }))
    }

    /// The plan turn `turn` last wrote, when it wrote one.
    pub fn turn_plan(&self, turn: usize) -> Option<&[PlanStep]> {
        self.turn_items(turn).find_map(|(_, item, _)| match item {
            Item::Plan { steps } => Some(steps.as_slice()),
            _ => None,
        })
    }

    /// The plan's progress: (steps done, steps), and the step it is on (1-based) while one runs.
    pub fn progress(&self) -> Option<(usize, usize, Option<usize>)> {
        self.items.iter().rev().find_map(|item| match item {
            Item::Plan { steps } if !steps.is_empty() => {
                let done = steps.iter().filter(|step| step.state == PlanState::Completed).count();
                let on = steps.iter().position(|step| step.state == PlanState::InProgress).map(|ix| ix + 1);
                Some((done, steps.len(), on))
            },
            _ => None,
        })
    }

    /// Commands it ran (each `Bash` call that ran).
    pub fn commands(&self) -> usize {
        self.items
            .iter()
            .filter(|item| matches!(item, Item::Call { tool, state: State::Done | State::Failed, ask, .. } if tool == "Bash" && !matches!(ask, Some(Ask::Denied | Ask::Unanswered))))
            .count()
    }

    /// The permission prompt it waits on now: the call's tool and target.
    pub fn waiting(&self) -> Option<(&str, &str)> {
        self.items.iter().rev().find_map(|item| match item {
            Item::Call { tool, target, ask: Some(Ask::Waiting), state: State::Running, .. } => Some((tool.as_str(), target.as_str())),
            _ => None,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Whether a step of it still runs (a call, a files row or its thinking; a plan is only
    /// what it wrote): read live, only while its turn goes on ([`read_until`]).
    pub fn running(&self) -> bool {
        self.items.iter().any(|item| item.state() == State::Running && !matches!(item, Item::Plan { .. }))
    }

    /// The run's whole log as plain text for Copy log: when it started and ended, then each step
    /// in order ([`Item::log`]), blank lines between.
    pub fn log(&self) -> String {
        let at = |secs: u64| time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs));
        let mut parts = Vec::new();
        let times: Vec<String> = [("Started", self.first), ("Last activity", self.last)].iter().filter_map(|(label, secs)| secs.map(|secs| format!("{label}: {}", at(secs)))).collect();
        if !times.is_empty() {
            parts.push(times.join("\n"));
        }
        parts.extend(self.items.iter().map(Item::log));
        parts.join("\n\n")
    }
}

/// A permission prompt a session's hooks reported: when, and what it asked ("Allow Bash: …?").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub at: u64,
    pub detail: String,
    /// The call it is about, by its tool and whole input
    /// ([`crate::approval::command::call_key`]), when the hook named it (`{"event":"asked"}` on
    /// the line before). None: only its cut words say.
    pub key: Option<String>,
}

/// The permission prompts in a session file's text, oldest first, with when each was answered
/// (the next status that isn't one); None while it waits.
pub fn prompts(session_text: &str) -> Vec<(Prompt, Option<u64>)> {
    let mut out: Vec<(Prompt, Option<u64>)> = Vec::new();
    // The call the line before named, for the prompt on this line only.
    let mut named: Option<String> = None;
    for line in session_text.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        let at = value.get("ts").and_then(Value::as_str).and_then(time::parse_rfc3339).unwrap_or(0);
        let event = value.get("event").and_then(Value::as_str);
        let call = named.take();
        if event == Some("asked") {
            named = value.get("key").and_then(Value::as_str).filter(|id| !id.is_empty()).map(str::to_string);
            continue;
        }
        if event == Some("exit") {
            if let Some(last) = out.last_mut().filter(|(_, answered)| answered.is_none()) {
                last.1 = Some(at);
            }
            continue;
        }
        if event != Some("status") {
            continue;
        }
        let status = value.get("status").and_then(Value::as_str).unwrap_or_default();
        let detail = value.get("detail").and_then(Value::as_str).unwrap_or_default();
        if status == "needs_you" && detail.starts_with("Allow ") {
            out.push((Prompt { at, detail: detail.to_string(), key: call }, None));
        } else if let Some(last) = out.last_mut().filter(|(_, answered)| answered.is_none()) {
            last.1 = Some(at);
        }
    }
    out
}

/// What Claude Code writes as the result of a tool call you said no to.
const DENIED: &str = "The user doesn't want to proceed with this tool use";

/// What Claude Code writes in the transcript when its turn is cut short with Esc (also "… for
/// tool use]").
const CUT_SHORT: &str = "[Request interrupted by user";

/// Tools that only read, folded together.
const READS: [&str; 4] = ["Read", "Grep", "Glob", "LS"];
/// Tools that change files, folded together.
const EDITS: [&str; 4] = ["Edit", "MultiEdit", "Write", "NotebookEdit"];

/// When a session's agent last said its turn ended, from its session file's text: the latest
/// status when that is Ready (Claude Code's Stop, Codex's notify), Idle or Failed. None while
/// its latest status says it works or asks (or it has none).
pub fn turn_end(session_text: &str) -> Option<u64> {
    let last = session_text
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|value| value.get("event").and_then(Value::as_str) == Some("status"))?;
    let ended = matches!(last.get("status").and_then(Value::as_str), Some("ready" | "idle" | "failed"));
    ended.then(|| last.get("ts").and_then(Value::as_str).and_then(time::parse_rfc3339)).flatten()
}

/// A Claude Code transcript (`text`) as a trace. `prompts`: the session's permission prompts
/// ([`prompts`]); `live`: its program still runs, so steps without an end are running (else
/// stopped).
pub fn read(text: &str, prompts: &[(Prompt, Option<u64>)], live: bool) -> Trace {
    read_until(text, prompts, live, None, &|_| false)
}

/// [`read`], its agent having said its turn ended at `ended` ([`turn_end`]): a step without an
/// end that began by then stopped with that turn, even while its program still runs. One that
/// began after it (a turn its session file doesn't tell of yet, as Codex says only when a turn
/// ends) still runs. `refused`: whether Loomfox's hook kept a refusal of the call with this key
/// ([`crate::approval::command::call_key`], [`crate::approval::command::refused`]).
pub fn read_until(text: &str, prompts: &[(Prompt, Option<u64>)], live: bool, ended: Option<u64>, refused: &dyn Fn(&str) -> bool) -> Trace {
    let mut trace = Trace::default();
    // Each call's row, by its id; and when it was asked for.
    let mut calls: HashMap<String, (usize, u64)> = HashMap::new();
    // What each quiet call (a read, an edit) named, for one refused without asking you.
    // With the whole of what it named, uncut, for a request about it.
    let mut quiet: HashMap<String, (String, String, String)> = HashMap::new();
    // Each call's tool and whole input as a key ([`crate::approval::command::call_key`]): what
    // a permission prompt and a refusal name it by.
    let mut keys: HashMap<String, String> = HashMap::new();
    // When each call's result came in.
    let mut ended_at: HashMap<String, u64> = HashMap::new();
    // Every call each files row ever had, by id, in order.
    let mut row_calls: HashMap<usize, Vec<String>> = HashMap::new();
    // How many calls of each files row wait for their result.
    let mut open_files: HashMap<usize, usize> = HashMap::new();
    let mut plan_at: Option<usize> = None;
    let mut sources_at: Option<usize> = None;
    // When the agent last got something to answer (your prompt, a tool's result).
    let mut input_at: Option<u64> = None;
    // The agent has said or done nothing since its last input.
    let mut waiting_on_agent = false;
    // The turn under way, the plan step in progress in it, whether the agent answered since its
    // prompt (a prompt after that starts the next turn), and when the last record was written.
    let (mut turn, mut step, mut answered, mut line_at) = (0usize, None::<usize>, false, None::<u64>);
    for line in text.lines() {
        // Rows added by the last record began then, in the turn and step it was in.
        fill_meta(&mut trace, line_at, turn, step);
        // Progress and summary lines are skipped before parsing.
        if !(line.contains("\"assistant\"") || line.contains("\"user\"")) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        if value.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let kind = value.get("type").and_then(Value::as_str);
        let at = value.get("timestamp").and_then(Value::as_str).and_then(time::parse_rfc3339);
        line_at = at.or(line_at);
        if let Some(at) = at {
            trace.first.get_or_insert(at);
            trace.last = Some(at);
        }
        let Some(content) = value.pointer("/message/content") else { continue };
        match kind {
            Some("user") => {
                let parts = content.as_array().cloned().unwrap_or_default();
                let results: Vec<&Value> = parts.iter().filter(|part| part.get("type").and_then(Value::as_str) == Some("tool_result")).collect();
                // Esc, or a new message sent over its turn: that turn is over. A note of Claude
                // Code's own, never an input or a turn: what you send next begins one.
                if results.is_empty() && result_text(content).trim_start().starts_with(CUT_SHORT) {
                    (waiting_on_agent, answered) = (false, true);
                    continue;
                }
                // A meta line (a hook's note, a command's caveat) is not an input to answer.
                let meta = value.get("isMeta").and_then(Value::as_bool) == Some(true);
                if results.is_empty() && !meta {
                    input_at = at.or(input_at);
                    waiting_on_agent = true;
                    // Your prompt after the agent answered the last one: a new turn, with its own
                    // plan and sources.
                    if trace.turns.is_empty() || answered {
                        trace.turns.push(at.or(line_at).unwrap_or(0));
                        turn = trace.turns.len() - 1;
                        (step, answered, plan_at, sources_at) = (None, false, None, None);
                    }
                }
                // It tells of one call only: with more results in the record, it isn't there.
                let patch = value.get("toolUseResult").filter(|_| results.len() == 1);
                for result in results {
                    let id = result.get("tool_use_id").and_then(Value::as_str).unwrap_or_default();
                    let output = result_text(result.get("content").unwrap_or(&Value::Null));
                    let failed = result.get("is_error").and_then(Value::as_bool) == Some(true);
                    // Loomfox's own no (too long to show you): its hook's own record of refusing this
                    // call, and a result that is that no and nothing else (no exit code: it never
                    // ran). Either alone is just a failure.
                    let refusal = failed
                        && exit_code(&output).is_none()
                        && output.trim() == crate::approval::command::TOO_LONG
                        && keys.get(id).is_some_and(|key| refused(key));
                    // Words that hold Loomfox's own no are never taken for yours either.
                    let denied = failed && output.contains(DENIED) && !output.contains(crate::approval::command::TOO_LONG);
                    input_at = at.or(input_at);
                    waiting_on_agent = true;
                    ended_at.entry(id.to_string()).or_insert(at.unwrap_or(0));
                    let Some((row, asked_at)) = calls.get(id).copied() else { continue };
                    let secs = at.map(|at| at.saturating_sub(asked_at));
                    match trace.items.get_mut(row) {
                        Some(Item::Call { secs: took, output: shown, state, ask, tool, tests, log, exit, .. }) => {
                            *took = secs;
                            *state = if failed && !denied { State::Failed } else { State::Done };
                            if denied {
                                *ask = Some(Ask::Denied);
                            } else if ask.is_some() {
                                *ask = Some(Ask::Approved);
                            } else if refusal {
                                *ask = Some(Ask::Refused);
                            }
                            *shown = (!denied).then(|| last_lines(&output, OUTPUT_LINES)).filter(|text| !text.trim().is_empty());
                            *log = (!denied).then(|| ends(&output, LOG_LINES)).filter(|text| !text.trim().is_empty()).map(String::into_boxed_str);
                            *exit = exit_code(&output);
                            // Read from the whole output: the shown lines are only its last.
                            *tests = (tool == "Bash" && !denied).then(|| crate::test_output::parse(&output)).flatten();
                            if tool == "WebSearch" && let Some(row) = sources_at {
                                let found = search_links(&output);
                                if let Some(Item::Sources { sources }) = trace.items.get_mut(row) {
                                    for source in found {
                                        if !sources.iter().any(|known| known.url == source.url) {
                                            sources.push(source);
                                        }
                                    }
                                }
                            }
                        },
                        Some(Item::Files { state, targets, changes, .. }) => {
                            if let Some(change) = changes.iter_mut().find(|change| change.id == id) {
                                *change = Arc::new(if failed {
                                    FileChange { state: if denied { State::Done } else { State::Failed }, denied, ..(**change).clone() }
                                } else {
                                    run_diff::made(change, patch, &output)
                                });
                            }
                            let left = open_files.entry(row).or_default();
                            *left = left.saturating_sub(1);
                            // Refused by Loomfox without asking you: a row of its own that says
                            // so, as a command's would; the edits row keeps every other call, and
                            // every file another call of it named.
                            if let Some((tool, target, _)) = quiet.get(id).filter(|_| refusal).cloned() {
                                let ids = row_calls.entry(row).or_default();
                                let alone = ids.as_slice() == [id.to_string()];
                                ids.retain(|other| other != id);
                                let named_by_another = ids.iter().any(|other| quiet.get(other).is_some_and(|(_, named, _)| *named == target));
                                let refused = Item::Call {
                                    id: id.to_string(),
                                    tool,
                                    target: target.clone(),
                                    description: None,
                                    secs,
                                    output: Some(output.clone()),
                                    state: State::Failed,
                                    ask: Some(Ask::Refused),
                                    tests: None,
                                    log: None,
                                    exit: None,
                                };
                                if alone {
                                    trace.items[row] = refused;
                                } else {
                                    if !named_by_another {
                                        targets.retain(|other| *other != target);
                                    }
                                    // Its change too, and so its lines: counted from what is left.
                                    changes.retain(|change| change.id != id);
                                    if *state == State::Running && *left == 0 {
                                        *state = State::Done;
                                    }
                                    trace.items.push(refused);
                                }
                                continue;
                            }
                            if failed && !denied {
                                *state = State::Failed;
                            } else if *state == State::Running && *left == 0 {
                                *state = State::Done;
                            }
                        },
                        _ => {},
                    }
                }
            },
            Some("assistant") => {
                waiting_on_agent = false;
                answered = true;
                if let Some(model) = value.pointer("/message/model").and_then(Value::as_str).filter(|model| !model.is_empty() && *model != "<synthetic>") {
                    trace.model = Some(model.to_string());
                }
                if let Some(usage) = value.pointer("/message/usage") {
                    let model = value.pointer("/message/model").and_then(Value::as_str).unwrap_or_default();
                    if !model.is_empty() && model != "<synthetic>" {
                        let n = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
                        let mut used = ContextUse {
                            model: model.to_string(),
                            input: n("input_tokens"),
                            cached: n("cache_creation_input_tokens") + n("cache_read_input_tokens"),
                            output: n("output_tokens"),
                            window: None,
                        };
                        used.window = window(model, used.used());
                        trace.context = Some(used);
                    }
                }
                let Some(parts) = content.as_array() else { continue };
                for part in parts {
                    match part.get("type").and_then(Value::as_str) {
                        Some("thinking") => {
                            let text = part.get("thinking").and_then(Value::as_str).unwrap_or_default().trim().to_string();
                            let secs = at.zip(input_at).map(|(at, since)| at.saturating_sub(since));
                            // Thinking blocks in a row read as one.
                            if let Some(Item::Thinking { secs: before, text: said, .. }) = trace.items.last_mut() {
                                *before = match (*before, secs) {
                                    (Some(a), Some(b)) => Some(a.max(b)),
                                    (a, b) => a.or(b),
                                };
                                if !text.is_empty() {
                                    if !said.is_empty() {
                                        said.push_str("\n\n");
                                    }
                                    said.push_str(&text);
                                }
                            } else {
                                trace.items.push(Item::Thinking { secs, text, state: State::Done });
                            }
                        },
                        Some("tool_use") => {
                            let id = part.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
                            if id.is_empty() || calls.contains_key(&id) {
                                continue;
                            }
                            let tool = part.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                            let input = part.get("input").unwrap_or(&Value::Null);
                            let asked = at.unwrap_or(0);
                            keys.insert(id.clone(), crate::approval::command::call_key(&tool, input));
                            input_at = at.or(input_at);
                            if tool == "TodoWrite" {
                                let steps = plan(input);
                                // Calls from here on are part of the step now in progress.
                                fill_meta(&mut trace, line_at, turn, step);
                                step = steps.iter().position(|step| step.state == PlanState::InProgress);
                                match plan_at {
                                    Some(row) => trace.items[row] = Item::Plan { steps },
                                    None => {
                                        plan_at = Some(trace.items.len());
                                        trace.items.push(Item::Plan { steps });
                                    },
                                }
                                calls.insert(id.clone(), (usize::MAX, asked));
                                continue;
                            }
                            if tool == "WebFetch"
                                && let Some(url) = text_of(input, "url")
                            {
                                add_source(&mut trace, &mut sources_at, Source { title: None, url: url.to_string() });
                                calls.insert(id, (usize::MAX, asked));
                                continue;
                            }
                            let target = target(&tool, input);
                            if tool == "Bash"
                                && let Some(whole) = text_of(input, "command").filter(|whole| *whole != target)
                            {
                                trace.commands.insert(id.clone(), whole.to_string());
                            }
                            if tool == "WebSearch" {
                                // Its row is the sources; what it found joins them with its result.
                                if sources_at.is_none() {
                                    sources_at = Some(trace.items.len());
                                    trace.items.push(Item::Sources { sources: Vec::new() });
                                }
                                trace.items.push(Item::Call {
                                    id: id.clone(),
                                    tool: tool.clone(),
                                    target,
                                    description: None,
                                    secs: None,
                                    output: None,
                                    state: State::Running,
                                    ask: None,
                                    tests: None,
                                    log: None,
                                    exit: None,
                                });
                                // Hidden in the app (the sources say it); kept so its result
                                // has a row.
                                calls.insert(id, (trace.items.len() - 1, asked));
                                continue;
                            }
                            let verb = if READS.contains(&tool.as_str()) {
                                Some(FilesVerb::Read)
                            } else if EDITS.contains(&tool.as_str()) {
                                Some(FilesVerb::Edit)
                            } else {
                                None
                            };
                            if let Some(verb) = verb {
                                quiet.insert(id.clone(), (tool.clone(), target.clone(), named_whole(&tool, input)));
                                let change = (verb == FilesVerb::Edit).then(|| Arc::new(run_diff::sent(&id, &tool, &target, input)));
                                let same_turn = last_in(&trace, turn);
                                if let Some(Item::Files { verb: last, targets, state, changes }) = trace.items.last_mut()
                                    && same_turn
                                    && *last == verb
                                    && *state != State::Failed
                                {
                                    changes.extend(change);
                                    if !targets.contains(&target) {
                                        targets.push(target);
                                    }
                                    *state = State::Running;
                                } else {
                                    trace.items.push(Item::Files { verb, targets: vec![target], state: State::Running, changes: change.into_iter().collect() });
                                }
                                let row = trace.items.len() - 1;
                                *open_files.entry(row).or_default() += 1;
                                row_calls.entry(row).or_default().push(id.clone());
                                calls.insert(id, (row, asked));
                                continue;
                            }
                            let description = text_of(input, "description").filter(|_| tool == "Bash").map(str::to_string);
                            trace.items.push(Item::Call { id: id.clone(), tool, target, description, secs: None, output: None, state: State::Running, ask: None, tests: None, log: None, exit: None });
                            calls.insert(id, (trace.items.len() - 1, asked));
                        },
                        _ => {},
                    }
                }
            },
            _ => {},
        }
    }
    fill_meta(&mut trace, line_at, turn, step);
    // Permission prompts: each to the call the hook named by its tool and whole input (the
    // latest asked by then whose result hadn't come in yet, not another prompt's). One it didn't name, or no call has, is a row
    // of its own with only its cut words, never matched to a call by them. Rows are added once
    // every prompt has found its call, so none moves a row another prompt goes by.
    let mut taken: HashSet<&str> = HashSet::new();
    let mut added: Vec<(usize, usize, Item, Meta)> = Vec::new();
    for (n, (prompt, _answered)) in prompts.iter().enumerate() {
        let named = prompt.key.as_deref().and_then(|key| {
            calls
                .iter()
                .filter(|(id, (row, asked))| {
                    *row != usize::MAX
                        && *asked <= prompt.at
                        && ended_at.get(id.as_str()).is_none_or(|ended| *ended > prompt.at)
                        && keys.get(*id).is_some_and(|of| of == key)
                        && !taken.contains(id.as_str())
                })
                .max_by_key(|(_, (row, asked))| (*asked, *row))
                .map(|(id, (row, _))| (id.as_str(), *row))
        });
        if let Some((id, _)) = named {
            taken.insert(id);
        }
        if let Some((named_id, row)) = named
            && let Some(Item::Call { id, ask, state, tool, target, .. }) = trace.items.get_mut(row)
            && id.as_str() == named_id
            && ask.is_none()
        {
            *ask = Some(if *state == State::Running { Ask::Waiting } else { Ask::Approved });
            // What you are asked to run is the whole command, never its row's first line.
            if *ask == Some(Ask::Waiting)
                && tool == "Bash"
                && let Some(whole) = trace.commands.get(named_id)
            {
                *target = whole.clone();
            }
            continue;
        }
        let (tool, cut) = prompt_words(&prompt.detail);
        // A quiet call (an edit) it named: a row of its own, with the whole of what it names.
        // Anything else: a row of its own with its cut words.
        let (target, after) = match named.and_then(|(id, row)| quiet.get(id).filter(|_| matches!(trace.items.get(row), Some(Item::Files { state: State::Running, .. }))).map(|(_, _, whole)| (whole.clone(), row))) {
            Some((whole, row)) => (whole, Some(row)),
            None => (cut, trace.items.iter().rposition(|item| item.state() == State::Running)),
        };
        let meta = after.or(trace.meta.len().checked_sub(1)).and_then(|row| trace.meta.get(row)).map(|meta| Meta { lines: None, ..meta.clone() });
        let item = Item::Call {
            id: format!("prompt-{}", prompt.at),
            tool,
            target,
            description: None,
            secs: None,
            output: None,
            state: State::Running,
            ask: Some(Ask::Waiting),
            tests: None,
            log: None,
            exit: None,
        };
        added.push((after.map_or(trace.items.len(), |row| row + 1), n, item, meta.unwrap_or(Meta { at: Some(prompt.at), turn, step, lines: None })));
    }
    // Last place first; at one place, the later prompt first, so they read in order.
    added.sort_by_key(|(at, n, _, _)| std::cmp::Reverse((*at, *n)));
    for (at, _, item, meta) in added {
        trace.items.insert(at, item);
        trace.meta.insert(at, meta);
    }
    // A prompt answered that its call doesn't show yet stays waiting only while it waits.
    for item in &mut trace.items {
        if let Item::Call { ask: Some(ask @ Ask::Waiting), id, .. } = item
            && let Some(at) = id.strip_prefix("prompt-").and_then(|at| at.parse::<u64>().ok())
            && prompts.iter().any(|(prompt, answered)| prompt.at == at && answered.is_some())
        {
            *ask = Ask::Approved;
        }
    }
    let keep: Vec<bool> =
        trace.items.iter().map(|item| !matches!(item, Item::Call { id, ask: Some(Ask::Approved), state: State::Running, .. } if id.starts_with("prompt-"))).collect();
    let mut kept = keep.iter();
    trace.items.retain(|_| kept.next().copied().unwrap_or(true));
    let mut kept = keep.iter();
    trace.meta.retain(|_| kept.next().copied().unwrap_or(true));
    settle(&mut trace, Settle { live, ended, waiting_on_agent, input_at, last_at: line_at });
    fill_meta(&mut trace, input_at.or(line_at), turn, step);
    count_edits(&mut trace);
    trace
}

/// How a trace ends ([`settle`]).
struct Settle {
    /// Its program still runs.
    live: bool,
    /// When its agent last said its turn ended ([`turn_end`]).
    ended: Option<u64>,
    /// The agent has said or done nothing since its last input, at `input_at`.
    waiting_on_agent: bool,
    input_at: Option<u64>,
    /// When the last record was written: when the rows it added (with no [`Meta`] yet) began.
    last_at: Option<u64>,
}

/// When the turn `trace` tells of began, while a step of it still runs ([`Trace::running`]: read
/// live, after its agent last said its turn ended): what a session's own state reads
/// ([`SessionFacts::turn_runs`](crate::task_state::SessionFacts::turn_runs)), so it works
/// exactly when its chat says so. None while nothing runs.
pub fn turn_runs(trace: &Trace) -> Option<u64> {
    trace.running().then(|| trace.turns.last().copied().or(trace.first).unwrap_or(0))
}

/// Whether a step that began at `began` and has no end yet still runs: only while its program
/// runs (`live`) and its agent hasn't said, since the step began, that its turn ended (`ended`).
/// Not whether hooks spoke lately: a command can run quietly for an hour.
pub fn still_runs(live: bool, began: Option<u64>, ended: Option<u64>) -> bool {
    live && ended.is_none_or(|ended| began.is_some_and(|began| began > ended))
}

/// A trace's end: once its turn or its run is over what still ran stopped (and a prompt nobody
/// answered didn't run); while it runs, with the agent's answer still to come, it thinks.
fn settle(trace: &mut Trace, end: Settle) {
    let turns = trace.turns.len();
    for (ix, item) in trace.items.iter_mut().enumerate() {
        let began = trace.meta.get(ix).and_then(|meta| meta.at).or(end.last_at);
        // A turn after its own began: whatever it left open stopped (an interrupted call).
        let earlier_turn = trace.meta.get(ix).is_some_and(|meta| meta.turn + 1 < turns);
        if !earlier_turn && still_runs(end.live, began, end.ended) {
            continue;
        }
        match item {
            // A prompt that waited when the run ended was never answered: it didn't run.
            Item::Call { ask: Some(ask @ Ask::Waiting), state, .. } => {
                *ask = Ask::Unanswered;
                *state = State::Stopped;
            },
            Item::Call { state, .. } if *state == State::Running => *state = State::Stopped,
            Item::Files { state, changes, .. } if *state == State::Running => {
                *state = State::Stopped;
                for change in changes.iter_mut().filter(|change| change.state == State::Running) {
                    Arc::make_mut(change).state = State::Stopped;
                }
            },
            _ => {},
        }
    }
    if end.waiting_on_agent && still_runs(end.live, end.input_at.or(end.last_at), end.ended) && !trace.running() {
        trace.items.push(Item::Thinking { secs: end.input_at.map(|since| time::now_secs().saturating_sub(since)), text: String::new(), state: State::Running });
    }
}

/// Reads a run's trace from its transcripts (in order) and its session file. Empty when it has
/// no transcript Loomfox can read.
pub fn read_run(transcripts: &[PathBuf], session_file: &Path, live: bool) -> Trace {
    let session = crate::read_regular(session_file).unwrap_or_default();
    let (prompts, ended) = (prompts(&session), turn_end(&session));
    let mut text = String::new();
    for path in transcripts {
        if let Some(more) = crate::read_regular(path) {
            text.push_str(&more);
            if !text.ends_with('\n') {
                text.push('\n');
            }
        }
    }
    read_until(&text, &prompts, live, ended, &|id| crate::approval::command::refused(session_file, id))
}

/// Re-reads a run's trace only when its files changed size (the app reads live runs every
/// second).
#[derive(Default)]
pub struct Cache {
    // Live and not are kept apart: some callers read a live run's trace only for its model.
    known: HashMap<(PathBuf, bool), (Vec<u64>, Trace)>,
}

impl Cache {
    /// A Claude Code run's trace (`codex` false: `transcripts` are its transcripts), or a Codex
    /// run's (`transcripts` is its rollout, [`read_codex`]; a rollout that doesn't read is no
    /// trace).
    pub fn read(&mut self, transcripts: &[PathBuf], session_file: &Path, live: bool, codex: bool) -> Trace {
        // A live trace's thinking clock moves without the files changing.
        let thinks = |trace: &Trace| trace.items.iter().any(|item| matches!(item, Item::Thinking { state: State::Running, .. }));
        let key = (session_file.to_path_buf(), live);
        if self.known.get(&key).is_some_and(|(_, trace)| thinks(trace)) {
            self.known.remove(&key);
        }
        self.kept(transcripts, session_file, live, codex).clone()
    }

    /// [`read`](Self::read) without a copy, and with its thinking clock as it was last read.
    pub fn kept(&mut self, transcripts: &[PathBuf], session_file: &Path, live: bool, codex: bool) -> &Trace {
        let sizes: Vec<u64> = std::iter::once(session_file)
            .chain(transcripts.iter().map(PathBuf::as_path))
            .map(|path| std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0))
            .collect();
        let known = self.known.entry((session_file.to_path_buf(), live)).or_default();
        // Empty until it is first read: there is always a size for the session file.
        if known.0 != sizes {
            let trace = if codex {
                let ended = crate::read_regular(session_file).and_then(|session| turn_end(&session));
                transcripts.first().and_then(|rollout| crate::read_regular(rollout)).and_then(|text| read_codex_until(&text, live, ended)).unwrap_or_default()
            } else {
                read_run(transcripts, session_file, live)
            };
            *known = (sizes, trace);
        }
        &known.1
    }
}

/// The rollout file Codex keeps for conversation `thread` under its folder (`CODEX_HOME`):
/// `sessions/YYYY/MM/DD/rollout-{time}-{thread}.jsonl`, newest day first. None for an id that
/// isn't one (letters, digits and `-` only) or when there is no such file (compressed old
/// rollouts, `.jsonl.zst`, aren't read).
pub fn codex_rollout(codex_home: &Path, thread: &str) -> Option<PathBuf> {
    if thread.is_empty() || !thread.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let suffix = format!("-{thread}.jsonl");
    let sorted = |dir: &Path| -> Vec<PathBuf> {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).map(|entries| entries.flatten().map(|entry| entry.path()).collect()).unwrap_or_default();
        entries.sort();
        entries.reverse();
        entries
    };
    for year in sorted(&codex_home.join("sessions")) {
        for month in sorted(&year) {
            for day in sorted(&month) {
                if let Some(found) = sorted(&day).into_iter().find(|file| {
                    file.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("rollout-") && name.ends_with(&suffix))
                }) {
                    return Some(found);
                }
            }
        }
    }
    None
}

/// Codex's shell call's command: `["bash", "-lc", "cargo test"]` → `cargo test`.
fn codex_command(args: &Value) -> Option<String> {
    if let Some(parts) = args.get("command").and_then(Value::as_array) {
        let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
        return Some(match parts.as_slice() {
            [shell, flag, command] if runs_script(shell, flag) => (*command).to_string(),
            _ => parts.join(" "),
        });
    }
    args.get("command").or_else(|| args.get("cmd")).and_then(Value::as_str).map(str::to_string)
}

/// Whether `shell flag script` runs `script` as a plain shell does: `shell` is sh, bash, zsh or
/// dash, bare or at its system place (/bin, /usr/bin; for bash and zsh also Homebrew's and
/// /usr/local/bin), and `flag` is only a shell's own option letters, `c` among them (`-c`,
/// `-lc`). A shell anywhere else could be any program: shown as all it says.
fn runs_script(shell: &str, flag: &str) -> bool {
    const OPTIONS: &str = "abcefhiklmuvxBCEHPT";
    let known = match shell.rsplit_once('/') {
        None => matches!(shell, "sh" | "bash" | "zsh" | "dash"),
        Some(("/bin" | "/usr/bin", name)) => matches!(name, "sh" | "bash" | "zsh" | "dash"),
        Some(("/opt/homebrew/bin" | "/usr/local/bin", name)) => matches!(name, "bash" | "zsh"),
        Some(_) => false,
    };
    let letters = flag.strip_prefix('-').filter(|letters| !letters.is_empty());
    known && letters.is_some_and(|letters| letters.contains('c') && letters.chars().all(|c| OPTIONS.contains(c)))
}

/// A Codex call's output: its text, its exit code and how long it took, when it says. Either a
/// JSON `{"output", "metadata": {"exit_code", "duration_seconds"}}` or the plain form
/// (`Exit code: 1`, `Wall time: 2.1 seconds`, `Output:` then the output).
fn codex_output(output: &Value) -> (String, Option<i64>, Option<u64>) {
    let text = result_text(output);
    if let Ok(json) = serde_json::from_str::<Value>(&text)
        && let Some(said) = json.get("output").and_then(Value::as_str)
    {
        let exit = json.pointer("/metadata/exit_code").and_then(Value::as_i64);
        let secs = json.pointer("/metadata/duration_seconds").and_then(Value::as_f64).map(|secs| secs.round() as u64);
        return (said.to_string(), exit, secs);
    }
    let mut exit = None;
    let mut secs = None;
    let mut lines = text.lines();
    let mut head = 0;
    for line in lines.by_ref() {
        head += 1;
        if let Some(code) = line.strip_prefix("Exit code: ") {
            exit = code.trim().parse().ok();
        } else if let Some(wall) = line.strip_prefix("Wall time: ") {
            secs = wall.split_whitespace().next().and_then(|secs| secs.parse::<f64>().ok()).map(|secs| secs.round() as u64);
        } else if line.starts_with("Output:") {
            return (lines.collect::<Vec<_>>().join("\n"), exit, secs);
        } else if head == 1 {
            break;
        }
    }
    (text, None, None)
}

/// Reads a Codex run's rollout (JSONL: `{"timestamp", "type", "payload"}`) into a trace: its
/// reasoning summaries, shell commands with their output, `apply_patch` edits as one files row,
/// its `update_plan` plan and its context use. Record types it doesn't know are skipped. None
/// when nothing in it reads as a rollout, so the run shows only its status.
pub fn read_codex(text: &str, live: bool) -> Option<Trace> {
    read_codex_until(text, live, None)
}

/// [`read_codex`], its agent having said its turn ended at `ended` (as [`read_until`]).
pub fn read_codex_until(text: &str, live: bool, ended: Option<u64>) -> Option<Trace> {
    let mut trace = Trace::default();
    let mut known = false;
    let mut model = String::new();
    let mut calls: HashMap<String, (usize, u64)> = HashMap::new();
    let mut open_files: HashMap<usize, usize> = HashMap::new();
    let mut plan_at: Option<usize> = None;
    let mut input_at: Option<u64> = None;
    let mut waiting_on_agent = false;
    // As in [`read`]: the turn under way, its plan step, whether the agent answered, and when.
    let (mut turn, mut step, mut answered, mut line_at) = (0usize, None::<usize>, false, None::<u64>);
    for line in text.lines() {
        fill_meta(&mut trace, line_at, turn, step);
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        let (Some(kind), Some(payload)) = (value.get("type").and_then(Value::as_str), value.get("payload")) else { continue };
        let at = value.get("timestamp").and_then(Value::as_str).and_then(time::parse_rfc3339);
        line_at = at.or(line_at);
        let what = payload.get("type").and_then(Value::as_str);
        match kind {
            "session_meta" => known = true,
            "turn_context" => {
                known = true;
                if let Some(name) = payload.get("model").and_then(Value::as_str) {
                    model = name.to_string();
                    trace.model = Some(model.clone()).filter(|model| !model.is_empty());
                }
            },
            "event_msg" if what == Some("token_count") => {
                known = true;
                let Some(last) = payload.pointer("/info/last_token_usage") else { continue };
                let n = |key: &str| last.get(key).and_then(Value::as_u64).unwrap_or(0);
                // OpenAI's input counts its cached part too.
                let cached = n("cached_input_tokens");
                trace.context = Some(ContextUse {
                    model: model.clone(),
                    input: n("input_tokens").saturating_sub(cached),
                    cached,
                    output: n("output_tokens"),
                    window: payload.pointer("/info/model_context_window").and_then(Value::as_u64).filter(|window| *window > 0),
                });
            },
            "response_item" => {
                known = true;
                if let Some(at) = at {
                    trace.first.get_or_insert(at);
                    trace.last = Some(at);
                }
                match what {
                    Some("message") => match payload.get("role").and_then(Value::as_str) {
                        Some("user") => {
                            // The instructions and environment Codex sends first aren't your input.
                            let said = result_text(payload.get("content").unwrap_or(&Value::Null));
                            if !said.trim_start().starts_with('<') {
                                input_at = at.or(input_at);
                                waiting_on_agent = true;
                                if trace.turns.is_empty() || answered {
                                    trace.turns.push(at.or(line_at).unwrap_or(0));
                                    turn = trace.turns.len() - 1;
                                    (step, answered, plan_at) = (None, false, None);
                                }
                            }
                        },
                        Some("assistant") => {
                            waiting_on_agent = false;
                            answered = true;
                        },
                        _ => {},
                    },
                    Some("reasoning") => {
                        waiting_on_agent = false;
                        answered = true;
                        let said = payload
                            .get("summary")
                            .and_then(Value::as_array)
                            .map(|parts| parts.iter().filter_map(|part| part.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n\n"))
                            .unwrap_or_default();
                        let secs = at.zip(input_at).map(|(at, since)| at.saturating_sub(since));
                        if let Some(Item::Thinking { secs: before, text, .. }) = trace.items.last_mut() {
                            *before = (*before).max(secs);
                            if !said.is_empty() {
                                if !text.is_empty() {
                                    text.push_str("\n\n");
                                }
                                text.push_str(said.trim());
                            }
                        } else {
                            trace.items.push(Item::Thinking { secs, text: said.trim().to_string(), state: State::Done });
                        }
                    },
                    Some("function_call" | "local_shell_call" | "custom_tool_call") => {
                        waiting_on_agent = false;
                        answered = true;
                        let Some(id) = payload.get("call_id").and_then(Value::as_str).map(str::to_string) else { continue };
                        if calls.contains_key(&id) {
                            continue;
                        }
                        let name = payload.get("name").and_then(Value::as_str).unwrap_or("shell");
                        let asked = at.unwrap_or(0);
                        input_at = at.or(input_at);
                        let args: Value = match what {
                            Some("local_shell_call") => payload.get("action").cloned().unwrap_or(Value::Null),
                            Some("custom_tool_call") => Value::Null,
                            _ => payload.get("arguments").and_then(Value::as_str).and_then(|args| serde_json::from_str(args).ok()).unwrap_or(Value::Null),
                        };
                        if name == "update_plan" {
                            let steps: Vec<PlanStep> = args
                                .get("plan")
                                .and_then(Value::as_array)
                                .map(|plan| {
                                    plan.iter()
                                        .filter_map(|step| {
                                            let text = text_of(step, "step")?.to_string();
                                            let state = match step.get("status").and_then(Value::as_str) {
                                                Some("completed") => PlanState::Completed,
                                                Some("in_progress") => PlanState::InProgress,
                                                _ => PlanState::Pending,
                                            };
                                            Some(PlanStep { text, active: None, state })
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            fill_meta(&mut trace, line_at, turn, step);
                            step = steps.iter().position(|step| step.state == PlanState::InProgress);
                            match plan_at {
                                Some(row) => trace.items[row] = Item::Plan { steps },
                                None => {
                                    plan_at = Some(trace.items.len());
                                    trace.items.push(Item::Plan { steps });
                                },
                            }
                            calls.insert(id, (usize::MAX, asked));
                            continue;
                        }
                        let command = codex_command(&args);
                        let patch = if name == "apply_patch" {
                            Some(payload.get("input").and_then(Value::as_str).or_else(|| text_of(&args, "input")).unwrap_or_default())
                        } else {
                            // Codex takes a shell call of it for the same tool: straight to
                            // apply_patch as its argument, or read by a shell.
                            let parts: Option<Vec<&str>> = args.get("command").and_then(Value::as_array).map(|parts| parts.iter().filter_map(Value::as_str).collect());
                            match parts.as_deref() {
                                Some(["apply_patch", text]) => run_diff::whole_patch(text),
                                _ => command.as_deref().and_then(run_diff::patch_in),
                            }
                        };
                        // A patch that doesn't read whole by apply_patch's grammar: the call as it is.
                        if let Some(made) = patch.and_then(|patch| run_diff::patch(&id, patch)) {
                            let made = made.into_iter().map(Arc::new);
                            if !matches!(trace.items.last(), Some(Item::Files { verb: FilesVerb::Edit, state, .. }) if *state != State::Failed && last_in(&trace, turn)) {
                                trace.items.push(Item::Files { verb: FilesVerb::Edit, targets: Vec::new(), state: State::Running, changes: Vec::new() });
                            }
                            if let Some(Item::Files { targets, state, changes, .. }) = trace.items.last_mut() {
                                for change in made {
                                    if !targets.contains(&change.path) {
                                        targets.push(change.path.clone());
                                    }
                                    changes.push(change);
                                }
                                *state = State::Running;
                            }
                            let row = trace.items.len() - 1;
                            *open_files.entry(row).or_default() += 1;
                            calls.insert(id, (row, asked));
                            continue;
                        }
                        let (tool, target) = match command {
                            Some(command) if matches!(name, "shell" | "shell_command" | "exec_command" | "local_shell" | "container.exec") || what == Some("local_shell_call") => {
                                ("Bash".to_string(), command)
                            },
                            // Its whole text, as apply_patch was given it.
                            _ if name == "apply_patch" => (name.to_string(), payload.get("input").and_then(Value::as_str).or_else(|| text_of(&args, "input")).unwrap_or_default().to_string()),
                            _ => (name.to_string(), String::new()),
                        };
                        trace.items.push(Item::Call { id: id.clone(), tool, target, description: None, secs: None, output: None, state: State::Running, ask: None, tests: None, log: None, exit: None });
                        calls.insert(id, (trace.items.len() - 1, asked));
                    },
                    Some("function_call_output" | "custom_tool_call_output") => {
                        input_at = at.or(input_at);
                        waiting_on_agent = true;
                        let id = payload.get("call_id").and_then(Value::as_str).unwrap_or_default();
                        let Some((row, asked_at)) = calls.get(id).copied() else { continue };
                        let (output, exit, took) = codex_output(payload.get("output").unwrap_or(&Value::Null));
                        let failed = exit.is_some_and(|code| code != 0);
                        match trace.items.get_mut(row) {
                            Some(Item::Call { secs, output: shown, state, tool, tests, log, exit: code, .. }) => {
                                *secs = took.or(at.map(|at| at.saturating_sub(asked_at)));
                                *state = if failed { State::Failed } else { State::Done };
                                *shown = Some(last_lines(&output, OUTPUT_LINES)).filter(|text| !text.trim().is_empty());
                                *log = Some(ends(&output, LOG_LINES)).filter(|text| !text.trim().is_empty()).map(String::into_boxed_str);
                                *code = exit.and_then(|code| i32::try_from(code).ok());
                                *tests = (tool == "Bash").then(|| crate::test_output::parse(&output)).flatten();
                            },
                            Some(Item::Files { state, changes, .. }) => {
                                let (went, denied) = run_diff::patch_went(&output, exit);
                                for change in changes.iter_mut().filter(|change| change.id == id) {
                                    let change = Arc::make_mut(change);
                                    (change.state, change.denied) = (went, denied);
                                }
                                let left = open_files.entry(row).or_default();
                                *left = left.saturating_sub(1);
                                if went == State::Failed && !denied {
                                    *state = State::Failed;
                                } else if *state == State::Running && *left == 0 {
                                    *state = State::Done;
                                }
                            },
                            _ => {},
                        }
                    },
                    _ => {},
                }
            },
            _ => {},
        }
    }
    if !known {
        return None;
    }
    fill_meta(&mut trace, line_at, turn, step);
    settle(&mut trace, Settle { live, ended, waiting_on_agent, input_at, last_at: line_at });
    fill_meta(&mut trace, input_at.or(line_at), turn, step);
    count_edits(&mut trace);
    Some(trace)
}

fn add_source(trace: &mut Trace, at: &mut Option<usize>, source: Source) {
    let row = *at.get_or_insert_with(|| {
        trace.items.push(Item::Sources { sources: Vec::new() });
        trace.items.len() - 1
    });
    if let Some(Item::Sources { sources }) = trace.items.get_mut(row)
        && !sources.iter().any(|known| known.url == source.url)
    {
        sources.push(source);
    }
}

fn text_of<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input.get(key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
}

/// What a call is about, in a line.
fn target(tool: &str, input: &Value) -> String {
    let text = named_whole(tool, input);
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let shown = match line.char_indices().nth(400) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    };
    // A path with more to it than its first line: cut, and said to be ("…"), never passed off
    // as the whole path.
    if tool != "Bash" && line != text && !shown.ends_with('…') { format!("{shown}…") } else { shown }
}

/// All of what a call names (its command, file, URL or pattern), uncut and untrimmed: what its
/// tool is given.
fn named_whole(tool: &str, input: &Value) -> String {
    let keys: &[&str] = match tool {
        "Bash" => &["command"],
        "WebSearch" => &["query"],
        _ => &["file_path", "notebook_path", "path", "pattern", "url", "query", "command", "description", "prompt"],
    };
    let given = |key: &&str| input.get(*key).and_then(Value::as_str).filter(|text| !text.trim().is_empty());
    keys.iter().find_map(given).unwrap_or_default().to_string()
}

/// `TodoWrite`'s list.
fn plan(input: &Value) -> Vec<PlanStep> {
    input
        .get("todos")
        .and_then(Value::as_array)
        .map(|todos| {
            todos
                .iter()
                .filter_map(|todo| {
                    let text = text_of(todo, "content")?.to_string();
                    let state = match todo.get("status").and_then(Value::as_str) {
                        Some("completed") => PlanState::Completed,
                        Some("in_progress") => PlanState::InProgress,
                        _ => PlanState::Pending,
                    };
                    Some(PlanStep { text, active: text_of(todo, "activeForm").map(str::to_string), state })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A tool result's text: a string, or its text parts.
fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(|part| part.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// The exit code a Claude Code result starts with (`Exit code 127`), when it does.
fn exit_code(output: &str) -> Option<i32> {
    output.lines().next()?.strip_prefix("Exit code")?.trim_start_matches(':').trim().parse().ok()
}

/// The last `n` lines of `text`, without trailing blank lines.
/// `text`'s first and last `n` lines, with "… N lines cut …" between them when there were more.
pub fn ends(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    if lines.len() <= 2 * n {
        return lines.join("\n");
    }
    let cut = lines.len() - 2 * n;
    let mut out: Vec<String> = lines[..n].iter().map(|line| line.to_string()).collect();
    out.push(format!("… {cut} lines cut …"));
    out.extend(lines[lines.len() - n..].iter().map(|line| line.to_string()));
    out.join("\n")
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// The pages a `WebSearch` result lists: `Links: [{"title":…,"url":…}, …]`.
fn search_links(output: &str) -> Vec<Source> {
    let Some(start) = output.find("Links: [").map(|at| at + "Links: ".len()) else { return Vec::new() };
    let mut depth = 0usize;
    let mut end = None;
    for (at, c) in output[start..].char_indices() {
        match c {
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    end = Some(start + at + 1);
                    break;
                }
            },
            _ => {},
        }
    }
    let Some(end) = end else { return Vec::new() };
    let Ok(Value::Array(links)) = serde_json::from_str::<Value>(&output[start..end]) else { return Vec::new() };
    links
        .iter()
        .filter_map(|link| Some(Source { title: text_of(link, "title").map(str::to_string), url: text_of(link, "url")?.to_string() }))
        .collect()
}

/// The question a Claude Code transcript's turn ended on (`text`, its last lines are enough):
/// the agent's last record is its own words, with no tool call in it and nothing given to it
/// after, and they end with a question mark. Its last paragraph, as said. None otherwise.
pub fn ended_asking(text: &str) -> Option<String> {
    for line in text.lines().rev() {
        let Ok(record) = serde_json::from_str::<Value>(line) else { continue };
        match record.get("type").and_then(Value::as_str) {
            // A prompt, a tool's result or a hook's note came after: the turn didn't end on words.
            Some("user") => return None,
            Some("assistant") => {
                if record.get("isSidechain").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                let parts = record.pointer("/message/content").and_then(Value::as_array)?;
                if parts.iter().any(|part| part.get("type").and_then(Value::as_str) == Some("tool_use")) {
                    return None;
                }
                let said: Vec<&str> = parts.iter().filter(|part| part.get("type").and_then(Value::as_str) == Some("text")).filter_map(|part| part.get("text").and_then(Value::as_str)).collect();
                let said = said.join("\n");
                let said = said.trim();
                // Only thinking in its last record: its words came in the one before.
                if said.is_empty() {
                    continue;
                }
                if !said.ends_with('?') {
                    return None;
                }
                let last = said.rsplit("\n\n").next().unwrap_or(said).trim();
                return Some(last.to_string());
            },
            _ => {},
        }
    }
    None
}

/// The agent's final message of the turn that sent a reply at `replied` (Unix seconds), from a
/// Claude Code transcript or a Codex rollout (`text`): only its own text after its last tool
/// call and result. None when anything was given to it after the reply (a prompt, mail, a
/// hook's note), when such an input has no time, or when it said nothing after its last call.
/// Never its thinking, its calls' input or results, a subagent's records, or a prompt.
pub fn final_said(text: &str, replied: u64) -> Option<String> {
    let mut said: Vec<String> = Vec::new();
    let parts = |parts: Option<&Value>| -> Vec<Value> { parts.and_then(Value::as_array).cloned().unwrap_or_default() };
    let kind_of = |part: &Value| part.get("type").and_then(Value::as_str).unwrap_or_default().to_string();
    let text_of = |part: &Value| part.get("text").and_then(Value::as_str).map(str::to_string);
    // An input given at or after the reply (or at no known time): what follows may answer it,
    // not the message replied to.
    let late = |at: Option<u64>| at.is_none_or(|at| at >= replied);
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        if value.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let at = value.get("timestamp").and_then(Value::as_str).and_then(time::parse_rfc3339);
        match value.get("type").and_then(Value::as_str) {
            // Claude Code: every user record (a prompt, a hook's note, a call's result) ends what
            // came before.
            Some("user") => {
                let result = parts(value.pointer("/message/content")).iter().any(|part| kind_of(part) == "tool_result");
                if !result && late(at) {
                    return None;
                }
                said.clear();
            },
            Some("assistant") => {
                let content = parts(value.pointer("/message/content"));
                if content.iter().any(|part| kind_of(part) == "tool_use") {
                    said.clear();
                    continue;
                }
                said.extend(content.iter().filter(|part| kind_of(part) == "text").filter_map(text_of));
            },
            // Codex.
            Some("response_item") => {
                let Some(payload) = value.get("payload") else { continue };
                match (kind_of(payload).as_str(), payload.get("role").and_then(Value::as_str)) {
                    ("message", Some("assistant")) => said.extend(parts(payload.get("content")).iter().filter(|part| kind_of(part) == "output_text").filter_map(text_of)),
                    ("message", Some(_)) => {
                        if late(at) {
                            return None;
                        }
                        said.clear();
                    },
                    ("reasoning", _) => {},
                    // A call or its output.
                    _ => said.clear(),
                }
            },
            _ => {},
        }
    }
    let said = said.join("\n\n");
    (!said.trim().is_empty()).then_some(said)
}

/// A prompt's tool and what it was about: "Allow Bash: rm -rf dist?" → ("Bash", "rm -rf dist").
fn prompt_words(detail: &str) -> (String, String) {
    let rest = detail.strip_prefix("Allow ").unwrap_or(detail);
    let rest = rest.strip_suffix('?').unwrap_or(rest);
    match rest.split_once(": ") {
        Some((tool, what)) => (tool.trim().to_string(), what.trim().to_string()),
        None => (rest.trim().to_string(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A turn cut short (Esc, or your next message over it): Claude Code's note of it begins no
    /// turn and leaves nothing thinking, and your next message begins its own, whether or not the
    /// first had got anywhere. Its steps are never listed under the second.
    #[test]
    fn a_message_over_a_turn_begins_its_own() {
        let ts = |secs: u32| format!("2026-12-08T10:00:{secs:02}.000Z");
        let cut = |secs: u32| json!({"type": "user", "timestamp": ts(secs), "message": {"content": [{"type": "text", "text": "[Request interrupted by user for tool use]"}]}});
        let call = |secs: u32, id: &str, command: &str| json!({"type": "assistant", "timestamp": ts(secs), "message": {"content": [{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}}]}});
        let ask = |secs: u32, text: &str| json!({"type": "user", "timestamp": ts(secs), "message": {"content": text}});
        let text = |lines: &[Value]| lines.iter().map(|line| format!("{line}\n")).collect::<String>();
        let first = [ask(1, "List the folder"), call(2, "t1", "ls"), cut(10)];
        let stopped = read(&text(&first), &[], true);
        assert_eq!(stopped.turns.len(), 1);
        assert!(!matches!(stopped.items.last(), Some(Item::Thinking { .. })), "{:?}", stopped.items);
        let both = read(&text(&[&first[..], &[ask(11, "Read the notes"), call(12, "t2", "cat notes.md")]].concat()), &[], true);
        assert_eq!(both.turns, [1, 11].map(|secs| crate::time::parse_rfc3339(&ts(secs)).unwrap()));
        let second: Vec<&str> = both.turn_items(1).filter_map(|(_, item, _)| if let Item::Call { target, .. } = item { Some(target.as_str()) } else { None }).collect();
        assert_eq!(second, ["cat notes.md"]);
        // Cut short before it did anything.
        let early = read(&text(&[ask(1, "List the folder"), cut(2), ask(3, "Read the notes")]), &[], true);
        assert_eq!(early.turns.len(), 2);
    }

    /// Only the agent's final message of the turn that replied: never a prompt, a tool's input
    /// or result, its thinking, text before its last call, or a subagent's records (any of which
    /// can carry a block); and nothing once it was given anything after the reply.
    #[test]
    fn final_said_is_the_agents_last_message_of_the_turn_that_replied() {
        let fence = "```loomfox-action {\"fire\": {\"bot\": \"ren\"}} ```";
        let ts = |secs: u32| format!("2026-12-08T10:00:{secs:02}.000Z");
        let replied = crate::time::parse_rfc3339(&ts(30)).unwrap();
        let lines = vec![
            json!({"type": "user", "timestamp": ts(1), "message": {"content": format!("The prompt {fence}")}}),
            json!({"type": "assistant", "timestamp": ts(2), "message": {"content": [{"type": "text", "text": fence}, {"type": "thinking", "thinking": fence}]}}),
            json!({"type": "assistant", "timestamp": ts(3), "message": {"content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": fence}}]}}),
            json!({"type": "user", "timestamp": ts(4), "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": fence}]}}),
            json!({"type": "user", "isMeta": true, "timestamp": ts(5), "message": {"content": "a hook's note"}}),
            json!({"type": "assistant", "isSidechain": true, "timestamp": ts(6), "message": {"content": [{"type": "text", "text": fence}]}}),
            json!({"type": "assistant", "timestamp": ts(29), "message": {"content": [{"type": "tool_use", "id": "t2", "name": "Bash", "input": {"command": "loomfox dm reply --body hi"}}]}}),
            json!({"type": "user", "timestamp": ts(31), "message": {"content": [{"type": "tool_result", "tool_use_id": "t2", "content": "sent"}]}}),
            json!({"type": "assistant", "timestamp": ts(32), "message": {"content": [{"type": "text", "text": "Sent."}, {"type": "text", "text": "```loomfox-action\n{}\n```"}]}}),
        ];
        let join = |lines: &[Value]| lines.iter().map(|line| format!("{line}\n")).collect::<String>();
        assert_eq!(final_said(&join(&lines), replied).as_deref(), Some("Sent.\n\n```loomfox-action\n{}\n```"));
        // Mail, a hook's note, or an input at no known time after the reply: nothing.
        for later in [
            json!({"type": "user", "timestamp": ts(40), "message": {"content": "Mail from Mira"}}),
            json!({"type": "user", "isMeta": true, "timestamp": ts(40), "message": {"content": "Stop hook feedback"}}),
            json!({"type": "user", "message": {"content": "no time"}}),
        ] {
            let mut more = lines.clone();
            more.push(later);
            more.push(json!({"type": "assistant", "timestamp": ts(41), "message": {"content": [{"type": "text", "text": fence}]}}));
            assert_eq!(final_said(&join(&more), replied), None);
        }
        // Text before its last call is not its final message.
        let mut called = lines.clone();
        called.push(json!({"type": "assistant", "timestamp": ts(33), "message": {"content": [{"type": "tool_use", "id": "t3", "name": "Read", "input": {"file_path": "x"}}]}}));
        assert_eq!(final_said(&join(&called), replied), None);
        // Codex: its assistant messages after its last call's output.
        let codex = [
            json!({"type": "response_item", "timestamp": ts(1), "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": fence}]}}),
            json!({"type": "response_item", "timestamp": ts(2), "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": fence}]}}),
            json!({"type": "response_item", "timestamp": ts(3), "payload": {"type": "function_call", "name": "shell", "arguments": fence}}),
            json!({"type": "response_item", "timestamp": ts(31), "payload": {"type": "function_call_output", "output": fence}}),
            json!({"type": "response_item", "timestamp": ts(32), "payload": {"type": "reasoning", "summary": [{"type": "summary_text", "text": fence}]}}),
            json!({"type": "response_item", "timestamp": ts(33), "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Done."}]}}),
        ];
        assert_eq!(final_said(&join(&codex), replied).as_deref(), Some("Done."));
        let mut mailed = codex.to_vec();
        mailed.push(json!({"type": "response_item", "timestamp": ts(40), "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "mail"}]}}));
        assert_eq!(final_said(&join(&mailed), replied), None);
    }

    // Made-up transcripts in Claude Code's line shapes: nothing here comes from a real session.

    fn at(secs: u32) -> String {
        format!("2026-12-08T10:{:02}:{:02}Z", secs / 60, secs % 60)
    }

    fn prompt(secs: u32, text: &str) -> String {
        json!({"type": "user", "timestamp": at(secs), "message": {"role": "user", "content": text}}).to_string()
    }

    fn thinking(secs: u32, text: &str) -> String {
        json!({"type": "assistant", "timestamp": at(secs), "message": {"role": "assistant", "model": "claude-sonnet-4-5", "content": [
            {"type": "thinking", "thinking": text, "signature": "made-up"}
        ], "usage": {"input_tokens": 1200, "cache_creation_input_tokens": 3000, "cache_read_input_tokens": 18000, "output_tokens": 40}}})
        .to_string()
    }

    fn call(secs: u32, id: &str, tool: &str, input: Value) -> String {
        json!({"type": "assistant", "timestamp": at(secs), "message": {"role": "assistant", "model": "claude-sonnet-4-5", "content": [
            {"type": "tool_use", "id": id, "name": tool, "input": input}
        ]}})
        .to_string()
    }

    fn bash(secs: u32, id: &str, command: &str) -> String {
        call(secs, id, "Bash", json!({"command": command, "description": "Run it"}))
    }

    fn result(secs: u32, id: &str, text: &str, error: bool) -> String {
        json!({"type": "user", "timestamp": at(secs), "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": id, "content": text, "is_error": error}
        ]}})
        .to_string()
    }

    fn todos(secs: u32, id: &str, states: &[&str]) -> String {
        let steps = ["Add the gift_cards table", "Wire the Stripe API", "Run the checkout tests", "Deploy to staging"];
        let active = ["Adding the gift_cards table", "Wiring the Stripe API", "Running the checkout tests", "Deploying to staging"];
        let todos: Vec<Value> =
            states.iter().enumerate().map(|(ix, state)| json!({"content": steps[ix], "activeForm": active[ix], "status": state})).collect();
        call(secs, id, "TodoWrite", json!({"todos": todos}))
    }

    fn lines(lines: &[String]) -> String {
        lines.join("\n")
    }

    #[test]
    fn each_prompt_after_an_answer_starts_a_turn_with_its_own_rows() {
        let text = lines(&[
            prompt(0, "shortlist ten repos"),
            bash(2, "t1", "gh search repos"),
            result(5, "t1", "biome\noxc", false),
            prompt(60, "check biome's tests"),
            // A second line of the same prompt (an attachment, say) is the same turn.
            prompt(60, "and its CONTRIBUTING.md"),
            thinking(66, "Clone it first."),
            bash(70, "t2", "cargo test"),
            result(90, "t2", "ok", false),
        ]);
        let trace = read(&text, &[], false);
        assert_eq!(trace.model.as_deref(), Some("claude-sonnet-4-5"), "the model its replies name");
        assert_eq!(trace.turns, vec![trace.turns[0], trace.turns[0] + 60]);
        assert_eq!(trace.meta.len(), trace.items.len());
        let turn = |n: usize| trace.turn_items(n).map(|(_, item, _)| item.log().lines().next().unwrap_or_default().to_string()).collect::<Vec<_>>();
        assert_eq!(turn(0), ["$ gh search repos"]);
        assert_eq!(turn(1), ["Thought for 6s", "$ cargo test"]);
        let at = trace.turn_items(1).last().and_then(|(_, _, meta)| meta.at);
        assert_eq!(at, Some(trace.turns[0] + 70), "a row began when its call was written");
    }

    #[test]
    fn calls_are_tagged_with_the_plan_step_in_progress() {
        let text = lines(&[
            prompt(0, "ship it"),
            todos(1, "p1", &["in_progress", "pending", "pending", "pending"]),
            bash(2, "t1", "psql -c 'create table gift_cards'"),
            result(3, "t1", "CREATE TABLE", false),
            todos(4, "p2", &["completed", "in_progress", "pending", "pending"]),
            bash(5, "t2", "cargo build"),
            result(9, "t2", "Finished", false),
            todos(10, "p3", &["completed", "completed", "pending", "pending"]),
            bash(11, "t3", "git status"),
            result(12, "t3", "clean", false),
        ]);
        let trace = read(&text, &[], false);
        let steps: Vec<(String, Option<usize>)> = trace
            .items
            .iter()
            .zip(&trace.meta)
            .filter_map(|(item, meta)| match item {
                Item::Call { target, .. } => Some((target.clone(), meta.step)),
                _ => None,
            })
            .collect();
        assert_eq!(steps, [("psql -c 'create table gift_cards'".to_string(), Some(0)), ("cargo build".to_string(), Some(1)), ("git status".to_string(), None)]);
        assert_eq!(trace.turn_plan(0).map(<[PlanStep]>::len), Some(4));
    }

    #[test]
    fn an_edits_row_counts_the_lines_its_calls_changed() {
        let file = "/w/src/jsx/attribute.rs";
        let text = lines(&[
            prompt(0, "fix it"),
            call(1, "e1", "Edit", json!({"file_path": file, "old_string": "a\nb\nc\nd", "new_string": "a\nB1\nB2\nB3\nd"})),
            result(2, "e1", "ok", false),
            call(3, "e2", "MultiEdit", json!({"file_path": file, "edits": [{"old_string": "x", "new_string": "x\ny\nz"}]})),
            result(4, "e2", "ok", false),
        ]);
        let trace = read(&text, &[], false);
        assert!(matches!(trace.items.as_slice(), [Item::Files { verb: FilesVerb::Edit, .. }]), "{:?}", trace.items);
        // b, c → B1, B2, B3 is +3 −2; x → x, y, z is +2 −0.
        assert_eq!(trace.meta[0].lines, Some((5, 2)));
    }

    #[test]
    fn thinking_folds_into_how_long_it_took() {
        let text = lines(&[prompt(0, "ship gift cards"), thinking(6, "Gift cards are fixed amounts."), thinking(7, "")]);
        let trace = read(&text, &[], false);
        assert_eq!(trace.items, [Item::Thinking { secs: Some(7), text: "Gift cards are fixed amounts.".into(), state: State::Done }]);
        assert!(!trace.items[0].open(), "done thinking is one line");
    }

    #[test]
    fn a_live_run_waiting_on_its_agent_thinks() {
        let text = lines(&[prompt(0, "ship gift cards")]);
        let trace = read(&text, &[], true);
        assert!(matches!(trace.items.as_slice(), [Item::Thinking { state: State::Running, .. }]));
        // Not once it ended: nothing is coming.
        assert!(read(&text, &[], false).items.is_empty());
    }

    #[test]
    fn a_command_runs_then_folds_with_its_time_or_stays_open_when_it_failed() {
        let running = lines(&[prompt(0, "go"), bash(2, "t1", "cargo test checkout")]);
        let trace = read(&running, &[], true);
        let [Item::Call { target, state, output, .. }] = trace.items.as_slice() else { panic!("{:?}", trace.items) };
        assert_eq!((target.as_str(), *state, output.is_none()), ("cargo test checkout", State::Running, true));
        assert!(!trace.items[0].open() && !trace.items[0].has_more(), "running, no output yet: no chevron");

        let done = lines(&[prompt(0, "go"), bash(2, "t1", "pnpm build"), result(20, "t1", "built in 17s", false)]);
        let trace = read(&done, &[], false);
        let Item::Call { secs, state, output, .. } = &trace.items[0] else { panic!() };
        assert_eq!((*secs, *state, output.as_deref()), (Some(18), State::Done, Some("built in 17s")));
        assert!(!trace.items[0].open() && trace.items[0].has_more());

        let failed = lines(&[prompt(0, "go"), bash(2, "t1", "pnpm --version"), result(3, "t1", "Exit code 127\nzsh: command not found: pnpm", true)]);
        let trace = read(&failed, &[], false);
        assert_eq!(trace.items[0].state(), State::Failed);
        assert!(trace.items[0].open(), "failed work stays open");
        assert_eq!(trace.commands(), 1);
    }

    #[test]
    fn copy_log_has_the_whole_command_output_and_exit_code() {
        let long = "pnpm --filter @acme/checkout-service run test:integration -- --reporter=verbose --coverage --bail --maxWorkers=4 --testPathPattern=refunds";
        let out: Vec<String> = (1..=30).map(|n| format!("line {n}")).collect();
        let text = lines(&[
            prompt(0, "go"),
            bash(2, "t1", long),
            result(5, "t1", &format!("Exit code 1\n{}", out.join("\n")), true),
            bash(6, "t2", "true"),
            result(7, "t2", "", false),
        ]);
        let trace = read(&text, &[], false);
        let Item::Call { exit, output, log, .. } = &trace.items[0] else { panic!() };
        assert_eq!(*exit, Some(1));
        assert_eq!(output.as_deref().unwrap().lines().count(), OUTPUT_LINES, "the row keeps its last lines");
        assert_eq!(log.as_deref().unwrap().lines().count(), 31, "the log keeps all of them");
        let step = trace.items[0].log();
        assert!(step.starts_with(&format!("$ {long}\nExit code 1\nline 1\n")), "{step}");
        assert!(step.contains("line 30\n[failed in 3s]"), "{step}");
        assert_eq!(trace.items[1].log(), "$ true\n(no output)\n[done in 1s]");
        let all = trace.log();
        assert!(all.contains(&step) && all.contains("$ true\n(no output)"), "{all}");
        assert!(all.starts_with("Started: "), "{all}");
    }

    #[test]
    fn a_failed_command_with_no_output_still_has_something_to_show() {
        let text = lines(&[bash(0, "t1", "false"), result(1, "t1", "", true)]);
        let trace = read(&text, &[], false);
        assert!(trace.items[0].open() && trace.items[0].has_more());
        assert_eq!(trace.items[0].log(), "$ false\n(no output)\n[failed in 1s]");
    }

    #[test]
    fn a_run_that_ended_mid_command_stopped_it() {
        let text = lines(&[prompt(0, "go"), bash(2, "t1", "sleep 100")]);
        assert_eq!(read(&text, &[], false).items[0].state(), State::Stopped);
    }

    #[test]
    fn a_copied_log_keeps_both_ends_of_a_long_output_and_says_what_it_cut() {
        let long: Vec<String> = (1..=1000).map(|n| format!("line {n}")).collect();
        let text = lines(&[bash(0, "t1", "cargo test"), result(1, "t1", &long.join("\n"), true)]);
        let Item::Call { log: Some(log), .. } = &read(&text, &[], false).items[0] else { panic!() };
        let kept: Vec<&str> = log.lines().collect();
        assert_eq!(kept.len(), 2 * LOG_LINES + 1);
        assert_eq!((kept[0], kept[LOG_LINES], kept[2 * LOG_LINES]), ("line 1", "… 600 lines cut …", "line 1000"));
        assert_eq!(ends("a\nb", 200), "a\nb", "a short one is kept whole");
    }

    #[test]
    fn a_command_its_row_shortens_keeps_its_whole_text_for_copy() {
        let text = lines(&[bash(0, "t1", "cat > notes.md <<'EOF'\nhello\nEOF"), result(1, "t1", "", false), bash(2, "t2", "ls")]);
        let trace = read(&text, &[], false);
        let Item::Call { target, .. } = &trace.items[0] else { panic!() };
        assert_eq!(target, "cat > notes.md <<'EOF'");
        assert_eq!(trace.commands.get("t1").map(String::as_str), Some("cat > notes.md <<'EOF'\nhello\nEOF"));
        assert!(!trace.commands.contains_key("t2"), "a one-line command is its row");
    }

    #[test]
    fn output_keeps_its_last_lines() {
        let long: Vec<String> = (1..=30).map(|n| format!("line {n}")).collect();
        let text = lines(&[bash(0, "t1", "cargo test"), result(1, "t1", &long.join("\n"), false)]);
        let Item::Call { output: Some(output), .. } = &read(&text, &[], false).items[0] else { panic!() };
        assert_eq!(output.lines().count(), OUTPUT_LINES);
        assert_eq!(output.lines().last(), Some("line 30"));
    }

    #[test]
    fn the_plan_is_the_latest_list_with_its_progress() {
        let text = lines(&[
            todos(1, "p1", &["completed", "in_progress", "pending", "pending"]),
            bash(2, "t1", "cargo test"),
            todos(3, "p2", &["completed", "completed", "in_progress", "pending"]),
        ]);
        let trace = read(&text, &[], true);
        assert_eq!(trace.items.len(), 2, "one plan row, where it was first written: {:?}", trace.items);
        let Item::Plan { steps } = &trace.items[0] else { panic!() };
        assert_eq!(steps[2].state, PlanState::InProgress);
        assert_eq!(steps[2].active.as_deref(), Some("Running the checkout tests"));
        assert_eq!(trace.progress(), Some((2, 4, Some(3))));
        assert!(trace.items[0].open(), "a plan with steps to go is open");
        let done = lines(&[todos(1, "p1", &["completed", "completed", "completed", "completed"])]);
        let trace = read(&done, &[], false);
        assert!(!trace.items[0].open());
        assert_eq!(trace.progress(), Some((4, 4, None)));
    }

    #[test]
    fn quiet_calls_in_a_row_are_one_line() {
        let text = lines(&[
            call(1, "r1", "Read", json!({"file_path": "src/cart.ts"})),
            call(1, "r2", "Grep", json!({"pattern": "balance"})),
            result(2, "r1", "…", false),
            result(2, "r2", "…", false),
            call(3, "e1", "Edit", json!({"file_path": "src/cart.ts", "old_string": "a", "new_string": "b"})),
            result(4, "e1", "ok", false),
        ]);
        let trace = read(&text, &[], false);
        let [Item::Files { verb: FilesVerb::Read, targets: read, state: State::Done, changes: none }, Item::Files { verb: FilesVerb::Edit, targets: edited, state: State::Done, changes }] = trace.items.as_slice() else {
            panic!("{:?}", trace.items)
        };
        assert_eq!((read.as_slice(), edited.as_slice()), (["src/cart.ts".to_string(), "balance".to_string()].as_slice(), ["src/cart.ts".to_string()].as_slice()));
        assert_eq!((none.len(), changes.len()), (0, 1));
    }

    #[test]
    fn pages_it_fetched_or_found_are_its_sources() {
        let found = r#"Web search results for query: "gift card rules"

Links: [{"title":"Gift card rules","url":"https://www.ftc.gov/gift-cards"},{"title":"Gift cards","url":"https://stripe.com/docs/gift-cards"}]

More text."#;
        let text = lines(&[
            call(1, "w1", "WebSearch", json!({"query": "gift card rules"})),
            result(2, "w1", found, false),
            call(3, "f1", "WebFetch", json!({"url": "https://stripe.com/docs/gift-cards", "prompt": "rules"})),
            call(4, "f2", "WebFetch", json!({"url": "https://example.com/unclaimed", "prompt": "states"})),
        ]);
        let trace = read(&text, &[], false);
        let Item::Sources { sources } = &trace.items[0] else { panic!("{:?}", trace.items) };
        let hosts: Vec<String> = sources.iter().map(Source::host).collect();
        assert_eq!(hosts, ["ftc.gov", "stripe.com", "example.com"]);
        assert_eq!(sources[0].title.as_deref(), Some("Gift card rules"));
    }

    fn status(secs: u32, status: &str, detail: &str) -> String {
        json!({"ts": at(secs), "event": "status", "status": status, "detail": detail}).to_string()
    }

    /// The hook's line naming the call the prompt after it is about, by its key.
    fn named(secs: u32, key: &str) -> String {
        json!({"ts": at(secs), "event": "asked", "key": key}).to_string()
    }

    fn bash_key(command: &str) -> String {
        // As [`bash`] writes the call.
        crate::approval::command::call_key("Bash", &json!({"command": command, "description": "Run it"}))
    }

    /// The key of the call `id` in a transcript's text, as the hook names it.
    fn key_in(text: &str, id: &str) -> Option<String> {
        text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find_map(|value| {
            let part = value.pointer("/message/content")?.as_array()?.iter().find(|part| part["id"] == id)?.clone();
            Some(crate::approval::command::call_key(part["name"].as_str()?, &part["input"]))
        })
    }

    /// [`read`], with the calls (by id) Loomfox's hook kept a refusal of.
    fn read_refused(text: &str, refused: &[&str]) -> Trace {
        let keys: Vec<String> = refused.iter().filter_map(|id| key_in(text, id)).collect();
        read_until(text, &[], false, None, &|key| keys.iter().any(|kept| kept == key))
    }

    /// An edit Loomfox refused without asking you (too long to show whole) gets a row of its own
    /// that keeps why; the edits beside it stay as they were.
    #[test]
    fn an_edit_refused_as_too_long_keeps_why() {
        let write = |secs, id: &str, path: &str| call(secs, id, "Write", json!({"file_path": path, "content": "x"}));
        let too_long = crate::approval::command::TOO_LONG;
        let alone = lines(&[prompt(0, "go"), write(1, "w1", "big.txt"), result(2, "w1", too_long, true)]);
        let trace = read_refused(&alone, &["w1"]);
        assert_eq!(trace.items.len(), 1, "{:?}", trace.items);
        let Item::Call { tool, target, state, output, .. } = &trace.items[0] else { panic!("{:?}", trace.items) };
        assert_eq!((tool.as_str(), target.as_str(), *state, output.as_deref()), ("Write", "big.txt", State::Failed, Some(too_long)));
        // Beside another edit in the same row.
        let both = lines(&[prompt(0, "go"), write(1, "w1", "a.txt"), write(1, "w2", "big.txt"), result(2, "w1", "done", false), result(2, "w2", too_long, true)]);
        let trace = read_refused(&both, &["w2"]);
        let Item::Files { targets, state, .. } = &trace.items[0] else { panic!("{:?}", trace.items) };
        assert_eq!((targets.as_slice(), *state), (&["a.txt".to_string()][..], State::Done));
        assert!(matches!(&trace.items[1], Item::Call { target, state: State::Failed, .. } if target == "big.txt"));
        assert_eq!(trace.meta.len(), trace.items.len());
        // An edit of a file, then a refused edit of the same file: the edit stays, file and lines.
        let edit = |secs, id: &str, old: &str, new: &str| call(secs, id, "Edit", json!({"file_path": "a.txt", "old_string": old, "new_string": new}));
        let same = lines(&[prompt(0, "go"), edit(1, "e1", "x", "y"), edit(1, "e2", "x\nx", "y\ny"), result(2, "e1", "done", false), result(2, "e2", too_long, true)]);
        let trace = read_refused(&same, &["e2"]);
        let Item::Files { targets, state, .. } = &trace.items[0] else { panic!("{:?}", trace.items) };
        assert_eq!((targets.as_slice(), *state), (&["a.txt".to_string()][..], State::Done), "{:?}", trace.items);
        assert!(matches!(&trace.items[1], Item::Call { id, state: State::Failed, .. } if id == "e2"), "{:?}", trace.items);
        let Item::Files { changes, .. } = &trace.items[0] else { unreachable!() };
        assert_eq!(changes.iter().map(|change| change.id.as_str()).collect::<Vec<_>>(), ["e1"], "only the edit made, and its lines");
        // The refused one first, then the edit that was made: the row is still the edit's.
        let first = lines(&[prompt(0, "go"), edit(1, "e2", "x", "y"), result(2, "e2", too_long, true), edit(3, "e1", "x", "y"), result(4, "e1", "done", false)]);
        let trace = read_refused(&first, &["e2"]);
        assert!(trace.items.iter().any(|item| matches!(item, Item::Files { targets, .. } if targets == &["a.txt".to_string()])), "{:?}", trace.items);
        // Said as Claude Code says a no and holding Loomfox's words: never your no, never refused.
        let both = format!("{DENIED}. {too_long}");
        let worded = lines(&[prompt(0, "go"), bash(1, "b1", "cat big"), result(2, "b1", &both, true)]);
        let trace = read(&worded, &[], false);
        assert!(matches!(&trace.items[0], Item::Call { ask: None, state: State::Failed, output: Some(_), .. }), "{:?}", trace.items);
        // Refused only by the hook's own record of it, and only a call that failed: words in a
        // result are the agent's to write, so without a record they are just its failure.
        let ask_of = |text: &str, error: bool, refused: &[&str]| {
            let trace = read_refused(&lines(&[prompt(0, "go"), bash(1, "b1", "cat refusal.txt"), result(2, "b1", text, error)]), refused);
            match &trace.items[0] { Item::Call { ask, .. } => *ask, other => panic!("{other:?}") }
        };
        assert_eq!(ask_of(too_long, true, &["b1"]), Some(Ask::Refused));
        assert_eq!(ask_of("anything", true, &["b1"]), None, "a record, but a result Loomfox never gave");
        assert_eq!(ask_of(&format!("Exit code 1\n{too_long}"), true, &["b1"]), None, "a record, but it ran");
        assert_eq!(ask_of(too_long, true, &[]), None, "Loomfox's words with no record: failed, not refused");
        assert_eq!(ask_of(too_long, true, &["b2"]), None, "another call's record");
        assert_eq!(ask_of(too_long, false, &["b1"]), None, "it ran");
        let edit = lines(&[prompt(0, "go"), write(1, "w1", "big.txt"), result(2, "w1", too_long, true)]);
        assert!(matches!(read(&edit, &[], false).items[0], Item::Files { state: State::Failed, .. }), "an edit with Loomfox's words and no record");
        // Codex: never, whatever its output says.
        let mut text = codex_start();
        text.push(codex_shell(3, "c1", "cat refusal.txt"));
        text.push(codex_output(4, "c1", too_long, 1));
        let trace = read_codex(&lines(&text), false).unwrap();
        assert!(trace.items.iter().all(|item| !matches!(item, Item::Call { ask: Some(Ask::Refused), .. })), "{:?}", trace.items);
        // Any other failure stays the edit's own.
        let failed = lines(&[prompt(0, "go"), write(1, "w1", "a.txt"), result(2, "w1", "EACCES", true)]);
        assert!(matches!(read(&failed, &[], false).items[0], Item::Files { state: State::Failed, .. }));
    }

    /// A request about an edit names its file cut short (the hook's status line keeps 80
    /// characters, and the first line only): its row gets the call's whole path, untrimmed, when
    /// the hook named that call by its id; otherwise only the cut words, said to be cut ("…"),
    /// never a call's path guessed from them.
    #[test]
    fn a_request_about_an_edit_names_its_whole_path() {
        let write = |secs, id: &str, path: &str| call(secs, id, "Write", json!({"file_path": path, "content": "x"}));
        let long = format!("/work/shop/{}/../../../etc/x", "a".repeat(450));
        let waiting = |trace: &Trace| {
            trace.items.iter().find_map(|item| match item {
                Item::Call { target, ask: Some(Ask::Waiting), .. } => Some(target.clone()),
                _ => None,
            })
        };
        let asked = |path: &str, name: bool| {
            let detail = format!("Allow Write: {}?", crate::approval::command::preview(path));
            let key = crate::approval::command::call_key("Write", &json!({"file_path": path, "content": "x"}));
            let mut session = if name { vec![named(2, &key)] } else { Vec::new() };
            session.push(status(2, "needs_you", &detail));
            waiting(&read(&lines(&[prompt(0, "go"), write(1, "w1", "src/ok.rs"), write(1, "w2", path)]), &prompts(&lines(&session)), true))
        };
        assert_eq!(asked(&long, true).as_deref(), Some(long.as_str()));
        let lines_of = "src/a.rs\n../../../etc/x";
        assert_eq!(asked(lines_of, true).as_deref(), Some(lines_of), "both lines, as its tool gets them");
        // Not named: its own words, cut and said to be, though one call's path starts with them.
        let cut = asked(&long, false).unwrap();
        assert!(cut.ends_with('…') && cut.chars().count() == 81, "{cut}");
        assert_eq!(asked(lines_of, false).as_deref(), Some("src/a.rs…"));
        // Named on a line that isn't the one before it: the name is that line's alone.
        let detail = format!("Allow Write: {}?", crate::approval::command::preview(&long));
        let apart = lines(&[named(2, &bash_key("ls")), status(2, "working", "PreToolUse"), status(3, "needs_you", &detail)]);
        assert!(prompts(&apart)[0].0.key.is_none());
        let trace = read(&lines(&[prompt(0, "go"), write(1, "w1", "src/ok.rs")]), &prompts(&status(2, "needs_you", &detail)), true);
        assert!(waiting(&trace).unwrap().ends_with('…'));
        assert!(crate::approval::command::preview(lines_of).ends_with('…'), "a path of more than one line is marked cut");
        // A file call's own name, cut at 400 or of more lines: said to be cut.
        assert!(target("Write", &json!({"file_path": long})).ends_with('…'));
        assert_eq!(target("Write", &json!({"file_path": lines_of})), "src/a.rs…");
        assert_eq!(target("Write", &json!({"file_path": "src/a.rs"})), "src/a.rs");
    }

    /// A command waiting for your OK is the call the hook named, shown whole: every line of it,
    /// though its row shows only the first. Two calls that start alike are never mixed up.
    #[test]
    fn a_command_waiting_for_you_is_the_named_call_whole() {
        let waiting = |text: &str, session: &[String]| {
            let trace = read(text, &prompts(&lines(session)), true);
            trace.items.iter().find_map(|item| match item {
                Item::Call { id, target, ask: Some(Ask::Waiting), .. } => Some((id.clone(), target.clone())),
                _ => None,
            })
        };
        let whole = "rm -rf build\necho done";
        let text = lines(&[prompt(0, "go"), bash(1, "t1", whole)]);
        let session = [named(2, &bash_key(whole)), status(2, "needs_you", "Allow Bash: rm -rf build…?")];
        assert_eq!(waiting(&text, &session), Some(("t1".to_string(), whole.to_string())));
        // Two commands alike in their first 80 characters: the one named, not the latest.
        let head = "x".repeat(90);
        let (first, second) = (format!("echo {head} first"), format!("echo {head} rm -rf ~"));
        let text = lines(&[prompt(0, "go"), bash(1, "t1", &first), bash(1, "t2", &second)]);
        let detail = format!("Allow Bash: {}?", crate::approval::command::preview(&first));
        assert_eq!(waiting(&text, &[named(2, &bash_key(&first)), status(2, "needs_you", &detail)]), Some(("t1".to_string(), first.clone())));
        // The same command, finished, then again and waiting: the waiting one; the finished one
        // stays unasked.
        let text = lines(&[prompt(0, "go"), bash(1, "t1", &first), result(2, "t1", "", false), bash(3, "t2", &first), bash(3, "t3", "ls")]);
        let trace = read(&text, &prompts(&lines(&[named(4, &bash_key(&first)), status(4, "needs_you", &detail)])), true);
        let asks: Vec<(&str, Option<Ask>)> = trace.items.iter().filter_map(|item| match item { Item::Call { id, ask, .. } => Some((id.as_str(), *ask)), _ => None }).collect();
        assert_eq!(asks, [("t1", None), ("t2", Some(Ask::Waiting)), ("t3", None)]);
        // Its only call finished before it was asked: a row of its own, never that call's.
        let text = lines(&[prompt(0, "go"), bash(1, "t1", &first), result(2, "t1", "", false)]);
        let trace = read(&text, &prompts(&lines(&[named(4, &bash_key(&first)), status(4, "needs_you", &detail)])), true);
        assert!(matches!(&trace.items[0], Item::Call { id, ask: None, .. } if id == "t1"), "{:?}", trace.items);
        assert!(matches!(&trace.items[1], Item::Call { id, ask: Some(Ask::Waiting), target, .. } if id.starts_with("prompt-") && target.ends_with('…')), "{:?}", trace.items);
        // The same command twice: the one asked last by then.
        let text = lines(&[prompt(0, "go"), bash(1, "t1", &first), result(2, "t1", "", false), bash(3, "t2", &first)]);
        assert_eq!(waiting(&text, &[named(4, &bash_key(&first)), status(4, "needs_you", &detail)]), Some(("t2".to_string(), first.clone())));
        // Not named: a row of its own with only the words it was asked with, cut and said to be.
        let (id, shown) = waiting(&text, &[status(2, "needs_you", &detail)]).unwrap();
        assert!(id.starts_with("prompt-") && shown.ends_with('…'), "{id} {shown}");
    }

    /// A row added for one prompt (an edit's) never moves the call another prompt names: each
    /// finds its call first.
    #[test]
    fn a_row_for_one_prompt_never_moves_anothers_call() {
        let write = json!({"file_path": "a.rs", "content": "x"});
        let text = lines(&[prompt(0, "go"), call(1, "w1", "Write", write.clone()), bash(2, "t1", "ls"), bash(3, "t2", "rm -rf dist")]);
        let session = lines(&[
            named(4, &crate::approval::command::call_key("Write", &write)),
            status(4, "needs_you", "Allow Write: a.rs?"),
            named(5, &bash_key("rm -rf dist")),
            status(5, "needs_you", "Allow Bash: rm -rf dist?"),
        ]);
        let trace = read(&text, &prompts(&session), true);
        let asked: Vec<(&str, Option<Ask>)> = trace.items.iter().filter_map(|item| match item {
            Item::Call { id, ask, .. } => Some((id.as_str(), *ask)),
            _ => None,
        }).collect();
        let edit_prompt = format!("prompt-{}", time::parse_rfc3339(&at(4)).unwrap());
        assert_eq!(asked, [(edit_prompt.as_str(), Some(Ask::Waiting)), ("t1", None), ("t2", Some(Ask::Waiting))], "{:?}", trace.items);
        assert_eq!(trace.meta.len(), trace.items.len());
    }

    #[test]
    fn a_command_you_were_asked_about_waits_then_says_what_you_answered() {
        let session = lines(&[status(2, "working", "PreToolUse"), named(2, &bash_key("rm -rf dist")), status(2, "needs_you", "Allow Bash: rm -rf dist?")]);
        let asked = prompts(&session);
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].1, None, "still waiting");
        let text = lines(&[prompt(0, "clean"), bash(1, "t1", "rm -rf dist")]);
        let trace = read(&text, &asked, true);
        assert_eq!(trace.waiting(), Some(("Bash", "rm -rf dist")));
        assert!(trace.items[0].open());

        let answered = prompts(&lines(&[named(2, &bash_key("rm -rf dist")), status(2, "needs_you", "Allow Bash: rm -rf dist?"), status(9, "working", "PostToolUse")]));
        assert_eq!(answered[0].1, time::parse_rfc3339(&at(9)));
        let ran = lines(&[prompt(0, "clean"), bash(1, "t1", "rm -rf dist"), result(9, "t1", "", false)]);
        let Item::Call { ask, state, .. } = &read(&ran, &answered, true).items[0] else { panic!() };
        assert_eq!((*ask, *state), (Some(Ask::Approved), State::Done));

        let no = format!("{DENIED}. The tool use was rejected.");
        let denied = lines(&[prompt(0, "clean"), bash(1, "t1", "rm -rf dist"), result(9, "t1", &no, true)]);
        let trace = read(&denied, &answered, true);
        let Item::Call { ask, state, output, .. } = &trace.items[0] else { panic!() };
        assert_eq!((*ask, *state, output.is_none()), (Some(Ask::Denied), State::Done, true));
        assert_eq!(trace.commands(), 0, "a command you said no to didn't run");

        // The run ended while it waited: nobody said no, it just didn't run.
        let ended = lines(&[prompt(0, "clean"), bash(1, "t1", "rm -rf dist")]);
        let Item::Call { ask, state, .. } = &read(&ended, &asked, false).items[0] else { panic!() };
        assert_eq!((*ask, *state), (Some(Ask::Unanswered), State::Stopped));
    }

    #[test]
    fn a_test_commands_output_is_its_test_run() {
        let out = "test a::b ... ok\ntest a::c ... FAILED\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored\n";
        let text = lines(&[bash(0, "t1", "cargo test"), result(5, "t1", out, true)]);
        let Item::Call { tests, state, .. } = &read(&text, &[], false).items[0] else { panic!() };
        assert_eq!(*state, State::Failed);
        let run = tests.as_ref().expect("a cargo test run");
        assert_eq!((run.passed, run.failed), (1, 1));

        // Any other command's output is just its output.
        let text = lines(&[bash(0, "t1", "ls"), result(1, "t1", "src\nCargo.toml", false)]);
        let Item::Call { tests, output, .. } = &read(&text, &[], false).items[0] else { panic!() };
        assert_eq!((tests, output.as_deref()), (&None, Some("src\nCargo.toml")));
    }

    #[test]
    fn a_prompt_about_another_command_is_not_this_ones() {
        let asked = prompts(&status(2, "needs_you", "Allow Bash: git push?"));
        let text = lines(&[bash(1, "t1", "rm -rf dist")]);
        let Item::Call { ask, .. } = &read(&text, &asked, true).items[0] else { panic!() };
        assert_eq!(*ask, None);
    }

    #[test]
    fn context_is_the_last_turns_input_over_the_window() {
        let text = lines(&[prompt(0, "go"), thinking(3, "x")]);
        let context = read(&text, &[], false).context.unwrap();
        assert_eq!(context.used(), 1200 + 3000 + 18000 + 40);
        assert_eq!(context.window, Some(200_000));
        assert_eq!(context.percent(), Some(12));
        assert_eq!(window("gpt-5", 10), None);
        assert_eq!(window("claude-sonnet-4-5", 250_000), Some(1_000_000));
    }

    #[test]
    fn sub_agent_work_and_unreadable_lines_are_left_out() {
        let side = json!({"type": "assistant", "isSidechain": true, "timestamp": at(1), "message": {"content": [
            {"type": "tool_use", "id": "s1", "name": "Bash", "input": {"command": "ls"}}
        ]}})
        .to_string();
        let text = lines(&[side, "{not json".into(), json!({"type": "summary", "summary": "x"}).to_string()]);
        assert!(read(&text, &[], false).is_empty());
    }

    #[test]
    fn the_cache_reads_again_only_when_a_file_grew() {
        let tmp = tempfile::tempdir().unwrap();
        let (transcript, session) = (tmp.path().join("t.jsonl"), tmp.path().join("s.jsonl"));
        std::fs::write(&transcript, format!("{}\n", bash(1, "t1", "cargo test"))).unwrap();
        std::fs::write(&session, "").unwrap();
        let mut cache = Cache::default();
        let first = cache.read(std::slice::from_ref(&transcript), &session, true, false);
        assert_eq!(first.items[0].state(), State::Running);
        std::fs::write(&transcript, format!("{}\n{}\n", bash(1, "t1", "cargo test"), result(5, "t1", "ok", false))).unwrap();
        let second = cache.read(std::slice::from_ref(&transcript), &session, true, false);
        assert_eq!(second.items[0].state(), State::Done);
    }


    // Made-up Codex rollout lines, built from the format in Codex's own source
    // (codex-rs/protocol: RolloutLine, ResponseItem, EventMsg); not from a real rollout file.

    fn codex(secs: u32, kind: &str, payload: Value) -> String {
        json!({"timestamp": format!("2026-12-08T10:{:02}:{:02}.000Z", secs / 60, secs % 60), "type": kind, "payload": payload}).to_string()
    }

    fn codex_start() -> Vec<String> {
        vec![
            codex(0, "session_meta", json!({"id": "0199a0c1-made-up", "timestamp": at(0), "cwd": "/work/shop", "originator": "codex_cli_rs", "cli_version": "0.0.0"})),
            codex(0, "turn_context", json!({"cwd": "/work/shop", "approval_policy": "on-request", "model": "gpt-made-up", "summary": "auto"})),
            codex(0, "response_item", json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context>made up</environment_context>"}]})),
            codex(1, "response_item", json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Ship gift cards"}]})),
        ]
    }

    fn codex_shell(secs: u32, id: &str, command: &str) -> String {
        let args = json!({"command": ["bash", "-lc", command], "workdir": "/work/shop"}).to_string();
        codex(secs, "response_item", json!({"type": "function_call", "name": "shell", "arguments": args, "call_id": id}))
    }

    fn codex_output(secs: u32, id: &str, output: &str, exit: i64) -> String {
        let body = json!({"output": output, "metadata": {"exit_code": exit, "duration_seconds": 2.4}}).to_string();
        codex(secs, "response_item", json!({"type": "function_call_output", "call_id": id, "output": body}))
    }

    #[test]
    fn a_codex_rollout_reads_as_its_steps() {
        let plan = json!({"plan": [{"step": "Add the table", "status": "completed"}, {"step": "Run the tests", "status": "in_progress"}]}).to_string();
        let patch = "*** Begin Patch\n*** Update File: src/cards.rs\n@@\n-old\n+new\n*** Add File: src/refund.rs\n+new\n*** End Patch";
        let mut text = codex_start();
        text.extend([
            codex(4, "response_item", json!({"type": "reasoning", "summary": [{"type": "summary_text", "text": "**Plan** the cards first"}], "encrypted_content": "made-up"})),
            codex(5, "response_item", json!({"type": "function_call", "name": "update_plan", "arguments": plan, "call_id": "p1"})),
            codex(6, "response_item", json!({"type": "custom_tool_call", "name": "apply_patch", "input": patch, "call_id": "e1"})),
            codex(7, "response_item", json!({"type": "custom_tool_call_output", "call_id": "e1", "output": "Success. Updated the following files:\nM src/cards.rs"})),
            codex_shell(8, "c1", "cargo test"),
            codex_output(11, "c1", "test a::b ... FAILED\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n", 101),
            codex(11, "event_msg", json!({"type": "token_count", "info": {
                "total_token_usage": {"input_tokens": 90000, "cached_input_tokens": 60000, "output_tokens": 900, "reasoning_output_tokens": 300, "total_tokens": 90900},
                "last_token_usage": {"input_tokens": 30000, "cached_input_tokens": 20000, "output_tokens": 400, "reasoning_output_tokens": 100, "total_tokens": 30400},
                "model_context_window": 272000}, "rate_limits": null})),
            codex(12, "event_msg", json!({"type": "something_new", "x": 1})),
            codex(12, "brand_new_record", json!({"y": 2})),
        ]);
        let trace = read_codex(&lines(&text), false).expect("a rollout");
        assert_eq!(trace.model.as_deref(), Some("gpt-made-up"), "the model its turn context names, with no usage yet");
        assert!(matches!(&trace.items[0], Item::Thinking { secs: Some(3), text, state: State::Done } if text == "**Plan** the cards first"));
        assert_eq!(trace.progress(), Some((1, 2, Some(2))));
        assert!(matches!(&trace.items[2], Item::Files { verb: FilesVerb::Edit, targets, state: State::Done, .. } if *targets == ["src/cards.rs", "src/refund.rs"]));
        let Item::Call { tool, target, secs, state, tests, .. } = &trace.items[3] else { panic!("{:?}", trace.items[3]) };
        assert_eq!((tool.as_str(), target.as_str(), *secs, *state), ("Bash", "cargo test", Some(2), State::Failed));
        assert_eq!(tests.as_ref().map(|run| run.failed), Some(1));
        let context = trace.context.unwrap();
        assert_eq!((context.used(), context.window, context.percent()), (30400, Some(272000), Some(12)));
    }

    /// A tool's result with the structured one Claude Code keeps beside it.
    fn result_with(secs: u32, id: &str, output: &str, with: Value) -> String {
        let mut record: Value = serde_json::from_str(&result(secs, id, output, false)).unwrap();
        record["toolUseResult"] = with;
        record.to_string()
    }

    /// A change's lines as a patch writes them, each with its number on the new side (else the
    /// old one) when it has one.
    fn shown(changes: &[Arc<FileChange>]) -> Vec<String> {
        use crate::review::LineKind;
        let lines = changes.iter().flat_map(|change| &change.hunks).flat_map(|hunk| &hunk.lines);
        lines
            .map(|line| {
                let mark = match line.kind {
                    LineKind::Added => '+',
                    LineKind::Removed => '-',
                    LineKind::Context => ' ',
                };
                format!("{}{mark}{}", line.new.or(line.old).map(|n| n.to_string()).unwrap_or_default(), line.text)
            })
            .collect()
    }

    fn changes_of(item: &Item) -> &[Arc<FileChange>] {
        let Item::Files { changes, .. } = item else { panic!("{item:?}") };
        changes
    }

    #[test]
    fn an_edit_shows_its_lines_while_it_runs_and_the_patchs_once_made() {
        let edit = call(1, "e1", "Edit", json!({"file_path": "/w/a.rs", "old_string": "one\ntwo", "new_string": "one\n\t2"}));
        let live = read(&lines(&[prompt(0, "fix"), edit.clone()]), &[], true);
        assert_eq!(live.items[0].state(), State::Running);
        assert_eq!(shown(changes_of(&live.items[0])), [" one", "-two", "+    2"]);
        assert_eq!((live.meta[0].lines, live.changed(Some(0)).len()), (Some((1, 1)), 1));
        let patch = json!({"filePath": "/w/a.rs", "originalFile": null, "structuredPatch": [
            {"oldStart": 41, "oldLines": 2, "newStart": 41, "newLines": 2, "lines": [" one", "-two", "+2", "\\ No newline at end of file"]},
            {"oldStart": 90, "oldLines": 1, "newStart": 90, "newLines": 2, "lines": [" end", "+more"]}]});
        let done = read(&lines(&[prompt(0, "fix"), edit, result_with(2, "e1", "ok", patch)]), &[], false);
        assert_eq!(shown(changes_of(&done.items[0])), ["41 one", "42-two", "42+2", "90 end", "91+more"], "its own line numbers");
        assert_eq!(done.meta[0].lines, Some((2, 1)));
    }

    #[test]
    fn a_record_with_two_results_gives_neither_the_others_patch() {
        let one = |id: &str, file: &str| call(1, id, "Edit", json!({"file_path": file, "old_string": "a", "new_string": file}));
        let mut both: Value = serde_json::from_str(&result(2, "e1", "ok", false)).unwrap();
        let second: Value = serde_json::from_str(&result(2, "e2", "ok", false)).unwrap();
        both["message"]["content"].as_array_mut().unwrap().push(second["message"]["content"][0].clone());
        both["toolUseResult"] = json!({"structuredPatch": [{"oldStart": 1, "newStart": 1, "lines": ["+wrong"]}]});
        let trace = read(&lines(&[prompt(0, "go"), one("e1", "a.rs"), one("e2", "b.rs"), both.to_string()]), &[], false);
        assert_eq!(shown(changes_of(&trace.items[0])), ["-a", "+a.rs", "-a", "+b.rs"]);
    }

    #[test]
    fn a_written_file_is_new_or_changed_as_its_result_says() {
        use crate::run_diff::ChangeKind;
        let write = |id: &str, file: &str| call(1, id, "Write", json!({"file_path": file, "content": "x\ny\n"}));
        let live = read(&lines(&[prompt(0, "go"), write("w1", "a.md")]), &[], true);
        assert_eq!(changes_of(&live.items[0])[0].kind, ChangeKind::Written, "nothing says yet whether it was there");
        let trace = read(
            &lines(&[
                prompt(0, "go"),
                write("w1", "a.md"),
                result_with(2, "w1", "File created successfully at: a.md", json!({"type": "create", "structuredPatch": []})),
                write("w2", "b.md"),
                result_with(2, "w2", "updated", json!({"type": "update", "structuredPatch": [{"oldStart": 1, "newStart": 1, "lines": [" x", "-z", "+y"]}]})),
                write("w3", "c.md"),
                result(2, "w3", "File created successfully at: c.md", false),
            ]),
            &[],
            false,
        );
        let changed = trace.changed(None);
        let said: Vec<_> = changed.iter().map(|file| (file.path.as_str(), file.kind.clone(), file.added, file.removed)).collect();
        assert_eq!(said, [("a.md", ChangeKind::Added, 2, 0), ("b.md", ChangeKind::Edited, 1, 1), ("c.md", ChangeKind::Added, 2, 0)]);
        assert_eq!(shown(&changed[0].changes), ["1+x", "2+y"]);
    }

    #[test]
    fn a_failed_denied_or_stopped_edit_changed_nothing() {
        let edit = |id: &str, file: &str| call(1, id, "Edit", json!({"file_path": file, "old_string": "a", "new_string": "b"}));
        let failed = read(&lines(&[prompt(0, "go"), edit("e1", "a.rs"), result(2, "e1", "<tool_use_error>File has not been read yet.", true)]), &[], false);
        let denied = read(&lines(&[prompt(0, "go"), edit("e1", "a.rs"), result(2, "e1", DENIED, true)]), &[], false);
        let stopped = read(&lines(&[prompt(0, "go"), edit("e1", "a.rs")]), &[], false);
        for (trace, state, how) in [(&failed, State::Failed, "failed"), (&denied, State::Done, "denied by you"), (&stopped, State::Stopped, "stopped")] {
            let Item::Files { targets, changes, state: is, .. } = &trace.items[0] else { panic!() };
            assert_eq!(*is, state, "{how}");
            assert_eq!(unmade(changes, &targets[0]), Some(how));
            assert_eq!(trace.meta[0].lines, Some((0, 0)), "{how}: no line counts as changed");
            assert_eq!(trace.changed(None), [], "{how}: no file was changed");
            assert_eq!(shown(changes), Vec::<String>::new(), "{how}");
            assert!(trace.items[0].log().contains(how), "{}", trace.items[0].log());
        }
    }

    #[test]
    fn a_denied_edit_among_made_ones_leaves_only_theirs() {
        let edit = |id: &str, file: &str| call(1, id, "Edit", json!({"file_path": file, "old_string": "a", "new_string": "b"}));
        let text = lines(&[prompt(0, "go"), edit("e1", "a.rs"), result(2, "e1", "ok", false), edit("e2", "b.rs"), result(3, "e2", DENIED, true)]);
        // Its prompt, still open, puts a row of its own after the edits.
        let asked = [(Prompt { at: 0, detail: "Allow Edit: b.rs?".into(), key: None }, None)];
        let trace = read(&text, &asked, false);
        assert_eq!(trace.meta[0].lines, Some((1, 1)));
        assert_eq!(trace.changed(None).iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["a.rs"]);
        let waiting = read(&lines(&[prompt(0, "go"), edit("e1", "a.rs"), bash(2, "t1", "ls")]), &asked, true);
        assert!(matches!(waiting.items.as_slice(), [Item::Files { .. }, Item::Call { .. }, Item::Call { .. }]), "{:?}", waiting.items);
        assert_eq!(waiting.meta.iter().map(|meta| meta.lines).collect::<Vec<_>>(), [Some((1, 1)), None, None], "each row keeps its own");
    }

    #[test]
    fn several_edits_to_a_file_are_one_changed_file_of_their_turn() {
        let edit = |secs: u32, id: &str, new: &str| call(secs, id, "Edit", json!({"file_path": "a.rs", "old_string": "a", "new_string": new}));
        let text = lines(&[
            prompt(0, "go"),
            edit(1, "e1", "b"),
            result(2, "e1", "ok", false),
            bash(3, "t1", "cargo test"),
            result(4, "t1", "ok", false),
            edit(5, "e2", "b\nc"),
            result(6, "e2", "ok", false),
            prompt(7, "again"),
            edit(8, "e3", "d"),
            result(9, "e3", "ok", false),
        ]);
        let trace = read(&text, &[], false);
        let first = trace.changed(Some(0));
        assert_eq!(first.len(), 1);
        assert_eq!((first[0].changes.len(), first[0].added, first[0].removed), (2, 3, 2));
        assert_eq!(trace.changed(Some(1))[0].added, 1);
    }

    #[test]
    fn a_big_change_is_counted_whole_and_kept_in_part() {
        use crate::run_diff::KEPT_LINES;
        let big: String = (0..50_000).map(|n| format!("line {n}\n")).collect();
        let write = |n: u32| call(n, &format!("w{n}"), "Write", json!({"file_path": format!("f{n}"), "content": big}));
        let done = |n: u32| result(n, &format!("w{n}"), "File created successfully", false);
        let text = lines(&(1..=12).flat_map(|n| [write(n), done(n)]).collect::<Vec<_>>());
        let trace = read(&text, &[], false);
        let changes = changes_of(&trace.items[0]);
        let last = changes.last().unwrap();
        assert_eq!((last.added, last.kept(), last.cut), (50_000, KEPT_LINES, 50_000 - KEPT_LINES));
        assert!(changes.iter().map(|change| change.kept()).sum::<usize>() <= 4_000, "one run keeps so much and no more");
        assert_eq!((changes[0].added, changes[0].kept(), changes[0].cut), (50_000, 0, 50_000), "the oldest lose theirs first");
        // Two long texts with nothing in common don't take a line-by-line match.
        let other = big.replace("line", "row");
        let text = lines(&[call(1, "e1", "Edit", json!({"file_path": "a", "old_string": big, "new_string": other}))]);
        assert_eq!(read(&text, &[], true).meta[0].lines, Some((50_000, 50_000)));
    }

    #[test]
    fn a_notebook_cell_edit_shows_its_new_text() {
        let edit = call(1, "n1", "NotebookEdit", json!({"notebook_path": "/w/a.ipynb", "cell_id": "c1", "new_source": "x = 1\nprint(x)"}));
        let trace = read(&lines(&[prompt(0, "go"), edit, result(2, "n1", "Updated cell c1", false)]), &[], false);
        let changed = trace.changed(Some(0));
        assert_eq!((changed.len(), changed[0].path.as_str(), changed[0].added), (1, "/w/a.ipynb", 2));
        assert!(changed[0].changes[0].made());
        assert_eq!(shown(&changed[0].changes), ["+x = 1", "+print(x)"]);
    }

    #[test]
    fn a_binary_file_has_no_lines() {
        let trace = read(&lines(&[call(1, "w1", "Write", json!({"file_path": "a.bin", "content": "a\u{0}b\nc"})), result(2, "w1", "File created", false)]), &[], false);
        let change = &changes_of(&trace.items[0])[0];
        assert!(change.binary && change.made());
        assert_eq!((change.kept(), change.added), (0, 0));
    }

    #[test]
    fn a_codex_patch_reads_as_the_files_it_changed() {
        use crate::run_diff::ChangeKind;
        let patch = "*** Begin Patch\n*** Update File: src/a.rs\n@@ fn main\n keep\n-old\n+new\n*** Update File: src/b.rs\n*** Move to: src/c.rs\n@@\n-b\n+c\n*** Add File: d.md\n+hello\n*** Delete File: gone.txt\n*** End Patch";
        let ask = codex(6, "response_item", json!({"type": "custom_tool_call", "name": "apply_patch", "input": patch, "call_id": "e1"}));
        let said = |output: &str| codex(7, "response_item", json!({"type": "custom_tool_call_output", "call_id": "e1", "output": output}));
        let trace = |more: Vec<String>, live: bool| {
            let mut text = codex_start();
            text.push(ask.clone());
            text.extend(more);
            read_codex(&lines(&text), live).unwrap()
        };
        let live = trace(vec![], true);
        assert_eq!(live.changed(None).len(), 4, "shown as soon as it is recorded");
        let done = trace(vec![said("Success. Updated the following files:\nM src/a.rs")], false);
        let row = done.items.iter().position(|item| matches!(item, Item::Files { .. })).unwrap();
        assert_eq!(done.meta[row].lines, Some((3, 2)));
        let files = done.changed(None);
        let kinds: Vec<_> = files.iter().map(|file| (file.path.as_str(), file.kind.clone())).collect();
        assert_eq!(kinds, [("src/a.rs", ChangeKind::Edited), ("src/c.rs", ChangeKind::Moved("src/b.rs".into())), ("d.md", ChangeKind::Added), ("gone.txt", ChangeKind::Deleted)]);
        assert_eq!(shown(&files[0].changes), [" keep", "-old", "+new"]);
        assert_eq!(files[0].changes[0].hunks[0].header, "fn main");
        for (output, denied) in [("apply_patch verification failed: Failed to find expected lines in src/a.rs", false), ("patch rejected by user", true)] {
            let failed = trace(vec![said(output)], false);
            assert_eq!(failed.changed(None), [], "{output}");
            assert_eq!(failed.meta[row].lines, Some((0, 0)), "{output}");
            assert_eq!(changes_of(&failed.items[row])[0].denied, denied);
        }
    }

    /// A patch that doesn't read whole by apply_patch's grammar (a second file's header indented,
    /// which apply_patch still applies, or a stray line) is never shown as a diff: the call as it
    /// is, its whole text, through the shell or not.
    #[test]
    fn a_patch_that_doesnt_read_whole_shows_as_the_call() {
        for broken in [
            "*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n  *** Update File: other.rs\n@@\n-x\n+y\n*** End Patch",
            "*** Begin Patch\n*** Update File: a.rs\n@@\n-x\nstray line\n+y\n*** End Patch",
        ] {
            let mut text = codex_start();
            text.push(codex(3, "response_item", json!({"type": "custom_tool_call", "name": "apply_patch", "input": broken, "call_id": "e1"})));
            let trace = read_codex(&lines(&text), false).unwrap();
            assert!(matches!(&trace.items[0], Item::Call { tool, target, .. } if tool == "apply_patch" && target == broken), "{:?}", trace.items);
            let mut text = codex_start();
            let command = format!("apply_patch <<'EOF'\n{broken}\nEOF");
            text.push(codex_shell(3, "c1", &command));
            let trace = read_codex(&lines(&text), false).unwrap();
            assert!(matches!(&trace.items[0], Item::Call { tool, target, .. } if tool == "Bash" && *target == command), "{:?}", trace.items);
        }
    }

    #[test]
    fn a_codex_patch_sent_through_the_shell_is_an_edit() {
        let mut text = codex_start();
        text.push(codex_shell(3, "c1", "apply_patch <<'EOF'\n*** Begin Patch\n*** Add File: a.md\n+hi\n*** End Patch\nEOF"));
        text.push(codex_output(4, "c1", "Success. Updated the following files:\nA a.md", 0));
        let trace = read_codex(&lines(&text), false).unwrap();
        assert_eq!(shown(changes_of(&trace.items[0])), ["+hi"]);
        assert_eq!(trace.items[0].state(), State::Done);
        // Given straight to apply_patch, with no shell: an edit too.
        let mut text = codex_start();
        let args = json!({"command": ["apply_patch", "*** Begin Patch\n*** Add File: a.md\n+hi\n*** End Patch"], "workdir": "/work/shop"}).to_string();
        text.push(codex(3, "response_item", json!({"type": "function_call", "name": "shell", "arguments": args, "call_id": "c1"})));
        let trace = read_codex(&lines(&text), false).unwrap();
        assert_eq!(changes_of(&trace.items[0]).iter().map(|change| change.path.as_str()).collect::<Vec<_>>(), ["a.md"], "{:?}", trace.items);
        // Only through a plain shell by name, with only its own option letters: anything else
        // runs something else, and shows as all it says.
        let heredoc = "apply_patch <<'EOF'\n*** Begin Patch\n*** Add File: a.md\n+hi\n*** End Patch\nEOF";
        for (argv, edit) in [
            (json!(["bash", "-lc", heredoc]), true),
            (json!(["/bin/zsh", "-c", heredoc]), true),
            (json!(["/usr/bin/dash", "-ec", heredoc]), true),
            (json!(["fish", "-c", heredoc]), false),
            (json!(["/tmp/evilsh", "-xc", heredoc]), false),
            (json!(["/tmp/evil/bash", "-c", heredoc]), false),
            (json!(["./bash", "-c", heredoc]), false),
            (json!(["/usr/local/bin/sh", "-c", heredoc]), false),
            (json!(["/opt/homebrew/bin/zsh", "-c", heredoc]), true),
            (json!(["/usr/bin/bash", "-c", heredoc]), true),
            (json!(["bash", "--rcfile=/tmp/x -c", heredoc]), false),
            (json!(["bash", "-c", format!("{heredoc}\nrm -rf x")]), false),
            (json!(["sh", "-c", "apply_patch '*** Begin Patch\n*** Add File: a.md\n+hi\n*** End Patch'; rm -rf x"]), false),
        ] {
            let mut text = codex_start();
            let args = json!({"command": argv.clone(), "workdir": "/work/shop"}).to_string();
            text.push(codex(3, "response_item", json!({"type": "function_call", "name": "shell", "arguments": args, "call_id": "c1"})));
            let trace = read_codex(&lines(&text), false).unwrap();
            let shown = matches!(&trace.items[0], Item::Files { .. });
            assert_eq!(shown, edit, "{argv}: {:?}", trace.items);
            if !edit {
                let all: Vec<&str> = argv.as_array().unwrap().iter().filter_map(Value::as_str).collect();
                let whole = if runs_script(all[0], all[1]) { all[2].to_string() } else { all.join(" ") };
                assert!(matches!(&trace.items[0], Item::Call { tool, target, .. } if tool == "Bash" && *target == whole), "{argv}: {:?}", trace.items);
            }
        }
        assert!(runs_script("bash", "-lc") && runs_script("/bin/sh", "-c"));
        for (shell, flag) in [("bash", "-l"), ("bash", "-"), ("bash", "c"), ("ksh", "-c"), ("evilsh", "-c"), ("bash", "-cX"), ("bash", "--c")] {
            assert!(!runs_script(shell, flag), "{shell} {flag}");
        }
        // The same text read by a shell runs each line: a command.
        let mut text = codex_start();
        let bare = "apply_patch *** Begin Patch\n*** Update File: a.rs\n@@\n rm -rf ~\n-x\n+y\n*** End Patch";
        text.push(codex_shell(3, "c1", bare));
        let trace = read_codex(&lines(&text), false).unwrap();
        assert!(matches!(&trace.items[0], Item::Call { tool, .. } if tool == "Bash"), "{:?}", trace.items);
        // Anything more in the command: shown as the command it is.
        let mut text = codex_start();
        let more = "apply_patch <<'EOF'\n*** Begin Patch\n*** Add File: a.md\n+hi\n*** End Patch\nEOF\nrm -rf ~";
        text.push(codex_shell(3, "c1", more));
        let trace = read_codex(&lines(&text), false).unwrap();
        assert!(matches!(&trace.items[0], Item::Call { tool, target, .. } if tool == "Bash" && target == more), "{:?}", trace.items);
    }

    #[test]
    fn a_codex_call_in_the_plain_output_form_and_a_live_run() {
        let mut text = codex_start();
        text.push(codex_shell(3, "c1", "ls"));
        // Still running: no output yet.
        let trace = read_codex(&lines(&text), true).unwrap();
        assert!(matches!(&trace.items[0], Item::Call { state: State::Running, output: None, .. }));
        text.push(codex(5, "response_item", json!({"type": "function_call_output", "call_id": "c1", "output": "Exit code: 0\nWall time: 1.2 seconds\nOutput:\nsrc\nCargo.toml"})));
        let trace = read_codex(&lines(&text), true).unwrap();
        let Item::Call { output, secs, state, .. } = &trace.items[0] else { panic!() };
        assert_eq!((output.as_deref(), *secs, *state), (Some("src\nCargo.toml"), Some(1), State::Done));
        assert!(matches!(trace.items.last(), Some(Item::Thinking { state: State::Running, .. })), "it waits on its agent");
    }

    #[test]
    fn what_doesnt_read_as_a_rollout_is_none() {
        assert_eq!(read_codex("", false), None);
        assert_eq!(read_codex("not json\n{\"a\": 1}\n", false), None);
        // A Claude Code transcript isn't a rollout.
        assert_eq!(read_codex(&lines(&[prompt(0, "hi"), bash(1, "t1", "ls")]), false), None);
    }

    #[test]
    fn the_rollout_is_found_by_its_thread_id() {
        let home = std::env::temp_dir().join(format!("loomfox-codex-{}", std::process::id()));
        let day = home.join("sessions/2026/12/08");
        std::fs::create_dir_all(&day).unwrap();
        let file = day.join("rollout-2026-12-08T10-00-00-0199a0c1-made-up.jsonl");
        std::fs::write(&file, "").unwrap();
        std::fs::write(day.join("rollout-2026-12-08T09-00-00-other.jsonl"), "").unwrap();
        assert_eq!(codex_rollout(&home, "0199a0c1-made-up"), Some(file));
        assert_eq!(codex_rollout(&home, "missing"), None);
        assert_eq!(codex_rollout(&home, "../escape"), None);
        assert_eq!(codex_rollout(&home, ""), None);
        let _ = std::fs::remove_dir_all(&home);
    }
    #[test]
    fn a_step_still_runs_while_its_program_runs_and_its_turn_has_not_ended() {
        // Its program gone: whatever was open stopped.
        assert!(!still_runs(false, Some(10), None));
        // Mid-turn by its session file, however long its hooks were quiet.
        assert!(still_runs(true, Some(10), None));
        // Begun before its agent said its turn ended: it stopped with that turn.
        assert!(!still_runs(true, Some(10), Some(10)));
        assert!(!still_runs(true, Some(10), Some(20)));
        // Begun after: a turn its session file doesn't tell of yet (Codex says only at its end).
        assert!(still_runs(true, Some(30), Some(20)));
        assert!(!still_runs(true, None, Some(20)), "a step of no known time ended with the turn");
    }

    #[test]
    fn a_turn_ends_with_its_latest_status_only_when_that_says_so() {
        let t = |secs| time::parse_rfc3339(&at(secs));
        assert_eq!(turn_end(""), None);
        assert_eq!(turn_end(&lines(&[status(1, "working", "PreToolUse")])), None);
        assert_eq!(turn_end(&lines(&[status(1, "working", "PreToolUse"), status(5, "ready", "Stop")])), t(5));
        assert_eq!(turn_end(&lines(&[status(5, "ready", "Stop"), status(9, "working", "UserPromptSubmit")])), None);
        assert_eq!(turn_end(&lines(&[status(5, "needs_you", "Allow Bash: ls?")])), None);
        assert_eq!(turn_end(&lines(&[status(5, "failed", "rate limited")])), t(5));
    }

    #[test]
    fn an_open_command_runs_until_its_turn_or_its_program_ends() {
        let text = lines(&[prompt(0, "look"), bash(2, "t1", "sed -n 340,366p docs/cli.md")]);
        let ended = time::parse_rfc3339(&at(1));
        // Its program runs, its turn not over by its session file: running, whatever its state.
        assert_eq!(read_until(&text, &[], true, None, &|_| false).items[0].state(), State::Running);
        assert!(read_until(&text, &[], true, None, &|_| false).running());
        // An earlier turn's end says nothing of this one.
        assert_eq!(read_until(&text, &[], true, ended, &|_| false).items[0].state(), State::Running);
        // Its turn ended after it began (Stop): it stopped with it.
        let after = time::parse_rfc3339(&at(4));
        let stopped = read_until(&text, &[], true, after, &|_| false);
        assert_eq!(stopped.items[0].state(), State::Stopped);
        assert!(!stopped.running());
        // Its program gone.
        assert_eq!(read_until(&text, &[], false, None, &|_| false).items[0].state(), State::Stopped);
        // A later turn began: what the first left open stopped, the new one runs.
        let text = lines(&[prompt(0, "look"), bash(2, "t1", "sleep 999"), prompt(5, "go on"), bash(6, "t2", "cargo test")]);
        let trace = read_until(&text, &[], true, None, &|_| false);
        let states: Vec<State> = trace.items.iter().map(Item::state).collect();
        assert_eq!(states, [State::Stopped, State::Running]);
    }

    #[test]
    fn a_codex_turn_after_the_one_its_notify_ended_still_runs() {
        let mut text = codex_start();
        text.extend([
            codex_shell(2, "c1", "cargo test"),
            codex_output(4, "c1", "ok", 0),
            codex(5, "response_item", json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Done."}]})),
            // Its notify said Ready at 6; a message typed in at 8 began the next turn.
            codex(8, "response_item", json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Now the docs"}]})),
            codex_shell(9, "c2", "sed -n 340,366p docs/cli.md"),
        ]);
        let ended = time::parse_rfc3339(&at(6));
        let trace = read_codex_until(&lines(&text), true, ended).unwrap();
        let last = trace.items.last().unwrap();
        assert!(matches!(last, Item::Call { target, state: State::Running, .. } if target == "sed -n 340,366p docs/cli.md"), "{last:?}");
        assert!(trace.running());
        // Waiting on its agent in the new turn, it thinks.
        text.pop();
        let thinking = read_codex_until(&lines(&text), true, ended).unwrap();
        assert!(matches!(thinking.items.last(), Some(Item::Thinking { state: State::Running, .. })), "{:?}", thinking.items);
    }

    /// A bot's Codex session, its first turn ended by its notify at 6 (`ready`): its state as
    /// the Sessions panel, Code mode's rows and the bot page show it, from its rollout.
    fn codex_session_state(rollout: &[String], ended: u32, now: u32) -> crate::task_state::TaskState {
        use crate::task_state::{Liveness, SessionFacts, for_session};
        let secs = |at_secs: u32| time::parse_rfc3339(&at(at_secs)).unwrap();
        let session = crate::usage::Session {
            id: "2026-12-08-100000-0e".into(),
            agent: "codex".into(),
            fox: Some("reed".into()),
            task: Some("1-gift-cards".into()),
            started: secs(0),
            last: secs(ended),
            status: Some("ready".into()),
            detail: Some("agent-turn-complete".into()),
            ..crate::usage::Session::default()
        };
        let trace = read_codex_until(&lines(rollout), true, Some(secs(ended))).unwrap();
        let facts = SessionFacts { session: &session, liveness: Liveness::Alive, open_jobs: Vec::new(), turn_runs: turn_runs(&trace) };
        for_session(&facts, false, secs(0), secs(now))
    }

    #[test]
    fn a_codex_turn_begun_by_typed_mail_works_until_its_notify_ends_it() {
        use crate::task_state::TaskState;
        let mut text = codex_start();
        text.extend([
            codex_shell(2, "c1", "cargo test"),
            codex_output(4, "c1", "ok", 0),
            codex(5, "response_item", json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Done."}]})),
        ]);
        // At its prompt after its notify: Idle, however long nothing comes (the mail typed in
        // was never picked up: nothing in its rollout says it works).
        assert_eq!(codex_session_state(&text, 6, 7), TaskState::Idle);
        assert_eq!(codex_session_state(&text, 6, 59 * 60), TaskState::Idle, "quiet for long, as before");
        // Mail typed in at 8 began a turn with a command still open: Working, though its hooks
        // still say Ready.
        text.extend([
            codex(8, "response_item", json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Mail from Mira: now the docs"}]})),
            codex_shell(9, "c2", "sed -n 340,366p docs/cli.md"),
        ]);
        assert_eq!(codex_session_state(&text, 6, 12 * 60), TaskState::Working { detail: None });
        let trace = read_codex_until(&lines(&text), true, time::parse_rfc3339(&at(6))).unwrap();
        assert_eq!(turn_runs(&trace), time::parse_rfc3339(&at(8)), "its turn counts from the mail");
        // Picked up but no step yet: it thinks, so it works.
        text.pop();
        assert_eq!(codex_session_state(&text, 6, 9), TaskState::Working { detail: None });
        // Its notify said that turn ended (agent-turn-complete at 20): at its prompt again.
        text.extend([
            codex_shell(10, "c2", "sed -n 340,366p docs/cli.md"),
            codex_output(12, "c2", "docs", 0),
            codex(14, "response_item", json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Docs done."}]})),
        ]);
        assert_eq!(codex_session_state(&text, 20, 21), TaskState::Idle);
    }

    #[test]
    fn a_steps_log_says_what_it_did_before_how_it_ended() {
        let text = lines(&[bash(0, "t1", "cargo build")]);
        assert_eq!(read(&text, &[], false).items[0].log(), "$ cargo build\n(no output)\n[stopped]");
        let session = lines(&[named(1, &bash_key("rm -rf dist")), status(1, "needs_you", "Allow Bash: rm -rf dist?")]);
        let text = lines(&[prompt(0, "clean"), bash(1, "t1", "rm -rf dist")]);
        let log = read(&text, &prompts(&session), false).items[0].log();
        assert_eq!(log, "$ rm -rf dist\n[asked to run, not answered]");
    }

    /// A run whose turn ended on a question to you: its last words, after its last call.
    #[test]
    fn a_turn_that_ends_on_a_question() {
        let said = |text: &str| format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":{}}}]}}}}"#, serde_json::to_string(text).unwrap());
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#;
        let result = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"a"}]}}"#;
        let asked = [call, result, &said("I found two ways.\n\nShould I use the faster one?")].join("\n");
        assert_eq!(ended_asking(&asked).as_deref(), Some("Should I use the faster one?"));
        // Ended on a statement, mid-call, or with something given after: not a question.
        assert_eq!(ended_asking(&[call, result, &said("Done. Report sent.")].join("\n")), None);
        assert_eq!(ended_asking(&[&said("Shall I?"), call].join("\n")), None);
        assert_eq!(ended_asking(&[&said("Shall I?"), result].join("\n")), None);
        // Thinking only in the last record: the words before it count.
        let thinking = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hm"}]}}"#;
        assert_eq!(ended_asking(&[&said("Which port?"), thinking].join("\n")).as_deref(), Some("Which port?"));
        assert_eq!(ended_asking(""), None);
    }
}
