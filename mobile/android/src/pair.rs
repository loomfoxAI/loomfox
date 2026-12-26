//! Pairing: scan the code the computer shows, then paired, or why not (the code ran out, or the
//! computer can't be reached). The canvas boards `mobile/v1-pair-1-scan` to `v1-pair-4-unreachable`.
//!
//! The boards describe the coming Loomfox Cloud link. Today the phone talks straight to the
//! computer (docs/BRIDGE.md), so the lines about the connection say that instead.

use std::time::Duration;

use gpui::{Context, Div, EventEmitter, FontWeight, ObjectFit, Render, SharedString, Window, div, img, prelude::*, px};
use loomfox_link::{Failure, Link, PairCode};

use crate::icons::{CHECK, CLOCK, SCAN_LINE, WIFI_OFF, icon};
use crate::keep::{self, Computer};
use crate::scan::{Camera, Scan};
use crate::style::{self, MUTED, ON_ORANGE, OK, ORANGE, PAGE, SOFT, TEXT, color};
use crate::touch::safe_area;
use crate::jvm;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    Scan,
    Paired,
    Expired,
    Unreachable,
    /// The computer still turns this phone away after a wrong code.
    Busy,
}

/// A wrong code makes the computer turn this phone's address away for a moment (1 second, then
/// longer after each), without reading what it sends. A good code scanned in that moment waits
/// it out, this long at most, rather than being called expired.
const BUSY_FOR: Duration = Duration::from_secs(10);
const BUSY_STEP: Duration = Duration::from_millis(500);

/// [`Link::pair`], waiting out the moment a computer turns this phone away.
fn pair_waiting(code: &PairCode, keys: &loomfox_link::Keys, name: &str) -> Result<(Link, serde_json::Value), Failure> {
    let mut waited = Duration::ZERO;
    loop {
        match Link::pair(code, keys, name) {
            Err(Failure::Busy) if waited < BUSY_FOR => {
                std::thread::sleep(BUSY_STEP);
                waited += BUSY_STEP;
            },
            result => return result,
        }
    }
}

/// Told to the app once the phone is paired and the alerts question is answered.
pub struct Done;

pub struct Pairing {
    screen: Screen,
    /// The code scanned last: Try again reuses it, since a computer that couldn't be reached
    /// never used it up.
    code: Option<PairCode>,
    /// The computer's name, from the code.
    computer: String,
    pairing: bool,
    scan: Option<Scan>,
    _tick: gpui::Task<()>,
}

impl EventEmitter<Done> for Pairing {}

