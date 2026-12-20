//! Around the org chart: the strip counting workers by what they are doing, the panel for the
//! selected worker (Message, Open profile, its live tasks with the question it waits on, and its
//! day), and the strip under the chart following the latest workflow run step by step.

use gpui::{AnyElement, Context, Div, Focusable, FontWeight, Hsla, SharedString, div, prelude::*, px};
use loomfox_core::fox::GOD;
use loomfox_core::mail::{Kind as MailKind, Mail};
use loomfox_core::task::TaskStatus;
use loomfox_core::task_state::TaskState;
use loomfox_core::workflow::{Who, Workflow};
use loomfox_core::workflow_run::{Run, Status};

use crate::data::{CompanyView, FoxView, RunView, TaskRow};
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::org_chart::{line_color, node_bg};
use crate::shell::templates::companies::{NeedAction, Page, WorkerState, dollars, limit_usd, run_need_actions, worker_state};
use crate::shell::molecules::task_state::{glyph_badge, glyph_word};
use crate::shell::{Shell, glyph_mark};
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::TextInput;

pub(in crate::shell) const PANEL_W: f32 = 320.0;

/// What a worker is doing, as the status strip counts it: from its pause or hire first, then its
/// most pressing live session, then a task waiting for review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Standing {
    Working,
    Monitoring,
    NeedsYou,
    Interrupted,
    Failed,
    Review,
    NoUpdate,
    Paused,
    OverBudget,
    Pending,
    NoManager,
    Idle,
}

impl Standing {
    pub(in crate::shell) const ORDER: [Standing; 12] = [
        Standing::Working,
        Standing::Monitoring,
        Standing::NeedsYou,
        Standing::Interrupted,
        Standing::Failed,
        Standing::Review,
        Standing::NoUpdate,
        Standing::Paused,
        Standing::OverBudget,
        Standing::Pending,
        Standing::NoManager,
        Standing::Idle,
    ];

    /// Its word, the task-state token's where it has one ("Needs you", "Paused", "Idle").
    pub(in crate::shell) fn label(self) -> SharedString {
        match self {
            Standing::OverBudget => t!("co.state_over_budget").into(),
            Standing::Pending => t!("co.state_pending").into(),
            Standing::NoManager => t!("co.state_no_manager").into(),
            other => other.glyph().map_or_else(SharedString::default, Glyph::label),
        }
    }

    /// Its shape: the task-state token's; a hire waiting and a broken reporting line have none.
    pub(in crate::shell) fn glyph(self) -> Option<Glyph> {
        Some(match self {
            Standing::Working => Glyph::Working,
            Standing::Monitoring => Glyph::Monitoring,
            Standing::NeedsYou => Glyph::NeedsYou,
            Standing::Interrupted => Glyph::Interrupted,
            Standing::Failed => Glyph::Failed,
            Standing::Review => Glyph::Review,
            Standing::NoUpdate => Glyph::NoUpdate,
            Standing::Paused | Standing::OverBudget => Glyph::Paused,
            Standing::Idle => Glyph::Idle,
            Standing::Pending | Standing::NoManager => return None,
        })
    }

    /// Its shape's colour; a budget stop is orange (it needs you), a hire waiting apricot.
    pub(in crate::shell) fn color(self, theme: &Theme) -> Hsla {
        match self {
            Standing::OverBudget | Standing::NoManager => brand::fox_orange(),
            other => other.glyph().map(|glyph| glyph.color(theme)).unwrap_or_else(brand::apricot),
        }
    }

    fn of_glyph(glyph: Glyph) -> Standing {
        match glyph {
            Glyph::Working => Standing::Working,
            Glyph::Monitoring => Standing::Monitoring,
            Glyph::NeedsYou | Glyph::Stopped => Standing::NeedsYou,
            Glyph::Interrupted => Standing::Interrupted,
            Glyph::Failed => Standing::Failed,
            Glyph::Review => Standing::Review,
            Glyph::NoUpdate | Glyph::AfterRestart => Standing::NoUpdate,
            Glyph::Paused => Standing::Paused,
            Glyph::Queued | Glyph::Done | Glyph::WaitingOn | Glyph::Idle => Standing::Idle,
        }
    }
}

/// When a session came to the state it is in, for the states that say.
fn state_since(state: &TaskState) -> Option<u64> {
    match state {
        TaskState::NeedsYou { since, .. }
        | TaskState::Failed { since, .. }
        | TaskState::Interrupted { since }
        | TaskState::StoppedNoReport { since, .. }
        | TaskState::Unverified { since, .. } => Some(*since),
        _ => None,
    }
}

/// How pressing a live session is: what needs you first.
fn urgency(run: &RunView) -> usize {
    match Glyph::of(&run.state) {
        Glyph::NeedsYou | Glyph::Stopped => 0,
        Glyph::Failed => 1,
        Glyph::Interrupted => 2,
        Glyph::Working => 3,
        Glyph::Monitoring => 4,
        Glyph::NoUpdate | Glyph::AfterRestart => 5,
        _ => 6,
    }
}

/// The worker's live sessions, the most pressing first, then the newest.
pub(in crate::shell) fn worker_runs<'a>(fox: &FoxView, company: &'a CompanyView) -> Vec<&'a RunView> {
    let mut runs: Vec<&RunView> = company.home.runs.iter().filter(|run| run.fox.as_deref() == Some(fox.id.as_str())).collect();
    runs.sort_by_key(|run| (urgency(run), std::cmp::Reverse(run.started)));
    runs
}

/// The newest question `fox` mailed you that is still waiting: a bot can need you with no
/// session behind it. Shared by the org chart and anything else that shows a bot's live status.
pub(in crate::shell) fn mail_question<'a>(fox: &FoxView, company: &'a CompanyView) -> Option<&'a Mail> {
    let from = format!("worker:{}", fox.id);
    company.home.mail.iter().rev().find(|mail| mail.from == from && mail.kind == MailKind::Question && !mail.answered)
}

/// The worker's tasks, with the id of the project each is in.
fn worker_tasks<'a>(fox: &FoxView, company: &'a CompanyView) -> impl Iterator<Item = (&'a str, &'a TaskRow)> {
    let id = fox.id.clone();
    company.task_rows().filter(move |row| row.fox.as_deref() == Some(id.as_str())).filter_map(|row| {
        let task = row.task.as_ref().filter(|task| !task.archived)?;
        Some((company.projects.get(row.project)?.id.as_str(), task))
    })
}

