//! What the Code mode shell shows, read from the Loomfox folder through loomfox-core and git.
//! Loading runs git, so the app calls [`load`] and [`statuses`] off the UI thread (except once
//! at startup).

use std::collections::HashMap;
use std::path::PathBuf;

use loomfox_core::approval::{self, Approval};
use loomfox_core::git::{self, GitStatus};
use loomfox_core::task::{self, TaskStatus};
use loomfox_core::run_end::LiveSet;
use loomfox_core::task_state::{self, Liveness, SessionFacts, TaskState};
use loomfox_core::usage::{self, BudgetSettings};
use loomfox_core::{Globe, Level, Loomfox, Scope, SkillEntry, WorktreeKind};

/// `LOOMFOX_ROOT` if set, else `~/loomfox`.
pub fn root() -> Option<PathBuf> {
    std::env::var_os("LOOMFOX_ROOT").map(PathBuf::from).or_else(Loomfox::default_root)
}

#[derive(Clone, Default, PartialEq)]
pub struct CompanyView {
    pub name: String,
    pub initials: String,
    /// `[icon]` in `company.toml`; None: its initials.
    pub icon: Option<loomfox_core::project::ProjectIcon>,
    pub path: PathBuf,
    /// The globe folder (`globes/{account}/`) the company is in, where `agents.toml` lives.
    pub globe: PathBuf,
    pub foxes: Vec<String>,
    /// The folders you let single bots work in, as (bot, folder) with the folder as grants key it
    /// ([`loomfox_core::folder_trust::folder_grants`]).
    pub folder_grants: Vec<(String, String)>,
    /// The company's foxes with what the fox header shows, in `foxes` order.
    pub profiles: Vec<FoxView>,
    /// Skills a new fox can start with: the company's and the globe's, the company's winning
    /// on a shared name.
    pub skills: Vec<SkillEntry>,
    /// Companies › Skills: the company's and the globe's skills with their sources.
    pub library: Vec<loomfox_core::skill_library::LibrarySkill>,
    pub projects: Vec<ProjectView>,
    /// Every code project's rows, project by project: "You" (`repo/`) first, then each fox
    /// that has a folder in the project. Code mode reads only these: each is a git checkout.
    pub rows: Vec<WorktreeRow>,
    /// Folder projects' tasks (no repo, no worktree), project by project. Companies mode lists
    /// them with the rows ([`CompanyView::task_rows`]); Code mode never sees them.
    pub folder_rows: Vec<WorktreeRow>,
    /// Cancelled (discarded) tasks of every project, code and folder alike: kept out of the
    /// rows above (no surface lists them), shown only by the Tasks page when asked.
    pub cancelled_rows: Vec<WorktreeRow>,
    /// `channels/*/channel.toml`, by name: the open ones (the sidebar's, where posts go).
    pub channels: Vec<loomfox_core::channel::Channel>,
    /// Archived channels, most recently archived first: off the sidebar, read-only, listed on
    /// the Archived page.
    pub archived_channels: Vec<loomfox_core::channel::Channel>,
    /// What Companies mode's Home and Needs you show.
    pub home: HomeView,
    /// Each live run's worker and task title, by its session file: whose face its agent row
    /// shows and what it reads as.
    pub runs: HashMap<PathBuf, RunFace>,
    /// `workflows/*/workflow.toml`, by name.
    pub workflows: Vec<loomfox_core::workflow::Workflow>,
    /// Who reviews each task before you, by (project id, task key), where one is named.
    pub reviewers: HashMap<(String, String), String>,
    /// Each task's short id (if it has one) and title, by (project id, task key): what the
    /// activity log names it by ([`note_states`]).
    pub task_ids: HashMap<(String, String), (Option<String>, String)>,
    /// Each workflow's runs, newest first, by its id.
    pub workflow_runs: std::collections::HashMap<String, Vec<loomfox_core::workflow_run::Run>>,
    /// What each workflow step's dispatch spent this month, by dispatch number.
    pub dispatch_usd: HashMap<u32, f64>,
    /// What arrived for you, by unread key (see [`loomfox_core::unread`]).
    pub arrivals: std::collections::BTreeMap<String, Vec<u64>>,
    /// The globe joined the Market waitlist (Storefront's paywall).
    pub waitlist: Option<loomfox_core::waitlist::Joined>,
    /// `lead` in `company.toml`: the bot you chose to lead (Make lead), if one is set.
    pub lead: Option<String>,
    /// The company's designs, newest first.
    pub designs: Vec<DesignView>,
}

/// A design as Companies › Designs shows it: read with what Loomfox's own records say of it,
/// when the company is read, so drawing never reads a file or checks a pick.
#[derive(Clone, Debug, PartialEq)]
pub struct DesignView {
    pub design: loomfox_core::design::Design,
    /// Its comments and chosen frames; an error when they are there but can't be read.
    pub records: Result<loomfox_core::design::records::Records, String>,
    /// The frame chosen for each page ("Use this frame"), by page id.
    pub picked: HashMap<String, String>,
    /// The bots on a comment or reply of yours on each page, by page id, in the order sent:
    /// still being sent it, or their run still on it, with no frame of theirs since. Each
    /// shows a frame being drawn until a frame of theirs comes or their run ends.
    pub on_comments: HashMap<String, Vec<String>>,
    /// What is new to you on each page (frames, comments, replies), by page id: ids, none for a page with nothing new.
    pub unseen: HashMap<String, Vec<String>>,
    /// What you asked bots to draw here, oldest first, each with what came of it so far.
    pub asks: Vec<(loomfox_core::design::records::Ask, loomfox_core::design::asking::State)>,
}

impl DesignView {
    pub fn read(company: &std::path::Path, design: loomfox_core::design::Design) -> Self {
        let records = loomfox_core::design::records::try_read(company, &design);
        let (mut picked, mut unseen) = (HashMap::new(), HashMap::new());
        if let Ok(records) = &records {
            for page in &design.pages {
                if let Some(pick) = records.chosen(&design, &page.id) {
                    picked.insert(page.id.clone(), pick.version.clone());
                }
                let new = records.unseen(&design, &page.id);
                if !new.is_empty() {
                    unseen.insert(page.id.clone(), new);
                }
            }
        }
        let (asks, on_comments) = match (&records, loomfox_core::Company::open(company)) {
            (Ok(records), Some(open)) => {
                let now = loomfox_core::time::now_secs();
                let asks = records.asks.iter().map(|ask| (ask.clone(), loomfox_core::design::asking::state(&open, &design, ask, now))).collect();
                (asks, on_comments(&open, &design, records, now))
            },
            _ => (Vec::new(), HashMap::new()),
        };
        DesignView { design, records, picked, on_comments, unseen, asks }
    }

    /// The asks still drawing (or waiting to) on `page`.
    pub fn live_on(&self, page: &str) -> impl Iterator<Item = &(loomfox_core::design::records::Ask, loomfox_core::design::asking::State)> {
        self.asks.iter().filter(move |(ask, state)| state.live() && ask.pages.iter().any(|asked| asked.page == page))
    }

    /// Its open comments, oldest first.
    pub fn comments(&self) -> Vec<&loomfox_core::design::records::Comment> {
        self.records.as_ref().map(|records| records.open_comments().collect()).unwrap_or_default()
    }
}

/// [`DesignView::on_comments`]: for each comment and reply of yours, the bots it went to that
/// are still on it (being sent it, or their run on it) and have drawn no frame on its page since.
fn on_comments(company: &loomfox_core::Company, design: &loomfox_core::design::Design, records: &loomfox_core::design::records::Records, now: u64) -> HashMap<String, Vec<String>> {
    use loomfox_core::design::{Author, records::{self, Delivery}};
    let yours = |author: &Author| matches!(author, Author::Person(id) if id == loomfox_core::fox::GOD);
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let mut note = |page: &str, created: &str, to: &[Delivery], replies: &[loomfox_core::design::records::Reply]| {
        let Some(at) = loomfox_core::time::parse_rfc3339(created) else { return };
        let Some(found) = design.page(page) else { return };
        for delivery in to {
            if !loomfox_core::design::asking::delivery_live(company, delivery.sent.as_ref(), at, now) {
                continue;
            }
            // A frame of its since (being drawn or done) shows for itself, and so does a frame
            // from before drawn again since (its `version.toml` written: a hand edit doesn't).
            // Strictly after: a run takes seconds, so one in the same second came before.
            let drew = found.versions.iter().any(|version| {
                let made = loomfox_core::time::parse_rfc3339(&version.created).unwrap_or(0);
                let touched = std::fs::metadata(version.path.join("version.toml")).and_then(|meta| meta.modified()).ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |at| at.as_secs());
                (version.author == Author::Bot(delivery.bot.clone()) && made > at) || (made <= at && touched > at)
            });
            // With no run to go by, an answer in the thread since says it is done.
            let by_run = matches!(delivery.sent, Some(records::Sent::Run { .. }));
            let answered = !by_run && replies.iter().any(|reply| reply.author == Author::Bot(delivery.bot.clone()) && loomfox_core::time::parse_rfc3339(&reply.created).is_some_and(|made| made >= at));
            let bots = out.entry(page.to_string()).or_default();
            if !drew && !answered && !bots.contains(&delivery.bot) {
                bots.push(delivery.bot.clone());
            }
        }
    };
    for comment in records.open_comments() {
        if yours(&comment.author) {
            note(&comment.page, &comment.created, &comment.to, &comment.replies);
        }
        for reply in comment.replies.iter().filter(|reply| yours(&reply.author)) {
            note(&comment.page, &reply.created, &reply.to, &comment.replies);
        }
    }
    out.retain(|_, bots| !bots.is_empty());
    out
}

/// The company's designs ([`DesignView`]), newest first.
fn designs(company: &std::path::Path) -> Vec<DesignView> {
    loomfox_core::design::list(company).into_iter().map(|design| DesignView::read(company, design)).collect()
}

/// Whose run a session is and what it is on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunFace {
    /// The worker; None for a session you own.
    pub worker: Option<String>,
    /// Its task's title, if it names one.
    pub title: Option<String>,
}

/// A company at a glance: this month's spend, what waits on you, what runs now.
#[derive(Clone, PartialEq, Default)]
pub struct HomeView {
    /// `yyyy-mm`.
    pub month: String,
    /// The company's dollars this month, and each worker's.
    pub spend: f64,
    pub spend_by_fox: HashMap<String, f64>,
    /// Each project's dollars this month, by its folder name, and each task's over every month,
    /// by (project, task key).
    pub spend_by_project: HashMap<String, usage::ProjectSpend>,
    pub spend_by_task: HashMap<(String, String), Option<f64>>,
    /// `company.toml` `[budget]`.
    pub budget: Option<BudgetSettings>,
    /// This month's spend split by day, bot, project, model and run (the Spend page), and the
    /// months that have a usage file, newest first.
    pub spend_report: usage::MonthReport,
    pub spend_months: Vec<String>,
    /// Every approval, newest first ([`Approval::waiting`] for those waiting on you).
    pub approvals: Vec<Approval>,
    /// Live agent sessions: working, or asking you something.
    pub runs: Vec<RunView>,
    /// Every open session (an agent's or a shell's, of a task or of none) you didn't close,
    /// with its own state: what a task's linked sessions and a tab's state are read from.
    pub sessions: Vec<SessionView>,
    /// Open tasks' sessions that ended by themselves (exited, failed, cut off), each with how it
    /// ended: no longer part of their task, read only for the activity log's one line each.
    pub ended: Vec<RunView>,
    /// Runs a channel's post woke that have ended, oldest first: their summary goes in that
    /// channel.
    pub channel_runs: Vec<ChannelRun>,
    /// Every dispatch run a channel woke or a bot handed out, with its session: what its trace
    /// in chat is read from.
    pub dispatches: Vec<DispatchView>,
    /// The task each dispatch run works on, by its number: every run's, yours too. A message a
    /// run sends you is that task's ([`loomfox_core::unread::task_of`]).
    pub run_tasks: HashMap<u32, String>,
    /// Tasks in progress (Doing) and waiting for review, over all projects.
    pub doing: usize,
    pub review: usize,
    /// The company's goals, by number.
    pub goals: Vec<loomfox_core::goal::Goal>,
    /// The latest events from `activity.jsonl`, newest first.
    pub activity: Vec<loomfox_core::activity::Event>,
    /// More of them, for the top bar's notifications (newest first).
    pub feed: Vec<loomfox_core::activity::Event>,
    /// The id the next task gets (`ALX-9`).
    pub next_id: String,
    /// Mail to you not yet read, oldest first, and the latest read, newest first.
    pub mail: Vec<loomfox_core::mail::Mail>,
    pub read_mail: Vec<loomfox_core::mail::Mail>,
    /// Runs whose memory changes clash with another's, waiting for you to settle.
    pub conflicts: Vec<loomfox_core::dispatch::Run>,
    /// Status moves the `loomfox` command line made as you, waiting for you to say whether they
    /// were you, oldest first ([`loomfox_core::activity::pending_terminal`]).
    pub terminal_moves: Vec<loomfox_core::activity::Event>,
    /// What each ask among them comes to, read when it was loaded, by move id
    /// ([`loomfox_core::activity::TerminalAct::shown`]).
    pub terminal_asks: HashMap<String, loomfox_core::activity::AskShown>,
    /// When each bot last took a browser step, in seconds.
    pub browsing: HashMap<String, u64>,
    /// Each bot's agent sessions started today (local time).
    pub runs_today: HashMap<String, DayRuns>,
}

/// How many of the latest activity events the top bar's notifications read.
const FEED_EVENTS: usize = 120;

/// How many read messages and chat lines the Inbox's Messages shows.
const MESSAGES_SHOWN: usize = 60;

/// A run woken by a channel's post, once it ended: what its summary card says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChannelRun {
    pub n: u32,
    pub fox: Option<String>,
    /// The channel's name (no `#`).
    pub channel: String,
    /// When it ended (Unix seconds).
    pub ended: u64,
    /// Its session: how it ended (as the bot page's Runs tab, which opens it by its file, says
    /// it) and what its hooks last said it was doing.
    pub session: usage::Session,
    /// Over every month; None when nothing was recorded (or a model is unpriced, for `usd`).
    pub tokens: Option<u64>,
    pub usd: Option<f64>,
}

impl ChannelRun {
    pub fn failed(&self) -> bool {
        self.session.outcome().starts_with("failed")
    }
}

/// A dispatch run as its chat shows it: who works, who handed it out, and its session (its
/// trace is read from the session's transcripts, see [`loomfox_core::run_trace`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DispatchView {
    pub n: u32,
    pub worker: Option<String>,
    /// The bot that handed it out (`loomfox dispatch` from its run), else None.
    pub by: Option<String>,
    /// The task it works on, by its key in `project`.
    pub task: Option<String>,
    /// The project's id.
    pub project: String,
    /// The channel that woke it (no `#`).
    pub channel: Option<String>,
    pub started: u64,
    pub ended: Option<u64>,
    /// Its program may still run: no end, no exit, and the session host hasn't said it's gone.
    /// Not the same as working: an agent at its prompt after its turn still runs.
    pub live: bool,
    pub session: Option<usage::Session>,
    /// Its session's own state ([`task_state::of_session`]), None before it has one: what
    /// [`turn`](Self::turn) reads.
    pub state: Option<TaskState>,
    /// Background jobs its agent left running once its turn ended (kept for [`rederive`]).
    pub open_jobs: Vec<String>,
}

