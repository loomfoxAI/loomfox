//! The folder trust a bot's agent needs to work in a channel's own folder unattended.
//!
//! A bot woken in a channel with no project works in `channels/<name>/` (a folder with no code,
//! made by Loomfox). Claude Code and Codex ask once before working in a folder they haven't
//! trusted, and Loomfox never answers that prompt. So the user grants it in Loomfox instead:
//! when hiring the bot ("Let its agent work in this company's channel folders"), or with Allow
//! on the thread's note for a bot hired before. The grant is kept in `fox.toml`
//! (`trust_folders = true`) and only ever covers the company's channel folders:
//! - Claude Code has no per-launch way to trust a folder; its record is `~/.claude.json`'s
//!   `projects["<folder>"].hasTrustDialogAccepted`. Loomfox writes that one key for each channel
//!   folder ([`trust_claude`]): every other byte of the file is kept, and the write is atomic.
//!   Claude Code rewrites the file as it runs, so the key is checked again before each wake
//!   and written again while the grant stands.
//! - Codex gets `-c projects={…trusted…}` for the folder on its command line
//!   ([`crate::worker::codex_trust_for`]); nothing is written to `~/.codex`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::platform::RealPath;

/// The key in a project's entry that records Claude Code's trust.
const ACCEPTED: &str = "hasTrustDialogAccepted";

/// Claude Code's own state file for `home`: `$CLAUDE_CONFIG_DIR/.claude.json` when that names
/// a folder in `home` ([`crate::agents::claude_home`]), else `~/.claude.json`.
pub fn claude_json(home: &Path) -> PathBuf {
    let dir = crate::agents::claude_home(home);
    if dir == home.join(".claude") { home.join(".claude.json") } else { dir.join(".claude.json") }
}

/// [`claude_json`] for this user's home, if there is one.
pub fn user_claude_json() -> Option<PathBuf> {
    crate::platform::home().map(PathBuf::from).map(|home| claude_json(&home))
}

/// The folder as Claude Code keys it: its real path.
fn key_of(dir: &Path) -> String {
    dir.real_path().unwrap_or_else(|_| dir.to_path_buf()).to_string_lossy().into_owned()
}

/// Whether `file` records Claude Code's trust for `dir` itself.
pub fn claude_trusted(file: &Path, dir: &Path) -> bool {
    let file = file.real_path().unwrap_or_else(|_| file.to_path_buf());
    let Some(value) = crate::read_regular(&file).and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok()) else {
        return false;
    };
    value.get("projects").and_then(|projects| projects.get(key_of(dir))).and_then(|entry| entry.get(ACCEPTED)).and_then(|v| v.as_bool())
        == Some(true)
}

/// What [`trust_claude`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trusted {
    /// The key was written.
    Written,
    /// It was already there.
    Already,
    /// There is no `.claude.json`: Claude Code has never run here, and nothing is made.
    NoClaude,
}

/// Records Claude Code's trust for `dir` in `file`: only `projects["<dir>"].hasTrustDialogAccepted`
/// changes, every other byte stays, and the new file replaces the old one in one rename. A file
/// that isn't a JSON object, or a result that wouldn't read back as exactly that one change, is
/// left alone with an error.
pub fn trust_claude(file: &Path, dir: &Path) -> Result<Trusted, String> {
    // A linked file (dotfiles) is written where it really is, so the link stays.
    let file = match file.real_path() {
        Ok(real) => real,
        Err(_) => return Ok(Trusted::NoClaude),
    };
    let Some(text) = crate::read_regular(&file) else { return Ok(Trusted::NoClaude) };
    if claude_trusted(&file, dir) {
        return Ok(Trusted::Already);
    }
    let key = key_of(dir);
    let changed = with_trust(&text, &key).ok_or_else(|| format!("{} isn't a settings file Loomfox can change safely.", file.display()))?;
    // Read back: the same document with that one key set, or nothing is written.
    let mut expected: serde_json::Value = serde_json::from_str(&text).map_err(|error| format!("{}: {error}", file.display()))?;
    let projects = expected.as_object_mut().map(|root| root.entry("projects").or_insert_with(|| serde_json::json!({})));
    let entry = projects.and_then(|projects| projects.as_object_mut()).map(|projects| projects.entry(key.clone()).or_insert_with(|| serde_json::json!({})));
    match entry.and_then(|entry| entry.as_object_mut()) {
        Some(entry) => {
            entry.insert(ACCEPTED.to_string(), serde_json::Value::Bool(true));
        },
        None => return Err(format!("{} isn't a settings file Loomfox can change safely.", file.display())),
    }
    if serde_json::from_str::<serde_json::Value>(&changed).ok() != Some(expected) {
        return Err(format!("{} isn't a settings file Loomfox can change safely.", file.display()));
    }
    crate::write_atomic(&file, changed.as_bytes()).map_err(|error| format!("{}: {error}", file.display()))?;
    Ok(Trusted::Written)
}

