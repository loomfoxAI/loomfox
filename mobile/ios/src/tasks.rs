//! Tasks: the company's tasks by status, one task with its bots, steps and channel, making a
//! channel for it, and the archived channels. The canvas boards `mobile/v1-tasks-1-list`,
//! `v1-tasks-2-detail` and `v1-taskch-1-make` to `v1-taskch-7-delete`. Read only, beside the
//! channel: other changes happen on a computer.

use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Context, Entity, FontWeight, Render, SharedString, Subscription, Task, WeakEntity, Window, div, prelude::*, px, rgb};
use loomfox_link::proto::Request;
use loomfox_link::view::{BotView, ChannelView, TaskDetail, TaskView};

use crate::chats::{Talk, push_thread};
use crate::icons::{self, icon};
use crate::ios::alert::{Alert, AlertRole};
use crate::ios::nav_stack::{NavPage, NavStack};
use crate::ios::sheet::{Detent, Sheet};
use crate::remote::Hub;
use crate::style::{self, ATTENTION, BAD, CARD_EDGE, DOING, DONE, FAINT, MUTED, REVIEW, SOFT, TEXT};
use crate::ui::input::{InputEvent, TextInput};

const POLL: Duration = Duration::from_secs(3);
/// How long the task page must stay unchanged before its status picker or Start takes a tap.
const SETTLE: Duration = Duration::from_millis(500);
/// The first revision that checks a move or a Start against the page the phone drew.
const CHECKS_SHOWN: u32 = 4;

/// A status as a pill (`.st`).
pub fn status_pill(status: &str) -> gpui::Div {
    let (label, tone) = match status {
        "doing" => ("Doing", style::Tone::Doing),
        "review" => ("Review", style::Tone::Review),
        "done" => ("Done", style::Tone::Done),
        _ => ("To do", style::Tone::Plain),
    };
    style::pill(label, tone, None)
}

/// A group heading with its count (`.gh`).
fn heading(text: &str, count: Option<usize>) -> gpui::Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(8.0))
        .px(px(16.0))
        .pt(px(18.0))
        .pb(px(6.0))
        .text_size(px(19.0))
        .line_height(px(24.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(crate::probe::noted(text).to_string())
        .children(count.map(|count| div().text_size(px(17.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(FAINT)).child(count.to_string())))
}

/// The line under a task: who, and what now.
fn task_line(task: &TaskView) -> (String, u32, bool) {
    let who = task.bot.clone().unwrap_or_default();
    // A step that already names who ("Nadia started on OPN-3") reads as it is.
    let with = |text: &str| if who.is_empty() || text.starts_with(&format!("{who} ")) { text.to_string() } else { format!("{who} · {text}") };
    match task.status.as_str() {
        _ if task.waiting_on_you => (with("waiting for you"), ATTENTION, false),
        "doing" if task.working => (with(if task.line.is_empty() { "working" } else { &task.line }), DOING, true),
        "doing" => (with(if task.line.is_empty() { "doing" } else { &task.line }), DOING, false),
        "review" => ("Waiting on your review".to_string(), REVIEW, false),
        "done" => (format!("Done {}", style::day(&task.updated)).trim().to_string(), DONE, false),
        _ => (who, MUTED, false),
    }
}

/// Opens task `id` on `stack`.
pub fn push_task(stack: &WeakEntity<NavStack>, hub: &Entity<Hub>, computer: String, company: String, id: String, bots: Vec<BotView>, cx: &mut App) {
    let Some(stack) = stack.upgrade() else { return };
    let weak = stack.downgrade();
    let page = cx.new(|cx| TaskPage::new(hub.clone(), weak, computer, company, id.clone(), bots, cx));
    let footer = page.clone();
    stack.update(cx, |stack, cx| stack.push(NavPage::new(id, page).inline_title(false).footer(move |window, cx| footer.update(cx, |page, cx| page.bottom(window, cx))), cx));
}

/// The Tasks tab's first page.
pub struct TasksPage {
    hub: Entity<Hub>,
    stack: WeakEntity<NavStack>,
    tasks: Vec<TaskView>,
    bots: Vec<BotView>,
    of: Option<(String, String)>,
    error: Option<String>,
    _poll: Task<()>,
    _observe: Subscription,
}

impl TasksPage {
    pub fn new(hub: Entity<Hub>, stack: WeakEntity<NavStack>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&hub, |_, _, cx| cx.notify());
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let Ok(asked) = this.update(cx, |this, cx| this.refresh(cx)) else { break };
                asked.await;
                cx.background_executor().timer(POLL).await;
            }
        });
        Self { hub, stack, tasks: Vec::new(), bots: Vec::new(), of: None, error: None, _poll: poll, _observe: observe }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let Some((computer, company)) = self.hub.read(cx).current().map(|(computer, company)| (computer, company.key)) else { return Task::ready(()) };
        let name = self.hub.read(cx).computer(&computer).map(|each| each.paired.name.clone()).unwrap_or_default();
        let tasks = self.hub.update(cx, |hub, cx| hub.ask::<Vec<TaskView>>(&computer, Request::Tasks { company: company.clone() }, cx));
        let bots = self.hub.update(cx, |hub, cx| hub.ask::<Vec<BotView>>(&computer, Request::Bots { company: company.clone() }, cx));
        cx.spawn(async move |this, cx| {
            let (tasks, bots) = (tasks.await, bots.await);
            this.update(cx, |this, cx| {
                match tasks {
                    Ok(tasks) => {
                        let of = Some((computer, company));
                        if tasks != this.tasks || of != this.of {
                            this.tasks = tasks;
                            this.of = of;
                            cx.notify();
                        }
                        this.error = None;
                    },
                    Err(why) => {
                        this.error = Some(why.words(&name));
                        cx.notify();
                    },
                }
                if let Ok(bots) = bots {
                    this.bots = bots;
                }
            })
            .ok();
        })
    }
}

