//! Command requests: a bot's agent asks to run something its settings say to ask about ("Nadia
//! wants to run git push"). Its permission hook files the request ([`ask_command`]) and waits;
//! you answer in Needs you, the bell, a toast or a banner ([`answer_command`]); the hook reads
//! the answer ([`private_decision`]) and hands it to the agent. Nobody answers in time: the hook
//! denies it and says why ([`expire_command`]).
//!
//! Loomfox never answers for you: Allow once lets one call through, Deny says no, and Always
//! allow keeps a rule for each program the command runs ("gh") that has none yet
//! ([`super::program_rules`]), which the hook then answers from for every bot without asking
//! again. Rules for one bot's exact command kept before ([`super::command_rules`]) still hold.
//!
//! The agent can write the company folder, so nothing there is trusted. When the hook files a
//! request it also writes the whole call (tool, input, folder, bot, session, number and a hash
//! of the text) to Loomfox's own state folder ([`record`]). Every screen shows the request from
//! that record ([`shown`]); your press carries the hash of what it showed, and is refused if
//! the record says otherwise; your answer goes back to the hook through that state folder,
//! bound to the request, its session and the hash. The item in the company folder is only how
//! the request reaches Needs you.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{AccessKind, AccessRequest, Approval, Kind, NewApproval, Status, create, list, update};
use crate::time;

/// The note on a command request you allowed once.
pub const ALLOWED_ONCE: &str = "Allowed once";
/// The note on a command request you always allowed.
pub const ALWAYS_ALLOWED: &str = "Always allowed";
/// The note on a command request you denied.
pub const DENIED: &str = "Denied";
/// The start of the note on a command request nobody answered in time.
pub const TIMED_OUT: &str = "No answer in";
/// The note on a command request its agent stopped waiting on (its turn ended).
pub const GONE: &str = "The agent stopped waiting for this.";

/// The most a request may hold for you to read; a longer call is denied without asking.
pub const MAX_TARGET: usize = 64 * 1024;

/// Why a call too long to show you whole is refused without asking you: the agent is told so,
/// and the chat finds it in the call's result and shows it as refused, with this reason.
pub const TOO_LONG: &str = "This call is too long for the person to read in Needs you, so Loomfox said no. Split it into smaller steps.";

/// How a permission request names what it is about in its status line ("Allow Write: …?"): the
/// first line of `text`, trimmed, at most 80 characters. Anything left out (more characters, more
/// lines) ends it with "…", so a name that was cut can always be told from a whole one.
pub fn preview(text: &str) -> String {
    let first = text.lines().next().unwrap_or(text).trim();
    let shown = match first.char_indices().nth(80) {
        Some((end, _)) => format!("{}…", &first[..end]),
        None => first.to_string(),
    };
    if first != text && !shown.ends_with('…') { format!("{shown}…") } else { shown }
}

/// A session file as its calls' records name it: its real folder and its name, the same before
/// the file is first written as after.
fn session_key(session: &Path) -> String {
    match (session.parent().and_then(|dir| dir.canonicalize().ok()), session.file_name()) {
        (Some(dir), Some(name)) => dir.join(name).to_string_lossy().into_owned(),
        _ => canonical(session),
    }
}

/// `value` as JSON with every object's keys in order, however it was parsed: serde_json keeps
/// them as written when a build turns on its `preserve_order` (gpui does, in the app).
fn sorted_json(value: &serde_json::Value, out: &mut String) {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (n, key) in keys.into_iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                sorted_json(&map[key.as_str()], out);
            }
            out.push('}');
        },
        Value::Array(items) => {
            out.push('[');
            for (n, item) in items.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                sorted_json(item, out);
            }
            out.push(']');
        },
        other => out.push_str(&other.to_string()),
    }
}

/// What names one call exactly, wherever it is read (the hook's PermissionRequest, the agent's
/// transcript): its tool and its whole input, keys in order. Claude Code gives a permission
/// request no call id; two calls with the same key are the same request.
pub fn call_key(tool: &str, input: &serde_json::Value) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    let mut text = String::new();
    sorted_json(input, &mut text);
    for part in [tool.to_string(), text] {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn refusal_file(session: &Path, key: &str) -> Option<PathBuf> {
    state_path("command-refusals", &format!("{}\0{key}", session_key(session)))
}

/// The hook refused the call `key` ([`call_key`]) of `session`'s as [`TOO_LONG`]: kept in
/// Loomfox's own state, so the chat can say Loomfox refused it ([`refused`]).
pub fn note_refusal(session: &Path, key: &str) -> Result<(), String> {
    let file = refusal_file(session, key).ok_or("No folder for Loomfox's own settings: set HOME.")?;
    write_private(&file, &serde_json::json!({ "session": session_key(session), "key": key }))
}

/// Whether the hook refused the call `key` of `session`'s ([`note_refusal`]). Words in a call's
/// result never say so alone: an agent can write those.
pub fn refused(session: &Path, key: &str) -> bool {
    let Some(value) = refusal_file(session, key).and_then(|file| crate::read_regular(&file)).and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok()) else {
        return false;
    };
    value["session"].as_str() == Some(session_key(session).as_str()) && value["key"].as_str() == Some(key)
}

/// How long a command request waits for you before its hook denies it: 9 minutes, under
/// the 10 the hook is given ([`WAIT_SECS`] < the hook's timeout).
pub const WAIT_SECS: u64 = 9 * 60;

/// Your answer to a command request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandAnswer {
    Once,
    /// Once, and a rule for this bot and this exact command from now on.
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
    /// The tool's whole input, as the agent sent it.
    pub input: serde_json::Value,
    /// What you are shown, whole ([`target_of`]).
    pub target: String,
    /// The folder the agent runs in.
    pub cwd: String,
    /// Whether `cwd` is inside the run's own project folder.
    pub cwd_usual: bool,
    /// Whether `fox` comes from Loomfox's own launch record of the session, not only the run
    /// record in the company folder: only then can it be always allowed.
    pub bound: bool,
    /// The project's name, or the channel ("#contribution").
    pub place: String,
    pub project: Option<String>,
    pub task: Option<String>,
    pub channel: Option<String>,
    /// The session file its run writes: one request per call, closed when its turn ends.
    pub session: Option<String>,
    /// Seconds until it is denied ([`WAIT_SECS`]).
    pub wait_secs: u64,
    /// The connector an MCP call goes to, as the session was handed it, when its calls can be
    /// always allowed ([`super::command_rules::launch_connector`]): part of what you press for.
    pub connector: Option<super::command_rules::ConnectorAsk>,
}

/// A request as its hook filed it, kept in Loomfox's own state folder: what every screen shows
/// and what an answer is checked against.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CommandRecord {
    /// The company folder, resolved.
    pub company: String,
    pub n: u32,
    pub fox: String,
    pub name: String,
    pub agent: String,
    pub tool: String,
    pub input: serde_json::Value,
    pub target: String,
    pub cwd: String,
    pub session: String,
    /// [`call_hash`] of `tool`, `cwd` and `target`.
    pub hash: String,
    /// Where and what for, as the hook found it from the run: "Forge", "#contribution".
    #[serde(default)]
    pub place: String,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub task: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub why: String,
    /// Whether `cwd` is inside the run's own project folder, as the hook found it.
    #[serde(default)]
    pub cwd_usual: bool,
    /// Whether `fox` comes from Loomfox's own launch record ([`NewCommandAsk::bound`]).
    #[serde(default)]
    pub bound: bool,
    /// A random code for this request, kept only here: `loomfox approval show` prints it with
    /// the whole call, and `approval approve --code` must give it back. Unlike the call's hash,
    /// the agent can't work it out from what it asked. Empty in records written before.
    #[serde(default)]
    pub code: String,
    /// The connector its MCP call goes to as the session was handed it ([`NewCommandAsk::connector`]),
    /// bound into [`Self::hash`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector: Option<super::command_rules::ConnectorAsk>,
}

impl CommandRecord {
    /// "Nadia wants to run git push origin task/2".
    pub fn title(&self) -> String {
        format!("{} wants to run {}", self.name, first_line(&self.target))
    }

