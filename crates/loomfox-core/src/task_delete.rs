//! Deleting a task, from any status: it goes to the Trash, with Undo right after.
//!
//! [`preview`] says what goes: the task, its chat and its sessions' links; its own folder (with
//! the uncommitted files in it); its branch (renamed to `trash/<id>`, never deleted, and only
//! when it is provably the task's own); its sub-tasks; and the tasks that wait for it. [`delete`] moves the
//! task's record (`tasks/{stem}.*`) and its folder (`work/{stem}/`, still a git worktree) into
//! one folder in the Trash, `task-{id}/`, and keeps what it did in `deleted/` in the company.
//! The sessions themselves are untouched: a `relinked` line in each session file takes it off
//! the task, so a new task that gets the same number never inherits them. Tasks that waited for
//! it stop waiting, and a sub-task you keep becomes a top-level task.
//!
//! Right after, [`undo`] (the toast's Undo) puts it all back from what [`delete`] returned, in
//! the company it was deleted from, while nothing has taken its place. After that the task
//! stays in the Trash. Stopping its sessions is the caller's: [`delete`] refuses while one the
//! caller says runs is linked to a task it would take.
//!
//! A folder project's tasks run in the project folder, and a task from before tasks in a bot's
//! own folder: neither folder ever moves, only the record does.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::platform::RealPath;
use crate::project::ProjectKind;
use crate::record_lock::RecordLock;
use crate::task::{self, Blocked, Task};
use crate::{Company, Project, activity, git, time};

/// A task, as the sheet and the record name it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRef {
    /// Its project's id.
    pub project: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub title: String,
}

impl TaskRef {
    fn of(project: &Project, task: &Task) -> Self {
        Self { project: project.id.clone(), key: task.key.clone(), id: task.id.clone(), title: task.title.clone() }
    }

    /// Its short id (FRG-12), else `#12`.
    pub fn label(&self) -> String {
        self.id.clone().unwrap_or_else(|| format!("#{}", self.key))
    }
}

/// What deleting a task takes with it, as the sheet lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub task: TaskRef,
    /// Its own folder, which moves to the Trash.
    pub folder: Option<PathBuf>,
    /// The uncommitted files in it.
    pub dirty: Vec<String>,
    /// Its branch, when it has one.
    pub branch: Option<String>,
    /// What the branch merges into.
    pub base: Option<String>,
    /// The branch's commits its base doesn't have.
    pub unmerged: usize,
    /// What the branch is renamed to (`trash/FRG-12`), merged or not: a delete never deletes a
    /// branch. None when it has none, or it isn't only this task's ([`Preview::left_branch`]).
    pub kept_as: Option<String>,
    /// Its branch, left as it is: it isn't provably only this task's (not the `task/{stem}`
    /// Loomfox made for it, or a base, the default branch, checked out in the repository, or
    /// named by another task), or git couldn't say.
    pub left_branch: Option<String>,
    /// Its sub-tasks.
    pub subtasks: Vec<TaskRef>,
    /// Every task under it: its sub-tasks, theirs, and so on.
    pub below: Vec<TaskRef>,
    /// The tasks that wait for it (depend on it, or are marked blocked by it).
    pub dependents: Vec<TaskRef>,
    /// The sessions linked to it.
    pub sessions: usize,
    /// The messages in its chat.
    pub messages: usize,
}

/// How to delete.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Keep its sub-tasks as top-level tasks; else they are deleted too.
    pub keep_subtasks: bool,
    /// The session files the caller knows run now: deleting refuses while one is linked to a
    /// task it would take.
    pub running: Vec<PathBuf>,
}

/// Its own folder, moved into its place in the Trash.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// A git worktree, moved with `git worktree move` (it stays linked).
    pub git: bool,
}

/// Its branch, renamed out of the way (never deleted).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    pub name: String,
    /// The name it is kept under in the meantime: `trash/<id>`.
    pub kept_as: String,
}

