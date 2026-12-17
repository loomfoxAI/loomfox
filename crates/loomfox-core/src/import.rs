//! Bringing the projects you already have into a company, many at once: the git repos in a folder
//! of yours ([`scan_folders`]), or what another coding app knows ([`Importer`]: Claude Code,
//! Cursor, Orca, Paseo, Conductor). Everything here only reads: the other app's files are never
//! written, moved or locked (Orca's database is read from a copy), and only metadata is read
//! (folders, branches, conversation ids and times), never what a conversation says.
//!
//! [`import`] links each picked folder where it is, as [`project::create_project`] does with an
//! existing folder, and keeps the agent sessions that came with it in the project's
//! `imported.toml`: they wait in Code mode as Idle (or Done) rows until you open one, which
//! resumes the agent's own conversation (`claude --resume <id>`). Nothing starts by itself.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::platform::RealPath;
use crate::project::{self, NewProject, ProjectKind, Source};

/// Claude Code conversations brought per folder: the newest few.
const SESSIONS_PER_PROJECT: usize = 5;
/// …and only those used in the last two weeks.
const RECENT_SECS: u64 = 14 * 24 * 60 * 60;
/// Lines read from a Claude Code transcript looking for its folder and id.
const HEAD_LINES: usize = 400;

/// Where the importers look: the home folder, and the folder apps are installed in.
#[derive(Clone, Debug)]
pub struct Roots {
    pub home: PathBuf,
    pub apps: PathBuf,
    /// Temporary folders: what ran there is no one's project.
    pub temp: Vec<PathBuf>,
}

impl Roots {
    /// This user's: `~` and `/Applications`.
    pub fn real() -> Option<Self> {
        let home = crate::platform::home().filter(|home| !home.is_empty()).map(PathBuf::from)?;
        let temp = ["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"].into_iter().map(PathBuf::from).chain([std::env::temp_dir()]).collect();
        Some(Self { home, apps: PathBuf::from("/Applications"), temp })
    }

    fn support(&self, app: &str) -> PathBuf {
        self.home.join("Library/Application Support").join(app)
    }
}

/// An agent session found with a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundSession {
    /// `claude` or `codex`.
    pub agent: String,
    /// The agent's own conversation id, what its resume flag takes.
    pub conversation: String,
    /// The folder it ran in: it resumes there.
    pub cwd: PathBuf,
    /// It had finished: it comes in as Done.
    pub done: bool,
    /// When it was last used (seconds since 1970), when known.
    #[serde(default)]
    pub last: u64,
}

/// A folder that can become a project.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FoundProject {
    pub path: PathBuf,
    /// The folder's name, or the name the app gave it.
    pub name: String,
    /// A git repository's top folder (else a plain folder).
    pub repo: bool,
    /// The branch its checkout is on.
    pub branch: Option<String>,
    /// Its other worktrees, by branch (or folder) name.
    pub worktrees: Vec<String>,
    /// Sessions that can come with it.
    pub sessions: Vec<FoundSession>,
    /// How many conversations the app has there (Claude Code), whether or not they come.
    pub conversations: usize,
    /// When the app last used it (seconds since 1970).
    pub last: Option<u64>,
}

impl FoundProject {
    fn at(path: PathBuf, name: Option<String>) -> Self {
        let repo = path.join(".git").exists();
        let name = name.filter(|name| !name.trim().is_empty()).unwrap_or_else(|| folder_name(&path));
        Self {
            branch: repo.then(|| head_branch(&path)).flatten(),
            worktrees: if repo { worktree_branches(&path) } else { Vec::new() },
            path,
            name,
            repo,
            sessions: Vec::new(),
            conversations: 0,
            last: None,
        }
    }
}

/// What an app has.
#[derive(Clone, Debug, PartialEq)]
pub enum Scan {
    /// The app isn't on this Mac.
    NotFound,
    /// Its projects, and a line about what couldn't be read.
    Found { projects: Vec<FoundProject>, note: Option<String> },
}

impl Scan {
    pub fn projects(&self) -> &[FoundProject] {
        match self {
            Scan::NotFound => &[],
            Scan::Found { projects, .. } => projects,
        }
    }
}

/// Reads what another coding app knows, without changing it.
pub trait Importer {
    /// For the command line: `claude-code`, `cursor`, `orca`, `paseo`, `conductor`.
    fn id(&self) -> &'static str;
    /// As people know it: "Claude Code".
    fn name(&self) -> &'static str;
    fn scan(&self, roots: &Roots) -> Result<Scan, String>;
}

/// Every importer, in the order the sheet lists them.
pub fn importers() -> Vec<Box<dyn Importer + Send + Sync>> {
    vec![Box::new(Orca), Box::new(Paseo), Box::new(ClaudeCode), Box::new(Cursor), Box::new(Conductor)]
}

