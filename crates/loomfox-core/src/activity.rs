//! What happened in a company, newest last: `companies/{co}/activity.jsonl`, one JSON object a
//! line, only ever appended to. Home's Recent activity and the task page read it.
//!
//! ```text
//! {"ts":"2026-12-07T04:12:00Z","by":"GOD","verb":"started","task":"ALX-4","title":"Draft the shop page","fox":"sam"}
//! ```
//!
//! `by` is who did it: the worker whose agent ran the command (`LOOMFOX_FOX`), else `GOD` (you,
//! in the app or a shell of your own). Writing it is best effort: a failed append never fails
//! the change it describes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::time;

/// What happened. Stored as its lowercase name.
pub mod verb {
    pub const CREATED: &str = "created";
    pub const STARTED: &str = "started";
    pub const REVIEW: &str = "review";
    pub const DONE: &str = "done";
    pub const DISCARDED: &str = "discarded";
    pub const TODO: &str = "todo";
    pub const ASSIGNED: &str = "assigned";
    /// A task's title or description was changed (`detail`: `title`, `description` or `title and
    /// description`; what it was before is in the task's edits).
    pub const EDITED: &str = "edited";
    pub const HIRE_PROPOSED: &str = "hire_proposed";
    pub const HIRED: &str = "hired";
    pub const REMOVED: &str = "removed";
    pub const BUDGET_ALERT: &str = "budget_alert";
    /// A worker reached its hard monthly budget and Loomfox paused it (`fox`: the worker,
    /// `detail`: the limit, "$60").
    pub const BUDGET_PAUSED: &str = "budget_paused";
    /// A workflow's scheduled run came and went while Loomfox was closed (`task`: the
    /// workflow's id, `title`: its name, `detail`: the slot).
    pub const WORKFLOW_MISSED: &str = "workflow_missed";
    /// A task's agent asks (`detail`: the question).
    pub const ASKED: &str = "asked";
    /// A task's agent ended its turn without `loomfox done`.
    pub const STOPPED: &str = "stopped";
    /// A task's agent program went away mid-work.
    pub const INTERRUPTED: &str = "interrupted";
    /// A task's agent failed (`detail`: why).
    pub const FAILED: &str = "failed";
    /// A worker's manager changed (`fox`: the worker, `detail`: "{old}>{new}", worker ids or
    /// `GOD`).
    pub const REPORTS_TO: &str = "reports_to";
    /// You marked a bot's answer on a task (`task`, `fox`: the bot, `detail`: "good <ts>
    /// <session>", "bad …" or "cleared …", `ts` the answer's in the task's chat, `session` the
    /// id of the session that gave it, when it came from one). For an answer in a direct
    /// message: no `task`, `fox` the bot, `ts` the answer's in the conversation.
    pub const RATED: &str = "rated";
    /// You reset a task's worktree to a commit its bot made (`task`, `fox`: the bot, `detail`:
    /// [`crate::checkpoint::Saved::detail`]).
    pub const RESTORED: &str = "restored";
    /// You sent your message on a task again with Retry (`task`, `detail`: the time of the
    /// message it sent, as the task's chat has it). In a direct message: no `task`, `fox` the
    /// bot, `detail` the time of the message it sent there.
    pub const RETRIED: &str = "retried";
    /// You took a restore back (`task`, `detail`: the same as its `restored` line's).
    pub const UNRESTORED: &str = "unrestored";
    /// You deleted a task: it is in the Trash (`task`, `title`).
    pub const DELETED: &str = "deleted";
    /// You brought a deleted task back with Undo (`task`, `title`).
    pub const UNDELETED: &str = "undeleted";
    /// The command line, run as you outside every session, asks you in the app to confirm
    /// something only you may do (`ask`: what, [`super::TerminalAct`]). Nothing is done until you
    /// say yes there ([`super::confirm_terminal`]); it is never shown in the feed.
    pub const TERMINAL_ASK: &str = "terminal_ask";
}

/// The `detail` of a status line you made from your phone. Bots can write this file too, so a
/// line saying it is yours counts only when [`resolve`] finds it kept as yours.
pub const PHONE: &str = "phone";

/// The `detail` of a status line the `loomfox` command line wrote as you. Bots run the same
/// command as the same user, so it reads as no one's until you say in the app that it was you
/// ([`confirm_terminal`]).
pub const TERMINAL: &str = "terminal";

/// How long a move from the command line waits for you to say whether it was you. After that it
/// stays no one's, quietly.
pub const ASK_FOR_SECS: u64 = 24 * 60 * 60;

