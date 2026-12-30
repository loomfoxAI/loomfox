//! A bot's page: its header (portrait, status, role, manager, agent, Message and Assign task)
//! over eight tabs: Profile (its soul.md, instructions, identity, agent, what it may do, and
//! Pause or remove), Skills & memories, Connectors, Tasks, Runs, Costs, Budget and Browser.
//! Every setting is on one of them, and edits wait in a draft for the Save bar under the page
//! ([`super::bot_edit`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, Div, Entity, Focusable, FontWeight, Hsla, SharedString, Window, div, prelude::*, px};
use loomfox_core::activity::{self, verb};
use loomfox_core::Level;
use loomfox_core::task::TaskStatus;
use loomfox_core::task_state::TaskState;
use loomfox_core::usage::{self, FoxCosts, OnLimit};
use loomfox_core::worker::{self, ASK_BEFORE, Connector};
use loomfox_core::workflow::Workflow;
use loomfox_core::workflow_run;

use crate::data::{CompanyView, FoxView, RunView, TaskRow, WorktreeRow};
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::foxes::{LinkLook, fox_badge};
use crate::shell::organisms::worker_settings::pill_chip;
use crate::shell::pages::onboarding::{chalk_button, probed};
use crate::shell::templates::companies::{
    Page, WorkerState, dollars, error_line, manager_name, mark_label, month_name, page_scroll, quiet,
    run_need_actions, worker_state,
};
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_DOWN, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::popover::Side;
use crate::ui::progress::Progress;
use crate::ui::switch::Switch;
use crate::ui::tabs::{Tabs, TabsVariant};

/// The bot page's tabs, in order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum BotTab {
    #[default]
    Profile,
    Memory,
    Connectors,
    Tasks,
    Runs,
    Costs,
    Budget,
    Browser,
}

impl BotTab {
    pub(in crate::shell) const ALL: [Self; 8] =
        [Self::Profile, Self::Memory, Self::Connectors, Self::Tasks, Self::Runs, Self::Costs, Self::Budget, Self::Browser];

    /// The tabs Code mode's full profile sheet shows: tasks and their runs live in Companies.
    pub(in crate::shell) const IN_SHEET: [Self; 6] = [Self::Profile, Self::Memory, Self::Connectors, Self::Costs, Self::Budget, Self::Browser];

    /// Its English name: `LOOMFOX_SCREENSHOT_PAGE=worker:<id>:<tab>` takes its first word.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn name(self) -> &'static str {
        match self {
            Self::Profile => "Profile",
            Self::Memory => "Skills & memories",
            Self::Connectors => "Connectors",
            Self::Tasks => "Tasks",
            Self::Runs => "Runs",
            Self::Costs => "Costs",
            Self::Budget => "Budget",
            Self::Browser => "Browser",
        }
    }

    /// Its name on the page, in the app's language.
    pub(in crate::shell) fn label(self) -> String {
        let key = match self {
            Self::Profile => "bot.tab_profile",
            Self::Memory => "bot.tab_memory",
            Self::Connectors => "bot.tab_connectors",
            Self::Tasks => "bot.tab_tasks",
            Self::Runs => "bot.tab_runs",
            Self::Costs => "bot.tab_costs",
            Self::Budget => "bot.tab_budget",
            Self::Browser => "bot.tab_browser",
        };
        t!(key).into_owned()
    }
}

/// Which of the bot's tasks the Tasks tab lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum TaskFilter {
    Open,
    Done,
    #[default]
    All,
}

/// The bot page's state: its draft, and what it read from disk. Its text fields are the
/// shared editors in `Shell::ws`.
#[derive(Default)]
pub(in crate::shell) struct BotPage {
    /// The bot the draft was filled for, and its company.
    pub fox: String,
    pub company: PathBuf,
    /// Its settings as saved, and as the tabs changed them.
    pub draft: crate::shell::pages::bot_draft::BotDraft,
    /// Whether it had unsaved changes when last asked, kept while a field is composing.
    pub was_dirty: Cell<bool>,
    /// Leaving it with unsaved changes: where to, while Save / Discard / Cancel asks.
    pub leave: Option<crate::shell::pages::bot_edit::Leave>,
    /// The tab last drawn, to stay on while leaving asks.
    pub tab: Cell<BotTab>,
    /// Profile's portrait picker is open.
    pub portrait_open: bool,
    /// Portrait files being written, off the UI thread.
    pub portrait_writes: crate::shell::pages::bot_edit::PortraitWrites,
    pub tasks: TaskFilter,
    /// The connector whose access menu is open.
    pub access_open: Option<String>,
    pub notice: Option<String>,
    /// The run whose card Runs shows, by session file; None shows the newest.
    pub run: Option<PathBuf>,
    /// The month Costs shows (`2026-11`); None is this month.
    pub cost_month: Option<String>,
    pub cost_month_open: bool,
    /// The memory note open for editing on Skills & memories.
    pub note: Option<NoteEdit>,
    pub(in crate::shell) data: RefCell<Option<Rc<BotData>>>,
}

/// A memory note being edited: its level, file, place there and text as read, and the editor.
pub(in crate::shell) struct NoteEdit {
    level: Level,
    file: PathBuf,
    ix: usize,
    was: String,
    input: Entity<TextInput>,
}

/// What the tabs read from the bot's folder, the company's usage and its activity log. Read
/// again after a few seconds, or after a change.
pub(in crate::shell) struct BotData {
    fox: String,
    company: PathBuf,
    read: Instant,
    /// When SOUL.md last changed.
    soul_edited: Option<u64>,
    /// When it was hired (its `hired` event).
    joined: Option<u64>,
    done_this_month: usize,
    /// Of those, the ones that went to review once and were done: approved first time.
    first_time_this_month: usize,
    /// Each of its done tasks (by short id): when it was done, and whether first time.
    done: HashMap<String, (u64, bool)>,
    runs: Vec<usage::Run>,
    /// Run numbers, by session file.
    run_numbers: HashMap<PathBuf, u32>,
    month: String,
    costs: FoxCosts,
    /// The month Costs was asked to show instead of this one, and its costs.
    picked: Option<(String, FoxCosts)>,
    past: Vec<(String, f64)>,
    /// The connectors its bots can be given: the company's own and its globe's switched on here.
    connectors: Vec<Connector>,
    /// This month's budget alert, if one was written.
    alert: Option<u64>,
    /// MEMORY.md of the bot, the company and the globe: (level, file, its notes).
    memories: Vec<(Level, PathBuf, Vec<String>)>,
    /// The skills it sees: (name, level, where it came from, how it has it: Linked or Own copy).
    skills: Vec<(String, Level, String, String)>,
    /// Its connectors' use, read from its runs' transcripts the first time Connectors asks.
    connector_use: RefCell<Option<Rc<ConnectorUse>>>,
}

/// What a bot did through its connectors, from the tool calls in its runs' transcripts: an MCP
/// tool is called `mcp__{connector id}__{tool}`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct ConnectorUse {
    /// Per connector id: its calls this month, and when it was last called.
    pub by_connector: HashMap<String, (usize, u64)>,
    /// The latest calls, newest first: (when, connector id, tool, what it was about, task key).
    pub recent: Vec<ConnectorCall>,
}

/// One call through a connector: (when, connector id, tool, what it was about, task key).
pub(in crate::shell) type ConnectorCall = (u64, String, String, Option<String>, Option<String>);

impl ConnectorUse {
    /// Reads the calls of `runs` (newest first), counting this month's (`month_start` in seconds).
    pub(in crate::shell) fn from_calls<'a>(
        calls: impl IntoIterator<Item = (&'a usage::Step, Option<&'a str>)>,
        month_start: u64,
        keep: usize,
    ) -> Self {
        let mut out = ConnectorUse::default();
        let mut all = Vec::new();
        for (call, task) in calls {
            let Some((connector, tool)) = call.tool.strip_prefix("mcp__").and_then(|rest| rest.split_once("__")) else { continue };
            let entry = out.by_connector.entry(connector.to_string()).or_insert((0, 0));
            if call.at >= month_start {
                entry.0 += 1;
            }
            entry.1 = entry.1.max(call.at);
            all.push((call.at, connector.to_string(), tool.to_string(), call.target.clone(), task.map(str::to_string)));
        }
        all.sort_by_key(|call| std::cmp::Reverse(call.0));
        all.truncate(keep);
        out.recent = all;
        out
    }
}

/// From the activity log: worker `fox`'s tasks done this month, how many of those went to review
/// only once (approved first time), and every done task's (when, first time) by short id.
pub(in crate::shell) fn done_tasks(events: &[activity::Event], fox: &str, month_start: &str) -> (usize, usize, HashMap<String, (u64, bool)>) {
    let mut reviews: HashMap<&str, usize> = HashMap::new();
    for event in events.iter().filter(|event| event.verb == verb::REVIEW) {
        if let Some(task) = event.task.as_deref() {
            *reviews.entry(task).or_default() += 1;
        }
    }
    let mut done: HashMap<String, (u64, bool)> = HashMap::new();
    let (mut month, mut first) = (0, 0);
    for event in events.iter().filter(|event| event.verb == verb::DONE && event.fox.as_deref() == Some(fox)) {
        let Some(task) = event.task.as_deref() else { continue };
        let once = reviews.get(task).copied().unwrap_or(0) <= 1;
        if event.ts.as_str() >= month_start {
            month += 1;
            first += usize::from(once);
        }
        done.insert(task.to_string(), (loomfox_core::time::parse_rfc3339(&event.ts).unwrap_or(0), once));
    }
    (month, first, done)
}

impl BotData {
    fn load(company: &CompanyView, fox: &FoxView, picked: Option<&str>) -> Self {
        let path = &company.path;
        let month = usage::this_month();
        let picked = picked.filter(|picked| *picked != month).map(|picked| (picked.to_string(), usage::fox_costs(path, &fox.id, picked)));
        let soul_edited = std::fs::metadata(fox.path.join("SOUL.md"))
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|age| age.as_secs());
        let at = |event: Option<activity::Event>| event.and_then(|event| loomfox_core::time::parse_rfc3339(&event.ts));
        let month_start = format!("{month}-01T00:00:00Z");
        let alert = at(activity::latest(path, verb::BUDGET_ALERT, &fox.id)).filter(|_| {
            activity::count_since(path, verb::BUDGET_ALERT, &fox.id, &month_start) > 0
        });
        let run_numbers = loomfox_core::Company::open(path)
            .map(|view| loomfox_core::dispatch::list(&view))
            .unwrap_or_default()
            .into_iter()
            .map(|run| (run.session_file, run.n))
            .collect();
        let memory = |level: Level, dir: &Path| {
            let file = dir.join("memories").join("MEMORY.md");
            let notes = loomfox_core::skills::memory_notes(&loomfox_core::read_regular(&file).unwrap_or_default());
            (level, file, notes)
        };
        let events: Vec<activity::Event> = loomfox_core::read_regular(&activity::file(path))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        let (done_this_month, first_time_this_month, done) = done_tasks(&events, &fox.id, &month_start);
        // Hired before the log kept hires: the day its folder was made.
        let made = std::fs::metadata(&fox.path)
            .and_then(|meta| meta.created())
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|age| age.as_secs());
        let lock = loomfox_core::skills::home().map(|home| loomfox_core::skills::read_lock(&home)).unwrap_or_default();
        let skills = fox
            .skills
            .iter()
            .map(|(name, level)| {
                // The company's and the globe's reach it through links; its own is a link into
                // the library or a folder of its own.
                let (source, how) = match level {
                    Level::Fox => {
                        let own = fox.path.join("skills").join(name);
                        let linked = std::fs::symlink_metadata(&own).is_ok_and(|meta| meta.file_type().is_symlink());
                        match lock.skills.get(name) {
                            Some(_) if linked => ("skills.sh".into(), t!("bot.how_linked").into_owned()),
                            _ if linked => (t!("bot.src_local").into_owned(), t!("bot.how_linked").into_owned()),
                            _ => (t!("bot.src_local").into_owned(), t!("bot.how_own_copy").into_owned()),
                        }
                    },
                    Level::Company => (t!("bot.src_company").into_owned(), t!("bot.how_linked").into_owned()),
                    Level::Globe => (t!("bot.src_globe").into_owned(), t!("bot.how_linked").into_owned()),
                };
                (name.clone(), *level, source, how)
            })
            .collect::<Vec<_>>();
        // Its own first, then the company's, then the globe's.
        let mut skills = skills;
        skills.sort_by_key(|(name, level, _, _)| (matches!(level, Level::Company) as u8 + 2 * matches!(level, Level::Globe) as u8, name.clone()));
        BotData {
            fox: fox.id.clone(),
            company: path.clone(),
            read: Instant::now(),
            soul_edited,
            joined: at(activity::latest(path, verb::HIRED, &fox.id)).or(made),
            done_this_month,
            first_time_this_month,
            done,
            runs: usage::fox_runs(path, &fox.id),
            run_numbers,
            costs: usage::fox_costs(path, &fox.id, &month),
            picked,
            past: usage::fox_past_months(path, &fox.id, &month),
            month,
            connectors: worker::usable_connectors(path),
            alert,
            memories: vec![
                memory(Level::Fox, &fox.path),
                memory(Level::Company, path),
                memory(Level::Globe, &company.globe),
            ],
            skills,
            connector_use: RefCell::new(None),
        }
    }

    /// Its connectors' use over its runs of the last two months.
    fn connector_use(&self, now: u64) -> Rc<ConnectorUse> {
        if let Some(found) = self.connector_use.borrow().as_ref() {
            return found.clone();
        }
        let month_start = loomfox_core::time::parse_rfc3339(&format!("{}-01T00:00:00Z", self.month)).unwrap_or(0);
        let since = now.saturating_sub(62 * 86_400);
        let steps: Vec<(usage::Steps, Option<String>)> = self
            .runs
            .iter()
            .filter(|run| run.session.last >= since)
            .map(|run| (usage::session_steps(&run.session), run.session.task.clone()))
            .collect();
        let calls = steps.iter().flat_map(|(steps, task)| steps.calls.iter().map(move |call| (call, task.as_deref())));
        let found = Rc::new(ConnectorUse::from_calls(calls, month_start, 3));
        *self.connector_use.borrow_mut() = Some(found.clone());
        found
    }
}

