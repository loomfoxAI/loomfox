//! Chats: the company's channels and your DMs with its bots, and each conversation. The canvas
//! boards `mobile/v1-chats-1-list` to `v1-chats-4-mention` and `v1-company-switch`.
//!
//! A channel post that @-mentions nobody goes to every bot the channel's untagged posts go to,
//! which the computer works out: every hired bot when the channel lists none. The composer
//! names them before you send, and narrows to whoever you @-mention.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Context, Entity, Focusable, FontWeight, Render, SharedString, Subscription, Task, WeakEntity, Window, div, prelude::*, px, rgb};
use loomfox_link::proto::Request;
use loomfox_link::view::{BotView, ChannelView, PostView, ProposalView, ProposedTask, Sent, ShownTask, TurnView};

use crate::icons::{self, icon};
use crate::ios::nav_stack::{NavPage, NavStack};
use crate::remote::{Asked, Hub, read_key};
use crate::style::{self, ATTENTION, BUTTON, CARD, DOING, FAINT, FIELD_EDGE, MUTED, ON_ATTENTION, PAGE, TEXT};
use crate::ui::input::{InputEvent, TextInput};

/// How often an open list or conversation asks again.
const POLL: Duration = Duration::from_secs(3);

/// How long a proposal card stays put before it takes a press, as on Needs you cards: a tap that
/// lands just as a card appears, moves or turns made was meant for something else.
const SETTLE: Duration = Duration::from_millis(500);

/// The revision whose computer checks what Make and Start were shown.
const CHECKS_SHOWN: u32 = 4;

/// The most messages a conversation reads.
const READ: usize = 100;

/// The company's channels and bots, as last read.
#[derive(Default, Clone)]
pub struct Lists {
    pub channels: Vec<ChannelView>,
    pub bots: Vec<BotView>,
    /// How many channels are archived.
    pub archived: usize,
    /// Which computer and company they are of.
    pub of: Option<(String, String)>,
}

/// The Chats tab's first page.
pub struct ChatsPage {
    hub: Entity<Hub>,
    stack: WeakEntity<NavStack>,
    search: Entity<TextInput>,
    query: String,
    lists: Lists,
    error: Option<String>,
    _poll: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl ChatsPage {
    pub fn new(hub: Entity<Hub>, stack: WeakEntity<NavStack>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(cx).placeholder("Search").font_size(px(16.0)).bare());
        let subscriptions = vec![
            cx.observe(&hub, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change(text) = event {
                    this.query = text.trim().to_lowercase();
                    cx.notify();
                }
            }),
        ];
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let Ok(asked) = this.update(cx, |this, cx| this.refresh(cx)) else { break };
                asked.await;
                cx.background_executor().timer(POLL).await;
            }
        });
        Self { hub, stack, search, query: String::new(), lists: Lists::default(), error: None, _poll: poll, _subscriptions: subscriptions }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let Some((computer, company)) = self.hub.read(cx).current().map(|(computer, company)| (computer, company.key)) else { return Task::ready(()) };
        let name = self.hub.read(cx).computer(&computer).map(|each| each.paired.name.clone()).unwrap_or_default();
        let channels = self.hub.update(cx, |hub, cx| hub.ask::<Vec<ChannelView>>(&computer, Request::Channels { company: company.clone() }, cx));
        let bots = self.hub.update(cx, |hub, cx| hub.ask::<Vec<BotView>>(&computer, Request::Bots { company: company.clone() }, cx));
        let archived = self.hub.update(cx, |hub, cx| hub.ask::<Vec<ChannelView>>(&computer, Request::Archived { company: company.clone() }, cx));
        cx.spawn(async move |this, cx| {
            let (channels, bots) = (channels.await, bots.await);
            let archived = archived.await.map(|archived| archived.len()).unwrap_or(0);
            this.update(cx, |this, cx| {
                match (channels, bots) {
                    (Ok(channels), Ok(bots)) => {
                        let lists = Lists { channels, bots, archived, of: Some((computer, company)) };
                        if this.lists.of != lists.of || this.lists.channels != lists.channels || this.lists.bots != lists.bots || this.lists.archived != lists.archived {
                            this.lists = lists;
                            cx.notify();
                        }
                        this.error = None;
                    },
                    (Err(why), _) | (_, Err(why)) => {
                        // Unreachable shows on Needs you and in Settings; say it here too.
                        if !matches!(why, Asked::Unreachable) || this.lists.of.is_none() {
                            this.error = Some(why.words(&name));
                            cx.notify();
                        }
                    },
                }
            })
            .ok();
        })
    }

    fn open_channel(&mut self, channel: ChannelView, cx: &mut Context<Self>) {
        let Some((computer, company)) = self.lists.of.clone() else { return };
        let bots = self.lists.bots.clone();
        push_thread(&self.stack, &self.hub, computer, company, Talk::Channel(channel), bots, cx);
    }

    fn open_archived(&mut self, cx: &mut Context<Self>) {
        let (Some((computer, company)), Some(stack)) = (self.lists.of.clone(), self.stack.upgrade()) else { return };
        let bots = self.lists.bots.clone();
        let page = cx.new(|cx| crate::tasks::ArchivedPage::new(self.hub.clone(), self.stack.clone(), computer, company, bots, cx));
        stack.update(cx, |stack, cx| stack.push(NavPage::new("Archived", page).large_title(true), cx));
    }

    fn open_dm(&mut self, bot: BotView, cx: &mut Context<Self>) {
        let Some((computer, company)) = self.lists.of.clone() else { return };
        let bots = self.lists.bots.clone();
        push_thread(&self.stack, &self.hub, computer, company, Talk::Dm(bot), bots, cx);
    }

    fn row(&self, id: SharedString, art: AnyElement, name: String, when: String, line: AnyElement, unread: usize) -> gpui::Stateful<gpui::Div> {
        crate::probe::say(&name);
        div()
            .children(crate::probe::target(|| id.clone()))
            .id(id)
            .flex()
            .items_center()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(10.0))
            .min_h(px(70.0))
            .cursor_pointer()
            .child(art)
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
                            .items_baseline()
                            .gap(px(8.0))
                            .child(div().flex_1().min_w_0().truncate().text_size(px(16.0)).line_height(px(21.0)).font_weight(FontWeight::SEMIBOLD).child(name))
                            .child(div().flex_none().text_size(px(13.0)).text_color(rgb(FAINT)).child(when)),
                    )
                    .child(div().flex().items_center().gap(px(8.0)).min_w_0().child(div().flex_1().min_w_0().child(line)).children((unread > 0).then(|| badge(unread)))),
            )
    }
}

