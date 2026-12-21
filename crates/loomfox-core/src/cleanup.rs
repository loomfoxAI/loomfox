//! Storage and automatic cleanup: what Loomfox keeps on disk, and clearing worktrees nobody
//! needs any more.
//!
//! Clearing removes only a worktree folder. The task, its branch and its history stay, and
//! starting the task again checks the branch out afresh. Every rule ships off; a worktree is
//! cleared only when the user turned its rule on (or pressed Clear), and every protection is
//! checked again just before anything is removed. Missing evidence means keep.
//!
//! The rules, the "always kept" holds and the re-check before removal follow Orca's workspace
//! cleanup (see THIRD_PARTY_NOTICES.md).

use crate::platform::RealPath;
use std::path::{Path, PathBuf};

use crate::project::ProjectKind;
use crate::task::TaskStatus;
use crate::{Loomfox, git, time};

/// The rules file, in the Loomfox folder.
pub const RULES_FILE: &str = "cleanup.toml";
/// One line per cleared or kept worktree, in the Loomfox folder.
pub const LOG_FILE: &str = "cleanup.jsonl";
/// An own worktree counts as unchanged only once it is this old.
pub const OWN_MIN_AGE_SECS: u64 = 86_400;
/// Ignored folders that are rebuilt rather than kept: deleted with the worktree, never moved to
/// the Trash.
const REBUILT: [&str; 12] =
    ["node_modules", "target", "build", "dist", ".next", ".nuxt", ".venv", "venv", "__pycache__", ".cache", ".turbo", ".gradle"];

/// What the user switched on. Everything ships off except moving ignored files to the Trash,
/// which only matters once a rule is on.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Rules {
    pub merged: bool,
    pub cancelled: bool,
    pub inactive: bool,
    pub inactive_days: u32,
    /// What happens to a worktree the inactive rule matches.
    pub inactive_then: InactiveThen,
    pub own_unchanged: bool,
    pub trash_ignored: bool,
    pub delete_history: bool,
    /// The one-time offer to turn on the merged rule was dismissed.
    pub offer_dismissed: bool,
    /// Remove the records of runs that ended over [`RUN_LOG_DAYS`] ago.
    pub trim_runs: bool,
    /// Remove delivered mail older than [`MAIL_DAYS`].
    pub trim_mail: bool,
    /// Clear workflow runs that ended, with their tasks' worktrees, once the tasks are done or
    /// cancelled.
    pub workflow_runs: bool,
}

/// What the inactive rule does with a worktree it matches (Storage's "Then:").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InactiveThen {
    /// Cleared like any other match: the folder goes; the task and its branch stay.
    #[default]
    Archive,
    /// Only listed under its matches: cleanup never clears it, Clear on the match does.
    List,
}

impl InactiveThen {
    pub const ALL: [InactiveThen; 2] = [InactiveThen::Archive, InactiveThen::List];

    pub fn label(self) -> &'static str {
        match self {
            InactiveThen::Archive => "Archive",
            InactiveThen::List => "Only list it",
        }
    }
}

/// How long an ended run's record is kept when trimming is on.
pub const RUN_LOG_DAYS: u64 = 90;
/// How long delivered mail is kept when trimming is on.
pub const MAIL_DAYS: u64 = 30;

/// What [`trim_records`] removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Trimmed {
    pub runs: usize,
    pub mail: usize,
}

/// A finished workflow run Storage's "Clear finished workflow runs" looks at.
#[derive(Clone, Debug)]
pub struct WorkflowRun {
    pub run: crate::workflow_run::Run,
    /// Its task's worktree, when it still has one in a code project.
    pub worktree: Option<PathBuf>,
    /// Its task's project folder, for the worktree.
    pub project: Option<PathBuf>,
    pub bytes: u64,
    /// Why it stays although it ended; None: it can be cleared.
    pub keep: Option<String>,
}

/// Every workflow run that ended (done, stopped or failed) whose task is done or cancelled, with
/// what would keep its worktree.
pub fn workflow_runs(loomfox: &Loomfox, live: Live) -> Vec<WorkflowRun> {
    let mut found = Vec::new();
    for company in loomfox.globes().iter().flat_map(|globe| globe.companies()) {
        let projects = company.projects();
        let conflicts = crate::dispatch::conflicts(&company);
        for (run, folder) in crate::workflow_run::finished(&company) {
            let project = run.project.as_ref().and_then(|id| projects.iter().find(|project| project.id == *id));
            let code = project.filter(|project| project.kind == ProjectKind::Code && !project.removed);
            // Only a code task's worktree is cleared; a folder project's files stay where they are.
            let (worktree, keep) = match (folder, code.and_then(|project| project.repo().map(|repo| (project, repo)))) {
                (Some(folder), Some((project, repo))) => {
                    let task = run.task.as_deref().and_then(|key| crate::orchestrate::find_task(project, &[], key).ok());
                    let base = task.as_ref().and_then(|task| task.base.clone()).or_else(|| git::current_branch(&repo)).unwrap_or_else(|| "HEAD".into());
                    let merging = task.as_ref().is_some_and(|task| unresolved_merge(&conflicts, &project.id, task));
                    let keep = holds(&project.path, &folder, &repo, live)
                        .or_else(|| merging.then(|| "a run in it has an unresolved memory merge".into()))
                        .or_else(|| {
                            let done = task.as_ref().is_some_and(|task| task.status == TaskStatus::Done && task.merged_commit.is_none());
                            (done && head_in(&folder, &repo, &base) != Some(true)).then(|| format!("its branch isn't in {base} yet"))
                        });
                    (Some(folder), keep)
                },
                _ => (None, None),
            };
            let bytes = worktree.as_deref().map(dir_size).unwrap_or(0) + std::fs::metadata(&run.file).map(|meta| meta.len()).unwrap_or(0);
            found.push(WorkflowRun { project: code.map(|project| project.path.clone()), run, worktree, bytes, keep });
        }
    }
    found
}

/// Clears the finished workflow runs nothing keeps: the worktree (ignored files to the Trash
/// first, if that is on; never forced), then the run's record. Logged in `root`.
pub fn clear_workflow_runs(loomfox: &Loomfox, rules: &Rules, live: Live, places: &Places) -> Vec<Outcome> {
    let mut outcomes = Vec::new();
    for found in workflow_runs(loomfox, live) {
        let mut outcome = Outcome {
            at: time::now(),
            path: found.worktree.as_deref().unwrap_or(&found.run.file).to_string_lossy().into_owned(),
            project: found.run.workflow.clone(),
            task: found.run.task.clone(),
            rule: None,
            outcome: "cleared".into(),
            reason: "workflow_run".into(),
            bytes: found.bytes,
            trashed: Vec::new(),
            history: false,
        };
        if let Some(reason) = found.keep {
            outcome.outcome = "kept".into();
            outcome.reason = reason;
            outcomes.push(outcome);
            continue;
        }
        if let (Some(worktree), Some(repo)) = (&found.worktree, found.project.as_deref().and_then(|project| crate::Project::open(project).repo())) {
            let canonical = worktree.real_path().ok();
            if rules.trash_ignored {
                match trash_ignored(worktree, places.trash.as_deref()) {
                    Ok(names) => outcome.trashed = names,
                    Err(error) => {
                        outcome.outcome = "kept".into();
                        outcome.reason = error;
                        outcomes.push(outcome);
                        continue;
                    },
                }
            }
            if let Err(error) = git::remove_worktree(&repo, worktree, false) {
                outcome.outcome = "failed".into();
                outcome.reason = error.lines().next().unwrap_or_default().to_string();
                outcomes.push(outcome);
                continue;
            }
            if rules.delete_history
                && let (Some(home), Some(canonical)) = (places.home.as_deref(), canonical.as_deref())
            {
                outcome.history = delete_claude_history(home, canonical).unwrap_or(false);
            }
        }
        if let Err(error) = crate::workflow_run::remove(&found.run) {
            outcome.outcome = "failed".into();
            outcome.reason = error;
        }
        outcomes.push(outcome);
    }
    log(loomfox.root(), &outcomes);
    outcomes
}

