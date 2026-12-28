//! Creating a fox: `companies/{company}/foxes/{id}/` with `fox.toml`, `skills/` and
//! `memories/MEMORY.md`.
//!
//! A fox has two names. Its **id** is its folder name: set once when it is made, from its
//! display name ([`slug`], [`unique_id`]), and never changed, because its worktree folders,
//! git branches, session records, hooks and `reports_to` all point at it. Its **name** in
//! `fox.toml` is only what people see: free text, changed in place by [`set_name`]. A
//! `fox.toml` without a name shows the id.
//!
//! `fox.toml` has the same fields, in the same order, as the ones Loomfox already writes:
//!
//! ```toml
//! name = "ren"
//! role = "engineer"
//! reports_to = "GOD"
//! model = ""
//! agent = "claude"            # the agent its tasks start with (when chosen)
//! # Connectors this fox may use, from the company or the globe.
//! connectors = []
//!
//! [portrait]
//! file = ""
//! ```
//!
//! and, when set, the fields Companies mode uses:
//!
//! ```toml
//! status = "pending"          # a hire waiting for your approval: can't take tasks or start
//! paused_reason = "budget"    # paused at its monthly budget's hard stop
//! kept_paused = true          # you chose Keep paused on its pause banner (cleared on resume)
//!
//! [budget]
//! monthly_usd = 60            # API-equivalent dollars a month
//! soft_alert_pct = 80         # Needs you tells you once a month at this share (default 80)
//! hard_stop = true            # at the limit: true pauses its sessions (default), false keeps
//!                             # going, "ask" pauses them and asks you to allow more spend
//! extra_month = "2026-12"     # Allow once: extra_usd more is allowed in this month only
//! extra_usd = 30
//!
//! [permissions]
//! may_propose_foxes = true            # may ask you to hire (always your approval; default true)
//! may_publish_without_asking = false  # else `loomfox approval request` first (default false)
//! ```

use crate::platform::RealPath;
use std::path::{Path, PathBuf};

use crate::SkillEntry;

/// Who a fox reports to when it reports to the user.
pub const GOD: &str = "GOD";

/// What the New fox dialog collects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewFox {
    /// The folder name. Empty: derived from `name` ([`slug`], then [`unique_id`]).
    pub id: String,
    /// The display name.
    pub name: String,
    pub role: String,
    /// [`GOD`] or another fox's id.
    pub reports_to: String,
    pub model: String,
    /// The agent its tasks start with (an agent id), or empty.
    pub agent: String,
    /// Copied into the fox's `skills/`.
    pub skills: Vec<SkillEntry>,
    /// The first memory, written under `# Memory` in `memories/MEMORY.md`. May be empty.
    pub memory: String,
    /// Saved as `portrait.{ext}` and named in `fox.toml`.
    pub portrait: Option<Portrait>,
    /// A hire waiting for your approval (`status = "pending"`).
    pub pending: bool,
    pub connectors: Vec<String>,
    /// `[budget] monthly_usd`, whole dollars.
    pub budget_usd: Option<u32>,
    /// Written to `AGENTS.md` (see [`crate::worker`]). May be empty.
    pub instructions: String,
    /// Who it is (temperament, voice, values), written to `SOUL.md`. Empty: no file.
    pub soul: String,
    /// `use_user_setup = true`: its Claude Code sessions load your own Claude Code setup.
    /// False (the default): clean sessions, and no line is written.
    pub use_user_setup: bool,
    /// `trust_folders = true`: you let its agent work in the company's channel folders
    /// ([`crate::folder_trust`]). False (the default): no line is written.
    pub trust_folders: bool,
    /// Linked (not copied) into the fox's `skills/`: skills from the library, so updates there
    /// show here.
    pub linked_skills: Vec<PathBuf>,
    /// Connectors (of `connectors`) it may only read.
    pub read_only: Vec<String>,
    /// `max_tasks`; `None` leaves the default of one.
    pub max_tasks: Option<u32>,
    /// `[budget] per_task_usd`, whole dollars.
    pub per_task_usd: Option<u32>,
    /// `[approvals] ask_before`: keys of [`crate::worker::ASK_BEFORE`].
    pub ask_before: Vec<String>,
}

/// Largest portrait file accepted.
pub const MAX_PORTRAIT_BYTES: usize = 5 * 1024 * 1024;

/// A portrait image: its bytes and file extension (`png`, `jpg` or `webp`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Portrait {
    pub ext: String,
    pub bytes: Vec<u8>,
}

impl Portrait {
    /// Checks `bytes` are a PNG, JPEG or WebP image of at most [`MAX_PORTRAIT_BYTES`], going by
    /// their first bytes rather than a file name.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() > MAX_PORTRAIT_BYTES {
            return Err("That image is over 5 MB.".into());
        }
        let ext = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "png"
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            "jpg"
        } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            "webp"
        } else {
            return Err("Pick a PNG, JPEG or WebP image.".into());
        };
        Ok(Self { ext: ext.into(), bytes })
    }

    /// Reads and checks an image file (size first, so a huge file isn't read).
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let size = std::fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?.len();
        if size > MAX_PORTRAIT_BYTES as u64 {
            return Err("That image is over 5 MB.".into());
        }
        Self::from_bytes(std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?)
    }
}

