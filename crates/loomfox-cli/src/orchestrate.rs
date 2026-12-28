//! `loomfox goal`, `dispatch`, `send`, `ask`, `reply`, `done` and `inbox`: the mailbox
//! (`loomfox_core::mail`) and the verbs on it (`loomfox_core::orchestrate`).
//!
//! Who is sending comes from the session host ([`sender`]): a dispatch's session names its run;
//! another session is an unregistered agent; outside every session, you.

use std::path::PathBuf;

use loomfox_core::dispatch::{self, Merge};
use loomfox_core::mail::{self, Mailbox};
use loomfox_core::orchestrate::{self, Message, Sender, Sent};
use loomfox_core::{Loomfox, goal};
use serde_json::{Value, json};

use crate::cli::{DispatchCommand, GoalCommand};
use crate::context::{self, Global, Here};
use crate::{Out, Result};

/// Who is running this command, as the session host tells it ([`crate::approval::agent_session`]):
/// inside a session, its dispatch in this company, run by the bot the session was started as
/// (whatever its record in the company folder says), else an unregistered agent; outside every
/// session, you, whose posts and mail from here are never taken for yours.
pub fn sender(here: &Here) -> Result<Sender> {
    // Outside every session: you, though nothing it writes is taken for yours.
    let Some(session) = crate::approval::agent_session() else { return Ok(Sender::You) };
    if session.agent == "unknown" || session.file.as_os_str().is_empty() {
        return Ok(Sender::Unregistered);
    }
    let found = context::root().ok().and_then(|root| Loomfox::open(&root).ok()).and_then(|loomfox| dispatch::find_session(&loomfox, &session.file));
    Ok(match found {
        Some((company, mut run)) if company.path == here.company.path => {
            run.worker = session.fox;
            Sender::Run(Box::new(run))
        },
        _ => Sender::Unregistered,
    })
}

fn body_of(body: Option<String>, file: Option<PathBuf>) -> Result<String> {
    let text = match (body, file) {
        (Some(body), _) => body,
        (None, Some(file)) if file.as_os_str() == "-" => {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut text).map_err(|error| format!("stdin: {error}"))?;
            text
        },
        (None, Some(file)) => std::fs::read_to_string(&file).map_err(|error| format!("{}: {error}", file.display()))?,
        (None, None) => String::new(),
    };
    Ok(text)
}

/// Types the new mail into the receiving dispatches that sit idle with nobody typing; the rest
/// get it at the end of their turn. Returns the handles reached now.
fn wake(here: &Here, posted: &[(Mailbox, mail::Mail)], interrupt: bool) -> Vec<String> {
    let Some(dir) = loomfox_host::dir() else { return Vec::new() };
    let mut reached = Vec::new();
    for (mailbox, _) in posted {
        // A bot with no live run whose session waits after a host loss: that session resumes in
        // place and gets the mail, rather than it waiting for a fresh run.
        if let Mailbox::Worker(worker) = mailbox {
            // A paused, over-budget or unhired bot keeps its mail for later: nothing resumes.
            if loomfox_host::summon::refusal(&here.company, worker).is_some() || !loomfox_host::recover::may_wait(&here.company, worker) {
                continue;
            }
            let direct = || {
                loomfox_host::summon::host_in(&dir).and_then(|host| {
                    let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
                    let resumed = loomfox_host::recover::resume_for_mail(&host, &claude_json, &here.company, worker);
                    host.close();
                    resumed
                })
            };
            // From inside a session, the session host resumes it itself (one from before that,
            // as before).
            let resumed = if crate::approval::session_id().is_some() {
                match loomfox_host::client::wake(&dir, &json!({ "op": "resume_for_mail", "worker": worker })) {
                    Ok(answer) => Ok(answer["resumed"] == true),
                    Err(not) if not.old_host => direct(),
                    Err(not) => Err(not.why),
                }
            } else {
                direct()
            };
            match resumed {
                Ok(true) => reached.push(mailbox.handle()),
                Ok(false) => {},
                Err(why) => eprintln!("loomfox: {} couldn't be resumed: {why}", mailbox.handle()),
            }
            continue;
        }
        let Mailbox::Dispatch(n) = mailbox else { continue };
        let Some(run) = dispatch::get(&here.company, *n) else { continue };
        if let loomfox_host::wake::Delivery::Typed(_) = loomfox_host::wake::deliver(&dir, &run.session_file, interrupt) {
            reached.push(mailbox.handle());
        }
    }
    reached
}

