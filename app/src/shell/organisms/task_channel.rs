//! A task's own channel, and archiving and deleting channels.
//!
//! Make a channel on a task's page opens a short form: a name made from the task's id and title,
//! and you plus the task's bots as members. The channel is linked to the task
//! (`loomfox_core::channel::create_for_task`): its header shows the task and its live status,
//! and the task's page links back. A post there that @-mentions nobody goes to every member bot.
//!
//! When the task is Done the channel and the task page offer to archive the channel. Nothing
//! archives by itself. Archive takes a channel off the sidebar; the Archived page lists it,
//! opens it read-only, unarchives it, or deletes it after a confirm that says its posts are
//! erased for good. The task and its task chat are never touched.

use std::collections::BTreeSet;

use gpui::{AnyElement, Context, Entity, FontWeight, div, prelude::*, px};
use loomfox_core::channel::{self, Channel};
use loomfox_core::fox::GOD;
use loomfox_core::task::TaskStatus;

use crate::data::{CompanyView, TaskRow};
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::task_page::TaskPageData;
use crate::shell::templates::companies::Page;
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::Dialog;
use crate::ui::input::TextInput;

/// Make a channel, while it is open on a task's page.
pub(in crate::shell) struct TaskChannelForm {
    pub project: String,
    pub task: loomfox_core::task::Task,
    pub name: Entity<TextInput>,
    /// The task's bots, in order: the ones you can tick.
    pub bots: Vec<String>,
    pub members: BTreeSet<String>,
    pub error: Option<String>,
}

/// The task (its project id and row) with short id `id`.
pub(in crate::shell) fn task_row<'a>(company: &'a CompanyView, id: &str) -> Option<&'a TaskRow> {
    company.task_rows().chain(company.cancelled_rows.iter()).filter_map(|row| row.task.as_ref()).find(|task| task.id.as_deref() == Some(id))
}

/// The channel made for task `id`: an open one, else an archived one.
pub(in crate::shell) fn channel_of<'a>(company: &'a CompanyView, id: &str) -> Option<&'a Channel> {
    company.channels.iter().chain(company.archived_channels.iter()).find(|channel| channel.task.as_deref() == Some(id))
}

/// The bots on a task, for its channel: its assignee, reviewer and its sub-tasks' assignees.
pub(in crate::shell) fn bots_for(company: &CompanyView, task: &loomfox_core::task::Task) -> Vec<String> {
    let mut bots: Vec<String> = Vec::new();
    let children = task.id.iter().flat_map(|id| company.task_rows().filter(move |row| row.task.as_ref().and_then(|task| task.parent.as_deref()) == Some(id.as_str())));
    for bot in task.fox.iter().chain(task.reviewer.iter()).cloned().chain(children.filter_map(|row| row.fox.clone())) {
        if bot != GOD && !bots.contains(&bot) && company.profile(&bot).is_some_and(|fox| !fox.pending) {
            bots.push(bot);
        }
    }
    bots
}

impl Shell {
    pub(in crate::shell) fn open_make_task_channel(&mut self, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let Some(data) = &self.tp.data else { return };
        let Some(id) = data.task.id.clone() else { return };
        let bots = bots_for(company, &data.task);
        let name = channel::name_for_task(&id, &data.task.title);
        let input = cx.new(|cx| TextInput::new(cx).placeholder(name.clone()).default_value(name));
        self.ch.task_new = Some(TaskChannelForm {
            project: data.project_id.clone(),
            task: data.task.clone(),
            name: input,
            members: bots.iter().cloned().collect(),
            bots,
            error: None,
        });
        cx.notify();
    }

    fn make_task_channel(&mut self, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let path = company.path.clone();
        let Some(form) = &self.ch.task_new else { return };
        let name = form.name.read(cx).text().to_string();
        let members: Vec<String> = form.bots.iter().filter(|bot| form.members.contains(*bot)).cloned().collect();
        match channel::create_for_task(&path, &form.task, &form.project, Some(&name), &members) {
            Ok(made) => {
                // Bots you let work in the company's channel folders may work in this one too.
                if let (Some(company), Some(claude_json)) = (loomfox_core::Company::open(&path), loomfox_core::folder_trust::user_claude_json())
                    && let Err(error) = loomfox_core::folder_trust::channel_created(&company, &made, &claude_json)
                {
                    eprintln!("loomfox: {error}");
                }
                self.ch.task_new = None;
                let name = made.name.clone();
                self.reload_then(cx, move |this, _, cx| this.open_channel(&name, cx));
            },
            Err(error) => {
                if let Some(form) = &mut self.ch.task_new {
                    form.error = Some(error);
                }
                cx.notify();
            },
        }
    }

