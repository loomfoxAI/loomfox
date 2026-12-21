use std::path::Path;

use super::*;
use crate::git::tests::run;
use crate::task::NewTask;

/// A code project (its `repo/` on main), with Land on main when approved `on` or off.
fn project(on: bool) -> (tempfile::TempDir, Project) {
    let (dir, project) = crate::task::tests::setup();
    let company = project.path.parent().unwrap().parent().unwrap().to_path_buf();
    let project = crate::project::set_land_on_main(&company, &project.id, on).unwrap();
    (dir, project)
}

fn company_of(project: &Project) -> std::path::PathBuf {
    project.path.parent().unwrap().parent().unwrap().to_path_buf()
}

/// An origin for the project's repository, main pushed to it.
fn with_origin(dir: &Path, project: &Project) -> std::path::PathBuf {
    let repo = project.path.join("repo");
    let origin = dir.join("origin.git");
    run(dir, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    run(&repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    run(&repo, &["push", "-q", "-u", "origin", "main"]);
    origin
}

/// A task a bot finished: started, `file` committed on its branch, in review.
fn reviewed(project: &Project, title: &str, file: &str, text: &str) -> Task {
    let made = task::create(project, &NewTask { title: title.into(), fox: Some("mira".into()), ..NewTask::default() }).unwrap();
    let (made, _) = task::start_noting(project, &made).unwrap();
    std::fs::write(made.dir.join(file), text).unwrap();
    run(&made.dir, &["add", "-A"]);
    run(&made.dir, &["commit", "-qm", title]);
    task::set_status(project, &made, TaskStatus::Review).unwrap()
}

fn head(dir: &Path, rev: &str) -> String {
    run(dir, &["rev-parse", rev]).trim().to_string()
}

fn waiting_subjects(project: &Project) -> Vec<String> {
    mail::waiting(&company_of(project), &Mailbox::God).into_iter().map(|mail| mail.subject).collect()
}

#[test]
fn off_approve_only_marks_done_as_before() {
    let (_dir, project) = project(false);
    let repo = project.path.join("repo");
    let before = head(&repo, "main");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let done = approve(&project, &task).unwrap();
    assert_eq!(done.status, TaskStatus::Done);
    assert_eq!(done.merged_commit, None, "nothing merged");
    assert_eq!(head(&repo, "main"), before, "main didn't move");
    assert!(task.dir.is_dir() && git::has_branch(&repo, task.branch.as_deref().unwrap()), "folder and branch stay for Merge");
    assert!(!lands(&project, &task) && bot_note(&project).is_none());
}

#[test]
fn on_a_clean_merge_lands_on_main_and_pushes_it() {
    let (dir, project) = project(true);
    let repo = project.path.join("repo");
    let origin = with_origin(dir.path(), &project);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    assert_eq!(task.base.as_deref(), Some("origin/main"));
    assert!(lands(&project, &task) && bot_note(&project) == Some(BOT_NOTE));

    let done = approve(&project, &task).unwrap();
    assert_eq!(done.status, TaskStatus::Done);
    assert_eq!(done.merged_commit.as_deref(), Some(head(&repo, "main").as_str()));
    assert!(repo.join("terms.md").is_file(), "the checked-out main moved forward");
    assert_eq!(head(&origin, "main"), head(&repo, "main"), "main is pushed to origin");
    let log = run(&repo, &["log", "-1", "--format=%s"]);
    assert!(log.starts_with("Merge task 1: Add terms page"), "Merge's own commit: {log}");
    assert!(!task.dir.exists() && !git::has_branch(&repo, task.branch.as_deref().unwrap()), "tidied as Merge does");
    assert!(waiting_subjects(&project).is_empty(), "nothing waits on you");
}

#[test]
fn on_without_an_origin_it_lands_on_the_local_main() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Fix footer", "footer.md", "ok\n");
    let done = approve(&project, &task).unwrap();
    assert_eq!(done.status, TaskStatus::Done);
    assert!(repo.join("footer.md").is_file());
}

#[test]
fn a_conflict_keeps_the_branch_holds_the_task_on_you_and_says_so_in_needs_you() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Rename the shop", "README.md", "from the task\n");
    // Main changed the same file meanwhile.
    std::fs::write(repo.join("README.md"), "from main\n").unwrap();
    run(&repo, &["add", "-A"]);
    run(&repo, &["commit", "-qm", "Main's own change"]);
    let before = head(&repo, "main");

    let why = approve(&project, &task).unwrap_err();
    assert!(why.contains("didn't land on main") && why.contains("README.md"), "{why}");
    assert!(why.contains("Merge it or open a pull request"), "the way on: {why}");
    let now = task::get(&project, &[], &task.key).unwrap();
    assert_eq!(now.status, TaskStatus::Review, "still in review, nothing marked done");
    assert_eq!(now.blocked.as_ref().map(|blocked| blocked.by.as_str()), Some("you"));
    assert!(now.blocked.unwrap().reason.starts_with("Didn't land on main."));
    assert_eq!(head(&repo, "main"), before, "main didn't move");
    assert!(task.dir.is_dir() && git::has_branch(&repo, task.branch.as_deref().unwrap()), "branch and folder kept");
    assert_eq!(waiting_subjects(&project), vec![format!("{} didn't land on main", task.id.clone().unwrap())]);
}

