//! Always allow for one exact command: one bot may run one exact, read-only shell command in one
//! folder, from then on, without asking. The Always allow button now saves rules for programs
//! instead ([`super::program_rules`]); the exact rules kept before still hold and are listed in
//! Settings › Access until you remove them.
//!
//! A rule is the bot, its company, the canonical folder it was allowed in and the command's exact
//! text, nothing wider: no prefixes, no other folders, no other tools. A connector rule is the
//! second kind: one bot may call every tool of one of its connectors (`mcp__<server>__…`)
//! unasked, while its sessions are handed exactly the setup you allowed, with full access
//! ([`add_connector_rule`]). A tool rule is the third: one bot may make every call of one of
//! the agent's own tools (`Edit`, `WebFetch`) unasked ([`add_tool_rule`]). Rules live in Loomfox's
//! own state folder (`command-rules.json`), never in a folder a bot can write, and never in the
//! agent's own settings, so only Loomfox's permission hook decides what a rule covers
//! ([`covers`]).
//!
//! Only a plain call of a read-only program can have a rule ([`plain_input`]):
//! - its input holds only `command`, `description` and `timeout` (and `dangerouslyDisableSandbox`
//!   only when false);
//! - the command uses a short allowlist of characters (no quotes, `$`, `;`, `&`, `|`, `<`, `>`,
//!   backticks, globs or line breaks), so the shell runs it as the words it shows;
//! - its program is on [`PROGRAMS`], compared exactly (on a Mac `Cat` would still run cat):
//!   programs whose arguments pin what they do and that run nothing else. git is not on it: a bot
//!   that can write its repository's `.git/config` can make `git status` or `git diff` run a
//!   program of its own (`core.fsmonitor`, `diff.external`, a textconv driver);
//! - it names no path ([`no_path_operands`]): a path, even one inside the folder, can be a link a
//!   bot made to a file outside it, so nothing that reads files (cat, head, tail, wc) is on the
//!   list, and ls, du, df and stat take flags only, never one that follows links.
//!
//! The one normalization is trimming spaces at the ends.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::command::{canonical, write_private};
use crate::record_lock::RecordLock;

/// Read-only programs whose arguments pin what they do and that start no other program. Anything
/// else gets only Allow once or Deny.
pub const PROGRAMS: &[&str] = &["date", "uname", "ls", "pwd", "whoami", "id", "echo", "du", "df", "stat"];

/// Whether `program`'s arguments `args` name no path: no word with `/` or `..` at all, and for
/// every program but echo (whose words are only printed) flags only. date also takes a `+FORMAT`
/// but no flag that reads a file (`-f`, `-r`); ls, du and stat no flag that follows links.
fn no_path_operands(program: &str, args: &[&str]) -> bool {
    if args.iter().any(|arg| arg.contains('/') || arg.contains("..")) {
        return false;
    }
    match program {
        "echo" => true,
        "date" => args.iter().all(|arg| matches!(*arg, "-u" | "-R") || arg.starts_with('+')),
        "ls" | "du" | "stat" => args.iter().all(|arg| arg.starts_with('-') && !arg.starts_with("--") && !arg.contains('L') && !arg.contains('H')),
        _ => args.iter().all(|arg| arg.starts_with('-')),
    }
}

/// The Bash input keys a rule may cover. `dangerouslyDisableSandbox` is allowed only as false.
const INPUT_KEYS: &[&str] = &["command", "description", "timeout"];

/// One rule: `fox` in `company` may run exactly `command` in `cwd`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRule {
    /// The company folder, resolved.
    pub company: String,
    pub fox: String,
    /// The folder it was allowed in, canonical. A rule without one covers nothing.
    #[serde(default)]
    pub cwd: String,
    pub command: String,
    /// When you allowed it (RFC 3339).
    #[serde(default)]
    pub added: String,
    /// A connector rule's server, as the agent names its tools (`sume` in
    /// `mcp__sume__generate_image`): then `cwd` and `command` are empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connector: String,
    /// What the session was handed for it when you allowed it ([`ConnectorAsk::print`]): another
    /// asks again.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
    /// A connector rule's access level when you allowed it (`write`): one changed since asks again.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub level: String,
    /// A tool rule's tool (`Edit`, `WebFetch`): every call of it, by this bot. Then `cwd`,
    /// `command` and `connector` are empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool: String,
}

impl CommandRule {
    /// Whether it can still cover anything: a folder, and a command that can still have a rule
    /// (one written before the allowlist, `cargo test` say, no longer counts). A connector rule:
    /// a server name that can't be read two ways, and what it ran.
    fn valid(&self) -> bool {
        if !self.tool.is_empty() {
            // A file tool's rule is for one folder; a web tool's for none.
            let folder = FILE_TOOLS.contains(&self.tool.as_str()) != self.cwd.is_empty();
            return !self.fox.is_empty() && folder && self.command.is_empty() && self.connector.is_empty() && rule_tool(&self.tool) == Some(self.tool.as_str());
        }
        if !self.connector.is_empty() {
            return !self.fox.is_empty() && self.cwd.is_empty() && self.command.is_empty() && !self.server.is_empty() && self.level == "write" && server_name(&self.connector);
        }
        !self.cwd.is_empty() && !self.fox.is_empty() && simple_command(&self.command) == Some(self.command.as_str())
    }
}

fn rules_file() -> Option<PathBuf> {
    crate::git::state_file("command-rules.json")
}

