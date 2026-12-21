//! Land on main when approved: a project setting for people who don't want every task on a pull
//! request. Bots still work on their own task branches; your approval of a task in review merges
//! exactly the commit you reviewed into the project's main and pushes main to `origin` when the
//! project has one.
//!
//! Only you turn it on, from Settings, Code mode's Source control or `loomfox project
//! land-on-main`: that records the choice, and the branch work lands on, in Loomfox's own state
//! (never a folder an agent can write), next to `land_on_main = true` in `project.toml` for
//! people to read. Landing needs both; a `project.toml` a bot edited on its own lands nothing
//! ([`turned_on`]).
//!
//! An approval is bound to what you saw ([`Seen`]): whether the button said it lands, where, and
//! the branch's head commit when the page was read. Landing refuses, before anything moves,
//! when any of that changed, when the task left review, when its base isn't the recorded
//! branch, when its folder has uncommitted changes, or (with an origin, fetched just now) when
//! your main isn't exactly origin's (it would push commits nobody approved here). A conflict, or
//! local changes in the main checkout, stop the merge without moving main. A push that fails
//! after the merge leaves main merged here and the task's folder and branch where they were, so
//! the next approval only pushes that same merge.
//!
//! Each refusal keeps the task in review, held on you with the reason (`blocked`), and leaves a
//! note in Needs you; a sign-in or certificate failure files the project's git access request
//! instead ([`crate::approval::blocks::note_git`]). Merge and Open pull request stay there to
//! finish it by hand.

use std::path::Path;
use std::time::Duration;

use crate::fox::GOD;
use crate::mail::{self, Mailbox, NewMail};
use crate::project::ProjectKind;
use crate::task::{self, Blocked, Task, TaskError, TaskStatus};
use crate::{Project, git};

/// How long the check of origin's main waits on the remote.
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

/// Where your choice is kept, in Loomfox's own state folder.
const STATE_FILE: &str = "land-on-main.toml";

/// How a task held on you after a failed landing starts its `blocked` reason, so screens can
/// tell that hold from others and offer Merge and Open pull request with it.
pub const HELD: &str = "Didn't land on main.";

/// The line a bot's task prompt gets in a project that lands on main: approval of the task is
/// the merge, so it neither merges nor opens a pull request, nor asks to.
pub const BOT_NOTE: &str = "In this project, work lands on main by itself when the user approves the task. Don't merge \
your branch or open a pull request yourself, and don't ask for an approval to merge: their approval of the task is that \
approval. Commit your work on your branch before you hand it back.";

/// Whether `blocked` is the hold a failed landing left.
pub fn held(blocked: &Blocked) -> bool {
    crate::task_state::by_you(&blocked.by) && blocked.reason.starts_with(HELD)
}

/// The branch `project` lands approved work on, when you turned it on: your record in
/// Loomfox's state and `land_on_main = true` in `project.toml` must both say so. None for
/// anything else, a `project.toml` a bot edited on its own included.
pub fn turned_on(project: &Project) -> Option<String> {
    if !project.land_on_main || project.kind != ProjectKind::Code || project.repo().is_none() {
        return None;
    }
    let here = key(project);
    read_records().into_iter().find(|(path, _)| *path == here).map(|(_, target)| target)
}

/// The branch a project's work would land on if turned on now: the repository's default base
/// (`origin/main` lands on `main`), else what its main checkout has.
pub fn default_target(repo: &Path) -> Option<String> {
    git::default_base(repo).map(|base| task::merge_target(&base).to_string()).or_else(|| git::head_branch(repo).ok().flatten())
}

