//! How a session tab's program is started, shared by the app and the `loomfox` CLI so a
//! session launched from either looks the same: the command (through the login shell, with
//! Loomfox's hooks), the session file's start record and the `meta` the host keeps for the tab.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use loomfox_agents::catalog::{AgentSpec, Hooks};
use loomfox_core::agents::{Caps, Resume};
use loomfox_agents::{devin, hook};
use loomfox_agents::session::{self, SessionEvent};
use loomfox_term::SpawnSpec;
use serde_json::{Value, json};

/// A program ready to start.
pub struct Plan {
    pub spec: SpawnSpec,
    /// What the tab is called until the program sets a title: the agent's name, or the shell's.
    pub name: String,
    /// The command as recorded in the session file.
    pub cmd: String,
    /// `claude`, `codex`, … or `shell`.
    pub launch: String,
    /// The agent's own arguments (before Loomfox's hooks), as the session file's start record
    /// keeps them for recovery.
    pub args: Vec<String>,
    /// The conversation id chosen at launch ([`Caps::session_id_flag`]).
    pub conversation: Option<String>,
    /// The token its agent's hooks show to report for its run (`LOOMFOX_HOOK_TOKEN`): only an
    /// agent with a session file gets one.
    pub hook_token: Option<String>,
}

/// A new conversation id in UUID form (version 4): what an agent that takes one at launch
/// (`--session-id`) is given.
pub fn new_conversation_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let half = |salt: u64| {
        // A RandomState's keys are random for each process.
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(nanos);
        hasher.write_u32(std::process::id());
        hasher.write_u64(COUNT.fetch_add(1, Ordering::Relaxed));
        hasher.write_u64(salt);
        hasher.finish()
    };
    let bytes = (u128::from(half(1)) << 64 | u128::from(half(2))).to_be_bytes();
    let mut bytes = bytes;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// The arguments that start a session's agent again in its place, from those its start record
/// kept, never with the id it was given at launch (that conversation exists now): with its
/// resume flag and conversation id when it has both; else as first started, fresh, and
/// [`plan`] gives it a new id. Whether it resumes.
pub fn resume_args(caps: &Caps, recorded: &[String], conversation: Option<&str>) -> (Vec<String>, bool) {
    let mut args = Vec::new();
    let mut given = recorded.iter();
    while let Some(arg) = given.next() {
        if caps.session_id_flag.is_some_and(|flag| flag == arg) {
            given.next();
            continue;
        }
        args.push(arg.clone());
    }
    let Some(id) = conversation.filter(|id| {
        let valid = loomfox_core::agents::valid_conversation_id(id);
        if !valid && !id.is_empty() {
            eprintln!("loomfox: not resuming: the conversation id isn't a plain token");
        }
        valid
    }) else {
        return (args, false);
    };
    match caps.resume {
        Resume::Flag(flag) => {
            args.splice(0..0, [flag.to_string(), id.to_string()]);
            (args, true)
        },
        Resume::Subcommand(word) => {
            args.splice(0..0, [word.to_string(), id.to_string()]);
            (args, true)
        },
        Resume::None => (args, false),
    }
}

/// The user's login shell (PowerShell on Windows).
pub fn shell() -> String {
    sys::shell()
}

/// The program and arguments that run `script` in the user's shell: `$SHELL -lc script`; on
/// Windows `powershell.exe -NoLogo -Command script`.
pub fn script_command(script: String) -> (String, Vec<String>) {
    sys::script_command(script)
}

