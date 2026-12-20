//! Dry run on the New workflow page: the company's lead worker reads the company, in notes'
//! sandbox ([`loomfox_core::notes_skill`]), and says what each step would do this time. Nothing
//! is started, sent or written; the card shows the report and what it cost.

use gpui::{AnyElement, Context, FontWeight, Window, div, prelude::*, px};
use loomfox_core::workflow::{self, DryRun};

use crate::shell::Shell;
use crate::shell::organisms::workflow_chart::step_number;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::workflows::panel;
use crate::tokens::brand;
use crate::tokens::icons::{X, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// Where the last dry run is.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) enum Dry {
    /// Who is reading the company.
    Running(String),
    Done { who: String, report: DryRun },
    /// Why it gave nothing.
    Failed(String),
}

/// Who runs the dry run: the company's lead worker (its CEO, else the first hired worker who
/// reports to you), with the agent it runs and that agent's command.
pub(in crate::shell) struct Lead {
    pub name: String,
    /// What its agent can do (a dry run needs a read-only run held to one folder).
    pub caps: &'static loomfox_core::agents::Caps,
    pub command: String,
    pub model: String,
    /// Its run on Ollama, when it runs there.
    pub ollama: Option<loomfox_core::ollama::Run>,
}

impl Shell {
    pub(in crate::shell) fn wf_lead(&self) -> Result<Lead, String> {
        let company = self.current_company().ok_or("Open a company first.")?;
        let lead = crate::shell::organisms::workflow_chat::lead_of(company).ok_or("A dry run is done by your lead bot. Hire one first.")?;
        let agent = self.agents.worker_agent(&lead.agent);
        if agent.is_empty() {
            return Err(self.agents.no_agent());
        }
        let spec = self.agents.spec(&agent).ok_or_else(|| format!("{} runs an agent Loomfox doesn't know.", lead.name))?;
        // A lead on Ollama reads on Ollama, or not at all.
        let ollama = loomfox_core::ollama::run_for(&company.path, &lead.id, spec.caps)?;
        Ok(Lead { name: lead.name.clone(), caps: spec.caps, command: spec.command.clone(), model: loomfox_core::worker::model(&company.path, &lead.id), ollama })
    }