/// What a bot's run shows in chat of its current turn, from its session's own signals (its
/// hooks, its transcript and its program), never from its program merely running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// Mid-turn since `since` (Unix seconds: the prompt that began it): "Working for 9s" with
    /// Stop.
    Working { since: u64 },
    /// Its agent asks you something: the question, never "Working".
    Asking,
    /// Its turn ended (Stop), its program at its prompt or gone: "Worked for 9s", no spinner
    /// and no Stop.
    Worked { secs: u64 },
    /// No turn to tell of: no session yet, or none started.
    Nothing,
}

impl DispatchView {
    /// See [`Turn`]. Working and asking are the task page's rule
    /// (`task_page::live_shown`): Working or Monitoring works, a question asks, and the rest
    /// (a finished turn, a stopped, failed or quiet one) doesn't work.
    pub fn turn(&self) -> Turn {
        let (Some(session), Some(state)) = (self.session.as_ref(), self.state.as_ref()) else { return Turn::Nothing };
        let since = session.turn_started;
        match state {
            TaskState::Working { .. } | TaskState::Monitoring { .. } if self.live => {
                Turn::Working { since: since.unwrap_or(session.started.max(self.started)) }
            },
            TaskState::NeedsYou { .. } if self.live => Turn::Asking,
            _ => since.map_or(Turn::Nothing, |since| Turn::Worked { secs: session.last.saturating_sub(since) }),
        }
    }
}

/// A live agent session, from its session file.
#[derive(Clone, Debug, PartialEq)]
pub struct RunView {
    /// Its session file: what the session host knows it by.
    pub file: PathBuf,
    /// The folder it runs in: a task's or the project's checkout.
    pub worktree: Option<PathBuf>,
    pub fox: Option<String>,
    /// The project's folder name.
    pub project: String,
    pub task: Option<String>,
    /// The task's key in its project, as the session file names it.
    pub task_key: Option<String>,
    pub agent: String,
    pub started: u64,
    /// When its hooks last reported (Unix seconds).
    pub last: u64,
    /// Where it stands (its task's state, for a task's session): [`TaskState::face`] says what
    /// to show, whether it needs you and whether it runs.
    pub state: TaskState,
    /// Its program may still run (no exit line, and the session host hasn't said it's gone): a
    /// reply typed into its terminal can reach it.
    pub reachable: bool,
    /// [`Face::needs_you`](loomfox_core::task_state::Face) of its state.
    pub needs_you: bool,
    /// What its hooks last said it was doing or asking.
    pub detail: Option<String>,
    pub usd: f64,
    /// What [`state`](Self::state) was derived from, kept so [`rederive`] needs no file: the
    /// task's status (None for a session of no open task), its session and its open jobs.
    pub status: Option<TaskStatus>,
    pub session: usage::Session,
    pub open_jobs: Vec<String>,
}

/// An open session as itself: its own state ([`task_state::for_session`]), never its task's
/// status. A task is formed from any number of these, by any bots and you.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionView {
    pub session: usage::Session,
    pub state: TaskState,
    /// Its dispatch ended with `loomfox done`.
    pub reported: bool,
    pub open_jobs: Vec<String>,
}

impl SessionView {
    /// Whether it belongs to task `key` of project `project` (a project's id).
    #[cfg(test)]
    pub fn of_task(&self, project: &str, key: &str) -> bool {
        self.session.project == project && self.session.task.as_deref() == Some(key)
    }
}

impl HomeView {
    /// The dispatch run whose session is `file`.
    pub fn dispatch_of(&self, file: &std::path::Path) -> Option<&DispatchView> {
        self.dispatches.iter().find(|run| run.session.as_ref().is_some_and(|session| session.file == file))
    }
}

impl DispatchView {
    /// Whether it answers your direct messages to its bot ([`loomfox_core::workflow_chat::is_dm_run`]):
    /// of the runs listed, the only ones with no task, channel or project.
    pub fn direct(&self) -> bool {
        self.task.is_none() && self.channel.is_none() && self.project.is_empty()
    }
}

impl RunView {
    /// An agent's program is on it: counted in "N running".
    pub fn running(&self, now: u64) -> bool {
        self.state.face(now).running
    }

    /// When its current turn began (the prompt that began it), else when its session did:
    /// what "Working for 2m" counts from.
    pub fn turn_started(&self) -> u64 {
        self.session.turn_started.unwrap_or(self.started)
    }

    /// What it last said, never a hook's bare name ([`loomfox_core::task_state::said`]).
    pub fn said(&self) -> Option<&str> {
        loomfox_core::task_state::said(self.detail.as_deref())
    }
}

/// The session files whose programs the session host runs, as of its latest list; None before
/// the host answered, while it doesn't (it went away, or there is none), and in screenshot runs.
static HOST_SESSIONS: std::sync::RwLock<Option<LiveSet>> = std::sync::RwLock::new(None);
/// Since when (Unix seconds) the host hasn't answered; 0: since this app started.
static UNKNOWN_SINCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The session files of the programs this app runs itself (no host, or the host couldn't start
/// one): live while their tab's program runs.
static APP_SESSIONS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
/// When this app started: session evidence from before it is told as such until confirmed.
static APP_STARTED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
/// How long a host that doesn't answer leaves sessions Unknown before they are
/// [`Liveness::Unreachable`]: neither running nor asking.
pub const UNKNOWN_GRACE: u64 = 15;

/// Records the session host's list: the session files of the programs it runs. Whether it
/// changed what the host runs (or the host answered again after not answering).
pub fn set_host_sessions(sessions: &[loomfox_host::Info]) -> bool {
    if stub_sessions() {
        return false;
    }
    let files = LiveSet::new(loomfox_host::settle::live_files(sessions));
    let Ok(mut known) = HOST_SESSIONS.write() else { return false };
    let changed = known.as_ref() != Some(&files);
    *known = Some(files);
    changed
}

/// The host started a program for `file` since its last list (a session started again in
/// place): it runs, though that list doesn't say so yet.
pub fn host_session_started(file: &std::path::Path) {
    if let Ok(mut known) = HOST_SESSIONS.write()
        && let Some(files) = known.as_mut()
    {
        files.insert(file);
    }
}

/// The host didn't answer (it went away, or none can be reached): what it runs is unknown, not
/// what it last said. Whether that changed anything.
pub fn host_unknown() -> bool {
    let Ok(mut known) = HOST_SESSIONS.write() else { return false };
    if known.take().is_none() {
        return false;
    }
    UNKNOWN_SINCE.store(loomfox_core::time::now_secs(), std::sync::atomic::Ordering::SeqCst);
    true
}

/// A tab's own program (not the host's) started for `file`.
pub fn app_session_started(file: &std::path::Path) {
    if let Ok(mut files) = APP_SESSIONS.lock() {
        files.push(file.to_path_buf());
    }
}

/// A tab's own program for `file` is over (it exited, or its tab went).
pub fn app_session_ended(file: &std::path::Path) {
    if let Ok(mut files) = APP_SESSIONS.lock()
        && let Some(ix) = files.iter().position(|known| known == file)
    {
        files.swap_remove(ix);
    }
}

/// What runs, when it can be said: the host's live sessions and this app's own programs. None
/// while the host hasn't answered (only exit lines count then), and in screenshot runs.
pub fn live_now() -> Option<LiveSet> {
    let host = HOST_SESSIONS.read().ok()?.clone()?;
    let mine = APP_SESSIONS.lock().map(|files| files.clone()).unwrap_or_default();
    // The host's list speaks for its own runs, the app's set for the programs in its own
    // terminals; another host's or app's runs end only once that one is gone.
    let live = LiveSet::new(host.files().chain(mine)).of_app(std::process::id());
    Some(match loomfox_host::dir() {
        Some(dir) => live.of_host(&dir),
        None => live,
    })
}

/// Settles the runs under `root` that are over though their records say otherwise
/// ([`loomfox_core::run_end::reconcile_root`]): with the host's word, those whose program it
/// doesn't run; always, those whose session file says they exited. Then every other session
/// whose program is gone ([`end_dead_sessions`]). Reads every run's record, so off the UI
/// thread. Never in screenshot runs (their sessions are fixtures). How many it ended.
pub fn reconcile(root: &std::path::Path) -> usize {
    if stub_sessions() {
        return 0;
    }
    reconcile_in(root, live_now().as_ref(), liveness)
}

/// [`reconcile`] with what runs (`live`) and each session file's liveness (`judge`) given.
fn reconcile_in(root: &std::path::Path, live: Option<&LiveSet>, judge: impl Fn(&std::path::Path) -> Liveness) -> usize {
    let runs = loomfox_core::run_end::reconcile_root(root, live).len();
    // Only on the host's word: with no answer, nobody can say a program is gone.
    runs + if live.is_some() { end_dead_sessions(root, judge) } else { 0 }
}

/// Ends each session under `root` whose program is gone though its file has no exit line (a
/// tab's own shell or agent with no run record, cut off with the host or a crash): "folder gone"
/// when its folder went, else "host lost". Nothing in it can be acted on, so it ends by itself
/// and leaves its task (whose status stays). Not one younger than the launch grace.
fn end_dead_sessions(root: &std::path::Path, judge: impl Fn(&std::path::Path) -> Liveness) -> usize {
    use loomfox_core::run_end::{self, How};
    let Ok(loomfox) = loomfox_core::Loomfox::open(root) else { return 0 };
    let now = loomfox_core::time::now_secs();
    let mut ended = 0;
    for company in loomfox.globes().iter().flat_map(|globe| globe.companies()) {
        for session in usage::sessions(&company.path) {
            if session.exited || session.started + run_end::SPAWN_GRACE > now || judge(&session.file) != Liveness::Gone {
                continue;
            }
            let how = if session.worktree.as_deref().is_some_and(|folder| !folder.is_dir()) { How::FolderGone } else { How::HostLost };
            run_end::end_session(&session.file, how);
            ended += 1;
        }
    }
    ended
}

/// Screenshot runs show session files no program stands behind (the fixtures' stand-in agents):
/// the host can't speak for them, and they don't date from before the app. Unless
/// `LOOMFOX_SCREENSHOT_LIVE_HOST` asks for the real thing.
fn stub_sessions() -> bool {
    cfg!(feature = "screenshot") && std::env::var_os("LOOMFOX_SCREENSHOT_LIVE_HOST").is_none()
}

/// What runs `file`'s program, by one rule everywhere: this app's own terminal, else the host's
/// latest list (paths compared canonically). With no word from the host it is Unknown for
/// [`UNKNOWN_GRACE`], then Unreachable: no state lasts on a host nobody can reach.
fn liveness(file: &std::path::Path) -> Liveness {
    if stub_sessions() {
        return Liveness::Unknown;
    }
    let mine = APP_SESSIONS.lock().map(|files| files.clone()).unwrap_or_default();
    let host = HOST_SESSIONS.read().ok().and_then(|host| host.clone());
    let now = loomfox_core::time::now_secs();
    let unknown_for = match UNKNOWN_SINCE.load(std::sync::atomic::Ordering::SeqCst) {
        // Unit tests have no app that started: nothing is overdue.
        0 if cfg!(test) => 0,
        0 => now.saturating_sub(app_started(now)),
        since => now.saturating_sub(since),
    };
    liveness_in(file, &mine, host.as_ref(), unknown_for)
}

/// [`liveness`] from what it reads: this app's own programs' session files, the host's live
/// set (None: no answer) and how long the host hasn't answered, in seconds.
fn liveness_in(file: &std::path::Path, mine: &[PathBuf], host: Option<&LiveSet>, unknown_for: u64) -> Liveness {
    if !mine.is_empty() && LiveSet::new(mine.iter().cloned()).contains(file) {
        return Liveness::Alive;
    }
    match host {
        Some(files) if files.contains(file) => Liveness::Alive,
        Some(_) => Liveness::Gone,
        None if unknown_for < UNKNOWN_GRACE => Liveness::Unknown,
        None => Liveness::Unreachable,
    }
}

/// Whether a program with this liveness may still run (a reply typed in can reach it).
fn may_run(liveness: Liveness) -> bool {
    matches!(liveness, Liveness::Alive | Liveness::Unknown)
}

/// Whether `session`'s program may still run: no exit line, and the session host hasn't said
/// it's gone (or can't be asked). What a run's trace counts as live, whatever its task's state.
pub fn program_may_run(session: &usage::Session) -> bool {
    !session.exited && may_run(liveness(&session.file))
}



/// A portrait file's size and change time (nanoseconds since the epoch): a new face saved
/// over the same `portrait.png` gets a new stamp.
pub type PortraitStamp = (u64, u128);

/// `path`'s stamp, or None when it can't be read.
pub fn portrait_stamp(path: &std::path::Path) -> Option<PortraitStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let changed = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some((meta.len(), changed))
}

/// The portrait files whose stamp changed between two reads (a face saved over the same
/// file): images are cached by path, so these are dropped from the cache to be drawn again.
pub fn changed_portraits(before: &[CompanyView], after: &[CompanyView]) -> Vec<PathBuf> {
    let was: HashMap<&PathBuf, Option<PortraitStamp>> =
        before.iter().flat_map(|company| &company.profiles).filter_map(|fox| Some((fox.portrait.as_ref()?, fox.portrait_stamp))).collect();
    let mut changed: Vec<PathBuf> = after
        .iter()
        .flat_map(|company| &company.profiles)
        .filter_map(|fox| {
            let path = fox.portrait.as_ref()?;
            was.get(path).is_some_and(|stamp| *stamp != fox.portrait_stamp).then(|| path.clone())
        })
        .collect();
    changed.sort();
    changed.dedup();
    changed
}

#[derive(Clone, PartialEq, Default)]
pub struct FoxView {
    /// The folder name, used everywhere a fox is referred to; never changes.
    pub id: String,
    /// The display name, shown wherever people read it.
    pub name: String,
    /// `foxes/{id}/`.
    pub path: PathBuf,
    pub role: Option<String>,
    pub portrait: Option<PathBuf>,
    /// The portrait file's size and change time when read (see [`portrait_stamp`]).
    pub portrait_stamp: Option<PortraitStamp>,
    pub budget: Option<loomfox_core::Budget>,
    /// When it passed its budget's alert this month (the `budget_alert` in the activity log),
    /// in Unix seconds: its DM with you shows the warning from then.
    pub budget_alert: Option<u64>,
    /// The skills and memories the fox sees, with the level each comes from.
    pub skills: Vec<(String, Level)>,
    pub memories: Vec<(String, Level)>,
    /// Why it can't take tasks now, in a few words: a hire not approved yet, or no manager.
    pub blocked: Option<&'static str>,
    /// A hire waiting for your approval.
    pub pending: bool,
    /// Who it reports to: a worker id, or `GOD` (you).
    pub reports_to: String,
    pub connectors: Vec<String>,
    /// Why its agent sessions are paused (`paused_reason` in `fox.toml`), if they are.
    pub paused_reason: Option<String>,
    /// You chose Keep paused on its pause banner (`kept_paused` in `fox.toml`).
    pub kept_paused: bool,
    /// You let its agent work in the company's channel folders (`trust_folders` in `fox.toml`).
    pub trust_folders: bool,
    /// The agent its tasks start with (an agent id), or empty: the default.
    pub agent: String,
}

