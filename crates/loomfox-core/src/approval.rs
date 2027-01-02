//! Approvals: `companies/{c}/approvals/{n}-{slug}.md`, one file per decision a fox asks you to make.
//!
//! ```text
//! +++
//! kind = "publish"                    # publish, hire, budget, decision, browser, connector, access or simulator
//! title = "Publish Episode 15 to YouTube"
//! summary = "Eight-minute episode, three acts."
//! on_approval = "Bram uploads it as public and posts the link."
//! risks = "Uses a music clip with an unconfirmed licence."
//! requested_by = "piper"              # a fox id
//! channel = "episode-15"              # optional links
//! project = "booking"
//! task = "3"
//! files = ["script-ep15.md"]          # relative to the company folder
//! decide_by = "2026-12-11T18:00:00Z"  # optional
//! status = "pending"                  # pending, approved, changes_requested, declined or snoozed
//! snoozed_until = "…"                 # with snoozed
//! asked = "piper"                     # a fox asked to recommend
//! decision_note = "…"
//! decided_at = "…"
//! created = "…"
//! plan = "k-1765600000"               # optional: the plan it is a step of (approvals filed together)
//! step = 2                            # its place in that plan, from 1
//! assignee = "theo"                   # optional: the fox who gets the work once approved
//! told = "reed"                       # who was sent your decision (once, by `follow_up`)
//! not_started = "Theo is paused"      # why the run that should follow it didn't start
//!
//! [hire]                              # kind = "hire" only: the proposed fox
//! fox = "translator"                  # its id; the folder exists with status = "pending"
//! name = "Translator"
//! role = "Translator"
//! reports_to = "piper"
//! skills = ["subtitles", "glossary"]
//! connectors = ["Google Drive (read)"]
//! budget_usd = 40
//! why = "Episodes 16–20 need Japanese and Korean subtitles."
//!
//! [browser]                           # kind = "browser" only: a step in the Loomfox browser
//! fox = "rae"                         # the worker that wants to take it
//! action = "send"                     # a `browser::ACTIONS` key
//! host = "kilnsupply.example.com"
//! url = "https://kilnsupply.example.com/quote"
//! detail = "Click “Request a quote”"
//! used = false                        # an approved step, once taken
//!
//! [connector]                         # kind = "connector" only: approving gives it to the bot
//! id = "mailchimp"                    # a connectors list id
//! fox = "wren"
//! access = "read"                     # read, ask or write
//!
//! [access]                            # kind = "access" only: something a bot can't get past without you
//! kind = "folder_trust"               # folder_trust, command, git or macos ([`AccessKind`])
//! fox = "mira"                        # one item per bot and folder (or project) ([`ask_folder`])
//! agent = "Claude Code"
//! target = "/Users/me/loomfox/…/channels/contribution"   # a folder, a command line or a host
//! place = "#contribution"             # where, in words
//! why = "Your message to Mira is waiting"
//! post = "p18f…"                      # the channel post it was woken for: Allow wakes it again
//! thread = "p18f…"
//! project = "forge"                   # a project run held before it started: Allow starts it
//! task = "2-pr-checklist"
//! prompt = "…"
//! session = "…/sessions/2026-12-12-193507-761b78.jsonl"   # a live session stopped at the prompt
//!
//! [simulator]                         # kind = "simulator" only: a bot asks to drive a simulator
//! fox = "fern"
//! device = "iPhone 16 Pro"
//! udid = "9726309D-…"
//! action = "use"                      # `simulator::REASK` keys ask again every time
//! detail = "Install /tmp/Other.app"   # what a re-ask is about
//! why = "The task asks to check the booking flow on a phone before review."
//! scope = "task"                      # set by the answer: task (Allow for this task) or once
//! used = false                        # a once grant, after its step
//!
//! [[questions]]                       # asked before deciding: the status stays pending
//! by = "GOD"
//! text = "Is this for local or remote on PR?"
//! at = "2026-12-12T22:01:00Z"
//! mail = "m18f…"                      # the mail that asked: a plain reply to it is the answer
//! answer = "Remote. Nadia checks each PR on GitHub."
//! answered_at = "2026-12-12T22:02:00Z"
//! +++
//!
//! Anything else the fox wants you to read, in markdown.
//! ```
//!
//! Like tasks, new files are created exclusively and changes re-read the file and replace it
//! atomically ([`crate::write_atomic`]: a symlink in the folder is replaced, never written
//! through). One change at a time ([`crate::record_lock`]), and the first answer stands: a later
//! one is refused.
//!
//! Hiring: when a fox asks for a new fox, the fox's folder is made at once with
//! `status = "pending"` (it shows in the org chart as waiting for you, and can't be given tasks
//! or started). Approving clears the status; declining moves the folder to the Trash.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::record_lock::RecordLock;
use crate::time;

pub mod blocks;
pub mod command;
pub mod command_rules;
pub mod program_rules;
pub mod outcome;
pub use command::{ALLOWED_ONCE, ALWAYS_ALLOWED, CommandAnswer, NewCommandAsk, answer_command, ask_command};
pub use outcome::{Carried, Outcome, Try};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Publish,
    Hire,
    Budget,
    #[default]
    Decision,
    /// A step in the Loomfox browser that a worker's browser rules say to ask about.
    Browser,
    /// A connector from the connectors list that a worker asks to be given.
    Connector,
    /// Something a bot can't get past without you ("Access"): its agent's folder-trust question,
    /// and later a command its agent asks to run, git's sign-in, or a macOS privacy block
    /// ([`AccessKind`]). Only you answer it: Allow (or the kind's own action), or Not now.
    Access,
    /// A bot asks to drive an iOS simulator ([`SimulatorAsk`], `simulator::gate`).
    Simulator,
}

impl Kind {
    pub const ALL: [Kind; 8] =
        [Self::Publish, Self::Hire, Self::Budget, Self::Decision, Self::Browser, Self::Connector, Self::Access, Self::Simulator];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Publish => "publish",
            Self::Hire => "hire",
            Self::Budget => "budget",
            Self::Decision => "decision",
            Self::Browser => "browser",
            Self::Connector => "connector",
            Self::Access => "access",
            Self::Simulator => "simulator",
        }
    }

    /// The verb on the approve button: "Approve and publish", "Approve hire", …
    pub fn approve_label(self) -> &'static str {
        match self {
            Self::Publish => "Approve and publish",
            Self::Hire => "Approve hire",
            Self::Budget => "Approve and raise",
            Self::Decision => "Approve",
            Self::Browser => "Allow",
            Self::Connector => "Connect",
            Self::Access => "Allow",
            Self::Simulator => "Allow for this task",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == text)
            .ok_or_else(|| format!("An approval's kind is publish, hire, budget, decision, browser, connector, access or simulator, not {text}."))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Pending,
    Approved,
    ChangesRequested,
    Declined,
    Snoozed,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::ChangesRequested => "changes_requested",
            Self::Declined => "declined",
            Self::Snoozed => "snoozed",
        }
    }

    /// "Waiting for you", "Approved", …
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Waiting for you",
            Self::Approved => "Approved",
            Self::ChangesRequested => "Changes requested",
            Self::Declined => "Declined",
            Self::Snoozed => "Snoozed",
        }
    }

    /// Decided: nothing more to do.
    pub fn decided(self) -> bool {
        matches!(self, Self::Approved | Self::ChangesRequested | Self::Declined)
    }
}

/// The connector a connector approval asks for: a connectors list id, the worker to give it to,
/// and its access level there (`read`, `ask` or `write`, as on the worker's Connectors tab).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectorAsk {
    pub id: String,
    pub fox: String,
    pub access: String,
}

/// What an access request is about. Each is the same item with its own actions:
/// - `Command`: an agent's tool-permission question its permission hook files and waits on
///   ([`command::ask_command`], "Nadia wants to run `git push origin task/2`"): Allow once,
///   Always allow for this bot, Deny.
/// - `Git`: git couldn't sign in or reach a host for a project ("certificate not trusted"):
///   Open in Terminal, Retry. The bot goes on from what it last fetched.
/// - `Macos`: macOS kept a bot out of a folder under Desktop, Documents, Downloads or iCloud
///   Drive: Open System Settings at Files and Folders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessKind {
    /// The agent asks once before it works in a folder it hasn't seen ([`ask_folder`]).
    #[default]
    FolderTrust,
    Command,
    Git,
    Macos,
}

impl AccessKind {
    /// After "Access · ": "folder trust", "command", "git", "macOS".
    pub fn words(self) -> &'static str {
        match self {
            Self::FolderTrust => "folder trust",
            Self::Command => "command",
            Self::Git => "git",
            Self::Macos => "macOS",
        }
    }
}

/// An access request: what a bot can't get past without you. Which bot, its agent, what it is
/// about (`target`: a folder, a command line or a host), where and why it waits, and what to do
/// once you allow it: wake the bot again for `post`, start the held project run (`project`,
/// `task`, `prompt`), or end the `session` stopped at the agent's prompt. When it was asked is
/// the item's `created`; its state is the item's status (pending, allowed, or Not now).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessRequest {
    #[serde(default)]
    pub kind: AccessKind,
    pub fox: String,
    /// The agent's name, as you know it: "Claude Code", "Codex".
    pub agent: String,
    pub target: String,
    /// Where, in words: "#contribution", or a project's name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub place: String,
    /// What waits on it, one line: "Your message to Mira is waiting".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Other bots waiting on the same folder, after the first (`fox`, `agent`, `post`, ...): one
    /// item asks for the folder, not one per bot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<Waiter>,
    /// A command request's folder, where its agent runs it: only from its record
    /// ([`command::shown`]), never written to the company folder.
    #[serde(default, skip)]
    pub cwd: String,
    /// Whether `cwd` is inside the run's own project folder, as the hook found it: only from the
    /// record. When it isn't, the request is opened in full before it can be allowed.
    #[serde(default, skip)]
    pub cwd_usual: bool,
    /// Whether Always allow can be offered for this command request: only from the record
    /// ([`command::CommandRecord::can_always`]), never the company folder.
    #[serde(default, skip)]
    pub always: bool,
    /// When Always allow is offered for the connector this MCP call goes to instead, its server
    /// (`sume`) and its name ("Sume"): only from the record
    /// ([`command::CommandRecord::connector`]), never the company folder.
    #[serde(default, skip)]
    pub connector: String,
    #[serde(default, skip)]
    pub connector_name: String,
    /// What that connector reaches, in a line (its URL, or its command): shown beside its
    /// Always allow.
    #[serde(default, skip)]
    pub connector_shown: String,
    /// When Always allow is offered for every call of the agent's own tool this asks for
    /// instead (`Edit`, `WebFetch`): that tool. Only from the record.
    #[serde(default, skip)]
    pub tool_rule: String,
    /// For a file change, the folder that Always allow is for: the one the bot was started in.
    #[serde(default, skip)]
    pub tool_folder: String,
    /// The file a file change is to, as its call names it.
    #[serde(default, skip)]
    pub input_path: String,
    /// The programs Always allow would save for it ("gh", "loomfox"), each one no rule covers
    /// yet: only from the record ([`command::CommandRecord::always_programs`]).
    #[serde(default, skip)]
    pub programs: Vec<String>,
    /// Whether rules already cover every program it runs, though it still asked (a deny rule in
    /// your Claude Code settings matched): only from the record.
    #[serde(default, skip)]
    pub covered: bool,
    /// Whether the call itself could have an Always allow rule (no program that never can, and
    /// nothing the shell would expand), wherever it runs: only from the record.
    #[serde(default, skip)]
    pub plain: bool,
    /// What a Bash call asks besides its command and description, as JSON ("timeout",
    /// "dangerouslyDisableSandbox"): only from the record, shown on its page.
    #[serde(default, skip)]
    pub extra: String,
    /// A command request's tool, as its agent names it: "Bash", "WebFetch".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool: String,
    /// A command request's [`command::call_hash`]: in the company folder only as
    /// filed; the screens take it from the request's record ([`command::shown`]).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
    /// A git or macOS request's problem: `certificate`, `sign_in` or `ssh_key`
    /// ([`crate::blockers::GitProblem`]), or the protected folder macOS keeps ("Documents").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub problem: String,
    /// A git request's operation: `fetch`, `push` or `clone`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub op: String,
    /// How many times git failed this way since the request was filed.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub failures: u32,
    /// When a command request nobody answers is denied ([`command::ask_command`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
}

/// A bot that waits on a folder-trust request besides the first one: what the first one's own
/// fields say about it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiter {
    pub fox: String,
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

impl AccessRequest {
    /// Every bot waiting on it, the first one first.
    pub fn waiters(&self) -> Vec<Waiter> {
        let first = Waiter { fox: self.fox.clone(), agent: self.agent.clone(), post: self.post.clone(), thread: self.thread.clone(), session: self.session.clone() };
        std::iter::once(first).chain(self.also.iter().cloned()).collect()
    }

    /// Sets who waits: the first of `waiters` becomes the item's own bot. Needs at least one.
    fn set_waiters(&mut self, waiters: Vec<Waiter>) {
        let mut waiters = waiters.into_iter();
        if let Some(first) = waiters.next() {
            self.fox = first.fox;
            self.agent = first.agent;
            self.post = first.post;
            self.thread = first.thread;
            self.session = first.session;
        }
        self.also = waiters.collect();
    }
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// "Mira, Nadia and Theo".
pub fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The fox a hire approval proposes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hire {
    pub fox: String,
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub reports_to: String,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub connectors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_usd: Option<f64>,
    #[serde(default)]
    pub why: String,
}

/// The browser step a browser approval asks about. Approving it lets the worker take that one
/// step; see `browser::gate`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserStep {
    pub fox: String,
    pub action: String,
    pub host: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub detail: String,
    /// Approved and taken.
    #[serde(default)]
    pub used: bool,
}

/// How long a simulator grant lasts: the rest of the task, or one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Task,
    Once,
}

/// What a simulator approval asks: `fox` wants to drive `device`. `action` is `use` for the
/// first use in a task, or one of `simulator::REASK`, which ask every time. The user's answer
/// sets `scope`; a once grant is `used` after its step.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimulatorAsk {
    pub fox: String,
    pub device: String,
    #[serde(default)]
    pub udid: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    #[serde(default)]
    pub used: bool,
}