impl Render for TasksPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::probe::page("tasks");
        let mut page = div().flex().flex_col().pb(px(24.0));
        if let Some(error) = self.error.clone() {
            page = page.child(div().px(px(16.0)).pt(px(8.0)).text_size(px(14.0)).text_color(rgb(BAD)).child(crate::probe::noted(error)));
        }
        let Some((computer, company)) = self.of.clone() else { return page };
        if self.tasks.is_empty() {
            return page.child(style::state(icons::CIRCLE_CHECK, DONE, "No tasks yet", "Tasks your bots make, or you make on a computer, show here."));
        }
        for (status, title) in [("doing", "Doing"), ("review", "Review"), ("todo", "To do"), ("done", "Done")] {
            let tasks: Vec<TaskView> = self.tasks.iter().filter(|task| task.status == status).cloned().collect();
            if tasks.is_empty() {
                continue;
            }
            page = page.child(heading(title, Some(tasks.len())));
            for (ix, task) in tasks.into_iter().enumerate() {
                let portrait = task.bot_id.as_deref().and_then(|bot| self.hub.update(cx, |hub, cx| hub.portrait(&computer, &company, bot, cx)));
                let (line, tint, working) = task_line(&task);
                crate::probe::say(format!("{} {}", task.id, task.title));
                crate::probe::say(&line);
                let (hub, stack, bots, id) = (self.hub.clone(), self.stack.clone(), self.bots.clone(), task.id.clone());
                let (at, key) = (computer.clone(), company.clone());
                page = page.when(ix > 0, |this| this.child(div().h(px(1.0)).ml(px(76.0)).bg(rgb(0x1F1F22)))).child(
                    div()
                        .id(SharedString::from(format!("task-{}", task.id)))
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .px(px(16.0))
                        .py(px(10.0))
                        .min_h(px(70.0))
                        .cursor_pointer()
                        .child(style::face(task.bot.as_deref().unwrap_or("You"), portrait, 48.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(6.0))
                                        .min_w_0()
                                        .text_size(px(16.0))
                                        .line_height(px(21.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(div().flex_none().text_color(rgb(FAINT)).font_weight(FontWeight::MEDIUM).child(task.id.clone()))
                                        .child(div().min_w_0().truncate().child(task.title.clone())),
                                )
                                .child(
                                    div()
                                        .mt(px(2.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(tint))
                                        .when(working, |this| this.child(crate::ios::activity_indicator::ActivityIndicator::new().color(style::color(DOING))))
                                        .child(div().min_w_0().truncate().child(line)),
                                ),
                        )
                        .child(icon(icons::CHEVRON_RIGHT).size(px(16.0)).text_color(rgb(FAINT)))
                        .children(crate::probe::target(|| format!("task-{}", task.id)))
                        .on_click(move |_, _, cx| push_task(&stack, &hub, at.clone(), key.clone(), id.clone(), bots.clone(), cx)),
                );
            }
        }
        page
    }
}

