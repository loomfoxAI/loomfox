use std::path::{Path, PathBuf};

use super::*;
use crate::git::tests::run;
use crate::task::{NewTask, TaskStatus};

struct Setup {
    _dir: tempfile::TempDir,
    company: Company,
    project: Project,
    trash: PathBuf,
    repo: PathBuf,
}

fn setup() -> Setup {
    let (dir, project) = crate::task::tests::setup();
    let company = Company::open(project.path.parent().unwrap().parent().unwrap()).unwrap();
    let trash = dir.path().join("Trash");
    let repo = project.path.join("repo");
    Setup { _dir: dir, company, project, trash, repo }
}

impl Setup {
    fn make(&self, title: &str) -> Task {
        task::create(&self.project, &NewTask { title: title.into(), ..NewTask::default() }).unwrap()
    }

    fn sub(&self, title: &str, parent: &Task) -> Task {
        task::create(&self.project, &NewTask { title: title.into(), parent: parent.id.clone(), ..NewTask::default() }).unwrap()
    }

    fn get(&self, task: &Task) -> Option<Task> {
        task::get(&self.project, &[], &task.key).ok()
    }

    fn delete(&self, task: &Task, keep_subtasks: bool) -> Result<Deleted, String> {
        delete(&self.company, &self.project, &task.key, &Options { keep_subtasks, running: Vec::new() }, &self.trash)
    }

    fn undo(&self, deleted: &Deleted) -> Result<(), String> {
        undo(&self.company, deleted, &self.trash)
    }

    /// A session file linked to `task`, with no exit: as a stub agent leaves it while it runs.
    fn session(&self, task: &Task, name: &str) -> PathBuf {
        let dir = self.project.sessions_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{name}.jsonl"));
        let start = serde_json::json!({
            "ts": "2026-12-19T10:00:00Z", "event": "start", "session": name, "agent": "stub", "fox": null,
            "company": null, "project": self.project.id, "worktree": task.dir, "task": task.key, "cmd": "stub",
        });
        std::fs::write(&file, format!("{start}\n")).unwrap();
        file
    }

    fn linked(&self, file: &Path) -> Option<String> {
        crate::usage::read_session(file, &self.project.id).and_then(|session| session.task)
    }
}

fn commit(dir: &Path, file: &str) {
    std::fs::write(dir.join(file), "work\n").unwrap();
    run(dir, &["add", file]);
    run(dir, &["commit", "-q", "-m", file]);
}

fn worktrees(repo: &Path) -> String {
    run(repo, &["worktree", "list", "--porcelain"])
}

#[test]
fn a_task_in_to_do_goes_to_the_trash_and_undo_brings_it_back() {
    let s = setup();
    let task = s.make("Write the listings");
    task::post(&s.project, &task, crate::fox::GOD, "Use the price sheet.").unwrap();
    let deleted = s.delete(&task, false).unwrap();
    assert!(s.get(&task).is_none(), "off the board");
    let entry = deleted.moved_to.join(&deleted.gone[0].entry);
    assert!(deleted.moved_to.starts_with(&s.trash));
    assert!(entry.join("tasks").join(format!("{}.md", task.stem)).is_file());
    assert!(entry.join("tasks").join(format!("{}.chat.jsonl", task.stem)).is_file(), "its chat goes with it");
    assert!(s.company.path.join("deleted").read_dir().unwrap().count() == 1, "a record is kept");
    s.undo(&deleted).unwrap();
    let back = s.get(&task).unwrap();
    assert_eq!((back.id.clone(), back.title.clone(), back.status), (task.id.clone(), task.title.clone(), TaskStatus::Todo));
    assert_eq!(task::chat(&s.project, &back).len(), 1);
    assert!(!deleted.moved_to.exists(), "nothing is left in the Trash");
    assert!(s.undo(&deleted).is_err(), "only once");
}

#[test]
fn a_running_session_stops_the_delete_until_it_is_stopped_and_its_link_goes() {
    let s = setup();
    let task = task::start(&s.project, &s.make("Fix the calendar")).unwrap();
    assert_eq!(task.status, TaskStatus::Doing);
    let file = s.session(&task, "2026-12-19-100000-a1b2c3");
    let running = Options { keep_subtasks: false, running: vec![file.clone()] };
    let refused = delete(&s.company, &s.project, &task.key, &running, &s.trash).unwrap_err();
    assert!(refused.contains("running"), "{refused}");
    assert!(s.get(&task).is_some() && task.dir.is_dir(), "nothing moved");
    assert_eq!(preview(&s.company, &s.project, &task.key).unwrap().sessions, 1);

    // Stopped: it goes, and the session (untouched otherwise) no longer belongs to it.
    let deleted = s.delete(&task, false).unwrap();
    assert_eq!(s.linked(&file), None);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.lines().next().unwrap().contains("\"event\":\"start\""), "its own lines stay: {text}");
    assert_eq!(text.lines().count(), 2, "one line added: {text}");
    s.undo(&deleted).unwrap();
    assert_eq!(s.linked(&file), Some(task.key.clone()));
}

