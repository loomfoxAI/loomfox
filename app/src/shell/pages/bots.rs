//! Companies › Bots: the whole team at a glance. A header with Org chart and Hire a bot, five
//! tiles (bots, working, needs you, idle and paused, this month's spend), filter chips by
//! status with a search and a grouping, then one row per bot: who it is, what it is doing now,
//! what it spent of its budget this month, when it was last active and its quick actions
//! (Message, Assign a task, ⋯). Under the table: the tasks no bot has yet (yours until one does), and the last 24
//! hours of the team's activity.

use gpui::{AnyElement, App, Context, Div, Entity, FontWeight, Hsla, SharedString, Window, div, prelude::*, px, rgb};
use loomfox_core::activity::Event;
use loomfox_core::fox::GOD;
use loomfox_core::task::TaskStatus;

use crate::data::{CompanyView, FoxView, TaskRow};
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::foxes::fox_badge;
use crate::shell::organisms::org_side::{Standing, standing, worker_runs};
use crate::shell::pages::onboarding::{chalk_button, probed};
use crate::shell::templates::companies::{Page, bot_working, budget_raise, error_line, limit_usd, page_scroll, quiet};
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_DOWN, ELLIPSIS, MESSAGE_SQUARE, PLUS, SEARCH, icon};
use crate::tokens::theme::Theme;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::{Align, Side};
use crate::ui::input::TextInput;

/// The table's fixed columns: This month, Last active and the actions.
const SPEND_W: f32 = 118.0;
const LAST_W: f32 = 120.0;
const ACTIONS_W: f32 = 104.0;
/// How far back the activity card reaches, and how many events it shows.
const DAY_SECS: u64 = 86_400;
const EVENTS_SHOWN: usize = 5;

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// The status chips over the table, each bot in exactly one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum BotFilter {
    #[default]
    All,
    Working,
    NeedsYou,
    Review,
    Idle,
    Paused,
}

impl BotFilter {
    pub(in crate::shell) const ALL: [Self; 6] = [Self::All, Self::Working, Self::NeedsYou, Self::Review, Self::Idle, Self::Paused];

    pub(in crate::shell) fn label(self) -> SharedString {
        match self {
            Self::All => t!("bots.filter_all").into(),
            Self::Working => Glyph::Working.label(),
            Self::NeedsYou => Glyph::NeedsYou.label(),
            Self::Review => Glyph::Review.label(),
            Self::Idle => Glyph::Idle.label(),
            Self::Paused => Glyph::Paused.label(),
        }
    }

    fn admits(self, bucket: BotFilter) -> bool {
        self == Self::All || self == bucket
    }
}

/// Which chip a bot's standing falls under: anything you have to act on (a question, a failed
/// or interrupted session, one gone quiet, a hire waiting, a broken reporting line) is Needs you;
/// a budget stop is Paused, with its own pill.
pub(in crate::shell) fn bucket(standing: Standing) -> BotFilter {
    match standing {
        Standing::Working | Standing::Monitoring => BotFilter::Working,
        Standing::NeedsYou
        | Standing::Interrupted
        | Standing::Failed
        | Standing::NoUpdate
        | Standing::Pending
        | Standing::NoManager => BotFilter::NeedsYou,
        Standing::Review => BotFilter::Review,
        Standing::Paused | Standing::OverBudget => BotFilter::Paused,
        Standing::Idle => BotFilter::Idle,
    }
}

/// How the table groups its rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum BotGroup {
    /// Under whoever each bot reports to: you first, then each manager's team.
    #[default]
    Team,
    /// Under its status chip.
    Status,
    None,
}

impl BotGroup {
    pub(in crate::shell) const ALL: [Self; 3] = [Self::Team, Self::Status, Self::None];

    pub(in crate::shell) fn label(self) -> SharedString {
        match self {
            Self::Team => t!("bots.group_team").into(),
            Self::Status => t!("bots.group_status").into(),
            Self::None => t!("bots.group_none").into(),
        }
    }
}

/// The Bots page's state.
pub(in crate::shell) struct BotsUi {
    pub search: Entity<TextInput>,
    pub filter: BotFilter,
    pub group: BotGroup,
    pub group_open: bool,
    /// The task (its folder) whose Assign menu is open, on Waiting for a bot.
    pub assign_open: Option<std::path::PathBuf>,
}

impl BotsUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            search: cx.new(|cx| TextInput::new(cx).placeholder(t!("bots.search").to_string()).bare()),
            filter: BotFilter::All,
            group: BotGroup::Team,
            group_open: false,
            assign_open: None,
        }
    }
}

/// "$22.10": spend, always to the cent.
pub(in crate::shell) fn money(usd: f64) -> String {
    // An empty sum is -0.0, which would print "$-0.00".
    format!("${:.2}", usd.max(0.0) + 0.0)
}

/// "$40", or "$40.50" for a limit that isn't whole dollars.
pub(in crate::shell) fn limit_money(usd: f64) -> String {
    let usd = usd.max(0.0) + 0.0;
    if (usd - usd.round()).abs() < 0.005 { format!("${usd:.0}") } else { format!("${usd:.2}") }
}

/// What spent of its limit fills the bar: 0 to 1, None with no limit.
pub(in crate::shell) fn spend_share(used: f64, limit: Option<f64>) -> Option<f32> {
    let limit = limit.filter(|limit| *limit > 0.0)?;
    Some((used / limit).clamp(0.0, 1.0) as f32)
}

/// "2026-12" → "Jan 1": the day a monthly budget starts over.
pub(in crate::shell) fn resets_on(month: &str) -> Option<String> {
    let m: usize = month.get(5..7)?.parse().ok()?;
    (1..=12).contains(&m).then(|| {
        let key = format!("time.month_{}", m % 12 + 1);
        t!("bots.resets_on", month = t!(&key)).into_owned()
    })
}

