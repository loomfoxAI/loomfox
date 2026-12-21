//! Typing waiting mail into an agent's terminal, the way to reach a session between turns.
//!
//! Claude Code also gets mail at the end of a turn through its Stop hook (see
//! `loomfox_agents::hook`); this is for a session already sitting idle, and for Codex, whose
//! notify hook can't hand anything back. Mail is typed in only when it can't land on top of a
//! person: the agent's last turn must have ended (its Stop hook or notify said Ready or Idle),
//! nothing they typed may still be at the prompt, not sent (the screen says when a draft was
//! deleted), and nobody may have typed for [`QUIET_FOR`]. A host or session that can't say never gets mail typed in; the
//! mail stays waiting and the tab shows it. It goes in as one bracketed paste, then Enter, so
//! the lines of a message can't each become a prompt of their own.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use loomfox_agents::SessionStatus;
use loomfox_agents::session;
use loomfox_core::agents::AgentsFile;
use loomfox_core::{dispatch, mail, orchestrate};
use loomfox_term::{CellSnapshot, Snapshot, TermColor};

use crate::Info;
use crate::client::Host;

/// How long since a person last typed before mail may be typed in.
pub const QUIET_FOR: Duration = Duration::from_secs(3);
/// The same, for a tab retrying mail that waited: longer, so a draft someone paused over isn't
/// sent along with it.
pub const RETRY_QUIET: Duration = Duration::from_secs(30);

/// Why mail waits for what you typed: it is still at the prompt, not sent.
pub const DRAFT: &str = "someone has started a message";

/// The end of the Needs you line while an agent shows a choice, after its name ("Claude Code is
/// asking something"): its mail waits until the screen is back at the prompt.
pub const ASKING_SUFFIX: &str = " is asking something";
/// The same for Codex: a command approval (Codex reports nothing when it asks).
pub const CODEX_ASKING: &str = "Codex asks to run a command. Open the session to answer.";

/// What a session at a choice says it needs: the agent's name, asking (a custom agent's from
/// the agents.toml of the globe `session_file` is in); Codex's command approval says so.
pub fn asking_detail(agent: &str, session_file: &Path) -> String {
    use loomfox_agents::catalog;
    let agent = agent.trim();
    // A session that never said which agent it runs.
    if agent.is_empty() {
        return format!("The agent{ASKING_SUFFIX}");
    }
    let globe = session_file.ancestors().find(|dir| dir.parent().and_then(Path::file_name) == Some("globes".as_ref()));
    let file = globe.and_then(|globe| AgentsFile::load(&AgentsFile::path(globe)).ok()).unwrap_or_default();
    match catalog::agents(&file).into_iter().find(|spec| spec.id == agent) {
        Some(spec) if spec.hooks == catalog::Hooks::Codex => CODEX_ASKING.to_string(),
        Some(spec) => format!("{}{ASKING_SUFFIX}", spec.name),
        None => format!("{agent}{ASKING_SUFFIX}"),
    }
}

/// Whether `detail` is one [`asking_detail`] wrote.
pub fn is_asking(detail: &str) -> bool {
    detail.ends_with(ASKING_SUFFIX) || detail == CODEX_ASKING
}

/// Whether `screen` (a terminal's text) shows a choice the agent is waiting on: numbered options
/// under a selection marker, "Enter to confirm", or "Do you want…" over numbered options. Only the
/// bottom of the screen counts, so a numbered list in an answer above doesn't.
pub fn shows_choice(screen: &str) -> bool {
    // A boxed dialog's frame (`│ ❯ 1. Yes`) isn't part of its lines.
    let frame: &[char] = &['│', '┃', '║', '╭', '╮', '╰', '╯', '─', '━', '|', ' '];
    let lines: Vec<&str> = screen.lines().map(|line| line.trim_matches(frame).trim()).filter(|line| !line.is_empty()).collect();
    let bottom = &lines[lines.len().saturating_sub(14)..];
    let numbered = |line: &str| {
        let rest = line.trim_start_matches(['❯', '›', '>', ' ']);
        rest.split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    // Claude Code marks the picked option with ❯, Codex with ›.
    let picked = bottom.iter().any(|line| line.starts_with(['❯', '›', '>']) && numbered(line));
    let options = bottom.iter().filter(|line| numbered(line)).count() >= 2;
    let confirm = bottom.iter().any(|line| line.to_ascii_lowercase().contains("enter to confirm"));
    let asks = bottom.iter().any(|line| line.contains("Do you want"));
    (picked && options) || confirm || (asks && options)
}

/// What happened to a session's mail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Typed in: this many messages.
    Typed(usize),
    /// Left waiting, for the reason given.
    Waiting(usize, std::borrow::Cow<'static, str>),
    /// Nothing to deliver, or the session isn't a running dispatch.
    Nothing,
}

/// Where a session's agent is, from its record: its latest status, and when its last turn ended
/// (the latest Ready or Idle, which Claude Code's Stop hook and Codex's notify write).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub status: Option<SessionStatus>,
    /// Seconds since the Unix epoch.
    pub ended_at: Option<u64>,
}

/// What a session was before the choice it was last marked with: Ready after a dialog that came
/// at the end of a turn (so waiting mail can go in), Working mid-turn. It is that again once the
/// choice is gone.
pub fn before_choice(records: &[session::Record]) -> SessionStatus {
    let mut asked = false;
    for record in records.iter().rev() {
        if let session::SessionEvent::Status { status, detail } = &record.event {
            if detail.as_deref().is_some_and(is_asking) {
                asked = true;
            } else if asked {
                return *status;
            }
        }
    }
    SessionStatus::Working
}

/// Whether the status at `at` only takes a choice back, at a prompt that was already Ready: no
/// turn ended then.
fn takes_back(records: &[session::Record], at: usize) -> bool {
    let session::SessionEvent::Status { status, detail: None } = &records[at].event else { return false };
    let asked = records[..at].iter().rev().find_map(|record| match &record.event {
        session::SessionEvent::Status { detail, .. } => Some(detail.as_deref().is_some_and(is_asking)),
        _ => None,
    });
    asked == Some(true) && before_choice(&records[..at]) == *status
}

impl Turn {
    pub fn of(records: &[session::Record]) -> Self {
        let ended_at = records.iter().enumerate().rev().filter(|(at, _)| !takes_back(records, *at)).find_map(|(_, record)| match &record.event {
            session::SessionEvent::Status { status: SessionStatus::Ready | SessionStatus::Idle, .. } => {
                Some(loomfox_core::time::parse_rfc3339(&record.ts))
            },
            _ => None,
        });
        Self { status: session::latest_status(records), ended_at: ended_at.flatten() }
    }
}

