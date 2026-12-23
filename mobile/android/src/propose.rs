//! The card under a bot's DM answer that proposes tasks (boards v1-chats-5-propose and
//! v1-chats-6-made): Make N tasks, Edit, Not now; once made, Start on each and Start both.
//! Making only adds them to To do; nothing starts until Start. The same rules as the iPhone:
//! titles and briefs draw hidden characters as their codes, and a card with any hidden one
//! offers no Make or Start, only a line saying to do it on the computer.
//!
//! Make and Start send back what the card showed, which the computer checks (revision 4); a
//! computer that can't check is offered neither. As on Needs you cards, a press is ignored until
//! the card has stayed put for a moment, and a card stays pressed until the conversation has
//! been read again.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use gpui::{AnyElement, Context, FontWeight, Window, div, prelude::*, px};
use loomfox_link::proto::Request;
use loomfox_link::view::{ProposalView, ProposedTask, ShownTask, TurnView};

use crate::app::{Root, SETTLE, problem_words};
use crate::chats::{Conv, Line, SHOWN};
use crate::icons::{CHECK, icon};
use crate::jvm;
use crate::link::Problem;
use crate::needs::face;
use crate::style::{self, BAD, CARD, DIM, FIELD_EDGE, MUTED, OK, ORANGE, SOFT, TEXT, color};
use crate::view;

/// The revision whose computer checks what Make and Start were shown.
const CHECKS_SHOWN: u32 = 4;

/// Presses on proposal cards: the one under way, the last that failed, and cards set aside.
#[derive(Default)]
pub struct Propose {
    /// The press under way: the card's key (Make, Start both) or a task id (Start). Kept until
    /// the conversation has been read again after it.
    pub pressing: Option<String>,
    /// The press that failed, and why.
    pub error: Option<(String, String)>,
    /// Cards put away with Not now, kept between launches.
    pub aside: Option<HashSet<String>>,
    /// Each card on screen, the fingerprint of what it drew, and since when it has been so.
    pub placed: HashMap<String, (String, Instant)>,
}

/// A card's key: the bot, its answer's place in the conversation, and its time.
pub fn card_key(bot: &str, ix: usize, at: &str) -> String {
    format!("{bot}#{ix}@{at}")
}

const ASIDE: &str = "aside";

impl Root {
    /// Where Not now on a card is kept: its answer's time and what it proposed, so another
    /// answer with the same time isn't put away with it.
    fn aside_key(&self, bot: &str, at: &str, proposal: &ProposalView) -> Option<String> {
        let picked = self.company.as_ref()?;
        let titles: Vec<&str> = proposal.tasks.iter().map(|task| task.title.as_str()).collect();
        Some(format!("{}/{}/@{bot}/{at}/{}", picked.computer, picked.company, titles.join("\u{1f}")))
    }

