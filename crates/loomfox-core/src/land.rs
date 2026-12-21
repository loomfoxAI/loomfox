//! Land on main when approved: a project setting (`land_on_main = true` in `project.toml`) for
//! people who don't want every task on a pull request. Bots still work on their own task
//! branches; your approval of a task in review merges its branch into main through Merge's own
//! path ([`task::merge_commit`]) and pushes main to `origin` when the project has one.
//!
//! Nothing is lost when it can't: before anything moves, main must be up to date with origin
//! (fetched just now) and checked out in a folder to push from; the task's folder must have no
//! uncommitted changes, and its branch and main must merge cleanly. A push that fails after the
//! merge leaves main merged here and the task's folder and branch where they were, so the next
//! approval only pushes. Each failure keeps the task in review, held on you with the reason
//! (`blocked`), and puts a message in Needs you; a sign-in or certificate failure files the
//! project's git access request instead ([`crate::approval::blocks::note_git`]). Merge and Open
//! pull request stay there to finish it by hand.

use std::time::Duration;

use crate::fox::GOD;
use crate::mail::{self, Mailbox, NewMail};
use crate::project::ProjectKind;
use crate::task::{self, Blocked, Task, TaskError, TaskStatus};
use crate::{Project, git};

/// How long the check of origin's main waits on the remote.
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

/// How a task held on you after a failed landing starts its `blocked` reason, so screens can
/// tell that hold from others and offer Merge and Open pull request with it.
pub const HELD: &str = "Didn't land on main.";

/// Whether `blocked` is the hold a failed landing left.
pub fn held(blocked: &Blocked) -> bool {
    crate::task_state::by_you(&blocked.by) && blocked.reason.starts_with(HELD)
}

/// The line a bot's task prompt gets in a project that lands on main: approval of the task is
/// the merge, so it neither merges nor opens a pull request, nor asks to.
pub const BOT_NOTE: &str = "In this project, work lands on main by itself when the user approves the task. Don't merge \
your branch or open a pull request yourself, and don't ask for an approval to merge: their approval of the task is that \
approval. Commit your work on your branch before you hand it back.";

/// Whether approving `task` lands it on main: the project has the setting on, is a code
/// project, and the task has a branch of its own.
pub fn lands(project: &Project, task: &Task) -> bool {
    project.land_on_main && project.kind == ProjectKind::Code && task.branch.is_some()
}

/// The note for a bot's task prompt in `project`, when it lands on main.
pub fn bot_note(project: &Project) -> Option<&'static str> {
    (project.land_on_main && project.kind == ProjectKind::Code).then_some(BOT_NOTE)
}

/// Approve: the task moves to Done as it stands, as before, unless it [`lands`]. Then it lands
/// on main ([`land`]) and is Done once merged and pushed; when it can't, it stays in review,
/// held on you with why, a message waits in Needs you, and the error is the reason.
pub fn approve(project: &Project, task: &Task) -> Result<Task, String> {
    if !lands(project, task) {
        return task::set_status(project, task, TaskStatus::Done);
    }
    land(project, task).map_err(|why| hold(project, task, &why))
}

/// Why landing failed, in words, and whether git itself already put it in Needs you (a
/// sign-in or certificate failure, as an access request).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub words: String,
    pub filed: bool,
}

impl Refused {
    fn plain(words: impl Into<String>) -> Self {
        Self { words: words.into(), filed: false }
    }
}

impl From<TaskError> for Refused {
    fn from(error: TaskError) -> Self {
        Self::plain(match error {
            TaskError::Dirty(files) => format!("Its folder has changes that aren't committed: {}.", files.join(", ")),
            TaskError::Conflicts(files) => format!("Its branch and main changed the same files: {}.", files.join(", ")),
            other => other.to_string(),
        })
    }
}

impl From<String> for Refused {
    fn from(error: String) -> Self {
        Self::plain(error)
    }
}

