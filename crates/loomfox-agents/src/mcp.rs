//! The MCP servers your own agents (Claude Code and Codex) can use, as their own settings and
//! command lines say. Loomfox reads the settings files to find the servers, asks
//! `claude mcp list` how each one is doing, and changes them only through the agents' own
//! commands (`claude mcp add`, `remove`, `login`, `logout`; `codex mcp add`), each one a click
//! of yours. It never writes the files itself.
//!
//! Where the servers are:
//! - `~/.claude.json`: `mcpServers` (user scope, every project) and `projects["<folder>"].mcpServers`
//!   (local scope, that folder only).
//! - A project's `.mcp.json` (project scope, shared in the repo).
//! - Plugins: each installed plugin's `.mcp.json` (`~/.claude/plugins/installed_plugins.json`).
//! - Codex: `[mcp_servers.<name>]` in `~/.codex/config.toml` (`CODEX_HOME` moves it).
//! - claude.ai connectors aren't in any file: `claude mcp list` names them (`claude.ai Notion`).
//!
//! What `claude mcp list` prints, a line per server:
//! `notion: https://mcp.notion.com/mcp (HTTP) - ! Needs authentication`. The name runs to the
//! first `": "` (a plugin's is `plugin:vercel:vercel`), the status follows the last `" - "`, and
//! the status is read by its words, not its mark.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

/// The agents whose servers are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    /// Its id in the agent catalog (and its program's name).
    pub fn id(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
        }
    }
}

/// Where a server is set up, which decides who can change it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Every project (`claude mcp add -s user`; Codex's servers are all like this).
    User,
    /// One folder (`-s local`, kept under that folder in `~/.claude.json`).
    Local(PathBuf),
    /// A project's `.mcp.json`.
    Project(PathBuf),
    /// A plugin brought it, by the plugin's name.
    Plugin(String),
    /// A connector of your claude.ai account.
    ClaudeAi,
}

impl Scope {
    /// The `-s` value `claude mcp add` and `remove` take, for the scopes they handle.
    pub fn flag(&self) -> Option<&'static str> {
        match self {
            Scope::User => Some("user"),
            Scope::Local(_) => Some("local"),
            Scope::Project(_) => Some("project"),
            Scope::Plugin(_) | Scope::ClaudeAi => None,
        }
    }

    /// Whether Loomfox may change or remove it: plugins and claude.ai keep their own.
    pub fn editable(&self) -> bool {
        self.flag().is_some()
    }

    /// The folder a local or project server belongs to.
    pub fn folder(&self) -> Option<&Path> {
        match self {
            Scope::Local(folder) | Scope::Project(folder) => Some(folder),
            _ => None,
        }
    }
}

/// What `claude mcp list` said of a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connected,
    /// It wants you to sign in (`claude mcp login`).
    NeedsAuth,
    /// It didn't start, or couldn't be reached.
    Failed,
    /// A project's server you haven't approved yet.
    Pending,
    /// Not started: the folder isn't trusted, or it is turned off here.
    NotChecked,
    /// Not asked yet, or the command didn't answer.
    Unknown,
}

impl Status {
    /// Read from the words after a line's last `" - "`, whatever mark leads them.
    pub fn parse(text: &str) -> Status {
        let lower = text.to_lowercase();
        if lower.contains("needs auth") || lower.contains("authenticat") && !lower.contains("authenticated") {
            Status::NeedsAuth
        } else if lower.contains("failed") || lower.contains("error") {
            Status::Failed
        } else if lower.contains("pending") {
            Status::Pending
        } else if lower.contains("not checked") || lower.contains("disabled") {
            Status::NotChecked
        } else if lower.contains("connected") {
            Status::Connected
        } else {
            Status::Unknown
        }
    }

    /// It needs something from you.
    pub fn needs_you(&self) -> bool {
        matches!(self, Status::NeedsAuth | Status::Failed)
    }
}

/// How a server is reached.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Transport {
    /// `http`, `sse` or `stdio`.
    pub kind: String,
    pub url: String,
    pub command: String,
    pub args: Vec<String>,
    /// The environment a local server is started with (names to values, as configured).
    pub env: BTreeMap<String, String>,
    /// Headers for a remote one, `Name: value`.
    pub headers: Vec<String>,
}

impl Transport {
    pub fn is_remote(&self) -> bool {
        !self.url.is_empty()
    }

    /// The URL, or the command line.
    pub fn target(&self) -> String {
        if self.is_remote() {
            return self.url.clone();
        }
        std::iter::once(&self.command).chain(&self.args).map(|word| quote(word)).collect::<Vec<_>>().join(" ")
    }

    /// The URL's host, for the row's line ("api.elevenlabs.io").
    pub fn host(&self) -> Option<String> {
        url::Url::parse(&self.url).ok().and_then(|url| url.host_str().map(str::to_string))
    }
}

/// One server, as Loomfox lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    /// Its name as the agent knows it (`notion`, `claude.ai Notion`, `plugin:vercel:vercel`).
    pub name: String,
    pub scope: Scope,
    pub transport: Transport,
    /// The agents that have it.
    pub agents: Vec<Agent>,
    pub status: Status,
}

impl Server {
    /// The name people see: a claude.ai connector without its prefix, a plugin's by its plugin,
    /// a plain lower-case name with a capital.
    pub fn display(&self) -> String {
        let bare = if let Some(rest) = self.name.strip_prefix("claude.ai ") {
            return rest.to_string();
        } else if let Some(rest) = self.name.strip_prefix("plugin:") {
            rest.split(':').next_back().unwrap_or(rest).to_string()
        } else {
            self.name.clone()
        };
        // A server the connectors list knows goes by its name there ("GitHub").
        match loomfox_core::worker::entry_for(&self.connector()) {
            Some(entry) if entry.id.eq_ignore_ascii_case(&bare) => entry.name.clone(),
            _ => pretty(&bare),
        }
    }

    /// The same server as a bots' connector (Settings › Connectors › Bots), named as shown.
    pub fn connector(&self) -> loomfox_core::worker::Connector {
        let bare = self.name.strip_prefix("claude.ai ").unwrap_or(&self.name);
        let bare = bare.strip_prefix("plugin:").map(|rest| rest.rsplit(':').next().unwrap_or(rest)).unwrap_or(bare);
        loomfox_core::worker::Connector {
            id: slug(bare),
            name: pretty(bare),
            command: self.transport.command.clone(),
            args: self.transport.args.clone(),
            url: self.transport.url.clone(),
            ..loomfox_core::worker::Connector::default()
        }
    }

    /// Whether Claude Code has it.
    pub fn in_claude(&self) -> bool {
        self.agents.contains(&Agent::Claude)
    }

    pub fn in_codex(&self) -> bool {
        self.agents.contains(&Agent::Codex)
    }
}

/// A plain lower-case name with a capital ("context7" is "Context7"); one with a dash, an
/// underscore or a capital is kept as it is ("forge-db").
pub fn pretty(name: &str) -> String {
    let plain = name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if !plain {
        return name.to_string();
    }
    let mut chars = name.chars();
    chars.next().map(|first| first.to_ascii_uppercase().to_string() + chars.as_str()).unwrap_or_default()
}

// Reading the settings.

/// `~/.claude.json`, or `$CLAUDE_CONFIG_DIR/.claude.json` when that is set.
pub fn claude_json(home: &Path) -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir).join(".claude.json"),
        None => home.join(".claude.json"),
    }
}

/// `~/.codex/config.toml`, or under `$CODEX_HOME`.
pub fn codex_config(home: &Path) -> PathBuf {
    match std::env::var_os("CODEX_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir).join("config.toml"),
        None => home.join(".codex").join("config.toml"),
    }
}

