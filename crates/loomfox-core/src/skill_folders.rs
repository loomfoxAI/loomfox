//! Where skills live on this computer: the skills.sh store (`~/.agents/skills`) and the global
//! skills folder of every agent the skills CLI knows (its agent table, mirrored here), plus
//! Loomfox's own `~/.loomfox/skills` and Codex's older `~/.codex/skills`.
//!
//! Also the comparisons a copy is matched by: [`content_hash`] follows links (a skill folder
//! made of links into a checkout, as gstack installs them, hashes like a plain copy of it) and
//! ignores file modes, and [`copy_dereferenced`] makes such a plain copy.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// One agent's global skills folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentFolder {
    /// The agent's name, as the skills CLI shows it ("Claude Code").
    pub agent: &'static str,
    pub dir: PathBuf,
}

/// What the shared `~/.agents/skills` is called as a skill's source when the lock doesn't name
/// one: many agents read it (Codex, Cline, Warp, Zed, ...).
pub const SHARED: &str = "Shared agent folder";

/// The skills CLI's agents with their own global folder, relative to the home folder (from its
/// agent table; agents that read the shared `~/.agents/skills` are covered by it). Claude Code's
/// comes from [`crate::agents::claude_home`].
const AGENT_DIRS: &[(&str, &str)] = &[
    ("Loomfox", ".loomfox/skills"),
    ("Codex", ".codex/skills"),
    ("Cursor", ".cursor/skills"),
    ("Gemini CLI", ".gemini/skills"),
    ("GitHub Copilot", ".copilot/skills"),
    ("Droid", ".factory/skills"),
    ("Windsurf", ".codeium/windsurf/skills"),
    ("OpenCode", ".config/opencode/skills"),
    ("Amp", ".config/agents/skills"),
    ("Goose", ".config/goose/skills"),
    ("Crush", ".config/crush/skills"),
    ("Devin for Terminal", ".config/devin/skills"),
    ("Kimchi", ".config/kimchi/harness/skills"),
    ("AiderDesk", ".aider-desk/skills"),
    ("Antigravity", ".gemini/config/skills"),
    ("AstrBot", ".astrbot/data/skills"),
    ("Autohand Code CLI", ".autohand/skills"),
    ("Augment", ".augment/skills"),
    ("IBM Bob", ".bob/skills"),
    ("OpenClaw", ".openclaw/skills"),
    ("OpenClaw", ".clawdbot/skills"),
    ("OpenClaw", ".moltbot/skills"),
    ("CodeArts Agent", ".codeartsdoer/skills"),
    ("CodeBuddy", ".codebuddy/skills"),
    ("Codemaker", ".codemaker/skills"),
    ("Code Studio", ".codestudio/skills"),
    ("Command Code", ".commandcode/skills"),
    ("Continue", ".continue/skills"),
    ("Cortex Code", ".snowflake/cortex/skills"),
    ("Deep Agents", ".deepagents/agent/skills"),
    ("Firebender", ".firebender/skills"),
    ("ForgeCode", ".forge/skills"),
    ("Grok Build", ".grok/skills"),
    ("Hermes Agent", ".hermes/skills"),
    ("inference.sh", ".inferencesh/skills"),
    ("Jazz", ".jazz/skills"),
    ("Junie", ".junie/skills"),
    ("iFlow CLI", ".iflow/skills"),
    ("Kilo Code", ".kilo/skills"),
    ("Kiro CLI", ".kiro/skills"),
    ("Kode", ".kode/skills"),
    ("Lingma", ".lingma/skills"),
    ("MCPJam", ".mcpjam/skills"),
    ("MiniMax Code", ".minimax/skills"),
    ("Mistral Vibe", ".vibe/skills"),
    ("Moxby", ".moxby/skills"),
    ("Mux", ".mux/skills"),
    ("OpenHands", ".openhands/skills"),
    ("Ona", ".ona/skills"),
    ("Posit Assistant", ".posit/assistant/skills"),
    ("Qoder", ".qoder/skills"),
    ("Qoder CN", ".qoder-cn/skills"),
    ("Qwen Code", ".qwen/skills"),
    ("Reasonix", ".reasonix/skills"),
    ("Rovo Dev", ".rovodev/skills"),
    ("Roo Code", ".roo/skills"),
    ("Tabnine CLI", ".tabnine/agent/skills"),
    ("Terramind", ".terramind/skills"),
    ("Tinycloud", ".tinycloud/skills"),
    ("Trae", ".trae/skills"),
    ("Trae CN", ".trae-cn/skills"),
    ("ZCode", ".zcode/skills"),
    ("Zencoder", ".zencoder/skills"),
    ("Neovate", ".neovate/skills"),
    ("Pochi", ".pochi/skills"),
    ("AdaL", ".adal/skills"),
];