fn sent_out(here: &Here, sent: Sent, what: &str, interrupt: bool) -> Out {
    match sent {
        Sent::Posted(posted) => {
            let to: Vec<String> = posted.iter().map(|(mailbox, _)| mailbox.handle()).collect();
            let ids: Vec<&str> = posted.iter().map(|(_, mail)| mail.id.as_str()).collect();
            let now = wake(here, &posted, interrupt);
            let when = if now.len() == to.len() {
                "They have it now".to_string()
            } else if now.is_empty() {
                "It arrives at the end of their current turn".to_string()
            } else {
                format!("{} have it now; the rest get it at the end of their current turn", now.join(", "))
            };
            Out::new(
                format!("{what} to {}. {when}; an answer comes to you the same way, so carry on.", to.join(", ")),
                json!({ "to": to, "ids": ids, "delivered_now": now }),
            )
        },
        Sent::Approval(n) => Out::new(
            format!("This message needs the user's approval first: filed as approval {n}. It is sent once they approve."),
            json!({ "approval": n }),
        ),
    }
}

pub fn send(
    global: &Global,
    to: String,
    subject: String,
    body: Option<String>,
    body_file: Option<PathBuf>,
    task: Option<String>,
    interrupt: bool,
) -> Result<Out> {
    let here = context::company(global)?;
    let sender = sender(&here)?;
    let body = body_of(body, body_file)?;
    if body.trim().is_empty() && subject.trim().is_empty() {
        return Err("Write something: --body, --body-file or --subject.".into());
    }
    let live = crate::agent::live_session_files();
    let message = Message { to: &to, kind: mail::Kind::Message, subject, body, reply_to: None, task, interrupt, about: None };
    let sent = orchestrate::send(&here.company, &sender, message, &live)?;
    // Yours from Terminal stops no turn (only the app's messages do).
    let interrupt = interrupt && !(matches!(sender, Sender::You) && loomfox_core::activity::you_at_terminal());
    Ok(sent_out(&here, sent, "Sent", interrupt))
}

pub fn ask(global: &Global, subject: String, body: Option<String>, body_file: Option<PathBuf>) -> Result<Out> {
    let here = context::company(global)?;
    let Sender::Run(run) = sender(&here)? else {
        return Err("`loomfox ask` is for a session started on a task; you can message a bot with `loomfox send`.".into());
    };
    let body = body_of(body, body_file)?;
    if body.trim().is_empty() {
        return Err("Write the question: --body or --body-file.".into());
    }
    let live = crate::agent::live_session_files();
    let sent = orchestrate::ask(&here.company, &run, subject, body, &live)?;
    Ok(sent_out(&here, sent, "Asked", false))
}

pub fn reply(global: &Global, id: String, body: Option<String>, body_file: Option<PathBuf>) -> Result<Out> {
    let here = context::company(global)?;
    let sender = sender(&here)?;
    let body = body_of(body, body_file)?;
    if body.trim().is_empty() {
        return Err("Write the answer: --body or --body-file.".into());
    }
    let live = crate::agent::live_session_files();
    let sent = orchestrate::reply(&here.company, &sender, &id, body, &live)?;
    Ok(sent_out(&here, sent, "Replied", false))
}

