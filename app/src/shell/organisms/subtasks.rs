//! A task's sub-tasks, in its brief under the description (boards tdc-subtasks-empty,
//! tdc-subtasks-adding, tdc-subtasks-list). They are part of what the task is; the panel only
//! counts them ([`Shell::subtasks_count_value`]), it never repeats the list.
//!
//! - Empty: the Sub-tasks heading, a dashed "Add a sub-task" row (S anywhere on the page), one
//!   line on what a sub-task is, and, only when the description has a list, a text button that
//!   turns each item into a sub-task.
//! - Adding: inline ([`SubtaskAdd`]), each new sub-task made the way any task is made: To do,
//!   its bot not woken (the parent says when, or Start on its page).
//! - The list: per row a drag grip (hover), a done toggle, its id, title, live status, the
//!   assignee's face (click to change it) with the agent's mark, and open (hover). "N of M
//!   done" with a bar, and + Add. Right-click: Open, Move up/down (⌥↑/⌥↓), Remove from the
//!   parent (unlinks it, the task stays) and Delete (the task store's discard, after a
//!   confirm). All done, the list folds to its summary row.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, Focusable, Entity, FontWeight, KeyDownEvent, MouseButton, PathBuilder, SharedString, Subscription, Window, canvas,
    div, point, prelude::*, px, relative, rgb,
};
use loomfox_core::fox::GOD;
use loomfox_core::task::{self, NewTask, Task, TaskStatus};
use loomfox_core::task_state::TaskState;

use crate::data::{CompanyView, TaskRow};
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::atoms::logos::agent_mark;
use crate::shell::molecules::foxes::{fox_avatar, you_avatar};
use crate::shell::molecules::subtask_add::{AddEvent, BotChoice, Pick, SubtaskAdd};
use crate::shell::molecules::task_state::glyph_word;
use crate::shell::organisms::home_work::row_state;
use crate::shell::pages::onboarding::probed;
use crate::tokens::icons::{
    ARROW_DOWN, ARROW_UP, CHECK, CHEVRON_RIGHT, CIRCLE, EXTERNAL_LINK, GRIP_VERTICAL, LIST, PLUS, TRASH, X, icon,
};
use crate::tokens::theme::Theme;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::{Align, Side};
use crate::ui::tooltip::Tooltip;

/// The sub-tasks section's own state, kept on the task page.
#[derive(Default)]
pub(in crate::shell) struct SubtasksUi {
    /// The inline add row, while adding.
    pub add: Option<(Entity<SubtaskAdd>, Subscription)>,
    /// The row under the pointer (its id): its grip and open button show.
    pub hovered: Option<String>,
    /// The row whose menu is open (right-click).
    pub menu: Option<String>,
    /// The row whose assignee menu is open (its face).
    pub who_menu: Option<String>,
    /// A folded list (every sub-task done) opened again.
    pub unfolded: bool,
    /// Sub-tasks being made, so a second Enter doesn't race the first.
    pub making: usize,
    /// The section's width as last laid out: narrow rows give their title the room.
    pub width: std::rc::Rc<std::cell::Cell<f32>>,
}

/// Under this column width a row shows its status as the glyph alone (the word in a tooltip).
const STATUS_WORDS_W: f32 = 560.0;
/// A row's parts besides its title, without the status word and agent mark: grip, done toggle,
/// id, glyph, face, open button, the gaps between them and the row's padding.
const ROW_FIXED_W: f32 = 16.0 + 18.0 + 54.0 + 12.0 + 18.0 + 24.0 + 6.0 * 10.0 + 10.0;
/// The agent mark and the gap before it.
const ROW_MARK_W: f32 = 14.0 + 4.0;
/// The share of the row the title keeps before the agent mark gives way.
const TITLE_SHARE: f32 = 0.6;

/// What a row of a section `width` wide shows beside its title: (the status word, the agent
/// mark). Unknown width (0, before the first layout): everything.
pub(in crate::shell) fn row_extras(width: f32) -> (bool, bool) {
    if width <= 0.0 {
        return (true, true);
    }
    let words = width >= STATUS_WORDS_W;
    // A status word is about as wide as "Done"–"Working 3m"; reckon its widest.
    let word_w = if words { 84.0 + 6.0 } else { 0.0 };
    let title_with_mark = width - ROW_FIXED_W - word_w - ROW_MARK_W;
    (words, title_with_mark >= width * TITLE_SHARE)
}

/// One sub-task as its row shows it.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct SubRow {
    pub id: String,
    pub key: String,
    pub n: Option<u32>,
    pub title: String,
    pub status: TaskStatus,
    pub fox: Option<String>,
    pub agent: Option<String>,
    /// Its project, by index into the company's projects, and its row's folder.
    pub project: usize,
    pub path: PathBuf,
}

