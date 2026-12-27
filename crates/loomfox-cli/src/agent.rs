//! Agent sessions: started in the session host the app uses, so they run on after this command
//! and show up in the app as tabs in their task. `read` renders a session's screen through the
//! same terminal (alacritty) the app draws, so it is the text a person would see.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use loomfox_agents::SessionStatus;
use loomfox_agents::catalog;
use loomfox_agents::session::{self, SessionFile};
use loomfox_core::dispatch;
use loomfox_core::project::ProjectKind;
use loomfox_core::task::{self, TaskStatus};
use loomfox_host::client::Host;
use loomfox_host::{Info, launch};
use loomfox_term::{GridSize, Terminal};
use serde_json::{Value, json};

use crate::cli::{AgentCommand, UntilArg};
use crate::context::{self, Global, Here};
use crate::data::find_task;
use crate::{Fail, Out, Result};

/// With no hook statuses, a session counts as idle after this long without output.
const QUIET: Duration = Duration::from_secs(3);

/// The session host, started if none is running.
fn host() -> Result<Arc<Host>> {
    let dir = loomfox_host::dir().ok_or("No session host folder: set LOOMFOX_HOST_DIR or HOME.")?;
    Host::connect_or_start(&dir)
        .map_err(|error| Fail::from(format!("Could not reach the session host in {}: {error}", dir.display())))
}

/// The running host, if there is one; `list` and friends don't start one just to find nothing.
fn running_host() -> Option<Arc<Host>> {
    Host::connect(&loomfox_host::dir()?).ok()
}

fn find(host: &Arc<Host>, id: u64) -> Result<Info> {
    let sessions = host.list().map_err(|error| Fail::from(error.to_string()))?;
    sessions
        .into_iter()
        .find(|info| info.id == id)
        .ok_or_else(|| Fail::from(format!("No session {id}; see `loomfox agent list`.")))
}

/// Typing into another session's terminal, or ending it, is the user's: a bot's agent may touch
/// only a session of its own bot, or one its session started, never another bot's (where what
/// it typed would run as that bot) or one of yours; a session of yours, another of yours. An
/// unknown caller (a shell tab), only one it started. Outside every session, you may touch any.
/// The session host holds every caller to the same ([`loomfox_host::server`]'s `may_touch`).
fn may_touch(info: &Info, what: &str) -> Result<()> {
    let Some(caller) = crate::approval::agent_session() else { return Ok(()) };
    let target = info.meta["fox"].as_str().unwrap_or_default();
    let yours = |fox: &str| fox.is_empty() && info.meta.get("spawned_by").is_none();
    let started_it = crate::approval::session_id().is_some_and(|own| info.meta["spawned_by"]["session"].as_u64() == Some(own) || info.id == own);
    match caller.fox.as_deref() {
        _ if started_it => Ok(()),
        // Started by another than its own bot: its own and those it started only.
        _ if crate::approval::in_lent_session() => Err(Fail { message: format!("This session was started by another bot: it can {what} only sessions it started."), code: 3 }),
        Some(own) if !own.is_empty() && own == target && !crate::approval::lent(&info.meta) => Ok(()),
        // A session of yours (not a shell tab) into another of yours.
        None if caller.agent != "unknown" && yours(target) => Ok(()),
        _ => Err(Fail { message: format!("Only you can {what} another session. Send it mail instead: loomfox send."), code: 3 }),
    }
}

/// The latest status an agent's hooks wrote to its session file.
fn hook_status(info: &Info) -> Option<SessionStatus> {
    let path = info.meta["session"].as_str()?;
    session::latest_status(&session::read(std::path::Path::new(path)).ok()?)
}

fn status_word(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::NeedsYou => "needs-you",
        SessionStatus::Failed => "failed",
        SessionStatus::Working => "working",
        SessionStatus::Ready => "ready",
        SessionStatus::Idle => "idle",
    }
}

fn info_json(info: &Info) -> Value {
    let status = match info.exited {
        Some(_) => "exited",
        None => hook_status(info).map(status_word).unwrap_or("running"),
    };
    json!({
        "session": info.id,
        "pid": info.pid,
        "agent": info.meta["launch"],
        "name": info.meta["name"],
        "fox": info.meta["fox"],
        "worker": info.meta["fox"],
        "task": info.meta["task"],
        "folder": info.meta["worktree"],
        "session_file": info.meta["session"],
        "status": status,
        "exit_code": info.exited.flatten(),
    })
}

