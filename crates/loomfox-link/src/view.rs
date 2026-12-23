//! What the computer shows a phone, as plain data: the `ok` of each [`crate::proto::Request`].
//! Both ends read these one definition: the computer fills them (`loomfox-bridge`), the phone
//! apps draw them. Each list item carries what its answer needs (a command's hash).
//!
//! Times are RFC 3339 (`2026-12-21T09:42:00Z`); the phone shows them in its own time zone.
//! Fields added after revision 1 default when absent, so a phone reads an older computer's
//! answers (see [`REVISION`]).

use serde::{Deserialize, Serialize};

/// The protocol revision this crate speaks, inside version 1 (`loomfox-bridge/1`): new requests
/// and fields are only ever added. A computer says its own in [`About`]; a request it doesn't
/// know is answered "That isn't something a phone can ask."
///
/// - 1: the first set (`companies` … `tasks`).
/// - 2: `about`, `portrait`, `sign_out`, `task`, `make_channel`, `archive_channel`,
///   `keep_channel`, `archived`, `delete_channel`, and the fields marked "since 2".
/// - 3: the fields and requests marked "since 3".
/// - 4: [`ProposedTask::brief`], and `make_tasks` / `start_task` carry what the phone showed
///   ([`ShownTask`]: title, brief, bot and project), which the computer checks before it acts.
pub const REVISION: u32 = 4;

/// The computer: its name ("MacBook Pro") and the revision it speaks. Since 2.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    pub computer: String,
    pub revision: u32,
}

/// A company, by the key requests name it with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyView {
    pub key: String,
    pub name: String,
}

/// A task named beside something else: its short id and title.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRef {
    pub id: String,
    pub title: String,
}

/// One line of what happened on a task, in words ("Mira started on OPN-3"), newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub text: String,
    pub at: String,
    /// A bot's own words on this step (what it asked), shown apart and quoted as the bot's:
    /// never part of `text`. Empty for most steps.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub words: String,
}

/// One thing waiting on you. `company` is the company's key, `company_name` its name. Bots are
/// named for showing and by id (`bot_id`, `bot_ids`, `from_id`) for their portraits.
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
        #[serde(default)]
        bot_id: String,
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
        /// Whether its one line would hide anything (several lines, long, spaces around it,
        /// control or invisible characters): the Mac's own rule. Then it is approved only from
        /// its page, after it is read whole. Since 3; missing (an older Mac) reads as true, so
        /// a phone never skips the look.
        #[serde(default = "yes")]
        needs_review: bool,
        asked: String,
        /// When it is denied if nobody answers.
        expires: String,
        /// Why the agent stopped to ask, in words. Since 2.
        #[serde(default)]
        why: String,
        /// The task the run works on, and its latest steps. Since 2.
        #[serde(default)]
        task: Option<TaskRef>,
        #[serde(default)]
        steps: Vec<Step>,
    },
    /// Bots ask to work in a folder: Not now here; Allow on the Mac.
    Folder {
        company: String,
        company_name: String,
        n: u32,
        bots: Vec<String>,
        #[serde(default)]
        bot_ids: Vec<String>,
        agent: String,
        title: String,
        place: String,
        folder: String,
        why: String,
        asked: String,
        /// The project the folder belongs to, by name, if any. Since 2.
        #[serde(default)]
        project: String,
        /// The task the bot is held on, if any. Since 2.
        #[serde(default)]
        task: Option<String>,
    },
    /// A bot's message to you: a question to answer, or a message to reply to. `choices` are
    /// the answers a question offers (each sent as your reply when tapped).
    Message {
        company: String,
        company_name: String,
        id: String,
        from: String,
        #[serde(default)]
        from_id: String,
        kind: String,
        subject: String,
        body: String,
        task: Option<String>,
        at: String,
        /// The bot's agent ("Codex"). Since 2.
        #[serde(default)]
        agent: String,
        /// Since 2.
        #[serde(default)]
        choices: Vec<String>,
        /// For a bot calling you in a channel: the channel, and the thread to answer in. A
        /// `post` there with this `thread` answers it, as in the channel itself. Since 2.
        #[serde(default)]
        channel: Option<String>,
        #[serde(default)]
        thread: Option<String>,
    },
    /// Anything else waiting on you: decided on the Mac. `what` is an approval's kind, or
    /// `unfinished` (your answer stopped short: tried again on the Mac only), or `budget` (a bot
    /// at its budget's stop, `n` 0) or `memory` (run `n`'s memory clashes).
    OnMac {
        company: String,
        company_name: String,
        n: u32,
        what: String,
        title: String,
        from: String,
        #[serde(default)]
        from_id: String,
        asked: String,
    },
}

