//! The folder trust a bot's agent needs to work in a channel's own folder unattended.
//!
//! A bot woken in a channel with no project works in `channels/<name>/` (a folder with no code,
//! made by Loomfox). Claude Code and Codex ask once before working in a folder they haven't
//! trusted, and Loomfox never answers that prompt. So the user grants it in Loomfox instead:
//! when hiring the bot ("Let its agent work in this company's channel folders and in your DMs"), or with Allow
//! on the thread's note for a bot hired before. The grant is kept in `fox.toml`
//! (`trust_folders = true`) and only ever covers the company's channel folders and the bot's own DM
//! folder (`direct/<bot>`, where it works when you message it):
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

/// The key Loomfox writes for `dir` in Claude Code's file: [`key_of`], with forward slashes on
/// Windows, as Claude Code keys a folder there now (it moved from `C:\Users\…` to `C:/Users/…`;
/// anthropics/claude-code#73317, #86685, #88418). Elsewhere the same as [`key_of`].
fn claude_key(dir: &Path) -> String {
    let key = key_of(dir);
    if cfg!(windows) { key.replace('\\', "/") } else { key }
}

/// A key of Claude Code's file as Windows names a folder: no `\\?\` prefix, backslashes, and the
/// drive letter in capitals, so `C:\x`, `C:/x` and `c:/x` read as one folder. Only used on Windows:
/// elsewhere a backslash is a character of a file's name, and keys match exactly.
fn windows_form(key: &str) -> String {
    let key = key.strip_prefix(r"\\?\").unwrap_or(key);
    let mut out = key.replace('/', "\\");
    if out.as_bytes().get(1) == Some(&b':') && out.as_bytes()[0].is_ascii_alphabetic() {
        out[..1].make_ascii_uppercase();
    }
    out
}

/// Whether `file_key`, a key of Claude Code's file, names the folder Loomfox keys as `key` (on
/// Windows, `windows`: however it is spelt).
fn names_folder_on(file_key: &str, key: &str, windows: bool) -> bool {
    file_key == key || (windows && windows_form(file_key) == windows_form(key))
}

/// The entries of Claude Code's `projects` that name `dir`, the ones Claude Code goes by first:
/// the key Loomfox writes ([`claude_key`]) when it is there, else other forward-slash spellings
/// (another drive letter case), else the old backslash ones. Claude Code goes by the
/// forward-slash entry on Windows now, whatever an older backslash one says.
fn entries_for<'a>(projects: &'a serde_json::Map<String, serde_json::Value>, dir: &Path) -> Vec<(&'a String, &'a serde_json::Value)> {
    entries_named(projects, &key_of(dir), &claude_key(dir), cfg!(windows))
}

/// [`entries_for`] the folder Loomfox keys as `key` and writes as `written`.
fn entries_named<'a>(
    projects: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
    written: &str,
    windows: bool,
) -> Vec<(&'a String, &'a serde_json::Value)> {
    let found: Vec<(&String, &serde_json::Value)> = projects.iter().filter(|(file_key, _)| names_folder_on(file_key, key, windows)).collect();
    let rank = |file_key: &str| if file_key == written { 0 } else if !file_key.contains('\\') { 1 } else { 2 };
    let Some(best) = found.iter().map(|(file_key, _)| rank(file_key)).min() else { return Vec::new() };
    found.into_iter().filter(|(file_key, _)| rank(file_key) == best).collect()
}

/// The entry of Claude Code's state `state` (`~/.claude.json`, parsed) that Claude Code goes by
/// for `dir` ([`entries_for`]).
pub fn claude_entry<'a>(state: &'a serde_json::Value, dir: &Path) -> Option<&'a serde_json::Value> {
    entries_for(state.get("projects")?.as_object()?, dir).into_iter().next().map(|(_, entry)| entry)
}

/// Whether the entries Claude Code goes by for the folder in `state` trust it: one says so and
/// none says it isn't.
fn trusted_named(state: &serde_json::Value, key: &str, written: &str, windows: bool) -> bool {
    let Some(projects) = state.get("projects").and_then(|projects| projects.as_object()) else { return false };
    let said: Vec<Option<bool>> = entries_named(projects, key, written, windows).iter().map(|(_, entry)| entry.get(ACCEPTED).and_then(|v| v.as_bool())).collect();
    said.contains(&Some(true)) && !said.contains(&Some(false))
}

/// The key [`trust_claude`] sets for the folder Loomfox keys as `key` and writes as `written`:
/// the entry Claude Code goes by when there is one (no second spelling), else `written`.
fn write_key(state: Option<&serde_json::Value>, key: &str, written: &str, windows: bool) -> String {
    state
        .and_then(|state| state.get("projects")?.as_object())
        .and_then(|projects| entries_named(projects, key, written, windows).first().map(|(file_key, _)| (*file_key).clone()))
        .unwrap_or_else(|| written.to_string())
}

