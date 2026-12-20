//! Managing skills and memories at a level (a fox, a company or a globe folder), and the skill
//! library.
//!
//! The library is the skills.sh store that `npx skills add -g` writes: canonical copies in
//! `~/.agents/skills/{name}/`, recorded in `~/.agents/.skill-lock.json` (source, URL, path, folder
//! hash, dates). Loomfox reads that store and installs into it by running the skills CLI itself,
//! so every agent the user installs skills for (Claude Code, Codex, Cursor, ...) gets them too, and
//! nothing is kept in a format of Loomfox's own. Loomfox's own folder, `~/.loomfox/skills/{name}`,
//! links to the canonical copy, as the skills CLI does for each agent's folder.
//!
//! A level takes a skill from the library or from another level either as a **link** (a symlink,
//! so it follows the original: the default) or as a **copy** it can change on its own.
//!
//! A level's skills are `skills/{name}/` (with `SKILL.md`) or a loose `skills/{name}.md`, either
//! of which may be a link. Writes never go through a link: new entries are created fresh, and
//! removing a linked skill removes the link, not what it points at.

use crate::platform::RealPath;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The user's home folder: `LOOMFOX_SKILLS_HOME` (for tests and screenshots) or `HOME`. The
/// library is `{home}/.agents`, Loomfox's own folder `{home}/.loomfox`.
pub fn home() -> Option<PathBuf> {
    std::env::var_os("LOOMFOX_SKILLS_HOME").or_else(crate::platform::home).map(PathBuf::from)
}

/// `{home}/.agents`: the skills.sh store, whose `skills/` is the library.
pub fn store(home: &Path) -> PathBuf {
    home.join(".agents")
}

/// One skill's entry in `.skill-lock.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LockEntry {
    /// `owner/repo`, a URL or a local path, as given to `skills add`.
    pub source: String,
    pub updated_at: String,
    /// `github`, `local`, ...
    pub source_type: String,
    /// The repository's URL, when the CLI recorded it.
    pub source_url: String,
    /// The skill's `SKILL.md` in its repository (`skills/{name}/SKILL.md`).
    pub skill_path: String,
    /// The repository's commit it was installed from.
    pub commit: String,
    pub installed_at: String,
    /// The git tree id of the skill's folder in its repository, as installed
    /// (`skillFolderHash`; see [`crate::skill_library::tree_hash`]).
    pub skill_folder_hash: String,
}

/// `.skill-lock.json` of the store: the agents last installed for, and each skill's entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lock {
    pub agents: Vec<String>,
    pub skills: BTreeMap<String, LockEntry>,
}

