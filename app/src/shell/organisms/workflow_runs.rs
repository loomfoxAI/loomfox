//! Running workflows from the app: Run now, the runs a workflow has had, and the minute check
//! that starts a scheduled workflow (at most once per slot) and moves runs on once you decide
//! their approvals. The steps themselves run as workers' dispatches (loomfox-host's
//! `summon::step`); a step's `loomfox done` starts the next one, and this is the backstop.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*, px};
use loomfox_core::time::Local;
use loomfox_core::workflow_run::{self, Next, Run, Status};

use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::workflows::panel;
use crate::tokens::brand;
use crate::tokens::theme::Theme;

/// How often the app checks schedules and decided approvals.
const TICK: Duration = Duration::from_secs(60);

/// Starts the steps `moved` says to start, each as its worker's dispatch. Returns what failed.
fn start_steps(globe: &Path, company: &loomfox_core::Company, moved: Vec<Result<(loomfox_core::workflow::Workflow, Run, Next), String>>) -> Vec<String> {
    let mut failed = Vec::new();
    for result in moved {
        match result {
            Ok((workflow, mut run, next)) => {
                let host = || crate::host::shared().ok_or_else(|| "The session host isn't running".to_string());
                if let Err(why) = crate::host::summon::step(host, globe, company, &mut run, &next) {
                    failed.push(format!("{}: {why}", workflow.name));
                }
            },
            Err(why) => failed.push(why),
        }
    }
    failed
}

/// Moves on every run whose approval you decided, and (with `now`) starts the workflows due
/// then. Blocking: call it off the UI thread.
pub(in crate::shell) fn advance(company: &Path, globe: &Path, now: Option<Local>) -> Vec<String> {
    let Some(view) = loomfox_core::Company::open(company) else { return Vec::new() };
    workflow_run::reconcile(&view);
    let mut moved = workflow_run::on_decisions(&view);
    if let Some(now) = now {
        moved.extend(workflow_run::start_due(&view, &now));
    }
    start_steps(globe, &view, moved)
}

/// The local time schedules are checked against. Screenshot runs may set it
/// (`LOOMFOX_LOCAL_NOW=2026-12-07_09:05_0`: date, time, weekday from Monday = 0).
pub(in crate::shell) fn local_now() -> Local {
    #[cfg(feature = "screenshot")]
    if let Ok(fake) = std::env::var("LOOMFOX_LOCAL_NOW") {
        let parts: Vec<&str> = fake.split(['_', ' ']).collect();
        if let [date, hm, weekday] = parts[..]
            && let Ok(weekday) = weekday.parse()
        {
            return Local { date: date.into(), weekday, hm: hm.into() };
        }
    }
    loomfox_core::time::local(loomfox_core::time::now_secs())
}

/// A run's one line: how it stands, and who has it or why it stopped.
pub(in crate::shell) fn run_line(run: &Run, steps: usize, company: &CompanyView) -> String {
    let name = |id: &str| company.fox_name(id);
    let at = (run.step + 1).min(steps.max(1));
    match run.status {
        Status::Running => match run.current().and_then(|step| step.worker.as_deref()) {
            Some(worker) => format!("Step {at} of {steps} · {}", name(worker)),
            None => format!("Step {at} of {steps}"),
        },
        Status::WaitingYou => format!("Step {at} of {steps} · waiting for you"),
        Status::Paused | Status::Stopped | Status::Failed if !run.reason.is_empty() => format!("{} · {}", run.status.label(), run.reason),
        status => status.label().to_string(),
    }
}

/// The slot `workflow` missed (over a day ago, with no run since), if it did.
pub(in crate::shell) fn missed_of(workflow: &loomfox_core::workflow::Workflow, company: &CompanyView) -> Option<(String, String)> {
    let now = local_now();
    let created = loomfox_core::time::parse_rfc3339(&workflow.created).map(loomfox_core::time::local).unwrap_or_else(|| now.clone());
    let runs = company.workflow_runs.get(&workflow.id).map(Vec::as_slice).unwrap_or_default();
    workflow_run::missed(workflow, runs, &now, &created)
}

/// "Missed Mon 09:00 · Run now", Run now starting it.
pub(in crate::shell) fn missed_line(
    id: String,
    label: &str,
    theme: &Theme,
    run: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    probed(
        id.clone(),
        div()
            .flex()
            .gap_1()
            .text_sm()
            .text_color(brand::apricot())
            .child(format!("Missed {label} ·"))
            .child(probed(
                format!("{id}-run"),
                div()
                    .id(SharedString::from(format!("{id}-run")))
                    .text_color(theme.foreground)
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .child("Run now")
                    .on_click(run),
            )),
    )
}

/// Every run record in `company` with its size and when it changed: what the minute check
/// compares to know whether to reload.
fn runs_stamp(company: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut found: Vec<_> = loomfox_core::workflow::list(company)
        .iter()
        .flat_map(|workflow| loomfox_core::workflow_run::list(company, &workflow.id))
        .filter_map(|run| {
            let meta = std::fs::metadata(&run.file).ok()?;
            Some((run.file.clone(), meta.len(), meta.modified().ok()?))
        })
        .collect();
    found.sort();
    found
}

