//! What a paired phone may see and do on your Mac, and nothing more.
//!
//! The phone is a remote control: bots, files, memory and connectors stay on the Mac. A
//! [`Service`] is the whole v1 surface, an allowlist:
//!
//! - what waits on you, across every company ([`Service::needs`]);
//! - a command request: Allow once (for the call as it was shown) or Decline;
//! - a folder-access request: Not now (folder access lasts, so it is given on the Mac);
//! - a reply to a bot's message to you;
//! - channels and DMs: read, and post (a post that @-mentions nobody goes to every hired,
//!   unpaused bot, as from the Mac);
//! - tasks, read only.
//!
//! No terminal (no input to a session, ever), no files, no settings. Every action goes
//! through [`loomfox_host::actions`] as [`Caller::Phone`], which refuses lasting grants on its
//! own. The network link (pairing, encryption) is built on top of this, never around it.

pub mod listen;
pub mod pairing;
pub mod propose;
pub mod proto;
pub mod store;
pub mod view;

use std::path::{Path, PathBuf};

use loomfox_core::Company;
use loomfox_core::approval::CommandAnswer;
use loomfox_host::actions::{self, Caller, Env};

pub use view::*;

/// The longest text a phone may send in one post, reply or DM, in bytes.
pub const MAX_TEXT: usize = 8 * 1024;

/// The most posts or DM turns one read returns.
pub const MAX_READ: usize = 200;

/// The v1 phone surface over the Loomfox folder at `root`, with `env` for the session host.
pub struct Service<E: Env> {
    root: PathBuf,
    env: E,
}

