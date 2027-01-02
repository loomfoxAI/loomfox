//! A project's own page in Companies mode: what it is, how its tasks stand, who is on it and
//! what waits on you. It is where a project in the sidebar leads, so nothing here changes the
//! mode: a task opens its Task page, a channel its channel, and what only Code can show (a
//! terminal, a diff) is named in a hint that points at the top bar.

use gpui::{AnyElement, App, Context, Div, FontWeight, Hsla, SharedString, div, prelude::*, px};
use loomfox_core::activity::verb;
use loomfox_core::fox::GOD;

use crate::data::{CompanyView, ProjectView};
use crate::shell::atoms::logos::agent_mark;
use crate::shell::molecules::foxes::fox_badge;
use crate::shell::molecules::task_state::state_badge;
use crate::shell::organisms::home_work::{Flow, HomeTask, home_tasks};
use crate::shell::pages::onboarding::{chalk_button, probed};
use crate::shell::pages::task_page::quick_replies;
use crate::shell::pages::settings_page::SettingsSection;
use crate::shell::templates::companies::{
    PAGE_X,
    Need, NeedAction, NeedParts, Page, dollars, elapsed, mark_label, month_name, page_scroll, plural, quiet, status_label, worker_state,
};
use crate::shell::Shell;
use crate::tokens::brand;
use crate::tokens::icons::{FOLDER, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::tabs::Tabs;

/// The page's tabs. The Overview shows a bit of each of the others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum ProjectTab {
    #[default]
    Overview,
    Tasks,
    Bots,
    Runs,
    Spend,
}

impl ProjectTab {
    const ALL: [ProjectTab; 5] = [Self::Overview, Self::Tasks, Self::Bots, Self::Runs, Self::Spend];

    fn from_index(ix: usize) -> Self {
        Self::ALL.get(ix).copied().unwrap_or_default()
    }

    /// The tab a screenshot spec names (`bots`); Overview for anything else.
    #[cfg(any(test, feature = "screenshot"))]
    pub(in crate::shell) fn named(name: &str) -> Self {
        match name {
            "tasks" => Self::Tasks,
            "bots" => Self::Bots,
            "runs" => Self::Runs,
            "spend" => Self::Spend,
            _ => Self::Overview,
        }
    }
}

/// Project `ix`'s archived tasks, by number.
pub(in crate::shell) fn archived_rows(company: &CompanyView, ix: usize) -> Vec<(&crate::data::WorktreeRow, &crate::data::TaskRow)> {
    company
        .task_rows()
        .filter(|row| row.project == ix)
        .filter_map(|row| Some((row, row.task.as_ref().filter(|task| task.archived && task.status != loomfox_core::task::TaskStatus::Discarded)?)))
        .collect()
}

/// Done within this long counts as recent on the Overview.
const RECENT: u64 = 7 * 24 * 60 * 60;

/// The columns of the tasks table that have a fixed width; Task takes the rest.
const ID_W: f32 = 64.0;
const AGENT_W: f32 = 110.0;
const RUNTIME_W: f32 = 110.0;
/// The board's width; a longer state ("Stopped without reporting") is cut at its end.
const STATUS_W: f32 = 112.0;
const SPEND_W: f32 = 60.0;
/// The Bots tab's count columns and its status column.
const COUNT_W: f32 = 56.0;
const BOT_STATUS_W: f32 = 112.0;
/// The right-hand column.
const SIDE_W: f32 = 340.0;
/// The left column's width before the right one drops below it.
const MAIN_MIN_W: f32 = 600.0;


