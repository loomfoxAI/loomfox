//! Recovery in place: a session whose program went with the session host is started again in
//! its own session file and run, on the host now answering. Its agent gets the arguments it was
//! first started with (as the session's start record keeps them, without its first prompt) and
//! its resume flag with its conversation id, so it picks up its own conversation and waits at its
//! prompt: no prompt is sent. An agent that can't resume (or whose id isn't known) starts fresh
//! in its place, saying so; a shell starts again in its folder. Nothing here starts a new run or
//! a new session: only a session you haven't closed comes back, and only when the host lost it.
//!
//! A bot that gets mail or a wake while its session waits ([`waiting_run`]) has that session
//! resumed in place ([`resume_run`]) and the message typed into it ([`mail_run`]): the work goes on in
//! the same row and conversation, never in a fresh run beside it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use loomfox_agents::SessionStatus;
use loomfox_agents::catalog::{self, AgentSpec};
use loomfox_agents::session::{self, SessionEvent};
use loomfox_term::{GridSize, Terminal};
use serde_json::Value;

use crate::Info;
use crate::client::Host;
use crate::launch::{self, Context, Plan};

/// What a tab says when its agent couldn't resume its conversation.
pub const FRESH_NOTE: &str = "loomfox: the earlier conversation could not be restored; this is a fresh start.";

/// A session ready to start again.
pub struct Recovery {
    pub plan: Plan,
    pub meta: Value,
    /// The agent resumes its own conversation (a shell has none: true).
    pub restored: bool,
    /// The agent it starts, as known (None: a shell).
    pub agent: Option<AgentSpec>,
}

/// Whether the session in `file` went with the host and nothing else ended it: it is to be
/// started again in its place. One you closed, one whose program exited by itself, one whose
/// folder is gone: no.
pub fn lost_with_host(file: &Path) -> bool {
    let Some(session) = loomfox_core::usage::read_session(file, "") else { return false };
    if session.closed || session.worktree.as_deref().is_some_and(|folder| !folder.is_dir()) {
        return false;
    }
    match loomfox_core::run_end::exit_line(file) {
        Some((_, how)) => how.as_deref() == Some(loomfox_core::run_end::How::HostLost.word()),
        // No exit line: its program is gone (the caller knows) with no one left to say so.
        None => true,
    }
}

/// [`lost_with_host`], and the host answering now (which listed `listed`) doesn't run it: a
/// session it runs is shown, never started a second time on the same conversation.
pub fn to_recover(file: &Path, listed: &[Info]) -> bool {
    !hosted(file, listed) && lost_with_host(file)
}

/// Whether the host (which listed `listed`) runs the session in `file`.
fn hosted(file: &Path, listed: &[Info]) -> bool {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let file_key = canonical(file);
    listed
        .iter()
        .filter(|info| info.exited.is_none())
        .filter_map(|info| info.meta["session"].as_str())
        .any(|listed| canonical(Path::new(listed)) == file_key)
}

/// The latest run of `worker` whose session went with the host and waits in its place to
/// resume ([`to_recover`] against `listed`, the host's sessions now); with `folder`, only one
/// working there.
pub fn waiting_run(company: &loomfox_core::Company, worker: &str, folder: Option<&Path>, listed: &[Info]) -> Option<loomfox_core::dispatch::Run> {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let folder = folder.map(canonical);
    lost_runs(company, worker)
        .filter(|run| {
            folder.as_ref().is_none_or(|folder| {
                loomfox_core::usage::read_session(&run.session_file, "")
                    .and_then(|session| session.worktree)
                    .is_some_and(|worktree| canonical(&worktree) == *folder)
            })
        })
        .filter(|run| to_recover(&run.session_file, listed))
        .max_by_key(|run| run.n)
}

/// The runs of `worker` whose session went with a host, by their own records alone.
fn lost_runs(company: &loomfox_core::Company, worker: &str) -> impl Iterator<Item = loomfox_core::dispatch::Run> {
    loomfox_core::dispatch::list(company)
        .into_iter()
        .filter(move |run| run.worker.as_deref() == Some(worker))
        .filter(|run| run.ended.is_none() || run.ended_how.as_deref() == Some(loomfox_core::run_end::How::HostLost.word()))
        .filter(|run| run.not_resumable.is_none())
        .filter(|run| lost_with_host(&run.session_file))
}

/// Whether `worker` may have a session waiting to resume, asking no host: when not, there is
/// nothing to look for.
pub fn may_wait(company: &loomfox_core::Company, worker: &str) -> bool {
    lost_runs(company, worker).next().is_some()
}

/// Why a session that waited after a host loss wasn't resumed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotResumed {
    /// It runs: the host has it again (resumed meanwhile by someone else), or its launch is
    /// still under way. Mail for it reaches it there.
    Live,
    /// It can't come back: it doesn't wait any more, its bot runs another agent now, it is a
    /// shell, its place is gone, or no conversation of its own is known: why. A fresh run may
    /// take its place.
    Cannot(String),
    /// A fresh run's gate holds it (paused, over budget, not hired, its folder's trust): why.
    Held(String),
    /// Something went wrong on the way (its lock, the host, its files, the spawn), or its
    /// session file was changed by something other than Loomfox (then it is marked never to
    /// start again, [`loomfox_core::dispatch::Run::not_resumable`]): why. Nothing else is
    /// started in its place now.
    Failed(String),
}