/// A connector's access levels on the Connectors tab: Ask first tells the bot to ask you in
/// Needs you before it changes anything through it.
pub(in crate::shell) const ACCESS_LEVELS: [&str; 3] = ["write", "ask", "read"];

/// An access level's words: "Read and write", "Ask first", "Read only".
pub(in crate::shell) fn access_label(level: &str) -> String {
    let key = format!("bot.access_{level}");
    t!(&key).into_owned()
}

/// One of the bot's rules on Profile's "What {name} may do": its words, whether it holds, and
/// the `[permissions]` switch it is.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct MayDo {
    pub label: String,
    pub note: Option<String>,
    pub on: bool,
    pub key: &'static str,
}

/// The bot's `[permissions]`. What it asks before is on Budget, and the connectors it may use
/// on Connectors: each setting is on one tab.
pub(in crate::shell) fn may_do(may_propose_foxes: bool, may_publish_without_asking: bool) -> Vec<MayDo> {
    vec![
        MayDo { label: t!("bot.may_propose").into_owned(), note: Some(t!("bot.may_propose_note").into_owned()), on: may_propose_foxes, key: "may_propose_foxes" },
        MayDo { label: t!("bot.may_publish").into_owned(), note: None, on: may_publish_without_asking, key: "may_publish_without_asking" },
    ]
}

/// The day of the month (1-based) a bot spending at its pace so far reaches `limit`: None when
/// nothing is spent yet or it stays under the limit this month; `today` when it is already there.
pub(in crate::shell) fn pace_day(spent: f64, limit: f64, today: u32, days: u32) -> Option<u32> {
    if limit <= 0.0 || spent <= 0.0 || today == 0 {
        return None;
    }
    if spent >= limit {
        return Some(today);
    }
    let per_day = spent / today as f64;
    let day = (limit / per_day).ceil() as u32;
    (day <= days).then_some(day.max(today))
}

/// The Tasks tab's State column: wide enough for the longest badge, "Stopped without reporting".
const STATE_W: f32 = 200.0;

/// soul.md's lines: the text field's line height, and the line numbers' column.
const SOUL_LINE: f32 = 20.0;
const SOUL_GUTTER: f32 = 36.0;

/// How soul.md draws a line while it is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SoulLine {
    Heading,
    Comment,
    Text,
}

fn soul_line_kind(line: &str) -> SoulLine {
    let line = line.trim_start();
    if line.starts_with('#') {
        SoulLine::Heading
    } else if line.starts_with("<!--") {
        SoulLine::Comment
    } else {
        SoulLine::Text
    }
}

/// A month's short name: "Dec" for 12 (1 to 12; anything else is clamped).
fn month_word(month: usize) -> String {
    let key = format!("time.month_{}", month.clamp(1, 12));
    t!(&key).into_owned()
}

/// The month after `month` ("2026-12" → "Jan").
fn next_month_word(month: &str) -> String {
    month_word(month.get(5..7).and_then(|m| m.parse::<usize>().ok()).unwrap_or(1) % 12 + 1)
}

/// "Dec 9" for a `2026-12-09` date.
fn short_date(date: &str) -> String {
    let month = date.get(5..7).and_then(|m| m.parse::<usize>().ok()).unwrap_or(1);
    let day = date.get(8..10).and_then(|d| d.parse::<u32>().ok()).unwrap_or(1);
    t!("time.month_day", month = month_word(month), day = day).into_owned()
}

/// "Today 10:01", "Yesterday", else "Dec 8", on the local clock.
fn when(secs: u64, now: u64) -> String {
    let local = loomfox_core::time::local(secs);
    if local.date == loomfox_core::time::local(now).date {
        t!("bot.today_at", hm = local.hm).into_owned()
    } else if local.date == loomfox_core::time::local(now.saturating_sub(86_400)).date {
        t!("time.yesterday").into_owned()
    } else {
        short_date(&local.date)
    }
}

/// "12m 04s", "1h 06m", "40s".
fn took(secs: u64) -> String {
    match secs {
        0..60 => t!("bot.took_s", s = secs).into_owned(),
        60..3600 => t!("bot.took_ms", m = secs / 60, s = format!("{:02}", secs % 60)).into_owned(),
        _ => t!("bot.took_hm", h = secs / 3600, m = format!("{:02}", (secs % 3600) / 60)).into_owned(),
    }
}

/// "2.1M", "412K", "980".
fn tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{}K", n / 1_000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// "$51.40": cents always, for the Costs and Budget tabs' totals.
fn cents(usd: f64) -> String {
    format!("${:.2}", usd + 0.0)
}

fn level_color(level: Level, theme: &Theme) -> Hsla {
    match level {
        Level::Fox => brand::fox_orange(),
        Level::Company => brand::working(),
        Level::Globe => theme.foreground,
    }
}

fn dot(color: Hsla) -> Div {
    div().flex_none().size(px(6.0)).rounded_full().bg(color)
}

/// A bordered card with a header line (`title` and what goes at its right) over `body`.
fn boxed(title: impl IntoElement, right: Option<AnyElement>, body: impl IntoElement, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(brand::panel_raised())
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_h(px(48.0))
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w_0().flex().items_center().gap_2().child(title))
                .children(right),
        )
        .child(body)
}

/// A bordered table with no title bar: the Tasks and Runs tabs' lists.
fn table_card(body: impl IntoElement, theme: &Theme) -> Div {
    div().flex().flex_col().rounded_lg().border_1().border_color(theme.border).bg(brand::panel_raised()).overflow_hidden().child(body)
}

/// Where a state sorts on the Tasks tab: live work first, done last.
fn state_rank(state: &TaskState) -> u8 {
    match state {
        TaskState::Working { .. } | TaskState::Monitoring { .. } => 0,
        TaskState::NeedsYou { .. } | TaskState::WaitingOnYou { .. } | TaskState::StoppedNoReport { .. } => 1,
        TaskState::Interrupted { .. } | TaskState::Failed { .. } | TaskState::Unverified { .. } => 2,
        TaskState::NoSession
        | TaskState::Queued
        | TaskState::WaitingOn { .. }
        | TaskState::Paused { .. }
        | TaskState::Idle
        | TaskState::Unheard { .. } => 3,
        TaskState::Review => 4,
        TaskState::Done => 5,
    }
}

/// The line under a task on the Tasks tab, where it says more than the state's own words:
/// "Working · 12m", "Interrupted 2h ago", "Waiting for Piper’s review", "Done Dec 5 · approved
/// first time". `done` is when it was done and whether it went to review once; `updated` the
/// task's last change, for a done task the log missed.
fn task_line(state: &TaskState, started: Option<u64>, done: Option<(u64, bool)>, updated: &str, reviewer: &str, now: u64) -> Option<String> {
    match state {
        TaskState::Working { .. } => started.map(|at| t!("bot.line_working", age = crate::i18n::age(now.saturating_sub(at))).into_owned()),
        TaskState::Interrupted { since } => Some(t!("bot.line_interrupted", ago = crate::i18n::ago(*since, now)).into_owned()),
        TaskState::Review => Some(t!("bot.line_review", reviewer = reviewer).into_owned()),
        TaskState::Done => {
            let date = match done {
                Some((at, _)) if at > 0 => Some(short_date(&loomfox_core::time::local(at).date)),
                _ => loomfox_core::time::parse_rfc3339(updated).map(|at| short_date(&loomfox_core::time::local(at).date)),
            };
            let first = if done.is_some_and(|(_, once)| once) { t!("bot.approved_first").into_owned() } else { String::new() };
            Some(match date {
                Some(date) => t!("bot.done_on", date = date, first = first).into_owned(),
                None => t!("bot.done_plain", first = first).into_owned(),
            })
        },
        _ => None,
    }
}

/// A card title with a muted note after it ("Skills  6 in use").
fn titled(title: impl Into<SharedString>, note: Option<String>, theme: &Theme) -> Div {
    div()
        .flex()
        .items_baseline()
        .gap_2()
        .min_w_0()
        .child(div().flex_none().text_sm().font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .children(note.map(|note| div().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(note)))
}

/// Rows under a card's header, a line between each.
fn rows(items: Vec<AnyElement>, theme: &Theme) -> Div {
    let last = items.len().saturating_sub(1);
    div().flex().flex_col().children(
        items.into_iter().enumerate().map(|(ix, row)| div().w_full().min_w_0().when(ix < last, |this| this.border_b_1().border_color(theme.border)).child(row)),
    )
}

/// A table's header row: its column names over their widths (None: the column that grows).
/// A table's column names. A column with no width takes what is left, at least [`MIN_TITLE`]
/// (shared evenly, from nothing, when it is named in `shrink`); the fixed ones named in `shrink`
/// give up width first when the window is narrow.
fn header_row(columns: &[(&str, Option<f32>)], shrink: &[&str], theme: &Theme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_4()
        .h(px(36.0))
        .border_b_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .children(columns.iter().map(|(name, width)| match width {
            Some(width) if shrink.contains(name) => cell(*width).flex_shrink(1.0).truncate().child(name.to_string()),
            Some(width) => cell(*width).child(name.to_string()),
            None if shrink.contains(name) => div().flex_1().min_w_0().truncate().child(name.to_string()),
            None => div().flex_1().min_w(px(MIN_TITLE)).child(name.to_string()),
        }))
        .into_any_element()
}

const MIN_TITLE: f32 = 160.0;

fn cell(width: f32) -> Div {
    div().w(px(width)).flex_none().min_w_0()
}

/// Code-like text (a folder, a task id, a branch) in the app's code font.
fn muted_text(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div().text_xs().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).truncate().child(text.into())
}

/// A segmented choice on the bot page (the Tasks filter, the budget's alert and what happens when
/// it runs out): the picked one filled grey, as on the boards, the others outlined.
fn choice(id: impl Into<gpui::ElementId>, text: impl Into<SharedString>, on: bool, theme: &Theme) -> gpui::Stateful<Div> {
    pill_chip(id, text, false, theme)
        .when(on, |this| this.bg(gpui::rgb(0x232326)).border_color(gpui::rgb(0x4a4a4e)).text_color(theme.foreground))
        .when(!on, |this| this.text_color(theme.muted_foreground))
}

fn link(id: &'static str, label: impl Into<SharedString>) -> Button {
    link_at(id, label)
}

fn link_at(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id, label).variant(ButtonVariant::Link).size(ButtonSize::Xs)
}

fn outline(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id, label).variant(ButtonVariant::Outline).size(ButtonSize::Xs)
}

impl Shell {
    /// Fills the bot page's draft and fields for bot `id`, and reads its data again. The bot
    /// shown keeps its draft (opened again on another tab, or with changes not saved yet).
    pub(in crate::shell) fn open_bot_page(&mut self, id: &str, cx: &mut Context<Self>) {
        self.co.bot.data.replace(None);
        let Some(company) = self.current_company() else { return };
        let same = self.co.bot.fox == id && self.co.bot.company == company.path;
        let shown = matches!(&self.co.page, Page::Worker(open) if open == id);
        if same && (shown || self.bot_dirty(cx)) {
            return;
        }
        let path = company.path.clone();
        self.co.bot.company = path.clone();
        self.co.bot.fox = id.to_string();
        self.load_bot_draft(&path, id, cx);
        self.co.bot.tasks = TaskFilter::All;
        self.co.bot.access_open = None;
        self.co.bot.notice = None;
        self.co.bot.run = None;
        self.co.bot.cost_month = None;
        self.co.bot.cost_month_open = false;
        self.co.bot.note = None;
    }

    /// Saves the open note: edited where it is, or moved to the bot's memory (`to` Fox) or its
    /// company's (`to` Company).
    fn save_note(&mut self, to: Level, cx: &mut Context<Self>) {
        let Some(note) = self.co.bot.note.take() else { return };
        let new = note.input.read(cx).text().to_string();
        let (file, ix, was) = (note.file.clone(), note.ix, note.was.clone());
        let what = if to == note.level { t!("bot.what_memory") } else { t!("bot.what_memory_place") };
        let saved = self.bot_save(&what, cx, move |co, id| {
            let level = match to {
                Level::Company => co.to_path_buf(),
                _ => loomfox_core::fox::fox_dir(co, id)?,
            };
            if to == note.level || new.trim().is_empty() {
                loomfox_core::skills::edit_note(&file, ix, &was, &new)
            } else {
                loomfox_core::skills::move_note(&file, ix, &was, &new, &level)
            }
        });
        if !saved {
            self.co.bot.note = Some(note);
        }
    }

    fn bot_data(&self, company: &CompanyView, fox: &FoxView) -> Rc<BotData> {
        let mut cached = self.co.bot.data.borrow_mut();
        let picked = self.co.bot.cost_month.as_deref();
        if let Some(data) = cached.as_ref().filter(|data| {
            data.fox == fox.id
                && data.company == company.path
                && data.read.elapsed() < Duration::from_secs(5)
                && data.picked.as_ref().map(|(month, _)| month.as_str()) == picked.filter(|picked| *picked != data.month)
        }) {
            return data.clone();
        }
        let data = Rc::new(BotData::load(company, fox, picked));
        *cached = Some(data.clone());
        data
    }

