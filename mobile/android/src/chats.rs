//! Chats: the picked company's channels and your DMs with its bots (boards v1-chats-1 to
//! v1-chats-4), a conversation in full, and the company sheet (v1-company-switch). Needs you
//! lists every company; Chats shows the one picked with the pill at the top.
//!
//! Who answers a post that @-mentions nobody is worked out on the computer (revision 2's
//! `answers`), never guessed here: until the computer sends it, the line above the composer is
//! left out rather than drawn from what the phone knows. A post that @-mentions bots names them.

use std::collections::HashMap;

use gpui::{AnyElement, Context, Div, Entity, FontWeight, Pixels, ScrollHandle, SharedString, Window, div, prelude::*, px};
use loomfox_link::proto::Request;

use crate::android::bottom_sheet::BottomSheet;
use crate::android::top_app_bar::TopAppBar;
use crate::app::{Net, Root, problem_words, update_root};
use crate::icons::{ARCHIVE, ARROW_UP, CHECK, CHEVRON_DOWN, CHEVRON_LEFT, CHEVRON_RIGHT, ELLIPSIS, LOADER_CIRCLE, SEARCH, SETTINGS, icon};
use crate::link::Problem;
use crate::needs::{face, names, offline_state};
use crate::style::{self, BAD, BUBBLE, BODY, CARD, CARD_EDGE, DIM, FIELD_EDGE, LINE, LINK, MUTED, ON_ORANGE, ORANGE, PAGE, RAISED, RUN, TEXT, color};
use crate::touch::safe_area;
use crate::ui::input::{InputEvent, TextInput};
use crate::view::{self, BotView, ChannelView, PostView, Posted, TurnView};
use crate::{jvm, probe, when};

/// How many posts or turns a conversation shows.
pub const SHOWN: usize = 50;

/// Who a note from Loomfox itself is by (why a bot wasn't woken, a folder it needs your OK
/// for). Older computers send this id as its name too.
const NOTE: &str = "loomfox:note";

/// The company Chats shows: on which computer, by key and name.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Picked {
    pub computer: String,
    pub company: String,
    pub name: String,
}

/// The picked company's channels and bots, as last heard.
#[derive(Default)]
pub struct ChatList {
    pub channels: Vec<ChannelView>,
    pub bots: Vec<BotView>,
    pub loaded: bool,
    pub asking: bool,
    pub error: Option<String>,
}

/// A conversation: a channel, or your DM with one bot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Conv {
    Channel(String),
    Dm { id: String, name: String },
}

/// A post or a turn, as a conversation draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub by: String,
    pub by_name: String,
    pub text: String,
    pub at: String,
    pub called: Vec<String>,
    /// The tasks a bot's DM answer proposed, or made from it (revision 3).
    pub proposal: Option<loomfox_link::view::ProposalView>,
}

impl From<PostView> for Line {
    fn from(post: PostView) -> Self {
        // "you" only for a post the computer says is yours ([`PostView::mine`]).
        let by = if post.mine() { "you".to_string() } else if post.by == "you" { "loomfox:unverified".to_string() } else { post.by.clone() };
        Line { by, by_name: post.by_name, text: post.text, at: post.at, called: post.called, proposal: None }
    }
}

impl From<TurnView> for Line {
    fn from(turn: TurnView) -> Self {
        // "you" only for a turn the computer says is yours ([`TurnView::mine`]); a note line is a
        // channel's alone: a DM turn never draws as one.
        let by = if turn.mine() { "you".to_string() } else if turn.by == "you" || turn.by == NOTE { "loomfox:unverified".to_string() } else { turn.by.clone() };
        Line { by, by_name: turn.by_name, text: turn.text, at: turn.at, called: Vec::new(), proposal: turn.proposal }
    }
}

/// What reached whom after you sent something here: "4 bots got your message", and the
/// computer's own words when it has them.
#[derive(Clone, Debug)]
pub struct Receipt {
    pub text: String,
    pub reached: String,
    pub at: u64,
    pub note: Option<String>,
}

/// A conversation open in full.
pub struct Thread {
    pub conv: Conv,
    pub lines: Vec<Line>,
    pub loaded: bool,
    pub asking: bool,
    pub input: Entity<TextInput>,
    pub sending: bool,
    pub receipt: Option<Receipt>,
    pub error: Option<String>,
    pub scroll: ScrollHandle,
    /// The bottom inset at the last render: when the keyboard comes up, the newest lines stay in
    /// view above it.
    pub inset: Pixels,
}

impl Root {
    /// The computer and link Chats talks to.
    fn picked_mac(&self) -> Option<(usize, std::rc::Rc<crate::link::Mac>)> {
        let picked = self.company.as_ref()?;
        let ix = self.computers.iter().position(|computer| computer.mac.computer.key == picked.computer)?;
        Some((ix, self.computers[ix].mac.clone()))
    }