/// Every key of `state`'s `projects` that names the folder Loomfox keys as `key` and trusts it,
/// spelt as the file spells it: what [`untrust_claude`] turns false.
fn trusting_keys(state: &serde_json::Value, key: &str, windows: bool) -> Vec<String> {
    state
        .get("projects")
        .and_then(|projects| projects.as_object())
        .map(|projects| {
            projects
                .iter()
                .filter(|(file_key, entry)| names_folder_on(file_key, key, windows) && entry.get(ACCEPTED).and_then(|v| v.as_bool()) == Some(true))
                .map(|(file_key, _)| file_key.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Whether `file` records Claude Code's trust for `dir` itself.
pub fn claude_trusted(file: &Path, dir: &Path) -> bool {
    claude_trusts_key(file, &key_of(dir))
}

/// [`claude_trusted`] for the folder Loomfox keys as `key` ([`folder_key`]): one that may be gone.
pub(crate) fn claude_trusts_key(file: &Path, key: &str) -> bool {
    let file = file.real_path().unwrap_or_else(|_| file.to_path_buf());
    let Some(value) = crate::read_regular(&file).and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok()) else {
        return false;
    };
    let written = if cfg!(windows) { key.replace('\\', "/") } else { key.to_string() };
    trusted_named(&value, key, &written, cfg!(windows))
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
    // The entry Claude Code goes by when there is one (no second spelling of the folder),
    // else a new one in the form it uses now.
    let parsed: Option<serde_json::Value> = serde_json::from_str(&text).ok();
    let key = write_key(parsed.as_ref(), &key_of(dir), &claude_key(dir), cfg!(windows));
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
pub const LEDGER: &str = "folder-trust.json";

/// The scope of the entries written for the company's channel folders (the other scopes are
/// project runs, which a revoke of channel folders leaves alone).
pub const CHANNELS: &str = "channels";

/// The scope of the entries written for one bot's grant of one folder ([`grant_folder`]).
pub const FOLDER: &str = "folder";

/// One entry Loomfox added to Claude Code's file: the agent, the folder (as Claude Code keys
/// it), what it was for, the bots whose grant it stands on, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    pub agent: String,
    pub folder: String,
    pub scope: String,
    pub bots: Vec<String>,
    pub at: String,
    /// Standing on no bot, it should have been taken back from Claude Code's file and that
    /// failed: [`sweep`] and the next revoke try again, and Settings › Access lists it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending_revoke: bool,
}

/// The ledger: none yet is empty; one that can't be read or parsed is an error, so nothing that
/// revokes from it goes on as if Loomfox had written nothing.
fn read_ledger(company: &Path) -> Result<Vec<Written>, String> {
    let path = company.join(LEDGER);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", path.display())),
        Ok(meta) if !meta.is_file() => return Err(format!("{} isn't a file.", path.display())),
        Ok(_) => {},
    }
    let text = crate::read_regular(&path).ok_or_else(|| format!("{} can't be read.", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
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

/// What Loomfox has written into Claude Code's file for this company (none when its ledger
/// can't be read; [`ledger`] says why).
pub fn written(company: &Path) -> Vec<Written> {
    read_ledger(company).unwrap_or_default()
}

/// [`written`], or why the ledger can't be read.
pub fn ledger(company: &Path) -> Result<Vec<Written>, String> {
    read_ledger(company)
}

/// The companies whose ledgers count for `company`: Claude Code's file is one per user, so every
/// company of every globe beside it (`…/globes/{account}/companies/{id}`), else its siblings.
fn neighbours(company: &Path) -> Vec<PathBuf> {
    let Some(companies) = company.parent() else { return vec![company.to_path_buf()] };
    let globes = companies.parent().and_then(Path::parent).filter(|globes| {
        companies.file_name().is_some_and(|name| name == "companies") && globes.file_name().is_some_and(|name| name == "globes")
    });
    let dirs: Vec<PathBuf> = match globes {
        Some(globes) => crate::list_dir(globes).into_iter().filter(|globe| globe.is_dir).map(|globe| globe.path.join("companies")).collect(),
        None => vec![companies.to_path_buf()],
    };
    let mut out: Vec<PathBuf> = dirs.iter().flat_map(|dir| crate::list_dir(dir)).filter(|entry| entry.is_dir).map(|entry| entry.path).collect();
    if !out.iter().any(|path| path == company) {
        out.push(company.to_path_buf());
    }
    out
}

/// Whether Loomfox itself wrote Claude Code's trust of `dir`, for this company or any other
/// (Claude Code's file is the user's, shared by all), as against you trusting it in Claude Code
/// yourself. A ledger that can't be read counts as Loomfox's: it may have.
pub fn loomfox_wrote(company: &Path, dir: &Path) -> bool {
    let key = key_of(dir);
    neighbours(company).iter().any(|company| match read_ledger(company) {
        Ok(entries) => entries.iter().any(|entry| entry.folder == key),
        Err(_) => true,
    })
}

/// [`trust_claude`] for `bots`, which is kept: an entry Loomfox adds is recorded (agent, folder,
/// bots, time), and a later bot standing on the same entry is added to it. An entry that was
/// there already, which you made, is never recorded.
pub fn trust_claude_for(company: &Path, bots: &[String], scope: &str, file: &Path, dir: &Path) -> Result<Trusted, String> {
    // The ledger first: an unreadable one stops this before Claude Code's file is touched.
    let mut entries = read_ledger(company)?;
    let done = trust_claude(file, dir)?;
    if done == Trusted::NoClaude {
        return Ok(done);
    }
    let key = key_of(dir);
    let at = entries.iter().position(|entry| entry.folder == key && entry.scope == scope);
    if at.is_none() && done == Trusted::Already {
        return Ok(done);
    }
    let before = entries.clone();
    let at = at.unwrap_or_else(|| {
        entries.push(Written { agent: "claude".into(), folder: key, scope: scope.into(), bots: Vec::new(), at: crate::time::now(), pending_revoke: false });
        entries.len() - 1
    });
    for bot in bots {
        if !entries[at].bots.contains(bot) {
            entries[at].bots.push(bot.clone());
        }
    }
    entries[at].pending_revoke = false;
    if entries != before
        && let Err(error) = write_ledger(company, &entries)
    {
        // Unrecorded, the entry would pass for one of yours: take back what was just written.
        if done == Trusted::Written {
            let _ = untrust_claude(file, dir);
        }
        return Err(error);
    }
    Ok(done)
}

/// Takes back Claude Code's trust of `dir` in `file`: `hasTrustDialogAccepted` goes back to
/// false (Claude Code's own state for a folder it has not been allowed in), every other byte
/// stays, and the new file replaces the old one in one rename. False only when there is no such
/// file, or it reads and doesn't trust `dir`; anything else (no path, unreadable, not JSON) is
/// an error, so a revoke never passes for done.
pub fn untrust_claude(file: &Path, dir: &Path) -> Result<bool, String> {
    if file.as_os_str().is_empty() {
        return Err("There is no Claude Code settings file to change (no home folder).".into());
    }
    let file = match file.real_path() {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("{}: {error}", file.display())),
    };
    let text = crate::read_regular(&file).ok_or_else(|| format!("{} can't be read.", file.display()))?;
    let parsed: serde_json::Value = serde_json::from_str(&text).map_err(|error| format!("{}: {error}", file.display()))?;
    // Every spelling of the folder that trusts it, so none is left for Claude Code to go by.
    let trusting = trusting_keys(&parsed, &key_of(dir), cfg!(windows));
    if trusting.is_empty() {
        return Ok(false);
    }
    let unsafe_file = || format!("{} isn't a settings file Loomfox can change safely.", file.display());
    let mut changed = text.clone();
    for file_key in &trusting {
        changed = without_trust(&changed, file_key).ok_or_else(unsafe_file)?;
    }
    crate::write_atomic(&file, changed.as_bytes()).map_err(|error| format!("{}: {error}", file.display()))?;
    Ok(true)
}

/// The channel folders of `company`, as Claude Code would be started in them.
fn channel_folders(company: &Path) -> Vec<PathBuf> {
    crate::channel::list(company).into_iter().map(|channel| channel.dir).collect()
}

/// Grants you made in Loomfox, as only Loomfox keeps them: in its own state folder, by the
/// company's folder as it is on disk ([`crate::fs::folder_key`]), never in the company folder,
/// which bots can write. `trust_folders` and `trust_projects` in a bot's `fox.toml`, "every bot"
/// in `company.toml` and the grants file only count when this record has them too, so a bot that
/// writes one of them into a file grants itself nothing. Only a vouching process (the app and
/// the session host, [`crate::channel::vouch_for_own_posts`]) adds to it; anyone may take from
/// it, since that only takes trust away. Bots are kept by their own folder's identity, so a bot
/// fired and brought back, or a new bot under an old id, starts with nothing kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Kept {
    #[serde(default)]
    pub everyone: bool,
    /// Bots let into all channel folders, by [`bot_key`].
    #[serde(default)]
    pub bots: Vec<String>,
    /// (bot, project id): bots let into a project's folders.
    #[serde(default)]
    pub projects: Vec<(String, String)>,
    /// (bot, folder as grants key it): bots let into one folder.
    #[serde(default)]
    pub folders: Vec<(String, String)>,
}

fn kept_file(company: &Path) -> Option<PathBuf> {
    let key = crate::fs::folder_key(company)?;
    Some(crate::git::state_file("folder-grants")?.join(format!("{key}.json")))
}

/// Bot `id`'s folder as it is on disk, as [`Kept`] names it.
pub(crate) fn bot_key(company: &Path, id: &str) -> Option<String> {
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
        return None;
    }
    crate::fs::folder_key(&company.join("foxes").join(id))
}

/// What Loomfox kept for `company`: nothing when there is no record or it can't be read.
pub(crate) fn kept(company: &Path) -> Kept {
    kept_file(company).and_then(|file| crate::read_regular(&file)).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Changes the record ([`Kept`]): `grow` adds (only in a vouching process; elsewhere it does
/// nothing), `shrink` takes away (anywhere). Best effort: a grant that can't be kept doesn't count.
fn change_kept(company: &Path, grow: bool, change: impl FnOnce(&mut Kept)) {
    if grow && !crate::channel::vouching() {
        return;
    }
    let Some(file) = kept_file(company) else { return };
    let mut record = kept(company);
    let before = record.clone();
    change(&mut record);
    if record == before {
        return;
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(&record) {
        let _ = crate::write_atomic(&file, format!("{text}\n").as_bytes());
    }
}

/// Keeps, or takes back, bot `id`'s grant of all channel folders.
pub(crate) fn keep_bot(company: &Path, id: &str, on: bool) {
    let Some(key) = bot_key(company, id) else { return };
    change_kept(company, on, |record| {
        record.bots.retain(|bot| *bot != key);
        if on {
            record.bots.push(key);
        }
    });
}

/// Keeps bot `id`'s grant of `project`'s folders.
pub(crate) fn keep_project(company: &Path, id: &str, project: &str) {
    let Some(key) = bot_key(company, id) else { return };
    change_kept(company, true, |record| {
        if !record.projects.iter().any(|(bot, kept)| *bot == key && kept == project) {
            record.projects.push((key, project.to_string()));
        }
    });
}

/// Takes back every project grant of bot `id`.
pub(crate) fn forget_projects(company: &Path, id: &str) {
    let Some(key) = bot_key(company, id) else { return };
    change_kept(company, false, |record| record.projects.retain(|(bot, _)| *bot != key));
}

/// Takes back everything kept for bot `id` (it was fired, or is coming back from the Trash).
pub fn forget_bot(company: &Path, id: &str) {
    let Some(key) = bot_key(company, id) else { return };
    change_kept(company, false, |record| {
        record.bots.retain(|bot| *bot != key);
        record.projects.retain(|(bot, _)| *bot != key);
        record.folders.retain(|(bot, _)| *bot != key);
    });
}

/// Whether bot `id`'s grant of all channel folders, said in its `fox.toml`, was kept.
pub(crate) fn kept_bot(record: &Kept, company: &Path, id: &str) -> bool {
    bot_key(company, id).is_some_and(|key| record.bots.contains(&key))
}

/// Whether bot `id`'s grant of `project`, said in its `fox.toml`, was kept.
pub(crate) fn kept_project(record: &Kept, company: &Path, id: &str, project: &str) -> bool {
    bot_key(company, id).is_some_and(|key| record.projects.iter().any(|(bot, kept)| *bot == key && kept == project))
}

/// You let worker `id`'s agent work in the company's channel folders, and in its own DM folder
/// (`direct/<id>`, where it works when you message it): the grant is saved in its `fox.toml`,
/// and Claude Code's trust is recorded in `claude_json` for every such folder there is now
/// (later ones get it as they are made, [`channel_created`], or at the bot's first DM).
pub fn grant(company: &Path, id: &str, claude_json: &Path) -> Result<(), String> {
    crate::fox::set_trust_folders(company, id, true)?;
    let dm = crate::workflow_chat::dir(company, id);
    for dir in channel_folders(company).into_iter().chain(dm.is_dir().then_some(dm)) {
        trust_claude_for(company, &[id.to_string()], CHANNELS, claude_json, &dir)?;
    }
    Ok(())
}

/// `company.toml` key: you let every bot of the company, now and later, work in its channel
/// folders (the "Every bot" choice on a folder request).
const EVERYONE: &str = "trust_all_folders";

/// Whether you let every bot of the company work in its channel folders ([`grant_everyone`]).
/// Only when Loomfox kept it ([`Kept`]): a `company.toml` a bot edits grants nothing.
pub fn everyone_trusted(company: &Path) -> bool {
    crate::read_regular(&company.join("company.toml"))
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| table.get(EVERYONE).and_then(|value| value.as_bool()))
        .unwrap_or(false)
        && kept(company).everyone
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
    change_kept(company, true, |record| record.everyone = true);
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
/// the grant, and the Claude Code trust entries Loomfox wrote that nothing stands behind any more
/// are taken back ([`sweep`]). A bot you allowed on its own keeps its own grant, and an entry
/// you made yourself is never touched.
pub fn revoke_everyone(company: &Path, claude_json: &Path) -> Result<Revoked, String> {
    let file = company.join("company.toml");
    let given: Vec<String> = crate::read_regular(&file)
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| table.get(EVERYONE_GRANTED).and_then(|value| value.as_array().cloned()))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect();
    let mut revoked = Revoked::default();
    for id in given {
        if crate::fox::set_trust_folders(company, &id, false).is_ok() {
            revoked.bots.push(id);
        }
    }
    change_kept(company, false, |record| record.everyone = false);
    crate::fox::remove_top_level(&file, EVERYONE)?;
    crate::fox::remove_top_level(&file, EVERYONE_GRANTED)?;
    revoked.folders = sweep(company, claude_json)?;
    Ok(revoked)
}

/// `grants` file in the company's folder: the folders you let one bot work in, each its own
/// record (bot, folder, when), kept apart from the bot's `trust_folders` (all channel folders)
/// and the company's "every bot".
const GRANTS: &str = "folder-grants.json";

/// You let `bot` work in `folder` (as Claude Code keys it), and in that folder only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderGrant {
    pub bot: String,
    pub folder: String,
    pub at: String,
}

/// The folders you let single bots work in (none when the file can't be read; [`grants`] says).
pub fn folder_grants(company: &Path) -> Vec<FolderGrant> {
    grants(company).unwrap_or_default()
}

/// [`folder_grants`], or why the file can't be read: none yet is empty.
pub fn grants(company: &Path) -> Result<Vec<FolderGrant>, String> {
    let path = company.join(GRANTS);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", path.display())),
        Ok(meta) if !meta.is_file() => return Err(format!("{} isn't a file.", path.display())),
        Ok(_) => {},
    }
    let text = crate::read_regular(&path).ok_or_else(|| format!("{} can't be read.", path.display()))?;
    let mut list: Vec<FolderGrant> = serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    // Only the grants Loomfox kept: one a bot wrote into the file is no grant.
    let record = kept(company);
    list.retain(|grant| bot_key(company, &grant.bot).is_some_and(|key| record.folders.iter().any(|(bot, folder)| *bot == key && *folder == grant.folder)));
    Ok(list)
}

/// Bot `bot` is gone: its grants come out of the grants file, whether or not Claude Code's file
/// can be changed too. An unreadable grants file is left and is an error.
pub fn drop_grants(company: &Path, bot: &str) -> Result<(), String> {
    let mut list = grants(company)?;
    let before = list.len();
    list.retain(|grant| grant.bot != bot);
    if list.len() != before { write_grants(company, &list) } else { Ok(()) }
}

/// Bot `bot` is gone: it comes off every entry of the ledger, without touching Claude Code's
/// file. An entry left standing on no bot is marked [`Written::pending_revoke`], for [`sweep`]
/// and Settings › Access.
pub fn drop_from_ledger(company: &Path, bot: &str) -> Result<(), String> {
    let mut entries = read_ledger(company)?;
    let before = entries.clone();
    for entry in entries.iter_mut().filter(|entry| entry.bots.iter().any(|id| id == bot)) {
        entry.bots.retain(|id| id != bot);
        entry.pending_revoke |= entry.bots.is_empty();
    }
    if entries != before { write_ledger(company, &entries) } else { Ok(()) }
}

/// Whether bot `bot` has no grant and no ledger entry left; an unreadable file is an error.
pub fn holds_nothing(company: &Path, bot: &str) -> Result<bool, String> {
    Ok(!grants(company)?.iter().any(|grant| grant.bot == bot) && !read_ledger(company)?.iter().any(|entry| entry.bots.iter().any(|id| id == bot)))
}

/// The folders Loomfox wrote Claude Code's trust of that no bot stands behind and that are still
/// trusted (a take-back failed, or is waiting): Settings › Access lists them with Remove.
pub fn left_trusted(company: &Path, claude_json: &Path) -> Vec<String> {
    let mut out: Vec<String> = written(company)
        .into_iter()
        .filter(|entry| entry.bots.is_empty() && (entry.pending_revoke || entry.scope.starts_with("project:")))
        .filter(|entry| claude_trusted(claude_json, Path::new(&entry.folder)))
        .map(|entry| entry.folder)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Remove on a [`left_trusted`] row: takes back Claude Code's trust of `folder` and clears the
/// entry's mark. Only for an entry standing on no bot.
pub fn remove_left(company: &Path, folder: &str, claude_json: &Path) -> Result<(), String> {
    let mut entries = read_ledger(company)?;
    if !entries.iter().any(|entry| entry.folder == folder && entry.bots.is_empty()) {
        return Err("A bot still stands behind that folder; remove its access instead.".into());
    }
    untrust_claude(claude_json, Path::new(folder))?;
    for entry in entries.iter_mut().filter(|entry| entry.folder == folder && entry.bots.is_empty()) {
        entry.pending_revoke = false;
    }
    write_ledger(company, &entries)
}

fn write_grants(company: &Path, grants: &[FolderGrant]) -> Result<(), String> {
    // What the file no longer has is no longer kept either.
    let wanted: Vec<(String, String)> = grants.iter().filter_map(|grant| Some((bot_key(company, &grant.bot)?, grant.folder.clone()))).collect();
    change_kept(company, false, |record| record.folders.retain(|pair| wanted.contains(pair)));
    let path = company.join(GRANTS);
    if grants.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {error}", path.display())),
            _ => Ok(()),
        };
    }
    let text = serde_json::to_string_pretty(grants).map_err(|error| error.to_string())?;
    crate::write_atomic(&path, format!("{text}\n").as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// Folder `dir` is about to be deleted (a channel's): every bot's grant of it comes out of the
/// grants file, and the Claude Code trust Loomfox wrote for it is taken back from `claude_json`.
/// Its ledger entries stay, standing on no bot (as [`sweep`] leaves them), so [`loomfox_wrote`]
/// keeps saying Loomfox wrote this path: should the trust come back (Claude Code restoring its
/// file), a new folder at the same path still needs a fresh grant. Trust you gave it yourself
/// (no entry) stays.
/// Call it while `dir` still exists (Claude Code keys it by its real path). An error changes
/// nothing after it, so the caller can stop before removing the folder.
pub fn forget_folder(company: &Path, dir: &Path, claude_json: Option<&Path>) -> Result<(), String> {
    let key = key_of(dir);
    let mut list = grants(company)?;
    let mut entries = read_ledger(company)?;
    if entries.iter().any(|entry| entry.folder == key) {
        let file = claude_json.ok_or("There is no Claude Code settings file to change (no home folder).")?;
        untrust_claude(file, dir)?;
        for entry in entries.iter_mut().filter(|entry| entry.folder == key) {
            entry.bots.clear();
            entry.pending_revoke = false;
        }
        write_ledger(company, &entries)?;
    }
    let before = list.len();
    list.retain(|grant| grant.folder != key);
    if list.len() != before { write_grants(company, &list) } else { Ok(()) }
}

/// The folder as grants and Claude Code's file key it.
pub fn folder_key(dir: &Path) -> String {
    key_of(dir)
}

/// Whether `bot` may work in `dir` unasked: you let every bot, or this bot in all channel
/// folders (`trust_folders`), or this bot in this folder ([`grant_folder`]).
pub fn granted(company: &crate::Company, bot: &str, dir: &Path) -> bool {
    if everyone_trusted(&company.path) || company.foxes().iter().any(|fox| fox.id == bot && fox.trust_folders) {
        return true;
    }
    let key = key_of(dir);
    folder_grants(&company.path).iter().any(|grant| grant.bot == bot && grant.folder == key)
}

/// You let `bot` work in `dir`, and only there: the grant is recorded, and Claude Code's trust of
/// the folder is written ([`trust_claude_for`]) for a bot whose agent keeps one.
pub fn grant_folder(company: &Path, bot: &str, dir: &Path, claude_json: &Path, claude: bool) -> Result<(), String> {
    let key = key_of(dir);
    let mut grants = folder_grants(company);
    if !grants.iter().any(|grant| grant.bot == bot && grant.folder == key) {
        grants.push(FolderGrant { bot: bot.to_string(), folder: key.clone(), at: crate::time::now() });
        write_grants(company, &grants)?;
    }
    if let Some(bot_key) = bot_key(company, bot) {
        change_kept(company, true, |record| {
            if !record.folders.iter().any(|(kept, folder)| *kept == bot_key && *folder == key) {
                record.folders.push((bot_key, key));
            }
        });
    }
    if claude {
        trust_claude_for(company, &[bot.to_string()], FOLDER, claude_json, dir)?;
    }
    Ok(())
}

/// Takes back one bot's grant of one folder ([`grant_folder`]); Claude Code's trust Loomfox wrote
/// for it goes when nothing else stands behind it ([`sweep`]).
pub fn revoke_folder(company: &Path, bot: &str, folder: &str, claude_json: &Path) -> Result<Revoked, String> {
    let mut grants = grants(company)?;
    let before = grants.len();
    grants.retain(|grant| !(grant.bot == bot && grant.folder == folder));
    let mut revoked = Revoked::default();
    if grants.len() != before {
        write_grants(company, &grants)?;
        revoked.bots.push(bot.to_string());
    }
    revoked.folders = sweep(company, claude_json)?;
    Ok(revoked)
}

/// Takes back one bot's grant of all the company's channel folders (`trust_folders`); the folders
/// you let it work in one by one ([`grant_folder`]) stay.
pub fn revoke_bot(company: &Path, bot: &str, claude_json: &Path) -> Result<Revoked, String> {
    let had = crate::Company::open(company).is_some_and(|view| view.foxes().iter().any(|fox| fox.id == bot && fox.trust_folders));
    let mut revoked = Revoked::default();
    if had {
        crate::fox::set_trust_folders(company, bot, false)?;
        revoked.bots.push(bot.to_string());
    }
    revoked.folders = sweep(company, claude_json)?;
    Ok(revoked)
}

/// Takes back the Claude Code trust entries Loomfox wrote that no grant stands behind any more:
/// an entry stands while you let every bot, or any bot work in all channel folders and it is one,
/// or any bot work in that folder. The record is kept, standing on no bot, so an entry Claude
/// Code later writes back is still known as Loomfox's and not mistaken for one of yours. Entries
/// for a project's folders are left alone. Returns the folders taken back, with the bots that
/// stood on them.
fn sweep(company: &Path, claude_json: &Path) -> Result<Vec<(String, Vec<String>)>, String> {
    let everyone = everyone_trusted(company);
    let trusting: Vec<String> = crate::Company::open(company)
        .map(|view| view.foxes().into_iter().filter(|fox| fox.trust_folders && !fox.pending).map(|fox| fox.id).collect())
        .unwrap_or_default();
    let channels: Vec<String> = channel_folders(company).iter().map(|dir| key_of(dir)).collect();
    let grants = folder_grants(company);
    let mut left = Vec::new();
    let mut undone = Vec::new();
    for mut entry in read_ledger(company)? {
        if entry.scope.starts_with("project:") {
            // One whose take-back failed before is tried again; failing, it stays marked.
            if entry.pending_revoke && entry.bots.is_empty() {
                match untrust_claude(claude_json, Path::new(&entry.folder)) {
                    Ok(true) => {
                        entry.pending_revoke = false;
                        undone.push((entry.folder.clone(), Vec::new()));
                    },
                    Ok(false) => entry.pending_revoke = false,
                    Err(_) => {},
                }
            }
            left.push(entry);
            continue;
        }
        let in_channels = channels.contains(&entry.folder);
        // A bot's own DM folder stands on its grant of the channel folders too, and on no other's.
        let own_dm = |bot: &str| trusting.iter().any(|id| id == bot) && key_of(&crate::workflow_chat::dir(company, bot)) == entry.folder;
        let granted = |bot: &str| everyone || (in_channels && trusting.iter().any(|id| id == bot)) || own_dm(bot) || grants.iter().any(|grant| grant.bot == bot && grant.folder == entry.folder);
        let gone: Vec<String> = entry.bots.iter().filter(|bot| !granted(bot)).cloned().collect();
        entry.bots.retain(|bot| granted(bot));
        let stands = everyone || (in_channels && !trusting.is_empty()) || trusting.iter().any(|bot| own_dm(bot)) || grants.iter().any(|grant| grant.folder == entry.folder);
        if !stands && untrust_claude(claude_json, Path::new(&entry.folder))? {
            undone.push((entry.folder.clone(), gone));
        }
        left.push(entry);
    }
    write_ledger(company, &left)?;
    Ok(undone)
}

/// Bot `bot` is gone (fired): it comes off the project-folder entries Loomfox wrote, and each
/// entry that stands on no bot now is taken back from Claude Code's file. The records stay,
/// standing on no bot, as [`sweep`] keeps them. Returns the folders taken back; or the folders
/// that couldn't be (the rest are still done), or the ledger itself when it can't be read, in
/// which case nothing is written.
pub fn drop_from_projects(company: &Path, bot: &str, claude_json: &Path) -> Result<Vec<String>, Vec<String>> {
    let mut entries = read_ledger(company).map_err(|error| vec![error])?;
    let mut undone = Vec::new();
    let mut failed = Vec::new();
    for entry in entries.iter_mut().filter(|entry| entry.scope.starts_with("project:")) {
        entry.bots.retain(|id| id != bot);
        if entry.bots.is_empty() {
            match untrust_claude(claude_json, Path::new(&entry.folder)) {
                Ok(true) => undone.push(entry.folder.clone()),
                Ok(false) => {},
                Err(_) => failed.push(entry.folder.clone()),
            }
            entry.pending_revoke = failed.last() == Some(&entry.folder);
        }
    }
    if let Err(error) = write_ledger(company, &entries) {
        failed.push(error);
    }
    if failed.is_empty() { Ok(undone) } else { Err(failed) }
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

/// `text` (a JSON object) with `projects[key].hasTrustDialogAccepted` (`key` exactly as the file
/// spells it) turned from true to false and every other byte as it was. None when `text` isn't
/// of that shape, or the result wouldn't read back as exactly that one change.
fn without_trust(text: &str, key: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let root = skip_ws(bytes, 0);
    let found = members(bytes, root)?;
    let projects = found.iter().find(|member| member.key == "projects")?;
    let listed = members(bytes, projects.value)?;
    let this = listed.iter().find(|member| member.key == key)?;
    let fields = members(bytes, this.value)?;
    let field = fields.iter().find(|member| member.key == ACCEPTED)?;
    let changed = format!("{}false{}", &text[..field.value], &text[field.end..]);
    let mut expected: serde_json::Value = serde_json::from_str(text).ok()?;
    *expected.pointer_mut(&format!("/projects/{}/{ACCEPTED}", key.replace('~', "~0").replace('/', "~1")))? = serde_json::Value::Bool(false);
    (serde_json::from_str::<serde_json::Value>(&changed).ok()? == expected).then_some(changed)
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

    #[test]
    fn a_windows_key_is_one_folder_however_it_is_spelt() {
        assert_eq!(windows_form(r"C:\Users\ren\code"), r"C:\Users\ren\code");
        assert_eq!(windows_form("c:/Users/ren/code"), r"C:\Users\ren\code");
        assert_eq!(windows_form(r"\\?\C:\Users\ren\code"), r"C:\Users\ren\code");
        assert!(names_folder_on("c:/Users/ren/code", r"C:\Users\ren\code", true));
        assert!(!names_folder_on("C:/Users/ren/other", r"C:\Users\ren\code", true));
        // Elsewhere a backslash is part of a name: only the exact key.
        assert!(!names_folder_on(r"/home/ren\code", "/home/ren/code", false));
        assert!(names_folder_on("/home/ren/code", "/home/ren/code", false));
    }

    #[test]
    fn claude_code_goes_by_its_forward_slash_entry_on_windows() {
        let (key, written) = (r"C:\Users\ren\code", "C:/Users/ren/code");
        let trusted = |projects: serde_json::Value| trusted_named(&serde_json::json!({ "projects": projects }), key, written, true);
        // Either spelling alone, any drive letter case.
        assert!(trusted(serde_json::json!({ key: { ACCEPTED: true } })));
        assert!(trusted(serde_json::json!({ written: { ACCEPTED: true } })));
        assert!(trusted(serde_json::json!({ "c:/Users/ren/code": { ACCEPTED: true } })));
        // The old backslash entry trusted and the forward-slash one not (#88418): Claude Code
        // asks, so it isn't trusted.
        assert!(!trusted(serde_json::json!({ key: { ACCEPTED: true }, written: { ACCEPTED: false } })));
        assert!(trusted(serde_json::json!({ key: { ACCEPTED: false }, written: { ACCEPTED: true } })));
        // Two drive letter cases that disagree (#86685): the one Loomfox writes decides.
        assert!(trusted(serde_json::json!({ written: { ACCEPTED: true }, "c:/Users/ren/code": { ACCEPTED: false } })));
        assert!(trusted(serde_json::json!({ "c:/Users/ren/code": { ACCEPTED: true }, key: { ACCEPTED: false } })));
        assert!(!trusted(serde_json::json!({ "c:/Users/ren/code": { ACCEPTED: false }, key: { ACCEPTED: true } })));
        assert!(!trusted(serde_json::json!({ "C:/Users/ren/other": { ACCEPTED: true } })));
    }

    /// Trust written, read and taken back with Windows keys, on every platform: what a grant and
    /// a channel's delete do on Windows, from a file Claude Code has keyed either way or not at all.
    #[test]
    fn windows_keys_make_the_round_trip_trust_read_and_take_back() {
        let (key, written) = (r"C:\Users\ren\co\channels\gone", "C:/Users/ren/co/channels/gone");
        let starts = [
            "{\"projects\": {}}\n".to_string(),
            "{}".to_string(),
            serde_json::json!({ "projects": { key: { ACCEPTED: false, "x": 1 } } }).to_string(),
            serde_json::json!({ "projects": { "c:/Users/ren/co/channels/gone": { ACCEPTED: false } } }).to_string(),
            serde_json::json!({ "projects": { key: { ACCEPTED: true }, written: { ACCEPTED: false } } }).to_string(),
        ];
        for text in starts {
            let parse = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
            assert!(!trusted_named(&parse(&text), key, written, true), "{text}");
            // Trust: the entry Claude Code goes by, or a new one as it keys folders now.
            let set = write_key(Some(&parse(&text)), key, written, true);
            let trusted = with_trust(&text, &set).unwrap();
            assert!(trusted_named(&parse(&trusted), key, written, true), "{text} → {trusted}");
            let spellings = parse(&trusted)["projects"].as_object().unwrap().len();
            assert_eq!(spellings, parse(&text).get("projects").and_then(|p| p.as_object()).map_or(0, |p| p.len()).max(1), "no second spelling: {trusted}");
            // Taken back: every spelling that trusts it.
            let mut back = trusted.clone();
            for file_key in trusting_keys(&parse(&trusted), key, true) {
                back = without_trust(&back, &file_key).unwrap();
            }
            assert!(!trusted_named(&parse(&back), key, written, true), "{trusted} → {back}");
            assert!(trusting_keys(&parse(&back), key, true).is_empty(), "{back}");
        }
    }

    /// Claude Code's file keyed as Loomfox keys the folder, and as Claude Code on Windows does now
    /// (forward slashes, drive letter in lower case): read, taken back and written to as one.
    #[test]
    fn trust_is_read_taken_back_and_written_in_either_key_form() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("code");
        std::fs::create_dir_all(&dir).unwrap();
        let file = tmp.path().join(".claude.json");
        let forward = {
            let key = key_of(&dir).replace('\\', "/");
            if cfg!(windows) { key[..1].to_ascii_lowercase() + &key[1..] } else { key }
        };
        for form in [key_of(&dir), forward] {
            let other = serde_json::json!({ "x": 1 });
            std::fs::write(&file, serde_json::json!({ "projects": { &form: { ACCEPTED: true, "other": other } } }).to_string()).unwrap();
            assert!(claude_trusted(&file, &dir), "{form}");
            assert_eq!(trust_claude(&file, &dir).unwrap(), Trusted::Already, "{form}");
            assert!(untrust_claude(&file, &dir).unwrap(), "{form}");
            assert!(!claude_trusted(&file, &dir), "{form}");
            let read = |file: &Path| serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(file).unwrap()).unwrap();
            assert_eq!(read(&file)["projects"][&form][ACCEPTED], false, "{form}");
            assert_eq!(read(&file)["projects"][&form]["other"]["x"], 1, "{form}");
            // Trusted again: in that same entry, with no second spelling added.
            assert_eq!(trust_claude(&file, &dir).unwrap(), Trusted::Written, "{form}");
            assert!(claude_trusted(&file, &dir), "{form}");
            assert_eq!(read(&file)["projects"][&form][ACCEPTED], true, "{form}");
            assert_eq!(read(&file)["projects"].as_object().unwrap().len(), 1, "{form}");
        }
        // None yet: written as Claude Code keys it now.
        std::fs::write(&file, "{}").unwrap();
        trust_claude(&file, &dir).unwrap();
        let read = serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(read["projects"][&claude_key(&dir)][ACCEPTED], true);
        assert!(!claude_key(&dir).contains('\\'));
    }

    /// The two spellings disagreeing as in anthropics/claude-code#88418: not trusted; trust sets
    /// the forward-slash entry Claude Code goes by, and taking it back clears both.
    #[cfg(windows)]
    #[test]
    fn an_old_backslash_entry_never_passes_for_the_one_claude_code_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("code");
        std::fs::create_dir_all(&dir).unwrap();
        let file = tmp.path().join(".claude.json");
        let (old, new) = (key_of(&dir), claude_key(&dir));
        std::fs::write(&file, serde_json::json!({ "projects": { &old: { ACCEPTED: true }, &new: { ACCEPTED: false } } }).to_string()).unwrap();
        assert!(!claude_trusted(&file, &dir));
        assert_eq!(trust_claude(&file, &dir).unwrap(), Trusted::Written);
        let read = || serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!((read()["projects"][&old][ACCEPTED].clone(), read()["projects"][&new][ACCEPTED].clone()), (true.into(), true.into()));
        assert!(claude_trusted(&file, &dir));
        assert!(untrust_claude(&file, &dir).unwrap());
        assert_eq!((read()["projects"][&old][ACCEPTED].clone(), read()["projects"][&new][ACCEPTED].clone()), (false.into(), false.into()));
    }

    fn scratch() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join(".claude.json");
        let dir = tmp.path().join("co/channels/contribution");
        std::fs::create_dir_all(&dir).unwrap();
        (tmp, file, dir)
    }

    /// A grant a bot writes into a file it can reach (its own fox.toml, company.toml, the grants
    /// file) is no grant: only one given in Loomfox counts, and a bot folder made again under an
    /// old id starts with nothing.
    #[test]
    fn a_grant_a_bot_writes_into_a_file_grants_nothing() {
        let (tmp, file, channel) = scratch();
        let company = tmp.path().join("co");
        std::fs::write(company.join("company.toml"), "name = \"Co\"\ntrust_all_folders = true\n").unwrap();
        std::fs::write(channel.join("channel.toml"), "name = \"contribution\"\nmembers = []\n").unwrap();
        std::fs::write(&file, "{}\n").unwrap();
        for (id, extra) in [("mira", "trust_folders = true\ntrust_projects = [\"shop\"]\n"), ("nadia", "")] {
            let fox = company.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n{extra}")).unwrap();
        }
        let key = key_of(&channel);
        std::fs::write(company.join(GRANTS), format!("[{{\"bot\": \"nadia\", \"folder\": {key:?}, \"at\": \"2026-12-01T00:00:00Z\"}}]\n")).unwrap();
        let view = crate::Company::open(&company).unwrap();
        assert!(!everyone_trusted(&company), "company.toml alone");
        assert!(view.foxes().iter().all(|fox| !fox.trust_folders && fox.trust_projects.is_empty()), "fox.toml alone");
        assert!(folder_grants(&company).is_empty(), "the grants file alone");
        assert!(!granted(&view, "mira", &channel) && !granted(&view, "nadia", &channel));

        // Given in Loomfox, it counts.
        grant(&company, "mira", &file).unwrap();
        grant_folder(&company, "nadia", &channel, &file, false).unwrap();
        crate::fox::trust_project(&company, "mira", "shop").unwrap();
        let view = crate::Company::open(&company).unwrap();
        assert!(granted(&view, "mira", &channel) && granted(&view, "nadia", &channel));
        assert_eq!(view.foxes()[0].trust_projects, ["shop"]);

        // Mira's folder removed and made again (a new bot under her id): her old lines grant nothing.
        let mira = company.join("foxes/mira");
        let text = std::fs::read_to_string(mira.join("fox.toml")).unwrap();
        std::fs::rename(&mira, tmp.path().join("old-mira")).unwrap();
        std::fs::create_dir_all(&mira).unwrap();
        std::fs::write(mira.join("fox.toml"), text).unwrap();
        let view = crate::Company::open(&company).unwrap();
        assert!(!granted(&view, "mira", &channel), "a folder made again");
        assert!(view.foxes().iter().find(|fox| fox.id == "mira").unwrap().trust_projects.is_empty());

        // Taken back, a line written again into the file grants nothing.
        revoke_folder(&company, "nadia", &key, &file).unwrap();
        std::fs::write(company.join(GRANTS), format!("[{{\"bot\": \"nadia\", \"folder\": {key:?}, \"at\": \"2026-12-01T00:00:00Z\"}}]\n")).unwrap();
        assert!(!granted(&crate::Company::open(&company).unwrap(), "nadia", &channel));
    }

    #[test]
    fn trust_changes_only_its_own_key_and_keeps_every_other_byte() {
        let (_tmp, file, dir) = scratch();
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
        assert_eq!(value["projects"][claude_key(&dir).as_str()]["hasTrustDialogAccepted"], true);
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
        #[cfg_attr(not(unix), allow(unused_variables))]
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
    fn a_ledger_that_cant_be_read_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path().join("globes/me/companies/co");
        let folder = tmp.path().join("work");
        std::fs::create_dir_all(&company).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        let claude = tmp.path().join(".claude.json");
        std::fs::write(&claude, format!("{{\"projects\": {{{}: {{\"{ACCEPTED}\": true}}}}}}", serde_json::to_string(&key_of(&folder)).unwrap())).unwrap();
        assert!(!loomfox_wrote(&company, &folder));
        std::fs::write(company.join(LEDGER), "not json").unwrap();
        assert!(ledger(&company).is_err());
        assert!(loomfox_wrote(&company, &folder), "unreadable: Loomfox may have written it");
        assert!(drop_from_projects(&company, "fern", &claude).is_err());
        assert_eq!(std::fs::read_to_string(company.join(LEDGER)).unwrap(), "not json", "left as it was");
        assert!(revoke_bot(&company, "fern", &claude).is_err(), "the sweep stops too");
        assert!(claude_trusted(&claude, &folder));
    }

    #[test]
    fn an_unreadable_ledger_stops_a_trust_before_claude_codes_file_is_touched() {
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path().join("co");
        let folder = tmp.path().join("work");
        std::fs::create_dir_all(&company).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        let claude = tmp.path().join(".claude.json");
        std::fs::write(&claude, "{\"projects\": {}}").unwrap();
        std::fs::write(company.join(LEDGER), "not json").unwrap();
        assert!(trust_claude_for(&company, &["fern".to_string()], CHANNELS, &claude, &folder).is_err());
        assert_eq!(std::fs::read_to_string(&claude).unwrap(), "{\"projects\": {}}");
    }

    #[cfg(unix)]
    #[test]
    fn a_ledger_that_cant_be_written_takes_the_trust_back() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path().join("co");
        let folder = tmp.path().join("work");
        std::fs::create_dir_all(&company).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        let claude = tmp.path().join(".claude.json");
        std::fs::write(&claude, "{\"projects\": {}}").unwrap();
        std::fs::set_permissions(&company, std::fs::Permissions::from_mode(0o555)).unwrap();
        let done = trust_claude_for(&company, &["fern".to_string()], CHANNELS, &claude, &folder);
        std::fs::set_permissions(&company, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(done.is_err());
        assert!(!claude_trusted(&claude, &folder), "rolled back");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_project_take_back_is_kept_listed_and_tried_again() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path().join("co");
        let folder = tmp.path().join("work");
        let home = tmp.path().join("home");
        for dir in [&company, &folder, &home] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let claude = home.join(".claude.json");
        std::fs::write(&claude, "{\"projects\": {}}").unwrap();
        trust_claude_for(&company, &["fern".to_string()], "project:shop", &claude, &folder).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o555)).unwrap();
        let failed = drop_from_projects(&company, "fern", &claude);
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(failed.is_err());
        assert!(written(&company)[0].pending_revoke, "marked");
        assert_eq!(left_trusted(&company, &claude), [key_of(&folder)], "listed in Settings › Access");
        // The next revoke's sweep tries again.
        revoke_bot(&company, "nobody", &claude).unwrap();
        assert!(!claude_trusted(&claude, &folder));
        assert!(!written(&company)[0].pending_revoke);
        assert!(left_trusted(&company, &claude).is_empty());
    }

    #[test]
    fn untrusting_is_false_only_when_there_is_nothing_to_take_back() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("work");
        std::fs::create_dir_all(&folder).unwrap();
        let claude = tmp.path().join(".claude.json");
        assert_eq!(untrust_claude(&claude, &folder), Ok(false), "no file");
        std::fs::write(&claude, "{\"projects\": {}}").unwrap();
        assert_eq!(untrust_claude(&claude, &folder), Ok(false), "not trusted");
        std::fs::write(&claude, "{\"projects\": ").unwrap();
        assert!(untrust_claude(&claude, &folder).is_err(), "not JSON");
        assert!(untrust_claude(Path::new(""), &folder).is_err(), "no path");
    }

    /// Two companies share one repository outside both: an entry the other company wrote isn't
    /// one of yours.
    #[test]
    fn an_entry_another_company_wrote_isnt_yours() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("globes/me/companies/one");
        let second = tmp.path().join("globes/work/companies/two");
        let repo = tmp.path().join("repo");
        for dir in [&first, &second, &repo] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let claude = tmp.path().join(".claude.json");
        std::fs::write(&claude, "{\"projects\": {}}").unwrap();
        trust_claude_for(&second, &["nadia".to_string()], "project:shop", &claude, &repo).unwrap();
        assert!(claude_trusted(&claude, &repo));
        assert!(loomfox_wrote(&first, &repo), "written by the other company");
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
        for id in ["mira", "nadia"] {
            let fox = company.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n")).unwrap();
        }
        // Mira has her own grant, given in the app.
        crate::fox::set_trust_folders(&company, "mira", true).unwrap();
        std::fs::write(channel.join("channel.toml"), "name = \"c\"\nmembers = []\n").unwrap();
        std::fs::write(&file, "{}\n").unwrap();
        grant_everyone(&company, &file).unwrap();
        let revoked = revoke_everyone(&company, &file).unwrap();
        assert_eq!(revoked.bots, ["nadia"]);
        assert!(revoked.folders.is_empty(), "{revoked:?}");
        assert!(claude_trusted(&file, &channel));
        assert_eq!(written(&company)[0].bots, ["mira"]);
    }

    /// Two bots, two channel folders and a Claude file with a folder you trusted yourself.
    fn setup(tmp: &tempfile::TempDir) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let company = tmp.path().join("co");
        std::fs::create_dir_all(&company).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        for id in ["mira", "nadia"] {
            let fox = company.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n")).unwrap();
        }
        let (one, two) = (company.join("channels/one"), company.join("channels/two"));
        for dir in [&one, &two] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("channel.toml"), "name = \"c\"\nmembers = []\n").unwrap();
        }
        let file = tmp.path().join(".claude.json");
        std::fs::write(&file, "{\"numStartups\": 1}\n").unwrap();
        (company, file, one, two)
    }

    #[test]
    fn a_folder_grant_is_one_bot_in_one_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let (company, file, one, two) = setup(&tmp);
        grant_folder(&company, "mira", &one, &file, true).unwrap();
        let view = crate::Company::open(&company).unwrap();
        assert!(granted(&view, "mira", &one));
        assert!(!granted(&view, "mira", &two), "not another folder");
        assert!(!granted(&view, "nadia", &one), "not another bot");
        assert!(view.foxes().iter().all(|fox| !fox.trust_folders) && !everyone_trusted(&company));
        assert!(claude_trusted(&file, &one) && !claude_trusted(&file, &two));
        let listed = folder_grants(&company);
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].bot.as_str(), listed[0].folder.as_str()), ("mira", key_of(&one).as_str()));
        // Twice is once.
        grant_folder(&company, "mira", &one, &file, true).unwrap();
        assert_eq!(folder_grants(&company).len(), 1);
        // A new channel doesn't follow it: it is that folder alone.
        let made = crate::channel::create(&company, &crate::channel::NewChannel { name: "three".into(), ..Default::default() }).unwrap();
        channel_created(&view, &made, &file).unwrap();
        assert!(!claude_trusted(&file, &made.dir));
    }

    #[test]
    fn revoking_a_folder_takes_back_that_grant_and_the_entry_loomfox_wrote_and_no_more() {
        let tmp = tempfile::tempdir().unwrap();
        let (company, file, one, two) = setup(&tmp);
        // You trusted #two in Claude Code yourself before Loomfox did anything.
        trust_claude(&file, &two).unwrap();
        grant_folder(&company, "mira", &one, &file, true).unwrap();
        grant_folder(&company, "nadia", &one, &file, true).unwrap();
        grant_folder(&company, "mira", &two, &file, true).unwrap();
        // Mira's grant of #one goes; Nadia still stands on the entry, so it stays.
        let taken = revoke_folder(&company, "mira", &key_of(&one), &file).unwrap();
        assert_eq!((taken.bots.as_slice(), taken.folders.len()), (["mira".to_string()].as_slice(), 0));
        let view = crate::Company::open(&company).unwrap();
        assert!(!granted(&view, "mira", &one) && granted(&view, "nadia", &one) && granted(&view, "mira", &two));
        assert!(claude_trusted(&file, &one));
        // Nadia's goes too: nothing stands behind the entry Loomfox wrote, so it is taken back.
        let taken = revoke_folder(&company, "nadia", &key_of(&one), &file).unwrap();
        assert_eq!(taken.folders.iter().map(|(folder, _)| folder.as_str()).collect::<Vec<_>>(), [key_of(&one).as_str()]);
        assert!(!claude_trusted(&file, &one));
        // #two was yours: its entry stays, and so does Mira's grant of it.
        revoke_folder(&company, "mira", &key_of(&two), &file).unwrap();
        assert!(claude_trusted(&file, &two), "an entry you made is never touched");
        assert!(folder_grants(&company).is_empty());
        // Nothing left to take back.
        assert_eq!(revoke_folder(&company, "mira", &key_of(&one), &file).unwrap(), Revoked::default());
    }

    #[test]
    fn a_bots_own_all_folders_setting_is_kept_as_it_was_and_revoked_apart_from_its_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let (company, file, one, two) = setup(&tmp);
        // As before any folder grant existed: `trust_folders` in the bot's own file, and an entry
        // Loomfox wrote for it.
        grant(&company, "nadia", &file).unwrap();
        let view = crate::Company::open(&company).unwrap();
        assert!(granted(&view, "nadia", &one) && granted(&view, "nadia", &two), "it still covers every channel folder");
        assert!(folder_grants(&company).is_empty());
        // And a folder grant on top of it for Mira.
        grant_folder(&company, "mira", &one, &file, true).unwrap();
        let taken = revoke_bot(&company, "nadia", &file).unwrap();
        assert_eq!(taken.bots, ["nadia"]);
        let view = crate::Company::open(&company).unwrap();
        assert!(!granted(&view, "nadia", &one) && !granted(&view, "nadia", &two));
        assert!(granted(&view, "mira", &one), "her folder grant stays");
        // #two's entry (written for Nadia) goes; #one's stays for Mira.
        assert!(claude_trusted(&file, &one) && !claude_trusted(&file, &two));
        // Taking back a bot that has no all-folders setting changes nothing.
        assert_eq!(revoke_bot(&company, "nadia", &file).unwrap(), Revoked::default());
    }

    /// The grant at hire covers the bot's own DM folder: written with the channel folders, kept
    /// by a sweep while the grant stands (and never for another bot's DM), taken back with it.
    #[test]
    fn the_hire_grant_covers_the_bots_own_dm_folder_and_no_other() {
        let tmp = tempfile::tempdir().unwrap();
        let (company, file, _one, _two) = setup(&tmp);
        let nadia_dm = crate::workflow_chat::dir(&company, "nadia");
        let mira_dm = crate::workflow_chat::dir(&company, "mira");
        std::fs::create_dir_all(&nadia_dm).unwrap();
        std::fs::create_dir_all(&mira_dm).unwrap();
        grant(&company, "nadia", &file).unwrap();
        assert!(claude_trusted(&file, &nadia_dm), "written at the grant");
        assert!(!claude_trusted(&file, &mira_dm), "another bot's DM isn't");
        // Another bot's revoke sweeps: Nadia's DM entry still stands on her grant.
        grant_folder(&company, "mira", &mira_dm, &file, true).unwrap();
        revoke_folder(&company, "mira", &key_of(&mira_dm), &file).unwrap();
        assert!(claude_trusted(&file, &nadia_dm) && !claude_trusted(&file, &mira_dm));
        assert!(written(&company).iter().any(|entry| entry.folder == key_of(&nadia_dm) && entry.bots == ["nadia"]));
        // Her grant goes: so does her DM folder's entry.
        revoke_bot(&company, "nadia", &file).unwrap();
        assert!(!claude_trusted(&file, &nadia_dm));
    }

    #[test]
    fn every_bot_is_kept_in_company_toml_and_taking_it_back_undoes_only_what_it_gave() {
        let (tmp, file, _) = scratch();
        let company = tmp.path().join("co");
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        for id in ["mira", "nadia"] {
            let fox = company.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            std::fs::write(fox.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n")).unwrap();
        }
        // Mira has her own grant, given in the app.
        crate::fox::set_trust_folders(&company, "mira", true).unwrap();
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

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn with_trust_sets_accepted_and_preserves_existing_keys(
                other_key in "[a-zA-Z0-9_]{1,12}",
                other_val in -1000i64..1000,
                folder in "/[a-z0-9/_-]{1,24}",
                existing_accepted in proptest::option::of(any::<bool>()),
            ) {
                prop_assume!(other_key != "projects");
                let input = match existing_accepted {
                    None => serde_json::json!({ other_key.clone(): other_val }).to_string(),
                    Some(flag) => serde_json::json!({
                        other_key.clone(): other_val,
                        "projects": {
                            folder.clone(): { "hasTrustDialogAccepted": flag, "keep": 42 }
                        }
                    }).to_string(),
                };
                let out = with_trust(&input, &folder).expect("valid object must succeed");
                let parsed: serde_json::Value = serde_json::from_str(&out).expect("output must be valid JSON");
                prop_assert_eq!(parsed[&other_key].as_i64(), Some(other_val));
                prop_assert_eq!(parsed["projects"][&folder]["hasTrustDialogAccepted"].as_bool(), Some(true));
                if existing_accepted.is_some() {
                    prop_assert_eq!(parsed["projects"][&folder]["keep"].as_i64(), Some(42));
                }
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(10)]
    fn skip_ws_and_string_end_stay_in_bounds() {
        let len: usize = kani::any();
        kani::assume(len <= 8);
        let bytes: [u8; 8] = kani::any();
        let slice = &bytes[..len];
        let at: usize = kani::any();
        kani::assume(at <= len);
        let ws = skip_ws(slice, at);
        assert!(ws >= at && ws <= len);
        if ws < len {
            assert!(!slice[ws].is_ascii_whitespace());
        }
        if let Some(end) = string_end(slice, at) {
            assert!(at < len);
            assert_eq!(slice[at], b'"');
            assert!(end > at && end <= len);
            assert_eq!(slice[end - 1], b'"');
        }
    }
}
