//! Recovery in place: a session whose program went with the session host is started again in
//! its own session file and run, on the host now answering. Its agent gets the arguments it was
//! first started with (as the session's start record keeps them, without its first prompt) and
//! its resume flag with its conversation id, so it picks up its own conversation and waits at its
//! prompt: no prompt is sent. An agent that can't resume (or whose id isn't known) starts fresh
//! in its place, saying so; a shell starts again in its folder. Nothing here starts a new run or
//! a new session: only a session you haven't closed comes back, and only when the host lost it.
//!
//! A bot that gets mail or a wake while its session waits ([`waiting_run`]) has that session
//! resumed in place and the message typed into it ([`resume_with_mail`]): the work goes on in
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
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let file_key = canonical(file);
    let running = listed
        .iter()
        .filter(|info| info.exited.is_none())
        .filter_map(|info| info.meta["session"].as_str())
        .any(|listed| canonical(Path::new(listed)) == file_key);
    !running && lost_with_host(file)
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
        .filter(|run| lost_with_host(&run.session_file))
}

/// Whether `worker` may have a session waiting to resume, asking no host: when not, there is
/// nothing to look for.
pub fn may_wait(company: &loomfox_core::Company, worker: &str) -> bool {
    lost_runs(company, worker).next().is_some()
}

/// Resumes `run`'s waiting session in place on `host` (its agent on its own conversation) and
/// sends it `subject` and `body` as mail from you, typed in once it is back at its prompt (else
/// at the end of its next turn, as any mail). The run's number, or why it couldn't start.
pub fn resume_with_mail(
    host: &Arc<Host>,
    company: &loomfox_core::Company,
    run: &loomfox_core::dispatch::Run,
    agents: &[AgentSpec],
    subject: String,
    body: String,
) -> Result<u32, String> {
    respawn(host, &run.session_file, agents, GridSize::default())?;
    let live: Vec<PathBuf> = vec![run.session_file.clone()];
    let message = loomfox_core::orchestrate::Message {
        to: &format!("dispatch:{}", run.n),
        kind: loomfox_core::mail::Kind::Message,
        subject,
        body,
        reply_to: None,
        task: None,
        interrupt: false,
    };
    loomfox_core::orchestrate::send(company, &loomfox_core::orchestrate::Sender::You, message, &live)?;
    let _ = deliver_resumed(host, &run.session_file);
    Ok(run.n)
}

/// The mail waiting for `worker`, which has no live run, reaches its session that waits to
/// resume (its latest, [`waiting_run`]): resumed in place, the mail handed over and typed in
/// once it is back at its prompt (else at the end of its next turn). Whether the mail was typed
/// in now. Only past a fresh run's gates ([`crate::summon::may_resume`], with Claude Code's
/// state file `claude_json`): a bot that may not start now (paused, over budget, not hired)
/// keeps its mail for later, and one whose folder trust was taken back keeps it too while an
/// access request asks you.
pub fn resume_for_mail(host: &Arc<Host>, claude_json: &Path, company: &loomfox_core::Company, worker: &str, agents: &[AgentSpec]) -> Result<bool, String> {
    if crate::summon::refusal(company, worker).is_some() {
        return Ok(false);
    }
    let listed = host.list().map_err(|error| error.to_string())?;
    let Some(run) = waiting_run(company, worker, None, &listed) else { return Ok(false) };
    if crate::summon::may_resume(claude_json, company, &run, agents, Default::default(), None).is_err() {
        return Ok(false);
    }
    // Reopening its run hands it the mail held for the bot ([`loomfox_core::run_end::reopen`]).
    respawn(host, &run.session_file, agents, GridSize::default())?;
    Ok(matches!(deliver_resumed(host, &run.session_file), crate::wake::Delivery::Typed(_)))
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
    let globe = loomfox_core::worker::globe_of(&company.path).unwrap_or_default();
    let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
    let mut reached = Vec::new();
    for worker in held {
        let resumed = crate::summon::agent_for(&globe, company, &worker)
            .and_then(|spec| resume_for_mail(&host, &claude_json, company, &worker, std::slice::from_ref(&spec)));
        if let Ok(true) = resumed
            && let Some(run) = loomfox_core::dispatch::list(company).into_iter().filter(|run| run.worker.as_deref() == Some(worker.as_str()) && run.ended.is_none()).max_by_key(|run| run.n)
        {
            reached.push(run.session_file);
        }
    }
    reached
}

/// Types the mail waiting for the session in `file`, just resumed on `host`, once its agent has
/// drawn its conversation and is back at its prompt; over a connection of its own to that host,
/// so a tab showing the session over `host`'s connection keeps its stream.
fn deliver_resumed(host: &Host, file: &Path) -> crate::wake::Delivery {
    std::thread::sleep(RESUME_SETTLE);
    crate::wake::deliver(&host.dir, file, false)
}

/// How long a resumed agent is given to come back to its prompt before its mail is typed in:
/// past [`crate::wake::QUIET_FOR`], which the host counts from the spawn.
const RESUME_SETTLE: std::time::Duration = crate::wake::QUIET_FOR.saturating_add(std::time::Duration::from_millis(500));

