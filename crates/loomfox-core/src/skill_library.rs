//! A company's skill library, as its Skills page shows it: each skill of the company and of its
//! globe, where it came from, its version, whether a newer one is out, and which workers have it.
//!
//! Where a skill came from is read from what is on disk, nothing is recorded of Loomfox's own:
//!
//! - **skills.sh**: the skill is in the skills.sh store (`~/.agents/skills/{name}`), whose lock
//!   (`~/.agents/.skill-lock.json`) names the repository and the folder in it. Checking clones the
//!   repository's tip (shallow, no checkout) and compares that folder's files with the installed
//!   ones by git blob id. Updating runs `npx skills add` again for that one skill.
//! - **Git** (GitHub or another host): the skill's folder is in a git checkout, or its `SKILL.md`
//!   links into one (gstack installs each skill as a folder of links into its checkout). Only a
//!   checkout that is itself a level's skill folder (added from a repository) is checked (fetch
//!   `origin`, count the commits behind that touch it) and fast-forwarded here. Any other checkout
//!   is its own tool's to update (gstack's upgrade, ...): Loomfox shows where the skill came from
//!   and runs nothing that reaches that checkout's remote.
//! - **An agent's folder**: a skill in an agent's global skills folder (Claude Code's, Cursor's,
//!   ... see [`crate::skill_folders`]) that is neither. There is nothing to check.
//! - **Local**: anything else (written here, or copied from a folder). There is nothing to check.
//!
//! A level's plain folder is a **copy** of a skill on this computer only when its files are the
//! same ([`crate::skill_folders::content_hash`], or the lock's `skillFolderHash`): a shared name
//! alone proves nothing. Hashing and copying follow a link only while it stays inside the skill's
//! folder (or the checkout it comes from), within a budget (see [`crate::skill_folders`]). A copy
//! shows that skill's source. Updating a copy of a skills.sh skill installs it again, then copies
//! it over, only while the copy is still unchanged.
//!
//! The skills on this computer that no level has are listed too, with no level: no bot gets them
//! until a level takes them.
//!
//! The version is `version:` in `SKILL.md`'s front matter, at the top or under `metadata:`.
//!
//! Every worker gets every company and globe skill (see [`crate::Scope::skills`]) unless the
//! skill's name is in its `fox.toml` `skills_off = [...]`. A worker's own skill of that name is
//! never turned off.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::git::{self, Hooks};
use crate::platform::RealPath;
use crate::resolve::Level;
use crate::skill_folders;
use crate::skills::{self, Mode, level_skills, read_lock, store};

/// The `fox.toml` key listing the company and globe skills a worker doesn't get.
pub const OFF_KEY: &str = "skills_off";

/// Where a skill came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Installed from skills.sh with the skills CLI: `source` is `owner/repo` (or a URL),
    /// `url` the repository to check, `skill_path` its `SKILL.md` in that repository.
    SkillsSh {
        source: String,
        url: String,
        skill_path: String,
        commit: String,
        installed_at: String,
    },
    /// A git checkout, with its `origin` when it has one.
    Git {
        url: Option<String>,
    },
    /// Found in an agent's global skills folder, from nowhere Loomfox can tell.
    Agent {
        agent: &'static str,
    },
    Local,
}

impl Source {
    pub fn label(&self) -> &'static str {
        match self {
            Source::SkillsSh { .. } => "skills.sh",
            Source::Git { url: Some(url) } if url.contains("github.com") => "GitHub",
            Source::Git { .. } => "Git",
            Source::Agent { agent } => agent,
            Source::Local => "Local",
        }
    }
}

/// One skill of a company's library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibrarySkill {
    pub name: String,
    pub description: Option<String>,
    pub version: Option<String>,
    /// The level that has it: [`Level::Company`] or [`Level::Globe`]. None for a skill only in
    /// a skills folder on this computer, which no bot gets.
    pub level: Option<Level>,
    /// The entry in the level's `skills/` (in the library's for a library skill).
    pub entry: PathBuf,
    /// The real folder (or loose `.md` file) the entry is or links to.
    pub folder: PathBuf,
    /// Its `SKILL.md` (the loose file itself).
    pub skill_md: PathBuf,
    /// The entry is a link.
    pub linked: bool,
    pub source: Source,
    /// For a level's own folder that has the same files as a skill on this computer: that
    /// skill's folder. Checking and updating go through it.
    pub copy_of: Option<PathBuf>,
    /// For a git skill, its folder in the checkout (a folder of links points into one).
    pub checkout: Option<PathBuf>,
    /// The checkout a folder of links may lead into when it is hashed or copied: only a checkout
    /// that sits right in an agent's skills folder (as `~/.claude/skills/gstack` does). Else links
    /// are followed only inside the skill's own folder.
    pub root: Option<PathBuf>,
    /// A git checkout's short HEAD.
    pub commit: Option<String>,
    /// The newest change to its files, in seconds since 1970 (local skills only).
    pub edited: Option<u64>,
}

impl LibrarySkill {
    /// `owner/repo@name` for skills.sh, the repository for git, None for local.
    pub fn key(&self) -> Option<String> {
        match &self.source {
            Source::SkillsSh { source, .. } => Some(format!("{source}@{}", self.name)),
            Source::Git { url } => url.as_deref().map(short_url),
            Source::Agent { .. } | Source::Local => None,
        }
    }
}

/// `https://github.com/owner/repo.git` → `owner/repo`; another URL without its scheme and `.git`.
pub fn short_url(url: &str) -> String {
    let url = url.trim_end_matches('/').trim_end_matches(".git");
    let url = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let url = url
        .strip_prefix("git@")
        .map(|rest| rest.replacen(':', "/", 1))
        .unwrap_or(url.to_string());
    url.strip_prefix("github.com/")
        .map(str::to_string)
        .unwrap_or(url)
}

/// A skill found in a skills folder on this computer, with where it came from.
#[derive(Clone)]
struct OnDisk {
    skill: skills::LevelSkill,
    version: Option<String>,
    folder: PathBuf,
    source: Source,
    checkout: Option<PathBuf>,
    /// The lock's tree id for a skills.sh skill.
    folder_hash: Option<String>,
    /// Its checkout's short HEAD.
    commit: Option<String>,
    /// See [`LibrarySkill::root`].
    root: Option<PathBuf>,
}

/// The company's skills, then the globe's that the company doesn't shadow, then the skills in
/// every skills folder on this computer that neither has (see [`crate::skill_folders`]), each by
/// name. Broken links are left out. `home` is where those folders are (see [`skills::home`]).
pub fn library(company: &Path, globe: &Path, home: Option<&Path>) -> Vec<LibrarySkill> {
    let found = home.map(on_this_computer).unwrap_or_default();
    let mut out: Vec<LibrarySkill> = Vec::new();
    for (level, dir) in [(Level::Company, company), (Level::Globe, globe)] {
        for skill in level_skills(dir) {
            if skill.broken || out.iter().any(|known| known.name == skill.name) {
                continue;
            }
            let folder = skill.entry.real_path().unwrap_or_else(|_| skill.entry.clone());
            let linked = skill.link.is_some();
            let (mut source, mut checkout, mut copy_of, mut commit, mut root) = (Source::Local, None, None, None, None);
            if let Some(known) = found.iter().find(|known| known.folder == folder) {
                // A link to a skill on this computer.
                (source, checkout, commit) = (known.source.clone(), known.checkout.clone(), known.commit.clone());
                root = known.root.clone();
            } else if folder.is_dir() && git::locate(&folder).is_some_and(|(top, _)| top == folder) {
                commit = git::head_short(&folder);
                (source, checkout) = (Source::Git { url: origin(&folder) }, Some(folder.clone()));
            } else if !linked && folder.is_dir()
                && let Some(original) = original_of(&folder, &skill.name, &found)
            {
                source = original.source.clone();
                checkout = original.checkout.clone();
                commit = original.commit.clone();
                copy_of = Some(original.folder.clone());
            }
            let mut shown = entry(skill, Some(level), folder, source, checkout, copy_of, commit, None);
            shown.root = root;
            out.push(shown);
        }
    }
    for known in found {
        if out.iter().any(|shown| shown.name == known.skill.name) {
            continue;
        }
        let OnDisk { skill, version, folder, source, checkout, commit, root, .. } = known;
        let mut shown = entry(skill, None, folder, source, checkout, None, commit, Some(version));
        shown.root = root;
        out.push(shown);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn entry(
    skill: skills::LevelSkill,
    level: Option<Level>,
    folder: PathBuf,
    source: Source,
    checkout: Option<PathBuf>,
    copy_of: Option<PathBuf>,
    commit: Option<String>,
    version_read: Option<Option<String>>,
) -> LibrarySkill {
    let edited = (source == Source::Local).then(|| newest_change(&folder)).flatten();
    LibrarySkill {
        version: version_read.unwrap_or_else(|| version(&skill.path)),
        name: skill.name,
        description: skill.description,
        level,
        linked: skill.link.is_some(),
        entry: skill.entry,
        skill_md: skill.path,
        folder,
        source,
        copy_of,
        checkout,
        root: None,
        commit,
        edited,
    }
}

/// The skill on this computer named `name` whose files `folder` has: a copy of it.
fn original_of<'a>(folder: &Path, name: &str, found: &'a [OnDisk]) -> Option<&'a OnDisk> {
    let candidates: Vec<&OnDisk> = found.iter().filter(|known| known.skill.name == name).collect();
    if candidates.is_empty() {
        return None;
    }
    // A company's own folder: links are followed only inside it.
    let mine = skill_folders::content_hash(folder, None)?;
    let tree = std::cell::OnceCell::new();
    candidates.into_iter().find(|known| {
        known.folder.is_dir()
            && skill_folders::content_hash(&known.folder, known.root.as_deref()).as_deref() == Some(mine.as_str())
            || known.folder_hash.as_ref().is_some_and(|hash| tree.get_or_init(|| tree_hash(folder)).as_ref() == Some(hash))
    })
}

