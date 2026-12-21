//! What the phone is shown: plain data. Each list item carries what its answer needs (a
//! command's hash). The only path of the Mac it names is the folder a command runs in, which
//! you need to judge it.

use std::path::Path;

use loomfox_core::approval::{Approval, Status};
use loomfox_core::channel::Post;
use loomfox_core::fox::GOD;
use loomfox_core::mail::Mail;
use loomfox_core::needs::Waiting;
use loomfox_core::workflow_chat::Turn;
use loomfox_core::{Company, Project};
use loomfox_host::decided::Reached;
use serde::{Deserialize, Serialize};

/// A company, by the key requests name it with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyView {
    pub key: String,
    pub name: String,
}

/// One thing waiting on you. `company` is the company's key, `company_name` its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NeedView {
    /// A bot's agent asks to run a command: Allow once or Decline. `call` is the whole call;
    /// Allow once sends back `hash`, the call as shown. With no hash (Loomfox has no record of
    /// the call) it can only be declined.
    Command {
        company: String,
        company_name: String,
        n: u32,
        bot: String,
        agent: String,
        title: String,
        call: String,
        tool: String,
        /// Where it runs, in words: "#general", a project's name.
        place: String,
        /// The folder it runs in, and whether that is the run's own project folder (when it
        /// isn't, the phone says so above the buttons, as the Mac does).
        cwd: String,
        cwd_usual: bool,
        /// What the call asks besides its command, as JSON (`dangerouslyDisableSandbox`, a
        /// timeout): shown whole.
        extra: String,
        hash: String,
        asked: String,
        /// When it is denied if nobody answers.
        expires: String,
    },
    /// Bots ask to work in a folder: Not now here; Allow on the Mac.
    Folder { company: String, company_name: String, n: u32, bots: Vec<String>, agent: String, title: String, place: String, folder: String, why: String, asked: String },
    /// A bot's message to you: a question to answer, or a message to reply to.
    Message { company: String, company_name: String, id: String, from: String, kind: String, subject: String, body: String, task: Option<String>, at: String },
    /// Anything else waiting on you: decided on the Mac. `what` is an approval's kind, or
    /// `unfinished` (your answer stopped short: tried again on the Mac only), or `budget` (a bot
    /// at its budget's stop, `n` 0) or `memory` (run `n`'s memory clashes).
    OnMac { company: String, company_name: String, n: u32, what: String, title: String, from: String, asked: String },
}

/// What a request answered came to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answered {
    pub n: u32,
    /// `approved`, `declined`.
    pub status: String,
}

/// Mail of yours sent: how it reached the bot, in words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    pub line: String,
}

/// A channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelView {
    pub name: String,
    pub purpose: String,
}

/// A channel post. `by` is `you` for yours.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostView {
    pub id: String,
    pub at: String,
    pub by: String,
    pub by_name: String,
    pub text: String,
    pub thread: Option<String>,
}

/// A post of yours, written: who it called (by name), how many started, what went wrong.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Posted {
    pub post: PostView,
    pub called: Vec<String>,
    pub started: usize,
    pub failed: Vec<String>,
}

/// A bot you can DM.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotView {
    pub id: String,
    pub name: String,
    pub role: String,
    pub paused: bool,
}

/// One turn of a DM. `by` is `you` for yours.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnView {
    pub at: String,
    pub by: String,
    pub by_name: String,
    pub text: String,
}

/// A task, read only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskView {
    pub project: String,
    pub id: String,
    pub title: String,
    /// `todo`, `doing`, `review`, `done`.
    pub status: String,
    pub bot: Option<String>,
    pub body: String,
    pub updated: String,
}

/// `approved`, `declined`, …
pub fn status_word(status: Status) -> &'static str {
    match status {
        Status::Approved => "approved",
        Status::Declined => "declined",
        Status::ChangesRequested => "changes_requested",
        Status::Snoozed => "snoozed",
        _ => "pending",
    }
}

/// How mail of yours reached a bot, in words.
pub fn reached_line(reached: &Reached) -> String {
    match reached {
        Reached::Typed | Reached::Woken(_) => "Sent. The bot was woken to read it.".into(),
        Reached::Asks => "Sent. The bot is asking you something: it reads this after your answer.".into(),
        Reached::AtTurnEnd => "Sent. The bot reads it when its turn ends.".into(),
        Reached::AfterDraft => "Sent. The bot reads it once what is typed in its session on your computer is sent or cleared.".into(),
        Reached::Waits(why) => format!("Sent. The bot reads it at its next run ({why})."),
    }
}

/// The names of bots `ids` of `company`.
pub fn names(company: &Company, ids: &[String]) -> Vec<String> {
    let foxes = company.foxes();
    ids.iter().map(|id| foxes.iter().find(|fox| fox.id == *id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.clone())).collect()
}

