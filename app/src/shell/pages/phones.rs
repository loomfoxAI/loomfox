//! Settings › Computers & phones, its phones: pairing a phone with a code that lasts ten minutes and works once, the
//! phones paired with this Mac, and Sign out. The phone link ([`loomfox_bridge::listen`]) runs
//! in this app only while a phone is paired or a code is shown; signing out the last phone
//! stops it. While the phone helper is installed and on, the app never listens: every phone
//! action goes to the helper instead (see `phone_helper`). Boards: canvas Mobile page,
//! v1-mac-phones-1 and v1-mac-phones-2-qr.

use std::sync::Arc;
use std::time::Instant;

use gpui::{AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, canvas, div, point, prelude::FluentBuilder, px, size};
use loomfox_bridge::helper::control::{self, Unanswered};
use loomfox_bridge::helper::forget::{self, HelperReset};
use loomfox_bridge::listen::{self, Listener};
use loomfox_bridge::store::{self, Phone, State, Store};
use loomfox_bridge::tailscale::{self, Tailnet};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::phone_helper::{HelperUi, helper_client, stop_helper_now};
use crate::shell::templates::companies::CARD_GAP;
use crate::tokens::brand;
use crate::tokens::icons::{CLOCK, SCAN_QR_CODE, SHIELD, SMARTPHONE, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::{Modal, ModalTransition};

/// A code on screen: the QR's modules and when it runs out.
pub(in crate::shell) struct Code {
    width: usize,
    dark: Arc<Vec<bool>>,
    expires: Instant,
    /// The helper's code, when the helper shows it: dropping it cancels the code.
    held: Option<control::Code>,
    /// Counts codes shown, so an answer about an older one never puts a newer one away.
    serial: u64,
}

/// Settings › Phones' state.
#[derive(Default)]
pub(in crate::shell) struct PhonesUi {
    /// Shared with the background tasks that sign out, reset or start it.
    pub(in crate::shell) listener: Option<Arc<Listener>>,
    pub(in crate::shell) code: Option<Code>,
    /// A sign-out, reset or start is running off the UI thread.
    pub(in crate::shell) busy: bool,
    error: Option<String>,
    ticking: bool,
    /// The paired phones as last read off the UI thread (the read takes the lock file and reads
    /// the key files), and when; the page redraws from this and rereads it every few seconds.
    listed: Option<Result<Vec<Phone>, String>>,
    listed_at: std::cell::Cell<Option<Instant>>,
    listing: std::cell::Cell<bool>,
    /// The phone helper, as last read.
    pub(in crate::shell) helper: HelperUi,
    codes: u64,
    /// Secure your tailnet's policy is open.
    tailnet_policy: bool,
}

/// What the app's own listener says when it doesn't start because the helper is in use.
const HELPER_IN_USE: &str = "The phone helper has the phones.";

/// How long the paired-phone list shown is reused before it is read again.
const LISTED_FOR: std::time::Duration = std::time::Duration::from_secs(3);

/// The QR code's side, in points.
const QR_SIDE: f32 = 174.0;

/// Where this computer's key and the paired phones are kept, one per run: the bridge's private
/// folder in the state folder (`mac_key`, `authorized_phones`, OpenSSH style), on every system.
/// A screenshot run keeps them in memory and never touches the disk.
fn phone_store() -> Option<Arc<Store>> {
    static STORE: std::sync::OnceLock<Option<Arc<Store>>> = std::sync::OnceLock::new();
    STORE
        .get_or_init(|| {
            if cfg!(feature = "screenshot") {
                // A screenshot run can show the unreadable-record state (LOOMFOX_SCREENSHOT_PHONES=tampered).
                let tampered = std::env::var("LOOMFOX_SCREENSHOT_PHONES").is_ok_and(|phones| phones == "tampered");
                return Some(Store::in_memory(if tampered { store::MemoryVault::holding(store::Read::Tampered) } else { store::MemoryVault::default() }));
            }
            Some(Store::new(store::dir()?))
        })
        .clone()
}

impl Shell {
    /// At launch: serves the phones already paired, if any. Nothing listens otherwise. All of
    /// it (the lock file and the key files) runs off the UI thread.
    pub(crate) fn start_phone_link_if_paired(&mut self, cx: &mut Context<Self>) {
        self.start_phone_link_waiting(std::time::Duration::ZERO, cx);
    }

    /// The same, waiting up to `wait` for a helper turned off or removed to let go of the
    /// listener's lock. Nothing starts while the helper is in use or taking over.
    pub(in crate::shell) fn start_phone_link_waiting(&mut self, wait: std::time::Duration, cx: &mut Context<Self>) {
        let Some(store) = phone_store() else { return };
        if self.phones.helper.taking_over() {
            return;
        }
        // A helper change after this start began throws the start away when it lands.
        let changes = self.phones.helper.changes();
        let Some(starting) = self.phone_link_starter(wait) else { return };
        cx.spawn(async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move {
                    store.tidy();
                    // A Remove all phones a helper kept from finishing is finished now.
                    let _ = forget::finish_reset(&store);
                    match store.list() {
                        Ok(phones) if !phones.is_empty() => Some(starting()),
                        _ => None,
                    }
                })
                .await;
            if let Some(started) = started {
                let _ = this.update(cx, |this, cx| {
                    // The helper took over meanwhile, or changed since: it keeps the phones, or
                    // the start that change made decides.
                    if this.phones.helper.taking_over() || this.phones.helper.changes() != changes {
                        if let Ok(listener) = started {
                            cx.background_executor().spawn(async move { drop(listener) }).detach();
                        }
                        return;
                    }
                    this.phones.error = match started {
                        Err(error) if error == HELPER_IN_USE => None,
                        started => this.keep_phone_link(started).err(),
                    };
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// What starts the link, to be run off the UI thread: None while one runs already or
    /// there is nowhere to keep phones. It doesn't start while the helper is in use, and waits
    /// up to `wait` while another listener (a helper stopping) holds the lock.
    fn phone_link_starter(&self, wait: std::time::Duration) -> Option<impl FnOnce() -> Result<Listener, String> + Send + 'static> {
        if self.phones.listener.is_some() {
            return None;
        }
        let store = phone_store()?;
        let root = self.root.clone();
        let no_host: String = t!("ch.no_host").into();
        let tampered = t!("phones.tampered").to_string();
        Some(move || {
            if store.state()? == State::Tampered {
                return Err(tampered);
            }
            let root = root.ok_or("There is no Loomfox folder yet.")?;
            // A screenshot run listens on loopback only, never on this Mac's network.
            let (addrs, port) = if cfg!(feature = "screenshot") {
                (vec![std::net::IpAddr::from([127, 0, 0, 1])], 0)
            } else {
                (listen::addresses(), loomfox_bridge::proto::PORT)
            };
            // A code names this computer's tailnet routes only while Tailscale says it runs.
            let tailnet: Option<listen::AskTailnet> = (!cfg!(feature = "screenshot")).then(|| {
                let finder = loomfox_bridge::tailscale::Finder::system();
                Arc::new(move || loomfox_bridge::tailscale::ask(&finder, loomfox_bridge::tailscale::TIMEOUT)) as listen::AskTailnet
            });
            let deadline = Instant::now() + wait;
            loop {
                if helper_client().is_some() {
                    return Err(HELPER_IN_USE.into());
                }
                let config = listen::Config { root: root.clone(), store: store.clone(), addrs: addrs.clone(), port, follow_network: !cfg!(feature = "screenshot"), tailnet: tailnet.clone(), pause: None };
                match Listener::start(config, crate::host::AppEnv { no_host: no_host.clone() }) {
                    Err(error) if error == listen::ANOTHER && Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(500)),
                    // The helper was turned on while this started: it keeps the phones.
                    Ok(listener) if helper_client().is_some() => {
                        drop(listener);
                        return Err(HELPER_IN_USE.into());
                    },
                    started => return started,
                }
            }
        })
    }

    /// Keeps a link started off the UI thread, unless one started meanwhile (the new one
    /// then stops as it drops).
    fn keep_phone_link(&mut self, started: Result<Listener, String>) -> Result<Arc<Listener>, String> {
        if let Some(listener) = &self.phones.listener {
            return Ok(listener.clone());
        }
        let listener = Arc::new(started?);
        self.phones.listener = Some(listener.clone());
        Ok(listener)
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
                // A record found tampered with stops the app's own listener at once.
                this.stop_phone_link_if_idle(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Makes the next draw reread the paired phones.
    pub(in crate::shell) fn phones_changed(&mut self) {
        self.phones.listed_at.set(None);
    }

    /// Stops the link when no phone is paired and no code is shown, going by the list last
    /// read (an unknown list keeps it), and at once when the record reads as tampered with,
    /// code and all ([`link_after_read`]).
    fn stop_phone_link_if_idle(&mut self, cx: &mut Context<Self>) {
        let after = link_after_read(self.phones.code.is_some(), self.phones.listed.as_ref());
        if after == LinkAfter::Keep {
            return;
        }
        if after == LinkAfter::StopNow {
            self.phones.code = None;
        }
        if let Some(listener) = self.phones.listener.take() {
            // Stopping waits for a pairing in progress, so it happens off the UI thread.
            cx.background_executor().spawn(async move { drop(listener) }).detach();
        }
    }

    /// Show code / Show new code. Starting the link takes the lock file and reads the key files, so it runs off the UI
    /// thread; the code itself is made from the key the link already holds.
    pub(in crate::shell) fn show_phone_code(&mut self, cx: &mut Context<Self>) {
        if self.phones.busy {
            return;
        }
        if self.phones.helper.busy.is_some() {
            return;
        }
        self.phones.error = None;
        let starting = self.phone_link_starter(std::time::Duration::ZERO);
        let running = self.phones.listener.clone();
        if phone_store().is_none() {
            self.phones.error = Some(t!("phones.no_state").to_string());
            cx.notify();
            return;
        }
        self.phones.busy = true;
        // A new code replaces one shown (the helper's is cancelled as it drops).
        self.phones.code = None;
        self.phones.codes += 1;
        let serial = self.phones.codes;
        cx.spawn(async move |this, cx| {
            // The helper shows the code while it is in use; else the app's own link.
            let asked = cx
                .background_executor()
                .spawn(async move {
                    match helper_client() {
                        Some(client) => Err(client.show_code()),
                        None => Ok(starting.map(|starting| starting())),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.phones.busy = false;
                let shown = match asked {
                    Err(code) => code.and_then(|code| {
                        let (width, dark) = loomfox_bridge::pairing::qr(&code.uri)?;
                        Ok(Code { width, dark: Arc::new(dark), expires: Instant::now() + code.left, held: Some(code), serial })
                    }),
                    Ok(started) => match started {
                        Some(started) => this.keep_phone_link(started),
                        None => running.ok_or_else(|| "No link".to_string()),
                    }
                    .and_then(|listener| {
                        let (uri, expires) = listener.show_code()?;
                        let (width, dark) = loomfox_bridge::pairing::qr(&uri)?;
                        Ok(Code { width, dark: Arc::new(dark), expires, held: None, serial })
                    }),
                };
                match shown {
                    Ok(code) => this.phones.code = Some(code),
                    Err(error) => {
                        this.phones.error = Some(error);
                        this.stop_phone_link_if_idle(cx);
                    },
                }
                this.tick_phones(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::shell) fn cancel_phone_code(&mut self, cx: &mut Context<Self>) {
        if let Some(listener) = &self.phones.listener {
            listener.cancel_code();
        }
        self.phones.code = None;
        self.stop_phone_link_if_idle(cx);
        cx.notify();
    }

    /// Signs a phone out off the UI thread (it waits for an action the phone is taking, and
    /// for the lock file), then rereads the list and stops the link if none is left. While the
    /// helper is in use the phone leaves the shared list first, then the helper is asked to cut
    /// its links ([`forget::sign_out`]): a helper that hangs or is gone can't keep it.
    fn sign_out_phone(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(store) = phone_store() else { return };
        if self.phones.busy {
            return;
        }
        self.phones.error = None;
        self.phones.busy = true;
        let listener = self.phones.listener.clone();
        cx.spawn(async move |this, cx| {
            let (signed_out, listed) = cx
                .background_executor()
                .spawn(async move {
                    // Err((still paired, why)).
                    let signed_out = match (&listener, helper_client()) {
                        (_, Some(client)) => {
                            let signed = forget::sign_out(&store, &client, &key);
                            match (signed.removed, signed.warning) {
                                (Err(error), _) => Err((true, error)),
                                (Ok(_), Some(warning)) => Err((false, warning)),
                                (Ok(_), None) => Ok(()),
                            }
                        },
                        (Some(listener), None) => listener.sign_out(&key).map(drop).map_err(|error| (false, error)),
                        (None, None) => store.remove(&key).map(drop).map_err(|error| (false, error)),
                    };
                    (signed_out, store.list())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.phones.busy = false;
                match signed_out {
                    Err((true, error)) => this.phones.error = Some(t!("phones.not_removed", error = error).into_owned()),
                    Err((false, error)) => this.phones.error = Some(error),
                    Ok(()) => {},
                }
                this.phones.listed = Some(listed);
                this.phones.listed_at.set(Some(Instant::now()));
                this.stop_phone_link_if_idle(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Remove all phones: signs every phone out and deletes the key and the list, off the UI
    /// thread; the next pairing makes a new secret, so a new Mac key. While the helper is in use
    /// the shared files go first, then the helper drops its listener and key; one that doesn't
    /// answer is turned off ([`forget::reset`]), and the page says so.
    fn reset_phones(&mut self, cx: &mut Context<Self>) {
        let Some(store) = phone_store() else { return };
        if self.phones.busy || self.phones.helper.busy.is_some() {
            return;
        }
        self.phones.error = None;
        self.phones.code = None;
        self.phones.busy = true;
        let listener = self.phones.listener.take();
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let (reset, helper, listed) = cx
                .background_executor()
                .spawn(async move {
                    let (reset, helper) = match helper_client() {
                        Some(client) => {
                            // A listener of the app's own (there shouldn't be one) would hold the
                            // lock that tells a stopped helper is gone.
                            drop(listener);
                            let done = forget::reset(&store, &client, || stop_helper_now(root), forget::GONE_WITHIN);
                            (done.store, Some(done.helper))
                        },
                        None => {
                            let reset = match &listener {
                                Some(listener) => listener.reset(),
                                // A helper turned off by an earlier Remove all phones may still
                                // hold the listener: then pairing stays off.
                                None => forget::reset_alone(&store),
                            };
                            drop(listener);
                            (reset, None)
                        },
                    };
                    (reset, helper, store.list())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.phones.busy = false;
                let helper = match helper {
                    Some(HelperReset::Stopped(asked)) => {
                        this.helper_turned_off(cx);
                        Some(match asked {
                            Unanswered::NoAnswer(_) => t!("phones.reset_helper_off").into_owned(),
                            Unanswered::Failed(error) => t!("phones.reset_helper_failed_off", error = error).into_owned(),
                        })
                    },
                    Some(HelperReset::Stuck { .. }) => Some(t!("phones.reset_helper_stuck").into_owned()),
                    Some(HelperReset::Done) | None => None,
                };
                // The bridge's two reasons Remove all phones didn't finish, in your language.
                let reset = reset.map_err(|error| match error.as_str() {
                    forget::STILL_LISTENING => t!("phones.reset_helper_stuck").into_owned(),
                    forget::STILL_LISTED => t!("phones.reset_left_a_phone").into_owned(),
                    _ => error,
                });
                this.phones.error = match (reset, helper) {
                    (Err(error), Some(helper)) => Some(format!("{error} {helper}")),
                    (Err(error), None) => Some(error),
                    (Ok(()), helper) => helper,
                };
                this.phones.listed = Some(listed);
                this.phones.listed_at.set(Some(Instant::now()));
                cx.notify();
            });
        })
        .detach();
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
                // The helper's code: asked off the UI thread whether it still works (a phone used it).
                let helper_code = this.update(cx, |this, _| this.phones.code.as_ref().filter(|code| code.held.is_some()).map(|code| code.serial)).ok().flatten();
                let still = match helper_code {
                    Some(_) => cx.background_executor().spawn(async move { helper_client().map(|client| client.status().map(|status| status.code)) }).await,
                    None => None,
                };
                let going = this.update(cx, |this, cx| {
                    let live = match &this.phones.code {
                        Some(code) if code.held.is_some() => {
                            let used = Some(code.serial) == helper_code && matches!(still, Some(Ok(false)));
                            code.expires > Instant::now() && !used
                        },
                        _ => this.phones.listener.as_ref().is_some_and(|listener| listener.code_shown()),
                    };
                    if !live && this.phones.code.is_some() {
                        this.phones.code = None;
                        this.stop_phone_link_if_idle(cx);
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

    /// Pair a phone, or the code shown: Settings › Computers & phones and setup's phone step.
    pub(in crate::shell) fn pair_card(&self, tampered: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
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
                        return card.child(div().text_sm().text_color(theme.muted_foreground).child(t!("phones.no_state").to_string()));
                    }
                    if tampered {
                        return card.child(probed(
                            "phones-reset",
                            Button::new("phones-reset", t!("phones.reset").to_string())
                                .variant(ButtonVariant::Outline)
                                .disabled(self.phones.helper.busy.is_some())
                                .on_click(cx.listener(|this, _, _, cx| this.reset_phones(cx))),
                        ));
                    }
                    // One filled button on the page: Install helper leads until the helper is
                    // in, then Show code does.
                    let helper_leads = self.phones.helper.probe.as_ref().is_some_and(|probe| !probe.installed());
                    card.child(probed(
                        "phones-show-code",
                        Button::new("phones-show-code", t!("phones.show_code").to_string())
                            .variant(if helper_leads { ButtonVariant::Outline } else { ButtonVariant::Default })
                            .disabled(self.phones.helper.busy.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.show_phone_code(cx))),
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
        pair.into_any_element()
    }

    /// Settings › Phones.
    pub(in crate::shell) fn phones_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.phones.listed_at.get().is_none_or(|at| at.elapsed() >= LISTED_FOR) {
            self.refresh_phones(cx);
        }
        let tampered = matches!(&self.phones.listed, Some(Err(error)) if error == store::TAMPERED);
        let pair = self.pair_card(tampered, theme, cx);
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
        // Shown once, the first time a phone uses the Tailscale route; then Secure your tailnet
        // stays below the note.
        let notice = (self.tailnet_route_used() && !self.projects.state.tailnet_notice_seen).then(|| self.tailnet_row(true, theme, cx));
        let secure = notice.is_none().then(|| self.tailnet_row(false, theme, cx));

        // The phones paired with this Mac.
        let phones: Result<Vec<Phone>, String> = self.phones.listed.clone().unwrap_or_else(|| Ok(Vec::new()));
        let connected = match self.phones.helper.probe.as_ref().and_then(|probe| probe.running()) {
            Some(status) => status.connected.clone(),
            None => self.phones.listener.as_ref().map(|listener| listener.connected()).unwrap_or_default(),
        };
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
        // The Cloud computer above the phones, when there is one.
        let computers = self.cloud_computers(theme, cx);
        let phones_heading = computers.is_some().then(|| div().text_base().font_weight(FontWeight::SEMIBOLD).child(t!("cloud.phones").to_string()));
        div()
            .flex()
            .flex_col()
            .gap(px(CARD_GAP + 4.0))
            .max_w(px(900.0))
            .children(computers)
            .children(phones_heading)
            .children(notice)
            .child(self.helper_card(theme, cx))
            .child(pair)
            .children(error)
            .child(note)
            .children(secure)
            .children(self.phones.tailnet_policy.then(|| self.tailnet_policy_dialog(theme, cx)))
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

impl Shell {
    /// What Tailscale said last: the helper's, else the app's own listener's.
    fn tailnet_now(&self) -> Option<Tailnet> {
        match self.phones.helper.probe.as_ref().and_then(|probe| probe.running()) {
            Some(status) => status.tailnet.clone(),
            None => self.phones.listener.as_ref().map(|listener| listener.tailnet()),
        }
    }

    /// Whether a phone uses the Tailscale route: one last came over it, or Tailscale runs while
    /// a phone is paired.
    fn tailnet_route_used(&self) -> bool {
        let Some(Ok(phones)) = &self.phones.listed else { return false };
        !phones.is_empty() && (phones.iter().any(|phone| phone.via == "Tailscale") || self.tailnet_now().is_some_and(|tailnet| tailnet.running()))
    }

    fn put_tailnet_notice_away(&mut self) {
        if !self.projects.state.tailnet_notice_seen {
            self.projects.state.tailnet_notice_seen = true;
            self.projects.state.save();
        }
    }

    /// Secure your tailnet: what the default tailnet policy lets in, and Show policy. As the
    /// one-time notice it says the phone uses Tailscale, with Got it.
    fn tailnet_row(&self, notice: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let title = if notice { t!("phones.tailnet_notice_title") } else { t!("phones.tailnet_title") };
        let show = probed(
            "phones-tailnet-show",
            Button::new("phones-tailnet-show", t!("phones.tailnet_show").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(move |this, _, _, cx| {
                if notice {
                    this.put_tailnet_notice_away();
                }
                this.phones.tailnet_policy = true;
                cx.notify();
            })),
        );
        let got_it = notice.then(|| {
            probed(
                "phones-tailnet-got-it",
                Button::new("phones-tailnet-got-it", t!("phones.tailnet_got_it").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| {
                    this.put_tailnet_notice_away();
                    cx.notify();
                })),
            )
        });
        div()
            .flex()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .when(notice, |row| row.bg(brand::panel_raised()))
            .text_sm()
            .child(div().pt(px(2.0)).child(icon(SHIELD).text_color(theme.muted_foreground)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().font_weight(FontWeight::MEDIUM).child(title.to_string()))
                    .child(div().text_color(theme.muted_foreground).child(t!("phones.tailnet_line").to_string())),
            )
            .child(div().flex_none().flex().items_start().gap_2().children(got_it).child(show))
            .into_any_element()
    }

    /// The policy to copy, in Tailscale's three steps, with this computer's tailnet addresses.
    fn tailnet_policy_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (ips, owner) = match self.tailnet_now() {
            Some(Tailnet::Running { ips, owner, .. }) => (ips, owner),
            _ => (Vec::new(), None),
        };
        let port = loomfox_bridge::proto::PORT;
        let policy = tailscale::policy(&ips, owner.as_deref(), port);
        let rule = tailscale::phone_rule_for(&ips, owner.as_deref(), port);
        // Who the policy lets in: the login it names, else each member's own devices.
        let who = match &owner {
            Some(owner) => t!("phones.tailnet_who_owner", owner = loomfox_core::visible::escaped(owner)).into_owned(),
            None => t!("phones.tailnet_who_self").into_owned(),
        };
        let text = |key: &str| div().text_sm().text_color(theme.muted_foreground).child(t!(key, port = port).to_string());
        let body = match (policy, rule) {
            (Some(policy), Some(rule)) => div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(div().text_sm().text_color(theme.foreground).child(who))
                .child(text("phones.tailnet_steps"))
                .child(self.code_block("phones-tailnet-policy", Some("HuJSON"), &policy, theme, cx))
                .child(text("phones.tailnet_backup"))
                .child(text("phones.tailnet_blocked"))
                .child(self.code_block("phones-tailnet-rule", Some("HuJSON"), &rule, theme, cx))
                .into_any_element(),
            _ => text("phones.tailnet_no_address").into_any_element(),
        };
        let panel = div()
            .w(px(680.0))
            .max_h(px(640.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .p(px(24.0))
            .rounded(px(14.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(t!("phones.tailnet_title").to_string()))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t!("phones.tailnet_policy_line", port = port).to_string())),
            )
            .child(div().id("phones-tailnet-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(probed(
                        "phones-tailnet-admin",
                        Button::new("phones-tailnet-admin", t!("phones.tailnet_open").to_string()).variant(ButtonVariant::Outline).on_click(cx.listener(|_, _, _, cx| {
                            // Checks never open the browser.
                            if !cfg!(feature = "screenshot") {
                                cx.open_url(tailscale::POLICY_EDITOR);
                            }
                        })),
                    ))
                    .child(probed(
                        "phones-tailnet-done",
                        Button::new("phones-tailnet-done", t!("phones.tailnet_done").to_string()).on_click(cx.listener(|this, _, _, cx| {
                            this.phones.tailnet_policy = false;
                            cx.notify();
                        })),
                    )),
            );
        Modal::new("phones-tailnet-policy-dialog", true)
            .scrim_color(gpui::black().opacity(0.55))
            .transition(ModalTransition::DIALOG_NEW_YORK)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.phones.tailnet_policy = false;
                    cx.notify();
                }
            }))
            .panel(panel)
            .into_any_element()
    }
}

/// What the app's own listener does after a read of the paired phones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinkAfter {
    Keep,
    /// Nothing paired and no code shown.
    Stop,
    /// The record reads as tampered with: stop now, and put away a code shown.
    StopNow,
}

/// `listed` is the last read (None: not read yet). An unknown read that isn't tampered (a
/// passing I/O error) keeps the listener, as does a code shown with nothing paired yet.
fn link_after_read(code_shown: bool, listed: Option<&Result<Vec<Phone>, String>>) -> LinkAfter {
    match listed {
        Some(Err(error)) if error == store::TAMPERED => LinkAfter::StopNow,
        Some(Ok(phones)) if phones.is_empty() && !code_shown => LinkAfter::Stop,
        _ => LinkAfter::Keep,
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
    // seen.json isn't trusted: only the two words the bridge writes are shown, escaped.
    if matches!(phone.via.as_str(), "Wi-Fi" | "Tailscale") {
        parts.push(loomfox_core::visible::escaped(&phone.via));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tampered_record_stops_the_link_at_once() {
        let tampered: Result<Vec<Phone>, String> = Err(store::TAMPERED.into());
        assert_eq!(link_after_read(true, Some(&tampered)), LinkAfter::StopNow, "even with a code shown");
        assert_eq!(link_after_read(false, Some(&tampered)), LinkAfter::StopNow);
        // A passing read error keeps it, as does a list not read yet.
        let failed: Result<Vec<Phone>, String> = Err("Resource temporarily unavailable".into());
        assert_eq!(link_after_read(false, Some(&failed)), LinkAfter::Keep);
        assert_eq!(link_after_read(false, None), LinkAfter::Keep);
        // Nothing paired: stops unless a code is shown.
        let none: Result<Vec<Phone>, String> = Ok(Vec::new());
        assert_eq!(link_after_read(false, Some(&none)), LinkAfter::Stop);
        assert_eq!(link_after_read(true, Some(&none)), LinkAfter::Keep);
        let one: Result<Vec<Phone>, String> = Ok(vec![Phone { key: "ab".into(), name: "Test phone".into(), paired: String::new(), seen: String::new(), via: String::new() }]);
        assert_eq!(link_after_read(false, Some(&one)), LinkAfter::Keep);
    }
}