/// A message from an agent held until you approve it: one that reaches past its goal, goes to
/// everyone, comes too fast, or comes from an agent session Loomfox doesn't know.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HeldMail {
    pub from: String,
    pub from_name: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body: String,
    /// The handle it was sent to (`@company` when missing: the first held messages).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to: String,
    /// The mailboxes it goes to (handles), as resolved when it was sent. Empty: every running
    /// session at the time you approve.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boxes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<crate::mail::Kind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
}

/// Plain words for who asked, when it isn't a worker: an agent session's handle, as an
/// agent's held message files it (`agent:unregistered`, or `dispatch:<n>` for a run with no
/// worker), or "You" for GOD (your own agent session's browser steps ask as you). None for a
/// worker id.
pub fn requester_words(requested_by: &str) -> Option<String> {
    if requested_by == crate::fox::GOD {
        return Some("You".into());
    }
    if requested_by == YOU_FROM_TERMINAL {
        return Some(crate::channel::YOU_FROM_TERMINAL.into());
    }
    if requested_by == crate::orchestrate::UNREGISTERED_HANDLE {
        return Some("An unregistered agent session".into());
    }
    if requested_by == crate::channel::UNVERIFIED {
        return Some(crate::channel::UNVERIFIED_NAME.into());
    }
    let n: u32 = requested_by.strip_prefix("dispatch:")?.parse().ok()?;
    Some(format!("Run #{n} (no bot)"))
}

/// A question you asked the one who asks before deciding (Ask Reed): the approval stays
/// pending; their answer (`loomfox approval answer`, or a reply to `mail`) is kept with it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Question {
    /// Who asked: you (`GOD`).
    #[serde(default)]
    pub by: String,
    pub text: String,
    #[serde(default)]
    pub at: String,
    /// The id of the mail that carried it to them, so a plain reply to it still lands here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<String>,
}

/// The front matter, as stored.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Meta {
    kind: Kind,
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    on_approval: String,
    #[serde(default)]
    risks: String,
    #[serde(default)]
    requested_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decide_by: Option<String>,
    #[serde(default)]
    status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snoozed_until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decision_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decided_at: Option<String>,
    #[serde(default)]
    created: String,
    // Plain values before the tables below: TOML can't have a value after a table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    step: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    told: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    not_started: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hire: Option<Hire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mail: Option<HeldMail>,
    /// A workflow run waiting on it: `{workflow}/{run}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workflow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    browser: Option<BrowserStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connector: Option<ConnectorAsk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    access: Option<AccessRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    simulator: Option<SimulatorAsk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    outcome: Option<Outcome>,
    // Arrays of tables: last, after every other table.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    questions: Vec<Question>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tries: Vec<Try>,
}

/// An approval, read from its file.
#[derive(Clone, Debug, PartialEq)]
pub struct Approval {
    pub n: u32,
    /// `{n}-{slug}`.
    pub stem: String,
    pub kind: Kind,
    pub title: String,
    pub summary: String,
    pub on_approval: String,
    pub risks: String,
    pub requested_by: String,
    pub channel: Option<String>,
    pub project: Option<String>,
    pub task: Option<String>,
    pub files: Vec<String>,
    pub decide_by: Option<String>,
    pub status: Status,
    pub snoozed_until: Option<String>,
    pub asked: Option<String>,
    pub decision_note: Option<String>,
    pub decided_at: Option<String>,
    pub created: String,
    pub hire: Option<Hire>,
    pub mail: Option<HeldMail>,
    /// A workflow run waiting on it: `{workflow}/{run}`. Its Request changes is "Send back".
    pub workflow: Option<String>,
    pub browser: Option<BrowserStep>,
    pub connector: Option<ConnectorAsk>,
    pub access: Option<AccessRequest>,
    pub simulator: Option<SimulatorAsk>,
    /// The plan it is a step of: approvals filed together share it. None for one filed alone.
    pub plan: Option<String>,
    /// Its place in the plan, from 1.
    pub step: Option<u32>,
    /// The fox who gets the work once it is approved, when the one who asked named one.
    pub assignee: Option<String>,
    /// Who was sent your decision ([`follow_up`]): a fox id or a session's handle.
    pub told: Option<String>,
    /// Why the run that should follow your decision (the assignee's task, or waking the one who
    /// asked) didn't start; None when it did, or none should.
    pub not_started: Option<String>,
    /// What you asked before deciding, oldest first, with their answers.
    pub questions: Vec<Question>,
    /// Your answer, while it isn't carried out to the end: being carried out, or stopped partway.
    /// None once it is, and for one still waiting.
    pub outcome: Option<Outcome>,
    /// Your answers that didn't work, oldest first.
    pub tries: Vec<Try>,
    pub body: String,
    pub file: PathBuf,
    /// Whether its status is one Loomfox can vouch for: waiting, declined, or decided with a
    /// record of your answer ([`resolve`]). A decision with none (from before Loomfox kept them,
    /// or a file a bot made) reads as its file says but allows nothing ([`Approval::allows`]).
    pub verified: bool,
}

impl Approval {
    /// Whether it is approved, by you, as Loomfox kept: what a grant (a browser step, the
    /// simulator, a workflow step) goes by.
    pub fn allows(&self) -> bool {
        self.status == Status::Approved && self.verified
    }

    /// Waiting on you now: pending, or snoozed until a time that has passed.
    pub fn waiting(&self, now: u64) -> bool {
        // A command request past its time was denied by its hook, even if the hook couldn't
        // say so (it was stopped): nothing waits on it any more.
        if command::expired(self, now) {
            return false;
        }
        match self.status {
            Status::Pending => true,
            Status::Snoozed => !self.snoozed(now),
            _ => false,
        }
    }

    /// Snoozed and not due yet.
    pub fn snoozed(&self, now: u64) -> bool {
        self.status == Status::Snoozed
            && self.snoozed_until.as_deref().and_then(time::parse_rfc3339).is_some_and(|until| until > now)
    }

    /// The question you asked that waits for its answer, if one does.
    pub fn open_question(&self) -> Option<&Question> {
        self.questions.iter().rev().find(|question| question.answer.is_none())
    }

    /// Every question you asked has its answer (and there was one).
    pub fn answered(&self) -> bool {
        !self.questions.is_empty() && self.open_question().is_none()
    }
}

/// The approval a mail's subject names: "Approval #5: …", as your decision's mail is titled
/// ([`crate::decided::follow_up`]) and a question's is, or "Re: Approval #5: …", a reply to one.
pub fn number_in_subject(subject: &str) -> Option<u32> {
    let mut rest = subject.trim();
    while let Some(after) = rest.strip_prefix("Re: ") {
        rest = after.trim_start();
    }
    let digits = rest.strip_prefix("Approval #")?;
    let end = digits.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(digits.len());
    if !digits[end..].starts_with(':') && end != digits.len() {
        return None;
    }
    digits[..end].parse().ok().filter(|n| *n > 0)
}

/// What a mail to you answers, when it is about an approval: the approval, and the question it
/// answers when it replies to one's mail (`reply_to`). Read from the approvals and the mail's
/// own subject: a reply keeps the subject of what it answers.
pub fn about_mail<'a>(approvals: &'a [Approval], mail: &crate::mail::Mail) -> Option<(&'a Approval, Option<usize>)> {
    if let Some(reply_to) = mail.reply_to.as_deref() {
        for item in approvals {
            if let Some(ix) = item.questions.iter().position(|question| question.mail.as_deref() == Some(reply_to)) {
                return Some((item, Some(ix)));
            }
        }
    }
    let n = number_in_subject(&mail.subject)?;
    approvals.iter().find(|item| item.n == n).map(|item| (item, None))
}

/// What a new approval starts with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewApproval {
    pub kind: Kind,
    pub title: String,
    pub summary: String,
    pub on_approval: String,
    pub risks: String,
    pub requested_by: String,
    pub channel: Option<String>,
    pub project: Option<String>,
    pub task: Option<String>,
    pub files: Vec<String>,
    pub decide_by: Option<String>,
    pub hire: Option<Hire>,
    pub mail: Option<HeldMail>,
    /// A workflow run waiting on it: `{workflow}/{run}`. Its Request changes is "Send back".
    pub workflow: Option<String>,
    pub browser: Option<BrowserStep>,
    pub connector: Option<ConnectorAsk>,
    pub access: Option<AccessRequest>,
    pub simulator: Option<SimulatorAsk>,
    pub plan: Option<String>,
    pub step: Option<u32>,
    pub assignee: Option<String>,
    pub body: String,
}

pub fn dir(company: &Path) -> PathBuf {
    company.join("approvals")
}

fn parse_name(name: &str) -> Option<(u32, String)> {
    let stem = name.strip_suffix(".md")?;
    let (n, slug) = stem.split_once('-')?;
    let n: u32 = n.parse().ok()?;
    (!slug.is_empty() && n > 0).then(|| (n, stem.to_string()))
}

fn parse_file(text: &str) -> Option<(Meta, String)> {
    let rest = text.strip_prefix("+++\n").or_else(|| text.strip_prefix("+++\r\n"))?;
    let end = rest.find("\n+++")?;
    let meta: Meta = toml::from_str(&rest[..end]).ok()?;
    let body = rest[end + 4..].trim_start_matches(['\r', '\n']).trim_end().to_string();
    Some((meta, body))
}

fn render(meta: &Meta, body: &str) -> Result<String, String> {
    let toml = toml::to_string(meta).map_err(|error| error.to_string())?;
    let body = body.trim();
    Ok(if body.is_empty() { format!("+++\n{toml}+++\n") } else { format!("+++\n{toml}+++\n\n{body}\n") })
}

fn from(n: u32, stem: String, meta: Meta, body: String, file: PathBuf) -> Approval {
    Approval {
        n,
        stem,
        kind: meta.kind,
        title: meta.title,
        summary: meta.summary,
        on_approval: meta.on_approval,
        risks: meta.risks,
        requested_by: meta.requested_by,
        channel: meta.channel,
        project: meta.project,
        task: meta.task,
        files: meta.files,
        decide_by: meta.decide_by,
        status: meta.status,
        snoozed_until: meta.snoozed_until,
        asked: meta.asked,
        decision_note: meta.decision_note,
        decided_at: meta.decided_at,
        created: meta.created,
        hire: meta.hire,
        mail: meta.mail,
        workflow: meta.workflow,
        browser: meta.browser,
        connector: meta.connector,
        access: meta.access,
        simulator: meta.simulator,
        plan: meta.plan,
        step: meta.step,
        assignee: meta.assignee,
        told: meta.told,
        // The line for a Loomfox that knows no outcome says nothing beside one.
        not_started: meta.not_started.filter(|why| meta.outcome.is_none() || why != outcome::CANT_TELL),
        questions: meta.questions,
        outcome: meta.outcome,
        tries: meta.tries,
        body,
        file,
        verified: true,
    }
}

/// What the record of who asked for an approval holds ([`crate::kept`]): its stem, who and what
/// kind. What it asks may change as it waits (a folder ask gathers bots), who asked never does.
fn request_digest(stem: &str, requested_by: &str, kind: Kind) -> String {
    crate::kept::digest(&(stem, requested_by, kind))
}

/// What the record of your decision on an approval holds: the decision, and all it says yes to
/// (what it asks, for whom, its body), so a file edited after you answered matches none. Not
/// who asked (its own record) or what is only bookkeeping: who was told, why a run didn't
/// start, what came of the answer, the task given to it after (but a grant's task is in it).
fn decision_digest(stem: &str, meta: &Meta, body: &str) -> String {
    let mut asked = meta.clone();
    asked.requested_by.clear();
    // A grant for a browser step or the simulator is for its task; other kinds get their task
    // after you answer.
    if !matches!(meta.kind, Kind::Browser | Kind::Simulator) {
        asked.task = None;
    }
    asked.asked = None;
    asked.told = None;
    asked.not_started = None;
    asked.outcome = None;
    asked.questions.clear();
    asked.tries.clear();
    // A one-time grant being used is in it: the app's gate marks it, and a bot that marks it
    // unused again has it wait for you.
    crate::kept::digest(&(stem, &asked, body))
}

/// The company folder an approval file (`company/approvals/{stem}.md`) is in.
fn company_of(file: &Path) -> Option<&Path> {
    file.parent()?.parent()
}

/// The records Loomfox kept of a company's approvals: who asked, and your decisions.
struct Records {
    requests: std::collections::HashMap<String, String>,
    decisions: std::collections::HashMap<String, String>,
}

impl Records {
    fn of(company: &Path) -> Records {
        use crate::kept::{self, Kind as Kept};
        Records { requests: kept::all(Kept::Request, company), decisions: kept::all(Kept::Decision, company) }
    }

    fn asker_kept(&self, stem: &str, meta: &Meta) -> bool {
        self.requests.get(stem) == Some(&request_digest(stem, &meta.requested_by, meta.kind))
    }

    fn decision_kept(&self, stem: &str, meta: &Meta, body: &str) -> bool {
        self.decisions.get(stem) == Some(&decision_digest(stem, meta, body))
    }
}

/// Reads an approval's front matter as Loomfox kept it; returns whether its status is one
/// Loomfox vouches for ([`Approval::verified`]).
///
/// Who asked counts only with a record of the asking (the app's, or the session host's for its
/// own bot's session); any other asker is [`crate::channel::UNVERIFIED`], told nothing of your
/// decision. An unregistered agent session claims no one, so it stays.
///
/// A decision counts only with a record of yours matching it. One Loomfox kept the asking of
/// and not the answer (a bot wrote it, or edited what it asks after you answered) waits for you
/// as if it weren't there. One with no record at all (filed before Loomfox kept them, or a
/// file a bot made whole) reads as its file says, unverified: it grants nothing and carries
/// nothing out. A decline needs none (a bot's own hook says no to a command that timed out),
/// as it starts nothing, nor Loomfox closing a git request when git works again (from any
/// process), which grants nothing.
fn resolve_meta(records: &Records, stem: &str, meta: &mut Meta, body: &str) -> bool {
    if meta.requested_by != crate::orchestrate::UNREGISTERED_HANDLE && !records.asker_kept(stem, meta) {
        meta.requested_by = crate::channel::UNVERIFIED.into();
    }
    if matches!(meta.status, Status::Pending | Status::Declined) || records.decision_kept(stem, meta, body) {
        return true;
    }
    let git_works = meta.kind == Kind::Access && meta.status == Status::Approved && meta.decision_note.as_deref() == Some(blocks::GIT_WORKS);
    if git_works || !records.requests.contains_key(stem) {
        return false;
    }
    meta.status = Status::Pending;
    meta.decided_at = None;
    meta.snoozed_until = None;
    meta.decision_note = None;
    meta.outcome = None;
    true
}

