//! What you do about what waits on you, the same from every place you do it: the app's
//! buttons, and `loomfox bridge` for your phone. Each action reads the folder, writes your
//! answer and starts what follows it (an approved step's task, the bot woken for a reply or
//! a post), through the session host.
//!
//! Every action says who asks ([`Caller`]). A phone gets less than the desk: never a lasting
//! grant (Always allow, folder access for more than the request), and nothing beyond what
//! its v1 screens offer. That is checked here, not only by what a screen shows.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use loomfox_core::Company;
use loomfox_core::approval::{self, AccessKind, Approval, CommandAnswer, Kind, Status};
use loomfox_core::channel::{self, Channel, Outcome, Post};
use loomfox_core::decided::FollowUp;
use loomfox_core::mail::{self, Mailbox};
use loomfox_core::orchestrate::{Sent, Sender};
use loomfox_core::task::TaskStatus;

use crate::client::Host;
use crate::decided::{Reached, Started};
use crate::wake::Delivery;
use crate::summon::{self, Answered, Scope, Woken};

/// Who asks for an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    /// You at the Mac: the app or the command line.
    Desktop,
    /// A paired phone, through `loomfox bridge`.
    Phone,
}

/// What an action needs from the place it runs in: the session host (started when a run must
/// start), the sessions running now, and Claude Code's state file.
pub trait Env {
    /// The session host, to start a run. Asked for only when one starts.
    fn host(&self) -> Result<Arc<Host>, String>;
    /// The host's folder, to type mail into idle sessions; None when there is none.
    fn host_dir(&self) -> Option<PathBuf>;
    /// The session files of the sessions running now ([`loomfox_core::orchestrate`]'s `live`).
    fn live(&self) -> Vec<PathBuf>;
    /// Claude Code's state file, `~/.claude.json`.
    fn claude_json(&self) -> Option<PathBuf> {
        loomfox_core::folder_trust::user_claude_json()
    }
}

/// [`Env`] for a process outside the app (the command line, `loomfox bridge`): the host in
/// `dir`, started when a run must start, as `loomfox approval` does.
#[derive(Clone, Debug, Default)]
pub struct HostEnv {
    pub dir: Option<PathBuf>,
}

impl HostEnv {
    /// The host Loomfox uses ([`crate::dir`]: `LOOMFOX_HOST_DIR`, else the app's state folder).
    pub fn new() -> Self {
        Self { dir: crate::dir() }
    }
}

impl Env for HostEnv {
    fn host(&self) -> Result<Arc<Host>, String> {
        self.dir.as_deref().ok_or_else(|| "Loomfox's host folder can't be found".to_string()).and_then(summon::host_in)
    }

    fn host_dir(&self) -> Option<PathBuf> {
        self.dir.clone()
    }

    fn live(&self) -> Vec<PathBuf> {
        // Only a host already running: listing what runs never starts one.
        let Some(host) = self.dir.as_deref().and_then(|dir| Host::connect(dir).ok()) else { return Vec::new() };
        summon::live_files(&host)
    }
}

/// Why a phone can't do this: said on the phone.
pub const ON_YOUR_MAC: &str = "Do this on your Mac.";

/// A command a bot's agent asks to run: Allow once (with the hash of the call as you were
/// shown it), Always allow (the desk only) or Deny. Told apart by Loomfox's own record too, as
/// the agent can rewrite the item's kind. [`approval::answer_command`] refuses an Allow whose
/// call changed since it was shown.
pub fn answer_command(company: &Path, n: u32, answer: CommandAnswer, shown_hash: &str, caller: Caller) -> Result<Approval, String> {
    if caller == Caller::Phone && answer == CommandAnswer::Always {
        return Err(format!("Always allow is set on your Mac. {ON_YOUR_MAC}"));
    }
    let item = approval::get(company, &n.to_string())?;
    if !is_command(company, &item) {
        return Err("This isn't a request to run a command.".into());
    }
    approval::answer_command(company, n, answer, shown_hash)
}

