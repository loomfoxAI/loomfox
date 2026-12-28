//! `loomfox approval …` and `loomfox usage`: decisions foxes ask the user to make, and what their
//! sessions cost. The files are `loomfox_core::approval`'s and `loomfox_core::usage`'s.
//!
//! Deciding is for the user, in the app: the command line runs as the same user as every bot
//! and can't tell you from one, so it never decides itself. From outside every session it asks
//! you in the app, which decides once you say yes there ([`ask`]); from a session it is refused.

use std::path::Path;

use loomfox_core::approval::{self, Approval, Kind, NewApproval, Status};
use loomfox_core::{fox, time, usage};
use serde_json::{Value, json};

use crate::cli::{ApprovalCommand, ApprovalKindArg};
use crate::context::{self, Global, Here};
use crate::{Fail, Out, Result};

/// The session this command runs in, as the session host tells it from the kernel (this
/// process and the ones it was started under), never from `LOOMFOX_SESSION` or `LOOMFOX_FOX`,
/// which anything can set. None outside every session ([`outside_every_session`]: your own
/// terminal, or a process that left its session; never one started under a session host, which
/// can't be pointed elsewhere): you, but it decides nothing itself: what only you may do is asked
/// in the app ([`ask`]). In a shell tab (anyone may type
/// into it), or a session another session started with no bot, an unknown caller (`agent`
/// "unknown", no bot), never you. A session's bot is the one it was started as.
pub fn agent_session() -> Option<usage::Session> {
    static CALLER: std::sync::OnceLock<Option<usage::Session>> = std::sync::OnceLock::new();
    CALLER.get_or_init(|| (told().is_some() || !outside_every_session()).then(|| placed().unwrap_or_else(unknown))).clone()
}

/// Whether this runs outside every session, as far as can be told without asking a host (which
/// [`told`] may have asked at a folder the caller chose, or not found): no session host among
/// its parents, the whole chain of them read, and no variable saying it is in a session. A
/// variable can only take trust away: `LOOMFOX_SESSION` or `LOOMFOX_FOX` set where no host
/// places the caller makes it unknown, never you. Where the chain can't be read (Windows, a
/// parent the kernel won't name), it is in a session too: an unknown caller.
fn outside_every_session() -> bool {
    static OUTSIDE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OUTSIDE.get_or_init(|| {
        let claimed = ["LOOMFOX_SESSION", "LOOMFOX_FOX"].iter().any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()));
        !claimed && loomfox_core::platform::under_a_session_host() == Some(false)
    })
}

