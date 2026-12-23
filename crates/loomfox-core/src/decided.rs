//! What follows your decision on an approval, the same from the app, the CLI and Approve plan.
//!
//! - An approved step of a plan (a kickoff's "Start: …", or any decision that names an
//!   `assignee`) becomes a task, as the one who asked would make it with `loomfox task create`:
//!   the step's title, the approval's goal, given to the assignee, made by the one who asked. The
//!   approval links it (`task`), so approving or running this again never makes a second one.
//! - Anything else that the one who asked should hear (a change you asked for, a decline, a
//!   note, a step nobody could be given) goes to them as mail, once (`told`).
//!
//! This writes the files and posts the mail. Starting the runs that follow (the assignee on its
//! task, or waking the one who asked) needs the session host: `loomfox_host::decided` does that
//! with what [`follow_up`] returns.

use std::path::Path;

use crate::approval::outcome::Carrying;
use crate::approval::{self, Approval, Kind, Status};
use crate::fox::GOD;
use crate::mail::{self, Mailbox};
use crate::orchestrate::{self, Live, Message, Sender, Sent};
use crate::platform::RealPath;
use crate::task::{self, NewTask, Task, TaskStatus};
use crate::{Company, Project};

/// The title a kickoff gives a step: "Start: {task}".
pub const START: &str = "Start: ";

/// Whether approving `item` starts a piece of work: a plain decision (no held mail, no
/// workflow) that a plan filed, or titled "Start: …".
pub fn starts_task(item: &Approval) -> bool {
    item.kind == Kind::Decision && item.mail.is_none() && item.workflow.is_none() && (item.plan.is_some() || item.title.starts_with(START))
}

/// The task a step becomes: its title without "Start: ".
pub fn task_title(item: &Approval) -> String {
    item.title.strip_prefix(START).unwrap_or(&item.title).trim().to_string()
}

/// The line a step's task carries, so a run cut short before the approval linked it finds it.
fn marker(item: &Approval) -> String {
    format!("From approval #{}.", item.n)
}

/// The assignee's run to start on the step's task.
#[derive(Clone, Debug)]
pub struct Work {
    pub project: Project,
    pub task: Task,
    pub assignee: String,
    /// The one who asked: the run's `by`, whom its `done` report goes to.
    pub by: Option<String>,
    pub channel: Option<String>,
    /// The title and brief you approved it with (a Start press on a chat card): it starts only
    /// while the task still says exactly that.
    pub approved: Option<(String, String)>,
}

impl Work {
    /// Why `task` may not start as approved: its title or brief isn't what you approved, or it
    /// is no longer for the bot you approved it for.
    pub fn changed(&self, task: &Task) -> Option<String> {
        let (title, brief) = self.approved.as_ref()?;
        let same = (task.title.trim(), task.body.trim()) == (title.trim(), brief.trim()) && task.fox.as_deref() == Some(self.assignee.as_str());
        (!same).then(|| "The task changed after you approved it; read it again and press Start.".to_string())
    }
}

/// The one who asked, to wake with your decision: none of its runs is live, so the mail waits
/// in its box for the run this starts.
#[derive(Clone, Debug)]
pub struct Wake {
    pub fox: String,
    pub project: Project,
    pub prompt: String,
    pub channel: Option<String>,
    pub goal: Option<u32>,
    /// The task it is woken about, started (the run works in its folder and is one of its
    /// sessions). Waking never moves the task.
    pub task: Option<Task>,
    /// The agent conversation to go on with (its resume flag), when the bot's last session on the
    /// task has ended: it picks up where it stopped instead of starting cold.
    pub resume: Option<String>,
}

/// What [`follow_up`] did, and what is left for the session host.
#[derive(Clone, Debug)]
pub struct FollowUp {
    pub approval: Approval,
    pub work: Option<Work>,
    pub wake: Option<Wake>,
    /// The mail went to live sessions: type it into the idle ones now.
    pub deliver: bool,
}

/// Your answer, written, and what is left to start after it.
#[derive(Clone, Debug)]
pub struct Answered {
    /// Its approval says it is being carried out until `loomfox_host::decided::start` has
    /// started the rest; nothing left to start, it is done.
    pub follow: FollowUp,
    /// How many a held message went to.
    pub sent: Option<usize>,
}

/// Your answer to approval `item` (as you were shown it), carried out: saved, what it does by
/// itself, a held message sent once approved, and what follows ([`follow_up`]). One nothing could
/// be done of isn't kept: it waits for you again, saying what went wrong. One cut short stays, to
/// be tried again when you say so ([`retry`]). `trash` is where a declined hire's folder goes.
pub fn answer(company: &Company, item: &Approval, status: Status, note: Option<&str>, trash: Option<&Path>, live: Live) -> Result<Answered, String> {
    let taken = approval::outcome::answer(&company.path, item, status, note, trash)?;
    carry_on(company, taken, Some(item), live)
}

/// Does what is left of your answer to approval `item` (as you were shown it), which was cut
/// short: only because you said so. What was done isn't done again. `unsure` is that you were
/// told Loomfox can't tell how far it got ([`approval::outcome::warning`]) and want it anyway.
pub fn retry(company: &Company, item: &Approval, unsure: bool, trash: Option<&Path>, live: Live) -> Result<Answered, String> {
    let taken = approval::outcome::take_up(&company.path, item, unsure, trash)?;
    carry_on(company, taken, None, live)
}