/// The orange count on a row or tab (`.ub`).
pub fn badge(count: usize) -> gpui::Div {
    div()
        .flex_none()
        .min_w(px(20.0))
        .h(px(20.0))
        .px(px(6.0))
        .rounded_full()
        .bg(rgb(ATTENTION))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.0))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(ON_ATTENTION))
        .child(count.to_string())
}

/// A channel's square with its #.
fn hash_tile(size: f32) -> gpui::Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size / 4.0))
        .bg(rgb(0x1C1C1F))
        .border_1()
        .border_color(rgb(FIELD_EDGE))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.44))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .child("#")
}

/// A grey preview line, cut to one line.
fn preview(text: String) -> AnyElement {
    div().truncate().text_size(px(14.5)).line_height(px(20.0)).text_color(rgb(MUTED)).child(text.replace('\n', " ")).into_any_element()
}

/// A bot working now: the turning ring and what on (`.sl.run`).
fn working_line(on: &str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(DOING))
        .child(crate::ios::activity_indicator::ActivityIndicator::new().color(style::color(DOING)))
        .child(div().truncate().child(if on.is_empty() { "Working".to_string() } else { format!("Working on {on}") }))
        .into_any_element()
}

impl Render for ChatsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::probe::page("chats");
        let query = self.query.clone();
        let matches = |name: &str| query.is_empty() || name.to_lowercase().contains(&query);
        let heading = |text: &str| div().px(px(16.0)).pt(px(18.0)).pb(px(6.0)).text_size(px(19.0)).line_height(px(24.0)).font_weight(FontWeight::SEMIBOLD).child(crate::probe::noted(text).to_string());
        let sep = || div().h(px(1.0)).ml(px(76.0)).bg(rgb(0x1F1F22));
        let mut page = div().flex().flex_col().pb(px(24.0)).child(
            div()
                .mx(px(16.0))
                .mt(px(8.0))
                .h(px(36.0))
                .rounded(px(11.0))
                .bg(rgb(BUTTON))
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .child(icon(icons::SEARCH).size(px(16.0)).text_color(rgb(FAINT)))
                .child(div().flex_1().min_w_0().child(self.search.clone())),
        );
        if let Some(error) = self.error.clone() {
            page = page.child(div().px(px(16.0)).pt(px(12.0)).text_size(px(14.0)).text_color(rgb(style::BAD)).child(error));
        }
        let Some((computer, company)) = self.lists.of.clone() else { return page };
        let channels: Vec<ChannelView> = self.lists.channels.iter().filter(|channel| matches(&channel.name)).cloned().collect();
        let bots: Vec<BotView> = self.lists.bots.iter().filter(|bot| matches(&bot.name)).cloned().collect();
        if !channels.is_empty() {
            page = page.child(heading("Channels"));
        }
        for (ix, channel) in channels.into_iter().enumerate() {
            let key = read_key(&computer, &company, &format!("#{}", channel.name));
            let unread = self.hub.update(cx, |hub, _| hub.unread(&key, &channel.arrivals));
            let (when, line) = match &channel.last {
                Some(post) if post.by == NOTE => (style::ago(&post.at), post.text.clone()),
                Some(post) => (style::ago(&post.at), format!("{}: {}", if post.mine() { "You" } else { &post.by_name }, post.text)),
                None => (String::new(), channel.purpose.clone()),
            };
            let open = channel.clone();
            page = page
                .when(ix > 0, |this| this.child(sep()))
                .child(self.row(format!("channel-{}", channel.name).into(), hash_tile(48.0).into_any_element(), channel.name.clone(), when, preview(line), unread).on_click(cx.listener(move |this, _, _, cx| this.open_channel(open.clone(), cx))));
        }
        if self.lists.archived > 0 && query.is_empty() {
            page = page.child(sep()).child(
                div()
                    .id("archived")
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .min_h(px(44.0))
                    .px(px(16.0))
                    .cursor_pointer()
                    .text_size(px(15.0))
                    .text_color(rgb(MUTED))
                    .child(icon(icons::ARCHIVE).size(px(18.0)).text_color(rgb(MUTED)))
                    .child(div().flex_1().child("Archived"))
                    .child(self.lists.archived.to_string())
                    .children(crate::probe::target(|| "archived"))
                    .child(icon(icons::CHEVRON_RIGHT).size(px(16.0)).text_color(rgb(FAINT)))
                    .on_click(cx.listener(|this, _, _, cx| this.open_archived(cx))),
            );
        }
        if !bots.is_empty() {
            page = page.child(heading("Direct messages"));
        }
        for (ix, bot) in bots.into_iter().enumerate() {
            let key = read_key(&computer, &company, &format!("@{}", bot.id));
            let unread = self.hub.update(cx, |hub, _| hub.unread(&key, &bot.arrivals));
            let portrait = self.hub.update(cx, |hub, cx| hub.portrait(&computer, &company, &bot.id, cx));
            let when = bot.last.as_ref().map(|turn| style::ago(&turn.at)).unwrap_or_default();
            let line = match (&bot.working, &bot.last) {
                (Some(on), _) => working_line(on),
                (None, Some(turn)) => preview(if turn.mine() { format!("You: {}", turn.text) } else { turn.text.clone() }),
                (None, None) => preview(if bot.role.is_empty() { bot.agent.clone() } else { bot.role.clone() }),
            };
            let open = bot.clone();
            page = page
                .when(ix > 0, |this| this.child(sep()))
                .child(self.row(format!("dm-{}", bot.id).into(), style::face(&bot.name, portrait, 48.0).into_any_element(), bot.name.clone(), when, line, unread).on_click(cx.listener(move |this, _, _, cx| this.open_dm(open.clone(), cx))));
        }
        page
    }
}

