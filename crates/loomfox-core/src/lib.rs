//! The `~/loomfox` folder as data.
//!
//! Everything Loomfox knows lives in plain folders (see `~/loomfox/README.md`):
//!
//! ```text
//! globes/{account}/
//!   skills/  memories/
//!   companies/{company}/
//!     company.toml  skills/  memories/
//!     foxes/{fox}/fox.toml  skills/  memories/
//!     channels/{channel}/channel.toml  messages.jsonl   (see [`channel`])
//!     designs/{design}/design.toml  pages/…            (see [`design`])
//!     projects/{project}/
//!       project.toml  repo/  sessions/
//!       tasks/{n}-{slug}.md     one file per task (see [`task`])
//!       work/{n}-{slug}/        a started task's folder, on branch task/{n}-{slug}
//!       worktrees/{fox}…/       folders from before tasks, listed as tasks
//! ```
//!
//! Listing only reads; [`fox`], [`project`], [`task`] and the git helpers write. Every listing tolerates missing pieces: a folder that is not there
//! is an empty list, and an unreadable or missing `*.toml` falls back to the folder name.

pub mod activity;
pub mod agent_skill;
pub mod agents;
pub mod blockers;
pub mod bots;
pub mod browser;
pub mod approval;
pub mod channel;
pub mod chat_actions;
pub mod decided;
pub mod design;
pub mod dm_read;
pub mod checks;
pub mod checkpoint;
pub mod notes_skill;
pub mod cleanup;
pub mod cloud_account;
pub mod cloud_computer;
pub mod devin_cloud;
pub mod dispatch;
pub mod finance;
pub mod fire;
pub mod mail;
pub mod needs;
pub mod orchestrate;
pub mod platform;
pub mod company_new;
pub mod connector_usage;
pub mod fox;
pub mod find;
pub mod folder_trust;
pub mod fs;
pub mod globe_new;
pub mod hire;
pub mod kept;
pub mod import;
pub mod land;
pub mod git;
pub mod github;
pub mod goal;
pub mod ollama;
pub mod org;
pub mod portraits;
pub mod pr;
pub mod problem;
pub mod project;
pub mod provenance;
pub mod host_start;
pub mod record_lock;
pub mod review;
pub mod run_diff;
pub mod run_end;
pub mod run_trace;
mod resolve;
pub mod session_skills;
pub mod setup;
pub mod simulator;
pub mod skill_folders;
pub mod skill_library;
pub mod skills;
pub mod task;
pub mod task_delete;
pub mod task_state;
pub mod test_output;
pub mod time;
pub mod turn;
pub mod unread;
pub mod usage;
pub mod visible;
pub mod waitlist;
pub mod worker;
pub mod workflow;
pub mod workflow_chat;
pub mod workflow_run;
pub mod worktree_setup;

use crate::platform::RealPath;
use std::io;
use std::path::{Path, PathBuf};

pub use fs::{DirEntry, is_regular_file, list_dir, read_regular, write_atomic};
pub use resolve::{Level, MemoryEntry, Scope, SkillEntry};

/// The root of a Loomfox data folder, usually `~/loomfox`.
#[derive(Clone, Debug)]
pub struct Loomfox {
    root: PathBuf,
}

impl Loomfox {
    /// Opens the folder at `root`. Fails only if `root` is not a directory; everything under
    /// it is optional.
    pub fn open(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        if !root.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} is not a directory", root.display())));
        }
        Ok(Self { root })
    }

    /// `$HOME/loomfox`, whether or not it exists.
    pub fn default_root() -> Option<PathBuf> {
        crate::platform::home().map(|home| PathBuf::from(home).join("loomfox"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// One globe per account, sorted by account name.
    pub fn globes(&self) -> Vec<Globe> {
        subdirs(&self.root.join("globes")).into_iter().map(|(account, path)| Globe { account, path }).collect()
    }
}

/// `globes/{account}/`: one account's world. Its skills and memories reach every fox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Globe {
    pub account: String,
    pub path: PathBuf,
}

impl Globe {
    /// `name` in `globe.toml`, else the account.
    pub fn name(&self) -> String {
        read_toml_str(&self.path.join("globe.toml"), "name")
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.account.clone())
    }

    /// `[avatar] hue` in `globe.toml`, in degrees; 0 (the starburst's own amber) when unset.
    pub fn hue(&self) -> u16 {
        let table: toml::Table =
            read_regular(&self.path.join("globe.toml")).and_then(|text| text.parse().ok()).unwrap_or_default();
        let hue = table.get("avatar").and_then(|avatar| avatar.get("hue")).and_then(|hue| hue.as_integer());
        hue.map(|hue| hue.rem_euclid(360) as u16).unwrap_or(0)
    }

    pub fn companies(&self) -> Vec<Company> {
        subdirs(&self.path.join("companies"))
            .into_iter()
            .map(|(id, path)| {
                let name = read_toml_str(&path.join("company.toml"), "name").unwrap_or_else(|| id.clone());
                Company { id, name, path }
            })
            .collect()
    }
}