    /// A one-shot change to the open bot's files (a portrait, a memory, a site added): made at
    /// once, then the draft follows it and everything is read again. True when it was saved.
    pub(in crate::shell) fn bot_save(&mut self, what: &str, cx: &mut Context<Self>, change: impl FnOnce(&Path, &str) -> Result<(), String>) -> bool {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return false };
        let id = self.co.bot.fox.clone();
        let saved = match change(&company, &id) {
            Ok(()) => {
                self.co.error = None;
                self.co.bot.notice = Some(t!("bot.saved", what = what).into_owned());
                true
            },
            Err(error) => {
                self.co.bot.notice = None;
                self.co.error = Some(error);
                false
            },
        };
        self.rebase_bot_draft(cx);
        self.co.bot.data.replace(None);
        self.reload(cx);
        cx.notify();
        saved
    }

    /// Past its hard stop, or still paused by one (from last month, say).
    pub(in crate::shell) fn bot_over_budget(&self) -> bool {
        let id = &self.co.bot.fox;
        self.current_company().is_some_and(|company| {
            usage::over_budget(&company.path, id) || company.profile(id).and_then(|fox| fox.paused_reason.as_deref()) == Some("budget")
        })
    }

    pub(in crate::shell) fn worker_page(
        &self,
        company: &CompanyView,
        id: &str,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(fox) = company.profile(id) else {
            return page_scroll("worker-scroll", div().child(quiet(&t!("bot.gone"), theme)));
        };
        let data = self.bot_data(company, fox);
        let now = loomfox_core::time::now_secs();
        let tasks: Vec<(&WorktreeRow, &TaskRow)> = company
            .task_rows()
            .filter(|row| row.fox.as_deref() == Some(&fox.id))
            .filter_map(|row| row.task.as_ref().map(|task| (row, task)))
            .filter(|(_, task)| !task.archived)
            .collect();
        let connectors: Vec<&Connector> = data.connectors.iter().filter(|c| fox.connectors.contains(&c.id)).collect();
        let sheet = self.in_bot_sheet();
        let shown: &'static [BotTab] = if sheet { &BotTab::IN_SHEET } else { &BotTab::ALL };
        let tab = Some(self.co.worker_tab).filter(|tab| shown.contains(tab)).unwrap_or_default();
        self.co.bot.tab.set(tab);
        let selected = shown.iter().position(|t| *t == tab).unwrap_or(0);
        let mut tabs = Tabs::new("worker-tabs", selected).variant(TabsVariant::Line);
        for each in shown.iter().copied() {
            let count = match each {
                BotTab::Connectors => Some(self.co.bot.draft.edit.connectors.len()),
                BotTab::Tasks => Some(tasks.len()),
                BotTab::Runs => Some(data.runs.len()),
                _ => None,
            };
            tabs = tabs.tab(match count.filter(|n| *n > 0) {
                Some(n) => format!("{}  {n}", each.label()),
                None => each.label().to_string(),
            });
        }
        let tabs = tabs.on_select(cx.listener(move |this, ix: &usize, _, cx| {
            this.co.worker_tab = shown.get(*ix).copied().unwrap_or_default();
            this.co.bot.access_open = None;
            cx.notify();
        }));
        let body = match tab {
            BotTab::Profile => self.bot_profile(company, fox, &data, theme, window, cx),
            BotTab::Memory => self.bot_memory(company, fox, &data, theme, cx),
            BotTab::Connectors => self.bot_connectors(fox, &data, now, theme, cx),
            BotTab::Tasks => self.bot_tasks(company, fox, &data, &tasks, now, theme, cx),
            BotTab::Runs => self.bot_runs(company, &data, now, theme, cx),
            BotTab::Costs => self.bot_costs(company, fox, &data, now, theme, cx),
            BotTab::Budget => self.bot_budget(company, fox, &data, now, theme, cx),
            BotTab::Browser => self.bot_browser_tab(fox, theme, cx),
        };
        let page = page_scroll(
            "worker-scroll",
            div()
                .flex()
                .flex_col()
                .gap_5()
                // In Code's sheet it takes the sheet's width; × sits over its top right.
                .when(!sheet, |this| this.max_w(px(1240.0)))
                .when(sheet, |this| this.pr(px(40.0)))
                .child(self.bot_header(company, fox, &connectors, now, theme, cx))
                // Pulled left by the tab strip's inset (3) and a tab's padding (6), so the first
                // tab's word starts at the page's edge, under the name and the cards.
                .child(div().ml(px(-9.0)).child(probed("worker-tabs", tabs)))
                .when_some(self.co.error.clone(), |this, error| this.child(error_line(error, theme)))
                .when_some(self.co.bot.notice.clone(), |this, notice| {
                    this.child(div().text_xs().text_color(theme.muted_foreground).child(notice))
                })
                .child(body),
        );
        // The Save bar stays under the page, whatever is scrolled.
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(page)
            .children(self.bot_save_bar(theme, cx))
            .into_any_element()
    }

    /// The header's portrait: a click opens Profile's Identity picker (samples, tints, Upload…,
    /// Generate); on hover a veil says Change.
    fn header_portrait(&self, fox: &FoxView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let group = SharedString::from("worker-portrait-face");
        div()
            .id("worker-portrait-face")
            .group(group.clone())
            .relative()
            .flex_none()
            .size(px(56.0))
            .rounded_full()
            .cursor_pointer()
            .child(fox_badge(&fox.name, fox.portrait.as_ref(), 56.0))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .border_2()
                    .border_color(brand::fox_orange())
                    .bg(gpui::black().opacity(0.55))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .invisible()
                    .group_hover(group, |this| this.visible())
                    .child(t!("bot.change").to_string()),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.co.worker_tab = BotTab::Profile;
                this.co.bot.portrait_open = true;
                cx.notify();
            }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn bot_header(
        &self,
        company: &CompanyView,
        fox: &FoxView,
        connectors: &[&Connector],
        now: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = worker_state(fox, &company.home);
        // The task it works on, by its short id, when one of its runs is live.
        let on = company
            .home
            .runs
            .iter()
            .filter(|run| run.fox.as_deref() == Some(&fox.id) && run.running(now))
            .find_map(|run| {
                let key = run.task_key.as_deref()?;
                let id = company.task_rows().filter_map(|row| row.task.as_ref()).find(|task| task.key == key).and_then(|task| task.id.clone())?;
                Some((id, run.project.clone(), key.to_string()))
            });
        let word = match &on {
            Some((task, _, _)) if state == WorkerState::Working => t!("bot.state_on", state = state.label(), task = task).into_owned(),
            _ => state.label().to_string(),
        };
        // "Working on OPN-1" opens that task.
        // In Code's sheet the task stays words: tasks open in Companies.
        let sheet = self.in_bot_sheet();
        let on = on.filter(|_| state == WorkerState::Working && !sheet).map(|(_, project, key)| (project, key));
        let glyph = state.glyph();
        let agent = if fox.agent.is_empty() { t!("bots.default_agent").into_owned() } else { self.agent_label(&fox.agent) };
        let tools = std::iter::once(agent).chain(connectors.iter().map(|c| c.name.clone())).collect::<Vec<_>>().join(" + ");
        let role = fox.role.as_deref().map(crate::shell::organisms::workflow_chat::role_label).unwrap_or_else(|| t!("bot.no_role").into_owned());
        let sep = || div().text_color(theme.muted_foreground).child("·");
        let message_id = fox.id.clone();
        let assign_id = fox.id.clone();
        let lead_id = fox.id.clone();
        let fire_id = fox.id.clone();
        let pending = fox.pending;
        let leads = company.lead(None).is_some_and(|lead| lead.id == fox.id);
        let status = mark_label(glyph, state.text_color(theme), &word, format!("profile-{}", fox.id), theme, cx);
        let status = match on {
            Some((project, key)) => div()
                .id("worker-status-task")
                .cursor_pointer()
                .hover(|this| this.underline())
                .child(status)
                .on_click(cx.listener(move |this, _, window, cx| this.open_task_page(&project, &key, window, cx)))
                .into_any_element(),
            None => status,
        };
        let manager = div().flex().gap_1().child(t!("bot.reports_to").to_string()).child(self.bot_link(
            "worker-reports-to",
            &fox.reports_to,
            LinkLook::Name,
            match manager_name(company, fox).as_str() {
                "You" => t!("common.you").into_owned(),
                name => name.to_string(),
            },
            cx,
        ));
        div()
            .flex()
            .items_center()
            .gap_4()
            .child(probed("worker-portrait-face", self.header_portrait(fox, theme, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(fox.name.clone()))
                            .child(probed("worker-status", status))
                            .when(leads, |this| {
                                this.child(probed(
                                    "worker-lead",
                                    div()
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(t!("lead.leads_company").to_string()),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(role)
                            .child(sep())
                            .child(manager)
                            .child(sep())
                            .child(tools),
                    ),
            )
            .when(!leads && !pending && !sheet, |this| {
                this.child(probed(
                    "worker-make-lead",
                    Button::new("worker-make-lead", t!("lead.make").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(
                        cx.listener(move |this, _, _, cx| this.open_make_lead(Some(lead_id.clone()), cx)),
                    ),
                ))
            })
            .when(!pending && !sheet, |this| this.child(probed(
                "worker-fire",
                Button::new("worker-fire", t!("fire.fire").to_string())
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(move |this, _, _, cx| this.open_fire(&fire_id, None, cx))),
            )))
            .when(!sheet, |this| this.child(probed(
                "worker-message",
                Button::new("worker-message", t!("bots.message").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
                    cx.listener(move |this, _, _, cx| this.go(Page::Direct(message_id.clone()), cx)),
                ),
            ))
            .child(probed(
                "worker-assign",
                // The board's primary white pill, as Home's Send, at the Message button's height.
                chalk_button(
                    "worker-assign",
                    t!("bot.assign_task").to_string(),
                    cx.listener(move |this, _, window, cx| {
                        if !pending {
                            this.new_task_for(Some(assign_id.clone()), window, cx);
                        }
                    }),
                )
                .h(px(28.0))
                .when(pending, |this| this.opacity(0.5).cursor_default()),
            )))
            .into_any_element()
    }

    /// Profile: soul.md and the instructions at the left; at the right who it is, the agent
    /// it runs, what it may do, and Pause or remove. No skills here: they are on Skills &
    /// memories.
    fn bot_profile(&self, company: &CompanyView, fox: &FoxView, data: &BotData, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let folder = fox.path.strip_prefix(&company.path).map(|p| format!("{}/", p.display())).unwrap_or_else(|_| crate::shell::display_path(&fox.path));
        let soul_path = format!("{folder}SOUL.md");
        let edited_on = data.soul_edited.map(|secs| t!("bot.edited", date = short_date(&loomfox_core::time::local(secs).date)).into_owned());
        let soul = boxed(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .min_w_0()
                .child(div().text_sm().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).font_weight(FontWeight::SEMIBOLD).child("soul.md"))
                .child(div().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(format!("{soul_path}{}", edited_on.unwrap_or_default()))),
            Some(self.soul_state(theme, cx)),
            self.soul_editor(window, theme, cx),
            theme,
        );
        let text = |text: String| div().child(text).into_any_element();
        let mut facts = Vec::new();
        if let Some(joined) = data.joined {
            facts.push((t!("bot.joined").into(), text(short_date(&loomfox_core::time::local(joined).date))));
        }
        facts.push((t!("bot.this_month").into(), text(month_line(data.done_this_month, data.first_time_this_month))));
        facts.push((t!("bot.folder").into(), muted_text(folder.clone(), theme).into_any_element()));
        let identity = self.bot_identity(company, fox, facts, theme, cx);
        let edit = &self.co.bot.draft.edit;
        let rules = may_do(edit.may_propose_foxes, edit.may_publish_without_asking);
        let rule_rows: Vec<AnyElement> = rules
            .into_iter()
            .enumerate()
            .map(|(ix, rule)| {
                let key = rule.key;
                let switch = Switch::new(("worker-may", ix), rule.on).on_toggle(cx.listener(move |this, on: &bool, _, cx| {
                    let edit = &mut this.co.bot.draft.edit;
                    match key {
                        "may_propose_foxes" => edit.may_propose_foxes = *on,
                        _ => edit.may_publish_without_asking = *on,
                    }
                    cx.notify();
                }));
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2p5()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().text_color(if rule.on { theme.foreground } else { theme.muted_foreground }).child(rule.label))
                            .children(rule.note.map(|note| div().text_xs().text_color(theme.muted_foreground).child(note))),
                    )
                    .child(probed(format!("worker-may-{ix}"), switch))
                    .into_any_element()
            })
            .collect();
        let may = boxed(titled(t!("bot.may_title", name = fox.name).to_string(), None, theme), None, rows(rule_rows, theme), theme);
        columns(
            div().flex().flex_col().gap_4().child(soul).child(self.bot_instructions(&folder, theme)),
            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(identity)
                .child(self.bot_agent(theme, cx))
                .child(may)
                .child(self.bot_remove(fox, theme, cx)),
        )
    }

    /// soul.md as a line-numbered markdown file: headings drawn in the brand's colour while it is
    /// read, the plain text field (in the same monospace lines) once clicked.
    fn soul_editor(&self, window: &mut Window, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let input = self.ws.soul.clone();
        let (text, focused) = {
            let field = input.read(cx);
            (field.text().to_string(), field.is_focused(window))
        };
        let lines: Vec<&str> = text.split('\n').collect();
        let number = |n: usize| {
            div()
                .flex_none()
                .w(px(SOUL_GUTTER))
                .pr_3()
                .h(px(SOUL_LINE))
                .flex()
                .justify_end()
                .text_xs()
                .text_color(theme.muted_foreground.opacity(0.7))
                .child(n.to_string())
        };
        let body = div().px_3().py_4().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(12.5)).line_height(px(SOUL_LINE));
        if focused || text.trim().is_empty() {
            return body
                .flex()
                .child(div().flex_none().flex().flex_col().children((1..=lines.len().max(1)).map(number)))
                .child(div().flex_1().min_w_0().child(probed("worker-soul", input)))
                .into_any_element();
        }
        let rows = lines.iter().enumerate().map(|(ix, line)| {
            let (color, weight) = match soul_line_kind(line) {
                SoulLine::Heading => (brand::fox_orange(), FontWeight::SEMIBOLD),
                SoulLine::Comment => (theme.muted_foreground, FontWeight::NORMAL),
                SoulLine::Text => (theme.foreground, FontWeight::NORMAL),
            };
            div()
                .flex()
                .items_start()
                .child(number(ix + 1))
                .child(div().flex_1().min_w_0().min_h(px(SOUL_LINE)).text_color(color).font_weight(weight).child(line.to_string()))
        });
        probed(
            "worker-soul",
            body.id("worker-soul-read").cursor_text().flex().flex_col().children(rows).on_click(cx.listener(move |_, _, window, cx| {
                window.focus(&input.focus_handle(cx), cx);
                cx.notify();
            })),
        )
    }

    fn bot_memory(&self, company: &CompanyView, fox: &FoxView, data: &BotData, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let own: Option<PathBuf> = data.memories.first().map(|(_, file, _)| file.clone());
        let folder = fox.path.strip_prefix(&company.path).map(|p| p.display().to_string()).unwrap_or_default();
        let source = |level: Level| match level {
            Level::Fox => t!("bot.mem_bot", name = fox.name).into_owned(),
            Level::Company => t!("bot.mem_company", name = company.name).into_owned(),
            Level::Globe => t!("bot.mem_globe").into_owned(),
        };
        let editing = self.co.bot.note.as_ref();
        let notes: Vec<AnyElement> = data
            .memories
            .iter()
            .flat_map(|(level, file, notes)| notes.iter().enumerate().map(move |(ix, note)| (*level, file, ix, note)))
            .enumerate()
            .map(|(row, (level, file, ix, note))| {
                let open = editing.is_some_and(|edit| edit.file == *file && edit.ix == ix);
                if let (true, Some(edit)) = (open, editing) {
                    return self.note_editor(company, fox, edit, theme, cx);
                }
                let line = div()
                    .id(("worker-note", row))
                    .w_full()
                    .flex()
                    .items_start()
                    .gap_3()
                    .px_4()
                    .py_2p5()
                    .child(div().pt(px(7.0)).child(dot(level_color(level, theme))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().w_full().text_sm().child(note.clone()))
                            .child(div().w_full().text_xs().text_color(theme.muted_foreground).child(source(level))),
                    );
                // The bot's and its company's notes open for editing; the globe's are read here.
                if level == Level::Globe {
                    return line.into_any_element();
                }
                let (file, was) = (file.clone(), note.clone());
                probed(
                    format!("worker-note-{row}"),
                    line.cursor_pointer().hover(|this| this.bg(theme.accent)).on_click(cx.listener(move |this, _, window, cx| {
                        let input = cx.new(|cx| TextInput::new(cx).default_value(was.clone()));
                        window.focus(&input.focus_handle(cx), cx);
                        this.co.bot.note = Some(NoteEdit { level, file: file.clone(), ix, was: was.clone(), input });
                        cx.notify();
                    })),
                )
            })
            .collect();
        let open_file = own.clone().filter(|file| file.is_file()).map(|file| {
            probed(
                "worker-memory-open",
                outline("worker-memory-open", t!("bot.open_file").to_string()).on_click(move |_, _, cx| cx.open_with_system(&file)),
            )
        });
        let dir = fox.path.join("memories");
        let open_folder = dir.is_dir().then(|| {
            probed("worker-memory-folder", outline("worker-memory-folder", t!("bot.open_folder").to_string()).on_click(move |_, _, cx| cx.reveal_path(&dir)))
        });
        let open: Option<AnyElement> = (open_file.is_some() || open_folder.is_some())
            .then(|| div().flex().gap_2().children(open_folder).children(open_file).into_any_element());
        let sheet_id = fox.id.clone();
        let memory = boxed(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .min_w_0()
                .child(div().text_sm().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).font_weight(FontWeight::SEMIBOLD).child("MEMORY.md"))
                .child(div().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(format!("{folder}/memories/MEMORY.md"))),
            open,
            if notes.is_empty() {
                div().p_4().child(quiet(&t!("bot.no_memories"), theme))
            } else {
                rows(notes, theme)
            },
            theme,
        );
        // Memory changes from its runs that clash with another run's: you pick a side.
        let clashes: Vec<AnyElement> = company
            .home
            .conflicts
            .iter()
            .filter(|run| run.worker.as_deref() == Some(&fox.id))
            .enumerate()
            .map(|(ix, run)| {
                let n = run.n;
                let pick = |id: &'static str, label: String, take_run: bool, cx: &mut Context<Self>| {
                    probed(format!("{id}-{ix}"), outline((id, ix), label).on_click(cx.listener(move |this, _, _, cx| this.settle_memory(n, take_run, cx))))
                };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().child(t!("bot.clash", n = n).to_string()))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(t!("bot.clash_line").to_string())),
                    )
                    .child(pick("worker-merge-run", t!("bot.use_run").into_owned(), true, cx))
                    .child(pick("worker-merge-keep", t!("bot.keep_current").into_owned(), false, cx))
                    .into_any_element()
            })
            .collect();
        let draft = &self.co.bot.draft;
        let skill_rows: Vec<AnyElement> = data
            .skills
            .iter()
            .enumerate()
            .map(|(ix, (name, level, source, how))| {
                let from = match level {
                    Level::Fox => fox.name.clone(),
                    Level::Company => company.name.clone(),
                    Level::Globe => t!("bot.your_globe").into_owned(),
                };
                // Its own skills can be taken off it (on Save); the company's and the globe's
                // reach every bot there.
                let own = *level == Level::Fox && draft.saved.skills.contains(name);
                let removing = own && !draft.edit.skills.contains(name);
                let toggle = own.then(|| {
                    let name = name.clone();
                    probed(
                        format!("worker-skill-remove-{ix}"),
                        link_at(("worker-skill-remove", ix), if removing { t!("bot.keep") } else { t!("bot.remove") }.to_string()).on_click(cx.listener(move |this, _, _, cx| {
                            let skills = &mut this.co.bot.draft.edit.skills;
                            if !skills.remove(&name) {
                                skills.insert(name.clone());
                            }
                            cx.notify();
                        })),
                    )
                });
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .h(px(40.0))
                    .when(removing, |this| this.opacity(0.5))
                    .child(div().flex_1().min_w_0().text_xs().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).truncate().child(name.clone()))
                    .child(cell(130.0).flex().items_center().gap_2().text_sm().child(dot(level_color(*level, theme))).child(div().truncate().child(from)))
                    .child(cell(90.0).text_xs().text_color(theme.muted_foreground).truncate().child(if removing { t!("bot.removed_on_save").into_owned() } else { source.clone() }))
                    .child(cell(64.0).text_xs().text_color(theme.muted_foreground).truncate().child(how.clone()))
                    .child(cell(56.0).flex().justify_end().children(toggle))
                    .into_any_element()
            })
            .collect();
        let count = skill_rows.len();
        let skills = boxed(
            titled(t!("bot.skills").to_string(), Some(t!("bot.in_use", count = count).into_owned()), theme),
            Some(probed(
                "worker-add-skill",
                outline("worker-add-skill", t!("bot.add_skill").to_string()).on_click(cx.listener(move |this, _, window, cx| {
                    this.open_skills_sheet_adding(sheet_id.clone(), window, cx)
                })),
            )),
            div()
                .flex()
                .flex_col()
                .child(header_row(&[(&t!("bot.col_skill"), None), (&t!("bot.col_from"), Some(130.0)), (&t!("bot.col_source"), Some(90.0)), ("", Some(64.0)), (" ", Some(56.0))], &[], theme))
                .child(if skill_rows.is_empty() { div().p_4().child(quiet(&t!("bot.no_skills"), theme)) } else { rows(skill_rows, theme) }),
            theme,
        );
        let left = div()
            .flex()
            .flex_col()
            .gap_4()
            .when(!clashes.is_empty(), |this| this.child(boxed(titled(t!("bot.edits_to_merge").to_string(), None, theme), None, rows(clashes, theme), theme)))
            .child(memory);
        // Even halves, so skill names keep their width.
        div()
            .flex()
            .items_start()
            .gap_4()
            .child(div().flex_1().min_w_0().child(left))
            .child(div().flex_1().min_w_0().child(skills))
            .into_any_element()
    }

    /// An open memory note: its editor, then where it lives, as the board's card asks of a new
    /// note: Share with the company, or Keep it the bot's. Either saves the edit.
    fn note_editor(&self, company: &CompanyView, fox: &FoxView, edit: &NoteEdit, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let place = |id: &'static str, label: String, to: Level, primary: bool, cx: &mut Context<Self>| {
            let button = Button::new(id, label).size(ButtonSize::Xs);
            let button = if primary { button } else { button.variant(ButtonVariant::Outline) };
            probed(id, button.on_click(cx.listener(move |this, _, _, cx| this.save_note(to, cx))))
        };
        let cancel = probed(
            "worker-note-cancel",
            link("worker-note-cancel", t!("common.cancel").to_string()).on_click(cx.listener(|this, _, _, cx| {
                this.co.bot.note = None;
                cx.notify();
            })),
        );
        let here = match edit.level {
            Level::Company => t!("bot.here_company", name = company.name).into_owned(),
            _ => t!("bot.here_bot", name = fox.name).into_owned(),
        };
        div()
            .m_3()
            .px_3p5()
            .py_3()
            .flex()
            .flex_col()
            .gap_2p5()
            .rounded_lg()
            .border_1()
            .border_color(brand::fox_orange().opacity(0.35))
            .bg(brand::fox_orange().opacity(0.06))
            .child(probed("worker-note-input", edit.input.clone()))
            .child(div().text_xs().text_color(theme.muted_foreground).child(here))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(place("worker-note-share", t!("bot.share_with", name = company.name).into_owned(), Level::Company, true, cx))
                    .child(place("worker-note-keep", t!("bot.keep_its", name = fox.name).into_owned(), Level::Fox, false, cx))
                    .child(cancel),
            )
            .into_any_element()
    }

    fn bot_connectors(&self, fox: &FoxView, data: &BotData, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let used = data.connector_use(now);
        let draft = &self.co.bot.draft.edit;
        let (have, missing): (Vec<&Connector>, Vec<&Connector>) = data.connectors.iter().partition(|c| draft.connectors.contains(&c.id));
        let what_for = |connector: &Connector| {
            let about = worker::entry(&connector.catalog).map(|entry| entry.description.clone()).unwrap_or_default();
            match (about.is_empty(), connector.asks_before_writes) {
                (false, true) => format!("{about}{}", t!("bot.asks_writes")),
                (true, true) => t!("bot.asks_writes_plain").into_owned(),
                (false, false) => about,
                (true, false) => String::new(),
            }
        };
        let rows_have: Vec<AnyElement> = have
            .iter()
            .enumerate()
            .map(|(ix, connector)| {
                let level = draft.access_of(&connector.id);
                let open = self.co.bot.access_open.as_deref() == Some(connector.id.as_str());
                let trigger = div()
                    .id(("worker-access", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(28.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .cursor_pointer()
                    .child(div().flex_1().child(access_label(ACCESS_LEVELS.iter().find(|key| **key == level).copied().unwrap_or("write"))))
                    .child(icon(CHEVRON_DOWN).size(px(10.0)).text_color(theme.muted_foreground));
                let id = connector.id.clone();
                let mut menu = DropdownMenu::new(("worker-access-menu", ix), open)
                    .side(Side::Bottom)
                    .width(px(160.0))
                    .trigger(probed(format!("worker-access-{ix}"), trigger))
                    .on_open_change(cx.listener({
                        let id = id.clone();
                        move |this, open: &bool, _, cx| {
                            this.co.bot.access_open = if *open { Some(id.clone()) } else { None };
                            cx.notify();
                        }
                    }));
                for key in ACCESS_LEVELS {
                    let id = id.clone();
                    menu = menu.item(MenuItem::new(access_label(key)).checked(level == key).on_select(cx.listener(move |this, _, _, cx| {
                        this.co.bot.access_open = None;
                        let access = &mut this.co.bot.draft.edit.access;
                        if key == "write" {
                            access.remove(&id);
                        } else {
                            access.insert(id.clone(), key);
                        }
                        cx.notify();
                    })));
                }
                menu = menu.item(MenuItem::new(t!("bot.remove_access").to_string()).on_select(cx.listener(move |this, _, _, cx| {
                    this.co.bot.access_open = None;
                    this.co.bot.draft.edit.connectors.remove(&id);
                    cx.notify();
                })));
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2p5()
                    .child(crate::shell::atoms::logos::connector_logo(connector, 28.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().truncate().child(connector.name.clone()))
                            .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(where_line(connector))),
                    )
                    .child(div().flex_1().min_w_0().text_sm().text_color(theme.muted_foreground).line_clamp(2).child(what_for(connector)))
                    .child(cell(150.0).child(menu))
                    .child(
                        cell(LAST_USED_W).flex().flex_col().text_xs().text_color(theme.muted_foreground).map(|this| {
                            match used.by_connector.get(&connector.id) {
                                Some((count, last)) => this.child(div().text_color(theme.foreground).child(when(*last, now))).when(*count > 0, |this| {
                                    this.child(crate::i18n::count(*count, "bot.uses"))
                                }),
                                None => this.child(t!("bot.not_used").to_string()),
                            }
                        }),
                    )
                    .into_any_element()
            })
            .collect();
        let rows_missing: Vec<AnyElement> = missing
            .iter()
            .enumerate()
            .map(|(ix, connector)| {
                let id = connector.id.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2p5()
                    .child(crate::shell::atoms::logos::connector_logo(connector, 28.0).opacity(0.6))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().text_color(theme.muted_foreground).truncate().child(connector.name.clone()))
                            .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(what_for(connector))),
                    )
                    .child(probed(
                        format!("worker-give-{ix}"),
                        outline(("worker-give", ix), t!("bot.give_access").to_string()).on_click(cx.listener(move |this, _, _, cx| {
                            this.co.bot.draft.edit.connectors.insert(id.clone());
                            cx.notify();
                        })),
                    ))
                    .into_any_element()
            })
            .collect();
        // Companies' Connectors page: not from Code's sheet.
        let company_link: Option<AnyElement> = (!self.in_bot_sheet()).then(|| probed(
            "worker-company-connectors",
            link("worker-company-connectors", t!("bot.company_connectors").to_string()).on_click(cx.listener(|this, _, _, cx| this.go(Page::Connectors, cx))),
        ));
        let can_use = boxed(
            titled(t!("bot.can_use", name = fox.name).to_string(), Some(t!("bot.of_connectors", have = have.len(), all = data.connectors.len()).into_owned()), theme),
            company_link,
            if rows_have.is_empty() {
                div().p_4().child(quiet(
                    &if data.connectors.is_empty() { t!("bot.no_company_connectors") } else { t!("bot.no_connectors") },
                    theme,
                ))
            } else {
                div()
                    .flex()
                    .flex_col()
                    .child(header_row(
                        &[
                            ("", Some(28.0)),
                            (&t!("bot.col_connector"), None),
                            (&t!("bot.col_what_for"), None),
                            (&t!("bot.col_access"), Some(150.0)),
                            (&t!("bot.col_last_used"), Some(LAST_USED_W)),
                        ],
                        &[&t!("bot.col_connector"), &t!("bot.col_what_for")],
                        theme,
                    ))
                    .child(rows(rows_have, theme))
            },
            theme,
        );
        // A custom MCP server of your own: added to the company and given to this bot at once.
        let custom: AnyElement = if self.ws.adding {
            div()
                .p_4()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(160.0)).child(probed("worker-mcp-name", self.ws.mcp_name.clone())))
                .child(div().flex_1().min_w_0().child(probed("worker-mcp-target", self.ws.mcp_target.clone())))
                .child(probed(
                    "worker-mcp-save",
                    Button::new("worker-mcp-save", t!("bot.add").to_string()).size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| this.ws_add_mcp(cx))),
                ))
                .into_any_element()
        } else {
            div()
                .p_4()
                .child(probed(
                    "worker-mcp-custom",
                    outline("worker-mcp-custom", t!("bot.add_mcp").to_string()).on_click(cx.listener(|this, _, window, cx| {
                        this.ws.adding = true;
                        window.focus(&this.ws.mcp_name.focus_handle(cx), cx);
                        cx.notify();
                    })),
                ))
                .into_any_element()
        };
        let left = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(can_use)
            .when(!rows_missing.is_empty(), |this| this.child(boxed(titled(t!("bot.no_access").to_string(), None, theme), None, rows(rows_missing, theme), theme)))
            .child(boxed(titled(t!("bot.own_server").to_string(), Some(t!("bot.own_server_note").into_owned()), theme), None, custom, theme));
        // The latest calls it made through them, from its runs' transcripts.
        let recent: Vec<AnyElement> = used
            .recent
            .iter()
            .map(|(at, connector, tool, target, _)| {
                let name = data.connectors.iter().find(|c| &c.id == connector).map(|c| c.name.clone()).unwrap_or_else(|| connector.clone());
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .px_4()
                    .py_2p5()
                    .child(div().text_sm().truncate().child(tool_words(tool, target.as_deref())))
                    .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(format!("{name} · {}", crate::i18n::ago(*at, now))))
                    .into_any_element()
            })
            .collect();
        let recent = boxed(
            titled(t!("bot.recent_use").to_string(), None, theme),
            None,
            if recent.is_empty() { div().p_4().child(quiet(&t!("bot.no_recent"), theme)) } else { rows(recent, theme) },
            theme,
        );
        columns_at(left, recent, 300.0)
    }

    #[allow(clippy::too_many_arguments)]
    fn bot_tasks(
        &self,
        company: &CompanyView,
        fox: &FoxView,
        data: &BotData,
        tasks: &[(&WorktreeRow, &TaskRow)],
        now: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let done = |task: &TaskRow| matches!(task.status, TaskStatus::Done | TaskStatus::Discarded);
        let open_count = tasks.iter().filter(|(_, task)| !done(task)).count();
        let filter = self.co.bot.tasks;
        let chip = |filter_to: TaskFilter, slug: &'static str, label: String, n: usize, cx: &mut Context<Self>| {
            probed(
                format!("worker-tasks-{slug}"),
                choice(("worker-tasks", filter_to as usize), format!("{label}  {n}"), filter == filter_to, theme).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.co.bot.tasks = filter_to;
                        cx.notify();
                    },
                )),
            )
        };
        let (assign_id, pending) = (fox.id.clone(), fox.pending);
        let bar = div()
            .flex()
            .items_center()
            .gap_2()
            .child(chip(TaskFilter::Open, "open", t!("bot.f_open").into_owned(), open_count, cx))
            .child(chip(TaskFilter::Done, "done", t!("bot.f_done").into_owned(), tasks.len() - open_count, cx))
            .child(chip(TaskFilter::All, "all", t!("bot.f_all").into_owned(), tasks.len(), cx))
            .child(div().flex_1())
            .child(probed(
                "worker-tasks-assign",
                // The board's white primary pill, as the header's.
                chalk_button(
                    "worker-tasks-assign",
                    t!("bot.assign_task").to_string(),
                    cx.listener(move |this, _, window, cx| {
                        if !pending {
                            this.new_task_for(Some(assign_id.clone()), window, cx);
                        }
                    }),
                )
                .h(px(28.0))
                .when(pending, |this| this.opacity(0.5).cursor_default()),
            ));
        let reviewer = match manager_name(company, fox).as_str() {
            "You" => t!("bot.your").into_owned(),
            name => t!("common.possessive", name = name).into_owned(),
        };
        let mut shown: Vec<(&WorktreeRow, &TaskRow, Option<&RunView>, TaskState)> = tasks
            .iter()
            .filter(|(_, task)| match filter {
                TaskFilter::Open => !done(task),
                TaskFilter::Done => done(task),
                TaskFilter::All => true,
            })
            .map(|(row, task)| {
                let project_id = company.projects.get(row.project).map(|p| p.id.as_str()).unwrap_or_default();
                let run: Option<&RunView> =
                    company.home.runs.iter().find(|run| run.task_key.as_deref() == Some(&task.key) && run.project == project_id);
                let state = crate::shell::organisms::home_work::task_state(company, task, row.fox.as_deref(), run, now);
                (*row, *task, run, state)
            })
            .collect();
        // What moves first: live work, then what waits on you, what broke, what is queued, what
        // waits for review, and what is done; the latest change first within each.
        shown.sort_by(|a, b| state_rank(&a.3).cmp(&state_rank(&b.3)).then_with(|| b.1.updated.cmp(&a.1.updated)));
        let table: Vec<AnyElement> = shown
            .into_iter()
            .enumerate()
            .map(|(ix, (row, task, run, state))| {
                let project = company.projects.get(row.project);
                let project_id = project.map(|p| p.id.clone()).unwrap_or_default();
                let id = task.id.clone().unwrap_or_else(|| task.key.clone());
                let line = task_line(&state, run.map(|run| run.started), data.done.get(&id).copied(), &task.updated, &reviewer, now);
                let action: Option<AnyElement> = match run.and_then(|run| run_need_actions(run, now).into_iter().next()) {
                    Some((label, act)) => Some(probed(
                        format!("worker-task-act-{ix}"),
                        outline(("worker-task-act", ix), label).on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.need_action(act.clone(), window, cx)
                        })),
                    )),
                    None if task.status == TaskStatus::Review => {
                        let (project, key) = (project_id.clone(), task.key.clone());
                        Some(probed(
                            format!("worker-task-act-{ix}"),
                            outline(("worker-task-act", ix), t!("needs.review").to_string()).on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_task_page(&project, &key, window, cx)
                            })),
                        ))
                    },
                    None => None,
                };
                let (open_project, open_key) = (project_id.clone(), task.key.clone());
                div()
                    .id(("worker-task", ix))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.accent))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_task_page(&open_project, &open_key, window, cx)))
                    .child(cell(64.0).child(crate::shell::atoms::task_key::task_key(task.id.clone().unwrap_or_else(|| task.key.clone()), px(12.0)).text_color(theme.muted_foreground)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(MIN_TITLE))
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).truncate().child(task.title.clone()))
                            .child(crate::shell::molecules::task_state::state_line(&state, line, format!("worker-task-line-{ix}"), now, theme, cx)),
                    )
                    .child(cell(STATE_W).flex().child(crate::shell::molecules::task_state::state_badge(&state, format!("worker-task-{ix}"), theme, cx)))
                    .child(cell(120.0).flex_shrink(1.0).text_sm().text_color(theme.muted_foreground).truncate().child(project.map(|p| p.name.clone()).unwrap_or_default()))
                    .child(cell(200.0).flex_shrink(1.0).child(muted_text(task.branch.clone().unwrap_or_default(), theme)))
                    .child(cell(112.0).flex().justify_end().children(action))
                    .into_any_element()
            })
            .collect();
        let list = table_card(
            if table.is_empty() {
                div().p_4().child(quiet(
                    &match filter {
                        TaskFilter::Open => t!("bot.no_open"),
                        TaskFilter::Done => t!("bot.nothing_done"),
                        TaskFilter::All => t!("bot.no_tasks"),
                    },
                    theme,
                ))
            } else {
                div()
                    .flex()
                    .flex_col()
                    .child(header_row(
                        &[
                            (&t!("bot.col_task"), Some(64.0)),
                            ("", None),
                            (&t!("bot.col_state"), Some(STATE_W)),
                            (&t!("bot.col_project"), Some(120.0)),
                            (&t!("bot.col_branch"), Some(200.0)),
                            ("", Some(112.0)),
                        ],
                        &[&t!("bot.col_project"), &t!("bot.col_branch")],
                        theme,
                    ))
                    .child(rows(table, theme))
            },
            theme,
        );
        div().flex().flex_col().gap_4().child(bar).child(list).into_any_element()
    }

    fn bot_runs(&self, company: &CompanyView, data: &BotData, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        const SHOWN: usize = 50;
        let titles: HashMap<(String, String), (Option<String>, String)> = company
            .task_rows()
            .filter_map(|row| {
                let task = row.task.as_ref()?;
                let project = company.projects.get(row.project)?.id.clone();
                Some(((project, task.key.clone()), (task.id.clone(), task.title.clone())))
            })
            .collect();
        let listed: Vec<&usage::Run> = data.runs.iter().take(SHOWN).collect();
        let numbered = listed.iter().any(|run| data.run_numbers.contains_key(&run.session.file));
        let flows: Vec<Option<FromWorkflow>> = listed
            .iter()
            .map(|run| {
                data.run_numbers.get(&run.session.file).and_then(|n| from_workflow(&company.workflows, &company.workflow_runs, *n))
            })
            .collect();
        let any_flow = flows.iter().any(Option::is_some);
        let picked = self
            .co
            .bot
            .run
            .as_ref()
            .and_then(|file| listed.iter().position(|run| &run.session.file == file))
            .unwrap_or(0);
        // What each row says: its outcome, its task and how long it took.
        let face = |run: &usage::Run| {
            let session = &run.session;
            let live = company.home.runs.iter().find(|live| live.file == session.file);
            let (glyph, word): (Glyph, String) = match live {
                Some(live) => (Glyph::of(&live.state), crate::i18n::state_line(&live.state, now)),
                None => crate::shell::molecules::task_state::run_outcome(session),
            };
            let found = session.task.as_ref().and_then(|key| titles.get(&(session.project.clone(), key.clone())));
            // Its title, and what follows it muted: the task's id, or the project of a chat.
            let task: (String, Option<String>) = match (&session.task, found) {
                (Some(_), Some((id, title))) => (title.clone(), id.clone()),
                (Some(key), None) => (t!("bot.task_key", key = key).into_owned(), None),
                // A run in a channel's own folder has no project to name.
                (None, _) => (t!("bot.chat").into_owned(), Some(session.project.clone()).filter(|project| !project.is_empty())),
            };
            let end = if live.is_some_and(|live| live.reachable) { now } else { session.last };
            (glyph, word, task, end.saturating_sub(session.started), live.is_some_and(|live| live.running(now)))
        };
        let table: Vec<AnyElement> = listed
            .iter()
            .enumerate()
            .map(|(ix, run)| {
                let session = &run.session;
                let (glyph, word, task, took_secs, _) = face(run);
                let file = session.file.clone();
                let flow = flows[ix].as_ref().map(|flow| flow.label()).unwrap_or_default();
                div()
                    .id(("worker-run", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .h(px(44.0))
                    .cursor_pointer()
                    // The run the card shows, warm as on the board; a live one keeps its spinner.
                    .when(ix == picked, |this| this.bg(brand::fox_orange().opacity(0.07)))
                    .when(ix != picked, |this| this.hover(|this| this.bg(theme.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.co.bot.run = Some(file.clone());
                        cx.notify();
                    }))
                    .when(numbered, |this| {
                        this.child(cell(48.0).child(
                            // A run number is a count, not code: Inter's tabular figures.
                            div()
                                .text_xs()
                                .font_features(crate::tokens::fonts::numeric())
                                .text_color(theme.muted_foreground)
                                .child(data.run_numbers.get(&session.file).map(|n| format!("#{n}")).unwrap_or_default()),
                        ))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(MIN_TITLE))
                            .flex()
                            .items_baseline()
                            .gap_1p5()
                            .text_sm()
                            .child(div().flex_shrink_0().max_w(px(320.0)).truncate().font_weight(FontWeight::MEDIUM).child(task.0))
                            .children(task.1.map(|more| div().min_w_0().truncate().text_color(theme.muted_foreground).child(format!("· {more}")))),
                    )
                    .when(any_flow, |this| {
                        this.child(cell(160.0).flex_shrink(1.0).text_xs().text_color(theme.muted_foreground).truncate().child(flow))
                    })
                    .child(
                        cell(200.0)
                            .flex_shrink(1.0)
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(if glyph.quiet() { theme.muted_foreground } else { glyph.color(theme) })
                            .child(crate::shell::glyph_mark(glyph, 12.0, format!("worker-run-{ix}"), theme, cx))
                            .child(div().truncate().child(word)),
                    )
                    .child(cell(72.0).text_sm().text_color(theme.muted_foreground).child(took(took_secs)))
                    .child(cell(64.0).text_sm().font_weight(FontWeight::MEDIUM).child(run.usd.map(cents).unwrap_or_else(|| "—".into())))
                    .child(cell(96.0).text_xs().text_color(theme.muted_foreground).child(when(session.started, now)))
                    .map(|row| crate::shell::templates::companies::probed_wide(format!("worker-run-row-{ix}"), row))
            })
            .collect();
        let total = data.runs.len();
        let col = |key: &str| t!(key).into_owned();
        let mut columns: Vec<(String, Option<f32>)> = Vec::new();
        if numbered {
            columns.push((col("bot.col_run"), Some(48.0)));
        }
        columns.push((col("bot.col_task"), None));
        if any_flow {
            columns.push((col("bot.col_workflow"), Some(160.0)));
        }
        columns.extend([
            (col("bot.col_status"), Some(200.0)),
            (col("bot.col_took"), Some(72.0)),
            (col("bot.col_cost"), Some(64.0)),
            (col("bot.col_started"), Some(96.0)),
        ]);
        let columns: Vec<(&str, Option<f32>)> = columns.iter().map(|(name, width)| (name.as_str(), *width)).collect();
        let (workflow_col, status_col) = (col("bot.col_workflow"), col("bot.col_status"));
        let list = table_card(
            if table.is_empty() {
                div().p_4().child(quiet(&t!("bot.no_runs"), theme))
            } else {
                div()
                    .flex()
                    .flex_col()
                    .child(header_row(&columns, &[&workflow_col, &status_col], theme))
                    .child(rows(table, theme))
                    .when(total > SHOWN, |this| {
                        this.child(
                            div()
                                .px_4()
                                .py_2()
                                .border_t_1()
                                .border_color(theme.border)
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(t!("bot.latest_runs", shown = SHOWN, total = total).to_string()),
                        )
                    })
            },
            theme,
        );
        let Some(run) = listed.get(picked) else { return list.into_any_element() };
        let session = &run.session;
        let (glyph, word, task, took_secs, running) = face(run);
        let flow = flows[picked].as_ref();
        let live = company.home.runs.iter().find(|live| live.file == session.file).filter(|_| running).cloned();
        let number = data.run_numbers.get(&session.file).map(|n| t!("bot.run_n", n = n).into_owned()).unwrap_or_default();
        let by = match flow {
            Some(flow) if flow.run.slot.is_some() => t!("bot.by_schedule", flow = flow.label()).into_owned(),
            Some(flow) => format!(" · {}", flow.label()),
            None => String::new(),
        };
        let mut facts = vec![t!("bot.took", took = took(took_secs)).into_owned(), run.usd.map(cents).unwrap_or_else(|| t!("bot.no_cost").into_owned())];
        if let (Some(input), Some(output)) = (run.input, run.output) {
            facts.push(t!("bot.tokens_in_out", input = tokens(input + run.cached.unwrap_or(0)), out = tokens(output)).into_owned());
        }
        // What it did: the last thing its agent said, and what its workflow step handed on.
        // A bare hook event name ("SessionStart") says nothing, so only sentences show.
        let said = crate::shell::molecules::task_state::run_said(session);
        // A run stopped at its agent's folder-trust question: Allow, or since when it is allowed.
        // One that exited before saying why: its session log.
        let trust_stop = session.exited && session.failure().is_some() && session.trust_stop.is_some();
        let unexplained = !trust_stop && session.failure().is_some_and(|why| why.ends_with("before saying why."));
        let fox_id = session.fox.clone().unwrap_or_default();
        let open_ask = trust_stop
            .then(|| {
                company.home.approvals.iter().find(|item| {
                    item.kind == loomfox_core::approval::Kind::Access
                        && item.status != loomfox_core::approval::Status::Approved
                        && item.access.as_ref().is_some_and(|ask| ask.fox == fox_id)
                })
            })
            .flatten()
            .map(|item| item.n);
        let allowed_line = (trust_stop && open_ask.is_none())
            .then(|| {
                let name = company.profile(&fox_id).map(|fox| fox.name.clone()).unwrap_or_else(|| fox_id.clone());
                let since = company
                    .home
                    .approvals
                    .iter()
                    .filter(|item| item.kind == loomfox_core::approval::Kind::Access && item.status == loomfox_core::approval::Status::Approved)
                    .filter(|item| item.access.as_ref().is_some_and(|ask| ask.fox == fox_id))
                    .filter_map(|item| item.decided_at.as_deref().and_then(loomfox_core::time::parse_rfc3339))
                    .max();
                let allowed = company.profile(&fox_id).is_some_and(|fox| fox.trust_folders) || since.is_some();
                allowed.then(|| match since {
                    Some(at) => t!("bot.allowed_since", at = crate::shell::pages::approval_detail::clock(at, now), name = name).into_owned(),
                    None => t!("bot.allowed", name = name).into_owned(),
                })
            })
            .flatten();
        let company_path = company.path.clone();
        let log = session.file.clone();
        let handed = flow.map(|flow| flow.step.report.trim().to_string()).filter(|report| !report.is_empty());
        let task_link = session
            .task
            .as_ref()
            .filter(|key| titles.contains_key(&(session.project.clone(), (*key).clone())))
            .map(|key| (session.project.clone(), key.clone()));
        let workflow = flow.map(|flow| flow.workflow.clone());
        let actions = div()
            .flex()
            .items_center()
            .gap_2()
            .when_some(open_ask, |this, n| {
                let company_path = company_path.clone();
                this.child(probed(
                    "worker-run-allow",
                    Button::new("worker-run-allow", t!("bot.allow_folder").to_string()).on_click(cx.listener(move |this, _, _, cx| {
                        this.decide_in(company_path.clone(), n, loomfox_core::approval::Status::Approved, None, cx)
                    })),
                ))
            })
            .when(unexplained, |this| {
                this.child(probed(
                    "worker-run-log",
                    outline("worker-run-log", t!("bot.open_log").to_string()).on_click(move |_, _, cx| cx.reveal_path(&log)),
                ))
            })
            .when_some(workflow, |this, workflow| {
                this.child(probed(
                    "worker-run-workflow",
                    outline("worker-run-workflow", t!("bot.open_workflow").to_string()).on_click(cx.listener(move |this, _, window, cx| {
                        this.wf_open(workflow.clone(), window, cx)
                    })),
                ))
            })
            .map(|this| match task_link {
                Some((project, key)) => this.child(probed(
                    "worker-run-task",
                    outline("worker-run-task", t!("bot.open_task").to_string()).on_click(cx.listener(move |this, _, window, cx| {
                        this.open_task_page(&project, &key, window, cx)
                    })),
                )),
                // A session on no task opens its project: Companies mode either way.
                None if session.task.is_none() => {
                    let project = session.project.clone();
                    this.child(probed(
                        "worker-run-project",
                        outline("worker-run-project", t!("bot.open_project").to_string())
                            .on_click(cx.listener(move |this, _, _, cx| this.open_project_page(&project, cx))),
                    ))
                },
                None => this,
            })
            .when_some(live, |this, live| {
                // The same Stop as Home's: it ends the session at once.
                this.child(probed(
                    "worker-run-stop",
                    outline("worker-run-stop", t!("bot.stop_run").to_string()).on_click(cx.listener(move |this, _, _, cx| {
                        this.stop_run(live.clone(), cx);
                        cx.notify();
                    })),
                ))
            });
        let steps = flow.map(|flow| self.run_steps(company, flow, theme, cx));
        let card = boxed(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(match task {
                    (title, Some(more)) => format!("{title} · {more}"),
                    (title, None) => title,
                }))
                .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(
                    t!("bot.run_meta", number = number, when = when(session.started, now), agent = self.agent_label(&session.agent), by = by).to_string(),
                )),
            Some(crate::shell::molecules::task_state::glyph_badge(glyph, word, "worker-run-card", theme, cx)),
            div()
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .children(steps)
                .child(div().text_sm().text_color(theme.muted_foreground).child(facts.join(" · ")))
                .when_some(said, |this, said| this.child(crate::shell::templates::companies::probed_wide("worker-run-said", div().text_sm().child(said))))
                .when_some(allowed_line, |this, line| this.child(div().text_sm().text_color(theme.muted_foreground).child(line)))
                .when_some(handed, |this, handed| {
                    this.child(div().text_sm().text_color(theme.muted_foreground).child(t!("bot.handed_on", handed = handed).to_string()))
                })
                .child(actions),
            theme,
        );
        div().flex().flex_col().gap_4().child(crate::shell::templates::companies::probed_wide("worker-run-card", card)).child(list).into_any_element()
    }

    /// A workflow run's steps left to right, as the Runs board draws them: each step's state
    /// ("Done 9:40", the live step's own words, "Waits for Wren"), its title and who takes it.
    /// The step this run is stays lit.
    fn run_steps(&self, company: &CompanyView, flow: &FromWorkflow, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let who = |step: &loomfox_core::workflow::Step| match &step.who {
            loomfox_core::workflow::Who::You => t!("common.you").into_owned(),
            who => {
                let names: Vec<String> =
                    who.workers().iter().map(|id| company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| (*id).to_string())).collect();
                match names.split_last() {
                    Some((last, rest)) if !rest.is_empty() => t!("bot.or_list", rest = rest.join(", "), last = last).into_owned(),
                    _ => names.concat(),
                }
            },
        };
        let last = flow.workflow.steps.len().saturating_sub(1);
        let cards = flow.workflow.steps.iter().enumerate().map(|(ix, step)| {
            let taken = flow.run.steps.iter().rev().find(|taken| taken.step == ix);
            let (glyph, word) = match taken {
                Some(taken) => match taken.ended.as_deref().and_then(loomfox_core::time::parse_rfc3339) {
                    Some(at) => (Glyph::Done, t!("bot.step_done", hm = loomfox_core::time::local(at).hm).into_owned()),
                    None => match flow.run.status {
                        workflow_run::Status::Running => (Glyph::Working, Glyph::Working.label().to_string()),
                        workflow_run::Status::WaitingYou => (Glyph::NeedsYou, Glyph::NeedsYou.label().to_string()),
                        workflow_run::Status::Paused => (Glyph::Paused, Glyph::Paused.label().to_string()),
                        workflow_run::Status::Stopped => (Glyph::Stopped, Glyph::Stopped.label().to_string()),
                        workflow_run::Status::Failed => (Glyph::Failed, Glyph::Failed.label().to_string()),
                        workflow_run::Status::Done => (Glyph::Done, Glyph::Done.label().to_string()),
                    },
                },
                None if flow.run.status.finished() => (Glyph::Queued, t!("bot.not_taken").into_owned()),
                None => (Glyph::Queued, match ix.checked_sub(1).and_then(|before| flow.workflow.steps.get(before)) {
                    Some(before) => t!("bot.waits_for", who = who(before)).into_owned(),
                    None => t!("bot.waiting").into_owned(),
                }),
            };
            let this_one = ix == flow.step.step;
            let card = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1p5()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(if this_one { brand::fox_orange().opacity(0.35) } else { theme.border })
                .bg(if this_one { brand::fox_orange().opacity(0.06) } else { brand::panel() })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .text_color(if glyph.quiet() { theme.muted_foreground } else { glyph.color(theme) })
                        .child(crate::shell::glyph_mark(glyph, 12.0, format!("worker-run-step-{ix}"), theme, cx))
                        .child(div().truncate().child(word)),
                )
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).truncate().child(step.title.clone()))
                .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(who(step)));
            let arrow = (ix < last).then(|| div().flex_none().text_xs().text_color(theme.muted_foreground).child("→"));
            div().flex_1().min_w_0().flex().items_center().gap_2().child(card).children(arrow)
        });
        crate::shell::templates::companies::probed_wide("worker-run-steps", div().flex().items_stretch().gap_2().children(cards))
    }

    /// Each task cost line's short id and title (else the key), and where the task stands now
    /// when it still exists.
    fn cost_rows(company: &CompanyView, costs: &FoxCosts, now: u64) -> Vec<(String, String, f64, Option<TaskState>)> {
        costs
            .by_task
            .iter()
            .map(|spend| match &spend.task {
                None => (String::new(), t!("bot.chat_upkeep").into_owned(), spend.usd, None),
                Some(key) => {
                    let found = company
                        .task_rows()
                        .filter(|row| company.projects.get(row.project).is_some_and(|p| p.id == spend.project))
                        .find_map(|row| row.task.as_ref().filter(|task| &task.key == key).map(|task| (row, task)));
                    match found {
                        Some((row, task)) => {
                            let run = company
                                .home
                                .runs
                                .iter()
                                .find(|run| run.task_key.as_deref() == Some(&task.key) && run.project == spend.project);
                            let state = crate::shell::organisms::home_work::task_state(company, task, row.fox.as_deref(), run, now);
                            (task.id.clone().unwrap_or_else(|| key.clone()), task.title.clone(), spend.usd, Some(state))
                        },
                        None => (key.clone(), t!("bot.project_task", project = spend.project, key = key).into_owned(), spend.usd, None),
                    }
                },
            })
            .collect()
    }

    fn bot_costs(&self, company: &CompanyView, fox: &FoxView, data: &BotData, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (shown_month, costs) = match &data.picked {
            Some((month, costs)) => (month.as_str(), costs),
            None => (data.month.as_str(), &data.costs),
        };
        let current = shown_month == data.month;
        let today = loomfox_core::time::civil(now).0;
        let today_day = current.then(|| today.get(8..10).and_then(|d| d.parse::<usize>().ok()).unwrap_or(1).max(1));
        let day = cost_days(costs.by_day.len(), today_day);
        let today_usd = costs.by_day.get(day - 1).copied().unwrap_or(0.0);
        let shown = &costs.by_day[..day.min(costs.by_day.len())];
        let most = shown.iter().copied().fold(0.0_f64, f64::max);
        let month_word = month_word(shown_month.get(5..7).and_then(|m| m.parse::<usize>().ok()).unwrap_or(1));
        let bars = div().h(px(120.0)).flex().items_end().gap_1().children(shown.iter().enumerate().map(|(ix, usd)| {
            let height = if most > 0.0 { (usd / most * 116.0).max(if *usd > 0.0 { 3.0 } else { 1.0 }) } else { 1.0 };
            div()
                .flex_1()
                .h(px(height as f32))
                .rounded_t(px(2.0))
                .bg(if current && ix + 1 == day { brand::fox_orange() } else { brand::fox_orange().opacity(0.45) })
        }));
        let axis = div()
            .flex()
            .justify_between()
            .text_xs()
            .text_color(theme.muted_foreground)
            .children([1, 8, 15, 22].into_iter().filter(|d| *d < day).map(|d| div().child(t!("time.month_day", month = month_word, day = d).to_string())))
            .child(div().child(if current { t!("bot.today").into_owned() } else { t!("time.month_day", month = month_word, day = day).into_owned() }));
        let summary = if current {
            t!("bot.spent_so_far", avg = cents(costs.usd / day as f64), today = cents(today_usd)).into_owned()
        } else {
            t!("bot.spent_avg", avg = cents(costs.usd / day as f64)).into_owned()
        };
        let nothing = if current { t!("bot.nothing_this_month") } else { t!("bot.nothing_that_month") };
        let month = boxed(
            titled(month_name(shown_month), None, theme),
            Some(self.bot_month_picker(company, &data.month, shown_month, theme, cx)),
            div()
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .gap_2()
                        .child(div().text_2xl().font_weight(FontWeight::SEMIBOLD).child(cents(costs.usd)))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(summary)),
                )
                .child(crate::shell::templates::companies::probed_wide("worker-costs-chart", bars))
                .child(axis)
                .when(costs.unpriced, |this| {
                    this.child(div().text_xs().text_color(theme.muted_foreground).child(t!("bot.unpriced").to_string()))
                }),
            theme,
        );
        let swatches = [brand::apricot(), brand::working(), brand::success(), theme.muted_foreground];
        let tools: Vec<AnyElement> = costs
            .by_agent
            .iter()
            .enumerate()
            .map(|(ix, spend)| {
                let name = if spend.agent.is_empty() { t!("bot.unknown_agent").into_owned() } else { self.agent_label(&spend.agent) };
                let models = spend
                    .models
                    .iter()
                    .take(2)
                    .map(|model| model_name(model))
                    .collect::<Vec<_>>()
                    .join(", ");
                let line = if models.is_empty() {
                    t!("bot.tokens", n = tokens(spend.tokens)).into_owned()
                } else {
                    t!("bot.tokens_models", n = tokens(spend.tokens), models = models).into_owned()
                };
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2p5()
                    .child(div().flex_none().size(px(8.0)).rounded(px(2.0)).bg(swatches[ix.min(swatches.len() - 1)]))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().child(name))
                            .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(line)),
                    )
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(cents(spend.usd)))
                    .into_any_element()
            })
            .collect();
        let by_tool = boxed(
            titled(t!("bot.by_tool").to_string(), None, theme),
            None,
            if tools.is_empty() { div().p_4().child(quiet(&nothing, theme)) } else { rows(tools, theme) },
            theme,
        );
        let lines = Self::cost_rows(company, costs, now);
        let task_rows: Vec<AnyElement> = lines
            .iter()
            .enumerate()
            .map(|(ix, (id, title, usd, state))| {
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .h(px(40.0))
                    .child(cell(64.0).child(crate::shell::atoms::task_key::task_key(id.clone(), px(12.0)).text_color(theme.muted_foreground)))
                    .child(div().flex_1().min_w_0().text_sm().truncate().child(title.clone()))
                    // Where the task stands, in a column of its own as on the board.
                    .child(cell(16.0).flex().justify_center().when_some(state.as_ref(), |this, state| {
                        let glyph = Glyph::of(state);
                        this.child(probed(
                            format!("worker-cost-task-{ix}-{}", glyph.name()),
                            crate::shell::glyph_mark(glyph, 12.0, format!("worker-cost-task-{ix}"), theme, cx),
                        ))
                    }))
                    .child(cell(64.0).flex().justify_end().text_sm().font_weight(FontWeight::MEDIUM).child(cents(*usd)))
                    .into_any_element()
            })
            .collect();
        let export: Option<AnyElement> = (!lines.is_empty()).then(|| {
            let mut csv = vec![vec!["kind".to_string(), "name".into(), "detail".into(), "tokens".into(), "usd".into()]];
            for spend in &costs.by_agent {
                csv.push(vec!["tool".into(), spend.agent.clone(), spend.models.join(" "), spend.tokens.to_string(), format!("{:.2}", spend.usd)]);
            }
            for (id, title, usd, _) in &lines {
                csv.push(vec!["task".into(), id.clone(), title.clone(), String::new(), format!("{usd:.2}")]);
            }
            let text = usage::to_csv(&csv);
            let name = format!("{}-costs-{shown_month}.csv", fox.id);
            let start = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| company.path.clone());
            probed(
                "worker-costs-export",
                link("worker-costs-export", t!("bot.export_csv").to_string()).on_click(cx.listener(move |this, _, _, cx| {
                    let chosen = cx.prompt_for_new_path(&start, Some(&name));
                    let text = text.clone();
                    cx.spawn(async move |this, cx| {
                        let Ok(Ok(Some(path))) = chosen.await else { return };
                        let result = std::fs::write(&path, text).map_err(|error| format!("{}: {error}", path.display()));
                        this.update(cx, |this, cx| {
                            match result {
                                Ok(()) => this.co.bot.notice = Some(t!("bot.saved_file", path = crate::shell::display_path(&path)).into_owned()),
                                Err(error) => this.co.error = Some(error),
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .detach();
                    this.co.error = None;
                })),
            )
        });
        let by_task = boxed(
            titled(t!("bot.by_task").to_string(), None, theme),
            export,
            div()
                .flex()
                .flex_col()
                .child(if task_rows.is_empty() { div().p_4().child(quiet(&nothing, theme)) } else { rows(task_rows, theme) })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px_4()
                        .h(px(40.0))
                        .border_t_1()
                        .border_color(theme.border)
                        .text_sm()
                        .child(div().flex_1().text_color(theme.muted_foreground).child(t!("bot.total").to_string()))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(cents(costs.usd))),
                ),
            theme,
        );
        halves(div().flex().flex_col().gap_4().child(month).child(by_tool), by_task)
    }

    /// Costs' month: "This month", or one of the months the company has usage for.
    fn bot_month_picker(&self, company: &CompanyView, this_month: &str, shown: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut months = company.home.spend_months.clone();
        if !months.iter().any(|month| month == this_month) {
            months.insert(0, this_month.to_string());
        }
        let label = |month: &str| {
            if month == this_month {
                t!("bot.this_month").into_owned()
            } else {
                t!("bot.month_year", month = month_name(month), year = month.get(..4).unwrap_or_default()).into_owned()
            }
        };
        let chip = div()
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(28.0))
            .px_2p5()
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .text_xs()
            .cursor_pointer()
            .hover(|this| this.border_color(theme.ring))
            .child(label(shown))
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let mut menu = DropdownMenu::new("worker-costs-month-menu", self.co.bot.cost_month_open)
            .side(Side::Bottom)
            .width(px(200.0))
            .trigger(probed("worker-costs-month", chip))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.co.bot.cost_month_open = *open;
                cx.notify();
            }));
        for month in months {
            let current = month == this_month;
            menu = menu.item(MenuItem::new(label(&month)).checked(month == shown).on_select(cx.listener(move |this, _, _, cx| {
                this.co.bot.cost_month_open = false;
                this.co.bot.cost_month = (!current).then(|| month.clone());
                cx.notify();
            })));
        }
        menu.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn bot_budget(&self, company: &CompanyView, fox: &FoxView, data: &BotData, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let spent = company.home.spend_by_fox.get(&fox.id).copied().unwrap_or(0.0);
        let month = month_name(&data.month);
        let today = loomfox_core::time::civil(now).0;
        let day = today.get(8..10).and_then(|d| d.parse::<u32>().ok()).unwrap_or(1);
        let days = usage::days_in_month(&data.month) as u32;
        let next_month = next_month_word(&data.month);
        let summary: Div = match fox.budget {
            Some(budget) => {
                let limit = budget.limit as f64 / 100.0;
                let (status, color) = if budget.over() {
                    (t!("bot.out_of_budget").into_owned(), brand::failed())
                } else if budget.warns() {
                    (t!("bot.past_alert", pct = budget.soft_pct).into_owned(), brand::fox_orange())
                } else {
                    (t!("bot.under_alert", pct = budget.soft_pct).into_owned(), theme.muted_foreground)
                };
                let alert_line = data
                    .alert
                    .map(|secs| t!("bot.alert_sent", date = short_date(&loomfox_core::time::local(secs).date), pct = budget.soft_pct).into_owned())
                    .unwrap_or_else(|| t!("bot.alerts_at", amount = cents(limit * budget.soft_pct as f64 / 100.0), pct = budget.soft_pct).into_owned());
                let pace = match pace_day(spent, limit, day, days) {
                    Some(_) if spent >= limit => t!("bot.reached", name = fox.name, limit = dollars(limit)).into_owned(),
                    Some(at) => t!(
                        "bot.pace_reaches",
                        name = fox.name,
                        limit = dollars(limit),
                        month = month_word(data.month.get(5..7).and_then(|m| m.parse::<usize>().ok()).unwrap_or(1)),
                        day = at
                    )
                    .into_owned(),
                    None if spent > 0.0 => t!("bot.pace_under", name = fox.name, limit = dollars(limit)).into_owned(),
                    None => String::new(),
                };
                let tick = budget.soft_pct.min(100) as f32 / 100.0;
                boxed(
                    titled(t!("bot.month_budget", month = month).to_string(), None, theme),
                    Some(div().text_xs().text_color(color).child(status).into_any_element()),
                    div()
                        .p_4()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_baseline()
                                .gap_2()
                                .child(div().text_2xl().font_weight(FontWeight::SEMIBOLD).child(cents(spent)))
                                .child(div().text_sm().text_color(theme.muted_foreground).child(
                                    t!("bot.of_left_resets", limit = cents(limit), left = cents((limit - spent).max(0.0)), month = next_month).to_string(),
                                )),
                        )
                        .child(
                            div()
                                .relative()
                                .child(Progress::new(budget.percent().min(100) as f32))
                                .child(div().absolute().top(px(-3.0)).left(gpui::relative(tick)).w(px(2.0)).h(px(14.0)).bg(theme.foreground)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_between()
                                .gap_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(alert_line)
                                .child(pace),
                        ),
                    theme,
                )
            },
            None => boxed(
                titled(t!("bot.month_budget", month = month).to_string(), None, theme),
                None,
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(div().text_2xl().font_weight(FontWeight::SEMIBOLD).child(cents(spent)))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(t!("bot.spent_in", month = month).to_string())),
                    )
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t!("bot.no_budget").to_string())),
                theme,
            ),
        };
        let label = |text: String| div().w(px(140.0)).flex_none().text_sm().text_color(theme.muted_foreground).child(text);
        let line = || div().flex().items_center().gap_3().px_4().py_2p5();
        let raise = fox.budget.map(|budget| usage::raise_past(budget.limit as f64 / 100.0, budget.used as f64 / 100.0));
        let raise_id = fox.id.clone();
        let monthly = line()
            .child(label(t!("bot.monthly_limit").into_owned()))
            .child(div().w(px(120.0)).flex_none().child(probed("worker-monthly", self.ws.monthly.clone())))
            .child(div().text_xs().text_color(theme.muted_foreground).child(SharedString::from("USD")))
            .children(raise.map(|raise| {
                // Raises and resumes at once, as on Needs you.
                probed(
                    "worker-raise",
                    link("worker-raise", t!("bot.raise_to", amount = dollars(raise)).to_string()).on_click(cx.listener(move |this, _, _, cx| {
                        this.raise_and_resume(&raise_id, raise, cx);
                        this.co.bot.data.replace(None);
                        this.rebase_bot_draft(cx);
                    })),
                )
            }));
        let per_task = line()
            .child(label(t!("bot.per_task_limit").into_owned()))
            .child(div().w(px(120.0)).flex_none().child(probed("worker-per-task", self.ws.per_task.clone())))
            .child(div().text_xs().text_color(theme.muted_foreground).child(SharedString::from("USD")));
        let edit = &self.co.bot.draft.edit;
        let mut limits = vec![monthly.into_any_element(), per_task.into_any_element()];
        if let (Some(soft_pct), Some(on_limit_now)) = (edit.alert, edit.on_limit) {
            let alert = line().child(label(t!("bot.alert_me_at").into_owned())).child(div().flex().flex_wrap().gap_2().children([50u64, 60, 70, 80, 90, 100].into_iter().map(|pct| {
                probed(
                    format!("worker-alert-{pct}"),
                    choice(("worker-alert", pct as usize), format!("{pct}%"), soft_pct == pct, theme).on_click(cx.listener(move |this, _, _, cx| {
                        this.co.bot.draft.edit.alert = Some(pct);
                        cx.notify();
                    })),
                )
            })));
            let stop = line().child(label(t!("bot.when_runs_out").into_owned())).child(div().flex().flex_wrap().gap_2().children(
                [
                    (OnLimit::Pause, t!("bot.pause_tell", name = fox.name).into_owned()),
                    (OnLimit::Ask, t!("bot.ask_first").into_owned()),
                    (OnLimit::KeepGoing, t!("bot.keep_going").into_owned()),
                ]
                .into_iter()
                .map(|(on_limit, words)| {
                    let key = on_limit.key();
                    probed(
                        format!("worker-stop-{key}"),
                        choice(("worker-stop", on_limit as usize), words, on_limit_now == on_limit, theme).on_click(cx.listener(move |this, _, _, cx| {
                            this.co.bot.draft.edit.on_limit = Some(on_limit);
                            cx.notify();
                        })),
                    )
                }),
            ));
            limits.push(alert.into_any_element());
            limits.push(stop.into_any_element());
        }
        let limits = boxed(titled(t!("bot.limits").to_string(), None, theme), None, div().py_1().child(rows(limits, theme)), theme);
        // What it asks you before doing, in Needs you.
        let asks = div()
            .p_4()
            .flex()
            .flex_wrap()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("worker-ask-", &bounds))
            .children(ASK_BEFORE.iter().enumerate().map(|(ix, (key, _))| {
                let on = edit.ask_before.contains(*key);
                let words = format!("bot.ask_{key}");
                pill_chip(("worker-ask", ix), t!(&words).into_owned(), on, theme).on_click(cx.listener(move |this, _, _, cx| {
                    let asks = &mut this.co.bot.draft.edit.ask_before;
                    if !asks.remove(*key) {
                        asks.insert(key.to_string());
                    }
                    cx.notify();
                }))
            }));
        let approvals = boxed(titled(t!("bot.asks_before").to_string(), Some(t!("bot.in_needs_you").into_owned()), theme), None, asks, theme);
        let mut right = div().flex().flex_col().gap_4();
        if let Some(company_budget) = &company.home.budget {
            let total = company.home.spend;
            let pct = if company_budget.monthly_usd > 0.0 { (total / company_budget.monthly_usd * 100.0).min(100.0) } else { 0.0 };
            right = right.child(boxed(
                titled(company.name.clone(), None, theme),
                None,
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(dollars(total)))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(t!("bot.of_this_month", amount = dollars(company_budget.monthly_usd)).to_string())),
                    )
                    // The company's spend, and this bot's share of it lit from the left.
                    .child({
                        let share = if company_budget.monthly_usd > 0.0 { (spent / company_budget.monthly_usd).clamp(0.0, 1.0) } else { 0.0 };
                        div()
                            .relative()
                            .h(px(6.0))
                            .rounded_full()
                            .bg(theme.border)
                            .overflow_hidden()
                            .child(div().absolute().top_0().left_0().h_full().w(gpui::relative(pct as f32 / 100.0)).bg(brand::fox_orange().opacity(0.45)))
                            .child(div().absolute().top_0().left_0().h_full().w(gpui::relative(share as f32)).bg(brand::fox_orange()))
                    })
                    .child(div().text_xs().text_color(theme.muted_foreground).child(
                        t!("bot.share_of_company", name = fox.name, spent = cents(spent), left = dollars((company_budget.monthly_usd - total).max(0.0))).to_string(),
                    )),
                theme,
            ));
        }
        let past: Vec<AnyElement> = data
            .past
            .iter()
            .take(6)
            .map(|(month, usd)| {
                div()
                    .flex()
                    .items_center()
                    .px_4()
                    .h(px(40.0))
                    .text_sm()
                    .child(div().flex_1().child(if month.get(..4) == data.month.get(..4) {
                        month_name(month).to_string()
                    } else {
                        format!("{} {}", month_name(month), month.get(..4).unwrap_or_default())
                    }))
                    .child(div().font_weight(FontWeight::MEDIUM).child(cents(*usd)))
                    .into_any_element()
            })
            .collect();
        if !past.is_empty() {
            right = right.child(boxed(titled(t!("bot.past_months").to_string(), None, theme), None, rows(past, theme), theme));
        }
        columns(div().flex().flex_col().gap_4().child(summary).child(limits).child(approvals), right)
    }
}