/// Whether a bot matches the search: its name, role or one of its skills, any case.
pub(in crate::shell) fn matches_query(fox: &FoxView, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let has = |text: &str| text.to_lowercase().contains(&query);
    has(&fox.name) || fox.role.as_deref().is_some_and(has) || fox.skills.iter().any(|(skill, _)| has(skill))
}

/// The bot has no role yet: others can't hand it work by role.
fn roleless(fox: &FoxView) -> bool {
    fox.role.as_deref().is_none_or(|role| role.trim().is_empty())
}

/// Whether an event is something the bot did: its own (never a budget line the app writes),
/// or its work on a task, whoever logged it. Being hired, assigned or paused isn't activity.
pub(in crate::shell) fn did(event: &Event, id: &str) -> bool {
    use loomfox_core::activity::verb;
    const WORK: [&str; 7] = [verb::STARTED, verb::REVIEW, verb::DONE, verb::ASKED, verb::STOPPED, verb::FAILED, verb::INTERRUPTED];
    let budget = matches!(event.verb.as_str(), verb::BUDGET_ALERT | verb::BUDGET_PAUSED);
    !budget && (event.by == id || (event.fox.as_deref() == Some(id) && WORK.contains(&event.verb.as_str())))
}

/// When the bot last did anything: its sessions' last reports and what it did ([`did`]).
pub(in crate::shell) fn last_seen(fox: &FoxView, company: &CompanyView) -> Option<u64> {
    let runs = company.home.runs.iter().filter(|run| run.fox.as_deref() == Some(fox.id.as_str())).map(|run| run.last.max(run.started));
    let events = company
        .home
        .activity
        .iter()
        .filter(|event| did(event, &fox.id))
        .filter_map(|event| loomfox_core::time::parse_rfc3339(&event.ts));
    runs.chain(events).filter(|at| *at > 0).max()
}

/// "now" within a minute, else "4m ago", "2d ago".
pub(in crate::shell) fn last_words(at: Option<u64>, now: u64) -> String {
    match at {
        None => "–".into(),
        Some(at) if now.saturating_sub(at) < 60 => t!("time.now").into_owned(),
        Some(at) => crate::i18n::ago(at, now),
    }
}

/// What a bot is on now, for its row: the task's short id, its title (or the question it asks),
/// and a few more words.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct NowLine {
    pub id: Option<String>,
    pub title: String,
    pub tail: Option<String>,
}

/// The bot's task's short id, by project folder and task key.
fn task_id(company: &CompanyView, project: &str, key: &str) -> Option<String> {
    company.task_rows().find_map(|row| {
        let task = row.task.as_ref()?;
        (company.projects.get(row.project)?.id == project && task.key == key).then(|| task.id.clone()).flatten()
    })
}

/// Its most pressing live session (its question, else how long it has been on it, or how many
/// sessions it has), else a task of its in review, else one in progress. None: no task.
pub(in crate::shell) fn now_line(fox: &FoxView, company: &CompanyView, now: u64) -> Option<NowLine> {
    let runs = worker_runs(fox, company);
    if let Some(run) = runs.first() {
        let id = run.task_key.as_deref().and_then(|key| task_id(company, &run.project, key));
        let asks = run.needs_you && run.detail.as_deref().is_some_and(|detail| !detail.trim().is_empty());
        let title = if asks {
            format!("\u{201c}{}\u{201d}", run.detail.as_deref().unwrap_or_default().trim())
        } else {
            run.task.clone().or_else(|| run.said().map(str::to_string)).unwrap_or_else(|| run.project.clone())
        };
        let tail = if asks {
            None
        } else if runs.len() > 1 {
            Some(t!("bots.n_sessions", n = runs.len()).into_owned())
        } else {
            Some(crate::i18n::age(now.saturating_sub(run.started)))
        };
        return Some(NowLine { id, title, tail });
    }
    let tasks: Vec<&TaskRow> = company
        .task_rows()
        .filter(|row| row.fox.as_deref() == Some(fox.id.as_str()))
        .filter_map(|row| row.task.as_ref())
        .filter(|task| !task.archived)
        .collect();
    if let Some(task) = tasks.iter().find(|task| task.status == TaskStatus::Review) {
        return Some(NowLine { id: task.id.clone(), title: task.title.clone(), tail: Some(t!("bots.ready_to_review").into_owned()) });
    }
    tasks
        .iter()
        .find(|task| task.status == TaskStatus::Doing)
        .map(|task| NowLine { id: task.id.clone(), title: task.title.clone(), tail: None })
}

/// To-do tasks nobody owns (in Companies mode a task with no bot is "Nobody yet"), with their
/// folders: what Waiting for a bot lists.
pub(in crate::shell) fn unowned(company: &CompanyView) -> Vec<(std::path::PathBuf, &TaskRow)> {
    company
        .task_rows()
        .filter(|row| row.fox.is_none())
        .filter_map(|row| {
            let task = row.task.as_ref()?;
            (task.status == TaskStatus::Todo && !task.archived).then(|| (row.path.clone(), task))
        })
        .collect()
}

/// The team's events from the last 24 hours, newest first: the ones about a bot.
pub(in crate::shell) fn recent_events(company: &CompanyView, now: u64) -> Vec<&Event> {
    company
        .home
        .activity
        .iter()
        .filter(|event| event.fox.is_some() || company.profile(&event.by).is_some())
        .filter(|event| loomfox_core::time::parse_rfc3339(&event.ts).is_some_and(|at| now.saturating_sub(at) < DAY_SECS))
        .take(EVENTS_SHOWN)
        .collect()
}