pub(in crate::shell) fn standing(fox: &FoxView, company: &CompanyView) -> Standing {
    let state = worker_state(fox, &company.home);
    match state {
        WorkerState::Pending => return Standing::Pending,
        WorkerState::NoManager => return Standing::NoManager,
        WorkerState::OverBudget => return Standing::OverBudget,
        WorkerState::Paused => return Standing::Paused,
        _ => {},
    }
    let top = worker_runs(fox, company).into_iter().next();
    // A question it mailed you outranks anything but a session that asks you too.
    if mail_question(fox, company).is_some() && top.is_none_or(|run| urgency(run) > 0) {
        return Standing::NeedsYou;
    }
    if let Some(run) = top {
        return Standing::of_glyph(Glyph::of(&run.state));
    }
    match state {
        // A browser approval waiting, or browser steps with no session to show.
        WorkerState::NeedsYou => Standing::NeedsYou,
        WorkerState::Browsing | WorkerState::Working => Standing::Working,
        _ if worker_tasks(fox, company).any(|(_, task)| task.status == TaskStatus::Review) => Standing::Review,
        _ => Standing::Idle,
    }
}

/// The one line under a bot's name on the chart: the shape and title of its most pressing live
/// task, else a task in review or in progress, else how it stands ("Paused", "Idle").
#[derive(Debug, PartialEq)]
pub(in crate::shell) struct NodeLine {
    /// None for a hire waiting for you or a broken reporting line, which have no shape.
    pub glyph: Option<Glyph>,
    pub text: String,
}

pub(in crate::shell) fn node_line(fox: &FoxView, company: &CompanyView) -> NodeLine {
    let line = |glyph: Glyph, text: String| NodeLine { glyph: Some(glyph), text };
    match standing(fox, company) {
        Standing::Pending => return NodeLine { glyph: None, text: t!("org.waiting_for_you").into_owned() },
        Standing::NoManager => return NodeLine { glyph: None, text: t!("org.no_manager_line").into_owned() },
        Standing::OverBudget => return line(Glyph::Paused, t!("org.stopped_at_budget").into_owned()),
        Standing::Paused => return line(Glyph::Paused, Glyph::Paused.label().to_string()),
        _ => {},
    }
    let top = worker_runs(fox, company).into_iter().next();
    if let Some(mail) = mail_question(fox, company).filter(|_| top.is_none_or(|run| urgency(run) > 0)) {
        return line(Glyph::NeedsYou, mail_title(mail));
    }
    if let Some(run) = top {
        let what = run.task.clone().or_else(|| run.detail.as_deref().map(crate::shell::organisms::markdown::plain_line)).unwrap_or_else(|| run.project.clone());
        return line(Glyph::of(&run.state), what);
    }
    let open = |status: TaskStatus| worker_tasks(fox, company).find(|(_, task)| task.status == status).map(|(_, task)| task.title.clone());
    if let Some(title) = open(TaskStatus::Review) {
        return line(Glyph::Review, title);
    }
    if let Some(title) = open(TaskStatus::Doing) {
        return line(Glyph::Queued, title);
    }
    line(Glyph::Idle, Glyph::Idle.label().to_string())
}

/// The branch a session works on: its task's, else its worktree folder's name.
fn run_branch(company: &CompanyView, run: &RunView) -> Option<String> {
    let task = run.task_key.as_deref().and_then(|key| {
        company
            .task_rows()
            .filter(|row| company.projects.get(row.project).is_some_and(|project| project.id == run.project))
            .filter_map(|row| row.task.as_ref())
            .find(|task| task.key == key)
    });
    task.and_then(|task| task.branch.clone())
        .or_else(|| run.worktree.as_ref().and_then(|dir| dir.file_name()).map(|name| name.to_string_lossy().into_owned()))
}

/// Who a task in review waits on: the bot named its reviewer, else you ("you").
pub(in crate::shell) fn reviewer_name(company: &CompanyView, project: &str, task: &TaskRow) -> String {
    match company.reviewers.get(&(project.to_string(), task.key.clone())).filter(|id| id.as_str() != GOD) {
        Some(id) => company.fox_name(id),
        None => t!("tasks.you_lower").into_owned(),
    }
}

/// What a mailed question is about: its subject, else the start of its body.
fn mail_title(mail: &Mail) -> String {
    let subject = crate::shell::organisms::markdown::plain_first(&mail.subject);
    if !subject.is_empty() {
        return subject;
    }
    let first = crate::shell::organisms::markdown::plain_first(&mail.body);
    if first.is_empty() { t!("org.question_for_you").into_owned() } else { first }
}

/// "2 working · 1 needs you · …": each standing with workers in it, in [`Standing::ORDER`].
pub(in crate::shell) fn standing_counts(company: &CompanyView) -> Vec<(Standing, usize)> {
    let all: Vec<Standing> = company.profiles.iter().map(|fox| standing(fox, company)).collect();
    Standing::ORDER
        .iter()
        .map(|kind| (*kind, all.iter().filter(|other| *other == kind).count()))
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// The worker the panel shows: the one picked on the chart, else the hired worker whose standing
/// comes first (so one that needs you shows before an idle one).
pub(in crate::shell) fn selected_worker<'a>(picked: Option<&str>, company: &'a CompanyView) -> Option<&'a FoxView> {
    if let Some(fox) = picked.and_then(|id| company.profile(id)) {
        return Some(fox);
    }
    let rank = |fox: &FoxView| {
        let standing = standing(fox, company);
        // Working and needing you show before the rest, as the strip reads.
        let urgent = match standing {
            Standing::NeedsYou => 0,
            Standing::Failed | Standing::Interrupted => 1,
            Standing::Working | Standing::Monitoring => 2,
            _ => 3,
        };
        (urgent, Standing::ORDER.iter().position(|kind| *kind == standing).unwrap_or(usize::MAX))
    };
    company.profiles.iter().filter(|fox| !fox.pending).min_by_key(|fox| rank(fox))
}

/// One of the panel's live tasks: a live session, or a task of the worker's with none.
pub(in crate::shell) enum LiveTask<'a> {
    /// A question it mailed you, with no session behind it.
    Mail(&'a Mail),
    Run(&'a RunView),
    Task { project: &'a str, task: &'a TaskRow },
}

/// The worker's live sessions, then its open tasks with no live session: in progress, in
/// review, then queued.
pub(in crate::shell) fn live_tasks<'a>(fox: &FoxView, company: &'a CompanyView) -> Vec<LiveTask<'a>> {
    let runs = worker_runs(fox, company);
    let mut tasks: Vec<(&str, &TaskRow)> = worker_tasks(fox, company)
        .filter(|(_, task)| matches!(task.status, TaskStatus::Doing | TaskStatus::Review | TaskStatus::Todo))
        .filter(|(project, task)| !runs.iter().any(|run| run.project == *project && run.task_key.as_deref() == Some(task.key.as_str())))
        .collect();
    let order = |status: TaskStatus| match status {
        TaskStatus::Doing => 0,
        TaskStatus::Review => 1,
        _ => 2,
    };
    tasks.sort_by_key(|(_, task)| order(task.status));
    mail_question(fox, company).map(LiveTask::Mail).into_iter().chain(runs.into_iter().map(LiveTask::Run)).chain(tasks.into_iter().map(|(project, task)| LiveTask::Task { project, task })).collect()
}

