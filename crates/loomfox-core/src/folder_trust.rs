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
        trust_claude(claude_json, &dir)?;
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

/// Takes back "every bot": a bot hired later asks again, and the bots [`grant_everyone`] let in
/// lose the grant. Claude Code's own record of a folder is the agent's to keep; Loomfox never
/// removes an entry from its file. Returns the bots that lost the grant.
pub fn revoke_everyone(company: &Path) -> Result<Vec<String>, String> {
    let file = company.join("company.toml");
    let given: Vec<String> = crate::read_regular(&file)
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| table.get(EVERYONE_GRANTED).and_then(|value| value.as_array().cloned()))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect();
    let mut taken = Vec::new();
    for id in given {
        if crate::fox::set_trust_folders(company, &id, false).is_ok() {
            taken.push(id);
        }
    }
    crate::fox::remove_top_level(&file, EVERYONE)?;
    crate::fox::remove_top_level(&file, EVERYONE_GRANTED)?;
    Ok(taken)
}

/// A channel was made: when any hired bot of the company has the grant, Claude Code's trust is
/// recorded for its folder too.
pub fn channel_created(company: &crate::Company, channel: &crate::channel::Channel, claude_json: &Path) -> Result<(), String> {
    if everyone_trusted(&company.path) || company.foxes().iter().any(|fox| fox.trust_folders && !fox.pending) {
        trust_claude(claude_json, &channel.dir)?;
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
        assert_eq!(revoke_everyone(&company).unwrap(), ["nadia"]);
        assert!(!everyone_trusted(&company));
        assert!(granted("mira") && !granted("nadia"));
        let text = std::fs::read_to_string(company.join("company.toml")).unwrap();
        assert!(!text.contains("trust_all"), "{text}");
        // Nothing to take back the second time.
        assert!(revoke_everyone(&company).unwrap().is_empty());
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