/// Whether `item` is a command request: by its own fields or by Loomfox's record of it.
pub fn is_command(company: &Path, item: &Approval) -> bool {
    approval::command::is_command(item) || approval::command::record(company, item.n).is_some()
}

/// Whether `item` asks for folder access (and is not a command request in disguise).
pub fn is_folder_ask(company: &Path, item: &Approval) -> bool {
    item.kind == Kind::Access && item.access.as_ref().is_some_and(|ask| ask.kind == AccessKind::FolderTrust) && !is_command(company, item)
}

/// Not now on folder-access request `n`: it is set aside, and the bots wait.
pub fn folder_not_now(company: &Path, n: u32) -> Result<Approval, String> {
    let item = approval::get(company, &n.to_string())?;
    if !is_folder_ask(company, &item) {
        return Err("This isn't a request for folder access.".into());
    }
    if item.status.decided() {
        return Err("This request was already answered.".into());
    }
    approval::access_not_now(&item)
}

/// Allow on folder-access request `item` ([`summon::allow_folder`]): the bots in `scope` may
/// work in the folder from now on, and are woken again for what they were called for. That is
/// a lasting grant, so a phone can't make it.
pub fn allow_folder(env: &impl Env, company: &Company, item: &Approval, scope: &Scope, caller: Caller) -> Result<Answered, String> {
    if caller == Caller::Phone {
        return Err(format!("Folder access lasts, so it is given on your Mac. {ON_YOUR_MAC}"));
    }
    if !is_folder_ask(&company.path, item) {
        return Err("This isn't a request for folder access.".into());
    }
    let globe = loomfox_core::worker::globe_of(&company.path).unwrap_or_default();
    let claude_json = env.claude_json().ok_or("No home folder.")?;
    summon::allow_folder(|| env.host(), &globe, company, item, &claude_json, scope)
}

/// "Allow all" on the requests `ns` you set aside that a grant just given covers
/// ([`summon::allow_set_aside`]).
pub fn allow_set_aside(env: &impl Env, company: &Company, ns: &[u32], caller: Caller) -> Result<Answered, String> {
    if caller == Caller::Phone {
        return Err(format!("Folder access lasts, so it is given on your Mac. {ON_YOUR_MAC}"));
    }
    let globe = loomfox_core::worker::globe_of(&company.path).unwrap_or_default();
    let claude_json = env.claude_json().ok_or("No home folder.")?;
    summon::allow_set_aside(|| env.host(), &globe, company, ns, &claude_json)
}

/// A decision written, and what is left to start after it ([`start_follow_up`]).
#[derive(Debug)]
pub struct Decided {
    pub approval: Approval,
    pub follow: FollowUp,
}

/// Your decision on approval `item` (as you were shown it, never read again) that is neither
/// a command nor an access request: written, a held message to everyone sent once approved,
/// and what follows worked out ([`loomfox_core::decided::follow_up`]). `trash` is where a
/// declined hire's folder goes. Only the desk decides these.
pub fn decide(env: &impl Env, company: &Company, item: &Approval, status: Status, note: Option<&str>, trash: Option<&Path>, caller: Caller) -> Result<Decided, String> {
    if caller == Caller::Phone {
        return Err(ON_YOUR_MAC.into());
    }
    if item.kind == Kind::Access || is_command(&company.path, item) {
        return Err("This request has its own answers.".into());
    }
    Ok(answered(loomfox_core::decided::answer(company, item, status, note, trash, &env.live())?))
}

/// Try again on an answer that was cut short ([`loomfox_core::decided::retry`]): what isn't done
/// yet. Only the desk.
pub fn retry(env: &impl Env, company: &Company, item: &Approval, unsure: bool, trash: Option<&Path>, caller: Caller) -> Result<Decided, String> {
    if caller == Caller::Phone {
        return Err(ON_YOUR_MAC.into());
    }
    Ok(answered(loomfox_core::decided::retry(company, item, unsure, trash, &env.live())?))
}

