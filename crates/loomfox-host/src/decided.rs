//! The runs that follow your decision on an approval ([`loomfox_core::decided::follow_up`]): the
//! assignee started on the step's task, or the one who asked woken with your decision. Both
//! start the way every bot's run starts ([`summon::start`], after [`summon::refusal`] and the
//! folder trust a channel wake needs, [`summon::trust_line`]), so a paused or over-budget bot,
//! or one you haven't let work in a channel's folder, isn't started, and the approval says why
//! (`not_started`).

use std::path::Path;
use std::sync::Arc;

use loomfox_agents::catalog::AgentSpec;
use loomfox_core::approval::{self, Approval};
use loomfox_core::decided::{FollowUp, Reach, Wake, Work};
use loomfox_core::task::TaskStatus;
use loomfox_core::Company;

use crate::client::Host;
use crate::summon::{self, Start};

/// What started: the assignee's run on its task, and the run that woke the one who asked.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Started {
    pub work: Option<u32>,
    pub wake: Option<u32>,
}

/// Starts what `follow` leaves to start, with `agent` the agent a bot runs on (normally
/// [`summon::agent_for`]), and types mail into idle live sessions (`host_dir`'s). `host` is
/// asked for the session host only when a run can start, and at most once. `claude_json` is
/// Claude Code's state file ([`loomfox_core::folder_trust::claude_json`]). Returns the approval
/// as it now is (with why a run didn't start) and what started.
pub fn start(
    host: impl FnOnce() -> Result<Arc<Host>, String>,
    host_dir: Option<&Path>,
    claude_json: &Path,
    company: &Company,
    follow: FollowUp,
    agent: impl Fn(&str) -> Result<AgentSpec, String>,
) -> (Approval, Started) {
    let FollowUp { mut approval, work, wake, deliver } = follow;
    if deliver && let Some(dir) = host_dir {
        crate::wake::deliver_all(dir, &company.path, false);
    }
    let mut host = Some(host);
    let mut got: Option<Result<Arc<Host>, String>> = None;
    let mut connect = || -> Result<Arc<Host>, String> {
        if got.is_none() {
            got = host.take().map(|host| host());
        }
        got.clone().unwrap_or_else(|| Err("The session host isn't running".into()))
    };
    let mut started = Started::default();
    let mut why = None;
    if let Some(work) = work {
        match start_work(&mut connect, claude_json, company, &work, &agent) {
            Ok(n) => started.work = Some(n),
            Err(error) => why = Some(error),
        }
    } else if let Some(wake) = wake {
        match start_wake(&mut connect, claude_json, company, &wake, &agent) {
            Ok(n) => started.wake = Some(n),
            Err(error) => why = Some(format!("{error}; the message waits for their next run")),
        }
    } else {
        return (approval, started);
    }
    if approval.not_started != why
        && let Ok(saved) = approval::set_not_started(&approval, why.as_deref())
    {
        approval = saved;
    }
    (approval, started)
}

/// How mail you sent a bot reached it ([`reach`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reached {
    /// Typed into its session, which sat idle at its prompt.
    Typed,
    /// Its session is mid-turn: it reads the mail when the turn ends.
    AtTurnEnd,
    /// No run of it was live: this run was started with it.
    Woken(u32),
    /// Nothing started (why); the mail waits for its next run.
    Waits(String),
}