/// The rows' groups, in order: (key, the heading's words, its manager for a face, members).
pub(in crate::shell) fn groups<'a>(
    company: &'a CompanyView,
    shown: &[&'a FoxView],
    group: BotGroup,
) -> Vec<(String, String, Option<&'a FoxView>, Vec<&'a FoxView>)> {
    match group {
        BotGroup::None => vec![("all".into(), String::new(), None, shown.to_vec())],
        BotGroup::Status => BotFilter::ALL[1..]
            .iter()
            .map(|filter| {
                let members: Vec<&FoxView> =
                    shown.iter().copied().filter(|fox| bucket(standing(fox, company)) == *filter).collect();
                (format!("status-{filter:?}"), filter.label().to_string(), None, members)
            })
            .filter(|(.., members)| !members.is_empty())
            .collect(),
        BotGroup::Team => {
            let to_you = |fox: &&FoxView| fox.reports_to == GOD || fox.reports_to.is_empty();
            let mut out = vec![("you".to_string(), t!("bots.reports_to_you").into_owned(), None, shown.iter().copied().filter(to_you).collect::<Vec<_>>())];
            for manager in &company.profiles {
                let members: Vec<&FoxView> = shown.iter().copied().filter(|fox| fox.reports_to == manager.id).collect();
                out.push((format!("team-{}", manager.id), t!("bots.team_of", name = manager.name).into_owned(), Some(manager), members));
            }
            let loose: Vec<&FoxView> = shown
                .iter()
                .copied()
                .filter(|fox| !to_you(fox) && company.profile(&fox.reports_to).is_none())
                .collect();
            out.push(("loose".into(), t!("co.state_no_manager").into_owned(), None, loose));
            out.retain(|(.., members)| !members.is_empty());
            out
        },
    }
}

/// The pill's words: a budget stop reads "Paused · budget", as on the board.
fn pill_word(standing: Standing) -> SharedString {
    match standing {
        Standing::OverBudget => t!("bots.paused_budget").into(),
        other => other.label(),
    }
}

/// The status pill: its task-state shape (a spinner while working) and word, in its colour.
fn status_pill(standing: Standing, id: String, theme: &Theme, cx: &App) -> AnyElement {
    let color = match standing {
        Standing::Idle | Standing::Paused => theme.muted_foreground,
        other => other.color(theme),
    };
    let border = match standing {
        Standing::Idle | Standing::Paused => brand::idle().opacity(0.5),
        _ => color.opacity(0.5),
    };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .h(px(20.0))
        .rounded_full()
        .border_1()
        .border_color(border)
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .children(
            standing
                .glyph()
                .filter(|glyph| matches!(glyph, Glyph::Working | Glyph::Monitoring))
                .map(|glyph| crate::shell::glyph_mark(glyph, 10.0, id, theme, cx)),
        )
        .child(pill_word(standing))
        .into_any_element()
}

/// What a nudge's link does.
type NudgeAction = Box<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>)>;

/// A row action's name on hover.
struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .border_1()
            .border_color(hex(0x303032))
            .bg(hex(0x1c1c1f))
            .text_size(px(12.0))
            .text_color(brand::done())
            .child(self.0.clone())
    }
}

fn tip(text: SharedString) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

/// One of the five tiles: a number and what it counts.
fn tile(number: String, color: Hsla, label: AnyElement, theme: &Theme) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .px(px(14.0))
        .py(px(9.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme.border)
        .bg(hex(0x161618))
        .child(div().text_size(px(24.0)).line_height(px(26.0)).font_weight(FontWeight::SEMIBOLD).text_color(color).child(number))
        .child(div().flex().items_center().gap(px(6.0)).text_size(px(12.5)).text_color(theme.muted_foreground).child(label))
}

/// A square icon button on a row: Message, Assign a task.
fn row_icon(id: SharedString, glyph: &'static [u8], theme: &Theme) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(30.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.border)
        .text_color(theme.muted_foreground)
        .cursor_pointer()
        .hover(|this| this.bg(hex(0x232326)).text_color(theme.foreground))
        .child(icon(glyph).size(px(14.0)).text_color(theme.muted_foreground))
}

/// The header's and the toolbar's controls share one height: Org chart, Hire a bot, the
/// search field and Group.
const CONTROL_H: f32 = 32.0;

/// An outline pill: Org chart, Group, Assign.
fn ghost_pill(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, small: bool, theme: &Theme) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(if small { 10.0 } else { 12.0 }))
        .py(px(if small { 3.0 } else { 6.0 }))
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .text_size(px(if small { 12.0 } else { 13.0 }))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|this| this.bg(hex(0x1c1c1f)))
        .child(label.into())
}