/// Every skills folder under `home`, the skills.sh store first, then Claude Code's, then the
/// rest; each folder once.
pub fn agent_folders(home: &Path) -> Vec<AgentFolder> {
    let mut out = vec![
        AgentFolder { agent: SHARED, dir: crate::skills::store(home).join("skills") },
        AgentFolder { agent: "Claude Code", dir: crate::agents::claude_home(home).join("skills") },
    ];
    for (agent, rel) in AGENT_DIRS {
        let dir = home.join(rel);
        if !out.iter().any(|known| known.dir == dir) {
            out.push(AgentFolder { agent, dir });
        }
    }
    out
}

/// The deepest a skill's folders (and links into folders) are followed.
const MAX_DEPTH: usize = 24;
/// The most files and folders one walk of a skill reads, and the most bytes of files.
const MAX_ENTRIES: usize = 10_000;
const MAX_BYTES: u64 = 50 * 1024 * 1024;

/// One walk through a skill's folder. A link is followed only when where it leads (resolved)
/// stays inside the skill's own folder or the checkout it comes from (`top`, which the caller
/// only passes for a checkout right in an agent's skills folder), and never through a folder
/// named `.git` at any depth; anything else is skipped. Each file is read through a handle that
/// must still be the file that was listed (device and inode). Each folder is read once (by device and inode), so a
/// loop of links ends, and the walk stops with an error past [`MAX_ENTRIES`] or [`MAX_BYTES`].
struct Walk {
    roots: Vec<PathBuf>,
    /// The skill's own folder's identity, checked like any folder's when it is read.
    root: Id,
    seen: HashSet<(u64, u64)>,
    entries: usize,
    bytes: u64,
}

/// What [`Walk::list`] found in a folder: a file (its size and identity), or a folder (its
/// identity).
enum Found {
    File(u64, Id),
    Dir(Id),
}

/// A file's or folder's device and inode.
type Id = (u64, u64);

#[cfg(unix)]
fn id(meta: &std::fs::Metadata) -> std::io::Result<Id> {
    use std::os::unix::fs::MetadataExt;
    Ok((meta.dev(), meta.ino()))
}

/// Without a file's identity nothing can be checked, so nothing is read.
#[cfg(not(unix))]
fn id(_meta: &std::fs::Metadata) -> std::io::Result<Id> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "a skill's files can't be checked here"))
}

/// Whether `name` is `.git`, in any case (a case-insensitive disk opens `.GIT` as `.git`).
fn is_git(name: &std::ffi::OsStr) -> bool {
    name.eq_ignore_ascii_case(".git")
}

/// Whether `path` goes through a folder named `.git`, in any case.
fn has_git(path: &Path) -> bool {
    path.components().any(|part| is_git(part.as_os_str()))
}

impl Walk {
    fn new(folder: &Path, top: Option<&Path>) -> std::io::Result<Walk> {
        let mut roots = vec![folder.canonicalize()?];
        if let Some(top) = top.and_then(|top| top.canonicalize().ok()) {
            roots.push(top);
        }
        if roots.iter().any(|root| has_git(root)) {
            return Err(std::io::Error::other("a skill inside a .git folder isn't read"));
        }
        let root = id(&std::fs::metadata(&roots[0])?)?;
        let mut walk = Walk { roots, root, seen: HashSet::new(), entries: 0, bytes: 0 };
        walk.seen.insert(root);
        Ok(walk)
    }

    fn inside(&self, real: &Path) -> bool {
        self.roots.iter().any(|root| real.starts_with(root)) && !has_git(real)
    }


