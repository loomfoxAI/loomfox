//! The agent CLIs Loomfox can start: the built-ins, plus custom ones from `agents.toml`, and
//! where each one's binary is on the login shell's PATH.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use loomfox_core::agents::{self as caps, AgentsFile, Caps};

/// How an agent reports its state back to Loomfox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hooks {
    /// `claude --settings` with command hooks (see [`crate::hook`]).
    Claude,
    /// `codex -c notify=[...]`.
    Codex,
    /// `devin --config <copy>`: the user's config with command hooks added (see [`crate::devin`]).
    Devin,
    /// Nothing: running or exited only.
    None,
}

/// One agent the "+" menu can start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSpec {
    /// Stable id: `claude`, `codex`, ... or a custom agent's id.
    pub id: String,
    pub name: String,
    /// The program, looked up on the login shell's PATH.
    pub command: String,
    pub args: Vec<String>,
    /// Extra environment for the process.
    pub env: Vec<(String, String)>,
    pub hooks: Hooks,
    pub builtin: bool,
    pub enabled: bool,
    /// The install command from the agent's docs, shown when it isn't on the PATH.
    pub install: Option<String>,
    /// What its CLI can be handed (model, instructions, MCP servers, skills, one-shot calls),
    /// from its own flags. Custom agents: none.
    pub caps: &'static Caps,
    /// Recommended, in this order (1 first), when it is installed; None: not recommended.
    pub recommended: Option<u8>,
    /// The agent this one is a mode of (Claude Agent Teams: `claude`), sharing its program,
    /// skills and logo. Onboarding lists only the agent itself.
    pub variant_of: Option<&'static str>,
}

impl AgentSpec {
    fn builtin(id: &str, name: &str, command: &str, hooks: Hooks) -> Self {
        Self {
            install: install_method(id).map(|method| method.command.to_string()),
            id: id.into(),
            name: name.into(),
            command: command.into(),
            args: Vec::new(),
            env: Vec::new(),
            hooks,
            builtin: true,
            enabled: true,
            caps: builtin_caps(id),
            recommended: recommended_rank(id),
            variant_of: None,
        }
    }
}

/// Each built-in's capabilities ([`Caps`]), from its CLI's own flags; see each constant in
/// [`loomfox_core::agents`] for where they were checked. Built-ins whose flags haven't been
/// checked get none: their workers' instructions come with the first prompt.
fn builtin_caps(id: &str) -> &'static Caps {
    match id {
        "claude" | "claude-teams" => &caps::CLAUDE,
        "codex" => &caps::CODEX,
        "gemini" => &caps::GEMINI,
        "cursor-agent" => &caps::CURSOR,
        "grok" => &caps::GROK,
        "qwen" => &caps::QWEN,
        "devin" => &caps::DEVIN,
        "droid" => &caps::DROID,
        DEVIN_CLOUD => &caps::DEVIN_CLOUD,
        _ => &caps::NONE,
    }
}

/// The agents Loomfox recommends, in order, when they are installed.
fn recommended_rank(id: &str) -> Option<u8> {
    Some(match id {
        "claude" => 1,
        "codex" => 2,
        "gemini" => 3,
        "opencode" => 4,
        _ => return None,
    })
}

/// The built-in agents, in menu order.
pub fn builtins() -> Vec<AgentSpec> {
    let mut teams = AgentSpec::builtin("claude-teams", "Claude Agent Teams", "claude", Hooks::Claude);
    // https://code.claude.com/docs/en/agent-teams: "setting the
    // `CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS` environment variable to `1`".
    teams.env.push(("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS".into(), "1".into()));
    teams.variant_of = Some("claude");
    let builtin = AgentSpec::builtin;
    vec![
        builtin("claude", "Claude Code", "claude", Hooks::Claude),
        teams,
        builtin("codex", "Codex", "codex", Hooks::Codex),
        builtin("gemini", "Gemini CLI", "gemini", Hooks::None),
        // Cursor's installer links `agent` and keeps `cursor-agent` as the older name.
        builtin("cursor-agent", "Cursor Agent", "cursor-agent", Hooks::None),
        builtin("grok", "Grok", "grok", Hooks::None),
        builtin("opencode", "OpenCode", "opencode", Hooks::None),
        builtin("amp", "Amp", "amp", Hooks::None),
        builtin("aider", "Aider", "aider", Hooks::None),
        builtin("droid", "Factory Droid", "droid", Hooks::None),
        builtin("qwen", "Qwen Code", "qwen", Hooks::None),
        builtin("goose", "Goose", "goose", Hooks::None),
        builtin("copilot", "GitHub Copilot CLI", "copilot", Hooks::None),
        builtin("crush", "Crush", "crush", Hooks::None),
        builtin("kiro", "Kiro CLI", "kiro-cli", Hooks::None),
        builtin("devin", "Devin CLI", "devin", Hooks::Devin),
        devin_cloud(),
    ]
}