    /// Archives channel `name`. From its own page, the Archived page opens, so you see where it went.
    pub(in crate::shell) fn archive_channel(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let Some(item) = channel::get(&company.path, name) else { return };
        match channel::archive(&item) {
            Ok(_) => {
                self.co.error = None;
                let from_page = self.co.page == Page::Channel(name.to_string());
                self.reload_then(cx, move |this, _, cx| {
                    if from_page {
                        this.go(Page::Archived, cx);
                    }
                    cx.notify();
                });
            },
            Err(error) => self.co.error = Some(error),
        }
        cx.notify();
    }

    fn keep_channel(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let Some(item) = channel::get(&company.path, name) else { return };
        self.co.error = channel::keep(&item).err();
        self.reload(cx);
        cx.notify();
    }

    fn unarchive_channel(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let Some(item) = channel::get(&company.path, name) else { return };
        match channel::unarchive(&item) {
            Ok(_) => {
                self.ch.archived_open = None;
                let name = name.to_string();
                self.reload_then(cx, move |this, _, cx| this.open_channel(&name, cx));
            },
            Err(error) => self.co.error = Some(error),
        }
        cx.notify();
    }

    fn delete_channel(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let Some(item) = channel::get(&company.path, name) else { return };
        let Some(open) = loomfox_core::Company::open(&company.path) else { return };
        self.ch.delete_ask = None;
        let claude_json = loomfox_core::folder_trust::user_claude_json();
        match channel::delete(&open, &item, claude_json.as_deref()) {
            Ok(()) => {
                if self.ch.archived_open.as_deref() == Some(name) {
                    self.ch.archived_open = None;
                }
                self.co.error = None;
                self.reload(cx);
            },
            Err(error) => self.co.error = Some(error),
        }
        cx.notify();
    }