pub fn done(global: &Global, report: Option<PathBuf>) -> Result<Out> {
    let here = context::company(global)?;
    let Sender::Run(mut run) = sender(&here)? else {
        return Err("`loomfox done` is for a session started on a task; it marks that run finished.".into());
    };
    if run.ended.is_some() {
        return Err(format!("dispatch:{} is already done.", run.n).into());
    }
    let live = crate::agent::live_session_files();
    let mut done = orchestrate::done(&here.company, &mut run, report.as_deref(), &live)?;
    // A workflow's step: its next worker starts now, the hand-off waiting in its mail.
    let mut next_step = String::new();
    if let Some((workflow, flow, next)) = done.workflow.as_mut() {
        next_step = match &*next {
            loomfox_core::workflow_run::Next::Dispatch { worker, .. } => {
                let dir = loomfox_host::dir().ok_or("Loomfox's host folder can't be found.")?;
                let direct = |flow: &mut loomfox_core::workflow_run::Run| loomfox_host::summon::step(|| loomfox_host::summon::host_in(&dir), &here.globe, &here.company, flow, next).map(|_| ());
                // From inside a session, the session host starts it itself (one from before
                // that, as before). The host fails the run when the step can't start; when no
                // answer came, the run fails only if the step still waits to start.
                let started = if crate::approval::session_id().is_some() {
                    match loomfox_host::client::wake(&dir, &json!({ "op": "step" })) {
                        Ok(_) => Ok(()),
                        Err(not) if not.old_host => direct(flow),
                        Err(not) => {
                            if let Some((_, mut waiting, _)) = loomfox_core::workflow_run::pending_after(&here.company, run.n) {
                                let _ = loomfox_core::workflow_run::fail(&mut waiting, &not.why);
                            }
                            Err(not.why)
                        },
                    }
                } else {
                    direct(flow)
                };
                match started {
                    Ok(()) => format!(" {} takes step {} of \"{}\".", worker, flow.step + 1, workflow.name),
                    Err(why) => format!(" The workflow stopped: {why}"),
                }
            },
            loomfox_core::workflow_run::Next::Asked(n) => format!(" The next step is the user's: approval {n}."),
            loomfox_core::workflow_run::Next::Finished => format!(" That was the last step of \"{}\".", workflow.name),
        };
    }
    // Whoever handed the work out may be sitting idle, waiting for exactly this.
    if let Some(dir) = loomfox_host::dir() {
        loomfox_host::wake::deliver_all_except(&dir, &here.company.path, false, Some(run.n));
    }
    let memory = match &done.memory {
        Merge::Nothing => "",
        Merge::Clean => " Your memory was merged.",
        Merge::Conflict(_) => " Your memory changes clash with another run's; the user will settle them.",
    };
    let task = done.task.as_deref().map(|task| format!("{task} is in review. ")).unwrap_or_default();
    Ok(Out::new(
        format!("{task}Told {}.{memory}{next_step}", if done.sent_to == loomfox_core::fox::GOD { "the user" } else { &done.sent_to }),
        json!({
            "dispatch": run.n,
            "task": done.task,
            "report": done.report,
            "sent_to": done.sent_to,
            "memory": match done.memory { Merge::Nothing => json!("unchanged"), Merge::Clean => json!("merged"), Merge::Conflict(file) => json!({ "conflict": file }) },
        }),
    ))
}

fn mail_json(mail: &mail::Mail) -> Value {
    json!({
        "id": mail.id,
        "from": mail.from,
        "from_name": mail.from_name,
        "verified": mail.verified,
        "type": mail.kind.as_str(),
        "subject": mail.subject,
        "body": mail.body,
        "task": mail.task,
        "reply_to": mail.reply_to,
        "at": mail.at,
    })
}

/// `loomfox dm reply`: a bot's run sends its reply to your direct message. Only a run Loomfox
/// started (a dispatch with a worker and no task) can, and it writes to its own bot's DM.
pub fn dm(global: &Global, command: crate::cli::DmCommand) -> Result<Out> {
    let here = context::company(global)?;
    let crate::cli::DmCommand::Reply { body, body_file, answers } = command;
    let Sender::Run(run) = sender(&here)? else {
        return Err("Only a bot's run can reply to a direct message.".into());
    };
    let Some(worker) = run.worker.clone().filter(|_| run.task.is_none() && run.channel.is_none()) else {
        return Err("This run isn't answering a direct message.".into());
    };
    let text = body_of(body, body_file)?;
    let turn = loomfox_core::workflow_chat::reply_from_run(&here.company.path, &worker, run.n, &text, answers.as_deref())?;
    Ok(Out::new("Sent your reply.".to_string(), json!({ "fox": worker, "run": run.n, "ts": turn.ts })))
}