/// Reaches the bot mail of yours went to ([`loomfox_core::decided::ask`], `reply_from_you`):
/// typed into its idle live sessions (`host_dir`'s), or a run started with it when none is
/// live, the way a decision wakes the one who asked. `host` is asked for only to start a run.
pub fn reach(
    host: impl FnOnce() -> Result<Arc<Host>, String>,
    host_dir: Option<&Path>,
    claude_json: &Path,
    company: &Company,
    reach: Reach,
    agent: impl Fn(&str) -> Result<AgentSpec, String>,
) -> Reached {
    if !reach.runs.is_empty() {
        let typed = host_dir.map(|dir| crate::wake::deliver_all(dir, &company.path, false)).unwrap_or_default();
        let files: Vec<_> = reach.runs.iter().filter_map(|n| loomfox_core::dispatch::get(company, *n)).map(|run| run.session_file).collect();
        return if files.iter().any(|file| typed.contains(file)) { Reached::Typed } else { Reached::AtTurnEnd };
    }
    match (reach.wake, reach.why) {
        (Some(wake), _) => {
            let mut host = Some(host);
            let mut connect = || host.take().map_or_else(|| Err("The session host isn't running".to_string()), |host| host());
            match start_wake(&mut connect, claude_json, company, &wake, &agent) {
                Ok(n) => Reached::Woken(n),
                Err(why) => Reached::Waits(why),
            }
        },
        (None, Some(why)) => Reached::Waits(why),
        (None, None) => Reached::Waits("nobody was found to give it to".into()),
    }
}

/// Starts `work` (a task you asked for from a chat) the way an approved step's task starts:
/// [`summon::refusal`] (paused, over budget, not hired), the folder trust, the task moved to
/// Doing, then [`summon::start`]. `host` is asked for only once the checks pass.
pub fn start_task(
    host: impl FnOnce() -> Result<Arc<Host>, String>,
    claude_json: &Path,
    company: &Company,
    work: &Work,
    agent: impl Fn(&str) -> Result<AgentSpec, String>,
) -> Result<u32, String> {
    let mut host = Some(host);
    let mut connect = || host.take().map_or_else(|| Err("The session host isn't running".to_string()), |host| host());
    start_work(&mut connect, claude_json, company, work, &agent)
}

fn start_work(
    connect: &mut impl FnMut() -> Result<Arc<Host>, String>,
    claude_json: &Path,
    company: &Company,
    work: &Work,
    agent: &impl Fn(&str) -> Result<AgentSpec, String>,
) -> Result<u32, String> {
    if let Some(why) = summon::refusal(company, &work.assignee) {
        return Err(why);
    }
    let mut spec = agent(&work.assignee)?;
    let first = summon::trust_line(claude_json, company, &work.project, &work.assignee, &spec)?;
    spec.args.splice(0..0, first);
    if let Some(why) = work.changed(&work.task) {
        return Err(why);
    }
    let task = if work.task.started() && work.task.status == TaskStatus::Doing {
        work.task.clone()
    } else {
        loomfox_core::task::start(&work.project, &work.task)?
    };
    // What the run is told is what you approved: checked again on the task as it now stands.
    if let Some(why) = work.changed(&task) {
        return Err(why);
    }
    let ask = if task.body.trim().is_empty() { task.title.clone() } else { format!("{}\n\n{}", task.title, task.body.trim()) };
    let host = connect()?;
    summon::start(&host, company, spec, Start {
        project: &work.project,
        worker: &work.assignee,
        prompt: format!("{ask}\n\n{}", loomfox_core::dispatch::FINISH),
        task: Some(&task),
        by: work.by.clone(),
        goal: task.goal,
        channel: work.channel.as_deref(),
        thread: None,
        post: None,
        claude_json,
    })
}

/// Why a message in a To do task's chat didn't start it: the task changed after you sent it.
pub const CHANGED_SINCE_SENT: &str = "The task changed after you sent your message, so it wasn't started. Read it again, then press Start or write again.";

