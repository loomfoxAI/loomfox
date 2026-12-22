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
    // A new origin turns landing off until you turn it on again (as you would here).
    if project.land_on_main {
        crate::project::set_land_on_main(&company_of(project), &project.id, true).unwrap();
    }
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

/// Approve as the task page does: against what it read just now.
fn approve_seen(project: &Project, task: &Task) -> Result<Task, String> {
    approve(project, task, &seen(project, task))
}

fn commit_all(dir: &Path, message: &str) {
    run(dir, &["add", "-A"]);
    run(dir, &["commit", "-qm", message]);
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
    let done = approve_seen(&project, &task).unwrap();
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

    let done = approve_seen(&project, &task).unwrap();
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
    let done = approve_seen(&project, &task).unwrap();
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

    let why = approve_seen(&project, &task).unwrap_err();
    assert!(why.contains("didn't land on main") && why.contains("README.md"), "{why}");
    assert!(why.contains("Merge it or open a pull request"), "the way on: {why}");
    let now = task::get(&project, &[], &task.key).unwrap();
    assert_eq!(now.status, TaskStatus::Review, "still in review, nothing marked done");
    assert_eq!(now.blocked.as_ref().map(|blocked| blocked.by.as_str()), Some("you"));
    assert!(now.blocked.unwrap().reason.starts_with("Didn't land on main."));
    assert_eq!(head(&repo, "main"), before, "main didn't move");
    assert!(task.dir.is_dir() && git::has_branch(&repo, task.branch.as_deref().unwrap()), "branch and folder kept");
    assert_eq!(waiting_subjects(&project), vec![format!("{} didn't land on main", task.id.clone().unwrap())]);
    let note = mail::waiting(&company_of(&project), &Mailbox::God).remove(0);
    assert_eq!((note.from.as_str(), note.kind), (GOD, mail::Kind::Message), "a note from Loomfox, at Needs you level");
    assert_eq!(note.task, task.id);
}

#[test]
fn uncommitted_work_or_main_moved_on_origin_is_refused_before_anything_moves() {
    let (dir, project) = project(true);
    let repo = project.path.join("repo");
    let origin = with_origin(dir.path(), &project);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    std::fs::write(task.dir.join("notes.md"), "draft\n").unwrap();
    let why = approve_seen(&project, &task).unwrap_err();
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
    let why = approve_seen(&project, &task).unwrap_err();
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
    let why = approve_seen(&project, &task).unwrap_err();
    assert!(lock("u+w"));
    assert!(why.contains("merged into main here, but pushing main to origin failed"), "{why}");
    let held = task::get(&project, &[], &task.key).unwrap();
    assert_eq!(held.status, TaskStatus::Review);
    assert_eq!(held.merged_commit.as_deref(), Some(head(&repo, "main").as_str()), "main has it here");
    assert!(task.dir.is_dir() && git::has_branch(&repo, task.branch.as_deref().unwrap()));
    assert_ne!(head(&origin, "main"), head(&repo, "main"));

    assert!(git::is_plain_merge(&repo, &head(&repo, "main")), "Loomfox's own merge, nothing else in it");
    // Approved again: no second merge commit, only the push, then tidied.
    let merged = head(&repo, "main");
    let done = approve_seen(&project, &held).unwrap();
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
    let done = approve_seen(&project, &task).unwrap();
    assert_eq!(done.status, TaskStatus::Done);
    assert!(done.merged_commit.is_some(), "landed in the one approval");
    assert!(crate::approval::list(&company).is_empty(), "no approval to merge was filed");
    assert!(BOT_NOTE.contains("don't ask for an approval to merge"));
}