/// Trims run records and delivered mail in every company, as far as the switches allow.
pub fn trim_records(loomfox: &Loomfox, rules: &Rules) -> Trimmed {
    let mut trimmed = Trimmed::default();
    if !rules.trim_runs && !rules.trim_mail {
        return trimmed;
    }
    for company in loomfox.globes().iter().flat_map(|globe| globe.companies()) {
        if rules.trim_runs {
            trimmed.runs += crate::dispatch::trim_ended(&company, RUN_LOG_DAYS);
        }
        if rules.trim_mail {
            trimmed.mail += crate::mail::trim_delivered(&company.path, MAIL_DAYS);
        }
    }
    trimmed
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            merged: false,
            cancelled: false,
            inactive: false,
            inactive_days: 30,
            inactive_then: InactiveThen::Archive,
            own_unchanged: false,
            trash_ignored: true,
            delete_history: false,
            offer_dismissed: false,
            trim_runs: false,
            trim_mail: false,
            workflow_runs: false,
        }
    }
}

impl Rules {
    pub fn on(&self, rule: Rule) -> bool {
        match rule {
            Rule::Merged => self.merged,
            Rule::Cancelled => self.cancelled,
            Rule::Inactive => self.inactive,
            Rule::OwnUnchanged => self.own_unchanged,
        }
    }

    pub fn any_on(&self) -> bool {
        Rule::ALL.iter().any(|rule| self.on(*rule))
    }

    /// A worktree rule or record trimming is on: the hourly check has something to do.
    pub fn anything_on(&self) -> bool {
        self.any_on() || self.trim_runs || self.trim_mail || self.workflow_runs
    }
}

/// The rules in `root`, defaults when there is no file (or it can't be read).
pub fn rules(root: &Path) -> Rules {
    crate::read_regular(&root.join(RULES_FILE)).and_then(|text| toml::from_str(&text).ok()).unwrap_or_default()
}

pub fn save_rules(root: &Path, rules: &Rules) -> Result<(), String> {
    let text = toml::to_string(rules).map_err(|error| error.to_string())?;
    crate::write_atomic(&root.join(RULES_FILE), text.as_bytes()).map_err(|error| error.to_string())
}

/// How a project follows the rules: the Loomfox-wide ones, none, or its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectMode {
    #[default]
    Default,
    Off,
    Custom,
}

/// A project's cleanup setting, in `cleanup.toml` in the project's folder. The rule switches and
/// days only count with Custom; the Trash and history switches always come from the Loomfox-wide
/// rules.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProjectRules {
    pub mode: ProjectMode,
    pub merged: bool,
    pub cancelled: bool,
    pub inactive: bool,
    pub inactive_days: u32,
    pub own_unchanged: bool,
}

impl Default for ProjectRules {
    fn default() -> Self {
        let rules = Rules::default();
        ProjectRules {
            mode: ProjectMode::Default,
            merged: rules.merged,
            cancelled: rules.cancelled,
            inactive: rules.inactive,
            inactive_days: rules.inactive_days,
            own_unchanged: rules.own_unchanged,
        }
    }
}

impl ProjectRules {
    /// The rules this project's worktrees are cleared by; None when cleanup is off for it.
    pub fn effective(&self, global: &Rules) -> Option<Rules> {
        match self.mode {
            ProjectMode::Default => Some(global.clone()),
            ProjectMode::Off => None,
            ProjectMode::Custom => Some(Rules {
                merged: self.merged,
                cancelled: self.cancelled,
                inactive: self.inactive,
                inactive_days: self.inactive_days,
                own_unchanged: self.own_unchanged,
                ..global.clone()
            }),
        }
    }

    /// Custom starting from the Loomfox-wide rules.
    pub fn custom_from(global: &Rules) -> ProjectRules {
        ProjectRules {
            mode: ProjectMode::Custom,
            merged: global.merged,
            cancelled: global.cancelled,
            inactive: global.inactive,
            inactive_days: global.inactive_days,
            own_unchanged: global.own_unchanged,
        }
    }

    pub fn on(&self, rule: Rule) -> bool {
        match rule {
            Rule::Merged => self.merged,
            Rule::Cancelled => self.cancelled,
            Rule::Inactive => self.inactive,
            Rule::OwnUnchanged => self.own_unchanged,
        }
    }

    pub fn set(&mut self, rule: Rule, on: bool) {
        match rule {
            Rule::Merged => self.merged = on,
            Rule::Cancelled => self.cancelled = on,
            Rule::Inactive => self.inactive = on,
            Rule::OwnUnchanged => self.own_unchanged = on,
        }
    }
}

pub fn project_rules(project: &Path) -> ProjectRules {
    crate::read_regular(&project.join(RULES_FILE)).and_then(|text| toml::from_str(&text).ok()).unwrap_or_default()
}

pub fn save_project_rules(project: &Path, rules: &ProjectRules) -> Result<(), String> {
    let text = toml::to_string(rules).map_err(|error| error.to_string())?;
    crate::write_atomic(&project.join(RULES_FILE), text.as_bytes()).map_err(|error| error.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    Merged,
    Cancelled,
    Inactive,
    OwnUnchanged,
}

impl Rule {
    pub const ALL: [Rule; 4] = [Rule::Merged, Rule::Cancelled, Rule::Inactive, Rule::OwnUnchanged];

    pub fn as_str(self) -> &'static str {
        match self {
            Rule::Merged => "merged",
            Rule::Cancelled => "cancelled",
            Rule::Inactive => "inactive",
            Rule::OwnUnchanged => "own_unchanged",
        }
    }

    pub fn parse(text: &str) -> Option<Rule> {
        Rule::ALL.into_iter().find(|rule| rule.as_str() == text)
    }
}

/// Whose worktree it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A task's folder, `work/{n}-{slug}`.
    Task,
    /// One you made from +, `worktrees/{branch}`.
    Own,
}

/// A worktree cleanup looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub company: PathBuf,
    pub project: PathBuf,
    pub project_name: String,
    pub path: PathBuf,
    pub kind: Kind,
    pub branch: Option<String>,
    /// The task's short id (or key), for a task worktree.
    pub task: Option<String>,
    pub title: String,
    /// The rule it fits, if any.
    pub rule: Option<Rule>,
    /// Why it is kept although it fits a rule; None: it can be cleared.
    pub keep: Option<String>,
    pub bytes: u64,
    /// Its rule is switched on for its project (by the Loomfox-wide rules or the project's own).
    pub on: bool,
    /// Its project has its own rules, so the Loomfox-wide switches don't govern it.
    pub custom: bool,
}