/// `parent`'s sub-tasks in the order it keeps (`order`), the rest after by number. Discarded
/// (deleted) and archived ones are gone from the list.
pub(in crate::shell) fn sub_rows(company: &CompanyView, parent: &Task, order: &[String]) -> Vec<SubRow> {
    let Some(parent_id) = parent.id.as_deref() else { return Vec::new() };
    let rows: Vec<SubRow> = company
        .task_rows()
        .filter_map(|row| {
            let task = row.task.as_ref()?;
            (task.parent.as_deref() == Some(parent_id) && task.status != TaskStatus::Discarded && !task.archived).then(|| SubRow {
                id: task.id.clone().unwrap_or_else(|| task.key.clone()),
                key: task.key.clone(),
                n: task.n,
                title: task.title.clone(),
                status: task.status,
                fox: row.fox.clone(),
                agent: task.agent.clone(),
                project: row.project,
                path: row.path.clone(),
            })
        })
        .collect();
    task::ordered_subtasks(order, rows, |row| (Some(row.id.as_str()), row.n))
}

/// How many of the rows are done, of how many.
pub(in crate::shell) fn done_of(rows: &[SubRow]) -> (usize, usize) {
    (rows.iter().filter(|row| row.status == TaskStatus::Done).count(), rows.len())
}

/// Whether the list folds to its summary row: every sub-task done (until opened again).
pub(in crate::shell) fn folds(rows: &[SubRow], unfolded: bool) -> bool {
    !unfolded && !rows.is_empty() && rows.iter().all(|row| row.status == TaskStatus::Done)
}

/// `ids` with `id` moved to where `target` is (a drag onto that row).
pub(in crate::shell) fn moved_to(ids: &[String], id: &str, target: &str) -> Vec<String> {
    let mut ids = ids.to_vec();
    let (Some(from), Some(to)) = (ids.iter().position(|each| each == id), ids.iter().position(|each| each == target)) else {
        return ids;
    };
    let item = ids.remove(from);
    ids.insert(to, item);
    ids
}

/// The words beside a row's status shape: "To do" for one not started, "Working 3m" with how
/// long its session has worked, else the state's own word.
pub(in crate::shell) fn status_word(state: &TaskState, status: TaskStatus, working_since: Option<u64>, now: u64) -> String {
    match state {
        TaskState::Queued | TaskState::NoSession if status == TaskStatus::Todo => t!("tasks.status_todo").into_owned(),
        TaskState::Working { .. } => match working_since {
            Some(since) => t!("tasks.working_for", age = crate::i18n::age(now.saturating_sub(since))).into_owned(),
            None => t!("session.state.working").into_owned(),
        },
        state => crate::shell::molecules::task_state::badge_word(state).to_string(),
    }
}

/// What is dragged when a row's grip is: that sub-task.
#[derive(Clone, Debug)]
pub(in crate::shell) struct DraggedSub {
    pub id: String,
    pub title: String,
}

impl Render for DraggedSub {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.0))
            .h(px(32.0))
            .flex()
            .items_center()
            .rounded(px(10.0))
            .bg(rgb(0x1E1E21))
            .border_1()
            .border_color(rgb(0x3a3a3d))
            .text_size(px(13.5))
            .text_color(rgb(0xE8E7EA))
            .shadow_lg()
            .child(self.title.clone())
    }
}

/// A small ring filled `done` of `total` of the way round, in the done colour.
pub(in crate::shell) fn count_ring(done: usize, total: usize, size: f32) -> AnyElement {
    let share = if total == 0 { 0.0 } else { done as f32 / total as f32 };
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let center = bounds.center();
            let radius = (f32::from(bounds.size.width.min(bounds.size.height)) / 2.0) - 1.0;
            let arc = |from: f32, to: f32| {
                let mut path = PathBuilder::stroke(px(1.6));
                let steps = 48;
                for step in 0..=steps {
                    let angle = from + (to - from) * step as f32 / steps as f32;
                    let at = point(center.x + px(radius * angle.cos()), center.y + px(radius * angle.sin()));
                    if step == 0 {
                        path.move_to(at);
                    } else {
                        path.line_to(at);
                    }
                }
                path.build().ok()
            };
            let start = -std::f32::consts::FRAC_PI_2;
            let full = std::f32::consts::TAU;
            if let Some(path) = arc(start, start + full) {
                window.paint_path(path, rgb(0x3a3a3d));
            }
            if share > 0.0
                && let Some(path) = arc(start, start + full * share)
            {
                window.paint_path(path, rgb(0xFFF5DF));
            }
        },
    )
    .flex_none()
    .size(px(size))
    .into_any_element()
}

