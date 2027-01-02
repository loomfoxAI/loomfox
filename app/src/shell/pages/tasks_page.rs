//! Companies › Tasks: every task in the company, across projects, with who has it and what
//! their session is doing right now. A board by status (the default), a dense list with J/K
//! focus, X selection and a bulk bar, a board by bot (Now, Up next, Waiting on others), and a
//! first-run page for a company with no tasks. Columns and groups say the task's status; the
//! line on a card says its live state, from the same helper Home and the task page use
//! ([`row_state`]). Nothing here links to Code mode.

use std::path::PathBuf;

use gpui::{AnyElement, Context, Div, Entity, FocusHandle, Focusable, FontWeight, Hsla, SharedString, Window, div, prelude::*, px};
use loomfox_core::fox::GOD;
use loomfox_core::task::TaskStatus;
use loomfox_core::task_state::TaskState;

use crate::data::{CompanyView, FoxView, TaskRow, WorktreeRow};
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::foxes::{LinkLook, fox_badge, you_avatar};
use crate::shell::molecules::task_state::{glyph_word, state_line};
use crate::shell::organisms::home_work::{holds, row_state, task_run};
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{PAGE_X, and_list};
use crate::tokens::brand;
use crate::tokens::icons::{
    CHECK, CHEVRON_DOWN, ELLIPSIS, FOLDER, GIT_PULL_REQUEST, LINK, LIST, MINUS, PLUS, SEARCH, SQUARE_CHECK, SQUARE_KANBAN, icon,
};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::popover::{Align, Side};
use crate::ui_state::{TasksGroup, TasksLayout, TasksOptions};

/// What "done this week" looks back over.
const WEEK: u64 = 7 * 86_400;
/// The load bar's steps, and the open count past which a bot shows as loaded (orange).
const LOAD_STEPS: usize = 5;
const LOADED: usize = 3;

fn hex(value: u32) -> Hsla {
    gpui::rgb(value).into()
}

// The model: what the page shows, read from the company. No drawing here, so it is tested.

/// A task as the page shows it.
pub(in crate::shell) struct Item<'a> {
    pub row: &'a WorktreeRow,
    pub task: &'a TaskRow,
    /// Its project's id and name.
    pub project: &'a str,
    pub project_name: &'a str,
    /// Where it stands, as every Companies surface says it ([`row_state`]).
    pub state: TaskState,
    pub needs_you: bool,
    /// Its session runs and doesn't ask you anything.
    pub working: bool,
    /// The tasks it depends on that aren't done, by short id.
    pub open_deps: Vec<String>,
    /// When anything last happened to it (Unix seconds).
    pub updated: u64,
}

impl Item<'_> {
    /// What the page knows it by: its project and key.
    pub(in crate::shell) fn uid(&self) -> String {
        format!("{}/{}", self.project, self.task.key)
    }

    /// Its short id, else its key.
    pub(in crate::shell) fn label(&self) -> String {
        self.task.id.clone().unwrap_or_else(|| format!("#{}", self.task.key))
    }

    /// To do, Doing or Review, and not archived.
    pub(in crate::shell) fn open(&self) -> bool {
        !self.task.archived && matches!(self.task.status, TaskStatus::Todo | TaskStatus::Doing | TaskStatus::Review)
    }

    /// Archived or cancelled: hidden unless asked for.
    pub(in crate::shell) fn hidden(&self) -> bool {
        self.task.archived || self.task.status == TaskStatus::Discarded
    }

    fn fox(&self) -> Option<&str> {
        self.row.fox.as_deref()
    }

    /// Yours: given to you, or to no bot (a task made without one is yours).
    pub(in crate::shell) fn yours(&self) -> bool {
        matches!(self.fox(), None | Some(GOD))
    }
}

/// Every task of the company, cancelled ones after the rest.
pub(in crate::shell) fn items(company: &CompanyView, now: u64) -> Vec<Item<'_>> {
    items_landed(company, now, &[])
}

/// A task moved on the board, as its record says it now: shown in place of the row read
/// before the move until a newer read lands.
pub(in crate::shell) struct Landed {
    pub company: PathBuf,
    pub uid: String,
    pub task: TaskRow,
}

/// A card's live line as drawn: a change of its shape (the glyph) cross-fades; its words
/// ticking on ("Working 4m", "5m") don't.
#[derive(Clone)]
struct LineShown {
    glyph: &'static str,
    state: TaskState,
    words: Option<String>,
}

impl PartialEq for LineShown {
    fn eq(&self, other: &Self) -> bool {
        self.glyph == other.glyph
    }
}

/// [`items`], with the tasks in `landed` as they were written (a read begun before the write
/// may still land after it).
pub(in crate::shell) fn items_landed<'a>(company: &'a CompanyView, now: u64, landed: &'a [Landed]) -> Vec<Item<'a>> {
    company
        .task_rows()
        .chain(company.cancelled_rows.iter())
        .filter_map(|row| {
            let read = row.task.as_ref()?;
            let project = company.projects.get(row.project)?;
            let newer = landed.iter().find(|landed| {
                landed.company == company.path && landed.uid == format!("{}/{}", project.id, read.key) && landed.task.updated > read.updated
            });
            let task = newer.map_or(read, |landed| &landed.task);
            let state = match newer {
                Some(_) => crate::shell::organisms::home_work::task_state(company, task, row.fox.as_deref(), task_run(company, &project.id, &task.key), now),
                None => row_state(company, task, now),
            };
            let face = state.face(now);
            let run = task_run(company, &project.id, &task.key);
            let updated = loomfox_core::time::parse_rfc3339(&task.updated).unwrap_or(0).max(run.map_or(0, |run| run.last));
            Some(Item {
                row,
                task,
                project: &project.id,
                project_name: &project.name,
                needs_you: face.needs_you,
                working: face.running && !face.needs_you,
                open_deps: holds(company, task, row.fox.as_deref()).open_deps,
                state,
                updated,
            })
        })
        .collect()
}

/// The top bar's counts: open, working, needing you (of the open ones) and done this week.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) struct Counts {
    pub open: usize,
    pub working: usize,
    pub needs_you: usize,
    pub done_week: usize,
    /// Done, ever (not archived).
    pub done: usize,
}

/// [`Counts`] over every task, whatever the filters: a task Done counts this week when it last
/// changed in the last seven days (a task keeps no separate time it was done).
pub(in crate::shell) fn counts(items: &[Item], now: u64) -> Counts {
    let mut counts = Counts::default();
    for item in items {
        if item.open() {
            counts.open += 1;
            counts.working += usize::from(item.working);
            counts.needs_you += usize::from(item.needs_you);
        } else if item.task.status == TaskStatus::Done && !item.task.archived {
            counts.done += 1;
            counts.done_week += usize::from(item.updated + WEEK >= now);
        }
    }
    counts
}

/// Whether the filters (and the search, `query`) let `item` through.
pub(in crate::shell) fn admits(options: &TasksOptions, item: &Item, query: &str) -> bool {
    if item.hidden() && !options.show_hidden {
        return false;
    }
    if !options.projects.is_empty() && !options.projects.iter().any(|id| id == item.project) {
        return false;
    }
    if !options.bots.is_empty() && !options.bots.iter().any(|id| if id == GOD { item.yours() } else { Some(id.as_str()) == item.fox() }) {
        return false;
    }
    if !options.goals.is_empty() && !item.task.goal.is_some_and(|goal| options.goals.contains(&goal)) {
        return false;
    }
    if !options.labels.is_empty() && !item.task.labels.iter().any(|label| options.labels.contains(label)) {
        return false;
    }
    if options.mine && !item.yours() {
        return false;
    }
    if options.needs_you && !(item.needs_you && item.open()) {
        return false;
    }
    let query = query.trim().to_lowercase();
    query.is_empty()
        || item.task.title.to_lowercase().contains(&query)
        || item.task.id.as_deref().is_some_and(|id| id.to_lowercase().contains(&query))
}

/// A column of the board, or a group of the list.
pub(in crate::shell) struct Group<'a, 'b> {
    /// Unique on the page: what its motion list is named by.
    pub key: String,
    pub title: String,
    pub status: Option<TaskStatus>,
    pub items: Vec<&'b Item<'a>>,
}

/// The status groups, in board order (the list puts what moves first).
fn status_order(list: bool) -> [TaskStatus; 5] {
    use TaskStatus::*;
    if list { [Doing, Review, Todo, Done, Discarded] } else { [Todo, Doing, Review, Done, Discarded] }
}

/// A status as its column says it: "Cancelled" for a discarded task.
pub(in crate::shell) fn status_title(status: TaskStatus) -> String {
    let key = match status {
        TaskStatus::Todo => "tasks.status_todo",
        TaskStatus::Doing => "tasks.status_doing",
        TaskStatus::Review => "needs.review",
        TaskStatus::Done => "session.state.done",
        TaskStatus::Discarded => "tasks.status_cancelled",
    };
    t!(key).into_owned()
}


/// `shown` grouped `by`, newest first in each group. By status every open status has its
/// group even when empty (and Done too, folded); Cancelled only shows with something in it. By
/// bot: each hired bot, then you, then tasks with no bot yet. By project and goal: only the
/// groups that have tasks, a task with no goal last.
pub(in crate::shell) fn groups<'a, 'b>(company: &CompanyView, shown: &[&'b Item<'a>], by: TasksGroup, list: bool) -> Vec<Group<'a, 'b>> {
    let mut sorted: Vec<&'b Item<'a>> = shown.to_vec();
    sorted.sort_by_key(|item| std::cmp::Reverse(item.updated));
    let pick = |keep: &dyn Fn(&Item) -> bool| -> Vec<&'b Item<'a>> { sorted.iter().copied().filter(|item| keep(item)).collect() };
    match by {
        TasksGroup::Status => status_order(list)
            .into_iter()
            .map(|status| Group { key: format!("status-{}", status.as_str()), title: status_title(status), status: Some(status), items: pick(&|item| item.task.status == status) })
            .filter(|group| group.status != Some(TaskStatus::Discarded) || !group.items.is_empty())
            .collect(),
        TasksGroup::Bot => {
            let mut out: Vec<Group> = company
                .profiles
                .iter()
                .filter(|fox| !fox.pending)
                .map(|fox| Group { key: format!("bot-{}", fox.id), title: fox.name.clone(), status: None, items: pick(&|item| item.fox() == Some(fox.id.as_str())) })
                .collect();
            out.push(Group { key: "bot-you".into(), title: t!("common.you").into_owned(), status: None, items: pick(&|item| item.yours()) });
            // Given to a bot the company no longer has, or one not hired yet.
            let others = pick(&|item| !item.yours() && item.fox().and_then(|fox| company.profile(fox)).is_none_or(|bot| bot.pending));
            if !others.is_empty() {
                out.push(Group { key: "bot-other".into(), title: t!("tasks.other_bots").into_owned(), status: None, items: others });
            }
            out
        },
        TasksGroup::Project => company
            .projects
            .iter()
            .map(|project| Group { key: format!("project-{}", project.id), title: project.name.clone(), status: None, items: pick(&|item| item.project == project.id) })
            .filter(|group| !group.items.is_empty())
            .collect(),
        TasksGroup::Goal => {
            let mut out: Vec<Group> = company
                .home
                .goals
                .iter()
                .map(|goal| Group { key: format!("goal-{}", goal.n), title: goal.title.clone(), status: None, items: pick(&|item| item.task.goal == Some(goal.n)) })
                .collect();
            let known = |n: u32| company.home.goals.iter().any(|goal| goal.n == n);
            out.push(Group { key: "goal-none".into(), title: t!("tasks.no_goal").into_owned(), status: None, items: pick(&|item| !item.task.goal.is_some_and(known)) });
            out.retain(|group| !group.items.is_empty());
            out
        },
    }
}

/// One lane of the board by bot.
pub(in crate::shell) struct Lane<'a, 'b> {
    pub key: String,
    /// The bot; None for you.
    pub fox: Option<&'a FoxView>,
    /// Doing and Review.
    pub now: Vec<&'b Item<'a>>,
    /// To do with nothing it waits on.
    pub next: Vec<&'b Item<'a>>,
    /// To do behind tasks not done yet.
    pub waiting: Vec<&'b Item<'a>>,
    pub open: usize,
    /// The line under the bot: the loaded one, one another bot waits on, a free one.
    pub note: Option<String>,
    /// The most open work on the team, past [`LOADED`].
    pub busiest: bool,
}

impl Lane<'_, '_> {
    /// A hired bot with nothing open.
    pub(in crate::shell) fn idle(&self) -> bool {
        self.fox.is_some() && self.open == 0
    }
}

/// How many open tasks wait on task `id`.
pub(in crate::shell) fn dependents(all: &[Item], id: &str) -> usize {
    all.iter().filter(|item| item.open() && item.task.deps.iter().any(|dep| dep == id)).count()
}

/// The board by bot: a lane for each hired bot, then you. `shown` are the tasks the filters let
/// through; `all` is every task, for what waits on what.
pub(in crate::shell) fn lanes<'a, 'b>(company: &'a CompanyView, shown: &[&'b Item<'a>], all: &'b [Item<'a>]) -> Vec<Lane<'a, 'b>> {
    let mut sorted: Vec<&'b Item<'a>> = shown.iter().copied().filter(|item| item.open()).collect();
    sorted.sort_by_key(|item| std::cmp::Reverse(item.updated));
    let lane = |key: String, fox: Option<&'a FoxView>, owner: Option<&str>| {
        let mine: Vec<&'b Item<'a>> =
            sorted.iter().copied().filter(|item| match owner { Some(owner) => item.fox() == Some(owner), None => item.yours() }).collect();
        let now = mine.iter().copied().filter(|item| matches!(item.task.status, TaskStatus::Doing | TaskStatus::Review)).collect();
        let todo = mine.iter().copied().filter(|item| item.task.status == TaskStatus::Todo);
        let (waiting, next): (Vec<_>, Vec<_>) = todo.partition(|item| !item.open_deps.is_empty());
        Lane { key, fox, open: mine.len(), now, next, waiting, note: None, busiest: false }
    };
    let mut out: Vec<Lane> =
        company.profiles.iter().filter(|fox| !fox.pending).map(|fox| lane(format!("lane-{}", fox.id), Some(fox), Some(&fox.id))).collect();
    // Most open work first, so the loaded bot leads and the idle ones sink; you come last.
    out.sort_by_key(|lane| std::cmp::Reverse(lane.open));
    out.push(lane("lane-you".into(), None, None));
    // The loaded one: strictly the most open, past LOADED.
    let top = out.iter().map(|lane| lane.open).max().unwrap_or(0);
    let busiest = (top > LOADED && out.iter().filter(|lane| lane.open == top).count() == 1)
        .then(|| out.iter().position(|lane| lane.open == top))
        .flatten();
    // What a free bot could take: the loaded bot's oldest task up next.
    let spare = busiest.and_then(|ix| out[ix].next.last().map(|item| item.label()));
    let lead = company.lead(None).map(|fox| fox.id.clone());
    let notes: Vec<Option<String>> = out
        .iter()
        .enumerate()
        .map(|(ix, lane)| {
            if Some(ix) == busiest {
                let unblocks = lane
                    .now
                    .iter()
                    .chain(&lane.next)
                    .filter(|item| item.needs_you)
                    .find_map(|item| item.task.id.as_deref().map(|id| (id, dependents(all, id))).filter(|(_, n)| *n > 0));
                return Some(match unblocks {
                    Some((id, n)) => t!("tasks.busiest_unblock", id = id, n = n).into_owned(),
                    None => t!("tasks.busiest").into_owned(),
                });
            }
            let fox = lane.fox?;
            if lane.idle() && fox.paused_reason.is_none() {
                let plans = lead.as_deref() == Some(fox.id.as_str());
                return Some(match (&spare, plans) {
                    (Some(id), true) => t!("tasks.free_take_plan", name = fox.name, id = id).into_owned(),
                    (Some(id), false) => t!("tasks.free_take", name = fox.name, id = id).into_owned(),
                    (None, true) => t!("tasks.free_plan", name = fox.name).into_owned(),
                    (None, false) => t!("tasks.free").into_owned(),
                });
            }
            // Another bot's task waits on one of this bot's.
            let theirs = lane.now.iter().chain(&lane.next).chain(&lane.waiting);
            theirs.filter_map(|item| item.task.id.as_deref()).find_map(|id| {
                let other = all.iter().find(|other| {
                    other.open() && other.fox() != Some(fox.id.as_str()) && other.task.deps.iter().any(|dep| dep == id)
                })?;
                Some(match other.fox() {
                    Some(bot) if bot != GOD => t!("tasks.waits_on", who = company.fox_name(bot), task = other.label(), id = id).into_owned(),
                    _ => t!("tasks.your_waits_on", task = other.label(), id = id).into_owned(),
                })
            })
        })
        .collect();
    for (ix, (lane, note)) in out.iter_mut().zip(notes).enumerate() {
        lane.note = note;
        lane.busiest = Some(ix) == busiest;
    }
    out
}

