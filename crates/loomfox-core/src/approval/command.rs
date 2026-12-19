//! Command requests: a bot's agent asks to run something its settings say to ask about ("Nadia
//! wants to run git push"). Its permission hook files the request ([`ask_command`]) and waits on
//! the file; you answer in Needs you, the bell, a toast or a banner ([`answer_command`]); the hook
//! reads the answer ([`decision`]) and hands it to the agent. Nobody answers in time: the hook
//! denies it and says why ([`expire_command`]).
//!
//! Loomfox never answers for you: Allow once lets this one call run; Always allow also adds a
//! rule for that bot alone ([`crate::worker::allow_rule`]), never yours or another bot's.
//!
//! The item in the company folder is what Needs you shows; the agent can write that folder, so
//! nothing there decides. Your answer is also written to Loomfox's own state folder, bound to
//! the request's number, its session and a hash of the exact text you were shown
//! ([`private_decision`]), and only that is what the hook hands over. Always allow rules live
//! there too.

use std::path::Path;

use super::{AccessKind, AccessRequest, Approval, Kind, NewApproval, Status, create, list, update};
use crate::time;

/// The note on a command request you allowed once.
pub const ALLOWED_ONCE: &str = "Allowed once";
/// The note on a command request you allowed always (for this bot).
pub const ALWAYS_ALLOW: &str = "Always allow";
/// The note on a command request you denied.
pub const DENIED: &str = "Denied";
/// The start of the note on a command request nobody answered in time.
pub const TIMED_OUT: &str = "No answer in";
/// The note on a command request its agent stopped waiting on (its turn ended).
pub const GONE: &str = "The agent stopped waiting for this.";

/// The most a request may hold for you to read; a longer call is denied without asking.
pub const MAX_TARGET: usize = 64 * 1024;

/// Commands whose program and subcommand only read or check, so "Always allow" may cover the
/// command with any arguments (`Bash(git status:*)`). Everything else is allowed exactly as asked.
pub const SAFE_PREFIXES: [&str; 9] =
    ["git status", "git diff", "git log", "git show", "git branch", "cargo check", "cargo test", "npm test", "pnpm test"];

/// Programs that run other code (interpreters, launchers, shells): never a prefix rule, and never
/// allowed always, even exactly (the code they run can change under the same words).
const RUNNERS: [&str; 40] = [
    "sudo", "su", "doas", "env", "sh", "bash", "zsh", "fish", "dash", "ksh", "xargs", "eval", "exec", "nohup", "time",
    "timeout", "nice", "command", "osascript", "open", "python", "python3", "node", "deno", "bun", "perl", "ruby", "php",
    "npx", "uvx", "uv", "find", "ssh", "make", "awk", "gawk", "sed", "watch", "script", "pnpx",
];

/// How long a command request waits for you before its hook denies it: 9 minutes, under
/// the 10 the hook is given ([`WAIT_SECS`] < the hook's timeout).
pub const WAIT_SECS: u64 = 9 * 60;

/// Your answer to a command request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandAnswer {
    Once,
    Always,
    Deny,
}

/// What a bot's agent asks to run.
#[derive(Clone, Debug, Default)]
pub struct NewCommandAsk {
    pub fox: String,
    /// The bot's name, for the title.
    pub name: String,
    pub agent: String,
    /// "Bash".
    pub tool: String,
    /// The command line, file or URL, whole.
    pub target: String,
    /// The project's name, or the channel ("#contribution").
    pub place: String,
    pub project: Option<String>,
    pub task: Option<String>,
    pub channel: Option<String>,
    /// The session file its run writes: one request per call, closed when its turn ends.
    pub session: Option<String>,
    /// The rule Always allow would add ([`rule_for`]); empty: Allow once and Deny only.
    pub rule: String,
    /// [`target_hash`] of `target`, as the hook read it from the agent.
    pub hash: String,
    /// Seconds until it is denied ([`WAIT_SECS`]).
    pub wait_secs: u64,
}

