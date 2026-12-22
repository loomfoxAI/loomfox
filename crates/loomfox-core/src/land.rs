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
//! the branch's head commit when the page was read, main's commit then and the tree merging
//! the two makes (the page's diff is main against that tree, read from git's objects). Landing
//! refuses, before anything moves, when any of that changed, when the task left review, when its base isn't the recorded
//! branch, when its folder has uncommitted changes, or (with an origin, fetched just now) when
//! your main isn't exactly origin's (it would push commits nobody approved here). A conflict, or
//! local changes in the main checkout, stop the merge without moving main. A push that fails
//! after the merge leaves main merged here and the task's folder and branch where they were, so
//! the next approval only pushes that same merge. Main only moves from the commit checked to
//! the merge (it is checked again right before), and the push sends that exact merge commit.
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
/// Loomfox's state and `land_on_main = true` in `project.toml` must both say so, and the record
/// must be of this very repository (the same `.git` folder and origin as when you turned it on).
/// None for anything else: a `project.toml` a bot edited on its own, or another repository put
/// in the project's place.
pub fn turned_on(project: &Project) -> Option<String> {
    if !project.land_on_main || project.kind != ProjectKind::Code {
        return None;
    }
    let repo = project.repo()?;
    let now = Record::of(project, &repo, String::new())?;
    read_records().into_iter().find(|kept| kept.same_repo(&now)).map(|kept| kept.target)
}

/// The branch a project's work would land on if turned on now: the repository's default base
/// (`origin/main` lands on `main`), else what its main checkout has.
pub fn default_target(repo: &Path) -> Option<String> {
    git::default_base(repo).map(|base| task::merge_target(&base).to_string()).or_else(|| git::head_branch(repo).ok().flatten())
}

/// Your choice for one project, as Loomfox keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Record {
    path: String,
    target: String,
    /// [`git::repo_identity`] of its repository.
    repo: String,
    /// Its origin's URL when turned on; empty for none.
    origin: String,
}

impl Record {
    fn of(project: &Project, repo: &Path, target: String) -> Option<Self> {
        Some(Self {
            path: key(project),
            target,
            repo: git::repo_identity(repo)?,
            origin: git::origin_url(repo).unwrap_or_default(),
        })
    }

    fn same_repo(&self, other: &Self) -> bool {
        (&self.path, &self.repo, &self.origin) == (&other.path, &other.repo, &other.origin)
    }
}

