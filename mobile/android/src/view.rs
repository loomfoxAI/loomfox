//! What the computer answers, as the phone reads it: the bridge's revision 1 answers
//! (crates/loomfox-bridge/src/view.rs on main). Fields a newer computer adds (revision 2: a
//! command's reason, its task and steps, a question's offered answers, the bot's id) are read
//! when present and default when not, so the same screens draw either; the sections they fill
//! show only when the computer sent them. Once the shared `loomfox_link::view` lands on main, it
//! replaces this file.

use serde::Deserialize;
use serde_json::Value;

/// A company, by the key requests name it with.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CompanyView {
    pub key: String,
    pub name: String,
}

/// A task named beside something else.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct TaskRef {
    pub id: String,
    pub title: String,
}

/// One line of what happened on a task, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Step {
    pub text: String,
    #[serde(default)]
    pub at: String,
}

/// One thing waiting on you, in any company.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NeedView {
    Command {
        company: String,
        company_name: String,
        n: u32,
        bot: String,
        #[serde(default)]
        bot_id: String,
        agent: String,
        title: String,
        call: String,
        tool: String,
        place: String,
        cwd: String,
        cwd_usual: bool,
        #[serde(default)]
        extra: String,
        hash: String,
        asked: String,
        #[serde(default)]
        expires: String,
        #[serde(default)]
        why: String,
        #[serde(default)]
        task: Option<TaskRef>,
        #[serde(default)]
        steps: Vec<Step>,
    },
    Folder {
        company: String,
        company_name: String,
        n: u32,
        bots: Vec<String>,
        agent: String,
        title: String,
        place: String,
        folder: String,
        why: String,
        asked: String,
        #[serde(default)]
        project: String,
        #[serde(default)]
        task: Option<String>,
    },
    Message {
        company: String,
        company_name: String,
        id: String,
        from: String,
        kind: String,
        subject: String,
        body: String,
        task: Option<String>,
        at: String,
        #[serde(default)]
        agent: String,
        #[serde(default)]
        choices: Vec<String>,
        /// A bot calling you in a channel (revision 2): the channel, and the thread to answer in.
        #[serde(default)]
        channel: Option<String>,
        #[serde(default)]
        thread: Option<String>,
    },
    OnMac {
        company: String,
        company_name: String,
        n: u32,
        what: String,
        title: String,
        from: String,
        asked: String,
    },
}

impl NeedView {
    pub fn company(&self) -> &str {
        match self {
            NeedView::Command { company, .. } | NeedView::Folder { company, .. } | NeedView::Message { company, .. } | NeedView::OnMac { company, .. } => company,
        }
    }

    pub fn company_name(&self) -> &str {
        match self {
            NeedView::Command { company_name, .. } | NeedView::Folder { company_name, .. } | NeedView::Message { company_name, .. } | NeedView::OnMac { company_name, .. } => company_name,
        }
    }

    /// When it was asked.
    pub fn asked(&self) -> &str {
        match self {
            NeedView::Command { asked, .. } | NeedView::Folder { asked, .. } | NeedView::OnMac { asked, .. } => asked,
            NeedView::Message { at, .. } => at,
        }
    }

    /// Who asks, by name: the bot, or the first of the bots.
    /// The command's hash, the one it is approved by; empty for anything else.
    pub fn hash(&self) -> &str {
        match self {
            NeedView::Command { hash, .. } => hash,
            _ => "",
        }
    }

    pub fn who(&self) -> &str {
        match self {
            NeedView::Command { bot, .. } => bot,
            NeedView::Folder { bots, .. } => bots.first().map(String::as_str).unwrap_or(""),
            NeedView::Message { from, .. } | NeedView::OnMac { from, .. } => from,
        }
    }

    /// The same request on the same computer across refreshes.
    pub fn key(&self) -> String {
        match self {
            NeedView::Command { company, n, .. } => format!("{company}/command/{n}"),
            NeedView::Folder { company, n, .. } => format!("{company}/folder/{n}"),
            NeedView::Message { company, id, .. } => format!("{company}/mail/{id}"),
            NeedView::OnMac { company, n, what, .. } => format!("{company}/{what}/{n}"),
        }
    }
}

/// The needs a computer listed, read one by one: a kind this phone doesn't know yet is passed
/// over, never the whole list.
pub fn needs(value: Value) -> Vec<NeedView> {
    match value {
        Value::Array(items) => items.into_iter().filter_map(|item| serde_json::from_value(item).ok()).collect(),
        _ => Vec::new(),
    }
}

/// Mail of yours sent: how it reached the bot, in words.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Sent {
    pub line: String,
}

/// How an answer to a bot's message goes back: a call in a channel is answered in its thread
/// there, as in the channel itself; anything else is a reply to the mail.
pub fn answer_request(company: &str, mail: &str, channel: &Option<String>, thread: &Option<String>, text: String) -> loomfox_link::proto::Request {
    use loomfox_link::proto::Request;
    match channel {
        Some(channel) => Request::Post { company: company.to_string(), channel: channel.clone(), text, thread: thread.clone() },
        None => Request::Reply { company: company.to_string(), mail: mail.to_string(), text },
    }
}

/// The bridge's words after a reply was sent, when the answer carries them.
pub fn sent_line(value: &Value) -> Option<String> {
    serde_json::from_value::<Sent>(value.clone()).ok().map(|sent| sent.line).filter(|line| !line.is_empty())
}

/// A list the computer sent, read item by item like `needs`.
pub fn list<T: serde::de::DeserializeOwned>(value: Value) -> Vec<T> {
    match value {
        Value::Array(items) => items.into_iter().filter_map(|item| serde_json::from_value(item).ok()).collect(),
        _ => Vec::new(),
    }
}

/// A channel. Revision 2 adds who is in it, who answers a post that @-mentions nobody (worked
/// out on the computer: the phone never guesses it), its newest post and when others posted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ChannelView {
    pub name: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub task: Option<TaskRef>,
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default)]
    pub answers: Vec<String>,
    #[serde(default)]
    pub called_only: bool,
    #[serde(default)]
    pub last: Option<PostView>,
    #[serde(default)]
    pub arrivals: Vec<u64>,
}

/// A channel post. `by` is `you` for yours; `called` (revision 2) is who a post of yours went to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct PostView {
    pub id: String,
    pub at: String,
    pub by: String,
    pub by_name: String,
    pub text: String,
    #[serde(default)]
    pub thread: Option<String>,
    #[serde(default)]
    pub called: Vec<String>,
}

/// A post of yours, written: who it called, by name.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Posted {
    pub post: PostView,
    pub called: Vec<String>,
    #[serde(default)]
    pub failed: Vec<String>,
}

/// A bot you can DM. Revision 2 adds its agent, your DM's newest turn, what it works on now and
/// when it answered you.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct BotView {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub last: Option<TurnView>,
    #[serde(default)]
    pub working: Option<String>,
    #[serde(default)]
    pub arrivals: Vec<u64>,
}

/// One turn of a DM. `by` is `you` for yours.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct TurnView {
    pub at: String,
    pub by: String,
    pub by_name: String,
    pub text: String,
}

/// A task on the board, read only. Revision 2 adds whether its bot works on it now, whether
/// something of it waits on you and its newest step.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct TaskView {
    pub project: String,
    pub id: String,
    pub title: String,
    /// `todo`, `doing`, `review`, `done`.
    pub status: String,
    #[serde(default)]
    pub bot: Option<String>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub updated: String,
    #[serde(default)]
    pub working: bool,
    #[serde(default)]
    pub waiting_on_you: bool,
    #[serde(default)]
    pub line: String,
}