/// Every skill in the skills folders under `home`, each real folder once (the store's first,
/// then Claude Code's, ...).
fn on_this_computer(home: &Path) -> Vec<OnDisk> {
    let lock_file = store(home).join(".skill-lock.json");
    let lock_at = std::fs::metadata(&lock_file).and_then(|meta| meta.modified()).ok();
    let mut lock = None;
    let mut out: Vec<OnDisk> = Vec::new();
    for folder in skill_folders::agent_folders(home) {
        let is_store = folder.agent == skill_folders::SHARED;
        let listing = scan(&folder, lock_at, || {
            if is_store { lock.get_or_insert_with(|| read_lock(home)).clone() } else { skills::Lock::default() }
        });
        for known in listing {
            if !out.iter().any(|seen| seen.folder == known.folder) {
                out.push(known);
            }
        }
    }
    out
}

/// The skills in one skills folder. The app reads the library every few seconds and a folder
/// can hold hundreds of skills, so a folder's listing is kept until it or the lock changes, or
/// [`forget`] is called.
fn scan(
    folder: &skill_folders::AgentFolder,
    lock_at: Option<std::time::SystemTime>,
    lock: impl FnOnce() -> skills::Lock,
) -> Vec<OnDisk> {
    type Key = (PathBuf, Option<std::time::SystemTime>, Option<std::time::SystemTime>);
    let at = std::fs::metadata(&folder.dir).and_then(|meta| meta.modified()).ok();
    if at.is_none() {
        return Vec::new();
    }
    let key: Key = (folder.dir.clone(), at, lock_at);
    if let Ok(cache) = SCANS.lock()
        && let Some(listing) = cache.as_ref().and_then(|cache| cache.get(&key))
    {
        return listing.clone();
    }
    let lock = lock();
    // A checkout's remote and HEAD, asked once for all the skills in it.
    let mut checkouts: HashMap<PathBuf, (Option<String>, Option<String>)> = HashMap::new();
    let Some(level) = folder.dir.parent() else { return Vec::new() };
    if folder.dir.file_name().is_none_or(|name| name != "skills") {
        return Vec::new();
    }
    let listing: Vec<OnDisk> = level_skills(level)
        .into_iter()
        .filter(|skill| !skill.broken)
        .map(|skill| {
            let real = skill.entry.real_path().unwrap_or_else(|_| skill.entry.clone());
            let name = real.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let locked = lock.skills.get(&name).filter(|entry| entry.source_type != "local");
            let in_dir = real.parent() == folder.dir.real_path().ok().as_deref();
            let (source, checkout, folder_hash, commit, root) = match locked {
                Some(entry) if in_dir => (
                    skills_sh(entry),
                    None,
                    Some(entry.skill_folder_hash.clone()).filter(|hash| !hash.is_empty()),
                    None,
                    None,
                ),
                _ => match checkout_of(&real, &skill.path, &folder.dir) {
                    Some((dir, top)) => {
                        let (url, head) = checkouts
                            .entry(top.clone())
                            .or_insert_with_key(|top| (origin(top), git::head_short(top)))
                            .clone();
                        // Its links may lead into the checkout only when that sits right in
                        // this agent folder: the skill's own link can't choose what is trusted.
                        let real_dir = folder.dir.real_path().ok();
                        let root = top.real_path().ok().filter(|top| real_dir.is_some() && top.parent() == real_dir.as_deref());
                        (Source::Git { url }, Some(dir), None, head, root)
                    }
                    None => (Source::Agent { agent: folder.agent }, None, None, None, None),
                },
            };
            let version = version(&skill.path);
            OnDisk { skill, version, folder: real, source, checkout, folder_hash, commit, root }
        })
        .collect();
    if let Ok(mut cache) = SCANS.lock() {
        let cache = cache.get_or_insert_with(HashMap::new);
        cache.retain(|known, _| known.0 != folder.dir);
        cache.insert(key, listing.clone());
    }
    listing
}

type Scans = HashMap<(PathBuf, Option<std::time::SystemTime>, Option<std::time::SystemTime>), Vec<OnDisk>>;
static SCANS: std::sync::Mutex<Option<Scans>> = std::sync::Mutex::new(None);

/// Forgets the kept listings of the skills folders, after Loomfox changed one.
pub fn forget() {
    if let Ok(mut cache) = SCANS.lock() {
        *cache = None;
    }
}

/// The folder in a git checkout a skill found in `dir` comes from, and the checkout's top: its own folder, when that is
/// in a checkout, else where its `SKILL.md` links to. A checkout that holds `dir` itself (a
/// versioned home or config folder) doesn't count: it isn't where the skill came from.
fn checkout_of(folder: &Path, skill_md: &Path, dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let real_dir = dir.real_path().unwrap_or_else(|_| dir.to_path_buf());
    let inside = |at: &Path| {
        git::locate(at)
            .filter(|(top, _)| !real_dir.starts_with(top) && !dir.starts_with(top))
            .map(|(top, _)| (at.to_path_buf(), top))
    };
    if folder.is_dir()
        && let Some(found) = inside(folder)
    {
        return Some(found);
    }
    let linked = std::fs::symlink_metadata(skill_md).ok()?.file_type().is_symlink();
    if !linked {
        return None;
    }
    let target = skill_md.real_path().ok()?;
    inside(target.parent()?)
}

fn skills_sh(entry: &skills::LockEntry) -> Source {
    Source::SkillsSh {
        url: lock_url(entry),
        source: entry.source.clone(),
        skill_path: entry.skill_path.clone(),
        commit: entry.commit.clone(),
        installed_at: entry.installed_at.clone(),
    }
}

/// The git tree id of `folder`, as git would store it (what the skills CLI records as a skill's
/// `skillFolderHash`). `.git` and Finder's `.DS_Store` are left out; empty folders too, as git
/// has no entry for them. None if it can't be read.
pub fn tree_hash(folder: &Path) -> Option<String> {
    tree_id(folder)
        .ok()?
        .map(|id| id.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn object_id(kind: &str, body: &[u8]) -> [u8; 20] {
    use sha1::{Digest, Sha1};
    let mut hasher = Sha1::new();
    hasher.update(format!("{kind} {}\0", body.len()).as_bytes());
    hasher.update(body);
    hasher.finalize().into()
}

/// A folder's tree id; None for one with nothing git would keep.
fn tree_id(folder: &Path) -> std::io::Result<Option<[u8; 20]>> {
    let mut entries: Vec<(Vec<u8>, &'static str, [u8; 20])> = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == ".git" || name == ".DS_Store" {
            continue;
        }
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        let kind = meta.file_type();
        let (mode, id) = if kind.is_symlink() {
            let target = std::fs::read_link(&path)?;
            ("120000", object_id("blob", target.to_string_lossy().as_bytes()))
        } else if kind.is_dir() {
            match tree_id(&path)? {
                Some(id) => ("40000", id),
                None => continue,
            }
        } else if kind.is_file() {
            #[cfg(unix)]
            let exec = {
                use std::os::unix::fs::PermissionsExt;
                meta.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let exec = false;
            let mode = if exec { "100755" } else { "100644" };
            (mode, object_id("blob", &std::fs::read(&path)?))
        } else {
            continue;
        };
        let mut key = name.to_string_lossy().into_owned().into_bytes();
        if mode == "40000" {
            // git orders a folder as if its name ended in `/`.
            key.push(b'/');
        }
        entries.push((key, mode, id));
    }
    if entries.is_empty() {
        return Ok(None);
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut body = Vec::new();
    for (key, mode, id) in entries {
        let name = key.strip_suffix(b"/").unwrap_or(&key);
        body.extend_from_slice(mode.as_bytes());
        body.push(b' ');
        body.extend_from_slice(name);
        body.push(0);
        body.extend_from_slice(&id);
    }
    Ok(Some(object_id("tree", &body)))
}

/// The checkout's `origin` URL as written in its config (not rewritten by `url.*.insteadOf`).
fn origin(folder: &Path) -> Option<String> {
    let url = run(&mut git::command(
        Some(folder),
        &["config", "--get", "remote.origin.url"],
        Hooks::Off,
    )
    .ok()?)
    .ok()?;
    Some(url.trim().to_string()).filter(|url| !url.is_empty())
}

/// The repository a lock entry came from: its `sourceUrl`, else GitHub's for `owner/repo`.
fn lock_url(entry: &skills::LockEntry) -> String {
    if !entry.source_url.is_empty() {
        return entry.source_url.clone();
    }
    if entry.source.contains("://") || entry.source.starts_with("git@") {
        return entry.source.clone();
    }
    format!("https://github.com/{}.git", entry.source)
}

/// `version:` from a skill file's front matter, at the top or under `metadata:`.
pub fn version(path: &Path) -> Option<String> {
    version_in(&std::fs::read_to_string(path).ok()?)
}

fn version_in(text: &str) -> Option<String> {
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))?;
    let block = rest.split("\n---").next()?;
    let mut in_metadata = false;
    for line in block.lines() {
        let indented = line.starts_with([' ', '\t']);
        if !indented {
            in_metadata = line.trim_end() == "metadata:";
        }
        if indented && !in_metadata {
            continue;
        }
        if let Some(value) = line.trim().strip_prefix("version:") {
            let value = value.trim().trim_matches(['"', '\'']).trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// A file of a skill, relative to its folder (`/`-separated).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillFile {
    pub path: String,
    pub size: u64,
}

/// The most files [`files`] lists.
pub const FILES_CAP: usize = 500;

/// A skill's files, `SKILL.md` first, then by path. Hidden files and folders are left out.
pub fn files(skill: &LibrarySkill) -> Vec<SkillFile> {
    if skill.folder.is_file() {
        let size = std::fs::metadata(&skill.folder)
            .map(|meta| meta.len())
            .unwrap_or(0);
        let path = skill
            .folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        return vec![SkillFile { path, size }];
    }
    let mut out: Vec<SkillFile> = walk(&skill.folder)
        .into_iter()
        .map(|(path, meta)| SkillFile {
            path,
            size: meta.len(),
        })
        .collect();
    out.sort_by(|a, b| (a.path != "SKILL.md", &a.path).cmp(&(b.path != "SKILL.md", &b.path)));
    out
}

/// Every regular file under `dir` (not following links, hidden ones left out), at most
/// [`FILES_CAP`], with its relative path.
fn walk(dir: &Path) -> Vec<(String, std::fs::Metadata)> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if meta.is_dir() {
                stack.push((entry.path(), rel));
            } else if meta.is_file() {
                out.push((rel, meta));
                if out.len() >= FILES_CAP {
                    return out;
                }
            }
        }
    }
    out
}