/// `companies/{company}/`. `id` is the folder name; `name` comes from `company.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Company {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
}

impl Company {
    /// The company in folder `path`, if it is one.
    pub fn open(path: &Path) -> Option<Company> {
        let id = path.file_name()?.to_string_lossy().into_owned();
        path.join("company.toml").is_file().then(|| Company {
            name: read_toml_str(&path.join("company.toml"), "name").unwrap_or_else(|| id.clone()),
            id,
            path: path.to_path_buf(),
        })
    }

    /// The company's bots, each as its own folder says, but for what only Loomfox's records may
    /// say (folder grants, a hire's end).
    pub fn foxes(&self) -> Vec<Fox> {
        let spend = usage::spend_by_fox(&self.path, &usage::this_month());
        // Folder grants count only when Loomfox kept them: a bot can write its own fox.toml.
        let kept = folder_trust::kept(&self.path);
        // Nor does a hire end by its own word: one whose hire Loomfox filed waits until you
        // decide it, whatever its `status` line or the approval's file says.
        // Nor does a bot join by making its own folder ([`fox::Hires::waits`]).
        let hires = fox::Hires::of(&self.path);
        subdirs(&self.path.join("foxes"))
            .into_iter()
            .map(|(id, path)| {
                let toml = path.join("fox.toml");
                let role = read_toml_str(&toml, "role").filter(|role| !role.is_empty());
                let portrait = read_portrait(&toml).map(|file| path.join(file));
                let display = read_toml_str(&toml, "name")
                    .map(|name| name.trim().to_string())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| id.clone());
                let table: toml::Table = read_regular(&toml).and_then(|text| text.parse().ok()).unwrap_or_default();
                let text = |key: &str| table.get(key).and_then(|v| v.as_str()).map(str::to_string);
                let flag = |key: &str, default: bool| {
                    table.get("permissions").and_then(|p| p.get(key)).and_then(|v| v.as_bool()).unwrap_or(default)
                };
                let budget = usage::budget_settings(&toml).map(|settings| Budget {
                    limit: (settings.monthly_usd * 100.0).round() as u64,
                    used: (spend.get(&id).copied().unwrap_or(0.0) * 100.0).round() as u64,
                    soft_pct: settings.soft_alert_pct,
                    on_limit: settings.on_limit,
                    extra: (settings.extra_usd * 100.0).round() as u64,
                });
                Fox {
                    reports_to: text("reports_to").unwrap_or_default(),
                    model: text("model").unwrap_or_default(),
                    agent: text("agent").unwrap_or_default(),
                    pending: hires.waits(&id),
                    paused_reason: text("paused_reason").filter(|reason| !reason.is_empty()),
                    kept_paused: table.get("kept_paused").and_then(|v| v.as_bool()).unwrap_or(false),
                    trust_folders: table.get("trust_folders").and_then(|v| v.as_bool()).unwrap_or(false) && folder_trust::kept_bot(&kept, &self.path, &id),
                    trust_projects: table
                        .get("trust_projects")
                        .and_then(|v| v.as_array())
                        .map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).filter(|project| folder_trust::kept_project(&kept, &self.path, &id, project)).collect())
                        .unwrap_or_default(),
                    connectors: table
                        .get("connectors")
                        .and_then(|v| v.as_array())
                        .map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                        .unwrap_or_default(),
                    may_propose_foxes: flag("may_propose_foxes", true),
                    may_publish_without_asking: flag("may_publish_without_asking", false),
                    id,
                    name: display,
                    role,
                    portrait,
                    path,
                    budget,
                }
            })
            .collect()
    }

    /// The company's projects, without removed ones.
    pub fn projects(&self) -> Vec<Project> {
        subdirs(&self.path.join("projects"))
            .into_iter()
            .map(|(_, path)| Project::open(path))
            .filter(|project| !project.removed)
            .collect()
    }

    /// Up to two letters for the company rail: see [`initials`].
    pub fn initials(&self) -> String {
        initials(&self.name)
    }

    /// `[icon]` in `company.toml`, a picture's path made whole (it is kept as `icon.{ext}` in
    /// the company folder). None: its initials.
    pub fn icon(&self) -> Option<project::ProjectIcon> {
        let table: toml::Table = read_regular(&self.path.join("company.toml"))?.parse().ok()?;
        let mut icon = project::ProjectIcon::from_toml(table.get("icon")?)?;
        if icon.kind == project::IconKind::Avatar {
            let file = self.path.join(&icon.value);
            // Only a file of the company's own, so a cloned company can't point elsewhere.
            if icon.value.contains(['/', '\\']) || !file.is_file() {
                return None;
            }
            icon.value = file.to_string_lossy().to_string();
        }
        Some(icon)
    }
}

