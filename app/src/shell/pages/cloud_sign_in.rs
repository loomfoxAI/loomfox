//! Signing in to Loomfox Cloud from Settings › Computers & phones: a dialog with two steps
//! (email, then the 6-character code from the email), the signed-in line with Sign out, and
//! what happens when a sign-in is taken back. The token goes to the Keychain only
//! ([`crate::cloud_account`]).

use std::time::{Duration, Instant};

use gpui::{AnyElement, AppContext, Context, Entity, Focusable, FontWeight, InteractiveElement, StatefulInteractiveElement, IntoElement, ParentElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px};
use loomfox_core::cloud_account::{self as ca, SignInError};

use crate::shell::Shell;
use crate::shell::pages::cloud_computer::CloudAccount;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{CLOUD, TRIANGLE_ALERT, X, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::{Modal, ModalTransition};
use crate::ui::input::{InputEvent, TextInput};

/// How long "Send a new code" waits after a code is sent.
const RESEND_AFTER: Duration = Duration::from_secs(45);

/// Which step of signing in is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Step {
    Email,
    Code,
}

/// The sign-in dialog while it is open.
pub(in crate::shell) struct SignInFlow {
    pub step: Step,
    email_input: Entity<TextInput>,
    code_input: Entity<TextInput>,
    /// The address the code went to.
    pub email: String,
    /// How long codes work, as Cloud said.
    expires_in: u64,
    pub error: Option<SignInError>,
    pub busy: bool,
    /// Typing changes nothing (a screenshot run's set-up screen).
    hold: bool,
    /// When "Send a new code" works again.
    resend_at: Option<Instant>,
    _subscriptions: [Subscription; 2],
}

/// What a refusal says to the person. Every case has its own words.
pub(in crate::shell) fn sign_in_words(error: &SignInError, expires_in: u64) -> String {
    match error {
        SignInError::TooManyCodes => t!("cloud_auth.too_many_codes").into_owned(),
        SignInError::RateLimited => t!("cloud_auth.rate_limited").into_owned(),
        SignInError::InvalidEmail => t!("cloud_auth.invalid_email").into_owned(),
        SignInError::EmailUnavailable => t!("cloud_auth.email_unavailable").into_owned(),
        SignInError::EmailFailed => t!("cloud_auth.email_failed").into_owned(),
        SignInError::CodeWrong => t!("cloud_auth.code_wrong").into_owned(),
        SignInError::CodeExpired => t!("cloud_auth.code_expired", minutes = expires_in.div_ceil(60).max(1)).into_owned(),
        SignInError::CodeDead => t!("cloud_auth.code_dead").into_owned(),
        SignInError::SignedOut => t!("cloud_auth.signed_out").into_owned(),
        SignInError::Unreachable => t!("cloud_auth.unreachable").into_owned(),
        SignInError::Other(message) => loomfox_core::visible::escaped(message),
    }
}