fn answered(answered: loomfox_core::decided::Answered) -> Decided {
    // A held message is typed into idle sessions with what follows ([`start_follow_up`]).
    Decided { approval: answered.follow.approval.clone(), follow: answered.follow }
}

/// Starts what a decision leaves to start ([`crate::decided::start`]): an approved step's task
/// for its assignee, or the one who asked woken with your answer. Returns the approval as it
/// now is (with why nothing started) and what started.
pub fn start_follow_up(env: &impl Env, company: &Company, follow: FollowUp) -> (Approval, Started) {
    let globe = loomfox_core::worker::globe_of(&company.path).unwrap_or_default();
    let claude_json = env.claude_json().unwrap_or_default();
    crate::decided::start(|| env.host(), env.host_dir().as_deref(), &claude_json, company, follow, |worker| summon::agent_for(&globe, company, worker))
}

/// Your reply to message `id` from a bot ([`loomfox_core::decided::reply_from_you`]), and the
/// bot reached with it ([`crate::decided::reach`]). From a phone: words only, and only to a
/// message sent to you.
pub fn reply(env: &impl Env, company: &Company, id: &str, text: &str, caller: Caller) -> Result<Reached, String> {
    if caller == Caller::Phone && !to_you(company, id) {
        return Err("That message isn't one to you.".into());
    }
    let reach = loomfox_core::decided::reply_from_you(company, id, text, &[], &env.live())?;
    let globe = loomfox_core::worker::globe_of(&company.path).unwrap_or_default();
    let claude_json = env.claude_json().unwrap_or_default();
    Ok(crate::decided::reach(|| env.host(), env.host_dir().as_deref(), &claude_json, company, reach, |worker| summon::agent_for(&globe, company, worker)))
}

/// Whether message `id` is in your box (waiting, or read).
pub fn to_you(company: &Company, id: &str) -> bool {
    let mine = |list: Vec<mail::Mail>| list.into_iter().any(|mail| mail.id == id);
    mine(mail::waiting(&company.path, &Mailbox::God)) || mine(mail::delivered(&company.path, &Mailbox::God))
}

/// A post of yours written to a channel: who it called, and who is left to wake.
#[derive(Clone, Debug)]
pub struct Written {
    pub post: Post,
    /// What went wrong for some of those it called, one line each.
    pub failed: Vec<String>,
    /// The bots it called that have a run going, with that run: it has the post as mail, and
    /// [`answer_busy`] gets it answered.
    pub busy: Vec<(String, u32)>,
    /// The bots with no run going, to wake for it ([`wake_post`]).
    pub wake: Vec<String>,
    /// It answered questions to you waiting in its thread.
    pub replied: bool,
}

/// The questions to you that wait in the thread under `root` in `channel` (a bot's question,
/// mailed to you): your reply in that thread answers them.
pub fn asked_in_thread(company: &Company, channel: &Channel, root: &str) -> Vec<String> {
    let waiting = mail::waiting(&company.path, &Mailbox::God);
    channel::posts(channel)
        .iter()
        .filter(|post| post.id == root || post.thread.as_deref() == Some(root))
        .filter_map(|post| channel::asked_mail(&waiting, channel, post).map(|mail| mail.id.clone()))
        .collect()
}

/// Writes your post `text` in `channel` (in the thread under `thread`, if any) as
/// [`channel::post`] does, which decides who it calls: the bots it @-mentions, else the
/// channel's own (every hired, unpaused bot for most channels). Your reply also answers the
/// questions `asked` ([`asked_in_thread`]). Nobody is woken yet: that is [`wake_post`].
pub fn write_post(env: &impl Env, company: &Company, channel: &Channel, text: &str, thread: Option<&str>, asked: &[String]) -> Result<Written, String> {
    let live = env.live();
    let posted = channel::post(company, channel, &Sender::You, text, thread, &live)?;
    let mut failed = Vec::new();
    for id in asked {
        if let Err(error) = loomfox_core::orchestrate::reply(company, &Sender::You, id, text.to_string(), &live) {
            failed.push(error);
        }
    }
    let mut busy = Vec::new();
    let mut wake = Vec::new();
    for call in posted.calls {
        if let (channel::Mention::Worker(id), Outcome::Sent(Sent::Posted(posted))) = (&call.mention, &call.outcome) {
            busy.extend(posted.iter().filter_map(|(mailbox, _)| if let Mailbox::Dispatch(n) = mailbox { Some((id.clone(), *n)) } else { None }));
        }
        match call.outcome {
            Outcome::Wake(worker) => wake.push(worker),
            Outcome::Failed(error) => failed.push(error),
            Outcome::Sent(_) => {},
        }
    }
    Ok(Written { post: posted.post, failed, busy, wake, replied: !asked.is_empty() })
}