/// `foxes/{fox}/`: an agent's profile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fox {
    /// The folder name: what worktrees, branches, sessions and `reports_to` use. Never changes.
    pub id: String,
    /// The display name from `fox.toml`, else the id.
    pub name: String,
    pub role: Option<String>,
    /// `[portrait] file` from `fox.toml`, relative to the fox folder, when set.
    pub portrait: Option<PathBuf>,
    pub path: PathBuf,
    /// `[budget]` from `fox.toml` (when `monthly_usd` is set), with this month's spend from
    /// `usage/{yyyy-mm}.jsonl` (see [`usage`]).
    pub budget: Option<Budget>,
    /// [`fox::GOD`], another fox's id, or empty (no manager): see [`org`].
    pub reports_to: String,
    pub model: String,
    /// The agent its tasks start with (an agent id such as `claude`), or empty: the default.
    pub agent: String,
    /// A hire waiting for your approval (`status = "pending"`).
    pub pending: bool,
    /// Why its sessions are paused (`"budget"`), when Loomfox paused them.
    pub paused_reason: Option<String>,
    /// You chose Keep paused on its pause banner (`kept_paused = true`), so the banner stays
    /// hidden until it is resumed.
    pub kept_paused: bool,
    /// You let its agent work in the company's channel folders (`trust_folders = true`), at hire
    /// or with Allow: see [`folder_trust`].
    pub trust_folders: bool,
    /// Projects whose folders you let its agent work in (`trust_projects = ["forge"]`), with
    /// Allow on a held project run: see `loomfox_host::summon::project_trust`.
    pub trust_projects: Vec<String>,
    pub connectors: Vec<String>,
    /// `[permissions]`: may ask you to hire foxes (default true).
    pub may_propose_foxes: bool,
    /// `[permissions]`: may publish without `loomfox approval request` (default false).
    pub may_publish_without_asking: bool,
}

/// A fox's monthly budget and this month's spend, in cents of API-equivalent dollars.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Budget {
    pub limit: u64,
    pub used: u64,
    /// The soft alert, as a percentage of the limit.
    pub soft_pct: u64,
    /// What happens at the limit.
    pub on_limit: usage::OnLimit,
    /// More you allowed this month past the limit (Allow once), in cents.
    pub extra: u64,
}

impl Budget {
    /// Used, as a whole percentage of the limit.
    pub fn percent(&self) -> u64 {
        self.used.saturating_mul(100).checked_div(self.limit).unwrap_or(100)
    }

    /// At the soft alert or past it.
    pub fn warns(&self) -> bool {
        self.percent() >= self.soft_pct
    }

    /// At the limit or past it.
    pub fn over(&self) -> bool {
        self.used >= self.limit
    }

    /// The budget stops the fox: Pause or Ask me first, at the limit and this month's extra.
    pub fn stops(&self) -> bool {
        usage::stops(self.on_limit, self.limit, self.extra, self.used)
    }
}