/// The list's focus row and selection, by [`Item::uid`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) struct Selection {
    pub focus: Option<String>,
    /// Picked, in the order picked.
    pub picked: Vec<String>,
    /// Where a ⇧-click range starts: the row picked last.
    pub anchor: Option<String>,
}

impl Selection {
    /// J (down) or K (up) over the rows shown, in `order`: from nothing, J lands on the first row
    /// and K on the last; the ends hold.
    pub(in crate::shell) fn step(&mut self, order: &[String], down: bool) {
        let at = self.focus.as_ref().and_then(|focus| order.iter().position(|uid| uid == focus));
        let next = match (at, down) {
            (None, true) => order.first(),
            (None, false) => order.last(),
            (Some(ix), true) => order.get((ix + 1).min(order.len().saturating_sub(1))),
            (Some(ix), false) => order.get(ix.saturating_sub(1)),
        };
        self.focus = next.cloned();
    }

    /// X, or a click on a row's box: picks the row or lets it go. It becomes the range's start.
    pub(in crate::shell) fn toggle(&mut self, uid: &str) {
        match self.picked.iter().position(|picked| picked == uid) {
            Some(ix) => {
                self.picked.remove(ix);
            },
            None => self.picked.push(uid.to_string()),
        }
        self.anchor = Some(uid.to_string());
        self.focus = Some(uid.to_string());
    }

    /// ⇧-click: picks every row from the range's start to `uid`, both included.
    pub(in crate::shell) fn extend(&mut self, order: &[String], uid: &str) {
        let end = order.iter().position(|each| each == uid);
        let start = self.anchor.as_ref().and_then(|anchor| order.iter().position(|each| each == anchor));
        let (Some(end), Some(start)) = (end, start.or(end)) else { return };
        for each in &order[start.min(end)..=start.max(end)] {
            if !self.picked.contains(each) {
                self.picked.push(each.clone());
            }
        }
        self.focus = Some(uid.to_string());
    }

    /// Drops rows no longer shown.
    pub(in crate::shell) fn retain(&mut self, order: &[String]) {
        self.picked.retain(|uid| order.contains(uid));
        if self.focus.as_ref().is_some_and(|focus| !order.contains(focus)) {
            self.focus = None;
        }
    }

    pub(in crate::shell) fn clear(&mut self) {
        self.picked.clear();
        self.anchor = None;
    }
}

/// What Delete acts on: the picked tasks still shown, else the focused one. Each as its
/// project's id and its key.
pub(in crate::shell) fn delete_targets(sel: &Selection, order: &[String]) -> Vec<(String, String)> {
    let picked: Vec<&String> = sel.picked.iter().filter(|uid| order.contains(uid)).collect();
    let uids: Vec<&String> = if picked.is_empty() { sel.focus.iter().filter(|uid| order.contains(uid)).collect() } else { picked };
    uids.into_iter().filter_map(|uid| uid.split_once('/')).map(|(project, key)| (project.to_string(), key.to_string())).collect()
}

/// What the bulk bar does to every picked task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Bulk {
    /// To a bot (an id), else to you (no bot).
    Assign(Option<String>),
    Status(TaskStatus),
    Archive,
}

/// Does `bulk` to each task (its project's folder and its key) through the core setters, one
/// by one: what failed, in words. Archive refuses a task with uncommitted changes.
pub(in crate::shell) fn apply_bulk(targets: &[(PathBuf, String)], foxes: &[String], bulk: &Bulk) -> Vec<String> {
    use loomfox_core::task;
    let mut failed = Vec::new();
    for (path, key) in targets {
        let project = loomfox_core::Project::open(path.clone());
        let result = task::get(&project, foxes, key).and_then(|item| {
            let name = item.id.clone().unwrap_or_else(|| item.title.clone());
            match bulk {
                Bulk::Assign(fox) => task::assign(&project, &item, fox.as_deref()).map(|_| ()),
                Bulk::Status(status) => task::set_status(&project, &item, *status).map(|_| ()),
                Bulk::Archive => task::archive(&project, &item, false).map(|_| ()).map_err(|error| match error {
                    task::TaskError::Dirty(_) => t!("tasks.uncommitted", name = name).into_owned(),
                    other => other.to_string(),
                }),
            }
        });
        if let Err(error) = result {
            failed.push(error);
        }
    }
    failed
}

/// The plan box's line: who answers `text` posted in `channel`, by the channel's own rule (an
/// untagged post goes to every hired bot there). None rather than a line saying nobody does.
pub(in crate::shell) fn plan_answers(company: &CompanyView, channel: &loomfox_core::channel::Channel, text: &str) -> Option<String> {
    use crate::shell::pages::channels::{Answers, answers_line, who_answers};
    match who_answers(company, channel, &[], None, text) {
        Answers::Nobody => None,
        answers => Some(answers_line(company, &answers)),
    }
}

/// The channel the plan box posts in: #general, else the company's first channel.
pub(in crate::shell) fn plan_channel(company: &CompanyView) -> Option<&loomfox_core::channel::Channel> {
    company.channels.iter().find(|channel| channel.name == "general").or_else(|| company.channels.first())
}

/// "4m", "2h": how long ago, short.
fn short_ago(then: u64, now: u64) -> String {
    crate::i18n::age(now.saturating_sub(then))
}

// The page's own state, besides what is kept per company (`TasksOptions`).

/// A menu on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Menu {
    Project,
    Bot,
    Goal,
    Label,
    Group,
    Hidden,
    Reassign,
    Status,
    NewProject,
    NewBot,
}

pub(in crate::shell) struct TasksUi {
    pub search: Entity<TextInput>,
    /// The page's keys (J/K/X/↵ and the rest) when no box has focus.
    pub focus: FocusHandle,
    /// Focus the page on its next draw (it was just opened).
    pub focus_next: std::cell::Cell<bool>,
    pub sel: Selection,
    pub menu: Option<Menu>,
    /// The row or card whose ⋯ is open (its uid).
    pub item_menu: Option<String>,
    /// Done unfolded (the board's column, the list's group).
    pub done_open: bool,
    pub busy: bool,
    pub error: Option<String>,
    /// The first task's title, project (an id) and bot (an id), on a company with no tasks.
    pub new_title: Entity<TextInput>,
    pub new_project: Option<String>,
    pub new_bot: Option<String>,
    /// Ask the lead to plan: the box, and the company it was filled in for.
    pub plan: Entity<TextInput>,
    pub plan_for: Option<PathBuf>,
    /// The card held on the board, and the column it is over.
    pub drag: Option<(TaskDrag, Option<TaskStatus>)>,
    /// Tasks moved on the board, shown as written until a newer read lands.
    pub landed: Vec<Landed>,
}

/// A card held on the board by status, to move its task to another column.
#[derive(Clone)]
pub(in crate::shell) struct TaskDrag {
    pub uid: String,
    /// The board it is on (its motion's name) and the status it is in.
    pub board: String,
    pub from: TaskStatus,
    label: String,
    title: String,
    project: String,
    width: f32,
    /// Where in the card it was picked up, for where it is let go.
    pub grab: std::rc::Rc<std::cell::Cell<gpui::Point<gpui::Pixels>>>,
}

impl Render for TaskDrag {
    /// The card, lifted, under the pointer: its id, title and project.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::tokens::theme::ActiveTheme;
        let theme = cx.theme();
        div()
            .w(px(self.width))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(11.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(brand::fox_orange().opacity(0.8))
            .bg(hex(0x141416))
            .shadow(lifted_shadow(1.0))
            .cursor_grabbing()
            .child(crate::shell::atoms::task_key::task_key(self.label.clone(), px(12.0)).text_color(theme.muted_foreground))
            .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(theme.foreground).line_clamp(2).text_ellipsis().child(self.title.clone()))
            .child(div().flex().child(chip(theme).child(icon(FOLDER).size(px(11.0)).text_color(theme.muted_foreground)).child(self.project.clone())))
    }
}

/// The shadow under a lifted card, `lift` (0 → 1) of the way up: 0 12px 30px at half black.
fn lifted_shadow(lift: f32) -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow {
        color: gpui::hsla(0.0, 0.0, 0.0, 0.5 * lift),
        offset: gpui::point(px(0.0), px(12.0 * lift)),
        blur_radius: px(30.0 * lift),
        spread_radius: px(0.0),
        inset: false,
    }]
}

/// Whether a card dropped on `to`'s column moves its task: only to another column the status
/// picker offers (To do, Doing, Review, Done). Its own column writes nothing.
pub(in crate::shell) fn drop_moves(from: TaskStatus, to: TaskStatus) -> bool {
    to != from && to != TaskStatus::Discarded
}

/// A card dropped on `to`'s column: the task page's status picker's move
/// ([`crate::shell::pages::task_page::move_to`]), on the task as its record is now. None when
/// the drop moves nothing (see [`drop_moves`]); else what the picker would say.
pub(in crate::shell) fn drop_move(project: &loomfox_core::Project, foxes: &[String], key: &str, from: TaskStatus, to: TaskStatus) -> Option<Result<loomfox_core::task::Task, String>> {
    drop_moves(from, to).then(|| loomfox_core::task::get(project, foxes, key).and_then(|task| crate::shell::pages::task_page::move_to(project, &task, to)))
}

impl TasksUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        let search = cx.new(|cx| TextInput::new(cx).bare().placeholder(t!("tasks.search")));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let plan = cx.new(|cx| TextInput::new(cx).bare().multi_line(2));
        cx.observe(&plan, |_, _, cx| cx.notify()).detach();
        Self {
            search,
            focus: cx.focus_handle(),
            focus_next: std::cell::Cell::new(false),
            sel: Selection::default(),
            menu: None,
            item_menu: None,
            done_open: false,
            busy: false,
            error: None,
            new_title: cx.new(|cx| TextInput::new(cx).bare().placeholder(t!("tasks.task_title"))),
            new_project: None,
            new_bot: None,
            plan,
            plan_for: None,
            drag: None,
            landed: Vec::new(),
        }
    }
}

// Drawing.

/// A key as the page's hints draw it.
fn kbd(keys: &str, theme: &Theme) -> Div {
    div()
        .flex_none()
        .px(px(5.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(hex(0x3a3a3d))
        .text_size(px(11.0))
        .text_color(theme.muted_foreground)
        .child(keys.to_string())
}

/// A filter-row button.
fn pill(id: impl Into<gpui::ElementId>, on: bool, theme: &Theme) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(7.0))
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(9.0))
        .border_1()
        .border_color(if on { brand::fox_orange().opacity(0.6) } else { hex(0x303032) })
        .bg(hex(0x141416))
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .text_color(if on { brand::fox_orange() } else { theme.foreground })
        .cursor_pointer()
        .hover(|this| this.bg(hex(0x1c1c1f)))
}

/// A small outlined chip on a card: a project, what it waits on.
fn chip(theme: &Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(5.0))
        .px(px(7.0))
        .h(px(20.0))
        .rounded(px(6.0))
        .bg(hex(0x1c1c1f))
        .text_size(px(12.0))
        .whitespace_nowrap()
        .text_color(theme.muted_foreground)
}

impl Shell {
    /// The page's view, grouping and filters for the current company.
    fn tasks_options(&self) -> TasksOptions {
        self.company_ui().tasks
    }

    fn set_tasks_options(&mut self, change: impl FnOnce(&mut TasksOptions), cx: &mut Context<Self>) {
        self.update_company_ui(|ui| change(&mut ui.tasks), cx);
        self.tk.sel.clear();
    }

    /// The page was opened: its keys go to it, and the plan box is filled in for this company.
    pub(in crate::shell) fn tasks_opened(&mut self, cx: &mut Context<Self>) {
        self.tk.focus_next.set(true);
        self.tk.menu = None;
        self.tk.error = None;
        let Some(company) = self.current_company() else { return };
        if self.tk.plan_for.as_ref() != Some(&company.path) {
            let path = company.path.clone();
            let text = match company.lead(None) {
                Some(lead) => t!("tasks.plan_prefill_lead", name = lead.name).into_owned(),
                None => t!("tasks.plan_prefill").into_owned(),
            };
            self.tk.plan.update(cx, |input, cx| input.prefill(text, cx));
            self.tk.plan_for = Some(path);
            self.tk.sel = Selection::default();
            self.tk.new_project = None;
            self.tk.new_bot = None;
        }
    }

    /// The page as a check asks for it (`LOOMFOX_SCREENSHOT_PAGE=tasks:<spec>`): comma-separated
    /// `board`, `list`, `status`, `bot`, `project`, `goal`, `mine`, `needs`, `hidden`, `done`,
    /// `project=<id>`, `pick=<id>` and `focus=<id>` (by short id).
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn show_tasks(&mut self, spec: &str, cx: &mut Context<Self>) {
        self.go(crate::shell::templates::companies::Page::Tasks, cx);
        let mut options = TasksOptions::default();
        let mut picks: Vec<String> = Vec::new();
        let mut focus = None;
        for part in spec.split(',').map(str::trim).filter(|part| !part.is_empty()) {
            match part.split_once('=') {
                Some(("project", id)) => options.projects.push(id.to_string()),
                Some(("bot", id)) => options.bots.push(id.to_string()),
                Some(("pick", id)) => picks.push(id.to_string()),
                Some(("focus", id)) => focus = Some(id.to_string()),
                _ => match part {
                    "list" => options.layout = TasksLayout::List,
                    "board" => options.layout = TasksLayout::Board,
                    "bot" => options.group = TasksGroup::Bot,
                    "project" => options.group = TasksGroup::Project,
                    "goal" => options.group = TasksGroup::Goal,
                    "mine" => options.mine = true,
                    "needs" => options.needs_you = true,
                    "hidden" => options.show_hidden = true,
                    "done" => self.tk.done_open = true,
                    _ => {},
                },
            }
        }
        self.update_company_ui(|ui| ui.tasks = options, cx);
        let Some(company) = self.current_company() else { return };
        let now = loomfox_core::time::now_secs();
        let uid_of = |id: &str| items(company, now).iter().find(|item| item.task.id.as_deref() == Some(id)).map(|item| item.uid());
        let picked: Vec<String> = picks.iter().filter_map(|id| uid_of(id)).collect();
        let focus = focus.as_deref().and_then(uid_of);
        self.tk.sel = Selection { anchor: picked.last().cloned(), picked, focus };
        cx.notify();
    }

    /// The sidebar's count: the company's open tasks.
    pub(in crate::shell) fn open_task_count(company: &CompanyView) -> usize {
        counts(&items(company, loomfox_core::time::now_secs()), loomfox_core::time::now_secs()).open
    }

    /// Some box on the page has the keys (search, the first task's title, the plan).
    fn tasks_typing(&self, window: &Window, cx: &Context<Self>) -> bool {
        [&self.tk.search, &self.tk.new_title, &self.tk.plan].iter().any(|input| input.read(cx).is_focused(window)) || crate::shell::molecules::attachments::typing(window)
    }

    /// The rows the keys move over, in the order shown.
    fn tasks_order(&self, company: &CompanyView, now: u64, cx: &gpui::App) -> Vec<String> {
        let options = self.tasks_options();
        let query = self.tk.search.read(cx).text().to_string();
        let all = items_landed(company, now, &self.tk.landed);
        let shown: Vec<&Item> = all.iter().filter(|item| admits(&options, item, &query)).collect();
        let list = options.layout == TasksLayout::List;
        let mut order = Vec::new();
        if options.layout == TasksLayout::Board && options.group == TasksGroup::Bot {
            for lane in lanes(company, &shown, &all) {
                order.extend(lane.now.iter().chain(&lane.next).chain(&lane.waiting).map(|item| item.uid()));
            }
            return order;
        }
        for group in groups(company, &shown, options.group, list) {
            if group.status == Some(TaskStatus::Done) && !self.tk.done_open {
                continue;
            }
            order.extend(group.items.iter().map(|item| item.uid()));
        }
        order
    }