/// The bots a post of yours called that have a run going (`busy`, [`Written::busy`]), and what came
/// of it for each: one answering the same thread is stopped and answers the post, one on anything
/// else reads it when its turn ends ([`crate::wake::answer_now`]). All at once, as each may take
/// a few seconds.
pub fn answer_busy(host_dir: Option<&Path>, company: &Company, channel: &Channel, post: &Post, busy: &[(String, u32)]) -> Vec<(String, u32, Delivery)> {
    let conversation = loomfox_core::turn::channel(&channel.name, post.thread.as_deref().unwrap_or(&post.id));
    let reach = |n: u32| match (host_dir, loomfox_core::dispatch::get(company, n)) {
        (Some(dir), Some(run)) => crate::wake::answer_now(dir, &run.session_file, &conversation),
        _ => Delivery::Waiting(1, "no session host".into()),
    };
    std::thread::scope(|scope| {
        let each: Vec<_> = busy.iter().map(|(bot, n)| (bot, *n, scope.spawn(|| reach(*n)))).collect();
        each.into_iter().map(|(bot, n, reached)| (bot.clone(), n, reached.join().unwrap_or(Delivery::Nothing))).collect()
    })
}

/// Who started for a post of yours, and why the others didn't.
#[derive(Clone, Debug, Default)]
pub struct Woke {
    /// Each bot started, with its run.
    pub started: Vec<(String, u32)>,
    /// Why some couldn't start, each line once.
    pub failed: Vec<String>,
}

/// Wakes the bots a post of yours called (`workers`, [`Written::wake`]) for `post`; with
/// `replied`, the questions it answered are typed into their idle sessions first. Those that
/// can't start get the post as mail ([`summon::answer_all`]). `globe` is the company's globe
/// folder, where its bots' agents are set.
pub fn wake_post(env: &impl Env, globe: &Path, company: &Company, channel: &Channel, post: &Post, workers: &[String], replied: bool) -> Woke {
    if replied && let Some(dir) = env.host_dir() {
        crate::wake::deliver_all(&dir, &company.path, false);
    }
    let mut out = Woke::default();
    if workers.is_empty() {
        return out;
    }
    let claude_json = env.claude_json().unwrap_or_default();
    let answered = summon::answer_all(|| env.host(), globe, company, channel, post, workers, &claude_json);
    out.started = answered
        .each
        .into_iter()
        .filter_map(|(worker, woken)| match woken {
            Woken::Started(n) => Some((worker, n)),
            Woken::Waiting(_) => None,
        })
        .collect();
    let mut seen = std::collections::HashSet::new();
    out.failed = answered.notes.into_iter().filter(|line| seen.insert(line.clone())).collect();
    out
}

/// Your post in channel `name` of `company`, written and its bots woken ([`write_post`], then
/// [`wake_post`]): what a phone sends. A reply in a thread answers the questions to you there.
pub fn post(env: &impl Env, company: &Company, name: &str, text: &str, thread: Option<&str>) -> Result<(Written, Woke), String> {
    // Only the channel named exactly: never one a name is cleaned into.
    let channel = channel::get(&company.path, name).filter(|channel| channel.name == name).ok_or_else(|| format!("There is no channel #{name}."))?;
    if let Some(root) = thread
        && !channel::posts(&channel).iter().any(|post| post.id == root)
    {
        return Err("That thread is gone.".into());
    }
    let asked = thread.map(|root| asked_in_thread(company, &channel, root)).unwrap_or_default();
    let written = write_post(env, company, &channel, text, thread, &asked)?;
    let globe = loomfox_core::worker::globe_of(&company.path).unwrap_or_default();
    answer_busy(env.host_dir().as_deref(), company, &channel, &written.post, &written.busy);
    let woke = wake_post(env, &globe, company, &channel, &written.post, &written.wake, written.replied);
    Ok((written, woke))
}

