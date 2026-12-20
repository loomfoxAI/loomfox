//! The Workflows list and how runs stand: filter chips, each workflow's schedule, this run's
//! steps, last and next run and its On switch, templates and "Ask <lead> to set one up" (the
//! Workflows board); with a run open, the run status board (each workflow's status and
//! progress, and the run's steps with the approval it waits on); and a saved workflow's This
//! run, Past runs and settings cards (the WorkflowDetail boards).

use gpui::{AnyElement, Context, Div, FontWeight, Hsla, Window, div, prelude::*, px};
use loomfox_core::approval::{Approval, Status as Decision};
use loomfox_core::workflow::{Step, When, Who, Workflow};
use loomfox_core::workflow_run::{self, Run, Status, StepRun, StepState};

use crate::data::CompanyView;
use crate::shell::organisms::org_side::{PANEL_W, StepCell, action_pill, step_cells, strip_glyph};
use crate::shell::molecules::task_state::glyph_badge;
use crate::shell::{Shell, glyph_mark};
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::organisms::workflow_chart::step_number;
use crate::shell::organisms::workflow_chat::{lead_of, role_label};
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::workflows::{panel, who_label};
use crate::shell::templates::companies::{Page, page_scroll, probed_wide};
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, CIRCLE_HELP, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::Dialog;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::{Align, Side};
use crate::ui::switch::Switch;

/// The Workflows table's columns: the workflow, its status and its progress (the steps take
/// the rest).
const NAME_W: f32 = 172.0;
/// The narrowest the workflow column gets when the side panel squeezes the table.
const NAME_MIN_W: f32 = 120.0;
const STATUS_W: f32 = 112.0;
const PROGRESS_W: f32 = 92.0;
/// The ⋯ at the end of a row.
const MENU_W: f32 = 28.0;

/// Seconds since the Unix epoch of an RFC 3339 stamp.
/// How many past runs a workflow's page lists before All.
const PAST_RUNS: usize = 5;
/// How many past runs the side panel lists; Open shows the rest.
const PANEL_PAST_RUNS: usize = 3;

fn secs(stamp: &str) -> Option<u64> {
    loomfox_core::time::parse_rfc3339(stamp)
}

/// Dollars as the pages show them: "$0.40".
/// `2026-12-08` as "Dec 8".
fn month_day(date: &str) -> String {
    
    let mut parts = date.split('-').skip(1).filter_map(|part| part.parse::<usize>().ok());
    match (parts.next(), parts.next()) {
        (Some(month @ 1..=12), Some(day)) => { let key = format!("time.month_{month}"); t!("time.month_day", month = t!(&key), day = day).into_owned() },
        _ => date.to_string(),
    }
}

fn usd(amount: f64) -> String {
    format!("${amount:.2}")
}

/// A run's word for how it stands, the task-state token's: "Working", "Needs you", "Paused",
/// "Done", "Stopped", "Failed".
pub(in crate::shell) fn status_word(status: Status) -> String {
    Glyph::of_run(status).label().to_string()
}

/// A run's colour: its task-state shape's (a quiet one's words stay muted).
fn status_color(status: Status, theme: &Theme) -> Hsla {
    let glyph = Glyph::of_run(status);
    if glyph.quiet() { theme.muted_foreground } else { glyph.color(theme) }
}

/// A past run's row: "#3", how it ended, how long it took and what it cost or why it stopped,
/// and when.
fn past_run_row(runs: &[Run], run: &Run, company: &CompanyView, now: u64, theme: &Theme) -> Div {
    let number = workflow_run::number(runs, &run.id).unwrap_or(0);
    let mut line = status_word(run.status);
    if let (Some(from), Some(to)) = (secs(&run.started), run.ended.as_deref().and_then(secs)) {
        line.push_str(&format!(" · {}", crate::i18n::age(to.saturating_sub(from).max(60))));
    }
    if run.status == Status::Done {
        if let Some(cost) = run_cost(run, company).filter(|cost| *cost > 0.0) {
            line.push_str(&format!(" · {}", usd(cost)));
        }
    } else if !run.reason.is_empty() {
        line.push_str(&format!(" · {}", run.reason.trim_end_matches('.')));
    }
    let when = run.ended.as_deref().or(Some(run.started.as_str())).and_then(secs).map(|then| loomfox_core::time::ago(then, now)).unwrap_or_default();
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_1()
        .child(div().w(px(36.0)).flex_none().text_sm().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(format!("#{number}")))
        .child(div().flex_1().min_w_0().text_sm().text_color(if run.status == Status::Done { theme.foreground } else { status_color(run.status, theme) }).child(line))
        .child(div().flex_none().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(when))
}

/// A step's state as a task-state shape: Working, Needs you (a step for you), Paused (asking
/// about its budget or who takes it), Failed, Stopped, Done, Queued.
pub(in crate::shell) fn step_glyph(state: StepState) -> Glyph {
    match state {
        StepState::Done => Glyph::Done,
        StepState::Working => Glyph::Working,
        StepState::WaitingYou => Glyph::NeedsYou,
        StepState::Paused => Glyph::Paused,
        StepState::Failed => Glyph::Failed,
        StepState::Stopped => Glyph::Stopped,
        StepState::Queued => Glyph::Queued,
    }
}

/// A step's colour: its shape's, muted when quiet.
fn step_color(state: StepState, theme: &Theme) -> Hsla {
    let glyph = step_glyph(state);
    if glyph.quiet() { theme.muted_foreground } else { glyph.color(theme) }
}

/// One step's line in a run: "Done in 6m", "Working · 12m", "Needs you · waiting 8m",
/// "Queued · will land in Needs you"; "Not reached" once the run has ended (`over`: stopped or
/// failed) before it, so nothing promises Needs you.
pub(in crate::shell) fn step_text(state: StepState, took: Option<&StepRun>, who: &Who, over: bool, now: u64) -> String {
    let started = took.and_then(|step| secs(&step.started));
    let since = || started.map(|then| crate::i18n::age(now.saturating_sub(then)));
    match state {
        StepState::Done => match (started, took.and_then(|step| step.ended.as_deref()).and_then(secs)) {
            (Some(from), Some(to)) => t!("wf.done_in", time = crate::i18n::age(to.saturating_sub(from).max(60))).into_owned(),
            _ => Glyph::Done.label().to_string(),
        },
        StepState::Working => since().map(|age| t!("wf.working_age", age = age).into_owned()).unwrap_or_else(|| Glyph::Working.label().to_string()),
        StepState::WaitingYou => since().map(|age| t!("wf.needs_you_waiting", age = age).into_owned()).unwrap_or_else(|| Glyph::NeedsYou.label().to_string()),
        StepState::Paused => t!("wf.paused_asking").to_string(),
        StepState::Failed => Glyph::Failed.label().to_string(),
        StepState::Stopped => Glyph::Stopped.label().to_string(),
        StepState::Queued if over => t!("wf.not_reached").to_string(),
        StepState::Queued if *who == Who::You => t!("wf.queued_you").to_string(),
        StepState::Queued => Glyph::Queued.label().to_string(),
    }
}

/// Whether step `ix` is next: queued, right after the step a still-going run is on.
pub(in crate::shell) fn is_next(states: &[StepState], ix: usize) -> bool {
    ix > 0 && states.get(ix) == Some(&StepState::Queued) && matches!(states[ix - 1], StepState::Working | StepState::WaitingYou | StepState::Paused)
}

/// A step's line in a run, as [`step_text`] says it, except that the next step (one for a bot)
/// says whom it waits for: "Queued · waits for Fern".
fn run_step_text(states: &[StepState], ix: usize, run: &Run, workflow: &Workflow, company: &CompanyView, now: u64) -> String {
    let step = &workflow.steps[ix];
    match ix.checked_sub(1).and_then(|prev| workflow.steps.get(prev)).filter(|_| step.who != Who::You && is_next(states, ix)) {
        Some(prev) => t!("wf.queued_waits", who = who_name(prev, took(run, ix - 1), company)).into_owned(),
        None => step_text(states[ix], took(run, ix), &step.who, run.status.finished(), now),
    }
}

/// Who does a step, by name: "you", the bot who took it, else its bot or choice.
fn who_name(step: &Step, taken: Option<&StepRun>, company: &CompanyView) -> String {
    match (&step.who, taken.and_then(|step| step.worker.as_deref())) {
        (Who::You, _) => t!("wf.you").to_string(),
        (_, Some(worker)) => company.profile(worker).map(|fox| fox.name.clone()).unwrap_or_else(|| worker.to_string()),
        (who, None) => who_label(who, company),
    }
}

