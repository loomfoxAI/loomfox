//! A task's channel (boards v1-taskch-1..7): making one from the task page, the task it is for
//! at the top of the channel, archiving it once the task is done or keeping it, and the
//! archived channels, read only, which can be deleted for good. All of it needs a computer on
//! revision 2; an older one never offers these.

use gpui::{AnyElement, Context, Div, Entity, FontWeight, SharedString, Window, div, prelude::*, px};
use loomfox_link::proto::Request;

use crate::android::bottom_sheet::BottomSheet;
use crate::android::dialog::Dialog;
use crate::android::top_app_bar::TopAppBar;
use crate::app::{Root, problem_words, update_root};
use crate::chats::Conv;
use crate::icons::{ARCHIVE, CHECK, CHEVRON_LEFT, CHEVRON_RIGHT, HASH, USERS, icon};
use crate::link::Problem;
use crate::style::{self, BAD, CARD, CARD_EDGE, DIM, FIELD_EDGE, LINK, MUTED, OK, RAISED, REVIEW, RUN, SOFT, TEXT, color};
use crate::ui::input::{InputEvent, TextInput};
use crate::view::{self, ChannelView};
use loomfox_link::view::TaskDetail;
use crate::{probe, when};

/// The sheet that makes a task's channel (`taskch-1`): its name, who is in it.
pub struct MakeSheet {
    pub detail: TaskDetail,
    pub name: Entity<TextInput>,
    pub busy: bool,
    pub error: Option<String>,
}

/// The company's archived channels, as last heard.
#[derive(Default)]
pub struct ArchivedList {
    pub items: Vec<ChannelView>,
    pub loaded: bool,
    pub error: Option<String>,
}

impl Root {
    /// The computer key, company key and computer name Chats and Tasks talk to.
    fn picked_call(&self) -> Option<(std::rc::Rc<crate::link::Mac>, String, String)> {
        let picked = self.company.as_ref()?;
        let computer = self.computers.iter().find(|computer| computer.mac.computer.key == picked.computer)?;
        Some((computer.mac.clone(), picked.company.clone(), computer.name().to_string()))
    }

