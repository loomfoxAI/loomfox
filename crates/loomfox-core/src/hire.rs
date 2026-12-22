//! Drafting a hire from a few words: the Hire page's "Generate worker" and "Write for me".
//!
//! One agent call, with no tools, writes a draft (a JSON object) or a worker's instructions
//! (plain text). The draft only fills the form: nothing is written until the user presses Hire.
//!
//! The call runs the company's CEO worker's agent and model with its instructions when it has
//! one, else the default agent. Its arguments follow Orca's background text generation
//! (`claude -p` with no tools, hooks or MCP servers; `codex exec --ephemeral -s read-only`), the
//! prompt goes on stdin, and it runs in an empty folder so no project's files are read.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Deserialize;

/// What the company offers a new worker, so a draft only names things that exist.
#[derive(Clone, Debug, Default)]
pub struct Offer {
    pub company: String,
    /// Names already taken.
    pub taken: Vec<String>,
    /// Installed agents: `(id, name)`.
    pub agents: Vec<(String, String)>,
    /// Skills in the library.
    pub skills: Vec<String>,
    /// Connectors: `(id, name)`, the company's and the list's.
    pub connectors: Vec<(String, String)>,
}

/// A drafted worker.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub name: String,
    pub role: String,
    pub instructions: String,
    /// Its `SOUL.md`: who it is, as Markdown starting `# {name}`. May be empty.
    pub soul: String,
    /// An id of [`Offer::agents`], or empty.
    pub agent: String,
    pub skills: Vec<String>,
    pub connectors: Vec<String>,
    pub monthly_usd: Option<u32>,
    pub memory: String,
}

#[derive(Deserialize)]
struct RawDraft {
    #[serde(default)]
    name: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    soul: String,
    #[serde(default)]
    agent: String,
    #[serde(default)]
    skills: Vec<String>,
    #[serde(default)]
    connectors: Vec<String>,
    #[serde(default)]
    monthly_usd: Option<f64>,
    #[serde(default)]
    memory: String,
}

/// The longest brief sent; the rest is cut.
const MAX_BRIEF: usize = 4_000;

fn brief_text(brief: &str) -> String {
    brief.trim().chars().take(MAX_BRIEF).collect()
}

/// The prompt for "Generate bot".
pub fn draft_prompt(brief: &str, offer: &Offer) -> String {
    let list = |items: Vec<String>| if items.is_empty() { "(none)".to_string() } else { items.join(", ") };
    let pairs = |items: &[(String, String)]| list(items.iter().map(|(id, name)| format!("{id} ({name})")).collect());
    format!(
        "You are drafting a new bot (an AI team member with a role) for the company {company}.\n\
         The user described who they need:\n\n<brief>\n{brief}\n</brief>\n\n\
         Reply with one JSON object and nothing else, with these keys:\n\
         - \"name\": a short first name, not one of: {taken}\n\
         - \"role\": the job in two to four words, lower case\n\
         - \"instructions\": how this bot should work, as Markdown: what it owns, what to check, what to avoid (under 200 words)\n\
         - \"soul\": {soul}\n\
         - \"agent\": one of: {agents}\n\
         - \"skills\": a list chosen only from: {skills}\n\
         - \"connectors\": a list of ids chosen only from: {connectors}\n\
         - \"monthly_usd\": a monthly budget in whole dollars\n\
         - \"memory\": one thing it should always remember, or \"\"\n",
        company = offer.company,
        brief = brief_text(brief),
        taken = list(offer.taken.clone()),
        agents = pairs(&offer.agents),
        skills = list(offer.skills.clone()),
        connectors = pairs(&offer.connectors),
        soul = SOUL_ASK,
    )
}

/// What a soul covers, as asked of the agent.
const SOUL_ASK: &str = "who this bot is, as Markdown beginning \"# \" and its name: its temperament, its voice, \
                        what it cares about, and how it reports to the user (under 120 words, no instructions)";

/// The prompt for Generate in an existing worker's empty Soul section: from its name, role and
/// instructions.
pub fn soul_prompt(name: &str, role: &str, instructions: &str) -> String {
    let instructions: String = instructions.trim().chars().take(MAX_BRIEF).collect();
    let instructions = if instructions.is_empty() {
        String::new()
    } else {
        format!("\nHow it works (its instructions):\n<instructions>\n{instructions}\n</instructions>\n")
    };
    format!(
        "Write the soul of {name}, a {role} (an AI bot working for a small company): {SOUL_ASK}. \
         Begin with \"# {name}\".\n{instructions}\nReply with the Markdown only."
    )
}

/// An agent's reply to [`soul_prompt`]: trimmed, a code fence taken off, beginning `# {name}`.
pub fn parse_soul(reply: &str, name: &str) -> Result<String, String> {
    let mut text = reply.trim();
    if let Some(rest) = text.strip_prefix("```") {
        text = rest.split_once('\n').map_or("", |(_, body)| body);
        text = text.trim_end().strip_suffix("```").unwrap_or(text).trim();
    }
    if text.is_empty() {
        return Err("The agent's reply was empty. Try Generate again, or write it yourself.".into());
    }
    Ok(match text.find("# ") {
        Some(0) => text.to_string(),
        _ => format!("# {name}\n\n{text}"),
    })
}

/// The prompt for "Write for me" next to Instructions.
pub fn instructions_prompt(name: &str, role: &str, brief: &str) -> String {
    let brief = brief_text(brief);
    let brief = if brief.is_empty() { String::new() } else { format!("\nThe user's brief:\n<brief>\n{brief}\n</brief>\n") };
    format!(
        "Write the working instructions for {name}, a {role} (an AI bot working for a small company).\n{brief}\n\
         Markdown, under 200 words: what it owns, what to check before handing work back, and what to avoid. \
         Reply with the instructions only."
    )
}