/// Reads `{home}/.agents/.skill-lock.json` (empty if missing or unreadable).
pub fn read_lock(home: &Path) -> Lock {
    let Some(text) = crate::read_regular(&store(home).join(".skill-lock.json")) else { return Lock::default() };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return Lock::default() };
    let agents = json["lastSelectedAgents"]
        .as_array()
        .map(|agents| agents.iter().filter_map(|agent| agent.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let skills = json["skills"]
        .as_object()
        .map(|skills| {
            skills
                .iter()
                .map(|(name, entry)| {
                    let text = |key: &str| entry[key].as_str().unwrap_or_default().to_string();
                    (
                        name.clone(),
                        LockEntry {
                            source: text("source"),
                            updated_at: text("updatedAt"),
                            source_type: text("sourceType"),
                            source_url: text("sourceUrl"),
                            skill_path: text("skillPath"),
                            commit: text("commit"),
                            installed_at: text("installedAt"),
                            skill_folder_hash: text("skillFolderHash"),
                        },
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    Lock { agents, skills }
}

/// How a level takes a skill that lives somewhere else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// A symlink to the original, so updates there show here.
    #[default]
    Link,
    /// A copy of its own.
    Copy,
}

/// A skill in one level's `skills/` folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelSkill {
    pub name: String,
    /// `SKILL.md` of a folder skill (the folder when it has none), or the loose `.md` file.
    pub path: PathBuf,
    /// The entry in `skills/` itself: what [`remove_skill`] removes.
    pub entry: PathBuf,
    /// Where it links to, when the entry is a symlink.
    pub link: Option<PathBuf>,
    /// A link whose target is gone.
    pub broken: bool,
    /// From the `description:` line of its front matter.
    pub description: Option<String>,
}

/// The skills in `level/skills/`, by name. Links are listed as links, broken ones included, so
/// they can be seen and removed.
pub fn level_skills(level: &Path) -> Vec<LevelSkill> {
    let Ok(read) = std::fs::read_dir(level.join("skills")) else { return Vec::new() };
    let mut skills: Vec<LevelSkill> = read
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let file_name = entry.file_name().into_string().ok()?;
            if file_name.starts_with('.') {
                return None;
            }
            let entry = entry.path();
            let link = std::fs::symlink_metadata(&entry)
                .ok()
                .filter(|meta| meta.file_type().is_symlink())
                .and_then(|_| std::fs::read_link(&entry).ok());
            let broken = link.is_some() && !entry.exists();
            let (name, path) = if entry.is_dir() {
                let skill_md = entry.join("SKILL.md");
                (file_name, if skill_md.is_file() { skill_md } else { entry.clone() })
            } else if let Some(stem) = file_name.strip_suffix(".md") {
                (stem.to_string(), entry.clone())
            } else if broken {
                (file_name, entry.clone())
            } else {
                return None;
            };
            let description = front_matter(&path).1;
            Some(LevelSkill { name, path, entry, link, broken, description })
        })
        .collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

/// `name:` and `description:` from a skill file's `---` front matter.
pub fn front_matter(path: &Path) -> (Option<String>, Option<String>) {
    let Ok(text) = std::fs::read_to_string(path) else { return (None, None) };
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else {
        return (None, None);
    };
    let block = rest.split("\n---").next().unwrap_or("");
    let value = |key: &str| {
        block.lines().find_map(|line| {
            let raw = line.strip_prefix(key)?.strip_prefix(':')?.trim();
            // A double-quoted value has escapes (read as a TOML string, which shares YAML's
            // common ones); a single-quoted one doesn't.
            let value = if raw.starts_with('"') {
                format!("v = {raw}").parse::<toml::Table>().ok()?.get("v")?.as_str()?.to_string()
            } else {
                raw.trim_matches('\'').to_string()
            };
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_string())
        })
    };
    (value("name"), value("description"))
}

/// Checks a skill name: lowercase letters, digits, `-`, `_` and `.`, starting with a letter or a
/// digit (it becomes a folder name).
pub fn validate_skill_name(name: &str) -> Result<(), String> {
    let Some(first) = name.chars().next() else { return Err("Enter a name.".into()) };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Err("Start the name with a lowercase letter or a digit.".into());
    }
    if !name.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '_' | '.')) {
        return Err("Use lowercase letters, digits, -, _ and . only.".into());
    }
    Ok(())
}

/// `level/skills/`, made if missing; refused if it is a link, so nothing is written elsewhere.
pub(crate) fn skills_dir(level: &Path) -> Result<PathBuf, String> {
    let dir = level.join("skills");
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) if meta.file_type().is_dir() => Ok(dir),
        Ok(_) => Err(format!("{} isn't a plain folder.", dir.display())),
        Err(_) => {
            std::fs::create_dir_all(&dir).map(|_| dir.clone()).map_err(|error| format!("{}: {error}", dir.display()))
        },
    }
}

/// The name a skill shows as at `level` (taken one entry at a time).
pub(crate) fn taken(level: &Path, name: &str) -> bool {
    level_skills(level).iter().any(|skill| skill.name == name)
}

