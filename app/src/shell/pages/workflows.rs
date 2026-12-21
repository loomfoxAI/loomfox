//! Workflows: the company's list of routines, and the page that makes or edits one.
//!
//! The New workflow page (the approved WorkflowNew board): a header with the name, a summary
//! line and Cancel / Dry run / Create workflow; on the left the steps drawn on the org chart (or
//! as a list), on the right "Describe it" (Generate a draft from a few sentences and attached
//! files), the selected step's editor, the steps in order and the settings. Nothing is written
//! until Create workflow; a draft that names a worker the company doesn't have is refused.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AnyElement, Context, Entity, FontWeight, Window, div, prelude::*, px};
use loomfox_core::workflow::{self, Offer, Step, When, Who, Workflow};

use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::organisms::prompt_input::{PromptActions, PromptInput, prompt_input};
use crate::shell::organisms::workflow_dry_run::Dry;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{PAGE_X, Page, error_line};
use crate::tokens::brand;
use crate::tokens::icons::{ARROW_LEFT, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::textarea::Textarea;




/// The New workflow page's state: the draft and the inputs that edit it.
pub(in crate::shell) struct WorkflowUi {
    /// What the page shows; its id is empty until it is saved.
    pub draft: Workflow,
    pub name: Entity<TextInput>,
    /// The selected step's title, rule, and (one of several workers) how one is picked.
    pub title: Entity<TextInput>,
    pub rule: Entity<TextInput>,
    pub pick_rule: Entity<TextInput>,
    pub budget: Entity<TextInput>,
    pub time: Entity<TextInput>,
    /// A monthly workflow's day of the month.
    pub date: Entity<TextInput>,
    pub describe: PromptInput,
    pub selected: Option<usize>,
    /// The left side shows the steps as a list instead of on the org chart.
    pub list_view: bool,
    /// The chart shows workers with no step too (dimmed).
    pub whole_company: bool,
    /// Which dropdown is open.
    pub menu: Option<&'static str>,
    pub scale: Rc<Cell<f32>>,
    /// The chart fits itself to its view at its next drawing (a new draft, a new view).
    pub fit: Rc<Cell<bool>>,
    /// The chart's visible size, for Fit.
    pub view: Rc<Cell<(f32, f32)>>,
    /// The chart's scroll, and whether it next scrolls to centre the workers taking steps.
    pub canvas_scroll: gpui::ScrollHandle,
    pub centre: Rc<Cell<bool>>,
    /// Bumped by every Generate and when the page closes: an older reply is dropped.
    pub run: u64,
    /// Who is drafting, while they are.
    pub busy: Option<String>,
    /// Why the last Generate gave nothing.
    pub gen_error: Option<String>,
    /// Why Create workflow refused.
    pub error: Option<String>,
    /// The last dry run, and its number (an older one's reply is dropped).
    pub dry: Option<Dry>,
    pub dry_seq: u64,
    /// What Run now (or the last check) said.
    pub run_note: Option<String>,
    /// A saved workflow's steps are being edited (a new one's always are); else it is read.
    pub editing: bool,
    /// The workflow whose latest run the run status panel shows.
    pub status: Option<String>,
    /// Past runs lists every run, not only the latest few.
    pub all_runs: bool,
    /// Delete's confirm is open for this workflow (its id): the one read, or a row's ⋯.
    pub delete: Option<String>,
    /// The status table row (a workflow id) whose ⋯ menu is open.
    pub row_menu: Option<String>,
}

impl WorkflowUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            draft: Workflow::default(),
            name: cx.new(|cx| TextInput::new(cx).placeholder(t!("wf.name_ph").to_string()).bare().font_size(px(20.0))),
            title: cx.new(|cx| TextInput::new(cx).placeholder(t!("wf.title_ph").to_string())),
            rule: cx.new(|cx| Textarea::new(cx).multi_line(3).placeholder(t!("wf.rule_ph").to_string())),
            pick_rule: cx.new(|cx| TextInput::new(cx).placeholder(t!("wf.pick_rule_ph").to_string())),
            budget: cx.new(|cx| TextInput::new(cx).placeholder("10")),
            time: cx.new(|cx| TextInput::new(cx).placeholder("09:00")),
            date: cx.new(|cx| TextInput::new(cx).placeholder("1")),
            describe: PromptInput::new(
                t!("wf.describe_ph").into_owned(),
                cx,
            ),
            selected: None,
            list_view: false,
            whole_company: true,
            menu: None,
            scale: Rc::new(Cell::new(1.0)),
            fit: Rc::new(Cell::new(true)),
            view: Rc::new(Cell::new((0.0, 0.0))),
            canvas_scroll: gpui::ScrollHandle::new(),
            centre: Rc::new(Cell::new(true)),
            run: 0,
            busy: None,
            gen_error: None,
            error: None,
            dry: None,
            dry_seq: 0,
            run_note: None,
            editing: true,
            status: None,
            all_runs: false,
            delete: None,
            row_menu: None,
        }
    }
}