/// The importer called `id` (or its name, any case).
pub fn importer(id: &str) -> Option<Box<dyn Importer + Send + Sync>> {
    importers().into_iter().find(|importer| importer.id() == id || importer.name().eq_ignore_ascii_case(id))
}

fn folder_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

fn mtime(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).and_then(|meta| meta.modified()).ok()?;
    modified.duration_since(UNIX_EPOCH).ok().map(|since| since.as_secs())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_secs()).unwrap_or_default()
}

/// The git folder of a checkout: `.git`, or where a worktree's `.git` file points.
fn git_dir(checkout: &Path) -> Option<PathBuf> {
    let dot = checkout.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let dir = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    Some(if dir.is_absolute() { dir } else { checkout.join(dir) })
}

/// The branch `HEAD` names, read from the files (no git run).
fn head_branch(checkout: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir(checkout)?.join("HEAD")).ok()?;
    head.trim().strip_prefix("ref: refs/heads/").map(str::to_string)
}

/// A repository's linked worktrees, by the branch each is on (else its folder's name).
fn worktree_branches(repo: &Path) -> Vec<String> {
    let Some(dir) = git_dir(repo) else { return Vec::new() };
    let mut names: Vec<String> = crate::subdirs(&dir.join("worktrees"))
        .into_iter()
        .map(|(name, path)| {
            std::fs::read_to_string(path.join("HEAD"))
                .ok()
                .and_then(|head| head.trim().strip_prefix("ref: refs/heads/").map(str::to_string))
                .unwrap_or(name)
        })
        .collect();
    names.sort();
    names
}

/// The project a folder an agent ran in belongs to: its repository's main checkout (also from
/// one of its linked worktrees), else the folder itself.
fn project_folder(cwd: &Path) -> PathBuf {
    let Some(top) = crate::git::top_level(cwd) else { return cwd.to_path_buf() };
    // A linked worktree's `.git` names `<main>/.git/worktrees/<name>`.
    let main = top.join(".git").is_file().then(|| git_dir(&top)).flatten().and_then(|dir| {
        let main = dir.parent()?.parent()?.parent()?.to_path_buf();
        main.join(".git").is_dir().then_some(main)
    });
    let folder = main.unwrap_or(top);
    folder.real_path().unwrap_or(folder)
}

/// Folders an app may have run in that are no one's project: temporary ones, the home folder
/// itself, and Loomfox's own.
fn passing(path: &Path, roots: &Roots) -> bool {
    // A folder in your home folder is never a temporary one (even when home is under /tmp).
    let temp = !path.starts_with(&roots.home) && roots.temp.iter().any(|temp| path.starts_with(temp));
    path == roots.home || path.starts_with(roots.home.join("loomfox")) || temp
}

/// The git repositories in `dir` (and one level down), and its other folders as plain folder
/// projects, by name. Hidden folders are left out.
pub fn scan_folders(dir: &Path) -> Vec<FoundProject> {
    let mut found = Vec::new();
    for (name, path) in crate::subdirs(dir) {
        if name.starts_with('.') {
            continue;
        }
        if path.join(".git").exists() {
            found.push(FoundProject::at(path, None));
            continue;
        }
        let inside: Vec<PathBuf> = crate::subdirs(&path)
            .into_iter()
            .filter(|(name, sub)| !name.starts_with('.') && sub.join(".git").exists())
            .map(|(_, sub)| sub)
            .collect();
        if inside.is_empty() {
            found.push(FoundProject::at(path, None));
        } else {
            found.extend(inside.into_iter().map(|sub| FoundProject::at(sub, None)));
        }
    }
    found.sort_by_key(|project| (!project.repo, project.name.to_lowercase()));
    found
}

// Claude Code.

/// Claude Code: the folders it ran in (`~/.claude/projects/*/*.jsonl`, the folder and id read
/// from each transcript's first lines), with their recent conversations.
pub struct ClaudeCode;