/// How the session in `file` starts again, from its start record: `agents` are the agents
/// known (Settings › Agents), the built-ins when it isn't one of them.
pub fn plan(file: &Path, agents: &[AgentSpec]) -> Result<Recovery, String> {
    let records = session::read(file).map_err(|error| format!("{}: {error}", file.display()))?;
    let Some(SessionEvent::Start { agent, fox, company, project, worktree, task, args, session: id, .. }) =
        records.iter().find(|record| matches!(record.event, SessionEvent::Start { .. })).map(|record| record.event.clone())
    else {
        return Err(format!("{} has no start record", file.display()));
    };
    let cwd = PathBuf::from(&worktree);
    if !cwd.is_dir() {
        return Err(format!("{worktree} is gone"));
    }
    let mut env = HashMap::new();
    for (key, value) in [("LOOMFOX_COMPANY", &company), ("LOOMFOX_PROJECT", &project), ("LOOMFOX_FOX", &fox), ("LOOMFOX_TASK", &task)] {
        if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
            env.insert(key.to_string(), value.clone());
        }
    }
    // The same run: other sessions mail it by its number, and its memory copy is its own.
    if let Some((_, run)) = loomfox_core::dispatch::by_session_file(file) {
        env.insert("LOOMFOX_DISPATCH".to_string(), run.n.to_string());
        if let Some(memory) = &run.memory {
            env.insert("LOOMFOX_MEMORY".to_string(), memory.to_string_lossy().into_owned());
        }
    }
    let company_dir = loomfox_core::dispatch::by_session_file(file).map(|(company, _)| company);
    let skills_of = fox.clone().filter(|fox| !fox.is_empty()).zip(company_dir).map(|(fox, company)| (fox, company, id.clone()));
    let context = Context {
        session_id: id,
        session_path: Some(file.to_path_buf()),
        fox: fox.filter(|fox| !fox.is_empty()),
        company,
        project,
        task,
        prompt_arg: false,
    };
    if agent == "shell" {
        let plan = launch::plan(None, cwd, env, Some(file));
        let meta = launch::meta(&plan, &context);
        return Ok(Recovery { plan, meta, restored: true });
    }
    let mut spec = agents
        .iter()
        .find(|spec| spec.id == agent)
        .cloned()
        .or_else(|| catalog::builtins().into_iter().find(|spec| spec.id == agent))
        .ok_or_else(|| format!("{agent} isn't set up in Settings › Agents"))?;
    let (mut resumed, restored) = launch::resume_args(spec.caps, &args, session::conversation(&records).as_deref());
    plugin_again(&mut resumed, skills_of);
    spec.args = resumed;
    let mut plan = launch::plan(Some(&spec), cwd, env, Some(file));
    if !restored {
        say_fresh(&mut plan);
    }
    let meta = launch::meta(&plan, &context);
    Ok(Recovery { plan, meta, restored })
}

/// The worker's skills plugin (`--plugin-dir`) the host removed when the session ended, made
/// again in the same place; left out when it can't be.
fn plugin_again(args: &mut Vec<String>, skills_of: Option<(String, PathBuf, String)>) {
    let Some(ix) = args.iter().position(|arg| arg == "--plugin-dir") else { return };
    if args.get(ix + 1).is_some_and(|dir| Path::new(dir).is_dir()) {
        return;
    }
    let made = skills_of.zip(crate::dir()).and_then(|((fox, company, session), host)| {
        let skills = loomfox_core::session_skills::of_worker(&company, &fox);
        loomfox_core::session_skills::plugin(&loomfox_core::session_skills::scratch(&host), &fox, &session, &skills).ok().flatten()
    });
    match made {
        Some(dir) if ix + 1 < args.len() => args[ix + 1] = dir.to_string_lossy().into_owned(),
        _ => {
            args.drain(ix..(ix + 2).min(args.len()));
        },
    }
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
pub fn respawn(host: &Arc<Host>, file: &Path, agents: &[AgentSpec], size: GridSize) -> Result<(Terminal, Info, bool), String> {
    let Recovery { plan, meta, restored } = plan(file, agents)?;
    loomfox_core::run_end::reopen(file);
    // A resume goes on with its conversation; with no id known it is a restart, said plainly.
    let started = if restored {
        SessionEvent::Resumed { cmd: plan.cmd.clone(), restored, conversation: None }
    } else {
        SessionEvent::Restarted { cmd: plan.cmd.clone(), conversation: plan.conversation.clone() }
    };
    session::append(file, started).map_err(|error| format!("{}: {error}", file.display()))?;
    // At its prompt, waiting for you: also for agents with no hook to say so.
    session::append(file, SessionEvent::Status { status: SessionStatus::Idle, detail: Some("Recovered".into()) })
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

    /// A skills plugin still there stays; one the host removed that can't be made again is
    /// left out, so the agent doesn't start on a folder that isn't there.
    #[test]
    fn a_removed_skills_plugin_is_left_out_when_it_cant_be_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let there = dir.path().to_string_lossy().into_owned();
        let mut args: Vec<String> = vec!["--model".into(), "haiku".into(), "--plugin-dir".into(), there.clone()];
        plugin_again(&mut args, None);
        assert_eq!(args[2..], ["--plugin-dir".to_string(), there]);
        let gone = dir.path().join("gone").to_string_lossy().into_owned();
        let mut args: Vec<String> = vec!["--plugin-dir".into(), gone, "--model".into(), "haiku".into()];
        plugin_again(&mut args, None);
        assert_eq!(args, ["--model", "haiku"]);
    }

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
}
