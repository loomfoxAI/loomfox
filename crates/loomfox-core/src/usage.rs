//! What foxes' agent sessions cost: tokens from Claude Code's transcripts, priced with
//! `pricing.toml`, filed in `companies/{c}/usage/{yyyy-mm}.jsonl`.
//!
//! A session file (`projects/{p}/sessions/{id}.jsonl`) starts with who runs it (the fox and the
//! agent); Claude Code's hook adds a `transcript` record naming its transcript. Each assistant
//! message in a transcript carries `message.usage` and `message.model`. Claude Code writes several
//! lines for one message, each with the same usage, so messages are counted once by
//! `message.id`. A subagent's transcript (`{transcript}/subagents/*.jsonl`) counts toward the
//! session that started it.
//!
//! The month file has one line per session, model and day (of the month, in UTC like the month):
//!
//! ```text
//! {"fox":"wren","session":"1764…","agent":"claude","model":"claude-opus-5-5","day":4,
//!  "input":1200,"output":5400,"cache_write":30000,"cache_read":410000,"usd":0.31}
//! ```
//!
//! Lines written before lines named their day have no `day`.
//!
//! `usd` is null for a model `pricing.toml` doesn't list (unpriced). The file is rebuilt from the
//! transcripts, so it is the same however often it is written; [`Scanner`] re-reads only
//! transcripts that changed and writes only a month whose lines changed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::time;

const PRICING: &str = include_str!("../pricing.toml");

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct Rates {
    pub input: f64,
    pub cache_write_5m: f64,
    pub cache_write_1h: f64,
    pub cache_read: f64,
    pub output: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct LongRates {
    /// Prompt tokens above which these rates apply.
    pub over: u64,
    #[serde(flatten)]
    pub rates: Rates,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ModelPrice {
    pub name: String,
    #[serde(rename = "match")]
    pub ids: Vec<String>,
    pub since: String,
    #[serde(flatten)]
    pub rates: Rates,
    #[serde(default)]
    pub long: Option<LongRates>,
}

#[derive(Debug, Deserialize)]
struct PricingFile {
    model: Vec<ModelPrice>,
}

/// The prices in `pricing.toml`.
pub fn prices() -> &'static [ModelPrice] {
    static PRICES: std::sync::OnceLock<Vec<ModelPrice>> = std::sync::OnceLock::new();
    PRICES.get_or_init(|| toml::from_str::<PricingFile>(PRICING).map(|file| file.model).unwrap_or_default())
}

/// Whether `id` is `entry`, or `entry` plus a `-YYYYMMDD` snapshot date or a `[…]` suffix.
fn id_matches(id: &str, entry: &str) -> bool {
    let Some(rest) = id.strip_prefix(entry) else { return false };
    let rest = rest.split('[').next().unwrap_or("");
    rest.is_empty() || (rest.len() == 9 && rest.starts_with('-') && rest[1..].chars().all(|ch| ch.is_ascii_digit()))
}

/// The price of `model`, if `pricing.toml` lists it.
pub fn price(model: &str) -> Option<&'static ModelPrice> {
    prices().iter().find(|price| price.ids.iter().any(|entry| id_matches(model, entry)))
}

/// Tokens of one message, or summed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }

    fn add(&mut self, other: &Tokens) {
        self.input += other.input;
        self.output += other.output;
        self.cache_write_5m += other.cache_write_5m;
        self.cache_write_1h += other.cache_write_1h;
        self.cache_read += other.cache_read;
    }

    fn prompt(&self) -> u64 {
        self.input + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }
}

/// Dollars for one message's tokens, or None when the model is unpriced.
pub fn cost(model: &str, tokens: &Tokens) -> Option<f64> {
    let price = price(model)?;
    let rates = match price.long {
        Some(long) if tokens.prompt() > long.over => long.rates,
        _ => price.rates,
    };
    let per = |count: u64, rate: f64| count as f64 * rate / 1_000_000.0;
    Some(
        per(tokens.input, rates.input)
            + per(tokens.cache_write_5m, rates.cache_write_5m)
            + per(tokens.cache_write_1h, rates.cache_write_1h)
            + per(tokens.cache_read, rates.cache_read)
            + per(tokens.output, rates.output),
    )
}

/// One assistant message from a transcript.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: String,
    pub model: String,
    pub at: u64,
    pub tokens: Tokens,
}

fn number(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// The assistant messages of a Claude Code transcript, each once (the last line for an id wins).
pub fn read_transcript(text: &str) -> Vec<Message> {
    let mut by_id: BTreeMap<String, Message> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        let Some(message) = value.get("message") else { continue };
        let Some(usage) = message.get("usage") else { continue };
        let model = message.get("model").and_then(Value::as_str).unwrap_or("");
        // Claude Code's own placeholder for messages it made up, not a model.
        if model.is_empty() || model == "<synthetic>" {
            continue;
        }
        let id = message
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| value.get("uuid").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| format!("line-{}", order.len()));
        let (write_5m, write_1h) = match usage.get("cache_creation") {
            Some(split) if split.is_object() => {
                (number(split, "ephemeral_5m_input_tokens"), number(split, "ephemeral_1h_input_tokens"))
            },
            _ => (number(usage, "cache_creation_input_tokens"), 0),
        };
        let tokens = Tokens {
            input: number(usage, "input_tokens"),
            output: number(usage, "output_tokens"),
            cache_write_5m: write_5m,
            cache_write_1h: write_1h,
            cache_read: number(usage, "cache_read_input_tokens"),
        };
        let at = value.get("timestamp").and_then(Value::as_str).and_then(time::parse_rfc3339).unwrap_or(0);
        if !by_id.contains_key(&id) {
            order.push(id.clone());
        }
        by_id.insert(id.clone(), Message { id, model: model.to_string(), at, tokens });
    }
    order.into_iter().filter_map(|id| by_id.remove(&id)).collect()
}

/// One tool call an agent made, from its Claude Code transcript.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub at: u64,
    /// The tool's name as the agent calls it: `Read`, `Edit`, `Bash`, …
    pub tool: String,
    /// What it was about, in a line: its file, command, URL or pattern.
    pub target: Option<String>,
    /// The file it changed, for `Edit`, `MultiEdit`, `Write` and `NotebookEdit`.
    pub file: Option<String>,
    /// Lines it wrote: an edit's new lines less its old ones, a write's lines.
    pub added: usize,
}

/// What a session's agent did, from its transcripts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Steps {
    /// Its tool calls, oldest first, each once.
    pub calls: Vec<Step>,
    /// Its latest words, first line, when they came after its last tool call.
    pub said: Option<String>,
}

/// The tool calls in a Claude Code transcript, each once (by its id), and what the agent said
/// after the last. Side chains (a sub-agent's work) are left out.
pub fn read_steps(text: &str) -> Steps {
    let mut steps = Steps::default();
    let mut seen: HashSet<String> = HashSet::new();
    for line in text.lines() {
        // Most lines are tool results and user turns: skip them before parsing.
        if !line.contains("\"assistant\"") {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        if value.get("type").and_then(Value::as_str) != Some("assistant") || value.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(content) = value.pointer("/message/content").and_then(Value::as_array) else { continue };
        let at = value.get("timestamp").and_then(Value::as_str).and_then(time::parse_rfc3339).unwrap_or(0);
        for item in content {
            match item.get("type").and_then(Value::as_str) {
                Some("tool_use") => {
                    let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
                    if !id.is_empty() && !seen.insert(id.to_string()) {
                        continue;
                    }
                    let tool = item.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                    let input = item.get("input").unwrap_or(&Value::Null);
                    let text_of = |key: &str| input.get(key).and_then(Value::as_str).filter(|text| !text.trim().is_empty());
                    let lines = |key: &str| text_of(key).map(|text| text.lines().count()).unwrap_or(0);
                    let target = ["file_path", "notebook_path", "path", "command", "url", "pattern", "query", "description"]
                        .iter()
                        .find_map(|key| text_of(key))
                        // Long enough for a whole path, so the app can show it inside the worktree.
                        .map(|text| one_line(text, 400));
                    let (file, added) = match tool.as_str() {
                        "Edit" => (text_of("file_path"), lines("new_string").saturating_sub(lines("old_string"))),
                        "MultiEdit" => {
                            let edits = input.get("edits").and_then(Value::as_array).cloned().unwrap_or_default();
                            let count = |edit: &Value, key: &str| edit.get(key).and_then(Value::as_str).map(|text| text.lines().count()).unwrap_or(0);
                            (text_of("file_path"), edits.iter().map(|edit| count(edit, "new_string").saturating_sub(count(edit, "old_string"))).sum())
                        },
                        "Write" => (text_of("file_path"), lines("content")),
                        "NotebookEdit" => (text_of("notebook_path"), lines("new_source")),
                        _ => (None, 0),
                    };
                    steps.calls.push(Step { at, tool, target, file: file.map(str::to_string), added });
                    steps.said = None;
                },
                Some("text") => {
                    if let Some(text) = item.get("text").and_then(Value::as_str).filter(|text| !text.trim().is_empty()) {
                        steps.said = Some(one_line(text, 120));
                    }
                },
                _ => {},
            }
        }
    }
    steps
}

/// The first non-empty line of `text`, at most `max` characters (then "…").
fn one_line(text: &str, max: usize) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    match line.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    }
}

/// What `session`'s agent did, from every transcript it names, in order. Empty for agents that
/// keep none Loomfox can read (Codex, Devin).
pub fn session_steps(session: &Session) -> Steps {
    let mut steps = Steps::default();
    for path in &session.transcripts {
        let Some(text) = crate::read_regular(path) else { continue };
        let more = read_steps(&text);
        if !more.calls.is_empty() || more.said.is_some() {
            steps.said = more.said.or(if more.calls.is_empty() { steps.said } else { None });
        }
        steps.calls.extend(more.calls);
    }
    steps
}

/// A Loomfox session, from its session file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// The session file's name without `.jsonl`.
    pub id: String,
    pub file: PathBuf,
    pub project: String,
    pub fox: Option<String>,
    /// The folder it runs in.
    pub worktree: Option<PathBuf>,
    /// `claude`, `codex`, `shell`, …
    pub agent: String,
    pub task: Option<String>,
    pub started: u64,
    /// When it last reported anything.
    pub last: u64,
    pub exited: bool,
    /// The program's exit code, once it exited; `None` after a signal (closing its tab) or
    /// while it runs.
    pub exit_code: Option<i32>,
    /// How it ended, as its exit line says ([`crate::run_end::How::word`]): `closed` (by you),
    /// `host_lost`, `folder_gone`, ...; None when the line doesn't say.
    pub exit_how: Option<String>,
    /// You ended it on purpose (closed its tab, or dismissed it), and no work came after.
    pub closed: bool,
    /// The last status its hooks reported (`working`, `needs_you`, …).
    pub status: Option<String>,
    pub detail: Option<String>,
    /// When its current (or last) turn began: the prompt that started it (`UserPromptSubmit`),
    /// or the first `working` after its agent was at its prompt. A question asked mid-turn
    /// doesn't start a new one. None before any turn.
    pub turn_started: Option<u64>,
    /// When its last turn ended: its last `ready` (Claude Code's Stop) or `failed`. Kept across a
    /// resume, so a run lost with the host after it finished still ended then.
    pub turn_ended: Option<u64>,
    pub transcripts: Vec<PathBuf>,
    /// The agent's conversation id: chosen at launch (Claude Code), or as the agent reported it
    /// (Codex's `thread-id`).
    pub conversation: Option<String>,
    /// It stopped at its agent's folder-trust question and did no work after (when it asked).
    pub trust_stop: Option<u64>,
}

impl Session {
    /// How long it ran, in seconds: to the end of its last turn, unless it is (or was cut off)
    /// mid-turn, then to its last report. A session's last report can be much later than its
    /// work (it closed, or the host went, long after its turn ended).
    pub fn ran_for(&self) -> u64 {
        let mid_turn = matches!(self.status.as_deref(), Some("working") | Some("needs_you"));
        let end = match self.turn_ended {
            Some(ended) if !mid_turn => ended,
            _ => self.last,
        };
        end.saturating_sub(self.started)
    }

