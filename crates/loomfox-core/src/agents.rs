//! `globes/{account}/agents.toml`: which agent CLIs the "+" menu offers.
//!
//! The built-in agents (Claude Code, Codex, Gemini CLI, ...) need no entry. An entry whose `id`
//! is a built-in's only switches it on or off; any other `id` is a custom agent with its own
//! `name`, `command` and `args`. A missing file means "built-ins, all on".
//!
//! ```toml
//! [[agent]]
//! id = "gemini"
//! enabled = false
//!
//! [[agent]]
//! id = "my-agent"
//! name = "My agent"
//! command = "my-agent"
//! args = ["--fast"]
//! enabled = true
//! ```

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentsFile {
    #[serde(default, rename = "agent", skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<AgentEntry>,
    /// `[ollama]`: where bots that run on Ollama send their work (Settings › Agents). Only this
    /// file, which only your own Settings writes, names it: never a bot's folder or a template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ollama: Option<OllamaSettings>,
}

/// `[ollama]` in `agents.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OllamaSettings {
    /// The server's address (`http://127.0.0.1:11434` when absent): http or https only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    /// The model workers on this agent run when they have none of their own (`codex` only, so
    /// far: its interactive CLI can't skip the user's config, whose model may not start).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

fn enabled_by_default() -> bool {
    true
}

impl AgentsFile {
    /// The file for a globe folder.
    pub fn path(globe: &Path) -> PathBuf {
        globe.join("agents.toml")
    }

    /// Reads `path`. A missing file is the default; a broken one is an error with the parser's
    /// message, so the caller can show it instead of overwriting the file.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|error| error.to_string())?;
        std::fs::write(path, text).map_err(|error| format!("{}: {error}", path.display()))
    }

    pub fn entry(&self, id: &str) -> Option<&AgentEntry> {
        self.agents.iter().find(|entry| entry.id == id)
    }

    /// Whether the agent `id` is on. Agents without an entry are.
    pub fn enabled(&self, id: &str) -> bool {
        self.entry(id).is_none_or(|entry| entry.enabled)
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        match self.agents.iter_mut().find(|entry| entry.id == id) {
            Some(entry) => entry.enabled = enabled,
            None => self.agents.push(AgentEntry {
                id: id.to_string(),
                name: None,
                command: None,
                args: Vec::new(),
                enabled,
                model: None,
            }),
        }
    }

    /// The model workers on `id` run when they have none of their own.
    pub fn worker_model(&self, id: &str) -> Option<String> {
        self.entry(id).and_then(|entry| entry.model.clone()).map(|model| model.trim().to_string()).filter(|model| !model.is_empty())
    }

    /// Sets (or with an empty `model`, clears) [`Self::worker_model`].
    pub fn set_worker_model(&mut self, id: &str, model: &str) {
        let model = Some(model.trim().to_string()).filter(|model| !model.is_empty());
        match self.agents.iter_mut().find(|entry| entry.id == id) {
            Some(entry) => entry.model = model,
            None if model.is_some() => self.agents.push(AgentEntry {
                id: id.to_string(),
                name: None,
                command: None,
                args: Vec::new(),
                enabled: true,
                model,
            }),
            None => {},
        }
    }

    /// The Ollama host set in Settings › Agents, as written (None: the default).
    pub fn ollama_host(&self) -> Option<String> {
        self.ollama.as_ref().and_then(|ollama| ollama.host.clone()).map(|host| host.trim().to_string()).filter(|host| !host.is_empty())
    }

    /// Sets (or with an empty `host`, clears) [`Self::ollama_host`]. A host that isn't a plain
    /// http(s) address is refused ([`crate::ollama::check_host`]).
    pub fn set_ollama_host(&mut self, host: &str) -> Result<(), String> {
        let host = match host.trim() {
            "" => None,
            host => Some(crate::ollama::check_host(host)?),
        };
        self.ollama = host.map(|host| OllamaSettings { host: Some(host) });
        Ok(())
    }

    /// Adds or replaces the entry with the same id.
    pub fn upsert(&mut self, entry: AgentEntry) {
        match self.agents.iter_mut().find(|existing| existing.id == entry.id) {
            Some(existing) => *existing = entry,
            None => self.agents.push(entry),
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.agents.retain(|entry| entry.id != id);
    }
}

