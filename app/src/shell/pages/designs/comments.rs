//! A design page's Comments panel: what you asked bots to draw there, the page's comment threads
//! (open ones first, resolved ones folded to a line), a reply box per thread, and the box for a
//! new comment on the page or one of its versions. A comment goes where a channel post would:
//! to the bots it @-names, else to every hired, unpaused bot (projects don't list bots of their
//! own yet), each as your direct message ([`super::prompt::deliver`]). A reply with no name goes
//! to the thread's bots. Bots answer with `loomfox design comment reply`, which the session host
//! writes as theirs; only the app resolves a thread.

use std::collections::HashSet;

use gpui::{AnyElement, Context, Entity, FontWeight, SharedString, Subscription, Window, div, prelude::*, px};
use loomfox_core::channel::{self, ChannelBot, Mention};
use loomfox_core::design::records::{self, Anchor, Comment, Delivery, NewComment, Sent};
use loomfox_core::design::{self, Author, Design};

use super::{CARD, DIM, FG, LINE, MUTED, ORANGE, ago, comment_author, hex, prompt};
use crate::data::{CompanyView, DesignView};
use crate::shell::Shell;
use crate::shell::molecules::composer::picker_pill;
use crate::shell::molecules::foxes::you_avatar;
use crate::shell::organisms::prompt_input::{PromptActions, PromptInput, prompt_input};
use crate::shell::pages::channels::{Answers, answers_line};
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{Page, probed_wide};
use crate::tokens::icons::{CHECK, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::popover::Side;

/// The Comments panel's state.
pub(in crate::shell) struct Commenting {
    pub input: PromptInput,
    /// The version a new comment is on, by id; None: the whole page.
    target: Option<String>,
    menu: bool,
    /// The thread whose reply box is open, by comment id, with the box.
    reply: Option<(String, Entity<TextInput>, Subscription)>,
    /// Resolved threads shown in full, by comment id.
    expanded: HashSet<String>,
    error: Option<String>,
    /// The thread open beside its pin on the canvas, and lit here, by comment id.
    pub open: Option<String>,
    /// A new comment goes on the layer selected on the canvas, while there is one; choosing a
    /// place in the box's menu stops that until the next selection.
    pub on_selection: bool,
}

impl Commenting {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            input: PromptInput::new(t!("ds.comment_placeholder").to_string(), cx),
            target: None,
            menu: false,
            reply: None,
            expanded: HashSet::new(),
            error: None,
            open: None,
            on_selection: true,
        }
    }

    /// The open reply box: for tests.
    #[cfg(test)]
    pub fn reply_input(&self) -> Option<Entity<TextInput>> {
        self.reply.as_ref().map(|(_, input, _)| input.clone())
    }

    /// Back to the defaults, for another design or page.
    pub fn reset(&mut self) {
        self.target = None;
        self.menu = false;
        self.reply = None;
        self.error = None;
        self.open = None;
        self.on_selection = true;
    }

    /// Its place menu is open (over the canvas, which hides under it).
    pub fn menu_open(&self) -> bool {
        self.menu
    }
}

/// Who gets `text` as a comment (or, with `thread`, as a reply in it), as sending will call
/// them: the bots it @-names; else, in a thread, the bots already in it (sent to, or replying)
/// that can answer; else every hired, unpaused bot. Empty only when none can answer.
pub(in crate::shell) fn comment_to(company: &CompanyView, text: &str, thread: Option<&Comment>) -> Vec<String> {
    let bots: Vec<(&str, &str)> = company.profiles.iter().filter(|fox| !fox.pending).map(|fox| (fox.id.as_str(), fox.name.as_str())).collect();
    let named: Vec<String> = channel::mentions_among(&bots, text)
        .into_iter()
        .filter_map(|mention| match mention {
            Mention::Worker(id) => Some(id),
            // `@you` and `@channel` call no bot: as if nobody was named.
            _ => None,
        })
        .collect();
    if !named.is_empty() {
        return named;
    }
    let answers = |id: &str| company.profile(id).is_some_and(|fox| !fox.pending && fox.paused_reason.is_none());
    if let Some(comment) = thread {
        let mut in_thread: Vec<String> = Vec::new();
        let repliers = comment.replies.iter().filter_map(|reply| match &reply.author {
            Author::Bot(id) => Some(id.as_str()),
            _ => None,
        });
        for id in comment.to.iter().map(|delivery| delivery.bot.as_str()).chain(repliers) {
            if answers(id) && !in_thread.iter().any(|each| each == id) {
                in_thread.push(id.to_string());
            }
        }
        if !in_thread.is_empty() {
            return in_thread;
        }
    }
    let all: Vec<ChannelBot> = company.profiles.iter().map(|fox| ChannelBot { id: &fox.id, pending: fox.pending, paused: fox.paused_reason.is_some() }).collect();
    channel::pick_everyone(&[], &all)
}