/// Set once by the `loomfox` command line for the command it runs: its status moves as you are
/// [`TERMINAL`] moves. Never set in the app, the session host or the phone's bridge.
static FROM_TERMINAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Says this process is the `loomfox` command line running a command typed in a shell.
pub fn set_from_terminal() {
    FROM_TERMINAL.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn from_terminal() -> bool {
    FROM_TERMINAL.load(std::sync::atomic::Ordering::Relaxed)
}

/// Set once by the `loomfox` command line when it runs outside every session, as far as it can
/// tell (no session host among its parents, the whole chain read, no variable saying it is in a
/// session): what it posts and sends as you is yours "from Terminal" ([`TERMINAL`] as a post's
/// or message's `origin`), once the session host has checked the same from the kernel.
static YOU_AT_TERMINAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Says this process is the `loomfox` command line run outside every session.
pub fn set_you_at_terminal() {
    YOU_AT_TERMINAL.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this process is the `loomfox` command line run outside every session
/// ([`set_you_at_terminal`]).
pub fn you_at_terminal() -> bool {
    YOU_AT_TERMINAL.load(std::sync::atomic::Ordering::Relaxed)
}

/// The `origin` a post or message this process writes as you gets: [`TERMINAL`] from the command
/// line outside every session ([`set_you_at_terminal`]), else none.
pub(crate) fn your_origin() -> Option<String> {
    (YOU_AT_TERMINAL.load(std::sync::atomic::Ordering::Relaxed) && !crate::channel::vouching()).then(|| TERMINAL.to_string())
}

/// The verbs of a task's status moves.
const STATUS: [&str; 5] = [verb::STARTED, verb::REVIEW, verb::DONE, verb::TODO, verb::DISCARDED];

/// Whether a line with `verb` by you counts only as you kept it, or said in the app it was you:
/// a status move, or something the command line asks you to confirm.
fn yours_only_kept(verb: &str) -> bool {
    STATUS.contains(&verb) || verb == verb::TERMINAL_ASK
}

/// Something only you may do, asked from the command line (as you, outside every session) and
/// done by the app once you confirm it there, exactly as shown ([`TerminalAct::shown`]): the
/// command line runs as the same user as every bot, so it can't do these itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum TerminalAct {
    /// Approve, request changes on, or decline approval `n`, with your note. A folder request's
    /// Allow reaches as far as `reach` says (the bots waiting on it, by default).
    Decide {
        n: u32,
        status: crate::approval::Status,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reach: Option<Reach>,
    },
    /// Try again on your answer to approval `n` that was cut short.
    Retry { n: u32 },
    /// Put approval `n` aside until `until` (RFC 3339).
    Snooze { n: u32, until: String },
    /// Let `project`'s repository run its own git hooks and filters.
    TrustRepo { project: String },
    /// Approving a task in `project` lands it on main (`on`), or only marks it done.
    LandOnMain { project: String, on: bool },
    /// Bot `fox` reports to `to` (a bot's id, or you).
    ReportsTo { fox: String, to: String },
    /// Bot `fox`'s monthly budget, in cents.
    Budget { fox: String, cents: u64 },
    /// Bot `fox`'s soul, the whole text (empty removes it).
    Soul { fox: String, text: String },
    /// Let bot `fox`'s agent work in the company's channel folders and its own DM folder.
    GrantFolders { fox: String },
}

/// How far a folder request's Allow reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reach {
    /// The bots waiting on it, in its folder.
    Waiting,
    /// The bots waiting on it, in all channel folders.
    AllFolders,
    /// Every bot, now and later.
    Everyone,
}

/// The longest text (a soul, a note) the command line may ask you to confirm: shown whole, so
/// kept readable.
pub const MAX_ASKED_TEXT: usize = 20_000;

/// What an ask from the command line comes to, read now from the records it names: the card
/// shows exactly this, and a yes counts only while it still reads the same ([`confirm_ask`]).
/// Every text prints as itself (checked); the app still escapes it by the shared rule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AskShown {
    /// The act's tag, as in the file ("decide", "budget", …).
    pub act: &'static str,
    /// What it is on: an approval's title, a project's or a bot's name.
    pub target: String,
    /// An approval's number, a project's or bot's id.
    pub id: String,
    /// An approval's kind and who asked (as [`crate::approval::requester_words`] reads them: a
    /// request with no record names no one).
    pub kind: Option<crate::approval::Kind>,
    pub asker: Option<String>,
    /// The approval's text, the soul or the note, in full.
    pub body: String,
    /// The decision ("approved", …) or the value it changes from → to.
    pub before: Option<String>,
    pub after: Option<String>,
    /// The folder it reaches: a repository's resolved path.
    pub place: Option<String>,
    /// What is known of an answer cut short, said before trying it again.
    pub warning: Option<String>,
    /// The files an approval names, as its file lists them.
    pub files: Vec<String>,
    /// A digest of the approval's whole file: any change to it, shown or not, makes a yes given
    /// before it count for nothing.
    pub digest: String,
}

/// Whether `text` prints as itself, line breaks and tabs aside.
fn readable(text: &str) -> bool {
    text.len() <= MAX_ASKED_TEXT && text.split(['\n', '\t']).all(|part| !crate::visible::needs_escape(part))
}