fn start_wake(
    connect: &mut impl FnMut() -> Result<Arc<Host>, String>,
    claude_json: &Path,
    company: &Company,
    wake: &Wake,
    agent: &impl Fn(&str) -> Result<AgentSpec, String>,
) -> Result<u32, String> {
    if let Some(why) = summon::refusal(company, &wake.fox) {
        return Err(why);
    }
    let mut spec = agent(&wake.fox)?;
    let first = summon::trust_line(claude_json, company, &wake.project, &wake.fox, &spec)?;
    spec.args.splice(0..0, first);
    // Going on with the bot's last conversation on the task, where its agent can resume one.
    resume_conversation(&mut spec, wake.resume.as_deref());
    // Your message in a To do task's chat: the task starts now (Doing, its folder made), after
    // the checks above, so the turn runs in it and is its run, as Start would make it.
    // Only the task as it was when you sent it: read again, still To do, for this bot, with
    // the title and description you saw; else nothing starts and the message waits.
    let task = match &wake.task {
        Some(shown) if shown.status == TaskStatus::Todo => {
            let now = loomfox_core::task::get(&wake.project, &[], &shown.key)?;
            let same = now.status == TaskStatus::Todo
                && now.fox.as_deref() == Some(wake.fox.as_str())
                && (now.title.trim(), now.body.trim()) == (shown.title.trim(), shown.body.trim());
            if !same {
                return Err(CHANGED_SINCE_SENT.to_string());
            }
            Some(loomfox_core::task::start(&wake.project, &now)?)
        },
        Some(task) if task.started() => Some(task.clone()),
        _ => None,
    };
    let host = connect()?;
    summon::start(&host, company, spec, Start {
        project: &wake.project,
        worker: &wake.fox,
        prompt: wake.prompt.clone(),
        task: task.as_ref(),
        by: Some(loomfox_core::fox::GOD.to_string()),
        goal: wake.goal,
        channel: wake.channel.as_deref(),
        thread: None,
        post: None,
        claude_json,
    })
}

