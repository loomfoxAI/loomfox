//! Needs you: everything a bot waits on you for, in every company on every paired computer.
//! The canvas boards `mobile/v1-needs-1-list` to `v1-needs-7-devices`.
//!
//! A command is approved or declined here, and a question answered; the computer runs the
//! command. A folder is only given on the computer (every grant lasts), so the phone offers
//! Not now and says where to allow it. Budgets and memory clashes are settled on the computer.

use gpui::{AnyElement, App, Context, Entity, Focusable, FontWeight, IntoElement, Render, SharedString, Subscription, Task, WeakEntity, Window, div, prelude::*, px, rgb};
use loomfox_link::proto::Request;
use loomfox_link::view::{NeedView, Sent};

use crate::icons::{self, icon};
use crate::ios::button::{Button, ButtonSize, ButtonStyle};
use crate::ios::nav_stack::{NavPage, NavStack};
use crate::remote::{Hub, Reach};
use crate::style::{self, ATTENTION, DONE, FAINT, LINK, MUTED, PAGE, SOFT, TEXT, Tone, color};
use crate::ui::input::{InputEvent, TextInput};

/// What you can do about a need from the phone.
#[derive(Clone)]
enum Act {
    Approve,
    Decline,
    NotNow,
    Reply(String),
}

impl Act {
    fn word(&self) -> &'static str {
        match self {
            Act::Approve => "approved",
            Act::Decline => "declined",
            Act::NotNow => "set aside",
            Act::Reply(_) => "replied",
        }
    }
}

/// A command whose details can't all be shown on a card, or can't be checked: it is approved
/// only from its page, after reading them.
fn needs_a_look(need: &NeedView) -> bool {
    matches!(need, NeedView::Command { extra, cwd_usual, hash, needs_review, call, .. } if *needs_review || style::hides_anything(call) || !extra.trim().is_empty() || !cwd_usual || hash.is_empty())
}

/// What a command does beyond its text, said plainly: where it runs when that isn't the usual
/// folder, the settings it passes, and when it can't be checked at all.
fn command_warnings(need: &NeedView, on: &str) -> Vec<gpui::Div> {
    let NeedView::Command { extra, cwd, cwd_usual, hash, .. } = need else { return Vec::new() };
    let warning = |text: String| {
        div()
            .flex()
            .items_start()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(rgb(ATTENTION))
            .text_size(px(14.0))
            .line_height(px(20.0))
            .text_color(rgb(TEXT))
            .child(icon(icons::TRIANGLE_ALERT).flex_none().mt(px(1.0)).size(px(16.0)).text_color(rgb(ATTENTION)))
            .child(div().flex_1().min_w_0().child(crate::probe::noted(text)))
    };
    let mut out = Vec::new();
    if hash.is_empty() {
        out.push(warning(format!("{on} can’t check this request, so it can’t be approved from the phone.")));
    }
    if !cwd_usual {
        out.push(warning(format!("It runs outside the usual folder, in {cwd}")));
    }
    if !extra.trim().is_empty() {
        out.push(div().flex().flex_col().gap(px(6.0)).child(warning("It passes more than the command, all of it below:".to_string())).child(style::command(extra.clone(), false)));
    }
    out
}

/// Sends `act` for `need` to the computer it is on. Ok carries the computer's line about how a
/// reply reached the bot.
fn act(hub: &Entity<Hub>, computer: &str, need: &NeedView, act: Act, cx: &mut App) -> Task<Result<Option<String>, String>> {
    let request = match (&act, need) {
        (Act::Approve, NeedView::Command { company, n, hash, .. }) => Request::AllowCommand { company: company.clone(), n: *n, hash: hash.clone() },
        (Act::Decline, NeedView::Command { company, n, .. }) => Request::DeclineCommand { company: company.clone(), n: *n },
        (Act::NotNow, NeedView::Folder { company, n, .. }) => Request::FolderNotNow { company: company.clone(), n: *n },
        // A bot's question in a channel is answered in its thread, as in the channel itself.
        (Act::Reply(text), NeedView::Message { company, channel: Some(channel), thread: Some(thread), .. }) => {
            Request::Post { company: company.clone(), channel: channel.clone(), text: text.clone(), thread: Some(thread.clone()) }
        },
        (Act::Reply(text), NeedView::Message { company, id, .. }) => Request::Reply { company: company.clone(), mail: id.clone(), text: text.clone() },
        _ => return Task::ready(Err("That can’t be done from a phone.".into())),
    };
    let name = hub.read(cx).computer(computer).map(|each| each.paired.name.clone()).unwrap_or_default();
    let replying = matches!(act, Act::Reply(_));
    let asked = hub.update(cx, |hub, cx| hub.call(computer, request, cx));
    let (hub, need, computer) = (hub.clone(), need.clone(), computer.to_string());
    cx.spawn(async move |cx| {
        let answer = asked.await.map_err(|why| why.words(&name))?;
        let line = replying.then(|| serde_json::from_value::<Sent>(answer.clone()).ok().map(|sent| sent.line)).flatten().or_else(|| {
            // Answered in the thread: who it went to.
            let posted = serde_json::from_value::<loomfox_link::view::Posted>(answer).ok()?;
            Some(format!("Posted in the thread. {} {} it.", style::and_list(&posted.called), if posted.called.len() == 1 { "gets" } else { "get" }))
        });
        hub.update(cx, |hub, cx| hub.decide(&computer, &need, act.word(), cx));
        Ok(line)
    })
}