    /// Keeps a company picked: the one you chose while its computer still lists it, else the
    /// first company of the first computer that has one.
    pub fn keep_company(&mut self) {
        let still = self.company.as_ref().is_some_and(|picked| {
            self.computers.iter().any(|computer| computer.mac.computer.key == picked.computer && (computer.companies.is_empty() || computer.companies.iter().any(|company| company.key == picked.company)))
        });
        if still {
            return;
        }
        self.company = self.computers.iter().find_map(|computer| {
            computer.companies.first().map(|company| Picked { computer: computer.mac.computer.key.clone(), company: company.key.clone(), name: company.name.clone() })
        });
        self.chats = ChatList::default();
        self.thread = None;
        self.tasks = crate::tasks::TaskList::default();
        self.task_open = None;
    }

    pub fn pick_company(&mut self, picked: Picked, cx: &mut Context<Self>) {
        self.switching = false;
        if self.company.as_ref() != Some(&picked) {
            if let Ok(text) = serde_json::to_string(&picked)
                && let Err(error) = jvm::keep_write("company", &text)
            {
                log::warn!("company: {error}");
            }
            self.company = Some(picked);
            self.chats = ChatList::default();
            self.thread = None;
            self.tasks = crate::tasks::TaskList::default();
            self.task_open = None;
            self.task_detail = None;
            self.archived = crate::taskch::ArchivedList::default();
            self.archived_open = false;
            match self.tab {
                crate::app::Tab::Tasks => self.refresh_tasks(cx),
                _ => self.refresh_chats(cx),
            }
        }
        cx.notify();
    }