/// The agent's program and arguments, and the option Loomfox adds for its hooks (`--settings`
/// or `-c`, with its value), pointed at the session file. The hook command is this
/// executable's `hook` subcommand (the app and the CLI both have one).
fn agent_parts(agent: &AgentSpec, session: Option<&Path>) -> (Vec<String>, Option<(&'static str, String)>) {
    // A clean worker's carried settings (`--settings` in its args) and Loomfox's hooks go in
    // as one --settings.
    let hooked = matches!(agent.hooks, Hooks::Claude) && session.is_some();
    let mut carried: Option<Value> = None;
    let mut argv = vec![agent.command.clone()];
    let mut args = agent.args.iter();
    while let Some(arg) = args.next() {
        if hooked && arg == "--settings" {
            let value = args.next().and_then(|text| serde_json::from_str::<Value>(text).ok()).unwrap_or_else(|| json!({}));
            carried = Some(merge_settings(carried.unwrap_or_else(|| json!({})), &value));
            continue;
        }
        argv.push(arg.clone());
    }
    let (Some(session), Ok(exe)) = (session, std::env::current_exe()) else {
        return (argv, None);
    };
    let added = match agent.hooks {
        Hooks::Claude => {
            let settings = merge_settings(carried.unwrap_or_else(|| json!({})), &hook::claude_settings(&exe, session));
            Some(("--settings", settings.to_string()))
        },
        Hooks::Codex => Some(("-c", hook::codex_notify_override(&exe, session))),
        // [`plan`] has written the copy; this only names it.
        Hooks::Devin => Some(("--config", devin::copy_path(session).to_string_lossy().into_owned())),
        Hooks::None => None,
    };
    (argv, added)
}

/// The command an agent runs, as one shell line, with Loomfox's hooks pointed at the session
/// file.
pub fn agent_command(agent: &AgentSpec, session: Option<&Path>) -> String {
    let (argv, added) = agent_parts(agent, session);
    let mut command = argv.iter().map(|arg| hook::sh_quote(arg)).collect::<Vec<_>>().join(" ");
    if let Some((option, value)) = added {
        command = format!("{command} {option} {}", hook::sh_quote(&value));
    }
    command
}

/// [`agent_command`] as separate arguments, for starting it without a shell.
pub fn agent_argv(agent: &AgentSpec, session: Option<&Path>) -> Vec<String> {
    let (mut argv, added) = agent_parts(agent, session);
    if let Some((option, value)) = added {
        argv.extend([option.to_string(), value]);
    }
    argv
}

/// `more` laid over `base`: its keys win, except `permissions`, whose lists (allow, deny, ask,
/// additionalDirectories) are joined, and a rule in `deny` is taken out of `allow` and `ask`:
/// deny wins.
pub fn merge_settings(mut base: Value, more: &Value) -> Value {
    let (Some(base_map), Some(more_map)) = (base.as_object_mut(), more.as_object()) else { return base };
    for (key, value) in more_map {
        if key != "permissions" {
            base_map.insert(key.clone(), value.clone());
            continue;
        }
        let permissions = base_map.entry("permissions").or_insert_with(|| json!({}));
        let (Some(into), Some(from)) = (permissions.as_object_mut(), value.as_object()) else { continue };
        for (name, item) in from {
            match (into.get_mut(name).and_then(Value::as_array_mut), item.as_array()) {
                (Some(list), Some(more)) => {
                    for rule in more {
                        if !list.contains(rule) {
                            list.push(rule.clone());
                        }
                    }
                },
                _ => {
                    into.insert(name.clone(), item.clone());
                },
            }
        }
    }
    if let Some(permissions) = base.get_mut("permissions").and_then(Value::as_object_mut) {
        let deny: Vec<Value> = permissions.get("deny").and_then(Value::as_array).cloned().unwrap_or_default();
        for name in ["allow", "ask"] {
            if let Some(list) = permissions.get_mut(name).and_then(Value::as_array_mut) {
                list.retain(|rule| !deny.contains(rule));
            }
        }
    }
    base
}

/// `agent` (or the login shell) in `cwd`, through the login shell so it is found on the user's
/// PATH even when Loomfox was opened from Finder. `session` is the session file the hooks write.
pub fn plan(agent: Option<&AgentSpec>, cwd: PathBuf, mut env: HashMap<String, String>, session: Option<&Path>) -> Plan {
    let devin = agent.filter(|agent| agent.hooks == Hooks::Devin).zip(session).map(|(agent, session)| {
        let prepared = devin::user_config()
            .ok_or_else(|| "no home folder to find the Devin config in".to_string())
            .and_then(|config| {
                let exe = std::env::current_exe().map_err(|error| error.to_string())?;
                devin::prepare(&config, &exe, session)
            });
        match prepared {
            Ok(_) => agent.clone(),
            Err(error) => {
                // Devin then runs with the user's own config, untouched, and reports no states.
                eprintln!("loomfox: Devin starts without Loomfox's hooks: {error}");
                AgentSpec { hooks: Hooks::None, ..agent.clone() }
            },
        }
    });
    let agent = devin.as_ref().or(agent);
    // An agent that takes its conversation's id at launch gets one, so a session cut off with
    // the host can resume it; not one already told which conversation to use.
    let mut conversation = None;
    let chosen = agent.and_then(|agent| {
        let flag = agent.caps.session_id_flag?;
        let resume = match agent.caps.resume {
            Resume::Flag(word) | Resume::Subcommand(word) => Some(word),
            Resume::None => None,
        };
        let told = agent
            .args
            .iter()
            .any(|arg| arg == flag || Some(arg.as_str()) == resume || arg == "--resume" || arg == "-r" || arg == "--continue" || arg == "-c");
        if told || session.is_none() {
            return None;
        }
        let id = new_conversation_id();
        conversation = Some(id.clone());
        let mut agent = agent.clone();
        agent.args.splice(0..0, [flag.to_string(), id]);
        Some(agent)
    });
    let agent = chosen.as_ref().or(agent);
    let (program, args, name, cmd) = sys::command(agent, session);
    if let Some(agent) = agent {
        env.extend(agent.env.iter().cloned());
    }
    let mut hook_token = None;
    if let Some(path) = session {
        env.insert("LOOMFOX_SESSION".into(), path.to_string_lossy().to_string());
        if agent.is_some()
            && let Ok(token) = loomfox_core::dispatch::new_hook_token()
        {
            env.insert("LOOMFOX_HOOK_TOKEN".into(), token.clone());
            hook_token = Some(token);
        }
        // Hooked here already: the tab's wrapper (met through the login shell) adds none again.
        if agent.is_some_and(|agent| agent.hooks != Hooks::None) {
            env.insert(crate::shims::HOOKED.into(), path.to_string_lossy().to_string());
        }
    }
    let launch = agent.map(|agent| agent.id.clone()).unwrap_or_else(|| "shell".into());
    let agent_args = agent.map(|agent| agent.args.clone()).unwrap_or_default();
    Plan { spec: SpawnSpec { program, args, cwd, env, title: None }, name, cmd, launch, args: agent_args, conversation, hook_token }
}

/// macOS and Linux: everything through the login shell.
#[cfg(unix)]
mod sys {
    use std::path::Path;

    use loomfox_agents::catalog::AgentSpec;
    use loomfox_agents::hook;

    use super::agent_command;

    pub fn shell() -> String {
        std::env::var("SHELL").ok().filter(|shell| !shell.is_empty()).unwrap_or_else(|| "/bin/zsh".into())
    }

    pub fn script_command(script: String) -> (String, Vec<String>) {
        (shell(), vec!["-lc".into(), script])
    }

    /// The program, its arguments, the tab's name and the command recorded.
    pub fn command(agent: Option<&AgentSpec>, session: Option<&Path>) -> (String, Vec<String>, String, String) {
        let shell = shell();
        let shell_name =
            Path::new(&shell).file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_else(|| shell.clone());
        let (args, name, cmd) = match agent {
            None => (vec!["-l".to_string()], shell_name.clone(), format!("{shell} -l")),
            Some(agent) => {
                let bare = hook::sh_quote(&agent.command);
                let shown = agent.command.replace('\'', "");
                let command = agent_command(agent, session);
                let script = format!(
                    "command -v {bare} >/dev/null 2>&1 || {{ printf '\\033[33mloomfox: `{shown}` is not on your PATH \
                     (looked up with {shell_name} -l). Install it, then open a new tab.\\033[0m\\n'; exit 127; }}; exec {command}"
                );
                // Tests and screenshots point detection at stub agents; start those, not the real ones.
                let script = match std::env::var("LOOMFOX_AGENT_PATH") {
                    Ok(path) if !path.is_empty() => format!("export PATH={}:\"$PATH\"; {script}", hook::sh_quote(&path)),
                    _ => script,
                };
                (vec!["-lc".to_string(), script], agent.name.clone(), command)
            },
        };
        (shell, args, name, cmd)
    }
}

/// Windows: no login shell. An agent is found on PATH (PATHEXT names, `LOOMFOX_AGENT_PATH`
/// first) and started directly by its absolute path; a plain tab runs PowerShell.
///
/// A `.cmd`/`.bat` program would run through cmd.exe, which re-reads its arguments: a prompt
/// such as `& calc` would run a command ("BatBadBut"). Such a program is never started with
/// arguments. An npm launcher (`claude.cmd`) is read for the script it runs, and node runs that
/// script instead; any other is refused unless every argument is plain.
#[cfg(windows)]
mod sys {
    use std::path::{Path, PathBuf};

    use loomfox_agents::catalog::{AgentSpec, find_on_path};

    use super::{agent_argv, agent_command};

    /// Windows PowerShell by its full path, so a `powershell.exe` planted in the working folder
    /// or on PATH is never the one run.
    pub fn shell() -> String {
        loomfox_core::platform::system_program(r"WindowsPowerShell\v1.0\powershell.exe").to_string_lossy().into_owned()
    }

    pub fn script_command(script: String) -> (String, Vec<String>) {
        (shell(), vec!["-NoLogo".into(), "-Command".into(), script])
    }

    pub fn command(agent: Option<&AgentSpec>, session: Option<&Path>) -> (String, Vec<String>, String, String) {
        let Some(agent) = agent else {
            return (shell(), vec!["-NoLogo".into()], "PowerShell".into(), format!("{} -NoLogo", shell()));
        };
        let path = std::env::var("PATH").unwrap_or_default();
        // Tests and screenshots point detection at stub agents; start those, not the real ones.
        let path = match std::env::var("LOOMFOX_AGENT_PATH") {
            Ok(stubs) if !stubs.is_empty() => format!("{stubs};{path}"),
            _ => path,
        };
        let (program, args) = command_on(agent, session, &path);
        (program, args, agent.name.clone(), agent_command(agent, session))
    }

    /// The program (always an absolute path) and arguments that start `agent`, with `path` as
    /// the PATH it is looked up on. A program that can't be started safely is replaced by
    /// PowerShell saying why.
    pub(super) fn command_on(agent: &AgentSpec, session: Option<&Path>, path: &str) -> (String, Vec<String>) {
        let mut args = agent_argv(agent, session);
        let first = args.remove(0);
        let shown = plain_text(&first);
        let Some(program) = find_on_path(&first, path).filter(|program| program.is_absolute()) else {
            return explain(&format!("`{shown}` is not on your PATH. Install it, then open a new tab."));
        };
        let extension = program.extension().map(|ext| ext.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        match extension.as_str() {
            "exe" | "com" => (program.to_string_lossy().into_owned(), args),
            // cmd.exe reads the launcher's own path too: one with its special characters is
            // never started.
            "cmd" | "bat" if program.to_string_lossy().contains(['&', '|', '<', '>', '^', '%', '!', '"', '(', ')']) => {
                explain(&format!("`{shown}` is a .{extension} launcher in a folder whose name cmd.exe would misread."))
            },
            "cmd" | "bat" => match npm_script(&program, path) {
                Some((node, script)) => {
                    args.insert(0, script.to_string_lossy().into_owned());
                    (node.to_string_lossy().into_owned(), args)
                },
                None if args.iter().all(|arg| plain(arg)) => (program.to_string_lossy().into_owned(), args),
                None => explain(&format!(
                    "`{shown}` is a .{extension} launcher that Loomfox can't start safely with a prompt or settings."
                )),
            },
            _ => explain(&format!("`{shown}` is a .{extension} file, which Loomfox doesn't start.")),
        }
    }

    /// For an npm launcher (`.cmd` made by cmd-shim), node and the script it runs: the
    /// `"%dp0%\…"` (older: `"%~dp0\…"`) path on its `%*` line that isn't node itself, with the
    /// node.exe beside the launcher if there is one, else node from `path`.
    pub(super) fn npm_script(launcher: &Path, path: &str) -> Option<(PathBuf, PathBuf)> {
        let dir = launcher.parent()?;
        let text = std::fs::read(launcher).ok()?;
        let text = String::from_utf8_lossy(&text);
        let line = text.lines().rev().find(|line| line.contains("%*"))?;
        let script = line.split('"').skip(1).step_by(2).find_map(|quoted| {
            let rest = quoted.strip_prefix(r"%dp0%\").or_else(|| quoted.strip_prefix(r"%~dp0\"))?;
            (!rest.to_ascii_lowercase().ends_with("node.exe") && !rest.contains('%')).then(|| dir.join(rest))
        })?;
        if !script.is_file() {
            return None;
        }
        let beside = dir.join("node.exe");
        let node = if beside.is_file() { beside } else { find_on_path("node", path).filter(|node| node.is_absolute())? };
        let node_ext = node.extension().map(|ext| ext.to_string_lossy().to_ascii_lowercase());
        matches!(node_ext.as_deref(), Some("exe" | "com")).then_some((node, script))
    }

    /// An argument cmd.exe passes on as it is.
    fn plain(arg: &str) -> bool {
        !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "-_./\\:=,+@".contains(c))
    }

    /// `text` with only letters, digits and a few marks kept, for a message.
    fn plain_text(text: &str) -> String {
        text.chars().filter(|c| c.is_ascii_alphanumeric() || "-_. ".contains(*c)).collect()
    }

    /// PowerShell printing `message` and ending with 127, as a missing command does in a shell.
    fn explain(message: &str) -> (String, Vec<String>) {
        let message = message.replace('\'', "''");
        let script = format!("Write-Host -ForegroundColor Yellow 'loomfox: {message}'; exit 127");
        (shell(), vec!["-NoLogo".into(), "-NoProfile".into(), "-Command".into(), script])
    }
}

/// Who and what a session is for, as its start record and the tab's meta both carry it.
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// The session file's id (its file name without `.jsonl`).
    pub session_id: String,
    pub session_path: Option<PathBuf>,
    pub fox: Option<String>,
    pub company: Option<String>,
    /// The project's id.
    pub project: Option<String>,
    /// The task's key: its number, or `old-{folder}`.
    pub task: Option<String>,
    /// The agent's last argument is its first prompt, which recovery never sends again.
    pub prompt_arg: bool,
}

/// Writes the session file's start record.
pub fn record_start(plan: &Plan, context: &Context) -> std::io::Result<()> {
    let Some(path) = &context.session_path else { return Ok(()) };
    let mut args = plan.args.clone();
    if context.prompt_arg {
        args.pop();
    }
    session::append(
        path,
        SessionEvent::Start {
            session: context.session_id.clone(),
            agent: plan.launch.clone(),
            fox: context.fox.clone(),
            company: context.company.clone(),
            project: context.project.clone(),
            worktree: plan.spec.cwd.to_string_lossy().to_string(),
            task: context.task.clone(),
            cmd: plan.cmd.clone(),
            args,
            conversation: plan.conversation.clone(),
        },
    )?;
    // The id its run is ever resumed on, kept where its agent can't change it.
    if let Some(id) = &plan.conversation {
        loomfox_core::dispatch::set_conversation(path, id).map_err(std::io::Error::other)?;
    }
    // The folder it starts in, and its hooks' token.
    if let Some(token) = &plan.hook_token {
        loomfox_core::dispatch::set_launch(path, &plan.spec.cwd, token).map_err(std::io::Error::other)?;
    }
    Ok(())
}

/// What the host keeps about the tab, read back when an app shows the session: the folder (the
/// sidebar row it belongs to), fox, task, what runs and the session file.
pub fn meta(plan: &Plan, context: &Context) -> Value {
    let mut meta = json!({
        "worktree": plan.spec.cwd.to_string_lossy(),
        "fox": context.fox,
        "task": context.task,
        "launch": plan.launch,
        "name": plan.name,
    });
    if let Some(path) = &context.session_path {
        meta["session"] = path.to_string_lossy().to_string().into();
    }
    meta
}

#[cfg(test)]
pub(crate) mod tests {

    #[test]
    fn carried_settings_and_loomfox_hooks_go_in_as_one_settings_where_deny_wins() {
        let carried = json!({"permissions": {"defaultMode": "auto", "deny": ["Bash(rm:*)"], "allow": ["Bash(ls)"]}, "autoMode": {"environment": ["x"]}});
        let loomfox = json!({"hooks": {"Stop": []}, "permissions": {"allow": ["Bash(rm:*)", "Bash(loomfox:*)"], "deny": ["Read(.env)"]}});
        let merged = super::merge_settings(carried, &loomfox);
        assert_eq!(merged["hooks"], json!({"Stop": []}));
        assert_eq!(merged["autoMode"], json!({"environment": ["x"]}));
        assert_eq!(merged["permissions"]["defaultMode"], "auto");
        assert_eq!(merged["permissions"]["deny"], json!(["Bash(rm:*)", "Read(.env)"]), "both deny lists");
        assert_eq!(merged["permissions"]["allow"], json!(["Bash(ls)", "Bash(loomfox:*)"]), "an allowed rule that is denied is dropped");
    }

    /// Each agent resumes by its own flag, with its id, and only what it was first started
    /// with besides; without an id (or a way to resume) it starts as first started.
    #[test]
    fn a_lost_session_resumes_with_its_agents_own_flag() {
        use loomfox_core::agents;
        let recorded: Vec<String> = ["--session-id", "a-b", "--model", "haiku"].map(String::from).to_vec();
        assert_eq!(resume_args(&agents::CLAUDE, &recorded, Some("a-b")), (["--resume", "a-b", "--model", "haiku"].map(String::from).to_vec(), true));
        let fresh = ["--model", "haiku"].map(String::from).to_vec();
        assert_eq!(resume_args(&agents::CLAUDE, &recorded, None), (fresh, false), "never the id of a conversation that exists");
        let codex: Vec<String> = ["-m", "gpt-6"].map(String::from).to_vec();
        assert_eq!(resume_args(&agents::CODEX, &codex, Some("t-1")), (["resume", "t-1", "-m", "gpt-6"].map(String::from).to_vec(), true));
        let (fresh_args, resumed) = resume_args(&agents::CLAUDE, &recorded, Some("--dangerously-skip-permissions"));
        assert!(!resumed && !fresh_args.iter().any(|arg| arg == "--resume" || arg.starts_with("--dangerously")), "{fresh_args:?}");
        assert_eq!(resume_args(&agents::NONE, &codex, Some("t-1")), (codex.clone(), false), "an agent that can't resume starts fresh");
        assert_eq!(resume_args(&agents::CURSOR, &codex, None), (codex, false), "nor one whose id isn't known");
        let id = new_conversation_id();
        assert_eq!(id.len(), 36);
        assert_eq!(id.as_bytes()[14], b'4');
        assert_ne!(id, new_conversation_id());
    }

    /// Claude Code gets an id at launch, kept for recovery; one told which conversation to use,
    /// and an agent that takes none, doesn't.
    #[test]
    fn claude_code_starts_with_an_id_of_loomfoxs_choosing() {
        let claude = loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == "claude").unwrap();
        let session = Path::new("/tmp/s.jsonl");
        let plan = plan(Some(&claude), std::env::temp_dir(), HashMap::new(), Some(session));
        let id = plan.conversation.clone().unwrap();
        assert_eq!(plan.args[..2], ["--session-id".to_string(), id]);
        let told = AgentSpec { args: vec!["--resume".into(), "x".into()], ..claude };
        assert_eq!(super::plan(Some(&told), std::env::temp_dir(), HashMap::new(), Some(session)).conversation, None);
        let codex = loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == "codex").unwrap();
        assert_eq!(super::plan(Some(&codex), std::env::temp_dir(), HashMap::new(), Some(session)).conversation, None);
    }

    #[test]
    fn a_clean_workers_settings_arg_is_folded_into_the_hooks_settings() {
        let mut agent = loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == "claude").unwrap();
        agent.args =
            vec!["--settings".into(), r#"{"permissions":{"deny":["Bash(rm:*)"],"defaultMode":"auto"}}"#.into(), "--model".into(), "haiku".into()];
        let command = super::agent_command(&agent, Some(Path::new("/tmp/s.jsonl")));
        assert_eq!(command.matches("--settings").count(), 1, "{command}");
        assert!(command.contains("Bash(rm:*)") && command.contains("\"hooks\"") && command.contains("'--model' 'haiku'"), "{command}");
    }
    use super::*;

    #[cfg(windows)]
    #[test]
    fn on_windows_an_agent_starts_without_a_shell_and_a_plain_tab_runs_powershell() {
        let agent = AgentSpec {
            id: "claude".into(),
            name: "Claude Code".into(),
            command: "loomfox-no-such-agent".into(),
            args: vec!["Fix the calendar".into(), "it's \"late\"".into()],
            hooks: Hooks::None,
            ..loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == "claude").unwrap()
        };
        let shell = plan(None, std::env::temp_dir(), HashMap::new(), None);
        assert_eq!(shell.name, "PowerShell");
        assert!(Path::new(&shell.spec.program).is_absolute(), "{}", shell.spec.program);
        assert!(shell.spec.program.to_lowercase().ends_with(r"\windowspowershell\v1.0\powershell.exe"));
        // Missing: PowerShell says so; the bare name never reaches the spawner.
        let missing = plan(Some(&agent), std::env::temp_dir(), HashMap::new(), None);
        assert_eq!(missing.spec.program, shell.spec.program);
        assert!(missing.spec.args.last().unwrap().contains("not on your PATH"), "{:?}", missing.spec.args);
        assert_eq!(missing.cmd, agent_command(&agent, None));
        // cmd.exe is found through PATH and PATHEXT, by its full path, with its arguments as given.
        let cmd = AgentSpec { command: "cmd".into(), ..agent };
        let found = plan(Some(&cmd), std::env::temp_dir(), HashMap::new(), None);
        assert!(Path::new(&found.spec.program).is_absolute() && found.spec.program.to_lowercase().ends_with("cmd.exe"));
        assert_eq!(found.spec.args, ["Fix the calendar", "it's \"late\""]);
    }

    /// An npm launcher with a hostile prompt: node runs the launcher's script with the prompt as
    /// one argument, and cmd.exe never reads it.
    #[cfg(windows)]
    #[test]
    fn on_windows_an_npm_launcher_runs_its_script_with_node_and_a_hostile_prompt_stays_one_argument() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path();
        // What cmd-shim writes for `npm install -g @anthropic-ai/claude-code`.
        let shim = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\n\
                    IF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n  \
                    SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \
                    \"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*\r\n";
        std::fs::write(bin.join("claude.cmd"), shim).unwrap();
        std::fs::create_dir_all(bin.join(r"node_modules\@anthropic-ai\claude-code")).unwrap();
        std::fs::write(bin.join(r"node_modules\@anthropic-ai\claude-code\cli.js"), "").unwrap();
        std::fs::copy(std::env::var("ComSpec").unwrap(), bin.join("node.exe")).unwrap();
        let hostile = ["& calc", "%PATH%", "\"", "a\" & calc & \"b"].map(String::from);
        let agent = AgentSpec {
            command: "claude".into(),
            args: hostile.to_vec(),
            hooks: Hooks::None,
            ..loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == "claude").unwrap()
        };
        let (program, args) = sys::command_on(&agent, None, &bin.to_string_lossy());
        assert_eq!(PathBuf::from(&program), bin.join("node.exe"));
        assert_eq!(PathBuf::from(&args[0]), bin.join(r"node_modules\@anthropic-ai\claude-code\cli.js"));
        assert_eq!(args[1..], hostile);

        // A .cmd that isn't an npm launcher never gets those arguments: PowerShell says why.
        std::fs::write(bin.join("claude.cmd"), "@echo off\r\nsomething-else %*\r\n").unwrap();
        let (program, args) = sys::command_on(&agent, None, &bin.to_string_lossy());
        assert!(program.to_lowercase().ends_with("powershell.exe") && Path::new(&program).is_absolute());
        assert!(args.iter().all(|arg| !arg.contains("calc")), "{args:?}");
        // PowerShell doubles the quote in "can't".
        assert!(args.last().unwrap().contains("start safely"), "{args:?}");
        // Plain arguments are safe through cmd.exe and go as they are.
        let plain = AgentSpec { args: vec!["--version".into()], ..agent };
        let (program, args) = sys::command_on(&plain, None, &bin.to_string_lossy());
        assert_eq!((PathBuf::from(program), args), (bin.join("claude.cmd"), vec!["--version".to_string()]));
        // A launcher in a folder whose name cmd.exe would read as commands isn't started at all.
        let odd = bin.join("a&calc");
        std::fs::create_dir(&odd).unwrap();
        std::fs::write(odd.join("claude.cmd"), "@echo off\r\n").unwrap();
        let (program, args) = sys::command_on(&plain, None, &odd.to_string_lossy());
        assert!(program.to_lowercase().ends_with("powershell.exe"), "{program}");
        assert!(args.last().unwrap().contains("misread"), "{args:?}");
    }

    /// A relative or empty PATH entry is never searched: a program planted in the working
    /// folder isn't found.
    #[cfg(windows)]
    #[test]
    fn on_windows_relative_path_entries_are_skipped() {
        use loomfox_core::platform::RealPath;
        // A folder under the current one, named relatively: found if relative entries counted.
        let dir = tempfile::Builder::new().prefix("lfplant").tempdir_in(".").unwrap();
        std::fs::copy(std::env::var("ComSpec").unwrap(), dir.path().join("loomfox-planted.exe")).unwrap();
        let relative = dir.path().file_name().unwrap().to_string_lossy().into_owned();
        assert!(Path::new(&relative).join("loomfox-planted.exe").is_file());
        let agent = AgentSpec {
            command: "loomfox-planted".into(),
            args: vec![],
            hooks: Hooks::None,
            ..loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == "claude").unwrap()
        };
        for path in [relative.as_str(), "", &format!(";{relative};")] {
            let program = sys::command_on(&agent, None, path).0;
            assert!(program.to_lowercase().ends_with("powershell.exe"), "{path:?}: {program}");
        }
        let absolute = sys::command_on(&agent, None, &dir.path().real_path().unwrap().to_string_lossy()).0;
        assert_eq!(PathBuf::from(absolute).file_name().unwrap(), "loomfox-planted.exe");
    }

    #[test]
    fn devin_starts_with_its_tab_copy_of_the_config() {
        let agent = loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == "devin").unwrap();
        assert_eq!(agent.hooks, Hooks::Devin);
        let session = Path::new("/p/sessions/s.jsonl");
        let copy = devin::copy_path(session).to_string_lossy().into_owned();
        let argv = agent_argv(&agent, Some(session));
        assert_eq!(argv[1..], ["--config".to_string(), copy.clone()]);
        assert!(agent_command(&agent, Some(session)).ends_with(&format!(" --config {}", hook::sh_quote(&copy))));
        // Without a session file there is no copy to point at.
        assert_eq!(agent_argv(&agent, None), ["devin"]);
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_runs_through_the_login_shell_with_its_prompt_and_session() {
        let agent = AgentSpec {
            id: "claude".into(),
            name: "Claude Code".into(),
            command: "claude".into(),
            args: vec!["Fix the calendar".into()],
            env: vec![("CLAUDE_X".into(), "1".into())],
            hooks: Hooks::None,
            ..loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == "claude").unwrap()
        };
        let session = PathBuf::from("/tmp/s.jsonl");
        let plan = plan(Some(&agent), PathBuf::from("/tmp"), HashMap::new(), Some(&session));
        assert_eq!(plan.spec.args[0], "-lc");
        let id = plan.conversation.clone().unwrap();
        assert!(plan.spec.args[1].ends_with(&format!("exec 'claude' '--session-id' '{id}' 'Fix the calendar'")), "{}", plan.spec.args[1]);
        assert_eq!(plan.spec.env.get("LOOMFOX_SESSION").map(String::as_str), Some("/tmp/s.jsonl"));
        assert_eq!(plan.spec.env.get("CLAUDE_X").map(String::as_str), Some("1"));
        let context = Context {
            task: Some("3".into()),
            fox: Some("ren".into()),
            session_path: Some(session),
            ..Default::default()
        };
        let meta = meta(&plan, &context);
        assert_eq!(meta["launch"], "claude");
        assert_eq!(meta["task"], "3");
        assert_eq!(meta["session"], "/tmp/s.jsonl");
    }

    /// `spec` with nothing that makes [`loomfox_core::worker::session_args`] read the real home
    /// (outside its own crate's tests it reads your Claude Code settings and skills): another
    /// id (no bundled skills are looked up), and Claude Code's capabilities but `clean_settings`
    /// (none of your settings carried). Its hooks, and everything else it is given, stay.
    pub(crate) fn never_home(mut spec: AgentSpec) -> AgentSpec {
        static CLAUDE: Caps = Caps { clean_settings: false, ..loomfox_core::agents::CLAUDE };
        if spec.caps.clean_settings {
            spec.caps = &CLAUDE;
        }
        spec.id = format!("test-{}", spec.id);
        spec
    }

    /// A bot whose tab opens (the app) or whose run starts (`loomfox agent launch`, a wake)
    /// gets its setup as they put it on ([`loomfox_core::worker::SessionSetup::put_on`]), then
    /// [`plan`]: on Ollama, Claude Code has Ollama's environment in the process and in its one
    /// `--settings` (with Loomfox's hooks), Codex Loomfox's provider for the host and the tag; on the cloud, neither.
    #[test]
    fn a_bot_launched_on_ollama_starts_with_its_provider() {
        use loomfox_core::ollama::{DEFAULT_HOST, RunsOn};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("globes/g/companies/acme");
        std::fs::create_dir_all(company.join("foxes")).unwrap();
        let new = loomfox_core::fox::NewFox { name: "fern".into(), role: "dev".into(), model: "qwen3:8b".into(), ..Default::default() };
        loomfox_core::fox::create_fox(&company, &new).unwrap();
        let session = dir.path().join("s.jsonl");
        let launched = |agent: &str| {
            let mut spec = never_home(loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == agent).unwrap());
            let mut setup = loomfox_core::worker::session_args(&company, "fern", &spec.id, spec.caps, &dir.path().join("sessions"), None).unwrap();
            setup.put_on(&mut spec.args, &mut spec.env);
            let argv = agent_argv(&spec, Some(&session));
            (plan(Some(&spec), dir.path().to_path_buf(), HashMap::new(), Some(&session)), argv)
        };
        let (cloud, argv) = launched("claude");
        assert!(!cloud.spec.env.contains_key("ANTHROPIC_BASE_URL") && !argv.iter().any(|arg| arg.contains("ANTHROPIC")), "{argv:?}");

        loomfox_core::worker::set_runs_on(&company, "fern", RunsOn::Ollama).unwrap();
        for agent in ["claude", "claude-teams"] {
            let (ollama, argv) = launched(agent);
            assert_eq!(ollama.spec.env["ANTHROPIC_BASE_URL"], DEFAULT_HOST);
            assert_eq!(ollama.spec.env["ANTHROPIC_AUTH_TOKEN"], "ollama");
            assert_eq!(ollama.spec.env["ANTHROPIC_API_KEY"], "");
            assert_eq!(ollama.spec.env["CLAUDE_CODE_SUBAGENT_MODEL"], "qwen3:8b");
            assert!(argv.windows(2).any(|w| w == ["--model", "qwen3:8b"]), "{argv:?}");
            assert_eq!(argv.iter().filter(|arg| *arg == "--settings").count(), 1, "{argv:?}");
            let at = argv.iter().position(|arg| arg == "--settings").unwrap();
            let settings: Value = serde_json::from_str(&argv[at + 1]).unwrap();
            assert_eq!(settings["env"]["ANTHROPIC_BASE_URL"], DEFAULT_HOST, "{settings}");
            assert_eq!(settings["env"]["ANTHROPIC_API_KEY"], "");
            assert!(settings["hooks"].is_object(), "Loomfox's hooks are in the same --settings: {settings}");
        }
        let (codex, argv) = launched("codex");
        assert!(!codex.spec.env.contains_key("ANTHROPIC_BASE_URL"));
        let codex_args = loomfox_core::ollama::args(&loomfox_core::agents::CODEX, &loomfox_core::ollama::Run { host: DEFAULT_HOST.into(), model: "qwen3:8b".into() });
        assert!(argv.windows(codex_args.len()).any(|w| w == codex_args.as_slice()) && !argv.iter().any(|arg| arg == "--oss"), "{argv:?}");
    }
}
