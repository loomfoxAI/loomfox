//! A company's Storefront in Companies mode, and Market mode. Loomfox Market isn't open, so both
//! are the Market waitlist: an email box and Join. Market mode is the waitlist page itself (what
//! the Market will hold, the form, then "You're on the list"); Storefront is what selling will
//! bring, over its cards drawn faded and empty (there are no packages, orders or releases yet).
//! Selling has no paid tier (the app is free; only Cloud is paid). Join sends the email to the
//! waitlist service (see `loomfox_core::waitlist`), which answers only ok or an error (no place in
//! line), and the globe remembers it joined.

use std::path::PathBuf;

use gpui::{AnyElement, Context, Entity, FontWeight, Subscription, div, prelude::*, px};
use loomfox_core::waitlist::{self, Joined};

use crate::data::CompanyView;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{error_line, page_scroll, probed_wide};
use crate::shell::Shell;
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, CIRCLE_CHECK, PLUS, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::Dialog;
use crate::ui::input::{InputEvent, TextInput};

/// Storefront's waitlist form.
pub(in crate::shell) struct StorefrontUi {
    email: Entity<TextInput>,
    /// Join is on its way to the waitlist service.
    joining: bool,
    error: Option<String>,
    /// The error is a failed send, so Retry is offered.
    failed: bool,
    /// The email that joined, shown on the joined card until the app quits (the globe keeps
    /// only that it joined, never the email).
    sent_to: Option<String>,
    /// How selling works is open.
    how: bool,
    /// Return in the email box presses Join.
    _submit: Subscription,
}

impl StorefrontUi {
    pub(in crate::shell) fn new(cx: &mut Context<Shell>) -> Self {
        let (email, _submit) = email_input(cx);
        Self { email, joining: false, error: None, failed: false, sent_to: None, how: false, _submit }
    }
}

fn email_input(cx: &mut Context<Shell>) -> (Entity<TextInput>, Subscription) {
    let email = cx.new(|cx| TextInput::new(cx).placeholder("you@example.com"));
    let submit = cx.subscribe(&email, |this, _, event: &InputEvent, cx| {
        if let InputEvent::Submit(_) = event {
            this.join_waitlist(cx);
        }
    });
    (email, submit)
}

/// What selling will bring, as the waitlist card lists it.
/// What the Market will hold, as the waitlist page lists it.
const INSIDE: [(&str, &str); 4] = [
    ("Buy credit", "Pay a company by usage; its bots work in your own private copy."),
    ("Order packages", "One-time jobs with a fixed scope and price."),
    ("Publish yours", "Let others hire your company."),
    ("Trade", "Order book and charts for company credit."),
];

const SELLING: [(&str, &str); 5] = [
    ("One-time packages", "with a fixed price, paid once"),
    ("Usage services", "that buyers pay for with credit"),
    ("Orders inbox", "to review work before it's delivered"),
    ("Versioned releases", "so buyers update when you publish"),
    ("A company page", "with 30-day revenue and customers on Explore"),
];

/// The line under You're on the waitlist.
pub(in crate::shell) fn joined_line(joined: &Joined) -> String {
    let date = joined.joined.get(..10).unwrap_or(&joined.joined);
    if joined.sent {
        format!("Joined {date}. You'll get an email when Market opens.")
    } else {
        format!("Joined {date} on this Mac only. No email was sent.")
    }
}

impl Shell {
    pub(in crate::shell) fn storefront_page(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        self.storefront(Some(&company.name), company.waitlist.as_ref(), theme, cx)
    }

    /// Market mode: the Market waitlist, for the globe a join is remembered in.
    pub(in crate::shell) fn market_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let joined = self.waitlist_globe().and_then(|globe| waitlist::joined(&globe));
        let card = || div().flex().flex_col().rounded(px(12.0)).border_1().border_color(theme.border).bg(theme.card);