impl<E: Env> Service<E> {
    pub fn new(root: impl Into<PathBuf>, env: E) -> Self {
        Self { root: root.into(), env }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The company `key` names (`{account}/{id}`), looked up among those that exist.
    fn company(&self, key: &str) -> Result<Company, String> {
        loomfox_core::needs::company_by_key(&self.root, key).ok_or_else(|| "That company isn't on this Mac.".to_string())
    }

    /// Every company, in the rail's order.
    pub fn companies(&self) -> Vec<CompanyView> {
        let Ok(loomfox) = loomfox_core::Loomfox::open(&self.root) else { return Vec::new() };
        loomfox
            .globes()
            .into_iter()
            .flat_map(|globe| {
                let account = globe.account.clone();
                globe.companies().into_iter().map(move |company| CompanyView { key: format!("{account}/{}", company.id), name: company.name })
            })
            .collect()
    }

    /// What waits on you in every company, oldest first within each.
    pub fn needs(&self) -> Vec<NeedView> {
        let now = loomfox_core::time::now_secs();
        loomfox_core::needs::all(&self.root, now).into_iter().flat_map(|waiting| view::needs_of(&self.root, &waiting, now)).collect()
    }

    /// Allow once on command request `n`: only for the call whose hash (`hash`) the phone was
    /// shown in [`Self::needs`].
    pub fn allow_command(&self, company: &str, n: u32, hash: &str) -> Result<Answered, String> {
        let company = self.company(company)?;
        let done = actions::answer_command(&company.path, n, CommandAnswer::Once, hash, Caller::Phone)?;
        Ok(Answered { n: done.n, status: view::status_word(done.status).into() })
    }

    /// Decline on command request `n`: the bot is told no.
    pub fn decline_command(&self, company: &str, n: u32) -> Result<Answered, String> {
        let company = self.company(company)?;
        let done = actions::answer_command(&company.path, n, CommandAnswer::Deny, "", Caller::Phone)?;
        Ok(Answered { n: done.n, status: view::status_word(done.status).into() })
    }

    /// Not now on folder-access request `n`.
    pub fn folder_not_now(&self, company: &str, n: u32) -> Result<Answered, String> {
        let company = self.company(company)?;
        let done = actions::folder_not_now(&company.path, n)?;
        Ok(Answered { n: done.n, status: view::status_word(done.status).into() })
    }

    /// Your reply to message `mail` (one sent to you).
    pub fn reply(&self, company: &str, mail: &str, text: &str) -> Result<Sent, String> {
        let text = checked_text(text)?;
        let company = self.company(company)?;
        let reached = actions::reply(&self.env, &company, mail, text, Caller::Phone)?;
        Ok(Sent { line: view::reached_line(&reached) })
    }

    /// The company's channels (not archived): who answers an untagged post in each is worked
    /// out here, never on the phone.
    pub fn channels(&self, company: &str) -> Result<Vec<ChannelView>, String> {
        let company = self.company(company)?;
        Ok(loomfox_core::channel::open(&company.path).into_iter().map(|channel| view::channel_view(&company, channel)).collect())
    }

    /// The company's archived channels, most recently archived first.
    pub fn archived(&self, company: &str) -> Result<Vec<ChannelView>, String> {
        let company = self.company(company)?;
        Ok(loomfox_core::channel::archived(&company.path).into_iter().map(|channel| view::channel_view(&company, channel)).collect())
    }

    /// The last `limit` posts of channel `name` (at most [`MAX_READ`]), oldest first. An
    /// archived channel reads too.
    pub fn posts(&self, company: &str, name: &str, limit: usize) -> Result<Vec<PostView>, String> {
        let company = self.company(company)?;
        let channel = self.channel(&company, name)?;
        let posts = loomfox_core::channel::posts(&channel);
        let skip = posts.len().saturating_sub(limit.clamp(1, MAX_READ));
        Ok(posts.into_iter().skip(skip).map(|post| view::post_in(&company, &channel, post)).collect())
    }

    fn channel(&self, company: &Company, name: &str) -> Result<loomfox_core::channel::Channel, String> {
        loomfox_core::channel::get(&company.path, name).filter(|channel| channel.name == name).ok_or_else(|| format!("There is no channel #{name}."))
    }

    /// Your post in channel `name` (in the thread under `thread`, if any): who it calls is
    /// decided as on the Mac, and they are woken.
    pub fn post(&self, company: &str, name: &str, text: &str, thread: Option<&str>) -> Result<Posted, String> {
        let text = checked_text(text)?;
        let company = self.company(company)?;
        let (written, woke) = actions::post(&self.env, &company, name, text, thread)?;
        let mut called = written.wake.clone();
        called.extend(written.busy.iter().map(|(bot, _)| bot.clone()));
        let names = view::names(&company, &called);
        let post = PostView { called: names.clone(), ..view::post_view(written.post) };
        Ok(Posted { post, called: names, started: woke.started.len(), failed: [written.failed, woke.failed].concat() })
    }

    /// The bots you can DM in the company, each with its newest DM turn and whether it works now.
    pub fn bots(&self, company: &str) -> Result<Vec<BotView>, String> {
        let company = self.company(company)?;
        let live: Vec<loomfox_core::dispatch::Run> = loomfox_core::dispatch::list(&company).into_iter().filter(|run| run.ended.is_none()).collect();
        Ok(company
            .foxes()
            .into_iter()
            .filter(|fox| !fox.pending)
            .map(|fox| {
                let turns = loomfox_core::workflow_chat::turns(&company.path, &fox.id);
                let arrivals: Vec<u64> = turns.iter().filter(|turn| !turn.yours()).filter_map(|turn| loomfox_core::time::parse_rfc3339(&turn.ts)).collect();
                let working = live.iter().find(|run| run.worker.as_deref() == Some(fox.id.as_str())).map(|run| run.task.clone().unwrap_or_default());
                BotView {
                    agent: view::agent_name(&fox.agent),
                    last: turns.last().cloned().map(|turn| view::turn_view(&company, turn)),
                    working,
                    arrivals: arrivals[arrivals.len().saturating_sub(100)..].to_vec(),
                    id: fox.id,
                    name: fox.name,
                    role: fox.role.unwrap_or_default(),
                    paused: fox.paused_reason.is_some(),
                }
            })
            .collect())
    }

    /// Bot `fox`'s portrait, if it has one.
    pub fn portrait(&self, company: &str, fox: &str) -> Result<Option<Portrait>, String> {
        let company = self.company(company)?;
        let bot = company.foxes().into_iter().find(|each| each.id == fox).ok_or("That bot isn't in the company.")?;
        let Some(path) = bot.portrait else { return Ok(None) };
        let ext = path.extension().map(|ext| ext.to_string_lossy().to_lowercase()).unwrap_or_default();
        if !["png", "jpg", "jpeg", "webp"].contains(&ext.as_str()) {
            return Ok(None);
        }
        // A plain file (never through a link) small enough for one reply.
        let small = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file() && meta.len() <= MAX_PORTRAIT as u64);
        let Some(bytes) = small.then(|| std::fs::read(&path).ok()).flatten() else { return Ok(None) };
        use base64::Engine as _;
        Ok(Some(Portrait { ext, data: base64::engine::general_purpose::STANDARD.encode(bytes) }))
    }

