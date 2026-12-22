//! `loomfox approval …` and `loomfox usage`: decisions foxes ask the user to make, and what their
//! sessions cost. The files are `loomfox_core::approval`'s and `loomfox_core::usage`'s.
//!
//! Deciding is for the user. A command run inside an agent's session (`LOOMFOX_SESSION` names a
//! session whose agent isn't a plain shell) is refused. This is a guard against an agent
//! approving its own request by mistake, not a security boundary: an agent that clears its
//! environment can get past it.

use std::path::Path;

use loomfox_core::approval::{self, Approval, Kind, NewApproval, Status};
use loomfox_core::{fox, time, usage};
use serde_json::{Value, json};

use crate::cli::{ApprovalCommand, ApprovalKindArg};
use crate::context::{self, Global, Here};
use crate::{Fail, Out, Result};

/// The agent session this command runs in, if any: its session record, read from
/// `LOOMFOX_SESSION`. A plain shell tab (your own terminal in Loomfox) is not an agent session.
pub fn agent_session() -> Option<usage::Session> {
    let path = std::env::var_os("LOOMFOX_SESSION").filter(|path| !path.is_empty())?;
    let path = Path::new(&path);
    match usage::read_session(path, "") {
        Some(session) if session.agent == "shell" => None,
        Some(mut session) => {
            if let Ok(fox) = std::env::var("LOOMFOX_FOX")
                && !fox.is_empty()
            {
                session.fox = Some(fox);
            }
            Some(session)
        },
        // A session file that can't be read: assume an agent, so nothing is decided for you.
        None => Some(usage::Session {
            fox: std::env::var("LOOMFOX_FOX").ok().filter(|fox| !fox.is_empty()),
            agent: "unknown".into(),
            ..usage::Session::default()
        }),
    }
}