/// Dollars from a budget field: "10", "$10", "7.5"; anything else is 0 (refused on Create).
fn dollars(text: &str) -> f64 {
    text.trim().trim_start_matches('$').trim().parse::<f64>().ok().filter(|usd| usd.is_finite()).unwrap_or(0.0)
}

pub(in crate::shell) fn budget_text(usd: f64) -> String {
    if usd <= 0.0 {
        String::new()
    } else if usd.fract() == 0.0 {
        format!("{usd:.0}")
    } else {
        format!("{usd:.2}")
    }
}

/// Reorders `steps` so step `next` comes right after step `ix`, or (None) step `ix` comes last.
/// Where step `ix` is then, or None when nothing moved.
fn set_then<T>(steps: &mut Vec<T>, ix: usize, next: Option<usize>) -> Option<usize> {
    let len = steps.len();
    match next {
        Some(next) if ix < next && next < len => {
            let step = steps.remove(next);
            steps.insert(ix + 1, step);
            Some(ix)
        },
        None if ix + 1 < len => {
            let step = steps.remove(ix);
            steps.push(step);
            Some(len - 1)
        },
        _ => None,
    }
}

/// Who does a step, in words: a worker's name, "Fern or Wren", or "you".
pub(in crate::shell) fn who_label(who: &Who, company: &CompanyView) -> String {
    let name = |id: &str| company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string());
    match who {
        Who::Worker { id } => name(id),
        Who::ByWhere { options, .. } => {
            let names: Vec<String> = options.iter().map(|id| name(id)).collect();
            match names.len() {
                0 => t!("wf.one_of_several_bots").into_owned(),
                1 => names[0].clone(),
                _ => t!("wf.or_list", rest = names[..names.len() - 1].join(", "), last = names[names.len() - 1]).into_owned(),
            }
        },
        Who::You => t!("wf.you").into_owned(),
    }
}