/// What an agent CLI can be handed, and how: the catalog fills one per built-in agent from that
/// CLI's own flags, and every launch, one-shot call and page reads it instead of the agent's id.
/// A custom agent from `agents.toml` gets [`Caps::default`]: no flags, its worker's
/// instructions said with its first prompt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    /// The flag that picks a model (`--model`, `-m`). None: the model can't be set from Loomfox.
    pub model_flag: Option<&'static str>,
    /// Models the bot page offers, as (value, label); `""` is the agent's own default. Empty with
    /// a [`Self::model_flag`]: the model is typed in.
    pub models: &'static [(&'static str, &'static str)],
    /// How the agent is told its effort or reasoning level, and the levels it accepts (low to
    /// high). Only what its own `--help` or docs say; none for an agent with no such setting.
    pub effort: Effort,
    pub efforts: &'static [&'static str],
    /// When a worker has no model of its own, `agents.toml`'s model for this agent (Settings ›
    /// Agents). For Codex, whose interactive CLI always reads the user's config.
    pub globe_model: bool,
    pub instructions: Instructions,
    pub mcp: Mcp,
    /// The worker's skills load as a Claude Code plugin (`--plugin-dir`). Otherwise they are
    /// listed in its instructions, by path.
    pub skills_plugin: bool,
    /// Starts clean (Claude Code's `--setting-sources project,local`, `--strict-mcp-config`,
    /// your permissions carried) unless the worker uses your own setup.
    pub clean_settings: bool,
    /// How a one-shot call (Hire's Generate, the CEO's drafts) is made, if it can be.
    pub one_shot: OneShot,
    /// A one-shot run can be held to reading one folder and nothing else (skills in notes, a
    /// workflow's dry run).
    pub read_only_run: bool,
    /// Its own folder under the home folder, and the variable that moves it.
    pub home: Option<AgentHome>,
    /// The first prompt goes on its command line (`claude "…"`). Otherwise it is typed in once
    /// the agent is up.
    pub prompt_arg: bool,
    /// How a folder Loomfox made is trusted up front, so the agent doesn't ask.
    pub folder_trust: FolderTrust,
    /// How it picks up a conversation by its id again: what a session cut off with the host
    /// is started with in its place.
    pub resume: Resume,
    /// The flag that sets the conversation's id at launch (Claude Code's `--session-id
    /// <uuid>`), so it is known before it is needed. None: the id is the one the agent reports
    /// (Codex's `thread-id`), if it reports one.
    pub session_id_flag: Option<&'static str>,
    /// Whether its bots may run on a local Ollama model instead of the agent's own cloud, and
    /// how it is pointed there ([`crate::ollama`]). Every other agent hides the option.
    pub ollama: Ollama,
    /// Its own slash commands that can be typed into its session from the bot's chat, as
    /// (name without the `/`, what it does). Only those its docs list, and none that ends,
    /// replaces or moves the session (exit, clear, resume, fork, cd and the like).
    pub commands: &'static [(&'static str, &'static str)],
    /// What of those signs it in to an MCP server, without the `/`: Claude Code's `mcp` (pick
    /// the server there), Codex's `mcp login {server}` (the server named in it).
    pub mcp_sign_in: Option<&'static str>,
}

/// The command `name` (without the `/`) of an agent with `caps`, and what it does.
pub fn command(caps: &Caps, name: &str) -> Option<(&'static str, &'static str)> {
    caps.commands.iter().copied().find(|(command, _)| *command == name)
}

/// What to type to sign an agent with `caps` in to an MCP server, `server` if known: `/mcp`
/// for Claude Code, `/mcp login sume` for Codex. None when it has no such command, or its
/// command needs the server's name and none is known.
pub fn sign_in_command(caps: &Caps, server: Option<&str>) -> Option<String> {
    let template = caps.mcp_sign_in?;
    match (template.contains("{server}"), server) {
        (true, Some(server)) if valid_conversation_id(server) => Some(format!("/{}", template.replace("{server}", server))),
        (true, _) => None,
        (false, _) => Some(format!("/{template}")),
    }
}

/// Whether `text`, an agent's Needs you line or a bot's words, says it waits on a sign-in to an
/// MCP server ("Claude is waiting on the sign-in to an MCP server", "Use /mcp to sign in").
pub fn asks_mcp_sign_in(text: &str) -> bool {
    let text = text.to_lowercase();
    let mcp = text.contains("mcp");
    let sign_in = ["sign in", "sign-in", "signin", "log in", "login", "authenticat"].iter().any(|word| text.contains(word));
    mcp && sign_in
}