/// `projects/{id}/`, described by its `project.toml`:
///
/// ```toml
/// name = "Booking"      # display name; the folder name (id) never changes
/// kind = "code"         # or "folder"
/// lead = "ren"          # a fox id, optional
/// repo = "/abs/path"    # optional: an existing folder used in place of `repo/`
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    /// The folder name: what session records, tasks and the CLI use. Never changes.
    pub id: String,
    /// The display name, else the id.
    pub name: String,
    pub kind: project::ProjectKind,
    pub lead: Option<String>,
    pub path: PathBuf,
    /// `repo = "..."` from `project.toml`: an existing folder outside Loomfox, used as is.
    pub external: Option<PathBuf>,
    /// `hidden = true`: kept out of the sidebar (the app lists it under Hidden projects).
    pub hidden: bool,
    /// `removed = true`: taken out of Loomfox. Its files stay; nothing lists it.
    pub removed: bool,
    /// `icon = { kind, value, color }`: how the sidebar and tabs draw it. None: its initials
    /// in a colour taken from its name.
    pub icon: Option<project::ProjectIcon>,
    /// `editor = "Zed"`: the app Open in Settings opens it in. None: the first one installed.
    pub editor: Option<String>,
    /// `land_on_main = true`: approving a task merges its branch into main and pushes main
    /// ([`land::approve`]). Off: you merge or open a pull request yourself.
    pub land_on_main: bool,
}

impl Project {
    /// The project at `path`, read from its `project.toml` (missing values fall back: the
    /// folder name for id and name, `code` when there is a `repo/`, else `folder`).
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let id = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
        let table: toml::Table =
            read_regular(&path.join("project.toml")).and_then(|text| text.parse().ok()).unwrap_or_default();
        let get = |key: &str| table.get(key).and_then(|value| value.as_str()).map(str::trim).filter(|v| !v.is_empty());
        let external = get("repo").map(PathBuf::from).filter(|repo| repo.is_absolute());
        let kind = match get("kind") {
            Some("code") => project::ProjectKind::Code,
            Some(_) => project::ProjectKind::Folder,
            None if path.join("repo").is_dir() || external.is_some() => project::ProjectKind::Code,
            None => project::ProjectKind::Folder,
        };
        let flag = |key: &str| table.get(key).and_then(|value| value.as_bool()).unwrap_or(false);
        Self {
            name: get("name").map(str::to_string).unwrap_or_else(|| id.clone()),
            lead: get("lead").map(str::to_string),
            hidden: flag("hidden"),
            removed: flag("removed"),
            icon: table.get("icon").and_then(project::ProjectIcon::from_toml),
            editor: get("editor").map(str::to_string),
            land_on_main: flag("land_on_main"),
            id,
            kind,
            path,
            external,
        }
    }

    /// The git repository of a code project: `repo = "..."` when set, else `repo/`, if it is a
    /// folder.
    pub fn repo(&self) -> Option<PathBuf> {
        if self.kind != project::ProjectKind::Code {
            return None;
        }
        let repo = self.external.clone().unwrap_or_else(|| self.path.join("repo"));
        repo.is_dir().then_some(repo)
    }

    /// Where work on the project happens when there is no task folder: the repo, else the
    /// external folder, else the project folder.
    pub fn work_dir(&self) -> PathBuf {
        self.repo().or_else(|| self.external.clone().filter(|dir| dir.is_dir())).unwrap_or_else(|| self.path.clone())
    }

    /// `worktrees/{fox}-{branch}/`. `foxes` are the company's fox names, so a fox or branch
    /// name that itself contains `-` still splits in the right place.
    pub fn worktrees(&self, foxes: &[String]) -> Vec<Worktree> {
        subdirs(&self.path.join("worktrees"))
            .into_iter()
            .map(|(dir, path)| {
                let (fox, branch) = split_worktree_dir(&dir, foxes);
                Worktree { dir, fox, branch, path }
            })
            .collect()
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.path.join("sessions")
    }

    /// The worktrees of a code project: the main checkout (`repo/`) first, then the worktrees
    /// git knows about, then folders under `worktrees/` that git doesn't know (flagged). A
    /// project without `repo/` has none. Errors are git's own message.
    pub fn code_worktrees(&self, foxes: &[String]) -> Result<Vec<CodeWorktree>, String> {
        let Some(repo) = self.repo() else {
            return Ok(Vec::new());
        };
        let listed = git::list_worktrees(&repo)?;
        let canonical = |path: &Path| path.real_path().unwrap_or_else(|_| path.to_path_buf());
        let repo_canonical = canonical(&repo);
        // A repository shared by projects in several companies: each lists only its own task
        // folders, never another project's.
        let root = self.path.parent().and_then(Path::parent).and_then(project::loomfox_root);
        let own = canonical(&self.path);
        let elsewhere = |path: &Path| {
            let path = canonical(path);
            path != repo_canonical && root.as_ref().is_some_and(|root| path.starts_with(root)) && !path.starts_with(&own)
        };
        let mut trees: Vec<CodeWorktree> = listed
            .into_iter()
            .filter(|tree| !tree.bare && !elsewhere(&tree.path))
            .map(|tree| {
                let main = canonical(&tree.path) == repo_canonical;
                let fox = if main {
                    None
                } else {
                    tree.path.file_name().and_then(|name| split_worktree_dir(&name.to_string_lossy(), foxes).0)
                };
                CodeWorktree {
                    kind: if main { WorktreeKind::Main } else { WorktreeKind::Linked },
                    fox,
                    branch: tree.branch,
                    head: tree.head,
                    exists: tree.path.is_dir() && !tree.prunable,
                    path: if main { repo.clone() } else { tree.path },
                }
            })
            .collect();
        trees.sort_by_key(|tree| tree.kind != WorktreeKind::Main);
        let known: Vec<PathBuf> = trees.iter().map(|tree| canonical(&tree.path)).collect();
        for (dir, path) in subdirs(&self.path.join("worktrees")) {
            if known.contains(&canonical(&path)) {
                continue;
            }
            let (fox, _) = split_worktree_dir(&dir, foxes);
            trees.push(CodeWorktree { kind: WorktreeKind::NotGit, fox, branch: None, head: None, exists: true, path });
        }
        Ok(trees)
    }

    /// The folder a fox works in on this project: `worktrees/{fox}/`, else (older layout) the
    /// first `worktrees/{fox}-{branch}/`. `foxes` are the company's fox names, so a fox whose
    /// name contains `-` is told apart from a shorter one.
    pub fn fox_folder(&self, fox: &str, foxes: &[String]) -> Option<PathBuf> {
        let own = self.path.join("worktrees").join(fox);
        if own.is_dir() {
            return Some(own);
        }
        subdirs(&self.path.join("worktrees"))
            .into_iter()
            // `worktrees/sly-fox` is the fox sly-fox's own folder, not sly's branch `fox`.
            .filter(|(dir, _)| !foxes.contains(dir))
            .find(|(dir, _)| split_worktree_dir(dir, foxes).0.as_deref() == Some(fox))
            .map(|(_, path)| path)
    }

    /// The fox's folder on this project, created (with its branch `{fox}`) if it has none.
    pub fn ensure_fox_folder(&self, fox: &str, foxes: &[String]) -> Result<PathBuf, String> {
        match self.fox_folder(fox, foxes) {
            Some(folder) => Ok(folder),
            None => git::add_fox_worktree(&self.path, fox),
        }
    }

    /// `sessions/*.jsonl`, oldest first (the file names are dates).
    pub fn sessions(&self) -> Vec<PathBuf> {
        list_dir(&self.path.join("sessions"))
            .into_iter()
            .filter(|entry| !entry.is_dir && entry.name.ends_with(".jsonl"))
            .map(|entry| entry.path)
            .collect()
    }
}

