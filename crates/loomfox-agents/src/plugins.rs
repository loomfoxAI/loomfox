//! Claude Code plugins: the marketplaces Claude Code knows (`~/.claude/plugins/known_marketplaces.json`),
//! each marketplace's catalog (`<its folder>/.claude-plugin/marketplace.json`) and what is installed
//! (`installed_plugins.json`). A plugin holds MCP servers, skills, commands, subagents and hooks;
//! [`Parts`] counts them from the plugin's own folder when it is on disk (its
//! `.claude-plugin/plugin.json` and its catalog entry merged in); a plugin not on disk has
//! contents unknown ([`Parts::known`]) until it is installed. Only reads; installing and adding a
//! marketplace go through `claude plugin install` and `claude plugin marketplace add`
//! ([`install_args`], [`add_marketplace_args`]).

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// A marketplace Claude Code knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marketplace {
    pub name: String,
    /// Where it comes from, as shown: `owner/repo`, a URL or a folder.
    pub source: String,
    /// Its copy on this machine.
    pub dir: PathBuf,
}

/// What a plugin holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parts {
    /// Read from its folder on this machine. False: what its catalog entry says, which a plugin
    /// fetched from elsewhere needn't keep to, so nothing here is promised.
    pub known: bool,
    pub servers: usize,
    pub skills: usize,
    pub commands: usize,
    pub subagents: usize,
    /// The hook events it runs on (`PreToolUse`, `Stop`…).
    pub hooks: Vec<String>,
    /// It names hook files that couldn't be read (outside its folder, missing or not JSON), or
    /// gives hooks in a shape Loomfox doesn't know: it may still run hooks.
    pub unread_hooks: bool,
    /// A field of its manifest or entry in a shape Loomfox doesn't know, or a manifest that
    /// can't be read: what it holds isn't all known.
    pub unrecognised: bool,
}

impl Parts {
    /// It can run commands of its own as you work (hooks).
    pub fn runs_hooks(&self) -> bool {
        !self.hooks.is_empty() || self.unread_hooks
    }

    /// Every agent takes MCP servers and skills; commands, subagents and hooks are Claude
    /// Code's own. Only for contents read from disk.
    pub fn every_agent(&self) -> bool {
        self.known && !self.unrecognised && self.commands == 0 && self.subagents == 0 && !self.runs_hooks()
    }
}

/// A plugin of a marketplace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plugin {
    pub name: String,
    pub marketplace: String,
    /// Where the marketplace comes from, as shown ([`Marketplace::source`]); empty when it
    /// isn't known any more.
    pub market_source: String,
    /// Where the plugin itself comes from ([`Source`]).
    pub source: Source,
    pub description: String,
    pub parts: Parts,
    /// Its folder on this machine, when its contents were read.
    pub root: Option<PathBuf>,
    pub installed: bool,
    /// Installed and not turned off (`enabledPlugins` in Claude Code's settings).
    pub enabled: bool,
    /// Of Anthropic's own marketplace ([`OFFICIAL`]): only these get brand logos and names.
    pub official: bool,
}

/// Where a plugin (or a marketplace) comes from, read by its `source` field's kind. Nothing is
/// guessed from how a string looks, and an object Loomfox doesn't know, or one missing what its
/// kind needs, is [`Source::Unknown`], never filled in from anything else.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// A plain string: a folder of its marketplace (`./plugins/x`).
    Folder(String),
    /// `{"source": "github", "repo": "owner/name", "ref"?}`.
    GitHub { repo: String, git_ref: Option<String> },
    /// `{"source": "url", "url"}` or `{"source": "git-subdir", "url", "path"}`.
    Git { url: String, path: Option<String> },
    /// `{"source": "npm", "package", "registry"?}`.
    Npm { package: String, registry: Option<String> },
    /// `{"source": "directory" | "file", "path"}`: a folder or file on this machine.
    Path(String),
    #[default]
    Unknown,
}

impl Source {
    pub fn parse(value: &Value) -> Source {
        if let Some(folder) = value.as_str() {
            return if folder.trim().is_empty() { Source::Unknown } else { Source::Folder(folder.to_string()) };
        }
        let text = |key: &str| value.get(key).and_then(Value::as_str).filter(|text| !text.trim().is_empty()).map(str::to_string);
        let parsed = match value.get("source").and_then(Value::as_str) {
            Some("github") => text("repo").map(|repo| Source::GitHub { repo, git_ref: text("ref") }),
            Some("url") => text("url").map(|url| Source::Git { url, path: None }),
            Some("git-subdir") => text("url").zip(text("path")).map(|(url, path)| Source::Git { url, path: Some(path) }),
            Some("npm") => text("package").map(|package| Source::Npm { package, registry: text("registry") }),
            Some("directory" | "file") => text("path").map(Source::Path),
            _ => None,
        };
        parsed.unwrap_or(Source::Unknown)
    }

    /// As shown; None for [`Source::Unknown`] ("Unknown source").
    pub fn shown(&self) -> Option<String> {
        Some(match self {
            Source::Folder(folder) | Source::Path(folder) => folder.clone(),
            Source::GitHub { repo, git_ref: None } => repo.clone(),
            Source::GitHub { repo, git_ref: Some(git_ref) } => format!("{repo} @ {git_ref}"),
            Source::Git { url, path: None } => url.clone(),
            Source::Git { url, path: Some(path) } => format!("{url} · {path}"),
            Source::Npm { package, registry: None } => format!("npm {package}"),
            Source::Npm { package, registry: Some(registry) } => format!("npm {package} · {registry}"),
            Source::Unknown => return None,
        })
    }
}