    /// The task chip in a task channel's header: its id, title and live status; it opens the task.
    pub(in crate::shell) fn task_chip(&self, company: &CompanyView, item: &Channel, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = item.task.clone()?;
        let row = task_row(company, &id);
        let status = row.map(|task| task.status);
        let word = status.map(crate::shell::pages::tasks_page::status_title).unwrap_or_else(|| t!("tch.task_gone").to_string());
        let glyph = status.map(crate::shell::pages::tasks_page::status_glyph);
        let open = id.clone();
        // A box that may shrink (the probe's own wrapper can't), so a long title truncates
        // instead of running into the header's buttons.
        Some(
            div()
                .debug_selector(|| "ch-task-chip".into())
                .flex_initial()
                .min_w(px(170.0))
                .max_w(px(420.0))
                .flex()
                .on_children_prepainted(|bounds, _, _| {
                    if let Some(bounds) = bounds.first() {
                        crate::probe::record("ch-task-chip".to_string(), *bounds);
                    }
                })
                .child(
                div()
                    .id("ch-task-chip")
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(28.0))
                    .pl_3()
                    .pr_2()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .bg(brand::panel_raised())
                    .text_sm()
                    .cursor_pointer()
                    .hover(|this| this.border_color(theme.ring))
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(id.clone()))
                    .child(div().flex_none().text_xs().font_weight(FontWeight::MEDIUM).child(match glyph {
                        Some(glyph) => crate::shell::molecules::task_state::glyph_word(glyph, word, "ch-task-chip-state", theme, cx),
                        None => div().text_color(theme.muted_foreground).child(word).into_any_element(),
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&open, window, cx))),
                )
            .into_any_element(),
        )
    }

    /// The channel panel's row for the task a task channel was made for: its id, title and live
    /// status, and Open task.
    pub(in crate::shell) fn linked_task(&self, company: &CompanyView, item: &Channel, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = item.task.clone()?;
        let row = task_row(company, &id);
        let title = row.map(|task| task.title.clone()).unwrap_or_else(|| t!("tch.task_gone").to_string());
        let state = match row.map(|task| task.status) {
            Some(status) => crate::shell::molecules::task_state::glyph_word(
                crate::shell::pages::tasks_page::status_glyph(status),
                crate::shell::pages::tasks_page::status_title(status),
                "ch-linked-state",
                theme,
                cx,
            ),
            None => div().into_any_element(),
        };
        let open = id.clone();
        Some(
            probed(
                "ch-linked-task",
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(id))
                            .child(div().min_w_0().flex_1().truncate().font_weight(FontWeight::MEDIUM).child(title)),
                    )
                    .child(
                        div().flex().items_center().justify_between().gap_2().child(probed("ch-linked-state", div().text_xs().child(state))).child(probed(
                            "ch-linked-open",
                            Button::new("ch-linked-open", t!("tch.open_task_short").to_string())
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Sm)
                                .rounded_full()
                                .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&open, window, cx))),
                        )),
                    ),
            )
            .into_any_element(),
        )
    }

    /// In a task's channel whose task is Done: archive it, or keep it. Never automatic.
    pub(in crate::shell) fn archive_offer(&self, company: &CompanyView, item: &Channel, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = item.task.as_deref()?;
        let done = task_row(company, id).is_some_and(|task| task.status == TaskStatus::Done);
        if !channel::offer_archive(item, done) {
            return None;
        }
        let (archive, keep) = (item.name.clone(), item.name.clone());
        Some(
            crate::shell::templates::companies::probed_wide(
                "ch-archive-offer",
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(brand::panel_raised())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("tch.done_title", id = id).into_owned()))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(t!("tch.done_body").to_string())),
                    )
                    .child(probed("ch-archive-yes", Button::new("ch-archive-yes", t!("tch.archive_channel").to_string())
                            .size(ButtonSize::Sm)
                            .rounded_full()
                            .on_click(cx.listener(move |this, _, _, cx| this.archive_channel(&archive, cx))),))
                    .child(probed("ch-archive-keep", Button::new("ch-archive-keep", t!("tch.keep").to_string())
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .rounded_full()
                            .on_click(cx.listener(move |this, _, _, cx| this.keep_channel(&keep, cx))),)),
            )
            .into_any_element(),
        )
    }

    /// The task panel's Channel block: Make a channel, or a link to the task's channel (and,
    /// once the task is Done, the offer to archive it).
    pub(in crate::shell) fn task_channel_section(&self, company: &CompanyView, data: &TaskPageData, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = data.task.id.clone()?;
        let heading = div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(t!("tch.channel").to_string());
        let block = div().flex().flex_col().gap(px(8.0)).child(heading);
        let Some(item) = channel_of(company, &id) else {
            let bots = bots_for(company, &data.task);
            return Some(
                block
                    .child(
                        div().flex().child(probed(
                            "tp-make-channel",
                            Button::new("tp-make-channel", t!("tch.make").to_string())
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Sm)
                                .rounded_full()
                                .on_click(cx.listener(|this, _, _, cx| this.open_make_task_channel(cx))),
                        )),
                    )
                    .child(div().text_xs().text_color(theme.muted_foreground).child(match bots.is_empty() {
                        true => t!("tch.make_hint_alone", id = id).into_owned(),
                        false => t!("tch.make_hint", id = id, names = crate::shell::pages::channels::and_list(&bots.iter().map(|bot| company.fox_name(bot)).collect::<Vec<_>>())).into_owned(),
                    }))
                    .into_any_element(),
            );
        };
        let archived = item.is_archived();
        let name = item.name.clone();
        let link = probed(
            "tp-channel-link",
            div()
                .id("tp-channel-link")
                .flex()
                .items_center()
                .gap_2()
                .px(px(10.0))
                .h(px(34.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(gpui::rgb(0x232326))
                .text_size(px(13.5))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(|this| this.bg(gpui::rgb(0x141416)))
                .child(div().text_color(theme.muted_foreground).child("#"))
                .child(div().flex_1().min_w_0().truncate().child(item.name.clone()))
                .children(archived.then(|| div().flex_none().text_xs().text_color(theme.muted_foreground).child(t!("tch.archived").to_string())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if archived {
                        this.ch.archived_open = Some(name.clone());
                        this.go(Page::Archived, cx);
                    } else {
                        this.open_channel(&name, cx);
                    }
                })),
        );
        let done = data.task.status == TaskStatus::Done;
        let offer = channel::offer_archive(item, done).then(|| {
            let name = item.name.clone();
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().text_xs().text_color(theme.muted_foreground).child(t!("tch.done_line", id = id).into_owned()))
                .child(probed(
                    "tp-channel-archive",
                    Button::new("tp-channel-archive", t!("tch.archive").to_string())
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .rounded_full()
                        .on_click(cx.listener(move |this, _, _, cx| this.archive_channel(&name, cx))),
                ))
        });
        Some(block.child(link).children(offer).into_any_element())
    }

    pub(in crate::shell) fn task_channel_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (Some(company), Some(form)) = (self.current_company(), self.ch.task_new.as_ref()) else {
            return Dialog::new("task-channel", false).into_any_element();
        };
        let id = form.task.id.clone().unwrap_or_default();
        let label = |text: String| div().text_sm().font_weight(FontWeight::SEMIBOLD).child(text);
        let hint = |text: String| div().text_xs().text_color(theme.muted_foreground).child(text);
        let chip = |face: AnyElement, name: String, role: Option<String>, on: bool| {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .pl_1()
                .pr_3()
                .py(px(3.0))
                .rounded_full()
                .border_1()
                .border_color(if on { brand::fox_orange() } else { theme.border })
                .text_sm()
                .child(face)
                .child(div().font_weight(FontWeight::MEDIUM).child(name))
                .children(role.map(|role| div().text_color(theme.muted_foreground).child(role)))
                .when(on, |this| this.child(div().text_xs().child("✓")))
        };
        let mut members: Vec<AnyElement> = vec![probed("tch-member-you", chip(self.user_avatar(18.0, theme), t!("common.you").into_owned(), None, true)).into_any_element()];
        for (ix, bot) in form.bots.iter().enumerate() {
            let Some(fox) = company.profile(bot) else { continue };
            let on = form.members.contains(bot);
            let role = if form.task.fox.as_deref() == Some(bot.as_str()) {
                Some(t!("tch.assignee").to_string())
            } else if form.task.reviewer.as_deref() == Some(bot.as_str()) {
                Some(t!("tch.reviewer").to_string())
            } else {
                None
            };
            let bot = bot.clone();
            members.push(
                probed(
                    format!("tch-member-{ix}"),
                    chip(crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 18.0), fox.name.clone(), role, on)
                        .id(("tch-member", ix))
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(form) = &mut this.ch.task_new
                                && !form.members.remove(&bot)
                            {
                                form.members.insert(bot.clone());
                            }
                            cx.notify();
                        })),
                )
                .into_any_element(),
            );
        }
        let ticked: Vec<String> = form.bots.iter().filter(|bot| form.members.contains(*bot)).cloned().collect();
        let typed = channel::clean_name(&form.name.read(cx).text());
        let status = task_row(company, &id).map(|task| crate::shell::pages::tasks_page::status_title(task.status)).unwrap_or_default();
        let footer = div()
            .flex()
            .gap_2()
            .child(Button::new("tch-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Ghost).on_click(cx.listener(|this, _, _, cx| {
                this.ch.task_new = None;
                cx.notify();
            })))
            .child(probed(
                "tch-make",
                Button::new("tch-make", t!("tch.make_button").to_string()).rounded_full().on_click(cx.listener(|this, _, _, cx| this.make_task_channel(cx))),
            ));
        Dialog::new("task-channel", true)
            .width(px(520.0))
            .title(t!("tch.title", id = id).into_owned())
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.ch.task_new = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        let keys = &event.keystroke;
                        if keys.key == "enter" && !keys.modifiers.shift && !keys.modifiers.alt {
                            cx.stop_propagation();
                            this.make_task_channel(cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(label(t!("ch.name").to_string()))
                            .child(probed("tch-name", form.name.clone()))
                            .child(hint(if typed.is_empty() { t!("ch.lowercase").to_string() } else { t!("ch.lowercase_as", name = typed).into_owned() })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(label(t!("ch.linked_to").to_string()))
                            .child(
                                div().flex().child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .px_3()
                                        .py(px(5.0))
                                        .rounded_md()
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_sm()
                                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(id.clone()))
                                        .child(div().font_weight(FontWeight::MEDIUM).child(form.task.title.clone()))
                                        .child(div().text_xs().text_color(theme.muted_foreground).child(status)),
                                ),
                            )
                            .child(hint(t!("tch.linked_hint").to_string())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(label(t!("ch.members").to_string()))
                            .child(div().flex().flex_wrap().gap_2().children(members))
                            .child(hint(answers_hint(company, &ticked))),
                    )
                    .children(form.error.clone().map(|error| div().text_sm().text_color(brand::fox_orange()).child(error))),
            )
            .footer(footer)
            .into_any_element()
    }

    /// The Archived page: archived channels, each opened read-only, unarchived or deleted.
    pub(in crate::shell) fn archived_page(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let rows = company.archived_channels.iter().enumerate().map(|(ix, item)| {
            let posts = channel::posts(item);
            let when = item.archived.as_deref().and_then(loomfox_core::time::parse_rfc3339).map(|at| crate::i18n::ago(at, now)).unwrap_or_default();
            let mut facts: Vec<String> = Vec::new();
            if let Some(id) = &item.task {
                facts.push(match task_row(company, id) {
                    Some(task) => format!("{id} · {}", crate::shell::pages::tasks_page::status_title(task.status)),
                    None => id.clone(),
                });
            }
            facts.push(t!("tch.archived_when", ago = when).into_owned());
            facts.push(crate::i18n::count(posts.len(), "tch.messages"));
            let open = self.ch.archived_open.as_deref() == Some(item.name.as_str());
            let (toggle, back, delete) = (item.name.clone(), item.name.clone(), item.name.clone());
            let thread = open.then(|| {
                let lines = posts.iter().filter(|post| post.in_channel()).map(|post| {
                    // `channel::posts` named the author from trusted state.
                    let who = match post.by == GOD {
                        true if post.origin.is_some() => t!("common.you_from_terminal").into_owned(),
                        true => t!("common.you").into_owned(),
                        false => post.by_name.clone(),
                    };
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(who))
                        .child(div().text_sm().text_color(brand::cream()).child(post.text.clone()))
                });
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .pt_3()
                    .mt_1()
                    .border_t_1()
                    .border_color(theme.border)
                    .children(lines)
                    .when(posts.is_empty(), |this| this.child(div().text_sm().text_color(theme.muted_foreground).child(t!("tch.no_posts").to_string())))
            });
            crate::shell::templates::companies::probed_wide(
                format!("arch-row-{}", item.name),
                div()
                    .w_full()
                    .max_w(px(860.0))
                    .flex()
                    .flex_col()
                    .px_4()
                    .py_3()
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(gpui::rgb(0x232326))
                    .bg(gpui::rgb(0x111113))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(36.0))
                                    .rounded(px(9.0))
                                    .border_1()
                                    .border_color(theme.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(theme.muted_foreground)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("#"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(item.name.clone()))
                                    .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(facts.join(" · "))),
                            )
                            .child(probed(format!("arch-open-{ix}"), Button::new(("arch-open", ix), if open { t!("tch.hide_messages").to_string() } else { t!("tch.show_messages").to_string() })
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Sm)
                                    .rounded_full()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.ch.archived_open = (this.ch.archived_open.as_deref() != Some(toggle.as_str())).then(|| toggle.clone());
                                        cx.notify();
                                    })),))
                            .child(probed(format!("arch-unarchive-{ix}"), Button::new(("arch-unarchive", ix), t!("tch.unarchive").to_string())
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Sm)
                                    .rounded_full()
                                    .on_click(cx.listener(move |this, _, _, cx| this.unarchive_channel(&back, cx))),))
                            .child(probed(
                                format!("arch-delete-{ix}"),
                                Button::new(("arch-delete", ix), t!("tch.delete").to_string())
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Sm)
                                    .rounded_full()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.ch.delete_ask = Some(delete.clone());
                                        cx.notify();
                                    })),
                            )),
                    )
                    .children(thread),
            )
        });
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .children(rows)
            .when(company.archived_channels.is_empty(), |this| this.child(div().text_sm().text_color(theme.muted_foreground).child(t!("tch.archived_empty").to_string())))
            .children(self.co.error.clone().map(|error| div().text_sm().text_color(brand::fox_orange()).child(error)));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            // The Workflows header's shape: the title, then its line beside it.
            .child(
                crate::shell::templates::companies::page_bar()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().flex_none().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(t!("tch.archived_title").to_string()))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("tch.archived_hint").to_string())),
            )
            .child(crate::shell::templates::companies::page_scroll("arch-scroll", body))
            .child(self.delete_channel_dialog(cx))
            .into_any_element()
    }

    fn delete_channel_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(name) = self.ch.delete_ask.clone() else {
            return Dialog::new("channel-delete", false).into_any_element();
        };
        let count = self.current_company().and_then(|company| company.archived_channels.iter().find(|item| item.name == name)).map(|item| channel::posts(item).len()).unwrap_or(0);
        let task = self.current_company().and_then(|company| company.archived_channels.iter().find(|item| item.name == name)).and_then(|item| item.task.clone());
        let gone = name.clone();
        let footer = div()
            .flex()
            .gap_2()
            .child(Button::new("chd-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Ghost).on_click(cx.listener(|this, _, _, cx| {
                this.ch.delete_ask = None;
                cx.notify();
            })))
            .child(probed(
                "chd-delete",
                Button::new("chd-delete", t!("tch.delete_for_good").to_string())
                    .variant(ButtonVariant::Destructive)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, _, cx| this.delete_channel(&gone, cx))),
            ));
        Dialog::new("channel-delete", true)
            .width(px(460.0))
            .title(t!("tch.delete_title", name = name).into_owned())
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.ch.delete_ask = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_sm()
                    .child(crate::i18n::count(count, "tch.delete_erased"))
                    .child(match task {
                        Some(id) => t!("tch.delete_task_stays", id = id).into_owned(),
                        None => t!("tch.delete_tasks_stay").to_string(),
                    }),
            )
            .footer(footer)
            .into_any_element()
    }

    /// The sidebar's Archived row under the channels, when any channel is archived.
    pub(in crate::shell) fn archived_row(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if company.archived_channels.is_empty() {
            return None;
        }
        let selected = self.co.page == Page::Archived;
        Some(
            probed(
                "co-channel-archived",
                div()
                    .id("co-channel-archived")
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(selected, |this| this.bg(theme.accent).text_color(theme.accent_foreground))
                    .when(!selected, |this| this.text_color(theme.muted_foreground))
                    .hover(|this| this.bg(theme.accent).text_color(theme.foreground))
                    .child(div().flex_1().min_w_0().truncate().child(t!("tch.archived_row").to_string()))
                    .child(div().flex_none().text_xs().child(company.archived_channels.len().to_string()))
                    .on_click(cx.listener(|this, _, _, cx| this.go(Page::Archived, cx))),
            )
            .into_any_element(),
        )
    }
}

