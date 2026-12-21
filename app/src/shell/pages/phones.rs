//! Settings › Phones: pairing a phone with a code that lasts ten minutes and works once, the
//! phones paired with this Mac, and Sign out. The phone link ([`loomfox_bridge::listen`]) runs
//! in this app only while a phone is paired or a code is shown; signing out the last phone
//! stops it. Boards: canvas Mobile page, v1-mac-phones-1 and v1-mac-phones-2-qr.

use std::sync::Arc;
use std::time::Instant;

use gpui::{AnyElement, Context, FontWeight, IntoElement, ParentElement, Styled, canvas, div, point, prelude::FluentBuilder, px, size};
use loomfox_bridge::listen::{self, Listener};
use loomfox_bridge::store::{self, Phone, State, Store};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::CARD_GAP;
use crate::tokens::brand;
use crate::tokens::icons::{CLOCK, SCAN_QR_CODE, SHIELD, SMARTPHONE, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// A code on screen: the QR's modules and when it runs out.
struct Code {
    width: usize,
    dark: Arc<Vec<bool>>,
    expires: Instant,
}

/// Settings › Phones' state.
#[derive(Default)]
pub(in crate::shell) struct PhonesUi {
    listener: Option<Listener>,
    code: Option<Code>,
    error: Option<String>,
    ticking: bool,
    /// The paired phones as last read off the UI thread (the read takes the lock file and the
    /// Keychain), and when; the page redraws from this and rereads it every few seconds.
    listed: Option<Result<Vec<Phone>, String>>,
    listed_at: std::cell::Cell<Option<Instant>>,
    listing: std::cell::Cell<bool>,
}

/// How long the paired-phone list shown is reused before it is read again.
const LISTED_FOR: std::time::Duration = std::time::Duration::from_secs(3);

/// The QR code's side, in points.
const QR_SIDE: f32 = 174.0;

/// Where the bridge's secret and the paired phones are kept, one per run: a Keychain item in a
/// build signed with a team ID; memory (gone at quit) in an unsigned build or a screenshot
/// run, which never touch this Mac's Keychain. The lock file and `seen.json` live in the
/// private state folder. None where pairing isn't offered yet (not a Mac): it fails closed.
fn phone_store() -> Option<Arc<Store>> {
    static STORE: std::sync::OnceLock<Option<Arc<Store>>> = std::sync::OnceLock::new();
    STORE
        .get_or_init(|| {
            #[cfg(target_os = "macos")]
            {
                let dir = store::dir()?;
                // A screenshot run can show the unreadable-record state (LOOMFOX_SCREENSHOT_PHONES=tampered).
                let tampered = cfg!(feature = "screenshot") && std::env::var("LOOMFOX_SCREENSHOT_PHONES").is_ok_and(|phones| phones == "tampered");
                Some(if !cfg!(feature = "screenshot") && loomfox_bridge::keychain::signed() {
                    Store::new(loomfox_bridge::keychain::Keychain, dir)
                } else if tampered {
                    Store::new(store::MemoryVault::holding(store::Read::Tampered), dir)
                } else {
                    Store::new(store::MemoryVault::default(), dir)
                })
            }
            #[cfg(not(target_os = "macos"))]
            None
        })
        .clone()
}

impl Shell {
    /// At launch: serves the phones already paired, if any. Nothing listens otherwise. The
    /// list (and so the Keychain, which may ask you) is read off the UI thread; the link then
    /// starts with the secret already read.
    pub(crate) fn start_phone_link_if_paired(&mut self, cx: &mut Context<Self>) {
        let Some(store) = phone_store() else { return };
        let reading = cx.background_executor().spawn(async move { store.list().is_ok_and(|phones| !phones.is_empty()) });
        cx.spawn(async move |this, cx| {
            if reading.await {
                let _ = this.update(cx, |this, cx| {
                    this.phones.error = this.start_phone_link().err();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start_phone_link(&mut self) -> Result<(), String> {
        if self.phones.listener.is_some() {
            return Ok(());
        }
        let store = phone_store().ok_or_else(|| t!("phones.mac_only").to_string())?;
        if store.state()? == State::Tampered {
            return Err(t!("phones.tampered").to_string());
        }
        let root = self.root.clone().ok_or("There is no Loomfox folder yet.")?;
        // A screenshot run listens on loopback only, never on this Mac's network.
        let (addrs, port) = if cfg!(feature = "screenshot") {
            (vec![std::net::IpAddr::from([127, 0, 0, 1])], 0)
        } else {
            (listen::addresses(), loomfox_bridge::proto::PORT)
        };
        let config = listen::Config { root, store, addrs, port, follow_network: !cfg!(feature = "screenshot"), pause: None };
        let env = crate::host::AppEnv { no_host: t!("ch.no_host").into() };
        self.phones.listener = Some(Listener::start(config, env)?);
        Ok(())
    }

    /// Rereads the paired phones on the background executor (once at a time), then redraws.
    fn refresh_phones(&self, cx: &mut Context<Self>) {
        let Some(store) = phone_store() else { return };
        if self.phones.listing.replace(true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let listed = cx.background_executor().spawn(async move { store.list() }).await;
            let _ = this.update(cx, |this, cx| {
                this.phones.listed = Some(listed);
                this.phones.listed_at.set(Some(Instant::now()));
                this.phones.listing.set(false);
                cx.notify();
            });
        })
        .detach();
    }

    /// Makes the next draw reread the paired phones.
    fn phones_changed(&mut self) {
        self.phones.listed_at.set(None);
    }

    /// Stops the link when no phone is paired and no code is shown.
    fn stop_phone_link_if_idle(&mut self) {
        let idle = self.phones.code.is_none() && self.phones.listener.as_ref().is_some_and(|listener| listener.phones().is_ok_and(|phones| phones.is_empty()));
        if idle {
            self.phones.listener = None;
        }
    }

    /// Show code / Show new code.
    pub(in crate::shell) fn show_phone_code(&mut self, cx: &mut Context<Self>) {
        self.phones.error = None;
        let shown = self.start_phone_link().and_then(|()| {
            let listener = self.phones.listener.as_ref().ok_or("No link")?;
            let (uri, expires) = listener.show_code()?;
            let (width, dark) = loomfox_bridge::pairing::qr(&uri)?;
            Ok(Code { width, dark: Arc::new(dark), expires })
        });
        match shown {
            Ok(code) => self.phones.code = Some(code),
            Err(error) => {
                self.phones.error = Some(error);
                self.stop_phone_link_if_idle();
            },
        }
        self.tick_phones(cx);
        cx.notify();
    }

    pub(in crate::shell) fn cancel_phone_code(&mut self, cx: &mut Context<Self>) {
        if let Some(listener) = &self.phones.listener {
            listener.cancel_code();
        }
        self.phones.code = None;
        self.stop_phone_link_if_idle();
        cx.notify();
    }

    fn sign_out_phone(&mut self, key: String, cx: &mut Context<Self>) {
        self.phones.error = None;
        let signed_out = match &self.phones.listener {
            Some(listener) => listener.sign_out(&key),
            None => phone_store().ok_or_else(|| t!("phones.mac_only").to_string()).and_then(|store| store.remove(&key)),
        };
        if let Err(error) = signed_out {
            self.phones.error = Some(error);
        }
        self.stop_phone_link_if_idle();
        self.phones_changed();
        cx.notify();
    }

    /// Remove all phones: signs every phone out and deletes the Keychain item (Loomfox's or a
    /// changed one); the next pairing makes a new one with a new Mac key.
    fn reset_phones(&mut self, cx: &mut Context<Self>) {
        self.phones.error = None;
        self.phones.code = None;
        let reset = match self.phones.listener.take() {
            Some(listener) => listener.reset(),
            None => phone_store().ok_or_else(|| t!("phones.mac_only").to_string()).and_then(|store| store.reset()),
        };
        if let Err(error) = reset {
            self.phones.error = Some(error);
        }
        self.phones.listed = None;
        self.phones_changed();
        cx.notify();
    }

    /// Redraws every second while a code is shown (its countdown, and the phone joining the list
    /// when it pairs); the code goes once it is used or runs out.
    fn tick_phones(&mut self, cx: &mut Context<Self>) {
        if self.phones.ticking || self.phones.code.is_none() {
            return;
        }
        self.phones.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let going = this.update(cx, |this, cx| {
                    let live = this.phones.listener.as_ref().is_some_and(Listener::code_shown);
                    if !live && this.phones.code.is_some() {
                        this.phones.code = None;
                        this.stop_phone_link_if_idle();
                    }
                    // A phone that pairs with the code shown joins the list.
                    this.phones_changed();
                    let going = this.phones.code.is_some();
                    this.phones.ticking = going;
                    cx.notify();
                    going
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Settings › Phones.
    pub(in crate::shell) fn phones_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.phones.listed_at.get().is_none_or(|at| at.elapsed() >= LISTED_FOR) {
            self.refresh_phones(cx);
        }
        let tampered = matches!(&self.phones.listed, Some(Err(error)) if error == store::TAMPERED);
        let card = || div().flex().items_center().gap(px(28.0)).px(px(24.0)).py(px(22.0)).rounded_lg().border_1().border_color(theme.border).bg(brand::panel_raised());
        let pair = match &self.phones.code {
            None => card()
                .child(
                    div()
                        .flex_none()
                        .size(px(56.0))
                        .rounded(px(14.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.background)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(SCAN_QR_CODE).size(px(26.0)).text_color(theme.muted_foreground)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(t!("phones.pair_title").to_string()))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(if tampered {
                            t!("phones.tampered").to_string()
                        } else {
                            t!("phones.pair_line").to_string()
                        })),
                )
                .map(|card| {
                    if phone_store().is_none() {
                        return card.child(div().text_sm().text_color(theme.muted_foreground).child(t!("phones.mac_only").to_string()));
                    }
                    if tampered {
                        return card.child(probed(
                            "phones-reset",
                            Button::new("phones-reset", t!("phones.reset").to_string()).variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| this.reset_phones(cx))),
                        ));
                    }
                    card.child(probed(
                        "phones-show-code",
                        Button::new("phones-show-code", t!("phones.show_code").to_string()).on_click(cx.listener(|this, _, _, cx| this.show_phone_code(cx))),
                    ))
                }),
            Some(code) => {
                let left = code.expires.saturating_duration_since(Instant::now()).as_secs();
                let expires = t!("phones.expires", time = format!("{}:{:02}", left / 60, left % 60)).to_string();
                card()
                    .child(qr_code(code))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(t!("phones.scan_title").to_string()))
                                    .child(div().text_sm().text_color(theme.muted_foreground).child(t!("phones.scan_line").to_string())),
                            )
                            .child(div().flex().items_center().gap_2().text_sm().child(icon(CLOCK).text_color(theme.muted_foreground)).child(expires))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(probed(
                                        "phones-new-code",
                                        Button::new("phones-new-code", t!("phones.new_code").to_string())
                                            .variant(ButtonVariant::Outline)
                                            .size(ButtonSize::Sm)
                                            .on_click(cx.listener(|this, _, _, cx| this.show_phone_code(cx))),
                                    ))
                                    .child(probed(
                                        "phones-cancel-code",
                                        Button::new("phones-cancel-code", t!("phones.cancel").to_string())
                                            .variant(ButtonVariant::Ghost)
                                            .size(ButtonSize::Sm)
                                            .on_click(cx.listener(|this, _, _, cx| this.cancel_phone_code(cx))),
                                    )),
                            ),
                    )
            },
        };
        let note = div()
            .flex()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .text_sm()
            .child(div().pt(px(2.0)).child(icon(SHIELD).text_color(theme.muted_foreground)))
            .child(div().flex_1().min_w_0().child(t!("phones.how").to_string()));
        let error = self.phones.error.clone().map(|error| div().text_sm().text_color(theme.destructive).child(error));

        // The phones paired with this Mac.
        let phones: Result<Vec<Phone>, String> = self.phones.listed.clone().unwrap_or_else(|| Ok(Vec::new()));
        let connected = self.phones.listener.as_ref().map(Listener::connected).unwrap_or_default();
        let now = loomfox_core::time::now_secs();
        let rows: Vec<AnyElement> = match phones {
            Err(error) if error == store::TAMPERED => vec![div().px_4().py(px(13.0)).text_sm().text_color(theme.muted_foreground).child(t!("phones.none").to_string()).into_any_element()],
            Err(error) => {
                vec![div().px_4().py(px(13.0)).text_sm().text_color(theme.destructive).child(error).into_any_element()]
            },
            Ok(phones) if phones.is_empty() => vec![div().px_4().py(px(13.0)).text_sm().text_color(theme.muted_foreground).child(t!("phones.none").to_string()).into_any_element()],
            Ok(phones) => phones
                .into_iter()
                .enumerate()
                .map(|(ix, phone)| {
                    let on = connected.contains(&phone.key);
                    let line = phone_line(&phone, on, now);
                    let key = phone.key.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(14.0))
                        .px_4()
                        .py(px(13.0))
                        .when(ix > 0, |row| row.border_t_1().border_color(theme.border))
                        .child(
                            div()
                                .flex_none()
                                .size(px(36.0))
                                .rounded(px(9.0))
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.background)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(SMARTPHONE).size(px(18.0)).text_color(theme.muted_foreground)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div().flex().items_center().gap_2().text_sm().font_weight(FontWeight::MEDIUM).child(phone.name.clone()).when(on, |name| {
                                        name.child(
                                            div()
                                                .px(px(9.0))
                                                .py(px(1.0))
                                                .rounded_full()
                                                .border_1()
                                                .border_color(theme.border)
                                                .text_xs()
                                                .font_weight(FontWeight::NORMAL)
                                                .text_color(brand::cream())
                                                .child(t!("phones.connected").to_string()),
                                        )
                                    }),
                                )
                                .child(div().text_xs().text_color(theme.muted_foreground).child(line)),
                        )
                        .child(probed(
                            format!("phones-sign-out-{ix}"),
                            Button::new(gpui::SharedString::from(format!("phones-sign-out-{ix}")), t!("phones.sign_out").to_string())
                                .variant(ButtonVariant::Destructive)
                                .size(ButtonSize::Sm)
                                .on_click(cx.listener(move |this, _, _, cx| this.sign_out_phone(key.clone(), cx))),
                        ))
                        .into_any_element()
                })
                .collect(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(CARD_GAP + 4.0))
            .max_w(px(900.0))
            .child(pair)
            .children(error)
            .child(note)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(t!("phones.paired_title").to_string()))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t!("phones.paired_line").to_string())),
            )
            .child(div().flex().flex_col().rounded_lg().border_1().border_color(theme.border).bg(brand::panel_raised()).overflow_hidden().children(rows))
            .into_any_element()
    }
}