    /// How a run that isn't live any more ended, from its reconciled exit line ([`crate::run_end`]):
    /// "failed (exit N)" for a non-zero exit, "failed" when its agent said the turn failed,
    /// "closed by you" when you closed it (the `closed` mark, or an exit line saying so),
    /// "stopped" when a signal ended it mid-turn, "interrupted" when
    /// it went with the host or its folder, "completed" after a clean exit or a finished turn, else
    /// "ended" (no exit line yet: never "blocked" on a question nobody is left to ask).
    pub fn outcome(&self) -> String {
        // A program that had failed before you closed its tab (or dismissed it) keeps saying so:
        // the closed exit line keeps the failed one's code.
        if let Some(code) = self.exit_code.filter(|code| *code != 0) {
            return format!("failed (exit {code})");
        }
        if self.closed || (self.exited && self.exit_how.as_deref() == Some("closed")) {
            return "closed by you".to_string();
        }
        let status = self.status.as_deref();
        match self.exit_code {
            _ if status == Some("failed") => return "failed".to_string(),
            _ => {},
        }
        let turn_ended = matches!(status, Some("ready") | Some("idle"));
        match (self.exited, self.exit_how.as_deref()) {
            (false, _) => "ended",
            (true, Some("host_lost") | Some("folder_gone") | Some("spawn_failed")) if !turn_ended => "interrupted",
            (true, _) if self.exit_code.is_none() && matches!(status, Some("working") | Some("needs_you")) => "stopped",
            (true, _) => "completed",
        }
        .to_string()
    }

    /// Why a run that failed stopped, in plain words, never a raw status: at its agent's
    /// folder-trust question ([`TRUST_STOP`]); else the last error its agent wrote; else that it
    /// exited before saying why. None for a run that didn't fail.
    pub fn failure(&self) -> Option<String> {
        if !self.exited {
            return None;
        }
        let agent = agent_words(&self.agent);
        if self.trust_stop.is_some() && !(self.closed && self.exit_code.is_none_or(|code| code == 0)) {
            return Some(format!("Stopped at {agent}'s folder-trust question: this folder wasn't allowed yet."));
        }
        let code = self.exit_code.filter(|code| *code != 0)?;
        if let Some(line) = last_error_line(&self.transcripts) {
            return Some(line);
        }
        Some(format!("{agent} exited with code {code} before saying why."))
    }
}

/// What a run's failure says when it stopped at its agent's folder-trust question (the start).
pub const TRUST_STOP: &str = "Stopped at";

/// An agent id as you know it: "Claude Code" for `claude`, "Codex" for `codex`.
pub fn agent_words(agent: &str) -> String {
    match agent {
        "claude" | "" => "Claude Code".into(),
        "codex" => "Codex".into(),
        "gemini" => "Gemini CLI".into(),
        other => {
            let mut chars = other.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        },
    }
}

/// Whether a status detail says the agent is at its folder-trust question (Claude Code's or
/// Codex's, as the session host words them).
pub fn is_trust_detail(detail: &str) -> bool {
    detail.contains("asks you to trust this folder")
}

/// The last error the agent's transcripts record: an API error it showed, or an `error` line,
/// as one line. Only the end of each file is read.
fn last_error_line(transcripts: &[PathBuf]) -> Option<String> {
    const TAIL: u64 = 256 << 10;
    for path in transcripts.iter().rev() {
        let Ok(mut file) = std::fs::File::open(path) else { continue };
        let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        use std::io::{Read, Seek};
        let _ = file.seek(std::io::SeekFrom::Start(len.saturating_sub(TAIL)));
        let mut text = String::new();
        if file.take(TAIL).read_to_string(&mut text).is_err() {
            continue;
        }
        for line in text.lines().rev() {
            let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
            let said = if value.get("isApiErrorMessage").and_then(Value::as_bool) == Some(true) {
                value["message"]["content"].as_array().and_then(|parts| parts.iter().find_map(|part| part["text"].as_str())).map(str::to_string)
            } else if value.get("type").and_then(Value::as_str) == Some("error") {
                value["message"].as_str().or_else(|| value["error"].as_str()).map(str::to_string)
            } else {
                None
            };
            if let Some(line) = said.as_deref().and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty())) {
                return Some(line.chars().take(200).collect());
            }
        }
    }
    None
}

/// Reads a session file.
pub fn read_session(file: &Path, project: &str) -> Option<Session> {
    let text = crate::read_regular(file)?;
    let mut session = Session {
        id: file.file_stem()?.to_string_lossy().to_string(),
        file: file.to_path_buf(),
        project: project.to_string(),
        ..Session::default()
    };
    let mut started = false;
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        let at = value.get("ts").and_then(Value::as_str).and_then(time::parse_rfc3339).unwrap_or(0);
        let str_of = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        // Loomfox changed the task it belongs to (a task deleted, or brought back): not news from
        // the session, so it doesn't count as its last word.
        if value.get("event").and_then(Value::as_str) == Some("relinked") {
            session.task = str_of("task");
            continue;
        }
        session.last = session.last.max(at);
        match value.get("event").and_then(Value::as_str) {
            Some("start") => {
                started = true;
                session.started = at;
                session.fox = str_of("fox");
                session.agent = str_of("agent").unwrap_or_default();
                session.task = str_of("task");
                session.worktree = str_of("worktree").map(PathBuf::from);
                session.conversation = str_of("conversation").filter(|id| crate::agents::valid_conversation_id(id));
            },
            Some("conversation") => {
                session.conversation = str_of("id").filter(|id| crate::agents::valid_conversation_id(id)).or(session.conversation.take());
            },
            Some("status") => {
                let before = session.status.take();
                session.status = str_of("status");
                // "trust answered" (older hosts marked the prompt answered by Loomfox's own typing)
                // says nothing to you: what it said before stands.
                let detail = str_of("detail");
                if detail.as_deref() == Some("trust answered") {
                    session.status = before;
                    continue;
                }
                session.detail = detail;
                match (session.status.as_deref(), session.detail.as_deref()) {
                    (Some("needs_you"), Some(detail)) if is_trust_detail(detail) => session.trust_stop = Some(at),
                    (Some("working"), _) => session.trust_stop = None,
                    _ => {},
                }
                let prompt = session.detail.as_deref() == Some("UserPromptSubmit");
                let at_prompt = !matches!(before.as_deref(), Some("working") | Some("needs_you"));
                if session.status.as_deref() == Some("working") && (prompt || at_prompt) {
                    session.turn_started = Some(at);
                }
                if matches!(session.status.as_deref(), Some("ready") | Some("failed")) {
                    session.turn_ended = Some(at);
                }
                // Work after you closed it (you wrote to it again) opens it again; a hook's last
                // word as it goes down doesn't.
                if matches!(session.status.as_deref(), Some("working") | Some("needs_you")) {
                    session.closed = false;
                }
            },
            Some("closed") => session.closed = true,
            // Started again in its place after the host went: the exit before doesn't count,
            // and what it said before is over.
            Some("resumed" | "restarted") => {
                session.exited = false;
                session.exit_code = None;
                session.exit_how = None;
                session.status = None;
                session.detail = None;
                session.turn_started = None;
                session.trust_stop = None;
            },
            Some("transcript") => {
                if let Some(path) = str_of("path").map(PathBuf::from)
                    && !session.transcripts.contains(&path)
                {
                    session.transcripts.push(path);
                }
            },
            Some("exit") => {
                session.exited = true;
                session.exit_code = value.get("code").and_then(Value::as_i64).and_then(|code| i32::try_from(code).ok());
                session.exit_how = str_of("how");
                // An exit Loomfox recorded as closed by you is the same mark.
                if session.exit_how.as_deref() == Some("closed") {
                    session.closed = true;
                }
            },
            _ => {},
        }
    }
    started.then_some(session)
}

/// Whether you closed the session in `file` (its tab, or dismissed it) with no work after: an
/// app that starts doesn't bring it back as a tab.
pub fn closed_by_you(file: &Path) -> bool {
    read_session(file, "").is_some_and(|session| session.closed)
}

/// Every session of the company's projects, and of runs woken in a channel's own folder (a
/// channel with no project: project empty).
pub fn sessions(company: &Path) -> Vec<Session> {
    let mut out = Vec::new();
    let channels = crate::subdirs(&crate::channel::root(company)).into_iter().map(|(_, path)| (String::new(), path));
    for (project, path) in crate::subdirs(&company.join("projects")).into_iter().chain(channels) {
        for entry in crate::list_dir(&path.join("sessions")) {
            if !entry.is_dir
                && entry.name.ends_with(".jsonl")
                && let Some(session) = read_session(&entry.path, &project)
            {
                out.push(session);
            }
        }
    }
    out.sort_by_key(|session| session.started);
    out
}

/// [`sessions`], and the runs of your direct messages to each bot (kept in its DM folder,
/// `direct/{bot}/sessions`, project empty): what spend, budgets and `loomfox usage` count.
pub fn spend_sessions(company: &Path) -> Vec<Session> {
    let mut out = sessions(company);
    out.extend(direct_sessions(company));
    out.sort_by_key(|session| session.started);
    out
}

/// The sessions of the runs of your direct messages, to every bot, oldest first: what a direct
/// message shows of its bot's work.
pub fn direct_sessions(company: &Path) -> Vec<Session> {
    let mut out = Vec::new();
    for (_, dir) in crate::subdirs(&company.join("direct")) {
        for entry in crate::list_dir(&dir.join("sessions")) {
            if !entry.is_dir
                && entry.name.ends_with(".jsonl")
                && let Some(session) = read_session(&entry.path, "")
            {
                out.push(session);
            }
        }
    }
    out.sort_by_key(|session| session.started);
    out
}

/// One line of a month file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Line {
    #[serde(default)]
    pub fox: Option<String>,
    pub session: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub agent: String,
    pub model: String,
    /// The day of the month its messages were sent; None in lines written before lines named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<u32>,
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    /// None: the model is unpriced.
    pub usd: Option<f64>,
}

impl Line {
    pub fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_write + self.cache_read
    }
}

pub fn dir(company: &Path) -> PathBuf {
    company.join("usage")
}

pub fn month_file(company: &Path, month: &str) -> PathBuf {
    dir(company).join(format!("{month}.jsonl"))
}

/// A month file's lines (none when it is missing).
pub fn read_month(company: &Path, month: &str) -> Vec<Line> {
    crate::read_regular(&month_file(company, month))
        .map(|text| text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect())
        .unwrap_or_default()
}

/// This month, as the files name it.
pub fn this_month() -> String {
    time::month_of(time::now_secs())
}

/// Each fox's dollars in `month`, from the month file.
pub fn spend_by_fox(company: &Path, month: &str) -> HashMap<String, f64> {
    let mut out = HashMap::new();
    for line in read_month(company, month) {
        if let (Some(fox), Some(usd)) = (line.fox, line.usd) {
            *out.entry(fox).or_insert(0.0) += usd;
        }
    }
    out
}

/// Each session's dollars in `month`.
pub fn spend_by_session(company: &Path, month: &str) -> HashMap<String, f64> {
    let mut out = HashMap::new();
    for line in read_month(company, month) {
        *out.entry(line.session).or_insert(0.0) += line.usd.unwrap_or(0.0);
    }
    out
}

/// What one project cost in a month.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectSpend {
    pub usd: f64,
    /// By fox; None for sessions of your own.
    pub by_fox: HashMap<Option<String>, f64>,
}

/// Each project's dollars in `month`, by the project's folder name. Every line names its
/// session's project; lines written before that (no project) count toward none.
pub fn spend_by_project(company: &Path, month: &str) -> HashMap<String, ProjectSpend> {
    let mut out: HashMap<String, ProjectSpend> = HashMap::new();
    for line in read_month(company, month) {
        let Some(usd) = line.usd else { continue };
        if line.project.is_empty() {
            continue;
        }
        let project = out.entry(line.project).or_default();
        project.usd += usd;
        *project.by_fox.entry(line.fox).or_insert(0.0) += usd;
    }
    out
}

/// The day of the month of seconds since the Unix epoch, in UTC like [`time::month_of`].
pub fn day_of(secs: u64) -> u32 {
    time::civil(secs).0.get(8..10).and_then(|day| day.parse().ok()).unwrap_or(1)
}

/// The months that have a month file, newest first.
pub fn months(company: &Path) -> Vec<String> {
    let mut out: Vec<String> = crate::list_dir(&dir(company))
        .into_iter()
        .filter(|entry| !entry.is_dir)
        .filter_map(|entry| entry.name.strip_suffix(".jsonl").map(str::to_string))
        .filter(|month| month.len() == 7 && month.as_bytes()[4] == b'-' && month.get(5..7).is_some_and(|m| m.parse::<u32>().is_ok()))
        .collect();
    out.sort_unstable_by(|a, b| b.cmp(a));
    out
}