/// `worktrees/{fox}-{branch}/`: one git worktree per fox and branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    /// The folder name, `{fox}-{branch}`.
    pub dir: String,
    /// `None` when the folder name names no known fox and has no `-`.
    pub fox: Option<String>,
    pub branch: String,
    pub path: PathBuf,
}

/// What a code worktree is to git.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorktreeKind {
    /// The repository's own checkout, `repo/`: "main · your shell".
    Main,
    /// A worktree git knows about.
    Linked,
    /// A folder under `worktrees/` that is not a git worktree.
    NotGit,
}

/// A worktree of a code project, from `git worktree list` and the `worktrees/` folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeWorktree {
    pub kind: WorktreeKind,
    /// The fox named by the folder (`{fox}-{branch}`); `None` for the main checkout.
    pub fox: Option<String>,
    /// `None` when detached or not a git worktree.
    pub branch: Option<String>,
    pub head: Option<String>,
    pub path: PathBuf,
    /// False when git still lists it but the folder is gone.
    pub exists: bool,
}

impl CodeWorktree {
    /// The branch, else the short HEAD, else the folder name.
    pub fn label(&self) -> String {
        if let Some(branch) = &self.branch {
            return branch.clone();
        }
        if let Some(head) = &self.head {
            return format!("detached {}", &head[..head.len().min(7)]);
        }
        self.path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default()
    }
}

