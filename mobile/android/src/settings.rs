//! Settings (board v1-settings), opened from the gear on any tab: the computers this phone is
//! paired with, alerts, and signing this phone out. Signing out is done only when a computer
//! answers that it forgot the phone; a computer that doesn't confirm keeps it, and the phone
//! says so.

use std::net::IpAddr;

use gpui::{Context, Div, FontWeight, SharedString, Window, div, prelude::*, px};
use loomfox_link::proto::Request;

use crate::android::dialog::Dialog;
use crate::android::switch::Switch;
use crate::app::{Computer, Net, Root, update_root};
use crate::icons::{BELL, CHEVRON_LEFT, LAPTOP, icon};
use crate::jvm;
use crate::link::Problem;
use crate::needs::names;
use crate::style::{self, BAD, CARD, CARD_EDGE, DIM, LINK, MUTED, OK, ORANGE, PAGE, RAISED, TEXT, color};
use crate::touch::safe_area;

/// What the phone keeps about alerts: whether you asked for them.
const ALERTS: &str = "alerts";

/// You asked for alerts (`true`) or said not now. Turning them on asks Android too.
pub fn set_alerts(on: bool) {
    if let Err(error) = jvm::keep_write(ALERTS, if on { "on" } else { "off" }) {
        log::error!("keep: {error}");
    }
    if on && !jvm::alerts_allowed() {
        jvm::alerts_ask();
    }
}

/// Whether you asked for alerts. A phone paired before the question was asked counts as yes.
pub fn alerts_wanted() -> bool {
    jvm::keep_read(ALERTS).is_none_or(|kept| kept != "off")
}

/// A sign-out in progress or done: the computers that didn't confirm, in words.
#[derive(Default)]
pub struct SignOut {
    pub busy: bool,
    pub left: Vec<String>,
}

