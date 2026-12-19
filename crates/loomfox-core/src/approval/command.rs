//! Command requests: a bot's agent asks to run something its settings say to ask about ("Nadia
//! wants to run git push"). Its permission hook files the request ([`ask_command`]) and waits;
//! you answer in Needs you, the bell, a toast or a banner ([`answer_command`]); the hook reads
//! the answer ([`private_decision`]) and hands it to the agent. Nobody answers in time: the hook
//! denies it and says why ([`expire_command`]).
//!
//! Loomfox never answers for you, and only ever lets one call through: Allow once or Deny.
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
/// The note on a command request you denied.
pub const DENIED: &str = "Denied";
/// The start of the note on a command request nobody answered in time.
pub const TIMED_OUT: &str = "No answer in";
/// The note on a command request its agent stopped waiting on (its turn ended).
pub const GONE: &str = "The agent stopped waiting for this.";

/// The most a request may hold for you to read; a longer call is denied without asking.
pub const MAX_TARGET: usize = 64 * 1024;

/// How long a command request waits for you before its hook denies it: 9 minutes, under
/// the 10 the hook is given ([`WAIT_SECS`] < the hook's timeout).
pub const WAIT_SECS: u64 = 9 * 60;

/// Your answer to a command request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandAnswer {
    Once,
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
    /// The project's name, or the channel ("#contribution").
    pub place: String,
    pub project: Option<String>,
    pub task: Option<String>,
    pub channel: Option<String>,
    /// The session file its run writes: one request per call, closed when its turn ends.
    pub session: Option<String>,
    /// Seconds until it is denied ([`WAIT_SECS`]).
    pub wait_secs: u64,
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
    /// [`target_hash`] of `target`.
    pub hash: String,
}