/// Every rule that can still cover something.
fn read_all() -> Vec<CommandRule> {
    rules_file()
        .and_then(|file| crate::read_regular(&file))
        .and_then(|text| serde_json::from_str::<Vec<CommandRule>>(&text).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(CommandRule::valid)
        .collect()
}

fn write_all(rules: &[CommandRule]) -> Result<(), String> {
    let file = rules_file().ok_or("No folder for Loomfox's own settings: set HOME.")?;
    let rules: Vec<&CommandRule> = rules.iter().filter(|rule| rule.valid()).collect();
    write_private(&file, &rules)
}

/// Changes the rules under their lock: reads the file, lets `change` change what it says now and
/// writes it back when `change` says it changed something. So two companies' answers, Settings
/// and a firing at once each keep their change. It is a last lock ([`RecordLock::take_last`]):
/// an Always allow answer adds its rule while it holds the approval's.
fn edit<T>(change: impl FnOnce(&mut Vec<CommandRule>) -> (bool, T)) -> Result<T, String> {
    let _lock = RecordLock::take_last("command-rules", "Always allow")?;
    let mut all = read_all();
    after_read();
    let (changed, out) = change(&mut all);
    if changed {
        write_all(&all)?;
    }
    Ok(out)
}

#[cfg(test)]
thread_local! {
    /// What a test does on this thread between reading the rules and writing them back.
    static AFTER_READ: std::cell::RefCell<Option<Box<dyn FnMut()>>> = std::cell::RefCell::new(None);
}

#[cfg(test)]
fn after_read() {
    AFTER_READ.with_borrow_mut(|then| then.as_mut().map(|then| then()));
}

#[cfg(not(test))]
fn after_read() {}

/// `text` as a rule would hold it, when it is one plain call of a program on [`PROGRAMS`]:
/// spaces at the ends trimmed, nothing else changed. None for anything else.
pub fn simple_command(text: &str) -> Option<&str> {
    let command = text.trim_matches(' ');
    if command.is_empty() || command.len() > 200 {
        return None;
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '.' | '/' | ':' | '=' | '@' | '%' | '+' | ',' | '-');
    if !command.chars().all(allowed) {
        return None;
    }
    let mut words = command.split(' ').filter(|word| !word.is_empty());
    let program = words.next()?;
    let args: Vec<&str> = words.collect();
    (PROGRAMS.contains(&program) && no_path_operands(program, &args)).then_some(command)
}

/// A Bash call's command as a rule would hold it, when the whole input can have one: only the
/// keys in [`INPUT_KEYS`] (and `dangerouslyDisableSandbox: false`), and a [`simple_command`].
pub fn plain_input(input: &serde_json::Value) -> Option<&str> {
    let object = input.as_object()?;
    let plain = object.iter().all(|(key, value)| INPUT_KEYS.contains(&key.as_str()) || (key == "dangerouslyDisableSandbox" && value == &serde_json::Value::Bool(false)));
    if !plain {
        return None;
    }
    object.get("command").and_then(serde_json::Value::as_str).and_then(simple_command)
}

/// What a Bash call asks besides its command and its description ("timeout", "run_in_background",
/// "dangerouslyDisableSandbox"), as one line of JSON for the approval to show. Empty when nothing.
pub fn extra_fields(input: &serde_json::Value) -> String {
    let Some(object) = input.as_object() else { return String::new() };
    let extra: serde_json::Map<String, serde_json::Value> =
        object.iter().filter(|(key, _)| !matches!(key.as_str(), "command" | "description")).map(|(key, value)| (key.clone(), value.clone())).collect();
    if extra.is_empty() { String::new() } else { serde_json::Value::Object(extra).to_string() }
}

/// Whether a call can have an Always allow rule: a Bash call whose whole input is plain.
pub fn can_always(tool: &str, input: &serde_json::Value) -> bool {
    tool == "Bash" && plain_input(input).is_some()
}

/// `cwd` resolved, as a rule holds it. None when it isn't a folder that exists.
fn canonical_cwd(cwd: &str) -> Option<String> {
    if cwd.is_empty() {
        return None;
    }
    let path = Path::new(cwd).canonicalize().ok().filter(|path| path.is_dir())?;
    Some(path.to_string_lossy().into_owned())
}

/// Every rule for `company`, in the order you added them.
pub fn rules(company: &Path) -> Vec<CommandRule> {
    let company = canonical(company);
    read_all().into_iter().filter(|rule| rule.company == company).collect()
}

/// Lets `fox` in `company` run exactly `command` in folder `cwd` from now on. Refused unless it
/// can have a rule. Whether it is new: there was no such rule yet.
pub fn add_rule(company: &Path, fox: &str, cwd: &str, command: &str) -> Result<bool, String> {
    let (company, cwd, command) = rule_of(company, fox, cwd, command)?;
    edit(|all| {
        if all.iter().any(|rule| rule.connector.is_empty() && rule.tool.is_empty() && rule.company == company && rule.fox == fox && rule.cwd == cwd && rule.command == command) {
            return (false, false);
        }
        all.push(CommandRule { company, fox: fox.to_string(), cwd, command, added: crate::time::now(), connector: String::new(), server: String::new(), level: String::new(), tool: String::new() });
        (true, true)
    })
}

/// Takes back the rule [`add_rule`] made from the same words.
#[cfg(test)]
pub(super) fn take_back(company: &Path, fox: &str, cwd: &str, command: &str) -> Result<bool, String> {
    let (company, cwd, command) = rule_of(company, fox, cwd, command)?;
    remove_exact(&company, fox, &cwd, &command)
}

/// The company, folder and command a rule holds for these words.
fn rule_of(company: &Path, fox: &str, cwd: &str, command: &str) -> Result<(String, String, String), String> {
    let Some(command) = simple_command(command) else { return Err("Always allow is only for one plain read-only command.".into()) };
    if fox.is_empty() {
        return Err("Always allow needs the bot.".into());
    }
    let Some(cwd) = canonical_cwd(cwd) else { return Err("Always allow needs the folder the command runs in.".into()) };
    Ok((canonical(company), cwd, command.to_string()))
}

/// Takes back `fox`'s rule for `command` in `cwd`: it asks again next time. Whether there was one.
pub fn remove_rule(company: &Path, fox: &str, cwd: &str, command: &str) -> Result<bool, String> {
    remove_exact(&canonical(company), fox, cwd, command)
}

fn remove_exact(company: &str, fox: &str, cwd: &str, command: &str) -> Result<bool, String> {
    edit(|all| {
        let before = all.len();
        all.retain(|rule| !(rule.connector.is_empty() && rule.tool.is_empty() && rule.company == company && rule.fox == fox && rule.cwd == cwd && rule.command == command));
        let gone = all.len() != before;
        (gone, gone)
    })
}

/// Takes back every rule of `fox` in `company` (it was fired).
pub fn drop_rules(company: &Path, fox: &str) -> Result<(), String> {
    let company = canonical(company);
    edit(|all| {
        let before = all.len();
        all.retain(|rule| !(rule.company == company && rule.fox == fox));
        (all.len() != before, ())
    })
}

/// Whether a rule lets `fox` in `company` make this call in folder `cwd` unasked: a plain Bash
/// call ([`plain_input`]) whose command is exactly a rule's text, in exactly its folder.
pub fn covers(company: &Path, fox: &str, cwd: &str, tool: &str, input: &serde_json::Value) -> bool {
    if tool != "Bash" || fox.is_empty() {
        return false;
    }
    let Some(command) = plain_input(input) else { return false };
    let Some(cwd) = canonical_cwd(cwd) else { return false };
    let company = canonical(company);
    read_all().iter().any(|rule| rule.connector.is_empty() && rule.tool.is_empty() && rule.company == company && rule.fox == fox && rule.cwd == cwd && rule.command == command)
}

/// Whether `server` can be a connector rule's: letters, digits, `-` and `_`, with no `__` and no
/// `_` at either end, so `mcp__<server>__<tool>` splits only one way.
fn server_name(server: &str) -> bool {
    !server.is_empty()
        && server.len() <= 64
        && server.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        && !server.contains("__")
        && !server.starts_with('_')
        && !server.ends_with('_')
}

/// The server of an MCP tool as the agent names it: `sume` for `mcp__sume__generate_image`. None
/// for anything else, and for a name that could be read as another server's
/// (`mcp__a__b__c`, `mcp__a___b`).
pub fn mcp_server(tool: &str) -> Option<&str> {
    let (server, name) = tool.strip_prefix("mcp__")?.split_once("__")?;
    let name_ok = !name.is_empty() && !name.contains("__") && !name.starts_with('_') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    (server_name(server) && name_ok).then_some(server)
}

/// A connector an MCP call goes to, as the session was handed it, when Always allow can be
/// offered for it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorAsk {
    /// The server, as the tools name it: `sume`.
    pub server: String,
    /// Its name, as you know it: "Sume".
    pub name: String,
    /// What the session was handed for it ([`crate::worker::LaunchServer::print`]).
    pub print: String,
    /// The bot's access through it then: only `write` can have a rule.
    pub level: String,
    /// What it reaches, in a line: its URL, or its command.
    pub shown: String,
}