/// The id of Devin cloud: a task run as a session in Devin's cloud, which `loomfox devin run`
/// starts and follows in the tab ([`crate::devin_cloud`]). It reports its own states.
pub const DEVIN_CLOUD: &str = "devin-cloud";

fn devin_cloud() -> AgentSpec {
    let mut spec = AgentSpec::builtin(DEVIN_CLOUD, "Devin (cloud)", "loomfox", Hooks::None);
    spec.args = vec!["devin".into(), "run".into()];
    spec
}

/// Whether the agent takes its first prompt as an argument ([`Caps::prompt_arg`]); others get
/// it typed in.
pub fn takes_prompt(spec: &AgentSpec) -> bool {
    spec.caps.prompt_arg
}

/// The agent `id` is a mode of ([`AgentSpec::variant_of`]), for a built-in.
pub fn variant_of(id: &str) -> Option<&'static str> {
    builtin_specs().iter().find(|spec| spec.id == id).and_then(|spec| spec.variant_of)
}

/// [`builtins`], made once: for lookups on every frame (logos).
fn builtin_specs() -> &'static [AgentSpec] {
    static SPECS: std::sync::OnceLock<Vec<AgentSpec>> = std::sync::OnceLock::new();
    SPECS.get_or_init(builtins)
}

/// A program an install method needs that a fresh Mac may not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    Homebrew,
    Node,
}

impl Needs {
    pub const ALL: [Needs; 2] = [Needs::Homebrew, Needs::Node];

    /// The program looked up on the PATH.
    pub fn program(self) -> &'static str {
        match self {
            Needs::Homebrew => "brew",
            Needs::Node => "npm",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Needs::Homebrew => "Homebrew",
            Needs::Node => "Node.js",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Needs::Homebrew => "Needs Homebrew",
            Needs::Node => "Needs Node.js",
        }
    }

    /// Where to get it.
    pub fn url(self) -> &'static str {
        match self {
            Needs::Homebrew => "https://brew.sh",
            Needs::Node => "https://nodejs.org/en/download",
        }
    }
}

/// How an agent installs on macOS: the command as its own docs give it, and that page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallMethod {
    pub command: &'static str,
    /// The page the command was copied from; "How to install" opens the same page.
    pub source: &'static str,
    pub needs: Option<Needs>,
    /// Where it puts the program, as far as its docs say.
    pub installs_to: &'static str,
}

/// How Loomfox installs a built-in on this computer: [`posix_install_method`] on macOS and
/// Linux. None on Windows, whose agents' cards keep only "How to install": those commands are
/// POSIX shell (`curl … | bash`, Homebrew), which PowerShell can't run and which would install
/// into WSL if its bash came first.
pub fn install_method(id: &str) -> Option<InstallMethod> {
    if cfg!(windows) {
        return None;
    }
    posix_install_method(id)
}

