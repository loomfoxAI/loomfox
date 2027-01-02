//! A design page's Comments panel: what you asked bots to draw there, the page's comment threads
//! (open ones first, resolved ones folded to a line), a reply box per thread, and the box for a
//! new comment on the page or one of its frames. A comment goes only to the bots it @-names,
//! each as your direct message ([`super::prompt::deliver`]); one that names nobody is your own
//! note, kept in the thread and sent to no bot. A reply goes to the bots it names and the bots
//! already in its thread. Unlike a channel post, nothing here goes to every bot. Bots answer with
//! `loomfox design comment reply`, which the session host writes as theirs; only the app
//! resolves a thread.

use std::collections::HashSet;
use std::path::PathBuf;

use gpui::{AnyElement, App, Context, Entity, FontWeight, SharedString, Subscription, Window, div, prelude::*, px};
use loomfox_core::channel::{self, Mention};
use loomfox_core::design::records::{self, Anchor, Comment, Delivery, NewComment, Sent};
use loomfox_core::design::{self, Author, Design};

use super::{CARD, DIM, FG, LINE, MUTED, ago, comment_author, hex, prompt};
use crate::data::{CompanyView, DesignView};
use crate::shell::Shell;
use crate::shell::molecules::composer::picker_pill;
use crate::shell::molecules::foxes::you_avatar;
use crate::shell::organisms::prompt_input::{PromptActions, PromptInput, prompt_input};
use crate::shell::pages::channels::{Answers, answers_line, trailing_mention};
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::probed_wide;
use crate::tokens::icons::{CHECK, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::popover::Side;

/// The Comments panel's state.
pub(in crate::shell) struct Commenting {
    pub input: PromptInput,
    /// The frame a new comment is on, by id; None: the whole page.
    target: Option<String>,
    menu: bool,
    /// The thread whose reply box is open, by comment id, with the box.
    reply: Option<(String, Entity<TextInput>, Subscription)>,
    /// Resolved threads shown in full, by comment id.
    expanded: HashSet<String>,
    error: Option<String>,
    /// The @ picker's highlighted row (↑↓ move it).
    pub(super) pick: usize,
    /// The @word being typed at the end of the box, if one is: the box redraws itself as you
    /// type, but the picker above it is the page's, so a change here redraws the page.
    mention: Option<String>,
    /// The same for the open reply box.
    reply_mention: Option<String>,
    /// Files held in the open reply box, to send with the reply.
    pub(in crate::shell) reply_files: Vec<PathBuf>,
    _typed: Subscription,
}

/// Which box the @ picker is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum MentionBox {
    /// The box for a new comment.
    Comment,
    /// The open reply box under a thread.
    Reply,
    /// New design's prompt box.
    Ask,
}

impl Commenting {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        let input = PromptInput::new(t!("ds.comment_placeholder").to_string(), cx);
        let typed = cx.subscribe(&input.text, |this: &mut Shell, input, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change(_)) {
                return;
            }
            let text = input.read(cx).text();
            let mention = trailing_mention(&text).map(|(_, word)| word.to_string());
            if mention != this.ds.comment.mention {
                this.ds.comment.mention = mention;
                this.ds.comment.pick = 0;
                cx.notify();
            }
        });
        Self { input, target: None, menu: false, reply: None, expanded: HashSet::new(), error: None, pick: 0, mention: None, reply_mention: None, reply_files: Vec::new(), _typed: typed }
    }

    /// The open reply box: for tests.
    #[cfg(test)]
    pub fn reply_input(&self) -> Option<Entity<TextInput>> {
        self.reply.as_ref().map(|(_, input, _)| input.clone())
    }

    /// What the panel shows besides the boxes' text, for a cached Design tab.
    pub fn stamp(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        let mut expanded: Vec<&String> = self.expanded.iter().collect();
        expanded.sort();
        (&self.target, self.menu, self.reply.as_ref().map(|(id, ..)| id), expanded, &self.error, self.pick, &self.mention, &self.reply_mention).hash(hasher);
        (&self.input.files, &self.reply_files).hash(hasher);
    }

    /// Back to the defaults, for another design or page.
    pub fn reset(&mut self) {
        self.target = None;
        self.menu = false;
        self.reply = None;
        self.reply_files.clear();
        self.error = None;
        self.pick = 0;
        self.reply_mention = None;
    }
}

/// The bots the comment box's @ picker offers for the word typed after `@`: hired bots whose id
/// or name starts with it, at most six.
fn mention_picks<'a>(company: &'a CompanyView, word: &str) -> Vec<&'a crate::data::FoxView> {
    let word = word.to_lowercase();
    prompt::hired(company).into_iter().filter(|fox| fox.id.to_lowercase().starts_with(&word) || fox.name.to_lowercase().starts_with(&word)).take(6).collect()
}