    /// The page's keys when no box has them; see the module's comment.
    fn tasks_key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        // Esc lets go of a held card: it goes back to its place.
        if keys.key == "escape" && cx.has_active_drag() && self.tk.drag.is_some() {
            cx.stop_active_drag(window);
            if let Some((drag, _)) = self.tk.drag.take() {
                self.tasks_let_go(&drag, window, cx);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.tasks_typing(window, cx) {
            if keys.key == "escape" && self.tk.search.read(cx).is_focused(window) && !self.tk.search.read(cx).is_composing() {
                window.focus(&self.tk.focus, cx);
                cx.stop_propagation();
            }
            return;
        }
        if keys.modifiers.platform || keys.modifiers.control || keys.modifiers.alt {
            return;
        }
        let now = loomfox_core::time::now_secs();
        let Some(order) = self.current_company().map(|company| self.tasks_order(company, now, cx)) else { return };
        self.tk.sel.retain(&order);
        let picked = self.tk.sel.picked.iter().any(|uid| order.contains(uid));
        match keys.key.as_str() {
            "/" => {
                let handle = self.tk.search.focus_handle(cx);
                window.focus(&handle, cx);
            },
            "c" if !keys.modifiers.shift => self.tasks_new(window, cx),
            "j" | "down" => self.tk.sel.step(&order, true),
            "k" | "up" => self.tk.sel.step(&order, false),
            "enter" => {
                let Some(focus) = self.tk.sel.focus.clone() else { return };
                let Some((project, key)) = focus.split_once('/').map(|(p, k)| (p.to_string(), k.to_string())) else { return };
                self.open_task_page(&project, &key, window, cx);
            },
            "x" => {
                let Some(focus) = self.tk.sel.focus.clone() else { return };
                self.tk.sel.toggle(&focus);
            },
            "a" if picked => self.tk.menu = Some(Menu::Reassign),
            "s" if picked => self.tk.menu = Some(Menu::Status),
            "e" if picked => self.tasks_bulk(Bulk::Archive, cx),
            "backspace" | "delete" => {
                let targets = delete_targets(&self.tk.sel, &order);
                if targets.is_empty() {
                    return;
                }
                self.open_delete_tasks(targets, cx);
            },
            "escape" if self.tk.menu.is_some() => self.tk.menu = None,
            "escape" if self.tk.item_menu.is_some() => self.tk.item_menu = None,
            "escape" if !self.tk.sel.picked.is_empty() => self.tk.sel.clear(),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The held card is over `status`'s column, or has left it.
    fn tasks_drag_over(&mut self, event: &gpui::DragMoveEvent<TaskDrag>, status: TaskStatus, cx: &mut Context<Self>) {
        let drag = event.drag(cx).clone();
        let inside = event.bounds.contains(&event.event.position);
        let over = self.tk.drag.as_ref().filter(|(held, _)| held.uid == drag.uid).and_then(|(_, over)| *over);
        let next = if inside {
            Some(status)
        } else if over == Some(status) {
            None
        } else {
            over
        };
        let known = self.tk.drag.as_ref().is_some_and(|(held, _)| held.uid == drag.uid);
        if !known || over != next {
            self.tk.drag = Some((drag, next));
            cx.notify();
        }
    }

    /// A held card let go of (dropped, or Esc): from where it is it slides to its place, in
    /// the column its task is in now.
    fn tasks_let_go(&mut self, drag: &TaskDrag, window: &mut Window, cx: &mut Context<Self>) {
        let from = window.mouse_position() - drag.grab.get();
        crate::shell::atoms::list_motion::board_launch(&drag.board, &drag.uid, from, crate::ui::motion::reduced(cx));
    }

    /// A card dropped on `to`'s column (None: anywhere else on the page): its task moves as the
    /// task page's status picker moves it, or the card goes back with what the picker would say.
    fn tasks_drop(&mut self, drag: &TaskDrag, to: Option<TaskStatus>, window: &mut Window, cx: &mut Context<Self>) {
        self.tk.drag = None;
        self.tasks_let_go(drag, window, cx);
        if let Some(to) = to {
            match self.tasks_move(&drag.uid, to) {
                Some(Ok(())) => {
                    self.tk.error = None;
                    self.reload(cx);
                },
                Some(Err(error)) => self.tk.error = Some(error),
                None => {},
            }
        }
        cx.notify();
    }

    /// Moves the task `uid` to `to` through [`drop_move`], keeping what it wrote to show until a
    /// read has it. None when that moves nothing.
    fn tasks_move(&mut self, uid: &str, to: TaskStatus) -> Option<Result<(), String>> {
        let company = self.current_company()?;
        let now = loomfox_core::time::now_secs();
        let all = items_landed(company, now, &self.tk.landed);
        let item = all.iter().find(|item| item.uid() == uid)?;
        let project = loomfox_core::Project::open(company.projects.get(item.row.project)?.path.clone());
        let (from, key, mut row, path) = (item.task.status, item.task.key.clone(), item.task.clone(), company.path.clone());
        let moved = drop_move(&project, &company.foxes, &key, from, to)?;
        Some(moved.map(|task| {
            row.status = task.status;
            row.updated = task.updated;
            self.tk.landed.retain(|landed| landed.uid != uid || landed.company != path);
            self.tk.landed.push(Landed { company: path, uid: uid.to_string(), task: row });
        }))
    }

    /// + Task: the New task dialog, in the project New task picks (else New project first).
    fn tasks_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.new_task_project() {
            Some(project) => self.open_new_task(project, window, cx),
            None => self.open_new_project(window, cx),
        }
    }

    /// Does `bulk` to the picked tasks off the UI thread, then reloads. Archive refuses while a
    /// session runs in one of them.
    fn tasks_bulk(&mut self, bulk: Bulk, cx: &mut Context<Self>) {
        self.tk.menu = None;
        let Some(company) = self.current_company() else { return };
        let now = loomfox_core::time::now_secs();
        let all = items(company, now);
        let picked: Vec<&Item> = all.iter().filter(|item| self.tk.sel.picked.contains(&item.uid())).collect();
        if picked.is_empty() || self.tk.busy {
            return;
        }
        if bulk == Bulk::Archive
            && let Some(live) = picked.iter().find(|item| task_run(company, item.project, &item.task.key).is_some_and(|run| run.running(now)))
        {
            self.tk.error = Some(t!("tasks.still_running", task = live.label()).into_owned());
            cx.notify();
            return;
        }
        let targets: Vec<(PathBuf, String)> = picked
            .iter()
            .filter_map(|item| Some((company.projects.get(item.row.project)?.path.clone(), item.task.key.clone())))
            .collect();
        let foxes = company.foxes.clone();
        self.tk.busy = true;
        self.tk.error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move { apply_bulk(&targets, &foxes, &bulk) });
        cx.spawn(async move |this, cx| {
            let failed = job.await;
            let _ = this.update(cx, |this, cx| {
                this.tk.busy = false;
                if failed.is_empty() {
                    this.tk.sel.clear();
                } else {
                    this.tk.error = Some(failed.join(" · "));
                }
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The first task, from the empty page: its title in its project, given to its bot.
    fn tasks_create_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.tk.new_title.read(cx).text().trim().to_string();
        if title.is_empty() || self.tk.busy {
            self.tk.error = (title.is_empty()).then(|| t!("tasks.title_first").into_owned());
            cx.notify();
            return;
        }
        let Some(company) = self.current_company() else { return };
        let project = self
            .tk
            .new_project
            .as_ref()
            .and_then(|id| company.projects.iter().find(|project| &project.id == id))
            .or_else(|| company.projects.iter().find(|project| !project.hidden));
        // None: the company has no project yet, so the job makes one first.
        let project = project.map(|project| project.path.clone());
        let (company_path, company_name) = (company.path.clone(), company.name.clone());
        let fox = self.tk.new_bot.clone().or_else(|| default_bot(company).map(|fox| fox.id.clone()));
        let new = loomfox_core::task::NewTask { title, fox, by: Some(GOD.to_string()), ..Default::default() };
        self.tk.busy = true;
        self.tk.error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let project = match project {
                Some(path) => loomfox_core::Project::open(path),
                None => loomfox_core::project::for_task(&company_path, &company_name)?,
            };
            loomfox_core::task::create(&project, &new).map(|_| ())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.tk.busy = false;
                match result {
                    Ok(()) => this.tk.new_title.update(cx, |input, cx| input.set_text("", window, cx)),
                    Err(error) => this.tk.error = Some(error),
                }
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Ask the lead to plan: the box's text, posted in the plan channel as you, then that channel.
    fn tasks_send_plan(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.current_company().and_then(plan_channel).map(|channel| channel.name.clone()) else { return };
        let text = self.tk.plan.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let input = self.tk.plan.clone();
        self.post_text(channel.clone(), text, None, Some(input), cx);
        self.open_channel(&channel, cx);
    }

    /// Companies › Tasks.
    pub(in crate::shell) fn tasks_page(&self, company: &CompanyView, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.tk.focus_next.replace(false) {
            window.focus(&self.tk.focus, cx);
        }
        let now = loomfox_core::time::now_secs();
        let options = self.tasks_options();
        let query = self.tk.search.read(cx).text().to_string();
        let all = items_landed(company, now, &self.tk.landed);
        let totals = counts(&all, now);
        let empty = all.iter().all(|item| item.hidden());
        let shown: Vec<&Item> = all.iter().filter(|item| admits(&options, item, &query)).collect();
        let body = if empty {
            self.tasks_empty(company, theme, cx)
        } else if options.layout == TasksLayout::List {
            self.tasks_list(company, &shown, &options, now, theme, cx)
        } else if options.group == TasksGroup::Bot {
            self.tasks_by_bot(company, &shown, &all, now, theme, cx)
        } else {
            self.tasks_board(company, &shown, &options, now, theme, cx)
        };
        div()
            .id("tasks-page")
            .track_focus(&self.tk.focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| this.tasks_key(event, window, cx)))
            // A card let go of anywhere but a column goes back to its place.
            .on_drop(cx.listener(|this, drag: &TaskDrag, window, cx| this.tasks_drop(drag, None, window, cx)))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, cx| {
                // A click on the page (not in a box) gives its keys back.
                if !this.tasks_typing(window, cx) {
                    window.focus(&this.tk.focus, cx);
                }
            }))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.tasks_top(company, &totals, &options, empty, theme, cx))
            .child(self.tasks_filters(company, &all, &totals, &options, empty, theme, cx))
            .when_some(self.tk.error.clone(), |this, error| {
                this.child(div().px(px(PAGE_X)).pb_2().text_sm().text_color(theme.destructive).child(error))
            })
            .child(div().flex_1().min_h_0().flex().flex_col().border_t_1().border_color(theme.border).child(body))
            .into_any_element()
    }

    /// "Tasks", the counts, search, Board / List and + Task.
    fn tasks_top(&self, _company: &CompanyView, totals: &Counts, options: &TasksOptions, empty: bool, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let dot = || div().text_color(theme.muted_foreground).child("·");
        let counts = if empty {
            div().text_size(px(13.5)).text_color(theme.muted_foreground).child(t!("tasks.no_tasks"))
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(13.5))
                .child(div().font_weight(FontWeight::MEDIUM).child(t!("tasks.n_open", n = totals.open)))
                .when(totals.working > 0, |this| {
                    this.child(dot()).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_color(brand::working())
                            .child(crate::shell::glyph_mark(Glyph::Working, 11.0, "tasks-top-working", theme, cx))
                            .child(t!("tasks.n_working", n = totals.working)),
                    )
                })
                .when(totals.needs_you > 0, |this| {
                    this.child(dot()).child(div().text_color(brand::fox_orange()).child(crate::i18n::count(totals.needs_you, "tasks.needs_you")))
                })
                .child(dot())
                .child(div().text_color(theme.muted_foreground).child(t!("tasks.n_done_week", n = totals.done_week)))
        };
        let search = probed(
            "tasks-search",
            div()
                .w(px(230.0))
                .flex()
                .items_center()
                .gap_2()
                .px(px(11.0))
                .h(px(32.0))
                .rounded(px(9.0))
                .border_1()
                .border_color(hex(0x303032))
                .bg(hex(0x141416))
                .child(icon(SEARCH).size(px(14.0)).text_color(theme.muted_foreground))
                .child(div().flex_1().min_w_0().text_size(px(13.0)).child(self.tk.search.clone()))
                .child(kbd("/", theme)),
        );
        let switch = |id: &'static str, glyph: &'static [u8], label: SharedString, layout: TasksLayout, cx: &mut Context<Self>| {
            let on = options.layout == layout;
            probed(
                id,
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .h(px(26.0))
                    .rounded(px(7.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .text_color(if on { theme.foreground } else { theme.muted_foreground })
                    .when(on, |this| this.bg(hex(0x232326)))
                    .child(icon(glyph).size(px(13.0)).text_color(if on { theme.foreground } else { theme.muted_foreground }))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_tasks_options(|options| options.layout = layout, cx))),
            )
        };
        let switcher = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .p(px(3.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(hex(0x303032))
            .bg(hex(0x141416))
            .child(switch("tasks-board", SQUARE_KANBAN, t!("tasks.board").into(), TasksLayout::Board, cx))
            .child(switch("tasks-list", LIST, t!("tasks.list").into(), TasksLayout::List, cx));
        let add = probed(
            "tasks-add",
            div()
                .id("tasks-add")
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(14.0))
                .h(px(32.0))
                .rounded(px(9.0))
                .bg(brand::fox_orange())
                .text_color(hex(0x160c04))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|this| this.opacity(0.9))
                .child(t!("tasks.add_task"))
                .child(
                    div()
                        .px(px(5.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(hex(0x160c04).opacity(0.3))
                        .text_size(px(11.0))
                        .opacity(0.75)
                        .child("C"),
                )
                .on_click(cx.listener(|this, _, window, cx| this.tasks_new(window, cx))),
        );
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px(px(PAGE_X))
            .pt(px(14.0))
            .pb(px(10.0))
            .child(div().text_size(px(17.0)).font_weight(FontWeight::SEMIBOLD).child(t!("co.tasks")))
            .child(counts)
            .child(div().flex_1())
            .child(search)
            .child(switcher)
            .child(add)
    }

    /// A filter menu: its button, and a checked row for each choice (`key`, words).
    #[allow(clippy::too_many_arguments)]
    fn tasks_filter_menu(
        &self,
        id: &'static str,
        menu: Menu,
        glyph: Option<&'static [u8]>,
        label: String,
        choices: Vec<(String, String, bool)>,
        toggle: fn(&mut TasksOptions, &str),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = choices.iter().any(|(_, _, checked)| *checked);
        let picked = choices.iter().filter(|(_, _, checked)| *checked).count();
        let trigger = pill(SharedString::from(format!("{id}-trigger")), on, theme)
            .children(glyph.map(|glyph| icon(glyph).size(px(13.0)).text_color(if on { brand::fox_orange() } else { theme.foreground })))
            .child(if picked > 0 { format!("{label} · {picked}") } else { label.clone() })
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let mut dropdown = DropdownMenu::new(id, self.tk.menu == Some(menu))
            .side(Side::Bottom)
            .align(Align::Start)
            .width(px(220.0))
            .trigger(probed(id, trigger))
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.tk.menu = open.then_some(menu);
                cx.notify();
            }));
        if choices.is_empty() {
            dropdown = dropdown.label(t!("tasks.none_yet", what = label.to_lowercase()).into_owned());
        }
        for (key, words, checked) in choices {
            dropdown = dropdown.item(MenuItem::new(words).checked(checked).close_on_select(false).on_select(cx.listener(move |this, _, _, cx| {
                this.set_tasks_options(|options| toggle(options, &key), cx);
            })));
        }
        dropdown.into_any_element()
    }

    /// Project, Bot, Goal and Label; Mine; Needs you; Group by; archived and cancelled.
    #[allow(clippy::too_many_arguments)]
    fn tasks_filters(&self, company: &CompanyView, all: &[Item], totals: &Counts, options: &TasksOptions, empty: bool, theme: &Theme, cx: &mut Context<Self>) -> Div {
        fn flip<T: PartialEq + Clone>(list: &mut Vec<T>, value: T) {
            match list.iter().position(|each| *each == value) {
                Some(ix) => {
                    list.remove(ix);
                },
                None => list.push(value),
            }
        }
        let projects: Vec<(String, String, bool)> = company
            .projects
            .iter()
            .filter(|project| !project.hidden)
            .map(|project| (project.id.clone(), project.name.clone(), options.projects.contains(&project.id)))
            .collect();
        let mut bots: Vec<(String, String, bool)> = company
            .profiles
            .iter()
            .filter(|fox| !fox.pending)
            .map(|fox| (fox.id.clone(), fox.name.clone(), options.bots.contains(&fox.id)))
            .collect();
        bots.push((GOD.to_string(), t!("common.you").into_owned(), options.bots.iter().any(|id| id == GOD)));
        let goals: Vec<(String, String, bool)> =
            company.home.goals.iter().map(|goal| (goal.n.to_string(), goal.title.clone(), options.goals.contains(&goal.n))).collect();
        let mut labels: Vec<String> = all.iter().flat_map(|item| item.task.labels.iter().cloned()).collect();
        labels.sort();
        labels.dedup();
        let labels: Vec<(String, String, bool)> = labels.into_iter().map(|label| (label.clone(), label.clone(), options.labels.contains(&label))).collect();
        let mine = probed(
            "tasks-mine",
            pill("tasks-mine", options.mine, theme)
                .child(you_avatar(14.0, theme))
                .child(t!("tasks.mine"))
                .on_click(cx.listener(|this, _, _, cx| this.set_tasks_options(|options| options.mine = !options.mine, cx))),
        );
        let needs = probed(
            "tasks-needs",
            pill("tasks-needs", options.needs_you, theme)
                .text_color(brand::fox_orange())
                .border_color(brand::fox_orange().opacity(if options.needs_you { 0.8 } else { 0.45 }))
                .child(crate::shell::glyph_mark(Glyph::NeedsYou, 12.0, "tasks-needs", theme, cx))
                .child(t!("co.needs_you"))
                .when(totals.needs_you > 0, |this| {
                    this.child(
                        div()
                            .px(px(5.0))
                            .rounded(px(5.0))
                            .bg(brand::fox_orange().opacity(0.2))
                            .text_size(px(11.0))
                            .child(totals.needs_you.to_string()),
                    )
                })
                .on_click(cx.listener(|this, _, _, cx| this.set_tasks_options(|options| options.needs_you = !options.needs_you, cx))),
        );
        let group = TasksGroup::ALL.iter().fold(
            DropdownMenu::new("tasks-group", self.tk.menu == Some(Menu::Group))
                .side(Side::Bottom)
                .align(Align::End)
                .width(px(160.0))
                .trigger(probed(
                    "tasks-group",
                    pill("tasks-group-trigger", false, theme)
                        .font_weight(FontWeight::SEMIBOLD)
                        .bg(hex(0x232326))
                        .child(options.group.label())
                        .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground)),
                ))
                .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                    this.tk.menu = open.then_some(Menu::Group);
                    cx.notify();
                })),
            |menu, group| {
                let group = *group;
                menu.item(MenuItem::new(group.label()).radio(options.group == group).on_select(cx.listener(move |this, _, _, cx| {
                    this.tk.menu = None;
                    this.set_tasks_options(|options| options.group = group, cx);
                })))
            },
        );
        let hidden_words = if options.show_hidden { t!("tasks.hidden_shown") } else { t!("tasks.hidden_hidden") };
        let hidden = DropdownMenu::new("tasks-hidden", self.tk.menu == Some(Menu::Hidden))
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(240.0))
            .trigger(probed(
                "tasks-hidden",
                pill("tasks-hidden-trigger", options.show_hidden, theme)
                    .child(hidden_words)
                    .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground)),
            ))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tk.menu = open.then_some(Menu::Hidden);
                cx.notify();
            }))
            .item(MenuItem::new(t!("tasks.hide_hidden")).radio(!options.show_hidden).on_select(cx.listener(|this, _, _, cx| {
                this.tk.menu = None;
                this.set_tasks_options(|options| options.show_hidden = false, cx);
            })))
            .item(MenuItem::new(t!("tasks.show_hidden")).radio(options.show_hidden).on_select(cx.listener(|this, _, _, cx| {
                this.tk.menu = None;
                this.set_tasks_options(|options| options.show_hidden = true, cx);
            })));
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(PAGE_X))
            .pb(px(12.0))
            .when(empty, |this| this.opacity(0.45))
            .child(self.tasks_filter_menu("tasks-project", Menu::Project, Some(FOLDER), t!("appr.project").into_owned(), projects, |options, id| flip(&mut options.projects, id.to_string()), theme, cx))
            .child(self.tasks_filter_menu("tasks-bot", Menu::Bot, None, t!("tasks.bot").into_owned(), bots, |options, id| flip(&mut options.bots, id.to_string()), theme, cx))
            .child(self.tasks_filter_menu(
                "tasks-goal",
                Menu::Goal,
                None,
                t!("tasks.goal").into_owned(),
                goals,
                |options, n| {
                    if let Ok(n) = n.parse() {
                        flip(&mut options.goals, n);
                    }
                },
                theme,
                cx,
            ))
            .child(self.tasks_filter_menu("tasks-label", Menu::Label, None, t!("tasks.label").into_owned(), labels, |options, label| flip(&mut options.labels, label.to_string()), theme, cx))
            .child(div().w(px(1.0)).h(px(20.0)).mx_1().bg(theme.border))
            .child(mine)
            .child(needs)
            .child(div().flex_1())
            .child(div().text_size(px(13.0)).text_color(theme.muted_foreground).child(t!("tasks.group_by")))
            .child(group)
            .child(hidden)
    }

    /// A bot's face as a link to its page, or yours; None for nobody.
    fn tasks_face(&self, key: String, company: &CompanyView, fox: Option<&str>, size: f32, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        match fox {
            Some(id) if id != GOD => {
                let profile = company.profile(id)?;
                let face = fox_badge(&profile.name, profile.portrait.as_ref(), size);
                Some(self.bot_link(key, id, LinkLook::Face, face, cx))
            },
            _ => Some(you_avatar(size, theme)),
        }
    }

    /// The words on a card's live line beyond the state's own: how long it has worked this
    /// turn, and who reviews it.
    fn tasks_line_words(company: &CompanyView, item: &Item, now: u64) -> Option<String> {
        match &item.state {
            TaskState::Working { .. } => task_run(company, item.project, &item.task.key).map(|run| t!("tasks.working_for", age = short_ago(run.turn_started(), now)).into_owned()),
            TaskState::Review => {
                let reviewer = company.reviewers.get(&(item.project.to_string(), item.task.key.clone()));
                let who = match reviewer.map(String::as_str) {
                    None | Some(GOD) | Some("you") => t!("tasks.you_lower").into_owned(),
                    Some(id) => company.fox_name(id),
                };
                Some(t!("tasks.in_review_by", who = who).into_owned())
            },
            _ => None,
        }
    }

    /// Its pull request in a few words and their colour: "#12 · checks passed", "#4 draft".
    fn tasks_pr(&self, item: &Item, theme: &Theme) -> Option<(String, Hsla)> {
        use loomfox_core::pr::State;
        let Some(pr) = self.tasks.prs.get(&item.row.path) else {
            return item.task.pr.map(|n| (format!("#{n}"), theme.muted_foreground));
        };
        let n = pr.number;
        Some(match pr.state {
            State::Draft => (t!("tasks.pr_draft", n = n).into_owned(), theme.muted_foreground),
            State::Merged => (t!("tasks.pr_merged", n = n).into_owned(), brand::success()),
            State::Closed => (t!("tasks.pr_closed", n = n).into_owned(), theme.muted_foreground),
            State::Open if pr.checks.failed > 0 => (t!("tasks.pr_failed", n = n).into_owned(), brand::failed()),
            State::Open if pr.checks.pending > 0 => (t!("tasks.pr_running", n = n).into_owned(), brand::working()),
            State::Open if pr.checks.passed > 0 => (t!("tasks.pr_passed", n = n).into_owned(), brand::success()),
            State::Open => (format!("#{n}"), theme.muted_foreground),
        })
    }

    /// Its sub-tasks, done of all: (done, all), None without any.
    fn tasks_subs(company: &CompanyView, item: &Item) -> Option<(usize, usize)> {
        let id = item.task.id.as_deref()?;
        let children: Vec<&TaskRow> =
            company.task_rows().filter_map(|row| row.task.as_ref()).filter(|task| task.parent.as_deref() == Some(id)).collect();
        let done = children.iter().filter(|task| task.status == TaskStatus::Done).count();
        (!children.is_empty()).then_some((done, children.len()))
    }

    /// A row's or card's ⋯ (also on right-click): Open task, then Delete task….
    fn tasks_item_menu(&self, id: &str, item: &Item, group: SharedString, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let uid = item.uid();
        let open = self.tk.item_menu.as_deref() == Some(uid.as_str());
        let trigger = div()
            .id(SharedString::from(format!("tasks-more-{id}")))
            .flex_none()
            .size(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|this| this.bg(hex(0x26262a)))
            .when(!open, |this| this.invisible().group_hover(group, |this| this.visible()))
            .child(icon(ELLIPSIS).size(px(14.0)).text_color(theme.muted_foreground));
        let (project, key) = (item.project.to_string(), item.task.key.clone());
        let target = (project.clone(), key.clone());
        DropdownMenu::new(SharedString::from(format!("tasks-item-menu-{id}")), open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(190.0))
            .trigger(probed(format!("tasks-more-{}", item.label()), trigger))
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                // Not a click on the row or card under it.
                cx.stop_propagation();
                this.tk.item_menu = open.then(|| uid.clone());
                cx.notify();
            }))
            .item(MenuItem::new(t!("tasks.open_task")).on_select(cx.listener(move |this, _, window, cx| {
                this.tk.item_menu = None;
                this.open_task_page(&project, &key, window, cx);
            })))
            .separator()
            .item(MenuItem::new(t!("del.menu")).destructive(true).on_select(cx.listener(move |this, _, _, cx| {
                this.tk.item_menu = None;
                this.open_delete_tasks(vec![target.clone()], cx);
            })))
            .into_any_element()
    }

    /// Right-click on a row or card: its ⋯ menu.
    fn tasks_right_click(&self, uid: String, cx: &mut Context<Self>) -> impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.tk.item_menu = Some(uid.clone());
            cx.notify();
        })
    }

    /// A card: id and face, title, the live line, then project, sub-tasks, what it waits on and
    /// its pull request. `compact`: the board by bot's, one line of title.
    #[allow(clippy::too_many_arguments)]
    fn tasks_page_card(&self, list: &str, company: &CompanyView, item: &Item, compact: bool, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let uid = item.uid();
        let key = format!("{list}-{uid}");
        let focused = self.tk.sel.focus.as_deref() == Some(uid.as_str());
        let id = crate::shell::atoms::task_key::task_key(item.label(), px(12.0)).text_color(theme.muted_foreground);
        let title = div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(theme.foreground);
        let pr = self.tasks_pr(item, theme).map(|(words, color)| {
            div().flex_none().flex().items_center().gap(px(4.0)).text_size(px(12.0)).text_color(color).child(icon(GIT_PULL_REQUEST).size(px(12.0)).text_color(color)).child(words)
        });
        let line = Self::tasks_card_line(&key, item, Self::tasks_line_words(company, item, now), now, theme, cx);
        // The line says it already when it is the state.
        let waits = (!item.open_deps.is_empty() && !matches!(item.state, TaskState::WaitingOn { .. })).then(|| {
            chip(theme)
                .border_1()
                .border_color(brand::fox_orange().opacity(0.45))
                .bg(gpui::transparent_black())
                .text_color(brand::fox_orange())
                .child(icon(LINK).size(px(11.0)).text_color(brand::fox_orange()))
                .child(t!("tasks.waiting_on", deps = item.open_deps.join(", ")))
        });
        let face = self.tasks_face(format!("tasks-face-{key}"), company, item.fox(), 18.0, theme, cx);
        // A bot's messages to you about the task, unread: they count here, not on its DM.
        let unread = crate::shell::templates::companies::unread_badge(crate::shell::organisms::task_mail::unread(company, item.task), format!("tasks-unread-card-{}", item.label()), cx);
        let group = SharedString::from(format!("tasks-card-group-{key}"));
        let more = self.tasks_item_menu(&key, item, group.clone(), theme, cx);
        let body = if compact {
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(div().flex().items_center().gap(px(8.0)).min_w_0().child(id).child(title.flex_1().min_w_0().truncate().child(item.task.title.clone())).children(unread).child(more))
                .child(div().flex().items_center().gap(px(8.0)).min_w_0().child(div().min_w_0().child(line)).children(pr).children(waits))
        } else {
            let subs = Self::tasks_subs(company, item).map(|(done, total)| {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                    .text_size(px(12.0))
                    .text_color(theme.muted_foreground)
                    .child(crate::shell::pages::settings_page::progress_ring(done, total, 12.0, theme))
                    .child(format!("{done}/{total}"))
            });
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                // The face keeps the card's right edge; ⋯ shows beside it on hover.
                .child(div().flex().items_center().justify_between().gap_2().child(id).child(div().flex_1()).children(unread).child(more).children(face))
                .child(title.line_clamp(2).text_ellipsis().child(item.task.title.clone()))
                .child(line)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(chip(theme).child(icon(FOLDER).size(px(11.0)).text_color(theme.muted_foreground)).child(item.project_name.to_string()))
                        .children(subs)
                        .children(waits)
                        .children(pr),
                )
        };
        let (project, task_key, uid_click) = (item.project.to_string(), item.task.key.clone(), item.uid());
        let border = if focused { brand::fox_orange().opacity(0.8) } else if item.needs_you { brand::fox_orange().opacity(0.45) } else { hex(0x2a2a2d) };
        let bg = if item.needs_you { hex(0x1d1610) } else { hex(0x141416) };
        // Crossing the board it lifts: its frame grows 1.5% each way under a shadow (GPUI can't
        // scale; the text stays put so nothing rewraps on the way).
        let lift = crate::shell::atoms::list_motion::board_lift(list, &uid);
        let width = crate::shell::atoms::list_motion::board_size(list, &uid).map_or(240.0, |size| f32::from(size.width));
        let grow = 0.015 * width * lift;
        let held = cx.has_active_drag() && self.tk.drag.as_ref().is_some_and(|(drag, _)| drag.uid == uid);
        let draggable = !compact && item.task.status != TaskStatus::Discarded && {
            let options = self.tasks_options();
            options.layout == TasksLayout::Board && options.group == TasksGroup::Status
        };
        probed(
            format!("tasks-card-{}", item.label()),
            div()
                .id(SharedString::from(format!("tasks-card-{key}")))
                .group(group)
                .relative()
                .w_full()
                .px(px(12.0))
                .py(px(11.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(if lift > 0.0 { gpui::transparent_black() } else { border })
                .bg(if lift > 0.0 { gpui::transparent_black() } else { bg })
                .when(item.hidden(), |this| this.opacity(0.55))
                // Where it was picked up from, while it is held.
                .when(held, |this| this.opacity(0.35))
                .cursor_pointer()
                .when(lift == 0.0, |this| this.hover(|this| this.border_color(hex(0x3a3a3d))))
                .when(lift > 0.0, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top(px(-grow))
                            .left(px(-grow))
                            .right(px(-grow))
                            .bottom(px(-grow))
                            .rounded(px(10.0 + grow))
                            .border_1()
                            .border_color(border)
                            .bg(bg)
                            .shadow(lifted_shadow(lift)),
                    )
                })
                .child(body)
                .when(draggable, |this| {
                    let drag = TaskDrag {
                        uid: uid.clone(),
                        board: list.to_string(),
                        from: item.task.status,
                        label: item.label(),
                        title: item.task.title.clone(),
                        project: item.project_name.to_string(),
                        width,
                        grab: std::rc::Rc::default(),
                    };
                    let focus = self.tk.focus.clone();
                    this.on_drag(drag, move |drag: &TaskDrag, grab, window, cx| {
                        drag.grab.set(grab);
                        // Esc reaches the page while the card is held.
                        window.focus(&focus, cx);
                        cx.new(|_| drag.clone())
                    })
                })
                .on_mouse_down(gpui::MouseButton::Right, self.tasks_right_click(uid.clone(), cx))
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| this.tasks_click(&uid_click, &project, &task_key, event, window, cx))),
        )
    }

    /// A card's live line. When its state changes (a bot moved it, or you did), the old line
    /// fades out over 150ms and the new one in over 200ms after it; a fade under Reduce Motion
    /// too. Drawn first, or with the page shown again, it stands still.
    fn tasks_card_line(key: &str, item: &Item, words: Option<String>, now: u64, theme: &Theme, cx: &gpui::App) -> AnyElement {
        use std::time::Duration;
        let paced = crate::shell::atoms::changes::paced;
        let (out, come_for) = (paced(Duration::from_millis(150)), paced(Duration::from_millis(200)));
        let line = state_line(&item.state, words.clone(), format!("tasks-{key}"), now, theme, cx);
        let shown = LineShown { glyph: Glyph::of(&item.state).name(), state: item.state.clone(), words };
        let Some((was, ago)) = crate::shell::atoms::changes::swapped(&format!("tasks-line-{key}"), &shown, out + come_for) else { return line };
        let gone = (ago.as_secs_f32() / out.as_secs_f32()).min(1.0);
        let come = (ago.saturating_sub(out).as_secs_f32() / come_for.as_secs_f32()).min(1.0);
        div()
            .relative()
            .min_w_0()
            .child(div().opacity(come).child(line))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .opacity(1.0 - gone)
                    .child(state_line(&was.state, was.words, format!("tasks-{key}-was"), now, theme, cx)),
            )
            .child(gpui::canvas(|_, window, _| window.request_animation_frame(), |_, _, _, _| {}).absolute().size_0())
            .into_any_element()
    }

    /// The board: a column per group (status, project or goal), Done narrow and folded.
    fn tasks_board(&self, company: &CompanyView, shown: &[&Item], options: &TasksOptions, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let place = company.path.display().to_string();
        // One board for the grouping: a card whose task changes column crosses it.
        let board = format!("tasks-{place}-board-{:?}", options.group);
        // What filters it, so narrowing what shows never rolls the counts.
        let shown_by = format!("{options:?}-{}", self.tk.search.read(cx).text());
        let held = self.tk.drag.as_ref().filter(|_| cx.has_active_drag());
        let mut columns: Vec<AnyElement> = Vec::new();
        for group in groups(company, shown, options.group, false) {
            let done = group.status == Some(TaskStatus::Done);
            let list = format!("{board}-{}", group.key);
            // A column a held card can go to: by status, one the status picker offers.
            let target = group.status.filter(|status| options.group == TasksGroup::Status && *status != TaskStatus::Discarded);
            let over = held.is_some_and(|(drag, over)| target.is_some() && *over == target && Some(drag.from) != target);
            let count = crate::shell::atoms::changes::roll(&format!("{board}-{}-{shown_by}", group.key), group.items.len(), cx);
            let head = div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(4.0))
                .pb(px(10.0))
                .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child(group.title.clone()))
                .child(div().text_size(px(13.5)).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(count))
                .child(div().flex_1())
                .when(!done && group.status.is_some(), |this| {
                    this.child(probed(
                        format!("tasks-col-add-{}", group.key),
                        div()
                            .id(SharedString::from(format!("tasks-col-add-{}", group.key)))
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|this| this.text_color(theme.foreground))
                            .child(icon(PLUS).size(px(14.0)).text_color(theme.muted_foreground))
                            .on_click(cx.listener(|this, _, window, cx| this.tasks_new(window, cx))),
                    ))
                });
            let body = if done && !self.tk.done_open {
                self.tasks_done_summary(company, &group.items, now, theme, cx)
            } else {
                let rows: Vec<(String, AnyElement)> =
                    group.items.iter().map(|item| (item.uid(), self.tasks_page_card(&board, company, item, false, now, theme, cx))).collect();
                crate::shell::atoms::list_motion::motion_board_list(&board, &list, rows, 8.0, cx)
            };
            // The held card lands on top: its task is the one changed last.
            let body = div()
                .relative()
                .child(body)
                .when(over, |this| this.child(div().absolute().top(px(-5.0)).left_0().right_0().h(px(2.0)).rounded_full().bg(brand::fox_orange())));
            columns.push(
                div()
                    .when(done, |this| this.w(px(if self.tk.done_open { 260.0 } else { 170.0 })).flex_none())
                    .when(!done, |this| this.flex_1().min_w(px(240.0)))
                    .flex()
                    .flex_col()
                    // The whole column takes a held card, its empty foot too; lit while the card
                    // is over it, in a margin of its own so nothing moves.
                    .m(px(-6.0))
                    .p(px(6.0))
                    .rounded(px(12.0))
                    .when(over, |this| this.bg(hex(0x131315)))
                    .child(head)
                    .child(body)
                    .child(div().flex_1())
                    .map(|this| match target {
                        Some(status) => {
                            let name = format!("tasks-col-{}", group.key);
                            let probe = name.clone();
                            this.id(SharedString::from(name.clone()))
                                .debug_selector(move || name)
                                // The checks find the whole column by its name.
                                .child(gpui::canvas(move |bounds, _, _| crate::probe::record(probe.clone(), bounds), |_, _, _, _| {}).absolute().inset_0())
                                .on_drag_move::<TaskDrag>(cx.listener(move |this, event: &gpui::DragMoveEvent<TaskDrag>, _, cx| this.tasks_drag_over(event, status, cx)))
                                .on_drop(cx.listener(move |this, drag: &TaskDrag, window, cx| this.tasks_drop(drag, Some(status), window, cx)))
                                .into_any_element()
                        },
                        None => this.into_any_element(),
                    }),
            );
        }
        if columns.is_empty() {
            columns.push(div().text_color(theme.muted_foreground).child(t!("tasks.no_match")).into_any_element());
        }
        crate::ui::scroll_area::ScrollArea::new("tasks-board-scroll")
            .flex_1()
            .min_h_0()
            .fill_height(true)
            .child(crate::shell::atoms::list_motion::board_scope(&board, div().flex_1().flex().gap(px(14.0)).px(px(PAGE_X)).py(px(18.0)).children(columns)))
            .into_any_element()
    }

    /// Done, folded: how many this week, the latest few with their faces, and Show.
    fn tasks_done_summary(&self, company: &CompanyView, done: &[&Item], now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let week = done.iter().filter(|item| item.updated + WEEK >= now).count();
        let latest: Vec<String> = done.iter().take(3).map(|item| item.label()).collect();
        let mut faces: Vec<AnyElement> = Vec::new();
        let mut seen: Vec<Option<&str>> = Vec::new();
        for item in done.iter().take(6) {
            if seen.contains(&item.fox()) {
                continue;
            }
            seen.push(item.fox());
            if let Some(face) = self.tasks_face(format!("tasks-done-face-{}", seen.len()), company, item.fox(), 18.0, theme, cx) {
                faces.push(div().ml(px(-4.0)).child(face).into_any_element());
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(12.0))
            .rounded(px(10.0))
            .border_1()
            .border_dashed()
            .border_color(hex(0x2a2a2d))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(crate::shell::glyph_mark(Glyph::Done, 13.0, "tasks-done-week", theme, cx))
                    .child(t!("tasks.week_done", n = week)),
            )
            .when(!latest.is_empty(), |this| {
                this.child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("tasks.latest", list = latest.join(", "))))
            })
            .when(!faces.is_empty(), |this| this.child(div().flex().pl(px(4.0)).children(faces)))
            .when(!done.is_empty(), |this| {
                // The column's width, as drawn: the label centred in a full-width button.
                this.child(crate::shell::templates::companies::probed_wide(
                    "tasks-done-show",
                    div()
                        .id("tasks-done-show")
                        .flex()
                        .justify_center()
                        .py(px(5.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(hex(0x303032))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|this| this.bg(hex(0x1c1c1f)))
                        .child(t!("tasks.show"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.tk.done_open = true;
                            cx.notify();
                        })),
                ))
            })
            .into_any_element()
    }
}

