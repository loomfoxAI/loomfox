//! Settings › Computers & phones: the Loomfox Cloud computer (Pro). Its row above the phones,
//! its page (this month's hours, what use has cost, the disk, the plan) and the cancel sheet.
//! Which screen shows, and which buttons, comes from [`loomfox_core::cloud_computer`]; the
//! numbers are the server's, formatted here.
//!
//! There is no paywall: signed out, the section offers Loomfox Cloud sign-in
//! ([`super::cloud_sign_in`]); signed in without a Cloud computer, it says so in one line. Pro is
//! sold on the website.

use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px};
use loomfox_core::cloud_computer::{self as cc, Action, Alert, Known, Reading, Screen, Shown};

use crate::cloud_account::TokenStore;
use crate::cloud_computer::{Act, CloudComputerSource, Done, SourceError};
use crate::shell::pages::cloud_sign_in::SignInFlow;
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::settings_page::SettingsSection;
use crate::shell::templates::companies::{elapsed, month_name, probed_wide};
use crate::tokens::{brand, fonts};
use crate::tokens::icons::{ARROW_LEFT, CLOUD, INFO, LOCK, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::{Modal, ModalTransition};

/// How long a reading is shown before the page reads again, and how often it is read while
/// Computers & phones is open.
const READ_FOR: Duration = Duration::from_secs(30);
/// How often the computer is read in the background, for Needs you.
const WATCH_EVERY: Duration = Duration::from_secs(60);
/// The longest wait between reads after errors in a row.
const BACKOFF_CAP: Duration = Duration::from_secs(300);

/// Whether this Mac is signed in to Loomfox Cloud.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum CloudAccount {
    /// The saved sign-in is being read.
    Checking,
    SignedOut,
    /// Signed in; the email once Cloud has said it.
    SignedIn(Option<String>),
}

/// Which part of the Cloud computer is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum CloudView {
    /// Its row in Computers & phones.
    #[default]
    Row,
    /// Its own page.
    Details,
}

/// The Cloud computer's state in the app.
pub(in crate::shell) struct CloudUi {
    pub(in crate::shell) source: Option<Arc<dyn CloudComputerSource>>,
    pub(in crate::shell) account: CloudAccount,
    /// Where the device token is kept, and the Cloud it is for.
    pub(in crate::shell) store: Arc<dyn TokenStore>,
    pub(in crate::shell) base: String,
    /// The email-code steps, while open.
    pub(in crate::shell) sign_in: Option<SignInFlow>,
    /// Bumped by each sign-in and sign-out. A read or an action that started under another
    /// session is dropped when it lands.
    pub(in crate::shell) session: u64,
    /// The device token this run signed in with, so Sign out can end it even if the Keychain
    /// can't be read. Never shown or logged.
    pub(in crate::shell) token: Option<String>,
    /// Bumped by each new watch, so only the newest keeps reading.
    watch: u64,
    /// Reads in a row that failed, for backing off.
    errors: u32,
    pub reading: Reading,
    pub view: CloudView,
    pub cancel_open: bool,
    caps_open: bool,
    pub(in crate::shell) busy: bool,
    pub(in crate::shell) error: Option<String>,
    read_at: Cell<Option<Instant>>,
    reading_now: Cell<bool>,
}

impl Default for CloudUi {
    fn default() -> Self {
        let source = crate::cloud_computer::fixture_source();
        // A screenshot fixture stands for a signed-in account.
        let account = if source.is_some() { CloudAccount::SignedIn(Some("alex@kitsune.studio".into())) } else { CloudAccount::Checking };
        CloudUi {
            source,
            account,
            store: crate::cloud_account::token_store(),
            base: crate::cloud_account::cloud_url(),
            sign_in: None,
            session: 0,
            token: None,
            watch: 0,
            errors: 0,
            reading: Reading::SignedOut,
            view: CloudView::Row,
            cancel_open: false,
            caps_open: false,
            busy: false,
            error: None,
            read_at: Cell::new(None),
            reading_now: Cell::new(false),
        }
    }
}

/// `at` (RFC 3339, read as UTC) `days` later, as "Jan 23".
fn day(at: &str, days: u64) -> Option<String> {
    let (month, day) = cc::utc_month_day(at, days)?;
    Some(t!("time.month_day", month = t!(format!("time.month_{month}")), day = day).into_owned())
}

/// A region's city, else its code.
fn region_name(code: &str) -> String {
    let city = match code {
        "nrt" => "Tokyo",
        "icn" => "Seoul",
        "sin" => "Singapore",
        "syd" => "Sydney",
        "bom" => "Mumbai",
        "fra" => "Frankfurt",
        "ams" => "Amsterdam",
        "lhr" => "London",
        "cdg" => "Paris",
        "iad" => "Virginia",
        "ord" => "Chicago",
        "sjc" => "San Jose",
        "lax" => "Los Angeles",
        "yyz" => "Toronto",
        "gru" => "São Paulo",
        other => return other.to_uppercase(),
    };
    city.to_string()
}

fn size_line(known: &Known) -> String {
    t!("cloud.size", cpus = known.computer.cpus, memory = known.computer.memory_mb / 1024).into_owned()
}

/// How full the disk is, from 0 to 1.
fn disk_fraction(known: &Known) -> f32 {
    let max = f64::from(known.computer.max_disk_gb);
    if max <= 0.0 { 0.0 } else { (disk_used(known).max(0.0) / max).min(1.0) as f32 }
}

/// The line under the row's name: size, region and what the state means.
fn meta_line(screen: Screen, known: &Known, stale: bool, now: u64) -> String {
    let mut parts = vec![size_line(known), region_name(&known.computer.region)];
    parts.extend(state_phrase(screen, known, now));
    if stale {
        parts.push(t!("cloud.stale").into_owned());
    }
    parts.join(" · ")
}