    /// The last `limit` turns of your DM with bot `fox` (at most [`MAX_READ`]), oldest first.
    pub fn dm(&self, company: &str, fox: &str, limit: usize) -> Result<Vec<TurnView>, String> {
        let company = self.company(company)?;
        let bot = company.foxes().into_iter().find(|each| each.id == fox).ok_or("That bot isn't in the company.")?;
        let turns = loomfox_core::workflow_chat::turns(&company.path, &bot.id);
        let skip = turns.len().saturating_sub(limit.clamp(1, MAX_READ));
        let (_, ledger) = propose::ledger(&company, &bot.id);
        Ok(turns
            .into_iter()
            .skip(skip)
            .map(|turn| {
                let proposal = (!turn.yours()).then(|| propose::proposal(&company, &turn, &ledger)).flatten();
                TurnView { proposal, ..view::turn_view(&company, turn) }
            })
            .collect())
    }

    /// Makes the tasks bot `fox`'s DM answer `turn` proposed, if they are still what the phone
    /// showed (`shown`). Nothing starts.
    pub fn make_tasks(&self, company: &str, fox: &str, turn: &str, shown: &[loomfox_link::view::ShownTask]) -> Result<(), String> {
        let company = self.company(company)?;
        propose::make(&company, fox, turn, shown)
    }

    /// Moves task `id` from `from` to `to` (todo, doing, review, done), as the Mac's status
    /// picker does: only from the status the phone showed. Discarding, and approving a task that
    /// merges, stay on the Mac. `shown` is the page as the phone drew it: refused unless the
    /// task still has that title, body, bot and project. The task as it is now.
    pub fn set_task_status(&self, key: &str, id: &str, from: &str, to: &str, shown: &loomfox_link::view::ShownTask) -> Result<TaskView, String> {
        let company = self.company(key)?;
        let (project, task) = view::find_task(&company, id).ok_or_else(|| format!("There is no task {id}."))?;
        let now = loomfox_link::view::ShownTask { title: task.title, brief: task.body, assignee: task.fox.unwrap_or_default(), project: project.name };
        if now != *shown {
            return Err(format!("{id} changed since you saw it. Look again before you move it."));
        }
        let parse = |word: &str| loomfox_core::task::TaskStatus::parse(word).map_err(|_| format!("“{word}” isn't a status."));
        let moved = actions::move_task(&company, id, parse(from)?, parse(to)?, actions::Caller::Phone)?;
        let short = moved.id.clone().unwrap_or(moved.key.clone());
        self.task(key, &short).map(|detail| detail.task)
    }

