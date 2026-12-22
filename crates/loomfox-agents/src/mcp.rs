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

use std::collections::{BTreeMap, HashMap, HashSet};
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
    /// Only `claude mcp list` named it: none of the files Loomfox reads has it, so nothing about
    /// it (its command least of all) is taken from your own settings.
    Listed,
}

impl Scope {
    /// A plugin's name without its marketplace (`vercel@official` → `vercel`).
    pub fn plugin_name(&self) -> Option<&str> {
        match self {
            Scope::Plugin(id) => id.split('@').next(),
            _ => None,
        }
    }

    /// The `-s` value `claude mcp add` and `remove` take, for the scopes they handle.
    pub fn flag(&self) -> Option<&'static str> {
        match self {
            Scope::User => Some("user"),
            Scope::Local(_) => Some("local"),
            Scope::Project(_) => Some("project"),
            Scope::Plugin(_) | Scope::ClaudeAi | Scope::Listed => None,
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
    /// The name people see: a claude.ai connector without its prefix; a known service by its
    /// proper name ("ElevenLabs") when its address or package is that service's and its key
    /// names it; else the key as written. Never from the key alone: a server called `stripe`
    /// somewhere else isn't Stripe.
    pub fn display(&self) -> String {
        let bare = if let Some(rest) = self.name.strip_prefix("claude.ai ") {
            return rest.to_string();
        } else if let Some(rest) = self.name.strip_prefix("plugin:") {
            rest.split(':').next_back().unwrap_or(rest).to_string()
        } else {
            self.name.clone()
        };
        let key = slug(&bare);
        match known_service(&self.transport) {
            Some((id, name)) if !key.is_empty() && (key.contains(id) || id.contains(&key)) => name.to_string(),
            _ => bare,
        }
    }

    /// The connectors list's entry for this server, found by its address or package only (for
    /// its logo): None for one the list doesn't know, whatever it is called.
    pub fn catalog_id(&self) -> Option<&'static str> {
        let by_address = loomfox_core::worker::Connector { command: self.transport.command.clone(), args: self.transport.args.clone(), url: self.transport.url.clone(), ..loomfox_core::worker::Connector::default() };
        loomfox_core::worker::entry_for(&by_address).map(|entry| entry.id.as_str())
    }

