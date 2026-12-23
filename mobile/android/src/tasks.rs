//! Tasks: the picked company's board, read only (boards v1-tasks-1 and v1-tasks-2). Status
//! changes happen on a computer. Making a task's channel, the one thing the board lets the phone
//! do, waits for the bridge's MakeChannel (revision 2), and so does a task's list of steps.

use gpui::{AnyElement, Context, Div, FontWeight, HighlightStyle, SharedString, StyledText, Window, div, prelude::*, px};
use loomfox_link::proto::Request;

use crate::android::top_app_bar::TopAppBar;
use crate::app::{Net, Root, problem_words, update_root};
use crate::icons::{CHECK, CHEVRON_LEFT, CHEVRON_RIGHT, FOLDER, LOADER_CIRCLE, icon};
use crate::link::Problem;
use crate::needs::{face, offline_state, pill, tag};
use crate::style::{self, BODY, CARD, CARD_EDGE, DIM, LINE, LINK, MUTED, OK, ORANGE, RAISED, REVIEW, RUN, SOFT, TEXT, color};
use crate::touch::safe_area;
use crate::view::{self, TaskView};
use crate::when;

/// The board's columns, in the order the phone lists them: what moves first.
const ORDER: [(&str, &str); 4] = [("doing", "Doing"), ("review", "Review"), ("todo", "To do"), ("done", "Done")];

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
                        task_row(task).on_click(cx.listener(move |this, _, _, cx| {
                            this.task_open = Some(key.clone());
                            cx.notify();
                        })),
                    );
                }
            }
            if self.tasks.loaded && self.tasks.items.is_empty() {
                list = list.child(div().pt(px(100.)).child(style::state(CHECK, MUTED, "No tasks yet", "When you or a bot makes a task in Loomfox on your computer, it shows up here.")));
            }
            list.into_any_element()
        };

        let mut bar = TopAppBar::new("tasks-bar", "Tasks").large(true).title_weight(FontWeight::BOLD);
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
        let Some(task) = self.tasks.items.iter().find(|task| task.project == project && task.id == id).cloned() else { return div() };
        let root = Root::weak(cx);
        let back = div()
            .id("task-back")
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

        let (word, tint) = status_word(&task.status);
        let facts = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(fact("Status", pill(word, tint, None)))
            .child(fact("Project", tag(FOLDER, task.project.clone()).text_size(px(15.)).text_color(color(BODY))));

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
                        // The id leads the title in the same run of text, dimmer and lighter.
                        let text = format!("{} {}", task.id, task.title);
                        let id = HighlightStyle { color: Some(color(DIM)), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
                        StyledText::new(text).with_highlights([(0..task.id.len(), id)])
                    }),
            )
            .child(facts);
        if !task.body.trim().is_empty() {
            page = page.child(div().text_size(px(15.5)).line_height(px(22.)).text_color(color(SOFT)).child(task.body.trim().to_string()));
        }
        if let Some(bot) = task.bot.clone() {
            let state = if task.waiting_on_you {
                Some(("Waiting for you", ORANGE))
            } else if task.working {
                Some(("Working", RUN))
            } else {
                None
            };
            page = page.child(div().pt(px(6.)).text_size(px(19.)).line_height(px(24.)).font_weight(FontWeight::BOLD).child("Bot on it")).child(
                div()
                    .bg(color(CARD))
                    .border_1()
                    .border_color(color(CARD_EDGE))
                    .rounded(px(14.))
                    .px(px(14.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(face(&bot, 32.).rounded(px(8.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(bot))
                            .when(!task.line.is_empty(), |s| s.child(div().text_size(px(13.5)).text_color(color(DIM)).truncate().child(task.line.clone()))),
                    )
                    .children(state.map(|(text, tint)| div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(color(tint)).child(text))),
            );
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
                    .text_center()
                    .text_size(px(13.5))
                    .line_height(px(19.))
                    .text_color(color(DIM))
                    .child("Other changes happen on a computer."),
            )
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
                .child(div().truncate().child(format!("{} · {what}", who.clone().unwrap_or_default())))
        },
        _ => quiet(who.clone().unwrap_or_else(|| "No bot on it yet".to_string()), MUTED),
    };
    let tile = match &who {
        Some(name) => face(name, 32.).rounded(px(8.)),
        None => div().flex_none().size(px(32.)).rounded(px(8.)).bg(color(CARD)).border_1().border_color(color(CARD_EDGE)),
    };
    div()
        .id(SharedString::from(format!("task-{}-{}", task.project, task.id)))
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
    div().truncate().text_size(px(14.)).line_height(px(19.)).text_color(color(tint)).child(text)
}