/// "Paired Dec 3 · Wi-Fi · seen now".
fn phone_line(phone: &Phone, connected: bool, now: u64) -> String {
    let paired = loomfox_core::time::parse_rfc3339(&phone.paired).map(|at| {
        let local = loomfox_core::time::local(at);
        let month = local.date.get(5..7).and_then(|m| m.parse::<usize>().ok()).unwrap_or(1);
        let day = local.date.get(8..10).and_then(|d| d.parse::<u32>().ok()).unwrap_or(1);
        t!("time.month_day", month = t!(format!("time.month_{month}")), day = day).to_string()
    });
    let mut parts = vec![t!("phones.paired_on", date = paired.unwrap_or_default()).to_string()];
    // seen.json isn't trusted: only the two words the bridge writes are shown.
    if matches!(phone.via.as_str(), "Wi-Fi" | "Tailscale") {
        parts.push(phone.via.clone());
    }
    if connected {
        parts.push(t!("phones.seen_now").to_string());
    } else if let Some(seen) = loomfox_core::time::parse_rfc3339(&phone.seen) {
        parts.push(t!("phones.seen", ago = crate::i18n::ago(seen, now)).to_string());
    }
    parts.join(" · ")
}

/// The code as a QR code: dark modules on the light ground, with a quiet border.
fn qr_code(code: &Code) -> AnyElement {
    let width = code.width;
    let dark = code.dark.clone();
    div()
        .flex_none()
        .size(px(QR_SIDE))
        .rounded(px(14.0))
        .overflow_hidden()
        .bg(brand::cream())
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    // Four modules of quiet zone on each side.
                    let cells = (width + 8) as f32;
                    let cell = f32::from(bounds.size.width) / cells;
                    for (ix, on) in dark.iter().enumerate() {
                        if !on {
                            continue;
                        }
                        let (x, y) = ((ix % width) as f32 + 4.0, (ix / width) as f32 + 4.0);
                        let at = point(bounds.origin.x + px(x * cell), bounds.origin.y + px(y * cell));
                        // A hair over a cell, so neighbours meet without seams.
                        window.paint_quad(gpui::fill(gpui::Bounds::new(at, size(px(cell + 0.3), px(cell + 0.3))), brand::ink()));
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}