impl Candidate {
    /// Fits `rule` as the Loomfox-wide rules see it, and nothing keeps it: what turning that
    /// rule on would clear.
    pub fn clears_by(&self, rule: Rule) -> bool {
        self.rule == Some(rule) && self.keep.is_none() && !self.custom
    }
}

/// What may be running: the folders live sessions work in. None when that couldn't be checked,
/// which keeps every worktree.
pub type Live<'a> = Option<&'a [PathBuf]>;

/// Every task and own worktree in `loomfox`, each with the rule it fits and what keeps it.
pub fn scan(loomfox: &Loomfox, rules: &Rules, live: Live) -> Vec<Candidate> {
    let mut found = Vec::new();
    for globe in loomfox.globes() {
        for company in globe.companies() {
            let foxes: Vec<String> = company.foxes().into_iter().map(|fox| fox.id).collect();
            let approvals = crate::approval::list(&company.path);
            let conflicts = crate::dispatch::conflicts(&company);
            for project in company.projects() {
                if project.kind != ProjectKind::Code || project.removed {
                    continue;
                }
                let Some(repo) = project.repo() else { continue };
                let setting = project_rules(&project.path);
                let custom = setting.mode == ProjectMode::Custom;
                // Off still evaluates (by the Loomfox-wide days) so Storage can say why it stays.
                let (rules, off) = match setting.effective(rules) {
                    Some(effective) => (effective, false),
                    None => (rules.clone(), true),
                };
                let rules = &rules;
                let first = found.len();
                let tasks = crate::task::list(&project, &foxes, &|id: &str| id.to_string());
                for task in tasks.iter().filter(|task| task.started() && !task.legacy) {
                    let mut candidate = Candidate {
                        company: company.path.clone(),
                        project: project.path.clone(),
                        project_name: project.name.clone(),
                        path: task.dir.clone(),
                        kind: Kind::Task,
                        branch: task.branch.clone(),
                        task: Some(task.id.clone().unwrap_or_else(|| task.key.clone())),
                        title: task.title.clone(),
                        rule: None,
                        keep: None,
                        bytes: 0,
                        on: false,
                        custom,
                    };
                    let merging = unresolved_merge(&conflicts, &project.id, task);
                    evaluate_task(&mut candidate, task, &repo, &approvals, rules, live, merging);
                    found.push(candidate);
                }
                for (name, path) in crate::subdirs(&project.path.join("worktrees")) {
                    // A worker's own checkout (`worktrees/{fox}` or `{fox}-…`) isn't yours.
                    if foxes.iter().any(|fox| name == *fox || name.starts_with(&format!("{fox}-"))) {
                        continue;
                    }
                    let mut candidate = Candidate {
                        company: company.path.clone(),
                        project: project.path.clone(),
                        project_name: project.name.clone(),
                        path: path.clone(),
                        kind: Kind::Own,
                        branch: git::current_branch(&path),
                        task: None,
                        title: name.clone(),
                        rule: None,
                        keep: None,
                        bytes: 0,
                        on: false,
                        custom,
                    };
                    evaluate_own(&mut candidate, &repo, rules, live);
                    found.push(candidate);
                }
                for candidate in &mut found[first..] {
                    candidate.on = !off && candidate.rule.is_some_and(|rule| rules.on(rule));
                    if off && candidate.rule.is_some() && candidate.keep.is_none() {
                        candidate.keep = Some("cleanup is off for this project".into());
                    }
                }
            }
        }
    }
    for candidate in &mut found {
        candidate.bytes = dir_size(&candidate.path);
    }
    found
}

fn evaluate_task(
    candidate: &mut Candidate,
    task: &crate::task::Task,
    repo: &Path,
    approvals: &[crate::approval::Approval],
    rules: &Rules,
    live: Live,
    merging: bool,
) {
    let base = task.base.clone().or_else(|| git::current_branch(repo)).unwrap_or_else(|| "HEAD".into());
    let in_base = || task.merged_commit.is_some() || head_in(&candidate.path, repo, &base) == Some(true);
    candidate.rule = match task.status {
        TaskStatus::Done if in_base() => Some(Rule::Merged),
        TaskStatus::Discarded => Some(Rule::Cancelled),
        TaskStatus::Done | TaskStatus::Todo if idle_days(&candidate.path, Some(&task.updated)) >= rules.inactive_days as u64 => {
            Some(Rule::Inactive)
        },
        _ => None,
    };
    if candidate.rule.is_none() {
        return;
    }
    let names = [task.id.as_deref(), Some(task.key.as_str())];
    candidate.keep = holds(&candidate.project, &candidate.path, repo, live)
        .or_else(|| match task.status {
            TaskStatus::Doing => Some("the task is in progress".into()),
            TaskStatus::Review => Some("the task is in review".into()),
            _ => None,
        })
        .or_else(|| task.blocked.as_ref().map(|_| "the task is blocked".into()))
        .or_else(|| merging.then(|| "a run in it has an unresolved memory merge".into()))
        .or_else(|| {
            approvals
                .iter()
                .any(|approval| {
                    approval.status == crate::approval::Status::Pending
                        && approval.task.as_deref().is_some_and(|key| names.contains(&Some(key)))
                })
                .then(|| "the task waits on an approval".into())
        })
        // A cancelled task's branch stays, so its commits are kept either way; any other rule
        // needs the work to be in the base branch already.
        .or_else(|| {
            (candidate.rule != Some(Rule::Cancelled) && head_in(&candidate.path, repo, &base) != Some(true))
                .then(|| format!("its branch isn't in {base} yet"))
        });
}

/// A run of `task` in the project `project_id` left a memory merge nobody has settled yet.
fn unresolved_merge(conflicts: &[crate::dispatch::Run], project_id: &str, task: &crate::task::Task) -> bool {
    conflicts.iter().any(|run| {
        run.project == project_id && run.task.as_deref().is_some_and(|key| key == task.key || task.id.as_deref() == Some(key))
    })
}

fn evaluate_own(candidate: &mut Candidate, repo: &Path, rules: &Rules, live: Live) {
    let base = git::current_branch(repo).unwrap_or_else(|| "HEAD".into());
    let in_base = head_in(&candidate.path, repo, &base) == Some(true);
    let idle = idle_days(&candidate.path, None);
    candidate.rule = if in_base && idle * 86_400 >= OWN_MIN_AGE_SECS {
        Some(Rule::OwnUnchanged)
    } else if idle >= rules.inactive_days as u64 {
        Some(Rule::Inactive)
    } else {
        None
    };
    if candidate.rule.is_none() {
        return;
    }
    candidate.keep = holds(&candidate.project, &candidate.path, repo, live)
        .or_else(|| (!in_base).then(|| format!("its branch isn't in {base} yet")));
}

/// Whether the commit checked out in `dir` is in `base` of `repo`.
fn head_in(dir: &Path, repo: &Path, base: &str) -> Option<bool> {
    let head = git::head_short(dir)?;
    git::is_ancestor(repo, &head, base)
}