impl Shell {
    /// Opens the sign-in dialog at its first step, the email field focused.
    pub(in crate::shell) fn open_cloud_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email_input = cx.new(|cx| TextInput::new(cx).placeholder("you@company.com"));
        let code_input = cx.new(|cx| TextInput::new(cx).centered());
        let on_email = cx.subscribe_in(&email_input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::Submit(_) = event {
                this.send_cloud_code(window, cx);
            }
        });
        let on_code = cx.subscribe_in(&code_input, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::Change(_) if this.cloud.sign_in.as_ref().is_some_and(|flow| flow.hold) => {},
            InputEvent::Change(text) => {
                // Typed or pasted any way ("k7m-2qx"), it reads as the code; the sixth character
                // signs in.
                let code = ca::normalize_code(text);
                if code != text.as_ref() {
                    input.update(cx, |input, cx| input.set_text(code.clone(), window, cx));
                    return;
                }
                if let Some(flow) = this.cloud.sign_in.as_mut()
                    && !flow.error.as_ref().is_some_and(SignInError::needs_new_code)
                {
                    flow.error = None;
                }
                if code.len() == ca::CODE_LEN {
                    this.verify_cloud_code(window, cx);
                }
                cx.notify();
            },
            InputEvent::Submit(_) => this.verify_cloud_code(window, cx),
        });
        email_input.update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
        self.cloud.sign_in = Some(SignInFlow {
            step: Step::Email,
            email_input,
            code_input,
            email: String::new(),
            expires_in: 600,
            error: None,
            busy: false,
            hold: false,
            resend_at: None,
            _subscriptions: [on_email, on_code],
        });
        cx.notify();
    }

    fn close_cloud_sign_in(&mut self, cx: &mut Context<Self>) {
        self.cloud.sign_in = None;
        cx.notify();
    }

    /// Step 1: emails a code, then shows the code step.
    fn send_cloud_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = self.cloud.sign_in.as_mut() else { return };
        if flow.busy {
            return;
        }
        let email = match flow.step {
            Step::Email => flow.email_input.read(cx).text().trim().to_string(),
            Step::Code => flow.email.clone(),
        };
        if email.is_empty() || !email.contains('@') {
            flow.error = Some(SignInError::InvalidEmail);
            cx.notify();
            return;
        }
        flow.busy = true;
        flow.error = None;
        cx.notify();
        let client = crate::cloud_account::client(&self.cloud.base);
        cx.spawn_in(window, async move |this, cx| {
            let address = email.clone();
            let started = cx.background_executor().spawn(async move { client.start(&address) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(flow) = this.cloud.sign_in.as_mut() else { return };
                flow.busy = false;
                match started {
                    Ok(started) => {
                        flow.step = Step::Code;
                        flow.email = email;
                        flow.expires_in = started.expires_in;
                        flow.resend_at = Some(Instant::now() + RESEND_AFTER);
                        flow.code_input.update(cx, |input, cx| {
                            input.set_text("", window, cx);
                            input.focus_handle(cx).focus(window, cx);
                        });
                        this.tick_cloud_resend(window, cx);
                    },
                    Err(error) => flow.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Redraws once a second while "Send a new code" counts down.
    fn tick_cloud_resend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let waiting = this.update(cx, |this, cx| {
                    cx.notify();
                    this.cloud.sign_in.as_ref().and_then(|flow| flow.resend_at).is_some_and(|at| at > Instant::now())
                });
                if !matches!(waiting, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Step 2: the code signs this Mac in. The token goes to the Keychain; if it can't, this
    /// Mac stays signed out and says why.
    fn verify_cloud_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = self.cloud.sign_in.as_mut() else { return };
        let code = ca::normalize_code(&flow.code_input.read(cx).text());
        if flow.busy || code.len() != ca::CODE_LEN || flow.error.as_ref().is_some_and(SignInError::needs_new_code) {
            return;
        }
        flow.busy = true;
        flow.error = None;
        cx.notify();
        let email = flow.email.clone();
        let base = self.cloud.base.clone();
        let store = self.cloud.store.clone();
        let client = crate::cloud_account::client(&base);
        let name = loomfox_bridge::pairing::computer_name();
        cx.spawn_in(window, async move |this, cx| {
            let signed = cx
                .background_executor()
                .spawn(async move {
                    let signed = client.verify(&email, &code, &name)?;
                    store.set(&base, &signed.token).map_err(SignInError::Other)?;
                    Ok::<_, SignInError>((signed.account.email, signed.token))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                match signed {
                    Ok((email, token)) => {
                        this.cloud.sign_in = None;
                        this.begin_cloud_session(token, Some(email), cx);
                    },
                    Err(error) => {
                        if let Some(flow) = this.cloud.sign_in.as_mut() {
                            flow.busy = false;
                            flow.error = Some(error);
                            flow.code_input.update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
                        }
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Use a different email": back to step 1, the address kept to edit.
    fn cloud_sign_in_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = self.cloud.sign_in.as_mut() else { return };
        flow.step = Step::Email;
        flow.error = None;
        flow.busy = false;
        flow.email_input.update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
        cx.notify();
    }

    /// Sign out: Cloud ends this device's sign-in, then the token leaves the Keychain. If
    /// either can't be done this Mac stays signed in and says so, to try again.
    pub(in crate::shell) fn cloud_sign_out(&mut self, cx: &mut Context<Self>) {
        if self.cloud.busy {
            return;
        }
        self.cloud.busy = true;
        self.cloud.error = None;
        let store = self.cloud.store.clone();
        let client = crate::cloud_account::client(&self.cloud.base);
        let held = self.cloud.token.clone();
        let session = self.cloud.session;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { client.sign_out_fully(store.as_ref(), held.as_deref()) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.cloud.session != session {
                    return;
                }
                this.finish_cloud_sign_out(done, cx);
            });
        })
        .detach();
    }

    /// What Sign out leaves: signed out, or still signed in with why.
    pub(in crate::shell) fn finish_cloud_sign_out(&mut self, done: Result<(), crate::cloud_account::SignOutFailed>, cx: &mut Context<Self>) {
        match done {
            Ok(()) => self.forget_cloud_sign_in(cx),
            Err(_) => {
                self.cloud.busy = false;
                self.cloud.error = Some(t!("cloud_auth.sign_out_failed").into_owned());
                cx.notify();
            },
        }
    }

    /// This Mac is signed out: nothing is read any more, and what was reading or asking under
    /// the last sign-in is dropped when it lands. Called after a full Sign out, and when Cloud
    /// says the token was taken back.
    pub(in crate::shell) fn forget_cloud_sign_in(&mut self, cx: &mut Context<Self>) {
        // A token Cloud took back can't sign in again, so a Keychain that won't remove it
        // changes nothing; after Sign out it is already removed.
        let _ = self.cloud.store.delete(&self.cloud.base);
        self.new_cloud_session();
        self.cloud.source = None;
        self.cloud.token = None;
        self.cloud.account = CloudAccount::SignedOut;
        cx.notify();
    }

    /// Signed out: Loomfox Cloud's row, with Sign in.
    pub(in crate::shell) fn cloud_sign_in_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        probed(
            "cloud-sign-in-row",
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(14.0))
                .px_4()
                .py(px(13.0))
                .child(cloud_tile(theme))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t!("cloud.name").to_string()))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(t!("cloud_auth.row_line").to_string())),
                )
                .child(probed(
                    "cloud-sign-in",
                    Button::new("cloud-sign-in", t!("cloud_auth.sign_in").to_string())
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|this, _, window, cx| this.open_cloud_sign_in(window, cx))),
                )),
        )
    }

    /// Signed in: whose account, Sign out, and (with no Cloud computer) that one line.
    pub(in crate::shell) fn cloud_account_line(&self, email: Option<&str>, none: Option<String>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let who = match email {
            Some(email) => t!("cloud_auth.signed_in_as", email = loomfox_core::visible::escaped(email)).into_owned(),
            None => t!("cloud_auth.signed_in").into_owned(),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(none.map(|line| div().text_sm().child(line)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(who)
                    .child("·")
                    .child(probed(
                        "cloud-sign-out",
                        div()
                            .id("cloud-sign-out")
                            .cursor_pointer()
                            .text_color(theme.foreground)
                            .hover(|style| style.underline())
                            .child(t!("cloud_auth.sign_out").to_string())
                            .on_click(cx.listener(|this, _, _, cx| this.cloud_sign_out(cx))),
                    )),
            )
            .into_any_element()
    }

    /// The sign-in dialog: its header, the step's words and field, the error and the buttons.
    pub(in crate::shell) fn cloud_sign_in_dialog(&self, flow: &SignInFlow, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(icon(CLOUD).size(px(20.0)).text_color(brand::review()))
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("cloud.name").to_string()))
            .child(div().flex_1())
            .child(probed(
                "cloud-sign-in-close",
                Button::new("cloud-sign-in-close", "")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Sm)
                    .icon_only()
                    .leading(icon(X).size(px(14.0)).text_color(theme.muted_foreground))
                    .on_click(cx.listener(|this, _, _, cx| this.close_cloud_sign_in(cx))),
            ));
        let words = |title: String, line: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_sm().line_height(px(21.0)).text_color(theme.foreground.opacity(0.8)).child(line))
        };
        let error = flow.error.as_ref().map(|error| {
            div()
                .flex()
                .items_start()
                .gap_2()
                .text_sm()
                .text_color(theme.destructive)
                .child(div().pt(px(2.0)).child(icon(TRIANGLE_ALERT).size(px(15.0)).text_color(theme.destructive)))
                .child(div().flex_1().min_w_0().child(sign_in_words(error, flow.expires_in)))
        });
        let big = |id: &'static str, label: String, disabled: bool| Button::new(id, label).variant(ButtonVariant::Default).full_width().height(px(44.0)).disabled(disabled);
        let body = match flow.step {
            Step::Email => div()
                .flex()
                .flex_col()
                .gap(px(18.0))
                .child(words(t!("cloud_auth.title").into_owned(), t!("cloud_auth.line").to_string().into_any_element()))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(t!("cloud_auth.email").to_string()))
                        .child(div().h(px(44.0)).child(flow.email_input.clone())),
                )
                .children(error)
                .child(probed(
                    "cloud-send-code",
                    big("cloud-send-code", t!("cloud_auth.send_code").into_owned(), flow.busy).on_click(cx.listener(|this, _, window, cx| this.send_cloud_code(window, cx))),
                ))
                .child(div().text_sm().text_color(theme.muted_foreground).child(t!("cloud_auth.changes_nothing").to_string())),
            Step::Code => {
                let code = ca::normalize_code(&flow.code_input.read(cx).text());
                let bad = flow.error.as_ref().is_some_and(|error| matches!(error, SignInError::CodeWrong | SignInError::CodeExpired | SignInError::CodeDead));
                let dead = flow.error.as_ref().is_some_and(SignInError::needs_new_code);
                // The address stands out in the sentence.
                let email = loomfox_core::visible::escaped(&flow.email);
                let text = t!("cloud_auth.code_line", email = email).into_owned();
                let at = text.find(&email).unwrap_or(0);
                let bold = gpui::HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), color: Some(theme.foreground), ..Default::default() };
                let line = gpui::StyledText::new(text).with_highlights(vec![(at..at + email.len(), bold)]).into_any_element();
                let boxes = (0..ca::CODE_LEN).map(|ix| {
                    let ch = code.chars().nth(ix).map(String::from).unwrap_or_default();
                    let current = !bad && ix == code.len().min(ca::CODE_LEN - 1) && !flow.busy;
                    let border = if bad {
                        theme.destructive
                    } else if current {
                        brand::review()
                    } else {
                        theme.border
                    };
                    div()
                        .w(px(52.0))
                        .h(px(62.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(border)
                        .when(current, |cell| cell.shadow(vec![gpui::BoxShadow { color: brand::review().opacity(0.18), offset: gpui::point(px(0.0), px(0.0)), blur_radius: px(0.0), spread_radius: px(3.0), inset: false }]))
                        .bg(theme.background)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(26.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if bad { theme.destructive } else { theme.foreground })
                        .child(ch)
                        .into_any_element()
                });
                let mut row: Vec<AnyElement> = boxes.collect();
                row.insert(3, div().px(px(2.0)).text_size(px(24.0)).text_color(theme.muted_foreground).child("-").into_any_element());
                // One field takes the typing (paste, IME, Enter); the boxes show what it holds.
                let entry = div()
                    .relative()
                    .flex()
                    .justify_center()
                    .items_center()
                    .gap(px(8.0))
                    .children(row)
                    .child(div().absolute().inset_0().opacity(0.0).child(flow.code_input.clone()));
                let resend_in = flow.resend_at.and_then(|at| at.checked_duration_since(Instant::now())).filter(|left| !left.is_zero());
                let resend = div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(t!("cloud_auth.didnt_get").to_string())
                    .child(probed(
                        "cloud-resend",
                        div()
                            .id("cloud-resend")
                            .when(resend_in.is_none(), |link| link.cursor_pointer().text_color(theme.foreground).hover(|style| style.underline()))
                            .child(t!("cloud_auth.resend").to_string())
                            .when(resend_in.is_none(), |link| link.on_click(cx.listener(|this, _, window, cx| this.send_cloud_code(window, cx)))),
                    ))
                    .children(resend_in.map(|left| {
                        let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
                        t!("cloud_auth.resend_in", time = format!("{}:{:02}", secs / 60, secs % 60)).into_owned()
                    }));
                let main = if dead {
                    probed(
                        "cloud-new-code",
                        big("cloud-new-code", t!("cloud_auth.resend").into_owned(), flow.busy || resend_in.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.send_cloud_code(window, cx))),
                    )
                } else {
                    let label = if flow.error == Some(SignInError::CodeWrong) { t!("cloud_auth.try_again") } else { t!("cloud_auth.sign_in") };
                    probed(
                        "cloud-verify",
                        big("cloud-verify", label.into_owned(), flow.busy || code.len() != ca::CODE_LEN)
                            .on_click(cx.listener(|this, _, window, cx| this.verify_cloud_code(window, cx))),
                    )
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    .child(words(t!("cloud_auth.check_email").into_owned(), line))
                    .child(entry)
                    .children(error)
                    .child(main)
                    .when(!dead, |body| {
                        body.child(
                            div()
                                .w_full()
                                .flex()
                                .flex_wrap()
                                .justify_between()
                                .gap_x_4()
                                .gap_y_1()
                                .text_size(px(13.0))
                                .text_color(theme.muted_foreground)
                                .child(resend)
                                .child(probed(
                                    "cloud-other-email",
                                    div()
                                        .id("cloud-other-email")
                                        .cursor_pointer()
                                        .hover(|style| style.underline())
                                        .child(t!("cloud_auth.other_email").to_string())
                                        .on_click(cx.listener(|this, _, window, cx| this.cloud_sign_in_back(window, cx))),
                                )),
                        )
                    })
            },
        };
        let panel = div()
            .w(px(440.0))
            .flex()
            .flex_col()
            .gap(px(18.0))
            .p(px(28.0))
            .rounded(px(14.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(header)
            .child(body);
        Modal::new("cloud-sign-in", true)
            .scrim_color(gpui::black().opacity(0.66))
            .transition(ModalTransition::DIALOG_NEW_YORK)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.close_cloud_sign_in(cx);
                }
            }))
            .panel(panel)
            .into_any_element()
    }

    /// For screenshot runs: the sign-in dialog at `part` ("signin", "code" or "wrong").
    #[cfg(feature = "screenshot")]
    pub(crate) fn show_cloud_sign_in_screenshot(&mut self, part: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_cloud_sign_in(window, cx);
        let Some(flow) = self.cloud.sign_in.as_mut() else { return };
        let email = "alex@kitsune.studio";
        flow.email_input.update(cx, |input, cx| input.set_text(email, window, cx));
        if part != "signin" {
            flow.step = Step::Code;
            flow.email = email.into();
            flow.resend_at = Some(Instant::now() + Duration::from_secs(42));
            let (code, error) = if part == "wrong" { ("K7M2QX", Some(SignInError::CodeWrong)) } else { ("K7M2", None) };
            flow.error = error;
            flow.hold = true;
            flow.code_input.update(cx, |input, cx| input.set_text(code, window, cx));
        }
        cx.notify();
    }
}

/// The cloud in its tile, as each computer row has its icon.
fn cloud_tile(theme: &Theme) -> AnyElement {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_has_words_without_paths() {
        let all = [
            SignInError::TooManyCodes,
            SignInError::RateLimited,
            SignInError::InvalidEmail,
            SignInError::EmailUnavailable,
            SignInError::EmailFailed,
            SignInError::CodeWrong,
            SignInError::CodeExpired,
            SignInError::CodeDead,
            SignInError::SignedOut,
            SignInError::Unreachable,
            SignInError::Other("Said so.".into()),
        ];
        let mut seen = std::collections::HashSet::new();
        for error in &all {
            let words = sign_in_words(error, 600);
            assert!(!words.is_empty() && !words.contains("cloud_auth.") && !words.contains('/'), "{error:?}: {words}");
            assert!(seen.insert(words), "{error:?} shares its words");
        }
        assert!(sign_in_words(&SignInError::TooManyCodes, 600).contains("hour"));
        assert!(sign_in_words(&SignInError::CodeExpired, 600).contains("10 minutes"));
    }
}