/// Reads an agent's reply as a draft: the first JSON object in it. Names outside `offer` are
/// dropped, so a draft can't name an agent, skill or connector the company doesn't have.
pub fn parse_draft(reply: &str, offer: &Offer) -> Result<Draft, String> {
    const UNREADABLE: &str = "The agent's reply wasn't a bot. Try Generate again, or fill the form yourself.";
    let start = reply.find('{').ok_or(UNREADABLE)?;
    let end = reply.rfind('}').filter(|end| *end > start).ok_or(UNREADABLE)?;
    let raw: RawDraft = serde_json::from_str(&reply[start..=end]).map_err(|_| UNREADABLE.to_string())?;
    let name = raw.name.trim().to_string();
    if name.is_empty() {
        return Err(UNREADABLE.into());
    }
    let agent = offer.agents.iter().find(|(id, _)| *id == raw.agent.trim()).map(|(id, _)| id.clone()).unwrap_or_default();
    let keep = |wanted: Vec<String>, known: &dyn Fn(&str) -> bool| {
        let mut kept: Vec<String> = Vec::new();
        for item in wanted.into_iter().map(|item| item.trim().to_string()) {
            if known(&item) && !kept.contains(&item) {
                kept.push(item);
            }
        }
        kept
    };
    Ok(Draft {
        name: name.chars().take(40).collect(),
        role: raw.role.trim().chars().take(60).collect(),
        instructions: raw.instructions.trim().to_string(),
        soul: match raw.soul.trim() {
            "" => String::new(),
            soul if soul.starts_with("# ") => soul.to_string(),
            soul => format!("# {}\n\n{soul}", name.chars().take(40).collect::<String>()),
        },
        agent,
        skills: keep(raw.skills, &|skill| offer.skills.iter().any(|known| known == skill)),
        connectors: keep(raw.connectors, &|id| offer.connectors.iter().any(|(known, _)| known == id)),
        monthly_usd: raw.monthly_usd.filter(|usd| usd.is_finite() && *usd > 0.0).map(|usd| usd.round().min(100_000.0) as u32),
        memory: raw.memory.trim().to_string(),
    })
}

/// Why Generate can't run with an agent: it has no one-shot mode.
pub const CANT_GENERATE: &str =
    "Generating needs an agent that answers one-shot calls. Install one in Settings › Agents, or fill the form yourself.";

/// Why `worker` can't write a draft: it runs `agent`, which has no one-shot mode. Names `able`,
/// the agents to switch it to.
pub fn cant_write_as(worker: &str, agent: &str, able: &[String]) -> String {
    let switch = match able {
        [] => "Switch it to an agent that does in its bot page.".to_string(),
        [one] => format!("Switch {worker} to {one} in its bot page."),
        [rest @ .., last] => format!("Switch {worker} to {} or {last} in its bot page.", rest.join(", ")),
    };
    format!("{worker} runs {agent}, which can't answer one-shot calls, so it can't write this. {switch}")
}

/// Pure syntactic check for [`check_model`]: no leading `-`, only ASCII alphanumerics and `._:/-`.
pub(crate) fn is_valid_model(model: &str) -> bool {
    !model.starts_with('-') && model.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '/' | '-'))
}

/// Why a model id is refused: one starting with `-` would read as a flag, and anything beyond
/// letters, digits and `._:/-` isn't a model id. Empty is the agent's own default. Every agent's
/// model goes through this before it reaches a command line.
pub fn check_model(model: &str) -> Result<(), String> {
    if !is_valid_model(model) {
        return Err(format!("\"{model}\" isn't a model name this app will pass on. Pick another in the model menu."));
    }
    Ok(())
}

/// The name an allowlist names so no MCP server matches it (Gemini CLI loads only the servers its
/// `--allowed-mcp-server-names` names; an empty list would mean all).
const NO_MCP_SERVER: &str = "loomfox-no-mcp-servers";

/// Gemini CLI's built-in tools a one-shot call never gets (its `*_TOOL_NAME`s, 0.72.0): the web,
/// the shell, writes, memory, subagents, skills and the browser.
const GEMINI_NEVER: &[&str] = &[
    "web_fetch",
    "google_web_search",
    "run_shell_command",
    "write_file",
    "replace",
    "save_memory",
    "write_todos",
    "invoke_agent",
    "activate_skill",
    "take_snapshot",
];

/// An agent's one-shot arguments (the prompt goes on stdin: [`one_shot_call`]). An agent that
/// can't be held to a one-shot call's limits ([`crate::agents::OneShot::answers`]) can't be asked.
pub fn one_shot_args(caps: &crate::agents::Caps, model: &str) -> Result<Vec<String>, String> {
    one_shot_args_reading(caps, model, None)
}

