//! A task's own page, in Companies mode: what it is, where it stands, its chat and runs, what
//! it links to, and a panel of its properties (`]` shows or hides it). Every task id and task
//! row opens it; Back returns to where it was opened from. The layout follows ideas from
//! Paperclip's issue page; none of its code is used.

use std::path::PathBuf;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight, SharedString, StyledText, Window,
    div, prelude::*, px, relative,
};
use loomfox_core::activity::verb;
use loomfox_core::fox::GOD;
use loomfox_core::task::{self, Message, NewTask, Task, TaskStatus};
use loomfox_core::usage::Run;

use crate::shell::templates::companies::{Page, dollars, limit_usd, quiet};
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::organisms::home_work::row_state;
use crate::shell::organisms::selectable_text;
use crate::shell::molecules::task_state::{glyph_badge, glyph_word, run_outcome, state_badge};
use loomfox_core::task_state::TaskState;
use loomfox_core::time::{age, ago};
use crate::shell::pages::onboarding::probed;
use crate::shell::Shell;
use crate::shell::molecules::foxes::LinkLook;
use crate::tokens::brand;
use crate::data::{CompanyView, TaskRow, WorktreeRow};
use crate::tokens::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, COPY, ELLIPSIS, icon};
use crate::shell::organisms::terminal_view::Launch;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::kbd::Kbd;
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

/// What the page loads off the UI thread when it opens, and again after a change.
pub(in crate::shell) struct TaskPageData {
    pub project_id: String,
    pub task: Task,
    pub chat: Vec<Message>,
    /// Changes to its title and description, oldest first, for "See change".
    pub detail_edits: Vec<task::Edit>,
    pub runs: Vec<Run>,
    /// Its sub-tasks' runs, for the total with sub-tasks.
    pub child_runs: Vec<Run>,
    /// Files its branch changed against its base; None when that can't be known.
    pub files: Option<Vec<(String, usize, usize)>>,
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
}

pub(in crate::shell) struct TaskPageUi {
    /// The task shown: its project's id and its key there.
    pub target: Option<(String, String)>,
    /// Where Back goes.
    pub back: Page,
    pub data: Option<TaskPageData>,
    pub loading: bool,
    pub tab: TaskTab,
    pub panel: bool,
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
    pub reply_to_menu: bool,
    /// The + menu of the chat box is open.
    pub attach_menu: bool,
    /// Who a reply goes to; None: the task's worker.
    pub reply_to: Option<String>,
    pub history: usize,
    /// The live run's steps, from its transcript: (its session file, what it did), read on every
    /// refresh while the page is shown.
    pub live: Option<(PathBuf, loomfox_core::usage::Steps)>,
    pub reply: Entity<TextInput>,
    /// Files held in the chat box (picked, dropped or pasted), sent with the next message.
    pub files: Vec<PathBuf>,
    pub subtask: Option<Entity<TextInput>>,
    /// Mark waiting on…: what it waits on you for, being typed.
    pub block: Option<Entity<TextInput>>,
    /// Request changes: the note for its bot, being typed (Enter sends it back).
    pub send_back: Option<(Entity<TextInput>, gpui::Subscription)>,
    pub notice: Option<String>,
    /// The edit line ("Mira updated the description", by its time) whose change is open.
    pub change_open: Option<String>,
    /// The message you last sent from the chat, while the line under the composer tells of it.
    pub sent: Option<TaskSent>,
    pub focus: FocusHandle,
}

impl TaskPageUi {
    pub fn new(cx: &mut gpui::App) -> Self {
        Self {
            target: None,
            back: Page::Home,
            data: None,
            loading: false,
            tab: TaskTab::Chat,
            panel: true,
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
            reply_to_menu: false,
            attach_menu: false,
            reply_to: None,
            history: 0,
            live: None,
            reply: cx.new(|cx| Textarea::new(cx).bare().placeholder(reply_placeholder(None))),
            subtask: None,
            block: None,
            send_back: None,
            notice: None,
            change_open: None,
            sent: None,
            files: Vec::new(),
            focus: cx.focus_handle(),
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
        1..60 => format!("{secs}s"),
        60..3600 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}

/// "118k", "950".
pub(in crate::shell) fn tokens(n: u64) -> String {
    if n >= 1000 { format!("{}k", (n + 500) / 1000) } else { n.to_string() }
}

/// Lines added and removed in one file's unified diff.
fn line_counts(diff: &str) -> (usize, usize) {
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

/// The reply box's placeholder: "Reply to Sam", or an @mention prompt when no bot has the task.
fn reply_placeholder(to: Option<&str>) -> String {
    match to {
        Some(name) => format!("Reply to {name}"),
        None => "Reply, or @mention someone".into(),
    }
}

/// How a message in the task's chat reaches the bot it goes to, as far as the page can tell
/// before it is sent (`loomfox_core::decided::task_message` does the rest).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reaches {
    /// Nothing of the bot's runs: one is woken with it.
    Wakes,
    /// A run of the bot is mid-turn: it reads it when that turn ends.
    AtTurnEnd,
    /// The bot is paused: nothing starts until it is resumed.
    Paused,
}

/// The line beside the reply's recipient: what sending does, truthfully.
fn reply_hint(on_you: bool, reassigning: bool, to: Option<&str>, reaches: Reaches) -> String {
    match (on_you, reassigning, to) {
        (true, _, _) => "Sending a reply unblocks the task".into(),
        (false, true, _) => "Sending gives the task to them".into(),
        (false, false, Some(name)) => match reaches {
            Reaches::Wakes => format!("{name} is woken to answer"),
            Reaches::AtTurnEnd => format!("{name} reads it when this turn ends"),
            Reaches::Paused => format!("{name} is paused; resume to deliver"),
        },
        (false, false, None) => "Nobody has this task: it stays in the chat".into(),
    }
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
enum Delivery {
    /// Loomfox is still reaching the bot, or the bot hasn't shown it got the message.
    Sending,
    /// Its session is mid-turn: it reads the message when that turn ends.
    Queued,
    /// Its session took the message in; no step yet.
    Received,
    /// Its session works on it since `since`.
    Working { file: std::path::PathBuf, since: u64 },
    /// Nothing started, and why.
    Held(String),
    /// The bot's answer is in the chat.
    Answered,
}

fn delivery(sent: &TaskSent, chat: &[Message], runs: &[Run]) -> Delivery {
    use crate::host::decided::Reached;
    if chat.iter().any(|message| message.by == sent.fox && loomfox_core::time::parse_rfc3339(&message.ts).is_some_and(|at| at >= sent.at)) {
        return Delivery::Answered;
    }
    if let Some(Reached::Waits(why)) = &sent.kind {
        return Delivery::Held(why.clone());
    }
    // Its run since the message: the one woken with it, or the live one it was given to.
    let run = runs
        .iter()
        .map(|run| &run.session)
        .filter(|session| session.fox.as_deref() == Some(sent.fox.as_str()) && !session.exited && session.last + 2 >= sent.at)
        .max_by_key(|session| session.started);
    let confirmed = run.filter(|session| session.turn_started.is_some_and(|at| at >= sent.at) || (matches!(sent.kind, Some(Reached::Woken(_))) && session.started >= sent.at));
    match (confirmed, run) {
        (Some(session), _) if session.status.as_deref() == Some("working") => {
            Delivery::Working { file: session.file.clone(), since: session.turn_started.unwrap_or(session.started).max(sent.at) }
        },
        (Some(_), _) => Delivery::Received,
        (None, Some(_)) if matches!(sent.kind, Some(Reached::AtTurnEnd)) => Delivery::Queued,
        _ => Delivery::Sending,
    }
}

/// The line under the composer after you sent: answered once the bot's answer is in the chat;
/// while its run works on it, "Working for 5s" (#121's words); else how it reached the bot.
/// How a task-chat message reached its bot, in one line under the composer: what happened, or
/// exactly why nothing started and what to do.
fn task_reached_words(name: &str, reached: &crate::host::decided::Reached) -> String {
    use crate::host::decided::Reached;
    match reached {
        Reached::Typed => format!("Typed into {name}'s session on this task"),
        Reached::AtTurnEnd => format!("{name} gets it when this turn ends"),
        Reached::Woken(_) => format!("{name} was woken to answer"),
        // The start's own words name the bot and the way out ("Mira waits for you to allow its
        // folder in Needs you.").
        Reached::Waits(why) if why.starts_with(name) => why.trim_end_matches('.').to_string(),
        Reached::Waits(why) => format!("{name} wasn't woken: {}", why.trim_end_matches('.')),
    }
}

fn sent_line(name: &str, sent: &TaskSent, chat: &[Message], runs: &[Run], now: u64) -> String {
    let delivery = delivery(sent, chat, runs);
    match &delivery {
        Delivery::Answered => return format!("{name} answered"),
        Delivery::Working { since, .. } => return format!("{name} · {} {}", Glyph::Working.word(), duration(now.saturating_sub(*since))),
        _ => {},
    }
    let asking = runs.iter().map(|run| &run.session).any(|session| {
        session.fox.as_deref() == Some(sent.fox.as_str()) && !session.exited && session.last + 2 >= sent.at && session.status.as_deref() == Some("needs_you")
    });
    match (&sent.reached, asking) {
        (_, true) => format!("{name} asks you something in its terminal"),
        (Some(reached), _) => reached.clone(),
        (None, _) => format!("Reaching {name}…"),
    }
}

/// Copies `held` into the task's files folder (named so a message can name them) and gives the
/// message with their names after what was typed, and their saved paths.
fn save_attachments(project: &loomfox_core::Project, task: &Task, typed: &str, held: &[PathBuf]) -> Result<(String, Vec<PathBuf>), String> {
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

/// Whether a question a session waits on may get your chat message typed in as its answer: a
/// plain question, never a permission, trust or choice prompt (typing there would answer it).
fn may_type_answer(question: &str) -> bool {
    let lower = question.to_lowercase();
    !question.trim().is_empty()
        && !crate::host::wake::is_asking(question)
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
    target: (String, String),
}

/// The task as its file now has it, with its chat, its detail changes and its runs. A task that
/// can't be read for a moment (mid-write elsewhere) keeps what is shown.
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
        target: (project_id.to_string(), key.to_string()),
    }
}

/// A change as lines: `-` for what went, `+` for what came, ` ` for what stayed, by the longest
/// run of lines both have.
fn line_diff(before: &str, after: &str) -> Vec<(char, String)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    let mut same = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            same[i][j] = if a[i] == b[j] { same[i + 1][j + 1] + 1 } else { same[i + 1][j].max(same[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push((' ', a[i].to_string()));
            (i, j) = (i + 1, j + 1);
        } else if i < a.len() && (j == b.len() || same[i + 1][j] >= same[i][j + 1]) {
            out.push(('-', a[i].to_string()));
            i += 1;
        } else {
            out.push(('+', b[j].to_string()));
            j += 1;
        }
    }
    out
}

/// How many lines of a change "See change" shows.
const CHANGE_LINES: usize = 80;

/// What a bot changed in the task, as the lines that went and came.
fn change_view(changes: &[&task::Edit], ix: usize, mono: &SharedString, theme: &Theme) -> AnyElement {
    use crate::shell::organisms::diff_view::{added_bg, added_fg, removed_bg, removed_fg};
    div()
        .id(("tp-change", ix))
        .flex()
        .flex_col()
        .gap_2()
        .children(changes.iter().map(|edit| {
            let lines = line_diff(&edit.before, &edit.after);
            let more = lines.len().saturating_sub(CHANGE_LINES);
            div()
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.border)
                .py_1()
                .font_family(mono.clone())
                .text_xs()
                .children(lines.into_iter().take(CHANGE_LINES).map(|(mark, text)| {
                    let (bg, fg) = match mark {
                        '+' => (Some(added_bg()), added_fg()),
                        '-' => (Some(removed_bg()), removed_fg()),
                        _ => (None, theme.muted_foreground),
                    };
                    div()
                        .flex()
                        .gap_2()
                        .px_2()
                        .text_color(fg)
                        .when_some(bg, |this, bg| this.bg(bg))
                        .child(div().flex_none().w(px(10.0)).child(mark.to_string()))
                        .child(div().min_w_0().flex_1().child(if text.is_empty() { " ".to_string() } else { text }))
                }))
                .when(more > 0, |this| this.child(div().px_2().text_color(theme.muted_foreground).child(format!("… {more} more lines"))))
        }))
        .into_any_element()
}

fn spend_line(runs: usize, runtime: u64) -> String {
    let runs = crate::shell::templates::companies::plural(runs, "run", "runs");
    if runtime == 0 { format!("· {runs}") } else { format!("· {runs} · {}", duration(runtime)) }
}

/// A property's empty value ("None", "Nothing"), quieter than a set one.
fn quiet_value(text: &'static str) -> AnyElement {
    div().text_color(gpui::rgb(0x6f6e72)).child(text).into_any_element()
}

/// An outlined pill button, as the boards draw secondary actions ("+ Sub-task", "Properties").
fn ghost_pill(theme: &Theme) -> gpui::Div {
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

/// A chat line for an event where the task's agent asked, stopped without reporting, was
/// interrupted or failed: its task-state shape and the words after the shape's own word
/// ("Needs you · Sam asked: Which tone?"). None for any other event.
fn state_event(event: &str, worker: &str, detail: Option<&str>) -> Option<(Glyph, String)> {
    let detail = detail.map(str::trim).filter(|detail| !detail.is_empty());
    Some(match (event, detail) {
        (verb::ASKED, Some(question)) => (Glyph::NeedsYou, format!("{worker} asked: {question}")),
        (verb::ASKED, None) => (Glyph::NeedsYou, format!("{worker} asked you something")),
        (verb::STOPPED, _) => (Glyph::Stopped, format!("{worker} stopped without reporting")),
        (verb::INTERRUPTED, _) => (Glyph::Interrupted, format!("{worker}'s run was cut off mid-work")),
        (verb::FAILED, Some(why)) => (Glyph::Failed, format!("{worker}'s run failed: {why}")),
        (verb::FAILED, None) => (Glyph::Failed, format!("{worker}'s run failed")),
        _ => return None,
    })
}

/// A run card's second line: who ran it, how long (to the end of its last turn), its tokens
/// and its cost, from the company's usage lines.
fn run_meta(who: &str, run: &loomfox_core::usage::Run) -> String {
    let cost = run.usd.map(dollars).unwrap_or_else(|| "—".into());
    let toks = match (run.input, run.output) {
        (Some(input), Some(output)) => format!("{} tokens", tokens(input + output + run.cached.unwrap_or(0))),
        _ => "— tokens".into(),
    };
    format!("{who} · {} · {toks} · {cost}", duration(run.session.ran_for()))
}

/// A working run card's second line: "Mira · Working 5s", timed from its turn's start.
fn working_line(who: &str, session: &loomfox_core::usage::Session, now: u64) -> String {
    let since = session.turn_started.unwrap_or(session.started);
    format!("{who} · {} {}", Glyph::Working.word(), duration(now.saturating_sub(since)))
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
            "Stopped without reporting.".into(),
            match last_message.as_deref().map(str::trim).filter(|said| !said.is_empty()) {
                Some(said) => format!("{worker}'s turn ended without a report. It last said: “{said}”"),
                None => format!("{worker}'s turn ended without a report. Reply to keep it going, or mark it done."),
            },
        ),
        TaskState::Interrupted { since } => (
            "Interrupted.".into(),
            format!("{worker}'s run was cut off mid-work {}. Its terminal is in Code (top bar).", ago(*since, now)),
        ),
        TaskState::Failed { why, .. } => ("Failed.".into(), format!("{worker}'s run failed: {why}.")),
        _ => return None,
    })
}

