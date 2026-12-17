//! Agents report their state by running the loomfox binary in hook mode, which appends a
//! `status` event to the session file:
//!
//! ```text
//! loomfox hook --session <file.jsonl> --claude <HookEvent>   # JSON from Claude Code on stdin
//! loomfox hook --session <file.jsonl> --codex <payload-json> # Codex `notify` appends the payload
//! loomfox hook --session <file.jsonl> --devin <HookEvent>    # JSON from Devin CLI on stdin
//! loomfox hook --session <file.jsonl> --status needs_you [--detail <text>]
//! ```
//!
//! Claude Code gets the hooks through `claude --settings <file>` with [`claude_settings`];
//! Codex gets them through `codex -c notify=[...]` with [`codex_notify_override`]; Devin CLI
//! through `devin --config <copy>`, a per-tab copy of the user's config (see [`crate::devin`]).
//! None of them touches the user's own settings files while the agent runs.

use std::io::Read;
use std::path::Path;

use serde_json::{Value, json};

use crate::SessionStatus;
use crate::session::{self, SessionEvent};

/// The Claude Code hook events Loomfox listens to, and the status each means.
pub const CLAUDE_HOOKS: [(&str, SessionStatus); 9] = [
    ("SessionStart", SessionStatus::Idle),
    ("UserPromptSubmit", SessionStatus::Working),
    ("PreToolUse", SessionStatus::Working),
    // After you answer a permission prompt the tool runs; this moves the tab off "needs you".
    ("PostToolUse", SessionStatus::Working),
    ("Notification", SessionStatus::NeedsYou),
    // A permission dialog is about to show. The hook prints nothing, so Claude Code still asks
    // the person: Loomfox never answers for them.
    ("PermissionRequest", SessionStatus::NeedsYou),
    ("Stop", SessionStatus::Ready),
    // The turn ended on an error (an API error, a rate limit) instead of with Stop.
    ("StopFailure", SessionStatus::Failed),
    // Claude Code quit (back at a tab's shell) or cleared its conversation: idle until it says
    // more; a program that ends right after has its exit recorded.
    ("SessionEnd", SessionStatus::Idle),
];

pub fn claude_status(event: &str) -> Option<SessionStatus> {
    CLAUDE_HOOKS.iter().find(|(name, _)| *name == event).map(|(_, status)| *status)
}

/// The Devin CLI hook events Loomfox listens to, and the status each usually means. Devin has no
/// Notification or StopFailure event; SessionTitle and SessionEnd change nothing (the exit is
/// recorded when the program ends).
pub const DEVIN_HOOKS: [(&str, SessionStatus); 7] = [
    ("SessionStart", SessionStatus::Idle),
    ("UserPromptSubmit", SessionStatus::Working),
    // Except `ask_user_question`, which waits on the person: see [`devin_status`].
    ("PreToolUse", SessionStatus::Working),
    ("PostToolUse", SessionStatus::Working),
    ("PostCompaction", SessionStatus::Working),
    // The hook prints nothing, so Devin still asks the person: Loomfox never answers for them.
    ("PermissionRequest", SessionStatus::NeedsYou),
    ("Stop", SessionStatus::Ready),
];

/// The status and detail a Devin hook event reports, given its stdin JSON.
pub fn devin_status(event: &str, payload: &Value) -> Option<(SessionStatus, String)> {
    let status = DEVIN_HOOKS.iter().find(|(name, _)| *name == event).map(|(_, status)| *status)?;
    let tool = payload.get("tool_name").and_then(Value::as_str);
    if event == "PreToolUse" && tool == Some("ask_user_question") {
        let input = payload.get("tool_input");
        let question = input
            .and_then(|input| input.get("question"))
            .or_else(|| input.and_then(|input| input.get("questions")).and_then(|list| list.get(0)).and_then(|first| first.get("question")))
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty());
        return Some((SessionStatus::NeedsYou, question.map(|text| truncate(text, 200)).unwrap_or_else(|| "ask_user_question".into())));
    }
    if event == "PermissionRequest" {
        return Some((status, tool.unwrap_or(event).to_string()));
    }
    Some((status, event.to_string()))
}