/// Adds the skill at `source` (a `SKILL.md`, its folder, or a loose `.md`) to `level`, linked or
/// copied. Refuses a name the level already has. Returns the new entry.
pub fn add_skill(level: &Path, source: &Path, mode: Mode) -> Result<PathBuf, String> {
    let source = if source.file_name().is_some_and(|name| name == "SKILL.md") {
        source.parent().unwrap_or(source)
    } else {
        source
    };
    // The real skill, so a link to a link points at the original and a copy copies it.
    let source = source.real_path().map_err(|error| format!("{}: {error}", source.display()))?;
    let file_name = source.file_name().ok_or("That skill has no name.")?.to_string_lossy().to_string();
    let name = file_name.strip_suffix(".md").unwrap_or(&file_name).to_string();
    if !source.is_dir() && !file_name.ends_with(".md") {
        return Err(format!("{file_name} isn't a skill folder or a .md file."));
    }
    if taken(level, &name) {
        return Err(format!("There is already a skill called {name} here."));
    }
    let target = skills_dir(level)?.join(&file_name);
    if source.parent() == Some(target.parent().unwrap_or(level)) {
        return Err(format!("{name} is already here."));
    }
    match mode {
        Mode::Link => symlink(&source, &target).map_err(|error| format!("{}: {error}", target.display()))?,
        Mode::Copy => crate::fs::copy_fresh(&source, &target).map_err(|error| format!("copying {name}: {error}"))?,
    }
    Ok(target)
}

fn symlink(source: &Path, target: &Path) -> std::io::Result<()> {
    crate::platform::link_or_copy(source, target)
}

/// Writes a new skill `level/skills/{name}/SKILL.md` with front matter. Returns its path.
pub fn write_skill(level: &Path, name: &str, description: &str, body: &str) -> Result<PathBuf, String> {
    validate_skill_name(name)?;
    if taken(level, name) {
        return Err(format!("There is already a skill called {name} here."));
    }
    let dir = skills_dir(level)?.join(name);
    std::fs::create_dir(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let description = description.trim().replace('\n', " ");
    let quoted = toml::Value::String(description).to_string();
    let body = body.trim();
    let body = if body.is_empty() { format!("# {name}\n") } else { format!("{body}\n") };
    let text = format!("---\nname: {name}\ndescription: {quoted}\n---\n\n{body}");
    let path = dir.join("SKILL.md");
    crate::write_atomic(&path, text.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path)
}

/// Removes the skill `name` from `level`: a link is removed (never what it points at), a copy or
/// a skill of the level's own is deleted.
pub fn remove_skill(level: &Path, name: &str) -> Result<(), String> {
    let skill =
        level_skills(level).into_iter().find(|skill| skill.name == name).ok_or(format!("No skill {name} here."))?;
    let entry = &skill.entry;
    let meta = std::fs::symlink_metadata(entry).map_err(|error| format!("{}: {error}", entry.display()))?;
    let result = if meta.file_type().is_dir() { std::fs::remove_dir_all(entry) } else { crate::platform::remove_link(entry) };
    result.map_err(|error| format!("{}: {error}", entry.display()))
}

/// Appends `text` to `level/memories/MEMORY.md` (made with a `# Memory` heading if missing).
pub fn add_memory(level: &Path, text: &str) -> Result<PathBuf, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Write something to remember.".into());
    }
    let dir = level.join("memories");
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) if meta.file_type().is_dir() => {},
        Ok(_) => return Err(format!("{} isn't a plain folder.", dir.display())),
        Err(_) => std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?,
    }
    let path = dir.join("MEMORY.md");
    let current = crate::read_regular(&path).unwrap_or_else(|| "# Memory\n".into());
    let out = format!("{}\n\n{text}\n", current.trim_end());
    crate::write_atomic(&path, out.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path)
}