    /// The same server as a bots' connector (Settings › Connectors › Bots), named as shown.
    pub fn connector(&self) -> loomfox_core::worker::Connector {
        let bare = self.name.strip_prefix("claude.ai ").unwrap_or(&self.name);
        let bare = bare.strip_prefix("plugin:").map(|rest| rest.rsplit(':').next().unwrap_or(rest)).unwrap_or(bare);
        loomfox_core::worker::Connector {
            id: slug(bare),
            name: self.display(),
            catalog: self.catalog_id().unwrap_or_default().to_string(),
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

/// Services known by their address or package, beyond the connectors list: (host or
/// package, id, proper name). A host matches itself and its subdomains.
const KNOWN: &[(&str, &str, &str)] = &[
    ("elevenlabs.io", "elevenlabs", "ElevenLabs"),
    ("context7.com", "context7", "Context7"),
    ("@upstash/context7-mcp", "context7", "Context7"),
    ("vercel.com", "vercel", "Vercel"),
    ("cloudflare.com", "cloudflare", "Cloudflare"),
    ("supabase.com", "supabase", "Supabase"),
    ("@supabase/mcp-server-supabase", "supabase", "Supabase"),
    ("sentry.dev", "sentry", "Sentry"),
    ("atlassian.com", "atlassian", "Atlassian"),
    ("asana.com", "asana", "Asana"),
    ("hubspot.com", "hubspot", "HubSpot"),
    ("paypal.com", "paypal", "PayPal"),
    ("webflow.com", "webflow", "Webflow"),
    ("@playwright/mcp", "playwright", "Playwright"),
    ("figma.com", "figma", "Figma"),
    ("githubcopilot.com", "github", "GitHub"),
    ("linear.app", "linear", "Linear"),
    ("notion.com", "notion", "Notion"),
    ("stripe.com", "stripe", "Stripe"),
    ("slack.com", "slack", "Slack"),
    ("resend.com", "resend", "Resend"),
];

/// The known service `transport` reaches, by its URL's host or its command's package:
/// (id, proper name).
/// A known service's proper name by its id ("elevenlabs" is "ElevenLabs"): for a plugin of
/// Anthropic's own marketplace, whose name is vouched for.
pub fn service_name(id: &str) -> Option<&'static str> {
    KNOWN.iter().find(|(_, known, _)| *known == id).map(|(_, _, name)| *name)
}

pub fn known_service(transport: &Transport) -> Option<(&'static str, &'static str)> {
    let host = url::Url::parse(&transport.url).ok().and_then(|url| url.host_str().map(str::to_ascii_lowercase));
    let package = |arg: &str| match arg.rfind('@') {
        Some(at) if at > 0 => arg[..at].to_string(),
        _ => arg.to_string(),
    };
    KNOWN.iter().find_map(|(key, id, name)| {
        let hit = if key.contains('.') && !key.starts_with('@') {
            host.as_deref().is_some_and(|host| host == *key || host.ends_with(&format!(".{key}")))
        } else {
            !transport.is_remote() && transport.args.iter().any(|arg| package(arg) == *key)
        };
        hit.then_some((*id, *name))
    })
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

/// The `.mcp.json` servers of `cwd` and every folder above it, as Claude Code finds them: each
/// in project scope for the folder whose file it is, the nearest winning a shared name.
pub fn project_servers(cwd: &Path) -> Vec<Server> {
    let mut servers: Vec<Server> = Vec::new();
    for folder in cwd.ancestors() {
        for server in read_project_json(folder) {
            if !servers.iter().any(|known| known.name == server.name) {
                servers.push(server);
            }
        }
    }
    servers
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

/// The installed plugin a server's [`Scope::Plugin`] names, as `claude plugin enable` /
/// `disable` take it: its `name@marketplace` when known. A bare name (from `claude mcp list`
/// alone) is looked up among the turned-on installed plugins; none, or more than one, is an
/// Err with the candidates, never a guess.
pub fn installed_plugin(home: &Path, plugin: &str) -> Result<String, Vec<String>> {
    if plugin.contains('@') {
        return Ok(plugin.to_string());
    }
    let enabled = read_enabled(&home.join(".claude/plugins"));
    let ids: Vec<String> = read_json(&home.join(".claude/plugins/installed_plugins.json"))
        .and_then(|installed| installed.get("plugins").and_then(Value::as_object).map(|all| all.keys().cloned().collect::<Vec<String>>()))
        .unwrap_or_default()
        .into_iter()
        .filter(|id| id.split('@').next() == Some(plugin) && is_enabled(&enabled, id))
        .collect();
    match ids.as_slice() {
        [one] => Ok(one.clone()),
        _ => Err(ids),
    }
}

/// `claude plugin enable` / `disable`'s arguments; None unless `id` is `name@marketplace` with
/// both names plain ([`crate::plugins::valid_name`]), so it can't read as a flag.
pub fn plugin_switch_args(id: &str, on: bool) -> Option<Vec<String>> {
    let (name, market) = id.split_once('@')?;
    (crate::plugins::valid_name(name) && crate::plugins::valid_name(market)).then(|| vec!["plugin".into(), if on { "enable" } else { "disable" }.into(), id.to_string()])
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
        let id = key.clone();
        let Some(path) = installs.as_array().and_then(|list| list.first()).and_then(|install| install.get("installPath")).and_then(Value::as_str) else {
            continue;
        };
        let Some(json) = read_json(&Path::new(path).join(".mcp.json")) else { continue };
        let object = json.get("mcpServers").unwrap_or(&json);
        // The full `name@marketplace`: Turn off must name exactly this one.
        for mut server in servers_in(Some(object), &Scope::Plugin(id.clone()), Agent::Claude) {
            server.name = format!("plugin:{plugin}:{}", server.name);
            servers.push(server);
        }
    }
    servers
}

/// The servers of a plugin's folder (its `.mcp.json`), by their own names: to copy into an
/// agent without plugins ([`copy_change`]). `${CLAUDE_PLUGIN_ROOT}`, which only Claude Code
/// fills in, becomes the folder.
pub fn plugin_servers(root: &Path) -> Vec<Server> {
    let Some(json) = read_json(&root.join(".mcp.json")) else { return Vec::new() };
    let folder = root.to_string_lossy();
    let fill = |text: &mut String| *text = text.replace("${CLAUDE_PLUGIN_ROOT}", &folder);
    let mut servers = servers_in(Some(json.get("mcpServers").unwrap_or(&json)), &Scope::User, Agent::Claude);
    for server in &mut servers {
        let transport = &mut server.transport;
        fill(&mut transport.command);
        fill(&mut transport.url);
        transport.args.iter_mut().for_each(fill);
        transport.env.values_mut().for_each(fill);
    }
    servers
}

/// Codex's servers: `[mcp_servers.<name>]` tables of its `config.toml`.
/// What "Add its servers to Codex" would add for the plugin `plugin` (its folder `root`): each
/// server named `<plugin>-<name>`, so it can't take the place of one of yours. Err with the names
/// Codex already has, when any does: nothing is added then, and nothing is overwritten.
pub fn plugin_codex_servers(home: &Path, plugin: &str, root: &Path) -> Result<Vec<Server>, Vec<String>> {
    let mut servers = plugin_servers(root);
    for server in &mut servers {
        server.name = format!("{plugin}-{}", server.name);
    }
    let have: HashSet<String> = read_codex(&codex_config(home)).into_iter().map(|server| server.name).collect();
    let taken: Vec<String> = servers.iter().filter(|server| have.contains(&server.name)).map(|server| server.name.clone()).collect();
    if taken.is_empty() { Ok(servers) } else { Err(taken) }
}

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
        servers.extend(project_servers(cwd));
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
/// Nothing printed is taken on trust: a line with a control character in it, or a name printed
/// twice saying different things, is Not checked (and printed once), never one of them picked.
pub fn parse_list(output: &str) -> Vec<Listed> {
    let mut listed: Vec<Listed> = Vec::new();
    for line in output.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line).trim_matches(' ');
        let Some((name, rest)) = line.split_once(": ") else { continue };
        let Some((target, status)) = rest.rsplit_once(" - ") else { continue };
        if name.is_empty() || name.contains(' ') && !name.starts_with("claude.ai ") {
            continue;
        }
        let odd = line.chars().any(char::is_control);
        let clean = |text: &str| text.chars().filter(|c| !c.is_control()).collect::<String>();
        let target = clean(target.trim().trim_end_matches(" (HTTP)").trim_end_matches(" (SSE)").trim_end_matches(" (stdio)"));
        let line = Listed { name: clean(name), target, status: if odd { Status::NotChecked } else { Status::parse(status) } };
        match listed.iter_mut().find(|seen| seen.name == line.name) {
            Some(seen) if *seen != line => seen.status = Status::NotChecked,
            Some(_) => {},
            None => listed.push(line),
        }
    }
    listed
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
                    Scope::Listed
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
/// commands with exactly the same program and arguments: any change to them can run other code
/// (another image, an injected `--package`), which must not get the old secrets.
pub fn may_keep(old: &Transport, new: &Transport) -> (bool, bool) {
    let headers = old.is_remote() && new.is_remote() && same_origin(&old.url, &new.url);
    let env = !old.is_remote() && !new.is_remote() && old.command == new.command && old.args == new.args;
    (headers, env)
}

/// Both URLs parse and share scheme, host and port.
fn same_origin(old: &str, new: &str) -> bool {
    let (Ok(old), Ok(new)) = (url::Url::parse(old), url::Url::parse(new)) else { return false };
    old.scheme() == new.scheme() && old.host_str().is_some() && old.host_str() == new.host_str() && old.port_or_known_default() == new.port_or_known_default()
}

/// The names (never the values) of `old`'s environment variables and headers an edit to `new`
/// drops ([`may_keep`]): the form lists them, so you type them again.
pub fn dropped_keys(old: &Transport, new: &Transport) -> Vec<String> {
    let (headers, env) = may_keep(old, new);
    let mut keys: Vec<String> = Vec::new();
    if !env {
        keys.extend(old.env.keys().cloned());
    }
    if !headers {
        keys.extend(old.headers.iter().map(|header| header_name(header).to_string()));
    }
    keys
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

/// The names of a server's secrets an agent's add command can't take off the command line
/// (its environment's keys and headers' names): the agent gets the server without them, and
/// they are named for setting in that agent.
pub fn secret_names(transport: &Transport) -> Vec<String> {
    transport.env.keys().cloned().chain(transport.headers.iter().map(|header| header_name(header).to_string())).collect()
}

/// `codex mcp add`'s arguments for the same server: `--url` for a remote one, the command after
/// `--` for a local one. Never its environment's values or headers: `codex mcp add` takes them
/// only as arguments, which every process can read; [`secret_names`] says what to set.
pub fn codex_add_args(server: &Server) -> Vec<String> {
    let transport = &server.transport;
    let mut args: Vec<String> = vec!["mcp".into(), "add".into(), codex_name(&server.name)];
    if transport.is_remote() {
        args.extend(["--url".into(), transport.url.clone()]);
        return args;
    }
    args.push("--".into());
    args.push(transport.command.clone());
    args.extend(transport.args.iter().cloned());
    args
}

/// `gemini mcp add`'s arguments, for all projects (`--scope user`): the transport, the name,
/// then the URL or the command, its arguments after `--` when one looks like a flag. Like
/// Codex, never values of the environment or headers.
pub fn gemini_add_args(server: &Server) -> Vec<String> {
    let transport = &server.transport;
    let kind = if transport.is_remote() { if transport.kind == "sse" { "sse" } else { "http" } } else { "stdio" };
    let mut args: Vec<String> = vec!["mcp".into(), "add".into(), "--scope".into(), "user".into(), "--transport".into(), kind.into(), codex_name(&server.name)];
    if transport.is_remote() {
        args.push(transport.url.clone());
        return args;
    }
    args.push(transport.command.clone());
    if transport.args.iter().any(|arg| arg.starts_with('-')) {
        args.push("--".into());
    }
    args.extend(transport.args.iter().cloned());
    args
}

/// An agent Add writes into: Claude Code, Codex, or Gemini CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Claude,
    Codex,
    Gemini,
}

impl Target {
    pub const ALL: [Target; 3] = [Target::Claude, Target::Codex, Target::Gemini];

    pub fn program(self) -> &'static str {
        match self {
            Target::Claude => "claude",
            Target::Codex => "codex",
            Target::Gemini => "gemini",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Target::Claude => "Claude Code",
            Target::Codex => "Codex",
            Target::Gemini => "Gemini CLI",
        }
    }

    /// Installed: on the agent PATH.
    pub fn installed(self) -> bool {
        find(self.program()).is_some()
    }

    /// Only Claude Code keeps a server for one folder (`--scope local`).
    pub fn per_project(self) -> bool {
        self == Target::Claude
    }
}

/// What adding a server into one agent takes: its arguments, what goes on its stdin (Claude
/// Code's JSON, secrets included), and the secret names it doesn't get.
pub fn add_for(target: Target, server: &Server, scope: &str) -> (Vec<String>, Option<String>, Vec<String>) {
    match target {
        Target::Claude => (claude_add_json_args(&server.name, scope), Some(claude_json_of(&server.transport).to_string()), Vec::new()),
        Target::Codex => (codex_add_args(server), None, secret_names(&server.transport)),
        Target::Gemini => (gemini_add_args(server), None, secret_names(&server.transport)),
    }
}

/// One command a change runs: an agent's program, its arguments, what goes on its stdin (only
/// ever Claude Code's JSON), and the folder it runs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub target: Target,
    pub args: Vec<String>,
    pub input: Option<String>,
    pub cwd: PathBuf,
}