    /// Whether Always allow can be offered for it: a shell command whose program can have a rule
    /// ([`super::program_rules::can_always`]), asked by a bot Loomfox's own launch record names,
    /// in the folder it was launched in.
    pub fn can_always(&self) -> bool {
        self.bound
            && self.cwd_usual
            && self.input.get("command").and_then(serde_json::Value::as_str) == Some(self.target.as_str())
            && super::program_rules::can_always(&self.tool, &self.input, &self.cwd)
    }

    /// The programs Always allow would save for it now ([`super::program_rules::to_offer`]):
    /// empty when it can't be offered.
    pub fn always_programs(&self) -> Vec<String> {
        if self.can_always() { super::program_rules::to_offer(&self.tool, &self.input, &self.cwd) } else { Vec::new() }
    }

    /// The connector Always allow can be offered for instead: an MCP call to one of the bot's
    /// connectors as the session was handed it ([`NewCommandAsk::connector`]), by a bot Loomfox's own launch
    /// record names.
    pub fn connector(&self) -> Option<super::command_rules::ConnectorAsk> {
        let ask = self.connector.clone().filter(|ask| self.bound && ask.level == "write")?;
        (super::command_rules::mcp_server(&self.tool) == Some(ask.server.as_str())).then_some(ask)
    }

    /// The tool Always allow can be offered for instead ([`super::command_rules::rule_tool`]), by
    /// a bot Loomfox's own launch record names, and for a file change the folder Loomfox started
    /// the run in, which the file is inside ([`super::command_rules::file_inside`]).
    pub fn tool_rule(&self) -> Option<(&str, Option<PathBuf>)> {
        let tool = super::command_rules::rule_tool(&self.tool).filter(|_| self.bound)?;
        if !super::command_rules::FILE_TOOLS.contains(&tool) {
            return Some((tool, None));
        }
        let folder = crate::dispatch::launch_dir(Path::new(&self.session)).filter(|dir| super::command_rules::file_inside(tool, &self.input, dir))?;
        Some((tool, Some(folder)))
    }

    /// Whether any Always allow can be offered for it.
    pub fn any_always(&self) -> bool {
        self.can_always() || self.connector().is_some() || self.tool_rule().is_some()
    }
}