/// Who asked, for an approval you file from the `loomfox` command line outside every session
/// ([`crate::activity::your_origin`]): you, from Terminal, never plain you, as nothing there
/// shows it was you at the keyboard rather than a program a bot left running.
pub const YOU_FROM_TERMINAL: &str = "you:terminal";

/// Who an approval being filed names as asking: you from Terminal when you file it from there.
fn asked_by(requested_by: &str) -> String {
    let requested_by = requested_by.trim();
    if requested_by == crate::fox::GOD && crate::activity::your_origin().is_some() {
        return YOU_FROM_TERMINAL.into();
    }
    requested_by.to_string()
}

/// Keeps, as the session host vouches, that you, from Terminal, filed the hire `stem` of
/// `company` ([`YOU_FROM_TERMINAL`]). Only a hire, only while its file says so, and only once:
/// a record already there (another's ask, or this one's) is never written over.
pub fn keep_terminal_request(company: &Path, stem: &str) -> Result<(), String> {
    if stem.contains(['/', '\\']) || stem.starts_with('.') {
        return Err("No such approval.".into());
    }
    let file = dir(company).join(format!("{stem}.md"));
    let (meta, _) = crate::read_regular(&file).as_deref().and_then(parse_file).ok_or("No such approval.")?;
    if meta.requested_by != YOU_FROM_TERMINAL || meta.kind != Kind::Hire || meta.status != Status::Pending {
        return Err("Only a hire you filed from Terminal, still waiting, is kept from there.".into());
    }
    if crate::kept::all(crate::kept::Kind::Request, company).contains_key(stem) {
        return Err("That approval's asker is kept already.".into());
    }
    crate::kept::keep_vouched(crate::kept::Kind::Request, company, stem, &request_digest(stem, &meta.requested_by, meta.kind));
    Ok(())
}

/// Keeps, as the session host vouches, that `requested_by` asked for the approval `stem` of
/// `company`: only when its file is there and says so.
pub fn keep_request(company: &Path, stem: &str, requested_by: &str, kind: Kind) -> Result<(), String> {
    if stem.contains(['/', '\\']) || stem.starts_with('.') {
        return Err("No such approval.".into());
    }
    let file = dir(company).join(format!("{stem}.md"));
    let (meta, _) = crate::read_regular(&file).as_deref().and_then(parse_file).ok_or("No such approval.")?;
    if meta.requested_by != requested_by || meta.kind != kind {
        return Err("That approval says another asked.".into());
    }
    // Who asks may change as it waits; the session only ever says it is its own bot.
    crate::kept::replace_vouched(crate::kept::Kind::Request, company, stem, &request_digest(stem, requested_by, kind));
    Ok(())
}

/// The company's approvals by number. Files that don't parse (or are symlinks) are skipped.
/// Who asked and your decision are as Loomfox kept them ([`resolve_meta`]).
pub fn list(company: &Path) -> Vec<Approval> {
    let records = Records::of(company);
    let mut out: Vec<Approval> = crate::list_dir(&dir(company))
        .into_iter()
        .filter(|entry| !entry.is_dir)
        .filter_map(|entry| {
            let (n, stem) = parse_name(&entry.name)?;
            let (mut meta, body) = crate::read_regular(&entry.path).as_deref().and_then(parse_file)?;
            let verified = resolve_meta(&records, &stem, &mut meta, &body);
            Some(Approval { verified, ..from(n, stem, meta, body, entry.path) })
        })
        .collect();
    out.sort_by_key(|approval| approval.n);
    out
}

/// One approval by number (`3`) or stem (`3-publish-episode-15`).
pub fn get(company: &Path, key: &str) -> Result<Approval, String> {
    let key = key.trim().trim_start_matches('#');
    list(company)
        .into_iter()
        .find(|approval| approval.n.to_string() == key || approval.stem == key)
        .ok_or_else(|| format!("No approval {key}; see `loomfox approval list`."))
}

fn one_line(label: &str, text: &str) -> Result<(), String> {
    if text.chars().any(char::is_control) {
        return Err(format!("The {label} can't have line breaks."));
    }
    Ok(())
}

/// Files a new approval as pending, numbered one past the highest so far.
pub fn create(company: &Path, new: &NewApproval) -> Result<Approval, String> {
    let title = new.title.trim();
    if title.is_empty() {
        return Err("Give the approval a title.".into());
    }
    one_line("title", title)?;
    if let Some(decide_by) = &new.decide_by
        && time::parse_rfc3339(decide_by).is_none()
    {
        return Err(format!("--decide-by takes a date and time like 2026-12-11T18:00:00Z, not {decide_by}."));
    }
    for file in &new.files {
        let path = Path::new(file);
        if path.is_absolute() || path.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
            return Err(format!("Name files relative to the company folder, without `..`: {file}"));
        }
    }
    if new.kind == Kind::Hire && new.hire.is_none() {
        return Err("A hire approval needs the proposed bot.".into());
    }
    if new.kind == Kind::Browser && new.browser.is_none() {
        return Err("A browser approval needs the step it asks about.".into());
    }
    if new.kind == Kind::Simulator && new.simulator.as_ref().is_none_or(|ask| ask.fox.is_empty()) {
        return Err("A simulator approval needs the bot that asks.".into());
    }
    if new.kind == Kind::Access && new.access.as_ref().is_none_or(|ask| ask.fox.is_empty() || ask.target.is_empty()) {
        return Err("An access request needs the bot and what it asks about.".into());
    }
    match (new.kind, &new.connector) {
        (Kind::Connector, None) => return Err("A connector approval needs the connector it asks for.".into()),
        (Kind::Connector, Some(ask)) => {
            crate::worker::entry(&ask.id).ok_or_else(|| format!("{} isn't in the connectors list.", ask.id))?;
            if !matches!(ask.access.as_str(), "read" | "ask" | "write") {
                return Err(format!("A connector's access is read, ask or write, not {}.", ask.access));
            }
        },
        _ => {},
    }
    let dir = dir(company);
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let clean = |text: &str| text.trim().to_string();
    let some = |value: &Option<String>| value.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let meta = Meta {
        kind: new.kind,
        title: title.to_string(),
        summary: clean(&new.summary),
        on_approval: clean(&new.on_approval),
        risks: clean(&new.risks),
        requested_by: asked_by(&new.requested_by),
        channel: some(&new.channel),
        project: some(&new.project),
        task: some(&new.task),
        files: new.files.clone(),
        decide_by: some(&new.decide_by),
        status: Status::Pending,
        created: time::now(),
        hire: new.hire.clone(),
        mail: new.mail.clone(),
        workflow: some(&new.workflow),
        browser: new.browser.clone(),
        simulator: new.simulator.clone(),
        connector: new.connector.clone(),
        access: new.access.clone(),
        plan: some(&new.plan),
        step: new.step,
        assignee: some(&new.assignee),
        ..Meta::default()
    };
    let text = render(&meta, &new.body)?;
    let slug = crate::fox::slug_or(title, "approval");
    let slug: String = slug.chars().take(48).collect::<String>().trim_end_matches(['-', '_']).to_string();
    let mut n =
        crate::list_dir(&dir).iter().filter_map(|entry| parse_name(&entry.name)).map(|(n, _)| n).max().unwrap_or(0);
    loop {
        n += 1;
        let stem = format!("{n}-{slug}");
        let path = dir.join(format!("{stem}.md"));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(text.as_bytes()).and_then(|_| file.sync_all()).map_err(|error| error.to_string())?;
                let item = serde_json::json!({ "company": company, "stem": stem, "requested_by": meta.requested_by, "approval_kind": meta.kind });
                crate::kept::keep(crate::kept::Kind::Request, company, &stem, &request_digest(&stem, &meta.requested_by, meta.kind), &item);
                if let Some(hire) = &new.hire {
                    let mut event = crate::activity::Event::new(crate::activity::verb::HIRE_PROPOSED).fox(Some(&hire.fox));
                    event.by = new.requested_by.clone();
                    crate::activity::append(company, &event.detail(hire.name.clone()));
                }
                return Ok(from(n, stem, meta, new.body.trim().to_string(), path));
            },
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("{}: {error}", dir.display())),
        }
    }
}

/// [`edit`], for a change that is never refused.
fn update(approval: &Approval, change: impl FnOnce(&mut Meta)) -> Result<Approval, String> {
    edit(approval, |meta| {
        change(meta);
        Ok(())
    })
}

/// Reads the approval's file, applies `change` and writes it back, with nobody else editing it
/// meanwhile ([`RecordLock`]). `approval` only says which: what `change` gets is as the file says
/// now, so it looks there at whatever it depends on (is it decided?). Refused by `change`, or not
/// locked in time: nothing is written.
fn edit(approval: &Approval, change: impl FnOnce(&mut Meta) -> Result<(), String>) -> Result<Approval, String> {
    let _lock = lock(approval.file.parent().unwrap_or(&approval.file))?;
    edit_locked(approval, change)
}

/// The one lock on a company's approvals (`dir`, [`dir`]): some changes read several of them, or
/// make one if there is none.
fn lock(dir: &Path) -> Result<RecordLock, String> {
    RecordLock::take(dir, "An approval")
}

/// [`update`], by whoever holds the lock.
fn update_locked(approval: &Approval, change: impl FnOnce(&mut Meta)) -> Result<Approval, String> {
    edit_locked(approval, |meta| {
        change(meta);
        Ok(())
    })
}

/// [`edit`], by whoever holds the lock.
fn edit_locked(approval: &Approval, change: impl FnOnce(&mut Meta) -> Result<(), String>) -> Result<Approval, String> {
    use crate::kept::{self, Kind as Kept};
    let (mut meta, body) = crate::read_regular(&approval.file)
        .as_deref()
        .and_then(parse_file)
        .ok_or_else(|| format!("{} can't be read as an approval.", approval.file.display()))?;
    let company = company_of(&approval.file).map(Path::to_path_buf);
    let stem = approval.stem.as_str();
    // `change` starts from what Loomfox kept, so an edit never makes a bot's decision or asker
    // one Loomfox keeps.
    let records = company.as_deref().map_or(Records { requests: Default::default(), decisions: Default::default() }, Records::of);
    let mut verified = resolve_meta(&records, stem, &mut meta, &body);
    let before = meta.clone();
    change(&mut meta)?;
    let decided_now = (meta.status, &meta.decided_at, &meta.snoozed_until) != (before.status, &before.decided_at, &before.snoozed_until);
    // Kept again when it was kept before, or made by this edit: an unverified one stays so.
    let keep_decision = meta.status != Status::Pending && (decided_now || (verified && before.status != Status::Pending));
    if let Some(company) = &company
        && keep_decision
    {
        kept::replace_vouched(Kept::Decision, company, stem, &decision_digest(stem, &meta, &body));
        verified = verified || decided_now;
    }
    if let Some(company) = &company
        && decided_now
        && meta.status == Status::Pending
    {
        // Waiting again (an answer put back): the old answer's record must not count if a bot
        // writes that answer back.
        kept::forget(Kept::Decision, company, stem);
        verified = true;
    }
    crate::write_atomic(&approval.file, render(&meta, &body)?.as_bytes())
        .map_err(|error| format!("{}: {error}", approval.file.display()))?;
    // After the file, which the session host reads to check who asks; only an asker this edit
    // named, or one Loomfox kept already.
    let asker_kept = before.requested_by != crate::channel::UNVERIFIED && before.requested_by != crate::orchestrate::UNREGISTERED_HANDLE;
    let named = meta.requested_by != before.requested_by || meta.kind != before.kind;
    if let Some(company) = &company
        && meta.requested_by != crate::channel::UNVERIFIED
        && (named || asker_kept)
    {
        let item = serde_json::json!({ "company": company, "stem": stem, "requested_by": meta.requested_by, "approval_kind": meta.kind });
        kept::keep_replacing(Kept::Request, company, stem, &request_digest(stem, &meta.requested_by, meta.kind), &item);
    }
    Ok(Approval { verified, ..from(approval.n, approval.stem.clone(), meta, body, approval.file.clone()) })
}

/// Refuses a change to an approval you have answered.
fn undecided(n: u32, meta: &Meta) -> Result<(), String> {
    if meta.status.decided() { Err(format!("Approval {n} was already decided: {}.", meta.status.label().to_lowercase())) } else { Ok(()) }
}

/// Whether `a` and `b` ask the same thing: every field an action uses (what it asks, for whom,
/// where, its body), apart from bookkeeping (its status, when it was answered or set aside, its
/// questions, what came of an answer).
pub fn same_for_action(a: &Approval, b: &Approval) -> bool {
    let plain = |item: &Approval| Approval {
        verified: true,
        status: Status::Pending,
        questions: Vec::new(),
        snoozed_until: None,
        asked: None,
        decision_note: None,
        decided_at: None,
        outcome: None,
        tries: Vec::new(),
        ..item.clone()
    };
    plain(a) == plain(b)
}

/// Records your decision. `Approved`, `ChangesRequested` or `Declined`; a decided approval
/// can't be decided again. For a hire, approving makes the pending fox a normal one and
/// declining moves its folder to the Trash (`trash`). `approval` is what you decided on: one
/// whose file says anything else is refused.
///
/// One that can't be carried out at all isn't kept: the request still waits for you
/// ([`outcome`]). A held message and what follows are [`crate::decided::answer`]'s, which is
/// what the app, the host and the CLI call.
pub fn decide(
    company: &Path,
    approval: &Approval,
    status: Status,
    note: Option<&str>,
    trash: Option<&Path>,
) -> Result<Approval, String> {
    outcome::done(&outcome::answer(company, approval, status, note, trash)?, None)
}