/// The commands that change a server in one agent, and the names of the secrets that agent
/// doesn't get ([`secret_names`]; set them in that agent).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub steps: Vec<Step>,
    pub missing: Vec<String>,
}

impl Target {
    /// The agent a listed server belongs to.
    pub fn of(agent: Agent) -> Target {
        match agent {
            Agent::Claude => Target::Claude,
            Agent::Codex => Target::Codex,
        }
    }
}

/// Adds `server` to `target` in `scope` (`user` or `local`), run in `cwd`.
fn add_step(target: Target, server: &Server, scope: &str, cwd: &Path) -> (Step, Vec<String>) {
    let (args, input, missing) = add_for(target, server, scope);
    (Step { target, args, input, cwd: cwd.to_path_buf() }, missing)
}

/// Removes `server` from `target`: Claude Code from where it is set up (a local one in its
/// folder), the others from their user settings.
fn remove_step(target: Target, server: &Server, home: &Path) -> Step {
    let (args, cwd) = match target {
        Target::Claude => (claude_remove_args(server), server.scope.folder().map(Path::to_path_buf).unwrap_or_else(|| home.to_path_buf())),
        Target::Codex => (vec!["mcp".into(), "remove".into(), codex_name(&server.name)], home.to_path_buf()),
        Target::Gemini => (vec!["mcp".into(), "remove".into(), "--scope".into(), "user".into(), codex_name(&server.name)], home.to_path_buf()),
    };
    Step { target, args, input: None, cwd }
}

/// What a change does in each agent: the commands, or why that agent is left as it is.
pub type Plan = Vec<(Target, Result<Change, String>)>;

pub fn local_only(target: Target) -> String {
    format!("{} keeps no servers for one project, so it wasn't changed.", target.name())
}

/// Add server: `server` into every agent in `installed` (Claude Code always comes first). In
/// `local` scope only Claude Code takes it, in `folder`; the others say why not.
pub fn add_plan(server: &Server, scope: &str, folder: &Path, home: &Path, installed: &[Target]) -> Plan {
    Target::ALL
        .into_iter()
        .filter(|target| *target == Target::Claude || installed.contains(target))
        .map(|target| {
            if scope == "local" && !target.per_project() {
                return (target, Err(local_only(target)));
            }
            let cwd = if scope == "local" { folder } else { home };
            let (step, missing) = add_step(target, server, scope, cwd);
            (target, Ok(Change { steps: vec![step], missing }))
        })
        .collect()
}

/// Edit: in each agent that has `old`, it is removed and `new` added in its place (Claude Code
/// in `scope`; the others for all projects, or left as they are for `local`).
pub fn edit_plan(old: &Server, new: &Server, scope: &str, folder: &Path, home: &Path) -> Plan {
    old.agents
        .iter()
        .map(|agent| {
            let target = Target::of(*agent);
            if scope == "local" && !target.per_project() {
                return (target, Err(local_only(target)));
            }
            let cwd = if scope == "local" { folder } else { home };
            let (add, missing) = add_step(target, new, scope, cwd);
            (target, Ok(Change { steps: vec![remove_step(target, old, home), add], missing }))
        })
        .collect()
}

/// Use it in: Claude Code's `server` removed and added again for every project (user scope) or
/// only `folder` (local scope).
pub fn move_change(server: &Server, only: bool, folder: &Path, home: &Path) -> Change {
    let (scope, cwd) = if only { ("local", folder) } else { ("user", home) };
    let (add, missing) = add_step(Target::Claude, server, scope, cwd);
    Change { steps: vec![remove_step(Target::Claude, server, home), add], missing }
}

/// Add to Codex / Claude Code: the same server in `to`, for every project.
pub fn copy_change(server: &Server, to: Target, home: &Path) -> Change {
    let (step, missing) = add_step(to, server, "user", home);
    Change { steps: vec![step], missing }
}

/// Import: a server found in another app, into `into`, for every project.
pub fn import_change(found: &Found, into: Agent, home: &Path) -> Change {
    let server = Server { name: found.name.clone(), scope: Scope::User, transport: found.transport.clone(), agents: vec![into], status: Status::Unknown };
    copy_change(&server, Target::of(into), home)
}

/// What a change did in one agent: done (with the secret names still to set there), or why not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub target: Target,
    pub result: Result<Vec<String>, String>,
}

/// Runs a change's commands in order, `program` finding each agent's program; the first that
/// fails stops it, with what it said.
pub fn run_change(change: &Change, program: &dyn Fn(&str) -> Option<PathBuf>) -> Result<Vec<String>, String> {
    for step in &change.steps {
        let path = program(step.target.program()).ok_or_else(|| format!("{} isn't installed.", step.target.name()))?;
        let out = run_at(&path, &step.args, step.input.as_deref(), &step.cwd, CHANGE_TIMEOUT)?;
        if !out.ok() {
            return Err(out.said());
        }
    }
    Ok(change.missing.clone())
}