impl TerminalAct {
    /// The act's tag, as in the file.
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Decide { .. } => "decide",
            Self::Retry { .. } => "retry",
            Self::Snooze { .. } => "snooze",
            Self::TrustRepo { .. } => "trust_repo",
            Self::LandOnMain { .. } => "land_on_main",
            Self::ReportsTo { .. } => "reports_to",
            Self::Budget { .. } => "budget",
            Self::Soul { .. } => "soul",
            Self::GrantFolders { .. } => "grant_folders",
        }
    }

    /// What it comes to now in `company` ([`AskShown`]), or None when it can't be asked about
    /// or done: what it names isn't there, isn't in a state it applies to, or holds text that
    /// doesn't print as itself. A command a bot asks to run, and a git or macOS block, are
    /// answered on their own page, never from here.
    pub fn shown(&self, company: &Path, now: u64) -> Option<AskShown> {
        self.shown_with(company, now).map(|(shown, _)| shown)
    }

    /// [`Self::shown`], with the approval it read (one read: its text, its digest and the item
    /// parsed from it agree), for a decision to be made on that very item.
    fn shown_with(&self, company: &Path, now: u64) -> Option<(AskShown, Option<crate::approval::Approval>)> {
        let plain = |text: &str| !crate::visible::needs_escape(text);
        let view = crate::Company::open(company)?;
        let foxes = view.foxes();
        let bot = |id: &str| foxes.iter().find(|fox| fox.id == id && plain(&fox.id) && plain(&fox.name));
        let project = |id: &str| view.projects().into_iter().find(|project| project.id == id && plain(&project.id) && plain(&project.name));
        let base = AskShown { act: self.tag(), ..AskShown::default() };
        let approval = |n: u32| {
            // Its text, then the item, then its text again: the digest shown is of the very text
            // the item was read from.
            let text = |item: &crate::approval::Approval| crate::read_regular(&item.file);
            let item = crate::approval::get(company, &n.to_string()).ok()?;
            let before = text(&item)?;
            let again = crate::approval::get(company, &n.to_string()).ok()?;
            (again.file == item.file && text(&again).as_deref() == Some(before.as_str()) && again == item).then_some(())?;
            let command = crate::approval::command::is_command(&item) || crate::approval::command::record(company, item.n).is_some();
            let texts = [&item.summary, &item.on_approval, &item.risks, &item.body];
            let named = item.files.iter().all(|file| plain(file));
            (!asked_on_its_page(&item) && !command && named && plain(&item.title) && texts.iter().all(|text| readable(text))).then_some((item, before))
        };
        let of_item = |(item, text): &(crate::approval::Approval, String)| {
            // What it says, as its page has it: the summary, what approving does, the risks, then
            // the rest of its text.
            let body = [&item.summary, &item.on_approval, &item.risks, &item.body].iter().map(|part| part.trim()).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
            AskShown {
                target: item.title.clone(),
                id: item.n.to_string(),
                kind: Some(item.kind),
                asker: Some(item.requested_by.clone()),
                body,
                files: item.files.clone(),
                digest: crate::kept::digest(text),
                ..base.clone()
            }
        };
        match self {
            Self::Decide { n, status, note, reach } => {
                use crate::approval::Status;
                // How far an Allow reaches is a folder request's, and those are decided on their
                // own page only.
                if !matches!(status, Status::Approved | Status::ChangesRequested | Status::Declined) || !note.as_deref().is_none_or(readable) || reach.is_some() {
                    return None;
                }
                let found = approval(*n).filter(|(item, _)| item.waiting(now))?;
                Some((AskShown { before: note.clone(), after: Some(status.as_str().to_string()), ..of_item(&found) }, Some(found.0)))
            },
            Self::Retry { n } => {
                let found = approval(*n).filter(|(item, _)| item.can_retry())?;
                Some((AskShown { warning: crate::approval::outcome::warning(&found.0), after: Some(found.0.status.as_str().to_string()), ..of_item(&found) }, Some(found.0)))
            },
            Self::Snooze { n, until } => {
                time::parse_rfc3339(until).filter(|at| *at > now)?;
                let found = approval(*n).filter(|(item, _)| item.waiting(now))?;
                Some((AskShown { after: Some(until.clone()), ..of_item(&found) }, Some(found.0)))
            },
            // The repository as git trusts it: the folder its common git folder is in, and which
            // folder on disk that is ([`crate::git::repo_identity`]), so one put in its place after
            // the card was shown is another.
            Self::TrustRepo { project: id } => {
                let project = project(id)?;
                let repo = project.repo()?;
                let identity = crate::git::repo_identity(&repo)?;
                let place = crate::git::trusted_top(&repo)?.to_string_lossy().into_owned();
                plain(&place).then_some(())?;
                Some((AskShown { target: project.name.clone(), id: project.id.clone(), place: Some(place), digest: identity, ..base }, None))
            },
            Self::LandOnMain { project: id, on } => {
                let project = project(id)?;
                Some((AskShown { target: project.name.clone(), id: project.id.clone(), before: Some(project.land_on_main.to_string()), after: Some(on.to_string()), ..base }, None))
            },
            Self::ReportsTo { fox, to } => {
                let current = bot(fox)?;
                let manager = if to == crate::fox::GOD { crate::fox::GOD.to_string() } else { bot(to).map(|manager| manager.id.clone())? };
                (manager != current.id).then_some(())?;
                Some((AskShown { target: current.name.clone(), id: current.id.clone(), before: Some(current.reports_to.clone()), after: Some(manager), ..base }, None))
            },
            Self::Budget { fox, cents } => {
                let current = bot(fox)?;
                let before = current.budget.map(|budget| budget.limit.to_string()).unwrap_or_default();
                Some((AskShown { target: current.name.clone(), id: current.id.clone(), before: Some(before), after: Some(cents.to_string()), ..base }, None))
            },
            Self::Soul { fox, text } => {
                let current = bot(fox)?;
                readable(text).then_some(())?;
                Some((AskShown { target: current.name.clone(), id: current.id.clone(), body: text.clone(), ..base }, None))
            },
            Self::GrantFolders { fox } => {
                let current = bot(fox)?;
                Some((AskShown { target: current.name.clone(), id: current.id.clone(), before: Some(current.trust_folders.to_string()), ..base }, None))
            },
        }
    }

    /// Does the act, for what the app doesn't do itself: everything but deciding and trying an
    /// approval again, which go through the app's own decision ([`Self::is_decision`]).
    /// `shown` is the card you said yes to: a repository is trusted only while it is still the
    /// one the card named ([`crate::git::repo_identity`]), checked right before.
    pub fn apply(&self, company: &Path, shown: &AskShown) -> Result<(), String> {
        match self {
            Self::Decide { .. } | Self::Retry { .. } => Err("Decisions are made by the app's own decision.".into()),
            Self::Snooze { n, until } => crate::approval::get(company, &n.to_string()).and_then(|item| crate::approval::snooze(&item, until)).map(|_| ()),
            Self::TrustRepo { project } => {
                let view = crate::Company::open(company).ok_or("The company's folder is gone.")?;
                let repo = view.projects().into_iter().find(|found| found.id == *project).and_then(|found| found.repo()).ok_or("That project has no git repository.")?;
                if crate::git::repo_identity(&repo).as_deref() != Some(shown.digest.as_str()) || shown.digest.is_empty() {
                    return Err("That repository changed since it was shown.".into());
                }
                crate::git::trust(&repo).map(|_| ())
            },
            Self::LandOnMain { project, on } => crate::project::set_land_on_main(company, project, *on).map(|_| ()),
            Self::ReportsTo { fox, to } => crate::fox::set_reports_to(company, fox, to),
            Self::Budget { fox, cents } => crate::fox::set_monthly_budget(company, fox, *cents as f64 / 100.0),
            Self::Soul { fox, text } => crate::worker::set_soul(company, fox, text),
            Self::GrantFolders { fox } => {
                let claude_json = crate::folder_trust::user_claude_json().ok_or("No home folder to keep Claude Code's trust in.")?;
                crate::folder_trust::grant(company, fox, &claude_json)
            },
        }
    }

    /// Whether the app does it with its own decision on an approval.
    pub fn is_decision(&self) -> bool {
        matches!(self, Self::Decide { .. } | Self::Retry { .. })
    }
}