/// The notes in a memory file, in order: each bullet, and each paragraph of plain text, on one
/// line. Headings, rules and HTML comments are left out.
pub fn memory_notes(text: &str) -> Vec<String> {
    note_spans(text).into_iter().map(|note| note.text).collect()
}

/// A note in a memory file ([`memory_notes`]), with the file's lines it came from.
#[derive(Clone, Debug, PartialEq)]
struct NoteSpan {
    text: String,
    lines: std::ops::Range<usize>,
    /// A bullet's leading space and mark (`"- "`), kept when it is edited.
    bullet: Option<String>,
}

fn note_spans(text: &str) -> Vec<NoteSpan> {
    let mut notes = Vec::new();
    let mut paragraph: Option<(usize, Vec<&str>)> = None;
    let flush = |paragraph: &mut Option<(usize, Vec<&str>)>, notes: &mut Vec<NoteSpan>, end: usize| {
        if let Some((start, lines)) = paragraph.take() {
            notes.push(NoteSpan { text: lines.join(" "), lines: start..end, bullet: None });
        }
    };
    let mut comment = false;
    for (ix, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if comment || line.starts_with("<!--") {
            flush(&mut paragraph, &mut notes, ix);
            comment = !line.contains("-->");
            continue;
        }
        let bullet = ["- ", "* ", "+ "].iter().find_map(|mark| line.strip_prefix(mark).map(|rest| (*mark, rest)));
        if line.is_empty() || line.starts_with('#') || line == "---" || bullet.is_some() {
            flush(&mut paragraph, &mut notes, ix);
        }
        match bullet {
            Some((mark, note)) if !note.trim().is_empty() => {
                let indent = &raw[..raw.len() - raw.trim_start().len()];
                notes.push(NoteSpan { text: note.trim().to_string(), lines: ix..ix + 1, bullet: Some(format!("{indent}{mark}")) });
            },
            Some(_) => {},
            None if !line.is_empty() && !line.starts_with('#') && line != "---" => {
                paragraph.get_or_insert_with(|| (ix, Vec::new())).1.push(line);
            },
            None => {},
        }
    }
    flush(&mut paragraph, &mut notes, text.lines().count());
    notes
}

/// Rewrites note `ix` of memory file `path` as `new` (on one line; empty removes it), leaving
/// every other line as it was. `was` is the note as you saw it: when the file has changed under
/// it since, nothing is written.
pub fn edit_note(path: &Path, ix: usize, was: &str, new: &str) -> Result<(), String> {
    let text = crate::read_regular(path).ok_or_else(|| format!("{} can't be read.", path.display()))?;
    let note = note_spans(&text).into_iter().nth(ix).filter(|note| note.text == was).ok_or("The note changed since; look again.")?;
    let new = new.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let with: Vec<String> = match (&note.bullet, new.is_empty()) {
        (_, true) => Vec::new(),
        (Some(mark), false) => vec![format!("{mark}{new}")],
        (None, false) => vec![new],
    };
    lines.splice(note.lines, with);
    let mut out = lines.join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    crate::write_atomic(path, out.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// Moves note `ix` of memory file `path` (as `was`; written as `new`) to the `MEMORY.md` of
/// level folder `to`: the bot's own memory or its company's. It is added there before it leaves
/// here, so a failed write never loses it.
pub fn move_note(path: &Path, ix: usize, was: &str, new: &str, to: &Path) -> Result<(), String> {
    let text = crate::read_regular(path).ok_or_else(|| format!("{} can't be read.", path.display()))?;
    if note_spans(&text).into_iter().nth(ix).is_none_or(|note| note.text != was) {
        return Err("The note changed since; look again.".into());
    }
    add_memory(to, &format!("- {}", new.split_whitespace().collect::<Vec<_>>().join(" ")))?;
    edit_note(path, ix, was, "")
}

/// A level's memory files, `MEMORY.md` first, with the first line of text in each.
pub fn level_memories(level: &Path) -> Vec<(String, PathBuf, String)> {
    let mut files: Vec<(String, PathBuf, String)> = crate::list_dir(&level.join("memories"))
        .into_iter()
        .filter(|entry| !entry.is_dir)
        .map(|entry| {
            let preview = std::fs::read_to_string(&entry.path)
                .ok()
                .and_then(|text| {
                    text.lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty() && !line.starts_with('#') && *line != "---")
                        .map(str::to_string)
                })
                .unwrap_or_default();
            (entry.name, entry.path, preview)
        })
        .collect();
    files.sort_by_key(|(name, _, _)| (name != "MEMORY.md", name.clone()));
    files
}

/// What [`install`] did: the skills the skills CLI added or updated.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Installed {
    pub added: Vec<String>,
}