/// The one of `servers` (a bot's MCP servers) that `text` names as a whole word, case
/// ignored: the server a sign-in is for. None when it names none, or more than one.
pub fn named_server<'a>(text: &str, servers: &'a [String]) -> Option<&'a str> {
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_')).filter(|word| !word.is_empty()).collect();
    let mut named = servers.iter().filter(|server| !server.is_empty() && words.contains(&server.to_lowercase().as_str()));
    match (named.next(), named.next()) {
        (Some(one), None) => Some(one.as_str()),
        _ => None,
    }
}

/// How an agent is pointed at an Ollama server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ollama {
    /// Claude Code: Ollama's Anthropic-compatible API, through `ANTHROPIC_BASE_URL` and the
    /// model variables ([`crate::ollama::env`]).
    AnthropicEnv,
    /// Codex: a provider of Loomfox's own with the host in it (`-c model_providers.…`), never
    /// `--oss`'s built-in one ([`crate::ollama::provider_args`]).
    CodexOss,
    /// It can't be.
    #[default]
    None,
}

/// How an agent takes its effort level.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Effort {
    /// `{flag} <level>` (Claude Code's `--effort high`).
    Flag(&'static str),
    /// It has no such setting.
    #[default]
    None,
}

/// Whether `id` may go into an agent's argv as a conversation id: a UUID or a short token of
/// `[A-Za-z0-9_-]`, at most 128 characters, never starting with `-` (it would read as a flag).
/// Ids come from session files and agent hook data, so nothing else is passed through.
pub fn valid_conversation_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.starts_with('-') && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// How an agent resumes a conversation by its id. Only what its own `--help` or docs say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Resume {
    /// `{flag} <id>` with its other arguments (Claude Code's `--resume <id>`).
    Flag(&'static str),
    /// A subcommand first, then the id: `codex resume <id>`, its options after.
    Subcommand(&'static str),
    /// It can't: a session cut off with the host starts fresh in its place.
    #[default]
    None,
}

/// How a session's folder is trusted before the agent starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FolderTrust {
    /// Codex's `-c projects={…trust_level = "trusted"…}` ([`crate::worker::codex_trust_args`]).
    CodexConfig,
    /// Claude Code: no per-launch way. A channel folder the user let it work in is recorded in
    /// `~/.claude.json` ([`crate::folder_trust::trust_claude`]); anything else, it asks.
    ClaudeJson,
    /// Nothing passed: the agent asks, or doesn't need to.
    #[default]
    None,
}

/// How a session gets the worker's instructions (soul, instructions, connectors' access, skills).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Instructions {
    /// A flag that appends text to the system prompt (`--append-system-prompt`, Grok's `--rules`).
    AppendFlag(&'static str),
    /// Codex's `-c developer_instructions=…`.
    CodexDeveloper,
    /// No flag: said first, with its first prompt (typed in or passed as an argument).
    #[default]
    FirstPrompt,
}

/// How a session gets the worker's connectors as MCP servers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mcp {
    /// `--mcp-config <file>` with Claude Code's `{"mcpServers": …}`.
    ClaudeConfig,
    /// Codex's `-c mcp_servers.<id>.…` overrides.
    CodexOverrides,
    /// The CLI takes no MCP servers on its command line: its connectors don't reach it.
    #[default]
    None,
}

/// How a one-shot call is made: its arguments, then the prompt on stdin ([`crate::hire::one_shot_call`]).
/// Each is held to the same limits: reading only (and only the files' private copy), no user MCP
/// servers, hooks, extensions or web tools.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OneShot {
    /// `claude -p`.
    Claude,
    /// `codex exec`.
    Codex,
    /// `gemini --approval-mode plan` (`gemini --help`, 0.72.0: "-p, --prompt  Run in
    /// non-interactive (headless) mode… Appended to input on stdin"; "--approval-mode … plan
    /// (read-only mode)").
    Gemini,
    /// A print mode exists, but nothing on its command line holds it to those limits (its user
    /// MCP servers, hooks or web tools can't be turned off), so it makes no one-shot calls.
    Unconfined,
    #[default]
    None,
}