/// Under Members: who a post with no @-mention reaches, by the same rule as the composer (no
/// bot members: every hired bot in the company).
fn answers_hint(company: &CompanyView, ticked: &[String]) -> String {
    use crate::shell::pages::channels::{answers_line, who_answers};
    let draft = Channel { members: ticked.to_vec(), ..Channel::default() };
    t!("tch.hint_bots", who = answers_line(company, &who_answers(company, &draft, &[], None, ""))).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::FoxView;

    fn task(fox: &str, reviewer: Option<&str>) -> loomfox_core::task::Task {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("project.toml"), "name = \"forge\"\nkind = \"folder\"\n").unwrap();
        let project = loomfox_core::Project::open(dir.path().to_path_buf());
        let new = loomfox_core::task::NewTask { title: "PR-readiness checklist".into(), ..Default::default() };
        let mut task = loomfox_core::task::create(&project, &new).unwrap();
        task.id = Some("OPN-2".into());
        task.fox = Some(fox.into());
        task.reviewer = reviewer.map(Into::into);
        task
    }

    /// A task's channel starts with its own bots: the assignee and the reviewer, each once. You
    /// are always a member and never listed; a bot still waiting to be hired isn't asked in.
    #[test]
    fn a_task_channel_starts_with_the_tasks_bots() {
        let mut company = CompanyView::default();
        for (id, pending) in [("nadia", false), ("theo", false), ("reed", true)] {
            company.profiles.push(FoxView { id: id.into(), name: id.into(), pending, ..FoxView::default() });
        }
        assert_eq!(bots_for(&company, &task("nadia", Some("theo"))), ["nadia", "theo"]);
        assert_eq!(bots_for(&company, &task("nadia", Some("nadia"))), ["nadia"]);
        assert_eq!(bots_for(&company, &task(GOD, Some("reed"))), Vec::<String>::new());
    }

    /// The link both ways: the task page finds its channel open or archived; other channels aren't it.
    #[test]
    fn a_task_finds_its_channel_open_or_archived() {
        let mut company = CompanyView::default();
        company.channels.push(Channel { name: "general".into(), ..Channel::default() });
        company.archived_channels.push(Channel { name: "opn-2-checklist".into(), task: Some("OPN-2".into()), archived: Some("2026-12-21T01:00:00Z".into()), ..Channel::default() });
        assert_eq!(channel_of(&company, "OPN-2").map(|channel| channel.name.as_str()), Some("opn-2-checklist"));
        assert!(channel_of(&company, "OPN-3").is_none());
    }
}