impl Root {
    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = true;
        self.sign_out = SignOut::default();
        cx.notify();
    }

    /// Asks each computer to forget this phone. Each one that answers is forgotten here; when
    /// none is left the key pair goes and the phone is back at pairing. A refusal is not signed,
    /// so it never counts as done.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        if self.sign_out.busy {
            return;
        }
        self.sign_out_ask = false;
        self.sign_out = SignOut { busy: true, left: Vec::new() };
        cx.notify();
        let macs: Vec<_> = self.computers.iter().map(|computer| (computer.mac.clone(), computer.name().to_string())).collect();
        cx.spawn(async move |this, cx| {
            let mut answers = Vec::new();
            for (mac, name) in macs {
                let answer = mac.call(Request::SignOut {}).await.unwrap_or(Err(Problem::Unreachable));
                answers.push((mac.computer.key.clone(), name, answer));
            }
            let _ = this.update(cx, |this, cx| {
                let mut left = Vec::new();
                for (key, name, answer) in answers {
                    match answer {
                        Ok(_) => {
                            if let Some(ix) = this.computers.iter().position(|computer| computer.mac.computer.key == key) {
                                this.forget(ix, cx);
                            }
                        },
                        Err(Problem::Unreachable) => left.push(format!("Can’t reach {name}, so it still has this phone. Remove it in Settings › Phones on {name}, or try again when it’s on.")),
                        Err(_) => left.push(format!("{name} didn’t confirm it removed this phone. Remove it in Settings › Phones on {name}.")),
                    }
                }
                this.sign_out = SignOut { busy: false, left };
                cx.notify();
            });
        })
        .detach();
    }

    /// The Settings page.
    pub fn settings_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let safe = safe_area(window, cx);
        let root = Root::weak(cx);
        let back = div()
            .id("settings-back")
            .relative()
            .children(crate::probe::target(|| "settings-back"))
            .ml(px(-8.))
            .h(px(44.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(2.))
            .rounded_full()
            .text_size(px(17.))
            .text_color(color(LINK))
            .active(|s| s.bg(color(RAISED)))
            .child(icon(CHEVRON_LEFT).size(px(24.)).text_color(color(LINK)))
            .child("Back")
            .on_click(move |_, _, cx| {
                update_root(&root, cx, |root, cx| {
                    root.back(cx);
                })
            });

        // The computers: the one Chats and Tasks show first, then the rest in one line.
        let picked = self.company.as_ref().map(|picked| picked.computer.clone());
        let mut order: Vec<&Computer> = self.computers.iter().collect();
        order.sort_by_key(|computer| Some(&computer.mac.computer.key) != picked.as_ref());
        let mut group = div().bg(color(CARD)).border_1().border_color(color(CARD_EDGE)).rounded(px(16.)).flex().flex_col();
        if let Some(first) = order.first() {
            group = group.child(cell(LAPTOP, first.name().to_string(), Some(state_line(first)), first.net == Net::Connected && !first.turned_away, false));
        }
        if order.len() > 1 {
            let rest: Vec<&str> = order[1..].iter().map(|computer| computer.name()).collect();
            let away: Vec<&str> = order[1..].iter().filter(|computer| computer.net == Net::Unreachable).map(|computer| computer.name()).collect();
            let sub = match (rest.len(), away.len()) {
                (_, 0) => "Paired too".to_string(),
                // One other computer: its name is the row's title already.
                (1, _) => "Paired too · can’t be reached just now".to_string(),
                _ => format!("Paired too · {} can’t be reached", names(&away)),
            };
            group = group.child(cell(LAPTOP, names(&rest), Some(sub), false, true));
        }

        // Alerts: what you asked for, and whether Android lets them through.
        let wanted = alerts_wanted();
        let allowed = jvm::alerts_allowed();
        let toggle = Switch::new("alerts", wanted && allowed).on_toggle(|on, _, cx| {
            set_alerts(*on);
            cx.refresh_windows();
        });
        let alerts = div()
            .bg(color(CARD))
            .border_1()
            .border_color(color(CARD_EDGE))
            .rounded(px(16.))
            .child(
                div()
                    .min_h(px(56.))
                    .px(px(14.))
                    .py(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(icon(BELL).size(px(20.)).text_color(color(DIM)))
                    .child(div().flex_1().min_w_0().text_size(px(16.)).text_color(color(TEXT)).child("Alerts when a bot needs you"))
                    // The switch can't take a child, so debug builds wrap it to note where it is.
                    .map(|row| match crate::probe::target(|| if wanted && allowed { "alerts-on" } else { "alerts-off" }) {
                        Some(target) => row.child(div().relative().child(target).child(toggle)),
                        None => row.child(toggle),
                    }),
            )
            .when(wanted && !allowed, |s| {
                s.child(
                    div()
                        .border_t_1()
                        .border_color(color(CARD_EDGE))
                        .px(px(14.))
                        .py(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(div().text_size(px(14.)).line_height(px(20.)).text_color(color(ORANGE)).child("Android has alerts off for Loomfox."))
                        .child(style::small("alert-settings", "Open Android settings", false).on_click(|_, _, cx| {
                            jvm::alerts_settings();
                            cx.refresh_windows();
                        })),
                )
            });

        // Sign out: red, alone, with what it means under it.
        let busy = self.sign_out.busy;
        crate::probe::say("Alerts when a bot needs you");
        crate::probe::say(if busy { "Signing out…" } else { "Sign out this phone" });
        let sign_out = div()
            .id("sign-out")
            .relative()
            .children(crate::probe::target(|| "sign-out"))
            .min_h(px(52.))
            .bg(color(CARD))
            .border_1()
            .border_color(color(CARD_EDGE))
            .rounded(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(16.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color(if busy { MUTED } else { BAD }))
            .active(|s| s.bg(color(RAISED)))
            .child(if busy { "Signing out…" } else { "Sign out this phone" })
            .when(!busy, |s| {
                s.on_click(cx.listener(|this, _, _, cx| {
                    this.sign_out_ask = true;
                    cx.notify();
                }))
            });

        let several = self.computers.len() > 1;
        let (dismiss, confirm) = (Root::weak(cx), Root::weak(cx));
        let dialog = Dialog::new("sign-out-ask", self.sign_out_ask)
            .headline("Sign out this phone?")
            .body(if several {
                "Each computer forgets this phone. It stops seeing what your bots need until you pair again with a new code."
            } else {
                "The computer forgets this phone. It stops seeing what your bots need until you pair again with a new code."
            })
            .action("Cancel", {
                let dismiss = dismiss.clone();
                move |_, cx| {
                    update_root(&dismiss, cx, |root, cx| {
                        root.sign_out_ask = false;
                        cx.notify();
                    })
                }
            })
            .destructive_action("Sign out", move |_, cx| update_root(&confirm, cx, |root, cx| root.sign_out(cx)))
            .on_dismiss(move |_, cx| {
                update_root(&dismiss, cx, |root, cx| {
                    root.sign_out_ask = false;
                    cx.notify();
                })
            });

        let page = div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .px(px(16.))
            .pt(px(16.))
            .pb(safe.bottom + px(24.))
            .child(div().flex().flex_col().gap(px(8.)).child(group).child(foot("Encrypted in transit. This phone holds no project files and runs no agents.")))
            .child(div().flex().flex_col().gap(px(8.)).child(alerts).child(foot("An alert says only who needs you, like “Mira needs you”.")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(sign_out)
                    .children(self.sign_out.left.iter().map(|line| div().px(px(4.)).text_size(px(13.5)).line_height(px(19.)).text_color(color(ORANGE)).child(line.clone())))
                    .child(foot("You can pair again any time with a new code.")),
            );

        div()
            .size_full()
            .bg(color(PAGE))
            .child(crate::android::top_app_bar::TopAppBar::new("settings-bar", "Settings").large(true).title_weight(FontWeight::BOLD).lead(back).child(page))
            .child(dialog)
    }
}

/// What a computer is doing for this phone right now.
fn state_line(computer: &Computer) -> String {
    if computer.turned_away {
        return "Turned this phone away".into();
    }
    match computer.net {
        Net::Opening => "Connecting…".into(),
        Net::Unreachable => "Can’t reach it just now".into(),
        Net::Connected => {
            let tailnet = computer.mac.computer.addrs.first().is_some_and(|addr| match addr.ip() {
                // Tailscale hands out 100.64.0.0/10 and fd7a:115c:a1e0::/48.
                IpAddr::V4(ip) => ip.octets()[0] == 100 && (ip.octets()[1] & 0xC0) == 64,
                IpAddr::V6(ip) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
            });
            if tailnet { "Connected over Tailscale".into() } else { "Connected on this network".into() }
        },
    }
}

fn cell(glyph: &'static [u8], title: String, sub: Option<String>, live: bool, line: bool) -> Div {
    crate::probe::say(&title);
    sub.iter().for_each(crate::probe::say);
    div()
        .min_h(px(64.))
        .px(px(14.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .when(line, |s| s.border_t_1().border_color(color(CARD_EDGE)))
        .child(icon(glyph).size(px(22.)).text_color(color(DIM)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_size(px(16.)).text_color(color(TEXT)).truncate().child(title))
                .children(sub.map(|sub| div().text_size(px(13.5)).line_height(px(18.)).text_color(color(DIM)).child(sub))),
        )
        .when(live, |s| s.child(div().flex_none().size(px(8.)).rounded_full().bg(color(OK))))
}

fn foot(text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    crate::probe::say(&text);
    div().px(px(4.)).text_size(px(13.)).line_height(px(18.)).text_color(color(DIM)).child(text)
}