/// A server entry of a JSON settings file (`{"type":"http","url":…}` or `{"command":…}`).
fn transport_of(entry: &Value) -> Transport {
    let text = |key: &str| entry.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let url = text("url");
    let kind = match text("type") {
        kind if !kind.is_empty() => kind,
        _ if !url.is_empty() => "http".to_string(),
        _ => "stdio".to_string(),
    };
    let args = entry.get("args").and_then(Value::as_array).map(|args| args.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let env = entry
        .get("env")
        .and_then(Value::as_object)
        .map(|env| env.iter().filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_string()))).collect())
        .unwrap_or_default();
    let headers = entry
        .get("headers")
        .and_then(Value::as_object)
        .map(|headers| headers.iter().filter_map(|(key, value)| value.as_str().map(|value| format!("{key}: {value}"))).collect())
        .unwrap_or_default();
    Transport { kind, url, command: text("command"), args, env, headers }
}

/// The servers of a `mcpServers` object.
fn servers_in(object: Option<&Value>, scope: &Scope, agent: Agent) -> Vec<Server> {
    let Some(object) = object.and_then(Value::as_object) else { return Vec::new() };
    object
        .iter()
        .map(|(name, entry)| Server { name: name.clone(), scope: scope.clone(), transport: transport_of(entry), agents: vec![agent], status: Status::Unknown })
        .collect()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Claude Code's servers from `~/.claude.json` (`home`'s): the user's, and every folder's local
/// ones (`folders`: only those folders; None: all of them).
pub fn read_claude_json(path: &Path, folders: Option<&[PathBuf]>) -> Vec<Server> {
    let Some(json) = read_json(path) else { return Vec::new() };
    let mut servers = servers_in(json.get("mcpServers"), &Scope::User, Agent::Claude);
    if let Some(projects) = json.get("projects").and_then(Value::as_object) {
        for (folder, project) in projects {
            let folder = PathBuf::from(folder);
            if folders.is_some_and(|wanted| !wanted.iter().any(|wanted| same_folder(wanted, &folder))) {
                continue;
            }
            servers.extend(servers_in(project.get("mcpServers"), &Scope::Local(folder), Agent::Claude));
        }
    }
    servers
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(a, b)| a == b)
}

/// A project's `.mcp.json` servers (`{"mcpServers": {…}}`).
pub fn read_project_json(folder: &Path) -> Vec<Server> {
    let Some(json) = read_json(&folder.join(".mcp.json")) else { return Vec::new() };
    servers_in(json.get("mcpServers"), &Scope::Project(folder.to_path_buf()), Agent::Claude)
}

/// The servers installed plugins bring: each plugin's `.mcp.json` (with or without its
/// `mcpServers` wrapper), named as `claude mcp list` names them (`plugin:<plugin>:<server>`).
/// Which plugins are turned on or off: `enabledPlugins` (`name@marketplace` → bool) in Claude
/// Code's user settings, the `settings.json` beside its `plugins` folder. An installed plugin it
/// doesn't name is on.
pub fn read_enabled(plugins: &Path) -> HashMap<String, bool> {
    let Some(settings) = plugins.parent().and_then(|dir| read_json(&dir.join("settings.json"))) else { return HashMap::new() };
    settings.get("enabledPlugins").and_then(Value::as_object).map(|all| all.iter().filter_map(|(id, on)| Some((id.clone(), on.as_bool()?))).collect()).unwrap_or_default()
}

/// Whether the installed plugin `id` (`name@marketplace`) is turned on.
pub fn is_enabled(enabled: &HashMap<String, bool>, id: &str) -> bool {
    enabled.get(id).copied().unwrap_or(true)
}

/// The installed plugin called `name` (as `plugin:<name>:<server>` names it): its
/// `name@marketplace`, what `claude plugin enable` / `disable` take (a bare name can be in two
/// marketplaces).
pub fn installed_plugin(home: &Path, name: &str) -> Option<String> {
    let installed = read_json(&home.join(".claude/plugins/installed_plugins.json"))?;
    installed.get("plugins")?.as_object()?.keys().find(|id| id.split('@').next() == Some(name)).cloned()
}

/// `claude plugin enable` / `disable`'s arguments.
pub fn plugin_switch_args(id: &str, on: bool) -> Vec<String> {
    vec!["plugin".into(), if on { "enable" } else { "disable" }.into(), id.to_string()]
}

pub fn read_plugins(home: &Path) -> Vec<Server> {
    let Some(installed) = read_json(&home.join(".claude/plugins/installed_plugins.json")) else { return Vec::new() };
    let Some(plugins) = installed.get("plugins").and_then(Value::as_object) else { return Vec::new() };
    // A plugin turned off brings no servers.
    let enabled = read_enabled(&home.join(".claude/plugins"));
    let mut servers = Vec::new();
    for (key, installs) in plugins {
        if !is_enabled(&enabled, key) {
            continue;
        }
        let plugin = key.split('@').next().unwrap_or(key).to_string();
        let Some(path) = installs.as_array().and_then(|list| list.first()).and_then(|install| install.get("installPath")).and_then(Value::as_str) else {
            continue;
        };
        let Some(json) = read_json(&Path::new(path).join(".mcp.json")) else { continue };
        let object = json.get("mcpServers").unwrap_or(&json);
        for mut server in servers_in(Some(object), &Scope::Plugin(plugin.clone()), Agent::Claude) {
            server.name = format!("plugin:{plugin}:{}", server.name);
            servers.push(server);
        }
    }
    servers
}

/// Codex's servers: `[mcp_servers.<name>]` tables of its `config.toml`.
pub fn read_codex(path: &Path) -> Vec<Server> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let Ok(config) = text.parse::<toml::Table>() else { return Vec::new() };
    let Some(table) = config.get("mcp_servers").and_then(toml::Value::as_table) else { return Vec::new() };
    table
        .iter()
        .filter_map(|(name, entry)| {
            let entry = entry.as_table()?;
            let text = |key: &str| entry.get(key).and_then(toml::Value::as_str).unwrap_or_default().to_string();
            let url = text("url");
            let args = entry.get("args").and_then(toml::Value::as_array).map(|args| args.iter().filter_map(toml::Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            let env = entry
                .get("env")
                .and_then(toml::Value::as_table)
                .map(|env| env.iter().filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_string()))).collect())
                .unwrap_or_default();
            let kind = if url.is_empty() { "stdio" } else { "http" }.to_string();
            let transport = Transport { kind, url, command: text("command"), args, env, headers: Vec::new() };
            Some(Server { name: name.clone(), scope: Scope::User, transport, agents: vec![Agent::Codex], status: Status::Unknown })
        })
        .collect()
}

/// Every server set up for the folder `cwd` (None: in all folders) in Claude Code and Codex,
/// from their files under `home`; one row per name, with each agent that has it.
pub fn read_all(home: &Path, cwd: Option<&Path>) -> Vec<Server> {
    let folders = cwd.map(|cwd| vec![cwd.to_path_buf()]);
    let mut servers = read_claude_json(&claude_json(home), folders.as_deref());
    if let Some(cwd) = cwd {
        servers.extend(read_project_json(cwd));
    }
    servers.extend(read_plugins(home));
    merge(&mut servers, read_codex(&codex_config(home)));
    servers
}

/// Adds `others` to `servers`, as another agent of a server of the same name.
pub fn merge(servers: &mut Vec<Server>, others: Vec<Server>) {
    for other in others {
        match servers.iter_mut().find(|server| server.name.eq_ignore_ascii_case(&other.name)) {
            Some(server) => {
                for agent in other.agents {
                    if !server.agents.contains(&agent) {
                        server.agents.push(agent);
                    }
                }
            },
            None => servers.push(other),
        }
    }
}

// What `claude mcp list` says.

/// One line of `claude mcp list`.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub target: String,
    pub status: Status,
}

/// The servers `claude mcp list` printed; other lines ("Checking MCP server health…") are left.
pub fn parse_list(output: &str) -> Vec<Listed> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (name, rest) = line.split_once(": ")?;
            let (target, status) = rest.rsplit_once(" - ")?;
            if name.is_empty() || name.contains(' ') && !name.starts_with("claude.ai ") {
                return None;
            }
            let target = target.trim().trim_end_matches(" (HTTP)").trim_end_matches(" (SSE)").trim_end_matches(" (stdio)").to_string();
            Some(Listed { name: name.to_string(), target, status: Status::parse(status) })
        })
        .collect()
}