/// [`probed`] for a full-width row that may shrink below its content.
fn probed_row(name: impl Into<String>, element: impl IntoElement) -> AnyElement {
    let name = name.into();
    div()
        .w_full()
        .min_w_0()
        .flex()
        .on_children_prepainted(move |bounds, _, _| {
            if let Some(bounds) = bounds.first() {
                crate::probe::record(name.clone(), *bounds);
            }
        })
        .child(element)
        .into_any_element()
}

/// The thin bar beside the heading's count.
fn progress_bar(done: usize, total: usize) -> AnyElement {
    let share = if total == 0 { 0.0 } else { done as f32 / total as f32 };
    div()
        .flex_shrink(1.0)
        .min_w(px(24.0))
        .w(px(96.0))
        .h(px(4.0))
        .rounded_full()
        .bg(rgb(0x232326))
        .overflow_hidden()
        .child(div().h_full().w(relative(share)).rounded_full().bg(rgb(0xFFF5DF)))
        .into_any_element()
}

/// The done toggle: a ring, or a filled check once done.
fn done_toggle(done: bool) -> AnyElement {
    if done {
        div()
            .size(px(16.0))
            .rounded_full()
            .bg(rgb(0xFFF5DF))
            .flex()
            .items_center()
            .justify_center()
            .child(icon(CHECK).size(px(11.0)).text_color(rgb(0x0B0B0C)))
            .into_any_element()
    } else {
        icon(CIRCLE).size(px(16.0)).text_color(rgb(0x8E8D91)).into_any_element()
    }
}

impl Shell {
    /// The task's sub-tasks as their rows show them.
    fn shown_subtasks(&self, company: &CompanyView) -> Vec<SubRow> {
        let Some(data) = &self.tp.data else { return Vec::new() };
        sub_rows(company, &data.task, &data.subtask_order)
    }

    /// The bots a sub-task may go to, with the agent each starts.
    fn subtask_bots(&self, company: &CompanyView) -> Vec<BotChoice> {
        company
            .profiles
            .iter()
            .filter(|fox| !fox.pending)
            .map(|fox| {
                let agent = self.agents.worker_agent(&fox.agent);
                let name = self.agent_label(&agent);
                BotChoice { id: fox.id.clone(), name: fox.name.clone(), role: fox.role.clone(), portrait: fox.portrait.clone(), agent: (agent, name) }
            })
            .collect()
    }