/// Whether mail may be typed into `info` now: the agent between turns (or, `interrupting`, in a
/// turn it can be stopped from with Esc), nobody typing, and nothing at the prompt still to send.
pub fn may_type(info: &Info, turn: Turn, interrupting: bool) -> Result<(), &'static str> {
    may_type_after(info, turn, interrupting, QUIET_FOR)
}

/// [`may_type`] with nobody typing for `quiet`.
pub fn may_type_after(info: &Info, turn: Turn, interrupting: bool, quiet: Duration) -> Result<(), &'static str> {
    if info.exited.is_some() {
        return Err("the session has ended");
    }
    // At its agent's folder-trust prompt (the host says so): Enter would answer it, and only you
    // do. The same gate as the host's own hold on typed input there.
    if info.at_trust {
        return Err("the agent asks you to trust its folder");
    }
    // Asking you something, or saying nothing: never typed over, interrupt or not.
    match turn.status {
        None => return Err("can't tell what the agent is doing"),
        Some(SessionStatus::NeedsYou) => return Err("the agent is waiting on you"),
        Some(SessionStatus::Working) if !interrupting => return Err("the agent is busy"),
        Some(_) => {},
    }
    match info.input_idle_ms {
        None => return Err("can't tell whether someone is typing"),
        Some(idle) if u128::from(idle) < quiet.as_millis() => return Err("someone is typing"),
        Some(_) => {},
    }
    // A draft waits for you however long ago you typed it. From a host too old to say, only typing
    // since the turn ended is one.
    let typed = match info.draft {
        Some(true) => return Err(DRAFT),
        Some(false) => info.sent_ms.or(info.last_input_ms),
        None => info.last_input_ms,
    };
    // Sent since the turn ended: it hasn't really ended (a status from a notify-only agent can be
    // old). Within the same second counts as after.
    match (typed, turn.ended_at) {
        (None, _) => return Err("can't tell whether someone is typing"),
        (Some(0), _) => {},
        (Some(typed), Some(ended)) if typed < ended.saturating_mul(1000) => {},
        (Some(_), _) => return Err(DRAFT),
    }
    Ok(())
}

/// Whether `screen` shows its agent's prompt with nothing typed there: Claude Code's box between
/// two rules, or the hint Codex shows only in an empty one. False when it can't be told.
fn prompt_is_empty(screen: &Snapshot) -> bool {
    let shown = |cells: &[CellSnapshot]| cells.iter().filter(|cell| !cell.spacer && !cell.c.is_whitespace() && cell.c != '\0').cloned().collect::<Vec<_>>();
    // The hint: all faint, but for a first letter the cursor is drawn over (its colours swapped).
    let hint = |cells: &[CellSnapshot]| {
        cells.split_first().is_some_and(|(first, rest)| (first.dim || first.fg == TermColor::Background) && !rest.is_empty() && rest.iter().all(|cell| cell.dim))
    };
    let starts = |row: &[CellSnapshot], mark: char| row.first().is_some_and(|cell| cell.c == mark);
    let rule = |row: &Vec<CellSnapshot>| row.len() >= 4 && row[..4].iter().all(|cell| cell.c == '─');
    if let Some(bottom) = screen.rows.iter().rposition(rule)
        && let Some(top) = screen.rows[..bottom].iter().rposition(rule)
    {
        let mut lines = screen.rows[top + 1..bottom].iter();
        let Some(first) = lines.next().filter(|row| starts(row, '❯')) else { return false };
        let text = shown(&first[1..]);
        return (text.is_empty() || hint(&text)) && lines.all(|row| shown(row).is_empty());
    }
    screen.rows.iter().rfind(|row| starts(row, '›')).is_some_and(|row| hint(&shown(&row[1..])))
}

fn same_file(a: &Path, b: &Path) -> bool {
    let canonical = |path: &Path| loomfox_core::platform::real_path(path).unwrap_or_else(|_| path.to_path_buf());
    canonical(a) == canonical(b)
}

/// The live host session running `session_file`.
fn live_session(host: &Arc<Host>, session_file: &Path) -> Option<Info> {
    host.list().ok()?.into_iter().find(|info| {
        info.exited.is_none() && info.meta["session"].as_str().is_some_and(|path| same_file(Path::new(path), session_file))
    })
}

/// Types the mail waiting for the dispatch in `session_file` into its terminal, if it may (see
/// [`may_type`]). With `interrupt`, presses Esc first to stop the agent's turn. Uses the running
/// session host only; with none there is no terminal to type into.
pub fn deliver(host_dir: &Path, session_file: &Path, interrupt: bool) -> Delivery {
    deliver_after(host_dir, session_file, interrupt, QUIET_FOR)
}

/// Whether the agent of a session started again in place (resumed or restarted) has said
/// anything itself since: a hook's status, its transcript. Until then what its screen shows is
/// unknown (a dialog may still come up, where Enter would pick an option), so nothing is typed
/// in. What Loomfox writes at the resume ([`crate::recover::RECOVERED`]) isn't the agent's
/// word, and what it says while starting (Claude Code's SessionStart, its conversation's id
/// and transcript) may come before such a dialog draws: that counts only once nothing more came for
/// [`START_QUIET`] (by `now`, seconds since the epoch). A session never started again: yes.
pub fn agent_back(records: &[session::Record], now: u64) -> bool {
    let restarted = |record: &session::Record| matches!(record.event, session::SessionEvent::Resumed { .. } | session::SessionEvent::Restarted { .. });
    let Some(at) = records.iter().rposition(restarted) else { return true };
    let since = &records[at + 1..];
    // Loomfox's own lines: the resume's status, and a task link changed (a task deleted or
    // brought back), which the agent never wrote.
    let ours = |record: &session::Record| {
        matches!(&record.event, session::SessionEvent::Status { detail, .. } if detail.as_deref() == Some(crate::recover::RECOVERED))
            || matches!(record.event, session::SessionEvent::Relinked { .. })
    };
    let starting = |record: &session::Record| match &record.event {
        session::SessionEvent::Conversation { .. } | session::SessionEvent::Transcript { .. } => true,
        session::SessionEvent::Status { detail, .. } => detail.as_deref() == Some("SessionStart"),
        _ => false,
    };
    if since.iter().any(|record| !ours(record) && !starting(record)) {
        return true;
    }
    // Whole seconds, so one more: at least START_QUIET has passed.
    since.iter().any(starting)
        && since.last().and_then(|record| loomfox_core::time::parse_rfc3339(&record.ts)).is_some_and(|last| last + START_QUIET.as_secs() < now)
}

