//! Home once the company has work: the goal line, a banner for a worker near its budget, the
//! Tasks card (a status bar, then the open tasks with who, the latest word, a status and the
//! one thing to do), and on the right four tiles, Needs you and Recent activity. The ideas come
//! from Paperclip's dashboard; none of its code is used.

use gpui::{AnyElement, Context, Div, FontWeight, Hsla, SharedString, Window, div, prelude::*, px};
use loomfox_core::activity::{Event, verb};
use loomfox_core::approval::{Kind, Status};
use loomfox_core::fox::GOD;
use loomfox_core::task::TaskStatus;
use loomfox_core::task_state::Badge;

use crate::shell::templates::companies::{Need, NeedAction, Page, WorkerState, dollars, limit_usd, month_name, probed_wide, quiet};
use crate::shell::pages::onboarding::probed;
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::tokens::brand;
use crate::data::{CompanyView, FoxView, RunView, TaskRow, WorktreeRow};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// Where a task stands on Home: its [`TaskState`](loomfox_core::task_state::TaskState) sorted
/// into the status bar's groups. Backlog is Queued with no one on it; held is a state that needs
/// you, failed or was cut off (its word is its badge's); waiting is a task waiting on other work;
/// paused, its bot's pause. Every word and colour is a task-state token's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::shell) enum Flow {
    Held(Badge),
    Review,
    Doing,
    /// Doing, with no agent session running on it: quiet, not Working's amber.
    Started,
    Waiting,
    Paused,
    Todo,
    Backlog,
    Done,
}

impl Flow {
    /// The status bar's groups, in order. Backlog counts with Todo: both are Queued.
    pub(in crate::shell) const BAR: [Flow; 10] = [
        Flow::Todo,
        Flow::Doing,
        Flow::Started,
        Flow::Review,
        Flow::Held(Badge::NeedsYou),
        Flow::Held(Badge::Interrupted),
        Flow::Held(Badge::Failed),
        Flow::Waiting,
        Flow::Paused,
        Flow::Done,
    ];

    /// Where a state goes, for a task in `status`; `assigned`: a bot is on it.
    pub(in crate::shell) fn of(state: &loomfox_core::task_state::TaskState, status: TaskStatus, assigned: bool, now: u64) -> Flow {
        use loomfox_core::task_state::TaskState;
        if let Some(badge) = state.face(now).badge {
            return Flow::Held(badge);
        }
        match state {
            TaskState::Done => Flow::Done,
            TaskState::Review => Flow::Review,
            TaskState::WaitingOn { .. } => Flow::Waiting,
            TaskState::Paused { .. } => Flow::Paused,
            _ => match status {
                TaskStatus::Done | TaskStatus::Discarded => Flow::Done,
                TaskStatus::Review => Flow::Review,
                // Working's amber only while a session runs (its hooks, transcript and process,
                // as the state reads them), so the count matches the bots at work.
                TaskStatus::Doing if matches!(state, TaskState::Working { .. } | TaskState::Monitoring { .. }) => Flow::Doing,
                TaskStatus::Doing => Flow::Started,
                TaskStatus::Todo if assigned => Flow::Todo,
                TaskStatus::Todo => Flow::Backlog,
            },
        }
    }

    /// Its group in the status bar.
    pub(in crate::shell) fn in_bar(self) -> Flow {
        if self == Flow::Backlog { Flow::Todo } else { self }
    }

    /// Its task-state shape.
    pub(in crate::shell) fn glyph(self) -> Glyph {
        match self {
            Flow::Backlog | Flow::Todo | Flow::Started => Glyph::Queued,
            Flow::Doing => Glyph::Working,
            Flow::Review => Glyph::Review,
            Flow::Held(Badge::NeedsYou) => Glyph::NeedsYou,
            Flow::Held(Badge::Interrupted) => Glyph::Interrupted,
            Flow::Held(Badge::Failed) => Glyph::Failed,
            Flow::Waiting => Glyph::WaitingOn,
            Flow::Paused => Glyph::Paused,
            Flow::Done => Glyph::Done,
        }
    }

    /// Its word in the app's language: its shape's ("Queued", "Working", "Needs you").
    pub(in crate::shell) fn label(self) -> SharedString {
        if self == Flow::Started {
            return t!("session.face.doing").into();
        }
        self.glyph().label()
    }

    /// Its colour in the bar: its shape's. The quiet groups share the grey, each a shade
    /// lighter, so they still part.
    pub(in crate::shell) fn color(self) -> Hsla {
        match self {
            Flow::Waiting => brand::quiet().opacity(0.75),
            Flow::Paused => brand::quiet().opacity(0.5),
            other => other.glyph().tint(),
        }
    }

    /// "3 queued", "2 need you", "1 waiting": lower case, as it runs on in a line.
    pub(in crate::shell) fn counted(self, n: usize) -> String {
        match self {
            Flow::Held(loomfox_core::task_state::Badge::NeedsYou) if n != 1 => t!("home.need_you_n", count = n).into_owned(),
            Flow::Waiting => t!("home.waiting_n", count = n).into_owned(),
            other => t!("home.flow_n", count = n, word = other.label().to_lowercase()).into_owned(),
        }
    }

    /// The legend's text colour: the quiet ones stay muted.
    fn text(self, theme: &Theme) -> Hsla {
        match self {
            Flow::Done => theme.foreground,
            other if other.glyph().quiet() => theme.muted_foreground,
            other => other.color(),
        }
    }
}

/// Where a task sits in Home's list: what is moving first (working, then in review), then
/// what waits on you or on other work, then what hasn't started.
pub(in crate::shell) fn home_rank(flow: Flow) -> u8 {
    match flow {
        Flow::Doing => 0,
        Flow::Started => 1,
        Flow::Review => 2,
        Flow::Held(_) => 3,
        Flow::Waiting => 4,
        Flow::Paused => 5,
        Flow::Todo => 6,
        Flow::Backlog => 7,
        Flow::Done => 8,
    }
}

/// The page of the company's only visible project, if it has just one.
fn sole_project_page(company: &CompanyView) -> Option<Page> {
    let mut visible = company.projects.iter().filter(|project| !project.hidden);
    let only = visible.next()?;
    visible.next().is_none().then(|| Page::Project(only.id.clone()))
}

/// A task as Home shows it.
pub(in crate::shell) struct HomeTask<'a> {
    pub row: &'a WorktreeRow,
    pub task: &'a TaskRow,
    pub flow: Flow,
    /// Its live session, if one is running or asking.
    pub run: Option<&'a RunView>,
    /// When anything last happened to it (Unix seconds); 0 if unknown.
    pub updated: u64,
    /// Where it stands: its session's state, else what its status and dates say.
    pub state: loomfox_core::task_state::TaskState,
}

/// The company's tasks with where each stands, the ones needing a hand first.
pub(in crate::shell) fn home_tasks(company: &CompanyView, now: u64) -> Vec<HomeTask<'_>> {
    let mut out: Vec<HomeTask> = company
        .task_rows()
        .filter_map(|row| {
            let task = row.task.as_ref()?;
            if task.status == TaskStatus::Discarded || task.archived {
                return None;
            }
            let project = company.projects.get(row.project).map(|project| project.id.as_str()).unwrap_or_default();
            let run = task_run(company, project, &task.key);
            let updated = loomfox_core::time::parse_rfc3339(&task.updated).unwrap_or(0).max(run.map_or(0, |run| run.last));
            let state = task_state(company, task, row.fox.as_deref(), run, now);
            let flow = Flow::of(&state, task.status, row.fox.is_some(), now);
            Some(HomeTask { row, task, flow, run, updated, state })
        })
        .collect();
    let quiet = |item: &HomeTask| matches!(item.state, loomfox_core::task_state::TaskState::Unverified { .. });
    out.sort_by_key(|item| (item.flow, !quiet(item), std::cmp::Reverse(item.updated)));
    out
}

