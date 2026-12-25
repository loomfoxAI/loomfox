//! After pairing: Needs you, and Settings over it. The canvas boards `mobile/v1-needs-*` and
//! `mobile/v1-settings`.

use gpui::{AnyElement, App, Context, Entity, EventEmitter, FontWeight, Render, Subscription, Window, div, prelude::*, px, rgb};

use crate::chats::ChatsPage;
use crate::icons::{self, icon};
use crate::ios::sheet::{Detent, Sheet};
use crate::ios::tab_bar::{Tab, TabBar};
use crate::ios::alert::{Alert, AlertRole};
use crate::ios::nav_stack::{NavPage, NavStack};
use crate::ios::switch::Switch;
use crate::needs::NeedsPage;
use crate::remote::{Hub, Reach};
use crate::style::{self, ATTENTION, BAD, CARD_EDGE, DONE, FAINT, LINK, PAGE, TEXT, color};
use crate::{alerts, keep};

/// A company's square: its initials, ringed in orange when it is the one shown.
fn company_tile(name: &str, size: f32, on: bool) -> gpui::Div {
    let initials: String = name.split_whitespace().filter_map(|word| word.chars().next()).take(2).collect::<String>().to_uppercase();
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size / 4.0))
        .bg(rgb(0x141416))
        .border(px(if on { 1.5 } else { 1.0 }))
        .border_color(rgb(if on { ATTENTION } else { 0x303032 }))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.375))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(initials)
}