    /// Counts `bytes` more against the budget.
    fn spend(&mut self, bytes: u64) -> std::io::Result<()> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > MAX_BYTES {
            return Err(std::io::Error::other("the skill's files are too big"));
        }
        Ok(())
    }

    /// The entries of `dir` (listed as `listed`) to walk, by name: links resolved and confined,
    /// folders seen before and anything that isn't a file or folder left out. `dir` must still
    /// lead inside the skill and be the folder that was listed, before and after it is read:
    /// a folder swapped since stops the walk.
    fn list(&mut self, dir: &Path, listed: Id, depth: usize) -> std::io::Result<Vec<(std::ffi::OsString, PathBuf, Found)>> {
        if depth > MAX_DEPTH {
            return Err(std::io::Error::other("folders nest too deep"));
        }
        let swapped = || std::io::Error::other(format!("{} changed while it was read", dir.display()));
        let real = dir.canonicalize()?;
        if !self.inside(&real) || id(&std::fs::metadata(&real)?)? != listed {
            return Err(swapped());
        }
        let mut names: Vec<_> = std::fs::read_dir(&real)?.map(|entry| entry.map(|entry| entry.file_name())).collect::<Result<_, _>>()?;
        if dir.canonicalize()? != real || id(&std::fs::metadata(&real)?)? != listed {
            return Err(swapped());
        }
        names.sort();
        let mut out = Vec::new();
        for name in names {
            if skipped(&name) {
                continue;
            }
            self.entries += 1;
            if self.entries > MAX_ENTRIES {
                return Err(std::io::Error::other("the skill has too many files"));
            }
            let path = dir.join(&name);
            let Ok(own) = std::fs::symlink_metadata(&path) else { continue };
            let meta = if own.file_type().is_symlink() {
                // A broken link, or one that leads out of the skill, is left out.
                match path.canonicalize() {
                    Ok(real) if self.inside(&real) => match std::fs::metadata(&real) {
                        Ok(meta) => meta,
                        Err(_) => continue,
                    },
                    _ => continue,
                }
            } else {
                own
            };
            if meta.is_dir() {
                let found = id(&meta)?;
                if self.seen.insert(found) {
                    out.push((name, path, Found::Dir(found)));
                }
            } else if meta.is_file() {
                out.push((name, path, Found::File(meta.len(), id(&meta)?)));
            }
        }
        Ok(out)
    }

    /// Streams the file at `path`, which was listed as `listed`, into `to`, counting what it
    /// reads against the budget. The open handle must still be that file (something swapped in
    /// since, a link included, is refused); its metadata comes from the handle.
    fn read_into(&mut self, path: &Path, listed: Id, to: &mut impl std::io::Write) -> std::io::Result<std::fs::Metadata> {
        use std::io::Read;
        let file = open_to_read(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || id(&meta)? != listed {
            return Err(std::io::Error::other(format!("{} changed while it was read", path.display())));
        }
        let left = MAX_BYTES.saturating_sub(self.bytes);
        let read = std::io::copy(&mut file.take(left + 1), to)?;
        self.spend(read)?;
        Ok(meta)
    }
}

/// Opens `path` to read without waiting: a pipe swapped in for a file doesn't block the walk.
fn open_to_read(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    options.open(path)
}

/// A hash of `folder`'s files and their contents, following links and ignoring file modes, so
/// a plain copy and a folder of links to the same files hash alike. Links are followed only
/// inside `folder` and the checkout it comes from (`top`); `.git` and `.DS_Store` are left out,
/// and empty folders. None if it can't be read, holds nothing or is too big (see [`Walk`]).
/// Kept while no file under it changes.
pub fn content_hash(folder: &Path, top: Option<&Path>) -> Option<String> {
    type Hashes = HashMap<(PathBuf, Option<PathBuf>), (Stamp, Option<String>)>;
    static CACHE: Mutex<Option<Hashes>> = Mutex::new(None);
    let stamp = stamp(folder, top)?;
    let key = (folder.to_path_buf(), top.map(Path::to_path_buf));
    if let Ok(cache) = CACHE.lock()
        && let Some((known, hash)) = cache.as_ref().and_then(|cache| cache.get(&key))
        && *known == stamp
    {
        return hash.clone();
    }
    let hash = content_hash_now(folder, top);
    if let Ok(mut cache) = CACHE.lock() {
        cache.get_or_insert_with(HashMap::new).insert(key, (stamp, hash.clone()));
    }
    hash
}

