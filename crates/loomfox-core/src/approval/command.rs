//! Command requests: a bot's agent asks to run something its settings say to ask about ("Nadia
//! wants to run git push"). Its permission hook files the request ([`ask_command`]) and waits on
//! the file; you answer in Needs you, the bell, a toast or a banner ([`answer_command`]); the hook
//! reads the answer ([`decision`]) and hands it to the agent. Nobody answers in time: the hook
//! denies it and says why ([`expire_command`]).
//!
//! Loomfox never answers for you: Allow once lets this one call run; Always allow also adds a
//! rule to the bot's own settings ([`crate::worker::allow_rule`]), never yours or another bot's.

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
    let name = if new.name.trim().is_empty() { new.fox.clone() } else { new.name.trim().to_string() };
    let expires = time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(time::now_secs() + new.wait_secs.max(1)));
    let ask = AccessRequest {
        kind: AccessKind::Command,
        fox: new.fox.clone(),
        agent: new.agent.clone(),
        target: new.target.trim().to_string(),
        place: new.place.clone(),
        why: format!("{name}'s turn is paused"),
        project: new.project.clone(),
        task: new.task.clone(),
        session: new.session.clone(),
        tool: new.tool.clone(),
        rule: new.rule.clone(),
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
    update(&current, |meta| {
        meta.status = status;
        meta.decision_note = Some(note.into());
        meta.decided_at = Some(time::now());
        meta.snoozed_until = None;
    })
}

/// What the hook hands the agent: Some(allow) once you answered (or it timed out, false), None
/// while it waits. The reason goes with a no.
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

/// The rule Always allow adds for a call of `tool` with `input`, in Claude Code's permission
/// syntax: `Bash(git push:*)` for a plain command (its program and subcommand), the bare tool
/// for others. None when it would allow more than the call shows: a shell line with operators,
/// redirections or substitutions, a command that runs another (`sudo`, `env`, `sh -c`), or a
/// tool name that isn't a plain word.
pub fn rule_for(tool: &str, input: &serde_json::Value) -> Option<String> {
    if tool.is_empty() || !tool.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    if tool != "Bash" {
        // Reading and searching tools never ask; these do, and are allowed by name.
        return matches!(tool, "WebFetch" | "WebSearch" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit").then(|| tool.to_string());
    }
    let command = input.get("command").and_then(serde_json::Value::as_str)?.trim();
    if command.is_empty() || command.contains(['\n', '\r', ';', '&', '|', '<', '>', '`', '$', '(', ')', '{', '}', '\\', '"', '\'', '*', '?', '[', ']', '#', '~', '!']) {
        return None;
    }
    let mut words = command.split_whitespace();
    let program = words.next()?;
    let plain = |word: &str| word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) && !word.starts_with('-');
    if !plain(program) || program.contains('=') {
        return None;
    }
    // These run whatever follows them: allowing them by name would allow anything.
    const RUNNERS: [&str; 16] =
        ["sudo", "su", "env", "sh", "bash", "zsh", "fish", "xargs", "eval", "exec", "nohup", "time", "command", "doas", "osascript", "open"];
    if RUNNERS.contains(&program) {
        return None;
    }
    let rule = match words.next().filter(|word| plain(word) && word.chars().next().is_some_and(|c| c.is_ascii_alphabetic())) {
        Some(sub) => format!("Bash({program} {sub}:*)"),
        None => format!("Bash({program}:*)"),
    };
    Some(rule)
}

/// Whether a stored rule is one [`rule_for`] could have written: what a bot's settings file may
/// carry into its agent ([`crate::worker::allow_rule`]).
pub fn valid_rule(rule: &str) -> bool {
    let tool_ok = |tool: &str| !tool.is_empty() && tool.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    match rule.split_once('(') {
        None => tool_ok(rule) && rule != "Bash",
        Some((tool, rest)) => {
            let Some(inner) = rest.strip_suffix(":*)") else { return false };
            tool == "Bash"
                && !inner.is_empty()
                && inner.split(' ').count() <= 2
                && inner.split(' ').all(|word| !word.is_empty() && !word.starts_with('-') && word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        },
    }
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
            wait_secs: WAIT_SECS,
            ..NewCommandAsk::default()
        }
    }

    #[test]
    fn rules_cover_only_what_the_call_shows() {
        assert_eq!(rule_for("Bash", &json!({"command": "git push origin task/2"})).as_deref(), Some("Bash(git push:*)"));
        assert_eq!(rule_for("Bash", &json!({"command": "ls"})).as_deref(), Some("Bash(ls:*)"));
        assert_eq!(rule_for("Bash", &json!({"command": "cargo -q build"})).as_deref(), Some("Bash(cargo:*)"));
        for wide in ["git push && rm -rf /", "git push; ls", "echo $(id)", "sudo git push", "FOO=1 git push", "sh -c 'x'", "git push\nrm x", "cat < /etc/passwd"] {
            assert_eq!(rule_for("Bash", &json!({"command": wide})), None, "{wide}");
        }
        assert_eq!(rule_for("WebFetch", &json!({"url": "https://x"})).as_deref(), Some("WebFetch"));
        assert_eq!(rule_for("mcp__x__y", &json!({})), None);
        for rule in ["Bash(git push:*)", "Bash(ls:*)", "WebFetch"] {
            assert!(valid_rule(rule), "{rule}");
        }
        for rule in ["Bash", "Bash(*)", "Bash(:*)", "Bash(git push && rm:*)", "Bash(-rf:*)", "Bash(a b c:*)", ""] {
            assert!(!valid_rule(rule), "{rule}");
        }
    }

    #[test]
    fn once_always_deny_and_timeout() {
        let (_dir, company) = company();
        let item = ask_command(&company, &ask("Bash(git push:*)")).unwrap();
        assert_eq!(item.title, "Nadia wants to run git push origin task/2-pr-checklist");
        assert!(item.waiting(time::now_secs()));
        assert_eq!(decision(&item), None);
        let once = answer_command(&company, &item, CommandAnswer::Once).unwrap();
        assert_eq!(decision(&once), Some((true, String::new())));
        assert!(answer_command(&company, &item, CommandAnswer::Deny).is_err(), "answered once only");
        assert!(crate::worker::allowed_rules(&company, "nadia").is_empty(), "once writes no rule");

        let item = ask_command(&company, &ask("Bash(git push:*)")).unwrap();
        answer_command(&company, &item, CommandAnswer::Always).unwrap();
        assert_eq!(crate::worker::allowed_rules(&company, "nadia"), vec!["Bash(git push:*)".to_string()]);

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
    fn a_request_past_its_time_waits_on_nothing() {
        let (_dir, company) = company();
        let item = ask_command(&company, &NewCommandAsk { wait_secs: 1, ..ask("") }).unwrap();
        assert!(!item.waiting(time::now_secs() + 5));
        assert!(expired(&item, time::now_secs() + 5));
    }
}