/// One task deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gone {
    pub task: TaskRef,
    pub n: u32,
    pub stem: String,
    /// Its folder in the Trash folder: one name.
    pub entry: String,
    /// What moved from `tasks/`: its file and those beside it (`{stem}.chat.jsonl`, …).
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<Folder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<Branch>,
    /// The session files (in the project's `sessions/`) taken off it.
    #[serde(default)]
    pub sessions: Vec<String>,
    /// The approvals taken off it: number, and the task they named.
    #[serde(default)]
    pub approvals: Vec<(u32, String)>,
}

/// A change to a task that stays, so nothing points at one that went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Change {
    /// `id` left its `deps`, from place `at`.
    Deps { project: String, key: String, id: String, at: usize },
    /// It was marked blocked by one that went.
    Blocked { project: String, key: String, was: Blocked },
    /// It was a sub-task of `was`, and is a top-level task now.
    Parent { project: String, key: String, was: String },
    /// `id` left its sub-task order, from place `at`.
    Order { project: String, key: String, id: String, at: usize },
}

/// What [`delete`] did, kept in `deleted/` (and in memory for [`undo`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deleted {
    /// The company it was deleted from: only that company can bring it back.
    pub company: PathBuf,
    pub at: String,
    /// The task you deleted.
    pub task: TaskRef,
    /// Its folder in the Trash.
    pub moved_to: PathBuf,
    /// It, then the sub-tasks that went with it.
    pub gone: Vec<Gone>,
    #[serde(default)]
    pub changes: Vec<Change>,
    /// Tasks that still name what went, as they couldn't be changed: said to you, not kept.
    #[serde(skip)]
    pub missed: Vec<String>,
}

impl Deleted {
    /// Its branch kept in the Trash (`trash/FRG-12`), if any.
    pub fn kept_branch(&self) -> Option<&str> {
        self.gone.first().and_then(|gone| gone.branch.as_ref()).map(|branch| branch.kept_as.as_str())
    }
}

/// The folder of the company's deleted-task records.
fn records(company: &Path) -> PathBuf {
    company.join("deleted")
}

fn record_path(company: &Path, deleted: &Deleted) -> Option<PathBuf> {
    let name = deleted.moved_to.file_name()?.to_string_lossy().into_owned();
    Some(records(company).join(format!("{name}.json")))
}

fn canonical(path: &Path) -> PathBuf {
    path.real_path().unwrap_or_else(|_| path.to_path_buf())
}

/// Every task of the company with a file, in projects that are there, with its project.
fn all_tasks(company: &Company) -> Vec<(Project, Task)> {
    let mut out = Vec::new();
    for project in company.projects().into_iter().filter(|project| !project.removed) {
        for found in task::list(&project, &[], &|fox| fox.to_string()) {
            if found.file.is_some() {
                out.push((project.clone(), found));
            }
        }
    }
    out
}

/// Every task under `id` (sub-tasks, theirs, …), by place in `all`, nearest first.
fn below(all: &[(Project, Task)], id: &str) -> Vec<usize> {
    let mut seen: HashSet<String> = HashSet::from([id.to_string()]);
    let mut out: Vec<usize> = Vec::new();
    let mut next = vec![id.to_string()];
    while let Some(parent) = next.pop() {
        for (ix, (_, child)) in all.iter().enumerate() {
            if child.parent.as_deref() != Some(parent.as_str()) {
                continue;
            }
            let Some(child_id) = child.id.clone() else { continue };
            if seen.insert(child_id.clone()) {
                out.push(ix);
                next.insert(0, child_id);
            }
        }
    }
    out
}

/// The task's own folder: `work/{stem}/` of a code project, a real folder (not a link) inside
/// the project. Never a folder project's folder, or a bot's own from before tasks.
fn own_folder(project: &Project, task: &Task) -> Option<PathBuf> {
    if project.kind != ProjectKind::Code || task.legacy {
        return None;
    }
    let dir = project.path.join("work").join(&task.stem);
    if task.dir != dir || !std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
        return None;
    }
    canonical(&dir).starts_with(canonical(&project.path.join("work"))).then_some(dir)
}