/// What the state means, in a few words ("asleep since 14:20, wakes when work arrives").
fn state_phrase(screen: Screen, known: &Known, now: u64) -> Option<String> {
    let computer = &known.computer;
    match screen {
        Screen::SettingUp | Screen::Gone => None,
        Screen::Ready => Some(t!("cloud.ready_line").into_owned()),
        Screen::Asleep => Some(match computer.last_activity_at.as_deref().and_then(loomfox_core::time::parse_rfc3339) {
            Some(at) => t!("cloud.asleep_since", time = loomfox_core::time::local(at).hm).into_owned(),
            None => t!("cloud.asleep").into_owned(),
        }),
        Screen::Working => computer
            .awake_since
            .as_deref()
            .and_then(loomfox_core::time::parse_rfc3339)
            .map(|since| t!("cloud.awake_for", time = elapsed(since, now)).into_owned()),
        Screen::PausedCap => known.usage.as_ref().and_then(|usage| day(&usage.period_end, 0)).map(|date| t!("cloud.capped_line", date = date).into_owned()),
        Screen::PausedPayment => Some(t!("cloud.payment_line").into_owned()),
        Screen::Cancelling => computer.cancel_at.as_deref().and_then(|at| day(at, 0)).map(|date| t!("cloud.cancelling_line", date = date).into_owned()),
        Screen::KeptReadOnly => Some(match computer.delete_after.as_deref().and_then(|at| day(at, 0)) {
            Some(date) => t!("cloud.kept_line", date = date).into_owned(),
            None => t!("cloud.kept_line_undated").into_owned(),
        }),
    }
}

/// The state's tag: its word in a pill of its colour; a spinner while it works.
fn state_tag(screen: Screen, theme: &Theme, cx: &App) -> AnyElement {
    let (word, color, spins) = match screen {
        Screen::SettingUp => (t!("cloud.tag_setting_up"), brand::working(), true),
        Screen::Working => (t!("cloud.tag_working"), brand::working(), true),
        Screen::Ready => (t!("cloud.tag_ready"), brand::success(), false),
        Screen::Asleep => (t!("cloud.tag_asleep"), brand::quiet(), false),
        Screen::PausedCap => (t!("cloud.tag_paused_cap"), brand::failed(), false),
        Screen::PausedPayment => (t!("cloud.tag_paused_payment"), brand::failed(), false),
        Screen::Cancelling => (t!("cloud.tag_cancelling"), brand::apricot(), false),
        Screen::KeptReadOnly | Screen::Gone => (t!("cloud.tag_kept"), brand::quiet(), false),
    };
    let spinner = spins.then(|| crate::shell::glyph_mark(Glyph::Working, 11.0, "cloud-tag", theme, cx));
    pill(spinner, word.into_owned(), color).into_any_element()
}

fn pill(lead: Option<AnyElement>, word: String, color: Hsla) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(5.0))
        .px(px(8.0))
        .py(px(1.0))
        .rounded_full()
        .border_1()
        .border_color(color.opacity(0.45))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .whitespace_nowrap()
        .children(lead)
        .child(word)
}

/// A thin bar `fraction` full.
fn bar(fraction: f32, color: Hsla, height: f32, theme: &Theme) -> gpui::Div {
    div()
        .h(px(height))
        .w_full()
        .rounded(px(height / 2.0))
        .bg(theme.border)
        .overflow_hidden()
        .child(div().h_full().w(gpui::relative(fraction)).rounded(px(height / 2.0)).bg(color))
}

/// The wait before the next read: `every`, longer after errors in a row.
fn cc_backoff(every: Duration, errors: u32) -> Duration {
    loomfox_core::cloud_account::backoff(every, errors, BACKOFF_CAP)
}

/// A bar's colour by how full it is: room, busy, nearly full.
fn health_color(health: cc::Health) -> Hsla {
    match health {
        cc::Health::Room => brand::success(),
        cc::Health::Busy => brand::working(),
        cc::Health::Full => brand::failed(),
    }
}

/// A CPU or memory card's value, bar and line. Only a current reading gets a number and a
/// bar; asleep, idle or unknown get a word and no bar, never a 0% that isn't so.
fn meter_parts(meter: cc::Meter, theme: &Theme) -> (String, gpui::Div, String) {
    let (value, line) = meter_words(meter);
    let bar = match meter {
        cc::Meter::Percent(p) => bar((p / 100.0) as f32, health_color(cc::health(p)), 8.0, theme),
        cc::Meter::Asleep | cc::Meter::Idle | cc::Meter::Unknown => div().h(px(8.0)),
    };
    (value, bar, line)
}

/// A meter's value and the line under it.
fn meter_words(meter: cc::Meter) -> (String, String) {
    let (value, line) = match meter {
        cc::Meter::Percent(p) => return (cc::percent(p), t!("cloud.load_live").into_owned()),
        cc::Meter::Asleep => (t!("cloud.meter_asleep"), t!("cloud.load_asleep_line")),
        cc::Meter::Idle => (t!("cloud.meter_idle"), t!("cloud.load_idle_line")),
        cc::Meter::Unknown => (t!("cloud.meter_unknown"), t!("cloud.load_unknown_line")),
    };
    (value.into_owned(), line.into_owned())
}

/// The disk as shown: used if Cloud says, else its size.
fn disk_used(known: &Known) -> f64 {
    known.computer.disk_used_gb.unwrap_or(f64::from(known.computer.disk_gb))
}