/// A task's live session on `project` (a project's id), if one is running or asking.
pub(in crate::shell) fn task_run<'a>(company: &'a CompanyView, project: &str, key: &str) -> Option<&'a RunView> {
    company.home.runs.iter().find(|run| run.project == project && run.task_key.as_deref() == Some(key))
}

/// What holds a task up besides its session: its `blocked` (a bot by its name), its
/// dependencies not yet done, and its bot's pause (a budget stop is one too).
pub(in crate::shell) fn holds(company: &CompanyView, task: &TaskRow, fox: Option<&str>) -> loomfox_core::task_state::Holds {
    let blocked = task.blocked.clone().map(|mut blocked| {
        if !loomfox_core::task_state::by_you(&blocked.by)
            && let Some(bot) = company.profile(&blocked.by)
        {
            blocked.by = bot.name.clone();
        }
        blocked
    });
    let open_deps = task
        .deps
        .iter()
        .filter(|dep| {
            !company.task_rows().filter_map(|row| row.task.as_ref()).any(|other| {
                other.id.as_ref() == Some(*dep) && matches!(other.status, TaskStatus::Done | TaskStatus::Discarded)
            })
        })
        .cloned()
        .collect();
    let paused = fox.and_then(|id| company.profile(id)).and_then(|fox| {
        fox.paused_reason.clone().or_else(|| crate::shell::templates::companies::over_budget(fox).then(|| "budget".to_string()))
    });
    loomfox_core::task_state::Holds { blocked, open_deps, paused }
}

/// Where a task stands, the one answer every Company surface shows: its live session's state
/// (`run`), else what its status, dates and [`holds`] say. `fox`: the bot on it.
pub(in crate::shell) fn task_state(
    company: &CompanyView,
    task: &TaskRow,
    fox: Option<&str>,
    run: Option<&RunView>,
    now: u64,
) -> loomfox_core::task_state::TaskState {
    let holds = holds(company, task, fox);
    match run {
        Some(run) if task.status != TaskStatus::Done => run.state.clone().held_by(&holds),
        _ => {
            let updated = loomfox_core::time::parse_rfc3339(&task.updated).unwrap_or(0).max(run.map_or(0, |run| run.last));
            loomfox_core::task_state::for_task(task.status, &[], &holds, updated, 0, now)
        },
    }
}

/// [`task_state`] of a task by its short id ("KTS-4"), wherever it is in the company.
pub(in crate::shell) fn state_of_id(company: &CompanyView, id: &str, now: u64) -> Option<loomfox_core::task_state::TaskState> {
    let row = company.task_rows().find(|row| row.task.as_ref().is_some_and(|task| task.id.as_deref() == Some(id)))?;
    state_of_row(company, row, now)
}

/// [`task_state`] of a row's task.
pub(in crate::shell) fn state_of_row(company: &CompanyView, row: &WorktreeRow, now: u64) -> Option<loomfox_core::task_state::TaskState> {
    let task = row.task.as_ref()?;
    let project = company.projects.get(row.project).map(|project| project.id.as_str()).unwrap_or_default();
    Some(task_state(company, task, row.fox.as_deref(), task_run(company, project, &task.key), now))
}

/// [`task_state`] for a task listed anywhere (a sub-task, a related task, a channel's card):
/// its row (project and bot) found from the row it is in, else by its short id.
pub(in crate::shell) fn row_state(company: &CompanyView, task: &TaskRow, now: u64) -> loomfox_core::task_state::TaskState {
    company
        .task_rows()
        .find(|row| row.task.as_ref().is_some_and(|other| std::ptr::eq(other, task)))
        .and_then(|row| state_of_row(company, row, now))
        .or_else(|| task.id.as_deref().and_then(|id| state_of_id(company, id, now)))
        .unwrap_or_else(|| task_state(company, task, None, None, now))
}

/// What an open task waits on, in words, or None when nothing holds it: its session asking
/// you, the task marked waiting on someone, or a task it depends on that isn't done.
pub(in crate::shell) fn waits_on(company: &CompanyView, task: &TaskRow, run: Option<&RunView>) -> Option<String> {
    if matches!(task.status, TaskStatus::Done | TaskStatus::Discarded | TaskStatus::Review) {
        return None;
    }
    if let Some(run) = run.filter(|run| run.needs_you) {
        let now = loomfox_core::time::now_secs();
        return Some(match &run.state {
            loomfox_core::task_state::TaskState::NeedsYou { question, .. } if !question.is_empty() => question.clone(),
            loomfox_core::task_state::TaskState::NeedsYou { .. } => t!("home.asking_you").into_owned(),
            state => crate::i18n::state_line(state, now),
        });
    }
    let holds = holds(company, task, None);
    if let Some(blocked) = &holds.blocked {
        if !blocked.reason.is_empty() {
            return Some(blocked.reason.clone());
        }
        if loomfox_core::task_state::by_you(&blocked.by) {
            return Some(t!("home.waiting_on_you").into_owned());
        }
        return Some(t!("home.waiting_on", who = blocked.by).into_owned());
    }
    // Only a task not yet started waits on its dependencies: one under way has moved past them.
    (task.status == TaskStatus::Todo && !holds.open_deps.is_empty()).then(|| t!("home.waiting_on", who = holds.open_deps.join(", ")).into_owned())
}

/// The local clock's offset from UTC, in seconds.
pub(in crate::shell) fn local_offset(at: u64) -> i64 {
    loomfox_core::time::local_offset(at)
}

/// A day relative to now, in local time: "today", "tomorrow", "yesterday", "Tue" within the
/// week, else "Dec 18".
pub(in crate::shell) fn day_word(secs: u64, now: u64) -> String {
    day_word_at(secs, now, local_offset(now))
}

pub(in crate::shell) fn day_word_at(secs: u64, now: u64, offset: i64) -> String {
    let day = |at: u64| (at as i64 + offset).div_euclid(86_400);
    let (then, today) = (day(secs), day(now));
    match then - today {
        0 => t!("time.today").into_owned(),
        1 => t!("time.tomorrow").into_owned(),
        -1 => t!("time.yesterday_lower").into_owned(),
        2..=6 => {
            // Day 0 of the Unix epoch was a Thursday.
            let key = format!("time.weekday_{}", then.rem_euclid(7));
            t!(&key).into_owned()
        },
        _ => {
            let (date, _) = loomfox_core::time::civil((then * 86_400).max(0) as u64);
            let month: usize = date[5..7].parse::<usize>().unwrap_or(1).clamp(1, 12);
            let key = format!("time.month_{month}");
            t!("time.month_day", month = t!(&key), day = date[8..10].trim_start_matches('0')).into_owned()
        },
    }
}

/// Where an activity line's task id goes, while the line is cut around it.
const TASK_MARK: &str = "\u{1}";