/// A bot's (or your own) dollars and runs in a month.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FoxMonth {
    pub usd: f64,
    pub runs: usize,
    /// Model tokens, priced or not.
    pub tokens: u64,
}

/// One agent session's dollars in a month.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunSpend {
    pub session: String,
    /// None for a session of your own.
    pub fox: Option<String>,
    pub project: String,
    pub agent: String,
    /// The task it ran (its key), and how it ended once it did ([`Session::outcome`]), from its
    /// session file.
    pub task: Option<String>,
    pub outcome: Option<String>,
    /// That task's short id (`KIT-9`) and title, from the project's task file.
    pub task_id: Option<String>,
    pub title: Option<String>,
    /// Where it ran, from where its session file is; None when the file wasn't found.
    pub place: Option<RunPlace>,
    pub usd: f64,
}

/// Where a run's session ran: a project, a channel's own folder (a reply in a channel with no
/// project) or your direct messages with a bot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunPlace {
    Project,
    /// The channel's name, without its `#`.
    Channel(String),
    /// The bot's id.
    Direct(String),
}

impl RunPlace {
    /// Where the session in `file` ran, from the folder it is kept in:
    /// `channels/{name}/sessions/…` or `direct/{bot}/sessions/…`; anything else is a project's.
    pub fn of(file: &Path) -> Self {
        let mut up = file.ancestors().skip(2);
        let (Some(owner), Some(kind)) = (up.next(), up.next()) else { return Self::Project };
        let name = owner.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        match kind.file_name().and_then(|kind| kind.to_str()) {
            Some("channels") if !name.is_empty() => Self::Channel(name),
            Some("direct") if !name.is_empty() => Self::Direct(name),
            _ => Self::Project,
        }
    }
}

/// What a company's month cost, as the Spend page shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonthReport {
    /// `yyyy-mm`.
    pub month: String,
    pub usd: f64,
    /// Every token, and those read from the cache.
    pub tokens: u64,
    pub cache_read: u64,
    /// Agent sessions with usage in the month.
    pub runs: usize,
    /// Dollars by day: `by_day[0]` is the 1st. As long as the month.
    pub by_day: Vec<f64>,
    /// Dollars of lines that name no day (written before lines did).
    pub undated: f64,
    pub by_fox: HashMap<String, FoxMonth>,
    /// Your own sessions.
    pub yours: FoxMonth,
    /// (project folder, dollars), most first. Lines that name no project are in `no_project`.
    pub by_project: Vec<(String, f64)>,
    /// Dollars of lines that name no project: runs in a channel's own folder, your direct
    /// messages, and lines written before lines named a project. With `by_project`, adds up to
    /// `usd`.
    pub no_project: f64,
    /// (the model's name in `pricing.toml`, else its id; dollars), most first.
    pub by_model: Vec<(String, f64)>,
    /// Tokens of models `pricing.toml` doesn't list: no dollars for them.
    pub unpriced_tokens: u64,
    /// Every run with its dollars, most first.
    pub top_runs: Vec<RunSpend>,
}

fn most_first(map: HashMap<String, f64>) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = map.into_iter().collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

/// `month`'s spend from its month file, split by day, bot, project, model and run. `sessions`
/// (from [`spend_sessions`]) name each run's task and outcome.
pub fn month_report(company: &Path, month: &str, sessions: &[Session]) -> MonthReport {
    let mut report =
        MonthReport { month: month.to_string(), by_day: vec![0.0; days_in_month(month)], ..MonthReport::default() };
    let mut projects: HashMap<String, f64> = HashMap::new();
    let mut models: HashMap<String, f64> = HashMap::new();
    let mut runs: HashMap<String, RunSpend> = HashMap::new();
    let mut run_tokens: HashMap<String, u64> = HashMap::new();
    for line in read_month(company, month) {
        report.tokens += line.tokens();
        *run_tokens.entry(line.session.clone()).or_insert(0) += line.tokens();
        report.cache_read += line.cache_read;
        let run = runs.entry(line.session.clone()).or_insert_with(|| RunSpend {
            session: line.session.clone(),
            fox: line.fox.clone(),
            project: line.project.clone(),
            agent: line.agent.clone(),
            ..RunSpend::default()
        });
        let Some(usd) = line.usd else {
            report.unpriced_tokens += line.tokens();
            continue;
        };
        run.usd += usd;
        report.usd += usd;
        match line.day.and_then(|day| report.by_day.get_mut(day.checked_sub(1)? as usize)) {
            Some(slot) => *slot += usd,
            None => report.undated += usd,
        }
        if line.project.is_empty() {
            report.no_project += usd;
        } else {
            *projects.entry(line.project.clone()).or_insert(0.0) += usd;
        }
        let model = price(&line.model).map(|price| price.name.clone()).unwrap_or(line.model);
        *models.entry(model).or_insert(0.0) += usd;
    }
    report.runs = runs.len();
    for run in runs.values() {
        let slot = match &run.fox {
            Some(fox) => report.by_fox.entry(fox.clone()).or_default(),
            None => &mut report.yours,
        };
        slot.usd += run.usd;
        slot.runs += 1;
        slot.tokens += run_tokens.get(&run.session).copied().unwrap_or(0);
    }
    report.by_project = most_first(projects);
    report.by_model = most_first(models);
    let mut top: Vec<RunSpend> = runs.into_values().collect();
    top.sort_by(|a, b| b.usd.total_cmp(&a.usd).then_with(|| a.session.cmp(&b.session)));
    let mut tasks: HashMap<String, Vec<crate::task::Task>> = HashMap::new();
    for run in &mut top {
        let Some(session) = sessions.iter().find(|session| session.id == run.session && session.project == run.project)
        else {
            continue;
        };
        run.task = session.task.clone();
        run.outcome = session.exited.then(|| session.outcome());
        run.place = Some(RunPlace::of(&session.file));
        let Some(key) = run.task.as_ref().filter(|_| !run.project.is_empty()) else { continue };
        let listed = tasks.entry(run.project.clone()).or_insert_with(|| {
            let project = crate::Project::open(company.join("projects").join(&run.project));
            crate::task::list(&project, &[], &|fox| fox.to_string())
        });
        if let Some(task) = listed.iter().find(|task| &task.key == key) {
            run.task_id = task.id.clone();
            run.title = Some(task.title.clone());
        }
    }
    report.top_runs = top;
    report
}

/// A CSV cell: quoted when it holds a comma, quote or line break, and with a leading `'` when
/// a spreadsheet would read it as a formula.
fn csv_cell(text: &str) -> String {
    let text = if text.starts_with(['=', '+', '-', '@']) { format!("'{text}") } else { text.to_string() };
    if text.contains([',', '"', '\n', '\r']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text }
}

/// `month`'s lines as CSV: a header, then one row per line of the month file.
pub fn month_csv(company: &Path, month: &str) -> String {
    let mut out = String::from("month,day,bot,project,session,agent,model,input,output,cache_write,cache_read,usd\n");
    for line in read_month(company, month) {
        let cells = [
            month.to_string(),
            line.day.map(|day| day.to_string()).unwrap_or_default(),
            line.fox.unwrap_or_default(),
            line.project,
            line.session,
            line.agent,
            line.model,
            line.input.to_string(),
            line.output.to_string(),
            line.cache_write.to_string(),
            line.cache_read.to_string(),
            line.usd.map(|usd| format!("{usd:.4}")).unwrap_or_default(),
        ];
        out.push_str(&cells.iter().map(|cell| csv_cell(cell)).collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    out
}

/// Each task's dollars over every month, by (project, task key), for the tasks whose runs
/// recorded usage: the sum [`task_runs`] gives, so None when a model is unpriced.
pub fn spend_by_task(company: &Path) -> HashMap<(String, String), Option<f64>> {
    let task_of: HashMap<String, (String, String)> = sessions(company)
        .into_iter()
        .filter(|session| session.agent != "shell")
        .filter_map(|session| Some((session.id, (session.project, session.task?))))
        .collect();
    let mut out: HashMap<(String, String), Option<f64>> = HashMap::new();
    for entry in crate::list_dir(&dir(company)) {
        let Some(month) = entry.name.strip_suffix(".jsonl") else { continue };
        for line in read_month(company, month) {
            let Some(task) = task_of.get(&line.session) else { continue };
            let sum = out.entry(task.clone()).or_insert(Some(0.0));
            *sum = match (*sum, line.usd) {
                (Some(sum), Some(usd)) => Some(sum + usd),
                _ => None,
            };
        }
    }
    out
}

/// One agent session that worked on a task, with what it cost where that was recorded.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub session: Session,
    /// Dollars over every month; None when nothing was recorded or a model is unpriced.
    pub usd: Option<f64>,
    /// Tokens: None when no usage was recorded for it.
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cached: Option<u64>,
}

/// The sessions that ran task `key` of project `project`, oldest first, with their usage.
pub fn task_runs(company: &Path, project: &str, key: &str) -> Vec<Run> {
    runs_where(company, |session| session.project == project && session.task.as_deref() == Some(key))
}

/// The agent sessions worker `fox` ran, newest first, with their usage.
pub fn fox_runs(company: &Path, fox: &str) -> Vec<Run> {
    let mut runs = runs_where(company, |session| session.fox.as_deref() == Some(fox));
    runs.reverse();
    runs
}

/// The agent sessions (not shells) that `keep` picks, oldest first, with their usage over every
/// month.
fn runs_where(company: &Path, keep: impl Fn(&Session) -> bool) -> Vec<Run> {
    let sessions: Vec<Session> =
        sessions(company).into_iter().filter(|session| session.agent != "shell" && keep(session)).collect();
    with_usage(company, sessions)
}

/// `sessions` with their usage over every month (for sessions already read).
pub fn with_usage(company: &Path, sessions: Vec<Session>) -> Vec<Run> {
    if sessions.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<Line> = Vec::new();
    for entry in crate::list_dir(&company.join("usage")) {
        if let Some(month) = entry.name.strip_suffix(".jsonl") {
            lines.extend(read_month(company, month));
        }
    }
    sessions
        .into_iter()
        .map(|session| {
            let mine: Vec<&Line> = lines.iter().filter(|line| line.session == session.id).collect();
            if mine.is_empty() {
                return Run { session, ..Run::default() };
            }
            let usd = mine.iter().try_fold(0.0, |sum, line| line.usd.map(|usd| sum + usd));
            Run {
                usd,
                input: Some(mine.iter().map(|line| line.input).sum()),
                output: Some(mine.iter().map(|line| line.output).sum()),
                cached: Some(mine.iter().map(|line| line.cache_read + line.cache_write).sum()),
                session,
            }
        })
        .collect()
}

/// What one worker's sessions cost in a month: by day, by agent and by task.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FoxCosts {
    /// Priced dollars.
    pub usd: f64,
    /// Dollars by the day (UTC) each session started, one per day of the month (index 0 is the
    /// 1st); a session started in an earlier month counts on the 1st.
    pub by_day: Vec<f64>,
    /// Most first.
    pub by_agent: Vec<AgentSpend>,
    /// Most first.
    pub by_task: Vec<TaskSpend>,
    /// Some usage was of a model with no price, so `usd` is short of it.
    pub unpriced: bool,
}

/// One agent's share of a worker's month.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentSpend {
    /// `claude`, `codex`, …; empty when the line didn't say.
    pub agent: String,
    /// The models it used, most used first.
    pub models: Vec<String>,
    pub tokens: u64,
    pub usd: f64,
}

/// One task's share of a worker's month; `task` None for sessions on no task (chats, memory).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskSpend {
    pub project: String,
    pub task: Option<String>,
    pub sessions: usize,
    pub usd: f64,
}