/// The folder and conversation id in a Claude Code transcript's first lines.
fn transcript_head(file: &Path) -> Option<(PathBuf, String)> {
    #[derive(Deserialize)]
    struct Line {
        cwd: Option<String>,
        #[serde(rename = "sessionId")]
        session_id: Option<String>,
    }
    let reader = BufReader::new(std::fs::File::open(file).ok()?);
    for line in reader.lines().take(HEAD_LINES) {
        let line = line.ok()?;
        if !line.contains("\"cwd\"") {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Line>(&line) else { continue };
        if let (Some(cwd), Some(id)) = (parsed.cwd.filter(|cwd| !cwd.is_empty()), parsed.session_id) {
            return Some((PathBuf::from(cwd), id));
        }
    }
    None
}

impl Importer for ClaudeCode {
    fn id(&self) -> &'static str {
        "claude-code"
    }

    fn name(&self) -> &'static str {
        "Claude Code"
    }

    fn scan(&self, roots: &Roots) -> Result<Scan, String> {
        let root = roots.home.join(".claude/projects");
        if !root.is_dir() {
            return Ok(Scan::NotFound);
        }
        let mut by_folder: BTreeMap<PathBuf, Vec<FoundSession>> = BTreeMap::new();
        for (_, dir) in crate::subdirs(&root) {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.filter_map(Result::ok) {
                let file = entry.path();
                if file.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                    continue;
                }
                let Some((cwd, id)) = transcript_head(&file) else { continue };
                if !cwd.is_dir() || passing(&cwd, roots) || !crate::agents::valid_conversation_id(&id) {
                    continue;
                }
                let session = FoundSession { agent: "claude".into(), conversation: id, last: mtime(&file).unwrap_or_default(), cwd: cwd.clone(), done: false };
                by_folder.entry(project_folder(&cwd)).or_default().push(session);
            }
        }
        let cutoff = now().saturating_sub(RECENT_SECS);
        let mut projects: Vec<FoundProject> = by_folder
            .into_iter()
            .filter(|(folder, _)| !passing(folder, roots))
            .map(|(folder, mut sessions)| {
                sessions.sort_by_key(|session| std::cmp::Reverse(session.last));
                sessions.dedup_by(|a, b| a.conversation == b.conversation);
                let mut project = FoundProject::at(folder, None);
                project.conversations = sessions.len();
                project.last = sessions.first().map(|session| session.last);
                project.sessions = sessions.into_iter().filter(|session| session.last >= cutoff).take(SESSIONS_PER_PROJECT).collect();
                project
            })
            .collect();
        projects.sort_by_key(|project| std::cmp::Reverse(project.last));
        Ok(Scan::Found { projects, note: None })
    }
}

// Cursor.

/// Cursor: the folders it opened (`workspaceStorage/*/workspace.json`), newest first. Folders
/// only: its chats stay in Cursor.
pub struct Cursor;

impl Importer for Cursor {
    fn id(&self) -> &'static str {
        "cursor"
    }

    fn name(&self) -> &'static str {
        "Cursor"
    }

    fn scan(&self, roots: &Roots) -> Result<Scan, String> {
        let base = roots.support("Cursor");
        if !base.is_dir() {
            return Ok(Scan::NotFound);
        }
        #[derive(Deserialize)]
        struct Workspace {
            folder: Option<String>,
        }
        let mut newest: HashMap<PathBuf, u64> = HashMap::new();
        for (_, dir) in crate::subdirs(&base.join("User/workspaceStorage")) {
            let Some(text) = crate::read_regular(&dir.join("workspace.json")) else { continue };
            let Ok(Workspace { folder: Some(folder) }) = serde_json::from_str(&text) else { continue };
            let Some(path) = url::Url::parse(&folder).ok().filter(|url| url.scheme() == "file").and_then(|url| url.to_file_path().ok()) else {
                continue;
            };
            if !path.is_dir() || passing(&path, roots) {
                continue;
            }
            let when = mtime(&dir.join("state.vscdb")).or_else(|| mtime(&dir)).unwrap_or_default();
            let seen = newest.entry(path).or_default();
            *seen = (*seen).max(when);
        }
        let mut projects: Vec<FoundProject> = newest
            .into_iter()
            .map(|(path, when)| {
                let mut project = FoundProject::at(path, None);
                project.last = Some(when);
                project
            })
            .collect();
        projects.sort_by_key(|project| std::cmp::Reverse(project.last));
        Ok(Scan::Found { projects, note: None })
    }
}

// Orca.

/// Orca: its repos, their worktrees and its agent sessions, from its profile state (SQLite, read
/// from a copy so Orca's own files are never opened for writing or locked).
pub struct Orca;

