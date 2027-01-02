//! The orchestration verbs on top of [`crate::mail`] and [`crate::dispatch`]: who a handle
//! means, and `send`, `ask`, `reply` and `done`. The model (handles, the reply id, done reports
//! moving work to review, a done dependency unblocking) follows Orca's orchestration skill.

use crate::approval::Approval;
use crate::platform::RealPath;
use std::path::{Path, PathBuf};

use crate::dispatch::{self, Run};
use crate::fox::GOD;
use crate::mail::{self, Mailbox, Kind, Mail, NewMail};
use crate::task::TaskStatus;
use crate::{Company, Project};

/// What is running: the session files of live host sessions.
pub type Live<'a> = &'a [PathBuf];

/// Whether `run` is still going: not done, and its session is running.
pub fn is_live(run: &Run, live: Live) -> bool {
    let file = run.session_file.real_path().unwrap_or_else(|_| run.session_file.clone());
    run.ended.is_none() && live.iter().any(|live| *live == run.session_file || live.real_path().is_ok_and(|live| live == file))
}

fn live_runs(company: &Company, live: Live) -> Vec<Run> {
    dispatch::list(company).into_iter().filter(|run| is_live(run, live)).collect()
}

/// Who is sending: a dispatch (from `LOOMFOX_SESSION`), an agent session that isn't one, or you.
pub enum Sender {
    Run(Box<Run>),
    /// An agent session Loomfox has no dispatch for (a foreign or unreadable `LOOMFOX_SESSION`):
    /// never you, and it can reach only you without your approval.
    Unregistered,
    You,
}

/// The handle an unregistered agent's mail and approvals carry.
pub const UNREGISTERED_HANDLE: &str = "agent:unregistered";

/// The name an unregistered agent's mail carries.
pub const UNREGISTERED: &str = "agent (unregistered)";

/// The most messages an agent sends in a minute before the rest wait for your approval.
pub const RATE_PER_MINUTE: usize = 20;

impl Sender {
    pub(crate) fn handle(&self) -> String {
        match self {
            Sender::Run(run) => run.handle(),
            Sender::Unregistered => UNREGISTERED_HANDLE.into(),
            Sender::You => GOD.into(),
        }
    }

    pub fn name(&self, company: &Company) -> String {
        match self {
            // As every bot is shown: a bot that renamed itself "You", or after another, isn't.
            Sender::Run(run) => match &run.worker {
                Some(worker) => crate::fox::shown_name(&company.path, worker),
                None if run.is_yours() => format!("You · session {}", run.n),
                None => format!("Your session {}", run.n),
            },
            Sender::Unregistered => UNREGISTERED.into(),
            Sender::You => "You".into(),
        }
    }

    fn run(&self) -> Option<&Run> {
        match self {
            Sender::Run(run) => Some(&**run),
            Sender::Unregistered | Sender::You => None,
        }
    }

    fn is_agent(&self) -> bool {
        !matches!(self, Sender::You)
    }
}

/// Resolves a handle to mailboxes: `dispatch:<n>`, `worker:<id>`, `you` (or `user`, or the stored
/// id `GOD`), `@all` (the live dispatches under the sender's goal), `@project:<id>`, `@company`
/// (every live dispatch).
/// Whether the sender may reach them without your approval is [`needs_approval`]'s call.
pub fn route(company: &Company, sender: &Sender, to: &str, live: Live) -> Result<Vec<Mailbox>, String> {
    let to = to.trim();
    let others = |runs: Vec<Run>| -> Vec<Mailbox> {
        runs.into_iter().filter(|run| sender.run().is_none_or(|me| me.n != run.n)).map(|run| Mailbox::Dispatch(run.n)).collect()
    };
    let boxes = if [GOD, "you", "user"].iter().any(|alias| to.eq_ignore_ascii_case(alias)) {
        vec![Mailbox::God]
    } else if let Some(n) = to.strip_prefix("dispatch:") {
        let n: u32 = n.trim().parse().map_err(|_| format!("\"{to}\" isn't a dispatch number."))?;
        let run = dispatch::get(company, n).ok_or_else(|| format!("There is no dispatch {n} in {}.", company.name))?;
        match (&run.ended, &run.worker) {
            // A run that is over reads no mail: it goes where its waiting mail went
            // ([`crate::run_end::hand_back`]), its worker's live run or its next one.
            (Some(_), Some(worker)) => return route(company, sender, &format!("worker:{worker}"), live),
            _ => vec![Mailbox::Dispatch(n)],
        }
    } else if let Some(id) = to.strip_prefix("worker:") {
        let id = id.trim();
        if !company.foxes().iter().any(|fox| fox.id == id) {
            return Err(format!("There is no bot \"{id}\" in {}.", company.name));
        }
        let runs: Vec<Run> = live_runs(company, live).into_iter().filter(|run| run.worker.as_deref() == Some(id)).collect();
        // None of its runs is live: held for its next one.
        if runs.is_empty() { vec![Mailbox::Worker(id.to_string())] } else { runs.into_iter().map(|run| Mailbox::Dispatch(run.n)).collect() }
    } else if to == "@all" {
        let goal = sender.run().and_then(|run| run.goal).ok_or("@all means the sessions under your goal, and you have none; use @project:<id> or @company.")?;
        others(live_runs(company, live).into_iter().filter(|run| run.goal == Some(goal)).collect())
    } else if let Some(project) = to.strip_prefix("@project:") {
        let project = project.trim();
        if !company.projects().iter().any(|item| item.id == project) {
            return Err(format!("There is no project \"{project}\" in {}.", company.name));
        }
        others(live_runs(company, live).into_iter().filter(|run| run.project == project).collect())
    } else if to == "@company" {
        others(live_runs(company, live))
    } else if let Some(name) = to.strip_prefix(crate::channel::MEMBERS) {
        let me = sender.run().and_then(|run| run.worker.as_deref());
        crate::channel::member_boxes(company, name.trim(), me, live)?
    } else {
        return Err(format!(
            "\"{to}\" isn't someone to send to: use dispatch:<n>, worker:<id>, you, @all, @project:<id> or @company."
        ));
    };
    Ok(boxes)
}