#[test]
fn review_keeps_unmerged_work_as_a_trash_branch_and_undo_puts_the_worktree_back() {
    let s = setup();
    let task = task::start(&s.project, &s.make("Booking form")).unwrap();
    commit(&task.dir, "form.html");
    let task = task::set_status(&s.project, &task, TaskStatus::Review).unwrap();
    std::fs::write(task.dir.join("notes.txt"), "not yet\n").unwrap();
    let branch = task.branch.clone().unwrap();

    let seen = preview(&s.company, &s.project, &task.key).unwrap();
    assert_eq!(seen.folder.as_deref(), Some(task.dir.as_path()));
    assert_eq!(seen.dirty, vec!["notes.txt".to_string()]);
    assert_eq!((seen.branch.clone(), seen.unmerged), (Some(branch.clone()), 1));
    let kept = format!("trash/{}", task.id.clone().unwrap());
    assert_eq!(seen.kept_as.as_deref(), Some(kept.as_str()));
    assert_eq!(seen.base.as_deref(), Some("main"));

    let deleted = s.delete(&task, false).unwrap();
    assert_eq!(deleted.kept_branch(), Some(kept.as_str()));
    assert!(!git::has_branch(&s.repo, &branch) && git::has_branch(&s.repo, &kept));
    assert!(!task.dir.exists());
    let moved = deleted.moved_to.join(&deleted.gone[0].entry).join("folder");
    assert_eq!(std::fs::read_to_string(moved.join("notes.txt")).unwrap(), "not yet\n", "its uncommitted files are in the Trash");
    assert_eq!(git::current_branch(&moved).as_deref(), Some(kept.as_str()), "still a worktree, on the kept branch");

    s.undo(&deleted).unwrap();
    assert!(git::has_branch(&s.repo, &branch) && !git::has_branch(&s.repo, &kept));
    assert_eq!(git::current_branch(&task.dir).as_deref(), Some(branch.as_str()));
    assert_eq!(git::dirty_files(&task.dir).unwrap(), vec!["notes.txt".to_string()]);
    let list = worktrees(&s.repo);
    // Git writes `/` in paths on Windows too.
    let dir = task.dir.real_path().unwrap().display().to_string().replace('\\', "/");
    assert!(list.contains(&format!("worktree {dir}")), "{list}");
    assert!(!list.contains("prunable") && !list.contains("Trash"), "{list}");
    assert_eq!(s.get(&task).unwrap().status, TaskStatus::Review);
}

#[test]
fn a_merged_branch_is_renamed_not_deleted() {
    let s = setup();
    let task = task::start(&s.project, &s.make("Nothing yet")).unwrap();
    let branch = task.branch.clone().unwrap();
    let seen = preview(&s.company, &s.project, &task.key).unwrap();
    let kept = format!("trash/{}", task.id.clone().unwrap());
    assert_eq!((seen.unmerged, seen.kept_as.as_deref(), seen.left_branch.clone()), (0, Some(kept.as_str()), None));
    let deleted = s.delete(&task, false).unwrap();
    assert!(!git::has_branch(&s.repo, &branch) && git::has_branch(&s.repo, &kept), "merged or not, it is only renamed");
    s.undo(&deleted).unwrap();
    assert_eq!(git::current_branch(&task.dir).as_deref(), Some(branch.as_str()));
    assert!(!git::has_branch(&s.repo, &kept));
}