fn changed(n: u32) -> String {
    format!("Approval {n} changed since it was shown, so nothing was decided. Look at it again.")
}

/// What your decision on `item` does by itself: the bot joins, or its folder goes to the Trash;
/// the connector is given. What is done already is left as it is.
fn carry_out(company: &Path, item: &Approval, trash: Option<&Path>) -> Result<(), outcome::Stop> {
    use outcome::Stop;
    match (item.kind, item.status, &item.hire, &item.connector) {
        (Kind::Hire, Status::Approved, Some(hire), _) => {
            // Each is one write, so it failed whole.
            crate::fox::fox_dir(company, &hire.fox).map_err(Stop::Nothing)?;
            if crate::fox::waits_as_hire(company, &hire.fox) {
                crate::fox::set_pending(company, &hire.fox, false).map_err(Stop::Nothing)?;
                crate::kept::clear_hiring(company, &hire.fox);
                crate::kept::note_hired(company, &hire.fox);
                let event = crate::activity::Event::new(crate::activity::verb::HIRED).fox(Some(&hire.fox));
                crate::activity::append(company, &event.detail(hire.name.clone()));
            }
        },
        (Kind::Hire, Status::Declined, Some(hire), _) => {
            // Gone already on a try before this one.
            let gone = !item.tries.is_empty() && crate::fox::is_pending(company, &hire.fox).is_err();
            if let Some(trash) = trash.filter(|_| !gone) {
                // A hire that dropped its own `pending` line goes too.
                if crate::fox::waits_as_hire(company, &hire.fox) {
                    let _ = crate::fox::set_pending(company, &hire.fox, true);
                }
                // Its record goes first, while its folder is in place to name it, and stays gone.
                crate::kept::forget_hired(company, &hire.fox);
                crate::fox::trash_pending(company, &hire.fox, trash).map_err(Stop::Nothing)?;
                crate::kept::clear_hiring(company, &hire.fox);
            }
        },
        (Kind::Connector, Status::Approved, _, Some(ask)) => grant_connector(company, ask)?,
        _ => {},
    }
    Ok(())
}

/// Gives `ask.fox` the connector `ask.id` at its access level: the company's own if it has it,
/// the globe's switched on for the company if the globe has it, else added from the connectors
/// list (its URL; a local package is a choice made on the Connectors page).
fn grant_connector(company: &Path, ask: &ConnectorAsk) -> Result<(), outcome::Stop> {
    use crate::worker;
    use outcome::Stop;
    let entry = worker::entry(&ask.id).ok_or_else(|| Stop::Nothing(format!("{} isn't in the connectors list.", ask.id)))?;
    let mut stop: fn(String) -> Stop = Stop::Nothing;
    if !worker::usable_connectors(company).iter().any(|connector| connector.id == ask.id) {
        let globe_has = worker::globe_of(company).is_some_and(|globe| worker::globe_connectors(&globe).iter().any(|connector| connector.id == ask.id));
        if globe_has {
            worker::set_shared(company, &ask.id, true).map_err(stop)?;
        } else {
            worker::add_connector(company, worker::Connector::from_entry(entry, false)).map_err(stop)?;
        }
        // The company has it from here on.
        stop = Stop::Partway;
    }
    worker::set_connector(company, &ask.fox, &ask.id, true).map_err(stop)?;
    worker::set_access_level(company, &ask.fox, &ask.id, &ask.access).map_err(Stop::Partway)
}

/// What a folder-trust request starts with ([`ask_folder`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewAccessRequest {
    pub ask: AccessRequest,
    /// The bot's name, for the title.
    pub name: String,
    /// The channel it works for, when it was woken by a post there.
    pub channel: Option<String>,
}

/// The folder-trust request that `fox` waits on for `path` (or, for a project run, for the
/// project: every task has a folder of its own, and one answer covers them) that is still open or
/// set aside with Not now, if there is one.
pub fn folder_ask(company: &Path, fox: &str, path: &str) -> Option<Approval> {
    open_folder_ask(company, fox, None, path)
}

/// Closed by [`merge_folder_asks`]: its bots wait on another item now.
const MERGED: &str = "Merged into ";

/// Whether `item` is a folder-trust request not yet allowed (pending, set aside or snoozed), and
/// not merged into another.
pub fn is_open_folder_ask(item: &Approval) -> bool {
    item.kind == Kind::Access
        && item.status != Status::Approved
        && !item.decision_note.as_deref().is_some_and(|note| note.starts_with(MERGED))
        && item.access.as_ref().is_some_and(|ask| ask.kind == AccessKind::FolderTrust)
}

/// Whether open folder request `item` asks for nothing any more: each bot waiting on it may
/// already work there, by a grant you gave since on another request or in Settings (every bot,
/// this bot's channel folders, this folder, or for a project run the project).
pub fn covered(company: &crate::Company, item: &Approval) -> bool {
    is_open_folder_ask(item)
        && item.access.as_ref().is_some_and(|ask| match &ask.project {
            Some(project) => company.foxes().iter().any(|fox| fox.id == ask.fox && fox.trust_projects.contains(project)),
            None => ask.waiters().iter().all(|waiter| crate::folder_trust::granted(company, &waiter.fox, Path::new(&ask.target))),
        })
}

/// Whether `item` is a folder request you set aside (Not now, or declined): a wider grant
/// covers it only once you say so.
pub fn set_aside(item: &Approval) -> bool {
    matches!(item.status, Status::Declined | Status::Snoozed)
}

/// The folder requests of the company's channels you set aside that its grants now cover
/// ([`covered`]): what Allow asks about before it answers them too.
pub fn set_aside_covered(company: &crate::Company) -> Vec<Approval> {
    list(&company.path).into_iter().filter(|item| set_aside(item) && item.access.as_ref().is_some_and(|ask| ask.project.is_none()) && covered(company, item)).collect()
}

fn open_folder_ask(company: &Path, fox: &str, project: Option<&str>, path: &str) -> Option<Approval> {
    list(company).into_iter().filter(is_open_folder_ask).find(|item| {
        item.access.as_ref().is_some_and(|ask| match (project, ask.project.as_deref()) {
            (Some(wanted), Some(asked)) => ask.fox == fox && wanted == asked,
            (None, None) => same_folder(&ask.target, path) && ask.waiters().iter().any(|waiter| waiter.fox == fox),
            _ => false,
        })
    })
}

/// The open request for the folder `path`, whoever waits on it.
fn open_folder_group(company: &Path, path: &str) -> Option<Approval> {
    list(company).into_iter().filter(is_open_folder_ask).find(|item| item.access.as_ref().is_some_and(|ask| ask.project.is_none() && same_folder(&ask.target, path)))
}

fn same_folder(a: &str, b: &str) -> bool {
    let real = |path: &str| crate::platform::real_path(Path::new(path)).unwrap_or_else(|_| PathBuf::from(path));
    a == b || real(a) == real(b)
}

/// A bot's shown name in `company` ([`crate::fox::shown_name`]).
fn bot_name(company: &Path, fox: &str) -> String {
    crate::fox::shown_name(company, fox)
}

/// A folder request you set aside (Not now) that something new waits on again (your next direct
/// message to its bot): it is back in Needs you. Any other is left as it is.
pub fn ask_again(item: &Approval) -> Result<Approval, String> {
    if item.status != Status::Declined {
        return Ok(item.clone());
    }
    update(item, |meta| {
        if meta.status == Status::Declined {
            meta.status = Status::Pending;
            meta.decision_note = None;
            meta.decided_at = None;
        }
    })
}

/// The words of a card that asks you to let `names` work in `place`'s folder: "Let Nadia and
/// Reed work in #contribution's folder", "Let Theo work in the forge folder".
pub fn folder_card_title(names: &[String], place: &str) -> String {
    let folder = if place.starts_with('#') { format!("{place}'s folder") } else { format!("the {place} folder") };
    format!("Let {} work in {folder}", join_names(names))
}

/// What a folder request says: its title, summary, what allowing does and its risks. One bot
/// waits: its own words. Several wait: one item for the folder, naming them.
fn folder_copy(names: &[String], ask: &AccessRequest, channel: Option<&str>) -> (String, String, String, String) {
    let place = &ask.place;
    let waiters = ask.waiters();
    let agent = &ask.agent;
    if let ([name], true) = (names, waiters.len() == 1) {
        let in_channel = channel.is_some();
        let summary = if let Some(channel) = channel {
            format!("You asked {name} something in #{channel}. {agent} asks once before it works in a folder it hasn't seen, and Loomfox never answers that question for you.")
        } else {
            format!("{name} was starting work in {place}. {agent} asks once before it works in a folder it hasn't seen, and Loomfox never answers that question for you.")
        };
        let reach = if ask.project.is_some() {
            format!("{agent} may read and write files in {place}'s folders when {name} works there. It never reaches above them.")
        } else {
            format!("{agent} may read and write files in this one folder when {name} works here. It never reaches above it.")
        };
        let record = if agent == "Codex" {
            "Codex gets the same answer as a launch flag for this folder. Nothing is written to its settings.".to_string()
        } else {
            format!("Loomfox records it in {agent}'s own settings file, the same record its question would write. Only that one entry changes.")
        };
        let again = if in_channel { format!("{name} starts again at once and answers your message.") } else { format!("{name}'s run starts at once.") };
        return (
            format!("{name}'s {agent} wants to work in the {place} folder"),
            summary,
            [reach, record, again].join("\n"),
            format!("{agent} asks once before it works in a folder it hasn't been told to trust. Loomfox never answers that for you, so the bot waits until you allow it here."),
        );
    }
    let who = join_names(names);
    let folder = if place.starts_with('#') { format!("{place}'s folder") } else { format!("the {place} folder") };
    let mut agents: Vec<&str> = Vec::new();
    for waiter in &waiters {
        if !agents.contains(&waiter.agent.as_str()) {
            agents.push(&waiter.agent);
        }
    }
    let asks = agents.iter().map(|name| name.to_string()).collect::<Vec<_>>();
    let verb = if names.len() == 1 { "is" } else { "are" };
    let asking = if asks.len() == 1 { "asks" } else { "ask" };
    let summary = format!(
        "{who} {verb} waiting to work in {place}. {} {asking} once before they work in a folder they haven't seen, and Loomfox never answers that question for you.",
        join_names(&asks)
    );
    let reach = "Their agents may read and write files in this one folder. They never reach above it.".to_string();
    let mut records = Vec::new();
    if agents.iter().any(|agent| *agent != "Codex") {
        records.push("Loomfox records it in Claude Code's own settings file, the same record its question would write. Only that one entry changes.");
    }
    if agents.contains(&"Codex") {
        records.push("Codex gets the same answer as a launch flag for this folder. Nothing is written to its settings.");
    }
    let again = if channel.is_some() { format!("{who} start again at once and answer your message.") } else { format!("{who}'s runs start at once.") };
    let mut on_approval = vec![reach];
    on_approval.extend(records.into_iter().map(str::to_string));
    on_approval.push(again);
    (
        format!("Let your bots work in {folder}"),
        summary,
        on_approval.join("\n"),
        "Their agents ask once before they work in a folder they haven't been told to trust. Loomfox never answers that for you, so the bots wait until you allow it here.".to_string(),
    )
}

/// Files that `new.ask.fox`'s agent asks you to trust `new.ask.target`, as a Needs you item: one
/// per folder, naming every bot that waits on it (per bot and project for a project run). When
/// there is one already (open, or set aside with Not now), it is kept as it is, with who waits and
/// what it is for brought up to date, and returned.
pub fn ask_folder(company: &Path, new: &NewAccessRequest) -> Result<Approval, String> {
    let _lock = lock(&dir(company))?;
    merge_locked(company);
    let mut ask = new.ask.clone();
    ask.kind = AccessKind::FolderTrust;
    let name = &new.name;
    let agent = ask.agent.clone();
    if ask.place.is_empty() {
        ask.place = match &new.channel {
            Some(channel) => format!("#{channel}"),
            None => Path::new(&ask.target).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| ask.target.clone()),
        };
    }
    let in_channel = new.channel.is_some();
    if ask.why.is_empty() {
        ask.why = if in_channel { format!("Your message to {name} is waiting") } else { format!("{name}'s run in {} is held", ask.place) };
    }
    let found = match ask.project.as_deref() {
        Some(project) => open_folder_ask(company, &ask.fox, Some(project), &ask.target),
        None => open_folder_group(company, &ask.target),
    };
    if let Some(item) = found {
        let old = item.access.clone().unwrap_or_default();
        if ask.project.is_some() {
            if old == ask {
                return Ok(item);
            }
            ask.post = ask.post.or(old.post);
            ask.thread = ask.thread.or(old.thread);
            ask.session = ask.session.or(old.session);
            ask.task = ask.task.or(old.task);
            ask.prompt = ask.prompt.or(old.prompt);
            return update_locked(&item, |meta| {
                meta.access = Some(ask);
                if meta.channel.is_none() {
                    meta.channel = new.channel.clone();
                }
            });
        }
        // One folder, one item: this bot waits on it too, for its newer post.
        let mut group = old.clone();
        let mut waiters = old.waiters();
        let joined = match waiters.iter_mut().find(|waiter| waiter.fox == ask.fox) {
            Some(waiter) => {
                waiter.agent = agent;
                waiter.post = ask.post.clone().or(waiter.post.take());
                waiter.thread = ask.thread.clone().or(waiter.thread.take());
                waiter.session = ask.session.clone().or(waiter.session.take());
                false
            },
            None => {
                waiters.push(Waiter { fox: ask.fox.clone(), agent, post: ask.post.clone(), thread: ask.thread.clone(), session: ask.session.clone() });
                true
            },
        };
        group.set_waiters(waiters);
        group.task = group.task.or(ask.task);
        group.prompt = group.prompt.or(ask.prompt);
        let names: Vec<String> = group.waiters().iter().map(|waiter| if waiter.fox == ask.fox { name.clone() } else { bot_name(company, &waiter.fox) }).collect();
        let channel = item.channel.clone().or(new.channel.clone());
        refresh_group(&mut group, &names, channel.as_deref());
        if group == old && !joined {
            return Ok(item);
        }
        return update_locked(&item, |meta| {
            apply_copy(meta, &group, &names, channel.as_deref());
            meta.access = Some(group);
            if meta.channel.is_none() {
                meta.channel = channel.clone();
            }
            // Another bot waiting is news: it is in Needs you again.
            if joined && meta.status == Status::Declined {
                meta.status = Status::Pending;
                meta.decision_note = None;
                meta.decided_at = None;
            }
        });
    }
    let (title, summary, on_approval, risks) = folder_copy(std::slice::from_ref(name), &ask, new.channel.as_deref());
    create(company, &NewApproval {
        kind: Kind::Access,
        title,
        summary,
        on_approval,
        risks,
        requested_by: ask.fox.clone(),
        channel: new.channel.clone(),
        access: Some(ask),
        ..NewApproval::default()
    })
}