/// Checks what is passed to `skills add`: `owner/repo`, a URL, or a folder path; never something
/// npm or git would read as an option.
fn check_source(source: &str) -> Result<&str, String> {
    let source = source.trim();
    if source.is_empty() {
        return Err("Enter a GitHub repository, a git URL or a folder.".into());
    }
    if source.starts_with('-') || source.chars().any(char::is_control) {
        return Err("That isn't a repository or a folder.".into());
    }
    Ok(source)
}

/// `text` without ANSI colour sequences.
pub(crate) fn plain(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            // An ANSI sequence: ESC [ ... letter.
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            plain.push(ch);
        }
    }
    plain
}

/// The skills CLI's message without its colours and box drawing: its last lines.
pub(crate) fn cli_error(stderr: &[u8], stdout: &[u8]) -> String {
    let text = format!("{}\n{}", String::from_utf8_lossy(stdout), String::from_utf8_lossy(stderr));
    let plain = plain(&text);
    let lines: Vec<&str> = plain
        .lines()
        .map(|line| line.trim_matches(|c: char| c.is_whitespace() || "│┌└◇◆●■▲×✖⚠".contains(c)))
        .filter(|line| !line.is_empty())
        .collect();
    lines[lines.len().saturating_sub(3)..].join(" ")
}

/// Installs every skill in `source` (`owner/repo`, a git URL or a folder) the skills.sh way:
/// runs `npx -y skills add <source> -g -y --skill '*' --agent ...` for the agents the user last
/// chose (from the lock; Codex, whose folder is the store itself, when none), with `path` as
/// `PATH` (the login shell's: an app opened from the Finder has a bare one). Then links each
/// added skill into `~/.loomfox/skills/`. Returns the skills whose lock entry is new or changed.
pub fn install(home: &Path, source: &str, path: Option<&str>) -> Result<Installed, String> {
    install_skills(home, source, "*", path)
}