/// You said yes, with a click in the app, to `event` (an ask from the command line as
/// [`pending_terminal`] gave it) as the card showed it (`shown`): it is kept as yours, and its
/// act comes back for the app to do. Only while that very line still waits, unchanged, and what
/// it comes to still reads exactly as shown; otherwise nothing is written and nothing is done.
///
/// What comes back holds the approval as it was read for this very check: the decision is made
/// on that one, never on a copy read again after.
pub fn confirm_ask(company: &Path, event: &Event, shown: &AskShown, now: u64) -> Result<Confirmed, String> {
    let act = event.ask.clone().ok_or("That isn't an ask.")?;
    let Some((now_shown, approval)) = act.shown_with(company, now) else { return Err("What that ask comes to changed since it was shown.".into()) };
    if now_shown != *shown {
        return Err("What that ask comes to changed since it was shown.".into());
    }
    confirm_terminal(company, event, now)?;
    Ok(Confirmed { act, shown: now_shown, approval })
}

/// An ask you said yes to ([`confirm_ask`]): its act, the card as checked, and the approval it
/// names as read for that check.
#[derive(Debug, Clone, PartialEq)]
pub struct Confirmed {
    pub act: TerminalAct,
    pub shown: AskShown,
    pub approval: Option<crate::approval::Approval>,
}

/// Approvals a card from the command line doesn't decide: what they grant (a folder, a browser
/// step, a connector, a hire, mail held for sending, a simulator) is read on their own page,
/// where every part of it shows.
pub fn asked_on_its_page(item: &crate::approval::Approval) -> bool {
    use crate::approval::Kind;
    matches!(item.kind, Kind::Access | Kind::Hire | Kind::Browser | Kind::Connector | Kind::Simulator)
        || item.access.is_some()
        || item.browser.is_some()
        || item.connector.is_some()
        || item.hire.is_some()
        || item.mail.is_some()
        || item.simulator.is_some()
}

/// Asks you in the app to confirm `act` (the command line, as you, outside every session): one
/// [`verb::TERMINAL_ASK`] line with a fresh move id, which waits for your yes like a move from
/// the command line ([`pending_terminal`]). Nothing is done until then. Refused when it doesn't
/// apply now ([`TerminalAct::applies`]).
pub fn ask_from_terminal(company: &Path, act: TerminalAct) -> Result<Event, String> {
    if act.shown(company, time::now_secs()).is_none() {
        return Err("That can't be asked for now: what it names isn't there, or isn't in a state it applies to, or has characters that don't print as themselves.".into());
    }
    let id = move_id().ok_or("No random move id.")?;
    let event = Event { ts: time::now(), by: crate::fox::GOD.into(), verb: verb::TERMINAL_ASK.into(), detail: Some(TERMINAL.into()), mv: Some(id), ask: Some(act), ..Event::default() };
    let mut line = serde_json::to_string(&event).map_err(|error| error.to_string())?;
    line.push('\n');
    crate::fs::append_line(&file(company), line.as_bytes()).map_err(|error| error.to_string())?;
    Ok(event)
}

/// Where your own status moves are kept, as Loomfox wrote them in-process when you made them
/// (the status picker, Start, the phone): the app's own state folder (`LOOMFOX_STATE_DIR`),
/// never a folder a bot works in. Each is its whole line, with its own random `mv` id.
/// By the company folder as it is on disk ([`crate::fs::folder_key`]): a company removed and
/// made again at the same path starts with no moves kept, so its old ones can't be replayed.
fn yours_file(company: &Path) -> Option<PathBuf> {
    let key = crate::fs::folder_key(company)?;
    Some(crate::git::state_file("your-moves")?.join(format!("{key}.jsonl")))
}

/// A fresh move id: random, so a bot can't guess the next one.
fn move_id() -> Option<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Gives `event`, a status move of yours written in this process, a move id and keeps it where
/// bots can't write, before it goes into `activity.jsonl`. Best effort, as the line itself is:
/// a move that can't be kept is written without an id, and reads as no one's.
pub(crate) fn keep_yours(company: &Path, event: &mut Event) {
    if event.by != crate::fox::GOD || !STATUS.contains(&event.verb.as_str()) {
        return;
    }
    let (Some(file), Some(id)) = (yours_file(company), move_id()) else { return };
    event.mv = Some(id);
    let kept = serde_json::to_string(event).ok().and_then(|mut line| {
        line.push('\n');
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        crate::fs::append_line(&file, line.as_bytes()).ok()
    });
    if kept.is_none() {
        event.mv = None;
    }
}