/// The bot the first task goes to unless another is picked: the first hired bot that isn't the
/// lead (the lead plans), else the lead.
pub(in crate::shell) fn default_bot(company: &CompanyView) -> Option<&FoxView> {
    let lead = company.lead(None).map(|fox| fox.id.clone());
    let hired = || company.profiles.iter().filter(|fox| !fox.pending && fox.blocked.is_none());
    hired().find(|fox| Some(&fox.id) != lead.as_ref()).or_else(|| hired().next())
}

/// The list's columns, past the box and the title. A task's cost is on its page and in Spend.
const ID_W: f32 = 64.0;
const WHO_W: f32 = 230.0;
const PROJECT_W: f32 = 130.0;
const GOAL_W: f32 = 150.0;
const LABELS_W: f32 = 84.0;
const UPDATED_W: f32 = 56.0;

impl Shell {
    /// The list: a header, a group per status (or bot, project, goal), the key hints, and the
    /// bulk bar while rows are picked.
    fn tasks_list(&self, company: &CompanyView, shown: &[&Item], options: &TasksOptions, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let place = company.path.display().to_string();
        let order = std::rc::Rc::new(self.tasks_order(company, now, cx));
        let cell = |w: f32| div().w(px(w)).flex_none().min_w_0();
        let head = div()
            .flex()
            .items_center()
            .gap_3()
            .px(px(PAGE_X))
            .py(px(9.0))
            .border_b_1()
            .border_color(hex(0x232326))
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(div().w(px(16.0)).flex_none())
            .child(cell(ID_W).child(t!("tasks.col_id")))
            .child(div().flex_1().min_w_0().child(t!("tasks.col_title")))
            .child(cell(WHO_W).child(t!("tasks.col_assignee")))
            .child(cell(PROJECT_W).child(t!("appr.project")))
            .child(cell(GOAL_W).child(t!("tasks.goal")))
            .child(cell(LABELS_W).child(t!("tasks.col_labels")))
            .child(cell(UPDATED_W).child(t!("tasks.col_updated")))
            // Over the rows' ⋯.
            .child(div().w(px(22.0)).flex_none());
        let mut body = div().w_full().flex().flex_col().child(head);
        for group in groups(company, shown, options.group, true) {
            let done = group.status == Some(TaskStatus::Done);
            let folded = done && !self.tk.done_open;
            let glyph = group.status.map(status_glyph);
            let toggle = done.then(|| {
                probed(
                    "tasks-list-done",
                    div()
                        .id("tasks-list-done")
                        .px(px(9.0))
                        .py(px(2.0))
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(hex(0x303032))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|this| this.bg(hex(0x1c1c1f)))
                        .child(if folded { t!("tasks.show") } else { t!("tasks.hide") })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.tk.done_open = !this.tk.done_open;
                            cx.notify();
                        })),
                )
            });
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(PAGE_X))
                    .py(px(8.0))
                    .bg(hex(0x161618))
                    .border_b_1()
                    .border_color(hex(0x232326))
                    .children(glyph.map(|glyph| crate::shell::glyph_mark(glyph, 12.0, format!("tasks-group-{}", group.key), theme, cx)))
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(group.title.clone()))
                    .child(div().text_size(px(13.0)).text_color(theme.muted_foreground).child(group.items.len().to_string()))
                    .children(toggle)
                    .child(div().flex_1())
                    .child(probed(
                        format!("tasks-group-add-{}", group.key),
                        div()
                            .id(SharedString::from(format!("tasks-group-add-{}", group.key)))
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|this| this.text_color(theme.foreground))
                            .child(icon(PLUS).size(px(14.0)).text_color(theme.muted_foreground))
                            .on_click(cx.listener(|this, _, window, cx| this.tasks_new(window, cx))),
                    )),
            );
            if folded {
                continue;
            }
            let list = format!("tasks-{place}-list-{:?}-{}", options.group, group.key);
            let rows: Vec<(String, AnyElement)> =
                group.items.iter().map(|item| (item.uid(), self.tasks_row(company, item, now, theme, cx))).collect();
            body = body.child(crate::shell::atoms::list_motion::motion_list(&list, rows, cx));
        }
        let open: Vec<&&Item> = shown.iter().filter(|item| item.open()).collect();
        let spent: f64 = open
            .iter()
            .filter_map(|item| company.home.spend_by_task.get(&(item.project.to_string(), item.task.key.clone())).copied().flatten())
            .sum();
        let hint = |keys: &[&str], words: &str| {
            div().flex().items_center().gap(px(4.0)).children(keys.iter().map(|key| kbd(key, theme))).child(words.to_string())
        };
        let footer = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(14.0))
            .px(px(PAGE_X))
            .py(px(9.0))
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(12.5))
            .text_color(theme.muted_foreground)
            .child(hint(&["J", "K"], &t!("tasks.hint_move")))
            .child(hint(&["↵"], &t!("tasks.hint_open")))
            .child(hint(&["X"], &t!("tasks.hint_select")))
            .child(hint(&["⇧"], &t!("tasks.hint_range")))
            .child(hint(&["/"], &t!("tasks.hint_search")))
            .child(div().flex_1())
            .child(div().min_w_0().truncate().child(t!("tasks.open_spent", n = open.len(), spent = crate::shell::pages::bots::money(spent))));
        div()
            .flex_1()
            .min_h_0()
            .relative()
            .flex()
            .flex_col()
            .child(crate::ui::scroll_area::ScrollArea::new("tasks-list-scroll").flex_1().min_h_0().child(body.pb(px(80.0))))
            .child(footer)
            .children(self.tasks_bulk_bar(company, &order, theme, cx))
            .into_any_element()
    }

    /// A list row; a click opens the task, ⇧-click picks a range, ⌘-click or the box picks the row.
    fn tasks_row(&self, company: &CompanyView, item: &Item, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let uid = item.uid();
        let picked = self.tk.sel.picked.contains(&uid);
        let focused = self.tk.sel.focus.as_deref() == Some(uid.as_str());
        let cell = |w: f32| div().w(px(w)).flex_none().min_w_0().truncate();
        let tick = {
            let uid = uid.clone();
            probed(
                format!("tasks-pick-{}", item.label()),
                div()
                    .id(SharedString::from(format!("tasks-pick-{uid}")))
                    .flex_none()
                    .size(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(if picked { brand::fox_orange() } else { hex(0x3a3a3d) })
                    .when(picked, |this| this.bg(brand::fox_orange()).child(icon(CHECK).size(px(11.0)).text_color(hex(0x160c04))))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.tk.sel.toggle(&uid);
                        cx.notify();
                    })),
            )
        };
        let tag = match self.tasks_pr(item, theme) {
            Some((words, color)) => Some(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(12.0))
                    .text_color(color)
                    .child(icon(GIT_PULL_REQUEST).size(px(12.0)).text_color(color))
                    .child(words.split(' ').next().unwrap_or_default().to_string()),
            ),
            None => (!item.open_deps.is_empty()).then(|| {
                chip(theme)
                    .border_1()
                    .border_color(brand::fox_orange().opacity(0.45))
                    .bg(gpui::transparent_black())
                    .text_color(brand::fox_orange())
                    .child(icon(LINK).size(px(11.0)).text_color(brand::fox_orange()))
                    .child(item.open_deps.join(", "))
            }),
        };
        let who_name = match item.fox() {
            Some(id) if id != GOD => company.fox_name(id),
            _ => t!("common.you").into_owned(),
        };
        let words = Self::tasks_line_words(company, item, now).unwrap_or_else(|| crate::shell::molecules::task_state::badge_word(&item.state).to_string());
        let who = div()
            .w(px(WHO_W))
            .flex_none()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(7.0))
            .children(self.tasks_face(format!("tasks-row-face-{uid}"), company, item.fox(), 18.0, theme, cx))
            .child(div().flex_none().text_size(px(13.0)).child(who_name))
            .child(div().min_w_0().overflow_hidden().text_size(px(12.5)).child(glyph_word(Glyph::of(&item.state), words, format!("tasks-row-{uid}"), theme, cx)));
        let goal = item.task.goal.and_then(|n| company.home.goals.iter().find(|goal| goal.n == n)).map(|goal| goal.title.clone()).unwrap_or_default();
        // A bot's messages to you about the task, unread: they count here, not on its DM.
        let unread = crate::shell::templates::companies::unread_badge(crate::shell::organisms::task_mail::unread(company, item.task), format!("tasks-unread-{}", item.label()), cx);
        let (project, task_key, again) = (item.project.to_string(), item.task.key.clone(), uid.clone());
        let group = SharedString::from(format!("tasks-row-group-{uid}"));
        let more = self.tasks_item_menu(&format!("row-{uid}"), item, group.clone(), theme, cx);
        probed(
            format!("tasks-row-{}", item.label()),
            div()
                .id(SharedString::from(format!("tasks-row-{uid}")))
                .group(group)
                .relative()
                .w_full()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap_3()
                .px(px(PAGE_X))
                .h(px(39.0))
                .border_b_1()
                .border_color(hex(0x1e1e21))
                .text_size(px(13.5))
                .when(picked, |this| this.bg(hex(0x1a1714)))
                .when(focused && !picked, |this| this.bg(hex(0x17171a)))
                .when(item.hidden(), |this| this.opacity(0.55))
                .when(focused, |this| this.child(div().absolute().left_0().top_0().bottom_0().w(px(2.0)).bg(brand::fox_orange())))
                .cursor_pointer()
                .hover(|this| this.bg(hex(0x17171a)))
                .child(tick)
                .child(cell(ID_W).child(crate::shell::atoms::task_key::task_key(item.label(), px(12.0)).text_color(theme.muted_foreground)))
                .child(div().flex_1().min_w_0().overflow_hidden().flex().items_center().gap(px(8.0)).child(div().flex_shrink(1.0).min_w_0().overflow_hidden().truncate().child(item.task.title.clone())).children(tag).children(unread))
                .child(who)
                .child(div().w(px(PROJECT_W)).flex_none().min_w_0().child(chip(theme).child(icon(FOLDER).size(px(11.0)).text_color(theme.muted_foreground)).child(item.project_name.to_string())))
                .child(cell(GOAL_W).text_size(px(13.0)).text_color(theme.muted_foreground).child(goal))
                .child(div().w(px(LABELS_W)).flex_none().min_w_0().flex().gap_1().children(
                    item.task.labels.first().map(|label| chip(theme).border_1().border_color(hex(0x303032)).bg(gpui::transparent_black()).child(label.clone())),
                ))
                .child(cell(UPDATED_W).font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(11.5)).text_color(theme.muted_foreground).child(if item.updated == 0 { "–".to_string() } else { short_ago(item.updated, now) }))
                .child(more)
                .on_mouse_down(gpui::MouseButton::Right, self.tasks_right_click(uid.clone(), cx))
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| this.tasks_click(&again, &project, &task_key, event, window, cx))),
        )
    }

    /// A click on a card or row: ⇧ picks the range to it, ⌘ (Ctrl) picks or unpicks it, and a
    /// plain click opens the task's page.
    fn tasks_click(&mut self, uid: &str, project: &str, key: &str, event: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.modifiers();
        if modifiers.shift {
            let now = loomfox_core::time::now_secs();
            let Some(company) = self.current_company() else { return };
            let order = self.tasks_order(company, now, cx);
            self.tk.sel.extend(&order, uid);
            cx.notify();
        } else if modifiers.secondary(cx) {
            self.tk.sel.toggle(uid);
            cx.notify();
        } else {
            self.open_task_page(project, key, window, cx);
        }
    }

    /// "2 selected  OPN-6, FRG-4  Reassign A  Status S  Archive E  Delete ⌫  Clear Esc".
    fn tasks_bulk_bar(&self, company: &CompanyView, order: &[String], theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picked: Vec<&String> = self.tk.sel.picked.iter().filter(|uid| order.contains(uid)).collect();
        if picked.is_empty() {
            return None;
        }
        let now = loomfox_core::time::now_secs();
        let all = items(company, now);
        let ids: Vec<String> = picked.iter().filter_map(|uid| all.iter().find(|item| &item.uid() == *uid)).map(|item| item.label()).collect();
        let button = |id: &'static str, label: SharedString, key: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(11.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(hex(0x303032))
                .bg(hex(0x1c1c1f))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|this| this.bg(hex(0x232326)))
                .child(label)
                .child(kbd(key, theme))
        };
        let mut reassign = DropdownMenu::new("tasks-reassign", self.tk.menu == Some(Menu::Reassign))
            .side(Side::Top)
            .align(Align::Start)
            .width(px(200.0))
            .trigger(probed("tasks-reassign", button("tasks-reassign-trigger", t!("tasks.reassign").into(), "A")))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tk.menu = open.then_some(Menu::Reassign);
                cx.notify();
            }));
        for fox in company.profiles.iter().filter(|fox| !fox.pending && fox.blocked.is_none()) {
            let id = fox.id.clone();
            reassign = reassign.item(MenuItem::new(fox.name.clone()).on_select(cx.listener(move |this, _, _, cx| this.tasks_bulk(Bulk::Assign(Some(id.clone())), cx))));
        }
        reassign = reassign
            .separator()
            .item(MenuItem::new(t!("common.you")).on_select(cx.listener(|this, _, _, cx| this.tasks_bulk(Bulk::Assign(None), cx))));
        let status = [TaskStatus::Todo, TaskStatus::Doing, TaskStatus::Review, TaskStatus::Done].into_iter().fold(
            DropdownMenu::new("tasks-status", self.tk.menu == Some(Menu::Status))
                .side(Side::Top)
                .align(Align::Start)
                .width(px(160.0))
                .trigger(probed("tasks-status", button("tasks-status-trigger", t!("tasks.status").into(), "S")))
                .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                    this.tk.menu = open.then_some(Menu::Status);
                    cx.notify();
                })),
            |menu, status| menu.item(MenuItem::new(status_title(status)).on_select(cx.listener(move |this, _, _, cx| this.tasks_bulk(Bulk::Status(status), cx)))),
        );
        let archive = probed(
            "tasks-archive",
            button("tasks-archive", t!("tasks.archive").into(), "E").on_click(cx.listener(|this, _, _, cx| this.tasks_bulk(Bulk::Archive, cx))),
        );
        let delete = probed(
            "tasks-delete",
            button("tasks-delete", t!("tasks.delete").into(), "⌫").text_color(theme.destructive).on_click(cx.listener(|this, _, _, cx| {
                let now = loomfox_core::time::now_secs();
                let Some(order) = this.current_company().map(|company| this.tasks_order(company, now, cx)) else { return };
                let targets = delete_targets(&Selection { focus: None, ..this.tk.sel.clone() }, &order);
                this.open_delete_tasks(targets, cx);
            })),
        );
        let clear = probed(
            "tasks-clear",
            div()
                .id("tasks-clear")
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(8.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|this| this.text_color(theme.foreground))
                .child(t!("tasks.clear"))
                .child(kbd("Esc", theme))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tk.sel.clear();
                    cx.notify();
                })),
        );
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(52.0))
                .flex()
                .justify_center()
                .child(probed(
                    "tasks-bulk",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(14.0))
                        .py(px(9.0))
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(hex(0x303032))
                        .bg(hex(0x141416))
                        .shadow_lg()
                        .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(t!("tasks.n_selected", n = picked.len())))
                        .child(div().max_w(px(220.0)).truncate().text_size(px(13.0)).text_color(theme.muted_foreground).child(ids.join(", ")))
                        .child(reassign)
                        .child(status)
                        .child(archive)
                        .child(delete)
                        .child(clear)
                        .when(self.tk.busy, |this| this.opacity(0.6)),
                ))
                .into_any_element(),
        )
    }

    /// The board by bot: Now, Up next and Waiting on others, a lane per bot and one for you.
    fn tasks_by_bot(&self, company: &CompanyView, shown: &[&Item], all: &[Item], now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let place = company.path.display().to_string();
        let head = div()
            .flex()
            .items_center()
            .gap(px(14.0))
            .px(px(PAGE_X))
            .py(px(9.0))
            .border_b_1()
            .border_color(hex(0x232326))
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(div().w(px(200.0)).flex_none().child(t!("tasks.bot")))
            .child(div().flex_basis(px(0.0)).flex_grow(1.0).min_w_0().child(t!("appr.now")))
            .child(div().flex_basis(px(0.0)).flex_grow(1.0).min_w_0().child(t!("tasks.up_next")))
            .child(div().flex_basis(px(0.0)).flex_grow(1.0).min_w_0().child(t!("tasks.waiting_others")));
        let mut body = div().w_full().flex().flex_col().child(head);
        for lane in lanes(company, shown, all) {
            body = body.child(self.tasks_lane(company, &place, &lane, now, theme, cx));
        }
        crate::ui::scroll_area::ScrollArea::new("tasks-bot-scroll").flex_1().min_h_0().child(body).into_any_element()
    }

    fn tasks_lane(&self, company: &CompanyView, place: &str, lane: &Lane, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (name, role) = match lane.fox {
            Some(fox) => {
                let agent = if fox.agent.is_empty() {
                    self.agents.default_agent().map(|spec| spec.name).unwrap_or_default()
                } else {
                    self.agent_label(&fox.agent)
                };
                let role = fox.role.as_deref().filter(|role| !role.trim().is_empty()).map(crate::shell::organisms::workflow_chat::role_label);
                (fox.name.clone(), [role, Some(agent).filter(|agent| !agent.is_empty())].into_iter().flatten().collect::<Vec<_>>().join(" · "))
            },
            None => (t!("common.you").into_owned(), t!("tasks.owner").into_owned()),
        };
        let face = match lane.fox {
            Some(fox) => self.bot_link(format!("tasks-lane-face-{}", fox.id), &fox.id, LinkLook::Face, fox_badge(&fox.name, fox.portrait.as_ref(), 32.0), cx),
            None => you_avatar(32.0, theme),
        };
        let loaded = lane.open > LOADED;
        let bar = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .children((0..LOAD_STEPS).map(|step| {
                let filled = step < lane.open;
                div().w(px(16.0)).h(px(3.0)).rounded_full().bg(if !filled {
                    hex(0x2a2a2d)
                } else if loaded {
                    brand::fox_orange()
                } else {
                    brand::apricot()
                })
            }))
            .child(div().ml(px(4.0)).text_size(px(12.0)).text_color(theme.muted_foreground).child(t!("tasks.n_open", n = lane.open)));
        let who = div()
            .w(px(200.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(face)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child(name))
                            .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(role)),
                    ),
            )
            .child(bar)
            .children(lane.note.clone().map(|note| {
                div().text_size(px(12.5)).text_color(if lane.busiest { brand::fox_orange() } else { theme.muted_foreground }).child(note)
            }));
        let column = |name: &str, items: &[&Item], empty: &str, cx: &mut Context<Self>| {
            let list = format!("tasks-{place}-lane-{}-{name}", lane.key);
            let rows: Vec<(String, AnyElement)> = items.iter().map(|item| (item.uid(), self.tasks_page_card(&list, company, item, true, now, theme, cx))).collect();
            let cell = div().flex_basis(px(0.0)).flex_grow(1.0).min_w_0().overflow_hidden();
            if rows.is_empty() {
                cell.pt(px(4.0)).text_size(px(13.0)).text_color(theme.muted_foreground).child(empty.to_string())
            } else {
                cell.child(crate::shell::atoms::list_motion::motion_list_gap(&list, rows, 8.0, cx))
            }
        };
        let now_cell = if lane.idle() {
            let id = lane.fox.map(|fox| fox.id.clone());
            div().flex_basis(px(0.0)).flex_grow(1.0).min_w_0().overflow_hidden().child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_dashed()
                    .border_color(hex(0x3a3a3d))
                    .child(icon(MINUS).size(px(12.0)).text_color(theme.muted_foreground))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).text_color(theme.muted_foreground).child(t!("tasks.idle_nothing")))
                    .child(probed(
                        format!("tasks-assign-{}", lane.key),
                        crate::shell::pages::onboarding::chalk_button(
                            SharedString::from(format!("tasks-assign-{}", lane.key)),
                            t!("tasks.assign"),
                            cx.listener(move |this, _, window, cx| this.new_task_for(id.clone(), window, cx)),
                        ),
                    )),
            )
        } else {
            column("now", &lane.now, &t!("tasks.nothing_now"), cx)
        };
        let edge = if lane.busiest {
            Some(brand::fox_orange())
        } else if lane.idle() {
            Some(hex(0x55545a))
        } else {
            None
        };
        probed(
            format!("tasks-{}", lane.key),
            div()
                .relative()
                .w_full()
                .flex()
                .items_start()
                .gap(px(14.0))
                .px(px(PAGE_X))
                .py(px(12.0))
                .border_b_1()
                .border_color(hex(0x232326))
                .when_some(edge, |this, edge| this.child(div().absolute().left_0().top_0().bottom_0().w(px(3.0)).bg(edge)))
                .child(who)
                .child(now_cell)
                .child(column("next", &lane.next, &t!("tasks.nothing_queued"), cx))
                .child(column("waiting", &lane.waiting, &t!("tasks.nothing_blocked"), cx)),
        )
    }

    /// A company with no tasks: write the first one, or ask the lead to plan in #general.
    fn tasks_empty(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hired: Vec<&FoxView> = company.profiles.iter().filter(|fox| !fox.pending).collect();
        let names: Vec<String> = {
            let mut names: Vec<String> = hired.iter().map(|fox| fox.name.clone()).collect();
            names.sort();
            names
        };
        let lede = match names.len() {
            0 => t!("tasks.lede").into_owned(),
            1 => t!("tasks.lede_one", name = names[0]).into_owned(),
            _ => t!("tasks.lede_many", names = and_list(&names)).into_owned(),
        };
        let box_frame = || div().p(px(14.0)).rounded(px(12.0)).border_1().border_color(hex(0x2a2a2d)).bg(hex(0x121214));
        let project = self.tk.new_project.as_ref().and_then(|id| company.projects.iter().find(|project| &project.id == id));
        let bot = self.tk.new_bot.as_ref().and_then(|id| company.profile(id)).or_else(|| default_bot(company));
        let project_menu = project_picker(
            "tasks-new-project",
            self.tk.menu == Some(Menu::NewProject),
            company,
            project.map(|project| project.id.as_str()),
            |this, open, _| this.tk.menu = open.then_some(Menu::NewProject),
            std::rc::Rc::new(|this: &mut Shell, id: Option<String>, _: &mut Context<Shell>| {
                this.tk.new_project = id;
                this.tk.menu = None;
            }),
            theme,
            cx,
        );
        let bot_menu = bot_picker(
            "tasks-new-bot",
            self.tk.menu == Some(Menu::NewBot),
            company,
            bot,
            false,
            |this, open, _| this.tk.menu = open.then_some(Menu::NewBot),
            std::rc::Rc::new(|this: &mut Shell, id: Option<String>, _: &mut Context<Shell>| {
                this.tk.new_bot = id;
                this.tk.menu = None;
            }),
            theme,
            cx,
        );
        let orange_button = |id: &'static str, label: SharedString, keys: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(13.0))
                .h(px(32.0))
                .rounded(px(9.0))
                .bg(brand::fox_orange())
                .text_color(hex(0x160c04))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|this| this.opacity(0.9))
                .child(label)
                .child(div().px(px(5.0)).rounded(px(4.0)).border_1().border_color(hex(0x160c04).opacity(0.3)).text_size(px(11.0)).opacity(0.75).child(keys))
        };
        let write = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(t!("tasks.write_one")))
            .child(div().text_size(px(13.0)).text_color(theme.muted_foreground).child(t!("tasks.write_one_sub")))
            .child(
                box_frame()
                    .mt(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .id("tasks-new-title-box")
                            .text_size(px(14.0))
                            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                                if event.keystroke.key == "enter" && !this.tk.new_title.read(cx).is_composing() {
                                    cx.stop_propagation();
                                    this.tasks_create_first(window, cx);
                                }
                            }))
                            .child(crate::shell::templates::companies::probed_wide("tasks-new-title", div().w_full().child(self.tk.new_title.clone()))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(project_menu)
                            .child(bot_menu)
                            .child(div().flex_1())
                            .child(probed(
                                "tasks-new-create",
                                orange_button("tasks-new-create", t!("forms.create").into(), "⌘↵").when(self.tk.busy, |this| this.opacity(0.6)).on_click(cx.listener(|this, _, window, cx| this.tasks_create_first(window, cx))),
                            )),
                    ),
            );
        let lead = company.lead(None);
        let channel = plan_channel(company);
        let text = self.tk.plan.read(cx).text().to_string();
        let answers = channel.and_then(|channel| plan_answers(company, channel, &text));
        let where_line = match (channel, answers) {
            (Some(channel), Some(answers)) => format!("# {} · {answers}", channel.name),
            (Some(channel), None) => format!("# {}", channel.name),
            (None, _) => t!("tasks.no_channel").into_owned(),
        };
        let ask = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(match lead {
                Some(lead) => t!("tasks.ask_plan", name = lead.name).into_owned(),
                None => t!("tasks.ask_bots_plan").into_owned(),
            }))
            .child(div().text_size(px(13.0)).text_color(theme.muted_foreground).child(match lead {
                Some(lead) => t!("tasks.splits", name = lead.name).into_owned(),
                None => t!("tasks.they_split").into_owned(),
            }))
            .child(
                box_frame()
                    .mt(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("tasks-plan-box")
                            .text_size(px(14.0))
                            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                                let keys = &event.keystroke;
                                if keys.key == "enter" && !keys.modifiers.shift && !this.tk.plan.read(cx).is_composing() {
                                    cx.stop_propagation();
                                    this.tasks_send_plan(cx);
                                }
                            }))
                            .child(crate::shell::templates::companies::probed_wide("tasks-plan", div().w_full().min_h(px(44.0)).child(self.tk.plan.clone()))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_1().min_w_0().child(probed("tasks-plan-who", div().min_w_0().truncate().text_size(px(12.5)).text_color(theme.muted_foreground).child(where_line))))
                            .when(channel.is_some(), |this| {
                                this.child(probed(
                                    "tasks-plan-send",
                                    orange_button("tasks-plan-send", t!("co.send").into(), "↵").on_click(cx.listener(|this, _, _, cx| this.tasks_send_plan(cx))),
                                ))
                            }),
                    ),
            );
        let has_repo = company.code_projects().next().is_some();
        let strip = (!has_repo).then(|| {
            let faces: Vec<AnyElement> = hired.iter().take(3).map(|fox| div().ml(px(-5.0)).child(fox_badge(&fox.name, fox.portrait.as_ref(), 20.0)).into_any_element()).collect();
            box_frame()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(div().flex().pl(px(5.0)).children(faces))
                .child(div().flex_1().text_size(px(13.5)).text_color(theme.muted_foreground).child(t!("tasks.needs_repo")))
                .child(probed(
                    "tasks-add-project",
                    div()
                        .id("tasks-add-project")
                        .px(px(11.0))
                        .py(px(5.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(hex(0x303032))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|this| this.bg(hex(0x1c1c1f)))
                        .child(t!("tasks.add_project"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_new_project(window, cx))),
                ))
        });
        crate::ui::scroll_area::ScrollArea::new("tasks-empty-scroll")
            .flex_1()
            .min_h_0()
            .child(
                div().flex().justify_center().px_8().py(px(80.0)).child(
                    div()
                        .w_full()
                        .max_w(px(760.0))
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .child(
                            div()
                                .size(px(46.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(10.0))
                                .border_1()
                                .border_dashed()
                                .border_color(hex(0x55545a))
                                .child(icon(SQUARE_CHECK).size(px(18.0)).text_color(theme.foreground)),
                        )
                        .child(div().text_size(px(24.0)).font_weight(FontWeight::SEMIBOLD).child(t!("tasks.no_tasks")))
                        .child(div().text_size(px(15.5)).line_height(px(24.0)).text_color(hex(0xe2e1e4)).child(lede))
                        .child(div().mt(px(16.0)).flex().items_start().gap(px(16.0)).child(write).child(ask))
                        .children(strip.map(|strip| strip.mt(px(12.0)))),
                ),
            )
            .into_any_element()
    }
}