/// Each built-in's install method for macOS, copied from the page in `source` (checked
/// 2026-12-05): the vendor's own installer where it has one, else Homebrew. Cursor Agent has
/// none: its CLI page now only shows xAI's Grok installer, so it keeps "How to install" only.
fn posix_install_method(id: &str) -> Option<InstallMethod> {
    const PRINTS: &str = "The folder its installer picks; it prints where.";
    const BREW: &str = "Homebrew's bin folder (/opt/homebrew/bin on Apple silicon).";
    let method = |command, source, installs_to| InstallMethod { command, source, needs: None, installs_to };
    Some(match id {
        // https://code.claude.com/docs/en/setup: "Native Install (Recommended)", macOS.
        "claude" | "claude-teams" => method(
            "curl -fsSL https://claude.ai/install.sh | bash",
            "https://code.claude.com/docs/en/setup",
            "~/.local/bin/claude",
        ),
        // https://github.com/openai/codex README: "Run the following on Mac or Linux".
        "codex" => {
            method("curl -fsSL https://chatgpt.com/codex/install.sh | sh", "https://github.com/openai/codex", PRINTS)
        },
        // https://github.com/google-gemini/gemini-cli README: "Install globally with Homebrew".
        "gemini" => InstallMethod {
            needs: Some(Needs::Homebrew),
            ..method("brew install gemini-cli", "https://github.com/google-gemini/gemini-cli", BREW)
        },
        // https://docs.grok.com/build/overview#install: "macOS / Linux / WSL".
        "grok" => method(
            "curl -fsSL https://x.ai/cli/unified/install.sh | bash",
            "https://docs.grok.com/build/overview#install",
            PRINTS,
        ),
        // https://opencode.ai/docs/: the curl install, listed first.
        "opencode" => method("curl -fsSL https://opencode.ai/v2/install | bash", "https://opencode.ai/docs/", PRINTS),
        // https://ampcode.com/docs/cli.
        "amp" => method("curl -fsSL https://ampcode.com/install.sh | bash", "https://ampcode.com/docs/cli", PRINTS),
        // https://aider.chat/docs/install.html: "One-liners", Mac & Linux.
        "aider" => {
            method("curl -LsSf https://aider.chat/install.sh | sh", "https://aider.chat/docs/install.html", PRINTS)
        },
        // https://docs.factory.com/droid-cli/quickstart: the macOS/Linux option.
        "droid" => method(
            "curl -fsSL https://app.factory.ai/cli | sh",
            "https://docs.factory.com/droid-cli/quickstart",
            PRINTS,
        ),
        // https://github.com/QwenLM/qwen-code README: "Linux / macOS".
        "qwen" => method(
            "curl -fsSL https://qwen-code-assets.oss-cn-hangzhou.aliyuncs.com/installation/install-qwen-standalone.sh | bash",
            "https://github.com/QwenLM/qwen-code",
            PRINTS,
        ),
        // https://goose-docs.ai/docs/quickstart/: macOS, the goose CLI tab.
        "goose" => method(
            "curl -fsSL https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh | bash",
            "https://goose-docs.ai/docs/quickstart/",
            PRINTS,
        ),
        // The install script section of GitHub's Copilot CLI docs (macOS and Linux).
        "copilot" => method(
            "curl -fsSL https://gh.io/copilot-install | bash",
            "https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli",
            "~/.local/bin (installed as you, not as root).",
        ),
        // https://github.com/charmbracelet/crush README: "Installation".
        "crush" => InstallMethod {
            needs: Some(Needs::Homebrew),
            ..method("brew install charmbracelet/tap/crush", "https://github.com/charmbracelet/crush", BREW)
        },
        // https://kiro.dev/docs/cli/: "Install on macOS, Linux, or Windows".
        "kiro" => method("curl -fsSL https://cli.kiro.dev/install | bash", "https://kiro.dev/docs/cli/", PRINTS),
        // https://docs.devin.ai/cli: the "macOS / Linux / WSL" tab. Its script links
        // ~/.local/bin/devin to the version it downloads.
        "devin" => method(
            "curl -fsSL https://cli.devin.ai/install.sh | bash",
            "https://docs.devin.ai/cli",
            "~/.local/bin/devin",
        ),
        _ => return None,
    })
}

/// The built-ins with `agents.toml` applied (on/off), then the custom agents it defines.
pub fn agents(file: &AgentsFile) -> Vec<AgentSpec> {
    let mut agents = builtins();
    for agent in &mut agents {
        agent.enabled = file.enabled(&agent.id);
    }
    for entry in &file.agents {
        if agents.iter().any(|agent| agent.id == entry.id) {
            continue;
        }
        let Some(command) = entry.command.clone().filter(|command| !command.trim().is_empty()) else { continue };
        agents.push(AgentSpec {
            id: entry.id.clone(),
            name: entry.name.clone().unwrap_or_else(|| entry.id.clone()),
            command,
            args: entry.args.clone(),
            env: Vec::new(),
            hooks: Hooks::None,
            builtin: false,
            enabled: entry.enabled,
            install: None,
            caps: &caps::NONE,
            recommended: None,
            variant_of: None,
        });
    }
    agents
}

