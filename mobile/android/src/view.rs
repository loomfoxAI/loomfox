//! What the computer answers, as the phone reads it: the shared `loomfox_link::view` types
//! (revision 2), which read an older computer's answers too, plus what the phone asks of them.

use serde_json::Value;

pub use loomfox_link::view::{BotView, ChannelView, CompanyView, NeedView, PostView, Posted, Sent, Step, TaskView, TurnView};

/// What the phone asks of a need besides the shared fields.
pub trait NeedExt {
    fn company_name(&self) -> &str;
    fn hash(&self) -> &str;
    /// Who asks, by name: the bot, or the first of the bots.
    fn who(&self) -> &str;
    fn key(&self) -> String;
}

impl NeedExt for NeedView {
    fn company_name(&self) -> &str {
        match self {
            NeedView::Command { company_name, .. } | NeedView::Folder { company_name, .. } | NeedView::Message { company_name, .. } | NeedView::OnMac { company_name, .. } => company_name,
        }
    }

    /// The command's hash, the one it is approved by; empty for anything else.
    fn hash(&self) -> &str {
        match self {
            NeedView::Command { hash, .. } => hash,
            _ => "",
        }
    }

    /// Who asks, by name: the bot, or the first of the bots.
    fn who(&self) -> &str {
        match self {
            NeedView::Command { bot, .. } => bot,
            NeedView::Folder { bots, .. } => bots.first().map(String::as_str).unwrap_or(""),
            NeedView::Message { from, .. } | NeedView::OnMac { from, .. } => from,
        }
    }

    /// The same request on the same computer across refreshes.
    fn key(&self) -> String {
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