/// [`content_hash`], read now: what a write decides by.
pub fn content_hash_now(folder: &Path, top: Option<&Path>) -> Option<String> {
    let mut walk = Walk::new(folder, top).ok()?;
    let root = walk.root;
    hash_dir(&mut walk, folder, root, 0).ok()?.map(|id| id.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn sha1(parts: &[&[u8]]) -> [u8; 20] {
    use sha1::{Digest, Sha1};
    let mut hasher = Sha1::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

fn skipped(name: &std::ffi::OsStr) -> bool {
    is_git(name) || name == ".DS_Store"
}

fn hash_dir(walk: &mut Walk, dir: &Path, listed: Id, depth: usize) -> std::io::Result<Option<[u8; 20]>> {
    use sha1::{Digest, Sha1};
    let mut entries: Vec<(Vec<u8>, [u8; 20])> = Vec::new();
    for (name, path, found) in walk.list(dir, listed, depth)? {
        let name = name.to_string_lossy().into_owned();
        match found {
            Found::Dir(inner) => {
                if let Some(id) = hash_dir(walk, &path, inner, depth + 1)? {
                    entries.push((format!("D{name}/").into_bytes(), id));
                }
            }
            Found::File(_, listed) => {
                let mut hasher = Sha1::new();
                walk.read_into(&path, listed, &mut hasher)?;
                entries.push((format!("F{name}").into_bytes(), hasher.finalize().into()));
            }
        }
    }
    if entries.is_empty() {
        return Ok(None);
    }
    entries.sort_by(|a, b| a.0[1..].cmp(&b.0[1..]));
    let mut body = Vec::new();
    for (key, id) in entries {
        body.extend_from_slice(&key);
        body.push(0);
        body.extend_from_slice(&id);
    }
    Ok(Some(sha1(&[&body])))
}

/// How many files are under a folder (links followed as [`Walk`] allows), their total size and
/// the newest change.
type Stamp = (usize, u64, Option<SystemTime>);

fn stamp(folder: &Path, top: Option<&Path>) -> Option<Stamp> {
    fn walk_dir(walk: &mut Walk, dir: &Path, listed: Id, depth: usize, out: &mut Stamp) -> std::io::Result<()> {
        for (_, path, found) in walk.list(dir, listed, depth)? {
            let changed = std::fs::metadata(&path).ok().and_then(|meta| meta.modified().ok());
            if changed > out.2 {
                out.2 = changed;
            }
            match found {
                Found::Dir(inner) => walk_dir(walk, &path, inner, depth + 1, out)?,
                Found::File(len, _) => {
                    walk.spend(len)?;
                    out.0 += 1;
                    out.1 += len;
                }
            }
        }
        Ok(())
    }
    let mut walk = Walk::new(folder, top).ok()?;
    let mut out = (0, 0, std::fs::metadata(folder).ok()?.modified().ok());
    let root = walk.root;
    walk_dir(&mut walk, folder, root, 0, &mut out).ok()?;
    Some(out)
}

/// Copies `source` to the new folder `target` with links followed as [`Walk`] allows (inside
/// `source` and the checkout `top`): each file is copied as a file, each linked folder as a
/// folder. `.git` and `.DS_Store` are left out. `target` must not exist; a copy that runs over
/// the budget stops with an error, leaving what it made for the caller to clear.
pub fn copy_dereferenced(source: &Path, target: &Path, top: Option<&Path>) -> std::io::Result<()> {
    fn copy(walk: &mut Walk, source: &Path, listed: Id, target: &Path, depth: usize) -> std::io::Result<()> {
        std::fs::create_dir(target)?;
        for (name, from, found) in walk.list(source, listed, depth)? {
            let to = target.join(name);
            match found {
                Found::Dir(inner) => copy(walk, &from, inner, &to, depth + 1)?,
                Found::File(_, listed) => {
                    let mut writer = std::fs::OpenOptions::new().write(true).create_new(true).open(&to)?;
                    let meta = walk.read_into(&from, listed, &mut writer)?;
                    writer.set_permissions(meta.permissions())?;
                }
            }
        }
        Ok(())
    }
    let mut walk = Walk::new(source, top)?;
    let root = walk.root;
    copy(&mut walk, source, root, target, 0)
}

/// Whether `path` is a folder itself, not a link to one.
pub fn real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn lists_the_store_first_and_each_folder_once() {
        let home = Path::new("/home/ren");
        let folders = agent_folders(home);
        assert_eq!(folders[0], AgentFolder { agent: SHARED, dir: home.join(".agents/skills") });
        assert_eq!(folders[1].agent, "Claude Code");
        assert!(folders.iter().any(|folder| folder.dir == home.join(".codex/skills")));
        assert!(folders.iter().any(|folder| folder.dir == home.join(".loomfox/skills")));
        let mut dirs: Vec<&PathBuf> = folders.iter().map(|folder| &folder.dir).collect();
        dirs.sort();
        dirs.dedup();
        assert_eq!(dirs.len(), folders.len());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_of_links_hashes_like_a_copy_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("gstack");
        let checkout = top.join("autoplan");
        write(&checkout.join("SKILL.md"), "---\nname: autoplan\n---\n");
        write(&checkout.join("sections/one.md"), "one");
        // As gstack installs a skill: a folder of links into its checkout.
        let farm = dir.path().join("claude/autoplan");
        std::fs::create_dir_all(&farm).unwrap();
        std::os::unix::fs::symlink(checkout.join("SKILL.md"), farm.join("SKILL.md")).unwrap();
        std::os::unix::fs::symlink(checkout.join("sections"), farm.join("sections")).unwrap();
        let copy = dir.path().join("company/autoplan");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        copy_dereferenced(&farm, &copy, Some(&top)).unwrap();
        assert!(!std::fs::symlink_metadata(copy.join("SKILL.md")).unwrap().file_type().is_symlink());
        assert!(real_dir(&copy.join("sections")));
        assert_eq!(content_hash(&copy, None), content_hash(&farm, Some(&top)));
        assert_eq!(content_hash(&copy, None), content_hash(&checkout, None));
        // Without its checkout as a root, the farm's links lead outside it and are skipped.
        assert_eq!(content_hash(&farm, None), None);
        write(&copy.join("sections/one.md"), "changed");
        assert_ne!(content_hash(&copy, None), content_hash(&farm, Some(&top)));
        write(&copy.join(".DS_Store"), "x");
        assert_eq!(content_hash(&copy, None), content_hash_now(&copy, None));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_skill_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("skill");
        write(&skill.join("SKILL.md"), "---\nname: s\n---\n");
        let before = content_hash_now(&skill, None);
        write(&dir.path().join("secret/id_rsa"), "private key");
        std::os::unix::fs::symlink(dir.path().join("secret/id_rsa"), skill.join("key")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret"), skill.join("ssh")).unwrap();
        std::os::unix::fs::symlink("../skill/../secret/id_rsa", skill.join("relative")).unwrap();
        assert_eq!(content_hash_now(&skill, None), before, "links out of it change nothing");
        let copy = dir.path().join("copy");
        copy_dereferenced(&skill, &copy, None).unwrap();
        let mut names: Vec<_> = std::fs::read_dir(&copy).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["SKILL.md"], "nothing outside the skill is copied");
        // A checkout's .git is never read, even with the checkout as a root.
        let top = dir.path().join("repo");
        write(&top.join(".git/config"), "[core]");
        write(&top.join("s/SKILL.md"), "x");
        std::os::unix::fs::symlink(top.join(".git"), top.join("s/git")).unwrap();
        write(&dir.path().join("plain/SKILL.md"), "x");
        assert_eq!(content_hash_now(&top.join("s"), Some(&top)), content_hash_now(&dir.path().join("plain"), None));
    }

    #[cfg(unix)]
    #[test]
    fn a_loop_of_links_ends() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("skill");
        write(&skill.join("SKILL.md"), "x");
        std::os::unix::fs::symlink(&skill, skill.join("again")).unwrap();
        std::fs::create_dir_all(skill.join("a")).unwrap();
        std::os::unix::fs::symlink("..", skill.join("a/up")).unwrap();
        let hash = content_hash_now(&skill, None);
        assert!(hash.is_some());
        let copy = dir.path().join("copy");
        copy_dereferenced(&skill, &copy, None).unwrap();
        assert_eq!(content_hash_now(&copy, None), hash);
    }

    #[test]
    fn a_skill_over_the_budget_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let many = dir.path().join("many");
        std::fs::create_dir_all(&many).unwrap();
        for ix in 0..=MAX_ENTRIES {
            std::fs::write(many.join(format!("{ix}")), "").unwrap();
        }
        assert_eq!(content_hash_now(&many, None), None);
        assert_eq!(content_hash(&many, None), None);
        assert!(copy_dereferenced(&many, &dir.path().join("many-copy"), None).is_err());
        let big = dir.path().join("big");
        std::fs::create_dir_all(&big).unwrap();
        let file = std::fs::File::create(big.join("blob")).unwrap();
        file.set_len(MAX_BYTES + 1).unwrap();
        assert_eq!(content_hash_now(&big, None), None);
        assert!(copy_dereferenced(&big, &dir.path().join("big-copy"), None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_through_a_git_folder_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("skill");
        write(&skill.join("SKILL.md"), "x");
        let before = content_hash_now(&skill, None);
        write(&skill.join("vendor/.git/config"), "[core]");
        std::os::unix::fs::symlink(skill.join("vendor/.git/config"), skill.join("config")).unwrap();
        std::os::unix::fs::symlink(skill.join("vendor/.git"), skill.join("objects")).unwrap();
        assert_eq!(content_hash_now(&skill, None), before);
        // Nor is a skill read whose own folder is inside a .git folder.
        write(&dir.path().join("repo/.git/hooks/skill/SKILL.md"), "x");
        assert_eq!(content_hash_now(&dir.path().join("repo/.git/hooks/skill"), None), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_swapped_after_it_was_listed_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("skill");
        write(&skill.join("SKILL.md"), "x");
        let mut walk = Walk::new(&skill, None).unwrap();
        let root = walk.root;
        let listed = walk.list(&skill, root, 0).unwrap();
        let (_, path, Found::File(_, id)) = &listed[0] else { panic!("a file") };
        // Swapped for a link to another file between listing and reading.
        write(&dir.path().join("other"), "secret");
        std::fs::remove_file(path).unwrap();
        std::os::unix::fs::symlink(dir.path().join("other"), path).unwrap();
        let mut sink = Vec::new();
        assert!(walk.read_into(path, *id, &mut sink).is_err());
        assert!(sink.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_git_folder_in_any_case_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("skill");
        write(&skill.join("SKILL.md"), "x");
        let before = content_hash_now(&skill, None);
        write(&skill.join(".GIT/config"), "[core]");
        write(&skill.join("sub/.Git/HEAD"), "ref");
        std::os::unix::fs::symlink(skill.join(".GIT/config"), skill.join("config")).unwrap();
        std::os::unix::fs::symlink(skill.join(".GIT"), skill.join("objects")).unwrap();
        assert_eq!(content_hash_now(&skill, None), before);
        let copy = dir.path().join("copy");
        copy_dereferenced(&skill, &copy, None).unwrap();
        let mut names: Vec<_> = std::fs::read_dir(&copy).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["SKILL.md", "sub"]);
        assert_eq!(std::fs::read_dir(copy.join("sub")).unwrap().count(), 0, "its .Git left out");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_swapped_after_it_was_listed_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("skill");
        write(&skill.join("sub/one.md"), "one");
        let mut walk = Walk::new(&skill, None).unwrap();
        let root = walk.root;
        let listed = walk.list(&skill, root, 0).unwrap();
        let (_, path, Found::Dir(id)) = &listed[0] else { panic!("a folder") };
        // Swapped for a link to a folder outside the skill, then for another folder inside it.
        write(&dir.path().join("outside/secret"), "secret");
        std::fs::rename(path, skill.join("old")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("outside"), path).unwrap();
        assert!(walk.list(path, *id, 1).is_err());
        std::fs::remove_file(path).unwrap();
        std::fs::create_dir(path).unwrap();
        assert!(walk.list(path, *id, 1).is_err());
    }
}