/// Who is in a channel: its members by name ("You, Mira and Reed"), else every bot an untagged
/// post goes to ("You and 4 bots").
pub fn members_line(channel: &ChannelView) -> String {
    if !channel.members.is_empty() && channel.answers.len() <= 3 {
        let mut names = vec!["You".to_string()];
        names.extend(channel.answers.iter().cloned());
        return style::and_list(&names);
    }
    let bots = channel.answers.len().max(channel.members.len());
    format!("You and {bots} {}", if bots == 1 { "bot" } else { "bots" })
}

/// "In To do" as it reads after a name: "in To do".
fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_lowercase().chain(chars).collect()).unwrap_or_default()
}

/// The card's filled button (`.kpb`).
fn primary_button(id: String, label: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    crate::probe::say(&label);
    div()
        .children(crate::probe::target(|| id.clone()))
        .id(SharedString::from(id))
        .h(px(36.0))
        .px(px(16.0))
        .rounded_full()
        .bg(rgb(ATTENTION))
        .flex()
        .items_center()
        .cursor_pointer()
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(ON_ATTENTION))
        .child(label)
}

/// The card's outlined button (`.kgb`).
fn ghost_button(id: String, label: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    crate::probe::say(&label);
    div()
        .children(crate::probe::target(|| id.clone()))
        .id(SharedString::from(id))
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
        .text_color(rgb(TEXT))
        .child(label)
}

/// A row's Start (`.ksb`).
fn small_button(id: String, label: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
    ghost_button(id, label).ml_auto().flex_none().h(px(30.0)).px(px(12.0)).text_size(px(12.5))
}

/// Who a conversation is with.
#[derive(Clone)]
pub enum Talk {
    Channel(ChannelView),
    Dm(BotView),
}

/// Opens a conversation on `stack`.
pub fn push_thread(stack: &WeakEntity<NavStack>, hub: &Entity<Hub>, computer: String, company: String, talk: Talk, bots: Vec<BotView>, cx: &mut App) {
    let Some(stack) = stack.upgrade() else { return };
    let title = match &talk {
        Talk::Channel(channel) => format!("#{}", channel.name),
        Talk::Dm(bot) => bot.name.clone(),
    };
    let task_channel = matches!(&talk, Talk::Channel(channel) if channel.task.is_some() && channel.archived.is_none());
    let weak = stack.downgrade();
    let page = cx.new(|cx| Thread::new(hub.clone(), weak, computer, company, talk, bots, cx));
    let (heading, footer, more) = (page.clone(), page.clone(), page.clone());
    let mut nav = NavPage::new(title, page)
        .heading(move |_, cx| heading.update(cx, |page, cx| page.heading(cx)))
        .footer(move |window, cx| footer.update(cx, |page, cx| page.composer(window, cx)));
    if task_channel {
        nav = nav.trailing(move |_, _| {
            let more = more.clone();
            style::bar_button("channel-more", icons::ELLIPSIS)
                .on_click(move |_, _, cx| {
                    more.update(cx, |page, cx| {
                        page.menu = true;
                        cx.notify();
                    })
                })
                .into_any_element()
        });
    }
    stack.update(cx, |stack, cx| stack.push(nav, cx));
}

/// One message as a conversation shows it.
/// Who a note from Loomfox itself is by (why a bot wasn't woken, a folder it needs your OK
/// for). Older computers send this id as its name too.
const NOTE: &str = "loomfox:note";

struct Line {
    mine: bool,
    who: String,
    who_id: String,
    role: String,
    at: String,
    text: String,
    /// Under your own: who it reached ("4 bots got your message · 9:44").
    reached: Option<String>,
    /// Under a bot's DM answer: the tasks it proposed, or made from it.
    proposal: Option<ProposalView>,
}

