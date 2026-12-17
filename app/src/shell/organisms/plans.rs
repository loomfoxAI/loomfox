//! The status bar's Plans segment and its usage popover: each AI agent's plan, how much of each
//! window is used and when it resets ([`crate::plan_usage`] reads them). Laid out after Orca's
//! status-bar usage popover (MIT; see THIRD_PARTY_NOTICES.md).

use std::sync::Arc;

use gpui::{AnyElement, Context, Div, FontWeight, div, prelude::*, px};
use loomfox_core::time::ago;

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{ARROW_DOWN, CHEVRON_LEFT, CHEVRON_RIGHT, REFRESH_CCW, icon};
use crate::plan_usage::{self, Agent, Meter, Reading, Source, Usage};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::popover::{Align, Popover, Side};
use crate::ui::progress::Progress;
use crate::ui::separator::Separator;
use crate::ui::tabs::Tabs;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::shell) enum PlansView {
    #[default]
    List,
    Agent(Agent),
    History,
}

pub(in crate::shell) struct PlansUi {
    pub usage: Usage,
    pub source: Arc<dyn Source>,
    pub open: bool,
    pub compact: bool,
    /// Sorted by the most used window (else by name).
    pub by_used: bool,
    pub view: PlansView,
}

impl Default for PlansUi {
    fn default() -> Self {
        let mut usage = Usage::default();
        usage.load_history(history_file());
        Self { usage, source: plan_usage::source(), open: false, compact: false, by_used: true, view: PlansView::List }
    }
}

fn history_file() -> Option<std::path::PathBuf> {
    crate::ui_state::state_dir().map(|dir| dir.join("plan-usage.json"))
}

fn now() -> u64 {
    loomfox_core::time::now_secs()
}


fn pct(used: f32) -> String {
    format!("{}%", used.round() as i64)
}