/// "git push origin task/2": the first line of what it asks to run, short enough for a title.
pub fn first_line(target: &str) -> String {
    let line = target.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let mut out: String = line.chars().filter(|c| !c.is_control()).take(80).collect();
    if line.chars().count() > 80 || target.trim().lines().count() > 1 {
        out.push('…');
    }
    out
}

/// Files the request as pending: one per call, never merged with another.
pub fn ask_command(company: &Path, new: &NewCommandAsk) -> Result<Approval, String> {
    let what = first_line(&new.target);
    if new.fox.is_empty() || what.is_empty() {
        return Err("A command request needs the bot and what it asks to run.".into());
    }
    if new.target.len() > MAX_TARGET {
        return Err("This call is too long to read in Needs you.".into());
    }
    let name = if new.name.trim().is_empty() { new.fox.clone() } else { new.name.trim().to_string() };
    let expires = time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(time::now_secs() + new.wait_secs.max(1)));
    let ask = AccessRequest {
        kind: AccessKind::Command,
        fox: new.fox.clone(),
        agent: new.agent.clone(),
        target: new.target.clone(),
        place: new.place.clone(),
        why: format!("{name}'s turn is paused"),
        project: new.project.clone(),
        task: new.task.clone(),
        session: new.session.clone(),
        tool: new.tool.clone(),
        rule: new.rule.clone(),
        hash: new.hash.clone(),
        expires: Some(expires),
        ..AccessRequest::default()
    };
    create(company, &NewApproval {
        kind: Kind::Access,
        title: format!("{name} wants to run {what}"),
        summary: format!("Your {} settings ask before this, so {name}'s turn stops here until you decide.", new.agent),
        on_approval: format!("{name}'s agent runs it, this once."),
        requested_by: new.fox.clone(),
        channel: new.channel.clone(),
        project: new.project.clone(),
        task: new.task.clone(),
        access: Some(ask),
        ..NewApproval::default()
    })
}

fn command_of(item: &Approval) -> Option<&AccessRequest> {
    item.access.as_ref().filter(|ask| item.kind == Kind::Access && ask.kind == AccessKind::Command)
}

/// Whether `item` is a command request whose time ran out while it was still pending.
pub fn expired(item: &Approval, now: u64) -> bool {
    item.status == Status::Pending
        && command_of(item).and_then(|ask| ask.expires.as_deref()).and_then(time::parse_rfc3339).is_some_and(|at| at < now)
}

/// Records your answer. Always allow first adds the request's rule to the bot's own settings,
/// so its later runs don't ask again. A request already answered, timed out or gone can't be
/// answered again.
pub fn answer_command(company: &Path, item: &Approval, answer: CommandAnswer) -> Result<Approval, String> {
    let current = super::get(company, &item.n.to_string())?;
    let ask = command_of(&current).ok_or("This isn't a request to run a command.")?.clone();
    if current.status != Status::Pending {
        return Err(match current.decision_note.as_deref() {
            Some(note) => format!("This request was already answered: {note}"),
            None => "This request was already answered.".into(),
        });
    }
    if expired(&current, time::now_secs()) {
        return Err("This request timed out: the bot was told no.".into());
    }
    // Bound to what you were shown: the item's own text, hashed here, not a hash it carries.
    if answer != CommandAnswer::Deny && target_hash(&ask.target) != ask.hash {
        return Err("This request was changed after it was filed, so it can't be allowed. Deny it.".into());
    }
    let (status, note) = match answer {
        CommandAnswer::Once => (Status::Approved, ALLOWED_ONCE),
        CommandAnswer::Always => {
            if ask.rule.is_empty() {
                return Err("This command can't be allowed always: allow it once.".into());
            }
            crate::worker::allow_rule(company, &ask.fox, &ask.rule)?;
            (Status::Approved, ALWAYS_ALLOW)
        },
        CommandAnswer::Deny => (Status::Declined, DENIED),
    };
    write_private(company, current.n, &ask, status == Status::Approved)?;
    update(&current, |meta| {
        meta.status = status;
        meta.decision_note = Some(note.into());
        meta.decided_at = Some(time::now());
        meta.snoozed_until = None;
    })
}