/// What an answer leaves to do once it is saved and has done what it does by itself. `before` is
/// the approval as it waited, on a first try.
fn carry_on(company: &Company, mut item: Approval, before: Option<&Approval>, live: Live) -> Result<Answered, String> {
    let watched = Carrying::new(&item);
    let mut sent = None;
    if item.status == Status::Approved && item.mail.is_some() {
        match orchestrate::send_held(company, &item, live) {
            Ok(now) => {
                sent = Some(now.outcome.as_ref().map_or(0, |outcome| outcome.to.len()));
                item = now;
            },
            Err((now, why)) => {
                // One in a box the approval doesn't say has it counts too.
                let none = mail::sent_once(&company.path, &format!("held {}", now.key())).is_empty();
                match before {
                    Some(before) if none => approval::outcome::undone(&now, before, &why)?,
                    _ => approval::outcome::failed(&now, &why)?,
                };
                watched.over();
                return Err(why);
            },
        }
    }
    match follow_up(company, &item, live) {
        Ok(mut follow) => {
            follow.deliver |= sent.is_some();
            if follow.work.is_none() && follow.wake.is_none() {
                follow.approval = approval::outcome::done(&follow.approval, None)?;
            }
            watched.over();
            Ok(Answered { follow, sent })
        },
        Err(why) => {
            approval::outcome::failed(&item, &why)?;
            watched.over();
            Err(why)
        },
    }
}

/// Writes what follows your decision on `item` (already decided): the step's task, linked from
/// the approval, and the mail to the one who asked. Safe to run again: a linked task, or one
/// carrying this approval's line, is used again, and the mail goes once.
pub fn follow_up(company: &Company, item: &Approval, live: Live) -> Result<FollowUp, String> {
    let mut item = approval::get(&company.path, &item.n.to_string())?;
    if !item.status.decided() {
        return Err(format!("Approval {} isn't decided yet.", item.n));
    }
    let mut tell = message(&item);
    let mut work = None;
    if item.status == Status::Approved && starts_task(&item) {
        match hand_off(company, &item) {
            Ok((project, task, assignee)) => {
                let id = task.id.clone().unwrap_or_else(|| task.key.clone());
                if item.task.as_deref() != Some(id.as_str()) {
                    item = approval::set_task(&item, Some(&id))?;
                }
                // Already being worked on (a run of this task is live): nothing more to start. Nor
                // when an answer tried again had one started before: the task goes on from there.
                let again = !item.tries.is_empty();
                let running = crate::dispatch::list(company).into_iter().any(|run| {
                    run.task.as_deref().is_some_and(|run_task| run_task == id || run_task == task.key)
                        && (orchestrate::is_live(&run, live) || (again && run.ended_how.as_deref() != Some("spawn_failed")))
                });
                if !running {
                    let by = company.foxes().iter().any(|fox| fox.id == item.requested_by).then(|| item.requested_by.clone());
                    work = Some(Work { project, task, assignee, by, channel: item.channel.clone(), approved: None });
                }
            },
            Err(why) => tell = Some(cant_hand_off(&item, &why)),
        }
    }
    let mut wake = None;
    let mut deliver = false;
    // Told once. On an answer tried again, mail that still waits for its bot can wake it now.
    let what = format!("answer {}", item.key());
    let unread = || mail::sent_once(&company.path, &what).iter().any(|(mailbox, mail)| matches!(mailbox, Mailbox::Worker(_)) && mail::is_waiting(mail));
    if let Some(text) = tell
        && (item.told.is_none() || (!item.tries.is_empty() && unread()))
        && let Some(to) = handle(company, &item.requested_by)
    {
        let message = Message {
            to: &to,
            kind: mail::Kind::Message,
            subject: format!("Approval #{}: {}", item.n, item.title),
            body: text.clone(),
            reply_to: None,
            task: item.task.clone(),
            interrupt: false,
            about: None,
        };
        // Sent before it was noted, on a try cut short: that one counts.
        let before = mail::sent_once(&company.path, &what);
        let posted = if before.is_empty() {
            let Sent::Posted(posted) = orchestrate::send_once(company, &Sender::You, message, live, &what)? else {
                return Err("Your message to them was held for approval.".into());
            };
            posted
        } else {
            before.into_iter().filter(|(_, mail)| mail::is_waiting(mail)).collect()
        };
        approval::outcome::stop_here("told");
        item = approval::set_told(&item, &item.requested_by)?;
        deliver = posted.iter().any(|(mailbox, _)| matches!(mailbox, Mailbox::Dispatch(_)));
        // Held for its next run. That run is started now, unless the step's own task starts (the
        // note then waits for the run it next has).
        if let Some(fox) = posted.iter().find_map(|(mailbox, _)| match mailbox {
            Mailbox::Worker(fox) => Some(fox.clone()),
            _ => None,
        }) && work.is_none()
        {
            let goal = channel_of(company, &item).and_then(|channel| channel.goal);
            match wake_place(company, &item) {
                Some((project, channel)) => {
                    let prompt = format!(
                        "{text}\n\nThis is the user's decision on what you asked; the same message is in your mail. Do what follows from it."
                    );
                    wake = Some(Wake { fox, project, prompt, channel, goal, task: None, resume: None });
                },
                None => {
                    item = approval::set_not_started(&item, Some("There is no project or channel to wake them in; they read it at their next run"))?;
                },
            }
        }
    }
    Ok(FollowUp { approval: item, work, wake, deliver })
}

/// Where mail you sent a bot went, and what is left to reach it now (the session host's part,
/// `loomfox_host::decided::reach`).
#[derive(Clone, Debug, Default)]
pub struct Reach {
    /// The bot it went to (a fox id), when it went to one.
    pub fox: Option<String>,
    /// The live runs it went to: typed in where the session sits idle, else read when its turn
    /// ends.
    pub runs: Vec<u32>,
    /// None of their runs is live: the run to start with it (it waits in their box).
    pub wake: Option<Wake>,
    /// Why nobody can be woken with it (no project or channel to wake them in).
    pub why: Option<String>,
}

