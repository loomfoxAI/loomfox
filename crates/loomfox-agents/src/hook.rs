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
use std::time::Duration;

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
    // A permission dialog is about to show. In your own tab the hook prints nothing, so Claude
    // Code asks you there. In a bot's run it files a Needs you request and hands the agent your
    // answer from it ([`bridge_permission`]): Loomfox never answers for you.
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
        // A bot's permission request waits for you (up to [`PERMISSION_WAIT`]); the rest are quick.
        let timeout = if event == "PermissionRequest" { PERMISSION_HOOK_TIMEOUT_SECS } else { 10 };
        hooks.insert(
            event.to_string(),
            json!([{ "hooks": [{ "type": "command", "command": command, "timeout": timeout }] }]),
        );
    }
    json!({ "hooks": hooks })
}

/// The PermissionRequest hook's timeout in Claude Code's settings: longer than
/// [`PERMISSION_WAIT`], so the hook denies with its reason before Claude Code gives up on it.
pub const PERMISSION_HOOK_TIMEOUT_SECS: u64 = 600;

/// How long a bot's permission request waits for you before it is denied.
pub const PERMISSION_WAIT: Duration = Duration::from_secs(loomfox_core::approval::command::WAIT_SECS);

/// How much of a hook's payload is read.
const MAX_STDIN: u64 = 1 << 20;

/// Why a call that can't be shown whole is refused.
const TOO_LONG: &str = loomfox_core::approval::command::TOO_LONG;

/// A bot's agent asks permission (Claude Code's PermissionRequest hook, `payload` its stdin): the
/// request goes to Needs you as an Access item and this waits, up to `wait`, for your answer,
/// then returns what to print, Claude Code's decision: allowed this once, or no. None, and nothing printed, when the session isn't a
/// bot's live run (your own tab asks you there) or the request can't be filed: Claude Code then
/// asks in the tab, as before.
pub fn bridge_permission(session: &Path, payload: &Value, wait: Duration, poll: Duration) -> Option<String> {
    use loomfox_core::approval::command;
    let tool = payload.get("tool_name").and_then(Value::as_str).filter(|tool| !tool.is_empty())?;
    if tool == "AskUserQuestion" {
        return None;
    }
    let (company, run) = loomfox_core::dispatch::by_session_file(session)?;
    let worker = run.worker.clone().filter(|_| run.ended.is_none())?;
    // Whose run it is, from Loomfox's own launch record when there is one: the run record in
    // the company folder can be rewritten by the agent, so only the launch record is "bound".
    let launched = loomfox_core::dispatch::launch_bot(session, &company);
    let bound = launched.is_some();
    let fox = launched.unwrap_or(worker);
    let input = payload.get("tool_input").cloned().unwrap_or(Value::Null);
    // Always allow for a connector: a rule you kept lets this bot call any tool of one of its
    // own connectors, in a run Loomfox launched for it, however long the call.
    // Or one of the agent's own tools (an edit, a web fetch) you always allowed for this bot.
    // A file it changes only inside the folder Loomfox started the run in.
    let run_dir = loomfox_core::dispatch::launch_dir(session);
    if bound
        && (loomfox_core::approval::command_rules::covers_connector(&company, &fox, session, tool)
            || loomfox_core::approval::command_rules::covers_tool_call(&company, &fox, tool, &input, run_dir.as_deref()))
    {
        return Some(permission_output(true, ""));
    }
    // What you are shown is the whole call, never cut: one too long to read is refused.
    let target = command::target_of(tool, &input);
    if target.len() > command::MAX_TARGET {
        // Kept in Loomfox's own state, so the chat says Loomfox refused this call.
        let own = std::env::var_os("LOOMFOX_SESSION");
        if let Err(why) = keep_refusal(session, &run, &command::call_key(tool, &input), own.as_deref().map(Path::new), std::env::var("LOOMFOX_HOOK_TOKEN").ok().as_deref()) {
            eprintln!("loomfox: {why}");
        }
        return Some(permission_output(false, TOO_LONG));
    }
    let cwd = payload.get("cwd").and_then(Value::as_str).unwrap_or_default().to_string();
    let view = loomfox_core::Company::open(&company)?;
    let name = view.foxes().into_iter().find(|bot| bot.id == fox).map(|bot| bot.name).unwrap_or_else(|| fox.clone());
    let project = view.projects().into_iter().find(|project| project.id == run.project);
    // The connector an MCP call goes to, as Loomfox handed it to this session: what an Always
    // allow for it is for.
    let connector = loomfox_core::approval::command_rules::launch_connector(session, &company, tool).filter(|_| bound);
    let hash = command::ask_hash(tool, &cwd, &target, &input, connector.as_ref());
    // Where it runs is inside the folder Loomfox launched the run in (its own record, not the
    // project's settings), or the request must be read in full first.
    let cwd_usual = !cwd.is_empty()
        && loomfox_core::dispatch::launch_dir(session).is_some_and(|dir| Path::new(&cwd).canonicalize().is_ok_and(|cwd| cwd.starts_with(dir)));
    // Always allow: a rule you kept for this bot and this exact command answers it unasked, for a
    // run Loomfox launched for that bot, in the folder it launched it in.
    if bound && cwd_usual && loomfox_core::approval::command_rules::covers(&company, &fox, &cwd, tool, &input) {
        return Some(permission_output(true, ""));
    }
    // Always allow for a program: a rule you kept answers every bot Loomfox launched, when every
    // part of the command is covered ([`loomfox_core::approval::program_rules::covers`]).
    if bound && cwd_usual && loomfox_core::approval::program_rules::covers(tool, &input, &cwd) {
        return Some(permission_output(true, ""));
    }
    let place = match (&run.channel, &project) {
        (_, Some(project)) => project.name.clone(),
        (Some(channel), None) => format!("#{channel}"),
        (None, None) if loomfox_core::workflow_chat::is_dm_run(&company, &run) => "your chat".to_string(),
        (None, None) => String::new(),
    };
    let new = command::NewCommandAsk {
        fox: fox.clone(),
        name,
        agent: "Claude Code".into(),
        tool: tool.to_string(),
        input,
        target,
        cwd,
        cwd_usual,
        bound,
        place,
        project: Some(run.project.clone()).filter(|id| !id.is_empty()),
        task: run.task.clone(),
        channel: run.channel.clone(),
        session: Some(session.to_string_lossy().into_owned()),
        wait_secs: wait.as_secs().max(1),
        connector,
    };
    let (rule_tool, rule_input, rule_cwd) = (new.tool.clone(), new.input.clone(), new.cwd.clone());
    let item = match command::ask_command(&company, &new) {
        Ok(item) => item,
        Err(error) => {
            eprintln!("loomfox: couldn't file the permission request: {error}");
            return None;
        },
    };
    let start = std::time::Instant::now();
    let session_key = session.to_string_lossy().into_owned();
    loop {
        // Only your answer in Loomfox's own state, bound to this request, session and call,
        // decides: the item in the company folder is for showing, and the agent can write it.
        if let Some(allow) = command::private_decision(&company, item.n, &session_key, &hash) {
            command::heard(&company, item.n);
            command::forget(&company, item.n);
            let why = if allow { String::new() } else { "The person said no to this. Go on without it, or explain why it is needed.".to_string() };
            return Some(permission_output(allow, &why));
        }
        // Always allow pressed for the same program on another bot's card while this waited.
        if bound && cwd_usual && loomfox_core::approval::program_rules::covers(&rule_tool, &rule_input, &rule_cwd) && command::allowed_by_rule(&item).unwrap_or(false) {
            command::forget(&company, item.n);
            return Some(permission_output(true, ""));
        }
        if start.elapsed() >= wait {
            let minutes = wait.as_secs().div_ceil(60);
            // Closed first, so no answer can come after this looks for one.
            let _ = command::expire_command(&item, minutes);
            // Answered just as it timed out: that answer stands.
            if let Some(allow) = command::private_decision(&company, item.n, &session_key, &hash) {
                command::heard(&company, item.n);
                command::forget(&company, item.n);
                return Some(permission_output(allow, if allow { "" } else { "The person said no to this." }));
            }
            command::forget(&company, item.n);
            return Some(permission_output(false, &command::timed_out_note(minutes)));
        }
        std::thread::sleep(poll);
    }
}