/// The hash a request is bound to: of the exact text Needs you shows.
pub fn target_hash(target: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(target.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Where your answer to request `n` of `company` for `session` is kept: Loomfox's own state
/// folder, never the company's.
fn private_file(company: &Path, n: u32, session: &str) -> Option<std::path::PathBuf> {
    use sha2::Digest;
    let company = company.canonicalize().unwrap_or_else(|_| company.to_path_buf());
    let key = format!("{}\0{n}\0{session}", company.display());
    let name: String = sha2::Sha256::digest(key.as_bytes()).iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    crate::git::state_file("command-answers").map(|dir| dir.join(format!("{name}.json")))
}

fn write_private(company: &Path, n: u32, ask: &AccessRequest, allow: bool) -> Result<(), String> {
    let session = ask.session.as_deref().unwrap_or_default();
    let file = private_file(company, n, session).ok_or("No folder for Loomfox's own settings: set HOME.")?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    }
    let text = serde_json::json!({ "n": n, "session": session, "hash": ask.hash, "allow": allow }).to_string();
    crate::write_atomic(&file, text.as_bytes()).map_err(|error| format!("{}: {error}", file.display()))
}

/// Your answer to request `n`, as the hook may trust it: only from Loomfox's own state folder,
/// and only when it names this request, this session and this exact call (`hash`). Some(allow)
/// once answered; None while it waits.
pub fn private_decision(company: &Path, n: u32, session: &str, hash: &str) -> Option<bool> {
    let file = private_file(company, n, session)?;
    let value: serde_json::Value = serde_json::from_str(&crate::read_regular(&file)?).ok()?;
    let matches = value["n"].as_u64() == Some(u64::from(n)) && value["session"].as_str() == Some(session) && value["hash"].as_str() == Some(hash);
    let allow = value["allow"].as_bool()?;
    let _ = std::fs::remove_file(&file);
    Some(matches && allow)
}

/// What the item says: Some(allow) once answered (or timed out, false), None while it waits.
/// For showing only: the hook decides by [`private_decision`]. The reason goes with a no.
pub fn decision(item: &Approval) -> Option<(bool, String)> {
    command_of(item)?;
    match item.status {
        Status::Approved => Some((true, String::new())),
        Status::Declined => Some((
            false,
            match item.decision_note.as_deref() {
                Some(note) if note.starts_with(TIMED_OUT) => note.to_string(),
                _ => "The person said no to this. Go on without it, or explain why it is needed.".to_string(),
            },
        )),
        _ => None,
    }
}

/// "No answer in 9 minutes, so the bot was told no."
pub fn timed_out_note(minutes: u64) -> String {
    let minutes = minutes.max(1);
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    format!("{TIMED_OUT} {minutes} {unit}, so the bot was told no.")
}

/// Nobody answered in time: denied, saying so.
pub fn expire_command(item: &Approval, minutes: u64) -> Result<Approval, String> {
    update(item, |meta| {
        if meta.status == Status::Pending {
            meta.status = Status::Declined;
            meta.decision_note = Some(timed_out_note(minutes));
            meta.decided_at = Some(time::now());
        }
    })
}

/// Session `session` ended its turn: its command requests still pending wait on nothing now.
pub fn close_session_commands(company: &Path, session: &str) {
    for item in list(company).into_iter().filter(|item| item.status == Status::Pending) {
        if command_of(&item).is_some_and(|ask| ask.session.as_deref() == Some(session)) {
            let _ = update(&item, |meta| {
                meta.status = Status::Declined;
                meta.decision_note = Some(GONE.into());
                meta.decided_at = Some(time::now());
            });
        }
    }
}

/// A shell line plain enough to name in a rule: no operators, redirections, substitutions,
/// quotes, globs or line breaks, and a program that doesn't run other code ([`RUNNERS`]).
fn plain_command(command: &str) -> bool {
    let plain = |word: &str| !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '=' | '@' | '+' | ',' | '%'));
    let mut words = command.split(' ');
    let Some(program) = words.next() else { return false };
    !command.is_empty()
        && command.trim() == command
        && !command.contains("  ")
        && plain(program)
        && !program.contains(['=', '/'])
        && !RUNNERS.contains(&program)
        && !program.starts_with("python")
        && words.all(plain)
}

