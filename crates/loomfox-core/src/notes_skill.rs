//! Your own skills, run from your notes: a note that starts with `/name` runs the skill `name`
//! from your own skills folder (`globes/{account}/skills/`, links included) on this machine,
//! once, with your agent, and its answer is kept under the note.
//!
//! The run is a one-shot call like Generate worker's ([`crate::hire::run`]): in a fresh empty
//! folder of its own (deleted after), no hooks, no MCP servers, no settings files at all,
//! nothing asked of you, ended past a timeout. Workers write in the company folder (posts, mail,
//! memory, tasks), so what a skill reads there may try to steer it: it gets the folder only to
//! read, through Claude Code's [`READ_TOOLS`] each allowed for paths under the company and
//! refused anywhere else. An agent whose read-only mode can't be held to one folder (Codex's
//! sandbox; [`crate::agents::Caps::read_only_run`]) runs no skills yet ([`CANT_READ_ONLY`]). The answer only lands in your notes; a skill that wants
//! something changed says so and you act on it. It never starts a worker's run and never sends
//! mail.

use std::path::Path;
use std::time::Duration;

use crate::channel::{self, Post};
use crate::skills::{LevelSkill, level_skills};

/// The most of a skill's answer that is kept; past it the answer ends with [`CUT`].
pub const OUTPUT_CAP: usize = 16 * 1024;
pub const CUT: &str = "\n…cut";

/// The only tools a skill run gets from Claude Code: it can read the company, never change it.
pub const READ_TOOLS: [&str; 3] = ["Read", "Grep", "Glob"];

/// Why a note naming a skill stays a plain note when your agent can't be held to reading one
/// folder ([`crate::agents::Caps::read_only_run`]).
pub const CANT_READ_ONLY: &str = "Skills in notes need an agent that can be held to reading the company's folder";

/// A skill run's only settings: no hooks, and nothing allowed, no extra folders and no mode
/// beyond what its flags give. No settings file is loaded, so nobody's allow rules widen it.
pub const SETTINGS: &str =
    r#"{"disableAllHooks":true,"permissions":{"allow":[],"deny":[],"additionalDirectories":[],"defaultMode":"dontAsk"}}"#;

/// Who a skill's answer is by, in your notes: `skill:<name>`.
pub const BY: &str = "skill:";

/// `/name rest` at the start of `text`: the skill's name and what follows it.
pub fn parse(text: &str) -> Option<(&str, &str)> {
    let rest = text.trim_start().strip_prefix('/')?;
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let name = &rest[..end];
    let valid = !name.is_empty()
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'));
    valid.then(|| (name, rest[end..].trim()))
}

/// Your skills: those in `globe/skills/` that can be read (a broken link is left out).
pub fn yours(globe: &Path) -> Vec<LevelSkill> {
    level_skills(globe).into_iter().filter(|skill| !skill.broken && skill.path.is_file()).collect()
}

/// The one-shot arguments, before the prompt on stdin, for a run that may read `company` (its
/// canonical path) and nothing else: Claude Code's, the one agent whose
/// [`crate::agents::Caps::read_only_run`] holds. It answers in JSON, so its cost can be read.
/// Any other agent is refused with [`CANT_READ_ONLY`].
pub fn args(caps: &crate::agents::Caps, skill: &str, company: &Path) -> Result<Vec<String>, String> {
    if !(caps.read_only_run && caps.one_shot == crate::agents::OneShot::Claude) {
        return Err(CANT_READ_ONLY.into());
    }
    const NO_PATH: &str = "The company's folder has no usable path.";
    let rule = crate::platform::claude_rule_root(company).ok_or(NO_PATH)?;
    let company = crate::platform::plain_absolute(company).ok_or(NO_PATH)?;
    let mut args: Vec<String> =
        // Not saved as a Claude Code session: these calls stay out of the user's history.
        ["-p", "--no-session-persistence", "--output-format", "json", "--permission-mode", "dontAsk", "--strict-mcp-config", "--setting-sources", ""]
            .map(String::from)
            .to_vec();
    // --tools takes every other tool away; each allowed one reads only under the company (a
    // rule's `//` is the filesystem's root, on Windows `//c/…` for `C:\…`); dontAsk refuses
    // whatever no rule allows.
    args.extend(["--tools".to_string(), READ_TOOLS.join(",")]);
    args.push("--allowedTools".into());
    args.extend(READ_TOOLS.map(|tool| format!("{tool}({rule}/**)")));
    args.extend(["--add-dir".to_string(), company.to_string()]);
    args.extend(["--settings".to_string(), SETTINGS.to_string()]);
    args.extend(["--append-system-prompt".to_string(), skill.to_string()]);
    Ok(args)
}

