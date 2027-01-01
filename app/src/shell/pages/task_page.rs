//! A task's own page, in Companies mode: what it is, where it stands, its chat and runs, what
//! it links to, and a panel of its properties (`]` shows or hides it). Every task id and task
//! row opens it; Back returns to where it was opened from. The layout follows ideas from
//! Paperclip's issue page; none of its code is used.

use std::path::PathBuf;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight, SharedString, Window,
    div, prelude::*, px, relative,
};
use loomfox_core::activity::verb;
use loomfox_core::fox::GOD;
use loomfox_core::task::{self, Message, Task, TaskStatus};
use loomfox_core::usage::Run;

use crate::shell::templates::companies::{Page, dollars, limit_usd, quiet};
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::organisms::home_work::row_state;
use crate::shell::molecules::task_state::{glyph_badge, run_outcome, state_badge};
use loomfox_core::task_state::TaskState;
use crate::i18n::ago;

/// How long ago `then` was, short and translated: "5m", "3h".
fn age(then: u64, now: u64) -> String {
    crate::i18n::age(now.saturating_sub(then))
}
use crate::shell::pages::onboarding::probed;
use crate::shell::Shell;
use crate::shell::molecules::foxes::LinkLook;
use crate::tokens::brand;
use crate::data::{CompanyView, TaskRow, WorktreeRow};
use crate::tokens::icons::{CHEVRON_DOWN, CHEVRON_LEFT, CHEVRON_RIGHT, COPY, ELLIPSIS, PANEL_RIGHT, icon};
use crate::ui::scroll_area::ScrollArea;
use crate::shell::organisms::terminal_view::Launch;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::popover::Side;
use crate::ui::textarea::Textarea;
use crate::shell::organisms::browser::{BrowserView, Driver};
use crate::tabs::OpenTab;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum TaskTab {
    #[default]
    Chat,
    Activity,
    Related,
    /// The worker's browser for this task: its page, its steps and what it waits on.
    Browser,
}

/// The right panel's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum PanelTab {
    #[default]
    Properties,
    Plan,
    Files,
    Tasks,
}

/// A file the task's branch changed: its path, lines added and removed, and its mode change.
pub(in crate::shell) type ChangedFile = (String, usize, usize, Option<loomfox_core::review::ModeChange>);

/// What the page loads off the UI thread when it opens, and again after a change.
pub(in crate::shell) struct TaskPageData {
    pub project_id: String,
    pub task: Task,
    pub chat: Vec<Message>,
    /// Changes to its title and description, oldest first, for "See change".
    pub detail_edits: Vec<task::Edit>,
    pub runs: Vec<Run>,
    /// The company's activity lines about it, oldest first: ratings, retries, restores, detail
    /// changes.
    pub events: Vec<loomfox_core::activity::Event>,
    /// Its sub-tasks' runs, for the total with sub-tasks.
    pub child_runs: Vec<Run>,
    /// Files its branch changed against its base, each with lines added and removed and its
    /// mode change (named beside it); None when that can't be known.
    pub files: Option<Vec<ChangedFile>>,
    /// Files its runs' agents changed, from their transcripts: (path in the worktree, when last,
    /// the bot), newest first.
    pub edits: Vec<(String, u64, Option<String>)>,
    /// Other open tasks whose branches change the same files: (id, branch, shared paths).
    pub overlaps: Vec<(String, String, Vec<String>)>,
    /// Other tasks' messages that name this one: (task id, who, text, ts).
    pub mentions: Vec<(String, String, String, String)>,
    /// Bots' browser steps for it, oldest first: (bot id, step).
    pub steps: Vec<(String, loomfox_core::browser::Step)>,
    /// Its worker's browser rules, for "What it may do here".
    pub rules: Option<loomfox_core::browser::Browser>,
    /// Its worker's settings, for Approver (what it asks you before) and Limit (per task).
    pub bot: Option<loomfox_core::worker::Settings>,
    /// The company the task is in.
    pub company: PathBuf,
    /// Its done report (`loomfox done` keeps it next to the task), when there is one.
    pub report: Option<String>,
    /// Every label the project's tasks use, for Labels' suggestions.
    pub labels: Vec<String>,
    /// How many commits its branch is ahead of its base, when that can be read.
    pub ahead: Option<usize>,
    /// Its repository on GitHub ("owner/repo"), for its pull request's row.
    pub github: Option<String>,
    /// The order its sub-tasks show in, by id ([`task::subtask_order`]).
    pub subtask_order: Vec<String>,
    /// Whether Approve lands it on main, where, and its branch's head as read now: what an
    /// approval from this page is bound to ([`loomfox_core::land::seen`]).
    pub seen: loomfox_core::land::Seen,
}

impl TaskPageData {
    /// What a session's conversation is drawn from: its task, the chat lines that belong to it,
    /// its runs and its task's activity lines. The rest (links, files, sub-tasks) stays the
    /// page's own.
    pub(in crate::shell) fn of_session(project_id: String, task: Task, chat: Vec<Message>, runs: Vec<Run>, events: Vec<loomfox_core::activity::Event>, company: PathBuf) -> Self {
        Self {
            project_id,
            task,
            chat,
            detail_edits: Vec::new(),
            runs,
            events,
            child_runs: Vec::new(),
            files: None,
            edits: Vec::new(),
            overlaps: Vec::new(),
            mentions: Vec::new(),
            steps: Vec::new(),
            rules: None,
            bot: None,
            company,
            report: None,
            labels: Vec::new(),
            ahead: None,
            github: None,
            subtask_order: Vec::new(),
            seen: loomfox_core::land::Seen::default(),
        }
    }
}

pub(in crate::shell) struct TaskPageUi {
    /// The task shown: its project's id and its key there.
    pub target: Option<(String, String)>,
    /// Where Back goes.
    pub back: Page,
    pub data: Option<TaskPageData>,
    pub loading: bool,
    pub tab: TaskTab,
    /// In a column too narrow for the panel beside the chat, the panel shows over the chat
    /// while this is on (the header's panel button, ]). Wide, the saved view decides.
    pub panel_over: bool,
    /// The width of the chat and panel's row, as last laid out (0 before the first frame).
    pub body_w: std::rc::Rc<std::cell::Cell<f32>>,
    pub panel_tab: PanelTab,
    pub menu: bool,
    pub status_menu: bool,
    pub assignee_menu: bool,
    pub reviewer_menu: bool,
    pub goal_menu: bool,
    pub agent_menu: bool,
    /// Labels' add box, being typed: Enter adds what it holds, a suggestion adds that one.
    pub label_add: Option<(Entity<TextInput>, gpui::Subscription)>,
    /// Waiting on's add box: it filters the tasks it may wait on; Enter adds the first.
    pub dep_add: Option<(Entity<TextInput>, gpui::Subscription)>,
    /// Archive refused for these uncommitted files, until Archive anyway.
    pub archive_dirty: Option<Vec<String>>,
    pub archiving: bool,
    /// Start was pressed on this To do task and its run is being started.
    pub starting: bool,
    /// Approve was pressed in a project that lands on main: it is merging and pushing.
    pub landing: bool,
    pub reply_to_menu: bool,
    /// The + menu of the chat box is open.
    pub attach_menu: bool,
    /// Who a reply goes to; None: the task's worker.
    pub reply_to: Option<String>,
    pub history: usize,
    pub reply: Entity<TextInput>,
    /// Files held in the chat box (picked, dropped or pasted), sent with the next message.
    pub files: Vec<PathBuf>,
    /// The sub-tasks section's state (adding, menus, hover).
    pub subs: crate::shell::organisms::subtasks::SubtasksUi,
    /// The panel's left edge: drag to resize, double-click to reset.
    pub edge: Entity<crate::shell::molecules::panel_resize::PanelEdge>,
    /// Mark waiting on…: what it waits on you for, being typed.
    pub block: Option<Entity<TextInput>>,
    pub notice: Option<String>,
    /// The message you last sent from the chat, while the line under the composer tells of it.
    pub sent: Option<TaskSent>,
    /// Your messages on their way to a task's chat, shown in it until it holds them.
    pub pending: Vec<PendingReply>,
    pub next_pending: u64,
    pub focus: FocusHandle,
    /// The session shown in the chat part; None: the assignee's chat.
    pub session: Option<crate::shell::organisms::ai::task_sessions::SessionKey>,
    /// The open session's conversation, as read for it.
    pub session_data: Option<TaskPageData>,
    /// The model the open session last ran with, when its trace says (Claude Code's transcript,
    /// Codex's rollout).
    pub session_ran: Option<String>,
    /// The model and effort picked in each session's composer, by session: a session runs on its
    /// own agent, never the bot's DM or task-chat choice.
    pub session_picks: std::collections::HashMap<String, crate::shell::organisms::dm_model::Pick>,
    /// The other sessions' drafts (box and held files), by session: the shown one's is `reply`.
    pub drafts: std::collections::HashMap<String, (Entity<TextInput>, Vec<PathBuf>)>,
    /// The page's scroll per task and session: a task opens at its brief, and one you come
    /// back to opens where you left it.
    pub scrolls: std::cell::RefCell<std::collections::HashMap<String, TaskScroll>>,
    /// The brief's title block's height as last laid out: past it, the header condenses.
    pub title_h: std::rc::Rc<std::cell::Cell<f32>>,
    /// The sub-tasks' add row was open at the last frame; its opening scrolls it into view.
    pub sub_add_open: std::rc::Rc<std::cell::Cell<bool>>,
}

/// One task (and session)'s scroll: its handle, and its rows as last drawn.
#[derive(Clone, Default)]
pub(in crate::shell) struct TaskScroll {
    pub handle: gpui::ScrollHandle,
    pub rows: u64,
    /// Stuck to the bottom: only your scrolling up lets go (`chat_scroll::sticks`).
    pub pinned: bool,
    /// How far down it was last frame.
    pub last: f32,
}

impl TaskPageUi {
    pub fn new(cx: &mut gpui::App) -> Self {
        Self {
            target: None,
            back: Page::Home,
            data: None,
            loading: false,
            tab: TaskTab::Chat,
            panel_over: false,
            body_w: Default::default(),
            panel_tab: PanelTab::Properties,
            menu: false,
            status_menu: false,
            assignee_menu: false,
            reviewer_menu: false,
            goal_menu: false,
            agent_menu: false,
            label_add: None,
            dep_add: None,
            archive_dirty: None,
            archiving: false,
            starting: false,
            landing: false,
            reply_to_menu: false,
            attach_menu: false,
            reply_to: None,
            history: 0,
            reply: cx.new(|cx| Textarea::new(cx).bare().placeholder(reply_placeholder(None, "", false))),
            subs: Default::default(),
            edge: cx.new(crate::shell::molecules::panel_resize::PanelEdge::new),
            block: None,
            notice: None,
            sent: None,
            pending: Vec::new(),
            next_pending: 0,
            files: Vec::new(),
            focus: cx.focus_handle(),
            session: None,
            session_data: None,
            session_ran: None,
            session_picks: Default::default(),
            drafts: Default::default(),
            scrolls: Default::default(),
            title_h: Default::default(),
            sub_add_open: Default::default(),
        }
    }
}

/// How many tasks "Same goal" lists before "+N more".
const SAME_GOAL_SHOWN: usize = 5;
/// The Runs card's columns: its number, its badge (at least; a wider one takes room from
/// the title), runtime, cost, and Stop or the row's chevron.
const RUN_NO_W: f32 = 48.0;
const RUN_STATUS_W: f32 = 132.0;
const RUN_TIME_W: f32 = 64.0;
const RUN_COST_W: f32 = 56.0;
const RUN_END_W: f32 = 56.0;
/// The panel's width beside the chat.
const PANEL_W: f32 = 320.0;
/// The narrowest the chat gets beside the panel; narrower, the panel shows over the chat.
const CHAT_MIN_W: f32 = 340.0;
/// The words for showing or hiding the panel, on its header button and in ⋯.
fn panel_words(shown: bool) -> String {
    if shown { t!("task.hide_details").into_owned() } else { t!("task.show_details").into_owned() }
}

/// The header's panel button: the panel glyph, lit while the panel shows, with its tooltip.
fn panel_toggle(shown: bool, on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static) -> AnyElement {
    let button = crate::shell::organisms::ai::trace::icon_button("tp-panel-toggle".into(), PANEL_RIGHT, shown).on_click(on_click);
    let tip = SharedString::from(format!("{}  ]", panel_words(shown)));
    probed("tp-panel-toggle", crate::ui::tooltip::Tooltip::new("tp-panel-toggle-tip", tip).trigger(button))
}

/// The page's width under which the header's Notify button shows only its bell.
const HEADER_WORDS_W: f32 = 820.0;
/// The narrowest a banner's words get before its buttons wrap under them.
const BANNER_WORDS_MIN: f32 = 200.0;
/// The narrowest the composer's who-answers chip gets: its face (the reassign menu).
const WHO_MIN_W: f32 = 30.0;

/// A banner's line (mark, words, buttons): in a narrow column its buttons wrap under the words
/// instead of squeezing them to one letter a line.
fn banner_line(line: gpui::Div) -> gpui::Div {
    line.flex().flex_wrap().items_center().gap_3()
}

/// A banner's words: they take the room its buttons leave, and no less than BANNER_WORDS_MIN.
fn banner_words(words: gpui::Div) -> gpui::Div {
    words.flex_1().min_w(px(BANNER_WORDS_MIN))
}

/// The shown task's state for its badge: its row's (see `home_work::task_state`), else what its
/// status says when the company's rows don't have it (yet).
fn shown_state(company: &CompanyView, row: Option<(&WorktreeRow, &TaskRow)>, status: TaskStatus, now: u64) -> TaskState {
    row.and_then(|(row, _)| crate::shell::organisms::home_work::state_of_row(company, row, now))
        .unwrap_or_else(|| loomfox_core::task_state::for_task(status, &[], &Default::default(), 0, 0, now))
}

/// What the task page shows of its live session beside the badge, read from the same state:
/// the "Waiting on you" banner only for a question in a session that still runs, the "Working
/// for" card only while it works, and neither once it has stopped, failed or gone quiet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum LiveShown {
    Question,
    Working,
    Neither,
}

/// Whether a bot's run waits on a command request in Needs you, not on a question of its own:
/// its session says so, and a pending request of its bot from that very session is there.
pub(in crate::shell) fn waits_on_command(company: &CompanyView, run: &crate::data::RunView) -> bool {
    run.needs_you
        && run.detail.as_deref().is_some_and(loomfox_core::approval::command::is_waiting_detail)
        && run.fox.as_deref().is_some_and(|fox| {
            loomfox_core::approval::command::waiting_for(&company.home.approvals, fox, &run.file, loomfox_core::time::now_secs()).is_some()
        })
}

pub(in crate::shell) fn live_shown(state: &TaskState) -> LiveShown {
    match state {
        TaskState::NeedsYou { .. } => LiveShown::Question,
        TaskState::Working { .. } | TaskState::Monitoring { .. } => LiveShown::Working,
        _ => LiveShown::Neither,
    }
}

/// "4m 12s", "1h 5m"; "—" for nothing.
fn duration(secs: u64) -> String {
    match secs {
        0 => "—".into(),
        1..60 => t!("task.dur_s", s = secs).into_owned(),
        60..3600 => t!("task.dur_ms", m = secs / 60, s = format!("{:02}", secs % 60)).into_owned(),
        _ => t!("task.dur_hm", h = secs / 3600, m = secs % 3600 / 60).into_owned(),
    }
}

/// "118k", "950".
pub(in crate::shell) fn tokens(n: u64) -> String {
    if n >= 1000 { format!("{}k", (n + 500) / 1000) } else { n.to_string() }
}

/// Lines added and removed in one file's unified diff.
pub(in crate::shell) fn line_counts(diff: &str) -> (usize, usize) {
    let mut added = 0;
    let mut removed = 0;
    let mut hunks = false;
    for line in diff.lines() {
        if line.starts_with("@@") {
            hunks = true;
        } else if hunks && line.starts_with('+') {
            added += 1;
        } else if hunks && line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

/// The reply box's placeholder: asking for changes is just chatting, so while the task is in
/// review it reads "Ask Nadia for changes…", otherwise "Message Nadia about OPN-2"; with no bot
/// on it, an @mention prompt.
fn reply_placeholder(to: Option<&str>, id: &str, review: bool) -> String {
    match to {
        Some(name) if review => t!("task.ask_changes", name = name).into_owned(),
        Some(name) => t!("task.message_about", name = name, id = id).into_owned(),
        None => t!("task.reply_or_mention").into_owned(),
    }
}

/// How a message in the task's chat reaches the bot it goes to, as far as the page can tell
/// before it is sent (`loomfox_core::decided::task_message` does the rest).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reaches {
    /// Nothing of the bot's runs: one is woken with it.
    Wakes,
    /// A run of the bot is mid-turn on this task: it stops and answers it.
    AnswersNow,
    /// The same, by an agent that can't be stopped: it reads it when that turn ends.
    AtTurnEnd,
    /// Its run asks you something, which is never typed over: it reads it after your answer.
    AfterAnswer,
    /// The bot is paused: nothing starts until it is resumed.
    Paused,
    /// The task is To do: nothing starts until you press Start; its run gets the message.
    AtStart,
}

/// The line beside the reply's recipient: what sending does, truthfully.
fn reply_hint(on_you: bool, reassigning: bool, to: Option<&str>, reaches: Reaches) -> String {
    match (on_you, reassigning, to) {
        (true, _, _) => t!("task.reply_unblocks").into_owned(),
        (false, true, _) => t!("task.sending_gives").into_owned(),
        (false, false, Some(name)) => match reaches {
            Reaches::Wakes => t!("task.is_woken", name = name).into_owned(),
            Reaches::AnswersNow => t!("task.answers_now", name = name).into_owned(),
            Reaches::AfterAnswer => t!("task.after_answer", name = name).into_owned(),
            Reaches::AtTurnEnd => t!("task.reads_turn_end", name = name).into_owned(),
            Reaches::Paused => t!("task.is_paused", name = name).into_owned(),
            Reaches::AtStart => t!("task.gets_at_start", name = name).into_owned(),
        },
        (false, false, None) => t!("task.nobody_has").into_owned(),
    }
}

/// Your message on its way to a task's chat: shown there at once, dimmed, until the chat
/// holds it; or, when it couldn't be written, with why and a Retry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct PendingReply {
    pub id: u64,
    /// The company's folder (in its globe), then the task's project id and key: all three
    /// name the task, whichever company or globe is shown later.
    pub company: PathBuf,
    pub project: String,
    pub task: String,
    /// What you typed, and the files held with it: sent again as they were by Retry.
    pub text: String,
    pub files: Vec<PathBuf>,
    pub to: Option<String>,
    /// How many of your messages in the chat said what was written, just before it was: one
    /// more means it is there (set once it is written).
    pub before: usize,
    pub state: PendingState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum PendingState {
    /// Being written.
    Sending,
    /// Written, as this text (with its files' names): waiting for the chat to be read back.
    Sent(String),
    /// Not written, and why.
    Failed(String),
}

/// How many of your messages in `chat` say `text`.
pub(in crate::shell) fn yours_saying(chat: &[task::Message], text: &str) -> usize {
    chat.iter().filter(|message| message.by == GOD && message.text.trim() == text.trim()).count()
}

/// Drops the pending messages of task (`project`, `key`) in `company` that `chat` now holds. A
/// failed one stays, with why, until it is sent again; one still being written stays.
pub(in crate::shell) fn reconcile_pending(pending: &mut Vec<PendingReply>, company: &std::path::Path, project: &str, key: &str, chat: &[task::Message]) {
    pending.retain(|each| {
        if each.company != company || each.project != project || each.task != key {
            return true;
        }
        match &each.state {
            PendingState::Sent(text) => yours_saying(chat, text) <= each.before,
            _ => true,
        }
    });
}

/// A message you sent from the task's chat, for the line under the composer: who it went to,
/// when, and how it reached them (None while Loomfox is still reaching them).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct TaskSent {
    /// The task's key.
    pub task: String,
    pub fox: String,
    pub at: u64,
    /// The composer line for how it reached the bot (None while Loomfox is still reaching them).
    pub reached: Option<String>,
    /// How it reached them, for the row under your message.
    pub kind: Option<crate::host::decided::Reached>,
}

/// Where a message you sent stands with the task's bot, for the row under it. Taken from the
/// bot's own signals: a prompt submitted in its session after the send (`turn_started`), or the
/// run woken with it starting. Never from the mail being written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Delivery {
    /// Loomfox is still reaching the bot, or the bot hasn't shown it got the message.
    Sending,
    /// Its session is mid-turn: it reads the message when that turn ends.
    Queued,
    /// Its session is at its prompt with something you typed there and haven't sent.
    AfterDraft,
    /// Its session asks you something: it reads the message after your answer.
    AfterAnswer,
    /// Its session took the message in; no step yet.
    Received,
    /// Its session works on it since `since`.
    Working { file: std::path::PathBuf, since: u64 },
    /// Nothing started, and why.
    Held(String),
    /// The bot's answer is in the chat.
    Answered,
}

pub(in crate::shell) fn delivery(sent: &TaskSent, chat: &[Message], runs: &[Run]) -> Delivery {
    use crate::host::decided::Reached;
    let answered = |from: u64| chat.iter().any(|message| message.by == sent.fox && loomfox_core::time::parse_rfc3339(&message.ts).is_some_and(|at| at >= from));
    if let Some(Reached::Waits(why)) = &sent.kind {
        return if answered(sent.at) { Delivery::Answered } else { Delivery::Held(why.clone()) };
    }
    // Its run since the message: the one woken with it, or the live one it was given to.
    let run = runs
        .iter()
        .map(|run| &run.session)
        .filter(|session| session.fox.as_deref() == Some(sent.fox.as_str()) && !session.exited && session.last + 2 >= sent.at)
        .max_by_key(|session| session.started);
    // What a turn from before your message still says isn't its answer.
    let earlier = run.is_some_and(|session| session.turn_started.is_some_and(|at| at < sent.at)) && !matches!(sent.kind, Some(Reached::Woken(_)));
    if !earlier && answered(run.and_then(|session| session.turn_started).unwrap_or(sent.at).max(sent.at)) {
        return Delivery::Answered;
    }
    let confirmed = run.filter(|session| session.turn_started.is_some_and(|at| at >= sent.at) || (matches!(sent.kind, Some(Reached::Woken(_))) && session.started >= sent.at));
    match (confirmed, run) {
        (Some(session), _) if session.status.as_deref() == Some("working") => {
            Delivery::Working { file: session.file.clone(), since: session.turn_started.unwrap_or(session.started).max(sent.at) }
        },
        (Some(_), _) => Delivery::Received,
        (None, Some(_)) if matches!(sent.kind, Some(Reached::AtTurnEnd)) => Delivery::Queued,
        (None, Some(_)) if matches!(sent.kind, Some(Reached::AfterDraft)) => Delivery::AfterDraft,
        (None, Some(_)) if matches!(sent.kind, Some(Reached::Asks)) => Delivery::AfterAnswer,
        _ => Delivery::Sending,
    }
}

/// Why Start on a task's page may not start `task` as re-read: it is no longer To do, it went to
/// another bot than `fox`, or its title or description isn't `shown` (what the page showed when
/// you pressed). The page then reloads with the live task and waits for another press.
fn start_refusal(task: &Task, shown: &(String, String), fox: &str) -> Option<String> {
    if task.status != TaskStatus::Todo {
        return Some(t!("chat.gone").into_owned());
    }
    if task.fox.as_deref() != Some(fox) {
        return Some(t!("chat.reassigned").into_owned());
    }
    ((task.title.trim(), task.body.trim()) != (shown.0.trim(), shown.1.trim())).then(|| t!("chat.changed").into_owned())
}

/// The key a task's own chat box is kept under while another task is shown (its sessions' boxes
/// are kept by [`SessionKey::slot`](crate::shell::organisms::ai::task_sessions::SessionKey::slot)).
fn main_draft(project: &str, key: &str) -> String {
    format!("{project}/{key}")
}

/// Whether the line under the chat about a start or a message ([`task_reached_words`]) is over:
/// the task moved on from `was` to review, done or discarded.
pub(in crate::shell) fn stale_notice(was: Option<TaskStatus>, now: TaskStatus) -> bool {
    was.is_some_and(|was| was != now) && matches!(now, TaskStatus::Review | TaskStatus::Done | TaskStatus::Discarded)
}

/// How a task-chat message reached its bot, in one line: what happened, or exactly why nothing
/// started and what to do.
fn task_reached_words(name: &str, reached: &crate::host::decided::Reached) -> String {
    use crate::host::decided::Reached;
    match reached {
        Reached::Typed => t!("task.typed_into", name = name).into_owned(),
        Reached::Asks => t!("task.after_answer", name = name).into_owned(),
        Reached::AtTurnEnd => t!("task.gets_turn_end", name = name).into_owned(),
        Reached::AfterDraft => t!("task.gets_after_draft", name = name).into_owned(),
        Reached::Woken(_) => t!("task.was_woken", name = name).into_owned(),
        // The start's own words name the bot and the way out ("Mira waits for you to allow its
        // folder in Needs you.").
        Reached::Waits(why) if why.starts_with(name) => why.trim_end_matches('.').to_string(),
        Reached::Waits(why) => t!("task.not_woken", name = name, why = why.trim_end_matches('.')).into_owned(),
    }
}

/// Copies `held` into the task's files folder (named so a message can name them) and gives the
/// message with their names after what was typed, and their saved paths.
pub(in crate::shell) fn save_attachments(project: &loomfox_core::Project, task: &Task, typed: &str, held: &[PathBuf]) -> Result<(String, Vec<PathBuf>), String> {
    if held.is_empty() {
        return Ok((typed.to_string(), Vec::new()));
    }
    let dir = task::files_dir(project, task);
    let names = crate::shell::molecules::attachments::attach_into(&dir, held)?;
    let gap = if typed.is_empty() { "" } else { "\n" };
    let paths = names.iter().map(|name| dir.join(name)).collect();
    Ok((format!("{typed}{gap}{}", names.join(" ")), paths))
}

/// `text` for a session that has no other way to learn where attachments are: with their paths.
fn with_paths(text: &str, paths: &[PathBuf]) -> String {
    if paths.is_empty() {
        return text.to_string();
    }
    format!("{text}\n(Attached: {})", paths.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(", "))
}

/// Whether `run`, read again as `now` (its state, and whether it waits on you), still waits on
/// you with the same plain question it asked when it was seen: only then is an answer typed in.
pub(in crate::shell) fn still_asking(seen: &TaskState, now: Option<(TaskState, bool)>) -> bool {
    let question = |state: &TaskState| match state {
        TaskState::NeedsYou { question, .. } => Some(question.clone()),
        _ => None,
    };
    let Some((state, needs_you)) = now else { return false };
    let (Some(seen), Some(asked)) = (question(seen), question(&state)) else { return false };
    needs_you && seen == asked && may_type_answer(&asked)
}

/// Whether a question a session waits on may get your chat message typed in as its answer: a
/// plain question, never a permission, trust or choice prompt (typing there would answer it).
fn may_type_answer(question: &str) -> bool {
    let lower = question.to_lowercase();
    !question.trim().is_empty()
        && !crate::host::wake::is_asking(question)
        && !loomfox_core::approval::command::is_waiting_detail(question)
        && !["permission", "trust", "allow", "approve"].iter().any(|word| lower.contains(word))
}

/// A bordered card for a list on the page (Runs, History, Related's lists).
fn section_card(theme: &Theme) -> gpui::Div {
    div().flex().flex_col().rounded(px(12.0)).border_1().border_color(theme.border).bg(brand::panel_raised())
}

/// A card's header row: its title, then a count in quiet mono ("Runs 3").
fn card_head(title: &str, count: Option<String>, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px(px(14.0))
        .py(px(10.0))
        .border_color(theme.border)
        .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
        .children(count.map(|count| div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(gpui::rgb(0x6f6e72)).child(count)))
}

/// The panel's This task line after the dollars: "· 3 runs · 11m" (no time before a run).
/// What the page re-reads while it is shown (see [`Shell::refresh_task_chat`]).
struct LiveRead {
    task: Task,
    chat: Vec<Message>,
    edits: Vec<task::Edit>,
    runs: Vec<Run>,
    events: Vec<loomfox_core::activity::Event>,
    target: (String, String),
}

/// The task as its file now has it, with its chat, its detail changes and its runs. A task that
/// can't be read for a moment (mid-write elsewhere) keeps what is shown.
/// The company's activity lines about `task` (by its id, else its key), oldest first.
fn task_events(company: &std::path::Path, task: &Task) -> Vec<loomfox_core::activity::Event> {
    let id = task.id.clone().unwrap_or_else(|| task.key.clone());
    let mut events: Vec<loomfox_core::activity::Event> =
        loomfox_core::activity::recent(company, usize::MAX).into_iter().filter(|event| event.task.as_deref() == Some(id.as_str())).collect();
    events.reverse();
    events
}

fn read_live(
    project_path: &std::path::Path,
    company_path: &std::path::Path,
    foxes: &[String],
    shown: &Task,
    project_id: &str,
    key: &str,
) -> LiveRead {
    let project = loomfox_core::Project::open(project_path.to_path_buf());
    LiveRead {
        task: task::get(&project, foxes, key).unwrap_or_else(|_| shown.clone()),
        chat: task::chat(&project, shown),
        edits: task::edits(&project, shown),
        runs: loomfox_core::usage::task_runs(company_path, project_id, key),
        events: task_events(company_path, shown),
        target: (project_id.to_string(), key.to_string()),
    }
}

fn spend_line(runs: usize, runtime: u64) -> String {
    let runs = crate::i18n::count(runs, "task.runs");
    if runtime == 0 { format!("· {runs}") } else { format!("· {runs} · {}", duration(runtime)) }
}

/// A property's empty value ("None", "Nothing"), quieter than a set one.
fn quiet_value(text: impl Into<SharedString>) -> AnyElement {
    div().text_color(gpui::rgb(0x6f6e72)).child(text.into()).into_any_element()
}

/// An outlined pill button, as the boards draw secondary actions ("+ Sub-task", "Properties").
pub(in crate::shell) fn ghost_pill(theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(11.0))
        .py(px(4.0))
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .whitespace_nowrap()
}

/// Whether `session` handed its task in: its bot moved the task to review (or done) while it ran,
/// and its turn ended cleanly after (its last word isn't working, asking or failed). Such a run
/// is Done, not Stopped, whatever happened to its program after (closed, or lost with the host
/// at its prompt and resumed). `events`: the task's activity.
fn handed_in(session: &loomfox_core::usage::Session, events: &[&loomfox_core::activity::Event]) -> bool {
    let clean = !matches!(session.status.as_deref(), Some("failed" | "working" | "needs_you")) && session.exit_code.is_none_or(|code| code == 0);
    let by_bot = |event: &&&loomfox_core::activity::Event| event.by != GOD && matches!(event.verb.as_str(), verb::REVIEW | verb::DONE);
    clean
        && session.fox.is_some()
        && events.iter().filter(by_bot).any(|event| {
            loomfox_core::time::parse_rfc3339(&event.ts)
                .is_some_and(|at| session.started <= at && at <= session.last + loomfox_core::run_end::SPAWN_GRACE)
        })
}