/// The rule Always allow adds for a call of `tool` with `input`, in Claude Code's permission
/// syntax, never wider than the call you saw:
/// - Bash: the exact command (`Bash(git push origin task/2)`), or for a read-only or check
///   command on [`SAFE_PREFIXES`] the command with any arguments (`Bash(git status:*)`). None
///   for a shell line that isn't plain ([`plain_command`]).
/// - WebFetch: its domain (`WebFetch(domain:docs.rs)`).
/// - Edit, Write, MultiEdit, NotebookEdit: edits under the run's folder `root`
///   (`Edit(//Users/me/…/forge/**)`), when the file is inside it.
/// - Anything else: None, so Allow once and Deny only.
pub fn rule_for(tool: &str, input: &serde_json::Value, root: Option<&Path>) -> Option<String> {
    let text = |key: &str| input.get(key).and_then(serde_json::Value::as_str);
    match tool {
        "Bash" => {
            let command = text("command")?;
            if !plain_command(command) {
                return None;
            }
            let mut words = command.split(' ');
            let prefix = format!("{} {}", words.next()?, words.next().unwrap_or_default());
            Some(if SAFE_PREFIXES.contains(&prefix.as_str()) { format!("Bash({prefix}:*)") } else { format!("Bash({command})") })
        },
        "WebFetch" => {
            let url = text("url")?;
            let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
            let host: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')).collect();
            let next = rest[host.len()..].chars().next();
            (host.contains('.') && next.is_none_or(|c| matches!(c, '/' | '?' | '#'))).then(|| format!("WebFetch(domain:{host})"))
        },
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
            let root = root?;
            let file = Path::new(text("file_path").or_else(|| text("notebook_path"))?);
            let usable = root.is_absolute() && root.components().count() > 3 && !root.to_string_lossy().contains(['(', ')', '*', '?', '[', ']', '{', '}']);
            let inside = file.is_absolute() && !file.components().any(|part| matches!(part, std::path::Component::ParentDir)) && file.starts_with(root);
            (usable && inside).then(|| format!("Edit(/{}/**)", root.display()))
        },
        _ => None,
    }
}

