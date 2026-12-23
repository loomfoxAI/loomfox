//! The card under a bot's DM answer that proposes tasks (boards v1-chats-5-propose and
//! v1-chats-6-made): Make N tasks, Edit, Not now; once made, Start on each and Start both.
//! Making only adds them to To do; nothing starts until Start. The same rules as the iPhone:
//! titles draw hidden characters as their codes, and a card with any hidden one offers no Make
//! or Start, only a line saying to do it on the computer.

use std::collections::HashSet;

use gpui::{AnyElement, Context, FontWeight, Window, div, prelude::*, px};
use loomfox_link::proto::Request;
use loomfox_link::view::{ProposalView, ProposedTask};

use crate::app::{Root, problem_words};
use crate::chats::Conv;
use crate::icons::{CHECK, icon};
use crate::jvm;
use crate::link::Problem;
use crate::needs::face;
use crate::style::{self, BAD, CARD, DIM, FIELD_EDGE, MUTED, OK, ORANGE, TEXT, color};

/// Presses on proposal cards: the one under way, the last that failed, and cards set aside.
#[derive(Default)]
pub struct Propose {
    /// The press under way: the answer's time (Make, Start both) or a task id (Start).
    pub pressing: Option<String>,
    /// The press that failed, and why.
    pub error: Option<(String, String)>,
    /// Cards put away with Not now, kept between launches.
    pub aside: Option<HashSet<String>>,
}

const ASIDE: &str = "aside";

impl Root {
    fn aside_key(&self, bot: &str, at: &str) -> Option<String> {
        let picked = self.company.as_ref()?;
        Some(format!("{}/{}/@{bot}/{at}", picked.computer, picked.company))
    }