    /// Whether card `key` has stayed as it is long enough to take a press.
    fn card_settled(&self, key: &str) -> bool {
        self.propose.placed.get(key).is_some_and(|(_, since)| since.elapsed() >= SETTLE)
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

    /// Make or Start on card `card`: `requests` go one after another, then the conversation
    /// reads again; only then can the card be pressed again.
    fn press(&mut self, card: &str, key: String, requests: Vec<Request>, cx: &mut Context<Self>) {
        if self.propose.pressing.is_some() || !self.card_settled(card) {
            return;
        }
        let Some(Conv::Dm { id: bot, .. }) = self.thread.as_ref().map(|thread| thread.conv.clone()) else { return };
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
            let turns = mac.call(Request::Dm { company: picked.company.clone(), bot: bot.clone(), limit: SHOWN }).await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Ok(value)) = turns
                    && let Some(thread) = this.thread.as_mut().filter(|thread| matches!(&thread.conv, Conv::Dm { id, .. } if *id == bot))
                    && this.company.as_ref() == Some(&picked)
                {
                    thread.lines = view::list::<TurnView>(value).into_iter().map(Line::from).collect();
                }
                this.propose.pressing = None;
                if !failed.is_empty() {
                    this.propose.error = Some((key, failed.join(" ")));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The card for answer `at`, line `ix` of the DM with bot `bot`, or None once set aside.
    pub fn proposal_card(&mut self, bot: &str, ix: usize, at: &str, proposal: &ProposalView, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picked = self.company.clone()?;
        let company = picked.company.clone();
        let aside_key = self.aside_key(bot, at, proposal)?;
        if !proposal.made && self.aside().contains(&aside_key) {
            return None;
        }
        let card_id = card_key(bot, ix, at);
        // Appeared, moved, or drew anything different: presses wait from now.
        let drawn = proposal.drawn();
        if self.propose.placed.get(&card_id).map(|(was, _)| was) != Some(&drawn) {
            self.propose.placed.insert(card_id.clone(), (drawn, Instant::now()));
        }
        // Only a computer that checks what was shown is offered Make and Start.
        let revision = self.computers.iter().find(|computer| computer.mac.computer.key == picked.computer).and_then(|computer| computer.revision);
        let checks = revision.is_some_and(|revision| revision >= CHECKS_SHOWN);
        let on = self.computers.iter().find(|computer| computer.mac.computer.key == picked.computer).map(|computer| computer.name().to_string()).unwrap_or_default();
        let pressing = self.propose.pressing.clone();
        let error = self.propose.error.as_ref().filter(|(key, _)| *key == card_id || proposal.tasks.iter().any(|task| task.id.as_deref() == Some(key.as_str()))).map(|(_, why)| why.clone());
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
            let start = (checks && task.can_start && !hidden(task)).then(|| {
                let id = task.id.clone().unwrap_or_default();
                let (company, bot, card) = (company.clone(), bot.to_string(), card_id.clone());
                let request = Request::StartTask { company, bot, task: id.clone(), shown: ShownTask::from(task) };
                style::small(gpui::SharedString::from(format!("start-{id}")), if starting { "Starting" } else { "Start" }, false)
                    .disabled(pressing.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| this.press(&card, id.clone(), vec![request.clone()], cx)))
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
                    .child({
                        let waits = (!task.waits_for.is_empty()).then(|| format!("Waits for: {}", loomfox_link::visible::shown(&task.waits_for.join(", "))));
                        crate::probe::say_with(|| loomfox_link::visible::shown(&task.title));
                        crate::probe::say_with(|| loomfox_link::visible::shown(&task.brief));
                        waits.iter().for_each(crate::probe::say);
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(div().text_size(px(16.)).line_height(px(21.)).font_weight(FontWeight::MEDIUM).text_color(color(TEXT)).child(loomfox_link::visible::shown(&task.title)))
                            // What the bot is told, whole: Make and Start send exactly this back.
                            .when(!task.brief.trim().is_empty(), |s| s.child(div().text_size(px(14.)).line_height(px(19.)).text_color(color(SOFT)).child(loomfox_link::visible::shown(&task.brief))))
                            .children(waits.map(|waits| div().text_size(px(14.)).line_height(px(19.)).text_color(color(SOFT)).child(waits)))
                            .child(div().flex().items_center().gap(px(6.)).text_size(px(14.)).text_color(color(MUTED)).child(face(&task.assignee_name, 18.)).child(who))
                    })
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
        } else if !checks && !proposal.made && proposal.error.is_none() {
            card = card.child(div().px(px(14.)).py(px(12.)).text_size(px(14.)).line_height(px(19.)).text_color(color(DIM)).child(format!("Update Loomfox on {on} to make these from your phone.")));
        } else if !proposal.made && error.is_none() && proposal.error.is_none() {
            let making = pressing.as_deref() == Some(card_id.as_str());
            let label = if making { "Making".to_string() } else if n == 1 { "Make the task".to_string() } else { format!("Make {n} tasks") };
            let shown: Vec<ShownTask> = proposal.tasks.iter().map(ShownTask::from).collect();
            let make = Request::MakeTasks { company: company.clone(), bot: bot.to_string(), turn: at.to_string(), shown };
            let card_key = card_id.clone();
            card = card
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .px(px(14.))
                        .pt(px(12.))
                        .child(style::small(gpui::SharedString::from(format!("make-{card_id}")), label, true).disabled(pressing.is_some()).on_click(cx.listener(move |this, _, _, cx| {
                            this.press(&card_key, card_key.clone(), vec![make.clone()], cx)
                        })))
                        // Edit: tell the bot what to change, in the conversation.
                        .child(style::small(gpui::SharedString::from(format!("edit-{card_id}")), "Edit", false).on_click(cx.listener(|this, _, window, cx| this.edit_proposal(window, cx))))
                        .child(style::small(gpui::SharedString::from(format!("aside-{card_id}")), "Not now", false).on_click(cx.listener(move |this, _, _, cx| this.set_aside(aside_key.clone(), cx)))),
                )
                .child(div().px(px(14.)).pt(px(10.)).pb(px(12.)).text_size(px(13.5)).line_height(px(18.)).text_color(color(DIM)).child("Making them only adds them to To do. Nothing starts until you press Start."));
        } else if proposal.made && checks {
            let startable: Vec<&ProposedTask> = proposal.tasks.iter().filter(|task| task.can_start && !hidden(task) && task.id.is_some()).collect();
            if startable.len() > 1 {
                let label = if pressing.as_deref() == Some(card_id.as_str()) {
                    "Starting".to_string()
                } else if startable.len() == 2 {
                    "Start both".to_string()
                } else {
                    format!("Start all {}", startable.len())
                };
                let requests: Vec<Request> = startable
                    .iter()
                    .map(|task| Request::StartTask { company: company.clone(), bot: bot.to_string(), task: task.id.clone().unwrap_or_default(), shown: ShownTask::from(*task) })
                    .collect();
                let key = card_id.clone();
                card = card.child(div().flex().px(px(14.)).py(px(12.)).child(style::small(gpui::SharedString::from(format!("start-all-{card_id}")), label, true).disabled(pressing.is_some()).on_click(cx.listener(
                    move |this, _, _, cx| this.press(&key, key.clone(), requests.clone(), cx),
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

}

/// Whether a task's words hold anything that doesn't print as itself; missing reads as hidden.
fn hidden(task: &ProposedTask) -> bool {
    task.hidden || loomfox_link::visible::hides_anything(&task.title) || loomfox_link::visible::hides_anything(&task.brief) || task.waits_for.iter().any(|each| loomfox_link::visible::hides_anything(each))
}

/// "In To do" → "in To do".
fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}