#[derive(Clone, PartialEq)]
pub struct ProjectView {
    /// The folder name: what session records and the CLI use.
    pub id: String,
    /// The display name.
    pub name: String,
    pub path: PathBuf,
    /// `repo/`, for code projects.
    pub repo: Option<PathBuf>,
    /// A folder of the user's own (`repo = ...`), used where it is: never moved or deleted.
    pub external: Option<PathBuf>,
    /// Kept out of the sidebar, listed under Hidden projects.
    pub hidden: bool,
    /// How the sidebar draws it; None: its initials in its name's colour.
    pub icon: Option<loomfox_core::project::ProjectIcon>,
    /// The main checkout is on a detached HEAD: its short commit id.
    pub detached: Option<String>,
    /// Its repository isn't trusted: git runs with the repository's own hooks and filters off
    /// (`git::trusted`). The project's menu offers to allow them.
    pub hooks_off: bool,
    /// The editor Open in Settings uses, if one was picked.
    pub editor: Option<String>,
    /// The branch approving a task lands it on, when you turned Land on main when approved on
    /// ([`loomfox_core::land::turned_on`]); None when it's off.
    pub land_on_main: Option<String>,
    /// `lead` in `project.toml`: the bot who answers this project's channels (see
    /// [`CompanyView::lead`]).
    pub lead: Option<String>,
}

/// A row of a code project in the sidebar: "You" (the repo checkout) or a task.
#[derive(Clone, PartialEq)]
pub struct WorktreeRow {
    /// Index into the company's `projects`.
    pub project: usize,
    pub kind: WorktreeKind,
    /// The fox the task is assigned to.
    pub fox: Option<String>,
    /// The branch checked out (the task's own, or the repo's for You), else the folder name.
    pub label: String,
    /// The folder the row's tabs run in: the repo for You, the task's folder for a task.
    pub path: PathBuf,
    pub exists: bool,
    pub task: Option<TaskRow>,
}

/// What a task row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRow {
    /// How the task is named: its number, or `old-{folder}`.
    pub key: String,
    pub n: Option<u32>,
    /// The company's short id for it (`ALX-4`).
    pub id: Option<String>,
    pub goal: Option<u32>,
    /// The task it was split from, and those it waits for, by short id.
    pub parent: Option<String>,
    pub deps: Vec<String>,
    /// What it waits on, when marked blocked.
    pub blocked: Option<loomfox_core::task::Blocked>,
    pub title: String,
    pub body: String,
    pub status: TaskStatus,
    pub agent: Option<String>,
    pub base: Option<String>,
    pub branch: Option<String>,
    /// Commits on the task's branch not on its base.
    pub ahead: Option<usize>,
    /// A folder from before tasks.
    pub legacy: bool,
    /// When the task last changed (RFC 3339, so it sorts as text); empty if unknown.
    pub updated: String,
    /// Its pull request on GitHub, by number.
    pub pr: Option<u32>,
    /// Its work is only on its pull request's branch: it merges on GitHub, not here.
    pub merges_on_github: bool,
    /// The merge commit, once Merge put its branch into its base.
    pub merged: Option<String>,
    /// Archived: off the board (shown with the project's "Show archived"), its folder gone.
    pub archived: bool,
    pub labels: Vec<String>,
}

impl CompanyView {
    /// Whether `bot` may work in `channel`'s folder unasked: every bot, or the bot in all channel
    /// folders (both in its profile), or the bot in this folder alone.
    pub fn allows_in(&self, bot: &str, channel: &str) -> bool {
        if self.profile(bot).is_some_and(|fox| fox.trust_folders) {
            return true;
        }
        let key = loomfox_core::folder_trust::folder_key(&self.path.join("channels").join(channel));
        self.folder_grants.iter().any(|(who, folder)| who == bot && *folder == key)
    }

    /// Every row Companies mode lists: code projects' rows, then folder projects' tasks.
    pub fn task_rows(&self) -> impl Iterator<Item = &WorktreeRow> {
        self.rows.iter().chain(self.folder_rows.iter())
    }

    /// Who answers a post that @-mentions nobody in a channel of `project` (or the company's
    /// lead, with none): `channel::pick_lead`, the one rule core and the app share. The lead you
    /// chose (`lead`) comes after a project's own and before the top bot.
    pub fn lead(&self, project: Option<&str>) -> Option<&FoxView> {
        let project_lead = project.and_then(|id| self.projects.iter().find(|p| p.id == id)).and_then(|p| p.lead.as_deref());
        let bots: Vec<loomfox_core::channel::LeadBot> = self
            .profiles
            .iter()
            .map(|fox| loomfox_core::channel::LeadBot { id: &fox.id, role: fox.role.as_deref(), reports_to: &fox.reports_to, pending: fox.pending })
            .collect();
        let id = loomfox_core::channel::pick_lead(project_lead, self.lead.as_deref(), &bots)?;
        self.profile(id)
    }

    pub fn profile(&self, fox: &str) -> Option<&FoxView> {
        self.profiles.iter().find(|profile| profile.id == fox)
    }

    /// The id a new fox called `name` would get: its slug, made unique in the company.
    pub fn new_fox_id(&self, name: &str) -> String {
        loomfox_core::fox::unique_id(&loomfox_core::fox::slug(name), &self.foxes)
    }

    /// What to call fox `id` ([`loomfox_core::fox::shown_among`]): its display name, or said as
    /// unverified or unknown, never the id as if it were a name.
    pub fn fox_name(&self, id: &str) -> String {
        loomfox_core::fox::shown_among(self.profiles.iter().map(|profile| (profile.id.as_str(), profile.name.as_str())), id)
    }

    pub fn code_projects(&self) -> impl Iterator<Item = (usize, &ProjectView)> {
        self.projects.iter().enumerate().filter(|(_, project)| project.repo.is_some())
    }
}

/// The globe the window shows, by account. Set by the Shell from the saved UI state before the
/// first load, and on every switch; read by [`load`], which runs off the UI thread too.
#[cfg(not(test))]
static ACTIVE_GLOBE: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);
/// The active globe's hue, for the GOD's starburst wherever it is drawn.
#[cfg(not(test))]
static ACTIVE_HUE: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

// Tests run side by side, each with its own window and globes (a GPUI test runs its
// background work on its own thread): each keeps its own active globe.
#[cfg(test)]
thread_local! {
    static ACTIVE_GLOBE: std::sync::RwLock<Option<String>> = const { std::sync::RwLock::new(None) };
    static ACTIVE_HUE: std::sync::atomic::AtomicU16 = const { std::sync::atomic::AtomicU16::new(0) };
}

#[cfg(not(test))]
fn with_active<R>(f: impl FnOnce(&std::sync::RwLock<Option<String>>, &std::sync::atomic::AtomicU16) -> R) -> R {
    f(&ACTIVE_GLOBE, &ACTIVE_HUE)
}

#[cfg(test)]
fn with_active<R>(f: impl FnOnce(&std::sync::RwLock<Option<String>>, &std::sync::atomic::AtomicU16) -> R) -> R {
    ACTIVE_GLOBE.with(|globe| ACTIVE_HUE.with(|hue| f(globe, hue)))
}

pub fn set_active_globe(account: Option<String>, hue: u16) {
    with_active(|globe, stored| {
        if let Ok(mut active) = globe.write() {
            *active = account;
        }
        stored.store(hue, std::sync::atomic::Ordering::Relaxed);
    });
}

pub fn active_account() -> Option<String> {
    with_active(|globe, _| globe.read().ok().and_then(|active| active.clone()))
}

pub fn active_hue() -> u16 {
    with_active(|_, hue| hue.load(std::sync::atomic::Ordering::Relaxed))
}

/// The globe `wanted` names, else the first one (by account); None without globes.
pub fn pick_globe(root: Option<&std::path::Path>, wanted: Option<&str>) -> Option<Globe> {
    let globes = Loomfox::open(root?).ok()?.globes();
    let named = wanted.and_then(|wanted| globes.iter().position(|globe| globe.account == wanted));
    globes.into_iter().nth(named.unwrap_or(0))
}

/// The globe a launch opens, by its place in `accounts`: the one Settings › Globes names when it
/// still exists ("Always open"), else the one used last, else the first.
pub fn launch_globe(accounts: &[&str], saved: Option<&str>, launch: &crate::ui_state::LaunchGlobe) -> Option<usize> {
    let place = |account: &str| accounts.iter().position(|each| *each == account);
    let always = match launch {
        crate::ui_state::LaunchGlobe::Always(account) => place(account),
        _ => None,
    };
    always.or_else(|| saved.and_then(place)).or(if accounts.is_empty() { None } else { Some(0) })
}

/// Every company of the active globe under `root` (see [`load_globe`]).
pub fn load(root: Option<PathBuf>) -> Vec<CompanyView> {
    load_globe(root, active_account().as_deref())
}

/// Every company of the globe `wanted` names under `root`, else of the first globe.
pub fn load_globe(root: Option<PathBuf>, wanted: Option<&str>) -> Vec<CompanyView> {
    let Some(globe) = pick_globe(root.as_deref(), wanted) else {
        return Vec::new();
    };
    globe.companies().into_iter().map(|company| self::company(&globe, company)).collect()
}

/// A globe as the switcher shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GlobeView {
    pub account: String,
    pub name: String,
    pub hue: u16,
    pub path: PathBuf,
    pub companies: usize,
    /// Workers in all its companies.
    pub workers: usize,
    /// Approvals waiting on you in all its companies.
    pub waiting: usize,
}

impl GlobeView {
    /// "2 companies · 5 workers", or "Empty".
    pub fn meta(&self) -> String {
        if self.companies == 0 {
            return "Empty".into();
        }
        let companies = if self.companies == 1 { "1 company".to_string() } else { format!("{} companies", self.companies) };
        match self.workers {
            0 => companies,
            1 => format!("{companies} · 1 bot"),
            workers => format!("{companies} · {workers} bots"),
        }
    }

    /// "1 approval waiting", "3 approvals waiting", or None.
    pub fn waiting_text(&self) -> Option<String> {
        match self.waiting {
            0 => None,
            1 => Some("1 approval waiting".into()),
            n => Some(format!("{n} approvals waiting")),
        }
    }
}

/// Every globe under `root`, with its name, hue and counts. Reads folders only (no git).
pub fn globes(root: Option<&std::path::Path>) -> Vec<GlobeView> {
    let Some(loomfox) = root.and_then(|root| Loomfox::open(root).ok()) else { return Vec::new() };
    let now = loomfox_core::time::now_secs();
    loomfox
        .globes()
        .into_iter()
        .map(|globe| {
            let companies = globe.companies();
            let workers = companies
                .iter()
                .map(|company| loomfox_core::list_dir(&company.path.join("foxes")).iter().filter(|e| e.is_dir).count())
                .sum();
            let waiting = companies
                .iter()
                .map(|company| approval::list(&company.path).iter().filter(|item| item.needs_you(now) && !approval::covered(company, item)).count())
                .sum();
            GlobeView {
                name: globe.name(),
                hue: globe.hue(),
                companies: companies.len(),
                workers,
                waiting,
                account: globe.account,
                path: globe.path,
            }
        })
        .collect()
}

/// Where an untouched old "discovery" project goes: `LOOMFOX_TRASH_DIR`, else the user's Trash;
/// checks and tests use only a folder they were given.
pub fn trash_for_discovery() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("LOOMFOX_TRASH_DIR").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if cfg!(test) || cfg!(feature = "screenshot") {
        return None;
    }
    loomfox_core::project::trash_dir()
}

/// What an older Loomfox left for this one to finish, once, at start (never on a reload, which
/// only reads): untouched old "discovery" projects go to the Trash, a company made before
/// Channels gets its goal's channel, tasks from before short ids get one, folder requests made
/// one per bot become one per folder. Every globe under
/// `root`. Running it again changes nothing.
pub fn migrate(root: Option<&std::path::Path>) {
    let Some(loomfox) = root.and_then(|root| Loomfox::open(root).ok()) else { return };
    let trash = trash_for_discovery();
    for globe in loomfox.globes() {
        for company in globe.companies() {
            if let Some(trash) = &trash {
                let _ = loomfox_core::project::retire_discovery(&company.path, trash);
            }
            let _ = loomfox_core::channel::ensure_first(&company.path);
            loomfox_core::approval::merge_folder_asks(&company.path);
            for project in company.projects() {
                task::backfill_ids(&project);
            }
        }
    }
}