    /// Starts To do task `id` on bot `fox`, while it still says what the phone showed, as Start
    /// on the Mac's task page does (paused, over budget, folder trust, then moved to Doing).
    /// `project` is the project the page showed: refused unless the task is still in it.
    pub fn start_work(&self, company: &str, id: &str, fox: &str, title: &str, body: &str, project: &str) -> Result<(), String> {
        let company = self.company(company)?;
        match view::find_task(&company, id) {
            Some((now, _)) if now.name == project => {},
            Some(_) => return Err(format!("{id} changed since you saw it. Look again before you start it.")),
            None => return Err(format!("There is no task {id}.")),
        }
        let bot = company.foxes().into_iter().find(|each| each.id == fox).ok_or("That bot isn't in the company.")?;
        // Words that don't show as themselves could hide what the bot is told: not from a phone.
        if loomfox_link::visible::hides_anything(title) || loomfox_link::visible::hides_anything(body) {
            return Err(format!("{id} has characters that don't show as themselves. Look at it on your computer and start it there."));
        }
        actions::start_task(&self.env, &company, id, &bot.id, title, body).map(|_| ())
    }

    /// Starts task `id`, made from a proposal in bot `fox`'s DM, the way Start on the Mac's card
    /// does: checked, then through the guarded start, and kept in the same ledger. `shown` is the
    /// phone's row: refused unless the card shows the same title, brief, bot and project.
    pub fn start_task(&self, company: &str, fox: &str, id: &str, shown: &loomfox_link::view::ShownTask) -> Result<(), String> {
        let company = self.company(company)?;
        let (dir, ledger) = propose::ledger(&company, fox);
        let dir = dir.ok_or("Loomfox has no state folder here.")?;
        let (made, project, task) = propose::check(&company, &dir, &ledger, fox, id, shown)?;
        let shown = ledger.shown(&made);
        let approved = loomfox_core::chat_actions::snapshot(&shown.0, &shown.1);
        // You asked for it: you are who started it; the task's origin stays the bot.
        let work = loomfox_core::decided::Work { project, task, assignee: made.assignee.clone(), by: Some(loomfox_core::fox::GOD.to_string()), channel: None, approved: Some(shown) };
        let globe = loomfox_core::worker::globe_of(&company.path).unwrap_or_default();
        let claude_json = self.env.claude_json().unwrap_or_default();
        let started = loomfox_host::decided::start_task(|| self.env.host(), &claude_json, &company, &work, |worker| loomfox_host::summon::agent_for(&globe, &company, worker));
        loomfox_core::chat_actions::record_start(&dir, id, Some(&approved), &started)?;
        started.map(|_| ())
    }

    /// Your DM `text` to bot `fox`: kept in the conversation and the bot started to answer.
    pub fn dm_send(&self, company: &str, fox: &str, text: &str) -> Result<Sent, String> {
        let text = checked_text(text)?;
        let company = self.company(company)?;
        let bot = company.foxes().into_iter().find(|each| each.id == fox).ok_or("That bot isn't in the company.")?;
        let started = match actions::dm_kept(&self.env, &company, &bot.id, text)? {
            Ok(started) => started,
            // Kept, but the bot couldn't be started: it's still sent, and the phone says why.
            Err(why) => return Ok(Sent { line: format!("Sent, but the bot didn't start: {why}") }),
        };
        let line = match started {
            loomfox_host::summon::DmStart::Run(n) if loomfox_core::mail::waiting_count(&company.path, &loomfox_core::mail::Mailbox::Dispatch(n)) > 0 => {
                "Sent. The bot reads it when its turn ends, or after you answer what it asks.".to_string()
            },
            loomfox_host::summon::DmStart::Run(_) => "Sent. The bot is answering.".to_string(),
            loomfox_host::summon::DmStart::Held => "Sent. The bot waits for folder access, which you give on your Mac.".to_string(),
        };
        Ok(Sent { line })
    }