/// Whole days since anything happened in `dir`: its last commit, its index or the folder
/// itself, or `updated` (the task's last change).
fn idle_days(dir: &Path, updated: Option<&str>) -> u64 {
    let modified = |path: &Path| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|age| age.as_secs())
    };
    let index = git::gitdir_file(&dir.join(".git")).and_then(|gitdir| modified(&gitdir.join("index")));
    let last = [git::head_time(dir), modified(dir), index, updated.and_then(time::parse_rfc3339)].into_iter().flatten().max();
    match last {
        Some(last) => time::now_secs().saturating_sub(last) / 86_400,
        // Nothing to go on: treat it as active.
        None => 0,
    }
}

/// The holds every worktree gets: where it is, whether anyone works in it, whether it is
/// pinned, and whether it has anything not committed or not pushed.
fn holds(project: &Path, dir: &Path, repo: &Path, live: Live) -> Option<String> {
    if let Err(reason) = inside_project(project, dir, repo) {
        return Some(reason);
    }
    let canonical = dir.real_path().ok()?;
    match live {
        None => return Some("couldn't check for running bots".into()),
        Some(live) if live.iter().any(|path| path.real_path().is_ok_and(|path| path.starts_with(&canonical))) => {
            return Some("a bot is running in it".into());
        },
        _ => {},
    }
    if git::worktree_locked(dir) {
        return Some("it is pinned".into());
    }
    match git::dirty_files(dir) {
        Ok(files) if files.is_empty() => {},
        Ok(_) => return Some("it has uncommitted changes".into()),
        Err(_) => return Some("couldn't read its changes".into()),
    }
    match git::status(dir) {
        Ok(status) if status.upstream.is_some() && status.ahead > 0 => Some("it has unpushed commits".into()),
        Ok(_) => None,
        Err(_) => Some("couldn't read its branch".into()),
    }
}

/// `dir` is a linked worktree inside `project`'s `work/` or `worktrees/` folder, reached without
/// a symlink: never the main checkout, and never somewhere a link points.
fn inside_project(project: &Path, dir: &Path, repo: &Path) -> Result<(), String> {
    let outside = || "it isn't in the project's folders".to_string();
    if std::fs::symlink_metadata(dir).map(|meta| meta.file_type().is_symlink()).unwrap_or(true) {
        return Err(outside());
    }
    let canonical = dir.real_path().map_err(|_| outside())?;
    if repo.real_path().is_ok_and(|repo| repo == canonical) {
        return Err("it is the project's main checkout".into());
    }
    let roots: Vec<PathBuf> =
        ["work", "worktrees"].iter().filter_map(|folder| project.join(folder).real_path().ok()).collect();
    let parent = canonical.parent().ok_or_else(outside)?;
    if !roots.iter().any(|root| root == parent) {
        return Err(outside());
    }
    // The folder git knows must be this one: `.git` is a file naming a worktree of `repo`.
    if !std::fs::symlink_metadata(dir.join(".git")).is_ok_and(|meta| meta.file_type().is_file()) {
        return Err("it isn't a git worktree".into());
    }
    Ok(())
}

/// The size of `dir` on disk, not following links.
pub fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    total += meta.blocks() * 512;
                }
                #[cfg(not(unix))]
                {
                    total += meta.len();
                }
            }
        }
    }
    total
}

/// What one clearing did.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Outcome {
    pub at: String,
    pub path: String,
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<Rule>,
    /// `cleared`, `kept` or `failed`.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    pub bytes: u64,
    /// Files moved to the Trash, as named there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trashed: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub history: bool,
}

/// Where things go: the Trash for ignored files and the home folder whose agent history may be
/// deleted.
pub struct Places {
    pub trash: Option<PathBuf>,
    pub home: Option<PathBuf>,
}

impl Places {
    /// `LOOMFOX_TRASH_DIR` (else `~/.Trash`) and `HOME`.
    pub fn from_env() -> Self {
        Places {
            trash: crate::project::trash_dir(),
            home: crate::platform::home().filter(|home| !home.is_empty()).map(PathBuf::from),
        }
    }
}

/// Whether any rule is on, Loomfox-wide or in a project's own rules: the hourly run only
/// happens then.
pub fn any_on_anywhere(loomfox: &Loomfox, rules: &Rules) -> bool {
    rules.anything_on()
        || loomfox.globes().iter().flat_map(|globe| globe.companies()).any(|company| {
            company.projects().iter().any(|project| {
                let setting = project_rules(&project.path);
                setting.mode == ProjectMode::Custom && setting.effective(rules).is_some_and(|rules| rules.any_on())
            })
        })
}

/// Clears every worktree whose rule is on for its project, checking each again just before. `dry_run` only
/// reports. Each result is appended to the log in `root`.
pub fn run(loomfox: &Loomfox, rules: &Rules, live: Live, places: &Places, dry_run: bool) -> Vec<Outcome> {
    let candidates = scan(loomfox, rules, live);
    let mut outcomes = Vec::new();
    // An inactive worktree set to be only listed waits for Clear on its match.
    let listed = |candidate: &Candidate| candidate.rule == Some(Rule::Inactive) && rules.inactive_then == InactiveThen::List;
    for candidate in candidates.iter().filter(|candidate| candidate.on && !listed(candidate)) {
        let outcome = if dry_run {
            outcome_for(candidate, if candidate.keep.is_some() { "kept" } else { "would_clear" }, candidate.keep.clone().unwrap_or_default())
        } else {
            clear(loomfox, candidate, rules, live, places)
        };
        outcomes.push(outcome);
    }
    if !dry_run {
        log(loomfox.root(), &outcomes);
        if rules.workflow_runs {
            outcomes.extend(clear_workflow_runs(loomfox, rules, live, places));
        }
    }
    outcomes
}

/// Clears one worktree now (Run now, or Clear on a single match): only if it still fits a rule
/// that is on and nothing keeps it. Logged in `root`.
pub fn clear_one(loomfox: &Loomfox, path: &Path, rules: &Rules, live: Live, places: &Places) -> Result<Outcome, String> {
    let candidate = scan(loomfox, rules, live)
        .into_iter()
        .find(|candidate| candidate.path == path)
        .ok_or_else(|| format!("{} isn't a worktree cleanup looks at.", path.display()))?;
    let outcome = clear(loomfox, &candidate, rules, live, places);
    log(loomfox.root(), std::slice::from_ref(&outcome));
    Ok(outcome)
}

fn outcome_for(candidate: &Candidate, outcome: &str, reason: String) -> Outcome {
    Outcome {
        at: time::now(),
        path: candidate.path.to_string_lossy().into_owned(),
        project: candidate.project_name.clone(),
        task: candidate.task.clone(),
        rule: candidate.rule,
        outcome: outcome.into(),
        reason,
        bytes: candidate.bytes,
        trashed: Vec::new(),
        history: false,
    }
}