/// The last time run `run` took step `ix` (a step sent back is taken again).
fn took(run: &Run, ix: usize) -> Option<&StepRun> {
    run.steps.iter().rev().find(|step| step.step == ix)
}

/// A weekday as stored ("monday") in the app's language: "Monday", "월요일".
pub(in crate::shell) fn day_word(day: &str) -> String {
    match loomfox_core::workflow::DAYS.iter().position(|name| *name == day) {
        Some(ix) => {
            let key = format!("import.when.weekday_{ix}");
            t!(&key).into_owned()
        },
        None => day.to_string(),
    }
}

/// A day of the month as `wf.monthly` takes it: "1st" in English, the plain number elsewhere
/// (Korean writes "1일").
fn nth(day: u8) -> String {
    if &*rust_i18n::locale() == "en" { loomfox_core::workflow::ordinal(day) } else { day.to_string() }
}

/// When a workflow runs, as its row says: "Every Monday 09:00", "Every day 02:00", "1st of
/// the month 08:00", "On demand".
pub(in crate::shell) fn when_line(when: &When) -> String {
    match when {
        When::Weekly { day, time } => t!("wf.every_weekly", day = day_word(day), time = time).into_owned(),
        When::Daily { time } => t!("wf.every_day", time = time).into_owned(),
        When::Monthly { day, time } => t!("wf.monthly", nth = nth(*day), time = time).into_owned(),
        When::Manual => t!("wf.on_demand").into_owned(),
    }
}

/// [`When::label`] in the app's language: "Mondays 09:00", "Daily 09:00", "1st of the month
/// 08:00", "Only when you run it".
pub(in crate::shell) fn when_label(when: &When) -> String {
    match when {
        When::Weekly { day, time } => t!("wf.weekly", day = day_word(day), time = time).into_owned(),
        When::Daily { time } => t!("wf.daily", time = time).into_owned(),
        When::Monthly { day, time } => t!("wf.monthly", nth = nth(*day), time = time).into_owned(),
        When::Manual => t!("wf.manual").into_owned(),
    }
}

/// [`When::runs_when`] in the app's language: "Mondays, 09:00", "Every day, 02:00", "1st of
/// the month, 08:00", "When you run it".
pub(in crate::shell) fn runs_when(when: &When) -> String {
    match when {
        When::Weekly { day, time } => t!("wf.runs_weekly", day = day_word(day), time = time).into_owned(),
        When::Daily { time } => t!("wf.runs_daily", time = time).into_owned(),
        When::Monthly { day, time } => t!("wf.runs_monthly", nth = nth(*day), time = time).into_owned(),
        When::Manual => t!("wf.runs_manual").into_owned(),
    }
}

/// [`Workflow::summary`] in the app's language: "4 steps · 3 bots and you".
pub(in crate::shell) fn summary_words(workflow: &Workflow) -> String {
    let steps = crate::i18n::count(workflow.steps.len(), "wf.steps");
    let bots = workflow.workers().len();
    let who = match (bots, workflow.asks_you()) {
        (0, true) => t!("wf.you").into_owned(),
        (0, false) => t!("wf.no_one").into_owned(),
        (n, true) => t!("wf.bots_and_you", bots = crate::i18n::count(n, "wf.bots")).into_owned(),
        (n, false) => crate::i18n::count(n, "wf.bots"),
    };
    format!("{steps} · {who}")
}

/// How far a run got, as the Progress column says: "Your review", "Step 2 of 5", "Exit 1 at
/// 02:04", "Dec 1 · 38m".
pub(in crate::shell) fn progress_text(run: &Run, steps: usize) -> String {
    let hm = |stamp: Option<&str>| stamp.and_then(secs).map(|at| loomfox_core::time::local(at).hm);
    match run.status {
        Status::WaitingYou => t!("wf.your_review").to_string(),
        Status::Done => {
            let started = secs(&run.started);
            match (started, run.ended.as_deref().and_then(secs)) {
                (Some(from), Some(end)) => {
                    format!("{} · {}", month_day(&loomfox_core::time::local(from).date), crate::i18n::age(end.saturating_sub(from).max(60)))
                },
                _ => Glyph::Done.label().to_string(),
            }
        },
        Status::Failed | Status::Stopped => {
            let mut why = run.reason.trim_end_matches('.').to_string();
            if let Some(first) = why.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            let why = if why.is_empty() { status_word(run.status) } else { why };
            match hm(run.ended.as_deref()) {
                Some(at) => t!("wf.at", why = why, at = at).into_owned(),
                None => why,
            }
        },
        _ => t!("wf.step_of", n = (run.step + 1).min(steps.max(1)), total = steps).into_owned(),
    }
}

/// Whether workflow `id` has a run under way (not done, stopped or failed).
pub(in crate::shell) fn live_run(company: &CompanyView, id: &str) -> bool {
    company.workflow_runs.get(id).is_some_and(|runs| under_way(runs))
}

fn under_way(runs: &[Run]) -> bool {
    runs.iter().any(|run| !run.status.finished())
}

/// Delete: workflow `id` of `company` (its runs `runs`) moves to `trash`, refused while a run
/// is under way.
pub(in crate::shell) fn delete_workflow(company: &std::path::Path, id: &str, runs: &[Run], trash: Option<&std::path::Path>) -> Result<(), String> {
    if under_way(runs) {
        return Err(t!("wf.under_way").into_owned());
    }
    let trash = trash.ok_or_else(|| t!("wf.no_trash").into_owned())?;
    loomfox_core::workflow::delete(company, id, trash)
}

/// After workflow `deleted` is gone: the status panel lets go of it, and whether it was the one
/// open on its own page (`open`), which then closes. Deleting another, from a row of the list,
/// leaves the open workflow alone.
pub(in crate::shell) fn after_delete(status: &mut Option<String>, open: &str, deleted: &str) -> bool {
    if status.as_deref() == Some(deleted) {
        *status = None;
    }
    open == deleted
}

/// The workflow the run panel shows until you pick one: the one whose latest run needs you
/// most (asks you, then failed or cut off, then working), else the first.
fn most_urgent(company: &CompanyView) -> Option<&Workflow> {
    let now = loomfox_core::time::now_secs();
    let rank = |workflow: &Workflow| {
        let Some(run) = company.workflow_runs.get(&workflow.id).and_then(|runs| runs.first()) else { return 5 };
        match strip_glyph(run, &step_cells(workflow, Some(run), company, now)) {
            Glyph::NeedsYou | Glyph::Stopped => 0,
            Glyph::Failed | Glyph::Interrupted => 1,
            Glyph::Working | Glyph::Monitoring => 2,
            Glyph::Paused => 3,
            _ => 4,
        }
    };
    company.workflows.iter().min_by_key(|workflow| rank(workflow))
}

/// What a run's steps spent this month, None when none of them has a known cost.
fn run_cost(run: &Run, company: &CompanyView) -> Option<f64> {
    let costs: Vec<f64> = run.steps.iter().filter_map(|step| step.dispatch).filter_map(|n| company.dispatch_usd.get(&n).copied()).collect();
    (!costs.is_empty()).then(|| costs.iter().sum())
}

fn step_cost(step: Option<&StepRun>, company: &CompanyView) -> Option<f64> {
    step.and_then(|step| step.dispatch).and_then(|n| company.dispatch_usd.get(&n).copied())
}

/// A run step's marker: a check when done, the step's number while on it or before.
fn step_dot(n: usize, state: StepState, theme: &Theme) -> Div {
    let base = div().size(px(20.0)).flex_none().rounded_full().flex().items_center().justify_center().text_size(px(10.0)).font_features(crate::tokens::fonts::numeric());
    // The task-state token's colour: amber working, orange needs you or stopped, red failed,
    // warm white done, grey paused and queued.
    let color = step_glyph(state).tint();
    match state {
        StepState::Done => base.bg(color.opacity(0.18)).child(icon(CHECK).size(px(11.0)).text_color(color)),
        StepState::Queued | StepState::Paused => base.border_1().border_color(theme.border).text_color(theme.muted_foreground).child(n.to_string()),
        StepState::Failed | StepState::Stopped => base.bg(color.opacity(0.2)).text_color(color).child(n.to_string()),
        StepState::Working | StepState::WaitingYou => base.bg(color).text_color(brand::ink()).child(n.to_string()),
    }
}

/// A step's state as its task-state glyph (still: the run list redraws, it doesn't spin).
fn state_glyph(state: StepState, _theme: &Theme) -> AnyElement {
    let glyph = step_glyph(state);
    gpui::svg().data(glyph.svg()).size(px(12.0)).flex_none().text_color(glyph.tint()).into_any_element()
}

