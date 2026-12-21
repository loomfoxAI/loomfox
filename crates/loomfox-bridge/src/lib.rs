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

    /// The company's channels.
    pub fn channels(&self, company: &str) -> Result<Vec<ChannelView>, String> {
        let company = self.company(company)?;
        Ok(loomfox_core::channel::open(&company.path).into_iter().map(|channel| ChannelView { name: channel.name, purpose: channel.purpose }).collect())
    }

    /// The last `limit` posts of channel `name` (at most [`MAX_READ`]), oldest first.
    pub fn posts(&self, company: &str, name: &str, limit: usize) -> Result<Vec<PostView>, String> {
        let company = self.company(company)?;
        let channel = loomfox_core::channel::get(&company.path, name).filter(|channel| channel.name == name).ok_or_else(|| format!("There is no channel #{name}."))?;
        let posts = loomfox_core::channel::posts(&channel);
        let skip = posts.len().saturating_sub(limit.clamp(1, MAX_READ));
        Ok(posts.into_iter().skip(skip).map(view::post_view).collect())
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
        Ok(Posted { post: view::post_view(written.post), called: names, started: woke.started.len(), failed: [written.failed, woke.failed].concat() })
    }

    /// The bots you can DM in the company.
    pub fn bots(&self, company: &str) -> Result<Vec<BotView>, String> {
        let company = self.company(company)?;
        Ok(company.foxes().into_iter().filter(|fox| !fox.pending).map(|fox| BotView { id: fox.id, name: fox.name, role: fox.role.unwrap_or_default(), paused: fox.paused_reason.is_some() }).collect())
    }

    /// The last `limit` turns of your DM with bot `fox` (at most [`MAX_READ`]), oldest first.
    pub fn dm(&self, company: &str, fox: &str, limit: usize) -> Result<Vec<TurnView>, String> {
        let company = self.company(company)?;
        let bot = company.foxes().into_iter().find(|each| each.id == fox).ok_or("That bot isn't in the company.")?;
        let turns = loomfox_core::workflow_chat::turns(&company.path, &bot.id);
        let skip = turns.len().saturating_sub(limit.clamp(1, MAX_READ));
        Ok(turns.into_iter().skip(skip).map(|turn| view::turn_view(&company, turn)).collect())
    }

    /// Your DM `text` to bot `fox`: kept in the conversation and the bot started to answer.
    pub fn dm_send(&self, company: &str, fox: &str, text: &str) -> Result<Sent, String> {
        let text = checked_text(text)?;
        let company = self.company(company)?;
        let line = match actions::dm(&self.env, &company, fox, text)? {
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
        let mut out = Vec::new();
        for project in company.projects().into_iter().filter(|project| !project.removed) {
            for task in loomfox_core::task::list(&project, &ids, &name) {
                if task.archived || task.status == loomfox_core::task::TaskStatus::Discarded {
                    continue;
                }
                out.push(view::task_view(&project, task, &name));
            }
        }
        Ok(out)
    }
}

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