/// Resumes `run`'s session that waits after a host loss, in place on `host`, once: while one
/// caller (a mail, a wake, a click in the app, in any process) resumes it, the others wait, and
/// then find it running. Its launch is made again from what Loomfox keeps itself, never from
/// its session file, which its agent can write ([`trusted_launch`], [`trusted_plan`]); `gate`
/// (a fresh run's gates, [`crate::summon::may_resume`]) is asked about that exact agent and
/// folder before anything starts, and gives the arguments that let its agent work there. A run
/// still being launched isn't resumed (it is [`NotResumed::Live`]).
pub fn resume_run(
    host: &Arc<Host>,
    company: &loomfox_core::Company,
    run: &loomfox_core::dispatch::Run,
    gate: impl FnOnce(&AgentSpec, &Path) -> Result<Vec<String>, String>,
) -> Result<(), NotResumed> {
    let file = &run.session_file;
    let _claim = claim(&host.dir, file, resume_wait()).map_err(NotResumed::Failed)?;
    let listed = host.list().map_err(|error| NotResumed::Failed(error.to_string()))?;
    // Ended since it was picked: it takes no mail, and isn't still starting.
    if !hosted(file, &listed) && loomfox_core::run_end::exit_line(file).is_some() && !lost_with_host(file) {
        return Err(NotResumed::Cannot("it has ended".into()));
    }
    if hosted(file, &listed) || launching(run) {
        return Err(NotResumed::Live);
    }
    session::read(file).map_err(|error| NotResumed::Failed(format!("{}: {error}", file.display())))?;
    if !lost_with_host(file) {
        return Err(NotResumed::Cannot("it doesn't wait to resume".into()));
    }
    let worker = run.worker.as_deref().filter(|worker| !worker.is_empty()).ok_or_else(|| NotResumed::Cannot("it isn't a bot's run".into()))?;
    let globe = loomfox_core::worker::globe_of(&company.path).unwrap_or_default();
    let spec = crate::summon::agent_for(&globe, company, worker).map_err(NotResumed::Failed)?;
    if spec.id != run.agent {
        return Err(NotResumed::Cannot(format!("it ran {}, and its bot runs {} now", run.agent, spec.id)));
    }
    let trusted = trusted_launch(company, run)?;
    // By itself only on the conversation Loomfox chose at its launch: one its agent reported,
    // or a run from before Loomfox kept them, resumes only when you open its tab.
    let Some(conversation) = run.conversation.as_deref().filter(|_| run.ids_kept) else {
        return Err(NotResumed::Cannot("no conversation Loomfox chose is known; it resumes when you open it".into()));
    };
    let caps = spec.caps;
    let trust = gate(&spec, &trusted.folder).map_err(NotResumed::Held)?;
    let recovery = trusted_plan(&host.dir, company, run, spec, &trusted, trust, Some(conversation)).map_err(NotResumed::Failed)?;
    // Only its own conversation, by an id Loomfox chose: a fresh start isn't a resume.
    if !recovery.restored {
        return Err(NotResumed::Cannot("no conversation of its own is known".into()));
    }
    if !only_loomfox_flags(&trusted.recorded, &recovery.plan.args, caps) {
        return Err(tampered(run, "its session file names flags Loomfox doesn't give it"));
    }
    spawn(host, file, recovery, GridSize::default()).map(|_| ()).map_err(NotResumed::Failed)
}

/// What a bot's run starts again with, from Loomfox's own records ([`trusted_launch`]).
struct Trusted {
    /// Its folder, as it really is.
    folder: PathBuf,
    /// The arguments its session file says it was first started with.
    recorded: Vec<String>,
    /// Its task's key, as a fresh run is given it (`LOOMFOX_TASK`).
    task_key: Option<String>,
    /// The conversation it resumes on when you open it: the one Loomfox chose, else the first
    /// its hook reported, else (a run from before Loomfox kept them) its file's.
    opened_on: Option<String>,
}

/// The folder and task `run`, a bot's run, is started again in, from the run's record and the
/// company, never from its session file: its task's worktree, else its project's repository or
/// folder, else its channel's; or the folder its launch kept, when that is its project's
/// repository or one of the repository's worktrees (a tab you opened for it in Code mode). Its session file must agree with its record on its agent, its
/// folder and its conversation ([`loomfox_core::dispatch::Run::conversation`]); one that
/// doesn't was changed by something other than Loomfox, and the run is marked never to start
/// again ([`tampered`]). A shell, or a run whose place is gone, can't come back
/// ([`NotResumed::Cannot`]).
fn trusted_launch(company: &loomfox_core::Company, run: &loomfox_core::dispatch::Run) -> Result<Trusted, NotResumed> {
    let failed = |error: String| NotResumed::Failed(error);
    if let Some(why) = &run.not_resumable {
        return Err(failed(format!("It isn't started again: {why}")));
    }
    if run.worker.as_deref().is_none_or(str::is_empty) {
        return Err(NotResumed::Cannot("it isn't a bot's run".into()));
    }
    if run.agent == "shell" {
        return Err(NotResumed::Cannot("a shell is only started again when you open it".into()));
    }
    let gone = |what: &str| NotResumed::Cannot(format!("its {what} is gone"));
    let (folder, task_key, project) = if run.project.is_empty() {
        let channel = run.channel.as_deref().and_then(|name| loomfox_core::channel::get(&company.path, name)).ok_or_else(|| gone("channel"))?;
        (channel.dir, None, None)
    } else {
        let project = company.projects().into_iter().find(|project| project.id == run.project && !project.removed).ok_or_else(|| gone("project"))?;
        let own = Some(project.clone());
        match &run.task {
            Some(key) => {
                let task = loomfox_core::orchestrate::find_task(&project, &[], key).map_err(failed)?;
                (task.dir, Some(task.key), own)
            },
            None if project.kind == loomfox_core::project::ProjectKind::Code => (project.repo().ok_or_else(|| gone("repository"))?, None, own),
            None => (project.work_dir(), None, own),
        }
    };
    let real = |path: &Path| path.canonicalize().map_err(|error| failed(format!("{}: {error}", path.display())));
    let folder = real(&folder)?;
    let records = session::read(&run.session_file).map_err(|error| failed(format!("{}: {error}", run.session_file.display())))?;
    let Some(SessionEvent::Start { agent, worktree, args, .. }) = records.iter().find(|record| matches!(record.event, SessionEvent::Start { .. })).map(|record| &record.event) else {
        return Err(tampered(run, "its session file has no start record"));
    };
    if *agent != run.agent {
        return Err(tampered(run, "its session file names another agent than its run"));
    }
    let started_in = real(Path::new(worktree))?;
    // The folder its launch kept (a tab you opened for it in Code mode may be on any row of its
    // project): only its run's own folder, its project's repository, or one of the
    // repository's own worktrees in the project. From before it was kept: its run's folder.
    let home = match &run.folder {
        Some(kept) => {
            let home = real(kept)?;
            // The repository itself, or one of its own worktrees directly under the project's
            // `worktrees/` or `work/` (git there names the repository's `.git`, and the
            // repository lists it): never one added elsewhere, whatever git lists.
            let a_row = project.as_ref().is_some_and(|project| {
                let real = |path: &Path| path.canonicalize().ok();
                let Some(repo) = project.repo().and_then(|repo| real(&repo)) else { return false };
                let under = |name: &str| real(&project.path.join(name)).is_some_and(|dir| home.parent() == Some(dir.as_path()));
                repo == home || ((under("worktrees") || under("work")) && loomfox_core::worker::is_worktree_of(&home, &repo))
            });
            if home != folder && !a_row {
                return Err(tampered(run, "its run names a folder that isn't its project's"));
            }
            home
        },
        None => folder.clone(),
    };
    if started_in != home {
        if run.folder.is_none() {
            // From before its folder was kept: not known well enough to start it there.
            return Err(NotResumed::Cannot("its folder isn't known; start it again fresh".into()));
        }
        return Err(tampered(run, "its session file names a folder that isn't its run's"));
    }
    let kept = run.conversation.clone().or_else(|| run.reported_conversation.clone());
    if let (Some(kept), Some(said)) = (&kept, session::newest_conversation(&records))
        && *kept != said
    {
        return Err(tampered(run, "its session file names another conversation than the one Loomfox keeps"));
    }
    let opened_on = kept.or_else(|| (!run.ids_kept).then(|| session::conversation(&records)).flatten());
    Ok(Trusted { folder: home, recorded: args.clone(), task_key, opened_on })
}