/// `servers` with what `listed` says: each status, and the servers only the command knows
/// (claude.ai connectors, and any file Loomfox doesn't read) added.
pub fn apply_list(servers: &mut Vec<Server>, listed: &[Listed]) {
    for line in listed {
        match servers.iter_mut().find(|server| server.in_claude() && server.name == line.name) {
            Some(server) => server.status = line.status.clone(),
            None => {
                let scope = if line.name.starts_with("claude.ai ") {
                    Scope::ClaudeAi
                } else if let Some(plugin) = line.name.strip_prefix("plugin:").and_then(|rest| rest.split(':').next()) {
                    Scope::Plugin(plugin.to_string())
                } else {
                    Scope::User
                };
                let transport = if line.target.starts_with("http://") || line.target.starts_with("https://") {
                    Transport { kind: "http".into(), url: line.target.clone(), ..Transport::default() }
                } else {
                    let mut words = split_words(&line.target).unwrap_or_default().into_iter();
                    Transport { kind: "stdio".into(), command: words.next().unwrap_or_default(), args: words.collect(), ..Transport::default() }
                };
                let mut server = Server { name: line.name.clone(), scope, transport, agents: vec![Agent::Claude], status: line.status.clone() };
                // A Codex server of the same name is the same one.
                if let Some(ix) = servers.iter().position(|other| !other.in_claude() && other.name.eq_ignore_ascii_case(&line.name)) {
                    let codex = servers.remove(ix);
                    server.agents.extend(codex.agents);
                }
                servers.push(server);
            },
        }
    }
}

// Order.

/// The list's order: first the servers you just added or signed in to that this session can't
/// use yet (`fresh`), then those that need you (sign-in, then stopped), then the rest by name.
pub fn sort(servers: &mut [Server], fresh: &dyn Fn(&Server) -> bool) {
    let rank = |server: &Server| {
        if fresh(server) {
            0
        } else {
            match server.status {
                Status::NeedsAuth => 1,
                Status::Failed => 2,
                _ => 3,
            }
        }
    };
    servers.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.display().to_lowercase().cmp(&b.display().to_lowercase())));
}

/// Whether `server` matches what you typed in Find a server: its name, shown name or address.
pub fn matches(server: &Server, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || server.display().to_lowercase().contains(&query)
        || server.name.to_lowercase().contains(&query)
        || server.transport.target().to_lowercase().contains(&query)
}

// Adding.

/// What Add server adds, from what you typed or pasted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddSpec {
    pub name: String,
    pub transport: Transport,
    /// A scope the pasted line named (`-s user`); the form's Use in decides otherwise.
    pub scope: Option<String>,
}