#[test]
fn a_task_naming_main_or_a_shared_branch_leaves_it_alone() {
    let s = setup();
    let on_main = task::create(&s.project, &NewTask { title: "On main".into(), branch: Some("main".into()), ..NewTask::default() }).unwrap();
    let seen = preview(&s.company, &s.project, &on_main.key).unwrap();
    assert_eq!((seen.left_branch.as_deref(), seen.kept_as.clone()), (Some("main"), None));
    let deleted = s.delete(&on_main, false).unwrap();
    assert!(deleted.gone[0].branch.is_none() && git::has_branch(&s.repo, "main"), "main is never touched");
    assert_eq!(git::current_branch(&s.repo).as_deref(), Some("main"));

    // Named by another task too.
    let one = task::start(&s.project, &s.make("One")).unwrap();
    let mine = one.branch.clone().unwrap();
    task::create(&s.project, &NewTask { title: "Two".into(), branch: Some(mine.clone()), ..NewTask::default() }).unwrap();
    assert_eq!(preview(&s.company, &s.project, &one.key).unwrap().left_branch.as_deref(), Some(mine.as_str()));
    let deleted = s.delete(&one, false).unwrap();
    assert!(deleted.gone[0].branch.is_none() && git::has_branch(&s.repo, &mine), "another task names it");
    s.undo(&deleted).unwrap();

    // Another task's base.
    let three = task::start(&s.project, &s.make("Three")).unwrap();
    let three_branch = three.branch.clone().unwrap();
    task::create(&s.project, &NewTask { title: "On top".into(), base: Some(three_branch.clone()), ..NewTask::default() }).unwrap();
    assert_eq!(preview(&s.company, &s.project, &three.key).unwrap().left_branch.as_deref(), Some(three_branch.as_str()));

    // Checked out in its own folder, but not the name Loomfox made: not proof it is its own.
    let custom = task::start(&s.project, &task::create(&s.project, &NewTask { title: "Custom".into(), branch: Some("feature/custom".into()), ..NewTask::default() }).unwrap()).unwrap();
    assert_eq!(git::current_branch(&custom.dir).as_deref(), Some("feature/custom"));
    let deleted = s.delete(&custom, false).unwrap();
    assert!(deleted.gone[0].branch.is_none() && git::has_branch(&s.repo, "feature/custom"));
    assert!(!git::local_branches(&s.repo).iter().any(|name| name.starts_with("trash/")));
}

#[test]
fn done_and_archived_tasks_delete_too() {
    let s = setup();
    let done = task::start(&s.project, &s.make("Shipped")).unwrap();
    commit(&done.dir, "ship.txt");
    let done = task::merge(&s.project, &done, false).unwrap();
    assert_eq!(done.status, TaskStatus::Done);
    let deleted = s.delete(&done, false).unwrap();
    assert!(deleted.gone[0].folder.is_none() && deleted.gone[0].branch.is_none(), "merging took both");
    s.undo(&deleted).unwrap();
    assert_eq!(s.get(&done).unwrap().status, TaskStatus::Done);

    let shelf = task::start(&s.project, &s.make("Later maybe")).unwrap();
    commit(&shelf.dir, "idea.txt");
    let shelf = task::archive(&s.project, &shelf, false).unwrap();
    assert!(shelf.archived && !shelf.dir.exists());
    let deleted = s.delete(&shelf, false).unwrap();
    let kept = deleted.kept_branch().unwrap().to_string();
    assert!(git::has_branch(&s.repo, &kept));
    s.undo(&deleted).unwrap();
    let back = s.get(&shelf).unwrap();
    assert!(back.archived && git::has_branch(&s.repo, back.branch.as_deref().unwrap()));
}

#[test]
fn sub_tasks_are_deleted_too_or_kept_as_top_level_tasks() {
    let s = setup();
    let top = s.make("Launch the shop");
    let one = s.sub("Photos", &top);
    let two = s.sub("Prices", &top);
    let deep = s.sub("Price sheet", &two);
    task::set_subtask_order(&s.project, &top, &[two.id.clone().unwrap(), one.id.clone().unwrap()]).unwrap();
    let seen = preview(&s.company, &s.project, &top.key).unwrap();
    assert_eq!(seen.subtasks.len(), 2);
    assert_eq!(seen.below.len(), 3);

    // Kept: they stay, as top-level tasks; the one under a sub-task stays under it.
    let deleted = s.delete(&top, true).unwrap();
    assert_eq!(deleted.gone.len(), 1);
    assert_eq!((s.get(&one).unwrap().parent, s.get(&two).unwrap().parent), (None, None));
    assert_eq!(s.get(&deep).unwrap().parent, two.id.clone());
    s.undo(&deleted).unwrap();
    assert_eq!((s.get(&one).unwrap().parent, s.get(&two).unwrap().parent), (top.id.clone(), top.id.clone()));
    assert_eq!(task::subtask_order(&s.get(&top).unwrap()), vec![two.id.clone().unwrap(), one.id.clone().unwrap()]);

    // Deleted too: every task under it, all in one place in the Trash.
    let deleted = s.delete(&top, false).unwrap();
    assert_eq!(deleted.gone.len(), 4);
    assert!([&top, &one, &two, &deep].iter().all(|task| s.get(task).is_none()));
    s.undo(&deleted).unwrap();
    assert!([&top, &one, &two, &deep].iter().all(|task| s.get(task).is_some()));
    assert_eq!(s.get(&deep).unwrap().parent, two.id.clone());
}