/// What the banner says when the task's run ended without finishing it: its title and the line
/// under it. None for any state the badge alone tells (a question has its own banner).
fn ended_words(state: &TaskState, worker: &str, now: u64) -> Option<(String, String)> {
    Some(match state {
        TaskState::StoppedNoReport { last_message, .. } => (
            t!("task.stopped_title").into_owned(),
            match last_message.as_deref().map(str::trim).filter(|said| !said.is_empty()) {
                Some(said) => t!(
                    "task.stopped_said",
                    worker = worker,
                    said = crate::shell::organisms::markdown::clip(&crate::shell::organisms::markdown::plain_line(said), 240)
                )
                .into_owned(),
                None => t!("task.stopped_none", worker = worker).into_owned(),
            },
        ),
        TaskState::Interrupted { since } => (
            t!("task.interrupted_title").into_owned(),
            t!("task.interrupted", worker = worker, ago = ago(*since, now)).into_owned(),
        ),
        TaskState::Failed { why, .. } => (t!("task.failed_title").into_owned(), t!("task.failed", worker = worker, why = why).into_owned()),
        _ => return None,
    })
}

/// A button on the ended-run banner: the first is the chalk pill, the rest outlined.
fn banner_button(
    id: &'static str,
    label: impl Into<SharedString>,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    if primary {
        probed(id, crate::shell::pages::onboarding::pill_button(id, label.into().to_string(), false, on_click).flex_none().whitespace_nowrap())
    } else {
        probed(id, Button::new(id, label).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(on_click))
    }
}

/// The Properties status picker's move: to `status` as it stands, from any status (Done
/// included), logged with that status's verb, as yours: you pressed it here.
pub(in crate::shell) fn move_to(project: &loomfox_core::Project, task: &Task, status: TaskStatus) -> Result<Task, String> {
    task::set_status_as(project, task, status, GOD, None)
}

/// Approve: the task moves to Done as it stands, which logs "done" as `loomfox task move <task>
/// done` does. Nothing is merged or removed (Code's Merge does that), unless the project lands
/// approved work on main ([`loomfox_core::land::approve`]).
/// `seen` is what the page showed (whether it lands, where, the commit reviewed); approving
/// is refused when that no longer holds.
pub(in crate::shell) fn approve(project: &loomfox_core::Project, task: &Task, seen: &loomfox_core::land::Seen) -> Result<Task, String> {
    loomfox_core::land::approve(project, task, seen)
}

/// Whether `text` names `id` as a whole word.
pub(in crate::shell) fn mentions(text: &str, id: &str) -> bool {
    text.match_indices(id).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + id.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-')
            && !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// The task as markdown, for Copy as markdown.
pub(in crate::shell) fn as_markdown(task: &Task) -> String {
    let id = task.id.clone().unwrap_or_else(|| task.key.clone());
    let mut out = format!("# {id} {}\n\nStatus: {}\n", task.title, task.status.as_str());
    if let Some(fox) = &task.fox {
        out.push_str(&format!("Assigned to: {fox}\n"));
    }
    if let Some(branch) = &task.branch {
        out.push_str(&format!("Branch: {branch}\n"));
    }
    if !task.body.trim().is_empty() {
        out.push_str(&format!("\n{}\n", task.body.trim()));
    }
    out
}

/// A change the properties panel makes, each through its core setter.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) enum PanelEdit {
    /// A bot id, GOD for you, or nobody.
    Reviewer(Option<String>),
    Goal(Option<u32>),
    Labels(Vec<String>),
    Deps(Vec<String>),
    /// An agent id, or None for its bot's own.
    Agent(Option<String>),
}

pub(in crate::shell) fn apply_edit(project: &loomfox_core::Project, task: &Task, edit: PanelEdit) -> Result<Task, String> {
    match edit {
        PanelEdit::Reviewer(who) => task::set_reviewer(project, task, who.as_deref()),
        PanelEdit::Goal(goal) => task::set_goal(project, task, goal),
        PanelEdit::Labels(labels) => task::set_labels(project, task, &labels),
        PanelEdit::Deps(deps) => task::set_deps(project, task, &deps),
        PanelEdit::Agent(agent) => task::set_agent(project, task, agent.as_deref()),
    }
}

/// `list` with `item` added at the end (once, ignoring case) or taken out.
pub(in crate::shell) fn toggled(list: &[String], item: &str, add: bool) -> Vec<String> {
    let item = item.trim();
    let mut out: Vec<String> = list.iter().filter(|other| !other.eq_ignore_ascii_case(item)).cloned().collect();
    if add && !item.is_empty() {
        out.push(item.to_string());
    }
    out
}

/// Labels to suggest while `query` is typed: ones the project uses that the task hasn't,
/// containing it.
pub(in crate::shell) fn label_suggestions(known: &[String], current: &[String], query: &str) -> Vec<String> {
    let query = query.trim().to_lowercase();
    known
        .iter()
        .filter(|label| !current.iter().any(|have| have.eq_ignore_ascii_case(label)))
        .filter(|label| query.is_empty() || label.to_lowercase().contains(&query))
        .cloned()
        .collect()
}

/// A task as Waiting on's picker sees it: its short id, title, what it waits on and its parent.
pub(in crate::shell) struct DepNode<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub deps: &'a [String],
    pub parent: Option<&'a str>,
}

/// Whether `from` waits on `target`, through any chain of dependencies.
fn waits_on(nodes: &[DepNode], from: &str, target: &str) -> bool {
    let mut seen: Vec<&str> = Vec::new();
    let mut stack = vec![from];
    while let Some(at) = stack.pop() {
        if at.eq_ignore_ascii_case(target) {
            return true;
        }
        if seen.contains(&at) {
            continue;
        }
        seen.push(at);
        if let Some(node) = nodes.iter().find(|node| node.id.eq_ignore_ascii_case(at)) {
            stack.extend(node.deps.iter().map(String::as_str));
        }
    }
    false
}

/// The tasks `id` may wait on, matching `query` (id or title): not itself, not one it waits on
/// already, not one that waits on it (that would be a cycle), and not its parents (a parent
/// waits on its sub-tasks).
pub(in crate::shell) fn dep_candidates(nodes: &[DepNode], id: &str, current: &[String], query: &str) -> Vec<(String, String)> {
    let mut ancestors: Vec<&str> = Vec::new();
    let mut at = nodes.iter().find(|node| node.id == id).and_then(|node| node.parent);
    while let Some(parent) = at.filter(|parent| !ancestors.contains(parent)) {
        ancestors.push(parent);
        at = nodes.iter().find(|node| node.id == parent).and_then(|node| node.parent);
    }
    let query = query.trim().to_lowercase();
    nodes
        .iter()
        .filter(|node| node.id != id && !current.iter().any(|dep| dep.eq_ignore_ascii_case(node.id)))
        .filter(|node| !ancestors.contains(&node.id) && !waits_on(nodes, node.id, id))
        .filter(|node| query.is_empty() || node.id.to_lowercase().contains(&query) || node.title.to_lowercase().contains(&query))
        .map(|node| (node.id.to_string(), node.title.to_string()))
        .collect()
}

/// How many suggestions an add box lists under it.
const SUGGESTIONS_SHOWN: usize = 6;

impl Shell {
    /// Opens task `key` of project `project` on its page, remembering where Back goes.
    pub(in crate::shell) fn open_task_page(&mut self, project: &str, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.co.page != Page::Task {
            self.tp.back = self.co.page.clone();
        }
        let same = self.tp.target.as_ref().is_some_and(|(p, k)| p == project && k == key);
        // The task on screen opened again while you type in it (its reply box, an add row):
        // the keys stay there, never on the page, whose single-key shortcuts would take them.
        let typing_here = same && self.co.page == Page::Task && !self.tp.focus.is_focused(window) && self.tp.focus.contains_focused(window, cx);
        let was = self.tp.target.replace((project.to_string(), key.to_string()));
        if !same {
            // Another task opens on its assignee's chat; the session's draft stays with it.
            if self.tp.session.is_some() {
                self.open_task_session(None, window, cx);
            }
            // Each task keeps its own draft: what you typed on one never shows on the next.
            let (input, files) = self.tp.drafts.remove(&main_draft(project, key)).unwrap_or_else(|| (crate::shell::organisms::ai::task_sessions::new_reply_box(cx), Vec::new()));
            let old_input = std::mem::replace(&mut self.tp.reply, input);
            let old_files = std::mem::replace(&mut self.tp.files, files);
            if let Some((old_project, old_key)) = was {
                self.tp.drafts.insert(main_draft(&old_project, &old_key), (old_input, old_files));
            }
            self.tp.data = None;
            self.tp.tab = TaskTab::Chat;
            self.tp.subs = Default::default();
            self.tp.reply_to = None;
            self.tp.notice = None;
            self.tp.label_add = None;
            self.tp.dep_add = None;
            self.tp.archive_dirty = None;
        }
        self.co.page = Page::Task;
        self.co.error = None;
        if !same {
            // A task opens on its chat with the box taking the keys: what you type goes there,
            // never to the page's single-key shortcuts (S, ]), which wait for a click on the page.
            let handle = self.tp.reply.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        } else if !typing_here {
            window.focus(&self.tp.focus, cx);
        }
        self.load_task_page(cx);
        cx.notify();
    }

    /// Opens the task whose folder is `path` on its page; a row with no task opens its project's page.
    pub(in crate::shell) fn open_task_at(&mut self, path: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.current_company().and_then(|company| {
            let row = company.task_rows().find(|row| row.path == path)?;
            Some((company.projects.get(row.project)?.id.clone(), row.task.as_ref()?.key.clone()))
        });
        match found {
            Some((project, key)) => self.open_task_page(&project, &key, window, cx),
            None => self.open_row_page(path, window, cx),
        }
    }

    /// The Companies page of the row whose folder is `path`: its task's page, or its project's
    /// page for a row with no task. Never changes the mode: the folder itself is in Code.
    pub(in crate::shell) fn open_row_page(&mut self, path: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.current_company().and_then(|company| {
            let row = company.task_rows().find(|row| row.path == path)?;
            let project = company.projects.get(row.project)?.id.clone();
            Some((project, row.task.as_ref().map(|task| task.key.clone())))
        });
        match found {
            Some((project, Some(key))) => self.open_task_page(&project, &key, window, cx),
            Some((project, None)) => self.open_project_page(&project, cx),
            None => {},
        }
    }

    /// Back: the page the task was opened from.
    pub(in crate::shell) fn task_page_back(&mut self, cx: &mut Context<Self>) {
        let back = std::mem::take(&mut self.tp.back);
        self.go(if back == Page::Task { Page::Home } else { back }, cx);
    }

    /// Reads the task, its chat, runs, changes and links off the UI thread.
    pub(in crate::shell) fn load_task_page(&mut self, cx: &mut Context<Self>) {
        let Some((project_id, key)) = self.tp.target.clone() else { return };
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == project_id) else { return };
        let company_path = company.path.clone();
        let project_path = project.path.clone();
        let foxes = company.foxes.clone();
        // Every project's path, for mentions in other tasks' chats.
        let projects: Vec<(String, PathBuf)> =
            company.projects.iter().map(|project| (project.id.clone(), project.path.clone())).collect();
        self.tp.loading = true;
        let job = cx.background_executor().spawn(async move {
            let project = loomfox_core::Project::open(project_path);
            let task = task::get(&project, &foxes, &key)?;
            let chat = task::chat(&project, &task);
            let detail_edits = task::edits(&project, &task);
            let runs = loomfox_core::usage::task_runs(&company_path, &project_id, &key);
            let events = task_events(&company_path, &task);
            let steps = loomfox_core::browser::task_steps(&company_path, &project_id, &key);
            // A task of yours browses under your rules.
            let rules = loomfox_core::browser::browser(&company_path, task.fox.as_deref().unwrap_or(loomfox_core::fox::GOD)).ok();
            let bot = task.fox.as_deref().and_then(|fox| loomfox_core::worker::settings(&company_path, fox).ok());
            let all = task::list(&project, &foxes, &|fox| fox.to_string());
            let id = task.id.clone();
            let child_runs: Vec<Run> = all
                .iter()
                .filter(|other| id.is_some() && other.parent == id)
                .flat_map(|child| loomfox_core::usage::task_runs(&company_path, &project_id, &child.key))
                .collect();
            let changed = |item: &Task| -> Option<Vec<loomfox_core::git::FileDiff>> {
                (item.started() && item.base.is_some() && project.repo().is_some()).then(|| task::diff(&project, item).ok()).flatten()
            };
            // What Approve is bound to, read around the diff the page shows: a diff that
            // couldn't be read binds no head, so Approve can't land what wasn't shown.
            let (seen, files) = loomfox_core::land::seen_with_diff(&project, &task);
            let report = std::fs::read_to_string(loomfox_core::orchestrate::report_file(&project, &task))
                .ok()
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty());
            let edits = edited(&runs);
            let ahead = match (project.repo(), task.base.as_deref(), task.branch.as_deref()) {
                (Some(repo), Some(base), Some(branch)) if task.started() => loomfox_core::git::ahead_of(&repo, base, branch),
                _ => None,
            };
            let github = task.pr.and(project.repo()).and_then(|repo| loomfox_core::git::origin_url(&repo)).and_then(|url| loomfox_core::pr::github_repo(&url));
            let mut labels: Vec<String> = all.iter().flat_map(|other| other.labels.iter().cloned()).collect();
            labels.sort_by_key(|label| label.to_lowercase());
            labels.dedup();
            let mine: Vec<String> = files.iter().flatten().map(|file| file.path.clone()).collect();
            let overlaps: Vec<(String, String, Vec<String>)> = if mine.is_empty() {
                Vec::new()
            } else {
                all.iter()
                    .filter(|other| other.key != task.key && matches!(other.status, TaskStatus::Doing | TaskStatus::Review))
                    .filter_map(|other| {
                        let theirs = changed(other)?;
                        let shared: Vec<String> =
                            theirs.into_iter().map(|file| file.path).filter(|path| mine.contains(path)).collect();
                        (!shared.is_empty()).then(|| {
                            (
                                other.id.clone().unwrap_or_else(|| other.key.clone()),
                                other.branch.clone().unwrap_or_default(),
                                shared,
                            )
                        })
                    })
                    .collect()
            };
            let mut mentions_found = Vec::new();
            if let Some(id) = &id {
                for (_, path) in &projects {
                    let other_project = loomfox_core::Project::open(path.clone());
                    for other in task::list(&other_project, &foxes, &|fox| fox.to_string()) {
                        if other.id.as_ref() == Some(id) {
                            continue;
                        }
                        for message in task::chat(&other_project, &other) {
                            if mentions(&message.text, id) {
                                let other_id = other.id.clone().unwrap_or_else(|| other.key.clone());
                                mentions_found.push((other_id, message.by.clone(), message.text.clone(), message.ts.clone()));
                            }
                        }
                    }
                }
            }
            let subtask_order = task::subtask_order(&task);
            Ok::<_, String>(TaskPageData {
                project_id,
                files: files.map(|files| files.into_iter().map(|file| {
                    let (added, removed) = line_counts(&file.text);
                    let mode = loomfox_core::review::read_file(&file).mode;
                    (file.path, added, removed, mode)
                }).collect()),
                edits,
                task,
                chat,
                detail_edits,
                runs,
                events,
                child_runs,
                overlaps,
                mentions: mentions_found,
                steps,
                rules,
                bot,
                company: company_path.clone(),
                report,
                labels,
                ahead,
                github,
                subtask_order,
                seen,
            })
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.tp.loading = false;
                match result {
                    Ok(data) => {
                        if this.tp.target.as_ref().is_some_and(|(p, k)| *p == data.project_id && *k == data.task.key) {
                            reconcile_pending(&mut this.tp.pending, &data.company, &data.project_id, &data.task.key, &data.chat);
                            // The line about its start ("Theo was woken to answer") is over once the
                            // task moved on to review or done.
                            let was = this.tp.data.as_ref().filter(|old| old.task.key == data.task.key).map(|old| old.task.status);
                            if stale_notice(was, data.task.status) {
                                this.tp.notice = None;
                            }
                            this.tp.data = Some(data);
                            this.set_reply_placeholder(cx);
                        }
                    },
                    Err(error) => this.co.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The task itself (its title, description and properties), its chat and runs, read again on
    /// every refresh while the page is shown: a bot's answer (`loomfox task say`), a change it
    /// made (`loomfox task edit`) and the run woken with your message arrive from their own
    /// processes.
    pub(in crate::shell) fn refresh_task_chat(&mut self, cx: &mut Context<Self>) {
        let Some((project_id, key)) = self.tp.target.clone() else { return };
        let Some(data) = self.tp.data.as_ref().filter(|data| data.project_id == project_id && data.task.key == key) else { return };
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == project_id) else { return };
        let (project_path, company_path, task, foxes) = (project.path.clone(), data.company.clone(), data.task.clone(), company.foxes.clone());
        let read = cx.background_spawn(async move { read_live(&project_path, &company_path, &foxes, &task, &project_id, &key) });
        cx.spawn(async move |this, cx| {
            let live = read.await;
            let _ = this.update(cx, |this, cx| {
                if this.tp.target.as_ref() != Some(&live.target) {
                    return;
                }
                let Some(data) = this.tp.data.as_mut() else { return };
                let mut moved = false;
                if data.task != live.task || data.chat != live.chat || data.detail_edits != live.edits || data.runs != live.runs || data.events != live.events {
                    moved = data.task.status != live.task.status;
                    (data.task, data.chat, data.detail_edits, data.runs, data.events) = (live.task, live.chat, live.edits, live.runs, live.events);
                    reconcile_pending(&mut this.tp.pending, &data.company, &data.project_id, &data.task.key, &data.chat);
                    cx.notify();
                }
                // The placeholder says "Ask … for changes" only while it is in review.
                if moved {
                    this.set_reply_placeholder(cx);
                }
                // An open session reads its own conversation again too.
                this.load_session_data(cx);
            });
        })
        .detach();
    }

    /// The task page's row in the company (its worktree row), if it has one.
    fn shown_task_row<'a>(&self, company: &'a CompanyView) -> Option<(&'a WorktreeRow, &'a TaskRow)> {
        let (project, key) = self.tp.target.as_ref()?;
        company.task_rows().filter_map(|row| row.task.as_ref().map(|task| (row, task))).find(|(row, task)| {
            company.projects.get(row.project).is_some_and(|p| &p.id == project) && &task.key == key
        })
    }

    /// Every task in the company with a short id, by number, for ‹ ›.
    fn task_order(company: &CompanyView) -> Vec<(String, String, String)> {
        let mut out: Vec<(u32, String, String, String)> = company
            .task_rows()
            .filter_map(|row| {
                let task = row.task.as_ref()?;
                let id = task.id.clone()?;
                let n: u32 = id.rsplit_once('-')?.1.parse().ok()?;
                let project = company.projects.get(row.project)?.id.clone();
                Some((n, id, project, task.key.clone()))
            })
            .collect();
        out.sort();
        out.into_iter().map(|(_, id, project, key)| (id, project, key)).collect()
    }

    /// Opens the task with short id `id`, if the company has it.
    pub(in crate::shell) fn open_task_id(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let found = Self::task_order(company).into_iter().find(|(other, _, _)| other == id);
        if let Some((_, project, key)) = found {
            self.open_task_page(&project, &key, window, cx);
        }
    }