/// Quotes `text` for a POSIX shell.
pub fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The `--settings` JSON for one Claude Code session: a command hook per event in
/// [`CLAUDE_HOOKS`] that runs `loomfox hook`.
pub fn claude_settings(loomfox: &Path, session: &Path) -> Value {
    let mut hooks = serde_json::Map::new();
    for (event, _) in CLAUDE_HOOKS {
        let command = format!(
            "{} hook --session {} --claude {event}",
            sh_quote(&loomfox.to_string_lossy()),
            sh_quote(&session.to_string_lossy())
        );
        hooks.insert(
            event.to_string(),
            json!([{ "hooks": [{ "type": "command", "command": command, "timeout": 10 }] }]),
        );
    }
    json!({ "hooks": hooks })
}

/// The `-c` value that points Codex's `notify` at `loomfox hook --codex` for one session.
/// Codex parses it as TOML; JSON strings are valid TOML basic strings.
pub fn codex_notify_override(loomfox: &Path, session: &Path) -> String {
    let argv = [
        loomfox.to_string_lossy().to_string(),
        "hook".into(),
        "--session".into(),
        session.to_string_lossy().to_string(),
        "--codex".into(),
    ];
    let items: Vec<String> = argv.iter().map(|arg| serde_json::to_string(arg).unwrap_or_default()).collect();
    format!("notify=[{}]", items.join(","))
}

/// What a hook run leaves for the caller.
#[derive(Debug, Default, PartialEq)]
pub struct HookOutput {
    /// Printed to stdout: Claude Code reads it (the Stop hook's "block" with mail as the reason).
    pub print: Option<String>,
    /// A Codex turn just ended in this session file: the caller may type its waiting mail in
    /// (`loomfox_host::wake::deliver`), if nobody is typing.
    pub deliver_to: Option<std::path::PathBuf>,
}