/// Asks for `model` with the agent's model flag when one is set; with none the agent's own
/// default runs.
pub fn with_model(args: &mut Vec<String>, caps: &crate::agents::Caps, model: &str) {
    if let Some(flag) = caps.model_flag
        && !model.trim().is_empty()
    {
        args.extend([flag.to_string(), model.trim().to_string()]);
    }
}

/// What the agent is asked; the skill's instructions go in as its system prompt. The company
/// folder isn't where it runs, so it is told where to read.
pub fn prompt(company: &Path, rest: &str) -> String {
    let ask = if rest.is_empty() { "Run this skill." } else { rest };
    format!("The company's folder is {} (you may only read there).\n\n{ask}", company.display())
}

/// The answer and its cost from what the agent printed. Claude Code's JSON gives both (an
/// error result is an error); anything else is the answer as text.
pub fn read_reply(caps: &crate::agents::Caps, out: &str) -> Result<(String, Option<u64>), String> {
    if caps.one_shot == crate::agents::OneShot::Claude
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(out.trim())
    {
        let text = json["result"].as_str().unwrap_or_default().trim().to_string();
        if json["is_error"].as_bool() == Some(true) {
            let why = if text.is_empty() { "the agent stopped" } else { text.lines().next().unwrap_or_default() };
            return Err(why.chars().take(160).collect());
        }
        let usd = json["total_cost_usd"].as_f64().filter(|usd| usd.is_finite() && *usd >= 0.0);
        return Ok((text, usd.map(|usd| (usd * 1_000_000.0).round() as u64)));
    }
    Ok((out.trim().to_string(), None))
}

/// `text` cut to [`OUTPUT_CAP`] bytes at a character boundary, with [`CUT`] when it was longer.
pub fn cap(text: &str) -> String {
    if text.len() <= OUTPUT_CAP {
        return text.to_string();
    }
    let mut end = OUTPUT_CAP;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{CUT}", &text[..end])
}

/// How the agent is reached: what it can do, the program and the PATH to run it with.
pub struct Agent<'a> {
    pub caps: &'a crate::agents::Caps,
    pub program: &'a Path,
    pub path: &'a str,
    /// The model to ask for (`--model`), or empty for the agent's own default.
    pub model: &'a str,
    /// A bot's run on Ollama ([`crate::ollama::run_for`]): its tag in place of `model`, and
    /// Ollama's environment. None for yours, or a bot on the cloud.
    pub ollama: Option<&'a crate::ollama::Run>,
}

impl Agent<'_> {
    /// Puts its model on `args` (made by [`args`]), and for a bot on Ollama its environment in
    /// the one `--settings` too; returns what the process is given besides.
    pub fn put_model_on(&self, args: &mut Vec<String>) -> Result<Vec<(String, String)>, String> {
        let Some(run) = self.ollama.filter(|_| self.caps.ollama != crate::agents::Ollama::None) else {
            with_model(args, self.caps, self.model);
            return Ok(Vec::new());
        };
        args.extend(crate::ollama::provider_args(self.caps, run));
        with_model(args, self.caps, &run.model);
        if let Some(env) = crate::ollama::settings_env(self.caps, run) {
            let at = args.iter().position(|arg| arg == "--settings").ok_or("no --settings to put Ollama's environment in")?;
            let mut settings: serde_json::Value = serde_json::from_str(&args[at + 1]).map_err(|error| error.to_string())?;
            settings["env"] = env;
            args[at + 1] = settings.to_string();
        }
        Ok(crate::ollama::env(self.caps, run))
    }
}