    fn aside(&mut self) -> &mut HashSet<String> {
        self.propose.aside.get_or_insert_with(|| jvm::keep_read(ASIDE).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
    }

    fn set_aside(&mut self, key: String, cx: &mut Context<Self>) {
        self.aside().insert(key);
        if let Ok(text) = serde_json::to_string(&self.aside().clone())
            && let Err(error) = jvm::keep_write(ASIDE, &text)
        {
            log::warn!("aside: {error}");
        }
        cx.notify();
    }

    /// Make or Start: `requests` go one after another, then the conversation reads again.
    fn press(&mut self, key: String, requests: Vec<Request>, cx: &mut Context<Self>) {
        if self.propose.pressing.is_some() {
            return;
        }
        let Some(picked) = self.company.clone() else { return };
        let Some(computer) = self.computers.iter().find(|computer| computer.mac.computer.key == picked.computer) else { return };
        let (mac, name) = (computer.mac.clone(), computer.name().to_string());
        self.propose.pressing = Some(key.clone());
        self.propose.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut failed = Vec::new();
            for request in requests {
                if let Err(problem) = mac.call(request).await.unwrap_or(Err(Problem::Unreachable)) {
                    let words = problem_words(&problem, &name);
                    if !failed.contains(&words) {
                        failed.push(words);
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.propose.pressing = None;
                if !failed.is_empty() {
                    this.propose.error = Some((key, failed.join(" ")));
                }
                this.refresh_dm(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The card for answer `at` in the DM with bot `bot`, or None once set aside.
    pub fn proposal_card(&mut self, bot: &str, at: &str, proposal: &ProposalView, cx: &mut Context<Self>) -> Option<AnyElement> {
        let company = self.company.as_ref()?.company.clone();
        let aside_key = self.aside_key(bot, at)?;
        if !proposal.made && self.aside().contains(&aside_key) {
            return None;
        }
        let pressing = self.propose.pressing.clone();
        let error = self.propose.error.as_ref().filter(|(key, _)| key == at || proposal.tasks.iter().any(|task| task.id.as_deref() == Some(key.as_str()))).map(|(_, why)| why.clone());
        let n = proposal.tasks.len();
        let all_todo = proposal.tasks.iter().all(|task| task.line == "In To do");

        // The head: "Suggested tasks · 2", or "✓ 2 tasks made · To do".
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(14.))
            .py(px(12.))
            .border_b_1()
            .border_color(color(FIELD_EDGE))
            .text_size(px(15.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(TEXT))
            .when(proposal.made, |s| s.child(icon(CHECK).size(px(15.)).text_color(color(OK))))
            .child(if proposal.made { format!("{n} {} made", if n == 1 { "task" } else { "tasks" }) } else { "Suggested tasks".to_string() })
            .child(div().ml_auto().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(color(DIM)).child(if proposal.made {
                if all_todo { "To do".to_string() } else { String::new() }
            } else {
                n.to_string()
            }));
        let mut card = div().flex().flex_col().mt(px(4.)).border_1().border_color(color(FIELD_EDGE)).rounded(px(16.)).bg(color(CARD)).overflow_hidden().child(head);

        for task in &proposal.tasks {
            let who = if proposal.made && !task.line.is_empty() { format!("{} · {}", task.assignee_name, lower_first(&task.line)) } else { task.assignee_name.clone() };
            let starting = task.id.is_some() && pressing.as_deref() == task.id.as_deref();
            let start = (task.can_start && !hidden(task)).then(|| {
                let id = task.id.clone().unwrap_or_default();
                let (company, bot) = (company.clone(), bot.to_string());
                style::small(gpui::SharedString::from(format!("start-{id}")), if starting { "Starting" } else { "Start" }, false)
                    .disabled(pressing.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| this.press(id.clone(), vec![Request::StartTask { company: company.clone(), bot: bot.clone(), task: id.clone() }], cx)))
            });
            card = card.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(color(FIELD_EDGE))
                    .child(div().mt(px(2.)).min_w(px(50.)).text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(color(DIM)).child(task.id.clone().unwrap_or_else(|| "New".into())))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(div().text_size(px(16.)).line_height(px(21.)).font_weight(FontWeight::MEDIUM).text_color(color(TEXT)).child(loomfox_link::visible::shown(&task.title)))
                            .child(div().flex().items_center().gap(px(6.)).text_size(px(14.)).text_color(color(MUTED)).child(face(&task.assignee_name, 18.)).child(who)),
                    )
                    .children(start),
            );
        }

        // A task whose words could hide what the bot is told is made and started on the computer.
        let any_hidden = proposal.tasks.iter().any(hidden);
        if any_hidden {
            card = card.child(
                div()
                    .px(px(14.))
                    .py(px(12.))
                    .text_size(px(14.))
                    .line_height(px(19.))
                    .text_color(color(ORANGE))
                    .child("A task here has characters that don’t show as themselves, drawn as their codes. Make and start it on your computer."),
            );
        } else if !proposal.made && error.is_none() && proposal.error.is_none() {
            let making = pressing.as_deref() == Some(at);
            let label = if making { "Making".to_string() } else if n == 1 { "Make the task".to_string() } else { format!("Make {n} tasks") };
            let (make_company, make_bot, turn) = (company.clone(), bot.to_string(), at.to_string());
            card = card
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .px(px(14.))
                        .pt(px(12.))
                        .child(style::small(gpui::SharedString::from(format!("make-{at}")), label, true).disabled(pressing.is_some()).on_click(cx.listener(move |this, _, _, cx| {
                            this.press(turn.clone(), vec![Request::MakeTasks { company: make_company.clone(), bot: make_bot.clone(), turn: turn.clone() }], cx)
                        })))
                        // Edit: tell the bot what to change, in the conversation.
                        .child(style::small(gpui::SharedString::from(format!("edit-{at}")), "Edit", false).on_click(cx.listener(|this, _, window, cx| this.edit_proposal(window, cx))))
                        .child(style::small(gpui::SharedString::from(format!("aside-{at}")), "Not now", false).on_click(cx.listener(move |this, _, _, cx| this.set_aside(aside_key.clone(), cx)))),
                )
                .child(div().px(px(14.)).pt(px(10.)).pb(px(12.)).text_size(px(13.5)).line_height(px(18.)).text_color(color(DIM)).child("Making them only adds them to To do. Nothing starts until you press Start."));
        } else if proposal.made {
            let startable: Vec<String> = proposal.tasks.iter().filter(|task| task.can_start && !hidden(task)).filter_map(|task| task.id.clone()).collect();
            if startable.len() > 1 {
                let label = if pressing.as_deref() == Some(at) {
                    "Starting".to_string()
                } else if startable.len() == 2 {
                    "Start both".to_string()
                } else {
                    format!("Start all {}", startable.len())
                };
                let (key, bot) = (at.to_string(), bot.to_string());
                card = card.child(div().flex().px(px(14.)).py(px(12.)).child(style::small(gpui::SharedString::from(format!("start-all-{at}")), label, true).disabled(pressing.is_some()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let requests = startable.iter().map(|id| Request::StartTask { company: company.clone(), bot: bot.clone(), task: id.clone() }).collect();
                        this.press(key.clone(), requests, cx)
                    },
                ))));
            }
        }
        if let Some(why) = error.or(proposal.error.clone()) {
            card = card.child(div().px(px(14.)).pb(px(12.)).pt(px(4.)).text_size(px(14.)).line_height(px(19.)).text_color(color(BAD)).child(why));
        }
        Some(card.into_any_element())
    }

    /// Edit on a proposal: the composer starts the message that asks for a change; tapping it
    /// brings up the keyboard.
    fn edit_proposal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.thread.as_ref() else { return };
        let input = thread.input.clone();
        input.update(cx, |input, cx| input.set_text("About those tasks: ", window, cx));
        cx.notify();
    }

    /// Reads the open DM again after a press.
    fn refresh_dm(&mut self, cx: &mut Context<Self>) {
        if self.thread.as_ref().is_some_and(|thread| matches!(thread.conv, Conv::Dm { .. })) {
            self.refresh_thread(cx);
        }
    }
}

/// Whether a task's words hold anything that doesn't print as itself; missing reads as hidden.
fn hidden(task: &ProposedTask) -> bool {
    task.hidden || loomfox_link::visible::hides_anything(&task.title)
}

/// "In To do" → "in To do".
fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}