/// The task panel's width beside a chat: the workflow draft's there.
const CHAT_PANEL_W: f32 = 400.0;

/// A panel at the right of a DM or channel, framed as the workflow draft is there: a bar with
/// its name and Close, then `body`, on the panel colour. `id` names it and its Close
/// (`{id}-close`) for tests and screenshots.
pub(in crate::shell) fn chat_panel(
    id: &'static str,
    name: String,
    close: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    body: AnyElement,
    theme: &Theme,
) -> AnyElement {
    let close_id = format!("{id}-close");
    let bar = div()
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .px_4()
        .py_3()
        .border_b_1()
        .border_color(theme.border)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
        .child(probed(close_id.clone(), Button::new(SharedString::from(close_id), t!("dm.close").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(close)));
    probed(
        id,
        div().id(id).flex_none().w(px(CHAT_PANEL_W)).h_full().flex().flex_col().border_l_1().border_color(theme.border).bg(brand::panel()).child(bar).child(body),
    )
}

/// What a project or bot picker does with a pick (a project id; a bot id, `None` for you).
pub(in crate::shell) type Pick = std::rc::Rc<dyn Fn(&mut Shell, Option<String>, &mut Context<Shell>)>;

/// The project pill of a task form: the project picked and a menu of the company's projects.
/// `id` names the menu and its trigger (`{id}`); `open` and `on_open` keep the menu's state.
#[allow(clippy::too_many_arguments)]
pub(in crate::shell) fn project_picker(
    id: &'static str,
    open: bool,
    company: &CompanyView,
    picked: Option<&str>,
    on_open: impl Fn(&mut Shell, bool, &mut Context<Shell>) + 'static,
    pick: Pick,
    theme: &Theme,
    cx: &mut Context<Shell>,
) -> DropdownMenu {
    let project = picked.and_then(|id| company.projects.iter().find(|project| project.id == id));
    let mut menu = DropdownMenu::new(id, open)
        .side(Side::Bottom)
        .align(Align::Start)
        .width(px(200.0))
        .trigger(probed(
            id,
            pill(SharedString::from(format!("{id}-trigger")), false, theme)
                .py(px(4.0))
                .text_size(px(12.5))
                .child(icon(FOLDER).size(px(12.0)).text_color(theme.muted_foreground))
                .child(project.map_or(t!("tasks.no_project").into_owned(), |project| project.name.clone()))
                .child(icon(CHEVRON_DOWN).size(px(11.0)).text_color(theme.muted_foreground)),
        ))
        .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
            on_open(this, *open, cx);
            cx.notify();
        }));
    if company.projects.is_empty() {
        menu = menu.label(t!("tasks.no_projects"));
    }
    for each in company.projects.iter().filter(|project| !project.hidden) {
        let (id, pick) = (each.id.clone(), pick.clone());
        menu = menu.item(MenuItem::new(each.name.clone()).radio(project.is_some_and(|p| p.id == each.id)).on_select(cx.listener(move |this, _, _, cx| {
            pick(this, Some(id.clone()), cx);
            cx.notify();
        })));
    }
    menu
}