/// How long an agent that has only said it is starting stays quiet before it counts as back.
pub const START_QUIET: Duration = Duration::from_secs(2);

/// Now, in seconds since the epoch, for [`agent_back`].
pub fn epoch_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// [`deliver`], typing in only after nobody has typed for `quiet` ([`RETRY_QUIET`] for a tab's
/// retry).
pub fn deliver_after(host_dir: &Path, session_file: &Path, interrupt: bool, quiet: Duration) -> Delivery {
    let Some((company, run)) = dispatch::by_session_file(session_file) else { return Delivery::Nothing };
    if run.ended.is_some() {
        return Delivery::Nothing;
    }
    let mailbox = mail::Mailbox::Dispatch(run.n);
    let waiting = mail::waiting(&company, &mailbox).len();
    if waiting == 0 {
        return Delivery::Nothing;
    }
    let Ok(host) = Host::connect(host_dir) else { return Delivery::Waiting(waiting, "no session host".into()) };
    let Some(mut info) = live_session(&host, session_file) else {
        return Delivery::Waiting(waiting, "the session isn't open".into());
    };
    let records = session::read(session_file).unwrap_or_default();
    if !agent_back(&records, epoch_now()) {
        host.close();
        return Delivery::Waiting(waiting, "its agent is still starting".into());
    }
    let mut turn = Turn::of(&records);
    // Held for a choice on screen (see below): back at the prompt, it's Ready again.
    let held = turn.status == Some(SessionStatus::NeedsYou) && latest_detail(&records).as_deref().is_some_and(is_asking);
    let mut seen: Option<(loomfox_term::Terminal, Snapshot)> = None;
    if held {
        let Ok(mut terminal) = host.attach(&info) else { return Delivery::Waiting(waiting, "no session host".into()) };
        let screen = settled(&mut terminal);
        if shows_choice(&screen.text()) {
            host.close();
            return Delivery::Waiting(waiting, asking_detail(agent_of(&records), session_file).into());
        }
        let _ = session::append(session_file, session::SessionEvent::Status { status: before_choice(&records), detail: None });
        turn = Turn::of(&session::read(session_file).unwrap_or_default());
        seen = Some((terminal, screen));
    }
    // A draft may have been deleted since: the screen says.
    let may = may_type_after(&info, turn, interrupt, quiet);
    if let Err(reason) = may
        && (reason != DRAFT || info.draft != Some(true))
    {
        host.close();
        return Delivery::Waiting(waiting, reason.into());
    }
    // A choice on screen (a dialog, a menu): never typed into, as Enter would pick an option.
    // The session is Needs you until the screen is back at the prompt; then the mail goes in.
    let (_terminal, screen) = match seen {
        Some(seen) => seen,
        None => {
            let Ok(mut terminal) = host.attach(&info) else { return Delivery::Waiting(waiting, "no session host".into()) };
            let screen = settled(&mut terminal);
            (terminal, screen)
        },
    };
    if shows_choice(&screen.text()) {
        let asking = asking_detail(agent_of(&records), session_file);
        let _ = session::append(session_file, session::SessionEvent::Status {
            status: SessionStatus::NeedsYou,
            detail: Some(asking.clone()),
        });
        host.close();
        return Delivery::Waiting(waiting, asking.into());
    }
    // Nobody may have typed while the screen was read either.
    let still = live_session(&host, session_file).filter(|now| now.input_idle_ms >= info.input_idle_ms);
    info.draft = info.draft.map(|draft| draft && !prompt_is_empty(&screen));
    if let Err(reason) = still.ok_or("someone is typing").and_then(|_| may_type_after(&info, turn, interrupt, quiet)) {
        host.close();
        return Delivery::Waiting(waiting, reason.into());
    }
    if interrupt {
        if host.inject(info.id, b"\x1b").is_err() {
            return Delivery::Waiting(waiting, "no session host".into());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let delivery = type_mail(&company, &mailbox, |bytes| host.inject(info.id, bytes).is_ok(), || {
        std::thread::sleep(Duration::from_millis(50));
        host.inject(info.id, b"\r").is_ok()
    });
    std::thread::sleep(Duration::from_millis(100));
    host.close();
    delivery
}

/// The terminal's screen once it has stopped drawing (at most about a second).
fn settled(terminal: &mut loomfox_term::Terminal) -> Snapshot {
    let start = std::time::Instant::now();
    let mut last = std::time::Instant::now();
    while start.elapsed() < Duration::from_millis(1_200) {
        if terminal.poll() > 0 {
            last = std::time::Instant::now();
        } else if last.elapsed() >= Duration::from_millis(200) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    terminal.snapshot()
}

/// The agent a session runs, from its start record.
fn agent_of(records: &[session::Record]) -> &str {
    records
        .iter()
        .find_map(|record| match &record.event {
            session::SessionEvent::Start { agent, .. } => Some(agent.as_str()),
            _ => None,
        })
        .unwrap_or_default()
}

/// The detail of the session's latest status, if it has one.
fn latest_detail(records: &[session::Record]) -> Option<String> {
    records.iter().rev().find_map(|record| match &record.event {
        session::SessionEvent::Status { detail, .. } => Some(detail.clone()),
        _ => None,
    })?
}

/// Mail as one bracketed paste: its text can hold no control characters (so no paste-end marker
/// and no Escape), and its line breaks stay inside the paste rather than acting as Enter.
fn paste_of(mails: &[mail::Mail]) -> Vec<u8> {
    let mut bytes = b"\x1b[200~".to_vec();
    bytes.extend_from_slice(loomfox_term::sanitize_paste(&mail::banners(mails, "loomfox")).as_bytes());
    bytes.extend_from_slice(b"\x1b[201~");
    bytes
}

/// Takes `mailbox`'s waiting mail and pastes it in with `paste`, then presses Enter with `enter`
/// as a separate write. Taken only now, so mail left waiting by an earlier check stays in `new/`
/// for the next try; and if the paste fails it goes back there, still counted on the tab as
/// waiting, rather than marked delivered unread. (Once pasted it's delivered: if only the Enter is
/// lost, the message sits at the prompt for a person to send.)
fn type_mail(
    company: &Path,
    mailbox: &mail::Mailbox,
    paste: impl FnOnce(&[u8]) -> bool,
    enter: impl FnOnce() -> bool,
) -> Delivery {
    let mails = mail::take(company, mailbox);
    if mails.is_empty() {
        return Delivery::Nothing;
    }
    if paste(&paste_of(&mails)) {
        let _ = enter();
        Delivery::Typed(mails.len())
    } else {
        mail::put_back(company, mailbox, &mails);
        Delivery::Waiting(mails.len(), "it couldn't be typed in".into())
    }
}

/// Delivers to every running dispatch with mail waiting (after a `send`), returning the session
/// files reached.
pub fn deliver_all(host_dir: &Path, company: &Path, interrupt: bool) -> Vec<PathBuf> {
    deliver_all_except(host_dir, company, interrupt, None)
}

/// Like [`deliver_all`], skipping `skip_dispatch` (a dispatch that just completed, even if its
/// end time couldn't be written to disk).
pub fn deliver_all_except(host_dir: &Path, company: &Path, interrupt: bool, skip_dispatch: Option<u32>) -> Vec<PathBuf> {
    let Some(company) = loomfox_core::Company::open(company) else { return Vec::new() };
    let mut reached: Vec<PathBuf> = deliver_each(host_dir, &company, interrupt, skip_dispatch)
        .into_iter()
        .filter_map(|(file, delivery)| matches!(delivery, Delivery::Typed(_)).then_some(file))
        .collect();
    // Mail held for a bot whose session waits after a host loss resumes that session.
    reached.extend(crate::recover::resume_held(host_dir, &company));
    reached
}

/// Delivers to every running dispatch with mail waiting but `skip_dispatch`, and says what came of
/// each one's.
pub(crate) fn deliver_each(host_dir: &Path, company: &loomfox_core::Company, interrupt: bool, skip_dispatch: Option<u32>) -> Vec<(PathBuf, Delivery)> {
    let mut each = Vec::new();
    for run in dispatch::list(company) {
        if Some(run.n) == skip_dispatch || run.ended.is_some() || orchestrate::waiting_for_session(&run.session_file) == 0 {
            continue;
        }
        each.push((run.session_file.clone(), deliver(host_dir, &run.session_file, interrupt)));
    }
    each
}

#[cfg(test)]
mod tests {
    /// A session started again in place is typed into only once its agent has said something
    /// itself since; Loomfox's own "Recovered" isn't its word, and its SessionStart counts only
    /// once it has been quiet a while.
    #[test]
    fn a_resumed_agent_is_typed_into_only_once_it_speaks() {
        use loomfox_agents::session::{Record, SessionEvent};
        let at = |secs: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs));
        let record = |secs: u64, event: SessionEvent| Record { ts: at(secs), event };
        let status = |secs, status, detail: Option<&str>| record(secs, SessionEvent::Status { status, detail: detail.map(str::to_string) });
        let now = 1_000_000;
        let ready = status(now, super::SessionStatus::Ready, Some("Done"));
        assert!(super::agent_back(std::slice::from_ref(&ready), now), "never started again");
        let resumed = record(now - 10, SessionEvent::Resumed { cmd: "claude --resume x".into(), restored: true, conversation: None });
        let recovered = status(now - 10, super::SessionStatus::Idle, Some(crate::recover::RECOVERED));
        assert!(!super::agent_back(&[ready.clone(), resumed.clone(), recovered.clone()], now));
        assert!(super::agent_back(&[resumed.clone(), recovered.clone(), ready.clone()], now), "its turn ended");
        assert!(!super::agent_back(&[resumed.clone(), recovered.clone(), ready.clone(), resumed.clone(), recovered.clone()], now), "started again once more");
        // Its SessionStart, maybe before a dialog draws: only once quiet a while.
        let started = |secs| status(secs, super::SessionStatus::Idle, Some("SessionStart"));
        let conversation = |secs| record(secs, SessionEvent::Conversation { id: "x".into() });
        assert!(!super::agent_back(&[resumed.clone(), recovered.clone(), started(now)], now), "it has only just started");
        assert!(!super::agent_back(&[resumed.clone(), recovered.clone(), started(now - 1), conversation(now - 1)], now));
        assert!(super::agent_back(&[resumed.clone(), recovered.clone(), started(now - 3), conversation(now - 3)], now), "quiet since");
        let transcript = |secs| record(secs, SessionEvent::Transcript { path: "/t/x.jsonl".into() });
        assert!(!super::agent_back(&[resumed.clone(), recovered.clone(), started(now - 1), transcript(now - 1)], now), "its transcript, at start");
        assert!(super::agent_back(&[resumed.clone(), recovered.clone(), started(now - 3), transcript(now - 3)], now));
        assert!(!super::agent_back(&[resumed, recovered], now + 60), "Loomfox's own word never counts");
    }

    #[test]
    fn asking_names_the_agent() {
        let root = tempfile::tempdir().unwrap();
        let globe = root.path().join("globes/demo");
        let file = globe.join("companies/acme/projects/web/sessions/s1.jsonl");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut agents = loomfox_core::agents::AgentsFile::default();
        agents.upsert(loomfox_core::agents::AgentEntry {
            id: "my-agent".into(),
            name: Some("My Agent".into()),
            command: Some("my-agent".into()),
            args: vec![],
            enabled: true,
            model: None,
        });
        agents.save(&loomfox_core::agents::AgentsFile::path(&globe)).unwrap();
        let asking = |agent: &str| super::asking_detail(agent, &file);
        assert_eq!(asking("claude"), "Claude Code is asking something");
        assert_eq!(asking("gemini"), "Gemini CLI is asking something");
        // A custom agent goes by its name in agents.toml; outside a globe, by its id.
        assert_eq!(asking("my-agent"), "My Agent is asking something");
        assert_eq!(super::asking_detail("my-agent", std::path::Path::new("/elsewhere/s1.jsonl")), "my-agent is asking something");
        assert_eq!(asking("codex"), super::CODEX_ASKING);
        assert!(["claude", "gemini", "", "codex", "my-agent"].iter().all(|agent| super::is_asking(&asking(agent))));
        assert!(!super::is_asking("the agent is busy"));
    }

    #[cfg(unix)]
    /// Socket paths are limited to about 100 bytes: `/tmp` on Unix, the temp folder on Windows.
    fn short_tmp() -> std::path::PathBuf {
        if cfg!(unix) { std::path::PathBuf::from("/tmp") } else { std::env::temp_dir() }
    }

    use super::*;
    use crate::GridSize;
    use serde_json::json;

    fn info(idle: Option<u64>) -> Info {
        Info {
            id: 1,
            pid: 2,
            program: "codex".into(),
            size: GridSize { cols: 80, rows: 24, cell_width: 8, cell_height: 16 },
            exited: None,
            meta: json!({}),
            input_idle_ms: idle,
            last_input_ms: Some(0),
            draft: None,
            sent_ms: None,
            at_trust: false,
        }
    }

    /// Between turns since `ended_at` (seconds), or in `status`.
    fn turn(status: SessionStatus, ended_at: u64) -> Turn {
        Turn { status: Some(status), ended_at: Some(ended_at) }
    }

    #[test]
    fn mail_that_fails_to_type_in_goes_back_to_waiting() {
        use loomfox_core::mail::{Kind, Mailbox, NewMail, delivered, post, waiting};
        let dir = tempfile::tempdir().unwrap();
        let mailbox = Mailbox::Dispatch(1);
        let new = || NewMail {
            from: "GOD".into(),
            from_name: "You".into(),
            to: "dispatch:1".into(),
            kind: Kind::Message,
            subject: String::new(),
            body: "hello".into(),
            reply_to: None,
            task: None,
            interrupt: false,
        };
        post(dir.path(), &mailbox, new()).unwrap();
        post(dir.path(), &mailbox, new()).unwrap();
        // The host goes away while typing: nothing is lost, both still wait.
        assert_eq!(type_mail(dir.path(), &mailbox, |_| false, || true), Delivery::Waiting(2, "it couldn't be typed in".into()));
        assert_eq!(waiting(dir.path(), &mailbox).len(), 2);
        assert!(delivered(dir.path(), &mailbox).is_empty());
        // The next try types them in, once.
        let mut typed = Vec::new();
        assert_eq!(type_mail(dir.path(), &mailbox, |bytes| { typed.extend_from_slice(bytes); true }, || true), Delivery::Typed(2));
        assert!(String::from_utf8_lossy(&typed).matches("hello").count() == 2);
        assert!(waiting(dir.path(), &mailbox).is_empty());
        assert_eq!(type_mail(dir.path(), &mailbox, |_| true, || true), Delivery::Nothing);
    }

    #[test]
    fn a_message_of_many_lines_goes_in_as_one_paste_then_one_enter() {
        use loomfox_core::mail::{Kind, Mailbox, NewMail, post};
        let dir = tempfile::tempdir().unwrap();
        let mailbox = Mailbox::Dispatch(1);
        post(dir.path(), &mailbox, NewMail {
            from: "GOD".into(),
            from_name: "You".into(),
            to: "dispatch:1".into(),
            kind: Kind::Message,
            subject: "two\nlines".into(),
            body: "first\r\nsecond\nthird\rrm -rf /\n\x1b[201~\ninjected\x1b[200~".into(),
            reply_to: None,
            task: None,
            interrupt: false,
        })
        .unwrap();
        let writes = std::cell::RefCell::new(Vec::<Vec<u8>>::new());
        let delivery = type_mail(
            dir.path(),
            &mailbox,
            |bytes| {
                writes.borrow_mut().push(bytes.to_vec());
                true
            },
            || {
                writes.borrow_mut().push(b"\r".to_vec());
                true
            },
        );
        assert_eq!(delivery, Delivery::Typed(1));
        let writes = writes.into_inner();
        assert_eq!(writes.len(), 2, "one paste, then Enter on its own");
        let paste = &writes[0];
        assert!(paste.starts_with(b"\x1b[200~") && paste.ends_with(b"\x1b[201~"));
        let inner = &paste[6..paste.len() - 6];
        // Nothing inside can end the paste early or press Escape; line breaks stay inside.
        assert!(!inner.contains(&0x1b));
        assert!(!inner.windows(6).any(|w| w == b"[201~"), "the body's paste-end text is defused");
        assert_eq!(writes[1], b"\r");
        let all: Vec<u8> = writes.concat();
        let outside: Vec<u8> = all[..0].iter().chain(&all[paste.len()..]).copied().collect();
        assert_eq!(outside, b"\r", "no Enter or newline outside the paste but the one");
        assert!(String::from_utf8_lossy(inner).contains("third"));
    }

    #[test]
    fn mail_is_typed_only_between_turns_with_nobody_typing() {
        let ready = turn(SessionStatus::Ready, 1_000);
        assert_eq!(may_type(&info(Some(5_000)), ready, false), Ok(()));
        assert_eq!(may_type(&info(Some(5_000)), turn(SessionStatus::Idle, 1_000), false), Ok(()));
        // An older host can't say who is typing: never type.
        assert!(may_type(&info(None), ready, false).is_err());
        assert!(may_type(&Info { last_input_ms: None, ..info(Some(5_000)) }, ready, false).is_err());
        assert!(may_type(&info(Some(500)), ready, false).is_err());
        assert!(may_type(&info(Some(5_000)), turn(SessionStatus::Working, 1_000), false).is_err());
        // Interrupting stops a busy turn, but still never over a person typing.
        assert_eq!(may_type(&info(Some(5_000)), turn(SessionStatus::Working, 1_000), true), Ok(()));
        assert!(may_type(&info(Some(500)), turn(SessionStatus::Working, 1_000), true).is_err());
        assert!(may_type(&Info { exited: Some(None), ..info(Some(5_000)) }, ready, false).is_err());
        // At the folder-trust prompt nothing is typed, not even to interrupt.
        assert!(may_type(&Info { at_trust: true, ..info(Some(5_000)) }, ready, true).is_err());
        // A tab's retry waits longer for the keys to go quiet.
        assert!(may_type_after(&info(Some(5_000)), ready, false, RETRY_QUIET).is_err());
        assert_eq!(may_type_after(&info(Some(31_000)), ready, false, RETRY_QUIET), Ok(()));
    }

    #[test]
    fn a_question_or_an_unknown_state_is_never_typed_over_even_to_interrupt() {
        let quiet = info(Some(60_000));
        for interrupting in [false, true] {
            assert_eq!(
                may_type(&quiet, turn(SessionStatus::NeedsYou, 1_000), interrupting),
                Err("the agent is waiting on you")
            );
            assert_eq!(may_type(&quiet, Turn::default(), interrupting), Err("can't tell what the agent is doing"));
        }
    }

    #[test]
    fn typing_after_the_turn_ended_is_a_draft_and_blocks_mail() {
        // The turn ended at t = 1000 s. Keys pressed before it were the prompt it answered.
        let ended = turn(SessionStatus::Ready, 1_000);
        let typed = |ms| Info { last_input_ms: Some(ms), ..info(Some(60_000)) };
        assert_eq!(may_type(&typed(999_000), ended, false), Ok(()));
        // After it (or within its second): a draft, or a stale status. However quiet the keys.
        assert_eq!(may_type(&typed(1_000_500), ended, false), Err("someone has started a message"));
        assert_eq!(may_type(&typed(1_000_000), ended, false), Err("someone has started a message"));
        assert_eq!(may_type_after(&typed(1_005_000), ended, true, RETRY_QUIET), Err("someone has started a message"));
        // Typed, and no turn end on record: can't be sure, so no.
        let unknown_end = Turn { status: Some(SessionStatus::Working), ended_at: None };
        assert!(may_type(&typed(999_000), unknown_end, true).is_err());
        assert_eq!(may_type(&info(Some(60_000)), unknown_end, true), Ok(()));
    }

    #[test]
    fn a_choice_on_screen_is_told_from_a_prompt() {
        let dialog = "⏺ Done.\n────\n  You already have auto-mode entries — add to them, or start fresh?\n\n  ❯ 1. Add to them\n    2. Start fresh\n    3. Cancel\n\n  Enter to confirm · Esc to cancel\n";
        assert!(shows_choice(dialog));
        assert!(shows_choice(" Do you want to make this edit to README.md?\n ❯ 1. Yes\n   2. Yes, allow all edits\n   3. No\n"));
        // An answer with a numbered list, then the prompt: not a choice.
        let answer = "⏺ Next steps:\n  1. Add the line\n  2. Commit it\n\n────\n❯ \n────\n  ⏵⏵ auto mode on\n";
        assert!(!shows_choice(answer));
        assert!(!shows_choice(""));
        // Claude Code's trust prompt, drawn in a box with no "Enter to confirm".
        assert!(shows_choice("╭──────────────╮\n│ Quick safety check │\n│ ❯ 1. Yes, I trust this folder │\n│   2. No, exit │\n╰──────────────╯\n"));
        // Codex's dialogs.
        assert!(shows_choice("  Trust this folder?\n› 1. Trust and continue\n  2. Back to Agent Command Center\n  enter continue · esc back\n"));
        assert!(!shows_choice("• Done: added the line.\n\n› Ask Codex to do anything\n  gpt-6-luna · 100% left\n"));
    }

    /// A host in this process, and a run of `agent` in a company: the folder to keep, the host's,
    /// the company's, and the run's session file.
    #[cfg(unix)]
    fn dispatched(agent: &str) -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        use loomfox_core::dispatch::{Run, save};
        let tmp = tempfile::Builder::new().prefix("lfw").tempdir_in(short_tmp()).unwrap();
        let host_dir = tmp.path().join("h");
        let run_dir = host_dir.clone();
        std::thread::spawn(move || crate::server::run(&run_dir).unwrap());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !host_dir.join("host.sock").exists() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let company = tmp.path().join("companies/co");
        let sessions = company.join("projects/p/sessions");
        std::fs::create_dir_all(sessions.join("runs")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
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
            agent: agent.into(),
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
        (tmp, host_dir, company, file)
    }

    /// What becomes of mail once the agent's turn has ended: you typed `keys`, a moment apart, at a
    /// prompt drawn as Claude Code draws it, while it worked or (`after`) since. `echo`: what you
    /// type shows there.
    #[cfg(unix)]
    fn mail_after_a_turn_with(keys: &[&str], echo: bool, after: bool) -> Delivery {
        use loomfox_agents::session::{SessionEvent, append};
        use loomfox_core::mail::{Kind, Mailbox, NewMail, post};
        let (_tmp, host_dir, company, file) = dispatched("claude");
        let status = |status| append(&file, SessionEvent::Status { status, detail: None }).unwrap();
        status(SessionStatus::Working);
        let app = Host::connect(&host_dir).unwrap();
        let draw = "printf '\\033[2J\\033[HWorking\\n────────────\\n❯ \\n────────────\\n  ? for shortcuts\\033[3;3H'";
        let quiet = if echo { "" } else { "stty -echo; " };
        let script = format!("{quiet}{draw}; while read line; do {draw}; done");
        let spec = loomfox_term::SpawnSpec { program: "/bin/sh".into(), args: vec!["-c".into(), script], cwd: std::env::temp_dir(), ..Default::default() };
        let (terminal, _) = app.spawn(&spec, GridSize::default(), json!({ "session": file })).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !terminal.snapshot().text().contains("shortcuts") {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
        if after {
            status(SessionStatus::Ready);
            std::thread::sleep(Duration::from_millis(1_100));
        }
        for key in keys {
            terminal.write(key.as_bytes().to_vec());
            std::thread::sleep(Duration::from_millis(50));
        }
        if !after {
            // The turn ends in a later second than the typing.
            std::thread::sleep(Duration::from_millis(1_100));
            status(SessionStatus::Ready);
        }
        let mail = NewMail {
            from: "dispatch:2".into(),
            from_name: "Noa".into(),
            to: "dispatch:1".into(),
            kind: Kind::Done,
            subject: String::new(),
            body: "report-from-noa".into(),
            reply_to: None,
            task: None,
            interrupt: false,
        };
        post(&company, &Mailbox::Dispatch(1), mail).unwrap();
        std::thread::sleep(QUIET_FOR);
        let delivery = deliver(&host_dir, &file, false);
        if delivery == Delivery::Waiting(1, DRAFT.into()) {
            // What you are told of a message you just sent it.
            let company = loomfox_core::Company::open(&company).unwrap();
            let to = loomfox_core::decided::Reach { runs: vec![1], ..Default::default() };
            let reached = crate::decided::reach(|| Err("none".into()), Some(&host_dir), Path::new(""), &company, to, |_| Err("none".into()));
            assert_eq!(reached, crate::decided::Reached::AfterDraft);
        }
        terminal.kill();
        delivery
    }

    /// Text typed while the agent works is still a draft when its turn ends.
    #[cfg(unix)]
    #[test]
    fn a_draft_from_before_the_turn_ended_is_never_typed_over() {
        let held = || Delivery::Waiting(1, DRAFT.into());
        assert_eq!(mail_after_a_turn_with(&["h", "e", "y"], true, false), held());
        // A backslash and Enter, at once or as two keys: a new line in the same message.
        assert_eq!(mail_after_a_turn_with(&["hey\\\r"], true, false), held());
        assert_eq!(mail_after_a_turn_with(&["hey", "\\", "\r"], true, false), held());
    }

    /// Nothing is left at the prompt: the mail goes in.
    #[cfg(unix)]
    #[test]
    fn keys_that_leave_nothing_at_the_prompt_hold_no_mail() {
        // A message queued mid-turn is sent, not a draft.
        assert_eq!(mail_after_a_turn_with(&["hey", "\r"], true, false), Delivery::Typed(1));
        // A deleted draft, arrow keys, Esc.
        for (keys, echo) in [(&["h", "e", "\x7f", "\x7f"][..], true), (&["\x1b[A", "\x1b[D"], false), (&["\x1b"], false)] {
            for after in [false, true] {
                assert_eq!(mail_after_a_turn_with(keys, echo, after), Delivery::Typed(1), "{keys:?} {after}");
            }
        }
    }

    #[test]
    fn a_draft_holds_mail_whenever_it_was_typed() {
        // The turn ended at t = 1000 s, and the host says what is at the prompt.
        let ended = turn(SessionStatus::Ready, 1_000);
        let says = |draft, last, sent| Info { draft: Some(draft), last_input_ms: Some(last), sent_ms: Some(sent), ..info(Some(60_000)) };
        assert_eq!(may_type(&says(true, 990_000, 0), ended, false), Err(DRAFT), "typed while it worked");
        assert_eq!(may_type(&says(true, 1_005_000, 0), ended, false), Err(DRAFT));
        assert_eq!(may_type(&says(false, 990_000, 990_000), ended, false), Ok(()));
        assert_eq!(may_type(&says(false, 0, 0), ended, false), Ok(()));
        // Sent since: it works on that, whatever its status says yet.
        assert_eq!(may_type(&says(false, 1_005_000, 1_005_000), ended, false), Err(DRAFT));
        // Sent, then a draft typed and deleted.
        assert_eq!(may_type(&says(false, 1_005_000, 1_002_000), ended, false), Err(DRAFT));
        assert_eq!(may_type(&says(false, 1_005_000, 990_000), ended, false), Ok(()));
        // An older host doesn't say: only typing since the turn ended counts, as before.
        let old = |last| Info { last_input_ms: Some(last), ..info(Some(60_000)) };
        assert_eq!((may_type(&old(990_000), ended, false), may_type(&old(1_005_000), ended, false)), (Ok(()), Err(DRAFT)));
    }

    #[test]
    fn an_empty_prompt_is_told_from_a_draft() {
        struct Mute;
        impl loomfox_term::Backend for Mute {
            fn input(&self, _: Vec<u8>) {}
            fn resize(&self, _: GridSize) {}
            fn kill(&self) {}
        }
        let empty = |drawn: &str| {
            let (terminal, mut feed) = loomfox_term::Terminal::remote(Arc::new(Mute), 1, "claude", GridSize { cols: 60, rows: 14, cell_width: 8, cell_height: 16 });
            feed.replay(drawn.replace('\n', "\r\n").as_bytes());
            prompt_is_empty(&terminal.snapshot())
        };
        let rule = "─".repeat(60);
        // What is under an earlier message of yours, as Claude Code 2.1 draws it.
        let claude = |prompt: &str| empty(&format!("❯ Say hello\n\n⏺ Hello.\n\n{rule}{prompt}\n{rule}  ⏵⏵ auto mode on (shift+tab to cycle)"));
        assert!(claude("❯ "));
        assert!(claude("❯\u{a0}"));
        assert!(claude("❯ \x1b[7mT\x1b[27m\x1b[2mry \"fix the lint errors\"\x1b[22m"), "its hint");
        assert!(claude("❯ \x1b[2mTry \"fix the lint errors\"\x1b[22m"));
        assert!(!claude("❯ hey"));
        assert!(!claude("❯ h"));
        assert!(!claude("❯ \x1b[7mh\x1b[27mey"), "the cursor moved to its start");
        assert!(!claude("❯ he\x1b[7ml\x1b[27m\x1b[2mlo there\x1b[22m"), "with the rest of it suggested");
        assert!(!claude("❯ \n  hey"), "on its second line");
        assert!(!claude("! ls"), "a shell command");
        assert!(!claude("  Select a model"));
        // Codex draws no box: only its hint says nothing is typed.
        let codex = |prompt: &str| empty(&format!("› Say hello\n\n• Hello.\n\n{prompt}\n\n  gpt-6-luna high · ~/repo"));
        assert!(codex("› \x1b[2mAsk Codex to do anything\x1b[22m"));
        assert!(!codex("› hey"));
        assert!(!codex("› "));
        assert!(!codex(""));
        // Another agent's, or none.
        assert!(!empty("> "));
        assert!(!empty(""));
    }

    #[cfg(unix)]
    /// A dialog on screen: the mail waits and the session is Needs you; back at the prompt, it goes in.
    #[test]
    fn mail_waits_while_a_dialog_is_on_screen() {
        mail_after_a_dialog(&["3\r"], Delivery::Typed(1));
    }

    #[cfg(unix)]
    /// A message started right after answering a dialog is a draft like any other: mail is never
    /// typed onto it.
    #[test]
    fn a_draft_started_after_a_dialog_is_never_typed_over() {
        let held = || Delivery::Waiting(1, "someone has started a message".into());
        mail_after_a_dialog(&["3\r", "h", "e", "y"], held());
        // All at once: it can't be told apart, so the mail waits.
        mail_after_a_dialog(&["3\rhey"], held());
    }

    /// Mail comes while a dialog is on screen: a menu above the prompt, as Claude Code 2.1 draws
    /// one. You type `keys` (the first answers it), and the mail is then as `wanted`.
    #[cfg(unix)]
    fn mail_after_a_dialog(keys: &[&str], wanted: Delivery) {
        use loomfox_agents::session::{SessionEvent, append};
        use loomfox_core::mail::{Kind, Mailbox, NewMail, post, waiting};
        use loomfox_term::SpawnSpec;
        use std::time::Instant;

        let (_tmp, host_dir, company, file) = dispatched("claude");
        append(&file, SessionEvent::Status { status: SessionStatus::Ready, detail: None }).unwrap();
        let app = Host::connect(&host_dir).unwrap();
        // A stand-in agent: a command at its prompt opens a dialog; any line answers that and clears
        // the screen.
        let script = "read open; printf ' Teach auto mode about your environment?\\n \\342\\235\\257 1. Yes\\n   2. Not now\\n enter to confirm \\302\\267 esc to cancel\\n----\\n\\342\\235\\257 \\n----\\n'; \
                      read answer; printf '\\033[2J\\033[H> '; while read line; do echo \"seen: $line\"; done";
        let spec = SpawnSpec { program: "/bin/sh".into(), args: vec!["-c".into(), script.into()], cwd: std::env::temp_dir(), ..Default::default() };
        let (terminal, _) = app.spawn(&spec, GridSize::default(), json!({ "session": file })).unwrap();
        terminal.write(b"/pick\r".to_vec());
        // Seen by the host too: output settled, and its next look.
        std::thread::sleep(Duration::from_millis(1_600));
        post(
            &company,
            &Mailbox::Dispatch(1),
            NewMail {
                from: "dispatch:2".into(),
                from_name: "Noa".into(),
                to: "dispatch:1".into(),
                kind: Kind::Done,
                subject: String::new(),
                body: "report-from-noa".into(),
                reply_to: None,
                task: None,
                interrupt: false,
            },
        )
        .unwrap();
        std::thread::sleep(QUIET_FOR);
        assert_eq!(deliver(&host_dir, &file, false), Delivery::Waiting(1, "The agent is asking something".into()));
        let records = session::read(&file).unwrap();
        assert_eq!((session::latest_status(&records), latest_detail(&records).as_deref()), (Some(SessionStatus::NeedsYou), Some("The agent is asking something")));
        // Still showing it: still waiting, and Needs you isn't written twice.
        assert_eq!(deliver(&host_dir, &file, false), Delivery::Waiting(1, "The agent is asking something".into()));
        assert_eq!(session::read(&file).unwrap().len(), records.len());
        // Someone answers it; once the keys are quiet the mail goes in.
        for key in keys {
            terminal.write(key.as_bytes().to_vec());
        }
        std::thread::sleep(QUIET_FOR + Duration::from_millis(1_400));
        assert_eq!(deliver(&host_dir, &file, false), wanted, "{keys:?}");
        if wanted != Delivery::Typed(1) {
            std::thread::sleep(Duration::from_millis(300));
            assert!(!terminal.snapshot().text().contains("report-from-noa"));
            terminal.kill();
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while !terminal.snapshot().text().contains("report-from-noa") {
            assert!(Instant::now() < deadline, "the mail never reached the program");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(waiting(&company, &Mailbox::Dispatch(1)).is_empty());
        terminal.kill();
    }

    /// Ready again once a dialog is gone isn't a turn's end; the agent's own Ready is.
    #[test]
    fn a_choice_taken_back_ends_no_turn() {
        use loomfox_agents::session::{Record, SessionEvent};
        let at = |second: u64, status, detail: Option<&str>| Record {
            ts: format!("2026-01-01T00:00:{second:02}Z"),
            event: SessionEvent::Status { status, detail: detail.map(str::to_string) },
        };
        let second = |records: &[Record]| Turn::of(records).ended_at.map(|ended| ended % 60);
        let asking = |second| at(second, SessionStatus::NeedsYou, Some(CODEX_ASKING));
        let mut records = vec![at(1, SessionStatus::Ready, None), asking(5), at(9, SessionStatus::Ready, None)];
        assert_eq!((second(&records), before_choice(&records)), (Some(1), SessionStatus::Ready));
        // Another dialog, and back again.
        records.extend([asking(12), at(14, SessionStatus::Ready, None)]);
        assert_eq!(second(&records), Some(1));
        // Mid-turn: back to Working, then the turn ends.
        records.extend([at(20, SessionStatus::Working, None), asking(22)]);
        assert_eq!(before_choice(&records), SessionStatus::Working);
        records.push(at(25, SessionStatus::Ready, None));
        assert_eq!(second(&records), Some(25), "the turn ended before the dialog was seen to go");
        // A turn's end the agent reports itself, with its detail.
        records.extend([asking(30), at(33, SessionStatus::Ready, Some("Stop"))]);
        assert_eq!(second(&records), Some(33));
    }

    #[cfg(unix)]
    /// End to end, on a host in this process: a dispatch's mail is typed in only when its agent is
    /// between turns and nobody is typing.
    #[test]
    fn mail_reaches_an_idle_agent_and_waits_for_a_busy_one_or_a_person() {
        use loomfox_agents::session::{SessionEvent, append};
        use loomfox_core::mail::{Kind, Mailbox, NewMail, post, waiting};
        use loomfox_term::SpawnSpec;
        use std::time::Instant;

        let (_tmp, host_dir, company, file) = dispatched("codex");
        let mail = || NewMail {
            from: "dispatch:2".into(),
            from_name: "Fern".into(),
            to: "dispatch:1".into(),
            kind: Kind::Message,
            subject: String::new(),
            body: "ping-from-fern".into(),
            reply_to: None,
            task: None,
            interrupt: false,
        };
        let status = |status| append(&file, SessionEvent::Status { status, detail: None }).unwrap();

        let app = Host::connect(&host_dir).unwrap();
        let spec = SpawnSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "while read line; do echo \"seen: $line\"; done".into()],
            cwd: std::env::temp_dir(),
            ..Default::default()
        };
        let (terminal, _) = app.spawn(&spec, GridSize::default(), json!({ "session": file })).unwrap();

        // No mail: nothing to do.
        assert_eq!(deliver(&host_dir, &file, false), Delivery::Nothing);
        post(&company, &Mailbox::Dispatch(1), mail()).unwrap();
        // The agent is mid-turn: the mail waits for its Stop hook or a later try.
        status(SessionStatus::Working);
        std::thread::sleep(QUIET_FOR);
        assert_eq!(deliver(&host_dir, &file, false), Delivery::Waiting(1, "the agent is busy".into()));
        // Someone sends a prompt; until its turn ends the mail waits.
        terminal.write(b"hi\r".to_vec());
        assert_eq!(deliver(&host_dir, &file, false), Delivery::Waiting(1, "the agent is busy".into()));
        // The turn ends (in a later second than the typing), but the keys were just used.
        std::thread::sleep(Duration::from_millis(1_100));
        status(SessionStatus::Ready);
        assert_eq!(waiting(&company, &Mailbox::Dispatch(1)).len(), 1);
        // A draft typed after the turn ended, with no Enter: never typed over, however quiet.
        std::thread::sleep(Duration::from_millis(1_100));
        terminal.write(b"dra".to_vec());
        std::thread::sleep(QUIET_FOR + Duration::from_millis(200));
        assert_eq!(deliver(&host_dir, &file, false), Delivery::Waiting(1, "someone has started a message".into()));
        assert_eq!(
            deliver_after(&host_dir, &file, false, RETRY_QUIET),
            Delivery::Waiting(1, "someone is typing".into()),
            "the retry's own wait comes first"
        );
        // The draft is sent and its turn ends: typed in, and delivered once.
        terminal.write(b"ft\r".to_vec());
        std::thread::sleep(Duration::from_millis(1_100));
        status(SessionStatus::Ready);
        std::thread::sleep(QUIET_FOR);
        assert_eq!(deliver(&host_dir, &file, false), Delivery::Typed(1));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !terminal.snapshot().text().contains("ping-from-fern") {
            assert!(Instant::now() < deadline, "the mail never reached the program");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(waiting(&company, &Mailbox::Dispatch(1)).is_empty());
        assert_eq!(deliver(&host_dir, &file, false), Delivery::Nothing);
        terminal.kill();
    }
}