impl Pairing {
    /// Opens on the camera, or (debug builds, a code handed in) straight to pairing.
    pub fn new(code: Option<String>, cx: &mut Context<Self>) -> Self {
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(40)).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        });
        let mut pairing = Self { screen: Screen::Scan, code: None, computer: String::new(), pairing: false, scan: Some(Scan::start()), _tick: tick };
        if let Some(code) = code.and_then(|text| PairCode::parse(&text).ok()) {
            pairing.computer = code.name.clone();
            pairing.code = Some(code);
            pairing.pair(cx);
        }
        pairing
    }

    /// Takes what the camera saw since the last frame.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.screen != Screen::Scan {
            return;
        }
        let Some(scan) = self.scan.as_mut() else { return };
        let (code, changed) = scan.tick(cx);
        if changed {
            cx.notify();
        }
        if self.pairing {
            return;
        }
        // Other QR codes (a menu, a Wi-Fi code) are passed over; scanning goes on.
        if let Some(code) = code.and_then(|text| PairCode::parse(&text).ok()) {
            self.computer = code.name.clone();
            self.code = Some(code);
            self.pair(cx);
        }
    }

    fn pair(&mut self, cx: &mut Context<Self>) {
        let Some(code) = self.code.clone() else { return };
        self.pairing = true;
        cx.notify();
        let phone = jvm::phone_name();
        let paired = cx.background_executor().spawn(async move {
            let keys = keep::keys().map_err(Failure::Lost)?;
            let (link, _companies) = pair_waiting(&code, &keys, &phone)?;
            let mut addrs = vec![link.at()];
            addrs.extend(code.addrs.iter().copied().filter(|at| *at != link.at()));
            keep::add_computer(Computer { key: loomfox_link::code::hex(&code.mac_key), name: code.name.clone(), addrs }).map_err(Failure::Lost)?;
            Ok::<_, Failure>(())
        });
        cx.spawn(async move |this, cx| {
            let result = paired.await;
            this.update(cx, |this, cx| {
                this.pairing = false;
                this.screen = match result {
                    Ok(()) => Screen::Paired,
                    Err(Failure::Refused) => Screen::Expired,
                    Err(Failure::Busy) => Screen::Busy,
                    Err(Failure::Unreachable) => Screen::Unreachable,
                    Err(Failure::Lost(why)) => {
                        log::error!("pairing: {why}");
                        Screen::Unreachable
                    },
                };
                if this.screen != Screen::Scan {
                    this.scan = None;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn scan_again(&mut self, cx: &mut Context<Self>) {
        self.code = None;
        self.screen = Screen::Scan;
        self.scan = Some(Scan::start());
        cx.notify();
    }
}

impl Render for Pairing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let safe = safe_area(window, cx);
        let page = div().size_full().relative().flex().flex_col().bg(color(PAGE)).text_color(color(TEXT)).font_family("Inter");
        crate::probe::screen(|| match self.screen {
            Screen::Scan if self.pairing => "pair-pairing",
            Screen::Scan => "pair-scan",
            Screen::Paired => "pair-paired",
            Screen::Expired => "pair-expired",
            Screen::Unreachable => "pair-unreachable",
            Screen::Busy => "pair-busy",
        });
        let state = |data, tint, heading: String, line: String| {
            div().flex_1().min_h_0().flex().flex_col().justify_center().pt(safe.top).pb(px(64.)).child(style::state(data, tint, heading, line))
        };
        match self.screen {
            Screen::Scan => page.child(self.scan_screen(safe.top, safe.bottom)),
            Screen::Paired => page.child(state(
                CHECK,
                OK,
                format!("Paired with {}", self.computer),
                format!("Get an alert when a bot needs you? It says only who, like “Mira needs you”. The details stay between this phone and {}.", self.computer),
            ))
            .child(style::bottom_bar(
                safe.bottom,
                vec![
                    style::primary("alerts", "Turn on alerts")
                        .on_click(cx.listener(|_, _, _, cx| {
                            crate::settings::set_alerts(true);
                            cx.emit(Done);
                        }))
                        .into_any_element(),
                    style::quiet("not-now", "Not now").on_click(cx.listener(|_, _, _, cx| {
                        crate::settings::set_alerts(false);
                        cx.emit(Done);
                    })).into_any_element(),
                ],
            )),
            Screen::Expired => page
                .child(state(
                    CLOCK,
                    ORANGE,
                    "This code has expired".into(),
                    "Codes last 10 minutes and work once. On your computer, press Show new code, then scan again.".into(),
                ))
                .child(style::bottom_bar(
                    safe.bottom,
                    vec![
                        style::primary("scan-again", "Scan again")
                            .leading(icon(SCAN_LINE).size(px(20.)).text_color(color(ON_ORANGE)))
                            .on_click(cx.listener(|this, _, _, cx| this.scan_again(cx)))
                            .into_any_element(),
                    ],
                )),
            Screen::Busy => page
                .child(state(CLOCK, ORANGE, "Try again in a moment".into(), format!("{} turns this phone away for a moment after a code that didn’t work. Scan again in a few seconds.", self.computer)))
                .child(style::bottom_bar(
                    safe.bottom,
                    vec![
                        style::primary("scan-again", "Scan again")
                            .leading(icon(SCAN_LINE).size(px(20.)).text_color(color(ON_ORANGE)))
                            .on_click(cx.listener(|this, _, _, cx| this.scan_again(cx)))
                            .into_any_element(),
                    ],
                )),
            Screen::Unreachable => page
                .child(state(
                    WIFI_OFF,
                    ORANGE,
                    format!("Can’t reach {}", self.computer),
                    format!("This phone and {} aren’t on the same Wi-Fi. Join the same network, or turn on Tailscale on both.", self.computer),
                ))
                .child(style::bottom_bar(
                    safe.bottom,
                    vec![
                        style::primary("try-again", if self.pairing { "Trying…" } else { "Try again" })
                            .disabled(self.pairing)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.pairing {
                                    this.pair(cx);
                                }
                            }))
                            .into_any_element(),
                        style::quiet("scan-new", "Scan a new code").on_click(cx.listener(|this, _, _, cx| this.scan_again(cx))).into_any_element(),
                    ],
                )),
        }
    }
}