/// Splits `{fox}-{branch}`. A known fox name wins (longest first); otherwise the first `-`.
pub fn split_worktree_dir(dir: &str, foxes: &[String]) -> (Option<String>, String) {
    let mut known: Vec<&String> = foxes.iter().collect();
    known.sort_by_key(|fox| std::cmp::Reverse(fox.len()));
    for fox in known {
        if let Some(branch) = dir.strip_prefix(fox.as_str()).and_then(|rest| rest.strip_prefix('-'))
            && !branch.is_empty()
        {
            return (Some(fox.clone()), branch.to_string());
        }
    }
    match dir.split_once('-') {
        Some((fox, branch)) if !fox.is_empty() && !branch.is_empty() => (Some(fox.to_string()), branch.to_string()),
        _ => (None, dir.to_string()),
    }
}

/// Up to two uppercase letters naming `name`: the first letters of its first two words (split
/// on spaces, `_` and `-`), or the first two letters of a one-word name.
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split([' ', '_', '-']).filter(|word| !word.is_empty()).collect();
    let letters: String = match words.as_slice() {
        [] => String::new(),
        [one] => one.chars().take(2).collect(),
        [first, second, ..] => first.chars().take(1).chain(second.chars().take(1)).collect(),
    };
    letters.to_uppercase()
}

/// Subdirectories of `dir` as `(name, path)`, sorted by name, hidden ones skipped.
pub(crate) fn subdirs(dir: &Path) -> Vec<(String, PathBuf)> {
    list_dir(dir).into_iter().filter(|entry| entry.is_dir).map(|entry| (entry.name, entry.path)).collect()
}

/// `[portrait] file` of a `fox.toml`, if set to a plain file name.
fn read_portrait(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let table: toml::Table = text.parse().ok()?;
    let file = table.get("portrait")?.get("file")?.as_str()?;
    // A plain file name in the fox folder: no `..`, no absolute paths, no subfolders.
    let plain =
        matches!(Path::new(file).components().collect::<Vec<_>>().as_slice(), [std::path::Component::Normal(_)]);
    plain.then(|| file.to_string())
}

/// A top-level string value from a TOML file, if the file reads and parses and has it.
pub(crate) fn read_toml_str(path: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let table: toml::Table = text.parse().ok()?;
    table.get(key)?.as_str().map(str::to_string)
}

#[cfg(test)]
pub(crate) mod fixture {
    use std::fs;
    use std::path::Path;

    use tempfile::TempDir;

    pub fn write(root: &Path, rel: &str, contents: &str) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    pub fn mkdir(root: &Path, rel: &str) {
        fs::create_dir_all(root.join(rel)).unwrap();
    }

    pub const KS: &str = "globes/mina/companies/kitsune_studio";