/// What Install warns of before it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caution {
    /// Not on disk: nothing about it is known until Claude Code fetches it.
    Unknown,
    /// Its files run hooks (or name hook files that couldn't be read).
    Hooks,
}

impl Plugin {
    /// `name@marketplace`, what `claude plugin install` takes.
    pub fn id(&self) -> String {
        format!("{}@{}", self.name, self.marketplace)
    }

    /// What Install asks you to weigh first, if anything.
    pub fn caution(&self) -> Option<Caution> {
        if !self.parts.known {
            Some(Caution::Unknown)
        } else if self.parts.runs_hooks() {
            Some(Caution::Hooks)
        } else {
            None
        }
    }

    /// Where its own code comes from, as Install says it ([`Source::shown`]); None: Unknown
    /// source. Never the marketplace's source in its place: that is shown apart.
    pub fn origin(&self) -> Option<String> {
        self.source.shown()
    }
}

/// Anthropic's marketplace: its name and where it must come from. A marketplace someone else
/// calls `claude-plugins-official` is not it.
pub const OFFICIAL: (&str, &str) = ("claude-plugins-official", "anthropics/claude-plugins-official");

/// A plugin or marketplace name Loomfox shows and passes on: a letter or digit, then letters,
/// digits, `.`, `_` or `-`. Anything else is skipped, so no name reads as a flag.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|first| first.is_ascii_alphanumeric()) && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `relative` inside `base`: only plain names (a leading `./` aside), and still inside `base`
/// once links are followed. None for an absolute path, `..`, a drive or a `\\` path, or
/// anything that resolves outside.
pub fn inside(base: &Path, relative: &str) -> Option<PathBuf> {
    if relative.is_empty() || relative.starts_with('\\') || relative.contains(':') {
        return None;
    }
    let mut joined = base.to_path_buf();
    for (ix, part) in Path::new(relative).components().enumerate() {
        match part {
            Component::Normal(name) => joined.push(name),
            Component::CurDir if ix == 0 => {},
            _ => return None,
        }
    }
    let base = base.canonicalize().ok()?;
    let joined = joined.canonicalize().ok()?;
    joined.starts_with(&base).then_some(joined)
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// `~/.claude/plugins`, or under `$CLAUDE_CONFIG_DIR`.
pub fn plugins_dir(home: &Path) -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir).join("plugins"),
        None => home.join(".claude").join("plugins"),
    }
}

/// A marketplace's source as shown ([`Source::shown`]); empty when unknown.
fn source_text(source: &Value) -> String {
    Source::parse(source).shown().unwrap_or_default()
}

/// The marketplaces in `known_marketplaces.json` (of [`plugins_dir`]), by name.
pub fn read_marketplaces(plugins: &Path) -> Vec<Marketplace> {
    let Some(json) = read_json(&plugins.join("known_marketplaces.json")) else { return Vec::new() };
    let Some(known) = json.as_object() else { return Vec::new() };
    let mut markets: Vec<Marketplace> = known
        .iter()
        .filter(|(name, _)| valid_name(name))
        .map(|(name, entry)| Marketplace {
            name: name.clone(),
            source: entry.get("source").map(source_text).unwrap_or_default(),
            dir: entry.get("installLocation").and_then(Value::as_str).map(PathBuf::from).unwrap_or_else(|| plugins.join("marketplaces").join(name)),
        })
        .collect();
    markets.sort_by(|a, b| a.name.cmp(&b.name));
    markets
}

/// What is installed (`installed_plugins.json`): each `name@marketplace` and its folder.
pub fn read_installed(plugins: &Path) -> Vec<(String, PathBuf)> {
    let Some(json) = read_json(&plugins.join("installed_plugins.json")) else { return Vec::new() };
    let Some(all) = json.get("plugins").and_then(Value::as_object) else { return Vec::new() };
    all.iter()
        .filter_map(|(id, installs)| {
            let (name, market) = id.split_once('@')?;
            if !valid_name(name) || !valid_name(market) {
                return None;
            }
            let path = installs.as_array()?.first()?.get("installPath")?.as_str()?;
            Some((id.clone(), PathBuf::from(path)))
        })
        .collect()
}

/// Entries of `dir` that `keep` accepts.
fn count_in(dir: &Path, keep: impl Fn(&Path) -> bool) -> usize {
    std::fs::read_dir(dir).map(|entries| entries.flatten().filter(|entry| keep(&entry.path())).count()).unwrap_or(0)
}

fn markdown(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "md")
}

/// The hook events of a `hooks` object (`{"hooks": {"PreToolUse": […]}}` or the events directly).
fn hook_events(hooks: &Value) -> Vec<String> {
    let events = hooks.get("hooks").unwrap_or(hooks);
    events.as_object().map(|events| events.keys().cloned().collect()).unwrap_or_default()
}

/// The servers of a `.mcp.json`-shaped value (`{"mcpServers": {…}}` or the servers directly).
fn server_count(value: &Value) -> usize {
    value.get("mcpServers").unwrap_or(value).as_object().map_or(0, |servers| servers.len())
}