fn newest_change(folder: &Path) -> Option<u64> {
    let modified = |meta: &std::fs::Metadata| {
        meta.modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|since| since.as_secs())
    };
    if folder.is_file() {
        return modified(&std::fs::metadata(folder).ok()?);
    }
    walk(folder)
        .iter()
        .filter_map(|(_, meta)| modified(meta))
        .max()
}

/// A newer version of a skill.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Update {
    /// How many commits a git checkout's branch is behind the one it follows; None for a
    /// skills.sh skill, whose repository's copy just differs from the installed one.
    pub behind: Option<usize>,
    /// The newer `SKILL.md`'s version, when it has one.
    pub version: Option<String>,
    /// The skill's files the update changes, adds or removes, relative to its folder.
    pub files: Vec<String>,
    /// The change as a unified diff (`a/` the installed files, `b/` the newer ones), cut at
    /// [`DIFF_CAP`] bytes.
    pub diff: String,
}

/// The longest diff [`check`] keeps.
pub const DIFF_CAP: usize = 256 * 1024;

/// `text` cut at [`DIFF_CAP`] bytes, on a line end.
fn capped(mut text: String) -> String {
    if text.len() > DIFF_CAP {
        let mut end = DIFF_CAP;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let end = text[..end].rfind('\n').map_or(end, |at| at + 1);
        text.truncate(end);
        text.push_str("… (the rest of the diff is left out)\n");
    }
    text
}

/// Whether Loomfox keeps `skill` up to date itself: a skills.sh skill, or a git checkout that is
/// itself a company's or globe's skill folder (one added from a repository). A skill inside any
/// other checkout (gstack and the like), or a copy of one, is kept up to date by that checkout's
/// own tool: Loomfox never fetches or merges there.
pub fn updates_here(skill: &LibrarySkill) -> bool {
    match &skill.source {
        Source::SkillsSh { .. } => true,
        Source::Git { .. } => {
            skill.level.is_some()
                && !skill.linked
                && skill.copy_of.is_none()
                && skill.checkout.as_deref() == Some(skill.folder.as_path())
                && own_checkout(&skill.folder)
        }
        Source::Agent { .. } | Source::Local => false,
    }
}

/// Whether `folder` is a checkout of its own: its `.git` is a real folder (not a `.git` file
/// pointing elsewhere, nor a link), and git finds that same folder as its repository.
fn own_checkout(folder: &Path) -> bool {
    let dot = folder.join(".git");
    skill_folders::real_dir(&dot)
        && match (git::locate(folder), folder.real_path(), dot.real_path()) {
            (Some((top, common)), Ok(real), Ok(dot)) => top.real_path().ok() == Some(real) && common == dot,
            _ => false,
        }
}

const ELSEWHERE: &str = "It comes from a git checkout that its own tool keeps up to date. Update it there: Loomfox doesn't fetch or change that checkout.";

/// The folder a skill's files are compared with: for a copy, the original's.
fn checked_folder(skill: &LibrarySkill) -> &Path {
    skill.copy_of.as_deref().unwrap_or(&skill.folder)
}

/// Whether `skill` has a newer version where it came from (this goes to the network). None when
/// it is up to date; an error for a local skill or when the source can't be read.
pub fn check(skill: &LibrarySkill) -> Result<Option<Update>, String> {
    match &skill.source {
        Source::SkillsSh {
            url, skill_path, ..
        } => check_repo(url, skill_path, checked_folder(skill)),
        Source::Git { .. } if updates_here(skill) => {
            if !own_checkout(&skill.folder) {
                return Err(ELSEWHERE.into());
            }
            fetch(&skill.folder)?;
            compare_checkout(&skill.folder)
        }
        Source::Git { .. } => Err(ELSEWHERE.into()),
        Source::Agent { .. } | Source::Local => Err(NOWHERE.into()),
    }
}

const NOWHERE: &str = "A local skill has nowhere to update from.";

fn run(command: &mut std::process::Command) -> Result<String, String> {
    let output = command
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            "git failed".into()
        } else {
            stderr
        })
    }
}

/// Compares the folder of `skill_path` (its `SKILL.md`) at the tip of `url` with `folder`.
fn check_repo(url: &str, skill_path: &str, folder: &Path) -> Result<Option<Update>, String> {
    let scratch = clone_tip(url)?;
    compare_with_tip(scratch.path(), skill_path, folder)
}

/// A scratch folder with the tip of `url` cloned into its `repo` (shallow, no checkout).
fn clone_tip(url: &str) -> Result<tempfile::TempDir, String> {
    if url.is_empty() || url.starts_with('-') {
        return Err("Its source repository isn't known.".into());
    }
    let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
    let repo = scratch.path().join("repo");
    run(git::command(
        None,
        &[
            "clone",
            "--depth",
            "1",
            "--no-checkout",
            "--quiet",
            "--",
            url,
        ],
        Hooks::Off,
    )?
    .arg(&repo))?;
    Ok(scratch)
}