/// What reaches the bot `posted` went to: its live runs, or a run to wake it in, in the
/// approval's place (`about`), else where `from` (the run whose mail you answered) ran.
fn reach(company: &Company, posted: &[(Mailbox, mail::Mail)], about: Option<&Approval>, from: Option<&crate::dispatch::Run>, text: &str) -> Reach {
    let mut out = Reach::default();
    for (mailbox, _) in posted {
        match mailbox {
            Mailbox::Dispatch(n) => {
                out.runs.push(*n);
                if out.fox.is_none() {
                    out.fox = crate::dispatch::get(company, *n).and_then(|run| run.worker);
                }
            },
            Mailbox::Worker(fox) => out.fox = Some(fox.clone()),
            _ => {},
        }
    }
    let Some(fox) = posted.iter().find_map(|(mailbox, _)| match mailbox {
        Mailbox::Worker(fox) => Some(fox.clone()),
        _ => None,
    }) else {
        return out;
    };
    let place = about.and_then(|item| wake_place(company, item).map(|(project, channel)| (project, channel, channel_of(company, item).and_then(|channel| channel.goal))));
    let place = place.or_else(|| {
        let run = from?;
        let channel = run.channel.as_deref().and_then(|name| crate::channel::get(&company.path, name));
        let project = company.projects().into_iter().find(|project| project.id == run.project).or_else(|| channel.as_ref().map(|channel| channel.folder()))?;
        Some((project, run.channel.clone(), run.goal))
    });
    match place {
        Some((project, channel, goal)) => {
            let prompt = format!("{text}\n\nThe same message is in your mail. Read it and do what follows from it.");
            out.wake = Some(Wake { fox, project, prompt, channel, goal, task: None, resume: None });
        },
        None => out.why = Some("there is no project or channel to wake them in".into()),
    }
    out
}

/// Your question on `item`, asked before you decide: kept with the approval, which stays
/// pending, and mailed to the one who asked with how to answer (`loomfox approval answer`).
/// Returns the approval as it now is and what reaches them.
pub fn ask(company: &Company, item: &Approval, text: &str, live: Live) -> Result<(Approval, Reach), String> {
    let item = approval::get(&company.path, &item.n.to_string())?;
    let to = handle(company, &item.requested_by).ok_or("Nobody can be asked: the one who asked isn't a bot in the company.")?;
    let (asked, ix) = approval::ask(&item, GOD, text)?;
    let body = format!(
        "The user asks about \"{}\" (approval #{}) before deciding: {}\n\nAnswer with: loomfox approval answer {} \"<your answer>\". It stays waiting for the user until they decide.",
        asked.title,
        asked.n,
        text.trim(),
        asked.n
    );
    let message = Message {
        to: &to,
        kind: mail::Kind::Question,
        subject: format!("Approval #{}: {}", asked.n, asked.title),
        body: body.clone(),
        reply_to: None,
        task: asked.task.clone(),
        interrupt: false,
        about: None,
    };
    let Sent::Posted(posted) = orchestrate::send(company, &Sender::You, message, live)? else {
        return Err("Your question was held for approval.".into());
    };
    let asked = match posted.first() {
        Some((_, mail)) => approval::set_question_mail(&asked, ix, &mail.id)?,
        None => asked,
    };
    let reach = reach(company, &posted, Some(&asked), None, &body);
    Ok((asked, reach))
}

/// Your reply to mail `id` from a bot: sent the way `loomfox reply` sends it (to the run that
/// wrote it while it runs, else to its bot's box) and, when it is about no task, kept in your
/// DM with that bot, its message first, so the conversation is in one place. A task's message
/// ([`crate::unread::task_of`]) and your answer stay out of the DM. `files` are what you attached, already
/// saved in the DM's folder (full paths): the bot is told where to read them. Returns what
/// reaches them.
pub fn reply_from_you(company: &Company, id: &str, text: &str, files: &[std::path::PathBuf], live: Live) -> Result<Reach, String> {
    let said = text.trim();
    if said.is_empty() && files.is_empty() {
        return Err("Write your reply first.".into());
    }
    let attached = if files.is_empty() {
        String::new()
    } else {
        format!("\n\nThey attached these files, read them: {}", files.iter().map(|file| file.display().to_string()).collect::<Vec<_>>().join(", "))
    };
    let text = format!("{said}{attached}");
    let text = text.trim();
    let original = mail::find(&company.path, id).ok_or_else(|| format!("There is no message {id}."))?;
    let from = original.from.strip_prefix("dispatch:").and_then(|n| n.parse::<u32>().ok()).and_then(|n| crate::dispatch::get(company, n));
    let Sent::Posted(posted) = orchestrate::reply(company, &Sender::You, id, text.to_string(), live)? else {
        return Err("Your reply was held for approval.".into());
    };
    let fox = from.as_ref().and_then(|run| run.worker.clone()).or_else(|| original.from.strip_prefix("worker:").map(str::to_string));
    // The reply went out; the DM is its copy, so failing to write it doesn't undo the send. A
    // task's message and your answer stay with the task: the DM is for talk outside any task.
    let about_task = crate::unread::task_of(&original, |_| from.as_ref().and_then(|run| run.task.clone())).is_some();
    if let Some(fox) = fox.filter(|fox| !about_task && company.foxes().iter().any(|each| each.id == *fox)) {
        let turns = crate::workflow_chat::turns(&company.path, &fox);
        if !turns.iter().any(|turn| turn.by == fox && turn.text == original.body.trim()) {
            let _ = crate::workflow_chat::record(&company.path, &fox, &fox, &original.body);
        }
        let _ = crate::workflow_chat::say(&company.path, &fox, said, files);
    }
    let approvals = approval::list(&company.path);
    let about = approval::about_mail(&approvals, &original).map(|(item, _)| item);
    let what = if original.subject.trim().is_empty() { String::new() } else { format!(" \"{}\"", original.subject.trim()) };
    Ok(reach(company, &posted, about, from.as_ref(), &format!("The user replied to your message{what}: {text}")))
}

/// How a bot answers you in a task's chat: `loomfox task say`, which puts its answer there.
pub fn task_say_line(project: &Project, id: &str) -> String {
    format!("loomfox task say {id} --project {} \"<your answer>\"", project.id)
}