pub fn channel(global: &Global, command: crate::cli::ChannelCommand) -> Result<Out> {
    use crate::cli::ChannelCommand;
    use loomfox_core::channel;
    let here = context::company(global)?;
    let company = &here.company.path;
    let find = |name: &str| channel::get(company, name).ok_or_else(|| format!("There is no #{} in {}.", channel::clean_name(name), here.company.name));
    match command {
        ChannelCommand::List => {
            let channels = channel::open(company);
            let lines: Vec<String> = channels
                .iter()
                .map(|item| if item.purpose.is_empty() { format!("#{}", item.name) } else { format!("#{}  {}", item.name, item.purpose) })
                .collect();
            Ok(Out::new(
                if lines.is_empty() { "No channels yet.".to_string() } else { lines.join("\n") },
                json!({ "channels": channels.iter().map(|item| json!({
                    "name": item.name, "purpose": item.purpose, "goal": item.goal, "project": item.project, "members": item.members,
                })).collect::<Vec<_>>() }),
            ))
        },
        ChannelCommand::Read { name, last } => {
            let item = find(&name)?;
            let posts = channel::posts(&item);
            let start = posts.len().saturating_sub(last.max(1));
            let shown = &posts[start..];
            let line = |post: &channel::Post| format!("{}  {} · {}\n    {}", post.id, post.by_name, post.ts, post.text.replace('\n', "\n    "));
            let mut lines = Vec::new();
            for post in shown.iter().filter(|post| post.thread.is_none()) {
                lines.push(line(post));
                for reply in shown.iter().filter(|reply| reply.thread.as_deref() == Some(post.id.as_str())) {
                    lines.push(format!("  ↳ {}", line(reply).replace("\n    ", "\n      ")));
                }
            }
            // Replies whose first post is older than the window.
            for reply in shown.iter().filter(|reply| reply.thread.as_ref().is_some_and(|id| !shown.iter().any(|post| post.id == *id))) {
                lines.push(format!("  ↳ {}", line(reply)));
            }
            let text = if lines.is_empty() { format!("Nothing in #{} yet.", item.name) } else { lines.join("\n") };
            Ok(Out::new(text, json!({ "channel": item.name, "posts": shown })))
        },
        ChannelCommand::Post { name, body, body_file, thread, choices } => {
            let item = find(&name)?;
            let sender = sender(&here)?;
            let text = body_of(body, body_file)?;
            let live = crate::agent::live_session_files();
            let posted = if choices.is_empty() {
                channel::post(&here.company, &item, &sender, &text, thread.as_deref(), &live)?
            } else {
                channel::ask(&here.company, &item, &sender, &text, thread.as_deref(), &choices, &live)?
            };
            let mut lines = vec![format!("Posted to #{} as {}.", item.name, posted.post.id)];
            let mut calls = Vec::new();
            let mut wake = Vec::new();
            for call in posted.calls {
                let who = match &call.mention {
                    channel::Mention::Worker(id) => id.clone(),
                    channel::Mention::You => "you".into(),
                    channel::Mention::Channel => "@channel".into(),
                };
                match call.outcome {
                    channel::Outcome::Sent(sent) => {
                        let out = sent_out(&here, sent, "Sent the mention", false);
                        lines.push(out.text);
                        calls.push(json!({ "mention": who, "result": out.json }));
                    },
                    channel::Outcome::Wake(worker) => wake.push(worker),
                    channel::Outcome::Failed(error) => {
                        lines.push(format!("Couldn't call {who}: {error}"));
                        calls.push(json!({ "mention": who, "error": error }));
                    },
                }
            }
            if !wake.is_empty() {
                let dir = loomfox_host::dir().ok_or("No session host folder: set LOOMFOX_HOST_DIR or HOME.")?;
                // Those that can't be woken share one note in the thread, and one line here.
                let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
                let answered =
                    loomfox_host::summon::answer_all(|| loomfox_host::summon::host_in(&dir), &here.globe, &here.company, &item, &posted.post, &wake, &claude_json);
                for (who, woken) in answered.each {
                    match woken {
                        loomfox_host::summon::Woken::Started(n) => {
                            lines.push(format!("Woke {who}: dispatch:{n} is reading the thread and will answer there."));
                            calls.push(json!({ "mention": who, "woke": n }));
                        },
                        loomfox_host::summon::Woken::Waiting(why) => calls.push(json!({ "mention": who, "waiting": why })),
                    }
                }
                lines.extend(answered.notes);
            }
            Ok(Out::new(lines.join("\n"), json!({ "post": posted.post, "calls": calls })))
        },
        // Allow is the app's alone: the command line can't tell you from a bot.
        ChannelCommand::Allow { .. } => crate::approval::refuse_grants().map(|()| Out::new(String::new(), Value::Null)),
    }
}