/// "Sam started ALX-4", as parts: plain text, then the task's id in the mono face, then the rest.
pub(in crate::shell) fn event_words(event: &Event, name_of: &dyn Fn(&str) -> String) -> (String, Option<String>, String) {
    let by = name_of(&event.by);
    let fox = event.fox.as_deref().map(name_of);
    let worker = fox.clone().unwrap_or_else(|| by.clone());
    let task = event.task.clone().or_else(|| event.title.clone());
    let detail = event.detail.clone().unwrap_or_default();
    // A verb's line has the task's id in it as %{task}, cut there into the words before and
    // after it: Korean puts the verb after the id ("Sam · ALX-4 시작").
    let around = |verb: &str, task: Option<String>, extra: &str| {
        let key = format!("act.{verb}");
        let line = t!(&key, by = by, worker = worker, detail = detail, extra = extra, task = TASK_MARK).into_owned();
        let (pre, post) = line.split_once(TASK_MARK).unwrap_or((line.as_str(), ""));
        (pre.to_string(), task, post.to_string())
    };
    let whole = |verb: &str, extra: &str| {
        let key = format!("act.{verb}");
        (t!(&key, by = by, worker = worker, detail = detail, extra = extra).into_owned(), None, String::new())
    };
    // Moves you made (`by` GOD) name you, not the bot. `event` is as `Event::shown` gives it: a
    // line that says it is yours but isn't kept as yours has no `by`, and names no one.
    let yours = event.by == GOD;
    let nobodys = event.by.is_empty();
    let status_word = match event.verb.as_str() {
        verb::STARTED => Some(t!("act.status_doing")),
        verb::REVIEW => Some(t!("act.status_review")),
        verb::DONE => Some(t!("act.status_done")),
        verb::TODO => Some(t!("act.status_todo")),
        _ => None,
    };
    if yours && event.detail.as_deref() == Some(loomfox_core::activity::PHONE)
        && let Some(status) = status_word
    {
        return around("moved_phone", task, &status);
    }
    if yours && event.detail.as_deref() == Some(loomfox_core::activity::TERMINAL)
        && let Some(status) = status_word
    {
        return around("moved_terminal", task, &status);
    }
    match event.verb.as_str() {
        verb::CREATED => around("created", task, ""),
        verb::STARTED if yours && fox.is_some() => around("started_by", task, ""),
        verb::STARTED if nobodys => around("started_none", task, ""),
        verb::STARTED => around("started", task, ""),
        verb::REVIEW if yours => around("review_by", task, ""),
        verb::REVIEW if nobodys => around("review_none", task, ""),
        verb::REVIEW => around("review", task, ""),
        verb::DONE => around("done", task, ""),
        verb::DISCARDED => around("discarded", task, ""),
        verb::DELETED => around("deleted", task, ""),
        verb::UNDELETED => around("undeleted", task, ""),
        verb::TODO => around("todo", task, ""),
        verb::ASSIGNED => match &fox {
            Some(fox) => around("assigned", task, fox),
            None => around("unassigned", task, ""),
        },
        verb::EDITED if detail == "title" => around("renamed", task, ""),
        verb::EDITED => around("edited", task, ""),
        verb::ASKED => around("asked", task, ""),
        verb::STOPPED => around("stopped", task, ""),
        verb::INTERRUPTED => around("interrupted", task, ""),
        verb::FAILED if detail.is_empty() => around("failed", task, ""),
        verb::FAILED => around("failed_why", task, ""),
        verb::HIRE_PROPOSED => whole("hire_proposed", ""),
        verb::HIRED => whole("hired", ""),
        verb::REMOVED => whole("removed", ""),
        verb::BUDGET_ALERT => whole("budget_alert", ""),
        verb::BUDGET_PAUSED if detail.is_empty() => whole("budget_paused", ""),
        verb::BUDGET_PAUSED => whole("budget_paused_at", ""),
        verb::WORKFLOW_MISSED => whole("workflow_missed", &event.title.clone().unwrap_or_default()),
        verb::RATED => {
            let rating = match detail.split_once(' ').map(|(word, _)| word) {
                Some("good") => "good",
                Some("bad") => "bad",
                _ => "unrated",
            };
            match task {
                Some(task) => around(&format!("rated_{rating}"), Some(task), ""),
                None => whole(&format!("rated_direct_{rating}"), ""),
            }
        },
        verb::RESTORED => around("restored", task, detail.split_whitespace().next().unwrap_or_default()),
        verb::RETRIED if task.is_none() => whole("retried_direct", ""),
        verb::RETRIED => around("retried", task, ""),
        verb::UNRESTORED => around("unrestored", task, ""),
        other => (format!("{by} {other} "), task, String::new()),
    }
}