#[derive(Deserialize)]
struct OrcaRepo {
    id: String,
    path: String,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct OrcaWorkspace {
    #[serde(rename = "sleepingAgentSessionsByPaneKey", default)]
    sleeping: HashMap<String, OrcaSession>,
}

#[derive(Deserialize)]
struct OrcaSession {
    agent: Option<String>,
    state: Option<String>,
    #[serde(rename = "worktreeId")]
    worktree: Option<String>,
    #[serde(rename = "providerSession")]
    provider: Option<OrcaProvider>,
    #[serde(rename = "updatedAt")]
    updated: Option<u64>,
}

#[derive(Deserialize)]
struct OrcaProvider {
    id: Option<String>,
    cwd: Option<String>,
}

/// Orca's documents by domain, from a copy of `profile-state.db` (with its `-wal` and `-shm`).
fn orca_documents(db: &Path, domains: &[&str]) -> Result<HashMap<String, String>, String> {
    let copy = tempfile::tempdir().map_err(|error| error.to_string())?;
    for suffix in ["", "-wal", "-shm"] {
        let from = PathBuf::from(format!("{}{suffix}", db.display()));
        if from.is_file() {
            std::fs::copy(&from, copy.path().join(format!("state.db{suffix}"))).map_err(|error| format!("{}: {error}", from.display()))?;
        }
    }
    let connection = rusqlite::Connection::open(copy.path().join("state.db")).map_err(|error| error.to_string())?;
    let mut out = HashMap::new();
    let mut statement =
        connection.prepare("select payload from profile_state_documents where domain = ?1").map_err(|error| error.to_string())?;
    for domain in domains {
        if let Ok(payload) = statement.query_row([domain], |row| row.get::<_, String>(0)) {
            out.insert(domain.to_string(), payload);
        }
    }
    Ok(out)
}

/// Orca's projects from its documents: `repos`, `worktreeMeta` (keyed `repoId::path`) and the
/// sessions in `workspaceSession`. Returns them and how many sessions were of an agent Loomfox
/// can't resume.
fn orca_projects(docs: &HashMap<String, String>, roots: &Roots) -> (Vec<FoundProject>, usize) {
    let repos: Vec<OrcaRepo> = docs.get("repos").and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
    let worktrees: HashMap<String, serde::de::IgnoredAny> =
        docs.get("worktreeMeta").and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
    let sleeping = docs
        .get("workspaceSession")
        .and_then(|text| serde_json::from_str::<OrcaWorkspace>(text).ok())
        .map(|workspace| workspace.sleeping)
        .unwrap_or_default();
    let mut skipped = 0;
    let mut projects = Vec::new();
    for repo in repos {
        let path = PathBuf::from(&repo.path);
        if !path.is_dir() || passing(&path, roots) {
            continue;
        }
        let mut project = FoundProject::at(path.clone(), repo.display_name.clone());
        // Orca's worktrees of this repo that are still there (with git's own as well).
        for key in worktrees.keys() {
            let Some((id, folder)) = key.split_once("::") else { continue };
            let folder = PathBuf::from(folder);
            if id != repo.id || folder == path || !folder.is_dir() {
                continue;
            }
            let name = head_branch(&folder).unwrap_or_else(|| folder_name(&folder));
            if !project.worktrees.contains(&name) {
                project.worktrees.push(name);
            }
        }
        project.worktrees.sort();
        for session in sleeping.values() {
            let Some((id, folder)) = session.worktree.as_deref().and_then(|key| key.split_once("::")) else { continue };
            if id != repo.id {
                continue;
            }
            let agent = match session.agent.as_deref() {
                Some("claude") => "claude",
                Some("codex") => "codex",
                _ => {
                    skipped += 1;
                    continue;
                },
            };
            let Some(provider) = &session.provider else { continue };
            let Some(conversation) = provider.id.clone().filter(|id| crate::agents::valid_conversation_id(id)) else { continue };
            let cwd = provider.cwd.clone().map(PathBuf::from).unwrap_or_else(|| PathBuf::from(folder));
            if !cwd.is_dir() || project.sessions.iter().any(|known| known.conversation == conversation) {
                continue;
            }
            project.sessions.push(FoundSession {
                agent: agent.into(),
                conversation,
                cwd,
                done: session.state.as_deref() == Some("done"),
                last: session.updated.map(|ms| ms / 1000).unwrap_or_default(),
            });
        }
        project.sessions.sort_by_key(|session| (session.done, std::cmp::Reverse(session.last)));
        project.last = project.sessions.iter().map(|session| session.last).max();
        projects.push(project);
    }
    projects.sort_by_key(|project| project.name.to_lowercase());
    (projects, skipped)
}

impl Importer for Orca {
    fn id(&self) -> &'static str {
        "orca"
    }

    fn name(&self) -> &'static str {
        "Orca"
    }

    fn scan(&self, roots: &Roots) -> Result<Scan, String> {
        let base = roots.support("orca");
        if !base.is_dir() {
            return Ok(Scan::NotFound);
        }
        let mut projects: Vec<FoundProject> = Vec::new();
        let mut skipped = 0;
        let mut read_any = false;
        for (_, profile) in crate::subdirs(&base.join("profiles")) {
            let db = profile.join("profile-state.db");
            if !db.is_file() {
                continue;
            }
            let docs = orca_documents(&db, &["repos", "worktreeMeta", "workspaceSession"])?;
            read_any = true;
            let (found, other) = orca_projects(&docs, roots);
            skipped += other;
            for project in found {
                if !projects.iter().any(|known| known.path == project.path) {
                    projects.push(project);
                }
            }
        }
        if !read_any {
            return Ok(Scan::Found { projects, note: Some("Loomfox couldn't find Orca’s project list.".into()) });
        }
        let note = (skipped > 0).then(|| {
            let sessions = if skipped == 1 { "session" } else { "sessions" };
            format!("{skipped} {sessions} of agents Loomfox doesn’t run stay in Orca.")
        });
        Ok(Scan::Found { projects, note })
    }
}

// Paseo and Conductor: found or not; their formats aren't read yet.