/// The connector session `session` of `company` calls with `tool`, when its calls can be always
/// allowed: one Loomfox handed the session itself ([`crate::dispatch::launch_servers`]), in a
/// session that loads no servers of your own setup, with full access (read-only and Ask first
/// connectors keep asking). None otherwise.
pub fn launch_connector(session: &Path, company: &Path, tool: &str) -> Option<ConnectorAsk> {
    let server = mcp_server(tool)?;
    let launched = crate::dispatch::launch_servers(session, company)?.into_iter().find(|launched| launched.id == server)?;
    (launched.level == "write" && !launched.print.is_empty())
        .then(|| ConnectorAsk { server: server.to_string(), name: launched.name, print: launched.print, level: launched.level, shown: launched.shown })
}

/// The bot's access through connector `server` as its settings say now.
fn level_now(company: &Path, fox: &str, server: &str) -> Option<&'static str> {
    crate::worker::worker_connectors(company, fox).into_iter().find(|(connector, _)| connector.id == server).map(|(_, level)| level)
}

/// Lets `fox` in `company` call every tool of connector `ask.server` from now on, as session
/// `session` was handed it. Refused unless the session was handed exactly that (`ask`, as the
/// request was filed) with full access. Whether it is new.
pub fn add_connector_rule(company: &Path, fox: &str, session: &Path, ask: &ConnectorAsk) -> Result<bool, String> {
    let launched = launch_connector(session, company, &format!("mcp__{}__tool", ask.server));
    if fox.is_empty() || launched.as_ref() != Some(ask) || level_now(company, fox, &ask.server) != Some("write") {
        return Err("This connector isn't the one the bot was started with, so it can't be always allowed. Allow it once or deny it.".into());
    }
    let company = canonical(company);
    edit(|all| {
        if all.iter().any(|rule| rule.company == company && rule.fox == fox && rule.connector == ask.server && rule.server == ask.print && rule.level == ask.level) {
            return (false, false);
        }
        // One for another setup of it goes: this one replaces it.
        all.retain(|rule| !(rule.company == company && rule.fox == fox && rule.connector == ask.server));
        all.push(CommandRule {
            company,
            fox: fox.to_string(),
            cwd: String::new(),
            command: String::new(),
            added: crate::time::now(),
            connector: ask.server.clone(),
            server: ask.print.clone(),
            level: ask.level.clone(),
            tool: String::new(),
        });
        (true, true)
    })
}

/// Takes back `fox`'s connector rule for `server`: its calls ask again. Whether there was one.
pub fn remove_connector_rule(company: &Path, fox: &str, server: &str) -> Result<bool, String> {
    let company = canonical(company);
    edit(|all| {
        let before = all.len();
        all.retain(|rule| !(rule.company == company && rule.fox == fox && !rule.connector.is_empty() && rule.connector == server));
        let gone = all.len() != before;
        (gone, gone)
    })
}

/// Whether a connector rule lets `fox` in `company` call `tool` unasked in session `session`:
/// the session was handed that connector exactly as it was when you allowed it, with full
/// access then and now.
pub fn covers_connector(company: &Path, fox: &str, session: &Path, tool: &str) -> bool {
    let Some(ask) = launch_connector(session, company, tool) else { return false };
    if level_now(company, fox, &ask.server) != Some("write") {
        return false;
    }
    let company = canonical(company);
    read_all().iter().any(|rule| rule.company == company && rule.fox == fox && rule.connector == ask.server && rule.server == ask.print && rule.level == ask.level)
}

/// The tools that change files: a rule for one is for one folder, the one Loomfox started the
/// run in, and covers only files inside it ([`file_inside`]).
pub const FILE_TOOLS: &[&str] = &["Edit", "MultiEdit", "Write", "NotebookEdit"];

/// The tool a tool rule can be kept for: a web search or fetch, or one of [`FILE_TOOLS`]. None
/// for anything else: every other tool asks each time.
pub fn rule_tool(tool: &str) -> Option<&str> {
    (matches!(tool, "WebSearch" | "WebFetch") || FILE_TOOLS.contains(&tool)).then_some(tool)
}

/// Lets `fox` in `company` make every `tool` call from now on: a web search or fetch anywhere,
/// a file change only inside `folder` (needed for [`FILE_TOOLS`]). Whether it is new.
pub fn add_tool_rule(company: &Path, fox: &str, tool: &str, folder: Option<&Path>) -> Result<bool, String> {
    let Some(tool) = rule_tool(tool) else { return Err("This tool can't be always allowed. Allow it once or deny it.".into()) };
    if fox.is_empty() {
        return Err("Always allow needs the bot.".into());
    }
    let cwd = match (FILE_TOOLS.contains(&tool), folder) {
        (false, _) => String::new(),
        (true, Some(folder)) => canonical_cwd(&folder.to_string_lossy()).ok_or("Always allow for file changes needs the folder the bot was started in.")?,
        (true, None) => return Err("Always allow for file changes needs the folder the bot was started in.".into()),
    };
    let company = canonical(company);
    edit(|all| {
        if all.iter().any(|rule| rule.company == company && rule.fox == fox && rule.tool == tool && rule.cwd == cwd) {
            return (false, false);
        }
        all.push(CommandRule {
            company,
            fox: fox.to_string(),
            cwd,
            command: String::new(),
            added: crate::time::now(),
            connector: String::new(),
            server: String::new(),
            level: String::new(),
            tool: tool.to_string(),
        });
        (true, true)
    })
}