    /// The company's tasks on its board (not archived or discarded), by project. Read only.
    pub fn tasks(&self, company: &str) -> Result<Vec<TaskView>, String> {
        let company = self.company(company)?;
        let foxes = company.foxes();
        let ids: Vec<String> = foxes.iter().map(|fox| fox.id.clone()).collect();
        let name = |id: &str| foxes.iter().find(|fox| fox.id == id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string());
        let live: Vec<loomfox_core::dispatch::Run> = loomfox_core::dispatch::list(&company).into_iter().filter(|run| run.ended.is_none()).collect();
        let waiting = self.waiting_tasks(&company);
        let mut out = Vec::new();
        for project in company.projects().into_iter().filter(|project| !project.removed) {
            for task in loomfox_core::task::list(&project, &ids, &name) {
                if task.archived || task.status == loomfox_core::task::TaskStatus::Discarded {
                    continue;
                }
                out.push(self.task_line(&company, &project, task, &name, &live, &waiting));
            }
        }
        Ok(out)
    }

    fn task_line(
        &self,
        company: &Company,
        project: &loomfox_core::Project,
        task: loomfox_core::task::Task,
        name: &dyn Fn(&str) -> String,
        live: &[loomfox_core::dispatch::Run],
        waiting: &[String],
    ) -> TaskView {
        let mut out = view::task_view(project, task, name);
        out.working = live.iter().any(|run| run.task.as_deref() == Some(out.id.as_str()));
        out.waiting_on_you = waiting.contains(&out.id);
        out.line = view::task_steps(company, &out.id, 1).into_iter().next().map(|step| step.text).unwrap_or_default();
        out
    }

    /// The tasks something waits on you for, in the company: approvals and mail about them.
    fn waiting_tasks(&self, company: &Company) -> Vec<String> {
        let now = loomfox_core::time::now_secs();
        let Some(waiting) = loomfox_core::needs::all(&self.root, now).into_iter().find(|waiting| waiting.company == company.path) else { return Vec::new() };
        let mut ids: Vec<String> = waiting.approvals.iter().filter_map(|item| item.access.as_ref().and_then(|ask| ask.task.clone()).or_else(|| item.task.clone())).collect();
        ids.extend(waiting.mail.iter().filter_map(|mail| mail.task.clone().or_else(|| loomfox_core::unread::task_of_in(company, mail))));
        ids
    }

    /// Task `id` in full: who made it, its bots, its latest steps and its channel.
    pub fn task(&self, company: &str, id: &str) -> Result<TaskDetail, String> {
        let company = self.company(company)?;
        let (project, task) = view::find_task(&company, id).ok_or_else(|| format!("There is no task {id}."))?;
        let foxes = company.foxes();
        let name = |id: &str| foxes.iter().find(|fox| fox.id == id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string());
        let live: Vec<loomfox_core::dispatch::Run> = loomfox_core::dispatch::list(&company).into_iter().filter(|run| run.ended.is_none()).collect();
        // The task file says who made it, and bots can write it: a bot it names is shown,
        // never "You".
        let made_by = match task.by.as_deref() {
            None | Some("") | Some(loomfox_core::fox::GOD) => String::new(),
            Some(bot) => name(bot),
        };
        let short = task.id.clone().unwrap_or(task.key.clone());
        let mut bots: Vec<TaskBot> = Vec::new();
        for (bot, part) in task.fox.iter().map(|bot| (bot, "does the task")).chain(task.reviewer.iter().map(|bot| (bot, "reviews it"))) {
            if bot == loomfox_core::fox::GOD || bots.iter().any(|each| &each.id == bot) {
                continue;
            }
            let agent = foxes.iter().find(|fox| &fox.id == bot).map(|fox| view::agent_name(&fox.agent)).unwrap_or_default();
            let working = live.iter().any(|run| run.worker.as_deref() == Some(bot.as_str()) && run.task.as_deref() == Some(short.as_str()));
            bots.push(TaskBot { id: bot.clone(), name: name(bot), agent, part: part.into(), working });
        }
        let channel = loomfox_core::channel::for_task(&company.path, &short).map(|channel| view::channel_view(&company, channel));
        let channel_name = loomfox_core::channel::name_for_task(&short, &task.title);
        let steps = view::task_steps(&company, &short, 6);
        let waiting = self.waiting_tasks(&company);
        let task = self.task_line(&company, &project, task, &name, &live, &waiting);
        Ok(TaskDetail { task, made_by, bots, steps, channel, channel_name })
    }