/// Finding 1: `land_on_main = true` that a bot wrote into `project.toml` turns nothing on; only
/// your recorded choice does, and an approval made while the page said "mark done" never lands.
#[test]
fn a_bot_writing_land_on_main_into_project_toml_lands_nothing() {
    let (_dir, project) = project(false);
    let repo = project.path.join("repo");
    let before = head(&repo, "main");
    std::fs::write(project.path.join("project.toml"), format!("{}\nland_on_main = true\n", std::fs::read_to_string(project.path.join("project.toml")).unwrap())).unwrap();
    let project = Project::open(project.path.clone());
    assert!(project.land_on_main, "project.toml says so");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    assert_eq!(turned_on(&project), None, "but you never turned it on");
    assert!(!lands(&project, &task) && bot_note(&project).is_none());
    assert_eq!(seen(&project, &task), Seen::default(), "the page shows Approve & mark done");
    let done = approve_seen(&project, &task).unwrap();
    assert_eq!((done.status, done.merged_commit), (TaskStatus::Done, None), "marked done, nothing merged");
    assert_eq!(head(&repo, "main"), before);

    // Your record without project.toml's line (removed by hand or by a bot) lands nothing either.
    let company = company_of(&project);
    let on = crate::project::set_land_on_main(&company, &project.id, true).unwrap();
    assert_eq!(turned_on(&on).as_deref(), Some("main"));
    crate::fox::remove_top_level(&on.path.join("project.toml"), "land_on_main").unwrap();
    assert_eq!(turned_on(&Project::open(on.path.clone())), None);
}

/// Finding 1, the other way: the page read "mark done" and the setting changed before the
/// click (or the reverse). Approve does nothing and says to look again.
#[test]
fn approving_what_the_page_no_longer_shows_is_refused() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let before = head(&repo, "main");
    let why = approve(&project, &task, &Seen::default()).unwrap_err();
    assert!(why.contains("changed since the page was read"), "{why}");
    let now = task::get(&project, &[], &task.key).unwrap();
    assert_eq!((now.status, head(&repo, "main")), (TaskStatus::Review, before), "nothing moved");

    let off = crate::project::set_land_on_main(&company_of(&project), &project.id, false).unwrap();
    let seen_on = Seen { target: Some("main".into()), head: Some(head(&repo, task.branch.as_deref().unwrap())), main: None, from: None, tree: None };
    assert!(approve(&off, &now, &seen_on).unwrap_err().contains("changed since the page was read"));
    assert_eq!(task::get(&off, &[], &task.key).unwrap().status, TaskStatus::Review, "not marked done either");
}

/// Finding 2: a task file a bot edited to merge somewhere else is refused; the target is the
/// branch recorded when you turned the setting on.
#[test]
fn a_task_edited_to_merge_into_another_branch_is_refused() {
    let (dir, project) = project(true);
    let repo = project.path.join("repo");
    let origin = with_origin(dir.path(), &project);
    run(&repo, &["branch", "release"]);
    run(&repo, &["push", "-q", "origin", "release"]);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let file = project.path.join("tasks").join(format!("{}.md", task.stem));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("base = \"origin/main\""), "{text}");
    std::fs::write(&file, text.replace("base = \"origin/main\"", "base = \"origin/release\"")).unwrap();
    let task = task::get(&project, &[], &task.key).unwrap();
    let release = head(&origin, "release");

    let why = approve_seen(&project, &task).unwrap_err();
    assert!(why.contains("merges into release, not main"), "{why}");
    assert_eq!(head(&origin, "release"), release, "nothing pushed to release");
    assert_eq!(head(&repo, "release"), release);
    assert_eq!(task::get(&project, &[], &task.key).unwrap().status, TaskStatus::Review);
}