#[cfg(test)]
mod flow {
    use std::path::{Path, PathBuf};

    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use loomfox_core::channel;
    use loomfox_core::task::{self, NewTask, Task, TaskStatus};

    use crate::shell::Shell;
    use crate::shell::pages::task_page::move_to;
    use crate::shell::templates::companies::Page;

    const NAME: &str = "opn-1-pr-readiness-checklist";

    /// One company with Nadia, Theo and Mira, and Nadia's task OPN-1 (Theo reviews) in a
    /// folder project: (dir, root, company folder, project, task).
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, loomfox_core::Project, Task) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/opn");
        let folder = company.join("projects/forge");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
        for (id, name) in [("nadia", "Nadia"), ("theo", "Theo"), ("mira", "Mira")] {
            std::fs::create_dir_all(company.join(format!("foxes/{id}/memories"))).unwrap();
            std::fs::write(company.join(format!("foxes/{id}/fox.toml")), format!("name = \"{name}\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n")).unwrap();
        }
        std::fs::write(folder.join("project.toml"), "name = \"forge\"\nkind = \"folder\"\n").unwrap();
        let project = loomfox_core::Project::open(folder);
        let made = task::create(&project, &NewTask { title: "PR-readiness checklist".into(), fox: Some("nadia".into()), ..NewTask::default() }).unwrap();
        let made = task::set_reviewer(&project, &made, Some("theo")).unwrap();
        (dir, root, company, project, made)
    }

    fn open<'a>(cx: &'a mut TestAppContext, root: &Path, key: &str) -> (gpui::Entity<Shell>, &'a mut VisualTestContext) {
        cx.update(crate::tokens::theme::init);
        let root = root.to_path_buf();
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        let key = key.to_string();
        shell.update_in(cx, |shell, window, cx| {
            shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
            shell.open_task_page("forge", &key, window, cx);
        });
        cx.run_until_parked();
        (shell, cx)
    }

    fn shown(cx: &mut VisualTestContext, name: &'static str) -> bool {
        cx.run_until_parked();
        cx.debug_bounds(name).is_some()
    }

    fn click(cx: &mut VisualTestContext, name: &'static str) {
        // Past a dialog's entrance, so what is drawn is where it is hit.
        cx.executor().advance_clock(std::time::Duration::from_millis(600));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let bounds = cx.debug_bounds(name).unwrap_or_else(|| panic!("{name} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn page(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Page {
        shell.read_with(cx, |shell, _| shell.co.page.clone())
    }

    fn on_disk(company: &Path) -> Option<channel::Channel> {
        channel::get(company, NAME)
    }

    /// The task page makes the task's channel: named from the task, you plus its bots as
    /// members, linked to it. The channel opens with the task's chip, and the task page then
    /// links to it instead of offering another.
    #[gpui::test]
    fn make_a_channel_links_it_to_the_task_both_ways(cx: &mut TestAppContext) {
        let (_dir, root, company, _project, made) = fixture();
        let (shell, cx) = open(cx, &root, &made.key);
        assert!(shown(cx, "tp-make-channel") && !shown(cx, "tp-channel-link"));
        click(cx, "tp-make-channel");
        assert!(shown(cx, "tch-name") && shown(cx, "tch-member-you") && shown(cx, "tch-member-0") && shown(cx, "tch-member-1"), "you, Nadia and Theo");
        click(cx, "tch-make");

        let made_channel = on_disk(&company).expect("the channel is made");
        assert_eq!(made_channel.task.as_deref(), Some("OPN-1"));
        assert_eq!(made_channel.members, ["nadia", "theo"]);
        assert_eq!(page(&shell, cx), Page::Channel(NAME.into()));
        assert!(shown(cx, "ch-task-chip"), "the header shows the task");
        assert!(!shown(cx, "ch-archive-offer"), "no archive offer before the task is done");

        shell.update_in(cx, |shell, window, cx| shell.open_task_page("forge", &made.key, window, cx));
        assert!(shown(cx, "tp-channel-link") && !shown(cx, "tp-make-channel"), "one channel per task");
        click(cx, "tp-channel-link");
        assert_eq!(page(&shell, cx), Page::Channel(NAME.into()));
    }

    /// A task channel's panel names its task (not "No task is named here yet") and shows no raw
    /// path; Open task goes to the task's page.
    #[gpui::test]
    fn the_channel_panel_names_its_task_and_opens_it(cx: &mut TestAppContext) {
        let (_dir, root, _company, _project, made) = fixture();
        let (shell, cx) = open(cx, &root, &made.key);
        click(cx, "tp-make-channel");
        click(cx, "tch-make");
        assert!(shown(cx, "ch-linked-task") && shown(cx, "ch-linked-state"), "the panel shows the task and its status");
        assert!(shown(cx, "ch-files-channel"), "the folder is a button");
        click(cx, "ch-linked-open");
        assert_eq!(page(&shell, cx), Page::Task);
    }

    /// Ticking a bot off leaves it out of the channel; you can't untick yourself.
    #[gpui::test]
    fn an_unticked_bot_stays_out(cx: &mut TestAppContext) {
        let (_dir, root, company, _project, made) = fixture();
        let (_shell, cx) = open(cx, &root, &made.key);
        click(cx, "tp-make-channel");
        click(cx, "tch-member-1");
        click(cx, "tch-make");
        assert_eq!(on_disk(&company).unwrap().members, ["nadia"]);
    }

    /// Once the task is Done the channel offers to archive it, and Keep it stops the offer for
    /// good. Nothing is archived by itself.
    #[gpui::test]
    fn done_offers_archive_and_keep_it_stops_asking(cx: &mut TestAppContext) {
        let (_dir, root, company, project, made) = fixture();
        let (shell, cx) = open(cx, &root, &made.key);
        click(cx, "tp-make-channel");
        click(cx, "tch-make");
        move_to(&project, &made, TaskStatus::Review).and_then(|task| move_to(&project, &task, TaskStatus::Done)).unwrap();
        shell.update_in(cx, |shell, _, cx| shell.reload_then(cx, |this, _, cx| this.open_channel(NAME, cx)));
        assert!(shown(cx, "ch-archive-offer"), "Done: the offer shows");
        assert!(!on_disk(&company).unwrap().is_archived(), "and nothing archives by itself");

        click(cx, "ch-archive-keep");
        assert!(!shown(cx, "ch-archive-offer"));
        let kept = on_disk(&company).unwrap();
        assert!(kept.kept && !kept.is_archived());

        shell.update_in(cx, |shell, window, cx| shell.open_task_page("forge", &made.key, window, cx));
        assert!(shown(cx, "tp-channel-link") && !shown(cx, "tp-channel-archive"), "the task page stops asking too");
    }

    /// Archive takes the channel off the sidebar to the Archived page with its posts kept, and
    /// opens there read-only; Unarchive brings it back.
    #[gpui::test]
    fn archive_and_unarchive(cx: &mut TestAppContext) {
        let (_dir, root, company, project, made) = fixture();
        let (shell, cx) = open(cx, &root, &made.key);
        click(cx, "tp-make-channel");
        click(cx, "tch-make");
        let posted = on_disk(&company).unwrap();
        let note = |id: &str| channel::Post { id: id.into(), by: loomfox_core::fox::GOD.into(), text: "Checklist draft is up".into(), ..channel::Post::default() };
        channel::append_to(&posted, &note("p1")).unwrap();
        move_to(&project, &made, TaskStatus::Review).and_then(|task| move_to(&project, &task, TaskStatus::Done)).unwrap();
        shell.update_in(cx, |shell, _, cx| shell.reload_then(cx, |this, _, cx| this.open_channel(NAME, cx)));

        click(cx, "ch-archive-yes");
        assert_eq!(page(&shell, cx), Page::Archived);
        let archived = on_disk(&company).unwrap();
        assert!(archived.is_archived());
        assert_eq!(channel::posts(&archived).len(), 1, "archive keeps the posts");
        assert!(shown(cx, "co-channel-archived"), "the sidebar's Archived row");
        assert!(shell.read_with(cx, |shell, _| shell.current_company().is_some_and(|co| co.channels.iter().all(|ch| ch.name != NAME))), "off the sidebar");
        assert!(channel::append_to(&archived, &note("p2")).is_err(), "read-only");

        click(cx, "arch-open-0");
        assert_eq!(shell.read_with(cx, |shell, _| shell.ch.archived_open.clone()).as_deref(), Some(NAME));
        click(cx, "arch-unarchive-0");
        assert!(!on_disk(&company).unwrap().is_archived());
        assert_eq!(page(&shell, cx), Page::Channel(NAME.into()));
        assert!(!shown(cx, "co-channel-archived"), "no Archived row once none is archived");
    }

    /// Delete is only on the Archived page, behind a confirm; Cancel keeps it. Deleting erases
    /// the channel and leaves the task (and its chat) exactly as it was.
    #[gpui::test]
    fn delete_asks_first_and_leaves_the_task(cx: &mut TestAppContext) {
        let (_dir, root, company, project, made) = fixture();
        let (shell, cx) = open(cx, &root, &made.key);
        click(cx, "tp-make-channel");
        click(cx, "tch-make");
        let task_file = std::fs::read_dir(project.path.join("tasks")).unwrap().flatten().map(|entry| entry.path()).find(|path| path.extension().is_some_and(|ext| ext == "md")).unwrap();
        let before = std::fs::read(&task_file).unwrap();
        shell.update_in(cx, |shell, _, cx| shell.archive_channel(NAME, cx));
        shell.update_in(cx, |shell, _, cx| shell.go(Page::Archived, cx));

        click(cx, "arch-delete-0");
        assert!(shown(cx, "chd-delete"), "a confirm first");
        shell.update_in(cx, |shell, _, cx| {
            shell.ch.delete_ask = None;
            cx.notify();
        });
        assert!(!shown(cx, "chd-delete") && on_disk(&company).is_some(), "cancel keeps it");

        click(cx, "arch-delete-0");
        click(cx, "chd-delete");
        assert!(on_disk(&company).is_none() && !company.join("channels").join(NAME).exists(), "erased");
        assert_eq!(std::fs::read(&task_file).unwrap(), before, "the task is untouched");
        assert_eq!(page(&shell, cx), Page::Archived);
    }
}