/// The agents of `agents` that can start: switched on and found on the PATH (`found`, from
/// [`detect`]).
pub fn installed<'a>(agents: &'a [AgentSpec], found: &HashMap<String, Option<PathBuf>>) -> Vec<&'a AgentSpec> {
    agents.iter().filter(|spec| spec.enabled && found.get(&spec.command).is_some_and(Option::is_some)).collect()
}

/// The agent a launch runs when none is named, for the app, the command and the host alike:
/// `last` (the one last started) when it is installed, else the best recommended one installed,
/// else the first installed in catalog order. None when no agent is installed: say
/// [`no_agent_message`].
pub fn default_agent(agents: &[AgentSpec], found: &HashMap<String, Option<PathBuf>>, last: Option<&str>) -> Option<AgentSpec> {
    let installed = installed(agents, found);
    last.and_then(|last| installed.iter().find(|spec| spec.id == last))
        .or_else(|| installed.iter().filter(|spec| spec.recommended.is_some()).min_by_key(|spec| spec.recommended))
        .or_else(|| installed.first())
        .map(|spec| (*spec).clone())
}

/// The agent to recommend among `agents`: the best-ranked installed one, else the best-ranked.
pub fn recommended<'a>(agents: &'a [AgentSpec], found: &HashMap<String, Option<PathBuf>>) -> Option<&'a AgentSpec> {
    let ranked = |list: Vec<&'a AgentSpec>| list.into_iter().filter(|spec| spec.recommended.is_some()).min_by_key(|spec| spec.recommended);
    ranked(installed(agents, found)).or_else(|| ranked(agents.iter().collect()))
}

/// What to say when no agent is installed, naming the one to start with.
pub fn no_agent_message(agents: &[AgentSpec]) -> String {
    match recommended(agents, &HashMap::new()) {
        Some(spec) => format!("No agent is installed. Install one in Settings › Agents ({} is the one to start with).", spec.name),
        None => "No agent is installed. Install one in Settings › Agents.".to_string(),
    }
}

/// A built-in agent's name by its id; the id itself for one the catalog doesn't know.
pub fn name_of(id: &str) -> String {
    builtin_specs().iter().find(|spec| spec.id == id).map(|spec| spec.name.clone()).unwrap_or_else(|| id.to_string())
}

/// How long a read of the login shell's PATH is used before it is read again, so an agent
/// installed while a long-running process (the session host) is up is found.
pub const LOGIN_PATH_FOR: std::time::Duration = std::time::Duration::from_secs(5 * 60);

static LOGIN: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);

/// The PATH agents are looked up on: the login shell's ([`login_path`], read again after
/// [`LOGIN_PATH_FOR`]), with `LOOMFOX_AGENT_PATH`'s folders first (stub agents, for tests and
/// screenshots).
pub fn agent_path() -> String {
    shared_login(false)
}

/// [`agent_path`] read from the login shell now: for an agent that wasn't found, which may have
/// been installed since the last read.
pub fn agent_path_fresh() -> String {
    shared_login(true)
}

fn shared_login(fresh: bool) -> String {
    let mut cache = LOGIN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = cached_login(&mut cache, fresh, || login_path().unwrap_or_else(|| std::env::var("PATH").unwrap_or_default()));
    with_stubs(&path, std::env::var("LOOMFOX_AGENT_PATH").ok().as_deref())
}

/// The cached login PATH, or `read`'s when `fresh`, when there is none, or when it is older than
/// [`LOGIN_PATH_FOR`].
fn cached_login(cache: &mut Option<(String, std::time::Instant)>, fresh: bool, read: impl FnOnce() -> String) -> String {
    match cache.as_ref() {
        Some((path, at)) if !fresh && at.elapsed() < LOGIN_PATH_FOR => path.clone(),
        _ => {
            let path = read();
            *cache = Some((path.clone(), std::time::Instant::now()));
            path
        },
    }
}