/// Takes what the session this runs in was started with ([`loomfox_host::server::STARTED_WITH`]:
/// the shell agents start in, where stub agents are found) from the session host, in place of
/// this process's own, which a bot could change to start another bot's session with a program of
/// its own. Outside every session, nothing changes. Call it first, before any thread starts.
pub fn adopt_session_env() {
    let Some((_, meta)) = told() else { return };
    let Some(told) = meta["started_with"].as_object() else { return };
    for key in loomfox_host::server::STARTED_WITH {
        // SAFETY: called at the start of main, before this process starts any thread.
        unsafe {
            match told.get(key).and_then(Value::as_str) {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

/// Whether this command runs inside any session of the session host, a shell tab too.
pub fn in_a_session() -> bool {
    told().is_some() || !outside_every_session()
}

/// What the session host says of the session this runs in, asked once.
fn told() -> Option<&'static (u64, Value)> {
    static TOLD: std::sync::OnceLock<Option<(u64, Value)>> = std::sync::OnceLock::new();
    TOLD.get_or_init(|| loomfox_host::dir().and_then(|dir| loomfox_host::client::whoami(&dir))).as_ref()
}

fn unknown() -> usage::Session {
    usage::Session { agent: "unknown".into(), ..usage::Session::default() }
}

fn placed() -> Option<usage::Session> {
    let (_, meta) = told()?;
    let agent = meta["launch"].as_str().filter(|agent| !agent.is_empty() && *agent != "shell")?;
    let fox = meta["fox"].as_str().filter(|fox| !fox.is_empty() && *fox != fox::GOD).map(str::to_string);
    // Started by a caller the host couldn't name: no one's, whatever bot it names.
    if (fox.is_none() && meta.get("spawned_by").is_some()) || meta["spawned_by"]["unknown"] == true {
        return None;
    }
    // Started by another bot's session with a program of its own: no bot's. One the session
    // host built from the bot's own settings is its bot's.
    if lent(meta) && meta["spawned_by"]["built"] != true {
        return None;
    }
    let file = std::path::PathBuf::from(meta["session"].as_str().filter(|file| !file.is_empty())?);
    let mut session = usage::read_session(&file, "").unwrap_or_else(|| usage::Session { file: file.clone(), ..usage::Session::default() });
    session.file = file;
    session.agent = agent.to_string();
    session.fox = fox;
    session.task = meta["task"].as_str().filter(|task| !task.is_empty()).map(str::to_string);
    Some(session)
}

/// Who what this command writes is by: the bot of the session it runs in, you in a session of
/// yours or outside every session, else (a shell tab) an unregistered agent ([`agent_session`]).
pub fn author() -> String {
    match agent_session() {
        None => fox::GOD.to_string(),
        Some(usage::Session { fox: Some(fox), .. }) => fox,
        Some(session) if session.agent != "unknown" => fox::GOD.to_string(),
        Some(_) => loomfox_core::orchestrate::UNREGISTERED_HANDLE.to_string(),
    }
}

/// Who a status move this command makes is by: [`author`], except that in a shell tab of yours
/// it is you. The command line's moves as you are no one's until you say in the app that they
/// were you ([`loomfox_core::activity::TERMINAL`]), so a shell tab, where you type too, may ask.
pub fn mover() -> String {
    match told() {
        Some((_, meta)) if meta["launch"] == "shell" && meta.get("spawned_by").is_none() && meta["fox"].as_str().unwrap_or_default().is_empty() => fox::GOD.to_string(),
        _ => author(),
    }
}

/// The id of the session this command runs in, as the session host tells it.
pub fn session_id() -> Option<u64> {
    told().map(|(id, _)| *id)
}

/// Whether a session (described by `meta`, as the host keeps it) was started by another than
/// its own bot, by a caller the host couldn't name, or (as the host says, `lent`) by a session
/// that was lent itself: lent, it is no bot's to act for.
pub fn lent(meta: &Value) -> bool {
    let fox = meta["fox"].as_str().unwrap_or_default();
    let by = &meta["spawned_by"];
    by["unknown"] == true || by["lent"] == true || meta.get("spawned_by").is_some_and(|by| by["fox"].as_str().unwrap_or_default() != fox)
}

/// Whether the session this command runs in is [`lent`].
pub fn in_lent_session() -> bool {
    told().is_some_and(|(_, meta)| lent(meta))
}

/// The session file of the session this command runs in ([`agent_session`]), if it has one.
pub fn session_file() -> Option<std::path::PathBuf> {
    agent_session().map(|session| session.file).filter(|file| !file.as_os_str().is_empty())
}

/// Folder access is given only in the Loomfox app: the command line runs as the same user as
/// every bot, so it can't tell you from one, and a grant it wrote would count for nothing
/// (`loomfox_core::folder_trust`'s record is kept only by the app). Always fails.
pub fn refuse_grants() -> Result<()> {
    Err(Fail {
        message: "Folder access is given in the Loomfox app: open Needs you and choose Allow. The command line can't tell you from a bot.".into(),
        code: 3,
    })
}

/// Fails with `message`: what only you may decide is decided in the Loomfox app, never from the
/// command line, which runs as the same user as every bot and can't tell you from one.
pub fn refuse_agents(message: &str) -> Result<()> {
    Err(Fail { message: format!("{message} Do it in the Loomfox app: the command line can't tell you from a bot."), code: 3 })
}

fn kind_of(arg: ApprovalKindArg) -> Kind {
    match arg {
        ApprovalKindArg::Publish => Kind::Publish,
        ApprovalKindArg::Hire => Kind::Hire,
        ApprovalKindArg::Budget => Kind::Budget,
        ApprovalKindArg::Decision => Kind::Decision,
    }
}

/// The bots waiting on a folder request, the first one first.
fn waiting_json(ask: &approval::AccessRequest) -> Vec<serde_json::Value> {
    ask.waiters().iter().map(|waiter| json!({ "fox": waiter.fox, "agent": waiter.agent, "post": waiter.post, "thread": waiter.thread, "session": waiter.session })).collect()
}

pub fn approval_json(here: &Here, item: &Approval) -> Value {
    let mut value = approval_fields(here, item);
    // A command request's call, from Loomfox's own record (`command::shown`): the tool, the
    // folder it runs in, whether that is the run's own, and the input's other fields.
    if let Some(ask) = &item.access
        && let Some(access) = value.get_mut("access").and_then(Value::as_object_mut)
    {
        access.insert("tool".into(), json!(ask.tool));
        access.insert("cwd".into(), json!(ask.cwd));
        access.insert("cwd_usual".into(), json!(ask.cwd_usual));
        access.insert("extra".into(), json!(ask.extra));
    }
    value
}

fn approval_fields(here: &Here, item: &Approval) -> Value {
    json!({
        "number": item.n,
        "kind": item.kind.as_str(),
        "title": item.title,
        "summary": item.summary,
        "on_approval": item.on_approval,
        "risks": item.risks,
        "requested_by": item.requested_by,
        "requested_by_name": here.fox_name(&item.requested_by),
        "channel": item.channel,
        "project": item.project,
        "task": item.task,
        "files": item.files,
        "decide_by": item.decide_by,
        "status": item.status.as_str(),
        "snoozed_until": item.snoozed_until,
        "asked": item.asked,
        "decision_note": item.decision_note,
        "decided_at": item.decided_at,
        "created": item.created,
        "plan": item.plan,
        "step": item.step,
        "assignee": item.assignee,
        "told": item.told,
        "not_started": item.not_started,
        // Your answer, when it wasn't carried out to the end.
        "outcome": item.outcome.as_ref().map(|outcome| json!({
            "state": match item.carried() {
                approval::Carried::Done => "done",
                approval::Carried::Doing => "doing",
                approval::Carried::Failed => "failed",
                approval::Carried::Unknown => "unknown",
                approval::Carried::CantCheck => "cant_check",
            },
            "reason": outcome.reason,
            "started": outcome.started,
            "to": outcome.to,
            "sent": outcome.sent,
            "can_retry": item.can_retry(),
        })),
        "tries": item.tries.iter().map(|each| json!({
            "by": each.by,
            "at": each.at,
            "answer": each.answer.as_str(),
            "note": each.note,
            "reason": each.reason,
        })).collect::<Vec<_>>(),
        "access": item.access.as_ref().map(|ask| json!({
            "kind": ask.kind,
            "fox": ask.fox,
            "agent": ask.agent,
            "target": ask.target,
            "place": ask.place,
            "why": ask.why,
            "post": ask.post,
            "thread": ask.thread,
            "project": ask.project,
            "task": ask.task,
            "session": ask.session,
            // Every bot that waits on the folder, the first one first.
            "waiting": waiting_json(ask),
        })),
        "questions": item.questions.iter().map(|question| json!({
            "by": question.by,
            "text": question.text,
            "at": question.at,
            "answer": question.answer,
            "answered_at": question.answered_at,
        })).collect::<Vec<_>>(),
        "hire": item.hire.as_ref().map(|hire| json!({
            "fox": hire.fox,
            "worker": hire.fox,
            "name": hire.name,
            "role": hire.role,
            "reports_to": hire.reports_to,
            "skills": hire.skills,
            "connectors": hire.connectors,
            "budget_usd": hire.budget_usd,
            "why": hire.why,
        })),
        "browser": item.browser.as_ref().map(|step| json!({
            "worker": step.fox,
            "action": step.action,
            "host": step.host,
            "url": step.url,
            "detail": step.detail,
            "used": step.used,
        })),
        "connector": item.connector.as_ref().map(|ask| json!({
            "id": ask.id,
            "worker": ask.fox,
            "access": ask.access,
        })),
        "body": item.body,
        "file": item.file,
    })
}

/// `text` as the terminal shows it: what doesn't print escaped (`visible::escaped`), line breaks
/// kept.
fn shown_text(text: &str) -> String {
    loomfox_core::visible::escaped(text)
}

/// `text` for a one-line field (a name, a title, a folder): escaped like [`shown_text`], and a
/// line break escaped too, so nothing can start a line of its own.
fn one_line(text: &str) -> String {
    loomfox_core::visible::escaped(text).replace('\n', "\\u{a}")
}

/// What `approval show` prints. A command request is printed only from Loomfox's own record
/// ([`command_view`]); `code` is its approval code, printed only here and never in an agent's
/// session.
fn describe(here: &Here, item: &Approval, record: Option<&approval::command::CommandRecord>) -> String {
    if let Some(record) = record {
        return describe_command(item, record);
    }
    let mut text = format!("#{} {} [{}]\n", item.n, one_line(&item.title), item.status.label());
    text.push_str(&format!("Kind: {}  Asked by: {}\n", item.kind.as_str(), one_line(&here.fox_name(&item.requested_by))));
    if let Some(by) = &item.decide_by {
        text.push_str(&format!("Decide by: {}\n", one_line(by)));
    }
    text.push_str(&outcome_lines(item));
    if let Some(ask) = item.access.as_ref().filter(|ask| ask.kind == approval::AccessKind::Command) {
        // A command request Loomfox holds no record of now (answered, timed out, or never
        // checkable): what the kept copy says, and nothing to allow.
        text.push_str(&command_call(ask));
        if item.status == Status::Pending {
            text.push_str(&format!("Loomfox can't check this request, so it can only be declined: loomfox approval decline {}\n", item.n));
        }
        return text;
    }
    for (label, value) in [("Summary", &item.summary), ("On approval", &item.on_approval), ("Risks", &item.risks)] {
        if !value.is_empty() {
            text.push_str(&format!("{label}: {}\n", shown_text(value)));
        }
    }
    if let Some(hire) = &item.hire {
        text.push_str(&format!(
            "Hire: {} ({}), reports to {}; skills: {}; connectors: {}; budget: {}\nWhy: {}\n",
            hire.name,
            hire.role,
            here.fox_name(&hire.reports_to),
            if hire.skills.is_empty() { "none".into() } else { hire.skills.join(", ") },
            if hire.connectors.is_empty() { "none".into() } else { hire.connectors.join(", ") },
            hire.budget_usd.map(|usd| format!("${usd:.0} / month")).unwrap_or_else(|| "none".into()),
            hire.why,
        ));
    }
    if let Some(ask) = &item.connector {
        text.push_str(&format!("Connector: {} for {}, {}\n", ask.id, here.fox_name(&ask.fox), access_words(&ask.access)));
    }
    if let Some(step) = &item.browser {
        text.push_str(&format!(
            "Browser: {} on {}{}{}\n",
            step.action,
            if step.url.is_empty() { &step.host } else { &step.url },
            if step.detail.is_empty() { String::new() } else { format!(" ({})", step.detail) },
            if step.used { "; taken" } else { "" },
        ));
    }
    if !item.files.is_empty() {
        text.push_str(&format!("Files: {}\n", item.files.join(", ")));
    }
    if let Some(note) = &item.decision_note {
        text.push_str(&format!("Note: {}\n", shown_text(note)));
    }
    for question in &item.questions {
        text.push_str(&format!("Asked: {}\n", shown_text(&question.text)));
        match &question.answer {
            Some(answer) => text.push_str(&format!("Answered: {}\n", shown_text(answer))),
            None => text.push_str(&format!("Waiting for an answer: loomfox approval answer {} \"…\"\n", item.n)),
        }
    }
    if !item.body.is_empty() {
        text.push_str(&format!("\n{}\n", shown_text(&item.body)));
    }
    text
}

/// How far your answer got, when it isn't all done, and the tries that came to nothing.
fn outcome_lines(item: &Approval) -> String {
    let mut text = String::new();
    if let Some(outcome) = &item.outcome {
        let sent = approval::outcome::sent_of(item).map(|(sent, all)| format!(" The message went to {sent} of {all}.")).unwrap_or_default();
        let line = match item.carried() {
            approval::Carried::Done => String::new(),
            approval::Carried::Doing => format!("Your answer is still being carried out.{sent}"),
            approval::Carried::Failed => format!("Your answer wasn't carried out to the end: {}{sent}", shown_text(&outcome.reason)),
            approval::Carried::Unknown | approval::Carried::CantCheck => approval::outcome::warning(item).unwrap_or_default(),
        };
        if !line.is_empty() {
            text.push_str(&format!("{line}\n"));
        }
        if item.can_retry() {
            text.push_str("To try again, open it in Loomfox.\n");
        }
    }
    for each in &item.tries {
        text.push_str(&format!("Tried {} at {}: {}\n", each.answer.label().to_lowercase(), one_line(&each.at), shown_text(&each.reason)));
    }
    text
}

/// A command request's whole call, from Loomfox's own record: the tool, every line of what it
/// runs (split on line feeds only, so a lone carriage return shows escaped), the folder (a line
/// of its own first when it isn't the run's) and the input's other fields.
fn command_call(ask: &approval::AccessRequest) -> String {
    let mut text = format!("Tool: {}\nRuns:\n", one_line(&ask.tool));
    for line in ask.target.split('\n') {
        text.push_str(&format!("    {}\n", one_line(line)));
    }
    if !ask.cwd.is_empty() {
        if !ask.cwd_usual {
            text.push_str("Warning: this is not the folder Loomfox started the run in.\n");
        }
        text.push_str(&format!("In: {}\n", one_line(&ask.cwd)));
    }
    if !ask.extra.is_empty() {
        text.push_str(&format!("Other fields: {}\n", one_line(&ask.extra)));
    }
    text
}

/// A command request as `approval show` prints it, every word from Loomfox's own `record` (the
/// bot's name too), with how to allow exactly this call when `code` may be printed.
fn describe_command(item: &Approval, record: &approval::command::CommandRecord) -> String {
    let mut text = format!("#{} {} [{}]\n", item.n, one_line(&record.title()), item.status.label());
    text.push_str(&format!("Kind: access (command)  Asked by: {}\n", one_line(&record.name)));
    if !record.summary.is_empty() {
        text.push_str(&format!("Summary: {}\n", shown_text(&record.summary)));
    }
    if let Some(ask) = &item.access {
        text.push_str(&command_call(ask));
    }
    text.push_str(&outcome_lines(item));
    if item.status != Status::Pending {
        return text;
    }
    text.push_str("Only you can allow or decline it, in Loomfox's Needs you.\n");
    text
}

/// `item` as a command request when Loomfox holds a record for it, whatever kind the company
/// folder (which the agent can write) says now, put through [`approval::command::shown`]; and
/// that record.
fn command_view(company: &Path, mut item: Approval) -> (Approval, Option<approval::command::CommandRecord>) {
    let record = approval::command::record(company, item.n);
    if record.is_some() && !approval::command::is_command(&item) {
        item.kind = Kind::Access;
        item.access = Some(approval::AccessRequest { kind: approval::AccessKind::Command, ..approval::AccessRequest::default() });
    }
    (approval::command::shown(company, item), record)
}

/// The channel an approval goes to: the one named (it must exist), else the one whose post
/// woke the asking session's run, if one did.
pub(crate) fn channel_or_runs(here: &Here, named: Option<String>, session: Option<&usage::Session>) -> Result<Option<String>> {
    if let Some(name) = named {
        let name = name.trim_start_matches('#').to_string();
        if loomfox_core::channel::get(&here.company.path, &name).is_none() {
            return Err(format!("No channel #{name}.").into());
        }
        return Ok(Some(name));
    }
    Ok(session.and_then(|session| loomfox_core::dispatch::for_session(&here.company, &session.file)).and_then(|run| run.channel))
}

/// Files a hire approval for `new` (made now as a pending fox, so the chart shows it waiting).
pub fn request_hire(
    here: &Here,
    session: &usage::Session,
    new: fox::NewFox,
    why: String,
    budget_usd: Option<u32>,
    channel: Option<String>,
) -> Result<Out> {
    let from = session.fox.clone().unwrap_or_default();
    if let Ok(asker) = here.fox(&from)
        && !asker.may_propose_foxes
    {
        return Err(format!("{} may not propose new bots (Permissions in its bot page).", asker.name).into());
    }
    if new.reports_to != fox::GOD {
        here.fox(&new.reports_to)?;
    }
    let trash = loomfox_core::project::trash_dir();
    let channel = channel_or_runs(here, channel, Some(session))?;
    let (filed, id) = approval::file_hire(&here.company.path, &new, &why, budget_usd, &from, channel, trash.as_deref())?;
    Ok(Out::new(
        format!(
            "Hiring needs the user's approval: filed approval #{} ({}). {} ({id}) waits until it is approved; \
             it can't take tasks before then.",
            filed.n, filed.title, new.name
        ),
        json!({ "approval": approval_json(here, &filed), "fox": id, "worker": id, "pending": true }),
    ))
}

/// Whether what only you may do can be asked for from here: outside every session, as far as can
/// be told ([`agent_session`] is None). On Windows, where the chain of parents isn't read, a
/// caller no session host places and no variable puts in a session may ask too: it is never you
/// there, but nothing it asks is done without your yes in the app.
pub fn may_ask() -> bool {
    if agent_session().is_none() {
        return true;
    }
    let claimed = ["LOOMFOX_SESSION", "LOOMFOX_FOX"].iter().any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()));
    cfg!(windows) && told().is_none() && !claimed
}

/// What only you may do (`act`), from the command line: outside every session it is asked in the
/// Loomfox app, and done once you choose Yes there, exactly as the app shows it
/// ([`loomfox_core::activity::ask_from_terminal`]). From a bot's session, a shell tab or anything
/// that can't be placed, refused with `refused` ([`refuse_agents`]), and nothing is written.
pub fn ask(here: &Here, act: loomfox_core::activity::TerminalAct, refused: &str) -> Result<Out> {
    if !may_ask() {
        refuse_agents(refused)?;
    }
    let asked = loomfox_core::activity::ask_from_terminal(&here.company.path, act)?;
    let tag = asked.ask.as_ref().map(|act| act.tag()).unwrap_or_default();
    Ok(Out::new(
        "Asked in the Loomfox app: open Needs you and choose Yes, do it. Nothing changes until you do.",
        json!({ "asked": asked.mv, "act": tag }),
    ))
}

/// Deciding is yours, in the app: from outside every session it is asked there ([`ask`]).
fn decide(here: &Here, key: &str, status: Status, note: Option<String>, reach: Option<loomfox_core::activity::Reach>, code: Option<&str>) -> Result<Out> {
    const REFUSED: &str = "Only you can decide approvals.";
    if !may_ask() {
        refuse_agents(REFUSED)?;
    }
    let item = approval::get(&here.company.path, key)?;
    if code.is_some() || approval::command::is_command(&item) || approval::command::record(&here.company.path, item.n).is_some() {
        return Err(Fail { message: "A command a bot asks to run is allowed or denied in the Loomfox app, where it is shown whole: open Needs you.".into(), code: 3 });
    }
    on_its_page(&item)?;
    let act = loomfox_core::activity::TerminalAct::Decide { n: item.n, status, note, reach };
    ask(here, act, REFUSED)
}

/// An approval that grants something is decided in the app on its own page, never asked from
/// here ([`loomfox_core::activity::asked_on_its_page`]).
fn on_its_page(item: &approval::Approval) -> Result<()> {
    if loomfox_core::activity::asked_on_its_page(item) {
        return Err(Fail { message: "This approval grants something (a hire, folder access, a browser step, a connector, a message, a simulator): decide it in the Loomfox app, on its page, where all of it shows.".into(), code: 3 });
    }
    Ok(())
}

/// Trying a cut-short answer again is yours too: asked in the app, which shows what is known.
fn retry(here: &Here, key: &str) -> Result<Out> {
    let item = approval::get(&here.company.path, key)?;
    if may_ask() {
        on_its_page(&item)?;
    }
    ask(here, loomfox_core::activity::TerminalAct::Retry { n: item.n }, "Only you can try an approval again.")
}


/// What a revoke took back, said exactly: the bots that lost their grant, and the folders whose
/// Claude Code trust Loomfox had written and removed. Codex is given a folder's trust on its
/// command line at each start, so it has no record to remove.
pub(crate) fn revoked_line(here: &Here, taken: &loomfox_core::folder_trust::Revoked) -> String {
    let bots = |ids: &[String]| approval::join_names(&ids.iter().map(|id| here.fox_name(id)).collect::<Vec<_>>());
    if taken.bots.is_empty() && taken.folders.is_empty() {
        return "Nothing was taken back.".to_string();
    }
    let mut parts = Vec::new();
    if !taken.bots.is_empty() {
        parts.push(format!("Removed folder access for {}.", bots(&taken.bots)));
    }
    for (folder, ids) in &taken.folders {
        let name = std::path::Path::new(folder).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| folder.clone());
        parts.push(format!("Took back Claude Code's trust of #{name} for {}.", bots(ids)));
    }
    parts.join(" ")
}