/// Runs the skill `note` names in a fresh folder under `scratch`, reading `company`, and keeps
/// its answer under the note in your notes. The skill must be one of [`yours`] in `globe`.
pub fn run(company: &Path, globe: &Path, note: &Post, agent: &Agent, scratch: &Path, timeout: Duration) -> Result<Post, String> {
    let (name, rest) = parse(&note.text).ok_or("This note doesn't start with a skill.")?;
    let skill = yours(globe).into_iter().find(|skill| skill.name == name).ok_or_else(|| format!("No skill named /{name}"))?;
    let body = std::fs::read_to_string(&skill.path).map_err(|error| format!("/{name}: {error}"))?;
    let canonical = crate::platform::real_path(company).map_err(|error| format!("{}: {error}", company.display()))?;
    let mut args = args(agent.caps, &body, &canonical)?;
    let env = agent.put_model_on(&mut args)?;
    let out = crate::hire::run_with(agent.program, &args, &prompt(&canonical, rest), agent.path, &env, scratch, timeout)?;
    let (text, usd_micros) = read_reply(agent.caps, &out)?;
    if text.is_empty() {
        return Err("it gave no answer".into());
    }
    let answer = Post {
        id: format!("{}-{name}", note.id),
        ts: crate::time::rfc3339(std::time::SystemTime::now()),
        by: format!("{BY}{name}"),
        by_name: format!("/{name}"),
        text: cap(&text),
        thread: Some(note.id.clone()),
        mentions: Vec::new(),
        usd_micros,
        lead: None,
        to_all: false,
        claimed_by: None,
        also_in_channel: false,
        choices: Vec::new(),
        run: None,
        skills: None,
        needs_ok: None,
        origin: None,
        made_from: None,
        not_woken: None,
    };
    channel::append_to(&channel::notes(company), &answer)?;
    Ok(answer)
}