/// Your direct message `text` to bot `fox`: kept in your DM with it, and the bot started (or
/// its open DM session told) to answer it with its own tools ([`summon::dm_wake`]). It replies
/// with `loomfox dm reply`, into the same conversation. Words only.
pub fn dm(env: &impl Env, company: &Company, fox: &str, text: &str) -> Result<summon::DmStart, String> {
    dm_kept(env, company, fox, text)?
}

/// [`dm`], telling apart a message not kept (the outer error) from one kept whose bot didn't
/// start (the inner error): the message is in the DM either way then.
pub fn dm_kept(env: &impl Env, company: &Company, fox: &str, text: &str) -> Result<Result<summon::DmStart, String>, String> {
    dm_keyed(env, company, fox, text).map(|(started, _)| started)
}

/// [`dm_kept`], with your message's key in the DM ([`loomfox_core::turn::message_key`]) as it
/// was kept: what tells the bot's turn on it from its turns on others.
pub fn dm_keyed(env: &impl Env, company: &Company, fox: &str, text: &str) -> Result<(Result<summon::DmStart, String>, Option<String>), String> {
    use loomfox_core::workflow_chat;
    let bot = company.foxes().into_iter().find(|each| each.id == fox).ok_or("That bot isn't in the company.")?;
    let mine = workflow_chat::yours(text, &[])?;
    workflow_chat::keep(&company.path, &bot.id, &mine)?;
    let turns = workflow_chat::turns(&company.path, &bot.id);
    // The newest of yours, up to the one just kept: one sent meanwhile is never this one's.
    let end = turns.iter().rposition(|turn| turn.yours() && turn.ts == mine.ts && turn.text == mine.text).map_or(turns.len(), |at| at + 1);
    let turns = &turns[..end];
    let message = loomfox_core::turn::message_key(turns);
    let started = (|| {
        let actions = loomfox_core::chat_actions::section_for(&company.path, &bot.id);
        let prompt = workflow_chat::work_prompt(&company.name, &bot.name, turns, &actions);
        let follow_up = workflow_chat::follow_up(turns);
        let message = message.clone();
        let globe = loomfox_core::worker::globe_of(&company.path).unwrap_or_default();
        let spec = summon::agent_for(&globe, company, &bot.id)?;
        let claude_json = env.claude_json().unwrap_or_default();
        let host = env.host()?;
        summon::dm_wake(&host, company, &bot.id, prompt, follow_up, message, spec, &claude_json, None)
    })();
    Ok((started, message))
}

/// Moves task `id` of `company` from `from` (the status you saw) to `to`, as the task page's
/// status picker does on the Mac (logged with that status's verb). Refused when it moved on
/// since. Discarded is the Mac's alone, and so is Done for a task that lands on a branch when
/// approved, since that merges ([`loomfox_core::land::approve`], which reads the branch first).
///
/// `seen`, when given, is the project id and what the caller was shown of the task: the move
/// then happens only in that project, and only while the task's record, read under its lock,
/// still says it ([`loomfox_core::task::set_status_seen`]).
pub fn move_task(
    company: &Company,
    id: &str,
    from: TaskStatus,
    to: TaskStatus,
    caller: Caller,
    seen: Option<(&str, &loomfox_core::task::Seen)>,
) -> Result<loomfox_core::task::Task, String> {
    let (project, task) = find_task(company, id).ok_or_else(|| format!("There is no task {id}."))?;
    if task.status != from {
        return Err(format!("{id} is {} now, not {}. Look again before you move it.", task.status.as_str(), from.as_str()));
    }
    if to == from {
        return Ok(task);
    }
    if caller == Caller::Phone {
        if to == TaskStatus::Discarded {
            return Err("Discard a task on your computer.".into());
        }
        if to == TaskStatus::Done
            && let Some(branch) = loomfox_core::land::seen(&project, &task).target
        {
            return Err(format!("Approving {id} merges it into {branch}: approve it on your computer, where you can see the change."));
        }
    }
    // You asked for it, here in this process: the line says so (and from where).
    let (by, detail) = (loomfox_core::fox::GOD, (caller == Caller::Phone).then_some(loomfox_core::activity::PHONE));
    match seen {
        Some((project_id, _)) if project.id != project_id => Err(format!("{id} changed since you saw it. Look again before you move it.")),
        Some((_, seen)) => loomfox_core::task::set_status_seen(&project, &task, from, to, seen, by, detail),
        None => loomfox_core::task::set_status_as(&project, &task, to, by, detail),
    }
}