#[test]
fn tasks_that_wait_for_it_stop_waiting_and_wait_again_after_undo() {
    let s = setup();
    let first = s.make("Pick a supplier");
    let next = task::create(&s.project, &NewTask { title: "Order clay".into(), deps: vec!["XXX-0".into(), first.id.clone().unwrap()], ..NewTask::default() }).unwrap();
    let held = task::set_blocked(&s.project, &s.make("Glaze"), Some(Blocked { by: first.id.clone().unwrap(), reason: String::new() })).unwrap();
    let seen = preview(&s.company, &s.project, &first.key).unwrap();
    assert_eq!(seen.dependents.iter().map(|each| each.key.clone()).collect::<Vec<_>>(), vec![next.key.clone(), held.key.clone()]);

    let deleted = s.delete(&first, false).unwrap();
    assert_eq!(s.get(&next).unwrap().deps, vec!["XXX-0".to_string()]);
    assert_eq!(s.get(&held).unwrap().blocked, None);
    s.undo(&deleted).unwrap();
    assert_eq!(s.get(&next).unwrap().deps, next.deps);
    assert_eq!(s.get(&held).unwrap().blocked.map(|blocked| blocked.by), first.id.clone());
}

#[test]
fn a_task_that_starts_waiting_for_it_after_the_list_was_made_stops_waiting_too() {
    let s = setup();
    let first = s.make("Pick a supplier");
    let next = s.make("Order clay");
    let held = s.make("Glaze");
    let untouched = std::fs::read(first.file.as_ref().unwrap()).unwrap();
    let listed = all_tasks(&s.company);
    let id = first.id.clone().unwrap();
    task::set_deps(&s.project, &next, std::slice::from_ref(&id)).unwrap();
    task::set_blocked(&s.project, &held, Some(Blocked { by: id.clone(), reason: String::new() })).unwrap();

    let (changes, missed) = unhook_listed(listed, &HashSet::from([id]));
    assert!(missed.is_empty(), "{missed:?}");
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert!(s.get(&next).unwrap().deps.is_empty());
    assert_eq!(s.get(&held).unwrap().blocked, None);
    assert_eq!(std::fs::read(first.file.as_ref().unwrap()).unwrap(), untouched, "a task naming nothing that went isn't written");
}

#[test]
fn undo_is_refused_for_another_company_or_a_reused_number() {
    let s = setup();
    let task = s.make("Newest");
    let file = s.session(&task, "2026-12-19-100500-d4e5f6");
    let deleted = s.delete(&task, false).unwrap();

    // Another company: not here.
    let other_path = crate::project::create_company(s.company.path.parent().unwrap().parent().unwrap(), "Other Studio").unwrap();
    let other = Company::open(&other_path).unwrap();
    assert!(undo(&other, &deleted, &s.trash).unwrap_err().contains("wasn't deleted from"));
    // A changed snapshot: not what was kept.
    let mut forged = deleted.clone();
    forged.gone[0].files.push("../../escape".into());
    assert!(s.undo(&forged).is_err());

    // A new task takes its number: the old session isn't its, and Undo is refused.
    let reused = s.make("Something else");
    assert_eq!(reused.n, task.n);
    assert_eq!(s.linked(&file), None, "the deleted task's session never links to the new one");
    assert!(s.undo(&deleted).unwrap_err().contains("took"));
    assert!(deleted.moved_to.join(&deleted.gone[0].entry).join("tasks").join(format!("{}.md", task.stem)).is_file(), "it stays in the Trash");
}

#[test]
fn a_folder_projects_folder_never_moves() {
    let (dir, company_path) = crate::project::tests::company();
    let company = Company::open(&company_path).unwrap();
    let new = crate::project::NewProject { name: "Notes".into(), kind: ProjectKind::Folder, source: crate::project::Source::Empty, lead: None, trust_hooks: false };
    let project = crate::project::create_project(&company_path, &new, &mut |_| {}).unwrap();
    assert_eq!(project.kind, ProjectKind::Folder);
    let made = task::start(&project, &task::create(&project, &NewTask { title: "Sort".into(), ..NewTask::default() }).unwrap()).unwrap();
    let trash = dir.path().join("Trash");
    let deleted = delete(&company, &project, &made.key, &Options::default(), &trash).unwrap();
    assert!(deleted.gone[0].folder.is_none());
    assert!(made.dir.is_dir(), "the project's own folder stays");
    undo(&company, &deleted, &trash).unwrap();
}