    /// Opens the sheet that makes the open task's channel, its name filled in.
    pub fn ask_make_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.task_detail.clone() else { return };
        let name = cx.new(|cx| {
            let mut input = TextInput::new(cx).placeholder("channel-name").bare().font_size(px(16.));
            input.set_text(detail.channel_name.clone(), window, cx);
            input
        });
        let sub = cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Submit(_) => this.make_channel(window, cx),
            _ => cx.notify(),
        });
        self._subscriptions.push(sub);
        self.make = Some(MakeSheet { detail, name, busy: false, error: None });
        cx.notify();
    }

    /// Makes the channel the sheet describes, then opens it.
    pub fn make_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((mac, company, on)) = self.picked_call() else { return };
        let Some(sheet) = self.make.as_mut() else { return };
        let name = sheet.name.read(cx).text().trim().trim_start_matches('#').to_string();
        if sheet.busy || name.is_empty() {
            return;
        }
        sheet.busy = true;
        sheet.error = None;
        let task = sheet.detail.task.id.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let answer = mac.call(Request::MakeChannel { company, task, name }).await.unwrap_or(Err(Problem::Unreachable));
            let _ = this.update_in(cx, |this, window, cx| {
                match answer.map(serde_json::from_value::<ChannelView>) {
                    Ok(Ok(channel)) => {
                        this.make = None;
                        let name = channel.name.clone();
                        if let Some(detail) = this.task_detail.as_mut() {
                            detail.channel = Some(channel.clone());
                        }
                        this.chats.channels.retain(|known| known.name != name);
                        this.chats.channels.push(channel);
                        this.open_channel(name, window, cx);
                    },
                    Ok(Err(_)) => {
                        if let Some(sheet) = this.make.as_mut() {
                            sheet.busy = false;
                            sheet.error = Some(format!("{on} made the channel, but this phone couldn't read it. Open Chats to find it."));
                        }
                    },
                    Err(problem) => {
                        if let Some(sheet) = this.make.as_mut() {
                            sheet.busy = false;
                            sheet.error = Some(problem_words(&problem, &on));
                        }
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens channel `name` over whatever is showing, with the company's channels asked again so
    /// its task and members are current.
    pub fn open_channel(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.channel_menu = false;
        self.open_thread(Conv::Channel(name), window, cx);
        self.refresh_chats(cx);
    }

    /// Archives channel `name`: it leaves Chats and stays readable under Archived.
    pub fn archive_channel(&mut self, name: String, cx: &mut Context<Self>) {
        self.channel_change(Request::ArchiveChannel { company: String::new(), channel: name.clone() }, name, true, cx);
    }

    /// Keeps channel `name` once its task is done: no more offer to archive it.
    pub fn keep_channel(&mut self, name: String, cx: &mut Context<Self>) {
        self.channel_change(Request::KeepChannel { company: String::new(), channel: name.clone() }, name, false, cx);
    }

    fn channel_change(&mut self, request: Request, name: String, archive: bool, cx: &mut Context<Self>) {
        let Some((mac, company, on)) = self.picked_call() else { return };
        if self.channel_busy {
            return;
        }
        let request = match request {
            Request::ArchiveChannel { channel, .. } => Request::ArchiveChannel { company, channel },
            Request::KeepChannel { channel, .. } => Request::KeepChannel { company, channel },
            other => other,
        };
        self.channel_busy = true;
        self.channel_error = None;
        self.channel_menu = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = mac.call(request).await.unwrap_or(Err(Problem::Unreachable));
            let _ = this.update(cx, |this, cx| {
                this.channel_busy = false;
                match answer {
                    Ok(value) => {
                        let changed = serde_json::from_value::<ChannelView>(value).ok();
                        if archive {
                            this.chats.channels.retain(|channel| channel.name != name);
                            if this.thread.as_ref().is_some_and(|thread| thread.conv == Conv::Channel(name.clone())) {
                                this.thread = None;
                            }
                            this.refresh_archived(cx);
                        } else if let Some(changed) = changed.clone() {
                            for channel in this.chats.channels.iter_mut().filter(|channel| channel.name == name) {
                                *channel = changed.clone();
                            }
                        }
                        if let Some(detail) = this.task_detail.as_mut().filter(|detail| detail.channel.as_ref().is_some_and(|channel| channel.name == name)) {
                            detail.channel = changed;
                        }
                    },
                    Err(problem) => this.channel_error = Some(problem_words(&problem, &on)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks the picked company's archived channels again. An older computer doesn't know the
    /// request; Chats then never shows Archived.
    pub fn refresh_archived(&mut self, cx: &mut Context<Self>) {
        let Some((mac, company, on)) = self.picked_call() else { return };
        let picked = self.company.clone();
        cx.spawn(async move |this, cx| {
            let answer = mac.call(Request::Archived { company }).await.unwrap_or(Err(Problem::Unreachable));
            let _ = this.update(cx, |this, cx| {
                if this.company != picked {
                    return;
                }
                match answer {
                    Ok(value) => {
                        this.archived.items = view::list(value);
                        this.archived.loaded = true;
                        this.archived.error = None;
                    },
                    Err(Problem::Said(_)) if !this.archived.loaded => {},
                    Err(problem) => this.archived.error = Some(problem_words(&problem, &on)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Deletes archived channel `name` and its posts for good.
    pub fn delete_channel(&mut self, name: String, cx: &mut Context<Self>) {
        let Some((mac, company, on)) = self.picked_call() else { return };
        if self.channel_busy {
            return;
        }
        self.channel_busy = true;
        self.delete_ask = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = mac.call(Request::DeleteChannel { company, channel: name.clone() }).await.unwrap_or(Err(Problem::Unreachable));
            let _ = this.update(cx, |this, cx| {
                this.channel_busy = false;
                match answer {
                    Ok(_) => this.archived.items.retain(|channel| channel.name != name),
                    Err(problem) => this.archived.error = Some(problem_words(&problem, &on)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The channel of the open thread: listed in Chats, or archived.
    pub fn thread_channel(&self, name: &str) -> Option<ChannelView> {
        self.chats.channels.iter().chain(self.archived.items.iter()).find(|channel| channel.name == name).cloned()
    }

    /// The sheet that makes a task's channel (`taskch-1`).
    pub fn make_sheet(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let root = Root::weak(cx);
        let mut sheet = BottomSheet::new("make-channel", self.make.is_some()).title("Make a channel").on_dismiss(move |_, cx| {
            update_root(&root, cx, |root, cx| {
                root.make = None;
                cx.notify();
            })
        });
        let Some(make) = self.make.as_ref() else { return sheet };
        let bots: Vec<String> = make.detail.bots.iter().map(|bot| bot.name.clone()).collect();
        let id = make.detail.task.id.clone();
        let mut members = div().bg(color(CARD)).border_1().border_color(color(CARD_EDGE)).rounded(px(14.)).flex().flex_col();
        members = members.child(member_row(you_face(24.), "You".into(), None, false));
        for name in &bots {
            members = members.child(member_row(crate::needs::face(name, 24.).rounded(px(6.)), name.to_string(), Some(format!("On {id}")), true));
        }
        let refs: Vec<&str> = bots.iter().map(String::as_str).collect();
        let foot = if bots.is_empty() {
            format!("Linked to {id}. Posts with no @-mention go to every bot in the company.")
        } else {
            format!("Linked to {id}. Posts with no @-mention go to {}.", crate::needs::names(&refs))
        };
        let ready = !make.busy && !make.name.read(cx).text().trim().is_empty();
        probe::say(&foot);
        sheet = sheet.child(
            div()
                .px(px(12.))
                .pb(px(16.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(color(DIM)).child("Name"))
                        .child(
                            div()
                                .h(px(48.))
                                .px(px(14.))
                                .rounded(px(12.))
                                .border_1()
                                .border_color(color(FIELD_EDGE))
                                .bg(color(CARD))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(div().text_size(px(16.)).text_color(color(DIM)).child("#"))
                                .child(div().flex_1().min_w_0().child(make.name.clone())),
                        ),
                )
                .child(div().flex().flex_col().gap(px(6.)).child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(color(DIM)).child("Members")).child(members))
                .child(div().text_size(px(13.)).line_height(px(18.)).text_color(color(DIM)).child(foot))
                .children(make.error.clone().map(|error| div().text_size(px(13.5)).line_height(px(19.)).text_color(color(BAD)).child(error)))
                .child(
                    style::primary("make-channel-go", if make.busy { "Making…" } else { "Make channel" })
                        .disabled(!ready)
                        .on_click(cx.listener(|this, _, window, cx| this.make_channel(window, cx))),
                ),
        );
        sheet
    }

    /// The channel menu (`taskch-5`): its task, who is in it, archive.
    pub fn channel_menu_sheet(&mut self, channel: Option<&ChannelView>, cx: &mut Context<Self>) -> impl IntoElement {
        let root = Root::weak(cx);
        let mut sheet = BottomSheet::new("channel-menu", self.channel_menu).on_dismiss(move |_, cx| {
            update_root(&root, cx, |root, cx| {
                root.channel_menu = false;
                cx.notify();
            })
        });
        let Some(channel) = channel.cloned() else { return sheet };
        sheet = sheet.title(format!("#{}", channel.name));
        let mut rows = div().pb(px(12.)).flex().flex_col();
        // Built while closed too, for the sheet's closing slide; only an open one shows.
        let say = |text: &str| if self.channel_menu { probe::say(text) };
        if let Some(task) = channel.task.clone() {
            let id = task.id.clone();
            say(&format!("Open {}", task.id));
            rows = rows.child(menu_row("menu-task", CHEVRON_RIGHT, format!("Open {}", task.id), None, TEXT).on_click(cx.listener(move |this, _, _, cx| this.open_task_from_channel(id.clone(), cx))));
        }
        let mut people = vec!["You".to_string()];
        people.extend(if channel.members.is_empty() { channel.answers.clone() } else { channel.members.clone() });
        let refs: Vec<&str> = people.iter().map(String::as_str).collect();
        say("Members");
        say(&crate::needs::names(&refs));
        rows = rows.child(menu_row("menu-members", USERS, "Members".into(), Some(crate::needs::names(&refs)), TEXT));
        if channel.archived.is_none() {
            let name = channel.name.clone();
            say("Archive channel");
            rows = rows.child(menu_row("menu-archive", ARCHIVE, "Archive channel".into(), None, BAD).on_click(cx.listener(move |this, _, _, cx| this.archive_channel(name.clone(), cx))));
        }
        sheet.child(rows)
    }

    /// From a channel to its task's page, in Tasks.
    fn open_task_from_channel(&mut self, id: String, cx: &mut Context<Self>) {
        self.channel_menu = false;
        let project = self.tasks.items.iter().find(|task| task.id == id).map(|task| task.project.clone()).unwrap_or_default();
        self.thread = None;
        self.tab = crate::app::Tab::Tasks;
        self.refresh_tasks(cx);
        self.open_task((project, id), cx);
    }

    /// The task a channel is for, at the top of it (`taskch-2`): its id, title and status.
    pub fn channel_task_row(&self, channel: &ChannelView, cx: &mut Context<Self>) -> Option<AnyElement> {
        let task = channel.task.clone()?;
        let id = task.id.clone();
        let (word, tint) = status_of(&channel.task_status);
        probe::say(&task.id);
        probe::say(&task.title);
        probe::say(word);
        Some(
            div()
                .id("channel-task")
                .relative()
                .children(probe::target(|| "channel-task"))
                .flex_none()
                .mx(px(12.))
                .mt(px(8.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(14.))
                .bg(color(CARD))
                .border_1()
                .border_color(color(CARD_EDGE))
                .flex()
                .items_center()
                .gap(px(10.))
                .active(|s| s.bg(color(RAISED)))
                .child(div().flex_none().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(color(DIM)).child(task.id.clone()))
                .child(div().flex_1().min_w_0().text_size(px(15.)).font_weight(FontWeight::MEDIUM).text_color(color(TEXT)).truncate().child(task.title.clone()))
                .when(!word.is_empty(), |s| s.child(div().flex_none().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(color(tint)).child(word)))
                .child(icon(CHEVRON_RIGHT).size(px(16.)).text_color(color(DIM)))
                .on_click(cx.listener(move |this, _, _, cx| this.open_task_from_channel(id.clone(), cx)))
                .into_any_element(),
        )
    }

    /// The offer to archive a done task's channel, at the end of it (`taskch-3`).
    pub fn archive_offer(&self, channel: &ChannelView, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !channel.offer_archive || channel.archived.is_some() {
            return None;
        }
        let id = channel.task.as_ref().map(|task| task.id.clone()).unwrap_or_default();
        let (archive, keep) = (channel.name.clone(), channel.name.clone());
        probe::say_with(|| format!("{id} is done"));
        Some(
            div()
                .bg(color(CARD))
                .border_1()
                .border_color(color(CARD_EDGE))
                .rounded(px(16.))
                .p(px(14.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(div().flex().items_center().gap(px(8.)).text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(icon(CHECK).size(px(16.)).text_color(color(OK))).child(format!("{id} is done")))
                .child(div().text_size(px(14.)).line_height(px(20.)).text_color(color(SOFT)).child("Archive this channel? It leaves Chats and stays readable under Archived."))
                .children(self.channel_error.clone().map(|error| div().text_size(px(13.)).text_color(color(BAD)).child(error)))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().child(style::small("offer-archive", "Archive channel", true).full_width().disabled(self.channel_busy).on_click(cx.listener(move |this, _, _, cx| this.archive_channel(archive.clone(), cx)))))
                        .child(div().flex_1().child(style::small("offer-keep", "Keep it", false).full_width().disabled(self.channel_busy).on_click(cx.listener(move |this, _, _, cx| this.keep_channel(keep.clone(), cx))))),
                )
                .into_any_element(),
        )
    }

    /// The archived channels (`taskch-6`, `taskch-7`): read only, each can be deleted for good.
    pub fn archived_page(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = Root::weak(cx);
        let back = div()
            .id("archived-back")
            .relative()
            .children(probe::target(|| "archived-back"))
            .ml(px(-8.))
            .h(px(44.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(2.))
            .rounded_full()
            .text_size(px(17.))
            .text_color(color(LINK))
            .active(|s| s.bg(color(RAISED)))
            .child(icon(CHEVRON_LEFT).size(px(24.)).text_color(color(LINK)))
            .child("Chats")
            .on_click(move |_, _, cx| {
                update_root(&root, cx, |root, cx| {
                    root.back(cx);
                })
            });
        let mut list = div().flex().flex_col().pb(px(24.));
        list = list.child(div().px(px(16.)).pt(px(2.)).pb(px(8.)).text_size(px(13.5)).line_height(px(19.)).text_color(color(DIM)).child("Archived channels are read-only. Tap one to read it."));
        if let Some(error) = self.archived.error.clone() {
            list = list.child(div().px(px(16.)).pb(px(8.)).text_size(px(13.5)).text_color(color(BAD)).child(error));
        }
        for (ix, channel) in self.archived.items.iter().enumerate() {
            let sub = archived_line(channel);
            let (open, ask) = (channel.name.clone(), channel.clone());
            probe::say(&channel.name);
            probe::say(&sub);
            list = list.child(
                div()
                    .id(SharedString::from(format!("archived-{}", channel.name)))
                    .relative()
                    .children(probe::target(|| format!("archived-{}", channel.name)))
                    .min_h(px(64.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .when(ix > 0, |s| s.border_t_1().border_color(color(CARD_EDGE)))
                    .active(|s| s.bg(color(RAISED)))
                    .child(crate::chats::hash_tile(48.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).truncate().child(channel.name.clone()))
                            .when(!sub.is_empty(), |s| s.child(div().text_size(px(13.5)).text_color(color(DIM)).truncate().child(sub))),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("delete-{}", channel.name)))
                            .relative()
                            .children(probe::target(|| format!("delete-{}", channel.name)))
                            .h(px(36.))
                            .px(px(12.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(BAD))
                            .active(|s| s.bg(color(CARD)))
                            .child("Delete")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.delete_ask = Some(ask.clone());
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.open_channel(open.clone(), window, cx))),
            );
        }
        if self.archived.loaded && self.archived.items.is_empty() {
            list = list.child(div().pt(px(80.)).child(style::state(ARCHIVE, MUTED, "Nothing archived", "When a task is done, its channel can be archived here.")));
        }

        let asked = self.delete_ask.clone();
        let (dismiss, confirm) = (Root::weak(cx), Root::weak(cx));
        let name = asked.as_ref().map(|channel| channel.name.clone()).unwrap_or_default();
        let body = asked.as_ref().map(delete_words).unwrap_or_default();
        let dialog = Dialog::new("delete-channel", asked.is_some())
            .headline(format!("Delete #{name}?"))
            .body(body)
            .action("Cancel", {
                let dismiss = dismiss.clone();
                move |_, cx| {
                    update_root(&dismiss, cx, |root, cx| {
                        root.delete_ask = None;
                        cx.notify();
                    })
                }
            })
            .destructive_action("Delete for good", move |_, cx| {
                let name = name.clone();
                update_root(&confirm, cx, |root, cx| root.delete_channel(name, cx));
            })
            .on_dismiss(move |_, cx| {
                update_root(&dismiss, cx, |root, cx| {
                    root.delete_ask = None;
                    cx.notify();
                })
            });

        TopAppBar::new("archived-bar", "Archived").large(true).title_weight(FontWeight::BOLD).lead(back).child(list).child(dialog)
    }
}

/// You, among the members: the warm glow the boards draw for you.
fn you_face(size: f32) -> Div {
    div().flex_none().size(px(size)).rounded_full().bg(color(0xFFC28C)).border_2().border_color(color(0x8A4A22))
}

/// A row of the channel menu.
fn menu_row(id: &'static str, glyph: &'static [u8], label: String, value: Option<String>, tint: u32) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .relative()
        .children(probe::target(|| id))
        .min_h(px(52.))
        .px(px(12.))
        .rounded(px(14.))
        .flex()
        .items_center()
        .gap(px(14.))
        .active(|s| s.bg(color(RAISED)))
        .child(icon(glyph).size(px(20.)).text_color(color(if tint == TEXT { DIM } else { tint })))
        .child(div().flex_1().min_w_0().text_size(px(16.)).text_color(color(tint)).child(label))
        .children(value.map(|value| div().max_w(gpui::relative(0.55)).text_size(px(14.5)).text_color(color(DIM)).truncate().child(value)))
}

/// Who is in a new channel: a face, the name, and why.
fn member_row(tile: Div, name: String, sub: Option<String>, line: bool) -> Div {
    probe::say(&name);
    sub.iter().for_each(probe::say);
    div()
        .min_h(px(50.))
        .px(px(14.))
        .py(px(8.))
        .flex()
        .items_center()
        .gap(px(12.))
        .when(line, |s| s.border_t_1().border_color(color(CARD_EDGE)))
        .child(tile)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_size(px(16.)).child(name))
                .children(sub.map(|sub| div().text_size(px(13.)).text_color(color(DIM)).child(sub))),
        )
        .child(icon(CHECK).size(px(18.)).text_color(color(LINK)))
}

/// A task status in words and its colour, as a channel shows its task.
fn status_of(status: &str) -> (&'static str, u32) {
    match status {
        "doing" => ("Doing", RUN),
        "review" => ("Review", REVIEW),
        "done" => ("Done", OK),
        "todo" => ("To do", MUTED),
        _ => ("", MUTED),
    }
}

/// "FORGE-2 · archived today", "Archived 3 Dec".
fn archived_line(channel: &ChannelView) -> String {
    let when = channel.archived.as_deref().map(archived_when).unwrap_or_default();
    match (&channel.task, when.is_empty()) {
        (Some(task), false) => format!("{} · archived {when}", task.id),
        (Some(task), true) => task.id.clone(),
        (None, false) => format!("Archived {when}"),
        (None, true) => String::new(),
    }
}

/// "today", "yesterday", or the date ("3 Dec").
fn archived_when(at: &str) -> String {
    let Some(then) = when::unix(at) else { return String::new() };
    let days = when::now() / 86_400 - then / 86_400;
    match days {
        0 => "today".into(),
        1 => "yesterday".into(),
        _ => when::date(then),
    }
}

/// What deleting a channel erases, and what it leaves.
fn delete_words(channel: &ChannelView) -> String {
    let posts = match channel.count {
        0 => "Its messages are".to_string(),
        1 => "Its one message is".to_string(),
        n => format!("Its {n} messages are"),
    };
    match &channel.task {
        Some(task) => format!("{posts} erased for good. This can’t be undone. {} and its task chat stay as they are.", task.id),
        None => format!("{posts} erased for good. This can’t be undone."),
    }
}

/// The task page's link to its channel (`taskch-4`).
pub fn channel_cell(channel: &ChannelView) -> gpui::Stateful<Div> {
    probe::say(&channel.name);
    div()
        .id("task-channel")
        .relative()
        .children(probe::target(|| "task-channel"))
        .min_h(px(56.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(14.))
        .bg(color(CARD))
        .border_1()
        .border_color(color(CARD_EDGE))
        .flex()
        .items_center()
        .gap(px(12.))
        .active(|s| s.bg(color(RAISED)))
        .child(icon(HASH).size(px(20.)).text_color(color(DIM)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).truncate().child(channel.name.clone()))
                .child(div().text_size(px(13.)).text_color(color(DIM)).child(if channel.archived.is_some() { "Archived. Read-only." } else { "This task’s channel" })),
        )
        .child(icon(CHEVRON_RIGHT).size(px(16.)).text_color(color(DIM)))
}