/// The task's files in `tasks/`: `{stem}.md` and those named after it (`{stem}.chat.jsonl`,
/// `{stem}.edits.jsonl`, `{stem}.files/`, `{stem}.report.md`).
fn sidecars(project: &Project, task: &Task) -> Vec<String> {
    let prefix = format!("{}.", task.stem);
    crate::list_dir(&task::tasks_dir(project)).into_iter().map(|entry| entry.name).filter(|name| name.starts_with(&prefix)).collect()
}

/// The session files in `project` linked to `task` now.
fn linked_sessions(project: &Project, task: &Task) -> Vec<PathBuf> {
    project
        .sessions()
        .into_iter()
        .filter(|file| crate::usage::read_session(file, &project.id).is_some_and(|session| session.task.as_deref() == Some(task.key.as_str())))
        .collect()
}

/// The approvals that name `task`: by its short id, or (in its project) by its key or stem.
fn linked_approvals(company: &Path, project: &Project, task: &Task) -> Vec<crate::approval::Approval> {
    crate::approval::list(company)
        .into_iter()
        .filter(|approval| {
            let Some(named) = approval.task.as_deref().map(str::trim) else { return false };
            let by_id = task.id.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(named));
            let here = approval.project.as_deref() == Some(project.id.as_str()) && (named == task.key || named == task.stem);
            by_id || here
        })
        .collect()
}

/// The approvals linked to `task` (in `company`), by number: what "being decided" is checked
/// against.
pub fn approvals_of(company: &Company, project: &Project, task: &Task) -> Vec<u32> {
    linked_approvals(&company.path, project, task).into_iter().map(|approval| approval.n).collect()
}

/// A name for the Trash: one plain part.
fn plain(text: &str) -> String {
    crate::fox::slug_or(text, "task")
}