/// Takes back `fox`'s rule for `tool` (in `folder`, for a file tool). Whether there was one.
pub fn remove_tool_rule(company: &Path, fox: &str, tool: &str, folder: &str) -> Result<bool, String> {
    let company = canonical(company);
    edit(|all| {
        let before = all.len();
        all.retain(|rule| !(rule.company == company && rule.fox == fox && !rule.tool.is_empty() && rule.tool == tool && rule.cwd == folder));
        let gone = all.len() != before;
        (gone, gone)
    })
}

/// Names inside a project that set up an agent, its hooks, an editor or git: a file change
/// there always asks, whatever rule there is ([`kept_out`]).
const KEPT_OUT: &[&str] = &[
    ".git", ".gitmodules", ".gitattributes", ".github", ".claude", ".mcp.json", "mcp.json", ".codex", ".agents", ".agent", ".cursor", ".cursorrules", ".cursorignore", ".windsurf",
    ".windsurfrules", ".gemini", ".geminiignore", ".clinerules", ".cline", ".roo", ".roorules", ".roomodes", ".continue", ".goosehints", ".goose", ".junie", ".kiro", ".amazonq", ".opencode",
    "opencode.json", "opencode.jsonc", ".qwen", ".crush", "crush.json", ".augment", ".kilocode", ".trae", ".factory", ".devin", ".openhands", ".aiderignore", ".vscode", ".idea", ".zed",
    ".fleet", ".devcontainer", ".husky", ".envrc", ".loomfox", ".pre-commit-config.yaml",
];

/// The starts of instruction files agents read by themselves, whatever follows before `.md`:
/// CLAUDE.md, CLAUDE.local.md, AGENTS.override.md, GEMINI.md, copilot-instructions.md.
const KEPT_OUT_NOTES: &[&str] = &["claude", "agent", "gemini", "copilot", "codex", "cursor", "windsurf", "cline", "warp", "qwen", "crush", "opencode", "conventions"];

/// Whether one part of a path under the run's folder is somewhere a file change must always
/// ask: a name that sets up an agent, its hooks, an editor or git ([`KEPT_OUT`]), an agent's
/// instruction file ([`KEPT_OUT_NOTES`]), anything `.aider…`, or any name not plain ASCII
/// (another spelling of one of those is then never told apart).
fn kept_out(part: &str) -> bool {
    if !part.is_ascii() || windows_alias(part) {
        return true;
    }
    let name = part.to_ascii_lowercase();
    let notes = [".md", ".mdc", ".markdown", ".txt"].iter().any(|end| name.ends_with(end)) && KEPT_OUT_NOTES.iter().any(|start| name.starts_with(start) || name.starts_with(&format!(".{start}")));
    let hooks = ["lefthook", ".lefthook", ".aider"].iter().any(|start| name.starts_with(start));
    KEPT_OUT.contains(&name.as_str()) || notes || hooks
}

/// A name Windows may read as another one: ending in a dot or a space (dropped there), with a
/// colon (a stream of another file), or a short name (`CLAUDE~1.MD`).
fn windows_alias(part: &str) -> bool {
    let short = part.as_bytes().windows(2).any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit());
    part.ends_with('.') || part.ends_with(' ') || part.contains(':') || short
}

/// Resolves `path` as the file system does: the file itself when it is there, else its nearest
/// folder that is, with the rest of the path under it. None when any part is there in some form
/// but can't be resolved (a dangling link, a loop, no permission).
fn resolve(path: &Path) -> Option<PathBuf> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => path.canonicalize().ok(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(resolve(path.parent()?)?.join(path.file_name()?)),
        Err(_) => None,
    }
}

/// Whether the file `tool`'s call changes is inside `dir`, as the file system resolves it, and
/// nowhere an agent, its hooks, an editor or git is set up, nor Loomfox's own state. It reads
/// only the field that tool uses (`notebook_path` for NotebookEdit, `file_path` otherwise);
/// with the other one there too, no.
pub fn file_inside(tool: &str, input: &serde_json::Value, dir: &Path) -> bool {
    let (key, other) = if tool == "NotebookEdit" { ("notebook_path", "file_path") } else { ("file_path", "notebook_path") };
    if !FILE_TOOLS.contains(&tool) || input.get(other).is_some() {
        return false;
    }
    let Some(path) = input.get(key).and_then(|value| value.as_str()) else { return false };
    let path = Path::new(path);
    if !path.is_absolute() || path.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
        return false;
    }
    let (Some(resolved), Ok(dir)) = (resolve(path), dir.canonicalize()) else { return false };
    let Ok(inside) = resolved.strip_prefix(&dir) else { return false };
    if inside.as_os_str().is_empty() {
        return false;
    }
    let refused = inside.components().any(|part| part.as_os_str().to_str().is_none_or(kept_out));
    let state = crate::git::state_file("x").and_then(|file| file.parent()?.canonicalize().ok());
    !refused && !state.is_some_and(|state| resolved.starts_with(state))
}

