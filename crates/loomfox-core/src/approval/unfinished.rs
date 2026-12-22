//! Answers that fail, stop partway or are cut short: what the approval says, and what trying
//! again does.

use std::path::PathBuf;

use super::outcome::{self, State};
use super::*;
use crate::decided::{answer, retry};
use crate::mail::{self, Mailbox};
use crate::platform;
use crate::Company;

fn place() -> (tempfile::TempDir, Company) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("globe/companies/co");
    for id in ["fern", "ivy", "reed"] {
        let fox = path.join("foxes").join(id);
        std::fs::create_dir_all(&fox).unwrap();
        let pending = if id == "ivy" { "status = \"pending\"\n" } else { "" };
        std::fs::write(fox.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n{pending}")).unwrap();
    }
    std::fs::create_dir_all(path.join("projects")).unwrap();
    std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
    (dir, Company::open(&path).unwrap())
}

fn now(company: &Company, item: &Approval) -> Approval {
    get(&company.path, &item.n.to_string()).unwrap()
}

fn hire(company: &Company) -> Approval {
    create(&company.path, &NewApproval {
        kind: Kind::Hire,
        title: "Hire Ivy".into(),
        requested_by: "fern".into(),
        hire: Some(Hire { fox: "ivy".into(), name: "Ivy".into(), reports_to: "fern".into(), ..Hire::default() }),
        ..NewApproval::default()
    })
    .unwrap()
}

/// A held message to `boxes`.
fn held(company: &Company, boxes: &[&str]) -> Approval {
    create(&company.path, &NewApproval {
        kind: Kind::Decision,
        title: "Message three".into(),
        requested_by: "fern".into(),
        mail: Some(HeldMail {
            from: "worker:fern".into(),
            from_name: "Fern".into(),
            subject: "Stand-up".into(),
            body: "At ten.".into(),
            to: "@project:p".into(),
            boxes: boxes.iter().map(|id| format!("worker:{id}")).collect(),
            kind: Some(mail::Kind::Message),
            task: None,
            reply_to: None,
        }),
        ..NewApproval::default()
    })
    .unwrap()
}