fn company(globe: &Globe, company: loomfox_core::Company) -> CompanyView {
    // A bot whose folder appeared without your hire gets a hire for you to decide.
    loomfox_core::approval::ask_unasked_hires(&company.path);
    let (mut archived_channels, channels): (Vec<_>, Vec<_>) = loomfox_core::channel::list(&company.path).into_iter().partition(|channel| channel.is_archived());
    archived_channels.sort_by(|a, b| b.archived.cmp(&a.archived).then_with(|| a.name.cmp(&b.name)));
    let everyone_trusted = loomfox_core::folder_trust::everyone_trusted(&company.path);
    let arrivals = loomfox_core::unread::arrivals(&company);
    let all = company.foxes();
    let lines = loomfox_core::org::lines(&all);
    let month_start = format!("{}-01T00:00:00Z", usage::this_month());
    let profiles: Vec<FoxView> = all
        .into_iter()
        .map(|fox| {
            let scope = Scope::new(globe, Some(&company), Some(&fox));
            let budget_alert = loomfox_core::activity::latest(&company.path, loomfox_core::activity::verb::BUDGET_ALERT, &fox.id)
                .filter(|event| event.ts >= month_start)
                .and_then(|event| loomfox_core::time::parse_rfc3339(&event.ts));
            let blocked = if fox.pending {
                Some("waiting for hire approval")
            } else if lines.get(&fox.id).is_some_and(|line| line.broken()) {
                Some("no manager")
            } else {
                None
            };
            FoxView {
                blocked,
                pending: fox.pending,
                reports_to: fox.reports_to.clone(),
                connectors: fox.connectors.clone(),
                paused_reason: fox.paused_reason.clone(),
                kept_paused: fox.kept_paused,
                trust_folders: fox.trust_folders || everyone_trusted,
                agent: fox.agent.clone(),
                // Exactly what its sessions get (see loomfox_core::session_skills).
                skills: loomfox_core::session_skills::usable(scope.skills()).into_iter().map(|skill| (skill.name, skill.level)).collect(),
                memories: scope.memories().into_iter().map(|memory| (memory.name, memory.level)).collect(),
                id: fox.id,
                name: fox.name,
                path: fox.path,
                role: fox.role,
                portrait_stamp: fox.portrait.as_deref().and_then(portrait_stamp),
                portrait: fox.portrait.filter(|path| path.is_file()),
                budget: fox.budget,
                budget_alert,
            }
        })
        .collect();
    let foxes: Vec<String> = profiles.iter().map(|fox| fox.id.clone()).collect();
    let skills = Scope::new(globe, Some(&company), None).skills();
    let library = loomfox_core::skill_library::library(&company.path, &globe.path, loomfox_core::skills::home().as_deref());
    let mut projects = Vec::new();
    let mut rows = Vec::new();
    let mut cancelled_rows = Vec::new();
    let mut reviewers = HashMap::new();
    for (ix, project) in company.projects().into_iter().enumerate() {
        let repo = project.repo();
        let current_branch = repo.as_deref().and_then(git::current_branch);
        let detached = match (&repo, &current_branch) {
            (Some(repo), None) => git::head_short(repo),
            _ => None,
        };
        if let Some(repo) = &repo {
            rows.push(WorktreeRow {
                project: ix,
                kind: WorktreeKind::Main,
                fox: None,
                label: current_branch.clone().unwrap_or_else(|| "main".into()),
                path: repo.clone(),
                exists: true,
                task: None,
            });
        }
        // A folder project (no repo) has tasks too: they run in folders, not worktrees, so
        // Companies mode lists them like any other.
        {
            let names =
                |id: &str| profiles.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or(id.to_string());
            for item in task::list(&project, &foxes, &names) {
                if let Some(reviewer) = item.reviewer.clone().filter(|reviewer| !reviewer.is_empty()) {
                    reviewers.insert((project.id.clone(), item.key.clone()), reviewer);
                }
                let exists = item.dir.is_dir();
                let kind = if repo.is_some() && (!exists || item.dir.join(".git").exists()) {
                    WorktreeKind::Linked
                } else {
                    WorktreeKind::NotGit
                };
                let label = item.branch.clone().unwrap_or_else(|| "not started".into());
                let ahead = match (&item.base, &item.branch) {
                    (Some(base), Some(branch)) if exists => repo.as_deref().and_then(|repo| git::ahead_of(repo, base, branch)),
                    _ => None,
                };
                let row = WorktreeRow {
                    project: ix,
                    kind,
                    fox: item.fox.clone(),
                    label,
                    path: item.dir.clone(),
                    exists,
                    task: Some(TaskRow {
                        key: item.key,
                        n: item.n,
                        id: item.id,
                        goal: item.goal,
                        parent: item.parent,
                        deps: item.deps,
                        blocked: item.blocked,
                        title: item.title,
                        body: item.body,
                        status: item.status,
                        agent: item.agent,
                        base: item.base,
                        branch: item.branch,
                        ahead,
                        legacy: item.legacy,
                        updated: item.updated,
                        pr: item.pr,
                        merges_on_github: item.merges_on_github,
                        merged: item.merged_commit.clone(),
                        archived: item.archived,
                        labels: item.labels,
                    }),
                };
                if row.task.as_ref().is_some_and(|task| task.status == TaskStatus::Discarded) {
                    cancelled_rows.push(row);
                } else {
                    rows.push(row);
                }
            }
        }
        let hooks_off = repo.as_deref().is_some_and(|repo| !git::trusted(repo));
        // Only your recorded choice counts, not project.toml alone (a bot can write it).
        let land_on_main = loomfox_core::land::turned_on(&project);
        projects.push(ProjectView {
            hooks_off,
            id: project.id.clone(),
            name: project.name.clone(),
            repo,
            path: project.path,
            external: project.external,
            hidden: project.hidden,
            icon: project.icon.clone(),
            editor: project.editor.clone(),
            land_on_main,
            lead: project.lead.clone(),
            detached,
        });
    }
    let titles: HashMap<(String, String), String> = rows
        .iter()
        .filter_map(|row| {
            let task = row.task.as_ref()?;
            Some(((projects.get(row.project)?.id.clone(), task.key.clone()), task.title.clone()))
        })
        .collect();
    let statuses: HashMap<(String, String), TaskStatus> = rows
        .iter()
        .filter_map(|row| {
            let task = row.task.as_ref().filter(|task| !task.archived)?;
            Some(((projects.get(row.project)?.id.clone(), task.key.clone()), task.status))
        })
        .collect();
    let dispatched = loomfox_core::dispatch::list(&company);
    let ids: HashMap<(String, String), (Option<String>, String)> = rows
        .iter()
        .filter_map(|row| {
            let task = row.task.as_ref()?;
            Some(((projects.get(row.project)?.id.clone(), task.key.clone()), (task.id.clone(), task.title.clone())))
        })
        .collect();
    let moves = loomfox_core::activity::status_moves(&company.path);
    let moved: HashMap<(String, String), u64> = ids
        .iter()
        .filter_map(|(key, (id, _))| Some((key.clone(), *moves.get(id.as_deref()?)?)))
        .collect();
    let home = home(&company.path, &rows, &titles, &statuses, &moved, &dispatched, &ids);
    // Live by the one rule: not ended, and its program not known to be gone.
    let live: Vec<_> = dispatched
        .into_iter()
        .filter(|run| run.ended.is_none() && !matches!(liveness(&run.session_file), Liveness::Gone | Liveness::Unreachable))
        .collect();
    let runs = live
        .iter()
        .map(|run| {
            // A run names its task by key or by short id.
            let title = run.task.as_ref().and_then(|task| {
                titles.get(&(run.project.clone(), task.clone())).cloned().or_else(|| {
                    rows.iter()
                        .filter_map(|row| row.task.as_ref())
                        .find(|row_task| row_task.id.as_deref() == Some(task.as_str()))
                        .map(|row_task| row_task.title.clone())
                })
            });
            (run.session_file.clone(), RunFace { worker: run.worker.clone(), title })
        })
        .collect();
    let workflow_runs: HashMap<String, Vec<loomfox_core::workflow_run::Run>> = loomfox_core::workflow::list(&company.path)
        .into_iter()
        .map(|workflow| (workflow.id.clone(), loomfox_core::workflow_run::list(&company.path, &workflow.id)))
        .collect();
    let dispatch_usd = workflow_dispatch_usd(&company, &workflow_runs);
    // `globes/{account}/companies/{company}`
    let globe = company.path.parent().and_then(|companies| companies.parent()).map(PathBuf::from).unwrap_or_default();
    let company_path = company.path.clone();
    let waitlist = loomfox_core::waitlist::joined(&globe);
    // A folder project's tasks stay out of `rows`: Code mode takes every row for a checkout.
    let (rows, folder_rows): (Vec<WorktreeRow>, Vec<WorktreeRow>) =
        rows.into_iter().partition(|row| projects.get(row.project).is_some_and(|project| project.repo.is_some()));
    CompanyView {
        initials: company.initials(),
        icon: company.icon(),
        name: company.name,
        folder_grants: loomfox_core::folder_trust::folder_grants(&company.path).into_iter().map(|grant| (grant.bot, grant.folder)).collect(),
        path: company.path,
        globe,
        foxes,
        profiles,
        skills,
        library,
        home,
        projects,
        rows,
        folder_rows,
        cancelled_rows,
        reviewers,
        task_ids: ids,
        channels,
        archived_channels,
        arrivals,
        runs,
        workflow_runs,
        dispatch_usd,
        workflows: loomfox_core::workflow::list(&company_path),
        waitlist,
        lead: loomfox_core::org::company_lead(&company_path),
        designs: designs(&company_path),
    }
}

/// What each dispatch a workflow step ran as spent this month (read only when a run has one).
fn workflow_dispatch_usd(company: &loomfox_core::Company, runs: &HashMap<String, Vec<loomfox_core::workflow_run::Run>>) -> HashMap<u32, f64> {
    let wanted: std::collections::HashSet<u32> = runs.values().flatten().flat_map(|run| run.steps.iter().filter_map(|step| step.dispatch)).collect();
    if wanted.is_empty() {
        return HashMap::new();
    }
    let by_session = usage::spend_by_session(&company.path, &usage::this_month());
    loomfox_core::dispatch::list(company)
        .into_iter()
        .filter(|run| wanted.contains(&run.n))
        .filter_map(|run| Some((run.n, *by_session.get(&run.session_id)?)))
        .collect()
}

/// The ended runs that a channel's post woke, oldest first by end, with their session's outcome
/// and usage. A run ended when `loomfox done` said so, else when its program exited.
fn channel_runs(company: &std::path::Path, dispatched: &[loomfox_core::dispatch::Run], sessions: &[usage::Session]) -> Vec<ChannelRun> {
    let ended: Vec<(&loomfox_core::dispatch::Run, &usage::Session, u64)> = dispatched
        .iter()
        .filter(|run| run.channel.is_some())
        .filter_map(|run| {
            let session = sessions.iter().find(|session| session.file == run.session_file)?;
            // Stopped at its agent's trust prompt: the thread's one note says so, not a card each.
            if session.status.as_deref() == Some("needs_you") && session.detail.as_deref() == Some(loomfox_host::server::TRUST_DETAIL) {
                return None;
            }
            let at = run
                .ended
                .as_deref()
                .and_then(loomfox_core::time::parse_rfc3339)
                .or_else(|| session.exited.then_some(session.last))?;
            Some((run, session, at))
        })
        .collect();
    let used = usage::with_usage(company, ended.iter().map(|(_, session, _)| (*session).clone()).collect());
    let mut out: Vec<ChannelRun> = ended
        .into_iter()
        .map(|(run, session, at)| {
            let usage = used.iter().find(|used| used.session.file == session.file);
            ChannelRun {
                n: run.n,
                fox: run.worker.clone(),
                channel: run.channel.clone().unwrap_or_default().trim_start_matches('#').to_string(),
                ended: at.max(session.started),
                session: session.clone(),
                tokens: usage.and_then(|used| Some(used.input? + used.output? + used.cached?)),
                usd: usage.and_then(|used| used.usd),
            }
        })
        .collect();
    out.sort_by_key(|run| (run.ended, run.n));
    out
}

/// Whether a session that is over ended before its task last moved status (sent back from
/// review, reopened from Done, moved by hand): what it said then is no longer the task's state,
/// so its "stopped without reporting" isn't shown or logged against the moved task.
fn over_before_move(state: &TaskState, last: u64, moved: Option<u64>, now: u64) -> bool {
    !state.face(now).running && moved.is_some_and(|moved| last < moved)
}

/// A session without a task asks you for at most this long (the host may have gone away
/// without saying so).
const QUESTION_FRESH: u64 = 24 * 60 * 60;

/// `titles` and `statuses`: each task's title and status by (project id, task key), for what a
/// session works on; `moved`: when each last moved status (see [`over_before_move`]).
fn home(
    company: &std::path::Path,
    rows: &[WorktreeRow],
    titles: &HashMap<(String, String), String>,
    statuses: &HashMap<(String, String), TaskStatus>,
    moved: &HashMap<(String, String), u64>,
    dispatched: &[loomfox_core::dispatch::Run],
    ids: &HashMap<(String, String), (Option<String>, String)>,
) -> HomeView {
    let month = usage::this_month();
    let spend_by_fox = usage::spend_by_fox(company, &month);
    let by_session = usage::spend_by_session(company, &month);
    let now = loomfox_core::time::now_secs();
    let app_started = app_started(now);
    let mut every = usage::sessions(company);
    every.iter_mut().for_each(note_turn);
    let mut feed = loomfox_core::activity::recent(company, FEED_EVENTS);
    // An "interrupted" line its own run contradicts (written before the spawn grace) isn't told.
    feed.retain(|event| {
        let of_task = every.iter().filter(|session| {
            let key = session.task.clone().map(|task| (session.project.clone(), task));
            key.and_then(|key| ids.get(&key)).is_some_and(|(id, title)| event.task.as_deref() == Some(id.as_deref().unwrap_or(title)))
        });
        !false_interruption(event, of_task)
    });
    // Sessions whose dispatch ended with `loomfox done`: Done as sessions, whatever runs after.
    let reported: std::collections::HashSet<&std::path::Path> = dispatched
        .iter()
        .filter(|run| run.ended_how.as_deref() == Some(loomfox_core::run_end::How::Done.word()))
        .map(|run| run.session_file.as_path())
        .collect();
    let open_sessions: Vec<SessionView> = every
        .iter()
        .filter(|session| task_state::linked(session))
        .map(|session| {
            let facts = facts(session);
            let reported = reported.contains(session.file.as_path());
            SessionView {
                state: task_state::for_session(&facts, reported, app_started, now),
                open_jobs: facts.open_jobs.clone(),
                reported,
                session: session.clone(),
            }
        })
        .collect();
    // A shell tab counts once an agent in it has said something (through the tab's wrapper and
    // its hooks, or the host seeing its trust prompt): it is that agent's session. A plain shell
    // never does.
    let sessions: Vec<usage::Session> = every.into_iter().filter(|session| session.agent != "shell" || session.status.is_some()).collect();
    // Of each open task's sessions (by any bots and you) the one that most needs saying speaks
    // for it, the latest among equals ([`task_state::urgency`]); those of finished tasks are
    // over. One you closed is unlinked from its task: it never speaks for it.
    type Rank = (u8, u64, u64);
    let mut latest: HashMap<(String, String), (&usage::Session, Rank)> = HashMap::new();
    // One that ended by itself still speaks for its task, with its final state, until closed.
    for session in sessions.iter().filter(|session| task_state::linked(session)) {
        let Some(key) = session.task.clone().map(|task| (session.project.clone(), task)) else { continue };
        let Some(status) = statuses.get(&key).filter(|status| matches!(status, TaskStatus::Todo | TaskStatus::Doing)) else {
            continue;
        };
        let state = task_state::derive(*status, &[facts(session)], app_started, now);
        let rank = (task_state::urgency(&state, now), session.started, session.last);
        let slot = latest.entry(key).or_insert((session, rank));
        if rank > slot.1 {
            *slot = (session, rank);
        }
    }
    let latest: HashMap<(String, String), &usage::Session> = latest.into_iter().map(|(key, (session, _))| (key, session)).collect();
    // Your direct messages' runs: of no task and no project, but they run, are stopped and ask
    // you things as any other does.
    let mut direct = usage::direct_sessions(company);
    direct.iter_mut().for_each(note_turn);
    let runs = sessions
        .iter()
        .chain(&direct)
        .filter_map(|session| {
            if !task_state::linked(session) {
                return None;
            }
            let key = session.task.clone().map(|task| (session.project.clone(), task));
            let task_status = match &key {
                Some(key) if statuses.contains_key(key) => {
                    // Only the task's latest session, and only while the task is open.
                    if !latest.get(key).is_some_and(|latest| std::ptr::eq(*latest, session)) {
                        return None;
                    }
                    statuses[key]
                },
                _ => TaskStatus::Doing,
            };
            if session.exited && key.as_ref().is_none_or(|key| !statuses.contains_key(key)) {
                return None;
            }
            let facts = facts(session);
            let open_jobs = facts.open_jobs.clone();
            let state = task_state::derive(task_status, &[facts], app_started, now);
            let face = state.face(now);
            let tasked = key.as_ref().is_some_and(|key| statuses.contains_key(key));
            if tasked && over_before_move(&state, session.last, key.as_ref().and_then(|key| moved.get(key)).copied(), now) {
                return None;
            }
            let reachable = !session.exited && may_run(liveness(&session.file));
            shown(tasked, &state, now).then(|| RunView {
                file: session.file.clone(),
                worktree: session.worktree.clone(),
                usd: by_session.get(&session.id).copied().unwrap_or(0.0),
                fox: session.fox.clone(),
                task_key: session.task.clone(),
                last: session.last,
                task: session.task.clone().map(|task| titles.get(&(session.project.clone(), task.clone())).cloned().unwrap_or(task)),
                project: session.project.clone(),
                agent: session.agent.clone(),
                started: session.started,
                // Needs you lists no session whose program is gone: nothing there can answer.
                needs_you: face.needs_you && reachable,
                reachable,
                state,
                detail: session.detail.clone(),
                status: tasked.then_some(task_status),
                session: session.clone(),
                open_jobs,
            })
        })
        .collect();
    // Each open task's sessions that ended by themselves, with how (Failed, Interrupted,
    // Stopped without reporting): for the activity log only.
    let ended = sessions
        .iter()
        // One just started may not be in the host's list yet: not gone ([`SessionFacts::liveness_at`]).
        .filter(|session| !session.closed && (session.exited || facts(session).liveness_at(now) == Liveness::Gone))
        .filter_map(|session| {
            let key = session.task.clone().map(|task| (session.project.clone(), task))?;
            let status = *statuses.get(&key).filter(|status| matches!(status, TaskStatus::Todo | TaskStatus::Doing))?;
            let state = task_state::of_session(&facts(session), app_started, now);
            if over_before_move(&state, session.last, moved.get(&key).copied(), now) {
                return None;
            }
            Some(RunView {
                file: session.file.clone(),
                worktree: session.worktree.clone(),
                usd: by_session.get(&session.id).copied().unwrap_or(0.0),
                fox: session.fox.clone(),
                task_key: session.task.clone(),
                last: session.last,
                task: titles.get(&key).cloned().or_else(|| session.task.clone()),
                project: session.project.clone(),
                agent: session.agent.clone(),
                started: session.started,
                needs_you: false,
                reachable: false,
                state,
                detail: session.detail.clone(),
                status: Some(status),
                session: session.clone(),
                open_jobs: Vec::new(),
            })
        })
        .collect();
    let channel_runs = channel_runs(company, dispatched, &sessions);
    let dispatches = dispatched
        .iter()
        .filter(|run| run.channel.is_some() || run.by.as_deref().is_some_and(|by| by != loomfox_core::fox::GOD) || loomfox_core::workflow_chat::is_dm_run(company, run))
        .map(|run| {
            let session = sessions.iter().chain(&direct).find(|session| session.file == run.session_file).cloned();
            let ended = run.ended.as_deref().and_then(loomfox_core::time::parse_rfc3339);
            let live = ended.is_none() && session.as_ref().is_some_and(|session| !session.exited) && !matches!(liveness(&run.session_file), Liveness::Gone | Liveness::Unreachable);
            let facts = session.as_ref().map(facts);
            let open_jobs = facts.as_ref().map(|facts| facts.open_jobs.clone()).unwrap_or_default();
            let state = facts.map(|facts| task_state::of_session(&facts, app_started, now));
            DispatchView {
                n: run.n,
                worker: run.worker.clone(),
                by: run.by.clone(),
                task: run.task.clone(),
                project: run.project.clone(),
                channel: run.channel.as_deref().map(|name| name.trim_start_matches('#').to_string()),
                started: loomfox_core::time::parse_rfc3339(&run.started).unwrap_or(0),
                ended: ended.or_else(|| session.as_ref().filter(|session| session.exited).map(|session| session.last)),
                live,
                session,
                state,
                open_jobs,
            }
        })
        .collect();
    let tasks = || rows.iter().filter_map(|row| row.task.as_ref());
    let lines = usage::read_month(company, &month);
    let spend_report = usage::month_report(company, &month, &sessions);
    let terminal_moves = loomfox_core::activity::pending_terminal(company, now);
    HomeView {
        spend: lines.iter().filter_map(|line| line.usd).sum(),
        spend_report,
        spend_months: usage::months(company),
        budget: usage::budget_settings(&company.join("company.toml")),
        // A bot's command request shows what its hook recorded, not what the company folder says.
        // A folder request a wider grant covers since asks for nothing: it isn't shown.
        approvals: {
            let open = loomfox_core::Company::open(company);
            approval::list(company).into_iter().rev().filter(|item| !open.as_ref().is_some_and(|open| approval::covered(open, item))).map(|item| approval::command::shown(company, item)).collect()
        },
        spend_by_fox,
        spend_by_project: usage::spend_by_project(company, &month),
        spend_by_task: usage::spend_by_task(company),
        runs,
        sessions: open_sessions,
        ended,
        channel_runs,
        run_tasks: dispatched.iter().filter_map(|run| Some((run.n, run.task.clone()?))).collect(),
        dispatches,
        doing: tasks().filter(|task| task.status == TaskStatus::Doing).count(),
        review: tasks().filter(|task| task.status == TaskStatus::Review).count(),
        goals: loomfox_core::goal::list(company),
        activity: feed.iter().take(20).cloned().collect(),
        feed,
        next_id: task::peek_id(company),
        month,
        mail: loomfox_core::mail::waiting(company, &loomfox_core::mail::Mailbox::God),
        read_mail: {
            let mut read = loomfox_core::mail::delivered(company, &loomfox_core::mail::Mailbox::God);
            read.reverse();
            read.truncate(MESSAGES_SHOWN);
            read
        },
        conflicts: loomfox_core::Company::open(company).map(|view| loomfox_core::dispatch::conflicts(&view)).unwrap_or_default(),
        terminal_asks: terminal_moves
            .iter()
            .filter_map(|event| Some((event.mv.clone()?, event.ask.as_ref()?.shown(company, now)?)))
            .collect(),
        terminal_moves,
        browsing: loomfox_core::browser::last_steps(company),
        runs_today: runs_today(&sessions, &by_session, now),
    }
}