/// Starts To do task `id` of `company` on its bot, as Start on the Mac's task page does: only
/// while it is still in To do, in project `project_id`, for the same bot, saying what you saw
/// (`title`, `body`, checked again on the task as it starts); then
/// [`crate::decided::start_task`] (paused, over budget, folder trust, moved to Doing).
pub fn start_task(env: &impl Env, company: &Company, id: &str, project_id: &str, bot: &str, title: &str, body: &str) -> Result<u32, String> {
    let (project, task) = find_task(company, id).ok_or_else(|| format!("There is no task {id}."))?;
    if project.id != project_id {
        return Err(format!("{id} changed since you saw it. Look again before you start it."));
    }
    if task.status != TaskStatus::Todo {
        return Err(format!("{id} isn't in To do any more."));
    }
    if task.fox.as_deref() != Some(bot) {
        return Err(format!("{id} is for another bot now."));
    }
    if (task.title.trim(), task.body.trim()) != (title.trim(), body.trim()) {
        return Err(format!("{id} changed since you saw it. Look again before you start it."));
    }
    let work = loomfox_core::decided::Work { project, task, assignee: bot.to_string(), by: Some(loomfox_core::fox::GOD.to_string()), channel: None, approved: Some((title.to_string(), body.to_string())) };
    let globe = loomfox_core::worker::globe_of(&company.path).unwrap_or_default();
    let claude_json = env.claude_json().unwrap_or_default();
    crate::decided::start_task(|| env.host(), &claude_json, company, &work, |worker| summon::agent_for(&globe, company, worker))
}