/// Your message in task `task`'s chat, for the bot that has it: kept in the chat (as
/// [`task::post`] keeps it) and mailed to the bot the way `loomfox send` mails it (to its live
/// run, typed in where it sits idle or read when its turn ends; else held in its box for a run
/// woken with it, in the task's folder, linked to the task). The bot answers in the chat with
/// [`task_say_line`]. Nothing moves the task: a task in review stays in review. Returns what
/// reaches the bot; with nobody on the task, only the chat has it.
pub fn task_message(company: &Company, project: &Project, task: &Task, text: &str, files: &[std::path::PathBuf], live: Live) -> Result<Reach, String> {
    message_in_task(company, project, task, text, files, live, None)
}

/// One session of a task, picked on its page to go on with: its bot, its agent's conversation id
/// and its session files (a resumed conversation can have several).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionPick {
    pub fox: String,
    pub conversation: Option<String>,
    pub files: Vec<std::path::PathBuf>,
}

/// Your message to one session of `task` (its page's session view): in the task's chat as
/// [`task_message`] puts it, then to that session's run while it is live, else to a run woken
/// with it that resumes that session's conversation ([`Wake::resume`]). It never starts a fresh
/// conversation: without a conversation id to resume (the agent keeps none) it refuses, and
/// nothing is posted.
pub fn session_message(company: &Company, project: &Project, task: &Task, pick: &SessionPick, text: &str, files: &[std::path::PathBuf], live: Live) -> Result<Reach, String> {
    let resumable = pick.conversation.as_deref().is_some_and(crate::agents::valid_conversation_id);
    if !resumable && own_live_run(company, task, &pick.fox, Some(pick), live).is_none() {
        return Err("This session can't be resumed: its agent kept no conversation id.".into());
    }
    if !company.foxes().iter().any(|each| each.id == pick.fox) {
        return Err(format!("There is no bot {} any more.", pick.fox));
    }
    message_in_task(company, project, task, text, files, live, Some(pick))
}

/// The newest live run of `fox` on `task` (one of `pick`'s session files when a session is
/// picked). A run that handed the task in is over (`loomfox done` ended it), even while its
/// program sits at its prompt.
fn own_live_run(company: &Company, task: &Task, fox: &str, pick: Option<&SessionPick>, live: Live) -> Option<u32> {
    let id = task.id.clone().unwrap_or_else(|| task.key.clone());
    let of_task = |run: &crate::dispatch::Run| run.worker.as_deref() == Some(fox) && run.task.as_deref().is_some_and(|t| t == id || t == task.key);
    let picked = |run: &crate::dispatch::Run| pick.is_none_or(|pick| pick.files.contains(&run.session_file));
    crate::dispatch::list(company).into_iter().filter(|run| of_task(run) && picked(run) && orchestrate::is_live(run, live)).map(|run| run.n).max()
}

/// Why your message in a To do task's chat woke nobody: the task starts only with Start.
pub const TODO_WAITS: &str = "the task is To do. Press Start and its run gets your message";

fn message_in_task(company: &Company, project: &Project, task: &Task, text: &str, files: &[std::path::PathBuf], live: Live, pick: Option<&SessionPick>) -> Result<Reach, String> {
    let text = text.trim();
    task::post(project, task, GOD, text)?;
    let fox = match pick {
        Some(pick) => Some(pick.fox.clone()),
        None => task.fox.clone(),
    };
    let Some(fox) = fox.filter(|fox| company.foxes().iter().any(|each| each.id == *fox)) else {
        return Ok(Reach { why: Some("nobody has the task".into()), ..Reach::default() });
    };
    let id = task.id.clone().unwrap_or_else(|| task.key.clone());
    // `files`: what they attached, already saved (their full paths, so the bot can open them).
    let attached = if files.is_empty() {
        String::new()
    } else {
        format!("\n\nThey attached these files, read them: {}", files.iter().map(|file| file.display().to_string()).collect::<Vec<_>>().join(", "))
    };
    let body = format!(
        "The user wrote in the chat of task {id} (\"{}\"): {text}{attached}\n\nAnswer them in the task's chat with: {}. Only answer: don't move the task or change its work unless they ask you to. If they ask you to change the task itself (title, description, format), use `loomfox task edit {} --project {}` (--title, --body, --body-file or --append), then say what you changed with `loomfox task say`.",
        task.title,
        task_say_line(project, &id),
        id,
        project.id
    );
    let subject = format!("Task {id}: {}", task.title);
    // Only this task's own live run: never the bot's other sessions (a channel's standing one
    // would do the work outside the task, where its page can't show it).
    let own = own_live_run(company, task, &fox, pick, live);
    let mut out = Reach { fox: Some(fox.clone()), ..Reach::default() };
    if let Some(n) = own {
        let about = crate::dispatch::get(company, n).map(|run| crate::turn::of(&company.path, &run).home);
        let message = Message { to: &format!("dispatch:{n}"), kind: mail::Kind::Message, subject, body, reply_to: None, task: Some(id.clone()), interrupt: false, about };
        let Sent::Posted(posted) = orchestrate::send(company, &Sender::You, message, live)? else {
            return Err("Your message was held for approval.".into());
        };
        out.runs = posted.iter().filter_map(|(mailbox, _)| if let Mailbox::Dispatch(n) = mailbox { Some(*n) } else { None }).collect();
        return Ok(out);
    }
    // No run of the task is live: held in the bot's box, and a run of the task woken with it,
    // going on with the bot's last conversation on the task when that session has ended.
    mail::post(&company.path, &Mailbox::Worker(fox.clone()), mail::NewMail {
        from: Sender::You.handle(),
        from_name: Sender::You.name(company),
        to: format!("worker:{fox}"),
        kind: mail::Kind::Message,
        subject,
        body: body.clone(),
        reply_to: None,
        task: Some(id.clone()),
        interrupt: false,
        about: None,
    })?;
    // A To do task isn't started by a message: nothing runs outside it, and nothing starts that
    // you didn't press Start on. Its first run (Start) has the message in its mail.
    if task.status == TaskStatus::Todo {
        out.why = Some(TODO_WAITS.into());
        return Ok(out);
    }
    let resume = match pick {
        // The picked session's own conversation (checked to be a plain token above).
        Some(pick) => pick.conversation.clone(),
        None => newest_ended_conversation(company, project, task, &fox, live),
    };
    out.wake = Some(Wake {
        fox,
        project: project.clone(),
        prompt: format!("{body}\n\nThe same message is in your mail."),
        channel: None,
        goal: task.goal,
        task: task.started().then(|| task.clone()),
        resume,
    });
    Ok(out)
}