/// Fails with `message` inside an agent session.
pub fn refuse_agents(message: &str) -> Result<()> {
    match agent_session() {
        Some(_) => Err(Fail { message: message.into(), code: 3 }),
        None => Ok(()),
    }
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
fn describe(here: &Here, item: &Approval, record: Option<&approval::command::CommandRecord>, code: bool) -> String {
    if let Some(record) = record {
        return describe_command(item, record, code);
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
            let yes = if item.carried() == approval::Carried::Failed { "" } else { " --yes" };
            text.push_str(&format!("To try again: loomfox approval retry {}{yes}\n", item.n));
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
fn describe_command(item: &Approval, record: &approval::command::CommandRecord, code: bool) -> String {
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
    match (code, record.code.is_empty()) {
        (true, false) => text.push_str(&format!("To allow this call once: loomfox approval approve {} --code {}\n", item.n, record.code)),
        (_, true) => text.push_str(&format!("Allow it in Loomfox's Needs you, or decline it: loomfox approval decline {}\n", item.n)),
        (false, false) => text.push_str("Only you can allow it: run `loomfox approval show` yourself for its code.\n"),
    }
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

/// "Approve" in the past tense, for the message.
fn decided_word(status: Status) -> &'static str {
    match status {
        Status::Approved => "approved",
        Status::ChangesRequested => "asked for changes on",
        Status::Declined => "declined",
        _ => "updated",
    }
}

fn decide(here: &Here, key: &str, status: Status, note: Option<String>, level: Level, code: Option<&str>) -> Result<Out> {
    refuse_agents("Only you can decide approvals.")?;
    let item = approval::get(&here.company.path, key)?;
    // A command a bot's agent asks to run: its hook waits for this answer, never a folder grant.
    // Told apart by Loomfox's own record too, as the agent can rewrite the item's kind.
    if approval::command::is_command(&item) || approval::command::record(&here.company.path, item.n).is_some() {
        return command(here, &item, status, level, code);
    }
    if item.kind == approval::Kind::Access {
        return access(here, &item, status, level);
    }
    let trash = loomfox_core::project::trash_dir();
    let answered = loomfox_core::decided::answer(&here.company, &item, status, note.as_deref(), trash.as_deref(), &crate::agent::live_session_files())?;
    let text = format!("You {} #{} {}.", decided_word(status), item.n, item.title);
    carried(here, answered, text)
}

/// Does what is left of your answer to `key`, when it was cut short. How far one got isn't always
/// known: then it says what is, and goes on only with `yes`.
fn retry(here: &Here, key: &str, yes: bool) -> Result<Out> {
    refuse_agents("Only you can try an approval again.")?;
    let item = approval::get(&here.company.path, key)?;
    if !yes
        && item.can_retry()
        && let Some(warning) = approval::outcome::warning(&item)
    {
        return Err(format!("{warning} To try again: loomfox approval retry {} --yes", item.n).into());
    }
    let trash = loomfox_core::project::trash_dir();
    let answered = loomfox_core::decided::retry(&here.company, &item, yes, trash.as_deref(), &crate::agent::live_session_files())?;
    let text = format!("Tried again: you {} #{} {}.", decided_word(item.status), item.n, item.title);
    carried(here, answered, text)
}

/// Starts what your answer leaves to start, and says what came of it.
fn carried(here: &Here, answered: loomfox_core::decided::Answered, mut text: String) -> Result<Out> {
    let loomfox_core::decided::Answered { follow, sent } = answered;
    let status = follow.approval.status;
    if let Some(n) = sent {
        text.push_str(&format!(" The message went to {n} running session{}.", if n == 1 { "" } else { "s" }));
    }
    // What follows it, as from the app: an approved step becomes its assignee's task and they
    // start; the one who asked is told (and woken) when there is something to tell.
    let dir = loomfox_host::dir();
    let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
    let host = || dir.as_deref().ok_or_else(|| "Loomfox's host folder can't be found".to_string()).and_then(loomfox_host::summon::host_in);
    let (decided, started) = loomfox_host::decided::start(host, dir.as_deref(), &claude_json, &here.company, follow, |worker| {
        loomfox_host::summon::agent_for(&here.globe, &here.company, worker)
    });
    if let (Some(linked), Some(assignee)) = (&decided.task, &decided.assignee) {
        let who = here.fox_name(&decided.requested_by);
        text.push_str(&format!(" {who} made {linked} and gave it to {}.", here.fox_name(assignee)));
    }
    if let Some(told) = &decided.told {
        text.push_str(&format!(" {} was told.", here.fox_name(told)));
    }
    if let Some(why) = &decided.not_started {
        text.push_str(&format!(" Nothing started: {why}."));
    }
    if let (Status::Approved, Some(hire)) = (status, &decided.hire) {
        text.push_str(&format!(" {} ({}) is hired.", hire.name, hire.fox));
    }
    let mut value = approval_json(here, &decided);
    value["started"] = json!({ "work": started.work, "wake": started.wake });
    Ok(Out::new(text, value))
}

/// A command request (Claude Code's permission prompt, bridged by `loomfox hook`): approve is
/// Allow once, decline is Deny. The waiting hook reads the answer and lets the call run, or tells
/// the agent no. Allow needs `--code`, the random code `approval show N` printed with the whole
/// call, kept only in Loomfox's own record of it: the agent can't work it out from its call.
/// `answer_command` then allows the call in that record, and only that one.
fn command(here: &Here, item: &Approval, status: Status, level: Level, code: Option<&str>) -> Result<Out> {
    use approval::CommandAnswer;
    let company = &here.company.path;
    let record = approval::command::record(company, item.n);
    let (answer, hash) = match status {
        Status::Approved if level != Level::Folder => {
            return Err("--all-folders and --everyone are for folder requests. A command is allowed once.".into());
        },
        Status::Approved => {
            let Some(record) = record.as_ref().filter(|record| !record.code.is_empty()) else {
                return Err(format!("Loomfox can't allow #{} from here. Allow it in Needs you, or decline it.", item.n).into());
            };
            match code.map(str::trim).filter(|code| !code.is_empty()) {
                Some(code) if code == record.code => (CommandAnswer::Once, record.hash.clone()),
                Some(_) => return Err(format!("That isn't #{n}'s code. Read the call again with `loomfox approval show {n}`.", n = item.n).into()),
                None => {
                    return Err(format!(
                        "#{n} asks to run a command. Read the whole call with `loomfox approval show {n}`, then allow it with the --code it prints.",
                        n = item.n
                    )
                    .into());
                },
            }
        },
        Status::Declined => (CommandAnswer::Deny, String::new()),
        _ => return Err("A command request is answered with approve (allow once) or decline.".into()),
    };
    let decided = approval::answer_command(company, item.n, answer, &hash)?;
    let (shown, _) = command_view(company, decided);
    let name = record.as_ref().map(|record| record.title()).unwrap_or_else(|| shown.title.clone());
    let text = match status {
        Status::Approved => format!("You allowed #{} once: {}.", shown.n, one_line(&name)),
        _ => format!("You declined #{} {}. The bot was told no.", shown.n, one_line(&name)),
    };
    Ok(Out::new(text, approval_json(here, &shown)))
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

/// How wide an Allow on a folder request reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    /// The bots waiting, in the folder the request names (what Allow does unless you ask for more).
    Folder,
    /// The bots waiting, in all the company's channel folders (`--all-folders`).
    AllFolders,
    /// Every bot of the company, now and later (`--everyone`).
    Everyone,
}

/// Who an Allow on `item` lets in, and where: wider than the request asked for only when it is
/// asked for.
fn folder_scope(item: &approval::Approval, level: Level) -> loomfox_host::summon::Scope {
    use loomfox_host::summon::Scope;
    let waiting = || item.access.as_ref().map(|ask| ask.waiters().into_iter().map(|waiter| waiter.fox).collect()).unwrap_or_default();
    match level {
        Level::Folder => Scope::Folder(waiting()),
        Level::AllFolders => Scope::Bots(waiting()),
        Level::Everyone => Scope::Everyone,
    }
}

/// An access request: approve is Allow (the folder is granted and the bot woken again for
/// what it was called for), decline is Not now.
fn access(here: &Here, item: &approval::Approval, status: Status, level: Level) -> Result<Out> {
    let who: Vec<String> = item.access.as_ref().map(|ask| ask.waiters().iter().map(|waiter| here.fox_name(&waiter.fox)).collect()).unwrap_or_default();
    let name = approval::join_names(&who);
    match status {
        Status::Approved => {
            let dir = loomfox_host::dir();
            let claude_json = loomfox_core::folder_trust::user_claude_json().ok_or("No home folder.")?;
            let host = || dir.as_deref().ok_or_else(|| "Loomfox's host folder can't be found".to_string()).and_then(loomfox_host::summon::host_in);
            let answered = loomfox_host::summon::allow_folder(host, &here.globe, &here.company, item, &claude_json, &folder_scope(item, level))?;
            let mut text = format!("You allowed #{} {}.", item.n, item.title);
            for (fox, woken) in &answered.each {
                match woken {
                    loomfox_host::summon::Woken::Started(n) => text.push_str(&format!(" {} started again (run {n}).", here.fox_name(fox))),
                    loomfox_host::summon::Woken::Waiting(why) => text.push_str(&format!(" {why}")),
                }
            }
            let decided = approval::get(&here.company.path, &item.n.to_string())?;
            Ok(Out::new(text, approval_json(here, &decided)))
        },
        Status::Declined => {
            let decided = approval::access_not_now(item)?;
            Ok(Out::new(format!("Not now: #{} {}. {name} {} for access.", item.n, item.title, if who.len() > 1 { "wait" } else { "waits" }), approval_json(here, &decided)))
        },
        _ => Err("An access request is answered with approve (Allow) or decline (Not now).".into()),
    }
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
            let from = from
                .or_else(|| agent_session().and_then(|session| session.fox))
                .or_else(|| std::env::var("LOOMFOX_FOX").ok().filter(|fox| !fox.is_empty()))
                .ok_or("Say who asks: --from WORKER (a session running as a bot gets it from LOOMFOX_FOX).")?;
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
            // Its code is for you: never printed in an agent's session.
            let code = agent_session().is_none();
            let mut value = approval_json(&here, &item);
            if let Some(record) = record.as_ref().filter(|record| code && item.status == Status::Pending && !record.code.is_empty()) {
                value["code"] = json!(record.code);
            }
            Ok(Out::new(describe(&here, &item, record.as_ref(), code), value))
        },
        ApprovalCommand::Approve { approval: key, note, all_folders, everyone, code } => {
            let level = if everyone { Level::Everyone } else if all_folders { Level::AllFolders } else { Level::Folder };
            decide(&here, &key, Status::Approved, note, level, code.as_deref())
        },
        ApprovalCommand::RequestChanges { approval: key, note } => {
            decide(&here, &key, Status::ChangesRequested, Some(note), Level::Folder, None)
        },
        ApprovalCommand::Decline { approval: key, note } => decide(&here, &key, Status::Declined, note, Level::Folder, None),
        ApprovalCommand::Retry { approval: key, yes } => retry(&here, &key, yes),
        ApprovalCommand::RevokeFolders { bot, folder } => {
            refuse_agents("Only you can take back folder access.")?;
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
            refuse_agents("Only you can decide approvals.")?;
            let item = approval::get(&here.company.path, &key)?;
            let until = until.unwrap_or_else(|| {
                time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(time::now_secs() + 86_400))
            });
            let snoozed = approval::snooze(&item, &until)?;
            Ok(Out::new(format!("Snoozed #{} until {until}.", snoozed.n), approval_json(&here, &snoozed)))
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
                        return Err(Fail { message: "Loomfox can't read this session's file, so it can't tell who asks.".into(), code: 3 });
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
