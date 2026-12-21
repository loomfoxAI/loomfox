//! Two edits of one task at the same moment: from the app, a bot's `loomfox` and the session
//! host. Neither is lost, and one that can't wait says so.

use std::sync::mpsc;
use std::time::Duration;

use super::tests::setup;
use super::*;

/// Every thread here locks in the same folder, as every process of one Loomfox does.
fn same_locks(dir: &Path) -> impl Fn() + Clone + Send + 'static {
    let file = dir.join("state/trusted-repos.toml");
    move || crate::git::use_trust_file_on_this_thread(file.clone())
}

/// `first` reads the task, then waits while `second` runs from start to end (or until it has
/// waited a moment, when it can't get in), then writes. What the task says afterwards, if it is
/// still there.
fn meet(dir: &Path, project: &Project, task: &Task, first: impl FnOnce(&Project, &Task) + Send + 'static, second: impl FnOnce(&Project, &Task) + Send + 'static) -> Option<Task> {
    let locks = same_locks(dir);
    locks();
    let (read, was_read) = mpsc::channel::<()>();
    let (go, may_go) = mpsc::channel::<()>();
    let (one, one_task) = (project.clone(), task.clone());
    let first_locks = locks.clone();
    let first = std::thread::spawn(move || {
        first_locks();
        let mut once = Some((read, may_go));
        AFTER_READ.with_borrow_mut(|then| {
            *then = Some(Box::new(move || {
                if let Some((read, may_go)) = once.take() {
                    read.send(()).unwrap();
                    may_go.recv().unwrap();
                }
            }));
        });
        first(&one, &one_task);
    });
    was_read.recv().unwrap();
    let (two, two_task) = (project.clone(), task.clone());
    let second = std::thread::spawn(move || {
        locks();
        second(&two, &two_task);
    });
    // Long enough for the second to have written, or to be waiting for the first.
    std::thread::sleep(Duration::from_millis(300));
    go.send(()).unwrap();
    first.join().unwrap();
    second.join().unwrap();
    get(project, &[], &task.key).ok()
}

#[test]
fn two_changes_at_once_both_stay() {
    let (dir, project) = setup();
    let made = create(&project, &NewTask { title: "Fix the menu".into(), ..NewTask::default() }).unwrap();
    let after = meet(
        dir.path(),
        &project,
        &made,
        |project, task| {
            set_reviewer(project, task, Some("reed")).unwrap();
        },
        |project, task| {
            set_status(project, task, TaskStatus::Doing).unwrap();
        },
    )
    .unwrap();
    assert_eq!((after.reviewer.as_deref(), after.status), (Some("reed"), TaskStatus::Doing));
}

#[test]
fn two_appends_at_once_are_both_kept_with_what_each_changed() {
    let (dir, project) = setup();
    let made = create(&project, &NewTask { title: "Plan".into(), body: "- one".into(), ..NewTask::default() }).unwrap();
    let after = meet(
        dir.path(),
        &project,
        &made,
        |project, task| {
            edit(project, task, Some("Plan B"), None, Some("- from you"), crate::fox::GOD).unwrap();
        },
        |project, task| {
            edit(project, task, None, None, Some("- from the bot"), "mira").unwrap();
        },
    )
    .unwrap();
    // The first to read it writes first; the other then adds to what it wrote.
    assert_eq!((after.title.as_str(), after.body.as_str()), ("Plan B", "- one\n\n- from you\n\n- from the bot"));
    // Each says what it changed from: the second's, as the first left it.
    let kept = edits(&project, &after);
    let description: Vec<(&str, &str)> = kept.iter().filter(|each| each.field == "description").map(|each| (each.before.as_str(), each.after.as_str())).collect();
    assert_eq!(description, vec![("- one", "- one\n\n- from you"), ("- one\n\n- from you", "- one\n\n- from you\n\n- from the bot")]);
}