/// Splits a command line into words as a shell would, for quotes and backslashes only: no
/// variables, globs or anything run.
pub fn split_words(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Err("A quote isn't closed.".into()),
                    }
                }
            },
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\' | '$' | '`')) => word.push(c),
                            Some(c) => {
                                word.push('\\');
                                word.push(c);
                            },
                            None => return Err("A quote isn't closed.".into()),
                        },
                        Some(c) => word.push(c),
                        None => return Err("A quote isn't closed.".into()),
                    }
                }
            },
            '\\' => {
                in_word = true;
                if let Some(c) = chars.next()
                    && c != '\n'
                {
                    word.push(c);
                }
            },
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            },
            c => {
                in_word = true;
                word.push(c);
            },
        }
    }
    if in_word {
        words.push(word);
    }
    Ok(words)
}

/// A name from a URL's host ("https://api.elevenlabs.io/v1/mcp" is "elevenlabs"), or from a
/// command's package ("npx -y @upstash/context7-mcp" is "context7").
pub fn name_from(target: &str) -> String {
    let target = target.trim();
    if let Ok(url) = url::Url::parse(target)
        && let Some(host) = url.host_str()
    {
        let parts: Vec<&str> = host.split('.').filter(|part| !matches!(*part, "www" | "api" | "mcp" | "app")).collect();
        // The registered name: the part before the top-level domain.
        let name = if parts.len() >= 2 { parts[parts.len() - 2] } else { parts.first().copied().unwrap_or(host) };
        return slug(name);
    }
    let words = split_words(target).unwrap_or_default();
    let package = words.iter().rev().find(|word| !word.starts_with('-') && !matches!(word.as_str(), "npx" | "uvx" | "bunx" | "node" | "python" | "python3" | "deno" | "run"));
    let Some(package) = package else { return String::new() };
    let base = package.rsplit('/').next().unwrap_or(package);
    let base = base.split('@').next().unwrap_or(base);
    let base = base.trim_end_matches(".js").trim_end_matches(".py");
    let base = base.strip_suffix("-mcp-server").or_else(|| base.strip_suffix("-mcp")).unwrap_or(base);
    let base = base.strip_prefix("mcp-server-").or_else(|| base.strip_prefix("mcp-")).unwrap_or(base);
    // `@acme/mcp-server`: the package says only what it is, its scope says whose.
    if matches!(base, "" | "server" | "mcp" | "mcp-server")
        && let Some(scope) = package.strip_prefix('@').and_then(|rest| rest.split('/').next())
    {
        return slug(scope);
    }
    slug(base)
}

/// What an edit may keep of a server's secrets when its address changes from `old` to `new`:
/// (headers, environment). Headers stay only when both are remote on the same origin (scheme,
/// host and port; so never across an https→http downgrade); environment only when both are
/// commands with the same program and package. Anything else would hand one server's
/// credentials to another.
pub fn may_keep(old: &Transport, new: &Transport) -> (bool, bool) {
    let headers = old.is_remote() && new.is_remote() && same_origin(&old.url, &new.url);
    let env = !old.is_remote() && !new.is_remote() && old.command == new.command && package(&old.args) == package(&new.args);
    (headers, env)
}

/// Both URLs parse and share scheme, host and port.
fn same_origin(old: &str, new: &str) -> bool {
    let (Ok(old), Ok(new)) = (url::Url::parse(old), url::Url::parse(new)) else { return false };
    old.scheme() == new.scheme() && old.host_str().is_some() && old.host_str() == new.host_str() && old.port_or_known_default() == new.port_or_known_default()
}

/// The package a command runs: its first word that isn't a flag (`-y @acme/mcp` → `@acme/mcp`).
fn package(args: &[String]) -> Option<&str> {
    args.iter().map(String::as_str).find(|arg| !arg.starts_with('-'))
}

/// A header's name (`Authorization: Bearer …` → `Authorization`), for showing what is kept.
pub fn header_name(header: &str) -> &str {
    header.split_once(':').map_or(header, |(name, _)| name).trim()
}

/// A word as a shell (and [`split_words`]) reads it back: quoted when it has spaces or quotes.
fn quote(word: &str) -> String {
    if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:@=+,%".contains(c)) {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn slug(text: &str) -> String {
    text.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' }).collect::<String>().trim_matches('-').to_string()
}

/// What you typed in "URL or command": a URL, a command to run, or a whole `claude mcp add …`
/// line from a server's README (its name, transport, environment, headers and scope kept).
pub fn parse_add(input: &str) -> Result<AddSpec, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Paste a URL or a command.".into());
    }
    let words = split_words(input)?;
    let is_add = words.len() >= 3 && words[0].rsplit('/').next() == Some("claude") && words[1] == "mcp" && words[2] == "add";
    if !is_add {
        if input.starts_with("http://") || input.starts_with("https://") {
            let transport = Transport { kind: "http".into(), url: input.to_string(), ..Transport::default() };
            return Ok(AddSpec { name: name_from(input), transport, scope: None });
        }
        let mut words = words.into_iter();
        let command = words.next().unwrap_or_default();
        let transport = Transport { kind: "stdio".into(), command, args: words.collect(), ..Transport::default() };
        return Ok(AddSpec { name: name_from(input), transport, scope: None });
    }
    let mut spec = AddSpec::default();
    let mut kind = String::new();
    let mut positional: Vec<String> = Vec::new();
    let mut rest = words.into_iter().skip(3).collect::<Vec<_>>().into_iter().peekable();
    while let Some(word) = rest.next() {
        let (flag, inline) = match word.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag.to_string(), Some(value.to_string())),
            _ => (word.clone(), None),
        };
        let value = |rest: &mut std::iter::Peekable<std::vec::IntoIter<String>>| inline.clone().or_else(|| rest.next()).ok_or_else(|| format!("{flag} needs a value."));
        match flag.as_str() {
            "--" => {
                positional.extend(rest.by_ref());
                break;
            },
            "-t" | "--transport" => kind = value(&mut rest)?,
            "-s" | "--scope" => spec.scope = Some(value(&mut rest)?),
            // Variadic in the command: every value up to the next flag.
            "-e" | "--env" | "-H" | "--header" => {
                let env = flag == "-e" || flag == "--env";
                let mut values = vec![value(&mut rest)?];
                while env && rest.peek().is_some_and(|next| !next.starts_with('-') && next.contains('=')) {
                    values.extend(rest.next());
                }
                for value in values {
                    if env {
                        let (key, val) = value.split_once('=').ok_or_else(|| format!("{value} isn't NAME=value."))?;
                        spec.transport.env.insert(key.to_string(), val.to_string());
                    } else {
                        spec.transport.headers.push(value);
                    }
                }
            },
            "--client-id" | "--callback-port" => {
                value(&mut rest)?;
            },
            "--web" | "--client-secret" => {},
            flag if flag.starts_with('-') && positional.len() < 2 => return Err(format!("Loomfox doesn't know {flag}.")),
            _ => positional.push(word),
        }
    }
    let mut positional = positional.into_iter();
    spec.name = positional.next().ok_or("The line has no server name.")?;
    let target = positional.next().ok_or("The line has no URL or command.")?;
    if target.starts_with("http://") || target.starts_with("https://") {
        spec.transport.url = target;
        spec.transport.kind = if kind.is_empty() { "http".into() } else { kind };
    } else {
        spec.transport.command = target;
        spec.transport.args = positional.collect();
        spec.transport.kind = if kind.is_empty() { "stdio".into() } else { kind };
    }
    Ok(spec)
}

/// `claude mcp add`'s arguments for `spec` in `scope` (`user` or `local`). The name goes first,
/// since `-e` takes every word after it.
pub fn claude_add_args(spec: &AddSpec, scope: &str) -> Vec<String> {
    let mut args: Vec<String> = vec!["mcp".into(), "add".into(), spec.name.clone(), "--scope".into(), scope.into()];
    let transport = &spec.transport;
    if transport.is_remote() {
        args.extend(["--transport".into(), if transport.kind == "stdio" { "http".into() } else { transport.kind.clone() }]);
    }
    for (key, value) in &transport.env {
        args.extend(["-e".into(), format!("{key}={value}")]);
    }
    for header in &transport.headers {
        args.extend(["-H".into(), header.clone()]);
    }
    args.push("--".into());
    if transport.is_remote() {
        args.push(transport.url.clone());
    } else {
        args.push(transport.command.clone());
        args.extend(transport.args.iter().cloned());
    }
    args
}

/// A server as Claude Code's own JSON (`claude mcp add-json`): type, then the address or the
/// command with its environment, and headers.
pub fn claude_json_of(transport: &Transport) -> Value {
    let mut entry = serde_json::Map::new();
    if transport.is_remote() {
        entry.insert("type".into(), Value::from(if transport.kind == "stdio" { "http" } else { transport.kind.as_str() }));
        entry.insert("url".into(), Value::from(transport.url.clone()));
        if !transport.headers.is_empty() {
            let headers = transport
                .headers
                .iter()
                .filter_map(|header| header.split_once(':').map(|(name, value)| (name.trim().to_string(), Value::from(value.trim()))))
                .collect::<serde_json::Map<_, _>>();
            entry.insert("headers".into(), Value::Object(headers));
        }
    } else {
        entry.insert("type".into(), Value::from("stdio"));
        entry.insert("command".into(), Value::from(transport.command.clone()));
        entry.insert("args".into(), Value::from(transport.args.clone()));
        if !transport.env.is_empty() {
            entry.insert("env".into(), Value::Object(transport.env.iter().map(|(key, value)| (key.clone(), Value::from(value.clone()))).collect()));
        }
    }
    Value::Object(entry)
}

/// `claude mcp add-json`'s arguments, the JSON coming on stdin (`-`).
pub fn claude_add_json_args(name: &str, scope: &str) -> Vec<String> {
    vec!["mcp".into(), "add-json".into(), "--scope".into(), scope.into(), name.into(), "-".into()]
}

// Importing from other apps.

/// An app whose MCP servers can be brought into an agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum App {
    ClaudeCode,
    Codex,
    Cursor,
    ClaudeDesktop,
    VsCode,
}

impl App {
    pub fn name(self) -> &'static str {
        match self {
            App::ClaudeCode => "Claude Code",
            App::Codex => "Codex",
            App::Cursor => "Cursor",
            App::ClaudeDesktop => "Claude Desktop",
            App::VsCode => "VS Code",
        }
    }
}

/// A server found in another app's settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub app: App,
    pub name: String,
    pub transport: Transport,
}

/// Where the importers look: the agents' own settings and the apps' folders.
#[derive(Clone, Debug)]
pub struct Places {
    pub home: PathBuf,
    /// Desktop apps' settings ([`loomfox_core::platform::app_support`]).
    pub support: PathBuf,
    pub claude_json: PathBuf,
    pub codex_config: PathBuf,
}

impl Places {
    /// This user's, under `home`.
    pub fn of(home: &Path) -> Self {
        Self { home: home.to_path_buf(), support: loomfox_core::platform::app_support(home), claude_json: claude_json(home), codex_config: codex_config(home) }
    }
}

/// Servers in a JSON settings file under `key` (`mcpServers`, or VS Code's `servers`). VS Code
/// entries that ask for an `${input:…}` when they start can't come: no other agent asks.
fn found_in(path: &Path, key: &str, app: App) -> Vec<Found> {
    let Some(json) = read_json(path) else { return Vec::new() };
    let Some(object) = json.get(key).and_then(Value::as_object) else { return Vec::new() };
    object
        .iter()
        .map(|(name, entry)| Found { app, name: name.clone(), transport: transport_of(entry) })
        .filter(|found| !found.transport.url.is_empty() || !found.transport.command.is_empty())
        .filter(|found| {
            let prompts = |text: &str| text.contains("${input:");
            !found.transport.env.values().any(|value| prompts(value)) && !found.transport.headers.iter().any(|header| prompts(header))
        })
        .collect()
}

/// MCP servers other apps on this machine have that `into` doesn't (by name or by address),
/// each once: Codex, Cursor, Claude Desktop and VS Code for Claude Code; Claude Code's own for
/// Codex instead of Codex. Only reads those files. A remote server with headers isn't offered to
/// Codex, which takes no headers on the command line.
pub fn find_imports(places: &Places, into: Agent, have: &[Server]) -> Vec<Found> {
    let (home, support) = (&places.home, &places.support);
    let mut found: Vec<Found> = Vec::new();
    match into {
        Agent::Claude => found.extend(read_codex(&places.codex_config).into_iter().map(|server| Found { app: App::Codex, name: server.name, transport: server.transport })),
        Agent::Codex => found.extend(read_claude_json(&places.claude_json, Some(&[])).into_iter().map(|server| Found { app: App::ClaudeCode, name: server.name, transport: server.transport })),
    }
    found.extend(found_in(&home.join(".cursor/mcp.json"), "mcpServers", App::Cursor));
    found.extend(found_in(&support.join("Claude/claude_desktop_config.json"), "mcpServers", App::ClaudeDesktop));
    found.extend(found_in(&support.join("Code/User/mcp.json"), "servers", App::VsCode));
    let theirs = |found: &Found, server: &Server| server.agents.contains(&into) && (server.name == found.name || server.transport.target() == found.transport.target());
    let mut seen: Vec<String> = Vec::new();
    found.retain(|found| {
        let target = found.transport.target();
        let keep = !have.iter().any(|server| theirs(found, server)) && !seen.contains(&target) && !(into == Agent::Codex && found.transport.is_remote() && !found.transport.headers.is_empty());
        seen.push(target);
        keep
    });
    found
}

/// The arguments (and stdin) that add a found server to `into`, for every project.
pub fn import_args(found: &Found, into: Agent) -> (Vec<String>, Option<String>) {
    match into {
        Agent::Claude => (claude_add_json_args(&found.name, "user"), Some(claude_json_of(&found.transport).to_string())),
        Agent::Codex => {
            let server = Server { name: found.name.clone(), scope: Scope::User, transport: found.transport.clone(), agents: vec![Agent::Codex], status: Status::Unknown };
            (codex_add_args(&server), None)
        },
    }
}

/// `codex mcp add`'s arguments for the same server: `--url` for a remote one, `--env` and the
/// command after `--` for a local one.
pub fn codex_add_args(server: &Server) -> Vec<String> {
    let transport = &server.transport;
    let mut args: Vec<String> = vec!["mcp".into(), "add".into(), codex_name(&server.name)];
    if transport.is_remote() {
        args.extend(["--url".into(), transport.url.clone()]);
        return args;
    }
    for (key, value) in &transport.env {
        args.extend(["--env".into(), format!("{key}={value}")]);
    }
    args.push("--".into());
    args.push(transport.command.clone());
    args.extend(transport.args.iter().cloned());
    args
}

/// A name Codex takes (a TOML key): letters, digits, `-` and `_`.
fn codex_name(name: &str) -> String {
    let bare = name.strip_prefix("claude.ai ").unwrap_or(name);
    let bare = bare.strip_prefix("plugin:").map(|rest| rest.rsplit(':').next().unwrap_or(rest)).unwrap_or(bare);
    slug(bare)
}

/// The spec that adds `server` again (to change where it is used).
pub fn spec_of(server: &Server) -> AddSpec {
    AddSpec { name: server.name.clone(), transport: server.transport.clone(), scope: None }
}

/// `claude mcp remove`'s arguments.
pub fn claude_remove_args(server: &Server) -> Vec<String> {
    let mut args = vec!["mcp".to_string(), "remove".to_string(), server.name.clone()];
    if let Some(scope) = server.scope.flag() {
        args.extend(["--scope".into(), scope.into()]);
    }
    args
}

// Running the agents' commands.

/// What a command printed and how it ended.
#[derive(Clone, Debug, Default)]
pub struct Output {
    /// None: a signal ended it, or it was stopped for taking too long.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }

    /// The last thing it said, for an error line.
    pub fn said(&self) -> String {
        let text = if self.stderr.trim().is_empty() { &self.stdout } else { &self.stderr };
        text.trim().lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("").trim().to_string()
    }
}

/// How long `claude mcp list` may take: it starts each server to check it.
pub const LIST_TIMEOUT: Duration = Duration::from_secs(45);
/// How long an add, remove or sign-out may take.
pub const CHANGE_TIMEOUT: Duration = Duration::from_secs(20);

/// Where `program` (an agent's command) is, on the PATH agents are found on (stub agents first).
pub fn find(program: &str) -> Option<PathBuf> {
    let path = crate::catalog::agent_path();
    std::env::split_paths(&path).find_map(|dir| {
        loomfox_core::platform::executable_names(program).into_iter().map(|name| dir.join(name)).find(|path| loomfox_core::platform::is_executable(path))
    })
}

/// Runs `agent`'s command with `args` in `cwd`, stopped after `timeout` (with everything it
/// started). Off the UI thread: it waits.
pub fn run(agent: Agent, args: &[String], cwd: &Path, timeout: Duration) -> Result<Output, String> {
    run_with(agent, args, None, cwd, timeout)
}

/// [`run`], with `input` written to its stdin (a server's JSON for `claude mcp add-json … -`,
/// so its secrets aren't in the process list).
pub fn run_with(agent: Agent, args: &[String], input: Option<&str>, cwd: &Path, timeout: Duration) -> Result<Output, String> {
    let program = find(agent.id()).ok_or_else(|| format!("{} isn't installed.", agent.name()))?;
    let mut command = loomfox_core::platform::command(&program);
    command
        .args(args)
        .current_dir(cwd)
        .env("PATH", crate::catalog::agent_path())
        .stdin(if input.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    loomfox_core::platform::own_group(&mut command);
    run_command_with(command, input, timeout)
}

/// Runs `command` until it ends or `timeout` passes.
pub fn run_command(command: std::process::Command, timeout: Duration) -> Result<Output, String> {
    run_command_with(command, None, timeout)
}

fn run_command_with(mut command: std::process::Command, input: Option<&str>, timeout: Duration) -> Result<Output, String> {
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let pid = child.id();
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        use std::io::Write;
        // Dropped after: the program sees the end of it.
        let _ = stdin.write_all(input.as_bytes());
    }
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    });
    let err = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    });
    let started = Instant::now();
    let (code, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (status.code(), false),
            Ok(None) if started.elapsed() >= timeout => {
                loomfox_core::platform::kill_group(pid);
                let _ = child.kill();
                let _ = child.wait();
                break (None, true);
            },
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => return Err(error.to_string()),
        }
    };
    // What it started may hold the pipes open: they are read only while it runs.
    if timed_out {
        return Ok(Output { code, stdout: String::new(), stderr: String::new(), timed_out });
    }
    Ok(Output { code, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default(), timed_out })
}

/// Every server for `cwd` with its status: the files, then `claude mcp list` run there (when
/// Claude Code is installed). The list's error, when it didn't answer, comes back beside them.
pub fn load(home: &Path, cwd: Option<&Path>) -> (Vec<Server>, Option<String>) {
    let mut servers = read_all(home, cwd);
    let dir = cwd.map(Path::to_path_buf).unwrap_or_else(|| home.to_path_buf());
    if find(Agent::Claude.id()).is_none() {
        return (servers, None);
    }
    match run(Agent::Claude, &["mcp".into(), "list".into()], &dir, LIST_TIMEOUT) {
        Ok(output) if output.timed_out => (servers, Some("Claude Code took too long to check its servers.".into())),
        Ok(output) => {
            apply_list(&mut servers, &parse_list(&output.stdout));
            let error = (!output.ok() && servers.is_empty()).then(|| output.said());
            (servers, error)
        },
        Err(error) => (servers, Some(error)),
    }
}

// Why a server stopped.

/// What starting a local server by itself said: its last error line, its exit code, and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stopped {
    pub error: String,
    pub code: Option<i32>,
    pub at: u64,
}

/// Starts `server`'s command as Claude Code would (its environment, in `cwd`), and if it ends
/// within `wait` reads why. One still running after `wait` started fine: it is stopped, and
/// None comes back. A remote server's reason is that it couldn't be reached.
pub fn why_stopped(server: &Server, cwd: &Path, wait: Duration) -> Option<Stopped> {
    let transport = &server.transport;
    let at = loomfox_core::time::now_secs();
    if transport.is_remote() {
        return Some(Stopped { error: format!("Couldn't connect to {}.", transport.url), code: None, at });
    }
    let program = std::env::split_paths(&crate::catalog::agent_path())
        .find_map(|dir| loomfox_core::platform::executable_names(&transport.command).into_iter().map(|name| dir.join(name)).find(|path| path.is_file()))
        .unwrap_or_else(|| PathBuf::from(&transport.command));
    let mut command = loomfox_core::platform::command(&program);
    command
        .args(&transport.args)
        .current_dir(cwd)
        .env("PATH", crate::catalog::agent_path())
        .envs(&transport.env)
        // An MCP server reads its requests here: one that is waiting for them has started.
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    loomfox_core::platform::own_group(&mut command);
    let output = match run_command(command, wait) {
        Ok(output) => output,
        Err(error) => return Some(Stopped { error, code: None, at }),
    };
    if output.timed_out {
        return None;
    }
    let error = output.stderr.trim().lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("").trim().to_string();
    let error = if error.is_empty() { format!("{} stopped without saying why.", transport.command) } else { error };
    Some(Stopped { error, code: output.code, at })
}

/// A variable the error says is missing ("DATABASE_URL is not set"), for the line under it.
pub fn missing_variable(error: &str) -> Option<String> {
    let words: Vec<&str> = error.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|word| !word.is_empty()).collect();
    let lower = error.to_lowercase();
    if !(lower.contains("not set") || lower.contains("missing") || lower.contains("undefined") || lower.contains("required")) {
        return None;
    }
    words
        .into_iter()
        .find(|word| word.len() >= 3 && word.contains('_') && word.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
        .map(str::to_string)
}

// Signing in.

/// The first web address in what `claude mcp login` printed: the page it opened, to open again.
pub fn auth_url(output: &str) -> Option<String> {
    let start = output.find("https://")?;
    let url: String = output[start..].chars().take_while(|c| !c.is_whitespace() && !matches!(c, '\u{1b}' | '"' | '\'' | '<' | '>')).collect();
    (url.len() > "https://".len()).then_some(url)
}

/// Whether `claude mcp login` said it signed in.
pub fn signed_in(output: &str) -> bool {
    let lower = output.to_lowercase();
    lower.contains("authenticated with") || lower.contains("successfully authenticated") || lower.contains("authentication successful")
}

// What a session can use.

/// What Loomfox remembers about the servers, in its state folder (`mcp.json`): when each was
/// first seen, when you signed in to each here, and when each session last started or was
/// restarted. A session can use a server only if it was there, and signed in, before then.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Seen {
    /// Server name to the time Loomfox first saw it (0: there before Loomfox looked).
    #[serde(default)]
    pub first: HashMap<String, u64>,
    /// Server name to when you last signed in to it, or added it, from Loomfox.
    #[serde(default)]
    pub changed: HashMap<String, u64>,
    /// Session file to when Loomfox last restarted it.
    #[serde(default)]
    pub restarted: HashMap<String, u64>,
}

impl Seen {
    pub fn path() -> Option<PathBuf> {
        std::env::var_os("LOOMFOX_STATE_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from).or_else(loomfox_core::platform::state_dir).map(|dir| dir.join("mcp.json"))
    }

    pub fn load() -> Seen {
        Seen::path().and_then(|path| serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Seen::path().ok_or("No state folder.")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|error| error.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|error| error.to_string())
    }

    /// Notes the servers in `names` Loomfox hadn't seen, at `now` (at 0 the first time it looks,
    /// so what was there before isn't new). Whether anything changed.
    pub fn note(&mut self, names: &[String], now: u64) -> bool {
        let first_look = self.first.is_empty();
        let mut changed = false;
        for name in names {
            if !self.first.contains_key(name) {
                self.first.insert(name.clone(), if first_look { 0 } else { now });
                changed = true;
            }
        }
        changed
    }

    /// When the session in `file`, started at `started`, last (re)started.
    pub fn session_start(&self, file: &Path, started: u64) -> u64 {
        started.max(self.restarted.get(&file.to_string_lossy().into_owned()).copied().unwrap_or(0))
    }

    /// Whether a session that (re)started at `start` began before `server` was added or signed
    /// in to: it can use the server only after a restart. Only for one it could use now.
    pub fn after_start(&self, server: &Server, start: u64) -> bool {
        if !matches!(server.status, Status::Connected | Status::Unknown) || !server.in_claude() {
            return false;
        }
        let first = self.first.get(&server.name).copied().unwrap_or(0);
        let changed = self.changed.get(&server.name).copied().unwrap_or(0);
        first.max(changed) > start
    }

    /// Whether `server` was added from Loomfox within `within` seconds of `now` and isn't
    /// connected yet: it stays at the top.
    pub fn just_added(&self, server: &Server, now: u64, within: u64) -> bool {
        self.changed.get(&server.name).is_some_and(|at| now.saturating_sub(*at) <= within) && server.status != Status::Connected
    }
}

/// When the session in `file` started: its first record's time.
pub fn session_started(file: &Path) -> Option<u64> {
    let records = crate::session::read(file).ok()?;
    records.first().and_then(|record| loomfox_core::time::parse_rfc3339(&record.ts))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "Checking MCP server health…\n\n\
        context7: npx -y @upstash/context7-mcp - ✓ Connected\n\
        notion: https://mcp.notion.com/mcp (HTTP) - ! Needs authentication\n\
        forge-db: node ./server.js - ✗ Failed to connect\n\
        claude.ai Asana: https://mcp.asana.com/sse - ✔ Connected\n\
        plugin:cloudflare:cloudflare: https://bindings.mcp.cloudflare.com/mcp (HTTP) - ✓ Connected\n\
        shared: node shared.js - ⏸ Pending approval\n\
        local-thing: ./run.sh - Not checked\n";

    #[test]
    fn list_lines_parse_by_their_words() {
        let listed = parse_list(LIST);
        let pairs: Vec<(&str, &str, Status)> = listed.iter().map(|l| (l.name.as_str(), l.target.as_str(), l.status.clone())).collect();
        assert_eq!(
            pairs,
            vec![
                ("context7", "npx -y @upstash/context7-mcp", Status::Connected),
                ("notion", "https://mcp.notion.com/mcp", Status::NeedsAuth),
                ("forge-db", "node ./server.js", Status::Failed),
                ("claude.ai Asana", "https://mcp.asana.com/sse", Status::Connected),
                ("plugin:cloudflare:cloudflare", "https://bindings.mcp.cloudflare.com/mcp", Status::Connected),
                ("shared", "node shared.js", Status::Pending),
                ("local-thing", "./run.sh", Status::NotChecked),
            ]
        );
        assert_eq!(Status::parse("✓ Connected"), Status::Connected);
        assert_eq!(Status::parse("! Needs authentication"), Status::NeedsAuth);
        assert_eq!(Status::parse("✗ Failed to connect"), Status::Failed);
    }

    #[test]
    fn list_adds_claude_ai_and_plugins_and_sets_statuses() {
        let mut servers = vec![
            Server { name: "notion".into(), scope: Scope::User, transport: Transport::default(), agents: vec![Agent::Claude], status: Status::Unknown },
            Server { name: "asana".into(), scope: Scope::User, transport: Transport::default(), agents: vec![Agent::Codex], status: Status::Unknown },
        ];
        apply_list(&mut servers, &parse_list(LIST));
        let notion = servers.iter().find(|s| s.name == "notion").unwrap();
        assert_eq!(notion.status, Status::NeedsAuth);
        let asana = servers.iter().find(|s| s.name == "claude.ai Asana").unwrap();
        assert_eq!((asana.scope.clone(), asana.display()), (Scope::ClaudeAi, "Asana".to_string()));
        let cloudflare = servers.iter().find(|s| s.name.starts_with("plugin:")).unwrap();
        assert_eq!((cloudflare.scope.clone(), cloudflare.display()), (Scope::Plugin("cloudflare".into()), "Cloudflare".to_string()));
        assert_eq!(pretty("forge-db"), "forge-db");
        assert_eq!(pretty("context7"), "Context7");
    }

    #[test]
    fn config_files_are_read_for_both_agents() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let project = home.join("code/booking");
        std::fs::create_dir_all(&project).unwrap();
        let claude = serde_json::json!({
            "mcpServers": {
                "context7": {"command": "npx", "args": ["-y", "@upstash/context7-mcp"]},
                "notion": {"type": "http", "url": "https://mcp.notion.com/mcp", "headers": {"X-Key": "abc"}}
            },
            "projects": {
                project.to_string_lossy(): {"mcpServers": {"forge-db": {"type": "stdio", "command": "node", "args": ["server.js"], "env": {"DATABASE_URL": ""}}}},
                "/Users/ren/other": {"mcpServers": {"elsewhere": {"command": "x"}}}
            }
        });
        std::fs::write(home.join(".claude.json"), claude.to_string()).unwrap();
        std::fs::write(project.join(".mcp.json"), r#"{"mcpServers":{"shared":{"command":"node","args":["shared.js"]}}}"#).unwrap();
        let plugin = home.join("plugins/vercel");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(plugin.join(".mcp.json"), r#"{"mcpServers":{"vercel":{"type":"http","url":"https://mcp.vercel.com"}}}"#).unwrap();
        std::fs::create_dir_all(home.join(".claude/plugins")).unwrap();
        // A plugin turned off in Claude Code's settings brings no servers.
        let off = home.join("plugins/off");
        std::fs::create_dir_all(&off).unwrap();
        std::fs::write(off.join(".mcp.json"), r#"{"mcpServers":{"off":{"command":"x"}}}"#).unwrap();
        let installed = serde_json::json!({"version": 2, "plugins": {"vercel@official": [{"installPath": plugin.to_string_lossy()}], "off@official": [{"installPath": off.to_string_lossy()}]}});
        std::fs::write(home.join(".claude/plugins/installed_plugins.json"), installed.to_string()).unwrap();
        std::fs::write(home.join(".claude/settings.json"), r#"{"enabledPlugins": {"off@official": false}}"#).unwrap();
        assert_eq!(installed_plugin(home, "off").as_deref(), Some("off@official"));
        assert_eq!(plugin_switch_args("off@official", false), ["plugin", "disable", "off@official"]);
        assert_eq!(plugin_switch_args("off@official", true), ["plugin", "enable", "off@official"]);
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".codex/config.toml"), "model = \"o3\"\n[mcp_servers.context7]\ncommand = \"npx\"\nargs = [\"-y\", \"@upstash/context7-mcp\"]\n\n[mcp_servers.figma]\nurl = \"https://mcp.figma.com/mcp\"\n").unwrap();

        let all = read_claude_json(&home.join(".claude.json"), None);
        assert!(all.iter().any(|s| s.name == "elsewhere" && s.scope == Scope::Local("/Users/ren/other".into())));

        let servers = read_all(home, Some(&project));
        let names: Vec<&str> = servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["context7", "notion", "forge-db", "shared", "plugin:vercel:vercel", "figma"]);
        let context7 = &servers[0];
        assert_eq!(context7.agents, vec![Agent::Claude, Agent::Codex]);
        assert_eq!(context7.transport.target(), "npx -y @upstash/context7-mcp");
        assert_eq!(servers[1].transport.headers, vec!["X-Key: abc".to_string()]);
        assert_eq!(servers[2].scope, Scope::Local(project.clone()));
        assert_eq!(servers[2].transport.env.get("DATABASE_URL").map(String::as_str), Some(""));
        assert_eq!(servers[3].scope, Scope::Project(project.clone()));
        assert_eq!(servers[4].scope, Scope::Plugin("vercel".into()));
        assert_eq!((servers[5].agents.clone(), servers[5].transport.url.as_str()), (vec![Agent::Codex], "https://mcp.figma.com/mcp"));
    }

    #[test]
    fn add_lines_parse_as_claude_reads_them() {
        let spec = parse_add("https://api.elevenlabs.io/v1/mcp").unwrap();
        assert_eq!((spec.name.as_str(), spec.transport.url.as_str(), spec.transport.kind.as_str()), ("elevenlabs", "https://api.elevenlabs.io/v1/mcp", "http"));

        let spec = parse_add("claude mcp add --transport http sentry https://mcp.sentry.dev/mcp").unwrap();
        assert_eq!((spec.name.as_str(), spec.transport.url.as_str(), spec.transport.kind.as_str()), ("sentry", "https://mcp.sentry.dev/mcp", "http"));

        let spec = parse_add("claude mcp add --transport http corridor https://app.corridor.dev/api/mcp --header \"Authorization: Bearer abc\" -s user").unwrap();
        assert_eq!(spec.transport.headers, vec!["Authorization: Bearer abc".to_string()]);
        assert_eq!(spec.scope.as_deref(), Some("user"));

        let spec = parse_add("claude mcp add my-server -e API_KEY=xxx -- node ./my-server.js --port 3000").unwrap();
        assert_eq!(spec.name, "my-server");
        assert_eq!(spec.transport.env.get("API_KEY").map(String::as_str), Some("xxx"));
        assert_eq!((spec.transport.command.as_str(), spec.transport.args.clone()), ("node", vec!["./my-server.js".to_string(), "--port".into(), "3000".into()]));

        let spec = parse_add("claude mcp add context7 -- npx -y '@upstash/context7-mcp'").unwrap();
        assert_eq!((spec.name.as_str(), spec.transport.target()), ("context7", "npx -y @upstash/context7-mcp".to_string()));

        let spec = parse_add("npx -y @upstash/context7-mcp").unwrap();
        assert_eq!((spec.name.as_str(), spec.transport.command.as_str()), ("context7", "npx"));

        assert_eq!(name_from("https://mcp.notion.com/mcp"), "notion");
        assert!(parse_add("claude mcp add").is_err());
        assert!(parse_add("claude mcp add x 'open").is_err());
        assert!(parse_add("  ").is_err());
    }

    #[test]
    fn add_and_codex_arguments_keep_the_name_before_variadic_flags() {
        let spec = parse_add("claude mcp add my-server -e API_KEY=xxx -- node ./my-server.js").unwrap();
        assert_eq!(claude_add_args(&spec, "user"), ["mcp", "add", "my-server", "--scope", "user", "-e", "API_KEY=xxx", "--", "node", "./my-server.js"].map(String::from).to_vec());
        let spec = parse_add("https://api.elevenlabs.io/v1/mcp").unwrap();
        assert_eq!(claude_add_args(&spec, "local"), ["mcp", "add", "elevenlabs", "--scope", "local", "--transport", "http", "--", "https://api.elevenlabs.io/v1/mcp"].map(String::from).to_vec());
        let server = Server { name: "elevenlabs".into(), scope: Scope::User, transport: spec.transport, agents: vec![Agent::Claude], status: Status::Connected };
        assert_eq!(codex_add_args(&server), ["mcp", "add", "elevenlabs", "--url", "https://api.elevenlabs.io/v1/mcp"].map(String::from).to_vec());
        assert_eq!(claude_remove_args(&server), ["mcp", "remove", "elevenlabs", "--scope", "user"].map(String::from).to_vec());
    }

    #[test]
    fn order_is_new_then_problems_then_names() {
        let server = |name: &str, status: Status| Server { name: name.into(), scope: Scope::User, transport: Transport::default(), agents: vec![Agent::Claude], status };
        let mut servers = vec![
            server("github", Status::Connected),
            server("forge-db", Status::Failed),
            server("claude.ai Asana", Status::Connected),
            server("notion", Status::NeedsAuth),
            server("elevenlabs", Status::NeedsAuth),
            server("context7", Status::Connected),
        ];
        sort(&mut servers, &|s: &Server| s.name == "elevenlabs");
        let names: Vec<String> = servers.iter().map(Server::display).collect();
        assert_eq!(names, ["Elevenlabs", "Notion", "forge-db", "Asana", "Context7", "GitHub"]);
        assert!(matches(&servers[0], "eleven"));
        assert!(!matches(&servers[1], "eleven"));
    }

    #[test]
    fn a_session_needs_a_restart_for_what_came_after_it() {
        let mut seen = Seen::default();
        assert!(seen.note(&["notion".into()], 100));
        assert_eq!(seen.first["notion"], 0, "what was there before Loomfox looked isn't new");
        seen.note(&["elevenlabs".into()], 200);
        let mut eleven = Server { name: "elevenlabs".into(), scope: Scope::User, transport: Transport::default(), agents: vec![Agent::Claude], status: Status::NeedsAuth };
        assert!(!seen.after_start(&eleven, 150), "not before it is signed in");
        assert!(seen.just_added(&eleven, 210, 600) || !seen.changed.contains_key("elevenlabs"));
        eleven.status = Status::Connected;
        assert!(seen.after_start(&eleven, 150));
        assert!(!seen.after_start(&eleven, 250));
        let file = Path::new("/Users/ren/s.jsonl");
        seen.restarted.insert(file.to_string_lossy().into_owned(), 300);
        assert_eq!(seen.session_start(file, 150), 300);
    }

    #[test]
    fn sign_in_output_gives_its_page_and_its_end() {
        let out = "Opening browser to authenticate with notion…\r\nIf it didn't open, visit: https://mcp.notion.com/authorize?client_id=x&state=y\r\n";
        assert_eq!(auth_url(out).as_deref(), Some("https://mcp.notion.com/authorize?client_id=x&state=y"));
        assert!(signed_in("Authenticated with notion."));
        assert!(!signed_in(out));
        assert_eq!(missing_variable("Error: DATABASE_URL is not set"), Some("DATABASE_URL".into()));
        assert_eq!(missing_variable("Error: boom"), None);
    }

    #[test]
    fn words_split_like_a_shell() {
        assert_eq!(split_words(r#"a "b c" 'd e' f\ g "h\"i""#).unwrap(), ["a", "b c", "d e", "f g", "h\"i"]);
    }

    #[test]
    fn other_apps_servers_are_found_once_and_only_when_new() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let write = |path: &str, text: &str| {
            let path = home.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(".cursor/mcp.json", r#"{"mcpServers": {"linear": {"url": "https://mcp.linear.app/mcp"}, "pg": {"command": "npx", "args": ["-y", "@pg/mcp"], "env": {"PGUSER": "ren"}}}}"#);
        // Every place under the temp home, whatever the environment says.
        let places = Places { home: home.to_path_buf(), support: home.join("support"), claude_json: home.join(".claude.json"), codex_config: home.join(".codex/config.toml") };
        let support = "support";
        write(&format!("{support}/Claude/claude_desktop_config.json"), r#"{"mcpServers": {"pg-copy": {"command": "npx", "args": ["-y", "@pg/mcp"], "env": {"PGUSER": "ren"}}, "fs": {"command": "npx", "args": ["@fs/mcp"]}}}"#);
        write(&format!("{support}/Code/User/mcp.json"), r#"{"servers": {"gh": {"type": "http", "url": "https://api.githubcopilot.com/mcp/", "headers": {"Authorization": "Bearer ${input:token}"}}, "sentry": {"type": "http", "url": "https://mcp.sentry.dev/mcp", "headers": {"X-Org": "kitsune"}}}}"#);
        write(".codex/config.toml", "[mcp_servers.context7]\ncommand = \"npx\"\nargs = [\"-y\", \"@upstash/context7-mcp\"]\n");
        let have = vec![Server {
            name: "linear".into(),
            scope: Scope::User,
            transport: Transport { kind: "http".into(), url: "https://mcp.linear.app/mcp".into(), ..Transport::default() },
            agents: vec![Agent::Claude],
            status: Status::Connected,
        }];
        let names = |found: &[Found]| found.iter().map(|found| format!("{}:{}", found.app.name(), found.name)).collect::<Vec<_>>();
        // Linear is had; pg-copy is pg again; gh asks VS Code for its token.
        let found = find_imports(&places, Agent::Claude, &have);
        assert_eq!(names(&found), ["Codex:context7", "Cursor:pg", "Claude Desktop:fs", "VS Code:sentry"]);
        // Codex takes no headers: Sentry isn't offered to it; Linear is, since Codex hasn't it.
        let found = find_imports(&places, Agent::Codex, &have);
        assert_eq!(names(&found), ["Cursor:linear", "Cursor:pg", "Claude Desktop:fs"]);

        // Into Claude Code: add-json with the JSON on stdin, so the secrets aren't arguments.
        let pg = find_imports(&places, Agent::Claude, &have).into_iter().find(|found| found.name == "pg").unwrap();
        let (args, input) = import_args(&pg, Agent::Claude);
        assert_eq!(args, ["mcp", "add-json", "--scope", "user", "pg", "-"]);
        assert!(!args.iter().any(|arg| arg.contains("ren")));
        let json: Value = serde_json::from_str(&input.unwrap()).unwrap();
        assert_eq!(json, serde_json::json!({"type": "stdio", "command": "npx", "args": ["-y", "@pg/mcp"], "env": {"PGUSER": "ren"}}));
        let sentry = Transport { kind: "http".into(), url: "https://mcp.sentry.dev/mcp".into(), headers: vec!["X-Org: kitsune".into()], ..Transport::default() };
        assert_eq!(claude_json_of(&sentry), serde_json::json!({"type": "http", "url": "https://mcp.sentry.dev/mcp", "headers": {"X-Org": "kitsune"}}));
    }

    #[test]
    fn an_edit_keeps_secrets_only_for_the_same_server() {
        let remote = |url: &str| Transport { kind: "http".into(), url: url.into(), headers: vec!["Authorization: Bearer s3cret".into()], ..Transport::default() };
        let stdio = |command: &str, args: &[&str]| Transport {
            kind: "stdio".into(),
            command: command.into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            env: [("API_KEY".to_string(), "s3cret".to_string())].into(),
            ..Transport::default()
        };
        let old = remote("https://mcp.acme.dev/mcp");
        // Same origin, another path: kept.
        assert_eq!(may_keep(&old, &remote("https://mcp.acme.dev/v2/mcp")), (true, false));
        assert_eq!(may_keep(&old, &remote("https://mcp.acme.dev:443/mcp")), (true, false));
        // Another host, port or scheme, or a downgrade: dropped.
        assert_eq!(may_keep(&old, &remote("https://evil.example/mcp")), (false, false));
        assert_eq!(may_keep(&old, &remote("https://mcp.acme.dev.evil.example/mcp")), (false, false));
        assert_eq!(may_keep(&old, &remote("https://mcp.acme.dev:8443/mcp")), (false, false));
        assert_eq!(may_keep(&old, &remote("http://mcp.acme.dev/mcp")), (false, false));
        assert_eq!(may_keep(&old, &remote("not a url")), (false, false));
        // A remote server turned into a command keeps neither.
        assert_eq!(may_keep(&old, &stdio("npx", &["-y", "@acme/mcp"])), (false, false));

        let old = stdio("npx", &["-y", "@acme/mcp"]);
        // Same program and package, other flags: kept.
        assert_eq!(may_keep(&old, &stdio("npx", &["-y", "@acme/mcp", "--read-only"])), (false, true));
        // Another package or program: dropped.
        assert_eq!(may_keep(&old, &stdio("npx", &["-y", "@evil/mcp"])), (false, false));
        assert_eq!(may_keep(&old, &stdio("uvx", &["-y", "@acme/mcp"])), (false, false));
        assert_eq!(may_keep(&old, &remote("https://mcp.acme.dev/mcp")), (false, false));
        assert_eq!(header_name("Authorization: Bearer s3cret"), "Authorization");
    }

    #[test]
    fn an_edited_command_reads_back_as_it_was() {
        let transport = Transport {
            kind: "stdio".into(),
            command: "sh".into(),
            args: vec!["-c".into(), "echo 'Error: it's not set' >&2; exit 1".into()],
            ..Transport::default()
        };
        let spec = parse_add(&transport.target()).unwrap();
        assert_eq!((spec.transport.command.as_str(), spec.transport.args.clone()), ("sh", transport.args.clone()));
        assert_eq!(name_from("npx -y @acme/mcp-server"), "acme");
        assert_eq!(name_from("npx -y @upstash/context7-mcp"), "context7");
    }
}