/// The re-check, then the Trash, then `git worktree remove` (never forced), then the agent
/// history if asked.
fn clear(loomfox: &Loomfox, candidate: &Candidate, rules: &Rules, live: Live, places: &Places) -> Outcome {
    // Evaluated again from the files, not from what the scan saw.
    let fresh = scan(loomfox, rules, live).into_iter().find(|fresh| fresh.path == candidate.path);
    let Some(fresh) = fresh else {
        return outcome_for(candidate, "kept", "it changed since the scan".into());
    };
    let Some(rule) = fresh.rule.filter(|rule| fresh.on && Some(*rule) == candidate.rule) else {
        return outcome_for(&fresh, "kept", "it no longer fits a rule that is on".into());
    };
    if let Some(reason) = fresh.keep.clone() {
        return outcome_for(&fresh, "kept", reason);
    }
    let Some(repo) = crate::Project::open(&fresh.project).repo() else {
        return outcome_for(&fresh, "kept", "the project has no repository".into());
    };
    let Ok(canonical) = fresh.path.real_path() else {
        return outcome_for(&fresh, "kept", "it isn't there any more".into());
    };
    let mut outcome = outcome_for(&fresh, "cleared", rule.as_str().into());
    if rules.trash_ignored {
        match trash_ignored(&fresh.path, places.trash.as_deref()) {
            Ok(names) => outcome.trashed = names,
            Err(error) => return outcome_for(&fresh, "kept", error),
        }
    }
    if let Err(error) = git::remove_worktree(&repo, &fresh.path, false) {
        outcome.outcome = "failed".into();
        outcome.reason = error.lines().next().unwrap_or_default().to_string();
        return outcome;
    }
    if rules.delete_history
        && let Some(home) = places.home.as_deref()
    {
        outcome.history = delete_claude_history(home, &canonical).unwrap_or(false);
    }
    outcome
}

/// Moves `dir`'s ignored files (`.env`, local config) to `trash` as
/// `{worktree}-{file}-{timestamp}`; folders that are rebuilt (node_modules, build output) stay
/// to be deleted with the worktree. Returns the names in the Trash.
fn trash_ignored(dir: &Path, trash: Option<&Path>) -> Result<Vec<String>, String> {
    let (_, ignored) = git::statuses_with_ignored(dir).map_err(|_| "couldn't list its ignored files".to_string())?;
    let keep: Vec<&String> = ignored
        .iter()
        .filter(|path| !Path::new(path.trim_end_matches('/')).components().any(|part| REBUILT.contains(&part.as_os_str().to_string_lossy().as_ref())))
        .collect();
    if keep.is_empty() {
        return Ok(Vec::new());
    }
    let trash = trash.ok_or("there is no Trash folder to move its ignored files to")?;
    std::fs::create_dir_all(trash).map_err(|error| format!("{}: {error}", trash.display()))?;
    let worktree = dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "worktree".into());
    let stamp = time::now_secs();
    let mut names = Vec::new();
    for path in keep {
        let relative = path.trim_end_matches('/');
        let source = dir.join(relative);
        let flat = relative.replace('/', "_");
        let mut name = format!("{worktree}-{flat}-{stamp}");
        let mut n = 1;
        while std::fs::symlink_metadata(trash.join(&name)).is_ok() {
            n += 1;
            name = format!("{worktree}-{flat}-{stamp}-{n}");
        }
        std::fs::rename(&source, trash.join(&name)).map_err(|error| format!("couldn't move {relative} to the Trash: {error}"))?;
        names.push(name);
    }
    Ok(names)
}

/// Claude Code's folder name for a working folder: every character but letters and digits
/// becomes `-`.
pub fn claude_project_name(dir: &Path) -> String {
    dir.to_string_lossy().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect()
}

/// Deletes Claude Code's session folder for exactly the folder `worktree` (canonical, taken
/// before it was removed): `projects/{name}` in Claude Code's folder ([`crate::agents::claude_home`]),
/// only when it is a real folder directly in its `projects`. Anything else is refused. Codex files its sessions by date, not by
/// folder, so nothing of Codex's is deleted.
pub fn delete_claude_history(home: &Path, worktree: &Path) -> Result<bool, String> {
    if !worktree.is_absolute() {
        return Err("Only a full path names a worktree.".into());
    }
    let projects = crate::agents::claude_home(home).join("projects");
    let Ok(base) = projects.real_path() else { return Ok(false) };
    let name = claude_project_name(worktree);
    if name.trim_matches('-').is_empty() {
        return Err("That folder has no history of its own.".into());
    }
    let target = base.join(&name);
    let Ok(meta) = std::fs::symlink_metadata(&target) else { return Ok(false) };
    if !meta.file_type().is_dir() {
        return Err(format!("{} isn't a folder.", target.display()));
    }
    let resolved = target.real_path().map_err(|error| error.to_string())?;
    if resolved.parent() != Some(base.as_path()) {
        return Err(format!("{} isn't in {}.", target.display(), base.display()));
    }
    std::fs::remove_dir_all(&resolved).map_err(|error| format!("{}: {error}", resolved.display()))?;
    Ok(true)
}

fn log(root: &Path, outcomes: &[Outcome]) {
    for outcome in outcomes {
        if let Ok(mut line) = serde_json::to_string(outcome) {
            line.push('\n');
            let _ = crate::fs::append_line(&root.join(LOG_FILE), line.as_bytes());
        }
    }
}

/// The log, newest last.
pub fn history(root: &Path) -> Vec<Outcome> {
    crate::read_regular(&root.join(LOG_FILE))
        .map(|text| text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect())
        .unwrap_or_default()
}

/// What the last cleanup did, as Storage's "Last run" line tells it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LastRun {
    /// When it ran, in seconds since the epoch.
    pub at: u64,
    /// Worktrees (and workflow runs) it cleared.
    pub cleared: usize,
    /// What clearing them freed.
    pub bytes: u64,
}

/// How far apart two lines of one run's log can be: a run logs each worktree as it clears it.
const RUN_WINDOW_SECS: u64 = 600;

/// The last run in `log` (newest last): its last line and every line just before it no more than
/// [`RUN_WINDOW_SECS`] apart from the next. None when nothing was logged.
pub fn last_run(log: &[Outcome]) -> Option<LastRun> {
    let mut lines = log.iter().rev().filter_map(|outcome| time::parse_rfc3339(&outcome.at).map(|at| (at, outcome)));
    let (at, first) = lines.next()?;
    let mut run = LastRun { at, ..LastRun::default() };
    let mut add = |outcome: &Outcome| {
        if outcome.outcome == "cleared" {
            run.cleared += 1;
            run.bytes += outcome.bytes;
        }
    };
    add(first);
    let mut next = at;
    for (at, outcome) in lines {
        if next.saturating_sub(at) > RUN_WINDOW_SECS {
            break;
        }
        add(outcome);
        next = at;
    }
    Some(run)
}

/// Disk use by kind, for the Storage page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub task_worktrees: u64,
    pub own_worktrees: u64,
    pub claude_history: u64,
    pub codex_history: u64,
    /// Run records: each project's `sessions/runs` and each workflow's `runs`.
    pub run_logs: u64,
    /// Bots that were let go and kept, in each company's `archive/foxes`.
    pub archived_bots: u64,
    /// Everything else in the Loomfox folder.
    pub other: u64,
    /// Free space on the disk holding the Loomfox folder.
    pub free: Option<u64>,
}

impl Usage {
    pub fn loomfox_total(&self) -> u64 {
        self.task_worktrees + self.own_worktrees + self.run_logs + self.archived_bots + self.other
    }
}