/// Lands the task on main: checks first, then merges, pushes main, and tidies up (folder and
/// branch removed, Done with the merge commit). See the module notes for what each failure
/// leaves.
pub fn land(project: &Project, task: &Task) -> Result<Task, Refused> {
    if task.merges_on_github {
        return Err(Refused::plain("Its work is on GitHub, in its pull request. Merge it there."));
    }
    let (repo, base, branch) = task::git_parts(project, task)?;
    let target = task::merge_target(&base).to_string();
    let id = task.id.clone().unwrap_or_else(|| task.key.clone());
    if task.started() {
        let dirty = git::dirty_files(&task.dir)?;
        if !dirty.is_empty() {
            return Err(TaskError::Dirty(dirty).into());
        }
    }
    // With an origin: main as origin has it now, and a folder with main checked out to push
    // from, both before anything moves.
    let push_from = match git::origin_url(&repo) {
        None => None,
        Some(_) => {
            let fetched = git::fetch_branch(&repo, &target, FETCH_TIMEOUT);
            crate::approval::blocks::note_git(project, &repo, "fetch", &fetched, Some(&id));
            if let Err(said) = fetched {
                let filed = crate::blockers::git_problem(&said).is_some();
                return Err(Refused { words: format!("Git couldn't check {target} on origin: {said}"), filed });
            }
            let theirs = format!("refs/remotes/origin/{target}");
            if git::has_ref(&repo, &theirs) {
                let has = |ours: &str| git::is_ancestor(&repo, &theirs, ours) == Some(true);
                if !has(&format!("refs/heads/{target}")) && !has(&format!("refs/heads/{branch}")) {
                    return Err(Refused::plain(format!(
                        "{target} on origin has commits your {target} doesn't. Pull {target}, then approve again or merge it yourself."
                    )));
                }
            }
            let checkout = git::list_worktrees(&repo)?
                .into_iter()
                .find(|tree| tree.branch.as_deref() == Some(target.as_str()) && tree.path.is_dir())
                .ok_or_else(|| Refused::plain(format!("{target} isn't checked out in a folder, so Loomfox can't push it.")))?;
            Some(checkout.path)
        },
    };
    let commit = task::merge_commit(&repo, &base, &branch, task)?;
    if let Some(dir) = push_from {
        let pushed = git::push_branch(&dir, &target);
        crate::approval::blocks::note_git(project, &repo, "push", &pushed, Some(&id));
        if let Err(said) = pushed {
            // Main has the work here; the folder and branch stay so the next approval only pushes.
            task::set_merged_commit(project, task, &commit)?;
            let filed = crate::blockers::git_problem(&said).is_some();
            return Err(Refused {
                words: format!("It's merged into {target} here, but pushing {target} to origin failed: {said}"),
                filed,
            });
        }
    }
    Ok(task::finish_merge(project, task, &repo, &branch, commit)?)
}

/// After a failed landing: the task stays in review (or goes there), held on you with why, and
/// unless git already filed an access request, a message waits in Needs you. Returns the words
/// the screen shows.
fn hold(project: &Project, task: &Task, why: &Refused) -> String {
    let id = task.id.clone().unwrap_or_else(|| task.key.clone());
    let words = format!("{id} didn't land on main. {} Merge it or open a pull request from Code mode.", why.words.trim_end());
    let current = task::get(project, &[], &task.key).unwrap_or_else(|_| task.clone());
    let reason = format!("{HELD} {}", why.words.trim_end());
    let held = if current.status == TaskStatus::Review { Ok(current) } else { task::set_status(project, &current, TaskStatus::Review) };
    if let Ok(held) = held {
        let _ = task::set_blocked(project, &held, Some(Blocked { by: "you".into(), reason }));
    }
    if !why.filed
        && let Some(company) =
            project.path.parent().filter(|dir| dir.file_name().is_some_and(|name| name == "projects")).and_then(std::path::Path::parent)
    {
        let _ = mail::post(company, &Mailbox::God, NewMail {
            from: GOD.into(),
            from_name: "Loomfox".into(),
            to: GOD.into(),
            kind: mail::Kind::Done,
            subject: format!("{id} didn't land on main"),
            body: words.clone(),
            reply_to: None,
            task: Some(id),
            interrupt: false,
        });
    }
    words
}

#[cfg(test)]
mod tests;