/// Worker `fox`'s usage in `month` (`2026-12`), from the month file and its session files.
pub fn fox_costs(company: &Path, fox: &str, month: &str) -> FoxCosts {
    let lines: Vec<Line> = read_month(company, month).into_iter().filter(|line| line.fox.as_deref() == Some(fox)).collect();
    let by_id: HashMap<String, Session> =
        spend_sessions(company).into_iter().map(|session| (session.id.clone(), session)).collect();
    let mut costs = FoxCosts { by_day: vec![0.0; days_in_month(month)], ..FoxCosts::default() };
    let mut agents: BTreeMap<String, (HashMap<String, u64>, u64, f64)> = BTreeMap::new();
    let mut tasks: BTreeMap<(String, Option<String>), (HashSet<String>, f64)> = BTreeMap::new();
    for line in &lines {
        let usd = line.usd.unwrap_or(0.0);
        costs.unpriced |= line.usd.is_none();
        costs.usd += usd;
        let session = by_id.get(&line.session);
        let day = session
            .map(|session| time::civil(session.started).0)
            .filter(|date| date.starts_with(month))
            .and_then(|date| date[8..10].parse::<usize>().ok())
            .unwrap_or(1);
        if let Some(slot) = costs.by_day.get_mut(day.saturating_sub(1)) {
            *slot += usd;
        }
        let agent = if line.agent.is_empty() { session.map(|s| s.agent.clone()).unwrap_or_default() } else { line.agent.clone() };
        let entry = agents.entry(agent).or_default();
        *entry.0.entry(line.model.clone()).or_default() += line.tokens();
        entry.1 += line.tokens();
        entry.2 += usd;
        let project = if line.project.is_empty() { session.map(|s| s.project.clone()).unwrap_or_default() } else { line.project.clone() };
        let task = tasks.entry((project, session.and_then(|s| s.task.clone()))).or_default();
        task.0.insert(line.session.clone());
        task.1 += usd;
    }
    costs.by_agent = agents
        .into_iter()
        .map(|(agent, (models, tokens, usd))| {
            let mut models: Vec<(String, u64)> = models.into_iter().filter(|(model, _)| !model.is_empty()).collect();
            models.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            AgentSpend { agent, models: models.into_iter().map(|(model, _)| model).collect(), tokens, usd }
        })
        .collect();
    costs.by_agent.sort_by(|a, b| b.usd.total_cmp(&a.usd));
    costs.by_task = tasks
        .into_iter()
        .map(|((project, task), (sessions, usd))| TaskSpend { project, task, sessions: sessions.len(), usd })
        .collect();
    costs.by_task.sort_by(|a, b| b.usd.total_cmp(&a.usd));
    costs
}

/// Each earlier month's dollars for worker `fox`, newest first, for the months before `month`
/// that have a usage file.
pub fn fox_past_months(company: &Path, fox: &str, month: &str) -> Vec<(String, f64)> {
    let mut months: Vec<String> = crate::list_dir(&dir(company))
        .into_iter()
        .filter_map(|entry| entry.name.strip_suffix(".jsonl").map(str::to_string))
        .filter(|name| name.as_str() < month)
        .collect();
    months.sort_by(|a, b| b.cmp(a));
    months.into_iter().map(|name| {
        let usd = spend_by_fox(company, &name).get(fox).copied().unwrap_or(0.0);
        (name, usd)
    }).collect()
}

/// How many days `month` (`2026-12`) has; 31 when it doesn't parse.
pub fn days_in_month(month: &str) -> usize {
    let (year, month) = month.split_once('-').unwrap_or_default();
    let (Ok(year), Ok(month)) = (year.parse::<u32>(), month.parse::<u32>()) else { return 31 };
    match month {
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `rows` as CSV: fields with a comma, quote or line break are quoted, quotes doubled.
pub fn to_csv(rows: &[Vec<String>]) -> String {
    let field = |text: &String| {
        // A spreadsheet runs a cell starting with one of these as a formula.
        let text = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{text}") } else { text.clone() };
        if text.contains([',', '"', '\n', '\r']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text }
    };
    rows.iter().map(|row| row.iter().map(field).collect::<Vec<_>>().join(",") + "\n").collect()
}

/// Re-reads transcripts only when their size or time changed.
#[derive(Default)]
pub struct Scanner {
    cache: HashMap<PathBuf, (u64, Option<SystemTime>, Vec<Message>)>,
}

impl Scanner {
    fn messages(&mut self, path: &Path) -> Vec<Message> {
        let Ok(meta) = std::fs::metadata(path) else { return Vec::new() };
        let key = (meta.len(), meta.modified().ok());
        if let Some((len, modified, messages)) = self.cache.get(path)
            && (*len, *modified) == key
        {
            return messages.clone();
        }
        let messages = std::fs::read_to_string(path).map(|text| read_transcript(&text)).unwrap_or_default();
        self.cache.insert(path.to_path_buf(), (key.0, key.1, messages.clone()));
        messages
    }

    /// A transcript and its subagents' transcripts.
    fn session_messages(&mut self, session: &Session) -> Vec<Message> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for transcript in &session.transcripts {
            let mut files = vec![transcript.clone()];
            let subagents = transcript.with_extension("").join("subagents");
            files.extend(
                crate::list_dir(&subagents)
                    .into_iter()
                    .filter(|entry| !entry.is_dir && entry.name.ends_with(".jsonl"))
                    .map(|entry| entry.path),
            );
            for file in files {
                for message in self.messages(&file) {
                    if seen.insert(message.id.clone()) {
                        out.push(message);
                    }
                }
            }
        }
        out
    }

    /// Every month's lines, from the company's sessions.
    pub fn scan(&mut self, company: &Path) -> BTreeMap<String, Vec<Line>> {
        let mut months: BTreeMap<String, BTreeMap<(String, String, u32), Line>> = BTreeMap::new();
        for session in spend_sessions(company) {
            for message in self.session_messages(&session) {
                let at = if message.at == 0 { session.started } else { message.at };
                let month = time::month_of(at);
                let day = day_of(at);
                let line = months
                    .entry(month)
                    .or_default()
                    .entry((session.id.clone(), message.model.clone(), day))
                    .or_insert(Line {
                        fox: session.fox.clone(),
                        session: session.id.clone(),
                        project: session.project.clone(),
                        agent: session.agent.clone(),
                        model: message.model.clone(),
                        day: Some(day),
                        usd: Some(0.0),
                        ..Line::default()
                    });
                let mut tokens = Tokens {
                    input: line.input,
                    output: line.output,
                    cache_write_5m: line.cache_write,
                    cache_write_1h: 0,
                    cache_read: line.cache_read,
                };
                tokens.add(&message.tokens);
                line.input = tokens.input;
                line.output = tokens.output;
                line.cache_write = tokens.cache_write_5m + tokens.cache_write_1h;
                line.cache_read = tokens.cache_read;
                line.usd = match (line.usd, cost(&message.model, &message.tokens)) {
                    (Some(sum), Some(usd)) => Some(sum + usd),
                    _ => None,
                };
            }
        }
        months
            .into_iter()
            .map(|(month, lines)| {
                let lines = lines
                    .into_values()
                    .map(|mut line| {
                        // Cents are enough, and keep the file the same between scans.
                        line.usd = line.usd.map(|usd| (usd * 10_000.0).round() / 10_000.0);
                        line
                    })
                    .collect();
                (month, lines)
            })
            .collect()
    }

    /// Scans and writes the month files that changed. Returns the months written.
    pub fn update(&mut self, company: &Path) -> Vec<String> {
        let mut written = Vec::new();
        for (month, lines) in self.scan(company) {
            let mut text = String::new();
            for line in &lines {
                text.push_str(&serde_json::to_string(line).unwrap_or_default());
                text.push('\n');
            }
            let path = month_file(company, &month);
            if crate::read_regular(&path).as_deref() == Some(text.as_str()) {
                continue;
            }
            if std::fs::create_dir_all(dir(company)).is_ok() && crate::write_atomic(&path, text.as_bytes()).is_ok() {
                written.push(month);
            }
        }
        written
    }
}

/// What happens when a fox's monthly budget runs out: `[budget] hard_stop` in `fox.toml`.
/// `true` (or none) pauses it, `false` lets it keep going, `"ask"` pauses it and asks you to
/// allow more spend. An older Loomfox reads `"ask"` as a pause.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnLimit {
    #[default]
    Pause,
    Ask,
    KeepGoing,
}

impl OnLimit {
    /// Pure flag/word parser behind [`Self::read`]: `false` keeps going, `"ask"` asks,
    /// everything else pauses (the safe side).
    pub(crate) fn read_flag(flag: Option<bool>, word: Option<&str>) -> Self {
        match (flag, word) {
            (Some(false), _) => Self::KeepGoing,
            (_, Some("ask")) => Self::Ask,
            _ => Self::Pause,
        }
    }

    /// `[budget] hard_stop`'s value: a bool for the old two, else a word. Anything else reads
    /// as a pause, the safe side.
    pub fn read(value: Option<&toml::Value>) -> Self {
        Self::read_flag(value.and_then(|v| v.as_bool()), value.and_then(|v| v.as_str()))
    }

    /// What `read` reads back as this.
    pub fn value(self) -> toml::Value {
        match self {
            Self::Pause => toml::Value::Boolean(true),
            Self::Ask => toml::Value::String("ask".into()),
            Self::KeepGoing => toml::Value::Boolean(false),
        }
    }

    /// The word the CLI prints.
    pub fn key(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Ask => "ask",
            Self::KeepGoing => "keep_going",
        }
    }
}

/// Whether a budget stops its fox: anything but keep going, once `used` reaches the limit and
/// this month's allowed extra (all in cents).
pub fn stops(on_limit: OnLimit, limit: u64, extra: u64, used: u64) -> bool {
    on_limit != OnLimit::KeepGoing && used >= limit.saturating_add(extra)
}

/// A fox's or the company's monthly budget, from `fox.toml` / `company.toml` `[budget]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BudgetSettings {
    pub monthly_usd: f64,
    pub soft_alert_pct: u64,
    pub on_limit: OnLimit,
    /// More spend you allowed past the limit this month (Allow once): `extra_usd` when
    /// `extra_month` is the month read for, else 0.
    pub extra_usd: f64,
}

impl BudgetSettings {
    /// Whether `spent` this month stops the fox.
    pub fn stops(&self, spent: f64) -> bool {
        stops(self.on_limit, cents(self.monthly_usd), cents(self.extra_usd), cents(spent))
    }
}

fn cents(usd: f64) -> u64 {
    (usd.max(0.0) * 100.0).round() as u64
}

/// `[budget]` of a TOML file, when `monthly_usd` is set, for this month.
pub fn budget_settings(path: &Path) -> Option<BudgetSettings> {
    budget_settings_in(path, &this_month())
}

/// `[budget]` of a TOML file, for `month` (an allowance from another month counts for nothing).
pub fn budget_settings_in(path: &Path, month: &str) -> Option<BudgetSettings> {
    let table: toml::Table = crate::read_regular(path)?.parse().ok()?;
    let budget = table.get("budget")?;
    let usd = |key: &str| budget.get(key).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64)));
    let monthly_usd = usd("monthly_usd")?;
    let soft_alert_pct = budget
        .get("soft_alert_pct")
        .and_then(|v| v.as_integer())
        .and_then(|n| u64::try_from(n).ok())
        .filter(|n| (1..=100).contains(n))
        .unwrap_or(80);
    let on_limit = OnLimit::read(budget.get("hard_stop"));
    let extra_usd = usd("extra_usd")
        .filter(|usd| usd.is_finite() && *usd > 0.0 && budget.get("extra_month").and_then(|v| v.as_str()) == Some(month))
        .unwrap_or(0.0);
    (monthly_usd > 0.0).then_some(BudgetSettings { monthly_usd, soft_alert_pct, on_limit, extra_usd })
}

/// Whether `fox` is at or past a monthly budget that stops it (Pause or Ask me first): its
/// `fox.toml` `[budget]` against this month's spend. Its `paused_reason` doesn't matter: only
/// raising the limit above the spend, or allowing more this month, lifts the stop.
pub fn over_budget(company: &Path, fox: &str) -> bool {
    over_budget_in(company, fox, &this_month())
}

fn over_budget_in(company: &Path, fox: &str, month: &str) -> bool {
    let Some(settings) = budget_settings_in(&company.join("foxes").join(fox).join("fox.toml"), month) else { return false };
    let spent = spend_by_fox(company, month).get(fox).copied().unwrap_or(0.0);
    settings.stops(spent)
}

/// What Allow once adds past the spend: a raise's worth ([`suggested_raise`]), and never less
/// than half the limit (a small limit's raise rounds to nothing).
pub fn allow_step(limit: f64) -> f64 {
    (suggested_raise(limit) - limit).max(limit * 0.5)
}