/// Records (`Some(target)`) or forgets your choice for `project` in Loomfox's state. Only the
/// screens and command a person uses call it ([`crate::project::set_land_on_main`]), and
/// removing the project forgets it.
pub(crate) fn record(project: &Project, target: Option<&str>) -> Result<(), String> {
    let file = git::state_file(STATE_FILE).ok_or("No folder for Loomfox's settings: set HOME.")?;
    let here = key(project);
    let mut kept: Vec<Record> = read_records().into_iter().filter(|kept| kept.path != here).collect();
    if let Some(target) = target {
        let repo = project.repo().ok_or("Only a project with a git repository can land on main.")?;
        kept.push(Record::of(project, &repo, target.to_string()).ok_or_else(|| {
            git::locate(&repo).map_or_else(
                || "Couldn't read the repository's .git folder.".to_string(),
                |(_, common)| git::untrustable(&common).replace("so its hooks stay off", "so it can't land on main"),
            )
        })?);
    }
    let mut text = String::new();
    for kept in &kept {
        let quoted = |value: &str| toml::Value::String(value.to_string());
        text.push_str(&format!(
            "[[project]]\npath = {}\ntarget = {}\nrepo = {}\norigin = {}\n\n",
            quoted(&kept.path),
            quoted(&kept.target),
            quoted(&kept.repo),
            quoted(&kept.origin)
        ));
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    crate::write_atomic(&file, text.as_bytes()).map_err(|error| error.to_string())
}

fn read_records() -> Vec<Record> {
    let Some(text) = git::state_file(STATE_FILE).and_then(|file| std::fs::read_to_string(file).ok()) else {
        return Vec::new();
    };
    let table: toml::Table = text.parse().unwrap_or_default();
    let projects = table.get("project").and_then(|list| list.as_array()).cloned().unwrap_or_default();
    let field = |item: &toml::Value, name: &str| item.get(name).and_then(|value| value.as_str()).map(str::to_string);
    projects
        .iter()
        .filter_map(|item| {
            Some(Record {
                path: field(item, "path")?,
                target: field(item, "target")?,
                repo: field(item, "repo")?,
                origin: field(item, "origin")?,
            })
        })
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
/// done), its branch's head commit as you reviewed it, and the merge you were shown: main's
/// commit and the tree merging the head into it makes (`git merge-tree`). The page's diff is
/// main against that tree, so what you saw is the merge itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub target: Option<String>,
    pub head: Option<String>,
    /// `refs/heads/{target}`'s commit when read.
    pub main: Option<String>,
    /// What the merge is of, with `head`: `main`, or when main already is this task's merge
    /// from an earlier approval whose push failed, that merge's first parent (main before it).
    pub from: Option<String>,
    /// The tree merging `head` into `from` makes; None when they conflict.
    pub tree: Option<String>,
}

/// What `task`'s merge into main is of, with `head`: `main` itself, or when main is already
/// that merge (a push failed after it: [`Task::merged_commit`], a plain merge whose second
/// parent is `head`), its first parent, so the merge shown and checked is that one, not nothing.
fn merge_from(repo: &Path, task: &Task, main: &str, head: &str) -> String {
    let retry = task.merged_commit.as_deref() == Some(main)
        && git::is_plain_merge(repo, main)
        && git::parents_of(repo, main).is_some_and(|parents| parents.len() == 2 && parents[1] == head);
    match retry {
        true => git::parents_of(repo, main).and_then(|parents| parents.first().cloned()).unwrap_or_else(|| main.to_string()),
        false => main.to_string(),
    }
}

/// What the task page records when it reads `task`, to approve against later.
pub fn seen(project: &Project, task: &Task) -> Seen {
    let target = lands(project, task).then(|| turned_on(project)).flatten();
    let repo = target.as_ref().and(project.repo());
    let head = repo
        .as_ref()
        .zip(task.branch.as_deref())
        .and_then(|(repo, branch)| git::commit_of(repo, &format!("refs/heads/{branch}")));
    let main = repo.as_ref().zip(target.as_ref()).and_then(|(repo, target)| git::commit_of(repo, &format!("refs/heads/{target}")));
    let from = repo.as_ref().zip(main.as_ref()).zip(head.as_ref()).map(|((repo, main), head)| merge_from(repo, task, main, head));
    let tree = repo
        .as_ref()
        .zip(from.as_ref())
        .zip(head.as_ref())
        .and_then(|((repo, from), head)| git::merge_tree(repo, from, head).ok()?.ok());
    Seen { target, head, main, from, tree }
}

/// [`seen`] around `read` (the page reading the diff it shows): read before and after, and if
/// the branch, main or their merge moved meanwhile, or the diff couldn't be read, no head is
/// kept, so Approve can't land work the page may not have shown.
pub fn seen_around<T, E>(project: &Project, task: &Task, read: impl FnOnce() -> Result<T, E>) -> (Seen, Result<T, E>) {
    let mut first = seen(project, task);
    let read = read();
    let again = seen(project, task);
    if read.is_err() || again != first {
        first.head = None;
    }
    (first, read)
}

/// What the task page shows of `task`, and the [`Seen`] Approve is bound to. Where Approve
/// lands, the diff shown is the merge itself: main's commit against the tree merging the
/// branch's head into it, from git's objects alone ([`git::diff_trees`]: never the index or the
/// working files, no attributes, every path diffed on its own), so what you see is exactly what
/// lands. After a push that failed, main is already that merge: the diff is then of main before
/// it ([`merge_from`]), the very merge the push sends. No head is kept when:
/// - the branch, main or their merge moved while it was read;
/// - that diff couldn't be read in full (a submodule pointer, a binary or empty entry), or
///   it is empty (the merge would add nothing, yet approving would push a commit);
/// - the folder is gone, not at the branch's tip, or has uncommitted changes. Then the page
///   shows the folder as it is (its uncommitted work included), and none of it can land.
///
/// When the two conflict there is no merge to show: the page shows the folder, and landing
/// refuses with the conflicting files (it needs the merge's tree). Elsewhere (Approve only
/// marks it done) the page shows the folder's changes. None for the diff when there was none.
pub fn seen_with_diff(project: &Project, task: &Task) -> (Seen, Option<Vec<git::FileDiff>>) {
    // The folder's changes, committed or not, against its base.
    let folder = || {
        if task.started() && project.repo().is_some() { task::diff(project, task).ok() } else { None }
    };
    let mut first = seen(project, task);
    let (Some(repo), Some(head), Some(from)) = (project.repo(), first.head.clone(), first.from.clone()) else {
        first.head = None;
        return (first, folder());
    };
    let Some(tree) = first.tree.clone() else { return (first, folder()) };
    // A merge that changes nothing would still push its commit: nothing to approve there.
    // A mode the page can't name (another mode, a link that isn't text) leaves it incomplete;
    // the ones it can are named beside each file ([`crate::review::ModeChange`]).
    let shown = git::diff_trees(&repo, &from, &tree).ok().filter(|shown| {
        shown.complete && !shown.files.is_empty() && shown.files.iter().all(|file| !crate::review::read_file(file).hidden)
    });
    // Clean and at the commit shown, before and after: what it holds is what lands.
    let clean = || task.started() && git::head(&task.dir).as_deref() == Some(head.as_str()) && git::dirty_files(&task.dir).is_ok_and(|dirty| dirty.is_empty());
    let was_clean = clean();
    let again = seen(project, task);
    let steady = again == first;
    match shown {
        Some(shown) if was_clean && clean() && steady => (first, Some(shown.files)),
        _ => {
            first.head = None;
            (first, folder())
        },
    }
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
        Some(target) => land(project, task, &target, seen).map_err(|why| hold(project, task, &why)),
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

/// Pure decision gate for landing an approved task on main: every precondition must hold before
/// git moves the target branch or pushes to origin.
#[derive(Clone, Copy, Debug)]
struct LandGate {
    project_land_on_main: bool,
    is_code_project: bool,
    user_record_matches_repo: bool,
    merges_on_github: bool,
    status: TaskStatus,
    target_matches: bool,
    reviewed_head_matches_branch: bool,
    reviewed_head_matches_worktree: bool,
    worktree_dirty: bool,
    has_origin: bool,
    local_main_equals_origin: bool,
}

fn land_gate_allows(gate: &LandGate) -> bool {
    gate.project_land_on_main
        && gate.is_code_project
        && gate.user_record_matches_repo
        && !gate.merges_on_github
        && gate.status == TaskStatus::Review
        && gate.target_matches
        && gate.reviewed_head_matches_branch
        && gate.reviewed_head_matches_worktree
        && !gate.worktree_dirty
        && (!gate.has_origin || gate.local_main_equals_origin)
}

/// Lands `task` on `target` (the project's recorded branch), merging exactly `head` (the
/// commit you reviewed, `seen`'s head) only as the merge `seen` recorded: checks first, then the merge, the push and the tidy-up (folder and
/// branch removed, Done with the merge commit). See the module notes for each refusal.
pub fn land(project: &Project, task: &Task, target: &str, seen: &Seen) -> Result<Task, Refused> {
    let head = seen.head.as_deref();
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
    let id = task.id.clone().unwrap_or_else(|| task.key.clone());
    let main_ref = format!("refs/heads/{target}");
    // With an origin: origin's main, fetched just now, before your main is read.
    let theirs = match git::origin_url(&repo) {
        None => None,
        Some(_) => {
            let fetched = git::fetch_branch(&repo, target, FETCH_TIMEOUT);
            crate::approval::blocks::note_git(project, &repo, "fetch", &fetched, Some(&id));
            if let Err(said) = fetched {
                let filed = crate::blockers::git_problem(&said).is_some();
                return Err(Refused { words: format!("Git couldn't check {target} on origin: {said}"), filed });
            }
            Some(
                git::commit_of(&repo, &format!("refs/remotes/origin/{target}"))
                    .ok_or_else(|| Refused::plain(format!("Origin has no {target} branch yet. Push {target} once yourself.")))?,
            )
        },
    };
    let ours = git::commit_of(&repo, &main_ref).ok_or_else(|| Refused::plain(format!("This repository has no {target} branch.")))?;
    // What you saw was this merge: main at the commit read then, and the tree merging the head
    // into it. Both must still be exactly that (one conflicting now is refused as such).
    // What main was before this task's merge: main itself, or after a push that failed (main
    // still at that merge, a plain merge of main as it was and this very commit, nothing else
    // in it) the merge's first parent; landing again then only pushes it.
    let before = merge_from(&repo, task, &ours, head);
    let retry = (before != ours).then(|| ours.clone());
    let merged = match git::merge_tree(&repo, &before, head)? {
        Ok(tree) => tree,
        Err(files) => return Err(TaskError::Conflicts(files).into()),
    };
    if seen.main.as_deref() != Some(ours.as_str()) || seen.from.as_deref() != Some(before.as_str()) || seen.tree.as_deref() != Some(merged.as_str()) {
        return Err(Refused::plain(format!(
            "{target} or what merging the branch into it makes changed after you looked, so the changes you saw aren't what would land. Look again, then approve."
        )));
    }
    // Your main must be exactly origin's: anything only here would ride along with the push.
    if let Some(theirs) = &theirs
        && before != *theirs
    {
        let extra = git::commits_between(&repo, &format!("refs/remotes/origin/{target}"), &before).unwrap_or_default();
        return Err(Refused::plain(if extra.is_empty() {
            format!("{target} on origin has commits your {target} doesn't. Pull {target}, then approve again.")
        } else {
            format!(
                "Your {target} has commits that aren't on origin, and landing would push them too: {}. Push or drop them yourself, then approve again.",
                extra.join("; ")
            )
        }));
    }
    let gate = LandGate {
        project_land_on_main: project.land_on_main,
        is_code_project: project.kind == ProjectKind::Code,
        user_record_matches_repo: turned_on(project).as_deref() == Some(target),
        merges_on_github: task.merges_on_github,
        status: task.status,
        target_matches: task::merge_target(&base) == target,
        reviewed_head_matches_branch: now.as_deref() == Some(head),
        reviewed_head_matches_worktree: git::commit_of(&task.dir, "HEAD").as_deref() == Some(head),
        worktree_dirty: !dirty.is_empty(),
        has_origin: theirs.is_some(),
        local_main_equals_origin: theirs.as_deref().is_none_or(|remote| before == remote),
    };
    if !land_gate_allows(&gate) {
        return Err(Refused::plain("The landing preconditions no longer hold. Look again, then approve."));
    }
    let commit = match retry {
        Some(merge) => merge,
        // Main only moves from the commit checked above to the merge, else nothing moves.
        // The merge commit holds exactly the tree checked above: the merge isn't redone.
        None => git::commit_tree_into(&repo, target, &before, head, &merged, &task::merge_message(task)).map_err(|error| match error {
            git::MergeError::Conflicts(files) => Refused::from(TaskError::Conflicts(files)),
            git::MergeError::Moved(message) | git::MergeError::Git(message) => Refused::plain(message),
        })?,
    };
    if git::tree_of(&repo, &commit).ok().as_deref() != Some(merged.as_str()) {
        return Err(Refused::plain(format!("The merge on {target} doesn't hold the changes you saw, so nothing was pushed.")));
    }
    if let Some(theirs) = theirs {
        // Exactly origin's main and the commit you saw go out, as that one merge commit.
        if git::parents_of(&repo, &commit) != Some(vec![theirs.clone(), head.to_string()]) {
            return Err(Refused::plain(format!("The merge on {target} isn't of origin's {target} and the commit you saw, so nothing was pushed.")));
        }
        // Only while origin's main is still the commit checked, whatever this repository's
        // copy of origin says (anyone writing `.git` can change that).
        let pushed = git::push_commit(&repo, &commit, target, Some(&theirs));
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

/// After a failed landing: a task still in review is held on you with why (its status never
/// changes here: one a bot took back, or one already done, stays as it is), and unless git
/// already filed an access request, a note from Loomfox waits in Needs you. Returns the words
/// the screen shows.
fn hold(project: &Project, task: &Task, why: &Refused) -> String {
    let id = task.id.clone().unwrap_or_else(|| task.key.clone());
    let mut words = format!("{id} didn't land on main. {} Merge it or open a pull request from Code mode.", why.words.trim_end());
    let reason = format!("{HELD} {}", why.words.trim_end());
    if let Ok(current) = task::get(project, &[], &task.key)
        && current.status == TaskStatus::Review
        && let Err(error) = task::set_blocked(project, &current, Some(Blocked { by: "you".into(), reason }))
    {
        words = format!("{words} It couldn't be marked as waiting on you: {error}");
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
            about: None,
        });
    }
    words
}

#[cfg(test)]
mod tests;

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    fn land_gate_requires_user_record_reviewed_head_and_matching_origin_main() {
        let status_ix: usize = kani::any();
        kani::assume(status_ix < TaskStatus::ALL.len());
        let gate = LandGate {
            project_land_on_main: kani::any(),
            is_code_project: kani::any(),
            user_record_matches_repo: kani::any(),
            merges_on_github: kani::any(),
            status: TaskStatus::ALL[status_ix],
            target_matches: kani::any(),
            reviewed_head_matches_branch: kani::any(),
            reviewed_head_matches_worktree: kani::any(),
            worktree_dirty: kani::any(),
            has_origin: kani::any(),
            local_main_equals_origin: kani::any(),
        };
        let allowed = land_gate_allows(&gate);
        if allowed {
            assert!(gate.project_land_on_main);
            assert!(gate.is_code_project);
            assert!(gate.user_record_matches_repo);
            assert!(!gate.merges_on_github);
            assert_eq!(gate.status, TaskStatus::Review);
            assert!(gate.target_matches);
            assert!(gate.reviewed_head_matches_branch);
            assert!(gate.reviewed_head_matches_worktree);
            assert!(!gate.worktree_dirty);
            assert!(!gate.has_origin || gate.local_main_equals_origin);
        } else {
            let all_ok = gate.project_land_on_main
                && gate.is_code_project
                && gate.user_record_matches_repo
                && !gate.merges_on_github
                && gate.status == TaskStatus::Review
                && gate.target_matches
                && gate.reviewed_head_matches_branch
                && gate.reviewed_head_matches_worktree
                && !gate.worktree_dirty
                && (!gate.has_origin || gate.local_main_equals_origin);
            assert!(!all_ok);
        }
    }
}