/// The hired bots `text` @-names, in the order named. `@you` and `@channel` name no bot.
pub(in crate::shell) fn named_bots(company: &CompanyView, text: &str) -> Vec<String> {
    let bots: Vec<(&str, &str)> = company.profiles.iter().filter(|fox| !fox.pending).map(|fox| (fox.id.as_str(), fox.name.as_str())).collect();
    let mut named: Vec<String> = Vec::new();
    for mention in channel::mentions_among(&bots, text) {
        if let Mention::Worker(id) = mention
            && !named.contains(&id)
        {
            named.push(id);
        }
    }
    named
}

/// Who gets `text` as a comment (or, with `thread`, as a reply in it), as sending will call
/// them: the bots it @-names, and in a thread the bots already in it too. A bot is in a thread
/// once it answered there or you @-named it there; who a comment was sent to isn't enough, as
/// comments from before named nobody and went to every bot. Empty: nobody, your own note.
pub(in crate::shell) fn comment_to(company: &CompanyView, text: &str, thread: Option<&Comment>) -> Vec<String> {
    let mut to = named_bots(company, text);
    let Some(comment) = thread else { return to };
    let answers = |id: &str| company.profile(id).is_some_and(|fox| !fox.pending && fox.paused_reason.is_none());
    let yours = |author: &Author| matches!(author, Author::Person(id) if id == loomfox_core::fox::GOD);
    let mut in_thread: Vec<String> = Vec::new();
    if yours(&comment.author) {
        in_thread.extend(named_bots(company, &comment.text));
    }
    for reply in &comment.replies {
        match &reply.author {
            Author::Bot(id) => in_thread.push(id.clone()),
            author if yours(author) => in_thread.extend(named_bots(company, &reply.text)),
            _ => {},
        }
    }
    for id in in_thread {
        if answers(&id) && !to.contains(&id) {
            to.push(id);
        }
    }
    to
}

/// "Iris answers", "Iris and Maya answer" for `ids`; with nobody, that it stays yours and how to
/// ask a bot.
pub(in crate::shell) fn who_answers(company: &CompanyView, ids: &[String]) -> String {
    if ids.is_empty() {
        return t!("ds.only_you").to_string();
    }
    answers_line(company, &Answers::Bots(ids.to_vec()))
}

/// "Fern", "Fern and Reed", "Fern, Reed and Wren".
fn names(company: &CompanyView, ids: &[&str]) -> String {
    let names: Vec<String> = ids.iter().map(|id| prompt::bot_name(company, id)).collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => t!("common.and_list", rest = rest.join(", "), last = last).into_owned(),
    }
}

/// What came of sending one of your comments or replies, a line each: sent, sending, waiting
/// for your OK, or not reached (the bool: said as a problem).
/// `held` says where each bot still waiting for your OK says so: once on the page, on the newest
/// entry it waits on ([`held_lines`]); gone once you allow it.
pub(super) fn delivery_lines(company: &CompanyView, id: &str, to: &[Delivery], held: &Held) -> Vec<(String, bool)> {
    let of = |want: fn(&Option<Sent>) -> bool| to.iter().filter(|delivery| want(&delivery.sent)).map(|delivery| delivery.bot.as_str()).collect::<Vec<_>>();
    let mut lines = Vec::new();
    let sending = of(|sent| sent.is_none());
    if !sending.is_empty() {
        lines.push((t!("ds.comment_sending", bots = names(company, &sending)).to_string(), false));
    }
    let sent = of(|sent| matches!(sent, Some(Sent::Run { .. })));
    if !sent.is_empty() {
        lines.push((t!("ds.comment_sent", bots = names(company, &sent)).to_string(), false));
    }
    for delivery in to {
        match &delivery.sent {
            Some(Sent::Held { .. }) if held.get(&delivery.bot).is_some_and(|at| at == id) => lines.push((t!("ds.comment_held", bot = prompt::bot_name(company, &delivery.bot)).to_string(), false)),
            Some(Sent::Failed { why }) => lines.push((t!("ds.comment_failed", bot = prompt::bot_name(company, &delivery.bot), why = why).to_string(), true)),
            _ => {},
        }
    }
    lines
}

/// Bot id to the comment or reply (by id) its "waiting for your OK" line shows under.
pub(super) type Held = std::collections::HashMap<String, String>;