/// Task `id` (its short id or its key) of `company`, with its project.
fn find_task(company: &Company, id: &str) -> Option<(loomfox_core::Project, loomfox_core::task::Task)> {
    let foxes = company.foxes();
    let ids: Vec<String> = foxes.iter().map(|fox| fox.id.clone()).collect();
    let name = |id: &str| foxes.iter().find(|fox| fox.id == id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string());
    company.projects().into_iter().filter(|project| !project.removed).find_map(|project| {
        let task = loomfox_core::task::list(&project, &ids, &name).into_iter().find(|task| task.id.as_deref() == Some(id) || task.key == id)?;
        Some((project, task))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use loomfox_core::approval::{AccessRequest, NewApproval, NewCommandAsk};
    use loomfox_core::channel::NewChannel;

    /// No host, nothing running: what would start says why it didn't.
    struct NoHost;

    impl Env for NoHost {
        fn host(&self) -> Result<Arc<Host>, String> {
            Err("no host in this test".into())
        }
        fn host_dir(&self) -> Option<PathBuf> {
            None
        }
        fn live(&self) -> Vec<PathBuf> {
            Vec::new()
        }
        fn claude_json(&self) -> Option<PathBuf> {
            None
        }
    }

    fn fixture() -> (tempfile::TempDir, Company) {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("state")).unwrap();
        loomfox_core::git::use_trust_file_on_this_thread(tmp.path().join("state/trusted-repos.toml"));
        let path = tmp.path().join("globes/me/companies/co");
        for id in ["fern", "reed"] {
            let fox = path.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{}{}\"\nreports_to = \"GOD\"\n", id[..1].to_uppercase(), &id[1..])).unwrap();
        }
        std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
        (tmp, Company::open(&path).unwrap())
    }

    fn command(company: &Company, target: &str) -> Approval {
        let ask = NewCommandAsk {
            fox: "fern".into(),
            name: "Fern".into(),
            agent: "Claude Code".into(),
            tool: "Bash".into(),
            input: serde_json::json!({ "command": target }),
            target: target.into(),
            cwd: company.path.display().to_string(),
            cwd_usual: true,
            bound: true,
            place: "#general".into(),
            session: Some("s1".into()),
            wait_secs: 600,
            ..NewCommandAsk::default()
        };
        approval::ask_command(&company.path, &ask).unwrap()
    }

    fn shown_hash(company: &Company, n: u32) -> String {
        let item = approval::command::shown(&company.path, approval::get(&company.path, &n.to_string()).unwrap());
        item.access.unwrap().hash
    }

    fn folder(company: &Company) -> Approval {
        let ask = AccessRequest { fox: "fern".into(), agent: "Claude Code".into(), target: company.path.join("projects/shop").display().to_string(), ..AccessRequest::default() };
        approval::ask_folder(&company.path, &approval::NewAccessRequest { ask, name: "Fern".into(), channel: Some("general".into()) }).unwrap()
    }

    #[test]
    fn a_phone_allows_a_command_once_with_the_call_it_was_shown() {
        let (_tmp, company) = fixture();
        let item = command(&company, "git push origin task/2");
        let hash = shown_hash(&company, item.n);
        let done = answer_command(&company.path, item.n, CommandAnswer::Once, &hash, Caller::Phone).unwrap();
        assert_eq!(done.status, Status::Approved);
        assert_eq!(done.decision_note.as_deref(), Some(approval::ALLOWED_ONCE));
    }

    #[test]
    fn a_phone_never_always_allows_and_never_allows_unseen() {
        let (_tmp, company) = fixture();
        let item = command(&company, "ls");
        let hash = shown_hash(&company, item.n);
        assert!(answer_command(&company.path, item.n, CommandAnswer::Always, &hash, Caller::Phone).is_err());
        assert!(answer_command(&company.path, item.n, CommandAnswer::Once, "", Caller::Phone).is_err());
        assert!(answer_command(&company.path, item.n, CommandAnswer::Once, "not-the-hash", Caller::Phone).is_err());
        assert_eq!(approval::get(&company.path, &item.n.to_string()).unwrap().status, Status::Pending);
        // Deny needs nothing shown.
        assert_eq!(answer_command(&company.path, item.n, CommandAnswer::Deny, "", Caller::Phone).unwrap().status, Status::Declined);
    }

    #[test]
    fn a_command_rewritten_after_it_was_shown_is_not_allowed() {
        let (_tmp, company) = fixture();
        let item = command(&company, "git status");
        let hash = shown_hash(&company, item.n);
        // The agent rewrites the item in the company folder: the record still decides.
        let text = std::fs::read_to_string(&item.file).unwrap().replace("git status", "rm -rf ~");
        std::fs::write(&item.file, text).unwrap();
        let shown = approval::command::shown(&company.path, approval::get(&company.path, &item.n.to_string()).unwrap());
        assert_eq!(shown.access.as_ref().unwrap().target, "git status");
        // A second request with another call can't be allowed with the first one's hash.
        let other = command(&company, "rm -rf build");
        assert!(answer_command(&company.path, other.n, CommandAnswer::Once, &hash, Caller::Phone).is_err());
        assert!(answer_command(&company.path, item.n, CommandAnswer::Once, &hash, Caller::Phone).is_ok());
    }

    #[test]
    fn a_phone_sets_folder_access_aside_but_never_grants_it() {
        let (_tmp, company) = fixture();
        let item = folder(&company);
        let err = allow_folder(&NoHost, &company, &item, &Scope::Folder(vec!["fern".into()]), Caller::Phone).unwrap_err();
        assert!(err.contains("Mac"), "{err}");
        assert!(!loomfox_core::folder_trust::granted(&company, "fern", Path::new(&item.access.as_ref().unwrap().target)));
        let set_aside = folder_not_now(&company.path, item.n).unwrap();
        assert_eq!(set_aside.status, Status::Declined);
        assert!(folder_not_now(&company.path, item.n).is_err());
    }

    #[test]
    fn a_command_is_not_a_folder_and_a_folder_is_not_a_command() {
        let (_tmp, company) = fixture();
        let cmd = command(&company, "ls");
        let dir = folder(&company);
        assert!(folder_not_now(&company.path, cmd.n).is_err());
        assert!(answer_command(&company.path, dir.n, CommandAnswer::Deny, "", Caller::Phone).is_err());
    }

    #[test]
    fn the_desk_decides_an_approval_and_its_follow_up_is_worked_out() {
        let (_tmp, company) = fixture();
        channel::create(&company.path, &NewChannel { name: "general".into(), ..Default::default() }).unwrap();
        let item = approval::create(&company.path, &NewApproval { kind: Kind::Publish, title: "Publish the post".into(), requested_by: "fern".into(), channel: Some("general".into()), ..Default::default() }).unwrap();
        assert!(decide(&NoHost, &company, &item, Status::Approved, None, None, Caller::Phone).is_err());
        assert_eq!(approval::get(&company.path, &item.n.to_string()).unwrap().status, Status::Pending);
        let decided = decide(&NoHost, &company, &item, Status::Declined, Some("Not this week"), None, Caller::Desktop).unwrap();
        assert_eq!(decided.approval.status, Status::Declined);
        // Fern, who asked, is told; she can't be woken here (no folder access, or no host where
        // folder access isn't checked), and the approval says why.
        assert!(decided.follow.wake.as_ref().is_some_and(|wake| wake.fox == "fern"), "{:?}", decided.follow);
        let (after, started) = start_follow_up(&NoHost, &company, decided.follow);
        assert_eq!(started, Started::default());
        assert!(after.not_started.as_deref().is_some_and(|why| why.ends_with("the message waits for their next run")), "{:?}", after.not_started);
        assert_eq!(after.told.as_deref(), Some("fern"));
    }

    #[test]
    fn a_phone_replies_only_to_mail_sent_to_you() {
        let (_tmp, company) = fixture();
        let message = |to: &str| mail::NewMail {
            from: "worker:fern".into(),
            from_name: "Fern".into(),
            to: to.into(),
            kind: mail::Kind::Question,
            subject: "Tests first?".into(),
            body: "Should I add a test?".into(),
            reply_to: None,
            task: None,
            interrupt: false,
            about: None,
        };
        let mine = mail::post(&company.path, &Mailbox::God, message(loomfox_core::fox::GOD)).unwrap();
        let theirs = mail::post(&company.path, &Mailbox::Worker("reed".into()), message("worker:reed")).unwrap();
        assert!(reply(&NoHost, &company, &theirs.id, "No", Caller::Phone).is_err());
        reply(&NoHost, &company, &mine.id, "Yes, add it first", Caller::Phone).unwrap();
        assert!(mail::waiting(&company.path, &Mailbox::God).iter().all(|mail| mail.id != mine.id));
    }

    #[test]
    fn a_post_naming_nobody_calls_every_hired_bot() {
        let (_tmp, company) = fixture();
        channel::create(&company.path, &NewChannel { name: "general".into(), ..Default::default() }).unwrap();
        let (written, woke) = post(&NoHost, &company, "general", "Who can look at the build?", None).unwrap();
        let mut called = written.wake.clone();
        called.sort();
        assert_eq!(called, vec!["fern".to_string(), "reed".to_string()]);
        assert!(woke.started.is_empty());
        assert!(post(&NoHost, &company, "nope", "hi", None).is_err());
        assert!(post(&NoHost, &company, "general", "hi", Some("p-gone")).is_err());
    }
}