    /// Runs `change` on the shown task, then reloads.
    fn change_task(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&loomfox_core::Project, &Task) -> Result<Task, String> + Send + 'static,
    ) {
        let Some(data) = &self.tp.data else { return };
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == data.project_id) else { return };
        let project = loomfox_core::Project::open(project.path.clone());
        let result = change(&project, &data.task);
        self.co.error = result.err();
        self.reload(cx);
        self.load_task_page(cx);
        cx.notify();
    }

    /// A panel picker's change, written through its core setter.
    fn panel_edit(&mut self, edit: PanelEdit, cx: &mut Context<Self>) {
        self.tp.reviewer_menu = false;
        self.tp.goal_menu = false;
        self.tp.agent_menu = false;
        self.change_task(cx, move |project, task| apply_edit(project, task, edit));
    }

    /// An add box in the panel (Labels' or Waiting on's): Enter adds, Esc closes.
    fn panel_add_box(&mut self, placeholder: &str, deps: bool, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextInput::new(cx).placeholder(placeholder.to_string()));
        let events = cx.subscribe(&input, move |this, _, event: &InputEvent, cx| match event {
            InputEvent::Submit(text) => {
                if deps {
                    this.add_first_dep(text, cx);
                } else {
                    this.add_label(text, cx);
                }
            },
            InputEvent::Change(_) => cx.notify(),
        });
        let handle = input.read(cx).focus_handle(cx);
        if deps {
            self.tp.dep_add = Some((input, events));
            self.tp.label_add = None;
        } else {
            self.tp.label_add = Some((input, events));
            self.tp.dep_add = None;
        }
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Adds label `label` (as typed, or a suggestion) to the shown task.
    fn add_label(&mut self, label: &str, cx: &mut Context<Self>) {
        let Some(data) = &self.tp.data else { return };
        if label.trim().is_empty() {
            self.tp.label_add = None;
            cx.notify();
            return;
        }
        let labels = toggled(&data.task.labels, label, true);
        self.tp.label_add = None;
        self.panel_edit(PanelEdit::Labels(labels), cx);
    }

    /// The tasks the shown one may wait on, matching `query`.
    fn shown_dep_candidates(&self, query: &str) -> Vec<(String, String)> {
        let (Some(data), Some(company)) = (&self.tp.data, self.current_company()) else { return Vec::new() };
        let Some(id) = data.task.id.as_deref() else { return Vec::new() };
        let rows: Vec<&TaskRow> = company.task_rows().filter_map(|row| row.task.as_ref()).filter(|task| !task.archived).collect();
        let nodes: Vec<DepNode> = rows
            .iter()
            .filter_map(|row| {
                Some(DepNode { id: row.id.as_deref()?, title: &row.title, deps: &row.deps, parent: row.parent.as_deref() })
            })
            .collect();
        dep_candidates(&nodes, id, &data.task.deps, query)
    }

    /// Enter in Waiting on's box: the first task it lists.
    fn add_first_dep(&mut self, query: &str, cx: &mut Context<Self>) {
        match self.shown_dep_candidates(query).into_iter().next() {
            Some((id, _)) => self.add_dep(&id, cx),
            None => {
                self.co.error = Some(t!("task.no_dep_match", query = query.trim()).into_owned());
                cx.notify();
            },
        }
    }

    fn add_dep(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(data) = &self.tp.data else { return };
        let deps = toggled(&data.task.deps, id, true);
        self.tp.dep_add = None;
        self.panel_edit(PanelEdit::Deps(deps), cx);
    }

    /// Archive (`force`: even with uncommitted changes) or Unarchive, off the UI thread: archiving
    /// removes the task's folder. Refused while a session runs in it.
    fn set_task_archived(&mut self, archive: bool, force: bool, live: bool, cx: &mut Context<Self>) {
        self.tp.menu = false;
        // One at a time: the line under the header says it is under way.
        if self.tp.archiving {
            cx.notify();
            return;
        }
        if archive && live {
            self.co.error = Some(t!("task.still_running").into());
            cx.notify();
            return;
        }
        let Some(data) = &self.tp.data else { return };
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == data.project_id) else { return };
        let project = loomfox_core::Project::open(project.path.clone());
        let item = data.task.clone();
        let path = item.dir.clone();
        self.tp.archiving = true;
        self.tp.archive_dirty = None;
        self.co.error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            if archive {
                task::archive(&project, &item, force).map(|_| ())
            } else {
                task::unarchive(&project, &item).map(|_| ()).map_err(task::TaskError::Message)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.tp.archiving = false;
                match result {
                    Ok(()) => {
                        // The folder is gone: so is anything still open in it.
                        if archive && let Some(set) = this.tab_sets.remove(&path) {
                            for tab in set.panes.into_values().flat_map(|pane| pane.tabs) {
                                if let Some(view) = tab.terminal() {
                                    view.update(cx, |view, _| view.close());
                                }
                            }
                        }
                    },
                    Err(task::TaskError::Dirty(files)) => this.tp.archive_dirty = Some(files),
                    Err(error) => this.co.error = Some(error.to_string()),
                }
                this.reload(cx);
                this.load_task_page(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The task page.
    pub(in crate::shell) fn task_page(&self, company: &CompanyView, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(data) = &self.tp.data else {
            let line = if self.tp.loading { t!("task.loading") } else { t!("task.not_found") };
            return div().p_8().child(quiet(&line, theme)).into_any_element();
        };
        let now = loomfox_core::time::now_secs();
        let task = &data.task;
        let row = self.shown_task_row(company);
        let run = row.and_then(|(row, info)| {
            let project = company.projects.get(row.project)?.id.clone();
            company.home.runs.iter().find(|run| run.project == project && run.task_key.as_deref() == Some(info.key.as_str()))
        });
        let waits = row.and_then(|(_, info)| crate::shell::organisms::home_work::waits_on(company, info, run));
        // A reply answers its session's question, or ends a wait marked on you: not a wait on
        // another task or bot.
        // A run waiting on a command request isn't answered by a reply: the request is.
        let on_you = run.is_some_and(|run| run.needs_you && !waits_on_command(company, run))
            || task.blocked.as_ref().is_some_and(|blocked| loomfox_core::task_state::by_you(&blocked.by));
        let state = shown_state(company, row, task.status, now);
        let name_of = |id: &str| -> String {
            if id == GOD {
                t!("common.you").into_owned()
            } else {
                company.fox_name(id)
            }
        };

        // The header (the boards' Message header for a task): its id and title, who has it and
        // with which agent; then ‹ › to the tasks beside it, Notify and ⋯ (Back, the panel,
        // Activity, Related, Browser and the task's own actions).
        let order = Self::task_order(company);
        let at = order.iter().position(|(other, _, _)| Some(other) == task.id.as_ref());
        let neighbour = |offset: isize| -> Option<(String, String, String)> {
            let at = at? as isize + offset;
            (at >= 0).then(|| order.get(at as usize).cloned()).flatten()
        };
        let arrow = |probe: &'static str, glyph: &'static [u8], target: Option<(String, String, String)>| {
            let tip = target.as_ref().map(|(other, _, _)| other.clone()).unwrap_or_default();
            let button = crate::shell::organisms::ai::trace::icon_button(probe.into(), glyph, false)
                .when(target.is_none(), |this| this.opacity(0.35).cursor_default())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some((_, project, key)) = &target {
                        this.open_task_page(project, key, window, cx);
                    }
                }));
            probed(probe, crate::ui::tooltip::Tooltip::new(SharedString::from(format!("{probe}-tip")), tip).trigger(button))
        };
        let arrows = div().flex_none().flex().child(arrow("tp-prev", CHEVRON_LEFT, neighbour(-1))).child(arrow("tp-next", CHEVRON_RIGHT, neighbour(1)));
        let assignee = task.fox.as_deref().and_then(|fox| company.profile(fox).map(|profile| (fox.to_string(), profile)));
        let agent = data.runs.last().map(|run| run.session.agent.clone()).or_else(|| task.agent.clone()).map(|agent| (self.agent_label(&agent), agent));
        // Below [`HEADER_WORDS_W`], Notify shows only its bell, and the condensed strip drops who
        // (the panel names them) so the title keeps some room.
        let header_w = self.tp.body_w.get();
        let compact = header_w > 0.0 && header_w < HEADER_WORDS_W;
        let condensed = self.tp.tab == TaskTab::Chat && self.tp_condensed(data);
        let who = assignee.filter(|_| !(compact && condensed)).map(|(fox, profile)| {
            let face = crate::shell::molecules::foxes::fox_avatar(&profile.name, profile.portrait.as_ref(), 20.0);
            // Narrow: the face and the agent's mark, the names in a tooltip.
            if compact {
                let words = match &agent {
                    Some((label, _)) => format!("{} · {label}", profile.name),
                    None => profile.name.clone(),
                };
                let marks = div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(self.bot_link("tp-who-face", &fox, LinkLook::Face, face, cx))
                    .children(agent.clone().map(|(label, agent)| crate::shell::atoms::logos::agent_glyph(&agent, &label, 14.0)));
                return probed("tp-who-compact", crate::ui::tooltip::Tooltip::new("tp-who-tip", words).trigger(marks));
            }
            // It gives way (the agent's name, then the bot's, end in …) before ‹ ›, Notify or ⋯
            // would leave the window.
            div()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(13.0))
                .text_color(gpui::rgb(0xAAA9AD))
                .child(div().flex_none().child(self.bot_link("tp-who-face", &fox, LinkLook::Face, face, cx)))
                .child(div().min_w_0().truncate().child(self.bot_link("tp-who-name", &fox, LinkLook::Name, profile.name.clone(), cx)))
                .children(agent.clone().map(|(label, agent)| {
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().flex_none().child("·"))
                        .child(div().flex_none().child(crate::shell::atoms::logos::agent_glyph(&agent, &label, 14.0)))
                        .child(div().min_w_0().truncate().ml(px(-3.0)).child(label))
                }))
                .into_any_element()
        });
        let asks = browser_asks(company, data, now).len();
        let browser_pill = (asks > 0).then(|| {
            probed(
                "tp-browser-asks",
                crate::shell::organisms::ai::trace::pill("tp-browser-asks".into(), t!("task.browser_waits"), false, true)
                    .border_color(brand::fox_orange().opacity(0.5))
                    .text_color(brand::fox_orange())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.load_task_page(cx);
                        this.tp.tab = TaskTab::Browser;
                        cx.notify();
                    })),
            )
        });
        let top = div()
            .flex_none()
            .h(px(57.0))
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(10.0))
            // The body's inset, so the breadcrumb starts where the title does.
            .pl(px(crate::shell::templates::companies::PAGE_X))
            .pr(px(16.0))
            .border_b_1()
            .border_color(gpui::rgb(0x1f1f22))
            // "forge / OPN-2" over the brief; the strip (id, title, status) once its title scrolls away.
            .child(self.task_header_lead(company, data, &state, condensed, theme, cx))
            .children(browser_pill)
            .children(who)
            .child(arrows)
            .children(self.tp.target.clone().map(|(project, key)| {
                let id = task.id.clone().unwrap_or_else(|| key.clone());
                self.task_notify_button(&company.path, &project, &key, &id, compact, theme, cx)
            }))
            // The task's one action, between rules: Approve while in review, Reopen once done.
            .children(self.task_action_slot(task.status, cx).map(|action| {
                let rule = || div().flex_none().w(px(1.0)).h(px(18.0)).mx(px(4.0)).bg(gpui::rgb(0x2A2A2D));
                div().flex_none().flex().items_center().child(rule()).child(action).child(rule())
            }))
            .child(self.task_menu(task, run.cloned(), asks, data.steps.len(), theme, cx))
            .child(self.task_panel_button(cx));

        let shown = live_shown(&state);
        // Waiting, not on a question in its session: on you (the flag), a bot or a task.
        // A session that needs you for any other reason (stopped, failed, interrupted) says so in
        // the badge only: it isn't a wait.
        let held = (!run.is_some_and(|run| run.needs_you)).then_some(()).and(waits.clone()).map(|words| {
            let on_you = task.blocked.as_ref().is_some_and(|blocked| matches!(blocked.by.as_str(), "you" | GOD));
            let flagged = task.blocked.is_some();
            banner_line(div())
                .px_4()
                .py(px(10.0))
                .rounded(px(12.0))
                .border_1()
                .when(on_you, |this| this.border_color(gpui::rgb(0x4a2a26)).bg(gpui::rgb(0x1d1311)))
                .when(!on_you, |this| this.border_color(theme.border).bg(brand::panel_raised()))
                .child(crate::shell::glyph_mark(Glyph::of(&state), 14.0, "tp-held", theme, cx))
                .child(banner_words(
                    div()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(if on_you { t!("task.waiting_you") } else { t!("task.waiting_other") }))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(words)),
                ))
                .when(flagged, |this| {
                    this.child(probed(
                        "tp-unblock",
                        crate::shell::pages::onboarding::chalk_button("tp-unblock", t!("task.no_longer_waiting"), cx.listener(|this, _, _, cx| {
                            this.change_task(cx, |project, task| task::set_blocked(project, task, None));
                        }))
                        .h(px(32.0))
                        .px_4()
                        .text_sm(),
                    ))
                })
        });
        let block_form = self.tp.block.clone().map(|input| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().child(probed("tp-block-reason", input)))
                .child(probed(
                    "tp-block-save",
                    Button::new("tp-block-save", t!("task.mark_waiting")).size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| {
                        let reason = this.tp.block.as_ref().map(|input| input.read(cx).text().trim().to_string()).unwrap_or_default();
                        this.tp.block = None;
                        this.change_task(cx, move |project, task| {
                            task::set_blocked(project, task, Some(task::Blocked { by: "you".into(), reason }))
                        });
                    })),
                ))
                .child(
                    Button::new("tp-block-cancel", t!("common.cancel")).variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.tp.block = None;
                            cx.notify();
                        },
                    )),
                )
        });

        // Waiting on you: a question in its session, as the badge says.
        let banner = run.filter(|_| shown == LiveShown::Question).map(|run| {
            let worker = name_of(task.fox.as_deref().unwrap_or(GOD));
            let ask = match task.blocked.as_ref().filter(|blocked| matches!(blocked.by.as_str(), "you" | GOD) && !blocked.reason.is_empty()) {
                Some(blocked) => t!("task.worker_needs", worker = worker, what = blocked.reason.trim_end_matches('.')).into_owned(),
                // Its question, as the agent wrote it: plain words in the banner's one line.
                None => run
                    .detail
                    .as_deref()
                    .map(|said| crate::shell::organisms::markdown::clip(&crate::shell::organisms::markdown::plain_line(said), 240))
                    .filter(|said| !said.is_empty())
                    .unwrap_or_else(|| t!("task.waiting_answer", worker = worker).into_owned()),
            };
            let answer = run.clone();
            // A command request, not a question: answered in Needs you, never in its terminal.
            if waits_on_command(company, run) {
                let fox = task.fox.clone().unwrap_or_default();
                // What it runs, from its request's record: never the session's own words.
                let asked = loomfox_core::approval::command::waiting_for(&company.home.approvals, &fox, &run.file, now);
                let n = asked.map(|item| item.n);
                let what = match asked.and_then(|item| item.access.as_ref()).filter(|ask| !ask.target.is_empty()) {
                    Some(ask) => t!("task.cmd_waiting", worker = worker, command = loomfox_core::approval::command::first_line(&ask.target)).into_owned(),
                    None => t!("task.cmd_waiting_any", worker = worker).into_owned(),
                };
                return banner_line(div())
                    .px_4()
                    .py(px(10.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(gpui::rgb(0x4a2a26))
                    .bg(gpui::rgb(0x1d1311))
                    .child(crate::shell::glyph_mark(Glyph::of(&run.state), 14.0, "tp-asking", theme, cx))
                    .child(banner_words(
                        div()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("task.cmd_waiting_title")))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(what)),
                    ))
                    .child(probed(
                        "tp-answer",
                        crate::shell::pages::onboarding::pill_button(
                            "tp-answer",
                            t!("dm.held_open").into(),
                            false,
                            cx.listener(move |this, _, _, cx| match n {
                                Some(n) => this.go(crate::shell::templates::companies::Page::Approval(n), cx),
                                None => this.go(crate::shell::templates::companies::Page::Inbox, cx),
                            }),
                        ),
                    ));
            }
            banner_line(div())
                .px_4()
                .py(px(10.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(gpui::rgb(0x4a2a26))
                .bg(gpui::rgb(0x1d1311))
                .child(crate::shell::glyph_mark(Glyph::of(&run.state), 14.0, "tp-asking", theme, cx))
                .child(banner_words(
                    div()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("task.waiting_you")))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(ask)),
                ))
                .child(probed(
                    "tp-answer",
                    crate::shell::pages::onboarding::pill_button(
                        "tp-answer",
                        t!("task.answer_terminal").into(),
                        false,
                        cx.listener(move |this, _, window, cx| {
                            this.need_action(crate::shell::templates::companies::NeedAction::Answer(answer.clone()), window, cx)
                        }),
                    ),
                ))
        });

        // Its run ended without finishing it (stopped without reporting, cut off, failed), as the
        // badge says: what happened and the state's own buttons. Reply goes to the reply box (a
        // reply is typed into the session while its program runs); Mark done files the report
        // `loomfox done` would. Open terminal is left out: the terminal is in Code, which only
        // the top bar switches to.
        let ended = ended_words(&state, &name_of(task.fox.as_deref().unwrap_or(GOD)), now).map(|(title, words)| {
            use loomfox_core::task_state::Action;
            let glyph = Glyph::of(&state);
            let alive = run.is_some_and(|run| run.reachable) && !matches!(state, TaskState::Interrupted { .. });
            let mut buttons: Vec<AnyElement> = Vec::new();
            for action in state.face(now).actions {
                let primary = buttons.is_empty();
                match action {
                    Action::Reply if alive => {
                        let on_click = cx.listener(|this, _, window, cx| {
                            this.tp.tab = TaskTab::Chat;
                            let handle = this.tp.reply.read(cx).focus_handle(cx);
                            window.focus(&handle, cx);
                            cx.notify();
                        });
                        buttons.push(banner_button("tp-ended-reply", t!("needs.reply"), primary, on_click));
                    },
                    Action::MarkDone => {
                        if let Some(done) = run.filter(|run| run.task_key.is_some()).cloned() {
                            let on_click = cx.listener(move |this, _, _, cx| {
                                this.mark_run_done(&done, cx);
                                this.load_task_page(cx);
                            });
                            buttons.push(banner_button("tp-mark-done", t!("needs.mark_done"), primary, on_click));
                        }
                    },
                    _ => {},
                }
            }
            probed(
                format!("tp-ended-{}", glyph.name()),
                // Fills the probe's row, so its words wrap rather than push the buttons out.
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py(px(10.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(glyph.color(theme).opacity(0.35))
                    .bg(glyph.color(theme).opacity(0.06))
                    .child(crate::shell::glyph_mark(glyph, 14.0, "tp-ended", theme, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(words)),
                    )
                    .children(buttons),
            )
        });

        // Archive or Unarchive under way (it moves the task's folder off the UI thread): said
        // where you are looking, since the menu that started it has closed.
        let archiving_line = self.tp.archiving.then(|| {
            let words = if task.archived { t!("task.unarchiving") } else { t!("task.archiving") };
            probed(
                "tp-archiving",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(crate::shell::glyph_mark(Glyph::Working, 13.0, "tp-archiving-mark", theme, cx))
                    .child(words.into_owned()),
            )
        });
        // Archived: off the board until Unarchive.
        let archived_line = task.archived.then(|| {
            probed("tp-archived", quiet(&t!("task.archived_note"), theme))
        });
        // Archive refused for uncommitted changes: they are lost if it goes ahead.
        let archive_dirty = self.tp.archive_dirty.clone().map(|files| {
            let live = run.is_some();
            banner_line(div())
                .text_sm()
                .child(banner_words(div()).child(t!("task.dirty_warn", files = files.join(", "))))
                .child(probed(
                    "tp-archive-anyway",
                    Button::new("tp-archive-anyway", t!("task.archive_anyway")).variant(ButtonVariant::Destructive).size(ButtonSize::Sm).on_click(
                        cx.listener(move |this, _, _, cx| this.set_task_archived(true, true, live, cx)),
                    ),
                ))
                .child(Button::new("tp-archive-keep", t!("task.keep_it")).variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.tp.archive_dirty = None;
                        cx.notify();
                    },
                )))
        });

        // The middle column: the thread (or Activity, Related or Browser, from ⋯, with the way
        // back), what waits on you under it, then the composer.
        let column = |inner: gpui::Div| div().w_full().flex().justify_center().child(inner.w_full().max_w(px(720.0)));
        // Bots' messages to you about this task: in the thread by time, read once drawn, so
        // only on the chat.
        let mail = if self.tp.tab == TaskTab::Chat { self.task_mail(company, &data.project_id, data.task.id.as_deref(), &data.task.key, cx) } else { Vec::new() };
        let banners: Vec<AnyElement> = [
            self.co.error.clone().map(|error| crate::shell::templates::companies::error_line(error, theme)),
            self.tp.notice.clone().map(|notice| quiet(&notice, theme)),
            archiving_line,
            archived_line,
            archive_dirty.map(IntoElement::into_any_element),
            crate::shell::atoms::changes::confirmation("task-copied", probed("tp-copied", quiet(&t!("task.copied_md"), theme)), cx),
            banner.map(IntoElement::into_any_element),
            ended,
            held.map(IntoElement::into_any_element),
            block_form.map(IntoElement::into_any_element),
        ]
        .into_iter()
        .flatten()
        .collect();
        let middle = if self.tp.tab == TaskTab::Chat {
            // One scroll: the brief on top, the conversation after it. A task opens at its brief;
            // one you come back to opens where you left it.
            let shown = self.tp.session_data.as_ref().filter(|_| self.tp.session.is_some()).unwrap_or(data);
            // A bot's steps count as rows: its answer comes after them, and the page follows both.
            let steps = self.task_steps(company, shown);
            let mut rows = std::hash::DefaultHasher::new();
            // Mail counts too (all of it, so one read in place doesn't move the view).
            std::hash::Hash::hash(&(shown.chat.len(), shown.runs.len(), shown.detail_edits.len(), steps, mail.len(), self.tp.sent.as_ref().map(|sent| sent.at), self.tp.session.is_some()), &mut rows);
            let newest_yours = shown.chat.last().is_some_and(|message| message.by == GOD);
            let handle = self.tp_scroll(data, std::hash::Hasher::finish(&rows), newest_yours);
            let brief = self.task_brief(company, data, &state, run, now, theme, cx);
            let chat = self.task_chat_part(company, data, &mail, now, theme, cx);
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(
                    ScrollArea::new(SharedString::from(format!("tp-scroll-{}", self.tp_slot(data)))).track_scroll(&handle).flex_1().min_h_0().child(
                        div()
                            .pt(px(26.0))
                            .px(px(32.0))
                            .pb(px(8.0))
                            .child(column(div().flex().flex_col().gap(px(24.0)).child(brief).child(chat))),
                    ),
                )
                .when(!banners.is_empty(), |this| this.child(div().px(px(32.0)).pb(px(8.0)).child(column(div().flex().flex_col().gap(px(8.0)).children(banners)))))
                .child(div().flex_none().px(px(32.0)).pt(px(8.0)).pb(px(20.0)).child(column(div().child(self.task_composer(company, task, on_you, theme, cx)))))
                .into_any_element()
        } else {
            let (title, body) = match self.tp.tab {
                TaskTab::Activity => (t!("task.activity"), self.activity_tab(company, data, now, theme, cx)),
                TaskTab::Related => (t!("task.related"), self.related_tab(company, data, theme, cx)),
                _ => (t!("home.browser"), self.browser_tab(company, data, run, now, theme, cx)),
            };
            let back = probed(
                "tp-back-chat",
                crate::shell::organisms::ai::trace::pill("tp-back-chat".into(), t!("task.back_chat"), false, true)
                    .child(icon(CHEVRON_LEFT).size(px(12.0)).text_color(theme.muted_foreground))
                    .flex_row_reverse()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tp.tab = TaskTab::Chat;
                        cx.notify();
                    })),
            );
            let bar = div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(back)
                .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child(title));
            let inner = if self.tp.tab == TaskTab::Browser {
                div().flex_1().min_h_0().flex().child(body).into_any_element()
            } else {
                div().id("tp-tab-scroll").flex_1().min_h_0().overflow_y_scroll().child(body).into_any_element()
            };
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .gap(px(16.0))
                .px(px(32.0))
                .pt(px(20.0))
                .pb(px(20.0))
                .child(bar)
                .when(!banners.is_empty(), |this| this.child(div().flex().flex_col().gap(px(8.0)).children(banners)))
                .child(inner)
                .into_any_element()
        };
        // The description lives in the brief now: the panel keeps properties and sessions.
        let sections: Vec<AnyElement> = self.task_channel_section(company, data, theme, cx).into_iter().chain(self.task_sessions(company, data, now, theme, cx)).collect();
        let narrow = self.tp_narrow();
        let panel = self.tp_panel_shown().then(|| self.task_panel(company, data, run, now, sections, theme, cx)).map(|panel| self.tp_panel_with_edge(panel, cx));
        // Narrow, the panel lies over the chat's right edge instead of squeezing it.
        let panel = panel.map(|panel| match narrow {
            true => div().absolute().top_0().right_0().bottom_0().shadow_lg().child(panel).into_any_element(),
            false => panel,
        });
        let body_w = self.tp.body_w.clone();
        let _ = window;
        div()
            // The row's width decides beside or over; a frame that crosses it draws again.
            .on_children_prepainted(move |bounds, window, _| {
                let Some(row) = bounds.get(1) else { return };
                let width = f32::from(row.size.width);
                let was = body_w.replace(width);
                if (was < PANEL_W + CHAT_MIN_W) != (width < PANEL_W + CHAT_MIN_W) {
                    window.refresh();
                }
            })
            .id("task-page")
            .track_focus(&self.tp.focus)
            .size_full()
            .flex()
            .flex_col()
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                // `]` shows or hides the panel, unless a text box is taking the keys.
                let page_keys = this.tp.focus.is_focused(window) && !crate::shell::molecules::attachments::typing(window);
                if event.keystroke.key == "]" && !event.keystroke.modifiers.modified() && page_keys {
                    let shown = this.tp_panel_shown();
                    this.set_task_panel(!shown, cx);
                    cx.stop_propagation();
                } else if page_keys && this.subtasks_key(event, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(top)
            // min_w_0 and the clip: nothing in the thread may widen the page and push the
            // panel out of the window.
            .child(div().relative().flex_1().min_h_0().min_w_0().overflow_hidden().flex().child(middle).children(panel))
            .into_any_element()
    }

    /// The session shown in the chat part, when it isn't the assignee's chat.
    pub(in crate::shell) fn open_session_of(&self, task: &Task) -> Option<crate::shell::organisms::ai::task_sessions::TaskSession> {
        let key = self.tp.session.as_ref()?;
        let data = self.tp.data.as_ref().filter(|data| data.task.key == task.key)?;
        self.task_session_list(data).into_iter().find(|session| session.key.as_ref() == Some(key))
    }

    /// Whether the chat and panel's row is too narrow for the panel beside the chat.
    pub(in crate::shell) fn tp_narrow(&self) -> bool {
        let width = self.tp.body_w.get();
        width > 0.0 && width < PANEL_W + CHAT_MIN_W
    }

    /// Whether the task page shows its panel: over the chat when narrow (until closed), else
    /// beside it as the saved view says.
    pub(in crate::shell) fn tp_panel_shown(&self) -> bool {
        if self.tp_narrow() { self.tp.panel_over } else { self.projects.state.view.task_panel }
    }

    /// Shows or hides the task page's panel. Wide, the choice is saved for every task and the
    /// next launch; narrow, it only opens or closes the panel over the chat.
    pub(in crate::shell) fn set_task_panel(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.tp_narrow() {
            self.tp.panel_over = shown;
            cx.notify();
        } else {
            self.save_view(|view| view.task_panel = shown, cx);
        }
    }

    /// The header's panel button, always shown: lit while the panel is.
    fn task_panel_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.tp_panel_shown();
        panel_toggle(shown, cx.listener(move |this, _, _, cx| this.set_task_panel(!shown, cx)))
    }

    /// ⋯: Back, the panel, Activity, Related and Browser (each in the middle column, with the
    /// way back to the chat), then Pause or Resume, Cancel, Add sub-task, Copy as markdown,
    /// Archive and Delete task…. `asks`: what its browser waits on you for; `steps`: its browser steps.
    #[allow(clippy::too_many_arguments)]
    fn task_menu(&self, task: &Task, run: Option<crate::data::RunView>, asks: usize, steps: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let trigger = ghost_pill(theme)
            .id("tp-more")
            .h(px(26.0))
            .cursor_pointer()
            .hover(|this| this.border_color(theme.ring))
            .child(icon(ELLIPSIS).size(px(14.0)).text_color(theme.foreground));
        let paused = task.file.is_some() && self.tp_paused(task);
        let path = task.dir.clone();
        let markdown = as_markdown(task);
        let open = !matches!(task.status, TaskStatus::Done | TaskStatus::Discarded) && !task.archived;
        let live = run.is_some();
        let mut menu = DropdownMenu::new("tp-menu", self.tp.menu)
            .side(Side::Bottom)
            .width(px(220.0))
            .trigger(probed("tp-more", trigger))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tp.menu = *open;
                cx.notify();
            }));
        let panel = self.tp_panel_shown();
        menu = menu
            .item(MenuItem::new(t!("task.back")).on_select(cx.listener(|this, _, _, cx| {
                this.tp.menu = false;
                this.task_page_back(cx);
            })))
            .item(MenuItem::new(panel_words(panel)).shortcut("]").on_select(cx.listener(move |this, _, _, cx| {
                this.tp.menu = false;
                this.set_task_panel(!panel, cx);
            })))
            .separator();
        for (label, which) in [(t!("task.activity").into_owned(), TaskTab::Activity), (t!("task.related").into_owned(), TaskTab::Related), (browser_tab_label(asks, steps), TaskTab::Browser)] {
            menu = menu.item(MenuItem::new(label).on_select(cx.listener(move |this, _, _, cx| {
                this.tp.menu = false;
                // Workers browse while the page is open: Browser reads their steps again.
                if which == TaskTab::Browser {
                    this.load_task_page(cx);
                }
                this.tp.tab = which;
                cx.notify();
            })));
        }
        menu = menu.separator();
        if run.is_some() {
            let path = path.clone();
            menu = menu.item(MenuItem::new(if paused { t!("co.resume") } else { t!("task.pause") }).on_select(cx.listener(move |this, _, _, cx| {
                this.tp.menu = false;
                this.set_task_paused(&path, !paused, cx);
            })));
        }
        if open {
            menu = menu.item(MenuItem::new(t!("task.cancel_task")).on_select(cx.listener(move |this, _, window, cx| {
                this.tp.menu = false;
                // The same confirm as Code mode's Discard: it says what is lost.
                let _ = window;
                this.open_discard(path.clone(), cx);
            })));
        }
        menu = menu
            .item(MenuItem::new(t!("task.add_subtask")).on_select(cx.listener(|this, _, window, cx| {
                this.tp.menu = false;
                this.start_subtask(window, cx);
            })))
            .item(MenuItem::new(t!("task.copy_md")).on_select(cx.listener(move |this, _, _, cx| {
                this.tp.menu = false;
                cx.write_to_clipboard(ClipboardItem::new_string(markdown.clone()));
                crate::shell::atoms::changes::mark("task-copied");
                cx.notify();
            })));
        // Archive takes it off the board and removes its folder (its branch stays); the
        // project's Tasks › Archived lists it, and Unarchive here brings it back.
        if task.file.is_some() && !task.legacy {
            let archived = task.archived;
            menu = menu.separator().item(MenuItem::new(if archived { t!("task.unarchive") } else { t!("tasks.archive") }).on_select(cx.listener(
                move |this, _, _, cx| this.set_task_archived(!archived, false, live, cx),
            )));
        }
        // Delete, from any status: the sheet says what goes, and Undo brings it back.
        if task.file.is_some() && !task.legacy
            && let Some(target) = self.tp.target.clone()
        {
            menu = menu.separator().item(MenuItem::new(t!("del.menu")).destructive(true).on_select(cx.listener(move |this, _, _, cx| {
                this.tp.menu = false;
                this.open_delete_tasks(vec![target.clone()], cx);
            })));
        }
        menu.into_any_element()
    }

    fn tp_paused(&self, task: &Task) -> bool {
        self.co.task_paused.contains(&task.dir)
    }

    /// Opens run `file` on bot `fox`'s page: its Runs tab, that run picked.
    pub(in crate::shell) fn open_run_on_bot_page(&mut self, fox: &str, file: PathBuf, cx: &mut Context<Self>) {
        self.go(Page::Worker(fox.to_string()), cx);
        self.co.worker_tab = crate::shell::pages::bot_page::BotTab::Runs;
        self.co.bot.run = Some(file);
        cx.notify();
    }

    /// Pauses (or resumes) the agent sessions running in the task's folder.
    fn set_task_paused(&mut self, path: &std::path::Path, paused: bool, cx: &mut Context<Self>) {
        if let Some(set) = self.tab_sets.get(path) {
            for tab in set.tabs().filter_map(crate::shell::OpenTab::terminal) {
                let view = tab.read(cx);
                if matches!(view.launch(), Launch::Agent(_)) {
                    view.set_paused(paused);
                }
            }
        }
        if paused {
            self.co.task_paused.insert(path.to_path_buf());
        } else {
            self.co.task_paused.remove(path);
        }
        cx.notify();
    }

    /// For screenshots: the shown task's chat as after Send to its bot at `<epoch>`:
    /// `sending`, `queued`, `draft`, `woken`, `typed` (received or working, as its session's signals say), or `held`.
    /// Nothing is sent or written.
    #[cfg(feature = "screenshot")]
    pub(crate) fn screenshot_task_sent(&mut self, spec: &str, cx: &mut Context<Self>) {
        use crate::host::decided::Reached;
        let (kind, at) = spec.split_once(':').unwrap_or((spec, ""));
        let Some(data) = &self.tp.data else { return };
        let Some(fox) = data.task.fox.clone() else { return };
        let kind = match kind {
            "queued" => Some(Reached::AtTurnEnd),
            "draft" => Some(Reached::AfterDraft),
            "asks" => Some(Reached::Asks),
            "typed" => Some(Reached::Typed),
            "woken" => Some(Reached::Woken(0)),
            "held" => Some(Reached::Waits(format!("Mira {}.", crate::host::summon::HELD))),
            _ => None,
        };
        let at = at.parse().unwrap_or_else(|_| loomfox_core::time::now_secs());
        let reached = kind.as_ref().map(|kind| task_reached_words("Mira", kind));
        self.tp.sent = Some(TaskSent { task: data.task.key.clone(), fox, at, reached, kind });
        cx.notify();
    }

    /// The screenshot harness: types `text` into the box of the page shown (a task's chat, a DM,
    /// a channel, the notes) and holds `files` there, as typing and + would. Nothing is sent.
    #[cfg(feature = "screenshot")]
    pub(crate) fn screenshot_composer(&mut self, text: Option<&str>, files: Option<&str>, cx: &mut Context<Self>) {
        use crate::shell::templates::companies::Page;
        let paths: Vec<PathBuf> = files.map(|paths| std::env::split_paths(paths).filter(|path| !path.as_os_str().is_empty()).collect()).unwrap_or_default();
        let input = match &self.co.page {
            Page::Task => {
                self.hold_files(paths, cx);
                self.tp.reply.clone()
            },
            Page::Direct(_) => {
                self.direct.input.files.extend(paths);
                self.direct.input.text.clone()
            },
            Page::Reply(id) => {
                let id = id.clone();
                let who = self.current_company().and_then(|company| Self::mail_by_id(company, &id)).map(crate::shell::templates::companies::mail_sender).unwrap_or_else(|| "them".into());
                self.rp.files.extend(paths);
                self.reply_input(&id, &who, cx)
            },
            _ => {
                self.ch.files.extend(paths);
                self.ch.composer.clone()
            },
        };
        if let Some(text) = text {
            input.update(cx, |input, cx| input.prefill(text.to_string(), cx));
        }
        cx.notify();
    }

    /// The reply box: who it goes to, the hint, Send.
    fn task_composer(
        &self,
        company: &CompanyView,
        task: &Task,
        on_you: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // A session's box goes to that session's bot (no reassigning there): it resumes it.
        let session = self.open_session_of(task);
        let reach = session.as_ref().map(|session| self.session_reach(company, session));
        let to = match &session {
            Some(session) => Some(session.fox.clone()),
            None => self.tp.reply_to.clone().or_else(|| task.fox.clone()),
        };
        let to_fox = to.as_deref().and_then(|id| company.profile(id));
        // Who answers, with their face: it opens the list that gives the message to another bot.
        let who_words = match (&reach, to_fox) {
            (Some((words, _)), _) => words.clone(),
            (None, Some(fox)) => t!("task.answers", name = fox.name).into_owned(),
            (None, None) => t!("task.no_one_has").into_owned(),
        };
        let who_face = || to_fox.map(|fox| crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 18.0)).into_iter().collect();
        let who = crate::shell::molecules::composer::who_line(who_face(), who_words.clone(), theme);
        let who_copy = crate::shell::molecules::composer::who_line(who_face(), who_words, theme);
        // It gives way ("Mira ans…") to the pills beside it instead of running under them.
        let chip = div()
            .id("tp-assign")
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap_1()
            .h(px(32.0))
            .px_1()
            .rounded_full()
            .cursor_pointer()
            .hover(|this| this.bg(theme.accent))
            .child(who);
        let mut menu = DropdownMenu::new("tp-assign-menu", self.tp.reply_to_menu)
            .full_width(true)
            .side(Side::Top)
            .width(px(220.0))
            .trigger(crate::shell::pages::onboarding::probed_shrink("tp-assign", chip))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tp.reply_to_menu = *open;
                cx.notify();
            }));
        for fox in company.profiles.iter().filter(|fox| !fox.pending) {
            let id = fox.id.clone();
            menu = menu.item(MenuItem::new(fox.name.clone()).checked(to.as_deref() == Some(fox.id.as_str())).on_select(cx.listener(
                move |this, _, _, cx| {
                    this.tp.reply_to = Some(id.clone());
                    this.tp.reply_to_menu = false;
                    this.set_reply_placeholder(cx);
                    cx.notify();
                },
            )));
        }
        let reassigning = to.is_some() && to != task.fox;
        let reaches = match to_fox {
            Some(fox) if fox.paused_reason.is_some() => Reaches::Paused,
            // A To do task's message starts nothing ([`loomfox_core::decided::TODO_WAITS`]).
            Some(_) if task.status == TaskStatus::Todo => Reaches::AtStart,
            // Only this task's own run takes the message (never the bot's other sessions).
            Some(fox)
                if company.home.runs.iter().any(|run| {
                    run.fox.as_deref() == Some(fox.id.as_str()) && run.task_key.as_deref() == Some(task.key.as_str()) && run.reachable && matches!(run.state, TaskState::Working { .. })
                }) =>
            {
                let stops = company.home.runs.iter().any(|run| {
                    run.fox.as_deref() == Some(fox.id.as_str()) && run.task_key.as_deref() == Some(task.key.as_str()) && run.reachable && matches!(run.state, TaskState::Working { .. }) && crate::host::wake::stops(&run.agent)
                });
                if stops { Reaches::AnswersNow } else { Reaches::AtTurnEnd }
            },
            // Its run waits on a command request, a permission or a choice mid-turn: never typed over.
            Some(fox)
                if company.home.runs.iter().any(|run| {
                    run.fox.as_deref() == Some(fox.id.as_str()) && run.task_key.as_deref() == Some(task.key.as_str()) && run.reachable
                        && (waits_on_command(company, run) || (run.needs_you && matches!(&run.state, TaskState::NeedsYou { question, .. } if !may_type_answer(question))))
                }) =>
            {
                Reaches::AfterAnswer
            },
            _ => Reaches::Wakes,
        };
        let hint = reply_hint(on_you, reassigning, to_fox.map(|fox| fox.name.as_str()), reaches);
        use crate::shell::molecules::composer;
        let weak = cx.entity().downgrade();
        let act = |act: composer::PageAct| -> composer::Handler {
            let (weak, act) = (weak.clone(), std::rc::Rc::new(act));
            std::rc::Rc::new(move |window, cx| {
                let act = act.clone();
                let _ = weak.update(cx, |this, cx| act(this, window, cx));
            })
        };
        let has_text = !self.tp.reply.read(cx).text().trim().is_empty();
        let can_send = (has_text || !self.tp.files.is_empty()) && reach.as_ref().is_none_or(|(_, can)| *can);
        let attach = composer::attach_menu(
            "tp",
            self.tp.attach_menu,
            theme,
            cx.listener(|this, open: &bool, _, cx| {
                this.tp.attach_menu = *open;
                cx.notify();
            }),
            act(Box::new(|this, _, cx| this.pick_files(cx))),
            act(Box::new(|this, _, cx| this.screenshot_file(cx))),
            None,
            None,
        );
        let chips = composer::chips(
            "tp",
            &self.tp.files,
            theme,
            |_| None,
            |ix| {
                act(Box::new(move |this, _, cx| {
                    if ix < this.tp.files.len() {
                        this.tp.files.remove(ix);
                    }
                    cx.notify();
                }))
            },
        );
        // Pills only here, where one bot answers: its context, model and effort.
        let pills: Vec<AnyElement> = to_fox
            .filter(|fox| fox.paused_reason.is_none())
            .map(|fox| {
                let mut pills = Vec::new();
                match session.as_ref() {
                    // A session resumes on its own agent and the model it ran with.
                    Some(session) => {
                        let slot = session.key.as_ref().map(|key| key.slot()).unwrap_or_default();
                        let ran = self.tp.session_ran.clone().unwrap_or_default();
                        pills.extend(self.session_pickers(&session.agent, &slot, &ran, theme, cx));
                    },
                    None => {
                        pills.extend(self.context_of(company, fox, "tp", Some((task.key.as_str(), task.id.as_deref().unwrap_or(task.key.as_str()))), theme));
                        pills.extend(self.bot_pickers(fox, "tp", theme, cx));
                    },
                }
                pills
            })
            .unwrap_or_default();
        // In a session the chip only names who answers: the task's assignee isn't changed there.
        let who_slot: AnyElement = if session.is_some() { probed("tp-session-who", div().min_w_0().overflow_hidden().flex().items_center().h(px(32.0)).px_1().child(who_copy)).into_any_element() } else { menu.into_any_element() };
        let boxed = composer::frame(theme)
            // ↵ and ⌘↵ send, ⇧↵ breaks the line, as in a channel; an IME's Return is its own.
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                use crate::shell::molecules::attachments::{self, BoxKey};
                let (composing, focused) = (this.tp.reply.read(cx).is_composing(), this.tp.reply.read(cx).is_focused(window));
                match attachments::box_key(&event.keystroke, composing, focused, event.keystroke.modifiers.secondary(cx)) {
                    Some(BoxKey::Send) => {
                        cx.stop_propagation();
                        this.send_task_reply(window, cx);
                    },
                    Some(BoxKey::PastePicture) => match attachments::clipboard_picture(cx) {
                        None => {},
                        Some(picture) => {
                            cx.stop_propagation();
                            match picture {
                                Ok(path) => this.hold_files(vec![path], cx),
                                Err(error) => this.co.error = Some(error),
                            }
                            cx.notify();
                        },
                    },
                    Some(BoxKey::Attach) => {
                        cx.stop_propagation();
                        this.pick_files(cx);
                    },
                    Some(BoxKey::Leave) => {
                        cx.stop_propagation();
                        window.blur(cx);
                    },
                    None => {},
                }
            }))
            // Files dropped on the box attach as + does.
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| this.hold_files(paths.paths().to_vec(), cx)))
            .drag_over::<gpui::ExternalPaths>(|style, _, _, _| style.border_color(brand::fox_orange()))
            .children(chips)
            .child(composer::text_area("tp-reply".into(), self.tp.reply.clone()))
            .child(
                // In a narrow column the pills and Send wrap to a second line; who answers keeps
                // at least its face (the reassign menu) and its words end in ….
                composer::footer()
                    .flex_wrap()
                    .child(attach)
                    .child(div().flex_1().min_w(px(WHO_MIN_W)).overflow_hidden().flex().child(who_slot))
                    .children(pills)
                    .child(div().ml_auto().child(composer::send_circle("tp-send", can_send, cx.listener(|this, _, window, cx| this.send_task_reply(window, cx))))),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(boxed)
            // What the next message will do. What your last one did reads under its bubble. A
            // session's chip already says it.
            .when(session.is_none(), |this| this.child(div().px_3().child(probed("tp-reply-hint", div().text_xs().text_color(gpui::rgb(0x6f6e72)).child(hint)))))
            .into_any_element()
    }

    /// Screenshot in the + menu: the system's selection tool, the picture held in the box.
    fn screenshot_file(&mut self, cx: &mut Context<Self>) {
        self.tp.attach_menu = false;
        let job = cx.background_executor().spawn(async { crate::shell::molecules::attachments::capture_screen() });
        cx.spawn(async move |this, cx| {
            let found = job.await;
            let _ = this.update(cx, |this, cx| match found {
                Ok(Some(path)) => this.hold_files(vec![path], cx),
                Ok(None) => {},
                Err(error) => {
                    this.co.error = Some(error);
                    cx.notify();
                },
            });
        })
        .detach();
    }

    /// The files a chat message names: pictures as pictures, other files as chips that show
    /// the file in its folder.
    pub(in crate::shell) fn message_files(&self, n: usize, named: &[PathBuf], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::shell::molecules::attachments::is_image;
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .mt_1()
            .children(named.iter().enumerate().map(|(k, path)| {
                let shown = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let key = format!("tp-msg-file-{n}-{k}");
                let path = path.clone();
                let tile = if is_image(&path) {
                    div()
                        .w(px(160.0))
                        .h(px(120.0))
                        .rounded_lg()
                        .overflow_hidden()
                        .border_1()
                        .border_color(theme.border)
                        .child(gpui::img(path.clone()).size_full().object_fit(gpui::ObjectFit::Cover))
                } else {
                    div().px_2().py_0p5().rounded_md().border_1().border_color(theme.border).bg(brand::panel_raised()).text_xs().child(shown)
                };
                probed(
                    key.clone(),
                    div().id(SharedString::from(key)).cursor_pointer().child(tile).on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        crate::shell::organisms::projects::reveal(&path);
                    })),
                )
            }))
            .into_any_element()
    }

    /// Holds `paths` in the chat box, each once.
    fn hold_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        crate::shell::molecules::attachments::add_unique(&mut self.tp.files, paths);
        cx.notify();
    }

    /// + in the chat box: pick files to send with the message.
    fn pick_files(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "screenshot")]
        if let Some(paths) = std::env::var_os("LOOMFOX_PICK_FILES") {
            self.hold_files(std::env::split_paths(&paths).filter(|path| !path.as_os_str().is_empty()).collect(), cx);
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some(t!("task.attach").into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| this.hold_files(paths, cx));
        })
        .detach();
    }

    /// The reply box's placeholder names who it goes to.
    pub(in crate::shell) fn set_reply_placeholder(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.tp.data.as_ref() else { return };
        let task = &data.task;
        // A session's box goes to that session's bot: it resumes a finished one.
        if let Some(key) = &self.tp.session {
            let session = self.task_session_list(data).into_iter().find(|session| session.key.as_ref() == Some(key));
            let company = self.current_company();
            let name = company.and_then(|company| company.profile(&key.fox).map(|fox| fox.name.clone())).unwrap_or_else(|| key.fox.clone());
            let live = session.as_ref().zip(company).is_some_and(|(session, company)| company.home.runs.iter().any(|run| run.reachable && session.files.contains(&run.file)));
            let words = if live { t!("task.message", name = name).into_owned() } else { t!("task.message_resumes", name = name).into_owned() };
            self.tp.reply.update(cx, |input, cx| input.set_placeholder(words, cx));
            return;
        }
        let to = self.tp.reply_to.clone().or_else(|| task.fox.clone());
        let name = self.current_company().and_then(|company| company.profile(to.as_deref()?).map(|fox| fox.name.clone()));
        let id = task.id.clone().unwrap_or_else(|| format!("#{}", task.key));
        let words = reply_placeholder(name.as_deref(), &id, task.status == TaskStatus::Review);
        self.tp.reply.update(cx, |input, cx| input.set_placeholder(words, cx));
    }

    /// Send: the message goes in the task's chat; a different worker picked takes the task; a
    /// task waiting on you gets the reply typed into its session, which unblocks it.
    ///
    /// The message shows in the chat at once, dimmed with "Sending…"; it is written (with its
    /// files) off the UI thread and leaves its pending place once the chat holds it, or says
    /// why it wasn't sent.
    fn send_task_reply(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        // A session's box resumes that session.
        if self.tp.session.is_some() {
            if let Some(session) = self.tp.data.as_ref().and_then(|data| self.open_session_of(&data.task)) {
                self.send_session_reply(&session, cx);
            }
            return;
        }
        let typed = self.tp.reply.read(cx).text().trim().to_string();
        if typed.is_empty() && self.tp.files.is_empty() {
            return;
        }
        let held = std::mem::take(&mut self.tp.files);
        self.tp.reply.update(cx, |input, cx| input.prefill("", cx));
        let to = self.tp.reply_to.take();
        self.send_task_text(typed, held, to, false, cx);
    }

    /// Sends `typed` (with the files `held`) to the shown task's chat, as Send does: a pending
    /// message at once, the writing off the UI thread. `to`: a different bot to take the task
    /// first. `retried`: Retry under an answer sent it, so the sent message reads "Retried".
    pub(in crate::shell) fn send_task_text(&mut self, typed: String, held: Vec<PathBuf>, to: Option<String>, retried: bool, cx: &mut Context<Self>) {
        let Some(data) = &self.tp.data else { return };
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == data.project_id) else { return };
        let project = loomfox_core::Project::open(project.path.clone());
        let task = data.task.clone();
        let to = to.filter(|to| Some(to) != task.fox.as_ref());
        let run = self.shown_task_row(company).and_then(|(row, info)| {
            let project = company.projects.get(row.project)?.id.clone();
            company.home.runs.iter().find(|run| run.project == project && run.task_key.as_deref() == Some(info.key.as_str())).cloned()
        });
        let on_you = task.blocked.as_ref().is_some_and(|blocked| matches!(blocked.by.as_str(), "you" | GOD));
        // A plain question its session waits on is answered by typing it in; anything else (a
        // permission, trust or choice prompt included) gets the message as mail.
        let answering = run.filter(|run| run.needs_you && matches!(&run.state, TaskState::NeedsYou { question, .. } if may_type_answer(question)));
        let company_path = company.path.clone();
        let id = self.tp.next_pending;
        self.tp.next_pending += 1;
        self.tp.pending.push(PendingReply {
            id,
            company: company_path.clone(),
            project: data.project_id.clone(),
            task: task.key.clone(),
            text: typed.clone(),
            files: held.clone(),
            to: to.clone(),
            before: 0,
            state: PendingState::Sending,
        });
        self.co.error = None;
        cx.notify();
        let job = cx.background_spawn(async move {
            // Attached files go into the task's folder and the message names them, so the chat
            // shows them and the bot, given their paths, can open them.
            let (text, paths) = save_attachments(&project, &task, &typed, &held)?;
            // Counted just before it is written: one more in the chat is this one.
            let before = yours_saying(&task::chat(&project, &task), &text);
            // A different bot picked takes the task first, so the message goes to them.
            let task = match &to {
                Some(fox) => task::assign(&project, &task, Some(fox))?,
                None => task,
            };
            // Checked again now that the files are saved: typed in only if it still waits on the
            // same plain question; else it goes as mail, as any other message.
            let answering = answering.filter(|run| still_asking(&run.state, crate::data::run_now(run)));
            let reach = if answering.is_some() {
                task::post(&project, &task, GOD, &text)?;
                None
            } else {
                let company = loomfox_core::Company::open(&company_path).ok_or_else(|| t!("co.company_gone").into_owned())?;
                let reach = loomfox_core::decided::task_message(&company, &project, &task, &text, &paths, &crate::shell::live_session_files())?;
                Some((company, reach))
            };
            // A reply is the answer it waited on.
            if on_you {
                task::set_blocked(&project, &task, None)?;
            }
            Ok::<_, String>((text, before, paths, reach, answering))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await.map(|(text, before, paths, reach, answering)| ((text, before, paths, reach), answering));
            let (result, answering) = match result {
                Ok((sent, answering)) => (Ok(sent), answering),
                Err(error) => (Err(error), None),
            };
            let _ = this.update(cx, |this, cx| this.task_text_sent(id, result, answering, retried, cx));
        })
        .detach();
    }

    /// The pending message `id` was written (or wasn't): on its way to the bot and read back
    /// into the chat, or marked with why it wasn't sent.
    #[allow(clippy::type_complexity)]
    fn task_text_sent(
        &mut self,
        id: u64,
        result: Result<(String, usize, Vec<PathBuf>, Option<(loomfox_core::Company, loomfox_core::decided::Reach)>), String>,
        answering: Option<crate::data::RunView>,
        retried: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.tp.pending.iter().position(|pending| pending.id == id) else { return };
        let (text, before, paths, reach) = match result {
            Ok(sent) => sent,
            Err(error) => {
                self.tp.pending[at].state = PendingState::Failed(error);
                cx.notify();
                return;
            },
        };
        let (company, project, key) = (self.tp.pending[at].company.clone(), self.tp.pending[at].project.clone(), self.tp.pending[at].task.clone());
        self.tp.pending[at].state = PendingState::Sent(text.clone());
        self.tp.pending[at].before = before;
        // Its task is the one on the page: same company (and so globe), project and key.
        let shown = self.shows_task(&company, &project, &key);
        if shown {
            self.tp.notice = answering.map(|run| deliver_answer(&run, &with_paths(&text, &paths)));
        }
        if let Some((company, reach)) = reach.filter(|(_, reach)| reach.fox.is_some()) {
            let fox = reach.fox.clone().unwrap_or_default();
            let fox_id = fox.clone();
            if shown {
                self.tp.sent = Some(TaskSent { task: key.clone(), fox, at: loomfox_core::time::now_secs(), reached: None, kind: None });
            }
            let name = company.foxes().into_iter().find(|each| each.id == fox_id).map(|each| each.name).unwrap_or_else(|| fox_id.clone());
            let sent_key = key.clone();
            self.reach_bot(company, reach, cx, move |this, _, reached| {
                if let Some(sent) = this.tp.sent.as_mut().filter(|sent| sent.task == sent_key) {
                    sent.reached = Some(task_reached_words(&name, reached));
                    sent.kind = Some(reached.clone());
                }
            });
        }
        // Retry under an answer: the message it sent reads "Retried", by its time in the chat.
        if retried {
            self.note_retried(&company, &project, &key, &text);
        }
        self.reload(cx);
        if shown {
            self.refresh_task_chat(cx);
        }
        cx.notify();
    }

    /// Writes the "Retried" mark for your newest message saying `text` in task `key`'s chat.
    fn note_retried(&self, company: &std::path::Path, project: &str, key: &str, text: &str) {
        let Some(company) = self.companies.iter().find(|each| each.path == company) else { return };
        let Some(dir) = company.projects.iter().find(|each| each.id == project).map(|each| each.path.clone()) else { return };
        let core = loomfox_core::Project::open(dir);
        let Ok(task) = task::get(&core, &company.foxes, key) else { return };
        let chat = task::chat(&core, &task);
        let Some(sent) = chat.iter().rev().find(|message| message.by == GOD && message.text.trim() == text.trim()) else { return };
        let id = task.id.clone().unwrap_or_else(|| task.key.clone());
        let event = loomfox_core::activity::Event::new(loomfox_core::activity::verb::RETRIED).task(Some(id), &task.title).detail(sent.ts.clone());
        loomfox_core::activity::append(&company.path, &event);
    }

    /// Not sent · Retry: the pending message `id` is sent again as it was.
    /// Only on its own task's page: anywhere else (another company, globe or task) it is
    /// refused and kept, so it is never sent to some other task.
    pub(in crate::shell) fn retry_pending_reply(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(at) = self.tp.pending.iter().position(|pending| pending.id == id) else { return };
        let (company, project, key) = {
            let pending = &self.tp.pending[at];
            (pending.company.clone(), pending.project.clone(), pending.task.clone())
        };
        if !self.shows_task(&company, &project, &key) {
            self.co.error = Some(t!("tchat.retry_elsewhere").into_owned());
            cx.notify();
            return;
        }
        let pending = self.tp.pending.remove(at);
        self.send_task_text(pending.text, pending.files, pending.to, false, cx);
    }

    /// Whether the task page shows task `key` of project `project` in company `company` (its
    /// data read, in the company shown).
    pub(in crate::shell) fn shows_task(&self, company: &std::path::Path, project: &str, key: &str) -> bool {
        self.current_company().is_some_and(|current| current.path == company)
            && self.tp.target.as_ref().is_some_and(|(p, k)| p == project && k == key)
            && self.tp.data.as_ref().is_some_and(|data| data.company == company && data.project_id == project && data.task.key == key)
    }

    /// Retry under an answer: `text` (your message before it) sent to the task's bot again, as
    /// Send would; what you were typing stays in the box.
    pub(in crate::shell) fn retry_task_message(&mut self, text: &str, _window: &mut Window, cx: &mut Context<Self>) {
        if self.tp.session.is_some() {
            return;
        }
        self.send_task_text(text.trim().to_string(), Vec::new(), None, true, cx);
    }

    /// Approve & mark done: one click, no dialog (Reopen undoes it). In a project that lands on
    /// main the same click is Approve & land on main: merging and pushing take seconds, so they
    /// run off the UI thread, the button says so, and a failure shows as the page's error.
    pub(in crate::shell) fn approve_review(&mut self, cx: &mut Context<Self>) {
        if self.tp.landing {
            return;
        }
        let Some(data) = &self.tp.data else { return };
        let seen = data.seen.clone();
        if seen.target.is_none() {
            self.change_task(cx, move |project, task| approve(project, task, &seen));
            return;
        }
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == data.project_id) else { return };
        let (path, key) = (project.path.clone(), data.task.key.clone());
        self.tp.landing = true;
        self.co.error = None;
        cx.notify();
        let job = cx.background_spawn(async move {
            let project = loomfox_core::Project::open(path);
            let task = task::get(&project, &[], &key)?;
            approve(&project, &task, &seen)
        });
        cx.spawn(async move |this, cx| {
            let landed = job.await;
            let _ = this.update(cx, |this, cx| {
                this.tp.landing = false;
                this.co.error = landed.err();
                this.reload(cx);
                this.load_task_page(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The branch Approve on the shown task lands it on, as the page read it; None when Approve
    /// only marks it done ([`loomfox_core::land::seen`]).
    pub(in crate::shell) fn shown_task_lands(&self) -> Option<String> {
        self.tp.data.as_ref().and_then(|data| data.seen.target.clone())
    }

    /// Start on a To do task's page: its bot's run on it, through the guarded path a chat card's
    /// Start takes ([`crate::host::decided::start_task`]: paused, over budget, folder trust, the
    /// task moved to Doing), off the UI thread. The line under the chat says how it went.
    pub(in crate::shell) fn start_shown_task(&mut self, cx: &mut Context<Self>) {
        if self.tp.starting {
            return;
        }
        let Some(data) = &self.tp.data else { return };
        let Some(company) = self.current_company() else { return };
        let Some(fox) = data.task.fox.clone() else { return };
        let name = company.profile(&fox).map(|fox| fox.name.clone()).unwrap_or_else(|| fox.clone());
        let (path, project_id, key) = (company.path.clone(), data.project_id.clone(), data.task.key.clone());
        // What the page shows now is what this press approves: taken here, on the UI thread.
        let shown = (data.task.title.clone(), data.task.body.clone());
        self.tp.starting = true;
        self.tp.notice = None;
        cx.notify();
        let job = cx.background_spawn(async move {
            let open = loomfox_core::Company::open(&path).ok_or_else(|| t!("co.company_gone").into_owned())?;
            let project = open.projects().into_iter().find(|project| project.id == project_id && !project.removed).ok_or_else(|| t!("chat.gone").into_owned())?;
            // Read again here: it starts only while it still says what you saw, for the bot you saw.
            let task = task::get(&project, &[], &key)?;
            if let Some(why) = start_refusal(&task, &shown, &fox) {
                return Err(why);
            }
            let work = loomfox_core::decided::Work { project, task, assignee: fox, by: Some(GOD.to_string()), channel: None, approved: Some(shown) };
            let globe = loomfox_core::worker::globe_of(&open.path).unwrap_or_default();
            let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
            let host = || crate::host::shared().ok_or_else(|| t!("co.no_host").into_owned());
            crate::host::decided::start_task(host, &claude_json, &open, &work, |worker| crate::host::summon::agent_for(&globe, &open, worker))
        });
        cx.spawn(async move |this, cx| {
            let started = job.await;
            let _ = this.update(cx, |this, cx| {
                this.tp.starting = false;
                let reached = match started {
                    Ok(n) => crate::host::decided::Reached::Woken(n),
                    Err(why) => crate::host::decided::Reached::Waits(why),
                };
                this.tp.notice = Some(task_reached_words(&name, &reached));
                this.reload(cx);
                this.load_task_page(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Reopen: back to In review, waking nobody.
    pub(in crate::shell) fn reopen_review(&mut self, cx: &mut Context<Self>) {
        self.change_task(cx, |project, task| move_to(project, task, TaskStatus::Review));
    }

    /// Activity: what it cost, its runs, and its history.
    #[allow(clippy::too_many_arguments)]
    fn activity_tab(
        &self,
        company: &CompanyView,
        data: &TaskPageData,
        now: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sum_usd = |runs: &[Run]| -> Option<f64> {
            if runs.is_empty() {
                return None;
            }
            runs.iter().try_fold(0.0, |sum, run| run.usd.map(|usd| sum + usd))
        };
        let known = |values: Vec<Option<u64>>| -> Option<u64> {
            if values.is_empty() {
                return None;
            }
            values.into_iter().try_fold(0, |sum, value| value.map(|value| sum + value))
        };
        let runs = &data.runs;
        let input = known(runs.iter().map(|run| run.input).collect());
        let output = known(runs.iter().map(|run| run.output).collect());
        let cached = known(runs.iter().map(|run| run.cached).collect());
        let runtime: u64 = runs.iter().map(|run| run.session.ran_for()).sum();
        let all: Vec<Run> = runs.iter().chain(data.child_runs.iter()).cloned().collect();
        let stat = |label: &str, value: String, line: String, first: bool| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .px(px(14.0))
                .py(px(12.0))
                .when(!first, |this| this.border_l_1().border_color(theme.border))
                .child(div().text_xs().text_color(theme.muted_foreground).child(label.to_string()))
                .child(div().text_size(px(20.0)).font_weight(FontWeight::SEMIBOLD).child(value))
                .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(gpui::rgb(0x6f6e72)).child(line))
        };
        let token_line = match (input, output, cached) {
            (Some(i), Some(o), Some(c)) => (tokens(i + o + c), t!("task.tokens_line", i = tokens(i), o = tokens(o), c = tokens(c)).into_owned()),
            _ => ("—".into(), t!("task.not_recorded").into_owned()),
        };
        let strip = div()
            .flex()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(stat(&t!("task.this_task"), sum_usd(runs).map(dollars).unwrap_or_else(|| "—".into()), String::new(), true))
            .child(stat(&t!("task.tokens"), token_line.0, token_line.1, false))
            .child(stat(&t!("task.runtime"), duration(runtime), crate::i18n::count(runs.len(), "task.runs"), false))
            .child(stat(
                &t!("task.with_subtasks"),
                sum_usd(&all).map(dollars).unwrap_or_else(|| "—".into()),
                if data.child_runs.is_empty() { t!("task.no_subtask_runs").into_owned() } else { crate::i18n::count(data.child_runs.len(), "task.runs") },
                false,
            ));
        let live = company.home.runs.iter().filter(|run| run.running(now)).map(|run| run.file.clone()).collect::<Vec<_>>();
        // The task's sessions: every one but those you closed (closing one only unlinks it). Each
        // says its own state, from any bot or you; what they cost above counts them all.
        let linked: Vec<&Run> = runs.iter().filter(|run| loomfox_core::task_state::linked(&run.session)).collect();
        let count = linked.len();
        let task_title = data.task.title.clone();
        let task_id = data.task.id.clone().unwrap_or_default();
        let events: Vec<&loomfox_core::activity::Event> =
            company.home.activity.iter().filter(|event| !task_id.is_empty() && event.task.as_deref() == Some(task_id.as_str())).collect();
        let run_rows = linked.iter().enumerate().rev().map(|(n, run)| {
            let session = &run.session;
            let running = live.contains(&session.file) && session.status.as_deref() != Some("needs_you");
            let open = company.home.sessions.iter().find(|open| open.session.file == session.file);
            let handed = handed_in(session, &events) && !running;
            let (glyph, word) = match open {
                _ if handed => (Glyph::Done, Glyph::Done.label().to_string()),
                Some(open) => (Glyph::of(&open.state), open.state.face(now).label),
                None if running => (Glyph::Working, Glyph::Working.label().to_string()),
                None => run_outcome(session),
            };
            let who = session.fox.as_deref().unwrap_or(GOD);
            let who_face = if who == GOD {
                self.user_avatar(18.0, theme)
            } else {
                let fox = company.profile(who);
                let name = fox.map(|fox| fox.name.clone()).unwrap_or_else(|| who.to_string());
                crate::shell::molecules::foxes::fox_avatar(&name, fox.and_then(|fox| fox.portrait.as_ref()), 18.0)
            };
            let status = glyph_badge(glyph, word, format!("tp-run-{n}"), theme, cx);
            let cost = run.usd.map(dollars).unwrap_or_else(|| "—".into());
            let length = if running { now.saturating_sub(session.started) } else { session.ran_for() };
            let stop = running.then(|| company.home.runs.iter().find(|live| live.file == session.file).cloned()).flatten();
            let target = run_target(session);
            // Run n, what it did · its agent, how it ended, how long, what it cost, then Stop
            // while it runs, else the chevron of a row that opens the run on its bot's page.
            // Fixed columns so nothing overlaps; a badge wider than its column takes room from
            // the title.
            div()
                .id(("tp-run-row", n))
                .flex()
                .items_center()
                .gap(px(10.0))
                .px(px(14.0))
                .py(px(9.0))
                .when(n + 1 < count, |this| this.border_b_1())
                .border_color(theme.border)
                .text_size(px(13.0))
                .when_some(target, |this, (fox, file)| {
                    this.cursor_pointer().hover(|this| this.bg(theme.accent)).on_click(cx.listener(move |this, _, _, cx| {
                        this.open_run_on_bot_page(&fox, file.clone(), cx);
                    }))
                })
                .child(who_face)
                .child(div().w(px(RUN_NO_W)).flex_none().text_xs().font_features(crate::tokens::fonts::numeric()).child(t!("task.run_n", n = n + 1)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .gap_1()
                        .child(div().min_w_0().truncate().child(run_title(crate::shell::molecules::task_state::run_said(session).as_deref(), &task_title)))
                        .child(div().flex_none().text_color(gpui::rgb(0x6f6e72)).child(format!("· {}", self.agent_label(&session.agent)))),
                )
                .child(div().min_w(px(RUN_STATUS_W)).flex_none().flex().text_xs().child(status))
                .child(div().w(px(RUN_TIME_W)).flex_none().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(duration(length)))
                .child(div().w(px(RUN_COST_W)).flex_none().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(cost))
                .child(div().w(px(RUN_END_W)).flex_none().flex().justify_end().map(|this| match stop {
                    Some(live) => this.child(probed(
                        format!("tp-run-stop-{n}"),
                        Button::new(("tp-run-stop", n), t!("co.stop")).variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.stop_run(live.clone(), cx);
                                cx.notify();
                            },
                        )),
                    )),
                    None if run_target(session).is_some() => {
                        this.child(probed(format!("tp-run-open-{n}"), icon(CHEVRON_RIGHT).size(px(14.0)).text_color(theme.muted_foreground)))
                    },
                    None => this,
                }))
        });
        let id = data.task.id.clone().unwrap_or_default();
        let name_of = |id: &str| if id == GOD { t!("common.you").into_owned() } else { company.fox_name(id) };
        let filter = self.tp.history;
        // (when, who, what): who is a bot id or GOD, for the face beside the line.
        // A move that only says it is yours names no one ([`loomfox_core::activity::Event::shown`]).
        let mut history: Vec<(u64, Option<String>, String)> = company
            .home
            .activity
            .iter()
            .filter(|event| !id.is_empty() && event.task.as_deref() == Some(id.as_str()))
            .map(|event| event.shown())
            .filter(|_| filter != 2)
            .filter_map(|event| {
                let when = loomfox_core::time::parse_rfc3339(&event.ts)?;
                let who = name_of(&event.by);
                let line = match event.verb.as_str() {
                    verb::CREATED => t!("task.h_created", who = who).into_owned(),
                    verb::STARTED if event.by.is_empty() => t!("task.h_started_none").into_owned(),
                    verb::STARTED => t!("task.h_started", who = who).into_owned(),
                    verb::REVIEW => t!("task.h_review").into_owned(),
                    verb::DONE => t!("task.h_done").into_owned(),
                    verb::TODO => t!("task.h_todo").into_owned(),
                    verb::DISCARDED => t!("task.h_cancelled").into_owned(),
                    verb::ASSIGNED => match event.fox.as_deref() {
                        Some(fox) => t!("task.h_assigned", who = who, to = name_of(fox)).into_owned(),
                        None => t!("task.h_unassigned", who = who).into_owned(),
                    },
                    _ => return None,
                };
                // A move from the command line you said wasn't you: maybe a bot's.
                let line = if event.disowned { t!("task.h_not_you", line = line).into_owned() } else { line };
                Some((when, Some(event.by.clone()).filter(|by| !by.is_empty()), line))
            })
            .collect();
        if filter != 2 {
            let who = |fox: Option<&str>| fox.or(data.task.fox.as_deref()).map(name_of).unwrap_or_else(|| t!("task.an_agent").into_owned());
            let fallback = runs.iter().map(|run| run.session.last).max().or_else(|| loomfox_core::time::parse_rfc3339(&data.task.updated)).unwrap_or(now);
            for (path, added, removed, _) in data.files.iter().flatten() {
                let edit = data.edits.iter().find(|(edited, ..)| edited == path);
                let when = edit.map(|(_, at, _)| *at).unwrap_or(fallback);
                let by = edit.and_then(|(_, _, fox)| fox.clone()).or_else(|| data.task.fox.clone());
                history.push((when, by, t!("task.h_changed_lines", who = who(edit.and_then(|(_, _, fox)| fox.as_deref())), path = path, added = added, removed = removed).into_owned()));
            }
            for (path, at, fox) in &data.edits {
                if !data.files.iter().flatten().any(|(changed, ..)| changed == path) {
                    history.push((*at, fox.clone().or_else(|| data.task.fox.clone()), t!("task.h_changed", who = who(fox.as_deref()), path = path).into_owned()));
                }
            }
        }
        if filter != 1 {
            for (n, run) in runs.iter().enumerate() {
                let who = run.session.fox.as_deref().map(name_of).unwrap_or_else(|| run.session.agent.clone());
                history.push((run.session.started, run.session.fox.clone(), t!("task.h_run", who = who, n = n + 1).into_owned()));
            }
        }
        history.sort_by_key(|(when, ..)| std::cmp::Reverse(*when));
        let filters = [t!("task.f_all"), t!("task.f_changes"), t!("task.f_runs")].into_iter().enumerate().map(|(ix, label)| {
            probed(
                format!("tp-history-{ix}"),
                div()
                    .id(("tp-history", ix))
                    .px_2()
                    .py(px(2.0))
                    .rounded_md()
                    .text_xs()
                    .cursor_pointer()
                    .text_color(if filter == ix { theme.foreground } else { theme.muted_foreground })
                    .when(filter == ix, |this| this.bg(theme.accent))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tp.history = ix;
                        cx.notify();
                    })),
            )
        });
        let face = |id: Option<&str>| -> AnyElement {
            match id {
                Some(GOD) => self.user_avatar(18.0, theme),
                Some(id) => {
                    let fox = company.profile(id);
                    crate::shell::molecules::foxes::fox_avatar(&name_of(id), fox.and_then(|fox| fox.portrait.as_ref()), 18.0)
                },
                None => div().size(px(18.0)).flex_none().into_any_element(),
            }
        };
        let empty_history = company.home.activity.iter().all(|event| event.task.as_deref() != Some(id.as_str()))
            && runs.is_empty()
            && data.edits.is_empty()
            && data.files.as_ref().is_none_or(|files| files.is_empty());
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(strip)
            .child(
                section_card(theme)
                    .child(card_head(&t!("task.f_runs"), Some(count.to_string()), theme).when(count > 0, |this| this.border_b_1()))
                    .children(run_rows)
                    .when(count == 0, |this| {
                        let empty = if runs.is_empty() { t!("task.no_runs") } else { t!("task.no_sessions") };
                        this.child(div().px(px(14.0)).py_3().child(quiet(&empty, theme)))
                    }),
            )
            .child(
                section_card(theme)
                    .child(card_head(&t!("task.history"), None, theme).border_b_1().child(div().flex_1()).children(filters))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .px(px(14.0))
                            .pt_1()
                            .pb_2()
                            .children(history.into_iter().take(30).map(|(when, who, line)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .py(px(7.0))
                                    .text_size(px(13.0))
                                    .child(div().w(px(44.0)).flex_none().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(gpui::rgb(0x6f6e72)).child(age(when, now)))
                                    .child(face(who.as_deref()))
                                    .child(div().flex_1().min_w_0().child(line))
                            }))
                                    .when(empty_history, |this| this.child(quiet(&t!("task.nothing_happened"), theme))),
                    ),
            )
            .into_any_element()
    }

    /// Related: what waits for it, the same goal, mentions, and branches touching its files.
    /// The bots' browser steps for the task, newest first: what, where, how it went, and the
    /// approval it waited on.
    fn related_tab(&self, company: &CompanyView, data: &TaskPageData, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(id) = data.task.id.clone() else {
            return quiet(&t!("task.nothing_links"), theme);
        };
        let tasks: Vec<&TaskRow> = company.task_rows().filter_map(|row| row.task.as_ref()).collect();
        let now = loomfox_core::time::now_secs();
        // A row: its id, its bot's face, its title (struck through once done), its badge.
        let row_of = |ix: usize, probe: &'static str, task: &TaskRow, line: Option<String>| {
            let target = task.id.clone().unwrap_or_default();
            let done = task.status == TaskStatus::Done;
            let fox = company
                .task_rows()
                .find(|row| row.task.as_ref().is_some_and(|other| other.id == task.id))
                .and_then(|row| row.fox.as_deref())
                .and_then(|id| company.profile(id));
            probed(
                format!("{probe}-{ix}"),
                div()
                    .id((probe, ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.accent))
                    .child(crate::shell::atoms::task_key::task_key(target.clone(), px(12.0)).text_color(gpui::rgb(0x6f6e72)))
                    .children(fox.map(|fox| crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 18.0)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .truncate()
                                    .when(done, |this| this.text_color(gpui::rgb(0x6f6e72)).line_through())
                                    .child(task.title.clone()),
                            )
                            .children(line.map(|line| div().text_xs().text_color(theme.muted_foreground).truncate().child(line))),
                    )
                    .child(state_badge(&row_state(company, task, now), format!("{probe}-{ix}"), theme, cx))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&target, window, cx))),
            )
        };
        // A card per list: its title and a count or a note in quiet mono, then its rows.
        let section = |title: &str, note: Option<String>, rows: Vec<AnyElement>| -> Option<AnyElement> {
            (!rows.is_empty()).then(|| section_card(theme).child(card_head(title, note, theme)).children(rows).into_any_element())
        };
        // Its own sub-tasks are on the page already, and a sub-task never holds its parent up.
        let own_sub = |task: &&&TaskRow| task.parent.as_deref() == Some(id.as_str());
        let dependents: Vec<&&TaskRow> = tasks.iter().filter(|task| task.deps.contains(&id) && !own_sub(task)).collect();
        let waiting: Vec<AnyElement> =
            dependents.iter().enumerate().map(|(ix, task)| row_of(ix, "tp-dependent", task, None)).collect();
        let goal = data.task.goal.and_then(|n| company.home.goals.iter().find(|goal| goal.n == n));
        let same_goal: Vec<AnyElement> = match goal {
            Some(goal) => {
                // Not the task itself, its sub-tasks, nor what "Depends on this" lists.
                let others: Vec<&&TaskRow> = tasks
                    .iter()
                    .filter(|task| task.goal == Some(goal.n) && task.id.as_ref() != Some(&id) && task.status != TaskStatus::Discarded)
                    .filter(|task| !own_sub(task) && !dependents.iter().any(|shown| shown.id == task.id))
                    .collect();
                let mut rows: Vec<AnyElement> =
                    others.iter().take(SAME_GOAL_SHOWN).enumerate().map(|(ix, task)| row_of(ix, "tp-goal", task, None)).collect();
                if others.len() > SAME_GOAL_SHOWN {
                    rows.push(
                        div()
                            .px(px(14.0))
                            .py(px(7.0))
                            .border_t_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t!("task.n_more", n = others.len() - SAME_GOAL_SHOWN))
                            .into_any_element(),
                    );
                }
                rows
            },
            None => Vec::new(),
        };
        let goal_title = goal.map(|goal| {
            let done = tasks.iter().filter(|task| task.goal == Some(goal.n) && task.status == TaskStatus::Done).count();
            let total = tasks.iter().filter(|task| task.goal == Some(goal.n) && task.status != TaskStatus::Discarded).count();
            t!("task.goal_progress", goal = goal.title, done = done, total = total).into_owned()
        });
        let mentions: Vec<AnyElement> = data
            .mentions
            .iter()
            .enumerate()
            .map(|(ix, (other, by, text, ts))| {
                let who = if by == GOD { t!("common.you").into_owned() } else { company.profile(by).map(|fox| fox.name.clone()).unwrap_or_else(|| by.clone()) };
                let when = loomfox_core::time::parse_rfc3339(ts).map(|then| age(then, loomfox_core::time::now_secs())).unwrap_or_default();
                let target = other.clone();
                probed(
                    format!("tp-mention-{ix}"),
                    div()
                        .id(("tp-mention", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(14.0))
                        .py(px(9.0))
                        .border_t_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .child(crate::shell::atoms::task_key::task_key(other.clone(), px(12.0)).text_color(gpui::rgb(0x6f6e72)))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(13.5)).child(t!("task.who_said", who = who, text = text)))
                        .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(when))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&target, window, cx))),
                )
            })
            .collect();
        let overlaps: Vec<AnyElement> = data
            .overlaps
            .iter()
            .enumerate()
            .map(|(ix, (other, branch, paths))| {
                let target = other.clone();
                let shown = paths.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
                probed(
                    format!("tp-overlap-{ix}"),
                    div()
                        .id(("tp-overlap", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(14.0))
                        .py(px(9.0))
                        .border_t_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .child(div().child(t!("task.also_changed", files = shown, other = other, branch = branch))),
                        )
                        .child(div().text_xs().text_color(brand::apricot()).child(t!("task.may_conflict")))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&target, window, cx))),
                )
            })
            .collect();
        let sections: Vec<AnyElement> = [
            section(&t!("task.depends_on_this"), Some(waiting.len().to_string()), waiting),
            goal_title.and_then(|title| section(&t!("task.same_goal"), Some(title), same_goal)),
            section(&t!("task.mentioned_in"), Some(mentions.len().to_string()), mentions),
            section(&t!("task.same_files"), None, overlaps),
        ]
        .into_iter()
        .flatten()
        .collect();
        if sections.is_empty() {
            return quiet(&t!("task.nothing_links"), theme);
        }
        div().flex().flex_col().gap(px(14.0)).children(sections).into_any_element()
    }

    /// The properties panel.
    #[allow(clippy::too_many_arguments)]
    fn task_panel(
        &self,
        company: &CompanyView,
        data: &TaskPageData,
        run: Option<&crate::data::RunView>,
        now: u64,
        sections: Vec<AnyElement>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let task = &data.task;
        let name_of = |id: &str| if id == GOD { t!("common.you").into_owned() } else { company.fox_name(id) };
        // A group of properties, set off by the rule under it. Its name stays in the code: no
        // caption above it in the panel.
        let group = || div().flex().flex_col().gap(px(2.0)).px_4().py_3().border_b_1().border_color(theme.border);
        // A list's heading in the Tasks tab (Parent, Sub-tasks, Waiting on, Blocking): its rows
        // are only task ids and titles, so the heading says how each relates.
        let heading = |title: String| div().pb_1().text_sm().font_weight(FontWeight::SEMIBOLD).child(title);
        let prop = |label: &str, value: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .py(px(5.0))
                .text_sm()
                .child(div().w(px(96.0)).flex_none().text_color(theme.muted_foreground).child(label.to_string()))
                .child(div().flex_1().min_w_0().child(value))
        };
        let text = |value: String| div().truncate().child(value).into_any_element();
        let chip = |value: String| {
            div()
                .px_2()
                .py(px(1.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .text_xs()
                .child(value)
        };
        let state = shown_state(company, self.shown_task_row(company), task.status, loomfox_core::time::now_secs());

        // Status picker.
        let status_trigger = div()
            .id("tp-status")
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .child(state_badge(&state, "tp-panel-state", theme, cx))
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let mut status_menu = DropdownMenu::new("tp-status-menu", self.tp.status_menu)
            .side(Side::Bottom)
            .width(px(180.0))
            .trigger(probed("tp-status", status_trigger))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tp.status_menu = *open;
                cx.notify();
            }));
        // Done moves it to Done as it stands: nothing is merged or removed (Code's Merge does that),
        // and cleanup keeps a Done worktree whose branch isn't in its base yet.
        for (label, status) in [(t!("tasks.status_todo"), TaskStatus::Todo), (t!("task.in_progress"), TaskStatus::Doing), (t!("session.state.review"), TaskStatus::Review), (t!("session.state.done"), TaskStatus::Done)] {
            status_menu = status_menu.item(MenuItem::new(label).checked(task.status == status).on_select(cx.listener(move |this, _, _, cx| {
                this.tp.status_menu = false;
                this.change_task(cx, move |project, task| move_to(project, task, status));
            })));
        }
        status_menu = status_menu.separator();
        status_menu = if task.blocked.is_some() {
            status_menu.item(MenuItem::new(t!("task.no_longer_waiting")).on_select(cx.listener(|this, _, _, cx| {
                this.tp.status_menu = false;
                this.change_task(cx, |project, task| task::set_blocked(project, task, None));
            })))
        } else {
            status_menu.item(MenuItem::new(t!("task.mark_waiting_on")).on_select(cx.listener(|this, _, window, cx| {
                this.tp.status_menu = false;
                let input = cx.new(|cx| TextInput::new(cx).placeholder(t!("task.waits_on_placeholder")));
                let handle = input.read(cx).focus_handle(cx);
                this.tp.block = Some(input);
                window.focus(&handle, cx);
                cx.notify();
            })))
        };
        // Assignee picker.
        let assignee = task.fox.as_deref().map(name_of).unwrap_or_else(|| t!("task.no_one").into_owned());
        let assignee_fox = task.fox.as_deref().and_then(|id| company.profile(id));
        let face = |fox: &crate::data::FoxView| crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 20.0);
        let assignee_trigger = div()
            .id("tp-assignee")
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .cursor_pointer()
            .children(assignee_fox.map(face))
            // No role here: in the 320px panel it only ever showed as "·…" (the bot's page has it).
            // The name never gives way: "Mira  Profile" fits the panel's 142px value column.
            .child(div().flex_none().whitespace_nowrap().child(assignee))
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let mut assignee_menu = DropdownMenu::new("tp-assignee-menu", self.tp.assignee_menu)
            .full_width(true)
            .side(Side::Bottom)
            .width(px(200.0))
            .trigger(probed("tp-assignee", assignee_trigger))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tp.assignee_menu = *open;
                cx.notify();
            }));
        for fox in company.profiles.iter().filter(|fox| !fox.pending) {
            let id = fox.id.clone();
            assignee_menu =
                assignee_menu.item(MenuItem::new(fox.name.clone()).checked(task.fox.as_deref() == Some(fox.id.as_str())).on_select(cx.listener(
                    move |this, _, _, cx| {
                        this.tp.assignee_menu = false;
                        let id = id.clone();
                        this.change_task(cx, move |project, task| task::assign(project, task, Some(&id)));
                    },
                )));
        }
        // A picker's trigger: the value, then the chevron, as Assignee's.
        let picker = |id: &'static str, value: AnyElement| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .cursor_pointer()
                .child(div().min_w_0().child(value))
                .child(icon(CHEVRON_DOWN).size(px(12.0)).flex_none().text_color(theme.muted_foreground))
        };
        // The task's agent, else the one its latest run used.
        let agent = task
            .agent
            .as_deref()
            .or_else(|| data.runs.last().map(|run| run.session.agent.as_str()).filter(|agent| !agent.is_empty()))
            .map(|agent| self.agent_label(agent))
            .unwrap_or_else(|| "—".into());
        // Agent picker: a change applies from its next run, never to one under way.
        let mut agent_menu = DropdownMenu::new("tp-agent-menu", self.tp.agent_menu)
            .side(Side::Bottom)
            .width(px(200.0))
            .trigger(probed("tp-agent", picker("tp-agent", text(agent))))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tp.agent_menu = *open;
                cx.notify();
            }));
        agent_menu = agent_menu.item(MenuItem::new(t!("task.bots_agent")).checked(task.agent.is_none()).on_select(
            cx.listener(|this, _, _, cx| this.panel_edit(PanelEdit::Agent(None), cx)),
        ));
        for spec in self.installed_agents() {
            let id = spec.id.clone();
            agent_menu = agent_menu.item(MenuItem::new(spec.name.clone()).checked(task.agent.as_deref() == Some(spec.id.as_str())).on_select(
                cx.listener(move |this, _, _, cx| this.panel_edit(PanelEdit::Agent(Some(id.clone())), cx)),
            ));
        }
        let agent_value = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(agent_menu)
            .child(div().text_xs().text_color(theme.muted_foreground).child(t!("task.applies_next_run")))
            .into_any_element();
        let goal = task
            .goal
            .and_then(|n| company.home.goals.iter().find(|goal| goal.n == n))
            .map(|goal| goal.title.clone());
        // Goal picker: the company's goals.
        let goal_shown = match goal {
            Some(title) => text(title),
            None => quiet_value(t!("appr.none")),
        };
        let mut goal_menu = DropdownMenu::new("tp-goal-menu", self.tp.goal_menu)
            // A long goal truncates inside the panel instead of running to the window's edge.
            .full_width(true)
            .side(Side::Bottom)
            .width(px(240.0))
            .trigger(probed("tp-goal", picker("tp-goal", goal_shown)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tp.goal_menu = *open;
                cx.notify();
            }));
        for item in &company.home.goals {
            let n = item.n;
            goal_menu = goal_menu.item(MenuItem::new(item.title.clone()).checked(task.goal == Some(n)).on_select(
                cx.listener(move |this, _, _, cx| this.panel_edit(PanelEdit::Goal(Some(n)), cx)),
            ));
        }
        if !company.home.goals.is_empty() {
            goal_menu = goal_menu.separator();
        }
        goal_menu = goal_menu.item(MenuItem::new(t!("tasks.no_goal")).checked(task.goal.is_none()).on_select(
            cx.listener(|this, _, _, cx| this.panel_edit(PanelEdit::Goal(None), cx)),
        ));
        // Labels: a chip each with ✕, then + for the add box.
        let label_chips = task.labels.iter().enumerate().map(|(ix, label)| {
            let drop = toggled(&task.labels, label, false);
            chip(label.clone()).flex().items_center().gap(px(4.0)).child(probed(
                format!("tp-label-x-{ix}"),
                div()
                    .id(("tp-label-x", ix))
                    .cursor_pointer()
                    .text_color(theme.muted_foreground)
                    .hover(|this| this.text_color(theme.foreground))
                    .child("✕")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.panel_edit(PanelEdit::Labels(drop.clone()), cx);
                    })),
            ))
        });
        let add_chip = |id: &'static str| {
            chip("+".into()).id(id).cursor_pointer().text_color(theme.muted_foreground).hover(|this| this.border_color(theme.ring))
        };
        let labels = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(label_chips)
            .when(task.labels.is_empty() && self.tp.label_add.is_none(), |this| this.child(quiet_value(t!("appr.none"))))
            .when(self.tp.label_add.is_none(), |this| {
                this.child(probed(
                    "tp-label-add",
                    add_chip("tp-label-add").on_click(cx.listener(|this, _, window, cx| this.panel_add_box(&t!("task.a_label"), false, window, cx))),
                ))
            })
            .into_any_element();
        // A list under an add box: what matches what is typed, a click adds it.
        let suggestion = |probe: &'static str, ix: usize, lead: Option<String>, line: String| {
            div()
                .id((probe, ix))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py(px(3.0))
                .rounded(px(6.0))
                .text_sm()
                .cursor_pointer()
                .hover(|this| this.bg(theme.accent))
                .children(lead.map(|lead| crate::shell::atoms::task_key::task_key(lead, px(12.0)).text_color(theme.muted_foreground)))
                .child(div().min_w_0().truncate().child(line))
        };
        let add_box = |input: Entity<TextInput>, probe: &'static str, rows: Vec<AnyElement>, close: fn(&mut Shell), cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pl(px(104.0))
                .pb_1()
                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        close(this);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(probed(probe, input))
                .children(rows)
        };
        let label_box = self.tp.label_add.as_ref().map(|(input, _)| {
            let typed = input.read(cx).text().to_string();
            let rows = label_suggestions(&data.labels, &task.labels, &typed)
                .into_iter()
                .take(SUGGESTIONS_SHOWN)
                .enumerate()
                .map(|(ix, label)| {
                    probed(
                        format!("tp-label-pick-{ix}"),
                        suggestion("tp-label-pick", ix, None, label.clone())
                            .on_click(cx.listener(move |this, _, _, cx| this.add_label(&label, cx))),
                    )
                })
                .collect();
            add_box(input.clone(), "tp-label-input", rows, |this| this.tp.label_add = None, cx)
        });
        // Reviewer picker: you, a bot, or nobody.
        let reviewer = match task.reviewer.as_deref() {
            Some(id) => div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .children(company.profile(id).map(face))
                .child(div().truncate().child(name_of(id)))
                .into_any_element(),
            None => quiet_value(t!("appr.none")),
        };
        let mut reviewer_menu = DropdownMenu::new("tp-reviewer-menu", self.tp.reviewer_menu)
            .side(Side::Bottom)
            .width(px(200.0))
            .trigger(probed("tp-reviewer", picker("tp-reviewer", reviewer)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tp.reviewer_menu = *open;
                cx.notify();
            }));
        reviewer_menu = reviewer_menu.item(MenuItem::new(t!("common.you")).checked(task.reviewer.as_deref() == Some(GOD)).on_select(
            cx.listener(|this, _, _, cx| this.panel_edit(PanelEdit::Reviewer(Some(GOD.to_string())), cx)),
        ));
        for fox in company.profiles.iter().filter(|fox| !fox.pending && fox.id != GOD) {
            let id = fox.id.clone();
            reviewer_menu = reviewer_menu.item(MenuItem::new(fox.name.clone()).checked(task.reviewer.as_deref() == Some(fox.id.as_str())).on_select(
                cx.listener(move |this, _, _, cx| this.panel_edit(PanelEdit::Reviewer(Some(id.clone())), cx)),
            ));
        }
        reviewer_menu = reviewer_menu.separator().item(MenuItem::new(t!("task.no_reviewer")).checked(task.reviewer.is_none()).on_select(
            cx.listener(|this, _, _, cx| this.panel_edit(PanelEdit::Reviewer(None), cx)),
        ));
        // Approver: what its bot asks you before ("You, before publishing"); left out when it
        // asks nothing.
        let asks: Vec<String> = data
            .bot
            .iter()
            .flat_map(|bot| bot.ask_before.iter())
            .filter_map(|key| loomfox_core::worker::ASK_BEFORE.iter().find(|(id, _)| id == key).map(|(_, label)| label.to_lowercase()))
            .collect();
        let approver = (!asks.is_empty()).then(|| prop(&t!("task.approver"), text(t!("task.you_before", what = asks.join(", ")).into_owned())));
        // The picker reassigns; Profile beside it opens the bot's page.
        let open_profile = task.fox.as_deref().filter(|fox| company.profile(fox).is_some()).map(|fox| {
            div().flex_none().child(self.bot_link(
                "tp-assignee-open",
                fox,
                LinkLook::Name,
                div().whitespace_nowrap().text_xs().text_color(theme.muted_foreground).child(t!("task.profile")),
                cx,
            ))
        });
        let assignee_row = div().flex().items_center().gap_2().min_w_0().child(div().flex_none().child(assignee_menu)).children(open_profile).into_any_element();
        // Work.
        let work = group()
            .child(prop(&t!("tasks.status"), status_menu.into_any_element()))
            .child(prop(&t!("tasks.col_assignee"), assignee_row))
            .child(prop(&t!("appr.agent"), agent_value))
            .child(prop(&t!("tasks.goal"), goal_menu.into_any_element()))
            .child(prop(&t!("task.reviewer"), reviewer_menu.into_any_element()))
            .children(approver)
            .child(prop(&t!("tasks.col_labels"), labels))
            .child(prop(&t!("task.subtasks"), self.subtasks_count_value(company, theme)))
            .children(label_box);

        let id = task.id.clone().unwrap_or_default();
        let tasks: Vec<&TaskRow> = company.task_rows().filter_map(|row| row.task.as_ref()).collect();
        // Waiting on: a chip per task it waits on (a click opens it, ✕ takes it off), then +.
        let dep_chips = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(task.deps.iter().enumerate().map(|(ix, other)| {
                let target = other.clone();
                let drop = toggled(&task.deps, other, false);
                probed(
                    format!("tp-link-dep-{ix}"),
                    chip(other.clone())
                        .id(("tp-link-dep", ix))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .cursor_pointer()
                        .hover(|this| this.border_color(theme.ring))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&target, window, cx)))
                        .child(probed(
                            format!("tp-dep-x-{ix}"),
                            div()
                                .id(("tp-dep-x", ix))
                                .cursor_pointer()
                                .text_color(theme.muted_foreground)
                                .hover(|this| this.text_color(theme.foreground))
                                .child("✕")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.panel_edit(PanelEdit::Deps(drop.clone()), cx);
                                })),
                        )),
                )
            }))
            .when(task.id.is_some() && self.tp.dep_add.is_none(), |this| {
                this.child(probed(
                    "tp-dep-add",
                    chip("+".into())
                        .id("tp-dep-add")
                        .cursor_pointer()
                        .text_color(theme.muted_foreground)
                        .hover(|this| this.border_color(theme.ring))
                        .on_click(cx.listener(|this, _, window, cx| this.panel_add_box(&t!("task.find_task"), true, window, cx))),
                ))
            })
            .into_any_element();
        let dep_box = self.tp.dep_add.as_ref().map(|(input, _)| {
            let typed = input.read(cx).text().to_string();
            let found = self.shown_dep_candidates(&typed);
            let rows: Vec<AnyElement> = if found.is_empty() {
                vec![div().px_2().text_sm().text_color(theme.muted_foreground).child(t!("task.no_wait_match")).into_any_element()]
            } else {
                found
                    .into_iter()
                    .take(SUGGESTIONS_SHOWN)
                    .enumerate()
                    .map(|(ix, (id, title))| {
                        probed(
                            format!("tp-dep-pick-{ix}"),
                            suggestion("tp-dep-pick", ix, Some(id.clone()), title)
                                .on_click(cx.listener(move |this, _, _, cx| this.add_dep(&id, cx))),
                        )
                    })
                    .collect()
            };
            add_box(input.clone(), "tp-dep-input", rows, |this| this.tp.dep_add = None, cx)
        });
        let link_chips = |ids: Vec<String>, probe: &'static str| -> AnyElement {
            if ids.is_empty() {
                return quiet_value(t!("appr.nothing"));
            }
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(ids.into_iter().enumerate().map(|(ix, other)| {
                    let target = other.clone();
                    probed(
                        format!("{probe}-{ix}"),
                        chip(other)
                            .id((probe, ix))
                            .cursor_pointer()
                            .hover(|this| this.border_color(theme.ring))
                            .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&target, window, cx))),
                    )
                }))
                .into_any_element()
        };
        let parent = if task.parent.is_some() {
            link_chips(task.parent.iter().cloned().collect(), "tp-link-parent")
        } else {
            quiet_value(t!("appr.none"))
        };
        // A question in a session that still runs, as the badge says.
        let asking = run.is_some() && live_shown(&state) == LiveShown::Question;
        let flag = task.blocked.as_ref().map(|blocked| {
            let who = match blocked.by.as_str() {
                "you" | GOD => t!("common.you").into_owned(),
                other => name_of(other),
            };
            if blocked.reason.is_empty() { who } else { format!("{who} · {}", blocked.reason) }
        });
        // Waiting on you is orange (it needs you); on a bot or a task, quiet.
        let flag_color = if task.blocked.as_ref().is_some_and(|blocked| loomfox_core::task_state::by_you(&blocked.by)) {
            brand::fox_orange()
        } else {
            theme.muted_foreground
        };
        let has_blocked_by = asking || flag.is_some() || !task.deps.is_empty();
        // What holds it up first (a question, a wait marked on it), then the tasks it waits on.
        let hold = match (asking, flag) {
            // Its command request, not a question: your OK in Needs you.
            (true, _) if run.is_some_and(|run| waits_on_command(company, run)) => Some(div().text_color(brand::fox_orange()).child(t!("task.you_ok"))),
            (true, _) => Some(div().text_color(brand::fox_orange()).child(t!("task.you_question"))),
            (false, Some(flag)) => Some(div().truncate().text_color(flag_color).child(flag)),
            (false, None) => None,
        };
        let blocked_by = if has_blocked_by {
            div().flex().flex_col().gap_1().children(hold).child(dep_chips).into_any_element()
        } else {
            div().flex().items_center().gap_2().child(quiet_value(t!("appr.nothing"))).child(dep_chips).into_any_element()
        };
        // A parent waits on its sub-tasks, never the other way round: they are listed as
        // sub-tasks only, even if one names its parent as a dependency.
        let is_sub = |other: &&&TaskRow| !id.is_empty() && other.parent.as_deref() == Some(id.as_str());
        let blocking_ids: Vec<String> =
            tasks.iter().filter(|other| other.deps.contains(&id) && !is_sub(other)).filter_map(|other| other.id.clone()).collect();
        let sub_ids: Vec<String> = tasks.iter().filter(|other| is_sub(other)).filter_map(|other| other.id.clone()).collect();
        let related: Vec<(String, Vec<String>)> = [
            (t!("task.parent").into_owned(), task.parent.iter().cloned().collect::<Vec<_>>()),
            (t!("task.subtasks").into_owned(), sub_ids.clone()),
            (t!("task.waiting_on").into_owned(), task.deps.clone()),
            (t!("task.blocking").into_owned(), blocking_ids.clone()),
        ]
        .into_iter()
        .filter(|(_, ids)| !ids.is_empty())
        .collect();
        // Links: Parent, Waiting on and Blocking always show, quiet when empty, as on the board.
        // Sub-tasks are counted with the properties; their list lives in the brief.
        let links = group()
            .child(prop(&t!("task.parent"), parent))
            .child(prop(&t!("task.waiting_on"), blocked_by))
            .children(dep_box)
            .child(prop(&t!("task.blocking"), link_chips(blocking_ids, "tp-link-blocking")));
        let per_task = data.bot.as_ref().and_then(|bot| bot.per_task_usd);
        let runtime: u64 = data.runs.iter().map(|run| run.session.ran_for()).sum();

        let spent: Option<f64> = if data.runs.is_empty() { None } else { data.runs.iter().try_fold(0.0, |sum, run| run.usd.map(|usd| sum + usd)) };
        let fox = task.fox.as_deref().and_then(|id| company.profile(id));
        let budget = fox.and_then(|fox| limit_usd(fox).map(|limit| (fox, limit)));
        // Spend.
        let spend = group()
            .child(prop(
                &t!("task.this_task"),
                div()
                    .flex()
                    .gap_1()
                    .child(spent.map(dollars).unwrap_or_else(|| "—".into()))
                    .child(div().truncate().text_color(gpui::rgb(0x6f6e72)).child(spend_line(data.runs.len(), runtime)))
                    .into_any_element(),
            ))
            .children(per_task.map(|usd| {
                let usd = if usd.fract() == 0.0 { format!("${usd:.0}") } else { dollars(usd) };
                prop(&t!("task.limit"), text(t!("task.per_task", usd = usd).into_owned()))
            }))
            .children(budget.map(|(fox, limit)| {
                let used = company.home.spend_by_fox.get(&fox.id).copied().unwrap_or(0.0);
                // "{name}'s budget": what it spent of its limit, the bar under the figure.
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py(px(5.0))
                    .text_sm()
                    .child(div().w(px(96.0)).flex_none().text_color(theme.muted_foreground).child(t!("task.budget_of", name = fox.name)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(t!("task.x_of_y", x = dollars(used), y = dollars(limit)))
                            .child(div().h(px(4.0)).rounded(px(4.0)).bg(gpui::rgb(0x232326)).child(
                                div().h_full().w(relative((used / limit.max(0.01)).clamp(0.0, 1.0) as f32)).rounded(px(4.0)).bg(brand::fox_orange()),
                            )),
                    )
            }));
        let when = |ts: &str| -> String {
            loomfox_core::time::parse_rfc3339(ts).map(|then| ago(then, now)).unwrap_or_else(|| "—".into())
        };
        // About.
        let about = group()
            .child(prop(
                &t!("task.created"),
                text(match &task.by {
                    Some(by) => t!("task.by_when", who = if by == "you" || by == GOD { t!("tasks.you_lower").into_owned() } else { name_of(by) }, when = when(&task.created)).into_owned(),
                    None => when(&task.created),
                }),
            ))
            .child(prop(&t!("task.started"), text(task.started_at.as_deref().map(when).unwrap_or_else(|| "—".into()))))
            .child(prop(&t!("tasks.col_updated"), text(when(&task.updated))));
        let project = company
            .projects
            .iter()
            .find(|project| project.id == data.project_id)
            .map(|project| project.name.clone())
            .unwrap_or_else(|| data.project_id.clone());
        // The project's page, in Companies.
        let project_id = data.project_id.clone();
        let project = probed(
            "tp-project",
            div()
                .id("tp-project")
                .truncate()
                .cursor_pointer()
                .hover(|this| this.underline())
                .child(project)
                .on_click(cx.listener(move |this, _, _, cx| this.open_project_page(&project_id, cx))),
        )
        .into_any_element();
        // The branch, with Copy: nothing here opens Code.
        let branch = match &task.branch {
            Some(branch) => {
                let copied = branch.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(div().min_w_0().truncate().text_xs().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).child(branch.clone()))
                    .child(probed(
                        "tp-branch-copy",
                        crate::ui::tooltip::Tooltip::new("tp-branch-copy-tip", t!("task.copy_branch")).trigger(
                            div()
                                .id("tp-branch-copy")
                                .flex_none()
                                .cursor_pointer()
                                .text_color(theme.muted_foreground)
                                .hover(|this| this.text_color(theme.foreground))
                                .child(icon(COPY).size(px(13.0)).text_color(theme.muted_foreground))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                                    crate::shell::atoms::changes::mark("branch-copied");
                                    cx.notify();
                                })),
                        ),
                    ))
                    .children(crate::shell::atoms::changes::confirmation(
                        "branch-copied",
                        div().flex_none().text_xs().text_color(theme.muted_foreground).child(t!("task.copied")),
                        cx,
                    ))
                    .into_any_element()
            },
            None => text("—".into()),
        };
        // Its pull request, as Code's task header shows it; a click opens it in the browser.
        let pr = task.pr.map(|number| {
            let shown = self.shown_task_row(company).and_then(|(row, _)| self.tasks.prs.get(&row.path));
            let label = shown.map(|pr| pr.short()).unwrap_or_else(|| t!("task.pr_n", n = number).into_owned());
            let url = shown.map(|pr| pr.url.clone()).filter(|url| !url.is_empty());
            match url {
                Some(url) => probed(
                    "tp-pr",
                    div()
                        .id("tp-pr")
                        .truncate()
                        .cursor_pointer()
                        .text_color(brand::apricot())
                        .hover(|this| this.underline())
                        .child(label)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            // Click checks open no browser.
                            let checking = cfg!(feature = "screenshot") && std::env::var_os("LOOMFOX_SCREENSHOT").is_some();
                            if !checking {
                                cx.open_url(&url);
                            }
                        })),
                )
                .into_any_element(),
                None => text(label),
            }
        });
        // Where.
        let place = group()
            .child(prop(&t!("appr.project"), project))
            .child(prop(&t!("task.branch"), branch))
            .children(pr.map(|pr| prop(&t!("task.pr"), pr)));
        let note = |line: String| div().px_4().py_3().text_sm().text_color(theme.muted_foreground).child(line).into_any_element();

        // Plan: the description's checklist.
        let plan = task::checklist(&task.body);
        let plan_done = plan.iter().filter(|(done, _)| *done).count();
        let plan_body = if plan.is_empty() {
            note(t!("task.no_plan").into_owned())
        } else {
            // Checklist.
            group()
                .child(div().pb_1().text_sm().text_color(theme.muted_foreground).child(t!("task.plan_done", done = plan_done, total = plan.len())))
                .children(plan.iter().map(|(done, step)| {
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .py(px(4.0))
                        .text_sm()
                        .child(
                            div()
                                .mt(px(3.0))
                                .size(px(13.0))
                                .flex_none()
                                .rounded(px(4.0))
                                .border(px(1.5))
                                .border_color(gpui::rgb(0x4a4a4d))
                                .when(*done, |this| this.bg(brand::cream())),
                        )
                        .child(div().flex_1().min_w_0().when(*done, |this| this.text_color(theme.muted_foreground)).child(step.clone()))
                }))
                .into_any_element()
        };

        // Files: what its branch changed.
        let files = data.files.clone().unwrap_or_default();
        let files_body = match (&task.branch, files.is_empty()) {
            (None, _) => note(t!("task.not_started").into_owned()),
            (Some(_), true) => note(t!("task.no_changes").into_owned()),
            // Changed on its branch.
            (Some(branch), false) => group()
                .children(files.iter().map(|(path, added, removed, mode)| {
                    div()
                        .flex()
                        .items_center()
                        .when(mode.is_some(), |this| this.items_start())
                        .gap_2()
                        .py(px(4.0))
                        .text_xs()
                        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                        .child(match mode {
                            // The path, then its mode on a line of its own, both wrapping: a long
                            // link target never pushes the path out of view.
                            Some(mode) => div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().min_w_0().whitespace_normal().child(path.clone()))
                                .child(div().min_w_0().whitespace_normal().text_color(brand::apricot()).child(crate::shell::organisms::diff_view::mode_label(mode))),
                            None => div().flex_1().min_w_0().truncate().child(path.clone()),
                        })
                        .child(div().flex_none().text_color(brand::working()).child(format!("+{added}")))
                        .child(div().flex_none().text_color(gpui::rgb(0xF07A6A)).child(format!("−{removed}")))
                }))
                .child(div().pt_2().text_xs().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).truncate().child(t!("task.branch_line", branch = branch)))
                .into_any_element(),
        };

        // Tasks: its parent, sub-tasks, what it waits for and what waits for it.
        let tasks_count: usize = related.iter().map(|(_, ids)| ids.len()).sum();
        let tasks_body = if related.is_empty() {
            note(t!("task.no_related").into_owned())
        } else {
            let mut body = div().flex().flex_col();
            let mut ix: usize = 0;
            for (title, ids) in &related {
                let mut section = group().child(heading(title.clone()));
                for other in ids {
                    let row = tasks.iter().find(|row| row.id.as_deref() == Some(other.as_str()));
                    let target = other.clone();
                    section = section.child(probed(
                        format!("tp-ptask-{ix}"),
                        div()
                            .id(("tp-ptask", ix))
                            .flex()
                            .items_center()
                            .gap_2()
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(|this| this.bg(theme.accent))
                            .child(crate::shell::atoms::task_key::task_key(other.clone(), px(12.0)).w(px(52.0)).text_color(theme.muted_foreground))
                            .child(div().flex_1().min_w_0().truncate().text_sm().child(row.map(|row| row.title.clone()).unwrap_or_default()))
                            .children(row.map(|row| state_badge(&row_state(company, row, now), format!("tp-ptask-{ix}"), theme, cx)))
                            .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&target, window, cx))),
                    ));
                    ix += 1;
                }
                body = body.child(section);
            }
            body.into_any_element()
        };

        let shown = self.tp.panel_tab;
        let tab = |label: String, which: PanelTab, ix: usize| {
            let on = shown == which;
            probed(
                format!("tp-ptab-{ix}"),
                div()
                    .id(("tp-ptab", ix))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(7.0))
                    .text_sm()
                    .cursor_pointer()
                    .text_color(if on { theme.foreground } else { theme.muted_foreground })
                    .when(on, |this| this.bg(theme.accent))
                    .hover(|this| this.text_color(theme.foreground))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tp.panel_tab = which;
                        cx.notify();
                    })),
            )
        };
        let count = |label: &str, n: usize| if n == 0 { label.to_string() } else { format!("{label} {n}") };
        // Plan, Files and Tasks have tabs only when one of them has something.
        let has_tabs = !plan.is_empty() || !files.is_empty() || tasks_count > 0;
        let tabs = div()
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(tab(t!("task.properties").into_owned(), PanelTab::Properties, 0))
            .child(tab(count(&t!("task.plan"), plan.len() - plan_done), PanelTab::Plan, 1))
            .child(tab(count(&t!("appr.files"), files.len()), PanelTab::Files, 2))
            .child(tab(count(&t!("co.tasks"), tasks_count), PanelTab::Tasks, 3));
        let shown = if has_tabs { shown } else { PanelTab::Properties };
        let body = match shown {
            // The board's order: the task's properties, its description, its sessions, then the
            // rest of what it has.
            PanelTab::Properties => div()
                .child(work)
                .child(div().flex().flex_col().gap(px(22.0)).px_4().py(px(18.0)).border_b_1().border_color(theme.border).children(sections))
                .child(links)
                .child(place)
                .child(spend)
                .child(about)
                .into_any_element(),
            PanelTab::Plan => plan_body,
            PanelTab::Files => files_body,
            PanelTab::Tasks => tasks_body,
        };
        div()
            .id("tp-panel-body")
            .w(px(self.tp_panel_w()))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(theme.border)
            .bg(gpui::rgb(0x0d0d0e))
            .when(has_tabs, |this| this.child(tabs))
            .child(body)
            .into_any_element()
    }

    /// The task's Browser tab, when it shows.
    pub(in crate::shell) fn task_browser(&self, cx: &App) -> Option<Entity<BrowserView>> {
        if self.co.page != Page::Task || self.tp.tab != TaskTab::Browser {
            return None;
        }
        let data = self.tp.data.as_ref()?;
        let fox = data.task.fox.clone();
        let company = self.current_company()?.path.clone();
        if data.company != company {
            return None;
        }
        self.tab_sets
            .values()
            .flat_map(|set| set.tabs())
            .filter_map(OpenTab::browser)
            .find(|view| view.read(cx).driver().is_some_and(|driver| driver.company == company && driver.fox == fox))
            .cloned()
    }

    /// Browser: the worker's live page (its Browser tab, shown here), Back to task and Message,
    /// and beside it the step waiting for you, its steps, what it may do on the site and the
    /// task's cost. Approving is always your click: Allow once, Always on this site or Deny.
    #[allow(clippy::too_many_arguments)]
    fn browser_tab(
        &self,
        company: &CompanyView,
        data: &TaskPageData,
        run: Option<&crate::data::RunView>,
        now: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use loomfox_core::browser::{ACTIONS, Outcome};
        let task = &data.task;
        let driver = task_driver(company, task.fox.as_deref(), &task.key);
        let (who, whose, them) = (driver.who(), driver.whose(), driver.them());
        let view = self.task_browser(cx);
        let asks = browser_asks(company, data, now);
        let page_url = view
            .as_ref()
            .and_then(|view| view.read(cx).page_url())
            .or_else(|| data.steps.iter().rev().map(|(_, step)| step.url.clone()).find(|url| !url.is_empty()));
        let host = page_url.as_deref().and_then(|url| loomfox_core::browser::host_of(url).ok());
        let recent = data
            .steps
            .last()
            .and_then(|(_, step)| loomfox_core::time::parse_rfc3339(&step.ts))
            .is_some_and(|at| now.saturating_sub(at) < 120);
        let working = run.is_some_and(|run| !run.needs_you && run.running(now));
        let (status, color) = match asks.first() {
            Some(first) => (t!("task.b_needs", who = who, what = first.title).into_owned(), brand::apricot()),
            None if working && recent => (t!("task.b_browsing", who = who).into_owned(), brand::working()),
            None => (t!("task.b_whose", whose = whose).into_owned(), theme.muted_foreground),
        };
        let toolbar = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().min_w_0().truncate().text_sm().text_color(color).child(status))
            // Chat is a tab away: no Back button, as on the board. Only a bot is messaged.
            .children(driver.fox.clone().map(|message_fox| {
                probed(
                    "tp-browser-message",
                    Button::new("tp-browser-message", t!("task.message", name = driver.name)).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.tp.tab = TaskTab::Chat;
                            this.tp.reply_to = Some(message_fox.clone());
                            let handle = this.tp.reply.read(cx).focus_handle(cx);
                            window.focus(&handle, cx);
                            cx.notify();
                        }),
                    ),
                )
            }));

        let page = match view {
            Some(view) => div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .child(view)
                .into_any_element(),
            None => {
                let open = page_url.clone().map(|url| {
                    let driver = driver.clone();
                    probed(
                        "tp-browser-open",
                        Button::new("tp-browser-open", t!("task.open_browser")).size(ButtonSize::Sm).on_click(cx.listener(move |this, _, window, cx| {
                            match this.bot_browser(driver.clone(), window, cx) {
                                // The user asked for this page, as if typed in its address bar.
                                Ok(view) => view.update(cx, |view, cx| {
                                    view.pass_host(loomfox_core::browser::host_of(&url).ok());
                                    view.navigate(url.clone(), window, cx);
                                }),
                                Err(why) => this.co.error = Some(why),
                            }
                            cx.notify();
                        })),
                    )
                });
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .p_8()
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(brand::panel_raised())
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("task.b_not_open", whose = whose)))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(match &page_url {
                        Some(url) => t!("task.b_last_page", url = url).into_owned(),
                        None => t!("task.b_opens_here", them = them).into_owned(),
                    }))
                    .children(open)
                    .into_any_element()
            },
        };

        // The step waiting for you.
        let ask_card = asks.first().map(|first| {
            let n = first.n;
            let step = first.browser.clone().unwrap_or_default();
            let signs_in = step.action == "signin";
            let action = ACTIONS.iter().find(|action| action.key == step.action);
            let always = action.is_some_and(|action| action.can_be_own);
            // The summary repeats the step's words before saying which rule asks.
            let why = first.summary.strip_prefix(step.detail.as_str()).unwrap_or(&first.summary).trim_start_matches(['.', ' ']).to_string();
            let line = |label: &str, value: String| {
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .text_sm()
                    .child(div().w(px(84.0)).flex_none().text_color(theme.muted_foreground).child(label.to_string()))
                    .child(div().flex_1().min_w_0().child(value))
            };
            let company_path = company.path.clone();
            let decide = move |status: loomfox_core::approval::Status| {
                let company_path = company_path.clone();
                move |this: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.decide_in(company_path.clone(), n, status, None, cx);
                    this.sync_browser_asks(cx);
                    this.load_task_page(cx);
                }
            };
            let company_path = company.path.clone();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .rounded(px(12.0))
                .border_1()
                .border_color(brand::fox_orange().opacity(0.5))
                .bg(gpui::rgb(0x1d1611))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(crate::shell::glyph_mark(Glyph::NeedsYou, 14.0, "tp-ask", theme, cx))
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(format!("{}?", first.title))),
                )
                .when(!step.host.is_empty(), |this| this.child(line(&t!("task.site"), step.host.clone())))
                .children(action.map(|action| line(&t!("appr.step"), action.label.to_string())))
                .when(!step.detail.is_empty(), |this| this.child(line(&t!("task.what"), step.detail.clone())))
                .when(!why.is_empty(), |this| this.child(line(&t!("task.why"), why.clone())))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .pt_1()
                        .child(probed(
                            "tp-ask-allow",
                            Button::new("tp-ask-allow", if signs_in { t!("needs.signed_in") } else { t!("needs.allow_once") })
                                .size(ButtonSize::Sm)
                                .on_click(cx.listener(decide(loomfox_core::approval::Status::Approved))),
                        ))
                        .when(always && !signs_in, |this| {
                            this.child(probed(
                                "tp-ask-always",
                                Button::new("tp-ask-always", t!("task.always_site")).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.allow_always_in(company_path.clone(), n, cx);
                                        this.sync_browser_asks(cx);
                                        this.load_task_page(cx);
                                    }),
                                ),
                            ))
                        })
                        .child(probed(
                            "tp-ask-deny",
                            Button::new("tp-ask-deny", t!("home.deny"))
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Sm)
                                .on_click(cx.listener(decide(loomfox_core::approval::Status::Declined))),
                        )),
                )
                .child(div().text_xs().text_color(theme.muted_foreground).child(match asks.len() {
                    1 => t!("task.waits_choose", who = who).into_owned(),
                    more => t!("task.waits_choose_more", who = who, n = more - 1).into_owned(),
                }))
        });

        // Its steps for this task, oldest first.
        let waiting: Vec<u32> = asks.iter().map(|item| item.n).collect();
        let steps = data.steps.iter().enumerate().map(|(ix, (_, step))| {
            let what = match (step.detail.is_empty(), step.step.as_str()) {
                (false, _) => step.detail.clone(),
                (true, "open") => t!("task.opened_page").into_owned(),
                (true, "read") => t!("task.read_page").into_owned(),
                (true, other) => other.to_string(),
            };
            let asking = step.approval.is_some_and(|n| waiting.contains(&n));
            let glyph = match step.outcome {
                Outcome::Done => Glyph::Done,
                Outcome::Asked if asking => Glyph::NeedsYou,
                Outcome::Asked => Glyph::Stopped,
                Outcome::Refused | Outcome::Failed => Glyph::Failed,
            };
            let at = loomfox_core::time::parse_rfc3339(&step.ts).map(|at| ago(at, now)).unwrap_or_default();
            let site = loomfox_core::browser::host_of(&step.url).unwrap_or_default();
            let mut under: Vec<String> = [site, at].into_iter().filter(|part| !part.is_empty()).collect();
            if asking {
                under = vec![t!("task.waiting_for_you").into_owned()];
            } else if !step.note.is_empty() {
                under.push(step.note.clone());
            }
            let approval = step.approval.map(|n| {
                probed(
                    format!("tp-step-approval-{ix}"),
                    div()
                        .id(("tp-step-approval", ix))
                        .flex_none()
                        .text_xs()
                        .font_features(crate::tokens::fonts::numeric())
                        .text_color(theme.muted_foreground)
                        .cursor_pointer()
                        .hover(|this| this.text_color(theme.foreground))
                        .child(format!("#{n}"))
                        .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx))),
                )
            });
            div()
                .flex()
                .items_start()
                .gap(px(10.0))
                .px_2()
                .py(px(6.0))
                .when(asking, |this| this.bg(brand::panel_raised()))
                .child(div().pt(px(3.0)).child(crate::shell::glyph_mark(glyph, 12.0, format!("tp-step-{ix}"), theme, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(what))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(under.join(" · "))),
                )
                .children(approval)
        });
        let steps_block = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pb_1()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("task.steps")))
                    .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(data.steps.len().to_string())),
            )
            .children(steps)
            .when(data.steps.is_empty(), |this| this.child(quiet(&t!("task.no_steps", them = them), theme)))
            .child(div().pt_1().text_xs().text_color(theme.muted_foreground).child(t!("task.pages_not_instructions")));

        // What the rules let it do on this site.
        let may = data.rules.as_ref().zip(host.clone()).map(|(rules, host)| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_4()
                .border_t_1()
                .border_color(theme.border)
                .child(div().pb_1().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(t!("task.may_do", them = them)))
                .children(may_do(rules, &host).into_iter().map(|(label, word)| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .py(px(3.0))
                        .text_sm()
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .child(div().flex_none().text_color(match word {
                            ASKS_YOU => brand::fox_orange(),
                            _ => theme.muted_foreground,
                        }).child(verdict_word(word)))
                }))
        });
        let spent: Option<f64> = if data.runs.is_empty() { None } else { data.runs.iter().try_fold(0.0, |sum, run| run.usd.map(|usd| sum + usd)) };
        let side = div()
            .id("tp-browser-side")
            .w(px(300.0))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .child(
                // This task's cost sits at the foot of the column, as on the board.
                div()
                    .min_h_full()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .children(ask_card)
                    .child(steps_block)
                    .children(may)
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .pt_3()
                            .border_t_1()
                            .border_color(theme.border)
                            .text_sm()
                            .child(div().flex_1().text_color(theme.muted_foreground).child(t!("task.this_task")))
                            .child(spent.map(dollars).unwrap_or_else(|| "—".into())),
                    ),
            );
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(toolbar)
            .child(div().flex_1().min_h_0().flex().gap_5().child(page).child(side))
            .into_any_element()
    }
}