/// Whether a tool rule lets `fox` in `company` make this `tool` call unasked, in a run Loomfox
/// started in `run_dir`: a file change only by a rule for that folder, to a file inside it.
pub fn covers_tool_call(company: &Path, fox: &str, tool: &str, input: &serde_json::Value, run_dir: Option<&Path>) -> bool {
    let Some(tool) = rule_tool(tool) else { return false };
    let cwd = if FILE_TOOLS.contains(&tool) {
        let Some(dir) = run_dir.filter(|dir| file_inside(tool, input, dir)) else { return false };
        let Some(cwd) = canonical_cwd(&dir.to_string_lossy()) else { return false };
        cwd
    } else {
        String::new()
    };
    let company = canonical(company);
    read_all().iter().any(|rule| rule.company == company && rule.fox == fox && rule.tool == tool && rule.cwd == cwd)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn new_company() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("co");
        std::fs::create_dir_all(path.join("projects/forge")).unwrap();
        std::fs::create_dir_all(path.join("projects/other")).unwrap();
        (dir, path)
    }

    fn isolate() {
        crate::git::use_trust_file_on_this_thread(tempfile::tempdir().unwrap().keep().join("trusted-repos.toml"));
    }

    fn bash(command: &str) -> serde_json::Value {
        json!({ "command": command })
    }

    fn forge(company: &Path) -> String {
        company.join("projects/forge").to_string_lossy().into_owned()
    }

    /// A state folder of its own, used on this thread: its trust file.
    fn own_state() -> PathBuf {
        let trust = tempfile::tempdir().unwrap().keep().join("trusted-repos.toml");
        crate::git::use_trust_file_on_this_thread(trust.clone());
        trust
    }

    /// `first` reads the rules, then waits while `second` runs from start to end (or until it has
    /// waited a moment, when it can't get in), then writes. Both use the state folder of `trust`,
    /// as every process of one Loomfox does.
    fn meet(trust: &Path, first: impl FnOnce() + Send + 'static, second: impl FnOnce() + Send + 'static) {
        let (read, was_read) = std::sync::mpsc::channel::<()>();
        let (go, may_go) = std::sync::mpsc::channel::<()>();
        let (one, two) = (trust.to_path_buf(), trust.to_path_buf());
        let first = std::thread::spawn(move || {
            crate::git::use_trust_file_on_this_thread(one);
            let mut once = Some((read, may_go));
            AFTER_READ.with_borrow_mut(|then| {
                *then = Some(Box::new(move || {
                    if let Some((read, may_go)) = once.take() {
                        read.send(()).unwrap();
                        may_go.recv().unwrap();
                    }
                }));
            });
            first();
        });
        was_read.recv().unwrap();
        let second = std::thread::spawn(move || {
            crate::git::use_trust_file_on_this_thread(two);
            second();
        });
        // Long enough for the second to have written, or to be waiting for the first.
        std::thread::sleep(std::time::Duration::from_millis(300));
        go.send(()).unwrap();
        first.join().unwrap();
        second.join().unwrap();
    }

    fn commands(company: &Path) -> Vec<String> {
        rules(company).into_iter().map(|rule| rule.command).collect()
    }

    #[test]
    fn two_companies_allowing_at_once_both_keep_their_rule() {
        let trust = own_state();
        let ((_one, north), (_two, south)) = (new_company(), new_company());
        let (a, b) = (north.clone(), south.clone());
        meet(&trust, move || assert!(add_rule(&a, "nadia", &forge(&a), "date -u").unwrap()), move || assert!(add_rule(&b, "reed", &forge(&b), "uname -a").unwrap()));
        assert_eq!(commands(&north), ["date -u"]);
        assert_eq!(commands(&south), ["uname -a"]);
    }

    #[test]
    fn a_rule_taken_back_while_another_is_added_stays_gone() {
        let trust = own_state();
        let (_dir, company) = new_company();
        add_rule(&company, "nadia", &forge(&company), "date -u").unwrap();
        let cwd = rules(&company)[0].cwd.clone();
        let (a, b) = (company.clone(), company.clone());
        meet(&trust, move || assert!(add_rule(&a, "nadia", &forge(&a), "pwd").unwrap()), move || assert!(remove_rule(&b, "nadia", &cwd, "date -u").unwrap()));
        assert_eq!(commands(&company), ["pwd"]);
    }

    #[test]
    fn a_rule_taken_back_and_one_added_at_the_same_moment_both_end_up_right() {
        let trust = own_state();
        let (_dir, company) = new_company();
        // Taken back while it reads, added meanwhile: the added one stays.
        add_rule(&company, "nadia", &forge(&company), "date -u").unwrap();
        let (a, b) = (company.clone(), company.clone());
        meet(&trust, move || assert!(take_back(&a, "nadia", &forge(&a), "date -u").unwrap()), move || assert!(add_rule(&b, "nadia", &forge(&b), "pwd").unwrap()));
        assert_eq!(commands(&company), ["pwd"]);
        // Added while it reads, taken back meanwhile: the taken one stays gone.
        let (a, b) = (company.clone(), company.clone());
        meet(&trust, move || assert!(add_rule(&a, "nadia", &forge(&a), "uname -a").unwrap()), move || assert!(take_back(&b, "nadia", &forge(&b), "pwd").unwrap()));
        assert_eq!(commands(&company), ["uname -a"]);
    }

    #[test]
    fn only_a_plain_read_only_program_can_have_a_rule() {
        for plain in ["date -u", "date +%Y-%m-%d", "ls -la", "du -sh", "df -h", "stat -x", "uname -a", "pwd", "whoami", "id -u", "echo hello there", "  date -u  "] {
            assert!(simple_command(plain).is_some(), "{plain:?}");
        }
        // Exactly the name: on a Mac's disk `Cat` or `DATE` would run the same program.
        for cased in ["DATE -u", "Ls", "Date", "PWD"] {
            assert_eq!(simple_command(cased), None, "{cased:?}");
        }
        // Nothing that names a path: any of them can be a link out of the folder.
        for path in [
            "cat README.md",
            "head -n 5 notes",
            "tail -f log",
            "wc -l src/main.rs",
            "ls -la src/",
            "ls src",
            "ls ..",
            "ls -L",
            "du -sh secrets",
            "du -L",
            "du --dereference",
            "stat link",
            "stat -L",
            "df /",
            "date -f dates",
            "date -r file",
            "echo ../x",
            "echo /etc/passwd",
            "id root",
        ] {
            assert_eq!(simple_command(path), None, "{path:?}");
        }
        assert_eq!(simple_command("  date -u "), Some("date -u"));
        for tricky in [
            "date; rm -rf ~",
            "date && rm -rf ~",
            "date || rm -rf ~",
            "date | sh",
            "date `rm -rf ~`",
            "date $(rm -rf ~)",
            "echo $HOME",
            "date > /etc/x",
            "cat < /etc/passwd",
            "date\nrm -rf ~",
            "date\trm",
            "ls *",
            "ls ~",
            "echo 'a'",
            "git log #x",
            "date\u{2028}rm",
            "dat\u{200b}e",
            "FOO=bar date",
            "./date",
            "/bin/date",
            "sh -c date",
            "env date",
            "python3 x.py",
            "find . -delete",
            // Not on the list: they run project code or other programs.
            "cargo test",
            "cargo build --release",
            "npm run build",
            "make",
            "git status",
            "git log --oneline",
            "git diff",
            "sort -o out in",
            "dates",
            "date2",
            "",
        ] {
            assert_eq!(simple_command(tricky), None, "{tricky:?}");
        }
    }

    #[test]
    fn a_call_with_any_other_input_key_cant_have_a_rule() {
        assert_eq!(plain_input(&json!({"command": "date -u", "description": "Show the date", "timeout": 5000})), Some("date -u"));
        assert_eq!(plain_input(&json!({"command": "date -u", "dangerouslyDisableSandbox": false})), Some("date -u"));
        for input in [
            json!({"command": "date -u", "dangerouslyDisableSandbox": true}),
            json!({"command": "date -u", "dangerouslyDisableSandbox": "false"}),
            json!({"command": "date -u", "run_in_background": true}),
            json!({"command": "date -u", "anything": 1}),
            json!({"cmd": "date -u"}),
            json!("date -u"),
        ] {
            assert_eq!(plain_input(&input), None, "{input}");
            assert!(!can_always("Bash", &input), "{input}");
        }
        assert!(!can_always("Edit", &bash("date -u")), "only Bash");
        assert_eq!(extra_fields(&json!({"command": "date -u", "description": "d"})), "");
        assert_eq!(extra_fields(&json!({"command": "date -u", "dangerouslyDisableSandbox": true})), r#"{"dangerouslyDisableSandbox":true}"#);
    }

    #[test]
    fn an_exact_match_in_its_folder_allows_and_anything_else_asks() {
        isolate();
        let (_dir, company) = new_company();
        let cwd = forge(&company);
        add_rule(&company, "mira", &cwd, "date -u").unwrap();
        assert!(covers(&company, "mira", &cwd, "Bash", &bash("date -u")));
        assert!(covers(&company, "mira", &format!("{cwd}/../forge"), "Bash", &bash("date -u")), "the same folder, resolved");
        assert!(covers(&company, "mira", &cwd, "Bash", &bash(" date -u ")), "spaces at the ends are the one normalization");
        for other in ["date", "date -u -R", "date  -u", "date -u\n", "date -u; rm -rf ~", "Date -u"] {
            assert!(!covers(&company, "mira", &cwd, "Bash", &bash(other)), "{other:?}");
        }
        assert!(!covers(&company, "mira", &cwd, "Bash", &json!({"command": "date -u", "dangerouslyDisableSandbox": true})));
        assert!(!covers(&company, "mira", &cwd, "Edit", &bash("date -u")), "another tool");
        // Another folder, a missing one, or none: asks.
        for elsewhere in [company.join("projects/other").to_string_lossy().into_owned(), company.to_string_lossy().into_owned(), format!("{cwd}/gone"), String::new()] {
            assert!(!covers(&company, "mira", &elsewhere, "Bash", &bash("date -u")), "{elsewhere}");
        }
        assert!(add_rule(&company, "mira", &cwd, "date -u && rm -rf ~").is_err(), "never stored");
        assert!(add_rule(&company, "mira", &cwd, "cargo test").is_err(), "not read-only");
        assert!(add_rule(&company, "mira", "", "date -u").is_err(), "needs its folder");
        add_rule(&company, "mira", &cwd, "date -u").unwrap();
        assert_eq!(rules(&company).len(), 1, "no duplicate");
        assert_eq!(rules(&company)[0].cwd, Path::new(&cwd).canonicalize().unwrap().to_string_lossy());
    }

    #[test]
    fn a_removed_rule_asks_again() {
        isolate();
        let (_dir, company) = new_company();
        let cwd = forge(&company);
        add_rule(&company, "mira", &cwd, "date -u").unwrap();
        let stored = rules(&company).remove(0).cwd;
        assert!(remove_rule(&company, "mira", &stored, "date -u").unwrap());
        assert!(!covers(&company, "mira", &cwd, "Bash", &bash("date -u")));
        assert!(!remove_rule(&company, "mira", &stored, "date -u").unwrap());
        assert!(rules(&company).is_empty());
    }

    #[test]
    fn a_fired_bots_rules_go() {
        isolate();
        let (_dir, company) = new_company();
        let cwd = forge(&company);
        add_rule(&company, "mira", &cwd, "date -u").unwrap();
        add_rule(&company, "mira", &cwd, "uname -a").unwrap();
        add_rule(&company, "nadia", &cwd, "date -u").unwrap();
        drop_rules(&company, "mira").unwrap();
        assert!(!covers(&company, "mira", &cwd, "Bash", &bash("date -u")));
        assert!(!covers(&company, "mira", &cwd, "Bash", &bash("uname -a")));
        assert!(covers(&company, "nadia", &cwd, "Bash", &bash("date -u")), "another bot keeps its own");
        drop_rules(&company, "mira").unwrap();
    }

    #[test]
    fn one_bots_rule_covers_no_other_bot_or_company() {
        isolate();
        let (_dir, company) = new_company();
        let (_other_dir, other) = new_company();
        let cwd = forge(&company);
        add_rule(&company, "mira", &cwd, "date -u").unwrap();
        assert!(!covers(&company, "nadia", &cwd, "Bash", &bash("date -u")));
        assert!(!covers(&company, "", &cwd, "Bash", &bash("date -u")));
        assert!(!covers(&other, "mira", &cwd, "Bash", &bash("date -u")));
        assert!(rules(&other).is_empty());
    }

    #[test]
    fn a_rule_file_in_a_folder_a_bot_can_write_is_ignored() {
        isolate();
        let (_dir, company) = new_company();
        let cwd = Path::new(&forge(&company)).canonicalize().unwrap().to_string_lossy().into_owned();
        let rule = |command: &str, cwd: &str| CommandRule { company: canonical(&company), fox: "mira".into(), cwd: cwd.into(), command: command.into(), added: String::new(), connector: String::new(), server: String::new(), level: String::new(), tool: String::new() };
        let planted = serde_json::to_string(&[rule("date -u", &cwd)]).unwrap();
        for folder in [company.clone(), company.join("projects/forge"), company.join(".claude")] {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("command-rules.json"), &planted).unwrap();
        }
        assert!(!covers(&company, "mira", &cwd, "Bash", &bash("date -u")));
        assert!(rules(&company).is_empty());
        // Nor a link planted where Loomfox keeps its own: only a regular file is read.
        let file = rules_file().unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(company.join("command-rules.json"), &file).unwrap();
            assert!(!covers(&company, "mira", &cwd, "Bash", &bash("date -u")));
            std::fs::remove_file(&file).unwrap();
        }
        // Rules from before (no folder, or a command no longer allowed) cover nothing and are
        // not listed.
        let old = serde_json::to_string(&[rule("date -u", ""), rule("cargo test", &cwd), rule("date; rm -rf ~", &cwd)]).unwrap();
        std::fs::write(&file, old).unwrap();
        for command in ["date -u", "cargo test", "date; rm -rf ~"] {
            assert!(!covers(&company, "mira", &cwd, "Bash", &bash(command)), "{command}");
        }
        assert!(rules(&company).is_empty());
    }

    /// A company whose bot nadia has the connector `sume`, and session `s.jsonl` Loomfox started
    /// with it handed as `print`, at `level`.
    fn with_sume(company: &Path, level: &str, print: &str) -> PathBuf {
        use crate::fox::{NewFox, create_fox};
        use crate::worker::{Connector, LaunchServer, add_connector, set_access_level, set_connector};
        if crate::worker::settings(company, "nadia").is_err() {
            std::fs::create_dir_all(company.join("foxes")).unwrap();
            std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
            create_fox(company, &NewFox { id: "nadia".into(), name: "Nadia".into(), ..NewFox::default() }).unwrap();
            add_connector(company, Connector { id: "sume".into(), name: "Sume".into(), url: "https://mcp.sume.example".into(), ..Connector::default() }).unwrap();
            set_connector(company, "nadia", "sume", true).unwrap();
        }
        set_access_level(company, "nadia", "sume", level).unwrap();
        let session = company.join("s.jsonl");
        let server = LaunchServer { id: "sume".into(), name: "Sume".into(), level: level.into(), print: print.into(), shown: "https://mcp.sume.example".into() };
        crate::dispatch::record_launch_servers(&session, company, &[server], false, None).unwrap();
        session
    }

    fn sume(session: &Path, company: &Path) -> ConnectorAsk {
        launch_connector(session, company, "mcp__sume__generate_image").unwrap()
    }

    #[test]
    fn an_mcp_tools_server_is_read_only_one_way() {
        assert_eq!(mcp_server("mcp__sume__generate_image"), Some("sume"));
        assert_eq!(mcp_server("mcp__google-drive__search"), Some("google-drive"));
        assert_eq!(mcp_server("mcp__my_server__list"), Some("my_server"));
        for odd in ["Bash", "mcp__sume", "mcp__sume__", "mcp____tool", "mcp__a__b__c", "mcp__a___b", "mcp___a__b", "mcp__a b__c", "mcp__a/b__c", "mcp__a__b c", "MCP__sume__x", "mcp__sume_x"] {
            assert_eq!(mcp_server(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_connector_rule_covers_every_tool_of_that_connector_for_that_bot_only() {
        isolate();
        let (_dir, company) = new_company();
        let session = with_sume(&company, "write", "p1");
        let ask = sume(&session, &company);
        assert_eq!((ask.name.as_str(), ask.shown.as_str()), ("Sume", "https://mcp.sume.example"));
        assert!(!covers_connector(&company, "nadia", &session, "mcp__sume__generate_image"), "nothing until you allow it");
        assert!(add_connector_rule(&company, "nadia", &session, &ask).unwrap());
        assert!(!add_connector_rule(&company, "nadia", &session, &ask).unwrap(), "once");
        for tool in ["mcp__sume__generate_image", "mcp__sume__estimate_image_cost", "mcp__sume__models_explore"] {
            assert!(covers_connector(&company, "nadia", &session, tool), "{tool}");
        }
        // No other connector, tool, bot, company or session Loomfox kept nothing of.
        assert!(!covers_connector(&company, "nadia", &session, "mcp__other__x"));
        assert!(!covers_connector(&company, "nadia", &session, "Bash"));
        assert!(!covers_connector(&company, "mira", &session, "mcp__sume__generate_image"));
        assert!(!covers_connector(&company, "nadia", &company.join("other.jsonl"), "mcp__sume__generate_image"));
        let (_other_dir, other) = new_company();
        with_sume(&other, "write", "p1");
        assert!(!covers_connector(&other, "nadia", &session, "mcp__sume__generate_image"));
        assert!(!covers(&company, "nadia", &forge(&company), "Bash", &bash("date -u")), "nor a shell command");
        let listed = rules(&company);
        assert_eq!((listed.len(), listed[0].connector.as_str(), listed[0].level.as_str()), (1, "sume", "write"));
        assert!(remove_connector_rule(&company, "nadia", "sume").unwrap());
        assert!(!covers_connector(&company, "nadia", &session, "mcp__sume__generate_image"));
    }

    #[test]
    fn a_connector_rule_holds_only_for_the_setup_the_bot_was_started_with() {
        isolate();
        let (_dir, company) = new_company();
        let session = with_sume(&company, "write", "p1");
        let ask = sume(&session, &company);
        // A press for a setup other than the one the session was handed: refused.
        let other = ConnectorAsk { print: "p2".into(), ..ask.clone() };
        assert!(add_connector_rule(&company, "nadia", &session, &other).is_err());
        assert!(add_connector_rule(&company, "mira", &session, &ask).is_err());
        // Nothing in the company folder makes a rule: one written there is not read.
        let forged = serde_json::json!([{ "company": canonical(&company), "fox": "nadia", "connector": "sume", "server": "p1", "level": "write" }]);
        std::fs::write(company.join("command-rules.json"), forged.to_string()).unwrap();
        assert!(!covers_connector(&company, "nadia", &session, "mcp__sume__generate_image"));
        add_connector_rule(&company, "nadia", &session, &ask).unwrap();
        assert!(covers_connector(&company, "nadia", &session, "mcp__sume__generate_image"));
        // A session handed another setup of it asks again, whatever the company folder says now.
        let next = with_sume(&company, "write", "p2");
        assert!(!covers_connector(&company, "nadia", &next, "mcp__sume__generate_image"));
        // One that may load servers of your own setup: none.
        crate::dispatch::record_launch_servers(&session, &company, &[crate::worker::LaunchServer { id: "sume".into(), name: "Sume".into(), level: "write".into(), print: "p1".into(), shown: String::new() }], true, None).unwrap();
        assert!(launch_connector(&session, &company, "mcp__sume__x").is_none());
        assert!(!covers_connector(&company, "nadia", &session, "mcp__sume__generate_image"));
        // Fired: its rules go.
        drop_rules(&company, "nadia").unwrap();
        assert!(rules(&company).is_empty());
    }

    #[test]
    fn read_only_and_ask_first_connectors_keep_asking() {
        isolate();
        let (_dir, company) = new_company();
        for level in ["read", "ask"] {
            let session = with_sume(&company, level, "p1");
            assert!(launch_connector(&session, &company, "mcp__sume__generate_image").is_none(), "{level}: not offered");
        }
        // Allowed at full access, then the bot is set to read only: it stops matching.
        let session = with_sume(&company, "write", "p1");
        add_connector_rule(&company, "nadia", &session, &sume(&session, &company)).unwrap();
        assert!(covers_connector(&company, "nadia", &session, "mcp__sume__generate_image"));
        crate::worker::set_access_level(&company, "nadia", "sume", "read").unwrap();
        assert!(!covers_connector(&company, "nadia", &session, "mcp__sume__generate_image"));
        let read = with_sume(&company, "read", "p1");
        assert!(!covers_connector(&company, "nadia", &read, "mcp__sume__generate_image"));
    }

    #[test]
    fn a_tool_rule_covers_that_tool_for_that_bot_only() {
        isolate();
        let (_dir, company) = new_company();
        for odd in ["Bash", "Monitor", "PowerShell", "ExitPlanMode", "AskUserQuestion", "Task", "Read", "Glob", "mcp__sume__x", "", "Web Fetch", "a/b"] {
            assert_eq!(rule_tool(odd), None, "{odd:?}");
            assert!(add_tool_rule(&company, "nadia", odd, None).is_err(), "{odd:?}");
        }
        let web = serde_json::json!({"url": "https://example.com"});
        assert!(add_tool_rule(&company, "nadia", "WebFetch", None).unwrap());
        assert!(!add_tool_rule(&company, "nadia", "WebFetch", None).unwrap());
        assert!(covers_tool_call(&company, "nadia", "WebFetch", &web, None));
        assert!(!covers_tool_call(&company, "nadia", "WebSearch", &web, None) && !covers_tool_call(&company, "mira", "WebFetch", &web, None));
        assert!(!covers(&company, "nadia", &forge(&company), "Bash", &bash("date -u")));
        assert!(remove_tool_rule(&company, "nadia", "WebFetch", "").unwrap());
        assert!(!covers_tool_call(&company, "nadia", "WebFetch", &web, None));
        // A rule written for any other tool counts for nothing.
        let forged = serde_json::json!([{ "company": canonical(&company), "fox": "nadia", "tool": "Task" }]);
        std::fs::write(rules_file().unwrap(), forged.to_string()).unwrap();
        assert!(rules(&company).is_empty());
    }

    /// An edit rule is for the folder the bot was started in, and only files inside it that
    /// set up nothing.
    #[test]
    fn an_edit_rule_holds_only_inside_its_folder() {
        isolate();
        let (dir, company) = new_company();
        let run = company.join("projects/forge");
        std::fs::create_dir_all(run.join("src")).unwrap();
        assert!(add_tool_rule(&company, "nadia", "Edit", None).is_err(), "no folder");
        assert!(add_tool_rule(&company, "nadia", "Edit", Some(&run)).unwrap());
        let edit = |path: &Path| serde_json::json!({"file_path": path.to_string_lossy(), "old_string": "a", "new_string": "b"});
        assert!(covers_tool_call(&company, "nadia", "Edit", &edit(&run.join("src/a.rs")), Some(&run)));
        assert!(covers_tool_call(&company, "nadia", "Edit", &edit(&run.join("new/b.rs")), Some(&run)), "a file not there yet");
        assert!(!covers_tool_call(&company, "nadia", "Write", &edit(&run.join("src/a.rs")), Some(&run)), "another tool");
        assert!(!covers_tool_call(&company, "nadia", "Edit", &edit(&run.join("src/a.rs")), None), "no folder Loomfox started it in");
        let other = company.join("projects/other");
        std::fs::create_dir_all(&other).unwrap();
        assert!(!covers_tool_call(&company, "nadia", "Edit", &edit(&other.join("a.rs")), Some(&other)), "another run's folder");
        for outside in [company.join("command-rules.json"), run.join("../../x"), PathBuf::from("relative.rs"), run.clone()] {
            assert!(!covers_tool_call(&company, "nadia", "Edit", &edit(&outside), Some(&run)), "{outside:?}");
        }
        for kept in [".git/hooks/pre-commit", ".GIT/config", ".claude/settings.json", ".Claude/hooks.json", ".mcp.json", "sub/.MCP.json", ".codex/config.toml", ".vscode/tasks.json", ".idea/x.xml", "CLAUDE.md", ".github/workflows/ci.yml"] {
            assert!(!covers_tool_call(&company, "nadia", "Edit", &edit(&run.join(kept)), Some(&run)), "{kept}");
        }
        for kept in [
            "CLAUDE.local.md", "docs/claude-notes.md", "AGENTS.override.md", "agents.md", "AGENT.md", "GEMINI.md", "gemini-extra.md", ".github/copilot-instructions.md", "copilot-instructions.md",
            "CONVENTIONS.md", ".cursor/rules/a.mdc", ".windsurfrules", ".clinerules", ".roo/rules.md", ".continue/config.json", ".goosehints", ".aider.conf.yml", "opencode.json",
            ".junie/guidelines.md", ".kiro/steering/a.md", ".amazonq/rules/a.md", "lefthook.yml", ".pre-commit-config.yaml", "sub/dir/Claude.Local.MD",
            "lefthook-local.yml", ".lefthook.yml", "lefthook.toml", ".config/lefthook.yml", "Lefthook.YML",
            // Windows spellings of another name: a trailing dot or space, a stream, a short name.
            "CLAUDE.md.", "CLAUDE.md ", ".git./config", "src/a.rs:stream", "CLAUDE~1.MD", "docs/NOTES~2.MD",
        ] {
            assert!(!covers_tool_call(&company, "nadia", "Edit", &edit(&run.join(kept)), Some(&run)), "{kept}");
        }
        assert!(covers_tool_call(&company, "nadia", "Edit", &edit(&run.join("docs/notes.md")), Some(&run)), "an ordinary note");
        // Any name not plain ASCII asks: a look-alike of a kept-out name can't slip by.
        for odd in ["\u{0130}DEA/x.xml", ".c\u{006C}\u{0338}aude/x", "ＣＬＡＵＤＥ.md", ".git\u{200B}/config", "src/caf\u{e9}.rs"] {
            assert!(!covers_tool_call(&company, "nadia", "Edit", &edit(&run.join(odd)), Some(&run)), "{odd:?}");
        }
        // Both path fields, or the other tool's: asks.
        let both = serde_json::json!({"file_path": run.join("a.rs").to_string_lossy(), "notebook_path": run.join("b.ipynb").to_string_lossy()});
        assert!(!file_inside("Edit", &both, &run) && !file_inside("NotebookEdit", &both, &run));
        assert!(!file_inside("NotebookEdit", &edit(&run.join("a.ipynb")), &run), "a notebook edit reads notebook_path");
        assert!(file_inside("NotebookEdit", &serde_json::json!({"notebook_path": run.join("a.ipynb").to_string_lossy()}), &run));
        // Links: one out of the folder, and one that leads nowhere.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path(), run.join("out")).unwrap();
            assert!(!covers_tool_call(&company, "nadia", "Edit", &edit(&run.join("out/a.rs")), Some(&run)), "a link out");
            std::os::unix::fs::symlink(run.join("gone"), run.join("dangling")).unwrap();
            assert!(!covers_tool_call(&company, "nadia", "Write", &edit(&run.join("dangling")), Some(&run)), "a dangling link");
            assert!(!covers_tool_call(&company, "nadia", "Edit", &edit(&run.join("dangling")), Some(&run)));
        }
        // Loomfox's own state, wherever it is.
        let state = rules_file().unwrap().parent().unwrap().to_path_buf();
        assert!(!file_inside("Edit", &edit(&state.join("command-rules.json")), &state));
        assert!(remove_tool_rule(&company, "nadia", "Edit", &canonical_cwd(&run.to_string_lossy()).unwrap()).unwrap());
        assert!(!covers_tool_call(&company, "nadia", "Edit", &edit(&run.join("src/a.rs")), Some(&run)));
    }
}