/// [`one_shot_args`] that may also open the files under `reading` (a DM's private copy folder),
/// and nothing else:
/// - Claude Code gets its Read tool alone, allowed for that folder only, the rest refused
///   (`dontAsk`); no MCP servers but none, no hooks.
/// - Codex runs in its read-only sandbox, without the user's config (hooks, MCP servers);
///   pictures are handed over with `--image`.
/// - Gemini CLI runs in plan mode (read-only), its workspace the empty run folder plus `reading`,
///   no MCP servers, no extensions; its settings ([`one_shot_call`]) add no hooks, no skills and
///   no web, shell or write tools.
///
/// Pass [`crate::platform::safe_read_grant`]'s answer; a path with glob characters is refused.
/// Each value is joined to its flag (`--model=…`), and the model is checked ([`check_model`]).
pub fn one_shot_args_reading(caps: &crate::agents::Caps, model: &str, reading: Option<&std::path::Path>) -> Result<Vec<String>, String> {
    use crate::agents::OneShot;
    // Defence in depth: callers hand over [`crate::platform::safe_read_grant`]'s answer.
    if let Some(dir) = reading.filter(|dir| crate::platform::has_glob_chars(dir)) {
        return Err(format!("{} can't be shared: its path has characters a permission rule would read as a pattern.", dir.display()));
    }
    check_model(model)?;
    const NOT_PLAIN: &str = "The files' folder can't be shared: its path isn't a plain absolute path.";
    let reading = reading.map(|dir| crate::platform::plain_absolute(dir).ok_or(NOT_PLAIN)).transpose()?;
    let mut args: Vec<String> = Vec::new();
    match caps.one_shot {
        OneShot::Claude => {
            // Not saved as a Claude Code session: one-shot calls stay out of the user's history.
            args.extend(["-p", "--no-session-persistence", "--output-format=text"].map(String::from));
            match reading {
                // A rule's leading `//` is the filesystem's root (on Windows `//c/…` for `C:\…`);
                // the folder is added, as the path it is, so it is in reach.
                Some(dir) => {
                    let rule = crate::platform::claude_rule_root(Path::new(dir)).ok_or(NOT_PLAIN)?;
                    args.push("--tools=Read".into());
                    args.push(format!("--allowedTools=Read({rule}/**)"));
                    args.push(format!("--add-dir={dir}"));
                },
                None => args.push("--tools=".into()),
            }
            args.extend(["--permission-mode=dontAsk", "--strict-mcp-config", r#"--settings={"disableAllHooks":true}"#].map(String::from));
            if !model.is_empty() {
                args.push(format!("--model={model}"));
            }
        },
        OneShot::Codex => {
            // The user's ~/.codex/config.toml (hooks, MCP servers, default model) stays out; the
            // login still comes from CODEX_HOME. The model is the worker's or Codex's own default.
            args.extend(["exec", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config", "--sandbox=read-only"].map(String::from));
            if !model.is_empty() {
                args.push(format!("--model={model}"));
            }
            // Its sandbox reads the files' text; pictures it sees only when handed over as images.
            // It splits the value at commas: a picture whose path has one is read as text only.
            for image in reading.map(|dir| images_in(Path::new(dir))).unwrap_or_default().into_iter().filter(|image| !image.to_string_lossy().contains(',')) {
                args.push(format!("--image={}", image.display()));
            }
        },
        OneShot::Gemini => {
            // Plan mode is its read-only mode, kept only in a trusted folder, so the empty run
            // folder [`one_shot_call`] makes is trusted for this call (`--skip-trust`); nothing
            // is in it to trust. A fixed line asks for the answer: the prompt itself is on stdin.
            args.extend([
                "--approval-mode=plan",
                "--skip-trust",
                "--output-format=text",
                "--extensions=none",
                "--prompt=Answer as the instructions above ask.",
            ].map(String::from));
            if !model.is_empty() {
                args.push(format!("--model={model}"));
            }
            args.push(format!("--allowed-mcp-server-names={NO_MCP_SERVER}"));
            if let Some(dir) = reading {
                // It splits the value at commas.
                if dir.contains(',') {
                    return Err("The files' folder can't be shared: its path has a comma.".into());
                }
                args.push(format!("--include-directories={dir}"));
            }
        },
        OneShot::Unconfined | OneShot::None => return Err(CANT_GENERATE.into()),
    }
    Ok(args)
}

/// The flags that set `effort` for a one-shot call: none for an empty level, or one the agent's
/// catalog entry doesn't list.
pub fn effort_args(caps: &crate::agents::Caps, effort: &str) -> Vec<String> {
    use crate::agents::Effort;
    if !caps.efforts.contains(&effort) {
        return Vec::new();
    }
    match caps.effort {
        Effort::Flag(flag) => vec![flag.to_string(), effort.to_string()],
        Effort::None => Vec::new(),
    }
}

/// A one-shot call ready to run: its arguments, the prompt for its stdin, its environment, and
/// its private folder (mode 0700: the instructions and settings files, mode 0600, and the empty
/// folder it runs in), removed when this is dropped. No prompt or instructions are on its
/// command line, where any local user could read them.
#[derive(Debug)]
pub struct OneShotCall {
    pub args: Vec<String>,
    pub stdin: String,
    pub env: Vec<(String, String)>,
    dir: tempfile::TempDir,
}

impl OneShotCall {
    /// The folder it runs in: empty, inside its private folder.
    pub fn cwd(&self) -> PathBuf {
        self.dir.path().join("run")
    }
}

/// The whole call to `caps`'s agent: [`one_shot_args_reading`], the effort, the CEO's `system`
/// instructions and `prompt`. Its private folder goes under `scratch`.
/// - Claude Code reads the instructions from a 0600 file (`--append-system-prompt-file`).
/// - Codex and Gemini CLI, with no such flag, get them at the head of the prompt.
/// - Gemini CLI reads its settings from a 0600 file (`GEMINI_CLI_SYSTEM_SETTINGS_PATH`, its
///   system settings, which override the user's): hooks and skills off, the tools in
///   [`GEMINI_NEVER`] excluded.
pub fn one_shot_call(
    caps: &crate::agents::Caps,
    model: &str,
    effort: &str,
    system: &str,
    prompt: &str,
    reading: Option<&Path>,
    scratch: &Path,
) -> Result<OneShotCall, String> {
    one_shot_call_on(caps, None, model, effort, system, prompt, reading, scratch)
}

/// [`one_shot_call`] on `ollama` when the writer is a bot that runs there
/// ([`crate::ollama::run_for`]): its tag in place of `model`, with Codex's provider flags
/// ([`crate::ollama::provider_args`]), or for Claude Code the environment that points it there
/// ([`crate::ollama::env`]), also in its `--settings`.
#[allow(clippy::too_many_arguments)]
pub fn one_shot_call_on(
    caps: &crate::agents::Caps,
    ollama: Option<&crate::ollama::Run>,
    model: &str,
    effort: &str,
    system: &str,
    prompt: &str,
    reading: Option<&Path>,
    scratch: &Path,
) -> Result<OneShotCall, String> {
    use crate::agents::OneShot;
    let ollama = ollama.filter(|_| caps.ollama != crate::agents::Ollama::None);
    let model = ollama.map_or(model, |run| run.model.as_str());
    let mut args = one_shot_args_reading(caps, model, reading)?;
    let mut env = Vec::new();
    if let Some(run) = ollama {
        args.extend(crate::ollama::provider_args(caps, run));
        if let Some(extra) = crate::ollama::settings_env(caps, run) {
            for arg in args.iter_mut().filter(|arg| arg.starts_with("--settings=")) {
                let mut settings: serde_json::Value = serde_json::from_str(&arg["--settings=".len()..]).unwrap_or_else(|_| serde_json::json!({}));
                if let Some(map) = settings.as_object_mut() {
                    map.insert("env".into(), extra.clone());
                }
                *arg = format!("--settings={settings}");
            }
        }
        env.extend(crate::ollama::env(caps, run));
    }
    args.extend(effort_args(caps, effort));
    std::fs::create_dir_all(scratch).map_err(|error| format!("{}: {error}", scratch.display()))?;
    let dir = tempfile::Builder::new().prefix("call-").tempdir_in(scratch).map_err(|error| error.to_string())?;
    private_dir(dir.path())?;
    std::fs::create_dir(dir.path().join("run")).map_err(|error| error.to_string())?;
    let system = system.trim();
    match caps.one_shot {
        OneShot::Claude if !system.is_empty() => {
            let file = private_file(dir.path(), "instructions.md", system)?;
            args.push(format!("--append-system-prompt-file={}", file.display()));
        },
        OneShot::Gemini => {
            let settings = serde_json::json!({
                "hooksConfig": { "enabled": false },
                "skills": { "enabled": false },
                "tools": { "exclude": GEMINI_NEVER },
            });
            let file = private_file(dir.path(), "settings.json", &settings.to_string())?;
            env.push(("GEMINI_CLI_SYSTEM_SETTINGS_PATH".to_string(), file.display().to_string()));
        },
        _ => {},
    }
    Ok(OneShotCall { args, stdin: full_prompt(caps, system, prompt), env, dir })
}

/// Runs `call` with `program` (on `path`), in its empty run folder, and returns its answer.
pub fn run_call(program: &Path, call: &OneShotCall, path: &str, timeout: Duration) -> Result<String, String> {
    run_in(program, &call.args, &call.stdin, path, &call.cwd(), &call.env, timeout)
}

#[cfg(test)]
struct Invocation<'a> {
    args: &'a [String],
    stdin: &'a str,
    cwd: &'a Path,
    env: &'a [(String, String)],
}

#[cfg(test)]
fn run_call_with(
    program: &Path,
    call: &OneShotCall,
    runner: impl FnOnce(Invocation<'_>) -> Result<(bool, String, String), String>,
) -> Result<String, String> {
    let agent = program.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
    let (success, text, errors) = runner(Invocation {
        args: &call.args,
        stdin: &call.stdin,
        cwd: &call.cwd(),
        env: &call.env,
    })?;
    interpret_output(&agent, success, text, errors)
}

/// Makes `dir` the owner's alone (0700). Windows folders are the user's already (no mode bits).
#[cfg_attr(not(unix), allow(unused_variables))]
fn private_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|error| format!("{}: {error}", dir.display()))?;
    }
    Ok(())
}

/// Writes `text` to a new file `name` in `dir`, readable by its owner alone (0600).
fn private_file(dir: &Path, name: &str, text: &str) -> Result<PathBuf, String> {
    let path = dir.join(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    file.write_all(text.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path)
}

/// Pictures by extension, as an agent takes them.
fn is_picture(path: &Path) -> bool {
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp")
}

/// The pictures in a DM's private copy folder, in name order (one level of the folder each
/// turn's files are copied into).
fn images_in(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = walk(dir, 2).into_iter().filter(|path| is_picture(path)).collect();
    found.sort();
    found
}

fn walk(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && depth > 1 => found.extend(walk(&path, depth - 1)),
            Ok(kind) if kind.is_file() => found.push(path),
            _ => {},
        }
    }
    found
}

