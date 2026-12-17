//! The New workflow page's right side, under Describe it: the selected step (its title, its
//! rule, who does it and where it goes next), the steps in order (drag to reorder), and the
//! workflow's settings (when it runs, its budget per run, where it works).

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use loomfox_core::workflow::{DAYS, When, Who};

use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::organisms::workflow_chart::{BotDrag, StepDrag, step_number};
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::probed_wide;
use crate::shell::pages::org_chart::{hex, line_color};
use crate::shell::pages::workflows::{panel, who_label};
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_DOWN, TRASH_2, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::Align;

/// A choice chip under Who: filled when chosen.
fn chip(id: impl Into<SharedString>, label: String, on: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    div()
        .id(gpui::ElementId::Name(id))
        .px_3()
        .py(px(5.0))
        .rounded_full()
        .border_1()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .when(on, |this| this.bg(theme.foreground).text_color(theme.background).border_color(theme.foreground))
        .when(!on, |this| this.border_color(theme.border).text_color(theme.foreground).hover(|this| this.bg(theme.accent)))
        .child(label)
}

/// A settings line: its label on the left, its control on the right.
fn setting(label: impl Into<gpui::SharedString>, control: impl IntoElement, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_2()
        .border_t_1()
        .border_color(line_color())
        .child(div().flex_1().text_sm().text_color(theme.muted_foreground).child(label.into()))
        .child(control)
}

/// A dropdown trigger: its value and a chevron.
fn trigger(text: String, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_md()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|this| this.bg(theme.accent))
        .child(text)
        .child(icon(CHEVRON_DOWN).size(px(14.0)).text_color(theme.muted_foreground))
}