impl Shell {
    pub(in crate::shell) fn bots_page(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().text_size(px(22.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::done()).child(t!("bots.title").to_string()))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(theme.muted_foreground)
                            .child(t!("bots.subtitle").to_string()),
                    ),
            )
            .child(div().flex_1())
            .child(probed(
                "bots-org",
                ghost_pill("bots-org", t!("co.org_chart").to_string(), false, theme).h(px(CONTROL_H)).on_click(cx.listener(|this, _, _, cx| this.go(Page::Org, cx))),
            ))
            // An empty team has Hire bot in its empty state instead.
            .when(!company.profiles.is_empty(), |this| this.child(probed(
                "bots-hire",
                chalk_button("bots-hire", "", cx.listener(|this, _, window, cx| this.open_hire(None, window, cx)))
                    .h(px(CONTROL_H))
                    .gap(px(6.0))
                    .child(icon(PLUS).size(px(14.0)).text_color(hex(0x0b0b0c)))
                    .child(t!("bots.hire").to_string()),
            )));

        let mut page = div()
            .flex()
            .flex_col()
            .gap_4()
            .max_w(px(1160.0))
            .child(header)
            .when_some(self.co.error.clone(), |this, error| this.child(error_line(error, theme)));

        // No bots: the guided empty state, Hire a bot in it.
        if company.profiles.is_empty() {
            return page_scroll(
                "bots-scroll",
                page.child(self.hire_line("workers", &t!("bots.none_yet"), &t!("bots.none_yet_line"), theme, cx)),
            );
        }

        let standings: Vec<(&FoxView, Standing)> = company.profiles.iter().map(|fox| (fox, standing(fox, company))).collect();
        let count = |filter: BotFilter| standings.iter().filter(|(_, s)| filter.admits(bucket(*s))).count();
        let hired = company.profiles.iter().filter(|fox| !fox.pending).count();
        let working = company.profiles.iter().filter(|fox| bot_working(fox, company, now)).count();
        let budget = company.home.budget.map(|budget| budget.monthly_usd);
        let spend_label = match budget {
            Some(budget) => t!("bots.spent_of", limit = limit_money(budget)).into_owned(),
            None => t!("bots.spent").into_owned(),
        };
        let tiles = div()
            .flex()
            .gap_3()
            .child(tile(hired.to_string(), brand::done(), div().child(if hired == 1 { t!("bots.tile_bots_one") } else { t!("bots.tile_bots_other") }.to_string()).into_any_element(), theme))
            .child(tile(
                working.to_string(),
                brand::working(),
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(working > 0, |this| this.child(crate::shell::glyph_mark(Glyph::Working, 10.0, "bots-tile-working", theme, cx)))
                    .child(t!("bots.tile_working").to_string())
                    .into_any_element(),
                theme,
            ))
            .child(tile(count(BotFilter::NeedsYou).to_string(), brand::fox_orange(), div().child(t!("bots.tile_needs_you").to_string()).into_any_element(), theme))
            .child(tile(
                count(BotFilter::Idle).to_string(),
                brand::done(),
                div().child(t!("bots.tile_idle", n = count(BotFilter::Paused)).to_string()).into_any_element(),
                theme,
            ))
            .child(tile(money(company.home.spend), brand::done(), div().child(spend_label).into_any_element(), theme));

        let chips = div().flex().gap_1().children(BotFilter::ALL.iter().enumerate().map(|(ix, filter)| {
            let on = self.bots.filter == *filter;
            let filter = *filter;
            probed(
                format!("bots-chip-{ix}"),
                div()
                    .id(("bots-chip", ix))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(8.0))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .text_color(if on { theme.foreground } else { theme.muted_foreground })
                    .when(on, |this| this.bg(hex(0x232326)))
                    .when(!on, |this| this.hover(|this| this.text_color(theme.foreground)))
                    .child(filter.label())
                    .child(div().text_color(brand::idle()).child(count(filter).to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.bots.filter = filter;
                        cx.notify();
                    })),
            )
        }));
        let search = probed(
            "bots-search",
            // One field: the glyph sits inside the box, as tall as the pills beside it.
            div()
                .w(px(240.0))
                .h(px(CONTROL_H))
                .flex()
                .items_center()
                .gap_2()
                .px(px(12.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .child(icon(SEARCH).size(px(14.0)).text_color(brand::idle()))
                .child(div().flex_1().min_w_0().child(self.bots.search.clone())),
        );
        let group_menu = BotGroup::ALL.iter().fold(
            DropdownMenu::new("bots-group", self.bots.group_open)
                .side(Side::Bottom)
                .align(Align::End)
                .width(px(180.0))
                .trigger(probed(
                    "bots-group",
                    ghost_pill("bots-group-trigger", t!("bots.group_by", group = self.bots.group.label()).to_string(), false, theme)
                        .h(px(CONTROL_H))
                        .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground)),
                ))
                .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                    this.bots.group_open = *open;
                    cx.notify();
                })),
            |menu, group| {
                let group = *group;
                menu.item(MenuItem::new(group.label()).checked(self.bots.group == group).on_select(cx.listener(move |this, _, _, cx| {
                    this.bots.group = group;
                    this.bots.group_open = false;
                    cx.notify();
                })))
            },
        );
        let filters = div()
            .flex()
            .items_center()
            .gap_3()
            .child(chips)
            .child(div().flex_1())
            .child(search)
            .child(group_menu);

        let query = self.bots.search.read(cx).text().to_string();
        let shown: Vec<&FoxView> = standings
            .iter()
            .filter(|(fox, s)| self.bots.filter.admits(bucket(*s)) && matches_query(fox, &query))
            .map(|(fox, _)| *fox)
            .collect();

        let head = div()
            .flex()
            .items_center()
            .gap_4()
            .px_4()
            .py(px(9.0))
            .border_b_1()
            .border_color(hex(0x232326))
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(brand::quiet())
            .child(div().flex_1().min_w_0().child(t!("bots.col_bot").to_string()))
            .child(div().flex_1().min_w_0().child(t!("bots.col_now").to_string()))
            .child(div().w(px(SPEND_W)).flex_none().child(t!("bots.col_month").to_string()))
            .child(div().w(px(LAST_W)).flex_none().child(t!("bots.col_last").to_string()))
            .child(div().w(px(ACTIONS_W)).flex_none());
        let mut table = div()
            .flex()
            .flex_col()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(hex(0x121214))
            .overflow_hidden()
            .child(head);
        if shown.is_empty() {
            table = table.child(div().px_4().py_4().child(quiet(&t!("bots.no_match"), theme)));
        }
        let mut ix = 0;
        for (key, words, manager, members) in groups(company, &shown, self.bots.group) {
            if self.bots.group != BotGroup::None {
                table = table.child(
                    div()
                        .id(SharedString::from(format!("bots-group-{key}")))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_4()
                        .py(px(6.0))
                        .bg(hex(0x161618))
                        .border_b_1()
                        .border_color(hex(0x232326))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .children(manager.map(|fox| fox_badge(&fox.name, fox.portrait.as_ref(), 18.0)))
                        .child(words)
                        .child(div().font_weight(FontWeight::NORMAL).text_color(brand::idle()).child(members.len().to_string())),
                );
            }
            for (n, fox) in members.into_iter().enumerate() {
                let state = standings.iter().find(|(other, _)| other.id == fox.id).map(|(_, s)| *s).unwrap_or(Standing::Idle);
                table = table.child(self.bot_row(ix, n > 0, company, fox, state, now, theme, cx));
                ix += 1;
            }
        }

        page = page.child(tiles).child(filters).child(table).child(
            div()
                .flex()
                .gap_3()
                .items_start()
                .child(self.waiting_card(company, theme, cx))
                .child(self.recent_card(company, now, theme)),
        );
        page_scroll("bots-scroll", page)
    }

    /// One bot's row: who, now, this month, last active, the quick actions. A click anywhere
    /// but the actions opens its page.
    #[allow(clippy::too_many_arguments)]
    fn bot_row(
        &self,
        ix: usize,
        divided: bool,
        company: &CompanyView,
        fox: &FoxView,
        state: Standing,
        now: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let agent = if fox.agent.is_empty() {
            self.agents.default_agent().map(|spec| spec.name).unwrap_or_else(|| t!("bots.default_agent").into())
        } else {
            self.agent_label(&fox.agent)
        };
        let role = fox.role.as_deref().filter(|role| !role.trim().is_empty()).map(crate::shell::organisms::workflow_chat::role_label);
        let who = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .child(fox_badge(&fox.name, fox.portrait.as_ref(), 32.0))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::done()).child(fox.name.clone()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .text_color(theme.muted_foreground)
                            .child(match role {
                                Some(role) => div().flex_none().child(role).into_any_element(),
                                None => div()
                                    .flex_none()
                                    .px(px(6.0))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_dashed()
                                    .border_color(brand::fox_orange().opacity(0.55))
                                    .text_size(px(11.5))
                                    .text_color(brand::fox_orange())
                                    .child(t!("bots.no_role").to_string())
                                    .into_any_element(),
                            })
                            .child(div().min_w_0().truncate().child(format!("· {agent}"))),
                    ),
            );

        let id = fox.id.clone();
        // What it's on, or the nudge that unblocks it.
        let line = now_line(fox, company, now);
        let nudge = |text: String, action: String, probe: String, on: NudgeAction| {
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .min_w_0()
                .text_size(px(12.5))
                .text_color(brand::apricot())
                .child(div().min_w_0().truncate().child(text))
                .child(probed(
                    probe.clone(),
                    div()
                        .id(SharedString::from(probe))
                        .flex_none()
                        .text_color(brand::fox_orange())
                        .cursor_pointer()
                        .hover(|this| this.underline())
                        .child(action)
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            on(this, window, cx);
                        })),
                ))
                .into_any_element()
        };
        let detail: AnyElement = if state == Standing::OverBudget {
            let limit = limit_usd(fox).map(limit_money).unwrap_or_default();
            let resets = resets_on(&company.home.month).map(|day| format!(" · {}", t!("bots.resets", day = day))).unwrap_or_default();
            let raise_to = budget_raise(fox.budget);
            let id = id.clone();
            nudge(
                t!("bots.hit_budget", limit = limit, resets = resets).into_owned(),
                t!("budgets.raise").into_owned(),
                format!("bots-raise-{ix}"),
                Box::new(move |this, _, cx| this.raise_and_resume(&id, raise_to, cx)),
            )
        } else if line.is_none() && roleless(fox) && !fox.pending {
            let id = id.clone();
            nudge(
                t!("bots.give_role", name = fox.name).into_owned(),
                t!("bots.set_role").into_owned(),
                format!("bots-set-role-{ix}"),
                Box::new(move |this, window, cx| this.open_profile(id.clone(), window, cx)),
            )
        } else {
            match line {
                Some(line) => div()
                    .flex()
                    .items_baseline()
                    .gap(px(5.0))
                    .min_w_0()
                    .text_size(px(13.5))
                    .children(line.id.map(|id| crate::shell::atoms::task_key::task_key(id, px(12.5)).text_color(theme.muted_foreground)))
                    .child(div().min_w_0().truncate().child(match line.tail {
                        Some(tail) => format!("{} · {tail}", line.title),
                        None => line.title,
                    }))
                    .into_any_element(),
                None => div().text_size(px(13.0)).text_color(brand::idle()).child(t!("bots.no_task").to_string()).into_any_element(),
            }
        };
        let now_cell = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(div().flex().child(status_pill(state, format!("bots-pill-{ix}"), theme, cx)))
            .child(detail);

        let used = company.home.spend_by_fox.get(&fox.id).copied().unwrap_or(0.0);
        let limit = limit_usd(fox).filter(|limit| *limit > 0.0);
        let share = spend_share(used, limit);
        let at_limit = state == Standing::OverBudget || share.is_some_and(|share| share >= 1.0);
        let spend = div()
            .w(px(SPEND_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .gap(px(4.0))
                    .font_features(crate::tokens::fonts::numeric())
                    .text_size(px(12.5))
                    .child(money(used))
                    .children(limit.map(|limit| div().text_color(brand::idle()).child(format!("/ {}", limit_money(limit))))),
            )
            .children(share.map(|share| {
                div()
                    .w_full()
                    .h(px(5.0))
                    .rounded(px(5.0))
                    .bg(hex(0x232326))
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(share))
                            .rounded(px(5.0))
                            .bg(if at_limit { brand::fox_orange() } else { theme.foreground }),
                    )
            }));
        let last = div()
            .w(px(LAST_W))
            .flex_none()
            .text_size(px(12.5))
            .text_color(theme.muted_foreground)
            .child(last_words(last_seen(fox, company), now));

        let pending = fox.pending;
        let message_id = id.clone();
        let assign_id = id.clone();
        let actions = div()
            .w(px(ACTIONS_W))
            .flex_none()
            .flex()
            .justify_end()
            .gap_1()
            // The row opens the bot's page on a click; its actions keep theirs.
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(probed(
                format!("bots-message-{ix}"),
                row_icon(format!("bots-message-{ix}").into(), MESSAGE_SQUARE, theme).tooltip(tip(t!("bots.message").into())).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_direct(message_id.clone(), cx);
                    },
                )),
            ))
            .child(probed(
                format!("bots-assign-{ix}"),
                row_icon(format!("bots-assign-{ix}").into(), PLUS, theme)
                    .tooltip(tip(if pending { t!("bots.approve_hire_first") } else { t!("bots.assign_task") }.into()))
                    .when(pending, |this| this.opacity(0.5).cursor_default())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if !pending {
                            this.new_task_for(Some(assign_id.clone()), window, cx);
                        }
                    })),
            ))
            .child(self.bot_more(ix, company, fox, theme, cx));

        let open_id = id.clone();
        crate::shell::templates::companies::probed_wide(
            format!("bots-row-{ix}"),
            div()
                .id(("bots-row", ix))
                .flex()
                .items_center()
                .gap_4()
                .px_4()
                .py(px(8.0))
                .when(divided, |this| this.border_t_1().border_color(hex(0x1f1f22)))
                .cursor_pointer()
                .hover(|this| this.bg(hex(0x151517)))
                .child(who)
                .child(now_cell)
                .child(spend)
                .child(last)
                .child(actions)
                .w_full()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.co.worker_tab = crate::shell::pages::bot_page::BotTab::Profile;
                    this.go(Page::Worker(open_id.clone()), cx);
                })),
        )
    }

    /// A row's ⋯: the org chart's menu (open its page, edit its profile, hire under it, pause or
    /// resume, remove), keyed apart from the chart's so only the one clicked opens.
    fn bot_more(&self, ix: usize, company: &CompanyView, fox: &FoxView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let key = format!("bots:{}", fox.id);
        let open = self.co.org_menu.as_deref() == Some(key.as_str());
        let name = fox.name.clone();
        let id = fox.id.clone();
        let paused = fox.paused_reason.is_some();
        let hired = !fox.pending;
        let leads = company.lead(None).is_some_and(|lead| lead.id == fox.id);
        let close = |this: &mut Shell| this.co.org_menu = None;
        let mut menu = DropdownMenu::new(("bots-more-menu", ix), open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(250.0))
            .trigger(probed(format!("bots-more-{ix}"), row_icon(format!("bots-more-{ix}").into(), ELLIPSIS, theme).tooltip(tip(t!("bots.more").into()))))
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.co.org_menu = open.then(|| key.clone());
                cx.notify();
            }))
            .item(MenuItem::new(t!("bots.open_page", name = name).to_string()).on_select(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    close(this);
                    this.co.worker_tab = crate::shell::pages::bot_page::BotTab::Profile;
                    this.go(Page::Worker(id.clone()), cx);
                }
            })))
            .item(MenuItem::new(t!("bots.edit_profile").to_string()).on_select(cx.listener({
                let id = id.clone();
                move |this, _, window, cx| {
                    close(this);
                    this.open_profile(id.clone(), window, cx);
                }
            })))
            .item(MenuItem::new(t!("bots.budget").to_string()).on_select(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    close(this);
                    this.co.worker_tab = crate::shell::pages::bot_page::BotTab::Budget;
                    this.go(Page::Worker(id.clone()), cx);
                }
            })));
        if hired {
            menu = menu
                .item(MenuItem::new(t!("bots.hire_under", name = name).to_string()).on_select(cx.listener({
                    let id = id.clone();
                    move |this, _, window, cx| {
                        close(this);
                        this.hire_under(&id, window, cx);
                    }
                })))
                .when(!leads, |menu| {
                    menu.item(MenuItem::new(t!("lead.make_name", name = name).to_string()).on_select(cx.listener({
                        let id = id.clone();
                        move |this, _, _, cx| {
                            close(this);
                            this.open_make_lead(Some(id.clone()), cx);
                        }
                    })))
                })
                .separator()
                .item(MenuItem::new(if paused { t!("bots.resume", name = name) } else { t!("bots.pause", name = name) }.to_string()).on_select(
                    cx.listener({
                        let id = id.clone();
                        move |this, _, _, cx| {
                            close(this);
                            if paused { this.resume(&id, cx) } else { this.pause_worker(&id, cx) }
                        }
                    }),
                ))
                .item(MenuItem::new(t!("bots.remove", name = name).to_string()).destructive(true).on_select(cx.listener(
                    move |this, _, _, cx| {
                        close(this);
                        this.open_fire(&id, None, cx);
                    },
                )));
        }
        div().child(menu).into_any_element()
    }

    /// Waiting for a bot: to-do tasks no bot has, so they wait on you, each with Assign (a bot,
    /// or Hire a bot).
    fn waiting_card(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let tasks = unowned(company);
        let bots: Vec<&FoxView> = company.profiles.iter().filter(|fox| !fox.pending && fox.blocked.is_none()).collect();
        let n = tasks.len();
        let mut card = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(hex(0x121214))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(6.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("bots.waiting_for_bot").to_string()))
                    .child(div().text_color(brand::idle()).child(match n {
                        0 => t!("bots.every_task_owned").into_owned(),
                        n => crate::i18n::count(n, "bots.unowned"),
                    })),
            );
        for (ix, (path, task)) in tasks.into_iter().take(6).enumerate() {
            let open = self.bots.assign_open.as_ref() == Some(&path);
            let menu_path = path.clone();
            let mut menu = DropdownMenu::new(("bots-task-assign", ix), open)
                .side(Side::Bottom)
                .align(Align::End)
                .width(px(220.0))
                .trigger(probed(
                    format!("bots-task-assign-{ix}"),
                    ghost_pill(("bots-task-assign-trigger", ix), t!("bots.assign").to_string(), true, theme)
                        .child(icon(CHEVRON_DOWN).size(px(11.0)).text_color(theme.muted_foreground)),
                ))
                .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                    this.bots.assign_open = open.then(|| menu_path.clone());
                    cx.notify();
                }));
            for fox in &bots {
                let (path, to) = (path.clone(), fox.id.clone());
                menu = menu.item(
                    MenuItem::new(fox.name.clone())
                        .icon(fox_badge(&fox.name, fox.portrait.as_ref(), 16.0))
                        .on_select(cx.listener(move |this, _, _, cx| this.hand_task(&path, &to, cx))),
                );
            }
            menu = menu.separator().item(MenuItem::new(t!("bots.hire_for_this").to_string()).on_select(cx.listener(|this, _, window, cx| {
                this.bots.assign_open = None;
                this.open_hire(None, window, cx);
            })));
            let open_path = path.clone();
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(px(13.0))
                    .child(crate::shell::atoms::task_key::task_key(task.id.clone().unwrap_or_else(|| task.key.clone()), px(13.0)).text_color(brand::idle()))
                    .child(div().flex_1().min_w_0().flex().child(probed(
                        format!("bots-task-{ix}"),
                        div()
                            .id(("bots-task", ix))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .cursor_pointer()
                            .hover(|this| this.underline())
                            .child(task.title.clone())
                            .on_click(cx.listener(move |this, _, window, cx| this.open_task_at(&open_path, window, cx))),
                    )))
                    .child(menu),
            );
        }
        if n == 0 {
            card = card.child(div().text_size(px(13.0)).text_color(theme.muted_foreground).child(t!("bots.unowned_empty").to_string()));
        }
        card.into_any_element()
    }

    /// Hands the to-do task at `path` to bot `to`.
    fn hand_task(&mut self, path: &std::path::Path, to: &str, cx: &mut Context<Self>) {
        self.bots.assign_open = None;
        let found = self.current_company().and_then(|company| {
            let row = company.task_rows().find(|row| row.path == path)?;
            let key = row.task.as_ref()?.key.clone();
            let project = company.projects.get(row.project)?;
            Some((loomfox_core::Project::open(project.path.clone()), key, company.foxes.clone()))
        });
        let Some((project, key, foxes)) = found else { return };
        self.co.error = loomfox_core::task::get(&project, &foxes, &key)
            .and_then(|task| loomfox_core::task::assign(&project, &task, Some(to)))
            .err();
        self.reload(cx);
        cx.notify();
    }

    /// Last 24 hours: what the bots did, newest first.
    fn recent_card(&self, company: &CompanyView, now: u64, theme: &Theme) -> AnyElement {
        let you = self.user_label();
        let name_of = |id: &str| {
            if id == GOD { you.clone() } else { company.fox_name(id) }
        };
        let events = recent_events(company, now);
        let mut card = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(hex(0x121214))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(6.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("bots.last_24h").to_string()))
                    .child(div().text_color(brand::idle()).child(t!("bots.across_all").to_string())),
            );
        if events.is_empty() {
            card = card.child(div().text_size(px(13.0)).text_color(theme.muted_foreground).child(t!("bots.nothing_today").to_string()));
        }
        for (ix, event) in events.into_iter().enumerate() {
            let (head, task, tail) = crate::shell::organisms::home_work::event_words(&event.shown(), &name_of);
            let face = event.fox.as_deref().or(Some(event.by.as_str())).and_then(|id| company.profile(id));
            let when = loomfox_core::time::parse_rfc3339(&event.ts).map(|at| loomfox_core::time::age(at, now)).unwrap_or_default();
            card = card.child(crate::shell::templates::companies::probed_wide(
                format!("bots-event-{ix}"),
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(px(13.0))
                    .children(face.map(|fox| fox_badge(&fox.name, fox.portrait.as_ref(), 20.0)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap(px(4.0))
                            .overflow_hidden()
                            .when(!head.trim().is_empty(), |this| this.child(div().flex_none().child(head.trim().to_string())))
                            .children(task.map(|task| crate::shell::atoms::task_key::task_key(task, px(13.0)).text_color(theme.muted_foreground)))
                            .when(!tail.trim().is_empty(), |this| this.child(div().min_w_0().truncate().child(tail.trim().to_string()))),
                    )
                    .child(div().flex_none().text_color(brand::idle()).child(when)),
            ));
        }
        card.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fox(id: &str, role: Option<&str>, reports_to: &str) -> FoxView {
        FoxView {
            id: id.into(),
            name: id[..1].to_uppercase() + &id[1..],
            role: role.map(str::to_string),
            reports_to: reports_to.into(),
            ..FoxView::default()
        }
    }

    #[test]
    fn every_standing_lands_in_one_chip() {
        use Standing::*;
        let expect = [
            (Working, BotFilter::Working),
            (Monitoring, BotFilter::Working),
            (NeedsYou, BotFilter::NeedsYou),
            (Interrupted, BotFilter::NeedsYou),
            (Failed, BotFilter::NeedsYou),
            (NoUpdate, BotFilter::NeedsYou),
            (Pending, BotFilter::NeedsYou),
            (NoManager, BotFilter::NeedsYou),
            (Review, BotFilter::Review),
            (Paused, BotFilter::Paused),
            (OverBudget, BotFilter::Paused),
            (Idle, BotFilter::Idle),
        ];
        assert_eq!(expect.len(), Standing::ORDER.len());
        for (standing, chip) in expect {
            assert_eq!(bucket(standing), chip, "{standing:?}");
            assert!(BotFilter::All.admits(bucket(standing)));
        }
    }

    #[test]
    fn spend_shows_cents_and_limits_whole_dollars() {
        assert_eq!(money(22.1), "$22.10");
        assert_eq!(money(0.0), "$0.00");
        assert_eq!(money(-0.0), "$0.00");
        assert_eq!(money(185.614), "$185.61");
        assert_eq!(limit_money(40.0), "$40");
        assert_eq!(limit_money(60.5), "$60.50");
        assert_eq!(spend_share(22.1, Some(40.0)), Some(0.5525));
        assert_eq!(spend_share(70.0, Some(60.0)), Some(1.0), "a bar never runs past full");
        assert_eq!(spend_share(5.0, None), None);
        assert_eq!(spend_share(5.0, Some(0.0)), None);
    }

    #[test]
    fn budgets_reset_on_the_first_of_next_month() {
        assert_eq!(resets_on("2026-12").as_deref(), Some("Jan 1"));
        assert_eq!(resets_on("2026-03").as_deref(), Some("Apr 1"));
        assert_eq!(resets_on("bad"), None);
        assert_eq!(resets_on("2026-13"), None);
    }

    #[test]
    fn search_finds_name_role_and_skills() {
        let mut reed = fox("reed", Some("CEO"), GOD);
        reed.skills = vec![("pricing".into(), loomfox_core::Level::Company)];
        assert!(matches_query(&reed, ""));
        assert!(matches_query(&reed, "ree"));
        assert!(matches_query(&reed, "ceo"));
        assert!(matches_query(&reed, " Pric "));
        assert!(!matches_query(&reed, "frontend"));
        assert!(roleless(&fox("pip", None, GOD)));
        assert!(roleless(&fox("pip", Some("  "), GOD)));
        assert!(!roleless(&reed));
    }

    #[test]
    fn last_active_counts_only_what_the_bot_did() {
        use loomfox_core::activity::verb;
        let event = |by: &str, verb: &str, fox: Option<&str>| Event {
            ts: "2026-12-12T00:00:00Z".into(),
            by: by.into(),
            verb: verb.into(),
            fox: fox.map(str::to_string),
            ..Event::default()
        };
        assert!(did(&event("fern", verb::STARTED, Some("fern")), "fern"));
        assert!(did(&event(GOD, verb::STARTED, Some("fern")), "fern"), "work you started for it");
        assert!(did(&event("fern", verb::HIRE_PROPOSED, Some("pip")), "fern"), "its own proposal");
        assert!(!did(&event(GOD, verb::HIRED, Some("pip")), "pip"), "being hired");
        assert!(!did(&event(GOD, verb::ASSIGNED, Some("pip")), "pip"), "being given a task");
        assert!(!did(&event(GOD, verb::BUDGET_ALERT, Some("wren")), "wren"));
        assert!(!did(&event("wren", verb::BUDGET_PAUSED, Some("wren")), "wren"));
        let company = CompanyView {
            home: crate::data::HomeView { activity: vec![event(GOD, verb::BUDGET_ALERT, Some("wren"))], ..Default::default() },
            ..CompanyView::default()
        };
        assert_eq!(last_seen(&fox("wren", None, GOD), &company), None);
    }

    #[test]
    fn last_active_reads_now_then_ago_then_a_dash() {
        assert_eq!(last_words(None, 1_000), "–");
        assert_eq!(last_words(Some(990), 1_000), "now");
        assert_eq!(last_words(Some(1_000 - 4 * 60), 1_000), "4m ago");
    }

    #[test]
    fn team_groups_put_your_reports_first_then_each_managers_team() {
        let company = CompanyView {
            profiles: vec![fox("reed", Some("CEO"), GOD), fox("fern", Some("Frontend"), "reed"), fox("pip", None, GOD), fox("lone", None, "gone")],
            ..CompanyView::default()
        };
        let shown: Vec<&FoxView> = company.profiles.iter().collect();
        let groups = groups(&company, &shown, BotGroup::Team);
        let names: Vec<(&str, Vec<&str>)> =
            groups.iter().map(|(_, words, _, members)| (words.as_str(), members.iter().map(|fox| fox.id.as_str()).collect())).collect();
        assert_eq!(
            names,
            vec![("Reports to you", vec!["reed", "pip"]), ("Reed\u{2019}s team", vec!["fern"]), ("No manager", vec!["lone"])]
        );
        let flat = super::groups(&company, &shown, BotGroup::None);
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].3.len(), 4);
    }

    #[test]
    fn waiting_lists_only_todo_tasks_nobody_owns() {
        use crate::data::WorktreeRow;
        let task = |key: &str, status: TaskStatus| TaskRow {
            key: key.into(),
            n: None,
            id: Some(format!("ELA-{key}")),
            goal: None,
            parent: None,
            deps: Vec::new(),
            blocked: None,
            title: format!("Task {key}"),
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
        let row = |fox: Option<&str>, task: TaskRow| WorktreeRow {
            project: 0,
            kind: loomfox_core::WorktreeKind::Linked,
            fox: fox.map(str::to_string),
            label: task.key.clone(),
            path: std::path::PathBuf::from(format!("/t/{}", task.key)),
            exists: true,
            task: Some(task),
        };
        let company = CompanyView {
            folder_rows: vec![
                row(None, task("1", TaskStatus::Todo)),
                row(Some("reed"), task("2", TaskStatus::Todo)),
                row(None, task("3", TaskStatus::Doing)),
                row(None, task("4", TaskStatus::Done)),
            ],
            ..CompanyView::default()
        };
        let keys: Vec<&str> = unowned(&company).iter().map(|(_, task)| task.key.as_str()).collect();
        assert_eq!(keys, vec!["1"]);
    }
}