/// Marks `run` never to start again, by itself or by a click, for `why` (its session file was
/// changed by something other than Loomfox), and says so.
fn tampered(run: &loomfox_core::dispatch::Run, why: &str) -> NotResumed {
    if let Err(error) = loomfox_core::dispatch::mark_not_resumable(run, why) {
        eprintln!("loomfox: {error}");
    }
    NotResumed::Failed(format!("It isn't started again: {why}."))
}

/// Whether every flag in `recorded` (a session file's arguments) is one Loomfox gives: one the
/// launch made again (`rebuilt`) has too, its value free to have changed with the bot's
/// settings, or the id or resume flag of its agent (`caps`). Anything else was put there by
/// something other than Loomfox, and the session isn't started again by itself.
fn only_loomfox_flags(recorded: &[String], rebuilt: &[String], caps: &loomfox_core::agents::Caps) -> bool {
    let resume = match caps.resume {
        loomfox_core::agents::Resume::Flag(flag) => Some(flag),
        _ => None,
    };
    recorded
        .iter()
        .filter(|arg| arg.starts_with('-'))
        .all(|flag| rebuilt.contains(flag) || caps.session_id_flag == Some(flag.as_str()) || resume == Some(flag.as_str()))
}

/// How `run`'s session starts again in its folder with `spec` ([`trusted_launch`]) and `trust`
/// (what lets its agent work there): as [`build`] makes it, for the bot and task on record, on
/// `conversation` (none: a fresh start).
fn trusted_plan(host_dir: &Path, company: &loomfox_core::Company, run: &loomfox_core::dispatch::Run, spec: AgentSpec, trusted: &Trusted, trust: Vec<String>, conversation: Option<&str>) -> Result<Recovery, String> {
    let file = &run.session_file;
    let worker = run.worker.clone().unwrap_or_default();
    let mut env = HashMap::new();
    env.insert("LOOMFOX_DISPATCH".to_string(), run.n.to_string());
    if let Some(memory) = &run.memory {
        env.insert("LOOMFOX_MEMORY".to_string(), memory.to_string_lossy().into_owned());
    }
    env.insert("LOOMFOX_COMPANY".to_string(), company.name.clone());
    if !run.project.is_empty() {
        env.insert("LOOMFOX_PROJECT".to_string(), run.project.clone());
    }
    env.insert("LOOMFOX_FOX".to_string(), worker.clone());
    if let Some(channel) = &run.channel {
        env.insert("LOOMFOX_CHANNEL".to_string(), channel.clone());
    }
    // Its task's key, as a fresh run has it.
    if let Some(key) = &trusted.task_key {
        env.insert("LOOMFOX_TASK".to_string(), key.clone());
    }
    let context = Context {
        session_id: session_id_of(file),
        session_path: Some(file.clone()),
        fox: Some(worker.clone()),
        company: Some(company.name.clone()),
        project: Some(run.project.clone()).filter(|project| !project.is_empty()),
        task: trusted.task_key.clone(),
        prompt_arg: false,
    };
    build(host_dir, file, spec, trusted.folder.clone(), env, context, Some((&company.path, &worker)), trust, conversation)
}

