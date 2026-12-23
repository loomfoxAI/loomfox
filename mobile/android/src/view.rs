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

/// The bridge's words after a reply was sent, when the answer carries them.
pub fn sent_line(value: &Value) -> Option<String> {
    serde_json::from_value::<Sent>(value.clone()).ok().map(|sent| sent.line).filter(|line| !line.is_empty())
}