pub fn approval(global: &Global, command: ApprovalCommand) -> Result<Out> {
    let here = context::company(global)?;
    match command {
        ApprovalCommand::Request {
            kind,
            title,
            summary,
            on_approval,
            risks,
            files,
            decide_by,
            channel,
            project,
            task,
            from,
        } => {
            let kind = kind_of(kind);
            if kind == Kind::Hire {
                return Err("Ask for a new bot with `loomfox worker create --name … --role … --why …`; \
                            from a bot it files the hire approval."
                    .into());
            }
            // A bot asks as itself: from its own session, never for another.
            // Outside every session nothing says which bot asks: refused, as for an unknown caller.
            let session = agent_session().unwrap_or_else(unknown);
            let from = match (session.fox.clone(), from) {
                (Some(own), Some(named)) if own != named => {
                    return Err(Fail { message: format!("A bot asks as itself: this session is {own}'s."), code: 3 });
                },
                (Some(own), _) => own,
                // A session of yours asks for the bot it names.
                (None, Some(named)) if session.agent != "unknown" => named,
                (None, Some(_)) => {
                    return Err(Fail { message: "Loomfox can't tell who is asking: ask from a bot's own session in Loomfox.".into(), code: 3 });
                },
                (None, None) => return Err("Say who asks: --from WORKER (a bot's own session asks as its bot).".into()),
            };
            here.fox(&from)?;
            let channel = channel_or_runs(&here, channel, agent_session().as_ref())?;
            if let Some(project) = &project {
                here.project(project)?;
            }
            for file in &files {
                if !here.company.path.join(file).exists() {
                    return Err(format!("No file {file} in the company folder.").into());
                }
            }
            let made = approval::create(
                &here.company.path,
                &NewApproval {
                    kind,
                    title,
                    summary,
                    on_approval,
                    risks,
                    requested_by: from,
                    channel,
                    project,
                    task,
                    files,
                    decide_by,
                    ..NewApproval::default()
                },
            )?;
            Ok(Out::new(
                format!(
                    "Filed approval #{}: {}. The user sees it in Needs you; check with `loomfox approval show {}`.",
                    made.n, made.title, made.n
                ),
                approval_json(&here, &made),
            ))
        },
        ApprovalCommand::List { all } => {
            let now = time::now_secs();
            // Command requests as Loomfox's own record says, as the app shows them.
            let items: Vec<Approval> = approval::list(&here.company.path)
                .into_iter()
                .filter(|item| all || item.waiting(now))
                .map(|item| command_view(&here.company.path, item).0)
                .collect();
            let mut text = String::new();
            for item in &items {
                text.push_str(&format!(
                    "{:>4}  {:<18} {:<9} {:<44} {}\n",
                    format!("#{}", item.n),
                    item.status.label(),
                    item.kind.as_str(),
                    one_line(&item.title).chars().take(44).collect::<String>(),
                    one_line(&here.fox_name(&item.requested_by))
                ));
            }
            if items.is_empty() {
                text = if all { "No approvals yet.".into() } else { "Nothing is waiting for you.".into() };
            }
            Ok(Out::new(text, json!(items.iter().map(|item| approval_json(&here, item)).collect::<Vec<_>>())))
        },
        ApprovalCommand::Show { approval: key } => {
            // A command request shows what Loomfox's own record says it asks, as the app does.
            let (item, record) = command_view(&here.company.path, approval::get(&here.company.path, &key)?);
            // Its code is for the app's Allow alone: never printed here.
            let value = approval_json(&here, &item);
            Ok(Out::new(describe(&here, &item, record.as_ref()), value))
        },
        // Deciding is yours, in the app ([`ask`]): the command line can't tell you from a bot.
        ApprovalCommand::Approve { approval: key, note, all_folders, everyone, code } => {
            use loomfox_core::activity::Reach;
            let reach = if everyone { Some(Reach::Everyone) } else if all_folders { Some(Reach::AllFolders) } else { None };
            decide(&here, &key, Status::Approved, note, reach, code.as_deref())
        },
        ApprovalCommand::RequestChanges { approval: key, note } => decide(&here, &key, Status::ChangesRequested, Some(note), None, None),
        ApprovalCommand::Decline { approval: key, note } => decide(&here, &key, Status::Declined, note, None, None),
        ApprovalCommand::Retry { approval: key, yes: _ } => retry(&here, &key),
        ApprovalCommand::RevokeFolders { bot, folder } => {
            // Taking access back is safe from anywhere: it only ever gives less.
            let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
            let company = &here.company.path;
            let taken = match (&bot, &folder) {
                (Some(bot), Some(folder)) => {
                    let key = loomfox_core::folder_trust::folder_key(&std::path::absolute(folder).unwrap_or_else(|_| folder.into()));
                    loomfox_core::folder_trust::revoke_folder(company, bot, &key, &claude_json)?
                },
                (Some(bot), None) => loomfox_core::folder_trust::revoke_bot(company, bot, &claude_json)?,
                _ => loomfox_core::folder_trust::revoke_everyone(company, &claude_json)?,
            };
            let text = revoked_line(&here, &taken);
            Ok(Out::new(text, json!({ "revoked": taken.bots, "folders": taken.folders.iter().map(|(folder, bots)| json!({ "folder": folder, "bots": bots })).collect::<Vec<_>>() })))
        },
        ApprovalCommand::FolderAccess => {
            let company = &here.company.path;
            let everyone = loomfox_core::folder_trust::everyone_trusted(company);
            let bots: Vec<String> = here.company.foxes().into_iter().filter(|fox| fox.trust_folders && !fox.pending).map(|fox| fox.id).collect();
            let folders = loomfox_core::folder_trust::folder_grants(company);
            let mut text = String::new();
            if everyone {
                text.push_str("Every bot, in all channel folders\n");
            }
            for bot in &bots {
                text.push_str(&format!("{}, in all channel folders\n", here.fox_name(bot)));
            }
            for grant in &folders {
                text.push_str(&format!("{}, in {}\n", here.fox_name(&grant.bot), grant.folder));
            }
            if text.is_empty() {
                text = "No bot may work in a folder unasked.".to_string();
            }
            Ok(Out::new(text, json!({ "everyone": everyone, "bots": bots, "folders": folders.iter().map(|grant| json!({ "bot": grant.bot, "folder": grant.folder })).collect::<Vec<_>>() })))
        },
        ApprovalCommand::Answer { approval: key, text } => {
            let item = approval::get(&here.company.path, &key)?;
            let asked = item.open_question().cloned().ok_or_else(|| format!("Nothing was asked on approval #{} that waits for an answer.", item.n))?;
            let answered = approval::answer(&item, None, &text)?;
            // The question's mail is settled: it isn't typed in again.
            if let Some(mail) = asked.mail.as_deref().and_then(|id| loomfox_core::mail::find(&here.company.path, id)) {
                let _ = loomfox_core::mail::mark_answered(&mail);
            }
            Ok(Out::new(
                format!("Answered on approval #{}. The user sees your answer with it in Needs you; it still waits for their decision.", answered.n),
                approval_json(&here, &answered),
            ))
        },
        ApprovalCommand::Snooze { approval: key, until } => {
            let item = approval::get(&here.company.path, &key)?;
            if may_ask() {
                on_its_page(&item)?;
            }
            let until = until.unwrap_or_else(|| {
                time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(time::now_secs() + 86_400))
            });
            ask(&here, loomfox_core::activity::TerminalAct::Snooze { n: item.n, until }, "Only you can decide approvals.")
        },
    }
}