/// Measures disk use. Agent history is read from `home`; nothing is written.
pub fn measure(loomfox: &Loomfox, home: Option<&Path>) -> Usage {
    let mut usage = Usage::default();
    for globe in loomfox.globes() {
        for company in globe.companies() {
            for project in company.projects() {
                usage.task_worktrees += dir_size(&project.path.join("work"));
                usage.own_worktrees += dir_size(&project.path.join("worktrees"));
                usage.run_logs += dir_size(&crate::dispatch::runs_dir(&project));
            }
            for (_, workflow) in crate::subdirs(&crate::workflow::root(&company.path)) {
                usage.run_logs += dir_size(&workflow.join("runs"));
            }
            usage.archived_bots += dir_size(&company.path.join("archive").join("foxes"));
        }
    }
    let parts = usage.task_worktrees + usage.own_worktrees + usage.run_logs + usage.archived_bots;
    usage.other = dir_size(loomfox.root()).saturating_sub(parts);
    if let Some(home) = home {
        usage.claude_history = dir_size(&crate::agents::claude_home(home).join("projects"));
        usage.codex_history = dir_size(&crate::agents::codex_home(home).join("sessions"));
    }
    usage.free = free_space(loomfox.root());
    usage
}

/// A folder Storage's "Show biggest folders" lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    pub bytes: u64,
}

/// The `limit` biggest folders in `loomfox`, biggest first, from a fixed set that never overlaps:
/// every worktree (`work/*`, `worktrees/*`), every other folder in a project (its checkout,
/// sessions…), every folder in a company but `projects`, every folder in a globe but `companies`,
/// and every folder in the Loomfox folder but `globes`. Empty folders are left out.
pub fn biggest_folders(loomfox: &Loomfox, limit: usize) -> Vec<Folder> {
    let others = |dir: &Path, skip: &[&str]| -> Vec<PathBuf> {
        crate::subdirs(dir)
            .into_iter()
            // A linked folder's contents live elsewhere.
            .filter(|(name, path)| !skip.contains(&name.as_str()) && std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()))
            .map(|(_, path)| path)
            .collect()
    };
    let mut folders = others(loomfox.root(), &["globes"]);
    for globe in loomfox.globes() {
        folders.extend(others(&globe.path, &["companies"]));
        for company in globe.companies() {
            folders.extend(others(&company.path, &["projects"]));
            for project in company.projects() {
                folders.extend(others(&project.path, &["work", "worktrees"]));
                for kind in ["work", "worktrees"] {
                    folders.extend(others(&project.path.join(kind), &[]));
                }
            }
        }
    }
    folders.sort();
    folders.dedup();
    let mut sized: Vec<Folder> =
        folders.into_iter().map(|path| Folder { bytes: dir_size(&path), path }).filter(|folder| folder.bytes > 0).collect();
    sized.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    sized.truncate(limit);
    sized
}