/// What waits in one company, as the phone lists it.
pub fn needs_of(root: &Path, waiting: &Waiting, _now: u64) -> Vec<NeedView> {
    let key = loomfox_core::needs::key_of(root, &waiting.company).unwrap_or_default();
    let company = Company::open(&waiting.company);
    let name_of = |id: &str| match &company {
        Some(company) => names(company, &[id.to_string()]).remove(0),
        None => id.to_string(),
    };
    let mut out: Vec<NeedView> = waiting.approvals.iter().map(|item| approval_view(&key, &waiting.name, &waiting.company, item, &name_of)).collect();
    out.extend(waiting.mail.iter().map(|mail| mail_view(&key, &waiting.name, mail)));
    // A budget at its stop and clashing memory are settled on the Mac.
    for fox in &waiting.budgets {
        out.push(NeedView::OnMac {
            company: key.clone(),
            company_name: waiting.name.clone(),
            n: 0,
            what: "budget".into(),
            title: format!("{} is at the budget limit", fox.name),
            from: fox.name.clone(),
            asked: String::new(),
        });
    }
    for run in &waiting.clashes {
        let who = run.worker.as_deref().map(&name_of).unwrap_or_default();
        out.push(NeedView::OnMac {
            company: key.clone(),
            company_name: waiting.name.clone(),
            n: run.n,
            what: "memory".into(),
            title: format!("{who}'s memory changes clash with another run's"),
            from: who,
            asked: String::new(),
        });
    }
    out
}

fn approval_view(key: &str, company_name: &str, company: &Path, item: &Approval, name_of: &dyn Fn(&str) -> String) -> NeedView {
    let (key, company_name) = (key.to_string(), company_name.to_string());
    // A command request, told apart by Loomfox's own record too: shown as recorded
    // ([`loomfox_core::needs::shown_approvals`]), whatever the item's fields now say.
    if loomfox_host::actions::is_command(company, item) {
        let ask = item.access.clone().unwrap_or_default();
        return NeedView::Command {
            company: key,
            company_name,
            n: item.n,
            bot: name_of(&ask.fox),
            agent: ask.agent,
            title: item.title.clone(),
            call: ask.target,
            tool: ask.tool,
            place: ask.place,
            cwd: ask.cwd,
            cwd_usual: ask.cwd_usual,
            extra: ask.extra,
            hash: ask.hash,
            asked: item.created.clone(),
            expires: ask.expires.unwrap_or_default(),
        };
    }
    if loomfox_host::actions::is_folder_ask(company, item)
        && let Some(ask) = &item.access
    {
        let folder = Path::new(&ask.target).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        return NeedView::Folder {
            company: key,
            company_name,
            n: item.n,
            bots: ask.waiters().iter().map(|waiter| name_of(&waiter.fox)).collect(),
            agent: ask.agent.clone(),
            title: item.title.clone(),
            place: ask.place.clone(),
            folder,
            why: ask.why.clone(),
            asked: item.created.clone(),
        };
    }
    on_mac(&key, &company_name, item, name_of)
}

fn on_mac(company: &str, company_name: &str, item: &Approval, name_of: &dyn Fn(&str) -> String) -> NeedView {
    NeedView::OnMac {
        company: company.to_string(),
        company_name: company_name.to_string(),
        n: item.n,
        what: if item.can_retry() { "unfinished".into() } else { item.kind.as_str().to_string() },
        title: item.title.clone(),
        from: name_of(&item.requested_by),
        asked: item.created.clone(),
    }
}

fn mail_view(key: &str, company_name: &str, mail: &Mail) -> NeedView {
    NeedView::Message {
        company: key.to_string(),
        company_name: company_name.to_string(),
        id: mail.id.clone(),
        from: mail.from_name.clone(),
        kind: mail.kind.as_str().to_string(),
        subject: mail.subject.clone(),
        body: mail.body.clone(),
        task: mail.task.clone(),
        at: mail.at.clone(),
    }
}

/// A post as the phone shows it.
pub fn post_view(post: Post) -> PostView {
    let by = if post.by == GOD { "you".to_string() } else { post.by };
    PostView { id: post.id, at: post.ts, by, by_name: post.by_name, text: post.text, thread: post.thread }
}

/// A DM turn as the phone shows it.
pub fn turn_view(company: &Company, turn: Turn) -> TurnView {
    if turn.yours() {
        return TurnView { at: turn.ts, by: "you".into(), by_name: "You".into(), text: turn.text };
    }
    let by_name = names(company, std::slice::from_ref(&turn.by)).remove(0);
    TurnView { at: turn.ts, by: turn.by, by_name, text: turn.text }
}

/// A task as the phone shows it.
pub fn task_view(project: &Project, task: loomfox_core::task::Task, name: &dyn Fn(&str) -> String) -> TaskView {
    TaskView {
        project: project.name.clone(),
        id: task.id.unwrap_or(task.key),
        title: task.title,
        status: task.status.as_str().to_string(),
        bot: task.fox.as_deref().map(name),
        body: task.body,
        updated: task.updated,
    }
}