/// A file where `id`'s mailbox should be, so nothing can be put in it.
fn block(company: &Company, id: &str) -> PathBuf {
    let file = mail::root(&company.path).join(format!("worker-{id}"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "").unwrap();
    file
}

fn got(company: &Company, id: &str) -> usize {
    let mailbox = Mailbox::Worker(id.into());
    let mails = mail::waiting(&company.path, &mailbox).into_iter().chain(mail::delivered(&company.path, &mailbox));
    mails.filter(|mail| mail.subject == "Stand-up").count()
}

/// As a Loomfox that is gone left it: its pid is another program's by now.
fn cut_short(item: &Approval) {
    update(item, |meta| {
        let outcome = meta.outcome.as_mut().unwrap();
        outcome.state = State::Doing;
        outcome.born = Some("long ago".into());
    })
    .unwrap();
}

#[test]
fn nothing_done_waits_again_with_the_try_kept() {
    let (dir, company) = place();
    let item = hire(&company);
    let away = dir.path().join("away");
    std::fs::rename(company.path.join("foxes/ivy"), &away).unwrap();
    let why = answer(&company, &item, Status::Approved, Some("Welcome"), None, &[]).unwrap_err();
    let after = now(&company, &item);
    assert_eq!((after.status, after.outcome.clone(), after.decision_note.clone(), after.not_started.clone()), (Status::Pending, None, None, None));
    assert_eq!(after.tries, [Try { by: "GOD".into(), at: after.tries[0].at.clone(), answer: Status::Approved, note: Some("Welcome".into()), reason: why }]);

    std::fs::rename(&away, company.path.join("foxes/ivy")).unwrap();
    // The page still shows it as it was before the try.
    answer(&company, &item, Status::Approved, None, None, &[]).unwrap();
    let done = now(&company, &item);
    assert_eq!((done.status, done.carried(), done.tries.len()), (Status::Approved, Carried::Done, 1));
    assert!(!crate::fox::is_pending(&company.path, "ivy").unwrap());
}

#[test]
fn a_decline_that_moved_the_folder_counts_it_as_moved() {
    let (dir, company) = place();
    let item = hire(&company);
    let trash = dir.path().join("trash");
    let taken = outcome::answer(&company.path, &item, Status::Declined, None, Some(&trash)).unwrap();
    cut_short(&taken);
    let seen = now(&company, &item);
    assert_eq!(seen.carried(), Carried::Unknown);
    retry(&company, &seen, true, Some(&trash), &[]).unwrap();
    assert_eq!(now(&company, &item).carried(), Carried::Done);
    assert_eq!(std::fs::read_dir(&trash).unwrap().count(), 1);
}

#[test]
fn a_connector_given_in_part_stays_answered_until_you_try_again() {
    let (dir, company) = place();
    let id = crate::worker::catalog().iter().find(|entry| crate::worker::entry(&entry.id).is_some()).unwrap().id.clone();
    let item = create(&company.path, &NewApproval {
        kind: Kind::Connector,
        title: "Connect it".into(),
        requested_by: "reed".into(),
        connector: Some(ConnectorAsk { id: id.clone(), fox: "reed".into(), access: "read".into() }),
        ..NewApproval::default()
    })
    .unwrap();
    let away = dir.path().join("away");
    std::fs::rename(company.path.join("foxes/reed"), &away).unwrap();
    let why = answer(&company, &item, Status::Approved, None, None, &[]).unwrap_err();
    let half = now(&company, &item);
    assert_eq!((half.status, half.carried(), half.outcome.as_ref().unwrap().reason.clone()), (Status::Approved, Carried::Failed, why));
    assert!(answer(&company, &half, Status::Declined, None, None, &[]).unwrap_err().contains("already decided"));

    std::fs::rename(&away, company.path.join("foxes/reed")).unwrap();
    retry(&company, &half, false, None, &[]).unwrap();
    let done = now(&company, &item);
    assert_eq!((done.status, done.carried(), done.tries.len()), (Status::Approved, Carried::Done, 1));
    assert_eq!(crate::worker::usable_connectors(&company.path).iter().filter(|each| each.id == id).count(), 1);
}

#[test]
fn a_message_that_reached_some_goes_only_to_the_rest() {
    let (_dir, company) = place();
    let item = held(&company, &["a", "b", "c"]);
    let file = block(&company, "c");
    answer(&company, &item, Status::Approved, None, None, &[]).unwrap_err();
    let half = now(&company, &item);
    assert_eq!((half.carried(), outcome::sent_of(&half)), (Carried::Failed, Some((2, 3))));
    // It fails again: the same two have it, once.
    retry(&company, &half, false, None, &[]).unwrap_err();
    assert_eq!([got(&company, "a"), got(&company, "b")], [1, 1]);
    // What you were shown is not how it is now.
    assert!(retry(&company, &half, false, None, &[]).unwrap_err().contains("changed since it was shown"));

    std::fs::remove_file(file).unwrap();
    let answered = retry(&company, &now(&company, &item), false, None, &[]).unwrap();
    assert_eq!(answered.sent, Some(3));
    assert_eq!([got(&company, "a"), got(&company, "b"), got(&company, "c")], [1, 1, 1]);
    let done = now(&company, &item);
    assert_eq!((done.carried(), done.tries.len()), (Carried::Done, 2));
}

#[test]
fn a_message_that_reached_nobody_waits_for_you_again() {
    let (_dir, company) = place();
    let item = held(&company, &["a", "b"]);
    block(&company, "a");
    answer(&company, &item, Status::Approved, None, None, &[]).unwrap_err();
    let after = now(&company, &item);
    assert_eq!((after.status, after.outcome, after.tries.len()), (Status::Pending, None, 1));
}

/// Sent, but Loomfox stopped before it noted who has it.
#[test]
fn a_message_sent_but_not_noted_is_not_sent_again() {
    let (_dir, company) = place();
    let item = held(&company, &["a", "b"]);
    let taken = outcome::answer(&company.path, &item, Status::Approved, None, None).unwrap();
    crate::orchestrate::send_held(&company, &taken, &[]).unwrap();
    // `a`'s was handed over meanwhile, and nothing is noted.
    mail::take(&company.path, &Mailbox::Worker("a".into()));
    update(&item, |meta| meta.outcome.as_mut().unwrap().sent.clear()).unwrap();
    cut_short(&item);
    retry(&company, &now(&company, &item), true, None, &[]).unwrap();
    assert_eq!([got(&company, "a"), got(&company, "b")], [1, 1]);
}

#[test]
fn while_its_loomfox_runs_nobody_else_takes_it_up_however_old_it_is() {
    let (_dir, company) = place();
    let item = held(&company, &["a"]);
    outcome::answer(&company.path, &item, Status::Approved, None, None).unwrap();
    update(&item, |meta| meta.outcome.as_mut().unwrap().started = "2020-01-01T00:00:00Z".into()).unwrap();
    let seen = now(&company, &item);
    assert_eq!((seen.carried(), seen.unfinished()), (Carried::Doing, false));
    for refused in [retry(&company, &seen, true, None, &[]).unwrap_err(), answer(&company, &item, Status::Declined, None, None, &[]).unwrap_err()] {
        assert!(refused.contains("still being carried out"), "{refused}");
    }
    assert_eq!(got(&company, "a"), 0);
}

#[test]
fn how_far_it_got_isnt_known_once_its_loomfox_is_gone() {
    let (_dir, company) = place();
    let item = held(&company, &["a", "b", "c"]);
    let file = block(&company, "c");
    answer(&company, &item, Status::Approved, None, None, &[]).unwrap_err();
    std::fs::remove_file(file).unwrap();
    cut_short(&item);
    let seen = now(&company, &item);
    assert_eq!(seen.carried(), Carried::Unknown);
    let warned = retry(&company, &seen, false, None, &[]).unwrap_err();
    assert!(warned.contains("can't tell how far it got") && warned.contains("2 of 3"), "{warned}");
    assert_eq!(now(&company, &item), seen, "a warning changes nothing");
    retry(&company, &seen, true, None, &[]).unwrap();
    assert_eq!([got(&company, "a"), got(&company, "b"), got(&company, "c")], [1, 1, 1]);

    // A process that runs, with nothing to know it by.
    let item = held(&company, &["d"]);
    outcome::answer(&company.path, &item, Status::Approved, None, None).unwrap();
    update(&item, |meta| meta.outcome.as_mut().unwrap().born = None).unwrap();
    let seen = now(&company, &item);
    assert_eq!(seen.carried(), Carried::CantCheck);
    assert!(retry(&company, &seen, false, None, &[]).unwrap_err().contains("can't check whether"));
}

#[test]
fn of_two_who_try_again_one_does() {
    let (_dir, company) = place();
    let item = held(&company, &["a"]);
    outcome::answer(&company.path, &item, Status::Approved, None, None).unwrap();
    cut_short(&item);
    let seen = now(&company, &item);
    outcome::take_up(&company.path, &seen, true, None).unwrap();
    assert!(outcome::take_up(&company.path, &seen, true, None).unwrap_err().contains("still being carried out"));
}

#[test]
fn work_that_ends_without_a_word_is_not_being_carried_out() {
    let (dir, company) = place();
    let state = dir.path().join("state/trusted-repos.toml");
    crate::git::use_trust_file_on_this_thread(state.clone());
    let item = held(&company, &["a"]);
    let taken = outcome::answer(&company.path, &item, Status::Approved, None, None).unwrap();
    std::thread::spawn(move || {
        crate::git::use_trust_file_on_this_thread(state);
        let _watched = outcome::Carrying::new(&taken);
        panic!("on the way");
    })
    .join()
    .unwrap_err();
    assert_eq!(now(&company, &item).carried(), Carried::Failed);
}

/// A Loomfox from before outcomes reads the file, and drops what it doesn't know when it
/// changes it: the plain line stays.
#[test]
fn an_older_loomfox_reads_it_and_leaves_a_line_that_says_so() {
    let (_dir, company) = place();
    let item = held(&company, &["a", "b"]);
    block(&company, "b");
    ask(&item, "GOD", "Why now?").unwrap();
    answer(&company, &now(&company, &item), Status::Approved, None, None, &[]).unwrap_err();
    let half = now(&company, &item);
    assert_eq!((half.questions.len(), half.not_started.clone()), (1, None), "beside an outcome the line says nothing");
    let text = std::fs::read_to_string(&half.file).unwrap();
    let (meta, body) = parse_file(&text).unwrap();
    assert_eq!(render(&meta, &body).unwrap(), text, "written and read back the same");

    let front = text.strip_prefix("+++\n").unwrap().split("\n+++").next().unwrap();
    let mut old: toml::Table = toml::from_str(front).unwrap();
    // The fields main has.
    let known = ["kind", "title", "summary", "on_approval", "risks", "requested_by", "channel", "project", "task", "files", "decide_by", "status", "snoozed_until", "asked", "decision_note", "decided_at", "created", "plan", "step", "assignee", "told", "not_started", "hire", "mail", "workflow", "browser", "connector", "access", "simulator", "questions"];
    old.retain(|field, _| known.contains(&field));
    std::fs::write(&half.file, format!("+++\n{}+++\n", toml::to_string(&old).unwrap())).unwrap();
    let left = now(&company, &item);
    assert_eq!((left.status, left.outcome, left.not_started.as_deref()), (Status::Approved, None, Some(outcome::CANT_TELL)));
}

#[test]
fn a_command_whose_bot_was_never_told_says_it_was_told_no() {
    let (_dir, company) = place();
    let input = serde_json::json!({ "command": "npm test" });
    let hash = command::call_hash("Bash", "/x", "npm test", &input);
    let file = |session: &str| {
        ask_command(&company.path, &NewCommandAsk {
            fox: "fern".into(),
            name: "Fern".into(),
            agent: "Claude Code".into(),
            tool: "Bash".into(),
            input: input.clone(),
            target: "npm test".into(),
            cwd: "/x".into(),
            session: Some(session.into()),
            wait_secs: 600,
            ..NewCommandAsk::default()
        })
        .unwrap()
    };
    // Saved as allowed, and stopped before the bot was told.
    let stopped = |item: &Approval| {
        update(item, |meta| {
            meta.status = Status::Approved;
            meta.decision_note = Some(ALLOWED_ONCE.into());
            outcome::telling(meta);
            meta.outcome.as_mut().unwrap().born = Some("long ago".into());
        })
        .unwrap()
    };
    let item = stopped(&file("/s/a.jsonl"));
    assert_eq!((item.carried(), item.can_retry()), (Carried::Unknown, false));
    command::expire_command(&item, 9).unwrap();
    let after = now(&company, &item);
    assert_eq!((after.status, after.carried(), after.tries.len()), (Status::Declined, Carried::Done, 1));

    // The bot stopped waiting instead.
    let item = stopped(&file("/s/b.jsonl"));
    command::close_session_commands(&company.path, "/s/b.jsonl");
    assert_eq!(now(&company, &item).status, Status::Declined);

    // Told, and stopped before the request said so: the answer stands.
    let item = file("/s/c.jsonl");
    answer_command(&company.path, item.n, CommandAnswer::Once, &hash).unwrap();
    assert_eq!(now(&company, &item).carried(), Carried::Done);
    let item = stopped(&item);
    command::expire_command(&item, 9).unwrap();
    assert_eq!(now(&company, &item).status, Status::Approved);
    assert_eq!(command::private_decision(&company.path, item.n, "/s/c.jsonl", &hash), Some(true));
    command::heard(&company.path, item.n);
    assert_eq!(now(&company, &item).carried(), Carried::Done);
}

#[test]
fn a_process_is_known_by_its_start_too() {
    let me = std::process::id();
    let born = platform::process_born(me);
    assert!(born.is_some());
    assert_eq!(platform::still_running(me, born.as_deref()), platform::Running::Yes);
    assert_eq!(platform::still_running(me, Some("another start")), platform::Running::No);
    assert_eq!(platform::still_running(me, None), platform::Running::CantTell);
    let mut child = platform::command(std::env::current_exe().unwrap()).arg("--list").stdout(std::process::Stdio::null()).spawn().unwrap();
    let (pid, born) = (child.id(), platform::process_born(child.id()));
    child.wait().unwrap();
    assert_eq!(platform::still_running(pid, born.as_deref()), platform::Running::No);
}