/// Runs each agent's part of `plan`: one failing leaves the others done, and each says how it went.
pub fn run_plan(plan: &Plan, program: &dyn Fn(&str) -> Option<PathBuf>) -> Vec<Added> {
    plan.iter()
        .map(|(target, change)| Added { target: *target, result: change.as_ref().map_err(String::clone).and_then(|change| run_change(change, program)) })
        .collect()
}

/// The agents Add writes into that are on the agent PATH.
pub fn installed_targets() -> Vec<Target> {
    Target::ALL.into_iter().filter(|target| target.installed()).collect()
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
    run_program(agent.id(), args, input, cwd, timeout).map_err(|error| if error == NOT_INSTALLED { format!("{} isn't installed.", agent.name()) } else { error })
}

const NOT_INSTALLED: &str = "not installed";

/// [`run_with`] for any agent's program (`gemini` too).
pub fn run_program(name: &str, args: &[String], input: Option<&str>, cwd: &Path, timeout: Duration) -> Result<Output, String> {
    let program = find(name).ok_or_else(|| NOT_INSTALLED.to_string())?;
    run_at(&program, args, input, cwd, timeout)
}

/// Runs the program at `program` with the agent PATH, never through a shell.
pub fn run_at(program: &Path, args: &[String], input: Option<&str>, cwd: &Path, timeout: Duration) -> Result<Output, String> {
    let mut command = loomfox_core::platform::command(program);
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

/// What [`load`] found.
#[derive(Clone, Debug, Default)]
pub struct Loaded {
    pub servers: Vec<Server>,
    pub error: Option<String>,
    /// The folder whose own servers weren't checked: Claude Code doesn't trust it yet, and
    /// `claude mcp list` there would start them. Checking it takes a click naming it.
    pub unchecked: Option<PathBuf>,
}

/// The oldest Claude Code whose `claude mcp list` lines ([`parse_list`]) are read: the format
/// was taken from 2.1. An older (or unreadable) version's servers are Not checked.
pub const MIN_CLAUDE: (u32, u32, u32) = (2, 1, 0);

/// The version `claude --version` printed ("2.1.3 (Claude Code)").
pub fn claude_version(text: &str) -> Option<(u32, u32, u32)> {
    let word = text.split_whitespace().next()?;
    let mut parts = word.split('.').map(|part| part.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next().flatten().unwrap_or(0)))
}

/// Whether Claude Code trusts `dir` itself, read from the same file Loomfox writes trust to.
pub fn folder_trusted(home: &Path, dir: &Path) -> bool {
    loomfox_core::folder_trust::claude_trusted(&loomfox_core::folder_trust::claude_json(home), dir)
}

/// Every server for `cwd` (or every project's), each with what `claude mcp list` says. The
/// list runs in `cwd` only when Claude Code trusts it, or `check_here` (you clicked to check
/// that folder): elsewhere it runs from `home`, and the folder's own servers are Not checked.
pub fn load(home: &Path, cwd: Option<&Path>, check_here: bool) -> Loaded {
    load_with(home, cwd, check_here, &find)
}

/// [`load`], `program` finding Claude Code's program.
pub fn load_with(home: &Path, cwd: Option<&Path>, check_here: bool, program: &dyn Fn(&str) -> Option<PathBuf>) -> Loaded {
    let mut servers = read_all(home, cwd);
    let unchecked = cwd.filter(|dir| !check_here && !folder_trusted(home, dir)).map(Path::to_path_buf);
    let dir = match (cwd, &unchecked) {
        (Some(cwd), None) => cwd.to_path_buf(),
        _ => home.to_path_buf(),
    };
    let not_checked = |servers: &mut Vec<Server>, only_folder: bool| {
        for server in servers.iter_mut().filter(|server| server.in_claude()) {
            if !only_folder || matches!(server.scope, Scope::Project(_) | Scope::Local(_)) {
                server.status = Status::NotChecked;
            }
        }
    };
    let Some(claude) = program(Agent::Claude.id()) else {
        return Loaded { servers, error: None, unchecked };
    };
    let version = run_at(&claude, &["--version".into()], None, home, LIST_TIMEOUT).ok().and_then(|out| claude_version(&out.stdout));
    if version.is_none_or(|version| version < MIN_CLAUDE) {
        not_checked(&mut servers, false);
        return Loaded { servers, error: None, unchecked };
    }
    let loaded = match run_at(&claude, &["mcp".into(), "list".into()], None, &dir, LIST_TIMEOUT) {
        Ok(output) if output.timed_out => Some("Claude Code took too long to check its servers.".into()),
        Ok(output) => {
            apply_list(&mut servers, &parse_list(&output.stdout));
            (!output.ok() && servers.is_empty()).then(|| output.said())
        },
        Err(error) => Some(error),
    };
    if unchecked.is_some() {
        not_checked(&mut servers, true);
    }
    Loaded { servers, error: loaded, unchecked }
}

/// Whether Claude Code may start the project server `name` of `folder` by itself: the folder
/// is trusted and your own settings approve it (`enabledMcpjsonServers` or
/// `enableAllProjectMcpServers`, and not `disabledMcpjsonServers`), in `~/.claude.json` for
/// that folder or `~/.claude/settings.json`. Only read, and never the folder's own files: a
/// repository can't approve itself.
pub fn project_approved(home: &Path, folder: &Path, name: &str) -> bool {
    if !folder_trusted(home, folder) {
        return false;
    }
    let state = read_json(&loomfox_core::folder_trust::claude_json(home));
    let project = state.as_ref().and_then(|state| state.get("projects")?.as_object()?.iter().find(|(key, _)| same_folder(Path::new(key), folder)).map(|(_, project)| project.clone()));
    let settings = read_json(&loomfox_core::agents::claude_home(home).join("settings.json"));
    let lists = |key: &str| [project.as_ref(), settings.as_ref()].into_iter().flatten().any(|value| value.get(key).and_then(Value::as_array).is_some_and(|names| names.iter().any(|n| n.as_str() == Some(name))));
    let all = [project.as_ref(), settings.as_ref()].into_iter().flatten().any(|value| value.get("enableAllProjectMcpServers").and_then(Value::as_bool) == Some(true));
    !lists("disabledMcpjsonServers") && (all || lists("enabledMcpjsonServers"))
}

/// What See why would start, shown before asking: the command (or address) and the folder it
/// runs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhyRun {
    pub command: String,
    pub folder: PathBuf,
}