/// A bot's sessions started today: how many, how long they ran (to their last report) and what
/// they cost.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DayRuns {
    pub runs: usize,
    pub secs: u64,
    pub usd: f64,
}

/// Each bot's sessions started on today's local date, with their dollars from `by_session`.
fn runs_today(sessions: &[usage::Session], by_session: &HashMap<String, f64>, now: u64) -> HashMap<String, DayRuns> {
    let today = loomfox_core::time::local(now).date;
    let mut out: HashMap<String, DayRuns> = HashMap::new();
    for session in sessions {
        let Some(fox) = &session.fox else { continue };
        if loomfox_core::time::local(session.started).date != today {
            continue;
        }
        let day = out.entry(fox.clone()).or_default();
        day.runs += 1;
        day.secs += session.last.saturating_sub(session.started);
        day.usd += by_session.get(&session.id).copied().unwrap_or(0.0);
    }
    out
}

/// Whether `event` is an "interrupted" line that the run it was about contradicts: logged
/// within [`SPAWN_GRACE`](loomfox_core::run_end::SPAWN_GRACE) of a session of its task starting
/// (the host's list didn't have the new program yet), by a session whose hooks went on reporting
/// after it, before any exit line: its program was alive then. A later loss (an exit line after
/// that, a resume) doesn't make it true. Such lines were written before that grace existed.
pub fn false_interruption<'a>(event: &loomfox_core::activity::Event, of_task: impl IntoIterator<Item = &'a usage::Session>) -> bool {
    if event.verb != loomfox_core::activity::verb::INTERRUPTED {
        return false;
    }
    let Some(at) = loomfox_core::time::parse_rfc3339(&event.ts) else { return false };
    of_task.into_iter().any(|session| {
        let young = session.started <= at && at < session.started + loomfox_core::run_end::SPAWN_GRACE;
        young && session.last > at && reported_after(&session.file, at)
    })
}

/// Whether the session file has a hook's status after `at` (Unix seconds), before its first exit
/// line.
fn reported_after(file: &std::path::Path, at: u64) -> bool {
    let Some(text) = loomfox_core::read_regular(file) else { return false };
    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        match record["event"].as_str() {
            Some("exit") => return false,
            Some("status") if record["ts"].as_str().and_then(loomfox_core::time::parse_rfc3339).is_some_and(|ts| ts > at) => return true,
            _ => {},
        }
    }
    false
}

/// Evidence from before this app started is told as such; screenshot builds have no host to ask.
fn app_started(now: u64) -> u64 {
    if stub_sessions() { 0 } else { *APP_STARTED.get_or_init(|| now) }
}

/// Whether Home lists a run: a task's while it runs or needs you; a session of no task only
/// while it runs, or asks within a day.
fn shown(tasked: bool, state: &TaskState, now: u64) -> bool {
    let face = state.face(now);
    if tasked {
        face.running || face.needs_you
    } else {
        face.running && !matches!(state, TaskState::NeedsYou { since, .. } if now.saturating_sub(*since) >= QUESTION_FRESH)
    }
}

/// Whether no session is mid-turn or asking you something: the session host can be swapped
/// for one of this build without cutting a turn short. Working turns No update after
/// [`STALE_AFTER`] by itself; a question unheard of for as long doesn't hold the swap either, as
/// [`crate::host::upgrade::quiet`] has it.
///
/// [`STALE_AFTER`]: loomfox_core::task_state::STALE_AFTER
pub fn quiet<'a>(states: impl IntoIterator<Item = &'a TaskState>, now: u64) -> bool {
    !states.into_iter().any(|state| match state {
        TaskState::Working { .. } => true,
        TaskState::NeedsYou { since, .. } => now.saturating_sub(*since) < loomfox_core::task_state::STALE_AFTER,
        _ => false,
    })
}

/// [`quiet`] over every company's runs and sessions.
pub fn all_quiet(companies: &[CompanyView]) -> bool {
    let states = companies.iter().flat_map(|company| {
        let home = &company.home;
        home.runs.iter().map(|run| &run.state).chain(home.sessions.iter().map(|open| &open.state))
    });
    quiet(states, loomfox_core::time::now_secs())
}

/// Re-derives each listed run's state from what the last load read, the session host's latest
/// word and the clock, reading no file: what only time changes ("No update in 1h") shows
/// without a reload. True when a state changed or a run left the list.
/// `run` as its session file says now: where it stands, whether it waits on you (and its
/// program may still run), and what it asks. None when the file can't be read.
pub fn run_now(run: &RunView) -> Option<(TaskState, bool)> {
    let session = usage::read_session(&run.file, &run.project)?;
    let now = loomfox_core::time::now_secs();
    let status = run.status.unwrap_or(TaskStatus::Doing);
    let state = task_state::derive(status, &[facts(&session)], app_started(now), now);
    let reachable = !session.exited && may_run(liveness(&session.file));
    let needs_you = state.face(now).needs_you && reachable;
    Some((state, needs_you))
}

pub fn rederive(companies: &mut [CompanyView]) -> bool {
    let now = loomfox_core::time::now_secs();
    let app_started = app_started(now);
    let mut changed = false;
    for company in companies {
        let before = company.home.runs.len();
        company.home.runs.retain_mut(|run| {
            note_turn(&mut run.session);
            let liveness = liveness(&run.session.file);
            let facts = SessionFacts { session: &run.session, liveness, open_jobs: run.open_jobs.clone(), turn_runs: turn_runs(&run.session) };
            let state = task_state::derive(run.status.unwrap_or(TaskStatus::Doing), &[facts], app_started, now);
            run.reachable = !run.session.exited && may_run(liveness);
            if state != run.state {
                run.state = state;
                changed = true;
            }
            let needs_you = run.state.face(now).needs_you && run.reachable;
            changed |= needs_you != run.needs_you;
            run.needs_you = needs_you;
            shown(run.status.is_some(), &run.state, now)
        });
        changed |= company.home.runs.len() != before;
        // A bot's chat run: its turn as its session tells it now (Stop ends "Working").
        for run in &mut company.home.dispatches {
            let Some(session) = run.session.as_mut() else { continue };
            note_turn(session);
            let session = &*session;
            let liveness = liveness(&session.file);
            let facts = SessionFacts { session, liveness, open_jobs: run.open_jobs.clone(), turn_runs: turn_runs(session) };
            let state = Some(task_state::of_session(&facts, app_started, now));
            let live = run.live && !matches!(liveness, Liveness::Gone | Liveness::Unreachable);
            if state != run.state || live != run.live {
                (run.state, run.live) = (state, live);
                changed = true;
            }
        }
        // One whose program is gone keeps its final state until you close it.
        for open in &mut company.home.sessions {
            note_turn(&mut open.session);
            let liveness = liveness(&open.session.file);
            let facts = SessionFacts { session: &open.session, liveness, open_jobs: open.open_jobs.clone(), turn_runs: turn_runs(&open.session) };
            let state = task_state::for_session(&facts, open.reported, app_started, now);
            if state != open.state {
                open.state = state;
                changed = true;
            }
        }
    }
    changed
}

/// What [`task_state::derive`] reads of a session: the host's word on its program, and the
/// background jobs its agent left running once its turn ended.
fn facts(session: &usage::Session) -> SessionFacts<'_> {
    let liveness = liveness(&session.file);
    let turn_ended = matches!(session.status.as_deref(), Some("ready") | Some("idle"));
    let open_jobs = if turn_ended && !session.exited && may_run(liveness) {
        loomfox_agents::jobs::transcript(&session.file)
            .map(|transcript| loomfox_agents::jobs::Scan::new(&transcript).update().iter().map(|job| job.label.clone()).collect())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    SessionFacts { session, liveness, open_jobs, turn_runs: turn_runs(session) }
}

/// When the turn `session`'s transcript tells of began, while a step of it still runs after its
/// agent last said its turn ended ([`run_trace::turn_runs`](loomfox_core::run_trace::turn_runs)):
/// the trace its chat reads, so its state says Working exactly when its chat does. Read only
/// at its prompt (Ready or Idle) with its program there; mid-turn its hooks say it.
fn turn_runs(session: &usage::Session) -> Option<u64> {
    let at_prompt = matches!(session.status.as_deref(), Some("ready") | Some("idle"));
    if !at_prompt || !program_may_run(session) {
        return None;
    }
    loomfox_core::run_trace::turn_runs(&crate::shell::organisms::run_trace::trace_of_session(session, true))
}

/// Its turn as its transcript tells it: one [`turn_runs`] sees begin after the one its hooks
/// last began is its current turn, so "Working 10m" counts from the same prompt on every
/// surface and in its chat.
fn note_turn(session: &mut usage::Session) {
    if let Some(at) = turn_runs(session).filter(|at| session.turn_started.is_none_or(|known| *at > known)) {
        session.turn_started = Some(at);
    }
}

/// Records new usage from the companies' agent transcripts into their month files, so spend and
/// budgets are current. Reads transcripts, so runs off the UI thread; transcripts that haven't
/// changed since the last call aren't read again.
pub fn scan_usage(root: Option<PathBuf>) {
    static SCANNER: std::sync::Mutex<Option<usage::Scanner>> = std::sync::Mutex::new(None);
    let Some(loomfox) = root.and_then(|root| Loomfox::open(root).ok()) else { return };
    let Ok(mut scanner) = SCANNER.lock() else { return };
    // The first scan also catches a crossing recorded while the app was closed.
    let first = scanner.is_none();
    let scanner = scanner.get_or_insert_with(usage::Scanner::default);
    for globe in loomfox.globes() {
        for company in globe.companies() {
            // A budget is crossed only when new usage arrives.
            if !scanner.update(&company.path).is_empty() || first {
                note_budget_alerts(&company);
            }
        }
    }
}

/// Writes to the activity log when a task's agent asks, stops without reporting, is
/// interrupted or fails: once per change (a later turn that ends the same way is written again).
/// A session that ended this way gets just this one line: it left its task, and nothing waits
/// on you for it.
/// For each company, by its view: run by the reconciliation pass, not by a reload.
pub fn note_states(companies: &[CompanyView]) {
    for company in companies {
        note_task_states(&company.path, company.home.runs.iter().chain(&company.home.ended), &company.task_ids);
    }
}

