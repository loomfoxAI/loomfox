//! Pairing: scan the code the computer shows, then paired, or why not (the code ran out, or the
//! computer can't be reached). The canvas boards `mobile/v1-pair-1-scan` to `v1-pair-4-unreachable`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, EventEmitter, FontWeight, ObjectFit, Render, SharedString, Stateful, Window, div, prelude::*, px, rgb, surface,
    svg,
};
use loomfox_link::{Failure, Link, PairCode};

use crate::camera::{self, Camera, Feed, Frame};
use crate::{alerts, keep};

// Colours from the boards.
const PAGE: u32 = 0x0B0B0C;
const CAMERA_DARK: u32 = 0x151413;
const TEXT: u32 = 0xF6F5F4;
const SOFT: u32 = 0xC9C8CC;
const MUTED: u32 = 0xAAA9AD;
const MEDAL: u32 = 0x141416;
const MEDAL_EDGE: u32 = 0x2A2A2D;
const OK: u32 = 0xFFF5DF;
const ATTENTION: u32 = 0xFF9A4B;
const ON_ATTENTION: u32 = 0x160C04;

use crate::remote::PHONE_NAME;

/// Pairing is done: go on to Needs you.
pub struct Paired;

impl EventEmitter<Paired> for Pairing {}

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

pub struct Pairing {
    screen: Screen,
    /// The code scanned last: Try again reuses it, since a computer that couldn't be reached
    /// never used it up.
    code: Option<PairCode>,
    /// The computer's name, from the code or the pairing kept.
    computer: String,
    pairing: bool,
    feed: camera::Shared,
    camera: Option<Camera>,
    frame: Option<Frame>,
    camera_allowed: Arc<Mutex<Option<bool>>>,
    _watch: gpui::Task<()>,
}

impl Pairing {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let kept = keep::computers().into_iter().next();
        let watch = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            screen: if kept.is_some() { Screen::Paired } else { Screen::Scan },
            code: None,
            computer: kept.map(|kept| kept.name).unwrap_or_default(),
            pairing: false,
            feed: Arc::new(Mutex::new(Feed::default())),
            camera: None,
            frame: None,
            camera_allowed: Arc::new(Mutex::new(None)),
            _watch: watch,
        };
        if matches!(this.screen, Screen::Scan) {
            this.open_camera();
        }
        // A way for the Simulator, which has no camera, to be handed a code: debug builds only.
        #[cfg(debug_assertions)]
        if let Ok(text) = std::env::var("LOOMFOX_TEST_PAIR_CODE") {
            this.feed.lock().unwrap_or_else(|poison| poison.into_inner()).code = Some(text);
        }
        this
    }

    fn open_camera(&mut self) {
        let allowed = self.camera_allowed.clone();
        camera::ask_access(move |granted| *allowed.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(granted));
    }

    /// Takes what the camera saw since the last frame, and starts the camera once allowed.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Scan) {
            return;
        }
        if self.camera.is_none() && self.camera_allowed.lock().unwrap_or_else(|poison| poison.into_inner()).take() == Some(true) {
            match Camera::start(self.feed.clone()) {
                Ok(camera) => self.camera = Some(camera),
                Err(error) => eprintln!("camera: {error}"),
            }
        }
        let (frame, code) = {
            let mut feed = self.feed.lock().unwrap_or_else(|poison| poison.into_inner());
            (feed.frame.take(), feed.code.take())
        };
        // The Simulator screen tests hand over codes too (debug builds only).
        let code = code.or_else(crate::probe::take_code);
        if let Some(frame) = frame {
            self.frame = Some(frame);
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
        let paired = cx.background_executor().spawn(async move {
            let keys = keep::keys().map_err(Failure::Lost)?;
            let (link, _companies) = pair_waiting(&code, &keys, PHONE_NAME)?;
            // The address that answered first, so the next connection tries it first.
            let mut addrs = vec![link.at()];
            addrs.extend(code.addrs.iter().copied().filter(|at| *at != link.at()));
            keep::set_paired(&code.mac_key, &code.name, &addrs).map_err(Failure::Lost)?;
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
                        eprintln!("pairing: {why}");
                        Screen::Unreachable
                    },
                };
                if !matches!(this.screen, Screen::Scan) {
                    this.camera = None;
                    this.frame = None;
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
        *self.feed.lock().unwrap_or_else(|poison| poison.into_inner()) = Feed::default();
        self.open_camera();
        cx.notify();
    }
}