/// Who asks, as the list and pages show it.
fn asker(need: &NeedView) -> (String, String) {
    match need {
        NeedView::Command { bot, bot_id, .. } => (bot.clone(), bot_id.clone()),
        NeedView::Folder { bots, bot_ids, .. } => (bots.first().cloned().unwrap_or_default(), bot_ids.first().cloned().unwrap_or_default()),
        NeedView::Message { from, from_id, .. } | NeedView::OnMac { from, from_id, .. } => (from.clone(), from_id.clone()),
    }
}

/// A question's heading and the rest of it: its first paragraph, then the others.
fn split_question(body: &str) -> (String, String) {
    let body = body.trim();
    match body.split_once("\n\n") {
        Some((first, rest)) => (first.trim().to_string(), rest.trim().to_string()),
        None => (body.to_string(), String::new()),
    }
}

/// The heading a need goes by in the list.
fn ask_line(need: &NeedView) -> String {
    match need {
        NeedView::Folder { bots, folder, .. } if !folder.is_empty() => format!("Let {} work in the {folder} folder?", style::and_list(bots)),
        NeedView::Command { title, .. } | NeedView::Folder { title, .. } | NeedView::OnMac { title, .. } => title.clone(),
        NeedView::Message { from, body, subject, kind, .. } => {
            let (first, _) = split_question(body);
            let first = if first.is_empty() { subject.clone() } else { first };
            if kind == "question" { format!("{from} asks: {first}") } else { format!("{from}: {first}") }
        },
    }
}

/// The face of whoever asks, its portrait asked for once.
fn asker_face(hub: &Entity<Hub>, computer: &str, need: &NeedView, size: f32, cx: &mut App) -> gpui::Div {
    let (name, id) = asker(need);
    let portrait = hub.update(cx, |hub, cx| hub.portrait(computer, need.company(), &id, cx));
    style::face(&name, portrait, size)
}

fn company_name(need: &NeedView) -> &str {
    match need {
        NeedView::Command { company_name, .. } | NeedView::Folder { company_name, .. } | NeedView::Message { company_name, .. } | NeedView::OnMac { company_name, .. } => company_name,
    }
}

/// The list: Needs you's first page.
pub struct NeedsPage {
    hub: Entity<Hub>,
    stack: WeakEntity<NavStack>,
    error: Option<String>,
    /// Where each card is in the list, and since when: a tap on a card that just came or moved
    /// is taken for one meant for what was there before, and ignored.
    placed: std::collections::HashMap<String, (usize, std::time::Instant)>,
    _observe: Subscription,
}

/// How long a card must keep its place before its buttons answer.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(500);