fn note_task_states<'a>(
    company: &std::path::Path,
    runs: impl IntoIterator<Item = &'a RunView>,
    ids: &HashMap<(String, String), (Option<String>, String)>,
) {
    use loomfox_core::activity::{self, Event, verb};
    for run in runs {
        let Some((id, title)) = run.task_key.as_ref().and_then(|key| ids.get(&(run.project.clone(), key.clone()))) else { continue };
        let (verb, since, detail) = match &run.state {
            TaskState::NeedsYou { question, since } => (verb::ASKED, *since, Some(question.clone()).filter(|question| !question.is_empty())),
            TaskState::StoppedNoReport { since, .. } => (verb::STOPPED, *since, None),
            TaskState::Interrupted { since } => (verb::INTERRUPTED, *since, None),
            TaskState::Failed { why, since } => (verb::FAILED, *since, Some(why.clone())),
            _ => continue,
        };
        let task = id.clone().unwrap_or_else(|| title.clone());
        let since = loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(since));
        if activity::has_task_since(company, verb, &task, &since) {
            continue;
        }
        let mut event = Event::new(verb).task(id.clone(), title).fox(run.fox.as_deref());
        if let Some(detail) = detail {
            event = event.detail(detail);
        }
        // Said by the worker, not by you.
        let by = run.fox.clone().unwrap_or_else(|| event.by.clone());
        activity::append(company, &Event { by, ..event });
    }
}

/// Writes "{worker} passed N% of budget" to the activity log the first time a worker's spend
/// reaches its soft alert in a month.
fn note_budget_alerts(company: &loomfox_core::Company) {
    use loomfox_core::activity::{self, Event, verb};
    let month_start = format!("{}-01T00:00:00Z", usage::this_month());
    for fox in company.foxes() {
        let Some(budget) = fox.budget.filter(|budget| budget.limit > 0) else { continue };
        if budget.used * 100 < budget.limit * budget.soft_pct.max(1) {
            continue;
        }
        if !activity::has_since(&company.path, verb::BUDGET_ALERT, &fox.id, &month_start) {
            let event = Event::new(verb::BUDGET_ALERT).fox(Some(&fox.id)).detail(format!("{}%", budget.soft_pct));
            activity::append(&company.path, &Event { by: fox.id.clone(), ..event });
        }
    }
}

/// `git status` for every existing worktree.
pub fn statuses(companies: &[CompanyView]) -> HashMap<PathBuf, GitStatus> {
    companies
        .iter()
        .flat_map(|company| company.rows.iter())
        .filter(|row| row.exists && row.kind != WorktreeKind::NotGit)
        .filter_map(|row| Some((row.path.clone(), git::status(&row.path).ok()?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use loomfox_core::platform::RealPath;
    use std::process::Command;

    use loomfox_core::fox::{self, NewFox};

    pub(super) fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn the_lead_is_found_by_place_not_by_role_name() {
        let bot = |id: &str, role: Option<&str>, reports_to: &str| super::FoxView {
            id: id.into(),
            name: id.into(),
            role: role.map(str::to_string),
            reports_to: reports_to.into(),
            ..super::FoxView::default()
        };
        let mut company = super::CompanyView {
            profiles: vec![bot("fern", Some("Frontend"), "reed"), bot("reed", Some("CEO"), fox::GOD)],
            ..super::CompanyView::default()
        };
        assert_eq!(company.lead(None).map(|fox| fox.id.as_str()), Some("reed"));
        // The role renamed: still the lead, as the top bot.
        company.profiles[1].role = Some("Founder".into());
        assert_eq!(company.lead(None).map(|fox| fox.id.as_str()), Some("reed"));
        company.profiles[1].role = None;
        assert_eq!(company.lead(None).map(|fox| fox.id.as_str()), Some("reed"));
        // A pending hire leads no one.
        company.profiles[1].pending = true;
        assert_eq!(company.lead(None).map(|fox| fox.id.as_str()), Some("fern"));
        // The lead you chose wins over the top bot.
        company.profiles[1].pending = false;
        company.lead = Some("fern".into());
        assert_eq!(company.lead(None).map(|fox| fox.id.as_str()), Some("fern"));
    }

    #[test]
    fn a_launch_opens_the_chosen_globe_else_the_last_else_the_first() {
        use crate::ui_state::LaunchGlobe;
        let accounts = ["client-work", "personal", "side"];
        assert_eq!(super::launch_globe(&accounts, Some("personal"), &LaunchGlobe::Last), Some(1));
        assert_eq!(super::launch_globe(&accounts, Some("personal"), &LaunchGlobe::Ask), Some(1));
        assert_eq!(super::launch_globe(&accounts, Some("personal"), &LaunchGlobe::Always("side".into())), Some(2));
        // A chosen globe that is gone: the last used; a gone last one: the first.
        assert_eq!(super::launch_globe(&accounts, Some("personal"), &LaunchGlobe::Always("gone".into())), Some(1));
        assert_eq!(super::launch_globe(&accounts, Some("gone"), &LaunchGlobe::Last), Some(0));
        assert_eq!(super::launch_globe(&[], None, &LaunchGlobe::Last), None);
    }

    #[test]
    fn only_the_active_globe_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        for (globe, company) in [("client-work", "acme"), ("personal", "kitsune")] {
            let path = dir.path().join("globes").join(globe).join("companies").join(company);
            std::fs::create_dir_all(path.join("foxes/ren")).unwrap();
            std::fs::write(path.join("company.toml"), format!("name = \"{company}\"\n")).unwrap();
        }
        let root = Some(dir.path().to_path_buf());
        let names = |wanted: Option<&str>| -> Vec<String> {
            super::load_globe(root.clone(), wanted).into_iter().map(|company| company.name).collect()
        };
        assert_eq!(names(Some("personal")), ["kitsune"]);
        // A globe that is gone, or none chosen: the first by account.
        assert_eq!(names(Some("gone")), ["acme"]);
        assert_eq!(names(None), ["acme"]);
        assert!(super::load_globe(Some(dir.path().join("nothing")), None).is_empty());
        let globes = super::globes(root.as_deref());
        let metas: Vec<String> = globes.iter().map(super::GlobeView::meta).collect();
        assert_eq!(metas, ["1 company · 1 bot", "1 company · 1 bot"]);
        assert_eq!(super::GlobeView::default().meta(), "Empty");
        assert_eq!(globes.iter().map(|globe| globe.waiting).collect::<Vec<_>>(), [0, 0]);
    }

    #[test]
    fn a_globe_counts_the_approvals_waiting_in_every_company() {
        use loomfox_core::approval::{self, Kind, NewApproval, Status};
        let dir = tempfile::tempdir().unwrap();
        let company = |globe: &str, name: &str| {
            let path = dir.path().join("globes").join(globe).join("companies").join(name);
            std::fs::create_dir_all(path.join("foxes")).unwrap();
            std::fs::write(path.join("company.toml"), format!("name = \"{name}\"\n")).unwrap();
            path
        };
        let ask = |path: &Path, title: &str| {
            let new = NewApproval { kind: Kind::Publish, title: title.into(), requested_by: "ren".into(), ..NewApproval::default() };
            approval::create(path, &new).unwrap()
        };
        let acme = company("client-work", "acme");
        let kiln = company("client-work", "kiln");
        company("personal", "kitsune");
        ask(&acme, "Post the launch note");
        let done = ask(&acme, "Send the invoice");
        approval::decide(&acme, &done, Status::Approved, None, None).unwrap();
        ask(&kiln, "Open the booking page");
        let globes = super::globes(Some(dir.path()));
        let waiting: Vec<Option<String>> = globes.iter().map(super::GlobeView::waiting_text).collect();
        assert_eq!(waiting, [Some("2 approvals waiting".to_string()), None]);
        let one = super::GlobeView { waiting: 1, ..super::GlobeView::default() };
        assert_eq!(one.waiting_text().as_deref(), Some("1 approval waiting"));
    }

    /// Renaming a fox with a session running in its folder changes only `name` in its
    /// `fox.toml`: the folder, worktree, branch and process stay, and every view reads the new
    /// name through the unchanged id.
    #[test]
    fn renaming_a_busy_fox_changes_only_its_display_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune_studio");
        let repo = company.join("projects/booking/repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.parent().unwrap().join("project.toml"), "name = \"Booking\"\nkind = \"code\"\n").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "Booking\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["-c", "user.name=Ren", "-c", "user.email=ren@kitsune.studio", "commit", "-q", "-m", "Start"]);
        // As if Loomfox made it; trust kept in the test's folder.
        loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("trusted-repos.toml"));
        loomfox_core::git::trust(&repo).unwrap();
        let new = |id: &str, name: &str, reports_to: &str| NewFox {
            id: id.into(),
            name: name.into(),
            role: "backend engineer".into(),
            reports_to: reports_to.into(),
            ..NewFox::default()
        };
        fox::create_fox(&company, &new("test_fox", "test_fox", fox::GOD)).unwrap();
        fox::create_fox(&company, &new("", "Kit", "test_fox")).unwrap();
        let project = loomfox_core::Project::open(company.join("projects/booking"));
        let folder = project.ensure_fox_folder("test_fox", &["test_fox".into(), "kit".into()]).unwrap();
        // A session running in the fox's folder.
        let mut session = Command::new("sleep").arg("30").current_dir(&folder).spawn().unwrap();
        let toml = company.join("foxes/test_fox/fox.toml");
        let before = std::fs::read_to_string(&toml).unwrap();
        let kit_before = std::fs::read_to_string(company.join("foxes/kit/fox.toml")).unwrap();

        fox::set_name(&company, "test_fox", "Bram Stoker").unwrap();

        assert_eq!(
            std::fs::read_to_string(&toml).unwrap(),
            before.replace("name = \"test_fox\"", "name = \"Bram Stoker\"")
        );
        assert_eq!(std::fs::read_to_string(company.join("foxes/kit/fox.toml")).unwrap(), kit_before);
        assert!(folder.is_dir());
        assert_eq!(git(&folder, &["branch", "--show-current"]), "test_fox");
        assert!(session.try_wait().unwrap().is_none(), "the session keeps running");
        session.kill().unwrap();
        let _ = session.wait();

        let companies = super::load(Some(root));
        let view = &companies[0];
        assert_eq!(view.foxes, vec!["kit".to_string(), "test_fox".to_string()]);
        assert_eq!(view.fox_name("test_fox"), "Bram Stoker");
        let row = view.rows.iter().find(|row| row.fox.as_deref() == Some("test_fox")).unwrap();
        assert_eq!(row.path.real_path().unwrap(), folder.real_path().unwrap());
        assert_eq!(row.label, "test_fox");
        // Kit still reports to the same fox, which now reads as its new name.
        assert!(kit_before.contains("reports_to = \"test_fox\""));
        assert_eq!(view.fox_name("test_fox"), "Bram Stoker");
        // The next fox called Bram gets its own id; "bram stoker" is taken, ignoring case.
        assert_eq!(view.new_fox_id("Bram"), "bram");
        assert!(fox::create_fox(&company, &new("", "bram stoker", fox::GOD)).is_err());
    }

    /// The timed refresh redraws only when a read differs from what is shown, so reading the
    /// same folder twice must give equal views (nothing read from the clock), and a change in it
    /// unequal ones.
    #[test]
    fn the_same_folder_reads_as_equal_views() {
        use loomfox_core::task::{self, NewTask};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune_studio");
        let project = company.join("projects/booking");
        let repo = project.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Kitsune Studio\"\n").unwrap();
        std::fs::write(project.join("project.toml"), "name = \"booking\"\n").unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("README.md"), "hi\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["-c", "user.name=Ren", "-c", "user.email=ren@example.com", "commit", "-qm", "init"]);
        fox::create_fox(&company, &NewFox { name: "Mira".into(), reports_to: fox::GOD.into(), ..NewFox::default() }).unwrap();
        let open = loomfox_core::Project::open(project.clone());
        task::create(&open, &NewTask { title: "Add SMS reminders".into(), ..NewTask::default() }).unwrap();

        let first = super::load(Some(root.clone()));
        assert!(!first[0].rows.is_empty());
        assert!(first == super::load(Some(root.clone())), "nothing changed: the same views");
        assert!(super::statuses(&first) == super::statuses(&first), "and the same git status");

        task::create(&open, &NewTask { title: "Write docs".into(), ..NewTask::default() }).unwrap();
        assert!(first != super::load(Some(root.clone())), "a new task: views differ");
        std::fs::write(company.join("company.toml"), "name = \"Kitsune Studios\"\n").unwrap();
        assert!(first != super::load(Some(root)), "a renamed company: views differ");
    }

    /// A folder project (no repo) has no You row; its tasks are Companies mode's rows
    /// (`task_rows`), never Code mode's (`rows`).
    #[test]
    fn a_folder_projects_tasks_are_rows() {
        use loomfox_core::task::{self, NewTask};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune_studio");
        let folder = company.join("projects/weekly-video");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("project.toml"), "name = \"weekly-video\"\nkind = \"folder\"\n").unwrap();
        let project = loomfox_core::Project::open(folder);
        task::create(&project, &NewTask { title: "Captions for Episode 15".into(), ..NewTask::default() }).unwrap();

        let companies = super::load(Some(root));
        assert!(companies[0].rows.is_empty(), "Code mode's rows never hold a folder project's task");
        let rows: Vec<_> = companies[0].task_rows().collect();
        assert_eq!(rows.len(), 1, "no You row without a repo");
        assert_eq!(rows[0].task.as_ref().map(|task| task.title.as_str()), Some("Captions for Episode 15"));
        assert_eq!(rows[0].kind, loomfox_core::WorktreeKind::NotGit);
        assert_eq!(rows[0].task.as_ref().and_then(|task| task.ahead), None);
    }

    /// With a code project beside a folder project, Code mode's `rows` hold only the code
    /// project's; the folder project's task is in `folder_rows`, and `task_rows` has both.
    #[test]
    fn folder_tasks_stay_out_of_code_rows_beside_a_code_project() {
        use loomfox_core::task::{self, NewTask};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune_studio");
        let repo = company.join("projects/booking/repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.parent().unwrap().join("project.toml"), "name = \"Booking\"\nkind = \"code\"\n").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "Booking\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["-c", "user.name=Ren", "-c", "user.email=ren@kitsune.studio", "commit", "-q", "-m", "Start"]);
        loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("trusted-repos.toml"));
        loomfox_core::git::trust(&repo).unwrap();
        let folder = company.join("projects/weekly-video");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("project.toml"), "name = \"weekly-video\"\nkind = \"folder\"\n").unwrap();
        let project = loomfox_core::Project::open(folder);
        task::create(&project, &NewTask { title: "Captions for Episode 15".into(), ..NewTask::default() }).unwrap();

        let companies = super::load(Some(root));
        let view = &companies[0];
        let project_of = |row: &super::WorktreeRow| view.projects[row.project].id.clone();
        assert!(!view.rows.is_empty(), "the code project keeps its You row");
        assert!(view.rows.iter().all(|row| project_of(row) == "booking"), "Code mode sees only the code project");
        assert!(view.rows.iter().all(|row| row.kind != loomfox_core::WorktreeKind::NotGit));
        assert_eq!(view.folder_rows.len(), 1);
        assert_eq!(project_of(&view.folder_rows[0]), "weekly-video");
        let titles: Vec<_> = view.task_rows().filter_map(|row| row.task.as_ref()).map(|task| task.title.as_str()).collect();
        assert_eq!(titles, ["Captions for Episode 15"], "Companies mode lists the folder task");
    }

    /// A code project's rows: You first, then one per task (not started ones without a folder),
    /// and nothing for discarded tasks.
    #[test]
    fn tasks_become_rows_after_you() {
        use loomfox_core::task::{self, NewTask};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune_studio");
        let repo = company.join("projects/booking/repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.parent().unwrap().join("project.toml"), "name = \"Booking\"\nkind = \"code\"\n").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "Booking\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["-c", "user.name=Ren", "-c", "user.email=ren@kitsune.studio", "commit", "-q", "-m", "Start"]);
        // As if Loomfox made it; trust kept in the test's folder.
        loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("trusted-repos.toml"));
        loomfox_core::git::trust(&repo).unwrap();
        let project = loomfox_core::Project::open(company.join("projects/booking"));
        let new = |title: &str| NewTask { title: title.into(), ..NewTask::default() };
        let started = task::create(&project, &new("Fix the booking calendar")).unwrap();
        let started = task::start(&project, &started).unwrap();
        task::create(&project, &new("Rewrite the onboarding copy")).unwrap();
        let gone = task::create(&project, &new("Try a dark theme")).unwrap();
        task::discard(&project, &gone, true).unwrap();

        let companies = super::load(Some(root));
        let rows: Vec<_> = companies[0].rows.iter().collect();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].task.is_none());
        assert_eq!(rows[0].label, "main");
        let first = rows[1].task.as_ref().unwrap();
        assert_eq!((first.key.as_str(), first.title.as_str()), ("1", "Fix the booking calendar"));
        assert_eq!(rows[1].label, "task/1-fix-the-booking-calendar");
        assert!(rows[1].exists);
        assert_eq!(rows[1].path.real_path().unwrap(), started.dir.real_path().unwrap());
        assert_eq!(first.ahead, Some(0));
        let second = rows[2].task.as_ref().unwrap();
        assert_eq!(second.title, "Rewrite the onboarding copy");
        assert!(!rows[2].exists);
        assert_eq!(rows[2].label, "not started");
    }

    /// Every folder and file under `root`, with its bytes: what a read must leave as it was.
    fn snapshot(root: &Path) -> Vec<(std::path::PathBuf, Option<Vec<u8>>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    out.push((path.clone(), None));
                    stack.push(path);
                } else {
                    out.push((path.clone(), Some(std::fs::read(&path).unwrap())));
                }
            }
        }
        out.sort();
        out
    }

    /// A globe an older Loomfox left: a company from before Channels (its goal's channel not
    /// made), a task from before short ids, and a task whose agent was cut off mid-work.
    fn old_globe() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune_studio");
        let repo = company.join("projects/booking/repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Kitsune Studio\"\nfirst_channel = \"launch\"\n").unwrap();
        std::fs::write(repo.parent().unwrap().join("project.toml"), "name = \"Booking\"\nkind = \"code\"\n").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "Booking\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["-c", "user.name=Ren", "-c", "user.email=ren@kitsune.studio", "commit", "-q", "-m", "Start"]);
        loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("trusted-repos.toml"));
        loomfox_core::git::trust(&repo).unwrap();
        let project = loomfox_core::Project::open(company.join("projects/booking"));
        let made = loomfox_core::task::create(&project, &loomfox_core::task::NewTask { title: "Fix the booking calendar".into(), ..Default::default() }).unwrap();
        let started = loomfox_core::task::start(&project, &made).unwrap();
        let tasks = company.join("projects/booking/tasks");
        std::fs::write(tasks.join("2-old.md"), "+++\ntitle = \"Old\"\nupdated = \"2026-01-01T00:00:00Z\"\n+++\n").unwrap();
        let sessions = company.join("projects/booking/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let worktree = started.dir.to_string_lossy();
        std::fs::write(
            sessions.join("2026-12-11-090000-s1.jsonl"),
            [
                serde_json::json!({"ts":"2026-12-11T09:00:00Z","event":"start","session":"s1","agent":"claude","task":made.key,"worktree":worktree}).to_string(),
                r#"{"ts":"2026-12-11T09:01:00Z","event":"status","status":"working"}"#.to_string(),
                r#"{"ts":"2026-12-11T09:02:00Z","event":"exit","code":null,"how":"host_lost"}"#.to_string(),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();
        // Git's own bookkeeping from the setup above is done before anything is compared.
        git(&repo, &["status", "--porcelain"]);
        (dir, root)
    }

    /// A reload reads: however often the app loads a globe, nothing under it changes (no
    /// channel made, no id given, no activity line, no git index refreshed). What an older
    /// Loomfox left is finished once, at start ([`super::migrate`]), and then never again.
    #[test]
    fn a_reload_writes_nothing_to_the_globe() {
        let (_dir, root) = old_globe();
        let before = snapshot(&root);
        let companies = super::load(Some(root.clone()));
        let _ = super::statuses(&companies);
        let _ = super::load(Some(root.clone()));
        let after = snapshot(&root);
        let changed: Vec<_> = after.iter().filter(|entry| !before.contains(entry)).map(|(path, _)| path.clone()).collect();
        assert!(changed.is_empty() && before.len() == after.len(), "a reload wrote {changed:?}");
        assert!(companies[0].channels.is_empty(), "the channel waits for the migration");

        super::migrate(Some(&root));
        let migrated = snapshot(&root);
        assert_ne!(migrated, after, "the migration finishes what was left");
        let companies = super::load(Some(root.clone()));
        assert_eq!(companies[0].channels.iter().map(|channel| channel.name.as_str()).collect::<Vec<_>>(), ["launch"]);
        let old = std::fs::read_to_string(root.join("globes/demo/companies/kitsune_studio/projects/booking/tasks/2-old.md")).unwrap();
        assert!(old.contains("id = "), "{old}");
        super::migrate(Some(&root));
        assert_eq!(snapshot(&root), migrated, "a second migration changes nothing");

        // The reconciliation pass logs the cut-off run, once.
        super::note_states(&companies);
        let log = std::fs::read_to_string(root.join("globes/demo/companies/kitsune_studio/activity.jsonl")).unwrap_or_default();
        super::note_states(&companies);
        assert_eq!(std::fs::read_to_string(root.join("globes/demo/companies/kitsune_studio/activity.jsonl")).unwrap_or_default(), log);
    }

    /// A `fox.toml` without a name shows the id.
    #[test]
    fn a_fox_without_a_name_shows_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let fox = dir.path().join("globes/demo/companies/kitsune_studio/foxes/sora");
        std::fs::create_dir_all(&fox).unwrap();
        std::fs::write(fox.join("fox.toml"), "role = \"designer\"\n").unwrap();
        let companies = super::load(Some(dir.path().to_path_buf()));
        assert_eq!(companies[0].fox_name("sora"), "sora");
        assert_eq!(companies[0].profiles[0].id, "sora");
    }

    /// Today's runs count only the bot's sessions started on today's local date.
    #[test]
    fn runs_today_counts_each_bots_sessions_from_today() {
        let now = loomfox_core::time::now_secs();
        let session = |id: &str, fox: Option<&str>, started: u64, minutes: u64| loomfox_core::usage::Session {
            id: id.to_string(),
            fox: fox.map(str::to_string),
            started,
            last: started + minutes * 60,
            ..loomfox_core::usage::Session::default()
        };
        // The first minute of today, local time.
        let today = loomfox_core::time::local(now).date;
        let midnight = (0..=now).rev().step_by(60).take_while(|at| loomfox_core::time::local(*at).date == today).last().unwrap_or(now);
        let sessions = [
            session("a", Some("fern"), midnight, 30),
            session("b", Some("fern"), now, 0),
            session("c", Some("fern"), midnight.saturating_sub(3 * 86_400), 90),
            session("d", Some("scout"), midnight, 12),
            session("e", None, midnight, 5),
        ];
        let usd: std::collections::HashMap<String, f64> = [("a", 1.5), ("c", 4.0), ("d", 0.25)].into_iter().map(|(id, usd)| (id.to_string(), usd)).collect();
        let day = super::runs_today(&sessions, &usd, now);
        assert_eq!(day.get("fern"), Some(&super::DayRuns { runs: 2, secs: 30 * 60, usd: 1.5 }));
        assert_eq!(day.get("scout"), Some(&super::DayRuns { runs: 1, secs: 12 * 60, usd: 0.25 }));
        assert_eq!(day.len(), 2);
    }
}