/// The running sessions as `agent list` shows them, from a host already running (none
/// otherwise; this never starts one).
pub fn live_sessions() -> Vec<Value> {
    let Some(host) = running_host() else { return Vec::new() };
    host.list().unwrap_or_default().iter().filter(|info| info.exited.is_none()).map(info_json).collect()
}

/// The folders live sessions work in: none without a running host (no session can run without
/// one), None when the host is there but couldn't be asked.
pub fn live_folders() -> Option<Vec<std::path::PathBuf>> {
    let Some(host) = running_host() else { return Some(Vec::new()) };
    let sessions = host.list().ok()?;
    Some(
        sessions
            .iter()
            .filter(|info| info.exited.is_none())
            .filter_map(|info| info.meta["worktree"].as_str().map(std::path::PathBuf::from))
            .collect(),
    )
}

/// The session files of running sessions, for the mailbox's handles. Empty when no host runs.
pub fn live_session_files() -> Vec<std::path::PathBuf> {
    host_live_files().unwrap_or_default()
}

/// [`live_session_files`], or None when no host answered (nothing can be said of what runs).
pub fn host_live_files() -> Option<Vec<std::path::PathBuf>> {
    let host = running_host()?;
    let sessions = host.list();
    host.close();
    Some(loomfox_host::settle::live_files(&sessions.ok()?))
}

/// The session files of running sessions, for what must not act while one runs (a delete).
/// None unless that is known: "none" only when the host is provably absent (no socket, or
/// nothing listening on it: no session can run then). A host folder that can't be found, a
/// timeout, another version, no welcome, a permission error or a failed list all give None.
pub fn running_session_files() -> Option<Vec<std::path::PathBuf>> {
    let dir = loomfox_host::dir()?;
    let host = match Host::connect(&dir) {
        Ok(host) => host,
        Err(error) => return (host_absent(&error) || no_socket(&dir)).then(Vec::new),
    };
    let sessions = host.list();
    host.close();
    Some(loomfox_host::settle::live_files(&sessions.ok()?))
}

/// Whether connecting failed because no host is there at all.
fn host_absent(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused)
}