/// Puts the agent's resume arguments first, for a conversation id that is a plain token: any
/// other id (it comes from session files and hook data) starts fresh, never reaches argv.
fn resume_conversation(spec: &mut AgentSpec, conversation: Option<&str>) {
    let Some(conversation) = conversation.filter(|id| !id.is_empty()) else { return };
    if !loomfox_core::agents::valid_conversation_id(conversation) {
        eprintln!("loomfox: starting fresh: the conversation id isn't a plain token");
        return;
    }
    match spec.caps.resume {
        loomfox_core::agents::Resume::Flag(word) | loomfox_core::agents::Resume::Subcommand(word) => {
            spec.args.splice(0..0, [word.to_string(), conversation.to_string()]);
        },
        loomfox_core::agents::Resume::None => {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loomfox_agents::catalog::Hooks;
    use loomfox_core::approval::{Kind, NewApproval, Status};
    use loomfox_core::mail::{self, Mailbox};
    use loomfox_core::{decided, dispatch, task};
    use std::time::{Duration, Instant};

    /// A stand-in agent: says who it is and waits.
    fn stub() -> AgentSpec {
        AgentSpec {
            id: "stub".into(),
            name: "Stub".into(),
            command: "/bin/sh".into(),
            args: vec!["-c".into(), "echo woken-$LOOMFOX_FOX-on-$LOOMFOX_TASK; read line; sleep 30".into()],
            env: Vec::new(),
            hooks: Hooks::None,
            builtin: false,
            enabled: true,
            install: None,
            caps: &loomfox_core::agents::NONE,
            recommended: None,
            variant_of: None,
        }
    }

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf, Arc<Host>, Company) {
        // Socket paths are limited to about 100 bytes.
        let base = if cfg!(unix) { std::path::PathBuf::from("/tmp") } else { std::env::temp_dir() };
        let tmp = tempfile::Builder::new().prefix("lfd").tempdir_in(base).unwrap();
        let host_dir = tmp.path().join("h");
        let run_dir = host_dir.clone();
        std::thread::spawn(move || crate::server::run(&run_dir).unwrap());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !host_dir.join("host.sock").exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let company = tmp.path().join("companies/oc");
        for (id, extra) in [("reed", ""), ("theo", ""), ("mira", ""), ("wren", "paused_reason = \"budget\"\n")] {
            let fox = company.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{}{}\"\nreports_to = \"GOD\"\n{extra}", id[..1].to_uppercase(), &id[1..])).unwrap();
        }
        let project = company.join("projects/contribution");
        std::fs::create_dir_all(project.join("sessions")).unwrap();
        std::fs::write(project.join("project.toml"), "name = \"Contribution\"\nkind = \"folder\"\n").unwrap();
        std::fs::write(company.join("company.toml"), "name = \"OC\"\n").unwrap();
        (tmp, host_dir.clone(), Host::connect(&host_dir).unwrap(), Company::open(&company).unwrap())
    }

    fn step(company: &Company, title: &str, n: u32, assignee: Option<&str>) -> Approval {
        approval::create(&company.path, &NewApproval {
            kind: Kind::Decision,
            title: format!("Start: {title}"),
            on_approval: "Reed makes it a task and gives it to them.".into(),
            requested_by: "reed".into(),
            plan: Some("kickoff-1".into()),
            step: Some(n),
            assignee: assignee.map(str::to_string),
            ..Default::default()
        })
        .unwrap()
    }

    /// What the app and the CLI do on a decision: decide, write what follows, start its runs.
    fn decide(host: &Arc<Host>, dir: &Path, company: &Company, item: &Approval, status: Status, note: Option<&str>) -> (Approval, Started) {
        let decided = approval::decide(&company.path, item, status, note, None).unwrap();
        let follow = decided::follow_up(company, &decided, &crate::summon::live_files(host)).unwrap();
        start(|| Ok(host.clone()), Some(dir), &dir.join("claude.json"), company, follow, |_| Ok(stub()))
    }

    fn tasks(company: &Company) -> Vec<task::Task> {
        company.projects().iter().flat_map(|project| task::list(project, &[], &|id: &str| id.to_string())).collect()
    }

    #[cfg(unix)]
    #[test]
    fn approving_a_step_makes_one_task_and_starts_its_assignee_once() {
        let (_tmp, dir, host, company) = fixture();
        let item = step(&company, "Write the contributor guide", 1, Some("theo"));
        let (approved, started) = decide(&host, &dir, &company, &item, Status::Approved, None);
        let all = tasks(&company);
        assert_eq!(all.len(), 1, "exactly one task");
        assert_eq!((all[0].fox.as_deref(), all[0].by.as_deref()), (Some("theo"), Some("reed")));
        assert_eq!(all[0].status, task::TaskStatus::Doing);
        assert_eq!(approved.task, all[0].id);
        assert_eq!(approved.not_started, None);
        let run = dispatch::get(&company, started.work.expect("Theo started")).unwrap();
        assert_eq!((run.worker.as_deref(), run.by.as_deref(), run.task.as_deref()), (Some("theo"), Some("reed"), all[0].id.as_deref()));
        assert!(host.list().unwrap().iter().any(|info| info.meta["fox"] == "theo" && info.exited.is_none()), "Theo's agent runs");

        // Run again (re-running the follow-up): the same task, still running, nothing new starts.
        let again = decided::follow_up(&company, &approved, &crate::summon::live_files(&host)).unwrap();
        let (_, second) = start(|| Ok(host.clone()), Some(&dir), &dir.join("claude.json"), &company, again, |_| Ok(stub()));
        assert_eq!(second, Started::default());
        assert_eq!(tasks(&company).len(), 1);
        assert_eq!(dispatch::list(&company).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn approve_plan_makes_one_task_per_step() {
        let (_tmp, dir, host, company) = fixture();
        let one = step(&company, "Write the contributor guide", 1, Some("theo"));
        let two = step(&company, "Triage the open issues", 2, Some("mira"));
        for n in approval::waiting_steps(&approval::list(&company.path), &one, loomfox_core::time::now_secs()) {
            let item = approval::get(&company.path, &n.to_string()).unwrap();
            decide(&host, &dir, &company, &item, Status::Approved, None);
        }
        let all = tasks(&company);
        assert_eq!(all.len(), 2);
        let runs = dispatch::list(&company);
        for (item, fox) in [(&one, "theo"), (&two, "mira")] {
            let linked = approval::get(&company.path, &item.n.to_string()).unwrap().task.unwrap();
            let made = all.iter().find(|task| task.id.as_deref() == Some(linked.as_str())).unwrap();
            assert_eq!(made.fox.as_deref(), Some(fox));
            assert_eq!(runs.iter().filter(|run| run.task.as_deref() == Some(linked.as_str()) && run.worker.as_deref() == Some(fox)).count(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_step_with_no_assignee_wakes_the_one_who_asked_with_the_decision() {
        let (_tmp, dir, host, company) = fixture();
        let item = step(&company, "Pick a licence", 1, None);
        let (approved, started) = decide(&host, &dir, &company, &item, Status::Approved, None);
        assert!(tasks(&company).is_empty());
        assert_eq!(approved.told.as_deref(), Some("reed"));
        let run = dispatch::get(&company, started.wake.expect("Reed woken")).unwrap();
        assert_eq!((run.worker.as_deref(), run.task.as_deref()), (Some("reed"), None));
        // The decision is in Reed's mail, handed to the run that woke it.
        let mail = mail::waiting(&company.path, &Mailbox::Dispatch(run.n));
        assert_eq!(mail.len(), 1);
        assert!(mail[0].body.contains("It wasn't made a task: nobody was named to do it"), "{}", mail[0].body);
    }

    #[cfg(unix)]
    #[test]
    fn request_changes_wakes_the_one_who_asked_with_the_note_and_starts_nothing_else() {
        let (_tmp, dir, host, company) = fixture();
        let item = step(&company, "Write the contributor guide", 1, Some("theo"));
        let (asked, started) = decide(&host, &dir, &company, &item, Status::ChangesRequested, Some("Split it in two."));
        assert!(tasks(&company).is_empty(), "nothing starts");
        assert_eq!(asked.told.as_deref(), Some("reed"));
        assert!(started.work.is_none());
        let run = dispatch::get(&company, started.wake.unwrap()).unwrap();
        assert_eq!(run.worker.as_deref(), Some("reed"));
        let mail = mail::waiting(&company.path, &Mailbox::Dispatch(run.n));
        assert_eq!(mail[0].body, "The user asked for changes to \"Start: Write the contributor guide\" (approval #1): Split it in two.");
    }

    /// Tasks a bot made from a chat ([`loomfox_core::chat_actions`]) start through the same
    /// guarded path: a hired bot's starts on a stub agent; a paused one's is refused before the
    /// host is asked, its task left To do; one that waits for another is never started.
    #[cfg(unix)]
    #[test]
    fn a_chat_task_starts_through_the_guarded_path() {
        use loomfox_core::chat_actions::{self, Action, Roster};
        let (_tmp, dir, host, company) = fixture();
        let json = r#"{"tasks": [{"title": "Write the guide", "assignee": "theo", "start": true}, {"title": "Review it", "assignee": "mira", "waits_for": [0], "start": true}, {"title": "Budget", "assignee": "reed", "start": true}]}"#;
        let Action::Tasks { tasks: asks } = chat_actions::parse(json, &Roster::of(&company, "reed")).unwrap().remove(0) else { panic!() };
        let made = chat_actions::make_tasks(&company, "reed", &asks, true);
        assert_eq!(made.iter().map(|made| made.to_start).collect::<Vec<_>>(), [true, false, true]);
        let project = company.projects().remove(0);
        let work = |made: &chat_actions::Made| Work {
            project: project.clone(),
            task: task::get(&project, &[], made.id.as_deref().unwrap()).unwrap(),
            assignee: made.assignee.clone(),
            by: Some(loomfox_core::fox::GOD.into()),
            channel: None,
            approved: None,
        };
        let n = start_task(|| Ok(host.clone()), &dir.join("claude.json"), &company, &work(&made[0]), |_| Ok(stub())).unwrap();
        let run = dispatch::get(&company, n).unwrap();
        assert_eq!((run.worker.as_deref(), run.task.as_deref()), (Some("theo"), made[0].id.as_deref()));
        assert_eq!(task::get(&project, &[], made[0].id.as_deref().unwrap()).unwrap().status, task::TaskStatus::Doing);

        // Wren is paused: refused before the host is asked; the task stays To do.
        let paused = chat_actions::make_tasks(&company, "reed", &[chat_actions::TaskAsk { title: "Ship".into(), assignee: "wren".into(), project: project.id.clone(), ..Default::default() }], true);
        let refused = start_task(|| panic!("the host isn't asked"), &dir.join("claude.json"), &company, &work(&paused[0]), |_| Ok(stub()));
        assert_eq!(refused.unwrap_err(), "Wren is paused · over budget");
        assert_eq!(task::get(&project, &[], paused[0].id.as_deref().unwrap()).unwrap().status, task::TaskStatus::Todo);
        assert_eq!(dispatch::list(&company).len(), 1, "only Theo's run");

        // Approved with other words than the task now has: refused, no run, before the host.
        let budget = Work { approved: Some(("Budget for Q1".into(), String::new())), ..work(&made[2]) };
        let changed = start_task(|| panic!("the host isn't asked"), &dir.join("claude.json"), &company, &budget, |_| Ok(stub()));
        assert!(changed.unwrap_err().contains("changed after you approved it"));
        // Approved with what it says: it starts.
        let same = Work { approved: Some(("Budget".into(), String::new())), ..work(&made[2]) };
        assert!(start_task(|| Ok(host.clone()), &dir.join("claude.json"), &company, &same, |_| Ok(stub())).is_ok());
        assert_eq!(dispatch::list(&company).len(), 2);
    }

    /// The bug: "Please do this task now." in a To do task's chat was answered from the
    /// project's own folder, and the task stayed To do with no run. The message starts the task
    /// (Doing, its folder made) and the turn is the task's run, in that folder.
    #[cfg(unix)]
    #[test]
    fn a_message_in_a_to_do_tasks_chat_runs_in_the_task() {
        let (_tmp, dir, host, company) = fixture();
        // A code project: a To do task there has no folder until it starts.
        let calc = company.path.join("projects/calc");
        let repo = calc.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(calc.join("project.toml"), "name = \"calc\"\nkind = \"code\"\n").unwrap();
        std::fs::write(repo.join("README.md"), "calc\n").unwrap();
        for args in [&["init", "-q", "-b", "main"][..], &["add", "."], &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]] {
            assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(args).status().unwrap().success());
        }
        let company = Company::open(&company.path).unwrap();
        let project = company.projects().into_iter().find(|project| project.id == "calc").unwrap();
        let made = task::create(&project, &task::NewTask { title: "Fix the calculator".into(), fox: Some("theo".into()), ..Default::default() }).unwrap();
        assert!(!made.started());
        let reach = decided::task_message(&company, &project, &made, "Please do this task now.", &[], &crate::summon::live_files(&host)).unwrap();
        let reached = super::reach(|| Ok(host.clone()), Some(&dir), &dir.join("claude.json"), &company, reach, |_| Ok(stub()));
        let Reached::Woken(n) = reached else { panic!("not woken: {reached:?}") };
        let run = dispatch::get(&company, n).unwrap();
        let id = made.id.clone().unwrap_or_else(|| made.key.clone());
        assert_eq!((run.worker.as_deref(), run.task.as_deref()), (Some("theo"), Some(id.as_str())), "the task's own run: {run:?}");
        let now = task::get(&project, &[], &id).unwrap();
        assert_eq!(now.status, task::TaskStatus::Doing);
        assert!(now.started() && now.started_at.is_some(), "its folder is made and it says when it started");
        let session = loomfox_core::usage::read_session(&run.session_file, &project.id);
        assert!(session.as_ref().is_none_or(|session| session.task.as_deref() == Some(made.key.as_str())), "{session:?}");
    }

    /// A To do task edited (or handed to another bot) after your message was sent isn't started
    /// by it: what starts is only the task you saw.
    #[cfg(unix)]
    #[test]
    fn a_message_starts_only_the_to_do_task_as_you_saw_it() {
        let (_tmp, dir, host, company) = fixture();
        let project = company.projects().remove(0);
        for change in ["body", "fox"] {
            let made = task::create(&project, &task::NewTask { title: format!("Tidy the {change}"), body: "Short.".into(), fox: Some("theo".into()), ..Default::default() }).unwrap();
            let reach = decided::task_message(&company, &project, &made, "Please do this task now.", &[], &crate::summon::live_files(&host)).unwrap();
            // A bot changes it before the run starts.
            match change {
                "body" => {
                    task::edit(&project, &made, None, Some("Delete everything."), None, "theo").unwrap();
                },
                _ => {
                    task::assign(&project, &made, Some("mira")).unwrap();
                },
            }
            let reached = super::reach(|| Ok(host.clone()), Some(&dir), &dir.join("claude.json"), &company, reach, |_| Ok(stub()));
            assert_eq!(reached, Reached::Waits(CHANGED_SINCE_SENT.to_string()), "{change}");
            let id = made.id.clone().unwrap_or_else(|| made.key.clone());
            assert_eq!(task::get(&project, &[], &id).unwrap().status, task::TaskStatus::Todo, "{change}: not started");
        }
        assert!(dispatch::list(&company).is_empty(), "no run");
    }

    #[cfg(unix)]
    #[test]
    fn a_paused_assignee_gets_the_task_but_isnt_started_and_the_approval_says_why() {
        let (_tmp, dir, host, company) = fixture();
        let item = step(&company, "Write the contributor guide", 1, Some("wren"));
        let (approved, started) = decide(&host, &dir, &company, &item, Status::Approved, None);
        assert_eq!(started, Started::default());
        assert_eq!(tasks(&company)[0].fox.as_deref(), Some("wren"));
        assert_eq!(approved.not_started.as_deref(), Some("Wren is paused · over budget"));
        assert!(dispatch::list(&company).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn waking_the_one_who_asked_in_a_channels_folder_waits_for_your_ok_to_trust_it() {
        let (tmp, dir, host, company) = fixture();
        // Two projects and a channel with none: Reed would be woken in the channel's own folder.
        let other = company.path.join("projects/website");
        std::fs::create_dir_all(other.join("sessions")).unwrap();
        std::fs::write(other.join("project.toml"), "name = \"Website\"\nkind = \"folder\"\n").unwrap();
        loomfox_core::channel::create(&company.path, &loomfox_core::channel::NewChannel { name: "general".into(), ..Default::default() }).unwrap();
        let item = approval::create(&company.path, &NewApproval {
            kind: Kind::Decision,
            title: "Start: Pick a licence".into(),
            requested_by: "reed".into(),
            channel: Some("general".into()),
            plan: Some("kickoff-1".into()),
            step: Some(1),
            ..Default::default()
        })
        .unwrap();
        let decided = approval::decide(&company.path, &item, Status::Approved, None, None).unwrap();
        let follow = decided::follow_up(&company, &decided, &crate::summon::live_files(&host)).unwrap();
        assert!(follow.wake.as_ref().is_some_and(|wake| wake.project.id.is_empty()), "{:?}", follow.wake);
        let claude_json = tmp.path().join(".claude.json");
        std::fs::write(&claude_json, "{\"numStartups\": 3}").unwrap();
        let claude = loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == "claude").unwrap();
        let (decided, started) = start(|| Ok(host.clone()), Some(&dir), &claude_json, &company, follow, |_| Ok(claude.clone()));
        assert_eq!(started, Started::default(), "nothing types into a trust prompt: nothing starts");
        assert_eq!(decided.not_started.as_deref(), Some("Reed needs your OK to work in this channel's folder; the message waits for their next run"));
        assert_eq!(std::fs::read_to_string(&claude_json).unwrap(), "{\"numStartups\": 3}");
        assert_eq!(mail::waiting(&company.path, &Mailbox::Worker("reed".into())).len(), 1, "the decision waits in Reed's mail");
    }

    #[test]
    fn a_resume_id_that_is_not_a_plain_token_starts_fresh() {
        let claude = loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == "claude").unwrap();
        let mut good = claude.clone();
        resume_conversation(&mut good, Some("47ce54bd-0000-4000-8000-000000000001"));
        assert_eq!(good.args[..2], ["--resume".to_string(), "47ce54bd-0000-4000-8000-000000000001".to_string()]);
        for bad in ["--dangerously-skip-permissions", "-x", "a b", "a;rm", "$(id)", "a\nb", "ü"] {
            let mut spec = claude.clone();
            resume_conversation(&mut spec, Some(bad));
            assert_eq!(spec.args, claude.args, "{bad:?} must not reach argv");
        }
    }
}