/// Marks `event`, a status move as you from the command line, as a [`TERMINAL`] move from
/// status `from`, with a fresh move id. The id is not kept: only a click in the app keeps it
/// ([`confirm_terminal`]), so until then the line is no one's.
pub(crate) fn stamp_terminal(event: &mut Event, from: &str) {
    if event.by != crate::fox::GOD || !STATUS.contains(&event.verb.as_str()) {
        return;
    }
    let Some(id) = move_id() else { return };
    event.mv = Some(id);
    event.detail = Some(TERMINAL.to_string());
    event.from = Some(from.to_string());
}

/// Where you said a move from the command line wasn't you: beside the kept moves, in the app's
/// own state folder. Each line is the move's whole line.
fn not_yours_file(company: &Path) -> Option<PathBuf> {
    let file = yours_file(company)?;
    Some(file.with_extension("not-yours.jsonl"))
}

fn ids_in(file: Option<PathBuf>) -> std::collections::HashSet<String> {
    let text = file.and_then(|file| crate::read_regular(&file)).unwrap_or_default();
    text.lines().filter_map(|line| serde_json::from_str::<Event>(line).ok()).filter_map(|event| event.mv).collect()
}

/// Whether `event` is a well-formed move from the command line: every field prints as itself
/// (the shared [`crate::visible::needs_escape`] rule: no control, line break or invisible
/// character), a move id as [`move_id`] makes them, a status it left and one it reached that
/// tasks have, and a task in `tasks` (the company's, by short id) whose own record has the
/// line's title and bot. Anything else is never asked about: it stays no one's.
fn well_formed(event: &Event, tasks: &std::collections::HashMap<String, crate::task::Task>) -> bool {
    let fields = [Some(&event.ts), Some(&event.by), Some(&event.verb), event.task.as_ref(), event.title.as_ref(), event.fox.as_ref(), event.detail.as_ref(), event.mv.as_ref(), event.from.as_ref()];
    let plain = fields.iter().flatten().all(|text| !crate::visible::needs_escape(text));
    let id_ok = event.mv.as_deref().is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')));
    let from_ok = event.from.as_deref().is_some_and(|from| crate::task::TaskStatus::parse(from).is_ok());
    let task_ok = event.task.as_ref().and_then(|id| tasks.get(id)).is_some_and(|task| {
        event.title.as_deref() == Some(task.title.as_str())
            && event.fox == task.fox
            && !crate::visible::needs_escape(&task.title)
            && task.fox.as_deref().is_none_or(|fox| !crate::visible::needs_escape(fox))
    });
    plain && id_ok && from_ok && task_ok && STATUS.contains(&event.verb.as_str())
}

/// [`well_formed`], for something the command line asks you to confirm: its plain fields, a move
/// id as [`move_id`] makes them, nothing of a move's, and an act that applies now.
fn well_formed_ask(event: &Event, company: &Path, now: u64) -> bool {
    let fields = [Some(&event.ts), Some(&event.by), Some(&event.verb), event.detail.as_ref(), event.mv.as_ref()];
    let plain = fields.iter().flatten().all(|text| !crate::visible::needs_escape(text));
    let id_ok = event.mv.as_deref().is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')));
    let bare = event.task.is_none() && event.title.is_none() && event.fox.is_none() && event.from.is_none();
    plain && id_ok && bare && event.verb == verb::TERMINAL_ASK && event.ask.as_ref().is_some_and(|act| act.shown(company, now).is_some())
}

/// The company's tasks, by short id.
fn tasks_by_id(company: &Path) -> std::collections::HashMap<String, crate::task::Task> {
    let Some(view) = crate::Company::open(company) else { return Default::default() };
    view.projects()
        .iter()
        .flat_map(|project| crate::task::list(project, &[], &|id: &str| id.to_string()))
        .filter_map(|task| Some((task.id.clone()?, task)))
        .collect()
}

/// The status moves the command line made as you in the last [`ASK_FOR_SECS`] that you haven't
/// said yes or no to, oldest first, each as its line reads. Only a line whose move id is on no
/// other line and isn't kept yet counts: anything else is left alone.
pub fn pending_terminal(company: &Path, now: u64) -> Vec<Event> {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    let mut events: Vec<Event> = text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
    resolve(company, &mut events);
    let kept = ids_in(yours_file(company));
    let declined = ids_in(not_yours_file(company));
    let tasks = tasks_by_id(company);
    let mut lines: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for id in events.iter().filter_map(|event| event.mv.as_deref()) {
        *lines.entry(id).or_default() += 1;
    }
    events
        .iter()
        .filter(|event| event.by == crate::fox::GOD && yours_only_kept(&event.verb) && event.detail.as_deref() == Some(TERMINAL))
        .filter(|event| !event.yours && !event.disowned)
        .filter(|event| {
            event.mv.as_deref().is_some_and(|id| lines.get(id) == Some(&1) && !kept.contains(id) && !declined.contains(id))
        })
        .filter(|event| time::parse_rfc3339(&event.ts).is_some_and(|at| at <= now + 60 && now.saturating_sub(at) < ASK_FOR_SECS))
        .filter(|event| if event.verb == verb::TERMINAL_ASK { well_formed_ask(event, company, now) } else { well_formed(event, &tasks) })
        .cloned()
        .collect()
}