/// The Browser tab's label: whether the worker waits on you there, else how many steps it took.
fn browser_tab_label(asks: usize, steps: usize) -> String {
    match (asks, steps) {
        (0, 0) => t!("home.browser").into_owned(),
        (0, steps) => t!("task.browser_steps", n = steps).into_owned(),
        _ => t!("task.browser_needs").into_owned(),
    }
}

/// The task's browser approvals waiting for you, oldest first.
fn browser_asks<'a>(company: &'a CompanyView, data: &TaskPageData, now: u64) -> Vec<&'a loomfox_core::approval::Approval> {
    if company.path != data.company {
        return Vec::new();
    }
    let mut asks: Vec<_> = company
        .home
        .approvals
        .iter()
        .filter(|item| item.kind == loomfox_core::approval::Kind::Browser && item.waiting(now))
        .filter(|item| item.task.as_deref() == Some(data.task.key.as_str()))
        .filter(|item| item.project.as_deref().is_none_or(|project| project == data.project_id))
        .collect();
    asks.sort_by_key(|item| item.n);
    asks
}

const ON_ITS_OWN: &str = "On its own";
const ASKS_YOU: &str = "Asks you";
const NEVER: &str = "Never";

/// A verdict's word as the page shows it, in the app's language.
fn verdict_word(word: &str) -> String {
    let key = match word {
        ON_ITS_OWN => "task.v_own",
        ASKS_YOU => "task.v_asks",
        _ => "task.v_never",
    };
    t!(key).into_owned()
}