/// Ask me first's Allow once: lets `fox` spend past its limit this month by [`allow_step`]
/// beyond what it has spent, without changing the limit. Next month the limit holds again.
pub fn allow_once(company: &Path, fox: &str) -> Result<(), String> {
    let path = crate::fox::fox_dir(company, fox)?.join("fox.toml");
    let month = this_month();
    let settings = budget_settings_in(&path, &month).ok_or("It has no monthly budget.")?;
    let spent = spend_by_fox(company, &month).get(fox).copied().unwrap_or(0.0);
    let limit = settings.monthly_usd;
    let extra = (spent - limit).max(0.0) + allow_step(limit);
    crate::fox::set_table_value(&path, "budget", "extra_month", toml::Value::String(month))?;
    crate::fox::set_table_value(&path, "budget", "extra_usd", toml::Value::Float((extra * 100.0).round() / 100.0))
}

/// Why `fox` can't start an agent session: over its budget. Every launch path asks this.
pub fn launch_refusal(company: &Path, fox: &str) -> Option<String> {
    over_budget(company, fox).then(|| {
        let name = crate::read_toml_str(&company.join("foxes").join(fox).join("fox.toml"), "name")
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| fox.to_string());
        refusal(&name)
    })
}

/// "{name} is over budget. Raise the budget to continue."
pub fn refusal(name: &str) -> String {
    format!("{name} is over budget. Raise the budget to continue.")
}

/// Sets the company's `[budget]` in `company.toml`.
pub fn set_company_budget(company: &Path, monthly_usd: f64, soft_alert_pct: u64) -> Result<(), String> {
    if !(monthly_usd.is_finite() && monthly_usd > 0.0) {
        return Err("A budget is a number of dollars above 0.".into());
    }
    if !(1..=100).contains(&soft_alert_pct) {
        return Err("The alert is a percentage from 1 to 100.".into());
    }
    let path = company.join("company.toml");
    crate::fox::set_table_value(&path, "budget", "monthly_usd", toml::Value::Float(monthly_usd))?;
    crate::fox::set_table_value(&path, "budget", "soft_alert_pct", toml::Value::Integer(soft_alert_pct as i64))
}

/// The "Raise to X" a hard stop suggests: half again the limit, in whole dollars rounded up
/// (to tens above $100), so it is always above the limit, however small.
pub fn suggested_raise(limit: f64) -> f64 {
    let raised = limit * 1.5;
    if raised >= 100.0 { (raised / 10.0).round() * 10.0 } else { raised.ceil() }
}