/// The bot pill of a task form: who gets it, and a menu of the hired bots (first You, when
/// `you` lets the task be yours). `None` picked shows You when `you`, else No bot.
#[allow(clippy::too_many_arguments)]
pub(in crate::shell) fn bot_picker(
    id: &'static str,
    open: bool,
    company: &CompanyView,
    picked: Option<&FoxView>,
    you: bool,
    on_open: impl Fn(&mut Shell, bool, &mut Context<Shell>) + 'static,
    pick: Pick,
    theme: &Theme,
    cx: &mut Context<Shell>,
) -> DropdownMenu {
    let none = if you { t!("common.you").into_owned() } else { t!("tasks.no_bot").into_owned() };
    let mut menu = DropdownMenu::new(id, open)
        .side(Side::Bottom)
        .align(Align::Start)
        .width(px(200.0))
        .trigger(probed(
            id,
            pill(SharedString::from(format!("{id}-trigger")), false, theme)
                .py(px(4.0))
                .text_size(px(12.5))
                .children(picked.map(|fox| fox_badge(&fox.name, fox.portrait.as_ref(), 14.0)))
                .when(picked.is_none() && you, |this| this.child(you_avatar(14.0, theme)))
                .child(picked.map_or(none, |fox| fox.name.clone()))
                .child(icon(CHEVRON_DOWN).size(px(11.0)).text_color(theme.muted_foreground)),
        ))
        .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
            on_open(this, *open, cx);
            cx.notify();
        }));
    if you {
        let pick = pick.clone();
        menu = menu.item(MenuItem::new(t!("common.you").into_owned()).radio(picked.is_none()).on_select(cx.listener(move |this, _, _, cx| {
            pick(this, None, cx);
            cx.notify();
        })));
    }
    for fox in company.profiles.iter().filter(|fox| !fox.pending && fox.blocked.is_none()) {
        let (id, pick) = (fox.id.clone(), pick.clone());
        menu = menu.item(MenuItem::new(fox.name.clone()).radio(picked.is_some_and(|b| b.id == fox.id)).on_select(cx.listener(move |this, _, _, cx| {
            pick(this, Some(id.clone()), cx);
            cx.notify();
        })));
    }
    menu
}