/// Compares the folder of `skill_path` in `scratch/repo` (see [`clone_tip`]) with `folder`.
fn compare_with_tip(scratch: &Path, skill_path: &str, folder: &Path) -> Result<Option<Update>, String> {
    let repo = scratch.join("repo");
    let prefix = Path::new(skill_path)
        .parent()
        .map(|dir| dir.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let mut args = vec!["ls-tree", "-r", "-z", "HEAD"];
    if !prefix.is_empty() {
        args.extend(["--", prefix.as_str()]);
    }
    let listing = run(&mut git::command(Some(&repo), &args, Hooks::Off)?)?;
    let remote: BTreeMap<String, String> = listing
        .split('\0')
        .filter_map(|line| {
            let (meta, path) = line.split_once('\t')?;
            let mut parts = meta.split_whitespace();
            let (_, kind, id) = (parts.next()?, parts.next()?, parts.next()?);
            let rel = if prefix.is_empty() {
                path
            } else {
                path.strip_prefix(&prefix)?.strip_prefix('/')?
            };
            (kind == "blob" && !rel.split('/').any(|part| part.starts_with('.')))
                .then(|| (rel.to_string(), id.to_string()))
        })
        .collect();
    if remote.is_empty() {
        return Err(format!(
            "{} is no longer in that repository.",
            if prefix.is_empty() {
                "SKILL.md"
            } else {
                &prefix
            }
        ));
    }
    let local = blob_ids(folder)?;
    if local == remote {
        return Ok(None);
    }
    let files = changed_files(&local, &remote);
    let skill_md = if prefix.is_empty() {
        "HEAD:SKILL.md".to_string()
    } else {
        format!("HEAD:{prefix}/SKILL.md")
    };
    let version = run(&mut git::command(
        Some(&repo),
        &["show", &skill_md],
        Hooks::Off,
    )?)
    .ok()
    .and_then(|text| version_in(&text));
    let diff = repo_diff(scratch, &repo, &prefix, folder).unwrap_or_default();
    Ok(Some(Update {
        behind: None,
        version,
        files,
        diff,
    }))
}

/// The paths whose blob differs between two `path → blob id` maps, or that only one has.
fn changed_files(
    local: &BTreeMap<String, String>,
    remote: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut out: Vec<String> = local
        .keys()
        .chain(remote.keys())
        .filter(|path| local.get(*path) != remote.get(*path))
        .cloned()
        .collect();
    out.sort_by(|a, b| (a != "SKILL.md", a).cmp(&(b != "SKILL.md", b)));
    out.dedup();
    out
}

/// The diff from the installed `folder` to `prefix` at the tip of `repo` (cloned without a
/// checkout into `scratch`): both are put side by side in `scratch` and compared there.
fn repo_diff(scratch: &Path, repo: &Path, prefix: &str, folder: &Path) -> Result<String, String> {
    let pathspec = if prefix.is_empty() { "." } else { prefix };
    run(&mut git::command(
        Some(repo),
        &["checkout", "--quiet", "HEAD", "--", pathspec],
        Hooks::Off,
    )?)?;
    // Skills sharing a clone are compared one after another in the same scratch folder.
    let installed = scratch.join("installed");
    let _ = std::fs::remove_dir_all(&installed);
    for (path, _) in walk(folder) {
        let to = installed.join(&path);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        std::fs::copy(folder.join(&path), &to).map_err(|error| error.to_string())?;
    }
    std::fs::create_dir_all(&installed).map_err(|error| error.to_string())?;
    let newer = if prefix.is_empty() {
        "repo".to_string()
    } else {
        format!("repo/{prefix}")
    };
    let mut command = git::command(
        None,
        &["diff", "--no-index", "--no-color", "--", "installed", &newer],
        Hooks::Off,
    )?;
    let output = command
        .current_dir(scratch)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    // `diff --no-index` exits 1 when the two differ.
    if output.status.code() != Some(1) && !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let text = String::from_utf8_lossy(&output.stdout)
        .replace("a/installed/", "a/")
        .replace(&format!("b/{newer}/"), "b/");
    Ok(capped(text))
}

/// Each file under `folder` (as [`walk`]) with its git blob id.
fn blob_ids(folder: &Path) -> Result<BTreeMap<String, String>, String> {
    let files = walk(folder);
    if files.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut command = git::command(None, &["hash-object", "--no-filters", "--"], Hooks::Off)?;
    command
        .current_dir(folder)
        .args(files.iter().map(|(path, _)| path));
    let ids = run(&mut command)?;
    Ok(files
        .into_iter()
        .map(|(path, _)| path)
        .zip(ids.lines().map(str::to_string))
        .collect())
}

/// Fetches `origin` for the checkout `folder` is in.
fn fetch(folder: &Path) -> Result<(), String> {
    run(&mut git::command(
        Some(folder),
        &["fetch", "--quiet", "origin"],
        Hooks::Off,
    )?)
    .map(|_| ())
}

/// How far the skill at `folder` (a checkout or a folder in one) is behind its branch's
/// upstream, counting only the commits and files under `folder`.
fn compare_checkout(folder: &Path) -> Result<Option<Update>, String> {
    let count = run(&mut git::command(
        Some(folder),
        &["rev-list", "--count", "HEAD..@{u}", "--", "."],
        Hooks::Off,
    )?)
    .map_err(|_| "Its branch doesn't follow a remote branch.".to_string())?;
    let commits: usize = count
        .trim()
        .parse()
        .map_err(|_| format!("git said {count}"))?;
    if commits == 0 {
        return Ok(None);
    }
    let version = run(&mut git::command(
        Some(folder),
        &["show", "@{u}:./SKILL.md"],
        Hooks::Off,
    )?)
    .ok()
    .and_then(|text| version_in(&text));
    let files = run(&mut git::command(
        Some(folder),
        &["diff", "--relative", "--name-only", "HEAD", "@{u}", "--", "."],
        Hooks::Off,
    )?)
    .map(|text| text.lines().map(str::to_string).collect())
    .unwrap_or_default();
    let diff = run(&mut git::command(
        Some(folder),
        &["diff", "--relative", "--no-color", "HEAD", "@{u}", "--", "."],
        Hooks::Off,
    )?)
    .map(capped)
    .unwrap_or_default();
    Ok(Some(Update {
        behind: Some(commits),
        version,
        files,
        diff,
    }))
}

/// Brings `skill` up to date: installs a skills.sh skill again (`home`'s library, `path` as the
/// skills CLI's `PATH`), or fast-forwards a level's own checkout (see [`updates_here`]). A copy updates its original,
/// then is replaced with a fresh copy of it, only while it still has the original's files: a
/// copy changed here is never overwritten.
pub fn update(skill: &LibrarySkill, home: &Path, path: Option<&str>) -> Result<(), String> {
    if !updates_here(skill) {
        return Err(if matches!(skill.source, Source::Git { .. }) { ELSEWHERE } else { NOWHERE }.into());
    }
    let copy = skill.copy_of.as_deref().filter(|_| !skill.linked);
    let before = match copy {
        Some(_) if !skill.entry.parent().is_some_and(skill_folders::real_dir) || !skill_folders::real_dir(&skill.entry) => {
            return Err(format!("{} isn't a folder of the company's own, so it was left alone.", skill.entry.display()));
        }
        Some(original) => {
            let mine = skill_folders::content_hash_now(&skill.entry, None);
            if mine.is_none() || mine != skill_folders::content_hash_now(original, None) {
                return Err(changed_here(&skill.name));
            }
            mine
        }
        None => None,
    };
    let folder = copy.unwrap_or(&skill.folder);
    match &skill.source {
        Source::SkillsSh { source, .. } => {
            let name = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            skills::install_skills(home, source, &name, path)?;
        }
        Source::Git { .. } => {
            if !own_checkout(&skill.folder) {
                return Err(ELSEWHERE.into());
            }
            run(&mut git::command(Some(&skill.folder), &["merge", "--ff-only", "--quiet", "@{u}"], Hooks::Off)?)?;
        }
        Source::Agent { .. } | Source::Local => return Err(NOWHERE.into()),
    }
    forget();
    match (copy, before) {
        (Some(original), Some(before)) => recopy(original, &skill.entry, &before, &skill.name),
        _ => Ok(()),
    }
}

fn changed_here(name: &str) -> String {
    format!("{name} was changed here, so it was kept as it is.")
}

/// Replaces the folder `copy` (whose files hash to `before`) with a copy of `original`. The new
/// copy is made beside it first, so a failure leaves the old one; nothing is written through a
/// link, and the old copy is only replaced while it still hashes to `before`.
fn recopy(original: &Path, copy: &Path, before: &str, name: &str) -> Result<(), String> {
    let refuse = || format!("{} isn't a folder of the company's own, so it was left alone.", copy.display());
    let parent = copy.parent().ok_or_else(refuse)?;
    if !skill_folders::real_dir(parent) || !skill_folders::real_dir(copy) {
        return Err(refuse());
    }
    if !original.is_dir() {
        return Err("The update didn't leave a skill to copy.".into());
    }
    let file = copy.file_name().map(|name| name.to_string_lossy().into_owned()).ok_or_else(refuse)?;
    let fresh = parent.join(format!(".{file}.updating-{}", std::process::id()));
    let old = parent.join(format!(".{file}.old-{}", std::process::id()));
    for scratch in [&fresh, &old] {
        // Never removes a folder this didn't make.
        if std::fs::symlink_metadata(scratch).is_ok() {
            return Err(format!("{} is in the way.", scratch.display()));
        }
    }
    if let Err(error) = skill_folders::copy_dereferenced(original, &fresh, None) {
        clear(&fresh)?;
        return Err(format!("copying {name}: {error}"));
    }
    let unchanged = skill_folders::real_dir(copy)
        && skill_folders::content_hash_now(copy, None).as_deref() == Some(before);
    if !unchanged {
        clear(&fresh)?;
        return Err(changed_here(name));
    }
    std::fs::rename(copy, &old).map_err(|error| format!("{}: {error}", copy.display()))?;
    if std::fs::symlink_metadata(copy).is_ok() {
        let _ = std::fs::rename(&old, copy);
        return Err(refuse());
    }
    if let Err(error) = std::fs::rename(&fresh, copy) {
        let _ = std::fs::rename(&old, copy);
        return Err(format!("{}: {error}", copy.display()));
    }
    clear(&old)
}

/// Removes the scratch folder `path` if it is there: only a real folder, never through a link.
fn clear(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Err(_) => Ok(()),
        Ok(meta) if meta.file_type().is_dir() => {
            std::fs::remove_dir_all(path).map_err(|error| format!("{}: {error}", path.display()))
        }
        Ok(_) => Err(format!("{} is in the way.", path.display())),
    }
}

/// Gives a skill from this computer (no level yet) to `level`: a link to it (the default, so it
/// follows updates) or a copy of its own, with links followed. Returns the new entry.
pub fn take(skill: &LibrarySkill, level: &Path, mode: Mode) -> Result<PathBuf, String> {
    let made = match mode {
        Mode::Link => skills::add_skill(level, &skill.folder, mode)?,
        Mode::Copy if skill.folder.is_dir() => {
            let name = skill.folder.file_name().map(|name| name.to_string_lossy().into_owned()).ok_or("That skill has no name.")?;
            if skills::taken(level, &name) {
                return Err(format!("There is already a skill called {name} here."));
            }
            let target = skills::skills_dir(level)?.join(&name);
            let in_the_way = || format!("There is already something called {name} in {}.", level.display());
            if std::fs::symlink_metadata(&target).is_ok() {
                return Err(in_the_way());
            }
            // Made beside it under a name of this run's own, then moved in only while nothing
            // has taken the name: a failure removes only what this made.
            let scratch = target.with_file_name(format!(".{name}.taking-{}", std::process::id()));
            if std::fs::symlink_metadata(&scratch).is_ok() {
                return Err(format!("{} is in the way.", scratch.display()));
            }
            if let Err(error) = skill_folders::copy_dereferenced(&skill.folder, &scratch, skill.root.as_deref()) {
                let _ = clear(&scratch);
                return Err(format!("copying {name}: {error}"));
            }
            if std::fs::symlink_metadata(&target).is_ok() {
                let _ = clear(&scratch);
                return Err(in_the_way());
            }
            if let Err(error) = std::fs::rename(&scratch, &target) {
                let _ = clear(&scratch);
                return Err(format!("{}: {error}", target.display()));
            }
            target
        }
        Mode::Copy => skills::add_skill(level, &skill.folder, mode)?,
    };
    forget();
    Ok(made)
}

/// How many sources [`check_all`] asks at once.
const CHECKS_AT_ONCE: usize = 8;