pub fn inbox(global: &Global) -> Result<Out> {
    let here = context::company(global)?;
    let waiting = mail::waiting(&here.company.path, &Mailbox::God);
    if waiting.is_empty() {
        return Ok(Out::new("Nothing from bots waits on you.", json!({ "messages": [] })));
    }
    let lines: Vec<String> = waiting
        .iter()
        .map(|mail| {
            let subject = if mail.subject.is_empty() { String::new() } else { format!(" · {}", mail.subject) };
            format!("{}  {} ({}){subject}\n    {}", mail.id, mail.from_name, mail.kind.as_str(), mail.body.lines().next().unwrap_or_default())
        })
        .collect();
    Ok(Out::new(
        format!("{}\nAnswer with `loomfox reply --id <id> --body …`.", lines.join("\n")),
        json!({ "messages": waiting.iter().map(mail_json).collect::<Vec<_>>() }),
    ))
}

pub fn goal(global: &Global, command: GoalCommand) -> Result<Out> {
    let here = context::company(global)?;
    let company = &here.company.path;
    match command {
        GoalCommand::List => {
            let mut goals = goal::list(company);
            goals.sort_by_key(|goal| (goal.done, goal.n));
            let lines: Vec<String> =
                goals.iter().map(|goal| format!("{:>3}  {}  {}", goal.n, if goal.done { "done" } else { "open" }, goal.title)).collect();
            let text = if lines.is_empty() { "No goals yet.".to_string() } else { lines.join("\n") };
            Ok(Out::new(
                text,
                json!({ "goals": goals.iter().map(|goal| json!({ "n": goal.n, "title": goal.title, "done": goal.done, "body": goal.body })).collect::<Vec<_>>() }),
            ))
        },
        GoalCommand::Create { title, body } => {
            if title.trim().is_empty() {
                return Err("Give the goal a title.".into());
            }
            let made = goal::create(company, title.trim(), body.trim())?;
            Ok(Out::new(format!("Created goal {}: {}.", made.n, made.title), json!({ "n": made.n, "title": made.title })))
        },
        GoalCommand::Done { goal: n, reopen } => {
            goal::set_done(company, n, !reopen)?;
            Ok(Out::new(
                format!("Goal {n} is {}.", if reopen { "open again" } else { "done" }),
                json!({ "n": n, "done": !reopen }),
            ))
        },
    }
}

pub fn dispatches(global: &Global, command: DispatchCommand) -> Result<Out> {
    let here = context::company(global)?;
    let DispatchCommand::List { live: only_live } = command;
    let answered = crate::agent::host_live_files();
    // What ended while nobody looked is recorded first (without a host, only exit lines count).
    loomfox_core::run_end::reconcile(&here.company, answered.clone().map(|files| {
        let live = loomfox_core::run_end::LiveSet::new(files);
        match loomfox_host::dir() {
            Some(dir) => live.of_host(&dir),
            None => live,
        }
    }).as_ref());
    let live = answered.unwrap_or_default();
    let runs = dispatch::list(&here.company);
    let mut lines = Vec::new();
    let mut items = Vec::new();
    for run in &runs {
        let running = orchestrate::is_live(run, &live);
        if only_live && !running {
            continue;
        }
        let waiting = mail::waiting(&here.company.path, &Mailbox::Dispatch(run.n)).len();
        let who = run.worker.as_deref().map(|id| here.fox_name(id)).unwrap_or_else(|| "you".into());
        let state = match (running, run.ended.is_some(), run.ended_how.as_deref()) {
            (true, _, _) => "running",
            (false, true, None | Some("done")) => "done",
            (false, true, Some("exited")) => "exited",
            (false, true, Some("closed")) => "closed",
            (false, true, Some("host_lost")) => "lost",
            (false, true, Some("folder_gone")) => "no folder",
            (false, true, Some(_)) => "failed",
            (false, false, _) => "stopped",
        };
        lines.push(format!(
            "dispatch:{:<3} {state:<9} {who}  {}  {}{}",
            run.n,
            run.task.as_deref().unwrap_or("-"),
            run.agent,
            if waiting > 0 { format!("  ({waiting} waiting)") } else { String::new() }
        ));
        items.push(json!({
            "n": run.n,
            "handle": run.handle(),
            "running": running,
            "ended": run.ended,
            "how": run.ended_how,
            "worker": run.worker,
            "task": run.task,
            "project": run.project,
            "goal": run.goal,
            "agent": run.agent,
            "waiting": waiting,
        }));
    }
    let text = if lines.is_empty() { "No dispatches.".to_string() } else { lines.join("\n") };
    Ok(Out::new(text, json!({ "dispatches": items })))
}
