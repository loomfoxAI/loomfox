//! Tasks: the picked company's board (boards v1-tasks-1 and v1-tasks-2). A computer on revision
//! 2 also tells who made a task, its bots and its latest steps; an older one leaves the page to
//! what the list knows. On a revision 4 computer the task page moves a task (To do, Doing, In
//! review, Done) and starts a To do task on its bot, each bound to the page as drawn. Discarding,
//! and approving work that merges, stay on a computer.

use std::time::Instant;

use gpui::{AnyElement, Context, Div, FontWeight, HighlightStyle, SharedString, StyledText, Task, Window, div, prelude::*, px};
use loomfox_link::proto::Request;

use crate::android::bottom_sheet::BottomSheet;
use crate::android::top_app_bar::TopAppBar;
use crate::app::{Net, Root, problem_words, update_root};
use crate::icons::{CHECK, CHEVRON_DOWN, CHEVRON_LEFT, CHEVRON_RIGHT, FOLDER, HASH, LOADER_CIRCLE, SETTINGS, icon};
use crate::link::Problem;
use crate::needs::{face, offline_state, pill, tag};
use crate::style::{self, BODY, CARD, CARD_EDGE, DIM, LINE, LINK, MUTED, OK, ORANGE, RAISED, REVIEW, RUN, SOFT, TEXT, color};
use crate::touch::safe_area;
use crate::view::{self, TaskView};
use loomfox_link::view::{ShownTask, TaskDetail};
use crate::{probe, when};

/// The board's columns, in the order the phone lists them: what moves first.
const ORDER: [(&str, &str); 4] = [("doing", "Doing"), ("review", "Review"), ("todo", "To do"), ("done", "Done")];

/// The first revision that checks a move or a Start against the page the phone drew.
const CHECKS_SHOWN: u32 = 4;

/// Moving and starting the open task.
#[derive(Default)]
pub struct TaskControl {
    /// The status picker is up, with the status and page it opened on: a move sends these,
    /// never what the page says by the time a status is tapped.
    pub picked: Option<(String, ShownTask)>,
    /// A move or Start under way: held until the page has been read again after it.
    pub acting: bool,
    /// What came of the last one.
    pub note: Option<(String, bool)>,
    /// What the page drew ([`TaskDetail::drawn`]) and since when: a tap counts only once it
    /// has stayed the same for [`crate::app::SETTLE`].
    drawn: Option<(String, Instant)>,
}

/// The picked company's tasks, as last heard.
#[derive(Default)]
pub struct TaskList {
    pub items: Vec<TaskView>,
    pub loaded: bool,
    pub asking: bool,
    pub error: Option<String>,
}