fn found_only(name: &str, places: &[PathBuf]) -> Scan {
    if places.iter().any(|place| place.exists()) {
        Scan::Found {
            projects: Vec::new(),
            note: Some(format!("{name} is on this Mac, but Loomfox can’t read its projects yet. Add their folders with Folders on this Mac.")),
        }
    } else {
        Scan::NotFound
    }
}

/// Paseo: found or not found (where it keeps its projects isn't read yet).
pub struct Paseo;

impl Importer for Paseo {
    fn id(&self) -> &'static str {
        "paseo"
    }

    fn name(&self) -> &'static str {
        "Paseo"
    }

    fn scan(&self, roots: &Roots) -> Result<Scan, String> {
        Ok(found_only("Paseo", &[roots.home.join(".paseo"), roots.support("Paseo"), roots.apps.join("Paseo.app")]))
    }
}

/// Conductor: found or not found (where it keeps its workspaces isn't read yet).
pub struct Conductor;

impl Importer for Conductor {
    fn id(&self) -> &'static str {
        "conductor"
    }

    fn name(&self) -> &'static str {
        "Conductor"
    }

    fn scan(&self, roots: &Roots) -> Result<Scan, String> {
        Ok(found_only(
            "Conductor",
            &[roots.support("com.conductor.app"), roots.apps.join("Conductor.app"), roots.home.join("conductor/workspaces")],
        ))
    }
}

// Importing.

/// A project an import made.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Imported {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub worktrees: usize,
    /// Sessions waiting in Code mode.
    pub sessions: usize,
}

/// What [`import`] did with each picked folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Outcome {
    pub imported: Vec<Imported>,
    /// Folders that already were projects: (folder, the project's name).
    pub already: Vec<(PathBuf, String)>,
    /// Folders that couldn't be added, and why.
    pub failed: Vec<(PathBuf, String)>,
}

/// The project already linked to `folder`, by name, if any.
pub fn already(company: &Path, folder: &Path) -> Option<String> {
    project::linked_to(company, folder).map(|project| project.name)
}

/// Links each of `picked` as a project of `company`, where it is (hooks off), named for it
/// (" 2" when taken); with `sessions`, its sessions wait in Code mode ([`waiting`]). A folder
/// that already is a project is skipped.
pub fn import(company: &Path, picked: &[FoundProject], sessions: bool, from: &str) -> Outcome {
    let mut outcome = Outcome::default();
    for found in picked {
        if let Some(name) = already(company, &found.path) {
            outcome.already.push((found.path.clone(), name));
            continue;
        }
        let top = crate::git::top_level(&found.path).and_then(|top| top.real_path().ok());
        let kind = if top.is_some() && top == found.path.real_path().ok() { ProjectKind::Code } else { ProjectKind::Folder };
        let name = project::free_name(&found.name, &project::listed(company));
        let new = NewProject { name, kind, source: Source::Existing(found.path.clone()), lead: None, trust_hooks: false };
        match project::create_project(company, &new, &mut |_| {}) {
            Ok(made) => {
                let mut waiting_now = 0;
                if sessions && !found.sessions.is_empty() {
                    match add_waiting(&made.path, &found.sessions, from) {
                        Ok(count) => waiting_now = count,
                        Err(error) => outcome.failed.push((found.path.clone(), format!("Its sessions didn’t come: {error}"))),
                    }
                }
                outcome.imported.push(Imported {
                    id: made.id,
                    name: made.name,
                    path: found.path.clone(),
                    worktrees: found.worktrees.len(),
                    sessions: waiting_now,
                });
            },
            Err(error) => outcome.failed.push((found.path.clone(), error)),
        }
    }
    outcome
}

/// A session brought from another app, waiting in Code mode until it is opened or closed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    pub agent: String,
    pub conversation: String,
    pub cwd: PathBuf,
    /// The app it came from.
    pub from: String,
    #[serde(default)]
    pub done: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct WaitingFile {
    #[serde(default)]
    session: Vec<Waiting>,
}

const WAITING_FILE: &str = "imported.toml";

/// The sessions brought into the project at `project_dir` that wait to be opened.
pub fn waiting(project_dir: &Path) -> Vec<Waiting> {
    crate::read_regular(&project_dir.join(WAITING_FILE))
        .and_then(|text| toml::from_str::<WaitingFile>(&text).ok())
        .map(|file| file.session)
        .unwrap_or_default()
}

fn save_waiting(project_dir: &Path, sessions: Vec<Waiting>) -> Result<(), String> {
    let path = project_dir.join(WAITING_FILE);
    if sessions.is_empty() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        };
    }
    let text = toml::to_string(&WaitingFile { session: sessions }).map_err(|error| error.to_string())?;
    crate::write_atomic(&path, text.as_bytes()).map_err(|error| error.to_string())
}