#[test]
fn labels_changed_meanwhile_elsewhere_stay() {
    let (dir, project) = setup();
    let made = create(&project, &NewTask { title: "Menu".into(), ..NewTask::default() }).unwrap();
    let made = set_labels(&project, &made, &["ui".into(), "copy".into()]).unwrap();
    let after = meet(
        dir.path(),
        &project,
        &made,
        // What you see: ui and copy. You take copy off and add bug.
        |project, task| {
            set_labels(project, task, &["ui".into(), "bug".into()]).unwrap();
        },
        // Meanwhile a bot adds docs.
        |project, task| {
            set_labels(project, task, &["ui".into(), "copy".into(), "docs".into()]).unwrap();
        },
    )
    .unwrap();
    // Copy is off and bug on, as you left it; docs, added meanwhile, stays.
    assert_eq!(after.labels, vec!["ui".to_string(), "docs".into(), "bug".into()]);
}

#[test]
fn a_task_deleted_meanwhile_isnt_written_back() {
    let (dir, project) = setup();
    let company = crate::Company::open(&company_of(&project).unwrap()).unwrap();
    let made = create(&project, &NewTask { title: "Old idea".into(), ..NewTask::default() }).unwrap();
    let trash = dir.path().join("Trash");
    let tasks = tasks_dir(&project);
    let (said, saying) = mpsc::channel();
    let after = meet(
        dir.path(),
        &project,
        &made,
        move |project, task| {
            said.send(set_status(project, task, TaskStatus::Doing)).unwrap();
        },
        move |project, task| {
            let options = crate::task_delete::Options { keep_subtasks: false, running: Vec::new() };
            // Waits for the change above, then moves the file the change wrote.
            crate::task_delete::delete(&company, project, &task.key, &options, &trash).unwrap();
        },
    );
    assert!(saying.recv().unwrap().is_ok(), "the first to read it changed it");
    assert!(after.is_none());
    assert!(!crate::list_dir(&tasks).iter().any(|entry| entry.name.ends_with(".md")), "and it went to the Trash after");
}

#[test]
fn a_change_that_cant_wait_says_so_and_writes_nothing() {
    let (dir, project) = setup();
    same_locks(dir.path())();
    let made = create(&project, &NewTask { title: "Menu".into(), ..NewTask::default() }).unwrap();
    let file = made.file.clone().unwrap();
    let before = std::fs::read_to_string(&file).unwrap();
    let locks = same_locks(dir.path());
    let (held, holding) = mpsc::channel();
    let (done, finish) = mpsc::channel::<()>();
    let holder = std::thread::spawn({
        let file = file.clone();
        move || {
            locks();
            let _lock = RecordLock::take(&file, "This task").unwrap();
            held.send(()).unwrap();
            finish.recv().unwrap();
        }
    });
    holding.recv().unwrap();
    crate::record_lock::wait_briefly_on_this_thread();
    let started = std::time::Instant::now();
    let refused = set_status(&project, &made, TaskStatus::Doing).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    assert_eq!(refused, "This task is being changed elsewhere in Loomfox, so nothing was saved. Try again.");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    done.send(()).unwrap();
    holder.join().unwrap();
    assert_eq!(set_status(&project, &made, TaskStatus::Doing).unwrap().status, TaskStatus::Doing);
}

#[test]
fn a_folder_from_before_tasks_changed_twice_at_once_gets_one_file() {
    let (dir, project) = setup();
    same_locks(dir.path())();
    let old = project.path.join("worktrees/ren");
    std::fs::create_dir_all(&old).unwrap();
    git::tests::run(&project.path.join("repo"), &["worktree", "add", "-q", "-b", "ren", old.to_str().unwrap()]);
    let found = list(&project, &[], &|id: &str| id.to_string()).into_iter().find(|task| task.file.is_none()).expect("listed from its folder");
    let locks = same_locks(dir.path());
    let changes: Vec<_> = [TaskStatus::Review, TaskStatus::Done]
        .into_iter()
        .map(|status| {
            let (project, found, locks) = (project.clone(), found.clone(), locks.clone());
            std::thread::spawn(move || {
                locks();
                set_status(&project, &found, status).unwrap()
            })
        })
        .collect();
    let made: Vec<Task> = changes.into_iter().map(|change| change.join().unwrap()).collect();
    assert_eq!(made[0].file, made[1].file, "one file");
    assert_eq!(crate::list_dir(&tasks_dir(&project)).iter().filter(|entry| entry.name.ends_with(".md")).count(), 1);
}