impl Shell {
    /// Keeps the draft in step with its inputs, each field as it is typed.
    pub(in crate::shell) fn wire_workflows(&mut self, cx: &mut Context<Self>) {
        let wf = &self.wf;
        type Set = fn(&mut Shell, &str);
        let fields: [(Entity<TextInput>, Set); 7] = [
            (wf.name.clone(), |this, text| this.wf.draft.name = text.to_string()),
            (wf.title.clone(), |this, text| {
                if let Some(step) = this.wf.selected.and_then(|ix| this.wf.draft.steps.get_mut(ix)) {
                    step.title = text.to_string();
                }
            }),
            (wf.rule.clone(), |this, text| {
                if let Some(step) = this.wf.selected.and_then(|ix| this.wf.draft.steps.get_mut(ix)) {
                    step.rule = text.to_string();
                }
            }),
            (wf.pick_rule.clone(), |this, text| {
                if let Some(Who::ByWhere { rule, .. }) = this.wf.selected.and_then(|ix| this.wf.draft.steps.get_mut(ix)).map(|step| &mut step.who) {
                    *rule = text.to_string();
                }
            }),
            (wf.budget.clone(), |this, text| this.wf.draft.budget_per_run = dollars(text)),
            (wf.time.clone(), |this, text| match &mut this.wf.draft.when {
                When::Weekly { time, .. } | When::Daily { time } | When::Monthly { time, .. } => *time = text.trim().to_string(),
                When::Manual => {},
            }),
            (wf.date.clone(), |this, text| {
                // Anything but 1 to 31 is kept as 0, which Create refuses with the reason.
                if let When::Monthly { day, .. } = &mut this.wf.draft.when {
                    *day = text.trim().parse::<u8>().unwrap_or(0);
                }
            }),
        ];
        for (input, set) in fields {
            let changed = cx.subscribe(&input, move |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change(text) = event {
                    set(this, text);
                    cx.notify();
                }
            });
            self._subscriptions.push(changed);
        }
        let described = cx.subscribe(&self.wf.describe.text, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change(_) = event {
                cx.notify();
            }
        });
        self._subscriptions.push(described);
    }

    /// Opens the New workflow page with an empty draft.
    pub(in crate::shell) fn new_workflow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = Workflow { budget_per_run: 10.0, ..Workflow::default() };
        self.edit_workflow(draft, window, cx);
        self.wf.describe.files.clear();
        self.wf.describe.text.update(cx, |input, cx| input.set_text("", window, cx));
        let handle = gpui::Focusable::focus_handle(self.wf.describe.text.read(cx), cx);
        window.focus(&handle, cx);
    }

    /// Opens `draft` in the editor (a saved workflow, or a new one).
    pub(in crate::shell) fn edit_workflow(&mut self, draft: Workflow, window: &mut Window, cx: &mut Context<Self>) {
        self.wf.run += 1;
        self.wf.busy = None;
        self.wf.gen_error = None;
        self.wf.error = None;
        self.wf.menu = None;
        self.wf.dry_seq += 1;
        self.wf.dry = None;
        self.wf.run_note = None;
        self.wf.editing = true;
        self.wf.all_runs = false;
        self.wf.selected = (!draft.steps.is_empty()).then_some(0);
        self.wf.draft = draft;
        self.wf.fit.set(true);
        self.wf_fill_inputs(window, cx);
        self.go(Page::Workflow, cx);
    }

    /// Puts the draft's values in its inputs.
    fn wf_fill_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = &self.wf.draft;
        let time = match &draft.when {
            When::Weekly { time, .. } | When::Daily { time } | When::Monthly { time, .. } => time.clone(),
            When::Manual => String::new(),
        };
        let date = match &draft.when {
            When::Monthly { day, .. } => day.to_string(),
            _ => "1".to_string(),
        };
        let values = [
            (self.wf.name.clone(), draft.name.clone()),
            (self.wf.budget.clone(), budget_text(draft.budget_per_run)),
            (self.wf.time.clone(), time),
            (self.wf.date.clone(), date),
        ];
        for (input, text) in values {
            input.update(cx, |input, cx| input.set_text(text, window, cx));
        }
        self.wf_fill_step(window, cx);
    }

    /// Puts the selected step's values in the step editor.
    fn wf_fill_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = self.wf.selected.and_then(|ix| self.wf.draft.steps.get(ix)).cloned();
        let pick = match step.as_ref().map(|step| &step.who) {
            Some(Who::ByWhere { rule, .. }) => rule.clone(),
            _ => String::new(),
        };
        let values = [
            (self.wf.title.clone(), step.as_ref().map(|step| step.title.clone()).unwrap_or_default()),
            (self.wf.rule.clone(), step.as_ref().map(|step| step.rule.clone()).unwrap_or_default()),
            (self.wf.pick_rule.clone(), pick),
        ];
        for (input, text) in values {
            input.update(cx, |input, cx| input.set_text(text, window, cx));
        }
    }

    pub(in crate::shell) fn wf_select(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix < self.wf.draft.steps.len() {
            self.wf.selected = Some(ix);
            self.wf_fill_step(window, cx);
            cx.notify();
        }
    }

    /// A new last step for `who`, selected, its title ready to type.
    pub(in crate::shell) fn wf_add_step(&mut self, who: Who, window: &mut Window, cx: &mut Context<Self>) {
        let title = if who == Who::You { t!("wf.approve_step").to_string() } else { t!("wf.new_step").to_string() };
        self.wf.draft.steps.push(Step { title, rule: String::new(), who });
        self.wf.menu = None;
        self.wf_select(self.wf.draft.steps.len() - 1, window, cx);
        let handle = gpui::Focusable::focus_handle(self.wf.title.read(cx), cx);
        window.focus(&handle, cx);
    }

    /// A click on a worker (or You) on the chart: their first step, else a new one for them.
    pub(in crate::shell) fn wf_pick(&mut self, who: Who, window: &mut Window, cx: &mut Context<Self>) {
        if !self.wf.editing {
            return;
        }
        let id = match &who {
            Who::Worker { id } => Some(id.clone()),
            _ => None,
        };
        let found = self.wf.draft.steps.iter().position(|step| match (&id, &step.who) {
            (Some(id), who) => who.workers().contains(&id.as_str()),
            (None, who) => *who == Who::You,
        });
        match found {
            Some(ix) => self.wf_select(ix, window, cx),
            None => self.wf_add_step(who, window, cx),
        }
    }

    pub(in crate::shell) fn wf_remove_step(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix < self.wf.draft.steps.len() {
            self.wf.draft.steps.remove(ix);
            let len = self.wf.draft.steps.len();
            self.wf.selected = (len > 0).then(|| ix.min(len - 1));
            self.wf_fill_step(window, cx);
            cx.notify();
        }
    }

    /// Moves step `from` to where `to` is; the selection follows the moved step.
    pub(in crate::shell) fn wf_move_step(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let steps = &mut self.wf.draft.steps;
        if from == to || from >= steps.len() || to >= steps.len() {
            return;
        }
        let step = steps.remove(from);
        steps.insert(to, step);
        self.wf.selected = Some(to);
        self.wf_fill_step(window, cx);
        cx.notify();
    }

    /// A bot dropped on step `ix` (from the chart): it does that step, or joins its choices.
    pub(in crate::shell) fn wf_drop_bot(&mut self, ix: usize, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.wf.editing {
            return;
        }
        let Some(step) = self.wf.draft.steps.get_mut(ix) else { return };
        step.who = dropped_on(&step.who, id);
        self.wf.selected = Some(ix);
        self.wf_fill_step(window, cx);
        cx.notify();
    }

    /// Then for step `ix`: step `next` comes right after it (moved up), or (None) it ends the
    /// run (moved last). The selection follows step `ix`.
    pub(in crate::shell) fn wf_set_then(&mut self, ix: usize, next: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.wf.menu = None;
        if let Some(selected) = set_then(&mut self.wf.draft.steps, ix, next) {
            self.wf.selected = Some(selected);
            // A dry run of the old order no longer says what this one would do.
            self.wf.dry_seq += 1;
            self.wf.dry = None;
        }
        self.wf_fill_step(window, cx);
        cx.notify();
    }

    /// Who does the selected step.
    pub(in crate::shell) fn wf_set_who(&mut self, who: Who, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(step) = self.wf.selected.and_then(|ix| self.wf.draft.steps.get_mut(ix)) {
            step.who = who;
            self.wf_fill_step(window, cx);
            cx.notify();
        }
    }

    /// A worker chip under Who: picks that worker, or (choosing one of several) adds or drops
    /// them from the choices.
    pub(in crate::shell) fn wf_who_worker(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = self.wf.selected.and_then(|ix| self.wf.draft.steps.get_mut(ix)) else { return };
        match &mut step.who {
            Who::ByWhere { options, .. } => {
                if let Some(at) = options.iter().position(|option| option == id) {
                    options.remove(at);
                } else {
                    options.push(id.to_string());
                }
                cx.notify();
            },
            _ => self.wf_set_who(Who::Worker { id: id.to_string() }, window, cx),
        }
    }

    /// "One of several": the step's worker becomes the first of its choices, and back.
    pub(in crate::shell) fn wf_who_several(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = self.wf.selected.and_then(|ix| self.wf.draft.steps.get(ix)) else { return };
        let who = match &step.who {
            Who::ByWhere { options, .. } => match options.first() {
                Some(id) => Who::Worker { id: id.clone() },
                None => Who::You,
            },
            Who::Worker { id } => Who::ByWhere { options: vec![id.clone()], rule: String::new() },
            Who::You => Who::ByWhere { options: Vec::new(), rule: String::new() },
        };
        self.wf_set_who(who, window, cx);
    }

    pub(in crate::shell) fn wf_set_when(&mut self, kind: &str, cx: &mut Context<Self>) {
        let time = match &self.wf.draft.when {
            When::Weekly { time, .. } | When::Daily { time } | When::Monthly { time, .. } => time.clone(),
            When::Manual => self.wf.time.read(cx).text().trim().to_string(),
        };
        let time = if time.is_empty() { "09:00".to_string() } else { time };
        let day = match &self.wf.draft.when {
            When::Weekly { day, .. } => day.clone(),
            _ => workflow::DAYS[0].to_string(),
        };
        let date = match &self.wf.draft.when {
            When::Monthly { day, .. } => *day,
            _ => self.wf.date.read(cx).text().trim().parse::<u8>().unwrap_or(1),
        };
        self.wf.draft.when = match kind {
            "weekly" => When::Weekly { day, time },
            "daily" => When::Daily { time },
            "monthly" => When::Monthly { day: date, time },
            _ => When::Manual,
        };
        self.wf.menu = None;
        cx.notify();
    }

    /// "+" in Describe it: files whose text goes with the description. Screenshot runs take
    /// them from `LOOMFOX_PICK_FILES` (paths split by `:`), as no file dialog can be driven.
    fn wf_attach(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "screenshot")]
        if let Some(paths) = std::env::var_os("LOOMFOX_PICK_FILES") {
            let picked = std::env::split_paths(&paths).filter(|path| !path.as_os_str().is_empty());
            for path in picked {
                if !self.wf.describe.files.contains(&path) {
                    self.wf.describe.files.push(path);
                }
            }
            cx.notify();
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t!("wf.attach").into_owned().into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| {
                for path in paths {
                    if !this.wf.describe.files.contains(&path) {
                        this.wf.describe.files.push(path);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What the company offers a workflow, from what is loaded.
    pub(in crate::shell) fn wf_offer(&self) -> Offer {
        let Some(company) = self.current_company() else { return Offer::default() };
        Offer {
            company: company.name.clone(),
            workers: company
                .profiles
                .iter()
                .filter(|fox| !fox.pending)
                .map(|fox| (fox.id.clone(), fox.name.clone(), fox.role.clone().unwrap_or_default()))
                .collect(),
            projects: company.projects.iter().map(|project| project.id.clone()).collect(),
            channels: company.channels.iter().map(|channel| channel.name.clone()).collect(),
        }
    }

    /// Generate: the description (and attached files) to the company's lead worker, whose
    /// draft fills the page. A draft that can't be used says why, with Try again.
    pub(in crate::shell) fn wf_generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let description = self.wf.describe.text.read(cx).text().trim().to_string();
        if description.is_empty() {
            return;
        }
        let files = match workflow::attachments(&self.wf.describe.files) {
            Ok(files) => files,
            Err(error) => {
                self.wf.gen_error = Some(error);
                cx.notify();
                return;
            },
        };
        let offer = self.wf_offer();
        let prompt = workflow::draft_prompt(&description, &files, &offer);
        let (who, task) = match self.ask_writer(prompt, cx) {
            Ok(started) => started,
            Err(error) => {
                self.wf.gen_error = Some(error);
                cx.notify();
                return;
            },
        };
        self.wf.run += 1;
        let run = self.wf.run;
        self.wf.busy = Some(t!("wf.drafting", who = who).into_owned());
        self.wf.gen_error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let reply = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.wf.run != run {
                    return;
                }
                this.wf.busy = None;
                match reply.and_then(|reply| workflow::parse_draft(&reply, &offer).map_err(|reason| t!("wf.couldnt_draft", reason = reason).into_owned())) {
                    Ok(draft) => {
                        let draft = Workflow { id: this.wf.draft.id.clone(), created: this.wf.draft.created.clone(), paused: this.wf.draft.paused, ..draft };
                        this.wf.draft = draft;
                        this.wf.selected = (!this.wf.draft.steps.is_empty()).then_some(0);
                        this.wf.fit.set(true);
                        this.wf_fill_inputs(window, cx);
                    },
                    Err(error) => this.wf.gen_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Create workflow (or Save for one that exists): checked against the company, then written.
    pub(in crate::shell) fn wf_save(&mut self, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().and_then(|company| loomfox_core::Company::open(&company.path)) else { return };
        let draft = self.wf.draft.clone();
        let saved = if draft.id.is_empty() { workflow::create(&company, &draft) } else { workflow::save(&company, &draft) };
        match saved {
            Ok(saved) => {
                if let Some(view) = self.companies.get_mut(self.company) {
                    view.workflows.retain(|other| other.id != saved.id);
                    view.workflows.push(saved);
                    view.workflows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
                }
                self.wf.run += 1;
                self.go(Page::Workflows, cx);
            },
            Err(error) => {
                self.wf.error = Some(error);
                cx.notify();
            },
        }
    }

    /// The page's state for the screenshot harness: steps, the selection, the view, who does
    /// each step.
    #[cfg(feature = "screenshot")]
    pub(in crate::shell) fn wf_state(&self) -> String {
        let draft = &self.wf.draft;
        let who: Vec<String> = draft
            .steps
            .iter()
            .map(|step| match &step.who {
                Who::Worker { id } => id.clone(),
                Who::ByWhere { options, .. } => options.join("|"),
                Who::You => "you".into(),
            })
            .collect();
        // The selected step's "By", when it goes to one of several.
        let by = match self.wf.selected.and_then(|ix| draft.steps.get(ix)).map(|step| &step.who) {
            Some(Who::ByWhere { rule, .. }) => rule.as_str(),
            _ => "",
        };
        format!(
            "{{steps:{},sel:{:?},list:{},who:{},files:{},busy:{},by:{},dry:{},runs:{},dm:{}}}",
            draft.steps.len(),
            self.wf.selected,
            self.wf.list_view,
            who.join(","),
            self.wf.describe.files.len(),
            self.wf.busy.is_some(),
            by,
            match &self.wf.dry {
                None => "none".to_string(),
                Some(Dry::Running(_)) => "running".into(),
                Some(Dry::Done { report, .. }) => format!("done:{}", report.steps.len()),
                Some(Dry::Failed(why)) => format!("failed:{why}"),
            },
            self.current_company()
                .and_then(|company| company.workflow_runs.get(&draft.id))
                .map(|runs| runs.iter().map(|run| format!("{:?}@{}", run.status, run.step)).collect::<Vec<_>>().join("|"))
                .unwrap_or_default(),
            self.dm_state()
        )
    }

    /// Cancel and "← Workflows": the draft is dropped.
    pub(in crate::shell) fn wf_cancel(&mut self, cx: &mut Context<Self>) {
        self.wf.run += 1;
        self.wf.busy = None;
        self.wf.dry_seq += 1;
        self.wf.dry = None;
        self.go(Page::Workflows, cx);
    }

    /// The New workflow page.
    pub(in crate::shell) fn workflow_page(&self, company: &CompanyView, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let draft = &self.wf.draft;
        let saved = !draft.id.is_empty();
        let reading = saved && !self.wf.editing;
        let summary = if reading {
            {
                let when = crate::shell::organisms::workflow_status::runs_when(&draft.when);
                let when = match draft.when {
                    When::Weekly { .. } | When::Monthly { .. } => when,
                    _ => when.to_lowercase(),
                };
                t!("wf.runs_summary", when = when, summary = crate::shell::organisms::workflow_status::summary_words(draft)).into_owned()
            }
        } else {
            t!(if saved { "wf.editing_summary" } else { "wf.draft_summary" }, when = crate::shell::organisms::workflow_status::when_label(&draft.when), summary = crate::shell::organisms::workflow_status::summary_words(draft)).into_owned()
        };
        let back = probed(
            "wf-back",
            div()
                .id("wf-back")
                .flex()
                .items_center()
                .gap_1()
                .text_sm()
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|this| this.text_color(theme.foreground))
                .child(icon(ARROW_LEFT).size(px(14.0)).text_color(theme.muted_foreground))
                .child(t!("wf.workflows").to_string())
                .on_click(cx.listener(|this, _, _, cx| this.wf_cancel(cx))),
        );
        let name = probed(
            "wf-name",
            // The page's title, editable in place: underlined only while pointed at or typed in.
            div()
                .id("wf-name-edit")
                .w(px(440.0))
                .max_w_full()
                .font_family(crate::tokens::fonts::SANS)
                .font_weight(FontWeight::SEMIBOLD)
                .border_b_1()
                .border_dashed()
                .border_color(if self.wf.name.read(cx).is_focused(window) { theme.border } else { gpui::transparent_black() })
                .hover(|this| this.border_color(theme.border))
                .child(self.wf.name.clone()),
        );
        let dry = Button::new("wf-dryrun", t!("wf.dry_run").to_string())
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Sm)
            .rounded_full()
            .disabled(matches!(self.wf.dry, Some(Dry::Running(_))))
            .on_click(cx.listener(|this, _, window, cx| this.wf_dry_run(window, cx)));
        let actions = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().text_xs().text_color(theme.muted_foreground).child(if saved { t!("wf.saved").to_string() } else { t!("wf.not_saved").to_string() }))
            .child(probed(
                "wf-cancel",
                Button::new("wf-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| this.wf_cancel(cx))),
            ))
            .when(saved, |this| {
                this.child(probed(
                    "wf-run-now",
                    Button::new("wf-run-now", t!("wf.run_now").to_string())
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .rounded_full()
                        .on_click(cx.listener(|this, _, window, cx| this.wf_run_now(window, cx))),
                ))
            })
            .child(probed("wf-dryrun", dry))
            .child(probed(
                "wf-create",
                Button::new("wf-create", if saved { t!("wf.save_changes").to_string() } else { t!("wf.create_workflow").to_string() })
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(|this, _, _, cx| this.wf_save(cx))),
            ));
        let header = div()
            .flex()
            .items_end()
            .gap_4()
            .px(px(PAGE_X))
            .pt_5()
            .pb_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(back)
                    .child(if reading {
                        probed("wf-title", div().text_size(px(20.0)).font_weight(FontWeight::SEMIBOLD).truncate().child(draft.name.clone()))
                    } else {
                        name
                    })
                    .child(probed("wf-summary", div().text_sm().text_color(theme.muted_foreground).child(summary))),
            )
            .child(if reading { self.wf_view_actions(cx) } else { actions.into_any_element() });

        let left = self.workflow_left(company, theme, window, cx);
        let right = div()
            .id("wf-right")
            .w(px(400.0))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            // Scrolls on its own: the cards keep their height instead of being squeezed to fit.
            .when(reading, |this| {
                this.child(div().flex().flex_col().gap_3().pb_4().children(self.wf_view_cards(company, theme, window, cx).into_iter().map(|card| div().flex_none().w_full().min_w_0().child(card))))
            })
            .when(!reading, |this| this.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .pb_4()
                    .children(self.wf_dry_box(theme, cx).map(|dry| div().flex_none().w_full().min_w_0().child(dry)))
                    .children(self.wf_runs_card(company, theme, cx).map(|runs| div().flex_none().w_full().min_w_0().child(runs)))
                    .child(div().flex_none().child(self.wf_describe_box(theme, cx)))
                    .child(div().flex_none().child(self.wf_step_editor(company, theme, cx)))
                    .child(div().flex_none().child(self.wf_steps_card(company, theme, cx)))
                    .child(div().flex_none().child(crate::shell::templates::companies::probed_wide("wf-settings", self.wf_settings(company, theme, cx)))),
            ));

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .when_some(self.wf.error.clone(), |this, error| this.child(div().px(px(PAGE_X)).pb_2().child(probed("wf-error", error_line(error, theme)))))
            .child(div().flex_1().min_h_0().flex().gap_4().px(px(PAGE_X)).pb_6().child(left).child(right))
            .when(reading, |this| this.child(self.wf_delete_dialog(company, theme, cx)))
            .into_any_element()
    }

    /// Describe it: the prompt box, who drafts, and Generate's progress or what went wrong.
    fn wf_describe_box(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity().downgrade();
        let (attach, remove, send) = (entity.clone(), entity.clone(), entity);
        let actions = PromptActions {
            attach: Some(Rc::new(move |_, cx| {
                let _ = attach.update(cx, |this, cx| this.wf_attach(cx));
            })),
            remove: Rc::new(move |ix, _, cx| {
                let _ = remove.update(cx, |this, cx| {
                    if ix < this.wf.describe.files.len() {
                        this.wf.describe.files.remove(ix);
                    }
                    cx.notify();
                });
            }),
            send: Rc::new(move |window, cx| {
                let _ = send.update(cx, |this, cx| this.wf_generate(window, cx));
            }),
            pickers: Vec::new(),
            add: None,
            menu: None,
            note: None,
        };
        let who = self.hire_writer().ok().map(|writer| crate::shell::organisms::prompt_input::WhoLine { faces: Vec::new(), words: writer.who });
        let status = match (&self.wf.busy, &self.wf.gen_error) {
            (Some(busy), _) => Some(probed("wf-busy", div().text_sm().text_color(brand::apricot()).child(busy.clone()))),
            (None, Some(error)) => Some(probed(
                "wf-gen-error",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_sm().text_color(theme.destructive).child(error.clone()))
                    .child(probed(
                        "wf-retry",
                        Button::new("wf-retry", t!("wf.try_again").to_string())
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .on_click(cx.listener(|this, _, window, cx| this.wf_generate(window, cx))),
                    )),
            )),
            _ => None,
        };
        panel(theme)
            .border_color(brand::fox_orange().opacity(0.45))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("wf.describe_it").to_string()))
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(theme.muted_foreground).child(t!("wf.enter_hint").to_string())),
            )
            .child(prompt_input("wf-describe", &self.wf.describe, who, actions, theme, cx))
            .children(status)
            .into_any_element()
    }
}