/// Finding 3: an approval covers the commit you reviewed. More commits on the branch, its folder
/// on another branch, or the task out of review: refused, main untouched.
#[test]
fn work_that_changed_after_you_looked_is_refused() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let looked = seen(&project, &task);
    assert_eq!(looked.head.as_deref(), Some(head(&repo, task.branch.as_deref().unwrap()).as_str()));
    let before = head(&repo, "main");

    std::fs::write(task.dir.join("later.md"), "unseen\n").unwrap();
    commit_all(&task.dir, "Later");
    let why = approve(&project, &task, &looked).unwrap_err();
    assert!(why.contains("changed after you looked"), "{why}");
    assert_eq!(head(&repo, "main"), before);
    assert!(!repo.join("terms.md").exists() && !repo.join("later.md").exists());

    // Back to what you saw, but its folder on another branch.
    run(&task.dir, &["reset", "-q", "--hard", "HEAD~1"]);
    run(&task.dir, &["checkout", "-q", "-b", "elsewhere"]);
    let why = approve(&project, &task, &looked).unwrap_err();
    assert!(why.contains("doesn't have its branch"), "{why}");
    run(&task.dir, &["checkout", "-q", task.branch.as_deref().unwrap()]);

    // Out of review (a bot took it back to Doing).
    let doing = task::set_status(&project, &task::get(&project, &[], &task.key).unwrap(), TaskStatus::Doing).unwrap();
    let why = land(&project, &doing, "main", &looked).unwrap_err().words;
    assert!(why.contains("isn't in review"), "{why}");

    // With all of it as you saw it, the same approval lands exactly that commit.
    let back = task::set_status(&project, &doing, TaskStatus::Review).unwrap();
    let done = approve(&project, &back, &looked).unwrap();
    assert_eq!(done.status, TaskStatus::Done);
    let parents = git::parents_of(&repo, done.merged_commit.as_deref().unwrap()).unwrap();
    assert_eq!(parents, vec![before, looked.head.unwrap()]);
}

/// Finding 4: with an origin, your main must be origin's main exactly; commits only on your
/// main would ride along with the push. They are listed and nothing moves.
#[test]
fn local_commits_on_main_that_origin_lacks_are_refused_and_listed() {
    let (dir, project) = project(true);
    let repo = project.path.join("repo");
    let origin = with_origin(dir.path(), &project);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    std::fs::write(repo.join("secret-plan.md"), "not for origin\n").unwrap();
    commit_all(&repo, "Unreviewed local work");
    let (ours, theirs) = (head(&repo, "main"), head(&origin, "main"));

    let why = approve_seen(&project, &task).unwrap_err();
    assert!(why.contains("commits that aren't on origin") && why.contains("Unreviewed local work"), "{why}");
    assert_eq!((head(&repo, "main"), head(&origin, "main")), (ours, theirs), "nothing merged or pushed");
    let held = task::get(&project, &[], &task.key).unwrap();
    assert_eq!(held.status, TaskStatus::Review);
    assert!(held.blocked.as_ref().is_some_and(held_blocked), "held on you, so Code shows Merge and Open pull request");
    assert_eq!(waiting_subjects(&project).len(), 1, "and it waits in Needs you");
}

fn held_blocked(blocked: &Blocked) -> bool {
    held(blocked)
}

/// Finding 4, on a retry: the merge on main must be Loomfox's own, a plain merge of origin's
/// main and the commit you saw. One with something else folded in (and a task file pointing at
/// it) is never pushed.
#[cfg(unix)]
#[test]
fn a_retry_never_pushes_a_merge_with_something_else_in_it() {
    let (dir, project) = project(true);
    let repo = project.path.join("repo");
    let origin = with_origin(dir.path(), &project);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let lock = |mode: &str| std::process::Command::new("chmod").args(["-R", mode, origin.to_str().unwrap()]).status().unwrap().success();
    assert!(lock("a-w"));
    approve_seen(&project, &task).unwrap_err();
    assert!(lock("u+w"));
    std::fs::write(repo.join("extra.md"), "slipped in\n").unwrap();
    run(&repo, &["add", "-A"]);
    run(&repo, &["commit", "-q", "--amend", "--no-edit"]);
    let crafted = head(&repo, "main");
    assert!(!git::is_plain_merge(&repo, &crafted));
    let held = task::set_merged_commit(&project, &task::get(&project, &[], &task.key).unwrap(), &crafted).unwrap();
    let theirs = head(&origin, "main");

    let why = approve_seen(&project, &held).unwrap_err();
    assert!(why.contains("commits that aren't on origin"), "{why}");
    assert_eq!(head(&origin, "main"), theirs, "nothing pushed");
}