/// Whether a stored rule is one [`rule_for`] could have written: what a bot's grants may carry
/// into its agent ([`crate::worker::allow_rule`]).
pub fn valid_rule(rule: &str) -> bool {
    let Some((tool, rest)) = rule.split_once('(') else { return false };
    let Some(inner) = rest.strip_suffix(')') else { return false };
    match tool {
        "Bash" => match inner.strip_suffix(":*") {
            Some(prefix) => SAFE_PREFIXES.contains(&prefix),
            None => plain_command(inner),
        },
        "WebFetch" => inner.strip_prefix("domain:").is_some_and(|host| host.contains('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))),
        "Edit" => inner.strip_prefix("//").and_then(|path| path.strip_suffix("/**")).is_some_and(|path| {
            let root = Path::new("/").join(path);
            !path.is_empty() && root.components().count() > 3 && !path.contains(['(', ')', '*', '?', '[', ']', '{', '}']) && !root.components().any(|part| matches!(part, std::path::Component::ParentDir))
        }),
        _ => false,
    }
}

/// What a call shows you, whole, and its rule: a Bash command as it is; any other tool as its
/// name and its whole input, one line when short, so the file content or the edit is in it too.
pub fn target_of(tool: &str, input: &serde_json::Value) -> String {
    if tool == "Bash"
        && let Some(command) = input.get("command").and_then(serde_json::Value::as_str)
    {
        return command.to_string();
    }
    let compact = serde_json::to_string(input).unwrap_or_default();
    if compact.chars().count() <= 120 && !compact.contains("\\n") {
        format!("{tool} {compact}")
    } else {
        format!("{tool}\n{}", serde_json::to_string_pretty(input).unwrap_or(compact))
    }
}

/// Whether Needs you must open the request on its page, where all of it shows, before it can be
/// allowed: what a one-line row would cut (several lines, or long).
pub fn needs_review(target: &str) -> bool {
    target.contains('\n') || target.contains('\r') || target.chars().count() > 120
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn company() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("co");
        std::fs::create_dir_all(path.join("projects")).unwrap();
        std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
        crate::fox::create_fox(&path, &crate::fox::NewFox { id: "nadia".into(), name: "Nadia".into(), reports_to: crate::fox::GOD.into(), ..Default::default() }).unwrap();
        (dir, path)
    }

    fn ask(rule: &str) -> NewCommandAsk {
        NewCommandAsk {
            fox: "nadia".into(),
            name: "Nadia".into(),
            agent: "Claude Code".into(),
            tool: "Bash".into(),
            target: "git push origin task/2-pr-checklist".into(),
            place: "forge".into(),
            session: Some("/s/a.jsonl".into()),
            rule: rule.into(),
            hash: target_hash("git push origin task/2-pr-checklist"),
            wait_secs: WAIT_SECS,
            ..NewCommandAsk::default()
        }
    }

    #[test]
    fn rules_never_widen_past_the_call() {
        let bash = |command: &str| rule_for("Bash", &json!({"command": command}), None);
        assert_eq!(bash("git push origin task/2").as_deref(), Some("Bash(git push origin task/2)"));
        assert_eq!(bash("git status --short").as_deref(), Some("Bash(git status:*)"));
        assert_eq!(bash("cargo test -p x").as_deref(), Some("Bash(cargo test:*)"));
        for wide in [
            "git push && rm -rf /", "git push; ls", "echo $(id)", "sudo git push", "FOO=1 git push", "sh -c x", "git push\nrm x",
            "cat < /etc/passwd", "python3 x.py", "node x.js", "npx thing", "find . -delete", "make all", "./run.sh", "ssh host",
            "git  push", " git push",
        ] {
            assert_eq!(bash(wide), None, "{wide}");
        }
        assert_eq!(rule_for("WebFetch", &json!({"url": "https://docs.rs/x"}), None).as_deref(), Some("WebFetch(domain:docs.rs)"));
        assert_eq!(rule_for("WebFetch", &json!({"url": "https://docs.rs@evil.com/"}), None), None);
        let root = Path::new("/Users/me/loomfox/forge");
        assert_eq!(rule_for("Edit", &json!({"file_path": "/Users/me/loomfox/forge/a.rs"}), Some(root)).as_deref(), Some("Edit(//Users/me/loomfox/forge/**)"));
        assert_eq!(rule_for("Edit", &json!({"file_path": "/Users/me/.zshrc"}), Some(root)), None);
        assert_eq!(rule_for("Edit", &json!({"file_path": "/Users/me/loomfox/forge/a.rs"}), None), None);
        assert_eq!(rule_for("WebSearch", &json!({}), None), None);
        assert_eq!(rule_for("mcp__x__y", &json!({}), None), None);
        for rule in ["Bash(git push origin task/2)", "Bash(git status:*)", "WebFetch(domain:docs.rs)", "Edit(//Users/me/loomfox/forge/**)"] {
            assert!(valid_rule(rule), "{rule}");
        }
        for rule in [
            "Bash", "Bash(*)", "Bash(:*)", "Bash(git push:*)", "Bash(git:*)", "Bash(python3:*)", "Bash(python3 x.py)", "Bash(git push && rm x)",
            "Edit", "Write", "WebFetch", "Edit(//**)", "Edit(//Users/**)", "WebFetch(domain:*)", "",
        ] {
            assert!(!valid_rule(rule), "{rule}");
        }
    }

    #[test]
    fn what_you_see_is_whole() {
        assert_eq!(target_of("Bash", &json!({"command": "ls\nrm -rf x", "description": "List"})), "ls\nrm -rf x");
        let edit = target_of("Write", &json!({"file_path": "/a", "content": "line one\nline two"}));
        assert!(edit.starts_with("Write\n") && edit.contains("line two"), "{edit}");
        assert!(needs_review(&edit));
        assert!(needs_review(&"x".repeat(121)));
        assert!(!needs_review("git push origin main"));
    }

    #[test]
    fn once_always_deny_and_timeout() {
        let (_dir, company) = company();
        let item = ask_command(&company, &ask("Bash(git push origin task/2-pr-checklist)")).unwrap();
        assert_eq!(item.title, "Nadia wants to run git push origin task/2-pr-checklist");
        assert!(item.waiting(time::now_secs()));
        assert_eq!(decision(&item), None);
        let once = answer_command(&company, &item, CommandAnswer::Once).unwrap();
        assert_eq!(decision(&once), Some((true, String::new())));
        assert!(answer_command(&company, &item, CommandAnswer::Deny).is_err(), "answered once only");
        assert!(crate::worker::allowed_rules(&company, "nadia").is_empty(), "once writes no rule");

        let item = ask_command(&company, &ask("Bash(git push origin task/2-pr-checklist)")).unwrap();
        answer_command(&company, &item, CommandAnswer::Always).unwrap();
        assert_eq!(crate::worker::allowed_rules(&company, "nadia"), vec!["Bash(git push origin task/2-pr-checklist)".to_string()]);

        let item = ask_command(&company, &ask("")).unwrap();
        assert!(answer_command(&company, &item, CommandAnswer::Always).is_err(), "no rule: no always");
        let denied = answer_command(&company, &item, CommandAnswer::Deny).unwrap();
        assert!(matches!(decision(&denied), Some((false, _))));

        let item = ask_command(&company, &ask("")).unwrap();
        let late = expire_command(&item, 9).unwrap();
        let (allow, why) = decision(&late).unwrap();
        assert!(!allow);
        assert!(why.starts_with("No answer in 9 minutes"), "{why}");

        let item = ask_command(&company, &ask("")).unwrap();
        close_session_commands(&company, "/s/a.jsonl");
        assert_eq!(super::super::get(&company, &item.n.to_string()).unwrap().decision_note.as_deref(), Some(GONE));
    }

    #[test]
    fn only_your_answer_in_loomfoxs_own_state_decides() {
        let (_dir, company) = company();
        let item = ask_command(&company, &ask("")).unwrap();
        let hash = target_hash("git push origin task/2-pr-checklist");
        // The agent edits the item to approved: nothing for the hook.
        let text = std::fs::read_to_string(&item.file).unwrap().replace("status = \"pending\"", "status = \"approved\"");
        std::fs::write(&item.file, text).unwrap();
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &hash), None);

        // The text changed after it was filed: it can't be allowed, only denied.
        let item = ask_command(&company, &ask("")).unwrap();
        let text = std::fs::read_to_string(&item.file).unwrap().replace("target = \"git push origin task/2-pr-checklist\"", "target = \"git status\"");
        std::fs::write(&item.file, text).unwrap();
        assert!(answer_command(&company, &item, CommandAnswer::Once).is_err());
        answer_command(&company, &item, CommandAnswer::Deny).unwrap();
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &hash), Some(false));

        // Your Allow once, for this request, session and call only.
        let item = ask_command(&company, &ask("")).unwrap();
        answer_command(&company, &item, CommandAnswer::Once).unwrap();
        assert_eq!(private_decision(&company, item.n, "/s/other.jsonl", &hash), None, "another session");
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &target_hash("git push --force")), Some(false), "another call");
        let item = ask_command(&company, &ask("")).unwrap();
        answer_command(&company, &item, CommandAnswer::Once).unwrap();
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &hash), Some(true));
    }

    #[test]
    fn a_request_past_its_time_waits_on_nothing() {
        let (_dir, company) = company();
        let item = ask_command(&company, &NewCommandAsk { wait_secs: 1, ..ask("") }).unwrap();
        assert!(!item.waiting(time::now_secs() + 5));
        assert!(expired(&item, time::now_secs() + 5));
    }
}