/// Runs hook mode with the arguments after `hook`. Reads stdin only for `--claude` and `--devin`.
///
/// Claude Code's Stop hook hands waiting mail over as the next turn: it prints
/// `{"decision":"block","reason":<the messages>}`, having first marked the mail delivered. So it
/// blocks only when the session is a dispatch with new mail; the turn after finds none and ends
/// normally, whatever `stop_hook_active` says. A session that isn't a dispatch is never held.
pub fn run(args: &[String], stdin: impl Read) -> Result<HookOutput, String> {
    let mut session = None;
    let mut claude = None;
    let mut codex = None;
    let mut devin = None;
    let mut status = None;
    let mut detail = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().cloned().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--session" => session = Some(value()?),
            "--claude" => claude = Some(value()?),
            "--codex" => codex = Some(value()?),
            "--devin" => devin = Some(value()?),
            "--status" => status = Some(value()?),
            "--detail" => detail = Some(value()?),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let session = session.ok_or("--session is required")?;
    let mut output = HookOutput::default();

    let event = if let Some(event) = claude {
        let Some(status) = claude_status(&event) else {
            return Ok(output);
        };
        let mut input = String::new();
        let _ = stdin.take(1 << 20).read_to_string(&mut input);
        let payload: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
        if let Some(path) = payload.get("transcript_path").and_then(Value::as_str).filter(|path| !path.is_empty()) {
            let known = session::read(Path::new(&session))
                .unwrap_or_default()
                .iter()
                .any(|record| matches!(&record.event, SessionEvent::Transcript { path: known } if known == path));
            if !known {
                session::append(Path::new(&session), SessionEvent::Transcript { path: path.to_string() })
                    .map_err(|error| format!("{session}: {error}"))?;
            }
        }
        if event == "Stop"
            && let Some((_, mails)) = loomfox_core::orchestrate::take_at_turn_end(Path::new(&session))
        {
            let reason = loomfox_core::mail::banners(&mails, "loomfox");
            output.print = Some(json!({ "decision": "block", "reason": reason }).to_string());
            let from: Vec<&str> = mails.iter().map(|mail| mail.from_name.as_str()).collect();
            let detail = format!("Reading a message from {}", from.join(", "));
            session::append(Path::new(&session), SessionEvent::Status { status: SessionStatus::Working, detail: Some(detail) })
                .map_err(|error| format!("{session}: {error}"))?;
            return Ok(output);
        }
        let message = payload.get("message").and_then(Value::as_str);
        // A minute after a turn ends Claude Code notifies that it is waiting for input. Nothing
        // is being asked: the session stays Ready, so mail can still be typed in and wake it.
        if event == "Notification"
            && (payload.get("notification_type").and_then(Value::as_str) == Some("idle_prompt")
                || message.is_some_and(|text| text.contains("waiting for your input")))
        {
            return Ok(output);
        }
        // Claude Code's own "needs your permission" notice after PermissionRequest (or a question)
        // already said what: keep that.
        if event == "Notification"
            && payload.get("notification_type").and_then(Value::as_str) == Some("permission_prompt")
            && session::read(Path::new(&session)).ok().as_deref().and_then(session::latest_status) == Some(SessionStatus::NeedsYou)
        {
            return Ok(output);
        }
        // A question for the person (Claude Code's AskUserQuestion) waits on them, though its
        // tool call is about to run; a permission prompt says for which tool and on what.
        let tool = payload.get("tool_name").and_then(Value::as_str);
        let input = payload.get("tool_input").unwrap_or(&Value::Null);
        if tool == Some("AskUserQuestion") && matches!(event.as_str(), "PreToolUse" | "PermissionRequest") {
            let detail = question(input).unwrap_or_else(|| "A question for you".into());
            SessionEvent::Status { status: SessionStatus::NeedsYou, detail: Some(detail) }
        } else if event == "PermissionRequest"
            && let Some(tool) = tool
        {
            let detail = match tool_preview(input) {
                Some(what) => format!("Allow {tool}: {what}?"),
                None => format!("Allow {tool}?"),
            };
            SessionEvent::Status { status, detail: Some(detail) }
        } else {
            let detail = message.map(str::to_string).unwrap_or(event);
            SessionEvent::Status { status, detail: Some(detail) }
        }
    } else if let Some(event) = devin {
        // Prints nothing, ever: Devin reads a hook's stdout as its decision.
        if !DEVIN_HOOKS.iter().any(|(name, _)| *name == event) {
            return Ok(output);
        }
        let mut input = String::new();
        let _ = stdin.take(1 << 20).read_to_string(&mut input);
        let payload: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
        if let Some(id) = payload.get("session_id").and_then(Value::as_str) {
            note_conversation(Path::new(&session), id)?;
        }
        let Some((status, detail)) = devin_status(&event, &payload) else { return Ok(output) };
        SessionEvent::Status { status, detail: Some(detail) }
    } else if let Some(payload) = codex {
        let payload: Value = serde_json::from_str(&payload).map_err(|error| format!("codex payload: {error}"))?;
        // Its conversation, so a session cut off with the host resumes it (`codex resume <id>`).
        if let Some(id) = payload.get("thread-id").and_then(Value::as_str) {
            note_conversation(Path::new(&session), id)?;
        }
        // Codex documents only `agent-turn-complete` so far.
        if payload.get("type").and_then(Value::as_str) != Some("agent-turn-complete") {
            return Ok(output);
        }
        // Codex also notifies when its call that names the thread ends, mid-turn: its "last
        // message" is then only `{"title":"…"}`. That isn't the agent's turn ending.
        if payload.get("last-assistant-message").and_then(Value::as_str).is_some_and(names_the_thread) {
            return Ok(output);
        }
        output.deliver_to = Some(session.clone().into());
        let detail = payload.get("last-assistant-message").and_then(Value::as_str).map(|text| truncate(text, 200));
        SessionEvent::Status { status: SessionStatus::Ready, detail }
    } else if let Some(status) = status {
        let status: SessionStatus =
            serde_json::from_value(Value::String(status.clone())).map_err(|_| format!("unknown status {status}"))?;
        SessionEvent::Status { status, detail }
    } else {
        return Err("one of --claude, --codex, --devin or --status is required".into());
    };
    session::append(Path::new(&session), event).map_err(|error| format!("{session}: {error}"))?;
    Ok(output)
}