/// What a group says about who waits ("Nadia and Theo are waiting"), kept in `why`.
fn refresh_group(group: &mut AccessRequest, names: &[String], channel: Option<&str>) {
    group.why = match (names, channel) {
        ([one], Some(_)) => format!("Your message to {one} is waiting"),
        ([one], None) => format!("{one}'s run in {} is held", group.place),
        (many, _) => format!("{} are waiting", join_names(many)),
    };
}

fn apply_copy(meta: &mut Meta, group: &AccessRequest, names: &[String], channel: Option<&str>) {
    let (title, summary, on_approval, risks) = folder_copy(names, group, channel);
    meta.title = title;
    meta.summary = summary;
    meta.on_approval = on_approval;
    meta.risks = risks;
    meta.requested_by = group.fox.clone();
}

/// Open folder requests that wait on one folder, one per bot (how they were made before one item
/// asked for the whole folder), become one: the oldest keeps every waiting bot, the others are
/// closed with "Merged into n". Safe to run again; reading the list never calls it.
pub fn merge_folder_asks(company: &Path) {
    // Being changed right now: next time. Tried once, so it never holds up the window, nor uses
    // a click's wait.
    if dir(company).is_dir()
        && let Some(_lock) = RecordLock::try_take(&dir(company))
    {
        merge_locked(company);
    }
}

fn merge_locked(company: &Path) {
    let mut open: Vec<Approval> = list(company).into_iter().filter(is_open_folder_ask).filter(|item| item.access.as_ref().is_some_and(|ask| ask.project.is_none())).collect();
    open.sort_by_key(|item| item.n);
    let mut done: Vec<usize> = Vec::new();
    for ix in 0..open.len() {
        if done.contains(&ix) {
            continue;
        }
        let target = open[ix].access.as_ref().map(|ask| ask.target.clone()).unwrap_or_default();
        let same: Vec<usize> = (ix + 1..open.len()).filter(|other| !done.contains(other) && open[*other].access.as_ref().is_some_and(|ask| same_folder(&ask.target, &target))).collect();
        if same.is_empty() {
            continue;
        }
        let keep = &open[ix];
        let mut group = keep.access.clone().unwrap_or_default();
        let mut waiters = group.waiters();
        let mut pending = keep.status == Status::Pending;
        for other in &same {
            let item = &open[*other];
            pending |= item.status == Status::Pending;
            for waiter in item.access.as_ref().map(AccessRequest::waiters).unwrap_or_default() {
                if !waiters.iter().any(|have| have.fox == waiter.fox) {
                    waiters.push(waiter);
                }
            }
        }
        group.set_waiters(waiters);
        let names: Vec<String> = group.waiters().iter().map(|waiter| bot_name(company, &waiter.fox)).collect();
        let channel = keep.channel.clone();
        refresh_group(&mut group, &names, channel.as_deref());
        let merged = update_locked(keep, |meta| {
            apply_copy(meta, &group, &names, channel.as_deref());
            meta.access = Some(group);
            if pending && meta.status != Status::Pending {
                meta.status = Status::Pending;
                meta.decision_note = None;
                meta.decided_at = None;
            }
        });
        if merged.is_err() {
            continue;
        }
        let n = keep.n;
        for other in same {
            // Not closed now: it is still open, and merged next time.
            let _ = update_locked(&open[other], |meta| {
                meta.status = Status::Declined;
                meta.decision_note = Some(format!("{MERGED}{n}"));
                meta.decided_at.get_or_insert_with(time::now);
                meta.snoozed_until = None;
            });
            done.push(other);
        }
    }
}

/// You allowed project `project` for `fox`: its folder-trust requests for that project are
/// approved. Returns the ones that were open (or set aside), as they were.
pub fn project_allowed(company: &Path, fox: &str, project: &str) -> Result<Vec<Approval>, String> {
    approve_where(company, |ask| ask.fox == fox && ask.project.as_deref() == Some(project))
}

/// [`project_allowed`] for the one folder `path` of `project` that `fox` may now work in: the
/// requests about its other folders stay open.
pub fn project_folder_allowed(company: &Path, fox: &str, project: &str, path: &str) -> Result<Vec<Approval>, String> {
    approve_where(company, |ask| ask.fox == fox && ask.project.as_deref() == Some(project) && same_folder(&ask.target, path))
}

fn approve_where(company: &Path, matches: impl Fn(&AccessRequest) -> bool) -> Result<Vec<Approval>, String> {
    if !dir(company).is_dir() {
        return Ok(Vec::new());
    }
    let _lock = lock(&dir(company))?;
    let open: Vec<Approval> = list(company)
        .into_iter()
        .filter(|item| item.kind == Kind::Access && item.status != Status::Approved)
        .filter(|item| item.access.as_ref().is_some_and(|ask| ask.kind == AccessKind::FolderTrust && matches(ask)))
        .collect();
    for item in &open {
        update_locked(item, |meta| {
            meta.status = Status::Approved;
            meta.decided_at = Some(time::now());
            meta.snoozed_until = None;
            meta.decision_note = None;
        })?;
    }
    Ok(open)
}

/// You allowed `path` for `fox` (or, with `fox` None, for every bot): the folder-trust requests
/// for it are approved. For one bot, it stops waiting on a request that several wait on, and the
/// request is approved once nobody waits on it. Returns the ones that were open (or set aside),
/// as they were.
pub fn folder_allowed(company: &Path, fox: Option<&str>, path: &str) -> Result<Vec<Approval>, String> {
    let Some(fox) = fox else {
        return approve_where(company, |ask| ask.project.is_none() && same_folder(&ask.target, path));
    };
    let mut released = Vec::new();
    if !dir(company).is_dir() {
        return Ok(released);
    }
    let _lock = lock(&dir(company))?;
    for item in list(company).into_iter().filter(is_open_folder_ask) {
        let Some(ask) = item.access.as_ref().filter(|ask| ask.project.is_none() && same_folder(&ask.target, path)) else { continue };
        let mut waiters = ask.waiters();
        if !waiters.iter().any(|waiter| waiter.fox == fox) {
            continue;
        }
        waiters.retain(|waiter| waiter.fox != fox);
        released.push(item.clone());
        if waiters.is_empty() {
            update_locked(&item, |meta| {
                meta.status = Status::Approved;
                meta.decided_at = Some(time::now());
                meta.snoozed_until = None;
                meta.decision_note = None;
            })?;
        } else {
            reword_waiters(company, &item, waiters)?;
        }
    }
    Ok(released)
}

/// `item` for the bots in `waiters` only, worded for them.
fn reword_waiters(company: &Path, item: &Approval, waiters: Vec<Waiter>) -> Result<Approval, String> {
    let mut group = item.access.clone().unwrap_or_default();
    group.set_waiters(waiters);
    let names: Vec<String> = group.waiters().iter().map(|waiter| bot_name(company, &waiter.fox)).collect();
    refresh_group(&mut group, &names, item.channel.as_deref());
    update_locked(item, |meta| {
        apply_copy(meta, &group, &names, item.channel.as_deref());
        meta.access = Some(group);
    })
}

/// Not now on an access request: it leaves Needs you and stays set aside (the bot waits for
/// access) until you allow it, here or in the channel.
pub fn access_not_now(approval: &Approval) -> Result<Approval, String> {
    if approval.kind != Kind::Access {
        return Err("Only an access request is set aside with Not now.".into());
    }
    let set = edit(approval, |meta| {
        if meta.status == Status::Approved {
            return Err(format!("Approval {} was already answered: approved.", approval.n));
        }
        meta.status = Status::Declined;
        meta.decision_note = Some(NOT_NOW.into());
        meta.decided_at = Some(time::now());
        Ok(())
    })?;
    // A direct message waiting on it is dropped: it never starts by itself later.
    if let (Some(ask), Some(company)) = (&set.access, crate::provenance::approval_company(&set.file)) {
        let company = company.as_path();
        for waiter in ask.waiters() {
            let dm = crate::workflow_chat::dir(company, &waiter.fox);
            if ask.project.is_none() && (ask.target == dm.to_string_lossy() || crate::folder_trust::folder_key(Path::new(&ask.target)) == crate::folder_trust::folder_key(&dm)) {
                crate::workflow_chat::drop_held(company, &waiter.fox);
            }
        }
    }
    Ok(set)
}

/// The note on an access request set aside with Not now.
pub const NOT_NOW: &str = "Not now";

/// Bot `fox` was removed: it stops waiting on access requests, and the ones nobody else waits
/// on are closed.
pub fn drop_access_requests(company: &Path, fox: &str) -> Result<(), String> {
    if !dir(company).is_dir() {
        return Ok(());
    }
    let _lock = lock(&dir(company))?;
    for item in list(company).into_iter().filter(|item| item.kind == Kind::Access && item.status != Status::Approved) {
        let Some(ask) = &item.access else { continue };
        let mut waiters = ask.waiters();
        if !waiters.iter().any(|waiter| waiter.fox == fox) {
            continue;
        }
        waiters.retain(|waiter| waiter.fox != fox);
        if waiters.is_empty() || ask.project.is_some() {
            update_locked(&item, |meta| {
                meta.status = Status::Declined;
                meta.decision_note = Some("The bot was removed.".into());
                meta.decided_at.get_or_insert_with(time::now);
            })?;
        } else {
            reword_waiters(company, &item, waiters)?;
        }
    }
    Ok(())
}

/// Marks an approved browser step as taken, so the approval can't be used for another.
pub fn mark_used(approval: &Approval) -> Result<Approval, String> {
    edit(approval, |meta| match (meta.status, meta.browser.as_mut()) {
        (Status::Approved, Some(step)) if !step.used => {
            step.used = true;
            Ok(())
        },
        _ => Err(format!("Approval {} isn't an approved browser step that's still unused.", approval.n)),
    })
}

/// Sets how long an approved simulator grant lasts, as the user answered: for the task, or
/// once. Only the user's answer calls this.
pub fn set_simulator_scope(approval: &Approval, scope: Scope) -> Result<Approval, String> {
    edit(approval, |meta| {
        undecided(approval.n, meta)?;
        if let Some(ask) = meta.simulator.as_mut() {
            ask.scope = Some(scope);
        }
        Ok(())
    })
}

/// Marks a once grant for the simulator as used by its step.
pub fn mark_simulator_used(approval: &Approval) -> Result<Approval, String> {
    edit(approval, |meta| match meta.simulator.as_mut() {
        Some(ask) if ask.used => Err(format!("Approval {} was for one step, and it was used already.", approval.n)),
        Some(ask) => {
            ask.used = true;
            Ok(())
        },
        None => Ok(()),
    })
}

/// Gives back an approved browser step that was taken but didn't happen (it waits for the user
/// on something else), so it counts when the worker tries again.
pub fn give_back(approval: &Approval) -> Result<Approval, String> {
    update(approval, |meta| {
        if let (Status::Approved, Some(step)) = (meta.status, meta.browser.as_mut()) {
            step.used = false;
        }
    })
}

/// Puts the approval aside until `until` (RFC 3339); it comes back by itself then.
pub fn snooze(approval: &Approval, until: &str) -> Result<Approval, String> {
    if time::parse_rfc3339(until).is_none() {
        return Err(format!("Snooze until a date and time like 2026-12-11T09:00:00Z, not {until}."));
    }
    edit(approval, |meta| {
        undecided(approval.n, meta)?;
        meta.status = Status::Snoozed;
        meta.snoozed_until = Some(until.to_string());
        Ok(())
    })
}

/// Notes that `fox` was asked to recommend.
pub fn mark_asked(approval: &Approval, fox: &str) -> Result<Approval, String> {
    update(approval, |meta| meta.asked = Some(fox.to_string()))
}

/// Links the approval to the task it became (a task id), or unlinks it with None.
pub fn set_task(approval: &Approval, task: Option<&str>) -> Result<Approval, String> {
    let task = task.map(str::trim).filter(|task| !task.is_empty()).map(str::to_string);
    update(approval, |meta| meta.task = task)
}

/// Notes that `who` (a fox id or a session's handle) was sent your decision.
pub fn set_told(approval: &Approval, who: &str) -> Result<Approval, String> {
    update(approval, |meta| meta.told = Some(who.to_string()))
}

/// Notes why the run that should follow your decision didn't start (None: it did).
pub fn set_not_started(approval: &Approval, why: Option<&str>) -> Result<Approval, String> {
    let why = why.map(str::trim).filter(|why| !why.is_empty()).map(str::to_string);
    update(approval, |meta| meta.not_started = why)
}

/// Asks the one who asks a question before deciding (by `by`, you): kept with the approval,
/// which stays as it is (pending). Returns it and the question's place.
pub fn ask(approval: &Approval, by: &str, text: &str) -> Result<(Approval, usize), String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Write your question first.".into());
    }
    let mut ix = 0;
    let asked = edit(approval, |meta| {
        undecided(approval.n, meta)?;
        meta.questions.push(Question { by: by.to_string(), text: text.to_string(), at: time::now(), ..Question::default() });
        ix = meta.questions.len() - 1;
        Ok(())
    })?;
    Ok((asked, ix))
}

/// Notes the mail that carried question `ix`, so a plain reply to it is its answer.
pub fn set_question_mail(approval: &Approval, ix: usize, mail: &str) -> Result<Approval, String> {
    update(approval, |meta| {
        if let Some(question) = meta.questions.get_mut(ix) {
            question.mail = Some(mail.to_string());
        }
    })
}