/// Where each bot still waiting for your OK on its folder says so, once among `comments`: under
/// the newest comment or reply of yours it was held on. A bot you allowed since (its request
/// answered, or covered by a wider grant) says nothing.
pub(super) fn held_lines(company: &CompanyView, comments: &[&Comment]) -> Held {
    let mut held = Held::new();
    let mut newest: std::collections::HashMap<String, String> = Default::default();
    let entries = comments.iter().flat_map(|comment| std::iter::once((&comment.id, &comment.created, &comment.to)).chain(comment.replies.iter().map(|reply| (&reply.id, &reply.created, &reply.to))));
    for (id, created, to) in entries {
        for delivery in to.iter().filter(|delivery| matches!(delivery.sent, Some(Sent::Held { .. }))) {
            if newest.get(&delivery.bot).is_none_or(|at| created >= at) {
                newest.insert(delivery.bot.clone(), created.clone());
                held.insert(delivery.bot.clone(), id.clone());
            }
        }
    }
    let waiting = |bot: &str| {
        loomfox_core::workflow_chat::held_by(&company.path, bot, &company.home.approvals).is_some_and(|item| item.status != loomfox_core::approval::Status::Declined)
    };
    held.retain(|bot, _| waiting(bot));
    held
}

/// Where a comment is: "on A · Email", "on A", or "on the page".
fn place(shell: &Shell, page: Option<&design::Page>, comment: &Comment) -> String {
    if comment.version.is_empty() {
        return t!("ds.on_page").into();
    }
    let version = page.and_then(|page| page.version(&comment.version));
    let label = version.map(|version| version.label.clone()).unwrap_or_else(|| comment.version.clone());
    if let (Some(Anchor::Layer { layer }), Some(version)) = (&comment.anchor, version) {
        let named = shell.outline(version).iter().find(|each| each.id == *layer).map(|each| if each.text.is_empty() { each.tag.clone() } else { each.text.clone() });
        if let Some(named) = named {
            return t!("ds.on_layer", frame = label, layer = named).into();
        }
    }
    t!("ds.on_frame", frame = label).into()
}