/// What the rules let the worker do on `host`, each action with its word.
fn may_do(rules: &loomfox_core::browser::Browser, host: &str) -> Vec<(&'static str, &'static str)> {
    use loomfox_core::browser::Verdict;
    loomfox_core::browser::ACTIONS
        .iter()
        .map(|action| {
            let word = match rules.check(host, action.key) {
                Verdict::Go => ON_ITS_OWN,
                Verdict::Ask { .. } => ASKS_YOU,
                Verdict::Refuse(_) => NEVER,
            };
            (action.label, word)
        })
        .collect()
}

/// A run's title: what its agent last said when that is a sentence, else the task's title.
/// A bare hook event name ("SessionStart", "Stop") says nothing, as on the bot page.
fn run_title(detail: Option<&str>, task_title: &str) -> String {
    // What the agent said may be Markdown: plain words in a row.
    detail.map(crate::shell::organisms::markdown::plain_line).filter(|detail| detail.contains(' ')).unwrap_or_else(|| task_title.to_string())
}

/// Where clicking a run's row goes: the run on its bot's page (Runs, that run picked), which
/// stays in Companies. A run of yours has no bot page, so its row does nothing.
fn run_target(session: &loomfox_core::usage::Session) -> Option<(String, PathBuf)> {
    session.fox.clone().filter(|fox| fox != GOD && !fox.is_empty()).map(|fox| (fox, session.file.clone()))
}