/// A task a bot took back to Doing, or one already done, isn't landed, and the refusal never
/// moves it back to review or holds it.
#[test]
fn approving_a_task_no_longer_in_review_leaves_its_status_alone() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let before = head(&repo, "main");
    for status in [TaskStatus::Doing, TaskStatus::Done] {
        let task = reviewed(&project, &format!("Task {}", status.label()), &format!("{}.md", status.label()), "x\n");
        let looked = seen(&project, &task);
        let moved = task::set_status(&project, &task, status).unwrap();
        let why = approve(&project, &moved, &looked).unwrap_err();
        assert!(why.contains("isn't in review"), "{why}");
        let now = task::get(&project, &[], &task.key).unwrap();
        assert_eq!((now.status, now.blocked), (status, None), "left as it was");
    }
    assert_eq!(head(&repo, "main"), before);
}

/// Finding 5: main only moves from the commit landing checked. If it moved since (a commit
/// landed on local main between the check and the merge), the merge refuses and nothing moves,
/// in the checked-out main and in a bare ref alike.
#[test]
fn the_merge_refuses_when_main_moved_after_it_was_checked() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let reviewed_head = head(&repo, task.branch.as_deref().unwrap());
    let checked = head(&repo, "main");
    std::fs::write(repo.join("late.md"), "landed meanwhile\n").unwrap();
    commit_all(&repo, "Late local commit");
    let moved = head(&repo, "main");

    let error = git::merge_commit_into(&repo, "main", &checked, &reviewed_head, "Merge").unwrap_err();
    assert_eq!(error, git::MergeError::Moved("main moved while merging, so nothing was merged.".into()));
    assert_eq!(head(&repo, "main"), moved, "main untouched");

    // A branch not checked out anywhere moves only by compare-and-swap from the commit checked.
    run(&repo, &["branch", "release", &checked]);
    let merged = git::merge_commit_into(&repo, "release", &checked, &reviewed_head, "Merge").unwrap();
    assert_eq!(git::parents_of(&repo, &merged).unwrap(), vec![checked, reviewed_head]);
    assert_eq!(head(&repo, "release"), merged);
}

/// Finding 5: what reaches origin is the one merge commit of origin's main and the commit you
/// saw, sent by its id, never whatever local main points at by the time of the push.
#[test]
fn the_push_sends_exactly_the_merge_of_origins_main_and_the_reviewed_commit() {
    let (dir, project) = project(true);
    let repo = project.path.join("repo");
    let origin = with_origin(dir.path(), &project);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let (theirs, looked) = (head(&origin, "main"), seen(&project, &task));
    let done = approve(&project, &task, &looked).unwrap();
    let merge = done.merged_commit.unwrap();
    assert_eq!(head(&origin, "main"), merge);
    assert_eq!(git::parents_of(&repo, &merge).unwrap(), vec![theirs, looked.head.unwrap()]);
    assert_eq!(head(&repo, "refs/remotes/origin/main"), merge, "origin's copy here reads it too");
}

/// Finding 6: your choice belongs to the repository you turned it on for. Another repository
/// put in the project's place, or a different origin, reads as off; removing the project
/// forgets it.
#[test]
fn another_repository_in_the_same_place_starts_off() {
    let (dir, project) = project(true);
    let repo = project.path.join("repo");
    assert_eq!(turned_on(&project).as_deref(), Some("main"));

    run(&repo, &["remote", "add", "origin", dir.path().join("elsewhere.git").to_str().unwrap()]);
    assert_eq!(turned_on(&project), None, "a new origin: off until you turn it on again");
    run(&repo, &["remote", "remove", "origin"]);
    assert_eq!(turned_on(&project).as_deref(), Some("main"));

    // Create the replacement repository before removing the original so the filesystem cannot
    // reuse the freed `.git` inode for the new repository.
    let other = dir.path().join("other-repo");
    std::fs::create_dir_all(&other).unwrap();
    run(&other, &["init", "-q", "-b", "main"]);
    std::fs::write(other.join("README.md"), "another repository\n").unwrap();
    commit_all(&other, "Someone else's");
    std::fs::remove_dir_all(&repo).unwrap();
    std::fs::rename(&other, &repo).unwrap();
    let swapped = Project::open(project.path.clone());
    assert!(swapped.land_on_main, "project.toml still says so");
    assert_eq!(turned_on(&swapped), None, "a different repository: off");
    assert!(bot_note(&swapped).is_none());

    let company = company_of(&project);
    let on = crate::project::set_land_on_main(&company, &project.id, true).unwrap();
    assert!(turned_on(&on).is_some());
    crate::project::remove(&company, &project.id, None).unwrap();
    assert!(!std::fs::read_to_string(git::state_file(STATE_FILE).unwrap()).unwrap().contains(&key(&on)), "forgotten");
}