/// A worker's day: tasks finished today, sessions started today and how long they ran, what
/// those sessions cost, and the month's spend against its monthly limit.
#[derive(Debug, PartialEq)]
pub(in crate::shell) struct Today {
    pub done: usize,
    pub runs: usize,
    pub secs: u64,
    pub spend: f64,
    pub month: f64,
    pub limit: Option<f64>,
}

pub(in crate::shell) fn today(fox: &FoxView, company: &CompanyView, now: u64) -> Today {
    let date = loomfox_core::time::local(now).date;
    let done = worker_tasks(fox, company)
        .filter(|(_, task)| task.status == TaskStatus::Done)
        .filter(|(_, task)| loomfox_core::time::parse_rfc3339(&task.updated).is_some_and(|at| loomfox_core::time::local(at).date == date))
        .count();
    let day = company.home.runs_today.get(&fox.id).copied().unwrap_or_default();
    let month = company.home.spend_by_fox.get(&fox.id).copied().unwrap_or(0.0);
    Today { done, runs: day.runs, secs: day.secs, spend: day.usd, month, limit: limit_usd(fox) }
}

/// "48m", "1h 12m".
pub(in crate::shell) fn duration(secs: u64) -> String {
    let minutes = secs / 60;
    if minutes < 60 { t!("org.dur_m", m = minutes).into_owned() } else { t!("task.dur_hm", h = minutes / 60, m = minutes % 60).into_owned() }
}

/// The run the strip under the chart follows, with its number: the newest one still going, else
/// the newest. A workflow that never ran shows with no run.
pub(in crate::shell) fn strip_run(company: &CompanyView) -> Option<(&Workflow, Option<(usize, &Run)>)> {
    let runs = || {
        company.workflows.iter().flat_map(|workflow| {
            let runs = company.workflow_runs.get(&workflow.id).map(Vec::as_slice).unwrap_or_default();
            runs.iter().enumerate().map(move |(ix, run)| (workflow, runs.len() - ix, run))
        })
    };
    let going = |run: &Run| matches!(run.status, Status::Running | Status::WaitingYou | Status::Paused);
    let newest = runs().filter(|(_, _, run)| going(run)).max_by(|a, b| a.2.started.cmp(&b.2.started)).or_else(|| runs().max_by(|a, b| a.2.started.cmp(&b.2.started)));
    match newest {
        Some((workflow, n, run)) => Some((workflow, Some((n, run)))),
        None => company.workflows.first().map(|workflow| (workflow, None)),
    }
}

/// One step of the strip: what it is, who does it, and how far the run got with it.
#[derive(Debug, PartialEq)]
pub(in crate::shell) struct StepCell {
    pub title: String,
    /// A worker id; None for a step that is yours.
    pub fox: Option<String>,
    pub who: String,
    pub glyph: Glyph,
    pub note: String,
}

pub(in crate::shell) fn step_cells(workflow: &Workflow, run: Option<&Run>, company: &CompanyView, now: u64) -> Vec<StepCell> {
    let hm = |at: &str| loomfox_core::time::parse_rfc3339(at).map(|at| loomfox_core::time::local(at).hm);
    workflow
        .steps
        .iter()
        .enumerate()
        .map(|(ix, step)| {
            let taken = run.and_then(|run| run.steps.iter().rev().find(|taken| taken.step == ix));
            let fox = match &step.who {
                Who::Worker { id } => Some(id.clone()),
                Who::ByWhere { options, .. } => taken.and_then(|taken| taken.worker.clone()).or_else(|| (options.len() == 1).then(|| options[0].clone())),
                Who::You => None,
            };
            let who = match (&step.who, &fox) {
                (Who::You, _) => t!("common.you").into_owned(),
                (_, Some(id)) => company.fox_name(id),
                (Who::ByWhere { options, .. }, None) => {
                    let names: Vec<String> = options.iter().map(|id| company.fox_name(id)).collect();
                    match names.split_last() {
                        Some((last, rest)) if !rest.is_empty() => t!("org.or_list", rest = rest.join(", "), last = last).into_owned(),
                        _ => names.concat(),
                    }
                },
                _ => String::new(),
            };
            let (glyph, note) = match run {
                None => (Glyph::Queued, String::new()),
                Some(run) => match taken.and_then(|taken| taken.ended.as_deref()) {
                    // Declined, or stopped on its budget: the step it stopped on didn't get done.
                    Some(_) if ix == run.step && matches!(run.status, Status::Stopped | Status::Failed) => {
                        (if run.status == Status::Failed { Glyph::Failed } else { Glyph::Stopped }, Glyph::of_run(run.status).label().to_string())
                    },
                    Some(ended) => (Glyph::Done, hm(ended).map(|hm| t!("org.done_at", hm = hm).into_owned()).unwrap_or_else(|| Glyph::Done.label().to_string())),
                    None if ix == run.step => match run.status {
                        Status::Running => {
                            // The worker's own session on the run's project, started for this step, says how it goes.
                            let since = taken.and_then(|taken| loomfox_core::time::parse_rfc3339(&taken.started));
                            let live = fox.as_ref().zip(since).and_then(|(id, since)| {
                                company
                                    .home
                                    .runs
                                    .iter()
                                    .filter(|live| live.fox.as_deref() == Some(id.as_str()) && Some(&live.project) == run.project.as_ref() && live.started >= since)
                                    .min_by_key(|live| urgency(live))
                            });
                            match live.map(|live| (Glyph::of(&live.state), live)) {
                                Some((glyph @ (Glyph::NeedsYou | Glyph::Stopped | Glyph::Failed | Glyph::Interrupted), live)) => {
                                    (glyph, format!("{} {}", glyph.label(), crate::i18n::ago(state_since(&live.state).unwrap_or(live.last), now)))
                                },
                                Some(_) => (Glyph::Working, since.map(|since| t!("org.working_for", dur = duration(now.saturating_sub(since))).into_owned()).unwrap_or_else(|| Glyph::Working.label().to_string())),
                                // No session of its worker runs: being launched for a moment,
                                // else not working, whatever the run's record still says.
                                None if since.is_some_and(|since| now.saturating_sub(since) < loomfox_core::run_end::SPAWN_GRACE) => (Glyph::Working, t!("org.starting").into_owned()),
                                None => (Glyph::Interrupted, t!("org.not_running").into_owned()),
                            }
                        },
                        status => (Glyph::of_run(status), Glyph::of_run(status).label().to_string()),
                    },
                    None if ix < run.step => (Glyph::Done, Glyph::Done.label().to_string()),
                    None if matches!(run.status, Status::Running | Status::WaitingYou | Status::Paused) => (Glyph::Queued, Glyph::Queued.label().to_string()),
                    None => (Glyph::Queued, t!("org.not_reached").into_owned()),
                },
            };
            StepCell { title: step.title.clone(), fox, who, glyph, note }
        })
        .collect()
}