fn heading(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

/// A bordered card with a title row (and what sits at its right end) over its body.
fn panel(title: Div, body: Vec<AnyElement>, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .px_4()
        .py_3()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(brand::panel_raised())
        .child(title.flex().items_center().gap_2())
        .children(body)
}

fn stat(ix: usize, value: String, label: &'static str, color: Option<Hsla>, theme: &Theme) -> AnyElement {
    // `probed` wraps the card, so the wrapper is what takes its share of the row.
    div().flex_1().min_w(px(120.0)).flex().flex_col().child(probed(
        format!("project-stat-{ix}"),
        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap_1()
            .px(px(14.0))
            .py_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(div().text_sm().text_color(theme.muted_foreground).child(label))
            .child(div().text_size(px(22.0)).font_weight(FontWeight::SEMIBOLD).text_color(color.unwrap_or(theme.foreground)).child(value)),
    ))
    .into_any_element()
}

/// Whether an activity line only repeats a live run's: "started" for a task that runs now.
fn said_live(said: &str, task: Option<&str>, live: &std::collections::HashSet<String>) -> bool {
    said == verb::STARTED && task.is_some_and(|id| live.contains(id))
}

/// What a bot on the project says beside its name, in the task-state tokens' words: Needs you,
/// else Working (and on how many runs). None when neither (its own state then shows: Idle,
/// Paused…).
pub(in crate::shell) fn bot_activity(running: usize, asking: usize) -> Option<String> {
    match (asking, running) {
        (0, 0) => None,
        (0, 1) => Some("Working".into()),
        (0, n) => Some(format!("Working · {n} runs")),
        _ => Some("Needs you".into()),
    }
}

/// A task of the project that waits on you: in review, or held for you (`blocked` by you).
pub(in crate::shell) fn task_waits_on_you(flow: Flow, blocked: Option<&loomfox_core::task::Blocked>) -> bool {
    flow == Flow::Review || blocked.is_some_and(|blocked| blocked.by.eq_ignore_ascii_case("you"))
}

/// What one task row of the table shows.
struct TaskLine {
    key: String,
    /// What the ID column shows: the task's id (`KTS-4`), else its key.
    label: String,
    title: String,
    fox: Option<String>,
    runtime: Option<String>,
    state: loomfox_core::task_state::TaskState,
    spend: Option<f64>,
    /// "Queued · waits on ALX-11" under its title, while tasks it depends on are open.
    waits: Option<String>,
}

/// The line under a task that hasn't started because tasks it depends on (`open_deps`) are
/// still open. None once it runs, or with nothing open before it.
pub(in crate::shell) fn waits_line(state: &loomfox_core::task_state::TaskState, open_deps: &[String]) -> Option<String> {
    use loomfox_core::task_state::TaskState;
    let waiting = matches!(state, TaskState::Queued | TaskState::NoSession | TaskState::WaitingOn { .. } | TaskState::Idle);
    (waiting && !open_deps.is_empty()).then(|| format!("Queued · waits on {}", open_deps.join(", ")))
}

impl Shell {
    /// Opens `project`'s page (from the sidebar, a hook or a link).
    pub(in crate::shell) fn open_project_page(&mut self, project: &str, cx: &mut Context<Self>) {
        self.seen_new_project(project);
        self.co.project_tab = ProjectTab::Overview;
        self.co.project_archived = false;
        self.go(Page::Project(project.to_string()), cx);
    }

    pub(in crate::shell) fn company_project_page(&self, company: &CompanyView, id: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(ix) = company.projects.iter().position(|project| project.id == id) else {
            return page_scroll("project-scroll", div().child(quiet("This project is gone.", theme)));
        };
        let project = &company.projects[ix];
        let now = loomfox_core::time::now_secs();
        let tasks: Vec<HomeTask> = home_tasks(company, now).into_iter().filter(|item| item.row.project == ix).collect();
        let needs: Vec<Need> = crate::shell::templates::companies::needs(company, now)
            .into_iter()
            .filter(|need| match need {
                Need::Question(run) => run.project == project.id,
                Need::Approval(item) => item.project.as_deref() == Some(project.id.as_str()),
                _ => false,
            })
            .collect();
        // Its tasks that wait on you too: one to review, or one held for you.
        let on_you: Vec<&HomeTask> = tasks.iter().filter(|item| task_waits_on_you(item.flow, item.task.blocked.as_ref())).collect();
        let running = company.home.runs.iter().filter(|run| run.project == project.id).count();
        let open = tasks.iter().filter(|item| item.flow != Flow::Done).count();
        let agents = self.project_agents(company, ix, &tasks);
        let channels: Vec<&loomfox_core::channel::Channel> =
            company.channels.iter().filter(|channel| channel.project.as_deref() == Some(project.id.as_str())).collect();

        let tab = self.co.project_tab;
        let header = self.project_page_header(company, project, ix, &agents, &channels, theme, cx);
        let tabs = Tabs::new("project-tabs", tab as usize)
            .tab("Overview")
            .tab(format!("Tasks {}", tasks.len()))
            .tab(format!("Bots {}", agents.len()))
            .tab("Runs")
            .tab("Spend")
            .on_select(cx.listener(|this, ix: &usize, _, cx| {
                this.co.project_tab = ProjectTab::from_index(*ix);
                cx.notify();
            }));

        let spent = company.home.spend_by_project.get(&project.id).map(|spend| spend.usd).unwrap_or(0.0);
        let stats = div()
            .flex()
            .flex_wrap()
            .gap(px(10.0))
            .child(stat(0, open.to_string(), "Open tasks", None, theme))
            .child(stat(1, running.to_string(), "Working now", (running > 0).then(brand::working), theme))
            .child(stat(2, (needs.len() + on_you.len()).to_string(), "Needs you", (needs.len() + on_you.len() > 0).then(brand::fox_orange), theme))
            .child(stat(3, dollars(spent), "Spent this month", None, theme));

        let shown: Vec<&HomeTask> = match tab {
            ProjectTab::Overview => tasks
                .iter()
                .filter(|item| item.flow != Flow::Done || (item.updated > 0 && now.saturating_sub(item.updated) < RECENT))
                .collect(),
            _ => tasks.iter().collect(),
        };
        // Archived tasks are off the board; the Tasks tab lists them on request.
        let archived = archived_rows(company, ix);
        let archived_lines: Vec<TaskLine> = archived
            .iter()
            .map(|(row, task)| TaskLine {
                key: task.key.clone(),
                label: task.id.clone().unwrap_or_else(|| task.key.clone()),
                title: task.title.clone(),
                fox: row.fox.clone(),
                runtime: task.agent.clone(),
                state: crate::shell::organisms::home_work::state_of_row(company, row, now)
                    .unwrap_or_else(|| loomfox_core::task_state::for_task(task.status, &[], &Default::default(), 0, 0, now)),
                spend: company.home.spend_by_task.get(&(project.id.clone(), task.key.clone())).copied().flatten(),
                waits: None,
            })
            .collect();
        let archived_count = archived_lines.len();
        let showing_archived = tab == ProjectTab::Tasks && self.co.project_archived;
        let lines: Vec<TaskLine> = if showing_archived { archived_lines } else { shown
            .iter()
            .map(|item| TaskLine {
                key: item.task.key.clone(),
                label: item.task.id.clone().unwrap_or_else(|| item.task.key.clone()),
                title: item.task.title.clone(),
                fox: item.row.fox.clone(),
                // The task's own agent, its run's, else the one its bot runs on.
                runtime: item
                    .task
                    .agent
                    .clone()
                    .or_else(|| item.run.map(|run| run.agent.clone()))
                    .or_else(|| item.row.fox.as_deref().and_then(|id| company.profile(id)).map(|fox| fox.agent.clone()).filter(|agent| !agent.is_empty())),
                state: item.state.clone(),
                spend: company.home.spend_by_task.get(&(project.id.clone(), item.task.key.clone())).copied().flatten(),
                waits: waits_line(&item.state, &crate::shell::organisms::home_work::holds(company, item.task, None).open_deps),
            })
            .collect() };

        // The cards a tab gives the whole left column; the right one keeps the rest.
        let archived_toggle = (tab == ProjectTab::Tasks).then_some((archived_count, showing_archived));
        let table = self.tasks_table(company, project, lines, tab == ProjectTab::Overview, archived_toggle, theme, cx);
        let runs = self.project_runs(company, project, now, tab == ProjectTab::Overview, theme, cx);
        let agents_card = self.project_agents_card(company, project, ix, &agents, now, theme, cx);
        let needs_card = self.project_needs(company, project, &needs, &on_you, now, theme, cx);
        let channels_card = self.project_channels(company, &channels, theme, cx);
        let spend_card = self.project_spend(company, project, tab == ProjectTab::Spend, theme);

        let (main, side): (Vec<AnyElement>, Vec<AnyElement>) = match tab {
            ProjectTab::Overview => (
                vec![stats.into_any_element(), table, runs],
                vec![needs_card.into_any_element(), agents_card.into_any_element(), channels_card.into_any_element(), spend_card.into_any_element()],
            ),
            ProjectTab::Tasks => (
                vec![stats.into_any_element(), table],
                vec![needs_card.into_any_element(), agents_card.into_any_element(), channels_card.into_any_element(), spend_card.into_any_element()],
            ),
            ProjectTab::Bots => (
                vec![self.project_bots_table(company, project, &agents, &tasks, now, theme, cx)],
                vec![needs_card.into_any_element(), channels_card.into_any_element(), spend_card.into_any_element()],
            ),
            ProjectTab::Runs => (
                vec![runs],
                vec![needs_card.into_any_element(), agents_card.into_any_element(), channels_card.into_any_element(), spend_card.into_any_element()],
            ),
            ProjectTab::Spend => (
                vec![spend_card.into_any_element()],
                vec![needs_card.into_any_element(), agents_card.into_any_element(), channels_card.into_any_element()],
            ),
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_none().px(px(PAGE_X)).border_b_1().border_color(theme.border).child(probed("project-tabs", tabs)))
            .child(page_scroll(
                "project-scroll",
                div().flex().flex_wrap().items_start().gap_5().child(div().flex_1().min_w(px(MAIN_MIN_W)).flex().flex_col().gap_4().children(main)).child(
                    div().flex_none().w(px(SIDE_W)).flex().flex_col().gap_4().children(side),
                ),
            ))
            .into_any_element()
    }

    /// The name, then goal · repo · branch; at the right the agents, their channel, New task and
    /// the project's settings.
    #[allow(clippy::too_many_arguments)]
    fn project_page_header(
        &self,
        company: &CompanyView,
        project: &ProjectView,
        ix: usize,
        agents: &[String],
        channels: &[&loomfox_core::channel::Channel],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let goal = channels
            .iter()
            .find_map(|channel| channel.goal)
            .and_then(|n| company.home.goals.iter().find(|goal| goal.n == n))
            .map(|goal| goal.title.clone());
        let repo = project.external.as_ref().or(project.repo.as_ref()).map(|path| crate::shell::display_path(path));
        let branch = company.task_rows().find(|row| row.project == ix && row.task.is_none()).map(|row| row.label.clone());
        let line = [goal, repo, branch].into_iter().flatten().collect::<Vec<_>>().join(" · ");

        let faces = agents.iter().filter_map(|id| company.profile(id)).take(4).enumerate().fold(div().flex().items_center(), |row, (n, fox)| {
            row.child(div().when(n > 0, |this| this.ml(px(-6.0))).child(fox_badge(&fox.name, fox.portrait.as_ref(), 22.0)))
        });
        let channel = channels.first().map(|channel| {
            let name = channel.name.clone();
            probed(
                "project-channel-chip",
                Button::new("project-channel-chip", format!("# {}", channel.name)).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
                    cx.listener(move |this, _, _, cx| this.open_channel(&name, cx)),
                ),
            )
        });

        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .px(px(PAGE_X))
            .py_3()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.0))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(FOLDER).size(px(16.0)).text_color(theme.muted_foreground))
                            .child(self.company_crumbs(company, project.name.clone(), theme, cx)),
                    )
                    .when(!line.is_empty(), |this| {
                        this.child(div().text_size(px(12.5)).text_color(theme.muted_foreground).truncate().child(line))
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_3()
                    .when(!agents.is_empty(), |this| {
                        this.child(faces).child(div().text_sm().text_color(theme.muted_foreground).child(plural(agents.len(), "bot", "bots")))
                    })
                    .children(channel)
                    .child(probed(
                        "project-new-task",
                        Button::new("project-new-task", "New task").variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
                            cx.listener(move |this, _, window, cx| this.open_new_task(ix, window, cx)),
                        ),
                    ))
                    .child(probed(
                        "project-settings",
                        Button::new("project-settings", "⋯").variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
                            cx.listener(move |this, _, window, cx| this.open_settings_section(SettingsSection::Project(ix), window, cx)),
                        ),
                    )),
            )
            .into_any_element()
    }

    /// Who is on the project: whoever holds one of its tasks or has a live run in it, by id.
    fn project_agents(&self, company: &CompanyView, ix: usize, tasks: &[HomeTask]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let id = company.projects[ix].id.as_str();
        let mut add = |fox: &str| {
            if fox != GOD && company.profile(fox).is_some() && !out.iter().any(|seen| seen == fox) {
                out.push(fox.to_string());
            }
        };
        for item in tasks.iter().filter(|item| item.flow != Flow::Done) {
            if let Some(fox) = &item.row.fox {
                add(fox);
            }
        }
        for run in company.home.runs.iter().filter(|run| run.project == id) {
            if let Some(fox) = &run.fox {
                add(fox);
            }
        }
        out
    }

    /// ID, Task, Agent, Runtime, Status and Spend: a row opens the task's page.
    /// The tasks table; `archived` (on the Tasks tab): how many archived tasks there are and
    /// whether the table lists them, for its Archived switch.
    #[allow(clippy::too_many_arguments)]
    fn tasks_table(
        &self,
        company: &CompanyView,
        project: &ProjectView,
        lines: Vec<TaskLine>,
        overview: bool,
        archived: Option<(usize, bool)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let head = |text: &'static str| div().text_xs().text_color(theme.muted_foreground).child(text);
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .px(px(14.0))
            .py_2()
            .child(head("ID").w(px(ID_W)).flex_none())
            .child(head("Task").flex_1().min_w_0())
            .child(head("Bot").w(px(AGENT_W)).flex_none())
            .child(head("Agent").w(px(RUNTIME_W)).flex_none())
            .child(head("Status").w(px(STATUS_W)).flex_none())
            .child(head("Spend").w(px(SPEND_W)).flex_none().flex().justify_end());
        let empty = lines.is_empty();
        let rows: Vec<AnyElement> = lines
            .into_iter()
            .enumerate()
            .map(|(ix, line)| {
                let fox = line.fox.as_deref().and_then(|id| company.profile(id));
                let agent = match fox {
                    Some(fox) => div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(fox_badge(&fox.name, fox.portrait.as_ref(), 18.0))
                        .child(div().truncate().child(fox.name.clone())),
                    None => div().truncate().text_color(theme.muted_foreground).child("Nobody yet"),
                };
                let runtime = match line.runtime.as_deref() {
                    Some(id) => div().min_w_0().truncate().text_color(theme.muted_foreground).child(self.agent_label(id)),
                    None => div().text_color(theme.muted_foreground).child("–"),
                };
                let live = matches!(line.state, loomfox_core::task_state::TaskState::Working { .. });
                let project_id = project.id.clone();
                let key = line.key.clone();
                probed(
                    format!("project-task-{ix}"),
                    div()
                        .id(("project-task", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .border_t_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        // A row whose bot is at work on it is warmed, as on the board.
                        .when(live, |this| this.bg(gpui::rgb(0x1A1612)))
                        .hover(|this| this.bg(theme.accent))
                        .child(div().w(px(ID_W)).flex_none().truncate().text_xs().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(line.label))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().child(line.title))
                                .children(line.waits.map(|waits| {
                                    probed(format!("project-task-waits-{ix}"), div().truncate().text_xs().text_color(theme.muted_foreground).child(waits))
                                })),
                        )
                        .child(agent.w(px(AGENT_W)).flex_none())
                        .child(runtime.w(px(RUNTIME_W)).flex_none())
                        .child(
                            div()
                                .w(px(STATUS_W))
                                .flex_none()
                                .flex()
                                .overflow_hidden()
                                .child(state_badge(&line.state, format!("project-task-{ix}"), theme, cx)),
                        )
                        .child(
                            div()
                                .w(px(SPEND_W))
                                .flex_none()
                                .flex()
                                .justify_end()
                                .text_xs()
                                .font_features(crate::tokens::fonts::numeric())
                                .text_color(if line.spend.is_some() { theme.foreground } else { theme.muted_foreground })
                                .child(line.spend.map(dollars).unwrap_or_else(|| "–".into())),
                        )
                        // The task's page, in Companies.
                        .on_click(cx.listener(move |this, _, window, cx| this.open_task_page(&project_id, &key, window, cx))),
                )
            })
            .collect();
        let all = overview.then(|| {
            div().ml_auto().child(probed(
                "project-all-tasks",
                Button::new("project-all-tasks", "All tasks").variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.co.project_tab = ProjectTab::Tasks;
                        cx.notify();
                    }),
                ),
            ))
        });
        let showing_archived = archived.is_some_and(|(_, on)| on);
        let archived_switch = archived.filter(|(count, on)| *count > 0 || *on).map(|(count, on)| {
            div().ml_auto().child(probed(
                "project-archived",
                Button::new("project-archived", if on { "Back to open tasks".to_string() } else { format!("Archived {count}") })
                    .variant(if on { ButtonVariant::Secondary } else { ButtonVariant::Outline })
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.co.project_archived = !on;
                        cx.notify();
                    })),
            ))
        });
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
                    .px(px(14.0))
                    .py_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(heading(if showing_archived { "Archived tasks" } else { "Tasks" }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(if showing_archived { "off the board; Unarchive on a task's page brings it back" } else { "open first" }),
                    )
                    .children(all)
                    .children(archived_switch),
            )
            .child(header)
            .children(rows)
            .when(empty, |this| {
                this.child(
                    div()
                        .px_4()
                        .py_4()
                        .border_t_1()
                        .border_color(theme.border)
                        .text_color(theme.muted_foreground)
                        .child(if showing_archived { "No archived tasks." } else { "No tasks yet. New task starts one." }),
                )
            })
            .into_any_element()
    }

    /// Live runs first, then what happened to its tasks lately.
    fn project_runs(&self, company: &CompanyView, project: &ProjectView, now: u64, overview: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let task_ids: Vec<String> = company
            .task_rows()
            .filter(|row| company.projects.get(row.project).is_some_and(|other| other.id == project.id))
            .filter_map(|row| row.task.as_ref().and_then(|task| task.id.clone()))
            .collect();
        let who = |id: &str| -> (String, Option<std::path::PathBuf>) {
            if id == GOD {
                ("You".to_string(), None)
            } else {
                company.profile(id).map(|fox| (fox.name.clone(), fox.portrait.clone())).unwrap_or_else(|| (id.to_string(), None))
            }
        };
        // A line that names no one shows no face and no name, rather than a blank circle.
        let line = |dot: Hsla, name: String, portrait: Option<std::path::PathBuf>, text: String, when: String| {
            let named = !name.is_empty();
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_none().size(px(6.0)).rounded_full().bg(dot))
                .when(named, |this| this.child(fox_badge(&name, portrait.as_ref(), 18.0)).child(div().flex_none().child(name)))
                .child(div().flex_1().min_w_0().truncate().text_color(theme.muted_foreground).child(text))
                .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(when))
                .into_any_element()
        };
        // All of it on the Runs tab; a few lines on the Overview.
        let events = if overview { 3 } else { 30 };
        let mut rows: Vec<AnyElement> = Vec::new();
        // The tasks running now, by id: their live line above already says they started.
        let live: std::collections::HashSet<String> = company
            .home
            .runs
            .iter()
            .filter(|run| run.project == project.id)
            .filter_map(|run| run.task_key.as_deref())
            .filter_map(|key| {
                company
                    .task_rows()
                    .filter(|row| company.projects.get(row.project).is_some_and(|other| other.id == project.id))
                    .filter_map(|row| row.task.as_ref())
                    .find(|task| task.key == key)
                    .and_then(|task| task.id.clone())
            })
            .collect();
        for run in company.home.runs.iter().filter(|run| run.project == project.id) {
            let (name, portrait) = run.fox.as_deref().map(&who).unwrap_or_else(|| (run.agent.clone(), None));
            let what = run.task.clone().or_else(|| run.said().map(crate::shell::organisms::markdown::plain_line)).unwrap_or_else(|| "working".into());
            let state = if run.needs_you { "needs you".to_string() } else { format!("working for {}", elapsed(run.turn_started(), now)) };
            let dot = crate::shell::atoms::glyphs::Glyph::of(&run.state).tint();
            rows.push(line(dot, name, portrait, format!("{what} · {state} · {}", dollars(run.usd)), "now".into()));
        }
        // A move that only says it is yours names no one ([`loomfox_core::activity::Event::shown`]).
        for event in company
            .home
            .activity
            .iter()
            .filter(|event| event.task.as_ref().is_some_and(|id| task_ids.contains(id)))
            .filter(|event| !said_live(&event.verb, event.task.as_deref(), &live))
            .take(events)
            .map(|event| event.shown())
        {
            let (label, flow) = match event.verb.as_str() {
                verb::DONE => ("finished", Flow::Done),
                verb::REVIEW => ("sent for review", Flow::Review),
                verb::STARTED => ("started", Flow::Doing),
                verb::CREATED => ("created", Flow::Todo),
                verb::DISCARDED => ("discarded", Flow::Backlog),
                other => (if other == verb::ASSIGNED { "assigned" } else { "updated" }, Flow::Todo),
            };
            let when = loomfox_core::time::parse_rfc3339(&event.ts).map(|at| loomfox_core::time::ago(at, now)).unwrap_or_default();
            let (name, portrait) = who(&event.by);
            let dot = flow.glyph().tint();
            rows.push(line(dot, name, portrait, format!("{} · {label}", event.title.clone().unwrap_or_default()), when));
        }
        if rows.is_empty() {
            rows.push(quiet("Nothing has run here yet.", theme));
        }
        let all = overview.then(|| {
            div().ml_auto().child(probed(
                "project-all-runs",
                Button::new("project-all-runs", "All runs").variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(cx.listener(|this, _, _, cx| {
                    this.co.project_tab = ProjectTab::Runs;
                    cx.notify();
                })),
            ))
        });
        panel(heading("Recent runs").children(all), rows, theme).into_any_element()
    }

    fn project_channels(&self, company: &CompanyView, channels: &[&loomfox_core::channel::Channel], theme: &Theme, cx: &mut Context<Self>) -> Div {
        let rows: Vec<AnyElement> = channels
            .iter()
            .enumerate()
            .map(|(ix, channel)| {
                let name = channel.name.clone();
                let unread = self.unread(company, &loomfox_core::unread::channel_key(&channel.name));
                probed(
                    format!("project-channel-{ix}"),
                    div()
                        .id(("project-channel", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .cursor_pointer()
                        .text_color(theme.muted_foreground)
                        .hover(|this| this.text_color(theme.foreground))
                        .child(div().flex_none().child("#"))
                        .child(div().flex_1().min_w_0().truncate().child(channel.name.clone()))
                        .when(unread > 0, |this| {
                            this.child(probed(format!("project-unread-{ix}"), div().flex_none().text_xs().text_color(theme.muted_foreground).child(format!("{unread} new"))))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.open_channel(&name, cx))),
                )
            })
            .collect();
        let body = if rows.is_empty() { vec![quiet("No channel is tied to this project.", theme)] } else { rows };
        panel(heading("Channels"), body, theme)
    }

    /// A bot's runs in the project: going, and asking you.
    fn project_bot_runs(company: &CompanyView, project: &ProjectView, fox: &str, now: u64) -> (usize, usize) {
        let runs = || company.home.runs.iter().filter(|run| run.project == project.id && run.fox.as_deref() == Some(fox));
        (runs().filter(|run| run.running(now)).count(), runs().filter(|run| run.needs_you).count())
    }

    /// A bot's word on this project: [`bot_activity`], else its state.
    fn bot_status(company: &CompanyView, project: &ProjectView, fox: &crate::data::FoxView, now: u64, id: String, theme: &Theme, cx: &App) -> AnyElement {
        use crate::shell::atoms::glyphs::Glyph;
        let (running, asking) = Self::project_bot_runs(company, project, &fox.id, now);
        match bot_activity(running, asking) {
            Some(word) if asking > 0 => mark_label(Some(Glyph::NeedsYou), brand::fox_orange(), &word, id, theme, cx),
            Some(word) => mark_label(Some(Glyph::Working), brand::working(), &word, id, theme, cx),
            None => status_label(worker_state(fox, &company.home), id, theme, cx),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn project_agents_card(&self, company: &CompanyView, project: &ProjectView, ix: usize, agents: &[String], now: u64, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let rows: Vec<AnyElement> = agents
            .iter()
            .filter_map(|id| company.profile(id))
            .enumerate()
            .map(|(row, fox)| {
                let role = fox.role.as_deref().map(crate::shell::organisms::workflow_chat::role_label);
                probed(
                    format!("project-agent-{row}"),
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(fox_badge(&fox.name, fox.portrait.as_ref(), 24.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_baseline()
                                .gap_2()
                                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(fox.name.clone()))
                                .children(role.map(|role| div().min_w_0().truncate().text_sm().text_color(theme.muted_foreground).child(role))),
                        )
                        .child(div().flex_none().child(Self::bot_status(company, project, fox, now, format!("project-agent-state-{row}"), theme, cx))),
                )
            })
            .collect();
        let body = if rows.is_empty() { vec![quiet("No bot is on it yet.", theme)] } else { rows };
        // + Add: a new task here for a bot that isn't on the project yet.
        let others: Vec<(String, String)> = company
            .profiles
            .iter()
            .filter(|fox| fox.id != GOD && !fox.pending && fox.blocked.is_none() && !agents.contains(&fox.id))
            .map(|fox| (fox.id.clone(), fox.name.clone()))
            .collect();
        let add = (!others.is_empty()).then(|| {
            let mut menu = DropdownMenu::new("project-add-menu", self.co.project_add)
                .width(px(200.0))
                .trigger(probed(
                    "project-add-bot",
                    Button::new("project-add-bot", "+ Add").variant(ButtonVariant::Ghost).size(ButtonSize::Xs),
                ))
                .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                    this.co.project_add = *open;
                    cx.notify();
                }));
            for (id, name) in others {
                menu = menu.item(MenuItem::new(name).on_select(cx.listener(move |this, _, window, cx| {
                    this.co.project_add = false;
                    this.open_new_task(ix, window, cx);
                    this.assign_new_worktree(Some(id.clone()), cx);
                })));
            }
            div().ml_auto().child(menu)
        });
        panel(heading(format!("Bots on {}", project.name)).children(add), body, theme)
    }

    /// The Bots tab: each bot on the project with its agent, its open tasks and runs here, and
    /// what it spent here this month.
    #[allow(clippy::too_many_arguments)]
    fn project_bots_table(&self, company: &CompanyView, project: &ProjectView, agents: &[String], tasks: &[HomeTask], now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let head = |text: &'static str| div().text_xs().text_color(theme.muted_foreground).child(text);
        let number = |text: String| div().w(px(COUNT_W)).flex_none().flex().justify_end().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(text);
        let spend = company.home.spend_by_project.get(&project.id);
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .child(head("Bot").flex_1().min_w_0())
            .child(head("Agent").w(px(RUNTIME_W)).flex_none())
            .child(head("Open").w(px(COUNT_W)).flex_none().flex().justify_end())
            .child(head("Runs").w(px(COUNT_W)).flex_none().flex().justify_end())
            .child(head("Spend").w(px(COUNT_W)).flex_none().flex().justify_end())
            .child(head("Status").w(px(BOT_STATUS_W)).pl_4().flex_none());
        let rows: Vec<AnyElement> = agents
            .iter()
            .filter_map(|id| company.profile(id))
            .enumerate()
            .map(|(row, fox)| {
                let open = tasks.iter().filter(|item| item.flow != Flow::Done && item.row.fox.as_deref() == Some(fox.id.as_str())).count();
                let runs = company.home.runs.iter().filter(|run| run.project == project.id && run.fox.as_deref() == Some(fox.id.as_str())).count();
                let spent = spend.and_then(|spend| spend.by_fox.get(&Some(fox.id.clone())).copied());
                let role = fox.role.as_deref().map(crate::shell::organisms::workflow_chat::role_label).unwrap_or_default();
                let name = self.agent_label(&fox.agent);
                let id = fox.id.clone();
                probed(
                    format!("project-bot-{row}"),
                    div()
                        .id(("project-bot", row))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_4()
                        .py(px(10.0))
                        .border_t_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(fox_badge(&fox.name, fox.portrait.as_ref(), 22.0))
                                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(fox.name.clone()))
                                .child(div().min_w_0().truncate().text_sm().text_color(theme.muted_foreground).child(role)),
                        )
                        .child(
                            div()
                                .w(px(RUNTIME_W))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .when(!fox.agent.is_empty(), |this| this.child(agent_mark(&fox.agent, &name, 18.0)).child(div().truncate().text_color(theme.muted_foreground).child(name))),
                        )
                        .child(number(open.to_string()))
                        .child(number(runs.to_string()))
                        .child(number(spent.map(dollars).unwrap_or_else(|| "–".into())))
                        .child(div().w(px(BOT_STATUS_W)).pl_4().flex_none().child(Self::bot_status(company, project, fox, now, format!("project-bot-state-{row}"), theme, cx)))
                        // The bot's own page.
                        .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Worker(id.clone()), cx))),
                )
            })
            .collect();
        let empty = rows.is_empty();
        div()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .overflow_hidden()
            .child(div().flex().items_center().gap_2().px_4().pt_3().pb_1().child(heading(format!("Bots on {}", project.name))))
            .child(header)
            .children(rows)
            .when(empty, |this| {
                this.child(div().px_4().py_4().border_t_1().border_color(theme.border).text_color(theme.muted_foreground).child("No bot is on it yet. Give one a task here to add it."))
            })
            .into_any_element()
    }

    /// Each ask with its answer beside it: the action (Approve, Answer…) runs from here, and an
    /// approval can be opened first.
    #[allow(clippy::too_many_arguments)]
    fn project_needs(&self, company: &CompanyView, project: &ProjectView, needs: &[Need], on_you: &[&HomeTask], now: u64, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let count = needs.len() + on_you.len();
        let mut rows: Vec<AnyElement> = needs
            .iter()
            .enumerate()
            .map(|(ix, need)| {
                let NeedParts { who, portrait, mut title, line, action, open, act } = self.need_parts(company, need, now);
                let approval = matches!(act, NeedAction::Approve(_));
                // A question on a task is answered here, as on the org chart: its quick replies,
                // or Reply… to write one.
                let question = match (need, &act) {
                    (Need::Question(run), NeedAction::Answer(_)) if run.task_key.is_some() && (action.as_ref() == t!("needs.answer") || action.as_ref() == t!("needs.reply")) => Some(run),
                    _ => None,
                };
                let buttons = match question {
                    Some(run) => {
                        let asked = match &run.state {
                            loomfox_core::task_state::TaskState::NeedsYou { question, .. } => question.clone(),
                            _ => String::new(),
                        };
                        let replies = quick_replies(&asked);
                        if let Some((plain, _)) = &replies {
                            title = title.replace(asked.trim(), plain);
                        }
                        let answering = self.co.project_answer.as_ref().filter(|(file, _)| *file == run.file).map(|(_, input)| input.clone());
                        self.project_quick_replies(ix, &run.file, replies.map(|(_, options)| options).unwrap_or_default(), answering, cx)
                    },
                    None => {
                        let primary = act.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .mt_1()
                            .child(probed(
                                format!("project-need-act-{ix}"),
                                chalk_button(
                                    (SharedString::from("project-need-act"), ix),
                                    action,
                                    cx.listener(move |this, _, window, cx| this.need_action(primary.clone(), window, cx)),
                                ),
                            ))
                            .when(approval, |this| {
                                this.child(
                                    Button::new(("project-need-open", ix), "Open").variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(
                                        cx.listener(move |this, _, _, cx| this.go(open.clone(), cx)),
                                    ),
                                )
                            })
                    },
                };
                probed(
                    format!("project-need-{ix}"),
                    div()
                        .w_full()
                        .flex()
                        .gap_3()
                        .when(ix > 0, |this| this.pt_2().border_t_1().border_color(theme.border))
                        .child(fox_badge(&who, portrait.as_ref(), 24.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                                .child(div().text_sm().text_color(theme.muted_foreground).child(line))
                                .child(buttons),
                        ),
                )
            })
            .collect();
        for (n, item) in on_you.iter().enumerate() {
            let ix = needs.len() + n;
            rows.push(self.project_task_need(company, project, item, ix, theme, cx));
        }
        let badge = (count > 0).then(|| {
            div().px_2().rounded_full().bg(gpui::rgb(0x3A2A1A)).text_xs().font_weight(FontWeight::SEMIBOLD).text_color(brand::apricot()).child(count.to_string())
        });
        let notice = self.co.project_notice.clone().map(|notice| {
            probed("project-answer-notice", div().text_xs().text_color(theme.muted_foreground).child(notice))
        });
        let mut body = if rows.is_empty() { vec![quiet("Nothing waits on you here.", theme)] } else { rows };
        body.extend(notice);
        panel(heading("Needs you").children(badge), body, theme).when(count > 0, |this| this.border_color(gpui::rgb(0x5A4630)))
    }

    /// A task that waits on you, as a Needs you card: who asks and for what, then the answer.
    /// One in review opens on its page, where you look at the work; one held for you is let go
    /// here (No longer waiting) or opened.
    fn project_task_need(&self, company: &CompanyView, project: &ProjectView, item: &HomeTask, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let fox = item.row.fox.as_deref().and_then(|id| company.profile(id));
        let who = fox.map(|fox| fox.name.clone()).unwrap_or_else(|| "A task".into());
        let portrait = fox.and_then(|fox| fox.portrait.clone());
        let id = item.task.id.clone().unwrap_or_else(|| item.task.key.clone());
        let held = item.task.blocked.as_ref().filter(|blocked| blocked.by.eq_ignore_ascii_case("you"));
        let (title, line) = match held {
            Some(blocked) => (format!("{who} waits on you for {id}"), if blocked.reason.is_empty() { item.task.title.clone() } else { format!("{}: {}", item.task.title, blocked.reason) }),
            None => (format!("{who} wants a review of {id}"), item.task.title.clone()),
        };
        let (project_id, key) = (project.id.clone(), item.task.key.clone());
        let open = {
            let (project_id, key) = (project_id.clone(), key.clone());
            cx.listener(move |this, _, window, cx| this.open_task_page(&project_id, &key, window, cx))
        };
        let primary = match held {
            Some(_) => {
                let (path, key) = (project.path.clone(), key.clone());
                chalk_button((SharedString::from("project-need-act"), ix), "No longer waiting", cx.listener(move |this, _, _, cx| {
                    this.unblock_project_task(&path, &key, cx);
                }))
            },
            None => chalk_button((SharedString::from("project-need-act"), ix), "Review", open),
        };
        let buttons = div().flex().items_center().gap_2().mt_1().child(probed(format!("project-need-act-{ix}"), primary)).when(held.is_some(), |this| {
            this.child(
                Button::new(("project-need-open", ix), "Open task").variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(
                    cx.listener(move |this, _, window, cx| this.open_task_page(&project_id, &key, window, cx)),
                ),
            )
        });
        probed(
            format!("project-need-{ix}"),
            div()
                .w_full()
                .flex()
                .gap_3()
                .when(ix > 0, |this| this.pt_2().border_t_1().border_color(theme.border))
                .child(fox_badge(&who, portrait.as_ref(), 24.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(line))
                        .child(buttons),
                ),
        )
    }

    /// Lets a task held for you go on (its `blocked` cleared), from the Project page.
    fn unblock_project_task(&mut self, project: &std::path::Path, key: &str, cx: &mut Context<Self>) {
        let foxes: Vec<String> = self.current_company().map(|company| company.profiles.iter().map(|fox| fox.id.clone()).collect()).unwrap_or_default();
        let project = loomfox_core::Project::open(project.to_path_buf());
        let result = loomfox_core::task::get(&project, &foxes, key).and_then(|task| loomfox_core::task::set_blocked(&project, &task, None));
        self.co.error = result.err();
        self.reload(cx);
        cx.notify();
    }

    /// A question's answers on the Project page: a button per quick reply, then Reply…, which
    /// opens a box to write one. Each goes into the task's chat and is typed into the session.
    fn project_quick_replies(
        &self,
        ix: usize,
        file: &std::path::Path,
        options: Vec<&str>,
        answering: Option<gpui::Entity<TextInput>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = div().flex().flex_wrap().items_center().gap_2().mt_1();
        if let Some(input) = answering {
            return row
                .child(probed(format!("project-answer-text-{ix}"), div().w_full().child(input)))
                .child(probed(
                    format!("project-answer-send-{ix}"),
                    Button::new(("project-answer-send", ix), "Send").size(ButtonSize::Xs).on_click(cx.listener(|this, _, _, cx| this.send_project_answer(None, cx))),
                ))
                .child(Button::new(("project-answer-cancel", ix), "Cancel").variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.co.project_answer = None;
                        cx.notify();
                    },
                )));
        }
        let mut row = row;
        for (n, option) in options.into_iter().enumerate() {
            let (file, text) = (file.to_path_buf(), option.to_string());
            row = row.child(probed(
                format!("project-need-reply-{ix}-{n}"),
                Button::new(SharedString::from(format!("project-need-reply-{ix}-{n}")), option.to_string())
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(move |this, _, _, cx| this.send_project_answer(Some((file.clone(), text.clone())), cx))),
            ));
        }
        let file = file.to_path_buf();
        row.child(probed(
            format!("project-need-write-{ix}"),
            Button::new(("project-need-write", ix), "Reply…").variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(cx.listener(
                move |this, _, window, cx| {
                    let input = cx.new(|cx| TextInput::new(cx).placeholder("Your answer"));
                    window.focus(&gpui::Focusable::focus_handle(&input, cx), cx);
                    this.co.project_answer = Some((file.clone(), input));
                    this.co.project_notice = None;
                    cx.notify();
                },
            )),
        ))
    }

    /// Sends a quick reply (`picked`), else the answer written in Reply…'s box.
    fn send_project_answer(&mut self, picked: Option<(std::path::PathBuf, String)>, cx: &mut Context<Self>) {
        let Some((file, text)) = picked.or_else(|| {
            self.co.project_answer.as_ref().map(|(file, input)| (file.clone(), input.read(cx).text().to_string()))
        }) else {
            return;
        };
        match self.answer_session(&file, &text) {
            Ok(notice) => {
                self.co.project_answer = None;
                self.co.error = None;
                self.co.project_notice = Some(notice);
            },
            Err(error) => self.co.error = Some(error),
        }
        self.reload(cx);
        cx.notify();
    }

    /// The project's spend this month against the company's budget; on the Spend tab, also who
    /// spent it.
    fn project_spend(&self, company: &CompanyView, project: &ProjectView, full: bool, theme: &Theme) -> Div {
        let home = &company.home;
        let mine = home.spend_by_project.get(&project.id);
        let spent = mine.map(|spend| spend.usd).unwrap_or(0.0);
        let limits: f64 = company.profiles.iter().filter_map(crate::shell::templates::companies::limit_usd).sum();
        let budget = home.budget.map(|budget| budget.monthly_usd).or((limits > 0.0).then_some(limits));
        let share = budget.filter(|budget| *budget > 0.0).map(|budget| (spent / budget).clamp(0.0, 1.0)).unwrap_or(0.0);
        let used = match budget {
            Some(budget) => format!("{} of {}", dollars(spent), dollars(budget)),
            None => dollars(spent),
        };
        let bar = div()
            .h(px(6.0))
            .rounded(px(6.0))
            .overflow_hidden()
            .bg(gpui::rgb(0x232326))
            .child(div().h_full().bg(brand::fox_orange()).w(gpui::relative(share as f32)));
        let name = if full { format!("Spend · {}", month_name(&home.month)) } else { "Spend".to_string() };
        let title = div().child(heading(name)).child(div().ml_auto().text_xs().text_color(theme.muted_foreground).child(used));
        let note = |text: String| div().text_xs().text_color(theme.muted_foreground).child(text).into_any_element();
        let mut body = vec![bar.into_any_element()];
        if full {
            let mut by_fox: Vec<(Option<&str>, f64)> =
                mine.map(|spend| spend.by_fox.iter().map(|(fox, usd)| (fox.as_deref(), *usd)).collect()).unwrap_or_default();
            by_fox.sort_by(|a, b| b.1.total_cmp(&a.1));
            for (ix, (fox, usd)) in by_fox.into_iter().enumerate() {
                let (name, portrait) = match fox {
                    Some(id) => company.profile(id).map(|fox| (fox.name.clone(), fox.portrait.clone())).unwrap_or_else(|| (id.to_string(), None)),
                    None => ("You".to_string(), None),
                };
                body.push(probed(
                    format!("project-spend-{ix}"),
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(fox_badge(&name, portrait.as_ref(), 18.0))
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(dollars(usd))),
                ));
            }
            if mine.is_none() {
                body.push(note("Nothing was spent on this project this month.".into()));
            }
            body.push(note(format!("The whole company spent {} this month; Spend shows every bot.", dollars(home.spend))));
        }
        body.push(note("To see the code, switch to Code in the top bar.".into()));
        panel(title, body, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_running_now_is_not_listed_again_as_started() {
        let live = std::collections::HashSet::from(["SLL-1".to_string()]);
        assert!(said_live(verb::STARTED, Some("SLL-1"), &live), "its live line says it");
        assert!(!said_live(verb::STARTED, Some("SLL-2"), &live), "another task's start stays");
        assert!(!said_live(verb::DONE, Some("SLL-1"), &live), "other moves stay");
        assert!(!said_live(verb::STARTED, None, &live));
    }

    #[test]
    fn a_bot_on_the_project_says_what_it_is_doing_there() {
        assert_eq!(bot_activity(0, 0), None);
        assert_eq!(bot_activity(1, 0).as_deref(), Some("Working"));
        assert_eq!(bot_activity(2, 0).as_deref(), Some("Working · 2 runs"));
        assert_eq!(bot_activity(1, 1).as_deref(), Some("Needs you"));
    }

    #[test]
    fn a_task_waits_on_you_in_review_or_held_for_you() {
        use loomfox_core::task::Blocked;
        let you = Blocked { by: "you".into(), reason: "reconnect YouTube".into() };
        let bram = Blocked { by: "bram".into(), reason: String::new() };
        assert!(task_waits_on_you(Flow::Review, None));
        assert!(task_waits_on_you(Flow::Todo, Some(&you)));
        assert!(!task_waits_on_you(Flow::Todo, Some(&bram)), "held for another bot");
        assert!(!task_waits_on_you(Flow::Doing, None));
    }

    #[test]
    fn the_bots_tab_is_the_third() {
        assert_eq!(ProjectTab::from_index(2), ProjectTab::Bots);
        assert_eq!(ProjectTab::from_index(9), ProjectTab::Overview);
        assert_eq!(ProjectTab::named("bots"), ProjectTab::Bots);
        assert_eq!(ProjectTab::named(""), ProjectTab::Overview);
    }

    #[test]
    fn a_task_behind_open_dependencies_says_what_it_waits_on() {
        use loomfox_core::task_state::TaskState;
        let deps = vec!["ALX-11".to_string()];
        assert_eq!(waits_line(&TaskState::WaitingOn { on: "ALX-11".into() }, &deps).as_deref(), Some("Queued · waits on ALX-11"));
        assert_eq!(waits_line(&TaskState::Queued, &deps).as_deref(), Some("Queued · waits on ALX-11"));
        assert_eq!(waits_line(&TaskState::Queued, &[]), None, "nothing open before it");
        assert_eq!(waits_line(&TaskState::Working { detail: None }, &deps), None, "it runs");
        assert_eq!(waits_line(&TaskState::Done, &deps), None);
    }
}