/// A channel or a DM, with its composer.
pub struct Thread {
    hub: Entity<Hub>,
    stack: WeakEntity<NavStack>,
    /// The channel's menu (`v1-taskch-5-menu`) is open.
    pub menu: bool,
    computer: String,
    company: String,
    talk: Talk,
    bots: Vec<BotView>,
    posts: Vec<PostView>,
    turns: Vec<TurnView>,
    input: Entity<TextInput>,
    text: String,
    sending: bool,
    /// Sent: the field empties on the next frame (it needs the window).
    clear: bool,
    /// Edit on a proposal: the field takes this, focused, on the next frame.
    prefill: Option<String>,
    /// A proposal's press under way (its card, or a task id), and why the last failed. Kept
    /// until the conversation has been read again after the press.
    pressing: Option<String>,
    /// Each proposal card on screen (by place and time), the fingerprint of what it drew, and
    /// since when it has been so.
    placed: HashMap<String, (String, Instant)>,
    card_error: Option<(String, String)>,
    sent_line: Option<String>,
    error: Option<String>,
    scroll: gpui::ScrollHandle,
    /// The keyboard's height at the last render: while it rises, the newest message stays in
    /// view above the composer.
    lift: gpui::Pixels,
    _poll: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Thread {
    pub fn new(hub: Entity<Hub>, stack: WeakEntity<NavStack>, computer: String, company: String, talk: Talk, bots: Vec<BotView>, cx: &mut Context<Self>) -> Self {
        let placeholder = match &talk {
            Talk::Channel(channel) if channel.task.is_some() => "Message the channel".to_string(),
            Talk::Channel(channel) => format!("Message #{}", channel.name),
            Talk::Dm(bot) => format!("Message {}", bot.name),
        };
        let input = cx.new(|cx| TextInput::new(cx).placeholder(placeholder).font_size(px(16.0)).bare());
        let subscriptions = vec![cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change(text) => {
                this.text = text.to_string();
                cx.notify();
            },
            InputEvent::Submit(_) => this.send(cx),
        })];
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let Ok(asked) = this.update(cx, |this, cx| this.refresh(cx)) else { break };
                asked.await;
                cx.background_executor().timer(POLL).await;
            }
        });
        Self {
            hub,
            stack,
            menu: false,
            computer,
            company,
            talk,
            bots,
            posts: Vec::new(),
            turns: Vec::new(),
            input,
            text: String::new(),
            sending: false,
            clear: false,
            prefill: None,
            pressing: None,
            placed: HashMap::new(),
            card_error: None,
            sent_line: None,
            error: None,
            scroll: gpui::ScrollHandle::new(),
            lift: px(0.0),
            _poll: poll,
            _subscriptions: subscriptions,
        }
    }

    fn key(&self) -> String {
        match &self.talk {
            Talk::Channel(channel) => read_key(&self.computer, &self.company, &format!("#{}", channel.name)),
            Talk::Dm(bot) => read_key(&self.computer, &self.company, &format!("@{}", bot.id)),
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let (computer, company) = (self.computer.clone(), self.company.clone());
        match self.talk.clone() {
            Talk::Channel(channel) => {
                let posts = self.hub.update(cx, |hub, cx| hub.ask::<Vec<PostView>>(&computer, Request::Posts { company: company.clone(), channel: channel.name.clone(), limit: READ }, cx));
                let fresh = self.hub.update(cx, |hub, cx| hub.ask::<Vec<ChannelView>>(&computer, Request::Channels { company: company.clone() }, cx));
                cx.spawn(async move |this, cx| {
                    let (posts, fresh) = (posts.await, fresh.await);
                    this.update(cx, |this, cx| {
                        if let Ok(posts) = posts
                            && posts != this.posts
                        {
                            let grew = posts.len() > this.posts.len();
                            this.posts = posts;
                            if grew {
                                this.scroll.scroll_to_bottom();
                            }
                            cx.notify();
                        }
                        if let Ok(fresh) = fresh
                            && let Some(now) = fresh.into_iter().find(|each| each.name == channel.name)
                        {
                            this.talk = Talk::Channel(now);
                        }
                        this.read(cx);
                    })
                    .ok();
                })
            },
            Talk::Dm(bot) => {
                let turns = self.hub.update(cx, |hub, cx| hub.ask::<Vec<TurnView>>(&computer, Request::Dm { company: company.clone(), bot: bot.id.clone(), limit: READ }, cx));
                cx.spawn(async move |this, cx| {
                    if let Ok(turns) = turns.await {
                        this.update(cx, |this, cx| {
                            if turns != this.turns {
                                let grew = turns.len() > this.turns.len();
                                this.turns = turns;
                                if grew {
                                    this.scroll.scroll_to_bottom();
                                }
                                cx.notify();
                            }
                            this.read(cx);
                        })
                        .ok();
                    }
                })
            },
        }
    }

    /// Marks the conversation read while it is open.
    fn read(&mut self, cx: &mut Context<Self>) {
        let arrivals: Vec<u64> = match &self.talk {
            Talk::Channel(channel) => channel.arrivals.clone(),
            Talk::Dm(_) => self.turns.iter().filter(|turn| !turn.mine()).filter_map(|turn| style::parse_time(&turn.at)).collect(),
        };
        let key = self.key();
        self.hub.update(cx, |hub, cx| hub.mark_read(&key, &arrivals, cx));
    }

    /// Who an untagged message goes to, narrowed to the bots it @-mentions.
    fn answerers(&self) -> Vec<(String, String)> {
        let mentioned: Vec<(String, String)> = self
            .bots
            .iter()
            .filter(|bot| {
                let at = format!("@{}", bot.name.to_lowercase());
                let text = self.text.to_lowercase();
                text.match_indices(&at).any(|(ix, _)| !text[ix + at.len()..].starts_with(|c: char| c.is_alphanumeric()))
            })
            .map(|bot| (bot.name.clone(), bot.id.clone()))
            .collect();
        match &self.talk {
            Talk::Dm(bot) => vec![(bot.name.clone(), bot.id.clone())],
            Talk::Channel(_) if !mentioned.is_empty() => mentioned,
            Talk::Channel(channel) => channel.answers.iter().cloned().zip(channel.answer_ids.iter().cloned().chain(std::iter::repeat(String::new()))).collect(),
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.text.trim().to_string();
        if text.is_empty() || self.sending {
            return;
        }
        self.sending = true;
        self.error = None;
        cx.notify();
        let request = match &self.talk {
            Talk::Channel(channel) => Request::Post { company: self.company.clone(), channel: channel.name.clone(), text: text.clone(), thread: None },
            Talk::Dm(bot) => Request::DmSend { company: self.company.clone(), bot: bot.id.clone(), text: text.clone() },
        };
        let name = self.hub.read(cx).computer(&self.computer).map(|each| each.paired.name.clone()).unwrap_or_default();
        let sent = self.hub.update(cx, |hub, cx| hub.call(&self.computer, request, cx));
        cx.spawn(async move |this, cx| {
            let result = sent.await;
            this.update(cx, |this, cx| {
                this.sending = false;
                match result {
                    Ok(value) => {
                        this.clear = true;
                        this.text.clear();
                        // A post's trouble shows in the channel as Loomfox's note; a DM's line here.
                        this.sent_line = serde_json::from_value::<Sent>(value).ok().map(|sent| sent.line).filter(|line| !line.is_empty() && line != "Sent. The bot is answering.");
                        this.refresh(cx).detach();
                    },
                    Err(why) => this.error = Some(why.words(&name)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Make or Start on proposal card `card`: `key` names the press (the card, or the task),
    /// `requests` go in order, and the conversation reads again after; only then can a card be
    /// pressed again. A card that hasn't stayed put for [`SETTLE`] takes no press.
    fn press(&mut self, card: &str, key: String, requests: Vec<Request>, cx: &mut Context<Self>) {
        if self.pressing.is_some() || !self.placed.get(card).is_some_and(|(_, since)| since.elapsed() >= SETTLE) {
            return;
        }
        self.pressing = Some(key.clone());
        self.card_error = None;
        cx.notify();
        let name = self.hub.read(cx).computer(&self.computer).map(|each| each.paired.name.clone()).unwrap_or_default();
        let calls: Vec<_> = requests.into_iter().map(|request| self.hub.update(cx, |hub, cx| hub.call(&self.computer, request, cx))).collect();
        cx.spawn(async move |this, cx| {
            let mut failed = Vec::new();
            for call in calls {
                if let Err(why) = call.await {
                    failed.push(why.words(&name));
                }
            }
            let Ok(read) = this.update(cx, |this, cx| {
                if !failed.is_empty() {
                    this.card_error = Some((key, failed.join(" ")));
                }
                this.refresh(cx)
            }) else {
                return;
            };
            read.await;
            this.update(cx, |this, cx| {
                this.pressing = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The card under a bot's answer `at`, line `ix` (`v1-chats-5-propose`, `v1-chats-6-made`).
    fn proposal_card(&mut self, ix: usize, at: &str, proposal: ProposalView, cx: &mut Context<Self>) -> AnyElement {
        let Talk::Dm(bot) = &self.talk else { return div().into_any_element() };
        let fox = bot.id.clone();
        // Not now is kept by the answer's time and what it proposed: another answer with the
        // same time isn't put away with it.
        let titles: Vec<&str> = proposal.tasks.iter().map(|task| task.title.as_str()).collect();
        let aside_key = read_key(&self.computer, &self.company, &format!("aside|{}|{at}|{}", bot.id, titles.join("\u{1f}")));
        if !proposal.made && self.hub.read(cx).is_aside(&aside_key) {
            return div().into_any_element();
        }
        let card_id = card_key(ix, at);
        // Appeared, moved, or drew anything different: presses wait from now.
        let drawn = proposal.drawn();
        if self.placed.get(&card_id).map(|(was, _)| was) != Some(&drawn) {
            self.placed.insert(card_id.clone(), (drawn, Instant::now()));
        }
        // Only a computer that checks what was shown is offered Make and Start.
        let computer = self.hub.read(cx).computer(&self.computer);
        let checks = computer.and_then(|each| each.revision).is_some_and(|revision| revision >= CHECKS_SHOWN);
        let on = computer.map(|each| each.paired.name.clone()).unwrap_or_default();
        let edge = || div().border_b_1().border_color(rgb(0x1D1D20));
        let pressing = self.pressing.clone();
        let error = self.card_error.as_ref().filter(|(key, _)| *key == card_id || proposal.tasks.iter().any(|task| task.id.as_deref() == Some(key.as_str()))).map(|(_, why)| why.clone());
        let n = proposal.tasks.len();
        let all_todo = proposal.tasks.iter().all(|task| task.line == "In To do");
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(rgb(0x222225))
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(TEXT))
            .when(proposal.made, |this| this.child(icon(icons::CHECK).size(px(13.0)).text_color(rgb(style::DONE))))
            .child(crate::probe::noted(if proposal.made { format!("{n} {} made", if n == 1 { "task" } else { "tasks" }) } else { "Suggested tasks".to_string() }))
            .child(div().ml_auto().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(FAINT)).child(if proposal.made {
                if all_todo { "To do".to_string() } else { String::new() }
            } else {
                n.to_string()
            }));
        let mut card = div().mt(px(8.0)).border_1().border_color(rgb(FIELD_EDGE)).rounded(px(14.0)).bg(rgb(CARD)).overflow_hidden().child(head);
        for task in &proposal.tasks {
            let portrait = self.hub.update(cx, |hub, cx| hub.portrait(&self.computer, &self.company, &task.assignee, cx));
            let who = if proposal.made && !task.line.is_empty() { format!("{} · {}", task.assignee_name, lower_first(&task.line)) } else { task.assignee_name.clone() };
            let starting = task.id.is_some() && pressing.as_deref() == task.id.as_deref();
            card = card.child(
                edge()
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .child(div().mt(px(2.0)).min_w(px(44.0)).text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(rgb(FAINT)).child(task.id.clone().unwrap_or_else(|| "New".into())))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(14.0)).line_height(px(19.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(TEXT)).child(crate::probe::noted(style::visible(&task.title))))
                            // What the bot is told, whole: Make and Start send exactly this back.
                            .when(!task.brief.trim().is_empty(), |this| this.child(div().mt(px(3.0)).text_size(px(13.0)).line_height(px(18.0)).text_color(rgb(MUTED)).child(crate::probe::noted(style::visible(&task.brief)))))
                            .when(!task.waits_for.is_empty(), |this| this.child(div().mt(px(3.0)).text_size(px(13.0)).line_height(px(18.0)).text_color(rgb(MUTED)).child(crate::probe::noted(format!("Waits for: {}", style::visible(&task.waits_for.join(", ")))))))
                            .child(div().mt(px(4.0)).flex().items_center().gap(px(6.0)).text_size(px(12.5)).text_color(rgb(MUTED)).child(style::face(&task.assignee_name, portrait, 16.0)).child(who)),
                    )
                    .when(checks && task.can_start && !hidden(task), |this| {
                        let id = task.id.clone().unwrap_or_default();
                        let card = card_id.clone();
                        let request = Request::StartTask { company: self.company.clone(), bot: fox.clone(), task: id.clone(), shown: ShownTask::from(task) };
                        this.child(
                            small_button(format!("start-{id}"), if starting { "Starting" } else { "Start" })
                                .on_click(cx.listener(move |this, _, _, cx| this.press(&card, id.clone(), vec![request.clone()], cx))),
                        )
                    }),
            );
        }
        let mut actions = div().flex().items_center().gap(px(8.0)).px(px(12.0)).py(px(10.0));
        // A task whose words could hide what the bot is told is made and started on the computer.
        let any_hidden = proposal.tasks.iter().any(hidden);
        if any_hidden {
            card = card.child(div().px(px(12.0)).pt(px(8.0)).text_size(px(12.5)).line_height(px(17.0)).text_color(rgb(style::ATTENTION)).child(crate::probe::noted("A task here has characters that don’t show as themselves, drawn as their codes. Make and start it on your computer.")));
        }
        if !any_hidden && !checks && !proposal.made && proposal.error.is_none() {
            card = card.child(div().px(px(12.0)).py(px(10.0)).text_size(px(12.5)).line_height(px(17.0)).text_color(rgb(FAINT)).child(format!("Update Loomfox on {on} to make these from your phone.")));
        } else if !any_hidden && !proposal.made && error.is_none() && proposal.error.is_none() {
            let making = pressing.as_deref() == Some(card_id.as_str());
            let label = if making { "Making".to_string() } else if n == 1 { "Make the task".to_string() } else { format!("Make {n} tasks") };
            let shown: Vec<ShownTask> = proposal.tasks.iter().map(ShownTask::from).collect();
            let make = Request::MakeTasks { company: self.company.clone(), bot: fox.clone(), turn: at.to_string(), shown };
            let key = card_id.clone();
            actions = actions
                .child(primary_button(format!("make-{card_id}"), label).on_click(cx.listener(move |this, _, _, cx| this.press(&key, key.clone(), vec![make.clone()], cx))))
                // Edit: tell the bot what to change, in the conversation.
                .child(ghost_button(format!("edit-{card_id}"), "Edit").on_click(cx.listener(|this, _, _, cx| {
                    this.prefill = Some("About those tasks: ".into());
                    cx.notify();
                })))
                .child(ghost_button(format!("aside-{card_id}"), "Not now").on_click(cx.listener(move |this, _, _, cx| {
                    this.hub.update(cx, |hub, cx| hub.set_aside(&aside_key, cx));
                })));
            card = card.child(actions).child(div().px(px(12.0)).pb(px(10.0)).text_size(px(12.0)).line_height(px(17.0)).text_color(rgb(FAINT)).child("Making them only adds them to To do. Nothing starts until you press Start."));
        } else if proposal.made && checks {
            let startable: Vec<ProposedTask> = proposal.tasks.iter().filter(|task| task.can_start && !hidden(task) && task.id.is_some()).cloned().collect();
            if startable.len() > 1 {
                let requests: Vec<Request> = startable
                    .iter()
                    .map(|task| Request::StartTask { company: self.company.clone(), bot: fox.clone(), task: task.id.clone().unwrap_or_default(), shown: ShownTask::from(task) })
                    .collect();
                let key = card_id.clone();
                let label = if startable.len() == 2 { "Start both".to_string() } else { format!("Start all {}", startable.len()) };
                card = card.child(actions.child(primary_button(format!("start-all-{card_id}"), label).on_click(cx.listener(move |this, _, _, cx| this.press(&key, key.clone(), requests.clone(), cx)))));
            }
        }
        if let Some(why) = error.or(proposal.error) {
            card = card.child(div().px(px(12.0)).pb(px(10.0)).pt(px(4.0)).text_size(px(13.0)).line_height(px(18.0)).text_color(rgb(style::BAD)).child(why));
        }
        card.into_any_element()
    }

    fn channel_name(&self) -> Option<String> {
        match &self.talk {
            Talk::Channel(channel) => Some(channel.name.clone()),
            Talk::Dm(_) => None,
        }
    }

    /// Opens task `id` on this stack.
    fn open_task(&mut self, id: &str, cx: &mut Context<Self>) {
        crate::tasks::push_task(&self.stack, &self.hub, self.computer.clone(), self.company.clone(), id.to_string(), self.bots.clone(), cx);
    }

    /// Archives the channel and goes back: it leaves Chats and stays readable under Archived.
    fn archive(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel_name() else { return };
        let request = Request::ArchiveChannel { company: self.company.clone(), channel };
        self.channel_op(request, true, cx);
    }

    /// Keeps the channel of a done task: not offered for archiving again.
    fn keep(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel_name() else { return };
        let request = Request::KeepChannel { company: self.company.clone(), channel };
        self.channel_op(request, false, cx);
    }

    fn channel_op(&mut self, request: Request, leave: bool, cx: &mut Context<Self>) {
        let name = self.hub.read(cx).computer(&self.computer).map(|each| each.paired.name.clone()).unwrap_or_default();
        let call = self.hub.update(cx, |hub, cx| hub.ask::<ChannelView>(&self.computer, request, cx));
        cx.spawn(async move |this, cx| {
            let result = call.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(channel) if leave => {
                        this.talk = Talk::Channel(channel);
                        if let Some(stack) = this.stack.upgrade() {
                            stack.update(cx, |stack, cx| stack.pop(cx));
                        }
                    },
                    Ok(channel) => this.talk = Talk::Channel(channel),
                    Err(why) => this.error = Some(why.words(&name)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The channel's menu: open its task, who is in it, archive it (`v1-taskch-5-menu`).
    fn menu_sheet(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Talk::Channel(channel) = &self.talk else { return None };
        if self.menu {
            crate::probe::over("channel-menu");
        }
        let me = cx.entity().downgrade();
        let close = me.clone();
        let mut sheet = crate::ios::action_sheet::ActionSheet::new("channel-menu", self.menu).message(format!("Members: {}", members_line(channel).replacen(" and ", ", ", usize::from(channel.answers.len() > 1))));
        if let Some(task) = channel.task.clone() {
            let open = me.clone();
            sheet = sheet.action(format!("Open {}", task.id), move |_, cx| {
                open.update(cx, |this, cx| {
                    this.menu = false;
                    this.open_task(&task.id, cx);
                })
                .ok();
            });
        }
        let archive = me.clone();
        sheet = sheet.action("Archive channel", move |_, cx| {
            archive
                .update(cx, |this, cx| {
                    this.menu = false;
                    this.archive(cx);
                })
                .ok();
        });
        let sheet = sheet.cancel_label("Cancel").on_dismiss(move |_, cx| {
            close
                .update(cx, |this, cx| {
                    this.menu = false;
                    cx.notify();
                })
                .ok();
        });
        Some(style::overlay(window, sheet))
    }

    /// The bar's heading: who the conversation is with.
    pub fn heading(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (art, name, line) = match &self.talk {
            Talk::Channel(channel) => (hash_tile(32.0).into_any_element(), channel.name.clone(), members_line(channel)),
            Talk::Dm(bot) => {
                let portrait = self.hub.update(cx, |hub, cx| hub.portrait(&self.computer, &self.company, &bot.id, cx));
                let line = [bot.role.as_str(), bot.agent.as_str()].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(" · ");
                (style::face(&bot.name, portrait, 32.0).into_any_element(), bot.name.clone(), line)
            },
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .child(art)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().truncate().text_size(px(16.0)).line_height(px(20.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(crate::probe::noted(name)))
                    .child(div().truncate().text_size(px(12.5)).text_color(rgb(FAINT)).child(crate::probe::noted(line))),
            )
            .into_any_element()
    }

    fn lines(&self) -> Vec<Line> {
        let role_of = |id: &str| self.bots.iter().find(|bot| bot.id == id).map(|bot| bot.role.clone()).unwrap_or_default();
        match &self.talk {
            Talk::Channel(_) => self
                .posts
                .iter()
                .map(|post| {
                    let mine = post.mine();
                    let reached = mine.then(|| {
                        let who = match post.called.len() {
                            0 => String::new(),
                            1 => post.called[0].clone(),
                            n => format!("{n} bots"),
                        };
                        if who.is_empty() { format!("Sent · {}", style::clock(&post.at)) } else { format!("{who} got your message · {}", style::clock(&post.at)) }
                    });
                    Line { mine, who: post.by_name.clone(), who_id: post.by.clone(), role: role_of(&post.by), at: post.at.clone(), text: post.text.clone(), reached, proposal: None }
                })
                .collect(),
            Talk::Dm(bot) => self
                .turns
                .iter()
                .enumerate()
                .map(|(ix, turn)| {
                    let mine = turn.mine();
                    let reached = mine.then(|| {
                        // Answered: how soon. Else that it is there for the bot.
                        let answer = self.turns[ix + 1..].iter().find(|next| !next.mine());
                        match (answer.and_then(|next| style::parse_time(&next.at)), style::parse_time(&turn.at)) {
                            (Some(then), Some(asked)) if then >= asked => {
                                let secs = then - asked;
                                if secs < 60 { format!("Answered in {secs}s") } else { format!("Answered in {}m", secs / 60) }
                            },
                            _ => format!("{} got your message · {}", bot.name, style::clock(&turn.at)),
                        }
                    });
                    // A note line is a channel's alone: a DM turn never draws as one.
                    let who_id = if mine { "you".to_string() } else if turn.by == "you" || turn.by == NOTE { "loomfox:unverified".to_string() } else { turn.by.clone() };
                    Line { mine, who: turn.by_name.clone(), who_id, role: bot.role.clone(), at: turn.at.clone(), text: turn.text.clone(), reached, proposal: turn.proposal.clone() }
                })
                .collect(),
        }
    }

    /// The composer (`.cmp`): who answers, the field, Dictate and Send.
    pub fn composer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // An archived channel is read-only.
        if matches!(&self.talk, Talk::Channel(channel) if channel.archived.is_some()) {
            return div().into_any_element();
        }
        if std::mem::take(&mut self.clear) {
            self.input.update(cx, |input, cx| input.set_text("", window, cx));
        }
        if let Some(text) = self.prefill.take() {
            self.input.update(cx, |input, cx| input.set_text(text.clone(), window, cx));
            self.text = text;
            let handle = self.input.read(cx).focus_handle(cx);
            handle.focus(window, cx);
        }
        let answerers = self.answerers();
        let names: Vec<String> = answerers.iter().map(|(name, _)| name.clone()).collect();
        let faces: Vec<AnyElement> = answerers
            .iter()
            .take(4)
            .enumerate()
            .map(|(ix, (name, id))| {
                let portrait = self.hub.update(cx, |hub, cx| hub.portrait(&self.computer, &self.company, id, cx));
                style::face(name, portrait, 16.0).when(ix > 0, |this| this.ml(px(-4.0))).border_1().border_color(rgb(PAGE)).into_any_element()
            })
            .collect();
        let who = match names.len() {
            0 => "Loomfox keeps it for the bots".to_string(),
            1 => format!("{} answers", names[0]),
            _ => format!("{} answer", style::and_list(&names)),
        };
        let ready = !self.text.trim().is_empty() && !self.sending;
        let focus = self.input.clone();
        // The composer rides on the keyboard while it's up.
        let lift = style::keyboard(window, cx);
        if lift > self.lift {
            self.scroll.scroll_to_bottom();
        }
        self.lift = lift;
        div()
            .flex_none()
            .px(px(12.0))
            .pt(px(8.0))
            .pb(px(34.0).max(lift + px(8.0)))
            .border_t_1()
            .border_color(rgb(0x1A1A1C))
            .bg(rgb(PAGE))
            .children(self.error.clone().map(|error| div().px(px(4.0)).pb(px(6.0)).text_size(px(13.5)).text_color(rgb(style::BAD)).child(crate::probe::noted(error))))
            .children(self.sent_line.clone().map(|line| div().px(px(4.0)).pb(px(6.0)).text_size(px(12.5)).text_color(rgb(FAINT)).child(crate::probe::noted(line))))
            .child(div().flex().items_center().gap(px(6.0)).px(px(4.0)).pb(px(6.0)).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(rgb(FAINT)).child(div().flex().children(faces)).child(crate::probe::noted(who)))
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
                            .border_color(rgb(FIELD_EDGE))
                            .bg(rgb(CARD))
                            .pl(px(14.0))
                            .pr(px(6.0))
                            .py(px(4.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().flex_1().min_w_0().child(self.input.clone()).children(crate::probe::target(|| "thread-input")))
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
                            .bg(rgb(if ready { ATTENTION } else { BUTTON }))
                            .child(icon(icons::ARROW_UP).size(px(20.0)).text_color(rgb(if ready { ON_ATTENTION } else { 0x5F5E63 })))
                            .when(ready, |this| this.children(crate::probe::target(|| "send")).cursor_pointer().on_click(cx.listener(|this, _, _, cx| this.send(cx)))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Thread {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::probe::page(match &self.talk {
            Talk::Channel(_) => "thread-channel",
            Talk::Dm(_) => "thread-dm",
        });
        let lines = self.lines();
        // Proposal cards are keyed by place and time: two answers can share a time.
        let keys: Vec<String> = lines.iter().enumerate().filter(|(_, line)| line.proposal.is_some()).map(|(ix, line)| card_key(ix, &line.at)).collect();
        self.placed.retain(|key, _| keys.contains(key));
        let mut thread = div().flex().flex_col().justify_end().gap(px(18.0)).px(px(16.0)).pt(px(12.0)).pb(px(10.0)).min_h_full();
        if lines.is_empty() {
            let empty = match &self.talk {
                Talk::Channel(channel) => format!("Nothing in #{} yet.", channel.name),
                Talk::Dm(bot) => format!("Say hello to {}. DMs are for asking and exploring; tasks live in Tasks.", bot.name),
            };
            thread = thread.child(div().text_size(px(14.5)).text_color(rgb(FAINT)).text_center().child(crate::probe::noted(empty)));
        }
        for (ix, line) in lines.into_iter().enumerate() {
            if line.mine {
                thread = thread.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(5.0))
                        .child(div().max_w(px(300.0)).bg(rgb(0x1E1E21)).rounded(px(18.0)).px(px(14.0)).py(px(9.0)).text_size(px(16.0)).line_height(px(22.0)).child(crate::probe::noted(line.text)))
                        .children(line.reached.map(|reached| {
                            div().flex().items_center().gap(px(5.0)).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(rgb(FAINT)).child(icon(icons::CHECK).size(px(12.0)).text_color(rgb(FAINT))).child(crate::probe::noted(reached))
                        })),
                );
            } else if line.who_id == NOTE {
                // A note from Loomfox: a quiet line, not a person speaking.
                thread = thread.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .text_size(px(13.5))
                        .line_height(px(19.0))
                        .text_color(rgb(FAINT))
                        .child(div().flex_none().mt(px(7.0)).size(px(5.0)).rounded_full().bg(rgb(FAINT)))
                        .child(div().flex_1().min_w_0().child(crate::probe::noted(line.text)))
                        .child(div().flex_none().child(style::clock(&line.at))),
                );
            } else {
                let card = line.proposal.clone().map(|proposal| self.proposal_card(ix, &line.at, proposal, cx));
                let portrait = self.hub.update(cx, |hub, cx| hub.portrait(&self.computer, &self.company, &line.who_id, cx));
                thread = thread.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_size(px(13.0))
                                .text_color(rgb(FAINT))
                                .child(style::face(&line.who, portrait, 20.0))
                                .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(crate::probe::noted(line.who.clone())))
                                .child(line.role)
                                .child(div().ml_auto().child(style::clock(&line.at))),
                        )
                        .child(div().text_size(px(16.0)).line_height(px(23.0)).text_color(rgb(style::BODY)).child(crate::probe::noted(line.text)))
                        .children(card),
                );
            }
        }
        let task = match &self.talk {
            Talk::Channel(channel) => channel.task.clone().map(|task| (task, channel.task_status.clone(), channel.offer_archive && channel.archived.is_none())),
            Talk::Dm(_) => None,
        };
        let mut top = None;
        if let Some((task, status, offer)) = task {
            // The task it is for, under the bar (`v1-taskch-2-channel`).
            let id = task.id.clone();
            top = Some(
                div()
                    .id("channel-task")
                    .flex_none()
                    .mx(px(16.0))
                    .mt(px(6.0))
                    .min_h(px(44.0))
                    .pl(px(12.0))
                    .pr(px(10.0))
                    .rounded(px(12.0))
                    .bg(rgb(CARD))
                    .border_1()
                    .border_color(rgb(style::CARD_EDGE))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(FAINT)).child(crate::probe::noted(task.id.clone())))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(14.5)).child(crate::probe::noted(task.title.clone())))
                    .child(crate::tasks::status_pill(&status))
                    .children(crate::probe::target(|| "channel-task"))
                    .child(icon(icons::CHEVRON_RIGHT).size(px(16.0)).text_color(rgb(FAINT)))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_task(&id, cx))),
            );
            thread = div().flex().flex_col().gap(px(18.0)).child(div().flex().justify_center().pt(px(4.0)).child(
                div().flex().items_center().gap(px(5.0)).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(rgb(FAINT)).child(icon(icons::HASH).size(px(12.0)).text_color(rgb(FAINT))).child(crate::probe::noted(format!("This channel is for {}", task.id))),
            )).child(thread).min_h_full().justify_end();
            if offer {
                // Its task is done: archive the channel, or keep it (`v1-taskch-3-done`).
                thread = thread.child(
                    div()
                        .mx(px(16.0))
                        .mb(px(10.0))
                        .rounded(px(16.0))
                        .border_1()
                        .border_color(rgb(0x2F2F33))
                        .bg(rgb(0x161618))
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(div().flex().items_center().gap(px(8.0)).text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(icon(icons::CIRCLE_CHECK).size(px(16.0)).text_color(rgb(style::DONE))).child(format!("{} is done", task.id)))
                        .child(div().text_size(px(14.0)).line_height(px(20.0)).text_color(rgb(style::SOFT)).child("Archive this channel? It leaves Chats and stays readable under Archived."))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(primary_button("archive-channel".into(), "Archive channel").h(px(44.0)).flex_1().justify_center().on_click(cx.listener(|this, _, _, cx| this.archive(cx))))
                                .child(ghost_button("keep-channel".into(), "Keep it").h(px(44.0)).flex_1().justify_center().on_click(cx.listener(|this, _, _, cx| this.keep(cx)))),
                        ),
                );
            }
        }
        let menu = self.menu_sheet(window, cx);
        // Its own scroller, so a new message scrolls into view; newest at the bottom.
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(top)
            .child(div().id("thread").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(thread))
            .children(menu)
    }
}

/// Whether a proposed task's words could hide what its bot is told: the computer says so, and
/// the phone checks its title too.
fn hidden(task: &ProposedTask) -> bool {
    task.hidden || style::hides_anything(&task.title) || style::hides_anything(&task.brief) || task.waits_for.iter().any(|each| style::hides_anything(each))
}

/// A proposal card's key: its answer's place in the conversation and its time.
fn card_key(ix: usize, at: &str) -> String {
    format!("{ix}@{at}")
}
