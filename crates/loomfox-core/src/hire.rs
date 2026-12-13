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

/// How the call is made: an agent's one-shot arguments, before its prompt (sent on stdin).
/// `system`: instructions to run with (the CEO's). An agent with no one-shot mode
/// ([`crate::agents::Caps::one_shot`]) can't be asked.
pub fn one_shot_args(caps: &crate::agents::Caps, model: &str, system: &str) -> Result<Vec<String>, String> {
    one_shot_args_reading(caps, model, system, None)
}

/// [`one_shot_args`] that may also open the files under `reading` (a DM's attachments folder):
/// Claude Code gets its Read tool and nothing else, allowed for that folder only, the rest
/// refused (`dontAsk`), so no write, no shell and no search. Codex already runs in its read-only
/// sandbox, which lets it read them and write nothing. Pass [`crate::platform::safe_read_grant`]'s
/// answer; a path with glob characters is refused.
pub fn one_shot_args_reading(caps: &crate::agents::Caps, model: &str, system: &str, reading: Option<&std::path::Path>) -> Result<Vec<String>, String> {
    use crate::agents::OneShot;
    // Defence in depth: callers hand over [`crate::platform::safe_read_grant`]'s answer.
    if let Some(dir) = reading.filter(|dir| crate::platform::has_glob_chars(dir)) {
        return Err(format!("{} can't be shared: its path has characters a permission rule would read as a pattern.", dir.display()));
    }
    let mut args: Vec<String> = Vec::new();
    match caps.one_shot {
        OneShot::Claude => {
            // Not saved as a Claude Code session: one-shot calls stay out of the user's history.
            args.extend(
                ["-p", "--no-session-persistence", "--output-format", "text"].map(String::from),
            );
            match reading.and_then(|dir| dir.to_str()).filter(|dir| dir.starts_with('/')) {
                // A rule's leading `//` is the filesystem's root; the folder is added so it is in reach.
                Some(dir) => args.extend(
                    ["--tools", "Read", "--allowedTools", &format!("Read(/{dir}/**)"), "--add-dir", dir].map(String::from),
                ),
                None => args.extend(["--tools", ""].map(String::from)),
            }
            args.extend(["--permission-mode", "dontAsk", "--strict-mcp-config"].map(String::from));
            args.extend(["--settings".to_string(), r#"{"disableAllHooks":true}"#.to_string()]);
            if !model.is_empty() {
                args.extend(["--model".to_string(), model.to_string()]);
            }
            if !system.trim().is_empty() {
                args.extend(["--append-system-prompt".to_string(), system.trim().to_string()]);
            }
        },
        OneShot::Codex => {
            // The user's ~/.codex/config.toml (hooks, MCP servers, default model) stays out; the
            // login still comes from CODEX_HOME. The model is the worker's or Codex's own default.
            args.extend(
                ["exec", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config", "-s", "read-only"].map(String::from),
            );
            if !model.is_empty() {
                args.extend(["--model".to_string(), model.to_string()]);
            }
            // Its sandbox reads the files' text; pictures it sees only when handed over as images.
            for image in reading.map(images_in).unwrap_or_default() {
                args.push(format!("--image={}", image.display()));
            }
        },
        OneShot::Gemini => {
            // Plan mode is its read-only mode; the scratch folder it runs in is trusted for this
            // call only. The files' folder is added to its workspace so it may read them.
            args.extend(["--approval-mode", "plan", "--skip-trust", "--output-format", "text"].map(String::from));
            if !model.is_empty() {
                args.extend(["-m".to_string(), model.to_string()]);
            }
            if let Some(dir) = reading.and_then(|dir| dir.to_str()) {
                args.extend(["--include-directories".to_string(), dir.to_string()]);
            }
        },
        OneShot::Cursor => {
            // Ask mode is read-only Q&A, in its sandbox. Its workspace is the files' private
            // copy folder when there is one (it has no flag to add a second folder).
            args.extend(["-p", "--output-format", "text", "--mode", "ask", "--sandbox", "enabled"].map(String::from));
            if !model.is_empty() {
                args.extend(["--model".to_string(), model.to_string()]);
            }
            if let Some(dir) = reading.and_then(|dir| dir.to_str()) {
                args.extend(["--workspace".to_string(), dir.to_string()]);
            }
        },
        OneShot::Grok => {
            // Plan permission mode makes no edits; no web and no subagents in a one-shot answer.
            args.extend(["--permission-mode", "plan", "--output-format", "plain", "--disable-web-search", "--no-subagents"].map(String::from));
            if !model.is_empty() {
                args.extend(["-m".to_string(), model.to_string()]);
            }
            if !system.trim().is_empty() {
                args.extend(["--rules".to_string(), system.trim().to_string()]);
            }
            if let Some(dir) = reading.and_then(|dir| dir.to_str()) {
                args.extend(["--add-dir".to_string(), dir.to_string()]);
            }
        },
        OneShot::None => return Err(CANT_GENERATE.into()),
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

/// Where the prompt goes: what to add to `args`, and what to send on stdin. Claude Code and
/// Codex read it on stdin; Gemini CLI, Grok and Cursor Agent take it on their command line
/// (`--prompt=`, `--single=`, after `--`), so a prompt starting with `-` is never a flag.
pub fn place_prompt(caps: &crate::agents::Caps, args: &mut Vec<String>, prompt: String) -> String {
    use crate::agents::OneShot;
    match caps.one_shot {
        OneShot::Gemini => args.push(format!("--prompt={prompt}")),
        OneShot::Grok => args.push(format!("--single={prompt}")),
        OneShot::Cursor => args.extend(["--".to_string(), prompt]),
        OneShot::Claude | OneShot::Codex | OneShot::None => return prompt,
    }
    String::new()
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

/// Why an agent's one-shot call can't open `file` sent with a message (None: it can). Grok and
/// Cursor Agent read text files but take no pictures on their command line (only Codex has
/// `--image`; Claude Code and Gemini CLI read pictures with their own Read tools).
pub fn cant_read(caps: &crate::agents::Caps, file: &Path) -> Option<&'static str> {
    use crate::agents::OneShot;
    match caps.one_shot {
        OneShot::Grok | OneShot::Cursor if is_picture(file) => Some("can't see pictures yet"),
        OneShot::None => Some("can't answer here"),
        _ => None,
    }
}

/// The prompt as sent: an agent whose one-shot mode has no flag for extra instructions (Codex,
/// Gemini CLI, Cursor Agent) gets the CEO's first.
pub fn full_prompt(caps: &crate::agents::Caps, system: &str, prompt: &str) -> String {
    match (caps.one_shot, system.trim()) {
        (crate::agents::OneShot::Claude | crate::agents::OneShot::Grok, _) | (_, "") => prompt.to_string(),
        (_, system) => format!("<instructions>\n{system}\n</instructions>\n\n{prompt}"),
    }
}

/// Runs `program` with `args`, `prompt` on stdin, `path` as its PATH, in a fresh empty folder
/// under `scratch`. Returns what it printed, or a plain error; past `timeout` it is ended with
/// everything it started.
pub fn run(program: &Path, args: &[String], prompt: &str, path: &str, scratch: &Path, timeout: Duration) -> Result<String, String> {
    std::fs::create_dir_all(scratch).map_err(|error| format!("{}: {error}", scratch.display()))?;
    let cwd = tempfile::Builder::new().prefix("hire-").tempdir_in(scratch).map_err(|error| error.to_string())?;
    run_in(program, args, prompt, path, cwd.path(), timeout)
}

/// [`run`], in `cwd` itself.
fn run_in(program: &Path, args: &[String], prompt: &str, path: &str, cwd: &Path, timeout: Duration) -> Result<String, String> {
    let agent = program.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
    let mut command = crate::platform::command(program);
    command
        .args(args)
        .current_dir(cwd)
        .env("PATH", path)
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
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() > timeout => {
                crate::platform::kill_group(child.id());
                let _ = child.wait();
                return Err(format!("{agent} took longer than {}s. Try again.", timeout.as_secs()));
            },
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => return Err(error.to_string()),
        }
    };
    let text = reader.join().unwrap_or_default();
    let errors = errors.join().unwrap_or_default();
    if !status.success() {
        if signed_out(&errors) || signed_out(&text) {
            return Err(signed_out_line(&agent));
        }
        let why = errors.lines().chain(text.lines()).map(str::trim).find(|line| !line.is_empty()).unwrap_or("no reason given");
        return Err(format!("{agent} stopped without an answer ({why}). Check it's signed in, then try again."));
    }
    Ok(text)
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

    /// An agent with no login (stubs print what Claude Code and Codex do) is named with the way
    /// to sign in; another failure keeps its own reason.
    #[cfg(unix)]
    #[test]
    fn a_signed_out_agent_says_how_to_sign_in() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let stub = |name: &str, script: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let path = format!("{}:/usr/bin:/bin", dir.path().display());
        let scratch = dir.path().join("scratch");
        let timeout = Duration::from_secs(10);
        let codex = stub("codex", "echo 'ERROR: unexpected status 401 Unauthorized: Please run `codex login`' >&2; exit 1");
        let error = run(&codex, &[], "hi", &path, &scratch, timeout).unwrap_err();
        assert_eq!(error, "Codex isn't signed in. Run `codex login` in Terminal, then Try again.");
        assert!(is_signed_out(&error));
        let claude = stub("claude", "echo 'Not logged in · Please run /login'; exit 1");
        let error = run(&claude, &[], "hi", &path, &scratch, timeout).unwrap_err();
        assert_eq!(error, "Claude Code isn't signed in. Run `claude` in Terminal and sign in with /login, then Try again.");
        let broken = stub("codex", "echo 'model not found' >&2; exit 1");
        let error = run(&broken, &[], "hi", &path, &scratch, timeout).unwrap_err();
        assert!(error.contains("model not found") && !is_signed_out(&error), "{error}");
    }

    /// Gemini CLI, Cursor Agent and Grok answer one-shot calls held to reading (their own
    /// `--help`: plan / ask / plan modes), with the prompt on the command line, never a flag.
    #[test]
    fn gemini_cursor_and_grok_answer_read_only() {
        use crate::agents::{CURSOR, GEMINI, GROK};
        let dir = tempfile::tempdir().unwrap();
        let files = crate::platform::real_path(dir.path()).unwrap();
        std::fs::write(files.join("shot.png"), b"png").unwrap();
        std::fs::write(files.join("notes.txt"), b"hi").unwrap();

        let mut gemini = one_shot_args_reading(&GEMINI, "gemini-2.5-pro", "Be Mira.", Some(&files)).unwrap();
        assert!(gemini.windows(2).any(|w| w == ["--approval-mode", "plan"]), "{gemini:?}");
        assert!(gemini.windows(2).any(|w| w == ["-m", "gemini-2.5-pro"]));
        assert!(gemini.windows(2).any(|w| w[0] == "--include-directories" && Path::new(&w[1]) == files));
        assert!(!gemini.iter().any(|arg| arg == "--yolo" || arg.starts_with("--approval-mode=yolo")));
        let stdin = place_prompt(&GEMINI, &mut gemini, "-rf all".into());
        assert_eq!((gemini.last().unwrap().as_str(), stdin.as_str()), ("--prompt=-rf all", ""));
        assert!(full_prompt(&GEMINI, "Be Mira.", "hi").starts_with("<instructions>\nBe Mira."));

        let mut cursor = one_shot_args_reading(&CURSOR, "sonnet-4", "", Some(&files)).unwrap();
        assert!(cursor.windows(2).any(|w| w == ["--mode", "ask"]) && cursor.contains(&"-p".to_string()), "{cursor:?}");
        assert!(cursor.windows(2).any(|w| w[0] == "--workspace" && Path::new(&w[1]) == files));
        assert!(!cursor.iter().any(|arg| arg == "--force" || arg == "-f"));
        place_prompt(&CURSOR, &mut cursor, "--force".into());
        assert_eq!(cursor[cursor.len() - 2..], ["--", "--force"]);

        let mut grok = one_shot_args_reading(&GROK, "", "Be Mira.", Some(&files)).unwrap();
        assert!(grok.windows(2).any(|w| w == ["--permission-mode", "plan"]), "{grok:?}");
        assert!(grok.windows(2).any(|w| w == ["--rules", "Be Mira."]));
        assert!(grok.windows(2).any(|w| w[0] == "--add-dir" && Path::new(&w[1]) == files));
        assert!(!grok.iter().any(|arg| arg == "--always-approve"));
        place_prompt(&GROK, &mut grok, "hi".into());
        assert_eq!(grok.last().unwrap(), "--single=hi");
        assert_eq!(full_prompt(&GROK, "Be Mira.", "hi"), "hi", "its --rules carry the soul");

        // Codex is handed the pictures as images; Claude Code and Codex read the prompt on stdin.
        let codex = one_shot_args_reading(&crate::agents::CODEX, "", "", Some(&files)).unwrap();
        assert!(codex.contains(&format!("--image={}", files.join("shot.png").display())), "{codex:?}");
        assert!(!codex.iter().any(|arg| arg.contains("notes.txt")));
        let mut claude = one_shot_args(&crate::agents::CLAUDE, "", "").unwrap();
        assert_eq!(place_prompt(&crate::agents::CLAUDE, &mut claude, "hi".into()), "hi");
    }

    /// Which attached files an agent can't open, in words for its chip.
    #[test]
    fn each_agent_says_which_files_it_cant_open() {
        use crate::agents::{CLAUDE, CODEX, CURSOR, GEMINI, GROK};
        let (picture, text) = (Path::new("/f/shot.PNG"), Path::new("/f/notes.txt"));
        for caps in [&CLAUDE, &CODEX, &GEMINI] {
            assert_eq!((cant_read(caps, picture), cant_read(caps, text)), (None, None));
        }
        assert_eq!(cant_read(&GROK, picture), Some("can't see pictures yet"));
        assert_eq!(cant_read(&GROK, text), None);
        assert_eq!((cant_read(&CURSOR, picture), cant_read(&CURSOR, text)), (Some("can't see pictures yet"), None));
    }

    /// Stub agents (no real ones): the prompt reaches each on the command line, and the stub
    /// sees the read-only mode it was given.
    #[cfg(unix)]
    #[test]
    fn stub_gemini_cursor_and_grok_get_the_prompt() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path().join("scratch");
        for (caps, name, mode) in [(&crate::agents::GEMINI, "gemini", "plan"), (&crate::agents::CURSOR, "cursor-agent", "ask"), (&crate::agents::GROK, "grok", "plan")] {
            let stub = dir.path().join(name);
            std::fs::write(&stub, "#!/bin/sh\nfor a in \"$@\"; do echo \"[$a]\"; done\n").unwrap();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
            let mut args = one_shot_args_reading(caps, "", "", None).unwrap();
            let stdin = place_prompt(caps, &mut args, full_prompt(caps, "", "How is it going?"));
            let out = run(&stub, &args, &stdin, "/usr/bin:/bin", &scratch, Duration::from_secs(10)).unwrap();
            assert!(out.contains("How is it going?]") && out.contains(&format!("[{mode}]")), "{name}: {out}");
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
        let claude = one_shot_args(&crate::agents::CLAUDE, "sonnet", "Be brief.").unwrap();
        assert!(claude.windows(2).any(|w| w == ["--tools", ""]));
        assert_eq!(claude[..2], ["-p", "--no-session-persistence"]);
        assert!(claude.windows(2).any(|w| w == ["--model", "sonnet"]));
        assert!(claude.windows(2).any(|w| w == ["--append-system-prompt", "Be brief."]));
        let codex = one_shot_args(&crate::agents::CODEX, "", "Be brief.").unwrap();
        assert!(!codex.iter().any(|arg| arg.contains("Be brief.")));
        assert!(full_prompt(&crate::agents::CODEX, "Be brief.", "Go.").starts_with("<instructions>\nBe brief."));
        assert_eq!(full_prompt(&crate::agents::CLAUDE, "Be brief.", "Go."), "Go.");
        assert_eq!(codex[..6], ["exec", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config", "-s", "read-only"]);
        assert!(one_shot_args(&crate::agents::DEVIN, "", "").is_err());
    }

    #[test]
    fn a_call_with_files_may_read_that_folder_and_nothing_else() {
        let dir = std::path::Path::new("/co/direct/mira/files");
        let claude = one_shot_args_reading(&crate::agents::CLAUDE, "", "", Some(dir)).unwrap();
        let after = |flag: &str| claude.iter().position(|arg| arg == flag).map(|at| claude[at + 1].as_str());
        assert_eq!(after("--tools"), Some("Read"));
        assert_eq!(after("--allowedTools"), Some("Read(//co/direct/mira/files/**)"));
        assert_eq!(after("--add-dir"), Some("/co/direct/mira/files"));
        assert_eq!(after("--permission-mode"), Some("dontAsk"));
        assert!(!claude.iter().any(|arg| arg == "Bash" || arg == "Write" || arg == "Edit"));
        // With no files it is the no-tools call, as before.
        assert_eq!(one_shot_args_reading(&crate::agents::CLAUDE, "", "", None).unwrap(), one_shot_args(&crate::agents::CLAUDE, "", "").unwrap());
        // Codex's sandbox is read-only either way.
        let codex = one_shot_args_reading(&crate::agents::CODEX, "", "", Some(dir)).unwrap();
        assert!(codex.windows(2).any(|w| w == ["-s", "read-only"]));
    }

    #[test]
    fn a_folder_with_glob_characters_is_refused_and_no_folder_means_no_read_tool() {
        let odd = std::path::Path::new("/co/direct/mira/files/*");
        assert!(one_shot_args_reading(&crate::agents::CLAUDE, "", "", Some(odd)).is_err());
        let none = one_shot_args_reading(&crate::agents::CLAUDE, "", "", None).unwrap();
        let at = none.iter().position(|arg| arg == "--tools").unwrap();
        assert_eq!(none[at + 1], "");
        assert!(!none.iter().any(|arg| arg == "Read" || arg.starts_with("Read(") || arg == "--add-dir"));
    }

    /// A stand-in `claude` that records what it was started with: the DM call's real argv.
    #[cfg(unix)]
    #[test]
    fn the_run_a_dm_with_files_makes_is_started_with_read_for_their_folder_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (record, files) = (dir.path().join("argv"), dir.path().join("files"));
        std::fs::create_dir(&files).unwrap();
        let stub = dir.path().join("claude");
        std::fs::write(&stub, format!("#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\ncat > /dev/null\necho ok\n", record.display())).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let args = one_shot_args_reading(&crate::agents::CLAUDE, "", "", Some(&crate::platform::real_path(&files).unwrap())).unwrap();
        let out = run(&stub, &args, "hi", "/usr/bin:/bin", &dir.path().join("scratch"), Duration::from_secs(10)).unwrap();
        assert_eq!(out.trim(), "ok");
        let seen = std::fs::read_to_string(&record).unwrap();
        let real = crate::platform::real_path(&files).unwrap();
        let lines: Vec<&str> = seen.lines().collect();
        let after = |flag: &str| lines.iter().position(|line| *line == flag).map(|at| lines[at + 1].to_string());
        assert_eq!(after("--tools").as_deref(), Some("Read"));
        assert_eq!(after("--allowedTools"), Some(format!("Read(/{}/**)", real.display())));
        assert_eq!(after("--add-dir"), Some(real.display().to_string()));
        assert!(!lines.iter().any(|line| matches!(*line, "Bash" | "Write" | "Edit" | "Grep" | "Glob")));
    }

    #[test]
    fn effort_becomes_the_agents_own_flag_only_when_it_has_one() {
        assert_eq!(effort_args(&crate::agents::CLAUDE, "high"), ["--effort", "high"]);
        assert!(effort_args(&crate::agents::CODEX, "low").is_empty(), "Codex's levels aren't known");
        assert!(effort_args(&crate::agents::CLAUDE, "").is_empty());
        assert!(effort_args(&crate::agents::CLAUDE, "turbo").is_empty());
        assert!(effort_args(&crate::agents::GEMINI, "high").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_run_returns_its_output_or_a_plain_error() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("ok");
        std::fs::write(&ok, "#!/bin/sh\ncat\n").unwrap();
        let bad = dir.path().join("bad");
        std::fs::write(&bad, "#!/bin/sh\necho 'not signed in' >&2\nexit 1\n").unwrap();
        let slow = dir.path().join("slow");
        std::fs::write(&slow, "#!/bin/sh\nsleep 30\n").unwrap();
        for file in [&ok, &bad, &slow] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let scratch = dir.path().join("scratch");
        let path = "/usr/bin:/bin";
        assert_eq!(run(&ok, &[], "hello", path, &scratch, Duration::from_secs(5)).unwrap(), "hello");
        let error = run(&bad, &[], "", path, &scratch, Duration::from_secs(5)).unwrap_err();
        assert!(error.contains("signed in"), "{error}");
        let error = run(&slow, &[], "", path, &scratch, Duration::from_millis(300)).unwrap_err();
        assert!(error.contains("longer"), "{error}");
        assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0, "scratch folders are removed");
    }
}