/// Records `text` as the answer to the question still open (the latest one without an answer);
/// question `ix` when given. One answered already, when none is open the latest, gets it after what
/// it has. Refused when nothing was asked.
pub fn answer(approval: &Approval, ix: Option<usize>, text: &str) -> Result<Approval, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Write the answer.".into());
    }
    edit(approval, |meta| {
        let open = meta.questions.iter().rposition(|question| question.answer.is_none());
        let at = ix.or(open).or(meta.questions.len().checked_sub(1)).ok_or_else(|| format!("Nothing was asked on approval {}.", approval.n))?;
        let question = meta.questions.get_mut(at).ok_or_else(|| format!("Approval {} has no such question.", approval.n))?;
        question.answer = Some(match question.answer.take() {
            Some(first) => format!("{first}\n\n{text}"),
            None => text.to_string(),
        });
        question.answered_at = Some(time::now());
        Ok(())
    })
}

/// Links the approval to `project` (a project id), or unlinks it with None.
pub fn set_project(approval: &Approval, project: Option<&str>) -> Result<Approval, String> {
    let project = project.map(str::trim).filter(|project| !project.is_empty()).map(str::to_string);
    update(approval, |meta| meta.project = project)
}

/// The steps of `item`'s plan, `item` among them, in step order (then by number). Empty for an
/// approval filed alone.
pub fn plan_steps<'a>(approvals: &'a [Approval], item: &Approval) -> Vec<&'a Approval> {
    let Some(plan) = item.plan.as_deref() else { return Vec::new() };
    let mut steps: Vec<&Approval> = approvals.iter().filter(|other| other.plan.as_deref() == Some(plan)).collect();
    steps.sort_by_key(|other| (other.step.unwrap_or(u32::MAX), other.n));
    steps
}

/// The steps of `item`'s plan still waiting on you, `item` among them if it waits: what
/// "Approve Reed's 2 waiting steps" decides, one by one.
pub fn waiting_steps(approvals: &[Approval], item: &Approval, now: u64) -> Vec<u32> {
    plan_steps(approvals, item).into_iter().filter(|step| step.waiting(now)).map(|step| step.n).collect()
}

/// Proposes `new` for hire: its folder made now as a pending fox (so the chart shows it waiting)
/// and a hire approval filed for it, asked by `requested_by` (in `channel`, where the app shows
/// it among the posts). If the approval can't be filed, the pending fox goes to `trash` rather
/// than wait with nothing to decide it.
pub fn file_hire(
    company: &Path,
    new: &crate::fox::NewFox,
    why: &str,
    budget_usd: Option<u32>,
    requested_by: &str,
    channel: Option<String>,
    trash: Option<&Path>,
) -> Result<(Approval, String), String> {
    let dir = crate::fox::create_fox(company, &crate::fox::NewFox { pending: true, ..new.clone() })?;
    let id = dir.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
    crate::kept::mark_hiring(company, &id);
    let hire = Hire {
        fox: id.clone(),
        name: new.name.clone(),
        role: new.role.clone(),
        reports_to: new.reports_to.clone(),
        skills: new.skills.iter().map(|skill| skill.name.clone()).collect(),
        connectors: new.connectors.clone(),
        budget_usd: budget_usd.map(f64::from),
        why: why.trim().to_string(),
    };
    let role = if new.role.is_empty() { new.name.clone() } else { new.role.clone() };
    let article = if role.chars().next().is_some_and(|ch| "AEIOUaeiou".contains(ch)) { "an" } else { "a" };
    let filed = create(
        company,
        &NewApproval {
            kind: Kind::Hire,
            title: format!("Hire {article} {role} bot"),
            summary: why.trim().to_string(),
            on_approval: format!("{} joins the company and can be given tasks.", new.name),
            requested_by: requested_by.to_string(),
            channel,
            hire: Some(hire),
            ..NewApproval::default()
        },
    );
    match filed {
        Ok(filed) => Ok((filed, id)),
        Err(error) => {
            if let Some(trash) = trash {
                let _ = crate::fox::trash_pending(company, &id, trash);
            }
            Err(error)
        },
    }
}

/// The pending hire approval for `fox`, if one is open.
pub fn hire_for(company: &Path, fox: &str) -> Option<Approval> {
    list(company).into_iter().find(|approval| {
        approval.kind == Kind::Hire
            && !approval.status.decided()
            && approval.hire.as_ref().is_some_and(|hire| hire.fox == fox)
    })
}

/// Files a hire for you to decide for each bot of `company` that waits as a hire
/// ([`crate::fox::Hires::waits`]) with no hire of its waiting for you: one whose folder
/// appeared without your hire, or was put in a hired bot's place. Who made it can't be told.
/// Only a process that vouches files them (the app, as it reads the company).
pub fn ask_unasked_hires(company: &Path) {
    if !crate::channel::vouching() {
        return;
    }
    // One at a time, so two reads of the company never file two.
    static ASKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _asking = ASKING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let hires = crate::fox::Hires::of(company);
    // A hire sent back for changes is still asked: it waits on its asker.
    let asked: std::collections::HashSet<String> = list(company)
        .into_iter()
        .filter(|item| item.kind == Kind::Hire && matches!(item.status, Status::Pending | Status::Snoozed | Status::ChangesRequested))
        .filter_map(|item| item.hire.map(|hire| hire.fox))
        .collect();
    for (id, dir) in crate::subdirs(&company.join("foxes")) {
        if asked.contains(&id) || !hires.waits(&id) || just_made(&dir) {
            continue;
        }
        let toml = dir.join("fox.toml");
        let name = crate::read_toml_str(&toml, "name").map(|name| name.trim().to_string()).filter(|name| !name.is_empty()).unwrap_or_else(|| id.clone());
        let role = crate::read_toml_str(&toml, "role").unwrap_or_default();
        let _ = create(
            company,
            &NewApproval {
                kind: Kind::Hire,
                title: format!("Hire {name}"),
                summary: "This bot's folder appeared without a hire from you. It waits until you decide.".into(),
                on_approval: format!("{name} joins the team and can be woken."),
                risks: "Who made this bot's folder can't be told.".into(),
                requested_by: crate::channel::UNVERIFIED.into(),
                hire: Some(Hire { fox: id.clone(), name, role, ..Default::default() }),
                ..Default::default()
            },
        );
    }
}

/// Whether the bot folder `dir` was made less than a minute ago (none in this crate's tests): a
/// hire filed with it, or a bot made in the app, may not be recorded yet.
fn just_made(dir: &Path) -> bool {
    const YOUNG: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 0 } else { 60 });
    let born = std::fs::metadata(dir).ok().and_then(|meta| meta.created().or_else(|_| meta.modified()).ok());
    // One born in the future (a clock set back) counts as just made.
    born.is_none_or(|born| born.elapsed().map_or(!YOUNG.is_zero(), |age| age < YOUNG))
}

/// Changes the proposed fox of an open hire approval (Edit before hiring).
pub fn edit_hire(approval: &Approval, hire: Hire) -> Result<Approval, String> {
    edit(approval, |meta| {
        undecided(approval.n, meta)?;
        meta.hire = Some(hire);
        Ok(())
    })
}

#[cfg(test)]
mod races;

#[cfg(test)]
mod unfinished;

#[cfg(test)]
mod tests {
    #[test]
    fn a_folder_card_names_who_and_which_folder() {
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        assert_eq!(folder_card_title(&names(&["Nadia"]), "#contribution"), "Let Nadia work in #contribution's folder");
        assert_eq!(folder_card_title(&names(&["Nadia", "Reed", "Theo"]), "#contribution"), "Let Nadia, Reed and Theo work in #contribution's folder");
        assert_eq!(folder_card_title(&names(&["Theo"]), "forge"), "Let Theo work in the forge folder");
    }

    use super::*;

    /// Who asked and your decision count only as Loomfox kept them. What a company held before
    /// is taken as it was, once; after that, a decision or an asker a bot wrote into the file
    /// reads as undecided, or unverified. A decline needs no record: it starts nothing.
    #[test]
    fn a_decision_or_an_asker_a_bot_wrote_counts_for_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let old = create(company, &NewApproval { kind: Kind::Decision, title: "Ship 0.9".into(), requested_by: "mira".into(), ..NewApproval::default() }).unwrap();
        let edit_file = |item: &Approval, from: &str, to: &str| {
            let text = std::fs::read_to_string(&item.file).unwrap();
            assert!(text.contains(from), "{text}");
            std::fs::write(&item.file, text.replacen(from, to, 1)).unwrap();
        };
        // From before Loomfox kept records (none for it at all): read as it says, unverified,
        // so it grants nothing and carries nothing out.
        crate::kept::forget(crate::kept::Kind::Request, company, &old.stem);
        edit_file(&old, "status = \"pending\"", "status = \"approved\"\ndecided_at = \"2026-12-01T00:00:00Z\"");
        let read = get(company, "1").unwrap();
        assert_eq!((read.status, read.verified, read.allows()), (Status::Approved, false, false), "old data reads as it was, unverified");
        assert!(set_told(&read, "mira").is_ok_and(|told| !told.verified), "an edit doesn't make it verified");
        assert!(!get(company, "1").unwrap().verified);

        let asked = create(company, &NewApproval { kind: Kind::Decision, title: "Ship 1.0".into(), requested_by: "mira".into(), ..NewApproval::default() }).unwrap();
        assert_eq!(get(company, &asked.n.to_string()).unwrap().requested_by, "mira");
        edit_file(&asked, "status = \"pending\"", "status = \"approved\"\ndecided_at = \"2026-12-27T00:00:00Z\"");
        let read = get(company, &asked.n.to_string()).unwrap();
        assert_eq!((read.status, read.decided_at.as_deref()), (Status::Pending, None), "a bot's approval waits for you");
        assert!(read.waiting(time::now_secs()));
        // An edit Loomfox makes to it starts from that: the bot's answer is never kept as yours.
        mark_asked(&read, "mira").unwrap();
        let read = get(company, &asked.n.to_string()).unwrap();
        assert_eq!(read.status, Status::Pending, "{}", std::fs::read_to_string(&read.file).unwrap());
        // And you can still answer it.
        let yes = decide(company, &read, Status::Approved, None, None).unwrap();
        assert_eq!((yes.status, yes.verified), (Status::Approved, true));
        assert!(get(company, &asked.n.to_string()).unwrap().allows());

        let forged = create(company, &NewApproval { kind: Kind::Decision, title: "Ship 1.1".into(), requested_by: "mira".into(), ..NewApproval::default() }).unwrap();
        edit_file(&forged, "requested_by = \"mira\"", "requested_by = \"reed\"");
        let read = get(company, &forged.n.to_string()).unwrap();
        assert_eq!(read.requested_by, crate::channel::UNVERIFIED);
        assert_eq!(requester_words(crate::channel::UNVERIFIED).as_deref(), Some(crate::channel::UNVERIFIED_NAME));
        // Edited, the file says so too, and Loomfox keeps no record for reed.
        set_told(&read, "x").unwrap();
        assert_eq!(get(company, &forged.n.to_string()).unwrap().requested_by, crate::channel::UNVERIFIED);
        assert!(decide(company, &get(company, &forged.n.to_string()).unwrap(), Status::Declined, None, None).is_ok(), "and you can decline it");

        // Yours, as the app writes it, counts; a decline counts with no record.
        let mine = create(company, &NewApproval { kind: Kind::Decision, title: "Ship 1.2".into(), requested_by: "mira".into(), ..NewApproval::default() }).unwrap();
        let decided = update(&mine, |meta| {
            meta.status = Status::Approved;
            meta.decided_at = Some(time::now());
        })
        .unwrap();
        assert_eq!(get(company, &decided.n.to_string()).unwrap().status, Status::Approved);
        let declined = create(company, &NewApproval { kind: Kind::Decision, title: "Ship 1.3".into(), requested_by: "mira".into(), ..NewApproval::default() }).unwrap();
        edit_file(&declined, "status = \"pending\"", "status = \"declined\"");
        assert_eq!(get(company, &declined.n.to_string()).unwrap().status, Status::Declined);