/// Why an agent's one-shot call can't open `file` sent with a message (None: it can). Claude
/// Code and Gemini CLI read pictures with their own read tools, Codex is handed them; an agent
/// that makes no one-shot calls opens nothing.
pub fn cant_read(caps: &crate::agents::Caps, _file: &Path) -> Option<&'static str> {
    (!caps.one_shot.answers()).then_some("can't answer here")
}

/// The prompt as sent: an agent whose one-shot mode has no flag for extra instructions (Codex,
/// Gemini CLI) gets the CEO's first.
fn full_prompt(caps: &crate::agents::Caps, system: &str, prompt: &str) -> String {
    match (caps.one_shot, system.trim()) {
        (crate::agents::OneShot::Claude, _) | (_, "") => prompt.to_string(),
        (_, system) => format!("<instructions>\n{system}\n</instructions>\n\n{prompt}"),
    }
}

/// Runs `program` with `args`, `prompt` on stdin, `path` as its PATH, in a fresh empty folder
/// under `scratch`. Returns what it printed, or a plain error; past `timeout` it is ended with
/// everything it started.
pub fn run(program: &Path, args: &[String], prompt: &str, path: &str, scratch: &Path, timeout: Duration) -> Result<String, String> {
    run_with(program, args, prompt, path, &[], scratch, timeout)
}

/// [`run`] with `env` given to the agent besides (a bot on Ollama's, [`crate::ollama::env`]).
pub fn run_with(program: &Path, args: &[String], prompt: &str, path: &str, env: &[(String, String)], scratch: &Path, timeout: Duration) -> Result<String, String> {
    std::fs::create_dir_all(scratch).map_err(|error| format!("{}: {error}", scratch.display()))?;
    let cwd = tempfile::Builder::new().prefix("hire-").tempdir_in(scratch).map_err(|error| error.to_string())?;
    run_in(program, args, prompt, path, cwd.path(), env, timeout)
}

trait ChildProcess {
    fn try_wait(&mut self) -> std::io::Result<Option<bool>>;
    fn kill_and_wait(&mut self);
}

struct RealChild(std::process::Child);

impl ChildProcess for RealChild {
    fn try_wait(&mut self) -> std::io::Result<Option<bool>> {
        self.0.try_wait().map(|status| status.map(|s| s.success()))
    }

    fn kill_and_wait(&mut self) {
        crate::platform::kill_group(self.0.id());
        let _ = self.0.wait();
    }
}

trait Clock {
    fn elapsed(&self) -> Duration;
    fn pause(&mut self, duration: Duration);
}

struct RealClock(Instant);