/// What Loomfox wrote into Claude Code's file, kept in the company's folder so a revoke takes
/// back exactly that and never an entry you made yourself.
const LEDGER: &str = "folder-trust.json";

/// The scope of the entries written for the company's channel folders (the other scopes are
/// project runs, which a revoke of channel folders leaves alone).
pub const CHANNELS: &str = "channels";

/// One entry Loomfox added to Claude Code's file: the agent, the folder (as Claude Code keys
/// it), what it was for, the bots whose grant it stands on, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    pub agent: String,
    pub folder: String,
    pub scope: String,
    pub bots: Vec<String>,
    pub at: String,
}

fn read_ledger(company: &Path) -> Vec<Written> {
    crate::read_regular(&company.join(LEDGER)).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn write_ledger(company: &Path, entries: &[Written]) -> Result<(), String> {
    let path = company.join(LEDGER);
    if entries.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {error}", path.display())),
            _ => Ok(()),
        };
    }
    let text = serde_json::to_string_pretty(entries).map_err(|error| error.to_string())?;
    crate::write_atomic(&path, format!("{text}\n").as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// What Loomfox has written into Claude Code's file for this company.
pub fn written(company: &Path) -> Vec<Written> {
    read_ledger(company)
}

/// Whether Loomfox itself wrote Claude Code's trust of `dir`, as against you trusting it in
/// Claude Code yourself.
pub fn loomfox_wrote(company: &Path, dir: &Path) -> bool {
    let key = key_of(dir);
    read_ledger(company).iter().any(|entry| entry.folder == key)
}

/// [`trust_claude`] for `bots`, which is kept: an entry Loomfox adds is recorded (agent, folder,
/// bots, time), and a later bot standing on the same entry is added to it. An entry that was
/// there already, which you made, is never recorded.
pub fn trust_claude_for(company: &Path, bots: &[String], scope: &str, file: &Path, dir: &Path) -> Result<Trusted, String> {
    let done = trust_claude(file, dir)?;
    if done == Trusted::NoClaude {
        return Ok(done);
    }
    let key = key_of(dir);
    let mut entries = read_ledger(company);
    let at = entries.iter().position(|entry| entry.folder == key && entry.scope == scope);
    if at.is_none() && done == Trusted::Already {
        return Ok(done);
    }
    let before = entries.clone();
    let at = at.unwrap_or_else(|| {
        entries.push(Written { agent: "claude".into(), folder: key, scope: scope.into(), bots: Vec::new(), at: crate::time::now() });
        entries.len() - 1
    });
    for bot in bots {
        if !entries[at].bots.contains(bot) {
            entries[at].bots.push(bot.clone());
        }
    }
    if entries != before {
        write_ledger(company, &entries)?;
    }
    Ok(done)
}

/// Takes back Claude Code's trust of `dir` in `file`: `hasTrustDialogAccepted` goes back to
/// false (Claude Code's own state for a folder it has not been allowed in), every other byte
/// stays, and the new file replaces the old one in one rename. False when it wasn't true.
pub fn untrust_claude(file: &Path, dir: &Path) -> Result<bool, String> {
    let Ok(file) = file.real_path() else { return Ok(false) };
    let Some(text) = crate::read_regular(&file) else { return Ok(false) };
    if !claude_trusted(&file, dir) {
        return Ok(false);
    }
    let key = key_of(dir);
    let bytes = text.as_bytes();
    let unsafe_file = || format!("{} isn't a settings file Loomfox can change safely.", file.display());
    let root = skip_ws(bytes, 0);
    let found = members(bytes, root).ok_or_else(unsafe_file)?;
    let projects = found.iter().find(|member| member.key == "projects").ok_or_else(unsafe_file)?;
    let listed = members(bytes, projects.value).ok_or_else(unsafe_file)?;
    let this = listed.iter().find(|member| member.key == key).ok_or_else(unsafe_file)?;
    let fields = members(bytes, this.value).ok_or_else(unsafe_file)?;
    let field = fields.iter().find(|member| member.key == ACCEPTED).ok_or_else(unsafe_file)?;
    let changed = format!("{}false{}", &text[..field.value], &text[field.end..]);
    let mut expected: serde_json::Value = serde_json::from_str(&text).map_err(|error| format!("{}: {error}", file.display()))?;
    match expected.pointer_mut(&format!("/projects/{}/{ACCEPTED}", key.replace('~', "~0").replace('/', "~1"))) {
        Some(value) => *value = serde_json::Value::Bool(false),
        None => return Err(unsafe_file()),
    }
    if serde_json::from_str::<serde_json::Value>(&changed).ok() != Some(expected) {
        return Err(unsafe_file());
    }
    crate::write_atomic(&file, changed.as_bytes()).map_err(|error| format!("{}: {error}", file.display()))?;
    Ok(true)
}

/// The channel folders of `company`, as Claude Code would be started in them.
fn channel_folders(company: &Path) -> Vec<PathBuf> {
    crate::channel::list(company).into_iter().map(|channel| channel.dir).collect()
}

/// You let worker `id`'s agent work in the company's channel folders: the grant is saved in its
/// `fox.toml`, and Claude Code's trust is recorded in `claude_json` for every channel folder
/// there is now (later ones get it as they are made, [`channel_created`]).
pub fn grant(company: &Path, id: &str, claude_json: &Path) -> Result<(), String> {
    crate::fox::set_trust_folders(company, id, true)?;
    for dir in channel_folders(company) {
        trust_claude_for(company, &[id.to_string()], CHANNELS, claude_json, &dir)?;
    }
    Ok(())
}

/// `company.toml` key: you let every bot of the company, now and later, work in its channel
/// folders (the "Every bot" choice on a folder request).
const EVERYONE: &str = "trust_all_folders";

/// Whether you let every bot of the company work in its channel folders ([`grant_everyone`]).
pub fn everyone_trusted(company: &Path) -> bool {
    crate::read_regular(&company.join("company.toml"))
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| table.get(EVERYONE).and_then(|value| value.as_bool()))
        .unwrap_or(false)
}