impl Shell {
    /// At launch: reads the saved sign-in (off the UI thread, as the Keychain may ask), checks
    /// it with Cloud, then watches the computer.
    pub(crate) fn start_cloud_watch(&mut self, cx: &mut Context<Self>) {
        if self.cloud.source.is_some() {
            self.watch_cloud(cx);
            return;
        }
        let store = self.cloud.store.clone();
        let base = self.cloud.base.clone();
        let session = self.cloud.session;
        cx.spawn(async move |this, cx| {
            let checked = cx
                .background_executor()
                .spawn(async move {
                    let token = store.get(&base).ok().flatten()?;
                    let me = crate::cloud_account::client(&base).me(&token);
                    Some((base, token, me))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Signed in or out from the dialog meanwhile: that is newer.
                if this.cloud.session != session {
                    return;
                }
                match checked {
                    None => this.cloud.account = CloudAccount::SignedOut,
                    // The sign-in was taken back (signed out from another device).
                    Some((_, _, Err(loomfox_core::cloud_account::SignInError::SignedOut))) => this.forget_cloud_sign_in(cx),
                    Some((_, token, me)) => this.begin_cloud_session(token, me.ok().map(|account| account.email), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A new sign-in: reads and actions from before it no longer count, and the computer is
    /// read with `token`.
    pub(in crate::shell) fn begin_cloud_session(&mut self, token: String, email: Option<String>, cx: &mut Context<Self>) {
        let source = crate::cloud_computer::source_for(&self.cloud.base, &token);
        self.begin_cloud_session_with(source, token, email, cx);
    }

    fn begin_cloud_session_with(&mut self, source: Arc<dyn CloudComputerSource>, token: String, email: Option<String>, cx: &mut Context<Self>) {
        self.new_cloud_session();
        self.cloud.account = CloudAccount::SignedIn(email);
        self.cloud.source = Some(source);
        self.cloud.token = Some(token);
        self.watch_cloud(cx);
        cx.notify();
    }

    /// Starts a new session: what was read or asked under the last one is forgotten.
    pub(in crate::shell) fn new_cloud_session(&mut self) {
        let cloud = &mut self.cloud;
        cloud.session += 1;
        cloud.watch += 1;
        cloud.reading = Reading::SignedOut;
        cloud.read_at.set(None);
        cloud.reading_now.set(false);
        cloud.busy = false;
        cloud.error = None;
        cloud.errors = 0;
    }

    /// Reads the computer now and again and again: every 30 seconds while Computers & phones
    /// is open, else every minute (so a cap or a failed payment reaches Needs you), waiting
    /// longer after errors in a row. A newer sign-in or a sign-out ends it.
    pub(in crate::shell) fn watch_cloud(&mut self, cx: &mut Context<Self>) {
        self.cloud.watch += 1;
        self.cloud.errors = 0;
        let watch = self.cloud.watch;
        cx.spawn(async move |this, cx| {
            loop {
                let wait = this.update(cx, |this, cx| {
                    if this.cloud.watch != watch || this.cloud.source.is_none() {
                        return None;
                    }
                    this.refresh_cloud(cx);
                    let open = this.agent_settings.open && this.settings_section() == SettingsSection::Devices;
                    Some(cc_backoff(if open { READ_FOR } else { WATCH_EVERY }, this.cloud.errors))
                });
                let Ok(Some(wait)) = wait else { break };
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();
    }

    /// Reads the computer off the UI thread (once at a time), then redraws. A failed read keeps
    /// the last state known.
    fn refresh_cloud(&self, cx: &mut Context<Self>) {
        let Some(source) = self.cloud.source.clone() else { return };
        if self.cloud.reading_now.replace(true) {
            return;
        }
        let session = self.cloud.session;
        cx.spawn(async move |this, cx| {
            let read = cx.background_executor().spawn(async move { source.read() }).await;
            let _ = this.update(cx, |this, cx| {
                // Read under a sign-in that has since ended or changed: not this account's.
                if this.cloud.session != session {
                    return;
                }
                if matches!(&read, Err(SourceError::Refused { code, .. }) if code == "unauthorized") {
                    this.cloud.reading_now.set(false);
                    this.forget_cloud_sign_in(cx);
                    return;
                }
                this.cloud.errors = if read.is_ok() { 0 } else { this.cloud.errors.saturating_add(1) };
                let before = std::mem::replace(&mut this.cloud.reading, Reading::SignedOut);
                this.cloud.reading = match read {
                    Ok(Some(known)) => Reading::Fresh(known),
                    Ok(None) => Reading::NoComputer,
                    Err(_) => before.clone().failed(),
                };
                this.cloud.read_at.set(Some(Instant::now()));
                this.cloud.reading_now.set(false);
                // The same as the last read: nothing to redraw.
                if this.cloud.reading != before {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Does `act` off the UI thread, opens the page it leaves to open, then reads again.
    fn cloud_act(&mut self, act: Act, cx: &mut Context<Self>) {
        let Some(source) = self.cloud.source.clone() else { return };
        if self.cloud.busy {
            return;
        }
        self.cloud.busy = true;
        self.cloud.error = None;
        let session = self.cloud.session;
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { source.act(&act) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.cloud.session != session {
                    return;
                }
                this.cloud.busy = false;
                match done {
                    Ok(Done::Open(url)) => cx.open_url(&url),
                    Ok(Done::Nothing) => {},
                    Err(error) => this.cloud.error = Some(error.message().to_string()),
                }
                this.cloud.read_at.set(None);
                this.refresh_cloud(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn raise_cloud_cap(&mut self, cx: &mut Context<Self>) {
        let Shown::Row { known, .. } = cc::shown(&self.cloud.reading) else { return };
        let Some(usage) = known.usage.as_ref() else { return };
        let cap = cc::next_cap(usage.monthly_spend_cap_cents);
        self.cloud_act(Act::SetSpendCap(cap), cx);
    }

    /// Opens the Cloud computer's page in Settings.
    pub(in crate::shell) fn open_cloud_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_section(SettingsSection::Devices, window, cx);
        self.cloud.view = CloudView::Details;
        cx.notify();
    }

    /// The main button of a Cloud item in Needs you or a notification.
    pub(in crate::shell) fn cloud_need_action(&mut self, alert: Alert, cx: &mut Context<Self>) {
        match alert {
            Alert::Cap => self.raise_cloud_cap(cx),
            Alert::Payment => self.cloud_act(Act::UpdateCard, cx),
        }
    }

    /// The Cloud computer's Needs you item, if it has one: one for the whole account.
    pub(in crate::shell) fn cloud_alert(&self) -> Option<Alert> {
        cc::alert_of(&self.cloud.reading)
    }

    /// Who, what and the line of a Cloud item in Needs you.
    pub(in crate::shell) fn cloud_need_words(&self, alert: Alert) -> (String, String, String) {
        let known = match cc::shown(&self.cloud.reading) {
            Shown::Row { known, .. } => Some(known),
            Shown::Nothing | Shown::CantReach => None,
        };
        let usage = known.and_then(|known| known.usage.as_ref());
        let who = t!("cloud.name").into_owned();
        match alert {
            Alert::Cap => {
                let cap = usage.map(|usage| cc::dollars(usage.monthly_spend_cap_cents)).unwrap_or_default();
                let month = usage.map(|usage| month_name(&usage.period_start)).unwrap_or_default();
                let hours = usage.map(|usage| cc::hours(usage.active_seconds)).unwrap_or_default();
                (who, t!("cloud.need_cap_title", cap = cap, month = month).into_owned(), t!("cloud.need_cap_line", hours = hours).into_owned())
            },
            Alert::Payment => {
                (who, t!("cloud.need_payment_title").into_owned(), t!("cloud.need_payment_line").into_owned())
            },
        }
    }

    /// The Computers group above the phones, or None when there is no Cloud computer to show.
    pub(in crate::shell) fn cloud_computers(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.cloud.source.is_some() && self.cloud.read_at.get().is_none_or(|at| at.elapsed() >= READ_FOR) {
            self.refresh_cloud(cx);
        }
        let (row, account) = match &self.cloud.account {
            CloudAccount::Checking => return None,
            CloudAccount::SignedOut => (Some(self.cloud_sign_in_row(theme, cx)), None),
            CloudAccount::SignedIn(email) => {
                let row = match cc::shown(&self.cloud.reading) {
                    Shown::Nothing => None,
                    Shown::Row { screen, known, stale } => Some(self.cloud_row(screen, known, stale, theme, cx)),
                    Shown::CantReach => Some(cant_reach_row(theme)),
                };
                let none = (self.cloud.reading == Reading::NoComputer).then(|| t!("cloud.no_computer").into_owned());
                (row, Some(self.cloud_account_line(email.as_deref(), none, theme, cx)))
            },
        };
        let row = row.map(|row| div().flex().flex_col().rounded_lg().border_1().border_color(theme.border).bg(brand::panel_raised()).overflow_hidden().child(row));
        let error = self.cloud.error.clone().map(|error| div().text_sm().text_color(theme.destructive).child(error));
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(t!("cloud.computers").to_string()))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(t!("cloud.computers_line").to_string())),
                )
                .children(row)
                .children(account)
                .children(error)
                .children(self.cloud.sign_in.as_ref().map(|flow| self.cloud_sign_in_dialog(flow, theme, cx)))
                .into_any_element(),
        )
    }

    fn cloud_button(&self, action: Action, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.cloud.busy;
        let (id, label, variant): (&'static str, SharedString, ButtonVariant) = match action {
            Action::Details => ("cloud-details", t!("cloud.details").into(), ButtonVariant::Outline),
            Action::RaiseCap => ("cloud-raise-cap", t!("cloud.raise_cap").into(), ButtonVariant::Default),
            Action::UpdateCard => ("cloud-update-card", t!("cloud.update_card").into(), ButtonVariant::Default),
            Action::Download => ("cloud-download", t!("cloud.download_short").into(), ButtonVariant::Default),
            Action::CancelPro => ("cloud-cancel-pro", t!("cloud.cancel_pro").into(), ButtonVariant::Ghost),
            Action::KeepPro => ("cloud-undo-cancel", t!("cloud.keep_pro").into(), ButtonVariant::Outline),
            Action::ChangeCap => ("cloud-change-cap", t!("cloud.change").into(), ButtonVariant::Outline),
        };
        let button = Button::new(id, label).variant(variant).size(ButtonSize::Sm).disabled(busy && action != Action::Details);
        let button = match action {
            Action::Details => button.on_click(cx.listener(|this, _, _, cx| {
                this.cloud.view = CloudView::Details;
                cx.notify();
            })),
            Action::RaiseCap => button.on_click(cx.listener(|this, _, _, cx| this.raise_cloud_cap(cx))),
            Action::UpdateCard => button.on_click(cx.listener(|this, _, _, cx| this.cloud_act(Act::UpdateCard, cx))),
            Action::Download => button.on_click(cx.listener(|this, _, _, cx| this.cloud_act(Act::Download, cx))),
            Action::CancelPro => button.on_click(cx.listener(|this, _, _, cx| {
                this.cloud.cancel_open = true;
                cx.notify();
            })),
            Action::KeepPro => button.on_click(cx.listener(|this, _, _, cx| this.cloud_act(Act::KeepPro, cx))),
            Action::ChangeCap => button.on_click(cx.listener(|this, _, _, cx| {
                this.cloud.caps_open = !this.cloud.caps_open;
                cx.notify();
            })),
        };
        probed(id, button)
    }

    fn cloud_row(&self, screen: Screen, known: &Known, stale: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let usage = known.usage.as_ref();
        let load = |label: String, fraction: f32, color: Hsla, value: String| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(div().w(px(36.0)).flex_none().whitespace_nowrap().child(label))
                .child(div().flex_1().min_w_0().child(bar(fraction, color, 5.0, theme)))
                .child(div().w(px(72.0)).flex_none().flex().justify_end().whitespace_nowrap().text_color(theme.foreground.opacity(0.8)).child(value))
        };
        let hours = usage.map(|usage| {
            let past = usage.active_seconds > usage.included_seconds;
            load(
                t!("cloud.hours").into_owned(),
                cc::fraction(usage.active_seconds, usage.included_seconds),
                if past { brand::working() } else { brand::success() },
                t!("cloud.of", used = cc::hours(usage.active_seconds), total = cc::hours(usage.included_seconds)).into_owned(),
            )
        });
        let disk = load(
            t!("cloud.disk").into_owned(),
            disk_fraction(known),
            brand::review(),
            t!("cloud.of_gb", used = cc::gb(disk_used(known)), total = known.computer.max_disk_gb).into_owned(),
        );
        let actions: Vec<AnyElement> = cc::row_actions(screen).iter().map(|action| self.cloud_button(*action, cx)).collect();
        probed_wide(
            "cloud-row",
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(14.0))
                .px_4()
                .py(px(13.0))
                .when(stale, |row| row.opacity(0.85))
                .child(device_icon(theme))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t!("cloud.name").to_string())
                                .child(pill(None, t!("cloud.pro").into_owned(), brand::review()))
                                .child(state_tag(screen, theme, cx)),
                        )
                        .child(div().min_w_0().text_xs().text_color(theme.muted_foreground).child(meta_line(screen, known, stale, now))),
                )
                .child(div().w(px(184.0)).flex_none().flex().flex_col().gap(px(5.0)).children(hours).child(disk))
                .child(div().flex_none().flex().items_center().gap_2().children(actions)),
        )
    }

    /// The Cloud computer's page: this month's hours, what use cost, the disk and the plan.
    pub(in crate::shell) fn cloud_details_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.cloud.read_at.get().is_none_or(|at| at.elapsed() >= READ_FOR) {
            self.refresh_cloud(cx);
        }
        let back = probed(
            "cloud-back",
            div()
                .id("cloud-back")
                .flex()
                .items_center()
                .gap_1()
                .text_sm()
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|style| style.text_color(theme.foreground))
                .child(icon(ARROW_LEFT).size(px(14.0)).text_color(theme.muted_foreground))
                .child(t!("devices.title").to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cloud.view = CloudView::Row;
                    this.cloud.caps_open = false;
                    cx.notify();
                })),
        );
        let Shown::Row { screen, known, stale } = cc::shown(&self.cloud.reading) else {
            let line = match cc::shown(&self.cloud.reading) {
                Shown::CantReach => t!("cloud.cant_reach_line").to_string(),
                Shown::Nothing | Shown::Row { .. } => String::new(),
            };
            return div().flex().flex_col().gap_4().child(back).child(div().text_sm().text_color(theme.muted_foreground).child(line)).into_any_element();
        };
        let computer = &known.computer;
        let now = loomfox_core::time::now_secs();
        let mut lede = vec![t!("cloud.pro").into_owned(), region_name(&computer.region), size_line(known)];
        lede.extend(state_phrase(screen, known, now));
        if stale {
            lede.push(t!("cloud.stale").into_owned());
        }
        let page_actions = cc::page_actions(computer, known.usage.as_ref());
        let main: Vec<AnyElement> = page_actions
            .iter()
            .filter(|action| matches!(action, Action::RaiseCap | Action::UpdateCard | Action::Download))
            .map(|action| self.cloud_button(*action, cx))
            .collect();
        let header = div()
            .flex()
            .items_start()
            .gap_4()
            .child(device_icon(theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().flex().items_center().gap_2().child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(t!("cloud.name").to_string())).child(state_tag(screen, theme, cx)))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(lede.join(" · "))),
            )
            .child(div().flex_none().flex().gap_2().children(main));

        let card = |label: String, value: String, of: String, meter: gpui::Div, line: String| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .px_4()
                .py(px(14.0))
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .child(div().text_xs().text_color(theme.muted_foreground).child(label))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .gap(px(6.0))
                        .child(div().text_2xl().font_weight(FontWeight::SEMIBOLD).font_features(fonts::numeric()).child(value))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(of)),
                )
                .child(meter)
                .child(div().text_xs().text_color(theme.muted_foreground).child(line))
        };
        // CPU, memory and disk on one row; this month's hours and what they cost below.
        let mut cards: Vec<gpui::Div> = Vec::new();
        for (label, meter, of) in [
            (t!("cloud.cpu"), cc::cpu_meter(computer, stale), t!("cloud.of_vcpu", cpus = computer.cpus)),
            (t!("cloud.memory"), cc::memory_meter(computer, stale), t!("cloud.of_memory", gb = computer.memory_mb / 1024)),
        ] {
            let (value, bar, line) = meter_parts(meter, theme);
            let of = if matches!(meter, cc::Meter::Percent(_)) { of.into_owned() } else { String::new() };
            cards.push(card(label.into_owned(), value, of, bar, line));
        }
        let disk_line = if computer.disk_used_gb.is_some() {
            t!("cloud.disk_now", gb = computer.disk_gb).into_owned()
        } else {
            t!("cloud.disk_grows").into_owned()
        };
        cards.push(card(
            t!("cloud.disk").into_owned(),
            format!("{} GB", cc::gb(disk_used(known))),
            t!("cloud.disk_of", max = computer.max_disk_gb).into_owned(),
            bar(disk_fraction(known), health_color(cc::health(f64::from(disk_fraction(known)) * 100.0)), 8.0, theme),
            disk_line,
        ));
        let mut month_cards: Vec<gpui::Div> = Vec::new();
        if let Some(usage) = known.usage.as_ref() {
            let rate = cc::dollars(usage.overage_cents_per_hour);
            let included = cc::fraction(usage.included_seconds, usage.active_seconds.max(usage.included_seconds));
            let used = cc::fraction(usage.active_seconds, usage.active_seconds.max(usage.included_seconds));
            // Green up to the included hours, amber past them.
            let meter = div()
                .h(px(8.0))
                .w_full()
                .rounded(px(4.0))
                .bg(theme.border)
                .overflow_hidden()
                .flex()
                .child(div().h_full().w(gpui::relative(used.min(included))).bg(brand::success()))
                .child(div().h_full().w(gpui::relative((used - included).max(0.0))).bg(brand::working()));
            let line = if usage.overage_seconds > 0 {
                t!("cloud.past_allowance", hours = cc::hours(usage.overage_seconds), rate = rate).into_owned()
            } else {
                t!("cloud.within_allowance", rate = rate).into_owned()
            };
            month_cards.push(card(
                t!("cloud.hours_in", month = month_name(&usage.period_start)).into_owned(),
                cc::hours(usage.active_seconds),
                t!("cloud.of_included", hours = cc::hours(usage.included_seconds)).into_owned(),
                meter,
                line,
            ));
            month_cards.push(card(
                t!("cloud.billed").into_owned(),
                cc::dollars(usage.overage_cents),
                t!("cloud.of_cap", cap = cc::dollars(usage.monthly_spend_cap_cents)).into_owned(),
                bar(cc::fraction(usage.overage_cents, usage.monthly_spend_cap_cents), brand::working(), 8.0, theme),
                t!("cloud.cap_line").into_owned(),
            ));
        }

        // The plan and settings, one per line.
        let line = |ix: usize, label: String, value: AnyElement, button: Option<AnyElement>| {
            div()
                .flex()
                .items_center()
                .gap_4()
                .px_4()
                .py(px(11.0))
                .min_h(px(44.0))
                .text_sm()
                .when(ix > 0, |row| row.border_t_1().border_color(theme.border))
                .child(div().w(px(200.0)).flex_none().text_color(theme.muted_foreground).child(label))
                .child(div().flex_1().min_w_0().child(value))
                .children(button)
        };
        let has = |action: Action| page_actions.contains(&action);
        let mut plan = vec![match computer.plan_price_cents {
            Some(cents) => t!("cloud.plan_price", price = cc::dollars(cents)).into_owned(),
            None => t!("cloud.plan_plain").into_owned(),
        }];
        match (computer.cancel_at.as_deref(), computer.period_end.as_deref()) {
            (Some(at), _) => plan.extend(day(at, 0).map(|date| t!("cloud.stops", date = date).into_owned())),
            (None, Some(at)) if screen != Screen::KeptReadOnly => plan.extend(day(at, 0).map(|date| t!("cloud.renews", date = date).into_owned())),
            (None, _) => {},
        }
        let mut lines: Vec<AnyElement> = Vec::new();
        lines.push(line(lines.len(), t!("cloud.plan").into_owned(), plan.join(" · ").into_any_element(), [Action::CancelPro, Action::KeepPro].into_iter().find(|action| has(*action)).map(|action| self.cloud_button(action, cx))).into_any_element());
        if let Some(usage) = known.usage.as_ref() {
            let caps = self.cloud.caps_open.then(|| {
                div().flex().flex_wrap().gap_2().pt_2().children(cc::CAPS.iter().map(|cents| {
                    let cents = *cents;
                    let on = cents == usage.monthly_spend_cap_cents;
                    probed(
                        format!("cloud-cap-{cents}"),
                        Button::new(SharedString::from(format!("cloud-cap-{cents}")), cc::dollars(cents))
                            .variant(if on { ButtonVariant::Secondary } else { ButtonVariant::Outline })
                            .size(ButtonSize::Xs)
                            .disabled(on || self.cloud.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cloud.caps_open = false;
                                this.cloud_act(Act::SetSpendCap(cents), cx);
                            })),
                    )
                }))
            });
            let value = div().flex().flex_col().child(t!("cloud.cap_value", cap = cc::dollars(usage.monthly_spend_cap_cents)).to_string()).children(caps).into_any_element();
            lines.push(line(lines.len(), t!("cloud.cap").into_owned(), value, has(Action::ChangeCap).then(|| self.cloud_button(Action::ChangeCap, cx))).into_any_element());
        }
        lines.push(
            line(
                lines.len(),
                t!("cloud.keys").into_owned(),
                div().flex().items_center().gap_2().child(icon(LOCK).size(px(14.0)).flex_none().text_color(theme.muted_foreground)).child(div().flex_1().min_w_0().child(t!("cloud.keys_line").to_string())).into_any_element(),
                None,
            )
            .into_any_element(),
        );
        let error = self.cloud.error.clone().map(|error| div().text_sm().text_color(theme.destructive).child(error));
        div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .max_w(px(900.0))
            .child(back)
            .child(header)
            .children(error)
            .child(div().flex().gap(px(12.0)).children(cards))
            .when(!month_cards.is_empty(), |page| page.child(div().flex().gap(px(12.0)).children(month_cards)))
            .child(div().flex().flex_col().rounded_lg().border_1().border_color(theme.border).bg(brand::panel_raised()).overflow_hidden().children(lines))
            .child(div().text_sm().text_color(theme.muted_foreground).child(t!("cloud.snapshots").to_string()))
            .children(self.cloud.cancel_open.then(|| self.cloud_cancel_sheet(known, theme, cx)))
            .into_any_element()
    }

    /// Cancel Pro?: when the computer stops, how long its disk is kept, and what is stored on it.
    fn cloud_cancel_sheet(&self, known: &Known, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let computer = &known.computer;
        let end = computer.period_end.as_deref();
        let stops = end.and_then(|at| day(at, 0));
        let kept = end.and_then(|at| day(at, cc::RETAIN_DAYS));
        let line = |ix: usize, label: String, text: String| {
            div()
                .flex()
                .gap_4()
                .px_4()
                .py(px(11.0))
                .text_sm()
                .when(ix > 0, |row| row.border_t_1().border_color(theme.border))
                .child(div().w(px(130.0)).flex_none().text_color(theme.muted_foreground).child(label))
                .child(div().flex_1().min_w_0().child(text))
        };
        let lines = div()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .overflow_hidden()
            .child(line(0, stops.clone().unwrap_or_else(|| t!("cloud.period_end").into_owned()), t!("cloud.cancel_stops").into_owned()))
            .child(line(
                1,
                kept.as_ref().map(|date| t!("cloud.cancel_until", date = date).into_owned()).unwrap_or_else(|| t!("cloud.cancel_until_undated", days = cc::RETAIN_DAYS).into_owned()),
                t!("cloud.cancel_kept").into_owned(),
            ))
            .child(line(2, t!("cloud.cancel_after").into_owned(), t!("cloud.cancel_deleted").into_owned()));
        // A7: Cloud doesn't say which companies live on the computer, so the warning covers any.
        let stored = {
            let warning = match &kept {
                Some(date) => t!("cloud.cancel_stored", date = date).into_owned(),
                None => t!("cloud.cancel_stored_undated").into_owned(),
            };
            let moves = probed(
                "cloud-move",
                Button::new("cloud-move", t!("cloud.move_here").to_string())
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .disabled(self.cloud.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.cloud_act(Act::MoveToComputer, cx))),
            );
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .px(px(14.0))
                .py(px(12.0))
                .rounded_lg()
                .border_1()
                .border_color(brand::apricot().opacity(0.4))
                .text_sm()
                .child(div().flex().gap(px(10.0)).child(div().pt(px(2.0)).child(icon(INFO).text_color(brand::apricot()))).child(div().flex_1().min_w_0().child(warning)))
                .child(
                    div().flex().flex_wrap().gap_2().child(moves).child(probed(
                        "cloud-cancel-download",
                        Button::new("cloud-cancel-download", t!("cloud.download").to_string())
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .disabled(self.cloud.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.cloud_act(Act::Download, cx))),
                    )),
                )
        };
        let error = self.cloud.error.clone().map(|error| div().text_sm().text_color(theme.destructive).child(error));
        let panel = div()
            .w(px(600.0))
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
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(t!("cloud.cancel_title").to_string()))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(match &stops {
                        Some(date) => t!("cloud.cancel_line", date = date).into_owned(),
                        None => t!("cloud.cancel_line_undated").into_owned(),
                    })),
            )
            .child(lines)
            .child(stored)
            .children(error)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(probed(
                        "cloud-keep-pro",
                        Button::new("cloud-keep-pro", t!("cloud.keep_pro").to_string()).variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| {
                            this.cloud.cancel_open = false;
                            cx.notify();
                        })),
                    ))
                    .child(probed(
                        "cloud-cancel-confirm",
                        Button::new("cloud-cancel-confirm", t!("cloud.cancel_confirm").to_string())
                            .variant(ButtonVariant::Destructive)
                            .disabled(self.cloud.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cloud.cancel_open = false;
                                this.cloud_act(Act::CancelPro, cx);
                            })),
                    )),
            );
        Modal::new("cloud-cancel", true)
            .scrim_color(gpui::black().opacity(0.55))
            .transition(ModalTransition::DIALOG_NEW_YORK)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.cloud.cancel_open = false;
                    cx.notify();
                }
            }))
            .panel(panel)
            .into_any_element()
    }

    /// For screenshot runs: opens the Cloud computer's page, and its cancel sheet.
    #[cfg(feature = "screenshot")]
    pub(crate) fn show_cloud_screenshot(&mut self, part: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_section(SettingsSection::Devices, window, cx);
        self.cloud.view = if matches!(part, "details" | "cancel") { CloudView::Details } else { CloudView::Row };
        self.cloud.cancel_open = part == "cancel";
        self.refresh_cloud(cx);
        cx.notify();
    }
}