/// The two columns most tabs use: a wide one, and a narrow one at the right.
/// The workflow run a dispatch was a step of: the workflow, the run, its number ("#4") and the
/// step as the run took it.
struct FromWorkflow<'a> {
    workflow: &'a Workflow,
    run: &'a workflow_run::Run,
    number: usize,
    step: &'a workflow_run::StepRun,
}

impl FromWorkflow<'_> {
    /// "Ship weekly video #4".
    fn label(&self) -> String {
        format!("{} #{}", self.workflow.name, self.number)
    }
}

/// Which workflow run dispatch `n` was a step of, if any.
fn from_workflow<'a>(
    workflows: &'a [Workflow],
    runs: &'a HashMap<String, Vec<workflow_run::Run>>,
    n: u32,
) -> Option<FromWorkflow<'a>> {
    workflows.iter().find_map(|workflow| {
        let list = runs.get(&workflow.id)?;
        list.iter().find_map(|run| {
            let step = run.steps.iter().find(|step| step.dispatch == Some(n))?;
            Some(FromWorkflow { workflow, run, number: workflow_run::number(list, &run.id)?, step })
        })
    })
}

/// "Sonnet 5.5": the price list's name less "Claude", else the id as written.
fn model_name(model: &str) -> String {
    usage::price(model).map(|price| price.name.trim_start_matches("Claude ").to_string()).unwrap_or_else(|| model.to_string())
}