/// `companies/{company}/foxes/{fox}/`, checked: the fox folder must be a real folder (not a
/// symlink) whose canonical path is directly inside the company's canonical `foxes/`. Fox folders
/// can come from shared or cloned company folders, so they are not trusted to point where they
/// say.
pub fn fox_dir(company: &Path, fox: &str) -> Result<PathBuf, String> {
    let refuse = || format!("The folder for {fox} isn't a plain folder inside the company's foxes folder.");
    if fox.is_empty() || fox.contains(['/', '\\']) || fox == "." || fox == ".." {
        return Err(refuse());
    }
    let foxes = company.join("foxes");
    let dir = foxes.join(fox);
    let meta = std::fs::symlink_metadata(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    if !meta.file_type().is_dir() {
        return Err(refuse());
    }
    let foxes = foxes.real_path().map_err(|error| format!("{}: {error}", foxes.display()))?;
    let canonical = dir.real_path().map_err(|error| format!("{}: {error}", dir.display()))?;
    if canonical.parent() != Some(foxes.as_path()) {
        return Err(refuse());
    }
    Ok(canonical)
}

/// Saves `portrait` as `portrait.{ext}` in the folder of `fox` (see [`fox_dir`]), removes any
/// other `portrait.*` that is a regular file, and sets `[portrait] file` in its `fox.toml` (the
/// rest of the file is kept). Files are written to a temporary file and renamed into place, so a
/// symlink planted at `portrait.png` or `fox.toml` is replaced, never written through. Returns
/// the image's path.
pub fn set_portrait(company: &Path, fox: &str, portrait: &Portrait) -> Result<PathBuf, String> {
    write_portrait(&fox_dir(company, fox)?, portrait)
}

fn write_portrait(dir: &Path, portrait: &Portrait) -> Result<PathBuf, String> {
    let name = format!("portrait.{}", portrait.ext);
    let target = dir.join(&name);
    let io = |path: &Path, error: std::io::Error| format!("{}: {error}", path.display());
    crate::write_atomic(&target, &portrait.bytes).map_err(|error| io(&target, error))?;
    for ext in ["png", "jpg", "webp"] {
        let other = dir.join(format!("portrait.{ext}"));
        if ext != portrait.ext && crate::is_regular_file(&other) {
            let _ = std::fs::remove_file(other);
        }
    }
    let toml_path = dir.join("fox.toml");
    let text = crate::read_regular(&toml_path).unwrap_or_default();
    crate::write_atomic(&toml_path, with_portrait(&text, &name).as_bytes()).map_err(|error| io(&toml_path, error))?;
    Ok(target)
}

/// `fox.toml` text with `[portrait] file = "{file}"`: the `file` line in an existing
/// `[portrait]` table is replaced (or added), else the table is appended.
fn with_portrait(text: &str, file: &str) -> String {
    let line = format!("file = {}", toml::Value::String(file.to_string()));
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let Some(header) = lines.iter().position(|l| l.trim() == "[portrait]") else {
        let mut out = text.trim_end().to_string();
        out.push_str(&format!("\n\n[portrait]\n{line}\n"));
        return out;
    };
    let end = lines[header + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map_or(lines.len(), |i| header + 1 + i);
    match lines[header + 1..end].iter().position(|l| {
        let key = l.split('=').next().unwrap_or("").trim();
        key == "file"
    }) {
        Some(i) => lines[header + 1 + i] = line,
        None => lines.insert(header + 1, line),
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Sets `role` in the `fox.toml` of `fox` (see [`fox_dir`]); the rest of the file is kept.
pub fn set_role(company: &Path, fox: &str, role: &str) -> Result<(), String> {
    set_top_level(&fox_dir(company, fox)?.join("fox.toml"), "role", role)
}

/// Writes the top-level `key = "value"` into a TOML file through a temporary file (see
/// [`with_top_level`]).
pub(crate) fn set_top_level(path: &Path, key: &str, value: &str) -> Result<(), String> {
    set_top_level_value(path, key, toml::Value::String(value.to_string()))
}

/// [`set_top_level`] for any TOML value (`hidden = true`).
pub(crate) fn set_top_level_value(path: &Path, key: &str, value: toml::Value) -> Result<(), String> {
    let text = crate::read_regular(path).unwrap_or_default();
    crate::write_atomic(path, with_top_level_value(&text, key, value).as_bytes())
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// `text` with the top-level `key = "value"`: the line setting `key` before the first table is
/// replaced, else one is added at the top. Comments and the other lines are kept.
#[cfg(test)]
fn with_top_level(text: &str, key: &str, value: &str) -> String {
    with_top_level_value(text, key, toml::Value::String(value.to_string()))
}

fn with_top_level_value(text: &str, key: &str, value: toml::Value) -> String {
    let line = format!("{key} = {value}");
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let end = lines.iter().position(|l| l.trim_start().starts_with('[')).unwrap_or(lines.len());
    match lines[..end].iter().position(|l| l.contains('=') && l.split('=').next().unwrap_or("").trim() == key) {
        Some(i) => lines[i] = line,
        None => lines.insert(0, line),
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Checks a fox id: lowercase letters, digits, `-` and `_`, starting with a letter or a digit
/// (it is a folder name and a git branch), and not taken in the company.
pub fn validate_name(name: &str, existing: &[String]) -> Result<(), String> {
    let Some(first) = name.chars().next() else {
        return Err("Enter a name.".into());
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Err("Start the name with a lowercase letter or a digit.".into());
    }
    if !name.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_') {
        return Err("Use lowercase letters, digits, - and _ only.".into());
    }
    if existing.iter().any(|fox| fox == name) {
        return Err(format!("There is already a bot called {name}."));
    }
    Ok(())
}

/// Longest display name, in characters.
pub const MAX_NAME: usize = 40;

/// Checks a display name and returns it trimmed: 1 to [`MAX_NAME`] characters, any letters
/// (spaces, capitals and other scripts too), no control characters, and not another fox's
/// name ignoring case (`others`: the other foxes' display names), so people can tell foxes
/// apart. Nothing depends on it being unique.
pub fn validate_display_name(name: &str, others: &[String]) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("Keep the name to {MAX_NAME} characters."));
    }
    if name.chars().any(char::is_control) {
        return Err("The name can't have line breaks or control characters.".into());
    }
    if is_reserved_name(name) {
        return Err(format!("{name} is a name Loomfox keeps for itself. Pick another."));
    }
    let key = name_key(name);
    if others.iter().any(|other| name_key(other) == key) {
        return Err(format!("There is already a bot called {name}."));
    }
    Ok(name.to_string())
}

/// A name as people read it, for telling names apart: compatibility forms folded (NFKC),
/// characters that print as nothing dropped, every blank one space, lower case, and letters
/// that look alike made one (the Unicode confusables skeleton). "Ｌoomfox", "Loοmfox" with a
/// Greek omicron and "Loom\u{200B}fox" all read as "loomfox".
pub fn name_key(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let plain: String = name.nfkc().filter_map(|c| if c.is_whitespace() { Some(' ') } else if c.is_control() || loomfox_link::visible::invisible(c) { None } else { Some(c) }).collect();
    // Folded before and after lower case: "I" looks like "l", and "і" (Cyrillic) like "i".
    let once = unicode_security::skeleton(&plain).collect::<String>().to_lowercase();
    let folded = unicode_security::skeleton(&once).collect::<String>().to_lowercase();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether `name` (a bot's name or id) reads as one Loomfox shows for someone else: you, Loomfox,
/// an unverified post, a run with no bot or an unregistered session; or one with bidi controls.
pub fn is_reserved_name(name: &str) -> bool {
    // Bidi controls can make one name read as another ("\u{202E}xofmooL" reads "Loomfox").
    if name.chars().any(|c| matches!(c as u32, 0x61C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069)) {
        return true;
    }
    static RESERVED: std::sync::OnceLock<(Vec<String>, [String; 3])> = std::sync::OnceLock::new();
    let (words, [run, dispatch, no_bot]) = RESERVED.get_or_init(|| {
        let words = ["you", "god", "loomfox", crate::channel::UNVERIFIED_NAME, UNKNOWN_NAME, "an unregistered agent session", "agent (unregistered)", "loomfox:note", "loomfox:unverified", "agent:unregistered"];
        (words.iter().map(|word| name_key(word)).collect(), [name_key("run #"), name_key("dispatch:"), name_key("(no bot)")])
    });
    let key = name_key(name);
    key.is_empty() || words.contains(&key) || key.starts_with(run.as_str()) || key.starts_with(dispatch.as_str()) || key.contains(no_bot.as_str())
}

/// What an id no hired bot has is shown as: never the id itself, which could read as a real
/// bot's name.
pub const UNKNOWN_NAME: &str = "Unknown bot";

/// The name the bot `id` is shown under among `bots` (each its id and its name as its own
/// folder says, empty for none): its name, or its id when it has none. A name that reads as a
/// reserved one ([`is_reserved_name`]) or as another of `bots`' names ([`name_key`]: a bot that
/// renamed itself after another) shows as [`crate::channel::UNVERIFIED_NAME`]; an id none of
/// `bots` has, as [`UNKNOWN_NAME`]. Handles that aren't bots (you, a run with no bot, an
/// unregistered session) are said as such ([`crate::approval::requester_words`]).
pub fn shown_among<'a>(bots: impl IntoIterator<Item = (&'a str, &'a str)> + Clone, id: &str) -> String {
    if let Some(words) = crate::approval::requester_words(id) {
        return words;
    }
    let Some(name) = bots.clone().into_iter().find(|(bot, _)| *bot == id).map(|(_, name)| name.trim()) else {
        return UNKNOWN_NAME.to_string();
    };
    let name = if name.is_empty() { id } else { name };
    if is_reserved_name(name) || is_reserved_name(id) {
        return crate::channel::UNVERIFIED_NAME.to_string();
    }
    let key = name_key(name);
    let shared = bots.into_iter().any(|(bot, other)| bot != id && name_key(if other.trim().is_empty() { bot } else { other }) == key);
    if shared { crate::channel::UNVERIFIED_NAME.to_string() } else { name.to_string() }
}

/// [`shown_among`] the bots of the company at `company`, each named by its own `fox.toml`.
pub fn shown_name(company: &Path, id: &str) -> String {
    let bots = bot_names(company);
    shown_among(bots.iter().map(|(id, name)| (id.as_str(), name.as_str())), id)
}

/// Every bot folder of `company` with the name its `fox.toml` gives (empty for none).
pub fn bot_names(company: &Path) -> Vec<(String, String)> {
    crate::subdirs(&company.join("foxes"))
        .into_iter()
        .map(|(id, dir)| {
            let name = crate::read_toml_str(&dir.join("fox.toml"), "name").unwrap_or_default();
            (id, name)
        })
        .collect()
}

/// The id a display name suggests: lowercase ASCII letters and digits, with `-` for anything
/// else (runs collapsed, none at the ends); `_` and `-` are kept. `worker` when nothing is left
/// (an empty or non-Latin name).
pub fn slug(name: &str) -> String {
    slug_or(name, "worker")
}

/// [`slug`] with another word for when nothing is left.
pub fn slug_or(name: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        let ch = ch.to_ascii_lowercase();
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches(|ch| ch == '-' || ch == '_');
    if out.is_empty() { fallback.to_string() } else { out.to_string() }
}

/// `base`, or `base-2`, `base-3`, … whichever is not in `existing`.
pub fn unique_id(base: &str, existing: &[String]) -> String {
    if !existing.iter().any(|id| id == base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base}-{n}")).find(|id| !existing.contains(id)).unwrap_or_default()
}

/// Sets the display name in the `fox.toml` of fox `id`; nothing else changes (not its folder,
/// branches or sessions, which use the id), so it is safe while its sessions run.
pub fn set_name(company: &Path, id: &str, name: &str) -> Result<(), String> {
    set_top_level(&fox_dir(company, id)?.join("fox.toml"), "name", name)
}

/// The `fox.toml` text for `fox`.
pub fn fox_toml(fox: &NewFox) -> String {
    let quote = |value: &str| toml::Value::String(value.to_string()).to_string();
    let reports_to = if fox.reports_to.is_empty() { GOD } else { fox.reports_to.as_str() };
    let connectors: Vec<String> = fox.connectors.iter().map(|c| quote(c)).collect();
    let mut out = format!(
        "name = {}\nrole = {}\nreports_to = {}\nmodel = {}\n{}{}\
         # Connectors it may use, from the company or the globe.\nconnectors = [{}]\n\n[portrait]\nfile = \"\"\n",
        quote(&fox.name),
        quote(&fox.role),
        quote(reports_to),
        quote(&fox.model),
        if fox.agent.is_empty() { String::new() } else { format!("agent = {}\n", quote(&fox.agent)) },
        if fox.pending { "status = \"pending\"\n" } else { "" },
        connectors.join(", "),
    );
    if let Some(n) = fox.max_tasks.filter(|n| *n > 1) {
        // Top-level keys go before the first table.
        let at = out.find("\n[portrait]").unwrap_or(out.len());
        out.insert_str(at, &format!("max_tasks = {n}\n"));
    }
    if fox.use_user_setup {
        let at = out.find("\n[portrait]").unwrap_or(out.len());
        out.insert_str(at, "use_user_setup = true\n");
    }
    if fox.trust_folders {
        let at = out.find("\n[portrait]").unwrap_or(out.len());
        out.insert_str(at, "trust_folders = true\n");
    }
    let budget: Vec<String> = [("monthly_usd", fox.budget_usd), ("per_task_usd", fox.per_task_usd)]
        .into_iter()
        .filter_map(|(key, usd)| usd.map(|usd| format!("{key} = {usd}\n")))
        .collect();
    if !budget.is_empty() {
        out.push_str(&format!("\n[budget]\n{}", budget.concat()));
    }
    if !fox.ask_before.is_empty() {
        let keys: Vec<String> = fox.ask_before.iter().map(|key| quote(key)).collect();
        out.push_str(&format!("\n[approvals]\nask_before = [{}]\n", keys.join(", ")));
    }
    let read_only: Vec<&String> = fox.read_only.iter().filter(|id| fox.connectors.contains(id)).collect();
    if !read_only.is_empty() {
        out.push_str("\n[connector_access]\n");
        for id in read_only {
            out.push_str(&format!("{} = \"read\"\n", toml_key(id)));
        }
    }
    out
}

/// `id` as a TOML key: bare when it can be, else quoted.
fn toml_key(id: &str) -> String {
    if !id.is_empty() && id.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
        id.to_string()
    } else {
        toml::Value::String(id.to_string()).to_string()
    }
}

/// Marks fox `id` as a hire waiting for approval, or clears that.
pub fn set_pending(company: &Path, id: &str, pending: bool) -> Result<(), String> {
    let path = fox_dir(company, id)?.join("fox.toml");
    if pending { set_top_level(&path, "status", "pending") } else { remove_top_level(&path, "status") }
}

/// Whether fox `id` still waits for approval. Fails when it has no folder.
pub fn is_pending(company: &Path, id: &str) -> Result<bool, String> {
    Ok(crate::read_toml_str(&fox_dir(company, id)?.join("fox.toml"), "status").as_deref() == Some("pending"))
}

/// What says whether a bot of a company waits as a hire ([`Self::waits`]), read once for all of
/// its bots.
pub(crate) struct Hires {
    company: PathBuf,
    hiring: std::collections::HashSet<String>,
    hired: Option<std::collections::HashMap<String, String>>,
}

impl Hires {
    pub(crate) fn of(company: &Path) -> Self {
        Self { company: company.to_path_buf(), hiring: crate::kept::hiring(company), hired: crate::kept::hired(company) }
    }

    /// Whether bot `id` waits for your decision on its hire: its `fox.toml` says so, Loomfox
    /// filed its hire ([`crate::kept::mark_hiring`]), or (once records of hired bots began) its
    /// folder as it is on disk has no record of a hire ([`crate::kept::note_hired`]). A bot's
    /// own word never makes it hired.
    pub(crate) fn waits(&self, id: &str) -> bool {
        let dir = self.company.join("foxes").join(id);
        crate::read_toml_str(&dir.join("fox.toml"), "status").as_deref() == Some("pending")
            || self.hiring.contains(id)
            || self.hired.as_ref().is_some_and(|hired| {
                // Only a plain folder in `foxes/`, kept as hired under this very id.
                let key = fox_dir(&self.company, id).ok().and_then(|dir| crate::kept::hire_key(&dir));
                !key.is_some_and(|key| hired.get(&key).map(String::as_str) == Some(id))
            })
    }
}

/// [`Hires::waits`] for one bot.
pub fn waits_as_hire(company: &Path, id: &str) -> bool {
    Hires::of(company).waits(id)
}

/// Moves the folder of a fox still waiting for approval to `trash` (a declined hire). Refuses a
/// fox that is not pending, so a decline can't remove a working fox.
pub fn trash_pending(company: &Path, id: &str, trash: &Path) -> Result<(), String> {
    let dir = fox_dir(company, id)?;
    if crate::read_toml_str(&dir.join("fox.toml"), "status").as_deref() != Some("pending") {
        return Err(format!("{id} is not waiting for approval; it was left alone."));
    }
    std::fs::create_dir_all(trash).map_err(|error| format!("{}: {error}", trash.display()))?;
    let taken: Vec<String> = crate::list_dir(trash).into_iter().map(|entry| entry.name).collect();
    let target = trash.join(unique_id(&format!("fox-{id}"), &taken));
    std::fs::rename(&dir, &target).map_err(|error| format!("Could not move {} to the Trash: {error}", dir.display()))
}

/// Sets who fox `id` reports to: [`GOD`] (you) or another fox's id. Refuses a line that would
/// come back round to `id`.
pub fn set_reports_to(company: &Path, id: &str, to: &str) -> Result<(), String> {
    if to != GOD {
        fox_dir(company, to).map_err(|_| format!("There is no bot {to} to report to."))?;
        if to == id {
            return Err("A bot can't report to itself.".into());
        }
        // Up from `to`: reaching `id` means `to` already reports to it.
        let mut at = to.to_string();
        let mut seen = std::collections::HashSet::new();
        while seen.insert(at.clone()) {
            if at == id {
                return Err(format!("{to} reports to {id}, so {id} can't report to {to}."));
            }
            match reports_to_of(company, &at) {
                Some(next) if next != GOD && !next.is_empty() => at = next,
                _ => break,
            }
        }
    }
    let before = reports_to_of(company, id).filter(|before| !before.is_empty()).unwrap_or_else(|| GOD.to_string());
    set_top_level(&fox_dir(company, id)?.join("fox.toml"), "reports_to", to)?;
    if before != to {
        let event = crate::activity::Event::new(crate::activity::verb::REPORTS_TO).fox(Some(id)).detail(format!("{before}>{to}"));
        crate::activity::append(company, &event);
    }
    Ok(())
}

/// `reports_to` in fox `id`'s `fox.toml`, trimmed.
fn reports_to_of(company: &Path, id: &str) -> Option<String> {
    let table: toml::Table = crate::read_regular(&fox_dir(company, id).ok()?.join("fox.toml"))?.parse().ok()?;
    table.get("reports_to")?.as_str().map(|to| to.trim().to_string())
}

/// Sets or clears `paused_reason` (`"budget"`).
pub fn set_paused_reason(company: &Path, id: &str, reason: Option<&str>) -> Result<(), String> {
    let path = fox_dir(company, id)?.join("fox.toml");
    match reason {
        Some(reason) => set_top_level(&path, "paused_reason", reason),
        None => remove_top_level(&path, "paused_reason"),
    }
}

/// Sets or clears `kept_paused`: you chose Keep paused on its pause banner. A file without the
/// key (or from before it) reads as not kept.
pub fn set_kept_paused(company: &Path, id: &str, kept: bool) -> Result<(), String> {
    let path = fox_dir(company, id)?.join("fox.toml");
    if kept { set_top_level_value(&path, "kept_paused", toml::Value::Boolean(true)) } else { remove_top_level(&path, "kept_paused") }
}

/// Sets or clears `trust_folders`: you let its agent work in the company's channel folders.
/// Kept by Loomfox too ([`crate::folder_trust`]'s record): the line in `fox.toml` alone grants nothing.
pub fn set_trust_folders(company: &Path, id: &str, on: bool) -> Result<(), String> {
    let path = fox_dir(company, id)?.join("fox.toml");
    if !on {
        crate::folder_trust::keep_bot(company, id, false);
        return remove_top_level(&path, "trust_folders");
    }
    set_top_level_value(&path, "trust_folders", toml::Value::Boolean(true))?;
    crate::folder_trust::keep_bot(company, id, true);
    Ok(())
}

/// Adds `project` to `trust_projects`: you let its agent work in that project's folders.
pub fn trust_project(company: &Path, id: &str, project: &str) -> Result<(), String> {
    let path = fox_dir(company, id)?.join("fox.toml");
    let text = crate::read_regular(&path).ok_or_else(|| format!("{} can't be read.", path.display()))?;
    let table: toml::Table = text.parse().map_err(|error| format!("{}: {error}", path.display()))?;
    let mut projects: Vec<toml::Value> = table.get("trust_projects").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    if !projects.iter().any(|value| value.as_str() == Some(project)) {
        projects.push(toml::Value::String(project.to_string()));
        set_top_level_value(&path, "trust_projects", toml::Value::Array(projects))?;
    }
    // Kept by Loomfox too: the list in `fox.toml` alone grants nothing.
    crate::folder_trust::keep_project(company, id, project);
    Ok(())
}

/// Clears `trust_projects`: its agent asks again before working in any project's folders.
pub fn clear_trust_projects(company: &Path, id: &str) -> Result<(), String> {
    crate::folder_trust::forget_projects(company, id);
    remove_top_level(&fox_dir(company, id)?.join("fox.toml"), "trust_projects")
}

/// Sets `[budget] monthly_usd`.
pub fn set_monthly_budget(company: &Path, id: &str, usd: f64) -> Result<(), String> {
    if !(usd.is_finite() && usd > 0.0) {
        return Err("A budget is a number of dollars above 0.".into());
    }
    set_table_value(&fox_dir(company, id)?.join("fox.toml"), "budget", "monthly_usd", toml::Value::Float(usd))
}

/// Sets `[budget] soft_alert_pct`: the share of the monthly budget that writes an alert.
pub fn set_budget_alert(company: &Path, id: &str, pct: u64) -> Result<(), String> {
    if !(1..=100).contains(&pct) {
        return Err("The alert is a percentage from 1 to 100.".into());
    }
    set_table_value(&fox_dir(company, id)?.join("fox.toml"), "budget", "soft_alert_pct", toml::Value::Integer(pct as i64))
}

/// Sets `[budget] hard_stop`: what happens when the worker's budget runs out.
pub fn set_on_limit(company: &Path, id: &str, on_limit: crate::usage::OnLimit) -> Result<(), String> {
    set_table_value(&fox_dir(company, id)?.join("fox.toml"), "budget", "hard_stop", on_limit.value())
}

/// Sets a `[permissions]` switch.
pub fn set_permission(company: &Path, id: &str, key: &str, on: bool) -> Result<(), String> {
    if !matches!(key, "may_propose_foxes" | "may_publish_without_asking") {
        return Err(format!("Unknown permission {key}."));
    }
    set_table_value(&fox_dir(company, id)?.join("fox.toml"), "permissions", key, toml::Value::Boolean(on))
}

/// Removes the top-level `key` (before the first table), if there is one, with the lines of a
/// value that runs on (a multi-line array). Fails closed: when the file read as TOML, the
/// result must read too and no longer have `key`, else nothing is written and it errs.
pub(crate) fn remove_top_level(path: &Path, key: &str) -> Result<(), String> {
    let text = crate::read_regular(path).unwrap_or_default();
    let Some(out) = without_top_level(&text, key) else {
        if text.parse::<toml::Table>().is_ok_and(|table| table.contains_key(key)) {
            return Err(format!("Couldn't take {key} out of {}.", path.display()));
        }
        return Ok(());
    };
    let was = text.parse::<toml::Table>().is_ok();
    let now = out.parse::<toml::Table>();
    if was && !now.is_ok_and(|table| !table.contains_key(key)) {
        return Err(format!("Couldn't take {key} out of {}.", path.display()));
    }
    crate::write_atomic(path, out.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// `text` without its top-level `key` line and the lines its value runs on to; None when it has
/// no such line.
fn without_top_level(text: &str, key: &str) -> Option<String> {
    let mut lines: Vec<&str> = text.lines().collect();
    let end = lines.iter().position(|l| l.trim_start().starts_with('[')).unwrap_or(lines.len());
    let i = lines[..end].iter().position(|l| l.contains('=') && l.split('=').next().unwrap_or("").trim() == key)?;
    // Brackets left open on the line (outside strings): the value goes on below.
    let depth = |line: &str| {
        let (mut open, mut quote) = (0i32, None::<char>);
        for ch in line.chars() {
            match (quote, ch) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), _) => {},
                (None, '"' | '\'') => quote = Some(ch),
                (None, '#') => break,
                (None, '[') => open += 1,
                (None, ']') => open -= 1,
                _ => {},
            }
        }
        open
    };
    let mut open = depth(lines[i]);
    let mut last = i;
    while open > 0 && last + 1 < lines.len() {
        last += 1;
        open += depth(lines[last]);
    }
    lines.drain(i..=last);
    let mut out = lines.join("\n");
    out.push('\n');
    Some(out)
}

/// Writes `key = value` inside `[table]` of a TOML file, adding the table at the end if it is
/// missing; the other lines and comments are kept.
pub(crate) fn set_table_value(path: &Path, table: &str, key: &str, value: toml::Value) -> Result<(), String> {
    let text = crate::read_regular(path).unwrap_or_default();
    crate::write_atomic(path, with_table_value(&text, table, key, value).as_bytes())
        .map_err(|error| format!("{}: {error}", path.display()))
}

pub(crate) fn with_table_value(text: &str, table: &str, key: &str, value: toml::Value) -> String {
    let line = format!("{key} = {value}");
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let header = format!("[{table}]");
    match lines.iter().position(|l| l.trim() == header) {
        Some(start) => {
            let end = lines[start + 1..]
                .iter()
                .position(|l| l.trim_start().starts_with('['))
                .map(|i| start + 1 + i)
                .unwrap_or(lines.len());
            match lines[start + 1..end]
                .iter()
                .position(|l| l.contains('=') && l.split('=').next().unwrap_or("").trim() == key)
            {
                Some(i) => lines[start + 1 + i] = line,
                None => {
                    // After the table's last non-blank line.
                    let mut at = end;
                    while at > start + 1 && lines[at - 1].trim().is_empty() {
                        at -= 1;
                    }
                    lines.insert(at, line);
                },
            }
        },
        None => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(header);
            lines.push(line);
        },
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// The `SOUL.md` a worker starts with when nothing wrote one for it: its name and empty
/// Personality, Voice and Values sections, each with a one-line hint. No traits are made up.
pub fn soul_starter(name: &str) -> String {
    format!(
        "# {name}\n\n## Personality\n<!-- How {name} comes across: calm, curious, blunt, playful… -->\n\n\
         ## Voice\n<!-- How {name} writes to you: short and plain, or detailed and careful. -->\n\n\
         ## Values\n<!-- What {name} cares about most in the work. -->\n",
        name = name.trim()
    )
}

/// Creates `foxes/{name}/` in the company folder. Fails without writing anything if the name is
/// invalid or taken.
pub fn create_fox(company: &Path, fox: &NewFox) -> Result<PathBuf, String> {
    let foxes = company.join("foxes");
    let existing: Vec<String> = crate::list_dir(&foxes).into_iter().filter(|e| e.is_dir).map(|e| e.name).collect();
    let names: Vec<String> = existing
        .iter()
        .map(|id| crate::read_toml_str(&foxes.join(id).join("fox.toml"), "name").unwrap_or_else(|| id.clone()))
        .collect();
    let name = validate_display_name(&fox.name, &names)?;
    // A fired bot's id stays taken while its record is kept, so Bring back can't meet a new bot
    // of the same id (and hand it the fired one's grants).
    let fired = crate::fire::fired_ids(company);
    let taken: Vec<String> = existing.iter().chain(fired.iter()).cloned().collect();
    let id = if fox.id.is_empty() { unique_id(&slug(&name), &taken) } else { fox.id.clone() };
    if fired.contains(&id) {
        return Err(format!("A fired bot had the id {id}. Bring them back from the Bots page, or choose another name."));
    }
    validate_name(&id, &existing)?;
    let fox = &NewFox { id: id.clone(), name, ..fox.clone() };
    let write = |path: PathBuf, text: String| {
        crate::write_atomic(&path, text.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
    };
    // `create_dir` (not `_all`) fails on anything already there, a symlink included.
    let mkdir = |path: &Path| std::fs::create_dir(path).map_err(|error| format!("{}: {error}", path.display()));
    std::fs::create_dir_all(&foxes).map_err(|error| format!("{}: {error}", foxes.display()))?;
    mkdir(&foxes.join(&fox.id))?;
    let dir = fox_dir(company, &fox.id)?;
    mkdir(&dir.join("skills"))?;
    mkdir(&dir.join("memories"))?;
    write(dir.join("fox.toml"), fox_toml(fox))?;
    if fox.trust_folders {
        // Kept by Loomfox too: the line in fox.toml alone grants nothing.
        crate::folder_trust::keep_bot(company, &fox.id, true);
    }
    let memory = fox.memory.trim();
    let memory = if memory.is_empty() { "# Memory\n".to_string() } else { format!("# Memory\n\n{memory}\n") };
    write(dir.join("memories").join("MEMORY.md"), memory)?;
    if let Some(portrait) = &fox.portrait {
        write_portrait(&dir, portrait)?;
    }
    for skill in &fox.skills {
        // `skills/{name}/SKILL.md` copies its whole folder; a loose `skills/{name}.md` the file.
        let source = if skill.path.file_name().is_some_and(|name| name == "SKILL.md") {
            skill.path.parent().map(Path::to_path_buf).unwrap_or_else(|| skill.path.clone())
        } else {
            skill.path.clone()
        };
        // The skill itself when the entry is a link, so a linked skill is copied, not skipped.
        let source = source.real_path().unwrap_or(source);
        let target = dir.join("skills").join(source.file_name().unwrap_or_default());
        crate::fs::copy_fresh(&source, &target).map_err(|error| format!("copying skill {}: {error}", skill.name))?;
    }
    let instructions = fox.instructions.trim();
    if !instructions.is_empty() {
        write(dir.join("AGENTS.md"), format!("{instructions}\n"))?;
    }
    let soul = fox.soul.trim();
    if !soul.is_empty() {
        write(dir.join("SOUL.md"), format!("{soul}\n"))?;
    }
    for source in &fox.linked_skills {
        crate::skills::add_skill(&dir, source, crate::skills::Mode::Link)?;
    }
    // A bot made hired (by you, in the app) is no hire waiting, whatever an older one of that
    // id left.
    if !fox.pending
        && let Some(id) = dir.file_name().and_then(|name| name.to_str())
    {
        crate::kept::clear_hiring(company, id);
        crate::kept::note_hired(company, id);
    }
    Ok(dir)
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    #[test]
    fn a_hire_writes_its_whole_setup_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(&company).unwrap();
        let library = dir.path().join("library/tone");
        std::fs::create_dir_all(&library).unwrap();
        std::fs::write(library.join("SKILL.md"), "---\nname: tone\n---\n").unwrap();
        let fox = NewFox {
            name: "Fern".into(),
            role: "writer".into(),
            agent: "claude".into(),
            instructions: "Write plainly.\n".into(),
            linked_skills: vec![library.clone()],
            connectors: vec!["stripe".into(), "github".into()],
            read_only: vec!["stripe".into(), "gone".into()],
            max_tasks: Some(2),
            budget_usd: Some(20),
            per_task_usd: Some(5),
            ask_before: vec!["merge".into(), "spend".into()],
            ..NewFox::default()
        };
        let made = create_fox(&company, &fox).unwrap();
        assert_eq!(std::fs::read_to_string(made.join("AGENTS.md")).unwrap(), "Write plainly.\n");
        assert!(!made.join("SOUL.md").exists(), "an empty soul writes no file");
        let ivy = create_fox(&company, &NewFox { name: "Ivy".into(), soul: "  # Ivy\n\nWarm, direct.\n".into(), ..NewFox::default() }).unwrap();
        assert_eq!(std::fs::read_to_string(ivy.join("SOUL.md")).unwrap(), "# Ivy\n\nWarm, direct.\n");
        assert!(crate::fs::is_regular_file(&ivy.join("SOUL.md")));
        assert!(made.join("skills/tone").symlink_metadata().unwrap().file_type().is_symlink(), "linked, not copied");
        let table: toml::Table = std::fs::read_to_string(made.join("fox.toml")).unwrap().parse().unwrap();
        assert_eq!(table["max_tasks"].as_integer(), Some(2));
        assert_eq!(table["budget"]["monthly_usd"].as_integer(), Some(20));
        assert_eq!(table["budget"]["per_task_usd"].as_integer(), Some(5));
        assert_eq!(table["approvals"]["ask_before"].as_array().unwrap().len(), 2);
        assert_eq!(table["connector_access"].as_table().unwrap().len(), 1, "only connectors it has");
        let settings = crate::worker::settings(&company, "fern").unwrap();
        assert_eq!(settings.max_tasks, Some(2));
        assert_eq!(settings.access.get("stripe").map(String::as_str), Some("read"));
        assert!(settings.instructions.starts_with("Write plainly."));
    }

    #[test]
    fn table_values_are_set_in_place() {
        let text = "name = \"Wren\"\n\n[portrait]\nfile = \"\"\n";
        let once = with_table_value(text, "budget", "monthly_usd", toml::Value::Float(60.0));
        assert!(once.ends_with("[budget]\nmonthly_usd = 60.0\n"), "{once}");
        let twice = with_table_value(&once, "budget", "monthly_usd", toml::Value::Float(90.0));
        assert_eq!(twice.matches("monthly_usd").count(), 1);
        let more = with_table_value(&twice, "budget", "hard_stop", toml::Value::Boolean(false));
        let table: toml::Table = more.parse().unwrap();
        assert_eq!(table["budget"]["monthly_usd"].as_float(), Some(90.0));
        assert_eq!(table["budget"]["hard_stop"].as_bool(), Some(false));
        assert_eq!(table["portrait"]["file"].as_str(), Some(""));
    }

    #[test]
    fn pending_hires_and_reporting_lines() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("kitsune");
        std::fs::create_dir_all(&company).unwrap();
        create_fox(&company, &NewFox { name: "Piper".into(), ..NewFox::default() }).unwrap();
        let new = NewFox {
            name: "Translator".into(),
            reports_to: "piper".into(),
            pending: true,
            budget_usd: Some(40),
            connectors: vec!["Google Drive (read)".into()],
            ..NewFox::default()
        };
        let made = create_fox(&company, &new).unwrap();
        let toml = made.join("fox.toml");
        assert_eq!(crate::read_toml_str(&toml, "status").as_deref(), Some("pending"));
        set_pending(&company, "translator", false).unwrap();
        assert_eq!(crate::read_toml_str(&toml, "status"), None);
        let text = std::fs::read_to_string(&toml).unwrap();
        assert!(
            text.contains("connectors = [\"Google Drive (read)\"]") && text.contains("monthly_usd = 40\n"),
            "{text}"
        );
        // Only a pending fox goes to the Trash on decline.
        let trash = dir.path().join("trash");
        assert!(trash_pending(&company, "piper", &trash).is_err());
        set_pending(&company, "translator", true).unwrap();
        trash_pending(&company, "translator", &trash).unwrap();
        assert!(!made.exists() && trash.join("fox-translator").is_dir());
        assert!(set_reports_to(&company, "piper", "piper").is_err());
        assert!(set_reports_to(&company, "piper", "nobody").is_err());
        set_reports_to(&company, "piper", GOD).unwrap();
        set_paused_reason(&company, "piper", Some("budget")).unwrap();
        let piper = company.join("foxes/piper/fox.toml");
        assert_eq!(crate::read_toml_str(&piper, "paused_reason").as_deref(), Some("budget"));
        set_paused_reason(&company, "piper", None).unwrap();
        assert_eq!(crate::read_toml_str(&piper, "paused_reason"), None);
    }

    #[test]
    fn keep_paused_is_kept_in_the_fox_file_and_missing_reads_as_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(company.join("foxes/piper")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        // Written before the key existed.
        std::fs::write(company.join("foxes/piper/fox.toml"), "name = \"Piper\"\npaused_reason = \"budget\"\n\n[budget]\nmonthly_usd = 60\n").unwrap();
        let kept = || crate::Company::open(&company).unwrap().foxes().into_iter().find(|fox| fox.id == "piper").unwrap().kept_paused;
        assert!(!kept());
        set_kept_paused(&company, "piper", true).unwrap();
        assert!(kept());
        let text = std::fs::read_to_string(company.join("foxes/piper/fox.toml")).unwrap();
        assert!(text.contains("kept_paused = true") && text.contains("monthly_usd = 60"), "{text}");
        set_kept_paused(&company, "piper", false).unwrap();
        assert!(!kept());
        assert!(!std::fs::read_to_string(company.join("foxes/piper/fox.toml")).unwrap().contains("kept_paused"));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_key_comes_out_whole_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fox.toml");
        std::fs::write(&path, "name = \"Fern\"\ntrust_projects = [\n  \"shop\",\n  \"blog\",\n]\ntrust_folders = true\n\n[budget]\nmonthly_usd = 5\n").unwrap();
        super::remove_top_level(&path, "trust_projects").unwrap();
        super::remove_top_level(&path, "trust_folders").unwrap();
        let table: toml::Table = std::fs::read_to_string(&path).unwrap().parse().unwrap();
        assert!(!table.contains_key("trust_projects") && !table.contains_key("trust_folders"));
        assert_eq!(table["name"].as_str(), Some("Fern"));
        assert!(table.contains_key("budget"));
        // A key the line edit can't take out cleanly is refused, and the file is left.
        std::fs::write(&path, "\"trust_folders\" = true\n").unwrap();
        assert!(super::remove_top_level(&path, "trust_folders").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "\"trust_folders\" = true\n");
    }

    use super::*;
    use crate::fixture;
    use crate::{Loomfox, Scope};

    #[test]
    fn a_change_of_manager_is_written_to_the_activity_log() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("company");
        for (id, to) in [("piper", GOD), ("ash", GOD), ("wren", "piper")] {
            create_fox(&company, &NewFox { id: id.into(), name: id.into(), reports_to: to.into(), ..NewFox::default() }).unwrap();
        }
        set_reports_to(&company, "wren", "ash").unwrap();
        // Setting the same manager again isn't a change.
        set_reports_to(&company, "wren", "ash").unwrap();
        set_reports_to(&company, "wren", GOD).unwrap();
        let moves: Vec<(Option<String>, Option<String>)> = crate::activity::recent(&company, 10)
            .into_iter()
            .filter(|event| event.verb == crate::activity::verb::REPORTS_TO)
            .map(|event| (event.fox, event.detail))
            .collect();
        assert_eq!(
            moves,
            vec![(Some("wren".into()), Some("ash>GOD".into())), (Some("wren".into()), Some("piper>ash".into()))]
        );
    }

    #[test]
    fn planted_symlinks_are_replaced_not_followed() {
        let symlink = |target: &Path, link: PathBuf| crate::platform::symlink(target, &link);
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let secret_png = outside.join("secret.png");
        let secret_toml = outside.join("secret.toml");
        std::fs::write(&secret_png, "keep png").unwrap();
        std::fs::write(&secret_toml, "keep = true\n").unwrap();
        let company = dir.path().join("company");
        create_fox(&company, &NewFox { name: "kit".into(), ..NewFox::default() }).unwrap();
        let kit = company.join("foxes/kit");
        std::fs::remove_file(kit.join("fox.toml")).unwrap();
        symlink(&secret_png, kit.join("portrait.png")).unwrap();
        symlink(&secret_toml, kit.join("fox.toml")).unwrap();
        symlink(&secret_png, kit.join("portrait.jpg")).unwrap();

        let png = Portrait::from_bytes(b"\x89PNG\r\n\x1a\nnew".to_vec()).unwrap();
        set_portrait(&company, "kit", &png).unwrap();
        assert_eq!(std::fs::read_to_string(&secret_png).unwrap(), "keep png");
        assert_eq!(std::fs::read_to_string(&secret_toml).unwrap(), "keep = true\n");
        assert!(std::fs::symlink_metadata(kit.join("portrait.png")).unwrap().file_type().is_file());
        assert!(std::fs::symlink_metadata(kit.join("fox.toml")).unwrap().file_type().is_file());
        // The linked toml was not read either: only the portrait table is there.
        assert_eq!(std::fs::read_to_string(kit.join("fox.toml")).unwrap(), "\n\n[portrait]\nfile = \"portrait.png\"\n");
        // The other-extension symlink is left alone, and so is its target.
        assert!(std::fs::symlink_metadata(kit.join("portrait.jpg")).unwrap().file_type().is_symlink());

        // A fox folder that is a symlink, or `..`, is refused.
        symlink(&outside, company.join("foxes/evil")).unwrap();
        assert!(set_portrait(&company, "evil", &png).is_err());
        assert!(set_portrait(&company, "..", &png).is_err());
        assert!(!outside.join("portrait.png").exists());
        assert!(!outside.join("fox.toml").exists());
        // So is creating a fox where a symlink already sits.
        symlink(&outside, company.join("foxes/sly")).unwrap();
        assert!(create_fox(&company, &NewFox { id: "sly".into(), name: "Sly".into(), ..NewFox::default() }).is_err());
        assert!(!outside.join("skills").exists());
    }

    #[test]
    fn skill_copies_skip_symlinks() {
        let symlink = |target: &Path, link: PathBuf| crate::platform::symlink(target, &link);
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secret.txt");
        std::fs::write(&secret, "private").unwrap();
        let skill = dir.path().join("skills/review");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "review").unwrap();
        symlink(&secret, skill.join("leak.txt")).unwrap();
        symlink(dir.path(), skill.join("up")).unwrap();
        let entry = SkillEntry { name: "review".into(), path: skill.join("SKILL.md"), level: crate::Level::Company };
        let company = dir.path().join("company");
        let created =
            create_fox(&company, &NewFox { name: "kit".into(), skills: vec![entry], ..NewFox::default() }).unwrap();
        assert_eq!(std::fs::read_to_string(created.join("skills/review/SKILL.md")).unwrap(), "review");
        assert!(!created.join("skills/review/leak.txt").exists());
        assert!(!created.join("skills/review/up").exists());
    }

    #[test]
    fn portraits_are_checked_copied_and_named_in_fox_toml() {
        let png = b"\x89PNG\r\n\x1a\nrest".to_vec();
        let portrait = Portrait::from_bytes(png.clone()).unwrap();
        assert_eq!(portrait.ext, "png");
        assert_eq!(Portrait::from_bytes(vec![0xFF, 0xD8, 0xFF, 0xE0]).unwrap().ext, "jpg");
        assert_eq!(Portrait::from_bytes(b"RIFF\0\0\0\0WEBPVP8 ".to_vec()).unwrap().ext, "webp");
        assert!(Portrait::from_bytes(b"<svg></svg>".to_vec()).is_err());
        assert!(Portrait::from_bytes(b"GIF89a".to_vec()).is_err());
        let mut huge = png.clone();
        huge.resize(MAX_PORTRAIT_BYTES + 1, 0);
        assert!(Portrait::from_bytes(huge).is_err());
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("big.png");
        std::fs::write(&big, vec![0u8; MAX_PORTRAIT_BYTES + 1]).unwrap();
        assert!(Portrait::from_file(&big).unwrap_err().contains("5 MB"));

        // A new fox with a portrait.
        let company = dir.path().join("company");
        let fox = NewFox { name: "kit".into(), portrait: Some(portrait), ..NewFox::default() };
        let created = create_fox(&company, &fox).unwrap();
        assert_eq!(std::fs::read(created.join("portrait.png")).unwrap(), png);
        let text = std::fs::read_to_string(created.join("fox.toml")).unwrap();
        let table: toml::Table = text.parse().unwrap();
        assert_eq!(table["portrait"]["file"].as_str(), Some("portrait.png"));
        assert!(text.contains("# Connectors"), "comments kept");
        assert_eq!(crate::read_portrait(&created.join("fox.toml")).as_deref(), Some("portrait.png"));

        // Changing it replaces the old file and the name.
        let jpg = Portrait::from_bytes(vec![0xFF, 0xD8, 0xFF, 0x01]).unwrap();
        set_portrait(&company, "kit", &jpg).unwrap();
        assert!(!created.join("portrait.png").exists());
        let table: toml::Table = std::fs::read_to_string(created.join("fox.toml")).unwrap().parse().unwrap();
        assert_eq!(table["portrait"]["file"].as_str(), Some("portrait.jpg"));

        // A fox.toml without the table gets one.
        assert_eq!(
            with_portrait("name = \"x\"\n", "portrait.png"),
            "name = \"x\"\n\n[portrait]\nfile = \"portrait.png\"\n"
        );
        assert_eq!(
            with_portrait("[portrait]\nother = 1\n[next]\na = 2\n", "p.png"),
            "[portrait]\nfile = \"p.png\"\nother = 1\n[next]\na = 2\n"
        );
    }

    #[test]
    fn ids_come_from_display_names() {
        assert_eq!(slug("Bram"), "bram");
        assert_eq!(slug("  Sly Fox  "), "sly-fox");
        assert_eq!(slug("Dr. Ren O'Neil!"), "dr-ren-o-neil");
        assert_eq!(slug("kit_2"), "kit_2");
        assert_eq!(slug("Zoë"), "zo");
        assert_eq!(slug("きつね"), "worker");
        assert_eq!(slug(""), "worker");
        assert_eq!(slug("--"), "worker");
        let taken = vec!["bram".to_string(), "bram-2".to_string(), "fox".to_string()];
        assert_eq!(unique_id("bram", &taken), "bram-3");
        assert_eq!(unique_id("kit", &taken), "kit");
        assert_eq!(unique_id("fox", &taken), "fox-2");
        // Every derived id is a valid one.
        for name in ["Bram", "Sly Fox", "きつね", "Dr. Ren O'Neil!", "7 seas"] {
            assert!(validate_name(&unique_id(&slug(name), &taken), &taken).is_ok(), "{name}");
        }
    }

    #[test]
    fn display_names_are_free_text() {
        let others = vec!["Ren".to_string()];
        assert_eq!(validate_display_name("  Bram Stoker ", &others).unwrap(), "Bram Stoker");
        assert_eq!(validate_display_name("Zoë きつね", &others).unwrap(), "Zoë きつね");
        assert!(validate_display_name("REN", &others).is_err());
        assert!(validate_display_name("   ", &others).is_err());
        assert!(validate_display_name("a\nb", &others).is_err());
        assert!(validate_display_name(&"x".repeat(41), &others).is_err());
        assert!(validate_display_name(&"é".repeat(40), &others).is_ok());
    }

    #[test]
    fn new_foxes_get_an_id_from_their_name() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("company");
        let bram = create_fox(&company, &NewFox { name: "Bram".into(), ..NewFox::default() }).unwrap();
        assert!(bram.ends_with("foxes/bram"));
        let table: toml::Table = std::fs::read_to_string(bram.join("fox.toml")).unwrap().parse().unwrap();
        assert_eq!(table["name"].as_str(), Some("Bram"));
        // Another "bram" is a different fox only if it reads differently.
        assert!(create_fox(&company, &NewFox { name: "bram".into(), ..NewFox::default() }).is_err());
        let second = create_fox(&company, &NewFox { name: "Bram 2".into(), ..NewFox::default() }).unwrap();
        assert!(second.ends_with("foxes/bram-2"));
        let other = create_fox(&company, &NewFox { name: "Bram!".into(), ..NewFox::default() }).unwrap();
        assert!(other.ends_with("foxes/bram-3"));
    }

    #[test]
    fn renaming_changes_only_the_display_name() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("company");
        create_fox(
            &company,
            &NewFox { id: "test_fox".into(), name: "test_fox".into(), role: "eng".into(), ..NewFox::default() },
        )
        .unwrap();
        create_fox(&company, &NewFox { name: "kit".into(), reports_to: "test_fox".into(), ..NewFox::default() })
            .unwrap();
        let toml = company.join("foxes/test_fox/fox.toml");
        let before = std::fs::read_to_string(&toml).unwrap();
        set_name(&company, "test_fox", "Bram Stoker").unwrap();
        assert!(company.join("foxes/test_fox").is_dir());
        assert!(!company.join("foxes/bram-stoker").exists());
        let after = std::fs::read_to_string(&toml).unwrap();
        assert_eq!(after, before.replace("name = \"test_fox\"", "name = \"Bram Stoker\""));
        // reports_to still names the id.
        let kit: toml::Table = std::fs::read_to_string(company.join("foxes/kit/fox.toml")).unwrap().parse().unwrap();
        assert_eq!(kit["reports_to"].as_str(), Some("test_fox"));
        assert!(set_name(&company, "../kit", "x").is_err());
    }

    #[test]
    fn top_level_keys_are_replaced_or_added() {
        let text = "name = \"ren\"\n# note\nrole = \"eng\"\n\n[portrait]\nrole = \"not this\"\n";
        assert_eq!(
            with_top_level(text, "role", "lead"),
            "name = \"ren\"\n# note\nrole = \"lead\"\n\n[portrait]\nrole = \"not this\"\n"
        );
        assert_eq!(
            with_top_level("[portrait]\nfile = \"\"\n", "name", "rex"),
            "name = \"rex\"\n[portrait]\nfile = \"\"\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("company");
        create_fox(&company, &NewFox { name: "kit".into(), role: "eng".into(), ..NewFox::default() }).unwrap();
        set_role(&company, "kit", "designer").unwrap();
        let table: toml::Table = std::fs::read_to_string(company.join("foxes/kit/fox.toml")).unwrap().parse().unwrap();
        assert_eq!(table["role"].as_str(), Some("designer"));
        assert!(std::fs::read_to_string(company.join("foxes/kit/fox.toml")).unwrap().contains("# Connectors"));
    }

    #[test]
    fn names() {
        let taken = vec!["ren".to_string()];
        assert!(validate_name("kit", &taken).is_ok());
        assert!(validate_name("sly-fox_2", &taken).is_ok());
        assert!(validate_name("ren", &taken).is_err());
        assert!(validate_name("", &taken).is_err());
        assert!(validate_name("-x", &taken).is_err());
        assert!(validate_name("_x", &taken).is_err());
        assert!(validate_name("Kit", &taken).is_err());
        assert!(validate_name("k it", &taken).is_err());
        assert!(validate_name("kit/x", &taken).is_err());
    }

    #[test]
    fn creates_the_fox_folder() {
        let dir = fixture::loomfox();
        let globe = &Loomfox::open(dir.path()).unwrap().globes()[0];
        let company = globe.companies().into_iter().find(|company| company.id == "kitsune_studio").unwrap();
        // Company `review` shadows the globe's; `style` is a loose file.
        let skills: Vec<SkillEntry> = Scope::new(globe, Some(&company), None)
            .skills()
            .into_iter()
            .filter(|skill| skill.name != "deploy")
            .collect();
        let fox = NewFox {
            id: String::new(),
            name: "kit".into(),
            role: "designer \"lead\"".into(),
            reports_to: "ren".into(),
            model: String::new(),
            skills,
            memory: "Likes small diffs.".into(),
            portrait: None,
            agent: "claude".into(),
            ..NewFox::default()
        };
        let created = create_fox(&company.path, &fox).unwrap();

        let table: toml::Table = std::fs::read_to_string(created.join("fox.toml")).unwrap().parse().unwrap();
        assert_eq!(table["name"].as_str(), Some("kit"));
        assert_eq!(table["role"].as_str(), Some("designer \"lead\""));
        assert_eq!(table["reports_to"].as_str(), Some("ren"));
        assert_eq!(table["model"].as_str(), Some(""));
        assert_eq!(table["agent"].as_str(), Some("claude"));
        assert!(!fox_toml(&NewFox::default()).contains("agent"), "no agent line until one is chosen");
        assert_eq!(table["connectors"].as_array().map(Vec::len), Some(0));
        assert_eq!(table["portrait"]["file"].as_str(), Some(""));
        assert_eq!(std::fs::read_to_string(created.join("skills/review/SKILL.md")).unwrap(), "company review");
        assert!(created.join("skills/style.md").is_file());
        assert!(!created.join("skills/deploy").exists());
        assert_eq!(
            std::fs::read_to_string(created.join("memories/MEMORY.md")).unwrap(),
            "# Memory\n\nLikes small diffs.\n"
        );
        // Now listed, and the name is taken.
        assert!(company.foxes().iter().any(|fox| fox.id == "kit"));
        assert!(create_fox(&company.path, &fox).is_err());

        let bare = NewFox { name: "plain".into(), ..NewFox::default() };
        let created = create_fox(&company.path, &bare).unwrap();
        assert_eq!(std::fs::read_to_string(created.join("memories/MEMORY.md")).unwrap(), "# Memory\n");
        assert!(created.join("skills").is_dir());
        let table: toml::Table = std::fs::read_to_string(created.join("fox.toml")).unwrap().parse().unwrap();
        assert_eq!(table["reports_to"].as_str(), Some(GOD));
    }

    #[test]
    fn the_budget_alert_and_what_happens_at_the_limit_are_set_in_the_budget_table() {
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path();
        std::fs::create_dir_all(company.join("foxes/wren")).unwrap();
        let toml = company.join("foxes/wren/fox.toml");
        std::fs::write(&toml, "name = \"Wren\"\n\n[budget]\nmonthly_usd = 60\n").unwrap();
        set_budget_alert(company, "wren", 70).unwrap();
        use crate::usage::OnLimit;
        set_on_limit(company, "wren", OnLimit::KeepGoing).unwrap();
        assert_eq!(
            crate::usage::budget_settings(&toml),
            Some(crate::usage::BudgetSettings {
                monthly_usd: 60.0,
                soft_alert_pct: 70,
                on_limit: OnLimit::KeepGoing,
                extra_usd: 0.0,
            })
        );
        // Ask me first is a word over the old bool, and reads back; then a pause, a bool again.
        set_on_limit(company, "wren", OnLimit::Ask).unwrap();
        assert!(std::fs::read_to_string(&toml).unwrap().contains("hard_stop = \"ask\""));
        assert_eq!(crate::usage::budget_settings(&toml).map(|b| b.on_limit), Some(OnLimit::Ask));
        set_on_limit(company, "wren", OnLimit::Pause).unwrap();
        assert!(std::fs::read_to_string(&toml).unwrap().contains("hard_stop = true"));
        assert_eq!(crate::usage::budget_settings(&toml).map(|b| b.on_limit), Some(OnLimit::Pause));
        assert!(set_budget_alert(company, "wren", 0).is_err());
        assert!(set_budget_alert(company, "wren", 101).is_err());
        assert!(set_on_limit(company, "nobody", OnLimit::Pause).is_err());
    }

    /// A bot is shown by its own folder's name only: an id no bot has is an unknown bot, never
    /// the id as if it were a name, and a bot renamed after another (or as Loomfox) is unverified.
    #[test]
    fn a_bot_is_shown_by_a_name_it_cant_borrow() {
        let bots = [("mira", "Mira"), ("nadia", ""), ("reed", "M\u{0456}ra"), ("theo", "Loomfox")];
        let shown = |id: &str| shown_among(bots.iter().copied(), id);
        assert_eq!(shown("nadia"), "nadia", "no name: its id");
        assert_eq!(shown("ghost"), UNKNOWN_NAME);
        assert_eq!(shown("Mira"), UNKNOWN_NAME, "a name is not an id");
        assert_eq!(shown("mira"), crate::channel::UNVERIFIED_NAME, "another bot reads as her");
        assert_eq!(shown("reed"), crate::channel::UNVERIFIED_NAME);
        assert_eq!(shown("theo"), crate::channel::UNVERIFIED_NAME);
        assert_eq!(shown(GOD), "You");
        assert_eq!(shown("dispatch:4"), "Run #4 (no bot)");
        assert_eq!(shown_among([("mira", "Mira"), ("nadia", "Nadia")], "mira"), "Mira");
        assert!(validate_display_name(UNKNOWN_NAME, &[]).is_err());
    }

    /// No bot can be named as you, Loomfox or a post Loomfox can't vouch for, nor pass as one
    /// with look-alike letters, invisible characters or odd blanks, nor as another bot.
    #[test]
    fn a_bot_cant_be_named_as_someone_else() {
        for name in ["You", "GOD", "Loomfox", "LOOMFOX", "Ｌｏｏｍｆｏｘ", "Lo\u{03BF}mfox", "Loom\u{200B}fox", "\u{202E}xofmooL\u{202C}", "Unverified  note", "Unverified\u{00A0}note", "Run #7 (no bot)", "An unregistered agent session", "Y\u{043E}u"] {
            assert!(validate_display_name(name, &[]).is_err(), "{name:?}");
        }
        assert!(validate_display_name("M\u{0456}ra", &["Mira".to_string()]).is_err(), "a Cyrillic і");
        assert!(validate_display_name("Mira", &["Nadia".to_string()]).is_ok());
        assert!(validate_display_name("Younes", &[]).is_ok() && validate_display_name("Runner", &[]).is_ok());
    }
}