    /// Dry run: the draft as it stands (saved or not) to the lead, off the UI thread.
    pub(in crate::shell) fn wf_dry_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.wf.dry, Some(Dry::Running(_))) {
            return;
        }
        let Some(company) = self.current_company() else { return };
        let company_path = company.path.clone();
        let fail = |this: &mut Shell, why: String, cx: &mut Context<Shell>| {
            this.wf.dry = Some(Dry::Failed(why));
            cx.notify();
        };
        if self.wf.draft.steps.is_empty() {
            return fail(self, "Couldn't dry-run that: there are no steps yet.".into(), cx);
        }
        let lead = match self.wf_lead() {
            Ok(lead) => lead,
            Err(why) => return fail(self, why, cx),
        };
        // An agent that can't be held to the company's folder (Codex): refused before anything runs.
        if let Err(why) = workflow::dry_run_args(lead.caps, &company_path) {
            return fail(self, format!("{why}."), cx);
        }
        let draft = self.wf.draft.clone();
        let offer = self.wf_offer();
        let scratch = loomfox_core::hire::scratch_dir(&crate::ui_state::state_dir().unwrap_or_else(std::env::temp_dir));
        self.wf.dry_seq += 1;
        let seq = self.wf.dry_seq;
        self.wf.dry = Some(Dry::Running(lead.name.clone()));
        cx.notify();
        let (caps, command, who, model, ollama) = (lead.caps, lead.command, lead.name, lead.model, lead.ollama);
        let job = cx.background_executor().spawn(async move {
            let (program, path) = crate::shell::pages::hire_page::agent_program(&command)?;
            let runner = loomfox_core::notes_skill::Agent { caps, program: &program, path: &path, model: &model, ollama: ollama.as_ref() };
            workflow::dry_run(&company_path, &draft, &offer, &runner, &scratch, crate::shell::pages::hire_page::DRAFT_TIMEOUT)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                // A newer dry run, or a page closed meanwhile, drops this one.
                if this.wf.dry_seq != seq {
                    return;
                }
                this.wf.dry = Some(match result {
                    Ok(report) => Dry::Done { who, report },
                    Err(error) => {
                        let short: String = error.lines().next().unwrap_or_default().chars().take(160).collect();
                        Dry::Failed(format!("Couldn't dry-run that: {}.", short.trim().trim_end_matches('.')))
                    },
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// The dry run's card: who is reading, or the report per step with its cost, or why not.
    pub(in crate::shell) fn wf_dry_box(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dry = self.wf.dry.as_ref()?;
        let close = probed(
            "wf-dry-close",
            div()
                .id("wf-dry-close")
                .cursor_pointer()
                .child(icon(X).size(px(14.0)).text_color(theme.muted_foreground))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.wf.dry_seq += 1;
                    this.wf.dry = None;
                    cx.notify();
                })),
        );
        let head = |title: String, aside: Option<String>| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).truncate().child(title))
                .children(aside.map(|aside| probed("wf-dry-cost", div().font_features(crate::tokens::fonts::numeric()).text_xs().text_color(brand::apricot()).child(aside))))
                .child(close)
        };
        let body = match dry {
            // A placeholder per step, shaped like what each would do.
            Dry::Running(who) => panel(theme)
                .child(head("Dry run".into(), None))
                .child(probed("wf-dry-busy", div().text_sm().text_color(brand::apricot()).child(format!("{who} is reading the company…"))))
                .children((0..self.wf.draft.steps.len().max(1)).map(|ix| {
                    crate::shell::atoms::waiting::placeholder(&format!("wf-dry-{ix}"), &[(0.45, 12.0), (1.0, 10.0), (0.8, 10.0)], 6.0, cx)
                })),
            Dry::Failed(why) => panel(theme).child(head("Dry run".into(), None)).child(probed(
                "wf-dry-error",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_sm().text_color(theme.destructive).child(why.clone()))
                    .child(probed(
                        "wf-dry-retry",
                        Button::new("wf-dry-retry", "Try again")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .on_click(cx.listener(|this, _, window, cx| this.wf_dry_run(window, cx))),
                    )),
            )),
            Dry::Done { who, report } => {
                let cost = match report.usd_micros {
                    Some(micros) => format!("${:.2}", micros as f64 / 1_000_000.0),
                    None => "cost unknown".into(),
                };
                let rows = report.steps.iter().enumerate().map(|(ix, would)| {
                    let title = self.wf.draft.steps.get(ix).map(|step| step.title.clone()).unwrap_or_default();
                    probed(
                        format!("wf-dry-step-{ix}"),
                        // Full width and allowed to shrink, so a long line wraps inside the panel.
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .gap_3()
                            .child(step_number(ix + 1, false, 20.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                                    .child(div().w_full().text_sm().text_color(theme.muted_foreground).child(would.clone())),
                            ),
                    )
                });
                panel(theme)
                    .w_full()
                    .border_color(brand::fox_orange())
                    .child(head(format!("Dry run · {who}"), Some(cost)))
                    .children(rows)
                    .when(!report.notes.is_empty(), |this| {
                        this.child(probed("wf-dry-notes", div().text_sm().text_color(brand::apricot()).child(report.notes.clone())))
                    })
                    .child(div().text_xs().text_color(theme.muted_foreground).child("Nothing was started, sent or written."))
            },
        };
        let running = matches!(dry, Dry::Running(_));
        Some(probed("wf-dry", div().w_full().child(crate::shell::atoms::waiting::settled("wf-dry", running, body, cx))))
    }
}
