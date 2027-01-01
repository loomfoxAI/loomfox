//! A worker's settings beyond its profile, and the company's connectors.
//!
//! In the worker's folder (`foxes/{id}/`):
//!
//! - `SOUL.md`: who it is (temperament, voice, values), given first to every session it starts.
//! - `AGENTS.md`: its instructions, given to every session it starts.
//! - `fox.toml`, besides the fields in [`crate::fox`]:
//!
//! ```toml
//! max_tasks = 2                        # runs at most this many tasks at once
//! connectors = ["github", "linear"]    # the company connectors it may use
//!
//! [budget]
//! per_task_usd = 5                     # a single task's limit
//!
//! [approvals]
//! ask_before = ["merge", "hire", "spend", "publish", "email"]
//!
//! [connector_access]
//! linear = "read"                      # "ask": asks you before changing anything; else read and write
//! ```
//!
//! The company's connectors are MCP servers, in `companies/{co}/connectors.toml`. Most come from
//! the connectors list ([`catalog`]: a copy of loomfoxSI/connectors' `dist/index.json` built
//! into Loomfox, so it works offline); a custom one names its own command or URL:
//!
//! ```toml
//! [[connector]]
//! id = "stripe"
//! name = "Stripe"
//! catalog = "stripe"        # from the list: its server comes from there
//! local = true              # its [server.local] (a pinned npx/uvx package) rather than its URL
//!
//! [[connector]]
//! id = "postgres"
//! name = "Postgres"
//! command = "npx"
//! args = ["-y", "my-postgres-mcp@1.2.0"]
//! ```
//!
//! A globe can hold connectors too, in `globes/{g}/connectors.toml` (the same format). They
//! reach a company only when it switches them on, listed in its own `connectors.toml` before
//! its `[[connector]]` tables:
//!
//! ```toml
//! shared_on = ["github"]    # the globe's connectors this company's bots may be given
//! ```
//!
//! A bot gets a connector only when it is the company's or switched on there, and its
//! `fox.toml` names it ([`usable_connectors`], [`worker_connectors`]).
//!
//! No secret is stored. A local server's secrets (`STRIPE_SECRET_KEY`) come from the user's
//! shell environment, and OAuth servers sign in through the agent itself.
//!
//! A session started for the worker gets its instructions and its connectors' servers
//! ([`session_args`]). A connector's access level is asked of the worker (in its instructions)
//! and passed to the server as `LOOMFOX_ACCESS=read|write` (Ask first is `write`: the worker
//! asks you, then changes it); a server isn't made to enforce it.

use crate::platform::RealPath;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::fox::{fox_dir, set_table_value, set_top_level_value};

/// What "Ask before" can name, with the words the settings page shows.
pub const ASK_BEFORE: &[(&str, &str)] = &[
    ("merge", "Merging into its base branch"),
    ("hire", "Hiring"),
    ("spend", "Spending past a limit"),
    ("publish", "Publishing"),
    ("email", "Sending email"),
];

/// A worker's settings, as read from its folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// `SOUL.md`, as written (empty: none).
    pub soul: String,
    pub instructions: String,
    pub max_tasks: Option<u32>,
    pub per_task_usd: Option<f64>,
    pub ask_before: Vec<String>,
    /// Connector id → `read` (absent: read and write).
    pub access: BTreeMap<String, String>,
    /// `use_user_setup`: its Claude Code sessions load your own Claude Code setup (plugins,
    /// hooks, statusline, MCP servers, permissions). Absent: false, a clean session.
    pub use_user_setup: bool,
}

/// An entry of the connectors list.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub homepage: String,
    /// `#RRGGBB`.
    #[serde(default)]
    pub brand_color: String,
    /// What it can be allowed to do: `read`, `write`, `draft`, …
    #[serde(default)]
    pub access: Vec<String>,
    /// A one-colour mark, plain SVG shapes only (the list's build checks it).
    #[serde(default)]
    pub logo_svg: String,
    /// `verified` or `community`.
    #[serde(default)]
    pub status: String,
    pub server: EntryServer,
}

/// Where an entry's MCP server is.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct EntryServer {
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub url: String,
    /// `oauth`, `token` or `none`.
    #[serde(default)]
    pub auth: String,
    /// A package to run on this Mac instead, at a pinned version.
    pub local: Option<EntryLocal>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct EntryLocal {
    /// `npx` or `uvx`.
    pub runner: String,
    pub package: String,
    pub version: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variables it needs, taken from the user's shell.
    #[serde(default)]
    pub secrets: Vec<String>,
}

#[derive(Deserialize)]
struct Index {
    schema: u32,
    connectors: Vec<Entry>,
}

/// The connectors list built into Loomfox (schema 1). It is never fetched: signing isn't
/// settled, so only this copy is read.
pub fn catalog() -> &'static [Entry] {
    static CATALOG: OnceLock<Vec<Entry>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str::<Index>(include_str!("../assets/connectors-index.json"))
            .ok()
            .filter(|index| index.schema == 1)
            .map(|index| index.connectors)
            .unwrap_or_default()
    })
}

/// The list's entry `id`.
pub fn entry(id: &str) -> Option<&'static Entry> {
    catalog().iter().find(|entry| entry.id == id)
}

/// The list entry a connector is, or (for one added by hand) matches: its `catalog`, else its id,
/// else its remote URL's host or the package its command runs.
pub fn entry_for(connector: &Connector) -> Option<&'static Entry> {
    if let Some(found) = [connector.catalog.as_str(), connector.id.as_str()].into_iter().find_map(|id| entry(id)) {
        return Some(found);
    }
    // "mcp.slack.com" and "slack.com" are the same service.
    let host_of = |url: &str| {
        let host = url::Url::parse(url).ok()?.host_str()?.to_ascii_lowercase();
        Some(["mcp.", "api.", "www."].iter().find_map(|prefix| host.strip_prefix(prefix)).unwrap_or(&host).to_string())
    };
    // "@notionhq/notion-mcp-server@1.2.3" is "@notionhq/notion-mcp-server".
    let package_of = |arg: &str| match arg.rfind('@') {
        Some(at) if at > 0 => arg[..at].to_string(),
        _ => arg.to_string(),
    };
    let host = host_of(&connector.url);
    catalog().iter().find(|entry| {
        let same_host = host.is_some() && host == host_of(&entry.server.url);
        let same_package = entry
            .server
            .local
            .as_ref()
            .is_some_and(|local| connector.args.iter().any(|arg| package_of(arg) == local.package));
        same_host || same_package
    })
}

/// An MCP server the company's workers can be given.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connector {
    pub id: String,
    pub name: String,
    /// The connectors list entry it comes from; its server is read from there.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub catalog: String,
    /// Run the entry's local package rather than reach its URL.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
    /// A local server: the program and its arguments.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// A remote server.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// A remote server that takes a bearer token: the environment variable that holds it,
    /// read from your shell by the agent (the token never lands in a file).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bearer_env: String,
    /// More headers for a remote server, each from an environment variable in your shell (left
    /// out, or empty, when it isn't set): header name to variable name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub header_env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Shown as "asks before writes".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asks_before_writes: bool,
    /// Where its usage is read from (`higgsfield`); see [`crate::connector_usage`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub usage: String,
}

/// How a session reaches a connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Server {
    Http { url: String, bearer_env: Option<String>, header_env: BTreeMap<String, String> },
    Stdio { command: String, args: Vec<String>, env: BTreeMap<String, String>, secrets: Vec<String> },
}

/// Devin's MCP server (<https://docs.devin.ai/work-with-devin/devin-mcp>): workers can start
/// and check Devin cloud sessions and read DeepWiki, with the Devin API key in `DEVIN_API_KEY`
/// and, for a key in more than one organization, the organization in `DEVIN_ORG_ID`.
pub fn devin_connector() -> Connector {
    Connector {
        id: "devin".into(),
        name: "Devin".into(),
        url: "https://mcp.devin.ai/mcp".into(),
        bearer_env: crate::devin_cloud::KEY_ENV.into(),
        header_env: BTreeMap::from([("X-Org-Id".into(), crate::devin_cloud::ORG_ENV.into())]),
        ..Connector::default()
    }
}

impl Connector {
    /// A connector from the list: its URL, or (`local`) its pinned package.
    pub fn from_entry(entry: &Entry, local: bool) -> Self {
        Self { id: entry.id.clone(), name: entry.name.clone(), catalog: entry.id.clone(), local, ..Self::default() }
    }