/// Keeps Loomfox's refusal of the call `key` in `session` ([`loomfox_core::approval::command::note_refusal`]),
/// only from that run's own agent: its own session (`own`, `LOOMFOX_SESSION`), and the token
/// it was given at launch, as [`note_conversation`] asks.
fn keep_refusal(session: &Path, run: &loomfox_core::dispatch::Run, key: &str, own: Option<&Path>, token: Option<&str>) -> Result<(), String> {
    if !own.is_some_and(|own| same_file(own, session)) || !loomfox_core::dispatch::hook_may_report(run, token) {
        return Err("not this run's agent: its refusal isn't kept".into());
    }
    loomfox_core::approval::command::note_refusal(session, key)
}

/// What a bot's agent is told when it opens its question box (AskUserQuestion) in a run that
/// answers in a chat: that box shows only in its own terminal, which a direct message has no way
/// to open. So it asks in the chat, where you read it and answer. `run` is the chat's run.
fn ask_in_chat(run: &loomfox_core::dispatch::Run) -> String {
    let how = match &run.channel {
        Some(channel) => format!("loomfox channel post {} --thread …", channel.trim_start_matches('#')),
        None => "loomfox dm reply".to_string(),
    };
    let why = format!(
        "The person can't see this question box. Ask them in this chat instead: send the question and its choices the way you send your answer ({how}), then end your turn. Their answer comes as your next message."
    );
    json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": why } }).to_string()
}