impl NeedView {
    /// The key of the company it waits in.
    pub fn company(&self) -> &str {
        match self {
            NeedView::Command { company, .. } | NeedView::Folder { company, .. } | NeedView::Message { company, .. } | NeedView::OnMac { company, .. } => company,
        }
    }

    /// When it was asked.
    pub fn asked(&self) -> &str {
        match self {
            NeedView::Command { asked, .. } | NeedView::Folder { asked, .. } | NeedView::OnMac { asked, .. } => asked,
            NeedView::Message { at, .. } => at,
        }
    }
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelView {
    pub name: String,
    pub purpose: String,
    /// The task it was made for (`FORGE-2`), if any. Since 2.
    #[serde(default)]
    pub task: Option<TaskRef>,
    /// The task's status (`todo`, `doing`, `review`, `done`), with `task`. Since 2.
    #[serde(default)]
    pub task_status: String,
    /// Its bots by name; empty when it lists none (then every bot of the company is in it).
    /// Since 2.
    #[serde(default)]
    pub members: Vec<String>,
    /// Who gets your post that @-mentions nobody, by name and by id: worked out on the
    /// computer, never guessed on the phone. Since 2.
    #[serde(default)]
    pub answers: Vec<String>,
    #[serde(default)]
    pub answer_ids: Vec<String>,
    /// Only @-called bots answer here. Since 2.
    #[serde(default)]
    pub called_only: bool,
    /// The newest post, for the list. Since 2.
    #[serde(default)]
    pub last: Option<PostView>,
    /// When others posted (Unix seconds, oldest first, the last 100): the phone counts those
    /// after it last opened the channel. Since 2.
    #[serde(default)]
    pub arrivals: Vec<u64>,
    /// How many posts it holds. Since 2.
    #[serde(default)]
    pub count: usize,
    /// When it was archived. Since 2.
    #[serde(default)]
    pub archived: Option<String>,
    /// Its task is done and you haven't kept or archived it: offer to archive. Since 2.
    #[serde(default)]
    pub offer_archive: bool,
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
    /// Who your post went to, by name. Since 2.
    #[serde(default)]
    pub called: Vec<String>,
    /// A bot's question: the answers it offers. Since 2.
    #[serde(default)]
    pub choices: Vec<String>,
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotView {
    pub id: String,
    pub name: String,
    pub role: String,
    pub paused: bool,
    /// Its agent, as people know it ("Claude Code"). Since 2.
    #[serde(default)]
    pub agent: String,
    /// The newest turn of your DM with it, for the list. Since 2.
    #[serde(default)]
    pub last: Option<TurnView>,
    /// Working now: on this task (`FORGE-2`), or `""` on something else. Since 2.
    #[serde(default)]
    pub working: Option<String>,
    /// When it answered you in the DM (Unix seconds, the last 100). Since 2.
    #[serde(default)]
    pub arrivals: Vec<u64>,
}

/// One turn of a DM. `by` is `you` for yours.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnView {
    pub at: String,
    pub by: String,
    pub by_name: String,
    pub text: String,
    /// Short answers the bot offers, shown as quick replies. Since 2.
    #[serde(default)]
    pub questions: Vec<String>,
    /// The tasks this answer proposed, or the ones made from it. Since 3.
    #[serde(default)]
    pub proposal: Option<ProposalView>,
}

/// What a bot's DM answer proposed: tasks you make with `make_tasks` (nothing starts), then
/// start one by one with `start_task`. Since 3.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalView {
    pub tasks: Vec<ProposedTask>,
    /// The tasks are made: each has its id, and Start where it may start.
    pub made: bool,
    /// Why the answer's proposal was refused.
    #[serde(default)]
    pub error: Option<String>,
}