/// The workers `run` answers to: whoever handed it the work, then its worker's `reports_to`
/// chain up to you.
fn line_of(company: &Company, run: &Run) -> Vec<String> {
    let foxes = company.foxes();
    let mut line: Vec<String> = run.by.iter().filter(|id| *id != GOD).cloned().collect();
    let mut next = run.worker.as_ref().and_then(|id| foxes.iter().find(|fox| fox.id == *id)).map(|fox| fox.reports_to.clone());
    while let Some(id) = next.filter(|id| id != GOD && !id.is_empty() && !line.contains(id) && run.worker.as_ref() != Some(id)) {
        next = foxes.iter().find(|fox| fox.id == id).map(|fox| fox.reports_to.clone());
        line.push(id);
    }
    line
}

/// Why a message from `sender` to `boxes` has to wait for your approval, if it does. You never
/// wait. An unregistered agent reaches only you freely. A dispatch freely reaches you, the
/// sessions under its own goal, and the workers it answers to ([`line_of`]); a session of yours
/// ([`Run::is_yours`]) stands where you stand and reaches every bot and session. Anything past
/// that, more than [`RATE_PER_MINUTE`] messages a minute, or every session at once (`@company`,
/// a channel's members) waits, for a session of yours too. `free` is a mailbox it may reach
/// anyway (a reply's original sender).
pub fn needs_approval(company: &Company, sender: &Sender, to: &str, boxes: &[Mailbox], free: Option<&Mailbox>) -> Option<String> {
    let outside = |mailbox: &&Mailbox| -> bool {
        if **mailbox == Mailbox::God || Some(*mailbox) == free {
            return false;
        }
        let Some(me) = sender.run() else { return true };
        if me.is_yours() {
            return false;
        }
        let line = line_of(company, me);
        match mailbox {
            Mailbox::God => false,
            Mailbox::Worker(id) => !line.contains(id),
            Mailbox::Dispatch(n) => match dispatch::get(company, *n) {
                Some(run) => {
                    let same_goal = me.goal.is_some() && run.goal == me.goal;
                    let up_the_line = run.worker.as_ref().is_some_and(|worker| line.contains(worker));
                    !(same_goal || up_the_line)
                },
                None => true,
            },
        }
    };
    match sender {
        Sender::You => None,
        Sender::Unregistered => boxes
            .iter()
            .any(|mailbox| outside(&mailbox))
            .then(|| "It comes from an agent session Loomfox has no record of, so it can only reach you on its own.".into()),
        Sender::Run(me) => {
            if to == "@company" {
                return Some(format!("{} wants to message every running session.", sender.name(company)));
            }
            if let Some(channel) = to.strip_prefix(crate::channel::MEMBERS) {
                return Some(format!("{} wants to call everyone in #{channel}.", sender.name(company)));
            }
            if mail::sent_since(&company.path, &me.handle(), 60) + boxes.len() > RATE_PER_MINUTE {
                return Some(format!("{} has sent more than {RATE_PER_MINUTE} messages in the last minute.", sender.name(company)));
            }
            boxes.iter().any(|mailbox| outside(&mailbox)).then(|| {
                format!("It reaches sessions outside {}'s goal and the people it answers to.", sender.name(company))
            })
        },
    }
}

/// The sender's name as people see it.
pub fn sender_name(company: &Company, sender: &Sender) -> String {
    sender.name(company)
}

/// What a send did.
#[derive(Debug)]
pub enum Sent {
    Posted(Vec<(Mailbox, Mail)>),
    /// Filed as approval `n`; sent once you approve.
    Approval(u32),
}

pub struct Message<'a> {
    pub to: &'a str,
    pub kind: Kind,
    pub subject: String,
    pub body: String,
    pub reply_to: Option<String>,
    pub task: Option<String>,
    pub interrupt: bool,
    /// Which of your conversations it belongs to ([`crate::turn`]).
    pub about: Option<String>,
}

/// Who a message's `to` names, in words: a bot's name for `worker:theo` or a run of that bot
/// (`dispatch:5`), "everyone" for `@company`, "you" for you; else as written.
pub fn to_words(company: &Company, to: &str) -> String {
    let to = to.trim();
    let name = |id: &str| company.foxes().into_iter().find(|fox| fox.id == id).map(|fox| fox.name);
    if to == "@company" {
        return "everyone".into();
    }
    if to == "you" || to == crate::fox::GOD {
        return "you".into();
    }
    if let Some(id) = to.strip_prefix("worker:") {
        return name(id).unwrap_or_else(|| id.to_string());
    }
    if let Some(n) = to.strip_prefix("dispatch:").and_then(|n| n.parse::<u32>().ok()) {
        return crate::dispatch::get(company, n).and_then(|run| run.worker).and_then(|id| name(&id)).unwrap_or_else(|| format!("run #{n}"));
    }
    to.strip_prefix('@').and_then(name).unwrap_or_else(|| to.to_string())
}