impl Clock for RealClock {
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }

    fn pause(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

fn wait_for_child(child: &mut impl ChildProcess, clock: &mut impl Clock, agent: &str, timeout: Duration) -> Result<bool, String> {
    loop {
        match child.try_wait() {
            Ok(Some(success)) => return Ok(success),
            Ok(None) if clock.elapsed() > timeout => {
                child.kill_and_wait();
                return Err(format!("{agent} took longer than {}s. Try again.", timeout.as_secs()));
            },
            Ok(None) => clock.pause(Duration::from_millis(50)),
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn interpret_output(agent: &str, success: bool, text: String, errors: String) -> Result<String, String> {
    if !success {
        if signed_out(&errors) || signed_out(&text) {
            return Err(signed_out_line(agent));
        }
        let why = errors.lines().chain(text.lines()).map(str::trim).find(|line| !line.is_empty()).unwrap_or("no reason given");
        return Err(format!("{agent} stopped without an answer ({why}). Check it's signed in, then try again."));
    }
    Ok(text)
}

/// [`run`], in `cwd` itself.
fn run_in(program: &Path, args: &[String], prompt: &str, path: &str, cwd: &Path, env: &[(String, String)], timeout: Duration) -> Result<String, String> {
    let agent = program.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
    let mut command = crate::platform::command(program);
    command
        .args(args)
        .current_dir(cwd)
        .env("PATH", path)
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Its own process group, so a timeout ends what it started too.
    let mut child = crate::platform::own_group(&mut command)
        .spawn()
        .map_err(|error| format!("Couldn't start {agent}: {error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(out) = stdout.as_mut() {
            let _ = out.read_to_string(&mut text);
        }
        text
    });
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(err) = stderr.as_mut() {
            let _ = err.take(4_096).read_to_string(&mut text);
        }
        text
    });
    let success = wait_for_child(&mut RealChild(child), &mut RealClock(Instant::now()), &agent, timeout)?;
    let text = reader.join().unwrap_or_default();
    let errors = errors.join().unwrap_or_default();
    interpret_output(&agent, success, text, errors)
}

/// What an agent prints when it has no login to use: Claude Code's "Not logged in · Please run
/// /login" and "Invalid API key", Codex's 401 and "codex login", and the like.
fn signed_out(output: &str) -> bool {
    const SIGNS: [&str; 10] = [
        "not logged in",
        "not signed in",
        "please run /login",
        "codex login",
        "invalid api key",
        "401 unauthorized",
        "status 401",
        "authentication_error",
        "login required",
        "oauth token has expired",
    ];
    let output = output.to_lowercase();
    SIGNS.iter().any(|sign| output.contains(sign))
}

/// What [`run`] says when `program`'s agent isn't signed in: its name and how to sign in, by
/// hand in Terminal (Loomfox never types into an agent or signs in for you).
pub fn signed_out_line(program: &str) -> String {
    let (name, how) = match program {
        "codex" => ("Codex", "Run `codex login` in Terminal".to_string()),
        "claude" => ("Claude Code", "Run `claude` in Terminal and sign in with /login".to_string()),
        other => (other, format!("Run `{other}` in Terminal and sign in")),
    };
    format!("{name}{SIGNED_OUT} {how}, then Try again.")
}

const SIGNED_OUT: &str = " isn't signed in.";

/// The error is [`signed_out_line`]'s: it is shown as it is, with Try again.
pub fn is_signed_out(error: &str) -> bool {
    error.contains(SIGNED_OUT)
}

/// Where scratch folders go: under the state folder's `hire/`.
pub fn scratch_dir(state: &Path) -> PathBuf {
    state.join("hire")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An agent with no login (outputs match what Claude Code and Codex print) is named with the
    /// way to sign in; another failure keeps its own reason.
    #[test]
    fn a_signed_out_agent_says_how_to_sign_in() {
        let error = interpret_output("codex", false, String::new(), "ERROR: unexpected status 401 Unauthorized: Please run `codex login`\n".into()).unwrap_err();
        assert_eq!(error, "Codex isn't signed in. Run `codex login` in Terminal, then Try again.");
        assert!(is_signed_out(&error));
        let error = interpret_output("claude", false, "Not logged in · Please run /login\n".into(), String::new()).unwrap_err();
        assert_eq!(error, "Claude Code isn't signed in. Run `claude` in Terminal and sign in with /login, then Try again.");
        let error = interpret_output("codex", false, String::new(), "model not found\n".into()).unwrap_err();
        assert!(error.contains("model not found") && !is_signed_out(&error), "{error}");
    }

    /// Gemini CLI answers held to the same limits as Claude Code and Codex: plan mode (its
    /// read-only mode), no MCP servers, no extensions, hooks, skills or web tools (its settings
    /// file), reading only the files' copy. Cursor Agent, Grok and Devin CLI can't be held to
    /// them, so they make no one-shot calls.
    #[test]
    fn gemini_is_confined_like_the_others_and_the_rest_are_refused() {
        use crate::agents::{CURSOR, DEVIN, GEMINI, GROK};
        let dir = tempfile::tempdir().unwrap();
        let files = crate::platform::real_path(dir.path()).unwrap();
        let gemini = one_shot_args_reading(&GEMINI, "gemini-2.5-pro", Some(&files)).unwrap();
        for flag in ["--approval-mode=plan", "--extensions=none", "--allowed-mcp-server-names=loomfox-no-mcp-servers", "--model=gemini-2.5-pro"] {
            assert!(gemini.iter().any(|arg| arg == flag), "{flag} in {gemini:?}");
        }
        assert!(gemini.contains(&format!("--include-directories={}", files.display())));
        assert!(!gemini.iter().any(|arg| arg.contains("yolo") || arg == "-y" || arg == "--sandbox=false"));

        let scratch = dir.path().join("scratch");
        let call = one_shot_call(&GEMINI, "", "", "Be Mira.", "hi", None, &scratch).unwrap();
        let (key, settings) = &call.env[0];
        assert_eq!(key, "GEMINI_CLI_SYSTEM_SETTINGS_PATH");
        let settings: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(settings).unwrap()).unwrap();
        assert_eq!(settings["hooksConfig"]["enabled"], false);
        assert_eq!(settings["skills"]["enabled"], false);
        let excluded: Vec<&str> = settings["tools"]["exclude"].as_array().unwrap().iter().filter_map(|tool| tool.as_str()).collect();
        for tool in ["web_fetch", "google_web_search", "run_shell_command", "write_file", "replace"] {
            assert!(excluded.contains(&tool), "{tool}");
        }
        assert!(call.stdin.starts_with("<instructions>\nBe Mira.") && call.stdin.ends_with("hi"));
        assert!(std::fs::read_dir(call.cwd()).unwrap().next().is_none(), "it runs in an empty folder");

        for caps in [&CURSOR, &GROK, &DEVIN] {
            assert_eq!(one_shot_args(caps, "").unwrap_err(), CANT_GENERATE);
        }
    }

    /// No prompt or instructions on any command line (other local users can read it in `ps`):
    /// the prompt goes on stdin, Claude Code's instructions in a file only its owner can read.
    #[test]
    fn no_prompt_or_instructions_reach_the_command_line() {
        use crate::agents::{CLAUDE, CODEX, GEMINI};
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path().join("scratch");
        for caps in [&CLAUDE, &CODEX, &GEMINI] {
            let call = one_shot_call(caps, "", "", "SECRET SOUL", "SECRET PROMPT", None, &scratch).unwrap();
            assert!(!call.args.iter().any(|arg| arg.contains("SECRET")), "{:?}", call.args);
            assert!(call.stdin.contains("SECRET PROMPT"));
        }
        let call = one_shot_call(&CLAUDE, "", "", "SECRET SOUL", "SECRET PROMPT", None, &scratch).unwrap();
        let file = call.args.iter().find_map(|arg| arg.strip_prefix("--append-system-prompt-file=")).unwrap();
        assert_eq!(std::fs::read_to_string(file).unwrap(), "SECRET SOUL");
        assert!(!call.stdin.contains("SECRET SOUL"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(Path::new(file).parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        }
        // The private folder goes with the call.
        let folder = Path::new(file).parent().unwrap().to_path_buf();
        drop(call);
        assert!(!folder.exists());
    }

    /// A model id that would read as a flag, or isn't a model id, is refused for every agent.
    #[test]
    fn a_model_that_could_be_a_flag_is_refused() {
        use crate::agents::{CLAUDE, CODEX, GEMINI};
        for caps in [&CLAUDE, &CODEX, &GEMINI] {
            for bad in ["-x", "--foo", "--model=evil", "a b", "x;rm", "a\nb", "é"] {
                assert!(one_shot_args(caps, bad).is_err(), "{bad}");
            }
            for good in ["", "sonnet", "gpt-5-codex", "gemini-2.5-pro", "openai/gpt-4.1:free", "o4-mini"] {
                let args = one_shot_args(caps, good).unwrap();
                assert!(good.is_empty() || args.contains(&format!("--model={good}")), "{good}: {args:?}");
            }
        }
        assert!(check_model("-m").is_err() && check_model("claude-opus-4-1").is_ok());
        // Ollama's tags: a name, a size after `:`, a Hugging Face path and quantisation.
        for tag in ["qwen3:8b", "hf.co/a/b:Q4_K_M", "gpt-oss:20b", "qwen3-coder", "gpt-oss:120b-cloud"] {
            assert!(check_model(tag).is_ok(), "{tag}");
        }
        for bad in ["-x", "a b", "a=b", "qwen3:8b --yolo", "a\tb"] {
            assert!(check_model(bad).is_err(), "{bad}");
        }
    }

    /// A bot on Ollama asks it, not the cloud: Claude Code with Ollama's environment (in its
    /// `--settings` too) and the tag; Codex with Loomfox's provider for the host. Without a
    /// run, the call is as before.
    #[test]
    fn a_one_shot_call_on_ollama_goes_to_ollama() {
        use crate::agents::{CLAUDE, CODEX, GEMINI};
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path().join("scratch");
        let run = crate::ollama::Run { host: crate::ollama::DEFAULT_HOST.into(), model: "qwen3:8b".into() };
        let claude = one_shot_call_on(&CLAUDE, Some(&run), "opus", "", "Be Mira.", "hi", None, &scratch).unwrap();
        assert!(claude.args.contains(&"--model=qwen3:8b".to_string()) && !claude.args.iter().any(|arg| arg == "--model=opus"), "{:?}", claude.args);
        let env: std::collections::HashMap<&str, &str> = claude.env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(env["ANTHROPIC_BASE_URL"], crate::ollama::DEFAULT_HOST);
        assert_eq!(env["ANTHROPIC_AUTH_TOKEN"], "ollama");
        assert_eq!(env["ANTHROPIC_API_KEY"], "");
        assert_eq!(env["ANTHROPIC_DEFAULT_HAIKU_MODEL"], "qwen3:8b");
        let settings = claude.args.iter().find_map(|arg| arg.strip_prefix("--settings=")).unwrap();
        let settings: serde_json::Value = serde_json::from_str(settings).unwrap();
        assert_eq!(settings["disableAllHooks"], true);
        assert_eq!(settings["env"]["ANTHROPIC_BASE_URL"], crate::ollama::DEFAULT_HOST);
        assert_eq!(claude.args.iter().filter(|arg| arg.starts_with("--settings")).count(), 1);
        let codex = one_shot_call_on(&CODEX, Some(&run), "gpt-5", "", "", "hi", None, &scratch).unwrap();
        let provider = format!(r#"model_providers.loomfox_ollama={{name="Ollama",base_url="{}/v1",wire_api="responses"}}"#, crate::ollama::DEFAULT_HOST);
        for flag in ["exec", "--ignore-user-config", provider.as_str(), r#"model_provider="loomfox_ollama""#, "--model=qwen3:8b"] {
            assert!(codex.args.iter().any(|arg| arg == flag), "{flag}: {:?}", codex.args);
        }
        assert!(!codex.args.iter().any(|arg| arg.contains("oss")), "never --oss's own provider: {:?}", codex.args);
        assert!(codex.env.is_empty());
        // Not set: the cloud call is unchanged; an agent with no Ollama option ignores a run.
        let cloud = one_shot_call_on(&CLAUDE, None, "opus", "", "", "hi", None, &scratch).unwrap();
        assert_eq!(cloud.args, one_shot_call(&CLAUDE, "opus", "", "", "hi", None, &scratch).unwrap().args);
        assert!(cloud.env.is_empty() && cloud.args.contains(&"--model=opus".to_string()));
        let gemini = one_shot_call_on(&GEMINI, Some(&run), "", "", "", "hi", None, &scratch).unwrap();
        assert!(!gemini.args.iter().any(|arg| arg.contains("qwen3") || arg.contains("oss")) && gemini.env.iter().all(|(key, _)| !key.starts_with("ANTHROPIC")));
    }

    /// Codex is handed the pictures as images; a text file it reads in its sandbox.
    #[test]
    fn codex_is_handed_the_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::platform::real_path(dir.path()).unwrap();
        std::fs::write(files.join("shot.png"), b"png").unwrap();
        std::fs::write(files.join("notes.txt"), b"hi").unwrap();
        let codex = one_shot_args_reading(&crate::agents::CODEX, "", Some(&files)).unwrap();
        assert!(codex.contains(&format!("--image={}", files.join("shot.png").display())), "{codex:?}");
        assert!(!codex.iter().any(|arg| arg.contains("notes.txt")));
    }

    /// Which attached files an agent can't open, in words for its chip.
    #[test]
    fn each_agent_says_which_files_it_cant_open() {
        use crate::agents::{CLAUDE, CODEX, GEMINI, GROK};
        let (picture, text) = (Path::new("/f/shot.PNG"), Path::new("/f/notes.txt"));
        for caps in [&CLAUDE, &CODEX, &GEMINI] {
            assert_eq!((cant_read(caps, picture), cant_read(caps, text)), (None, None));
        }
        assert_eq!(cant_read(&GROK, text), Some("can't answer here"));
    }

    /// One-shot calls hand each agent the prompt on stdin, its settings in its environment, and
    /// run it in an empty folder.
    #[test]
    fn stub_agents_get_the_prompt_on_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path().join("scratch");
        for (caps, name) in [(&crate::agents::CLAUDE, "claude"), (&crate::agents::CODEX, "codex"), (&crate::agents::GEMINI, "gemini")] {
            let call = one_shot_call(caps, "", "", "Be Mira.", "How is it going?", None, &scratch).unwrap();
            let out = run_call_with(Path::new(name), &call, |inv| {
                assert!(inv.stdin.trim_end().ends_with("How is it going?"), "{name}: {}", inv.stdin);
                assert!(std::fs::read_dir(inv.cwd).unwrap().next().is_none(), "{name}: empty run folder");
                assert!(!inv.args.iter().any(|arg| arg.contains("How is it going?")), "{name}: the prompt isn't an argument");
                let settings = inv.env.iter().find(|(k, _)| k == "GEMINI_CLI_SYSTEM_SETTINGS_PATH").map(|(_, v)| v.as_str());
                assert_eq!(settings.is_some_and(|path| Path::new(path).is_file()), name == "gemini", "{name}: {settings:?}");
                Ok((true, inv.stdin.to_string(), String::new()))
            })
            .unwrap();
            assert!(out.trim_end().ends_with("How is it going?"), "{name}: {out}");
        }
    }

    #[test]
    fn a_writer_without_one_shot_calls_is_told_what_to_switch_to() {
        let able = ["Claude Code".to_string(), "Codex".to_string()];
        assert_eq!(
            cant_write_as("Kit", "Gemini CLI", &able),
            "Kit runs Gemini CLI, which can't answer one-shot calls, so it can't write this. Switch Kit to Claude Code or Codex in its bot page."
        );
        assert!(cant_write_as("Kit", "Gemini CLI", &able[..1]).ends_with("Switch Kit to Claude Code in its bot page."));
        assert!(cant_write_as("Kit", "Aider", &[]).ends_with("Switch it to an agent that does in its bot page."));
    }

    fn offer() -> Offer {
        Offer {
            company: "Kitsune".into(),
            taken: vec!["kit".into()],
            agents: vec![("claude".into(), "Claude Code".into()), ("codex".into(), "Codex".into())],
            skills: vec!["tone".into(), "deploy".into()],
            connectors: vec![("github".into(), "GitHub".into())],
        }
    }

    #[test]
    fn a_reply_becomes_a_draft_naming_only_what_exists() {
        let reply = "Sure!\n```json\n{\"name\": \"Fern\", \"role\": \"writer\", \"instructions\": \"Write plainly.\", \"soul\": \"Dry and exact.\", \
                     \"agent\": \"gemini\", \"skills\": [\"tone\", \"made-up\", \"tone\"], \"connectors\": [\"github\", \"jira\"], \
                     \"monthly_usd\": 19.6, \"memory\": \"\"}\n```";
        let draft = parse_draft(reply, &offer()).unwrap();
        assert_eq!(draft.name, "Fern");
        assert_eq!(draft.agent, "", "an agent that isn't installed is dropped");
        assert_eq!(draft.skills, ["tone"]);
        assert_eq!(draft.connectors, ["github"]);
        assert_eq!(draft.monthly_usd, Some(20));
        assert_eq!(draft.soul, "# Fern\n\nDry and exact.", "a soul always starts with its name");
        assert!(draft_prompt("x", &offer()).contains("\"soul\": who this bot is"));
        assert_eq!(parse_soul("```markdown\n# Fern\nCalm.\n```", "Fern").unwrap(), "# Fern\nCalm.");
        assert_eq!(parse_soul("Calm.", "Fern").unwrap(), "# Fern\n\nCalm.");
        assert!(parse_soul("  ", "Fern").is_err());
        assert!(parse_draft("no idea", &offer()).is_err());
        assert!(parse_draft("{\"role\": \"x\"}", &offer()).is_err(), "a draft needs a name");
    }

    #[test]
    fn prompts_carry_the_brief_and_the_offer() {
        let prompt = draft_prompt("someone for our blog", &offer());
        assert!(prompt.contains("someone for our blog") && prompt.contains("tone, deploy") && prompt.contains("github (GitHub)"));
        assert!(instructions_prompt("Fern", "writer", "").contains("Fern, a writer"));
    }

    #[test]
    fn one_shot_arguments_use_no_tools_and_carry_the_ceos_setup() {
        let claude = one_shot_args(&crate::agents::CLAUDE, "sonnet").unwrap();
        assert!(claude.iter().any(|arg| arg == "--tools="));
        assert_eq!(claude[..2], ["-p", "--no-session-persistence"]);
        for flag in ["--model=sonnet", "--strict-mcp-config", r#"--settings={"disableAllHooks":true}"#, "--permission-mode=dontAsk"] {
            assert!(claude.iter().any(|arg| arg == flag), "{flag}");
        }
        assert!(full_prompt(&crate::agents::CODEX, "Be brief.", "Go.").starts_with("<instructions>\nBe brief."));
        assert_eq!(full_prompt(&crate::agents::CLAUDE, "Be brief.", "Go."), "Go.");
        let codex = one_shot_args(&crate::agents::CODEX, "").unwrap();
        assert_eq!(codex[..5], ["exec", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config", "--sandbox=read-only"]);
    }

    #[test]
    fn a_call_with_files_may_read_that_folder_and_nothing_else() {
        // Claude Code matches a Windows path in POSIX form: `C:\co` as `/c/co`.
        let (dir, rule, add) = if cfg!(windows) {
            (r"C:\co\direct\mira\files", "--allowedTools=Read(//c/co/direct/mira/files/**)", r"--add-dir=C:\co\direct\mira\files")
        } else {
            ("/co/direct/mira/files", "--allowedTools=Read(//co/direct/mira/files/**)", "--add-dir=/co/direct/mira/files")
        };
        let dir = std::path::Path::new(dir);
        let claude = one_shot_args_reading(&crate::agents::CLAUDE, "", Some(dir)).unwrap();
        for flag in ["--tools=Read", rule, add, "--permission-mode=dontAsk"] {
            assert!(claude.iter().any(|arg| arg == flag), "{flag} in {claude:?}");
        }
        assert!(!claude.iter().any(|arg| arg.contains("Bash") || arg.contains("Write") || arg.contains("Edit")));
        // With no files it is the no-tools call, as before.
        let none = one_shot_args_reading(&crate::agents::CLAUDE, "", None).unwrap();
        assert_eq!(none, one_shot_args(&crate::agents::CLAUDE, "").unwrap());
        assert!(none.iter().any(|arg| arg == "--tools="));
        assert!(!none.iter().any(|arg| arg.contains("Read") || arg.starts_with("--add-dir")));
        // Codex's sandbox is read-only either way.
        let codex = one_shot_args_reading(&crate::agents::CODEX, "", Some(dir)).unwrap();
        assert!(codex.iter().any(|arg| arg == "--sandbox=read-only"));
        // A relative folder, glob characters, or one Gemini CLI would split at a comma, is refused.
        assert!(one_shot_args_reading(&crate::agents::CLAUDE, "", Some(Path::new("files"))).is_err());
        assert!(one_shot_args_reading(&crate::agents::CLAUDE, "", Some(Path::new("/co/direct/mira/files/*"))).is_err());
        assert!(one_shot_args_reading(&crate::agents::GEMINI, "", Some(Path::new(if cfg!(windows) { r"C:\co\a,b" } else { "/co/a,b" }))).is_err());
        // On Windows a verbatim, UNC or drive-less path is refused too.
        if cfg!(windows) {
            for odd in [r"\\?\C:\co\files", r"\\server\share\files", r"\co\files", "/co/files"] {
                assert!(one_shot_args_reading(&crate::agents::CLAUDE, "", Some(Path::new(odd))).is_err(), "{odd}");
            }
        }
    }

    /// A DM call with files passes `claude` the exact argv allowing Read on that folder only.
    #[test]
    fn the_run_a_dm_with_files_makes_is_started_with_read_for_their_folder_only() {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("files");
        std::fs::create_dir(&files).unwrap();
        let real = crate::platform::real_path(&files).unwrap();
        let call = one_shot_call(&crate::agents::CLAUDE, "", "", "", "hi", Some(&real), &dir.path().join("scratch")).unwrap();
        let mut seen: Vec<String> = Vec::new();
        let out = run_call_with(Path::new("claude"), &call, |inv| {
            seen = inv.args.to_vec();
            Ok((true, "ok\n".into(), String::new()))
        })
        .unwrap();
        assert_eq!(out.trim(), "ok");
        assert!(seen.iter().any(|arg| arg == "--tools=Read"));
        assert!(seen.iter().any(|arg| arg == &format!("--allowedTools=Read({}/**)", crate::platform::claude_rule_root(&real).unwrap())));
        assert!(seen.iter().any(|arg| arg == &format!("--add-dir={}", real.display())));
        assert!(!seen.iter().any(|line| ["Bash", "Write", "Edit", "Grep", "Glob"].iter().any(|tool| line.contains(tool))));
    }

    #[test]
    fn effort_becomes_the_agents_own_flag_only_when_it_has_one() {
        assert_eq!(effort_args(&crate::agents::CLAUDE, "high"), ["--effort", "high"]);
        assert!(effort_args(&crate::agents::CODEX, "low").is_empty(), "Codex's levels aren't known");
        assert!(effort_args(&crate::agents::CLAUDE, "").is_empty());
        assert!(effort_args(&crate::agents::CLAUDE, "turbo").is_empty());
        assert!(effort_args(&crate::agents::GEMINI, "high").is_empty());
    }

    struct FakeProcess {
        polls_before_exit: Option<usize>,
        success: bool,
        polls: usize,
        killed: bool,
    }

    impl ChildProcess for FakeProcess {
        fn try_wait(&mut self) -> std::io::Result<Option<bool>> {
            self.polls += 1;
            match self.polls_before_exit {
                Some(n) if self.polls > n => Ok(Some(self.success)),
                _ => Ok(None),
            }
        }

        fn kill_and_wait(&mut self) {
            self.killed = true;
        }
    }

    struct FakeClock {
        elapsed: Duration,
    }

    impl Clock for FakeClock {
        fn elapsed(&self) -> Duration {
            self.elapsed
        }

        fn pause(&mut self, duration: Duration) {
            self.elapsed += duration;
        }
    }

    #[test]
    fn a_run_returns_its_output_or_a_plain_error() {
        // Deterministic timeout, poll and kill handling via injected process + clock.
        let mut fast = FakeProcess { polls_before_exit: Some(2), success: true, polls: 0, killed: false };
        let mut clock = FakeClock { elapsed: Duration::ZERO };
        assert!(wait_for_child(&mut fast, &mut clock, "ok", Duration::from_secs(5)).unwrap());
        assert!(!fast.killed && clock.elapsed == Duration::from_millis(100));

        let mut slow = FakeProcess { polls_before_exit: None, success: false, polls: 0, killed: false };
        let mut clock = FakeClock { elapsed: Duration::ZERO };
        let error = wait_for_child(&mut slow, &mut clock, "slow", Duration::from_millis(300)).unwrap_err();
        assert!(error.contains("longer") && slow.killed, "{error}");

        // Real process smoke test with Duration::MAX (never races wall-clock timeouts under load).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let ok = dir.path().join("ok");
            std::fs::write(&ok, "#!/bin/sh\ncat\n").unwrap();
            let bad = dir.path().join("bad");
            std::fs::write(&bad, "#!/bin/sh\necho 'not signed in' >&2\nexit 1\n").unwrap();
            for file in [&ok, &bad] {
                std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let scratch = dir.path().join("scratch");
            let path = "/usr/bin:/bin";
            assert_eq!(run(&ok, &[], "hello", path, &scratch, Duration::MAX).unwrap(), "hello");
            let error = run(&bad, &[], "", path, &scratch, Duration::MAX).unwrap_err();
            assert!(error.contains("signed in"), "{error}");
            let call = one_shot_call(&crate::agents::CLAUDE, "", "", "", "ping", None, &scratch).unwrap();
            assert_eq!(run_call(&ok, &call, path, Duration::MAX).unwrap(), "ping");
            drop(call);
            assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0, "scratch folders are removed");
        }
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn parse_draft_only_keeps_offered_items_and_bounds_budget(
                name in "[a-zA-Z0-9 ]{1,50}",
                agent in "(claude|codex|gemini|unknown|)",
                skills in prop::collection::vec("(tone|deploy|made-up)", 0..6),
                connectors in prop::collection::vec("(github|jira)", 0..4),
                budget in prop::option::of(prop::num::f64::ANY),
                soul in "[a-zA-Z0-9 .#]{0,40}",
            ) {
                let raw = serde_json::json!({
                    "name": name,
                    "role": "builder",
                    "instructions": "Work cleanly.",
                    "soul": soul,
                    "agent": agent,
                    "skills": skills,
                    "connectors": connectors,
                    "monthly_usd": budget.filter(|v| v.is_finite()),
                    "memory": "",
                });
                let reply = raw.to_string();
                let offer = offer();
                match parse_draft(&reply, &offer) {
                    Ok(draft) => {
                        prop_assert!(!draft.name.is_empty() && draft.name.chars().count() <= 40);
                        prop_assert!(draft.agent.is_empty() || offer.agents.iter().any(|(id, _)| id == &draft.agent));
                        for s in &draft.skills {
                            prop_assert!(offer.skills.contains(s));
                        }
                        let mut uniq_skills = draft.skills.clone();
                        uniq_skills.sort();
                        uniq_skills.dedup();
                        prop_assert_eq!(uniq_skills.len(), draft.skills.len());
                        for c in &draft.connectors {
                            prop_assert!(offer.connectors.iter().any(|(id, _)| id == c));
                        }
                        if let Some(usd) = draft.monthly_usd {
                            prop_assert!(usd <= 100_000);
                        }
                        if !draft.soul.is_empty() {
                            prop_assert!(draft.soul.starts_with("# "));
                        }
                    },
                    Err(_) => prop_assert!(name.trim().is_empty()),
                }
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(8)]
    fn check_model_rejects_leading_dash_and_disallowed_chars() {
        let len: usize = kani::any();
        kani::assume(len <= 6);
        let raw: [u8; 6] = kani::any();
        for &b in &raw[..len] {
            kani::assume(b < 128);
        }
        // SAFETY: every byte in raw[..len] is assumed < 128 (valid ASCII UTF-8).
        let model = unsafe { std::str::from_utf8_unchecked(&raw[..len]) };
        let ok = is_valid_model(model);
        let expected = !model.starts_with('-')
            && model.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'));
        assert_eq!(ok, expected);
    }
}