/// "Mon 09:00", local.
fn weekday_hm(at: &str) -> Option<String> {
    let at = loomfox_core::time::local(loomfox_core::time::parse_rfc3339(at)?);
    // time.weekday_N counts from Thursday (the epoch's weekday); `weekday` counts from Monday.
    let key = format!("time.weekday_{}", (at.weekday + 4) % 7);
    Some(format!("{} {}", t!(&key), at.hm))
}

/// A group's heading in the panel: "Live tasks 3", "Today".
fn section(text: impl Into<SharedString>, count: Option<usize>, theme: &Theme) -> Div {
    div()
        .flex()
        .items_baseline()
        .gap_2()
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(brand::cream())
        .child(text.into())
        .children(count.map(|n| div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(n.to_string())))
}

/// A small round action, as the org panel and the workflow panel draw them: outlined, or
/// `primary` (chalk on dark).
pub(in crate::shell) fn action_pill(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, primary: bool) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .h(px(30.0))
        .px(px(11.0))
        .rounded_full()
        .border_1()
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .when(primary, |this| this.bg(gpui::rgb(0xf6f5f4)).border_color(gpui::rgb(0xf6f5f4)).text_color(gpui::rgb(0x0b0b0c)).hover(|this| this.opacity(0.88)))
        .when(!primary, |this| this.border_color(gpui::rgb(0x3a3a3d)).text_color(gpui::rgb(0xf6f5f4)).hover(|this| this.border_color(gpui::rgb(0x6b6a70))))
        .active(|this| this.opacity(0.85))
        .child(label.into())
}

impl Shell {
    /// "◌ 2 working  ? 1 needs you  ▲ 1 interrupted …" at the top of the chart card.
    pub(in crate::shell) fn org_status_strip(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let counts = standing_counts(company);
        let items = counts.into_iter().map(|(kind, n)| {
            let slug = format!("{kind:?}").to_lowercase();
            let words = t!("org.strip_count", n = n, label = kind.label().to_lowercase()).into_owned();
            let item = match kind.glyph() {
                Some(glyph) => glyph_word(glyph, words, format!("org-strip-{slug}"), theme, cx),
                None => div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(kind.color(theme))
                    .child(div().flex_none().size(px(7.0)).rounded_full().bg(kind.color(theme)))
                    .child(words)
                    .into_any_element(),
            };
            probed(format!("org-strip-{slug}"), div().flex_none().child(item))
        });
        crate::shell::templates::companies::probed_wide(
            "org-strip",
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(14.0))
                .gap_y(px(6.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .children(items),
        )
    }

    /// The selected bot: who it is, Message and Open profile, its live tasks (a question it
    /// waits on can be answered here) and its day.
    pub(in crate::shell) fn org_panel(&self, company: &CompanyView, fox: &FoxView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let role = fox.role.as_deref().filter(|role| !role.is_empty()).map(crate::shell::organisms::workflow_chat::role_label);
        let manager = if fox.reports_to == GOD || fox.reports_to.is_empty() {
            let you = self.user_label();
            if you == "You" { t!("common.you").into_owned() } else { you }
        } else { company.fox_name(&fox.reports_to) };
        let who = match role {
            Some(role) => t!("org.role_reports", role = role, manager = manager).into_owned(),
            None => t!("org.reports_to", manager = manager).into_owned(),
        };
        let runs = worker_runs(fox, company);
        let agent = if fox.agent.is_empty() { runs.first().map(|run| run.agent.clone()) } else { Some(fox.agent.clone()) };
        let (id, profile) = (fox.id.clone(), fox.id.clone());
        let message = (!fox.pending && fox.blocked.is_none()).then(|| {
            probed(
                "org-panel-message",
                action_pill("org-panel-message", t!("bots.message").to_string(), true).on_click(cx.listener(move |this, _, _, cx| this.go(Page::Direct(id.clone()), cx))),
            )
        });
        let muted = |text: String| div().text_size(px(13.0)).text_color(theme.muted_foreground).truncate().child(text);
        let head = div()
            .flex()
            .items_center()
            .gap_3()
            .child(crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 44.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).truncate().child(fox.name.clone()))
                    .child(muted(who))
                    .children(agent.map(|agent| muted(t!("org.runs_on", agent = self.agent_label(&agent)).into_owned()))),
            );
        let actions = div()
            .flex()
            .items_center()
            .gap_2()
            .children(message)
            .child(probed(
                "org-panel-profile",
                action_pill("org-panel-profile", t!("org.open_profile").to_string(), false).on_click(cx.listener(move |this, _, _, cx| {
                    this.co.worker_tab = crate::shell::pages::bot_page::BotTab::Profile;
                    this.go(Page::Worker(profile.clone()), cx)
                })),
            ))
            .when(!fox.pending, |this| this.child(div().ml_auto().child(self.org_menu(None, company, fox, 1.0, cx))));

        let live = live_tasks(fox, company);
        let count = live.len();
        let cards: Vec<AnyElement> = live.into_iter().enumerate().map(|(ix, item)| self.org_live_task(company, item, ix, now, theme, cx)).collect();

        let day = today(fox, company, now);
        // Just moved: its reporting line and history stand where its tasks and day were.
        let undo = self.co.org_undo.as_ref().filter(|undo| undo.id == fox.id);
        let just_moved = undo.is_some();
        let moved = undo.map(|undo| self.org_moved_body(company, fox, undo, theme, cx));
        let month = match day.limit {
            Some(limit) => t!("org.month_of", spent = dollars(day.month), limit = dollars(limit)).into_owned(),
            None => dollars(day.month),
        };