/// A message's subject as people read it: a design named by its id (`design-2`) by its name.
pub fn plain_subject(company: &Company, subject: &str) -> String {
    let mut designs = crate::design::list(&company.path);
    // Longest id first, so `design-2` never takes part of `design-22`.
    designs.sort_by_key(|design| std::cmp::Reverse(design.id.len()));
    let mut out = subject.to_string();
    for design in designs.iter().filter(|design| !design.name.is_empty()) {
        let mut at = 0;
        while let Some(found) = out[at..].find(&design.id) {
            let start = at + found;
            let end = start + design.id.len();
            let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_');
            if word(out[..start].chars().next_back()) || word(out[end..].chars().next()) {
                at = end;
                continue;
            }
            let name = format!("“{}”", design.name);
            out.replace_range(start..end, &name);
            at = start + name.len();
        }
    }
    out
}

pub fn send(company: &Company, sender: &Sender, message: Message, live: Live) -> Result<Sent, String> {
    send_to(company, sender, message, live, None, None)
}

/// [`send`], once for `what` ([`mail::post_once`]).
pub fn send_once(company: &Company, sender: &Sender, message: Message, live: Live, what: &str) -> Result<Sent, String> {
    send_to(company, sender, message, live, None, Some(what))
}

fn send_to(company: &Company, sender: &Sender, message: Message, live: Live, free: Option<&Mailbox>, once: Option<&str>) -> Result<Sent, String> {
    let boxes = route(company, sender, message.to, live)?;
    if boxes.is_empty() {
        return Err(format!("Nobody running matches {}.", message.to));
    }
    if sender.is_agent() && message.interrupt && boxes.len() > 1 {
        return Err(format!("An agent can interrupt one session at a time, and {} means {}.", message.to, boxes.len()));
    }
    if let Some(why) = needs_approval(company, sender, message.to.trim(), &boxes, free) {
        let everyone = message.to.trim() == "@company";
        let who = if everyone { "everyone".to_string() } else { message.to.trim().to_string() };
        let who = if everyone { who } else { to_words(company, &who) };
        let approval = crate::approval::create(
            &company.path,
            &crate::approval::NewApproval {
                kind: crate::approval::Kind::Decision,
                title: format!("Message {who}: {}", if message.subject.is_empty() { "(no subject)".to_string() } else { plain_subject(company, &message.subject) }),
                summary: why,
                on_approval: if everyone {
                    "The message goes to every running session.".into()
                } else {
                    format!("The message goes to {}.", boxes.iter().map(Mailbox::handle).collect::<Vec<_>>().join(", "))
                },
                risks: "Each session stops to read it at the end of its turn.".into(),
                // Never you for an agent: its worker, else its own handle (see
                // `approval::requester_words`).
                requested_by: match sender {
                    Sender::Run(run) => run.worker.clone().unwrap_or_else(|| run.handle()),
                    Sender::Unregistered | Sender::You => sender.handle(),
                },
                channel: None,
                project: sender.run().map(|run| run.project.clone()).filter(|project| !project.is_empty()),
                task: message.task.clone(),
                mail: Some(crate::approval::HeldMail {
                    from: sender.handle(),
                    from_name: sender.name(company),
                    subject: message.subject,
                    body: message.body,
                    to: message.to.trim().to_string(),
                    boxes: if everyone { Vec::new() } else { boxes.iter().map(Mailbox::handle).collect() },
                    kind: Some(message.kind),
                    task: message.task,
                    reply_to: message.reply_to,
                }),
                ..Default::default()
            },
        )?;
        return Ok(Sent::Approval(approval.n));
    }
    let mut posted = Vec::new();
    for mailbox in boxes {
        let new = NewMail {
            from: sender.handle(),
            from_name: sender.name(company),
            to: message.to.to_string(),
            kind: message.kind,
            subject: message.subject.clone(),
            body: message.body.clone(),
            reply_to: message.reply_to.clone(),
            task: message.task.clone(),
            interrupt: message.interrupt,
            about: message.about.clone(),
        };
        let mail = match once {
            Some(what) => mail::post_once(&company.path, &mailbox, new, what)?,
            None => mail::post(&company.path, &mailbox, new)?,
        };
        if let Mailbox::Dispatch(n) = &mailbox {
            crate::run_end::posted(company, *n);
        }
        posted.push((mailbox, mail));
    }
    Ok(Sent::Posted(posted))
}