/// `company.toml` key: the bots [`grant_everyone`] gave the grant (those that had none), which
/// [`revoke_everyone`] takes back; the ones you let in on their own keep it.
const EVERYONE_GRANTED: &str = "trust_all_granted";

/// You let every bot of the company work in its channel folders: kept in `company.toml`, so a
/// bot hired later never asks, and each bot there is now has the grant ([`grant`]).
pub fn grant_everyone(company: &Path, claude_json: &Path) -> Result<(), String> {
    let view = crate::Company::open(company).ok_or("The company's folder is gone.")?;
    let hired: Vec<_> = view.foxes().into_iter().filter(|fox| !fox.pending).collect();
    let file = company.join("company.toml");
    let before = crate::read_regular(&file).and_then(|text| text.parse::<toml::Table>().ok()).and_then(|table| table.get(EVERYONE_GRANTED).and_then(|value| value.as_array().cloned())).unwrap_or_default();
    let mut given: Vec<toml::Value> = before;
    for fox in hired.iter().filter(|fox| !fox.trust_folders) {
        if !given.iter().any(|id| id.as_str() == Some(fox.id.as_str())) {
            given.push(toml::Value::String(fox.id.clone()));
        }
    }
    crate::fox::set_top_level_value(&file, EVERYONE_GRANTED, toml::Value::Array(given))?;
    crate::fox::set_top_level_value(&file, EVERYONE, toml::Value::Boolean(true))?;
    for fox in &hired {
        grant(company, &fox.id, claude_json)?;
    }
    Ok(())
}