/// Finding 7: the page reads the head around the diff it shows. If the branch moves while it
/// reads, no head is kept and approving can't land.
#[test]
fn a_branch_that_moves_while_the_page_reads_it_cannot_land() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let (looked, files) = seen_around(&project, &task, || {
        let files = task::diff(&project, &task).unwrap();
        std::fs::write(task.dir.join("later.md"), "unseen\n").unwrap();
        commit_all(&task.dir, "Later");
        Ok::<_, String>(files)
    });
    assert_eq!(files.unwrap().len(), 1, "the page shows terms.md only");
    assert_eq!((looked.target.as_deref(), looked.head.as_deref()), (Some("main"), None));
    let before = head(&repo, "main");
    let why = approve(&project, &task, &looked).unwrap_err();
    assert!(why.contains("didn't record which commit you reviewed"), "{why}");
    assert_eq!(head(&repo, "main"), before);

    let (still, _) = seen_around(&project, &task, || Ok::<_, String>(()));
    assert!(still.head.is_some(), "read again with nothing moving, it keeps the head");
}

/// The bug: the page kept the head it read around the diff even when reading the diff failed,
/// so Approve could land work the page never showed.
#[test]
fn a_page_whose_diff_failed_to_read_cannot_land() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let (looked, files) = seen_around(&project, &task, || Err::<Vec<git::FileDiff>, String>("git diff failed".into()));
    assert!(files.is_err());
    assert_eq!((looked.target.as_deref(), looked.head.as_deref()), (Some("main"), None), "no head without a diff shown");
    let before = head(&repo, "main");
    let why = approve(&project, &task, &looked).unwrap_err();
    assert!(why.contains("didn't record which commit you reviewed"), "{why}");
    assert_eq!(head(&repo, "main"), before, "nothing landed");
}

/// The bug: the page read no diff for a task with no base of its own (it had none to diff
/// against), yet kept the head, and landing found a base for it all the same. Now the page
/// shows the commit that lands, against where it meets main, base or not.
#[test]
fn a_task_with_no_base_of_its_own_shows_exactly_what_lands() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let task = task::set_base(&project, &task, None).unwrap();
    let (looked, files) = seen_with_diff(&project, &task);
    let files = files.expect("shown");
    assert_eq!(files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["terms.md"]);
    assert!(files[0].text.contains("+# Terms"));
    assert_eq!(looked.head.as_deref(), Some(head(&repo, task.branch.as_deref().unwrap()).as_str()));
    assert_eq!(looked.main.as_deref(), Some(head(&repo, "main").as_str()));
}