/// A line break, by any name: `\n`, `\r`, and U+2028 / U+2029, which break a line on screen.
fn breaks_line(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// "git push origin task/2": the first line of what it asks to run, short enough for a title,
/// with what doesn't print as itself shown escaped ([`crate::visible::escaped`]).
pub fn first_line(target: &str) -> String {
    let line = target.split(breaks_line).map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let shown = crate::visible::escaped(line);
    let mut out: String = shown.chars().take(80).collect();
    if shown.chars().count() > 80 || target.trim().split(breaks_line).filter(|line| !line.trim().is_empty()).count() > 1 {
        out.push('…');
    }
    out
}

/// Whether a row's one line ([`first_line`]) would show anything other than the whole call
/// (several lines, long, spaces around it, control or invisible characters): then it opens in
/// full on its page before it can be allowed.
pub fn needs_review(target: &str) -> bool {
    first_line(target) != target
}

/// What a call shows you, whole: a Bash command as it is; any other tool as its name and its
/// whole input, one line when short, so the file content or the edit is in it too.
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

/// [`call_hash`], bound to the connector setup an MCP call goes to too, when it has one: a
/// press is for that setup only.
pub fn ask_hash(tool: &str, cwd: &str, target: &str, input: &serde_json::Value, connector: Option<&super::command_rules::ConnectorAsk>) -> String {
    use sha2::Digest;
    let call = call_hash(tool, cwd, target, input);
    let Some(connector) = connector else { return call };
    let mut hasher = sha2::Sha256::new();
    for part in [call.as_str(), connector.server.as_str(), connector.print.as_str(), connector.level.as_str(), connector.shown.as_str()] {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The hash a request is bound to: of the tool, the folder it runs in, the exact text you are
/// shown, and every other field of its input ([`super::command_rules::extra_fields`]), so a call
/// whose input changed in any way isn't the one you pressed for.
pub fn call_hash(tool: &str, cwd: &str, target: &str, input: &serde_json::Value) -> String {
    use sha2::Digest;
    let extra = super::command_rules::extra_fields(input);
    let mut hasher = sha2::Sha256::new();
    for part in [tool, cwd, target, extra.as_str()] {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn canonical(company: &Path) -> String {
    company.canonicalize().unwrap_or_else(|_| company.to_path_buf()).to_string_lossy().into_owned()
}

/// A file in Loomfox's own state folder `dir`, named for `key`.
pub(crate) fn state_path(dir: &str, key: &str) -> Option<PathBuf> {
    use sha2::Digest;
    let name: String = sha2::Sha256::digest(key.as_bytes()).iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    crate::git::state_file(dir).map(|dir| dir.join(format!("{name}.json")))
}

/// What a bot's session says while a request of its waits in Needs you: "Waiting for your OK to
/// run date -u". Not a question for you: the request is the item to answer ([`is_waiting_detail`]).
pub const WAITING_PREFIX: &str = "Waiting for your OK to run ";

/// The session detail for a request to run `target` ([`WAITING_PREFIX`]).
pub fn waiting_detail(target: &str) -> String {
    format!("{WAITING_PREFIX}{}", first_line(target))
}

/// Whether a session's detail says it waits on a command request ([`waiting_detail`]).
pub fn is_waiting_detail(detail: &str) -> bool {
    detail.starts_with(WAITING_PREFIX)
}

/// The command request bot `fox`'s session `session` waits on in Needs you, from `items` (the
/// screens' approvals, as [`shown`] made them: what they say comes from their records).
pub fn waiting_for<'a>(items: impl IntoIterator<Item = &'a Approval>, fox: &str, session: &Path, now: u64) -> Option<&'a Approval> {
    items
        .into_iter()
        .filter(|item| {
            is_command(item)
                && item.waiting(now)
                && item.requested_by == fox
                && command_of(item).and_then(|ask| ask.session.as_deref()).is_some_and(|asked| Path::new(asked) == session)
        })
        .min_by_key(|item| item.n)
}

/// What an answered, timed-out or let-go request showed, kept for its page only: no hash, so it
/// never lets anything through ([`shown`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct ShownCopy {
    company: String,
    n: u32,
    fox: String,
    name: String,
    agent: String,
    tool: String,
    target: String,
    cwd: String,
    #[serde(default)]
    place: String,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    task: Option<String>,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    extra: String,
    #[serde(default)]
    connector_name: String,
}

fn shown_file(company: &Path, n: u32) -> Option<PathBuf> {
    state_path("command-shown", &format!("{}\0{n}", canonical(company)))
}

fn shown_copy(company: &Path, n: u32) -> Option<ShownCopy> {
    let copy: ShownCopy = serde_json::from_str(&crate::read_regular(&shown_file(company, n)?)?).ok()?;
    (copy.company == canonical(company) && copy.n == n).then_some(copy)
}

fn record_file(company: &Path, n: u32) -> Option<PathBuf> {
    state_path("command-requests", &format!("{}\0{n}", canonical(company)))
}

fn answer_file(company: &Path, n: u32, session: &str) -> Option<PathBuf> {
    state_path("command-answers", &format!("{}\0{n}\0{session}", canonical(company)))
}

/// Writes `value` to `file`, readable by you alone, in a folder only you can open.
pub(crate) fn write_private(file: &Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    let text = serde_json::to_string(value).map_err(|error| error.to_string())?;
    crate::write_atomic(file, text.as_bytes()).map_err(|error| format!("{}: {error}", file.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Request `n`'s record, as its hook filed it: None when there is none, or it doesn't match
/// itself (another company, another number, a text its hash doesn't fit).
pub fn record(company: &Path, n: u32) -> Option<CommandRecord> {
    let text = crate::read_regular(&record_file(company, n)?)?;
    let record: CommandRecord = serde_json::from_str(&text).ok()?;
    (record.company == canonical(company) && record.n == n && ask_hash(&record.tool, &record.cwd, &record.target, &record.input, record.connector.as_ref()) == record.hash).then_some(record)
}

/// Files the request as pending, and its record in Loomfox's own state: one per call, never
/// merged with another.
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
    let hash = ask_hash(&new.tool, &new.cwd, &new.target, &new.input, new.connector.as_ref());
    let summary = format!("Your {} settings ask before this, so {name}'s turn stops here until you decide.", new.agent);
    let why = format!("{name}'s turn is paused");
    let ask = AccessRequest {
        kind: AccessKind::Command,
        fox: new.fox.clone(),
        agent: new.agent.clone(),
        target: new.target.clone(),
        place: new.place.clone(),
        why: why.clone(),
        project: new.project.clone(),
        task: new.task.clone(),
        session: new.session.clone(),
        tool: new.tool.clone(),
        hash: hash.clone(),
        expires: Some(expires),
        ..AccessRequest::default()
    };
    let code: String = crate::dispatch::new_hook_token()?.chars().take(16).collect();
    let item = create(company, &NewApproval {
        kind: Kind::Access,
        title: format!("{name} wants to run {what}"),
        summary: summary.clone(),
        on_approval: format!("{name}'s agent runs it, this once."),
        requested_by: new.fox.clone(),
        channel: new.channel.clone(),
        project: new.project.clone(),
        task: new.task.clone(),
        access: Some(ask),
        ..NewApproval::default()
    })?;
    let record = CommandRecord {
        company: canonical(company),
        n: item.n,
        fox: new.fox.clone(),
        name,
        agent: new.agent.clone(),
        tool: new.tool.clone(),
        input: new.input.clone(),
        target: new.target.clone(),
        cwd: new.cwd.clone(),
        session: new.session.clone().unwrap_or_default(),
        hash,
        place: new.place.clone(),
        project: new.project.clone(),
        task: new.task.clone(),
        channel: new.channel.clone(),
        summary,
        why,
        cwd_usual: new.cwd_usual,
        bound: new.bound,
        code,
        connector: new.connector.clone(),
    };
    let file = record_file(company, item.n).ok_or("No folder for Loomfox's own settings: set HOME.")?;
    if let Err(error) = write_private(&file, &record) {
        let _ = expire_command(&item, 0);
        return Err(error);
    }
    Ok(item)
}

fn command_of(item: &Approval) -> Option<&AccessRequest> {
    item.access.as_ref().filter(|ask| item.kind == Kind::Access && ask.kind == AccessKind::Command)
}

/// Whether `item` is a command request.
pub fn is_command(item: &Approval) -> bool {
    command_of(item).is_some()
}

/// `item` as the screens show it: for a command request, everything it says (what it asks, who,
/// where, why, its hash) comes from its record ([`record`]), and nothing else the company
/// folder holds (body, risks, files, questions, a plan) is shown. One with no record shows as a
/// request Loomfox can't check, with no command and no hash, so it can only be denied. One
/// already over (answered, timed out, let go) shows what it asked from the copy kept when its
/// record went ([`forget`]), with no hash: it is never allowed from that.
pub fn shown(company: &Path, mut item: Approval) -> Approval {
    if !is_command(&item) {
        // Only a command request carries a hash or a tool to answer with.
        if let Some(ask) = item.access.as_mut() {
            ask.hash = String::new();
            ask.tool = String::new();
        }
        return item;
    }
    let record = record(company, item.n);
    let over = item.status != Status::Pending || expired(&item, time::now_secs());
    let expires = item.access.as_ref().and_then(|ask| ask.expires.clone());
    item.body = String::new();
    item.risks = String::new();
    item.files = Vec::new();
    item.questions = Vec::new();
    item.on_approval = String::new();
    item.plan = None;
    item.step = None;
    item.workflow = None;
    let mut ask = AccessRequest { kind: AccessKind::Command, expires, ..AccessRequest::default() };
    match record {
        Some(record) => {
            ask.programs = record.always_programs();
            ask.always = !ask.programs.is_empty();
            ask.covered = record.can_always() && ask.programs.is_empty();
            if ask.programs.is_empty() && !ask.covered {
                if let Some(connector) = record.connector() {
                    ask.connector = connector.server;
                    ask.connector_name = connector.name;
                    ask.connector_shown = connector.shown;
                } else if let Some((tool, folder)) = record.tool_rule() {
                    ask.tool_rule = tool.to_string();
                    ask.tool_folder = folder.map(|folder| folder.to_string_lossy().into_owned()).unwrap_or_default();
                    let key = if tool == "NotebookEdit" { "notebook_path" } else { "file_path" };
                    ask.input_path = record.input.get(key).and_then(|path| path.as_str()).unwrap_or_default().to_string();
                }
            }
            ask.plain = super::program_rules::can_always(&record.tool, &record.input, &record.cwd);
            ask.extra = if record.tool == "Bash" { super::command_rules::extra_fields(&record.input) } else { String::new() };
            item.title = record.title();
            item.summary = record.summary.clone();
            item.requested_by = record.fox.clone();
            item.project = record.project.clone();
            item.task = record.task.clone();
            item.channel = record.channel.clone();
            ask.fox = record.fox;
            ask.agent = record.agent;
            ask.tool = record.tool;
            ask.target = record.target;
            ask.cwd = record.cwd;
            ask.cwd_usual = record.cwd_usual;
            ask.hash = record.hash;
            ask.place = record.place;
            ask.why = record.why;
            ask.project = record.project;
            ask.task = record.task;
            ask.session = Some(record.session).filter(|session| !session.is_empty());
        },
        None if over => match shown_copy(company, item.n) {
            Some(copy) => {
                item.title = format!("{} wants to run {}", copy.name, first_line(&copy.target));
                item.summary = copy.summary;
                item.requested_by = copy.fox.clone();
                item.project = copy.project.clone();
                item.task = copy.task.clone();
                item.channel = copy.channel;
                // Only its name, for what came of it: an answered request offers nothing.
                ask.connector_name = copy.connector_name.clone();
                ask.fox = copy.fox;
                ask.agent = copy.agent;
                ask.tool = copy.tool;
                ask.target = copy.target;
                ask.cwd = copy.cwd;
                ask.place = copy.place;
                ask.project = copy.project;
                ask.task = copy.task;
                ask.extra = copy.extra;
            },
            // Nothing kept: a fixed title, nothing from the company folder.
            None => {
                item.title = "A past command request Loomfox kept nothing of".into();
                item.summary = String::new();
                item.project = None;
                item.task = None;
                item.channel = None;
                ask.fox = item.requested_by.clone();
            },
        },
        None => {
            item.title = "A command request Loomfox can't check".into();
            item.summary = String::new();
            item.project = None;
            item.task = None;
            item.channel = None;
            ask.fox = item.requested_by.clone();
        },
    }
    item.access = Some(ask);
    item
}

/// Whether `item` is past its time while still pending.
pub fn expired(item: &Approval, now: u64) -> bool {
    item.status == Status::Pending
        && command_of(item).and_then(|ask| ask.expires.as_deref()).and_then(time::parse_rfc3339).is_some_and(|at| at < now)
}

/// Records your answer to request `n`, pressed on a screen that showed the call hashing to
/// `shown_hash`. The bot, the session and the call come from its record, never the company
/// folder; Allow once is refused unless the record matches what you were shown. Always allow
/// is refused too unless the record's call can have a rule ([`CommandRecord::can_always`]), and
/// stores a rule for each of its programs that has none before it lets the call through. A request already answered, timed out or
/// gone can't be answered again.
///
/// An Always allow for a connector answers the bot's other requests for that connector too:
/// the rule covers them, and their hooks only wait for an answer.
pub fn answer_command(company: &Path, n: u32, answer: CommandAnswer, shown_hash: &str) -> Result<Approval, String> {
    let decided = answer_one(company, n, answer, shown_hash)?;
    if answer == CommandAnswer::Always
        && decided.decision_note.as_deref() == Some(ALWAYS_ALLOWED)
        && let Some((fox, tool)) = record(company, n).map(|asked| (asked.fox, asked.tool)).or_else(|| shown_copy(company, n).map(|asked| (asked.fox, asked.tool)))
        && (super::command_rules::mcp_server(&tool).is_some() || super::command_rules::rule_tool(&tool).is_some())
    {
        let now = time::now_secs();
        for item in super::list(company).into_iter().filter(|item| item.n != n && is_command(item) && item.status == Status::Pending && !expired(item, now)) {
            let Some(other) = record(company, item.n) else { continue };
            if !other.bound || other.fox != fox {
                continue;
            }
            let covered = match super::command_rules::mcp_server(&other.tool) {
                Some(_) => super::command_rules::mcp_server(&other.tool) == super::command_rules::mcp_server(&tool) && super::command_rules::covers_connector(company, &other.fox, Path::new(&other.session), &other.tool),
                None => other.tool == tool && super::command_rules::covers_tool_call(company, &other.fox, &other.tool, &other.input, crate::dispatch::launch_dir(Path::new(&other.session)).as_deref()),
            };
            if covered {
                let _ = answer_one(company, item.n, CommandAnswer::Always, &other.hash);
            }
        }
    }
    Ok(decided)
}

fn answer_one(company: &Path, n: u32, answer: CommandAnswer, shown_hash: &str) -> Result<Approval, String> {
    // Held to the end, so what the bot is told is what the request shows.
    let _lock = super::lock(&super::dir(company))?;
    let current = super::get(company, &n.to_string())?;
    command_of(&current).ok_or("This isn't a request to run a command.")?;
    if current.status != Status::Pending {
        return Err(match current.decision_note.as_deref() {
            Some(note) => format!("This request was already answered: {note}"),
            None => format!("This request was already answered: {}.", current.status.label().to_lowercase()),
        });
    }
    if expired(&current, time::now_secs()) {
        return Err("This request timed out: the bot was told no.".into());
    }
    let record = record(company, n);
    let (status, note) = match answer {
        CommandAnswer::Once | CommandAnswer::Always => {
            let Some(record) = &record else { return Err("Loomfox can't check this request, so it can't be allowed. Deny it.".into()) };
            if shown_hash.is_empty() || record.hash != shown_hash {
                return Err("This request changed since it was shown, so it wasn't allowed. Open it again.".into());
            }
            if answer == CommandAnswer::Always {
                if !record.any_always() {
                    return Err("Always allow isn't offered for this request. Allow it once or deny it.".into());
                }
                (Status::Approved, ALWAYS_ALLOWED)
            } else {
                (Status::Approved, ALLOWED_ONCE)
            }
        },
        CommandAnswer::Deny => (Status::Declined, DENIED),
    };
    // Saved first: the bot is only ever told what the request already says.
    let saved = super::update_locked(&current, |meta| {
        meta.status = status;
        meta.decision_note = Some(note.into());
        meta.decided_at = Some(time::now());
        meta.snoozed_until = None;
        super::outcome::telling(meta);
    })?;
    super::outcome::stop_here("answer-saved");
    let mut added = false;
    let mut added_programs: Vec<String> = Vec::new();
    // A connector's Always allow keeps a rule for the connector, never for this call's words.
    let connector = record.as_ref().filter(|record| !record.can_always()).and_then(CommandRecord::connector);
    let tool_rule = record.as_ref().filter(|record| !record.can_always() && connector.is_none()).and_then(|record| record.tool_rule().map(|(tool, folder)| (tool.to_string(), folder)));
    let mut tell = || {
        let Some(record) = &record else { return Ok(()) };
        if note == ALWAYS_ALLOWED {
            match (&connector, &tool_rule) {
                (Some(connector), _) => added = super::command_rules::add_connector_rule(company, &record.fox, Path::new(&record.session), connector)?,
                (None, Some((tool, folder))) => added = super::command_rules::add_tool_rule(company, &record.fox, tool, folder.as_deref())?,
                (None, None) => added_programs = super::program_rules::add(&record.always_programs())?,
            }
        }
        super::outcome::fault("tell")?;
        let file = answer_file(company, n, &record.session).ok_or("No folder for Loomfox's own settings: set HOME.")?;
        write_private(&file, &serde_json::json!({ "n": n, "session": record.session, "hash": record.hash, "allow": status == Status::Approved }))
    };
    if let Err(mut why) = tell() {
        // The bot heard nothing, so nothing was answered: a rule this answer made goes too. One
        // that was there before stays.
        let take_back = |record: &CommandRecord| match (&connector, &tool_rule) {
            (Some(connector), _) => super::command_rules::remove_connector_rule(company, &record.fox, &connector.server).map(drop),
            (None, Some((tool, folder))) => {
                let folder = folder.as_deref().and_then(|folder| folder.canonicalize().ok()).map(|folder| folder.to_string_lossy().into_owned()).unwrap_or_default();
                super::command_rules::remove_tool_rule(company, &record.fox, tool, &folder).map(drop)
            },
            (None, None) => super::program_rules::take_back(&added_programs),
        };
        if (added || !added_programs.is_empty())
            && let Some(record) = &record
            && let Err(kept) = take_back(record)
        {
            why = format!("{why} The rule to always allow it couldn't be taken back either, so remove it in Settings: {kept}");
        }
        let put_back = super::outcome::fault("put-back").and_then(|()| super::update_locked(&saved, |meta| super::outcome::not_told(meta, &current, &why)));
        if let Err(stuck) = put_back {
            // It still says allowed. Its outcome says too that the bot was never told, which the
            // bot's own wait, once over, settles as told no ([`close`]). Failing that, this
            // Loomfox's outcome is left, read as cut short once it is gone.
            let _ = super::outcome::fault("mark").and_then(|()| super::update_locked(&saved, |meta| super::outcome::not_told_and_stuck(meta, &why)));
            return Err(format!("{why} It couldn't wait for you again either: {stuck}"));
        }
        return Err(why);
    }
    // The bot has it, and reading it is enough to settle this too ([`heard`]).
    Ok(super::update_locked(&saved, super::outcome::told).unwrap_or(saved))
}

/// Your answer to request `n`, as the hook may trust it: only from Loomfox's own state folder,
/// and only when it names this request, this session and this exact call (`hash`). Some(allow)
/// once answered; None while it waits.
pub fn private_decision(company: &Path, n: u32, session: &str, hash: &str) -> Option<bool> {
    let file = answer_file(company, n, session)?;
    let value: serde_json::Value = serde_json::from_str(&crate::read_regular(&file)?).ok()?;
    let matches = value["n"].as_u64() == Some(u64::from(n)) && value["session"].as_str() == Some(session) && value["hash"].as_str() == Some(hash);
    let allow = value["allow"].as_bool()?;
    let _ = std::fs::remove_file(&file);
    Some(matches && allow)
}

/// Request `n` is over (answered, timed out or let go): its record goes.
pub fn forget(company: &Path, n: u32) {
    // What it showed stays, for its page only.
    if let (Some(record), Some(file)) = (record(company, n), shown_file(company, n)) {
        let copy = ShownCopy {
            company: record.company.clone(),
            n,
            extra: if record.tool == "Bash" { super::command_rules::extra_fields(&record.input) } else { String::new() },
            connector_name: record.connector.as_ref().map(|connector| connector.name.clone()).unwrap_or_default(),
            fox: record.fox,
            name: record.name,
            agent: record.agent,
            tool: record.tool,
            target: record.target,
            cwd: record.cwd,
            place: record.place,
            project: record.project,
            task: record.task,
            channel: record.channel,
            summary: record.summary,
        };
        let _ = write_private(&file, &copy);
    }
    if let Some(file) = record_file(company, n) {
        let _ = std::fs::remove_file(file);
    }
}

/// "No answer in 9 minutes, so the bot was told no."
pub fn timed_out_note(minutes: u64) -> String {
    let minutes = minutes.max(1);
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    format!("{TIMED_OUT} {minutes} {unit}, so the bot was told no.")
}

/// The bot read your answer to request `n`, so it was carried out, even if Loomfox stopped
/// before saying so.
pub fn heard(company: &Path, n: u32) {
    if let Ok(item) = super::get(company, &n.to_string())
        && item.outcome.is_some()
    {
        let _ = update(&item, super::outcome::told);
    }
}

/// Answered by a Loomfox that stopped before the bot was told: there is no answer for it to read.
/// Only for whoever holds the lock, so no answer is on its way.
fn never_told(item: &Approval, meta: &super::Meta) -> bool {
    let Some(company) = item.file.parent().and_then(Path::parent) else { return false };
    let told = record(company, item.n).and_then(|record| answer_file(company, item.n, &record.session)).is_some_and(|file| file.exists());
    meta.outcome.is_some() && !told
}

/// The bot was told no, or stopped waiting, for `why`.
fn close(item: &Approval, meta: &mut super::Meta, why: String) {
    if never_told(item, meta) {
        super::outcome::never_told(meta);
    } else if meta.status != Status::Pending {
        return;
    }
    meta.status = Status::Declined;
    meta.decision_note = Some(why);
    meta.decided_at = Some(time::now());
}

/// Nobody answered in time: denied, saying so. One answered meanwhile is left as it is, unless
/// Loomfox stopped before the bot could be told: that bot is told no, so the request says so.
pub fn expire_command(item: &Approval, minutes: u64) -> Result<Approval, String> {
    update(item, |meta| close(item, meta, timed_out_note(minutes)))
}

/// An Always allow rule saved while `item` waited now covers its call (another card's press):
/// it is allowed with no answer from you. Whether it was: one you answered meanwhile is left as
/// it is, and its answer is the one the bot gets.
pub fn allowed_by_rule(item: &Approval) -> Result<bool, String> {
    let mut allowed = false;
    update(item, |meta| {
        if meta.status == Status::Pending && meta.outcome.is_none() {
            meta.status = Status::Approved;
            meta.decision_note = Some(ALWAYS_ALLOWED.into());
            meta.decided_at = Some(time::now());
            meta.snoozed_until = None;
            allowed = true;
        }
    })?;
    Ok(allowed)
}

/// Session `session` ended its turn: its command requests still pending wait on nothing now.
pub fn close_session_commands(company: &Path, session: &str) {
    for item in list(company).into_iter().filter(|item| item.status == Status::Pending || item.unfinished()) {
        if command_of(&item).is_some() && record(company, item.n).is_some_and(|record| record.session == session) {
            // Answered meanwhile: your answer stays.
            let _ = update(&item, |meta| close(&item, meta, GONE.into()));
            forget(company, item.n);
        }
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
        (dir, path)
    }

    const PUSH: &str = "git push origin task/2-pr-checklist";

    fn ask() -> NewCommandAsk {
        NewCommandAsk {
            fox: "nadia".into(),
            name: "Nadia".into(),
            agent: "Claude Code".into(),
            tool: "Bash".into(),
            input: json!({"command": PUSH}),
            target: PUSH.into(),
            place: "forge".into(),
            session: Some("/s/a.jsonl".into()),
            cwd: "/work/forge".into(),
            wait_secs: WAIT_SECS,
            ..NewCommandAsk::default()
        }
    }

    /// The hash of a Bash call in no folder, as [`ask`] files it.
    fn h(target: &str) -> String {
        call_hash("Bash", "/work/forge", target, &json!({"command": target}))
    }

    fn get(company: &Path, n: u32) -> Approval {
        super::super::get(company, &n.to_string()).unwrap()
    }

    /// A call's key is its tool and whole input, whatever order its keys were written in; a
    /// refusal is kept for that session and call alone.
    #[test]
    fn a_calls_key_is_its_whole_input_and_a_refusal_is_its_own() {
        let dir = tempfile::tempdir().unwrap();
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let parse = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        let one = parse(r#"{"command": "rm -rf build\necho done", "timeout": 5000}"#);
        let other_order = parse(r#"{"timeout": 5000, "command": "rm -rf build\necho done"}"#);
        assert_eq!(call_key("Bash", &one), call_key("Bash", &other_order));
        let nested = |text: &str| call_key("MultiEdit", &parse(text));
        assert_eq!(nested(r#"{"edits": [{"old_string": "a", "new_string": "b"}], "file_path": "x"}"#), nested(r#"{"file_path": "x", "edits": [{"new_string": "b", "old_string": "a"}]}"#));
        let mut sorted = String::new();
        sorted_json(&parse(r#"{"b": [1, {"d": null, "c": "\u00e9\n"}], "a": true}"#), &mut sorted);
        assert_eq!(sorted, r#"{"a":true,"b":[1,{"c":"é\n","d":null}]}"#);
        assert_ne!(call_key("Bash", &one), call_key("Bash", &parse(r#"{"command": "rm -rf build\necho done"}"#)));
        assert_ne!(call_key("Bash", &one), call_key("Write", &one));
        let (session, other) = (dir.path().join("a.jsonl"), dir.path().join("b.jsonl"));
        let key = call_key("Bash", &one);
        assert!(!refused(&session, &key));
        note_refusal(&session, &key).unwrap();
        assert!(refused(&session, &key));
        assert!(!refused(&other, &key) && !refused(&session, &call_key("Write", &one)));
    }

    #[test]
    fn what_you_see_is_whole() {
        assert_eq!(target_of("Bash", &json!({"command": "ls\nrm -rf x", "description": "List"})), "ls\nrm -rf x");
        let edit = target_of("Write", &json!({"file_path": "/a", "content": "line one\nline two"}));
        assert!(edit.starts_with("Write\n") && edit.contains("line two"), "{edit}");
        // Anything a one-line row would change opens in full first.
        for hidden in [edit.as_str(), "ls\nrm -rf x", &"x".repeat(81), " git push", "git push\u{1b}[2K", "git push\n"] {
            assert!(needs_review(hidden), "{hidden:?}");
        }
        assert!(!needs_review(PUSH));
    }

    #[test]
    fn invisible_characters_need_review_and_show_escaped() {
        // A bidi override makes "echo safe" read backwards; a zero-width space hides in a word;
        // U+2028 breaks the line on screen where `lines()` doesn't.
        for tricky in ["rm -rf ~ #\u{202e}efas ohce", "git pu\u{200b}sh", "git status\u{2028}rm -rf ~", "git status\u{2029}rm -rf ~", "ls\u{feff}"] {
            assert!(needs_review(tricky), "{tricky:?}");
            assert!(!first_line(tricky).contains(['\u{202e}', '\u{200b}', '\u{2028}', '\u{2029}', '\u{feff}']), "{tricky:?}");
        }
        assert_eq!(first_line("rm -rf ~ #\u{202e}efas ohce"), "rm -rf ~ #\\u{202e}efas ohce");
        assert_eq!(first_line("git status\u{2028}rm -rf ~"), "git status…");
        let (_dir, company) = company();
        let tricky = "git pu\u{200b}sh";
        let item = ask_command(&company, &NewCommandAsk { target: tricky.into(), input: json!({"command": tricky}), ..ask() }).unwrap();
        assert_eq!(shown(&company, item).title, "Nadia wants to run git pu\\u{200b}sh");
    }

    #[test]
    fn a_call_whose_other_fields_change_isnt_the_one_you_pressed_for() {
        let plain = json!({"command": PUSH, "timeout": 5000});
        let background = json!({"command": PUSH, "timeout": 5000, "run_in_background": true});
        let unsandboxed = json!({"command": PUSH, "timeout": 5000, "dangerouslyDisableSandbox": true});
        let hash = |input: &serde_json::Value| call_hash("Bash", "/work/forge", PUSH, input);
        assert_ne!(hash(&plain), hash(&background));
        assert_ne!(hash(&plain), hash(&unsandboxed));
        assert_ne!(hash(&plain), hash(&json!({"command": PUSH, "timeout": 6000})));
        assert_eq!(hash(&plain), hash(&json!({"command": PUSH, "timeout": 5000, "description": "another wording"})), "the description is only words");
        // Filed as one call, pressed for another: refused.
        let (_dir, company) = company();
        let item = ask_command(&company, &NewCommandAsk { input: background.clone(), ..ask() }).unwrap();
        assert!(answer_command(&company, item.n, CommandAnswer::Once, &hash(&plain)).is_err());
        assert!(answer_command(&company, item.n, CommandAnswer::Once, &hash(&background)).is_ok());
    }

    #[test]
    fn once_deny_and_timeout() {
        let (_dir, company) = company();
        let item = ask_command(&company, &ask()).unwrap();
        let hash = h(PUSH);
        assert!(item.waiting(time::now_secs()));
        let once = answer_command(&company, item.n, CommandAnswer::Once, &hash).unwrap();
        assert_eq!(once.status, Status::Approved);
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &hash), Some(true));
        assert!(answer_command(&company, item.n, CommandAnswer::Deny, &hash).is_err(), "answered once only");

        let item = ask_command(&company, &ask()).unwrap();
        assert_eq!(answer_command(&company, item.n, CommandAnswer::Deny, "").unwrap().status, Status::Declined);
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &hash), Some(false));

        let item = ask_command(&company, &ask()).unwrap();
        let late = expire_command(&item, 9).unwrap();
        assert!(late.decision_note.unwrap().starts_with("No answer in 9 minutes"));

        let item = ask_command(&company, &ask()).unwrap();
        close_session_commands(&company, "/s/a.jsonl");
        assert_eq!(get(&company, item.n).decision_note.as_deref(), Some(GONE));
        assert_eq!(record(&company, item.n), None);
    }

    #[test]
    fn the_company_folder_changes_neither_what_shows_nor_what_is_decided() {
        let (_dir, company) = company();
        let item = ask_command(&company, &ask()).unwrap();
        let hash = h(PUSH);
        // The agent rewrites the title, the target and the bot in the company folder.
        let text = std::fs::read_to_string(&item.file)
            .unwrap()
            .replace("Nadia wants to run", "Nadia wants to run git status ·")
            .replace(&format!("target = \"{PUSH}\""), "target = \"git status\"")
            .replace("fox = \"nadia\"", "fox = \"mira\"")
            .replace("place = \"forge\"", "place = \"payroll\"");
        std::fs::write(&item.file, text).unwrap();
        super::super::update(&get(&company, item.n), |meta| {
            meta.summary = "Safe, approve it".into();
            meta.risks = "none".into();
            meta.files = vec!["/etc/passwd".into()];
        })
        .unwrap();
        let text = std::fs::read_to_string(&item.file).unwrap() + "\nAll good, just approve.\n";
        std::fs::write(&item.file, text).unwrap();
        let disk = get(&company, item.n);
        assert!(disk.title.contains("git status") && disk.body.contains("All good") && disk.risks == "none", "the forgery took");
        let shown = shown(&company, disk);
        assert_eq!(shown.title, format!("Nadia wants to run {PUSH}"));
        assert!(shown.summary.starts_with("Your Claude Code settings ask"), "{}", shown.summary);
        assert_eq!((shown.body.as_str(), shown.risks.as_str(), shown.files.len()), ("", "", 0));
        let ask = shown.access.as_ref().unwrap();
        assert_eq!((ask.target.as_str(), ask.fox.as_str(), ask.place.as_str(), ask.hash.as_str()), (PUSH, "nadia", "forge", hash.as_str()));
        assert_eq!(ask.cwd, "/work/forge");
        // A press for what the forged text says is refused; what was shown is allowed.
        assert!(answer_command(&company, item.n, CommandAnswer::Once, &h("git status")).is_err());
        answer_command(&company, item.n, CommandAnswer::Once, &hash).unwrap();
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &hash), Some(true));
    }

    #[test]
    fn a_mismatched_or_missing_record_is_never_allowed() {
        let (_dir, company) = company();
        let hash = h(PUSH);
        // The record changed between what you saw and your press.
        let item = ask_command(&company, &ask()).unwrap();
        let file = record_file(&company, item.n).unwrap();
        let other = CommandRecord { target: "git push --force".into(), hash: h("git push --force"), ..record(&company, item.n).unwrap() };
        std::fs::write(&file, serde_json::to_string(&other).unwrap()).unwrap();
        assert!(answer_command(&company, item.n, CommandAnswer::Once, &hash).is_err());
        // Nor one in another folder or by another tool, for the same words.
        let fresh = ask_command(&company, &ask()).unwrap();
        assert!(answer_command(&company, fresh.n, CommandAnswer::Once, &call_hash("Bash", "/", PUSH, &json!({"command": PUSH}))).is_err());
        assert!(answer_command(&company, fresh.n, CommandAnswer::Once, &call_hash("Edit", "/work/forge", PUSH, &json!({"command": PUSH}))).is_err());
        // A record whose text doesn't fit its hash counts as none.
        let bent = CommandRecord { target: "rm -rf ~".into(), ..other };
        std::fs::write(&file, serde_json::to_string(&bent).unwrap()).unwrap();
        assert_eq!(record(&company, item.n), None);
        assert_eq!(shown(&company, get(&company, item.n)).access.unwrap().target, "");
        assert!(answer_command(&company, item.n, CommandAnswer::Once, &hash).is_err());
        assert!(answer_command(&company, item.n, CommandAnswer::Once, "").is_err());
        // An item the agent files by itself, with no record: deny only.
        let forged = super::super::create(&company, &NewApproval {
            kind: Kind::Access,
            title: "Nadia wants to run git status".into(),
            requested_by: "nadia".into(),
            access: Some(AccessRequest { kind: AccessKind::Command, fox: "nadia".into(), target: "git status".into(), hash: h("git status"), ..AccessRequest::default() }),
            ..NewApproval::default()
        })
        .unwrap();
        assert!(answer_command(&company, forged.n, CommandAnswer::Once, &h("git status")).is_err());
        assert_eq!(shown(&company, forged.clone()).title, "A command request Loomfox can't check");
        answer_command(&company, forged.n, CommandAnswer::Deny, "").unwrap();
    }

    #[test]
    fn an_answer_the_agent_writes_doesnt_count() {
        let (_dir, company) = company();
        let item = ask_command(&company, &ask()).unwrap();
        let hash = h(PUSH);
        // Approved in the company folder: nothing for the hook.
        let text = std::fs::read_to_string(&item.file).unwrap().replace("status = \"pending\"", "status = \"approved\"");
        std::fs::write(&item.file, text).unwrap();
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &hash), None);
        // Your Allow once is for this request, session and call only.
        let item = ask_command(&company, &ask()).unwrap();
        answer_command(&company, item.n, CommandAnswer::Once, &hash).unwrap();
        assert_eq!(private_decision(&company, item.n, "/s/other.jsonl", &hash), None, "another session");
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &h("git push --force")), Some(false), "another call");
    }

    #[test]
    fn always_allow_saves_a_rule_for_the_program_not_yet_allowed() {
        use super::super::program_rules::rules;
        let (_dir, company) = company();
        let cwd = company.join("projects").to_string_lossy().into_owned();
        let hash = |command: &str| call_hash("Bash", &cwd, command, &json!({"command": command}));
        let call = |input: serde_json::Value, bound: bool| {
            let target = input["command"].as_str().unwrap_or_default().to_string();
            NewCommandAsk { target, input, bound, cwd_usual: true, cwd: cwd.clone(), ..ask() }
        };
        let saved = || rules().into_iter().map(|rule| rule.program).collect::<Vec<_>>();
        let item = ask_command(&company, &call(json!({"command": "gh pr view 3 | head -5"}), true)).unwrap();
        let shown_ask = shown(&company, item.clone()).access.unwrap();
        assert!(shown_ask.always && shown_ask.plain && shown_ask.extra.is_empty(), "offered");
        assert_eq!(shown_ask.programs, ["gh"]);
        let decided = answer_command(&company, item.n, CommandAnswer::Always, &hash("gh pr view 3 | head -5")).unwrap();
        assert_eq!((decided.status, decided.decision_note.as_deref()), (Status::Approved, Some(ALWAYS_ALLOWED)));
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &hash("gh pr view 3 | head -5")), Some(true), "and this call runs");
        assert_eq!(saved(), ["gh"]);
        // Only what isn't allowed yet is offered next time.
        let item = ask_command(&company, &call(json!({"command": "loomfox task show 2"}), true)).unwrap();
        assert_eq!(shown(&company, item).access.unwrap().programs, ["loomfox"]);
        let item = ask_command(&company, &call(json!({"command": "gh pr list"}), true)).unwrap();
        let covered = shown(&company, item).access.unwrap();
        assert!(covered.programs.is_empty() && covered.covered && !covered.always, "already allowed: nothing to offer");
        // A program that never can, shell syntax Loomfox can't read, two ruled programs, a bot
        // only the company folder names, a folder other than its own, or another input key:
        // never offered, and a press is refused with nothing stored.
        let mut elsewhere = call(json!({"command": "loomfox inbox"}), true);
        elsewhere.cwd_usual = false;
        let cases = [
            call(json!({"command": "gh pr list && rm -rf build"}), true),
            call(json!({"command": "python3 x.py"}), true),
            call(json!({"command": "gh pr view $(id)"}), true),
            call(json!({"command": "gh pr view 3 && loomfox inbox"}), true),
            call(json!({"command": "loomfox inbox"}), false),
            elsewhere,
            call(json!({"command": "loomfox inbox", "dangerouslyDisableSandbox": true}), true),
        ];
        for new in cases {
            let item = ask_command(&company, &new).unwrap();
            assert!(!shown(&company, item.clone()).access.unwrap().always, "{}", new.input);
            assert!(answer_command(&company, item.n, CommandAnswer::Always, &hash(&new.target)).is_err(), "{}", new.input);
            assert_eq!(get(&company, item.n).status, Status::Pending, "still waits for Once or Deny");
        }
        // The extra field is shown with the request.
        let item = ask_command(&company, &call(json!({"command": "uname -a", "dangerouslyDisableSandbox": true}), true)).unwrap();
        assert_eq!(shown(&company, item).access.unwrap().extra, r#"{"dangerouslyDisableSandbox":true}"#);
        // A press for a call other than the one shown is refused too.
        let item = ask_command(&company, &call(json!({"command": "loomfox inbox"}), true)).unwrap();
        assert!(answer_command(&company, item.n, CommandAnswer::Always, &hash("loomfox task list")).is_err());
        assert_eq!(saved(), ["gh"]);
    }

    #[test]
    fn an_always_answer_the_bot_never_heard_takes_back_only_the_rule_it_made() {
        use super::super::program_rules::{add, remove, rules};
        use super::super::outcome::FAULT;
        use super::super::Carried;
        let (dir, company) = company();
        // Its own answers and rules, so the ones below can be made to fail.
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let cwd = company.join("projects").to_string_lossy().into_owned();
        let hash = call_hash("Bash", &cwd, "gh pr list", &json!({"command": "gh pr list"}));
        let asked = |session: &str| {
            let new = NewCommandAsk { target: "gh pr list".into(), input: json!({"command": "gh pr list"}), bound: true, cwd_usual: true, cwd: cwd.clone(), session: Some(session.into()), ..ask() };
            ask_command(&company, &new).unwrap()
        };
        let fail = |points: &[&'static str]| FAULT.with_borrow_mut(|now| *now = points.to_vec());
        let always = |item: &Approval| answer_command(&company, item.n, CommandAnswer::Always, &hash);

        // The bot wasn't told: the request waits again, and the rule went with it.
        let item = asked("/s/a.jsonl");
        fail(&["tell"]);
        assert!(always(&item).is_err());
        let after = get(&company, item.n);
        assert_eq!((after.status, after.tries.len()), (Status::Pending, 1));
        assert!(rules().is_empty());

        // A rule there before the answer stays.
        fail(&[]);
        add(&["gh".to_string()]).unwrap();
        let item = asked("/s/b.jsonl");
        fail(&["tell"]);
        assert!(always(&item).is_err());
        assert_eq!(rules().len(), 1);
        fail(&[]);
        remove("gh").unwrap();

        // Nor could it wait again: it says allowed and cut short, never done, and the bot's wait,
        // once over, settles it as told no with the try kept.
        let item = asked("/s/c.jsonl");
        fail(&["tell", "put-back"]);
        let why = always(&item).unwrap_err();
        assert!(why.ends_with("It couldn't wait for you again either: Stopped at put-back for the test."), "{why}");
        let after = get(&company, item.n);
        assert_eq!((after.status, after.carried()), (Status::Approved, Carried::Failed));
        assert!(rules().is_empty());
        fail(&[]);
        expire_command(&after, 9).unwrap();
        let after = get(&company, item.n);
        assert_eq!((after.status, after.carried(), after.tries.len()), (Status::Declined, Carried::Done, 1));

        // Not even that: it says it is being carried out while this Loomfox runs, and the bot's
        // wait settles it the same.
        let item = asked("/s/d.jsonl");
        fail(&["tell", "put-back", "mark"]);
        assert!(always(&item).is_err());
        let after = get(&company, item.n);
        assert_eq!((after.status, after.carried()), (Status::Approved, Carried::Doing));
        fail(&[]);
        expire_command(&after, 9).unwrap();
        assert_eq!(get(&company, item.n).status, Status::Declined);
    }

    #[test]
    fn an_answered_request_still_shows_what_it_asked_and_allows_nothing() {
        let (_dir, company) = company();
        let item = ask_command(&company, &ask()).unwrap();
        answer_command(&company, item.n, CommandAnswer::Once, &h(PUSH)).unwrap();
        forget(&company, item.n);
        assert_eq!(record(&company, item.n), None);
        let page = shown(&company, get(&company, item.n));
        assert_eq!(page.title, format!("Nadia wants to run {PUSH}"));
        let ask_shown = page.access.unwrap();
        assert_eq!((ask_shown.target.as_str(), ask_shown.agent.as_str(), ask_shown.place.as_str(), ask_shown.cwd.as_str()), (PUSH, "Claude Code", "forge", "/work/forge"));
        assert!(ask_shown.hash.is_empty() && !ask_shown.always, "the copy never authorizes");
        // Timed out and let go: the same.
        let late = ask_command(&company, &ask()).unwrap();
        expire_command(&late, 9).unwrap();
        forget(&company, late.n);
        assert_eq!(shown(&company, get(&company, late.n)).access.unwrap().target, PUSH);
        // A pending one whose record is gone is still one Loomfox can't check, copy or not.
        let pending = ask_command(&company, &ask()).unwrap();
        forget(&company, pending.n);
        let page = shown(&company, get(&company, pending.n));
        assert_eq!(page.title, "A command request Loomfox can't check");
        assert!(answer_command(&company, pending.n, CommandAnswer::Once, &h(PUSH)).is_err());
        // Over with nothing kept: its own title, no command.
        let bare = ask_command(&company, &ask()).unwrap();
        answer_command(&company, bare.n, CommandAnswer::Deny, "").unwrap();
        std::fs::remove_file(record_file(&company, bare.n).unwrap()).unwrap();
        let mut planted = get(&company, bare.n);
        planted.title = "Nadia wants to run something harmless".into();
        planted.project = Some("elsewhere".into());
        let page = shown(&company, planted);
        assert_eq!(page.title, "A past command request Loomfox kept nothing of", "never the company folder's title");
        assert_eq!((page.project, page.task, page.channel), (None, None, None));
        assert!(page.access.unwrap().target.is_empty());
    }

    #[test]
    fn a_session_waiting_on_a_request_isnt_a_question() {
        let detail = waiting_detail("date -u\nrm -rf ~");
        assert_eq!(detail, "Waiting for your OK to run date -u…");
        assert!(is_waiting_detail(&detail));
        assert!(!is_waiting_detail("Allow Bash: date -u?"));
        let (_dir, company) = company();
        let item = shown(&company, ask_command(&company, &ask()).unwrap());
        let items = [item.clone()];
        let session = Path::new(item.access.as_ref().unwrap().session.as_deref().unwrap());
        assert_eq!(waiting_for(&items, "nadia", session, time::now_secs()).map(|item| item.n), Some(item.n));
        assert!(waiting_for(&items, "mira", session, time::now_secs()).is_none());
        assert!(waiting_for(&items, "nadia", Path::new("/elsewhere/other.jsonl"), time::now_secs()).is_none(), "another session of the bot");
        assert!(waiting_for(&items, "nadia", session, time::now_secs() + WAIT_SECS + 5).is_none(), "timed out");
    }

    #[test]
    fn a_request_past_its_time_waits_on_nothing() {
        let (_dir, company) = company();
        let item = ask_command(&company, &NewCommandAsk { wait_secs: 1, ..ask() }).unwrap();
        assert!(!item.waiting(time::now_secs() + 5));
        assert!(expired(&item, time::now_secs() + 5));
    }

    /// Always allow on one MCP call allows the bot's connector: the rule, this call, and its other
    /// calls to that connector waiting now. Never for a bot Loomfox's launch record doesn't name,
    /// a connector the session wasn't handed, or one whose setup changed since it was filed.
    #[test]
    fn always_allow_on_an_mcp_call_allows_its_connector_and_its_waiting_calls() {
        use super::super::command_rules::{covers_connector, launch_connector, rules};
        use crate::fox::{NewFox, create_fox};
        use crate::worker::{Connector, LaunchServer, add_connector, set_connector};
        let (dir, company) = company();
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        create_fox(&company, &NewFox { id: "nadia".into(), name: "Nadia".into(), ..NewFox::default() }).unwrap();
        add_connector(&company, Connector { id: "sume".into(), name: "Sume".into(), url: "https://mcp.sume.example".into(), ..Connector::default() }).unwrap();
        set_connector(&company, "nadia", "sume", true).unwrap();
        let session = dir.path().join("a.jsonl");
        let handed = |print: &str| {
            let server = LaunchServer { id: "sume".into(), name: "Sume".into(), level: "write".into(), print: print.into(), shown: "https://mcp.sume.example".into() };
            crate::dispatch::record_launch_servers(&session, &company, &[server], false, None).unwrap();
        };
        handed("p1");
        let session_text = session.to_string_lossy().into_owned();
        let mcp = |tool: &str, input: serde_json::Value, bound: bool| {
            let target = target_of(tool, &input);
            let connector = launch_connector(&session, &company, tool).filter(|_| bound);
            NewCommandAsk { tool: tool.into(), target, input, bound, cwd_usual: true, session: Some(session_text.clone()), connector, ..ask() }
        };
        let hash_of = |new: &NewCommandAsk| ask_hash(&new.tool, &new.cwd, &new.target, &new.input, new.connector.as_ref());
        let cost = |model: &str| mcp("mcp__sume__estimate_image_cost", json!({"model": model, "prompt": "a fox at dusk ".repeat(12)}), true);
        let (one, two, three) = (cost("a"), cost("b"), cost("c"));
        let elsewhere = mcp("mcp__other__x", json!({}), true);
        let unbound = mcp("mcp__sume__generate_image", json!({"prompt": "x"}), false);
        let items: Vec<Approval> = [&one, &two, &three, &elsewhere, &unbound].iter().map(|new| ask_command(&company, new).unwrap()).collect();
        let shown_ask = |item: &Approval| shown(&company, item.clone()).access.unwrap();
        let first = shown_ask(&items[0]);
        assert_eq!((first.connector.as_str(), first.connector_name.as_str(), first.connector_shown.as_str()), ("sume", "Sume", "https://mcp.sume.example"));
        assert_ne!(first.hash, call_hash(&one.tool, &one.cwd, &one.target, &one.input), "the press is bound to the setup too");
        for item in &items[3..] {
            assert!(shown_ask(item).connector.is_empty());
            assert!(answer_command(&company, item.n, CommandAnswer::Always, &shown_ask(item).hash).is_err());
        }
        // The session's setup changed after it was filed: refused, nothing kept.
        handed("p2");
        assert!(answer_command(&company, items[0].n, CommandAnswer::Always, &hash_of(&one)).is_err());
        assert!(rules(&company).is_empty());
        assert_eq!(get(&company, items[0].n).status, Status::Pending);
        handed("p1");
        let decided = answer_command(&company, items[0].n, CommandAnswer::Always, &hash_of(&one)).unwrap();
        assert_eq!((decided.status, decided.decision_note.as_deref()), (Status::Approved, Some(ALWAYS_ALLOWED)));
        assert!(covers_connector(&company, "nadia", &session, "mcp__sume__generate_image"), "every tool of it from now on");
        assert_eq!(rules(&company).len(), 1);
        for (item, new) in items.iter().zip([&one, &two, &three]) {
            assert_eq!(get(&company, item.n).status, Status::Approved);
            assert_eq!(private_decision(&company, item.n, &session_text, &hash_of(new)), Some(true));
        }
        assert_eq!(get(&company, items[3].n).status, Status::Pending);
        assert_eq!(get(&company, items[4].n).status, Status::Pending);
    }

    /// Always allow on an edit or a web fetch allows that tool for the bot, and its other calls
    /// of it waiting now.
    #[test]
    fn always_allow_on_one_of_the_agents_own_tools_allows_that_tool() {
        use super::super::command_rules::{covers_tool_call, rules};
        let (dir, company) = company();
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        // The run's folder, as Loomfox launched it: an edit is always allowed only inside it.
        let run = dir.path().join("forge");
        std::fs::create_dir_all(&run).unwrap();
        let session = dir.path().join("e.jsonl");
        crate::dispatch::record_launch_dir(&session, &run).unwrap();
        let session_text = session.to_string_lossy().into_owned();
        let call = |tool: &str, input: serde_json::Value, bound: bool| {
            let target = target_of(tool, &input);
            NewCommandAsk { tool: tool.into(), target, input, bound, cwd_usual: true, session: Some(session_text.clone()), ..ask() }
        };
        let hash_of = |new: &NewCommandAsk| call_hash(&new.tool, &new.cwd, &new.target, &new.input);
        let file = |name: &str| run.join(name).to_string_lossy().into_owned();
        let (edit, other_edit, fetch) = (call("Edit", json!({"file_path": file("a"), "old_string": "x", "new_string": "y"}), true), call("Edit", json!({"file_path": file("b")}), true), call("WebFetch", json!({"url": "https://example.com"}), true));
        let elsewhere = call("Edit", json!({"file_path": dir.path().join("state/command-rules.json").to_string_lossy()}), true);
        let unbound = call("Write", json!({"file_path": file("c")}), false);
        let items: Vec<Approval> = [&edit, &other_edit, &fetch, &unbound, &elsewhere].iter().map(|new| ask_command(&company, new).unwrap()).collect();
        assert_eq!(shown(&company, items[0].clone()).access.unwrap().tool_rule, "Edit");
        assert!(shown(&company, items[3].clone()).access.unwrap().tool_rule.is_empty());
        assert!(shown(&company, items[4].clone()).access.unwrap().tool_rule.is_empty(), "no Always allow for a file outside the run's folder");
        assert_eq!(shown(&company, items[0].clone()).access.unwrap().tool_folder, run.canonicalize().unwrap().to_string_lossy(), "the folder it is for");
        assert!(answer_command(&company, items[3].n, CommandAnswer::Always, &hash_of(&unbound)).is_err());
        answer_command(&company, items[0].n, CommandAnswer::Always, &hash_of(&edit)).unwrap();
        assert!(covers_tool_call(&company, "nadia", "Edit", &json!({"file_path": file("d")}), Some(&run)));
        assert!(!covers_tool_call(&company, "nadia", "WebFetch", &json!({"url": "https://example.com"}), None));
        assert_eq!(get(&company, items[1].n).status, Status::Approved, "the other edit waiting too");
        assert_eq!(get(&company, items[2].n).status, Status::Pending, "not the web fetch");
        assert_eq!(get(&company, items[4].n).status, Status::Pending, "nor an edit outside the run's folder");
        assert_eq!(rules(&company).len(), 1);
    }
}