impl Shell {
    /// The first open goal with how many of its tasks are done.
    pub(in crate::shell) fn open_goal<'a>(&self, company: &'a CompanyView) -> Option<(&'a loomfox_core::goal::Goal, usize, usize)> {
        let goal = company.home.goals.iter().find(|goal| !goal.done)?;
        let tasks: Vec<&TaskRow> = company
            .task_rows()
            .filter_map(|row| row.task.as_ref())
            .filter(|task| task.goal == Some(goal.n) && task.status != TaskStatus::Discarded)
            .collect();
        let done = tasks.iter().filter(|task| task.status == TaskStatus::Done).count();
        Some((goal, done, tasks.len()))
    }

    /// "Goal: Launch the ceramics shop · 1 of 8 tasks done", with Edit brief.
    pub(in crate::shell) fn goal_line(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let (goal, done, total) = self.open_goal(company)?;
        let progress = if total > 0 { t!("home.goal_progress", done = done, total = total).into_owned() } else { String::new() };
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .text_size(px(13.5))
                .text_color(theme.muted_foreground)
                .child(target_icon(13.0))
                .child(div().flex_none().child(t!("home.goal")))
                .child(div().min_w_0().truncate().text_color(theme.foreground).child(goal.title.clone()))
                .when(!progress.is_empty(), |this| this.child(div().flex_none().child(progress.trim_start().to_string())))
                .when(self.ceo().is_some(), |this| {
                    this.child(probed(
                        "home-edit-brief",
                        div()
                            .id("home-edit-brief")
                            .flex_none()
                            .text_color(brand::apricot())
                            .cursor_pointer()
                            .hover(|this| this.text_color(brand::fox_orange()))
                            .child(t!("home.edit_brief"))
                            .on_click(cx.listener(|this, _, _, cx| this.edit_ceo_brief(cx))),
                    ))
                }),
        )
    }

    /// One banner for each worker past its soft alert but not stopped yet.
    pub(in crate::shell) fn budget_alerts(
        &self,
        states: &[(&FoxView, WorkerState)],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        states
            .iter()
            .filter(|(_, state)| !matches!(state, WorkerState::Paused | WorkerState::OverBudget | WorkerState::Pending))
            .filter_map(|(fox, _)| {
                let budget = fox.budget.filter(|budget| budget.limit > 0)?;
                let pct = budget.used * 100 / budget.limit;
                (pct >= budget.soft_pct.max(1) && pct < 100).then_some((fox, budget, pct))
            })
            .enumerate()
            .map(|(ix, (fox, budget, pct))| {
                let limit = budget.limit as f64 / 100.0;
                let raise = loomfox_core::usage::suggested_raise(limit);
                let then = match budget.on_limit {
                    loomfox_core::usage::OnLimit::Pause => t!("home.limit_pause", name = fox.name).into_owned(),
                    loomfox_core::usage::OnLimit::Ask => t!("home.limit_ask", name = fox.name).into_owned(),
                    loomfox_core::usage::OnLimit::KeepGoing => t!("home.limit_keep", name = fox.name).into_owned(),
                };
                let id = fox.id.clone();
                let see = Button::new(("alert-spend", ix), t!("home.see_spend"))
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(|this, _, _, cx| this.go(Page::Spend, cx)));
                let raise_button = crate::shell::pages::onboarding::chalk_button(
                    ("alert-raise", ix),
                    t!("home.raise_to", usd = dollars(raise)).into_owned(),
                    cx.listener(move |this, _, _, cx| this.raise_budget(&id, raise, cx)),
                )
                .h(px(32.0))
                .px_4()
                .text_sm();
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px(px(14.0))
                    .py(px(9.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(gpui::rgb(0x5a4630))
                    .bg(gpui::rgb(0x1d1711))
                    .child(crate::tokens::icons::icon(crate::tokens::icons::TRIANGLE_ALERT).size(px(16.0)).flex_none().text_color(brand::fox_orange()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t!("home.at_pct", name = fox.name, pct = pct, usd = dollars(limit))),
                            )
                            .child(div().text_color(theme.muted_foreground).child(then)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .gap_2()
                            .child(probed(format!("alert-spend-{ix}"), see))
                            .child(probed(format!("alert-raise-{ix}"), raise_button)),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// Raises worker `id`'s monthly budget to `usd`.
    fn raise_budget(&mut self, id: &str, usd: f64, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        self.co.error = loomfox_core::fox::set_monthly_budget(&company, id, usd).err();
        self.reload(cx);
        cx.notify();
    }

    /// Tasks: the status bar and legend, then the open tasks.
    pub(in crate::shell) fn tasks_card(&self, company: &CompanyView, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut tasks = home_tasks(company, now);
        // Stable: within a group the order home_tasks gave stays.
        // A run with no word for a while goes after the ones still reporting.
        tasks.sort_by_key(|item| (home_rank(item.flow), matches!(item.state, loomfox_core::task_state::TaskState::Unverified { .. })));
        let count = |flow: Flow| tasks.iter().filter(|item| item.flow.in_bar() == flow).count();
        let bar = div().flex().h(px(7.0)).rounded(px(7.0)).overflow_hidden().gap(px(2.0)).children(
            Flow::BAR.into_iter().filter(|flow| count(*flow) > 0).map(|flow| {
                div().flex_grow(count(flow) as f32).flex_basis(px(0.0)).bg(flow.color())
            }),
        );
        let legend = div().flex().flex_wrap().gap(px(14.0)).text_xs().font_features(crate::tokens::fonts::numeric()).children(
            Flow::BAR
                .into_iter()
                .filter(|flow| count(*flow) > 0)
                .map(|flow| div().text_color(flow.text(theme)).child(flow.counted(count(flow)))),
        );
        let name_of = |id: &str| company.fox_name(id);
        // Folders from before tasks have no id: one row per worker says how many there are.
        let mut legacy: Vec<(Option<String>, Vec<std::path::PathBuf>)> = Vec::new();
        for item in tasks.iter().filter(|item| item.task.legacy && item.flow != Flow::Done) {
            match legacy.iter_mut().find(|(fox, _)| *fox == item.row.fox) {
                Some((_, paths)) => paths.push(item.row.path.clone()),
                None => legacy.push((item.row.fox.clone(), vec![item.row.path.clone()])),
            }
        }
        let legacy_rows: Vec<AnyElement> = legacy
            .into_iter()
            .enumerate()
            .map(|(ix, (fox, paths))| {
                let words = crate::i18n::count(paths.len(), "home.legacy_sessions");
                let who = fox.as_deref().map(name_of);
                probed_wide(
                    format!("home-legacy-{ix}"),
                    div()
                        .id(("home-legacy", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_4()
                        .py(px(11.0))
                        .border_t_1()
                        .border_color(theme.border)
                        .text_color(theme.muted_foreground)
                        .child(div().w(px(56.0)).flex_none().text_xs().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).child("—"))
                        // They have no task page: their folder is in Code.
                        .child(div().flex_1().min_w_0().truncate().child(join(&[Some(words), who, Some(t!("home.in_code").into_owned())]))),
                )
            })
            .collect();
        let rows: Vec<(String, AnyElement)> = tasks
            .iter()
            .filter(|item| item.flow != Flow::Done && !item.task.legacy)
            .take(8)
            .enumerate()
            .map(|(ix, item)| {
                let key = item.row.path.display().to_string();
                let worker = item.row.fox.as_deref().map(name_of);
                let face = match item.row.fox.as_deref().and_then(|id| company.profile(id)) {
                    Some(fox) => crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 28.0),
                    // No bot on it: it is yours, as Tasks shows it.
                    None => crate::shell::molecules::foxes::you_avatar(28.0, theme),
                };
                // Under the title: who, then what the state says. Working says what it does,
                // for how long and what it cost so far; any other state says its own words.
                use loomfox_core::task_state::{Action, TaskState};
                let line = match (&item.state, item.flow) {
                    (TaskState::Working { .. }, _) => item.run.map(|run| {
                        let usd = (run.usd > 0.0).then(|| dollars(run.usd));
                        join(&[worker.clone(), run.said().map(crate::shell::organisms::markdown::plain_line), Some(crate::shell::templates::companies::elapsed(run.turn_started(), now)), usd])
                    }),
                    // Waiting on you, on other work, or paused: who, then what it waits for.
                    (TaskState::WaitingOnYou { .. } | TaskState::WaitingOn { .. } | TaskState::Paused { .. }, _) => {
                        Some(join(&[worker.clone(), Some(crate::i18n::state_line(&item.state, now))]))
                    },
                    (TaskState::Review, _) => Some(join(&[worker.clone(), Some(t!("home.waiting_review").into_owned())])),
                    (TaskState::Queued, Flow::Todo) => Some(join(&[worker.clone(), Some(t!("home.not_started").into_owned())])),
                    (TaskState::Queued, _) => Some(t!("home.no_one_on_it").into_owned()),
                    (TaskState::NoSession, _) => Some(join(&[worker.clone(), Some(t!("home.no_session").into_owned())])),
                    _ => None,
                };
                // Its one button, from the state: only what Loomfox can do for that state.
                let run = item.run.cloned();
                let bot = item.row.fox.clone();
                let action: Option<(SharedString, TaskAction)> = item.state.row_action(now).and_then(|act| {
                    let word = crate::shell::molecules::task_state::action_label(act);
                    Some(match (act, run) {
                        (Action::Resume, _) => (word, TaskAction::Resume(bot?)),
                        (Action::Stop, Some(run)) if run.reachable => (word, TaskAction::Stop(run)),
                        (Action::Stop, _) => return None,
                        // Reply while its program can read it, else its terminal.
                        (Action::Reply, Some(run)) if !run.reachable => (t!("activity.open_terminal").into(), TaskAction::Answer(run)),
                        (Action::Answer | Action::Reply | Action::OpenTerminal | Action::CheckIn, Some(run)) => (word, TaskAction::Answer(run)),
                        (_, _) => (word, TaskAction::Open),
                    })
                });
                let path = item.row.path.clone();
                let id = item.task.id.clone().or_else(|| item.task.n.map(|n| format!("#{n}"))).unwrap_or_default();
                let badge = crate::shell::molecules::task_state::state_badge(&item.state, format!("home-task-{ix}"), theme, cx);
                let button = action.map(|(label, act)| {
                    let path = path.clone();
                    probed(
                        format!("home-taskact-{ix}"),
                        Button::new(("home-taskact", ix), label).variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.home_task_action(act.clone(), path.clone(), window, cx);
                            }),
                        ),
                    )
                });
                let line = crate::shell::molecules::task_state::state_line(&item.state, line, format!("home-task-{ix}"), now, theme, cx);
                let row = div()
                    .id(("home-taskrow", ix))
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
                    .child(crate::shell::atoms::task_key::task_key(id, px(12.0)).w(px(52.0)).text_color(theme.muted_foreground))
                    .child(face)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(item.task.title.clone()))
                            .child(line),
                    )
                    .child(badge)
                    .children(button)
                    .on_click(cx.listener(move |this, _, window, cx| this.home_task_action(TaskAction::Open, path.clone(), window, cx)));
                (key, probed_wide(format!("home-taskrow-{ix}"), row))
            })
            .collect();
        // Tasks live in projects: with one project the link opens it; with several, the
        // sidebar's Projects list is the way in.
        let all = sole_project_page(company).map(|page| {
            probed(
                "home-all-tasks",
                div()
                    .id("home-all-tasks")
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .hover(|this| this.text_color(theme.foreground))
                    .child(t!("home.all_tasks"))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(page.clone(), cx))),
            )
        });
        div()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(10.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("co.tasks")))
                    .children(all),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(bar)
                    .child(legend),
            )
            // A task whose status changes moves to its new place; new ones come in.
            .child(crate::shell::atoms::list_motion::motion_list(&format!("home-tasks-{}", company.path.display()), rows, cx))
            .children(legacy_rows)
            .into_any_element()
    }

    fn home_task_action(&mut self, action: TaskAction, path: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            TaskAction::Open => self.open_task_at(&path, window, cx),
            TaskAction::Answer(run) => self.need_action(NeedAction::Answer(run), window, cx),
            TaskAction::Resume(bot) => self.resume(&bot, cx),
            TaskAction::Stop(run) => {
                self.stop_run(run, cx);
                cx.notify();
            },
        }
    }

    /// The four tiles: workers, tasks, this month, approvals.
    pub(in crate::shell) fn work_tiles(
        &self,
        company: &CompanyView,
        states: &[(&FoxView, WorkerState)],
        needs: &[Need<'_>],
        now: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let home = &company.home;
        let count = |state: WorkerState| states.iter().filter(|(_, s)| *s == state).count();
        let active = states.iter().filter(|(_, state)| !matches!(state, WorkerState::Pending)).count();
        // Bots with an agent at work, and bots whose last run failed: from their runs.
        let bots_with = |hit: &dyn Fn(&RunView) -> bool| {
            let mut ids: Vec<&str> = home.runs.iter().filter(|run| hit(run)).filter_map(|run| run.fox.as_deref()).collect();
            ids.sort_unstable();
            ids.dedup();
            ids.len()
        };
        let working = bots_with(&|run: &RunView| run.running(now));
        let failed = bots_with(&|run: &RunView| matches!(run.state, loomfox_core::task_state::TaskState::Failed { .. }));
        let paused = count(WorkerState::Paused) + count(WorkerState::OverBudget);
        let tasks = home_tasks(company, now);
        let open = tasks.iter().filter(|item| item.flow != Flow::Done).count();
        let doing = tasks.iter().filter(|item| item.flow == Flow::Doing).count();
        let flows = |flow: Flow| tasks.iter().filter(|item| item.flow == flow).count();
        // "2 working · 3 doing · 2 need you · 1 failed · 1 waiting": the badge words, counted.
        let tasks_line = std::iter::once(Flow::Doing.counted(doing))
            .chain(Flow::BAR.into_iter().filter(|flow| matches!(flow, Flow::Started | Flow::Held(_) | Flow::Waiting | Flow::Paused)).filter_map(|flow| {
                let n = flows(flow);
                (n > 0).then(|| flow.counted(n))
            }))
            .collect::<Vec<_>>()
            .join(" · ");
        let limits: f64 = company.profiles.iter().filter_map(limit_usd).sum();
        let budget = home.budget.map(|budget| budget.monthly_usd).or((limits > 0.0).then_some(limits));
        let by_kind = |kind: Kind| needs.iter().filter(|need| matches!(need, Need::Approval(item) if item.kind == kind)).count();
        let questions = needs.iter().filter(|need| matches!(need, Need::Question(_))).count();
        let approvals = needs.iter().filter(|need| matches!(need, Need::Approval(item) if item.kind != Kind::Budget)).count();
        let budgets = by_kind(Kind::Budget) + needs.iter().filter(|need| matches!(need, Need::Budget(_))).count();
        let others = needs.len() - approvals - budgets - questions;
        let waiting_line = [(approvals, "home.approvals"), (questions, "home.questions"), (budgets, "home.budgets"), (others, "home.others")]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, key)| crate::i18n::count(n, key))
            .collect::<Vec<_>>()
            .join(" · ");
        let line = |parts: &[(usize, &str)], always: usize| {
            parts
                .iter()
                .enumerate()
                .filter(|(ix, (n, _))| *n > 0 || *ix < always)
                .map(|(_, (n, key))| t!(*key, count = n).into_owned())
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let waiting = needs.len();
        let tile = |ix: usize, label: String, value: AnyElement, under: AnyElement, target: Option<Page>| {
            // Waiting on you is outlined in orange while something waits.
            let border = if ix == 3 && waiting > 0 { brand::fox_orange().opacity(0.6) } else { theme.border };
            probed(
                format!("home-tile-{ix}"),
                div()
                    .id(("home-tile", ix))
                    .size_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .px(px(14.0))
                    .py(px(12.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(border)
                    .bg(brand::panel_raised())
                    // Waiting on you's label is apricot while something waits.
                    .child(div().text_size(px(12.0)).text_color(if ix == 3 && waiting > 0 { brand::apricot() } else { theme.muted_foreground }).child(label))
                    .child(value)
                    .child(under)
                    .when_some(target, |this, page| {
                        this.cursor_pointer()
                            .hover(|this| this.border_color(theme.ring))
                            .on_click(cx.listener(move |this, _, _, cx| this.go(page.clone(), cx)))
                    }),
            )
        };
        let big = |text: String| div().text_size(px(22.0)).line_height(px(24.0)).font_weight(FontWeight::SEMIBOLD).child(text);
        // Wraps to a second line rather than cut a count off.
        let small = |text: String| div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(text);
        let spend_value = div()
            .flex()
            .items_baseline()
            .gap(px(6.0))
            .child(big(dollars(home.spend)))
            .when_some(budget, |this, budget| {
                this.child(div().text_size(px(14.0)).font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(t!("home.of_budget", usd = dollars(budget))))
            });
        let share = budget.filter(|budget| *budget > 0.0).map(|budget| (home.spend / budget).clamp(0.0, 1.0)).unwrap_or(0.0);
        let spend_bar = div()
            .mt_1()
            .h(px(5.0))
            .rounded(px(5.0))
            .bg(gpui::rgb(0x232326))
            .child(crate::shell::atoms::changes::meter_fill(&format!("spend-{}", company.path.display()), share as f32, 5.0, brand::cream(), cx));
        let tiles = [
            tile(
                0,
                t!("co.bots_nav").into_owned(),
                big(t!("home.working_of", working = working, active = active).into_owned()).into_any_element(),
                small(line(&[(paused, "home.paused_n"), (failed, "home.failed_n")], 1)).into_any_element(),
                Some(Page::Org),
            ),
            tile(
                1,
                t!("co.tasks").into_owned(),
                big(t!("home.open_n", count = open).into_owned()).into_any_element(),
                small(tasks_line).into_any_element(),
                sole_project_page(company),
            ),
            tile(
                2,
                month_name(&home.month).to_string(),
                spend_value.into_any_element(),
                spend_bar.into_any_element(),
                Some(Page::Spend),
            ),
            tile(
                3,
                t!("needs.group_waiting").into_owned(),
                big(waiting.to_string()).when(waiting > 0, |this| this.text_color(brand::fox_orange())).into_any_element(),
                small(if waiting > 0 { waiting_line } else { t!("home.nothing_waiting").into_owned() }).into_any_element(),
                Some(Page::Inbox),
            ),
        ];
        // An even 2×2 grid: equal columns, and each row as tall as its taller tile.
        div()
            .grid()
            .grid_cols(2)
            .gap(px(10.0))
            .children(tiles.into_iter().map(|tile| div().min_w_0().child(tile)))
            .into_any_element()
    }

    /// Needs you, once there is work: a hire as a card with Decline, See plan and Approve, a
    /// question with Reply, anything else as a row.
    pub(in crate::shell) fn needs_card(
        &self,
        company: &CompanyView,
        needs: &[Need<'_>],
        now: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name_of = |id: &str| loomfox_core::approval::requester_words(id).or_else(|| company.profile(id).map(|fox| fox.name.clone())).unwrap_or_else(|| id.to_string());
        let face_of = |id: &str, size: f32| {
            let fox = company.profile(id);
            let name = loomfox_core::approval::requester_words(id).or_else(|| fox.map(|fox| fox.name.clone())).unwrap_or_else(|| id.to_string());
            crate::shell::molecules::foxes::fox_avatar(&name, fox.and_then(|fox| fox.portrait.as_ref()), size)
        };
        let count = needs.len();
        let needs = self.home_needs_shown(company, needs);
        let keys: Vec<String> = needs.iter().take(6).map(Need::key).collect();
        let rows: Vec<AnyElement> = needs
            .iter()
            .take(6)
            .enumerate()
            .map(|(ix, need)| match need {
                // An approval (not a browser step): its kind's chip, what it is, who asks and by
                // when, and Review to its page. The first row's Review stands out.
                Need::Approval(item) if item.kind != Kind::Browser => {
                    let n = item.n;
                    let who = match item.requested_by.as_str() {
                        GOD => t!("common.you").into_owned(),
                        loomfox_core::approval::YOU_FROM_TERMINAL => t!("common.you_from_terminal").into_owned(),
                        by => name_of(by),
                    };
                    let mut about = vec![who];
                    let title = match &item.hire {
                        Some(hire) => {
                            if let Some(budget) = hire.budget_usd {
                                about.push(t!("home.a_month", usd = dollars(budget)).into_owned());
                            }
                            if !hire.skills.is_empty() {
                                about.push(crate::i18n::count(hire.skills.len(), "co.skills_count"));
                            }
                            hire_title(&item.title, &hire.name)
                        },
                        None => item.title.clone(),
                    };
                    if let Some(by) = item.decide_by.as_deref().and_then(loomfox_core::time::parse_rfc3339) {
                        about.push(t!("co.decide_by", day = day_word(by, now)).into_owned());
                    }
                    let chip = approval_chip(item.kind).map(|word| {
                        crate::shell::molecules::task_state::glyph_badge(Glyph::NeedsYou, word, format!("home-approval-{ix}"), theme, cx)
                    });
                    let review = if ix == 0 {
                        crate::shell::pages::onboarding::chalk_button(
                            ("home-approval-review", ix),
                            t!("needs.review").into_owned(),
                            cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx)),
                        )
                        .h(px(30.0))
                        .px(px(12.0))
                        .text_sm()
                        .into_any_element()
                    } else {
                        Button::new(("home-approval-review", ix), t!("needs.review"))
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx)))
                            .into_any_element()
                    };
                    div()
                        .id(("home-approval", ix))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(14.0))
                        .py(px(9.0))
                        .border_t_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx)))
                        .child(face_of(&item.requested_by, 28.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .text_size(px(13.5))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .min_w_0()
                                        .children(chip)
                                        .child(div().min_w_0().truncate().child(title)),
                                )
                                .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(about.join(" · "))),
                        )
                        .child(probed(format!("home-approval-review-{ix}"), review))
                        .into_any_element()
                },
                Need::Approval(item) if item.kind == Kind::Browser && item.browser.is_some() => {
                    let step = item.browser.as_ref().expect("checked above");
                    let n = item.n;
                    let who = name_of(&step.fox);
                    let tag = div()
                        .flex_none()
                        .px_2()
                        .py(px(1.0))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(t!("home.browser"));
                    let about: Vec<String> =
                        [step.detail.clone(), step.url.clone()].into_iter().filter(|part| !part.is_empty()).collect();
                    let deny = Button::new(("home-browser-deny", n as usize), t!("home.deny"))
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .on_click(cx.listener(move |this, _, _, cx| this.decide(n, Status::Declined, None, cx)));
                    let take = Button::new(("home-browser-take", n as usize), t!("home.take_over"))
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .on_click(cx.listener(move |this, _, window, cx| this.take_over_browser(n, window, cx)));
                    let allow = crate::shell::pages::onboarding::chalk_button(
                        ("home-browser-allow", n as usize),
                        if step.action == "signin" { t!("needs.signed_in").into_owned() } else { t!("needs.allow_once").into_owned() },
                        cx.listener(move |this, _, _, cx| this.decide(n, Status::Approved, None, cx)),
                    );
                    div()
                        .id(("home-browser", ix))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .px_4()
                        .py_3()
                        .border_t_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx)))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap_3()
                                .child(face_of(&step.fox, 32.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(tag)
                                                .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(t!("co.run_asks", who = who, question = item.title))),
                                        )
                                        .child(div().text_size(px(13.0)).text_color(theme.muted_foreground).truncate().child(about.join(" · "))),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(probed(format!("home-browser-deny-{ix}"), deny))
                                .child(probed(format!("home-browser-take-{ix}"), take))
                                .child(probed(format!("home-browser-allow-{ix}"), allow)),
                        )
                        .into_any_element()
                },
                Need::Question(run) => {
                    let who = run.fox.as_deref().map(name_of).unwrap_or_else(|| run.agent.clone());
                    let title = crate::shell::templates::companies::run_need_title(run, &who, now);
                    // One line of what it asks (or how its turn ended), who and when under it,
                    // and its first button at the right.
                    let (head, since) = match &run.state {
                        loomfox_core::task_state::TaskState::NeedsYou { question, since } if !question.is_empty() => (question.clone(), *since),
                        loomfox_core::task_state::TaskState::NeedsYou { since, .. } => (t!("co.run_waiting", who = who).into_owned(), *since),
                        loomfox_core::task_state::TaskState::StoppedNoReport { since, .. }
                        | loomfox_core::task_state::TaskState::Interrupted { since }
                        | loomfox_core::task_state::TaskState::Failed { since, .. } => (title, *since),
                        _ => (title, run.last),
                    };
                    let id = company
                        .task_rows()
                        .filter_map(|row| row.task.as_ref().map(|task| (row, task)))
                        .find(|(row, task)| {
                            company.projects.get(row.project).is_some_and(|project| project.id == run.project)
                                && run.task_key.as_deref() == Some(task.key.as_str())
                        })
                        .and_then(|(_, task)| task.id.clone());
                    let line = join(&[Some(who.clone()), id, (since > 0).then(|| loomfox_core::time::ago(since, now))]);
                    // Every action its state offers (Review and Mark done for a run that stopped
                    // without reporting); the first stands out.
                    let buttons: Vec<AnyElement> = crate::shell::templates::companies::run_need_actions(run, now)
                        .into_iter()
                        .enumerate()
                        .map(|(n, (label, act))| {
                            let probe = format!("home-need-{ix}-{}", label.to_lowercase().replace(' ', "-"));
                            let button = Button::new(SharedString::from(probe.clone()), label)
                                .variant(if n == 0 { ButtonVariant::Outline } else { ButtonVariant::Ghost })
                                .size(ButtonSize::Xs)
                                .on_click(cx.listener(move |this, _, window, cx| this.need_action(act.clone(), window, cx)));
                            probed(probe, button).into_any_element()
                        })
                        .collect();
                    // One button stays at the right; more go under the words, which need the width.
                    let (below, beside) = if buttons.len() > 1 { (buttons, Vec::new()) } else { (Vec::new(), buttons) };
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_4()
                        .py_3()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(match run.fox.as_deref() {
                            Some(fox) => face_of(fox, 32.0),
                            None => crate::shell::molecules::foxes::fox_avatar(&who, None, 32.0),
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(probed(
                                            format!("home-need-{ix}-glyph-{}", crate::shell::atoms::glyphs::Glyph::of(&run.state).name()),
                                            crate::shell::state_glyph(&run.state, 14.0, format!("home-need-{ix}"), theme, cx),
                                        ))
                                        .child(div().min_w_0().truncate().child(head)),
                                )
                                .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(line))
                                .when(!below.is_empty(), |this| this.child(div().pt_2().flex().justify_end().gap_2().children(below))),
                        )
                        .children(beside)
                        .into_any_element()
                },
                // A message: it opens in place, with a small composer (no modal).
                Need::Mail(mail) if mail.kind != loomfox_core::mail::Kind::Done => self.home_reply_row(ix, company, mail, now, theme, cx),
                // A report: Mark read as a quiet button, like every other row's (the loud one
                // is kept for what holds work).
                other => div().border_t_1().border_color(theme.border).child(self.need_row_look("home", ix, company, other, false, now, theme, cx)).into_any_element(),
            })
            .collect();
        div()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(10.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("co.needs_you")))
                    .when(count > 0, |this| {
                        this.child(probed(
                            "home-see-all",
                            div()
                                .id("home-see-all")
                                .text_xs()
                                .font_features(crate::tokens::fonts::numeric())
                                .text_color(theme.muted_foreground)
                                .cursor_pointer()
                                .hover(|this| this.text_color(theme.foreground))
                                .child(count.to_string())
                                .on_click(cx.listener(|this, _, _, cx| this.go(Page::Inbox, cx))),
                        ))
                    }),
            )
            .when(rows.is_empty(), |this| {
                this.child(
                    div()
                        .px_4()
                        .py_3()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(quiet(&t!("home.nothing_waits"), theme)),
                )
            })
            .child(crate::shell::atoms::list_motion::motion_list(
                &format!("home-needs-{}", company.path.display()),
                keys.into_iter().zip(rows).collect(),
                cx,
            ))
            .into_any_element()
    }

    /// What Home's Needs you lists: `needs`, plus the message you just answered in its opened
    /// row. It left Needs you when you sent, but stays in its place, with your reply and how it
    /// reached the bot, until you close it.
    pub(in crate::shell) fn home_needs_shown<'a>(&self, company: &'a CompanyView, needs: &[Need<'a>]) -> Vec<Need<'a>> {
        let mut shown = needs.to_vec();
        let Some(id) = self.rp.home_open.as_deref() else { return shown };
        match shown.iter().position(|need| matches!(need, Need::Mail(mail) if mail.id == id)) {
            Some(at) => self.rp.home_at.set(at),
            None => {
                if self.rp.sent.contains_key(id)
                    && let Some(mail) = Self::mail_by_id(company, id)
                {
                    shown.insert(self.rp.home_at.get().min(shown.len()), Need::Mail(mail));
                }
            },
        }
        shown
    }

    /// Recent activity: the latest events, newest first, and Full log → to all of them.
    pub(in crate::shell) fn activity_card(&self, company: &CompanyView, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let events: Vec<&Event> = company.home.activity.iter().take(6).collect();
        let rows = self.activity_rows(company, &events, "home-event", now, theme);
        let full_log = probed(
            "home-full-log",
            div()
                .id("home-full-log")
                .text_size(px(12.5))
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|this| this.text_color(theme.foreground))
                .child(t!("home.full_log"))
                .on_click(cx.listener(|this, _, _, cx| this.go(Page::Activity, cx))),
        );
        div()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(10.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("home.recent_activity")))
                    .child(full_log),
            )
            .when(rows.is_empty(), |this| {
                this.child(
                    div().px_4().py_3().border_t_1().border_color(theme.border).child(quiet(&t!("home.activity_empty"), theme)),
                )
            })
            .children(rows)
            .into_any_element()
    }

    /// One row per event: when, then who did what to which task.
    fn activity_rows(&self, company: &CompanyView, events: &[&Event], probe: &str, now: u64, theme: &Theme) -> Vec<AnyElement> {
        let you = self.user_label();
        let name_of = |id: &str| {
            if id == GOD {
                if you == "You" { t!("common.you").into_owned() } else { you.clone() }
            } else {
                company.fox_name(id)
            }
        };
        events
            .iter()
            .enumerate()
            .map(|(ix, event)| {
                let (head, task, tail) = event_words(&event.shown(), &name_of);
                let when = loomfox_core::time::parse_rfc3339(&event.ts).map(|then| loomfox_core::time::age(then, now)).unwrap_or_default();
                probed_wide(
                    format!("{probe}-{ix}"),
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_4()
                        .py(px(10.0))
                        .border_t_1()
                        .border_color(theme.border)
                        .text_size(px(13.0))
                        .child(div().w(px(30.0)).flex_none().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(when))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_baseline()
                                .gap(px(4.0))
                                .overflow_hidden()
                                .when(!head.trim().is_empty(), |this| this.child(div().flex_none().child(head.trim().to_string())))
                                .children(task.map(|task| crate::shell::atoms::task_key::task_key(task, px(13.0))))
                                .when(!tail.trim().is_empty(), |this| {
                                    this.child(div().min_w_0().truncate().child(tail.trim().to_string()))
                                }),
                        ),
                )
            })
            .collect()
    }

    /// Full log: every event in the company's `activity.jsonl`, newest first, as last read.
    pub(in crate::shell) fn activity_page(&self, company: &CompanyView, theme: &Theme) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let log = self.co.activity_log.as_ref().filter(|(path, _)| *path == company.path).map(|(_, events)| events);
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(t!("home.activity")))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(company.name.clone()));
        let body = match log {
            None => div().px_4().py_3().child(quiet(&t!("home.reading_log"), theme)).into_any_element(),
            Some(events) if events.is_empty() => div().px_4().py_3().child(quiet(&t!("home.activity_empty"), theme)).into_any_element(),
            Some(events) => {
                let events: Vec<&Event> = events.iter().collect();
                div().children(self.activity_rows(company, &events, "activity-event", now, theme)).into_any_element()
            },
        };
        crate::shell::templates::companies::page_scroll(
            "activity-scroll",
            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(header)
                .child(div().rounded(px(12.0)).border_1().border_color(theme.border).bg(brand::panel_raised()).overflow_hidden().child(body)),
        )
    }

    /// Reads the current company's whole activity log off the UI thread; kept only if that
    /// company is still the one shown.
    pub(in crate::shell) fn load_activity_log(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        let read = cx.background_spawn({
            let path = path.clone();
            async move { loomfox_core::activity::recent(&path, usize::MAX) }
        });
        cx.spawn(async move |this, cx| {
            let events = read.await;
            let _ = this.update(cx, |this, cx| {
                if this.current_company().is_some_and(|company| company.path == path) {
                    this.co.activity_log = Some((path, events));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[derive(Clone)]
enum TaskAction {
    Open,
    Answer(RunView),
    Stop(RunView),
    /// Resume the paused bot on it.
    Resume(String),
}

/// A hire's title on Home: its approval's words without the leading "Hire" (the chip says it),
/// "A Translator bot"; else the bot's name.
pub(in crate::shell) fn hire_title(title: &str, name: &str) -> String {
    match title.strip_prefix("Hire ").map(str::trim).filter(|rest| !rest.is_empty()) {
        Some(rest) => {
            let mut chars = rest.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        },
        None => name.to_string(),
    }
}

/// The word on an approval's chip on Home: what you are asked to do.
pub(in crate::shell) fn approval_chip(kind: Kind) -> Option<String> {
    let key = match kind {
        Kind::Publish => "needs.approve",
        Kind::Hire => "home.hire",
        Kind::Budget => "needs.kind_budget",
        Kind::Connector => "needs.connect",
        Kind::Access => "needs.access",
        Kind::Simulator => "home.simulator",
        Kind::Decision | Kind::Browser => return None,
    };
    Some(t!(key).into_owned())
}

/// The parts that are there, joined with " · ".
fn join(parts: &[Option<String>]) -> String {
    parts.iter().flatten().filter(|part| !part.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
}

/// A target: two rings.
pub(in crate::shell) fn target_icon(size: f32) -> AnyElement {
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border(px(1.5))
        .border_color(brand::apricot())
        .child(div().size(px(size * 0.36)).rounded_full().border(px(1.5)).border_color(brand::apricot()))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_read_relative_in_local_time() {
        // 2026-12-07 05:00 in UTC+9 is 2026-12-06 20:00 UTC, a Monday there.
        let now = loomfox_core::time::parse_rfc3339("2026-12-06T20:00:00Z").unwrap();
        let at = |text: &str| loomfox_core::time::parse_rfc3339(text).unwrap();
        let kst = 9 * 3600;
        assert_eq!(day_word_at(at("2026-12-07T10:00:00Z"), now, kst), "today");
        assert_eq!(day_word_at(at("2026-12-08T09:00:00Z"), now, kst), "tomorrow");
        assert_eq!(day_word_at(at("2026-12-06T10:00:00Z"), now, kst), "yesterday");
        assert_eq!(day_word_at(at("2026-12-09T03:00:00Z"), now, kst), "Wed");
        assert_eq!(day_word_at(at("2026-12-18T03:00:00Z"), now, kst), "Dec 18");
        assert_eq!(day_word_at(at("2026-12-08T09:00:00Z"), now, 0), "Tue");
    }

    /// The bug: CLC-2 showed "Working" and "Waiting on other work" together, and the wait
    /// stayed after Review. A task waits on its dependencies only while it is To do.
    #[test]
    fn only_a_to_do_task_waits_on_its_dependencies() {
        let task = |status: TaskStatus| crate::data::TaskRow {
            key: "2".into(),
            n: Some(2),
            id: Some("CLC-2".into()),
            goal: None,
            parent: None,
            deps: vec!["CLC-1".into()],
            blocked: None,
            title: "Sketch".into(),
            body: String::new(),
            status,
            agent: None,
            base: None,
            branch: None,
            ahead: None,
            legacy: false,
            updated: String::new(),
            pr: None,
            merges_on_github: false,
            merged: None,
            archived: false,
            labels: Vec::new(),
        };
        let company = CompanyView::default();
        assert_eq!(waits_on(&company, &task(TaskStatus::Todo), None).as_deref(), Some("waiting on CLC-1"));
        for status in [TaskStatus::Doing, TaskStatus::Review, TaskStatus::Done] {
            assert_eq!(waits_on(&company, &task(status), None), None, "{status:?}");
        }
    }

    #[test]
    fn home_lists_moving_work_first() {
        let mut flows = [Flow::Backlog, Flow::Held(Badge::NeedsYou), Flow::Todo, Flow::Started, Flow::Review, Flow::Doing, Flow::Paused];
        flows.sort_by_key(|flow| home_rank(*flow));
        assert_eq!(flows, [Flow::Doing, Flow::Started, Flow::Review, Flow::Held(Badge::NeedsYou), Flow::Paused, Flow::Todo, Flow::Backlog]);
    }

    #[test]
    fn a_doing_task_is_working_only_while_its_session_runs() {
        use loomfox_core::task_state::TaskState;
        let working = TaskState::Working { detail: None };
        assert_eq!(Flow::of(&working, TaskStatus::Doing, true, 0), Flow::Doing);
        let watching = TaskState::Monitoring { commands: vec!["cargo test".into()] };
        assert_eq!(Flow::of(&watching, TaskStatus::Doing, true, 0), Flow::Doing);
        assert_eq!(Flow::of(&TaskState::NoSession, TaskStatus::Doing, true, 0), Flow::Started);
        assert_eq!(Flow::of(&TaskState::NoSession, TaskStatus::Doing, false, 0), Flow::Started);
        assert!(Flow::Started.glyph().quiet(), "no session: quiet grey, not Working's amber");
        assert_eq!(Flow::Started.counted(5), "5 doing");
        assert_eq!(Flow::Doing.counted(0), "0 working");
    }

    #[test]
    fn approvals_say_what_you_are_asked() {
        assert_eq!(approval_chip(Kind::Publish).as_deref(), Some("Approve"));
        assert_eq!(approval_chip(Kind::Hire).as_deref(), Some("Hire"));
        assert_eq!(approval_chip(Kind::Decision), None);
        assert_eq!(hire_title("Hire a Translator bot", "Tomo"), "A Translator bot");
        assert_eq!(hire_title("Tomo joins", "Tomo"), "Tomo");
    }

    #[test]
    fn events_read_as_sentences() {
        let name = |id: &str| if id == GOD { "You".to_string() } else { id.to_uppercase() };
        let event = Event { verb: verb::STARTED.into(), by: GOD.into(), task: Some("ALX-4".into()), fox: Some("sam".into()), ..Event::default() };
        assert_eq!(event_words(&event, &name), ("You started SAM on ".into(), Some("ALX-4".into()), String::new()), "you started it, on its bot");
        let event = Event { verb: verb::STARTED.into(), by: "sam".into(), task: Some("ALX-4".into()), fox: Some("sam".into()), ..Event::default() };
        assert_eq!(event_words(&event, &name), ("SAM started ".into(), Some("ALX-4".into()), String::new()));
        let event = Event { verb: verb::REVIEW.into(), by: "reed".into(), task: Some("ALX-3".into()), fox: Some("reed".into()), ..Event::default() };
        assert_eq!(event_words(&event, &name), ("REED sent ".into(), Some("ALX-3".into()), " for your review".into()), "a bot's own move names the bot");
        let event = Event { verb: verb::REVIEW.into(), by: GOD.into(), task: Some("ALX-3".into()), fox: Some("reed".into()), ..Event::default() };
        assert_eq!(event_words(&event, &name), ("You sent ".into(), Some("ALX-3".into()), " for review".into()), "yours names you, not its bot");
        let event = Event { detail: Some(loomfox_core::activity::PHONE.into()), ..event };
        assert_eq!(event_words(&event, &name), ("You moved ".into(), Some("ALX-3".into()), " to Review from your phone".into()));
        // From the command line: named you only once the app kept it as yours.
        let terminal = Event { detail: Some(loomfox_core::activity::TERMINAL.into()), verb: verb::DONE.into(), ..event.clone() };
        assert_eq!(event_words(&terminal, &name), ("You moved ".into(), Some("ALX-3".into()), " to Done from Terminal".into()));
        assert_eq!(event_words(&terminal.shown(), &name), (String::new(), Some("ALX-3".into()), " is done".into()), "not confirmed: no one's");
        // Not found yours by `activity::resolve` (`Event::shown` takes its `by`): names no one,
        // not even its bot.
        let forged = event.shown();
        assert_eq!(event_words(&forged, &name), (String::new(), Some("ALX-3".into()), " went to review".into()));
        let forged = Event { verb: verb::STARTED.into(), ..event }.shown();
        assert_eq!(event_words(&forged, &name), (String::new(), Some("ALX-3".into()), " moved to Doing".into()));
        let event = Event { verb: verb::HIRE_PROPOSED.into(), by: "reed".into(), detail: Some("Rio".into()), ..Event::default() };
        assert_eq!(event_words(&event, &name).0, "REED proposed hiring Rio");
        let event = Event { verb: verb::BUDGET_PAUSED.into(), by: GOD.into(), fox: Some("wren".into()), detail: Some("$60".into()), ..Event::default() };
        assert_eq!(event_words(&event, &name).0, "WREN paused at its $60 budget");
    }
}