impl Shell {
    /// Asks the agents that are due, off the UI thread; `manual` is the Refresh button.
    pub(in crate::shell) fn refresh_plans(&mut self, manual: bool, cx: &mut Context<Self>) {
        // Before the login shell's PATH is read, no agent counts as installed yet.
        if self.agents.found.is_empty() {
            return;
        }
        let due = self.plans.usage.due(now(), manual);
        if due.is_empty() {
            return;
        }
        self.plans.usage.fetching = true;
        let source = self.plans.source.clone();
        let asks: Vec<(Agent, Option<std::path::PathBuf>)> =
            due.into_iter().map(|agent| (agent, self.agents.found.get(agent.id()).cloned().flatten())).collect();
        let task = cx.background_executor().spawn(async move {
            asks.into_iter()
                .map(|(agent, command)| (agent, source.fetch(agent, command.as_deref())))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            let _ = this.update(cx, |this, cx| {
                this.plans.usage.apply(results, now());
                this.plans.usage.save_history(history_file());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The agents the popover lists: installed ones, and any with a reading of their plan.
    fn plan_agents(&self) -> Vec<Agent> {
        let mut agents: Vec<Agent> = Agent::ALL
            .into_iter()
            .filter(|agent| {
                let installed = self.agents.found.get(agent.id()).is_some_and(Option::is_some);
                let read = matches!(self.plans.usage.readings.get(agent), Some((Reading::Ok { .. }, _)));
                (installed || read) && !matches!(self.plans.usage.readings.get(agent), Some((Reading::NotInstalled, _)))
            })
            .collect();
        if self.plans.by_used {
            let used = |agent: &Agent| self.plans.usage.readings.get(agent).map(|(r, _)| r.most_used()).unwrap_or(-1.0);
            agents.sort_by(|a, b| used(b).total_cmp(&used(a)));
        }
        agents
    }

    fn reading(&self, agent: Agent) -> Option<&Reading> {
        self.plans.usage.readings.get(&agent).map(|(reading, _)| reading)
    }

    /// The status bar's Plans segment: signed-in agents only; a click opens the popover.
    pub(in crate::shell) fn plans_segment(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = now();
        // Each signed-in agent: its mark, the meter of its most used window, and when that resets.
        let segments: Vec<AnyElement> = self
            .plan_agents()
            .into_iter()
            .filter(|agent| self.agents.found.get(agent.id()).is_some_and(Option::is_some))
            .filter_map(|agent| match self.reading(agent) {
                Some(Reading::Ok { meters, .. }) => Some((agent, plan_usage::footer_meter(meters)?)),
                _ => None,
            })
            .map(|(agent, meter)| {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(crate::shell::organisms::menu::agent_mark(agent.id(), agent.name(), 13.0))
                    .child(crate::shell::organisms::budgets::meter(56.0, meter.used / 100.0, theme.muted_foreground))
                    .child(pct(meter.used))
                    .when_some(meter.resets_at, |this, at| this.child(format!("· {}", plan_usage::until(at, now))))
                    .into_any_element()
            })
            .collect();
        let empty = segments.is_empty();
        let trigger = div()
            .id("plans")
            .flex()
            .items_center()
            .gap(px(18.0))
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .hover(|this| this.bg(brand::panel_raised()))
            // With no plan read yet, the word opens the popover.
            .when(empty, |this| this.child(div().flex_none().child(t!("plans.plans"))))
            .children(segments);
        let open = self.plans.open;
        Popover::new("plans-popover", open)
            .side(Side::Top)
            .align(Align::Start)
            .width(px(400.0))
            .padded(false)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.plans.open = *open;
                this.plans.view = PlansView::List;
                if *open {
                    this.refresh_plans(false, cx);
                }
                cx.notify();
            }))
            .trigger(probed("plans", trigger))
            .when(open, |this| this.child(self.plans_popover(theme, cx)))
            .into_any_element()
    }

    fn plans_popover(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let body = match self.plans.view {
            PlansView::List => self.plans_list(theme, cx),
            PlansView::Agent(agent) => self.plan_detail(agent, theme, cx),
            PlansView::History => self.plans_history(theme, cx),
        };
        div().flex().flex_col().text_sm().child(body).into_any_element()
    }

    fn plans_header(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let fetching = self.plans.usage.fetching;
        let checked = self.plans.usage.last_refresh.map(|at| String::from(t!("plans.checked_ago", ago = crate::i18n::ago(at, now()))));
        let refresh = Button::new("plans-refresh", if fetching { t!("plans.checking") } else { t!("plans.refresh") })
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::Xs)
            .leading(icon(REFRESH_CCW).size(px(12.0)).text_color(theme.muted_foreground))
            .on_click(cx.listener(|this, _, _, cx| this.refresh_plans(true, cx)));
        let sort = Button::new("plans-sort", if self.plans.by_used { t!("plans.sort_used") } else { t!("plans.sort_name") })
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::Xs)
            .trailing(icon(ARROW_DOWN).size(px(12.0)).text_color(theme.muted_foreground))
            .on_click(cx.listener(|this, _, _, cx| {
                this.plans.by_used = !this.plans.by_used;
                cx.notify();
            }));
        let tabs = Tabs::new("plans-mode", usize::from(self.plans.compact)).tab(t!("plans.detailed")).tab(t!("plans.compact")).on_select(
            cx.listener(|this, ix: &usize, _, cx| {
                this.plans.compact = *ix == 1;
                cx.notify();
            }),
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .pt_3()
            .pb_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("plans.usage_all_agents")))
                    .child(probed("plans-refresh", refresh)),
            )
            .child(
                div().flex().items_center().justify_between().child(probed("plans-mode", tabs)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .children(checked)
                        .child(t!("plans.sort_by"))
                        .child(probed("plans-sort", sort)),
                ),
            )
    }

    fn plans_list(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = now();
        let agents = self.plan_agents();
        let rows: Vec<AnyElement> =
            agents.iter().enumerate().map(|(ix, agent)| self.plan_row(ix, *agent, now, theme, cx)).collect();
        let empty = agents.is_empty().then(|| {
            div()
                .px_3()
                .py_2()
                .text_color(theme.muted_foreground)
                .child(t!("plans.no_agent_plan"))
        });
        let footer = div()
            .flex()
            .justify_between()
            .px_2()
            .py_1p5()
            .child(probed(
                "plans-history",
                Button::new("plans-history", t!("plans.details_history"))
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.plans.view = PlansView::History;
                        cx.notify();
                    })),
            ))
            .child(probed(
                "plans-accounts",
                Button::new("plans-accounts", t!("plans.manage_accounts"))
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.plans.open = false;
                        this.open_agent_settings(cx);
                        cx.notify();
                    })),
            ));
        div()
            .flex()
            .flex_col()
            .child(self.plans_header(theme, cx))
            .child(Separator::horizontal())
            .child(div().flex().flex_col().py_1().children(rows).children(empty))
            .child(Separator::horizontal())
            .child(footer)
            .into_any_element()
    }

    fn plan_title(&self, agent: Agent) -> String {
        match self.reading(agent) {
            Some(Reading::Ok { plan: Some(plan), .. }) => format!("{} · {plan}", agent.name()),
            _ => agent.name().to_string(),
        }
    }

    fn plan_row(&self, ix: usize, agent: Agent, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let compact = self.plans.compact;
        let reading = self.reading(agent);
        let chevron = icon(CHEVRON_RIGHT).size(px(14.0)).text_color(theme.muted_foreground);
        let mark = crate::shell::atoms::logos::agent_mark(agent.id(), agent.name(), if compact { 16.0 } else { 22.0 });
        let status: Option<String> = match reading {
            None => Some(t!("plans.checking").into()),
            Some(reading) => reading.message(agent),
        };
        let meters = reading.map(Reading::meters).unwrap_or_default();
        let resets = plan_usage::next_reset(meters, now);
        let line = div()
            .flex()
            .items_center()
            .gap_2()
            .child(mark)
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(self.plan_title(agent)))
            .when_some(status.clone(), |this, status| {
                this.child(div().flex_none().text_xs().text_color(brand::apricot()).child(status))
            })
            .when(status.is_none() && compact, |this| {
                let short: Vec<String> =
                    meters.iter().map(|meter| format!("{} {}", meter.label, pct(meter.used))).collect();
                this.child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(short.join(" · ")))
            })
            .when_some(resets.clone().filter(|_| !compact), |this, resets| {
                this.child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(resets))
            })
            .child(chevron);
        let bars = (!compact && status.is_none()).then(|| {
            div().flex().flex_col().gap_1().pl(px(30.0)).children(
                meters.iter().enumerate().map(|(m, meter)| meter_line(("plan-meter", ix * 10 + m), meter, theme)),
            )
        });
        probed_row(
            format!("plans-row-{ix}"),
            div()
                .id(("plans-row", ix))
                .flex()
                .flex_col()
                .gap_1p5()
                .mx_1()
                .px_2()
                .py(px(if compact { 6.0 } else { 8.0 }))
                .rounded_md()
                .cursor_pointer()
                .hover(|this| this.bg(brand::panel_raised()))
                .child(line)
                .children(bars)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.plans.view = PlansView::Agent(agent);
                    cx.notify();
                })),
        )
    }

    fn back(&self, title: String, theme: &Theme, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .pt_2()
            .pb_1()
            .child(probed(
                "plans-back",
                Button::new("plans-back", "")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .icon_only()
                    .leading(icon(CHEVRON_LEFT).size(px(14.0)).text_color(theme.muted_foreground))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.plans.view = PlansView::List;
                        cx.notify();
                    })),
            ))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
    }

    fn plan_detail(&self, agent: Agent, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = now();
        let (reading, checked) = match self.plans.usage.readings.get(&agent) {
            Some((reading, at)) => (Some(reading), Some(*at)),
            None => (None, None),
        };
        let section = |title: &str| {
            div()
                .pt_2()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(title.to_string())
        };
        let mut body = div().flex().flex_col().gap_1p5().px_3().pb_3();
        body = body.child(section(&t!("plans.plan_usage_section")));
        match reading {
            Some(Reading::Ok { meters, .. }) => {
                for (ix, meter) in meters.iter().enumerate() {
                    let when = meter
                        .resets_at
                        .filter(|at| *at > now)
                        .map(|at| String::from(t!("plans.resets_in", when = plan_usage::until(at, now))))
                        .unwrap_or_default();
                    body = body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div().flex().justify_between().text_xs().child(meter.long_label()).child(
                                    div()
                                        .text_color(theme.muted_foreground)
                                        .child(t!("plans.used", percent = pct(meter.used), when = when)),
                                ),
                            )
                            .child(Progress::new(meter.used).id(("plan-detail-meter", ix))),
                    );
                }
            },
            Some(other) => {
                body = body.child(div().text_xs().text_color(brand::apricot()).children(other.message(agent)));
            },
            None => body = body.child(div().text_xs().text_color(theme.muted_foreground).child(t!("plans.checking"))),
        }
        if let Some(at) = checked {
            body = body
                .child(div().text_xs().text_color(theme.muted_foreground).child(t!("plans.checked_ago", ago = crate::i18n::ago(at, now))));
        }
        body = body.child(section(&t!("plans.recent_readings"))).child(self.history_lines(agent, 5, theme));
        // Dollars are a different measure: what this company's sessions would cost at API prices.
        let company = self.current_company();
        let spend = company.map(|company| {
            let usd: f64 = loomfox_core::usage::read_month(&company.path, &loomfox_core::usage::this_month())
                .into_iter()
                .filter(|line| line.agent == agent.id())
                .filter_map(|line| line.usd)
                .sum();
            t!("plans.company_spend", company = company.name, amount = format!("${usd:.2}"), agent = agent.name()).to_string()
        });
        body = body
            .child(section(&t!("plans.companies_spend")))
            .child(div().text_xs().children(spend));
        div().flex().flex_col().child(self.back(self.plan_title(agent), theme, cx)).child(body).into_any_element()
    }

    fn history_lines(&self, agent: Agent, count: usize, theme: &Theme) -> Div {
        let now = now();
        let samples: Vec<_> =
            self.plans.usage.history.iter().rev().filter(|sample| sample.agent == agent).take(count).collect();
        let lines = samples.iter().map(|sample| {
            let values: Vec<String> =
                sample.meters.iter().map(|meter| format!("{} {}", meter.label, pct(meter.used))).collect();
            div()
                .flex()
                .justify_between()
                .text_xs()
                .child(div().text_color(theme.muted_foreground).child(ago(sample.at, now)))
                .child(values.join(" · "))
        });
        div().flex().flex_col().gap_0p5().children(lines).when(samples.is_empty(), |this| {
            this.child(div().text_xs().text_color(theme.muted_foreground).child(t!("plans.no_readings")))
        })
    }

    fn plans_history(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let agents = self.plan_agents();
        let blocks = agents.iter().map(|agent| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_xs().font_weight(FontWeight::MEDIUM).child(self.plan_title(*agent)))
                .child(self.history_lines(*agent, 8, theme))
        });
        div()
            .flex()
            .flex_col()
            .child(self.back(t!("plans.details_history").into(), theme, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_3()
                    .pb_3()
                    .child(div().text_xs().text_color(theme.muted_foreground).child(
                        t!(
                            "plans.history_help",
                            minutes = crate::i18n::count((plan_usage::REFRESH_SECS / 60) as usize, "plans.minutes")
                        ),
                    ))
                    .children(blocks),
            )
            .into_any_element()
    }
}

fn meter_line(id: (&'static str, usize), meter: &Meter, theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .child(div().w(px(40.0)).flex_none().text_color(theme.muted_foreground).child(meter.label.clone()))
        .child(div().flex_1().child(Progress::new(meter.used).id(id)))
        .child(div().w(px(34.0)).flex_none().text_right().child(pct(meter.used)))
}

fn probed_row(name: String, element: impl IntoElement) -> AnyElement {
    crate::shell::templates::companies::probed_wide(name, element)
}