/// The conversation of `fox`'s newest session on `task` whose program no longer runs.
fn newest_ended_conversation(company: &Company, project: &Project, task: &Task, fox: &str, live: Live) -> Option<String> {
    crate::usage::task_runs(&company.path, &project.id, &task.key)
        .into_iter()
        .map(|run| run.session)
        // Never a conversation whose program still runs (two agents in one conversation).
        .filter(|session| {
            let real = session.file.real_path().unwrap_or_else(|_| session.file.clone());
            session.fox.as_deref() == Some(fox) && !live.iter().any(|file| *file == session.file || file.real_path().is_ok_and(|file| file == real))
        })
        .max_by_key(|session| session.started)
        .and_then(|session| session.conversation)
}

/// What the one who asked is told about your decision; None when there is nothing to say (you
/// approved, with no note).
pub fn message(item: &Approval) -> Option<String> {
    let title = &item.title;
    let n = item.n;
    let note = item.decision_note.as_deref().map(str::trim).filter(|note| !note.is_empty());
    Some(match (item.status, note) {
        (Status::ChangesRequested, Some(note)) => format!("The user asked for changes to \"{title}\" (approval #{n}): {note}"),
        (Status::ChangesRequested, None) => format!("The user asked for changes to \"{title}\" (approval #{n})."),
        (Status::Declined, Some(note)) => format!("The user declined \"{title}\" (approval #{n}): {note}"),
        (Status::Declined, None) => format!("The user declined \"{title}\" (approval #{n})."),
        (Status::Approved, Some(note)) => format!("The user approved \"{title}\" (approval #{n}): {note}"),
        _ => return None,
    })
}

/// The message for an approved step nobody could be given.
fn cant_hand_off(item: &Approval, why: &str) -> String {
    let approved = message(item).unwrap_or_else(|| format!("The user approved \"{}\" (approval #{}).", item.title, item.n));
    format!(
        "{approved} It wasn't made a task: {why}. Make it one and give it to a bot: loomfox task create --project <id> --title \"{}\" --worker <id> --start",
        task_title(item)
    )
}

/// The mail handle for `requested_by`: a fox's, or a session's (`dispatch:7`). None for you, an
/// unregistered agent or a fox that is gone.
fn handle(company: &Company, requested_by: &str) -> Option<String> {
    let by = requested_by.trim();
    if by.is_empty() || by == GOD || by == orchestrate::UNREGISTERED_HANDLE {
        return None;
    }
    if by.starts_with("dispatch:") {
        return Some(by.to_string());
    }
    company.foxes().iter().any(|fox| fox.id == by).then(|| format!("worker:{by}"))
}

fn channel_of(company: &Company, item: &Approval) -> Option<crate::channel::Channel> {
    item.channel.as_deref().and_then(|name| crate::channel::get(&company.path, name))
}

/// The project a step's task goes in: the approval's, else its channel's, else the one project
/// its channel's goal has tasks in, else the company's only project. None when that leaves
/// several (or none): a task in no project couldn't be opened.
pub fn task_project(company: &Company, item: &Approval) -> Option<Project> {
    let projects: Vec<Project> = company.projects();
    let by_id = |id: &str| projects.iter().find(|project| project.id == id).cloned();
    if let Some(project) = item.project.as_deref().and_then(by_id) {
        return Some(project);
    }
    let channel = channel_of(company, item);
    if let Some(project) = channel.as_ref().and_then(|channel| channel.project.as_deref()).and_then(by_id) {
        return Some(project);
    }
    if let Some(goal) = channel.as_ref().and_then(|channel| channel.goal) {
        let mut with_goal = projects.iter().filter(|project| task::list(project, &[], &|id: &str| id.to_string()).iter().any(|task| task.goal == Some(goal)));
        if let (Some(project), None) = (with_goal.next(), with_goal.next()) {
            return Some(project.clone());
        }
    }
    match projects.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    }
}

/// Where the one who asked is woken: the step's project, else its channel's own folder.
fn wake_place(company: &Company, item: &Approval) -> Option<(Project, Option<String>)> {
    let channel = channel_of(company, item);
    let name = channel.as_ref().map(|channel| channel.name.clone());
    task_project(company, item).or_else(|| channel.map(|channel| channel.folder())).map(|project| (project, name))
}