fn device_icon(theme: &Theme) -> AnyElement {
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
        .child(icon(CLOUD).size(px(18.0)).text_color(theme.muted_foreground))
        .into_any_element()
}

/// Cloud didn't answer and no state is known: a row that says so, with no state.
fn cant_reach_row(theme: &Theme) -> AnyElement {
    probed_wide(
        "cloud-row",
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(14.0))
            .px_4()
            .py(px(13.0))
            .child(device_icon(theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t!("cloud.name").to_string())
                            .child(pill(None, t!("cloud.tag_cant_reach").into_owned(), brand::quiet())),
                    )
                    .child(div().text_xs().text_color(theme.muted_foreground).child(t!("cloud.cant_reach_line").to_string())),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud_computer::{CloudComputerSource, Fixture};

    fn known(name: &str) -> Known {
        Fixture::named(name).unwrap().read().unwrap().unwrap()
    }

    fn line(name: &str, stale: bool) -> String {
        let known = known(name);
        meta_line(cc::screen(&known.computer, known.usage.as_ref()), &known, stale, 0)
    }

    // A3 and the boards' rows: the server's size, region and dates, in UTC.
    #[test]
    fn row_lines_say_what_each_state_means() {
        assert!(line("ready", false).starts_with("4 CPUs, 8 GB · Tokyo · asleep until work arrives"));
        assert_eq!(line("capped", false), "4 CPUs, 8 GB · Tokyo · won’t wake until Jan 1 or a higher cap");
        assert_eq!(line("cancelling", false), "4 CPUs, 8 GB · Tokyo · stops Jan 23, when Pro ends");
        assert_eq!(line("kept", false), "4 CPUs, 8 GB · Tokyo · read-only until Feb 22, then deleted");
        assert_eq!(line("setup", false), "4 CPUs, 8 GB · Tokyo");
    }

    // A6: a stale row says it can't reach Cloud.
    #[test]
    fn a_stale_row_says_so() {
        assert!(line("working", true).ends_with("can’t reach Loomfox Cloud, showing the last state it sent"));
        assert!(!line("working", false).contains("can’t reach"));
    }

    // The CPU and memory cards: a number only while awake with a current sample.
    #[test]
    fn meter_lines_for_awake_idle_asleep_and_unknown() {
        let words = |name: &str, stale: bool| {
            let known = known(name);
            (meter_words(cc::cpu_meter(&known.computer, stale)).0, meter_words(cc::memory_meter(&known.computer, stale)).0)
        };
        assert_eq!(words("working", false), ("34%".to_string(), "41%".to_string()));
        assert_eq!(words("idle", false), ("Idle".to_string(), "Idle".to_string()));
        assert_eq!(words("asleep", false), ("Asleep".to_string(), "Asleep".to_string()));
        // Cloud out of reach: the last state is shown, but no number.
        assert_eq!(words("working", true), ("—".to_string(), "—".to_string()));
        assert_eq!(words("payment", false).0, "—");
        assert_eq!(meter_words(cc::Meter::Idle).1, "No bot is working, so nothing is measured");
        assert!(["setup", "ready", "asleep", "idle", "payment", "kept"].iter().all(|name| !words(name, false).0.contains('%')), "no made-up 0%");
    }

    #[test]
    fn regions_read_as_cities() {
        assert_eq!(region_name("nrt"), "Tokyo");
        assert_eq!(region_name("xyz"), "XYZ");
    }

    // A8: no file paths and the right words in what the Cloud computer says.
    #[test]
    fn copy_has_no_paths_and_says_bots() {
        let words: Vec<String> = [
            "cloud.computers_line",
            "cloud.cancel_stops",
            "cloud.need_cap_line",
            "cloud.need_payment_line",
            "cloud.keys_line",
            "cloud.snapshots",
            "cloud.cant_reach_line",
        ]
        .iter()
        .map(|key| t!(*key).into_owned())
        .collect();
        for text in &words {
            assert!(!text.contains('/') && !text.contains('~'), "{text}");
            assert!(!text.to_lowercase().contains("worker") && !text.contains("GOD"), "{text}");
        }
    }
}