/// What a revoke took back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Revoked {
    /// The bots that lost their grant.
    pub bots: Vec<String>,
    /// The folders whose Claude Code trust Loomfox had written and took back, with the bots it
    /// stood on.
    pub folders: Vec<(String, Vec<String>)>,
}

/// Takes back "every bot": a bot hired later asks again, the bots [`grant_everyone`] let in lose
/// the grant, and the Claude Code trust entries Loomfox wrote for them are taken back. An entry
/// a bot you allowed on its own still stands on stays, and one you made yourself is never
/// touched.
pub fn revoke_everyone(company: &Path, claude_json: &Path) -> Result<Revoked, String> {
    let file = company.join("company.toml");
    let given: Vec<String> = crate::read_regular(&file)
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| table.get(EVERYONE_GRANTED).and_then(|value| value.as_array().cloned()))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect();
    let was_everyone = everyone_trusted(company);
    let mut revoked = Revoked::default();
    for id in given {
        if crate::fox::set_trust_folders(company, &id, false).is_ok() {
            revoked.bots.push(id);
        }
    }
    crate::fox::remove_top_level(&file, EVERYONE)?;
    crate::fox::remove_top_level(&file, EVERYONE_GRANTED)?;
    if !was_everyone {
        return Ok(revoked);
    }
    // The bots that still hold a grant of their own keep the entries they stand on.
    let keep: Vec<String> = crate::Company::open(company).map(|view| view.foxes().into_iter().filter(|fox| fox.trust_folders).map(|fox| fox.id).collect()).unwrap_or_default();
    let mut left = Vec::new();
    for mut entry in read_ledger(company) {
        if entry.scope != CHANNELS {
            left.push(entry);
            continue;
        }
        let gone: Vec<String> = entry.bots.iter().filter(|bot| !keep.contains(bot)).cloned().collect();
        entry.bots.retain(|bot| keep.contains(bot));
        if !entry.bots.is_empty() {
            left.push(entry);
            continue;
        }
        // The record stays, standing on no bot: an entry of Loomfox's that Claude Code later
        // writes back is then still known as Loomfox's, and not mistaken for one of yours.
        if untrust_claude(claude_json, Path::new(&entry.folder))? {
            revoked.folders.push((entry.folder.clone(), gone));
        }
        left.push(entry);
    }
    write_ledger(company, &left)?;
    Ok(revoked)
}

/// A channel was made: when any hired bot of the company has the grant, Claude Code's trust is
/// recorded for its folder too.
pub fn channel_created(company: &crate::Company, channel: &crate::channel::Channel, claude_json: &Path) -> Result<(), String> {
    if everyone_trusted(&company.path) || company.foxes().iter().any(|fox| fox.trust_folders && !fox.pending) {
        let bots: Vec<String> = company.foxes().iter().filter(|fox| !fox.pending && (fox.trust_folders || everyone_trusted(&company.path))).map(|fox| fox.id.clone()).collect();
        trust_claude_for(&company.path, &bots, CHANNELS, claude_json, &channel.dir)?;
    }
    Ok(())
}

/// `text` (a JSON object) with `projects[key].hasTrustDialogAccepted` set to true and every
/// other byte as it was. None when `text` isn't an object of that shape.
fn with_trust(text: &str, key: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let root = skip_ws(bytes, 0);
    let found = members(bytes, root)?;
    let quoted = serde_json::to_string(key).ok()?;
    let accepted = format!("\"{ACCEPTED}\": true");
    let entry = format!("{quoted}: {{\n      {accepted}\n    }}");
    let insert = |at: usize, what: String, more: bool| {
        let mut out = String::with_capacity(text.len() + what.len() + 8);
        out.push_str(&text[..at]);
        out.push_str(&what);
        if more {
            out.push(',');
        }
        out.push_str(&text[at..]);
        out
    };
    let Some(projects) = found.iter().find(|member| member.key == "projects") else {
        return Some(insert(root + 1, format!("\n  \"projects\": {{\n    {entry}\n  }}"), !found.is_empty()));
    };
    let listed = members(bytes, projects.value)?;
    let Some(this) = listed.iter().find(|member| member.key == key) else {
        // An empty `{}` gets its closing brace on a line of its own.
        let close = if listed.is_empty() { "\n  " } else { "" };
        return Some(insert(projects.value + 1, format!("\n    {entry}{close}"), !listed.is_empty()));
    };
    let fields = members(bytes, this.value)?;
    match fields.iter().find(|member| member.key == ACCEPTED) {
        Some(field) => Some(format!("{}true{}", &text[..field.value], &text[field.end..])),
        None => Some(insert(this.value + 1, format!("\n      {accepted}"), !fields.is_empty())),
    }
}