/// The step's task, made now unless it was already: in [`task_project`], given to the assignee.
/// Why it can't be, when nobody (or no project) can take it.
fn hand_off(company: &Company, item: &Approval) -> Result<(Project, Task, String), String> {
    let assignee = item.assignee.as_deref().map(str::trim).filter(|id| !id.is_empty()).ok_or("nobody was named to do it")?;
    let fox = company.foxes().into_iter().find(|fox| fox.id == assignee).ok_or_else(|| format!("{assignee} isn't in the company"))?;
    if fox.pending {
        return Err(format!("{} isn't hired yet", fox.name));
    }
    // Linked already, in whichever project it is.
    if let Some(linked) = &item.task {
        for project in company.projects() {
            if let Ok(found) = task::get(&project, &[], linked) {
                return Ok((project, found, assignee.to_string()));
            }
        }
    }
    let project = task_project(company, item).ok_or("there is no one project to put it in")?;
    let mark = marker(item);
    if let Some(found) = task::list(&project, &[], &|id: &str| id.to_string()).into_iter().find(|task| task.body.lines().any(|line| line.trim() == mark)) {
        return Ok((project, found, assignee.to_string()));
    }
    let summary = item.summary.trim();
    let body = if summary.is_empty() { mark } else { format!("{summary}\n\n{mark}") };
    let by = company.foxes().iter().any(|fox| fox.id == item.requested_by).then(|| item.requested_by.clone());
    let made = task::create(&project, &NewTask {
        title: task_title(item),
        body,
        fox: Some(assignee.to_string()),
        goal: channel_of(company, item).and_then(|channel| channel.goal),
        by,
        ..NewTask::default()
    })?;
    Ok((project, made, assignee.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval::NewApproval;
    use crate::mail::waiting;

    fn company() -> (tempfile::TempDir, Company) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("companies/oc");
        for (id, extra) in [("reed", ""), ("theo", ""), ("ivy", "status = \"pending\"\n")] {
            let fox = path.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{}{}\"\nreports_to = \"GOD\"\n{extra}", id[..1].to_uppercase(), &id[1..])).unwrap();
        }
        let project = path.join("projects/contribution");
        std::fs::create_dir_all(project.join("sessions")).unwrap();
        std::fs::write(project.join("project.toml"), "name = \"Contribution\"\nkind = \"folder\"\n").unwrap();
        std::fs::write(path.join("company.toml"), "name = \"OC\"\nprefix = \"CON\"\n").unwrap();
        (dir, Company::open(&path).unwrap())
    }

    fn step(company: &Company, assignee: Option<&str>) -> Approval {
        approval::create(&company.path, &NewApproval {
            kind: Kind::Decision,
            title: "Start: Write the contributor guide".into(),
            summary: "New people can't find where to start.".into(),
            on_approval: "Reed makes it a task and gives it to Theo.".into(),
            requested_by: "reed".into(),
            plan: Some("kickoff-1".into()),
            step: Some(1),
            assignee: assignee.map(str::to_string),
            ..Default::default()
        })
        .unwrap()
    }

    fn decide(company: &Company, item: &Approval, status: Status, note: Option<&str>) -> FollowUp {
        let decided = approval::decide(&company.path, item, status, note, None).unwrap();
        follow_up(company, &decided, &[]).unwrap()
    }

    fn tasks(company: &Company) -> Vec<Task> {
        company.projects().iter().flat_map(|project| task::list(project, &[], &|id: &str| id.to_string())).collect()
    }

    /// Ask Reed: the question is kept on the approval, which stays pending, and goes to Reed
    /// as mail saying how to answer; with no run of Reed live, it wakes Reed in the step's
    /// place. `loomfox approval answer` records the answer on the same approval, and a plain
    /// reply to the question's mail does too, without becoming a message of its own.
    #[test]
    fn asking_keeps_the_approval_pending_and_the_answer_lands_on_it() {
        let (_dir, company) = company();
        let item = step(&company, Some("theo"));
        let (asked, reach) = ask(&company, &item, "Is this for local or remote on PR?", &[]).unwrap();
        assert_eq!(asked.status, Status::Pending, "asking decides nothing");
        assert!(asked.waiting(crate::time::now_secs()));
        assert_eq!(asked.questions.len(), 1);
        let question = &asked.questions[0];
        assert_eq!((question.by.as_str(), question.text.as_str(), question.answer.as_deref()), (GOD, "Is this for local or remote on PR?", None));
        let mail = waiting(&company.path, &Mailbox::Worker("reed".into()));
        assert_eq!(mail.len(), 1);
        assert_eq!(question.mail.as_deref(), Some(mail[0].id.as_str()), "the question knows its mail");
        assert_eq!(mail[0].kind, mail::Kind::Question);
        assert_eq!(mail[0].subject, "Approval #1: Start: Write the contributor guide");
        assert!(mail[0].body.contains("loomfox approval answer 1"), "{}", mail[0].body);
        assert_eq!(reach.fox.as_deref(), Some("reed"));
        let wake = reach.wake.expect("Reed has no live run: it is woken with the question");
        assert_eq!((wake.fox.as_str(), wake.project.id.as_str()), ("reed", "contribution"));
        assert!(asked.open_question().is_some() && !asked.answered());

        // A plain reply to the question's mail is its answer, not a message for Needs you.
        let reed = crate::dispatch::Run {
            n: 8,
            project: "contribution".into(),
            task: None,
            worker: Some("reed".into()),
            by: None,
            goal: None,
            channel: None,
            agent: "claude".into(),
            session_id: "s8".into(),
            session_file: company.path.join("s8.jsonl"),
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
            file: std::path::PathBuf::new(),
        };
        orchestrate::reply(&company, &Sender::Run(Box::new(reed)), &mail[0].id, "Remote, checked on GitHub.".into(), &[]).unwrap();
        let answered = approval::get(&company.path, "1").unwrap();
        assert_eq!(answered.questions[0].answer.as_deref(), Some("Remote, checked on GitHub."));
        assert!(answered.questions[0].answered_at.is_some());
        assert_eq!(answered.status, Status::Pending);
        assert!(answered.answered());
        assert!(waiting(&company.path, &Mailbox::God).is_empty(), "the reply is kept with the approval, not left as a Messages row");

        // A follow-up, answered with `loomfox approval answer` (the core call it makes).
        let (again, _) = ask(&company, &answered, "And who runs CI?", &[]).unwrap();
        assert_eq!(again.questions.len(), 2);
        let done = approval::answer(&again, None, "GitHub Actions.").unwrap();
        assert_eq!(done.questions[1].answer.as_deref(), Some("GitHub Actions."));
        assert_eq!(done.questions[0].answer.as_deref(), Some("Remote, checked on GitHub."), "the first answer stays");
        let more = approval::answer(&done, None, "More.").unwrap();
        assert_eq!(more.questions[1].answer.as_deref(), Some("GitHub Actions.\n\nMore."), "both, in order");
    }

    /// Your reply from the reply page: sent as `loomfox reply` sends it (Reed's run is over,
    /// so it waits in Reed's box and Reed is woken in the run's place), the mail you answered
    /// leaves Needs you, and your DM with Reed keeps both sides.
    #[test]
    fn a_reply_from_you_is_delivered_and_kept_in_the_dm() {
        let (_dir, company) = company();
        let item = step(&company, Some("theo"));
        let decided = approval::decide(&company.path, &item, Status::ChangesRequested, Some("local or remote?"), None).unwrap();
        follow_up(&company, &decided, &[]).unwrap();
        let told = waiting(&company.path, &Mailbox::Worker("reed".into()));
        // Reed's run 9 read the decision and replied; it has ended since.
        let run_file = company.path.join("projects/contribution/sessions/runs/9.toml");
        std::fs::create_dir_all(run_file.parent().unwrap()).unwrap();
        std::fs::write(&run_file, "n = 9\nproject = \"contribution\"\nworker = \"reed\"\nagent = \"claude\"\nsession_id = \"s9\"\nsession_file = \"/nowhere/s9.jsonl\"\nstarted = \"2026-12-12T21:00:00Z\"\nended = \"2026-12-12T22:03:00Z\"\n").unwrap();
        let run = crate::dispatch::get(&company, 9).expect("run 9 reads");
        let posted = orchestrate::reply(&company, &Sender::Run(Box::new(run)), &told[0].id, "Both, but it lives locally.".into(), &[]).unwrap();
        let Sent::Posted(posted) = posted else { panic!("posted") };
        let reed_said = posted[0].1.clone();
        assert_eq!(reed_said.from, "dispatch:9");
        assert_eq!(waiting(&company.path, &Mailbox::God).len(), 1, "Reed's reply waits on you");

        let reach = reply_from_you(&company, &reed_said.id, "Local is fine. Go ahead.", &[], &[]).unwrap();
        assert!(waiting(&company.path, &Mailbox::God).is_empty(), "answered: it leaves Needs you");
        let to_reed = waiting(&company.path, &Mailbox::Worker("reed".into()));
        let mine = to_reed.iter().find(|mail| mail.body == "Local is fine. Go ahead.").expect("delivered as mail to Reed");
        assert_eq!(mine.reply_to.as_deref(), Some(reed_said.id.as_str()));
        assert_eq!(mine.kind, mail::Kind::Reply);
        let dm = crate::workflow_chat::turns(&company.path, "reed");
        let said: Vec<(&str, &str)> = dm.iter().map(|turn| (turn.by.as_str(), turn.text.as_str())).collect();
        assert_eq!(said, [("reed", "Both, but it lives locally."), (GOD, "Local is fine. Go ahead.")]);
        let wake = reach.wake.expect("no run of Reed is live: it is woken to read it");
        assert_eq!((wake.fox.as_str(), wake.project.id.as_str(), wake.channel.as_deref()), ("reed", "contribution", None));
        assert!(wake.prompt.contains("Local is fine. Go ahead."));
        assert!(reach.runs.is_empty());
    }

    /// Your reply to a task's message (Mira's "OPN-4 is ready for review", from her run on
    /// OPN-4) goes to her, and neither side lands in your DM with her: that is for talk outside
    /// any task.
    #[test]
    fn a_reply_to_a_tasks_message_stays_out_of_the_dm() {
        let (_dir, company) = company();
        let run_file = company.path.join("projects/contribution/sessions/runs/14.toml");
        std::fs::create_dir_all(run_file.parent().unwrap()).unwrap();
        // The run names its task; the mail itself doesn't (a sender that left `task` out).
        std::fs::write(&run_file, "n = 14\nproject = \"contribution\"\ntask = \"OPN-4\"\nworker = \"reed\"\nagent = \"claude\"\nsession_id = \"s14\"\nsession_file = \"/nowhere/s14.jsonl\"\nstarted = \"2026-12-12T21:00:00Z\"\nended = \"2026-12-12T22:03:00Z\"\n").unwrap();
        let ready = mail::post(&company.path, &Mailbox::God, mail::NewMail {
            from: "dispatch:14".into(),
            from_name: "Reed".into(),
            to: GOD.into(),
            kind: mail::Kind::Done,
            subject: "OPN-4 is ready for review".into(),
            body: "Ranked.".into(),
            reply_to: None,
            task: None,
            interrupt: false,
            about: None,
        })
        .unwrap();
        assert_eq!(crate::unread::task_of_in(&company, &ready).as_deref(), Some("OPN-4"));
        reply_from_you(&company, &ready.id, "Merging.", &[], &[]).unwrap();
        assert!(waiting(&company.path, &Mailbox::God).is_empty(), "answered: it leaves Needs you");
        assert!(waiting(&company.path, &Mailbox::Worker("reed".into())).iter().any(|mail| mail.body == "Merging."), "delivered to Reed");
        assert!(crate::workflow_chat::turns(&company.path, "reed").is_empty(), "nothing about the task in the DM");
    }

    /// Got it, no reply: Reed's reply is read and leaves Needs you, and nothing goes to Reed.
    #[test]
    fn got_it_marks_a_reply_read_and_sends_nothing() {
        let (_dir, company) = company();
        let item = step(&company, Some("theo"));
        let decided = approval::decide(&company.path, &item, Status::ChangesRequested, Some("local or remote?"), None).unwrap();
        follow_up(&company, &decided, &[]).unwrap();
        let told = waiting(&company.path, &Mailbox::Worker("reed".into()));
        let run_file = company.path.join("projects/contribution/sessions/runs/9.toml");
        std::fs::create_dir_all(run_file.parent().unwrap()).unwrap();
        std::fs::write(&run_file, "n = 9\nproject = \"contribution\"\nworker = \"reed\"\nagent = \"claude\"\nsession_id = \"s9\"\nsession_file = \"/nowhere/s9.jsonl\"\nstarted = \"2026-12-12T21:00:00Z\"\n").unwrap();
        let run = crate::dispatch::get(&company, 9).expect("run 9 reads");
        let Sent::Posted(posted) = orchestrate::reply(&company, &Sender::Run(Box::new(run)), &told[0].id, "Both.".into(), &[]).unwrap() else { panic!("posted") };
        let reed_said = posted[0].1.clone();
        assert_eq!(waiting(&company.path, &Mailbox::God).len(), 1);
        let before = waiting(&company.path, &Mailbox::Worker("reed".into())).len();

        mail::mark_read(&reed_said).expect("read");
        assert!(waiting(&company.path, &Mailbox::God).is_empty(), "it leaves Needs you");
        assert!(mail::delivered(&company.path, &Mailbox::God).iter().any(|mail| mail.id == reed_said.id), "kept, read");
        assert_eq!(waiting(&company.path, &Mailbox::Worker("reed".into())).len(), before, "nothing sent to Reed");
    }

    #[test]
    fn an_approved_step_makes_one_task_for_its_assignee_made_by_the_one_who_asked() {
        let (_dir, company) = company();
        let item = step(&company, Some("theo"));
        let done = decide(&company, &item, Status::Approved, None);
        let all = tasks(&company);
        assert_eq!(all.len(), 1);
        let made = &all[0];
        assert_eq!(made.title, "Write the contributor guide");
        assert_eq!(made.fox.as_deref(), Some("theo"));
        assert_eq!(made.by.as_deref(), Some("reed"));
        let logged = crate::activity::recent(&company.path, 5);
        assert!(logged.iter().any(|event| event.verb == crate::activity::verb::CREATED && event.by == "reed"), "{logged:?}");
        assert_eq!(done.approval.task, made.id, "the approval links it");
        let work = done.work.expect("Theo is started on it");
        assert_eq!((work.assignee.as_str(), work.by.as_deref(), work.project.id.as_str()), ("theo", Some("reed"), "contribution"));
        assert!(done.wake.is_none() && done.approval.told.is_none(), "approved with no note: nothing to tell Reed");

        // Run again (a second click, a re-run after a crash): the same task, no second one.
        let again = follow_up(&company, &done.approval, &[]).unwrap();
        assert_eq!(tasks(&company).len(), 1);
        assert_eq!(again.work.unwrap().task.id, made.id);
        assert!(approval::decide(&company.path, &done.approval, Status::Approved, None, None).is_err(), "and it can't be approved twice");
        // Cut short before the link was written: found by its line.
        approval::set_task(&done.approval, None).unwrap();
        let relinked = follow_up(&company, &done.approval, &[]).unwrap();
        assert_eq!(tasks(&company).len(), 1);
        assert_eq!(relinked.approval.task, made.id);
    }

    #[test]
    fn a_step_nobody_can_take_goes_back_to_the_one_who_asked() {
        let (_dir, company) = company();
        for (assignee, why) in [(None, "nobody was named"), (Some("nadia"), "nadia isn't in the company"), (Some("ivy"), "Ivy isn't hired yet")] {
            let item = step(&company, assignee);
            let done = decide(&company, &item, Status::Approved, None);
            assert!(done.work.is_none() && done.approval.task.is_none());
            assert_eq!(done.approval.told.as_deref(), Some("reed"));
            let wake = done.wake.expect("Reed has no live run: woken");
            assert_eq!((wake.fox.as_str(), wake.project.id.as_str()), ("reed", "contribution"));
            assert!(wake.prompt.contains(why), "{}", wake.prompt);
        }
        assert!(tasks(&company).is_empty());
        let mail = waiting(&company.path, &Mailbox::Worker("reed".into()));
        assert_eq!(mail.len(), 3);
        assert!(mail[0].body.contains("It wasn't made a task"), "{}", mail[0].body);
    }

    #[test]
    fn changes_and_declines_reach_the_one_who_asked_with_the_note_once() {
        let (_dir, company) = company();
        let item = step(&company, Some("theo"));
        let done = decide(&company, &item, Status::ChangesRequested, Some("Split it into two steps."));
        assert!(done.work.is_none() && tasks(&company).is_empty(), "nothing starts");
        assert_eq!(done.approval.told.as_deref(), Some("reed"));
        let mail = waiting(&company.path, &Mailbox::Worker("reed".into()));
        assert_eq!(mail.len(), 1);
        assert_eq!(mail[0].body, "The user asked for changes to \"Start: Write the contributor guide\" (approval #1): Split it into two steps.");
        assert!(done.wake.unwrap().prompt.contains("Split it into two steps."));
        // Again: told once.
        follow_up(&company, &done.approval, &[]).unwrap();
        assert_eq!(waiting(&company.path, &Mailbox::Worker("reed".into())).len(), 1);

        let other = step(&company, Some("theo"));
        let declined = decide(&company, &other, Status::Declined, None);
        assert_eq!(declined.approval.told.as_deref(), Some("reed"));
        assert_eq!(waiting(&company.path, &Mailbox::Worker("reed".into()))[1].body, "The user declined \"Start: Write the contributor guide\" (approval #2).");
    }

    #[test]
    fn approving_with_a_note_makes_the_task_and_tells_the_one_who_asked() {
        let (_dir, company) = company();
        let item = step(&company, Some("theo"));
        let done = decide(&company, &item, Status::Approved, Some("Keep it short."));
        assert!(done.work.is_some());
        assert!(done.wake.is_none(), "no run just for the note: Reed's next run reads it");
        assert_eq!(done.approval.told.as_deref(), Some("reed"));
        assert!(waiting(&company.path, &Mailbox::Worker("reed".into()))[0].body.ends_with(": Keep it short."));
    }

    #[test]
    fn a_plain_decision_makes_no_task() {
        let (_dir, company) = company();
        let item = approval::create(&company.path, &NewApproval {
            kind: Kind::Decision,
            title: "Use the MIT licence".into(),
            requested_by: "reed".into(),
            ..Default::default()
        })
        .unwrap();
        let done = decide(&company, &item, Status::Approved, None);
        assert!(done.work.is_none() && done.wake.is_none() && tasks(&company).is_empty());
    }
}