    /// Asks the picked company's channels and bots again, and the open conversation.
    pub fn refresh_chats(&mut self, cx: &mut Context<Self>) {
        self.keep_company();
        let Some(picked) = self.company.clone() else { return };
        let Some((_, mac)) = self.picked_mac() else { return };
        if !self.chats.asking {
            self.chats.asking = true;
            let (mac, picked) = (mac.clone(), picked.clone());
            cx.spawn(async move |this, cx| {
                let channels = mac.call(Request::Channels { company: picked.company.clone() }).await.unwrap_or(Err(Problem::Unreachable));
                let bots = match &channels {
                    Ok(_) => mac.call(Request::Bots { company: picked.company.clone() }).await.unwrap_or(Err(Problem::Unreachable)),
                    Err(problem) => Err(problem.clone()),
                };
                let _ = this.update(cx, |this, cx| {
                    if this.company.as_ref() != Some(&picked) {
                        return;
                    }
                    this.chats.asking = false;
                    match (channels, bots) {
                        (Ok(channels), Ok(bots)) => {
                            this.chats.channels = view::list(channels);
                            this.chats.bots = view::list(bots);
                            this.chats.loaded = true;
                            this.chats.error = None;
                        },
                        (Err(problem), _) | (_, Err(problem)) => {
                            let on = this.computers.iter().find(|computer| computer.mac.computer.key == picked.computer).map(|computer| computer.name().to_string()).unwrap_or_default();
                            this.chats.error = Some(problem_words(&problem, &on));
                        },
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        self.refresh_archived(cx);
        self.refresh_thread(cx);
    }

    pub fn refresh_thread(&mut self, cx: &mut Context<Self>) {
        let Some(picked) = self.company.clone() else { return };
        let Some((_, mac)) = self.picked_mac() else { return };
        let Some(thread) = self.thread.as_mut() else { return };
        if thread.asking {
            return;
        }
        thread.asking = true;
        let conv = thread.conv.clone();
        let request = match &conv {
            Conv::Channel(name) => Request::Posts { company: picked.company.clone(), channel: name.clone(), limit: SHOWN },
            Conv::Dm { id, .. } => Request::Dm { company: picked.company.clone(), bot: id.clone(), limit: SHOWN },
        };
        cx.spawn(async move |this, cx| {
            let answer = mac.call(request).await.unwrap_or(Err(Problem::Unreachable));
            let _ = this.update(cx, |this, cx| {
                let seen = this.seen_key(&conv);
                let Some(thread) = this.thread.as_mut().filter(|thread| thread.conv == conv) else { return };
                thread.asking = false;
                if let Ok(value) = answer {
                    let lines: Vec<Line> = match &conv {
                        Conv::Channel(_) => view::list::<PostView>(value).into_iter().map(Line::from).collect(),
                        Conv::Dm { .. } => view::list::<TurnView>(value).into_iter().map(Line::from).collect(),
                    };
                    let grew = lines.len() != thread.lines.len() || lines.last() != thread.lines.last();
                    thread.lines = lines;
                    thread.loaded = true;
                    if grew {
                        thread.scroll.scroll_to_bottom();
                    }
                    if let Some(seen) = seen {
                        this.mark_seen(seen);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Where the last-opened time of a conversation is kept.
    fn seen_key(&self, conv: &Conv) -> Option<String> {
        let picked = self.company.as_ref()?;
        Some(match conv {
            Conv::Channel(name) => format!("{}/{}/#{name}", picked.computer, picked.company),
            Conv::Dm { id, .. } => format!("{}/{}/@{id}", picked.computer, picked.company),
        })
    }

    fn mark_seen(&mut self, key: String) {
        self.seen.insert(key, when::now());
        if let Ok(text) = serde_json::to_string(&self.seen)
            && let Err(error) = jvm::keep_write("seen", &text)
        {
            log::warn!("seen: {error}");
        }
    }

    /// Posts by others since you last opened the conversation (revision 2 sends when they came).
    fn unread(&self, conv: &Conv, arrivals: &[u64]) -> usize {
        let since = self.seen_key(conv).and_then(|key| self.seen.get(&key).copied()).unwrap_or(0);
        arrivals.iter().filter(|at| **at > since).count()
    }

    pub fn open_thread(&mut self, conv: Conv, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match &conv {
            Conv::Channel(name) => format!("Message #{name}"),
            Conv::Dm { name, .. } => format!("Message {name}"),
        };
        let input = cx.new(|cx| TextInput::new(cx).placeholder(placeholder).multi_line(1).bare().font_size(px(16.)));
        let sub = cx.subscribe_in(&input, window, |_, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change(_) = event {
                cx.notify();
            }
        });
        self._subscriptions.push(sub);
        if let Some(key) = self.seen_key(&conv) {
            self.mark_seen(key);
        }
        self.thread = Some(Thread { conv, lines: Vec::new(), loaded: false, asking: false, input, sending: false, receipt: None, error: None, scroll: ScrollHandle::new(), inset: px(0.) });
        self.refresh_thread(cx);
        cx.notify();
    }

    /// Sends what is in the composer to the open conversation.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) = self.company.clone() else { return };
        let Some((computer, mac)) = self.picked_mac() else { return };
        let on = self.computers[computer].name().to_string();
        let Some(thread) = self.thread.as_mut() else { return };
        let text = thread.input.read(cx).text().trim().to_string();
        if text.is_empty() || thread.sending {
            return;
        }
        thread.sending = true;
        thread.error = None;
        thread.input.update(cx, |input, cx| input.set_text("", window, cx));
        let conv = thread.conv.clone();
        let request = match &conv {
            Conv::Channel(name) => Request::Post { company: picked.company.clone(), channel: name.clone(), text: text.clone(), thread: None },
            Conv::Dm { id, .. } => Request::DmSend { company: picked.company.clone(), bot: id.clone(), text: text.clone() },
        };
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let answer = mac.call(request).await.unwrap_or(Err(Problem::Unreachable));
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(thread) = this.thread.as_mut().filter(|thread| thread.conv == conv) else { return };
                thread.sending = false;
                match answer {
                    Ok(value) => {
                        let receipt = match &conv {
                            Conv::Channel(_) => {
                                let posted: Option<Posted> = serde_json::from_value(value).ok();
                                let called = posted.as_ref().map(|posted| posted.called.clone()).unwrap_or_default();
                                let failed = posted.as_ref().map(|posted| posted.failed.clone()).unwrap_or_default();
                                if let Some(posted) = posted {
                                    thread.lines.push(Line::from(posted.post));
                                }
                                Receipt { text: text.clone(), reached: reached(&called), at: when::now(), note: (!failed.is_empty()).then(|| failed.join(" ")) }
                            },
                            Conv::Dm { name, .. } => {
                                thread.lines.push(Line { by: "you".into(), by_name: "You".into(), text: text.clone(), at: String::new(), proposal: None, called: vec![name.clone()] });
                                Receipt { text: text.clone(), reached: format!("{name} got your message"), at: when::now(), note: view::sent_line(&value) }
                            },
                        };
                        thread.receipt = Some(receipt);
                        thread.scroll.scroll_to_bottom();
                        this.refresh_thread(cx);
                    },
                    Err(problem) => {
                        thread.error = Some(problem_words(&problem, &on));
                        // Nothing typed is lost: it goes back in the composer to send again.
                        thread.input.update(cx, |input, cx| input.set_text(text.clone(), window, cx));
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Who gets what is being typed: the bots it @-mentions, else whoever the computer says a
    /// post with no @-mention goes to. `None` when neither is known.
    fn answerers(&self, channel: Option<&ChannelView>, text: &str) -> Option<Vec<String>> {
        let mentioned: Vec<String> = self.chats.bots.iter().filter(|bot| mentions(text, &bot.name)).map(|bot| bot.name.clone()).collect();
        if !mentioned.is_empty() {
            return Some(mentioned);
        }
        channel.filter(|channel| !channel.answers.is_empty()).map(|channel| channel.answers.clone())
    }

    /// The picked company at the top of Chats and Tasks; it opens the company sheet.
    pub fn company_pill(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<Div>> {
        self.company.as_ref().map(|picked| {
            probe::say(&picked.name);
            div()
                .id("company-pill")
                .relative()
                .children(probe::target(|| "company-pill"))
                .h(px(40.))
                .pl(px(8.))
                .pr(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded_full()
                .bg(color(RAISED))
                .active(|s| s.bg(color(CARD_EDGE)))
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color(TEXT))
                .child(initials_tile(&picked.name, 24., true))
                .child(div().max_w(px(220.)).truncate().child(picked.name.clone()))
                .child(icon(CHEVRON_DOWN).size(px(14.)).text_color(color(MUTED)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.switching = true;
                    cx.notify();
                }))
        })
    }

    /// The Chats tab: the company pill, search, channels, then DMs.
    pub fn chats_page(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picked = self.company.clone();
        let pill = self.company_pill(cx);

        let query = self.search.read(cx).text().to_lowercase();
        let search = div()
            .mx(px(16.))
            .mt(px(8.))
            .h(px(36.))
            .px(px(10.))
            .rounded(px(11.))
            .bg(color(RAISED))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(icon(SEARCH).size(px(17.)).text_color(color(DIM)))
            .child(div().flex_1().min_w_0().child(self.search.clone()));

        let unreachable = self.picked_mac().map(|(ix, _)| self.computers[ix].net == Net::Unreachable).unwrap_or(false);
        let content: AnyElement = if picked.is_none() {
            if self.computers.iter().all(|computer| computer.net == Net::Opening) {
                div().into_any_element()
            } else {
                div().pt(px(120.)).child(style::state(CHECK, MUTED, "No companies yet", "Make a company in Loomfox on your computer. Its channels and bots show up here.")).into_any_element()
            }
        } else if unreachable && !self.chats.loaded {
            let name = self.picked_mac().map(|(ix, _)| self.computers[ix].name().to_string()).unwrap_or_default();
            offline_state(&name, cx).pt(px(100.)).into_any_element()
        } else {
            let channels: Vec<AnyElement> = self
                .chats
                .channels
                .iter()
                .filter(|channel| query.is_empty() || channel.name.to_lowercase().contains(&query))
                .map(|channel| {
                    let conv = Conv::Channel(channel.name.clone());
                    let preview = match &channel.last {
                        Some(post) if post.by == NOTE => post.text.clone(),
                        Some(post) => format!("{}: {}", if post.mine() { "You" } else { &post.by_name }, post.text),
                        None => channel.purpose.clone(),
                    };
                    let time = channel.last.as_ref().map(|post| when::ago(&post.at)).unwrap_or_default();
                    let unread = self.unread(&conv, &channel.arrivals);
                    let line = (!preview.is_empty()).then(|| preview_line(preview));
                    row(SharedString::from(format!("ch-{}", channel.name)), hash_tile(48.), channel.name.clone(), time, line, unread)
                        .on_click(cx.listener(move |this, _, window, cx| this.open_thread(conv.clone(), window, cx)))
                        .into_any_element()
                })
                .collect();
            let dms: Vec<AnyElement> = self
                .chats
                .bots
                .iter()
                .filter(|bot| query.is_empty() || bot.name.to_lowercase().contains(&query))
                .map(|bot| {
                    let conv = Conv::Dm { id: bot.id.clone(), name: bot.name.clone() };
                    let line = Some(match (&bot.working, &bot.last) {
                        (Some(task), _) => working_line(if task.is_empty() { "Working".to_string() } else { format!("Working on {task}") }),
                        (None, Some(turn)) => preview_line(if turn.mine() { format!("You: {}", turn.text) } else { turn.text.clone() }),
                        (None, None) if bot.paused => preview_line("Paused".to_string()),
                        (None, None) => preview_line(bot.role.clone()),
                    });
                    let time = bot.last.as_ref().map(|turn| when::ago(&turn.at)).unwrap_or_default();
                    let unread = self.unread(&conv, &bot.arrivals);
                    row(SharedString::from(format!("dm-{}", bot.id)), face(&bot.name, 48.).rounded(px(12.)), bot.name.clone(), time, line, unread)
                        .on_click(cx.listener(move |this, _, window, cx| this.open_thread(conv.clone(), window, cx)))
                        .into_any_element()
                })
                .collect();
            let mut list = div().pb(px(24.)).flex().flex_col();
            if let Some(error) = self.chats.error.clone().filter(|_| !self.chats.loaded) {
                list = list.child(div().px(px(16.)).pt(px(14.)).text_size(px(14.)).text_color(color(BAD)).child(error));
            }
            if !channels.is_empty() {
                list = list.child(group_heading("Channels")).child(separated(channels));
            }
            if !dms.is_empty() {
                list = list.child(group_heading("Direct messages")).child(separated(dms));
            }
            // Archived channels, read only, under everything else.
            if !self.archived.items.is_empty() && query.is_empty() {
                list = list.child(
                    div()
                        .id("archived")
                        .relative()
                        .children(probe::target(|| "archived"))
                        .mt(px(16.))
                        .min_h(px(52.))
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .active(|s| s.bg(color(RAISED)))
                        .child(icon(ARCHIVE).size(px(20.)).text_color(color(DIM)))
                        .child(div().flex_1().text_size(px(16.)).text_color(color(TEXT)).child("Archived"))
                        .child(div().text_size(px(15.)).text_color(color(DIM)).child(self.archived.items.len().to_string()))
                        .child(icon(CHEVRON_RIGHT).size(px(16.)).text_color(color(DIM)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.archived_open = true;
                            this.refresh_archived(cx);
                            cx.notify();
                        })),
                );
            }
            if self.chats.loaded && self.chats.channels.is_empty() && self.chats.bots.is_empty() {
                list = list.child(div().pt(px(100.)).child(style::state(CHECK, MUTED, "No channels or bots yet", "Hire a bot or make a channel in Loomfox on your computer, and it shows up here.")));
            }
            list.into_any_element()
        };

        let mut bar = TopAppBar::new("chats-bar", "Chats").large(true).title_weight(FontWeight::BOLD).action("settings", SETTINGS, {
                let root = Root::weak(cx);
                move |_, cx| update_root(&root, cx, |root, cx| root.open_settings(cx))
            });
        if let Some(pill) = pill {
            bar = bar.lead(pill);
        }
        bar.child(search).child(content)
    }

    /// The company sheet: every company on every paired computer, with what waits in each.
    pub fn company_sheet(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let several = self.computers.len() > 1;
        let root = Root::weak(cx);
        let mut rows = div().px(px(8.)).pb(px(8.)).flex().flex_col();
        for computer in &self.computers {
            for company in &computer.companies {
                let picked = Picked { computer: computer.mac.computer.key.clone(), company: company.key.clone(), name: company.name.clone() };
                let current = self.company.as_ref() == Some(&picked);
                let waiting = computer.needs.iter().filter(|need| need.company() == company.key).count();
                let root = root.clone();
                if self.switching {
                    probe::say(&company.name);
                }
                rows = rows.child(
                    div()
                        .id(SharedString::from(format!("co-{}-{}", picked.computer, picked.company)))
                        .relative()
                        .children(self.switching.then(|| probe::target(|| format!("co-{}", picked.company))).flatten())
                        .min_h(px(56.))
                        .px(px(12.))
                        .rounded(px(14.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .when(current, |s| s.bg(color(RAISED)))
                        .active(|s| s.bg(color(CARD_EDGE)))
                        .child(initials_tile(&company.name, 32., current))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).truncate().child(company.name.clone()))
                                .when(several, |s| s.child(div().text_size(px(13.)).text_color(color(DIM)).child(format!("on {}", computer.name())))),
                        )
                        .when(waiting > 0, |s| s.child(count_badge(waiting)))
                        .on_click(move |_, _, cx| {
                            let picked = picked.clone();
                            update_root(&root, cx, |root, cx| root.pick_company(picked, cx));
                        }),
                );
            }
        }
        let close = Root::weak(cx);
        BottomSheet::new("companies", self.switching)
            .title("Companies")
            .child(rows)
            .child(div().px(px(20.)).pb(px(12.)).text_size(px(13.5)).line_height(px(19.)).text_color(color(DIM)).child("Chats shows the company you pick. Needs you always shows all of them."))
            .on_dismiss(move |_, cx| {
                update_root(&close, cx, |root, cx| {
                    root.switching = false;
                    cx.notify();
                })
            })
    }

    /// A conversation in full, the composer at the bottom.
    pub fn thread_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let top = safe_area(window, cx).top;
        let bottom = style::bottom_inset(window, cx);
        if let Some(thread) = self.thread.as_mut()
            && thread.inset != bottom
        {
            if bottom > thread.inset {
                thread.scroll.scroll_to_bottom();
            }
            thread.inset = bottom;
        }
        // The proposal cards under a bot's DM answers, built before the thread is borrowed.
        let mut cards: HashMap<usize, AnyElement> = HashMap::new();
        if let Some(Conv::Dm { id, .. }) = self.thread.as_ref().map(|thread| thread.conv.clone()) {
            // Keyed by place in the conversation: two answers can share a time.
            let proposed: Vec<(usize, String, loomfox_link::view::ProposalView)> = self
                .thread
                .as_ref()
                .map(|thread| thread.lines.iter().enumerate().filter(|(_, line)| line.by != "you").filter_map(|(ix, line)| line.proposal.clone().map(|proposal| (ix, line.at.clone(), proposal))).collect())
                .unwrap_or_default();
            let keys: Vec<String> = proposed.iter().map(|(ix, at, _)| crate::propose::card_key(&id, *ix, at)).collect();
            self.propose.placed.retain(|key, _| keys.contains(key));
            for (ix, at, proposal) in proposed {
                if let Some(card) = self.proposal_card(&id, ix, &at, &proposal, cx) {
                    cards.insert(ix, card);
                }
            }
        }
        let Some(thread) = self.thread.as_ref() else { return div() };
        let conv = thread.conv.clone();
        let channel = match &conv {
            Conv::Channel(name) => self.thread_channel(name),
            Conv::Dm { .. } => None,
        };
        let archived = channel.as_ref().is_some_and(|channel| channel.archived.is_some());
        // The menu needs a computer that archives channels (revision 2): one that answered
        // Archived.
        let menu = channel.is_some() && self.archived.loaded;
        let bot = match &conv {
            Conv::Dm { id, .. } => self.chats.bots.iter().find(|bot| bot.id == *id).cloned(),
            Conv::Channel(_) => None,
        };
        let roles: HashMap<String, String> = self.chats.bots.iter().map(|bot| (bot.name.clone(), bot.role.clone())).collect();
        let root = Root::weak(cx);

        // The bar (`.nb` with `.bk`): back, the channel's # or the bot's face, its name and who
        // is in it.
        let (title, sub, tile): (String, String, Div) = match &conv {
            Conv::Channel(name) => {
                let sub = match &channel {
                    Some(channel) if !channel.members.is_empty() => format!("You and {}", bots_count(channel.members.len())),
                    Some(channel) if !channel.answers.is_empty() => format!("You and {}", bots_count(channel.answers.len())),
                    Some(channel) => channel.purpose.clone(),
                    None => String::new(),
                };
                (name.clone(), sub, hash_tile(32.))
            },
            Conv::Dm { name, .. } => {
                let sub = bot.as_ref().map(|bot| [bot.role.as_str(), bot.agent.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")).unwrap_or_default();
                (name.clone(), sub, face(name, 32.).rounded(px(8.)))
            },
        };
        probe::say(&title);
        probe::say(&sub);
        let back = {
            let root = root.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                update_root(&root, cx, |root, cx| {
                    root.back(cx);
                })
            }
        };
        let header = div()
            .flex_none()
            .pt(top)
            .border_b_1()
            .border_color(color(LINE))
            .child(
                div()
                    .h(px(52.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().id("thread-back").relative().children(probe::target(|| "thread-back")).size(px(44.)).flex().items_center().justify_center().rounded_full().active(|s| s.bg(color(RAISED))).child(icon(CHEVRON_LEFT).size(px(24.)).text_color(color(LINK))).on_click(back))
                    .child(tile)
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().text_size(px(16.)).line_height(px(20.)).font_weight(FontWeight::SEMIBOLD).truncate().child(title))
                            .when(!sub.is_empty(), |s| s.child(div().text_size(px(12.5)).text_color(color(DIM)).truncate().child(sub))),
                    )
                    .when(menu, |s| {
                        s.child(
                            div()
                                .id("channel-menu")
                                .relative()
                                .children(probe::target(|| "channel-menu"))
                                .flex_none()
                                .size(px(44.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .active(|s| s.bg(color(RAISED)))
                                .child(icon(ELLIPSIS).size(px(22.)).text_color(color(TEXT)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.channel_menu = true;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .children(channel.as_ref().and_then(|channel| self.channel_task_row(channel, cx)))
            .when(channel.as_ref().is_some_and(|channel| channel.task.is_some()), |s| s.pb(px(8.)));

        // The posts and turns (`.thread`): yours on the right in a bubble with who it reached,
        // the bots' under their name and role.
        let count = thread.lines.len();
        let mut items: Vec<AnyElement> = Vec::new();
        for (ix, line) in thread.lines.iter().enumerate() {
            if line.by == "you" {
                let next = thread.lines.get(ix + 1);
                let receipt = thread.receipt.as_ref().filter(|receipt| receipt.text == line.text && !thread.lines[ix + 1..].iter().any(|later| later.by == "you"));
                let under: Option<String> = match (receipt, next) {
                    (_, Some(reply)) if reply.by != "you" && matches!(conv, Conv::Dm { .. }) => answered_in(&line.at, &reply.at),
                    (Some(receipt), _) => Some(format!("{} · {}", receipt.reached, when::clock(receipt.at))),
                    (None, _) if !line.called.is_empty() => Some(format!("{} · {}", reached(&line.called), clock_of(&line.at))),
                    _ => None,
                };
                let note = receipt.and_then(|receipt| receipt.note.clone()).filter(|_| ix + 1 == count);
                probe::say(&line.text);
                if let Some(under) = &under {
                    probe::say(under);
                }
                if let Some(note) = &note {
                    probe::say(note);
                }
                items.push(
                    div()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(5.))
                        .child(div().max_w(gpui::relative(0.8)).bg(color(BUBBLE)).rounded(px(18.)).px(px(14.)).py(px(9.)).text_size(px(16.)).line_height(px(22.)).text_color(color(TEXT)).child(line.text.clone()))
                        .children(under.map(|under| div().flex().items_center().gap(px(5.)).text_size(px(12.5)).line_height(px(16.)).font_weight(FontWeight::MEDIUM).text_color(color(DIM)).child(icon(CHECK).size(px(13.)).text_color(color(DIM))).child(under)))
                        .children(note.map(|note| div().max_w(gpui::relative(0.8)).text_size(px(12.5)).line_height(px(16.)).text_color(color(DIM)).child(note)))
                        .into_any_element(),
                );
            } else if line.by == NOTE {
                // A note from Loomfox: a quiet line, not a person speaking.
                probe::say(&line.text);
                items.push(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .text_size(px(13.5))
                        .line_height(px(19.))
                        .text_color(color(DIM))
                        .child(div().flex_none().mt(px(7.)).size(px(5.)).rounded_full().bg(color(DIM)))
                        .child(div().flex_1().min_w_0().child(line.text.clone()))
                        .child(div().flex_none().child(clock_of(&line.at)))
                        .into_any_element(),
                );
            } else {
                let role = roles.get(&line.by_name).cloned().unwrap_or_default();
                probe::say(&line.by_name);
                probe::say(&line.text);
                items.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(13.))
                                .text_color(color(DIM))
                                .child(face(&line.by_name, 24.))
                                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(color(TEXT)).child(line.by_name.clone()))
                                .when(!role.is_empty(), |s| s.child(role))
                                .child(div().ml_auto().child(clock_of(&line.at))),
                        )
                        .child(div().text_size(px(16.)).line_height(px(23.)).text_color(color(BODY)).child(line.text.clone()))
                        .children(cards.remove(&ix))
                        .into_any_element(),
                );
            }
        }
        let empty = thread.loaded && items.is_empty();
        let messages = div()
            .id("thread")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&thread.scroll)
            .child(
                div()
                    .min_h_full()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .gap(px(18.))
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(10.))
                    .when(empty, |s| {
                        let hello = match &conv {
                            Conv::Channel(name) => format!("Nothing in #{name} yet."),
                            Conv::Dm { name, .. } => format!("Say hello to {name}."),
                        };
                        probe::say(&hello);
                        s.child(div().text_center().text_size(px(14.)).line_height(px(20.)).text_color(color(DIM)).child(hello))
                    })
                    .children(items)
                    .children(channel.as_ref().and_then(|channel| self.archive_offer(channel, cx))),
            );

        // The composer (`.cmp`): who answers, the field and send.
        let text = thread.input.read(cx).text().to_string();
        let answer: Option<Vec<String>> = match &conv {
            Conv::Dm { name, .. } => Some(vec![name.clone()]),
            Conv::Channel(_) => self.answerers(channel.as_ref(), &text),
        };
        let ready = !text.trim().is_empty() && !thread.sending;
        let error = thread.error.clone();
        let input = thread.input.clone();
        let send = cx.listener(|this, _, window, cx| this.send(window, cx));
        let composer = div()
            .flex_none()
            .px(px(12.))
            .pt(px(8.))
            .pb(bottom + px(8.))
            .border_t_1()
            .border_color(color(LINE))
            .bg(color(PAGE))
            .flex()
            .flex_col()
            .children(error.map(|error| div().px(px(4.)).pb(px(6.)).text_size(px(13.)).line_height(px(18.)).text_color(color(BAD)).child(error)))
            .children(answer.filter(|answer| !answer.is_empty()).map(|answer| {
                let verb = if answer.len() == 1 { "answers" } else { "answer" };
                let refs: Vec<&str> = answer.iter().map(String::as_str).collect();
                let who = format!("{} {verb}", names(&refs));
                probe::say(&who);
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(4.))
                    .pb(px(6.))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color(DIM))
                    .child(div().flex().children(answer.iter().take(4).enumerate().map(|(ix, name)| div().when(ix > 0, |s| s.ml(px(-4.))).child(face(name, 16.).rounded(px(4.)).border_1().border_color(color(PAGE))))))
                    .child(div().min_w_0().truncate().child(who))
            }))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(8.))
                    .child(div().flex_1().relative().children(probe::target(|| "thread-input")).min_h(px(40.)).rounded(px(20.)).border_1().border_color(color(FIELD_EDGE)).bg(color(CARD)).px(px(14.)).py(px(8.)).child(input))
                    .child(
                        div()
                            .id("thread-send")
                            .relative()
                            .children(probe::target(|| if ready { "thread-send" } else { "thread-send-off" }))
                            .flex_none()
                            .size(px(40.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(color(if ready { ORANGE } else { RAISED }))
                            .when(!ready, |b| b.border_1().border_color(color(FIELD_EDGE)))
                            .child(icon(if self.thread.as_ref().is_some_and(|thread| thread.sending) { LOADER_CIRCLE } else { ARROW_UP }).size(px(20.)).text_color(color(if ready { ON_ORANGE } else { 0x5F5E63 })))
                            .when(ready, |b| b.on_click(send)),
                    ),
            );

        // An archived channel is read only: no composer.
        let foot = div()
            .flex_none()
            .px(px(16.))
            .pt(px(12.))
            .pb(bottom + px(12.))
            .border_t_1()
            .border_color(color(LINE))
            .text_center()
            .text_size(px(13.5))
            .line_height(px(19.))
            .text_color(color(DIM))
            .child("This channel is archived. It’s read-only.");
        if archived {
            probe::say("This channel is archived. It’s read-only.");
        }
        let menu_sheet = self.channel_menu_sheet(channel.as_ref(), cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(color(PAGE))
            .child(header)
            .child(messages)
            .map(|s| if archived { s.child(foot) } else { s.child(composer) })
            .child(menu_sheet)
    }
}

/// "Mira got your message", "4 bots got your message", or "Posted" when no bot was called.
fn reached(called: &[String]) -> String {
    match called {
        [] => "Posted".to_string(),
        [one] => format!("{one} got your message"),
        many => format!("{} got your message", bots_count(many.len())),
    }
}

fn bots_count(n: usize) -> String {
    if n == 1 { "1 bot".to_string() } else { format!("{n} bots") }
}

/// "Answered in 14s" from your turn to the bot's reply, when both carry a time.
fn answered_in(asked: &str, answered: &str) -> Option<String> {
    let (asked, answered) = (when::unix(asked)?, when::unix(answered)?);
    let gap = answered.checked_sub(asked)?;
    Some(match gap {
        0..60 => format!("Answered in {gap}s"),
        60..3600 => format!("Answered in {}m", gap / 60),
        _ => format!("Answered in {}h", gap / 3600),
    })
}

fn clock_of(at: &str) -> String {
    when::unix(at).map(when::clock).unwrap_or_default()
}

/// Whether `text` @-mentions `name` (`@Reed`, any case, ending at a non-letter).
fn mentions(text: &str, name: &str) -> bool {
    let (text, needle) = (text.to_lowercase(), format!("@{}", name.to_lowercase()));
    text.match_indices(&needle).any(|(at, _)| text[at + needle.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric()))
}

/// "OC" for Opensource contribution: the first letters of its first two words.
fn initials(name: &str) -> String {
    let letters: String = name.split_whitespace().filter_map(|word| word.chars().next()).take(2).collect();
    letters.to_uppercase()
}

/// A company's letters on a tile, ringed in orange when it is the one picked.
fn initials_tile(name: &str, size: f32, picked: bool) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size / 4.))
        .bg(color(CARD))
        .border(px(1.5))
        .border_color(color(if picked { ORANGE } else { FIELD_EDGE }))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.45))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(TEXT))
        .child(initials(name))
}

/// A channel's # tile.
pub fn hash_tile(size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size / 4.))
        .bg(color(0x1C1C1F))
        .border_1()
        .border_color(color(FIELD_EDGE))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.44))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(MUTED))
        .child("#")
}