impl OneShot {
    /// Whether it answers one-shot calls.
    pub fn answers(self) -> bool {
        matches!(self, OneShot::Claude | OneShot::Codex | OneShot::Gemini)
    }
}

/// An agent's own folder: `$env` when that is set, else `{home}/{dir}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentHome {
    pub env: &'static str,
    pub dir: &'static str,
}

/// Claude Code's folder: `CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub const CLAUDE_HOME: AgentHome = AgentHome { env: "CLAUDE_CONFIG_DIR", dir: ".claude" };
/// Codex's folder: `CODEX_HOME`, else `~/.codex`.
pub const CODEX_HOME: AgentHome = AgentHome { env: "CODEX_HOME", dir: ".codex" };

impl AgentHome {
    /// The folder for `home`, from this process's environment: the variable when it names an
    /// absolute folder inside `home` (so a test's scratch home never leads to the user's own
    /// files), else `{home}/{dir}`.
    pub fn resolve(&self, home: &Path) -> PathBuf {
        let value = std::env::var_os(self.env).map(PathBuf::from).filter(|dir| dir.starts_with(home));
        self.resolve_with(home, value)
    }

    /// The folder for `home`, given the variable's value as the person's shell sets it: that
    /// folder when it is absolute, else `{home}/{dir}`.
    pub fn resolve_with(&self, home: &Path, value: Option<PathBuf>) -> PathBuf {
        match value {
            Some(dir) if dir.is_absolute() => dir,
            _ => home.join(self.dir),
        }
    }
}

/// Claude Code's folder under `home`.
pub fn claude_home(home: &Path) -> PathBuf {
    CLAUDE_HOME.resolve(home)
}

/// Codex's folder under `home`.
pub fn codex_home(home: &Path) -> PathBuf {
    CODEX_HOME.resolve(home)
}

/// The models your Codex setup names, read-only from `config.toml` in Codex's folder under
/// `home` (`CODEX_HOME`, else `~/.codex`): its `model` and each profile's, in file order. Codex
/// publishes no model list of its own, so these and its default are what a picker can offer.
pub fn codex_models(home: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(codex_home(home).join("config.toml")) else { return Vec::new() };
    let Ok(config) = text.parse::<toml::Table>() else { return Vec::new() };
    let model = |table: &toml::Table| table.get("model").and_then(|model| model.as_str()).map(str::trim).filter(|model| !model.is_empty()).map(String::from);
    let mut models: Vec<String> = model(&config).into_iter().collect();
    if let Some(profiles) = config.get("profiles").and_then(|profiles| profiles.as_table()) {
        models.extend(profiles.values().filter_map(|profile| profile.as_table()).filter_map(model));
    }
    let mut seen = Vec::new();
    models.retain(|model| {
        let first = !seen.contains(model);
        seen.push(model.clone());
        first
    });
    models
}

/// Claude Code (and Claude Agent Teams, the same CLI).
pub const CLAUDE: Caps = Caps {
    model_flag: Some("--model"),
    models: &[("", "Default"), ("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")],
    // `claude --help`: "--effort <level>  Effort level for the current session (low, medium, high, xhigh, max)".
    effort: Effort::Flag("--effort"),
    efforts: &["low", "medium", "high", "xhigh", "max"],
    globe_model: false,
    instructions: Instructions::AppendFlag("--append-system-prompt"),
    mcp: Mcp::ClaudeConfig,
    skills_plugin: true,
    clean_settings: true,
    one_shot: OneShot::Claude,
    read_only_run: true,
    home: Some(CLAUDE_HOME),
    prompt_arg: true,
    folder_trust: FolderTrust::ClaudeJson,
    // `claude --help`: "-r, --resume [value]  Resume a conversation by session ID" and
    // "--session-id <uuid>  Use a specific session ID for the conversation".
    resume: Resume::Flag("--resume"),
    session_id_flag: Some("--session-id"),
    ollama: Ollama::AnthropicEnv,
    // https://code.claude.com/docs/en/commands
    commands: &[
        ("mcp", "Manage MCP servers and sign in to them"),
        ("login", "Sign in to your Anthropic account"),
        ("logout", "Sign out of your Anthropic account"),
        ("model", "Switch the model"),
        ("effort", "Set the effort level"),
        ("compact", "Summarize the conversation to free context"),
        ("context", "Show how much context is used"),
        ("cost", "Show the session's cost and usage"),
        ("config", "Open its settings"),
        ("permissions", "Manage allow, ask and deny rules"),
        ("memory", "Edit its memory files"),
        ("hooks", "Show its hooks"),
        ("plugin", "Manage plugins and marketplaces"),
        ("reload-plugins", "Load plugins you just installed"),
        ("agents", "Show how to manage its subagents"),
        ("skills", "List its skills"),
        ("notifications", "List its notices, such as an MCP sign-in needed"),
        ("help", "Show help and its commands"),
    ],
    mcp_sign_in: Some("mcp"),
};