        let form = match &joined {
            Some(joined) => card()
                .gap(px(14.0))
                .p(px(20.0))
                .border_color(gpui::rgb(0x6a4430))
                .bg(gpui::rgb(0x1a1510))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(CHECK).size(px(18.0)).text_color(brand::success()))
                        .child(div().flex_none().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child("You're on the list"))
                        .child(div().flex_1())
                        .children(self.sf.sent_to.clone().map(|email| {
                            div().min_w_0().truncate().text_sm().text_color(theme.muted_foreground).child(email)
                        })),
                )
                .child(div().text_sm().text_color(theme.muted_foreground).child(if joined.sent {
                    "We'll email you when your wave opens. Nothing to do until then.".to_string()
                } else {
                    joined_line(joined)
                })),
            None => card()
                .gap(px(14.0))
                .p(px(20.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child("Email for your invite"))
                        .child(probed_wide("sf-email", self.sf.email.clone())),
                )
                .children(self.sf.error.clone().map(|error| {
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(div().flex_1().min_w_0().child(error_line(error, theme)))
                        .when(self.sf.failed && !self.sf.joining, |row| {
                            row.child(probed(
                                "sf-retry",
                                Button::new("sf-retry", "Retry")
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Sm)
                                    .on_click(cx.listener(|this, _, _, cx| this.join_waitlist(cx))),
                            ))
                        })
                }))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x_4()
                        .gap_y_2()
                        .child(probed(
                            "sf-join",
                            Button::new("sf-join", if self.sf.joining { "Joining…" } else { "Join the waitlist" })
                                .disabled(self.sf.joining)
                                .on_click(cx.listener(|this, _, _, cx| this.join_waitlist(cx))),
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Only your email is sent, and only when you press Join."),
                        ),
                ),
        };

        // The hero: headline, the one-paragraph intro, then the form or the joined card.
        let hero = div()
            .flex_grow(11.0)
            .flex_basis(px(520.0))
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(22.0))
            .child(
                div()
                    .text_size(px(40.0))
                    .line_height(px(44.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(gpui::rgb(0xfff5df))
                    .child("The Market opens soon."),
            )
            .child(div().text_size(px(16.0)).line_height(px(25.0)).text_color(theme.muted_foreground).child(
                "Buy credit from the companies people use most, order one-time packages, and publish your own \
                 company for others to hire. We're letting people in a wave at a time.",
            ))
            .child(probed_wide("sf-form", form));

        // What's inside, two by two.
        let tile = |(title, line): &(&'static str, &'static str)| {
            card()
                .flex_1()
                .min_w_0()
                .gap_1()
                .p(px(14.0))
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(*title))
                .child(div().text_xs().line_height(px(18.0)).text_color(theme.muted_foreground).child(*line))
        };
        let inside = div()
            .flex_grow(9.0)
            .flex_basis(px(420.0))
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .children(INSIDE.chunks(2).map(|pair| div().flex().gap(px(10.0)).children(pair.iter().map(tile))));

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(page_scroll(
                "market-scroll",
                div().w_full().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(1120.0))
                        .pt(px(32.0))
                        .pb(px(16.0))
                        .flex()
                        .flex_wrap()
                        .items_start()
                        .gap(px(48.0))
                        .child(hero)
                        .child(inside),
                ),
            ))
            .into_any_element()
    }

    /// The globe a join is remembered in: the open company's, else the active one.
    fn waitlist_globe(&self) -> Option<PathBuf> {
        self.current_company().map(|company| company.globe.clone()).or_else(|| self.active_globe().map(|globe| globe.path.clone()))
    }

    fn storefront(&self, company: Option<&str>, joined: Option<&Joined>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let locked = |id: &'static str, label: &'static str| {
            Button::new(id, label).variant(ButtonVariant::Outline).size(ButtonSize::Sm).rounded_full().disabled(true)
        };
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Storefront"))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(match company {
                        Some(name) => format!("Sell {name} on Loomfox Market"),
                        None => "Sell on Loomfox Market".into(),
                    }),
            )
            .child(div().flex_1())
            .child(locked("sf-publish", "Publish"))
            .child(locked("sf-new", "New package").leading(icon(PLUS).size(px(14.0)).text_color(theme.foreground)));

        let ghost = |title: &'static str, h: f32| {
            div()
                .h(px(h))
                .p_4()
                .rounded_xl()
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title)
        };
        let behind = div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .opacity(0.3)
            .flex()
            .flex_col()
            .gap_4()
            .child(div().flex().gap_4().child(ghost("One-time packages", 190.0).flex_1()).child(ghost("By usage", 190.0).flex_1()))
            .child(ghost("Orders", 220.0))
            .child(ghost("Releases", 80.0));

        let checks = SELLING.iter().map(|(lead, rest)| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .child(icon(CHECK).size(px(14.0)).text_color(brand::apricot()))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .gap_1()
                        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(*lead))
                        .child(div().min_w_0().truncate().text_color(theme.muted_foreground).child(*rest)),
                )
        });
        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_2xl().font_weight(FontWeight::SEMIBOLD).child(match company {
                Some(name) => format!("Open a storefront for {name}"),
                None => "Open a storefront for your company".into(),
            }))
            .child(div().text_sm().text_color(theme.muted_foreground).child(
                "Let other people hire your company. Each buyer gets a private copy that runs with their own accounts; \
                 you keep your projects, keys and money.",
            ))
            .child(div().flex().flex_col().gap_2().children(checks));

        let how = div().flex().justify_center().child(probed(
            "sf-how",
            Button::new("sf-how", "How selling works").variant(ButtonVariant::Link).size(ButtonSize::Xs).on_click(cx.listener(|this, _, _, cx| {
                this.sf.how = true;
                cx.notify();
            })),
        ));
        let join = match joined {
            Some(joined) => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(CIRCLE_CHECK).size(px(20.0)).text_color(brand::success()))
                        .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("You're on the waitlist")),
                )
                .child(div().text_sm().text_color(theme.muted_foreground).child(joined_line(joined))),
            None => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Join the waitlist"))
                .child(div().text_xs().text_color(theme.muted_foreground).child(
                    "Selling opens with Loomfox Market, which isn't open yet. Leave your email to hear when it does.",
                ))
                .child(probed("sf-email", self.sf.email.clone()))
                .children(self.sf.error.clone().map(|error| error_line(error, theme)))
                .child(probed(
                    "sf-join",
                    Button::new("sf-join", if self.sf.joining { "Joining…" } else { "Join the waitlist" })
                        .full_width()
                        .rounded_full()
                        .disabled(self.sf.joining)
                        .on_click(cx.listener(|this, _, _, cx| this.join_waitlist(cx))),
                )),
        };
        let right = div()
            .w(px(300.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .child(join)
            .child(how)
            .child(div().h(px(1.0)).bg(theme.border))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Your company keeps working as it does now.")
                    .when(joined.is_none(), |this| this.child("Only your email is sent, and only when you press Join."))
                    .child("Nothing is published or charged until Market opens."),
            );
        // Low enough that the first row of faded titles shows whole above it.
        let paywall = div()
            .mt(px(56.0))
            .mx_auto()
            .w_full()
            .max_w(px(900.0))
            .flex()
            .gap_6()
            .p_6()
            .rounded_xl()
            .border_1()
            .border_color(brand::apricot().opacity(0.35))
            .bg(gpui::rgb(0x1d1814))
            .shadow_lg()
            .child(left)
            .child(div().w(px(1.0)).bg(theme.border))
            .child(right);

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(page_scroll(
                "storefront-scroll",
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .max_w(px(1120.0))
                    .child(header)
                    .child(div().relative().min_h(px(560.0)).child(behind).child(probed("sf-paywall", paywall))),
            ))
            .child(self.how_selling_works(theme, cx))
            .into_any_element()
    }

    /// Join: checks the email, sends it when the waitlist service is set up, and remembers the
    /// join in the globe. A failed send isn't remembered, so Join can be tried again.
    fn join_waitlist(&mut self, cx: &mut Context<Self>) {
        if self.sf.joining {
            return;
        }
        self.sf.failed = false;
        let Some(globe) = self.waitlist_globe() else {
            self.sf.error = Some("Add a globe first, then join from it.".into());
            cx.notify();
            return;
        };
        let Some(email) = waitlist::email(&self.sf.email.read(cx).text()) else {
            self.sf.error = Some("Enter a valid email address.".into());
            cx.notify();
            return;
        };
        let base = match waitlist::base_url() {
            Ok(Some(base)) => base,
            Ok(None) => {
                self.sf.error = None;
                self.sf.sent_to = Some(email);
                self.waitlist_joined(globe, false, cx);
                return;
            }
            Err(error) => {
                self.sf.error = Some(error);
                cx.notify();
                return;
            }
        };
        self.sf.error = None;
        self.sf.joining = true;
        cx.notify();
        let task = {
            let email = email.clone();
            cx.background_executor().spawn(async move { waitlist::send(&base, &email) })
        };
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.sf.joining = false;
                match result {
                    Ok(()) => {
                        this.sf.sent_to = Some(email);
                        this.waitlist_joined(globe, true, cx);
                    }
                    Err(error) => {
                        this.sf.error = Some(error);
                        this.sf.failed = true;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn waitlist_joined(&mut self, globe: PathBuf, sent: bool, cx: &mut Context<Self>) {
        match waitlist::remember(&globe, sent) {
            Ok(_) => {
                (self.sf.email, self.sf._submit) = email_input(cx);
                self.reload(cx);
            }
            Err(error) => self.sf.error = Some(error),
        }
        cx.notify();
    }

    fn how_selling_works(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let steps = [
            "Add packages: a fixed price paid once, or a usage service that runs one of your workflows.",
            "Publish a release. It copies your workflows, bots, skills and company memories; projects, sessions, finance and keys stay with you.",
            "Each buyer gets a private copy that runs with their own accounts.",
            "Orders come to your inbox. Work on a one-time package waits for your sign-off before it's delivered.",
        ];
        Dialog::new("sf-how-dialog", self.sf.how)
            .width(px(480.0))
            .title("How selling works")
            .description("Market isn't open yet. This is how selling will work when it opens.")
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.sf.how = false;
                    cx.notify();
                }
            }))
            .child(div().w_full().flex().flex_col().gap_2().text_sm().children(steps.iter().enumerate().map(|(ix, step)| {
                div()
                    .flex()
                    .gap_2()
                    .child(div().w(px(16.0)).flex_none().text_color(theme.muted_foreground).child(format!("{}.", ix + 1)))
                    .child(div().flex_1().min_w_0().child(*step))
            })))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_paywall_says_whether_the_email_went_out() {
        let sent = Joined { joined: "2026-12-11T04:00:00Z".into(), sent: true };
        assert_eq!(joined_line(&sent), "Joined 2026-12-11. You'll get an email when Market opens.");
        let local = Joined { sent: false, ..sent };
        assert_eq!(joined_line(&local), "Joined 2026-12-11 on this Mac only. No email was sent.");
    }
}