/// Identity's "This month": "14 tasks done · 92% approved first time".
fn month_line(done: usize, first_time: usize) -> String {
    let tasks = crate::i18n::count(done, "bot.month_tasks");
    if done == 0 {
        return tasks;
    }
    t!("bot.month_first", tasks = tasks, pct = (first_time * 100 + done / 2) / done).into_owned()
}

/// How many of a month's `days` Costs draws and averages over: up to today in this month
/// (`today` its day, from 1), every day in a past one.
fn cost_days(days: usize, today: Option<usize>) -> usize {
    match today {
        Some(today) => today.clamp(1, days.max(1)),
        None => days.max(1),
    }
}

fn columns(left: impl IntoElement, right: impl IntoElement) -> AnyElement {
    columns_at(left, right, 340.0)
}

/// [`columns`] with the right one `width` wide: Connectors' is 300, as on its board.
fn columns_at(left: impl IntoElement, right: impl IntoElement, width: f32) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap_4()
        .child(div().flex_1().min_w_0().child(left))
        .child(div().w(px(width)).flex_none().child(right))
        .into_any_element()
}

/// Two columns, the left a little wider.
fn halves(left: impl IntoElement, right: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap_4()
        .child(div().flex_1().min_w_0().child(left))
        .child(div().w(px(420.0)).flex_none().min_w_0().child(right))
        .into_any_element()
}