/// Codex: `-m`, `-c developer_instructions`, `-c mcp_servers.…`, `codex exec`. Its read-only
/// sandbox can't be held to one folder, so it does no read-only runs.
pub const CODEX: Caps = Caps {
    model_flag: Some("-m"),
    models: &[],
    // `codex exec --help` names `-c model_reasoning_effort` but lists no levels, so none is offered.
    effort: Effort::None,
    efforts: &[],
    globe_model: true,
    instructions: Instructions::CodexDeveloper,
    mcp: Mcp::CodexOverrides,
    skills_plugin: false,
    clean_settings: false,
    one_shot: OneShot::Codex,
    read_only_run: false,
    home: Some(CODEX_HOME),
    prompt_arg: true,
    folder_trust: FolderTrust::CodexConfig,
    // `codex resume --help`: "Resume a previous interactive session" by its id; the id is the
    // `thread-id` its notify payload carries (no flag sets it at launch).
    resume: Resume::Subcommand("resume"),
    session_id_flag: None,
    ollama: Ollama::CodexOss,
    // https://developers.openai.com/codex/cli/slash-commands and its `slash_command.rs`:
    // "list MCP tools; /mcp verbose or /mcp login <name>", "browse plugins" and "use skills to
    // improve how Codex performs specific tasks".
    commands: &[
        ("mcp", "List its MCP tools, or sign in to one"),
        ("model", "Choose the model and reasoning effort"),
        ("permissions", "Set what it may do without asking"),
        ("status", "Show the session's settings and token use"),
        ("compact", "Summarize the chat to free tokens"),
        ("diff", "Show the Git diff"),
        ("review", "Review the working tree"),
        ("init", "Write an AGENTS.md"),
        ("plugins", "Browse plugins"),
        ("skills", "Browse and use skills"),
        ("logout", "Sign out of Codex"),
    ],
    mcp_sign_in: Some("mcp login {server}"),
};

/// Gemini CLI (`gemini --help`, 0.72.0): `-m, --model`. No system-prompt or MCP flag (servers
/// only through `gemini mcp` and its settings files), so its instructions come with the first
/// prompt, as Paperclip's gemini adapter does.
pub const GEMINI: Caps = Caps { model_flag: Some("-m"), one_shot: OneShot::Gemini, ..NONE };

/// Cursor Agent (`cursor-agent --help`, 2026.01.23): `--model`. No system-prompt or MCP flag
/// (servers only through `cursor-agent mcp`), so the first prompt, as Paperclip's cursor adapter.
/// `--resume [chatId]` resumes a chat; no flag sets its id, so one cut off starts fresh.
/// It has a print mode (`-p, --print`, "Has access to all tools, including write and bash"),
/// but no flag turns off its MCP servers, hooks or web search: [`OneShot::Unconfined`].
pub const CURSOR: Caps = Caps { model_flag: Some("--model"), one_shot: OneShot::Unconfined, resume: Resume::Flag("--resume"), ..NONE };

/// Grok (`grok --help`, 1.0.89): `-m, --model` and `--rules` ("Extra rules to append to the
/// system prompt"). No MCP flag (servers only through `grok mcp`).
/// `--resume <id>` resumes a session; no flag sets its id.
pub const GROK: Caps = Caps {
    model_flag: Some("-m"),
    instructions: Instructions::AppendFlag("--rules"),
    // `-p, --single` exists, but no flag turns off its MCP servers, plugins or hooks.
    one_shot: OneShot::Unconfined,
    resume: Resume::Flag("--resume"),
    ..NONE
};

/// Qwen Code (its docs and source): `--resume <id>`, and `--session-id` sets the id at launch.
pub const QWEN: Caps = Caps { resume: Resume::Flag("--resume"), session_id_flag: Some("--session-id"), ..NONE };