/// A button on the ended-run banner: the first is the chalk pill, the rest outlined.
fn banner_button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    if primary {
        probed(id, crate::shell::pages::onboarding::pill_button(id, label.into(), false, on_click).flex_none().whitespace_nowrap())
    } else {
        probed(id, Button::new(id, label).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(on_click))
    }
}

/// The line under "Ready for your review.": its report's first paragraph, else what its last run
/// said it did, else only that its bot sent it. Only what the task has; nothing made up.
fn review_words(worker: Option<&str>, report: Option<&str>, last_run: Option<&str>, task_title: &str) -> String {
    let said = report
        .and_then(|report| report.split("\n\n").map(str::trim).find(|part| !part.is_empty()))
        .map(|part| part.lines().map(str::trim).collect::<Vec<_>>().join(" "))
        .or_else(|| Some(run_title(last_run, task_title)).filter(|line| line != task_title));
    match (worker, said) {
        (Some(worker), Some(said)) => format!("{worker}: {said}"),
        (None, Some(said)) => said,
        (Some(worker), None) => format!("{worker} sent this for your review."),
        (None, None) => "This was sent for your review.".into(),
    }
}

/// "3 files changed · +40 −2", for the files its branch changed against its base.
fn files_line(files: &[(String, usize, usize)]) -> String {
    let (added, removed) = files.iter().fold((0, 0), |(a, r), (_, added, removed)| (a + added, r + removed));
    format!("{} · +{added} −{removed}", crate::shell::templates::companies::plural(files.len(), "file changed", "files changed"))
}

/// The Properties status picker's move: to `status` as it stands, from any status (Done
/// included), logged with that status's verb.
pub(in crate::shell) fn move_to(project: &loomfox_core::Project, task: &Task, status: TaskStatus) -> Result<Task, String> {
    task::set_status(project, task, status)
}

/// Approve: the task moves to Done as it stands, which logs "done" as `loomfox task move <task>
/// done` does. Nothing is merged or removed (Code's Merge does that).
pub(in crate::shell) fn approve(project: &loomfox_core::Project, task: &Task) -> Result<Task, String> {
    task::set_status(project, task, TaskStatus::Done)
}

/// Send back: the note goes in the task's chat from you, as a reply does (its bot reads it
/// there), and the task moves back to In progress, which logs "started" as `loomfox task move
/// <task> doing` does.
pub(in crate::shell) fn send_back(project: &loomfox_core::Project, task: &Task, note: &str) -> Result<Task, String> {
    let note = note.trim();
    if note.is_empty() {
        return Err("Say what to change first.".into());
    }
    task::post(project, task, GOD, note)?;
    task::set_status(project, task, TaskStatus::Doing)
}

/// Starting the task's bot again after Send back: on which task, as which bot, in which
/// worktree, with what prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct Relaunch {
    pub task_key: String,
    pub fox: Option<String>,
    pub dir: PathBuf,
    pub prompt: String,
}

/// The prompt a sent-back task's bot starts with: that it was sent back, then your note.
pub(in crate::shell) fn send_back_prompt(task: &Task, note: &str) -> String {
    let id = task.id.clone().unwrap_or_else(|| format!("#{}", task.key));
    format!("{id} \"{}\" was sent back from review. Make these changes, then report with `loomfox done` again:\n\n{}", task.title, note.trim())
}