    /// Opens the inline add row (the dashed row, + Add, S, or the ⋯ menu's Add sub-task).
    pub(in crate::shell) fn start_subtask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((add, _)) = &self.tp.subs.add {
            let handle = add.read(cx).input().read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            return;
        }
        let Some(company) = self.current_company() else { return };
        let Some(data) = &self.tp.data else { return };
        let bots = self.subtask_bots(company);
        let agents: Vec<(String, String)> = self.installed_agents().into_iter().map(|spec| (spec.id, spec.name)).collect();
        // The parent's assignee to start with; a parent of yours makes to-dos of yours.
        let pick = match data.task.fox.clone() {
            Some(fox) if bots.iter().any(|bot| bot.id == fox) => Pick::Bot(fox),
            _ => Pick::You,
        };
        let add = cx.new(|cx| SubtaskAdd::new(bots, agents, pick, window, cx));
        let events = cx.subscribe_in(&add, window, |this, _, event: &AddEvent, window, cx| match event {
            AddEvent::Add { title, fox, agent } => this.make_subtasks(vec![title.clone()], fox.clone(), agent.clone(), window, cx),
            AddEvent::Done => {
                this.tp.subs.add = None;
                window.focus(&this.tp.focus, cx);
                cx.notify();
            },
        });
        self.tp.subs.add = Some((add, events));
        cx.notify();
    }

    /// Makes sub-tasks of the shown task, one per title, the way any task is made: To do, by
    /// you, its bot not woken. `agent` is kept only when it isn't the bot's own.
    fn make_subtasks(&mut self, titles: Vec<String>, fox: Option<String>, agent: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = &self.tp.data else { return };
        let Some(parent) = data.task.id.clone() else {
            self.co.error = Some(t!("sub.needs_id").into());
            cx.notify();
            return;
        };
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == data.project_id) else { return };
        let own = fox.as_deref().and_then(|fox| company.profile(fox)).map(|bot| self.agents.worker_agent(&bot.agent));
        let agent = agent.filter(|agent| Some(agent) != own.as_ref());
        let project = loomfox_core::Project::open(project.path.clone());
        let goal = data.task.goal;
        let made = titles.len();
        self.tp.subs.making += made;
        self.co.error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            for title in titles {
                let new = NewTask {
                    title,
                    fox: fox.clone(),
                    agent: agent.clone(),
                    goal,
                    parent: Some(parent.clone()),
                    by: Some(GOD.to_string()),
                    ..NewTask::default()
                };
                task::create(&project, &new)?;
            }
            Ok::<_, String>(())
        });
        // Only this batch's: another may finish first.
        let count = made;
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.tp.subs.making = this.tp.subs.making.saturating_sub(count);
                if let Err(error) = result {
                    this.co.error = Some(error);
                }
                this.reload(cx);
                this.load_task_page(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// "Make one from each of the N checklist items above": each item of the description's
    /// list becomes a sub-task, given to the parent's assignee (editable after).
    fn subtasks_from_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A second click while they are being made would make every item twice.
        if self.tp.subs.making > 0 {
            return;
        }
        let Some(data) = &self.tp.data else { return };
        let items = task::list_items(&data.task.body);
        let fox = data.task.fox.clone();
        self.make_subtasks(items, fox, None, window, cx);
    }

    /// Runs `change` on sub-task `row` (its own project and task), then reloads.
    fn change_subtask(&mut self, row: &SubRow, cx: &mut Context<Self>, change: impl FnOnce(&loomfox_core::Project, &Task) -> Result<Task, String>) {
        let Some(company) = self.current_company() else { return };
        let Some(project) = company.projects.get(row.project) else { return };
        let project = loomfox_core::Project::open(project.path.clone());
        let result = task::get(&project, &[], &row.key).and_then(|child| change(&project, &child));
        self.co.error = result.err();
        self.reload(cx);
        self.load_task_page(cx);
        cx.notify();
    }

    /// Done by hand: Done, and its bot told in its task's chat (read there, never typed into a
    /// session). Unticked: back to To do.
    fn toggle_subtask_done(&mut self, row: &SubRow, cx: &mut Context<Self>) {
        let done = row.status == TaskStatus::Done;
        let tell = row.fox.is_some() && !done;
        self.change_subtask(row, cx, move |project, child| {
            if done {
                return task::set_status(project, child, TaskStatus::Todo);
            }
            let child = task::set_status(project, child, TaskStatus::Done)?;
            if tell {
                task::post(project, &child, GOD, "I marked this done.")?;
            }
            Ok(child)
        });
    }

    /// Moves sub-task `id` one place up or down, kept in the parent's order.
    fn move_subtask(&mut self, id: &str, up: bool, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let ids: Vec<String> = self.shown_subtasks(company).into_iter().map(|row| row.id).collect();
        self.set_subtask_order(task::moved(&ids, id, up), cx);
    }

    fn set_subtask_order(&mut self, order: Vec<String>, cx: &mut Context<Self>) {
        self.tp.subs.menu = None;
        let Some(company) = self.current_company() else { return };
        let Some(data) = &self.tp.data else { return };
        let Some(project) = company.projects.iter().find(|project| project.id == data.project_id) else { return };
        let project = loomfox_core::Project::open(project.path.clone());
        // Shown at once; written through the parent's file.
        let result = task::set_subtask_order(&project, &data.task, &order);
        if let Some(data) = &mut self.tp.data {
            data.subtask_order = order;
        }
        self.co.error = result.err();
        self.load_task_page(cx);
        cx.notify();
    }

    /// The page's keys for sub-tasks, when nothing else takes them: S adds one, ⌥↑/⌥↓ move the
    /// row under the pointer (or the one whose menu is open). True when it took the key.
    pub(in crate::shell) fn subtasks_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let keys = &event.keystroke;
        let mods = keys.modifiers;
        if keys.key == "s" && !mods.modified() {
            self.start_subtask(window, cx);
            return true;
        }
        if mods.alt
            && !mods.platform
            && !mods.control
            && !mods.shift
            && matches!(keys.key.as_str(), "up" | "down")
            && let Some(id) = self.tp.subs.menu.clone().or_else(|| self.tp.subs.hovered.clone())
        {
            self.move_subtask(&id, keys.key == "up", cx);
            return true;
        }
        false
    }

    /// The Sub-tasks property in the panel: a count ring and "N/M done", or "None yet".
    pub(in crate::shell) fn subtasks_count_value(&self, company: &CompanyView, theme: &Theme) -> AnyElement {
        let (done, total) = done_of(&self.shown_subtasks(company));
        if total == 0 {
            return div().text_color(theme.foreground).child(t!("sub.none_yet")).into_any_element();
        }
        probed(
            "tp-sub-count",
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(count_ring(done, total, 12.0))
                .child(div().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(12.0)).child(format!("{done}/{total}")))
                .child(div().text_color(theme.muted_foreground).child(t!("sub.done"))),
        )
    }

    /// The whole Sub-tasks section, for the brief under the description.
    pub(in crate::shell) fn task_subtasks(&self, company: &CompanyView, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(data) = &self.tp.data else { return div().into_any_element() };
        let rows = self.shown_subtasks(company);
        let (done, total) = done_of(&rows);
        let adding = self.tp.subs.add.as_ref().map(|(add, _)| add.clone());
        let heading = div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(t!("task.subtasks"));
        let count = |done: usize, total: usize| {
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(progress_bar(done, total))
                .child(div().flex_none().whitespace_nowrap().text_size(px(13.0)).text_color(rgb(0x8E8D91)).child(t!("task.plan_done", done = done, total = total)))
        };

        // All done: the summary row alone, which opens the list again.
        if folds(&rows, self.tp.subs.unfolded) && adding.is_none() {
            let faces = rows.iter().filter_map(|row| row.fox.clone()).fold(Vec::<String>::new(), |mut seen, fox| {
                if !seen.contains(&fox) {
                    seen.push(fox);
                }
                seen
            });
            return probed(
                "tp-subs-folded",
                div()
                    .id("tp-subs-folded")
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(28.0))
                    .cursor_pointer()
                    .child(icon(CHEVRON_RIGHT).size(px(12.0)).text_color(rgb(0x8E8D91)))
                    .child(heading)
                    .child(count(done, total))
                    .child(div().flex_1())
                    .child(div().flex().gap(px(2.0)).children(faces.iter().map(|fox| {
                        let bot = company.profile(fox);
                        fox_avatar(bot.map(|bot| bot.name.as_str()).unwrap_or(fox), bot.and_then(|bot| bot.portrait.as_ref()), 18.0)
                    })))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tp.subs.unfolded = true;
                        cx.notify();
                    })),
            );
        }

        let head = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(28.0))
            .child(heading)
            .when(total > 0, |this| this.child(count(done, total)))
            .child(div().flex_1())
            .when(total > 0 && adding.is_none(), |this| {
                this.child(probed(
                    "tp-sub-plus",
                    div()
                        .id("tp-sub-plus")
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(6.0))
                        .h(px(24.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .text_color(rgb(0xAAA9AD))
                        .hover(|this| this.bg(rgb(0x141416)).text_color(rgb(0xF6F5F4)))
                        .child(icon(PLUS).size(px(13.0)).text_color(rgb(0xAAA9AD)))
                        .child(t!("sub.add"))
                        .on_click(cx.listener(|this, _, window, cx| this.start_subtask(window, cx))),
                ))
            });

        let row_els: Vec<AnyElement> = rows.iter().enumerate().map(|(ix, row)| self.subtask_row(company, ix, row, &rows, now, theme, cx)).collect();

        // Empty and not adding: the dashed add row, what a sub-task is, and the list
        // suggestion when the description has one.
        let making = self.tp.subs.making;
        let empty = (rows.is_empty() && adding.is_none() && making == 0).then(|| {
            let items = task::list_items(&data.task.body).len();
            let add_row = div()
                .id("tp-sub-add-row")
                .flex()
                .items_center()
                .gap(px(10.0))
                .h(px(36.0))
                .px(px(10.0))
                .rounded(px(10.0))
                .border_1()
                .border_dashed()
                .border_color(rgb(0x2A2A2D))
                .text_size(px(13.5))
                .text_color(rgb(0x8E8D91))
                .cursor_pointer()
                .hover(|this| this.bg(rgb(0x141416)))
                .child(icon(PLUS).size(px(14.0)).text_color(rgb(0x8E8D91)))
                .child(t!("sub.add_subtask"))
                .child(div().flex_1())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .child(t!("sub.or_press"))
                        .child(
                            div()
                                .px(px(5.0))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(rgb(0x3a3a3d))
                                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                .text_size(px(11.0))
                                .text_color(rgb(0xAAA9AD))
                                .child("S"),
                        ),
                )
                .on_click(cx.listener(|this, _, window, cx| this.start_subtask(window, cx)));
            let suggestion = (items > 0).then(|| {
                probed(
                    "tp-sub-from-list",
                    div()
                        .id("tp-sub-from-list")
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .text_color(theme.foreground)
                        .font_weight(FontWeight::MEDIUM)
                        .hover(|this| this.underline())
                        .child(icon(LIST).size(px(14.0)).text_color(theme.foreground))
                        .child(crate::i18n::count(items, "sub.from_list"))
                        .on_click(cx.listener(|this, _, window, cx| this.subtasks_from_list(window, cx))),
                )
            });
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(probed_row("tp-sub-add-row", add_row.w_full()))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(16.0))
                        .pl(px(2.0))
                        .text_size(px(12.5))
                        .text_color(rgb(0x8E8D91))
                        .child(div().min_w_0().child(t!("sub.each_own")))
                        .children(suggestion),
                )
        });

        let width = self.tp.subs.width.clone();
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.0))
            // The head spans the section: its width decides what the rows show beside titles.
            .on_children_prepainted(move |bounds, window, _| {
                let Some(head) = bounds.first() else { return };
                let was = width.replace(f32::from(head.size.width));
                if row_extras(was) != row_extras(f32::from(head.size.width)) {
                    window.refresh();
                }
            })
            .id("tp-subtasks")
            .child(head)
            .child(div().w_full().min_w_0().flex().flex_col().children(row_els))
            // Sub-tasks being made off the UI thread: a pending line until their rows land.
            .when(making > 0, |this| {
                this.child(probed(
                    "tp-sub-making",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(32.0))
                        .px(px(10.0))
                        .text_size(px(13.0))
                        .text_color(rgb(0x8E8D91))
                        .child(crate::shell::glyph_mark(Glyph::Working, 13.0, "tp-sub-making-mark", theme, cx))
                        .child(crate::i18n::count(making, "sub.making")),
                ))
            })
            .children(adding.map(|add| div().pt(px(2.0)).child(add)))
            .children(empty)
            .into_any_element()
    }

    /// One sub-task's row.
    #[allow(clippy::too_many_arguments)]
    fn subtask_row(&self, company: &CompanyView, ix: usize, row: &SubRow, rows: &[SubRow], now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hovered = self.tp.subs.hovered.as_deref() == Some(row.id.as_str()) || self.tp.subs.menu.as_deref() == Some(row.id.as_str());
        let done = row.status == TaskStatus::Done;
        let task_row: Option<&TaskRow> = company.task_rows().filter_map(|each| each.task.as_ref()).find(|task| task.key == row.key && task.id.as_deref() == Some(row.id.as_str()));
        let state = task_row.map(|task| row_state(company, task, now)).unwrap_or(if done { TaskState::Done } else { TaskState::Queued });
        let project_id = company.projects.get(row.project).map(|project| project.id.clone()).unwrap_or_default();
        let since = company
            .home
            .runs
            .iter()
            .filter(|run| run.task_key.as_deref() == Some(row.key.as_str()) && run.project == project_id)
            .map(|run| run.session.turn_started.unwrap_or(run.started))
            .min();
        let word = status_word(&state, row.status, since, now);
        let (words, with_mark) = row_extras(self.tp.subs.width.get());
        let id = row.id.clone();
        let faint = rgb(0x6f6e72);

        // The assignee's face (click: the same menu as when adding) and the agent's mark.
        let bot = row.fox.as_deref().and_then(|fox| company.profile(fox));
        let face = match bot {
            Some(bot) => fox_avatar(&bot.name, bot.portrait.as_ref(), 18.0),
            None => you_avatar(18.0, theme),
        };
        let agent = bot.map(|bot| row.agent.clone().unwrap_or_else(|| self.agents.worker_agent(&bot.agent))).filter(|agent| !agent.is_empty());
        let mut who = DropdownMenu::new(SharedString::from(format!("tp-sub-who-{ix}")), self.tp.subs.who_menu.as_deref() == Some(row.id.as_str()))
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(232.0))
            .trigger(probed(format!("tp-sub-face-{ix}"), div().id(("tp-sub-face", ix)).cursor_pointer().child(face)))
            .on_open_change(cx.listener({
                let id = id.clone();
                move |this, open: &bool, _, cx| {
                    this.tp.subs.who_menu = open.then(|| id.clone());
                    cx.notify();
                }
            }));
        for choice in &company.profiles {
            if choice.pending {
                continue;
            }
            let (row, fox) = (row.clone(), choice.id.clone());
            who = who.item(
                MenuItem::new("")
                    .icon(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(fox_avatar(&choice.name, choice.portrait.as_ref(), 18.0))
                            .child(div().font_weight(FontWeight::MEDIUM).child(choice.name.clone()))
                            .children(choice.role.clone().map(|role| div().text_size(px(12.0)).text_color(rgb(0x8E8D91)).child(role))),
                    )
                    .checked(row.fox.as_deref() == Some(choice.id.as_str()))
                    .close_on_select(true)
                    .on_select(cx.listener(move |this, _, _, cx| {
                        this.tp.subs.who_menu = None;
                        let fox = fox.clone();
                        this.change_subtask(&row, cx, move |project, child| task::assign(project, child, Some(&fox)));
                    })),
            );
        }
        let you_row = row.clone();
        who = who.separator().item(
            MenuItem::new("")
                .icon(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(you_avatar(18.0, theme))
                        .child(div().font_weight(FontWeight::MEDIUM).child(t!("common.you")))
                        .child(div().text_size(px(12.0)).text_color(rgb(0x8E8D91)).child(t!("sub.todo_for_you"))),
                )
                .checked(row.fox.is_none())
                .close_on_select(true)
                .on_select(cx.listener(move |this, _, _, cx| {
                    this.tp.subs.who_menu = None;
                    this.change_subtask(&you_row, cx, |project, child| task::assign(project, child, None));
                })),
        );
        let mark = agent.map(|agent| {
            let name = self.agent_label(&agent);
            probed(format!("tp-sub-agent-{ix}"), Tooltip::new(SharedString::from(format!("tp-sub-agent-tip-{ix}")), name.clone()).trigger(agent_mark(&agent, &name, 14.0)))
        });

        // The row's menu: right-click, anchored at its right end.
        let first = ix == 0;
        let last = ix + 1 == rows.len();
        let parent_id = self.tp.data.as_ref().and_then(|data| data.task.id.clone()).unwrap_or_default();
        let menu_open = self.tp.subs.menu.as_deref() == Some(row.id.as_str());
        let delete_target = self.current_company().and_then(|company| company.projects.get(row.project)).map(|project| (project.id.clone(), row.key.clone()));
        let (open_id, up_id, down_id, unlink_row) = (id.clone(), id.clone(), id.clone(), row.clone());
        let menu = DropdownMenu::new(SharedString::from(format!("tp-sub-menu-{ix}")), menu_open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(206.0))
            .trigger(div().w(px(1.0)).h(px(24.0)))
            .on_open_change(cx.listener({
                let id = id.clone();
                move |this, open: &bool, _, cx| {
                    this.tp.subs.menu = open.then(|| id.clone());
                    cx.notify();
                }
            }))
            .item(MenuItem::new(t!("appr.open_id", id = id)).icon_svg(EXTERNAL_LINK).on_select(cx.listener(move |this, _, window, cx| {
                this.tp.subs.menu = None;
                this.open_task_id(&open_id, window, cx);
            })))
            .item(MenuItem::new(t!("sub.move_up")).icon_svg(ARROW_UP).shortcut("⌥↑").disabled(first).on_select(cx.listener(move |this, _, _, cx| this.move_subtask(&up_id, true, cx))))
            .item(MenuItem::new(t!("sub.move_down")).icon_svg(ARROW_DOWN).shortcut("⌥↓").disabled(last).on_select(cx.listener(move |this, _, _, cx| this.move_subtask(&down_id, false, cx))))
            .separator()
            .item(MenuItem::new(t!("sub.remove_from", parent = parent_id)).icon_svg(X).on_select(cx.listener(move |this, _, _, cx| {
                this.tp.subs.menu = None;
                this.change_subtask(&unlink_row, cx, |project, child| task::set_parent(project, child, None));
            })))
            .item(MenuItem::new(t!("sub.delete")).icon_svg(TRASH).destructive(true).disabled(delete_target.is_none()).on_select(cx.listener(move |this, _, _, cx| {
                this.tp.subs.menu = None;
                // Delete task…'s sheet: what goes, then Undo.
                if let Some(target) = delete_target.clone() {
                    this.open_delete_tasks(vec![target], cx);
                }
            })));

        let (toggle_row, open_id, drop_id, hover_id, menu_id) = (row.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        let dragged = DraggedSub { id: id.clone(), title: row.title.clone() };
        probed_row(
            format!("tp-sub-{ix}"),
            div()
                .id(("tp-sub", ix))
                .relative()
                .w_full()
                .min_w_0()
                .h(px(36.0))
                .pl(px(4.0))
                .pr(px(6.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .rounded(px(10.0))
                .text_size(px(13.5))
                .text_color(rgb(0xE8E7EA))
                .when(hovered, |this| this.bg(rgb(0x141416)))
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    let id = hover_id.clone();
                    if *over {
                        this.tp.subs.hovered = Some(id);
                    } else if this.tp.subs.hovered.as_deref() == Some(id.as_str()) {
                        this.tp.subs.hovered = None;
                    }
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                    this.tp.subs.menu = Some(menu_id.clone());
                    cx.stop_propagation();
                    cx.notify();
                }))
                .drag_over::<DraggedSub>(|this, _, _, _| this.bg(rgb(0x1E1E21)))
                .on_drop(cx.listener(move |this, dragged: &DraggedSub, _, cx| {
                    let Some(company) = this.current_company() else { return };
                    let ids: Vec<String> = this.shown_subtasks(company).into_iter().map(|row| row.id).collect();
                    this.set_subtask_order(moved_to(&ids, &dragged.id, &drop_id), cx);
                }))
                // The grip: drag to reorder.
                .child(
                    div()
                        .id(("tp-sub-grip", ix))
                        .flex_none()
                        .w(px(16.0))
                        .flex()
                        .justify_center()
                        .cursor_grab()
                        .child(icon(GRIP_VERTICAL).size(px(14.0)).text_color(if hovered { faint } else { gpui::transparent_black().into() }))
                        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone())),
                )
                .child(probed(
                    format!("tp-sub-done-{ix}"),
                    div()
                        .id(("tp-sub-done", ix))
                        .flex_none()
                        .size(px(18.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(done_toggle(done))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_subtask_done(&toggle_row, cx))),
                ))
                .child(crate::shell::atoms::task_key::task_key(row.id.clone(), px(12.0)).min_w(px(54.0)).whitespace_nowrap().text_color(rgb(0x8E8D91)))
                .child(div().flex_1().min_w_0().truncate().when(done, |this| this.text_color(rgb(0x8E8D91))).child(row.title.clone()))
                .child(div().flex_none().text_size(px(12.0)).child(if words {
                    glyph_word(Glyph::of(&state), word, format!("tp-sub-{ix}"), theme, cx)
                } else {
                    // Narrow: the glyph, its word in a tooltip.
                    let glyph = Glyph::of(&state);
                    probed(
                        format!("tp-sub-glyph-{ix}"),
                        Tooltip::new(SharedString::from(format!("tp-sub-state-tip-{ix}")), word).trigger(
                            div().flex().items_center().child(probed(format!("mark-tp-sub-{ix}-{}", glyph.name()), crate::shell::glyph_mark(glyph, 12.0, format!("mark-tp-sub-{ix}"), theme, cx))),
                        ),
                    )
                }))
                .child(div().flex_none().flex().items_center().gap(px(4.0)).child(who).children(mark.filter(|_| with_mark)))
                .child(probed(
                    format!("tp-sub-open-{ix}"),
                    div()
                        .id(("tp-sub-open", ix))
                        .flex_none()
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|this| this.bg(rgb(0x1E1E21)))
                        .child(icon(EXTERNAL_LINK).size(px(14.0)).text_color(if hovered { rgb(0xAAA9AD).into() } else { gpui::transparent_black() }))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&open_id, window, cx))),
                ))
                .child(div().absolute().right(px(6.0)).bottom(px(6.0)).child(menu)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A narrow column gives the title the room: the status shrinks to its glyph under 560px,
    /// and the agent mark goes before the title would take under 60% of the row.
    #[test]
    fn narrow_rows_give_their_title_the_room() {
        assert_eq!(row_extras(0.0), (true, true), "before the first layout: everything");
        assert_eq!(row_extras(900.0), (true, true));
        let (words, _) = row_extras(559.0);
        assert!(!words, "under 560px the status is its glyph");
        assert_eq!(row_extras(320.0), (false, false), "a 1000-wide window's column: glyph, no mark");
        for width in [320.0_f32, 450.0, 559.0, 560.0, 700.0, 900.0] {
            let (words, mark) = row_extras(width);
            if mark {
                let title = width - ROW_FIXED_W - if words { 90.0 } else { 0.0 } - ROW_MARK_W;
                assert!(title >= width * TITLE_SHARE, "{width}: the mark never squeezes the title under 60%");
            }
        }
    }

    fn row(id: &str, n: u32, status: TaskStatus) -> SubRow {
        SubRow {
            id: id.into(),
            key: n.to_string(),
            n: Some(n),
            title: format!("Task {id}"),
            status,
            fox: Some("nadia".into()),
            agent: None,
            project: 0,
            path: PathBuf::from(format!("/tmp/{n}")),
        }
    }

    #[test]
    fn the_list_counts_and_folds_only_when_everything_is_done() {
        let some = vec![row("OPN-7", 7, TaskStatus::Done), row("OPN-8", 8, TaskStatus::Done), row("OPN-9", 9, TaskStatus::Doing)];
        assert_eq!(done_of(&some), (2, 3));
        assert!(!folds(&some, false));
        let all = vec![row("OPN-7", 7, TaskStatus::Done), row("OPN-8", 8, TaskStatus::Done)];
        assert!(folds(&all, false), "all done: the summary row alone");
        assert!(!folds(&all, true), "until opened again");
        assert!(!folds(&[], false), "nothing to fold");
    }

    #[test]
    fn a_dragged_row_lands_where_it_was_dropped() {
        let ids: Vec<String> = ["OPN-7", "OPN-8", "OPN-9", "OPN-10"].map(String::from).to_vec();
        assert_eq!(moved_to(&ids, "OPN-10", "OPN-8"), ["OPN-7", "OPN-10", "OPN-8", "OPN-9"]);
        assert_eq!(moved_to(&ids, "OPN-7", "OPN-9"), ["OPN-8", "OPN-9", "OPN-7", "OPN-10"]);
        assert_eq!(moved_to(&ids, "OPN-7", "nowhere"), ids);
    }

    #[test]
    fn a_rows_status_reads_to_do_working_with_its_time_or_the_states_word() {
        let now = 10_000;
        assert_eq!(status_word(&TaskState::Queued, TaskStatus::Todo, None, now), "To do");
        assert_eq!(status_word(&TaskState::Working { detail: None }, TaskStatus::Doing, Some(now - 180), now), "Working 3m");
        assert_eq!(status_word(&TaskState::Done, TaskStatus::Done, None, now), "Done");
        assert_eq!(status_word(&TaskState::Review, TaskStatus::Review, None, now), TaskState::Review.badge_word());
    }
}
