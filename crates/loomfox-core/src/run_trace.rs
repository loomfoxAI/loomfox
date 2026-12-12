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

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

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
    },
    /// Calls in a row that only read or only changed files, as one line: "Read 3 files".
    Files { verb: FilesVerb, targets: Vec<String>, state: State },
    /// The agent's plan as it last wrote it.
    Plan { steps: Vec<PlanStep> },
    /// The pages it used, in the order it used them.
    Sources { sources: Vec<Source> },
}

/// A command's output keeps at most this many lines, its last.
pub const OUTPUT_LINES: usize = 12;

impl Item {
    /// Whether the row shows what is under it at first: done work folds, running and failed work
    /// stays open.
    pub fn open(&self) -> bool {
        match self {
            Item::Thinking { state, text, .. } => *state == State::Running && !text.is_empty(),
            Item::Call { state, output, ask, .. } => match state {
                State::Failed => output.is_some(),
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
            Item::Call { output, .. } => output.as_deref().is_some_and(|text| !text.trim().is_empty()),
            Item::Files { targets, .. } => !targets.is_empty(),
            Item::Plan { steps } => !steps.is_empty(),
            Item::Sources { sources } => !sources.is_empty(),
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

/// A run's trace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    pub items: Vec<Item>,
    pub context: Option<ContextUse>,
    /// When the agent's first and last records were written (Unix seconds).
    pub first: Option<u64>,
    pub last: Option<u64>,
}

impl Trace {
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
            .filter(|item| matches!(item, Item::Call { tool, state: State::Done | State::Failed, ask, .. } if tool == "Bash" && *ask != Some(Ask::Denied)))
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
}

/// A permission prompt a session's hooks reported: when, and what it asked ("Allow Bash: …?").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub at: u64,
    pub detail: String,
}

/// The permission prompts in a session file's text, oldest first, with when each was answered
/// (the next status that isn't one); None while it waits.
pub fn prompts(session_text: &str) -> Vec<(Prompt, Option<u64>)> {
    let mut out: Vec<(Prompt, Option<u64>)> = Vec::new();
    for line in session_text.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        let at = value.get("ts").and_then(Value::as_str).and_then(time::parse_rfc3339).unwrap_or(0);
        let event = value.get("event").and_then(Value::as_str);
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
            out.push((Prompt { at, detail: detail.to_string() }, None));
        } else if let Some(last) = out.last_mut().filter(|(_, answered)| answered.is_none()) {
            last.1 = Some(at);
        }
    }
    out
}

/// What Claude Code writes as the result of a tool call you said no to.
const DENIED: &str = "The user doesn't want to proceed with this tool use";

/// Tools that only read, folded together.
const READS: [&str; 4] = ["Read", "Grep", "Glob", "LS"];
/// Tools that change files, folded together.
const EDITS: [&str; 4] = ["Edit", "MultiEdit", "Write", "NotebookEdit"];