    /// Makes a channel for task `id` named `name`, its members the task's bots: posts with no
    /// @-mention go to them.
    pub fn make_channel(&self, company: &str, id: &str, name: &str) -> Result<ChannelView, String> {
        let company = self.company(company)?;
        let (project, task) = view::find_task(&company, id).ok_or_else(|| format!("There is no task {id}."))?;
        if name.len() > 80 {
            return Err("That name is too long.".into());
        }
        let bots = loomfox_core::channel::task_bots(&task, &[]);
        let channel = loomfox_core::channel::create_for_task(&company.path, &task, &project.id, Some(name).filter(|name| !name.trim().is_empty()), &bots)?;
        Ok(view::channel_view(&company, channel))
    }

    /// Archives channel `name`: off the list, read only, kept.
    pub fn archive_channel(&self, company: &str, name: &str) -> Result<ChannelView, String> {
        let company = self.company(company)?;
        let channel = loomfox_core::channel::archive(&self.channel(&company, name)?)?;
        Ok(view::channel_view(&company, channel))
    }

    /// Keeps channel `name` when its task is done: it isn't offered for archiving again.
    pub fn keep_channel(&self, company: &str, name: &str) -> Result<ChannelView, String> {
        let company = self.company(company)?;
        let channel = loomfox_core::channel::keep(&self.channel(&company, name)?)?;
        Ok(view::channel_view(&company, channel))
    }

    /// Deletes archived channel `name` and its posts for good. Only an archived one.
    pub fn delete_channel(&self, company: &str, name: &str) -> Result<(), String> {
        let company = self.company(company)?;
        let channel = self.channel(&company, name)?;
        loomfox_core::channel::delete(&company, &channel, self.env.claude_json().as_deref())
    }
}

/// The largest portrait sent, in bytes: base64 makes it a third bigger, under a reply's cap.
pub const MAX_PORTRAIT: usize = 2 * 1024 * 1024;

/// `text` trimmed, if it is something to send and not too long.
fn checked_text(text: &str) -> Result<&str, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Write something first.".into());
    }
    if text.len() > MAX_TEXT {
        return Err("That is too long to send from a phone.".into());
    }
    Ok(text)
}

/// What waits on you in the folder at `root`, read again every `every` until `stop` says so:
/// `changed` gets the whole list each time it differs from the last. What `loomfox bridge`
/// runs while the phone isn't connected.
pub fn watch(root: &Path, every: std::time::Duration, mut stop: impl FnMut() -> bool, mut changed: impl FnMut(&[NeedView])) {
    let service = Service::new(root, NoEnv);
    let mut last: Option<Vec<NeedView>> = None;
    while !stop() {
        let now = service.needs();
        if last.as_ref() != Some(&now) {
            changed(&now);
            last = Some(now);
        }
        // In short steps, so a stop is seen soon.
        let until = std::time::Instant::now() + every;
        while !stop() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(100).min(every));
        }
    }
}

/// An [`Env`] that starts nothing: for reading only.
pub struct NoEnv;

impl Env for NoEnv {
    fn host(&self) -> Result<std::sync::Arc<loomfox_host::client::Host>, String> {
        Err("Nothing starts from here.".into())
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

#[cfg(test)]
mod testenv {
    #[test]
    fn tests_never_use_your_home_folder() {
        loomfox_testenv::assert_isolated();
    }
}