impl NeedsPage {
    pub fn new(hub: Entity<Hub>, stack: WeakEntity<NavStack>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&hub, |_, _, cx| cx.notify());
        Self { hub, stack, error: None, placed: Default::default(), _observe: observe }
    }

    /// The line under the title: where the phone is connected and how much waits.
    pub fn status(hub: &Hub) -> (u32, String) {
        let computers = &hub.computers;
        let reached: Vec<_> = computers.iter().filter(|each| each.reach == Reach::Connected).collect();
        let waiting = hub.needs().iter().filter(|(key, need)| hub.decided(key, need).is_none()).count();
        let companies: std::collections::BTreeSet<String> =
            hub.needs().iter().filter(|(key, need)| hub.decided(key, need).is_none()).map(|(key, need)| format!("{key}/{}", need.company())).collect();
        let all_companies: usize = computers.iter().map(|each| each.companies.len()).sum();
        if computers.is_empty() {
            return (FAINT, "No computer paired".into());
        }
        if reached.is_empty() {
            if computers.iter().all(|each| each.reach == Reach::Connecting) {
                return (FAINT, format!("Connecting to {}", computers[0].paired.name));
            }
            let names: Vec<String> = computers.iter().map(|each| each.paired.name.clone()).collect();
            return (ATTENTION, format!("Can’t reach {}", style::and_list(&names)));
        }
        let place = if computers.len() == 1 { computers[0].paired.name.clone() } else { format!("{} computers", computers.len()) };
        let count = match waiting {
            0 => format!("{all_companies} {}", if all_companies == 1 { "company" } else { "companies" }),
            _ if computers.len() > 1 => format!("{waiting} waiting"),
            _ => format!("{waiting} waiting in {} {}", companies.len(), if companies.len() == 1 { "company" } else { "companies" }),
        };
        (DONE, format!("{place} · {count}"))
    }

    /// Opens bot `who`'s newest open need, from an alert ("Mira needs you"): false while
    /// there is none yet.
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub fn open_from(&mut self, who: &str, cx: &mut Context<Self>) -> bool {
        let hub = self.hub.read(cx);
        let found = hub.needs().into_iter().find(|(computer, need)| hub.decided(computer, need).is_none() && asker(need).0 == who);
        let Some((computer, need)) = found else { return false };
        if let Some(stack) = self.stack.upgrade() {
            stack.update(cx, |stack, cx| stack.pop_to_root(cx));
        }
        self.open(computer, need, cx);
        true
    }

    fn open(&mut self, computer: String, need: NeedView, cx: &mut Context<Self>) {
        let Some(stack) = self.stack.upgrade() else { return };
        let hub = self.hub.clone();
        let page = cx.new(|cx| NeedDetail::new(hub, stack.downgrade(), computer, need, cx));
        let footer = page.clone();
        stack.update(cx, |stack, cx| {
            stack.push(NavPage::new("Need", page).inline_title(false).footer(move |window, cx| footer.update(cx, |page, cx| page.footer(window, cx))), cx)
        });
    }

    fn run(&mut self, computer: String, need: NeedView, what: Act, cx: &mut Context<Self>) {
        let done = act(&self.hub, &computer, &need, what, cx);
        cx.spawn(async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                this.error = result.err();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether the card for `key` (a [`settle_key`]) has kept its place, unchanged, long enough
    /// to take a tap.
    fn settled(&self, key: &str) -> bool {
        self.placed.get(key).is_some_and(|(_, at)| at.elapsed() >= SETTLE)
    }

    fn card(&self, computer: &str, need: &NeedView, many: bool, cx: &mut Context<Self>) -> AnyElement {
        let key = crate::remote::need_key(computer, need);
        let id = |what: &str| gpui::ElementId::Name(SharedString::from(format!("{what}|{key}")));
        let hub = self.hub.read(cx);
        let on = hub.computer(computer).map(|each| each.paired.name.clone()).unwrap_or_default();
        let (name, _) = asker(need);
        crate::probe::say(&name);
        crate::probe::say(company_name(need));
        let face = asker_face(&self.hub, computer, need, 24.0, cx);
        let who = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .text_size(px(13.0))
            .line_height(px(18.0))
            .text_color(rgb(FAINT))
            .child(face)
            .child(div().flex_none().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(name))
            .child(div().min_w_0().truncate().child(company_name(need).to_string()))
            .child(
                div()
                    .ml_auto()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(icon(icons::CLOCK).size(px(13.0)).text_color(rgb(FAINT)))
                    .child(style::ago(need.asked())),
            );
        let device = move || {
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(icon(icons::MONITOR).size(px(13.0)).text_color(rgb(FAINT)))
                .child(format!("on {on}"))
        };
        let ask = div().text_size(px(16.5)).line_height(px(22.0)).font_weight(FontWeight::SEMIBOLD).child(crate::probe::noted(ask_line(need)));
        let why = |text: String| div().text_size(px(14.0)).line_height(px(20.0)).text_color(rgb(SOFT)).child(crate::probe::noted(text));
        let (open_computer, open_need) = (computer.to_string(), need.clone());
        let mut card = style::card(id("need")).cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.open(open_computer.clone(), open_need.clone(), cx))).child(who).child(ask);
        let target = (computer.to_string(), need.clone());
        let button = |name: &'static str, label: &'static str, style: ButtonStyle, what: Act, cx: &mut Context<Self>| {
            let (computer, need) = target.clone();
            let key = settle_key(&computer, &need);
            Button::new(id(name), label)
                .style(style)
                .tint(color(ATTENTION))
                .grow(true)
                .disabled(!self.settled(&key))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if this.settled(&key) {
                        this.run(computer.clone(), need.clone(), what.clone(), cx)
                    }
                }))
        };
        match need {
            NeedView::Command { call, place, agent, .. } => {
                let mut line = style::where_line(icons::FOLDER, format!("{place} · {agent}"));
                if many {
                    line = line.child(device());
                }
                let on = hub_name(&self.hub, computer, cx);
                card = card.child(style::command(call.clone(), false)).children(command_warnings(need, &on)).child(line);
                // Anything more than the command: Approve only on its page.
                let first = if needs_a_look(need) {
                    let (computer, need) = target.clone();
                    Button::new(id("review"), "Review")
                        .tint(color(ATTENTION))
                        .grow(true)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open(computer.clone(), need.clone(), cx)
                        }))
                } else {
                    button("approve", "Approve", ButtonStyle::Filled, Act::Approve, cx)
                };
                card = card.child(div().flex().gap(px(8.0)).child(first).child(button("decline", "Decline", ButtonStyle::Bordered, Act::Decline, cx)));
            },
            NeedView::Folder { why: reason, .. } => {
                let on = hub_name(&self.hub, computer, cx);
                card = card.child(why(reason.clone())).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(14.0))
                                .text_color(rgb(SOFT))
                                .child(icon(icons::MONITOR).size(px(14.0)).text_color(rgb(SOFT)))
                                .child(crate::probe::noted(format!("Allow this on {on}"))),
                        )
                        .child(button("not-now", "Not now", ButtonStyle::Bordered, Act::NotNow, cx).grow(false)),
                );
            },
            NeedView::Message { body, .. } => {
                // The card keeps to the first sentence after the question; the page has it all.
                let (_, rest) = split_question(body);
                let first = rest.split("\n\n").next().unwrap_or_default();
                let first = match first.find(". ") {
                    Some(end) => first[..=end].to_string(),
                    None => first.to_string(),
                };
                if !first.is_empty() {
                    card = card.child(why(first));
                }
                if many {
                    card = card.child(device().text_size(px(13.0)).text_color(rgb(FAINT)));
                }
                let (computer, need) = target.clone();
                card = card.child(
                    div().flex().child(
                        Button::new(id("reply"), "Reply")
                            .tint(color(ATTENTION))
                            .grow(true)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open(computer.clone(), need.clone(), cx)
                            })),
                    ),
                );
            },
            NeedView::OnMac { .. } => {
                let on = hub_name(&self.hub, computer, cx);
                card = card.child(why(format!("Open Loomfox on {on} to settle this.")));
            },
        }
        card.into_any_element()
    }
}