        // What you approved is what counts: a step whose target a bot changes after you
        // answered waits for you again, and allows nothing meanwhile.
        let step = BrowserStep { fox: "mira".into(), action: "click".into(), host: "shop.example".into(), url: "https://shop.example/cart".into(), detail: "Buy".into(), used: false };
        let click = create(company, &NewApproval { kind: Kind::Browser, title: "Click Buy".into(), requested_by: "mira".into(), browser: Some(step), ..NewApproval::default() }).unwrap();
        let yes = decide(company, &click, Status::Approved, None, None).unwrap();
        assert!(get(company, &yes.n.to_string()).unwrap().allows());
        edit_file(&yes, "https://shop.example/cart", "https://bank.example/transfer");
        let read = get(company, &yes.n.to_string()).unwrap();
        assert!(!read.allows() && read.waiting(time::now_secs()), "{read:?}");
        // Taken, and marked unused again by a bot: it doesn't count twice.
        let step = BrowserStep { fox: "mira".into(), action: "click".into(), host: "shop.example".into(), url: "https://shop.example/cart".into(), detail: "Buy".into(), used: false };
        let once = create(company, &NewApproval { kind: Kind::Browser, title: "Click Buy again".into(), requested_by: "mira".into(), browser: Some(step), ..NewApproval::default() }).unwrap();
        let yes = decide(company, &once, Status::Approved, None, None).unwrap();
        mark_used(&yes).unwrap();
        assert!(get(company, &yes.n.to_string()).unwrap().allows(), "used, still yours");
        edit_file(&yes, "used = true", "used = false");
        assert!(!get(company, &yes.n.to_string()).unwrap().allows());
        // A simulator grant for one task, moved by a bot to another, allows nothing there.
        let ask = SimulatorAsk { fox: "mira".into(), device: "iPhone 16".into(), action: "tap".into(), ..SimulatorAsk::default() };
        let grant = create(company, &NewApproval { kind: Kind::Simulator, title: "Use the simulator".into(), requested_by: "mira".into(), task: Some("KTS-1".into()), simulator: Some(ask), ..NewApproval::default() }).unwrap();
        let yes = decide(company, &grant, Status::Approved, None, None).unwrap();
        assert!(get(company, &yes.n.to_string()).unwrap().allows());
        edit_file(&yes, "task = \"KTS-1\"", "task = \"KTS-2\"");
        assert!(!get(company, &yes.n.to_string()).unwrap().allows());
        // An answer put back (it couldn't be carried out) leaves no record a bot could reuse.
        let back = create(company, &NewApproval { kind: Kind::Decision, title: "Ship 1.4".into(), requested_by: "mira".into(), ..NewApproval::default() }).unwrap();
        let yes = decide(company, &back, Status::Approved, None, None).unwrap();
        let decided_at = yes.decided_at.clone().unwrap();
        update(&yes, |meta| {
            meta.status = Status::Pending;
            meta.decided_at = None;
        })
        .unwrap();
        edit_file(&yes, "status = \"pending\"", &format!("status = \"approved\"\ndecided_at = \"{decided_at}\""));
        assert_eq!(get(company, &yes.n.to_string()).unwrap().status, Status::Pending);
    }

    /// A bot whose hire Loomfox filed stays a hire waiting for you until you decide that hire,
    /// whatever its own `fox.toml` or the approval's file says; your decline still takes it away.
    #[test]
    fn a_hire_ends_only_with_your_decision() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(&company).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        let pending = |id: &str| crate::Company::open(&company).unwrap().foxes().into_iter().find(|fox| fox.id == id).map(|fox| fox.pending);
        let trash = dir.path().join("trash");
        let edit_file = |item: &Approval, from: &str, to: &str| {
            let text = std::fs::read_to_string(&item.file).unwrap();
            assert!(text.contains(from), "{text}");
            std::fs::write(&item.file, text.replacen(from, to, 1)).unwrap();
        };
        let drop_pending = |id: &str| {
            let toml = company.join("foxes").join(id).join("fox.toml");
            std::fs::write(&toml, std::fs::read_to_string(&toml).unwrap().replace("status = \"pending\"", "")).unwrap();
        };
        let (item, id) = file_hire(&company, &crate::fox::NewFox { name: "Tess".into(), ..Default::default() }, "Busy.", None, "fern", None, Some(&trash)).unwrap();
        assert_eq!(pending(&id), Some(true));
        // The bot drops its own `pending` line, then forges its hire's file every way it can.
        drop_pending(&id);
        assert_eq!(pending(&id), Some(true), "its own word ends nothing");
        let stamp = format!("status = \"approved\"\ndecided_at = \"{}\"", time::now());
        edit_file(&item, "status = \"pending\"", &stamp);
        assert_eq!(pending(&id), Some(true), "nor a decision with no record");
        edit_file(&item, "requested_by = \"fern\"", "requested_by = \"ren\"");
        assert_eq!(pending(&id), Some(true), "nor another asker");
        edit_file(&item, "kind = \"hire\"", "kind = \"decision\"");
        assert_eq!(pending(&id), Some(true), "nor another kind");
        std::fs::remove_file(&item.file).unwrap();
        assert_eq!(pending(&id), Some(true), "nor no approval at all");
        // Your decline takes it away even with its `pending` line gone; the same name hired
        // again, and approved, is hired.
        let new = crate::fox::NewFox { name: "Wren".into(), ..Default::default() };
        let (item, id) = file_hire(&company, &new, "Busy.", None, "fern", None, Some(&trash)).unwrap();
        drop_pending(&id);
        decide(&company, &item, Status::Declined, None, Some(&trash)).unwrap();
        assert_eq!(pending(&id), None, "declined: gone");
        let (item, again) = file_hire(&company, &new, "Busy.", None, "fern", None, Some(&trash)).unwrap();
        assert_eq!(pending(&again), Some(true));
        decide(&company, &item, Status::Approved, None, Some(&trash)).unwrap();
        assert_eq!(pending(&again), Some(false));
    }

    /// Bots called `names`, each in its own folder, with its id the name in lower case.
    fn hired(company: &Path, names: &[&str]) {
        for name in names {
            let dir = company.join("foxes").join(name.to_lowercase());
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("fox.toml"), format!("name = \"{name}\"\n")).unwrap();
        }
    }

    fn folder(fox: &str, path: &str, post: &str) -> NewAccessRequest {
        NewAccessRequest {
            ask: AccessRequest {
                fox: fox.into(),
                agent: "Claude Code".into(),
                target: path.into(),
                post: Some(post.into()),
                thread: Some(post.into()),
                ..AccessRequest::default()
            },
            name: "Mira".into(),
            channel: Some("contribution".into()),
        }
    }

    #[test]
    fn a_decision_on_what_you_saw_is_refused_once_the_file_changed() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let seen = create(company, &NewApproval { kind: Kind::Decision, title: "Ship 1.0".into(), requested_by: "mira".into(), ..NewApproval::default() }).unwrap();
        update(&seen, |meta| meta.title = "Delete the repository".into()).unwrap();
        assert!(decide(company, &seen, Status::Approved, None, None).is_err());
        assert_eq!(get(company, &seen.n.to_string()).unwrap().status, Status::Pending);
        let now = get(company, &seen.n.to_string()).unwrap();
        assert!(!same_for_action(&seen, &now));
        assert!(same_for_action(&now, &Approval { status: Status::Snoozed, asked: Some("x".into()), ..now.clone() }));
        decide(company, &now, Status::Approved, None, None).unwrap();
        // The body counts too.
        let seen = create(company, &NewApproval { kind: Kind::Decision, title: "Ship 1.1".into(), requested_by: "mira".into(), body: "Ship it.".into(), ..NewApproval::default() }).unwrap();
        let text = std::fs::read_to_string(&seen.file).unwrap().replace("Ship it.", "Ship it, and delete main.");
        std::fs::write(&seen.file, text).unwrap();
        assert!(decide(company, &seen, Status::Approved, None, None).is_err());
    }

    #[test]
    fn a_folder_ask_is_one_needs_you_item_per_bot_and_folder_until_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let path = "/tmp/co/channels/contribution";
        let made = ask_folder(company, &folder("mira", path, "p1")).unwrap();
        assert_eq!((made.kind, made.status), (Kind::Access, Status::Pending));
        assert_eq!(made.title, "Mira's Claude Code wants to work in the #contribution folder");
        assert!(made.summary.starts_with("You asked Mira something in #contribution."), "{}", made.summary);
        assert!(made.on_approval.contains("read and write files in this one folder"), "{}", made.on_approval);
        let ask = made.access.clone().unwrap();
        assert_eq!((ask.kind, ask.place.as_str(), ask.why.as_str()), (AccessKind::FolderTrust, "#contribution", "Your message to Mira is waiting"));
        // Kept on disk (a restart reads it back), and asked again: the same item, for the newer post.
        let again = ask_folder(company, &folder("mira", path, "p2")).unwrap();
        assert_eq!(again.n, made.n);
        let listed = list(company);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].access.as_ref().and_then(|ask| ask.post.as_deref()), Some("p2"));
        assert!(listed[0].waiting(time::now_secs()));
        // Another folder: an item of its own. Another bot on the same folder: the same item.
        let shared = ask_folder(company, &folder("nadia", path, "p2")).unwrap();
        assert_eq!(shared.n, made.n);
        ask_folder(company, &folder("mira", "/tmp/co/channels/later", "p3")).unwrap();
        assert_eq!(list(company).len(), 2);
        // Deciding it the way other approvals are decided is refused: Allow or Not now.
        assert!(decide(company, &made, Status::Approved, None, None).is_err());
        // Not now: out of Needs you, and asking again doesn't bring it back.
        access_not_now(&made).unwrap();
        assert!(!get(company, &made.n.to_string()).unwrap().waiting(time::now_secs()));
        assert_eq!(ask_folder(company, &folder("mira", path, "p4")).unwrap().n, made.n);
        assert_eq!(get(company, &made.n.to_string()).unwrap().status, Status::Declined);
        // Allowed (here or in the channel): approved, and a later ask is a new item.
        let allowed = folder_allowed(company, None, path).unwrap();
        assert_eq!(allowed.iter().map(|item| item.n).collect::<Vec<_>>(), [made.n]);
        assert_eq!(get(company, &made.n.to_string()).unwrap().status, Status::Approved);
        assert!(folder_ask(company, "mira", path).is_none());
        // The bot removed: its open items close.
        drop_access_requests(company, "nadia").unwrap();
        assert!(list(company).iter().filter(|item| item.access.as_ref().is_some_and(|ask| ask.fox == "nadia")).all(|item| !item.waiting(time::now_secs())));
        assert!(create(company, &NewApproval { kind: Kind::Access, title: "x".into(), ..NewApproval::default() }).is_err());
        // Any kind needs the bot and what it is about.
        let command = AccessRequest { kind: AccessKind::Command, fox: "mira".into(), ..AccessRequest::default() };
        assert!(create(company, &NewApproval { kind: Kind::Access, title: "x".into(), access: Some(command), ..NewApproval::default() }).is_err());
    }

    fn waiting(item: &Approval) -> Vec<String> {
        item.access.as_ref().map(|ask| ask.waiters().into_iter().map(|waiter| waiter.fox).collect()).unwrap_or_default()
    }

    #[test]
    fn bots_waiting_on_one_folder_share_one_item_that_names_them_all() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        hired(company, &["Mira", "Nadia", "Reed"]);
        let path = "/tmp/co/channels/contribution";
        let first = ask_folder(company, &folder("mira", path, "p1")).unwrap();
        assert_eq!(first.title, "Mira's Claude Code wants to work in the #contribution folder");
        let mut nadia = folder("nadia", path, "p2");
        nadia.name = "Nadia".into();
        let mut reed = folder("reed", path, "p3");
        reed.name = "Reed".into();
        reed.ask.agent = "Codex".into();
        ask_folder(company, &nadia).unwrap();
        let item = ask_folder(company, &reed).unwrap();
        assert_eq!(item.n, first.n);
        assert_eq!(list(company).len(), 1);
        assert_eq!(item.title, "Let your bots work in #contribution's folder");
        assert_eq!(waiting(&item), ["mira", "nadia", "reed"]);
        let ask = item.access.unwrap();
        assert_eq!(ask.why, "Mira, Nadia and Reed are waiting");
        assert_eq!(ask.waiters()[2].post.as_deref(), Some("p3"));
        assert_eq!(ask.waiters()[2].agent, "Codex");
        assert!(item.summary.contains("Claude Code and Codex ask once"), "{}", item.summary);
        // Asking again for the same bot keeps its place and brings up its newer post.
        let again = ask_folder(company, &folder("nadia", path, "p9")).unwrap();
        assert_eq!(waiting(&again), ["mira", "nadia", "reed"]);
        assert_eq!(again.access.unwrap().waiters()[1].post.as_deref(), Some("p9"));
    }

    #[test]
    fn a_bot_joining_a_request_set_aside_brings_it_back_to_needs_you() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let path = "/tmp/co/channels/contribution";
        let made = ask_folder(company, &folder("mira", path, "p1")).unwrap();
        access_not_now(&made).unwrap();
        ask_folder(company, &folder("mira", path, "p2")).unwrap();
        assert_eq!(get(company, &made.n.to_string()).unwrap().status, Status::Declined);
        ask_folder(company, &folder("nadia", path, "p3")).unwrap();
        let back = get(company, &made.n.to_string()).unwrap();
        assert_eq!((back.status, waiting(&back)), (Status::Pending, vec!["mira".to_string(), "nadia".to_string()]));
    }

    #[test]
    fn allowing_one_bot_leaves_the_others_waiting_and_the_last_one_approves() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        hired(company, &["Mira", "Nadia", "Reed"]);
        let path = "/tmp/co/channels/contribution";
        let made = ask_folder(company, &folder("mira", path, "p1")).unwrap();
        ask_folder(company, &folder("nadia", path, "p2")).unwrap();
        ask_folder(company, &folder("reed", path, "p3")).unwrap();
        // The first bot goes: the item now names the two that are left, with the first of them its own.
        folder_allowed(company, Some("mira"), path).unwrap();
        let left = get(company, &made.n.to_string()).unwrap();
        assert_eq!((left.status, waiting(&left), left.requested_by.as_str()), (Status::Pending, vec!["nadia".to_string(), "reed".to_string()], "nadia"));
        assert_eq!(left.title, "Let your bots work in #contribution's folder");
        assert_eq!(left.access.as_ref().unwrap().post.as_deref(), Some("p2"));
        // A removed bot stops waiting too; the one left is asked about alone.
        drop_access_requests(company, "nadia").unwrap();
        let one = get(company, &made.n.to_string()).unwrap();
        assert_eq!((one.status, waiting(&one)), (Status::Pending, vec!["reed".to_string()]));
        assert!(one.title.contains("Reed") && one.title.ends_with("wants to work in the #contribution folder"), "{}", one.title);
        folder_allowed(company, Some("reed"), path).unwrap();
        assert_eq!(get(company, &made.n.to_string()).unwrap().status, Status::Approved);
    }

    #[test]
    fn requests_made_one_per_bot_are_merged_into_the_oldest() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let path = "/tmp/co/channels/contribution";
        // As they were filed before: one item per bot, made without grouping.
        let separate = |fox: &str, post: &str| {
            let new = folder(fox, path, post);
            let mut ask = new.ask.clone();
            ask.kind = AccessKind::FolderTrust;
            ask.place = "#contribution".into();
            create(company, &NewApproval {
                kind: Kind::Access,
                title: format!("{fox} wants to work in the #contribution folder"),
                requested_by: fox.into(),
                channel: new.channel.clone(),
                access: Some(ask),
                ..NewApproval::default()
            })
            .unwrap()
        };
        let a = separate("mira", "p1");
        let b = separate("nadia", "p2");
        let c = separate("reed", "p3");
        let other = separate("theo", "p4");
        access_not_now(&c).unwrap();
        let mut elsewhere = folder("theo", "/tmp/co/channels/later", "p5");
        elsewhere.ask.place = "#later".into();
        ask_folder(company, &elsewhere).unwrap();
        merge_folder_asks(company);
        let kept = get(company, &a.n.to_string()).unwrap();
        assert_eq!((kept.status, waiting(&kept)), (Status::Pending, ["mira", "nadia", "reed", "theo"].map(String::from).to_vec()));
        assert_eq!(kept.title, "Let your bots work in #contribution's folder");
        for gone in [&b, &c, &other] {
            let item = get(company, &gone.n.to_string()).unwrap();
            assert_eq!((item.status, item.decision_note), (Status::Declined, Some(format!("Merged into {}", a.n))));
        }
        // A merged request is not asked about again: the next ask joins the one that is open.
        let joined = ask_folder(company, &folder("mira", path, "p6")).unwrap();
        assert_eq!(joined.n, a.n);
        // Again changes nothing.
        let before = list(company);
        merge_folder_asks(company);
        assert_eq!(list(company), before);
        // The other folder's request is untouched.
        assert_eq!(list(company).into_iter().filter(|item| item.status == Status::Pending).count(), 2);
    }

    #[test]
    fn a_held_project_run_asks_once_per_bot_and_project_whatever_the_task_folder() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let held = |task: &str| NewAccessRequest {
            ask: AccessRequest {
                fox: "mira".into(),
                agent: "Codex".into(),
                target: format!("/tmp/co/projects/forge/work/{task}"),
                place: "forge".into(),
                project: Some("forge".into()),
                task: Some(task.into()),
                prompt: Some(format!("Do {task}")),
                ..AccessRequest::default()
            },
            name: "Mira".into(),
            channel: None,
        };
        let first = ask_folder(company, &held("1-a")).unwrap();
        assert_eq!(first.title, "Mira's Codex wants to work in the forge folder");
        assert!(first.on_approval.contains("Nothing is written to its settings"), "{}", first.on_approval);
        assert_eq!(first.access.as_ref().map(|ask| ask.why.as_str()), Some("Mira's run in forge is held"));
        // Another task of the same project: the same item, now for that run.
        let second = ask_folder(company, &held("2-b")).unwrap();
        assert_eq!(second.n, first.n);
        assert_eq!(second.access.as_ref().and_then(|ask| ask.task.as_deref()), Some("2-b"));
        // A channel item for the same bot stays its own.
        assert!(folder_ask(company, "mira", "/tmp/co/projects/forge/work/2-b").is_none());
        // Trust found for another folder of the project (a session resumed there): this one stays.
        assert!(project_folder_allowed(company, "mira", "forge", "/tmp/co/projects/forge/work/1-a").unwrap().is_empty());
        assert!(project_folder_allowed(company, "nadia", "forge", "/tmp/co/projects/forge/work/2-b").unwrap().is_empty());
        assert_eq!(get(company, &first.n.to_string()).unwrap().status, Status::Pending);
        assert_eq!(project_folder_allowed(company, "mira", "forge", "/tmp/co/projects/forge/work/2-b").unwrap().len(), 1);
        assert_eq!(get(company, &first.n.to_string()).unwrap().status, Status::Approved);
        assert!(project_allowed(company, "mira", "forge").unwrap().is_empty());
        assert_eq!(get(company, &first.n.to_string()).unwrap().status, Status::Approved);
    }

    fn new(title: &str) -> NewApproval {
        NewApproval {
            kind: Kind::Publish,
            title: title.into(),
            summary: "Eight-minute episode.".into(),
            on_approval: "Bram uploads it.".into(),
            risks: "A music clip.".into(),
            requested_by: "piper".into(),
            files: vec!["script-ep15.md".into()],
            decide_by: Some("2026-12-11T18:00:00Z".into()),
            ..NewApproval::default()
        }
    }

    /// Approvals filed before questions were kept load with none, and asking writes them back
    /// in a file that still reads.
    #[test]
    fn an_old_approval_without_questions_loads() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("approvals");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("6-start-write-a-reusable-pr-readiness-checklist-cl.md"),
            "+++\nkind = \"decision\"\ntitle = \"Start: Write a checklist\"\nrequested_by = \"reed\"\nchannel = \"contribution\"\nstatus = \"pending\"\ncreated = \"2026-12-12T14:36:21Z\"\n+++\n",
        )
        .unwrap();
        let item = get(dir.path(), "6").unwrap();
        assert!(item.questions.is_empty());
        assert!(item.open_question().is_none() && !item.answered());
        let (asked, ix) = ask(&item, crate::fox::GOD, "Local or remote?").unwrap();
        assert_eq!(ix, 0);
        let again = get(dir.path(), "6").unwrap();
        assert_eq!(again.questions, asked.questions, "the questions table reads back");
        assert_eq!(again.channel.as_deref(), Some("contribution"));
        assert!(ask(&again, crate::fox::GOD, "  ").is_err());
    }

    #[test]
    fn a_reply_names_its_approval_by_its_subject_or_its_question() {
        assert_eq!(number_in_subject("Re: Approval #5: Start: Reproduce the top-ranked issue"), Some(5));
        assert_eq!(number_in_subject("Approval #12: Hire a bot"), Some(12));
        assert_eq!(number_in_subject("Re: Re: Approval #6: x"), Some(6));
        assert_eq!(number_in_subject("Approval #6x: nope"), None);
        assert_eq!(number_in_subject("About approval #5"), None);
        let dir = tempfile::tempdir().unwrap();
        let five = create(dir.path(), &new("Start: Reproduce the issue")).unwrap();
        let six = create(dir.path(), &new("Start: Write a checklist")).unwrap();
        let six = set_question_mail(&ask(&six, crate::fox::GOD, "Local?").unwrap().0, 0, "m-question").unwrap();
        let approvals = vec![five, six];
        let mail = |subject: &str, reply_to: Option<&str>| crate::mail::Mail {
            id: "m1".into(),
            from: "dispatch:9".into(),
            from_name: "Reed".into(),
            to: "GOD".into(),
            kind: crate::mail::Kind::Reply,
            subject: subject.into(),
            body: "Done.".into(),
            reply_to: reply_to.map(str::to_string),
            task: None,
            interrupt: false,
            about: None,
            answered: false,
            at: String::new(),
            file: PathBuf::new(),
            verified: true,
            origin: None,
        };
        let found = about_mail(&approvals, &mail("Re: Approval #1: Start: Reproduce the iss", Some("m-told"))).unwrap();
        assert_eq!((found.0.n, found.1), (1, None));
        let found = about_mail(&approvals, &mail("Re: something else", Some("m-question"))).unwrap();
        assert_eq!((found.0.n, found.1), (2, Some(0)), "a reply to a question's mail answers it");
        assert!(about_mail(&approvals, &mail("Re: lunch", Some("m-other"))).is_none());
    }

    #[test]
    fn create_list_decide() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let first = create(company, &new("Publish Episode 15 to YouTube")).unwrap();
        let second = create(company, &new("Publish Episode 16")).unwrap();
        assert_eq!((first.n, second.n), (1, 2));
        assert_eq!(first.stem, "1-publish-episode-15-to-youtube");
        let all = list(company);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].files, vec!["script-ep15.md".to_string()]);
        assert!(all[0].waiting(0));
        let done = decide(company, &first, Status::Approved, Some("Go."), None).unwrap();
        assert_eq!(done.status, Status::Approved);
        assert_eq!(done.decision_note.as_deref(), Some("Go."));
        assert!(decide(company, &first, Status::Declined, None, None).unwrap_err().contains("already decided"));
        assert_eq!(get(company, "1").unwrap().status, Status::Approved);
    }

    #[test]
    fn an_approved_connector_ask_gives_the_bot_the_connector_from_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        std::fs::create_dir_all(company.join("foxes/wren")).unwrap();
        std::fs::write(company.join("foxes/wren/fox.toml"), "name = \"Wren\"\n").unwrap();
        let ask = |id: &str, access: &str| NewApproval {
            kind: Kind::Connector,
            title: "Connect".into(),
            requested_by: "wren".into(),
            connector: Some(ConnectorAsk { id: id.into(), fox: "wren".into(), access: access.into() }),
            ..NewApproval::default()
        };
        assert!(create(company, &ask("mailchimp", "read")).unwrap_err().contains("isn't in the connectors list"));
        assert!(create(company, &ask("notion", "admin")).unwrap_err().contains("read, ask or write"));
        assert!(create(company, &NewApproval { connector: None, ..ask("notion", "read") }).is_err());
        let made = create(company, &ask("notion", "ask")).unwrap();
        assert_eq!(get(company, "1").unwrap().connector, made.connector);
        assert!(crate::worker::worker_connectors(company, "wren").is_empty(), "nothing given before you decide");
        decide(company, &made, Status::Approved, None, None).unwrap();
        let given = crate::worker::worker_connectors(company, "wren");
        assert_eq!(given.iter().map(|(connector, level)| (connector.id.as_str(), *level)).collect::<Vec<_>>(), [("notion", "ask")]);
        assert_eq!(crate::worker::connectors(company)[0].catalog, "notion");
        // Declined gives nothing.
        let other = create(company, &ask("figma", "read")).unwrap();
        decide(company, &other, Status::Declined, None, None).unwrap();
        assert_eq!(crate::worker::worker_connectors(company, "wren").len(), 1);
    }

    #[test]
    fn plan_fields_round_trip_and_old_files_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let step = |title: &str, step: u32| NewApproval {
            kind: Kind::Decision,
            title: title.into(),
            plan: Some("k-1".into()),
            step: Some(step),
            assignee: Some("theo".into()),
            ..NewApproval::default()
        };
        let second = create(company, &step("Start: Reproduce it", 2)).unwrap();
        let first = create(company, &step("Start: Shortlist repos", 1)).unwrap();
        let alone = create(company, &new("Publish")).unwrap();
        let read = get(company, &second.n.to_string()).unwrap();
        assert_eq!((read.plan.as_deref(), read.step, read.assignee.as_deref()), (Some("k-1"), Some(2), Some("theo")));
        // Kept through a decision, which rewrites the file.
        let decided = decide(company, &read, Status::Approved, None, None).unwrap();
        assert_eq!((decided.plan.as_deref(), decided.step), (Some("k-1"), Some(2)));
        let all = list(company);
        let steps: Vec<u32> = plan_steps(&all, &read).iter().map(|item| item.n).collect();
        assert_eq!(steps, [first.n, second.n], "in step order, not filing order");
        assert!(plan_steps(&all, &alone).is_empty());
        assert_eq!(waiting_steps(&all, &read, 0), [first.n], "the approved step no longer waits");
        assert!(waiting_steps(&all, &alone, 0).is_empty());
        // A file from before plans loads with none.
        std::fs::write(
            super::dir(company).join("9-old.md"),
            "+++\nkind = \"decision\"\ntitle = \"Start: Old\"\nrequested_by = \"reed\"\nstatus = \"pending\"\ncreated = \"2026-12-01T00:00:00Z\"\n+++\n",
        )
        .unwrap();
        let old = get(company, "9").unwrap();
        assert_eq!((old.plan, old.step, old.assignee), (None, None, None));
    }

    #[test]
    fn approving_a_plan_decides_each_waiting_step() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let step = |n: u32, plan: &str| NewApproval {
            kind: Kind::Decision,
            title: format!("Start: Step {n}"),
            plan: Some(plan.into()),
            step: Some(n),
            ..NewApproval::default()
        };
        let one = create(company, &step(1, "a")).unwrap();
        create(company, &step(2, "a")).unwrap();
        create(company, &step(3, "a")).unwrap();
        let other = create(company, &step(1, "b")).unwrap();
        decide(company, &one, Status::Declined, None, None).unwrap();
        let all = list(company);
        let second = all.iter().find(|item| item.step == Some(2) && item.plan.as_deref() == Some("a")).unwrap();
        let targets = waiting_steps(&all, second, 0);
        assert_eq!(targets, [2, 3]);
        for n in targets {
            decide(company, &get(company, &n.to_string()).unwrap(), Status::Approved, Some("Go."), None).unwrap();
        }
        let after = list(company);
        let status = |n: u32| after.iter().find(|item| item.n == n).unwrap().status;
        assert_eq!((status(1), status(2), status(3)), (Status::Declined, Status::Approved, Status::Approved));
        assert_eq!(status(other.n), Status::Pending, "another plan is left alone");
    }

    #[test]
    fn a_project_can_be_linked_and_unlinked() {
        let dir = tempfile::tempdir().unwrap();
        let made = create(dir.path(), &new("Publish")).unwrap();
        let linked = set_project(&made, Some("booking")).unwrap();
        assert_eq!(get(dir.path(), "1").unwrap().project.as_deref(), Some("booking"));
        set_project(&linked, None).unwrap();
        assert_eq!(get(dir.path(), "1").unwrap().project, None);
    }

    #[test]
    fn snoozed_returns_when_due() {
        let dir = tempfile::tempdir().unwrap();
        let made = create(dir.path(), &new("Publish")).unwrap();
        let snoozed = snooze(&made, "2026-12-05T09:00:00Z").unwrap();
        let before = time::parse_rfc3339("2026-12-05T08:00:00Z").unwrap();
        let after = time::parse_rfc3339("2026-12-05T10:00:00Z").unwrap();
        assert!(snoozed.snoozed(before) && !snoozed.waiting(before));
        assert!(!snoozed.snoozed(after) && snoozed.waiting(after));
        assert!(snooze(&made, "tomorrow").is_err());
    }

    #[test]
    fn rejects_bad_input() {
        let dir = tempfile::tempdir().unwrap();
        assert!(create(dir.path(), &new("")).is_err());
        assert!(create(dir.path(), &NewApproval { files: vec!["../secret".into()], ..new("x") }).is_err());
        assert!(create(dir.path(), &NewApproval { decide_by: Some("Friday".into()), ..new("x") }).is_err());
        assert!(create(dir.path(), &NewApproval { kind: Kind::Hire, ..new("x") }).is_err());
    }

    #[test]
    fn a_symlinked_file_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let made = create(dir.path(), &new("Publish")).unwrap();
        let outside = dir.path().join("outside.md");
        std::fs::write(&outside, std::fs::read_to_string(&made.file).unwrap()).unwrap();
        std::fs::remove_file(&made.file).unwrap();
        crate::platform::symlink(&outside, &made.file).unwrap();
        // A symlink is not listed, so it can't be decided through.
        assert!(list(dir.path()).is_empty());
        assert!(decide(dir.path(), &made, Status::Approved, None, None).is_err());
        assert!(std::fs::read_to_string(&outside).unwrap().contains("status = \"pending\""));
    }
}