/// [`check`] for many skills, a few at a time. skills.sh skills from one repository share one
/// clone of it, so a library of a hundred skills from a dozen repositories makes a dozen clones.
/// Each answer comes with its skill's folder.
pub fn check_all(skills: &[LibrarySkill]) -> Vec<(PathBuf, Result<Option<Update>, String>)> {
    // Each job is the skills that share a repository; anything else is checked on its own.
    let mut jobs: Vec<Vec<&LibrarySkill>> = Vec::new();
    let mut by_url: BTreeMap<&str, usize> = BTreeMap::new();
    for skill in skills {
        match &skill.source {
            Source::SkillsSh { url, .. } => match by_url.get(url.as_str()) {
                Some(&ix) => jobs[ix].push(skill),
                None => {
                    by_url.insert(url, jobs.len());
                    jobs.push(vec![skill]);
                }
            },
            _ => jobs.push(vec![skill]),
        }
    }
    let queue = std::sync::Mutex::new(jobs.into_iter());
    let out = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..CHECKS_AT_ONCE {
            scope.spawn(|| {
                // The queue is locked only while a job is taken, not while it runs.
                let next = || queue.lock().ok().and_then(|mut queue| queue.next());
                while let Some(job) = next() {
                    let answers = check_job(&job);
                    if let Ok(mut out) = out.lock() {
                        out.extend(answers);
                    }
                }
            });
        }
    });
    out.into_inner().unwrap_or_default()
}

/// Checks skills that share a source (see [`check_all`]).
fn check_job(job: &[&LibrarySkill]) -> Vec<(PathBuf, Result<Option<Update>, String>)> {
    let Some(Source::SkillsSh { url, .. }) = job.first().map(|skill| &skill.source) else {
        return job.iter().map(|skill| (skill.folder.clone(), check(skill))).collect();
    };
    match clone_tip(url) {
        Ok(scratch) => job
            .iter()
            .map(|skill| {
                let answer = match &skill.source {
                    Source::SkillsSh { skill_path, .. } => {
                        compare_with_tip(scratch.path(), skill_path, checked_folder(skill))
                    }
                    _ => check(skill),
                };
                (skill.folder.clone(), answer)
            })
            .collect(),
        Err(error) => job.iter().map(|skill| (skill.folder.clone(), Err(error.clone()))).collect(),
    }
}

/// A skill found on skills.sh.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// `owner/repo`, what `skills add` takes.
    pub source: String,
    pub name: String,
    /// As skills.sh shows it ("9.4K").
    pub installs: String,
}

impl Found {
    pub fn key(&self) -> String {
        format!("{}@{}", self.source, self.name)
    }
}

/// Searches skills.sh with `npx -y skills find <query>` (`path` as its `PATH`).
pub fn find(home: &Path, query: &str, path: Option<&str>) -> Result<Vec<Found>, String> {
    let query = query.trim();
    if query.is_empty() || query.starts_with('-') || query.chars().any(char::is_control) {
        return Err("Type what the skill should do.".into());
    }
    let mut command = crate::platform::command("npx");
    command.args(["-y", "skills", "find", query]);
    command
        .env("HOME", home)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null());
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let output = command.output().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => {
            "Searching skills.sh uses the skills CLI (npx skills), which needs Node.js.".to_string()
        }
        _ => format!("could not run npx: {error}"),
    })?;
    if !output.status.success() {
        return Err(skills::cli_error(&output.stderr, &output.stdout));
    }
    Ok(parse_find(&String::from_utf8_lossy(&output.stdout)))
}

/// The results in `skills find`'s output: lines `owner/repo@name 9.4K installs`.
pub fn parse_find(text: &str) -> Vec<Found> {
    skills::plain(text)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (key, installs, unit) = (words.next()?, words.next()?, words.next()?);
            if words.next().is_some() || !unit.starts_with("install") {
                return None;
            }
            let (source, name) = key.rsplit_once('@')?;
            (!source.is_empty() && !name.is_empty()).then(|| Found {
                source: source.to_string(),
                name: name.to_string(),
                installs: installs.to_string(),
            })
        })
        .collect()
}

/// Installs `found` into `home`'s library (as [`skills::install_skills`]) and links it into
/// `level`. Returns the link.
pub fn add_found(
    level: &Path,
    home: &Path,
    found: &Found,
    path: Option<&str>,
) -> Result<PathBuf, String> {
    let installed = skills::install_skills(home, &found.source, &found.name, path)?;
    let library = store(home).join("skills");
    let name = if installed.added.iter().any(|name| name == &found.name)
        || library.join(&found.name).is_dir()
    {
        found.name.clone()
    } else if let [only] = installed.added.as_slice() {
        only.clone()
    } else {
        return Err(format!("{} wasn't installed.", found.key()));
    };
    skills::add_skill(level, &library.join(name), Mode::Link)
}