/// Sends the held message of approval `item`, being carried out ([`crate::approval::outcome`]): to
/// the mailboxes it was sent to, or (for `@company`) to every live session but its sender's. Who
/// it goes to and who has it is kept on the approval as it goes, and a mailbox that has it doesn't
/// get it again. Returns the approval as it now is, or as it was left and why.
pub fn send_held(company: &Company, item: &Approval, live: Live) -> Result<Approval, (Box<Approval>, String)> {
    let mut item = item.clone();
    let Some(held) = item.mail.clone() else { return Ok(item) };
    let from_run = held.from.strip_prefix("dispatch:").and_then(|n| n.parse::<u32>().ok());
    // Known from a try before this one: the same ones, whoever runs by now.
    let known = item.outcome.as_ref().map(|outcome| outcome.to.clone()).unwrap_or_default();
    let boxes: Vec<String> = if !known.is_empty() {
        known
    } else if held.boxes.is_empty() {
        live_runs(company, live).into_iter().filter(|run| Some(run.n) != from_run).map(|run| Mailbox::Dispatch(run.n).handle()).collect()
    } else {
        held.boxes.clone()
    };
    let to = if held.to.is_empty() { "@company".to_string() } else { held.to.clone() };
    let step = |item: &mut Approval| -> Result<(), String> {
        *item = crate::approval::outcome::goes_to(item, &boxes)?;
        for mailbox in boxes.iter().filter_map(|handle| Mailbox::parse(handle)) {
            let handle = mailbox.handle();
            if item.outcome.as_ref().is_some_and(|outcome| outcome.sent.contains(&handle)) {
                continue;
            }
            let new = NewMail {
                from: held.from.clone(),
                from_name: held.from_name.clone(),
                to: to.clone(),
                kind: held.kind.unwrap_or(Kind::Message),
                subject: held.subject.clone(),
                body: held.body.clone(),
                reply_to: held.reply_to.clone(),
                task: held.task.clone(),
                interrupt: false,
                about: None,
            };
            mail::post_once(&company.path, &mailbox, new, &format!("held {}", item.key()))?;
            crate::approval::outcome::stop_here("held-sent");
            *item = crate::approval::outcome::sent_to(item, &handle)?;
        }
        Ok(())
    };
    match step(&mut item) {
        Ok(()) => Ok(item),
        Err(why) => Err((Box::new(item), why)),
    }
}

/// Who a question or report from `run` goes to: whoever handed the work out, if one of its runs
/// is live; else up `reports_to` until someone is; else you.
pub fn upward(company: &Company, run: &Run, live: Live) -> String {
    let foxes = company.foxes();
    let mut next = run.by.clone().or_else(|| run.worker.as_ref().and_then(|id| foxes.iter().find(|fox| fox.id == *id)).map(|fox| fox.reports_to.clone()));
    let mut seen = Vec::new();
    while let Some(id) = next.filter(|id| id != GOD && !id.is_empty() && !seen.contains(id)) {
        if live_runs(company, live).iter().any(|other| other.worker.as_deref() == Some(id.as_str()) && other.n != run.n) {
            return format!("worker:{id}");
        }
        next = foxes.iter().find(|fox| fox.id == id).map(|fox| fox.reports_to.clone());
        seen.push(id);
    }
    GOD.into()
}

pub fn ask(company: &Company, run: &Run, subject: String, body: String, live: Live) -> Result<Sent, String> {
    let to = upward(company, run, live);
    send(
        company,
        &Sender::Run(Box::new(run.clone())),
        Message { to: &to, kind: Kind::Question, subject, body, reply_to: None, task: run.task.clone(), interrupt: false, about: None },
        live,
    )
}

/// Answers message `id`: back to its sender (its run if still live, else its worker's next run,
/// else you). A dispatch answering a message delivered to its own mailbox needs no approval for
/// that one answer, wherever the asker is; a second answer, or any other message, follows the
/// usual rule ([`needs_approval`]).
pub fn reply(company: &Company, sender: &Sender, id: &str, body: String, live: Live) -> Result<Sent, String> {
    let original = mail::find(&company.path, id).ok_or_else(|| format!("There is no message {id}."))?;
    if original.from == crate::channel::UNVERIFIED {
        return Err(format!("Message {id} is an unverified note: Loomfox can't tell who wrote it, so a reply has nowhere to go. To write to the user, use `loomfox send --to you`."));
    }
    let to = match original.from.strip_prefix("dispatch:").and_then(|n| n.parse::<u32>().ok()) {
        Some(n) => match dispatch::get(company, n) {
            Some(run) if is_live(&run, live) => run.handle(),
            Some(Run { worker: Some(worker), .. }) => format!("worker:{worker}"),
            _ => GOD.into(),
        },
        None => original.from.clone(),
    };
    let subject = if original.subject.is_empty() || original.subject.starts_with("Re: ") {
        original.subject.clone()
    } else {
        format!("Re: {}", original.subject)
    };
    let mine = sender.run().is_some_and(|me| {
        mail::is_in(&company.path, &original, &Mailbox::Dispatch(me.n))
            || me.worker.as_ref().is_some_and(|worker| mail::is_in(&company.path, &original, &Mailbox::Worker(worker.clone())))
    });
    let free = (mine && !original.answered).then(|| Mailbox::parse(&to)).flatten();
    // Yours goes on with what its run was started for.
    let about = to.strip_prefix("dispatch:").filter(|_| matches!(sender, Sender::You)).and_then(|n| dispatch::get(company, n.parse().ok()?));
    let about = about.map(|run| crate::turn::of(&company.path, &run).home);
    let message = Message { to: &to, kind: Kind::Reply, subject, body, reply_to: Some(original.id.clone()), task: original.task.clone(), interrupt: false, about };
    let sent = send_to(company, sender, message, live, free.as_ref(), None)?;
    if free.is_some() && matches!(sent, Sent::Posted(_)) {
        mail::mark_answered(&original)?;
    }
    // Your answer settles the question: it leaves what waits on you.
    if matches!(sender, Sender::You) && matches!(sent, Sent::Posted(_)) && mail::is_in(&company.path, &original, &Mailbox::God) {
        mail::mark_read(&original);
    }
    // A bot's plain reply to a question you asked on an approval is its answer: kept with the
    // approval (whose Needs you item shows it), not left as a message of its own.
    if let Sent::Posted(posted) = &sent
        && to == GOD
    {
        let approvals = crate::approval::list(&company.path);
        let asked = approvals.iter().find_map(|item| {
            let ix = item.questions.iter().position(|question| question.mail.as_deref() == Some(original.id.as_str()))?;
            Some((item, ix))
        });
        if let Some((item, ix)) = asked
            && item.questions[ix].answer.is_none()
            && crate::approval::answer(item, Some(ix), &body_of(posted)).is_ok()
        {
            for (mailbox, mail) in posted {
                if *mailbox == Mailbox::God {
                    mail::mark_read(mail);
                }
            }
        }
    }
    Ok(sent)
}