fn hub_name(hub: &Entity<Hub>, computer: &str, cx: &App) -> String {
    hub.read(cx).computer(computer).map(|each| each.paired.name.clone()).unwrap_or_default()
}

impl Render for NeedsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::probe::page("needs");
        let hub = self.hub.read(cx);
        let many = hub.computers.len() > 1;
        let needs: Vec<(String, NeedView)> = hub.needs().into_iter().filter(|(key, need)| hub.decided(key, need).is_none()).collect();
        let unreachable = !hub.computers.is_empty() && hub.computers.iter().all(|each| matches!(each.reach, Reach::Unreachable | Reach::Refused));
        let refused = hub.computers.iter().find(|each| each.reach == Reach::Refused).map(|each| each.paired.name.clone());
        let page = div().flex().flex_col().min_h(px(600.0)).pb(px(24.0));
        if unreachable && needs.is_empty() {
            let line = match refused {
                Some(name) => format!("{name} doesn’t know this phone any more. Pair again from Settings › Phones there."),
                None => "This phone isn’t on the same Wi-Fi or Tailscale, or the computer is asleep. Your bots keep working there, and anything new waits until you’re back.".into(),
            };
            let names: Vec<String> = hub.computers.iter().map(|each| each.paired.name.clone()).collect();
            return page
                .child(style::state(icons::WIFI, ATTENTION, format!("Can’t reach {}", style::and_list(&names)), line).child(
                    div().pt(px(6.0)).child(
                        Button::new("try-again", "Try again")
                            .tint(color(ATTENTION))
                            .size(ButtonSize::Medium)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let hub = this.hub.clone();
                                let keys: Vec<String> = hub.read(cx).computers.iter().map(|each| each.paired.key.clone()).collect();
                                for key in keys {
                                    hub.update(cx, |hub, cx| hub.call(&key, Request::Needs {}, cx)).detach();
                                }
                            })),
                    ),
                ))
                .into_any_element();
        }
        if needs.is_empty() {
            return page
                .child(style::state(
                    icons::CHECK,
                    DONE,
                    "Nothing needs you",
                    "No bot in any of your companies is waiting on you. When one asks to run a command, open a folder or has a question, it shows up here.",
                ))
                .into_any_element();
        }
        let now = std::time::Instant::now();
        let keys: Vec<String> = needs.iter().map(|(computer, need)| settle_key(computer, need)).collect();
        self.placed.retain(|key, _| keys.contains(key));
        for (ix, key) in keys.iter().enumerate() {
            let place = self.placed.entry(key.clone()).or_insert((ix, now));
            if place.0 != ix {
                *place = (ix, now);
            }
        }
        // Wakes again once the newest card settles, so its buttons look ready when they are.
        if let Some(wait) = self.placed.values().map(|(_, at)| SETTLE.saturating_sub(at.elapsed())).filter(|wait| !wait.is_zero()).max() {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        }
        let cards: Vec<AnyElement> = needs.iter().map(|(computer, need)| self.card(computer, need, many, cx)).collect();
        page.child(div().flex().flex_col().gap(px(12.0)).px(px(16.0)).pt(px(14.0)).children(cards))
            .children(self.error.clone().map(|error| div().px(px(16.0)).pt(px(12.0)).text_size(px(14.0)).text_color(rgb(style::BAD)).child(error)))
            .into_any_element()
    }
}