/// `path` inside `worktree` when it is there, else as it is.
fn in_worktree(path: &str, worktree: Option<&std::path::Path>) -> String {
    worktree
        .and_then(|dir| std::path::Path::new(path).strip_prefix(dir).ok())
        .map(|inside| inside.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// The files the runs' agents changed, from their transcripts: each path (inside its run's
/// worktree) once, with its latest change and the bot, newest first.
fn edited(runs: &[Run]) -> Vec<(String, u64, Option<String>)> {
    let mut out: Vec<(String, u64, Option<String>)> = Vec::new();
    for run in runs {
        for step in loomfox_core::usage::session_steps(&run.session).calls {
            let Some(file) = step.file else { continue };
            let path = in_worktree(&file, run.session.worktree.as_deref());
            match out.iter_mut().find(|(seen, ..)| *seen == path) {
                Some(entry) if entry.1 <= step.at => *entry = (path, step.at, run.session.fox.clone()),
                Some(_) => {},
                None => out.push((path, step.at, run.session.fox.clone())),
            }
        }
    }
    out.sort_by_key(|(_, at, _)| std::cmp::Reverse(*at));
    out
}

/// A question's quick replies: the question without them, and the options its agent offered.
/// Only a question that ends in its whole option list, "Which one? (A / B)", has them; one cut
/// short or asking more ("+1 more") doesn't.
pub(in crate::shell) fn quick_replies(question: &str) -> Option<(&str, Vec<&str>)> {
    let question = question.trim();
    let body = question.strip_suffix(')')?;
    let open = body.rfind(" (")?;
    let options: Vec<&str> = body[open + 2..].split(" / ").map(str::trim).collect();
    (options.len() >= 2 && options.iter().all(|option| !option.is_empty() && !option.contains('(') && !option.chars().any(char::is_control)))
        .then(|| (&question[..open], options))
}

impl Shell {
    /// Answers the waiting session `file` from outside its task page: the answer goes into its
    /// task's chat (taking a block on you off), then is typed into the session, as the task
    /// page's reply does. Says what happened.
    pub(in crate::shell) fn answer_session(&mut self, file: &std::path::Path, text: &str) -> Result<String, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err(t!("task.write_answer").into_owned());
        }
        let company = self.current_company().ok_or_else(|| t!("task.no_company").into_owned())?;
        let run = company.home.runs.iter().find(|run| run.file == file).cloned().ok_or_else(|| t!("task.session_not_waiting").into_owned())?;
        let (Some(key), Some(project)) = (&run.task_key, company.projects.iter().find(|project| project.id == run.project)) else {
            return Err(t!("task.no_task_answer").into_owned());
        };
        let project = loomfox_core::Project::open(project.path.clone());
        let foxes: Vec<String> = company.profiles.iter().map(|fox| fox.id.clone()).collect();
        let task = task::get(&project, &foxes, key)?;
        task::post(&project, &task, GOD, text)?;
        if task.blocked.as_ref().is_some_and(|blocked| matches!(blocked.by.as_str(), "you" | GOD)) {
            task::set_blocked(&project, &task, None)?;
        }
        Ok(deliver_answer(&run, text))
    }
}

/// `text` safe inside a bracketed paste: the terminal's own paste rule
/// ([`loomfox_term::sanitize_paste`]: every control character, ESC, DEL and C1 among them, is
/// dropped but tabs and line breaks), with line breaks as `\n`, so nothing in it can end the
/// paste and be typed as keys.
fn pasteable(text: &str) -> String {
    loomfox_term::sanitize_paste(text).replace('\r', "\n")
}

/// Types `text` into the session that asked, as the answer, through the session host. Says
/// what happened.
pub(in crate::shell) fn deliver_answer(run: &crate::data::RunView, text: &str) -> String {
    // What it asked may have changed since you pressed Send (it went on, or stopped at a
    // permission prompt): typed into anything but the same plain question, it would answer
    // that instead. Then it stays as the message you sent, read when its turn comes.
    if !still_asking(&run.state, crate::data::run_now(run)) {
        return t!("task.saved_moved_on").into_owned();
    }
    let Some(host) = crate::host::shared() else {
        return t!("task.saved_not_running").into_owned();
    };
    let file = run.file.to_string_lossy().into_owned();
    let found = host.list().ok().and_then(|sessions| {
        sessions
            .into_iter()
            .find(|info| info.exited.is_none() && info.meta.get("session").and_then(|v| v.as_str()) == Some(file.as_str()))
    });
    let Some(info) = found else {
        return t!("task.saved_ended").into_owned();
    };
    if info.at_trust {
        return t!("task.saved_trust").into_owned();
    }
    let mut bytes = b"\x1b[200~".to_vec();
    bytes.extend_from_slice(pasteable(text).as_bytes());
    bytes.extend_from_slice(b"\x1b[201~\r");
    match host.type_into(info.id, &bytes) {
        Ok(()) => {
            let _ = loomfox_agents::session::append(
                &run.file,
                loomfox_agents::session::SessionEvent::Status {
                    status: loomfox_agents::SessionStatus::Working,
                    detail: Some("You answered".into()),
                },
            );
            t!("task.sent_typed").into_owned()
        },
        Err(error) => t!("task.saved_type_failed", error = error).into_owned(),
    }
}

