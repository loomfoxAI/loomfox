//! Two writers on one approval at the same moment: no answer is lost, and the first stands.

use std::path::{Path, PathBuf};
use std::sync::{Barrier, mpsc};
use std::time::Duration;

use super::*;

/// A company, and the state folder its threads share (each test thread otherwise has its own).
struct Place {
    _dir: tempfile::TempDir,
    company: PathBuf,
    state: PathBuf,
}

impl Place {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(company.join("projects")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        let place = Self { company, state: dir.path().join("state/trusted-repos.toml"), _dir: dir };
        place.here();
        place
    }

    /// This thread keeps its locks and records where the others do.
    fn here(&self) {
        crate::git::use_trust_file_on_this_thread(self.state.clone());
    }

    fn post(&self) -> Approval {
        create(&self.company, &NewApproval { kind: Kind::Publish, title: "Publish the post".into(), requested_by: "fern".into(), ..NewApproval::default() }).unwrap()
    }

    fn command(&self) -> (Approval, String) {
        let input = serde_json::json!({ "command": "npm test" });
        let hash = command::call_hash("Bash", "/x", "npm test", &input);
        let item = ask_command(&self.company, &NewCommandAsk {
            fox: "fern".into(),
            name: "Fern".into(),
            agent: "Claude Code".into(),
            tool: "Bash".into(),
            input,
            target: "npm test".into(),
            cwd: "/x".into(),
            session: Some("/s/a.jsonl".into()),
            wait_secs: 600,
            ..NewCommandAsk::default()
        })
        .unwrap();
        (item, hash)
    }

    fn now(&self, item: &Approval) -> Approval {
        get(&self.company, &item.n.to_string()).unwrap()
    }

    /// Runs `other` while a small edit of `item` is held between its read and its write.
    fn during_an_edit<T: Send>(&self, item: &Approval, other: impl FnOnce() -> T + Send) -> T {
        let (read, has_read) = mpsc::channel();
        let (done, is_done) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                self.here();
                update(item, |meta| {
                    read.send(()).unwrap();
                    // Long enough for the other to have written, if nothing holds it off.
                    let _ = is_done.recv_timeout(Duration::from_millis(400));
                    meta.asked = Some("reed".into());
                })
                .unwrap();
            });
            has_read.recv().unwrap();
            let out = other();
            let _ = done.send(());
            out
        })
    }

    /// Both at once; the two results.
    fn both<T: Send>(&self, a: impl FnOnce() -> T + Send, b: impl FnOnce() -> T + Send) -> [T; 2] {
        let start = Barrier::new(2);
        let run = |what: Box<dyn FnOnce() -> T + Send + '_>| {
            self.here();
            start.wait();
            what()
        };
        std::thread::scope(|scope| {
            let a = scope.spawn(|| run(Box::new(a)));
            let b = scope.spawn(|| run(Box::new(b)));
            [a.join().unwrap(), b.join().unwrap()]
        })
    }
}

fn private_answer(company: &Path, n: u32, hash: &str) -> Option<bool> {
    command::private_decision(company, n, "/s/a.jsonl", hash)
}

#[test]
fn a_decision_during_a_small_edit_is_kept_with_the_edit() {
    let place = Place::new();
    let item = place.post();
    place.during_an_edit(&item, || decide(&place.company, &item, Status::Approved, Some("Go."), None)).unwrap();
    let now = place.now(&item);
    assert_eq!((now.status, now.decision_note.as_deref(), now.asked.as_deref()), (Status::Approved, Some("Go."), Some("reed")));
}

#[test]
fn a_command_answer_during_a_small_edit_is_kept_with_the_edit() {
    let place = Place::new();
    let (item, hash) = place.command();
    place.during_an_edit(&item, || answer_command(&place.company, item.n, CommandAnswer::Once, &hash)).unwrap();
    let now = place.now(&item);
    assert_eq!((now.status, now.asked.as_deref()), (Status::Approved, Some("reed")));
}

/// Of two decisions at the same moment, one is written and the other is told so.
#[test]
fn the_first_of_two_decisions_stands() {
    let place = Place::new();
    for round in 0..25 {
        let item = place.post();
        let [yes, no] = place.both(
            || decide(&place.company, &item, Status::Approved, Some("Yes."), None),
            || decide(&place.company, &item, Status::Declined, Some("No."), None),
        );
        let (won, lost) = if yes.is_ok() { (yes, no) } else { (no, yes) };
        assert_eq!(won.unwrap().status, place.now(&item).status, "round {round}");
        assert!(lost.is_err_and(|why| why.contains("already decided")), "round {round}: both were taken");
    }
}

/// The same for a command, where the bot must be told the answer the request shows.
#[test]
fn the_first_of_two_command_answers_stands_and_is_what_the_bot_is_told() {
    let place = Place::new();
    for round in 0..25 {
        let (item, hash) = place.command();
        let [once, deny] = place.both(
            || answer_command(&place.company, item.n, CommandAnswer::Once, &hash),
            || answer_command(&place.company, item.n, CommandAnswer::Deny, ""),
        );
        assert!(once.is_ok() != deny.is_ok(), "round {round}: {once:?} {deny:?}");
        let allowed = place.now(&item).status == Status::Approved;
        assert_eq!((allowed, private_answer(&place.company, item.n, &hash)), (once.is_ok(), Some(once.is_ok())), "round {round}");
    }
}