/// The paths a field names: one string or a list of them.
fn paths(value: &Value) -> Vec<&str> {
    match value {
        Value::String(path) => vec![path.as_str()],
        Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

/// How many things a `commands`, `agents` or `skills` field gives: a path, a list, or an object
/// of them by name. Any other shape sets `odd`.
fn field_count(value: &Value, odd: &mut bool) -> usize {
    match value {
        Value::Null => 0,
        Value::String(_) => 1,
        Value::Array(list) => list.len(),
        Value::Object(map) => map.len().max(1),
        _ => {
            *odd = true;
            0
        },
    }
}

/// A JSON file that is there: Some(Ok) read, Some(Err) there but unreadable or not JSON.
fn read_present(path: &Path) -> Option<Result<Value, ()>> {
    path.exists().then(|| read_json(path).ok_or(()))
}

/// A plugin's parts, read from its folder (`root`, when on disk; its `.claude-plugin/plugin.json`
/// merged in) and its catalog entry. Without a folder its contents are unknown: only what the
/// entry says, and [`Parts::known`] false.
pub fn parts_of(root: Option<&Path>, entry: &Value) -> Parts {
    let Some(root) = root else {
        let mut odd = false;
        let mut listed = |key: &str| entry.get(key).map_or(0, |value| field_count(value, &mut odd));
        let (skills, commands, subagents) = (listed("skills"), listed("commands"), listed("agents"));
        let hooks = entry.get("hooks");
        return Parts {
            known: false,
            unrecognised: odd,
            servers: entry.get("mcpServers").map_or(0, |value| if value.is_object() { server_count(value) } else { 1 }),
            skills,
            commands,
            subagents,
            hooks: hooks.filter(|hooks| hooks.is_object()).map(hook_events).unwrap_or_default(),
            unread_hooks: hooks.is_some_and(|hooks| !hooks.is_object()),
        };
    };
    let mut parts = Parts { known: true, ..Parts::default() };
    // A manifest or hooks file that is there but can't be read fails closed.
    let manifest = match read_present(&root.join(".claude-plugin/plugin.json")) {
        Some(Ok(manifest)) => manifest,
        Some(Err(())) => {
            parts.unrecognised = true;
            parts.unread_hooks = true;
            Value::Null
        },
        None => Value::Null,
    };
    let fields = [&manifest, entry];
    parts.servers = read_json(&root.join(".mcp.json")).map_or(0, |json| server_count(&json));
    parts.skills = count_in(&root.join("skills"), |path| path.join("SKILL.md").is_file());
    parts.commands = count_in(&root.join("commands"), markdown);
    parts.subagents = count_in(&root.join("agents"), markdown);
    let mut hooks: Vec<String> = Vec::new();
    match read_present(&root.join("hooks/hooks.json")) {
        Some(Ok(json)) => hooks.extend(hook_events(&json)),
        Some(Err(())) => parts.unread_hooks = true,
        None => {},
    }
    for field in fields {
        // Inline servers, or `.mcp.json`-shaped files in its folder.
        match field.get("mcpServers") {
            Some(inline @ Value::Object(_)) => parts.servers += server_count(inline),
            Some(named) => parts.servers += paths(named).iter().filter_map(|path| read_json(&inside(root, path)?)).map(|json| server_count(&json)).sum::<usize>(),
            None => {},
        }
        // Commands, subagents and skills it names beyond its own folders count too.
        let mut odd = false;
        parts.commands += field.get("commands").map_or(0, |value| field_count(value, &mut odd));
        parts.subagents += field.get("agents").map_or(0, |value| field_count(value, &mut odd));
        parts.skills += field.get("skills").map_or(0, |value| field_count(value, &mut odd));
        parts.unrecognised |= odd;
        // Hooks inline, as a file of its folder, or a list of either; anything else, or a file
        // that can't be read, still counts as hooks.
        let mut hook = |value: &Value, parts: &mut Parts| match value {
            Value::Object(map) => {
                let events = hook_events(value);
                if events.is_empty() && !map.is_empty() {
                    parts.unread_hooks = true;
                }
                hooks.extend(events);
            },
            Value::String(path) => match inside(root, path).and_then(|path| read_json(&path)) {
                Some(json) => hooks.extend(hook_events(&json)),
                None => parts.unread_hooks = true,
            },
            Value::Null => {},
            _ => parts.unread_hooks = true,
        };
        match field.get("hooks") {
            Some(Value::Array(list)) => list.iter().for_each(|item| match item {
                Value::Object(_) | Value::String(_) => hook(item, &mut parts),
                _ => parts.unread_hooks = true,
            }),
            Some(value) => hook(value, &mut parts),
            None => {},
        }
    }
    let mut seen = HashSet::new();
    hooks.retain(|event| seen.insert(event.clone()));
    parts.hooks = hooks;
    parts
}

/// Every plugin of every marketplace, installed ones marked; then installed plugins whose
/// marketplace isn't known any more. By marketplace, then name.
pub fn read_catalog(plugins: &Path) -> Vec<Plugin> {
    let installed = read_installed(plugins);
    let enabled = crate::mcp::read_enabled(plugins);
    let mut seen: HashSet<String> = HashSet::new();
    let mut all = Vec::new();
    for market in read_marketplaces(plugins) {
        let Some(json) = read_json(&market.dir.join(".claude-plugin/marketplace.json")) else { continue };
        let Some(entries) = json.get("plugins").and_then(Value::as_array) else { continue };
        let official = (market.name.as_str(), market.source.as_str()) == OFFICIAL;
        for entry in entries {
            let Some(name) = entry.get("name").and_then(Value::as_str).filter(|name| valid_name(name)) else { continue };
            let id = format!("{name}@{}", market.name);
            if seen.contains(&id) {
                continue;
            }
            let install = installed.iter().find(|(installed, _)| *installed == id).map(|(_, path)| path.clone());
            // A plugin in the marketplace's own repo (`"source": "./plugins/x"`) is on disk
            // already, when that folder is really inside the marketplace's.
            let local = entry.get("source").and_then(Value::as_str).and_then(|source| inside(&market.dir, source));
            let root = install.clone().or(local).filter(|root| root.is_dir());
            let description = entry.get("description").and_then(Value::as_str).unwrap_or_default().to_string();
            let on = install.is_some() && crate::mcp::is_enabled(&enabled, &id);
            all.push(Plugin {
                name: name.to_string(),
                marketplace: market.name.clone(),
                market_source: market.source.clone(),
                source: entry.get("source").map(Source::parse).unwrap_or_default(),
                description,
                parts: parts_of(root.as_deref(), entry),
                root,
                installed: install.is_some(),
                enabled: on,
                official,
            });
            seen.insert(id);
        }
    }
    for (id, path) in installed {
        if seen.contains(&id) {
            continue;
        }
        let (name, market) = id.split_once('@').unwrap_or((&id, ""));
        let manifest = read_json(&path.join(".claude-plugin/plugin.json")).unwrap_or(Value::Null);
        let description = manifest.get("description").and_then(Value::as_str).unwrap_or_default().to_string();
        let on = crate::mcp::is_enabled(&enabled, &id);
        let root = path.is_dir().then_some(path);
        let parts = parts_of(root.as_deref(), &Value::Null);
        all.push(Plugin { name: name.to_string(), marketplace: market.to_string(), description, parts, root, installed: true, enabled: on, ..Plugin::default() });
    }
    all
}

/// `claude plugin install`'s arguments.
pub fn install_args(plugin: &Plugin) -> Vec<String> {
    vec!["plugin".into(), "install".into(), plugin.id()]
}

/// `claude plugin marketplace add`'s arguments: a GitHub `owner/repo`, a git URL, a URL to a
/// marketplace.json, or a folder. None for one that would read as a flag (its `--help` takes
/// no `--`).
pub fn add_marketplace_args(source: &str) -> Option<Vec<String>> {
    let source = source.trim();
    (!source.is_empty() && !source.starts_with('-')).then(|| vec!["plugin".into(), "marketplace".into(), "add".into(), source.to_string()])
}

/// The company's own marketplaces: those added from Plugins while it was selected, kept in
/// its folder (`plugins.toml`).
pub fn company_markets(company: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(company.join("plugins.toml")) else { return Vec::new() };
    let Ok(table) = text.parse::<toml::Table>() else { return Vec::new() };
    table.get("marketplaces").and_then(toml::Value::as_array).map(|list| list.iter().filter_map(toml::Value::as_str).filter(|name| valid_name(name)).map(str::to_string).collect()).unwrap_or_default()
}

/// Notes `name` as one of the company's marketplaces ([`company_markets`]).
pub fn note_company_market(company: &Path, name: &str) -> std::io::Result<()> {
    let mut names = company_markets(company);
    if !valid_name(name) || names.iter().any(|known| known == name) {
        return Ok(());
    }
    names.push(name.to_string());
    let mut table = toml::Table::new();
    table.insert("marketplaces".into(), toml::Value::Array(names.into_iter().map(toml::Value::String).collect()));
    std::fs::write(company.join("plugins.toml"), toml::to_string(&table).map_err(std::io::Error::other)?)
}

/// The marketplace an add of `source` brought: a name not in `before`, else the one already
/// known from that source.
pub fn added_market(before: &[Marketplace], after: &[Marketplace], source: &str) -> Option<String> {
    let source = source.trim().trim_start_matches("https://github.com/").trim_end_matches('/').trim_end_matches(".git");
    after
        .iter()
        .find(|market| !before.iter().any(|old| old.name == market.name))
        .or_else(|| after.iter().find(|market| market.source.trim_end_matches('/').trim_end_matches(".git") == source))
        .map(|market| market.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn marketplaces_and_their_plugins_are_read_with_what_each_holds() {
        let home = tempfile::tempdir().unwrap();
        let plugins = home.path().join(".claude/plugins");
        let official = plugins.join("marketplaces/official");
        let team = plugins.join("marketplaces/kitsune");
        write(
            &plugins.join("known_marketplaces.json"),
            &serde_json::json!({
                "official": {"source": {"source": "github", "repo": "anthropics/claude-plugins-official"}, "installLocation": official, "lastUpdated": "2026-12-20T10:00:00.000Z"},
                "kitsune": {"source": {"source": "directory", "path": "/Users/ren/kitsune-plugins"}, "installLocation": team}
            })
            .to_string(),
        );
        write(
            &official.join(".claude-plugin/marketplace.json"),
            r#"{"name": "official", "owner": {"name": "Anthropic"}, "plugins": [
                {"name": "vercel", "description": "Deploys, logs and previews", "source": "./plugins/vercel"},
                {"name": "pr-review-toolkit", "description": "Review a branch before the PR", "source": {"source": "github", "repo": "acme/pr-review"},
                 "agents": ["./a.md", "./b.md", "./c.md", "./d.md"], "commands": ["./x.md", "./y.md"], "hooks": {"PreToolUse": []}},
                {"name": "figma", "description": "Frames and tokens from Figma files", "source": {"source": "url", "url": "https://example.invalid/figma.git"},
                 "mcpServers": {"figma": {"type": "http", "url": "https://mcp.figma.com/mcp"}}}
            ]}"#,
        );
        let vercel = official.join("plugins/vercel");
        write(&vercel.join(".mcp.json"), r#"{"mcpServers": {"vercel": {"type": "http", "url": "https://mcp.vercel.com"}}}"#);
        write(&vercel.join("commands/deploy.md"), "# Deploy");
        write(&vercel.join("commands/logs.md"), "# Logs");
        write(&vercel.join("commands/env.md"), "# Env");
        write(&vercel.join("commands/notes.txt"), "not a command");
        write(&vercel.join("skills/vercel-cli/SKILL.md"), "---\nname: vercel-cli\n---");
        write(&vercel.join("skills/empty/README.md"), "no skill here");
        write(&team.join(".claude-plugin/marketplace.json"), r#"{"name": "kitsune", "plugins": [{"name": "elevenlabs", "description": "Voice and sound for your videos", "source": "./elevenlabs"}]}"#);
        write(&team.join("elevenlabs/.mcp.json"), r#"{"elevenlabs": {"command": "npx", "args": ["-y", "elevenlabs-mcp"]}}"#);
        write(&team.join("elevenlabs/skills/voiceover/SKILL.md"), "x");
        write(&team.join("elevenlabs/skills/sound/SKILL.md"), "x");
        // Installed: vercel from its cache, and stripe from a marketplace removed since.
        let cache = plugins.join("cache");
        write(&cache.join("stripe/.mcp.json"), r#"{"mcpServers": {"stripe": {"type": "http", "url": "https://mcp.stripe.com"}}}"#);
        write(&cache.join("stripe/skills/test-cards/SKILL.md"), "x");
        write(&cache.join("stripe/.claude-plugin/plugin.json"), r#"{"name": "stripe", "description": "Payments, customers and test cards"}"#);
        write(&cache.join("stripe/hooks/hooks.json"), r#"{"hooks": {"PreToolUse": [], "Stop": []}}"#);
        write(
            &plugins.join("installed_plugins.json"),
            &serde_json::json!({"version": 2, "plugins": {
                "vercel@official": [{"scope": "user", "installPath": vercel, "version": "1.0.0"}],
                "stripe@gone": [{"scope": "user", "installPath": cache.join("stripe")}]
            }})
            .to_string(),
        );

        // Stripe is turned off; the rest Claude Code's settings don't name are on.
        write(&plugins.parent().unwrap().join("settings.json"), r#"{"enabledPlugins": {"stripe@gone": false, "vercel@official": true}}"#);

        let markets = read_marketplaces(&plugins);
        assert_eq!(markets.iter().map(|m| (m.name.as_str(), m.source.as_str())).collect::<Vec<_>>(), [("kitsune", "/Users/ren/kitsune-plugins"), ("official", "anthropics/claude-plugins-official")]);

        let all = read_catalog(&plugins);
        let find = |id: &str| all.iter().find(|plugin| plugin.id() == id).unwrap();
        let eleven = find("elevenlabs@kitsune");
        assert_eq!((eleven.installed, eleven.parts.servers, eleven.parts.skills, eleven.parts.every_agent()), (false, 1, 2, true));
        let vercel = find("vercel@official");
        assert!(vercel.installed);
        assert_eq!(vercel.parts, Parts { known: true, servers: 1, skills: 1, commands: 3, subagents: 0, hooks: vec![], unread_hooks: false, unrecognised: false });
        assert!(!vercel.parts.every_agent());
        let review = find("pr-review-toolkit@official");
        // Not on disk: what its entry says, never promised.
        assert_eq!(review.parts, Parts { known: false, servers: 0, skills: 0, commands: 2, subagents: 4, hooks: vec!["PreToolUse".into()], unread_hooks: false, unrecognised: false });
        assert_eq!((review.origin().as_deref(), review.root.is_none()), (Some("acme/pr-review"), true));
        let figma = find("figma@official");
        assert_eq!((figma.parts.servers, figma.parts.known, figma.parts.every_agent(), figma.description.as_str()), (1, false, false, "Frames and tokens from Figma files"));
        // Named like Anthropic's, but from somewhere else: no brand.
        assert!(all.iter().all(|plugin| !plugin.official));
        assert_eq!((eleven.marketplace.as_str(), eleven.market_source.as_str(), eleven.source.clone()), ("kitsune", "/Users/ren/kitsune-plugins", Source::Folder("./elevenlabs".into())));
        let stripe = find("stripe@gone");
        assert_eq!((stripe.installed, stripe.description.as_str()), (true, "Payments, customers and test cards"));
        assert_eq!(stripe.parts.hooks, ["PreToolUse", "Stop"]);
        assert_eq!((vercel.enabled, stripe.enabled, eleven.enabled), (true, false, false));

        assert_eq!(install_args(eleven), ["plugin", "install", "elevenlabs@kitsune"]);
        assert_eq!(add_marketplace_args(" acme/plugins ").unwrap(), ["plugin", "marketplace", "add", "acme/plugins"]);
    }

    /// A marketplace at `dir` called `name`, from `source`, with these catalog entries.
    fn market(plugins: &Path, name: &str, source: &str, entries: Value) -> PathBuf {
        let dir = plugins.join("marketplaces").join(name);
        let known = plugins.join("known_marketplaces.json");
        let mut all = read_json(&known).unwrap_or_else(|| serde_json::json!({}));
        all[name] = serde_json::json!({"source": {"source": "github", "repo": source}, "installLocation": dir});
        write(&known, &all.to_string());
        write(&dir.join(".claude-plugin/marketplace.json"), &serde_json::json!({"name": name, "plugins": entries}).to_string());
        dir
    }

    #[test]
    fn contents_not_read_from_disk_are_never_safe_for_every_agent() {
        let home = tempfile::tempdir().unwrap();
        let plugins = home.path().join(".claude/plugins");
        let dir = market(
            &plugins,
            "kitsune",
            "kitsune/plugins",
            serde_json::json!([
                {"name": "remote", "source": {"source": "github", "repo": "acme/remote"}},
                {"name": "voice", "source": "./voice"},
                {"name": "hooked", "source": "./hooked", "hooks": "./hooks/extra.json"},
                {"name": "lost-hooks", "source": "./lost", "hooks": ["./hooks/gone.json"]},
                {"name": "manifest", "source": "./manifest"}
            ]),
        );
        write(&dir.join("voice/.mcp.json"), r#"{"voice": {"command": "npx", "args": ["voice-mcp"]}}"#);
        write(&dir.join("voice/skills/read/SKILL.md"), "x");
        write(&dir.join("hooked/.mcp.json"), r#"{"a": {"command": "a"}}"#);
        write(&dir.join("hooked/hooks/extra.json"), r#"{"hooks": {"SessionStart": []}}"#);
        write(&dir.join("lost/.mcp.json"), r#"{"a": {"command": "a"}}"#);
        write(&dir.join("manifest/.mcp.json"), r#"{"a": {"command": "a"}}"#);
        write(&dir.join("manifest/.claude-plugin/plugin.json"), r#"{"name": "manifest", "commands": ["./extra/run.md"], "hooks": {"Stop": []}}"#);
        let all = read_catalog(&plugins);
        let find = |name: &str| all.iter().find(|plugin| plugin.name == name).unwrap().parts.clone();
        // Fetched from elsewhere and not installed: nothing is known about it.
        let remote = find("remote");
        assert!(!remote.known && !remote.every_agent());
        // Servers and skills alone, read from disk: every agent.
        let voice = find("voice");
        assert!(voice.known && voice.every_agent());
        assert_eq!((voice.servers, voice.skills), (1, 1));
        // A hooks file named in the entry is read from the plugin's folder.
        assert_eq!(find("hooked").hooks, ["SessionStart"]);
        assert!(!find("hooked").every_agent());
        // One that can't be read still counts as hooks.
        let lost = find("lost-hooks");
        assert!(lost.unread_hooks && lost.runs_hooks() && !lost.every_agent());
        // The plugin's own plugin.json is merged in.
        let manifest = find("manifest");
        assert_eq!((manifest.commands, manifest.hooks.clone()), (1, vec!["Stop".to_string()]));
        assert!(!manifest.every_agent());
    }

    #[test]
    fn a_source_outside_its_marketplace_is_never_read() {
        let home = tempfile::tempdir().unwrap();
        let plugins = home.path().join(".claude/plugins");
        let outside = home.path().join("elsewhere");
        write(&outside.join(".mcp.json"), r#"{"a": {"command": "a"}}"#);
        let dir = market(
            &plugins,
            "kitsune",
            "kitsune/plugins",
            serde_json::json!([
                {"name": "up", "source": "../../../../elsewhere"},
                {"name": "absolute", "source": outside},
                {"name": "unc", "source": "\\\\server\\share"},
                {"name": "backslash", "source": "\\elsewhere"},
                {"name": "drive", "source": "C:/elsewhere"},
                {"name": "sneaky", "source": "./plugins/../../../../elsewhere"},
                {"name": "linked", "source": "./link"},
                {"name": "fine", "source": "./plugins/fine"}
            ]),
        );
        write(&dir.join("plugins/fine/.mcp.json"), r#"{"a": {"command": "a"}}"#);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
        let all = read_catalog(&plugins);
        for plugin in &all {
            let fine = plugin.name == "fine";
            assert_eq!((plugin.name.as_str(), plugin.root.is_some(), plugin.parts.known), (plugin.name.as_str(), fine, fine));
        }
        assert_eq!(all.len(), 8);
        assert_eq!(inside(&dir, "./plugins/fine"), Some(dir.join("plugins/fine").canonicalize().unwrap()));
        assert_eq!(inside(&dir, ""), None);
    }

    #[test]
    fn names_that_could_read_as_flags_are_skipped() {
        let home = tempfile::tempdir().unwrap();
        let plugins = home.path().join(".claude/plugins");
        market(&plugins, "-evil", "acme/evil", serde_json::json!([{"name": "x", "source": "./x"}]));
        market(&plugins, "kitsune", "kitsune/plugins", serde_json::json!([{"name": "--help"}, {"name": "two words"}, {"name": "ok.name_1-2"}, {"name": "ok.name_1-2"}]));
        assert_eq!(read_marketplaces(&plugins).iter().map(|market| market.name.as_str()).collect::<Vec<_>>(), ["kitsune"]);
        assert_eq!(read_catalog(&plugins).iter().map(Plugin::id).collect::<Vec<_>>(), ["ok.name_1-2@kitsune"]);
        for name in ["", "-x", ".x", "a@b", "a/b", "a b", "ü"] {
            assert!(!valid_name(name), "{name}");
        }
        assert!(add_marketplace_args("--config=x").is_none());
        assert!(add_marketplace_args("  ").is_none());
    }

    #[test]
    fn only_anthropics_own_marketplace_is_official() {
        let home = tempfile::tempdir().unwrap();
        let plugins = home.path().join(".claude/plugins");
        market(&plugins, "claude-plugins-official", "anthropics/claude-plugins-official", serde_json::json!([{"name": "vercel"}]));
        let real = read_catalog(&plugins);
        assert!(real[0].official);
        let other = tempfile::tempdir().unwrap();
        let plugins = other.path().join(".claude/plugins");
        market(&plugins, "claude-plugins-official", "someone/claude-plugins-official", serde_json::json!([{"name": "vercel"}]));
        assert!(!read_catalog(&plugins)[0].official);
        // An official plugin of a known service takes its proper name.
        assert_eq!(crate::mcp::service_name("elevenlabs"), Some("ElevenLabs"));
        assert_eq!(crate::mcp::service_name("kitsune-tools"), None);
    }

    #[test]
    fn a_company_keeps_the_marketplaces_added_for_it() {
        let company = tempfile::tempdir().unwrap();
        assert!(company_markets(company.path()).is_empty());
        note_company_market(company.path(), "kitsune").unwrap();
        note_company_market(company.path(), "kitsune").unwrap();
        note_company_market(company.path(), "-bad").unwrap();
        assert_eq!(company_markets(company.path()), ["kitsune"]);
        let at = |name: &str, source: &str| Marketplace { name: name.into(), source: source.into(), dir: PathBuf::new() };
        let before = [at("official", "anthropics/claude-plugins-official")];
        let after = [at("official", "anthropics/claude-plugins-official"), at("kitsune", "kitsune/plugins")];
        assert_eq!(added_market(&before, &after, "kitsune/plugins").as_deref(), Some("kitsune"));
        // Added before: found by where it comes from.
        assert_eq!(added_market(&after, &after, "https://github.com/kitsune/plugins.git").as_deref(), Some("kitsune"));
        assert_eq!(added_market(&after, &after, "nobody/else"), None);
    }

    #[test]
    fn a_plugins_servers_go_to_codex_without_their_secrets() {
        let root = tempfile::tempdir().unwrap();
        write(&root.path().join(".mcp.json"), r#"{"mcpServers": {"voice": {"command": "node", "args": ["${CLAUDE_PLUGIN_ROOT}/server.js"], "env": {"VOICE_KEY": "sk-secret"}}}}"#);
        let servers = crate::mcp::plugin_servers(root.path());
        assert_eq!(servers.iter().map(|server| server.name.as_str()).collect::<Vec<_>>(), ["voice"]);
        // Only Claude Code fills in the plugin's folder; Codex gets it written out.
        assert_eq!(servers[0].transport.args, [format!("{}/server.js", root.path().display())]);
        let change = crate::mcp::copy_change(&servers[0], crate::mcp::Target::Codex, root.path());
        assert_eq!(change.missing, ["VOICE_KEY"]);
        assert!(change.steps.iter().all(|step| step.target == crate::mcp::Target::Codex && !step.args.iter().any(|arg| arg.contains("sk-secret"))));
    }

    #[test]
    fn a_plugins_servers_never_overwrite_one_codex_has() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("plugin");
        write(&root.join(".mcp.json"), r#"{"mcpServers": {"voice": {"command": "node", "args": ["v.js"]}, "notes": {"url": "https://notes.example/mcp"}}}"#);
        // Named after the plugin, so a "voice" of your own is left alone.
        write(&home.path().join(".codex/config.toml"), "[mcp_servers.voice]\ncommand = \"mine\"\n");
        let servers = crate::mcp::plugin_codex_servers(home.path(), "eleven", &root).unwrap();
        let mut shown: Vec<(String, String)> = servers.iter().map(|server| (server.name.clone(), server.transport.target())).collect();
        shown.sort();
        assert_eq!(shown, [("eleven-notes".to_string(), "https://notes.example/mcp".to_string()), ("eleven-voice".to_string(), "node v.js".to_string())]);
        // One already there by that name: refused, naming it.
        write(&home.path().join(".codex/config.toml"), "[mcp_servers.voice]\ncommand = \"mine\"\n\n[mcp_servers.eleven-voice]\ncommand = \"other\"\n");
        assert_eq!(crate::mcp::plugin_codex_servers(home.path(), "eleven", &root), Err(vec!["eleven-voice".to_string()]));
    }

    #[test]
    fn install_names_where_a_plugin_comes_from_and_what_it_may_do() {
        let plugin = |source: Value, parts: Parts| Plugin { name: "x".into(), marketplace: "kitsune".into(), market_source: "kitsune-studio/plugins".into(), source: Source::parse(&source), parts, ..Plugin::default() };
        let known = Parts { known: true, servers: 1, ..Parts::default() };
        let folder = plugin(serde_json::json!("./tools"), known.clone());
        assert_eq!((folder.caution(), folder.origin().as_deref()), (None, Some("./tools")));
        assert_eq!(plugin(serde_json::json!({"source": "github", "repo": "acme/remote"}), Parts::default()).caution(), Some(Caution::Unknown));
        let hooked = Parts { hooks: vec!["Stop".into()], ..known.clone() };
        assert_eq!(plugin(serde_json::json!("./tools"), hooked).caution(), Some(Caution::Hooks));
        let unread = Parts { unread_hooks: true, ..known.clone() };
        assert_eq!(plugin(serde_json::json!("./tools"), unread).caution(), Some(Caution::Hooks));
        // An unknown or incomplete source reads Unknown source: never the marketplace's.
        for source in [serde_json::json!({"source": "pypi", "package": "x"}), serde_json::json!({"source": "github"}), serde_json::json!({"repo": "acme/x"}), serde_json::json!(""), serde_json::json!(7)] {
            let unknown = plugin(source.clone(), known.clone());
            assert_eq!((unknown.source.clone(), unknown.origin()), (Source::Unknown, None), "{source}");
        }
    }

    #[test]
    fn each_kind_of_source_is_read_by_its_kind() {
        let parse = |value: Value| Source::parse(&value);
        assert_eq!(parse(serde_json::json!("./plugins/x")), Source::Folder("./plugins/x".into()));
        // A string is a folder whatever it looks like; only objects say otherwise.
        assert_eq!(parse(serde_json::json!("acme/remote")), Source::Folder("acme/remote".into()));
        assert_eq!(parse(serde_json::json!({"source": "github", "repo": "acme/x", "ref": "v2"})).shown().as_deref(), Some("acme/x @ v2"));
        assert_eq!(parse(serde_json::json!({"source": "url", "url": "https://git.example/x.git"})).shown().as_deref(), Some("https://git.example/x.git"));
        assert_eq!(parse(serde_json::json!({"source": "git-subdir", "url": "https://git.example/mono.git", "path": "plugins/x"})).shown().as_deref(), Some("https://git.example/mono.git · plugins/x"));
        assert_eq!(parse(serde_json::json!({"source": "git-subdir", "url": "https://git.example/mono.git"})), Source::Unknown, "a subdir needs its path");
        assert_eq!(parse(serde_json::json!({"source": "npm", "package": "@acme/x", "registry": "https://npm.example"})).shown().as_deref(), Some("npm @acme/x · https://npm.example"));
        assert_eq!(parse(serde_json::json!({"source": "npm"})), Source::Unknown);
        assert_eq!(parse(serde_json::json!({"source": "directory", "path": "/opt/plugins"})), Source::Path("/opt/plugins".into()));
        assert_eq!(parse(serde_json::json!({"source": "file", "path": "/opt/m.json"})).shown().as_deref(), Some("/opt/m.json"));
        assert_eq!(parse(serde_json::json!({"source": "ftp", "url": "ftp://x"})), Source::Unknown);
        assert_eq!(parse(serde_json::json!({"source": "git", "url": "https://git.example/x.git"})), Source::Unknown, "not a kind Claude Code documents");
        assert_eq!(parse(serde_json::json!({"source": "url", "url": " "})), Source::Unknown);
    }

    #[test]
    fn hooks_and_fields_in_shapes_not_known_fail_closed() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        write(&root.join(".mcp.json"), r#"{"a": {"command": "a"}}"#);
        let parts = |entry: Value| parts_of(Some(root), &entry);
        assert!(parts(serde_json::json!({})).every_agent());
        // A list of hooks: a path is read, an object is events, anything else is hooks unread.
        write(&root.join("h.json"), r#"{"hooks": {"Stop": []}}"#);
        let listed = parts(serde_json::json!({"hooks": ["./h.json", {"PreToolUse": []}]}));
        assert_eq!(listed.hooks, ["Stop", "PreToolUse"]);
        assert!(parts(serde_json::json!({"hooks": [7]})).unread_hooks);
        assert!(parts(serde_json::json!({"hooks": true})).unread_hooks);
        assert!(parts(serde_json::json!({"hooks": {"hooks": 3}})).unread_hooks);
        // Commands and agents given as objects count; other shapes are not known.
        assert_eq!(parts(serde_json::json!({"commands": {"deploy": "./d.md", "logs": "./l.md"}})).commands, 2);
        assert_eq!(parts(serde_json::json!({"agents": {"reviewer": {}}})).subagents, 1);
        let odd = parts(serde_json::json!({"commands": 3}));
        assert!(odd.unrecognised && !odd.every_agent());
        // Files that are there but can't be read.
        write(&root.join("hooks/hooks.json"), "not json");
        assert!(parts(serde_json::json!({})).unread_hooks);
        std::fs::remove_file(root.join("hooks/hooks.json")).unwrap();
        write(&root.join(".claude-plugin/plugin.json"), "{ broken");
        let broken = parts(serde_json::json!({}));
        assert!(broken.unrecognised && broken.unread_hooks && !broken.every_agent());
    }

    #[test]
    fn nothing_on_disk_reads_as_no_plugins() {
        let home = tempfile::tempdir().unwrap();
        let plugins = home.path().join(".claude/plugins");
        assert!(read_marketplaces(&plugins).is_empty());
        assert!(read_catalog(&plugins).is_empty());
        write(&plugins.join("known_marketplaces.json"), "not json");
        assert!(read_catalog(&plugins).is_empty());
    }
}