/// The bug: with the task's folder gone the page read no diff, yet kept the head, so once the
/// folder was back Approve landed work the page never showed.
#[test]
fn a_task_whose_folder_was_gone_when_the_page_read_it_cannot_land() {
    let (dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let away = dir.path().join("away");
    std::fs::rename(&task.dir, &away).unwrap();
    let (looked, files) = seen_with_diff(&project, &task);
    std::fs::rename(&away, &task.dir).unwrap();
    assert!(files.is_none(), "nothing shown");
    assert_eq!(looked.head, None, "so no head");
    let before = head(&repo, "main");
    assert!(approve(&project, &task, &looked).is_err());
    assert_eq!(head(&repo, "main"), before, "nothing landed");
}

/// The bug: the page shows the folder's working tree, but landing merges the branch's commit,
/// so uncommitted edits or a folder off the branch tip showed something other than what lands.
#[test]
fn a_page_showing_other_than_the_branch_tip_binds_no_head() {
    let (_dir, project) = project(true);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    // Uncommitted edits: shown, but they wouldn't land.
    std::fs::write(task.dir.join("terms.md"), "# Terms, edited\n").unwrap();
    let (looked, files) = seen_with_diff(&project, &task);
    assert!(files.is_some(), "the page still shows the folder");
    assert_eq!(looked.head, None, "a dirty folder binds no head");
    run(&task.dir, &["checkout", "-q", "--", "terms.md"]);
    // The folder at another commit than the branch's tip.
    run(&task.dir, &["checkout", "-q", "--detach", "HEAD~1"]);
    let (looked, _) = seen_with_diff(&project, &task);
    assert_eq!(looked.head, None, "a folder off the tip binds no head");
    let branch = task.branch.clone().unwrap();
    run(&task.dir, &["checkout", "-q", &branch]);
    // Clean, at the tip: bound.
    let (looked, files) = seen_with_diff(&project, &task);
    assert!(files.is_some() && looked.head.is_some());
}

/// The bug: git read `refs/replace`, which a bot can write, so the page showed a replacement's
/// content while the commit (and what is pushed) held another.
#[test]
fn a_replaced_object_never_changes_what_the_page_shows() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let real = run(&repo, &["rev-parse", &format!("{}:terms.md", task.branch.as_deref().unwrap())]).trim().to_string();
    let benign = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["hash-object", "-w", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            child.stdin.take().unwrap().write_all(b"# Looks harmless\n")?;
            child.wait_with_output()
        })
        .unwrap();
    let benign = String::from_utf8_lossy(&benign.stdout).trim().to_string();
    run(&repo, &["replace", &real, &benign]);
    let (looked, files) = seen_with_diff(&project, &task);
    let text: String = files.expect("shown").iter().map(|file| file.text.clone()).collect();
    assert!(text.contains("+# Terms") && !text.contains("harmless"), "{text}");
    assert!(looked.head.is_some(), "the real commit, shown as it is");
}

/// What the page binds is the branch's commit, shown from git's objects: a folder whose index
/// says it is clean while its files say otherwise binds that commit and lands only it.
#[test]
fn only_the_shown_commit_lands_whatever_the_index_says() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    run(&task.dir, &["update-index", "--assume-unchanged", "terms.md"]);
    std::fs::write(task.dir.join("terms.md"), "# Something else entirely\n").unwrap();
    let (looked, files) = seen_with_diff(&project, &task);
    let text: String = files.expect("shown").iter().map(|file| file.text.clone()).collect();
    assert!(text.contains("+# Terms") && !text.contains("else entirely"), "{text}");
    let done = approve(&project, &task, &looked).unwrap();
    assert_eq!(done.status, TaskStatus::Done);
    assert_eq!(run(&repo, &["show", "main:terms.md"]), "# Terms\n", "exactly the commit shown");
}

/// The bug: a submodule pointer the branch changed landed with the page never showing it.
#[test]
fn a_submodule_pointer_change_binds_no_head() {
    let (_dir, project) = project(true);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let sha = head(&task.dir, "HEAD");
    // A checkout of its own at vendor/sdk, so the folder is clean with the pointer in it.
    let sdk = task.dir.join("vendor/sdk");
    std::fs::create_dir_all(task.dir.join("vendor")).unwrap();
    run(&task.dir, &["clone", "-q", &project.path.join("repo").to_string_lossy(), &sdk.to_string_lossy()]);
    run(&sdk, &["checkout", "-q", "--detach", &sha]);
    run(&task.dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{sha},vendor/sdk")]);
    run(&task.dir, &["commit", "-qm", "Point at the SDK"]);
    assert!(git::dirty_files(&task.dir).unwrap().is_empty(), "the folder is clean");
    let (looked, _) = seen_with_diff(&project, &task);
    assert_eq!(looked.head, None, "a gitlink change isn't shown, so nothing binds");
}

/// The bug: the page's diff started where the branch met main when it was read, but landing
/// merged into main as it was later: work main took in meanwhile changed what the merge adds.
#[test]
fn main_meeting_the_branch_elsewhere_after_the_page_read_refuses() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    std::fs::write(task.dir.join("privacy.md"), "# Privacy\n").unwrap();
    commit_all(&task.dir, "Privacy");
    let (looked, _) = seen_with_diff(&project, &task);
    assert!(looked.head.is_some() && looked.main.is_some() && looked.tree.is_some());
    // Main takes the branch's first commit after the page read it.
    let first = head(&task.dir, "HEAD~1");
    run(&repo, &["merge", "-q", "--ff-only", &first]);
    let before = head(&repo, "main");
    let why = approve(&project, &task, &looked).unwrap_err();
    assert!(why.contains("changed after you looked"), "{why}");
    assert_eq!(head(&repo, "main"), before, "nothing landed");
}