/// Reads and actions that land after the sign-in changed, on the real Shell.
#[cfg(test)]
mod session_tests {
    use super::*;
    use crate::cloud_computer::Fixture;
    use gpui::{Entity, TestAppContext, VisualTestContext};

    /// A Cloud that answers each read and action with the same thing.
    struct Says {
        read: fn() -> Result<Option<Known>, SourceError>,
        act: fn() -> Result<Done, SourceError>,
    }

    impl CloudComputerSource for Says {
        fn read(&self) -> Result<Option<Known>, SourceError> {
            (self.read)()
        }

        fn act(&self, _: &Act) -> Result<Done, SourceError> {
            (self.act)()
        }
    }

    fn taken_back() -> Result<Option<Known>, SourceError> {
        Err(SourceError::Refused { code: "unauthorized".into(), message: "Sign in again to continue.".into() })
    }

    fn asleep() -> Result<Option<Known>, SourceError> {
        Fixture::named("asleep").unwrap().read()
    }

    fn none() -> Result<Option<Known>, SourceError> {
        Ok(None)
    }

    fn refused() -> Result<Done, SourceError> {
        Err(SourceError::Refused { code: "nope".into(), message: "No.".into() })
    }

    fn says(read: fn() -> Result<Option<Known>, SourceError>) -> Arc<dyn CloudComputerSource> {
        Arc::new(Says { read, act: refused })
    }