impl Pairing {
    fn scan_screen(&self, top: gpui::Pixels, bottom: gpui::Pixels) -> Div {
        let scan = self.scan.as_ref();
        // The camera fills the screen behind the viewfinder; until its first frame the page
        // shows the camera's dark.
        let camera = match scan.and_then(Scan::frame) {
            Some(frame) => div().absolute().inset_0().child(img(frame).size_full().object_fit(ObjectFit::Cover)),
            None => div().absolute().inset_0().bg(color(0x151413)),
        };
        let line: SharedString = match scan.map(Scan::camera) {
            Some(Camera::Asking) => "Allow Loomfox to use the camera to scan the code.".into(),
            _ if self.pairing => format!("Pairing with {}…", self.computer).into(),
            _ => "On any of your computers, open Loomfox, go to Settings › Phones and press Show code.".into(),
        };
        crate::probe::say("Scan the code on your computer");
        crate::probe::say(&line);
        div()
            .size_full()
            .relative()
            .child(camera)
            // A real camera can be bright, where the board's is a dark room: the words sit on a
            // shade that fades in under the viewfinder.
            .child(div().absolute().inset_0().bg(gpui::linear_gradient(
                180.,
                gpui::linear_color_stop(gpui::hsla(0., 0., 0., 0.25), 0.3),
                gpui::linear_color_stop(gpui::hsla(0., 0., 0.04, 0.88), 0.55),
            )))
            .child(viewfinder(top + px(126.)))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(top + px(416.))
                    .px(px(32.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .text_center()
                    .child(div().text_size(px(26.)).line_height(px(32.)).font_weight(FontWeight::BOLD).child("Scan the code on your computer"))
                    .child(div().text_size(px(15.5)).line_height(px(22.)).text_color(color(SOFT)).child(line)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(16.))
                    .right(px(16.))
                    .bottom(bottom + px(24.))
                    .px(px(12.))
                    .text_center()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(color(MUTED))
                    .child("Your phone talks straight to your computer over Wi-Fi or Tailscale. Everything is end-to-end encrypted."),
            )
    }
}

/// The four corner marks, 240 square, centred.
fn viewfinder(top: gpui::Pixels) -> Div {
    let corner = || div().absolute().size(px(42.)).border_color(color(TEXT));
    div().absolute().top(top).left_0().right_0().flex().justify_center().child(
        div()
            .relative()
            .size(px(240.))
            .child(corner().top_0().left_0().border_t(px(4.)).border_l(px(4.)).rounded_tl(px(22.)))
            .child(corner().top_0().right_0().border_t(px(4.)).border_r(px(4.)).rounded_tr(px(22.)))
            .child(corner().bottom_0().left_0().border_b(px(4.)).border_l(px(4.)).rounded_bl(px(22.)))
            .child(corner().bottom_0().right_0().border_b(px(4.)).border_r(px(4.)).rounded_br(px(22.))),
    )
}