/// One member of a JSON object: its decoded key and where its value starts and ends.
struct Member {
    key: String,
    value: usize,
    end: usize,
}

fn skip_ws(bytes: &[u8], mut at: usize) -> usize {
    while at < bytes.len() && bytes[at].is_ascii_whitespace() {
        at += 1;
    }
    at
}

/// The end (just past the closing quote) of the string starting at `at`.
fn string_end(bytes: &[u8], at: usize) -> Option<usize> {
    if bytes.get(at) != Some(&b'"') {
        return None;
    }
    let mut i = at + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// The end of the JSON value starting at `at`.
fn value_end(bytes: &[u8], at: usize) -> Option<usize> {
    match bytes.get(at)? {
        b'"' => string_end(bytes, at),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut i = at;
            while i < bytes.len() {
                match bytes[i] {
                    b'"' => {
                        i = string_end(bytes, i)?;
                        continue;
                    },
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(i + 1);
                        }
                    },
                    _ => {},
                }
                i += 1;
            }
            None
        },
        _ => {
            let mut i = at;
            while i < bytes.len() && !matches!(bytes[i], b',' | b'}' | b']') && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            (i > at).then_some(i)
        },
    }
}

/// The members of the object whose `{` is at `at`.
fn members(bytes: &[u8], at: usize) -> Option<Vec<Member>> {
    if bytes.get(at) != Some(&b'{') {
        return None;
    }
    let mut out = Vec::new();
    let mut i = skip_ws(bytes, at + 1);
    if bytes.get(i) == Some(&b'}') {
        return Some(out);
    }
    loop {
        let key_end = string_end(bytes, i)?;
        let key: String = serde_json::from_slice(&bytes[i..key_end]).ok()?;
        i = skip_ws(bytes, key_end);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        let value = skip_ws(bytes, i + 1);
        let end = value_end(bytes, value)?;
        out.push(Member { key, value, end });
        i = skip_ws(bytes, end);
        match bytes.get(i)? {
            b',' => i = skip_ws(bytes, i + 1),
            b'}' => return Some(out),
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join(".claude.json");
        let dir = tmp.path().join("co/channels/contribution");
        std::fs::create_dir_all(&dir).unwrap();
        (tmp, file, dir)
    }

    #[test]
    fn trust_changes_only_its_own_key_and_keeps_every_other_byte() {
        let (_tmp, file, dir) = scratch();
        let key = key_of(&dir);
        let before = "{\n  \"numStartups\": 42,\n  \"tipsHistory\": {\"a\": 1},\n  \"projects\": {\n    \"/Users/x/repo\": {\n      \"allowedTools\": [],\n      \"hasTrustDialogAccepted\": true\n    }\n  },\n  \"userID\": \"ab\\\"c\"\n}\n";
        std::fs::write(&file, before).unwrap();
        assert!(!claude_trusted(&file, &dir));
        assert_eq!(trust_claude(&file, &dir).unwrap(), Trusted::Written);
        assert!(claude_trusted(&file, &dir));
        let after = std::fs::read_to_string(&file).unwrap();
        // Everything before the new entry and after it is byte for byte what it was.
        let at = before.find("\"projects\": {").unwrap() + "\"projects\": {".len();
        assert!(after.starts_with(&before[..at]) && after.ends_with(&before[at..]), "{after}");
        let value: serde_json::Value = serde_json::from_str(&after).unwrap();
        assert_eq!(value["projects"]["/Users/x/repo"]["hasTrustDialogAccepted"], true);
        assert_eq!(value["projects"][key.as_str()]["hasTrustDialogAccepted"], true);
        assert_eq!((value["numStartups"].as_u64(), value["userID"].as_str()), (Some(42), Some("ab\"c")));
        assert_eq!(trust_claude(&file, &dir).unwrap(), Trusted::Already);
    }

    #[test]
    fn a_false_record_is_turned_true_in_place_and_a_missing_projects_is_added() {
        let (_tmp, file, dir) = scratch();
        let key = serde_json::to_string(&key_of(&dir)).unwrap();
        std::fs::write(&file, format!("{{\"projects\":{{{key}:{{\"hasTrustDialogAccepted\":false,\"x\":1}}}}}}")).unwrap();
        trust_claude(&file, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{{\"projects\":{{{key}:{{\"hasTrustDialogAccepted\":true,\"x\":1}}}}}}"));
        std::fs::write(&file, "{\"theme\": \"dark\"}").unwrap();
        trust_claude(&file, &dir).unwrap();
        assert!(claude_trusted(&file, &dir));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&file).unwrap()).unwrap()["theme"], "dark");
        std::fs::write(&file, "{}").unwrap();
        trust_claude(&file, &dir).unwrap();
        assert!(claude_trusted(&file, &dir));
    }

    #[test]
    fn no_claude_file_is_never_made_and_a_broken_one_is_left_alone() {
        let (_tmp, file, dir) = scratch();
        assert_eq!(trust_claude(&file, &dir).unwrap(), Trusted::NoClaude);
        assert!(!file.exists());
        for broken in ["[1, 2]", "{\"projects\": [", "not json", "{\"projects\": 3}"] {
            std::fs::write(&file, broken).unwrap();
            assert!(trust_claude(&file, &dir).is_err(), "{broken}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
        }
    }

    #[test]
    fn a_linked_file_is_written_where_it_is_and_the_link_stays() {
        let (tmp, file, dir) = scratch();
        let real = tmp.path().join("dotfiles.json");
        std::fs::write(&real, "{}").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real, &file).unwrap();
            trust_claude(&file, &dir).unwrap();
            assert!(std::fs::symlink_metadata(&file).unwrap().file_type().is_symlink());
            assert!(claude_trusted(&real, &dir));
        }
    }

    #[test]
    fn a_revoke_takes_back_what_loomfox_wrote_and_leaves_your_own_entries() {
        let (tmp, file, channel) = scratch();
        let company = tmp.path().join("co");
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        for id in ["mira", "nadia"] {
            let fox = company.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n")).unwrap();
        }
        // A folder you trusted in Claude Code yourself, before Loomfox wrote anything.
        let mine = tmp.path().join("co/channels/mine");
        std::fs::create_dir_all(&mine).unwrap();
        let before = format!("{{\n  \"numStartups\": 3,\n  \"projects\": {{\n    {}: {{\n      \"hasTrustDialogAccepted\": true\n    }}\n  }}\n}}\n", serde_json::to_string(&key_of(&mine)).unwrap());
        std::fs::write(&file, &before).unwrap();
        for dir in [&channel, &mine] {
            std::fs::write(dir.join("channel.toml"), "name = \"c\"\nmembers = []\n").unwrap();
        }
        grant_everyone(&company, &file).unwrap();
        assert!(claude_trusted(&file, &channel) && claude_trusted(&file, &mine));
        // Loomfox wrote one of them and says which, for which bots, and when; yours isn't listed.
        let listed = written(&company);
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!((listed[0].agent.as_str(), listed[0].folder.as_str(), listed[0].scope.as_str()), ("claude", key_of(&channel).as_str(), CHANNELS));
        assert_eq!(listed[0].bots, ["mira", "nadia"]);
        assert!(loomfox_wrote(&company, &channel) && !loomfox_wrote(&company, &mine));
        let revoked = revoke_everyone(&company, &file).unwrap();
        assert_eq!(revoked.bots, ["mira", "nadia"]);
        assert_eq!(revoked.folders, [(key_of(&channel), vec!["mira".to_string(), "nadia".to_string()])]);
        // The entry Loomfox wrote is back to not trusted; the one you made, and every other byte, stand.
        assert!(!claude_trusted(&file, &channel));
        assert!(claude_trusted(&file, &mine));
        assert_eq!(written(&company).iter().map(|entry| entry.bots.len()).collect::<Vec<_>>(), [0], "kept, standing on no bot");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"numStartups\": 3") && text.contains(&serde_json::to_string(&key_of(&mine)).unwrap()), "{text}");
    }

    #[test]
    fn a_bot_with_its_own_grant_keeps_the_entry_it_stands_on() {
        let (tmp, file, channel) = scratch();
        let company = tmp.path().join("co");
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        for (id, extra) in [("mira", "trust_folders = true\n"), ("nadia", "")] {
            let fox = company.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n{extra}")).unwrap();
        }
        std::fs::write(channel.join("channel.toml"), "name = \"c\"\nmembers = []\n").unwrap();
        std::fs::write(&file, "{}\n").unwrap();
        grant_everyone(&company, &file).unwrap();
        let revoked = revoke_everyone(&company, &file).unwrap();
        assert_eq!(revoked.bots, ["nadia"]);
        assert!(revoked.folders.is_empty(), "{revoked:?}");
        assert!(claude_trusted(&file, &channel));
        assert_eq!(written(&company)[0].bots, ["mira"]);
    }

    #[test]
    fn every_bot_is_kept_in_company_toml_and_taking_it_back_undoes_only_what_it_gave() {
        let (tmp, file, _) = scratch();
        let company = tmp.path().join("co");
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        for (id, extra) in [("mira", "trust_folders = true\n"), ("nadia", "")] {
            let fox = company.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n{extra}")).unwrap();
        }
        crate::channel::create(&company, &crate::channel::NewChannel { name: "general".into(), ..Default::default() }).unwrap();
        std::fs::write(&file, "{}").unwrap();
        assert!(!everyone_trusted(&company));
        grant_everyone(&company, &file).unwrap();
        assert!(everyone_trusted(&company));
        let granted = |id: &str| crate::Company::open(&company).unwrap().foxes().into_iter().find(|fox| fox.id == id).unwrap().trust_folders;
        assert!(granted("mira") && granted("nadia"));
        // Asked again: nothing more is recorded as given.
        grant_everyone(&company, &file).unwrap();
        // Back: Nadia, who had none, loses it; Mira, who had it on her own, keeps it; a later bot asks again.
        assert_eq!(revoke_everyone(&company, &file).unwrap().bots, ["nadia"]);
        assert!(!everyone_trusted(&company));
        assert!(granted("mira") && !granted("nadia"));
        let text = std::fs::read_to_string(company.join("company.toml")).unwrap();
        assert!(!text.contains("trust_all"), "{text}");
        // Nothing to take back the second time.
        assert_eq!(revoke_everyone(&company, &file).unwrap(), Revoked::default());
    }

    #[test]
    fn hire_grant_trusts_every_channel_folder_and_new_channels_follow() {
        let (tmp, file, _) = scratch();
        let company = tmp.path().join("co");
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        let fox = company.join("foxes/mira");
        std::fs::create_dir_all(&fox).unwrap();
        std::fs::write(fox.join("fox.toml"), "name = \"Mira\"\nreports_to = \"GOD\"\n").unwrap();
        let first = crate::channel::create(&company, &crate::channel::NewChannel { name: "general".into(), ..Default::default() }).unwrap();
        std::fs::write(&file, "{\"numStartups\": 1}").unwrap();
        let opened = crate::Company::open(&company).unwrap();
        let later = crate::channel::create(&company, &crate::channel::NewChannel { name: "later".into(), ..Default::default() }).unwrap();
        channel_created(&opened, &later, &file).unwrap();
        assert!(!claude_trusted(&file, &later.dir), "no grant yet: nothing written");
        grant(&company, "mira", &file).unwrap();
        assert!(crate::Company::open(&company).unwrap().foxes()[0].trust_folders, "the grant is kept");
        assert!(claude_trusted(&file, &first.dir) && claude_trusted(&file, &later.dir));
        let third = crate::channel::create(&company, &crate::channel::NewChannel { name: "third".into(), ..Default::default() }).unwrap();
        channel_created(&crate::Company::open(&company).unwrap(), &third, &file).unwrap();
        assert!(claude_trusted(&file, &third.dir));
    }
}