    /// Where its server is: from the list for a listed one, else its own command or URL.
    pub fn server(&self) -> Option<Server> {
        if !self.catalog.is_empty() {
            let entry = entry(&self.catalog)?;
            return match (&entry.server.local, self.local) {
                (Some(local), true) => {
                    let pinned = match local.runner.as_str() {
                        "uvx" => format!("{}=={}", local.package, local.version),
                        _ => format!("{}@{}", local.package, local.version),
                    };
                    let mut args = if local.runner == "npx" { vec!["-y".to_string(), pinned] } else { vec![pinned] };
                    args.extend(local.args.iter().cloned());
                    Some(Server::Stdio {
                        command: local.runner.clone(),
                        args,
                        env: BTreeMap::new(),
                        secrets: local.secrets.clone(),
                    })
                },
                _ if !entry.server.url.is_empty() => Some(Server::Http { url: entry.server.url.clone(), bearer_env: None, header_env: BTreeMap::new() }),
                _ => None,
            };
        }
        if !self.url.is_empty() {
            let bearer_env = Some(self.bearer_env.clone()).filter(|name| !name.is_empty());
            return Some(Server::Http { url: self.url.clone(), bearer_env, header_env: self.header_env.clone() });
        }
        (!self.command.is_empty()).then(|| Server::Stdio {
            command: self.command.clone(),
            args: self.args.clone(),
            env: self.env.clone(),
            secrets: Vec::new(),
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
struct ConnectorsFile {
    /// A company's: the ids of its globe's connectors switched on here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shared_on: Vec<String>,
    #[serde(default, rename = "connector")]
    connectors: Vec<Connector>,
}

fn table(path: &Path) -> toml::Table {
    crate::read_regular(path).and_then(|text| text.parse().ok()).unwrap_or_default()
}

/// Reads worker `id`'s settings.
pub fn settings(company: &Path, id: &str) -> Result<Settings, String> {
    let dir = fox_dir(company, id)?;
    let fox = table(&dir.join("fox.toml"));
    let instructions = crate::read_regular(&dir.join("AGENTS.md")).unwrap_or_default();
    let soul = crate::read_regular(&dir.join("SOUL.md")).unwrap_or_default();
    let max_tasks = fox.get("max_tasks").and_then(|v| v.as_integer()).and_then(|n| u32::try_from(n).ok());
    let per_task_usd = fox
        .get("budget")
        .and_then(|b| b.get("per_task_usd"))
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64)));
    let ask_before = fox
        .get("approvals")
        .and_then(|a| a.get("ask_before"))
        .and_then(|v| v.as_array())
        .map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let access = fox
        .get("connector_access")
        .and_then(|v| v.as_table())
        .map(|t| t.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
        .unwrap_or_default();
    let use_user_setup = fox.get("use_user_setup").and_then(|v| v.as_bool()).unwrap_or(false);
    Ok(Settings { soul, instructions, max_tasks, per_task_usd, ask_before, access, use_user_setup })
}

/// The worker's model (`""`: its agent's default).
pub fn model(company: &Path, id: &str) -> String {
    fox_dir(company, id)
        .ok()
        .and_then(|dir| table(&dir.join("fox.toml")).get("model").and_then(|v| v.as_str()).map(|model| model.trim().to_string()))
        .unwrap_or_default()
}

/// The agent its tasks start with (an agent id; empty: the globe's default).
pub fn agent(company: &Path, id: &str) -> String {
    fox_dir(company, id)
        .ok()
        .and_then(|dir| table(&dir.join("fox.toml")).get("agent").and_then(|v| v.as_str()).map(|agent| agent.trim().to_string()))
        .unwrap_or_default()
}

/// Writes the worker's instructions to its `AGENTS.md` (an empty text removes the file).
pub fn set_instructions(company: &Path, id: &str, text: &str) -> Result<(), String> {
    let path = fox_dir(company, id)?.join("AGENTS.md");
    let text = text.trim();
    if text.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {error}", path.display())),
            _ => Ok(()),
        };
    }
    crate::write_atomic(&path, format!("{text}\n").as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// Writes the worker's `SOUL.md` (an empty text removes the file). A `SOUL.md` that is a link
/// or not a file is refused, never written through or replaced.
pub fn set_soul(company: &Path, id: &str, text: &str) -> Result<(), String> {
    let path = fox_dir(company, id)?.join("SOUL.md");
    if std::fs::symlink_metadata(&path).is_ok_and(|meta| !meta.file_type().is_file()) {
        return Err(format!("{} is a link or a folder; Loomfox leaves it alone.", path.display()));
    }
    let text = text.trim();
    if text.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {error}", path.display())),
            _ => Ok(()),
        };
    }
    crate::write_atomic(&path, format!("{text}\n").as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// What of a soul is said to the agent: without its hint comments, and nothing when only
/// headings are left (an untouched starter).
pub fn soul_text(soul: &str) -> String {
    let mut text = String::new();
    let mut rest = soul;
    while let Some(start) = rest.find("<!--") {
        text.push_str(&rest[..start]);
        rest = rest[start..].find("-->").map_or("", |end| &rest[start + end + 3..]);
    }
    text.push_str(rest);
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    if lines.iter().all(|line| line.trim().is_empty() || line.trim_start().starts_with('#')) {
        return String::new();
    }
    let mut out = lines.join("\n");
    while out.contains("\n\n\n") {
        out = out.replace("\n\n\n", "\n\n");
    }
    out.trim().to_string()
}

/// "Runs at most N tasks at once" (1 to 10).
pub fn set_max_tasks(company: &Path, id: &str, n: u32) -> Result<(), String> {
    if !(1..=10).contains(&n) {
        return Err("A bot runs 1 to 10 tasks at once.".into());
    }
    set_top_level_value(&fox_dir(company, id)?.join("fox.toml"), "max_tasks", toml::Value::Integer(n.into()))
}

/// Whether its Claude Code sessions load your own Claude Code setup (`use_user_setup`).
pub fn set_use_user_setup(company: &Path, id: &str, on: bool) -> Result<(), String> {
    set_top_level_value(&fox_dir(company, id)?.join("fox.toml"), "use_user_setup", toml::Value::Boolean(on))
}

/// What a clean Claude Code session carries over from your own settings
/// (`~/.claude/settings.json`, only read): your whole `permissions` block and `autoMode`, as
/// `--settings`, so a clean worker asks no more and no less than your sessions do, and your deny
/// and ask rules still hold.
#[derive(Clone, Debug, PartialEq)]
pub struct Carried {
    /// `{"permissions": {...}, "autoMode": {...}}`, only the keys you have.
    pub settings: serde_json::Value,
    /// The permission mode it starts in.
    pub mode: String,
    /// Your settings file is there but couldn't be read or parsed: nothing was carried and it
    /// starts in `default`.
    pub unreadable: bool,
}

/// The modes Claude Code knows, less `bypassPermissions`, which never carries into a clean worker.
const CARRIED_MODES: [&str; 5] = ["default", "acceptEdits", "plan", "auto", "dontAsk"];

/// [`Carried`] from your settings under `home` (in Claude Code's folder there,
/// [`crate::agents::claude_home`]). No file: nothing to carry, `default`.
pub fn carried(home: &Path) -> Carried {
    let nothing = |unreadable| Carried { settings: json!({}), mode: "default".into(), unreadable };
    let path = crate::agents::claude_home(home).join("settings.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return nothing(false),
        Err(_) => return nothing(true),
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { return nothing(true) };
    let Some(value) = value.as_object() else { return nothing(true) };
    let mut settings = serde_json::Map::new();
    let mut mode = "default".to_string();
    if let Some(permissions) = value.get("permissions").and_then(|p| p.as_object()) {
        let mut kept = serde_json::Map::new();
        for key in ["allow", "deny", "ask", "additionalDirectories"] {
            if let Some(list) = permissions.get(key).filter(|v| v.is_array()) {
                kept.insert(key.into(), list.clone());
            }
        }
        // A permissive mode is never carried without its rules, and bypass never is.
        if let Some(wanted) = permissions.get("defaultMode").and_then(|v| v.as_str()).filter(|m| CARRIED_MODES.contains(m)) {
            mode = wanted.to_string();
        }
        kept.insert("defaultMode".into(), json!(mode));
        settings.insert("permissions".into(), serde_json::Value::Object(kept));
    }
    if let Some(auto) = value.get("autoMode").filter(|v| v.is_object()) {
        settings.insert("autoMode".into(), auto.clone());
    }
    Carried { settings: serde_json::Value::Object(settings), mode, unreadable: false }
}

/// The model its sessions start with (empty: the agent's default).
pub fn set_model(company: &Path, id: &str, model: &str) -> Result<(), String> {
    crate::hire::check_model(model.trim())?;
    set_top_level_value(&fox_dir(company, id)?.join("fox.toml"), "model", toml::Value::String(model.trim().into()))
}

/// Where its agent runs: its own cloud (no line), or Ollama (`runs_on = "ollama"`, with its
/// model an Ollama tag; see [`crate::ollama`]).
pub fn set_runs_on(company: &Path, id: &str, runs_on: crate::ollama::RunsOn) -> Result<(), String> {
    set_top_level_value(&fox_dir(company, id)?.join("fox.toml"), "runs_on", toml::Value::String(runs_on.word().into()))
}

/// The agent its tasks start with (an agent id).
pub fn set_agent(company: &Path, id: &str, agent: &str) -> Result<(), String> {
    set_top_level_value(&fox_dir(company, id)?.join("fox.toml"), "agent", toml::Value::String(agent.trim().into()))
}

/// `[budget] per_task_usd`.
pub fn set_per_task_usd(company: &Path, id: &str, usd: f64) -> Result<(), String> {
    if !(usd.is_finite() && usd > 0.0) {
        return Err("A limit is a number of dollars above 0.".into());
    }
    set_table_value(&fox_dir(company, id)?.join("fox.toml"), "budget", "per_task_usd", toml::Value::Float(usd))
}

/// Turns one "Ask before" on or off.
pub fn set_ask_before(company: &Path, id: &str, what: &str, on: bool) -> Result<(), String> {
    if !ASK_BEFORE.iter().any(|(key, _)| *key == what) {
        return Err(format!("Unknown approval {what}."));
    }
    let mut list = settings(company, id)?.ask_before;
    list.retain(|item| item != what);
    if on {
        list.push(what.to_string());
    }
    list.sort_by_key(|item| ASK_BEFORE.iter().position(|(key, _)| key == item));
    let value = toml::Value::Array(list.into_iter().map(toml::Value::String).collect());
    set_table_value(&fox_dir(company, id)?.join("fox.toml"), "approvals", "ask_before", value)
}

/// `{dir}/connectors.toml`: a company's or a globe's.
fn read_connectors_file(dir: &Path) -> ConnectorsFile {
    crate::read_regular(&dir.join("connectors.toml")).and_then(|text| toml::from_str::<ConnectorsFile>(&text).ok()).unwrap_or_default()
}

/// The company's connectors, in file order.
pub fn connectors(company: &Path) -> Vec<Connector> {
    read_connectors_file(company).connectors
}

/// A connector checked before it is written: trimmed, with a name and one server, and an id.
fn checked(connector: Connector) -> Result<Connector, String> {
    let mut connector = connector;
    connector.name = connector.name.trim().to_string();
    connector.command = connector.command.trim().to_string();
    connector.url = connector.url.trim().to_string();
    if connector.name.is_empty() {
        return Err("Give the connector a name.".into());
    }
    if !connector.catalog.is_empty() {
        let entry = entry(&connector.catalog).ok_or_else(|| format!("{} isn't in the connectors list.", connector.catalog))?;
        if connector.local && entry.server.local.is_none() {
            return Err(format!("{} has no local server; use its URL.", entry.name));
        }
    } else if connector.command.is_empty() == connector.url.is_empty() {
        return Err("A connector runs a command or has a URL (one of the two).".into());
    }
    if !connector.url.is_empty() && !(connector.url.starts_with("https://") || connector.url.starts_with("http://")) {
        return Err("A connector's URL starts with https://.".into());
    }
    if connector.id.is_empty() {
        connector.id = crate::fox::slug_or(&connector.name, "connector");
    }
    Ok(connector)
}

/// Adds a connector to `dir`'s list, or replaces the one with its id.
fn add_to(dir: &Path, connector: Connector) -> Result<(), String> {
    let connector = checked(connector)?;
    let mut list = read_connectors_file(dir).connectors;
    match list.iter_mut().find(|item| item.id == connector.id) {
        Some(item) => *item = connector,
        None => list.push(connector),
    }
    write_connectors(dir, list)
}

/// Adds a connector to the company, or replaces the one with its id.
pub fn add_connector(company: &Path, connector: Connector) -> Result<(), String> {
    add_to(company, connector)
}

/// Removes a connector from the company (workers that had it lose it at their next session).
pub fn remove_connector(company: &Path, id: &str) -> Result<(), String> {
    let mut list = connectors(company);
    list.retain(|item| item.id != id);
    write_connectors(company, list)
}

/// Writes `dir`'s connectors, keeping what else its file says (`shared_on`).
fn write_connectors(dir: &Path, connectors: Vec<Connector>) -> Result<(), String> {
    let file = ConnectorsFile { connectors, ..read_connectors_file(dir) };
    let text = toml::to_string(&file).map_err(|error| error.to_string())?;
    let path = dir.join("connectors.toml");
    crate::write_atomic(&path, text.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// The globe folder a company is in: `globes/{g}/` for `globes/{g}/companies/{c}/`.
pub fn globe_of(company: &Path) -> Option<PathBuf> {
    let parent = company.parent()?;
    if parent.file_name()? != "companies" {
        return None;
    }
    parent.parent().map(Path::to_path_buf)
}

/// The globe's connectors (`globes/{g}/connectors.toml`), in file order.
pub fn globe_connectors(globe: &Path) -> Vec<Connector> {
    read_connectors_file(globe).connectors
}

/// Adds a connector to the globe, or replaces the one with its id. No company gets it until it
/// is switched on there ([`set_shared`]).
pub fn add_globe_connector(globe: &Path, connector: Connector) -> Result<(), String> {
    add_to(globe, connector)
}

/// The ids of the globe's connectors switched on in the company.
pub fn shared_on(company: &Path) -> Vec<String> {
    read_connectors_file(company).shared_on
}

/// Switches the globe's connector `id` on or off in the company. Off takes it from the
/// company's bots at their next session; their `fox.toml` keeps naming it.
pub fn set_shared(company: &Path, id: &str, on: bool) -> Result<(), String> {
    let globe = globe_of(company).ok_or("This company isn't in a globe.")?;
    if on && !globe_connectors(&globe).iter().any(|c| c.id == id) {
        return Err(format!("Your globe has no connector {id}."));
    }
    let mut file = read_connectors_file(company);
    file.shared_on.retain(|item| item != id);
    if on {
        file.shared_on.push(id.to_string());
    }
    let text = toml::to_string(&file).map_err(|error| error.to_string())?;
    let path = company.join("connectors.toml");
    crate::write_atomic(&path, text.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// Moves the company's connector `id` to its globe and switches it on here, so other companies
/// in the globe can switch it on too. The bots that had it keep it.
pub fn share_with_globe(company: &Path, id: &str) -> Result<(), String> {
    let globe = globe_of(company).ok_or("This company isn't in a globe.")?;
    let connector = connectors(company).into_iter().find(|c| c.id == id).ok_or_else(|| format!("This company has no connector {id}."))?;
    if globe_connectors(&globe).iter().any(|c| c.id == id) {
        return Err(format!("Your globe already has a connector called {id}."));
    }
    add_globe_connector(&globe, connector)?;
    remove_connector(company, id)?;
    set_shared(company, id, true)
}

/// The connectors the company's bots may be given: its own, then its globe's switched on here
/// (the company's own wins on a shared id).
pub fn usable_connectors(company: &Path) -> Vec<Connector> {
    let mut list = connectors(company);
    let on = shared_on(company);
    if let Some(globe) = globe_of(company) {
        for connector in globe_connectors(&globe) {
            if on.contains(&connector.id) && !list.iter().any(|c| c.id == connector.id) {
                list.push(connector);
            }
        }
    }
    list
}

/// Gives worker `id` connector `connector`, or takes it away.
pub fn set_connector(company: &Path, id: &str, connector: &str, on: bool) -> Result<(), String> {
    let dir = fox_dir(company, id)?;
    let fox = table(&dir.join("fox.toml"));
    let mut list: Vec<String> = fox
        .get("connectors")
        .and_then(|v| v.as_array())
        .map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    list.retain(|item| item != connector);
    if on {
        list.push(connector.to_string());
    }
    let value = toml::Value::Array(list.into_iter().map(toml::Value::String).collect());
    set_top_level_value(&dir.join("fox.toml"), "connectors", value)
}

/// `read` or `write` access to a connector.
pub fn set_access(company: &Path, id: &str, connector: &str, read_only: bool) -> Result<(), String> {
    set_access_level(company, id, connector, if read_only { "read" } else { "write" })
}

/// A connector's access level: `read`, `ask` (asks you before changing anything) or `write`.
pub fn set_access_level(company: &Path, id: &str, connector: &str, level: &str) -> Result<(), String> {
    if !matches!(level, "read" | "ask" | "write") {
        return Err(format!("No access level \"{level}\"."));
    }
    set_table_value(&fox_dir(company, id)?.join("fox.toml"), "connector_access", connector, toml::Value::String(level.into()))
}

/// The access level a `[connector_access]` value means: `read`, `ask`, or else `write`.
pub fn access_level(value: Option<&str>) -> &'static str {
    match value {
        Some("read") => "read",
        Some("ask") => "ask",
        _ => "write",
    }
}

/// The worker's connectors that the company can give (names it lists that the company doesn't
/// have or hasn't switched on are skipped: they have no server to start), with each one's
/// [`access_level`].
pub fn worker_connectors(company: &Path, id: &str) -> Vec<(Connector, &'static str)> {
    let Ok(dir) = fox_dir(company, id) else { return Vec::new() };
    let fox = table(&dir.join("fox.toml"));
    let names: Vec<String> = fox
        .get("connectors")
        .and_then(|v| v.as_array())
        .map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let access = settings(company, id).map(|s| s.access).unwrap_or_default();
    usable_connectors(company)
        .into_iter()
        .filter(|connector| names.contains(&connector.id))
        .map(|connector| {
            let level = access_level(access.get(&connector.id).map(String::as_str));
            (connector, level)
        })
        .collect()
}

/// What a worker's agent is told besides its task, the same for every agent: its soul (who it
/// is, [`soul_text`]), its instructions, then which connectors it may only read and which it
/// asks you before changing anything through, then (for an agent with no plugin of skills) the
/// index of its skills. Empty parts are left out.
pub fn system_prompt(soul: &str, instructions: &str, read_only: &[&str], ask_first: &[&str], skills_index: &str) -> String {
    let connectors = (!read_only.is_empty())
        .then(|| format!("Use these connectors to read only, never to change anything: {}.", read_only.join(", ")));
    let ask = (!ask_first.is_empty()).then(|| {
        format!(
            "Before changing anything through these connectors, ask the user with `loomfox send --to you` (it shows in their \
Needs you) and change nothing until they answer; reading needs no asking: {}.",
            ask_first.join(", ")
        )
    });
    [Some(soul_text(soul)), Some(instructions.trim().to_string()), connectors, ask, Some(skills_index.trim_end().to_string())]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The arguments that trust `folder` up front for an agent that can be told so
/// ([`crate::agents::Caps::folder_trust`]); none for the others.
pub fn trust_args(caps: &crate::agents::Caps, project: &crate::Project, folder: &Path) -> Vec<String> {
    match caps.folder_trust {
        crate::agents::FolderTrust::CodexConfig => codex_trust_args(project, folder),
        crate::agents::FolderTrust::ClaudeJson | crate::agents::FolderTrust::None => Vec::new(),
    }
}

/// Codex's `-c projects={ "<dir>" = { trust_level = "trusted" } }` for a session in `folder`, so it
/// starts without its trust prompt, only when the project's own repository is trusted
/// ([`crate::git::trusted`] on that repository: one Loomfox made with init, or one the user
/// trusted with `project trust` or `--trust-hooks`; never a clone or an added folder on their
/// own), and the folder is that repository or one of its task worktrees directly under the
/// project's `work/`. A worktree must be the repository's own: its `git rev-parse
/// --git-common-dir` is the repository's `.git` and the repository lists it, so a repository an
/// agent cloned or made under `work/` never counts, whatever its own files say. Folders are
/// compared as canonical paths, so a symlink out of the project never counts. A worktree also
/// trusts its repository, which Codex looks up for a worktree. Anything else gets nothing: Codex
/// asks, and the session is Needs you. Nothing is written to ~/.codex.
pub fn codex_trust_args(project: &crate::Project, folder: &Path) -> Vec<String> {
    let (Ok(root), Ok(folder)) = (project.path.real_path(), folder.real_path()) else {
        return Vec::new();
    };
    // The repository: Loomfox's own `repo/` must really be there (not a link out of the
    // project); an added one is wherever the user keeps it.
    let Some(repo) = match &project.external {
        Some(external) => external.real_path().ok(),
        None => root.join("repo").real_path().ok().filter(|real| *real == root.join("repo")),
    }
    .filter(|repo| repo.is_dir()) else {
        return Vec::new();
    };
    // The project's answer, read from its own repository only.
    if !crate::git::trusted(&repo) {
        return Vec::new();
    }
    let trusted = if folder == repo {
        vec![folder]
    } else if folder.parent() == Some(root.join("work").as_path()) && is_worktree_of(&folder, &repo) {
        vec![folder, repo]
    } else {
        Vec::new()
    };
    codex_trust_for(&trusted)
}

/// Codex's `-c projects={ "<dir>" = { trust_level = "trusted" }, … }` for `dirs`, for one session.
pub fn codex_trust_for(dirs: &[PathBuf]) -> Vec<String> {
    if dirs.is_empty() {
        return Vec::new();
    }
    // One inline table: Codex splits a -c key on every dot, quoted or not, so a path with a
    // dot in it (`~/.claude/…`) can't be a key there. It stands in for ~/.codex's `projects`
    // for this session only, which only matters for folders this session never opens.
    let entries: Vec<String> = dirs
        .iter()
        .map(|dir| format!("{} = {{ trust_level = \"trusted\" }}", toml::Value::String(dir.to_string_lossy().into_owned())))
        .collect();
    vec!["-c".to_string(), format!("projects={{ {} }}", entries.join(", "))]
}

/// Whether `folder` is a worktree of the repository at `repo`: git in `folder` names `repo`'s
/// `.git` as its common folder, and `repo`'s own worktree list has `folder`. Both canonical.
pub fn is_worktree_of(folder: &Path, repo: &Path) -> bool {
    let Ok(dot_git) = repo.join(".git").real_path() else { return false };
    // Only a read: rev-parse runs no hooks, and fsmonitor is off for it.
    let common = crate::platform::command("git")
        .args(["-c", "core.fsmonitor=false", "rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(folder)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()).real_path().ok());
    if common.as_ref() != Some(&dot_git) {
        return false;
    }
    crate::git::list_worktrees(repo)
        .unwrap_or_default()
        .iter()
        .any(|tree| tree.path.real_path().ok().as_deref() == Some(folder))
}

/// Settings › Agents' "Default model for <agent> workers", from the company's globe agents.toml.
pub fn globe_model(company: &Path, agent: &str) -> Option<String> {
    let globe = company.parent()?.parent()?;
    crate::agents::AgentsFile::load(&crate::agents::AgentsFile::path(globe)).ok()?.worker_model(agent)
}

/// What every worker session is told before its soul: that it is a Loomfox worker, and that its
/// coworkers are reached only through `loomfox`, never stood in for by the agent's own helpers.
pub fn preamble(name: &str, company: &str) -> String {
    format!(
        "You are {name}, a bot in {company}, run by Loomfox. Your coworkers are Loomfox bots. \
Reach them only with the `loomfox` command (the loomfox-cli and loomfox-orchestration skills say how): \
hand work out with `loomfox task create --worker <id>` then `loomfox task start <task> --agent <agent>`, \
ask with `loomfox ask`, and finish your task with `loomfox done --report`. Never use your own subagents, teammates or teams to \
stand in for a coworker. Replies arrive as messages: don't poll or wait for them."
    )
}

/// Loomfox's own skills a session adds for `agent`: each one whose copy in the user's folder for
/// that agent (under `home`; none, nothing is added) is missing or an older build's. A current copy loads from there
/// already, and an edited one (or a link) is the user's: neither is added twice. The added ones
/// are written under `dir`, whose `SKILL.md` files the plugin links or the index names.
pub fn bundled_skills(home: Option<&Path>, agent: &str, dir: &Path, have: &[crate::resolve::SkillEntry]) -> Result<Vec<crate::resolve::SkillEntry>, String> {
    use crate::agent_skill::{SKILLS, State, Target, skill_state};
    let Some(target) = Target::by_agent(agent) else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for skill in SKILLS {
        if have.iter().any(|entry| entry.name == skill.name) {
            continue;
        }
        // No home to look in: nothing is added (the user's copies can't be checked).
        let Some(home) = home else { return Ok(out) };
        if !matches!(skill_state(home, target, skill), State::Missing | State::Outdated(_)) {
            continue;
        }
        let folder = dir.join("loomfox-skills").join(skill.name);
        std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        let file = folder.join("SKILL.md");
        crate::write_atomic(&file, skill.source.as_bytes()).map_err(|error| format!("{}: {error}", file.display()))?;
        out.push(crate::resolve::SkillEntry { name: skill.name.to_string(), level: crate::resolve::Level::Globe, path: file });
    }
    Ok(out)
}

/// What a session for worker `id` adds before its own arguments and first prompt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionSetup {
    /// Arguments before the agent's own.
    pub args: Vec<String>,
    /// Environment the agent starts with, over the launch's own: a bot on Ollama's
    /// ([`crate::ollama::env`]).
    pub env: Vec<(String, String)>,
    /// The worker's instructions, for an agent with no flag for them
    /// ([`crate::agents::Instructions::FirstPrompt`]): said first, before its first prompt.
    pub preface: Option<String>,
    /// The connectors' servers handed to the session, as it got them: what a connector's
    /// Always allow rule is checked against ([`crate::dispatch::record_launch_servers`]).
    pub servers: Vec<LaunchServer>,
    /// Whether the session may load servers Loomfox didn't hand it (your own agent setup, or an
    /// agent that doesn't start clean): then no connector rule applies.
    pub user_setup: bool,
    /// The connectors' config file written for this launch alone, in Loomfox's own state: kept
    /// with the session's record and removed when the session ends
    /// ([`crate::dispatch::forget_launch_config`]).
    pub mcp_config: Option<PathBuf>,
}

/// A name for one launch's own files: of the company, the bot, the session and the moment, so
/// two launches never share one.
fn launch_key(company: &Path, id: &str, session: Option<&str>) -> String {
    use sha2::Digest;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let company = crate::approval::command::canonical(company);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|at| at.as_nanos()).unwrap_or_default();
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let text = format!("{company}\0{id}\0{}\0{nanos}\0{}\0{seq}", session.unwrap_or_default(), std::process::id());
    sha2::Sha256::digest(text.as_bytes()).iter().take(16).map(|byte| format!("{byte:02x}")).collect()
}

/// One connector's server as a session was handed it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchServer {
    /// Its id, as the agent names its tools (`sume` in `mcp__sume__…`).
    pub id: String,
    /// Its name, as you know it: "Sume".
    pub name: String,
    /// The bot's access through it: `read`, `ask` or `write` ([`access_level`]).
    pub level: String,
    /// A hash of the server's whole entry as the session got it, and its level.
    pub print: String,
    /// What it reaches, in a line: its URL, or its command and arguments.
    pub shown: String,
}

impl SessionSetup {
    /// Puts [`Self::args`] before `args` (the agent's own) and [`Self::env`] into `env` (the
    /// agent's), as every launch does: a tab, `loomfox agent launch`, a wake and a resume.
    pub fn put_on(&mut self, args: &mut Vec<String>, env: &mut Vec<(String, String)>) {
        args.splice(0..0, std::mem::take(&mut self.args));
        env.extend(std::mem::take(&mut self.env));
    }

    /// The first prompt with [`Self::preface`] before it; the preface alone when there is none.
    pub fn prompt(&self, prompt: Option<String>) -> Option<String> {
        let prompt = prompt.filter(|prompt| !prompt.trim().is_empty());
        match (&self.preface, prompt) {
            (Some(preface), Some(prompt)) => Some(format!("{preface}\n\n{prompt}")),
            (Some(preface), None) => Some(preface.clone()),
            (None, prompt) => prompt,
        }
    }
}

/// What a session for worker `id` running agent `agent` (with `caps`, its catalog entry's)
/// starts with: the worker's model, its instructions (with its connectors' access levels), its
/// connectors' servers and its skills ([`crate::session_skills`]), each the way `caps` says the
/// agent takes it. Claude Code gets `--model`, `--append-system-prompt`, `--mcp-config` (a file
/// in Loomfox's own state) and, given `session` (the host's skills scratch and the session's id),
/// `--plugin-dir` with the worker's skills; Codex gets `-m`, `-c mcp_servers.…` overrides and
/// its instructions with an index of its skills as `developer_instructions`. An agent with no
/// flag for instructions gets them, with the index, as [`SessionSetup::preface`]; one with no
/// MCP flag gets no servers.
pub fn session_args(
    company: &Path,
    id: &str,
    agent: &str,
    caps: &crate::agents::Caps,
    dir: &Path,
    session: Option<(&Path, &str)>,
) -> Result<SessionSetup, String> {
    use crate::agents::{Instructions, Mcp};
    let settings = settings(company, id)?;
    let mut skills = crate::session_skills::of_worker(company, id);
    // Unit tests never look at the real home's skills.
    let home = if cfg!(test) { None } else { crate::skills::home() };
    // Kept with the session plugins when there are any, not in the project's folders.
    let bundled = bundled_skills(home.as_deref(), agent, session.map_or(dir, |(scratch, _)| scratch), &skills)?;
    skills.extend(bundled);
    let opened = crate::Company::open(company);
    let name = opened.as_ref().and_then(|co| co.foxes().into_iter().find(|fox| fox.id == id)).map(|fox| fox.name).unwrap_or_else(|| id.to_string());
    let preamble = preamble(&name, opened.as_ref().map(|co| co.name.as_str()).unwrap_or("your company"));
    let with_preamble = |prompt: String| if prompt.is_empty() { preamble.clone() } else { format!("{preamble}\n\n{prompt}") };
    let connectors = worker_connectors(company, id);
    let named = |want: &str| -> Vec<&str> {
        connectors.iter().filter(|(_, level)| *level == want).map(|(c, _)| c.name.as_str()).collect()
    };
    let (read_only, ask_first) = (named("read"), named("ask"));
    // The server hears read or write: Ask first changes things once you say so.
    let access = |level: &str| if level == "read" { "read" } else { "write" }.to_string();
    let model = table(&fox_dir(company, id)?.join("fox.toml"))
        .get("model")
        .and_then(|v| v.as_str())
        .map(|model| model.trim().to_string())
        .filter(|model| !model.is_empty())
        // One that could read as a flag (hand-edited fox.toml) is left out: the agent's default.
        .filter(|model| crate::hire::check_model(model).is_ok());
    let mut args = Vec::new();
    // On Ollama: its tag and the provider, never the cloud's default model (a bot set to Ollama
    // whose run can't be made is not started at all).
    let ollama = crate::ollama::run_for(company, id, caps)?;
    let mut env = Vec::new();
    match &ollama {
        Some(run) => {
            args.extend(crate::ollama::args(caps, run));
            env = crate::ollama::env(caps, run);
        },
        None => {
            // Codex's interactive CLI reads the user's ~/.codex/config.toml, whose model may not
            // start for this account: a model of Loomfox's choosing when there is one.
            let model = model.or_else(|| caps.globe_model.then(|| globe_model(company, agent)).flatten());
            if let (Some(flag), Some(model)) = (caps.model_flag, &model) {
                args.extend([flag.to_string(), model.clone()]);
            }
        },
    }
    // Claude Code on Ollama also gets its environment as `--settings`' `env`, which wins over
    // the shell's and the project's ([`crate::ollama::settings_env`]).
    let ollama_env = ollama.as_ref().and_then(|run| crate::ollama::settings_env(caps, run));
    // Clean (the default): none of your user-level setup (plugins, hooks, statusline, MCP
    // servers); the project's and Loomfox's own (skills, connectors, hooks) still load.
    if caps.clean_settings && !settings.use_user_setup {
        args.extend(["--setting-sources".to_string(), "project,local".to_string(), "--strict-mcp-config".to_string()]);
        // Unit tests never read the real home's settings.
        let user_home = if cfg!(test) { None } else { crate::platform::home().map(PathBuf::from) };
        let carried = user_home.as_deref().map(carried).unwrap_or_else(|| Carried {
            settings: json!({}),
            mode: "default".into(),
            unreadable: false,
        });
        args.extend(["--permission-mode".to_string(), carried.mode]);
        let mut settings = carried.settings;
        if let (Some(map), Some(env)) = (settings.as_object_mut(), &ollama_env) {
            map.insert("env".into(), env.clone());
        }
        // The host merges Loomfox's hooks into this one --settings (deny wins).
        args.extend(["--settings".to_string(), settings.to_string()]);
    } else if let Some(env) = &ollama_env {
        // Your own setup: still the one --settings, with only the environment in it.
        args.extend(["--settings".to_string(), json!({ "env": env }).to_string()]);
    }
    // An agent that loads the skills as a plugin (below) needs no index in its prompt.
    let index = if caps.skills_plugin { String::new() } else { crate::session_skills::index(&skills) };
    let instructions = with_preamble(system_prompt(&settings.soul, &settings.instructions, &read_only, &ask_first, &index));
    let quote = |text: &str| toml::Value::String(text.to_string()).to_string();
    let mut preface = None;
    match caps.instructions {
        Instructions::AppendFlag(flag) => args.extend([flag.to_string(), instructions]),
        Instructions::CodexDeveloper => {
            args.extend(["-c".to_string(), format!("developer_instructions={}", quote(&instructions))]);
        },
        Instructions::FirstPrompt => preface = Some(instructions),
    }
    let mut launched = Vec::new();
    let mut mcp_config = None;
    match caps.mcp {
        Mcp::ClaudeConfig => {
            let servers: serde_json::Map<String, serde_json::Value> = connectors
                .iter()
                .filter_map(|(connector, level)| {
                    let server = match connector.server()? {
                        // Claude Code fills `${NAME}` in headers from its own environment too.
                        Server::Http { url, bearer_env, header_env } => {
                            let mut headers: serde_json::Map<String, serde_json::Value> = header_env
                                .iter()
                                .map(|(header, name)| (header.clone(), format!("${{{name}:-}}").into()))
                                .collect();
                            if let Some(name) = bearer_env {
                                headers.insert("Authorization".into(), format!("Bearer ${{{name}}}").into());
                            }
                            match headers.is_empty() {
                                true => json!({ "type": "http", "url": url }),
                                false => json!({ "type": "http", "url": url, "headers": headers }),
                            }
                        },
                        Server::Stdio { command, args, mut env, secrets } => {
                            env.insert("LOOMFOX_ACCESS".into(), access(level));
                            // Claude Code fills `${NAME}` from its own environment: the secret
                            // never lands in this file.
                            for secret in secrets {
                                env.insert(secret.clone(), format!("${{{secret}}}"));
                            }
                            json!({ "type": "stdio", "command": command, "args": args, "env": env })
                        },
                    };
                    use sha2::Digest;
                    let shown = match (server.get("url").and_then(|url| url.as_str()), server.get("command").and_then(|command| command.as_str())) {
                        (Some(url), _) => url.to_string(),
                        (None, Some(command)) => {
                            let args: Vec<&str> = server.get("args").and_then(|args| args.as_array()).map(|args| args.iter().filter_map(|arg| arg.as_str()).collect()).unwrap_or_default();
                            std::iter::once(command).chain(args).collect::<Vec<_>>().join(" ")
                        },
                        _ => String::new(),
                    };
                    // Of the very bytes the config file holds for it ([`serde_json::to_string`] of
                    // the whole map writes each entry as this).
                    let bytes = serde_json::to_string(&server).unwrap_or_default();
                    let print = sha2::Sha256::digest(format!("{}\0{level}\0{bytes}", connector.id).as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
                    launched.push(LaunchServer { id: connector.id.clone(), name: connector.name.clone(), level: level.to_string(), print, shown });
                    Some((connector.id.clone(), server))
                })
                .collect();
            if !servers.is_empty() {
                // In Loomfox's own state, where no bot can change it after it is hashed, and one
                // file for this launch alone: no other launch writes over what this one reads.
                let path = crate::git::state_file(&format!("mcp-{}.json", launch_key(company, id, session.map(|(_, session)| session)))).ok_or("No folder for Loomfox's own settings: set HOME.")?;
                if path.exists() {
                    return Err(format!("{} is there already: not written over.", path.display()));
                }
                crate::approval::command::write_private(&path, &json!({ "mcpServers": servers }))?;
                mcp_config = Some(path.clone());
                args.push("--mcp-config".into());
                args.push(path.to_string_lossy().into_owned());
            }
        },
        Mcp::CodexOverrides => {
            for (connector, level) in &connectors {
                let key = format!("mcp_servers.{}", connector.id);
                match connector.server() {
                    Some(Server::Http { url, bearer_env, header_env }) => {
                        args.extend(["-c".to_string(), format!("{key}.url={}", quote(&url))]);
                        if let Some(name) = bearer_env {
                            // Codex reads the token from its own environment.
                            args.extend(["-c".to_string(), format!("{key}.bearer_token_env_var={}", quote(&name))]);
                        }
                        if !header_env.is_empty() {
                            let headers: Vec<String> = header_env.iter().map(|(h, name)| format!("{}={}", quote(h), quote(name))).collect();
                            args.extend(["-c".to_string(), format!("{key}.env_http_headers={{{}}}", headers.join(","))]);
                        }
                    },
                    Some(Server::Stdio { command, args: server_args, mut env, secrets }) => {
                        env.insert("LOOMFOX_ACCESS".into(), access(level));
                        let list: Vec<String> = server_args.iter().map(|arg| quote(arg)).collect();
                        let env: Vec<String> = env.iter().map(|(k, v)| format!("{k}={}", quote(v))).collect();
                        args.extend(["-c".to_string(), format!("{key}.command={}", quote(&command))]);
                        args.extend(["-c".to_string(), format!("{key}.args=[{}]", list.join(","))]);
                        args.extend(["-c".to_string(), format!("{key}.env={{{}}}", env.join(","))]);
                        if !secrets.is_empty() {
                            // Codex passes these through from its own environment.
                            let names: Vec<String> = secrets.iter().map(|name| quote(name)).collect();
                            args.extend(["-c".to_string(), format!("{key}.env_vars=[{}]", names.join(","))]);
                        }
                    },
                    None => {},
                }
            }
        },
        Mcp::None => {},
    }
    if caps.skills_plugin
        && let Some((scratch, session)) = session
        && let Some(plugin) = crate::session_skills::plugin(scratch, id, session, &skills)?
    {
        args.push("--plugin-dir".into());
        args.push(plugin.to_string_lossy().into_owned());
    }
    let user_setup = !caps.clean_settings || settings.use_user_setup;
    Ok(SessionSetup { args, env, preface, servers: launched, user_setup, mcp_config })
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::fox::{NewFox, create_fox};

    /// A server added by hand finds its list entry by id, URL host or package; others find none.
    #[test]
    fn a_hand_added_server_finds_its_entry() {
        let by = |connector: Connector| entry_for(&connector).map(|entry| entry.id.as_str());
        let remote = |id: &str, url: &str| Connector { id: id.into(), name: id.into(), url: url.into(), ..Connector::default() };
        assert_eq!(by(Connector { catalog: "github".into(), ..Connector::default() }), Some("github"));
        assert_eq!(by(remote("slack", "")), Some("slack"));
        assert_eq!(by(remote("work", "https://mcp.linear.app/sse")), Some("linear"));
        assert_eq!(by(remote("work", "https://slack.com/mcp")), Some("slack"));
        assert_eq!(by(remote("work", "https://MCP.Notion.com/mcp")), Some("notion"));
        let local = |args: &[&str]| Connector {
            id: "mine".into(),
            command: "npx".into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            ..Connector::default()
        };
        assert_eq!(by(local(&["-y", "@notionhq/notion-mcp-server@1.2.3"])), Some("notion"));
        assert_eq!(by(local(&["-y", "@stripe/mcp", "--tools=all"])), Some("stripe"));
        assert_eq!(by(local(&["-y", "left-pad"])), None);
        assert_eq!(by(remote("work", "https://example.com/mcp")), None);
        assert_eq!(by(remote("work", "https://other.googleapis.com/mcp")), None);
        assert_eq!(by(remote("work", "not a url")), None);
    }

    /// The catalog's capabilities for the built-ins these tests start.
    fn caps(agent: &str) -> crate::agents::Caps {
        match agent {
            "claude" | "claude-teams" => crate::agents::CLAUDE,
            "codex" => crate::agents::CODEX,
            "gemini" => crate::agents::GEMINI,
            "cursor-agent" => crate::agents::CURSOR,
            "grok" => crate::agents::GROK,
            _ => crate::agents::NONE,
        }
    }

    /// [`session_args`]' arguments for `agent`, with its built-in capabilities.
    fn setup_args(co: &Path, id: &str, agent: &str, dir: &Path, session: Option<(&Path, &str)>) -> Result<Vec<String>, String> {
        session_args(co, id, agent, &caps(agent), dir, session).map(|setup| setup.args)
    }

    /// Every launch gets a connectors file of its own, out of any folder a bot can write, and it
    /// goes when its session ends; another launch's stays.
    #[test]
    fn each_launch_gets_its_own_connectors_file_and_it_goes_when_the_session_ends() {
        let (dir, co) = company();
        add_connector(&co, Connector { id: "sume".into(), name: "Sume".into(), url: "https://mcp.sume.example".into(), ..Connector::default() }).unwrap();
        set_connector(&co, "fern", "sume", true).unwrap();
        let config = |args: &[String]| PathBuf::from(&args[args.iter().position(|a| a == "--mcp-config").unwrap() + 1]);
        let sessions = dir.path().join("s");
        let (one, two) = (setup_args(&co, "fern", "claude", &sessions, None).unwrap(), setup_args(&co, "fern", "claude", &sessions, None).unwrap());
        let (a, b) = (config(&one), config(&two));
        assert_ne!(a, b, "never one file for two launches");
        assert!(a.exists() && b.exists());
        assert!(!a.starts_with(dir.path()), "never in a folder a bot can write");
        let session = sessions.join("x.jsonl");
        crate::dispatch::record_launch_servers(&session, &co, &[], false, Some(&a)).unwrap();
        crate::dispatch::forget_launch_config(&session);
        assert!(!a.exists() && b.exists());
        // Launched again as the same session: the file of the launch before goes.
        crate::dispatch::record_launch_servers(&session, &co, &[], false, Some(&b)).unwrap();
        let three = config(&setup_args(&co, "fern", "claude", &sessions, None).unwrap());
        crate::dispatch::record_launch_servers(&session, &co, &[], false, Some(&three)).unwrap();
        assert!(!b.exists() && three.exists());
        // What an older version or a crash left, named by no session: swept. Young ones wait.
        let left = three.with_file_name("mcp-fern.json");
        std::fs::write(&left, "{}").unwrap();
        assert_eq!(crate::dispatch::sweep_launch_configs(std::time::Duration::from_secs(3600)), 0, "too young");
        crate::dispatch::sweep_launch_configs(std::time::Duration::ZERO);
        assert!(!left.exists() && three.exists(), "the one a session names stays");
    }

    fn company() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("acme");
        std::fs::create_dir_all(company.join("foxes")).unwrap();
        create_fox(&company, &NewFox { name: "fern".into(), role: "backend".into(), ..NewFox::default() }).unwrap();
        (dir, company)
    }

    /// The agent a bot is hired with changes only through its setter, and leaves the model alone.
    #[test]
    fn set_agent_writes_the_bots_agent_and_nothing_else() {
        let (_dir, co) = company();
        set_model(&co, "fern", "sonnet").unwrap();
        assert_eq!(agent(&co, "fern"), "");
        set_agent(&co, "fern", " codex ").unwrap();
        assert_eq!(agent(&co, "fern"), "codex");
        assert_eq!(model(&co, "fern"), "sonnet");
        set_agent(&co, "fern", "claude").unwrap();
        assert_eq!(agent(&co, "fern"), "claude");
        assert!(set_agent(&co, "nobody", "codex").is_err());
    }

    #[test]
    fn a_claude_worker_is_clean_unless_it_uses_your_setup() {
        let (dir, co) = company();
        let out = dir.path().join("s");
        let clean = ["--setting-sources", "project,local", "--strict-mcp-config"];
        let has = |args: &[String], words: &[&str]| args.windows(words.len()).any(|w| w.iter().zip(words).all(|(a, b)| a == b));
        // Absent in fox.toml: clean.
        assert!(!settings(&co, "fern").unwrap().use_user_setup);
        let args = setup_args(&co, "fern", "claude", &out, None).unwrap();
        assert!(has(&args, &clean), "{args:?}");
        // On: your full setup, as before.
        set_use_user_setup(&co, "fern", true).unwrap();
        assert!(std::fs::read_to_string(co.join("foxes/fern/fox.toml")).unwrap().contains("use_user_setup = true"));
        let args = setup_args(&co, "fern", "claude", &out, None).unwrap();
        assert!(
            !args.iter().any(|a| a == "--setting-sources" || a == "--strict-mcp-config" || a == "--permission-mode" || a == "--settings"),
            "{args:?}"
        );
        // Codex is never touched by it.
        set_use_user_setup(&co, "fern", false).unwrap();
        let codex = setup_args(&co, "fern", "codex", &out, None).unwrap();
        assert!(!codex.iter().any(|a| a == "--setting-sources" || a == "--strict-mcp-config"), "{codex:?}");
    }

    #[test]
    fn a_clean_session_carries_your_permissions_and_auto_mode_but_never_bypass() {
        let home = tempfile::tempdir().unwrap();
        let nothing = carried(home.path());
        assert_eq!((nothing.mode.as_str(), nothing.unreadable, nothing.settings.clone()), ("default", false, json!({})), "no settings file");
        std::fs::create_dir_all(home.path().join(".claude")).unwrap();
        let write = |text: &str| std::fs::write(home.path().join(".claude/settings.json"), text).unwrap();
        write(r#"{"theme":"dark","hooks":{"Stop":[]},"autoMode":{"environment":["a"]},
            "permissions":{"defaultMode":"auto","allow":["Bash(ls)"],"deny":["Bash(rm:*)"],"ask":["Bash(git push:*)"]}}"#);
        let got = carried(home.path());
        assert_eq!(got.mode, "auto");
        assert_eq!(got.settings["permissions"]["deny"], json!(["Bash(rm:*)"]), "deny rules carried");
        assert_eq!(got.settings["permissions"]["ask"], json!(["Bash(git push:*)"]));
        assert_eq!(got.settings["permissions"]["allow"], json!(["Bash(ls)"]));
        assert_eq!(got.settings["autoMode"], json!({"environment": ["a"]}));
        assert!(got.settings.get("hooks").is_none() && got.settings.get("theme").is_none(), "nothing else");
        assert!(got.settings["permissions"].get("additionalDirectories").is_none(), "only what you have");
        write(r#"{"permissions":{"defaultMode":"bypassPermissions","deny":["Read(.env)"]}}"#);
        let bypass = carried(home.path());
        assert_eq!((bypass.mode.as_str(), &bypass.settings["permissions"]["defaultMode"]), ("default", &json!("default")), "bypass never carries");
        assert_eq!(bypass.settings["permissions"]["deny"], json!(["Read(.env)"]));
        write("not json");
        let broken = carried(home.path());
        assert_eq!((broken.mode.as_str(), broken.unreadable, broken.settings), ("default", true, json!({})), "unreadable: default");
    }

    #[test]
    fn codex_workers_always_get_a_model_loomfox_chose_when_there_is_one() {
        let dir = tempfile::tempdir().unwrap();
        let globe = dir.path().join("globes/acct");
        let co = globe.join("companies/acme");
        std::fs::create_dir_all(co.join("foxes")).unwrap();
        create_fox(&co, &NewFox { name: "fern".into(), role: "backend".into(), ..NewFox::default() }).unwrap();
        let out = dir.path().join("s");
        let model = |args: Vec<String>| args.iter().position(|a| a == "-m").map(|ix| args[ix + 1].clone());
        // No default and no model of its own: nothing, so Codex uses its own default.
        assert_eq!(model(setup_args(&co, "fern", "codex", &out, None).unwrap()), None);
        // Settings › Agents' default for Codex workers.
        let mut file = crate::agents::AgentsFile::default();
        file.set_worker_model("codex", " gpt-5-codex ");
        file.save(&crate::agents::AgentsFile::path(&globe)).unwrap();
        assert_eq!(globe_model(&co, "codex").as_deref(), Some("gpt-5-codex"));
        assert_eq!(model(setup_args(&co, "fern", "codex", &out, None).unwrap()).as_deref(), Some("gpt-5-codex"));
        // The worker's own model wins; Claude workers never get the Codex default.
        set_model(&co, "fern", "o4-mini").unwrap();
        assert_eq!(model(setup_args(&co, "fern", "codex", &out, None).unwrap()).as_deref(), Some("o4-mini"));
        set_model(&co, "fern", "").unwrap();
        assert!(!setup_args(&co, "fern", "claude", &out, None).unwrap().iter().any(|a| a == "gpt-5-codex"));
        // Cleared again: back to nothing.
        file.set_worker_model("codex", "");
        file.save(&crate::agents::AgentsFile::path(&globe)).unwrap();
        assert_eq!(globe_model(&co, "codex"), None);
    }

    /// A bot on Ollama: its tag and Ollama's environment (Claude Code also in its one
    /// `--settings`), never the cloud's model or Settings › Agents' Codex default; back on the
    /// cloud, nothing of it.
    #[test]
    fn a_bot_on_ollama_starts_on_its_tag_and_ollamas_environment() {
        use crate::ollama::{DEFAULT_HOST, RunsOn};
        let (_dir, co) = company();
        let out = co.join("out");
        set_model(&co, "fern", "qwen3-coder").unwrap();
        let setup = |agent: &str| session_args(&co, "fern", agent, &caps(agent), &out, None).unwrap();
        let env_of = |setup: &SessionSetup| setup.env.iter().cloned().collect::<std::collections::HashMap<String, String>>();
        let settings_of = |args: &[String]| -> serde_json::Value {
            assert_eq!(args.iter().filter(|arg| *arg == "--settings").count(), 1, "{args:?}");
            let at = args.iter().position(|arg| arg == "--settings").unwrap();
            serde_json::from_str(&args[at + 1]).unwrap()
        };
        // Unset: the cloud, as before.
        let cloud = setup("claude");
        assert_eq!(&cloud.args[..2], ["--model", "qwen3-coder"]);
        assert!(cloud.env.is_empty() && settings_of(&cloud.args).get("env").is_none());
        assert!(setup("codex").args.iter().all(|arg| arg != "--oss"));

        set_runs_on(&co, "fern", RunsOn::Ollama).unwrap();
        for agent in ["claude", "claude-teams"] {
            let got = setup(agent);
            assert_eq!(&got.args[..2], ["--model", "qwen3-coder"], "{agent}");
            let env = env_of(&got);
            assert_eq!(env["ANTHROPIC_BASE_URL"], DEFAULT_HOST);
            assert_eq!(env["ANTHROPIC_AUTH_TOKEN"], "ollama");
            assert_eq!(env["ANTHROPIC_API_KEY"], "");
            assert_eq!(env["ANTHROPIC_DEFAULT_HAIKU_MODEL"], "qwen3-coder");
            // Still clean, with the environment in the same --settings as your permissions.
            assert!(got.args.windows(2).any(|w| w == ["--setting-sources", "project,local"]));
            let settings = settings_of(&got.args);
            assert_eq!(settings["env"]["ANTHROPIC_BASE_URL"], DEFAULT_HOST);
            assert_eq!(settings["env"]["ANTHROPIC_AUTH_TOKEN"], "ollama");
        }
        // Your own setup: no clean flags, but the environment still comes as --settings.
        set_use_user_setup(&co, "fern", true).unwrap();
        let yours = setup("claude");
        assert!(!yours.args.iter().any(|arg| arg == "--setting-sources"));
        assert_eq!(settings_of(&yours.args)["env"]["ANTHROPIC_MODEL"], "qwen3-coder");
        set_use_user_setup(&co, "fern", false).unwrap();

        // Codex: Loomfox's provider with the host, and the tag; Settings › Agents' Codex model
        // doesn't win over it.
        let codex = setup("codex");
        assert_eq!(&codex.args[..6], crate::ollama::args(&crate::agents::CODEX, &crate::ollama::Run { host: crate::ollama::DEFAULT_HOST.into(), model: "qwen3-coder".into() }).as_slice());
        assert!(codex.args[1].contains("base_url=\"http://127.0.0.1:11434/v1\"") && !codex.args.iter().any(|arg| arg == "--oss"), "{:?}", codex.args);
        assert_eq!(codex.args.iter().filter(|arg| *arg == "-m").count(), 1);
        assert!(codex.env.is_empty());
        // Another agent has no such option: the cloud, its model flag as ever.
        assert_eq!(setup("gemini").args[..2], ["-m", "qwen3-coder"]);
        assert!(setup("gemini").env.is_empty());
        // Set to Ollama with no tag: nothing starts.
        set_model(&co, "fern", "").unwrap();
        assert!(session_args(&co, "fern", "claude", &caps("claude"), &out, None).is_err());
        assert!(session_args(&co, "fern", "codex", &caps("codex"), &out, None).is_err());
    }

    /// Settings › Agents' model for Codex bots is for the cloud: a Codex bot on Ollama runs its tag.
    #[test]
    fn the_globes_codex_model_never_overrides_an_ollama_tag() {
        let dir = tempfile::tempdir().unwrap();
        let globe = dir.path().join("globes/g");
        let co = globe.join("companies/acme");
        std::fs::create_dir_all(co.join("foxes")).unwrap();
        create_fox(&co, &NewFox { name: "fern".into(), role: "backend".into(), model: "gpt-oss:20b".into(), ..NewFox::default() }).unwrap();
        let mut file = crate::agents::AgentsFile::default();
        file.set_worker_model("codex", "gpt-5-codex");
        file.set_ollama_host("http://192.168.1.4:11434").unwrap();
        file.save(&crate::agents::AgentsFile::path(&globe)).unwrap();
        set_runs_on(&co, "fern", crate::ollama::RunsOn::Ollama).unwrap();
        set_model(&co, "fern", "gpt-oss:20b").unwrap();
        let args = session_args(&co, "fern", "codex", &caps("codex"), &co.join("out"), None).unwrap().args;
        assert!(!args.iter().any(|arg| arg == "gpt-5-codex"), "{args:?}");
        assert!(args.windows(2).any(|w| w == ["-m", "gpt-oss:20b"]));
        assert!(args.iter().any(|arg| arg.contains("base_url=\"http://192.168.1.4:11434/v1\"")), "{args:?}");
        assert!(!args.iter().any(|arg| arg == "--oss"), "another host is a provider of Loomfox's own: {args:?}");
    }

    #[test]
    fn settings_round_trip_and_keep_the_rest_of_fox_toml() {
        let (_dir, co) = company();
        set_instructions(&co, "fern", "  Write tests first.\n").unwrap();
        set_max_tasks(&co, "fern", 2).unwrap();
        assert!(set_max_tasks(&co, "fern", 0).is_err());
        set_per_task_usd(&co, "fern", 5.0).unwrap();
        set_ask_before(&co, "fern", "publish", true).unwrap();
        set_ask_before(&co, "fern", "merge", true).unwrap();
        set_ask_before(&co, "fern", "publish", false).unwrap();
        assert!(set_ask_before(&co, "fern", "launch", true).is_err());
        let read = settings(&co, "fern").unwrap();
        assert_eq!(read.instructions, "Write tests first.\n");
        assert_eq!(read.max_tasks, Some(2));
        assert_eq!(read.per_task_usd, Some(5.0));
        assert_eq!(read.ask_before, vec!["merge".to_string()]);
        let text = std::fs::read_to_string(co.join("foxes/fern/fox.toml")).unwrap();
        assert!(text.contains("role = \"backend\""), "{text}");
        set_instructions(&co, "fern", "").unwrap();
        assert!(!co.join("foxes/fern/AGENTS.md").exists());
    }

    #[test]
    fn the_built_in_list_resolves_urls_and_pinned_local_packages() {
        assert!(catalog().len() >= 7, "the bundled index parses");
        let stripe = entry("stripe").unwrap();
        assert!(stripe.logo_svg.starts_with("<svg"));
        assert_eq!(
            Connector::from_entry(stripe, false).server(),
            Some(Server::Http { url: "https://mcp.stripe.com".into(), bearer_env: None, header_env: BTreeMap::new() })
        );
        let Some(Server::Stdio { command, args, secrets, .. }) = Connector::from_entry(stripe, true).server() else { panic!() };
        assert_eq!(command, "npx");
        assert_eq!(args, ["-y", "@stripe/mcp@0.3.4", "--tools=all"]);
        assert_eq!(secrets, ["STRIPE_SECRET_KEY"]);

        let (dir, co) = company();
        assert!(add_connector(&co, Connector::from_entry(entry("github").unwrap(), true)).is_err(), "github has no local server");
        add_connector(&co, Connector::from_entry(stripe, true)).unwrap();
        set_connector(&co, "fern", "stripe", true).unwrap();
        let args = setup_args(&co, "fern", "claude", &dir.path().join("s"), None).unwrap();
        let file = &args[args.iter().position(|a| a == "--mcp-config").unwrap() + 1];
        let text = std::fs::read_to_string(file).unwrap();
        let mcp: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(mcp["mcpServers"]["stripe"]["env"]["STRIPE_SECRET_KEY"], "${STRIPE_SECRET_KEY}", "a reference, never a value");
        let codex = setup_args(&co, "fern", "codex", &dir.path().join("s"), None).unwrap();
        assert!(codex.contains(&"mcp_servers.stripe.env_vars=[\"STRIPE_SECRET_KEY\"]".to_string()), "{codex:?}");
    }

    #[test]
    fn connectors_reach_claude_and_codex_sessions_with_their_access() {
        let (dir, co) = company();
        add_connector(
            &co,
            Connector { name: "GitHub".into(), command: "npx".into(), args: vec!["-y".into(), "gh-mcp".into()], ..Connector::default() },
        )
        .unwrap();
        add_connector(&co, Connector { name: "Linear".into(), url: "https://mcp.linear.app/sse".into(), ..Connector::default() })
            .unwrap();
        assert!(add_connector(&co, Connector { name: "Both".into(), command: "x".into(), url: "https://x".into(), ..Connector::default() }).is_err());
        assert_eq!(connectors(&co).iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["github", "linear"]);
        set_connector(&co, "fern", "github", true).unwrap();
        set_connector(&co, "fern", "linear", true).unwrap();
        set_access(&co, "fern", "linear", true).unwrap();

        let out = dir.path().join("sessions");
        set_model(&co, "fern", "sonnet").unwrap();
        let args = setup_args(&co, "fern", "claude", &out, None).unwrap();
        assert_eq!(&args[..2], ["--model", "sonnet"]);
        set_model(&co, "fern", "").unwrap();
        let prompt = &args[args.iter().position(|a| a == "--append-system-prompt").unwrap() + 1];
        assert!(prompt.contains("read only") && prompt.contains("Linear"), "{prompt}");
        assert!(!prompt.contains("loomfox send --to you"), "{prompt}");
        let file = &args[args.iter().position(|a| a == "--mcp-config").unwrap() + 1];
        let mcp: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        assert_eq!(mcp["mcpServers"]["github"]["command"], "npx");
        assert_eq!(mcp["mcpServers"]["github"]["env"]["LOOMFOX_ACCESS"], "write");
        assert_eq!(mcp["mcpServers"]["linear"]["type"], "http");
        // Ask first: the bot is told to ask before changing anything; the server hears write.
        set_access_level(&co, "fern", "github", "ask").unwrap();
        assert_eq!(settings(&co, "fern").unwrap().access.get("github").map(String::as_str), Some("ask"));
        let args = setup_args(&co, "fern", "claude", &out, None).unwrap();
        let prompt = &args[args.iter().position(|a| a == "--append-system-prompt").unwrap() + 1];
        assert!(prompt.contains("change nothing until they answer; reading needs no asking: GitHub."), "{prompt}");
        let file = &args[args.iter().position(|a| a == "--mcp-config").unwrap() + 1];
        let mcp: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        assert_eq!(mcp["mcpServers"]["github"]["env"]["LOOMFOX_ACCESS"], "write");
        assert!(set_access_level(&co, "fern", "github", "maybe").is_err());
        // An old file without ask reads as before; an unknown word is read and write.
        assert_eq!(access_level(None), "write");
        assert_eq!(access_level(Some("read")), "read");
        assert_eq!(access_level(Some("ask")), "ask");
        assert_eq!(access_level(Some("write")), "write");
        assert_eq!(access_level(Some("later")), "write");

        let codex = setup_args(&co, "fern", "codex", &out, None).unwrap();
        assert!(codex.contains(&"mcp_servers.github.command=\"npx\"".to_string()), "{codex:?}");
        assert!(codex.contains(&"mcp_servers.linear.url=\"https://mcp.linear.app/sse\"".to_string()), "{codex:?}");
        assert!(setup_args(&co, "fern", "gemini", &out, None).unwrap().is_empty());

        set_connector(&co, "fern", "github", false).unwrap();
        remove_connector(&co, "linear").unwrap();
        remove_connector(&co, "github").unwrap();
        assert!(worker_connectors(&co, "fern").is_empty());
        // Nothing of its own: only what every worker is told, in a clean session.
        let args = setup_args(&co, "fern", "claude", &out, None).unwrap();
        let expected: Vec<String> =
            ["--setting-sources", "project,local", "--strict-mcp-config", "--permission-mode", "default", "--settings", "{}", "--append-system-prompt"]
            .into_iter()
            .map(str::to_string)
            .chain([preamble("fern", "your company")])
            .collect();
        assert_eq!(args, expected);
    }

    #[test]
    fn the_soul_comes_first_and_an_untouched_starter_says_nothing() {
        assert_eq!(
            system_prompt("# Fern\n\nDry, exact, kind.\n", "Write tests first.", &["Linear"], &[], "Your skills."),
            "# Fern\n\nDry, exact, kind.\n\nWrite tests first.\n\nUse these connectors to read only, never to change anything: Linear.\n\nYour skills."
        );
        assert_eq!(soul_text(&crate::fox::soul_starter("Fern")), "");
        let filled = crate::fox::soul_starter("Fern").replace("## Voice\n", "## Voice\nShort and plain.\n");
        assert_eq!(soul_text(&filled), "# Fern\n\n## Personality\n\n## Voice\nShort and plain.\n\n## Values");

        let (dir, co) = company();
        set_soul(&co, "fern", "# Fern\n\nCalm.").unwrap();
        set_instructions(&co, "fern", "Write tests first.").unwrap();
        let args = setup_args(&co, "fern", "claude", &dir.path().join("s"), None).unwrap();
        let prompt = &args[args.iter().position(|a| a == "--append-system-prompt").unwrap() + 1];
        // Loomfox's preamble, then who it is, then how it works.
        assert!(prompt.starts_with(&format!("{}\n\n# Fern\n\nCalm.\n\nWrite tests first.", preamble("fern", "your company"))), "{prompt}");
        let codex = setup_args(&co, "fern", "codex", &dir.path().join("s"), None).unwrap();
        assert!(codex.iter().any(|a| a.starts_with("developer_instructions=") && a.contains("# Fern\n\nCalm.\n\nWrite tests first.")), "{codex:?}");
        set_soul(&co, "fern", " ").unwrap();
        assert!(!co.join("foxes/fern/SOUL.md").exists());
    }

    #[test]
    fn a_soul_that_is_a_link_is_refused() {
        let (dir, co) = company();
        let elsewhere = dir.path().join("elsewhere.md");
        std::fs::write(&elsewhere, "not yours").unwrap();
        crate::platform::symlink(&elsewhere, &co.join("foxes/fern/SOUL.md")).unwrap();
        assert!(set_soul(&co, "fern", "# Fern").is_err());
        assert!(set_soul(&co, "fern", "").is_err());
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "not yours");
        assert_eq!(settings(&co, "fern").unwrap().soul, "", "a link isn't read either");
    }

    /// A company inside a globe, as `Loomfox` lays them out, with the worker fern.
    fn globe_company() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let globe = dir.path().join("globes").join("me");
        let company = globe.join("companies").join("acme");
        std::fs::create_dir_all(company.join("foxes")).unwrap();
        create_fox(&company, &NewFox { name: "fern".into(), role: "backend".into(), ..NewFox::default() }).unwrap();
        (dir, globe, company)
    }

    fn mcp_servers(co: &Path, out: &Path) -> serde_json::Value {
        let args = setup_args(co, "fern", "claude", out, None).unwrap();
        let Some(at) = args.iter().position(|a| a == "--mcp-config") else { return json!({}) };
        let mcp: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&args[at + 1]).unwrap()).unwrap();
        mcp["mcpServers"].clone()
    }

    #[test]
    fn a_globe_connector_reaches_a_bot_only_when_switched_on_and_given() {
        let (dir, globe, co) = globe_company();
        let out = dir.path().join("s");
        assert_eq!(globe_of(&co).as_deref(), Some(globe.as_path()));
        assert_eq!(globe_of(dir.path()), None);
        add_globe_connector(&globe, Connector { name: "Notion".into(), url: "https://mcp.notion.com/mcp".into(), ..Connector::default() })
            .unwrap();
        set_connector(&co, "fern", "notion", true).unwrap();
        assert!(usable_connectors(&co).is_empty(), "off here until switched on");
        assert!(worker_connectors(&co, "fern").is_empty());
        assert!(mcp_servers(&co, &out).get("notion").is_none());

        set_shared(&co, "notion", true).unwrap();
        assert_eq!(shared_on(&co), ["notion"]);
        assert_eq!(worker_connectors(&co, "fern").len(), 1);
        assert_eq!(mcp_servers(&co, &out)["notion"]["url"], "https://mcp.notion.com/mcp");

        // Switched on but not given: another bot doesn't get it.
        create_fox(&co, &NewFox { name: "wren".into(), role: "design".into(), ..NewFox::default() }).unwrap();
        assert!(worker_connectors(&co, "wren").is_empty());

        // The company's own list is written around shared_on, and keeps it.
        add_connector(&co, Connector { name: "Linear".into(), url: "https://mcp.linear.app/sse".into(), ..Connector::default() }).unwrap();
        remove_connector(&co, "linear").unwrap();
        assert_eq!(shared_on(&co), ["notion"]);

        set_shared(&co, "notion", false).unwrap();
        assert!(worker_connectors(&co, "fern").is_empty());
        assert!(set_shared(&co, "nope", true).is_err(), "only the globe's connectors can be switched on");
    }

    #[test]
    fn the_companys_own_connector_wins_over_the_globes_of_the_same_id() {
        let (_dir, globe, co) = globe_company();
        add_globe_connector(&globe, Connector { id: "gh".into(), name: "GitHub".into(), url: "https://globe.example/mcp".into(), ..Connector::default() })
            .unwrap();
        add_connector(&co, Connector { id: "gh".into(), name: "GitHub".into(), url: "https://company.example/mcp".into(), ..Connector::default() })
            .unwrap();
        set_shared(&co, "gh", true).unwrap();
        let usable = usable_connectors(&co);
        assert_eq!(usable.len(), 1);
        assert_eq!(usable[0].url, "https://company.example/mcp");
    }

    #[test]
    fn sharing_with_the_globe_moves_the_connector_and_keeps_its_bots() {
        let (_dir, globe, co) = globe_company();
        let mut github = devin_connector();
        github.id = "devin".into();
        add_connector(&co, github).unwrap();
        set_connector(&co, "fern", "devin", true).unwrap();
        share_with_globe(&co, "devin").unwrap();
        assert!(connectors(&co).is_empty());
        assert_eq!(globe_connectors(&globe)[0].bearer_env, crate::devin_cloud::KEY_ENV, "the variable's name, never a key");
        assert_eq!(shared_on(&co), ["devin"]);
        assert_eq!(worker_connectors(&co, "fern").len(), 1);
        let text = std::fs::read_to_string(globe.join("connectors.toml")).unwrap();
        assert!(!text.contains("token") && !text.contains("Bearer "), "{text}");

        add_connector(&co, devin_connector()).unwrap();
        assert!(share_with_globe(&co, "devin").is_err(), "the globe already has one by that id");
        assert!(share_with_globe(&co, "nope").is_err());
    }

    #[test]
    fn the_devin_connector_takes_its_key_and_organization_from_the_shell() {
        let (dir, co) = company();
        add_connector(&co, devin_connector()).unwrap();
        assert_eq!(connectors(&co), [devin_connector()]);
        set_connector(&co, "fern", "devin", true).unwrap();
        let claude = setup_args(&co, "fern", "claude", &dir.path().join("s"), None).unwrap();
        let config = &claude[claude.iter().position(|a| a == "--mcp-config").unwrap() + 1];
        let config: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(config).unwrap()).unwrap();
        assert_eq!(
            config["mcpServers"]["devin"],
            json!({
                "type": "http",
                "url": "https://mcp.devin.ai/mcp",
                "headers": { "Authorization": "Bearer ${DEVIN_API_KEY}", "X-Org-Id": "${DEVIN_ORG_ID:-}" }
            })
        );
        let codex = setup_args(&co, "fern", "codex", &dir.path().join("s"), None).unwrap();
        assert!(codex.contains(&"mcp_servers.devin.url=\"https://mcp.devin.ai/mcp\"".to_string()), "{codex:?}");
        assert!(codex.contains(&"mcp_servers.devin.bearer_token_env_var=\"DEVIN_API_KEY\"".to_string()), "{codex:?}");
        assert!(codex.contains(&"mcp_servers.devin.env_http_headers={\"X-Org-Id\"=\"DEVIN_ORG_ID\"}".to_string()), "{codex:?}");
    }

    #[test]
    fn every_agent_is_told_the_same_and_codex_gets_it_quoted() {
        assert_eq!(system_prompt("", "  ", &[], &[], ""), "");
        assert_eq!(
            system_prompt("", "Be kind.\n", &["Linear", "Stripe"], &[], "Your skills.\n- a (/x)\n"),
            "Be kind.\n\nUse these connectors to read only, never to change anything: Linear, Stripe.\n\nYour skills.\n- a (/x)"
        );
        assert_eq!(
            system_prompt("", "", &["Linear"], &["YouTube"], ""),
            "Use these connectors to read only, never to change anything: Linear.\n\nBefore changing anything through these \
connectors, ask the user with `loomfox send --to you` (it shows in their Needs you) and change nothing until they answer; \
reading needs no asking: YouTube."
        );
        let (dir, co) = company();
        let tricky = "Say \"hi\" twice.\nPaths look like C:\\tmp\\new and 'single' too.\n\"\"\" and ''' as well.";
        set_instructions(&co, "fern", tricky).unwrap();
        add_connector(&co, Connector { name: "Linear".into(), url: "https://mcp.linear.app/sse".into(), ..Connector::default() }).unwrap();
        set_connector(&co, "fern", "linear", true).unwrap();
        set_access(&co, "fern", "linear", true).unwrap();
        let want = format!("{}\n\n{}", preamble("fern", "your company"), system_prompt("", tricky, &["Linear"], &[], ""));
        assert!(want.contains("C:\\tmp\\new") && want.contains("\"\"\""), "{want}");
        let claude = setup_args(&co, "fern", "claude", &dir.path().join("s"), None).unwrap();
        assert_eq!(claude[claude.iter().position(|a| a == "--append-system-prompt").unwrap() + 1], want);
        let codex = setup_args(&co, "fern", "codex", &dir.path().join("s"), None).unwrap();
        let value = codex.iter().find_map(|a| a.strip_prefix("developer_instructions=")).unwrap();
        // What `-c` reads back is exactly what Claude Code gets.
        let table: toml::Table = format!("v = {value}").parse().unwrap();
        assert_eq!(table["v"].as_str(), Some(want.as_str()));
    }

    #[test]
    fn a_workers_skills_reach_its_session_the_most_specific_winning() {
        let root = crate::fixture::loomfox();
        let co = root.path().join(crate::fixture::KS);
        let (out, scratch) = (root.path().join("sessions"), root.path().join("scratch"));
        // ren: its own review, the company's style (a loose file), the globe's deploy.
        let args = setup_args(&co, "ren", "claude", &out, Some((&scratch, "s1"))).unwrap();
        let plugin = PathBuf::from(&args[args.iter().position(|a| a == "--plugin-dir").unwrap() + 1]);
        assert_eq!(plugin, scratch.join("skills-ren-s1"));
        assert!(!args.iter().any(|a| a.contains("Your skills")), "Claude Code gets the plugin, not the index: {args:?}");
        let mut names: Vec<String> =
            std::fs::read_dir(plugin.join("skills")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["deploy", "review", "style"]);
        assert_eq!(std::fs::read_to_string(plugin.join("skills/review/SKILL.md")).unwrap(), "fox review");
        assert_eq!(std::fs::read_to_string(plugin.join("skills/style/SKILL.md")).unwrap(), "company style");
        assert_eq!(std::fs::read_to_string(plugin.join("skills/deploy/SKILL.md")).unwrap(), "globe deploy");
        // sly-fox has no review of its own: the company's wins over the globe's.
        let args = setup_args(&co, "sly-fox", "claude", &out, Some((&scratch, "s2"))).unwrap();
        let plugin = PathBuf::from(&args[args.iter().position(|a| a == "--plugin-dir").unwrap() + 1]);
        assert_eq!(std::fs::read_to_string(plugin.join("skills/review/SKILL.md")).unwrap(), "company review");
        // Without a session there's no plugin; Codex gets the index in its instructions.
        assert!(!setup_args(&co, "ren", "claude", &out, None).unwrap().iter().any(|a| a == "--plugin-dir"));
        let codex = setup_args(&co, "ren", "codex", &out, None).unwrap();
        let instructions = codex.iter().find(|a| a.starts_with("developer_instructions=")).unwrap();
        assert!(instructions.contains("Your skills.") && instructions.contains("- review (") && instructions.contains("- style ("), "{instructions}");
        // A worker with no skills gets no plugin and no index.
        let (_dir, bare) = company();
        std::fs::write(bare.join("company.toml"), "name = \"Acme\"\n").unwrap();
        let args = setup_args(&bare, "fern", "claude", &out, Some((&scratch, "s3"))).unwrap();
        assert!(!args.iter().any(|a| a == "--plugin-dir") && !scratch.join("skills-fern-s3").exists());
        let codex = setup_args(&bare, "fern", "codex", &out, None).unwrap();
        let instructions = codex.iter().find_map(|a| a.strip_prefix("developer_instructions=")).unwrap();
        assert!(instructions.contains("a bot in Acme") && !instructions.contains("Your skills."), "only the preamble: {instructions}");
    }

    #[test]
    fn loomfox_skills_are_added_only_where_the_users_copy_is_missing_or_older() {
        use crate::agent_skill::{SKILLS, Target, install};
        let dir = tempfile::tempdir().unwrap();
        let (home, out) = (dir.path().join("home"), dir.path().join("out"));
        std::fs::create_dir_all(&home).unwrap();
        let names = |entries: Vec<crate::resolve::SkillEntry>| entries.into_iter().map(|e| e.name).collect::<Vec<_>>();
        let all: Vec<String> = SKILLS.iter().map(|s| s.name.to_string()).collect();
        // Missing: both, written as this build's text.
        let added = bundled_skills(Some(&home), "claude", &out, &[]).unwrap();
        assert_eq!(std::fs::read_to_string(&added[0].path).unwrap(), SKILLS[0].source);
        assert_eq!(names(added), all);
        // Current: loaded from the user's folder already, so none added.
        install(&home, Target::by_agent("claude").unwrap(), false).unwrap();
        assert!(bundled_skills(Some(&home), "claude", &out, &[]).unwrap().is_empty());
        // Codex reads another folder, where nothing is installed yet.
        assert_eq!(names(bundled_skills(Some(&home), "codex", &out, &[]).unwrap()), all);
        // Older (stamped by another build, untouched): this build's is added.
        let file = Target::by_agent("claude").unwrap().file_of(&home, SKILLS[1]);
        let text = std::fs::read_to_string(&file).unwrap();
        let (body, _) = crate::agent_skill::unstamp(&text);
        let old = body.replace("## ", "### ");
        let stamp = format!("<!-- loomfox-skill version=0.0.1 sha={} -->\n", crate::agent_skill::hash(&old));
        let (head, rest) = old.split_once("\n---\n").unwrap();
        std::fs::write(&file, format!("{head}\n---\n{stamp}{rest}")).unwrap();
        assert_eq!(names(bundled_skills(Some(&home), "claude", &out, &[]).unwrap()), [SKILLS[1].name]);
        // Edited by the user: theirs, so not added.
        std::fs::write(&file, format!("{text}\nAlways use tables.\n")).unwrap();
        assert!(bundled_skills(Some(&home), "claude", &out, &[]).unwrap().is_empty());
        // A worker skill of the same name wins; no home: nothing is added.
        let own = crate::resolve::SkillEntry { name: SKILLS[0].name.into(), level: crate::resolve::Level::Fox, path: out.join("x") };
        assert_eq!(names(bundled_skills(Some(&home), "codex", &out, &[own]).unwrap()), [SKILLS[1].name]);
        assert!(bundled_skills(None, "claude", &out, &[]).unwrap().is_empty());
        assert!(bundled_skills(Some(&home), "gemini", &out, &[]).unwrap().is_empty());
    }

    #[test]
    fn codex_trusts_a_folder_only_when_its_project_is_trusted() {
        let git = |dir: &Path, args: &[&str]| {
            let status = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
            assert!(status.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&status.stderr));
        };
        let dir = tempfile::tempdir().unwrap();
        let real = |path: PathBuf| path.real_path().unwrap().to_string_lossy().into_owned();
        // The folders the one `-c projects={…}` trusts, in the order written.
        let read = |args: Vec<String>| -> Vec<String> {
            if args.is_empty() {
                return Vec::new();
            }
            assert_eq!((args.len(), args[0].as_str()), (2, "-c"));
            let value = args[1].strip_prefix("projects=").unwrap();
            let table: toml::Table = toml::from_str(&format!("p = {value}")).unwrap();
            let projects = table["p"].as_table().unwrap();
            assert!(projects.values().all(|entry| entry["trust_level"].as_str() == Some("trusted")));
            let mut written: Vec<(usize, String)> =
                projects.keys().map(|key| (args[1].find(key.as_str()).unwrap(), key.clone())).collect();
            written.sort();
            written.into_iter().map(|(_, key)| key).collect()
        };
        let worktree = |project: &Path, name: &str| -> PathBuf {
            let at = project.join("work").join(name);
            std::fs::create_dir_all(project.join("work")).unwrap();
            git(&project.join("repo"), &["worktree", "add", "-q", "-b", name, at.to_str().unwrap()]);
            at
        };

        // Made with init: Loomfox's own, trusted. Its worktree follows it.
        let made = dir.path().join("made");
        std::fs::create_dir_all(&made).unwrap();
        crate::git::init_repo(&made.join("repo"), "Made").unwrap();
        let project = crate::Project::open(&made);
        let task = worktree(&made, "kts-1");
        assert_eq!(read(codex_trust_args(&project, &made.join("repo"))), [real(made.join("repo"))]);
        assert_eq!(read(codex_trust_args(&project, &task)), [real(task.clone()), real(made.join("repo"))]);
        // A symlink out of the project, even to a trusted repository, and other folders: nothing.
        let elsewhere = dir.path().join("elsewhere");
        crate::git::init_repo(&elsewhere, "Elsewhere").unwrap();
        crate::platform::symlink(&elsewhere, &made.join("work/escape")).unwrap();
        assert!(codex_trust_args(&project, &made.join("work/escape")).is_empty());
        assert!(codex_trust_args(&project, &made).is_empty());
        assert!(codex_trust_args(&project, &elsewhere).is_empty());
        // A repository made under work/ on its own (an agent's clone, say), trusted in its own
        // right, isn't the project's worktree: nothing.
        let stray = made.join("work/stray");
        crate::git::init_repo(&stray, "Stray").unwrap();
        assert!(crate::git::trusted(&stray));
        assert!(codex_trust_args(&project, &stray).is_empty());
        // Nor one whose .git file points into the project's repository.
        let fake = made.join("work/fake");
        std::fs::create_dir_all(&fake).unwrap();
        std::fs::write(fake.join(".git"), format!("gitdir: {}\n", made.join("repo/.git/worktrees/kts-1").display())).unwrap();
        assert!(codex_trust_args(&project, &fake).is_empty());

        // Cloned: a stranger's content, not trusted until the user says so; its worktree follows.
        let cloned = dir.path().join("cloned");
        std::fs::create_dir_all(&cloned).unwrap();
        git(dir.path(), &["clone", "-q", made.join("repo").to_str().unwrap(), cloned.join("repo").to_str().unwrap()]);
        let project = crate::Project::open(&cloned);
        let task = worktree(&cloned, "kts-2");
        assert!(codex_trust_args(&project, &cloned.join("repo")).is_empty());
        assert!(codex_trust_args(&project, &task).is_empty());
        crate::git::trust(&cloned.join("repo")).unwrap();
        assert_eq!(read(codex_trust_args(&project, &cloned.join("repo"))), [real(cloned.join("repo"))]);
        assert_eq!(read(codex_trust_args(&project, &task)), [real(task.clone()), real(cloned.join("repo"))]);

        // A repo/ that links out of the project isn't the project's, trusted or not.
        let linked = dir.path().join("linked");
        std::fs::create_dir_all(&linked).unwrap();
        crate::platform::symlink(&elsewhere, &linked.join("repo")).unwrap();
        assert!(codex_trust_args(&crate::Project::open(&linked), &linked.join("repo")).is_empty());

        // Added with --path: the user's folder, trusted only when they said so.
        let theirs = dir.path().join("theirs");
        git(dir.path(), &["clone", "-q", made.join("repo").to_str().unwrap(), theirs.to_str().unwrap()]);
        let external = dir.path().join("external");
        std::fs::create_dir_all(&external).unwrap();
        std::fs::write(external.join("project.toml"), format!("kind = \"code\"\nrepo = {:?}\n", theirs.to_string_lossy())).unwrap();
        let project = crate::Project::open(&external);
        assert!(project.external.is_some());
        assert!(codex_trust_args(&project, &theirs).is_empty());
        crate::git::trust(&theirs).unwrap();
        assert_eq!(read(codex_trust_args(&project, &theirs)), [real(theirs.clone())]);
    }

    #[test]
    fn every_agent_gets_the_workers_setup_the_way_its_cli_takes_it() {
        let (dir, co) = company();
        let out = dir.path().join("s");
        std::fs::write(co.join("foxes/fern/SOUL.md"), "Fern keeps the API tidy.").unwrap();
        set_model(&co, "fern", "big-model").unwrap();
        let setup = |agent: &str| session_args(&co, "fern", agent, &caps(agent), &out, None).unwrap();

        // Claude Agent Teams is Claude Code: the same arguments.
        assert_eq!(setup("claude-teams"), setup("claude"));
        assert_eq!(setup("claude").preface, None);

        // Gemini CLI and Cursor Agent: their model flag; no instructions flag, so the worker's
        // instructions (preamble, soul, skills index) come first with the first prompt.
        for (agent, flag) in [("gemini", "-m"), ("cursor-agent", "--model")] {
            let got = setup(agent);
            assert_eq!(got.args, [flag, "big-model"], "{agent}");
            let preface = got.preface.unwrap();
            assert!(preface.starts_with("You are"), "{preface}");
            assert!(preface.contains("Fern keeps the API tidy."), "{preface}");
            assert!(preface.contains("loomfox-cli"), "skills index: {preface}");
        }

        // Grok: `-m` and `--rules` (appended to its system prompt).
        let grok = setup("grok");
        assert_eq!(grok.preface, None);
        assert_eq!(&grok.args[..3], ["-m", "big-model", "--rules"]);
        assert!(grok.args[3].contains("Fern keeps the API tidy.") && grok.args[3].contains("loomfox-cli"), "{:?}", grok.args);

        // A custom agent: no flags at all (a model can't be passed), instructions first.
        let custom = session_args(&co, "fern", "my-agent", &crate::agents::NONE, &out, None).unwrap();
        assert!(custom.args.is_empty(), "{:?}", custom.args);
        assert!(custom.preface.as_deref().is_some_and(|text| text.contains("Fern keeps the API tidy.")));
    }

    #[test]
    fn a_preface_goes_before_the_first_prompt() {
        let none = SessionSetup::default();
        assert_eq!(none.prompt(Some("Fix it".into())).as_deref(), Some("Fix it"));
        assert_eq!(none.prompt(Some("  ".into())), None);
        let with = SessionSetup { preface: Some("You are Fern.".into()), ..SessionSetup::default() };
        assert_eq!(with.prompt(Some("Fix it".into())).as_deref(), Some("You are Fern.\n\nFix it"));
        assert_eq!(with.prompt(None).as_deref(), Some("You are Fern."));
    }
}