#[cfg(test)]
mod rederive_tests {
    use super::*;

    /// A host of another build waits while any session is mid-turn or asking you something;
    /// done, idle, ended, unreachable or No update ones don't hold it, nor a question nobody
    /// has heard of for STALE_AFTER.
    #[test]
    fn the_host_swap_waits_while_a_session_works_or_asks() {
        let now = 1_800_000_000;
        let stale = loomfox_core::task_state::STALE_AFTER;
        let working = TaskState::Working { detail: None };
        let asking = TaskState::NeedsYou { question: "Ship it?".into(), since: now - stale + 60 };
        let calm = [
            TaskState::Idle,
            TaskState::Done,
            TaskState::NoSession,
            TaskState::Unverified { since: now - stale, after_restart: false },
            TaskState::NeedsYou { question: "Ship it?".into(), since: now - stale },
        ];
        assert!(quiet(&calm, now));
        assert!(quiet(&[], now));
        assert!(!quiet(calm.iter().chain([&working]), now));
        assert!(!quiet(calm.iter().chain([&asking]), now));
    }

    /// One liveness rule: the app's own terminals and the host's list, compared canonically (a
    /// root reached through a symlink is one root); no word from the host is Unknown only for a
    /// short grace, then Unreachable, and a question on such a session is not shown.
    #[cfg(unix)]
    #[test]
    fn liveness_is_one_rule_through_symlinks_and_without_a_host() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let file = sessions.join("s.jsonl");
        std::fs::write(&file, "").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&sessions, &link).unwrap();
        let linked = link.join("s.jsonl");
        let other = sessions.join("other.jsonl");
        // The host lists the real path; the session is asked for through the link, and back.
        let host = LiveSet::new([file.clone()]);
        assert_eq!(liveness_in(&linked, &[], Some(&host), 0), Liveness::Alive);
        assert_eq!(liveness_in(&other, &[], Some(&host), 0), Liveness::Gone);
        let host = LiveSet::new([linked.clone()]);
        assert_eq!(liveness_in(&file, &[], Some(&host), 0), Liveness::Alive);
        // The app's own terminal is live whatever the host says.
        assert_eq!(liveness_in(&file, std::slice::from_ref(&linked), Some(&LiveSet::default()), 0), Liveness::Alive);
        assert_eq!(liveness_in(&file, std::slice::from_ref(&linked), None, 3600), Liveness::Alive);
        // No word from the host: Unknown for its grace, then Unreachable.
        assert_eq!(liveness_in(&file, &[], None, 0), Liveness::Unknown);
        assert_eq!(liveness_in(&file, &[], None, UNKNOWN_GRACE - 1), Liveness::Unknown);
        assert_eq!(liveness_in(&file, &[], None, UNKNOWN_GRACE), Liveness::Unreachable);
        assert!(!may_run(Liveness::Unreachable) && !may_run(Liveness::Gone));
        // A question asked by a session nobody can reach anymore is not on Home.
        let now = loomfox_core::time::now_secs();
        let asking = usage::Session { agent: "claude".into(), started: now - 600, last: now - 600, status: Some("needs_you".into()), ..usage::Session::default() };
        for (liveness, listed) in [(Liveness::Alive, true), (Liveness::Unknown, true), (Liveness::Gone, false), (Liveness::Unreachable, false)] {
            let facts = SessionFacts { session: &asking, liveness, open_jobs: Vec::new(), turn_runs: None };
            let state = task_state::derive(TaskStatus::Doing, &[facts], 0, now);
            assert_eq!(state.face(now).needs_you && matches!(state, TaskState::NeedsYou { .. }), listed, "{liveness:?}: {state:?}");
            if !listed {
                assert!(!shown(false, &state, now), "{liveness:?}: a session of no task that is over leaves Home");
            }
        }
    }

    fn run(status: Option<TaskStatus>, session_status: &str, last: u64, state: TaskState) -> RunView {
        let session = usage::Session {
            id: "2026-12-10-090000-0e".into(),
            agent: "claude".into(),
            started: last,
            last,
            status: Some(session_status.into()),
            file: PathBuf::from("/nowhere/sessions/2026-12-10-090000-0e.jsonl"),
            ..usage::Session::default()
        };
        RunView {
            file: session.file.clone(),
            worktree: None,
            fox: None,
            project: "app".into(),
            task: None,
            task_key: None,
            agent: "claude".into(),
            started: last,
            last,
            needs_you: state.face(last).needs_you,
            state,
            reachable: true,
            detail: None,
            usd: 0.0,
            status,
            session,
            open_jobs: Vec::new(),
        }
    }

    /// Nothing on disk changes; only the clock moves on.
    #[test]
    fn time_alone_moves_a_quiet_run_on() {
        let now = loomfox_core::time::now_secs();
        let mut company = CompanyView::default();
        company.home.runs = vec![
            // Said "working" two hours ago and nothing since: no longer Working.
            run(Some(TaskStatus::Doing), "working", now - 2 * 3600, TaskState::Working { detail: None }),
            // A session of no task that asked two days ago: no longer listed.
            run(None, "needs_you", now - 2 * 86_400, TaskState::NeedsYou { question: String::new(), since: now - 2 * 86_400 }),
        ];
        let mut companies = vec![company];
        assert!(rederive(&mut companies));
        let runs = &companies[0].home.runs;
        assert_eq!(runs.len(), 1);
        assert!(matches!(runs[0].state, TaskState::Unverified { .. }), "{:?}", runs[0].state);
        assert!(runs[0].running(now));
        // Again with nothing new: nothing changes.
        assert!(!rederive(&mut companies));
    }

    /// The bug: a task's agent tab you closed came back as "was interrupted" in Needs you on every
    /// load, for good. Now a session that ended (closed, or cut off with no one to say so) is in
    /// no list of runs and unlinked from its task, whose status stays Doing, and a reload (an app
    /// restart) keeps it so: nothing is left to dismiss.
    #[test]
    fn a_session_you_closed_leaves_needs_you_for_good() {
        use loomfox_core::task::{self, NewTask};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune_studio");
        let repo = company.join("projects/booking/repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.parent().unwrap().join("project.toml"), "name = \"Booking\"\nkind = \"code\"\n").unwrap();
        super::tests::git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "Booking\n").unwrap();
        super::tests::git(&repo, &["add", "README.md"]);
        super::tests::git(&repo, &["-c", "user.name=Ren", "-c", "user.email=ren@kitsune.studio", "commit", "-q", "-m", "Start"]);
        loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("trusted-repos.toml"));
        loomfox_core::git::trust(&repo).unwrap();
        let project = loomfox_core::Project::open(company.join("projects/booking"));
        let made = task::create(&project, &NewTask { title: "bright-heron".into(), ..NewTask::default() }).unwrap();
        let made = task::start(&project, &made).unwrap();
        // After the task started: an agent mid-turn, then hung up on as its tab went.
        let now = loomfox_core::time::now_secs();
        let at = |secs: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(now + secs));
        let sessions = project.path.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let file = sessions.join("2026-12-12-090000-abc123.jsonl");
        let start = serde_json::json!({"ts": at(1), "event": "start", "agent": "claude", "project": "booking", "task": made.key, "worktree": made.dir});
        let working = serde_json::json!({"ts": at(2), "event": "status", "status": "working"});
        let exit = serde_json::json!({"ts": at(3), "event": "exit", "code": null});
        std::fs::write(&file, format!("{start}\n{working}\n{exit}\n")).unwrap();
        let key = ("booking".to_string(), made.key.clone());

        // Without the mark (a crash): it keeps its row and says it was interrupted, until you
        // close it, but Needs you has nothing (nobody is left to answer).
        let before = super::load(Some(root.clone()));
        let runs = &before[0].home.runs;
        assert_eq!(runs.len(), 1);
        assert!(matches!(runs[0].state, TaskState::Interrupted { .. }), "{:?}", runs[0].state);
        assert!(!runs[0].needs_you);
        assert!(before[0].home.sessions.iter().any(|open| open.of_task(&key.0, &key.1)), "still linked to its task");

        // Closed (a tab's close): read on every load after.
        loomfox_core::run_end::end_session(&file, loomfox_core::run_end::How::Closed);
        for _restart in 0..2 {
            let after = super::load(Some(root.clone()));
            assert!(after[0].home.runs.is_empty(), "not in Needs you nor running: {:?}", after[0].home.runs.iter().map(|run| &run.state).collect::<Vec<_>>());
            assert!(!after[0].home.sessions.iter().any(|open| open.of_task(&key.0, &key.1)), "unlinked from its task");
            let row = after[0].rows.iter().find(|row| row.task.as_ref().is_some_and(|task| task.key == key.1)).unwrap();
            assert_eq!(row.task.as_ref().unwrap().status, TaskStatus::Doing, "closing a session never moves its task");
        }
        assert!(loomfox_core::usage::closed_by_you(&file), "an app that starts doesn't make it a tab again");

        // A shell tab you closed counts for its task too, though shells are never runs; and the
        // `closed` line older files have still reads as closed.
        std::fs::remove_file(&file).unwrap();
        let shell = serde_json::json!({"ts": at(1), "event": "start", "agent": "shell", "project": "booking", "task": made.key});
        let closed = serde_json::json!({"ts": at(2), "event": "closed"});
        std::fs::write(sessions.join("2026-12-12-090100-def456.jsonl"), format!("{shell}\n{closed}\n{exit}\n")).unwrap();
        let shells = super::load(Some(root));
        assert!(shells[0].home.runs.is_empty());
        assert!(!shells[0].home.sessions.iter().any(|open| open.of_task(&key.0, &key.1)));
    }

    /// A session whose program died (the host lost it, or it was killed) ends on one reconcile
    /// pass: its run ends "host lost" (and one with no run record gets its exit line). It keeps
    /// its row, linked to its task (whose status stays Doing), waiting idle to resume until you
    /// open or close it; Needs you has nothing for it, and the activity log nothing either.
    #[test]
    fn a_dead_session_ends_on_one_reconcile_pass_and_keeps_its_row() {
        use loomfox_core::task::{self, NewTask};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune_studio");
        let folder = company.join("projects/booking");
        std::fs::create_dir_all(folder.join("sessions")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Kitsune Studio\"\n").unwrap();
        std::fs::write(folder.join("project.toml"), "name = \"Booking\"\nkind = \"folder\"\n").unwrap();
        let project = loomfox_core::Project::open(&folder);
        let made = task::create(&project, &NewTask { title: "Retry flaky payment test".into(), ..NewTask::default() }).unwrap();
        task::set_status(&project, &made, TaskStatus::Doing).unwrap();
        let hour_ago = loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(loomfox_core::time::now_secs() - 3600));
        let write = |name: &str, agent: &str, fox: &str| {
            let file = folder.join("sessions").join(name);
            let start = serde_json::json!({"ts": hour_ago, "event": "start", "agent": agent, "fox": fox, "project": "booking", "task": made.key, "worktree": folder});
            let working = serde_json::json!({"ts": hour_ago, "event": "status", "status": "working"});
            std::fs::write(&file, format!("{start}\n{working}\n")).unwrap();
            file
        };
        // Fern's Codex, a dispatch; and a session of yours with no run record.
        let fern = write("2026-12-12-090000-fe01.jsonl", "codex", "fern");
        let mine = write("2026-12-12-090100-ab02.jsonl", "claude", "");
        let opened = loomfox_core::Company::open(&company).unwrap();
        let mut run = loomfox_core::dispatch::start(&opened.path, loomfox_core::dispatch::NewRun {
            project: &project,
            task: Some(made.key.clone()),
            worker: Some("fern".into()),
            by: None,
            goal: None,
            channel: None,
            agent: "codex".into(),
            session_id: "fe01".into(),
            session_file: fern.clone(),
        })
        .unwrap();
        run.started = hour_ago.clone();
        loomfox_core::dispatch::save(&run).unwrap();

        // The host answered, and runs neither.
        let ended = reconcile_in(&root, Some(&LiveSet::default()), |_| Liveness::Gone);
        assert_eq!(ended, 2);
        assert_eq!(loomfox_core::dispatch::list(&opened).iter().find(|other| other.n == run.n).unwrap().ended_how.as_deref(), Some("host_lost"));
        for file in [&fern, &mine] {
            assert_eq!(loomfox_core::run_end::exit_line(file).and_then(|(_, how)| how).as_deref(), Some("host_lost"));
        }
        // A second pass has nothing left to end.
        assert_eq!(reconcile_in(&root, Some(&LiveSet::default()), |_| Liveness::Gone), 0);

        let companies = super::load(Some(root.clone()));
        let home = &companies[0].home;
        // Needs you's questions are these runs' (`companies::needs`): none.
        assert!(!home.runs.iter().any(|run| run.needs_you), "{:?}", home.runs.iter().map(|run| &run.state).collect::<Vec<_>>());
        assert_eq!(home.sessions.len(), 2, "both keep their rows until closed");
        // Gone with the host, they wait in place to resume: idle, not interrupted.
        assert!(home.sessions.iter().all(|open| open.state == TaskState::Idle), "{:?}", home.sessions.iter().map(|open| &open.state).collect::<Vec<_>>());
        let row = companies[0].task_rows().find(|row| row.task.as_ref().is_some_and(|task| task.key == made.key)).unwrap();
        assert_eq!(row.task.as_ref().unwrap().status, TaskStatus::Doing, "its task is unchanged");
        // Waiting to resume isn't news: no Interrupted line in the activity log.
        note_states(&companies);
        note_states(&companies);
        let lines = loomfox_core::activity::recent(&company, 20);
        let interrupted = lines.iter().filter(|event| event.verb == loomfox_core::activity::verb::INTERRUPTED).count();
        assert_eq!(interrupted, 0, "{lines:?}");
    }

    /// A task formed from two sessions, by two bots: closing one unlinks only that one, and the
    /// task keeps its status (Review here; Doing with its last one closed lists none).
    #[test]
    fn closing_one_of_a_tasks_sessions_unlinks_only_it_and_keeps_the_status() {
        use loomfox_core::task::{self, NewTask};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune_studio");
        let project_dir = company.join("projects/booking");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::write(project_dir.join("project.toml"), "name = \"Booking\"\n").unwrap();
        let project = loomfox_core::Project::open(project_dir.clone());
        let made = task::create(&project, &NewTask { title: "Captions".into(), ..NewTask::default() }).unwrap();
        let made = task::set_status(&project, &made, TaskStatus::Review).unwrap();
        let now = loomfox_core::time::now_secs();
        let at = |secs: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(now + secs));
        let sessions = project_dir.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let open = |name: &str, fox: &str| {
            let file = sessions.join(name);
            let start = serde_json::json!({"ts": at(1), "event": "start", "agent": "claude", "fox": fox, "project": "booking", "task": made.key});
            let working = serde_json::json!({"ts": at(2), "event": "status", "status": "working"});
            std::fs::write(&file, format!("{start}\n{working}\n")).unwrap();
            file
        };
        let ren = open("2026-12-12-090000-aaa111.jsonl", "ren");
        let fern = open("2026-12-12-090100-bbb222.jsonl", "fern");
        let linked = |companies: &[super::CompanyView]| -> Vec<Option<String>> {
            companies[0].home.sessions.iter().filter(|open| open.of_task("booking", &made.key)).map(|open| open.session.fox.clone()).collect()
        };
        let status = |companies: &[super::CompanyView]| {
            companies[0].task_rows().find_map(|row| row.task.as_ref().filter(|task| task.key == made.key)).unwrap().status
        };
        let both = super::load(Some(root.clone()));
        assert_eq!(linked(&both).len(), 2);
        assert!(both[0].home.sessions.iter().all(|open| matches!(open.state, TaskState::Working { .. })), "each its own state");
        loomfox_core::run_end::end_session(&ren, loomfox_core::run_end::How::Closed);
        let one = super::load(Some(root.clone()));
        assert_eq!(linked(&one), vec![Some("fern".to_string())]);
        assert_eq!(status(&one), TaskStatus::Review);
        // Moved back to Doing, its last session closed: it lists none and stays Doing.
        task::set_status(&project, &task::get(&project, &[], &made.key).unwrap(), TaskStatus::Doing).unwrap();
        loomfox_core::run_end::end_session(&fern, loomfox_core::run_end::How::Closed);
        let none = super::load(Some(root));
        assert!(linked(&none).is_empty());
        assert_eq!(status(&none), TaskStatus::Doing);
    }

    /// Mail typed into a bot's agent after its turn ended begins a turn its hooks don't tell of
    /// yet: its transcript does, so the session's state (Sessions panel, Code mode's rows, the
    /// bot page, Home's "running") says Working from that prompt, as its chat does, until its
    /// agent says that turn ended too.
    #[test]
    fn a_turn_its_transcript_tells_of_works_everywhere_until_its_agent_ends_it() {
        use loomfox_core::task::{self, NewTask};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune_studio");
        let project_dir = company.join("projects/booking");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::write(project_dir.join("project.toml"), "name = \"Booking\"\n").unwrap();
        let project = loomfox_core::Project::open(project_dir.clone());
        let made = task::create(&project, &NewTask { title: "Captions".into(), ..NewTask::default() }).unwrap();
        let made = task::start(&project, &made).unwrap();
        let now = loomfox_core::time::now_secs();
        let secs = |ago: u64| now - ago;
        let at = |ago: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs(ago)));
        let sessions = project_dir.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let file = sessions.join("2026-12-12-090000-aaa111.jsonl");
        let transcript = dir.path().join("transcript.jsonl");
        // Its first turn ended (Stop) 12 minutes ago.
        let start = serde_json::json!({"ts": at(20 * 60), "event": "start", "agent": "claude", "fox": "ren", "project": "booking", "task": made.key});
        let path = serde_json::json!({"ts": at(20 * 60), "event": "transcript", "path": transcript});
        let ready = serde_json::json!({"ts": at(12 * 60), "event": "status", "status": "ready", "detail": "Stop"});
        std::fs::write(&file, format!("{start}\n{path}\n{ready}\n")).unwrap();
        let prompt = |ago: u64, text: &str| serde_json::json!({"type": "user", "timestamp": at(ago), "message": {"role": "user", "content": text}}).to_string();
        let reply = serde_json::json!({"type": "assistant", "timestamp": at(13 * 60), "message": {"role": "assistant", "model": "claude-sonnet-4-5", "content": [
            {"type": "text", "text": "Captions written."}
        ]}});
        let first = format!("{}\n{reply}\n", prompt(20 * 60, "Write the captions"));
        std::fs::write(&transcript, &first).unwrap();
        let states = |companies: &[super::CompanyView]| -> Vec<TaskState> {
            let home = &companies[0].home;
            home.sessions.iter().map(|open| open.state.clone()).chain(home.runs.iter().map(|run| run.state.clone())).collect()
        };
        assert!(states(&super::load(Some(root.clone()))).iter().all(|state| *state == TaskState::Idle), "at its prompt");

        // Mail typed in 10 minutes ago began a turn with a command still running.
        let bash = serde_json::json!({"type": "assistant", "timestamp": at(9 * 60), "message": {"role": "assistant", "model": "claude-sonnet-4-5", "content": [
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "cargo test"}}
        ]}});
        std::fs::write(&transcript, format!("{first}{}\n{bash}\n", prompt(10 * 60, "Mail from Mira: the Korean captions too"))).unwrap();
        let mut working = super::load(Some(root.clone()));
        let want = vec![TaskState::Working { detail: None }; 2];
        assert_eq!(states(&working), want, "the panel's session and Home's run both work");
        assert!(working[0].home.runs[0].running(now), "counted in N running");
        assert_eq!(working[0].home.sessions[0].session.turn_started, Some(secs(10 * 60)), "Working 10m: from the mail, as its chat counts");
        // Read again every second: it stays Working.
        super::rederive(&mut working);
        assert_eq!(states(&working), want);

        // Its agent said that turn ended (Stop): at its prompt again.
        let stop = serde_json::json!({"ts": at(60), "event": "status", "status": "ready", "detail": "Stop"});
        std::fs::write(&file, format!("{start}\n{path}\n{ready}\n{stop}\n")).unwrap();
        assert!(states(&super::load(Some(root))).iter().all(|state| *state == TaskState::Idle), "Stop ends it");
    }
}