/// Free bytes on the disk holding `path`.
pub fn free_space(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c` is a valid NUL-terminated path and `stat` a writable statvfs.
        if unsafe { libc::statvfs(c.as_ptr(), &mut stat) } != 0 {
            return None;
        }
        Some(stat.f_bavail as u64 * stat.f_frsize as u64)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Bytes as people read them: `1.9 GB`, `410 MB`, `12 KB`.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 || value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn record_trimming_follows_its_two_switches() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("globes/a/companies/co");
        std::fs::create_dir_all(&company).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        let loomfox = Loomfox::open(dir.path()).unwrap();
        let mail = crate::mail::post(
            &company,
            &crate::mail::Mailbox::God,
            crate::mail::NewMail {
                from: "dispatch:1".into(),
                from_name: "Sam".into(),
                to: "GOD".into(),
                kind: crate::mail::Kind::Done,
                subject: String::new(),
                body: "done".into(),
                reply_to: None,
                task: None,
                interrupt: false,
                about: None,
            },
        )
        .unwrap();
        let mut read = crate::mail::mark_read(&mail).unwrap();
        read.at = "2020-01-01T00:00:00Z".into();
        std::fs::write(&read.file, toml::to_string(&read).unwrap()).unwrap();
        let mut rules = Rules::default();
        assert_eq!(trim_records(&loomfox, &rules), Trimmed::default());
        assert!(!any_on_anywhere(&loomfox, &rules));
        rules.trim_mail = true;
        assert!(any_on_anywhere(&loomfox, &rules));
        assert_eq!(trim_records(&loomfox, &rules), Trimmed { runs: 0, mail: 1 });
        // Old files without the switches still read.
        let old: Rules = toml::from_str("merged = true\n").unwrap();
        assert!(old.merged && !old.trim_runs && !old.trim_mail);
    }

    use super::*;
    use crate::task::NewTask;

    fn git(cwd: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").current_dir(cwd).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// A Loomfox folder with one company and a code project whose repo has one commit.
    fn setup() -> (tempfile::TempDir, Loomfox, crate::Project) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = crate::project::create_company(&root.join("globes/demo"), "Clayworks").unwrap();
        let project_dir = company.join("projects/shop");
        let repo = project_dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(project_dir.join("project.toml"), "name = \"shop\"\nkind = \"code\"\n").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join(".gitignore"), ".env\nnode_modules/\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
        let loomfox = Loomfox::open(&root).unwrap();
        (dir, loomfox, crate::Project::open(&project_dir))
    }

    fn started(project: &crate::Project, title: &str) -> crate::task::Task {
        let task = crate::task::create(project, &NewTask { title: title.into(), ..NewTask::default() }).unwrap();
        crate::task::start(project, &task).unwrap()
    }

    fn all_on() -> Rules {
        Rules { merged: true, cancelled: true, own_unchanged: true, ..Rules::default() }
    }

    #[test]
    fn an_inactive_worktree_set_to_be_listed_waits_for_clear() {
        let (_dir, loomfox, project) = setup();
        let task = started(&project, "Idle work");
        crate::task::set_status(&project, &task, TaskStatus::Todo).unwrap();
        let places = Places { trash: None, home: None };
        let rules = Rules { inactive: true, inactive_days: 0, inactive_then: InactiveThen::List, ..Rules::default() };
        let found = scan(&loomfox, &rules, Some(&[]));
        let mine = found.iter().find(|found| found.path == task.dir).unwrap();
        assert_eq!((mine.rule, mine.keep.clone()), (Some(Rule::Inactive), None), "it matches and nothing keeps it");
        assert!(run(&loomfox, &rules, Some(&[]), &places, false).is_empty(), "cleanup leaves it");
        assert!(task.dir.is_dir());
        assert_eq!(clear_one(&loomfox, &task.dir, &rules, Some(&[]), &places).unwrap().outcome, "cleared");
        assert!(!task.dir.exists(), "Clear on its match clears it");
        // Archive (the default) clears it on its own.
        let other = started(&project, "Idle too");
        crate::task::set_status(&project, &other, TaskStatus::Todo).unwrap();
        let rules = Rules { inactive_then: InactiveThen::Archive, ..rules };
        run(&loomfox, &rules, Some(&[]), &places, false);
        assert!(!other.dir.exists());
    }

    #[test]
    fn inactive_then_reads_archive_from_older_files_and_round_trips() {
        let old: Rules = toml::from_str("inactive = true\ninactive_days = 14\n").unwrap();
        assert_eq!((old.inactive_then, old.inactive_days), (InactiveThen::Archive, 14));
        let listed = Rules { inactive_then: InactiveThen::List, ..Rules::default() };
        let text = toml::to_string(&listed).unwrap();
        assert!(text.contains("inactive_then = \"list\""), "{text}");
        assert_eq!(toml::from_str::<Rules>(&text).unwrap(), listed);
        let custom = ProjectRules::custom_from(&listed).effective(&listed).unwrap();
        assert_eq!(custom.inactive_then, InactiveThen::List, "a project's own rules keep the Loomfox-wide choice");
    }

    #[test]
    fn every_rule_ships_off_and_nothing_is_cleared() {
        let (_dir, loomfox, project) = setup();
        let task = started(&project, "Add a cart");
        crate::task::set_status(&project, &task, TaskStatus::Done).unwrap();
        let rules = rules(loomfox.root());
        assert!(!rules.any_on() && rules.trash_ignored && !rules.delete_history);
        let found = scan(&loomfox, &rules, Some(&[]));
        assert!(found[0].clears_by(Rule::Merged), "it matches: {found:?}");
        assert!(run(&loomfox, &rules, Some(&[]), &Places { trash: None, home: None }, false).is_empty());
        assert!(task.dir.is_dir(), "nothing is cleared while the rule is off");
    }

    #[test]
    fn a_merged_task_loses_only_its_worktree_and_reopen_brings_it_back() {
        let (dir, loomfox, project) = setup();
        let task = started(&project, "Add a cart");
        std::fs::write(task.dir.join(".env"), "KEY=${KEY}").unwrap();
        std::fs::create_dir_all(task.dir.join("node_modules/x")).unwrap();
        crate::task::set_status(&project, &task, TaskStatus::Done).unwrap();
        let trash = dir.path().join("Trash");
        let places = Places { trash: Some(trash.clone()), home: None };
        let outcomes = run(&loomfox, &all_on(), Some(&[]), &places, false);
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].outcome, "cleared", "{outcomes:?}");
        assert!(!task.dir.exists());
        let moved = std::fs::read_dir(&trash).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(moved.len(), 1, "only .env, not node_modules: {moved:?}");
        assert!(moved[0].starts_with(&format!("{}-.env-", task.dir.file_name().unwrap().to_string_lossy())), "{moved:?}");
        let repo = project.repo().unwrap();
        assert!(git::has_branch(&repo, task.branch.as_deref().unwrap()), "the branch stays");
        let task = crate::task::get(&project, &[], &task.key).unwrap();
        assert_eq!(task.status, TaskStatus::Done, "the task stays");
        crate::task::start(&project, &task).unwrap();
        assert!(task.dir.is_dir(), "starting it again makes a fresh worktree");
        assert_eq!(history(loomfox.root()).len(), 1, "logged");
    }

    #[test]
    fn protections_keep_a_worktree() {
        let (_dir, loomfox, project) = setup();
        let doing = started(&project, "Still working");
        let dirty = started(&project, "Has edits");
        std::fs::write(dirty.dir.join("notes.txt"), "draft").unwrap();
        crate::task::set_status(&project, &dirty, TaskStatus::Done).unwrap();
        let unmerged = started(&project, "Not merged");
        std::fs::write(unmerged.dir.join("a.txt"), "a").unwrap();
        git(&unmerged.dir, &["add", "."]);
        git(&unmerged.dir, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "a"]);
        crate::task::set_status(&project, &unmerged, TaskStatus::Done).unwrap();
        let live = started(&project, "Worker inside");
        crate::task::set_status(&project, &live, TaskStatus::Done).unwrap();
        let rules = all_on();
        let found = scan(&loomfox, &rules, Some(std::slice::from_ref(&live.dir)));
        let keep = |task: &crate::task::Task| found.iter().find(|found| found.path == task.dir).unwrap().keep.clone();
        assert_eq!(found.iter().find(|found| found.path == doing.dir).unwrap().rule, None, "in progress fits no rule");
        assert_eq!(keep(&dirty).as_deref(), Some("it has uncommitted changes"));
        assert_eq!(found.iter().find(|found| found.path == unmerged.dir).unwrap().rule, None, "Done but not merged isn't merged");
        assert_eq!(keep(&live).as_deref(), Some("a bot is running in it"));
        let unknown = scan(&loomfox, &rules, None);
        assert!(unknown.iter().filter(|found| found.rule.is_some()).all(|found| found.keep.is_some()), "no evidence, no clearing");
        run(&loomfox, &rules, Some(std::slice::from_ref(&live.dir)), &Places { trash: None, home: None }, false);
        for task in [&doing, &dirty, &unmerged, &live] {
            assert!(task.dir.is_dir(), "{} kept", task.title);
        }
    }

    #[test]
    fn a_symlinked_worktree_cannot_send_a_delete_outside_the_project() {
        let (dir, loomfox, project) = setup();
        let outside = dir.path().join("precious");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "mine").unwrap();
        std::fs::write(outside.join(".git"), "gitdir: /nowhere\n").unwrap();
        std::fs::create_dir_all(project.path.join("worktrees")).unwrap();
        crate::platform::symlink(&outside, &project.path.join("worktrees/linked")).unwrap();
        let task = started(&project, "Add a cart");
        crate::task::set_status(&project, &task, TaskStatus::Done).unwrap();
        // The task's own folder swapped for a link to somewhere else.
        let real = task.dir.with_file_name("moved-away");
        std::fs::rename(&task.dir, &real).unwrap();
        crate::platform::symlink(&outside, &task.dir).unwrap();
        let rules = Rules { inactive: true, inactive_days: 0, ..all_on() };
        for found in scan(&loomfox, &rules, Some(&[])) {
            assert!(found.keep.is_some() || found.rule.is_none(), "{found:?}");
        }
        run(&loomfox, &rules, Some(&[]), &Places { trash: Some(dir.path().join("Trash")), home: None }, false);
        assert_eq!(std::fs::read_to_string(outside.join("keep.txt")).unwrap(), "mine");
        assert!(inside_project(&project.path, &project.path.join("worktrees/linked"), &project.repo().unwrap()).is_err());
    }

    #[test]
    fn history_is_deleted_only_for_the_exact_folder() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let worktree = dir.path().join("p/work/1-cart");
        std::fs::create_dir_all(&worktree).unwrap();
        let worktree = worktree.real_path().unwrap();
        let projects = crate::agents::claude_home(&home).join("projects");
        let mine = projects.join(claude_project_name(&worktree));
        let neighbour = projects.join(format!("{}-2", claude_project_name(&worktree)));
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&neighbour).unwrap();
        // A link named like the folder must not lead elsewhere.
        let other = dir.path().join("elsewhere");
        std::fs::create_dir_all(&other).unwrap();
        let linked = dir.path().join("p/work/2-link").real_path().unwrap_or(dir.path().join("p/work/2-link"));
        crate::platform::symlink(&other, &projects.join(claude_project_name(&linked))).unwrap();
        assert!(delete_claude_history(&home, &linked).is_err(), "a link is refused");
        assert!(other.is_dir());
        assert!(delete_claude_history(&home, Path::new("relative")).is_err());
        assert!(delete_claude_history(&home, Path::new("/")).is_err());
        assert_eq!(delete_claude_history(&home, &worktree), Ok(true));
        assert!(!mine.exists() && neighbour.is_dir(), "only that folder");
        assert!(home.join(".claude").is_dir());
    }

    #[test]
    fn an_unresolved_memory_merge_keeps_its_worktree() {
        let (_dir, loomfox, project) = setup();
        let task = started(&project, "Add a cart");
        crate::task::set_status(&project, &task, TaskStatus::Done).unwrap();
        let runs = crate::dispatch::runs_dir(&project);
        std::fs::create_dir_all(&runs).unwrap();
        let conflict = runs.join("1.memory-conflict.md");
        std::fs::write(&conflict, "<<<<<<<").unwrap();
        let record = crate::dispatch::Run {
            n: 1,
            project: project.id.clone(),
            task: Some(task.key.clone()),
            worker: Some("sam".into()),
            by: None,
            goal: None,
            channel: None,
            agent: "claude".into(),
            session_id: "s1".into(),
            session_file: project.sessions_dir().join("s1.jsonl"),
            started: String::new(),
            ended: Some(time::now()),
            ended_how: None,
            owner: None,
            memory_base: None,
            memory: None,
            memory_conflict: Some(conflict.clone()),
            conversation: None,
            not_resumable: None,
            reported_conversation: None,
            ids_kept: false,
            folder: None,
            hook_token: None,
            file: runs.join("1.toml"),
        };
        crate::dispatch::save(&record).unwrap();
        let found = scan(&loomfox, &all_on(), Some(&[]));
        assert_eq!(found[0].keep.as_deref(), Some("a run in it has an unresolved memory merge"));
        run_and_keep(&loomfox, &task);
        // Settled: the next run clears it.
        std::fs::remove_file(&conflict).unwrap();
        let outcomes = run(&loomfox, &all_on(), Some(&[]), &Places { trash: None, home: None }, false);
        assert_eq!(outcomes[0].outcome, "cleared", "{outcomes:?}");
        assert!(!task.dir.exists());
    }

    fn run_and_keep(loomfox: &Loomfox, task: &crate::task::Task) {
        let outcomes = run(loomfox, &all_on(), Some(&[]), &Places { trash: None, home: None }, false);
        assert_eq!(outcomes[0].outcome, "kept", "{outcomes:?}");
        assert!(task.dir.is_dir());
    }

    #[test]
    fn the_parts_on_disk_add_up_and_the_biggest_folders_never_overlap() {
        let (_dir, loomfox, project) = setup();
        let task = started(&project, "Add a cart");
        std::fs::write(task.dir.join("big.bin"), vec![1u8; 200_000]).unwrap();
        let runs = crate::dispatch::runs_dir(&project);
        std::fs::create_dir_all(&runs).unwrap();
        std::fs::write(runs.join("1.toml"), vec![b'#'; 50_000]).unwrap();
        let company = project.path.parent().unwrap().parent().unwrap().to_path_buf();
        let archived = company.join("archive/foxes/sam");
        std::fs::create_dir_all(&archived).unwrap();
        std::fs::write(archived.join("fox.toml"), vec![b'#'; 30_000]).unwrap();
        let usage = measure(&loomfox, None);
        assert!(usage.task_worktrees >= 200_000 && usage.run_logs >= 50_000 && usage.archived_bots >= 30_000, "{usage:?}");
        assert_eq!(usage.loomfox_total(), dir_size(loomfox.root()), "{usage:?}");

        let biggest = biggest_folders(&loomfox, 10);
        assert_eq!(biggest[0].path, task.dir, "{biggest:?}");
        assert!(biggest.windows(2).all(|pair| pair[0].bytes >= pair[1].bytes));
        for a in &biggest {
            for b in &biggest {
                assert!(a.path == b.path || !a.path.starts_with(&b.path), "{} is inside {}", a.path.display(), b.path.display());
            }
        }
        assert!(biggest.iter().any(|folder| folder.path == company.join("archive")), "{biggest:?}");
        assert_eq!(biggest_folders(&loomfox, 1).len(), 1);
    }

    #[test]
    fn the_last_run_is_the_last_lines_close_together() {
        let line = |at: &str, outcome: &str, bytes: u64| Outcome {
            at: at.into(),
            path: String::new(),
            project: String::new(),
            task: None,
            rule: None,
            outcome: outcome.into(),
            reason: String::new(),
            bytes,
            trashed: Vec::new(),
            history: false,
        };
        assert_eq!(last_run(&[]), None);
        let log = [
            line("2026-01-01T08:00:00Z", "cleared", 999),
            line("2026-01-01T10:00:00Z", "cleared", 100),
            line("2026-01-01T10:00:30Z", "kept", 0),
            line("2026-01-01T10:01:00Z", "cleared", 50),
        ];
        let last = last_run(&log).unwrap();
        assert_eq!((last.cleared, last.bytes), (2, 150));
        assert_eq!(last.at, time::parse_rfc3339("2026-01-01T10:01:00Z").unwrap());
    }

    #[test]
    fn rules_round_trip_and_the_offer_stays_dismissed() {
        let dir = tempfile::tempdir().unwrap();
        let rules = Rules { offer_dismissed: true, merged: true, ..Rules::default() };
        save_rules(dir.path(), &rules).unwrap();
        assert_eq!(super::rules(dir.path()), rules);
        assert_eq!(human_bytes(1_900_000_000), "1.9 GB");
        assert_eq!(human_bytes(410_000_000), "410 MB");
    }

    #[test]
    fn a_project_can_turn_cleanup_off_or_use_its_own_rules() {
        let (_dir, loomfox, project) = setup();
        let task = started(&project, "Add a cart");
        crate::task::set_status(&project, &task, TaskStatus::Done).unwrap();
        let places = Places { trash: None, home: None };
        // Off: the Loomfox-wide merged rule is on, but the project keeps its worktree.
        save_project_rules(&project.path, &ProjectRules { mode: ProjectMode::Off, ..Default::default() }).unwrap();
        let found = scan(&loomfox, &all_on(), Some(&[]));
        assert_eq!(found[0].keep.as_deref(), Some("cleanup is off for this project"));
        assert!(run(&loomfox, &all_on(), Some(&[]), &places, false).is_empty() && task.dir.is_dir());
        // Custom with merged off: nothing, though every Loomfox-wide rule is on.
        let mut custom = ProjectRules::custom_from(&Rules::default());
        save_project_rules(&project.path, &custom).unwrap();
        assert!(!any_on_anywhere(&loomfox, &Rules::default()));
        assert!(run(&loomfox, &all_on(), Some(&[]), &places, false).is_empty() && task.dir.is_dir());
        // Custom with merged on: cleared though every Loomfox-wide rule is off, and the
        // Loomfox-wide offer doesn't count it.
        custom.set(Rule::Merged, true);
        save_project_rules(&project.path, &custom).unwrap();
        assert_eq!(project_rules(&project.path), custom);
        assert!(any_on_anywhere(&loomfox, &Rules::default()));
        assert!(!scan(&loomfox, &Rules::default(), Some(&[]))[0].clears_by(Rule::Merged));
        let outcomes = run(&loomfox, &Rules::default(), Some(&[]), &places, false);
        assert_eq!(outcomes.len(), 1, "{outcomes:?}");
        assert_eq!(outcomes[0].outcome, "cleared");
        assert!(!task.dir.exists());
    }
}