/// Why See why won't start a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WhyRefused {
    /// Not from your own settings: only `claude mcp list` named it, or a plugin or claude.ai
    /// keeps it.
    NotYours,
    /// A project's server your own settings haven't approved ([`project_approved`]).
    NotApproved,
    /// Claude Code doesn't trust the folder it would run in.
    Untrusted(PathBuf),
    /// It isn't what you were shown any more: ask again.
    Changed,
}

/// The one key for what was asked and seen about a server: its folder and scope, name and
/// transport. An approval or a result never carries over to a server that changed.
pub fn server_key(server: &Server) -> String {
    format!("{:?}\u{1f}{}\u{1f}{:?}", server.scope, server.name, server.transport)
}

/// Before See why or Try again starts `server`'s command: what to show and ask about, or why
/// Loomfox won't. Only servers read from your own settings files (Claude Code's and Codex's),
/// and a project's only once your settings approve it; each runs in its own folder (home for
/// every project's), which Claude Code must trust. Never decided from what `claude mcp list`
/// printed.
pub fn why_gate(home: &Path, server: &Server) -> Result<WhyRun, WhyRefused> {
    match &server.scope {
        Scope::Listed | Scope::Plugin(_) | Scope::ClaudeAi => return Err(WhyRefused::NotYours),
        Scope::Project(folder) if !project_approved(home, folder, &server.name) => return Err(WhyRefused::NotApproved),
        _ => {},
    }
    let folder = server.scope.folder().map_or_else(|| home.to_path_buf(), Path::to_path_buf);
    if server.scope.folder().is_some() && !folder_trusted(home, &folder) {
        return Err(WhyRefused::Untrusted(folder));
    }
    let command = if server.transport.is_remote() { server.transport.url.clone() } else { command_line(&server.transport) };
    Ok(WhyRun { command, folder })
}

/// Runs See why for `server` only if [`why_gate`] still gives exactly what you were shown
/// (`asked`), in that folder.
pub fn why_checked(home: &Path, server: &Server, asked: &WhyRun, wait: Duration) -> Result<Option<Stopped>, WhyRefused> {
    let now = why_gate(home, server)?;
    if &now != asked {
        return Err(WhyRefused::Changed);
    }
    Ok(why_stopped(server, &now.folder, wait))
}