/// Adds `found` to the project's waiting sessions (those it already has are kept once); returns
/// how many it has now.
fn add_waiting(project_dir: &Path, found: &[FoundSession], from: &str) -> Result<usize, String> {
    let mut sessions = waiting(project_dir);
    for session in found {
        if !sessions.iter().any(|known| known.conversation == session.conversation) {
            sessions.push(Waiting {
                agent: session.agent.clone(),
                conversation: session.conversation.clone(),
                cwd: session.cwd.clone(),
                from: from.to_string(),
                done: session.done,
            });
        }
    }
    let count = sessions.len();
    save_waiting(project_dir, sessions)?;
    Ok(count)
}

/// The waiting session with conversation `id` was opened (it is a real session now) or closed:
/// it waits no more.
pub fn forget(project_dir: &Path, conversation: &str) -> Result<(), String> {
    let mut sessions = waiting(project_dir);
    sessions.retain(|session| session.conversation != conversation);
    save_waiting(project_dir, sessions)
}

/// Undoes an import right after it: each project's waiting sessions go, then its link
/// ([`project::undo_add`]). The folders themselves, and the other app, are never touched.
pub fn undo(company: &Path, ids: &[String]) -> Result<(), String> {
    let mut problems = Vec::new();
    for id in ids {
        let dir = company.join("projects").join(id);
        if let Err(error) = save_waiting(&dir, Vec::new()).and_then(|()| project::undo_add(company, id)) {
            problems.push(error);
        }
    }
    if problems.is_empty() { Ok(()) } else { Err(problems.join(" ")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID_A: &str = "47ce54bd-0000-4000-8000-000000000001";
    const ID_B: &str = "47ce54bd-0000-4000-8000-000000000002";
    const ID_C: &str = "47ce54bd-0000-4000-8000-000000000003";

    fn repo(path: &Path, branch: &str) {
        std::fs::create_dir_all(path).unwrap();
        crate::git::tests::run(path, &["init", "-q", "-b", branch]);
    }

    fn roots(dir: &Path) -> Roots {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        Roots { home, apps: dir.join("Applications"), temp: vec![dir.join("tmp")] }
    }

    #[test]
    fn a_folder_scan_finds_repos_one_level_down_and_plain_folders() {
        let dir = tempfile::tempdir().unwrap();
        let code = dir.path().join("code");
        repo(&code.join("kitsune-booking"), "main");
        repo(&code.join("clients/clinic-portal"), "develop");
        std::fs::create_dir_all(code.join("notes")).unwrap();
        std::fs::create_dir_all(code.join(".cache")).unwrap();
        // A linked worktree of kitsune-booking, as git keeps it.
        let worktrees = code.join("kitsune-booking/.git/worktrees/fern");
        std::fs::create_dir_all(&worktrees).unwrap();
        std::fs::write(worktrees.join("HEAD"), "ref: refs/heads/fern/booking-form\n").unwrap();
        let found = scan_folders(&code);
        let names: Vec<(&str, bool)> = found.iter().map(|project| (project.name.as_str(), project.repo)).collect();
        assert_eq!(names, [("clinic-portal", true), ("kitsune-booking", true), ("notes", false)]);
        assert_eq!(found[0].branch.as_deref(), Some("develop"));
        assert_eq!(found[1].worktrees, ["fern/booking-form"]);
    }

    fn transcript(dir: &Path, name: &str, cwd: &Path, id: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let file = dir.join(format!("{name}.jsonl"));
        let lines = [
            format!(r#"{{"type":"permission-mode","sessionId":"{id}"}}"#),
            // As JSON, so a Windows path's backslashes are escaped the way Claude Code writes them.
            format!(r#"{{"type":"user","cwd":{},"sessionId":"{id}","message":{{"content":"secret words"}}}}"#, serde_json::to_string(&cwd.display().to_string()).unwrap()),
        ];
        std::fs::write(&file, lines.join("\n")).unwrap();
        file
    }

    #[test]
    fn claude_code_groups_conversations_by_their_repo_and_reads_no_content() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let booking = roots.home.join("code/kitsune-booking");
        repo(&booking, "main");
        std::fs::create_dir_all(booking.join("web")).unwrap();
        let projects = roots.home.join(".claude/projects");
        transcript(&projects.join("-code-kitsune-booking"), ID_A, &booking, ID_A);
        transcript(&projects.join("-code-kitsune-booking-web"), ID_B, &booking.join("web"), ID_B);
        // One in a linked worktree of the repo counts for the repo.
        crate::git::tests::run(&booking, &["commit", "-q", "--allow-empty", "-m", "Start"]);
        let fern = roots.home.join("worktrees/fern");
        crate::git::tests::run(&booking, &["worktree", "add", "-q", "-b", "fern/form", fern.to_str().unwrap()]);
        transcript(&projects.join("-worktrees-fern"), "f", &fern, "47ce54bd-0000-4000-8000-000000000004");
        // Gone, temporary and Loomfox's own folders are left out.
        transcript(&projects.join("-gone"), ID_C, &roots.home.join("gone"), ID_C);
        let temp = roots.temp[0].join("scratch");
        std::fs::create_dir_all(&temp).unwrap();
        transcript(&projects.join("-tmp"), "t", &temp, ID_C);
        std::fs::create_dir_all(roots.home.join("loomfox/x")).unwrap();
        transcript(&projects.join("-loomfox"), "other", &roots.home.join("loomfox/x"), ID_C);
        let Scan::Found { projects, .. } = ClaudeCode.scan(&roots).unwrap() else { panic!("found") };
        assert_eq!(projects.len(), 1);
        let project = &projects[0];
        assert_eq!((project.name.as_str(), project.repo, project.conversations), ("kitsune-booking", true, 3));
        assert_eq!(project.sessions.len(), 3);
        assert_eq!(project.worktrees, ["fern/form"]);
        let web = project.sessions.iter().find(|session| session.conversation == ID_B).unwrap();
        assert_eq!(web.cwd, booking.join("web"), "it resumes in the folder it ran in");
        assert!(!format!("{projects:?}").contains("secret words"));
    }

    #[test]
    fn an_app_that_isnt_there_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        for importer in importers() {
            assert_eq!(importer.scan(&roots).unwrap(), Scan::NotFound, "{}", importer.name());
        }
        std::fs::create_dir_all(roots.apps.join("Conductor.app")).unwrap();
        let Scan::Found { projects, note } = Conductor.scan(&roots).unwrap() else { panic!("found") };
        assert!(projects.is_empty() && note.unwrap().contains("can’t read"));
        assert_eq!(importer("Claude Code").map(|importer| importer.id()), Some("claude-code"));
    }

    #[test]
    fn cursor_lists_the_folders_it_opened_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let storage = roots.support("Cursor").join("User/workspaceStorage");
        let site = roots.home.join("code/storefront v2");
        repo(&site, "main");
        let scratch = roots.home.join("scratch");
        std::fs::create_dir_all(&scratch).unwrap();
        for (hash, folder) in [("a1", &site), ("b2", &scratch), ("c3", &site)] {
            std::fs::create_dir_all(storage.join(hash)).unwrap();
            let url = url::Url::from_directory_path(folder).unwrap();
            std::fs::write(storage.join(hash).join("workspace.json"), format!(r#"{{"folder":"{url}"}}"#)).unwrap();
        }
        std::fs::create_dir_all(storage.join("d4")).unwrap();
        std::fs::write(storage.join("d4/workspace.json"), r#"{"workspace":"file:///x.code-workspace"}"#).unwrap();
        let Scan::Found { projects, .. } = Cursor.scan(&roots).unwrap() else { panic!("found") };
        let mut names: Vec<(&str, bool)> = projects.iter().map(|project| (project.name.as_str(), project.repo)).collect();
        names.sort();
        assert_eq!(names, [("scratch", false), ("storefront v2", true)]);
        assert!(projects.iter().all(|project| project.sessions.is_empty()), "chats stay in Cursor");
    }

    /// An Orca profile database as Orca 1.x keeps it.
    fn orca_db(roots: &Roots, repo_path: &Path, worktree: &Path) -> PathBuf {
        let profile = roots.support("orca").join("profiles/local-default");
        std::fs::create_dir_all(&profile).unwrap();
        let db = profile.join("profile-state.db");
        let connection = rusqlite::Connection::open(&db).unwrap();
        connection.execute_batch("pragma journal_mode=wal; create table profile_state_documents (domain text primary key, payload text);").unwrap();
        let repos = serde_json::json!([{ "id": "r1", "path": repo_path, "displayName": "Kitsune booking", "kind": "git" }]);
        let meta = serde_json::json!({ format!("r1::{}", worktree.display()): { "displayName": "fern" }, format!("r1::{}", repo_path.display()): {} });
        let sessions = serde_json::json!({ "sleepingAgentSessionsByPaneKey": {
            "p1": { "agent": "claude", "state": "working", "worktreeId": format!("r1::{}", worktree.display()), "prompt": "secret words", "providerSession": { "id": ID_A, "key": "k" } },
            "p2": { "agent": "codex", "state": "done", "worktreeId": format!("r1::{}", repo_path.display()), "providerSession": { "id": ID_B, "cwd": repo_path } },
            "p3": { "agent": "grok", "state": "working", "worktreeId": format!("r1::{}", repo_path.display()), "providerSession": { "id": ID_C } }
        }});
        for (domain, payload) in [("repos", repos), ("worktreeMeta", meta), ("workspaceSession", sessions)] {
            connection.execute("insert into profile_state_documents values (?1, ?2)", [domain, &payload.to_string()]).unwrap();
        }
        db
    }

    #[test]
    fn orca_brings_repos_worktrees_and_sessions_from_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let booking = roots.home.join("code/kitsune-booking");
        repo(&booking, "main");
        let fern = roots.home.join("orca/workspaces/fern");
        repo(&fern, "fern/booking-form");
        let db = orca_db(&roots, &booking, &fern);
        let before = std::fs::read(&db).unwrap();
        let Scan::Found { projects, note } = Orca.scan(&roots).unwrap() else { panic!("found") };
        assert_eq!(projects.len(), 1);
        let project = &projects[0];
        assert_eq!(project.name, "Kitsune booking");
        assert_eq!(project.worktrees, ["fern/booking-form"]);
        let sessions: Vec<(&str, bool, &Path)> =
            project.sessions.iter().map(|session| (session.agent.as_str(), session.done, session.cwd.as_path())).collect();
        assert_eq!(sessions, [("claude", false, fern.as_path()), ("codex", true, booking.as_path())]);
        assert!(note.unwrap().contains("1 session"), "grok stays in Orca");
        assert_eq!(std::fs::read(&db).unwrap(), before, "Orca's database is untouched");
        assert!(!format!("{projects:?}").contains("secret words"));
    }

    #[test]
    fn an_import_links_folders_skips_known_ones_and_keeps_sessions_waiting() {
        let (dir, company) = crate::project::tests::company();
        let booking = dir.path().join("code/kitsune-booking");
        repo(&booking, "main");
        let notes = dir.path().join("code/notes");
        std::fs::create_dir_all(&notes).unwrap();
        let mut found = scan_folders(&dir.path().join("code"));
        found[0].sessions = vec![
            FoundSession { agent: "claude".into(), conversation: ID_A.into(), cwd: booking.clone(), done: false, last: 1 },
            FoundSession { agent: "codex".into(), conversation: ID_B.into(), cwd: booking.clone(), done: true, last: 2 },
        ];
        let outcome = import(&company, &found, true, "Orca");
        let made: Vec<(&str, usize)> = outcome.imported.iter().map(|project| (project.name.as_str(), project.sessions)).collect();
        assert_eq!(made, [("kitsune-booking", 2), ("notes", 0)]);
        let listed = project::listed(&company);
        let kinds: Vec<ProjectKind> = listed.iter().map(|project| project.kind).collect();
        assert!(kinds.contains(&ProjectKind::Code) && kinds.contains(&ProjectKind::Folder));
        let booking_project = listed.iter().find(|project| project.name == "kitsune-booking").unwrap();
        let waiting_now = waiting(&booking_project.path);
        assert_eq!(waiting_now.len(), 2);
        assert!(waiting_now[1].done && waiting_now[0].from == "Orca");
        // Again: both are already projects; nothing doubles.
        let again = import(&company, &found, true, "Orca");
        assert!(again.imported.is_empty());
        assert_eq!(again.already.len(), 2);
        // Opened or closed, a session waits no more.
        forget(&booking_project.path, ID_A).unwrap();
        assert_eq!(waiting(&booking_project.path).len(), 1);
        forget(&booking_project.path, ID_B).unwrap();
        assert!(!booking_project.path.join(WAITING_FILE).exists());
        // Without sessions, none wait.
        let (_second_dir, second) = crate::project::tests::company();
        let outcome = import(&second, &found[..1], false, "Orca");
        assert_eq!(outcome.imported[0].sessions, 0);
        assert!(waiting(&project::listed(&second)[0].path).is_empty());
    }

    #[test]
    fn undoing_an_import_drops_its_links_and_waiting_sessions_and_leaves_the_folders() {
        let (dir, company) = crate::project::tests::company();
        let booking = dir.path().join("code/kitsune-booking");
        repo(&booking, "main");
        std::fs::write(booking.join("README.md"), "mine").unwrap();
        let mut found = scan_folders(&dir.path().join("code"));
        found[0].sessions =
            vec![FoundSession { agent: "claude".into(), conversation: ID_A.into(), cwd: booking.clone(), done: false, last: 1 }];
        let outcome = import(&company, &found, true, "Orca");
        let made = &outcome.imported[0];
        let project_dir = company.join("projects").join(&made.id);
        assert_eq!(waiting(&project_dir).len(), 1);
        // A shell opened on it meanwhile leaves a session record.
        std::fs::create_dir_all(project_dir.join("sessions")).unwrap();
        std::fs::write(project_dir.join("sessions/shell.toml"), "").unwrap();
        undo(&company, std::slice::from_ref(&made.id)).unwrap();
        assert!(waiting(&project_dir).is_empty(), "no session waits any more");
        assert!(project::listed(&company).is_empty(), "the link is gone");
        assert_eq!(std::fs::read_to_string(booking.join("README.md")).unwrap(), "mine", "the folder is untouched");
        assert!(booking.join(".git").is_dir());
        // The folder can be imported again.
        assert_eq!(import(&company, &found, true, "Orca").imported.len(), 1);
    }
}