pub fn usage(global: &Global, month: Option<String>) -> Result<Out> {
    let here = context::company(global)?;
    let month = month.unwrap_or_else(usage::this_month);
    if month.len() != 7 || time::parse_rfc3339(&format!("{month}-01")).is_none() {
        return Err(format!("A month looks like 2026-12, not {month}.").into());
    }
    usage::Scanner::default().update(&here.company.path);
    let lines = usage::read_month(&here.company.path, &month);
    let foxes = here.foxes();
    let mut text = format!("{month}, API-equivalent dollars:\n");
    let mut rows = Vec::new();
    for fox in &foxes {
        let mine: Vec<&usage::Line> = lines.iter().filter(|line| line.fox.as_deref() == Some(&fox.id)).collect();
        let usd: f64 = mine.iter().filter_map(|line| line.usd).sum();
        let unpriced: u64 = mine.iter().filter(|line| line.usd.is_none()).map(|line| line.tokens()).sum();
        let budget = fox.budget.map(|budget| budget.limit as f64 / 100.0);
        text.push_str(&format!(
            "  {:<16} ${usd:>8.2}{}{}\n",
            fox.name,
            budget.map(|limit| format!(" of ${limit:.2}")).unwrap_or_default(),
            if unpriced > 0 { format!("  (+{unpriced} unpriced tokens)") } else { String::new() }
        ));
        rows.push(
            json!({ "fox": fox.id, "worker": fox.id, "usd": usd, "budget_usd": budget, "unpriced_tokens": unpriced }),
        );
    }
    Ok(Out::new(text, json!({ "month": month, "foxes": rows, "workers": rows, "lines": lines.len() })))
}