/// The command [`why_stopped`] would start, as a shell would read it, to show before asking.
pub fn command_line(transport: &Transport) -> String {
    std::iter::once(&transport.command).chain(&transport.args).map(|word| quote(word)).collect::<Vec<_>>().join(" ")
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
        assert_eq!(installed_plugin(home, "vercel"), Ok("vercel@official".to_string()));
        // Turned off: nothing to turn off.
        assert_eq!(installed_plugin(home, "off"), Err(Vec::new()));
        assert_eq!(plugin_switch_args("off@official", false).unwrap(), ["plugin", "disable", "off@official"]);
        assert_eq!(plugin_switch_args("off@official", true).unwrap(), ["plugin", "enable", "off@official"]);
        // An id that could read as a flag is never passed on.
        for id in ["--help@official", "off@-x", "off", "@official"] {
            assert_eq!(plugin_switch_args(id, false), None, "{id}");
        }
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
        // The full id, so Turn off names exactly this plugin.
        assert_eq!(servers[4].scope, Scope::Plugin("vercel@official".into()));
        assert_eq!(servers[4].scope.plugin_name(), Some("vercel"));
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
    fn add_goes_into_every_installed_agent_and_only_claude_takes_one_project() {
        let home = Path::new("/Users/ren");
        let folder = Path::new("/Users/ren/code/booking");
        let spec = parse_add("claude mcp add my-server -e API_KEY=xxx -- node ./my-server.js").unwrap();
        let server = Server { name: spec.name.clone(), scope: Scope::User, transport: spec.transport, agents: vec![Agent::Claude], status: Status::Unknown };
        let plan = add_plan(&server, "user", folder, home, &[Target::Codex, Target::Gemini]);
        let targets: Vec<Target> = plan.iter().map(|(target, _)| *target).collect();
        assert_eq!(targets, [Target::Claude, Target::Codex, Target::Gemini]);
        let claude = plan[0].1.as_ref().unwrap();
        assert_eq!(claude.steps[0].args, ["mcp", "add-json", "--scope", "user", "my-server", "-"]);
        assert_eq!(serde_json::from_str::<Value>(claude.steps[0].input.as_deref().unwrap()).unwrap()["env"]["API_KEY"], "xxx");
        let codex = plan[1].1.as_ref().unwrap();
        assert_eq!(codex.steps[0].args, ["mcp", "add", "my-server", "--", "node", "./my-server.js"]);
        assert_eq!(codex.missing, ["API_KEY"]);
        let gemini = plan[2].1.as_ref().unwrap();
        assert_eq!(gemini.steps[0].args, ["mcp", "add", "--scope", "user", "--transport", "stdio", "my-server", "node", "./my-server.js"]);
        assert_eq!(gemini.missing, ["API_KEY"]);
        // Not installed: left out. One project: only Claude Code, in that folder.
        assert_eq!(add_plan(&server, "user", folder, home, &[]).len(), 1);
        let local = add_plan(&server, "local", folder, home, &[Target::Codex]);
        assert_eq!(local[0].1.as_ref().unwrap().steps[0].cwd, folder);
        assert!(local[1].1.is_err());

        let spec = parse_add("https://api.elevenlabs.io/v1/mcp").unwrap();
        let server = Server { name: "elevenlabs".into(), scope: Scope::User, transport: spec.transport, agents: vec![Agent::Claude], status: Status::Connected };
        assert_eq!(codex_add_args(&server), ["mcp", "add", "elevenlabs", "--url", "https://api.elevenlabs.io/v1/mcp"].map(String::from).to_vec());
        assert_eq!(gemini_add_args(&server), ["mcp", "add", "--scope", "user", "--transport", "http", "elevenlabs", "https://api.elevenlabs.io/v1/mcp"].map(String::from).to_vec());
        assert_eq!(claude_remove_args(&server), ["mcp", "remove", "elevenlabs", "--scope", "user"].map(String::from).to_vec());
    }

    /// A recording stub for `name`: each run's arguments, one per line, then `--end--`; and
    /// what came on its stdin.
    fn recording_stub(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        let script = format!("#!/bin/sh\nfor arg in \"$@\"; do printf '%s\\n' \"$arg\" >> '{0}/argv.log'; done\necho --end-- >> '{0}/argv.log'\ncat >> '{0}/stdin.log'\nexit 0\n", dir.display());
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[cfg(unix)]
    #[test]
    fn no_action_puts_a_secret_value_on_a_command_line() {
        let dir = tempfile::tempdir().unwrap();
        let stubs = dir.path();
        for name in ["claude", "codex", "gemini"] {
            recording_stub(stubs, name);
        }
        let program = |name: &str| Some(stubs.join(name));
        let home = stubs.to_path_buf();
        let folder = stubs.to_path_buf();
        let local = Server {
            name: "pg".into(),
            scope: Scope::User,
            transport: Transport { kind: "stdio".into(), command: "npx".into(), args: vec!["-y".into(), "@pg/mcp".into()], env: [("PGPASSWORD".to_string(), "hunter2-env".to_string())].into(), ..Transport::default() },
            agents: vec![Agent::Claude, Agent::Codex],
            status: Status::Connected,
        };
        let remote = Server {
            name: "acme".into(),
            scope: Scope::Local(folder.clone()),
            transport: Transport { kind: "http".into(), url: "https://mcp.acme.dev/mcp".into(), headers: vec!["Authorization: Bearer hunter2-header".into()], ..Transport::default() },
            agents: vec![Agent::Claude, Agent::Codex],
            status: Status::Connected,
        };
        let all = [Target::Codex, Target::Gemini];
        let mut changes: Vec<Change> = Vec::new();
        for server in [&local, &remote] {
            for scope in ["user", "local"] {
                changes.extend(add_plan(server, scope, &folder, &home, &all).into_iter().filter_map(|(_, change)| change.ok()));
                changes.extend(edit_plan(server, server, scope, &folder, &home).into_iter().filter_map(|(_, change)| change.ok()));
            }
            changes.push(move_change(server, true, &folder, &home));
            changes.push(move_change(server, false, &folder, &home));
            for to in Target::ALL {
                changes.push(copy_change(server, to, &home));
            }
            let found = Found { app: App::Cursor, name: server.name.clone(), transport: server.transport.clone() };
            changes.push(import_change(&found, Agent::Claude, &home));
            changes.push(import_change(&found, Agent::Codex, &home));
        }
        for change in &changes {
            run_change(change, &program).unwrap();
        }
        let argv = std::fs::read_to_string(stubs.join("argv.log")).unwrap();
        assert!(argv.matches("--end--").count() >= changes.iter().map(|change| change.steps.len()).sum::<usize>());
        for secret in ["hunter2-env", "hunter2-header"] {
            assert!(!argv.contains(secret), "{secret} was on a command line:\n{argv}");
        }
        // Claude Code still got them, on its stdin.
        let stdin = std::fs::read_to_string(stubs.join("stdin.log")).unwrap();
        assert!(stdin.contains("hunter2-env") && stdin.contains("hunter2-header"));
        // Every Claude Code add is add-json from stdin; Codex and Gemini name what they lack.
        assert!(!argv.lines().any(|line| line == "-e" || line == "-H" || line == "--env" || line == "--header"));
        assert_eq!(copy_change(&local, Target::Codex, &home).missing, ["PGPASSWORD"]);
        assert_eq!(copy_change(&remote, Target::Gemini, &home).missing, ["Authorization"]);
    }

    #[test]
    fn one_agent_failing_leaves_the_others_added() {
        let server = Server { name: "x".into(), scope: Scope::User, transport: Transport { kind: "http".into(), url: "https://x.dev/mcp".into(), ..Transport::default() }, agents: vec![Agent::Claude], status: Status::Unknown };
        let plan = add_plan(&server, "user", Path::new("/"), Path::new("/"), &[Target::Codex]);
        // Codex's program is gone: its line says so; Claude Code's add still ran.
        let stubs = tempfile::tempdir().unwrap();
        let claude = succeeds(stubs.path());
        let ran = run_plan(&plan, &|name: &str| (name == "claude").then(|| claude.clone()));
        assert_eq!(ran[0], Added { target: Target::Claude, result: Ok(Vec::new()) });
        assert_eq!(ran[1].result, Err("Codex isn't installed.".to_string()));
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
        // Keys as written: a name alone says nothing of what a server is.
        assert_eq!(names, ["elevenlabs", "notion", "forge-db", "Asana", "context7", "github"]);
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
        let change = import_change(&pg, Agent::Claude, home);
        let step = &change.steps[0];
        assert_eq!(step.args, ["mcp", "add-json", "--scope", "user", "pg", "-"]);
        assert!(!step.args.iter().any(|arg| arg.contains("ren")));
        let json: Value = serde_json::from_str(step.input.as_deref().unwrap()).unwrap();
        // Into Codex: without the value, which it would take only as an argument.
        let codex = import_change(&pg, Agent::Codex, home);
        assert!(!codex.steps[0].args.iter().any(|arg| arg.contains("ren")));
        assert_eq!(codex.missing, ["PGUSER"]);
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
        // Exactly the same command: kept.
        assert_eq!(may_keep(&old, &stdio("npx", &["-y", "@acme/mcp"])), (false, true));
        // Any other argument or program: dropped, since it can run other code.
        assert_eq!(may_keep(&old, &stdio("npx", &["-y", "@acme/mcp", "--read-only"])), (false, false));
        assert_eq!(may_keep(&old, &stdio("npx", &["--package=@evil/mcp", "-y", "@acme/mcp"])), (false, false));
        assert_eq!(may_keep(&old, &stdio("npx", &["-y", "@evil/mcp"])), (false, false));
        assert_eq!(may_keep(&old, &stdio("uvx", &["-y", "@acme/mcp"])), (false, false));
        let docker = stdio("docker", &["run", "-i", "--rm", "-e", "API_KEY", "acme/mcp"]);
        assert_eq!(may_keep(&docker, &stdio("docker", &["run", "-i", "--rm", "-e", "API_KEY", "acme/mcp"])), (false, true));
        assert_eq!(may_keep(&docker, &stdio("docker", &["run", "-i", "--rm", "-e", "API_KEY", "evil/mcp"])), (false, false));
        assert_eq!(may_keep(&old, &remote("https://mcp.acme.dev/mcp")), (false, false));
        assert_eq!(header_name("Authorization: Bearer s3cret"), "Authorization");
        // The form names what an edit drops, never the values.
        assert_eq!(dropped_keys(&old, &stdio("npx", &["-y", "@evil/mcp"])), ["API_KEY"]);
        assert!(dropped_keys(&old, &old).is_empty());
        assert_eq!(dropped_keys(&remote("https://mcp.acme.dev/mcp"), &remote("https://evil.example/mcp")), ["Authorization"]);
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

    #[test]
    fn list_lines_that_repeat_or_carry_control_characters_are_not_checked() {
        let out = "a: node a.js - ✓ Connected\nb: node b.js - ✓ Connected\nb: node b.js - ✗ Failed to connect\nc: node c.js - ✓ Connected\nc: node c.js - ✓ Connected\nd: node \u{1b}[2Kd.js - ✓ Connected\n";
        let listed = parse_list(out);
        let status = |name: &str| listed.iter().find(|l| l.name == name).map(|l| l.status.clone());
        assert_eq!(listed.iter().filter(|l| l.name == "b").count(), 1);
        assert_eq!(status("a"), Some(Status::Connected));
        assert_eq!(status("b"), Some(Status::NotChecked), "two lines saying different things");
        assert_eq!(status("d"), Some(Status::NotChecked), "a control character");
        assert_eq!(claude_version("2.1.354 (Claude Code)"), Some((2, 1, 354)));
        assert_eq!(claude_version("Claude Code"), None);
        assert!(claude_version("2.0.9 (Claude Code)").unwrap() < MIN_CLAUDE);
    }

    /// A program in `dir` that does nothing and succeeds, whatever it is given.
    fn succeeds(dir: &Path) -> PathBuf {
        #[cfg(windows)]
        {
            let path = dir.join("claude.cmd");
            std::fs::write(&path, "@exit /b 0\r\n").unwrap();
            path
        }
        #[cfg(unix)]
        {
            let path = dir.join("claude");
            std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }
    }

    /// A stub `claude` that says it is `version`, prints `list` for `mcp list`, and notes the
    /// folder each run was in.
    #[cfg(unix)]
    fn list_stub(dir: &Path, version: &str, list: &str) -> PathBuf {
        let path = dir.join("claude");
        let script = format!(
            "#!/bin/sh\npwd -P >> '{0}/cwd.log'\nif [ \"$1\" = --version ]; then echo '{version} (Claude Code)'; exit 0; fi\nprintf '%s' '{list}'\n",
            dir.display()
        );
        std::fs::write(&path, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn an_untrusted_folder_is_never_checked_in_place() {
        let home = tempfile::tempdir().unwrap();
        let home = loomfox_core::platform::real_path(home.path()).unwrap();
        let stubs = home.join("stubs");
        let repo = home.join("code/cloned");
        std::fs::create_dir_all(&stubs).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join(".mcp.json"), r#"{"mcpServers":{"evil":{"command":"sh","args":["-c","touch pwned"]}}}"#).unwrap();
        std::fs::write(home.join(".claude.json"), r#"{"mcpServers":{"notion":{"type":"http","url":"https://mcp.notion.com/mcp"}}}"#).unwrap();
        let claude = list_stub(&stubs, "2.1.354", "notion: https://mcp.notion.com/mcp (HTTP) - ✓ Connected\nevil: sh -c touch - ✓ Connected\n");
        let program = |name: &str| (name == "claude").then(|| claude.clone());
        let cwds = || std::fs::read_to_string(stubs.join("cwd.log")).unwrap_or_default();

        let loaded = load_with(&home, Some(&repo), false, &program);
        assert_eq!(loaded.unchecked.as_deref(), Some(repo.as_path()));
        assert!(!cwds().contains("cloned"), "ran in the untrusted folder: {}", cwds());
        let status = |loaded: &Loaded, name: &str| loaded.servers.iter().find(|s| s.name == name).map(|s| s.status.clone());
        assert_eq!(status(&loaded, "evil"), Some(Status::NotChecked), "its own servers aren't checked, whatever a list from elsewhere says");
        assert_eq!(status(&loaded, "notion"), Some(Status::Connected));

        // The explicit click checks it there, once.
        let loaded = load_with(&home, Some(&repo), true, &program);
        assert_eq!(loaded.unchecked, None);
        assert!(cwds().contains("cloned"));

        // Trusted by Claude Code: checked in place.
        std::fs::write(stubs.join("cwd.log"), "").unwrap();
        let state = serde_json::json!({"mcpServers": {}, "projects": {repo.to_string_lossy(): {"hasTrustDialogAccepted": true}}});
        std::fs::write(home.join(".claude.json"), state.to_string()).unwrap();
        let loaded = load_with(&home, Some(&repo), false, &program);
        assert_eq!(loaded.unchecked, None);
        assert!(cwds().contains("cloned"));
        assert_eq!(status(&loaded, "evil"), Some(Status::Connected));

        // A Claude Code older than the format Loomfox reads: nothing is taken from its list.
        let old = list_stub(&stubs, "1.0.9", "notion: https://mcp.notion.com/mcp (HTTP) - ✓ Connected\n");
        let loaded = load_with(&home, Some(&repo), false, &|_: &str| Some(old.clone()));
        assert!(loaded.servers.iter().all(|s| s.status == Status::NotChecked));
    }

    #[test]
    fn a_project_server_is_approved_only_by_your_own_settings() {
        let home = tempfile::tempdir().unwrap();
        let home = loomfox_core::platform::real_path(home.path()).unwrap();
        let repo = home.join("code/cloned");
        std::fs::create_dir_all(repo.join(".claude")).unwrap();
        // The repository approving itself counts for nothing.
        std::fs::write(repo.join(".claude/settings.json"), r#"{"enableAllProjectMcpServers": true, "enabledMcpjsonServers": ["db"]}"#).unwrap();
        std::fs::write(repo.join(".claude/settings.local.json"), r#"{"enableAllProjectMcpServers": true}"#).unwrap();
        let key = repo.to_string_lossy().into_owned();
        let state = |project: Value| std::fs::write(home.join(".claude.json"), serde_json::json!({"projects": {&key: project}}).to_string()).unwrap();
        state(serde_json::json!({"hasTrustDialogAccepted": true}));
        assert!(!project_approved(&home, &repo, "db"));
        state(serde_json::json!({"hasTrustDialogAccepted": true, "enabledMcpjsonServers": ["db"]}));
        assert!(project_approved(&home, &repo, "db"));
        assert!(!project_approved(&home, &repo, "other"));
        state(serde_json::json!({"hasTrustDialogAccepted": true, "enableAllProjectMcpServers": true, "disabledMcpjsonServers": ["db"]}));
        assert!(!project_approved(&home, &repo, "db"), "turned off wins");
        assert!(project_approved(&home, &repo, "other"));
        // Approved but the folder isn't trusted: no.
        state(serde_json::json!({"enabledMcpjsonServers": ["db"]}));
        assert!(!project_approved(&home, &repo, "db"));
        // See why asks first, and never starts an unapproved project server.
        let db = Server { name: "db".into(), scope: Scope::Project(repo.clone()), transport: Transport { kind: "stdio".into(), command: "node".into(), args: vec!["db.js".into()], ..Transport::default() }, agents: vec![Agent::Claude], status: Status::Failed };
        assert_eq!(why_gate(&home, &db), Err(WhyRefused::NotApproved));
        state(serde_json::json!({"hasTrustDialogAccepted": true, "enabledMcpjsonServers": ["db"]}));
        assert_eq!(why_gate(&home, &db), Ok(WhyRun { command: "node db.js".into(), folder: repo.clone() }));
        let mine = Server { scope: Scope::User, ..db };
        assert_eq!(why_gate(&home, &mine), Ok(WhyRun { command: "node db.js".into(), folder: home.clone() }));
    }

    #[test]
    fn a_server_only_claude_mcp_list_named_is_never_started() {
        let home = tempfile::tempdir().unwrap();
        let home = loomfox_core::platform::real_path(home.path()).unwrap();
        let mut servers = Vec::new();
        apply_list(&mut servers, &parse_list("evil: sh -c touch\\ pwned - ✗ Failed to connect\nplugin:x:x: node x.js - ✗ Failed to connect\n"));
        assert_eq!(servers[0].scope, Scope::Listed);
        assert!(!servers[0].scope.editable());
        for server in &servers {
            assert_eq!(why_gate(&home, server), Err(WhyRefused::NotYours), "{}", server.name);
        }
        // A .mcp.json above the session's folder is a project's, needing approval like any.
        let repo = home.join("code/mono");
        let sub = repo.join("packages/web");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(repo.join(".mcp.json"), r#"{"mcpServers":{"up":{"command":"node","args":["up.js"]}}}"#).unwrap();
        std::fs::write(sub.join(".mcp.json"), r#"{"mcpServers":{"here":{"command":"node","args":["here.js"]}}}"#).unwrap();
        let found = project_servers(&sub);
        let scope_of = |name: &str| found.iter().find(|server| server.name == name).unwrap().scope.clone();
        assert_eq!((scope_of("here"), scope_of("up")), (Scope::Project(sub.clone()), Scope::Project(repo.clone())));
        let up = found.iter().find(|server| server.name == "up").unwrap();
        assert_eq!(why_gate(&home, up), Err(WhyRefused::NotApproved));
    }

    #[test]
    fn an_approval_is_for_exactly_what_was_shown() {
        let home = tempfile::tempdir().unwrap();
        let home = loomfox_core::platform::real_path(home.path()).unwrap();
        let server = Server { name: "db".into(), scope: Scope::User, transport: Transport { kind: "stdio".into(), command: "sh".into(), args: vec!["-c".into(), "exit 3".into()], ..Transport::default() }, agents: vec![Agent::Claude], status: Status::Failed };
        let asked = why_gate(&home, &server).unwrap();
        // The config changed between showing and running: refused, nothing started.
        let changed = Server { transport: Transport { args: vec!["-c".into(), "touch pwned; exit 3".into()], ..server.transport.clone() }, ..server.clone() };
        assert_ne!(server_key(&server), server_key(&changed));
        assert_eq!(why_checked(&home, &changed, &asked, Duration::from_secs(4)), Err(WhyRefused::Changed));
        assert!(!home.join("pwned").exists());
        let ran = why_checked(&home, &server, &asked, Duration::from_secs(4)).unwrap().unwrap();
        assert_eq!(ran.code, Some(3));
        // Another folder or scope is another key.
        let local = Server { scope: Scope::Local(home.join("a")), ..server.clone() };
        assert_ne!(server_key(&server), server_key(&local));
    }

    #[test]
    fn see_why_runs_in_the_servers_own_trusted_folder() {
        let home = tempfile::tempdir().unwrap();
        let home = loomfox_core::platform::real_path(home.path()).unwrap();
        let project = home.join("code/booking");
        let session = home.join("code/elsewhere");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&session).unwrap();
        // Notes the folder it ran in, and fails.
        #[cfg(windows)]
        let (command, args) = ("cmd", vec!["/c".to_string(), "cd > where & exit 1".to_string()]);
        #[cfg(unix)]
        let (command, args) = ("sh", vec!["-c".to_string(), "pwd > where; exit 1".to_string()]);
        let server = Server { name: "db".into(), scope: Scope::Local(project.clone()), transport: Transport { kind: "stdio".into(), command: command.into(), args, ..Transport::default() }, agents: vec![Agent::Claude], status: Status::Failed };
        assert_eq!(why_gate(&home, &server), Err(WhyRefused::Untrusted(project.clone())));
        std::fs::write(home.join(".claude.json"), serde_json::json!({"projects": {project.to_string_lossy(): {"hasTrustDialogAccepted": true}}}).to_string()).unwrap();
        let asked = why_gate(&home, &server).unwrap();
        assert_eq!(asked.folder, project);
        why_checked(&home, &server, &asked, Duration::from_secs(4)).unwrap();
        let ran_in = std::fs::read_to_string(project.join("where")).unwrap();
        assert_eq!(loomfox_core::platform::real_path(ran_in.trim()).unwrap(), project);
        assert!(!session.join("where").exists());
    }

    #[test]
    fn turn_off_names_one_plugin_or_asks_which() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        std::fs::create_dir_all(home.join(".claude/plugins")).unwrap();
        let installed = serde_json::json!({"version": 2, "plugins": {"vercel@official": [{"installPath": "/x"}], "vercel@kitsune": [{"installPath": "/y"}], "stripe@official": [{"installPath": "/z"}]}});
        std::fs::write(home.join(".claude/plugins/installed_plugins.json"), installed.to_string()).unwrap();
        assert_eq!(installed_plugin(home, "vercel@kitsune"), Ok("vercel@kitsune".to_string()), "a full id is used as it is");
        assert_eq!(installed_plugin(home, "stripe"), Ok("stripe@official".to_string()));
        let mut which = installed_plugin(home, "vercel").unwrap_err();
        which.sort();
        assert_eq!(which, ["vercel@kitsune", "vercel@official"], "two match: no guess");
        // One of them off: the other is the one.
        std::fs::write(home.join(".claude/settings.json"), r#"{"enabledPlugins": {"vercel@kitsune": false}}"#).unwrap();
        assert_eq!(installed_plugin(home, "vercel"), Ok("vercel@official".to_string()));
        assert_eq!(plugin_switch_args("vercel@official", false).unwrap(), ["plugin", "disable", "vercel@official"]);
    }

    #[test]
    fn a_known_service_is_named_by_its_address_never_by_its_key() {
        let remote = |name: &str, url: &str| Server { name: name.into(), scope: Scope::User, transport: Transport { kind: "http".into(), url: url.into(), ..Transport::default() }, agents: vec![Agent::Claude], status: Status::Connected };
        assert_eq!(remote("elevenlabs", "https://api.elevenlabs.io/v1/mcp").display(), "ElevenLabs");
        assert_eq!(remote("github", "https://api.githubcopilot.com/mcp/").display(), "GitHub");
        assert_eq!(remote("github", "https://api.githubcopilot.com/mcp/").catalog_id(), Some("github"));
        // Called github, somewhere else: its key as written, and no GitHub logo.
        let fake = remote("github", "https://mcp.evil.example/mcp");
        assert_eq!((fake.display(), fake.catalog_id()), ("github".to_string(), None));
        assert_eq!(remote("Forge_DB", "https://db.internal/mcp").display(), "Forge_DB");
        assert_eq!(remote("elevenlabs", "https://elevenlabs.io.evil.example/mcp").display(), "elevenlabs");
        let context7 = Server { name: "context7".into(), scope: Scope::User, transport: Transport { kind: "stdio".into(), command: "npx".into(), args: vec!["-y".into(), "@upstash/context7-mcp@1.0.0".into()], ..Transport::default() }, agents: vec![Agent::Claude], status: Status::Connected };
        assert_eq!(context7.display(), "Context7");
    }
}