/// Records (`Some(target)`) or forgets your choice for `project` in Loomfox's state. Only the
/// screens and command a person uses call it ([`crate::project::set_land_on_main`]).
pub(crate) fn record(project: &Project, target: Option<&str>) -> Result<(), String> {
    let file = git::state_file(STATE_FILE).ok_or("No folder for Loomfox's settings: set HOME.")?;
    let here = key(project);
    let mut kept: Vec<(String, String)> = read_records().into_iter().filter(|(path, _)| *path != here).collect();
    if let Some(target) = target {
        kept.push((here, target.to_string()));
    }
    let mut text = String::new();
    for (path, target) in &kept {
        text.push_str(&format!(
            "[[project]]\npath = {}\ntarget = {}\n\n",
            toml::Value::String(path.clone()),
            toml::Value::String(target.clone())
        ));
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    crate::write_atomic(&file, text.as_bytes()).map_err(|error| error.to_string())
}

fn read_records() -> Vec<(String, String)> {
    let Some(text) = git::state_file(STATE_FILE).and_then(|file| std::fs::read_to_string(file).ok()) else {
        return Vec::new();
    };
    let table: toml::Table = text.parse().unwrap_or_default();
    let projects = table.get("project").and_then(|list| list.as_array()).cloned().unwrap_or_default();
    projects
        .iter()
        .filter_map(|item| Some((item.get("path")?.as_str()?.to_string(), item.get("target")?.as_str()?.to_string())))
        .collect()
}

fn key(project: &Project) -> String {
    project.path.canonicalize().unwrap_or_else(|_| project.path.clone()).to_string_lossy().into_owned()
}

/// Whether approving `task` lands it: the project is [`turned_on`] and the task has a branch.
pub fn lands(project: &Project, task: &Task) -> bool {
    task.branch.is_some() && turned_on(project).is_some()
}

/// The note for a bot's task prompt in `project`, when it lands on main.
pub fn bot_note(project: &Project) -> Option<&'static str> {
    turned_on(project).map(|_| BOT_NOTE)
}

/// What the screen showed when you approved: where the task lands (None: Approve only marks it
/// done) and its branch's head commit as you reviewed it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub target: Option<String>,
    pub head: Option<String>,
}

/// What the task page records when it reads `task`, to approve against later.
pub fn seen(project: &Project, task: &Task) -> Seen {
    let target = lands(project, task).then(|| turned_on(project)).flatten();
    let head = target
        .as_ref()
        .and(project.repo())
        .zip(task.branch.as_deref())
        .and_then(|(repo, branch)| git::commit_of(&repo, &format!("refs/heads/{branch}")));
    Seen { target, head }
}