/// A task status's shape, as the list's groups draw it.
pub(in crate::shell) fn status_glyph(status: TaskStatus) -> Glyph {
    match status {
        TaskStatus::Todo => Glyph::Queued,
        TaskStatus::Doing => Glyph::Working,
        TaskStatus::Review => Glyph::Review,
        TaskStatus::Done => Glyph::Done,
        TaskStatus::Discarded => Glyph::Stopped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{ProjectView, WorktreeRow};

    const NOW: u64 = 1_800_000_000;

    fn at(minutes: u64) -> String {
        loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(NOW - minutes * 60))
    }

    fn project(id: &str) -> ProjectView {
        ProjectView {
            id: id.into(),
            name: id.into(),
            path: PathBuf::from(format!("/p/{id}")),
            repo: None,
            external: None,
            hidden: false,
            icon: None,
            detached: None,
            hooks_off: false,
            editor: None,
            land_on_main: None,
            lead: None,
        }
    }

    struct T {
        project: usize,
        id: &'static str,
        status: TaskStatus,
        fox: Option<&'static str>,
        minutes: u64,
        goal: Option<u32>,
        deps: &'static [&'static str],
        labels: &'static [&'static str],
        archived: bool,
        asks_you: bool,
    }

    fn t(project: usize, id: &'static str, status: TaskStatus, fox: Option<&'static str>, minutes: u64) -> T {
        T { project, id, status, fox, minutes, goal: None, deps: &[], labels: &[], archived: false, asks_you: false }
    }

    fn row(n: usize, spec: &T) -> WorktreeRow {
        WorktreeRow {
            project: spec.project,
            kind: loomfox_core::WorktreeKind::NotGit,
            fox: spec.fox.map(str::to_string),
            label: String::new(),
            path: PathBuf::from(format!("/p/{}/{n}", spec.project)),
            exists: true,
            task: Some(TaskRow {
                key: n.to_string(),
                n: Some(n as u32),
                id: Some(spec.id.into()),
                goal: spec.goal,
                parent: None,
                deps: spec.deps.iter().map(|dep| dep.to_string()).collect(),
                blocked: spec.asks_you.then(|| loomfox_core::task::Blocked { by: "you".into(), reason: "two issues tie".into() }),
                title: format!("Task {}", spec.id),
                body: String::new(),
                status: spec.status,
                agent: None,
                base: None,
                branch: None,
                ahead: None,
                legacy: false,
                updated: at(spec.minutes),
                pr: None,
                merges_on_github: false,
                merged: None,
                archived: spec.archived,
                labels: spec.labels.iter().map(|label| label.to_string()).collect(),
            }),
        }
    }

    /// The boards' company: Reed (the CEO, idle), Mira, Nadia and Theo; contribution and forge;
    /// OPN and FRG tasks as the boards have them.
    fn company() -> CompanyView {
        use TaskStatus::*;
        let bot = |id: &str, name: &str, role: &str, reports_to: &str| FoxView {
            id: id.into(),
            name: name.into(),
            role: Some(role.into()),
            reports_to: reports_to.into(),
            ..Default::default()
        };
        let specs = vec![
            T { goal: Some(1), labels: &["research"], ..t(0, "OPN-3", Doing, Some("mira"), 0) },
            T { goal: Some(1), labels: &["bug"], asks_you: true, ..t(0, "OPN-1", Doing, Some("theo"), 5) },
            T { goal: Some(2), labels: &["docs"], ..t(1, "FRG-2", Doing, Some("nadia"), 1) },
            T { goal: Some(1), ..t(0, "OPN-2", Review, Some("theo"), 25) },
            T { goal: Some(2), ..t(1, "FRG-1", Review, Some("mira"), 120) },
            T { goal: Some(1), deps: &["OPN-1"], labels: &["pr"], ..t(0, "OPN-6", Todo, Some("theo"), 40) },
            T { goal: Some(1), ..t(0, "OPN-10", Todo, Some("theo"), 60) },
            T { goal: Some(2), deps: &["FRG-2"], ..t(1, "FRG-4", Todo, Some("theo"), 61) },
            T { goal: Some(1), ..t(0, "OPN-7", Todo, Some("nadia"), 120) },
            T { goal: Some(2), labels: &["docs"], ..t(1, "FRG-5", Todo, None, 180) },
            t(0, "OPN-4", Done, Some("mira"), 300),
            t(0, "OPN-5", Done, Some("theo"), 900),
            t(1, "FRG-0", Done, Some("reed"), 2000),
            t(0, "OPN-8", Done, Some("nadia"), 60 * 24 * 10),
            T { archived: true, ..t(0, "OPN-9", Done, Some("mira"), 60 * 24 * 12) },
        ];
        let goal = |n: u32, title: &str| loomfox_core::goal::Goal {
            n,
            title: title.into(),
            done: false,
            created: String::new(),
            body: String::new(),
            file: PathBuf::new(),
        };
        let mut company = CompanyView {
            profiles: vec![
                bot("reed", "Reed", "CEO", GOD),
                bot("mira", "Mira", "Researcher", "reed"),
                bot("nadia", "Nadia", "PR Reviewer", "reed"),
                bot("theo", "Theo", "Contribution Engineer", "reed"),
            ],
            projects: vec![project("contribution"), project("forge")],
            folder_rows: specs.iter().enumerate().map(|(n, spec)| row(n + 1, spec)).collect(),
            cancelled_rows: vec![row(99, &t(0, "OPN-11", Discarded, Some("theo"), 400))],
            ..CompanyView::default()
        };
        company.home.goals = vec![goal(1, "3 merged PRs by Dec 31"), goal(2, "forge v0.1")];
        company
    }

    fn ids(items: &[&Item]) -> Vec<String> {
        items.iter().map(|item| item.label()).collect()
    }

    /// By status the board has To do, Doing, Review and Done in that order, newest first in
    /// each; the list puts Doing first. Archived and cancelled tasks are out until asked for.
    #[test]
    fn tasks_group_by_status_newest_first() {
        let company = company();
        let all = items(&company, NOW);
        let shown: Vec<&Item> = all.iter().filter(|item| admits(&TasksOptions::default(), item, "")).collect();
        let board = groups(&company, &shown, TasksGroup::Status, false);
        let titles: Vec<&str> = board.iter().map(|group| group.title.as_str()).collect();
        assert_eq!(titles, ["To do", "Doing", "Review", "Done"]);
        assert_eq!(ids(&board[0].items), ["OPN-6", "OPN-10", "FRG-4", "OPN-7", "FRG-5"]);
        assert_eq!(ids(&board[1].items), ["OPN-3", "FRG-2", "OPN-1"]);
        assert_eq!(board[3].items.len(), 4, "the archived Done task is hidden");
        let list = groups(&company, &shown, TasksGroup::Status, true);
        assert_eq!(list[0].title, "Doing");
        let every = TasksOptions { show_hidden: true, ..TasksOptions::default() };
        let shown: Vec<&Item> = all.iter().filter(|item| admits(&every, item, "")).collect();
        let board = groups(&company, &shown, TasksGroup::Status, false);
        assert_eq!(board.last().map(|group| group.title.as_str()), Some("Cancelled"));
        assert_eq!(board[3].items.len(), 5);
    }

    /// By bot: a group per hired bot in the company's order, then You with the tasks given to
    /// no bot. By project and goal: only groups with tasks.
    #[test]
    fn tasks_group_by_bot_project_and_goal() {
        let company = company();
        let all = items(&company, NOW);
        let shown: Vec<&Item> = all.iter().filter(|item| item.open()).collect();
        let bots = groups(&company, &shown, TasksGroup::Bot, true);
        let titles: Vec<&str> = bots.iter().map(|group| group.title.as_str()).collect();
        assert_eq!(titles, ["Reed", "Mira", "Nadia", "Theo", "You"]);
        assert_eq!(bots[3].items.len(), 5);
        assert_eq!(ids(&bots[4].items), ["FRG-5"]);
        let projects = groups(&company, &shown, TasksGroup::Project, true);
        assert_eq!(projects.iter().map(|group| (group.title.as_str(), group.items.len())).collect::<Vec<_>>(), [("contribution", 6), ("forge", 4)]);
        let goals = groups(&company, &shown, TasksGroup::Goal, true);
        assert_eq!(goals.iter().map(|group| group.title.as_str()).collect::<Vec<_>>(), ["3 merged PRs by Dec 31", "forge v0.1"]);
    }

    /// The top bar: open, working (a session running that doesn't ask), needing you, and done
    /// this week (changed in the last seven days; older and archived ones don't count).
    #[test]
    fn the_counts_and_done_this_week() {
        let company = company();
        let mut all = items(&company, NOW);
        for item in all.iter_mut().filter(|item| matches!(item.label().as_str(), "OPN-3" | "FRG-2")) {
            item.working = true;
        }
        let counts = counts(&all, NOW);
        assert_eq!(counts, Counts { open: 10, working: 2, needs_you: 1, done_week: 3, done: 4 });
    }

    /// Up next is To do with nothing it waits on; Waiting on others is To do behind tasks not
    /// done. Theo is loaded, and answering OPN-1 unblocks one more; Nadia's FRG-2 holds Theo's
    /// FRG-4 up; Reed, free, can take Theo's oldest next task and, as the lead, plan.
    #[test]
    fn lanes_split_up_next_from_waiting_and_say_who_is_loaded_or_idle() {
        let company = company();
        let all = items(&company, NOW);
        let shown: Vec<&Item> = all.iter().collect();
        let lanes = lanes(&company, &shown, &all);
        let theo = lanes.iter().find(|lane| lane.key == "lane-theo").unwrap();
        assert_eq!(ids(&theo.now), ["OPN-1", "OPN-2"]);
        assert_eq!(ids(&theo.next), ["OPN-10"]);
        assert_eq!(ids(&theo.waiting), ["OPN-6", "FRG-4"]);
        assert_eq!(theo.open, 5);
        assert!(theo.busiest);
        assert_eq!(theo.note.as_deref(), Some("Most open work on the team. Answer OPN-1 to unblock 1 more."));
        let nadia = lanes.iter().find(|lane| lane.key == "lane-nadia").unwrap();
        assert_eq!(nadia.note.as_deref(), Some("Theo\u{2019}s FRG-4 waits on FRG-2."));
        let reed = lanes.iter().find(|lane| lane.key == "lane-reed").unwrap();
        assert!(reed.idle());
        assert_eq!(reed.note.as_deref(), Some("Free. Reed can take OPN-10 or plan next week."));
        let you = lanes.last().unwrap();
        assert!(you.fox.is_none());
        assert_eq!(ids(&you.next), ["FRG-5"]);
        assert_eq!(dependents(&all, "OPN-1"), 1);
    }

    /// Each filter narrows, an empty one lets all through, the search matches title and id,
    /// and archived and cancelled tasks only come with the toggle.
    #[test]
    fn filters_narrow_and_hide_archived_and_cancelled() {
        let company = company();
        let all = items(&company, NOW);
        let shown = |options: &TasksOptions, query: &str| -> Vec<String> {
            all.iter().filter(|item| admits(options, item, query)).map(|item| item.label()).collect()
        };
        let none = TasksOptions::default();
        assert_eq!(shown(&none, "").len(), 14);
        assert!(!shown(&none, "").contains(&"OPN-11".to_string()));
        let forge = TasksOptions { projects: vec!["forge".into()], ..TasksOptions::default() };
        assert_eq!(shown(&forge, ""), ["FRG-2", "FRG-1", "FRG-4", "FRG-5", "FRG-0"]);
        let nadia = TasksOptions { bots: vec!["nadia".into()], ..TasksOptions::default() };
        assert_eq!(shown(&nadia, ""), ["FRG-2", "OPN-7", "OPN-8"]);
        let mine = TasksOptions { mine: true, ..TasksOptions::default() };
        assert_eq!(shown(&mine, ""), ["FRG-5"]);
        let needs = TasksOptions { needs_you: true, ..TasksOptions::default() };
        assert_eq!(shown(&needs, ""), ["OPN-1"]);
        let docs = TasksOptions { labels: vec!["docs".into()], ..TasksOptions::default() };
        assert_eq!(shown(&docs, ""), ["FRG-2", "FRG-5"]);
        let goal = TasksOptions { goals: vec![2], ..TasksOptions::default() };
        assert_eq!(shown(&goal, "").len(), 4);
        assert_eq!(shown(&none, "frg-4"), ["FRG-4"]);
        let every = TasksOptions { show_hidden: true, ..TasksOptions::default() };
        let hidden = shown(&every, "");
        assert!(hidden.contains(&"OPN-11".to_string()) && hidden.contains(&"OPN-9".to_string()));
    }

    /// J/K walk the rows and hold at the ends; X picks and lets go; ⇧-click picks the range
    /// from the last pick, both ends included; rows gone drop out.
    #[test]
    fn keys_move_the_focus_and_pick_rows() {
        let order: Vec<String> = ["a", "b", "c", "d", "e"].iter().map(|uid| uid.to_string()).collect();
        let mut sel = Selection::default();
        sel.step(&order, true);
        assert_eq!(sel.focus.as_deref(), Some("a"));
        sel.step(&order, false);
        assert_eq!(sel.focus.as_deref(), Some("a"), "K holds at the top");
        sel.step(&order, true);
        sel.toggle("b");
        assert_eq!(sel.picked, ["b"]);
        sel.extend(&order, "d");
        assert_eq!(sel.picked, ["b", "c", "d"]);
        sel.toggle("c");
        assert_eq!(sel.picked, ["b", "d"]);
        let mut fresh = Selection::default();
        fresh.step(&order, false);
        assert_eq!(fresh.focus.as_deref(), Some("e"), "K from nothing lands on the last row");
        sel.retain(&order[..2]);
        assert_eq!(sel.picked, ["b"]);
        sel.clear();
        assert!(sel.picked.is_empty());
    }

    /// Delete (the key, or the bulk bar) acts on the picked rows still shown, else the focused
    /// row, else nothing.
    #[test]
    fn delete_acts_on_the_picked_rows_else_the_focused_one() {
        let order: Vec<String> = ["booking/1", "booking/2", "site/3"].map(String::from).to_vec();
        let mut sel = Selection { focus: Some("site/3".into()), ..Selection::default() };
        assert_eq!(delete_targets(&sel, &order), vec![("site".to_string(), "3".to_string())]);
        sel.picked = vec!["booking/2".into(), "booking/9".into(), "booking/1".into()];
        assert_eq!(delete_targets(&sel, &order), vec![("booking".to_string(), "2".to_string()), ("booking".to_string(), "1".to_string())]);
        assert!(delete_targets(&Selection { focus: Some("gone/1".into()), ..Selection::default() }, &order).is_empty());
        assert!(delete_targets(&Selection::default(), &order).is_empty());
    }

    /// The bulk bar writes through the core setters: Reassign, Status and Archive change the
    /// task files.
    #[test]
    fn bulk_actions_write_through_the_setters() {
        use loomfox_core::task::{self, NewTask};
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("loomfox/globes/demo/companies/oc/projects/contribution");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("project.toml"), "name = \"contribution\"\nkind = \"folder\"\n").unwrap();
        let project = loomfox_core::Project::open(folder.clone());
        let one = task::create(&project, &NewTask { title: "One".into(), ..NewTask::default() }).unwrap();
        let two = task::create(&project, &NewTask { title: "Two".into(), ..NewTask::default() }).unwrap();
        let targets = vec![(folder.clone(), one.key.clone()), (folder.clone(), two.key.clone())];
        let foxes = vec!["theo".to_string()];
        assert!(apply_bulk(&targets, &foxes, &Bulk::Assign(Some("theo".into()))).is_empty());
        assert!(apply_bulk(&targets, &foxes, &Bulk::Status(TaskStatus::Review)).is_empty());
        let after = task::get(&project, &foxes, &one.key).unwrap();
        assert_eq!((after.fox.as_deref(), after.status), (Some("theo"), TaskStatus::Review));
        assert!(apply_bulk(&targets[1..], &foxes, &Bulk::Assign(None)).is_empty());
        assert_eq!(task::get(&project, &foxes, &two.key).unwrap().fox, None);
        assert!(apply_bulk(&targets, &foxes, &Bulk::Archive).is_empty());
        assert!(task::get(&project, &foxes, &two.key).unwrap().archived);
        let gone = vec![(folder, "99".to_string())];
        assert_eq!(apply_bulk(&gone, &foxes, &Bulk::Status(TaskStatus::Done)).len(), 1);
    }

    /// The plan box names who answers: every hired bot when untagged in #general (a channel
    /// with no members), the one tagged otherwise, and never a line saying nobody does.
    #[test]
    fn the_plan_box_names_every_bot_when_untagged() {
        use loomfox_core::channel::Channel;
        let company = company();
        let general = Channel { name: "general".into(), ..Channel::default() };
        assert_eq!(plan_answers(&company, &general, "plan our first week").as_deref(), Some("Reed, Mira, Nadia and Theo answer"));
        assert_eq!(plan_answers(&company, &general, "@Reed plan our first week").as_deref(), Some("Reed answers"));
        let with = CompanyView { channels: vec![Channel { name: "contribution".into(), ..Channel::default() }, Channel { name: "general".into(), ..Channel::default() }], ..CompanyView::default() };
        assert_eq!(plan_channel(&with).map(|channel| channel.name.as_str()), Some("general"));
    }

    /// A company with one project and three tasks (OPN-1, 2, 3, all To do), for the drag tests.
    fn drag_root() -> (tempfile::TempDir, PathBuf, PathBuf, loomfox_core::Project) {
        use loomfox_core::task::{self, NewTask};
        let dir = tempfile::tempdir().unwrap();
        loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let root = dir.path().join("loomfox");
        let co = root.join("globes/demo/companies/opn");
        let folder = co.join("projects/forge");
        let write = |path: PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n");
        write(co.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n");
        write(folder.join("project.toml"), "name = \"forge\"\nkind = \"folder\"\n");
        let project = loomfox_core::Project::open(folder);
        for title in ["Booking form", "Refund FAQ", "Spring post"] {
            task::create(&project, &NewTask { title: title.into(), ..NewTask::default() }).unwrap();
        }
        (dir, root, co, project)
    }

    /// The last status move logged for `id`: who, and the verb.
    fn last_move(co: &std::path::Path, id: &str) -> (String, String) {
        let events = loomfox_core::activity::recent(co, 50);
        let event = events.iter().rev().find(|event| event.task.as_deref() == Some(id)).or_else(|| events.iter().find(|event| event.task.as_deref() == Some(id))).expect("a move logged");
        (event.by.clone(), event.verb.clone())
    }

    /// A drop writes what the task page's status picker writes: the same status, logged with the
    /// same verb, as yours.
    #[test]
    fn a_drop_moves_the_task_as_the_status_picker_does() {
        use loomfox_core::task;
        let (_dir, _root, co, project) = drag_root();
        let (one, two) = (task::get(&project, &[], "1").unwrap(), task::get(&project, &[], "2").unwrap());
        let dropped = drop_move(&project, &[], &one.key, TaskStatus::Todo, TaskStatus::Review).expect("a move").unwrap();
        let picked = crate::shell::pages::task_page::move_to(&project, &two, TaskStatus::Review).unwrap();
        assert_eq!((dropped.status, picked.status), (TaskStatus::Review, TaskStatus::Review));
        assert_eq!(task::get(&project, &[], "1").unwrap().status, TaskStatus::Review);
        let (dropped_by, picked_by) = (last_move(&co, "OPN-1"), last_move(&co, "OPN-2"));
        assert_eq!(dropped_by, picked_by);
        assert_eq!(dropped_by.0, GOD);
    }

    /// A card dropped on its own column, or on Cancelled (the picker doesn't offer it), writes
    /// nothing: not even its time.
    #[test]
    fn a_drop_that_moves_nothing_writes_nothing() {
        use loomfox_core::task;
        let (_dir, _root, _co, project) = drag_root();
        let one = task::get(&project, &[], "1").unwrap();
        let before = std::fs::read(one.file.as_ref().unwrap()).unwrap();
        assert!(drop_move(&project, &[], &one.key, TaskStatus::Todo, TaskStatus::Todo).is_none());
        assert!(drop_move(&project, &[], &one.key, TaskStatus::Todo, TaskStatus::Discarded).is_none());
        assert_eq!(std::fs::read(one.file.as_ref().unwrap()).unwrap(), before);
        assert!(!drop_moves(TaskStatus::Review, TaskStatus::Review));
        assert!(drop_moves(TaskStatus::Done, TaskStatus::Todo), "Done can go back, as the picker allows");
    }

    /// A drop the record refuses changes nothing and says what the picker would say.
    #[test]
    fn a_refused_drop_changes_nothing_and_says_why_as_the_picker_does() {
        use loomfox_core::task;
        use std::os::unix::fs::PermissionsExt;
        let (_dir, _root, _co, project) = drag_root();
        let one = task::get(&project, &[], "1").unwrap();
        let file = one.file.clone().unwrap();
        let folder = file.parent().unwrap().to_path_buf();
        let before = std::fs::read(&file).unwrap();
        // Its folder can't be written: the record can't be.
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        let dropped = drop_move(&project, &[], &one.key, TaskStatus::Todo, TaskStatus::Doing).expect("a move");
        let picked = crate::shell::pages::task_page::move_to(&project, &one, TaskStatus::Doing);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The same words, but for the name of the scratch file each write tried.
        let words = |error: String| error.split(" at path").next().unwrap_or_default().to_string();
        let error = dropped.expect_err("refused");
        assert!(error.contains("Permission denied"), "{error}");
        assert_eq!(Some(words(error)), picked.err().map(words));
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert_eq!(task::get(&project, &[], "1").unwrap().status, TaskStatus::Todo);
    }

    /// The app on the Tasks board.
    fn open_board(cx: &mut gpui::TestAppContext, root: PathBuf) -> (Entity<Shell>, &mut gpui::VisualTestContext) {
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        cx.simulate_resize(gpui::size(px(1440.0), px(900.0)));
        shell.update_in(cx, |shell, window, cx| {
            shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
            shell.go(crate::shell::templates::companies::Page::Tasks, cx);
        });
        cx.run_until_parked();
        (shell, cx)
    }

    /// Picks up `card`, takes it over `column` and, unless `escape` lets go first, drops it there.
    fn drag_card(cx: &mut gpui::VisualTestContext, card: &'static str, column: &'static str, escape: bool) {
        use gpui::{Modifiers, MouseButton};
        let from = cx.debug_bounds(card).unwrap_or_else(|| panic!("{card} is drawn")).center();
        let to = cx.debug_bounds(column).unwrap_or_else(|| panic!("{column} is drawn")).center();
        cx.simulate_mouse_move(from, None, Modifiers::none());
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        for n in 1..=8 {
            let t = n as f32 / 8.0;
            cx.simulate_mouse_move(gpui::point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t), Some(MouseButton::Left), Modifiers::none());
        }
        cx.run_until_parked();
        if escape {
            cx.simulate_keystrokes("escape");
        }
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }

    /// Dragged to Review, a card's task moves there as the status picker moves it.
    #[gpui::test]
    fn a_card_dragged_to_review_moves_its_task(cx: &mut gpui::TestAppContext) {
        let (_dir, root, co, project) = drag_root();
        let (shell, cx) = open_board(cx, root);
        drag_card(cx, "tasks-card-OPN-1", "tasks-col-status-review", false);
        assert_eq!(loomfox_core::task::get(&project, &[], "1").unwrap().status, TaskStatus::Review);
        assert_eq!(last_move(&co, "OPN-1").0, GOD);
        assert_eq!(shell.read_with(cx, |shell, _| shell.tk.error.clone()), None);
        // It shows in Review at once, before the read lands.
        let shown = shell.read_with(cx, |shell, _| {
            let company = shell.current_company().unwrap();
            let all = items_landed(company, 0, &shell.tk.landed);
            all.iter().find(|item| item.label() == "OPN-1").map(|item| item.task.status)
        });
        assert_eq!(shown, Some(TaskStatus::Review));
    }

    /// Esc lets go of a held card: dropped after that, it moves nothing.
    #[gpui::test]
    fn escape_lets_go_of_a_held_card(cx: &mut gpui::TestAppContext) {
        let (_dir, root, _co, project) = drag_root();
        let (shell, cx) = open_board(cx, root);
        let before = std::fs::read(loomfox_core::task::get(&project, &[], "2").unwrap().file.unwrap()).unwrap();
        drag_card(cx, "tasks-card-OPN-2", "tasks-col-status-doing", true);
        let after = loomfox_core::task::get(&project, &[], "2").unwrap();
        assert_eq!(after.status, TaskStatus::Todo);
        assert_eq!(std::fs::read(after.file.unwrap()).unwrap(), before);
        assert!(shell.read_with(cx, |shell, _| shell.tk.drag.is_none()));
    }

    /// Only the board by status takes drops: the list has no columns to drop on.
    #[gpui::test]
    fn the_list_has_no_drop_columns(cx: &mut gpui::TestAppContext) {
        let (_dir, root, _co, _project) = drag_root();
        let (shell, cx) = open_board(cx, root);
        assert!(cx.debug_bounds("tasks-col-status-review").is_some());
        shell.update(cx, |shell, cx| shell.set_tasks_options(|options| options.layout = TasksLayout::List, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("tasks-col-status-review").is_none());
    }

    /// A drop the record refuses shows what went wrong and leaves the task where it was.
    #[gpui::test]
    fn a_refused_drop_says_why_and_moves_nothing(cx: &mut gpui::TestAppContext) {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, root, _co, project) = drag_root();
        let folder = loomfox_core::task::get(&project, &[], "3").unwrap().file.unwrap().parent().unwrap().to_path_buf();
        let (shell, cx) = open_board(cx, root);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        drag_card(cx, "tasks-card-OPN-3", "tasks-col-status-done", false);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(loomfox_core::task::get(&project, &[], "3").unwrap().status, TaskStatus::Todo);
        let error = shell.read_with(cx, |shell, _| shell.tk.error.clone()).expect("why it didn't move");
        assert!(error.contains("Permission denied"), "{error}");
        assert!(shell.read_with(cx, |shell, _| shell.tk.landed.is_empty()));
        // It goes back to its place from where it was let go of, lifted.
        let (board, uid) = shell.read_with(cx, |shell, _| {
            let company = shell.current_company().unwrap();
            let uid = items(company, 0).iter().find(|item| item.label() == "OPN-3").unwrap().uid();
            (format!("tasks-{}-board-{:?}", company.path.display(), TasksGroup::Status), uid)
        });
        assert!(crate::shell::atoms::list_motion::board_lift(&board, &uid) > 0.0, "sliding back");
    }
}