/// Who does a step once bot `id` is dropped on it: that bot, or (a one-of-several step) its
/// choices with the bot added.
fn dropped_on(who: &Who, id: &str) -> Who {
    match who {
        Who::ByWhere { options, rule } => {
            let mut options = options.clone();
            if !options.iter().any(|option| option == id) {
                options.push(id.to_string());
            }
            Who::ByWhere { options, rule: rule.clone() }
        },
        _ => Who::Worker { id: id.to_string() },
    }
}

/// A right-hand card.
pub(in crate::shell) fn panel(theme: &Theme) -> gpui::Div {
    div().flex().flex_col().gap_3().p_4().rounded_lg().border_1().border_color(theme.border).bg(brand::panel_raised())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bot_dropped_on_a_step_takes_it_or_joins_its_choices() {
        let fern = Who::Worker { id: "fern".into() };
        assert_eq!(dropped_on(&Who::You, "fern"), fern);
        assert_eq!(dropped_on(&Who::Worker { id: "wren".into() }, "fern"), fern);
        let by = Who::ByWhere { options: vec!["wren".into()], rule: "where the fix is".into() };
        assert_eq!(dropped_on(&by, "fern"), Who::ByWhere { options: vec!["wren".into(), "fern".into()], rule: "where the fix is".into() });
        assert_eq!(dropped_on(&dropped_on(&by, "fern"), "fern"), dropped_on(&by, "fern"), "once");
    }

    #[test]
    fn then_moves_the_chosen_step_up_or_this_one_last() {
        let mut steps = vec!['a', 'b', 'c', 'd'];
        assert_eq!(set_then(&mut steps, 0, Some(2)), Some(0));
        assert_eq!(steps, ['a', 'c', 'b', 'd']);
        assert_eq!(set_then(&mut steps, 1, None), Some(3));
        assert_eq!(steps, ['a', 'b', 'd', 'c']);
        // Already so, or out of range: nothing moves.
        assert_eq!(set_then(&mut steps, 3, None), None);
        assert_eq!(set_then(&mut steps, 2, Some(1)), None);
        assert_eq!(set_then(&mut steps, 0, Some(9)), None);
        assert_eq!(steps, ['a', 'b', 'd', 'c']);
    }

    #[test]
    fn budgets_read_as_dollars() {
        assert_eq!(dollars("10"), 10.0);
        assert_eq!(dollars(" $7.5 "), 7.5);
        assert_eq!(dollars("ten"), 0.0);
        assert_eq!(budget_text(10.0), "10");
        assert_eq!(budget_text(7.5), "7.50");
        assert_eq!(budget_text(0.0), "");
    }

    /// While a draft is being written, Return and Send ask again with what you now describe, and
    /// the call on its way no longer answers.
    #[gpui::test]
    fn describing_again_overrides_the_draft_on_its_way(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/opn");
        std::fs::create_dir_all(company.join("foxes/nadia/memories")).unwrap();
        std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
        std::fs::write(company.join("foxes/nadia/fox.toml"), "name = \"Nadia\"\nagent = \"claude\"\nreports_to = \"GOD\"\n").unwrap();
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        shell.update_in(cx, |shell, window, cx| {
            shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
            shell.go(Page::Workflow, cx);
            shell.new_workflow(window, cx);
        });
        cx.run_until_parked();
        for by_return in [true, false] {
            let run = shell.update_in(cx, |shell, window, cx| {
                shell.wf.busy = Some("Nadia is drafting…".into());
                shell.wf.describe.text.update(cx, |input, cx| input.prefill("Every Tuesday, sum up the sales", cx));
                let handle = gpui::Focusable::focus_handle(shell.wf.describe.text.read(cx), cx);
                window.focus(&handle, cx);
                cx.notify();
                shell.wf.run
            });
            cx.update(|window, _| window.refresh());
            if by_return {
                cx.simulate_keystrokes("enter");
            } else {
                let send = cx.debug_bounds("wf-describe-send").expect("Send");
                cx.simulate_click(send.center(), gpui::Modifiers::default());
            }
            assert_eq!(shell.read_with(cx, |shell, _| shell.wf.run), run + 1, "asked again");
            cx.run_until_parked();
        }
    }
}