/// Whether the host folder has no socket. Windows reports connecting to a missing socket with
/// other errors than "not found", so the file itself is asked. Anything but "not found" (a
/// folder that can't be read, say) is not an answer.
fn no_socket(dir: &std::path::Path) -> bool {
    std::fs::symlink_metadata(loomfox_host::server::Paths::new(dir).socket).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// Waits until the terminal's output has been quiet for `quiet` (at most `limit`).
fn settle(terminal: &mut Terminal, quiet: Duration, limit: Duration) {
    let start = Instant::now();
    let mut last = Instant::now();
    while start.elapsed() < limit {
        if terminal.poll() > 0 {
            last = Instant::now();
        } else if last.elapsed() >= quiet {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The screen's lines without the blank ones at the end.
fn screen_lines(terminal: &Terminal) -> Vec<String> {
    let text = terminal.snapshot().text();
    let mut lines: Vec<String> = text.lines().map(|line| line.trim_end().to_string()).collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// Bytes for a key name as a terminal sends them.
fn key_bytes(name: &str) -> Option<Vec<u8>> {
    let lower = name.to_lowercase();
    let fixed: Option<&[u8]> = match lower.as_str() {
        "esc" | "escape" => Some(b"\x1b"),
        "enter" | "return" => Some(b"\r"),
        "tab" => Some(b"\t"),
        "shift-tab" => Some(b"\x1b[Z"),
        "backspace" => Some(b"\x7f"),
        "space" => Some(b" "),
        "up" => Some(b"\x1b[A"),
        "down" => Some(b"\x1b[B"),
        "right" => Some(b"\x1b[C"),
        "left" => Some(b"\x1b[D"),
        "home" => Some(b"\x1b[H"),
        "end" => Some(b"\x1b[F"),
        "pageup" => Some(b"\x1b[5~"),
        "pagedown" => Some(b"\x1b[6~"),
        "delete" => Some(b"\x1b[3~"),
        _ => None,
    };
    if let Some(bytes) = fixed {
        return Some(bytes.to_vec());
    }
    let letter = lower.strip_prefix("ctrl-")?;
    let mut chars = letter.chars();
    match (chars.next(), chars.next()) {
        (Some(ch @ 'a'..='z'), None) => Some(vec![ch as u8 & 0x1f]),
        _ => None,
    }
}

/// Refuses a session whose program is over: closed by the user (which ends it) or exited. And
/// one at its agent's folder-trust prompt: only you answer that, in the app.
fn running(info: &Info) -> Result<()> {
    if info.exited.is_some() {
        return Err(format!("Session {} has ended (closed or exited); nothing was sent.", info.id).into());
    }
    if info.at_trust {
        return Err(format!(
            "Session {} is at its agent's question about trusting its folder; nothing was sent. Only you answer that: allow the folder in Loomfox (Needs you).",
            info.id
        )
        .into());
    }
    Ok(())
}

fn type_into(host: &Arc<Host>, info: &Info, bytes: &[u8]) -> Result<()> {
    // Watching first: only a watching client may take the input. Closing hands it back.
    let _terminal = host.attach(info).map_err(|error| Fail::from(error.to_string()))?;
    host.type_into(info.id, bytes).map_err(|error| Fail::from(error.to_string()))?;
    std::thread::sleep(Duration::from_millis(100));
    host.close();
    Ok(())
}

/// Ends the running sessions in `folder` (a task's, just merged or discarded: their programs'
/// folder is gone), as the app closes their tabs. Returns how many.
pub fn end_sessions_in(folder: &std::path::Path) -> usize {
    end_sessions_where(|dir| dir == folder)
}

/// Ends the running sessions in or below any of `roots` (a project's, just removed).
pub fn end_sessions_under(roots: &[std::path::PathBuf]) -> usize {
    end_sessions_where(|dir| roots.iter().any(|root| dir.starts_with(root)))
}

fn end_sessions_where(matches: impl Fn(&std::path::Path) -> bool) -> usize {
    let Some(host) = running_host() else { return 0 };
    let mut ended = 0;
    for info in host.list().unwrap_or_default() {
        if info.exited.is_none()
            && info.meta["worktree"].as_str().is_some_and(|dir| matches(std::path::Path::new(dir)))
            && host.kill_session(info.id).is_ok()
        {
            ended += 1;
        }
    }
    std::thread::sleep(Duration::from_millis(100));
    host.close();
    ended
}

pub fn agent(global: &Global, command: AgentCommand) -> Result<Out> {
    match command {
        AgentCommand::Installed => installed(global),
        AgentCommand::Launch { task, project, agent, fox, prompt } => {
            launch_agent(&context::company(global)?, task, &project, agent, fox, prompt)
        },
        AgentCommand::List => {
            let sessions = match running_host() {
                Some(host) => {
                    let list = host.list().unwrap_or_default();
                    host.close();
                    list
                },
                None => Vec::new(),
            };
            let mut text = String::new();
            for info in &sessions {
                let value = info_json(info);
                text.push_str(&format!(
                    "{:>4}  {:<10} {:<10} task {:<6} {:<8} {}\n",
                    info.id,
                    value["agent"].as_str().unwrap_or("?"),
                    value["status"].as_str().unwrap_or("?"),
                    value["task"].as_str().unwrap_or("-"),
                    value["fox"].as_str().unwrap_or("-"),
                    value["folder"].as_str().unwrap_or(""),
                ));
            }
            if sessions.is_empty() {
                text = "No sessions.".into();
            }
            Ok(Out::new(text, sessions.iter().map(info_json).collect()))
        },
        AgentCommand::Read { session, lines, follow } => {
            let host = host()?;
            let info = find(&host, session)?;
            let mut terminal = host.attach(&info).map_err(|error| Fail::from(error.to_string()))?;
            settle(&mut terminal, Duration::from_millis(250), Duration::from_secs(3));
            let screen = screen_lines(&terminal);
            let shown: Vec<String> = match lines {
                Some(n) => screen[screen.len().saturating_sub(n)..].to_vec(),
                None => screen.clone(),
            };
            if follow && !global.json {
                for line in &shown {
                    println!("{line}");
                }
                let mut last = screen;
                while terminal.exit().is_none() {
                    settle(&mut terminal, Duration::from_millis(200), Duration::from_secs(1));
                    let now = screen_lines(&terminal);
                    // What's new: the lines after the longest end of the last screen that
                    // starts this one (the screen scrolled), else the whole screen (it was redrawn).
                    let overlap = (0..=last.len().min(now.len()))
                        .rev()
                        .find(|&k| last[last.len() - k..] == now[..k])
                        .unwrap_or(0);
                    for line in &now[overlap..] {
                        println!("{line}");
                    }
                    last = now;
                }
                host.close();
                return Ok(Out::new("", Value::Null));
            }
            host.close();
            Ok(Out::new(
                shown.join("\n"),
                json!({ "session": session, "lines": shown, "exited": info.exited.is_some() }),
            ))
        },
        AgentCommand::Send { session, text, enter } => {
            let host = host()?;
            let info = find(&host, session)?;
            running(&info)?;
            may_touch(&info, "type into")?;
            let mut bytes = loomfox_term::sanitize_paste(&text).into_bytes();
            if enter {
                bytes.push(b'\r');
            }
            type_into(&host, &info, &bytes)?;
            Ok(Out::new(
                format!("Sent to session {session}."),
                json!({ "session": session, "sent": text, "enter": enter }),
            ))
        },
        AgentCommand::Keys { session, keys } => {
            let mut bytes = Vec::new();
            for key in &keys {
                bytes.extend(key_bytes(key).ok_or_else(|| {
                    Fail::from(format!("Unknown key \"{key}\": use ctrl-a…ctrl-z, esc, enter, tab, shift-tab, backspace, space, up, down, left, right, home, end, pageup, pagedown, delete."))
                })?);
            }
            let host = host()?;
            let info = find(&host, session)?;
            running(&info)?;
            may_touch(&info, "type into")?;
            type_into(&host, &info, &bytes)?;
            Ok(Out::new(
                format!("Pressed {} in session {session}.", keys.join(" ")),
                json!({ "session": session, "keys": keys }),
            ))
        },
        AgentCommand::Wait { session, until, timeout } => wait(session, until, Duration::from_secs(timeout)),
        AgentCommand::Kill { session } => {
            let host = host()?;
            let info = find(&host, session)?;
            may_touch(&info, "end")?;
            host.kill_session(info.id).map_err(|error| Fail::from(error.to_string()))?;
            std::thread::sleep(Duration::from_millis(100));
            host.close();
            Ok(Out::new(format!("Ended session {session}."), json!({ "session": session, "killed": true })))
        },
    }
}

fn installed(global: &Global) -> Result<Out> {
    let here = context::company(global)?;
    let agents = here.agents();
    // Tests and screenshots point detection at stub agents.
    let found = catalog::detect(&agents, &catalog::agent_path());
    let mut text = String::new();
    let mut items = Vec::new();
    for agent in &agents {
        let at = found.get(&agent.command).cloned().flatten();
        let state = match (&at, agent.enabled) {
            (None, _) => "not installed".to_string(),
            (Some(_), false) => "installed, turned off".to_string(),
            (Some(path), true) => path.display().to_string(),
        };
        text.push_str(&format!("{:<10} {:<16} {state}\n", agent.id, agent.name));
        items.push(json!({
            "id": agent.id,
            "name": agent.name,
            "command": agent.command,
            "installed": at.is_some(),
            "path": at,
            "enabled": agent.enabled,
        }));
    }
    Ok(Out::new(text, Value::Array(items)))
}

pub fn launch_agent(
    here: &Here,
    task_key: Option<String>,
    project_id: &str,
    agent: Option<String>,
    fox: Option<String>,
    prompt: Option<String>,
) -> Result<Out> {
    let project = here.project(project_id)?;
    let mut task = match &task_key {
        Some(key) => Some(find_task(here, Some(&project.id), key)?.1),
        None => None,
    };
    if let Some(item) = &task {
        if matches!(item.status, TaskStatus::Done | TaskStatus::Discarded) {
            return Err(format!("Task {} is {}; there's nothing to work on.", item.key, item.status.label()).into());
        }
        // The task's own folder, made now if it has none; folder projects run in the project.
        if !item.started() || item.status == TaskStatus::Todo {
            task = Some(task::start(&project, item)?);
        }
    }
    let folder = match &task {
        Some(item) => item.dir.clone(),
        None if project.kind == ProjectKind::Code => project.repo().ok_or("The project has no repository.")?,
        None => project.work_dir(),
    };
    let fox = fox.or_else(|| task.as_ref().and_then(|item| item.fox.clone()));
    let found = fox.as_deref().map(|fox| here.assignable(fox)).transpose()?;
    // Not named: the task's agent, then the worker's own (a Codex worker runs Codex), then the
    // default installed agent (catalog::default_agent).
    let agents = here.agents();
    let named = agent
        .or_else(|| task.as_ref().and_then(|item| item.agent.clone()))
        .or_else(|| found.as_ref().map(|found| found.agent.trim().to_string()).filter(|agent| !agent.is_empty()));
    let mut spec = match named {
        Some(agent_id) => agents
            .iter()
            .find(|spec| spec.id == agent_id)
            .cloned()
            .ok_or_else(|| Fail::from(format!("No agent \"{agent_id}\"; see `loomfox agent installed`.")))?,
        None => catalog::default_agent(&agents, &catalog::detect(&agents, &catalog::agent_path()), None)
            .ok_or_else(|| Fail::from(catalog::no_agent_message(&agents)))?,
    };
    if let Some(found) = &found {
        if let Some(refusal) = loomfox_core::usage::launch_refusal(&here.company.path, &found.id) {
            return Err(refusal.into());
        }
        if found.paused_reason.as_deref() == Some("budget") {
            return Err(format!(
                "{} is paused at its monthly budget; raise the budget in Loomfox (or `loomfox worker set {} --monthly-usd N`) first.",
                found.name, found.id
            )
            .into());
        }
    }
    let prompt = prompt.or_else(|| {
        task.as_ref().map(|item| {
            let ask = if item.body.trim().is_empty() {
                item.title.clone()
            } else {
                format!("{}\n\n{}", item.title, item.body.trim())
            };
            // In a project that lands on main, the bot leaves merging to your approval.
            let ask = match loomfox_core::land::bot_note(&project) {
                Some(note) => format!("{ask}\n\n{note}"),
                None => ask,
            };
            // Said with the task itself: a worker that only answers in its terminal wakes nobody.
            format!("{ask}\n\n{}", loomfox_core::dispatch::FINISH)
        })
    });
    // A bot's run in a folder its agent hasn't been told to trust is held, never started into
    // the agent's question: it waits for you in Needs you and starts when you allow it.
    let trusted = match &found {
        Some(found) => {
            let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
            match loomfox_host::summon::project_trust(&claude_json, &here.company, &project, &folder, &found.id, &spec) {
                Ok(args) => {
                    loomfox_host::summon::closed(loomfox_core::approval::project_allowed(&here.company.path, &found.id, &project.id));
                    args
                },
                Err(loomfox_host::summon::Why::NeedsOk) => {
                    let ask = loomfox_core::approval::AccessRequest {
                        fox: found.id.clone(),
                        agent: spec.name.clone(),
                        target: folder.to_string_lossy().into_owned(),
                        place: project.name.clone(),
                        project: Some(project.id.clone()),
                        task: task.as_ref().map(|item| item.key.clone()),
                        prompt: prompt.clone(),
                        ..loomfox_core::approval::AccessRequest::default()
                    };
                    let new = loomfox_core::approval::NewAccessRequest { ask, name: found.name.clone(), channel: None };
                    loomfox_core::approval::ask_folder(&here.company.path, &new)?;
                    return Err(format!("{} {}.", found.name, loomfox_host::summon::HELD).into());
                },
                Err(why) => return Err(loomfox_host::summon::Refusal { name: found.name.clone(), why }.line().into()),
            }
        },
        None => loomfox_core::worker::trust_args(spec.caps, &project, &folder),
    };
    let file =
        SessionFile::new(&project.sessions_dir()).map_err(|error| format!("Could not make a session file: {error}"))?;
    // The worker's model, instructions, connectors and skills come first, before the prompt;
    // for an agent with no flag for instructions, they go before its first prompt.
    let mut setup = loomfox_core::worker::SessionSetup::default();
    if let Some(fox) = &fox {
        let skills = loomfox_host::dir().map(|dir| loomfox_core::session_skills::scratch(&dir));
        let session = skills.as_deref().map(|scratch| (scratch, file.id.as_str()));
        setup = loomfox_core::worker::session_args(&here.company.path, fox, &spec.id, spec.caps, &project.sessions_dir(), session)?;
        setup.put_on(&mut spec.args, &mut spec.env);
    }
    spec.args.splice(0..0, trusted);
    // An agent that takes the first prompt as an argument gets it there; others get it typed in.
    let mut typed = None;
    let mut prompt_arg = false;
    if let Some(prompt) = setup.prompt(prompt) {
        if loomfox_agents::catalog::takes_prompt(&spec) {
            spec.args.push(prompt);
            prompt_arg = true;
        } else {
            typed = Some(prompt);
        }
    }

    // Every launched agent is a dispatch: a number other sessions can mail, and (with a worker)
    // a private copy of the worker's memory, merged back at `done`.
    let by = crate::orchestrate::sender(here).ok().and_then(|sender| match sender {
        loomfox_core::orchestrate::Sender::Run(run) => run.worker,
        loomfox_core::orchestrate::Sender::Unregistered | loomfox_core::orchestrate::Sender::You => None,
    });
    let run = dispatch::start(
        &here.company.path,
        dispatch::NewRun {
            project: &project,
            task: task.as_ref().map(|item| item.id.clone().unwrap_or_else(|| item.key.clone())),
            worker: fox.clone(),
            by: Some(by.unwrap_or_else(|| loomfox_core::fox::GOD.to_string())),
            goal: task.as_ref().and_then(|item| item.goal),
            channel: None,
            agent: spec.id.clone(),
            session_id: file.id.clone(),
            session_file: file.path.clone(),
        },
    )?;
    let mut env = HashMap::new();
    env.insert("LOOMFOX_DISPATCH".to_string(), run.n.to_string());
    if let Some(memory) = &run.memory {
        env.insert("LOOMFOX_MEMORY".to_string(), memory.to_string_lossy().into_owned());
    }
    env.insert("LOOMFOX_COMPANY".to_string(), here.company.name.clone());
    env.insert("LOOMFOX_PROJECT".to_string(), project.id.clone());
    if let Some(fox) = &fox {
        env.insert("LOOMFOX_FOX".to_string(), fox.clone());
    }
    if let Some(item) = &task {
        env.insert("LOOMFOX_TASK".to_string(), item.key.clone());
    }
    let plan = launch::plan(Some(&spec), folder.clone(), env, Some(&file.path));
    let context = launch::Context {
        session_id: file.id.clone(),
        session_path: Some(file.path.clone()),
        fox: fox.clone(),
        company: Some(here.company.name.clone()),
        project: Some(project.id.clone()),
        task: task.as_ref().map(|item| item.key.clone()),
        prompt_arg,
    };
    launch::record_start(&plan, &context)
        .map_err(|error| format!("Could not write {}: {error}", file.path.display()))?;
    let meta = launch::meta(&plan, &context);
    let host = host()?;
    // Before it launches: from then on its bot changes the task too, and a write of ours could
    // undo what it just wrote.
    if let Some(item) = &task
        && item.agent.as_deref() != Some(spec.id.as_str())
        && let Err(error) = task::set_agent(&project, item, Some(&spec.id))
    {
        eprintln!("loomfox: the task still names its earlier agent: {error}");
    }
    let spawned = host.spawn(&plan.spec, GridSize::default(), meta);
    let (_terminal, info) = match spawned {
        Ok(spawned) => spawned,
        Err(error) => {
            loomfox_core::run_end::end(&here.company.path, run, loomfox_core::run_end::How::SpawnFailed);
            return Err(format!("Could not start {}: {error}", spec.name).into());
        },
    };
    if let Some(text) = typed {
        std::thread::sleep(Duration::from_millis(1500));
        let mut bytes = loomfox_term::sanitize_paste(&text).into_bytes();
        bytes.push(b'\r');
        // Loomfox's typing, not yours: held at a trust prompt, never typed into it.
        if !loomfox_host::summon::at_trust(&host, info.id) {
            let _ = host.inject(info.id, &bytes);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    host.close();
    let where_ = match &task {
        Some(item) => format!("task {} ({})", item.key, item.title),
        None => project.name.clone(),
    };
    Ok(Out::new(
        format!(
            "Started {} in {where_}: session {} (pid {}), dispatch:{}.\nFolder: {}",
            spec.name,
            info.id,
            info.pid,
            run.n,
            folder.display()
        ),
        json!({
            "dispatch": run.n,
            "session": info.id,
            "pid": info.pid,
            "agent": spec.id,
            "fox": fox,
            "worker": fox,
            "project": project.id,
            "task": task.as_ref().map(|item| item.key.clone()),
            "folder": folder,
            "session_file": file.path,
        }),
    ))
}

fn wait(session: u64, until: UntilArg, timeout: Duration) -> Result<Out> {
    let host = host()?;
    let deadline = Instant::now() + timeout;
    let mut terminal: Option<Terminal> = None;
    let mut last_output = Instant::now();
    // A status that was already there may be from the turn before the last `send`: give the
    // agent a moment to report it started working again before believing it.
    let mut first_reached: Option<Instant> = None;
    let done = |what: &str, info: &Info| {
        host.close();
        Ok(Out::new(
            format!("Session {session}: {what}."),
            json!({ "session": session, "reached": what, "info": info_json(info) }),
        ))
    };
    loop {
        let info = find(&host, session)?;
        let status = hook_status(&info);
        match until {
            UntilArg::Exit => {
                if info.exited.is_some() {
                    return done("exited", &info);
                }
            },
            UntilArg::NeedsYou => {
                if status == Some(SessionStatus::NeedsYou) {
                    return done("needs-you", &info);
                }
                if info.exited.is_some() {
                    host.close();
                    return Err(format!("Session {session} ended without asking for you.").into());
                }
            },
            UntilArg::Idle => {
                if info.exited.is_some() {
                    return done("exited", &info);
                }
                match status {
                    Some(SessionStatus::Ready | SessionStatus::Idle) => {
                        let since = *first_reached.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_secs(2) {
                            return done("idle", &info);
                        }
                    },
                    Some(_) => first_reached = None,
                    // No hooks: idle once the output has been quiet for a while.
                    None => {
                        let term = match terminal.as_mut() {
                            Some(term) => term,
                            None => terminal.insert(host.attach(&info).map_err(|error| Fail::from(error.to_string()))?),
                        };
                        if term.poll() > 0 {
                            last_output = Instant::now();
                        }
                        if last_output.elapsed() >= QUIET {
                            return done("idle", &info);
                        }
                    },
                }
            },
        }
        if Instant::now() >= deadline {
            host.close();
            return Err(Fail { message: format!("Timed out waiting for session {session}."), code: 2 });
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod delete_tests {
    /// A delete may go ahead without asking the host only when no host is there.
    #[test]
    fn only_a_missing_host_means_no_session_runs() {
        use std::io::{Error, ErrorKind};
        assert!(super::host_absent(&Error::from(ErrorKind::NotFound)));
        assert!(super::host_absent(&Error::from(ErrorKind::ConnectionRefused)));
        for kind in [ErrorKind::TimedOut, ErrorKind::WouldBlock, ErrorKind::PermissionDenied, ErrorKind::Other, ErrorKind::UnexpectedEof] {
            assert!(!super::host_absent(&Error::from(kind)), "{kind:?}");
        }
        assert!(!super::host_absent(&Error::other("session host speaks version 9")));
    }

    #[test]
    fn a_folder_without_a_socket_has_no_host() {
        let dir = std::env::temp_dir().join(format!("lf-no-socket-{}", std::process::id()));
        assert!(super::no_socket(&dir), "no folder at all");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(super::no_socket(&dir), "an empty folder");
        std::fs::write(loomfox_host::server::Paths::new(&dir).socket, "").unwrap();
        assert!(!super::no_socket(&dir), "something is there, so connecting decides");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