/// Where each of `specs`' programs is on [`agent_path`]; read again from the login shell when
/// `want` (an agent's command; None: any agent) isn't found there.
pub fn detect_fresh(specs: &[AgentSpec], want: Option<&str>) -> HashMap<String, Option<PathBuf>> {
    let found = detect(specs, &agent_path());
    if missing(&found, want) { detect(specs, &agent_path_fresh()) } else { found }
}

fn missing(found: &HashMap<String, Option<PathBuf>>, want: Option<&str>) -> bool {
    match want {
        Some(command) => found.get(command).is_none_or(Option::is_none),
        None => found.values().all(Option::is_none),
    }
}

fn with_stubs(path: &str, stubs: Option<&str>) -> String {
    match stubs.filter(|stubs| !stubs.is_empty()) {
        Some(stubs) => format!("{stubs}{}{path}", loomfox_core::platform::PATH_SEPARATOR),
        None => path.to_string(),
    }
}

/// The PATH of the user's login shell, the one agent tabs start through. Shell startup files
/// can print (conda's `(base)`, banners), so the value is read between markers.
pub fn login_path() -> Option<String> {
    // Windows has no login shell: programs get the user's PATH as this process has it.
    if cfg!(windows) {
        return std::env::var("PATH").ok();
    }
    let shell = std::env::var("SHELL").ok().filter(|shell| !shell.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
    let output =
        loomfox_core::platform::command(shell).args(["-lc", "printf '__LOOMFOX_PATH__%s__LOOMFOX_PATH__' \"$PATH\""]).output().ok()?;
    parse_marked_path(&String::from_utf8_lossy(&output.stdout))
}

fn parse_marked_path(text: &str) -> Option<String> {
    const MARK: &str = "__LOOMFOX_PATH__";
    let start = text.find(MARK)? + MARK.len();
    let end = start + text[start..].find(MARK)?;
    Some(text[start..end].to_string())
}

/// Where `command` resolves on `path` (a `PATH` value): the first executable file. A command
/// with a `/` is checked as is. On Windows `claude` is found as `claude.exe`, `claude.cmd` and
/// so on, in `PATHEXT` order.
pub fn find_on_path(command: &str, path: &str) -> Option<PathBuf> {
    use loomfox_core::platform;
    if platform::is_path_like(command) {
        let candidate = PathBuf::from(command);
        return platform::is_executable(&candidate).then_some(candidate);
    }
    let names = platform::executable_names(command);
    // On Windows a relative or empty PATH entry means the current folder, where anyone could
    // have put a `claude.exe`: never searched there.
    std::env::split_paths(path)
        .filter(|dir| !cfg!(windows) || dir.is_absolute())
        .find_map(|dir| names.iter().map(|name| dir.join(name)).find(|candidate| platform::is_executable(candidate)))
}

/// Where each built-in agent's own docs say how to install it, for "How to install" links: the
/// page its install command comes from, else its docs (from Orca's agent catalog, `homepageUrl`).
pub fn docs_url(id: &str) -> Option<&'static str> {
    // The docs page an install command was copied from, on every system.
    if let Some(method) = posix_install_method(id).filter(|_| id != "claude-teams") {
        return Some(method.source);
    }
    Some(match id {
        "claude-teams" => "https://code.claude.com/docs/en/agent-teams",
        "cursor-agent" => "https://cursor.com/cli",
        DEVIN_CLOUD => "https://docs.devin.ai/api-reference/overview",
        _ => return None,
    })
}