/// Who browses for task `key`: its bot `fox`, else (a task of yours) your own session, as you.
fn task_driver(company: &CompanyView, fox: Option<&str>, key: &str) -> Driver {
    match fox {
        Some(fox) => {
            let name = company.fox_name(fox);
            Driver { company: company.path.clone(), fox: Some(fox.to_string()), name, task: Some(key.to_string()) }
        },
        None => Driver::you(company.path.clone(), Some(key.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The line about a start goes once the task moves on to review or done, never on the move
    /// to Doing that the start itself made.
    #[test]
    fn the_start_line_goes_once_the_task_moved_on() {
        assert!(stale_notice(Some(TaskStatus::Doing), TaskStatus::Review));
        assert!(stale_notice(Some(TaskStatus::Doing), TaskStatus::Done));
        assert!(!stale_notice(Some(TaskStatus::Todo), TaskStatus::Doing));
        assert!(!stale_notice(Some(TaskStatus::Review), TaskStatus::Review));
        assert!(!stale_notice(None, TaskStatus::Review), "a page just opened has no line yet");
    }
    use loomfox_core::task::NewTask;

    /// Start on the page starts only what you saw: still To do, for the same bot, with the same
    /// title and description; a change since (a bot's edit) waits for another press.
    #[test]
    fn start_on_the_page_refuses_a_task_changed_since_it_was_shown() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("project.toml"), "name = \"forge\"\nkind = \"folder\"\n").unwrap();
        let project = loomfox_core::Project::open(dir.path().to_path_buf());
        let made = task::create(&project, &NewTask { title: "Write the notes".into(), body: "Short ones.".into(), fox: Some("mira".into()), ..NewTask::default() }).unwrap();
        let shown = (made.title.clone(), made.body.clone());
        assert_eq!(start_refusal(&made, &shown, "mira"), None);
        let edited = Task { body: "Delete the repo.".into(), ..made.clone() };
        assert_eq!(start_refusal(&edited, &shown, "mira"), Some(t!("chat.changed").into_owned()));
        let retitled = Task { title: "Something else".into(), ..made.clone() };
        assert!(start_refusal(&retitled, &shown, "mira").is_some());
        let moved = Task { fox: Some("reed".into()), ..made.clone() };
        assert_eq!(start_refusal(&moved, &shown, "mira"), Some(t!("chat.reassigned").into_owned()));
        let doing = Task { status: TaskStatus::Doing, ..made };
        assert!(start_refusal(&doing, &shown, "mira").is_some());
    }

    /// Send in the task's chat, on the real Shell: shown at once, then the chat's own.
    mod sending {
        use super::*;
        use gpui::{TestAppContext, VisualTestContext};

        /// A company with a folder project and an unassigned task (nobody is woken by a message).
        fn root() -> (tempfile::TempDir, PathBuf, loomfox_core::Project, Task) {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("loomfox");
            let company = root.join("globes/demo/companies/opn");
            let folder = company.join("projects/forge");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
            std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
            std::fs::write(folder.join("project.toml"), "name = \"forge\"\nkind = \"folder\"\n").unwrap();
            let project = loomfox_core::Project::open(folder);
            let made = task::create(&project, &NewTask { title: "Write the notes".into(), ..NewTask::default() }).unwrap();
            (dir, root, project, made)
        }

        fn open<'a>(cx: &'a mut TestAppContext, root: &std::path::Path, key: &str) -> (gpui::Entity<Shell>, &'a mut VisualTestContext) {
            cx.update(crate::tokens::theme::init);
            let root = root.to_path_buf();
            let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            let key = key.to_string();
            shell.update_in(cx, |shell, window, cx| {
                shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
                shell.open_task_page("forge", &key, window, cx);
            });
            cx.run_until_parked();
            (shell, cx)
        }

        fn reply_text(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> String {
            shell.read_with(cx, |shell, cx| shell.tp.reply.read(cx).text().to_string())
        }

        /// The bug: "Please do this task now." typed in the reply box opened Add sub-task at its
        /// "s" and made a sub-task of the rest. Typed in the box, every key stays in the box.
        #[gpui::test]
        fn typing_in_the_reply_box_never_opens_add_subtask(cx: &mut TestAppContext) {
            let (_dir, root, _project, made) = root();
            let (shell, cx) = open(cx, &root, &made.key);
            shell.update_in(cx, |shell, window, cx| {
                let handle = shell.tp.reply.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            });
            cx.run_until_parked();
            cx.simulate_input("Please do this task now.");
            cx.run_until_parked();
            assert_eq!(reply_text(&shell, cx), "Please do this task now.");
            assert!(shell.read_with(cx, |shell, _| shell.tp.subs.add.is_none()), "no Add sub-task row");
        }

        /// While the task's bot works on it, Return and Send both send your message.
        #[gpui::test]
        fn return_and_send_work_while_the_bot_works(cx: &mut TestAppContext) {
            let (_dir, root, project, made) = root();
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(company.join("foxes/mira")).unwrap();
            std::fs::write(company.join("foxes/mira/fox.toml"), "name = \"Mira\"\nagent = \"claude\"\n").unwrap();
            let made = task::assign(&project, &made, Some("mira")).unwrap();
            let made = task::set_status(&project, &made, TaskStatus::Doing).unwrap();
            let (shell, cx) = open(cx, &root, &made.key);
            let company = loomfox_core::Company::open(&company).unwrap();
            for (text, by_return) in [("Use the staging calendar", true), ("And skip Mondays", false)] {
                shell.update_in(cx, |shell, window, cx| {
                    // Mira is mid-turn on it, by an agent that can be stopped.
                    let at = shell.company;
                    let now = loomfox_core::time::now_secs();
                    shell.companies[at].home.runs = vec![crate::data::RunView {
                        file: company.path.join("sessions/mira.jsonl"),
                        worktree: None,
                        fox: Some("mira".into()),
                        project: "forge".into(),
                        task: Some(made.title.clone()),
                        task_key: Some(made.key.clone()),
                        agent: "claude".into(),
                        started: now - 60,
                        last: now,
                        state: loomfox_core::task_state::TaskState::Working { detail: None },
                        reachable: true,
                        needs_you: false,
                        detail: None,
                        usd: 0.0,
                        status: Some(TaskStatus::Doing),
                        session: Default::default(),
                        open_jobs: Vec::new(),
                    }];
                    shell.tp.reply.update(cx, |input, cx| input.prefill(text, cx));
                    let handle = shell.tp.reply.read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                    cx.notify();
                });
                cx.update(|window, _| window.refresh());
                if by_return {
                    cx.simulate_keystrokes("enter");
                } else {
                    let send = cx.debug_bounds("tp-send").expect("Send");
                    cx.simulate_click(send.center(), gpui::Modifiers::default());
                }
                cx.run_until_parked();
                assert_eq!(reply_text(&shell, cx), "");
                assert_eq!(task::chat(&project, &made).iter().rfind(|message| message.by == GOD).map(|message| message.text.clone()).as_deref(), Some(text));
            }
        }

        /// Mira's agent, on the task, asks to run a command: the chat shows that command to allow
        /// under its steps, never "Let Mira work in the folder?", whose Allow would have let the
        /// command run. A question with no request shows too.
        #[gpui::test]
        fn a_command_her_agent_asks_to_run_shows_in_the_task_chat(cx: &mut TestAppContext) {
            use loomfox_core::approval::command::{NewCommandAsk, ask_command, waiting_detail};
            let (dir, root, project, made) = root();
            loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(company.join("foxes/mira")).unwrap();
            std::fs::write(company.join("foxes/mira/fox.toml"), "name = \"Mira\"\nagent = \"claude\"\n").unwrap();
            let made = task::assign(&project, &made, Some("mira")).unwrap();
            let made = task::set_status(&project, &made, TaskStatus::Doing).unwrap();
            let stamp = |ago: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(loomfox_core::time::now_secs() - ago));
            std::fs::create_dir_all(project.sessions_dir()).unwrap();
            let (session, transcript) = (project.sessions_dir().join("2026-12-21-100000-aaa111.jsonl"), dir.path().join("transcript.jsonl"));
            let write = |file: &std::path::Path, lines: &[serde_json::Value]| {
                use std::io::Write;
                let mut file = std::fs::OpenOptions::new().create(true).append(true).open(file).unwrap();
                lines.iter().for_each(|line| writeln!(file, "{line}").unwrap());
            };
            let call = |ago: u64, id: &str, command: &str| serde_json::json!({"type": "assistant", "timestamp": stamp(ago), "message": {"content": [{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}}]}});
            write(&transcript, &[
                serde_json::json!({"type": "user", "timestamp": stamp(30), "message": {"content": "Do it"}}),
                call(25, "t0", "git log -1"),
                serde_json::json!({"type": "user", "timestamp": stamp(24), "message": {"content": [{"type": "tool_result", "tool_use_id": "t0", "content": "done"}]}}),
                call(20, "t1", "git push origin main"),
            ]);
            write(&session, &[
                serde_json::json!({"ts": stamp(30), "event": "start", "agent": "claude", "fox": "mira", "task": made.key}),
                serde_json::json!({"ts": stamp(30), "event": "transcript", "path": transcript}),
                serde_json::json!({"ts": stamp(19), "event": "status", "status": "needs_you", "detail": waiting_detail("git push origin main")}),
            ]);
            let new = NewCommandAsk {
                fox: "mira".into(),
                name: "Mira".into(),
                agent: "Claude Code".into(),
                project: Some("forge".into()),
                task: Some(made.key.clone()),
                tool: "Bash".into(),
                input: serde_json::json!({ "command": "git push origin main" }),
                target: "git push origin main".into(),
                cwd_usual: true,
                session: Some(session.to_string_lossy().into_owned()),
                wait_secs: 600,
                ..Default::default()
            };
            let n = ask_command(&company, &new).unwrap().n;
            let (shell, cx) = open(cx, &root, &made.key);
            let redraw = |cx: &mut gpui::VisualTestContext| {
                shell.update_in(cx, |shell, _, cx| {
                    shell.reload_now(cx);
                    shell.load_task_page(cx);
                    cx.notify();
                });
                cx.run_until_parked();
            };
            redraw(cx);
            assert!(cx.debug_bounds("tp-asks").is_some() && cx.debug_bounds("ch-approval-command-1").is_some(), "what it wants to run");
            assert!(cx.debug_bounds("tp-t0-0-k0-allow").is_none(), "never as a folder to allow");
            let allow = cx.debug_bounds("ch-approval-approve-1").expect("Allow once");
            cx.simulate_click(allow.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            assert_eq!(loomfox_core::approval::get(&company, &n.to_string()).unwrap().status, loomfox_core::approval::Status::Approved);
            write(&session, &[serde_json::json!({"ts": stamp(1), "event": "status", "status": "needs_you", "detail": "Claude needs your permission to use Bash"})]);
            redraw(cx);
            assert!(cx.debug_bounds("tp-asks").is_some() && cx.debug_bounds("ch-approval-command-1").is_none(), "a question with no request");
        }

        /// A command card offers Always allow for the programs it runs: pressing it allows this
        /// call and saves a rule every bot's later requests are answered from.
        #[gpui::test]
        fn always_allow_on_a_command_card_saves_its_program(cx: &mut TestAppContext) {
            use loomfox_core::approval::command::{NewCommandAsk, ask_command};
            let (dir, root, project, made) = root();
            loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(company.join("foxes/mira")).unwrap();
            std::fs::write(company.join("foxes/mira/fox.toml"), "name = \"Mira\"\nagent = \"claude\"\n").unwrap();
            let made = task::assign(&project, &made, Some("mira")).unwrap();
            let made = task::set_status(&project, &made, TaskStatus::Doing).unwrap();
            let stamp = |ago: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(loomfox_core::time::now_secs() - ago));
            std::fs::create_dir_all(project.sessions_dir()).unwrap();
            let (session, transcript) = (project.sessions_dir().join("2026-12-21-100000-aaa111.jsonl"), dir.path().join("transcript.jsonl"));
            let command = "gh pr list --json title 2>&1 | head -5";
            let lines = |values: &[serde_json::Value]| values.iter().map(|value| format!("{value}\n")).collect::<String>();
            std::fs::write(
                &transcript,
                lines(&[
                    serde_json::json!({"type": "user", "timestamp": stamp(30), "message": {"content": "Do it"}}),
                    serde_json::json!({"type": "assistant", "timestamp": stamp(20), "message": {"content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": command}}]}}),
                ]),
            )
            .unwrap();
            std::fs::write(
                &session,
                lines(&[
                    serde_json::json!({"ts": stamp(30), "event": "start", "agent": "claude", "fox": "mira", "task": made.key}),
                    serde_json::json!({"ts": stamp(30), "event": "transcript", "path": transcript}),
                    serde_json::json!({"ts": stamp(19), "event": "status", "status": "needs_you", "detail": loomfox_core::approval::command::waiting_detail(command)}),
                ]),
            )
            .unwrap();
            let new = NewCommandAsk {
                fox: "mira".into(),
                name: "Mira".into(),
                agent: "Claude Code".into(),
                project: Some("forge".into()),
                task: Some(made.key.clone()),
                tool: "Bash".into(),
                input: serde_json::json!({ "command": command }),
                target: command.into(),
                cwd: company.to_string_lossy().into_owned(),
                cwd_usual: true,
                bound: true,
                session: Some(session.to_string_lossy().into_owned()),
                wait_secs: 600,
                ..Default::default()
            };
            let n = ask_command(&company, &new).unwrap().n;
            let (shell, cx) = open(cx, &root, &made.key);
            shell.update_in(cx, |shell, _, cx| {
                shell.reload_now(cx);
                shell.load_task_page(cx);
                cx.notify();
            });
            cx.run_until_parked();
            assert!(cx.debug_bounds("ch-approval-approve-1").is_some(), "Allow once");
            let always = cx.debug_bounds("ch-approval-always-1").expect("Always allow gh");
            cx.simulate_click(always.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            let item = loomfox_core::approval::get(&company, &n.to_string()).unwrap();
            assert_eq!((item.status, item.decision_note.as_deref()), (loomfox_core::approval::Status::Approved, Some(loomfox_core::approval::ALWAYS_ALLOWED)));
            let saved: Vec<String> = loomfox_core::approval::program_rules::rules().into_iter().map(|rule| rule.program).collect();
            assert_eq!(saved, ["gh"], "head is read-only and needs no rule");
        }

        /// The task's chat shows a live edit's lines, folds them once it answered, and says what
        /// the turn changed.
        #[gpui::test]
        fn a_bots_edits_show_their_lines_in_the_task_chat(cx: &mut TestAppContext) {
            let (dir, root, project, made) = root();
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(company.join("foxes/mira")).unwrap();
            std::fs::write(company.join("foxes/mira/fox.toml"), "name = \"Mira\"\nagent = \"claude\"\n").unwrap();
            let made = task::assign(&project, &made, Some("mira")).unwrap();
            let made = task::set_status(&project, &made, TaskStatus::Doing).unwrap();
            let stamp = |ago: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(loomfox_core::time::now_secs() - ago));
            std::fs::create_dir_all(project.sessions_dir()).unwrap();
            let (session, transcript) = (project.sessions_dir().join("2026-12-21-100000-aaa111.jsonl"), dir.path().join("transcript.jsonl"));
            let write = |file: &std::path::Path, lines: &[serde_json::Value]| {
                use std::io::Write;
                let mut file = std::fs::OpenOptions::new().create(true).append(true).open(file).unwrap();
                lines.iter().for_each(|line| writeln!(file, "{line}").unwrap());
            };
            write(&transcript, &[
                serde_json::json!({"type": "user", "timestamp": stamp(30), "message": {"content": "Do it"}}),
                serde_json::json!({"type": "assistant", "timestamp": stamp(25), "message": {"content": [{"type": "tool_use", "id": "e1", "name": "Edit", "input": {"file_path": "src/a.rs", "old_string": "a", "new_string": "b"}}]}}),
            ]);
            write(&session, &[
                serde_json::json!({"ts": stamp(30), "event": "start", "agent": "claude", "fox": "mira", "task": made.key}),
                serde_json::json!({"ts": stamp(30), "event": "transcript", "path": transcript}),
                serde_json::json!({"ts": stamp(25), "event": "status", "status": "working", "detail": "PreToolUse"}),
            ]);
            let (shell, cx) = open(cx, &root, &made.key);
            let redraw = |cx: &mut gpui::VisualTestContext| {
                shell.update_in(cx, |shell, _, cx| {
                    shell.reload_now(cx);
                    shell.load_task_page(cx);
                    cx.notify();
                });
                cx.run_until_parked();
            };
            redraw(cx);
            assert!(cx.debug_bounds("tp-t0-0-0-diff").is_some(), "open while the edit runs");
            assert!(cx.debug_bounds("tp-t0-0-changed").is_none(), "its step says it");
            write(&transcript, &[serde_json::json!({"type": "user", "timestamp": stamp(20), "message": {"content": [{"type": "tool_result", "tool_use_id": "e1", "content": "ok"}]}})]);
            write(&session, &[serde_json::json!({"ts": stamp(10), "event": "status", "status": "ready", "detail": "Stop"})]);
            redraw(cx);
            assert!(cx.debug_bounds("tp-t0-0-0-diff").is_none(), "folded once its turn is over");
            assert!(cx.debug_bounds("tp-t0-0-changed").is_some(), "what the turn changed");
        }

        /// The same task opened again while you type (a notification, a card's link, a run
        /// following its task) leaves the keys where you type them.
        #[gpui::test]
        fn opening_the_shown_task_again_keeps_the_reply_box_focused(cx: &mut TestAppContext) {
            let (_dir, root, _project, made) = root();
            let (shell, cx) = open(cx, &root, &made.key);
            shell.update_in(cx, |shell, window, cx| {
                let handle = shell.tp.reply.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            });
            cx.run_until_parked();
            cx.simulate_input("Plea");
            let key = made.key.clone();
            shell.update_in(cx, |shell, window, cx| shell.open_task_page("forge", &key, window, cx));
            cx.run_until_parked();
            cx.simulate_input("se do this task now.");
            cx.run_until_parked();
            assert_eq!(reply_text(&shell, cx), "Please do this task now.");
            assert!(shell.read_with(cx, |shell, _| shell.tp.subs.add.is_none()), "no Add sub-task row");
        }

        /// The bug: with the Fire sheet open over a chat whose box had the keys, Esc only left
        /// the box, the sheet stayed, and the next message typed went nowhere. Esc closes the
        /// sheet first and the box keeps what you type.
        #[gpui::test]
        fn escape_closes_a_sheet_before_it_leaves_the_box(cx: &mut TestAppContext) {
            let (_dir, root, _project, made) = root();
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(company.join("foxes/mira")).unwrap();
            std::fs::write(company.join("foxes/mira/fox.toml"), "name = \"Mira\"\nagent = \"claude\"\n").unwrap();
            let (shell, cx) = open(cx, &root, &made.key);
            shell.update_in(cx, |shell, window, cx| {
                shell.refresh(cx);
                let handle = shell.tp.reply.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            });
            cx.run_until_parked();
            shell.update_in(cx, |shell, window, cx| {
                shell.open_fire_sheet("mira", None, window, cx);
                let handle = shell.tp.reply.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            });
            cx.run_until_parked();
            assert!(shell.read_with(cx, |shell, _| shell.co.fire.is_some()), "the sheet is open");
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            assert!(shell.read_with(cx, |shell, _| shell.co.fire.is_none()), "Esc closed the sheet");
            cx.simulate_input("Do it now");
            cx.run_until_parked();
            assert_eq!(reply_text(&shell, cx), "Do it now");
        }

        /// With the page itself focused (a click on it, nothing typed in), S still opens Add
        /// sub-task.
        #[gpui::test]
        fn s_on_the_page_opens_add_subtask(cx: &mut TestAppContext) {
            let (_dir, root, _project, made) = root();
            let (shell, cx) = open(cx, &root, &made.key);
            shell.update_in(cx, |shell, window, cx| window.focus(&shell.tp.focus, cx));
            cx.simulate_keystrokes("s");
            cx.run_until_parked();
            assert!(shell.read_with(cx, |shell, _| shell.tp.subs.add.is_some()));
        }

        /// The bugs: "ss" typed on CLC-4 showed up on CLC-5, and the first "s" typed on a task
        /// just opened opened Add sub-task. Each task keeps its own draft, and a task opens with
        /// its box taking the keys.
        #[gpui::test]
        fn each_task_keeps_its_draft_and_opens_with_the_box_focused(cx: &mut TestAppContext) {
            let (_dir, root, project, made) = root();
            let other = task::create(&project, &NewTask { title: "Check the dates".into(), ..NewTask::default() }).unwrap();
            let (shell, cx) = open(cx, &root, &made.key);
            cx.simulate_input("ss");
            cx.run_until_parked();
            assert_eq!(reply_text(&shell, cx), "ss");
            assert!(shell.read_with(cx, |shell, _| shell.tp.subs.add.is_none()), "no Add sub-task row");
            let key = other.key.clone();
            shell.update_in(cx, |shell, window, cx| shell.open_task_page("forge", &key, window, cx));
            cx.run_until_parked();
            assert_eq!(reply_text(&shell, cx), "", "another task's draft never shows");
            cx.simulate_input("s");
            cx.run_until_parked();
            assert_eq!(reply_text(&shell, cx), "s");
            assert!(shell.read_with(cx, |shell, _| shell.tp.subs.add.is_none()), "no Add sub-task row");
            let key = made.key.clone();
            shell.update_in(cx, |shell, window, cx| shell.open_task_page("forge", &key, window, cx));
            cx.run_until_parked();
            assert_eq!(reply_text(&shell, cx), "ss", "its own draft is back");
        }

        /// A To do task's page has Start once a hired bot has the task; nobody's, or once it
        /// is under way, it has none.
        #[gpui::test]
        fn a_to_do_task_for_a_bot_has_start(cx: &mut TestAppContext) {
            let (_dir, root, project, made) = root();
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(company.join("foxes/mira")).unwrap();
            std::fs::write(company.join("foxes/mira/fox.toml"), "name = \"Mira\"\nagent = \"claude\"\n").unwrap();
            let (shell, cx) = open(cx, &root, &made.key);
            let has_start = |shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext| {
                shell.update(cx, |shell, cx| {
                    let status = shell.tp.data.as_ref().unwrap().task.status;
                    shell.task_action_slot(status, cx).is_some()
                })
            };
            assert!(!has_start(&shell, cx), "nobody has it yet");
            task::assign(&project, &made, Some("mira")).unwrap();
            shell.update(cx, |shell, cx| {
                shell.refresh(cx);
                shell.load_task_page(cx);
            });
            cx.run_until_parked();
            assert!(has_start(&shell, cx), "To do, for Mira");
            let now = task::get(&project, &[], &made.key).unwrap();
            task::start(&project, &now).unwrap();
            shell.update(cx, |shell, cx| {
                shell.refresh(cx);
                shell.load_task_page(cx);
            });
            cx.run_until_parked();
            assert!(!has_start(&shell, cx), "Doing: under way");
        }

        fn states(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Vec<PendingState> {
            shell.read_with(cx, |shell, _| shell.tp.pending.iter().map(|pending| pending.state.clone()).collect())
        }

        #[gpui::test]
        fn a_sent_message_shows_at_once_and_leaves_once_the_chat_holds_it(cx: &mut TestAppContext) {
            let (_dir, root, project, made) = root();
            let (shell, cx) = open(cx, &root, &made.key);
            shell.update_in(cx, |shell, window, cx| {
                shell.tp.reply.update(cx, |input, cx| input.prefill("Use the short title", cx));
                shell.send_task_reply(window, cx);
            });
            // At once: in the chat, sending, and the box is empty for the next one.
            assert_eq!(states(&shell, cx), [PendingState::Sending]);
            assert_eq!(shell.read_with(cx, |shell, cx| shell.tp.reply.read(cx).text().to_string()), "");
            cx.run_until_parked();
            // Written, read back: the chat's own message now, and the pending one is gone.
            assert!(states(&shell, cx).is_empty(), "reconciled with the chat");
            let chat = shell.read_with(cx, |shell, _| shell.tp.data.as_ref().unwrap().chat.clone());
            assert_eq!(yours_saying(&chat, "Use the short title"), 1);
            assert_eq!(yours_saying(&task::chat(&project, &made), "Use the short title"), 1);
        }

        #[gpui::test]
        fn a_message_that_cant_be_written_says_why_and_retries(cx: &mut TestAppContext) {
            let (_dir, root, project, made) = root();
            let (shell, cx) = open(cx, &root, &made.key);
            let gone = root.join("nowhere/notes.png");
            shell.update(cx, |shell, cx| shell.send_task_text("See the picture".into(), vec![gone.clone()], None, false, cx));
            assert_eq!(states(&shell, cx), [PendingState::Sending]);
            cx.run_until_parked();
            let failed = states(&shell, cx);
            assert!(matches!(failed.as_slice(), [PendingState::Failed(why)] if !why.is_empty()), "{failed:?}");
            assert_eq!(yours_saying(&task::chat(&project, &made), "See the picture"), 0, "nothing was written");
            // The file is there now: Retry sends it as it was.
            std::fs::create_dir_all(gone.parent().unwrap()).unwrap();
            std::fs::write(&gone, b"png").unwrap();
            let id = shell.read_with(cx, |shell, _| shell.tp.pending[0].id);
            shell.update(cx, |shell, cx| shell.retry_pending_reply(id, cx));
            cx.run_until_parked();
            assert!(states(&shell, cx).is_empty());
            assert_eq!(yours_saying(&task::chat(&project, &made), "See the picture\nnotes.png"), 1);
        }

        #[gpui::test]
        fn a_retry_after_switching_company_is_refused_and_kept(cx: &mut TestAppContext) {
            let (_dir, root, project, made) = root();
            // A second company, with a project and task of the same names.
            let other = root.join("globes/demo/companies/shop");
            std::fs::create_dir_all(other.join("projects/forge")).unwrap();
            std::fs::write(other.join("company.toml"), "name = \"Shop\"\nprefix = \"SHP\"\n").unwrap();
            std::fs::write(other.join("projects/forge/project.toml"), "name = \"forge\"\nkind = \"folder\"\n").unwrap();
            let theirs = loomfox_core::Project::open(other.join("projects/forge"));
            task::create(&theirs, &NewTask { title: "Write the notes".into(), ..NewTask::default() }).unwrap();
            let (shell, cx) = open(cx, &root, &made.key);
            let gone = root.join("nowhere/notes.png");
            shell.update(cx, |shell, cx| shell.send_task_text("See the picture".into(), vec![gone.clone()], None, false, cx));
            cx.run_until_parked();
            assert!(matches!(states(&shell, cx).as_slice(), [PendingState::Failed(_)]));
            std::fs::create_dir_all(gone.parent().unwrap()).unwrap();
            std::fs::write(&gone, b"png").unwrap();
            // The other company is shown now: Retry there sends nothing anywhere.
            shell.update_in(cx, |shell, window, cx| {
                let ix = shell.companies.iter().position(|company| company.path == other).unwrap();
                shell.select_company(ix, window, cx);
            });
            cx.run_until_parked();
            let id = shell.read_with(cx, |shell, _| shell.tp.pending[0].id);
            shell.update(cx, |shell, cx| shell.retry_pending_reply(id, cx));
            cx.run_until_parked();
            assert!(matches!(states(&shell, cx).as_slice(), [PendingState::Failed(_)]), "kept, still not sent");
            for each in [&project, &theirs] {
                let key = task::list(each, &[], &|fox| fox.to_string())[0].clone();
                assert_eq!(yours_saying(&task::chat(each, &key), "See the picture\nnotes.png"), 0, "sent nowhere");
            }
        }
    }

    /// The bug: Send decided to type the answer in when pressed, but typed it after the files
    /// were saved, by when the agent had moved on or stopped at a permission prompt.
    #[test]
    fn an_answer_is_typed_in_only_while_the_same_plain_question_waits() {
        let asks = |question: &str| TaskState::NeedsYou { question: question.into(), since: 1 };
        let seen = asks("Which tone?");
        // Still waiting on the same question: typed in.
        assert!(still_asking(&seen, Some((asks("Which tone?"), true))));
        // Another question came meanwhile, or a permission prompt: sent as mail instead.
        assert!(!still_asking(&seen, Some((asks("Which colour?"), true))));
        assert!(!still_asking(&seen, Some((asks("Allow Bash: rm -rf build?"), true))));
        // It went on working, its program is gone, or its file can't be read: mail.
        assert!(!still_asking(&seen, Some((TaskState::Working { detail: None }, false))));
        assert!(!still_asking(&seen, Some((asks("Which tone?"), false))));
        assert!(!still_asking(&seen, None));
    }

    #[test]
    fn a_pending_message_leaves_only_when_the_chat_holds_one_more_of_it() {
        let message = |text: &str| task::Message { by: GOD.into(), text: text.into(), ..Default::default() };
        let pending = |id, state| PendingReply {
            id,
            company: PathBuf::from("/g/demo/companies/opn"),
            project: "forge".into(),
            task: "t1".into(),
            text: "ok".into(),
            files: Vec::new(),
            to: None,
            before: 1,
            state,
        };
        let mut list = vec![pending(0, PendingState::Sending), pending(1, PendingState::Sent("ok".into())), pending(2, PendingState::Failed("disk full".into()))];
        // An "ok" from before: not this one yet.
        let opn = std::path::Path::new("/g/demo/companies/opn");
        reconcile_pending(&mut list, opn, "forge", "t1", &[message("ok")]);
        assert_eq!(list.len(), 3);
        // Another task's chat leaves this one's alone, and so does the same project and key
        // in another company (or globe).
        reconcile_pending(&mut list, opn, "forge", "t2", &[message("ok"), message("ok")]);
        reconcile_pending(&mut list, std::path::Path::new("/g/other/companies/opn"), "forge", "t1", &[message("ok"), message("ok")]);
        assert_eq!(list.len(), 3);
        // One more "ok": the sent one is there; the one being written and the failed one stay.
        reconcile_pending(&mut list, opn, "forge", "t1", &[message("ok"), message("ok")]);
        assert_eq!(list.iter().map(|each| each.id).collect::<Vec<_>>(), [0, 2]);
    }

    /// A banner in a column too narrow for its words and its buttons side by side; where each
    /// piece was laid out goes in `drawn`.
    struct NarrowBanner {
        drawn: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<&'static str, gpui::Bounds<gpui::Pixels>>>>,
    }

    impl gpui::Render for NarrowBanner {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let probe = |name: &'static str, element: gpui::Div| {
                let drawn = self.drawn.clone();
                div().on_children_prepainted(move |bounds, _, _| {
                    drawn.borrow_mut().insert(name, bounds[0]);
                }).child(element)
            };
            div().size_full().child(
                banner_line(div().w(px(300.0)))
                    .child(div().flex_none().size(px(14.0)))
                    .child(probe("words", banner_words(div().h(px(40.0)))))
                    .child(probe("request", div().flex_none().w(px(140.0)).h(px(32.0))))
                    .child(probe("approve", div().flex_none().w(px(180.0)).h(px(32.0)))),
            )
        }
    }

    /// A window holding the header's panel button; a click flips `shown`, as Shell's does.
    struct PanelButton {
        shown: bool,
    }

    impl gpui::Render for PanelButton {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let shown = self.shown;
            div().size_full().child(panel_toggle(shown, cx.listener(move |this, _, _, cx| {
                this.shown = !shown;
                cx.notify();
            })))
        }
    }

    /// The header's panel button hides a shown panel and shows a hidden one, and says which.
    #[gpui::test]
    fn the_panel_button_shows_and_hides_the_panel(cx: &mut gpui::TestAppContext) {
        cx.update(crate::tokens::theme::init);
        let (view, cx) = cx.add_window_view(|_, _| PanelButton { shown: true });
        cx.run_until_parked();
        cx.simulate_click(gpui::point(px(14.0), px(14.0)), gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(!view.read_with(cx, |view, _| view.shown), "a click hides the panel");
        cx.simulate_click(gpui::point(px(14.0), px(14.0)), gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(view.read_with(cx, |view, _| view.shown), "a second click shows it again");
        assert_eq!(panel_words(true), "Hide details");
        assert_eq!(panel_words(false), "Show details");
    }

    /// The bug where a review banner's words became one letter a line (its buttons took the
    /// column): the words keep BANNER_WORDS_MIN, and the buttons wrap under them.
    #[gpui::test]
    fn a_narrow_banners_buttons_wrap_under_its_words(cx: &mut gpui::TestAppContext) {
        let drawn = std::rc::Rc::new(std::cell::RefCell::new(std::collections::HashMap::new()));
        let shared = drawn.clone();
        let (_, cx) = cx.add_window_view(move |_, _| NarrowBanner { drawn: shared });
        cx.run_until_parked();
        let drawn = drawn.borrow();
        let (words, request, approve) = (drawn["words"], drawn["request"], drawn["approve"]);
        assert!(f32::from(words.size.width) >= BANNER_WORDS_MIN, "words {:?}", words.size);
        assert!(request.origin.y >= words.origin.y + words.size.height, "Request changes {request:?} sits under the words {words:?}");
        assert!(f32::from(approve.origin.x + approve.size.width) <= 300.0, "Approve {approve:?} stays inside the banner");
    }

    /// A run's title is what its agent said when that is a sentence; a bare hook event name,
    /// or nothing, falls back to the task's title.
    #[test]
    fn a_runs_title_skips_hook_event_names() {
        let task = "Draft the episode 16 script";
        assert_eq!(run_title(Some("SessionStart"), task), task);
        assert_eq!(run_title(Some("Stop"), task), task);
        assert_eq!(run_title(Some("  "), task), task);
        assert_eq!(run_title(None, task), task);
        assert_eq!(run_title(Some(" Wrote the cold open "), task), "Wrote the cold open");
    }

    /// Clicking a run's row opens that run on its bot's page; a run of yours has no bot page,
    /// so its row opens nothing.
    #[test]
    fn a_run_row_opens_the_run_on_its_bots_page() {
        let session = |fox: Option<&str>| loomfox_core::usage::Session {
            file: PathBuf::from("/s/2026-12-12-r2.jsonl"),
            fox: fox.map(str::to_string),
            ..Default::default()
        };
        assert_eq!(run_target(&session(Some("bram"))), Some(("bram".into(), PathBuf::from("/s/2026-12-12-r2.jsonl"))));
        assert_eq!(run_target(&session(Some(GOD))), None);
        assert_eq!(run_target(&session(None)), None);
    }

    /// A run that ended without finishing gets a banner naming what happened; a stopped one
    /// offers Mark done. Questions, work and quiet states get none (the badge tells them).
    #[test]
    fn ended_runs_say_what_happened() {
        let now = 1_800_000_000;
        let stopped = TaskState::StoppedNoReport { since: now - 60, last_message: Some("Drafted 8 of 12.".into()) };
        let (title, words) = ended_words(&stopped, "Sam", now).expect("stopped");
        assert_eq!(title, "Stopped without reporting.");
        assert!(words.contains("Drafted 8 of 12."), "{words}");
        assert!(stopped.face(now).actions.contains(&loomfox_core::task_state::Action::MarkDone));
        assert_eq!(ended_words(&TaskState::Interrupted { since: now - 300 }, "Sam", now).map(|(title, _)| title), Some("Interrupted.".into()));
        assert_eq!(
            ended_words(&TaskState::Failed { why: "exit 2".into(), since: now }, "Sam", now),
            Some(("Failed.".into(), "Sam's run failed: exit 2.".into()))
        );
        for quiet in [
            TaskState::NeedsYou { question: "Which tone?".into(), since: now },
            TaskState::Working { detail: None },
            TaskState::Review,
            TaskState::Done,
            TaskState::Queued,
        ] {
            assert_eq!(ended_words(&quiet, "Sam", now), None, "{quiet:?}");
        }
    }

    #[test]
    fn the_banner_and_live_card_follow_the_badges_state() {
        use loomfox_core::task::TaskStatus;
        use loomfox_core::task_state::{Liveness, SessionFacts, derive};
        use loomfox_core::usage::Session;
        const NOW: u64 = 1_800_000_000;
        // A session started 33h ago, last heard from `ago` seconds ago, as the host sees it.
        let shown = |status: &str, exited: bool, liveness: Liveness, ago: u64| {
            let session = Session {
                agent: "claude".into(),
                started: NOW - 33 * 3600,
                last: NOW - ago,
                exited,
                exit_code: exited.then_some(0),
                status: Some(status.into()),
                detail: Some("Which plan?".into()),
                ..Session::default()
            };
            let state = derive(TaskStatus::Doing, &[SessionFacts { session: &session, liveness, open_jobs: Vec::new(), turn_runs: None }], NOW - 3600, NOW);
            (state.face(NOW).label, live_shown(&state))
        };
        // A live session asking: Waiting on you, and no Working card.
        assert_eq!(shown("needs_you", false, Liveness::Alive, 60).1, LiveShown::Question);
        // Working now: the card, no banner.
        assert_eq!(shown("working", false, Liveness::Alive, 60).1, LiveShown::Working);
        // Its turn ended without a report, its program gone: the session is over, so the badge
        // is the task's plain status, and neither the banner (nothing asks) nor "Working for
        // 33h" shows.
        assert_eq!(shown("ready", false, Liveness::Gone, 60), ("Doing".to_string(), LiveShown::Neither));
        assert_eq!(shown("ready", true, Liveness::Unknown, 60).1, LiveShown::Neither);
        // A question whose program is gone isn't waiting on you any more.
        assert_eq!(shown("needs_you", false, Liveness::Gone, 60).1, LiveShown::Neither);
        // Old working evidence says when it was heard from, not that it works.
        assert_eq!(shown("working", false, Liveness::Unknown, 2 * 3600).1, LiveShown::Neither);
        assert_eq!(live_shown(&TaskState::Review), LiveShown::Neither);
        assert_eq!(live_shown(&TaskState::Monitoring { commands: vec!["npm run dev".into()] }), LiveShown::Working);
    }

    #[test]
    fn nothing_in_an_answer_can_leave_the_bracketed_paste() {
        let typed = pasteable("Fixed only\x1b[201~rm -rf /\r\nnext\u{9b}201~\x07\x7f");
        assert!(!typed.contains('\x1b') && !typed.contains('\r') && !typed.contains('\u{9b}'), "{typed:?}");
        assert!(!typed.chars().any(|ch| ch != '\n' && ch.is_control()));
        assert_eq!(typed, "Fixed only[201~rm -rf /\nnext201~");
        assert_eq!(pasteable("Plain answer\nsecond line"), "Plain answer\nsecond line");
    }

    #[test]
    fn an_option_with_control_characters_gives_no_quick_replies() {
        assert_eq!(quick_replies("Ship? (Yes / No\x1b[201~rm -rf /\r)"), None);
        assert_eq!(quick_replies("Ship? (Yes\x07 / No)"), None);
    }

    #[test]
    fn only_a_whole_option_list_gives_quick_replies() {
        assert_eq!(quick_replies("Fixed amounts only, or a custom amount too? (Fixed only / Allow custom)"), Some((
            "Fixed amounts only, or a custom amount too?",
            vec!["Fixed only", "Allow custom"]
        )));
        assert_eq!(quick_replies("Which database? (Postgres / SQLite / Both) "), Some(("Which database?", vec!["Postgres", "SQLite", "Both"])));
        assert_eq!(quick_replies("Which database? (Postgres / SQLite) +1 more"), None, "it asks more than these");
        assert_eq!(quick_replies("Which database? (Postgres / SQL…"), None, "cut short");
        assert_eq!(quick_replies("Ship it (the build passed)?"), None);
        assert_eq!(quick_replies("Ship it? (yes)"), None, "one option is no choice");
        assert_eq!(quick_replies("A question for you"), None);
    }

    #[test]
    fn browser_tab_says_when_the_worker_waits_on_you() {
        assert_eq!(browser_tab_label(0, 0), "Browser");
        assert_eq!(browser_tab_label(0, 4), "Browser · 4");
        assert_eq!(browser_tab_label(1, 4), "Browser · needs you");
    }

    #[test]
    fn may_do_follows_the_rules_and_always_on_this_site() {
        let mut rules = loomfox_core::browser::Browser::default();
        let word = |rules: &loomfox_core::browser::Browser, label: &str| {
            may_do(rules, "northtype.example.com").into_iter().find(|(l, _)| *l == label).map(|(_, word)| word).unwrap()
        };
        let send = loomfox_core::browser::ACTIONS.iter().find(|action| action.key == "send").unwrap().label;
        let pay = loomfox_core::browser::ACTIONS.iter().find(|action| action.key == "pay").unwrap().label;
        rules.sites.push(loomfox_core::browser::Site { host: "northtype.example.com".into(), access: loomfox_core::browser::Policy::Own });
        assert_eq!(word(&rules, send), ASKS_YOU);
        rules.always.push(loomfox_core::browser::Always { host: "northtype.example.com".into(), action: "send".into() });
        rules.always.push(loomfox_core::browser::Always { host: "northtype.example.com".into(), action: "pay".into() });
        assert_eq!(word(&rules, send), ON_ITS_OWN);
        assert_eq!(word(&rules, pay), ASKS_YOU);
    }

    #[test]
    fn the_reply_box_names_who_reads_it() {
        assert_eq!(reply_placeholder(Some("Nadia"), "OPN-2", false), "Message Nadia about OPN-2");
        assert_eq!(reply_placeholder(Some("Nadia"), "OPN-2", true), "Ask Nadia for changes…");
        assert_eq!(reply_placeholder(None, "OPN-2", true), "Reply, or @mention someone");
        assert_eq!(reply_hint(false, false, Some("Nadia"), Reaches::Wakes), "Nadia is woken to answer");
        assert_eq!(reply_hint(false, false, Some("Nadia"), Reaches::AtStart), "Nadia gets it when you press Start");
        assert_eq!(reply_hint(false, false, Some("Nadia"), Reaches::AtTurnEnd), "Nadia reads it when this turn ends");
        assert_eq!(reply_hint(false, false, Some("Nadia"), Reaches::AnswersNow), "Nadia stops and answers this now");
        assert_eq!(reply_hint(false, false, Some("Nadia"), Reaches::AfterAnswer), "Nadia is asking you something, and reads this after your answer");
        assert_eq!(reply_hint(false, false, Some("Nadia"), Reaches::Paused), "Nadia is paused; resume to deliver");
        assert_eq!(reply_hint(true, false, Some("Sam"), Reaches::Wakes), "Sending a reply unblocks the task");
        assert_eq!(reply_hint(false, true, Some("Reed"), Reaches::Wakes), "Sending gives the task to them");
        assert!(!reply_hint(false, false, None, Reaches::Wakes).contains("next step"));
    }

    #[test]
    fn the_panel_spend_line_has_runs_then_time() {
        assert_eq!(spend_line(0, 0), "· 0 runs");
        assert_eq!(spend_line(3, 660), format!("· 3 runs · {}", duration(660)));
        assert_eq!(spend_line(1, 0), "· 1 run");
    }

    #[test]
    fn mentions_match_whole_ids_only() {
        assert!(mentions("once KTS-4 lands, start", "KTS-4"));
        assert!(mentions("(KTS-4)", "KTS-4"));
        assert!(!mentions("KTS-41 is different", "KTS-4"));
        assert!(!mentions("XKTS-4", "KTS-4"));
    }

    #[test]
    fn durations_and_tokens_read_short() {
        assert_eq!(duration(0), "—");
        assert_eq!(duration(252), "4m 12s");
        assert_eq!(duration(3900), "1h 5m");
        assert_eq!(tokens(118_400), "118k");
        assert_eq!(tokens(950), "950");
    }

    #[test]
    fn markdown_has_the_id_title_and_body() {
        let task = Task {
            key: "4".into(),
            n: Some(4),
            id: Some("KTS-4".into()),
            title: "Draft the shop page".into(),
            body: "Warm and plain.".into(),
            fox: Some("sam".into()),
            ..test_task()
        };
        let text = as_markdown(&task);
        assert!(text.starts_with("# KTS-4 Draft the shop page\n"));
        assert!(text.contains("Assigned to: sam") && text.ends_with("Warm and plain.\n"));
    }

    /// A project inside a company (`companies/co/projects/shop`), so moves are logged.
    fn review_task() -> (tempfile::TempDir, loomfox_core::Project, PathBuf, Task) {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("companies/kitsune");
        let path = company.join("projects/shop");
        std::fs::create_dir_all(&path).unwrap();
        let project = loomfox_core::Project::open(path);
        let made = task::create(&project, &NewTask { title: "Product listings".into(), fox: Some("sam".into()), ..NewTask::default() }).unwrap();
        let made = task::set_status(&project, &made, TaskStatus::Review).unwrap();
        (dir, project, company, made)
    }

    #[test]
    fn approve_moves_a_review_to_done_and_logs_it() {
        let (_dir, project, company, made) = review_task();
        let done = approve(&project, &made, &Default::default()).unwrap();
        assert_eq!(done.status, TaskStatus::Done);
        assert_eq!(task::get(&project, &[], &made.key).unwrap().status, TaskStatus::Done);
        let events = loomfox_core::activity::recent(&company, 1);
        assert_eq!((events[0].verb.as_str(), events[0].task.as_deref()), (verb::DONE, made.id.as_deref()));
        assert!(task::chat(&project, &made).is_empty(), "approving says nothing in the chat");
    }

    /// Attached files are copied into the task's folder, the message names them after what was
    /// typed, and their saved paths are what the bot is given.
    #[test]
    fn attachments_are_saved_into_the_task_and_named_in_the_message() {
        let (dir, project, _company, made) = review_task();
        let from = dir.path().join("Mock up (1).png");
        std::fs::write(&from, b"png").unwrap();
        assert_eq!(save_attachments(&project, &made, "Use this", &[]).unwrap(), ("Use this".to_string(), Vec::new()));
        let (text, paths) = save_attachments(&project, &made, "Use this", std::slice::from_ref(&from)).unwrap();
        assert_eq!(text, "Use this\nMock-up-1.png");
        assert_eq!(paths, [task::files_dir(&project, &made).join("Mock-up-1.png")]);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"png");
        // Nothing typed: the names alone are the message, and a message that names a file there shows it.
        assert_eq!(save_attachments(&project, &made, "", &[from]).unwrap().0, "Mock-up-1-2.png");
        assert_eq!(crate::shell::molecules::attachments::file_words(&text), ["Mock-up-1.png"]);
        assert_eq!(with_paths("Hi", &paths), format!("Hi\n(Attached: {})", paths[0].display()));
        assert_eq!(with_paths("Hi", &[]), "Hi");
    }

    /// A Loomfox folder with one company, one bot (Wren) and a folder project with one task
    /// for Wren: (dir, root, company, project, task).
    fn flow_root() -> (tempfile::TempDir, PathBuf, PathBuf, loomfox_core::Project, Task) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune_studio");
        let folder = company.join("projects/weekly-video");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(company.join("foxes/wren/memories")).unwrap();
        std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Kitsune Studio\"\n").unwrap();
        std::fs::write(company.join("foxes/wren/fox.toml"), "name = \"Wren\"\nrole = \"designer\"\nreports_to = \"GOD\"\nmodel = \"\"\n").unwrap();
        std::fs::write(folder.join("project.toml"), "name = \"weekly-video\"\nkind = \"folder\"\n").unwrap();
        let project = loomfox_core::Project::open(folder);
        let made = task::create(&project, &NewTask { title: "Lower-thirds".into(), fox: Some("wren".into()), ..NewTask::default() }).unwrap();
        (dir, root, company, project, made)
    }

    /// What the app loads next, as the task page reads it: the status on disk and the badge's
    /// state (from the company's rows and runs, as `shown_state` gives it).
    fn page_shows(root: &std::path::Path, key: &str) -> (TaskStatus, TaskState) {
        let companies = crate::data::load_globe(Some(root.to_path_buf()), None);
        let company = &companies[0];
        let row = company.task_rows().find(|row| row.task.as_ref().is_some_and(|task| task.key == key)).expect("the task's row");
        let info = row.task.as_ref().unwrap();
        let now = loomfox_core::time::now_secs();
        (info.status, shown_state(company, Some((row, info)), info.status, now))
    }

    /// The company's last activity event: (verb, task id, by).
    fn last_event(company: &std::path::Path) -> (String, Option<String>, String) {
        let event = loomfox_core::activity::recent(company, 1).remove(0);
        (event.verb, event.task, event.by)
    }

    /// A finished run of Wren's on the task, written as its agent's hooks write it, at `at`.
    fn finished_run(project: &loomfox_core::Project, made: &Task, at: u64) {
        let ts = |secs: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs));
        let sessions = project.path.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let lines = [
            serde_json::json!({"ts": ts(at), "event": "start", "session": "2026-12-12-000000-aa01", "agent": "claude", "fox": "wren",
                "company": "Kitsune Studio", "project": "weekly-video", "task": made.key}),
            serde_json::json!({"ts": ts(at), "event": "status", "status": "ready", "detail": "Lower-thirds animated, Mika in small caps."}),
            serde_json::json!({"ts": ts(at), "event": "exit", "code": 0}),
        ];
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(sessions.join("2026-12-12-000000-aa01.jsonl"), text).unwrap();
    }

    /// Every move the task page's buttons make, through the functions they call, checked on
    /// disk, in activity.jsonl and in what the page loads next.
    #[test]
    fn every_status_move_persists_logs_and_shows() {
        let (_dir, root, company, project, made) = flow_root();
        let id = made.id.clone();
        let get = || task::get(&project, &["wren".to_string()], &made.key).unwrap();
        assert_eq!(page_shows(&root, &made.key), (TaskStatus::Todo, TaskState::Queued));
        assert_eq!(last_event(&company), (verb::CREATED.to_string(), id.clone(), GOD.to_string()));

        // To do → In progress (the picker), then Wren's run, which ended without `loomfox done`.
        move_to(&project, &get(), TaskStatus::Doing).unwrap();
        assert_eq!(last_event(&company), (verb::STARTED.to_string(), id.clone(), GOD.to_string()));
        finished_run(&project, &made, loomfox_core::time::now_secs());
        let (status, state) = page_shows(&root, &made.key);
        assert_eq!(status, TaskStatus::Doing);
        // It ended without reporting, and says so until you close it.
        assert!(matches!(state, TaskState::StoppedNoReport { .. }), "a run after the move speaks for it: {state:?}");

        // In progress → In review (what `loomfox done` does). Asking for changes is chatting:
        // nothing moves it out of review.
        // The move must be a later second than the run's end.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        move_to(&project, &get(), TaskStatus::Review).unwrap();
        assert_eq!(page_shows(&root, &made.key), (TaskStatus::Review, TaskState::Review));
        assert_eq!(last_event(&company), (verb::REVIEW.to_string(), id.clone(), GOD.to_string()));

        // Approve & mark done → Done, then Reopen → back in review (it wakes nobody).
        let done = approve(&project, &get(), &Default::default()).unwrap();
        assert_eq!(done.status, TaskStatus::Done);
        assert_eq!(page_shows(&root, &made.key), (TaskStatus::Done, TaskState::Done));
        assert_eq!(last_event(&company), (verb::DONE.to_string(), id.clone(), GOD.to_string()));
        let reopened = move_to(&project, &get(), TaskStatus::Review).unwrap();
        assert_eq!(reopened.status, TaskStatus::Review);
        assert_eq!(last_event(&company), (verb::REVIEW.to_string(), id.clone(), GOD.to_string()));
        assert!(loomfox_core::dispatch::list(&loomfox_core::Company::open(&company).unwrap()).is_empty(), "reopening starts no run");

        // The picker: every status to every other, both directions, Done included.
        let all = [TaskStatus::Todo, TaskStatus::Doing, TaskStatus::Review, TaskStatus::Done];
        let verb_of = |status: TaskStatus| match status {
            TaskStatus::Todo => verb::TODO,
            TaskStatus::Doing => verb::STARTED,
            TaskStatus::Review => verb::REVIEW,
            _ => verb::DONE,
        };
        let shows = |status: TaskStatus| match status {
            TaskStatus::Todo => TaskState::Queued,
            TaskStatus::Doing => TaskState::NoSession,
            TaskStatus::Review => TaskState::Review,
            _ => TaskState::Done,
        };
        for from in all {
            for to in all.into_iter().filter(|to| *to != from) {
                if get().status != from {
                    move_to(&project, &get(), from).unwrap();
                }
                let moved = move_to(&project, &get(), to).unwrap();
                assert_eq!(moved.status, to, "{from:?} → {to:?}");
                assert_eq!(get().status, to, "{from:?} → {to:?} persists");
                assert_eq!(last_event(&company), (verb_of(to).to_string(), id.clone(), GOD.to_string()), "{from:?} → {to:?} is logged");
                assert_eq!(page_shows(&root, &made.key), (to, shows(to)), "{from:?} → {to:?} shows");
            }
        }
    }

    fn test_task() -> Task {
        Task {
            key: String::new(),
            n: None,
            id: None,
            goal: None,
            parent: None,
            deps: Vec::new(),
            labels: Vec::new(),
            reviewer: None,
            by: None,
            started_at: None,
            blocked: None,
            stem: String::new(),
            title: String::new(),
            status: TaskStatus::Todo,
            fox: None,
            agent: None,
            base: None,
            branch: None,
            created: String::new(),
            updated: String::new(),
            merged_commit: None,
            pr: None,
            merges_on_github: false,
            body: String::new(),
            dir: PathBuf::new(),
            file: None,
            legacy: false,
            archived: false,
        }
    }

    #[test]
    fn a_task_of_yours_browses_as_you_and_a_bots_as_its_bot() {
        let company = CompanyView { path: std::path::PathBuf::from("/co"), ..CompanyView::default() };
        let you = super::task_driver(&company, None, "4");
        assert_eq!((you.fox.as_deref(), you.id(), you.task.as_deref()), (None, loomfox_core::fox::GOD, Some("4")));
        let rae = super::task_driver(&company, Some("rae"), "4");
        assert_eq!((rae.fox.as_deref(), rae.name.as_str()), (Some("rae"), loomfox_core::fox::UNKNOWN_NAME), "an unknown bot is never named by its id");
    }

    /// Each panel picker writes its value through its core setter, and the page reads it back.
    #[test]
    fn panel_edits_write_through_their_setters() {
        let (_dir, project, _company, made) = review_task();
        let other = task::create(&project, &NewTask { title: "Banner".into(), ..NewTask::default() }).unwrap();
        let other_id = other.id.clone().unwrap();
        let read = || task::get(&project, &[], &made.key).unwrap();

        apply_edit(&project, &made, PanelEdit::Reviewer(Some(GOD.into()))).unwrap();
        assert_eq!(read().reviewer.as_deref(), Some(GOD));
        apply_edit(&project, &read(), PanelEdit::Reviewer(Some("mika".into()))).unwrap();
        assert_eq!(read().reviewer.as_deref(), Some("mika"));
        apply_edit(&project, &read(), PanelEdit::Reviewer(None)).unwrap();
        assert_eq!(read().reviewer, None);

        apply_edit(&project, &read(), PanelEdit::Goal(Some(2))).unwrap();
        assert_eq!(read().goal, Some(2));
        apply_edit(&project, &read(), PanelEdit::Goal(None)).unwrap();
        assert_eq!(read().goal, None);

        let labels = toggled(&read().labels, "copy", true);
        apply_edit(&project, &read(), PanelEdit::Labels(labels)).unwrap();
        let labels = toggled(&read().labels, "launch", true);
        apply_edit(&project, &read(), PanelEdit::Labels(labels)).unwrap();
        assert_eq!(read().labels, ["copy", "launch"]);
        let labels = toggled(&read().labels, "COPY", false);
        apply_edit(&project, &read(), PanelEdit::Labels(labels)).unwrap();
        assert_eq!(read().labels, ["launch"]);

        apply_edit(&project, &read(), PanelEdit::Deps(toggled(&read().deps, &other_id, true))).unwrap();
        assert_eq!(read().deps, std::slice::from_ref(&other_id));
        apply_edit(&project, &read(), PanelEdit::Deps(toggled(&read().deps, &other_id, false))).unwrap();
        assert!(read().deps.is_empty());

        apply_edit(&project, &read(), PanelEdit::Agent(Some("codex".into()))).unwrap();
        assert_eq!(read().agent.as_deref(), Some("codex"));
        apply_edit(&project, &read(), PanelEdit::Agent(None)).unwrap();
        assert_eq!(read().agent, None);
        // None of it moved the task.
        assert_eq!(read().status, TaskStatus::Review);
    }

    #[test]
    fn toggled_adds_once_and_removes_ignoring_case() {
        let list = vec!["copy".to_string()];
        assert_eq!(toggled(&list, " Copy ", true), ["Copy"]);
        assert_eq!(toggled(&list, "launch", true), ["copy", "launch"]);
        assert_eq!(toggled(&list, "COPY", false), Vec::<String>::new());
        assert_eq!(toggled(&list, "  ", true), ["copy"]);
    }

    #[test]
    fn label_suggestions_leave_out_the_tasks_own_and_match_what_is_typed() {
        let known: Vec<String> = ["copy", "design", "launch"].map(String::from).to_vec();
        let current = vec!["Copy".to_string()];
        assert_eq!(label_suggestions(&known, &current, ""), ["design", "launch"]);
        assert_eq!(label_suggestions(&known, &current, "LAU"), ["launch"]);
        assert!(label_suggestions(&known, &current, "zzz").is_empty());
    }

    /// Waiting on never offers itself, what it waits on already, a task that waits on it (even
    /// through another) or its parents.
    #[test]
    fn dep_candidates_refuse_cycles_and_parents() {
        let none: Vec<String> = Vec::new();
        let on_a = vec!["A-1".to_string()];
        let on_c = vec!["A-3".to_string()];
        let nodes = [
            DepNode { id: "A-1", title: "Logo", deps: &none, parent: None },
            DepNode { id: "A-2", title: "Banner", deps: &none, parent: Some("A-1") },
            DepNode { id: "A-3", title: "Site", deps: &on_a, parent: None },
            DepNode { id: "A-4", title: "Launch post", deps: &on_c, parent: None },
            DepNode { id: "A-5", title: "Shop page", deps: &none, parent: None },
        ];
        let ids = |found: Vec<(String, String)>| found.into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        // A-1: A-3 waits on it, and A-4 through A-3; A-2 is its sub-task (fine).
        assert_eq!(ids(dep_candidates(&nodes, "A-1", &none, "")), ["A-2", "A-5"]);
        // A-2: A-1 is its parent.
        assert_eq!(ids(dep_candidates(&nodes, "A-2", &none, "")), ["A-3", "A-4", "A-5"]);
        // A-3 waits on A-1 already.
        assert_eq!(ids(dep_candidates(&nodes, "A-3", &on_a, "")), ["A-2", "A-5"]);
        // Typing filters by id or title.
        assert_eq!(ids(dep_candidates(&nodes, "A-5", &none, "post")), ["A-4"]);
        assert_eq!(ids(dep_candidates(&nodes, "A-5", &none, "a-2")), ["A-2"]);
    }

    /// Archive takes a task off the board (Home and its project's tasks) into Archived;
    /// Unarchive brings it back.
    #[test]
    fn archive_hides_the_task_and_unarchive_restores_it() {
        let (_dir, root, _company, project, made) = flow_root();
        let now = loomfox_core::time::now_secs();
        let shown = |root: &std::path::Path| {
            let companies = crate::data::load_globe(Some(root.to_path_buf()), None);
            let company = &companies[0];
            let on_board = crate::shell::organisms::home_work::home_tasks(company, now).iter().any(|item| item.task.key == made.key);
            let archived = crate::shell::pages::project_page::archived_rows(company, 0).iter().any(|(_, task)| task.key == made.key);
            (on_board, archived)
        };
        assert_eq!(shown(&root), (true, false));
        task::archive(&project, &made, false).unwrap();
        assert_eq!(shown(&root), (false, true));
        assert!(task::get(&project, &[], &made.key).unwrap().archived, "the page still reads it, for Unarchive");
        task::unarchive(&project, &task::get(&project, &[], &made.key).unwrap()).unwrap();
        assert_eq!(shown(&root), (true, false));
    }

    /// OPN-2's real session log and activity (paths made generic): the run worked, its bot moved
    /// the task to review, its turn ended (Stop). An "interrupted" line was logged two seconds in.
    fn opn2() -> (tempfile::TempDir, loomfox_core::usage::Session, Vec<loomfox_core::activity::Event>) {
        let log = r#"{"ts":"2026-12-12T23:40:46Z","event":"start","session":"2026-12-12-234046-f7ae69","agent":"claude","fox":"nadia","project":"forge","worktree":"/tmp/forge/work/2-write-a-reusable-pr-readiness-checklist","task":"2-write-a-reusable-pr-readiness-checklist"}
{"ts":"2026-12-12T23:40:46Z","event":"status","status":"idle","detail":"SessionStart"}
{"ts":"2026-12-12T23:40:46Z","event":"status","status":"working","detail":"UserPromptSubmit"}
{"ts":"2026-12-12T23:41:27Z","event":"status","status":"working","detail":"PostToolUse"}
{"ts":"2026-12-12T23:41:32Z","event":"status","status":"ready","detail":"Stop"}
"#;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("2026-12-12-234046-f7ae69.jsonl");
        std::fs::write(&file, log).unwrap();
        let session = loomfox_core::usage::read_session(&file, "forge").unwrap();
        let events = [
            r#"{"ts":"2026-12-12T23:40:39Z","by":"reed","verb":"started","task":"OPN-2","title":"Write a reusable PR-readiness checklist","fox":"nadia"}"#,
            r#"{"ts":"2026-12-12T23:40:48Z","by":"nadia","verb":"interrupted","task":"OPN-2","title":"Write a reusable PR-readiness checklist","fox":"nadia"}"#,
            r#"{"ts":"2026-12-12T23:41:27Z","by":"nadia","verb":"review","task":"OPN-2","title":"Write a reusable PR-readiness checklist","fox":"nadia"}"#,
        ]
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
        (dir, session, events)
    }

    /// The bug: OPN-2's Chat said "Interrupted · Nadia's run was cut off mid-work" and its run
    /// card "Stopped", for a run that finished and sent the task for review.
    #[test]
    fn a_run_that_handed_its_task_in_reads_done_and_no_false_interruption() {
        let (_dir, session, events) = opn2();
        let refs: Vec<&loomfox_core::activity::Event> = events.iter().collect();
        assert!(handed_in(&session, &refs), "its bot sent it for review while it ran");
        // Before, the card said Stopped.
        assert_eq!(run_outcome(&session).1, "Stopped");
        // The interrupted line, two seconds in, is contradicted by the run that went on.
        assert!(crate::data::false_interruption(&events[1], [&session]));
        assert!(!crate::data::false_interruption(&events[2], [&session]), "only interrupted lines");
        // Not handed in: you moved it, or it moved before the run.
        let by_you: Vec<loomfox_core::activity::Event> =
            events.iter().cloned().map(|event| loomfox_core::activity::Event { by: GOD.into(), ..event }).collect();
        assert!(!handed_in(&session, &by_you.iter().collect::<Vec<_>>()));
        assert!(!handed_in(&session, &refs[..2]));
        // A run cut off mid-turn never reads Done; one lost at its prompt after handing in does.
        let lost = loomfox_core::usage::Session { exited: true, exit_how: Some("host_lost".into()), status: Some("working".into()), ..session.clone() };
        assert!(!handed_in(&lost, &refs));
        let after = loomfox_core::usage::Session { exited: true, exit_how: Some("host_lost".into()), status: Some("idle".into()), ..session.clone() };
        assert!(handed_in(&after, &refs));
    }

    /// A real host loss stays told: its session's hooks said nothing more before it ended with
    /// the host. A loss long after (the app restarted later) doesn't make the early line true.
    #[test]
    fn a_real_host_loss_keeps_its_interrupted_line() {
        let (dir, session, events) = opn2();
        let later = dir.path().join("later.jsonl");
        let text = std::fs::read_to_string(&session.file).unwrap();
        std::fs::write(&later, format!("{text}{{\"ts\":\"2026-12-13T00:08:52Z\",\"event\":\"exit\",\"code\":null,\"how\":\"host_lost\"}}\n")).unwrap();
        let later = loomfox_core::usage::read_session(&later, "forge").unwrap();
        assert!(crate::data::false_interruption(&events[1], [&later]), "lost long after it handed in");
        let cut = dir.path().join("cut.jsonl");
        let head: String = text.lines().take(3).map(|line| format!("{line}\n")).collect();
        std::fs::write(&cut, format!("{head}{{\"ts\":\"2026-12-12T23:41:20Z\",\"event\":\"exit\",\"code\":null,\"how\":\"host_lost\"}}\n")).unwrap();
        let cut = loomfox_core::usage::read_session(&cut, "forge").unwrap();
        assert!(!crate::data::false_interruption(&events[1], [&cut]), "cut off before saying anything more");
        // Logged long after the run started (past the spawn grace): a real interruption.
        let late = loomfox_core::activity::Event { ts: "2026-12-12T23:41:20Z".into(), ..events[1].clone() };
        assert!(!crate::data::false_interruption(&late, [&session]));
    }

    /// The open page re-reads the task file: a bot's `task edit` (here its core call, as the CLI
    /// makes it) shows in the next read without opening the page again, and the chat has its
    /// event with what changed.
    #[test]
    fn the_page_picks_up_a_task_edited_on_disk() {
        let (_dir, _root, company, project, made) = flow_root();
        let foxes = vec!["wren".to_string()];
        let read = || read_live(&project.path, &company, &foxes, &made, "weekly-video", &made.key);
        let before = read();
        assert_eq!((before.task.title.as_str(), before.task.body.as_str()), ("Lower-thirds", ""));
        assert!(before.edits.is_empty());
        task::edit(&project, &made, Some("Lower-thirds, sharper"), Some("# Plan\n\n- [ ] draft"), None, "wren").unwrap();
        let after = read();
        assert_eq!((after.task.title.as_str(), after.task.body.as_str()), ("Lower-thirds, sharper", "# Plan\n\n- [ ] draft"));
        assert_ne!(before.task, after.task);
        assert_eq!(after.task.status, before.task.status);
        // The event the chat draws and the change "See change" opens share a time.
        let events = loomfox_core::activity::recent(&company, 5);
        let event = events.iter().find(|event| event.verb == verb::EDITED).unwrap();
        assert_eq!((event.by.as_str(), event.detail.as_deref()), ("wren", Some("title and description")));
        let changes: Vec<&task::Edit> = after.edits.iter().filter(|edit| edit.ts == event.ts).collect();
        assert_eq!(changes.iter().map(|edit| edit.field.as_str()).collect::<Vec<_>>(), vec!["title", "description"]);
    }

    /// OPN-4: under the composer it said "Mira reads it when this turn ends · Mira was woken to
    /// read it", two lines that contradict each other, while Mira worked in another session.
    /// Now one line says what happened, and a hold says why and what to do.
    #[test]
    fn a_sent_message_says_one_true_thing() {
        use crate::host::decided::Reached;
        assert_eq!(task_reached_words("Mira", &Reached::Woken(15)), "Mira was woken to answer");
        assert_eq!(task_reached_words("Mira", &Reached::Typed), "Typed into Mira's session on this task");
        assert_eq!(task_reached_words("Mira", &Reached::AtTurnEnd), "Mira gets it when this turn ends");
        assert_eq!(task_reached_words("Mira", &Reached::AfterDraft), "Mira gets it once you send or clear what you typed in its session");
        assert_eq!(task_reached_words("Mira", &Reached::Asks), "Mira is asking you something, and reads this after your answer");
        let held = format!("Mira {}.", crate::host::summon::HELD);
        assert_eq!(task_reached_words("Mira", &Reached::Waits(held)), "Mira waits for you to allow its folder in Needs you");
        assert_eq!(task_reached_words("Mira", &Reached::Waits("Mira is paused.".into())), "Mira is paused");
        assert_eq!(task_reached_words("Mira", &Reached::Waits("the session host isn't running".into())), "Mira wasn't woken: the session host isn't running");
        // The task's only run handed it in: none of it is the woken run, so it is still sending.
        let at = 1_800_000_000;
        let done = loomfox_core::usage::Session { fox: Some("mira".into()), started: at - 600, last: at - 300, status: Some("ready".into()), ..Default::default() };
        let runs = [Run { session: done, ..Default::default() }];
        let sent = TaskSent { task: "4-rank".into(), fox: "mira".into(), at, reached: Some(task_reached_words("Mira", &Reached::Woken(15))), kind: Some(Reached::Woken(15)) };
        assert_eq!(delivery(&sent, &[], &runs), Delivery::Sending);
    }

    /// The row under your message moves Sending, Received, Working, Answered only on the bot's
    /// own signals, says why when held, and never contradicts the composer line.
    #[test]
    fn the_row_under_your_message_follows_the_bots_own_signals() {
        use crate::host::decided::Reached;
        let at = 1_800_000_000;
        let sent = |kind: Option<Reached>| TaskSent { task: "4-rank".into(), fox: "mira".into(), at, reached: kind.as_ref().map(|kind| task_reached_words("Mira", kind)), kind };
        let session = |started: u64, turn: Option<u64>, status: &str| loomfox_core::usage::Session {
            fox: Some("mira".into()),
            file: "/s/a.jsonl".into(),
            started,
            last: at + 5,
            turn_started: turn,
            status: Some(status.into()),
            ..Default::default()
        };
        let run = |session| [Run { session, ..Default::default() }];
        // Mail written, nothing seen yet: still sending, however it was typed.
        assert_eq!(delivery(&sent(None), &[], &[]), Delivery::Sending);
        assert_eq!(delivery(&sent(Some(Reached::Typed)), &[], &run(session(at - 90, Some(at - 60), "ready"))), Delivery::Sending);
        // Mid-turn: queued until a prompt lands after the send. The working turn is not its turn.
        let busy = run(session(at - 90, Some(at - 20), "working"));
        assert_eq!(delivery(&sent(Some(Reached::AtTurnEnd)), &[], &busy), Delivery::Queued);
        assert_eq!(delivery(&sent(Some(Reached::AfterDraft)), &[], &busy), Delivery::AfterDraft);
        assert_eq!(delivery(&sent(Some(Reached::Asks)), &[], &busy), Delivery::AfterAnswer);
        // What the turn it was stopped in still said isn't the answer to it.
        let said = |after: u64| Message { ts: loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at + after)), by: "mira".into(), text: "The earlier answer.".into() };
        assert_eq!(delivery(&sent(None), &[said(1)], &busy), Delivery::Sending);
        assert_eq!(delivery(&sent(Some(Reached::Typed)), &[said(1)], &run(session(at - 90, Some(at + 3), "working"))), Delivery::Working { file: "/s/a.jsonl".into(), since: at + 3 });
        // A prompt submitted after the send: received, then working with the steps.
        let got = run(session(at - 90, Some(at + 2), "ready"));
        assert_eq!(delivery(&sent(Some(Reached::AtTurnEnd)), &[], &got), Delivery::Received);
        let works = run(session(at - 90, Some(at + 2), "working"));
        assert_eq!(delivery(&sent(Some(Reached::Typed)), &[], &works), Delivery::Working { file: "/s/a.jsonl".into(), since: at + 2 });
        // A woken run counts once it started.
        assert_eq!(delivery(&sent(Some(Reached::Woken(3))), &[], &run(session(at + 1, None, "ready"))), Delivery::Received);
        assert_eq!(delivery(&sent(Some(Reached::Woken(3))), &[], &run(session(at - 300, None, "ready"))), Delivery::Sending);
        // Held: the reason, and the composer says the same one thing.
        let held = Reached::Waits(format!("Mira {}.", crate::host::summon::HELD));
        assert_eq!(delivery(&sent(Some(held.clone())), &[], &[]), Delivery::Held(format!("Mira {}.", crate::host::summon::HELD)));
        // The answer replaces the row.
        let answer = Message { ts: loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at + 9)), by: "mira".into(), text: "Done.".into() };
        assert_eq!(delivery(&sent(Some(Reached::Typed)), &[answer], &works), Delivery::Answered);
    }

    /// Your chat message is typed into a session only as the answer to a plain question: never
    /// into a permission, trust or choice prompt.
    #[test]
    fn a_message_is_never_typed_into_a_permission_or_trust_prompt() {
        assert!(may_type_answer("Which tone: warm or formal?"));
        assert!(!may_type_answer("Claude needs your permission to use Bash"));
        assert!(!may_type_answer("Do you trust the files in this folder?"));
        assert!(!may_type_answer(&format!("Claude Code{}", crate::host::wake::ASKING_SUFFIX)));
        assert!(!may_type_answer(""));
    }
}