impl Render for Pairing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::probe::page(match self.screen {
            Screen::Scan if self.pairing => "pair-pairing",
            Screen::Scan => "pair-scan",
            Screen::Paired => "pair-paired",
            Screen::Expired => "pair-expired",
            Screen::Unreachable => "pair-unreachable",
            Screen::Busy => "pair-busy",
        });
        let page = div().size_full().relative().bg(rgb(PAGE)).text_color(rgb(TEXT)).font_family("Inter");
        match self.screen {
            Screen::Scan => page.child(self.scan()),
            Screen::Paired => page.child(state(
                "icons/check.svg",
                OK,
                format!("Paired with {}", self.computer),
                "Get an alert when a bot needs you? It says only who, like “Mira needs you”. The rest stays between this phone and your Mac.".to_string(),
                vec![
                    primary("alerts", None, "Turn on alerts")
                        .on_click(cx.listener(|_, _, _, cx| {
                            keep::set_alerts_on(true);
                            alerts::ask();
                            cx.emit(Paired);
                        }))
                        .into_any_element(),
                    quiet("not-now", "Not now")
                        .on_click(cx.listener(|_, _, _, cx| {
                            keep::set_alerts_on(false);
                            cx.emit(Paired);
                        }))
                        .into_any_element(),
                ],
            )),
            Screen::Expired => page.child(state(
                "icons/clock.svg",
                ATTENTION,
                "This code has expired".to_string(),
                "Codes last 10 minutes and work once. On your Mac, press Show new code, then scan again.".to_string(),
                vec![primary("scan-again", Some("icons/scan.svg"), "Scan again").on_click(cx.listener(|this, _, _, cx| this.scan_again(cx))).into_any_element()],
            )),
            Screen::Busy => page.child(state(
                "icons/clock.svg",
                ATTENTION,
                "Try again in a moment".to_string(),
                format!("{} turns this phone away for a moment after a code that didn’t work. Scan again in a few seconds.", self.computer),
                vec![primary("scan-again", Some("icons/scan.svg"), "Scan again").on_click(cx.listener(|this, _, _, cx| this.scan_again(cx))).into_any_element()],
            )),
            Screen::Unreachable => page.child(state(
                "icons/no-wifi.svg",
                ATTENTION,
                format!("Can’t reach {}", self.computer),
                format!("This phone and {} aren’t on the same Wi-Fi. Join the same network, or turn on Tailscale on both.", self.computer),
                vec![
                    primary("try-again", None, "Try again")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.pairing {
                                this.pair(cx);
                            }
                        }))
                        .into_any_element(),
                    quiet("scan-new", "Scan a new code").on_click(cx.listener(|this, _, _, cx| this.scan_again(cx))).into_any_element(),
                ],
            )),
        }
    }
}

impl Pairing {
    fn scan(&self) -> Div {
        crate::probe::say("Scan the code on your Mac");
        // The camera fills the screen behind the viewfinder; until its first frame (or on the
        // Simulator, which has none) the page shows the camera's dark.
        let camera = match &self.frame {
            Some(frame) => div().absolute().inset_0().child(surface(frame.0.clone()).size_full().object_fit(ObjectFit::Cover)),
            None => div().absolute().inset_0().bg(rgb(CAMERA_DARK)),
        };
        div()
            .size_full()
            .relative()
            .child(camera)
            .child(viewfinder())
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(470.))
                    .px(px(32.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .text_center()
                    .child(div().text_size(px(26.)).line_height(px(32.)).font_weight(FontWeight::BOLD).child("Scan the code on your Mac"))
                    .child(
                        div()
                            .text_size(px(15.5))
                            .line_height(px(22.))
                            .text_color(rgb(SOFT))
                            .child("On your Mac, open Loomfox, go to Settings › Phones and press Show code."),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left(px(16.))
                    .right(px(16.))
                    .bottom(px(44.))
                    .px(px(12.))
                    .text_center()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(rgb(MUTED))
                    .child("Your phone talks straight to your Mac over Wi-Fi or Tailscale. Everything is end-to-end encrypted."),
            )
    }
}

/// The four corner marks, 240 points square, centred 300 points from the top.
fn viewfinder() -> Div {
    let corner = || div().absolute().size(px(42.)).border_color(rgb(TEXT));
    div()
        .absolute()
        .top(px(180.))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .relative()
                .size(px(240.))
                .child(corner().top_0().left_0().border_t(px(4.)).border_l(px(4.)).rounded_tl(px(22.)))
                .child(corner().top_0().right_0().border_t(px(4.)).border_r(px(4.)).rounded_tr(px(22.)))
                .child(corner().bottom_0().left_0().border_b(px(4.)).border_l(px(4.)).rounded_bl(px(22.)))
                .child(corner().bottom_0().right_0().border_b(px(4.)).border_r(px(4.)).rounded_br(px(22.))),
        )
}

/// A result screen: a medal, a heading and a line, and its buttons at the bottom.
fn state(icon: &'static str, tint: u32, heading: String, line: String, buttons: Vec<AnyElement>) -> Div {
    crate::probe::say(&heading);
    crate::probe::say(&line);
    div()
        .size_full()
        .relative()
        .child(
            div()
                .absolute()
                .top(px(54.))
                .left_0()
                .right_0()
                .bottom_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .px(px(32.))
                .pb(px(200.))
                .text_center()
                .child(
                    div()
                        .size(px(64.))
                        .rounded(px(18.))
                        .bg(rgb(MEDAL))
                        .border_1()
                        .border_color(rgb(MEDAL_EDGE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(svg().path(icon).size(px(28.)).text_color(rgb(tint))),
                )
                .child(div().text_size(px(22.)).line_height(px(28.)).font_weight(FontWeight::BOLD).child(SharedString::from(heading)))
                .child(div().text_size(px(15.5)).line_height(px(22.)).text_color(rgb(MUTED)).child(SharedString::from(line))),
        )
        .child(div().absolute().left_0().right_0().bottom_0().pt(px(14.)).px(px(16.)).pb(px(42.)).flex().flex_col().gap(px(9.)).children(buttons))
}

fn primary(id: &'static str, icon: Option<&'static str>, label: &'static str) -> Stateful<Div> {
    crate::probe::say(label);
    div()
        .id(id)
        .h(px(50.))
        .w_full()
        .rounded_full()
        .bg(rgb(ATTENTION))
        .text_color(rgb(ON_ATTENTION))
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .children(icon.map(|icon| svg().path(icon).size(px(20.)).text_color(rgb(ON_ATTENTION))))
        .child(label)
        .children(crate::probe::target(|| id))
}

fn quiet(id: &'static str, label: &'static str) -> Stateful<Div> {
    crate::probe::say(label);
    div()
        .id(id)
        .h(px(44.))
        .w_full()
        .rounded_full()
        .text_color(rgb(MUTED))
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(label)
        .children(crate::probe::target(|| id))
}