impl Shell {
    /// The selected step: its title and rule, Who, and Then.
    pub(in crate::shell) fn wf_step_editor(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let draft = &self.wf.draft;
        let Some((ix, step)) = self.wf.selected.and_then(|ix| draft.steps.get(ix).map(|step| (ix, step))) else {
            return panel(theme)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("wf.col_steps").to_string()))
                .child(crate::shell::templates::companies::probed_wide(
                    "wf-no-step",
                    div().text_sm().text_color(theme.muted_foreground).child(t!("wf.no_step").to_string()),
                ))
                .into_any_element();
        };
        let several = matches!(step.who, Who::ByWhere { .. });
        let chosen = |id: &str| step.who.workers().contains(&id);
        let mut who = div().flex().flex_wrap().items_center().gap_2().child(div().w(px(44.0)).text_sm().text_color(theme.muted_foreground).child(t!("wf.who").to_string()));
        for fox in company.profiles.iter().filter(|fox| !fox.pending) {
            let id = fox.id.clone();
            who = who.child(probed(
                format!("wf-who-{}", fox.id),
                chip(format!("wf-who-{}", fox.id), fox.name.clone(), chosen(&fox.id), theme)
                    .on_click(cx.listener(move |this, _, window, cx| this.wf_who_worker(&id, window, cx))),
            ));
        }
        who = who
            .child(probed(
                "wf-who-you",
                chip("wf-who-you", t!("common.you").into_owned(), step.who == Who::You, theme)
                    .on_click(cx.listener(|this, _, window, cx| this.wf_set_who(Who::You, window, cx))),
            ))
            .child(probed(
                "wf-who-several",
                chip("wf-who-several", t!("wf.one_of_several").into_owned(), several, theme)
                    .on_click(cx.listener(|this, _, window, cx| this.wf_who_several(window, cx))),
            ));
        let then = match draft.steps.get(ix + 1) {
            Some(next) => t!("wf.hand_off_lower", n = ix + 2, title = next.title).into_owned(),
            None if step.who == Who::You => t!("wf.ends_once_approve").into_owned(),
            None => t!("wf.ends_here").into_owned(),
        };
        // Then: which step comes next. Runs go in order, so picking a later step moves it up to
        // come next, and ending here moves this step last.
        let last = ix + 1 == draft.steps.len();
        let mut then_menu = DropdownMenu::new("wf-then-menu", self.wf.menu == Some("then"))
            .align(Align::Start)
            .width(px(280.0))
            .trigger(trigger(then, theme).text_xs().text_color(brand::apricot()))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.wf.menu = open.then_some("then");
                cx.notify();
            }));
        for (next, step) in draft.steps.iter().enumerate().skip(ix + 1) {
            then_menu = then_menu.item(
                MenuItem::new(t!("wf.hand_off", n = next + 1, title = step.title).into_owned())
                    .radio(next == ix + 1)
                    .on_select(cx.listener(move |this, _, window, cx| this.wf_set_then(ix, Some(next), window, cx))),
            );
        }
        then_menu = then_menu.item(
            MenuItem::new(if step.who == Who::You { t!("wf.end_once_approve").to_string() } else { t!("wf.end_here").to_string() })
                .radio(last)
                .on_select(cx.listener(move |this, _, window, cx| this.wf_set_then(ix, None, window, cx))),
        );
        panel(theme)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(step_number(ix + 1, true, 22.0))
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).truncate().child(t!("wf.step_who", n = ix + 1, who = who_label(&step.who, company)).into_owned()))
                    .child(probed(
                        "wf-remove-step",
                        Button::new("wf-remove-step", "")
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Sm)
                            .icon_only()
                            .leading(icon(TRASH_2).size(px(14.0)).text_color(theme.muted_foreground))
                            .on_click(cx.listener(move |this, _, window, cx| this.wf_remove_step(ix, window, cx))),
                    )),
            )
            .child(probed_wide("wf-title", self.wf.title.clone()))
            .child(probed_wide("wf-rule", self.wf.rule.clone()))
            .child(who)
            .when(several, |this| {
                this.child(
                    // How the step before picks which of them: a full row of its own.
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_sm().text_color(theme.muted_foreground).child(t!("wf.by").to_string()))
                        .child(probed_wide("wf-pick-rule", self.wf.pick_rule.clone())),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(44.0)).text_sm().text_color(theme.muted_foreground).child(t!("wf.then").to_string()))
                    .child(probed("wf-then", then_menu)),
            )
            .into_any_element()
    }

    /// Steps: each in order with who does it; click to select, drag to reorder.
    pub(in crate::shell) fn wf_steps_card(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let draft = &self.wf.draft;
        let rows: Vec<AnyElement> = draft.steps.iter().enumerate().map(|(ix, step)| {
            let selected = self.wf.selected == Some(ix);
            let drag = StepDrag { ix, title: step.title.clone() };
            probed(
                format!("wf-step-{ix}"),
                div()
                    .id(("wf-step", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(line_color())
                    .cursor_pointer()
                    .when(selected, |this| this.bg(hex(0x1f1712)))
                    .hover(|this| this.bg(hex(0x1c1c1f)))
                    .on_drag(drag, |drag: &StepDrag, _, _, cx| cx.new(|_| drag.clone()))
                    .drag_over::<StepDrag>(|style, _, _, _| style.bg(hex(0x2a1a10)))
                    .on_drop(cx.listener(move |this, drag: &StepDrag, window, cx| this.wf_move_step(drag.ix, ix, window, cx)))
                    .drag_over::<BotDrag>(|style, _, _, _| style.bg(hex(0x2a1a10)))
                    .on_drop(cx.listener(move |this, bot: &BotDrag, window, cx| this.wf_drop_bot(ix, &bot.id, window, cx)))
                    .child(
                        div()
                            .w(px(16.0))
                            .font_features(crate::tokens::fonts::numeric())
                            .text_sm()
                            .text_color(if selected { brand::fox_orange() } else { theme.muted_foreground })
                            .child((ix + 1).to_string()),
                    )
                    .child(div().flex_1().min_w_0().text_sm().truncate().child(step.title.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(if step.who == Who::You { brand::fox_orange() } else { theme.muted_foreground })
                            .child(who_label(&step.who, company)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.wf_select(ix, window, cx))),
            )
        }).collect();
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
                    .px_4()
                    .py_3()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("wf.col_steps").to_string()))
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(theme.muted_foreground).child(t!("wf.drag_reorder").to_string())),
            )
            .child({
                // While the lead drafts it, placeholder steps; the drafted ones fade in.
                let busy = self.wf.busy.is_some();
                let body = if busy {
                    div()
                        .px_4()
                        .pb_3()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .children((0..3).map(|ix| crate::shell::atoms::waiting::placeholder(&format!("wf-steps-{ix}"), &[(0.6, 12.0), (0.35, 10.0)], 6.0, cx)))
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .when(draft.steps.is_empty(), |this| {
                            this.child(div().px_4().pb_3().text_sm().text_color(theme.muted_foreground).child(t!("wf.none_yet").to_string()))
                        })
                        .children(rows)
                };
                crate::shell::atoms::waiting::settled("wf-steps", busy, body, cx)
            })
            .into_any_element()
    }

    /// Settings: Runs when, Budget per run, Works in.
    pub(in crate::shell) fn wf_settings(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let draft = &self.wf.draft;
        let menu = |name: &'static str, this: &Shell| this.wf.menu == Some(name);
        let open = move |name: &'static str| {
            move |this: &mut Shell, open: &bool, _: &mut gpui::Window, cx: &mut Context<Shell>| {
                this.wf.menu = open.then_some(name);
                cx.notify();
            }
        };
        let kind = match &draft.when {
            When::Weekly { .. } => "weekly",
            When::Daily { .. } => "daily",
            When::Monthly { .. } => "monthly",
            When::Manual => "manual",
        };
        let mut runs = DropdownMenu::new("wf-when-menu", menu("when", self))
            .align(Align::End)
            .width(px(180.0))
            .trigger(trigger({ let key = format!("wf.kind_{kind}"); t!(&key).into_owned() }, theme))
            .on_open_change(cx.listener(open("when")));
        for key in ["weekly", "daily", "monthly", "manual"] {
            runs = runs.item(MenuItem::new({ let label = format!("wf.kind_{key}"); t!(&label).into_owned() }).radio(kind == key).on_select(cx.listener(move |this, _, _, cx| this.wf_set_when(key, cx))));
        }
        let mut when = div().flex().items_center().gap_1().child(probed("wf-when", runs));
        if let When::Weekly { day, .. } = &draft.when {
            let mut days = DropdownMenu::new("wf-day-menu", menu("day", self))
                .align(Align::End)
                .width(px(150.0))
                .trigger(trigger(t!("wf.days_of", day = crate::shell::organisms::workflow_status::day_word(day)).into_owned(), theme))
                .on_open_change(cx.listener(open("day")));
            for name in DAYS {
                days = days.item(MenuItem::new(crate::shell::organisms::workflow_status::day_word(name)).radio(day == name).on_select(cx.listener(move |this, _, _, cx| {
                    if let When::Weekly { day, .. } = &mut this.wf.draft.when {
                        *day = name.to_string();
                    }
                    this.wf.menu = None;
                    cx.notify();
                })));
            }
            when = when.child(probed("wf-day", days));
        }
        if matches!(draft.when, When::Monthly { .. }) {
            // The day of the month, typed like the time: a short month takes its last day.
            when = when.child(probed("wf-date", div().flex().items_center().gap_1().text_sm().text_color(theme.muted_foreground).child(t!("wf.day").to_string()).child(div().w(px(36.0)).child(self.wf.date.clone()))));
        }
        if !matches!(draft.when, When::Manual) {
            when = when.child(probed("wf-time", div().w(px(64.0)).child(self.wf.time.clone())));
        }

        let project = draft.works_in.project.clone();
        let mut projects = DropdownMenu::new("wf-project-menu", menu("project", self))
            .align(Align::End)
            .width(px(200.0))
            .trigger(trigger(project.clone().unwrap_or_else(|| t!("wf.no_project").into_owned()), theme))
            .on_open_change(cx.listener(open("project")))
            .item(MenuItem::new(t!("wf.no_project").to_string()).radio(project.is_none()).on_select(cx.listener(|this, _, _, cx| {
                this.wf.draft.works_in.project = None;
                this.wf.menu = None;
                cx.notify();
            })));
        for item in &company.projects {
            let id = item.id.clone();
            projects = projects.item(MenuItem::new(item.id.clone()).radio(project.as_deref() == Some(item.id.as_str())).on_select(cx.listener(
                move |this, _, _, cx| {
                    this.wf.draft.works_in.project = Some(id.clone());
                    this.wf.menu = None;
                    cx.notify();
                },
            )));
        }
        let channel = draft.works_in.channel.clone();
        let mut channels = DropdownMenu::new("wf-channel-menu", menu("channel", self))
            .align(Align::End)
            .width(px(200.0))
            .trigger(trigger(channel.as_ref().map(|name| format!("#{name}")).unwrap_or_else(|| t!("wf.no_channel").into_owned()), theme))
            .on_open_change(cx.listener(open("channel")))
            .item(MenuItem::new(t!("wf.no_channel").to_string()).radio(channel.is_none()).on_select(cx.listener(|this, _, _, cx| {
                this.wf.draft.works_in.channel = None;
                this.wf.menu = None;
                cx.notify();
            })));
        for item in &company.channels {
            let name = item.name.clone();
            channels = channels.item(MenuItem::new(format!("#{}", item.name)).radio(channel.as_deref() == Some(item.name.as_str())).on_select(
                cx.listener(move |this, _, _, cx| {
                    this.wf.draft.works_in.channel = Some(name.clone());
                    this.wf.menu = None;
                    cx.notify();
                }),
            ));
        }

        panel(theme)
            .gap_0()
            .child(div().pb_2().font_weight(FontWeight::SEMIBOLD).child(t!("wf.settings").to_string()))
            .child(setting(t!("wf.runs_when_label").into_owned(), when, theme))
            .when(draft.when != When::Manual, |this| {
                this.child(probed(
                    "wf-while-open",
                    div().pb_2().text_xs().text_color(theme.muted_foreground).child(t!("wf.while_open").into_owned()),
                ))
            })
            .child(setting(
                t!("wf.budget_per_run").into_owned(),
                probed("wf-budget", div().flex().items_center().gap_1().child("$").child(div().w(px(64.0)).child(self.wf.budget.clone()))),
                theme,
            ))
            .child(setting(t!("wf.works_in").into_owned(), div().flex().items_center().gap_1().child(probed("wf-project", projects)).child(probed("wf-channel", channels)), theme))
            .into_any_element()
    }
}
