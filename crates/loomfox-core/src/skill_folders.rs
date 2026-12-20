//! Where skills live on this computer: the skills.sh store (`~/.agents/skills`) and the global
//! skills folder of every agent the skills CLI knows (its agent table, mirrored here), plus
//! Loomfox's own `~/.loomfox/skills` and Codex's older `~/.codex/skills`.
//!
//! Also the comparisons a copy is matched by: [`content_hash`] follows links (a skill folder
//! made of links into a checkout, as gstack installs them, hashes like a plain copy of it) and
//! ignores file modes, and [`copy_dereferenced`] makes such a plain copy.

use std::collections::HashMap;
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

/// A hash of `folder`'s files and their contents, following links and ignoring file modes, so
/// a plain copy and a folder of links to the same files hash alike. `.git` and `.DS_Store` are
/// left out, and empty folders. None if it can't be read or holds nothing. Kept while no file
/// under it changes.
pub fn content_hash(folder: &Path) -> Option<String> {
    type Hashes = HashMap<PathBuf, (Stamp, Option<String>)>;
    static CACHE: Mutex<Option<Hashes>> = Mutex::new(None);
    let stamp = stamp(folder)?;
    if let Ok(cache) = CACHE.lock()
        && let Some((known, hash)) = cache.as_ref().and_then(|cache| cache.get(folder))
        && *known == stamp
    {
        return hash.clone();
    }
    let hash = content_hash_now(folder);
    if let Ok(mut cache) = CACHE.lock() {
        cache.get_or_insert_with(HashMap::new).insert(folder.to_path_buf(), (stamp, hash.clone()));
    }
    hash
}

/// [`content_hash`], read now: what a write decides by.
pub fn content_hash_now(folder: &Path) -> Option<String> {
    hash_dir(folder, 0).ok()?.map(|id| id.iter().map(|byte| format!("{byte:02x}")).collect())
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
    name == ".git" || name == ".DS_Store"
}

fn hash_dir(dir: &Path, depth: usize) -> std::io::Result<Option<[u8; 20]>> {
    if depth > MAX_DEPTH {
        return Err(std::io::Error::other("folders nest too deep"));
    }
    let mut entries: Vec<(Vec<u8>, [u8; 20])> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if skipped(&name) {
            continue;
        }
        let path = entry.path();
        // Follows links: a broken one is left out.
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        let name = name.to_string_lossy().into_owned();
        if meta.is_dir() {
            if let Some(id) = hash_dir(&path, depth + 1)? {
                entries.push((format!("D{name}/").into_bytes(), id));
            }
        } else if meta.is_file() {
            entries.push((format!("F{name}").into_bytes(), sha1(&[&std::fs::read(&path)?])));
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

/// How many files are under a folder (links followed), their total size and the newest change.
type Stamp = (usize, u64, Option<SystemTime>);

fn stamp(folder: &Path) -> Option<Stamp> {
    fn walk(dir: &Path, depth: usize, out: &mut Stamp) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        for entry in std::fs::read_dir(dir).ok()?.filter_map(Result::ok) {
            if skipped(&entry.file_name()) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(entry.path()) else { continue };
            let changed = meta.modified().ok();
            if changed > out.2 {
                out.2 = changed;
            }
            if meta.is_dir() {
                walk(&entry.path(), depth + 1, out)?;
            } else {
                out.0 += 1;
                out.1 += meta.len();
            }
        }
        Some(())
    }
    let mut out = (0, 0, std::fs::metadata(folder).ok()?.modified().ok());
    walk(folder, 0, &mut out)?;
    Some(out)
}

/// Copies `source` to the new folder `target` with links followed: each file is copied as a
/// file, each linked folder as a folder. `.git` and `.DS_Store` are left out. `target` must not
/// exist.
pub fn copy_dereferenced(source: &Path, target: &Path) -> std::io::Result<()> {
    fn copy(source: &Path, target: &Path, depth: usize) -> std::io::Result<()> {
        if depth > MAX_DEPTH {
            return Err(std::io::Error::other("folders nest too deep"));
        }
        std::fs::create_dir(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            if skipped(&entry.file_name()) {
                continue;
            }
            let (from, to) = (entry.path(), target.join(entry.file_name()));
            let Ok(meta) = std::fs::metadata(&from) else { continue };
            if meta.is_dir() {
                copy(&from, &to, depth + 1)?;
            } else if meta.is_file() {
                let mut reader = std::fs::File::open(&from)?;
                let mut writer = std::fs::OpenOptions::new().write(true).create_new(true).open(&to)?;
                std::io::copy(&mut reader, &mut writer)?;
                writer.set_permissions(meta.permissions())?;
            }
        }
        Ok(())
    }
    copy(source, target, 0)
}

/// Whether `path` is a folder itself, not a link to one.
pub fn real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let checkout = dir.path().join("gstack/autoplan");
        write(&checkout.join("SKILL.md"), "---\nname: autoplan\n---\n");
        write(&checkout.join("sections/one.md"), "one");
        // As gstack installs a skill: a folder of links into its checkout.
        let farm = dir.path().join("claude/autoplan");
        std::fs::create_dir_all(&farm).unwrap();
        std::os::unix::fs::symlink(checkout.join("SKILL.md"), farm.join("SKILL.md")).unwrap();
        std::os::unix::fs::symlink(checkout.join("sections"), farm.join("sections")).unwrap();
        let copy = dir.path().join("company/autoplan");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        copy_dereferenced(&farm, &copy).unwrap();
        assert!(!std::fs::symlink_metadata(copy.join("SKILL.md")).unwrap().file_type().is_symlink());
        assert!(real_dir(&copy.join("sections")));
        assert_eq!(content_hash(&copy), content_hash(&farm));
        assert_eq!(content_hash(&copy), content_hash(&checkout));
        write(&copy.join("sections/one.md"), "changed");
        assert_ne!(content_hash(&copy), content_hash(&farm));
        write(&copy.join(".DS_Store"), "x");
        assert_eq!(content_hash(&copy), content_hash_now(&copy));
    }
}