/// The words of a reply just posted.
fn body_of(posted: &[(Mailbox, Mail)]) -> String {
    posted.first().map(|(_, mail)| mail.body.clone()).unwrap_or_default()
}

/// What `done` did.
#[derive(Debug)]
pub struct Done {
    pub task: Option<String>,
    pub report: Option<PathBuf>,
    pub memory: dispatch::Merge,
    pub sent_to: String,
    /// When the run was a workflow's step: the run, and its next step (to start).
    pub workflow: Option<(crate::workflow::Workflow, crate::workflow_run::Run, crate::workflow_run::Next)>,
}

/// The run's work is finished: its report is kept with the task, the task moves to Review, its
/// memory is merged, and a `done` message goes up to whoever handed it out.
pub fn done(company: &Company, run: &mut Run, report: Option<&Path>, live: Live) -> Result<Done, String> {
    let ids: Vec<String> = company.foxes().into_iter().map(|fox| fox.id).collect();
    let mut kept = None;
    let mut text = String::new();
    if let Some(key) = &run.task {
        let project = company.projects().into_iter().find(|project| project.id == run.project).ok_or("The run's project is gone.")?;
        let task = find_task(&project, &ids, key)?;
        if let Some(report) = report {
            text = crate::read_regular(report).ok_or_else(|| format!("Can't read the report {}.", report.display()))?;
            let target = report_file(&project, &task);
            crate::write_atomic(&target, text.as_bytes()).map_err(|error| format!("{}: {error}", target.display()))?;
            kept = Some(target);
        }
        if matches!(task.status, TaskStatus::Todo | TaskStatus::Doing) {
            crate::task::set_status(&project, &task, TaskStatus::Review)?;
        }
    } else if let Some(report) = report {
        text = crate::read_regular(report).unwrap_or_default();
    }
    let memory = dispatch::merge_memory(&company.path, run)?;
    // A workflow's step: advance the workflow before marking the dispatch ended on disk, so an
    // interrupted completion leaves the dispatch retryable instead of stranding the workflow.
    if let Some(moved) = crate::workflow_run::step_done(company, run.n, &text) {
        let (workflow, flow, next) = moved?;
        run.ended = Some(crate::time::now());
        run.ended_how = Some(crate::run_end::How::Done.word().into());
        // The workflow already advanced on disk; don't abort the hand-off if saving the old
        // dispatch fails, or the next worker would never be launched.
        let _ = dispatch::save(run);
        crate::run_end::hand_back(&company.path, run);
        let sent_to = match &next {
            crate::workflow_run::Next::Dispatch { worker, .. } => format!("worker:{worker}"),
            crate::workflow_run::Next::Asked(_) => GOD.to_string(),
            crate::workflow_run::Next::Finished => "the workflow (it is done)".to_string(),
        };
        return Ok(Done { task: run.task.clone(), report: kept, memory, sent_to, workflow: Some((workflow, flow, next)) });
    }
    run.ended = Some(crate::time::now());
    run.ended_how = Some(crate::run_end::How::Done.word().into());
    dispatch::save(run)?;
    crate::run_end::hand_back(&company.path, run);
    let to = upward(company, run, live);
    let subject = match &run.task {
        Some(key) => format!("{key} is ready for review"),
        None => "Done".into(),
    };
    let body = match (&kept, text.trim().is_empty()) {
        (Some(file), false) => format!("{}\n\n(Report: {})", text.trim(), file.display()),
        _ => text.trim().to_string(),
    };
    send(
        company,
        &Sender::Run(Box::new(run.clone())),
        Message { to: &to, kind: Kind::Done, subject, body, reply_to: None, task: run.task.clone(), interrupt: false, about: None },
        live,
    )?;
    Ok(Done { task: run.task.clone(), report: kept, memory, sent_to: to, workflow: None })
}

/// Where a task's done report is kept: next to its file, `tasks/{stem}.report.md`.
pub fn report_file(project: &Project, task: &crate::task::Task) -> PathBuf {
    crate::task::chat_file(project, task).with_file_name(format!("{}.report.md", task.stem))
}

/// A task by number or short id (KTS-3).
pub fn find_task(project: &Project, foxes: &[String], key: &str) -> Result<crate::task::Task, String> {
    crate::task::get(project, foxes, key)
}

/// The end of a session's turn: the run it belongs to and its waiting mail, now marked delivered.
/// None for a session that isn't a running dispatch, or with nothing waiting: the hook then lets
/// the turn end as usual. Taking moves the mail to `cur/` first, so the next turn's end finds
/// nothing and can't be held again for the same mail.
pub fn take_at_turn_end(session_file: &Path) -> Option<(Run, Vec<Mail>)> {
    let (company, run) = dispatch::by_session_file(session_file)?;
    if run.ended.is_some() {
        return None;
    }
    let mails = mail::take(&company, &Mailbox::Dispatch(run.n));
    if mails.is_empty() {
        return None;
    }
    crate::turn::handed(&company, &run, &mails);
    Some((run, mails))
}