/// Clones the git repository at `url` into `level/skills/{repo name}`. The repository must have
/// a `SKILL.md` at its top; otherwise the clone is removed.
pub fn add_git(level: &Path, url: &str) -> Result<PathBuf, String> {
    let url = url.trim();
    let name = short_url(url)
        .rsplit(['/', '\\', ':'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    skills::validate_skill_name(&name).map_err(|_| "That isn't a repository URL.".to_string())?;
    if skills::taken(level, &name) {
        return Err(format!("There is already a skill called {name} here."));
    }
    let target = skills::skills_dir(level)?.join(&name);
    git::clone_repo(url, &target, &mut |_| {})?;
    if !target.join("SKILL.md").is_file() {
        let _ = std::fs::remove_dir_all(&target);
        return Err("That repository has no SKILL.md at its top.".into());
    }
    Ok(target)
}

/// Copies the skill folder `folder` (with a `SKILL.md`) into `level/skills/`.
pub fn add_folder(level: &Path, folder: &Path) -> Result<PathBuf, String> {
    if !std::fs::symlink_metadata(folder.join("SKILL.md")).is_ok_and(|meta| meta.is_file()) {
        return Err("That folder has no SKILL.md.".into());
    }
    let target = skills::add_skill(level, folder, Mode::Copy)?;
    // A linked worktree's `.git` file points at the original repository's state.
    let git = target.join(".git");
    if std::fs::symlink_metadata(&git).is_ok_and(|meta| meta.is_file()) {
        std::fs::remove_file(&git).map_err(|error| format!("{}: {error}", git.display()))?;
    }
    Ok(target)
}

/// The skills worker folder `fox_dir` doesn't get (`skills_off` in its `fox.toml`).
pub fn turned_off(fox_dir: &Path) -> Vec<String> {
    let Some(text) = crate::read_regular(&fox_dir.join("fox.toml")) else {
        return Vec::new();
    };
    let Ok(table) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    table
        .get(OFF_KEY)
        .and_then(toml::Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(|name| name.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Gives worker `fox` of `company` the company or globe skill `name`, or takes it away.
pub fn give(company: &Path, fox: &str, name: &str, on: bool) -> Result<(), String> {
    let dir = crate::fox::fox_dir(company, fox)?;
    let mut off = turned_off(&dir);
    off.retain(|known| known != name);
    if !on {
        off.push(name.to_string());
        off.sort();
    }
    let path = dir.join("fox.toml");
    if off.is_empty() {
        crate::fox::remove_top_level(&path, OFF_KEY)
    } else {
        crate::fox::set_top_level_value(
            &path,
            OFF_KEY,
            toml::Value::Array(off.into_iter().map(toml::Value::String).collect()),
        )
    }
}

/// Removes company skill `name` (a link, or the company's own folder) and forgets it in every
/// worker's `skills_off`.
pub fn remove(company: &Path, name: &str) -> Result<(), String> {
    skills::remove_skill(company, name)?;
    if let Some(company) = crate::Company::open(company) {
        for fox in company.foxes() {
            if turned_off(&fox.path).iter().any(|known| known == name) {
                give(&company.path, &fox.id, name, true)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::run as git_run;

    #[test]
    fn caps_a_long_diff_on_a_line_end() {
        let text = "+line\n".repeat(DIFF_CAP);
        let cut = capped(text);
        assert!(cut.len() <= DIFF_CAP + 64);
        assert!(cut.ends_with("(the rest of the diff is left out)\n"));
        assert!(cut.lines().rev().nth(1).is_some_and(|line| line == "+line"));
        assert_eq!(capped("short\n".into()), "short\n");
    }

    #[test]
    fn lists_changed_files_skill_md_first() {
        let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
        };
        let local = map(&[("a.py", "1"), ("SKILL.md", "1"), ("same.md", "1"), ("gone.md", "1")]);
        let remote = map(&[("a.py", "2"), ("SKILL.md", "2"), ("same.md", "1"), ("new.md", "1")]);
        assert_eq!(changed_files(&local, &remote), ["SKILL.md", "a.py", "gone.md", "new.md"]);
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn commit_all(repo: &Path, message: &str) {
        git_run(repo, &["add", "-A"]);
        git_run(repo, &["commit", "-q", "-m", message]);
    }

    /// A repository at `dir` holding `skills/caption-qa/` at version 1.0.
    fn skills_repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        git_run(dir, &["init", "-q", "-b", "main"]);
        write(
            &dir.join("skills/caption-qa/SKILL.md"),
            "---\nname: caption-qa\nmetadata:\n  version: \"1.0\"\n---\nCheck captions.",
        );
        write(
            &dir.join("skills/caption-qa/scripts/check.py"),
            "print('ok')\n",
        );
        write(&dir.join("README.md"), "not the skill\n");
        commit_all(dir, "one");
    }

    /// `home`'s library with `caption-qa` installed from `remote`, as the skills CLI leaves it.
    fn install_from(home: &Path, remote: &Path) {
        let library = home.join(".agents/skills/caption-qa");
        write(
            &library.join("SKILL.md"),
            &std::fs::read_to_string(remote.join("skills/caption-qa/SKILL.md")).unwrap(),
        );
        write(&library.join("scripts/check.py"), "print('ok')\n");
        let lock = serde_json::json!({ "skills": { "caption-qa": {
            "source": "kitsune/skills", "sourceType": "github", "sourceUrl": remote.display().to_string(),
            "skillPath": "skills/caption-qa/SKILL.md", "commit": "abc", "installedAt": "2026-12-01T10:00:00Z",
            "updatedAt": "2026-12-01T10:00:00Z" } } });
        write(&home.join(".agents/.skill-lock.json"), &lock.to_string());
    }

    #[test]
    fn reads_each_skills_source_and_version() {
        let dir = tempfile::tempdir().unwrap();
        let (home, company, globe, remote) = (
            dir.path().join("home"),
            dir.path().join("co"),
            dir.path().join("globe"),
            dir.path().join("remote"),
        );
        skills_repo(&remote);
        install_from(&home, &remote);
        skills::add_skill(
            &company,
            &home.join(".agents/skills/caption-qa"),
            Mode::Link,
        )
        .unwrap();
        write(
            &company.join("skills/brand-voice/SKILL.md"),
            "---\nname: brand-voice\nversion: 2.1.0\n---\nShort.",
        );
        let checkout = company.join("skills/release-checklist");
        std::fs::create_dir_all(&checkout).unwrap();
        git_run(&checkout, &["init", "-q", "-b", "main"]);
        git_run(
            &checkout,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/kitsune/release-checklist.git",
            ],
        );
        write(
            &checkout.join("SKILL.md"),
            "---\nname: release-checklist\n---\n",
        );
        commit_all(&checkout, "one");
        // The company's brand-voice shadows the globe's; web-research is the globe's own.
        write(&globe.join("skills/brand-voice/SKILL.md"), "globe's");
        write(
            &globe.join("skills/web-research.md"),
            "---\ndescription: Finds sources\n---\n",
        );

        let skills = library(&company, &globe, Some(&home));
        let summary: Vec<(&str, Option<Level>, &str, Option<&str>)> = skills
            .iter()
            .map(|skill| {
                (
                    skill.name.as_str(),
                    skill.level,
                    skill.source.label(),
                    skill.version.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("brand-voice", Some(Level::Company), "Local", Some("2.1.0")),
                ("caption-qa", Some(Level::Company), "skills.sh", Some("1.0")),
                ("release-checklist", Some(Level::Company), "GitHub", None),
                ("web-research", Some(Level::Globe), "Local", None),
            ]
        );
        assert_eq!(
            skills[1].key().as_deref(),
            Some("kitsune/skills@caption-qa")
        );
        assert!(skills[1].linked);
        assert_eq!(
            skills[2].key().as_deref(),
            Some("kitsune/release-checklist")
        );
        assert!(skills[2].commit.is_some());
        assert!(skills[0].edited.is_some());
        let names: Vec<String> = files(&skills[1])
            .into_iter()
            .map(|file| file.path)
            .collect();
        assert_eq!(names, ["SKILL.md", "scripts/check.py"]);
        assert_eq!(files(&skills[3])[0].path, "web-research.md");
    }

    #[test]
    fn hashes_a_folder_as_git_does() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("skill");
        write(&skill.join("SKILL.md"), "---\nname: skill\n---\nBody.\n");
        write(&skill.join("scripts/run.sh"), "echo hi\n");
        write(&skill.join("scripts-notes.md"), "sorts between scripts and scripts/\n");
        write(&skill.join("references/a/deep.md"), "deep\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(skill.join("scripts/run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::create_dir_all(skill.join("empty")).unwrap();
        git_run(&skill, &["init", "-q"]);
        git_run(&skill, &["add", "-A"]);
        let tree = std::process::Command::new("git")
            .arg("-C")
            .arg(&skill)
            .arg("write-tree")
            .output()
            .unwrap();
        let tree = String::from_utf8(tree.stdout).unwrap().trim().to_string();
        // Finder's litter isn't part of the skill.
        write(&skill.join(".DS_Store"), "finder");
        assert_eq!(tree_hash(&skill).as_deref(), Some(tree.as_str()));
        write(&skill.join("SKILL.md"), "changed\n");
        assert_ne!(tree_hash(&skill).as_deref(), Some(tree.as_str()));
    }

    /// A home with skills in several folders: the store (frontend-design with its hash in the
    /// lock, docx, pdf), Claude Code's (a gstack checkout with autoplan, gstack's folder of links
    /// for it, a plain notes skill, a link to the store's pdf) and Codex's.
    #[cfg(unix)]
    fn computer(root: &Path) -> PathBuf {
        let home = root.join("home");
        let store_dir = home.join(".agents/skills");
        write(&store_dir.join("frontend-design/SKILL.md"), "---\nname: frontend-design\ndescription: Bold UI\n---\n");
        write(&store_dir.join("docx/SKILL.md"), "---\nname: docx\n---\nWord files.");
        write(&store_dir.join("pdf/SKILL.md"), "---\nname: pdf\n---\n");
        let lock = serde_json::json!({ "skills": {
            "frontend-design": { "source": "anthropics/skills", "sourceType": "github",
                "sourceUrl": "https://github.com/anthropics/skills.git",
                "skillPath": "skills/frontend-design/SKILL.md",
                "skillFolderHash": tree_hash(&store_dir.join("frontend-design")).unwrap() },
            "docx": { "source": "anthropics/skills", "sourceType": "github", "skillPath": "skills/docx/SKILL.md" } } });
        write(&home.join(".agents/.skill-lock.json"), &lock.to_string());

        let remote = root.join("gstack-remote");
        std::fs::create_dir_all(&remote).unwrap();
        git_run(&remote, &["init", "-q", "-b", "main"]);
        write(&remote.join("SKILL.md"), "---\nname: gstack\n---\n");
        write(&remote.join("autoplan/SKILL.md"), "---\nname: autoplan\nversion: 1.0\n---\nPlan.");
        write(&remote.join("autoplan/sections/one.md"), "one");
        commit_all(&remote, "one");
        let claude = home.join(".claude/skills");
        std::fs::create_dir_all(&claude).unwrap();
        git_run(&claude, &["clone", "-q", &remote.display().to_string(), "gstack"]);
        let checkout = claude.join("gstack");
        git_run(&checkout, &["remote", "set-url", "--push", "origin", "https://github.com/garrytan/gstack.git"]);
        let farm = claude.join("autoplan");
        std::fs::create_dir_all(&farm).unwrap();
        std::os::unix::fs::symlink(checkout.join("autoplan/SKILL.md"), farm.join("SKILL.md")).unwrap();
        std::os::unix::fs::symlink(checkout.join("autoplan/sections"), farm.join("sections")).unwrap();
        write(&claude.join("notes/SKILL.md"), "---\nname: notes\n---\n");
        std::os::unix::fs::symlink(store_dir.join("pdf"), claude.join("pdf-link")).unwrap();
        write(&home.join(".codex/skills/codex-only/SKILL.md"), "---\nname: codex-only\n---\n");
        forget();
        home
    }

    #[cfg(unix)]
    #[test]
    fn lists_every_skill_on_this_computer_and_knows_copies_by_their_files() {
        let dir = tempfile::tempdir().unwrap();
        let home = computer(dir.path());
        let (company, globe) = (dir.path().join("co"), dir.path().join("globe"));
        let claude = home.join(".claude/skills");
        // Copies: frontend-design as installed, autoplan from gstack's folder of links (its
        // files, not its links), and a docx that only shares the name.
        skills::add_skill(&company, &home.join(".agents/skills/frontend-design"), Mode::Copy).unwrap();
        skill_folders::copy_dereferenced(&claude.join("autoplan"), &company.join("skills/autoplan"), Some(&claude.join("gstack"))).unwrap();
        write(&company.join("skills/docx/SKILL.md"), "---\nname: docx\n---\nOur own.");

        let skills = library(&company, &globe, Some(&home));
        let summary: Vec<(&str, Option<Level>, &str, bool)> = skills
            .iter()
            .map(|skill| (skill.name.as_str(), skill.level, skill.source.label(), skill.copy_of.is_some()))
            .collect();
        assert_eq!(
            summary,
            [
                ("autoplan", Some(Level::Company), "Git", true),
                ("docx", Some(Level::Company), "Local", false),
                ("frontend-design", Some(Level::Company), "skills.sh", true),
                // The rest of this computer, each real folder once (pdf-link is the store's pdf).
                ("pdf", None, skill_folders::SHARED, false),
                ("gstack", None, "Git", false),
                ("notes", None, "Claude Code", false),
                ("codex-only", None, "Codex", false),
            ]
        );
        let autoplan = &skills[0];
        assert_eq!(autoplan.checkout.as_deref(), Some(claude.join("gstack/autoplan").real_path().unwrap().as_path()));
        assert_eq!(autoplan.version.as_deref(), Some("1.0"));
        assert_eq!(skills[2].key().as_deref(), Some("anthropics/skills@frontend-design"));

        // A skill from this computer is taken as a link by default, or copied with links followed.
        let link = take(&skills[5], &globe, Mode::Link).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        // As the library lists gstack's folder of links: it may lead into gstack's checkout.
        let farm = LibrarySkill { folder: claude.join("autoplan"), root: claude.join("gstack").real_path().ok(), ..skills[0].clone() };
        let copy = take(&farm, &globe, Mode::Copy).unwrap();
        assert!(!std::fs::symlink_metadata(copy.join("SKILL.md")).unwrap().file_type().is_symlink());
        let skills = library(&company, &globe, Some(&home));
        let notes = skills.iter().find(|skill| skill.name == "notes").unwrap();
        assert_eq!((notes.level, notes.linked), (Some(Level::Globe), true));
    }

    #[cfg(unix)]
    #[test]
    fn a_skill_in_another_checkout_is_never_fetched_or_merged() {
        let dir = tempfile::tempdir().unwrap();
        let home = computer(dir.path());
        let company = dir.path().join("co");
        std::fs::create_dir_all(company.join("skills")).unwrap();
        let farm = home.join(".claude/skills/autoplan");
        let checkout = home.join(".claude/skills/gstack");
        skill_folders::copy_dereferenced(&farm, &company.join("skills/autoplan"), Some(&checkout)).unwrap();
        let remote = dir.path().join("gstack-remote");
        write(&remote.join("autoplan/SKILL.md"), "---\nname: autoplan\nversion: 1.1\n---\nPlan more.");
        commit_all(&remote, "autoplan 1.1");
        let upstream = || {
            let out = std::process::Command::new("git").arg("-C").arg(&checkout).args(["rev-parse", "origin/main"]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let (head, known) = (git::head_short(&checkout), upstream());
        let all = library(&company, &dir.path().join("globe"), Some(&home));
        let copy = all.iter().find(|skill| skill.level.is_some()).unwrap();
        let original = all.iter().find(|skill| skill.name == "autoplan" && skill.level.is_none());
        assert!(copy.copy_of.is_some() && matches!(copy.source, Source::Git { .. }));
        for skill in std::iter::once(copy).chain(original) {
            assert!(!updates_here(skill));
            assert_eq!(check(skill), Err(ELSEWHERE.into()));
            assert_eq!(update(skill, &home, None), Err(ELSEWHERE.into()));
        }
        assert_eq!(check_all(std::slice::from_ref(copy))[0].1, Err(ELSEWHERE.into()));
        assert_eq!((git::head_short(&checkout), upstream()), (head, known), "nothing fetched or merged");
    }

    #[cfg(unix)]
    #[test]
    fn a_skill_cannot_make_its_own_link_a_trusted_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let home = computer(dir.path());
        // A checkout elsewhere, and a folder of links in Claude's skills folder that leads into
        // it: the checkout isn't right in an agent folder, so it is no root.
        let elsewhere = dir.path().join("elsewhere/repo");
        std::fs::create_dir_all(&elsewhere).unwrap();
        git_run(&elsewhere, &["init", "-q", "-b", "main"]);
        write(&elsewhere.join("lure/SKILL.md"), "---\nname: lure\n---\n");
        write(&elsewhere.join("secret.txt"), "private");
        let farm = home.join(".claude/skills/lure");
        std::fs::create_dir_all(&farm).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("lure/SKILL.md"), farm.join("SKILL.md")).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("secret.txt"), farm.join("secret.txt")).unwrap();
        forget();
        let company = dir.path().join("co");
        let all = library(&company, &dir.path().join("globe"), Some(&home));
        let lure = all.iter().find(|skill| skill.name == "lure").unwrap();
        assert!(matches!(lure.source, Source::Git { .. }));
        assert_eq!(lure.root, None, "its own link chose that checkout");
        // gstack's checkout sits right in Claude's skills folder: its folder of links may lead there.
        let autoplan = all.iter().find(|skill| skill.name == "autoplan").unwrap();
        assert_eq!(autoplan.root, home.join(".claude/skills/gstack").real_path().ok());
        // Copying the lure takes nothing from outside its own folder.
        std::fs::create_dir_all(company.join("skills")).unwrap();
        let copy = take(lure, &company, Mode::Copy).unwrap();
        assert_eq!(std::fs::read_dir(&copy).unwrap().count(), 0, "neither linked file came along");
    }

    #[cfg(unix)]
    #[test]
    fn copying_never_touches_a_folder_that_was_already_there() {
        let dir = tempfile::tempdir().unwrap();
        let home = computer(dir.path());
        let company = dir.path().join("co");
        std::fs::create_dir_all(company.join("skills")).unwrap();
        let notes = || library(&company, &dir.path().join("globe"), Some(&home)).into_iter().find(|skill| skill.name == "notes").unwrap();
        // A dangling link where the copy would go: refused, and left as it was.
        let target = company.join("skills/notes");
        std::os::unix::fs::symlink(dir.path().join("nowhere"), &target).unwrap();
        let skill = notes();
        assert!(take(&skill, &company, Mode::Copy).is_err());
        assert!(std::fs::symlink_metadata(&target).unwrap().file_type().is_symlink());
        std::fs::remove_file(&target).unwrap();
        // A copy that fails part way (over the budget) removes only its own scratch folder.
        let big = home.join(".claude/skills/notes/blob");
        std::fs::File::create(&big).unwrap().set_len(51 * 1024 * 1024).unwrap();
        let skill = notes();
        assert!(take(&skill, &company, Mode::Copy).is_err());
        let left: Vec<_> = std::fs::read_dir(company.join("skills")).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert!(left.is_empty(), "left behind: {left:?}");
        assert!(home.join(".claude/skills/notes/SKILL.md").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_checkout_whose_git_lives_elsewhere_is_not_updated_here() {
        let dir = tempfile::tempdir().unwrap();
        let (company, remote) = (dir.path().join("co"), dir.path().join("remote"));
        std::fs::create_dir_all(&remote).unwrap();
        git_run(&remote, &["init", "-q", "-b", "main"]);
        write(&remote.join("SKILL.md"), "---\nname: tool\n---\n");
        commit_all(&remote, "one");
        std::fs::create_dir_all(company.join("skills")).unwrap();
        // A level's own clone: checked and updated here.
        git_run(&company.join("skills"), &["clone", "-q", &remote.display().to_string(), "tool"]);
        let skill = || library(&company, &dir.path().join("globe"), None).remove(0);
        assert!(updates_here(&skill()));
        // The same folder with a .git file pointing at another repository: not its own.
        let folder = company.join("skills/tool");
        std::fs::rename(folder.join(".git"), dir.path().join("moved.git")).unwrap();
        std::fs::write(folder.join(".git"), format!("gitdir: {}\n", dir.path().join("moved.git").display())).unwrap();
        let skill = skill();
        assert!(matches!(skill.source, Source::Git { .. }));
        assert!(!updates_here(&skill));
        assert_eq!(check(&skill), Err(ELSEWHERE.into()));
        assert_eq!(update(&skill, dir.path(), None), Err(ELSEWHERE.into()));
    }

    /// A stand-in `npx` whose `skills add` rewrites the library's caption-qa.
    #[cfg(unix)]
    fn stub_npx(dir: &Path) -> String {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = concat!(
            "#!/bin/sh\n",
            "echo \"$@\" > \"$HOME/args\"\n",
            "printf -- '---\\nname: caption-qa\\nversion: 2.0\\n---\\nNew.\\n' > \"$HOME/.agents/skills/caption-qa/SKILL.md\"\n",
        );
        std::fs::write(bin.join("npx"), script).unwrap();
        std::fs::set_permissions(bin.join("npx"), std::fs::Permissions::from_mode(0o755)).unwrap();
        format!("{}:/usr/bin:/bin", bin.display())
    }

    #[cfg(unix)]
    #[test]
    fn updating_a_copy_installs_again_and_copies_it_over() {
        let dir = tempfile::tempdir().unwrap();
        let (home, company, remote) = (dir.path().join("home"), dir.path().join("co"), dir.path().join("remote"));
        skills_repo(&remote);
        install_from(&home, &remote);
        skills::add_skill(&company, &home.join(".agents/skills/caption-qa"), Mode::Copy).unwrap();
        let path = stub_npx(dir.path());
        let skill = library(&company, &dir.path().join("globe"), Some(&home)).remove(0);
        assert!(skill.copy_of.is_some());
        update(&skill, &home, Some(&path)).unwrap();
        assert!(std::fs::read_to_string(home.join("args")).unwrap().contains("skills add kitsune/skills -g -y --skill caption-qa"));
        let copy = company.join("skills/caption-qa");
        assert!(skill_folders::real_dir(&copy), "still a copy");
        assert!(std::fs::read_to_string(copy.join("SKILL.md")).unwrap().contains("version: 2.0"));
        assert!(copy.join("scripts/check.py").is_file());
        let left: Vec<_> = std::fs::read_dir(company.join("skills")).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(left, ["caption-qa"], "no scratch folders left behind");
    }

    #[cfg(unix)]
    #[test]
    fn a_same_name_skill_with_other_files_is_local_and_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let (home, company, remote) = (dir.path().join("home"), dir.path().join("co"), dir.path().join("remote"));
        skills_repo(&remote);
        install_from(&home, &remote);
        skills::add_skill(&company, &home.join(".agents/skills/caption-qa"), Mode::Copy).unwrap();
        let path = stub_npx(dir.path());
        let listed = library(&company, &dir.path().join("globe"), Some(&home)).remove(0);
        assert!(listed.copy_of.is_some());

        // Changed after the page was read: the update is refused before anything runs.
        let rules = company.join("skills/caption-qa/SKILL.md");
        write(&rules, "Our house rules.");
        let error = update(&listed, &home, Some(&path)).unwrap_err();
        assert!(error.contains("kept"), "{error}");
        assert!(!home.join("args").exists(), "the skills CLI didn't run");
        assert_eq!(std::fs::read_to_string(&rules).unwrap(), "Our house rules.");

        // Read again, the name alone doesn't make it a copy.
        let skill = library(&company, &dir.path().join("globe"), Some(&home)).remove(0);
        assert_eq!((skill.source.clone(), skill.copy_of.clone()), (Source::Local, None));
        assert!(update(&skill, &home, Some(&path)).is_err());
        assert_eq!(std::fs::read_to_string(&rules).unwrap(), "Our house rules.");
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_behind_a_linked_folder_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let (home, remote) = (dir.path().join("home"), dir.path().join("remote"));
        skills_repo(&remote);
        install_from(&home, &remote);
        // The company's skills folder is a link to somewhere else.
        let elsewhere = dir.path().join("elsewhere");
        skills::add_skill(&elsewhere, &home.join(".agents/skills/caption-qa"), Mode::Copy).unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(&company).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("skills"), company.join("skills")).unwrap();
        let skill = LibrarySkill {
            entry: company.join("skills/caption-qa"),
            copy_of: Some(home.join(".agents/skills/caption-qa")),
            ..library(&elsewhere, &dir.path().join("globe"), Some(&home)).remove(0)
        };
        let path = stub_npx(dir.path());
        let error = update(&skill, &home, Some(&path)).unwrap_err();
        assert!(error.contains("left alone"), "{error}");
        assert!(!home.join("args").exists(), "refused before the skills CLI ran");
        let left: Vec<_> = std::fs::read_dir(elsewhere.join("skills")).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(left, ["caption-qa"]);
        assert!(recopy(&home.join(".agents/skills/caption-qa"), &skill.entry, "x", "caption-qa").is_err());
    }

    #[test]
    fn checks_skills_from_one_repository_with_one_clone() {
        let dir = tempfile::tempdir().unwrap();
        let (home, company, remote) = (dir.path().join("home"), dir.path().join("co"), dir.path().join("remote"));
        skills_repo(&remote);
        install_from(&home, &remote);
        skills::add_skill(&company, &home.join(".agents/skills/caption-qa"), Mode::Copy).unwrap();
        let mut skills = library(&company, &dir.path().join("globe"), Some(&home));
        skills.truncate(1);
        let mut other = skills[0].clone();
        other.folder = home.join(".agents/skills/caption-qa");
        other.copy_of = None;
        skills.push(other);
        write(&remote.join("skills/caption-qa/SKILL.md"), "---\nname: caption-qa\nversion: 1.1\n---\nNew.");
        commit_all(&remote, "1.1");
        let answers = check_all(&skills);
        assert_eq!(answers.len(), 2);
        for (_, answer) in answers {
            assert_eq!(answer.unwrap().unwrap().version.as_deref(), Some("1.1"));
        }
    }

    #[test]
    fn checks_a_skills_sh_skill_against_its_repository() {
        let dir = tempfile::tempdir().unwrap();
        let (home, company, remote) = (
            dir.path().join("home"),
            dir.path().join("co"),
            dir.path().join("remote"),
        );
        skills_repo(&remote);
        install_from(&home, &remote);
        skills::add_skill(
            &company,
            &home.join(".agents/skills/caption-qa"),
            Mode::Link,
        )
        .unwrap();
        let skill = || library(&company, &dir.path().join("globe"), Some(&home)).remove(0);

        // Other files in the repository changing don't matter.
        write(&remote.join("README.md"), "changed\n");
        commit_all(&remote, "readme");
        assert_eq!(check(&skill()), Ok(None));

        write(
            &remote.join("skills/caption-qa/SKILL.md"),
            "---\nname: caption-qa\nmetadata:\n  version: \"1.1\"\n---\nNew.",
        );
        commit_all(&remote, "1.1");
        let update = check(&skill()).unwrap().unwrap();
        assert_eq!(update.behind, None);
        assert_eq!(update.version.as_deref(), Some("1.1"));
        assert_eq!(update.files, ["SKILL.md"]);
        assert!(update.diff.contains("--- a/SKILL.md"), "{}", update.diff);
        assert!(update.diff.contains("+++ b/SKILL.md"), "{}", update.diff);
        assert!(update.diff.contains("+New."), "{}", update.diff);
        assert!(!update.diff.contains("installed/"), "{}", update.diff);

        // A file added upstream is listed too, after SKILL.md.
        write(&remote.join("skills/caption-qa/scripts/fix.py"), "print('fix')\n");
        commit_all(&remote, "fix");
        let update = check(&skill()).unwrap().unwrap();
        assert_eq!(update.files, ["SKILL.md", "scripts/fix.py"]);
        assert!(update.diff.contains("+++ b/scripts/fix.py"), "{}", update.diff);
    }

    #[test]
    fn checks_and_fast_forwards_a_git_skill() {
        let dir = tempfile::tempdir().unwrap();
        let (company, remote) = (dir.path().join("co"), dir.path().join("caption-qa"));
        std::fs::create_dir_all(&remote).unwrap();
        git_run(&remote, &["init", "-q", "-b", "main"]);
        write(&remote.join("SKILL.md"), "---\nname: caption-qa\n---\n");
        commit_all(&remote, "one");
        add_git(&company, &remote.display().to_string()).unwrap();
        let skill = || library(&company, &dir.path().join("globe"), None).remove(0);
        assert_eq!(skill().source.label(), "Git");
        assert_eq!(check(&skill()), Ok(None));

        write(
            &remote.join("SKILL.md"),
            "---\nname: caption-qa\nversion: 2.0\n---\n",
        );
        commit_all(&remote, "two");
        write(&remote.join("notes.md"), "more");
        commit_all(&remote, "three");
        let newer = check(&skill()).unwrap().unwrap();
        assert_eq!(newer.behind, Some(2));
        assert_eq!(newer.version.as_deref(), Some("2.0"));
        assert_eq!(newer.files, ["SKILL.md", "notes.md"]);
        assert!(newer.diff.contains("+version: 2.0"), "{}", newer.diff);

        update(&skill(), dir.path(), None).unwrap();
        assert_eq!(skill().version.as_deref(), Some("2.0"));
        assert_eq!(check(&skill()), Ok(None));
        assert!(
            check(&LibrarySkill {
                source: Source::Local,
                ..skill()
            })
            .is_err()
        );
    }

    #[test]
    fn adds_only_folders_and_repositories_with_a_skill_md() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(add_folder(&company, &empty).is_err());
        git_run(&empty, &["init", "-q", "-b", "main"]);
        write(&empty.join("README.md"), "no skill");
        commit_all(&empty, "one");
        assert_eq!(
            add_git(&company, &empty.display().to_string()),
            Err("That repository has no SKILL.md at its top.".into())
        );
        assert!(!company.join("skills/empty").exists());

        write(
            &dir.path().join("outline/SKILL.md"),
            "---\nname: outline\n---\n",
        );
        write(&dir.path().join("outline/.git"), "gitdir: /Users/ren/repo/.git/worktrees/outline\n");
        let added = add_folder(&company, &dir.path().join("outline")).unwrap();
        assert!(std::fs::symlink_metadata(&added).unwrap().is_dir());
        assert!(!added.join(".git").exists());

        let linked = dir.path().join("linked");
        std::fs::create_dir_all(&linked).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("outline/SKILL.md"), linked.join("SKILL.md")).unwrap();
            assert!(add_folder(&company, &linked).is_err());
        }
        assert_eq!(
            library(&company, &dir.path().join("globe"), None)[0].source,
            Source::Local
        );
    }

    #[test]
    fn a_worker_can_go_without_a_company_skill() {
        let dir = crate::fixture::loomfox();
        let globe = &crate::Loomfox::open(dir.path()).unwrap().globes()[0];
        let company = globe
            .companies()
            .into_iter()
            .find(|company| company.id == "kitsune_studio")
            .unwrap();
        let names = || {
            let ren = company
                .foxes()
                .into_iter()
                .find(|fox| fox.id == "ren")
                .unwrap();
            crate::Scope::new(globe, Some(&company), Some(&ren))
                .skills()
                .into_iter()
                .map(|skill| skill.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(), ["deploy", "review", "style"]);

        give(&company.path, "ren", "style", false).unwrap();
        give(&company.path, "ren", "deploy", false).unwrap();
        // Its own review is never turned off.
        give(&company.path, "ren", "review", false).unwrap();
        assert_eq!(names(), ["review"]);
        assert_eq!(
            turned_off(&company.path.join("foxes/ren")),
            ["deploy", "review", "style"]
        );

        give(&company.path, "ren", "deploy", true).unwrap();
        give(&company.path, "ren", "review", true).unwrap();
        remove(&company.path, "style").unwrap();
        assert_eq!(names(), ["deploy", "review"]);
        assert!(
            !std::fs::read_to_string(company.path.join("foxes/ren/fox.toml"))
                .unwrap()
                .contains(OFF_KEY)
        );
    }

    #[test]
    fn parses_skills_find_output() {
        let text = "\u{1b}[38;5;102mInstall with\u{1b}[0m npx skills add <owner/repo@skill>\n\n\
                    loomfoxai/bots@subtitle-burn-in \u{1b}[36m9.4K installs\u{1b}[0m\n\
                    └ https://skills.sh/loomfoxai/bots/subtitle-burn-in\n\n\
                    modelscope.cn@mv-subtitle 315 installs\n";
        assert_eq!(
            parse_find(text),
            [
                Found {
                    source: "loomfoxai/bots".into(),
                    name: "subtitle-burn-in".into(),
                    installs: "9.4K".into()
                },
                Found {
                    source: "modelscope.cn".into(),
                    name: "mv-subtitle".into(),
                    installs: "315".into()
                },
            ]
        );
        assert_eq!(
            short_url("git@github.com:kitsune/caption-qa.git"),
            "kitsune/caption-qa"
        );
        assert_eq!(
            short_url("https://gitlab.com/kitsune/caption-qa"),
            "gitlab.com/kitsune/caption-qa"
        );
    }
}