#[cfg(test)]
mod portrait_tests {
    use super::{CompanyView, FoxView, changed_portraits, portrait_stamp};
    use loomfox_core::fox::{self, Portrait};
    use loomfox_core::portraits::SAMPLES;

    /// A face saved over the same `portrait.png` (another sample, or a tint) gets
    /// a new stamp, so the cached image of that path is dropped and every face draws it again.
    #[test]
    fn a_new_portrait_changes_its_stamp_and_drops_the_cached_image() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        std::fs::create_dir_all(company.join("foxes/wren")).unwrap();
        let read = |company: &std::path::Path| {
            let path = company.join("foxes/wren/portrait.png");
            let fox = FoxView { id: "wren".into(), portrait_stamp: portrait_stamp(&path), portrait: Some(path), ..FoxView::default() };
            vec![CompanyView { profiles: vec![fox], ..CompanyView::default() }]
        };
        let path = company.join("foxes/wren/portrait.png");
        fox::set_portrait(company, "wren", &Portrait { ext: "png".into(), bytes: SAMPLES[3].to_vec() }).unwrap();
        let first = read(company);
        assert!(first[0].profiles[0].portrait_stamp.is_some());
        assert!(changed_portraits(&first, &read(company)).is_empty(), "read again unchanged: kept in the cache");
        fox::set_portrait(company, "wren", &Portrait { ext: "png".into(), bytes: SAMPLES[4].to_vec() }).unwrap();
        let second = read(company);
        assert_ne!(first[0].profiles[0].portrait_stamp, second[0].profiles[0].portrait_stamp);
        assert_eq!(changed_portraits(&first, &second), vec![path]);
        assert!(changed_portraits(&[], &second).is_empty(), "the first read drops nothing");
    }
}