/// `loomfox connector …`: the connectors list, and a bot's ask for one of them.
pub fn connector(global: &Global, command: crate::cli::ConnectorCommand) -> Result<Out> {
    use loomfox_core::worker;
    let here = context::company(global)?;
    match command {
        crate::cli::ConnectorCommand::List => {
            let have: Vec<String> = worker::usable_connectors(&here.company.path).into_iter().map(|connector| connector.id).collect();
            let mut text = String::new();
            let mut items = Vec::new();
            for entry in worker::catalog() {
                let has = have.contains(&entry.id);
                text.push_str(&format!(
                    "{:<12} {:<12} {}{}\n",
                    entry.id,
                    entry.name,
                    entry.access.join(", "),
                    if has { "  (the company has it)" } else { "" }
                ));
                items.push(json!({ "id": entry.id, "name": entry.name, "access": entry.access, "company_has": has }));
            }
            Ok(Out::new(text, Value::Array(items)))
        },
        crate::cli::ConnectorCommand::Request { id, access, why, fox, channel } => {
            let entry = worker::entry(&id).ok_or_else(|| {
                let ids: Vec<&str> = worker::catalog().iter().map(|entry| entry.id.as_str()).collect();
                Fail::from(format!("{id} isn't in the connectors list: {}.", ids.join(", ")))
            })?;
            let session = agent_session();
            // A bot's session asks as its bot; a session of yours (or your own shell) asks as you,
            // for the bot it names. Either way it waits in Needs you: an agent never decides.
            let from = match session.as_ref() {
                Some(session) => match session.fox.clone().filter(|fox| !fox.is_empty()) {
                    Some(own) => own,
                    None if session.agent == "unknown" => {
                        return Err(Fail { message: "Loomfox can't tell who is asking: ask from a bot's own session in Loomfox.".into(), code: 3 });
                    },
                    None => fox::GOD.to_string(),
                },
                None => fox::GOD.to_string(),
            };
            let fox = match fox.as_deref() {
                Some(named) => here.fox(named)?,
                None if from == fox::GOD => {
                    return Err("Loomfox connectors go to bots; your own sessions keep your agent's own setup. Say which bot gets it: --for WORKER.".into());
                },
                None => here.fox(&from)?,
            };
            if worker::worker_connectors(&here.company.path, &fox.id).iter().any(|(connector, level)| connector.id == entry.id && *level == access) {
                return Err(format!("{} already has {} ({access}).", fox.name, entry.name).into());
            }
            let channel = channel_or_runs(&here, channel, session.as_ref())?;
            let made = approval::create(
                &here.company.path,
                &NewApproval {
                    kind: Kind::Connector,
                    title: format!("Connect {}", entry.name),
                    summary: why.trim().to_string(),
                    on_approval: format!("{} gets {} ({}).", fox.name, entry.name, access_words(&access)),
                    requested_by: from,
                    channel,
                    connector: Some(approval::ConnectorAsk { id: entry.id.clone(), fox: fox.id.clone(), access }),
                    ..NewApproval::default()
                },
            )?;
            Ok(Out::new(
                format!(
                    "Asked the user: approval #{} ({}). {} can use it once it is approved; check with `loomfox approval show {}`.",
                    made.n, made.title, fox.name, made.n
                ),
                approval_json(&here, &made),
            ))
        },
    }
}

/// An access level in words: "read only", "asks before changing", "read and write".
pub fn access_words(level: &str) -> &'static str {
    match level {
        "read" => "read only",
        "ask" => "asks before changing",
        _ => "read and write",
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    /// A session the host says a lent one started is lent, whatever bot it names.
    #[test]
    fn a_session_started_by_a_lent_one_is_lent() {
        assert!(super::lent(&json!({ "fox": "kit", "spawned_by": { "session": 5, "fox": "kit", "lent": true } })));
        assert!(super::lent(&json!({ "fox": "kit", "spawned_by": { "session": 1, "fox": "ren" } })));
        assert!(super::lent(&json!({ "fox": "kit", "spawned_by": { "unknown": true } })));
        assert!(!super::lent(&json!({ "fox": "kit", "spawned_by": { "session": 3, "fox": "kit" } })));
        assert!(!super::lent(&json!({ "fox": "kit" })));
    }
}