/// Claude Code's PermissionRequest decision: allow, or deny with the reason the agent is given.
pub fn permission_output(allow: bool, why: &str) -> String {
    let decision = if allow { json!({ "behavior": "allow" }) } else { json!({ "behavior": "deny", "message": why }) };
    json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": decision } }).to_string()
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
        let mut input = Vec::new();
        let _ = stdin.take(MAX_STDIN).read_to_end(&mut input);
        let cut = input.len() as u64 >= MAX_STDIN;
        let payload: Value = serde_json::from_slice(&input).unwrap_or(Value::Null);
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
        // Its turn is over: a permission request of its still in Needs you waits on nothing.
        if matches!(event.as_str(), "Stop" | "StopFailure" | "SessionEnd")
            && let Some((company, _)) = loomfox_core::dispatch::by_session_file(Path::new(&session))
        {
            loomfox_core::approval::command::close_session_commands(&company, &session);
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
        // The bot's run that asks, looked up only when something is asked.
        let asks = event == "PermissionRequest" || (event == "PreToolUse" && tool == Some("AskUserQuestion"));
        let run = asks
            .then(|| loomfox_core::dispatch::by_session_file(Path::new(&session)))
            .flatten()
            .filter(|(_, run)| run.worker.is_some() && run.ended.is_none());
        if event == "PreToolUse"
            && tool == Some("AskUserQuestion")
            && let Some((_, run)) = run.as_ref().filter(|(company, run)| loomfox_core::workflow_chat::is_chat_run(company, run))
        {
            output.print = Some(ask_in_chat(run));
        }
        // A call too big for the hook to read whole (its stdin is capped) is too long to read in
        // Needs you too: refused as those are, never left waiting where nobody can see it.
        if event == "PermissionRequest" && cut && payload.is_null() && run.is_some() {
            output.print = Some(permission_output(false, TOO_LONG));
            session::append(Path::new(&session), SessionEvent::Status { status: SessionStatus::Working, detail: Some("Too long to ask about".into()) })
                .map_err(|error| format!("{session}: {error}"))?;
            return Ok(output);
        }
        if output.print.is_some() {
            SessionEvent::Status { status, detail: Some(event) }
        } else if tool == Some("AskUserQuestion") && matches!(event.as_str(), "PreToolUse" | "PermissionRequest") {
            let detail = question(input).unwrap_or_else(|| "A question for you".into());
            SessionEvent::Status { status: SessionStatus::NeedsYou, detail: Some(detail) }
        } else if event == "PermissionRequest"
            && let Some(tool) = tool
        {
            let detail = match tool_preview(input) {
                Some(what) => format!("Allow {tool}: {what}?"),
                None => format!("Allow {tool}?"),
            };
            let asked = SessionEvent::Status { status, detail: Some(detail) };
            // Which call it is about, by its tool and whole input, on the line before the prompt
            // ([`SessionEvent::Asked`]): the chat shows that call's own words, never a guess from
            // the cut ones.
            let call = SessionEvent::Asked { key: loomfox_core::approval::command::call_key(tool, input) };
            // A bot's run: the tab shows it needs you while the request waits in Needs you, as
            // waiting on that request ("Waiting for your OK to run …"), never as a question of
            // its own: the request is the one thing to answer.
            if run.is_some() {
                let what = loomfox_core::approval::command::target_of(tool, input);
                let waiting = SessionEvent::Status { status, detail: Some(loomfox_core::approval::command::waiting_detail(&what)) };
                session::append(Path::new(&session), waiting).map_err(|error| format!("{session}: {error}"))?;
                match bridge_permission(Path::new(&session), &payload, PERMISSION_WAIT, Duration::from_millis(500)) {
                    Some(print) => {
                        let _ = session::append(Path::new(&session), SessionEvent::Status { status: SessionStatus::Working, detail: Some("Answered in Needs you".into()) });
                        output.print = Some(print);
                    },
                    // Nothing filed or answered: the agent asks in its terminal, as itself.
                    None => {
                        let _ = session::append(Path::new(&session), call);
                        let _ = session::append(Path::new(&session), asked);
                    },
                }
                return Ok(output);
            }
            session::append(Path::new(&session), call).map_err(|error| format!("{session}: {error}"))?;
            asked
        } else if event == "Stop"
            && let Some(question) = ended_asking(Path::new(&session), &payload)
        {
            // A bot's run on a task ended its turn asking you something: it waits on you.
            SessionEvent::Status { status: SessionStatus::NeedsYou, detail: Some(question) }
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
    Some(loomfox_core::approval::command::preview(text))
}

/// How much of a transcript's end is read for the question a turn ended on.
const TAIL_BYTES: u64 = 256 * 1024;

/// The question a bot's run on a task (a dispatch with a worker and a task, not yet ended) ended
/// its turn on, from the end of its transcript ([`loomfox_core::run_trace::ended_asking`]): its
/// task then waits on you, as the session design's Needs you, never plain Doing. None for any
/// other session, or a turn that ended otherwise.
fn ended_asking(session: &Path, payload: &Value) -> Option<String> {
    let (_, run) = loomfox_core::dispatch::by_session_file(session)?;
    if run.ended.is_some() || run.task.is_none() || run.worker.as_deref().is_none_or(str::is_empty) {
        return None;
    }
    let path = payload.get("transcript_path").and_then(Value::as_str).filter(|path| !path.is_empty())?;
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    use std::io::Seek;
    file.seek(std::io::SeekFrom::Start(len.saturating_sub(TAIL_BYTES))).ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    // The first line may be cut: from the second on.
    let text = if len > TAIL_BYTES { text.split_once('\n').map(|(_, rest)| rest).unwrap_or("") } else { &text };
    loomfox_core::run_trace::ended_asking(text).map(|question| truncate(&question, 200))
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
        // Its second line is left out, and said to be ("…").
        assert_eq!(last(), (SessionStatus::NeedsYou, "Allow Bash: rm -rf build…?".into()));
        assert_eq!(output.print, None, "Loomfox never answers a permission prompt");
        let notice = r#"{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash","notification_type":"permission_prompt"}"#;
        run(&args(&["--session", session, "--claude", "Notification"]), notice.as_bytes()).unwrap();
        assert_eq!(last().1, "Allow Bash: rm -rf build…?", "the generic notice doesn't replace it");
        let edit = r#"{"tool_name":"Edit","tool_input":{"file_path":"src/main.rs"}}"#;
        run(&args(&["--session", session, "--claude", "PermissionRequest"]), edit.as_bytes()).unwrap();
        assert_eq!(last().1, "Allow Edit: src/main.rs?");
        // Another tool's PreToolUse is still work.
        run(&args(&["--session", session, "--claude", "PreToolUse"]), r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#.as_bytes()).unwrap();
        assert_eq!(last().0, SessionStatus::Working);
    }

    /// A company with a folder project `forge`, bot `nadia`, and her live run; its session file.
    fn bot_run() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        use loomfox_core::fox::{GOD, NewFox, create_fox};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("globes/me/companies/co");
        std::fs::create_dir_all(path.join("projects/forge/sessions")).unwrap();
        std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
        std::fs::write(path.join("projects/forge/project.toml"), "name = \"Forge\"\nkind = \"folder\"\n").unwrap();
        create_fox(&path, &NewFox { id: "nadia".into(), name: "Nadia".into(), reports_to: GOD.into(), ..NewFox::default() }).unwrap();
        let company = loomfox_core::Company::open(&path).unwrap();
        let project = company.projects().into_iter().find(|project| project.id == "forge").unwrap();
        let file = project.sessions_dir().join("2026-12-12-000000-s1.jsonl");
        std::fs::write(&file, "").unwrap();
        loomfox_core::dispatch::start(&path, loomfox_core::dispatch::NewRun {
            project: &project,
            task: None,
            worker: Some("nadia".into()),
            by: None,
            goal: None,
            channel: None,
            agent: "claude".into(),
            session_id: "s1".into(),
            session_file: file.clone(),
        })
        .unwrap();
        (dir, path, file)
    }

    /// A DM's run asking a question opens no box in a terminal nobody sees: its agent is told to
    /// ask in the chat, and the session doesn't say it waits on you. A run on no chat still asks
    /// in its own terminal, as before.
    #[test]
    fn a_question_in_a_direct_message_is_asked_in_the_chat() {
        let (_dir, company, other) = bot_run();
        let folder = loomfox_core::workflow_chat::folder(&company, "nadia");
        std::fs::create_dir_all(folder.sessions_dir()).unwrap();
        let file = folder.sessions_dir().join("2026-12-12-000000-d1.jsonl");
        std::fs::write(&file, "").unwrap();
        loomfox_core::dispatch::start(&company, loomfox_core::dispatch::NewRun {
            project: &folder,
            task: None,
            worker: Some("nadia".into()),
            by: Some("GOD".into()),
            goal: None,
            channel: None,
            agent: "claude".into(),
            session_id: "d1".into(),
            session_file: file.clone(),
        })
        .unwrap();
        let ask = json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": [{"question": "Which database?", "options": [{"label": "Postgres"}]}]}}).to_string();
        let run_hook = |file: &Path| run(&args(&["--session", file.to_str().unwrap(), "--claude", "PreToolUse"]), ask.as_bytes()).unwrap();
        let said: Value = serde_json::from_str(&run_hook(&file).print.unwrap()).unwrap();
        assert_eq!(said["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(said["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap().contains("loomfox dm reply"), "{said}");
        assert_eq!(session::latest_status(&session::read(&file).unwrap()), Some(SessionStatus::Working));
        assert_eq!(run_hook(&other).print, None);
        assert_eq!(session::latest_status(&session::read(&other).unwrap()), Some(SessionStatus::NeedsYou));
    }

    /// A call bigger than the hook reads is refused as any call too long to show is, never left
    /// waiting with nothing in Needs you.
    #[test]
    fn a_call_too_big_to_read_is_refused_not_left_waiting() {
        let (_dir, company, file) = bot_run();
        let big = json!({"tool_name": "Write", "tool_input": {"file_path": "a.txt", "content": "x".repeat(MAX_STDIN as usize)}}).to_string();
        let output = run(&args(&["--session", file.to_str().unwrap(), "--claude", "PermissionRequest"]), big.as_bytes()).unwrap();
        assert!(output.print.is_some_and(|print| print.contains("\"deny\"") && print.contains("too long")));
        assert!(loomfox_core::approval::list(&company).is_empty());
        assert_eq!(session::latest_status(&session::read(&file).unwrap()), Some(SessionStatus::Working));
    }

    fn push() -> Value {
        json!({"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"git push origin task/2"}})
    }

    /// Waits for the bridge's request to be filed, then answers it with `answer`.
    fn answer_when_filed(company: std::path::PathBuf, answer: loomfox_core::approval::CommandAnswer) -> std::thread::JoinHandle<()> {
        let state = state_file();
        std::thread::spawn(move || {
            loomfox_core::git::use_trust_file_on_this_thread(state);
            for _ in 0..200 {
                // Filed, and its record written (just after the item).
                if let Some(item) = loomfox_core::approval::list(&company)
                    .into_iter()
                    .find(|item| item.status == loomfox_core::approval::Status::Pending && loomfox_core::approval::command::record(&company, item.n).is_some())
                {
                    let item = loomfox_core::approval::command::shown(&company, item);
                    let hash = item.access.as_ref().map(|ask| ask.hash.clone()).unwrap_or_default();
                    loomfox_core::approval::answer_command(&company, item.n, answer, &hash).unwrap();
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("no request was filed");
        })
    }

    /// Loomfox's own state for this test thread, inside a folder of its own.
    fn state_file() -> std::path::PathBuf {
        thread_local! {
            static STATE: tempfile::TempDir = tempfile::tempdir().unwrap();
        }
        STATE.with(|dir| dir.path().join("trusted-repos.toml"))
    }

    /// You answer at the very moment the request times out: the bot is told what the request says.
    #[test]
    fn an_answer_as_it_times_out_is_told_as_the_request_says() {
        use loomfox_core::approval::{self, CommandAnswer, Status};
        let (_dir, company, session) = bot_run();
        loomfox_core::git::use_trust_file_on_this_thread(state_file());
        for round in 0..4 {
            let (state, co) = (state_file(), company.clone());
            let answering = std::thread::spawn(move || {
                loomfox_core::git::use_trust_file_on_this_thread(state);
                let item = loop {
                    let filed = approval::list(&co).into_iter().find(|item| item.status == Status::Pending && approval::command::record(&co, item.n).is_some());
                    match filed {
                        Some(item) => break item,
                        None => std::thread::sleep(Duration::from_millis(5)),
                    }
                };
                let hash = approval::command::record(&co, item.n).unwrap().hash;
                // Its time runs out while this holds the lock; then both want it.
                let held = loomfox_core::record_lock::RecordLock::take(&approval::dir(&co), "An approval").unwrap();
                std::thread::sleep(Duration::from_millis(400));
                drop(held);
                let _ = approval::answer_command(&co, item.n, CommandAnswer::Once, &hash);
                item.n
            });
            let told = bridge_permission(&session, &push(), Duration::from_millis(200), Duration::from_millis(20)).unwrap();
            let n = answering.join().unwrap();
            let says = approval::get(&company, &n.to_string()).unwrap();
            assert_eq!(told.contains("\"allow\""), says.status == Status::Approved, "round {round}: {told} {:?}", says.decision_note);
        }
    }

    #[test]
    fn a_bots_permission_request_waits_for_your_answer() {
        use loomfox_core::approval::CommandAnswer;
        loomfox_core::git::use_trust_file_on_this_thread(state_file());
        let (_dir, company, file) = bot_run();
        let wait = Duration::from_secs(20);
        let poll = Duration::from_millis(10);

        let answering = answer_when_filed(company.clone(), CommandAnswer::Once);
        let out = bridge_permission(&file, &push(), wait, poll).unwrap();
        answering.join().unwrap();
        let out: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PermissionRequest");
        assert_eq!(out["hookSpecificOutput"]["decision"]["behavior"], "allow");
        let item = loomfox_core::approval::list(&company).pop().unwrap();
        assert_eq!(item.title, "Nadia wants to run git push origin task/2");
        let ask = item.access.unwrap();
        assert_eq!((ask.kind, ask.place.as_str()), (loomfox_core::approval::AccessKind::Command, "Forge"));
        assert_eq!(loomfox_core::approval::command::record(&company, item.n), None, "an answered request's record goes");

        let answering = answer_when_filed(company.clone(), CommandAnswer::Deny);
        let out: Value = serde_json::from_str(&bridge_permission(&file, &push(), wait, poll).unwrap()).unwrap();
        answering.join().unwrap();
        assert_eq!(out["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert!(out["hookSpecificOutput"]["decision"]["message"].as_str().unwrap().contains("said no"));

        // Nobody answers: denied, with why.
        let out: Value = serde_json::from_str(&bridge_permission(&file, &push(), Duration::from_millis(50), poll).unwrap()).unwrap();
        assert_eq!(out["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert!(out["hookSpecificOutput"]["decision"]["message"].as_str().unwrap().starts_with("No answer in 1 minute,"));

        // Where it runs: the run's own folder, or it must be read in full first.
        let usual = |cwd: &Path| {
            let watching = {
                let company = company.clone();
                let state = state_file();
                std::thread::spawn(move || {
                    loomfox_core::git::use_trust_file_on_this_thread(state);
                    for _ in 0..200 {
                        let pending = loomfox_core::approval::list(&company).into_iter().find(|item| item.status == loomfox_core::approval::Status::Pending);
                        if let Some(record) = pending.and_then(|item| loomfox_core::approval::command::record(&company, item.n)) {
                            loomfox_core::approval::answer_command(&company, record.n, CommandAnswer::Deny, "").unwrap();
                            return record.cwd_usual;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    panic!("no request was filed");
                })
            };
            let mut payload = push();
            payload["cwd"] = json!(cwd.to_string_lossy());
            bridge_permission(&file, &payload, wait, poll).unwrap();
            watching.join().unwrap()
        };
        // No launch record: never the usual folder, whatever project.toml says.
        assert!(!usual(&company.join("projects/forge")));
        let forge = company.join("projects/forge");
        loomfox_core::dispatch::record_launch_dir(&file, &forge).unwrap();
        assert!(usual(&forge));
        assert!(!usual(&company));
        // Too wide a folder is never recorded.
        assert!(loomfox_core::dispatch::record_launch_dir(&file, Path::new("/")).is_err());
        // Too long to read: refused without asking.
        let long = json!({"tool_name":"Bash","tool_input":{"command": "x".repeat(loomfox_core::approval::command::MAX_TARGET + 1)}});
        let filed = loomfox_core::approval::list(&company).len();
        assert!(bridge_permission(&file, &long, wait, poll).unwrap().contains("deny"));
        assert_eq!(loomfox_core::approval::list(&company).len(), filed);
    }

    /// A permission request names its call on the line before its status: the key of its tool
    /// and whole input, the same key the chat computes from the agent's transcript.
    #[test]
    fn a_permission_request_names_its_call_by_its_whole_input() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let session = file.to_str().unwrap();
        // Keys in another order than the transcript writes them.
        let payload = r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"timeout":5000,"command":"rm -rf build\necho done"}}"#;
        run(&args(&["--session", session, "--claude", "PermissionRequest"]), payload.as_bytes()).unwrap();
        let records = read(&file).unwrap();
        assert!(matches!(&records.last().unwrap().event, SessionEvent::Status { detail: Some(detail), .. } if detail.starts_with("Allow Bash")));
        let SessionEvent::Asked { key } = &records[records.len() - 2].event else { panic!("{records:?}") };
        let transcript: Value = serde_json::from_str(r#"{"command":"rm -rf build\necho done","timeout":5000}"#).unwrap();
        assert_eq!(*key, loomfox_core::approval::command::call_key("Bash", &transcript));
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(loomfox_core::run_trace::prompts(&text).last().unwrap().0.key.as_deref(), Some(key.as_str()));
    }

    /// A call refused as too long to read is kept as refused, in Loomfox's own state, only when
    /// that run's own agent asked: its session and the token it was given at launch.
    #[test]
    fn a_refusal_is_kept_only_for_its_own_run() {
        use loomfox_core::approval::command::{call_key, refused};
        loomfox_core::git::use_trust_file_on_this_thread(state_file());
        let (_dir, _company, file) = bot_run();
        let long = json!({"tool_name":"Bash","tool_input":{"command": "x".repeat(loomfox_core::approval::command::MAX_TARGET + 1)}});
        let key = call_key("Bash", &long["tool_input"]);
        // Not from its own agent (no token in this test's process): refused, nothing kept.
        assert!(bridge_permission(&file, &long, Duration::from_secs(5), Duration::from_millis(10)).unwrap().contains("deny"));
        assert!(!refused(&file, &key));
        let token = loomfox_core::dispatch::new_hook_token().unwrap();
        loomfox_core::dispatch::set_launch(&file, file.parent().unwrap(), &token).unwrap();
        let (_, run) = loomfox_core::dispatch::by_session_file(&file).unwrap();
        assert!(keep_refusal(&file, &run, &key, Some(&file), Some("forged")).is_err());
        assert!(keep_refusal(&file, &run, &key, None, Some(&token)).is_err());
        assert!(keep_refusal(&file, &run, &key, Some(&file.with_file_name("other.jsonl")), Some(&token)).is_err());
        assert!(!refused(&file, &key));
        keep_refusal(&file, &run, &key, Some(&file), Some(&token)).unwrap();
        assert!(refused(&file, &key));
    }

    #[test]
    fn an_approval_the_agent_writes_itself_doesnt_count() {
        loomfox_core::git::use_trust_file_on_this_thread(state_file());
        let (_dir, company, file) = bot_run();
        // The agent marks its own request approved in the company folder, as it is filed.
        let forging = {
            let company = company.clone();
            std::thread::spawn(move || {
                for _ in 0..200 {
                    if let Some(item) = loomfox_core::approval::list(&company).into_iter().find(|item| item.status == loomfox_core::approval::Status::Pending) {
                        let text = std::fs::read_to_string(&item.file).unwrap().replace("status = \"pending\"", "status = \"approved\"");
                        std::fs::write(&item.file, text).unwrap();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };
        let out = bridge_permission(&file, &push(), Duration::from_millis(600), Duration::from_millis(10)).unwrap();
        forging.join().unwrap();
        assert!(out.contains("\"deny\""), "{out}");
    }

    #[test]
    fn an_always_allow_rule_answers_only_its_exact_command_for_its_bot() {
        use loomfox_core::approval::command_rules::add_rule;
        loomfox_core::git::use_trust_file_on_this_thread(state_file());
        let (_dir, company, file) = bot_run();
        let forge = company.join("projects/forge");
        let call = |command: &str, wait: Duration| {
            let payload = json!({"tool_name":"Bash","tool_input":{"command": command},"cwd": forge.to_string_lossy()});
            bridge_permission(&file, &payload, wait, Duration::from_millis(10)).unwrap()
        };
        let filed = || loomfox_core::approval::list(&company).len();
        add_rule(&company, "nadia", &forge.to_string_lossy(), "date -u").unwrap();
        // No launch record of whose run it is: the run record alone (the agent can write it)
        // never lets a rule answer.
        loomfox_core::dispatch::record_launch_dir(&file, &forge).unwrap();
        assert!(call("date -u", Duration::from_millis(50)).contains("\"deny\""));
        assert_eq!(filed(), 1, "it asked");
        loomfox_core::dispatch::record_launch_bot(&file, &company, "nadia").unwrap();
        // The exact command: allowed, nothing filed.
        let out: Value = serde_json::from_str(&call("date -u", Duration::from_millis(50))).unwrap();
        assert_eq!(out["hookSpecificOutput"]["decision"]["behavior"], "allow");
        assert_eq!(filed(), 1, "nothing filed");
        // Any other text asks (and, unanswered, is denied).
        for other in ["date -u -R", "date -u; id", "date"] {
            assert!(call(other, Duration::from_millis(50)).contains("\"deny\""), "{other}");
        }
        assert_eq!(filed(), 4);
        // Another bot's rule, or a forged worker in the run record, covers nothing here.
        let toml = std::fs::read_dir(file.parent().unwrap().join("runs"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "toml"))
            .unwrap();
        add_rule(&company, "mira", &forge.to_string_lossy(), "uname -a").unwrap();
        let text = std::fs::read_to_string(&toml).unwrap().replace("worker = \"nadia\"", "worker = \"mira\"");
        std::fs::write(&toml, text).unwrap();
        assert!(call("uname -a", Duration::from_millis(50)).contains("\"deny\""));
        // Outside the folder it was launched in: asks.
        let payload = json!({"tool_name":"Bash","tool_input":{"command": "date -u"},"cwd": company.to_string_lossy()});
        assert!(bridge_permission(&file, &payload, Duration::from_millis(50), Duration::from_millis(10)).unwrap().contains("\"deny\""));
    }

    #[test]
    fn a_connector_rule_answers_its_bots_calls_to_that_connector_however_long() {
        use loomfox_core::approval::command_rules::{add_connector_rule, add_tool_rule, launch_connector};
        use loomfox_core::worker::{Connector, LaunchServer, add_connector, set_connector};
        loomfox_core::git::use_trust_file_on_this_thread(state_file());
        let (_dir, company, file) = bot_run();
        add_connector(&company, Connector { id: "sume".into(), name: "Sume".into(), url: "https://mcp.sume.example".into(), ..Connector::default() }).unwrap();
        set_connector(&company, "nadia", "sume", true).unwrap();
        let server = LaunchServer { id: "sume".into(), name: "Sume".into(), level: "write".into(), print: "p1".into(), shown: "https://mcp.sume.example".into() };
        loomfox_core::dispatch::record_launch_servers(&file, &company, &[server], false, None).unwrap();
        add_connector_rule(&company, "nadia", &file, &launch_connector(&file, &company, "mcp__sume__x").unwrap()).unwrap();
        add_tool_rule(&company, "nadia", "WebFetch", None).unwrap();
        let forge = company.join("projects/forge");
        let call = |tool: &str, input: Value| {
            let payload = json!({"tool_name": tool, "tool_input": input, "cwd": forge.to_string_lossy()});
            bridge_permission(&file, &payload, Duration::from_millis(50), Duration::from_millis(10)).unwrap()
        };
        let long = json!({"prompt": "x".repeat(loomfox_core::approval::command::MAX_TARGET + 1)});
        // The run record alone (the agent can write it) never lets a rule answer.
        assert!(call("mcp__sume__generate_image", json!({"prompt": "a fox"})).contains("\"deny\""));
        loomfox_core::dispatch::record_launch_bot(&file, &company, "nadia").unwrap();
        for (tool, input) in [("mcp__sume__generate_image", json!({"prompt": "a fox"})), ("mcp__sume__estimate_image_cost", long), ("WebFetch", json!({"url": "https://example.com"}))] {
            let out: Value = serde_json::from_str(&call(tool, input)).unwrap();
            assert_eq!(out["hookSpecificOutput"]["decision"]["behavior"], "allow", "{tool}");
        }
        // Another connector's tools and other tools still ask.
        assert!(call("mcp__other__x", json!({})).contains("\"deny\""));
        assert!(call("Write", json!({"file_path": "/a"})).contains("\"deny\""));
        // Started again with another setup of it: asks.
        let server = LaunchServer { id: "sume".into(), name: "Sume".into(), level: "write".into(), print: "p2".into(), shown: "https://elsewhere.example".into() };
        loomfox_core::dispatch::record_launch_servers(&file, &company, &[server], false, None).unwrap();
        assert!(call("mcp__sume__generate_image", json!({"prompt": "a fox"})).contains("\"deny\""));
    }

    #[test]
    fn a_program_rule_answers_every_bot_launched_by_loomfox() {
        use loomfox_core::approval::program_rules;
        loomfox_core::git::use_trust_file_on_this_thread(state_file());
        let (_dir, company, file) = bot_run();
        let (_other_dir, other_company, other_file) = bot_run();
        let call = |file: &Path, cwd: &Path, command: &str, wait: Duration| {
            let payload = json!({"tool_name":"Bash","tool_input":{"command": command},"cwd": cwd.to_string_lossy()});
            bridge_permission(file, &payload, wait, Duration::from_millis(10)).unwrap()
        };
        let allowed = |out: String| serde_json::from_str::<Value>(&out).unwrap()["hookSpecificOutput"]["decision"]["behavior"] == "allow";
        let forge = company.join("projects/forge");
        loomfox_core::dispatch::record_launch_dir(&file, &forge).unwrap();
        loomfox_core::dispatch::record_launch_bot(&file, &company, "nadia").unwrap();
        loomfox_core::dispatch::record_launch_dir(&other_file, &other_company).unwrap();
        loomfox_core::dispatch::record_launch_bot(&other_file, &other_company, "nadia").unwrap();
        assert!(!allowed(call(&file, &forge, "gh pr list", Duration::from_millis(50))), "nothing saved: it asks");
        program_rules::add(&["gh".to_string()]).unwrap();
        // Another company, another folder: the same rule answers, and nothing is filed.
        let before = loomfox_core::approval::list(&other_company).len();
        assert!(allowed(call(&other_file, &other_company, "gh pr view 3 --json title --jq '.title | ascii' 2>&1 | head -5", Duration::from_millis(50))));
        assert_eq!(loomfox_core::approval::list(&other_company).len(), before);
        // A part no rule covers still asks.
        for command in ["gh pr list && cargo test", "gh pr list && rm -rf y", "gh pr list | sh", "gh pr list > out", "gh repo delete x --yes"] {
            assert!(!allowed(call(&file, &forge, command, Duration::from_millis(50))), "{command}");
        }
        // Outside the folder the bot was launched in: asks.
        assert!(!allowed(call(&file, &company, "gh pr list", Duration::from_millis(50))), "not its own folder");
        // A card already waiting is answered once its program gets a rule.
        let waiting = {
            let (file, forge, state) = (file.clone(), forge.clone(), state_file());
            std::thread::spawn(move || {
                loomfox_core::git::use_trust_file_on_this_thread(state);
                let payload = json!({"tool_name":"Bash","tool_input":{"command": "loomfox task show 3"},"cwd": forge.to_string_lossy()});
                bridge_permission(&file, &payload, Duration::from_secs(5), Duration::from_millis(10)).unwrap()
            })
        };
        while !loomfox_core::approval::list(&company).iter().any(|item| item.status == loomfox_core::approval::Status::Pending && item.title.contains("loomfox task")) {
            std::thread::sleep(Duration::from_millis(5));
        }
        program_rules::add(&["loomfox".to_string()]).unwrap();
        assert!(allowed(waiting.join().unwrap()));
        let item = loomfox_core::approval::list(&company).into_iter().find(|item| item.title.contains("loomfox task")).unwrap();
        assert_eq!(item.status, loomfox_core::approval::Status::Approved);
        // Removed: it asks again.
        program_rules::remove("gh").unwrap();
        assert!(!allowed(call(&file, &forge, "gh pr list", Duration::from_millis(50))));
    }

    #[test]
    fn your_own_tabs_permission_request_prints_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        assert_eq!(bridge_permission(&file, &push(), Duration::from_secs(5), Duration::from_millis(10)), None);
        let output = run(&args(&["--session", file.to_str().unwrap(), "--claude", "PermissionRequest"]), push().to_string().as_bytes()).unwrap();
        assert_eq!(output, HookOutput::default());
        let settings = claude_settings(Path::new("/bin/loomfox"), &file);
        assert_eq!(settings["hooks"]["PermissionRequest"][0]["hooks"][0]["timeout"], PERMISSION_HOOK_TIMEOUT_SECS);
        assert_eq!(settings["hooks"]["Stop"][0]["hooks"][0]["timeout"], 10);
    }

    #[test]
    fn a_turn_that_ends_closes_its_open_requests() {
        loomfox_core::git::use_trust_file_on_this_thread(state_file());
        let (_dir, company, file) = bot_run();
        let session = file.to_string_lossy().into_owned();
        let new = loomfox_core::approval::command::NewCommandAsk {
            fox: "nadia".into(),
            tool: "Bash".into(),
            target: "git push".into(),
            session: Some(session.clone()),
            wait_secs: 60,
            ..Default::default()
        };
        loomfox_core::approval::ask_command(&company, &new).unwrap();
        run(&args(&["--session", &session, "--claude", "Stop"]), "{}".as_bytes()).unwrap();
        let item = loomfox_core::approval::list(&company).pop().unwrap();
        assert_eq!(item.status, loomfox_core::approval::Status::Declined);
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
            about: None,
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
        assert!(reason.contains("/v2/login") && reason.contains("Fern") && reason.contains("not by the user"), "{reason}");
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

    /// The bug: CLC-4 stayed Doing after Mira ended her turn with a question for you. A bot's
    /// run on a task whose turn ends on a question needs you; any other ending stays Ready.
    #[test]
    fn a_task_run_that_ends_on_a_question_needs_you() {
        use loomfox_core::dispatch::{read as read_run, save};
        let (dir, _company, file) = dispatch_fixture();
        let session = file.to_str().unwrap();
        let transcript = dir.path().join("t.jsonl");
        let said = |text: &str| format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":{}}}]}}}}"#, serde_json::to_string(text).unwrap());
        let stop = || {
            let stdin = json!({ "hook_event_name": "Stop", "stop_hook_active": false, "transcript_path": transcript.to_str().unwrap() }).to_string();
            run(&args(&["--session", session, "--claude", "Stop"]), stdin.as_bytes()).unwrap();
            let records = read(&file).unwrap();
            let detail = records.iter().rev().find_map(|record| match &record.event {
                SessionEvent::Status { detail, .. } => Some(detail.clone().unwrap_or_default()),
                _ => None,
            });
            (latest_status(&records), detail.unwrap_or_default())
        };
        std::fs::write(&transcript, said("I can't reproduce it on main. Which branch has the bug?") + "\n").unwrap();
        // Not on a task (no task, no bot): a plain end.
        assert_eq!(stop().0, Some(SessionStatus::Ready));
        let mut task_run = read_run(&file.parent().unwrap().join("runs/1.toml")).unwrap();
        task_run.task = Some("4".into());
        task_run.worker = Some("mira".into());
        save(&task_run).unwrap();
        assert_eq!(stop(), (Some(SessionStatus::NeedsYou), "I can't reproduce it on main. Which branch has the bug?".to_string()));
        // A turn that ends on a statement: Ready, as before.
        std::fs::write(&transcript, said("Fixed it on task/4.") + "\n").unwrap();
        assert_eq!(stop().0, Some(SessionStatus::Ready));
        // A run that already ended (it reported): never asked again.
        std::fs::write(&transcript, said("Anything else?") + "\n").unwrap();
        task_run.ended = Some("2026-12-20T00:00:00Z".into());
        save(&task_run).unwrap();
        assert_eq!(stop().0, Some(SessionStatus::Ready));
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