impl Shell {
    /// Checks schedules and decided approvals every [`TICK`], off the UI thread. Screenshot
    /// runs check only when `LOOMFOX_WORKFLOW_TICK` is set, then every couple of seconds.
    pub(in crate::shell) fn start_workflow_ticks(&mut self, cx: &mut Context<Self>) {
        let every = if cfg!(feature = "screenshot") {
            match std::env::var_os("LOOMFOX_WORKFLOW_TICK") {
                Some(_) => Duration::from_secs(2),
                None => return,
            }
        } else {
            TICK
        };
        cx.spawn(async move |this, cx| {
            // The first check comes as Loomfox opens: a slot missed by under a day runs then.
            let mut first = true;
            let mut stamp: Vec<Vec<(PathBuf, u64, std::time::SystemTime)>> = Vec::new();
            loop {
                if !first {
                    cx.background_executor().timer(every).await;
                }
                first = false;
                let Ok(places) = this.update(cx, |this, _| {
                    this.companies.iter().map(|company| (company.path.clone(), company.globe.clone())).collect::<Vec<(PathBuf, PathBuf)>>()
                }) else {
                    return;
                };
                let now = local_now();
                let (failed, seen) = cx
                    .background_executor()
                    .spawn(async move {
                        let failed: Vec<String> = places.iter().flat_map(|(company, globe)| advance(company, globe, Some(now.clone()))).collect();
                        (failed, places.iter().map(|(company, _)| runs_stamp(company)).collect::<Vec<_>>())
                    })
                    .await;
                // Reloading the companies is the costly part: only when a run record changed.
                let changed = seen != stamp;
                stamp = seen;
                if this
                    .update(cx, |this, cx| {
                        if let Some(why) = failed.into_iter().next() {
                            this.wf.run_note = Some(why);
                        }
                        if changed {
                            this.reload(cx);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }

    /// After you decide a workflow's approval: its run moves on now, not at the next tick.
    pub(in crate::shell) fn advance_workflows(&mut self, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let (path, globe) = (company.path.clone(), company.globe.clone());
        let job = cx.background_executor().spawn(async move { advance(&path, &globe, None) });
        cx.spawn(async move |this, cx| {
            let failed = job.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(why) = failed.into_iter().next() {
                    this.co.error = Some(why);
                }
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Run now: the saved workflow's first step starts.
    pub(in crate::shell) fn wf_run_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wf_run(self.wf.draft.id.clone(), window, cx);
    }

    /// Starts workflow `id`'s run; what happened shows on its page (Runs) and the list.
    pub(in crate::shell) fn wf_run(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let (path, globe) = (company.path.clone(), company.globe.clone());
        let Ok(workflow) = loomfox_core::workflow::load(&path, &id) else { return };
        self.wf.run_note = Some("Starting…".into());
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let view = loomfox_core::Company::open(&path).ok_or("The company can't be read.")?;
            let (mut run, next) = workflow_run::start_now(&view, &workflow)?;
            let host = || crate::host::shared().ok_or_else(|| "The session host isn't running".to_string());
            crate::host::summon::step(host, &globe, &view, &mut run, &next)?;
            Ok::<_, String>(())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                // Started: the run's own row says where it is; only a failure needs a line.
                this.wf.run_note = result.err().map(|why| format!("Couldn't run it: {}", why.trim_end_matches('.')));
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Stop on a run's working step: the run reads as stopped and that step's session ends.
    pub(in crate::shell) fn wf_stop_run(&mut self, workflow: String, run: String, cx: &mut Context<Self>) {
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        let job = cx.background_executor().spawn(async move {
            let view = loomfox_core::Company::open(&path).ok_or("The company can't be read.")?;
            let mut found = workflow_run::get(&path, &workflow, &run).ok_or("That run is gone.")?;
            crate::host::summon::stop(crate::host::shared().as_ref(), &view, &mut found)?;
            Ok::<_, String>(())
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.wf.run_note = result.err().map(|why| format!("Couldn't stop it: {}", why.trim_end_matches('.')));
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// A saved workflow's runs, newest first, with Run now's outcome above them.
    pub(in crate::shell) fn wf_runs_card(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = &self.wf.draft.id;
        if id.is_empty() {
            return None;
        }
        let runs = company.workflow_runs.get(id).cloned().unwrap_or_default();
        let steps = self.wf.draft.steps.len();
        let rows = runs.iter().take(5).enumerate().map(|(ix, run)| {
            let when = match &run.slot {
                Some(slot) => format!("scheduled · {slot}"),
                None => match loomfox_core::time::parse_rfc3339(&run.started).map(loomfox_core::time::local) {
                    Some(at) => format!("by you · {} {}", at.date, at.hm),
                    None => "by you".to_string(),
                },
            };
            let color = match run.status {
                Status::Done => theme.muted_foreground,
                Status::WaitingYou | Status::Paused => brand::apricot(),
                Status::Failed | Status::Stopped => theme.destructive,
                Status::Running => brand::fox_orange(),
            };
            probed(
                format!("wf-run-{ix}"),
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .py_1()
                    .child(div().text_sm().text_color(color).child(run_line(run, steps, company)))
                    .child(div().font_features(crate::tokens::fonts::numeric()).text_xs().text_color(theme.muted_foreground).child(when)),
            )
        });
        let body = panel(theme)
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Runs"))
            .when_some(self.wf.run_note.clone(), |this, note| this.child(probed("wf-run-note", div().text_sm().text_color(brand::apricot()).child(note))))
            .children(company.workflows.iter().find(|workflow| workflow.id == *id).and_then(|workflow| missed_of(workflow, company)).map(|(_, label)| {
                missed_line("wf-missed".into(), &label, theme, cx.listener(|this, _, window, cx| this.wf_run_now(window, cx)))
            }))
            .when(runs.is_empty(), |this| {
                this.child(probed("wf-runs-empty", div().text_sm().text_color(theme.muted_foreground).child("No runs yet.")))
            })
            .children(rows);
        Some(probed("wf-runs", div().w_full().max_w(px(400.0)).child(body)))
    }
}