/// A request that times out as you answer it is one or the other, never both.
#[test]
fn an_answer_as_a_command_times_out_is_kept_or_refused() {
    let place = Place::new();
    for round in 0..25 {
        let (item, hash) = place.command();
        let [answered, told_no] = place.both(
            || answer_command(&place.company, item.n, CommandAnswer::Once, &hash).is_ok(),
            || command::expire_command(&item, 9).unwrap().status == Status::Declined,
        );
        let now = place.now(&item);
        assert_eq!((now.status == Status::Approved, told_no), (answered, !answered), "round {round}: {:?}", now.decision_note);
        assert_eq!(private_answer(&place.company, item.n, &hash).is_some(), answered, "round {round}");
    }
}

/// Its turn ending never turns an answer you gave into "gone".
#[test]
fn a_turn_ending_as_you_answer_leaves_the_answer() {
    let place = Place::new();
    for round in 0..25 {
        let (item, hash) = place.command();
        let [answered, _] = place.both(
            || answer_command(&place.company, item.n, CommandAnswer::Once, &hash).is_ok(),
            || {
                command::close_session_commands(&place.company, "/s/a.jsonl");
                true
            },
        );
        assert_eq!(place.now(&item).status == Status::Approved, answered, "round {round}");
    }
}

#[test]
fn a_second_reply_to_a_question_is_kept_after_the_first() {
    let place = Place::new();
    let (item, ix) = ask(&place.post(), "GOD", "Local or remote?").unwrap();
    answer(&item, Some(ix), "Remote.").unwrap();
    answer(&item, Some(ix), "Nadia checks each one.").unwrap();
    answer(&item, None, "On GitHub.").unwrap();
    assert_eq!(place.now(&item).questions[ix].answer.as_deref(), Some("Remote.\n\nNadia checks each one.\n\nOn GitHub."));
}

/// A hire's folder follows the answer that stands, whichever it is.
#[test]
fn only_the_answer_that_stands_is_carried_out() {
    let place = Place::new();
    let trash = place.company.with_file_name("trash");
    for round in 0..15 {
        let new = crate::fox::NewFox { name: format!("Bot {round}"), ..Default::default() };
        let (item, id) = file_hire(&place.company, &new, "Busy.", None, "fern", None, None).unwrap();
        place.both(|| decide(&place.company, &item, Status::Approved, None, Some(&trash)).is_ok(), || decide(&place.company, &item, Status::Declined, None, Some(&trash)).is_ok());
        let hired = place.company.join("foxes").join(&id).is_dir();
        assert_eq!(hired, place.now(&item).status == Status::Approved, "round {round}");
    }
}

/// An answer nothing came of isn't one: you are told why, and the request still waits as it was.
#[test]
fn an_answer_that_cant_be_carried_out_leaves_the_request_waiting() {
    let place = Place::new();
    let trash = place.company.with_file_name("trash");
    let new = crate::fox::NewFox { name: "Wren".into(), ..Default::default() };
    let (item, _) = file_hire(&place.company, &new, "Busy.", None, "fern", None, None).unwrap();
    std::fs::write(&trash, "in the way").unwrap();
    let why = decide(&place.company, &item, Status::Declined, None, Some(&trash)).unwrap_err();
    assert!(why.contains("trash"), "{why}");
    let after = place.now(&item);
    assert_eq!(Approval { tries: Vec::new(), ..after.clone() }, item);
    assert_eq!((after.tries.len(), after.tries[0].answer), (1, Status::Declined), "the try is kept");
    std::fs::remove_file(&trash).unwrap();
    let done = decide(&place.company, &item, Status::Declined, None, Some(&trash)).unwrap();
    assert_eq!((done.status, done.not_started), (Status::Declined, None));
}

/// A snooze, a question or an edit from a copy read before you decided changes nothing.
#[test]
fn an_old_copy_never_undoes_a_decision() {
    let place = Place::new();
    let old = place.post();
    decide(&place.company, &old, Status::Declined, None, None).unwrap();
    let decided = place.now(&old);
    assert!(snooze(&old, "2099-01-01T00:00:00Z").unwrap_err().contains("already decided"));
    assert!(ask(&old, "GOD", "Why?").unwrap_err().contains("already decided"));
    assert_eq!(place.now(&old), decided);
}

/// Two bots waiting on one folder at the same moment are both on its one request.
#[test]
fn two_bots_asking_for_a_folder_at_once_both_wait_on_it() {
    let place = Place::new();
    for round in 0..15 {
        let ask = |fox: &str| {
            let ask = AccessRequest { fox: fox.into(), agent: "Claude Code".into(), target: format!("/work/{round}"), ..AccessRequest::default() };
            ask_folder(&place.company, &NewAccessRequest { ask, name: fox.into(), channel: Some("general".into()) }).unwrap();
        };
        place.both(|| ask("fern"), || ask("reed"));
        let open: Vec<Approval> = list(&place.company).into_iter().filter(|item| item.access.as_ref().is_some_and(|ask| ask.target == format!("/work/{round}"))).collect();
        assert_eq!(open.len(), 1, "round {round}");
        let mut waiting: Vec<String> = open[0].access.as_ref().unwrap().waiters().into_iter().map(|waiter| waiter.fox).collect();
        waiting.sort();
        assert_eq!(waiting, ["fern", "reed"], "round {round}");
    }
}