/// The bar's company switch: the company shown, and a chevron.
fn company_button(name: &str) -> gpui::Stateful<gpui::Div> {
    div()
        .id("switch-company")
        .h(px(44.0))
        .max_w(px(260.0))
        .pl(px(10.0))
        .pr(px(12.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded_full()
        .bg(rgb(style::BUTTON))
        .cursor_pointer()
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(company_tile(name, 24.0, true))
        .child(div().min_w_0().truncate().child(crate::probe::noted(name).to_string()))
        .child(icon(icons::CHEVRON_DOWN).size(px(14.0)).text_color(rgb(style::MUTED)))
        .children(crate::probe::target(|| "switch-company"))
}

/// This phone signed out of every computer: back to pairing.
pub struct SignedOut;

/// The tabs, in the bar's order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tabbed {
    Needs,
    Chats,
    Tasks,
}

pub struct Home {
    hub: Entity<Hub>,
    needs: Entity<NavStack>,
    chats: Entity<NavStack>,
    tasks: Entity<NavStack>,
    tab: Tabbed,
    switching: bool,
    settings: bool,
    confirm_sign_out: bool,
    alerts_on: bool,
    needs_page: Entity<NeedsPage>,
    /// The push token each computer was last given (None: alerts off).
    told: std::collections::HashMap<String, Option<String>>,
    error: Option<String>,
    _observe: Vec<Subscription>,
}

impl EventEmitter<SignedOut> for Home {}

impl Home {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let hub = cx.new(Hub::new);
        let home = cx.entity().downgrade();
        let mut needs_page = None;
        let needs = cx.new(|cx| {
            let stack = cx.entity().downgrade();
            let page = cx.new(|cx| NeedsPage::new(hub.clone(), stack, cx));
            needs_page = Some(page.clone());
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
        let chats = Self::company_stack("Chats", hub.clone(), cx, |hub, stack, cx| cx.new(|cx| ChatsPage::new(hub, stack, cx)).into());
        let tasks = Self::company_stack("Tasks", hub.clone(), cx, |hub, stack, cx| cx.new(|cx| crate::tasks::TasksPage::new(hub, stack, cx)).into());
        // The tab bar hides while a page is pushed on the tab shown.
        let observe = vec![cx.observe(&hub, |_, _, cx| cx.notify()), cx.observe(&needs, |_, _, cx| cx.notify()), cx.observe(&chats, |_, _, cx| cx.notify()), cx.observe(&tasks, |_, _, cx| cx.notify())];
        #[cfg(target_os = "ios")]
        Self::listen_for_alerts(cx);
        let needs_page = needs_page.expect("made above");
        Self { hub, needs, needs_page, chats, tasks, tab: Tabbed::Needs, switching: false, settings: false, confirm_sign_out: false, alerts_on: keep::alerts_on(), error: None, told: Default::default(), _observe: observe }
    }

    /// Each second: opens what an alert you tapped is about, and gives each computer this
    /// phone's push token (or none, with alerts off) once it changes.
    #[cfg(target_os = "ios")]
    fn listen_for_alerts(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            // "Mira needs you" tapped before her need is fetched waits for it, up to 30 seconds.
            let mut waiting: Option<(String, u32)> = None;
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                if let Some(line) = crate::push::take_tapped() {
                    waiting = crate::push::who(&line).map(|who| (who.to_string(), 0));
                }
                let alive = this.update(cx, |home, cx| {
                    if let Some((who, tries)) = waiting.take()
                        && !home.open_alert(&who, tries == 0, cx)
                        && tries < 30
                    {
                        waiting = Some((who, tries + 1));
                    }
                    home.tell_computers(cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Shows Needs you with `who`'s newest open need, true once it is shown.
    #[cfg(target_os = "ios")]
    fn open_alert(&mut self, who: &str, first: bool, cx: &mut Context<Self>) -> bool {
        if first {
            self.tab = Tabbed::Needs;
            self.switching = false;
            self.settings = false;
            cx.notify();
        }
        self.needs_page.update(cx, |page, cx| page.open_from(who, cx))
    }

    #[cfg(target_os = "ios")]
    fn tell_computers(&mut self, cx: &mut Context<Self>) {
        let token = match crate::push::state() {
            crate::push::Registered::Token(token) if self.alerts_on => Some(token),
            crate::push::Registered::Token(_) => None,
            _ => return,
        };
        let keys: Vec<String> = self.hub.read(cx).computers.iter().filter(|each| each.revision.is_some_and(|revision| revision >= 3)).map(|each| each.paired.key.clone()).collect();
        for key in keys {
            if self.told.get(&key) == Some(&token) {
                continue;
            }
            self.told.insert(key.clone(), token.clone());
            // Once per launch and token: a computer that can't take it now gets it next launch.
            let call = self.hub.update(cx, |hub, cx| hub.call(&key, loomfox_link::proto::Request::Alerts { token: token.clone() }, cx));
            cx.background_spawn(async move { call.await.ok() }).detach();
        }
    }

    /// Chats or Tasks: the company switch on the left, Settings on the right.
    fn company_stack(
        title: &'static str,
        hub: Entity<Hub>,
        cx: &mut Context<Self>,
        page: impl FnOnce(Entity<Hub>, gpui::WeakEntity<NavStack>, &mut Context<NavStack>) -> gpui::AnyView,
    ) -> Entity<NavStack> {
        let home = cx.entity().downgrade();
        cx.new(|cx| {
            let stack = cx.entity().downgrade();
            let page = page(hub.clone(), stack, cx);
            let (switch_home, gear_home) = (home.clone(), home);
            NavStack::new(
                NavPage::new(title, page)
                    .large_title(true)
                    .leading(move |_, cx| {
                        let home = switch_home.clone();
                        let current = home.upgrade().and_then(|home| home.read(cx).hub.read(cx).current());
                        let name = current.map(|(_, company)| company.name).unwrap_or_default();
                        company_button(&name)
                            .on_click(move |_, _, cx| {
                                home.update(cx, |home, cx| {
                                    home.switching = true;
                                    cx.notify();
                                })
                                .ok();
                            })
                            .into_any_element()
                    })
                    .trailing(move |_, _| {
                        let home = gear_home.clone();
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
        })
    }

    /// The company sheet (`v1-company-switch`): every company on every computer, with what
    /// waits on you in each.
    fn company_sheet(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let hub = self.hub.read(cx);
        let current = hub.current().map(|(computer, company)| (computer, company.key));
        let several = hub.computers.len() > 1;
        let needs = hub.needs();
        let mut group = style::group();
        for (ix, (computer, company)) in hub.companies().into_iter().enumerate() {
            let on = current.as_ref().is_some_and(|(at, key)| *at == computer && *key == company.key);
            let waiting = needs.iter().filter(|(at, need)| *at == computer && need.company() == company.key && hub.decided(at, need).is_none()).count();
            let where_ = several.then(|| hub.computer(&computer).map(|each| each.paired.name.clone())).flatten();
            let (pick_computer, pick_company) = (computer.clone(), company.key.clone());
            if self.switching {
                crate::probe::say(&company.name);
            }
            group = group.child(
                div()
                    .id(format!("company-{ix}"))
                    .children(crate::probe::target(|| format!("co-{}", company.key)))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .min_h(px(56.0))
                    .px(px(14.0))
                    .cursor_pointer()
                    .when(ix > 0, |this| this.border_t_1().border_color(rgb(CARD_EDGE)))
                    .child(company_tile(&company.name, 32.0, on))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(16.0)).child(company.name.clone()))
                            .children(where_.map(|name| div().text_size(px(13.0)).text_color(rgb(FAINT)).child(name))),
                    )
                    .when(waiting > 0, |this| this.child(crate::chats::badge(waiting)))
                    .child(div().w(px(18.0)).flex().when(on, |this| this.child(icon(icons::CHECK).size(px(18.0)).text_color(rgb(ATTENTION)))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hub.update(cx, |hub, cx| hub.pick(&pick_computer, &pick_company, cx));
                        this.chats.update(cx, |stack, cx| stack.pop_to_root(cx));
                        this.tasks.update(cx, |stack, cx| stack.pop_to_root(cx));
                        this.switching = false;
                        cx.notify();
                    })),
            );
        }
        let home = cx.entity().downgrade();
        let close = home.clone();
        if self.switching {
            crate::probe::over("company-sheet");
            crate::probe::say("Companies");
        }
        Sheet::new("companies", self.switching)
            .detents([Detent::Medium, Detent::Large])
            .child(
                div()
                    .flex()
                    .flex_col()
                    .text_color(rgb(TEXT))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .pl(px(16.0))
                            .pr(px(8.0))
                            .pt(px(8.0))
                            .pb(px(6.0))
                            .child(div().flex_1().text_size(px(20.0)).font_weight(FontWeight::BOLD).child("Companies"))
                            .child(style::bar_button("close-companies", icons::X).on_click(move |_, _, cx| {
                                close
                                    .update(cx, |home, cx| {
                                        home.switching = false;
                                        cx.notify();
                                    })
                                    .ok();
                            })),
                    )
                    .child(
                        div()
                            .px(px(16.0))
                            .pt(px(4.0))
                            .child(group)
                            .child(div().px(px(4.0)).pt(px(8.0)).text_size(px(13.0)).line_height(px(18.0)).text_color(rgb(FAINT)).child("Chats and Tasks show the company you pick. Needs you always shows all of them.")),
                    ),
            )
            .on_dismiss(move |_, cx| {
                home.update(cx, |home, cx| {
                    home.switching = false;
                    cx.notify();
                })
                .ok();
            })
            .into_any_element()
    }

    fn stack(&self, tab: Tabbed) -> Entity<NavStack> {
        match tab {
            Tabbed::Needs => self.needs.clone(),
            Tabbed::Chats => self.chats.clone(),
            Tabbed::Tasks => self.tasks.clone(),
        }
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
            crate::probe::say(&computer.paired.name);
            crate::probe::say(&line);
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
        crate::probe::cover("settings");
        for text in ["Settings", "Alerts when a bot needs you", "Sign out this phone"] {
            crate::probe::say(text);
        }
        // Drawn over the tabs: it takes every touch inside it, so none reaches the page under it.
        div()
            .id("settings-page")
            .absolute()
            .inset_0()
            .occlude()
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
                        .children(crate::probe::target(|| "done"))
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
                                        .children(crate::probe::target(|| "sign-out"))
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
        let shown = self.stack(self.tab);
        // A pushed page (a need, a conversation) has the whole screen, as in Messages.
        let at_root = shown.read(cx).depth() <= 1;
        let hub = self.hub.read(cx);
        let waiting = hub.needs().iter().filter(|(key, need)| hub.decided(key, need).is_none()).count();
        let needs_tab = Tab::new(icons::INBOX, "Needs you");
        let needs_tab = if waiting > 0 { needs_tab.badge(waiting.to_string()) } else { needs_tab };
        let tab_home = cx.entity().downgrade();
        let tabs = TabBar::new("tabs")
            .tab(needs_tab)
            .tab(Tab::new(icons::MESSAGE_CIRCLE, "Chats"))
            .tab(Tab::new(icons::SQUARE_CHECK, "Tasks"))
            .selected(match self.tab {
                Tabbed::Needs => 0,
                Tabbed::Chats => 1,
                Tabbed::Tasks => 2,
            })
            .tint(color(ATTENTION))
            .on_select(move |ix, _, cx| {
                tab_home
                    .update(cx, |home, cx| {
                        let tab = match *ix {
                            0 => Tabbed::Needs,
                            1 => Tabbed::Chats,
                            _ => Tabbed::Tasks,
                        };
                        // The tab you're on again: back to its first page.
                        if tab == home.tab {
                            home.stack(tab).update(cx, |stack, cx| stack.pop_to_root(cx));
                        }
                        home.tab = tab;
                        cx.notify();
                    })
                    .ok();
            });
        let sheet = self.company_sheet(cx);
        if confirm {
            crate::probe::over("sign-out-dialog");
        }
        div()
            .size_full()
            .relative()
            .bg(rgb(PAGE))
            .text_color(rgb(TEXT))
            .font_family("Inter")
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().relative().child(shown))
            .when(at_root, |this| this.child(tabs))
            .child(sheet)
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