/// Records the agent's conversation id in `session`, unless that is the one it has: the id a
/// session cut off with the host resumes.
fn note_conversation(session: &Path, id: &str) -> Result<(), String> {
    if !loomfox_core::agents::valid_conversation_id(id) {
        if !id.is_empty() {
            eprintln!("loomfox: ignoring a conversation id that isn't a plain token");
        }
        return Ok(());
    }
    if session::conversation(&session::read(session).unwrap_or_default()).as_deref() == Some(id) {
        return Ok(());
    }
    session::append(session, SessionEvent::Conversation { id: id.to_string() }).map_err(|error| format!("{}: {error}", session.display()))?;
    // The first one, kept with its run, where its agent can't change it: what a click resumes.
    // Only from that run's own agent: its own session, and the token it was given at launch.
    let own = std::env::var_os("LOOMFOX_SESSION").is_some_and(|own| same_file(Path::new(&own), session));
    let kept = if own {
        loomfox_core::dispatch::set_reported_conversation(session, id, std::env::var("LOOMFOX_HOOK_TOKEN").ok().as_deref())
    } else {
        Err("not the caller's own session: its conversation isn't kept".into())
    };
    if let Err(why) = kept {
        eprintln!("loomfox: {why}");
    }
    Ok(())
}

/// Whether `a` and `b` are the same file (by their real paths, else as written).
fn same_file(a: &Path, b: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    real(a) == real(b)
}

/// AskUserQuestion's first question with its options: "Which database? (Postgres / SQLite)",
/// and "+N more" when it asks several.
fn question(input: &Value) -> Option<String> {
    let questions = input.get("questions")?.as_array()?;
    let first = questions.first()?;
    let text = first.get("question").and_then(Value::as_str)?.trim();
    let options: Vec<&str> = first
        .get("options")
        .and_then(Value::as_array)
        .map(|options| options.iter().filter_map(|option| option.get("label").and_then(Value::as_str)).collect())
        .unwrap_or_default();
    let mut out = text.to_string();
    if !options.is_empty() {
        out.push_str(&format!(" ({})", options.join(" / ")));
    }
    if questions.len() > 1 {
        out.push_str(&format!(" +{} more", questions.len() - 1));
    }
    Some(truncate(&out, 200))
}

/// What a tool call is about, in a few words: its command, file, URL or pattern.
fn tool_preview(input: &Value) -> Option<String> {
    let text = ["command", "file_path", "path", "url", "pattern", "description"]
        .iter()
        .find_map(|key| input.get(*key).and_then(Value::as_str).filter(|text| !text.trim().is_empty()))?;
    Some(truncate(text.lines().next().unwrap_or(text).trim(), 80))
}

fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// Whether a Codex "last message" is its thread-title call's answer: a JSON object holding only
/// a `title` string.
fn names_the_thread(message: &str) -> bool {
    serde_json::from_str::<serde_json::Map<String, Value>>(message.trim())
        .is_ok_and(|object| object.len() == 1 && object.get("title").is_some_and(Value::is_string))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{latest_status, read};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn claude_events_map_to_statuses() {
        assert_eq!(claude_status("Notification"), Some(SessionStatus::NeedsYou));
        assert_eq!(claude_status("Stop"), Some(SessionStatus::Ready));
        assert_eq!(claude_status("StopFailure"), Some(SessionStatus::Failed));
        assert_eq!(claude_status("PermissionRequest"), Some(SessionStatus::NeedsYou));
        assert_eq!(claude_status("UserPromptSubmit"), Some(SessionStatus::Working));
        assert_eq!(claude_status("PreToolUse"), Some(SessionStatus::Working));
        assert_eq!(claude_status("SessionStart"), Some(SessionStatus::Idle));
        assert_eq!(claude_status("SessionEnd"), Some(SessionStatus::Idle));
        assert_eq!(claude_status("SubagentStop"), None);
    }

    #[test]
    fn claude_waiting_for_input_after_a_turn_is_not_needs_you() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let session = file.to_str().unwrap();
        run(&args(&["--session", session, "--claude", "Stop"]), "{}".as_bytes()).unwrap();
        let idle = r#"{"hook_event_name":"Notification","message":"Claude is waiting for your input","notification_type":"idle_prompt"}"#;
        run(&args(&["--session", session, "--claude", "Notification"]), idle.as_bytes()).unwrap();
        let older = r#"{"hook_event_name":"Notification","message":"Claude is waiting for your input"}"#;
        run(&args(&["--session", session, "--claude", "Notification"]), older.as_bytes()).unwrap();
        assert_eq!(session::latest_status(&read(&file).unwrap()), Some(SessionStatus::Ready));
    }

    #[test]
    fn a_failed_turn_is_failed_and_a_permission_request_needs_you() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let session = file.to_str().unwrap();
        run(&args(&["--session", session, "--claude", "UserPromptSubmit"]), "{}".as_bytes()).unwrap();
        run(&args(&["--session", session, "--claude", "PermissionRequest"]), "{}".as_bytes()).unwrap();
        assert_eq!(session::latest_status(&read(&file).unwrap()), Some(SessionStatus::NeedsYou));
        let output = run(&args(&["--session", session, "--claude", "PermissionRequest"]), "{}".as_bytes()).unwrap();
        assert_eq!(output.print, None, "Loomfox never answers a permission prompt");
        run(&args(&["--session", session, "--claude", "StopFailure"]), "{}".as_bytes()).unwrap();
        assert_eq!(session::latest_status(&read(&file).unwrap()), Some(SessionStatus::Failed));
    }

    #[test]
    fn a_question_or_a_permission_says_what_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let session = file.to_str().unwrap();
        let last = || match &read(&file).unwrap().last().unwrap().event {
            SessionEvent::Status { status, detail } => (*status, detail.clone().unwrap_or_default()),
            other => panic!("{other:?}"),
        };
        let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[
            {"question":"Which database?","header":"DB","multiSelect":false,"options":[{"label":"Postgres","description":"a"},{"label":"SQLite","description":"b"}]},
            {"question":"Which port?","options":[]}]}}"#;
        run(&args(&["--session", session, "--claude", "PreToolUse"]), ask.as_bytes()).unwrap();
        assert_eq!(last(), (SessionStatus::NeedsYou, "Which database? (Postgres / SQLite) +1 more".into()));
        // Answered: the tool ran.
        run(&args(&["--session", session, "--claude", "PostToolUse"]), r#"{"tool_name":"AskUserQuestion"}"#.as_bytes()).unwrap();
        assert_eq!(last().0, SessionStatus::Working);
        let bash = r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"rm -rf build\necho done"}}"#;
        let output = run(&args(&["--session", session, "--claude", "PermissionRequest"]), bash.as_bytes()).unwrap();
        assert_eq!(last(), (SessionStatus::NeedsYou, "Allow Bash: rm -rf build?".into()));
        assert_eq!(output.print, None, "Loomfox never answers a permission prompt");
        let notice = r#"{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash","notification_type":"permission_prompt"}"#;
        run(&args(&["--session", session, "--claude", "Notification"]), notice.as_bytes()).unwrap();
        assert_eq!(last().1, "Allow Bash: rm -rf build?", "the generic notice doesn't replace it");
        let edit = r#"{"tool_name":"Edit","tool_input":{"file_path":"src/main.rs"}}"#;
        run(&args(&["--session", session, "--claude", "PermissionRequest"]), edit.as_bytes()).unwrap();
        assert_eq!(last().1, "Allow Edit: src/main.rs?");
        // Another tool's PreToolUse is still work.
        run(&args(&["--session", session, "--claude", "PreToolUse"]), r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#.as_bytes()).unwrap();
        assert_eq!(last().0, SessionStatus::Working);
    }

    #[test]
    fn claude_hook_appends_status_with_the_message() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let stdin = r#"{"hook_event_name":"Notification","message":"Claude needs your permission","notification_type":"permission_prompt"}"#;
        run(&args(&["--session", file.to_str().unwrap(), "--claude", "Notification"]), stdin.as_bytes()).unwrap();
        run(&args(&["--session", file.to_str().unwrap(), "--claude", "Stop"]), "{}".as_bytes()).unwrap();
        let records = read(&file).unwrap();
        assert_eq!(
            records[0].event,
            SessionEvent::Status {
                status: SessionStatus::NeedsYou,
                detail: Some("Claude needs your permission".into())
            }
        );
        assert_eq!(
            records[1].event,
            SessionEvent::Status { status: SessionStatus::Ready, detail: Some("Stop".into()) }
        );
    }

    #[test]
    fn claude_hook_records_the_transcript_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let stdin = r#"{"hook_event_name":"Stop","transcript_path":"/h/.claude/projects/x/abc.jsonl"}"#;
        for _ in 0..2 {
            run(&args(&["--session", file.to_str().unwrap(), "--claude", "Stop"]), stdin.as_bytes()).unwrap();
        }
        let records = read(&file).unwrap();
        let transcripts: Vec<_> =
            records.iter().filter(|record| matches!(record.event, SessionEvent::Transcript { .. })).collect();
        assert_eq!(transcripts.len(), 1);
        assert_eq!(records.len(), 3);
    }

    #[test]
    fn devin_events_map_to_statuses() {
        let none = Value::Null;
        let status = |event: &str, payload: &Value| devin_status(event, payload).map(|(status, _)| status);
        assert_eq!(status("SessionStart", &none), Some(SessionStatus::Idle));
        assert_eq!(status("UserPromptSubmit", &json!({"prompt": "hi"})), Some(SessionStatus::Working));
        assert_eq!(status("PreToolUse", &json!({"tool_name": "exec"})), Some(SessionStatus::Working));
        assert_eq!(status("PostToolUse", &json!({"tool_name": "exec"})), Some(SessionStatus::Working));
        assert_eq!(status("PostCompaction", &none), Some(SessionStatus::Working));
        assert_eq!(status("PermissionRequest", &json!({"tool_name": "exec"})), Some(SessionStatus::NeedsYou));
        assert_eq!(status("Stop", &json!({"stop_hook_active": false})), Some(SessionStatus::Ready));
        for ignored in ["SessionTitle", "SessionEnd", "Notification", "StopFailure"] {
            assert_eq!(status(ignored, &none), None, "{ignored}");
        }
        assert_eq!(
            devin_status("PermissionRequest", &json!({"tool_name": "exec", "tool_input": {"command": "rm -rf x"}})),
            Some((SessionStatus::NeedsYou, "exec".into()))
        );
        let ask = json!({"tool_name": "ask_user_question", "tool_input": {"question": "Which port?"}});
        assert_eq!(devin_status("PreToolUse", &ask), Some((SessionStatus::NeedsYou, "Which port?".into())));
        let asks = json!({"tool_name": "ask_user_question", "tool_input": {"questions": [{"question": "Ship it?"}]}});
        assert_eq!(devin_status("PreToolUse", &asks), Some((SessionStatus::NeedsYou, "Ship it?".into())));
        let bare = json!({"tool_name": "ask_user_question"});
        assert_eq!(devin_status("PreToolUse", &bare), Some((SessionStatus::NeedsYou, "ask_user_question".into())));
        // Answered: the tool's PostToolUse moves the tab back to Working.
        assert_eq!(status("PostToolUse", &bare), Some(SessionStatus::Working));
    }

    #[test]
    fn devin_hook_appends_status_and_prints_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let session = file.to_str().unwrap();
        let devin = |event: &str, stdin: &str| run(&args(&["--session", session, "--devin", event]), stdin.as_bytes()).unwrap();
        assert_eq!(devin("UserPromptSubmit", r#"{"session_id":"d","prompt_id":"p","prompt":"hi"}"#), HookOutput::default());
        let asked = devin("PreToolUse", r#"{"session_id":"d","tool_name":"ask_user_question","tool_input":{"question":"Which port?"}}"#);
        assert_eq!(asked, HookOutput::default(), "Loomfox never answers for the person");
        assert_eq!(
            read(&file).unwrap().last().unwrap().event,
            SessionEvent::Status { status: SessionStatus::NeedsYou, detail: Some("Which port?".into()) }
        );
        assert_eq!(devin("PermissionRequest", r#"{"tool_name":"exec"}"#), HookOutput::default());
        assert_eq!(latest_status(&read(&file).unwrap()), Some(SessionStatus::NeedsYou));
        devin("Stop", r#"{"stop_hook_active":false}"#);
        assert_eq!(latest_status(&read(&file).unwrap()), Some(SessionStatus::Ready));
        // Events with no status leave nothing, and bad stdin is no error.
        let before = read(&file).unwrap().len();
        devin("SessionTitle", r#"{"title":"x"}"#);
        devin("SessionEnd", r#"{"reason":"exit"}"#);
        devin("PostToolUse", "not json");
        assert_eq!(read(&file).unwrap().len(), before + 1);
    }

    #[test]
    fn codex_turn_complete_is_ready() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let payload = r#"{"type":"agent-turn-complete","thread-id":"t","turn-id":"1","cwd":"/x","input-messages":["hi"],"last-assistant-message":"Done."}"#;
        run(&args(&["--session", file.to_str().unwrap(), "--codex", payload]), "".as_bytes()).unwrap();
        run(&args(&["--session", file.to_str().unwrap(), "--codex", r#"{"type":"other"}"#]), "".as_bytes()).unwrap();
        // Codex 0.174 naming the thread mid-turn (its last-assistant-message as seen in a real
        // session): not the turn's end, so nothing is written and no mail is offered.
        let title = r#"{"type":"agent-turn-complete","thread-id":"t","turn-id":"1","last-assistant-message":"{\"title\":\"Assign Kai README update\"}"}"#;
        let named = run(&args(&["--session", file.to_str().unwrap(), "--codex", title]), "".as_bytes()).unwrap();
        assert_eq!(named.deliver_to, None);
        // An answer that merely mentions a title is a real turn end.
        assert!(!names_the_thread(r#"{"title":"x","body":"y"}"#) && !names_the_thread("The title is \"x\"."));
        // Its thread id is noted once, as the conversation a lost session resumes.
        let records = read(&file).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].event, SessionEvent::Conversation { id: "t".into() });
        assert_eq!(crate::session::conversation(&records).as_deref(), Some("t"));
        assert_eq!(
            records[1].event,
            SessionEvent::Status { status: SessionStatus::Ready, detail: Some("Done.".into()) }
        );
    }

    #[test]
    fn explicit_status_and_bad_input() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let session = file.to_str().unwrap();
        run(&args(&["--session", session, "--status", "needs_you", "--detail", "look"]), "".as_bytes()).unwrap();
        assert_eq!(latest_status(&read(&file).unwrap()), Some(SessionStatus::NeedsYou));
        assert!(run(&args(&["--session", session, "--status", "sleepy"]), "".as_bytes()).is_err());
        assert!(run(&args(&["--status", "ready"]), "".as_bytes()).is_err());
        assert!(run(&args(&["--session"]), "".as_bytes()).is_err());
    }

    /// A fixture company with one dispatch (`dispatch:1`) running in `sessions/s.jsonl`.
    fn dispatch_fixture() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        use loomfox_core::dispatch::{Run, save};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("companies/co");
        let sessions = company.join("projects/p/sessions");
        std::fs::create_dir_all(sessions.join("runs")).unwrap();
        let file = sessions.join("s.jsonl");
        std::fs::write(&file, "").unwrap();
        save(&Run {
            n: 1,
            project: "p".into(),
            task: None,
            worker: None,
            by: None,
            goal: None,
            channel: None,
            agent: "claude".into(),
            session_id: "s".into(),
            session_file: file.clone(),
            started: String::new(),
            ended: None,
            ended_how: None,
            owner: None,
            memory_base: None,
            memory: None,
            memory_conflict: None,
            conversation: None,
            not_resumable: None,
            reported_conversation: None,
            ids_kept: false,
            folder: None,
            hook_token: None,
            file: sessions.join("runs/1.toml"),
        })
        .unwrap();
        (dir, company, file)
    }

    fn post(company: &Path, body: &str) {
        use loomfox_core::mail::{Kind, Mailbox, NewMail, post};
        let new = NewMail {
            from: "dispatch:2".into(),
            from_name: "Fern".into(),
            to: "dispatch:1".into(),
            kind: Kind::Message,
            subject: "API".into(),
            body: body.into(),
            reply_to: None,
            task: None,
            interrupt: false,
        };
        post(company, &Mailbox::Dispatch(1), new).unwrap();
    }

    #[test]
    fn stop_hands_waiting_mail_over_once_and_never_holds_an_empty_turn() {
        use loomfox_core::mail::{Mailbox, delivered, waiting};
        let (_dir, company, file) = dispatch_fixture();
        let session = file.to_str().unwrap();
        let stop = |active: bool| {
            let stdin = format!(r#"{{"hook_event_name":"Stop","stop_hook_active":{active}}}"#);
            run(&args(&["--session", session, "--claude", "Stop"]), stdin.as_bytes()).unwrap()
        };

        // Nothing waiting: the turn ends as usual.
        assert_eq!(stop(false).print, None);
        assert_eq!(latest_status(&read(&file).unwrap()), Some(SessionStatus::Ready));

        // Mail waiting: the turn is held with the mail as its reason, and the mail is delivered.
        post(&company, "The login route moved to /v2/login.");
        let printed = stop(false).print.expect("held for the mail");
        let decision: Value = serde_json::from_str(&printed).unwrap();
        assert_eq!(decision["decision"], "block");
        let reason = decision["reason"].as_str().unwrap();
        assert!(reason.contains("/v2/login") && reason.contains("Fern") && reason.contains("not by the user"));
        assert!(waiting(&company, &Mailbox::Dispatch(1)).is_empty());
        assert_eq!(delivered(&company, &Mailbox::Dispatch(1)).len(), 1);
        assert_eq!(latest_status(&read(&file).unwrap()), Some(SessionStatus::Working));

        // The turn that reads it ends with stop_hook_active set and nothing new: never held again.
        for _ in 0..3 {
            assert_eq!(stop(true).print, None);
        }
        assert_eq!(latest_status(&read(&file).unwrap()), Some(SessionStatus::Ready));

        // New mail during that turn is still handed over, once.
        post(&company, "One more thing.");
        assert!(stop(true).print.is_some());
        assert_eq!(stop(true).print, None);
    }

    #[test]
    fn stop_never_holds_a_session_that_isnt_a_running_dispatch() {
        use loomfox_core::dispatch::{read as read_run, save};
        let (dir, company, file) = dispatch_fixture();
        // Another session in the same folder, not a dispatch: mail for dispatch 1 isn't its.
        let other = file.with_file_name("other.jsonl");
        post(&company, "hello");
        let held = run(&args(&["--session", other.to_str().unwrap(), "--claude", "Stop"]), "{}".as_bytes()).unwrap();
        assert_eq!(held.print, None);
        // A session file outside any company.
        let loose = dir.path().join("loose.jsonl");
        assert_eq!(run(&args(&["--session", loose.to_str().unwrap(), "--claude", "Stop"]), "{}".as_bytes()).unwrap().print, None);
        // The dispatch has finished: its late mail waits for `loomfox inbox`, it isn't forced in.
        let mut ended = read_run(&company.join("projects/p/sessions/runs/1.toml")).unwrap();
        ended.ended = Some("2026-12-07T00:00:00Z".into());
        save(&ended).unwrap();
        assert_eq!(run(&args(&["--session", file.to_str().unwrap(), "--claude", "Stop"]), "{}".as_bytes()).unwrap().print, None);
    }

    #[test]
    fn codex_turn_end_offers_delivery_and_claude_events_never_do() {
        let (_dir, _company, file) = dispatch_fixture();
        let session = file.to_str().unwrap();
        let done = run(&args(&["--session", session, "--codex", r#"{"type":"agent-turn-complete"}"#]), "".as_bytes()).unwrap();
        assert_eq!(done.deliver_to.as_deref(), Some(file.as_path()));
        let other = run(&args(&["--session", session, "--codex", r#"{"type":"other"}"#]), "".as_bytes()).unwrap();
        assert_eq!(other.deliver_to, None);
        let claude = run(&args(&["--session", session, "--claude", "Notification"]), "{}".as_bytes()).unwrap();
        assert_eq!(claude, HookOutput::default());
    }

    #[test]
    fn settings_and_notify_point_at_the_session() {
        let exe = Path::new("/Apps/Loom fox/loomfox");
        let session = Path::new("/p/sessions/a'b.jsonl");
        let settings = claude_settings(exe, session);
        let command = settings["hooks"]["Notification"][0]["hooks"][0]["command"].as_str().unwrap();
        assert_eq!(
            command,
            r"'/Apps/Loom fox/loomfox' hook --session '/p/sessions/a'\''b.jsonl' --claude Notification"
        );
        assert_eq!(settings["hooks"]["Stop"][0]["hooks"][0]["type"], "command");
        assert_eq!(settings["hooks"].as_object().unwrap().len(), CLAUDE_HOOKS.len());

        let notify = codex_notify_override(exe, Path::new("/p/s.jsonl"));
        assert_eq!(notify, r#"notify=["/Apps/Loom fox/loomfox","hook","--session","/p/s.jsonl","--codex"]"#);
    }
}