/// The version an agent's program reports for `--version` (its first `1.2.3`-like word), or
/// `None` when it prints none within `timeout`. The program is ended if it takes longer.
pub fn version(program: &Path, timeout: std::time::Duration) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = loomfox_core::platform::command(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = std::time::Instant::now();
    while child.try_wait().ok()?.is_none() {
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    let mut text = String::new();
    child.stdout.take()?.read_to_string(&mut text).ok()?;
    parse_version(&text)
}

fn parse_version(text: &str) -> Option<String> {
    text.split(|ch: char| ch.is_whitespace() || ch == ',' || ch == '(' || ch == ')').find_map(|word| {
        let word = word.trim_start_matches('v');
        let mut parts = word.split('.');
        let numeric = |part: Option<&str>| part.is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
        (numeric(parts.next()) && numeric(parts.next())).then(|| word.to_string())
    })
}

/// Resolves every agent's command on `path`. Commands shared by several agents are looked up once.
pub fn detect(agents: &[AgentSpec], path: &str) -> HashMap<String, Option<PathBuf>> {
    let mut found: HashMap<String, Option<PathBuf>> = HashMap::new();
    for agent in agents {
        found.entry(agent.command.clone()).or_insert_with(|| find_on_path(&agent.command, path));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_from_what_agents_print() {
        assert_eq!(parse_version("2.1.4 (Claude Code)\n").as_deref(), Some("2.1.4"));
        assert_eq!(parse_version("codex-cli 0.98.0").as_deref(), Some("0.98.0"));
        assert_eq!(parse_version("goose v1.12.1").as_deref(), Some("1.12.1"));
        assert_eq!(parse_version("no version here 7"), None);
        assert!(builtins().iter().all(|agent| docs_url(&agent.id).is_some()), "every built-in has docs");
    }
    use loomfox_core::agents::AgentEntry;

    fn stub(dir: &Path, name: &str, mode: u32) {
        let path = dir.join(name);
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        loomfox_core::platform::set_mode(&path, mode).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn finds_programs_by_their_pathext_names_on_windows() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        stub(first.path(), "claude", 0o755); // npm's sh script: Windows can't run it
        stub(second.path(), "claude.exe", 0o755);
        stub(first.path(), "codex.cmd", 0o755);
        let path = std::env::join_paths([first.path(), second.path()]).unwrap().into_string().unwrap();
        assert_eq!(find_on_path("claude", &path), Some(second.path().join("claude.exe")));
        assert_eq!(find_on_path("codex", &path), Some(first.path().join("codex.cmd")));
        assert_eq!(find_on_path("gemini", &path), None);
        let absolute = second.path().join("claude.exe");
        assert_eq!(find_on_path(absolute.to_str().unwrap(), ""), Some(absolute.clone()));
    }

    #[cfg(unix)]
    #[test]
    fn finds_executables_on_a_fake_path() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        stub(first.path(), "codex", 0o644); // not executable: skipped
        stub(second.path(), "codex", 0o755);
        stub(second.path(), "claude", 0o755);
        std::fs::create_dir(first.path().join("gemini")).unwrap(); // a folder, not a program
        let path = std::env::join_paths([first.path(), second.path()]).unwrap().into_string().unwrap();

        assert_eq!(find_on_path("codex", &path), Some(second.path().join("codex")));
        assert_eq!(find_on_path("gemini", &path), None);
        assert_eq!(find_on_path("aider", &path), None);
        let absolute = second.path().join("claude");
        assert_eq!(find_on_path(absolute.to_str().unwrap(), ""), Some(absolute.clone()));

        let found = detect(&builtins(), &path);
        assert_eq!(found["claude"], Some(absolute));
        assert_eq!(found["amp"], None);
        // Claude Code and Claude Agent Teams share one lookup.
        assert_eq!(found.len(), builtins().len() - 1);
    }

    #[test]
    fn builtins_have_unique_ids_and_install_from_their_docs() {
        let specs = builtins();
        let mut ids: Vec<&str> = specs.iter().map(|spec| spec.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), specs.len());
        for id in ["droid", "qwen", "goose", "copilot", "crush", "kiro", "devin"] {
            assert!(specs.iter().any(|spec| spec.id == id), "{id}");
        }
        assert_eq!(specs.iter().find(|spec| spec.id == "kiro").map(|spec| spec.command.as_str()), Some("kiro-cli"));
        // Every built-in but Cursor Agent (no confirmed command) and Devin cloud (Loomfox's own
        // command) installs from its docs' own page.
        for spec in &specs {
            let method = posix_install_method(&spec.id);
            assert_eq!(method.is_none(), matches!(spec.id.as_str(), "cursor-agent" | DEVIN_CLOUD), "{}", spec.id);
            // Windows offers no install command, only the docs link.
            let offered = if cfg!(windows) { None } else { method.map(|method| method.command) };
            assert_eq!(spec.install.as_deref(), offered);
            assert_eq!(install_method(&spec.id).is_some(), offered.is_some());
            if spec.id != "claude-teams" {
                assert_eq!(docs_url(&spec.id), method.map(|method| method.source).or(docs_url(&spec.id)));
                assert!(docs_url(&spec.id).is_some(), "{}", spec.id);
            }
        }
        assert_eq!(posix_install_method("crush").and_then(|method| method.needs), Some(Needs::Homebrew));
    }

    #[test]
    fn the_login_path_is_read_again_when_old_or_asked() {
        let mut cache = None;
        let mut reads = 0;
        let mut read = |cache: &mut Option<(String, std::time::Instant)>, fresh: bool| {
            cached_login(cache, fresh, || {
                reads += 1;
                format!("/bin:/read{reads}")
            })
        };
        assert_eq!(read(&mut cache, false), "/bin:/read1");
        assert_eq!(read(&mut cache, false), "/bin:/read1", "kept while recent");
        assert_eq!(read(&mut cache, true), "/bin:/read2", "read again when asked");
        if let Some(old) = std::time::Instant::now().checked_sub(LOGIN_PATH_FOR + std::time::Duration::from_secs(1)) {
            cache.as_mut().unwrap().1 = old;
            assert_eq!(read(&mut cache, false), "/bin:/read3", "read again when old");
        }
        // Reading again is for an agent that isn't there.
        let found: HashMap<String, Option<PathBuf>> =
            [("claude".to_string(), Some(PathBuf::from("/bin/claude"))), ("gemini".to_string(), None)].into();
        assert!(!missing(&found, None));
        assert!(!missing(&found, Some("claude")));
        assert!(missing(&found, Some("gemini")));
        assert!(missing(&found, Some("unknown")));
        assert!(missing(&[("gemini".to_string(), None)].into(), None));
    }

    #[test]
    fn launch_details_come_from_the_catalog() {
        let specs = builtins();
        let spec = |id: &str| specs.iter().find(|spec| spec.id == id).unwrap();
        let prompted: Vec<&str> = specs.iter().filter(|spec| takes_prompt(spec)).map(|spec| spec.id.as_str()).collect();
        assert_eq!(prompted, ["claude", "claude-teams", "codex", DEVIN_CLOUD]);
        let trusted: Vec<&str> = specs
            .iter()
            .filter(|spec| spec.caps.folder_trust != loomfox_core::agents::FolderTrust::None)
            .map(|spec| spec.id.as_str())
            .collect();
        assert_eq!(trusted, ["claude", "claude-teams", "codex"]);
        assert_eq!(spec("claude-teams").variant_of, Some("claude"));
        assert_eq!(variant_of("claude-teams"), Some("claude"));
        assert!(specs.iter().filter(|spec| spec.id != "claude-teams").all(|spec| spec.variant_of.is_none()));
        // A custom agent: typed its prompt, no folder trust.
        let mut file = AgentsFile::default();
        file.upsert(loomfox_core::agents::AgentEntry {
            id: "local".into(),
            name: Some("Local LLM".into()),
            command: Some("llm".into()),
            args: vec![],
            enabled: true,
            model: None,
        });
        let custom = agents(&file).into_iter().find(|spec| spec.id == "local").unwrap();
        assert!(!takes_prompt(&custom) && custom.caps.folder_trust == loomfox_core::agents::FolderTrust::None);
    }

    #[test]
    fn reads_path_between_markers() {
        assert_eq!(parse_marked_path("(base) hello\n__LOOMFOX_PATH__/a:/b__LOOMFOX_PATH__").as_deref(), Some("/a:/b"));
        assert_eq!(parse_marked_path("no markers"), None);
    }

    #[test]
    fn agents_toml_switches_builtins_and_adds_custom_ones() {
        let mut file = AgentsFile::default();
        file.set_enabled("gemini", false);
        file.upsert(AgentEntry {
            id: "local".into(),
            name: Some("Local".into()),
            command: Some("llm".into()),
            args: vec!["chat".into()],
            enabled: true,
            model: None,
        });
        file.upsert(AgentEntry { id: "broken".into(), name: None, command: None, args: vec![], enabled: true, model: None });
        let agents = agents(&file);
        assert!(!agents.iter().find(|agent| agent.id == "gemini").unwrap().enabled);
        let local = agents.last().unwrap();
        assert_eq!((local.id.as_str(), local.command.as_str(), local.builtin), ("local", "llm", false));
        assert!(agents.iter().all(|agent| agent.id != "broken"));
        let teams = agents.iter().find(|agent| agent.id == "claude-teams").unwrap();
        assert_eq!(teams.hooks, Hooks::Claude);
        assert_eq!(teams.env, [("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS".to_string(), "1".to_string())]);
    }

    /// `found` as [`detect`] gives it, with `on` the commands on the PATH.
    fn found_with(agents: &[AgentSpec], on: &[&str]) -> HashMap<String, Option<PathBuf>> {
        agents.iter().map(|spec| (spec.command.clone(), on.contains(&spec.command.as_str()).then(|| PathBuf::from("/bin").join(&spec.command)))).collect()
    }

    #[test]
    fn the_default_agent_is_the_last_one_else_the_recommended_installed_one() {
        let mut file = AgentsFile::default();
        file.upsert(AgentEntry { id: "local".into(), name: Some("Local".into()), command: Some("llm".into()), args: vec![], enabled: true, model: None });
        let agents = agents(&file);
        let pick = |on: &[&str], last: Option<&str>| default_agent(&agents, &found_with(&agents, on), last).map(|spec| spec.id);

        // None installed: nothing, and the message names the one to start with.
        assert_eq!(pick(&[], None), None);
        assert_eq!(pick(&[], Some("claude")), None, "the last one isn't installed any more");
        assert_eq!(no_agent_message(&agents), "No agent is installed. Install one in Settings › Agents (Claude Code is the one to start with).");
        // One: that one, Claude Code or not, a custom agent too.
        assert_eq!(pick(&["grok"], None).as_deref(), Some("grok"));
        assert_eq!(pick(&["llm"], None).as_deref(), Some("local"));
        // Several: the last started, else the best recommended, else catalog order.
        assert_eq!(pick(&["grok", "gemini", "codex"], None).as_deref(), Some("codex"));
        assert_eq!(pick(&["grok", "gemini", "codex"], Some("grok")).as_deref(), Some("grok"));
        assert_eq!(pick(&["claude", "codex"], None).as_deref(), Some("claude"));
        assert_eq!(pick(&["grok", "llm"], None).as_deref(), Some("grok"));
        // Switched off: never picked.
        let mut off = agents.clone();
        off.iter_mut().find(|spec| spec.id == "codex").unwrap().enabled = false;
        assert_eq!(default_agent(&off, &found_with(&off, &["codex", "grok"]), Some("codex")).map(|spec| spec.id).as_deref(), Some("grok"));

        // Recommended: the best installed, else the best of all.
        assert_eq!(recommended(&agents, &found_with(&agents, &["gemini", "grok"])).map(|spec| spec.id.as_str()), Some("gemini"));
        assert_eq!(recommended(&agents, &found_with(&agents, &["grok"])).map(|spec| spec.id.as_str()), Some("claude"));
        assert_eq!(name_of("gemini"), "Gemini CLI");
        assert_eq!(name_of("local"), "local");
    }

    #[test]
    fn capabilities_come_from_the_catalog() {
        let specs = builtins();
        let caps_of = |id: &str| specs.iter().find(|spec| spec.id == id).unwrap().caps;
        assert_eq!(caps_of("claude-teams"), caps_of("claude"));
        assert_eq!(*caps_of("claude"), caps::CLAUDE);
        assert_eq!(*caps_of("codex"), caps::CODEX);
        assert_eq!(caps_of("grok").instructions, caps::Instructions::AppendFlag("--rules"));
        assert_eq!(caps_of("gemini").model_flag, Some("-m"));
        assert_eq!(caps_of("cursor-agent").model_flag, Some("--model"));
        // Unchecked CLIs and custom agents: nothing assumed.
        assert_eq!(*caps_of("aider"), Caps::default());
        assert_eq!(Caps::default(), caps::NONE);
        assert_eq!(with_stubs("/usr/bin", Some("/stubs")), format!("/stubs{}/usr/bin", loomfox_core::platform::PATH_SEPARATOR));
        assert_eq!(with_stubs("/usr/bin", Some("")), "/usr/bin");
    }
}