/// "Fern and Reed answer" for `ids`; never "Nobody answers" while a bot is hired.
pub(in crate::shell) fn who_answers(company: &CompanyView, ids: &[String]) -> String {
    let answers = if ids.is_empty() { Answers::Nobody } else { Answers::Bots(ids.to_vec()) };
    answers_line(company, &answers)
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
pub(super) fn delivery_lines(company: &CompanyView, to: &[Delivery]) -> Vec<(String, bool)> {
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
            Some(Sent::Held { .. }) => lines.push((t!("ds.comment_held", bot = prompt::bot_name(company, &delivery.bot)).to_string(), false)),
            Some(Sent::Failed { why }) => lines.push((t!("ds.comment_failed", bot = prompt::bot_name(company, &delivery.bot), why = why).to_string(), true)),
            _ => {},
        }
    }
    lines
}

/// Where a comment is: "on A · Email", "on A", or "on the page".
pub(super) fn place(shell: &Shell, page: Option<&design::Page>, comment: &Comment) -> String {
    if comment.version.is_empty() {
        return t!("ds.on_page").into();
    }
    let version = page.and_then(|page| page.version(&comment.version));
    let label = version.map(|version| version.label.clone()).unwrap_or_else(|| comment.version.clone());
    if let (Some(Anchor::Layer { layer }), Some(version)) = (&comment.anchor, version) {
        let named = shell.outline(version).iter().find(|each| each.id == *layer).map(|each| if each.text.is_empty() { each.tag.clone() } else { each.text.clone() });
        if let Some(named) = named {
            return t!("ds.on_layer", version = label, layer = named).into();
        }
    }
    t!("ds.on_version", version = label).into()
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
                let place = t!("ds.asked", bot = bot, versions = crate::i18n::count(ask.count as usize, "ds.versions")).to_string();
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
        let tab = div()
            .flex_none()
            .px(px(12.0))
            .pt(px(12.0))
            .border_b_1()
            .border_color(hex(LINE))
            .child(
                div()
                    .pb(px(9.0))
                    .border_b_2()
                    .border_color(hex(ORANGE))
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hex(FG))
                    .w_auto()
                    .flex()
                    .child(t!("ds.comments_tab").to_string()),
            );
        let open: Vec<&Comment> = all.iter().copied().filter(|comment| !comment.resolved).collect();
        let resolved: Vec<&Comment> = all.iter().copied().filter(|comment| comment.resolved).collect();
        let mut list: Vec<AnyElement> = Vec::new();
        if all.is_empty() && asks.is_empty() {
            list.push(probed_wide("ds-no-comments", div().w_full().text_size(px(13.0)).line_height(px(19.0)).text_color(hex(MUTED)).child(t!("ds.no_comments").to_string())));
        }
        for (ix, comment) in open.iter().enumerate() {
            list.push(self.thread(company, view, page, comment, ix, theme, cx));
        }
        for (ix, comment) in resolved.iter().enumerate() {
            list.push(self.resolved_thread(company, view, page, comment, ix, theme, cx));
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
    fn thread(&self, company: &CompanyView, view: &DesignView, page: Option<&design::Page>, comment: &Comment, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let replies = comment.replies.len();
        let id = comment.id.clone();
        let resolve = div().flex().child(probed(format!("ds-resolve-{ix}"), Button::new(("ds-resolve", ix), "")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .icon_only()
                    .leading(icon(CHECK).size(px(14.0)).text_color(hex(MUTED)))
                    .on_click(cx.listener(move |this, _, _, cx| this.dsc_resolve(&id, true, cx))),));
        let resolve = crate::ui::tooltip::Tooltip::new(("ds-resolve-tip", ix), t!("ds.resolve").to_string()).trigger(resolve);
        // A thread pinned on the canvas has its pin's number; open (from its pin or here) it is lit.
        let pin = page.and_then(|page| super::canvas::pin_numbers(view, page).into_iter().find(|(id, _)| *id == comment.id)).map(|(_, n)| n);
        let lit = self.ds.comment.open.as_deref() == Some(comment.id.as_str());
        let open_id = comment.id.clone();
        let mut body = card()
            .overflow_hidden()
            .gap(px(10.0))
            .when(lit, |card| card.border_color(hex(ORANGE)))
            .child(
                div()
                    .id(("ds-thread-head", ix))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ds.comment.open = Some(open_id.clone());
                        cx.notify();
                    }))
                    .children(pin.map(|n| {
                        probed(
                            format!("ds-pin-{ix}"),
                            div()
                                .flex_none()
                                .size(px(18.0))
                                .rounded_full()
                                .bg(hex(ORANGE))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::BOLD)
                                .font_features(crate::tokens::fonts::numeric())
                                .text_color(hex(0x160C04))
                                .child(n.to_string()),
                        )
                    }))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(hex(MUTED)).child(place(self, page, comment)))
                    .children((replies > 0).then(|| div().flex_none().text_size(px(12.5)).text_color(hex(MUTED)).child(crate::i18n::count(replies, "ds.replies"))))
                    .child(resolve),
            )
            .child(entry(company, &comment.author, &comment.text, &comment.created, &comment.to, theme));
        for reply in &comment.replies {
            body = body.child(entry(company, &reply.author, &reply.text, &reply.created, &reply.to, theme));
        }
        let footer = match &self.ds.comment.reply {
            Some((open, input, _)) if *open == comment.id => {
                let text = input.read(cx).text().to_string();
                let to = comment_to(company, &text, Some(comment));
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(probed_wide(
                        format!("ds-reply-box-{ix}"),
                        div().w_full().h(px(34.0)).px(px(10.0)).flex().items_center().rounded(px(8.0)).border_1().border_color(hex(LINE)).bg(hex(super::FIELD)).child(div().flex_1().min_w_0().child(input.clone())),
                    ))
                    .child(probed_wide(format!("ds-reply-who-{ix}"), div().w_full().text_size(px(12.5)).text_color(hex(MUTED)).child(who_answers(company, &to))))
                    .into_any_element()
            },
            _ => {
                let id = comment.id.clone();
                div().flex().child(probed(format!("ds-reply-{ix}"), Button::new(("ds-reply", ix), t!("ds.reply").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(cx.listener(move |this, _, window, cx| this.dsc_reply_open(&id, window, cx))))).into_any_element()
            },
        };
        probed_wide(format!("ds-comment-{ix}"), body.child(footer))
    }

    /// A resolved thread, folded to one line with Reopen; pressing the line shows it all.
    #[allow(clippy::too_many_arguments)]
    fn resolved_thread(&self, company: &CompanyView, view: &DesignView, page: Option<&design::Page>, comment: &Comment, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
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
            body = body.child(entry(company, &comment.author, &comment.text, &comment.created, &comment.to, theme));
            for reply in &comment.replies {
                body = body.child(entry(company, &reply.author, &reply.text, &reply.created, &reply.to, theme));
            }
        }
        body = body.child(div().flex().child(probed(format!("ds-reopen-{ix}"), Button::new(("ds-reopen", ix), t!("ds.reopen").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(cx.listener(move |this, _, _, cx| this.dsc_resolve(&reopen, false, cx))))));
        probed_wide(format!("ds-resolved-{ix}"), body)
    }

    /// The box for a new comment: on the whole page or one of its versions (the chip), with who
    /// gets it under it.
    fn comment_box(&self, company: &CompanyView, view: &DesignView, page: &design::Page, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.ds.comment;
        let target = state.target.as_deref().and_then(|id| page.version(id));
        // The layer selected on the canvas, while a new comment goes there.
        let selected = self.ds_selected_layer().and_then(|(version, layer)| {
            let version = page.version(&version)?;
            Some((version.label.clone(), self.ds_layer_name(version, &layer)))
        });
        let on_layer = selected.clone().filter(|_| state.on_selection);
        let value = match (&on_layer, target) {
            (Some((version, layer)), _) => t!("ds.on_layer_chip", version = version, layer = layer).to_string(),
            (None, Some(version)) => t!("ds.on_version_chip", version = version.label.clone()).to_string(),
            (None, None) => t!("ds.on_page_chip").to_string(),
        };
        let pill = picker_pill("dsc-target-pill".into(), None, None, value, theme);
        let mut menu = DropdownMenu::new(SharedString::from("dsc-target-menu"), state.menu).side(Side::Top).width(px(220.0)).trigger(pill).on_open_change(cx.listener(|this, open: &bool, _, cx| {
            this.ds.comment.menu = *open;
            cx.notify();
        }));
        if let Some((version, layer)) = &selected {
            let label = t!("ds.on_layer_chip", version = version, layer = layer).to_string();
            menu = menu.item(MenuItem::new(label).radio(on_layer.is_some()).on_select(cx.listener(|this, _, _, cx| {
                this.ds.comment.on_selection = true;
                this.ds.comment.menu = false;
                cx.notify();
            })));
        }
        menu = menu.item(MenuItem::new(t!("ds.on_page_chip").to_string()).radio(on_layer.is_none() && target.is_none()).on_select(cx.listener(|this, _, _, cx| {
            this.ds.comment.target = None;
            this.ds.comment.on_selection = false;
            this.ds.comment.menu = false;
            cx.notify();
        })));
        for version in &page.versions {
            let id = version.id.clone();
            let label = match &version.title {
                Some(title) => format!("{} · {title}", version.label),
                None => version.label.clone(),
            };
            menu = menu.item(MenuItem::new(label).radio(on_layer.is_none() && target.is_some_and(|target| target.id == version.id)).on_select(cx.listener(move |this, _, _, cx| {
                this.ds.comment.target = Some(id.clone());
                this.ds.comment.on_selection = false;
                this.ds.comment.menu = false;
                cx.notify();
            })));
        }
        let text = state.input.text.read(cx).text().to_string();
        let to = comment_to(company, &text, None);
        let this = cx.entity().downgrade();
        let actions = PromptActions {
            attach: None,
            remove: std::rc::Rc::new(|_, _, _| {}),
            send: std::rc::Rc::new(move |window, cx| {
                let _ = this.update(cx, |this, cx| this.dsc_send(window, cx));
            }),
            pickers: vec![probed("dsc-target", menu.into_any_element())],
            add: None,
            menu: None,
            note: None,
        };
        let _ = view;
        let error = state.error.clone().map(|error| probed_wide("dsc-error", div().w_full().text_size(px(12.5)).text_color(theme.destructive).child(error)));
        div()
            .flex_none()
            .p(px(12.0))
            .border_t_1()
            .border_color(hex(LINE))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(probed("dsc", div().w_full().child(prompt_input("dsc", &state.input, None, actions, theme, cx))))
            .child(probed_wide("dsc-who", div().w_full().text_size(px(12.5)).line_height(px(17.0)).text_color(hex(MUTED)).child(who_answers(company, &to))))
            .children(error)
            .into_any_element()
    }

    /// Types `text` into the comment box: for screenshots and tests.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn dsc_compose(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.ds.comment.input.text.update(cx, |input, cx| input.set_text(text.to_string(), window, cx));
    }

    /// Puts a new comment on version `id` of the shown page (None: the whole page): for
    /// screenshots and tests.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn dsc_target(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        self.ds.comment.target = id.map(str::to_string);
        cx.notify();
    }

    /// The design and page shown, when on a design's page.
    pub(super) fn shown_design(&self) -> Option<(std::path::PathBuf, Design, String)> {
        let company = self.current_company()?;
        let Page::Design(id) = &self.co.page else { return None };
        let view = company.designs.iter().find(|view| view.design.id == *id)?;
        let page = super::shown_page(view, self.ds.page.as_deref())?;
        Some((company.path.clone(), view.design.clone(), page.id.clone()))
    }

    /// Posts what the comment box says on the shown page (on the layer selected on the canvas,
    /// else where its menu says) and sends it to who answers.
    pub(in crate::shell) fn dsc_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.ds.comment.input.text.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let (version, anchor) = match self.ds_selected_layer().filter(|_| self.ds.comment.on_selection) {
            Some((version, layer)) => (version, Some(Anchor::Layer { layer })),
            None => (self.ds.comment.target.clone().unwrap_or_default(), None),
        };
        match self.dsc_post(version, anchor, text, cx) {
            Ok(()) => {
                self.ds.comment.error = None;
                self.ds.comment.input.text.update(cx, |input, cx| input.set_text("", window, cx));
            },
            Err(error) => self.ds.comment.error = Some(error),
        }
        cx.notify();
    }

    /// Posts `text` as your comment on the shown page: on version `version` (empty, or one the
    /// page doesn't have: the whole page), at `anchor` on it, and sends it to who answers.
    pub(super) fn dsc_post(&mut self, version: String, anchor: Option<Anchor>, text: String, cx: &mut Context<Self>) -> Result<(), String> {
        let Some((path, made, page)) = self.shown_design() else { return Err(t!("ds.gone").into()) };
        let Some(company) = self.current_company() else { return Err(t!("ds.gone").into()) };
        let to = comment_to(company, &text, None);
        let version = Some(version).filter(|id| made.page(&page).is_some_and(|page| page.version(id).is_some())).unwrap_or_default();
        let anchor = anchor.filter(|_| !version.is_empty());
        let new = NewComment { page, version, anchor, author: Author::Person(loomfox_core::fox::GOD.into()), text, to };
        let posted = records::comment(&path, &made, new).map(|comment| {
            let message = design::comment_message(&made, &comment, None);
            let bots = comment.to.iter().map(|delivery| delivery.bot.clone()).collect();
            self.send_comment(path, made, comment.id.clone(), message, bots, cx);
        });
        self.reload(cx);
        posted
    }

    /// Opens the reply box under comment `id`, taking the keys.
    pub(in crate::shell) fn dsc_reply_open(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextInput::new(cx).placeholder(t!("ds.reply_placeholder").to_string()).bare());
        let comment = id.to_string();
        let sub = cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Submit(_) => this.dsc_reply_send(&comment, window, cx),
            InputEvent::Change(_) => cx.notify(),
        });
        window.focus(&gpui::Focusable::focus_handle(input.read(cx), cx), cx);
        self.ds.comment.reply = Some((id.to_string(), input, sub));
        cx.notify();
    }

    /// Sends what the reply box under comment `id` says, as your reply in its thread.
    pub(in crate::shell) fn dsc_reply_send(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((open, input, _)) = &self.ds.comment.reply else { return };
        if open != id {
            return;
        }
        let text = input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let input = input.clone();
        match self.dsc_reply_text(id, text, cx) {
            Ok(()) => {
                self.ds.comment.error = None;
                input.update(cx, |input, cx| input.set_text("", window, cx));
            },
            Err(error) => self.ds.comment.error = Some(error),
        }
        cx.notify();
    }

    /// Sends `text` as your reply in the thread of comment `id` on the shown page.
    pub(super) fn dsc_reply_text(&mut self, id: &str, text: String, cx: &mut Context<Self>) -> Result<(), String> {
        let Some((path, made, page)) = self.shown_design() else { return Err(t!("ds.gone").into()) };
        let Some(company) = self.current_company() else { return Err(t!("ds.gone").into()) };
        let records = records::read(&path, &made);
        let Some(comment) = records.comments.iter().find(|comment| comment.id == id && comment.page == page) else { return Err(format!("No comment {id}.")) };
        let to = comment_to(company, &text, Some(comment));
        let sent = records::reply(&path, &made, id, Author::Person(loomfox_core::fox::GOD.into()), &text, to).map(|reply| {
            let message = design::comment_message(&made, comment, Some(&reply));
            let bots = reply.to.iter().map(|delivery| delivery.bot.clone()).collect();
            self.send_comment(path.clone(), made.clone(), reply.id.clone(), message, bots, cx);
        });
        self.reload(cx);
        sent
    }

    /// Resolves comment `id` on the shown design, or opens it again.
    pub(in crate::shell) fn dsc_resolve(&mut self, id: &str, resolved: bool, cx: &mut Context<Self>) {
        let Some((path, made, _)) = self.shown_design() else { return };
        match records::resolve(&path, &made, id, resolved) {
            Ok(()) => {
                self.ds.comment.error = None;
                if resolved && self.ds.comment.reply.as_ref().is_some_and(|(open, _, _)| open == id) {
                    self.ds.comment.reply = None;
                }
                if resolved && self.ds.comment.open.as_deref() == Some(id) {
                    self.ds.comment.open = None;
                }
                self.ds.comment.expanded.remove(id);
            },
            Err(error) => self.ds.comment.error = Some(error),
        }
        self.reload(cx);
        cx.notify();
    }

    /// Sends `message` (comment or reply `id`) to each of `bots` off the UI thread, noting what
    /// came of each: one that can't be reached doesn't keep it from the others.
    fn send_comment(&mut self, company: std::path::PathBuf, made: Design, id: String, message: String, bots: Vec<String>, cx: &mut Context<Self>) {
        if bots.is_empty() {
            return;
        }
        let job = cx.background_executor().spawn(async move {
            let mut errors = Vec::new();
            for bot in bots {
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

/// A thread's card.
fn card() -> gpui::Div {
    div().w_full().min_w_0().flex().flex_col().gap(px(6.0)).p(px(12.0)).rounded(px(10.0)).border_1().border_color(hex(LINE)).bg(hex(CARD))
}

/// One comment or reply: who (from Loomfox's records: you are "You"), when, the words, and
/// what came of sending yours.
fn entry(company: &CompanyView, author: &Author, text: &str, created: &str, to: &[Delivery], theme: &Theme) -> gpui::Div {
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
        .children(delivery_lines(company, to).into_iter().map(|(line, problem)| {
            div().w_full().text_size(px(12.0)).line_height(px(17.0)).text_color(if problem { theme.destructive } else { hex(DIM) }).child(line)
        }))
}