/// [`suggested_raise`] of the limit or of `spent` past it, whichever is more: a raise that
/// lifts the stop.
pub fn raise_past(limit: f64, spent: f64) -> f64 {
    suggested_raise(limit.max(spent))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OPN-2's run: it ended its turn 46s in, then sat at its prompt until the host went and it
    /// was resumed. It ran 46s, not until its last line.
    #[test]
    fn a_run_lasts_until_its_last_turn_ended_not_its_last_line() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let status = |at: &str, status: &str, detail: &str| format!(r#"{{"ts":"2026-12-12T23:{at}Z","event":"status","status":"{status}","detail":"{detail}"}}"#);
        let mut lines = vec![
            r#"{"ts":"2026-12-12T23:40:46Z","event":"start","agent":"claude"}"#.to_string(),
            status("40:46", "working", "UserPromptSubmit"),
            status("41:27", "working", "PostToolUse"),
            status("41:32", "ready", "Stop"),
            status("50:36", "idle", "SessionEnd"),
            r#"{"ts":"2026-12-12T23:50:37Z","event":"exit","code":null,"how":"host_lost"}"#.to_string(),
            r#"{"ts":"2026-12-12T23:50:38Z","event":"resumed","restored":true}"#.to_string(),
            status("50:38", "idle", "Recovered"),
        ];
        let read = |lines: &[String]| {
            std::fs::write(&file, lines.join("\n") + "\n").unwrap();
            read_session(&file, "p").unwrap()
        };
        assert_eq!(read(&lines).ran_for(), 46);
        // Woken again: while it works it runs on to its latest report.
        lines.push(status("55:00", "working", "UserPromptSubmit"));
        lines.push(status("55:10", "working", "PreToolUse"));
        assert_eq!(read(&lines).ran_for(), 14 * 60 + 24);
        // Cut off mid-turn: to its last report, as before.
        lines.push(r#"{"ts":"2026-12-12T23:55:20Z","event":"exit","code":null,"how":"host_lost"}"#.to_string());
        assert_eq!(read(&lines).ran_for(), 14 * 60 + 34);
    }

    /// The run that showed "trust answered" (Mira's #3 in #contribution): its own log, as the
    /// host wrote it then. No migration: the plain reason comes from the log.
    const TRUST_RUN: &str = r#"{"ts":"2026-12-12T19:35:07Z","event":"start","agent":"claude","fox":"mira"}
{"ts":"2026-12-12T19:35:08Z","event":"status","status":"needs_you","detail":"Claude Code asks you to trust this folder once"}
{"ts":"2026-12-12T19:35:08Z","event":"status","status":"idle","detail":"trust answered"}
{"ts":"2026-12-12T19:35:39Z","event":"exit","code":1}
"#;

    #[test]
    fn a_run_stopped_at_the_trust_prompt_says_so_in_plain_words_and_never_trust_answered() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("2026-12-12-193507-761b78.jsonl");
        std::fs::write(&file, TRUST_RUN).unwrap();
        let session = read_session(&file, "").unwrap();
        assert_eq!(session.outcome(), "failed (exit 1)");
        assert_eq!(session.failure().as_deref(), Some("Stopped at Claude Code's folder-trust question: this folder wasn't allowed yet."));
        assert_ne!(session.detail.as_deref(), Some("trust answered"));
        // Answered by you and then at work: not a trust stop; an exit with nothing said reads
        // as such, and a run that didn't fail has no reason.
        let worked = TRUST_RUN.replace(
            r#""status":"idle","detail":"trust answered"}"#,
            r#""status":"working","detail":"UserPromptSubmit"}"#,
        );
        std::fs::write(&file, worked).unwrap();
        assert_eq!(read_session(&file, "").unwrap().failure().as_deref(), Some("Claude Code exited with code 1 before saying why."));
        std::fs::write(&file, TRUST_RUN.replace(r#""code":1"#, r#""code":0"#).replace("needs_you", "working")).unwrap();
        assert_eq!(read_session(&file, "").unwrap().failure(), None);
        // The last error its agent wrote, when it wrote one.
        let transcript = dir.path().join("t.jsonl");
        std::fs::write(&transcript, r#"{"type":"assistant","isApiErrorMessage":true,"message":{"content":[{"type":"text","text":"API Error: 401 invalid x-api-key\nmore"}]}}"#).unwrap();
        let mut session = read_session(&file, "").unwrap();
        session.exit_code = Some(1);
        session.transcripts = vec![transcript];
        assert_eq!(session.failure().as_deref(), Some("API Error: 401 invalid x-api-key"));
    }

    #[test]
    fn a_turn_starts_at_its_prompt_and_a_second_turn_at_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let line = |at: &str, status: &str, detail: &str| format!(r#"{{"ts":"2026-12-12T21:{at}Z","event":"status","status":"{status}","detail":"{detail}"}}"#);
        let mut lines = vec![r#"{"ts":"2026-12-12T21:35:04Z","event":"start","agent":"claude"}"#.to_string()];
        let read = |lines: &[String]| {
            std::fs::write(&file, lines.join("\n") + "\n").unwrap();
            read_session(&file, "p").unwrap()
        };
        assert_eq!(read(&lines).turn_started, None, "no turn before its first prompt");
        lines.push(line("35:06", "working", "UserPromptSubmit"));
        lines.push(line("35:11", "working", "PreToolUse"));
        let first = time::parse_rfc3339("2026-12-12T21:35:06Z");
        assert_eq!(read(&lines).turn_started, first);
        // A question mid-turn, answered: the same turn.
        lines.push(line("35:12", "needs_you", "Allow Bash?"));
        lines.push(line("35:13", "working", "PostToolUse"));
        lines.push(line("35:15", "ready", "Stop"));
        let ended = read(&lines);
        assert_eq!((ended.turn_started, ended.status.as_deref()), (first, Some("ready")));
        // You reply: the next turn times from its own prompt.
        lines.push(line("40:00", "working", "UserPromptSubmit"));
        assert_eq!(read(&lines).turn_started, time::parse_rfc3339("2026-12-12T21:40:00Z"));
        // An agent with no prompt hook (Codex): its first `working` after the prompt.
        lines.push(line("41:00", "ready", "Stop"));
        lines.push(line("42:00", "working", "turn"));
        lines.push(line("42:30", "working", "turn"));
        assert_eq!(read(&lines).turn_started, time::parse_rfc3339("2026-12-12T21:42:00Z"));
    }

    #[test]
    fn a_run_reads_failed_with_its_exit_code_and_completed_only_after_a_clean_end() {
        let dir = tempfile::tempdir().unwrap();
        let run = |lines: &[&str]| {
            let file = dir.path().join("s.jsonl");
            let start = r#"{"ts":"2026-12-03T14:00:00Z","event":"start","agent":"claude"}"#;
            std::fs::write(&file, [&[start][..], lines].concat().join("\n") + "\n").unwrap();
            let session = read_session(&file, "p").unwrap();
            (session.exit_code, session.outcome())
        };
        let working = r#"{"ts":"t","event":"status","status":"working"}"#;
        let ready = r#"{"ts":"t","event":"status","status":"ready"}"#;
        let failed = r#"{"ts":"t","event":"status","status":"failed"}"#;
        let asking = r#"{"ts":"t","event":"status","status":"needs_you"}"#;
        assert_eq!(run(&[working, r#"{"ts":"t","event":"exit","code":3}"#]), (Some(3), "failed (exit 3)".into()));
        assert_eq!(run(&[ready, r#"{"ts":"t","event":"exit","code":0}"#]), (Some(0), "completed".into()));
        assert_eq!(run(&[ready, r#"{"ts":"t","event":"exit","code":null}"#]), (None, "completed".into()));
        assert_eq!(run(&[working, r#"{"ts":"t","event":"exit","code":null}"#]), (None, "stopped".into()));
        // You closed it: not stopped, however it went down; work after it opens it again.
        let closed = r#"{"ts":"t","event":"closed"}"#;
        let hangup = r#"{"ts":"t","event":"exit","code":null}"#;
        assert_eq!(run(&[working, closed, hangup]), (None, "closed by you".into()));
        assert_eq!(run(&[working, closed, ready, hangup]), (None, "closed by you".into()), "a hook's last word keeps it closed");
        assert_eq!(run(&[ready, closed, working]).1, "ended");
        std::fs::write(dir.path().join("c.jsonl"), [r#"{"ts":"2026-12-03T14:00:00Z","event":"start","agent":"claude"}"#, working, closed].join("\n")).unwrap();
        assert!(closed_by_you(&dir.path().join("c.jsonl")));
        assert!(!closed_by_you(&dir.path().join("s.jsonl")));
        assert!(!closed_by_you(&dir.path().join("missing.jsonl")));
        assert_eq!(run(&[failed]), (None, "failed".into()));
        // A question its program can no longer ask is not "blocked": it ended.
        assert_eq!(run(&[asking]), (None, "ended".into()));
        assert_eq!(run(&[ready]), (None, "ended".into()));
        // The reconciled end says how.
        assert_eq!(run(&[asking, r#"{"ts":"t","event":"exit","code":null,"how":"closed"}"#]), (None, "closed by you".into()));
        // You closed the tab of a program that had failed: the closed exit line keeps its code,
        // and it still reads failed.
        let crashed = r#"{"ts":"t","event":"exit","code":2,"how":"exited"}"#;
        assert_eq!(run(&[working, crashed, r#"{"ts":"t","event":"exit","code":2,"how":"closed"}"#]), (Some(2), "failed (exit 2)".into()));
        assert_eq!(run(&[working, r#"{"ts":"t","event":"exit","code":null,"how":"host_lost"}"#]), (None, "interrupted".into()));
        assert_eq!(run(&[ready, r#"{"ts":"t","event":"exit","code":null,"how":"host_lost"}"#]), (None, "completed".into()));
    }

    #[test]
    fn prices_parse_and_match() {
        assert!(prices().len() >= 15, "pricing.toml should parse");
        assert_eq!(price("claude-opus-5-5").unwrap().rates.output, 20.0);
        assert_eq!(price("claude-opus-5").unwrap().rates.input, 5.0);
        assert_eq!(price("claude-haiku-4-5-20251001").unwrap().name, "Claude Haiku 4.5");
        assert_eq!(price("claude-opus-5-5[1m]").unwrap().name, "Claude Opus 5.5");
        assert!(price("claude-opus-4-9").is_none());
        assert!(price("gpt-5-codex").is_none());
        let one = Tokens { input: 1_000_000, ..Tokens::default() };
        assert_eq!(cost("claude-opus-5-5", &one), Some(4.0));
        assert_eq!(cost("mystery-model", &one), None);
        // Haiku 5.5: over 100,000 prompt tokens, the long prices.
        let short = Tokens { input: 100_000, ..Tokens::default() };
        let long = Tokens { input: 100_001, ..Tokens::default() };
        assert!((cost("claude-haiku-5-5", &short).unwrap() - 0.01).abs() < 1e-9);
        assert!((cost("claude-haiku-5-5", &long).unwrap() - 0.0500005).abs() < 1e-9);
    }

    #[test]
    fn steps_are_each_tool_call_once_with_what_it_changed() {
        let line = |ts: &str, content: serde_json::Value| {
            serde_json::json!({"type": "assistant", "timestamp": ts, "message": {"id": "m", "content": content}}).to_string()
        };
        let text = [
            line("2026-12-07T04:00:00Z", serde_json::json!([{"type": "text", "text": "Reading the notes first."}])),
            line("2026-12-07T04:00:01Z", serde_json::json!([{"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "/w/shop/notes/studio.md"}}])),
            // The same call streamed again.
            line("2026-12-07T04:00:01Z", serde_json::json!([{"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "/w/shop/notes/studio.md"}}])),
            serde_json::json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "assistant"}]}}).to_string(),
            line("2026-12-07T04:01:00Z", serde_json::json!([{"type": "tool_use", "id": "t2", "name": "Edit", "input": {"file_path": "/w/shop/about.md", "old_string": "a", "new_string": "a\nb\nc"}}])),
            line("2026-12-07T04:01:30Z", serde_json::json!([{"type": "tool_use", "id": "t3", "name": "Bash", "input": {"command": "ls\nmore"}}])),
            serde_json::json!({"type": "assistant", "isSidechain": true, "message": {"content": [{"type": "tool_use", "id": "s1", "name": "Read", "input": {}}]}}).to_string(),
            line("2026-12-07T04:02:00Z", serde_json::json!([{"type": "text", "text": "\nWriting the About section\nand more"}])),
            "not json".to_string(),
        ]
        .join("\n");
        let steps = read_steps(&text);
        let tools: Vec<&str> = steps.calls.iter().map(|step| step.tool.as_str()).collect();
        assert_eq!(tools, ["Read", "Edit", "Bash"]);
        assert_eq!(steps.calls[0].target.as_deref(), Some("/w/shop/notes/studio.md"));
        assert_eq!(steps.calls[0].file, None, "reading changes nothing");
        assert_eq!((steps.calls[1].file.as_deref(), steps.calls[1].added), (Some("/w/shop/about.md"), 2));
        assert_eq!(steps.calls[1].at, time::parse_rfc3339("2026-12-07T04:01:00Z").unwrap());
        assert_eq!(steps.calls[2].target.as_deref(), Some("ls"));
        assert_eq!(steps.said.as_deref(), Some("Writing the About section"));
        let after_call = read_steps(&[line("2026-12-07T04:00:00Z", serde_json::json!([{"type": "text", "text": "Hi"}, {"type": "tool_use", "id": "x", "name": "Grep", "input": {"pattern": "fn main"}}]))].join("\n"));
        assert_eq!((after_call.said, after_call.calls[0].target.as_deref()), (None, Some("fn main")), "words before the last call are old");
    }

    #[test]
    fn transcripts_count_each_message_once() {
        let text = [
            r#"{"type":"user","message":{"role":"user","content":"hi"}}"#,
            r#"{"type":"assistant","timestamp":"2026-12-04T10:00:00Z","message":{"id":"msg_1","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":5,"cache_creation_input_tokens":100,"cache_read_input_tokens":1000}}}"#,
            r#"{"type":"assistant","timestamp":"2026-12-04T10:00:01Z","message":{"id":"msg_1","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":5,"cache_creation_input_tokens":100,"cache_read_input_tokens":1000}}}"#,
            r#"{"type":"assistant","timestamp":"2026-12-04T10:01:00Z","message":{"id":"msg_2","model":"claude-opus-5-5","usage":{"input_tokens":1,"output_tokens":2,"cache_creation":{"ephemeral_5m_input_tokens":3,"ephemeral_1h_input_tokens":4},"cache_creation_input_tokens":7}}}"#,
            r#"{"type":"assistant","message":{"id":"msg_3","model":"<synthetic>","usage":{"input_tokens":0,"output_tokens":0}}}"#,
            "not json",
        ]
        .join("\n");
        let messages = read_transcript(&text);
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[0].tokens,
            Tokens { input: 10, output: 5, cache_write_5m: 100, cache_write_1h: 0, cache_read: 1000 }
        );
        assert_eq!(
            messages[1].tokens,
            Tokens { input: 1, output: 2, cache_write_5m: 3, cache_write_1h: 4, cache_read: 0 }
        );
    }

    /// The bug: `loomfox usage` showed Reed $0.00 though he answered DMs. A DM run's session
    /// (in the bot's DM folder) counts toward its bot's spend; the runs and tasks surfaces don't
    /// list it as a project's session.
    #[test]
    fn a_dm_run_counts_toward_its_bots_spend() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("calc_works");
        let dm = crate::workflow_chat::dir(&company, "reed").join("sessions");
        std::fs::create_dir_all(&dm).unwrap();
        let transcript = dir.path().join("t.jsonl");
        std::fs::write(
            &transcript,
            r#"{"type":"assistant","timestamp":"2026-12-04T10:00:00Z","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":1000000,"output_tokens":0}}}"#.to_string() + "\n",
        )
        .unwrap();
        let session = format!(
            "{}\n{}\n",
            r#"{"ts":"2026-12-04T09:59:00Z","event":"start","session":"d1","agent":"claude","fox":"reed","worktree":"/x","cmd":"claude"}"#,
            serde_json::json!({"ts":"2026-12-04T09:59:01Z","event":"transcript","path":transcript})
        );
        std::fs::write(dm.join("d1.jsonl"), session).unwrap();
        assert!(Scanner::default().update(&company).contains(&"2026-12".to_string()));
        let lines = read_month(&company, "2026-12");
        assert_eq!(lines.len(), 1);
        assert_eq!((lines[0].fox.as_deref(), lines[0].project.as_str()), (Some("reed"), ""));
        assert!(lines[0].usd.is_some_and(|usd| usd > 0.0));
        assert!(spend_by_fox(&company, "2026-12")["reed"] > 0.0);
        assert!(fox_costs(&company, "reed", "2026-12").usd > 0.0);
        assert!(sessions(&company).is_empty(), "not a project's or channel's session");
        assert_eq!(spend_sessions(&company).len(), 1);
    }

    #[test]
    fn scan_files_months_and_writes_only_changes() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("kitsune");
        let sessions = company.join("projects/booking/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let transcript = dir.path().join("t.jsonl");
        let message = |id: &str, out: u64| {
            format!(
                r#"{{"type":"assistant","timestamp":"2026-12-04T10:00:00Z","message":{{"id":"{id}","model":"claude-opus-5-5","usage":{{"input_tokens":1000000,"output_tokens":{out}}}}}}}"#
            )
        };
        std::fs::write(&transcript, message("m1", 1_000_000) + "\n").unwrap();
        let session = format!(
            "{}\n{}\n",
            r#"{"ts":"2026-12-04T09:59:00Z","event":"start","session":"s1","agent":"claude","fox":"wren","worktree":"/x","cmd":"claude"}"#,
            serde_json::json!({"ts":"2026-12-04T09:59:01Z","event":"transcript","path":transcript})
        );
        std::fs::write(sessions.join("s1.jsonl"), session).unwrap();
        let mut scanner = Scanner::default();
        assert_eq!(scanner.update(&company), vec!["2026-12".to_string()]);
        assert!(scanner.update(&company).is_empty(), "nothing changed, nothing written");
        let lines = read_month(&company, "2026-12");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].fox.as_deref(), Some("wren"));
        assert_eq!(lines[0].usd, Some(24.0));
        std::fs::write(&transcript, message("m1", 1_000_000) + "\n" + &message("m2", 0) + "\n").unwrap();
        assert_eq!(scanner.update(&company).len(), 1);
        assert_eq!(spend_by_fox(&company, "2026-12")["wren"], 28.0);
        // The session ran in projects/booking, so its spend is that project's.
        assert_eq!(lines[0].project, "booking");
        let by_project = spend_by_project(&company, "2026-12");
        assert_eq!(by_project["booking"].usd, 28.0);
        assert_eq!(by_project["booking"].by_fox[&Some("wren".to_string())], 28.0);
    }

    #[test]
    fn spend_is_split_by_project_and_fox() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        std::fs::create_dir_all(super::dir(company)).unwrap();
        let lines = [
            r#"{"fox":"wren","session":"s1","project":"shop","model":"m","input":0,"output":0,"cache_write":0,"cache_read":0,"usd":1.5}"#,
            r#"{"fox":"fern","session":"s2","project":"shop","model":"m","input":0,"output":0,"cache_write":0,"cache_read":0,"usd":2.0}"#,
            r#"{"fox":"wren","session":"s3","project":"blog","model":"m","input":0,"output":0,"cache_write":0,"cache_read":0,"usd":0.25}"#,
            // Yours: no fox.
            r#"{"session":"s4","project":"shop","model":"m","input":0,"output":0,"cache_write":0,"cache_read":0,"usd":0.5}"#,
            // Unpriced: no dollars to add.
            r#"{"fox":"wren","session":"s5","project":"shop","model":"m","input":0,"output":0,"cache_write":0,"cache_read":0,"usd":null}"#,
            // An older line, written before lines named their project.
            r#"{"fox":"wren","session":"s6","model":"m","input":0,"output":0,"cache_write":0,"cache_read":0,"usd":9.0}"#,
        ];
        std::fs::write(month_file(company, "2026-12"), lines.join("\n") + "\n").unwrap();
        let by_project = spend_by_project(company, "2026-12");
        assert_eq!(by_project.len(), 2, "the older line counts toward no project");
        assert_eq!(by_project["shop"].usd, 4.0);
        assert_eq!(by_project["shop"].by_fox[&Some("wren".to_string())], 1.5);
        assert_eq!(by_project["shop"].by_fox[&Some("fern".to_string())], 2.0);
        assert_eq!(by_project["shop"].by_fox[&None], 0.5);
        assert_eq!(by_project["blog"].usd, 0.25);
        assert!(spend_by_project(company, "2026-11").is_empty());
    }

    #[test]
    fn a_tasks_spend_sums_its_runs_over_every_month() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let session = |project: &str, id: &str, agent: &str, task: Option<&str>| {
            let sessions = company.join("projects").join(project).join("sessions");
            std::fs::create_dir_all(&sessions).unwrap();
            let start = serde_json::json!({"ts":"2026-11-30T09:00:00Z","event":"start","agent":agent,"fox":"wren","task":task});
            std::fs::write(sessions.join(format!("{id}.jsonl")), format!("{start}\n")).unwrap();
        };
        session("shop", "s1", "claude", Some("3"));
        session("shop", "s2", "claude", Some("3"));
        session("shop", "s3", "claude", Some("4"));
        session("shop", "s4", "claude", None);
        // The same key in another project is another task.
        session("blog", "s5", "claude", Some("3"));
        session("shop", "s6", "claude", Some("5"));
        let line = |session: &str, project: &str, usd: Option<f64>| {
            serde_json::json!({"fox":"wren","session":session,"project":project,"model":"m","input":0,"output":0,"cache_write":0,"cache_read":0,"usd":usd}).to_string()
        };
        std::fs::create_dir_all(super::dir(company)).unwrap();
        std::fs::write(month_file(company, "2026-11"), line("s1", "shop", Some(1.0)) + "\n").unwrap();
        let december = [
            line("s1", "shop", Some(0.5)),
            line("s2", "shop", Some(2.0)),
            line("s3", "shop", Some(0.75)),
            line("s4", "shop", Some(8.0)),
            line("s5", "blog", Some(4.0)),
            line("s6", "shop", Some(1.0)),
            line("s6", "shop", None),
        ];
        std::fs::write(month_file(company, "2026-12"), december.join("\n") + "\n").unwrap();
        let by_task = spend_by_task(company);
        let get = |project: &str, key: &str| by_task.get(&(project.to_string(), key.to_string())).copied();
        assert_eq!(get("shop", "3"), Some(Some(3.5)), "both runs, both months");
        assert_eq!(get("shop", "4"), Some(Some(0.75)));
        assert_eq!(get("blog", "3"), Some(Some(4.0)));
        assert_eq!(get("shop", "5"), Some(None), "an unpriced model leaves it unknown");
        assert_eq!(by_task.len(), 4, "a run with no task counts toward none");
        // The same total as the task's own page.
        let runs = task_runs(company, "shop", "3");
        assert_eq!(runs.iter().try_fold(0.0, |sum, run| run.usd.map(|usd| sum + usd)), Some(3.5));
    }

    #[test]
    fn budget_settings_and_raise() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fox.toml");
        std::fs::write(&path, "name = \"Wren\"\n[budget]\nmonthly_usd = 60\n").unwrap();
        assert_eq!(
            budget_settings(&path),
            Some(BudgetSettings { monthly_usd: 60.0, soft_alert_pct: 80, on_limit: OnLimit::Pause, extra_usd: 0.0 })
        );
        std::fs::write(&path, "[budget]\nmonthly_usd = 0\n").unwrap();
        assert_eq!(budget_settings(&path), None);
        assert_eq!(suggested_raise(60.0), 90.0);
        assert_eq!(suggested_raise(300.0), 450.0);
        assert_eq!(suggested_raise(75.0), 110.0);
        assert_eq!(suggested_raise(41.0), 62.0);
        // A small limit's raise is still above it, and above the spend past it.
        assert_eq!(suggested_raise(0.25), 1.0);
        assert_eq!(raise_past(0.25, 0.28), 1.0);
        assert_eq!(raise_past(60.0, 95.0), 140.0);
        assert_eq!(raise_past(60.0, 20.0), 90.0);
        for limit in [0.01, 0.25, 0.66, 1.0, 9.99, 66.0, 66.7, 99.0, 1000.0] {
            assert!(suggested_raise(limit) > limit, "{limit}");
            assert!(raise_past(limit, limit * 1.3) > limit * 1.3, "{limit}");
        }
    }

    #[test]
    fn what_happens_at_the_limit_reads_old_bools_and_the_ask_word() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fox.toml");
        let read = |budget: &str| {
            std::fs::write(&path, format!("[budget]\nmonthly_usd = 60\n{budget}")).unwrap();
            budget_settings_in(&path, "2026-12").unwrap()
        };
        assert_eq!(read("").on_limit, OnLimit::Pause, "none is a pause");
        assert_eq!(read("hard_stop = true\n").on_limit, OnLimit::Pause);
        assert_eq!(read("hard_stop = false\n").on_limit, OnLimit::KeepGoing);
        assert_eq!(read("hard_stop = \"ask\"\n").on_limit, OnLimit::Ask);
        assert_eq!(read("hard_stop = \"later\"\n").on_limit, OnLimit::Pause, "anything else pauses");
        assert_eq!(read("hard_stop = 3\n").on_limit, OnLimit::Pause);
        assert_eq!(read("hard_stop = \"ask\"\nextra_month = \"2026-12\"\nextra_usd = 30\n").extra_usd, 30.0);
        assert_eq!(read("extra_month = \"2026-11\"\nextra_usd = 30\n").extra_usd, 0.0, "an allowance is for its month only");
        assert_eq!(read("extra_usd = 30\n").extra_usd, 0.0, "no month, no allowance");
        // The file's value round-trips.
        for on_limit in [OnLimit::Pause, OnLimit::Ask, OnLimit::KeepGoing] {
            assert_eq!(OnLimit::read(Some(&on_limit.value())), on_limit);
        }
    }

    #[test]
    fn the_budget_stops_a_bot_by_what_happens_at_the_limit() {
        // Cents: a $60 limit, spending $59.99, $60 and $75.
        for (on_limit, under, at, past) in
            [(OnLimit::Pause, false, true, true), (OnLimit::Ask, false, true, true), (OnLimit::KeepGoing, false, false, false)]
        {
            assert_eq!(stops(on_limit, 6000, 0, 5999), under, "{on_limit:?} under");
            assert_eq!(stops(on_limit, 6000, 0, 6000), at, "{on_limit:?} at");
            assert_eq!(stops(on_limit, 6000, 0, 7500), past, "{on_limit:?} past");
        }
        // An allowance moves the stop.
        let ask = BudgetSettings { monthly_usd: 60.0, soft_alert_pct: 80, on_limit: OnLimit::Ask, extra_usd: 30.0 };
        assert!(!ask.stops(75.0));
        assert!(ask.stops(90.0));
        assert!(BudgetSettings { extra_usd: 0.0, ..ask }.stops(75.0));
    }

    #[test]
    fn allow_once_lets_an_ask_me_first_bot_past_its_limit_this_month_only() {
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path();
        let fox = company.join("foxes/sora");
        std::fs::create_dir_all(&fox).unwrap();
        let toml = fox.join("fox.toml");
        std::fs::write(&toml, "name = \"Sora\"\n\n[budget]\nmonthly_usd = 60\nhard_stop = \"ask\"\n").unwrap();
        std::fs::create_dir_all(dir(company)).unwrap();
        let month = this_month();
        let line = r#"{"fox":"sora","session":"s1","model":"claude-sonnet-4-5","input":1,"output":1,"cache_write":0,"cache_read":0,"usd":61.4}"#;
        std::fs::write(month_file(company, &month), format!("{line}\n")).unwrap();
        assert!(over_budget(company, "sora"));
        assert!(launch_refusal(company, "sora").is_some(), "its next run waits");
        allow_once(company, "sora").unwrap();
        assert!(!over_budget(company, "sora"));
        assert_eq!(launch_refusal(company, "sora"), None);
        let settings = budget_settings(&toml).unwrap();
        assert_eq!(settings.monthly_usd, 60.0, "the limit stays");
        assert_eq!(settings.extra_usd, 31.4, "past the spend by a raise's worth");
        assert_eq!(budget_settings_in(&toml, "1999-01").unwrap().extra_usd, 0.0, "this month only");
        assert!(allow_once(company, "nobody").is_err());
        // A small limit, whose raise rounds to nothing, still lets it go on.
        std::fs::write(&toml, "name = \"Sora\"\n\n[budget]\nmonthly_usd = 0.25\nhard_stop = \"ask\"\n").unwrap();
        assert!(over_budget(company, "sora"));
        allow_once(company, "sora").unwrap();
        assert!(!over_budget(company, "sora"));
        assert_eq!(allow_step(0.25), 0.75);
        assert_eq!(allow_step(60.0), 30.0);
    }

    #[test]
    fn a_worker_over_its_hard_stop_cannot_launch_whatever_its_paused_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path();
        let fox = company.join("foxes/sora");
        std::fs::create_dir_all(&fox).unwrap();
        let toml = fox.join("fox.toml");
        std::fs::write(&toml, "name = \"Sora\"\npaused_reason = \"manual\"\n\n[budget]\nmonthly_usd = 60\n").unwrap();
        std::fs::create_dir_all(dir(company)).unwrap();
        let line = r#"{"fox":"sora","session":"s1","model":"claude-sonnet-4-5","input":1,"output":1,"cache_write":0,"cache_read":0,"usd":61.4}"#;
        std::fs::write(month_file(company, &this_month()), format!("{line}\n")).unwrap();
        assert_eq!(
            launch_refusal(company, "sora").as_deref(),
            Some("Sora is over budget. Raise the budget to continue.")
        );
        // Raising the limit above the spend is the way back.
        crate::fox::set_monthly_budget(company, "sora", 90.0).unwrap();
        assert_eq!(launch_refusal(company, "sora"), None);
        // No hard stop: it keeps working.
        std::fs::write(&toml, "name = \"Sora\"\n\n[budget]\nmonthly_usd = 60\nhard_stop = false\n").unwrap();
        assert_eq!(launch_refusal(company, "sora"), None);
        assert_eq!(launch_refusal(company, "nobody"), None);
    }

    #[test]
    fn a_session_over_two_days_files_a_line_for_each_day() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("kitsune");
        let sessions = company.join("projects/booking/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let transcript = dir.path().join("t.jsonl");
        let message = |id: &str, at: &str| {
            format!(
                r#"{{"type":"assistant","timestamp":"{at}","message":{{"id":"{id}","model":"claude-opus-5-5","usage":{{"input_tokens":1000000,"output_tokens":0}}}}}}"#
            )
        };
        let text = [message("m1", "2026-12-04T23:00:00Z"), message("m2", "2026-12-05T01:00:00Z"), message("m3", "2026-12-05T02:00:00Z")];
        std::fs::write(&transcript, text.join("\n") + "\n").unwrap();
        let session = format!(
            "{}\n{}\n",
            r#"{"ts":"2026-12-04T22:59:00Z","event":"start","session":"s1","agent":"claude","fox":"wren","worktree":"/x","cmd":"claude"}"#,
            serde_json::json!({"ts":"2026-12-04T22:59:01Z","event":"transcript","path":transcript})
        );
        std::fs::write(sessions.join("s1.jsonl"), session).unwrap();
        Scanner::default().update(&company);
        let lines = read_month(&company, "2026-12");
        let days: Vec<(Option<u32>, Option<f64>)> = lines.iter().map(|line| (line.day, line.usd)).collect();
        assert_eq!(days, vec![(Some(4), Some(4.0)), (Some(5), Some(8.0))]);
        assert_eq!(spend_by_fox(&company, "2026-12")["wren"], 12.0, "the days still add up to the session");
    }

    #[test]
    fn months_are_as_long_as_the_calendar_says() {
        assert_eq!(days_in_month("2026-12"), 31);
        assert_eq!(days_in_month("2026-11"), 30);
        assert_eq!(days_in_month("2026-02"), 28);
        assert_eq!(days_in_month("2028-02"), 29);
        assert_eq!(days_in_month("2100-02"), 28);
        assert_eq!(days_in_month("2000-02"), 29);
        assert_eq!(day_of(parse_rfc3339_secs("2026-12-11T23:59:59Z")), 11);
    }

    fn parse_rfc3339_secs(text: &str) -> u64 {
        time::parse_rfc3339(text).unwrap()
    }

    #[test]
    fn a_month_report_splits_spend_by_day_bot_project_model_and_run() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        std::fs::create_dir_all(super::dir(company)).unwrap();
        let line = |fox: Option<&str>, session: &str, project: &str, model: &str, day: Option<u32>, cache_read: u64, usd: Option<f64>| {
            serde_json::json!({"fox":fox,"session":session,"project":project,"agent":"claude","model":model,"day":day,
                "input":100,"output":10,"cache_write":0,"cache_read":cache_read,"usd":usd})
            .to_string()
        };
        let lines = [
            line(Some("wren"), "s1", "shop", "claude-opus-5-5", Some(1), 0, Some(10.0)),
            line(Some("wren"), "s1", "shop", "claude-opus-5-5", Some(2), 890, Some(4.5)),
            line(Some("fern"), "s2", "shop", "claude-haiku-4-5-20251001", Some(2), 0, Some(2.0)),
            line(Some("fern"), "s3", "blog", "claude-opus-5-5", Some(11), 0, Some(1.0)),
            line(None, "s4", "blog", "claude-opus-5-5", Some(11), 0, Some(0.5)),
            line(Some("fern"), "s5", "blog", "gpt-5-codex", Some(11), 0, None),
            // Written before lines named their day or project.
            line(Some("wren"), "s6", "", "claude-opus-5-5", None, 0, Some(3.0)),
        ];
        std::fs::write(month_file(company, "2026-12"), lines.join("\n") + "\n").unwrap();
        let sessions_dir = company.join("projects/shop/sessions");
        std::fs::create_dir_all(&sessions_dir).unwrap();
        let start = serde_json::json!({"ts":"2026-12-01T09:00:00Z","event":"start","agent":"claude","fox":"wren","task":"9"});
        let exit = serde_json::json!({"ts":"2026-12-02T09:00:00Z","event":"exit","code":3});
        std::fs::write(sessions_dir.join("s1.jsonl"), format!("{start}\n{exit}\n")).unwrap();
        std::fs::create_dir_all(company.join("projects/shop/tasks")).unwrap();
        std::fs::write(
            company.join("projects/shop/tasks/9-thumbnails.md"),
            "+++\nid = \"KIT-9\"\ntitle = \"Thumbnail set\"\nstatus = \"doing\"\n+++\n",
        )
        .unwrap();

        let report = month_report(company, "2026-12", &sessions(company));
        assert_eq!(report.by_day.len(), 31);
        assert_eq!((report.by_day[0], report.by_day[1], report.by_day[10]), (10.0, 6.5, 1.5));
        assert_eq!(report.undated, 3.0);
        assert_eq!(report.usd, 21.0);
        assert_eq!(report.runs, 6);
        assert_eq!(report.tokens, 7 * 110 + 890);
        assert_eq!(report.cache_read, 890);
        assert_eq!(report.unpriced_tokens, 110);
        assert_eq!(report.by_fox["wren"], FoxMonth { usd: 17.5, runs: 2, tokens: 1220 });
        assert_eq!(report.by_fox["fern"], FoxMonth { usd: 3.0, runs: 3, tokens: 330 });
        assert_eq!(report.yours, FoxMonth { usd: 0.5, runs: 1, tokens: 110 });
        assert_eq!(report.by_project, vec![("shop".to_string(), 16.5), ("blog".to_string(), 1.5)]);
        assert_eq!(report.no_project, 3.0);
        assert_eq!(report.by_project.iter().map(|(_, usd)| usd).sum::<f64>() + report.no_project, report.usd, "the rows add up to the month");
        assert_eq!(report.by_model, vec![("Claude Opus 5.5".to_string(), 19.0), ("Claude Haiku 4.5".to_string(), 2.0)]);
        let top = &report.top_runs[0];
        assert_eq!((top.session.as_str(), top.usd, top.task.as_deref()), ("s1", 14.5, Some("9")));
        assert_eq!(top.outcome.as_deref(), Some("failed (exit 3)"));
        assert_eq!((top.task_id.as_deref(), top.title.as_deref()), (Some("KIT-9"), Some("Thumbnail set")));
        assert_eq!(top.place, Some(RunPlace::Project));
        assert_eq!(report.top_runs[1].session, "s6");
        assert_eq!(report.top_runs[1].task, None);
        assert_eq!(months(company), vec!["2026-12".to_string()]);
        std::fs::write(month_file(company, "2026-11"), "").unwrap();
        std::fs::write(super::dir(company).join("notes.jsonl"), "").unwrap();
        assert_eq!(months(company), vec!["2026-12".to_string(), "2026-11".to_string()]);
        assert_eq!(month_report(company, "2026-10", &[]), MonthReport { month: "2026-10".into(), by_day: vec![0.0; 31], ..MonthReport::default() });
    }

    #[test]
    fn runs_outside_a_project_count_and_say_where_they_ran() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let start = |folder: &Path, id: &str| {
            std::fs::create_dir_all(folder.join("sessions")).unwrap();
            let start = serde_json::json!({"ts":"2026-12-02T09:00:00Z","event":"start","agent":"claude","fox":"sage"});
            std::fs::write(folder.join("sessions").join(format!("{id}.jsonl")), format!("{start}\n")).unwrap();
        };
        start(&company.join("projects/fieldnote-site"), "p1");
        start(&company.join("channels/studio"), "c1");
        start(&company.join("direct/sage"), "d1");
        let line = |session: &str, project: &str, usd: f64| {
            serde_json::json!({"fox":"sage","session":session,"project":project,"agent":"claude","model":"m","day":2,"input":0,"output":0,"cache_write":0,"cache_read":0,"usd":usd}).to_string()
        };
        std::fs::create_dir_all(super::dir(company)).unwrap();
        let lines = [line("p1", "fieldnote-site", 0.71), line("c1", "", 0.6), line("d1", "", 0.49), line("gone", "", 0.0)];
        std::fs::write(month_file(company, "2026-12"), lines.join("\n") + "\n").unwrap();

        let report = month_report(company, "2026-12", &spend_sessions(company));
        assert_eq!(report.by_project, vec![("fieldnote-site".to_string(), 0.71)]);
        assert!((report.no_project - 1.09).abs() < 1e-9, "{}", report.no_project);
        assert!((report.by_project[0].1 + report.no_project - report.usd).abs() < 1e-9, "the rows add up to the month");
        let place = |session: &str| report.top_runs.iter().find(|run| run.session == session).unwrap().place.clone();
        assert_eq!(place("p1"), Some(RunPlace::Project));
        assert_eq!(place("c1"), Some(RunPlace::Channel("studio".into())));
        assert_eq!(place("d1"), Some(RunPlace::Direct("sage".into())));
        assert_eq!(place("gone"), None, "no session file: nowhere known");
    }

    #[test]
    fn the_csv_has_a_row_per_line_and_quotes_what_it_must() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        std::fs::create_dir_all(super::dir(company)).unwrap();
        let lines = [
            r#"{"fox":"wren","session":"s1","project":"shop, site","agent":"claude","model":"claude-opus-5-5","day":4,"input":1,"output":2,"cache_write":3,"cache_read":4,"usd":1.25}"#,
            r#"{"session":"s2","project":"=cmd","model":"gpt-5-codex","input":0,"output":0,"cache_write":0,"cache_read":0,"usd":null}"#,
        ];
        std::fs::write(month_file(company, "2026-12"), lines.join("\n") + "\n").unwrap();
        assert_eq!(
            month_csv(company, "2026-12"),
            "month,day,bot,project,session,agent,model,input,output,cache_write,cache_read,usd\n\
             2026-12,4,wren,\"shop, site\",s1,claude,claude-opus-5-5,1,2,3,4,1.2500\n\
             2026-12,,,'=cmd,s2,,gpt-5-codex,0,0,0,0,\n"
        );
    }

    #[test]
    fn a_workers_costs_split_by_day_agent_and_task_and_its_runs_come_newest_first() {
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path();
        let sessions = company.join("projects/site/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let session = |id: &str, ts: &str, agent: &str, fox: &str, task: Option<&str>| {
            let task = task.map(|task| format!(r#","task":"{task}""#)).unwrap_or_default();
            let start = format!(r#"{{"ts":"{ts}","event":"start","agent":"{agent}","fox":"{fox}"{task}}}"#);
            std::fs::write(sessions.join(format!("{id}.jsonl")), start + "\n").unwrap();
        };
        session("a", "2026-12-03T10:00:00Z", "claude", "wren", Some("4"));
        session("b", "2026-12-05T10:00:00Z", "claude", "wren", Some("4"));
        session("c", "2026-12-05T11:00:00Z", "codex", "wren", None);
        session("d", "2026-11-30T23:00:00Z", "claude", "wren", Some("2"));
        session("e", "2026-12-05T12:00:00Z", "claude", "fern", Some("9"));
        std::fs::create_dir_all(dir(company)).unwrap();
        let line = |session: &str, fox: &str, agent: &str, model: &str, tokens: u64, usd: &str| {
            format!(
                r#"{{"fox":"{fox}","session":"{session}","project":"site","agent":"{agent}","model":"{model}","input":{tokens},"output":0,"cache_write":0,"cache_read":0,"usd":{usd}}}"#
            )
        };
        let month = [
            line("a", "wren", "claude", "claude-sonnet-4-5", 100, "1.5"),
            line("b", "wren", "claude", "claude-opus-4-1", 50, "2.0"),
            line("b", "wren", "claude", "claude-sonnet-4-5", 300, "0.5"),
            line("c", "wren", "codex", "gpt-5", 10, "null"),
            line("d", "wren", "claude", "claude-sonnet-4-5", 10, "1.0"),
            line("e", "fern", "claude", "claude-sonnet-4-5", 10, "9.0"),
        ]
        .join("\n");
        std::fs::write(month_file(company, "2026-12"), month + "\n").unwrap();
        std::fs::write(month_file(company, "2026-11"), line("d", "wren", "claude", "claude-sonnet-4-5", 10, "4.25") + "\n").unwrap();
        std::fs::write(month_file(company, "2026-10"), line("e", "fern", "claude", "claude-sonnet-4-5", 10, "3") + "\n").unwrap();

        let costs = fox_costs(company, "wren", "2026-12");
        assert_eq!(costs.usd, 5.0);
        assert!(costs.unpriced);
        assert_eq!(costs.by_day.len(), 31);
        // Session d started in November: its December usage counts on the 1st.
        assert_eq!((costs.by_day[0], costs.by_day[2], costs.by_day[4]), (1.0, 1.5, 2.5));
        let agents: Vec<(&str, Vec<&str>, u64, f64)> =
            costs.by_agent.iter().map(|a| (a.agent.as_str(), a.models.iter().map(String::as_str).collect(), a.tokens, a.usd)).collect();
        assert_eq!(
            agents,
            [("claude", vec!["claude-sonnet-4-5", "claude-opus-4-1"], 460, 5.0), ("codex", vec!["gpt-5"], 10, 0.0)]
        );
        let tasks: Vec<(Option<&str>, usize, f64)> =
            costs.by_task.iter().map(|t| (t.task.as_deref(), t.sessions, t.usd)).collect();
        assert_eq!(tasks, [(Some("4"), 2, 4.0), (Some("2"), 1, 1.0), (None, 1, 0.0)]);

        assert_eq!(fox_past_months(company, "wren", "2026-12"), [("2026-11".to_string(), 4.25), ("2026-10".to_string(), 0.0)]);
        let runs = fox_runs(company, "wren");
        let runs: Vec<&str> = runs.iter().map(|run| run.session.id.as_str()).collect();
        assert_eq!(runs, ["c", "b", "a", "d"]);
        assert_eq!(fox_runs(company, "wren")[1].usd, Some(2.5));
        assert_eq!(task_runs(company, "site", "4").len(), 2);
    }

    #[test]
    fn months_have_their_days_and_csv_quotes_what_it_must() {
        assert_eq!((days_in_month("2026-12"), days_in_month("2026-11"), days_in_month("2028-02"), days_in_month("2100-02")), (31, 30, 29, 28));
        assert_eq!(days_in_month("nonsense"), 31);
        let rows = vec![
            vec!["kind".to_string(), "name".into(), "usd".into()],
            vec!["task".to_string(), "Banner, \"wide\"".into(), "2.50".into()],
        ];
        assert_eq!(to_csv(&rows), "kind,name,usd\ntask,\"Banner, \"\"wide\"\"\",2.50\n");
        let rows = vec![vec!["=HYPERLINK(\"x\")".to_string(), "@SUM(A1)".into(), "-1".into(), "ok".into()]];
        assert_eq!(to_csv(&rows), "\"'=HYPERLINK(\"\"x\"\")\",'@SUM(A1),'-1,ok\n");
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    fn any_on_limit() -> OnLimit {
        let k: u8 = kani::any();
        kani::assume(k < 3);
        match k {
            0 => OnLimit::Pause,
            1 => OnLimit::Ask,
            _ => OnLimit::KeepGoing,
        }
    }

    #[kani::proof]
    fn stops_is_overflow_free_monotone_and_respects_keep_going() {
        let on_limit = any_on_limit();
        let limit: u64 = kani::any();
        let extra: u64 = kani::any();
        let used: u64 = kani::any();

        let stopped = stops(on_limit, limit, extra, used);
        if on_limit == OnLimit::KeepGoing {
            assert!(!stopped);
        } else {
            if used < limit {
                assert!(!stopped);
            }
            if used == u64::MAX {
                assert!(stopped);
            }
            let used2: u64 = kani::any();
            kani::assume(used2 >= used);
            if stopped {
                assert!(stops(on_limit, limit, extra, used2));
            }
            let extra2: u64 = kani::any();
            kani::assume(extra2 >= extra);
            if !stopped {
                assert!(!stops(on_limit, limit, extra2, used));
            }
        }
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn on_limit_defaults_to_pause_and_round_trips() {
        let flag: Option<bool> = kani::any();
        let word_kind: u8 = kani::any();
        kani::assume(word_kind < 4);
        let word = match word_kind {
            0 => None,
            1 => Some("ask"),
            2 => Some("pause"),
            _ => Some("other"),
        };
        let mode = OnLimit::read_flag(flag, word);
        if flag == Some(false) {
            assert_eq!(mode, OnLimit::KeepGoing);
        } else if word == Some("ask") {
            assert_eq!(mode, OnLimit::Ask);
        } else {
            assert_eq!(mode, OnLimit::Pause);
        }
    }
}
