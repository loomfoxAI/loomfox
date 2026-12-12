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

use crate::approval::{self, Approval, Kind, Status};
use crate::fox::GOD;
use crate::mail::{self, Mailbox};
use crate::orchestrate::{self, Live, Message, Sender, Sent};
use crate::task::{self, NewTask, Task};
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
                // Already being worked on (a run of this task is live): nothing more to start.
                let running = crate::dispatch::list(company)
                    .into_iter()
                    .any(|run| run.task.as_deref().is_some_and(|run_task| run_task == id || run_task == task.key) && orchestrate::is_live(&run, live));
                if !running {
                    let by = company.foxes().iter().any(|fox| fox.id == item.requested_by).then(|| item.requested_by.clone());
                    work = Some(Work { project, task, assignee, by, channel: item.channel.clone() });
                }
            },
            Err(why) => tell = Some(cant_hand_off(&item, &why)),
        }
    }
    let mut wake = None;
    let mut deliver = false;
    if let Some(text) = tell
        && item.told.is_none()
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
        };
        let Sent::Posted(posted) = orchestrate::send(company, &Sender::You, message, live)? else {
            return Err("Your message to them was held for approval.".into());
        };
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
                    wake = Some(Wake { fox, project, prompt, channel, goal });
                },
                None => {
                    item = approval::set_not_started(&item, Some("There is no project or channel to wake them in; they read it at their next run"))?;
                },
            }
        }
    }
    Ok(FollowUp { approval: item, work, wake, deliver })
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