/// One task in a proposal.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedTask {
    /// Its id (OPN-7), once made.
    pub id: Option<String>,
    pub title: String,
    /// What the bot is told to do, under the title. Since 4.
    #[serde(default)]
    pub brief: String,
    /// The bot it is for: id and name.
    pub assignee: String,
    pub assignee_name: String,
    pub project: String,
    /// Where it stands once made: `To do`, `Doing`, `In review`, `Done`, `Waits for OPN-7`,
    /// or why it wasn't made or didn't start.
    pub line: String,
    /// It may start now.
    pub can_start: bool,
    /// Its title or brief holds characters that don't print as themselves
    /// ([`crate::visible::hides_anything`]): a phone shows the title with their codes and offers
    /// neither Make nor Start, which then happen on the computer. Missing reads as true.
    #[serde(default = "yes")]
    pub hidden: bool,
}

/// A proposed task as the phone showed it, sent back with `make_tasks` and `start_task` so the
/// computer acts only on what was on the screen: the raw text it was given, not the drawn one.
/// Since 4.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownTask {
    pub title: String,
    pub brief: String,
    pub assignee: String,
    pub project: String,
}

impl From<&ProposedTask> for ShownTask {
    fn from(task: &ProposedTask) -> Self {
        Self { title: task.title.clone(), brief: task.brief.clone(), assignee: task.assignee.clone(), project: task.project.clone() }
    }
}

/// A task, read only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskView {
    pub project: String,
    pub id: String,
    pub title: String,
    /// `todo`, `doing`, `review`, `done`.
    pub status: String,
    pub bot: Option<String>,
    pub body: String,
    pub updated: String,
    /// The bot's id, for its portrait. Since 2.
    #[serde(default)]
    pub bot_id: Option<String>,
    /// Its bot is working on it now. Since 2.
    #[serde(default)]
    pub working: bool,
    /// Something of it waits in Needs you. Since 2.
    #[serde(default)]
    pub waiting_on_you: bool,
    /// The newest step, in words. Since 2.
    #[serde(default)]
    pub line: String,
}

/// A task in full, for its page. Since 2.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDetail {
    pub task: TaskView,
    /// The bot that made it, by name; empty when the task names no bot (the phone then shows no
    /// maker: the task file is one bots can write, so it never says "You").
    pub made_by: String,
    pub bots: Vec<TaskBot>,
    /// Newest first.
    pub steps: Vec<Step>,
    /// Its channel, if one was made for it.
    pub channel: Option<ChannelView>,
    /// The name a new channel for it gets.
    pub channel_name: String,
}

/// A bot on a task: what it does there and whether it works now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskBot {
    pub id: String,
    pub name: String,
    pub agent: String,
    /// Its part, in words: "does the task", "reviews it".
    pub part: String,
    pub working: bool,
}

/// A bot's portrait. Since 2.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Portrait {
    /// `png`, `jpg` or `webp`.
    pub ext: String,
    /// The image, base64 (standard alphabet, padded).
    pub data: String,
}

/// A missing flag that guards something reads as set: an older computer that doesn't send it
/// gets the careful path.
fn yes() -> bool {
    true
}

#[cfg(test)]
mod needs_review_tests {
    use super::*;

    #[test]
    fn a_command_from_a_computer_that_sends_no_needs_review_needs_review() {
        let older = serde_json::json!({
            "type": "command", "company": "me/co", "company_name": "Co", "n": 1, "bot": "Mira", "agent": "Claude Code",
            "title": "t", "call": "ls", "tool": "Bash", "place": "forge", "cwd": "/w", "cwd_usual": true,
            "extra": "", "hash": "h", "asked": "", "expires": ""
        });
        let need: NeedView = serde_json::from_value(older).unwrap();
        assert!(matches!(need, NeedView::Command { needs_review: true, .. }));
    }
}