/// Who a step's face shows: the worker who took it, its worker, or you; None for a worker
/// choice nobody has taken yet.
fn step_face(who: &Who, took: Option<&StepRun>, company: &CompanyView, theme: &Theme, size: f32) -> AnyElement {
    let worker = took.and_then(|step| step.worker.as_deref()).or(match who {
        Who::Worker { id } => Some(id.as_str()),
        _ => None,
    });
    match (who, worker) {
        (Who::You, _) => crate::shell::molecules::foxes::you_avatar(size, theme),
        (_, Some(id)) => {
            let fox = company.profiles.iter().find(|fox| fox.id == id);
            let name = fox.map(|fox| fox.name.as_str()).unwrap_or(id);
            crate::shell::molecules::foxes::fox_badge(name, fox.and_then(|fox| fox.portrait.as_ref()), size)
        },
        (_, None) => icon(CIRCLE_HELP).size(px(size)).text_color(theme.muted_foreground).into_any_element(),
    }
}

/// A workflow template: its name and line on the card, and what Describe it is filled with.
struct Template {
    name: &'static str,
    line: &'static str,
    describe: &'static str,
}

/// `{lead}` is the company's lead's name.
const TEMPLATES: [Template; 3] = [
    Template {
        name: "wf.tpl_review_name",
        line: "wf.tpl_review_line",
        describe: "wf.tpl_review_describe",
    },
    Template {
        name: "wf.tpl_incident_name",
        line: "wf.tpl_incident_line",
        describe: "wf.tpl_incident_describe",
    },
    Template {
        name: "wf.tpl_onboard_name",
        line: "wf.tpl_onboard_line",
        describe: "wf.tpl_onboard_describe",
    },
];