/// One task (`v1-tasks-2-detail`, `v1-taskch-4-task-done`), and its Make a channel sheet
/// (`v1-taskch-1-make`).
pub struct TaskPage {
    hub: Entity<Hub>,
    stack: WeakEntity<NavStack>,
    computer: String,
    company: String,
    id: String,
    bots: Vec<BotView>,
    detail: Option<TaskDetail>,
    error: Option<String>,
    making: bool,
    name: Entity<TextInput>,
    busy: bool,
    sheet_error: Option<String>,
    /// The status picker is open.
    moving: bool,
    /// The status and the page as they were when the picker opened: a move sends these, never
    /// what the page says by the time a status is tapped.
    picked: Option<(String, loomfox_link::view::ShownTask)>,
    /// A move or a Start under way, and what came of the last one.
    acting: bool,
    note: Option<String>,
    /// What the page drew ([`TaskDetail::drawn`]) and since when: a tap counts only once it has
    /// stayed the same for [`SETTLE`].
    drawn: Option<(String, Instant)>,
    _poll: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl TaskPage {
    pub fn new(hub: Entity<Hub>, stack: WeakEntity<NavStack>, computer: String, company: String, id: String, bots: Vec<BotView>, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| TextInput::new(cx).font_size(px(16.0)).bare());
        let subscriptions = vec![cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Submit(_) = event {
                this.make_channel(cx);
            }
        })];
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let Ok(asked) = this.update(cx, |this, cx| this.refresh(cx)) else { break };
                asked.await;
                cx.background_executor().timer(POLL).await;
            }
        });
        Self { hub, stack, computer, company, id, bots, detail: None, error: None, making: false, name, busy: false, sheet_error: None, moving: false, picked: None, acting: false, note: None, drawn: None, _poll: poll, _subscriptions: subscriptions }
    }

    fn computer_name(&self, cx: &App) -> String {
        self.hub.read(cx).computer(&self.computer).map(|each| each.paired.name.clone()).unwrap_or_default()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let name = self.computer_name(cx);
        let detail = self.hub.update(cx, |hub, cx| hub.ask::<TaskDetail>(&self.computer, Request::Task { company: self.company.clone(), id: self.id.clone() }, cx));
        cx.spawn(async move |this, cx| {
            let detail = detail.await;
            this.update(cx, |this, cx| {
                match detail {
                    Ok(detail) if this.detail.as_ref() != Some(&detail) => {
                        this.drawn = Some((detail.drawn(), Instant::now()));
                        this.detail = Some(detail);
                        // The picker was opened on what the page said before: it closes.
                        this.moving = false;
                        this.picked = None;
                        this.error = None;
                        cx.notify();
                    },
                    Ok(_) => {},
                    Err(why) => {
                        this.error = Some(why.words(&name));
                        cx.notify();
                    },
                }
            })
            .ok();
        })
    }

    fn open_channel(&mut self, channel: ChannelView, cx: &mut Context<Self>) {
        push_thread(&self.stack, &self.hub, self.computer.clone(), self.company.clone(), Talk::Channel(channel), self.bots.clone(), cx);
    }

    fn make_channel(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().trim_start_matches('#').to_string();
        if name.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.sheet_error = None;
        cx.notify();
        let computer = self.computer_name(cx);
        let made = self.hub.update(cx, |hub, cx| hub.ask::<ChannelView>(&self.computer, Request::MakeChannel { company: self.company.clone(), task: self.id.clone(), name }, cx));
        cx.spawn(async move |this, cx| {
            let made = made.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match made {
                    Ok(channel) => {
                        this.making = false;
                        this.refresh(cx).detach();
                        this.open_channel(channel, cx);
                    },
                    Err(why) => this.sheet_error = Some(why.words(&computer)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn archive_channel(&mut self, channel: String, cx: &mut Context<Self>) {
        let computer = self.computer_name(cx);
        let done = self.hub.update(cx, |hub, cx| hub.call(&self.computer, Request::ArchiveChannel { company: self.company.clone(), channel }, cx));
        cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |this, cx| {
                if let Err(why) = done {
                    this.error = Some(why.words(&computer));
                }
                this.refresh(cx).detach();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether the computer takes moves and Start from a phone, checked against the page the
    /// phone drew (revision 4).
    fn can_change(&self, cx: &App) -> bool {
        self.hub.read(cx).computer(&self.computer).and_then(|each| each.revision).is_some_and(|revision| revision >= CHECKS_SHOWN)
    }

    /// Whether the page has stayed the same long enough to take a move or a Start: a tap that
    /// lands just as it changed was meant for what was there before.
    fn settled(&self) -> bool {
        match (&self.detail, &self.drawn) {
            (Some(detail), Some((drawn, since))) => *drawn == detail.drawn() && since.elapsed() >= SETTLE,
            _ => false,
        }
    }

    /// Moves the task from the status shown to `to`, through the computer's checks.
    fn move_to(&mut self, to: &'static str, cx: &mut Context<Self>) {
        let Some((from, shown)) = self.picked.take() else { return };
        if self.acting {
            return;
        }
        self.acting = true;
        self.moving = false;
        self.note = None;
        cx.notify();
        let computer = self.computer_name(cx);
        let moved = self.hub.update(cx, |hub, cx| hub.call(&self.computer, Request::SetTaskStatus { company: self.company.clone(), task: self.id.clone(), from, to: to.into(), shown }, cx));
        cx.spawn(async move |this, cx| {
            let moved = moved.await;
            // The page stays pressed until it has been read again, so a second tap can't act
            // on what the move left behind.
            let Ok(refreshed) = this.update(cx, |this, cx| {
                this.note = Some(match moved {
                    Ok(_) => format!("Moved to {}.", status_name(to)),
                    Err(why) => why.words(&computer),
                });
                this.refresh(cx)
            }) else { return };
            refreshed.await;
            this.update(cx, |this, cx| {
                this.acting = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Start: its bot's run on it, with the computer's checks (paused, budget, folder access).
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.acting || !self.settled() {
            return;
        }
        let Some(detail) = &self.detail else { return };
        let Some(bot) = detail.task.bot_id.clone() else { return };
        let (title, body, project_id) = (detail.task.title.clone(), detail.task.body.clone(), detail.task.project_id.clone());
        let name = detail.task.bot.clone().unwrap_or_default();
        self.acting = true;
        self.note = None;
        cx.notify();
        let computer = self.computer_name(cx);
        let started = self.hub.update(cx, |hub, cx| hub.call(&self.computer, Request::StartWork { company: self.company.clone(), task: self.id.clone(), bot, title, body, project_id }, cx));
        cx.spawn(async move |this, cx| {
            let started = started.await;
            let Ok(refreshed) = this.update(cx, |this, cx| {
                this.note = Some(match started {
                    Ok(_) => format!("{name} started on it."),
                    Err(why) => format!("{name} didn’t start: {}", why.words(&computer)),
                });
                this.refresh(cx)
            }) else { return };
            refreshed.await;
            this.update(cx, |this, cx| {
                this.acting = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The status picker: every status but the one it has. Discarding stays on the computer.
    fn status_sheet(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let detail = self.detail.as_ref()?;
        crate::probe::over("task-status");
        let me = cx.entity().downgrade();
        let close = me.clone();
        let from = self.picked.as_ref().map(|(from, _)| from.clone()).unwrap_or_else(|| detail.task.status.clone());
        let mut sheet = crate::ios::action_sheet::ActionSheet::new("task-status", self.moving).message(format!("Move {}", detail.task.id));
        for to in ["todo", "doing", "review", "done"] {
            if to == from {
                continue;
            }
            let me = me.clone();
            sheet = sheet.action(status_name(to), move |_, cx| {
                me.update(cx, |this, cx| this.move_to(to, cx)).ok();
            });
        }
        let sheet = sheet.cancel_label("Cancel").on_dismiss(move |_, cx| {
            close
                .update(cx, |this, cx| {
                    this.moving = false;
                    this.picked = None;
                    cx.notify();
                })
                .ok();
        });
        Some(style::overlay(window, sheet))
    }

    /// The bar at the bottom: Make a channel while it has none, and where other changes happen.
    pub fn bottom(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail) = self.detail.clone() else { return div().into_any_element() };
        let foot = div().text_size(px(13.0)).line_height(px(18.0)).text_color(rgb(FAINT)).text_center().child(crate::probe::noted("Discarding, and approving work that merges, happen on a computer."));
        let mut bar = div().flex_none().flex().flex_col().gap(px(9.0)).px(px(16.0)).pt(px(14.0)).pb(px(42.0)).border_t_1().border_color(rgb(0x1A1A1C)).bg(rgb(style::PAGE));
        if detail.channel.is_none() {
            let name = detail.channel_name.clone();
            let input = self.name.clone();
            bar = bar.child(
                crate::ios::button::Button::new("make-channel", "Make a channel")
                    .icon(icons::HASH)
                    .style(crate::ios::button::ButtonStyle::Bordered)
                    .size(crate::ios::button::ButtonSize::Large)
                    .grow(true)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        input.update(cx, |input, cx| input.set_text(name.clone(), window, cx));
                        this.making = true;
                        this.sheet_error = None;
                        cx.notify();
                    })),
            );
        }
        // Start, for a To do task with a bot, on a computer that takes it from a phone.
        // Its words could hide what the bot is told: then it starts only from the computer.
        let hidden = style::hides_anything(&detail.task.title) || style::hides_anything(&detail.task.body);
        if hidden && detail.task.status == "todo" {
            bar = bar.child(div().text_size(px(14.0)).line_height(px(20.0)).text_color(rgb(ATTENTION)).text_center().child(crate::probe::noted("Its words have characters that don’t show as themselves, drawn as their codes above. Start it on your computer.")));
        }
        if !hidden && detail.task.status == "todo" && detail.task.bot_id.is_some() && self.can_change(cx) {
            let name = detail.task.bot.clone().unwrap_or_default();
            bar = bar.child(
                crate::ios::button::Button::new("start", format!("Start {name}"))
                    .style(crate::ios::button::ButtonStyle::Filled)
                    .tint(style::color(ATTENTION))
                    .size(crate::ios::button::ButtonSize::Large)
                    .grow(true)
                    .disabled(self.acting)
                    .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
            );
        }
        if let Some(note) = self.note.clone() {
            bar = bar.child(div().text_size(px(14.0)).line_height(px(20.0)).text_color(rgb(SOFT)).text_center().child(crate::probe::noted(note)));
        }
        let sheet = self.channel_sheet(&detail, window, cx);
        let status = if self.moving { self.status_sheet(window, cx) } else { None };
        bar.child(foot).child(sheet).children(status).into_any_element()
    }

    /// Make a channel (`v1-taskch-1-make`): its name, who is in it, and who answers.
    fn channel_sheet(&mut self, detail: &TaskDetail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let names: Vec<String> = detail.bots.iter().map(|bot| bot.name.clone()).collect();
        let mut members = style::group().child(member_row("You", None, None, true));
        for bot in &detail.bots {
            let portrait = self.hub.update(cx, |hub, cx| hub.portrait(&self.computer, &self.company, &bot.id, cx));
            members = members.child(member_row(&bot.name, portrait, Some(format!("On {}", detail.task.id)), false));
        }
        let answer = if names.is_empty() {
            format!("Linked to {}.", detail.task.id)
        } else {
            format!("Linked to {}. Posts with no @-mention go to {}.", detail.task.id, style::and_list(&names))
        };
        if self.making {
            crate::probe::over("make-channel");
            crate::probe::say("Make a channel");
            crate::probe::say(&answer);
        }
        let me = cx.entity().downgrade();
        let close = me.clone();
        let make = me.clone();
        let sheet = Sheet::new("make-channel-sheet", self.making)
            .detents([Detent::Large])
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
                            .child(div().flex_1().text_size(px(20.0)).font_weight(FontWeight::BOLD).child("Make a channel"))
                            .child(style::bar_button("close-make", icons::X).on_click(move |_, _, cx| {
                                close
                                    .update(cx, |this, cx| {
                                        this.making = false;
                                        cx.notify();
                                    })
                                    .ok();
                            })),
                    )
                    .child(
                        div()
                            .px(px(16.0))
                            .pt(px(8.0))
                            .flex()
                            .flex_col()
                            .gap(px(18.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(div().text_size(px(13.0)).text_color(rgb(FAINT)).child("Name"))
                                    .child(
                                        div()
                                            .h(px(48.0))
                                            .px(px(14.0))
                                            .rounded(px(12.0))
                                            .border_1()
                                            .border_color(rgb(style::FIELD_EDGE))
                                            .bg(rgb(style::CARD))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(div().text_size(px(16.0)).text_color(rgb(FAINT)).child("#"))
                                            .child(div().flex_1().min_w_0().child(self.name.clone()))
                                            .children(crate::probe::target(|| "channel-name")),
                                    ),
                            )
                            .child(div().flex().flex_col().gap(px(6.0)).child(div().text_size(px(13.0)).text_color(rgb(FAINT)).child("Members")).child(members).child(div().px(px(4.0)).text_size(px(13.0)).line_height(px(18.0)).text_color(rgb(FAINT)).child(answer)))
                            .children(self.sheet_error.clone().map(|why| div().text_size(px(14.0)).text_color(rgb(BAD)).child(why)))
                            .child(
                                crate::ios::button::Button::new("make-channel-go", if self.busy { "Making" } else { "Make channel" })
                                    .style(crate::ios::button::ButtonStyle::Filled)
                                    .tint(style::color(ATTENTION))
                                    .size(crate::ios::button::ButtonSize::Large)
                                    .grow(true)
                                    .on_click(move |_, _, cx| {
                                        make.update(cx, |this, cx| this.make_channel(cx)).ok();
                                    }),
                            ),
                    ),
            )
            .on_dismiss(move |_, cx| {
                me.update(cx, |this, cx| {
                    this.making = false;
                    cx.notify();
                })
                .ok();
            });
        style::overlay(window, sheet)
    }
}

/// A member in the Make a channel sheet, checked: who will be in it.
fn member_row(name: &str, portrait: Option<std::sync::Arc<gpui::Image>>, line: Option<String>, you: bool) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .min_h(px(52.0))
        .px(px(14.0))
        .border_b_1()
        .border_color(rgb(CARD_EDGE))
        .child(if you { you_mark(28.0) } else { style::face(name, portrait, 28.0) })
        .child(div().flex_1().min_w_0().text_size(px(16.0)).child(name.to_string()).children(line.map(|line| div().text_size(px(13.0)).text_color(rgb(FAINT)).child(line))))
        .child(icon(icons::CHECK).size(px(18.0)).text_color(rgb(ATTENTION)))
}

/// You, as the app shows you: the glowing dot (`.you`), never a fox.
fn you_mark(size: f32) -> gpui::Div {
    div().flex_none().size(px(size)).rounded_full().bg(rgb(0xFFC28C)).border(px(size * 0.22)).border_color(rgb(0x8A4A22))
}

impl Render for TaskPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::probe::page("task");
        let mut page = div().flex().flex_col().px(px(16.0)).pt(px(8.0)).pb(px(24.0)).gap(px(14.0));
        if let Some(error) = self.error.clone() {
            page = page.child(div().text_size(px(14.0)).text_color(rgb(BAD)).child(crate::probe::noted(error)));
        }
        let Some(detail) = self.detail.clone() else { return page };
        let task = &detail.task;
        let label = |text: &str| div().w(px(96.0)).flex_none().text_color(rgb(FAINT)).child(text.to_string());
        let kv = |name: &str, value: AnyElement| div().flex().items_center().gap(px(10.0)).min_h(px(24.0)).text_size(px(15.0)).child(label(name)).child(value);
        let made_by = (!detail.made_by.is_empty()).then(|| div().child(detail.made_by.clone()).into_any_element());
        // The status opens the picker, where the computer takes moves from a phone.
        let status = if self.can_change(cx) {
            div()
                .id("task-status")
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .child(status_pill(&task.status))
                .child(icon(icons::CHEVRON_DOWN).size(px(14.0)).text_color(rgb(FAINT)))
                .children(crate::probe::target(|| "task-status"))
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.settled() && !this.acting
                        && let Some(detail) = &this.detail
                    {
                        this.picked = Some((detail.task.status.clone(), loomfox_link::view::ShownTask::from(&detail.task)));
                        this.moving = true;
                        cx.notify();
                    }
                }))
                .into_any_element()
        } else {
            status_pill(&task.status).into_any_element()
        };
        page = page
            .child({
                // Its id in grey, then its title, wrapping as one line of text.
                // Drawn with every character that doesn't print as itself shown as its code.
                let text = crate::probe::noted(format!("{} {}", task.id, style::visible(&task.title)));
                let grey = gpui::HighlightStyle { color: Some(style::color(FAINT)), ..Default::default() };
                div().w_full().text_size(px(26.0)).line_height(px(32.0)).font_weight(FontWeight::BOLD).child(gpui::StyledText::new(text).with_highlights([(0..task.id.len(), grey)]))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(kv("Status", status))
                    .child(kv("Project", div().flex().items_center().gap(px(8.0)).child(icon(icons::FOLDER).size(px(16.0)).text_color(rgb(MUTED))).child(task.project.clone()).into_any_element()))
                    .children(made_by.map(|made_by| kv("Made by", made_by))),
            );
        if !task.body.trim().is_empty() {
            page = page.child(div().text_size(px(16.0)).line_height(px(23.0)).text_color(rgb(style::BODY)).child(crate::probe::noted(style::visible(task.body.trim()))));
        }
        if let Some(channel) = detail.channel.clone() {
            let archived = channel.archived.is_some();
            let open = channel.clone();
            page = page.child(
                style::group().child(
                    div()
                        .id("task-channel")
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .min_h(px(56.0))
                        .px(px(14.0))
                        .cursor_pointer()
                        .child(icon(icons::HASH).size(px(18.0)).text_color(rgb(MUTED)))
                        .child(div().flex_1().min_w_0().child(div().truncate().text_size(px(16.0)).child(crate::probe::noted(channel.name.clone()))).child(div().text_size(px(13.0)).text_color(rgb(FAINT)).child(crate::probe::noted(if archived { "This task’s channel · archived" } else { "This task’s channel" }))))
                        .child(icon(icons::CHEVRON_RIGHT).size(px(16.0)).text_color(rgb(FAINT)))
                        .children(crate::probe::target(|| "task-channel"))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_channel(open.clone(), cx))),
                ),
            );
            if channel.offer_archive && !archived {
                let name = channel.name.clone();
                page = page.child(
                    div()
                        .rounded(px(16.0))
                        .border_1()
                        .border_color(rgb(0x2F2F33))
                        .bg(rgb(0x161618))
                        .p(px(14.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().flex_1().text_size(px(14.5)).line_height(px(20.0)).text_color(rgb(SOFT)).child(format!("{} is done. Archive its channel?", task.id)))
                        .child(
                            div()
                                .id("archive-task-channel")
                                .h(px(36.0))
                                .px(px(14.0))
                                .rounded_full()
                                .border_1()
                                .border_color(rgb(0x3A3A3D))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Archive")
                                .on_click(cx.listener(move |this, _, _, cx| this.archive_channel(name.clone(), cx))),
                        ),
                );
            }
        }
        if !detail.bots.is_empty() {
            let mut bots = style::group();
            for (ix, bot) in detail.bots.iter().enumerate() {
                let portrait = self.hub.update(cx, |hub, cx| hub.portrait(&self.computer, &self.company, &bot.id, cx));
                let (state, tint) = match (task.status.as_str(), bot.working) {
                    ("done", _) => ("Done", DONE),
                    (_, true) => ("Working", DOING),
                    _ => ("Idle", MUTED),
                };
                let line = [bot.agent.as_str(), bot.part.as_str()].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(" · ");
                bots = bots.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .min_h(px(60.0))
                        .px(px(14.0))
                        .when(ix > 0, |this| this.border_t_1().border_color(rgb(CARD_EDGE)))
                        .child(style::face(&bot.name, portrait, 32.0))
                        .child(div().flex_1().min_w_0().text_size(px(16.0)).child(crate::probe::noted(bot.name.clone())).child(div().truncate().text_size(px(13.0)).text_color(rgb(FAINT)).child(line)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(tint))
                                .when(bot.working && task.status != "done", |this| this.child(crate::ios::activity_indicator::ActivityIndicator::new().color(style::color(DOING))))
                                .child(state),
                        ),
                );
            }
            page = page.child(heading_in("Bots on it")).child(bots);
        }
        if !detail.steps.is_empty() {
            let working = detail.bots.iter().any(|bot| bot.working) && task.status == "doing";
            let mut steps = div().flex().flex_col().gap(px(10.0));
            for (ix, step) in detail.steps.iter().enumerate() {
                let current = ix == 0 && working;
                steps = steps.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .text_size(px(14.5))
                        .line_height(px(20.0))
                        .text_color(rgb(if current { TEXT } else { SOFT }))
                        .when(current, |this| this.font_weight(FontWeight::MEDIUM))
                        .child(div().w(px(18.0)).pt(px(2.0)).flex().justify_center().child(if current {
                            crate::ios::activity_indicator::ActivityIndicator::new().color(style::color(ATTENTION)).into_any_element()
                        } else {
                            icon(icons::CHECK).size(px(14.0)).text_color(rgb(FAINT)).into_any_element()
                        }))
                        .child(
                            div()
                                .flex_1()
                                .child(format!("{} · {}", step.text, style::clock(&step.at)))
                                // The bot's own words, apart and quoted as theirs.
                                .when(!step.words.is_empty(), |this| this.child(div().mt(px(2.0)).text_color(rgb(FAINT)).child(format!("“{}”", style::visible(&step.words))))),
                        ),
                );
            }
            page = page.child(heading_in("Latest steps")).child(steps);
        }
        page
    }
}

/// A heading inside a page's padding (`.h2s`).
fn heading_in(text: &str) -> gpui::Div {
    crate::probe::say(text);
    div().pt(px(8.0)).text_size(px(19.0)).line_height(px(24.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(text.to_string())
}

/// The archived channels (`v1-taskch-6-archived`): read one, or delete it for good
/// (`v1-taskch-7-delete`).
pub struct ArchivedPage {
    hub: Entity<Hub>,
    stack: WeakEntity<NavStack>,
    computer: String,
    company: String,
    bots: Vec<BotView>,
    channels: Vec<ChannelView>,
    deleting: Option<ChannelView>,
    error: Option<String>,
    _poll: Task<()>,
}

impl ArchivedPage {
    pub fn new(hub: Entity<Hub>, stack: WeakEntity<NavStack>, computer: String, company: String, bots: Vec<BotView>, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let Ok(asked) = this.update(cx, |this, cx| this.refresh(cx)) else { break };
                asked.await;
                cx.background_executor().timer(POLL).await;
            }
        });
        Self { hub, stack, computer, company, bots, channels: Vec::new(), deleting: None, error: None, _poll: poll }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let archived = self.hub.update(cx, |hub, cx| hub.ask::<Vec<ChannelView>>(&self.computer, Request::Archived { company: self.company.clone() }, cx));
        cx.spawn(async move |this, cx| {
            if let Ok(archived) = archived.await {
                this.update(cx, |this, cx| {
                    if archived != this.channels {
                        this.channels = archived;
                        cx.notify();
                    }
                })
                .ok();
            }
        })
    }

    fn delete(&mut self, channel: String, cx: &mut Context<Self>) {
        let name = self.hub.read(cx).computer(&self.computer).map(|each| each.paired.name.clone()).unwrap_or_default();
        let done = self.hub.update(cx, |hub, cx| hub.call(&self.computer, Request::DeleteChannel { company: self.company.clone(), channel }, cx));
        cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |this, cx| {
                this.deleting = None;
                if let Err(why) = done {
                    this.error = Some(why.words(&name));
                }
                this.refresh(cx).detach();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for ArchivedPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::probe::page("archived");
        if self.deleting.is_some() {
            crate::probe::over("delete-dialog");
        }
        let mut page = div().flex().flex_col().pb(px(24.0)).child(div().px(px(16.0)).pb(px(8.0)).text_size(px(13.0)).line_height(px(18.0)).text_color(rgb(FAINT)).child("Archived channels are read-only. Tap one to read it."));
        if let Some(error) = self.error.clone() {
            page = page.child(div().px(px(16.0)).pb(px(8.0)).text_size(px(14.0)).text_color(rgb(BAD)).child(error));
        }
        for (ix, channel) in self.channels.iter().enumerate() {
            let when = channel.archived.as_deref().map(style::day).unwrap_or_default();
            let line = match &channel.task {
                Some(task) => format!("{} · archived {}", task.id, when),
                None => format!("Archived {when}"),
            };
            let (open, delete) = (channel.clone(), channel.clone());
            let (hub, stack, bots, computer, company) = (self.hub.clone(), self.stack.clone(), self.bots.clone(), self.computer.clone(), self.company.clone());
            page = page.when(ix > 0, |this| this.child(div().h(px(1.0)).ml(px(76.0)).bg(rgb(0x1F1F22)))).child(
                div()
                    .id(SharedString::from(format!("archived-{}", channel.name)))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(16.0))
                    .py(px(10.0))
                    .min_h(px(70.0))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_none()
                            .size(px(48.0))
                            .rounded(px(12.0))
                            .bg(rgb(0x1C1C1F))
                            .border_1()
                            .border_color(rgb(style::FIELD_EDGE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(21.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(MUTED))
                            .child("#"),
                    )
                    .child(div().flex_1().min_w_0().child(div().truncate().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child(crate::probe::noted(channel.name.clone()))).child(div().truncate().text_size(px(14.5)).text_color(rgb(MUTED)).child(crate::probe::noted(line))))
                    .children(crate::probe::target(|| format!("archived-{}", channel.name)))
                    .child(
                        div()
                            .id(SharedString::from(format!("delete-{}", channel.name)))
                            .h(px(34.0))
                            .px(px(12.0))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(BAD))
                            .child("Delete")
                            .children(crate::probe::target(|| format!("delete-{}", channel.name)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.deleting = Some(delete.clone());
                                cx.notify();
                            })),
                    )
                    .on_click(move |_, _, cx| push_thread(&stack, &hub, computer.clone(), company.clone(), Talk::Channel(open.clone()), bots.clone(), cx)),
            );
        }
        let deleting = self.deleting.clone();
        let title = deleting.as_ref().map(|channel| format!("Delete #{}?", channel.name)).unwrap_or_default();
        let message = deleting
            .as_ref()
            .map(|channel| {
                let count = if channel.count == 1 { "Its one message is".to_string() } else { format!("Its {} messages are", channel.count) };
                let task = channel.task.as_ref().map(|task| format!(" {} and its task chat stay as they are.", task.id)).unwrap_or_default();
                format!("{count} erased for good. This can’t be undone.{task}")
            })
            .unwrap_or_default();
        let me = cx.entity().downgrade();
        let close = me.clone();
        let alert = Alert::new("delete-channel", deleting.is_some(), title)
            .message(message)
            .button("Delete for good", AlertRole::Destructive, move |_, cx: &mut App| {
                me.update(cx, |this, cx| {
                    if let Some(channel) = this.deleting.clone() {
                        this.delete(channel.name, cx);
                    }
                })
                .ok();
            })
            .cancel("Cancel")
            .on_dismiss(move |_, cx| {
                close
                    .update(cx, |this, cx| {
                        this.deleting = None;
                        cx.notify();
                    })
                    .ok();
            });
        page.child(style::overlay(window, alert))
    }
}

/// A status as the picker names it.
fn status_name(status: &str) -> &'static str {
    match status {
        "todo" => "To do",
        "doing" => "Doing",
        "review" => "In review",
        "done" => "Done",
        _ => "Other",
    }
}