    fn open(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Shell>, &mut VisualTestContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        std::fs::create_dir_all(&root).unwrap();
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        cx.run_until_parked();
        (dir, shell, cx)
    }

    fn signed_in_as(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<String> {
        shell.read_with(cx, |shell, _| match &shell.cloud.account {
            CloudAccount::SignedIn(email) => email.clone(),
            _ => None,
        })
    }

    #[gpui::test]
    fn a_stale_taken_back_read_never_signs_out_the_next_account(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = open(cx);
        shell.update(cx, |shell, cx| {
            shell.begin_cloud_session_with(says(taken_back), "lfx_old".into(), Some("old@kitsune.studio".into()), cx);
            // The old session's read is out; a new account signs in before it lands.
            shell.refresh_cloud(cx);
            shell.begin_cloud_session_with(says(none), "lfx_new".into(), Some("new@kitsune.studio".into()), cx);
        });
        cx.run_until_parked();
        assert_eq!(signed_in_as(&shell, cx).as_deref(), Some("new@kitsune.studio"));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.cloud.token.as_deref(), Some("lfx_new"));
            assert_eq!(shell.cloud.reading, Reading::NoComputer, "the new account's read, not the old one's");
        });
    }

    #[gpui::test]
    fn a_read_or_action_landing_after_sign_out_changes_nothing(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = open(cx);
        shell.update(cx, |shell, cx| {
            shell.begin_cloud_session_with(says(asleep), "lfx_old".into(), Some("old@kitsune.studio".into()), cx);
            shell.refresh_cloud(cx);
            shell.cloud_act(Act::KeepPro, cx);
            shell.forget_cloud_sign_in(cx);
        });
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert!(matches!(shell.cloud.account, CloudAccount::SignedOut));
            assert_eq!(shell.cloud.reading, Reading::SignedOut, "the old computer isn't shown");
            assert!(shell.cloud.source.is_none() && shell.cloud.token.is_none());
            assert!(!shell.cloud.busy && shell.cloud.error.is_none(), "the old action's refusal is dropped");
            assert!(shell.cloud.read_at.get().is_none() && !shell.cloud.reading_now.get());
        });
    }

    #[gpui::test]
    fn a_sign_out_that_did_not_finish_stays_signed_in_and_says_so(cx: &mut TestAppContext) {
        let (_dir, shell, cx) = open(cx);
        shell.update(cx, |shell, cx| {
            shell.begin_cloud_session_with(says(none), "lfx_t".into(), Some("alex@kitsune.studio".into()), cx);
            shell.cloud.busy = true;
            shell.finish_cloud_sign_out(Err(crate::cloud_account::SignOutFailed), cx);
        });
        cx.run_until_parked();
        assert_eq!(signed_in_as(&shell, cx).as_deref(), Some("alex@kitsune.studio"));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.cloud.token.as_deref(), Some("lfx_t"), "kept, to try again");
            assert!(!shell.cloud.busy);
            assert_eq!(shell.cloud.error.as_deref(), Some(t!("cloud_auth.sign_out_failed").as_ref()));
        });
    }
}