/// Devin CLI (`devin --help`): `--resume <id>`; the id is the `session_id` its hooks report.
/// It has a print mode (`-p, --print`), but none of its permission modes (normal, accept-edits,
/// smart, dangerous, autonomous) holds it to reading, so it makes no one-shot calls.
pub const DEVIN: Caps = Caps { one_shot: OneShot::Unconfined, resume: Resume::Flag("--resume"), ..NONE };

/// Factory Droid (its docs): `--resume <id>`; no flag sets its id.
pub const DROID: Caps = Caps { resume: Resume::Flag("--resume"), ..NONE };

/// Nothing known: no flags; instructions with the first prompt.
pub const NONE: Caps = Caps {
    model_flag: None,
    models: &[],
    effort: Effort::None,
    efforts: &[],
    globe_model: false,
    instructions: Instructions::FirstPrompt,
    mcp: Mcp::None,
    skills_plugin: false,
    clean_settings: false,
    one_shot: OneShot::None,
    read_only_run: false,
    home: None,
    prompt_arg: false,
    folder_trust: FolderTrust::None,
    resume: Resume::None,
    session_id_flag: None,
    ollama: Ollama::None,
    commands: &[],
    mcp_sign_in: None,
};

/// Devin cloud (`loomfox devin run "<task>"`): Loomfox's own command, which takes the task as
/// its argument.
pub const DEVIN_CLOUD: Caps = Caps { prompt_arg: true, ..NONE };