/// A Claude Code transcript (`text`) as a trace. `prompts`: the session's permission prompts
/// ([`prompts`]); `live`: its program still runs, so steps without an end are running (else
/// stopped).
pub fn read(text: &str, prompts: &[(Prompt, Option<u64>)], live: bool) -> Trace {
    let mut trace = Trace::default();
    // Each call's row, by its id; and when it was asked for.
    let mut calls: HashMap<String, (usize, u64)> = HashMap::new();
    // How many calls of each files row wait for their result.
    let mut open_files: HashMap<usize, usize> = HashMap::new();
    let mut plan_at: Option<usize> = None;
    let mut sources_at: Option<usize> = None;
    // When the agent last got something to answer (your prompt, a tool's result).
    let mut input_at: Option<u64> = None;
    // The agent has said or done nothing since its last input.
    let mut waiting_on_agent = false;
    for line in text.lines() {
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
        if let Some(at) = at {
            trace.first.get_or_insert(at);
            trace.last = Some(at);
        }
        let Some(content) = value.pointer("/message/content") else { continue };
        match kind {
            Some("user") => {
                let parts = content.as_array().cloned().unwrap_or_default();
                let results: Vec<&Value> = parts.iter().filter(|part| part.get("type").and_then(Value::as_str) == Some("tool_result")).collect();
                // A meta line (a hook's note, a command's caveat) is not an input to answer.
                let meta = value.get("isMeta").and_then(Value::as_bool) == Some(true);
                if results.is_empty() && !meta {
                    input_at = at.or(input_at);
                    waiting_on_agent = true;
                }
                for result in results {
                    let id = result.get("tool_use_id").and_then(Value::as_str).unwrap_or_default();
                    let output = result_text(result.get("content").unwrap_or(&Value::Null));
                    let failed = result.get("is_error").and_then(Value::as_bool) == Some(true);
                    let denied = failed && output.contains(DENIED);
                    input_at = at.or(input_at);
                    waiting_on_agent = true;
                    let Some((row, asked_at)) = calls.get(id).copied() else { continue };
                    let secs = at.map(|at| at.saturating_sub(asked_at));
                    match trace.items.get_mut(row) {
                        Some(Item::Call { secs: took, output: shown, state, ask, tool, .. }) => {
                            *took = secs;
                            *state = if failed && !denied { State::Failed } else { State::Done };
                            if denied {
                                *ask = Some(Ask::Denied);
                            } else if ask.is_some() {
                                *ask = Some(Ask::Approved);
                            }
                            *shown = (!denied).then(|| last_lines(&output, OUTPUT_LINES)).filter(|text| !text.trim().is_empty());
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
                        Some(Item::Files { state, .. }) => {
                            let left = open_files.entry(row).or_default();
                            *left = left.saturating_sub(1);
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
                            input_at = at.or(input_at);
                            if tool == "TodoWrite" {
                                let steps = plan(input);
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
                                if let Some(Item::Files { verb: last, targets, state }) = trace.items.last_mut()
                                    && *last == verb
                                    && *state != State::Failed
                                {
                                    if !targets.contains(&target) {
                                        targets.push(target);
                                    }
                                    *state = State::Running;
                                } else {
                                    trace.items.push(Item::Files { verb, targets: vec![target], state: State::Running });
                                }
                                let row = trace.items.len() - 1;
                                *open_files.entry(row).or_default() += 1;
                                calls.insert(id, (row, asked));
                                continue;
                            }
                            let description = text_of(input, "description").filter(|_| tool == "Bash").map(str::to_string);
                            trace.items.push(Item::Call { id: id.clone(), tool, target, description, secs: None, output: None, state: State::Running, ask: None });
                            calls.insert(id, (trace.items.len() - 1, asked));
                        },
                        _ => {},
                    }
                }
            },
            _ => {},
        }
    }
    // Permission prompts: each to the call it was about, the latest one asked before it.
    for (prompt, _answered) in prompts {
        let call = trace.items.iter().enumerate().rev().find_map(|(row, item)| match item {
            Item::Call { id, tool, target, ask: None, .. } if asks_about(&prompt.detail, tool, target) => {
                let asked = calls.get(id).map(|(_, at)| *at).unwrap_or(0);
                (asked <= prompt.at).then_some(row)
            },
            _ => None,
        });
        match call {
            Some(row) => {
                if let Some(Item::Call { ask, state, .. }) = trace.items.get_mut(row) {
                    *ask = Some(if *state == State::Running { Ask::Waiting } else { Ask::Approved });
                }
            },
            // A prompt about a quiet call (an edit): that call gets its own row.
            None => {
                if let Some(row) = trace.items.iter().rposition(|item| matches!(item, Item::Files { state: State::Running, .. })) {
                    let (tool, target) = prompt_words(&prompt.detail);
                    trace.items.insert(row + 1, Item::Call {
                        id: format!("prompt-{}", prompt.at),
                        tool,
                        target,
                        description: None,
                        secs: None,
                        output: None,
                        state: State::Running,
                        ask: Some(Ask::Waiting),
                    });
                }
            },
        }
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
    trace.items.retain(|item| !matches!(item, Item::Call { id, ask: Some(Ask::Approved), state: State::Running, .. } if id.starts_with("prompt-")));
    if !live {
        for item in &mut trace.items {
            match item {
                // A prompt that waited when the run ended was never answered: it didn't run.
                Item::Call { ask: Some(ask @ Ask::Waiting), state, .. } => {
                    *ask = Ask::Denied;
                    *state = State::Stopped;
                },
                Item::Call { state, .. } | Item::Files { state, .. } if *state == State::Running => *state = State::Stopped,
                _ => {},
            }
        }
    }
    // Live, with the agent's answer still to come: it thinks.
    if live && waiting_on_agent && !trace.items.iter().any(|item| item.state() == State::Running && !matches!(item, Item::Plan { .. })) {
        trace.items.push(Item::Thinking { secs: input_at.map(|since| time::now_secs().saturating_sub(since)), text: String::new(), state: State::Running });
    }
    trace
}

/// Reads a run's trace from its transcripts (in order) and its session file. Empty when it has
/// no transcript Loomfox can read.
pub fn read_run(transcripts: &[PathBuf], session_file: &Path, live: bool) -> Trace {
    let prompts = crate::read_regular(session_file).map(|text| prompts(&text)).unwrap_or_default();
    let mut text = String::new();
    for path in transcripts {
        if let Some(more) = crate::read_regular(path) {
            text.push_str(&more);
            if !text.ends_with('\n') {
                text.push('\n');
            }
        }
    }
    read(&text, &prompts, live)
}

/// Re-reads a run's trace only when its files changed size (the app reads live runs every
/// second).
#[derive(Default)]
pub struct Cache {
    known: HashMap<PathBuf, (Vec<u64>, bool, Trace)>,
}

impl Cache {
    pub fn read(&mut self, transcripts: &[PathBuf], session_file: &Path, live: bool) -> Trace {
        let sizes: Vec<u64> = std::iter::once(session_file)
            .chain(transcripts.iter().map(PathBuf::as_path))
            .map(|path| std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0))
            .collect();
        if let Some((known, was_live, trace)) = self.known.get(session_file)
            && *known == sizes
            && *was_live == live
            // A live trace's thinking clock moves without the files changing.
            && !trace.items.iter().any(|item| matches!(item, Item::Thinking { state: State::Running, .. }))
        {
            return trace.clone();
        }
        let trace = read_run(transcripts, session_file, live);
        self.known.insert(session_file.to_path_buf(), (sizes, live, trace.clone()));
        trace
    }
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
    let keys: &[&str] = match tool {
        "Bash" => &["command"],
        "WebSearch" => &["query"],
        _ => &["file_path", "notebook_path", "path", "pattern", "url", "query", "command", "description", "prompt"],
    };
    let text = keys.iter().find_map(|key| text_of(input, key)).unwrap_or_default();
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    match line.char_indices().nth(400) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    }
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

/// The last `n` lines of `text`, without trailing blank lines.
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

/// Whether a prompt ("Allow Bash: rm -rf dist?") asks about this call.
fn asks_about(detail: &str, tool: &str, target: &str) -> bool {
    let (asked_tool, asked) = prompt_words(detail);
    if asked_tool != tool {
        return false;
    }
    // The hook cut what it shows at 80 characters.
    let asked = asked.trim_end_matches('…');
    asked.is_empty() || target.starts_with(asked)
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
    fn a_run_that_ended_mid_command_stopped_it() {
        let text = lines(&[prompt(0, "go"), bash(2, "t1", "sleep 100")]);
        assert_eq!(read(&text, &[], false).items[0].state(), State::Stopped);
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
        assert_eq!(trace.items, [
            Item::Files { verb: FilesVerb::Read, targets: vec!["src/cart.ts".into(), "balance".into()], state: State::Done },
            Item::Files { verb: FilesVerb::Edit, targets: vec!["src/cart.ts".into()], state: State::Done },
        ]);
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

    #[test]
    fn a_command_you_were_asked_about_waits_then_says_what_you_answered() {
        let session = lines(&[status(2, "working", "PreToolUse"), status(2, "needs_you", "Allow Bash: rm -rf dist?")]);
        let asked = prompts(&session);
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].1, None, "still waiting");
        let text = lines(&[prompt(0, "clean"), bash(1, "t1", "rm -rf dist")]);
        let trace = read(&text, &asked, true);
        assert_eq!(trace.waiting(), Some(("Bash", "rm -rf dist")));
        assert!(trace.items[0].open());

        let answered = prompts(&lines(&[status(2, "needs_you", "Allow Bash: rm -rf dist?"), status(9, "working", "PostToolUse")]));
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
        let first = cache.read(std::slice::from_ref(&transcript), &session, true);
        assert_eq!(first.items[0].state(), State::Running);
        std::fs::write(&transcript, format!("{}\n{}\n", bash(1, "t1", "cargo test"), result(5, "t1", "ok", false))).unwrap();
        let second = cache.read(std::slice::from_ref(&transcript), &session, true);
        assert_eq!(second.items[0].state(), State::Done);
    }
}