/// Connectors' Last used column.
const LAST_USED_W: f32 = 120.0;

/// A connector call in words: "Generate image: 4 images for Ep 16" for `generate_image`.
fn tool_words(tool: &str, target: Option<&str>) -> String {
    let words = tool.replace(['_', '-'], " ");
    let mut chars = words.chars();
    let words = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    };
    match target {
        Some(target) => format!("{words}: {target}"),
        None => words,
    }
}

/// Where a connector's server is: its URL, or the command it runs.
fn where_line(connector: &Connector) -> String {
    if !connector.url.is_empty() {
        connector.url.clone()
    } else if connector.local {
        t!("bot.runs_here").into_owned()
    } else {
        connector.command.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dispatch_finds_the_workflow_run_it_was_a_step_of() {
        let workflow = Workflow { id: "weekly".into(), name: "Ship weekly video".into(), ..Workflow::default() };
        let step = |step: usize, dispatch: u32| workflow_run::StepRun { step, dispatch: Some(dispatch), report: format!("step {step}"), ..Default::default() };
        // Newest first, as workflow_run::list gives them.
        let runs = HashMap::from([(
            "weekly".to_string(),
            vec![
                workflow_run::Run { id: "r2".into(), slot: Some("2026-12-11 09:00".into()), steps: vec![step(0, 7), step(1, 9)], ..Default::default() },
                workflow_run::Run { id: "r1".into(), steps: vec![step(0, 3)], ..Default::default() },
            ],
        )]);
        let workflows = [workflow];
        let found = from_workflow(&workflows, &runs, 9).expect("dispatch 9 is a step");
        assert_eq!((found.label(), found.run.id.as_str(), found.step.report.as_str()), ("Ship weekly video #2".to_string(), "r2", "step 1"));
        assert_eq!(from_workflow(&workflows, &runs, 3).map(|found| found.label()), Some("Ship weekly video #1".to_string()));
        assert!(from_workflow(&workflows, &runs, 4).is_none());
        assert!(from_workflow(&[], &runs, 9).is_none());
    }

    #[test]
    fn costs_draw_this_month_up_to_today_and_a_past_month_whole() {
        assert_eq!(cost_days(31, Some(12)), 12);
        assert_eq!(cost_days(30, None), 30);
        assert_eq!(cost_days(28, Some(40)), 28);
        assert_eq!(cost_days(0, None), 1);
        assert_eq!(cost_days(31, Some(0)), 1);
    }

    #[test]
    fn what_a_bot_may_do_lists_only_its_permissions() {
        // Connectors are on Connectors and what it asks before on Budget: one tab each.
        let rules = may_do(false, false);
        let labels: Vec<(&str, bool)> = rules.iter().map(|rule| (rule.label.as_str(), rule.on)).collect();
        assert_eq!(labels, [("Propose new bots", false), ("Publish without asking", false)]);
        assert_eq!(rules[0].key, "may_propose_foxes");
        assert_eq!(rules[1].key, "may_publish_without_asking");
        assert!(may_do(true, true).iter().all(|rule| rule.on));
    }

    #[test]
    fn a_rule_switched_off_switches_back_on() {
        use crate::shell::pages::bot_draft::{Values, apply};
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path();
        std::fs::create_dir_all(company.join("foxes/wren")).unwrap();
        std::fs::write(company.join("foxes/wren/fox.toml"), "name = \"Wren\"\n").unwrap();
        let read = || {
            let values = Values::read(company, "wren").unwrap();
            (values.may_propose_foxes, values.may_publish_without_asking, values.ask_before.into_iter().collect::<Vec<_>>())
        };
        assert_eq!(read(), (true, false, Vec::<String>::new()));
        for on in [false, true] {
            let saved = Values::read(company, "wren").unwrap();
            let mut edit = saved.clone();
            edit.may_propose_foxes = on;
            edit.may_publish_without_asking = !on;
            if on {
                edit.ask_before.remove("merge");
            } else {
                edit.ask_before.insert("merge".to_string());
            }
            apply(company, "wren", &saved, &edit, true).unwrap();
            let asks = if on { Vec::new() } else { vec!["merge".to_string()] };
            assert_eq!(read(), (on, !on, asks), "switched {}", if on { "back on" } else { "off" });
        }
    }

    #[test]
    fn pace_says_the_day_a_budget_runs_out() {
        assert_eq!(pace_day(30.0, 60.0, 10, 31), Some(20));
        assert_eq!(pace_day(10.0, 60.0, 10, 31), None);
        assert_eq!(pace_day(61.0, 60.0, 10, 31), Some(10));
        assert_eq!(pace_day(0.0, 60.0, 10, 31), None);
        assert_eq!(pace_day(5.0, 0.0, 10, 31), None);
    }

    fn event(ts: &str, verb: &str, task: &str, fox: &str) -> activity::Event {
        activity::Event {
            ts: ts.into(),
            by: "GOD".into(),
            verb: verb.into(),
            task: Some(task.into()),
            title: None,
            fox: Some(fox.into()),
            detail: None,
            ..activity::Event::default()
        }
    }

    #[test]
    fn done_tasks_count_the_month_and_those_approved_first_time() {
        let events = [
            event("2026-11-28T09:00:00Z", verb::REVIEW, "KTS-1", "wren"),
            event("2026-11-30T09:00:00Z", verb::DONE, "KTS-1", "wren"),
            // Sent back once: two reviews.
            event("2026-12-02T09:00:00Z", verb::REVIEW, "KTS-2", "wren"),
            event("2026-12-03T09:00:00Z", verb::REVIEW, "KTS-2", "wren"),
            event("2026-12-04T09:00:00Z", verb::DONE, "KTS-2", "wren"),
            event("2026-12-05T09:00:00Z", verb::REVIEW, "KTS-3", "wren"),
            event("2026-12-06T09:00:00Z", verb::DONE, "KTS-3", "wren"),
            event("2026-12-06T10:00:00Z", verb::DONE, "KTS-4", "fern"),
        ];
        let (month, first, done) = done_tasks(&events, "wren", "2026-12-01T00:00:00Z");
        assert_eq!((month, first), (2, 1));
        assert_eq!(done.len(), 3);
        assert!(done["KTS-1"].1 && !done["KTS-2"].1 && done["KTS-3"].1);
        assert_eq!(month_line(month, first), "2 tasks done · 50% approved first time");
        assert_eq!(month_line(0, 0), "0 tasks done");
        assert_eq!(month_line(1, 1), "1 task done · 100% approved first time");
    }

    #[test]
    fn connector_use_reads_mcp_calls_by_connector() {
        let call = |at: u64, tool: &str, target: Option<&str>| usage::Step {
            at,
            tool: tool.into(),
            target: target.map(str::to_string),
            ..usage::Step::default()
        };
        let calls = [
            call(100, "mcp__higgsfield__generate_image", Some("4 images")),
            call(50, "mcp__higgsfield__generate_image", None),
            call(300, "Read", Some("SOUL.md")),
            call(200, "mcp__gdrive__upload", Some("ep16.zip")),
        ];
        let used = ConnectorUse::from_calls(calls.iter().map(|call| (call, Some("4"))), 80, 2);
        assert_eq!(used.by_connector["higgsfield"], (1, 100));
        assert_eq!(used.by_connector["gdrive"], (1, 200));
        assert!(!used.by_connector.contains_key("Read"));
        let recent: Vec<(u64, &str)> = used.recent.iter().map(|(at, id, ..)| (*at, id.as_str())).collect();
        assert_eq!(recent, [(200, "gdrive"), (100, "higgsfield")]);
        assert_eq!(tool_words("generate_image", Some("4 images")), "Generate image: 4 images");
        assert_eq!(tool_words("upload", None), "Upload");
    }

    #[test]
    fn task_lines_say_more_than_the_badge() {
        let now = 10_000;
        assert_eq!(task_line(&TaskState::Working { detail: None }, Some(now - 720), None, "", "Piper’s", now).as_deref(), Some("Working · 12m"));
        assert_eq!(task_line(&TaskState::Interrupted { since: now - 7200 }, None, None, "", "your", now).as_deref(), Some("Interrupted 2h ago"));
        assert_eq!(task_line(&TaskState::Review, None, None, "", "Piper’s", now).as_deref(), Some("Waiting for Piper’s review"));
        let line = task_line(&TaskState::Done, None, Some((1_765_000_000, true)), "", "your", now).unwrap();
        assert!(line.starts_with("Done ") && line.ends_with(" · approved first time"), "{line}");
        assert_eq!(task_line(&TaskState::Queued, None, None, "", "your", now), None);
        assert!(state_rank(&TaskState::Working { detail: None }) < state_rank(&TaskState::NeedsYou { question: String::new(), since: 0 }));
        assert!(state_rank(&TaskState::Review) < state_rank(&TaskState::Done));
        assert!(state_rank(&TaskState::Queued) < state_rank(&TaskState::Review));
    }

    #[test]
    fn soul_lines_mark_headings_and_comments() {
        assert_eq!(soul_line_kind("## How I work"), SoulLine::Heading);
        assert_eq!(soul_line_kind("<!-- How Fern talks -->"), SoulLine::Comment);
        assert_eq!(soul_line_kind("- Short."), SoulLine::Text);
    }

    #[test]
    fn tabs_parse_by_first_word_and_formats_read_short() {
        assert_eq!(BotTab::ALL.map(BotTab::label)[1], "Skills & memories");
        assert_eq!(took(724), "12m 04s");
        assert_eq!(took(3960), "1h 06m");
        assert_eq!(tokens(2_100_000), "2.1M");
        assert_eq!(short_date("2026-12-09"), "Dec 9");
    }
}