/// Approve: the task moves to Done as it stands, as before, unless it [`lands`]. Then it lands
/// ([`land`]) and is Done once merged and pushed; when it can't, it stays in review, held on
/// you with why, a note waits in Needs you, and the error says so. Refused, with nothing
/// changed, when what approving does isn't what `seen` showed.
pub fn approve(project: &Project, task: &Task, seen: &Seen) -> Result<Task, String> {
    let now = lands(project, task).then(|| turned_on(project)).flatten();
    if now != seen.target {
        return Err("What approving does in this project changed since the page was read. Look again, then approve.".into());
    }
    match now {
        None => task::set_status(project, task, TaskStatus::Done),
        Some(target) => land(project, task, &target, seen.head.as_deref()).map_err(|why| hold(project, task, &why)),
    }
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

/// Lands `task` on `target` (the project's recorded branch), merging exactly `head` (the
/// commit you reviewed): checks first, then the merge, the push and the tidy-up (folder and
/// branch removed, Done with the merge commit). See the module notes for each refusal.
pub fn land(project: &Project, task: &Task, target: &str, head: Option<&str>) -> Result<Task, Refused> {
    let task = &task::get(project, &[], &task.key)?;
    if task.merges_on_github {
        return Err(Refused::plain("Its work is on GitHub, in its pull request. Merge it there."));
    }
    if task.status != TaskStatus::Review {
        return Err(Refused::plain(format!("It isn't in review any more (it is {}).", task.status.label())));
    }
    let (repo, base, branch) = task::git_parts(project, task)?;
    if task::merge_target(&base) != target {
        return Err(Refused::plain(format!(
            "It merges into {}, not {target}, where this project lands approved work.",
            task::merge_target(&base)
        )));
    }
    let head = head.ok_or_else(|| Refused::plain("Loomfox didn't record which commit you reviewed. Look again, then approve."))?;
    if !task.started() || git::current_branch(&task.dir).as_deref() != Some(branch.as_str()) {
        return Err(Refused::plain(format!("Its folder doesn't have its branch {branch} checked out.")));
    }
    let now = git::commit_of(&repo, &format!("refs/heads/{branch}"));
    if now.as_deref() != Some(head) || git::commit_of(&task.dir, "HEAD").as_deref() != Some(head) {
        let short = now.as_deref().map(|sha| &sha[..sha.len().min(8)]).unwrap_or("gone");
        return Err(Refused::plain(format!(
            "Its branch changed after you looked (now {short}). Look at the new work, then approve again."
        )));
    }
    let dirty = git::dirty_files(&task.dir)?;
    if !dirty.is_empty() {
        return Err(TaskError::Dirty(dirty).into());
    }
    let ours = git::commit_of(&repo, &format!("refs/heads/{target}"));
    // A push that failed after the merge: main still at that merge, a plain merge of main as it
    // was and this very commit (nothing else in it). Landing again only pushes it.
    let retry = task.merged_commit.clone().filter(|merge| {
        ours.as_deref() == Some(merge.as_str())
            && git::parents_of(&repo, merge).is_some_and(|parents| parents.len() == 2 && parents[1] == head)
            && git::is_plain_merge(&repo, merge)
    });
    let id = task.id.clone().unwrap_or_else(|| task.key.clone());
    // With an origin: main must be exactly origin's main, fetched just now, and checked out in
    // a folder to push from, before anything moves.
    let push_from = match git::origin_url(&repo) {
        None => None,
        Some(_) => {
            let fetched = git::fetch_branch(&repo, target, FETCH_TIMEOUT);
            crate::approval::blocks::note_git(project, &repo, "fetch", &fetched, Some(&id));
            if let Err(said) = fetched {
                let filed = crate::blockers::git_problem(&said).is_some();
                return Err(Refused { words: format!("Git couldn't check {target} on origin: {said}"), filed });
            }
            let theirs_ref = format!("refs/remotes/origin/{target}");
            let theirs = git::commit_of(&repo, &theirs_ref)
                .ok_or_else(|| Refused::plain(format!("Origin has no {target} branch yet. Push {target} once yourself.")))?;
            // What main was before this task's merge: main itself, or on a retry the merge's
            // first parent.
            let before = match &retry {
                Some(merge) => git::parents_of(&repo, merge).and_then(|parents| parents.first().cloned()),
                None => ours.clone(),
            };
            if before.as_deref() != Some(theirs.as_str()) {
                let base_ref = before.clone().unwrap_or_else(|| format!("refs/heads/{target}"));
                let extra = git::commits_between(&repo, &theirs_ref, &base_ref).unwrap_or_default();
                return Err(Refused::plain(if extra.is_empty() {
                    format!("{target} on origin has commits your {target} doesn't. Pull {target}, then approve again.")
                } else {
                    format!(
                        "Your {target} has commits that aren't on origin, and landing would push them too: {}. Push or drop them yourself, then approve again.",
                        extra.join("; ")
                    )
                }));
            }
            let checkout = git::list_worktrees(&repo)?
                .into_iter()
                .find(|tree| tree.branch.as_deref() == Some(target) && tree.path.is_dir())
                .ok_or_else(|| Refused::plain(format!("{target} isn't checked out in a folder, so Loomfox can't push it.")))?;
            Some(checkout.path)
        },
    };
    let commit = match retry {
        Some(merge) => merge,
        None => git::merge_commit_into(&repo, target, head, &task::merge_message(task)).map_err(|error| match error {
            git::MergeError::Conflicts(files) => Refused::from(TaskError::Conflicts(files)),
            git::MergeError::Git(message) => Refused::plain(message),
        })?,
    };
    if let Some(dir) = push_from {
        let pushed = git::push_branch(&dir, target);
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
/// unless git already filed an access request, a note from Loomfox waits in Needs you. Returns
/// the words the screen shows.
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
            project.path.parent().filter(|dir| dir.file_name().is_some_and(|name| name == "projects")).and_then(Path::parent)
    {
        let _ = mail::post(company, &Mailbox::God, NewMail {
            from: GOD.into(),
            from_name: "Loomfox".into(),
            to: GOD.into(),
            // From Loomfox itself (GOD to GOD): Needs you shows it as a note to mark read.
            kind: mail::Kind::Message,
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