    /// A small `~/loomfox`: one globe, two companies (one without `company.toml`), foxes,
    /// projects and worktrees, and skills and memories at all three levels.
    pub fn loomfox() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let globe = "globes/mina";
        write(root, &format!("{globe}/globe.toml"), "account = \"mina\"\n");
        write(root, &format!("{globe}/skills/review/SKILL.md"), "globe review");
        write(root, &format!("{globe}/skills/deploy/SKILL.md"), "globe deploy");
        write(root, &format!("{globe}/memories/MEMORY.md"), "globe memory");
        write(root, &format!("{KS}/company.toml"), "name = \"Kitsune Studio\"\nmission = \"\"\n");
        write(root, &format!("{KS}/skills/review/SKILL.md"), "company review");
        write(root, &format!("{KS}/skills/style.md"), "company style");
        write(root, &format!("{KS}/memories/MEMORY.md"), "company memory");
        write(root, &format!("{KS}/foxes/ren/fox.toml"), "name = \"ren\"\nrole = \"backend\"\n");
        write(root, &format!("{KS}/foxes/ren/skills/review/SKILL.md"), "fox review");
        write(root, &format!("{KS}/foxes/ren/memories/MEMORY.md"), "fox memory");
        write(root, &format!("{KS}/foxes/sly-fox/fox.toml"), "name = \"sly-fox\"\nrole = \"\"\n");
        write(root, &format!("{KS}/projects/booking/project.toml"), "name = \"booking\"\nkind = \"code\"\n");
        mkdir(root, &format!("{KS}/projects/booking/repo"));
        mkdir(root, &format!("{KS}/projects/booking/worktrees/ren-fix-auth"));
        mkdir(root, &format!("{KS}/projects/booking/worktrees/sly-fox-landing"));
        mkdir(root, &format!("{KS}/projects/booking/worktrees/stranger-feature"));
        write(root, &format!("{KS}/projects/booking/sessions/2026-12-03-0900.jsonl"), "{}\n");
        write(root, &format!("{KS}/projects/booking/.DS_Store"), "");
        // A company with nothing but a folder: no company.toml, no foxes, no projects.
        mkdir(root, "globes/mina/companies/bare");
        dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_rejects_missing_root_and_empty_root_has_no_globes() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Loomfox::open(dir.path().join("nope")).is_err());
        assert!(Loomfox::open(dir.path()).unwrap().globes().is_empty());
    }

    #[test]
    fn walks_globes_companies_projects_worktrees() {
        let dir = fixture::loomfox();
        let loomfox = Loomfox::open(dir.path()).unwrap();

        let globes = loomfox.globes();
        assert_eq!(globes.len(), 1);
        assert_eq!(globes[0].account, "mina");

        let companies = globes[0].companies();
        let names: Vec<&str> = companies.iter().map(|company| company.name.as_str()).collect();
        // Sorted by folder name; `bare` has no company.toml and falls back to its folder name.
        assert_eq!(names, ["bare", "Kitsune Studio"]);
        assert_eq!(companies[1].initials(), "KS");
        assert!(companies[0].projects().is_empty());
        assert!(companies[0].foxes().is_empty());

        let ks = &companies[1];
        let foxes: Vec<String> = ks.foxes().into_iter().map(|fox| fox.id).collect();
        assert_eq!(foxes, ["ren", "sly-fox"]);
        assert_eq!(ks.foxes()[0].role.as_deref(), Some("backend"));
        assert_eq!(ks.foxes()[1].role, None);

        let projects = ks.projects();
        assert_eq!(projects.len(), 1);
        let booking = &projects[0];
        assert_eq!(booking.kind, project::ProjectKind::Code);
        assert!(booking.repo().is_some());
        assert_eq!(booking.sessions().len(), 1);

        let worktrees = booking.worktrees(&foxes);
        let split: Vec<(Option<&str>, &str)> =
            worktrees.iter().map(|tree| (tree.fox.as_deref(), tree.branch.as_str())).collect();
        assert_eq!(split, [(Some("ren"), "fix-auth"), (Some("sly-fox"), "landing"), (Some("stranger"), "feature")]);
    }

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[test]
    fn fox_folders_are_created_per_project_and_fox() {
        let project_dir = crate::git::tests::project_with_repo();
        let project = Project::open(project_dir.path());
        let foxes = vec!["ren".to_string(), "sly-fox".to_string(), "sly".to_string()];
        assert_eq!(project.fox_folder("ren", &foxes), None);

        // New: branch `ren` from the current branch, in worktrees/ren.
        let ren = project.ensure_fox_folder("ren", &foxes).unwrap();
        assert_eq!(ren, project.path.join("worktrees/ren"));
        assert_eq!(git_in(&ren, &["rev-parse", "--abbrev-ref", "HEAD"]), "ren");
        // Again: the same folder, nothing new.
        assert_eq!(project.ensure_fox_folder("ren", &foxes).unwrap(), ren);

        // A `sly-fox` name with `-` gets its own folder, not `sly`'s.
        let sly_fox = project.ensure_fox_folder("sly-fox", &foxes).unwrap();
        assert_eq!(sly_fox, project.path.join("worktrees/sly-fox"));
        assert_eq!(project.fox_folder("sly", &foxes), None);

        // The branch exists but has no folder (deleted by hand): checked out again, as is.
        std::fs::remove_dir_all(&ren).unwrap();
        assert_eq!(project.ensure_fox_folder("ren", &foxes).unwrap(), ren);
        assert_eq!(git_in(&ren, &["rev-parse", "--abbrev-ref", "HEAD"]), "ren");
    }

    #[test]
    fn legacy_fox_folders_are_picked_up() {
        let project_dir = crate::git::tests::project_with_repo();
        let project = Project::open(project_dir.path());
        let foxes = vec!["ren".to_string(), "sly-fox".to_string(), "sly".to_string()];
        fixture::mkdir(&project.path, "worktrees/ren-zeta");
        fixture::mkdir(&project.path, "worktrees/ren-alpha");
        fixture::mkdir(&project.path, "worktrees/sly-fox-landing");
        // First by name wins.
        assert_eq!(project.fox_folder("ren", &foxes), Some(project.path.join("worktrees/ren-alpha")));
        assert_eq!(project.fox_folder("sly-fox", &foxes), Some(project.path.join("worktrees/sly-fox-landing")));
        assert_eq!(project.fox_folder("sly", &foxes), None);
        // `worktrees/{fox}` beats the legacy shape.
        fixture::mkdir(&project.path, "worktrees/ren");
        assert_eq!(project.fox_folder("ren", &foxes), Some(project.path.join("worktrees/ren")));
    }

    #[test]
    fn a_fox_slash_branch_blocks_the_fox_branch() {
        let project_dir = crate::git::tests::project_with_repo();
        let project = Project::open(project_dir.path());
        git_in(&project.path.join("repo"), &["branch", "kit/booking-calendar"]);
        let error = project.ensure_fox_folder("kit", &["kit".to_string()]).unwrap_err();
        assert!(error.contains("kit"), "{error}");
        assert!(!project.path.join("worktrees/kit").exists());
    }

    #[test]
    fn code_worktrees_from_git_and_the_folder() {
        let project_dir = crate::git::tests::project_with_repo();
        let project = Project::open(project_dir.path());
        let foxes = vec!["ren".to_string(), "sly-fox".to_string()];

        // Just the main checkout.
        let trees = project.code_worktrees(&foxes).unwrap();
        assert_eq!(trees.len(), 1);
        assert_eq!((trees[0].kind, trees[0].branch.as_deref()), (WorktreeKind::Main, Some("main")));

        crate::git::add_worktree(&project.path, Some("sly-fox"), "sly-fox/landing", "main").unwrap();
        fixture::mkdir(&project.path, "worktrees/ren-stray");
        let trees = project.code_worktrees(&foxes).unwrap();
        let summary: Vec<(WorktreeKind, Option<&str>, String)> =
            trees.iter().map(|tree| (tree.kind, tree.fox.as_deref(), tree.label())).collect();
        assert_eq!(
            summary,
            [
                (WorktreeKind::Main, None, "main".to_string()),
                (WorktreeKind::Linked, Some("sly-fox"), "sly-fox/landing".to_string()),
                (WorktreeKind::NotGit, Some("ren"), "ren-stray".to_string()),
            ]
        );
        assert!(trees.iter().all(|tree| tree.exists));
    }

    #[test]
    fn projects_without_a_repo_have_no_code_worktrees() {
        let dir = fixture::loomfox();
        let project = Project::open(dir.path().join("nowhere"));
        assert_eq!(project.code_worktrees(&[]).unwrap(), Vec::new());
    }

    #[test]
    fn split_worktree_dir_prefers_known_foxes() {
        let foxes = vec!["sly".to_string(), "sly-fox".to_string()];
        assert_eq!(split_worktree_dir("sly-fox-main", &foxes), (Some("sly-fox".into()), "main".into()));
        assert_eq!(split_worktree_dir("sly-main", &foxes), (Some("sly".into()), "main".into()));
        assert_eq!(split_worktree_dir("ren-a-b", &[]), (Some("ren".into()), "a-b".into()));
        assert_eq!(split_worktree_dir("loose", &[]), (None, "loose".into()));
    }

    #[test]
    fn initials_from_names() {
        assert_eq!(initials("Kitsune Studio"), "KS");
        assert_eq!(initials("test_company"), "TC");
        assert_eq!(initials("den-labs"), "DL");
        assert_eq!(initials("orca"), "OR");
        assert_eq!(initials(""), "");
    }
}

#[cfg(test)]
mod testenv {
    #[test]
    fn tests_never_use_your_home_folder() {
        loomfox_testenv::assert_temporary([
            crate::platform::home().map(std::path::PathBuf::from),
            crate::platform::state_dir(),
            crate::platform::trusted_state_dir(),
            crate::Loomfox::default_root(),
            crate::skills::home(),
            crate::git::state_file("launch-dirs.json"),
        ]);
    }
}