/// You said, with a click in the app, that `shown` (a move as [`pending_terminal`] gave it) was
/// you: it is kept as yours, as a move you made in the app is, and [`resolve`] reads it so. Only
/// while that very line still waits, unchanged; otherwise nothing is written.
pub fn confirm_terminal(company: &Path, shown: &Event, now: u64) -> Result<(), String> {
    answer_terminal(company, shown, now, yours_file(company))
}

/// You said `shown` wasn't you: it stays no one's, stops asking, and the task's history says so.
pub fn decline_terminal(company: &Path, shown: &Event, now: u64) -> Result<(), String> {
    answer_terminal(company, shown, now, not_yours_file(company))
}

fn answer_terminal(company: &Path, shown: &Event, now: u64, into: Option<PathBuf>) -> Result<(), String> {
    let Some(file) = into else { return Err("No state folder to keep it in.".into()) };
    if !pending_terminal(company, now).iter().any(|waiting| waiting == shown) {
        return Err("That move changed or was answered already.".into());
    }
    let mut line = serde_json::to_string(&Event { yours: false, disowned: false, ..shown.clone() }).map_err(|error| error.to_string())?;
    line.push('\n');
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    crate::fs::append_line(&file, line.as_bytes()).map_err(|error| error.to_string())
}

/// Works out once, over `events` in file order (the whole of `activity.jsonl`), which status
/// lines are yours: a line by GOD counts only when it carries a move id kept as yours with
/// every field the same, and only the first such line of each id. Every view shows events as
/// this left them ([`Event::shown`]) and never decides it again.
pub fn resolve(company: &Path, events: &mut [Event]) {
    let text = yours_file(company).and_then(|file| crate::read_regular(&file)).unwrap_or_default();
    let mut kept: std::collections::HashMap<String, Event> = std::collections::HashMap::new();
    for event in text.lines().filter_map(|line| serde_json::from_str::<Event>(line).ok()) {
        if let Some(id) = event.mv.clone() {
            kept.entry(id).or_insert(event);
        }
    }
    let records = crate::kept::all(crate::kept::Kind::Activity, company);
    for event in events.iter_mut() {
        event.yours = false;
        event.disowned = false;
        if event.by != crate::fox::GOD || !yours_only_kept(&event.verb) {
            // Any other line is by who it names only when Loomfox kept it as written; else it is
            // no one's, as a status move that says it is yours and isn't.
            let (id, digest) = kept_id(event);
            if event.by != crate::orchestrate::UNREGISTERED_HANDLE && records.get(&id) != Some(&digest) {
                event.by = String::new();
            }
            continue;
        }
        if let Some(id) = &event.mv
            && kept.get(id).is_some_and(|mine| mine == event)
        {
            kept.remove(id.as_str());
            event.yours = true;
        }
    }
    // Moves from the command line you said weren't you: still no one's, but marked.
    let declined = ids_in(not_yours_file(company));
    if !declined.is_empty() {
        for event in events.iter_mut().filter(|event| !event.yours && event.detail.as_deref() == Some(TERMINAL)) {
            event.disowned = event.mv.as_ref().is_some_and(|id| declined.contains(id));
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub ts: String,
    pub by: String,
    pub verb: String,
    /// The task's short id (`ALX-4`), or its number where it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The worker it is about: the task's, the one hired, removed or near its budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fox: Option<String>,
    /// A few more words: a percentage, a month.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// A status move of yours: its id, as kept where bots can't write ([`keep_yours`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mv: Option<String>,
    /// A status move from the command line ([`TERMINAL`]): the status it moved from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Something the command line asks you to confirm ([`verb::TERMINAL_ASK`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<TerminalAct>,
    /// Set by [`resolve`] only, never read from the file: the line is a status move of yours.
    #[serde(skip)]
    pub yours: bool,
    /// Set by [`resolve`] only: a move from the command line you said wasn't you.
    #[serde(skip)]
    pub disowned: bool,
}

impl Event {
    pub fn new(verb: &str) -> Self {
        Self { ts: time::now(), by: actor(), verb: verb.to_string(), ..Self::default() }
    }

    pub fn task(mut self, id: Option<String>, title: &str) -> Self {
        self.task = id;
        self.title = Some(title.to_string());
        self
    }

    pub fn fox(mut self, fox: Option<&str>) -> Self {
        self.fox = fox.map(str::to_string).filter(|fox| !fox.is_empty());
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// This event as a view shows it: a status move that says it is yours but that [`resolve`]
    /// didn't find yours is no one's (`by` empty, no phone), since a bot may have written it.
    pub fn shown(&self) -> Event {
        let mut shown = self.clone();
        if self.by == crate::fox::GOD && yours_only_kept(&self.verb) && !self.yours {
            shown.by = String::new();
            if matches!(shown.detail.as_deref(), Some(PHONE | TERMINAL)) {
                shown.detail = None;
            }
            shown.from = None;
        }
        shown
    }
}

/// Who is acting: as the process that writes says ([`tell_actor`]: the CLI asks the session
/// host); in the app and the host, which bots don't run, the worker in `LOOMFOX_FOX`, else you.
pub fn actor() -> String {
    if let Some(told) = ACTOR.get() {
        return told();
    }
    std::env::var("LOOMFOX_FOX").ok().map(|fox| fox.trim().to_string()).filter(|fox| !fox.is_empty()).unwrap_or_else(
        || crate::fox::GOD.to_string(),
    )
}

/// How this process tells who is acting ([`actor`]), set once at start.
pub fn tell_actor(actor: fn() -> String) {
    let _ = ACTOR.set(actor);
}

static ACTOR: std::sync::OnceLock<fn() -> String> = std::sync::OnceLock::new();

pub fn file(company: &Path) -> PathBuf {
    company.join("activity.jsonl")
}

/// Appends `event`. One `write` of one line in append mode, so lines from several writers don't
/// interleave.
pub fn append(company: &Path, event: &Event) {
    let Ok(mut line) = serde_json::to_string(event) else { return };
    line.push('\n');
    let path = file(company);
    // Its record before it can be read, so it is never seen unverified.
    let (id, digest) = kept_id(event);
    crate::kept::keep(crate::kept::Kind::Activity, company, &id, &digest, &serde_json::json!({ "company": company, "event": event }));
    let _ = crate::fs::append_line(&path, line.as_bytes());
}

/// An activity line's record ([`crate::kept`]): it has no id of its own, so its digest names it.
pub fn kept_id(event: &Event) -> (String, String) {
    let digest = crate::kept::digest(event);
    (digest[..40].to_string(), digest)
}

/// The lines of `text` (activity.jsonl) Loomfox kept a record of, as written.
fn kept_lines(company: &Path, text: &str) -> Vec<Event> {
    let kept = crate::kept::all(crate::kept::Kind::Activity, company);
    text.lines()
        .filter_map(|line| serde_json::from_str::<Event>(line).ok())
        .filter(|event| {
            let (id, digest) = kept_id(event);
            kept.get(&id) == Some(&digest)
        })
        .collect()
}

/// The latest `limit` events, newest first. Lines that don't parse are skipped.
pub fn recent(company: &Path, limit: usize) -> Vec<Event> {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    // Which lines are yours is worked out over the whole file, in its order, before any is left out.
    let mut events: Vec<Event> = text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
    resolve(company, &mut events);
    // An ask from the command line is a question to you, not something that happened.
    events.into_iter().rev().filter(|event| event.verb != verb::TERMINAL_ASK).take(limit).collect()
}

/// Whether an event with `verb` about `fox` was written at or after `since` (RFC 3339).
pub fn has_since(company: &Path, verb: &str, fox: &str, since: &str) -> bool {
    said_since(company, since, |event| event.verb == verb && event.fox.as_deref() == Some(fox))
}

/// Whether a line matching `wanted`, at or after `since`, counts as said already, for what is
/// written only once ([`has_since`], [`has_task_since`]): a kept one, or one older than
/// Loomfox's records ([`crate::kept::began`]), so the first look after an update says nothing
/// again. A line a bot wrote since counts for nothing: it can't keep an alert from you. Newest
/// first, up to `since`; only a matching line is checked against the records.
fn said_since(company: &Path, since: &str, wanted: impl Fn(&Event) -> bool) -> bool {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    let mut matching = text
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Event>(line).ok())
        .take_while(|event| event.ts.as_str() >= since)
        .filter(|event| wanted(event))
        .peekable();
    if matching.peek().is_none() {
        return false;
    }
    let kept = crate::kept::all(crate::kept::Kind::Activity, company);
    let began = crate::kept::began();
    matching.any(|event| {
        let (id, digest) = kept_id(&event);
        kept.get(&id) == Some(&digest) || began.as_deref().is_none_or(|began| event.ts.as_str() < began)
    })
}

/// The newest event with `verb` about `fox`.
pub fn latest(company: &Path, verb: &str, fox: &str) -> Option<Event> {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    kept_lines(company, &text)
        .into_iter()
        .rev()
        .find(|event| event.verb == verb && event.fox.as_deref() == Some(fox))
}

/// How many events with `verb` about `fox` were written at or after `since` (RFC 3339).
pub fn count_since(company: &Path, verb: &str, fox: &str, since: &str) -> usize {
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    kept_lines(company, &text)
        .into_iter()
        .rev()
        .take_while(|event| event.ts.as_str() >= since)
        .filter(|event| event.verb == verb && event.fox.as_deref() == Some(fox))
        .count()
}

/// Whether an event with `verb` about task `task` was written at or after `since` (RFC 3339).
pub fn has_task_since(company: &Path, verb: &str, task: &str, since: &str) -> bool {
    said_since(company, since, |event| event.verb == verb && event.task.as_deref() == Some(task))
}

/// When each task (by id) last moved status (to do, started, review, done, discarded), in Unix
/// seconds: a session that was over before then no longer speaks for it.
pub fn status_moves(company: &Path) -> std::collections::HashMap<String, u64> {
    const MOVES: [&str; 5] = [verb::TODO, verb::STARTED, verb::REVIEW, verb::DONE, verb::DISCARDED];
    let mut moves = std::collections::HashMap::new();
    let text = crate::read_regular(&file(company)).unwrap_or_default();
    for event in text.lines().filter_map(|line| serde_json::from_str::<Event>(line).ok()) {
        let (Some(task), Some(at)) = (event.task, time::parse_rfc3339(&event.ts)) else { continue };
        if MOVES.contains(&event.verb.as_str()) {
            let slot = moves.entry(task).or_insert(at);
            *slot = (*slot).max(at);
        }
    }
    moves
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn status_moves_keep_each_tasks_latest_move_only() {
        let dir = tempfile::tempdir().unwrap();
        let at = |ts: &str, verb: &str, task: &str| Event { ts: ts.into(), ..Event::new(verb).task(Some(task.into()), "T") };
        append(dir.path(), &at("2026-12-09T15:00:00Z", verb::STARTED, "KTS-7"));
        append(dir.path(), &at("2026-12-09T18:40:00Z", verb::REVIEW, "KTS-7"));
        append(dir.path(), &at("2026-12-10T09:00:00Z", verb::ASKED, "KTS-7"));
        append(dir.path(), &at("2026-12-09T10:00:00Z", verb::TODO, "KTS-8"));
        let moves = status_moves(dir.path());
        assert_eq!(moves.get("KTS-7"), time::parse_rfc3339("2026-12-09T18:40:00Z").as_ref());
        assert_eq!(moves.get("KTS-8"), time::parse_rfc3339("2026-12-09T10:00:00Z").as_ref());
        assert_eq!(moves.len(), 2);
    }

    /// A line counts as by who it names only when Loomfox kept it as written: a bot's line in
    /// another's name, or a budget alert put in the file by hand, is unverified, and the checks
    /// that look for an alert already sent never see it.
    #[test]
    fn a_line_is_by_who_it_names_only_when_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Event::new(verb::CREATED).task(Some("ALX-1".into()), "Plan").fox(Some("reed"));
        kept.by = "reed".into();
        append(dir.path(), &kept);
        let mut planted = Event::new(verb::BUDGET_ALERT).fox(Some("reed")).detail("80%");
        planted.by = "kit".into();
        let line = format!("{}\n", serde_json::to_string(&planted).unwrap());
        std::fs::OpenOptions::new().append(true).open(file(dir.path())).unwrap().write_all(line.as_bytes()).unwrap();
        let events = recent(dir.path(), 10);
        assert_eq!((events[0].verb.as_str(), events[0].by.as_str()), (verb::BUDGET_ALERT, ""), "no one's");
        assert_eq!((events[1].verb.as_str(), events[1].by.as_str()), (verb::CREATED, "reed"));
        assert!(!has_since(dir.path(), verb::BUDGET_ALERT, "reed", "2000-01-01T00:00:00Z"), "a planted alert sends none");
        assert!(latest(dir.path(), verb::BUDGET_ALERT, "reed").is_none());
        assert_eq!(count_since(dir.path(), verb::BUDGET_ALERT, "reed", "2000-01-01T00:00:00Z"), 0);
        assert!(has_since(dir.path(), verb::CREATED, "reed", "2000-01-01T00:00:00Z"));
        // A line from before Loomfox kept records was said already: not said again, though it
        // is no one's.
        let mut old = Event::new(verb::BUDGET_ALERT).fox(Some("sam")).detail("80%");
        (old.by, old.ts) = ("sam".into(), "2001-01-01T00:00:00Z".into());
        let line = format!("{}\n", serde_json::to_string(&old).unwrap());
        std::fs::OpenOptions::new().append(true).open(file(dir.path())).unwrap().write_all(line.as_bytes()).unwrap();
        assert!(has_since(dir.path(), verb::BUDGET_ALERT, "sam", "2000-01-01T00:00:00Z"));
        assert!(recent(dir.path(), 10).iter().any(|event| event.fox.as_deref() == Some("sam") && event.by.is_empty()));
    }

    #[test]
    fn events_append_and_read_back_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        append(dir.path(), &Event::new(verb::CREATED).task(Some("ALX-1".into()), "Plan").fox(Some("reed")));
        append(dir.path(), &Event::new(verb::STARTED).task(Some("ALX-1".into()), "Plan").fox(Some("reed")));
        std::fs::OpenOptions::new().append(true).open(file(dir.path())).unwrap().write_all(b"not json\n").unwrap();
        let events = recent(dir.path(), 10);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].verb, "started");
        assert_eq!(events[1].task.as_deref(), Some("ALX-1"));
        assert_eq!(events[0].by, "GOD");
        assert!(has_since(dir.path(), verb::STARTED, "reed", "2000-01-01T00:00:00Z"));
        assert!(!has_since(dir.path(), verb::STARTED, "sam", "2000-01-01T00:00:00Z"));
        assert!(!has_since(dir.path(), verb::STARTED, "reed", "9999-01-01T00:00:00Z"));
        assert!(has_task_since(dir.path(), verb::STARTED, "ALX-1", "2000-01-01T00:00:00Z"));
        assert!(!has_task_since(dir.path(), verb::STARTED, "ALX-2", "2000-01-01T00:00:00Z"));
        assert!(!has_task_since(dir.path(), verb::REVIEW, "ALX-1", "2000-01-01T00:00:00Z"));
    }

    #[test]
    fn a_workers_latest_event_and_count_since() {
        let dir = tempfile::tempdir().unwrap();
        let at = |ts: &str, verb: &str, fox: &str| Event { ts: ts.into(), ..Event::new(verb).fox(Some(fox)) };
        append(dir.path(), &at("2026-11-28T09:00:00Z", verb::HIRED, "wren"));
        append(dir.path(), &at("2026-11-30T09:00:00Z", verb::DONE, "wren"));
        append(dir.path(), &at("2026-12-02T09:00:00Z", verb::DONE, "wren"));
        append(dir.path(), &at("2026-12-03T09:00:00Z", verb::DONE, "fern"));
        append(dir.path(), &at("2026-12-04T09:00:00Z", verb::DONE, "wren"));
        assert_eq!(latest(dir.path(), verb::HIRED, "wren").map(|e| e.ts).as_deref(), Some("2026-11-28T09:00:00Z"));
        assert_eq!(latest(dir.path(), verb::DONE, "wren").map(|e| e.ts).as_deref(), Some("2026-12-04T09:00:00Z"));
        assert_eq!(latest(dir.path(), verb::HIRED, "fern"), None);
        assert_eq!(count_since(dir.path(), verb::DONE, "wren", "2026-12-01T00:00:00Z"), 2);
    }
}