#[test]
fn uncommitted_work_or_main_moved_on_origin_is_refused_before_anything_moves() {
    let (dir, project) = project(true);
    let repo = project.path.join("repo");
    let origin = with_origin(dir.path(), &project);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    std::fs::write(task.dir.join("notes.md"), "draft\n").unwrap();
    let why = approve(&project, &task).unwrap_err();
    assert!(why.contains("aren't committed: notes.md"), "{why}");
    std::fs::remove_file(task.dir.join("notes.md")).unwrap();

    // Someone pushed to origin's main after the task started.
    let other = dir.path().join("other");
    run(dir.path(), &["clone", "-q", origin.to_str().unwrap(), other.to_str().unwrap()]);
    std::fs::write(other.join("news.md"), "x\n").unwrap();
    run(&other, &["add", "-A"]);
    run(&other, &["commit", "-qm", "News"]);
    run(&other, &["push", "-q", "origin", "main"]);
    let before = head(&repo, "main");
    let task = task::get(&project, &[], &task.key).unwrap();
    let why = approve(&project, &task).unwrap_err();
    assert!(why.contains("main on origin has commits your main doesn't"), "{why}");
    assert_eq!(head(&repo, "main"), before, "nothing merged");
    assert!(git::has_branch(&repo, task.branch.as_deref().unwrap()));
}

#[cfg(unix)]
#[test]
fn a_push_that_fails_keeps_the_branch_and_the_next_approval_only_pushes() {
    let (dir, project) = project(true);
    let repo = project.path.join("repo");
    let origin = with_origin(dir.path(), &project);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    // Origin takes reads but no writes.
    let lock = |mode: &str| std::process::Command::new("chmod").args(["-R", mode, origin.to_str().unwrap()]).status().unwrap().success();
    assert!(lock("a-w"));
    let why = approve(&project, &task).unwrap_err();
    assert!(lock("u+w"));
    assert!(why.contains("merged into main here, but pushing main to origin failed"), "{why}");
    let held = task::get(&project, &[], &task.key).unwrap();
    assert_eq!(held.status, TaskStatus::Review);
    assert_eq!(held.merged_commit.as_deref(), Some(head(&repo, "main").as_str()), "main has it here");
    assert!(task.dir.is_dir() && git::has_branch(&repo, task.branch.as_deref().unwrap()));
    assert_ne!(head(&origin, "main"), head(&repo, "main"));

    // Approved again: no second merge commit, only the push, then tidied.
    let merged = head(&repo, "main");
    let done = approve(&project, &held).unwrap();
    assert_eq!(done.status, TaskStatus::Done);
    assert_eq!(head(&repo, "main"), merged, "the same merge commit");
    assert_eq!(head(&origin, "main"), merged, "pushed");
    assert!(done.blocked.is_none(), "the hold goes once it lands");
    assert!(!git::has_branch(&repo, task.branch.as_deref().unwrap()));
}

/// A bot that asks before merging (`ask_before = ["merge"]`): your approval of its task is that
/// approval, so landing files nothing more and asks nothing again.
#[test]
fn a_bot_that_asks_before_merging_is_not_asked_twice() {
    let (_dir, project) = project(true);
    let company = company_of(&project);
    let fox = company.join("foxes/mira");
    std::fs::create_dir_all(&fox).unwrap();
    std::fs::write(fox.join("fox.toml"), "name = \"Mira\"\nreports_to = \"GOD\"\n\n[approvals]\nask_before = [\"merge\"]\n").unwrap();
    assert_eq!(crate::worker::settings(&company, "mira").unwrap().ask_before, vec!["merge".to_string()]);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let done = approve(&project, &task).unwrap();
    assert_eq!(done.status, TaskStatus::Done);
    assert!(done.merged_commit.is_some(), "landed in the one approval");
    assert!(crate::approval::list(&company).is_empty(), "no approval to merge was filed");
    assert!(BOT_NOTE.contains("don't ask for an approval to merge"));
}