/// What its branch would be kept as: `trash/<id>`, unique among `repo`'s branches.
fn trash_branch(repo: &Path, task: &Task) -> String {
    let label = task.id.clone().unwrap_or_else(|| task.key.clone());
    let base = format!("trash/{}", label.replace(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'), "-"));
    crate::fox::unique_id(&base, &git::local_branches(repo))
}

/// Its branch in `repo`, and whether it is provably only this task's.
enum TaskBranch {
    None,
    /// Its own: renamed to `trash/<id>`. With its commits its base doesn't have.
    Own(String, usize),
    /// Left as it is.
    Shared(String),
}

/// What [`TaskBranch`] the task has. Its own only when every check says so, and anything git
/// can't answer leaves it alone: it is named `task/{stem}`, the name Loomfox makes for it (the
/// task file's `branch`, which an agent can write, isn't trusted alone, nor is what its folder
/// has checked out); and it is none of `main`, `master`, the repository's default branch
/// (`origin/HEAD`'s), the branch checked out in it, this task's base, or a branch another task
/// names as its own or as its base.
fn task_branch(repo: &Path, project: &Project, task: &Task, all: &[(Project, Task)]) -> TaskBranch {
    let Some(name) = task.branch.clone().filter(|branch| !branch.trim().is_empty()) else { return TaskBranch::None };
    if !git::has_branch(repo, &name) {
        return TaskBranch::None;
    }
    if name != format!("task/{}", task.stem) || git::check_plain_branch(repo, &name).is_err() {
        return TaskBranch::Shared(name);
    }
    let (Some(default), Ok(head), Some(base)) = (git::default_base(repo), git::head_branch(repo), task::base_branch(repo, task)) else {
        return TaskBranch::Shared(name);
    };
    let mut protected: Vec<String> = vec!["main".into(), "master".into(), task::merge_target(&default).into(), task::merge_target(&base).into()];
    protected.extend(head);
    for (p, other) in all {
        if p.path == project.path && other.key == task.key {
            continue;
        }
        protected.extend(other.branch.clone());
        protected.extend(other.base.as_deref().map(|base| task::merge_target(base).to_string()));
    }
    if protected.iter().any(|other| other.trim() == name) {
        return TaskBranch::Shared(name);
    }
    TaskBranch::Own(name.clone(), task::unmerged(repo, task).len())
}

/// Why `task` can't be deleted at all.
fn deletable(task: &Task) -> Result<u32, String> {
    match (task.file.as_ref(), task.n) {
        (Some(_), Some(n)) => Ok(n),
        _ => Err(format!("{} is a folder from before tasks, not a task. Discard it instead.", task.title)),
    }
}

/// What deleting task `key` in `project` takes with it.
pub fn preview(company: &Company, project: &Project, key: &str) -> Result<Preview, String> {
    let found = task::get(project, &[], key)?;
    deletable(&found)?;
    let all = all_tasks(company);
    let mut out = Preview {
        task: TaskRef::of(project, &found),
        sessions: linked_sessions(project, &found).len(),
        messages: task::chat(project, &found).len(),
        ..Preview::default()
    };
    if let Some(folder) = own_folder(project, &found) {
        out.dirty = if git::top_level(&folder).is_some() { git::dirty_files(&folder).unwrap_or_default() } else { Vec::new() };
        out.folder = Some(folder);
    }
    if let Some(repo) = project.repo() {
        out.base = task::base_branch(&repo, &found).map(|base| task::merge_target(&base).to_string());
        match task_branch(&repo, project, &found, &all) {
            TaskBranch::None => {},
            TaskBranch::Own(name, unmerged) => {
                out.unmerged = unmerged;
                out.kept_as = Some(trash_branch(&repo, &found));
                out.branch = Some(name);
            },
            TaskBranch::Shared(name) => {
                out.left_branch = Some(name.clone());
                out.branch = Some(name);
            },
        }
    }
    if let Some(id) = found.id.as_deref() {
        out.subtasks = all.iter().filter(|(_, other)| other.parent.as_deref() == Some(id)).map(|(p, t)| TaskRef::of(p, t)).collect();
        out.below = below(&all, id).into_iter().map(|ix| TaskRef::of(&all[ix].0, &all[ix].1)).collect();
        out.dependents = all
            .iter()
            .filter(|(_, other)| other.id.as_deref() != Some(id))
            .filter(|(_, other)| other.deps.iter().any(|dep| dep == id) || other.blocked.as_ref().is_some_and(|blocked| blocked.by == id))
            .map(|(p, t)| TaskRef::of(p, t))
            .collect();
    }
    Ok(out)
}

/// Deletes task `key` in `project` (and, unless `options.keep_subtasks`, every task under it):
/// see the module. Refused for a folder from before tasks, and while a session in
/// `options.running` is linked to a task it would take. When one task can't move, those
/// already moved come back and nothing is deleted.
pub fn delete(company: &Company, project: &Project, key: &str, options: &Options, trash: &Path) -> Result<Deleted, String> {
    let root = task::get(project, &[], key)?;
    deletable(&root)?;
    let all = all_tasks(company);
    let mut doomed: Vec<(Project, Task)> = vec![(project.clone(), root.clone())];
    if !options.keep_subtasks
        && let Some(id) = root.id.as_deref()
    {
        doomed.extend(below(&all, id).into_iter().map(|ix| all[ix].clone()));
    }
    let running: Vec<PathBuf> = options.running.iter().map(|file| canonical(file)).collect();
    for (p, t) in &doomed {
        if linked_sessions(p, t).iter().any(|file| running.contains(&canonical(file))) {
            return Err(format!("A session is running on {}. Stop it first.", TaskRef::of(p, t).label()));
        }
    }
    std::fs::create_dir_all(trash).map_err(|error| format!("{}: {error}", trash.display()))?;
    let taken: Vec<String> = crate::list_dir(trash).into_iter().map(|entry| entry.name).collect();
    let label = TaskRef::of(project, &root).label();
    let bundle = trash.join(crate::fox::unique_id(&format!("task-{}", plain(&label)), &taken));
    std::fs::create_dir(&bundle).map_err(|error| format!("Could not make {} in the Trash: {error}", bundle.display()))?;

    let mut gone: Vec<Gone> = Vec::new();
    for (ix, (p, t)) in doomed.iter().enumerate() {
        match trash_one(p, t, &bundle, ix, &all) {
            Ok(one) => gone.push(one),
            Err(error) => {
                for one in gone.iter().rev() {
                    if let Some(p) = doomed.iter().map(|(p, _)| p).find(|p| p.id == one.task.project) {
                        let _ = put_back(p, one, &bundle);
                    }
                }
                let _ = std::fs::remove_dir(&bundle);
                return Err(error);
            },
        }
    }

    // Nothing points at what went: tasks stop waiting for it, and sub-tasks kept lose it.
    let went: HashSet<String> = gone.iter().filter_map(|one| one.task.id.clone()).collect();
    let (changes, missed) = unhook(company, &went);
    for (one, (p, t)) in gone.iter_mut().zip(&doomed) {
        for file in linked_sessions(p, t) {
            if relink(&file, None).is_ok()
                && let Some(name) = file.file_name()
            {
                one.sessions.push(name.to_string_lossy().into_owned());
            }
        }
        for approval in linked_approvals(&company.path, p, t) {
            let was = approval.task.clone().unwrap_or_default();
            if crate::approval::set_task(&approval, None).is_ok() {
                one.approvals.push((approval.n, was));
            }
        }
    }
    let deleted = Deleted { company: company.path.clone(), at: time::now(), task: TaskRef::of(project, &root), moved_to: bundle, gone, changes, missed };
    for one in &deleted.gone {
        let event = activity::Event::new(activity::verb::DELETED).task(one.task.id.clone().or_else(|| Some(one.task.key.clone())), &one.task.title);
        activity::append(&company.path, &event);
    }
    // A failure to keep the record doesn't undo the delete; Undo then refuses.
    let _ = save_record(&company.path, &deleted);
    Ok(deleted)
}

/// Moves one task into `bundle`: its folder, its branch out of the way, then its record. What
/// it moved goes back when a step fails.
fn trash_one(project: &Project, task: &Task, bundle: &Path, ix: usize, all: &[(Project, Task)]) -> Result<Gone, String> {
    let n = deletable(task)?;
    let entry = format!("{ix}-{}", plain(&format!("{}-{}", project.id, task.stem)));
    let dir = bundle.join(&entry);
    std::fs::create_dir_all(dir.join("tasks")).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut one = Gone { task: TaskRef::of(project, task), n, stem: task.stem.clone(), entry, ..Gone::default() };
    let repo = project.repo();
    // Read before its folder moves: whether the folder has it checked out counts.
    let branch = match &repo {
        Some(repo) => match task_branch(repo, project, task, all) {
            TaskBranch::Own(name, _) => Some(name),
            TaskBranch::None | TaskBranch::Shared(_) => None,
        },
        None => None,
    };
    let fail = |one: &Gone, error: String| {
        let _ = put_back(project, one, bundle);
        error
    };

    if let Some(src) = own_folder(project, task) {
        let to = dir.join("folder");
        let worktree = repo.as_deref().filter(|_| git::top_level(&src).is_some_and(|top| canonical(&top) == canonical(&src)));
        let moved = match worktree {
            Some(repo) => git::move_worktree(repo, &src, &to),
            None => std::fs::rename(&src, &to).map_err(|error| error.to_string()),
        };
        moved.map_err(|error| fail(&one, format!("Could not move {} to the Trash, so {} wasn't deleted: {error}", src.display(), one.task.label())))?;
        one.folder = Some(Folder { git: worktree.is_some() });
    }

    if let (Some(repo), Some(name)) = (repo.as_deref(), branch) {
        // Renamed, merged or not: a delete never deletes a branch.
        let kept = trash_branch(repo, task);
        if let Err(error) = git::rename_branch(repo, &name, &kept) {
            return Err(fail(&one, format!("Could not move {name} out of the way, so {} wasn't deleted: {error}", one.task.label())));
        }
        one.branch = Some(Branch { name, kept_as: kept });
    }

    let from = task::tasks_dir(project);
    for name in sidecars(project, task) {
        // The task's own file moves under its lock: an edit that read it a moment ago can't write
        // it back once it is in the Trash.
        let lock = (name == format!("{}.md", task.stem)).then(|| RecordLock::take(&from.join(&name), "This task"));
        if let Some(Err(error)) = lock {
            return Err(fail(&one, format!("{} wasn't deleted: {error}", one.task.label())));
        }
        if let Err(error) = std::fs::rename(from.join(&name), dir.join("tasks").join(&name)) {
            return Err(fail(&one, format!("Could not move {name} to the Trash, so {} wasn't deleted: {error}", one.task.label())));
        }
        one.files.push(name);
    }
    if !one.files.iter().any(|name| *name == format!("{}.md", task.stem)) {
        return Err(fail(&one, format!("{}'s file didn't move, so it wasn't deleted.", one.task.label())));
    }
    Ok(one)
}

/// Puts back what [`trash_one`] moved of `one` (all of it or part): its record, its branch,
/// then its folder.
fn put_back(project: &Project, one: &Gone, bundle: &Path) -> Result<(), String> {
    let dir = bundle.join(&one.entry);
    let to = task::tasks_dir(project);
    let mut failed: Vec<String> = Vec::new();
    for name in &one.files {
        if let Err(error) = std::fs::rename(dir.join("tasks").join(name), to.join(name)) {
            failed.push(format!("{name}: {error}"));
        }
    }
    let folder = project.path.join("work").join(&one.stem);
    let repo = project.repo();
    if let (Some(fate), Some(repo)) = (&one.branch, repo.as_deref())
        && let Err(error) = git::rename_branch(repo, &fate.kept_as, &fate.name)
    {
        failed.push(format!("{}: {error}", fate.name));
    }
    if let Some(moved) = &one.folder {
        let from = dir.join("folder");
        let back = match (moved.git, repo.as_deref()) {
            (true, Some(repo)) => git::move_worktree(repo, &from, &folder),
            _ => std::fs::rename(&from, &folder).map_err(|error| error.to_string()),
        };
        if let Err(error) = back {
            failed.push(format!("{}: {error}", folder.display()));
        }
    }
    // What is left of its place in the Trash, when empty.
    let _ = std::fs::remove_dir(dir.join("tasks"));
    let _ = std::fs::remove_dir(&dir);
    if failed.is_empty() { Ok(()) } else { Err(failed.join("; ")) }
}

/// Takes the tasks in `went` (short ids) out of every task that stays: its `deps`, its
/// `blocked`, its parent and its sub-task order. Each change is returned for [`undo`], and each
/// task that couldn't be changed is said in the second list.
fn unhook(company: &Company, went: &HashSet<String>) -> (Vec<Change>, Vec<String>) {
    if went.is_empty() {
        return (Vec::new(), Vec::new());
    }
    unhook_listed(all_tasks(company), went)
}

/// [`unhook`] over `listed`. Whether a task names what went is asked of its file under its
/// lock, never of the listed copy: a task that came to name it after the list was made loses
/// it too. A task that names nothing in `went` isn't written. One whose lock can't be had is
/// said only when the listed copy named what went.
fn unhook_listed(listed: Vec<(Project, Task)>, went: &HashSet<String>) -> (Vec<Change>, Vec<String>) {
    let (mut changes, mut missed) = (Vec::new(), Vec::new());
    for (project, found) in listed {
        let named = || {
            found.deps.iter().any(|id| went.contains(id))
                || found.blocked.as_ref().is_some_and(|blocked| went.contains(&blocked.by))
                || found.parent.as_ref().is_some_and(|parent| went.contains(parent))
                || task::subtask_order(&found).iter().any(|id| went.contains(id))
        };
        let (pid, key) = (project.id.clone(), found.key.clone());
        match task::unhook(&project, &found, went) {
            Ok(took) => changes.extend(took.into_iter().map(|hook| match hook {
                task::Hook::Dep(id, at) => Change::Deps { project: pid.clone(), key: key.clone(), id, at },
                task::Hook::Blocked(was) => Change::Blocked { project: pid.clone(), key: key.clone(), was },
                task::Hook::Parent(was) => Change::Parent { project: pid.clone(), key: key.clone(), was },
                task::Hook::Order(id, at) => Change::Order { project: pid.clone(), key: key.clone(), id, at },
            })),
            Err(error) if named() => missed.push(format!("{} still names what was deleted: {error}", found.id.as_deref().unwrap_or(&found.key))),
            Err(_) => {},
        }
    }
    (changes, missed)
}

/// Puts back each change in `changes` where nothing took its place since [`unhook`]. Each task
/// that couldn't be changed is said.
fn rehook(company: &Company, changes: &[Change]) -> Vec<String> {
    let projects = company.projects();
    let mut each: Vec<((String, String), Vec<task::Hook>)> = Vec::new();
    for change in changes {
        let (place, hook) = match change {
            Change::Deps { project, key, id, at } => ((project, key), task::Hook::Dep(id.clone(), *at)),
            Change::Blocked { project, key, was } => ((project, key), task::Hook::Blocked(was.clone())),
            Change::Parent { project, key, was } => ((project, key), task::Hook::Parent(was.clone())),
            Change::Order { project, key, id, at } => ((project, key), task::Hook::Order(id.clone(), *at)),
        };
        let place = (place.0.clone(), place.1.clone());
        match each.iter_mut().find(|(at, _)| *at == place) {
            Some((_, hooks)) => hooks.push(hook),
            None => each.push((place, vec![hook])),
        }
    }
    let mut missed = Vec::new();
    for ((pid, key), hooks) in each {
        let Some(project) = projects.iter().find(|project| project.id == pid) else { continue };
        // Gone since: nothing to put back.
        let Some(found) = task::get(project, &[], &key).ok().filter(|found| found.file.is_some()) else { continue };
        if let Err(error) = task::rehook(project, &found, &hooks) {
            missed.push(format!("{} doesn't name it again: {error}", found.id.as_deref().unwrap_or(&key)));
        }
    }
    missed
}

/// Appends a `relinked` line to session file `file`: from now on it belongs to `task`.
fn relink(file: &Path, task: Option<&str>) -> Result<(), String> {
    let line = serde_json::json!({ "ts": time::now(), "event": "relinked", "task": task });
    let mut text = line.to_string();
    text.push('\n');
    crate::fs::append_line(file, text.as_bytes()).map_err(|error| format!("{}: {error}", file.display()))
}

fn save_record(company: &Path, deleted: &Deleted) -> Result<(), String> {
    let path = record_path(company, deleted).ok_or("No record name.")?;
    std::fs::create_dir_all(records(company)).map_err(|error| error.to_string())?;
    let text = serde_json::to_string_pretty(deleted).map_err(|error| error.to_string())?;
    crate::write_atomic(&path, text.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// One plain name: no folder part, not `.` or `..`.
fn one_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\']) && Path::new(name).file_name().is_some_and(|file| file == name)
}

/// Its folder is a real folder directly in `trash`, named as [`delete`] names it, and every part
/// of the record names a plain file of its own task.
fn in_trash(deleted: &Deleted, trash: &Path) -> bool {
    let named = deleted.moved_to.file_name().is_some_and(|name| name.to_string_lossy().starts_with("task-"));
    let placed = deleted.moved_to.parent() == Some(trash);
    let real = std::fs::symlink_metadata(&deleted.moved_to).is_ok_and(|meta| meta.is_dir());
    let parts = deleted.gone.iter().all(|one| {
        let stem_ok = task::parse_name(&format!("{}.md", one.stem)) == Some((one.n, one.stem.clone())) && one_name(&one.stem);
        let prefix = format!("{}.", one.stem);
        stem_ok
            && one_name(&one.entry)
            && std::fs::symlink_metadata(deleted.moved_to.join(&one.entry)).is_ok_and(|meta| meta.is_dir())
            && one.files.iter().all(|name| one_name(name) && name.starts_with(&prefix))
            && one.sessions.iter().all(|name| one_name(name) && name.ends_with(".jsonl"))
    });
    named && placed && real && !deleted.gone.is_empty() && parts
}

/// Undoes [`delete`] right after, from `deleted` as it returned: every task comes back with its
/// record, folder and branch, its sessions and approvals are linked to it again, and the tasks
/// that waited for it (or were under it) do again, each only while it is still as delete left
/// it. Refused for another company than the one it was deleted from, without its record in
/// `deleted/`, or when something took its place: a new task with its number, a folder or branch
/// with its name.
pub fn undo(company: &Company, deleted: &Deleted, trash: &Path) -> Result<(), String> {
    let label = deleted.task.label();
    let kept = record_path(&company.path, deleted)
        .and_then(|path| crate::read_regular(&path))
        .and_then(|text| serde_json::from_str::<Deleted>(&text).ok());
    if deleted.company != company.path || kept.as_ref() != Some(deleted) {
        return Err(format!("{label} wasn't deleted from {}.", company.name));
    }
    if !in_trash(deleted, trash) {
        return Err(format!("{label} isn't in the Trash any more."));
    }
    let projects: Vec<Project> = company.projects().into_iter().filter(|project| !project.removed).collect();
    let mut places: Vec<&Project> = Vec::new();
    let ids: Vec<String> = all_tasks(company).into_iter().filter_map(|(_, found)| found.id).collect();
    for one in &deleted.gone {
        let name = one.task.label();
        let project = projects.iter().find(|project| project.id == one.task.project).ok_or_else(|| format!("{name}'s project isn't here any more, so it stays in the Trash."))?;
        let taken = crate::list_dir(&task::tasks_dir(project)).iter().any(|entry| task::parse_name(&entry.name).is_some_and(|(n, _)| n == one.n));
        if taken || one.task.id.as_ref().is_some_and(|id| ids.contains(id)) {
            return Err(format!("A new task took {name}'s number, so it stays in the Trash."));
        }
        if one.folder.is_some() && std::fs::symlink_metadata(project.path.join("work").join(&one.stem)).is_ok() {
            return Err(format!("There is a folder where {name}'s was, so it stays in the Trash."));
        }
        if let Some(fate) = &one.branch {
            let repo = project.repo().ok_or_else(|| format!("{}'s repository is gone, so {name} stays in the Trash.", project.name))?;
            if git::has_branch(&repo, &fate.name) {
                return Err(format!("There is a branch {} again, so {name} stays in the Trash.", fate.name));
            }
            if !git::has_branch(&repo, &fate.kept_as) {
                return Err(format!("Its branch {} is gone, so {name} stays in the Trash.", fate.kept_as));
            }
        }
        places.push(project);
    }
    let mut failed: Vec<String> = Vec::new();
    for (one, project) in deleted.gone.iter().zip(&places) {
        if let Err(error) = put_back(project, one, &deleted.moved_to) {
            failed.push(error);
        }
    }
    let missed = rehook(company, &deleted.changes);
    let approvals = crate::approval::list(&company.path);
    for (one, project) in deleted.gone.iter().zip(&places) {
        for name in &one.sessions {
            let file = project.sessions_dir().join(name);
            if crate::usage::read_session(&file, &project.id).is_some_and(|session| session.task.is_none()) {
                let _ = relink(&file, Some(&one.task.key));
            }
        }
        for (n, was) in &one.approvals {
            if let Some(approval) = approvals.iter().find(|approval| approval.n == *n && approval.task.is_none()) {
                let _ = crate::approval::set_task(approval, Some(was));
            }
        }
        let event = activity::Event::new(activity::verb::UNDELETED).task(one.task.id.clone().or_else(|| Some(one.task.key.clone())), &one.task.title);
        activity::append(&company.path, &event);
    }
    if !failed.is_empty() {
        // What didn't come back is still in the Trash, and so is the record of it.
        return Err(format!("{label} came back, but not all of it: {}", failed.join("; ")));
    }
    let _ = std::fs::remove_dir(&deleted.moved_to);
    if let Some(path) = record_path(&company.path, deleted) {
        let _ = std::fs::remove_file(path);
    }
    if !missed.is_empty() {
        return Err(format!("{label} came back, but {}", missed.join("; ")));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
