//! Claude Code plugins: the marketplaces Claude Code knows (`~/.claude/plugins/known_marketplaces.json`),
//! each marketplace's catalog (`<its folder>/.claude-plugin/marketplace.json`) and what is installed
//! (`installed_plugins.json`). A plugin holds MCP servers, skills, commands, subagents and hooks;
//! [`Parts`] counts them from the plugin's own folder when it is on disk, else from what the
//! catalog entry declares. Only reads; installing and adding a marketplace go through
//! `claude plugin install` and `claude plugin marketplace add` ([`install_args`], [`add_marketplace_args`]).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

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
    pub servers: usize,
    pub skills: usize,
    pub commands: usize,
    pub subagents: usize,
    /// The hook events it runs on (`PreToolUse`, `Stop`…).
    pub hooks: Vec<String>,
}

impl Parts {
    /// Every agent takes MCP servers and skills; commands, subagents and hooks are Claude
    /// Code's own.
    pub fn every_agent(&self) -> bool {
        self.commands == 0 && self.subagents == 0 && self.hooks.is_empty()
    }
}

/// A plugin of a marketplace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plugin {
    pub name: String,
    pub marketplace: String,
    pub description: String,
    pub parts: Parts,
    pub installed: bool,
    /// Installed and not turned off (`enabledPlugins` in Claude Code's settings).
    pub enabled: bool,
}

impl Plugin {
    /// `name@marketplace`, what `claude plugin install` takes.
    pub fn id(&self) -> String {
        format!("{}@{}", self.name, self.marketplace)
    }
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

/// A marketplace's source as shown: a GitHub repo, a git URL, a URL or a folder.
fn source_text(source: &Value) -> String {
    let text = |key: &str| source.get(key).and_then(Value::as_str).map(str::to_string);
    text("repo").or_else(|| text("url")).or_else(|| text("path")).or_else(|| source.as_str().map(str::to_string)).unwrap_or_default()
}

/// The marketplaces in `known_marketplaces.json` (of [`plugins_dir`]), by name.
pub fn read_marketplaces(plugins: &Path) -> Vec<Marketplace> {
    let Some(json) = read_json(&plugins.join("known_marketplaces.json")) else { return Vec::new() };
    let Some(known) = json.as_object() else { return Vec::new() };
    let mut markets: Vec<Marketplace> = known
        .iter()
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

/// A plugin's parts, read from its folder (`root`, when on disk) and its catalog entry.
pub fn parts_of(root: Option<&Path>, entry: &Value) -> Parts {
    let mut parts = Parts::default();
    if let Some(root) = root {
        parts.servers = read_json(&root.join(".mcp.json")).map_or(0, |json| server_count(&json));
        parts.skills = count_in(&root.join("skills"), |path| path.join("SKILL.md").is_file());
        parts.commands = count_in(&root.join("commands"), markdown);
        parts.subagents = count_in(&root.join("agents"), markdown);
        parts.hooks = read_json(&root.join("hooks/hooks.json")).map(|json| hook_events(&json)).unwrap_or_default();
    }
    // What the entry declares inline (or as paths, counted).
    let listed = |key: &str| entry.get(key).map(|value| value.as_array().map_or(1, Vec::len)).unwrap_or(0);
    if parts.servers == 0 {
        parts.servers = entry.get("mcpServers").map_or(0, |value| if value.is_object() { server_count(value) } else { 1 });
    }
    if parts.skills == 0 {
        parts.skills = listed("skills");
    }
    if parts.commands == 0 {
        parts.commands = listed("commands");
    }
    if parts.subagents == 0 {
        parts.subagents = listed("agents");
    }
    if parts.hooks.is_empty() {
        parts.hooks = entry.get("hooks").filter(|hooks| hooks.is_object()).map(hook_events).unwrap_or_default();
    }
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
        for entry in entries {
            let Some(name) = entry.get("name").and_then(Value::as_str) else { continue };
            let id = format!("{name}@{}", market.name);
            let install = installed.iter().find(|(installed, _)| *installed == id).map(|(_, path)| path.clone());
            // A plugin in the marketplace's own repo (`"source": "./plugins/x"`) is on disk already.
            let local = entry.get("source").and_then(Value::as_str).map(|source| market.dir.join(source.trim_start_matches("./")));
            let root = install.clone().or(local);
            let description = entry.get("description").and_then(Value::as_str).unwrap_or_default().to_string();
            let on = install.is_some() && crate::mcp::is_enabled(&enabled, &id);
            all.push(Plugin { name: name.to_string(), marketplace: market.name.clone(), description, parts: parts_of(root.as_deref(), entry), installed: install.is_some(), enabled: on });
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
        all.push(Plugin { name: name.to_string(), marketplace: market.to_string(), description, parts: parts_of(Some(&path), &manifest), installed: true, enabled: on });
    }
    all
}

/// `claude plugin install`'s arguments.
pub fn install_args(plugin: &Plugin) -> Vec<String> {
    vec!["plugin".into(), "install".into(), plugin.id()]
}

/// `claude plugin marketplace add`'s arguments: a GitHub `owner/repo`, a git URL, a URL to a
/// marketplace.json, or a folder.
pub fn add_marketplace_args(source: &str) -> Vec<String> {
    vec!["plugin".into(), "marketplace".into(), "add".into(), source.trim().to_string()]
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
        assert_eq!(vercel.parts, Parts { servers: 1, skills: 1, commands: 3, subagents: 0, hooks: vec![] });
        assert!(!vercel.parts.every_agent());
        let review = find("pr-review-toolkit@official");
        assert_eq!(review.parts, Parts { servers: 0, skills: 0, commands: 2, subagents: 4, hooks: vec!["PreToolUse".into()] });
        let figma = find("figma@official");
        assert_eq!((figma.parts.servers, figma.parts.every_agent(), figma.description.as_str()), (1, true, "Frames and tokens from Figma files"));
        let stripe = find("stripe@gone");
        assert_eq!((stripe.installed, stripe.description.as_str()), (true, "Payments, customers and test cards"));
        assert_eq!(stripe.parts.hooks, ["PreToolUse", "Stop"]);
        assert_eq!((vercel.enabled, stripe.enabled, eleven.enabled), (true, false, false));

        assert_eq!(install_args(eleven), ["plugin", "install", "elevenlabs@kitsune"]);
        assert_eq!(add_marketplace_args(" acme/plugins "), ["plugin", "marketplace", "add", "acme/plugins"]);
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