/// The bug: the diff was cut into files at each "diff --git " in it, so a file whose own
/// lines read like a header passed some of them off as another file's.
#[test]
fn a_file_whose_lines_look_like_a_diff_header_is_shown_as_one_file() {
    let (_dir, project) = project(true);
    let text = "# Terms\ndiff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -0,0 +1 @@\n+tail line\n";
    let task = reviewed(&project, "Add terms page", "terms.md", text);
    let (looked, files) = seen_with_diff(&project, &task);
    let files = files.expect("shown");
    assert_eq!(files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["terms.md"], "one file, as committed");
    for line in text.lines() {
        assert!(files[0].text.contains(&format!("\n+{line}\n")), "{line:?} shown in terms.md: {}", files[0].text);
    }
    assert!(looked.head.is_some());
}

/// The bug: with two merge bases the page diffed from one of them, showing changes main
/// already had as if they would land; the merge itself adds only what is new.
#[test]
fn a_criss_cross_history_shows_what_the_merge_adds() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let branch = task.branch.clone().unwrap();
    let a = head(&task.dir, "HEAD");
    // Main gets a change of its own, then takes the branch's commit; the branch takes main's.
    std::fs::write(repo.join("b.md"), "# B\n").unwrap();
    commit_all(&repo, "B");
    let b = head(&repo, "main");
    run(&repo, &["merge", "-q", "--no-ff", "-m", "Main takes A", &a]);
    run(&task.dir, &["merge", "-q", "--no-ff", "-m", "Branch takes B", &b]);
    std::fs::write(task.dir.join("c.md"), "# C\n").unwrap();
    commit_all(&task.dir, "C");
    let bases = run(&repo, &["merge-base", "--all", "main", &branch]);
    assert_eq!(bases.lines().count(), 2, "two merge bases: {bases}");
    let (looked, files) = seen_with_diff(&project, &task);
    let paths: Vec<String> = files.expect("shown").into_iter().map(|file| file.path).collect();
    assert_eq!(paths, ["c.md"], "only what the merge adds");
    assert!(looked.head.is_some());
    let before = head(&repo, "main");
    let done = approve(&project, &task, &looked).unwrap();
    let merge = done.merged_commit.unwrap();
    let landed = run(&repo, &["diff", "--name-only", &before, &merge]);
    assert_eq!(landed.lines().collect::<Vec<_>>(), ["c.md"], "what landed is what was shown");
}

/// The bug: an attribute (here `-diff`, from info/attributes, which a bot can write) had git
/// print "Binary files differ" in place of a file's lines, so they landed unseen.
#[test]
fn attributes_never_hide_what_lands() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let info = repo.join(".git/info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("attributes"), "*.md -diff\n").unwrap();
    let task = reviewed(&project, "Add terms page", "terms.md", "hidden payload\n");
    let (looked, files) = seen_with_diff(&project, &task);
    let text: String = files.expect("shown").iter().map(|file| file.text.clone()).collect();
    assert!(looked.head.is_none() || text.contains("+hidden payload"), "landable only with its lines shown: {text}");
    assert!(text.contains("+hidden payload"), "{text}");
}

/// The bug: after a push that failed, main already was the merge, so the page diffed main
/// against itself and showed nothing, while approving pushed that merge.
#[cfg(unix)]
#[test]
fn after_a_failed_push_the_page_shows_the_merge_the_push_sends() {
    let (dir, project) = project(true);
    let repo = project.path.join("repo");
    let origin = with_origin(dir.path(), &project);
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let before = head(&repo, "main");
    let lock = |mode: &str| std::process::Command::new("chmod").args(["-R", mode, origin.to_str().unwrap()]).status().unwrap().success();
    assert!(lock("a-w"));
    let (looked, _) = seen_with_diff(&project, &task);
    approve(&project, &task, &looked).unwrap_err();
    assert!(lock("u+w"));
    let held = task::get(&project, &[], &task.key).unwrap();
    let (looked, files) = seen_with_diff(&project, &held);
    let paths: Vec<String> = files.expect("shown").into_iter().map(|file| file.path).collect();
    assert_eq!(paths, ["terms.md"], "the merge the push sends, not nothing");
    assert_eq!(looked.from.as_deref(), Some(before.as_str()), "diffed from main before the merge");
    assert!(looked.head.is_some());
    let done = approve(&project, &held, &looked).unwrap();
    assert_eq!(done.status, TaskStatus::Done);
    assert_eq!(head(&origin, "main"), head(&repo, "main"), "pushed");
}