impl Shell {
    /// The Workflows page: every workflow with how its latest run stands, and the selected
    /// one's run on the right (the one that needs you most until you pick one).
    pub(in crate::shell) fn workflows_page(&self, company: &CompanyView, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let latest = |workflow: &Workflow| company.workflow_runs.get(&workflow.id).and_then(|runs| runs.first());

        if company.workflows.is_empty() {
            let lead = lead_of(company).map(|fox| (fox.id.clone(), fox.name.clone(), fox.portrait.clone()));
            let ask = lead.map(|(id, name, portrait)| {
                probed(
                    "wf-ask-lead",
                    Button::new("wf-ask-lead", t!("wf.ask_set_up", name = name).into_owned())
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .rounded_full()
                        .leading(crate::shell::molecules::foxes::fox_badge(&name, portrait.as_ref(), 16.0))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_direct_drafting(id.clone(), cx))),
                )
            });
            let empty = probed(
                "wf-empty",
                div().w_full().text_color(theme.muted_foreground).child(t!("wf.empty").to_string()),
            );
            let body = div().flex().flex_col().gap_6().max_w(px(1100.0)).child(empty).children(ask.map(|ask| div().flex().child(ask))).child(self.wf_templates(company, theme, cx));
            return div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(self.wf_header(t!("wf.header_line").to_string(), theme, cx))
                .child(page_scroll("workflows-scroll", body))
                .into_any_element();
        }

        let count = |is: &dyn Fn(Status) -> bool| company.workflows.iter().filter(|workflow| latest(workflow).is_some_and(|run| is(run.status))).count();
        let summary = [(
            company.workflows.len(), "wf.n_workflows"),
            (count(&|status| status == Status::Running), "wf.n_working"),
            (count(&|status| matches!(status, Status::WaitingYou | Status::Paused)), "wf.n_need_you"),
            (count(&|status| status == Status::Failed), "wf.n_failed"),
        ]
        .iter().filter(|(n, _)| *n > 0).map(|(n, key)| crate::i18n::count(*n, key)).collect::<Vec<_>>().join(" · ");
        let open = self
            .wf
            .status
            .as_ref()
            .and_then(|id| company.workflows.iter().find(|workflow| workflow.id == *id))
            .or_else(|| most_urgent(company));
        let table = self.wf_status_table(company, open, theme, cx);
        // The panel runs the page's full height, beside the header and the table.
        div()
            .flex_1()
            .w_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.wf_header(summary, theme, cx))
                    .children(self.wf.error.clone().map(|error| {
                        probed("wf-list-error", div().px(px(22.0)).pt_2().text_sm().text_color(theme.destructive).child(error))
                    }))
                    .child(div().id("workflows-scroll").flex_1().min_h_0().overflow_y_scroll().child(table)),
            )
            .children(open.map(|open| self.wf_run_panel(company, open, theme, window, cx)))
            .child(self.wf_delete_dialog(company, theme, cx))
            .into_any_element()
    }

    /// "Workflows", a line under it, and New workflow.
    fn wf_header(&self, summary: String, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_none()
            .h(px(64.0))
            .px(px(22.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .border_b_1()
            .border_color(gpui::rgb(0x303032))
            .child(div().flex_none().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(t!("wf.workflows").to_string()))
            .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(theme.muted_foreground).child(summary))
            .child(probed(
                "wf-new",
                action_pill("wf-new", t!("wf.new_workflow").into_owned(), true)
                    .h(px(34.0))
                    .px(px(14.0))
                    .text_size(px(13.5))
                    .on_click(cx.listener(|this, _, window, cx| this.new_workflow(window, cx))),
            ))
            .into_any_element()
    }

    /// The workflows: Workflow (its name and when it runs), Steps (each step's face and state),
    /// Status and Progress. A row shows its run on the right.
    fn wf_status_table(&self, company: &CompanyView, open: Option<&Workflow>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let row = || div().w_full().flex().items_center().gap(px(14.0)).px(px(16.0));
        let head = row()
            .py(px(10.0))
            .border_b_1()
            .border_color(gpui::rgb(0x303032))
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(gpui::rgb(0x8e8d91))
            .child(div().w(px(NAME_W)).flex_shrink(1.0).min_w(px(NAME_MIN_W)).truncate().child(t!("wf.col_workflow").to_string()))
            .child(div().flex_1().min_w_0().truncate().child(t!("wf.col_steps").to_string()))
            .child(div().w(px(STATUS_W)).flex_none().child(t!("wf.col_status").to_string()))
            .child(div().w(px(PROGRESS_W)).flex_none().child(t!("wf.col_progress").to_string()))
            .child(div().w(px(MENU_W)).flex_none());
        let mut rows: Vec<AnyElement> = vec![head.into_any_element()];
        let last = company.workflows.len().saturating_sub(1);
        for (ix, item) in company.workflows.iter().enumerate() {
            let run = company.workflow_runs.get(&item.id).and_then(|runs| runs.first());
            let cells = step_cells(item, run, company, now);
            let started = run.and_then(|run| secs(&run.started)).map(loomfox_core::time::local);
            let line = match (&item.when, &started) {
                (When::Manual, Some(at)) => t!("wf.last_run", when = when_line(&item.when), at = at.hm).into_owned(),
                _ => when_line(&item.when),
            };
            let status = match run {
                Some(run) => {
                    let glyph = strip_glyph(run, &cells);
                    glyph_badge(glyph, glyph.label(), format!("wf-list-{ix}"), theme, cx)
                },
                None => div().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("wf.never_run").to_string()).into_any_element(),
            };
            let progress = match run {
                None => "—".to_string(),
                Some(run) => progress_text(run, item.steps.len()),
            };
            let missed = crate::shell::organisms::workflow_runs::missed_of(item, company).map(|(_, label)| {
                let id = item.id.clone();
                crate::shell::organisms::workflow_runs::missed_line(format!("wf-missed-{ix}"), &label, theme, cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.wf_run(id.clone(), window, cx);
                }))
            });
            let id = item.id.clone();
            let selected = open.is_some_and(|open| open.id == item.id);
            rows.push(probed_wide(
                format!("wf-srow-{ix}"),
                row()
                    .id(("wf-srow", ix))
                    .py(px(13.0))
                    .when(ix != last, |this| this.border_b_1().border_color(gpui::rgb(0x232326)))
                    .when(selected, |this| this.bg(gpui::rgb(0x1f1610)).border_1().border_color(gpui::rgb(0x6a4430)))
                    .when(!selected, |this| this.hover(|this| this.bg(gpui::rgb(0x1a1a1c))))
                    .when(item.paused, |this| this.opacity(0.6))
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(NAME_W))
                            .flex_shrink(1.0)
                            .min_w(px(NAME_MIN_W))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(gpui::rgb(0xf6f5f4)).truncate().child(item.name.clone()))
                            .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).truncate().child(if item.paused { t!("wf.paused_by_you").to_string() } else { line }))
                            .children(missed),
                    )
                    .child(div().flex_1().min_w_0().overflow_hidden().child(self.wf_pips(company, item, run, &cells, ix, theme, cx)))
                    .child(div().w(px(STATUS_W)).flex_none().flex().child(status))
                    .child(div().w(px(PROGRESS_W)).flex_none().text_size(px(12.5)).text_color(theme.muted_foreground).truncate().child(progress))
                    .child(div().w(px(MENU_W)).flex_none().flex().justify_end().child(self.wf_row_menu(ix, &item.id, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Run now's note belongs to the workflow it was pressed for.
                        if this.wf.status.as_ref() != Some(&id) {
                            this.wf.run_note = None;
                        }
                        this.wf.status = Some(id.clone());
                        cx.notify();
                    })),
            ));
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(12.0))
            .border_1()
            .border_color(gpui::rgb(0x303032))
            .bg(gpui::rgb(0x161618))
            .overflow_hidden()
            .children(rows)
            .into_any_element()
    }

    /// Each step as a pill, the face of who does it and its state, with › between.
    #[allow(clippy::too_many_arguments)]
    fn wf_pips(&self, company: &CompanyView, workflow: &Workflow, run: Option<&Run>, cells: &[StepCell], row: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut out = div().flex().items_center().gap(px(4.0));
        for (ix, (step, cell)) in workflow.steps.iter().zip(cells).enumerate() {
            if ix > 0 {
                out = out.child(div().flex_none().text_size(px(11.0)).text_color(gpui::rgb(0x4a4a4e)).child("›"));
            }
            out = out.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.0))
                    .pl(px(4.0))
                    .pr(px(7.0))
                    .py(px(3.0))
                    .rounded_full()
                    .border_1()
                    .border_color(gpui::rgb(0x303032))
                    .bg(brand::panel())
                    .child(step_face(&step.who, run.and_then(|run| took(run, ix)), company, theme, 16.0))
                    .child(glyph_mark(cell.glyph, 12.0, format!("wf-pip-{row}-{ix}"), theme, cx)),
            );
        }
        out.into_any_element()
    }

    /// The selected workflow beside the list: its name and when it runs, Run now and Open, then
    /// its latest run (where it stands, its steps one under another, what it waits on from you)
    /// and a few past runs; never run, its steps with who does each.
    fn wf_run_panel(&self, company: &CompanyView, open: &Workflow, theme: &Theme, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let runs = company.workflow_runs.get(&open.id).map(Vec::as_slice).unwrap_or_default();
        let run = runs.first();
        let shown = open.clone();
        // In a row (as `probed` lays it out) the name only wraps when it may shrink to the panel.
        let title = probed(
            "wf-panel-title",
            div()
                .id("wf-panel-title")
                .flex_1()
                .min_w_0()
                .text_size(px(18.0))
                .line_height(px(24.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(brand::cream())
                .cursor_pointer()
                .hover(|this| this.text_color(brand::apricot()))
                .child(open.name.clone())
                .on_click(cx.listener(move |this, _, window, cx| this.wf_open(shown.clone(), window, cx))),
        );
        let schedule = if open.paused { format!("{} · {}", when_line(&open.when), t!("wf.paused_by_you")) } else { when_line(&open.when) };
        let head = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(title)
            .child(probed("wf-panel-when", div().text_size(px(13.0)).text_color(theme.muted_foreground).child(schedule)));

        // Run now starts it as the workflow's page does; not while a run is under way (its
        // working step has Stop instead).
        let live = under_way(runs);
        let (run_id, open_it) = (open.id.clone(), open.clone());
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .when(!live, |this| {
                this.child(probed(
                    "wf-panel-run",
                    Button::new("wf-panel-run", t!("wf.run_now").to_string())
                        .size(ButtonSize::Sm)
                        .rounded_full()
                        .on_click(cx.listener(move |this, _, window, cx| this.wf_run(run_id.clone(), window, cx))),
                ))
            })
            .child(probed(
                "wf-panel-open",
                Button::new("wf-panel-open", t!("common.open").to_string())
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, window, cx| this.wf_open(open_it.clone(), window, cx))),
            ));
        let note = self.wf.run_note.clone().map(|note| probed("wf-panel-note", div().text_size(px(13.0)).text_color(brand::apricot()).child(note)));

        let cells = step_cells(open, run, company, now);
        let states = run.map(|run| workflow_run::step_states(run, open.steps.len())).unwrap_or_default();
        let last = open.steps.len().saturating_sub(1);
        let steps = open.steps.iter().zip(cells.iter()).enumerate().map(|(ix, (step, cell))| {
            let taken = run.and_then(|run| took(run, ix));
            let (meta, color, stop) = match run {
                // Never run: who does it.
                None => (if step.who == Who::You { t!("common.you").into_owned() } else { who_name(step, None, company) }, theme.muted_foreground, None),
                Some(run) => {
                    let attention = matches!(cell.glyph, Glyph::Interrupted | Glyph::NeedsYou | Glyph::Failed | Glyph::Stopped);
                    // The live word where the run's own record says less: a step cut off, or done at a time.
                    let live = cell.glyph == Glyph::Done || cell.glyph != step_glyph(states[ix]);
                    let words = if live && !cell.note.is_empty() { cell.note.clone() } else { run_step_text(&states, ix, run, open, company, now) };
                    let meta = match &step.who {
                        Who::You => words,
                        _ => format!("{} · {words}", who_name(step, taken, company)),
                    };
                    let color = if attention || states[ix] == StepState::WaitingYou { cell.glyph.color(theme) } else { theme.muted_foreground };
                    let stop = (states[ix] == StepState::Working && !attention).then(|| {
                        let (workflow, run) = (open.id.clone(), run.id.clone());
                        probed(format!("wf-stop-{ix}"), action_pill(("wf-stop", ix), t!("wf.stop").into_owned(), false).on_click(cx.listener(move |this, _, _, cx| this.wf_stop_run(workflow.clone(), run.clone(), cx))))
                    });
                    (meta, color, stop)
                },
            };
            probed_wide(
                format!("wf-rstep-{ix}"),
                div()
                    .relative()
                    .flex()
                    .gap(px(10.0))
                    .pb(px(14.0))
                    // The line down to the next step.
                    .when(ix != last, |this| this.child(div().absolute().left(px(8.0)).top(px(20.0)).bottom(px(2.0)).w(px(1.0)).bg(gpui::rgb(0x303032))))
                    .child(div().w(px(18.0)).flex_none().pt(px(2.0)).flex().justify_center().child(glyph_mark(cell.glyph, 14.0, format!("wf-rstep-glyph-{ix}"), theme, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(div().text_size(px(13.5)).line_height(px(19.0)).font_weight(FontWeight::SEMIBOLD).text_color(gpui::rgb(0xf6f5f4)).child(step.title.clone()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .text_size(px(12.5))
                                    .text_color(color)
                                    .when(step.who != Who::You, |this| this.child(step_face(&step.who, taken, company, theme, 16.0)))
                                    .child(div().min_w_0().truncate().child(meta)),
                            ),
                    )
                    .children(stop),
            )
        });
        let steps = div().flex().flex_col().children(steps);

        let frame = |body: Vec<AnyElement>| {
            probed(
                "wf-run-panel",
                div()
                    .id("wf-run-panel")
                    .flex_none()
                    .w(px(PANEL_W))
                    .h_full()
                    .overflow_y_scroll()
                    .border_l_1()
                    .border_color(gpui::rgb(0x303032))
                    .px(px(20.0))
                    .py(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .children(body),
            )
        };
        let rule = || div().h(px(1.0)).bg(gpui::rgb(0x303032)).into_any_element();
        let mut body = vec![head.into_any_element(), actions.into_any_element()];
        body.extend(note);
        body.push(rule());

        let Some(run) = run else {
            let never = if open.when == When::Manual { t!("wf.no_runs_dot") } else { t!("wf.no_runs_hint") };
            body.push(probed("wf-panel-never", div().text_size(px(13.0)).text_color(theme.muted_foreground).child(never.to_string())));
            body.push(steps.into_any_element());
            return frame(body);
        };

        let number = workflow_run::number(runs, &run.id).unwrap_or(1);
        let mut line = t!("wf.run_n", n = number).into_owned();
        if let Some(from) = secs(&run.started) {
            line.push_str(&t!("wf.started_at", at = loomfox_core::time::local(from).hm));
            if !run.status.finished() {
                line.push_str(&t!("wf.so_far", age = crate::i18n::age(now.saturating_sub(from))));
            }
        }
        let done = states.iter().filter(|state| **state == StepState::Done).count();
        let glyph = strip_glyph(run, &cells);
        let approval = run.approval.and_then(|n| company.home.approvals.iter().find(|item| item.n == n)).filter(|item| item.status == Decision::Pending);
        let ask = approval.map(|item| {
            let n = item.n;
            let (project, task) = (run.project.clone(), run.task.clone());
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(11.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(gpui::rgb(0x6a4430))
                .bg(gpui::rgb(0x1f1610))
                .when(!item.summary.is_empty(), |this| this.child(div().text_size(px(13.5)).line_height(px(19.5)).text_color(brand::cream()).child(item.summary.clone())))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(probed("wf-approve", action_pill("wf-approve", t!("wf.approve").into_owned(), true).on_click(cx.listener(move |this, _, _, cx| this.decide(n, Decision::Approved, None, cx)))))
                        .child(probed("wf-send-back", action_pill("wf-send-back", t!("wf.send_back").into_owned(), false).on_click(cx.listener(move |this, _, window, cx| this.open_changes(n, window, cx)))))
                        // The run's task page, in Companies (its Files tab shows the diff); else the approval.
                        .child(probed(
                            "wf-open-approval",
                            action_pill("wf-open-approval", if task.is_some() { t!("wf.open_task") } else { t!("common.open") }.into_owned(), false).on_click(cx.listener(move |this, _, window, cx| {
                                match (&project, &task) {
                                    (Some(project), Some(task)) => this.open_task_by_ref(project, task, window, cx),
                                    _ => this.go(Page::Approval(n), cx),
                                }
                            })),
                        )),
                )
                .into_any_element()
        });

        body.push(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(glyph_badge(glyph, glyph.label(), "wf-run-status", theme, cx))
                        .child(div().text_size(px(13.0)).text_color(theme.muted_foreground).child(t!("wf.steps_done", done = done, total = open.steps.len()).into_owned())),
                )
                .child(div().text_size(px(13.0)).text_color(theme.muted_foreground).font_features(crate::tokens::fonts::numeric()).child(line))
                .when(!run.reason.is_empty() && run.status != Status::WaitingYou, |this| this.child(div().text_size(px(13.0)).text_color(theme.muted_foreground).child(run.reason.clone())))
                .into_any_element(),
        );
        body.push(steps.into_any_element());
        body.extend(ask);

        // The few runs before this one; Open lists them all.
        if runs.len() > 1 {
            let rows = runs.iter().skip(1).take(PANEL_PAST_RUNS).map(|past| past_run_row(runs, past, company, now, theme));
            body.push(rule());
            body.push(probed(
                "wf-panel-past",
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(gpui::rgb(0xf6f5f4)).child(t!("wf.past_runs").to_string()))
                    .children(rows),
            ));
        }
        frame(body)
    }

    /// A run's steps, one row each: who, how it stands, what it cost; the one waiting on you
    /// carries its approval's summary and Approve / Send back / Open.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn wf_run_steps(
        &self,
        company: &CompanyView,
        workflow: &Workflow,
        run: &Run,
        approval: Option<&Approval>,
        compact: bool,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let states = workflow_run::step_states(run, workflow.steps.len());
        // A step under way speaks with its bot's live session: cut off, failed or asking.
        let cells = step_cells(workflow, Some(run), company, now);
        let live = |ix: usize, state: StepState| {
            cells.get(ix).filter(|cell| state == StepState::Working && cell.glyph != Glyph::Working && !cell.note.is_empty())
        };
        let rows = workflow.steps.iter().zip(states.iter().copied()).enumerate().map(|(ix, (step, state))| {
            let taken = took(run, ix);
            let who = who_name(step, taken, company);
            let cost = step_cost(taken, company).filter(|cost| *cost > 0.0).map(usd);
            let words = live(ix, state).map(|cell| cell.note.clone()).unwrap_or_else(|| run_step_text(&states, ix, run, workflow, company, now));
            let mut meta = format!("{who} · {words}");
            if let Some(cost) = &cost {
                meta.push_str(&format!(" · {cost}"));
            }
            let asks = matches!(state, StepState::WaitingYou | StepState::Paused);
            let ask = approval.filter(|item| asks && item.status == Decision::Pending).map(|item| {
                let n = item.n;
                div()
                    .mt_1()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(brand::apricot().opacity(0.4))
                    .bg(brand::apricot().opacity(0.06))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(!item.summary.is_empty(), |this| this.child(div().text_sm().child(item.summary.clone())))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(probed(
                                "wf-approve",
                                Button::new("wf-approve", t!("wf.approve").to_string()).size(ButtonSize::Sm).rounded_full().on_click(cx.listener(move |this, _, _, cx| {
                                    this.decide(n, Decision::Approved, None, cx);
                                })),
                            ))
                            .child(probed(
                                "wf-send-back",
                                Button::new("wf-send-back", t!("wf.send_back").to_string())
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Sm)
                                    .rounded_full()
                                    .on_click(cx.listener(move |this, _, window, cx| this.open_changes(n, window, cx))),
                            ))
                            .child(probed(
                                "wf-open-approval",
                                Button::new("wf-open-approval", t!("common.open").to_string())
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Sm)
                                    .rounded_full()
                                    .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx))),
                            )),
                    )
            });
            let color = match (state, live(ix, state)) {
                (_, Some(cell)) => cell.glyph.color(theme),
                (StepState::Done, _) => theme.muted_foreground,
                (state, _) => step_color(state, theme),
            };
            let stop = (state == StepState::Working).then(|| {
                let (workflow, run) = (workflow.id.clone(), run.id.clone());
                probed(
                    format!("wf-stop-{ix}"),
                    Button::new(("wf-stop", ix), t!("wf.stop").to_string())
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .on_click(cx.listener(move |this, _, _, cx| this.wf_stop_run(workflow.clone(), run.clone(), cx))),
                )
            });
            probed_wide(
                format!("wf-rstep-{ix}"),
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .py(px(if compact { 6.0 } else { 8.0 }))
                    .child(step_dot(ix + 1, state, theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(step.title.clone()))
                            .child(div().text_xs().text_color(color).child(meta))
                            .children(ask),
                    )
                    .children(stop),
            )
        });
        div().flex().flex_col().children(rows).into_any_element()
    }

    /// Opens a run's task page by its key or short id ("KTS-4"), in Companies.
    pub(in crate::shell) fn open_task_by_ref(&mut self, project: &str, task: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.current_company().and_then(|company| {
            company
                .task_rows()
                .filter(|row| company.projects.get(row.project).is_some_and(|p| p.id == project))
                .filter_map(|row| row.task.as_ref())
                .find(|row| row.key == task || row.id.as_deref() == Some(task))
                .map(|row| row.key.clone())
        });
        self.open_task_page(project, key.as_deref().unwrap_or(task), window, cx);
    }

    /// Start from a template: a card each, opening New workflow with Describe it filled in.
    fn wf_templates(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let lead = lead_of(company).map(|fox| fox.name.clone()).unwrap_or_else(|| t!("wf.the_lead").to_string());
        let cards = TEMPLATES.iter().enumerate().map(|(ix, template)| {
            let describe = t!(template.describe, lead = lead).into_owned();
            div().flex_1().min_w_0().child(probed_wide(
                format!("wf-template-{ix}"),
                div()
                    .id(("wf-template", ix))
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_dashed()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(|this| this.border_color(brand::fox_orange()))
                    .child(div().font_weight(FontWeight::MEDIUM).child(t!(template.name).to_string()))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t!(template.line, lead = lead).to_string()))
                    .on_click(cx.listener(move |this, _, window, cx| this.wf_from_template(describe.clone(), window, cx))),
            ))
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("wf.from_template").to_string()))
            .child(div().flex().gap_3().children(cards))
            .into_any_element()
    }

    /// New workflow, with Describe it filled in from a template (Generate drafts it).
    fn wf_from_template(&mut self, describe: String, window: &mut Window, cx: &mut Context<Self>) {
        self.new_workflow(window, cx);
        self.wf.describe.text.update(cx, |input, cx| input.set_text(&describe, window, cx));
    }

    /// The On switch: the workflow's schedule starts runs, or doesn't.
    fn wf_set_on(&mut self, id: String, on: bool, cx: &mut Context<Self>) {
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        if let Err(why) = loomfox_core::workflow::set_paused(&path, &id, !on) {
            self.wf.run_note = Some(why);
        }
        if self.wf.draft.id == id {
            self.wf.draft.paused = !on;
        }
        self.reload(cx);
        cx.notify();
    }

    /// Opens a saved workflow's page, reading (not editing) it.
    pub(in crate::shell) fn wf_open(&mut self, workflow: Workflow, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_workflow(workflow, window, cx);
        self.wf.editing = false;
    }

    /// Opens workflow `id`'s page, or (`status`) Workflows with its latest run in the panel.
    #[cfg(feature = "screenshot")]
    pub(in crate::shell) fn show_workflow(&mut self, id: &str, status: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workflow) = self.current_company().and_then(|company| company.workflows.iter().find(|workflow| workflow.id == id).cloned()) else {
            return;
        };
        if status {
            self.wf.status = Some(workflow.id);
            self.go(Page::Workflows, cx);
        } else {
            self.wf_open(workflow, window, cx);
        }
    }

    /// A saved workflow's header actions while it is read: On, Edit steps, Run now, Delete.
    pub(in crate::shell) fn wf_view_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let id = self.wf.draft.id.clone();
        let delete_id = id.clone();
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(probed("wf-on", Switch::new("wf-on-detail", !self.wf.draft.paused).on_toggle(cx.listener(move |this, on: &bool, _, cx| this.wf_set_on(id.clone(), *on, cx)))))
                    .child(if self.wf.draft.paused { t!("wf.off").to_string() } else { t!("wf.on").to_string() }),
            )
            .child(probed(
                "wf-edit-steps",
                Button::new("wf-edit-steps", t!("wf.edit_steps").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Sm).rounded_full().on_click(cx.listener(|this, _, _, cx| {
                    this.wf.editing = true;
                    cx.notify();
                })),
            ))
            .child(probed(
                "wf-run-now",
                Button::new("wf-run-now", t!("wf.run_now").to_string()).size(ButtonSize::Sm).rounded_full().on_click(cx.listener(|this, _, window, cx| this.wf_run_now(window, cx))),
            ))
            .child(probed(
                "wf-delete-open",
                // Nova's destructive is the quiet one: red text on a faint red tint.
                Button::new("wf-delete-open", t!("wf.delete").to_string())
                    .variant(ButtonVariant::Destructive)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, _, cx| this.wf_ask_delete(delete_id.clone(), cx))),
            ))
            .into_any_element()
    }

    /// Opens Delete's confirm for workflow `id`.
    fn wf_ask_delete(&mut self, id: String, cx: &mut Context<Self>) {
        self.wf.menu = None;
        self.wf.row_menu = None;
        self.wf.delete = Some(id);
        self.wf.error = None;
        cx.notify();
    }

    /// ⋯ at the end of a status table row: Delete workflow… (with the same confirm).
    fn wf_row_menu(&self, ix: usize, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let open = self.wf.row_menu.as_deref() == Some(id);
        let trigger = Button::new(("wf-row-more", ix), "⋯").variant(ButtonVariant::Ghost).size(ButtonSize::Xs).rounded_full();
        let (toggle, delete) = (id.to_string(), id.to_string());
        div()
            .id(("wf-row-more-box", ix))
            // A click on the menu never selects the row under it.
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                DropdownMenu::new(("wf-row-menu", ix), open)
                    .side(Side::Bottom)
                    .align(Align::End)
                    .width(px(200.0))
                    .trigger(probed(format!("wf-row-more-{ix}"), trigger))
                    .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                        this.wf.row_menu = open.then(|| toggle.clone());
                        cx.notify();
                    }))
                    .item(
                        MenuItem::new(t!("wf.delete_menu").to_string())
                            .destructive(true)
                            .on_select(cx.listener(move |this, _, _, cx| this.wf_ask_delete(delete.clone(), cx))),
                    ),
            )
            .into_any_element()
    }

    /// Delete's confirm: the workflow and its runs go to the Trash. Refused while a run is under
    /// way (it would lose where its steps are). Opened from the workflow's page or a row's ⋯.
    pub(in crate::shell) fn wf_delete_dialog(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = self.wf.delete.clone().unwrap_or_default();
        let name = company.workflows.iter().find(|workflow| workflow.id == id).map(|workflow| workflow.name.clone()).unwrap_or_else(|| self.wf.draft.name.clone());
        let live = live_run(company, &id);
        let line = if live {
            t!("wf.delete_under_way").to_string()
        } else {
            t!("wf.delete_line").to_string()
        };
        let footer = div()
            .flex()
            .gap_2()
            .child(probed(
                "wf-delete-cancel",
                Button::new("wf-delete-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Ghost).on_click(cx.listener(|this, _, _, cx| {
                    this.wf.delete = None;
                    cx.notify();
                })),
            ))
            .when(!live, |this| {
                this.child(probed(
                    "wf-delete-confirm",
                    Button::new("wf-delete-confirm", t!("wf.delete").to_string()).variant(ButtonVariant::Destructive).on_click(cx.listener(move |this, _, _, cx| this.wf_delete(&id, cx))),
                ))
            });
        Dialog::new("wf-delete", self.wf.delete.is_some())
            .width(px(420.0))
            .title(t!("wf.delete_title", name = name).into_owned())
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.wf.delete = None;
                    cx.notify();
                }
            }))
            .child(probed("wf-delete-line", div().w_full().min_w_0().text_sm().text_color(theme.muted_foreground).child(line)))
            .footer(footer)
            .into_any_element()
    }

    /// Moves workflow `id` to the Trash. From its own page, back to Workflows; from a row of the
    /// list, the list stays (see [`after_delete`]).
    fn wf_delete(&mut self, id: &str, cx: &mut Context<Self>) {
        self.wf.delete = None;
        let Some(company) = self.current_company() else { return };
        let runs = company.workflow_runs.get(id).map(Vec::as_slice).unwrap_or_default();
        let trash = loomfox_core::project::trash_dir();
        match delete_workflow(&company.path, id, runs, trash.as_deref()) {
            Ok(()) => {
                let reading = after_delete(&mut self.wf.status, &self.wf.draft.id, id);
                self.wf.error = None;
                self.reload(cx);
                if reading {
                    self.wf.draft = Workflow::default();
                    self.go(Page::Workflows, cx);
                }
            },
            Err(error) => self.wf.error = Some(error),
        }
        cx.notify();
    }

    /// The chart bar's line while a saved workflow is read: its latest run, where it is.
    pub(in crate::shell) fn wf_run_label(&self, company: &CompanyView) -> String {
        let runs = company.workflow_runs.get(&self.wf.draft.id).map(Vec::as_slice).unwrap_or_default();
        let steps = self.wf.draft.steps.len();
        match runs.first() {
            None => t!("wf.no_runs_yet").to_string(),
            Some(run) => {
                let number = workflow_run::number(runs, &run.id).unwrap_or(1);
                if run.status.finished() {
                    t!("wf.run_status", n = number, status = status_word(run.status).to_lowercase()).into_owned()
                } else {
                    t!("wf.run_step_of", n = number, step = (run.step + 1).min(steps.max(1)), total = steps).into_owned()
                }
            },
        }
    }

    /// The right side while a saved workflow is read: This run, Past runs, Settings.
    pub(in crate::shell) fn wf_view_cards(&self, company: &CompanyView, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let draft = &self.wf.draft;
        let runs = company.workflow_runs.get(&draft.id).map(Vec::as_slice).unwrap_or_default();
        let now = loomfox_core::time::now_secs();
        let mut out = Vec::new();
        let this_run = match runs.first() {
            None => panel(theme).child(div().font_weight(FontWeight::SEMIBOLD).child(t!("wf.this_run").to_string())).child(div().text_sm().text_color(theme.muted_foreground).child(t!("wf.no_runs_dot").to_string())),
            Some(run) => {
                let number = workflow_run::number(runs, &run.id).unwrap_or(1);
                let started = secs(&run.started).map(|from| t!("wf.started_ago", ago = crate::i18n::ago(from, now)).into_owned()).unwrap_or_default();
                let origin = match &run.slot {
                    Some(slot) => t!("wf.from_schedule", slot = slot).into_owned(),
                    None => t!("wf.started_by_you").to_string(),
                };
                let approval = run.approval.and_then(|n| company.home.approvals.iter().find(|item| item.n == n));
                panel(theme)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(t!("wf.this_run_n", n = number).into_owned()))
                            .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(started)),
                    )
                    .child(div().text_sm().text_color(theme.muted_foreground).child(origin))
                    .when(!run.reason.is_empty(), |this| this.child(div().text_sm().text_color(status_color(run.status, theme)).child(run.reason.clone())))
                    .child(self.wf_run_steps(company, draft, run, approval, true, theme, window, cx))
            },
        };
        out.push(probed("wf-this-run", div().w_full().child(this_run)));
        if let Some(note) = &self.wf.run_note {
            out.push(probed("wf-run-note", div().text_sm().text_color(brand::apricot()).child(note.clone())));
        }
        if runs.len() > 1 {
            let rows = runs.iter().skip(1).take(if self.wf.all_runs { usize::MAX } else { PAST_RUNS }).map(|run| past_run_row(runs, run, company, now, theme));
            // All lists every run here; Fewer goes back to the latest few.
            let all = (runs.len() - 1 > PAST_RUNS).then(|| {
                probed(
                    "wf-all-runs",
                    div()
                        .id("wf-all-runs")
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .cursor_pointer()
                        .hover(|this| this.text_color(theme.foreground))
                        .child(if self.wf.all_runs { t!("wf.fewer").to_string() } else { t!("wf.all_n", n = runs.len() - 1).into_owned() })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.wf.all_runs = !this.wf.all_runs;
                            cx.notify();
                        })),
                )
            });
            let head = div().flex().items_center().child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(t!("wf.past_runs").to_string())).children(all);
            out.push(probed("wf-past-runs", div().w_full().child(panel(theme).child(head).children(rows))));
        }
        let setting = |label: &str, value: String| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .text_sm()
                .child(div().flex_1().text_color(theme.muted_foreground).child(label.to_string()))
                .child(div().child(value))
        };
        let approves = draft.steps.iter().filter(|step| step.who == Who::You).map(|step| step.title.to_lowercase()).collect::<Vec<_>>();
        let works_in = [
            draft.works_in.project.as_ref().map(|id| company.projects.iter().find(|project| project.id == *id).map(|project| project.name.clone()).unwrap_or_else(|| id.clone())),
            draft.works_in.channel.as_ref().map(|channel| format!("#{channel}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        let settings = panel(theme)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("wf.settings").to_string()))
            .child(setting(&t!("wf.runs_when_label"), runs_when(&draft.when)))
            .child(setting(&t!("wf.budget_per_run"), format!("${}", crate::shell::pages::workflows::budget_text(draft.budget_per_run).if_empty("0"))))
            .child(setting(&t!("wf.your_approval"), if approves.is_empty() { t!("wf.none").to_string() } else { approves.join(", ") }))
            .when(!works_in.is_empty(), |this| this.child(setting(&t!("wf.works_in"), works_in.join(" · "))));
        out.push(probed("wf-view-settings", div().w_full().child(settings)));
        out
    }

    /// The step list while a saved workflow is read: each step with its taker, the latest run's
    /// state and cost, and who it hands off to.
    pub(in crate::shell) fn wf_view_step_list(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let draft = &self.wf.draft;
        let runs = company.workflow_runs.get(&draft.id).map(Vec::as_slice).unwrap_or_default();
        let run = runs.first().filter(|run| !run.status.finished()).or(runs.first());
        let states = match run {
            Some(run) => workflow_run::step_states(run, draft.steps.len()),
            None => vec![StepState::Queued; draft.steps.len()],
        };
        let now = loomfox_core::time::now_secs();
        let rows = draft.steps.iter().zip(states.iter().copied()).enumerate().map(|(ix, (step, state))| {
            let taken = run.and_then(|run| took(run, ix));
            let line = match run {
                Some(run) => run_step_text(&states, ix, run, draft, company, now),
                None => step_text(state, taken, &step.who, false, now),
            };
            let who = match &step.who {
                Who::You => t!("wf.you_line", name = self.user_label()).into_owned(),
                Who::Worker { id } => match company.profile(id) {
                    Some(fox) => match fox.role.as_deref().filter(|role| !role.is_empty()) {
                        Some(role) => format!("{} · {}", fox.name, role_label(role)),
                        None => fox.name.clone(),
                    },
                    None => id.clone(),
                },
                other => who_label(other, company),
            };
            let next = match draft.steps.get(ix + 1) {
                Some(next) => format!("→ {}", match &next.who {
                    Who::You => t!("wf.you").to_string(),
                    other => who_label(other, company),
                }),
                None => t!("wf.ends_run").to_string(),
            };
            let cost = step_cost(taken, company).filter(|cost| *cost > 0.0).map(usd).unwrap_or_else(|| "—".into());
            let color = step_color(state, theme);
            let on = matches!(state, StepState::Working | StepState::WaitingYou | StepState::Paused);
            let stop = run.filter(|_| state == StepState::Working).map(|run| {
                let (workflow, run) = (draft.id.clone(), run.id.clone());
                probed(
                    format!("wf-vstop-{ix}"),
                    Button::new(("wf-vstop", ix), t!("wf.stop").to_string())
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .on_click(cx.listener(move |this, _, _, cx| this.wf_stop_run(workflow.clone(), run.clone(), cx))),
                )
            });
            probed_wide(
                format!("wf-vstep-{ix}"),
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(div().pt(px(18.0)).child(step_number(ix + 1, on, 22.0)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_3()
                            .p_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(if on { brand::fox_orange() } else { theme.border })
                            .bg(brand::panel_raised())
                            .child(step_face(&step.who, taken, company, theme, 28.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(div().font_weight(FontWeight::MEDIUM).truncate().child(step.title.clone()))
                                    .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(who))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(state_glyph(state, theme))
                                            .child(div().min_w_0().text_sm().text_color(color).truncate().child(line)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .gap_1()
                                    .child(div().text_sm().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(cost))
                                    .child(div().text_xs().text_color(theme.muted_foreground).child(next)),
                            )
                            .children(stop),
                    ),
            )
        });
        div()
            .id("wf-view-steps")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_4()
            .pb_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_sm().text_color(theme.muted_foreground).child(t!("wf.steps_run_order").to_string()))
            .children(rows)
            .into_any_element()
    }
}

trait IfEmpty {
    fn if_empty(self, other: &str) -> String;
}

impl IfEmpty for String {
    fn if_empty(self, other: &str) -> String {
        if self.is_empty() { other.to_string() } else { self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(status: Status, step: usize) -> Run {
        Run { status, step, started: "2026-12-07T09:00:00Z".into(), ..Run::default() }
    }

    /// Delete moves the workflow to the Trash, and is refused while a run is under way.
    #[test]
    fn delete_removes_a_workflow_unless_a_run_is_under_way() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("kitsune");
        let trash = dir.path().join("Trash");
        let workflow = Workflow {
            id: "weekly-review".into(),
            name: "Weekly review".into(),
            steps: vec![Step { title: "Approve".into(), rule: String::new(), who: Who::You }],
            ..Workflow::default()
        };
        let folder = workflow.dir(&company);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("workflow.toml"), loomfox_core::workflow::to_toml(&workflow).unwrap()).unwrap();
        assert_eq!(loomfox_core::workflow::list(&company).len(), 1);

        let refused = delete_workflow(&company, "weekly-review", &[run(Status::Running, 0)], Some(&trash));
        assert!(refused.unwrap_err().contains("under way"));
        assert_eq!(loomfox_core::workflow::list(&company).len(), 1);
        assert!(delete_workflow(&company, "weekly-review", &[], None).is_err(), "no Trash, nothing moved");

        delete_workflow(&company, "weekly-review", &[run(Status::Done, 0)], Some(&trash)).unwrap();
        assert!(loomfox_core::workflow::list(&company).is_empty());
        assert!(trash.join("workflow-weekly-review/workflow.toml").is_file());
    }

    /// A row's ⋯ › Delete removes that workflow only: the one open on its page stays open, and
    /// the status panel lets go of the deleted one.
    #[test]
    fn deleting_from_a_row_leaves_the_open_workflow_alone() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("kitsune");
        let trash = dir.path().join("Trash");
        for id in ["weekly-review", "nightly-backup"] {
            let workflow = Workflow { id: id.into(), name: id.into(), steps: vec![Step { title: "Approve".into(), rule: String::new(), who: Who::You }], ..Workflow::default() };
            let folder = workflow.dir(&company);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("workflow.toml"), loomfox_core::workflow::to_toml(&workflow).unwrap()).unwrap();
        }
        // The row's workflow has a run under way: refused, as on its page.
        assert!(delete_workflow(&company, "nightly-backup", &[run(Status::WaitingYou, 0)], Some(&trash)).is_err());
        delete_workflow(&company, "nightly-backup", &[run(Status::Failed, 0)], Some(&trash)).unwrap();
        let left: Vec<String> = loomfox_core::workflow::list(&company).into_iter().map(|workflow| workflow.id).collect();
        assert_eq!(left, ["weekly-review"]);

        let mut status = Some("nightly-backup".to_string());
        assert!(!after_delete(&mut status, "weekly-review", "nightly-backup"), "the open workflow stays open");
        assert_eq!(status, None);
        let mut status = Some("weekly-review".to_string());
        assert!(!after_delete(&mut status, "", "nightly-backup"), "from the list, nothing was open");
        assert_eq!(status.as_deref(), Some("weekly-review"));
        assert!(after_delete(&mut None, "weekly-review", "weekly-review"), "its own page closes");
    }

    #[test]
    fn each_row_says_when_its_workflow_runs() {
        assert_eq!(when_line(&When::Weekly { day: "monday".into(), time: "09:00".into() }), "Every Monday 09:00");
        assert_eq!(when_line(&When::Daily { time: "02:00".into() }), "Every day 02:00");
        assert_eq!(when_line(&When::Monthly { day: 1, time: "08:00".into() }), "1st of the month 08:00");
        assert_eq!(when_line(&When::Manual), "On demand");
    }

    #[test]
    fn the_next_step_is_the_queued_one_after_a_step_under_way() {
        use StepState::{Done, Failed, Queued, WaitingYou, Working};
        assert!(is_next(&[Done, Working, Queued, Queued], 2));
        assert!(!is_next(&[Done, Working, Queued, Queued], 3));
        assert!(is_next(&[WaitingYou, Queued], 1));
        assert!(!is_next(&[Failed, Queued], 1), "a failed run goes no further");
        assert!(!is_next(&[Queued, Queued], 0));
    }

    #[test]
    fn a_done_run_shows_its_day_short() {
        assert_eq!(month_day("2026-12-08"), "Dec 8");
        assert_eq!(month_day("2027-01-31"), "Jan 31");
        assert_eq!(month_day("someday"), "someday");
    }

    #[test]
    fn progress_says_how_far_a_run_got() {
        assert_eq!(progress_text(&run(Status::Running, 1), 5), "Step 2 of 5");
        assert_eq!(progress_text(&run(Status::WaitingYou, 3), 4), "Your review");
        let hm = |stamp: &str| loomfox_core::time::local(secs(stamp).unwrap()).hm;
        let failed = Run { ended: Some("2026-12-07T09:04:00Z".into()), reason: "exit 1".into(), ..run(Status::Failed, 0) };
        assert_eq!(progress_text(&failed, 2), format!("Exit 1 at {}", hm("2026-12-07T09:04:00Z")));
        let bare = Run { reason: String::new(), ..failed.clone() };
        assert_eq!(progress_text(&bare, 2), format!("Failed at {}", hm("2026-12-07T09:04:00Z")));
        let done = Run { ended: Some("2026-12-07T09:38:00Z".into()), ..run(Status::Done, 2) };
        let day = month_day(&loomfox_core::time::local(secs("2026-12-07T09:00:00Z").unwrap()).date);
        assert_eq!(progress_text(&done, 3), format!("{day} · 38m"));
    }

    #[test]
    fn a_step_says_how_long_it_took_or_has_waited() {
        let now = secs("2026-12-07T10:00:00Z").unwrap();
        let took = StepRun { started: "2026-12-07T09:00:00Z".into(), ended: Some("2026-12-07T09:06:00Z".into()), ..StepRun::default() };
        let worker = Who::Worker { id: "ren".into() };
        assert_eq!(step_text(StepState::Done, Some(&took), &worker, false, now), "Done in 6m");
        let on = StepRun { started: "2026-12-07T09:48:00Z".into(), ..StepRun::default() };
        assert_eq!(step_text(StepState::Working, Some(&on), &worker, false, now), "Working · 12m");
        assert_eq!(step_text(StepState::WaitingYou, Some(&on), &Who::You, false, now), "Needs you · waiting 12m");
        assert_eq!(step_text(StepState::Queued, None, &Who::You, false, now), "Queued · will land in Needs you");
        assert_eq!(step_text(StepState::Queued, None, &worker, false, now), "Queued");
        // A run stopped (or failed) before a step: that step is never reached.
        assert_eq!(step_text(StepState::Queued, None, &Who::You, true, now), "Not reached");
        assert_eq!(step_text(StepState::Queued, None, &worker, true, now), "Not reached");
    }

    mod panel {
        use super::super::*;
        use gpui::{TestAppContext, VisualTestContext};

        const NAME: &str = "Forge package manager research, with a name long enough that the panel has to wrap it";

        /// A company with Mira and Reed and one workflow never run: Mira, Reed, then you.
        fn root() -> (tempfile::TempDir, std::path::PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("loomfox");
            let company = root.join("globes/demo/companies/kitsune");
            std::fs::create_dir_all(company.join("workflows/forge-research")).unwrap();
            std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
            std::fs::write(company.join("company.toml"), "name = \"Kitsune Studio\"\n").unwrap();
            for (id, name) in [("mira", "Mira"), ("reed", "Reed")] {
                std::fs::create_dir_all(company.join(format!("foxes/{id}/memories"))).unwrap();
                std::fs::write(company.join(format!("foxes/{id}/fox.toml")), format!("name = \"{name}\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n")).unwrap();
            }
            let steps = "[[step]]\ntitle = \"Survey package managers\"\nwho = { kind = \"worker\", id = \"mira\" }\n\n\
                         [[step]]\ntitle = \"Prototype a lockfile reader\"\nwho = { kind = \"worker\", id = \"reed\" }\n\n\
                         [[step]]\ntitle = \"Approve\"\nwho = { kind = \"you\" }\n";
            std::fs::write(company.join("workflows/forge-research/workflow.toml"), format!("name = \"{NAME}\"\nbudget_per_run = 5.0\n\n[when]\nkind = \"manual\"\n\n{steps}")).unwrap();
            (dir, root)
        }

        fn open(cx: &mut TestAppContext, root: std::path::PathBuf) -> (gpui::Entity<Shell>, &mut VisualTestContext) {
            cx.update(crate::tokens::theme::init);
            let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            shell.update_in(cx, |shell, window, cx| {
                shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
                shell.wf.status = Some("forge-research".into());
                shell.go(Page::Workflows, cx);
            });
            cx.run_until_parked();
            (shell, cx)
        }

        /// Never run, the panel still shows what the workflow does and lets you act on it: the
        /// name wrapped inside the panel, each step, Run now and Open, and no file path.
        #[gpui::test]
        fn a_workflow_never_run_shows_its_steps_and_actions(cx: &mut TestAppContext) {
            let (_dir, root) = root();
            let (_shell, cx) = open(cx, root);
            let panel = cx.debug_bounds("wf-run-panel").expect("the panel beside the list");
            let title = cx.debug_bounds("wf-panel-title").expect("its name");
            assert!(title.right() <= panel.right(), "the name wraps inside the panel: {title:?} in {panel:?}");
            assert!(title.size.height > gpui::px(30.0), "a long name takes more than one line");
            for step in ["wf-rstep-0", "wf-rstep-1", "wf-rstep-2"] {
                assert!(cx.debug_bounds(step).is_some(), "{step} listed");
            }
            assert!(cx.debug_bounds("wf-panel-run").is_some(), "Run now");
            assert!(cx.debug_bounds("wf-panel-open").is_some(), "Open");
            assert!(cx.debug_bounds("wf-panel-never").is_some(), "says it never ran");
        }

        /// Open goes to the workflow's page.
        #[gpui::test]
        fn open_goes_to_the_workflow_page(cx: &mut TestAppContext) {
            let (_dir, root) = root();
            let (shell, cx) = open(cx, root);
            let button = cx.debug_bounds("wf-panel-open").expect("Open");
            cx.simulate_click(button.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            assert_eq!(shell.read_with(cx, |shell, _| shell.wf.draft.id.clone()), "forge-research");
        }

        /// Run now starts the run the workflow page's Run now does; when it can't (no session host
        /// in tests) the panel says why, and that note stays with this workflow.
        #[gpui::test]
        fn run_now_runs_it_and_says_when_it_cant(cx: &mut TestAppContext) {
            let (_dir, root) = root();
            let (shell, cx) = open(cx, root);
            let button = cx.debug_bounds("wf-panel-run").expect("Run now");
            cx.simulate_click(button.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            let note = shell.read_with(cx, |shell, _| shell.wf.run_note.clone()).unwrap_or_default();
            assert!(note.starts_with("Couldn't run it"), "{note}");
            assert!(cx.debug_bounds("wf-panel-note").is_some(), "the panel shows it");
        }
    }
}