fn group_heading(text: &str) -> Div {
    probe::say(text);
    div().px(px(16.)).pt(px(18.)).pb(px(6.)).text_size(px(19.)).line_height(px(24.)).font_weight(FontWeight::BOLD).text_color(color(TEXT)).child(text.to_string())
}

/// Rows with a hairline between them, inset past the tile (`.sep`).
fn separated(rows: Vec<AnyElement>) -> Div {
    let count = rows.len();
    div().flex().flex_col().children(rows.into_iter().enumerate().flat_map(|(ix, row)| {
        let sep = (ix + 1 < count).then(|| div().h(px(1.)).ml(px(76.)).bg(color(0x1F1F22)).into_any_element());
        std::iter::once(row).chain(sep)
    }))
}

/// A list row (`.row`): tile, name and time, then a preview and the unread count.
fn row(id: SharedString, tile: Div, name: String, time: String, line: Option<Div>, unread: usize) -> gpui::Stateful<Div> {
    let empty = line.is_none();
    let line = line.unwrap_or_else(div);
    probe::say(&name);
    div()
        .id(id.clone())
        .relative()
        .children(probe::target(|| id))
        .min_h(px(70.))
        .px(px(16.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .active(|s| s.bg(color(RAISED)))
        .child(tile)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_center()
                .self_stretch()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(16.)).line_height(px(21.)).font_weight(FontWeight::SEMIBOLD).text_color(color(TEXT)).child(name))
                        .child(div().flex_none().text_size(px(13.)).text_color(color(DIM)).child(time)),
                )
                .when(!empty, |s| s.child(div().flex().items_center().gap(px(8.)).min_w_0().child(line.flex_1().min_w_0()).when(unread > 0, |s| s.child(count_badge(unread))))),
        )
}

fn preview_line(text: String) -> Div {
    probe::say(&text);
    div().truncate().text_size(px(14.5)).line_height(px(20.)).text_color(color(MUTED)).child(text)
}

/// A bot at work (`.sl.run`).
fn working_line(text: String) -> Div {
    probe::say(&text);
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(14.5))
        .line_height(px(20.))
        .text_color(color(RUN))
        .child(icon(LOADER_CIRCLE).size(px(12.)).text_color(color(RUN)))
        .child(div().truncate().child(text))
}

/// An orange count (`.ub`).
fn count_badge(n: usize) -> Div {
    div()
        .flex_none()
        .min_w(px(20.))
        .h(px(20.))
        .px(px(6.))
        .rounded_full()
        .bg(color(ORANGE))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.))
        .font_weight(FontWeight::BOLD)
        .text_color(color(ON_ORANGE))
        .child(n.to_string())
}
