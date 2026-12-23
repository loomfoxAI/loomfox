//! After pairing: Needs you, and Settings over it. The canvas boards `mobile/v1-needs-*` and
//! `mobile/v1-settings`.

use gpui::{AnyElement, App, Context, Entity, EventEmitter, FontWeight, Render, Subscription, Window, div, prelude::*, px, rgb};

use crate::icons::{self, icon};
use crate::ios::alert::{Alert, AlertRole};
use crate::ios::nav_stack::{NavPage, NavStack};
use crate::ios::switch::Switch;
use crate::needs::NeedsPage;
use crate::remote::{Hub, Reach};
use crate::style::{self, ATTENTION, BAD, CARD_EDGE, DONE, FAINT, LINK, PAGE, TEXT, color};
use crate::{alerts, keep};

/// This phone signed out of every computer: back to pairing.
pub struct SignedOut;

pub struct Home {
    hub: Entity<Hub>,
    needs: Entity<NavStack>,
    settings: bool,
    confirm_sign_out: bool,
    alerts_on: bool,
    error: Option<String>,
    _observe: Subscription,
}

impl EventEmitter<SignedOut> for Home {}

impl Home {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let hub = cx.new(Hub::new);
        let home = cx.entity().downgrade();
        let needs = cx.new(|cx| {
            let stack = cx.entity().downgrade();
            let page = cx.new(|cx| NeedsPage::new(hub.clone(), stack, cx));
            let status_hub = hub.clone();
            NavStack::new(
                NavPage::new("Needs you", page)
                    .large_title(true)
                    .subtitle(move |_, cx| {
                        let (dot, line) = NeedsPage::status(status_hub.read(cx));
                        style::subtitle(dot, line).into_any_element()
                    })
                    .trailing(move |_, _| {
                        let home = home.clone();
                        style::bar_button("settings", icons::SETTINGS)
                            .on_click(move |_, _, cx| {
                                home.update(cx, |home, cx| {
                                    home.settings = true;
                                    cx.notify();
                                })
                                .ok();
                            })
                            .into_any_element()
                    }),
            )
            .tint(color(LINK))
        });
        let observe = cx.observe(&hub, |_, _, cx| cx.notify());
        Self { hub, needs, settings: false, confirm_sign_out: false, alerts_on: keep::alerts_on(), error: None, _observe: observe }
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<String> = self.hub.read(cx).computers.iter().map(|each| each.paired.key.clone()).collect();
        let tasks: Vec<_> = keys.iter().map(|key| self.hub.update(cx, |hub, cx| hub.sign_out(key, cx))).collect();
        cx.spawn(async move |this, cx| {
            let mut failed = Vec::new();
            for task in tasks {
                if let Err(why) = task.await {
                    failed.push(why);
                }
            }
            this.update(cx, |this, cx| {
                if failed.is_empty() {
                    cx.emit(SignedOut);
                } else {
                    this.error = Some(failed.join(" "));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn settings_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let top = crate::ios::kit::safe_area(window, cx).top;
        let hub = self.hub.read(cx);
        let cell = || div().flex().items_center().gap(px(12.0)).min_h(px(50.0)).px(px(14.0)).py(px(10.0)).text_size(px(16.0)).line_height(px(21.0));
        let foot = |text: &str| div().px(px(16.0)).pt(px(8.0)).text_size(px(13.0)).line_height(px(18.0)).text_color(rgb(FAINT)).child(text.to_string());
        let mut computers = style::group();
        for (ix, computer) in hub.computers.iter().enumerate() {
            let (line, dot) = match computer.reach {
                Reach::Connected => ("Connected over Wi-Fi or Tailscale".to_string(), Some(DONE)),
                Reach::Connecting => ("Connecting".to_string(), None),
                Reach::Unreachable => ("Can’t reach it right now".to_string(), Some(ATTENTION)),
                Reach::Refused => ("Doesn’t know this phone any more".to_string(), Some(BAD)),
            };
            let line = if computer.outdated() { format!("{line} · update Loomfox there") } else { line };
            computers = computers.child(
                cell()
                    .min_h(px(64.0))
                    .when(ix > 0, |this| this.border_t_1().border_color(rgb(CARD_EDGE)))
                    .child(icon(icons::MONITOR).size(px(20.0)).text_color(rgb(LINK)))
                    .child(div().flex_1().min_w_0().child(computer.paired.name.clone()).child(div().mt(px(2.0)).text_size(px(13.0)).line_height(px(18.0)).text_color(rgb(FAINT)).child(line)))
                    .children(dot.map(|dot| div().flex_none().size(px(7.0)).rounded_full().bg(rgb(dot)))),
            );
        }
        let alerts_on = self.alerts_on;
        div()
            .absolute()
            .inset_0()
            .bg(rgb(PAGE))
            .text_color(rgb(TEXT))
            .flex()
            .flex_col()
            .pt(top)
            .child(
                div().h(px(44.0)).flex().items_center().justify_end().px(px(16.0)).child(
                    div()
                        .id("done")
                        .h(px(44.0))
                        .px(px(4.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(17.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(LINK))
                        .child("Done")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings = false;
                            cx.notify();
                        })),
                ),
            )
            .child(div().px(px(16.0)).text_size(px(34.0)).line_height(px(41.0)).font_weight(FontWeight::BOLD).child("Settings"))
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(px(16.0))
                    .pt(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(22.0))
                    .child(div().child(computers).child(foot("Encrypted in transit. This phone holds no project files and runs no agents.")))
                    .child(
                        div()
                            .child(
                                style::group().child(
                                    cell().child(div().flex_1().child("Alerts when a bot needs you")).child(
                                        Switch::new("alerts", alerts_on).tint(color(ATTENTION)).on_toggle(cx.listener(|this, on: &bool, _, cx| {
                                            this.alerts_on = *on;
                                            keep::set_alerts_on(*on);
                                            if *on {
                                                alerts::ask();
                                            }
                                            cx.notify();
                                        })),
                                    ),
                                ),
                            )
                            .child(foot("An alert says only who needs you, like “Mira needs you”.")),
                    )
                    .child(
                        div()
                            .child(
                                style::group().child(
                                    cell()
                                        .id("sign-out")
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(rgb(BAD))
                                        .child("Sign out this phone")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_sign_out = true;
                                            cx.notify();
                                        })),
                                ),
                            )
                            .child(foot("You can pair again any time with a new code."))
                            .children(self.error.clone().map(|error| div().px(px(16.0)).pt(px(8.0)).text_size(px(14.0)).text_color(rgb(BAD)).child(error))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let names: Vec<String> = self.hub.read(cx).computers.iter().map(|each| each.paired.name.clone()).collect();
        let home = cx.entity().downgrade();
        let settings = self.settings.then(|| self.settings_page(window, cx));
        let confirm = self.confirm_sign_out;
        div()
            .size_full()
            .relative()
            .bg(rgb(PAGE))
            .text_color(rgb(TEXT))
            .font_family("Inter")
            .child(self.needs.clone())
            .children(settings)
            .child(
                Alert::new("sign-out-alert", confirm, "Sign out this phone?")
                    .message(format!(
                        "{} {} this phone. To use it again, pair it with a new code.",
                        style::and_list(&names),
                        if names.len() > 1 { "forget" } else { "forgets" }
                    ))
                    .button("Sign out", AlertRole::Destructive, {
                        let home = home.clone();
                        move |_, cx: &mut App| {
                            home.update(cx, |home, cx| home.sign_out(cx)).ok();
                        }
                    })
                    .cancel("Cancel")
                    .on_dismiss(move |_, cx| {
                        home.update(cx, |home, cx| {
                            home.confirm_sign_out = false;
                            cx.notify();
                        })
                        .ok();
                    }),
            )
    }
}