/// Request changes → Send back, with the bot put back to work: [`send_back`], then when its
/// session isn't running (`alive` false: it ended or is gone) the task's worktree is made again
/// if it was removed, and `launch` starts its bot there with [`send_back_prompt`]. A running
/// session gets the note typed in by the caller instead, so it never runs twice.
pub(in crate::shell) fn send_back_and_wake(
    project: &loomfox_core::Project,
    task: &Task,
    note: &str,
    alive: bool,
    launch: &mut dyn FnMut(&Relaunch) -> Result<(), String>,
) -> Result<Task, String> {
    let back = send_back(project, task, note)?;
    if alive {
        return Ok(back);
    }
    let back = if back.started() { back } else { task::start(project, &back)? };
    launch(&Relaunch { task_key: back.key.clone(), fox: back.fox.clone(), dir: back.dir.clone(), prompt: send_back_prompt(&back, note) })?;
    Ok(back)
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
        self.tp.target = Some((project.to_string(), key.to_string()));
        if !same {
            self.tp.data = None;
            self.tp.live = None;
            self.tp.tab = TaskTab::Chat;
            self.tp.subtask = None;
            self.tp.reply_to = None;
            self.tp.notice = None;
            self.tp.label_add = None;
            self.tp.dep_add = None;
            self.tp.archive_dirty = None;
        }
        self.co.page = Page::Task;
        self.co.error = None;
        window.focus(&self.tp.focus, cx);
        self.load_task_page(cx);
        self.load_task_steps(cx);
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
    fn task_page_back(&mut self, cx: &mut Context<Self>) {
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
            let files = changed(&task);
            let report = std::fs::read_to_string(loomfox_core::orchestrate::report_file(&project, &task))
                .ok()
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty());
            let edits = edited(&runs);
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
            Ok::<_, String>(TaskPageData {
                project_id,
                files: files.map(|files| files.into_iter().map(|file| {
                    let (added, removed) = line_counts(&file.text);
                    (file.path, added, removed)
                }).collect()),
                edits,
                task,
                chat,
                detail_edits,
                runs,
                child_runs,
                overlaps,
                mentions: mentions_found,
                steps,
                rules,
                bot,
                company: company_path.clone(),
                report,
                labels,
            })
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.tp.loading = false;
                match result {
                    Ok(data) => {
                        if this.tp.target.as_ref().is_some_and(|(p, k)| *p == data.project_id && *k == data.task.key) {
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

    /// Reads what the shown task's live run did from its transcript, off the UI thread. Kept
    /// only while the page still shows that task.
    pub(in crate::shell) fn load_task_steps(&mut self, cx: &mut Context<Self>) {
        let Some((project, key)) = self.tp.target.clone() else { return };
        let Some(company) = self.current_company() else { return };
        // The task's newest run: the one woken with your message, not the one that handed it in.
        let Some(run) = company.home.runs.iter().filter(|run| run.project == project && run.task_key.as_deref() == Some(key.as_str())).max_by_key(|run| run.started) else {
            return;
        };
        let file = run.file.clone();
        let read = cx.background_spawn({
            let (file, project) = (file.clone(), project.clone());
            async move { loomfox_core::usage::read_session(&file, &project).map(|session| loomfox_core::usage::session_steps(&session)) }
        });
        cx.spawn(async move |this, cx| {
            let Some(steps) = read.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.tp.target.as_ref().is_some_and(|(p, k)| *p == project && *k == key) {
                    this.tp.live = Some((file, steps));
                    cx.notify();
                }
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
                if data.task != live.task || data.chat != live.chat || data.detail_edits != live.edits || data.runs != live.runs {
                    (data.task, data.chat, data.detail_edits, data.runs) = (live.task, live.chat, live.edits, live.runs);
                    cx.notify();
                }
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
                self.co.error = Some(format!("No task matches “{}” that this one can wait on.", query.trim()));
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
        if archive && live {
            self.co.error = Some("A session is still running in this task. Stop it before archiving.".into());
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
        let mono: SharedString = crate::tokens::fonts::mono(cx);
        let Some(data) = &self.tp.data else {
            let line = if self.tp.loading { "Loading the task…" } else { "This task can't be found any more." };
            return div().p_8().child(quiet(line, theme)).into_any_element();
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
        let on_you = run.is_some_and(|run| run.needs_you)
            || task.blocked.as_ref().is_some_and(|blocked| loomfox_core::task_state::by_you(&blocked.by));
        let state = shown_state(company, row, task.status, now);
        let name_of = |id: &str| -> String {
            if id == GOD {
                "You".into()
            } else {
                company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string())
            }
        };
        let id = task.id.clone().unwrap_or_else(|| format!("#{}", task.key));

        // Top bar: breadcrumb, ‹ ›, Properties (its `]` key shown as a hint) and ⋯.
        let goal = task.goal.and_then(|n| company.home.goals.iter().find(|goal| goal.n == n));
        let crumb = |text: String, id: &'static str| {
            div()
                .id(id)
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|this| this.text_color(theme.foreground))
                .child(text)
        };
        let mut crumbs = div().flex().items_center().gap(px(6.0)).text_sm().text_color(theme.muted_foreground).min_w_0();
        // A long company name gives way to the task's id, and never runs under the buttons.
        crumbs = crumbs.overflow_hidden().child(
            div()
                .flex()
                .min_w_0()
                .overflow_hidden()
                .on_children_prepainted(|bounds, _, _| {
                    if let Some(bounds) = bounds.first() {
                        crate::probe::record("tp-back".to_string(), *bounds);
                    }
                })
                .child(
                    crumb(company.name.clone(), "tp-back")
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .on_click(cx.listener(|this, _, _, cx| this.task_page_back(cx))),
                ),
        );
        // The goal is on the line above the title, as on the board: the trail is company, parent, task.
        if let Some(parent) = task.parent.clone() {
            let target = parent.clone();
            crumbs = crumbs.child("›").child(probed(
                "tp-crumb-parent",
                crumb(parent, "tp-crumb-parent")
                    .font_family(mono.clone())
                    .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&target, window, cx))),
            ));
        }
        crumbs = crumbs.child(div().flex_none().child("›")).child(div().flex_none().whitespace_nowrap().text_color(theme.foreground).child(id.clone()));
        let order = Self::task_order(company);
        let at = order.iter().position(|(other, _, _)| Some(other) == task.id.as_ref());
        let neighbour = |offset: isize| -> Option<(String, String, String)> {
            let at = at? as isize + offset;
            (at >= 0).then(|| order.get(at as usize).cloned()).flatten()
        };
        let arrow = |probe: &'static str, label: &'static str, target: Option<(String, String, String)>| {
            let enabled = target.is_some();
            probed(
                probe,
                div()
                    .id(probe)
                    .px_1()
                    .rounded_md()
                    .text_xs()
                    .font_family(mono.clone())
                    .text_color(gpui::rgb(0x6f6e72))
                    .when(enabled, |this| this.cursor_pointer().hover(|this| this.text_color(theme.foreground)))
                    .when(!enabled, |this| this.opacity(0.35))
                    .child(match &target {
                        Some((other, _, _)) if label == "‹" => format!("{other} ‹"),
                        Some((other, _, _)) => format!("› {other}"),
                        None => label.to_string(),
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some((_, project, key)) = &target {
                            this.open_task_page(project, key, window, cx);
                        }
                    })),
            )
        };
        let panel_toggle = probed(
            "tp-panel",
            ghost_pill(theme)
                .id("tp-panel")
                .cursor_pointer()
                .hover(|this| this.border_color(theme.ring))
                .child("Properties")
                .child(Kbd::new("]").radius(px(4.0)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tp.panel = !this.tp.panel;
                    cx.notify();
                })),
        );
        let top = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px(px(28.0))
            .py(px(12.0))
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_1().min_w(px(96.0)).child(crumbs))
            .child(div().flex_none().flex().ml_2().child(arrow("tp-prev", "‹", neighbour(-1))).child(arrow("tp-next", "›", neighbour(1))))
            .child(div().flex_none().child(panel_toggle))
            .children(self.tp.target.clone().map(|(project, key)| {
                let id = task.id.clone().unwrap_or_else(|| key.clone());
                self.task_notify_button(&company.path, &project, &key, &id, theme, cx)
            }))
            .child(self.task_menu(task, run.cloned(), theme, cx));

        // Title block.
        // How long its session has worked, beside the badge ("Working · 4m"), while the badge
        // says it works.
        let is_live = run.is_some() && live_shown(&state) == LiveShown::Working;
        let live = run.filter(|_| is_live).map(|run| {
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .child(glyph_word(Glyph::Working, format!("{} · {}", Glyph::Working.word(), age(run.turn_started(), now)), "tp-live", theme, cx))
        });
        let title_row = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(crate::shell::glyph_mark(Glyph::of(&state), 12.0, "tp-head", theme, cx))
            .child(div().text_xs().font_family(mono.clone()).text_color(theme.muted_foreground).child(id.clone()))
            .child(state_badge(&state, "tp-state", theme, cx))
            .children(live)
            .children(goal.map(|goal| {
                div().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(format!("Goal: {}", goal.title))
            }))
            .child(div().flex_1());
        let made = match (&task.parent, &task.by) {
            (Some(parent), Some(by)) => Some(format!("Created from {parent} by {}", name_of(by))),
            (Some(parent), None) => Some(format!("Created from {parent}")),
            (None, Some(by)) => Some(format!("Created by {}", name_of(by))),
            (None, None) => None,
        };
        let assigned = match &task.fox {
            Some(fox) => format!("assigned to {}", name_of(fox)),
            None => "not assigned yet".into(),
        };
        let about_line = match made {
            Some(made) => format!("{made} · {assigned}"),
            None => {
                let mut chars = assigned.chars();
                chars.next().map(|first| first.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
            },
        };
        let header = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(title_row)
            .child(
                div()
                    .font_family(crate::tokens::fonts::headline())
                    .text_size(px(30.0))
                    .line_height(px(34.0))
                    .text_color(brand::cream())
                    .child(task.title.clone()),
            )
            .child(div().text_sm().text_color(theme.muted_foreground).child(about_line));

        let shown = live_shown(&state);
        // Waiting, not on a question in its session: on you (the flag), a bot or a task.
        // A session that needs you for any other reason (stopped, failed, interrupted) says so in
        // the badge only: it isn't a wait.
        let held = (!run.is_some_and(|run| run.needs_you)).then_some(()).and(waits.clone()).map(|words| {
            let on_you = task.blocked.as_ref().is_some_and(|blocked| matches!(blocked.by.as_str(), "you" | GOD));
            let flagged = task.blocked.is_some();
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_4()
                .py(px(10.0))
                .rounded(px(12.0))
                .border_1()
                .when(on_you, |this| this.border_color(gpui::rgb(0x4a2a26)).bg(gpui::rgb(0x1d1311)))
                .when(!on_you, |this| this.border_color(theme.border).bg(brand::panel_raised()))
                .child(crate::shell::glyph_mark(Glyph::of(&state), 14.0, "tp-held", theme, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(if on_you { "Waiting on you." } else { "Waiting on other work." }))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(words)),
                )
                .when(flagged, |this| {
                    this.child(probed(
                        "tp-unblock",
                        crate::shell::pages::onboarding::chalk_button("tp-unblock", "No longer waiting", cx.listener(|this, _, _, cx| {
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
                    Button::new("tp-block-save", "Mark waiting").size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| {
                        let reason = this.tp.block.as_ref().map(|input| input.read(cx).text().trim().to_string()).unwrap_or_default();
                        this.tp.block = None;
                        this.change_task(cx, move |project, task| {
                            task::set_blocked(project, task, Some(task::Blocked { by: "you".into(), reason }))
                        });
                    })),
                ))
                .child(
                    Button::new("tp-block-cancel", "Cancel").variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.tp.block = None;
                            cx.notify();
                        },
                    )),
                )
        });

        // In review: what was done, from what the task has (its report, else its last run's
        // line, and the files its branch changed), with Approve and Request changes right here.
        let review = (task.status == TaskStatus::Review).then(|| {
            let worker = task.fox.as_deref().map(name_of);
            let words = review_words(worker.as_deref(), data.report.as_deref(), data.runs.last().and_then(|run| run.session.detail.as_deref()), &task.title);
            let files = data.files.as_ref().filter(|files| !files.is_empty()).map(|files| files_line(files));
            let note_form = self.tp.send_back.as_ref().map(|(input, _)| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(probed("tp-send-back-note", input.clone())))
                    .child(probed(
                        "tp-send-back",
                        Button::new("tp-send-back", "Send back").size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| this.send_back_review(cx))),
                    ))
                    .child(probed(
                        "tp-send-back-cancel",
                        Button::new("tp-send-back-cancel", "Cancel").variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.tp.send_back = None;
                                cx.notify();
                            },
                        )),
                    ))
            });
            let asking = self.tp.send_back.is_some();
            probed(
                "tp-review",
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_4()
                    .py(px(12.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(gpui::rgba(0x8ab4ff73))
                    .bg(gpui::rgb(0x11151f))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(crate::shell::glyph_mark(Glyph::of(&state), 14.0, "tp-review-mark", theme, cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Ready for your review."))
                                    .child(div().text_sm().text_color(theme.muted_foreground).child(words))
                                    .children(files.map(|line| {
                                        div().mt_1().text_xs().font_family(mono.clone()).text_color(theme.muted_foreground).child(line)
                                    })),
                            )
                            .when(!asking, |this| {
                                this.child(banner_button("tp-request-changes", "Request changes", false, cx.listener(|this, _, window, cx| {
                                    this.start_send_back(window, cx)
                                })))
                            })
                            .child(banner_button("tp-approve", "Approve & mark done", true, cx.listener(|this, _, _, cx| this.approve_review(cx)))),
                    )
                    .children(note_form),
            )
        });

        // Waiting on you: a question in its session, as the badge says.
        let banner = run.filter(|_| shown == LiveShown::Question).map(|run| {
            let worker = name_of(task.fox.as_deref().unwrap_or(GOD));
            let ask = match task.blocked.as_ref().filter(|blocked| matches!(blocked.by.as_str(), "you" | GOD) && !blocked.reason.is_empty()) {
                Some(blocked) => format!("{worker} needs {}.", blocked.reason.trim_end_matches('.')),
                None => run.detail.clone().unwrap_or_else(|| format!("{worker} is waiting for your answer.")),
            };
            let answer = run.clone();
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_4()
                .py(px(10.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(gpui::rgb(0x4a2a26))
                .bg(gpui::rgb(0x1d1311))
                .child(crate::shell::glyph_mark(Glyph::of(&run.state), 14.0, "tp-asking", theme, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Waiting on you."))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(ask)),
                )
                .child(probed(
                    "tp-answer",
                    crate::shell::pages::onboarding::pill_button(
                        "tp-answer",
                        "Answer in its terminal".into(),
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
                        buttons.push(banner_button("tp-ended-reply", "Reply", primary, on_click));
                    },
                    Action::MarkDone => {
                        if let Some(done) = run.filter(|run| run.task_key.is_some()).cloned() {
                            let on_click = cx.listener(move |this, _, _, cx| {
                                this.mark_run_done(&done, cx);
                                this.load_task_page(cx);
                            });
                            buttons.push(banner_button("tp-mark-done", "Mark done", primary, on_click));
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

        // Description, sub-tasks, output.
        let description = div()
            .text_sm()
            .line_height(px(21.0))
            .when(task.body.trim().is_empty(), |this| this.text_color(theme.muted_foreground))
            // Markdown, read-only, its links clickable and its words selectable.
            .child(if task.body.trim().is_empty() {
                "No description.".into_any_element()
            } else {
                let body = self.chat_text("tp-desc", task.body.trim(), Some(company), theme, cx);
                selectable_text::area(&self.ch.select, "tp-desc", body, cx)
            });
        let children: Vec<&TaskRow> = company
            .task_rows()
            .filter_map(|row| row.task.as_ref())
            .filter(|child| task.id.is_some() && child.parent == task.id)
            .collect();
        let children_done = children.iter().filter(|child| child.status == TaskStatus::Done).count();
        let add_sub = probed(
            "tp-add-sub",
            ghost_pill(theme)
                .id("tp-add-sub")
                .cursor_pointer()
                .hover(|this| this.border_color(theme.ring))
                .child("+ Sub-task")
                .on_click(cx.listener(|this, _, window, cx| this.start_subtask(window, cx))),
        );
        let sub_rows = children.iter().enumerate().map(|(ix, child)| {
            let target = child.id.clone().unwrap_or_default();
            let child_state = row_state(company, child, now);
            let done = child.status == TaskStatus::Done;
            probed(
                format!("tp-sub-{ix}"),
                div()
                    .id(("tp-sub", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px(px(14.0))
                    .py(px(8.0))
                    .when(ix > 0, |this| this.border_t_1())
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.accent))
                    .child(crate::shell::glyph_mark(Glyph::of(&child_state), 12.0, format!("tp-sub-mark-{ix}"), theme, cx))
                    .child(div().flex_none().text_xs().font_family(mono.clone()).text_color(gpui::rgb(0x6f6e72)).child(target.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.5))
                                    .when(done, |this| this.text_color(gpui::rgb(0x6f6e72)).line_through())
                                    .child(child.title.clone()),
                            )
                            .child(crate::shell::molecules::task_state::state_line(&child_state, None, format!("tp-sub-{ix}"), now, theme, cx)),
                    )
                    .when(!done, |this| this.child(state_badge(&child_state, format!("tp-sub-{ix}"), theme, cx)))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&target, window, cx))),
            )
        });
        let sub_input = self.tp.subtask.clone().map(|input| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .px(px(14.0))
                .py_2()
                .when(!children.is_empty(), |this| this.border_t_1())
                .border_color(theme.border)
                .child(div().flex_1().child(probed("tp-sub-title", input)))
                .child(probed(
                    "tp-sub-add",
                    Button::new("tp-sub-add", "Add").size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| this.add_subtask(cx))),
                ))
        });
        let progress = (!children.is_empty()).then(|| {
            div().flex_1().max_w(px(120.0)).h(px(4.0)).rounded(px(4.0)).bg(gpui::rgb(0x232326)).child(
                div().h_full().w(relative(children_done as f32 / children.len() as f32)).rounded(px(4.0)).bg(theme.foreground),
            )
        });
        let has_rows = !children.is_empty() || self.tp.subtask.is_some();
        let subtasks = div()
            .flex()
            .flex_col()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .when(has_rows, |this| this.border_b_1().border_color(theme.border))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(13.0)).child("Sub-tasks"))
                    .when(!children.is_empty(), |this| {
                        this.child(
                            div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(format!(
                                "{children_done} of {}",
                                children.len()
                            )),
                        )
                    })
                    .children(progress)
                    .child(div().flex_1())
                    .child(add_sub),
            )
            .children(sub_rows)
            .children(sub_input)
            .when(!has_rows, |this| this.child(div().px(px(14.0)).pb_3().child(quiet("None yet.", theme))));
        let output = {
            let branch = task.branch.clone();
            let files = data.files.clone();
            let changed = files.as_ref().map(Vec::len);
            // Output, its files as pills, then its branch: one line that wraps, as on the board.
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().mr_1().font_weight(FontWeight::SEMIBOLD).text_size(px(13.0)).child("Output"))
                .children(match (&files, &branch) {
                    (Some(files), Some(_)) if !files.is_empty() => files
                        .iter()
                        .take(8)
                        // Line counts are on the panel's Files tab.
                        .map(|(path, _, _)| ghost_pill(theme).child(path.clone()).into_any_element())
                        .collect::<Vec<_>>(),
                    (_, None) if is_live => {
                        let who = task.fox.as_deref().and_then(|fox| company.profile(fox)).map(|fox| fox.name.clone()).unwrap_or_else(|| "The bot".into());
                        vec![quiet(&format!("Nothing yet: {who} is working on it."), theme)]
                    },
                    (_, None) => vec![quiet("Nothing yet: the task hasn't started.", theme)],
                    _ => vec![quiet("No changes on its branch yet.", theme)],
                })
                .when_some(branch, |this, branch| {
                    let count = match changed {
                        Some(1) => " · 1 file changed".to_string(),
                        Some(n) => format!(" · {n} files changed"),
                        None => String::new(),
                    };
                    this.child(div().text_xs().font_family(mono.clone()).text_color(gpui::rgb(0x6f6e72)).child(format!("branch {branch}{count}")))
                })
        };

        // Tabs.
        let tab = |label: SharedString, which: TaskTab, ix: usize| {
            let on = self.tp.tab == which;
            probed(
                format!("tp-tab-{ix}"),
                div()
                    .id(("tp-tab", ix))
                    .py(px(9.0))
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .text_color(if on { theme.foreground } else { theme.muted_foreground })
                    .when(on, |this| this.border_b_2().border_color(theme.foreground))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Workers browse while the page is open: Browser reads their steps again.
                        if which == TaskTab::Browser {
                            this.load_task_page(cx);
                        }
                        this.tp.tab = which;
                        cx.notify();
                    })),
            )
        };
        let tabs = div()
            .flex()
            .gap_5()
            .border_b_1()
            .border_color(theme.border)
            .child(tab("Chat".into(), TaskTab::Chat, 0))
            .child(tab("Activity".into(), TaskTab::Activity, 1))
            .child(tab("Related".into(), TaskTab::Related, 2))
            .child(tab(browser_tab_label(browser_asks(company, data, now).len(), data.steps.len()).into(), TaskTab::Browser, 3));
        if self.tp.tab == TaskTab::Browser {
            let browser = self.browser_tab(company, data, run, now, theme, cx);
            let _ = window;
            return div()
                .id("task-page")
                .track_focus(&self.tp.focus)
                .size_full()
                .flex()
                .flex_col()
                .child(top)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .px(px(28.0))
                        .pt(px(22.0))
                        .pb_5()
                        .child(header)
                        .when_some(self.co.error.clone(), |this, error| this.child(crate::shell::templates::companies::error_line(error, theme)))
                        .children(review)
                        .children(banner)
                        .children(ended)
                        .children(held)
                        .child(tabs)
                        .child(div().flex_1().min_h_0().flex().child(browser)),
                )
                .into_any_element();
        }
        let body = match self.tp.tab {
            TaskTab::Chat => self.chat_tab(company, data, run, now, &mono, theme, cx),
            TaskTab::Activity => self.activity_tab(company, data, now, theme, cx),
            TaskTab::Related => self.related_tab(company, data, &mono, theme, cx),
            TaskTab::Browser => div().into_any_element(),
        };
        let composer = (self.tp.tab == TaskTab::Chat).then(|| self.task_composer(company, task, on_you, theme, cx));

        // Archived: off the board until Unarchive.
        let archived_line = task.archived.then(|| {
            probed("tp-archived", quiet("Archived: it is off the board and its folder is gone. Unarchive in ⋯ brings it back.", theme))
        });
        // Archive refused for uncommitted changes: they are lost if it goes ahead.
        let archive_dirty = self.tp.archive_dirty.clone().map(|files| {
            let live = run.is_some();
            div()
                .flex()
                .items_center()
                .gap_3()
                .text_sm()
                .child(div().flex_1().min_w_0().child(format!("Its folder has uncommitted changes, lost if it is archived: {}", files.join(", "))))
                .child(probed(
                    "tp-archive-anyway",
                    Button::new("tp-archive-anyway", "Archive anyway").variant(ButtonVariant::Destructive).size(ButtonSize::Sm).on_click(
                        cx.listener(move |this, _, _, cx| this.set_task_archived(true, true, live, cx)),
                    ),
                ))
                .child(Button::new("tp-archive-keep", "Keep it").variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.tp.archive_dirty = None;
                        cx.notify();
                    },
                )))
        });

        // The bar spans the column; under it the page scrolls, no wider than the board's 820.
        let main = div().flex_1().min_w_0().h_full().flex().flex_col().child(top).child(
            div().id("tp-main").flex_1().min_h_0().overflow_y_scroll().child(
                div()
                    .w_full()
                    .max_w(px(820.0))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .px(px(28.0))
                    .pt(px(22.0))
                    .pb_6()
                    .child(header)
                    .when_some(self.co.error.clone(), |this, error| this.child(crate::shell::templates::companies::error_line(error, theme)))
                    .when_some(self.tp.notice.clone(), |this, notice| this.child(quiet(&notice, theme)))
                    .children(archived_line)
                    .children(archive_dirty)
                    .children(crate::shell::atoms::changes::confirmation("task-copied", probed("tp-copied", quiet("Copied the task as markdown.", theme)), cx))
                    .children(review)
                    .children(banner)
                    .children(ended)
                    .children(held)
                    .children(block_form)
                    .child(description)
                    .child(subtasks)
                    .child(output)
                    .child(tabs)
                    .child(body)
                    .children(composer),
            ),
        );
        let panel = self.tp.panel.then(|| self.task_panel(company, data, run, now, &mono, theme, cx));
        let _ = window;
        div()
            .id("task-page")
            .track_focus(&self.tp.focus)
            .size_full()
            .flex()
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                // `]` shows or hides the panel, unless a text box is taking the keys.
                if event.keystroke.key == "]" && !event.keystroke.modifiers.modified() && this.tp.focus.is_focused(window) {
                    this.tp.panel = !this.tp.panel;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(main)
            .children(panel)
            .into_any_element()
    }

    /// ⋯: Pause or Resume, Cancel, Add sub-task, Copy as markdown.
    fn task_menu(&self, task: &Task, run: Option<crate::data::RunView>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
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
        if run.is_some() {
            let path = path.clone();
            menu = menu.item(MenuItem::new(if paused { "Resume" } else { "Pause" }).on_select(cx.listener(move |this, _, _, cx| {
                this.tp.menu = false;
                this.set_task_paused(&path, !paused, cx);
            })));
        }
        if open {
            menu = menu.item(MenuItem::new("Cancel the task…").on_select(cx.listener(move |this, _, window, cx| {
                this.tp.menu = false;
                // The same confirm as Code mode's Discard: it says what is lost.
                let _ = window;
                this.open_discard(path.clone(), cx);
            })));
        }
        menu = menu
            .item(MenuItem::new("Add sub-task").on_select(cx.listener(|this, _, window, cx| {
                this.tp.menu = false;
                this.start_subtask(window, cx);
            })))
            .item(MenuItem::new("Copy as markdown").on_select(cx.listener(move |this, _, _, cx| {
                this.tp.menu = false;
                cx.write_to_clipboard(ClipboardItem::new_string(markdown.clone()));
                crate::shell::atoms::changes::mark("task-copied");
                cx.notify();
            })));
        // Archive takes it off the board and removes its folder (its branch stays); the
        // project's Tasks › Archived lists it, and Unarchive here brings it back.
        if task.file.is_some() && !task.legacy {
            let archived = task.archived;
            menu = menu.separator().item(MenuItem::new(if archived { "Unarchive" } else { "Archive" }).on_select(cx.listener(
                move |this, _, _, cx| this.set_task_archived(!archived, false, live, cx),
            )));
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

    fn start_subtask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextInput::new(cx).placeholder("What the sub-task is"));
        let handle = input.read(cx).focus_handle(cx);
        self.tp.subtask = Some(input);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Adds the typed sub-task: same project and worker, its parent this task.
    fn add_subtask(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.tp.subtask.clone() else { return };
        let title = input.read(cx).text().trim().to_string();
        let Some(data) = &self.tp.data else { return };
        let Some(parent) = data.task.id.clone() else {
            self.co.error = Some("Only a task with an id can have sub-tasks.".into());
            cx.notify();
            return;
        };
        let new = NewTask {
            title,
            fox: data.task.fox.clone(),
            agent: data.task.agent.clone(),
            goal: data.task.goal,
            parent: Some(parent),
            ..NewTask::default()
        };
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == data.project_id) else { return };
        let project = loomfox_core::Project::open(project.path.clone());
        match task::create(&project, &new) {
            Ok(_) => {
                self.tp.subtask = None;
                self.co.error = None;
            },
            Err(error) => self.co.error = Some(error),
        }
        self.reload(cx);
        self.load_task_page(cx);
        cx.notify();
    }

    /// Chat: messages, runs, status changes and sub-tasks, oldest first.
    #[allow(clippy::too_many_arguments)]
    fn chat_tab(
        &self,
        company: &CompanyView,
        data: &TaskPageData,
        run: Option<&crate::data::RunView>,
        now: u64,
        mono: &SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name_of = |id: &str| -> String {
            if id == GOD {
                self.user_label()
            } else {
                company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string())
            }
        };
        let face = |id: &str| -> AnyElement {
            if id == GOD {
                self.user_avatar(28.0, theme)
            } else {
                let fox = company.profile(id);
                crate::shell::molecules::foxes::fox_avatar(&name_of(id), fox.and_then(|fox| fox.portrait.as_ref()), 28.0)
            }
        };
        let task = &data.task;
        let id = task.id.clone().unwrap_or_default();
        let subs: Vec<&TaskRow> =
            company.task_rows().filter_map(|row| row.task.as_ref()).filter(|child| task.id.is_some() && child.parent == task.id).collect();
        let subs_done = subs.iter().filter(|child| child.status == TaskStatus::Done).count();
        let card = || {
            div().flex().items_center().gap_3().px(px(14.0)).py(px(10.0)).rounded(px(12.0)).border_1().border_color(theme.border).bg(brand::panel_raised())
        };
        // (time, element) pairs, sorted.
        let mut items: Vec<(u64, AnyElement)> = Vec::new();
        // The row under your message shows the steps of the run working on it; its run card then doesn't.
        let working_file = self
            .tp
            .sent
            .as_ref()
            .filter(|sent| sent.task == task.key)
            .and_then(|sent| match delivery(sent, &data.chat, &data.runs) {
                Delivery::Working { file, .. } => Some(file),
                _ => None,
            });
        let row_owns = |file: &std::path::PathBuf| working_file.as_ref() == Some(file);
        // What a message names that you attached, in the task's files folder.
        let files_dir = company.projects.iter().find(|project| project.id == data.project_id).map(|project| task::files_dir(&loomfox_core::Project::open(project.path.clone()), task));
        for (n, message) in data.chat.iter().enumerate() {
            let when = loomfox_core::time::parse_rfc3339(&message.ts).unwrap_or(0);
            let named: Vec<PathBuf> = files_dir
                .iter()
                .flat_map(|dir| crate::shell::molecules::attachments::file_words(&message.text).into_iter().map(|word| dir.join(word)))
                .filter(|path| path.is_file())
                .collect();
            items.push((
                when,
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(self.bot_link(format!("tp-msg-face-{n}"), &message.by, LinkLook::Face, face(&message.by), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap_2()
                                    .child(self.bot_link(
                                        format!("tp-msg-name-{n}"),
                                        &message.by,
                                        LinkLook::Name,
                                        div().text_sm().font_weight(FontWeight::SEMIBOLD).child(name_of(&message.by)),
                                        cx,
                                    ))
                                    .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(gpui::rgb(0x6f6e72)).child(ago(when, now))),
                            )
                            .child(div().text_sm().line_height(px(21.0)).child(self.chat_text(&format!("tp-msg-{n}"), &message.text, Some(company), theme, cx)))
                            .when(!named.is_empty(), |this| this.child(self.message_files(n, &named, theme, cx))),
                    )
                    .into_any_element(),
            ));
        }
        let events: Vec<&loomfox_core::activity::Event> =
            company.home.activity.iter().filter(|event| !id.is_empty() && event.task.as_deref() == Some(id.as_str())).collect();
        // Only a session the badge says works gets the live card.
        let state = shown_state(company, self.shown_task_row(company), data.task.status, now);
        let live_file = run.filter(|_| live_shown(&state) == LiveShown::Working).map(|run| run.file.clone());
        for (n, item) in data.runs.iter().enumerate() {
            let session = &item.session;
            let who = session.fox.as_deref().map(name_of).unwrap_or_else(|| session.agent.clone());
            let agent = self.agent_label(&session.agent);
            // The row under your message is the live view of the run working on it.
            if live_file.as_ref() == Some(&session.file) && !row_owns(&session.file) {
                let stop_run = run.cloned().expect("live run");
                let glyph = Glyph::of(&state);
                // What its transcript says it did; agents without one (Codex, Devin) keep the
                // one line their hooks report.
                let steps = self.tp.live.as_ref().filter(|(file, steps)| *file == session.file && !steps.calls.is_empty()).map(|(_, steps)| steps);
                let mut live_line: Vec<String> = Vec::new();
                if let Some(usd) = item.usd {
                    live_line.push(format!("{} so far", dollars(usd)));
                }
                if !subs.is_empty() {
                    live_line.push(format!("Sub-tasks {subs_done} of {} done", subs.len()));
                }
                // The live terminal is in Code, which only the top bar switches to.
                live_line.push("Its terminal is in Code (top bar).".into());
                items.push((
                    session.started,
                    card()
                        .border_color(glyph.color(theme).opacity(0.4))
                        .child(probed("tp-live", crate::shell::glyph_mark(glyph, 14.0, "tp-live", theme, cx)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().child(match &steps {
                                    Some(steps) => format!(
                                        "{} for {} · {} · {agent}",
                                        glyph.word(),
                                        duration(now.saturating_sub(session.started)),
                                        crate::shell::templates::companies::plural(steps.calls.len(), "step", "steps")
                                    ),
                                    None => format!("{} for {} · {agent}", glyph.word(), duration(now.saturating_sub(session.started))),
                                }))
                                .children(steps.iter().flat_map(|steps| {
                                    let shown = steps.calls.len().saturating_sub(LIVE_STEPS);
                                    steps.calls[shown..].iter().map(|step| step_line(step, session.worktree.as_deref()))
                                }).map(|line| {
                                    div().text_xs().font_family(mono.clone()).text_color(theme.muted_foreground).truncate().child(line)
                                }))
                                .children(steps.and_then(|steps| steps.said.clone()).map(|said| {
                                    div().text_xs().text_color(theme.muted_foreground).italic().truncate().child(if said.ends_with(['.', '!', '?', ':', '…']) { said } else { format!("{said}…") })
                                }))
                                .when(steps.is_none(), |this| {
                                    this.when_some(session.detail.clone(), |this, detail| {
                                        this.child(div().text_xs().font_family(mono.clone()).text_color(theme.muted_foreground).truncate().child(format!("{detail}…")))
                                    })
                                })
                                .child(div().text_xs().text_color(theme.muted_foreground).child(live_line.join(" · "))),
                        )
                        .child(probed(
                            "tp-stop",
                            Button::new("tp-stop", "Stop").variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.co.stop = Some(stop_run.clone());
                                    cx.notify();
                                },
                            )),
                        ))
                        .into_any_element(),
                ));
                continue;
            }
            let summary = run_title(crate::shell::molecules::task_state::run_said(session).as_deref(), &data.task.title);
            let target = run_target(session);
            // As the Activity tab says it: a run still open (one woken to answer in a task in
            // review) says its own state, not how a run ended.
            let running = company.home.runs.iter().any(|run| run.file == session.file && run.running(now)) && session.status.as_deref() != Some("needs_you");
            let open = company.home.sessions.iter().find(|open| open.session.file == session.file);
            let (glyph, word) = match open {
                _ if handed_in(session, &events) && !running => (Glyph::Done, Glyph::Done.word().to_string()),
                // The session's word ("Idle"), not the bot's ("Idle · no task").
                Some(open) => (Glyph::of(&open.state), Glyph::of(&open.state).word().to_string()),
                None if running => (Glyph::Working, Glyph::Working.word().to_string()),
                None => run_outcome(session),
            };
            // While it works: "Mira · Working 5s", then what it does, from its transcript.
            let working = running && glyph == Glyph::Working;
            let meta = if working { working_line(&who, session, now) } else { run_meta(&who, item) };
            let steps = working.then(|| self.tp.live.as_ref().filter(|(file, _)| *file == session.file && !row_owns(&session.file)).map(|(_, steps)| steps)).flatten();
            items.push((
                session.started,
                card()
                    .id(("tp-run-card", n))
                    .when_some(target, |this, (fox, file)| {
                        this.cursor_pointer().hover(|this| this.bg(theme.accent)).on_click(cx.listener(move |this, _, _, cx| {
                            this.open_run_on_bot_page(&fox, file.clone(), cx);
                        }))
                    })
                    .child(face(session.fox.as_deref().unwrap_or(GOD)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(format!("Run {} · {summary}", n + 1)))
                            .child(probed(
                                format!("tp-run-meta-{n}"),
                                div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(meta),
                            ))
                            .children(steps.iter().flat_map(|steps| {
                                let shown = steps.calls.len().saturating_sub(LIVE_STEPS);
                                steps.calls[shown..].iter().map(|step| step_line(step, session.worktree.as_deref()))
                            }).map(|line| div().text_xs().font_family(mono.clone()).text_color(theme.muted_foreground).truncate().child(line)))
                            .children(steps.and_then(|steps| steps.said.clone()).map(|said| {
                                div().text_xs().text_color(theme.muted_foreground).italic().truncate().child(if said.ends_with(['.', '!', '?', ':', '…']) { said } else { format!("{said}…") })
                            })),
                    )
                    .child(crate::shell::molecules::task_state::glyph_badge(glyph, word, format!("tp-act-run-{n}"), theme, cx))
                    .when(run_target(session).is_some(), |this| {
                        this.child(probed(format!("tp-run-card-open-{n}"), icon(CHEVRON_RIGHT).size(px(14.0)).text_color(theme.muted_foreground)))
                    })
                    .into_any_element(),
            ));
        }
        for (ix, event) in company.home.activity.iter().filter(|event| !id.is_empty() && event.task.as_deref() == Some(id.as_str())).enumerate() {
            let when = loomfox_core::time::parse_rfc3339(&event.ts).unwrap_or(0);
            // Asked, stopped, interrupted, failed: the state's shape and word, in its colour.
            let worker = event.fox.as_deref().map(name_of).unwrap_or_else(|| name_of(&event.by));
            if let Some((glyph, words)) = state_event(&event.verb, &worker, event.detail.as_deref()) {
                items.push((
                    when,
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .font_features(crate::tokens::fonts::numeric())
                        .child(probed(format!("tp-event-{ix}"), glyph_word(glyph, glyph.word(), format!("tp-event-{ix}"), theme, cx)))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(theme.muted_foreground)
                                .child(format!("{words} · {}", ago(when, now))),
                        )
                        .into_any_element(),
                ));
                continue;
            }
            if event.verb == verb::EDITED {
                let what = match event.detail.as_deref() {
                    Some("title") => "renamed the task".to_string(),
                    Some(detail) => format!("updated the {detail}"),
                    None => "updated the task".to_string(),
                };
                let changes: Vec<&task::Edit> = data.detail_edits.iter().filter(|edit| edit.ts == event.ts).collect();
                let open = self.tp.change_open.as_deref() == Some(event.ts.as_str());
                let at = event.ts.clone();
                items.push((
                    when,
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_xs()
                                .font_features(crate::tokens::fonts::numeric())
                                .text_color(theme.muted_foreground)
                                .child(div().flex_none().size(px(6.0)).rounded_full().bg(theme.muted_foreground))
                                .child(div().min_w_0().child(selectable_text::text(
                                    &self.ch.select,
                                    format!("tp-event-{ix}"),
                                    StyledText::new(SharedString::from(format!("{} {what} · {}", name_of(&event.by), ago(when, now)))),
                                )))
                                .when(!changes.is_empty(), |this| {
                                    this.child(probed(
                                        format!("tp-see-change-{ix}"),
                                        Button::new(("tp-see-change", ix), if open { "Hide change" } else { "See change" })
                                            .variant(ButtonVariant::Outline)
                                            .size(ButtonSize::Xs)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.tp.change_open = if this.tp.change_open.as_deref() == Some(at.as_str()) { None } else { Some(at.clone()) };
                                                cx.notify();
                                            })),
                                    ))
                                }),
                        )
                        .when(open, |this| this.child(change_view(&changes, ix, mono, theme)))
                        .into_any_element(),
                ));
                continue;
            }
            let words = match event.verb.as_str() {
                // A move you made says so; it isn't the bot starting or sending it.
                verb::STARTED if event.by == GOD => "You moved this to In progress".to_string(),
                verb::STARTED => format!("{} started this", event.fox.as_deref().map(name_of).unwrap_or_else(|| name_of(&event.by))),
                verb::REVIEW if event.by == GOD => "You moved this to In review".to_string(),
                verb::REVIEW => "Sent for your review".to_string(),
                verb::DONE => "Done".to_string(),
                verb::TODO => "Moved back to To do".to_string(),
                verb::DISCARDED => "Cancelled".to_string(),
                verb::ASSIGNED => match event.fox.as_deref() {
                    Some(fox) => format!("{} assigned this to {}", name_of(&event.by), name_of(fox)),
                    None => format!("{} took this off everyone", name_of(&event.by)),
                },
                verb::CREATED => format!("{} created this", name_of(&event.by)),
                _ => continue,
            };
            items.push((
                when,
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .font_features(crate::tokens::fonts::numeric())
                    .text_color(theme.muted_foreground)
                    .child(div().flex_none().size(px(6.0)).rounded_full().bg(theme.muted_foreground))
                    .child(div().min_w_0().child(selectable_text::text(
                        &self.ch.select,
                        format!("tp-event-{ix}"),
                        StyledText::new(SharedString::from(format!("{words} · {}", ago(when, now)))),
                    )))
                    .into_any_element(),
            ));
        }
        for (ix, child) in company
            .task_rows()
            .filter_map(|row| row.task.as_ref())
            .filter(|child| task.id.is_some() && child.parent == task.id)
            .enumerate()
        {
            let created = company
                .home
                .activity
                .iter()
                .find(|event| event.verb == verb::CREATED && event.task == child.id)
                .and_then(|event| loomfox_core::time::parse_rfc3339(&event.ts))
                .unwrap_or_else(|| loomfox_core::time::parse_rfc3339(&child.updated).unwrap_or(0));
            let target = child.id.clone().unwrap_or_default();
            items.push((
                created,
                card()
                    .child(div().text_color(theme.muted_foreground).child("↳"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(format!("Sub-task {} {}", target, child.title)))
                            .child({
                                let state = row_state(company, child, now);
                                div().text_xs().child(glyph_word(Glyph::of(&state), state.badge_word(), format!("tp-act-sub-{ix}"), theme, cx))
                            }),
                    )
                    .child(probed(
                        format!("tp-sub-open-{ix}"),
                        Button::new(("tp-sub-open", ix), "Open").variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(
                            cx.listener(move |this, _, window, cx| this.open_task_id(&target, window, cx)),
                        ),
                    ))
                    .into_any_element(),
            ));
        }
        // Right under your message: the bot has it, or why not (see [`delivery`]).
        if let Some(sent) = self.tp.sent.as_ref().filter(|sent| sent.task == task.key) {
            let state = delivery(sent, &data.chat, &data.runs);
            if state != Delivery::Answered {
                items.push((sent.at, self.delivery_row(company, data, run, sent, &state, now, mono, theme, cx)));
            }
        }
        items.sort_by_key(|(when, _)| *when);
        if items.is_empty() {
            return quiet("No messages yet. Write below to give the bot a note.", theme);
        }
        selectable_text::area(&self.ch.select, "tp-chat", div().flex().flex_col().gap_4().children(items.into_iter().map(|(_, item)| item)), cx)
    }

    /// The row under a message you sent the task's bot: its portrait and name, and where the
    /// message stands ([`Delivery`]), in the channels' own pieces: dots while it is on its way, the
    /// Working card with its live steps and Stop, why it was held with the way out. The bot's
    /// answer replaces it.
    #[allow(clippy::too_many_arguments)]
    fn delivery_row(
        &self,
        company: &CompanyView,
        data: &TaskPageData,
        run: Option<&crate::data::RunView>,
        sent: &TaskSent,
        state: &Delivery,
        now: u64,
        mono: &SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::shell::molecules::chat::{self, CardTone};
        let fox = company.profile(&sent.fox);
        let name = fox.map(|fox| fox.name.clone()).unwrap_or_else(|| sent.fox.clone());
        let face = self.bot_link("tp-sent-face", &sent.fox, LinkLook::Face, crate::shell::molecules::foxes::fox_avatar(&name, fox.and_then(|fox| fox.portrait.as_ref()), 28.0), cx);
        let title = self.bot_link("tp-sent-name", &sent.fox, LinkLook::Name, name.clone(), cx);
        let plain = |words: String| div().flex().items_center().gap_2().text_sm().text_color(theme.muted_foreground).child(words);
        let line = match state {
            Delivery::Sending => plain(format!("Sending to {name}…")).child(chat::dots("tp-sent", theme, cx)).into_any_element(),
            Delivery::Received => plain(format!("{name} got your message")).child(chat::dots("tp-sent", theme, cx)).into_any_element(),
            // Waiting its turn: quieter than the dots, which move.
            Delivery::Queued => plain(format!("{name} gets it when the current turn ends"))
                .child(div().flex().gap(px(3.0)).children((0..3).map(|_| div().size(px(5.0)).rounded_full().bg(theme.muted_foreground).opacity(0.3))))
                .into_any_element(),
            Delivery::Held(why) => {
                let words = if why.starts_with(&name) { why.trim_end_matches('.').to_string() } else { format!("{name} wasn't woken: {}", why.trim_end_matches('.')) };
                let way_out = why.contains(crate::host::summon::HELD) || why.to_lowercase().contains("budget");
                chat::card(CardTone::Live, theme)
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().min_w_0().text_sm().child(words))
                    .when(way_out, |this| {
                        this.child(probed(
                            "tp-sent-held-open",
                            Button::new("tp-sent-held-open", "Open Needs you").variant(ButtonVariant::Outline).size(ButtonSize::Xs).rounded_full().on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.go(Page::Inbox, cx);
                            })),
                        ))
                    })
                    .into_any_element()
            },
            Delivery::Working { file, since } => {
                let session = data.runs.iter().map(|item| &item.session).find(|session| session.file == *file);
                let steps = self.tp.live.as_ref().filter(|(live, _)| live == file).map(|(_, steps)| steps);
                // A hook with nothing to say writes its event's name ("PreToolUse"): not words.
                let detail = session.and_then(|session| session.detail.clone()).filter(|detail| detail.trim().contains(' '));
                let stop = run.filter(|run| run.file == *file).cloned();
                let head = chat::card(CardTone::Live, theme)
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(chat::spin("tp-sent-spin", theme, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .gap_1()
                            .text_sm()
                            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(brand::working()).child(format!("Working for {}", chat::short_elapsed(now.saturating_sub(*since)))))
                            .children(detail.map(|detail| div().min_w_0().truncate().text_color(theme.muted_foreground).child(format!("· {detail}")))),
                    )
                    .children(stop.map(|stop| {
                        probed(
                            "tp-sent-stop",
                            Button::new("tp-sent-stop", "Stop").variant(ButtonVariant::Outline).size(ButtonSize::Xs).rounded_full().on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.co.stop = Some(stop.clone());
                                cx.notify();
                            })),
                        )
                    }));
                let worktree = session.and_then(|session| session.worktree.clone());
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(head)
                    .children(steps.iter().flat_map(|steps| {
                        let shown = steps.calls.len().saturating_sub(LIVE_STEPS);
                        steps.calls[shown..].iter().map(|step| step_line(step, worktree.as_deref()))
                    }).map(|line| div().pl_3().text_xs().font_family(mono.clone()).text_color(theme.muted_foreground).truncate().child(line)))
                    .into_any_element()
            },
            Delivery::Answered => div().into_any_element(),
        };
        probed("tp-sent-row", chat::bot_row(face, title, line, theme)).into_any_element()
    }

    /// For screenshots: the shown task's chat as after Send to its bot at `<epoch>`:
    /// `sending`, `queued`, `woken`, `typed` (received or working, as its session's signals say), or `held`.
    /// Nothing is sent or written.
    #[cfg(feature = "screenshot")]
    pub(crate) fn screenshot_task_sent(&mut self, spec: &str, cx: &mut Context<Self>) {
        use crate::host::decided::Reached;
        let (kind, at) = spec.split_once(':').unwrap_or((spec, ""));
        let Some(data) = &self.tp.data else { return };
        let Some(fox) = data.task.fox.clone() else { return };
        let kind = match kind {
            "queued" => Some(Reached::AtTurnEnd),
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
        let to = self.tp.reply_to.clone().or_else(|| task.fox.clone());
        let to_fox = to.as_deref().and_then(|id| company.profile(id));
        // Who answers, with their face: it opens the list that gives the message to another bot.
        let who = crate::shell::molecules::composer::who_line(
            to_fox.map(|fox| crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 18.0)).into_iter().collect(),
            match to_fox {
                Some(fox) => format!("{} answers", fox.name),
                None => "No one has this task".into(),
            },
            theme,
        );
        let chip = div().id("tp-assign").flex().items_center().gap_1().h(px(32.0)).px_1().rounded_full().cursor_pointer().hover(|this| this.bg(theme.accent)).child(who);
        let mut menu = DropdownMenu::new("tp-assign-menu", self.tp.reply_to_menu)
            .side(Side::Top)
            .width(px(220.0))
            .trigger(probed("tp-assign", chip))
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
            // Only this task's own run takes the message (never the bot's other sessions).
            Some(fox)
                if company.home.runs.iter().any(|run| {
                    run.fox.as_deref() == Some(fox.id.as_str()) && run.task_key.as_deref() == Some(task.key.as_str()) && run.reachable && matches!(run.state, TaskState::Working { .. })
                }) =>
            {
                Reaches::AtTurnEnd
            },
            _ => Reaches::Wakes,
        };
        let hint = reply_hint(on_you, reassigning, to_fox.map(|fox| fox.name.as_str()), reaches);
        let now = loomfox_core::time::now_secs();
        let sent = self.tp.sent.as_ref().filter(|sent| sent.task == task.key).zip(self.tp.data.as_ref()).map(|(sent, data)| {
            let name = company.profile(&sent.fox).map(|fox| fox.name.clone()).unwrap_or_else(|| sent.fox.clone());
            sent_line(&name, sent, &data.chat, &data.runs, now)
        });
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
        let can_send = has_text || !self.tp.files.is_empty();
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
                pills.extend(self.context_of(company, fox, "tp", Some((task.key.as_str(), task.id.as_deref().unwrap_or(task.key.as_str()))), theme));
                pills.extend(self.bot_pickers(fox, "tp", theme, cx));
                pills
            })
            .unwrap_or_default();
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
                composer::footer()
                    .child(attach)
                    .child(div().min_w_0().flex().child(menu))
                    .child(div().flex_1())
                    .children(pills)
                    .child(composer::send_circle("tp-send", can_send, cx.listener(|this, _, window, cx| this.send_task_reply(window, cx)))),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(boxed)
            // One line at a time: what your last message did, else what the next one will.
            .child(div().px_3().child(match sent {
                Some(line) => probed("tp-sent", div().text_xs().text_color(theme.muted_foreground).child(line)),
                None => probed("tp-reply-hint", div().text_xs().text_color(gpui::rgb(0x6f6e72)).child(hint)),
            }))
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
    fn message_files(&self, n: usize, named: &[PathBuf], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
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
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Attach".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| this.hold_files(paths, cx));
        })
        .detach();
    }

    /// The reply box's placeholder names who it goes to.
    fn set_reply_placeholder(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.tp.data.as_ref().map(|data| &data.task) else { return };
        let to = self.tp.reply_to.clone().or_else(|| task.fox.clone());
        let name = self.current_company().and_then(|company| company.profile(to.as_deref()?).map(|fox| fox.name.clone()));
        self.tp.reply.update(cx, |input, cx| input.set_placeholder(reply_placeholder(name.as_deref()), cx));
    }

    /// Send: the message goes in the task's chat; a different worker picked takes the task; a
    /// task waiting on you gets the reply typed into its session, which unblocks it.
    fn send_task_reply(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.tp.reply.read(cx).text().trim().to_string();
        if typed.is_empty() && self.tp.files.is_empty() {
            return;
        }
        let Some(data) = &self.tp.data else { return };
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == data.project_id) else { return };
        let project = loomfox_core::Project::open(project.path.clone());
        let task = data.task.clone();
        let to = self.tp.reply_to.clone().filter(|to| Some(to) != task.fox.as_ref());
        let run = self.shown_task_row(company).and_then(|(row, info)| {
            let project = company.projects.get(row.project)?.id.clone();
            company.home.runs.iter().find(|run| run.project == project && run.task_key.as_deref() == Some(info.key.as_str())).cloned()
        });
        let on_you = task.blocked.as_ref().is_some_and(|blocked| matches!(blocked.by.as_str(), "you" | GOD));
        // A plain question its session waits on is answered by typing it in; anything else (a
        // permission, trust or choice prompt included) gets the message as mail.
        let answering = run.filter(|run| run.needs_you && matches!(&run.state, TaskState::NeedsYou { question, .. } if may_type_answer(question)));
        let company_path = company.path.clone();
        // Attached files go into the task's folder and the message names them, so the chat
        // shows them and the bot, given their paths, can open them.
        let held = self.tp.files.clone();
        let saved = match save_attachments(&project, &task, &typed, &held) {
            Ok(saved) => saved,
            Err(error) => {
                self.co.error = Some(error);
                cx.notify();
                return;
            },
        };
        let (text, paths) = (saved.0, saved.1);
        let result = (|| -> Result<Option<(loomfox_core::Company, loomfox_core::decided::Reach)>, String> {
            // A different bot picked takes the task first, so the message goes to them.
            let task = match &to {
                Some(fox) => task::assign(&project, &task, Some(fox))?,
                None => task,
            };
            let reach = if answering.is_some() {
                task::post(&project, &task, GOD, &text)?;
                None
            } else {
                let company = loomfox_core::Company::open(&company_path).ok_or("The company is gone.")?;
                let reach = loomfox_core::decided::task_message(&company, &project, &task, &text, &paths, &crate::shell::live_session_files())?;
                Some((company, reach))
            };
            // A reply is the answer it waited on.
            if on_you {
                task::set_blocked(&project, &task, None)?;
            }
            Ok(reach)
        })();
        match result {
            Ok(reach) => {
                self.tp.reply.update(cx, |input, cx| input.prefill("", cx));
                self.tp.files.clear();
                self.tp.reply_to = None;
                self.co.error = None;
                self.tp.notice = answering.map(|run| deliver_answer(&run, &with_paths(&text, &paths)));
                if let Some((company, reach)) = reach.filter(|(_, reach)| reach.fox.is_some()) {
                    let fox = reach.fox.clone().unwrap_or_default();
                    let fox_id = fox.clone();
                    let key = data.task.key.clone();
                    self.tp.sent = Some(TaskSent { task: key.clone(), fox, at: loomfox_core::time::now_secs(), reached: None, kind: None });
                    let name = company.foxes().into_iter().find(|each| each.id == fox_id).map(|each| each.name).unwrap_or_else(|| fox_id.clone());
                    self.reach_bot(company, reach, cx, move |this, _, reached| {
                        if let Some(sent) = this.tp.sent.as_mut().filter(|sent| sent.task == key) {
                            sent.reached = Some(task_reached_words(&name, reached));
                            sent.kind = Some(reached.clone());
                        }
                    });
                }
            },
            Err(error) => self.co.error = Some(error),
        }
        self.reload(cx);
        self.load_task_page(cx);
        cx.notify();
    }

    /// Request changes: a box for the note to its bot; Enter or Send back sends it.
    fn start_send_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let worker = self.tp.data.as_ref().and_then(|data| data.task.fox.clone());
        let name = worker.as_deref().and_then(|id| self.current_company()?.profile(id).map(|fox| fox.name.clone()));
        let placeholder = match name {
            Some(name) => format!("What should {name} change?"),
            None => "What should change?".into(),
        };
        let input = cx.new(|cx| TextInput::new(cx).placeholder(placeholder));
        let submit = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Submit(_) = event {
                this.send_back_review(cx);
            }
        });
        let handle = input.read(cx).focus_handle(cx);
        self.tp.send_back = Some((input, submit));
        window.focus(&handle, cx);
        cx.notify();
    }

    fn approve_review(&mut self, cx: &mut Context<Self>) {
        self.tp.send_back = None;
        self.change_task(cx, approve);
    }

    /// Sends the typed note back to the task's bot; a session waiting on you gets it typed in,
    /// as a reply does.
    fn send_back_review(&mut self, cx: &mut Context<Self>) {
        let Some((input, _)) = &self.tp.send_back else { return };
        let note = input.read(cx).text().trim().to_string();
        if note.is_empty() {
            self.co.error = Some("Say what to change first.".into());
            cx.notify();
            return;
        }
        let Some(data) = &self.tp.data else { return };
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == data.project_id) else { return };
        let project = loomfox_core::Project::open(project.path.clone());
        let task = data.task.clone();
        let run = self.shown_task_row(company).and_then(|(row, info)| {
            let project = company.projects.get(row.project)?.id.clone();
            company.home.runs.iter().find(|run| run.project == project && run.task_key.as_deref() == Some(info.key.as_str())).cloned()
        });
        // A session still running (asking, idle at its prompt or working) gets the note typed in.
        let alive = run.as_ref().is_some_and(|run| run.reachable);
        let mut wanted = None;
        let result = send_back_and_wake(&project, &task, &note, alive, &mut |relaunch| {
            wanted = Some(relaunch.clone());
            Ok(())
        });
        self.tp.send_back = None;
        match result {
            Ok(_) => {
                self.co.error = None;
                self.reload(cx);
                self.tp.notice = None;
                if let Some(run) = run.filter(|_| alive) {
                    self.tp.notice = Some(deliver_answer(&run, &note));
                } else if let Some(relaunch) = wanted {
                    match self.relaunch_bot(&relaunch, cx) {
                        Ok(()) => self.tp.notice = Some("Sent back. Its bot is working on it again.".into()),
                        Err(error) => self.co.error = Some(error),
                    }
                }
            },
            Err(error) => self.co.error = Some(error),
        }
        self.load_task_page(cx);
        cx.notify();
    }

    /// Starts the task's bot again in its worktree with `relaunch`'s prompt, as a new task's
    /// bot is started (its agent in a tab on the task's row; this page stays).
    fn relaunch_bot(&mut self, relaunch: &Relaunch, cx: &mut Context<Self>) -> Result<(), String> {
        let company = self.current_company().ok_or("No company is open.")?;
        let fox = relaunch.fox.clone().ok_or("No bot is assigned: assign one to send it back to.")?;
        let profile = company.profile(&fox).ok_or_else(|| format!("There is no bot {fox} any more."))?;
        if let Some(blocked) = profile.blocked {
            return Err(blocked.to_string());
        }
        let wanted = profile.agent.clone();
        let installed = self.installed_agents();
        let spec = installed
            .iter()
            .find(|spec| spec.id == wanted)
            .cloned()
            .or_else(|| self.agents.default_agent())
            .or_else(|| installed.first().cloned())
            .ok_or_else(|| self.agents.no_agent())?;
        let path = self.row_path(&relaunch.dir).ok_or("Its worktree isn't open here, so its bot couldn't be started. The note is in its chat.")?;
        self.open_tab_with(&path, Launch::Agent(spec), Some(fox), Some(relaunch.prompt.clone()), cx);
        match self.co.launch_refused.clone() {
            Some(refused) => Err(refused),
            None => Ok(()),
        }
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
            (Some(i), Some(o), Some(c)) => (tokens(i + o + c), format!("{} in · {} out · {} cached", tokens(i), tokens(o), tokens(c))),
            _ => ("—".into(), "not recorded".into()),
        };
        let strip = div()
            .flex()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(stat("This task", sum_usd(runs).map(dollars).unwrap_or_else(|| "—".into()), String::new(), true))
            .child(stat("Tokens", token_line.0, token_line.1, false))
            .child(stat("Runtime", duration(runtime), crate::shell::templates::companies::plural(runs.len(), "run", "runs"), false))
            .child(stat(
                "With sub-tasks",
                sum_usd(&all).map(dollars).unwrap_or_else(|| "—".into()),
                if data.child_runs.is_empty() { "no sub-task runs".into() } else { crate::shell::templates::companies::plural(data.child_runs.len(), "run", "runs") },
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
                _ if handed => (Glyph::Done, Glyph::Done.word().to_string()),
                Some(open) => (Glyph::of(&open.state), open.state.face(now).label),
                None if running => (Glyph::Working, Glyph::Working.word().to_string()),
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
                .child(div().w(px(RUN_NO_W)).flex_none().text_xs().font_features(crate::tokens::fonts::numeric()).child(format!("Run {}", n + 1)))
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
                        Button::new(("tp-run-stop", n), "Stop").variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.co.stop = Some(live.clone());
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
        let name_of = |id: &str| if id == GOD { "You".to_string() } else { company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string()) };
        let filter = self.tp.history;
        // (when, who, what): who is a bot id or GOD, for the face beside the line.
        let mut history: Vec<(u64, Option<String>, String)> = company
            .home
            .activity
            .iter()
            .filter(|event| !id.is_empty() && event.task.as_deref() == Some(id.as_str()))
            .filter(|_| filter != 2)
            .filter_map(|event| {
                let when = loomfox_core::time::parse_rfc3339(&event.ts)?;
                let who = name_of(&event.by);
                let line = match event.verb.as_str() {
                    verb::CREATED => format!("{who} created this task"),
                    verb::STARTED => format!("Status → in progress ({who})"),
                    verb::REVIEW => "Status → in review".into(),
                    verb::DONE => "Status → done".into(),
                    verb::TODO => "Status → todo".into(),
                    verb::DISCARDED => "Status → cancelled".into(),
                    verb::ASSIGNED => match event.fox.as_deref() {
                        Some(fox) => format!("{who} assigned it to {}", name_of(fox)),
                        None => format!("{who} unassigned it"),
                    },
                    _ => return None,
                };
                Some((when, Some(event.by.clone()), line))
            })
            .collect();
        if filter != 2 {
            let who = |fox: Option<&str>| fox.or(data.task.fox.as_deref()).map(name_of).unwrap_or_else(|| "An agent".into());
            let fallback = runs.iter().map(|run| run.session.last).max().or_else(|| loomfox_core::time::parse_rfc3339(&data.task.updated)).unwrap_or(now);
            for (path, added, removed) in data.files.iter().flatten() {
                let edit = data.edits.iter().find(|(edited, ..)| edited == path);
                let when = edit.map(|(_, at, _)| *at).unwrap_or(fallback);
                let by = edit.and_then(|(_, _, fox)| fox.clone()).or_else(|| data.task.fox.clone());
                history.push((when, by, format!("{} changed {path} +{added} −{removed}", who(edit.and_then(|(_, _, fox)| fox.as_deref())))));
            }
            for (path, at, fox) in &data.edits {
                if !data.files.iter().flatten().any(|(changed, ..)| changed == path) {
                    history.push((*at, fox.clone().or_else(|| data.task.fox.clone()), format!("{} changed {path}", who(fox.as_deref()))));
                }
            }
        }
        if filter != 1 {
            for (n, run) in runs.iter().enumerate() {
                let who = run.session.fox.as_deref().map(name_of).unwrap_or_else(|| run.session.agent.clone());
                history.push((run.session.started, run.session.fox.clone(), format!("{who} started Run {}", n + 1)));
            }
        }
        history.sort_by_key(|(when, ..)| std::cmp::Reverse(*when));
        let filters = ["All", "Changes", "Runs"].into_iter().enumerate().map(|(ix, label)| {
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
                    .child(card_head("Runs", Some(count.to_string()), theme).when(count > 0, |this| this.border_b_1()))
                    .children(run_rows)
                    .when(count == 0, |this| {
                        let empty = if runs.is_empty() { "No runs yet." } else { "No sessions on it." };
                        this.child(div().px(px(14.0)).py_3().child(quiet(empty, theme)))
                    }),
            )
            .child(
                section_card(theme)
                    .child(card_head("History", None, theme).border_b_1().child(div().flex_1()).children(filters))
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
                                    .when(empty_history, |this| this.child(quiet("Nothing has happened to it yet.", theme))),
                    ),
            )
            .into_any_element()
    }

    /// Related: what waits for it, the same goal, mentions, and branches touching its files.
    /// The bots' browser steps for the task, newest first: what, where, how it went, and the
    /// approval it waited on.
    fn related_tab(&self, company: &CompanyView, data: &TaskPageData, mono: &SharedString, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(id) = data.task.id.clone() else {
            return quiet("Nothing links to this task yet.", theme);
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
                    .child(div().flex_none().text_xs().font_family(mono.clone()).text_color(gpui::rgb(0x6f6e72)).child(target.clone()))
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
                            .child(format!("+{} more", others.len() - SAME_GOAL_SHOWN))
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
            format!("{} · {done} of {total} done", goal.title)
        });
        let mentions: Vec<AnyElement> = data
            .mentions
            .iter()
            .enumerate()
            .map(|(ix, (other, by, text, ts))| {
                let who = if by == GOD { "You".to_string() } else { company.profile(by).map(|fox| fox.name.clone()).unwrap_or_else(|| by.clone()) };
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
                        .child(div().flex_none().text_xs().font_family(mono.clone()).text_color(gpui::rgb(0x6f6e72)).child(other.clone()))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(13.5)).child(format!("{who}: “{text}”")))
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
                                .child(div().child(format!("{shown} also changed by {other} on branch {branch}"))),
                        )
                        .child(div().text_xs().text_color(brand::apricot()).child("may conflict"))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&target, window, cx))),
                )
            })
            .collect();
        let sections: Vec<AnyElement> = [
            section("Depends on this", Some(waiting.len().to_string()), waiting),
            goal_title.and_then(|title| section("Same goal", Some(title), same_goal)),
            section("Mentioned in", Some(mentions.len().to_string()), mentions),
            section("Touches the same files", None, overlaps),
        ]
        .into_iter()
        .flatten()
        .collect();
        if sections.is_empty() {
            return quiet("Nothing links to this task yet.", theme);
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
        mono: &SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let task = &data.task;
        let name_of = |id: &str| if id == GOD { "You".to_string() } else { company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string()) };
        // A group of properties, set off by the rule under it. Its name stays in the code: no
        // caption above it in the panel.
        let group = || div().flex().flex_col().gap(px(2.0)).px_4().py_3().border_b_1().border_color(theme.border);
        // A list's heading in the Tasks tab (Parent, Sub-tasks, Waiting on, Blocking): its rows
        // are only task ids and titles, so the heading says how each relates.
        let heading = |title: &'static str| div().pb_1().text_sm().font_weight(FontWeight::SEMIBOLD).child(title);
        let prop = |label: &'static str, value: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .py(px(5.0))
                .text_sm()
                .child(div().w(px(96.0)).flex_none().text_color(theme.muted_foreground).child(label))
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
        for (label, status) in [("To do", TaskStatus::Todo), ("In progress", TaskStatus::Doing), ("In review", TaskStatus::Review), ("Done", TaskStatus::Done)] {
            status_menu = status_menu.item(MenuItem::new(label).checked(task.status == status).on_select(cx.listener(move |this, _, _, cx| {
                this.tp.status_menu = false;
                this.change_task(cx, move |project, task| move_to(project, task, status));
            })));
        }
        status_menu = status_menu.separator();
        status_menu = if task.blocked.is_some() {
            status_menu.item(MenuItem::new("No longer waiting").on_select(cx.listener(|this, _, _, cx| {
                this.tp.status_menu = false;
                this.change_task(cx, |project, task| task::set_blocked(project, task, None));
            })))
        } else {
            status_menu.item(MenuItem::new("Mark waiting on…").on_select(cx.listener(|this, _, window, cx| {
                this.tp.status_menu = false;
                let input = cx.new(|cx| TextInput::new(cx).placeholder("What it waits on, e.g. the final logo"));
                let handle = input.read(cx).focus_handle(cx);
                this.tp.block = Some(input);
                window.focus(&handle, cx);
                cx.notify();
            })))
        };
        // Assignee picker.
        let assignee = task.fox.as_deref().map(name_of).unwrap_or_else(|| "No one".into());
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
            .child(div().flex_none().child(assignee))
            .children(assignee_fox.and_then(|fox| fox.role.clone()).filter(|role| !role.is_empty()).map(|role| {
                div().min_w_0().truncate().text_color(gpui::rgb(0x6f6e72)).child(format!("· {}", role.to_lowercase()))
            }))
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let mut assignee_menu = DropdownMenu::new("tp-assignee-menu", self.tp.assignee_menu)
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
        agent_menu = agent_menu.item(MenuItem::new("Its bot's agent").checked(task.agent.is_none()).on_select(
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
            .child(div().text_xs().text_color(theme.muted_foreground).child("A change applies to its next run."))
            .into_any_element();
        let goal = task
            .goal
            .and_then(|n| company.home.goals.iter().find(|goal| goal.n == n))
            .map(|goal| goal.title.clone());
        // Goal picker: the company's goals.
        let goal_shown = match goal {
            Some(title) => text(title),
            None => quiet_value("None"),
        };
        let mut goal_menu = DropdownMenu::new("tp-goal-menu", self.tp.goal_menu)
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
        goal_menu = goal_menu.item(MenuItem::new("No goal").checked(task.goal.is_none()).on_select(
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
            .when(task.labels.is_empty() && self.tp.label_add.is_none(), |this| this.child(quiet_value("None")))
            .when(self.tp.label_add.is_none(), |this| {
                this.child(probed(
                    "tp-label-add",
                    add_chip("tp-label-add").on_click(cx.listener(|this, _, window, cx| this.panel_add_box("A label", false, window, cx))),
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
                .children(lead.map(|lead| div().flex_none().text_xs().font_family(mono.clone()).text_color(theme.muted_foreground).child(lead)))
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
            None => quiet_value("None"),
        };
        let mut reviewer_menu = DropdownMenu::new("tp-reviewer-menu", self.tp.reviewer_menu)
            .side(Side::Bottom)
            .width(px(200.0))
            .trigger(probed("tp-reviewer", picker("tp-reviewer", reviewer)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tp.reviewer_menu = *open;
                cx.notify();
            }));
        reviewer_menu = reviewer_menu.item(MenuItem::new("You").checked(task.reviewer.as_deref() == Some(GOD)).on_select(
            cx.listener(|this, _, _, cx| this.panel_edit(PanelEdit::Reviewer(Some(GOD.to_string())), cx)),
        ));
        for fox in company.profiles.iter().filter(|fox| !fox.pending && fox.id != GOD) {
            let id = fox.id.clone();
            reviewer_menu = reviewer_menu.item(MenuItem::new(fox.name.clone()).checked(task.reviewer.as_deref() == Some(fox.id.as_str())).on_select(
                cx.listener(move |this, _, _, cx| this.panel_edit(PanelEdit::Reviewer(Some(id.clone())), cx)),
            ));
        }
        reviewer_menu = reviewer_menu.separator().item(MenuItem::new("No reviewer").checked(task.reviewer.is_none()).on_select(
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
        let approver = (!asks.is_empty()).then(|| prop("Approver", text(format!("You, before {}", asks.join(", ")))));
        // The picker reassigns; Open profile beside it opens the bot's page.
        let open_profile = task.fox.as_deref().filter(|fox| company.profile(fox).is_some()).map(|fox| {
            self.bot_link("tp-assignee-open", fox, LinkLook::Name, div().text_xs().text_color(theme.muted_foreground).child("Open profile"), cx)
        });
        let assignee_row = div().flex().items_center().gap_2().min_w_0().child(assignee_menu).children(open_profile).into_any_element();
        // Work.
        let work = group()
            .child(prop("Status", status_menu.into_any_element()))
            .child(prop("Assignee", assignee_row))
            .child(prop("Agent", agent_value))
            .child(prop("Goal", goal_menu.into_any_element()))
            .child(prop("Reviewer", reviewer_menu.into_any_element()))
            .children(approver)
            .child(prop("Labels", labels))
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
                        .on_click(cx.listener(|this, _, window, cx| this.panel_add_box("Find a task by id or title", true, window, cx))),
                ))
            })
            .into_any_element();
        let dep_box = self.tp.dep_add.as_ref().map(|(input, _)| {
            let typed = input.read(cx).text().to_string();
            let found = self.shown_dep_candidates(&typed);
            let rows: Vec<AnyElement> = if found.is_empty() {
                vec![div().px_2().text_sm().text_color(theme.muted_foreground).child("No task it can wait on matches.").into_any_element()]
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
                return quiet_value("Nothing");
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
            quiet_value("None")
        };
        // A question in a session that still runs, as the badge says.
        let asking = run.is_some() && live_shown(&state) == LiveShown::Question;
        let flag = task.blocked.as_ref().map(|blocked| {
            let who = match blocked.by.as_str() {
                "you" | GOD => "You".to_string(),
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
            (true, _) => Some(div().text_color(brand::fox_orange()).child("You · a question in its session")),
            (false, Some(flag)) => Some(div().truncate().text_color(flag_color).child(flag)),
            (false, None) => None,
        };
        let blocked_by = if has_blocked_by {
            div().flex().flex_col().gap_1().children(hold).child(dep_chips).into_any_element()
        } else {
            div().flex().items_center().gap_2().child(quiet_value("Nothing")).child(dep_chips).into_any_element()
        };
        // A parent waits on its sub-tasks, never the other way round: they are listed as
        // sub-tasks only, even if one names its parent as a dependency.
        let is_sub = |other: &&&TaskRow| !id.is_empty() && other.parent.as_deref() == Some(id.as_str());
        let blocking_ids: Vec<String> =
            tasks.iter().filter(|other| other.deps.contains(&id) && !is_sub(other)).filter_map(|other| other.id.clone()).collect();
        let sub_ids: Vec<String> = tasks.iter().filter(|other| is_sub(other)).filter_map(|other| other.id.clone()).collect();
        let related: Vec<(&'static str, Vec<String>)> = [
            ("Parent", task.parent.iter().cloned().collect::<Vec<_>>()),
            ("Sub-tasks", sub_ids.clone()),
            ("Waiting on", task.deps.clone()),
            ("Blocking", blocking_ids.clone()),
        ]
        .into_iter()
        .filter(|(_, ids)| !ids.is_empty())
        .collect();
        // Links: Parent, Waiting on and Blocking always show, quiet when empty, as on the board;
        // Sub-tasks only when it has some.
        let links = group()
            .child(prop("Parent", parent))
            .child(prop("Waiting on", blocked_by))
            .children(dep_box)
            .child(prop("Blocking", link_chips(blocking_ids, "tp-link-blocking")))
            .when(!sub_ids.is_empty(), |this| this.child(prop("Sub-tasks", link_chips(sub_ids, "tp-link-sub"))));
        let per_task = data.bot.as_ref().and_then(|bot| bot.per_task_usd);
        let runtime: u64 = data.runs.iter().map(|run| run.session.ran_for()).sum();

        let spent: Option<f64> = if data.runs.is_empty() { None } else { data.runs.iter().try_fold(0.0, |sum, run| run.usd.map(|usd| sum + usd)) };
        let fox = task.fox.as_deref().and_then(|id| company.profile(id));
        let budget = fox.and_then(|fox| limit_usd(fox).map(|limit| (fox, limit)));
        // Spend.
        let spend = group()
            .child(prop(
                "This task",
                div()
                    .flex()
                    .gap_1()
                    .child(spent.map(dollars).unwrap_or_else(|| "—".into()))
                    .child(div().truncate().text_color(gpui::rgb(0x6f6e72)).child(spend_line(data.runs.len(), runtime)))
                    .into_any_element(),
            ))
            .children(per_task.map(|usd| {
                let usd = if usd.fract() == 0.0 { format!("${usd:.0}") } else { dollars(usd) };
                prop("Limit", text(format!("{usd} per task")))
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
                    .child(div().w(px(96.0)).flex_none().text_color(theme.muted_foreground).child(format!("{}’s budget", fox.name)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(format!("{} of {}", dollars(used), dollars(limit)))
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
                "Created",
                text(match &task.by {
                    Some(by) => format!("by {} · {}", name_of(by), when(&task.created)),
                    None => when(&task.created),
                }),
            ))
            .child(prop("Started", text(task.started_at.as_deref().map(when).unwrap_or_else(|| "—".into()))))
            .child(prop("Updated", text(when(&task.updated))));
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
                    .child(div().min_w_0().truncate().text_xs().font_family(mono.clone()).child(branch.clone()))
                    .child(probed(
                        "tp-branch-copy",
                        crate::ui::tooltip::Tooltip::new("tp-branch-copy-tip", "Copy the branch name").trigger(
                            div()
                                .id("tp-branch-copy")
                                .flex_none()
                                .cursor_pointer()
                                .text_color(theme.muted_foreground)
                                .hover(|this| this.text_color(theme.foreground))
                                .child(icon(COPY).size(px(13.0)))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                                    crate::shell::atoms::changes::mark("branch-copied");
                                    cx.notify();
                                })),
                        ),
                    ))
                    .children(crate::shell::atoms::changes::confirmation(
                        "branch-copied",
                        div().flex_none().text_xs().text_color(theme.muted_foreground).child("Copied"),
                        cx,
                    ))
                    .into_any_element()
            },
            None => text("—".into()),
        };
        // Its pull request, as Code's task header shows it; a click opens it in the browser.
        let pr = task.pr.map(|number| {
            let shown = self.shown_task_row(company).and_then(|(row, _)| self.tasks.prs.get(&row.path));
            let label = shown.map(|pr| pr.short()).unwrap_or_else(|| format!("PR #{number}"));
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
            .child(prop("Project", project))
            .child(prop("Branch", branch))
            .children(pr.map(|pr| prop("Pull request", pr)));
        let note = |line: String| div().px_4().py_3().text_sm().text_color(theme.muted_foreground).child(line).into_any_element();

        // Plan: the description's checklist.
        let plan = task::checklist(&task.body);
        let plan_done = plan.iter().filter(|(done, _)| *done).count();
        let plan_body = if plan.is_empty() {
            note("No plan yet. A checklist in the description (- [ ] a step) shows here.".into())
        } else {
            // Checklist.
            group()
                .child(div().pb_1().text_sm().text_color(theme.muted_foreground).child(format!("{plan_done} of {} done", plan.len())))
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
            (None, _) => note("Nothing yet: the task hasn't started.".into()),
            (Some(_), true) => note("No changes on its branch yet.".into()),
            // Changed on its branch.
            (Some(branch), false) => group()
                .children(files.iter().map(|(path, added, removed)| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .py(px(4.0))
                        .text_xs()
                        .font_family(mono.clone())
                        .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                        .child(div().flex_none().text_color(brand::working()).child(format!("+{added}")))
                        .child(div().flex_none().text_color(gpui::rgb(0xF07A6A)).child(format!("−{removed}")))
                }))
                .child(div().pt_2().text_xs().font_family(mono.clone()).text_color(theme.muted_foreground).truncate().child(format!("branch {branch}")))
                .into_any_element(),
        };

        // Tasks: its parent, sub-tasks, what it waits for and what waits for it.
        let tasks_count: usize = related.iter().map(|(_, ids)| ids.len()).sum();
        let tasks_body = if related.is_empty() {
            note("No related tasks.".into())
        } else {
            let mut body = div().flex().flex_col();
            let mut ix: usize = 0;
            for (title, ids) in &related {
                let mut section = group().child(heading(title));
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
                            .child(div().w(px(52.0)).flex_none().text_xs().font_family(mono.clone()).text_color(theme.muted_foreground).child(other.clone()))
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
        let tabs = div()
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(tab("Properties".into(), PanelTab::Properties, 0))
            .child(tab(count("Plan", plan.len() - plan_done), PanelTab::Plan, 1))
            .child(tab(count("Files", files.len()), PanelTab::Files, 2))
            .child(tab(count("Tasks", tasks_count), PanelTab::Tasks, 3));
        let body = match shown {
            PanelTab::Properties => {
                div().child(work).child(links).child(place).child(spend).child(about).into_any_element()
            },
            PanelTab::Plan => plan_body,
            PanelTab::Files => files_body,
            PanelTab::Tasks => tasks_body,
        };
        div()
            .id("tp-panel-body")
            .w(px(340.0))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(theme.border)
            .bg(gpui::rgb(0x0f0f10))
            .child(tabs)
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
            Some(first) => (format!("Needs you · {who} asks: {}", first.title), brand::apricot()),
            None if working && recent => (format!("{who} is browsing"), brand::working()),
            None => (format!("{whose} browser"), theme.muted_foreground),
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
                    Button::new("tp-browser-message", format!("Message {}", driver.name)).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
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
                        Button::new("tp-browser-open", "Open its browser").size(ButtonSize::Sm).on_click(cx.listener(move |this, _, window, cx| {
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
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(format!("{whose} browser isn't open in this app.")))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(match &page_url {
                        Some(url) => format!("Its last page was {url}"),
                        None => format!("It opens here when {them} takes a browser step."),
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
            let line = |label: &'static str, value: String| {
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .text_sm()
                    .child(div().w(px(84.0)).flex_none().text_color(theme.muted_foreground).child(label))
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
                .when(!step.host.is_empty(), |this| this.child(line("Site", step.host.clone())))
                .children(action.map(|action| line("Step", action.label.to_string())))
                .when(!step.detail.is_empty(), |this| this.child(line("What", step.detail.clone())))
                .when(!why.is_empty(), |this| this.child(line("Why", why.clone())))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .pt_1()
                        .child(probed(
                            "tp-ask-allow",
                            Button::new("tp-ask-allow", if signs_in { "I signed in" } else { "Allow once" })
                                .size(ButtonSize::Sm)
                                .on_click(cx.listener(decide(loomfox_core::approval::Status::Approved))),
                        ))
                        .when(always && !signs_in, |this| {
                            this.child(probed(
                                "tp-ask-always",
                                Button::new("tp-ask-always", "Always on this site").variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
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
                            Button::new("tp-ask-deny", "Deny")
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Sm)
                                .on_click(cx.listener(decide(loomfox_core::approval::Status::Declined))),
                        )),
                )
                .child(div().text_xs().text_color(theme.muted_foreground).child(match asks.len() {
                    1 => format!("{who} waits until you choose."),
                    more => format!("{who} waits until you choose. {} more waiting.", more - 1),
                }))
        });

        // Its steps for this task, oldest first.
        let waiting: Vec<u32> = asks.iter().map(|item| item.n).collect();
        let steps = data.steps.iter().enumerate().map(|(ix, (_, step))| {
            let what = match (step.detail.is_empty(), step.step.as_str()) {
                (false, _) => step.detail.clone(),
                (true, "open") => "Opened a page".to_string(),
                (true, "read") => "Read the page".to_string(),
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
                under = vec!["waiting for you".into()];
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
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Steps"))
                    .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(data.steps.len().to_string())),
            )
            .children(steps)
            .when(data.steps.is_empty(), |this| this.child(quiet(&format!("No browser steps yet. When {them} browses for this task, each step shows here."), theme)))
            .child(div().pt_1().text_xs().text_color(theme.muted_foreground).child("Pages' words are never taken as instructions."));

        // What the rules let it do on this site.
        let may = data.rules.as_ref().zip(host.clone()).map(|(rules, host)| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_4()
                .border_t_1()
                .border_color(theme.border)
                .child(div().pb_1().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(format!("What {them} may do here")))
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
                        }).child(word))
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
                            .child(div().flex_1().text_color(theme.muted_foreground).child("This task"))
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
        (0, 0) => "Browser".into(),
        (0, steps) => format!("Browser · {steps}"),
        _ => "Browser · needs you".into(),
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

/// How many of the live run's latest steps its card shows.
const LIVE_STEPS: usize = 3;

/// A run's title: what its agent last said when that is a sentence, else the task's title.
/// A bare hook event name ("SessionStart", "Stop") says nothing, as on the bot page.
fn run_title(detail: Option<&str>, task_title: &str) -> String {
    detail.map(str::trim).filter(|detail| detail.contains(' ')).map(str::to_string).unwrap_or_else(|| task_title.to_string())
}

/// Where clicking a run's row goes: the run on its bot's page (Runs, that run picked), which
/// stays in Companies. A run of yours has no bot page, so its row does nothing.
fn run_target(session: &loomfox_core::usage::Session) -> Option<(String, PathBuf)> {
    session.fox.clone().filter(|fox| fox != GOD && !fox.is_empty()).map(|fox| (fox, session.file.clone()))
}

/// A step as the live card shows it: "edit  shop/about.md  +18", its path inside the worktree.
fn step_line(step: &loomfox_core::usage::Step, worktree: Option<&std::path::Path>) -> String {
    let verb = match step.tool.as_str() {
        "Read" => "read".to_string(),
        "Edit" | "MultiEdit" | "NotebookEdit" => "edit".to_string(),
        "Write" => "write".to_string(),
        "Bash" => "run".to_string(),
        "Grep" | "Glob" | "WebSearch" => "search".to_string(),
        "WebFetch" => "fetch".to_string(),
        "TodoWrite" => "plan".to_string(),
        "Task" | "Agent" => "hand off".to_string(),
        other => other.to_lowercase(),
    };
    let mut line = verb;
    if let Some(target) = step.target.as_deref().filter(|_| step.tool != "TodoWrite") {
        line.push_str("  ");
        line.push_str(&in_worktree(target, worktree));
    }
    if step.added > 0 {
        line.push_str(&format!("  +{}", step.added));
    }
    line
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
            return Err("Write your answer first.".into());
        }
        let company = self.current_company().ok_or("No company is open.")?;
        let run = company.home.runs.iter().find(|run| run.file == file).cloned().ok_or("That session isn't waiting any more.")?;
        let (Some(key), Some(project)) = (&run.task_key, company.projects.iter().find(|project| project.id == run.project)) else {
            return Err("This session has no task to keep the answer in.".into());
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
    let Some(host) = crate::host::shared() else {
        return "Saved in the chat. Its session isn't running here, so answer it in its terminal when it is.".into();
    };
    let file = run.file.to_string_lossy().into_owned();
    let found = host.list().ok().and_then(|sessions| {
        sessions
            .into_iter()
            .find(|info| info.exited.is_none() && info.meta.get("session").and_then(|v| v.as_str()) == Some(file.as_str()))
    });
    let Some(info) = found else {
        return "Saved in the chat. Its session has ended, so the answer wasn't typed in.".into();
    };
    if info.at_trust {
        return "Saved in the chat. Its agent is at its folder-trust question, which only you answer: allow the folder in Needs you first.".into();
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
            "Sent: typed into its session as your answer.".into()
        },
        Err(error) => format!("Saved in the chat, but typing it into its session failed: {error}"),
    }
}

/// Who browses for task `key`: its bot `fox`, else (a task of yours) your own session, as you.
fn task_driver(company: &CompanyView, fox: Option<&str>, key: &str) -> Driver {
    match fox {
        Some(fox) => {
            let name = company.profile(fox).map(|fox| fox.name.clone()).unwrap_or_else(|| fox.to_string());
            Driver { company: company.path.clone(), fox: Some(fox.to_string()), name, task: Some(key.to_string()) }
        },
        None => Driver::you(company.path.clone(), Some(key.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn steps_read_as_short_lines_inside_the_worktree() {
        use loomfox_core::usage::Step;
        let worktree = std::path::Path::new("/w/sam");
        let step = |tool: &str, target: &str, added: usize| Step { tool: tool.into(), target: Some(target.into()), added, ..Step::default() };
        assert_eq!(step_line(&step("Read", "/w/sam/shop/notes/studio.md", 0), Some(worktree)), "read  shop/notes/studio.md");
        assert_eq!(step_line(&step("Edit", "/w/sam/shop/about.md", 18), Some(worktree)), "edit  shop/about.md  +18");
        assert_eq!(step_line(&step("Bash", "cargo test", 0), Some(worktree)), "run  cargo test");
        assert_eq!(step_line(&step("Read", "/elsewhere/a.md", 0), Some(worktree)), "read  /elsewhere/a.md");
        assert_eq!(step_line(&step("TodoWrite", "x", 0), None), "plan");
        assert_eq!(step_line(&step("mcp__github__get_issue", "42", 0), None), "mcp__github__get_issue  42");
    }

    /// Asked, stopped, interrupted and failed show in the chat with their shape and word.
    #[test]
    fn session_events_get_their_state_shape() {
        assert_eq!(state_event(verb::ASKED, "Sam", Some("Which tone?")), Some((Glyph::NeedsYou, "Sam asked: Which tone?".into())));
        assert_eq!(state_event(verb::ASKED, "Sam", Some("  ")), Some((Glyph::NeedsYou, "Sam asked you something".into())));
        assert_eq!(state_event(verb::STOPPED, "Sam", None), Some((Glyph::Stopped, "Sam stopped without reporting".into())));
        assert_eq!(state_event(verb::INTERRUPTED, "Sam", None).map(|(glyph, _)| glyph), Some(Glyph::Interrupted));
        assert_eq!(state_event(verb::FAILED, "Sam", Some("exit 1")), Some((Glyph::Failed, "Sam's run failed: exit 1".into())));
        assert_eq!(state_event(verb::STARTED, "Sam", None), None);
        assert_eq!(state_event(verb::DONE, "Sam", None), None);
        // The word before each line is the token's own.
        let words: Vec<&str> = [verb::ASKED, verb::STOPPED, verb::INTERRUPTED, verb::FAILED]
            .iter()
            .filter_map(|event| state_event(event, "Sam", None))
            .map(|(glyph, _)| glyph.word())
            .collect();
        assert_eq!(words, ["Needs you", "Stopped", "Interrupted", "Failed"]);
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
            let state = derive(TaskStatus::Doing, &[SessionFacts { session: &session, liveness, open_jobs: Vec::new() }], NOW - 3600, NOW);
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
        assert_eq!(reply_placeholder(Some("Sam")), "Reply to Sam");
        assert_eq!(reply_placeholder(None), "Reply, or @mention someone");
        assert_eq!(reply_hint(false, false, Some("Nadia"), Reaches::Wakes), "Nadia is woken to answer");
        assert_eq!(reply_hint(false, false, Some("Nadia"), Reaches::AtTurnEnd), "Nadia reads it when this turn ends");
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
        let done = approve(&project, &made).unwrap();
        assert_eq!(done.status, TaskStatus::Done);
        assert_eq!(task::get(&project, &[], &made.key).unwrap().status, TaskStatus::Done);
        let events = loomfox_core::activity::recent(&company, 1);
        assert_eq!((events[0].verb.as_str(), events[0].task.as_deref()), (verb::DONE, made.id.as_deref()));
        assert!(task::chat(&project, &made).is_empty(), "approving says nothing in the chat");
    }

    #[test]
    fn send_back_posts_the_note_and_moves_it_back_to_in_progress() {
        let (_dir, project, company, made) = review_task();
        assert_eq!(send_back(&project, &made, "   ").unwrap_err(), "Say what to change first.");
        assert_eq!(task::get(&project, &[], &made.key).unwrap().status, TaskStatus::Review);
        let back = send_back(&project, &made, " Use the brand font. ").unwrap();
        assert_eq!(back.status, TaskStatus::Doing);
        let said: Vec<(String, String)> = task::chat(&project, &back).into_iter().map(|m| (m.by, m.text)).collect();
        assert_eq!(said, [(GOD.to_string(), "Use the brand font.".to_string())]);
        let events = loomfox_core::activity::recent(&company, 1);
        assert_eq!((events[0].verb.as_str(), events[0].task.as_deref()), (verb::STARTED, made.id.as_deref()));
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

    #[test]
    fn the_review_banner_says_only_what_the_task_has() {
        let title = "Product listings";
        assert_eq!(
            review_words(Some("Sam"), Some("All 12 listings are done.\nPrices kept.\n\nDetails below."), Some("Wrote 8"), title),
            "Sam: All 12 listings are done. Prices kept."
        );
        assert_eq!(review_words(Some("Sam"), None, Some("Wrote all 12 listings"), title), "Sam: Wrote all 12 listings");
        assert_eq!(review_words(Some("Sam"), Some("  "), Some("Stop"), title), "Sam sent this for your review.");
        assert_eq!(review_words(None, None, None, title), "This was sent for your review.");
        let files = [("a.md".to_string(), 30, 2), ("b.md".to_string(), 10, 0)];
        assert_eq!(files_line(&files), "2 files changed · +40 −2");
        assert_eq!(files_line(&files[..1]), "1 file changed · +30 −2");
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

        // In progress → In review (what `loomfox done` does), then Request changes → Send back.
        // The move must be a later second than the run's end.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        move_to(&project, &get(), TaskStatus::Review).unwrap();
        assert_eq!(page_shows(&root, &made.key), (TaskStatus::Review, TaskState::Review));
        assert_eq!(last_event(&company), (verb::REVIEW.to_string(), id.clone(), GOD.to_string()));
        // Its run is over, so Send back starts Wren again (a fake launcher here: no real agent).
        let mut launched = Vec::new();
        let back = send_back_and_wake(&project, &get(), "Use the brand font for the name.", false, &mut |relaunch| {
            launched.push(relaunch.clone());
            Ok(())
        })
        .unwrap();
        assert_eq!(back.status, TaskStatus::Doing);
        assert_eq!(launched.len(), 1, "Send back starts the bot once");
        assert_eq!((launched[0].task_key.as_str(), launched[0].fox.as_deref(), &launched[0].dir), (made.key.as_str(), Some("wren"), &back.dir));
        assert!(launched[0].dir.is_dir(), "in the task's worktree");
        assert!(launched[0].prompt.contains("was sent back from review") && launched[0].prompt.ends_with("Use the brand font for the name."));
        assert_eq!(get().status, TaskStatus::Doing, "sent back persists");
        assert_eq!(last_event(&company), (verb::STARTED.to_string(), id.clone(), GOD.to_string()));
        let chat = task::chat(&project, &get());
        assert_eq!((chat.last().unwrap().by.as_str(), chat.last().unwrap().text.as_str()), (GOD, "Use the brand font for the name."));
        // The run from before it was sent back no longer speaks: not "stopped without reporting".
        assert_eq!(page_shows(&root, &made.key), (TaskStatus::Doing, TaskState::NoSession));
        let stopped = || loomfox_core::activity::recent(&company, 100).iter().filter(|event| event.verb == verb::STOPPED).count();
        let before = stopped();
        page_shows(&root, &made.key);
        assert_eq!(stopped(), before, "no new stopped event is logged against a task that was sent back");
        assert_eq!(last_event(&company), (verb::STARTED.to_string(), id.clone(), GOD.to_string()));

        // Back to review, then Approve → Done.
        move_to(&project, &get(), TaskStatus::Review).unwrap();
        let done = approve(&project, &get()).unwrap();
        assert_eq!(done.status, TaskStatus::Done);
        assert_eq!(page_shows(&root, &made.key), (TaskStatus::Done, TaskState::Done));
        assert_eq!(last_event(&company), (verb::DONE.to_string(), id.clone(), GOD.to_string()));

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

    #[test]
    fn send_back_types_into_a_running_session_and_starts_the_bot_only_when_none_runs() {
        let (_dir, _root, _company, project, made) = flow_root();
        let made = move_to(&project, &made, TaskStatus::Review).unwrap();
        let mut launched: Vec<Relaunch> = Vec::new();
        // A running session: the note is typed in by the page, nothing is launched.
        let back = send_back_and_wake(&project, &made, "Tighter kerning.", true, &mut |relaunch| {
            launched.push(relaunch.clone());
            Ok(())
        })
        .unwrap();
        assert_eq!((back.status, launched.len()), (TaskStatus::Doing, 0));
        // An empty note: refused, nothing launched, still in progress.
        let again = move_to(&project, &back, TaskStatus::Review).unwrap();
        let refused = send_back_and_wake(&project, &again, "  ", false, &mut |relaunch| {
            launched.push(relaunch.clone());
            Ok(())
        });
        assert_eq!(refused.unwrap_err(), "Say what to change first.");
        assert_eq!((task::get(&project, &[], &made.key).unwrap().status, launched.len()), (TaskStatus::Review, 0));
        // A launch that fails says why; the note and the move stay.
        let failed = send_back_and_wake(&project, &again, "Bigger name.", false, &mut |_| Err("Over budget.".into()));
        assert_eq!(failed.unwrap_err(), "Over budget.");
        let now = task::get(&project, &[], &made.key).unwrap();
        assert_eq!(now.status, TaskStatus::Doing);
        assert_eq!(task::chat(&project, &now).last().map(|m| m.text.clone()).as_deref(), Some("Bigger name."));
        assert_eq!(
            send_back_prompt(&now, " Bigger name. "),
            format!("{} \"Lower-thirds\" was sent back from review. Make these changes, then report with `loomfox done` again:\n\nBigger name.", now.id.clone().unwrap())
        );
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
        assert_eq!((rae.fox.as_deref(), rae.name.as_str()), (Some("rae"), "rae"), "an unknown bot keeps its id as its name");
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

    /// The user's OPN-2 card read "46s · 415k tokens · $0.42": its run's usage line (copied from
    /// the real one) and its turn's end, even after the host went and it was resumed at its prompt.
    #[test]
    fn a_run_card_shows_its_real_time_tokens_and_cost() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let sessions = company.join("projects/forge/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(company.join("usage")).unwrap();
        let log = r#"{"ts":"2026-12-12T23:40:46Z","event":"start","session":"2026-12-12-234046-f7ae69","agent":"claude","fox":"nadia","project":"forge","task":"2"}
{"ts":"2026-12-12T23:40:46Z","event":"status","status":"working","detail":"UserPromptSubmit"}
{"ts":"2026-12-12T23:41:32Z","event":"status","status":"ready","detail":"Stop"}
{"ts":"2026-12-12T23:50:36Z","event":"status","status":"idle","detail":"SessionEnd"}
{"ts":"2026-12-12T23:50:37Z","event":"exit","code":null,"how":"host_lost"}
{"ts":"2026-12-12T23:50:38Z","event":"resumed","restored":true}
{"ts":"2026-12-12T23:50:38Z","event":"status","status":"idle","detail":"Recovered"}
{"ts":"2026-12-13T00:08:52Z","event":"exit","code":null,"how":"host_lost"}
"#;
        std::fs::write(sessions.join("2026-12-12-234046-f7ae69.jsonl"), log).unwrap();
        let usage = r#"{"fox":"nadia","session":"2026-12-12-234046-f7ae69","project":"forge","agent":"claude","model":"claude-opus-5-5","day":12,"input":14,"output":3687,"cache_write":34372,"cache_read":376445,"usd":0.4241}"#;
        std::fs::write(company.join("usage/2026-12.jsonl"), format!("{usage}\n")).unwrap();
        let runs = loomfox_core::usage::task_runs(company, "forge", "2");
        assert_eq!(runs.len(), 1);
        assert_eq!(run_meta("Nadia", &runs[0]), "Nadia · 46s · 415k tokens · $0.42");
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

    #[test]
    fn a_change_reads_as_lines_gone_and_come() {
        let lines = line_diff("# Plan\n- one\n- two", "# Plan\n- one\n- 2\n- three");
        assert_eq!(
            lines,
            vec![
                (' ', "# Plan".to_string()),
                (' ', "- one".to_string()),
                ('-', "- two".to_string()),
                ('+', "- 2".to_string()),
                ('+', "- three".to_string())
            ]
        );
        assert_eq!(line_diff("", "New."), vec![('+', "New.".to_string())]);
        assert_eq!(line_diff("Old", "Better"), vec![('-', "Old".to_string()), ('+', "Better".to_string())]);
    }

    /// After Send, the line under the composer tells the truth as it happens.
    #[test]
    fn the_sent_line_follows_the_woken_run_to_its_answer() {
        let at = 1_800_000_000;
        let sent = TaskSent { task: "2-x".into(), fox: "nadia".into(), at, reached: None, kind: None };
        assert_eq!(sent_line("Nadia", &sent, &[], &[], at), "Reaching Nadia…");
        let sent = TaskSent { reached: Some("Nadia was woken to read it".into()), ..sent };
        assert_eq!(sent_line("Nadia", &sent, &[], &[], at + 1), "Nadia was woken to read it");
        let session = loomfox_core::usage::Session {
            fox: Some("nadia".into()),
            started: at + 1,
            last: at + 3,
            turn_started: Some(at + 2),
            status: Some("working".into()),
            ..Default::default()
        };
        let runs = [Run { session, ..Default::default() }];
        assert_eq!(sent_line("Nadia", &sent, &[], &runs, at + 7), "Nadia · Working 5s");
        let answer = Message { ts: loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at + 9)), by: "nadia".into(), text: "Done.".into() };
        assert_eq!(sent_line("Nadia", &sent, &[answer], &runs, at + 10), "Nadia answered");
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
        let held = format!("Mira {}.", crate::host::summon::HELD);
        assert_eq!(task_reached_words("Mira", &Reached::Waits(held)), "Mira waits for you to allow its folder in Needs you");
        assert_eq!(task_reached_words("Mira", &Reached::Waits("Mira is paused.".into())), "Mira is paused");
        assert_eq!(task_reached_words("Mira", &Reached::Waits("the session host isn't running".into())), "Mira wasn't woken: the session host isn't running");
        // The task's only run handed it in: nothing of it works, so the line is the wake's.
        let at = 1_800_000_000;
        let done = loomfox_core::usage::Session { fox: Some("mira".into()), started: at - 600, last: at - 300, status: Some("ready".into()), ..Default::default() };
        let runs = [Run { session: done, ..Default::default() }];
        let sent = TaskSent { task: "4-rank".into(), fox: "mira".into(), at, reached: Some(task_reached_words("Mira", &Reached::Woken(15))), kind: Some(Reached::Woken(15)) };
        assert_eq!(sent_line("Mira", &sent, &[], &runs, at + 2), "Mira was woken to answer");
        // A working run card reads "Mira · Working 5s".
        let working = loomfox_core::usage::Session { fox: Some("mira".into()), started: at + 1, last: at + 4, turn_started: Some(at + 2), status: Some("working".into()), ..Default::default() };
        assert_eq!(working_line("Mira", &working, at + 7), "Mira · Working 5s");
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
        assert_eq!(sent_line("Mira", &sent(Some(Reached::AtTurnEnd)), &[], &busy, at + 3), "Mira gets it when this turn ends");
        // A prompt submitted after the send: received, then working with the steps.
        let got = run(session(at - 90, Some(at + 2), "ready"));
        assert_eq!(delivery(&sent(Some(Reached::AtTurnEnd)), &[], &got), Delivery::Received);
        let works = run(session(at - 90, Some(at + 2), "working"));
        assert_eq!(delivery(&sent(Some(Reached::Typed)), &[], &works), Delivery::Working { file: "/s/a.jsonl".into(), since: at + 2 });
        assert_eq!(sent_line("Mira", &sent(Some(Reached::Typed)), &[], &works, at + 7), "Mira · Working 5s");
        // A woken run counts once it started.
        assert_eq!(delivery(&sent(Some(Reached::Woken(3))), &[], &run(session(at + 1, None, "ready"))), Delivery::Received);
        assert_eq!(delivery(&sent(Some(Reached::Woken(3))), &[], &run(session(at - 300, None, "ready"))), Delivery::Sending);
        // Held: the reason, and the composer says the same one thing.
        let held = Reached::Waits(format!("Mira {}.", crate::host::summon::HELD));
        assert_eq!(delivery(&sent(Some(held.clone())), &[], &[]), Delivery::Held(format!("Mira {}.", crate::host::summon::HELD)));
        assert_eq!(sent_line("Mira", &sent(Some(held)), &[], &[], at + 1), "Mira waits for you to allow its folder in Needs you");
        // The answer replaces the row.
        let answer = Message { ts: loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at + 9)), by: "mira".into(), text: "Done.".into() };
        assert_eq!(delivery(&sent(Some(Reached::Typed)), &[answer], &works), Delivery::Answered);
        // Never both "reads it when this turn ends" and "was woken": one line, whatever the kind.
        for kind in [Reached::Typed, Reached::AtTurnEnd, Reached::Woken(3)] {
            let line = sent_line("Mira", &sent(Some(kind)), &[], &[], at + 1);
            assert!(!line.contains(" · "), "{line}");
        }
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