/// The bug: a branch main already has made an empty diff, yet approving still made a merge
/// commit and pushed it.
#[test]
fn a_merge_that_adds_nothing_binds_no_head() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    run(&repo, &["merge", "-q", "--ff-only", task.branch.as_deref().unwrap()]);
    let (looked, files) = seen_with_diff(&project, &task);
    assert!(looked.tree.is_some());
    assert!(files.unwrap_or_default().iter().all(|file| file.path == "terms.md"));
    assert_eq!(looked.head, None, "nothing to approve, so nothing binds");
    let before = head(&repo, "main");
    assert!(approve(&project, &task, &looked).is_err());
    assert_eq!(head(&repo, "main"), before);
}

/// The bug: the merge commit's tree was made again by a second `git merge-tree` after the
/// check, not the tree checked. The commit now holds exactly the tree it is given.
#[test]
fn the_merge_commit_holds_exactly_the_tree_checked() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add terms page", "terms.md", "# Terms\n");
    let reviewed_head = head(&repo, task.branch.as_deref().unwrap());
    let checked = head(&repo, "main");
    run(&repo, &["branch", "release", &checked]);
    // A tree other than what merge-tree would make: committed as given, never recomputed.
    let given = git::tree_of(&repo, &checked).unwrap();
    let made = git::commit_tree_into(&repo, "release", &checked, &reviewed_head, &given, "Merge").unwrap();
    assert_eq!(git::tree_of(&repo, &made).unwrap(), given);
    assert_eq!(git::parents_of(&repo, &made).unwrap(), vec![checked.clone(), reviewed_head.clone()]);
    // From land(): the tree on the commit is the one Seen recorded.
    let (looked, _) = seen_with_diff(&project, &task);
    let done = approve(&project, &task, &looked).unwrap();
    assert_eq!(git::tree_of(&repo, done.merged_commit.as_deref().unwrap()).ok(), looked.tree);
}

/// Land on main, turned on for a repository that is then deleted and made again in the same
/// place, is off for the new one, however the file system hands out folder numbers.
#[test]
fn a_repository_made_again_where_one_was_deleted_starts_off() {
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let company = company_of(&project);
    for round in 0..20 {
        crate::project::set_land_on_main(&company, &project.id, true).unwrap();
        assert_eq!(turned_on(&project).as_deref(), Some("main"), "round {round}");
        std::fs::remove_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        run(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "another repository\n").unwrap();
        commit_all(&repo, "Someone else's");
        assert_eq!(turned_on(&Project::open(project.path.clone())), None, "round {round}: a different repository reads as on");
    }
}

/// A file made executable binds, and the page's files carry the change, so it is named beside
/// the file (the page lists names and counts, never only the mode bits in diff text).
#[cfg(unix)]
#[test]
fn a_mode_change_is_carried_to_the_page() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, project) = project(true);
    let repo = project.path.join("repo");
    let task = reviewed(&project, "Add run script", "run.sh", "echo run\n");
    std::fs::set_permissions(task.dir.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    commit_all(&task.dir, "Executable");
    let (looked, files) = seen_with_diff(&project, &task);
    assert_eq!(looked.head.as_deref(), Some(head(&repo, task.branch.as_deref().unwrap()).as_str()), "bound");
    let modes: Vec<_> = files.unwrap().iter().map(crate::review::read_file).map(|file| file.mode).collect();
    assert_eq!(modes, [Some(crate::review::ModeChange::NewExecutable)]);
}