impl Root {
    /// Asks the picked company's tasks again.
    pub fn refresh_tasks(&mut self, cx: &mut Context<Self>) {
        self.keep_company();
        let Some(picked) = self.company.clone() else { return };
        let Some(computer) = self.computers.iter().find(|computer| computer.mac.computer.key == picked.computer) else { return };
        if self.tasks.asking {
            return;
        }
        self.tasks.asking = true;
        let (mac, on) = (computer.mac.clone(), computer.name().to_string());
        cx.spawn(async move |this, cx| {
            let answer = mac.call(Request::Tasks { company: picked.company.clone() }).await.unwrap_or(Err(Problem::Unreachable));
            let _ = this.update(cx, |this, cx| {
                if this.company.as_ref() != Some(&picked) {
                    return;
                }
                this.tasks.asking = false;
                match answer {
                    Ok(value) => {
                        this.tasks.items = view::list(value);
                        this.tasks.loaded = true;
                        this.tasks.error = None;
                    },
                    Err(problem) => this.tasks.error = Some(problem_words(&problem, &on)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens a task in full and asks its computer for the rest of it (revision 2). An older
    /// computer refuses the request; the page then shows what the list has.
    pub fn open_task(&mut self, key: (String, String), cx: &mut Context<Self>) {
        self.task_open = Some(key);
        self.task_detail = None;
        self.task_ctl = TaskControl::default();
        cx.notify();
        self.refresh_task(cx).detach();
    }

    /// Reads the open task again. A page that changed closes the status picker, which was
    /// opened on what it said before, and its taps wait [`crate::app::SETTLE`] from now.
    pub fn refresh_task(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let Some(key) = self.task_open.clone() else { return Task::ready(()) };
        let Some(picked) = self.company.clone() else { return Task::ready(()) };
        let Some(computer) = self.computers.iter().find(|computer| computer.mac.computer.key == picked.computer) else { return Task::ready(()) };
        let mac = computer.mac.clone();
        cx.spawn(async move |this, cx| {
            let answer = mac.call(Request::Task { company: picked.company.clone(), id: key.1.clone() }).await;
            let detail = match answer {
                Ok(Ok(value)) => serde_json::from_value::<TaskDetail>(value).ok(),
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                if this.task_open.as_ref() == Some(&key) && this.company.as_ref() == Some(&picked) {
                    // Opened from a channel, which names the task but not its project: the
                    // detail says which project it is in.
                    let detail = detail.filter(|detail| detail.task.id == key.1 && (key.0.is_empty() || detail.task.project == key.0));
                    if let Some(detail) = detail.as_ref().filter(|_| key.0.is_empty()) {
                        this.task_open = Some((detail.task.project.clone(), key.1.clone()));
                    }
                    if detail.is_some() && detail != this.task_detail {
                        this.task_ctl.drawn = detail.as_ref().map(|detail| (detail.drawn(), Instant::now()));
                        this.task_ctl.picked = None;
                        this.task_detail = detail;
                        cx.notify();
                    }
                }
            });
        })
    }

    /// Whether the open task's computer takes moves and Start checked against the page.
    fn can_change(&self) -> bool {
        let Some(picked) = self.company.as_ref() else { return false };
        self.computers.iter().find(|computer| computer.mac.computer.key == picked.computer).and_then(|computer| computer.revision).is_some_and(|revision| revision >= CHECKS_SHOWN)
    }

    /// Whether the page has stayed the same long enough to take a tap: one that lands just as
    /// it changed was meant for what was there before.
    fn task_settled(&self) -> bool {
        match (&self.task_detail, &self.task_ctl.drawn) {
            (Some(detail), Some((drawn, since))) => *drawn == detail.drawn() && since.elapsed() >= crate::app::SETTLE,
            _ => false,
        }
    }

    /// Opens the status picker on the page as it is now.
    fn open_status_picker(&mut self, cx: &mut Context<Self>) {
        if self.task_ctl.acting || !self.task_settled() {
            return;
        }
        let Some(detail) = &self.task_detail else { return };
        self.task_ctl.picked = Some((detail.task.status.clone(), ShownTask::from(&detail.task)));
        cx.notify();
    }

    /// Moves the open task to `to`, from the status and page the picker opened on.
    fn move_task(&mut self, to: &'static str, cx: &mut Context<Self>) {
        let Some((from, shown)) = self.task_ctl.picked.take() else { return };
        if self.task_ctl.acting {
            return;
        }
        let (Some(picked), Some((_, id))) = (self.company.clone(), self.task_open.clone()) else { return };
        let Some(computer) = self.computers.iter().find(|computer| computer.mac.computer.key == picked.computer) else { return };
        let (mac, on) = (computer.mac.clone(), computer.name().to_string());
        self.task_ctl.acting = true;
        self.task_ctl.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = mac.call(Request::SetTaskStatus { company: picked.company.clone(), task: id, from, to: to.into(), shown }).await.unwrap_or(Err(Problem::Unreachable));
            let note = match answer {
                Ok(_) => (format!("Moved to {}.", status_name(to)), false),
                Err(problem) => (problem_words(&problem, &on), true),
            };
            this.after_task_press(note, cx).await;
        })
        .detach();
    }

    /// Starts the open To do task on its bot, as the page draws it.
    fn start_task_work(&mut self, cx: &mut Context<Self>) {
        if self.task_ctl.acting || !self.task_settled() {
            return;
        }
        let Some(detail) = self.task_detail.clone() else { return };
        let Some(bot) = detail.task.bot_id.clone() else { return };
        let Some(picked) = self.company.clone() else { return };
        let Some(computer) = self.computers.iter().find(|computer| computer.mac.computer.key == picked.computer) else { return };
        let (mac, on) = (computer.mac.clone(), computer.name().to_string());
        let name = detail.task.bot.clone().unwrap_or_default();
        self.task_ctl.acting = true;
        self.task_ctl.note = None;
        cx.notify();
        let request = Request::StartWork {
            company: picked.company.clone(),
            task: detail.task.id.clone(),
            bot,
            title: detail.task.title.clone(),
            body: detail.task.body.clone(),
            project_id: detail.task.project_id.clone(),
        };
        cx.spawn(async move |this, cx| {
            let answer = mac.call(request).await.unwrap_or(Err(Problem::Unreachable));
            let note = match answer {
                Ok(_) => (format!("{name} started on it."), false),
                Err(problem) => (format!("{name} didn’t start: {}", problem_words(&problem, &on)), true),
            };
            this.after_task_press(note, cx).await;
        })
        .detach();
    }
}

/// After a move or Start: the note, then the page and the board read again before another
/// press counts.
trait AfterPress {
    async fn after_task_press(&self, note: (String, bool), cx: &mut gpui::AsyncApp);
}

impl AfterPress for gpui::WeakEntity<Root> {
    async fn after_task_press(&self, note: (String, bool), cx: &mut gpui::AsyncApp) {
        let Ok(read) = self.update(cx, |this, cx| {
            this.task_ctl.note = Some(note);
            this.refresh_tasks(cx);
            this.refresh_task(cx)
        }) else { return };
        read.await;
        let _ = self.update(cx, |this, cx| {
            this.task_ctl.acting = false;
            cx.notify();
        });
    }
}

impl Root {

    /// The Tasks tab: the board by column, Doing first.
    pub fn tasks_page(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pill_el = self.company_pill(cx);
        let unreachable = self
            .company
            .as_ref()
            .and_then(|picked| self.computers.iter().find(|computer| computer.mac.computer.key == picked.computer))
            .filter(|computer| computer.net == Net::Unreachable && !self.tasks.loaded)
            .map(|computer| computer.name().to_string());

        let content: AnyElement = if self.company.is_none() {
            div().into_any_element()
        } else if let Some(name) = unreachable {
            offline_state(&name, cx).pt(px(100.)).into_any_element()
        } else {
            let mut list = div().pb(px(24.)).flex().flex_col();
            if let Some(error) = self.tasks.error.clone().filter(|_| !self.tasks.loaded) {
                list = list.child(div().px(px(16.)).pt(px(14.)).text_size(px(14.)).text_color(color(style::BAD)).child(error));
            }
            for (status, label) in ORDER {
                let rows: Vec<&TaskView> = self.tasks.items.iter().filter(|task| task.status == status).collect();
                if rows.is_empty() {
                    continue;
                }
                probe::say(label);
                list = list.child(
                    div()
                        .px(px(16.))
                        .pt(px(18.))
                        .pb(px(6.))
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .text_size(px(19.))
                        .line_height(px(24.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(color(TEXT))
                        .child(label)
                        .child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).text_color(color(DIM)).child(rows.len().to_string())),
                );
                for task in rows {
                    let key = (task.project.clone(), task.id.clone());
                    list = list.child(
                        task_row(task).on_click(cx.listener(move |this, _, _, cx| this.open_task(key.clone(), cx))),
                    );
                }
            }
            if self.tasks.loaded && self.tasks.items.is_empty() {
                list = list.child(div().pt(px(100.)).child(style::state(CHECK, MUTED, "No tasks yet", "When you or a bot makes a task in Loomfox on your computer, it shows up here.")));
            }
            list.into_any_element()
        };

        let mut bar = TopAppBar::new("tasks-bar", "Tasks").large(true).title_weight(FontWeight::BOLD).action("settings", SETTINGS, {
                let root = Root::weak(cx);
                move |_, cx| update_root(&root, cx, |root, cx| root.open_settings(cx))
            });
        if let Some(pill_el) = pill_el {
            bar = bar.lead(pill_el);
        }
        bar.child(content)
    }

    /// A task in full: its goal, the bot on it, and where it stands.
    pub fn task_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let top = safe_area(window, cx).top;
        let bottom = safe_area(window, cx).bottom;
        let Some((project, id)) = self.task_open.clone() else { return div() };
        // The page in full when there is one: it is what a move or Start binds, so it is what
        // the page draws.
        let full = self.task_detail.as_ref().filter(|detail| detail.task.id == id && (project.is_empty() || detail.task.project == project)).map(|detail| detail.task.clone());
        let listed = || self.tasks.items.iter().find(|task| task.project == project && task.id == id).cloned();
        let Some(task) = full.or_else(listed) else { return div() };
        let controls = self.can_change() && self.task_detail.as_ref().is_some_and(|detail| detail.task.id == task.id);
        let root = Root::weak(cx);
        let back = div()
            .id("task-back")
            .relative()
            .children(probe::target(|| "task-back"))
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
            .child("Tasks")
            .on_click(move |_, _, cx| {
                update_root(&root, cx, |root, cx| {
                    root.back(cx);
                })
            });

        probe::say_with(|| format!("{} {}", task.id, loomfox_link::visible::shown(&task.title)));
        probe::say_with(|| loomfox_link::visible::shown(task.body.trim()));
        let (word, tint) = status_word(&task.status);
        let facts = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(fact(
                "Status",
                // On a computer that takes moves from a phone, the status opens the picker.
                if controls {
                    div()
                        .id("task-status")
                        .relative()
                        .children(probe::target(|| "task-status"))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(pill(word, tint, None))
                        .child(icon(CHEVRON_DOWN).size(px(16.)).text_color(color(DIM)))
                        .on_click(cx.listener(|this, _, _, cx| this.open_status_picker(cx)))
                        .into_any_element()
                } else {
                    pill(word, tint, None).into_any_element()
                },
            ))
            .child(fact("Project", tag(FOLDER, task.project.clone()).text_size(px(15.)).text_color(color(BODY))))
            // Only a bot is named as maker: the task file is one bots can write, so it never says "You".
            .children(self.task_detail.as_ref().filter(|detail| !detail.made_by.is_empty()).map(|detail| {
                fact("Made by", div().flex().items_center().gap(px(8.)).child(face(&detail.made_by, 22.).rounded(px(6.))).child(div().text_size(px(15.)).child(detail.made_by.clone())))
            }));

        let mut page = div()
            .px(px(16.))
            .pt(px(4.))
            .pb(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .text_size(px(26.))
                    .line_height(px(32.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(TEXT))
                    .child({
                        // The id leads the title in the same run of text, dimmer and lighter. Its
                        // words draw any character that doesn't show as itself as its code.
                        let text = format!("{} {}", task.id, loomfox_link::visible::shown(&task.title));
                        let id = HighlightStyle { color: Some(color(DIM)), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
                        StyledText::new(text).with_highlights([(0..task.id.len(), id)])
                    }),
            )
            .child(facts);
        if !task.body.trim().is_empty() {
            page = page.child(div().text_size(px(15.5)).line_height(px(22.)).text_color(color(SOFT)).child(loomfox_link::visible::shown(task.body.trim())));
        }
        match self.task_detail.clone() {
            Some(detail) => {
                // Its channel (`taskch-4`), and the offer to archive it once the task is done.
                if let Some(channel) = detail.channel.clone() {
                    let name = channel.name.clone();
                    page = page.child(crate::taskch::channel_cell(&channel).on_click(cx.listener(move |this, _, window, cx| this.open_channel(name.clone(), window, cx))));
                    if channel.offer_archive && channel.archived.is_none() {
                        let name = channel.name.clone();
                        page = page.child(
                            div()
                                .bg(color(CARD))
                                .border_1()
                                .border_color(color(CARD_EDGE))
                                .rounded(px(14.))
                                .px(px(14.))
                                .py(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(div().flex_1().min_w_0().text_size(px(14.5)).line_height(px(20.)).text_color(color(SOFT)).child(format!("{} is done. Archive its channel?", task.id)))
                                .child(style::small("task-archive", "Archive", false).disabled(self.channel_busy).on_click(cx.listener(move |this, _, _, cx| this.archive_channel(name.clone(), cx)))),
                        );
                    }
                    if let Some(error) = self.channel_error.clone() {
                        page = page.child(div().text_size(px(13.5)).text_color(color(style::BAD)).child(error));
                    }
                }
                if !detail.bots.is_empty() {
                    let heading = if detail.bots.len() == 1 { "Bot on it" } else { "Bots on it" };
                    let mut group = div().bg(color(CARD)).border_1().border_color(color(CARD_EDGE)).rounded(px(14.)).flex().flex_col();
                    for (ix, bot) in detail.bots.iter().enumerate() {
                        let sub = [bot.agent.as_str(), bot.part.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
                        let state = if bot.working { working_mark("Working") } else { div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(color(DIM)).child("Idle") };
                        group = group.child(bot_cell(&bot.name, &sub, state).when(ix > 0, |s| s.border_t_1().border_color(color(CARD_EDGE))));
                    }
                    page = page.child(section(heading)).child(group);
                }
                if !detail.steps.is_empty() {
                    let mut steps = div().flex().flex_col().gap(px(12.));
                    for (ix, step) in detail.steps.iter().take(STEPS).enumerate() {
                        let current = ix == 0 && task.working;
                        let at = step_time(&step.at);
                        let text = if at.is_empty() { step.text.clone() } else { format!("{} · {at}", step.text) };
                        probe::say(&step.text);
                        probe::say(step.words.trim());
                        let glyph = if current {
                            icon(LOADER_CIRCLE).size(px(14.)).text_color(color(ORANGE))
                        } else {
                            icon(CHECK).size(px(14.)).text_color(color(DIM))
                        };
                        steps = steps.child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(10.))
                                .child(div().w(px(18.)).pt(px(3.)).flex().flex_none().justify_center().child(glyph))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .text_size(px(14.5))
                                        .line_height(px(20.))
                                        .text_color(color(if current { TEXT } else { SOFT }))
                                        .when(current, |s| s.font_weight(FontWeight::MEDIUM))
                                        .child(text)
                                        // The bot's own words on the step, quoted as its, apart from Loomfox's line.
                                        .when(!step.words.trim().is_empty(), |s| {
                                            s.child(div().pl(px(10.)).border_l_2().border_color(color(LINE)).text_color(color(SOFT)).font_weight(FontWeight::NORMAL).child(step.words.trim().to_string()))
                                        }),
                                ),
                        );
                    }
                    page = page.child(section("Latest steps")).child(steps);
                }
            },
            None => {
                if let Some(bot) = task.bot.clone() {
                    let state = if task.waiting_on_you {
                        div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(color(ORANGE)).child("Waiting for you")
                    } else if task.working {
                        working_mark("Working")
                    } else {
                        div()
                    };
                    page = page.child(section("Bot on it")).child(
                        div().bg(color(CARD)).border_1().border_color(color(CARD_EDGE)).rounded(px(14.)).child(bot_cell(&bot, &task.line, state)),
                    );
                }
            },
        }

        let can_make = self.task_detail.as_ref().is_some_and(|detail| detail.channel.is_none());
        let make_sheet = self.make_sheet(cx).into_any_element();
        let status_sheet = self.status_sheet(&task, cx).into_any_element();
        // Start, for a To do task with a bot. Words that could hide what the bot is told start
        // only from the computer.
        let hidden = loomfox_link::visible::hides_anything(&task.title) || loomfox_link::visible::hides_anything(&task.body);
        let todo = task.status == "todo";
        let start = (controls && todo && !hidden && task.bot_id.is_some()).then(|| {
            style::primary("task-start", format!("Start {}", task.bot.clone().unwrap_or_default()))
                .disabled(self.task_ctl.acting)
                .on_click(cx.listener(|this, _, _, cx| this.start_task_work(cx)))
        });
        let foot = if controls { "Discarding, and approving work that merges, happen on a computer." } else { "Other changes happen on a computer." };
        probe::say(foot);
        let note = self.task_ctl.note.clone();
        if let Some((note, _)) = &note {
            probe::say(note);
        }
        if hidden && todo {
            probe::say("Its words have characters that don’t show as themselves, drawn as their codes above. Start it on your computer.");
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_none().pt(top).px(px(8.)).h(top + px(52.)).flex().items_center().child(back))
            .child(div().id("task-page").flex_1().min_h_0().overflow_y_scroll().child(page))
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(color(LINE))
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(bottom + px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    // A task with no channel yet can get one (`taskch-1`), on a computer that tells
                    // the phone the task in full (revision 2).
                    .when(can_make, |s| {
                        s.child(
                            style::secondary("make-a-channel", "Make a channel")
                                .leading(icon(HASH).size(px(18.)).text_color(color(TEXT)))
                                .on_click(cx.listener(|this, _, window, cx| this.ask_make_channel(window, cx))),
                        )
                    })
                    .when(hidden && todo, |s| {
                        s.child(div().text_center().text_size(px(14.)).line_height(px(20.)).text_color(color(ORANGE)).child("Its words have characters that don’t show as themselves, drawn as their codes above. Start it on your computer."))
                    })
                    .children(start)
                    .children(note.map(|(note, bad)| div().text_center().text_size(px(14.)).line_height(px(20.)).text_color(color(if bad { style::BAD } else { SOFT })).child(note)))
                    .child(div().text_center().text_size(px(13.5)).line_height(px(19.)).text_color(color(DIM)).child(foot)),
            )
            .child(make_sheet)
            .child(status_sheet)
    }
}

impl Root {
    /// The status picker: every status but the one it opened on. Discarding stays on a computer.
    fn status_sheet(&mut self, task: &TaskView, cx: &mut Context<Self>) -> impl IntoElement {
        let root = Root::weak(cx);
        let mut sheet = BottomSheet::new("task-status", self.task_ctl.picked.is_some()).title(format!("Move {}", task.id)).on_dismiss(move |_, cx| {
            update_root(&root, cx, |root, cx| {
                root.task_ctl.picked = None;
                cx.notify();
            })
        });
        let Some((from, _)) = self.task_ctl.picked.clone() else { return sheet };
        let mut rows = div().px(px(8.)).pb(px(12.)).flex().flex_col();
        for to in ["todo", "doing", "review", "done"] {
            if to == from {
                continue;
            }
            let tint = status_word(to).1;
            let word = status_name(to);
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("move-{to}")))
                    .relative()
                    .min_h(px(52.))
                    .px(px(12.))
                    .rounded(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .active(|s| s.bg(color(RAISED)))
                    .child(div().size(px(10.)).rounded_full().bg(color(tint)))
                    .children(probe::target(|| format!("move-{to}")))
                    .child({
                        probe::say(word);
                        div().flex_1().text_size(px(16.)).text_color(color(TEXT)).child(word)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.move_task(to, cx))),
            );
        }
        sheet = sheet.child(rows);
        sheet
    }
}

/// How many of a task's steps its page shows, newest first.
const STEPS: usize = 6;

/// A heading over a part of the task page (`.h2s`).
fn section(text: &str) -> Div {
    probe::say(text);
    div().pt(px(6.)).text_size(px(19.)).line_height(px(24.)).font_weight(FontWeight::BOLD).text_color(color(TEXT)).child(text.to_string())
}

/// A bot on the task (`.cell`): its face, name, what it does there, and its state on the right.
fn bot_cell(name: &str, sub: &str, state: Div) -> Div {
    probe::say(name);
    probe::say(sub);
    div()
        .min_h(px(56.))
        .px(px(14.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(face(name, 32.).rounded(px(8.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_size(px(16.)).line_height(px(21.)).font_weight(FontWeight::MEDIUM).text_color(color(TEXT)).child(name.to_string()))
                .when(!sub.is_empty(), |s| s.child(div().text_size(px(13.)).line_height(px(18.)).text_color(color(DIM)).truncate().child(sub.to_string()))),
        )
        .child(div().flex_none().child(state))
}

/// "Working", with the spinner glyph (`.sl.run`).
fn working_mark(text: &str) -> Div {
    probe::say(text);
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color(RUN))
        .child(icon(LOADER_CIRCLE).size(px(12.)).text_color(color(RUN)))
        .child(text.to_string())
}

/// When a step happened: "now" in the first minute, else the time of day.
fn step_time(at: &str) -> String {
    match when::unix(at) {
        Some(seconds) if when::now().saturating_sub(seconds) < 60 => "now".to_string(),
        Some(seconds) => when::clock(seconds),
        None => String::new(),
    }
}

/// A status in words, and its colour (`.st`).
fn status_word(status: &str) -> (&'static str, u32) {
    match status {
        "doing" => ("Doing", RUN),
        "review" => ("Review", REVIEW),
        "done" => ("Done", OK),
        _ => ("To do", MUTED),
    }
}

/// A status as the picker names it.
fn status_name(status: &str) -> &'static str {
    match status {
        "doing" => "Doing",
        "review" => "In review",
        "done" => "Done",
        _ => "To do",
    }
}

/// A label and its value (`.kv`).
fn fact(label: &str, value: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(div().w(px(84.)).flex_none().text_size(px(15.)).text_color(color(DIM)).child(label.to_string()))
        .child(value)
}

/// A task on the board (`.row`): the bot's face, the task, and where it stands.
fn task_row(task: &TaskView) -> gpui::Stateful<Div> {
    let who = task.bot.clone();
    let line: Div = match task.status.as_str() {
        "review" => quiet("Waiting on your review".to_string(), REVIEW),
        "done" => {
            let ago = when::ago(&task.updated);
            quiet(if ago.is_empty() || ago == "now" { "Done".to_string() } else { format!("Done {ago} ago") }, DIM)
        },
        _ if task.waiting_on_you => quiet(format!("{} · waiting for you", who.clone().unwrap_or_default()), ORANGE),
        _ if task.working => {
            let what = if task.line.is_empty() { "working".to_string() } else { task.line.clone() };
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(14.))
                .line_height(px(19.))
                .text_color(color(RUN))
                .child(icon(LOADER_CIRCLE).size(px(12.)).text_color(color(RUN)))
                // The computer's line usually names the bot already ("Nadia started on OPN-3").
                .child(div().truncate().child(match &who {
                    Some(name) if !what.starts_with(name.as_str()) => format!("{name} · {what}"),
                    _ => what,
                }))
        },
        _ => quiet(who.clone().unwrap_or_else(|| "No bot on it yet".to_string()), MUTED),
    };
    let tile = match &who {
        Some(name) => face(name, 32.).rounded(px(8.)),
        None => div().flex_none().size(px(32.)).rounded(px(8.)).bg(color(CARD)).border_1().border_color(color(CARD_EDGE)),
    };
    let id = SharedString::from(format!("task-{}-{}", task.project, task.id));
    probe::say_with(|| format!("{} {}", task.id, task.title));
    div()
        .id(id.clone())
        .relative()
        .children(probe::target(|| id))
        .min_h(px(64.))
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
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .min_w_0()
                        .text_size(px(16.))
                        .line_height(px(21.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(div().flex_none().text_color(color(DIM)).child(task.id.clone()))
                        .child(div().min_w_0().truncate().text_color(color(TEXT)).child(task.title.clone())),
                )
                .child(line),
        )
        .child(icon(CHEVRON_RIGHT).size(px(16.)).text_color(color(DIM)))
}

fn quiet(text: String, tint: u32) -> Div {
    probe::say(&text);
    div().truncate().text_size(px(14.)).line_height(px(19.)).text_color(color(tint)).child(text)
}