impl Shell {
    /// The Comments panel for the shown page.
    pub(super) fn design_comments(&self, company: &CompanyView, view: &DesignView, page: Option<&design::Page>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let all: Vec<&Comment> = view.records.as_ref().map(|records| records.comments.iter().filter(|comment| page.is_some_and(|page| comment.page == page.id)).collect()).unwrap_or_default();
        // What you asked bots to draw on this page, as your words: the brief and each ask since,
        // under the threads.
        let asks: Vec<AnyElement> = view
            .asks
            .iter()
            .filter(|(ask, _)| page.is_some_and(|page| ask.pages.iter().any(|asked| asked.page == page.id)))
            .enumerate()
            .map(|(ix, (ask, _))| {
                let bot = prompt::bot_name(company, &ask.bot);
                let place = t!("ds.asked", bot = bot, frames = crate::i18n::count(ask.count as usize, "ds.frames")).to_string();
                probed_wide(
                    format!("ds-asked-{ix}"),
                    card()
                        .child(div().truncate().text_size(px(12.5)).text_color(hex(MUTED)).child(place))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(you_avatar(16.0, theme))
                                .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(FG)).child(t!("ds.you").to_string()))
                                .child(div().text_size(px(12.0)).text_color(hex(DIM)).child(ago(&ask.at))),
                        )
                        .child(div().w_full().text_size(px(13.0)).line_height(px(19.0)).text_color(hex(FG)).child(ask.text.clone())),
                )
            })
            .collect();
        let tab = self.ds_side_tabs(cx);
        let open: Vec<&Comment> = all.iter().copied().filter(|comment| !comment.resolved).collect();
        let resolved: Vec<&Comment> = all.iter().copied().filter(|comment| comment.resolved).collect();
        let held = held_lines(company, &all);
        let mut list: Vec<AnyElement> = Vec::new();
        if all.is_empty() && asks.is_empty() {
            list.push(probed_wide("ds-no-comments", div().w_full().text_size(px(13.0)).line_height(px(19.0)).text_color(hex(MUTED)).child(t!("ds.no_comments").to_string())));
        }
        for (ix, comment) in open.iter().enumerate() {
            list.push(self.thread(company, view, page, comment, ix, &held, theme, cx));
        }
        for (ix, comment) in resolved.iter().enumerate() {
            list.push(self.resolved_thread(company, view, page, comment, ix, &held, theme, cx));
        }
        div()
            .flex_none()
            .w(px(320.0))
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(hex(LINE))
            .child(tab)
            .child(div().id("ds-comments").flex_1().min_h_0().overflow_y_scroll().p(px(12.0)).flex().flex_col().gap(px(10.0)).children(list).children(asks))
            .children(page.map(|page| self.comment_box(company, view, page, theme, cx)))
            .into_any_element()
    }

    /// An open thread: where it is, the comment and its replies, what came of sending yours,
    /// Resolve, and Reply (or the reply box, while open).
    #[allow(clippy::too_many_arguments)]
    fn thread(&self, company: &CompanyView, view: &DesignView, page: Option<&design::Page>, comment: &Comment, ix: usize, held: &Held, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let replies = comment.replies.len();
        let id = comment.id.clone();
        let resolve = div().flex().child(probed(format!("ds-resolve-{ix}"), Button::new(("ds-resolve", ix), "")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .icon_only()
                    .leading(icon(CHECK).size(px(14.0)).text_color(hex(MUTED)))
                    .on_click(cx.listener(move |this, _, _, cx| this.dsc_resolve(&id, true, cx))),));
        let resolve = crate::ui::tooltip::Tooltip::new(("ds-resolve-tip", ix), t!("ds.resolve").to_string()).trigger(resolve);
        let mut body = card()
            .overflow_hidden()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(hex(MUTED)).child(place(self, page, comment)))
                    .children((replies > 0).then(|| div().flex_none().text_size(px(12.5)).text_color(hex(MUTED)).child(crate::i18n::count(replies, "ds.replies"))))
                    .child(resolve),
            )
            .child(entry(company, &comment.id, &comment.author, &comment.text, &comment.created, &comment.to, &comment.files, held, theme));
        for reply in &comment.replies {
            body = body.child(entry(company, &reply.id, &reply.author, &reply.text, &reply.created, &reply.to, &reply.files, held, theme));
        }
        let footer = match &self.ds.comment.reply {
            Some((open, input, _)) if *open == comment.id => {
                let text = input.read(cx).text().to_string();
                let to = comment_to(company, &text, Some(comment));
                let (picker, choices) = self.mention_picker(company, &text, MentionBox::Reply, theme, cx);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(picker)
                    .capture_key_down(self.mention_keys(choices, input.clone(), MentionBox::Reply, cx))
                    .child({
                        // The same box as a new comment's, files and all.
                        let held = PromptInput { text: input.clone(), files: self.ds.comment.reply_files.clone() };
                        let (weak, id) = (cx.entity().downgrade(), comment.id.clone());
                        let actions = self.dsc_actions(MentionBox::Reply, std::rc::Rc::new(move |window, cx| {
                            let _ = weak.update(cx, |this, cx| this.dsc_reply_send(&id, window, cx));
                        }), Vec::new(), cx);
                        probed_wide(format!("ds-reply-box-{ix}"), div().w_full().child(prompt_input("ds-reply", &held, None, actions, theme, cx)))
                    })
                    .child(probed_wide(format!("ds-reply-who-{ix}"), div().w_full().text_size(px(12.5)).text_color(hex(MUTED)).child(who_answers(company, &to))))
                    .into_any_element()
            },
            _ => {
                let id = comment.id.clone();
                div().flex().child(probed(format!("ds-reply-{ix}"), Button::new(("ds-reply", ix), t!("ds.reply").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(cx.listener(move |this, _, window, cx| this.dsc_reply_open(&id, window, cx))))).into_any_element()
            },
        };
        let _ = view;
        probed_wide(format!("ds-comment-{ix}"), body.child(footer))
    }

    /// A resolved thread, folded to one line with Reopen; pressing the line shows it all.
    #[allow(clippy::too_many_arguments)]
    fn resolved_thread(&self, company: &CompanyView, view: &DesignView, page: Option<&design::Page>, comment: &Comment, ix: usize, held: &Held, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let _ = view;
        let expanded = self.ds.comment.expanded.contains(&comment.id);
        let (who, _) = comment_author(company, &comment.author, theme);
        let (toggle, reopen) = (comment.id.clone(), comment.id.clone());
        let line = div()
            .id(("ds-resolved-line", ix))
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .child(icon(CHECK).size(px(13.0)).text_color(hex(DIM)))
            .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(hex(MUTED)).child(t!("ds.resolved_line", who = who, text = comment.text.clone()).to_string()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.ds.comment.expanded.remove(&toggle) {
                    this.ds.comment.expanded.insert(toggle.clone());
                }
                cx.notify();
            }));
        let mut body = card().opacity(if expanded { 1.0 } else { 0.85 }).gap(px(10.0)).child(probed_wide(format!("ds-resolved-line-{ix}"), line));
        if expanded {
            body = body.child(div().truncate().text_size(px(12.5)).text_color(hex(MUTED)).child(place(self, page, comment)));
            body = body.child(entry(company, &comment.id, &comment.author, &comment.text, &comment.created, &comment.to, &comment.files, held, theme));
            for reply in &comment.replies {
                body = body.child(entry(company, &reply.id, &reply.author, &reply.text, &reply.created, &reply.to, &reply.files, held, theme));
            }
        }
        body = body.child(div().flex().child(probed(format!("ds-reopen-{ix}"), Button::new(("ds-reopen", ix), t!("ds.reopen").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(cx.listener(move |this, _, _, cx| this.dsc_resolve(&reopen, false, cx))))));
        probed_wide(format!("ds-resolved-{ix}"), body)
    }

    /// The box for a new comment: on the whole page or one of its frames (the chip), with who
    /// gets it under it.
    fn comment_box(&self, company: &CompanyView, view: &DesignView, page: &design::Page, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.ds.comment;
        let target = state.target.as_deref().and_then(|id| page.version(id));
        let value = match target {
            Some(version) => t!("ds.on_frame_chip", frame = version.label.clone()).to_string(),
            None => t!("ds.on_page_chip").to_string(),
        };
        let pill = picker_pill("dsc-target-pill".into(), None, None, value, theme);
        let mut menu = DropdownMenu::new(SharedString::from("dsc-target-menu"), state.menu).side(Side::Top).width(px(220.0)).trigger(pill).on_open_change(cx.listener(|this, open: &bool, _, cx| {
            this.ds.comment.menu = *open;
            cx.notify();
        }));
        menu = menu.item(MenuItem::new(t!("ds.on_page_chip").to_string()).radio(target.is_none()).on_select(cx.listener(|this, _, _, cx| {
            this.ds.comment.target = None;
            this.ds.comment.menu = false;
            cx.notify();
        })));
        for version in &page.versions {
            let id = version.id.clone();
            let label = match &version.title {
                Some(title) => format!("{} · {title}", version.label),
                None => version.label.clone(),
            };
            menu = menu.item(MenuItem::new(label).radio(target.is_some_and(|target| target.id == version.id)).on_select(cx.listener(move |this, _, _, cx| {
                this.ds.comment.target = Some(id.clone());
                this.ds.comment.menu = false;
                cx.notify();
            })));
        }
        let text = state.input.text.read(cx).text().to_string();
        let to = comment_to(company, &text, None);
        let this = cx.entity().downgrade();
        let actions = self.dsc_actions(MentionBox::Comment, std::rc::Rc::new(move |window, cx| {
            let _ = this.update(cx, |this, cx| this.dsc_send(window, cx));
        }), vec![probed("dsc-target", menu.into_any_element())], cx);
        let _ = view;
        let error = state.error.clone().map(|error| probed_wide("dsc-error", div().w_full().text_size(px(12.5)).text_color(theme.destructive).child(error)));
        let (picker, choices) = self.mention_picker(company, &text, MentionBox::Comment, theme, cx);
        div()
            .flex_none()
            .p(px(12.0))
            .border_t_1()
            .border_color(hex(LINE))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .children(picker)
            .capture_key_down(self.mention_keys(choices, state.input.text.clone(), MentionBox::Comment, cx))
            .child(probed("dsc", div().w_full().child(prompt_input("dsc", &state.input, None, actions, theme, cx))))
            .child(probed_wide("dsc-who", div().w_full().text_size(px(12.5)).line_height(px(17.0)).text_color(hex(MUTED)).child(who_answers(company, &to))))
            .children(error)
            .into_any_element()
    }

    /// The @ picker for `text` in `which` box while an @word is typed at its end: the hired bots
    /// it may name (at most six), with their pictures, to sit above that box; and their ids.
    pub(super) fn mention_picker(&self, company: &CompanyView, text: &str, which: MentionBox, theme: &Theme, cx: &mut Context<Self>) -> (Option<AnyElement>, Vec<String>) {
        let choices: Vec<&crate::data::FoxView> = trailing_mention(text).map(|(_, word)| mention_picks(company, word)).unwrap_or_default();
        let ids: Vec<String> = choices.iter().map(|fox| fox.id.clone()).collect();
        if choices.is_empty() {
            return (None, ids);
        }
        let place = match which {
            MentionBox::Comment => "dsc",
            MentionBox::Reply => "ds-reply",
            MentionBox::Ask => "ds-ask",
        };
        let current = self.ds.comment.pick.min(choices.len() - 1);
        let rows = choices.iter().enumerate().map(|(ix, fox)| {
            let pick = fox.id.clone();
            probed_wide(
                format!("{place}-pick-{ix}"),
                div()
                    .id((place, ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .when(ix == current, |this| this.bg(theme.accent))
                    .hover(|this| this.bg(theme.accent))
                    .child(crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 22.0))
                    .child(div().flex_none().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(FG)).child(fox.name.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(hex(MUTED)).child(fox.role.clone().unwrap_or_default()))
                    .on_click(cx.listener(move |this, _, window, cx| this.dsc_pick(which, &pick, window, cx))),
            )
        });
        let list = probed_wide(format!("{place}-picker"), div().w_full().flex().flex_col().p(px(4.0)).rounded(px(10.0)).border_1().border_color(hex(LINE)).bg(hex(CARD)).children(rows));
        (Some(list), ids)
    }

    /// The @ picker's keys for `which` box: with it open ↑↓ move its highlight and ↵ or Tab take
    /// it, before the box sends; an IME's keys stay its own.
    pub(super) fn mention_keys(&self, ids: Vec<String>, input: Entity<TextInput>, which: MentionBox, cx: &mut Context<Self>) -> impl Fn(&gpui::KeyDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
            let keys = &event.keystroke;
            if ids.is_empty() || keys.modifiers.modified() || input.read(cx).is_composing() {
                return;
            }
            let n = ids.len();
            let current = this.ds.comment.pick.min(n - 1);
            match keys.key.as_str() {
                "down" => this.ds.comment.pick = (current + 1) % n,
                "up" => this.ds.comment.pick = (current + n - 1) % n,
                "enter" | "tab" => {
                    cx.stop_propagation();
                    let id = ids[current].clone();
                    this.dsc_pick(which, &id, window, cx);
                    return;
                },
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
        })
    }

    /// Takes bot `id` from the @ picker for the @word being typed in `which` box: its name when
    /// that is one word (mentions resolve names too), else its id.
    pub(in crate::shell) fn dsc_pick(&mut self, which: MentionBox, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = match which {
            MentionBox::Comment => self.ds.comment.input.text.clone(),
            MentionBox::Reply => match &self.ds.comment.reply {
                Some((_, input, _)) => input.clone(),
                None => return,
            },
            MentionBox::Ask => self.ds.ask.input.text.clone(),
        };
        let text = input.read(cx).text().to_string();
        let Some((at, _)) = trailing_mention(&text) else { return };
        let name = self.current_company().and_then(|company| company.profile(id)).map(|fox| fox.name.clone()).unwrap_or_default();
        let word = if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') { name } else { id.to_string() };
        let text = format!("{}@{word} ", &text[..at]);
        self.ds.comment.pick = 0;
        input.update(cx, |input, cx| input.set_text(text, window, cx));
        let handle = gpui::Focusable::focus_handle(input.read(cx), cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Types `text` into the comment box: for screenshots and tests.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn dsc_compose(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.ds.comment.input.text.update(cx, |input, cx| input.set_text(text.to_string(), window, cx));
    }

    /// Puts a new comment on frame `id` of the shown page (None: the whole page): for
    /// screenshots and tests.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn dsc_target(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        self.ds.comment.target = id.map(str::to_string);
        cx.notify();
    }

    /// The design and page shown, when on a design's page or its Design tab.
    fn shown_design(&self, cx: &App) -> Option<(std::path::PathBuf, Design, String)> {
        let company = self.current_company()?;
        let id = self.shown_design_id(cx)?;
        let view = company.designs.iter().find(|view| view.design.id == id)?;
        let page = super::shown_page(view, self.ds.page.as_deref())?;
        Some((company.path.clone(), view.design.clone(), page.id.clone()))
    }

    /// Posts what the comment box says on the shown page and sends it to who answers.
    pub(in crate::shell) fn dsc_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let files = self.ds.comment.input.files.clone();
        let text = with_files(self.ds.comment.input.text.read(cx).text().trim(), &files);
        let Some((path, made, page)) = self.shown_design(cx) else { return };
        if text.is_empty() {
            return;
        }
        let Some(company) = self.current_company() else { return };
        let to = comment_to(company, &text, None);
        let version = self.ds.comment.target.clone().filter(|id| made.page(&page).is_some_and(|page| page.version(id).is_some())).unwrap_or_default();
        let new = NewComment { page, version, anchor: None, author: Author::Person(loomfox_core::fox::GOD.into()), text, to };
        match records::comment(&path, &made, new) {
            Ok(comment) => {
                self.ds.comment.error = None;
                self.ds.comment.input.text.update(cx, |input, cx| input.set_text("", window, cx));
                self.ds.comment.input.files.clear();
                let message = design::comment_message(&made, &comment, None);
                let bots = comment.to.iter().map(|delivery| delivery.bot.clone()).collect();
                self.send_comment(path, made, comment.id.clone(), message, bots, files, cx);
            },
            Err(error) => self.ds.comment.error = Some(error),
        }
        self.reload(cx);
        cx.notify();
    }

    /// Opens the reply box under comment `id`, taking the keys.
    pub(in crate::shell) fn dsc_reply_open(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // The same box as a new comment's: lines wrap, Return sends.
        let input = cx.new(|cx| crate::ui::textarea::Textarea::new(cx).multi_line(3).placeholder(t!("ds.reply_placeholder").to_string()).bare());
        let comment = id.to_string();
        let sub = cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Submit(_) => this.dsc_reply_send(&comment, window, cx),
            InputEvent::Change(text) => {
                let mention = trailing_mention(text).map(|(_, word)| word.to_string());
                if mention != this.ds.comment.reply_mention {
                    this.ds.comment.reply_mention = mention;
                    this.ds.comment.pick = 0;
                }
                cx.notify();
            },
        });
        window.focus(&gpui::Focusable::focus_handle(input.read(cx), cx), cx);
        self.ds.comment.reply = Some((id.to_string(), input, sub));
        self.ds.comment.reply_files.clear();
        cx.notify();
    }

    /// Sends what the reply box under comment `id` says, as your reply in its thread.
    pub(in crate::shell) fn dsc_reply_send(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((open, input, _)) = &self.ds.comment.reply else { return };
        if open != id {
            return;
        }
        let files = self.ds.comment.reply_files.clone();
        let text = with_files(input.read(cx).text().trim(), &files);
        if text.is_empty() {
            return;
        }
        let input = input.clone();
        let Some((path, made, _)) = self.shown_design(cx) else { return };
        let Some(company) = self.current_company() else { return };
        let records = records::read(&path, &made);
        let Some(comment) = records.comments.iter().find(|comment| comment.id == id) else { return };
        let to = comment_to(company, &text, Some(comment));
        match records::reply(&path, &made, id, Author::Person(loomfox_core::fox::GOD.into()), &text, to) {
            Ok(reply) => {
                self.ds.comment.error = None;
                input.update(cx, |input, cx| input.set_text("", window, cx));
                self.ds.comment.reply_files.clear();
                let message = design::comment_message(&made, comment, Some(&reply));
                let bots = reply.to.iter().map(|delivery| delivery.bot.clone()).collect();
                self.send_comment(path, made, reply.id.clone(), message, bots, files, cx);
            },
            Err(error) => self.ds.comment.error = Some(error),
        }
        self.reload(cx);
        cx.notify();
    }

    /// Resolves comment `id` on the shown design, or opens it again.
    pub(in crate::shell) fn dsc_resolve(&mut self, id: &str, resolved: bool, cx: &mut Context<Self>) {
        let Some((path, made, _)) = self.shown_design(cx) else { return };
        match records::resolve(&path, &made, id, resolved) {
            Ok(()) => {
                self.ds.comment.error = None;
                if resolved && self.ds.comment.reply.as_ref().is_some_and(|(open, _, _)| open == id) {
                    self.ds.comment.reply = None;
                }
                self.ds.comment.expanded.remove(id);
            },
            Err(error) => self.ds.comment.error = Some(error),
        }
        self.reload(cx);
        cx.notify();
    }

    /// Sends `message` (comment or reply `id`) to each of `bots` off the UI thread, noting what
    /// came of each: one that can't be reached doesn't keep it from the others. `files` go with
    /// it, copied into each bot's conversation folder (where its agent reads them) and named at
    /// the message's end; the thread shows them as kept for the first.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn send_comment(&mut self, company: std::path::PathBuf, made: Design, id: String, message: String, bots: Vec<String>, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        if bots.is_empty() {
            if !files.is_empty()
                && let Err(error) = records::attached(&company, &made, &id, files)
            {
                self.ds.comment.error = Some(error);
            }
            return;
        }
        let job = cx.background_executor().spawn(async move {
            let mut errors = Vec::new();
            let mut shown = files.is_empty();
            for bot in bots {
                let mut message = message.clone();
                if !files.is_empty() {
                    let folder = loomfox_core::workflow_chat::files_dir(&company, &bot);
                    match crate::shell::molecules::attachments::attach_into(&folder, &files) {
                        Ok(names) => {
                            let kept: Vec<PathBuf> = names.into_iter().map(|name| folder.join(name)).collect();
                            let paths: Vec<String> = kept.iter().map(|file| file.display().to_string()).collect();
                            message = format!("{message}\n(They attached these files: {})", paths.join(", "));
                            if !shown {
                                shown = true;
                                if let Err(error) = records::attached(&company, &made, &id, kept) {
                                    errors.push(error);
                                }
                            }
                        },
                        Err(error) => errors.push(error),
                    }
                }
                let sent = prompt::deliver(&company, &bot, &message);
                if let Err(error) = records::delivered(&company, &made, &id, &bot, sent) {
                    errors.push(error);
                }
            }
            errors
        });
        cx.spawn(async move |this, cx| {
            let errors = job.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(error) = errors.into_iter().next() {
                    this.ds.comment.error = Some(error);
                }
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

/// The text a comment or reply is sent with: what you wrote, else the files' names (a message
/// may be only files).
fn with_files(text: &str, files: &[PathBuf]) -> String {
    if !text.is_empty() || files.is_empty() {
        return text.to_string();
    }
    files.iter().filter_map(|file| file.file_name()).map(|name| name.to_string_lossy().into_owned()).collect::<Vec<_>>().join(", ")
}

impl Shell {
    /// The files held in `which` box.
    fn dsc_files(&mut self, which: MentionBox) -> &mut Vec<PathBuf> {
        match which {
            MentionBox::Comment => &mut self.ds.comment.input.files,
            MentionBox::Reply => &mut self.ds.comment.reply_files,
            MentionBox::Ask => &mut self.ds.ask.input.files,
        }
    }

    /// Holds `paths` (picked, dropped or pasted) in `which` box, each once.
    pub(in crate::shell) fn dsc_hold(&mut self, which: MentionBox, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        crate::shell::molecules::attachments::add_unique(self.dsc_files(which), paths);
        cx.notify();
    }

    /// + in `which` box: pick files to send with it.
    fn dsc_pick_files(&mut self, which: MentionBox, cx: &mut Context<Self>) {
        #[cfg(feature = "screenshot")]
        if let Some(paths) = std::env::var_os("LOOMFOX_PICK_FILES") {
            self.dsc_hold(which, std::env::split_paths(&paths).filter(|path| !path.as_os_str().is_empty()).collect(), cx);
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some(t!("dm.attach").into_owned().into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| this.dsc_hold(which, paths, cx));
        })
        .detach();
    }

    /// What `which` box does, as the other composers: + picks files, a drop or a pasted picture
    /// holds them, × takes one out, and `send` sends.
    fn dsc_actions(&self, which: MentionBox, send: crate::shell::organisms::prompt_input::Action, pickers: Vec<AnyElement>, cx: &mut Context<Self>) -> PromptActions {
        let (pick, remove, add) = (cx.entity().downgrade(), cx.entity().downgrade(), cx.entity().downgrade());
        PromptActions {
            attach: Some(std::rc::Rc::new(move |_, cx| {
                let _ = pick.update(cx, |this, cx| this.dsc_pick_files(which, cx));
            })),
            remove: std::rc::Rc::new(move |ix, _, cx| {
                let _ = remove.update(cx, |this, cx| {
                    let files = this.dsc_files(which);
                    if ix < files.len() {
                        files.remove(ix);
                    }
                    cx.notify();
                });
            }),
            send,
            pickers,
            add: Some(std::rc::Rc::new(move |paths, _, cx| {
                let _ = add.update(cx, |this, cx| this.dsc_hold(which, paths, cx));
            })),
            menu: None,
            note: None,
        }
    }
}

/// A thread's card.
fn card() -> gpui::Div {
    div().w_full().min_w_0().flex().flex_col().gap(px(6.0)).p(px(12.0)).rounded(px(10.0)).border_1().border_color(hex(LINE)).bg(hex(CARD))
}

/// One comment or reply: who (from Loomfox's records: you are "You"), when, the words, and
/// what came of sending yours.
#[allow(clippy::too_many_arguments)]
fn entry(company: &CompanyView, id: &str, author: &Author, text: &str, created: &str, to: &[Delivery], files: &[PathBuf], held: &Held, theme: &Theme) -> gpui::Div {
    let (name, face) = comment_author(company, author, theme);
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(face)
                .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(FG)).child(name))
                .child(div().text_size(px(12.0)).text_color(hex(DIM)).child(ago(created))),
        )
        .child(div().w_full().text_size(px(13.0)).line_height(px(19.0)).text_color(hex(FG)).child(text.to_string()))
        .children(crate::shell::molecules::composer::message_files(&format!("ds-files-{id}"), files, theme).map(|files| probed_wide(format!("ds-files-{id}"), files)))
        .children(delivery_lines(company, id, to, held).into_iter().map(|(line, problem)| {
            div().w_full().text_size(px(12.0)).line_height(px(17.0)).text_color(if problem { theme.destructive } else { hex(DIM) }).child(line)
        }))
}