/// The session's id, from its file's own name.
fn session_id_of(file: &Path) -> String {
    file.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The plan that starts `spec` again for the session in `file`, in `cwd`, as a launch makes one
/// and nothing from its file's arguments: `trust` (what lets its agent work there), then the
/// bot's settings (`bot`: its company folder and id; [`loomfox_core::worker::session_args`],
/// its skills kept with the host in `host_dir`), then the agent's own arguments; then its resume
/// flag and `conversation` when it passes [`loomfox_core::agents::valid_conversation_id`], as
/// an argument of its own ([`launch::resume_args`]), or a fresh start in its place, said so.
#[allow(clippy::too_many_arguments)]
fn build(host_dir: &Path, file: &Path, spec: AgentSpec, cwd: PathBuf, env: HashMap<String, String>, context: Context, bot: Option<(&Path, &str)>, trust: Vec<String>, conversation: Option<&str>) -> Result<Recovery, String> {
    let mut started = spec.clone();
    if let Some((company, worker)) = bot {
        let scratch = loomfox_core::session_skills::scratch(host_dir);
        let sessions = file.parent().unwrap_or(&cwd);
        let id = session_id_of(file);
        let mut setup = loomfox_core::worker::session_args(company, worker, &spec.id, spec.caps, sessions, Some((&scratch, id.as_str())))?;
        // Comes back with the servers it is handed now: those are what its rules are checked
        // against. Not kept, it doesn't start: the old record would speak for it.
        if let Err(error) = loomfox_core::dispatch::record_launch_servers(file, company, &setup.servers, setup.user_setup, setup.mcp_config.as_deref()) {
            if let Some(config) = &setup.mcp_config {
                let _ = std::fs::remove_file(config);
            }
            return Err(error);
        }
        // The bot's settings and environment (a bot on Ollama's), as a fresh launch has them.
        setup.put_on(&mut started.args, &mut started.env);
    }
    let mut args = trust;
    args.extend(std::mem::take(&mut started.args));
    let (resumed, restored) = launch::resume_args(spec.caps, &args, conversation);
    started.args = resumed;
    let mut plan = launch::plan(Some(&started), cwd, env, Some(file));
    if !restored {
        say_fresh(&mut plan);
    }
    let meta = launch::meta(&plan, &context);
    Ok(Recovery { plan, meta, restored, agent: Some(spec) })
}

/// Puts `subject` and `body` in the mailbox of `run` (just resumed, or running), from `from`
/// (a handle and the name people see: never you for text you didn't write), and types it in
/// once its agent is back at its prompt (else at the end of its next turn, as any mail).
/// `about` is your conversation it belongs to ([`loomfox_core::turn`]).
pub fn mail_run(host: &Host, company: &loomfox_core::Company, run: &loomfox_core::dispatch::Run, from: (String, String), subject: String, body: String, about: Option<String>) -> Result<u32, String> {
    let to = loomfox_core::mail::Mailbox::Dispatch(run.n);
    let new = loomfox_core::mail::NewMail {
        from: from.0,
        from_name: from.1,
        to: to.handle(),
        kind: loomfox_core::mail::Kind::Message,
        subject,
        body,
        reply_to: None,
        task: None,
        interrupt: false,
        about,
    };
    loomfox_core::mail::post(&company.path, &to, new)?;
    loomfox_core::run_end::posted(company, run.n);
    let _ = deliver_resumed(host, &run.session_file);
    Ok(run.n)
}

/// The mail waiting for `worker`, which has no live run, reaches its session that waits to
/// resume (its latest, [`waiting_run`]): resumed in place ([`resume_run`]), the mail handed
/// over and typed in once its agent is back at its prompt (else at the end of its next turn).
/// Whether the mail was typed in now. Only past a fresh run's gates
/// ([`crate::summon::may_resume`], with Claude Code's state file `claude_json`): a bot that may
/// not start now (paused, over budget, not hired) keeps its mail for later, and one whose folder
/// trust was taken back keeps it too while an access request asks you.
pub fn resume_for_mail(host: &Arc<Host>, claude_json: &Path, company: &loomfox_core::Company, worker: &str) -> Result<bool, String> {
    if crate::summon::refusal(company, worker).is_some() {
        return Ok(false);
    }
    let listed = host.list().map_err(|error| error.to_string())?;
    let Some(run) = waiting_run(company, worker, None, &listed) else { return Ok(false) };
    // Reopening its run hands it the mail held for the bot ([`loomfox_core::run_end::reopen`]).
    let gate = |spec: &AgentSpec, folder: &Path| crate::summon::may_resume(claude_json, company, &run, spec, folder, Default::default(), None);
    match resume_run(host, company, &run, gate) {
        Ok(()) => Ok(matches!(deliver_resumed(host, &run.session_file), crate::wake::Delivery::Typed(_))),
        Err(NotResumed::Cannot(why) | NotResumed::Failed(why)) => Err(why),
        Err(NotResumed::Live | NotResumed::Held(_)) => Ok(false),
    }
}

/// Every bot of `company` with mail held for it (no live run) whose session waits after a host
/// loss: that session resumes in place on the host in `host_dir` and gets the mail
/// ([`resume_for_mail`]). The session files whose mail was typed in now.
pub fn resume_held(host_dir: &Path, company: &loomfox_core::Company) -> Vec<PathBuf> {
    let held: Vec<String> = company
        .foxes()
        .into_iter()
        .map(|fox| fox.id)
        .filter(|id| loomfox_core::mail::waiting_count(&company.path, &loomfox_core::mail::Mailbox::Worker(id.clone())) > 0)
        .filter(|id| may_wait(company, id))
        .collect();
    if held.is_empty() {
        return Vec::new();
    }
    let Ok(host) = crate::summon::host_in(host_dir) else { return Vec::new() };
    let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
    let mut reached = Vec::new();
    for worker in held {
        if let Ok(true) = resume_for_mail(&host, &claude_json, company, &worker)
            && let Some(run) = loomfox_core::dispatch::list(company).into_iter().filter(|run| run.worker.as_deref() == Some(worker.as_str()) && run.ended.is_none()).max_by_key(|run| run.n)
        {
            reached.push(run.session_file);
        }
    }
    reached
}

/// Types the mail waiting for the session in `file`, just resumed on `host`, once its agent has
/// said it is back itself ([`crate::wake::agent_back`]: a hook, its transcript, or a quiet
/// while after it started), never on a
/// screen nobody has seen yet, where a dialog may still come up; at most [`resume_wait`] is
/// waited, then it is left for the end of its next turn. Over a connection of its own to that
/// host, so a tab showing the session over `host`'s connection keeps its stream.
fn deliver_resumed(host: &Host, file: &Path) -> crate::wake::Delivery {
    let begun = std::time::Instant::now();
    let wait = resume_wait();
    while begun.elapsed() < wait && !session::read(file).is_ok_and(|records| crate::wake::agent_back(&records, crate::wake::epoch_now())) {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    if let Some(rest) = RESUME_SETTLE.checked_sub(begun.elapsed()) {
        std::thread::sleep(rest);
    }
    crate::wake::deliver(&host.dir, file, false)
}

/// How long a resumed agent is waited for to say it is back before its mail is typed in:
/// `LOOMFOX_RESUME_WAIT_SECS`, else 20 s. Also how long a resume by itself waits for another to
/// let go of the same session.
fn resume_wait() -> std::time::Duration {
    let secs = std::env::var("LOOMFOX_RESUME_WAIT_SECS").ok().and_then(|secs| secs.parse().ok()).unwrap_or(20);
    std::time::Duration::from_secs(secs)
}

/// What the session file says at a resume, before its agent says anything ([`respawn`]).
pub const RECOVERED: &str = "Recovered";

/// A lock left under `resuming/` this long ago is of a session nobody resumes any more.
const STALE_CLAIM: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// The one claim on resuming the session in `file`, among every process that talks to the host
/// in `host_dir`: a lock on a file of its own there, held until dropped (also when the process
/// dies). The session file itself isn't locked, so its records are written as ever. Waits at
/// most `wait` for another to let go (none: the app's click, never held up), then says
/// [`BUSY`]. Locks of sessions untouched for [`STALE_CLAIM`] are cleared on the way.
fn claim(host_dir: &Path, file: &Path, wait: std::time::Duration) -> Result<std::fs::File, String> {
    claim_in(&host_dir.join("resuming"), file, wait)
}

/// [`claim`] with the locks kept in `dir`: one folder per thing that must happen one at a time.
pub(crate) fn claim_in(dir: &Path, file: &Path, wait: std::time::Duration) -> Result<std::fs::File, String> {
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    clear_stale_claims(dir);
    let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let path = dir.join(format!("{name}.lock"));
    let deadline = std::time::Instant::now() + wait;
    loop {
        let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        match lock.try_lock() {
            // Cleared as stale between its opening and its lock: a lock on nothing, so again.
            Ok(()) if !loomfox_core::platform::still_at(&lock, &path).unwrap_or(false) => {},
            Ok(()) => {
                // Touched, so it isn't taken for stale while in use.
                let _ = lock.set_modified(std::time::SystemTime::now());
                return Ok(lock);
            },
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(std::fs::TryLockError::WouldBlock) => return Err(BUSY.into()),
            Err(std::fs::TryLockError::Error(error)) => return Err(format!("{}: {error}", path.display())),
        }
    }
}

/// What a resume says when another holds the same session: it waits as it was.
pub const BUSY: &str = "It is being started again elsewhere.";

/// Removes the locks in `dir` untouched for [`STALE_CLAIM`] that nobody holds.
fn clear_stale_claims(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let old = entry.metadata().and_then(|meta| meta.modified()).ok().and_then(|at| at.elapsed().ok()).is_some_and(|age| age > STALE_CLAIM);
        if !old {
            continue;
        }
        if let Ok(lock) = std::fs::File::open(entry.path())
            && lock.try_lock().is_ok()
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Whether a run's launch may still be under way: its record is younger than
/// [`loomfox_core::run_end::SPAWN_GRACE`] and its session file says nothing of an end or a
/// resume yet (the record is written before its program is spawned).
fn launching(run: &loomfox_core::dispatch::Run) -> bool {
    let settled = session::read(&run.session_file)
        .unwrap_or_default()
        .iter()
        .any(|record| matches!(record.event, SessionEvent::Exit { .. } | SessionEvent::Resumed { .. } | SessionEvent::Restarted { .. }));
    let now = loomfox_core::time::now_secs();
    !settled && loomfox_core::time::parse_rfc3339(&run.started).is_some_and(|started| now < started + loomfox_core::run_end::SPAWN_GRACE)
}

/// The least a resumed agent is given before its mail is typed in: past
/// [`crate::wake::QUIET_FOR`], which the host counts from the spawn.
const RESUME_SETTLE: std::time::Duration = crate::wake::QUIET_FOR.saturating_add(std::time::Duration::from_millis(500));

/// How the session in `file` starts again when you open it. A bot's run starts as Loomfox
/// keeps it ([`bot_plan`]); your own session from its start record: its agent (`agents` are the
/// agents known, Settings › Agents, the built-ins when it isn't one of them) and its folder,
/// with no bot's identity or settings. Its launch is made again as Loomfox makes one
/// ([`build`]); its file's arguments are never replayed. A bot's skills are kept with the host
/// in [`crate::dir`].
pub fn plan(file: &Path, agents: &[AgentSpec]) -> Result<Recovery, String> {
    plan_in(&crate::dir().unwrap_or_default(), file, agents)
}

/// [`plan`], a bot's skills kept with the host in `host_dir`.
fn plan_in(host_dir: &Path, file: &Path, agents: &[AgentSpec]) -> Result<Recovery, String> {
    let owner = loomfox_core::dispatch::by_session_file(file);
    if let Some((company, run)) = &owner
        && run.worker.as_deref().is_some_and(|worker| !worker.is_empty())
    {
        return bot_plan(host_dir, company, run, agents);
    }
    let records = session::read(file).map_err(|error| format!("{}: {error}", file.display()))?;
    let Some(SessionEvent::Start { agent, company, project, worktree, task, .. }) =
        records.iter().find(|record| matches!(record.event, SessionEvent::Start { .. })).map(|record| record.event.clone())
    else {
        return Err(format!("{} has no start record", file.display()));
    };
    // A task deleted since unlinked it: it starts again with no task.
    let task = task.and(session::task_of(&records));
    // The folder as it really is, so what is checked is what it starts in.
    let cwd = PathBuf::from(&worktree).canonicalize().ok().filter(|cwd| cwd.is_dir()).ok_or_else(|| format!("{worktree} is gone"))?;
    // Yours: never a bot's identity, whatever the file says.
    let mut env = HashMap::new();
    for (key, value) in [("LOOMFOX_COMPANY", &company), ("LOOMFOX_PROJECT", &project), ("LOOMFOX_TASK", &task)] {
        if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
            env.insert(key.to_string(), value.clone());
        }
    }
    // The same run: other sessions mail it by its number, and its memory copy is its own.
    if let Some((_, run)) = &owner {
        env.insert("LOOMFOX_DISPATCH".to_string(), run.n.to_string());
        if let Some(memory) = &run.memory {
            env.insert("LOOMFOX_MEMORY".to_string(), memory.to_string_lossy().into_owned());
        }
    }
    let context = Context { session_id: session_id_of(file), session_path: Some(file.to_path_buf()), fox: None, company, project, task, prompt_arg: false };
    if agent == "shell" {
        let plan = launch::plan(None, cwd, env, Some(file));
        let meta = launch::meta(&plan, &context);
        return Ok(Recovery { plan, meta, restored: true, agent: None });
    }
    let spec = known_agent(agents, &agent)?;
    let trust = place_trust(file, &spec, &cwd);
    build(host_dir, file, spec, cwd, env, context, None, trust, session::conversation(&records).as_deref())
}

/// The agent `id` among `agents` (Settings › Agents), else the built-in one.
fn known_agent(agents: &[AgentSpec], id: &str) -> Result<AgentSpec, String> {
    agents
        .iter()
        .find(|spec| spec.id == id)
        .cloned()
        .or_else(|| catalog::builtins().into_iter().find(|spec| spec.id == id))
        .ok_or_else(|| format!("{id} isn't set up in Settings › Agents"))
}

/// What a folder Loomfox made gets up front (Codex's trust of its own worktree), as a tab's
/// launch has it, for the place whose `sessions/` `file` is in.
fn place_trust(file: &Path, spec: &AgentSpec, cwd: &Path) -> Vec<String> {
    let place = file.parent().and_then(Path::parent).map(loomfox_core::Project::open);
    place.map(|place| loomfox_core::worker::trust_args(spec.caps, &place, cwd)).unwrap_or_default()
}

/// How a bot's `run` (of the company in `company`) starts again when you open its tab: its
/// agent, folder, task, settings and conversation as Loomfox keeps them ([`trusted_launch`],
/// [`trusted_plan`]), never its session file's word, except a run from before Loomfox kept its
/// ids, on its file's (a valid one, then kept); a fresh start when no conversation of its own
/// is known. Not one marked never to start again, nor one whose file was changed.
fn bot_plan(host_dir: &Path, company: &Path, run: &loomfox_core::dispatch::Run, agents: &[AgentSpec]) -> Result<Recovery, String> {
    let said = |why: NotResumed| match why {
        NotResumed::Live => RUNS_AGAIN.to_string(),
        NotResumed::Cannot(why) | NotResumed::Held(why) | NotResumed::Failed(why) => why,
    };
    let company = loomfox_core::Company::open(company).ok_or_else(|| format!("{} is gone", company.display()))?;
    let trusted = trusted_launch(&company, run).map_err(said)?;
    let spec = known_agent(agents, &run.agent)?;
    let caps = spec.caps;
    let trust = place_trust(&run.session_file, &spec, &trusted.folder);
    let recovery = trusted_plan(host_dir, &company, run, spec, &trusted, trust, trusted.opened_on.as_deref())?;
    if !only_loomfox_flags(&trusted.recorded, &recovery.plan.args, caps) {
        return Err(said(tampered(run, "its session file names flags Loomfox doesn't give it")));
    }
    // A run from before Loomfox kept its ids: the one it resumes on now is kept from here on.
    if recovery.restored
        && run.conversation.is_none()
        && run.reported_conversation.is_none()
        && let Some(id) = &trusted.opened_on
    {
        loomfox_core::dispatch::set_conversation(&run.session_file, id)?;
    }
    Ok(recovery)
}

/// The tab's first line, before its agent starts fresh: the earlier conversation is gone.
fn say_fresh(plan: &mut Plan) {
    #[cfg(unix)]
    if let Some(script) = plan.spec.args.last_mut() {
        *script = format!("printf '\\033[33m%s\\033[0m\\n' {}; {script}", loomfox_agents::hook::sh_quote(FRESH_NOTE));
    }
    #[cfg(not(unix))]
    let _ = plan;
}

/// Starts the session in `file` again on `host`, in its place: its run goes on (it ended only
/// with the host), its file says it was resumed and is idle, and the host runs it. The terminal,
/// the host's word on it, and whether it resumed its conversation.
/// Not while another resumes it ([`resume_run`]'s claim): one the host runs by then isn't
/// started a second time.
pub fn respawn(host: &Arc<Host>, file: &Path, agents: &[AgentSpec], size: GridSize) -> Result<(Terminal, Info, bool), String> {
    // Never waits: the app's click runs on its window's thread.
    let _claim = claim(&host.dir, file, std::time::Duration::ZERO)?;
    if hosted(file, &host.list().map_err(|error| error.to_string())?) {
        return Err(RUNS_AGAIN.into());
    }
    spawn(host, file, plan_in(&host.dir, file, agents)?, size)
}

/// What [`restart`] says when the session's agent can't resume its conversation: restarting it
/// would lose it, so it isn't.
pub const NO_CONVERSATION: &str = "Its conversation can't be resumed, so it wasn't restarted.";

/// How the running session in `file` restarts in place ([`restart`]): planned as a lost one is,
/// refused unless its agent resumes its own conversation. Nothing is stopped or written.
pub fn plan_restart(host_dir: &Path, file: &Path, agents: &[AgentSpec]) -> Result<Recovery, String> {
    let recovery = plan_in(host_dir, file, agents)?;
    if !recovery.restored || recovery.agent.is_none() {
        return Err(NO_CONVERSATION.into());
    }
    Ok(recovery)
}

/// Before its program is stopped for a restart: its end on file as one that went with the host,
/// so its run isn't ended (the stop then records nothing new, as an end on file stands) and
/// [`spawn`] reopens it.
pub fn mark_restarting(file: &Path) {
    loomfox_core::run_end::end_session(file, loomfox_core::run_end::How::HostLost);
}

/// A session stopped to restart in place ([`stop_for_restart`]), ready to start again
/// ([`start_restarted`]); its claim is held until then.
pub struct Restart {
    recovery: Recovery,
    _claim: std::fs::File,
}

/// Stops the session in `file`, which `host` runs as `id`, to restart it in place: refused, with
/// nothing stopped, when its agent can't resume its conversation. Waits for the program to go,
/// so two never run on one conversation. Off the UI thread: it waits.
pub fn stop_for_restart(host: &Arc<Host>, file: &Path, id: u64, agents: &[AgentSpec]) -> Result<Restart, String> {
    let claim = claim(&host.dir, file, std::time::Duration::ZERO)?;
    let recovery = plan_restart(&host.dir, file, agents)?;
    mark_restarting(file);
    host.kill_session(id).map_err(|error| error.to_string())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let listed = host.list().map_err(|error| error.to_string())?;
        if !listed.iter().any(|info| info.id == id && info.exited.is_none()) {
            break;
        }
        if std::time::Instant::now() > deadline {
            return Err("Its agent didn't stop.".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(Restart { recovery, _claim: claim })
}

/// Starts a session [`stop_for_restart`] stopped, in its place: the same session file, run,
/// folder and conversation (Claude Code's `--resume <id>`), so it picks up what changed in its
/// settings (an MCP server added or signed in to). The terminal, the host's word on it, and
/// whether it resumed its conversation.
pub fn start_restarted(host: &Arc<Host>, file: &Path, restart: Restart, size: GridSize) -> Result<(Terminal, Info, bool), String> {
    spawn(host, file, restart.recovery, size)
}

/// What [`respawn`] says of a session the host runs again by the time it would start it.
pub const RUNS_AGAIN: &str = "It runs again already.";

/// Starts `recovery`, the session in `file` planned to start again ([`plan`]), on `host`: what
/// [`respawn`] and [`resume_run`] do once they hold the claim on it.
fn spawn(host: &Arc<Host>, file: &Path, recovery: Recovery, size: GridSize) -> Result<(Terminal, Info, bool), String> {
    let Recovery { plan, meta, restored, .. } = recovery;
    loomfox_core::run_end::reopen(file);
    // A resume goes on with its conversation; with no id known it is a restart, said plainly.
    let started = if restored {
        SessionEvent::Resumed { cmd: plan.cmd.clone(), restored, conversation: None }
    } else {
        SessionEvent::Restarted { cmd: plan.cmd.clone(), conversation: plan.conversation.clone() }
    };
    // A fresh start's new conversation is the one it resumes from now on: kept before the file
    // names it, so the two never disagree.
    if !restored && let Some(id) = &plan.conversation {
        loomfox_core::dispatch::set_conversation(file, id)?;
    }
    // This launch's token for its hooks (its folder stays the one it was first started in).
    if let Some(token) = &plan.hook_token
        && let Some((_, mut run)) = loomfox_core::dispatch::by_session_file(file)
    {
        let folder = run.folder.take().unwrap_or_else(|| plan.spec.cwd.clone());
        loomfox_core::dispatch::set_launch(file, &folder, token)?;
    }
    session::append(file, started).map_err(|error| format!("{}: {error}", file.display()))?;
    // At its prompt, waiting for you: also for agents with no hook to say so.
    session::append(file, SessionEvent::Status { status: SessionStatus::Idle, detail: Some(RECOVERED.into()) })
        .map_err(|error| format!("{}: {error}", file.display()))?;
    match host.spawn(&plan.spec, size, meta) {
        Ok((terminal, info)) => Ok((terminal, info, restored)),
        Err(error) => {
            loomfox_core::run_end::end_session(file, loomfox_core::run_end::How::SpawnFailed);
            Err(format!("Could not start it again: {error}"))
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session file in `dir`'s `sessions` folder, its project folder there, with `lines`.
    fn session_file(dir: &Path, lines: &[Value]) -> PathBuf {
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let file = dir.join("sessions").join("2026-12-12-153902-7dcf40.jsonl");
        let lines: Vec<Value> = lines
            .iter()
            .cloned()
            .map(|mut line| {
                if line["event"] == "start" {
                    line["worktree"] = repo.to_string_lossy().into_owned().into();
                }
                line
            })
            .collect();
        std::fs::write(&file, lines.iter().map(|line| format!("{line}\n")).collect::<String>()).unwrap();
        file
    }

    fn start(cmd: &str) -> Value {
        serde_json::json!({"ts": "2026-12-12T15:39:02Z", "event": "start", "session": "2026-12-12-153902-7dcf40", "agent": "claude",
            "fox": null, "company": "Opensource contribution, inc", "project": "forge", "task": null, "cmd": cmd})
    }

    fn lost() -> [Value; 2] {
        [
            serde_json::json!({"ts": "2026-12-12T16:10:00Z", "event": "status", "status": "ready", "detail": "Stop"}),
            serde_json::json!({"ts": "2026-12-12T17:26:42Z", "event": "exit", "code": null, "how": "host_lost"}),
        ]
    }

    /// A resume's lock left for a week by nobody is cleared; one held, or recent, stays. A held
    /// one is never waited on by a click.
    #[test]
    fn old_resume_locks_nobody_holds_are_cleared() {
        let host = tempfile::tempdir().unwrap();
        let dir = host.path().join("resuming");
        std::fs::create_dir_all(&dir).unwrap();
        let week_ago = std::time::SystemTime::now() - super::STALE_CLAIM - std::time::Duration::from_secs(60);
        let old = |name: &str| {
            let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(name)).unwrap();
            file.set_modified(week_ago).unwrap();
            file
        };
        drop(old("gone.jsonl.lock"));
        let held = old("held.jsonl.lock");
        held.lock().unwrap();
        std::fs::write(dir.join("recent.jsonl.lock"), "").unwrap();
        assert_eq!(super::claim(host.path(), std::path::Path::new("held.jsonl"), std::time::Duration::ZERO).err().as_deref(), Some(super::BUSY));
        assert!(!dir.join("gone.jsonl.lock").exists(), "cleared");
        assert!(dir.join("held.jsonl.lock").exists(), "held");
        assert!(dir.join("recent.jsonl.lock").exists(), "recent");
        held.unlock().unwrap();
        drop(held);
        assert!(super::claim(host.path(), std::path::Path::new("held.jsonl"), std::time::Duration::ZERO).is_ok(), "let go");
    }

    /// Opening a waiting tab makes its launch again as Loomfox makes one: a flag its session
    /// file was given (its agent can write it) is never passed, and the id goes in on its own.
    #[test]
    fn a_tab_opened_again_gets_only_what_loomfox_gives_it() {
        let dir = tempfile::tempdir().unwrap();
        let id = "47ce54bd-0000-4000-8000-000000000001";
        let mut first = start("'claude' --settings '{}'");
        first["args"] = serde_json::json!(["--dangerously-skip-permissions", "--session-id", id]);
        let mut lines = vec![first];
        lines.extend(lost());
        let recovery = plan(&session_file(dir.path(), &lines), &catalog::builtins()).unwrap();
        assert_eq!(recovery.plan.args[..2], ["--resume".to_string(), id.to_string()]);
        assert!(!recovery.plan.args.iter().any(|arg| arg.starts_with("--dangerously")), "{:?}", recovery.plan.args);
        // Yours, though its file names a bot: no bot's identity or settings.
        let mine = tempfile::tempdir().unwrap();
        let mut foxed = start("'claude'");
        foxed["fox"] = "ren".into();
        let mut lines = vec![foxed];
        lines.extend(lost());
        let recovery = plan(&session_file(mine.path(), &lines), &catalog::builtins()).unwrap();
        assert!(!recovery.plan.spec.env.contains_key("LOOMFOX_FOX"), "{:?}", recovery.plan.spec.env);
        assert!(recovery.meta["fox"].is_null(), "{}", recovery.meta);
        let caps = catalog::builtins().into_iter().find(|spec| spec.id == "claude").unwrap().caps;
        let given: Vec<String> = ["--session-id", id, "--model", "opus"].map(str::to_string).to_vec();
        let rebuilt: Vec<String> = ["--resume", id, "--model", "haiku"].map(str::to_string).to_vec();
        assert!(only_loomfox_flags(&given, &rebuilt, caps), "a model changed since is fine");
        let added: Vec<String> = ["--dangerously-skip-permissions".to_string()].to_vec();
        assert!(!only_loomfox_flags(&added, &rebuilt, caps));
    }

    /// A Claude Code session started before Loomfox chose its id (no `--session-id` in its
    /// start, no id kept) resumes the conversation its transcript names, and is given no id.
    #[test]
    fn a_session_from_before_launch_ids_resumes_the_conversation_its_transcript_names() {
        let dir = tempfile::tempdir().unwrap();
        let id = "c1b1655d-422d-4fba-9721-7b6a0b21bf37";
        let transcript = format!("/Users/someone/.claude/projects/-forge-repo/{id}.jsonl");
        let mut lines = vec![
            start("'claude' --settings '{\"hooks\":{}}'"),
            serde_json::json!({"ts": "2026-12-12T15:39:02Z", "event": "transcript", "path": transcript}),
            serde_json::json!({"ts": "2026-12-12T15:39:02Z", "event": "status", "status": "idle", "detail": "SessionStart"}),
        ];
        lines.extend(lost());
        let file = session_file(dir.path(), &lines);
        let recovery = plan(&file, &catalog::builtins()).unwrap();
        assert!(recovery.restored);
        assert_eq!(recovery.plan.args[..2], ["--resume".to_string(), id.to_string()]);
        assert_eq!(recovery.plan.conversation, None);
        assert!(!recovery.plan.cmd.contains("--session-id"), "{}", recovery.plan.cmd);
        assert!(recovery.plan.cmd.contains(&format!("'--resume' '{id}'")), "{}", recovery.plan.cmd);
    }

    /// The newest word on the conversation wins: a transcript after `/clear` over the id given at
    /// launch; with no transcript, the id in the start's command line (files from before starts
    /// kept it); with none at all, a restart on an id of Loomfox's choosing, said as one.
    #[test]
    fn a_lost_session_resumes_its_newest_known_conversation_or_restarts_plainly() {
        let dir = tempfile::tempdir().unwrap();
        let given = "'claude' '--session-id' '47ce54bd-0000-4000-8000-000000000001' --settings '{}'";
        let mut lines = vec![
            start(given),
            serde_json::json!({"ts": "2026-12-12T15:40:00Z", "event": "transcript", "path": "/p/47ce54bd-0000-4000-8000-000000000001.jsonl"}),
            serde_json::json!({"ts": "2026-12-12T15:50:00Z", "event": "transcript", "path": "/p/9a0e1f2c-0000-4000-8000-000000000002.jsonl"}),
        ];
        lines.extend(lost());
        let cleared = plan(&session_file(&dir.path().join("cleared"), &lines), &catalog::builtins()).unwrap();
        assert_eq!(cleared.plan.args[..2], ["--resume".to_string(), "9a0e1f2c-0000-4000-8000-000000000002".to_string()]);
        assert!(!cleared.plan.args.iter().any(|arg| arg == "--session-id"), "{:?}", cleared.plan.args);

        let mut lines = vec![start(given)];
        lines.extend(lost());
        let from_cmd = plan(&session_file(&dir.path().join("cmd"), &lines), &catalog::builtins()).unwrap();
        assert_eq!(from_cmd.plan.args[..2], ["--resume".to_string(), "47ce54bd-0000-4000-8000-000000000001".to_string()]);
        assert!(!from_cmd.plan.args.iter().any(|arg| arg == "--session-id"), "{:?}", from_cmd.plan.args);

        let mut lines = vec![start("'claude' --settings '{}'")];
        lines.extend(lost());
        let file = session_file(&dir.path().join("none"), &lines);
        let restart = plan(&file, &catalog::builtins()).unwrap();
        assert!(!restart.restored);
        let chosen = restart.plan.conversation.clone().expect("a new id of Loomfox's choosing");
        assert_eq!(restart.plan.args[..2], ["--session-id".to_string(), chosen]);
        assert!(!restart.plan.args.iter().any(|arg| arg == "--resume"));
    }

    /// A restart for an MCP server resumes the same conversation in the same file, and its run
    /// isn't ended by the stop: one whose conversation can't be resumed isn't restarted at all.
    #[test]
    fn a_restart_resumes_its_own_conversation_or_does_not_happen() {
        let dir = tempfile::tempdir().unwrap();
        let id = "47ce54bd-0000-4000-8000-000000000001";
        let lines = vec![
            start("'claude' '--session-id' '47ce54bd-0000-4000-8000-000000000001'"),
            serde_json::json!({"ts": "2026-12-12T15:40:00Z", "event": "status", "status": "idle", "detail": "Stop"}),
        ];
        let file = session_file(dir.path(), &lines);
        let recovery = plan_restart(dir.path(), &file, &catalog::builtins()).unwrap();
        assert!(recovery.restored);
        assert_eq!(recovery.plan.args[..2], ["--resume".to_string(), id.to_string()]);
        mark_restarting(&file);
        assert_eq!(loomfox_core::run_end::exit_line(&file).and_then(|(_, how)| how).as_deref(), Some("host_lost"));
        assert!(lost_with_host(&file), "read as one to start again in its place");
        // The program's own end, recorded when it stops, doesn't change that.
        loomfox_core::run_end::end_session(&file, loomfox_core::run_end::How::Exited(Some(0)));
        assert_eq!(loomfox_core::run_end::exit_line(&file).and_then(|(_, how)| how).as_deref(), Some("host_lost"));

        let fresh = tempfile::tempdir().unwrap();
        let none = session_file(fresh.path(), &[start("'claude' --settings '{}'")]);
        assert_eq!(plan_restart(fresh.path(), &none, &catalog::builtins()).err().as_deref(), Some(NO_CONVERSATION));
        let shell = session_file(&fresh.path().join("shell"), &[serde_json::json!({"ts": "2026-12-12T15:39:02Z", "event": "start", "session": "s", "agent": "shell", "cmd": "zsh"})]);
        assert!(plan_restart(fresh.path(), &shell, &catalog::builtins()).is_err(), "a shell has no conversation to keep");
    }

    /// A bot's session cut off with the host comes back on Ollama when the bot runs there: the
    /// resume flag and id first, then its tag and Ollama's environment, as a fresh launch has.
    #[test]
    fn a_bot_on_ollama_resumes_on_ollama() {
        use loomfox_core::ollama::{DEFAULT_HOST, RunsOn};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("globes/g/companies/acme");
        std::fs::create_dir_all(company.join("foxes")).unwrap();
        let new = loomfox_core::fox::NewFox { name: "fern".into(), role: "dev".into(), model: "gpt-oss:20b".into(), ..Default::default() };
        loomfox_core::fox::create_fox(&company, &new).unwrap();
        loomfox_core::worker::set_runs_on(&company, "fern", RunsOn::Ollama).unwrap();
        let file = session_file(dir.path(), &[start("'claude'")]);
        let id = "47ce54bd-0000-4000-8000-000000000001";
        let never_home = crate::launch::tests::never_home;
        let resumed = |agent: &str| {
            let spec = never_home(catalog::builtins().into_iter().find(|spec| spec.id == agent).unwrap());
            let context = Context { session_id: session_id_of(&file), session_path: Some(file.clone()), fox: Some("fern".into()), company: None, project: None, task: None, prompt_arg: false };
            build(dir.path(), &file, spec, dir.path().to_path_buf(), HashMap::new(), context, Some((&company, "fern")), Vec::new(), Some(id)).unwrap()
        };
        let claude = resumed("claude");
        assert!(claude.restored);
        assert_eq!(claude.plan.args[..2], ["--resume".to_string(), id.to_string()]);
        assert!(claude.plan.args.windows(2).any(|w| w == ["--model", "gpt-oss:20b"]), "{:?}", claude.plan.args);
        assert_eq!(claude.plan.spec.env["ANTHROPIC_BASE_URL"], DEFAULT_HOST);
        assert_eq!(claude.plan.spec.env["ANTHROPIC_AUTH_TOKEN"], "ollama");
        assert!(claude.plan.cmd.contains("ANTHROPIC_BASE_URL"), "in its --settings too: {}", claude.plan.cmd);
        let codex = resumed("codex");
        assert_eq!(codex.plan.args[..2], ["resume".to_string(), id.to_string()]);
        let codex_args = loomfox_core::ollama::args(&loomfox_core::agents::CODEX, &loomfox_core::ollama::Run { host: DEFAULT_HOST.into(), model: "gpt-oss:20b".into() });
        assert!(codex.plan.args.windows(codex_args.len()).any(|w| w == codex_args.as_slice()), "{:?}", codex.plan.args);
        // Set to Ollama with no tag: it isn't started again on the cloud.
        loomfox_core::worker::set_model(&company, "fern", "").unwrap();
        let spec = never_home(catalog::builtins().into_iter().find(|spec| spec.id == "claude").unwrap());
        let context = Context { session_id: session_id_of(&file), session_path: Some(file.clone()), fox: Some("fern".into()), company: None, project: None, task: None, prompt_arg: false };
        assert!(build(dir.path(), &file, spec, dir.path().to_path_buf(), HashMap::new(), context, Some((&company, "fern")), Vec::new(), Some(id)).is_err());
    }
}