        probed(
            "org-panel",
            div()
                .id("org-panel")
                .flex_none()
                .w(px(PANEL_W))
                .h_full()
                .overflow_y_scroll()
                .border_l_1()
                .border_color(line_color())
                .p(px(crate::shell::templates::companies::PANEL_PAD))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(head)
                .child(actions)
                .child(div().h(px(1.0)).my(px(2.0)).bg(line_color()))
                .when_some(moved, |this, moved| this.children(moved))
                .when(!just_moved, |this| this.child(self.org_panel_day(count, cards, day, month, theme)))
        )
    }

    /// The panel's live tasks and the bot's day.
    fn org_panel_day(&self, count: usize, cards: Vec<AnyElement>, day: Today, month: String, theme: &Theme) -> Div {
        let row = |label: String, value: String| {
            div()
                .flex()
                .text_size(px(13.0))
                .child(div().flex_none().w(px(110.0)).text_color(theme.foreground).child(label))
                .child(div().min_w_0().text_color(theme.foreground).child(value))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(section(t!("org.live_tasks").to_string(), Some(count), theme))
            .when(cards.is_empty(), |this| this.child(div().text_size(px(13.0)).text_color(theme.muted_foreground).child(t!("org.no_live_tasks").to_string())))
            .children(cards)
            .child(section(t!("org.today").to_string(), None, theme).mt(px(4.0)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(probed("org-today-done", row(t!("org.done").into_owned(), crate::i18n::count(day.done, "org.tasks"))))
                    .child(probed(
                        "org-today-runs",
                        row(t!("org.runs").into_owned(), if day.runs == 0 { "0".into() } else { format!("{} · {}", day.runs, duration(day.secs)) }),
                    ))
                    .child(probed("org-today-spend", row(t!("org.spend").into_owned(), dollars(day.spend))))
                    .child(probed("org-today-month", row(t!("org.this_month").into_owned(), month))),
            )
    }

    /// One live task in the panel: its title and id, its state on one line, a question it
    /// asks, and its buttons.
    fn org_live_task(&self, company: &CompanyView, item: LiveTask, ix: usize, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let short_id = |project: &str, key: &str| {
            company
                .task_rows()
                .filter(|row| company.projects.get(row.project).is_some_and(|p| p.id == project))
                .filter_map(|row| row.task.as_ref())
                .find(|task| task.key == key)
                .and_then(|task| task.id.clone())
        };
        let title_row = |title: String, id: Option<String>| {
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .min_w_0()
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(gpui::rgb(0xf6f5f4)).child(title))
                .children(id.map(|id| crate::shell::atoms::task_key::task_key(id, px(12.0)).text_color(gpui::rgb(0x8e8d91))))
        };
        let state_row = |glyph: Glyph, text: String| {
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .min_w_0()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if glyph.quiet() { theme.muted_foreground } else { glyph.color(theme) })
                .child(glyph_mark(glyph, 12.0, format!("org-live-glyph-{ix}"), theme, cx))
                .child(div().min_w_0().truncate().child(text))
        };
        let card = div()
            .id(("org-live", ix))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(11.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(line_color())
            .bg(node_bg());
        let card = match item {
            LiveTask::Mail(mail) => {
                let asked = loomfox_core::time::parse_rfc3339(&mail.at).map(|at| t!("org.needs_you_asked", ago = crate::i18n::ago(at, now)).into_owned());
                let reply = mail.clone();
                let answer = probed(
                    format!("org-live-{ix}-answer"),
                    action_pill(("org-live-answer", ix), t!("needs.answer").to_string(), true).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.need_action(NeedAction::Reply(reply.clone()), window, cx)
                    })),
                );
                // A card's few lines: plain words, cut short; the reply page shows it whole.
                let body = crate::shell::organisms::markdown::clip(&crate::shell::organisms::markdown::plain_line(&mail.body), 280);
                card.child(title_row(mail_title(mail), None))
                    .child(state_row(Glyph::NeedsYou, asked.unwrap_or_else(|| Glyph::NeedsYou.label().to_string())))
                    .when(!body.is_empty() && body != mail_title(mail), |this| {
                        this.child(div().text_size(px(13.5)).line_height(px(19.5)).text_color(brand::cream()).child(body))
                    })
                    .child(div().flex().gap(px(6.0)).child(answer))
                    .into_any_element()
            },
            LiveTask::Run(run) => {
                let glyph = Glyph::of(&run.state);
                let what = run.task.clone().or_else(|| run.detail.as_deref().map(crate::shell::organisms::markdown::plain_line)).unwrap_or_else(|| run.project.clone());
                let id = run.task_key.as_deref().and_then(|key| short_id(&run.project, key));
                let question = match &run.state {
                    TaskState::NeedsYou { question, .. } if !question.is_empty() => {
                        Some(crate::shell::organisms::markdown::clip(&crate::shell::organisms::markdown::plain_line(question), 280))
                    },
                    _ => None,
                };
                let state = match &run.state {
                    TaskState::NeedsYou { since, .. } => t!("org.needs_you_asked", ago = crate::i18n::ago(*since, now)).into_owned(),
                    _ => [Some(crate::i18n::state_line(&run.state, now)), run_branch(company, run), Some(duration(now.saturating_sub(run.started)))]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" · "),
                };
                let answering = self.co.org_answer.as_ref().filter(|(file, _)| *file == run.file).map(|(_, input)| input.clone());
                let mut buttons: Vec<AnyElement> = Vec::new();
                if answering.is_none() {
                    for (n, (label, action)) in run_need_actions(run, now).into_iter().enumerate() {
                        // A question on a task is answered here; the answer goes to its chat and its session.
                        let inline = (label.as_ref() == t!("needs.answer") || label.as_ref() == t!("needs.reply")) && run.task_key.is_some() && matches!(action, NeedAction::Answer(_));
                        let file = run.file.clone();
                        let button = action_pill(SharedString::from(format!("org-live-{ix}-{n}")), label.clone(), n == 0 && label.as_ref() != t!("activity.open_terminal")).on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                if inline {
                                    let input = cx.new(|cx| TextInput::new(cx).placeholder(t!("co.your_answer").to_string()));
                                    window.focus(&input.focus_handle(cx), cx);
                                    this.co.org_answer = Some((file.clone(), input));
                                    this.co.org_notice = None;
                                    cx.notify();
                                } else {
                                    this.need_action(action.clone(), window, cx);
                                }
                            },
                        ));
                        let name = if inline { format!("org-answer-{ix}") } else { format!("org-live-{ix}-{}", label.to_lowercase().replace(' ', "-")) };
                        buttons.push(probed(name, button));
                    }
                }
                let task = run.task_key.clone().map(|key| (run.project.clone(), key));
                card.child(title_row(what, id))
                    .child(state_row(glyph, state))
                    .children(question.map(|question| {
                        div().text_size(px(13.5)).line_height(px(19.5)).text_color(brand::cream()).child(question)
                    }))
                    .children(answering.map(|input| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(probed("org-answer-text", div().id("org-answer-box").w_full().on_click(|_, _, cx| cx.stop_propagation()).child(input)))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(probed(
                                        "org-answer-send",
                                        Button::new("org-answer-send", t!("co.send").to_string()).size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.send_org_answer(cx)
                                        })),
                                    ))
                                    .child(Button::new("org-answer-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.co.org_answer = None;
                                            cx.notify();
                                        }),
                                    )),
                            )
                    }))
                    .when(!buttons.is_empty(), |this| this.child(div().flex().flex_wrap().gap(px(6.0)).children(buttons)))
                    .when_some(self.co.org_notice.clone().filter(|_| run.needs_you || run.task_key.is_some()).filter(|_| ix == 0), |this, notice| {
                        this.child(probed("org-answer-notice", div().text_xs().text_color(theme.muted_foreground).child(notice)))
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some((project, key)) = &task {
                            this.open_task_page(project, key, window, cx);
                        }
                    }))
                    .into_any_element()
            },
            LiveTask::Task { project, task } => {
                // Its live state, as its card, Home and the approval pages show it.
                let live = crate::shell::organisms::home_work::row_state(company, task, now);
                let (glyph, state) = match task.status {
                    TaskStatus::Review => (Glyph::Review, t!("org.review_waiting", who = reviewer_name(company, project, task)).into_owned()),
                    _ if !task.deps.is_empty() && matches!(live, loomfox_core::task_state::TaskState::Queued) => {
                        (Glyph::Queued, t!("org.queued_after", deps = task.deps.join(", ")).into_owned())
                    },
                    _ => (Glyph::of(&live), crate::shell::molecules::task_state::badge_word(&live).to_string()),
                };
                let state = match &task.branch {
                    Some(branch) if task.status != TaskStatus::Review => format!("{state} · {branch}"),
                    _ => state,
                };
                let (open_project, key) = (project.to_string(), task.key.clone());
                let review = (task.status == TaskStatus::Review).then(|| {
                    let (project, key) = (open_project.clone(), key.clone());
                    probed(
                        format!("org-live-{ix}-review"),
                        action_pill(("org-live-review", ix), t!("needs.review").to_string(), true).on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_task_page(&project, &key, window, cx)
                        })),
                    )
                });
                card.child(title_row(task.title.clone(), task.id.clone()))
                    .child(state_row(glyph, state))
                    .when_some(review, |this, review| this.child(div().flex().child(review)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.open_task_page(&open_project, &key, window, cx)))
                    .into_any_element()
            },
        };
        crate::shell::templates::companies::probed_wide(format!("org-live-{ix}"), card)
    }

    /// Sends the answer written in the panel: into its task's chat (taking a block on you off),
    /// then typed into the session that asked, as the task page does.
    pub(in crate::shell) fn send_org_answer(&mut self, cx: &mut Context<Self>) {
        let Some((file, input)) = self.co.org_answer.clone() else { return };
        let text = input.read(cx).text().trim().to_string();
        if text.is_empty() {
            self.co.error = Some(t!("co.write_answer").into_owned());
            cx.notify();
            return;
        }
        let Some(company) = self.current_company() else { return };
        let Some(run) = company.home.runs.iter().find(|run| run.file == file).cloned() else {
            self.co.org_answer = None;
            self.co.error = Some(t!("org.session_gone").into_owned());
            cx.notify();
            return;
        };
        let saved = match (&run.task_key, company.projects.iter().find(|project| project.id == run.project)) {
            (Some(key), Some(project)) => {
                let project = loomfox_core::Project::open(project.path.clone());
                let foxes: Vec<String> = company.profiles.iter().map(|fox| fox.id.clone()).collect();
                loomfox_core::task::get(&project, &foxes, key).and_then(|task| {
                    loomfox_core::task::post(&project, &task, GOD, &text)?;
                    let on_you = task.blocked.as_ref().is_some_and(|blocked| matches!(blocked.by.as_str(), "you" | GOD));
                    if on_you {
                        loomfox_core::task::set_blocked(&project, &task, None)?;
                    }
                    Ok(())
                })
            },
            _ => Err(t!("org.no_task_for_answer").into_owned()),
        };
        match saved {
            Ok(()) => {
                self.co.org_answer = None;
                self.co.error = None;
                self.co.org_notice = Some(crate::shell::pages::task_page::deliver_answer(&run, &text));
            },
            Err(error) => self.co.error = Some(error),
        }
        self.reload(cx);
        cx.notify();
    }

    /// The latest workflow run under the chart: its name, where it stands and when it runs,
    /// then each step with who does it and how far it got.
    pub(in crate::shell) fn org_workflow_strip(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (workflow, run) = strip_run(company)?;
        let now = loomfox_core::time::now_secs();
        let cells = step_cells(workflow, run.map(|(_, run)| run), company, now);
        let status = match run {
            Some((_, run)) => {
                let glyph = strip_glyph(run, &cells);
                glyph_badge(glyph, glyph.label(), "org-wf-status", theme, cx)
            },
            None => glyph_badge(Glyph::Queued, t!("org.not_run_yet").to_string(), "org-wf-status", theme, cx),
        };
        let meta = [
            run.map(|(n, run)| match weekday_hm(&run.started) {
                Some(at) => t!("org.run_started", n = n, at = at).into_owned(),
                None => t!("org.run_n", n = n).into_owned(),
            }),
            Some(crate::shell::organisms::workflow_status::when_label(&workflow.when)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let shown = workflow.clone();
        let steps = cells.into_iter().enumerate().map(|(ix, cell)| {
            let face = match &cell.fox {
                Some(id) => {
                    let portrait = company.profile(id).and_then(|fox| fox.portrait.clone());
                    crate::shell::molecules::foxes::fox_avatar(&cell.who, portrait.as_ref(), 18.0)
                },
                None => self.user_avatar(18.0, theme),
            };
            let who = if cell.fox.is_none() { t!("org.review_gate").into_owned() } else { cell.who };
            let (note, color) = match cell.glyph {
                Glyph::Done => (cell.note, theme.foreground),
                glyph if glyph.quiet() => (if cell.note.is_empty() { glyph.label().to_string() } else { cell.note }, theme.muted_foreground),
                glyph => (cell.note, glyph.color(theme)),
            };
            div().flex_1().min_w_0().child(crate::shell::templates::companies::probed_wide(
                format!("org-wf-step-{ix}"),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .px(px(11.0))
                    .py(px(9.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(line_color())
                    .bg(node_bg())
                    .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).truncate().child(cell.title))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .min_w_0()
                            .child(face)
                            .child(div().min_w_0().text_size(px(12.5)).text_color(theme.muted_foreground).truncate().child(who)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .min_w_0()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color)
                            .child(glyph_mark(cell.glyph, 12.0, format!("org-wf-glyph-{ix}"), theme, cx))
                            .child(div().min_w_0().truncate().child(note)),
                    ),
            ))
        });
        Some(crate::shell::templates::companies::probed_wide(
            "org-wf-strip",
            div()
                .flex_none()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .p(px(16.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(line_color())
                .bg(brand::panel())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .min_w_0()
                        .child(probed(
                            "org-wf-name",
                            div()
                                .id("org-wf-name")
                                .flex_none()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(brand::cream())
                                .cursor_pointer()
                                .hover(|this| this.text_color(brand::apricot()))
                                .child(workflow.name.clone())
                                .on_click(cx.listener(move |this, _, window, cx| this.wf_open(shown.clone(), window, cx))),
                        ))
                        .child(status)
                        .child(div().flex_1().min_w_0().flex().justify_end().child(div().min_w_0().text_size(px(12.5)).text_color(theme.muted_foreground).truncate().child(meta))),
                )
                .child(div().flex().gap(px(10.0)).children(steps)),
        ))
    }
}

/// The shape a run shows on the strip: the step it is on when that step was cut off, failed,
/// stopped or asks you, else the run's own.
pub(in crate::shell) fn strip_glyph(run: &Run, cells: &[StepCell]) -> Glyph {
    match cells.get(run.step).map(|cell| cell.glyph) {
        Some(glyph @ (Glyph::Interrupted | Glyph::NeedsYou | Glyph::Failed | Glyph::Stopped)) if !run.status.finished() => glyph,
        _ => Glyph::of_run(run.status),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use loomfox_core::fox::GOD;
    use loomfox_core::task::TaskStatus;
    use loomfox_core::task_state::TaskState;
    use loomfox_core::workflow::{Step, Who, Workflow};
    use loomfox_core::workflow_run::{Run, Status, StepRun};

    use super::{LiveTask, NodeLine, Standing, live_tasks, node_line, selected_worker, standing_counts, step_cells, strip_glyph, today};
    use crate::data::{CompanyView, DayRuns, FoxView, ProjectView, RunView, TaskRow, WorktreeRow};
    use crate::shell::atoms::glyphs::Glyph;

    fn fox(id: &str, reports_to: &str) -> FoxView {
        FoxView { id: id.into(), name: id.into(), reports_to: reports_to.into(), ..FoxView::default() }
    }

    fn run(fox: &str, task: &str, state: TaskState, now: u64) -> RunView {
        let file = PathBuf::from(format!("/Users/ren/loomfox/sessions/{fox}-{task}.jsonl"));
        RunView {
            file: file.clone(),
            worktree: None,
            fox: Some(fox.into()),
            project: "booking".into(),
            task: Some(format!("Task {task}")),
            task_key: Some(task.into()),
            agent: "claude".into(),
            started: now - 600,
            last: now - 60,
            needs_you: state.face(now).needs_you,
            state,
            reachable: true,
            detail: None,
            usd: 0.0,
            status: Some(TaskStatus::Doing),
            session: loomfox_core::usage::Session { file, ..Default::default() },
            open_jobs: Vec::new(),
        }
    }

    fn task(fox: &str, key: &str, status: TaskStatus, updated: &str) -> WorktreeRow {
        WorktreeRow {
            project: 0,
            kind: loomfox_core::WorktreeKind::Linked,
            fox: Some(fox.into()),
            label: String::new(),
            path: PathBuf::from("/Users/ren/loomfox/booking"),
            exists: true,
            task: Some(TaskRow {
                key: key.into(),
                n: key.parse().ok(),
                id: Some(format!("KTS-{key}")),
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
                updated: updated.into(),
                pr: None,
                merges_on_github: false,
                merged: None,
                archived: false,
                labels: Vec::new(),
            }),
        }
    }

    /// Kitsune Studio: one bot in each standing.
    fn studio(now: u64) -> CompanyView {
        let mut ash = fox("ash", "reed");
        ash.paused_reason = Some("You paused Ash".into());
        let mut company = CompanyView {
            projects: vec![ProjectView {
                id: "booking".into(),
                name: "booking".into(),
                path: PathBuf::from("/Users/ren/loomfox/booking"),
                repo: None,
                external: None,
                hidden: false,
                hooks_off: false,
                icon: None,
                editor: None,
                lead: None,
                detached: None,
            }],
            profiles: vec![
                ash,
                fox("bram", "ash"),
                fox("fern", "ash"),
                fox("piper", "reed"),
                fox("reed", GOD),
                fox("scout", "piper"),
                fox("wren", "piper"),
            ],
            folder_rows: Vec::new(),
            rows: vec![
                task("fern", "1", TaskStatus::Doing, ""),
                task("fern", "2", TaskStatus::Review, ""),
                task("fern", "3", TaskStatus::Todo, ""),
                task("reed", "8", TaskStatus::Review, ""),
            ],
            ..CompanyView::default()
        };
        company.home.runs = vec![
            run("fern", "1", TaskState::Working { detail: None }, now),
            run("scout", "4", TaskState::NeedsYou { question: "Ship or hold?".into(), since: now - 180 }, now),
            run("bram", "6", TaskState::Interrupted { since: now - 360 }, now),
            run("wren", "7", TaskState::Failed { why: "exit 1".into(), since: now - 600 }, now),
        ];
        company
    }

    #[test]
    fn each_node_says_what_its_bot_is_on_in_one_line() {
        let company = studio(loomfox_core::time::now_secs());
        let line = |id: &str| node_line(company.profile(id).unwrap(), &company);
        let title = |id: &str| company.home.runs.iter().find(|run| run.fox.as_deref() == Some(id)).and_then(|run| run.task.clone()).unwrap();
        // A live session: its shape and what it works on.
        assert_eq!(line("fern"), NodeLine { glyph: Some(Glyph::Working), text: title("fern") });
        assert_eq!(line("scout").glyph, Some(Glyph::NeedsYou));
        assert_eq!(line("bram").glyph, Some(Glyph::Interrupted));
        assert_eq!(line("wren"), NodeLine { glyph: Some(Glyph::Failed), text: title("wren") });
        // No session: a task in review, a pause, or nothing.
        let reed = line("reed");
        assert_eq!(reed.glyph, Some(Glyph::Review));
        assert!(!reed.text.is_empty() && reed.text != "Idle");
        assert_eq!(line("ash"), NodeLine { glyph: Some(Glyph::Paused), text: "Paused".into() });
        assert_eq!(line("piper"), NodeLine { glyph: Some(Glyph::Idle), text: "Idle".into() });
    }

    #[test]
    fn a_question_mailed_to_you_shows_the_bot_needs_you() {
        let mut company = studio(loomfox_core::time::now_secs());
        let mail = |from: &str, kind: loomfox_core::mail::Kind, subject: &str| loomfox_core::mail::Mail {
            id: "m1".into(),
            from: format!("worker:{from}"),
            from_name: from.into(),
            to: GOD.into(),
            kind,
            subject: subject.into(),
            body: "Keep it, or stop it at 6pm?".into(),
            reply_to: None,
            task: None,
            interrupt: false,
            answered: false,
            at: "2026-12-12T05:00:00Z".into(),
            file: PathBuf::new(),
        };
        company.home.mail = vec![
            mail("piper", loomfox_core::mail::Kind::Question, "Keep the dev server up overnight?"),
            mail("reed", loomfox_core::mail::Kind::Message, "FYI"),
        ];
        let piper = company.profile("piper").unwrap();
        assert_eq!(node_line(piper, &company), NodeLine { glyph: Some(Glyph::NeedsYou), text: "Keep the dev server up overnight?".into() });
        assert_eq!(super::standing(piper, &company), Standing::NeedsYou);
        assert!(matches!(live_tasks(piper, &company).first(), Some(LiveTask::Mail(_))));
        // A plain message isn't a question waiting on you.
        assert_eq!(super::standing(company.profile("reed").unwrap(), &company), Standing::Review);
        // A session asking you speaks first; one only working gives way to the question.
        company.home.mail[0].from = "worker:fern".into();
        assert_eq!(node_line(company.profile("fern").unwrap(), &company).glyph, Some(Glyph::NeedsYou));
        assert_eq!(node_line(company.profile("fern").unwrap(), &company).text, "Keep the dev server up overnight?");
    }

    #[test]
    fn the_strip_counts_each_bot_once_by_what_it_is_doing() {
        let company = studio(loomfox_core::time::now_secs());
        assert_eq!(
            standing_counts(&company),
            [
                (Standing::Working, 1),
                (Standing::NeedsYou, 1),
                (Standing::Interrupted, 1),
                (Standing::Failed, 1),
                (Standing::Review, 1),
                (Standing::Paused, 1),
                (Standing::Idle, 1),
            ]
        );
    }

    #[test]
    fn the_panel_shows_the_picked_bot_else_the_one_that_needs_you() {
        let company = studio(loomfox_core::time::now_secs());
        let id = |picked: Option<&str>| selected_worker(picked, &company).map(|fox| fox.id.clone());
        assert_eq!(id(None).as_deref(), Some("scout"));
        assert_eq!(id(Some("piper")).as_deref(), Some("piper"));
        assert_eq!(id(Some("gone")).as_deref(), Some("scout"), "a bot no longer there falls back");
        assert_eq!(selected_worker(None, &CompanyView::default()).map(|fox| fox.id.clone()), None);
    }

    #[test]
    fn live_tasks_are_sessions_then_open_tasks_without_one() {
        let company = studio(loomfox_core::time::now_secs());
        let fern = company.profile("fern").unwrap();
        let keys: Vec<String> = live_tasks(fern, &company)
            .into_iter()
            .map(|item| match item {
                LiveTask::Mail(mail) => format!("mail {}", mail.id),
                LiveTask::Run(run) => format!("run {}", run.task_key.clone().unwrap_or_default()),
                LiveTask::Task { task, .. } => format!("task {}", task.key),
            })
            .collect();
        // Task 1 shows once, as its session.
        assert_eq!(keys, ["run 1", "task 2", "task 3"]);
    }

    #[test]
    fn today_counts_what_was_finished_run_and_spent_today() {
        let now = loomfox_core::time::now_secs();
        let mut company = studio(now);
        let stamp = |at: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at));
        company.rows.push(task("fern", "9", TaskStatus::Done, &stamp(now)));
        company.rows.push(task("fern", "10", TaskStatus::Done, &stamp(now - 3 * 86_400)));
        company.home.runs_today.insert("fern".into(), DayRuns { runs: 5, secs: 72 * 60, usd: 0.75 });
        company.home.spend_by_fox.insert("fern".into(), 2.4);
        let mut fern = company.profile("fern").unwrap().clone();
        fern.budget = Some(loomfox_core::Budget {
            limit: 1000,
            used: 240,
            soft_pct: 80,
            on_limit: loomfox_core::usage::OnLimit::KeepGoing,
            extra: 0,
        });
        let day = today(&fern, &company, now);
        assert_eq!((day.done, day.runs, day.secs, day.spend, day.month), (1, 5, 72 * 60, 0.75, 2.4));
        assert_eq!(day.limit, Some(10.0));
        assert_eq!(super::duration(day.secs), "1h 12m");
    }

    #[test]
    fn the_workflow_strip_follows_each_step_of_the_run() {
        let now = loomfox_core::time::now_secs();
        let company = studio(now);
        let step = |title: &str, who: Who| Step { title: title.into(), rule: String::new(), who };
        let workflow = Workflow {
            name: "Weekly episode".into(),
            steps: vec![
                step("Script", Who::Worker { id: "piper".into() }),
                step("Thumbnails", Who::Worker { id: "wren".into() }),
                step("Edit", Who::Worker { id: "bram".into() }),
                step("You approve", Who::You),
            ],
            ..Workflow::default()
        };
        let run = Run {
            started: "2026-12-07T00:00:00Z".into(),
            status: Status::Running,
            step: 1,
            project: Some("booking".into()),
            steps: vec![
                StepRun { step: 0, worker: Some("piper".into()), started: "2026-12-07T00:00:00Z".into(), ended: Some("2026-12-07T00:40:00Z".into()), ..StepRun::default() },
                StepRun { step: 1, worker: Some("wren".into()), started: "2026-12-07T00:40:00Z".into(), ..StepRun::default() },
            ],
            ..Run::default()
        };
        let cells = step_cells(&workflow, Some(&run), &company, now);
        let glyphs: Vec<Glyph> = cells.iter().map(|cell| cell.glyph).collect();
        assert_eq!(glyphs, [Glyph::Done, Glyph::Failed, Glyph::Queued, Glyph::Queued]);
        assert!(cells[0].note.starts_with("Done "), "{}", cells[0].note);
        assert_eq!(cells[1].note, "Failed 10m ago");
        // The strip's badge says the step that went wrong, not just "Working".
        assert_eq!(strip_glyph(&run, &cells), Glyph::Failed);
        assert_eq!((cells[3].who.as_str(), cells[3].fox.as_deref()), ("You", None));
        // A session the worker had going before the step began is another task's.
        let later = Run { steps: vec![run.steps[0].clone(), StepRun { started: loomfox_core::time::rfc3339(std::time::SystemTime::now()), ..run.steps[1].clone() }], ..run.clone() };
        assert_eq!(step_cells(&workflow, Some(&later), &company, now)[1].glyph, Glyph::Working);
        // You declined the last step: it ended, but it isn't done.
        let declined = Run {
            status: Status::Stopped,
            step: 3,
            steps: vec![run.steps[0].clone(), StepRun { ended: Some("2026-12-07T01:00:00Z".into()), ..run.steps[1].clone() }, StepRun { step: 2, worker: Some("bram".into()), started: "2026-12-07T01:00:00Z".into(), ended: Some("2026-12-07T02:00:00Z".into()), ..StepRun::default() }, StepRun { step: 3, approval: Some(4), started: "2026-12-07T02:00:00Z".into(), ended: Some("2026-12-07T03:00:00Z".into()), ..StepRun::default() }],
            ..run.clone()
        };
        let cells = step_cells(&workflow, Some(&declined), &company, now);
        assert_eq!(cells.iter().map(|cell| cell.glyph).collect::<Vec<_>>(), [Glyph::Done, Glyph::Done, Glyph::Done, Glyph::Stopped]);
        assert_eq!(strip_glyph(&declined, &cells), Glyph::of_run(Status::Stopped));
        let never = step_cells(&workflow, None, &company, now);
        assert!(never.iter().all(|cell| cell.glyph == Glyph::Queued && cell.note.is_empty()));
    }
}