/// [`install`] for the skills of `source` named `skill` (a name or a glob, `*` for all).
pub fn install_skills(home: &Path, source: &str, skill: &str, path: Option<&str>) -> Result<Installed, String> {
    let source = check_source(source)?;
    if skill.is_empty() || skill.starts_with('-') {
        return Err("Name the skill to install.".into());
    }
    let before = read_lock(home);
    let agents = if before.agents.is_empty() { vec!["codex".to_string()] } else { before.agents.clone() };
    let mut command = crate::platform::command("npx");
    command.args(["-y", "skills", "add", source, "-g", "-y", "--skill", skill, "--agent"]).args(&agents);
    command.env("HOME", home).env("NO_COLOR", "1").stdin(std::process::Stdio::null());
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let output = command.output().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => {
            "Importing uses the skills CLI (npx skills), which needs Node.js. Install Node.js, then try again."
                .to_string()
        },
        _ => format!("could not run npx: {error}"),
    })?;
    if !output.status.success() {
        return Err(cli_error(&output.stderr, &output.stdout));
    }
    let after = read_lock(home);
    let added: Vec<String> = after
        .skills
        .iter()
        .filter(|(name, entry)| before.skills.get(*name) != Some(entry))
        .map(|(name, _)| name.clone())
        .collect();
    let links = home.join(".loomfox").join("skills");
    for name in &added {
        let canonical = store(home).join("skills").join(name);
        let link = links.join(name);
        if canonical.is_dir() && std::fs::symlink_metadata(&link).is_err() {
            std::fs::create_dir_all(&links).map_err(|error| format!("{}: {error}", links.display()))?;
            symlink(&canonical, &link).map_err(|error| format!("{}: {error}", link.display()))?;
        }
    }
    Ok(Installed { added })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn links_by_default_and_copies_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("company");
        let fox = dir.path().join("fox");
        write(&company.join("skills/review/SKILL.md"), "---\nname: review\ndescription: \"Check diffs\"\n---\nv1");
        write(&company.join("skills/style.md"), "loose");

        let linked = add_skill(&fox, &company.join("skills/review/SKILL.md"), Mode::default()).unwrap();
        assert!(std::fs::symlink_metadata(&linked).unwrap().file_type().is_symlink());
        let copied = add_skill(&fox, &company.join("skills/style.md"), Mode::Copy).unwrap();
        assert!(std::fs::symlink_metadata(&copied).unwrap().file_type().is_file());

        // The link follows the original.
        write(&company.join("skills/review/SKILL.md"), "---\nname: review\ndescription: Check diffs\n---\nv2");
        assert!(std::fs::read_to_string(fox.join("skills/review/SKILL.md")).unwrap().ends_with("v2"));

        let skills = level_skills(&fox);
        assert_eq!(skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["review", "style"]);
        assert!(skills[0].link.is_some() && !skills[0].broken);
        assert_eq!(skills[0].description.as_deref(), Some("Check diffs"));
        assert!(skills[1].link.is_none());

        // Taken names are refused, and a level can't take its own skill.
        assert!(add_skill(&fox, &company.join("skills/review"), Mode::Copy).unwrap_err().contains("already"));
        assert!(add_skill(&company, &company.join("skills/review"), Mode::Link).is_err());

        // Removing a link leaves the original.
        remove_skill(&fox, "review").unwrap();
        assert!(company.join("skills/review/SKILL.md").is_file());
        assert!(!fox.join("skills/review").exists());
        remove_skill(&fox, "style").unwrap();
        assert!(company.join("skills/style.md").is_file());
        assert!(level_skills(&fox).is_empty());
    }

    #[test]
    fn broken_links_are_listed_and_removable() {
        let dir = tempfile::tempdir().unwrap();
        let fox = dir.path().join("fox");
        std::fs::create_dir_all(fox.join("skills")).unwrap();
        crate::platform::symlink(&dir.path().join("gone"), &fox.join("skills/gone")).unwrap();
        let skills = level_skills(&fox);
        assert_eq!(skills.len(), 1);
        assert!(skills[0].broken);
        remove_skill(&fox, "gone").unwrap();
        assert!(level_skills(&fox).is_empty());
    }

    #[test]
    fn a_linked_skills_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let fox = dir.path().join("fox");
        std::fs::create_dir(&fox).unwrap();
        crate::platform::symlink(&outside, &fox.join("skills")).unwrap();
        assert!(write_skill(&fox, "new", "", "").is_err());
        assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
    }

    #[test]
    fn writes_new_skills_and_memories() {
        let dir = tempfile::tempdir().unwrap();
        let fox = dir.path().join("fox");
        let path = write_skill(&fox, "deploy-notes", "How we \"ship\"", "Run the checks.").unwrap();
        assert_eq!(front_matter(&path), (Some("deploy-notes".into()), Some("How we \"ship\"".into())));
        assert!(std::fs::read_to_string(&path).unwrap().ends_with("Run the checks.\n"));
        assert!(write_skill(&fox, "deploy-notes", "", "").is_err());
        assert!(write_skill(&fox, "Bad Name", "", "").is_err());

        add_memory(&fox, "Likes small diffs.").unwrap();
        add_memory(&fox, "Ask before pushing.").unwrap();
        assert_eq!(
            std::fs::read_to_string(fox.join("memories/MEMORY.md")).unwrap(),
            "# Memory\n\nLikes small diffs.\n\nAsk before pushing.\n"
        );
        assert!(add_memory(&fox, "  ").is_err());
        write(&fox.join("memories/people.md"), "# People\n\nRen leads.\n");
        let memories = level_memories(&fox);
        assert_eq!(memories[0].0, "MEMORY.md");
        assert_eq!(memories[0].2, "Likes small diffs.");
        assert_eq!(memories[1].2, "Ren leads.");
    }

    #[test]
    fn sources_are_checked() {
        assert_eq!(check_source(" vercel-labs/agent-skills ").unwrap(), "vercel-labs/agent-skills");
        assert!(check_source("--upload-pack=evil").is_err());
        assert!(check_source("a\nb").is_err());
        assert!(check_source("").is_err());
        assert_eq!(
            cli_error("\u{1b}[31m│ Error: no skills found\u{1b}[0m\n".as_bytes(), b""),
            "Error: no skills found"
        );
    }

    /// A stand-in `npx` that does to the store what `skills add -g` does.
    #[cfg(unix)]
    fn stub_npx(dir: &Path) -> String {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = concat!(
            "#!/bin/sh\n",
            "echo \"$@\" > \"$HOME/args\"\n",
            "mkdir -p \"$HOME/.agents/skills/review\"\n",
            "printf -- '---\\nname: review\\ndescription: Check diffs\\n---\\n' > \"$HOME/.agents/skills/review/SKILL.md\"\n",
            "n=$(cat \"$HOME/n\" 2>/dev/null || echo 0); n=$((n+1)); echo $n > \"$HOME/n\"\n",
            "printf '{\"version\":3,\"lastSelectedAgents\":[\"claude-code\",\"codex\"],\"skills\":{\"review\":{\"source\":\"%s\",\"sourceType\":\"github\",\"updatedAt\":\"%s\"}}}' \"$4\" \"$n\" > \"$HOME/.agents/.skill-lock.json\"\n",
        );
        std::fs::write(bin.join("npx"), script).unwrap();
        std::fs::set_permissions(bin.join("npx"), std::fs::Permissions::from_mode(0o755)).unwrap();
        format!("{}:/usr/bin:/bin", bin.display())
    }

    #[cfg(unix)]
    #[test]
    fn installs_through_the_skills_cli() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let path = stub_npx(dir.path());
        let report = install(&home, "acme/skills", Some(&path)).unwrap();
        assert_eq!(report.added, ["review"]);
        // The CLI's own flags, for the default agent while the lock names none.
        assert_eq!(
            std::fs::read_to_string(home.join("args")).unwrap().trim(),
            "-y skills add acme/skills -g -y --skill * --agent codex"
        );
        let lock = read_lock(&home);
        assert_eq!(lock.agents, ["claude-code", "codex"]);
        assert_eq!(lock.skills["review"].source, "acme/skills");
        // Loomfox's folder links to the canonical copy.
        let link = home.join(".loomfox/skills/review");
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_link(&link).unwrap(), home.join(".agents/skills/review"));
        let library = level_skills(&store(&home));
        assert_eq!(library[0].description.as_deref(), Some("Check diffs"));
        // Again: for the agents in the lock, and the update counts as added.
        assert_eq!(install(&home, "acme/skills", Some(&path)).unwrap().added, ["review"]);
        assert!(std::fs::read_to_string(home.join("args")).unwrap().contains("--agent claude-code codex"));

        let missing = install(&home, "acme/skills", Some("/nonexistent")).unwrap_err();
        assert!(missing.contains("Node.js"), "{missing}");
    }

    /// Runs the real skills CLI against GitHub in a scratch home:
    /// `cargo test -p loomfox-core -- --ignored installs_from_github`.
    #[test]
    #[ignore = "needs the network and Node.js"]
    fn installs_from_github() {
        let dir = tempfile::tempdir().unwrap();
        let path = std::env::var("PATH").ok();
        let report = install(dir.path(), "vercel-labs/agent-skills", path.as_deref()).unwrap();
        assert!(!report.added.is_empty(), "{report:?}");
        eprintln!("installed: {:?}", report.added);
        for name in &report.added {
            assert!(dir.path().join(".agents/skills").join(name).join("SKILL.md").is_file(), "{name}");
            assert!(dir.path().join(".loomfox/skills").join(name).join("SKILL.md").is_file(), "{name}");
        }
    }

    #[test]
    fn memory_notes_are_bullets_and_paragraphs() {
        let text = "# Memory\n\n- Prefers warm palettes.\n- Piper picks from three options.\n\nEpisodes go out\non Fridays.\n\n<!-- a hint\nover lines -->\n---\n## Later\n* Never post without approval.\n";
        assert_eq!(
            memory_notes(text),
            [
                "Prefers warm palettes.",
                "Piper picks from three options.",
                "Episodes go out on Fridays.",
                "Never post without approval.",
            ]
        );
        assert!(memory_notes("# Memory\n").is_empty());
    }

    #[test]
    fn a_note_is_edited_in_place_and_nothing_else_moves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("MEMORY.md");
        let text = "# Memory\n\n  - Prefers warm palettes.\n- Same.\n- Same.\n\nEpisodes go out\non Fridays.\n<!-- a hint -->\nAfter the hint.\n";
        std::fs::write(&path, text).unwrap();
        // A bullet keeps its mark and indent.
        edit_note(&path, 0, "Prefers warm palettes.", "Prefers  warm\npalettes, at night cool.").unwrap();
        // The second of two equal notes, by place.
        edit_note(&path, 2, "Same.", "Different.").unwrap();
        // A paragraph over two lines becomes one.
        edit_note(&path, 3, "Episodes go out on Fridays.", "Episodes go out on Fridays at 9:00.").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# Memory\n\n  - Prefers warm palettes, at night cool.\n- Same.\n- Different.\n\nEpisodes go out on Fridays at 9:00.\n<!-- a hint -->\nAfter the hint.\n"
        );
        // The paragraph next to a comment is its own note; empty removes it.
        edit_note(&path, 4, "After the hint.", " ").unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().ends_with("<!-- a hint -->\n"));
        // A note that changed since is left alone.
        assert!(edit_note(&path, 1, "Prefers warm palettes.", "x").is_err());
        assert!(edit_note(&path, 9, "Same.", "x").is_err());
    }

    #[test]
    fn a_note_moves_between_the_bot_and_its_company() {
        let dir = tempfile::tempdir().unwrap();
        let (fox, company) = (dir.path().join("foxes/wren"), dir.path().to_path_buf());
        add_memory(&fox, "- Never put text over a face.\n- Piper picks from three.").unwrap();
        let fox_file = fox.join("memories/MEMORY.md");
        move_note(&fox_file, 0, "Never put text over a face.", "Never put text over a face.", &company).unwrap();
        let notes = |level: &Path| memory_notes(&std::fs::read_to_string(level.join("memories/MEMORY.md")).unwrap());
        assert_eq!(notes(&fox), ["Piper picks from three."]);
        assert_eq!(notes(&company), ["Never put text over a face."]);
        // And back, edited on the way.
        move_note(&company.join("memories/MEMORY.md"), 0, "Never put text over a face.", "No text over faces.", &fox).unwrap();
        assert_eq!(notes(&fox), ["Piper picks from three.", "No text over faces."]);
        assert!(notes(&company).is_empty());
        assert!(move_note(&fox_file, 5, "Gone.", "Gone.", &company).is_err());
    }
}