/// One need, in full: the boards' `v1-needs-2` to `v1-needs-5`.
pub struct NeedDetail {
    hub: Entity<Hub>,
    stack: WeakEntity<NavStack>,
    computer: String,
    need: NeedView,
    reply: Option<Entity<TextInput>>,
    typed: bool,
    sending: bool,
    sent: Option<String>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl NeedDetail {
    fn new(hub: Entity<Hub>, stack: WeakEntity<NavStack>, computer: String, need: NeedView, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![cx.observe(&hub, |_, _, cx| cx.notify())];
        let reply = match &need {
            NeedView::Message { from, .. } => {
                let input = cx.new(|cx| TextInput::new(cx).placeholder(format!("Reply to {from}")).font_size(px(16.0)).bare());
                subscriptions.push(cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
                    InputEvent::Change(text) => {
                        this.typed = !text.trim().is_empty();
                        cx.notify();
                    },
                    InputEvent::Submit(text) => this.send(text.to_string(), cx),
                }));
                Some(input)
            },
            _ => None,
        };
        Self { hub, stack, computer, need, reply, typed: false, sending: false, sent: None, error: None, _subscriptions: subscriptions }
    }

    fn computer_name(&self, cx: &App) -> String {
        hub_name(&self.hub, &self.computer, cx)
    }

    fn run(&mut self, what: Act, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        self.sending = true;
        self.error = None;
        cx.notify();
        let done = act(&self.hub, &self.computer, &self.need, what, cx);
        cx.spawn(async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                this.sending = false;
                match result {
                    Ok(line) => this.sent = line,
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.run(Act::Reply(text), cx);
    }

    fn back(&self, cx: &mut Context<Self>) {
        if let Some(stack) = self.stack.upgrade() {
            stack.update(cx, |stack, cx| stack.pop(cx));
        }
    }

    /// The bar under the page: its buttons, the composer, or what you decided.
    pub fn footer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let decided = self.hub.read(cx).decided(&self.computer, &self.need).cloned();
        let on = self.computer_name(cx);
        let (bot, _) = asker(&self.need);
        let bar = div().flex_none().flex().flex_col().gap(px(10.0)).px(px(16.0)).pt(px(12.0)).pb(style::above_keyboard(34.0, 8.0, window, cx)).bg(rgb(PAGE));
        let foot = |text: String| div().text_size(px(13.0)).line_height(px(18.0)).text_color(rgb(FAINT)).child(crate::probe::noted(text));
        let error = self.error.clone().map(|error| div().text_size(px(14.0)).text_color(rgb(style::BAD)).child(crate::probe::noted(error)));
        if let Some(decision) = decided {
            let next = match (&self.need, decision.word) {
                (_, "approved") => format!("{bot} goes on now. You’ll see the next step in the task."),
                (_, "declined") => format!("{bot} is told no and goes on without it."),
                (NeedView::Folder { task, .. }, _) => match task {
                    Some(task) => format!("{bot} stays paused on {task}. Allow it on {on} when you’re ready."),
                    None => format!("{bot} stays paused. Allow it on {on} when you’re ready."),
                },
                _ => self.sent.clone().unwrap_or_else(|| format!("{bot} reads it now.")),
            };
            return bar
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(15.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(DONE))
                        .child(icon(icons::CIRCLE_CHECK).size(px(18.0)).text_color(rgb(DONE)))
                        .child(match decision.word {
                            "replied" => format!("You replied at {}", decision.at),
                            "set aside" => format!("You set this aside at {}", decision.at),
                            word => format!("You {word} this at {}", decision.at),
                        }),
                )
                .child(foot(next))
                .into_any_element();
        }
        match &self.need {
            NeedView::Command { .. } => bar
                .children(error)
                .child(
                    Button::new("approve", "Approve")
                        .size(ButtonSize::Large)
                        .tint(color(ATTENTION))
                        .full_width(true)
                        .disabled(self.sending || matches!(&self.need, NeedView::Command { hash, .. } if hash.is_empty()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !matches!(&this.need, NeedView::Command { hash, .. } if hash.is_empty()) {
                                this.run(Act::Approve, cx)
                            }
                        })),
                )
                .child(
                    Button::new("decline", "Decline")
                        .size(ButtonSize::Large)
                        .style(ButtonStyle::Bordered)
                        .full_width(true)
                        .disabled(self.sending)
                        .on_click(cx.listener(|this, _, _, cx| this.run(Act::Decline, cx))),
                )
                .child(foot(format!("{bot} waits until you decide. {on} runs the command, not this phone.")).text_center())
                .into_any_element(),
            NeedView::Folder { .. } => bar
                .children(error)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(8.0))
                        .text_size(px(15.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(icon(icons::MONITOR).size(px(18.0)).text_color(rgb(TEXT)))
                        .child(format!("Allow this on {on}")),
                )
                .child(foot(format!("Open Loomfox on {on} to give {bot} this folder.")).text_center())
                .child(
                    Button::new("not-now", "Not now")
                        .size(ButtonSize::Large)
                        .style(ButtonStyle::Bordered)
                        .full_width(true)
                        .disabled(self.sending)
                        .on_click(cx.listener(|this, _, _, cx| this.run(Act::NotNow, cx))),
                )
                .into_any_element(),
            NeedView::Message { .. } => self.composer(&bot, error, cx),
            NeedView::OnMac { .. } => bar.child(foot(format!("Open Loomfox on {on} to settle this.")).text_center()).into_any_element(),
        }
    }

    fn composer(&mut self, bot: &str, error: Option<gpui::Div>, cx: &mut Context<Self>) -> AnyElement {
        let Some(input) = self.reply.clone() else { return div().into_any_element() };
        let face = asker_face(&self.hub, &self.computer, &self.need, 16.0, cx);
        let ready = self.typed && !self.sending;
        let focus = input.clone();
        div()
            .flex_none()
            .px(px(12.0))
            .pt(px(8.0))
            .pb(px(34.0))
            .border_t_1()
            .border_color(rgb(0x1A1A1C))
            .bg(rgb(PAGE))
            .children(error.map(|error| error.pb(px(6.0))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(4.0))
                    .pb(px(6.0))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(FAINT))
                    .child(face)
                    .child(crate::probe::noted(format!("{bot} answers"))),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(40.0))
                            .rounded(px(20.0))
                            .border_1()
                            .border_color(rgb(style::FIELD_EDGE))
                            .bg(rgb(style::CARD))
                            .pl(px(14.0))
                            .pr(px(6.0))
                            .py(px(4.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().flex_1().min_w_0().child(input).children(crate::probe::target(|| "reply-input")))
                            // Dictation is the keyboard's own: the mic opens the keyboard on the field.
                            .child(
                                div()
                                    .id("dictate")
                                    .size(px(30.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .child(icon(icons::AUDIO_LINES).size(px(18.0)).text_color(rgb(MUTED)))
                                    .on_click(move |_, window, cx| {
                                        let handle = focus.read(cx).focus_handle(cx);
                                        handle.focus(window, cx);
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("send")
                            .size(px(40.0))
                            .flex_none()
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgb(if ready { ATTENTION } else { style::BUTTON }))
                            .child(icon(icons::ARROW_UP).size(px(20.0)).text_color(rgb(if ready { style::ON_ATTENTION } else { 0x5F5E63 })))
                            .when(ready, |this| {
                                this.children(crate::probe::target(|| "send")).cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                    let text = this.reply.as_ref().map(|input| input.read(cx).text().to_string()).unwrap_or_default();
                                    this.send(text, cx);
                                }))
                            }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for NeedDetail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let decided = self.hub.read(cx).decided(&self.computer, &self.need).cloned();
        // Gone from the computer's list without a word from this phone: settled elsewhere.
        let hub = self.hub.read(cx);
        let mine = crate::remote::need_key(&self.computer, &self.need);
        let still_listed = hub.needs().iter().any(|(key, need)| crate::remote::need_key(key, need) == mine);
        let settled_elsewhere = decided.is_none() && !still_listed && hub.computer(&self.computer).is_some_and(|each| each.reach == Reach::Connected);
        let on = self.computer_name(cx);
        let (bot, _) = asker(&self.need);
        crate::probe::page(match &self.need {
            NeedView::Command { .. } => "need-command",
            NeedView::Folder { .. } => "need-folder",
            NeedView::Message { .. } => "need-message",
            NeedView::OnMac { .. } => "need-on-mac",
        });
        crate::probe::say(&bot);
        let face = asker_face(&self.hub, &self.computer, &self.need, 32.0, cx);
        let agent = match &self.need {
            NeedView::Command { agent, .. } | NeedView::Folder { agent, .. } | NeedView::Message { agent, .. } => agent.clone(),
            NeedView::OnMac { .. } => String::new(),
        };
        let since = match &decided {
            Some(_) => "answered".to_string(),
            None => match style::ago(self.need.asked()).as_str() {
                "now" | "" => "waiting".to_string(),
                ago => format!("waiting {ago}"),
            },
        };
        let byline = if agent.is_empty() { since } else { format!("{agent} · {since}") };
        let pill = match &decided {
            Some(decision) => style::pill(capitalised(decision.word), Tone::Done, Some(icons::CHECK)),
            None if settled_elsewhere => style::pill("Settled", Tone::Plain, None),
            None => style::pill("Waiting for you", Tone::Attention, None),
        };
        let who = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(13.0))
            .line_height(px(18.0))
            .text_color(rgb(FAINT))
            .child(face)
            .child(div().flex().flex_col().child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(bot.clone())).child(byline))
            .child(div().ml_auto().child(pill));
        let heading = |text: String| div().mt(px(2.0)).text_size(px(22.0)).line_height(px(28.0)).font_weight(FontWeight::BOLD).child(crate::probe::noted(text));
        let why = |text: String| div().text_size(px(15.0)).line_height(px(21.0)).text_color(rgb(SOFT)).child(crate::probe::noted(text));
        let mut body = div().flex().flex_col().gap(px(14.0)).px(px(16.0)).pt(px(4.0)).pb(px(24.0)).child(who);
        match &self.need {
            NeedView::Command { title, why: reason, call, place, company_name, task, steps, .. } => {
                body = body
                    .child(heading(title.clone()))
                    .children((!reason.is_empty()).then(|| why(reason.clone())))
                    .child(style::command(call.clone(), true))
                    .children(command_warnings(&self.need, &on))
                    .child(style::where_line(icons::FOLDER, format!("{place} · {company_name}")));
                if let Some(task) = task {
                    // Steps arrive newest first; the board reads oldest first, with what is
                    // waiting on you last.
                    let mut group = style::group().px(px(14.0)).py(px(12.0)).gap(px(9.0)).child(div().text_size(px(14.5)).line_height(px(20.0)).font_weight(FontWeight::SEMIBOLD).child(if task.title.is_empty() { task.id.clone() } else { format!("{} · {}", task.id, task.title) }));
                    for step in steps.iter().rev() {
                        group = group.child(step_row(icons::CHECK, FAINT, &step.text, false));
                    }
                    let waiting = match &decided {
                        Some(decision) if decision.word == "declined" => format!("You declined: {call}"),
                        Some(_) => format!("You approved: {call}"),
                        None => format!("Waiting for you: {call}"),
                    };
                    group = group.child(step_row(if decided.is_some() { icons::CHECK } else { icons::CIRCLE_DOT }, if decided.is_some() { FAINT } else { ATTENTION }, &waiting, decided.is_none()));
                    body = body.child(group);
                }
            },
            NeedView::Folder { why: reason, folder, company_name, project, task, .. } => {
                let title = ask_line(&self.need);
                let place = if project.is_empty() { format!("In {company_name}") } else { format!("In {company_name} · {project} project") };
                body = body.child(heading(title.clone())).child(why(reason.clone())).child(
                    style::group().child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .min_h(px(50.0))
                            .px(px(14.0))
                            .py(px(10.0))
                            .child(icon(icons::FOLDER).size(px(20.0)).text_color(rgb(LINK)))
                            .child(div().flex_1().min_w_0().text_size(px(16.0)).line_height(px(21.0)).child(folder.clone()).child(div().text_size(px(13.0)).line_height(px(18.0)).text_color(rgb(FAINT)).mt(px(2.0)).child(place))),
                    ),
                );
                let paused = match task {
                    Some(task) => format!("{bot} is paused on {task} until you answer"),
                    None => format!("{bot} is paused until you answer"),
                };
                body = body.child(style::where_line(icons::CLOCK, paused));
            },
            NeedView::Message { body: text, subject, choices, .. } => {
                let (first, rest) = split_question(text);
                body = body.child(heading(if first.is_empty() { subject.clone() } else { first })).children((!rest.is_empty()).then(|| div().text_size(px(15.5)).line_height(px(23.0)).text_color(rgb(SOFT)).child(crate::probe::noted(rest))));
                let open = decided.is_none() && !self.sending;
                for (ix, choice) in choices.iter().enumerate() {
                    let text = choice.clone();
                    body = body.child(
                        div()
                            .id(("choice", ix))
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .min_h(px(48.0))
                            .px(px(14.0))
                            .rounded(px(14.0))
                            .bg(rgb(style::CARD))
                            .border_1()
                            .border_color(rgb(style::FIELD_EDGE))
                            .text_size(px(16.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(24.0))
                                    .rounded_full()
                                    .bg(rgb(style::BUTTON))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(MUTED))
                                    .child(format!("{}", ix + 1)),
                            )
                            .child(crate::probe::noted(choice.clone()))
                            .children(crate::probe::target(|| format!("choice-{ix}")))
                            .when(open, |this| this.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.send(text.clone(), cx)))),
                    );
                }
            },
            NeedView::OnMac { title, .. } => {
                body = body.child(heading(title.clone())).child(why(format!("This is settled on {on}, where Loomfox shows what it needs.")));
            },
        }
        if settled_elsewhere {
            body = body.child(
                div().flex().items_center().gap(px(10.0)).child(why("This was settled on your computer.".into())).child(
                    Button::new("back", "Back to Needs you").style(ButtonStyle::Plain).tint(color(LINK)).on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                ),
            );
        }
        body.child(SharedString::default())
    }
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

/// One of a task's steps (`.step`): done steps quiet, the one waiting on you bright.
fn step_row(mark: &'static [u8], tint: u32, text: &str, current: bool) -> gpui::Div {
    div()
        .flex()
        .items_start()
        .gap(px(10.0))
        .text_size(px(14.5))
        .line_height(px(20.0))
        .text_color(rgb(if current { TEXT } else { SOFT }))
        .when(current, |this| this.font_weight(FontWeight::MEDIUM))
        .child(div().w(px(18.0)).pt(px(2.0)).flex().justify_center().child(icon(mark).size(px(15.0)).text_color(rgb(tint))))
        .child(div().flex_1().min_w_0().child(text.to_string()))
}

/// The key a card settles under: its need key and everything it draws, so the wait starts
/// again whenever anything on the card changes, not only when it moves.
fn settle_key(computer: &str, need: &NeedView) -> String {
    format!("{}#{}", crate::remote::need_key(computer, need), need.drawn())
}