/// An id for a custom agent from its name: lowercase letters and digits joined by `-`.
pub fn agent_id(name: &str) -> String {
    let mut id = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            id.push(ch.to_ascii_lowercase());
        } else if !id.ends_with('-') && !id.is_empty() {
            id.push('-');
        }
    }
    id.trim_end_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn conversation_ids_are_plain_tokens() {
        assert!(super::valid_conversation_id("47ce54bd-0000-4000-8000-000000000001"));
        assert!(super::valid_conversation_id("thread_1-a"));
        assert!(super::valid_conversation_id(&"a".repeat(128)));
        assert!(!super::valid_conversation_id(&"a".repeat(129)));
        for bad in ["", "-r", "--resume", "a b", "a;b", "a&&b", "$(id)", "`id`", "a'b", "a\"b", "a/b", "a=b", "a\nb", "ü"] {
            assert!(!super::valid_conversation_id(bad), "{bad:?}");
        }
    }

    use super::*;

    /// Codex's models come from your config, read-only: its model and its profiles', once each.
    #[test]
    fn codex_models_come_from_its_config() {
        let home = tempfile::tempdir().unwrap();
        assert!(codex_models(home.path()).is_empty());
        std::fs::create_dir_all(home.path().join(".codex")).unwrap();
        std::fs::write(
            home.path().join(".codex/config.toml"),
            "model = \"gpt-5-codex\"\n[profiles.fast]\nmodel = \"gpt-5-mini\"\n[profiles.same]\nmodel = \"gpt-5-codex\"\n[profiles.none]\napproval_policy = \"never\"\n",
        )
        .unwrap();
        assert_eq!(codex_models(home.path()), ["gpt-5-codex", "gpt-5-mini"]);
        std::fs::write(home.path().join(".codex/config.toml"), "not toml [").unwrap();
        assert!(codex_models(home.path()).is_empty());
    }

    #[test]
    fn agents_file_loads_defaults_round_trips_and_rejects_broken() {
        let dir = tempfile::tempdir().unwrap();
        let path = AgentsFile::path(dir.path());
        assert_eq!(AgentsFile::load(&path).unwrap(), AgentsFile::default());
        assert!(AgentsFile::default().enabled("claude"));

        let mut file = AgentsFile::default();
        file.set_enabled("gemini", false);
        file.upsert(AgentEntry {
            id: "my-agent".into(),
            name: Some("My agent".into()),
            command: Some("my-agent".into()),
            args: vec!["--fast".into()],
            enabled: true,
            model: None,
        });
        file.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[[agent]]"), "{text}");
        let loaded = AgentsFile::load(&path).unwrap();
        assert_eq!(loaded, file);
        assert!(!loaded.enabled("gemini"));
        assert!(loaded.enabled("codex"));

        // Hand-written: only an id, enabled left out.
        std::fs::write(&path, "[[agent]]\nid = \"amp\"\n").unwrap();
        assert!(AgentsFile::load(&path).unwrap().enabled("amp"));

        let mut loaded = loaded;
        loaded.set_enabled("gemini", true);
        loaded.remove("my-agent");
        assert_eq!(loaded.agents.len(), 1);

        // Broken TOML is an error.
        std::fs::write(&path, "[[agent]\n").unwrap();
        assert!(AgentsFile::load(&path).is_err());
    }

    #[test]
    fn agent_homes_follow_their_variable() {
        let home = Path::new("/home/me");
        assert_eq!(CLAUDE_HOME.resolve_with(home, None), Path::new("/home/me/.claude"));
        // An absolute path on every platform ("/data/codex" has no drive letter on Windows).
        let data = std::env::temp_dir().join("codex");
        assert_eq!(CODEX_HOME.resolve_with(home, Some(data.clone())), data);
        assert_eq!(CODEX_HOME.resolve_with(home, Some("relative".into())), Path::new("/home/me/.codex"));
    }

    #[test]
    fn ids_from_names() {
        assert_eq!(agent_id("My Agent!"), "my-agent");
        assert_eq!(agent_id("  Local LLM 2 "), "local-llm-2");
    }

    /// Each agent's own commands, from its docs: Claude Code's (its Agent Teams mode too) sign in
    /// to MCP servers with `/mcp`; Codex's with `/mcp login <server>`, so only once the server is
    /// known; an agent with none known has none.
    #[test]
    fn each_agent_has_its_own_commands_and_sign_in() {
        assert_eq!(command(&CLAUDE, "mcp").map(|(name, _)| name), Some("mcp"));
        assert!(command(&CLAUDE, "login").is_some() && command(&CODEX, "login").is_none());
        assert!(command(&CODEX, "mcp").is_some() && command(&CODEX, "status").is_some());
        assert!(["plugin", "agents", "skills"].iter().all(|name| command(&CLAUDE, name).is_some()), "plugins, subagents and skills");
        assert!(command(&CODEX, "plugins").is_some() && command(&CODEX, "skills").is_some() && command(&CODEX, "plugin").is_none());
        assert!(command(&CLAUDE, "reload-plugins").is_some() && command(&CODEX, "reload-plugins").is_none(), "what /plugin install asks for next");
        for (caps, gone) in [(&CLAUDE, ["exit", "clear", "resume"]), (&CODEX, ["quit", "new", "resume"])] {
            assert!(gone.iter().all(|name| command(caps, name).is_none()), "nothing that ends or swaps the session");
        }
        assert!(NONE.commands.is_empty() && GEMINI.commands.is_empty());
        assert_eq!(sign_in_command(&CLAUDE, None).as_deref(), Some("/mcp"));
        assert_eq!(sign_in_command(&CLAUDE, Some("sume")).as_deref(), Some("/mcp"), "picked in its own list");
        assert_eq!(sign_in_command(&CODEX, Some("sume")).as_deref(), Some("/mcp login sume"));
        assert_eq!(sign_in_command(&CODEX, None), None);
        assert_eq!(sign_in_command(&CODEX, Some("a b; rm")), None, "only a plain name goes in");
        assert_eq!(sign_in_command(&GEMINI, None), None);
    }

    #[test]
    fn an_mcp_sign_in_is_told_and_its_server_named_only_from_the_bots_own() {
        assert!(asks_mcp_sign_in("Claude is waiting on the sign-in to an MCP server"));
        assert!(asks_mcp_sign_in("This sign-in isn't asked for again in this session. Use /mcp to sign in."));
        assert!(asks_mcp_sign_in("The sume MCP server needs authentication"));
        assert!(!asks_mcp_sign_in("Claude needs your permission to use Bash"));
        assert!(!asks_mcp_sign_in("Sign in to GitHub first"));
        let servers = vec!["sume".to_string(), "linear".to_string()];
        assert_eq!(named_server("Use /mcp to sign in to Sume.", &servers), Some("sume"));
        assert_eq!(named_server("Use /mcp to sign in to notion", &servers), None, "not one of the bot's");
        assert_eq!(named_server("sume and linear both need it", &servers), None, "two: neither");
        assert_eq!(named_server("resumed", &servers), None, "a whole word only");
    }
}