/// Mail waiting for a session's run (the tab's "N messages waiting").
pub fn waiting_for_session(session_file: &Path) -> usize {
    dispatch::by_session_file(session_file)
        .filter(|(_, run)| run.ended.is_none())
        .map(|(company, run)| mail::waiting(&company, &Mailbox::Dispatch(run.n)).len())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fox::{NewFox, create_fox};

    fn company() -> (tempfile::TempDir, Company) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("co");
        std::fs::create_dir_all(path.join("projects")).unwrap();
        std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
        for (id, to) in [("reed", GOD), ("fern", "reed"), ("sam", "fern")] {
            create_fox(&path, &NewFox { id: id.into(), name: id.to_uppercase(), reports_to: to.into(), ..NewFox::default() }).unwrap();
        }
        let company = Company::open(&path).unwrap();
        (dir, company)
    }

    fn run(company: &Company, n: u32, worker: &str, by: Option<&str>) -> Run {
        let file = company.path.join(format!("s{n}.jsonl"));
        std::fs::write(&file, "").unwrap();
        Run {
            n,
            project: "p".into(),
            task: None,
            worker: Some(worker.into()),
            by: by.map(str::to_string),
            goal: None,
            channel: None,
            agent: "claude".into(),
            session_id: format!("s{n}"),
            session_file: file,
            started: String::new(),
            ended: None,
            ended_how: None,
            owner: None,
            memory_base: None,
            memory: None,
            memory_conflict: None,
            conversation: None,
            not_resumable: None,
            reported_conversation: None,
            ids_kept: false,
            folder: None,
            hook_token: None,
            file: PathBuf::new(),
        }
    }

    #[test]
    fn questions_go_to_whoever_handed_out_the_work_then_up_the_line() {
        let (_dir, company) = company();
        let sam = run(&company, 1, "sam", Some("fern"));
        // Fern handed it out but isn't running; Reed (Fern's manager) isn't either: you.
        assert_eq!(upward(&company, &sam, &[]), GOD);
        // Reed is running: it goes there.
        let reed = run(&company, 2, "reed", None);
        let live = vec![reed.session_file.clone()];
        // `upward` reads runs from disk; with none saved it can't see Reed's, so save it.
        let project = company.path.join("projects/p");
        std::fs::create_dir_all(project.join("sessions/runs")).unwrap();
        let mut saved = reed.clone();
        saved.file = project.join("sessions/runs/2.toml");
        dispatch::save(&saved).unwrap();
        assert_eq!(upward(&company, &sam, &live), "worker:reed");
        // A loop in reports_to can't hang it.
        let odd = run(&company, 3, "sam", Some("sam"));
        assert_eq!(upward(&company, &odd, &[]), GOD);
    }

    /// A live run of `worker` under `goal`, saved in project `p`.
    fn saved(company: &Company, n: u32, worker: &str, goal: Option<u32>) -> Run {
        let project = company.path.join("projects/p");
        std::fs::create_dir_all(project.join("sessions/runs")).unwrap();
        let mut run = run(company, n, worker, None);
        run.goal = goal;
        run.file = project.join(format!("sessions/runs/{n}.toml"));
        dispatch::save(&run).unwrap();
        run
    }

    fn note<'a>(to: &'a str, body: &str) -> Message<'a> {
        Message { to, kind: Kind::Message, subject: "s".into(), body: body.into(), reply_to: None, task: None, interrupt: false, about: None }
    }

    #[test]
    fn an_agent_needs_approval_to_reach_past_its_goal() {
        let (_dir, company) = company();
        let sam = saved(&company, 1, "sam", Some(1));
        let fern = saved(&company, 2, "fern", Some(1));
        let other = saved(&company, 3, "kit", Some(2));
        let live = vec![sam.session_file.clone(), fern.session_file.clone(), other.session_file.clone()];
        let from_sam = Sender::Run(Box::new(sam.clone()));

        // @all under its own goal: straight through, to Fern only.
        let Sent::Posted(posted) = send(&company, &from_sam, note("@all", "hi"), &live).unwrap() else { panic!("held") };
        assert_eq!(posted.iter().map(|(mailbox, _)| mailbox.clone()).collect::<Vec<_>>(), vec![Mailbox::Dispatch(2)]);
        // @project reaches Kit's run under another goal: held for approval, nothing posted.
        assert!(matches!(send(&company, &from_sam, note("@project:p", "hi"), &live).unwrap(), Sent::Approval(_)));
        assert!(mail::waiting(&company.path, &Mailbox::Dispatch(3)).is_empty());
        // So is a direct message to it.
        assert!(matches!(send(&company, &from_sam, note("dispatch:3", "hi"), &live).unwrap(), Sent::Approval(_)));
        // Up the line (Fern is Sam's manager) and you: free, whatever the goal.
        let mut sam_no_goal = sam.clone();
        sam_no_goal.goal = None;
        let free = Sender::Run(Box::new(sam_no_goal));
        assert!(matches!(send(&company, &free, note("worker:fern", "q"), &live).unwrap(), Sent::Posted(_)));
        assert!(matches!(send(&company, &free, note("GOD", "q"), &live).unwrap(), Sent::Posted(_)));
        // @company from an agent always waits; from you it doesn't.
        assert!(matches!(send(&company, &from_sam, note("@company", "x"), &live).unwrap(), Sent::Approval(_)));
        assert!(matches!(send(&company, &Sender::You, note("@company", "x"), &live).unwrap(), Sent::Posted(_)));

        // An agent interrupts one session at a time.
        let mut loud = note("@project:p", "stop");
        loud.interrupt = true;
        assert!(send(&company, &from_sam, loud, &live).unwrap_err().contains("one session at a time"));
        let mut one = note("dispatch:2", "stop");
        one.interrupt = true;
        assert!(matches!(send(&company, &from_sam, one, &live).unwrap(), Sent::Posted(_)));

        // Approved, the held message goes to just the mailboxes it named.
        let held = crate::approval::list(&company.path).into_iter().find(|item| item.title.starts_with("Message @project:p")).unwrap();
        let answered = crate::decided::answer(&company, &held, crate::approval::Status::Approved, None, None, &live).unwrap();
        assert_eq!(answered.sent, Some(2));
        let released = mail::waiting(&company.path, &Mailbox::Dispatch(3));
        assert_eq!(released.iter().filter(|mail| mail.to == "@project:p" && mail.from == "dispatch:1").count(), 1);
    }

    /// A held message's title names who it goes to and what about in words, never handles or
    /// ids: `worker:fern` is Fern, a run of hers is Fern, a design is its name.
    #[test]
    fn a_held_message_says_who_and_what_in_words() {
        let (_dir, company) = company();
        let fern = saved(&company, 2, "fern", Some(1));
        assert_eq!(to_words(&company, "worker:fern"), "FERN");
        assert_eq!(to_words(&company, &format!("dispatch:{}", fern.n)), "FERN");
        assert_eq!(to_words(&company, "dispatch:99"), "run #99");
        assert_eq!(to_words(&company, "@company"), "everyone");
        assert_eq!(to_words(&company, "GOD"), "you");
        crate::design::create(&company.path, crate::design::NewDesign { name: "Sign up".into(), project: "p".into(), created_from: None, first_page: None }).unwrap();
        let id = crate::design::list(&company.path)[0].id.clone();
        assert_eq!(plain_subject(&company, &format!("{id}: yours stands")), "“Sign up”: yours stands");
        assert_eq!(plain_subject(&company, &format!("{id}-old and {id}x")), format!("{id}-old and {id}x"), "only the whole id");
        let sam = saved(&company, 1, "sam", Some(1));
        create_fox(&company.path, &NewFox { id: "theo".into(), name: "Theo".into(), reports_to: GOD.into(), ..NewFox::default() }).unwrap();
        let company = Company::open(&company.path).unwrap();
        let theo = saved(&company, 3, "theo", Some(2));
        let live = vec![sam.session_file.clone(), fern.session_file.clone(), theo.session_file.clone()];
        // Theo's run works for another goal, and Theo isn't up Sam's line: held for your OK.
        let mut message = note("dispatch:3", "hi");
        message.subject = format!("{id}: yours stands");
        assert!(matches!(send(&company, &Sender::Run(Box::new(sam)), message, &live).unwrap(), Sent::Approval(_)));
        let held = crate::approval::list(&company.path).into_iter().next().unwrap();
        assert_eq!(held.title, "Message Theo: “Sign up”: yours stands");
    }

    #[test]
    fn too_many_messages_a_minute_wait_for_approval() {
        let (_dir, company) = company();
        let sam = saved(&company, 1, "sam", Some(1));
        let fern = saved(&company, 2, "fern", Some(1));
        let live = vec![sam.session_file.clone(), fern.session_file.clone()];
        let from_sam = Sender::Run(Box::new(sam));
        for _ in 0..RATE_PER_MINUTE {
            assert!(matches!(send(&company, &from_sam, note("dispatch:2", "ping"), &live).unwrap(), Sent::Posted(_)));
        }
        assert!(matches!(send(&company, &from_sam, note("dispatch:2", "ping"), &live).unwrap(), Sent::Approval(_)));
        // You are never limited.
        assert!(matches!(send(&company, &Sender::You, note("dispatch:2", "ping"), &live).unwrap(), Sent::Posted(_)));
    }

    #[test]
    fn one_free_answer_to_a_message_in_its_own_mailbox() {
        let (_dir, company) = company();
        let sam = saved(&company, 1, "sam", Some(1));
        let kit = saved(&company, 3, "kit", Some(2));
        let live = vec![sam.session_file.clone(), kit.session_file.clone()];
        // Kit (another goal) asked Sam something; it was approved and delivered.
        let asked = mail::post(
            &company.path,
            &Mailbox::Dispatch(1),
            NewMail {
                from: "dispatch:3".into(),
                from_name: "KIT".into(),
                to: "dispatch:1".into(),
                kind: Kind::Question,
                subject: "Port?".into(),
                body: "Which port?".into(),
                reply_to: None,
                task: None,
                interrupt: false,
                about: None,
            },
        )
        .unwrap();
        let from_sam = Sender::Run(Box::new(sam));
        // One answer goes straight back to Kit.
        let Sent::Posted(posted) = reply(&company, &from_sam, &asked.id, "8080".into(), &live).unwrap() else { panic!("held") };
        assert_eq!(posted[0].0, Mailbox::Dispatch(3));
        assert!(mail::find(&company.path, &asked.id).unwrap().answered);
        // A second answer to the same message, or a plain send to Kit, follows the usual rule.
        assert!(matches!(reply(&company, &from_sam, &asked.id, "or 9090".into(), &live).unwrap(), Sent::Approval(_)));
        assert!(matches!(send(&company, &from_sam, note("dispatch:3", "also"), &live).unwrap(), Sent::Approval(_)));
        // A message that wasn't delivered to Sam gives no free answer.
        let elsewhere = mail::post(
            &company.path,
            &Mailbox::God,
            NewMail {
                from: "dispatch:3".into(),
                from_name: "KIT".into(),
                to: "GOD".into(),
                kind: Kind::Question,
                subject: String::new(),
                body: "?".into(),
                reply_to: None,
                task: None,
                interrupt: false,
                about: None,
            },
        )
        .unwrap();
        assert!(matches!(reply(&company, &from_sam, &elsewhere.id, "!".into(), &live).unwrap(), Sent::Approval(_)));
    }

    #[test]
    fn your_answer_takes_the_question_off_your_list() {
        let (_dir, company) = company();
        let sam = saved(&company, 1, "sam", Some(1));
        let live = vec![sam.session_file.clone()];
        let Sent::Posted(asked) = ask(&company, &sam, "Port?".into(), "Which port?".into(), &live).unwrap() else { panic!("held") };
        assert_eq!(asked[0].0, Mailbox::God);
        assert_eq!(mail::waiting(&company.path, &Mailbox::God).len(), 1);
        let Sent::Posted(answer) = reply(&company, &Sender::You, &asked[0].1.id, "8080".into(), &live).unwrap() else { panic!("held") };
        assert_eq!(answer[0].0, Mailbox::Dispatch(1));
        assert!(mail::waiting(&company.path, &Mailbox::God).is_empty());
        assert_eq!(mail::delivered(&company.path, &Mailbox::God).len(), 1);
    }

    #[test]
    fn an_unregistered_agent_reaches_only_you_and_never_speaks_as_you() {
        let (_dir, company) = company();
        let sam = saved(&company, 1, "sam", Some(1));
        let live = vec![sam.session_file.clone()];
        let Sent::Posted(posted) = send(&company, &Sender::Unregistered, note("GOD", "hello"), &live).unwrap() else { panic!("held") };
        assert_eq!(posted[0].1.from_name, UNREGISTERED);
        assert_ne!(posted[0].1.from, GOD);
        for to in ["dispatch:1", "@company", "@project:p", "worker:sam"] {
            assert!(matches!(send(&company, &Sender::Unregistered, note(to, "x"), &live).unwrap(), Sent::Approval(_)), "{to}");
        }
        let held = crate::approval::list(&company.path);
        assert!(held.iter().all(|item| item.mail.as_ref().is_some_and(|mail| mail.from_name == UNREGISTERED)));
        // Asked by the agent session, never by you, and said plainly on the card.
        assert!(held.iter().all(|item| item.requested_by == UNREGISTERED_HANDLE), "{held:?}");
        assert_eq!(crate::approval::requester_words(&held[0].requested_by).as_deref(), Some("An unregistered agent session"));

        // A run with no worker (an agent tab of your own) asks as itself, not as you.
        let mut bare = run(&company, 7, "sam", None);
        bare.worker = None;
        let Sent::Approval(n) = send(&company, &Sender::Run(Box::new(bare)), note("@company", "x"), &live).unwrap() else { panic!("sent") };
        let item = crate::approval::get(&company.path, &n.to_string()).unwrap();
        assert_eq!(item.requested_by, "dispatch:7");
        assert_ne!(item.requested_by, GOD);
        assert_eq!(crate::approval::requester_words(&item.requested_by).as_deref(), Some("Run #7 (no bot)"));
        assert_eq!(crate::approval::requester_words("sam"), None);
        assert_eq!(crate::approval::requester_words(GOD).as_deref(), Some("You"));
    }

    #[test]
    fn a_session_of_yours_reaches_everyone_but_stays_itself_and_rate_limited() {
        let (_dir, company) = company();
        let sam = saved(&company, 1, "sam", Some(1));
        let other = saved(&company, 2, "fern", Some(2));
        let mut mine = run(&company, 9, "sam", Some(GOD));
        mine.worker = None;
        let live = vec![sam.session_file.clone(), other.session_file.clone(), mine.session_file.clone()];
        let from_me = Sender::Run(Box::new(mine.clone()));
        // Any bot or session, with no approval: you stand at the top of every line.
        for to in ["worker:sam", "worker:reed", "dispatch:1", "dispatch:2"] {
            let Sent::Posted(posted) = send(&company, &from_me, note(to, "x"), &live).unwrap() else { panic!("{to} was held") };
            assert_eq!((posted[0].1.from.as_str(), posted[0].1.from_name.as_str()), ("dispatch:9", "You · session 9"), "{to}");
        }
        // Never you, and everyone at once still asks.
        assert!(matches!(send(&company, &from_me, note("@company", "x"), &live).unwrap(), Sent::Approval(_)));
        let held = crate::approval::list(&company.path);
        assert_eq!(held.last().map(|item| item.requested_by.as_str()), Some("dispatch:9"));
        // The rate limit holds it too.
        let mut last = None;
        for _ in 0..RATE_PER_MINUTE {
            last = Some(send(&company, &from_me, note("worker:sam", "x"), &live).unwrap());
        }
        assert!(matches!(last, Some(Sent::Approval(_))), "past {RATE_PER_MINUTE} a minute it waits");
        // A run with no worker that a bot started isn't yours.
        let mut bots = run(&company, 10, "sam", Some("fern"));
        bots.worker = None;
        assert!(!bots.is_yours() && mine.is_yours());
        assert!(matches!(send(&company, &Sender::Run(Box::new(bots)), note("worker:reed", "x"), &live).unwrap(), Sent::Approval(_)));
    }
}