// The stand-in agents are shell scripts.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn skill(globe: &Path, name: &str, description: &str) {
        let dir = globe.join("skills").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\ndescription: {description}\n---\nSum up the week.\n")).unwrap();
    }

    /// A stand-in `claude`: records its folder and arguments, then prints `reply`.
    fn stub(dir: &Path, reply: &str, code: i32) -> std::path::PathBuf {
        let program = dir.join("claude");
        std::fs::write(
            &program,
            format!("#!/bin/sh\npwd > \"$0.cwd\"\nprintf '%s\\n' \"$@\" > \"$0.args\"\ncat > \"$0.stdin\"\nprintf '%s' '{reply}'\necho 'not signed in' >&2\nexit {code}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    #[test]
    fn a_slash_names_a_skill_only_at_the_start() {
        assert_eq!(parse("/summarize-week last 7 days"), Some(("summarize-week", "last 7 days")));
        assert_eq!(parse("  /remind"), Some(("remind", "")));
        assert_eq!(parse("see /remind"), None);
        assert_eq!(parse("/Remind"), None);
        assert_eq!(parse("/"), None);
        assert_eq!(cap(&"é".repeat(OUTPUT_CAP)).len(), OUTPUT_CAP + CUT.len());
        assert!(cap(&"x".repeat(OUTPUT_CAP + 1)).ends_with(CUT));
        assert_eq!(cap("short"), "short");
    }

    #[test]
    fn a_skill_can_only_read_in_the_company() {
        const WRITES: [&str; 8] = ["Bash", "Write", "Edit", "MultiEdit", "NotebookEdit", "WebFetch", "WebSearch", "mcp__"];
        // Claude Code matches a Windows path in POSIX form: `C:\home` as `/c/home`.
        let (company, root) = if cfg!(windows) {
            (r"C:\home\me\loomfox\globes\me\companies\co", "//c/home/me/loomfox/globes/me/companies/co")
        } else {
            ("/home/me/loomfox/globes/me/companies/co", "//home/me/loomfox/globes/me/companies/co")
        };
        let company = Path::new(company);
        {
            let args = args(&crate::agents::CLAUDE, "skill", company).unwrap();
            let after = |flag: &str| args.iter().position(|word| word == flag).map(|at| args[at + 1].as_str());
            assert_eq!(after("--tools"), Some("Read,Grep,Glob"));
            assert_eq!(after("--permission-mode"), Some("dontAsk"));
            // No settings file loads: the user's own allow rules can't widen a run.
            assert_eq!(after("--setting-sources"), Some(""));
            assert!(!args.iter().any(|word| word == "user" || word == "project" || word == "local"), "{args:?}");
            let settings: serde_json::Value = serde_json::from_str(after("--settings").unwrap()).unwrap();
            assert_eq!(settings["disableAllHooks"], true);
            for list in ["allow", "deny", "additionalDirectories"] {
                assert_eq!(settings["permissions"][list], serde_json::json!([]), "{list}");
            }
            assert_eq!(settings["permissions"]["defaultMode"], "dontAsk");
            assert_eq!(after("--add-dir"), Some(company.to_str().unwrap()));
            assert!(args.iter().any(|word| word == "--strict-mcp-config"));
            // Every allowed tool reads only under the company: no bare Read, Grep or Glob.
            let at = args.iter().position(|word| word == "--allowedTools").unwrap();
            let allowed: Vec<&str> = args[at + 1..].iter().take_while(|word| !word.starts_with("--")).map(String::as_str).collect();
            assert_eq!(allowed, READ_TOOLS.map(|tool| format!("{tool}({root}/**)")));
            assert!(!args.iter().any(|word| READ_TOOLS.contains(&word.as_str())), "{args:?}");
            for word in &args[..args.len() - 1] {
                assert!(!WRITES.iter().any(|tool| word.contains(tool)), "{word}");
                assert!(!word.contains("bypassPermissions") && !word.contains("dangerously"), "{word}");
            }
        }
        // Codex's read-only sandbox reads the whole disk, so it runs no skills yet.
        assert_eq!(args(&crate::agents::CODEX, "skill", company).unwrap_err(), CANT_READ_ONLY);
        assert!(args(&crate::agents::CLAUDE, "skill", Path::new("co")).is_err(), "only an absolute path");
    }

    #[test]
    fn a_skill_runs_once_in_a_folder_of_its_own_and_its_answer_is_kept_under_the_note() {
        let tmp = tempfile::tempdir().unwrap();
        let (company, globe, bin, scratch) = (tmp.path().join("co"), tmp.path().join("globe"), tmp.path().join("bin"), tmp.path().join("scratch"));
        for dir in [&company, &bin] {
            std::fs::create_dir_all(dir).unwrap();
        }
        skill(&globe, "summarize-week", "what happened across the company");
        assert_eq!(yours(&globe).iter().map(|skill| skill.description.clone().unwrap_or_default()).collect::<Vec<_>>(), ["what happened across the company"]);
        let program = stub(&bin, r#"{"type":"result","is_error":false,"result":"Gift cards shipped.","total_cost_usd":0.04}"#, 0);
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        let company_view = crate::Company::open(&company).unwrap();
        let note = channel::note_to_self(&company_view, "/summarize-week since Monday", &[]).unwrap().post;
        let agent = Agent { caps: &crate::agents::CLAUDE, program: &program, path: "/usr/bin:/bin", model: "", ollama: None };
        let answer = run(&company, &globe, &note, &agent, &scratch, Duration::from_secs(10)).unwrap();
        assert_eq!((answer.text.as_str(), answer.usd_micros, answer.thread.as_deref()), ("Gift cards shipped.", Some(40_000), Some(note.id.as_str())));
        assert_eq!(answer.by, "skill:summarize-week");
        // It ran in an empty folder of its own under scratch, never the company's, and that
        // folder is gone; it was given the company only to read.
        let cwd = std::path::PathBuf::from(std::fs::read_to_string(bin.join("claude.cwd")).unwrap().trim());
        let (canonical, scratch) = (crate::platform::real_path(&company).unwrap(), crate::platform::real_path(&scratch).unwrap());
        assert!(cwd.starts_with(&scratch) && cwd != scratch && !cwd.starts_with(&canonical), "{}", cwd.display());
        assert!(!cwd.exists() && std::fs::read_dir(&scratch).unwrap().next().is_none());
        let args = std::fs::read_to_string(bin.join("claude.args")).unwrap();
        let scoped = format!("--allowedTools\nRead({0}/**)\nGrep({0}/**)\nGlob({0}/**)\n", crate::platform::claude_rule_root(&canonical).unwrap());
        assert!(args.contains(&scoped) && args.contains("--setting-sources\n\n") && args.contains("dontAsk") && args.contains("Sum up the week."), "{args}");
        let stdin = std::fs::read_to_string(bin.join("claude.stdin")).unwrap();
        assert!(stdin.ends_with("since Monday") && stdin.contains(&canonical.display().to_string()), "{stdin}");
        assert_eq!(channel::posts(&channel::notes(&company)).len(), 2);
        // Nothing else happened: no mail, no runs.
        assert!(!company.join("mail").exists() && !company.join("projects").exists());
    }

    #[test]
    fn an_unknown_skill_or_a_failed_run_keeps_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let (company, globe, bin, scratch) = (tmp.path().join("co"), tmp.path().join("globe"), tmp.path().join("bin"), tmp.path().join("scratch"));
        for dir in [&company, &bin] {
            std::fs::create_dir_all(dir).unwrap();
        }
        skill(&globe, "remind", "bring this note back later");
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        let company_view = crate::Company::open(&company).unwrap();
        let program = stub(&bin, "", 1);
        let agent = Agent { caps: &crate::agents::CLAUDE, program: &program, path: "/usr/bin:/bin", model: "", ollama: None };
        let unknown = channel::note_to_self(&company_view, "/nope hi", &[]).unwrap().post;
        assert_eq!(run(&company, &globe, &unknown, &agent, &scratch, Duration::from_secs(10)).unwrap_err(), "No skill named /nope");
        let failing = channel::note_to_self(&company_view, "/remind", &[]).unwrap().post;
        let error = run(&company, &globe, &failing, &agent, &scratch, Duration::from_secs(10)).unwrap_err();
        assert!(error.contains("signed in"), "{error}");
        let refused = stub(&bin, r#"{"is_error":true,"result":"Credit balance is too low"}"#, 0);
        let agent = Agent { caps: &crate::agents::CLAUDE, program: &refused, path: "/usr/bin:/bin", model: "", ollama: None };
        assert_eq!(run(&company, &globe, &failing, &agent, &scratch, Duration::from_secs(10)).unwrap_err(), "Credit balance is too low");
        assert_eq!(channel::posts(&channel::notes(&company)).len(), 2, "only the two notes");
        assert!(args(&crate::agents::GEMINI, "x", &company).is_err());
        // Codex is refused before it runs: no note kept, nothing started.
        let codex = Agent { caps: &crate::agents::CODEX, program: &program, path: "/usr/bin:/bin", model: "", ollama: None };
        std::fs::remove_file(bin.join("claude.args")).ok();
        assert_eq!(run(&company, &globe, &failing, &codex, &scratch, Duration::from_secs(10)).unwrap_err(), CANT_READ_ONLY);
        assert!(!bin.join("claude.args").exists());
    }
}