impl CommandRecord {
    /// "Nadia wants to run git push origin task/2".
    pub fn title(&self) -> String {
        format!("{} wants to run {}", self.name, first_line(&self.target))
    }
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

/// Whether a row's one line ([`first_line`]) would show anything other than the whole call
/// (several lines, long, spaces around it, control characters): then it opens in full on its
/// page before it can be allowed.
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

/// The hash a request is bound to: of the exact text you are shown.
pub fn target_hash(target: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(target.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn canonical(company: &Path) -> String {
    company.canonicalize().unwrap_or_else(|_| company.to_path_buf()).to_string_lossy().into_owned()
}

/// A file in Loomfox's own state folder `dir`, named for `key`.
fn state_path(dir: &str, key: &str) -> Option<PathBuf> {
    use sha2::Digest;
    let name: String = sha2::Sha256::digest(key.as_bytes()).iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    crate::git::state_file(dir).map(|dir| dir.join(format!("{name}.json")))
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
    (record.company == canonical(company) && record.n == n && target_hash(&record.target) == record.hash).then_some(record)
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
    let hash = target_hash(&new.target);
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
        hash: hash.clone(),
        expires: Some(expires),
        ..AccessRequest::default()
    };
    let item = create(company, &NewApproval {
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

/// `item` as the screens show it: for a command request, what it asks, who asks and its hash
/// come from its record ([`record`]), whatever the company folder says. One with no record
/// shows as a request Loomfox can't check, with no command and no hash, so it can only be
/// denied.
pub fn shown(company: &Path, mut item: Approval) -> Approval {
    if !is_command(&item) {
        return item;
    }
    let record = record(company, item.n);
    if let Some(ask) = item.access.as_mut() {
        match &record {
            Some(record) => {
                ask.fox = record.fox.clone();
                ask.agent = record.agent.clone();
                ask.tool = record.tool.clone();
                ask.target = record.target.clone();
                ask.hash = record.hash.clone();
                ask.session = Some(record.session.clone()).filter(|session| !session.is_empty());
            },
            None => {
                ask.target = String::new();
                ask.hash = String::new();
            },
        }
    }
    match record {
        Some(record) => {
            item.title = record.title();
            item.requested_by = record.fox;
        },
        None => item.title = "A command request Loomfox can't check".into(),
    }
    item
}

/// Whether `item` is past its time while still pending.
pub fn expired(item: &Approval, now: u64) -> bool {
    item.status == Status::Pending
        && command_of(item).and_then(|ask| ask.expires.as_deref()).and_then(time::parse_rfc3339).is_some_and(|at| at < now)
}

/// Records your answer to request `n`, pressed on a screen that showed the call hashing to
/// `shown_hash`. The bot, the session and the call come from its record, never the company
/// folder; Allow once is refused unless the record matches what you were shown. A request
/// already answered, timed out or gone can't be answered again.
pub fn answer_command(company: &Path, n: u32, answer: CommandAnswer, shown_hash: &str) -> Result<Approval, String> {
    let current = super::get(company, &n.to_string())?;
    command_of(&current).ok_or("This isn't a request to run a command.")?;
    if current.status != Status::Pending {
        return Err(match current.decision_note.as_deref() {
            Some(note) => format!("This request was already answered: {note}"),
            None => "This request was already answered.".into(),
        });
    }
    if expired(&current, time::now_secs()) {
        return Err("This request timed out: the bot was told no.".into());
    }
    let record = record(company, n);
    let (status, note) = match answer {
        CommandAnswer::Once => {
            let Some(record) = &record else { return Err("Loomfox can't check this request, so it can't be allowed. Deny it.".into()) };
            if shown_hash.is_empty() || record.hash != shown_hash {
                return Err("This request changed since it was shown, so it wasn't allowed. Open it again.".into());
            }
            (Status::Approved, ALLOWED_ONCE)
        },
        CommandAnswer::Deny => (Status::Declined, DENIED),
    };
    if let Some(record) = &record {
        let file = answer_file(company, n, &record.session).ok_or("No folder for Loomfox's own settings: set HOME.")?;
        let answer = serde_json::json!({ "n": n, "session": record.session, "hash": record.hash, "allow": status == Status::Approved });
        write_private(&file, &answer)?;
    }
    update(&current, |meta| {
        meta.status = status;
        meta.decision_note = Some(note.into());
        meta.decided_at = Some(time::now());
        meta.snoozed_until = None;
    })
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
        if command_of(&item).is_some() && record(company, item.n).is_some_and(|record| record.session == session) {
            let _ = update(&item, |meta| {
                meta.status = Status::Declined;
                meta.decision_note = Some(GONE.into());
                meta.decided_at = Some(time::now());
            });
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
            wait_secs: WAIT_SECS,
            ..NewCommandAsk::default()
        }
    }

    fn get(company: &Path, n: u32) -> Approval {
        super::super::get(company, &n.to_string()).unwrap()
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
    fn once_deny_and_timeout() {
        let (_dir, company) = company();
        let item = ask_command(&company, &ask()).unwrap();
        let hash = target_hash(PUSH);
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
        let hash = target_hash(PUSH);
        // The agent rewrites the title, the target and the bot in the company folder.
        let text = std::fs::read_to_string(&item.file)
            .unwrap()
            .replace("Nadia wants to run", "Nadia wants to run git status ·")
            .replace(&format!("target = \"{PUSH}\""), "target = \"git status\"")
            .replace("fox = \"nadia\"", "fox = \"mira\"");
        std::fs::write(&item.file, text).unwrap();
        let shown = shown(&company, get(&company, item.n));
        assert_eq!(shown.title, format!("Nadia wants to run {PUSH}"));
        let ask = shown.access.as_ref().unwrap();
        assert_eq!((ask.target.as_str(), ask.fox.as_str(), ask.hash.as_str()), (PUSH, "nadia", hash.as_str()));
        // A press for what the forged text says is refused; what was shown is allowed.
        assert!(answer_command(&company, item.n, CommandAnswer::Once, &target_hash("git status")).is_err());
        answer_command(&company, item.n, CommandAnswer::Once, &hash).unwrap();
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &hash), Some(true));
    }

    #[test]
    fn a_mismatched_or_missing_record_is_never_allowed() {
        let (_dir, company) = company();
        let hash = target_hash(PUSH);
        // The record changed between what you saw and your press.
        let item = ask_command(&company, &ask()).unwrap();
        let file = record_file(&company, item.n).unwrap();
        let other = CommandRecord { target: "git push --force".into(), hash: target_hash("git push --force"), ..record(&company, item.n).unwrap() };
        std::fs::write(&file, serde_json::to_string(&other).unwrap()).unwrap();
        assert!(answer_command(&company, item.n, CommandAnswer::Once, &hash).is_err());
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
            access: Some(AccessRequest { kind: AccessKind::Command, fox: "nadia".into(), target: "git status".into(), hash: target_hash("git status"), ..AccessRequest::default() }),
            ..NewApproval::default()
        })
        .unwrap();
        assert!(answer_command(&company, forged.n, CommandAnswer::Once, &target_hash("git status")).is_err());
        assert_eq!(shown(&company, forged.clone()).title, "A command request Loomfox can't check");
        answer_command(&company, forged.n, CommandAnswer::Deny, "").unwrap();
    }

    #[test]
    fn an_answer_the_agent_writes_doesnt_count() {
        let (_dir, company) = company();
        let item = ask_command(&company, &ask()).unwrap();
        let hash = target_hash(PUSH);
        // Approved in the company folder: nothing for the hook.
        let text = std::fs::read_to_string(&item.file).unwrap().replace("status = \"pending\"", "status = \"approved\"");
        std::fs::write(&item.file, text).unwrap();
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &hash), None);
        // Your Allow once is for this request, session and call only.
        let item = ask_command(&company, &ask()).unwrap();
        answer_command(&company, item.n, CommandAnswer::Once, &hash).unwrap();
        assert_eq!(private_decision(&company, item.n, "/s/other.jsonl", &hash), None, "another session");
        assert_eq!(private_decision(&company, item.n, "/s/a.jsonl", &target_hash("git push --force")), Some(false), "another call");
    }

    #[test]
    fn a_request_past_its_time_waits_on_nothing() {
        let (_dir, company) = company();
        let item = ask_command(&company, &NewCommandAsk { wait_secs: 1, ..ask() }).unwrap();
        assert!(!item.waiting(time::now_secs() + 5));
        assert!(expired(&item, time::now_secs() + 5));
    }
}
