//! A task's thread, as the AI Elements boards draw it: your messages as bubbles at the end of the
//! column with where each stands under it, and each bot turn as a Message (portrait, name, role,
//! when) over its trace: Received, what it thought, ran, read and changed (grouped under its
//! plan's steps), a folder it asked for (a card while it waits, a row once you decided), a change
//! to the task's details as a diff, then its answer and the actions under it. Earlier turns fold
//! to "Ran 6 steps · 3m 40s"; the turn running ends in its working row with Stop.
//!
//! Turns come from the task's runs' transcripts ([`loomfox_core::run_trace`]); answers are the
//! bot's messages in the task's chat, each in the turn it came after.

use std::collections::HashMap;

use gpui::{AnyElement, ClipboardItem, Context, FontWeight, InteractiveElement, SharedString, div, prelude::*, px};

use loomfox_core::activity::{self, verb};
use loomfox_core::approval::{Approval, Kind, Status};
use loomfox_core::fox::GOD;
use loomfox_core::mail::Mail;
use loomfox_core::run_trace::{Item, PlanState, State, Trace};
use loomfox_core::task::Message;

use super::changes::newest_edit;
use super::model::{self, AccessShown, Action, Row};
use super::trace::{self as ai, dim, words};
use crate::data::{CompanyView, DispatchView, Turn};
use crate::shell::Shell;
use crate::shell::atoms::arrive;
use crate::shell::molecules::foxes::{LinkLook, fox_avatar};
use crate::shell::organisms::run_trace::{trace_of, turn_of};
use crate::shell::pages::approval_detail::clock;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::task_page::{Delivery, TaskPageData, delivery};
use crate::tokens::brand;
use crate::tokens::icons::{
    CHECK, CIRCLE_CHECK, CIRCLE_DASHED, CIRCLE_DOT, CIRCLE_X, CLOCK, COPY, FILE_TEXT, GIT_COMMIT_VERTICAL, INBOX, LIST, LOCK, PENCIL, REFRESH_CCW, THUMBS_DOWN,
    THUMBS_DOWN_FILLED, THUMBS_UP, THUMBS_UP_FILLED, icon,
};
use crate::tokens::theme::Theme;

/// One bot turn: run `run`'s turn `turn`, begun at `start` by `fox`.
struct BotTurn {
    run: usize,
    turn: usize,
    start: u64,
    fox: String,
    /// The bot's messages in the chat that answer it.
    answers: Vec<usize>,
    /// Detail changes made during it (activity indexes).
    edits: Vec<usize>,
    /// Folder asks shown in it (approval indexes).
    asks: Vec<usize>,
}

/// What the thread shows, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    /// Your message: its index in the chat.
    Yours(usize),
    Turn(usize),
    /// A bot's message in no turn Loomfox can read.
    Said(usize),
    /// A detail change made in no bot turn.
    Edit(usize),
    /// A folder ask in no bot turn.
    Ask(usize),
    /// A bot's mail to you about the task: its index in the page's mail.
    Mail(usize),
}

/// The thread's entries for the task's mail, each at the time it was sent (one whose time can't
/// be read goes last).
fn mail_entries(mail: &[Mail]) -> impl Iterator<Item = (u64, Entry)> + '_ {
    mail.iter().enumerate().map(|(ix, mail)| (loomfox_core::time::parse_rfc3339(&mail.at).unwrap_or(u64::MAX), Entry::Mail(ix)))
}

/// Puts the thread in time order: your message before the turn it began at the same second, and
/// mail after what came at its second, so a bot's mail lands under the turn it came from.
fn in_order(entries: &mut [(u64, Entry)]) {
    entries.sort_by_key(|(when, entry)| {
        let rank = match entry {
            Entry::Yours(_) => 0,
            Entry::Mail(_) => 2,
            _ => 1,
        };
        (*when, rank)
    });
}

/// The newest rating of the answer at `answer` among task `task`'s `rated` lines.
fn rated(events: &[activity::Event], task: &str, answer: &str) -> Option<bool> {
    model::rating(events.iter().filter(|event| event.task.as_deref() == Some(task)), answer)
}

/// Where checkpoint rows are and what they read: the restore lines (`events`, oldest first),
/// the task they are about (None in a channel), the title a line keeps and the folder's name
/// in the confirm card ("OPN-1's folder").
pub(in crate::shell) struct RestoreAt {
    pub events: Vec<activity::Event>,
    pub task: Option<String>,
    pub title: String,
    pub folder: String,
}

/// The restore lines outside any task (a channel's checkpoints), oldest first.
pub(in crate::shell) fn channel_restores(company: &std::path::Path) -> Vec<activity::Event> {
    let mut events: Vec<activity::Event> = activity::recent(company, usize::MAX)
        .into_iter()
        .filter(|event| event.task.is_none() && (event.verb == verb::RESTORED || event.verb == verb::UNRESTORED))
        .collect();
    events.reverse();
    events
}

/// The bot whose agent works in `worktree` now, by name: any live session or dispatch run of
/// the company there, whatever its task (a folder project's runs all share one folder).
pub(in crate::shell) fn live_in(company: &CompanyView, worktree: &std::path::Path) -> Option<String> {
    let fox = company
        .home
        .runs
        .iter()
        .find(|run| run.reachable && run.worktree.as_deref() == Some(worktree))
        .map(|run| run.fox.clone())
        .or_else(|| {
            company.home.dispatches.iter().find(|run| run.live && run.session.as_ref().and_then(|session| session.worktree.as_deref()) == Some(worktree)).map(|run| run.worker.clone())
        })?;
    let fox = fox.unwrap_or_default();
    Some(company.profile(&fox).map(|profile| profile.name.clone()).unwrap_or(if fox.is_empty() { t!("tchat.a_bot").into_owned() } else { fox }))
}

/// Now as `yyyymmdd-hhmmss` (UTC), for the branches Restore and Undo save to.
fn restore_stamp() -> String {
    let digits: String = loomfox_core::time::now().chars().filter(char::is_ascii_digit).take(14).collect();
    let (day, time) = digits.split_at(8.min(digits.len()));
    format!("{day}-{time}")
}

/// Whether your message at `ts` was sent again with Retry (a `retried` line names it).
fn retried(events: &[activity::Event], task: &str, ts: &str) -> bool {
    events.iter().any(|event| event.verb == verb::RETRIED && event.task.as_deref() == Some(task) && event.detail.as_deref() == Some(ts))
}

impl Shell {
    /// Run `ix` of the page's task as the channels' traces read runs.
    fn task_run_view(&self, company: &CompanyView, data: &TaskPageData, ix: usize) -> DispatchView {
        let session = &data.runs[ix].session;
        let open = company.home.sessions.iter().find(|open| open.session.file == session.file);
        DispatchView {
            n: ix as u32,
            worker: session.fox.clone(),
            by: None,
            task: Some(data.task.key.clone()),
            project: data.project_id.clone(),
            channel: None,
            started: session.started,
            ended: session.exited.then_some(session.last),
            // Its own program, read fresh: never whether it heads its task's list of runs (one
            // per task, while the task is to do or doing), which a second run on the task, or a
            // task in review, would leave out while its program still works.
            live: crate::data::program_may_run(open.map_or(session, |open| &open.session)),
            session: Some(session.clone()),
            state: open.map(|open| open.state.clone()),
            open_jobs: Vec::new(),
        }
    }

    /// How many steps the task's runs' traces hold: the page's scroll follows those as they come
    /// in, as it does messages.
    pub(in crate::shell) fn task_steps(&self, company: &CompanyView, data: &TaskPageData) -> usize {
        (0..data.runs.len()).map(|ix| trace_of(&self.task_run_view(company, data, ix))).map(|trace| trace.items.len() + trace.turns.len()).sum()
    }

    /// The page's thread: every message and turn, and the bots' mail to you about the task
    /// (`mail`), oldest first, the newest at the bottom.
    pub(in crate::shell) fn task_thread(&self, company: &CompanyView, data: &TaskPageData, mail: &[Mail], now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let task = &data.task;
        let id = task.id.clone().unwrap_or_else(|| task.key.clone());
        let at = |ts: &str| loomfox_core::time::parse_rfc3339(ts).unwrap_or(0);
        let views: Vec<DispatchView> = (0..data.runs.len()).map(|ix| self.task_run_view(company, data, ix)).collect();
        let traces: Vec<Trace> = views.iter().map(trace_of).collect();

        let mut turns: Vec<BotTurn> = Vec::new();
        for (run, trace) in traces.iter().enumerate() {
            let Some(fox) = data.runs[run].session.fox.clone() else { continue };
            for (turn, start) in trace.turns.iter().enumerate() {
                turns.push(BotTurn { run, turn, start: *start, fox: fox.clone(), answers: Vec::new(), edits: Vec::new(), asks: Vec::new() });
            }
        }
        turns.sort_by_key(|turn| turn.start);
        // Each bot's turns' starts, for the turn something came after.
        let mut starts: HashMap<String, Vec<(u64, usize)>> = HashMap::new();
        for (k, turn) in turns.iter().enumerate() {
            starts.entry(turn.fox.clone()).or_default().push((turn.start, k));
        }
        let turn_of = |fox: &str, when: u64| -> Option<usize> {
            let list = starts.get(fox)?;
            let times: Vec<u64> = list.iter().map(|(start, _)| *start).collect();
            model::window_of(&times, when).map(|ix| list[ix].1)
        };

        let mut entries: Vec<(u64, Entry)> = Vec::new();
        for (ix, message) in data.chat.iter().enumerate() {
            let when = at(&message.ts);
            if message.by == GOD {
                entries.push((when, Entry::Yours(ix)));
            } else if let Some(k) = turn_of(&message.by, when) {
                turns[k].answers.push(ix);
            } else {
                entries.push((when, Entry::Said(ix)));
            }
        }
        for (ix, event) in data.events.iter().enumerate() {
            if event.verb != verb::EDITED || event.task.as_deref() != Some(id.as_str()) {
                continue;
            }
            let when = at(&event.ts);
            match turn_of(&event.by, when) {
                Some(k) => turns[k].edits.push(ix),
                None => entries.push((when, Entry::Edit(ix))),
            }
        }
        let asks: Vec<&Approval> = company
            .home
            .approvals
            .iter()
            .filter(|ask| {
                // A command request shows under its turn's steps, as in every chat ([`Self::turn_view`]).
                ask.kind == Kind::Access
                    && !loomfox_core::approval::command::is_command(ask)
                    && ask.access.as_ref().is_some_and(|access| {
                        access.project.as_deref() == Some(data.project_id.as_str()) && access.task.as_deref() == Some(task.key.as_str())
                    })
            })
            .collect();
        for (ix, ask) in asks.iter().enumerate() {
            let Some(access) = &ask.access else { continue };
            let asked = at(&ask.created);
            // A decided one shows in the turn it let start; one waiting in the turn it came in.
            let placed = match ask.status {
                // A waiting one sits in a turn only while that turn is live (a session stopped at
                // the prompt); a run held before it started has no turn, so it stands alone.
                Status::Pending | Status::Snoozed => turn_of(&access.fox, asked).filter(|k| {
                    let turn = &turns[*k];
                    turn.turn + 1 == traces[turn.run].turns.len() && matches!(crate::shell::organisms::run_trace::turn_of(&views[turn.run]), Turn::Working { .. } | Turn::Asking)
                }),
                _ => starts
                    .get(&access.fox)
                    .and_then(|list| list.iter().find(|(start, _)| *start >= asked).map(|(_, k)| *k))
                    .or_else(|| turn_of(&access.fox, asked)),
            };
            match placed {
                Some(k) => turns[k].asks.push(ix),
                None => entries.push((asked, Entry::Ask(ix))),
            }
        }
        for (k, turn) in turns.iter().enumerate() {
            entries.push((turn.start, Entry::Turn(k)));
        }
        entries.extend(mail_entries(mail));
        in_order(&mut entries);

        // The newest turn shows its steps, unless you wrote after it: then it folds like the rest.
        let latest_turn = entries.iter().rev().take_while(|(_, entry)| !matches!(entry, Entry::Yours(_))).find_map(|(_, entry)| match entry {
            Entry::Turn(k) => Some(*k),
            _ => None,
        });
        let last_bot = entries.iter().rposition(|(_, entry)| matches!(entry, Entry::Turn(_) | Entry::Said(_) | Entry::Ask(_)));
        let mut shown: Vec<AnyElement> = Vec::new();
        // Where each message sits in `shown`, for its arrival: yours at once, a bot's rising in.
        let mut posted: Vec<(usize, String, arrive::Entry)> = Vec::new();
        for (n, (_, entry)) in entries.iter().enumerate() {
            let arrival = match entry {
                Entry::Yours(ix) => Some((format!("y{}", data.chat[*ix].ts), arrive::Entry::Quick)),
                Entry::Turn(k) => Some((format!("t{}-{}", turns[*k].start, turns[*k].fox), arrive::Entry::Rise)),
                Entry::Said(ix) => Some((format!("s{}", data.chat[*ix].ts), arrive::Entry::Rise)),
                Entry::Ask(ix) => Some((format!("a{}", asks[*ix].n), arrive::Entry::Rise)),
                Entry::Edit(_) | Entry::Mail(_) => None,
            };
            if let Some((key, arrival)) = arrival {
                posted.push((shown.len(), key, arrival));
            }
            let element = match entry {
                Entry::Yours(ix) => {
                    let message = &data.chat[*ix];
                    let mut line = self.your_line(company, data, &turns, &traces, &views, *ix, now, theme, cx);
                    if retried(&data.events, &id, &message.ts) {
                        let dim_text: gpui::Hsla = gpui::rgb(0xAAA9AD).into();
                        let mark = icon(REFRESH_CCW).size(px(12.0)).text_color(dim_text).into_any_element();
                        let said = ai::delivery_line(mark, t!("tchat.retried").into_owned(), dim_text);
                        line = Some(div().flex().items_center().gap(px(10.0)).child(said).children(line).into_any_element());
                    }
                    let body = self.message_body(company, data, *ix, theme, cx);
                    probed(format!("tp-you-{ix}"), ai::bubble(body, line))
                },
                Entry::Turn(k) => {
                    let turn = &turns[*k];
                    self.turn_view(company, data, turn, &traces[turn.run], &views[turn.run], &asks, Some(*k) == latest_turn, last_bot == Some(n), now, theme, cx)
                },
                Entry::Said(ix) => {
                    let message = &data.chat[*ix];
                    // The agent its words came from: its newest run on the task that began before them.
                    let said_at = at(&message.ts);
                    let agent = data
                        .runs
                        .iter()
                        .rev()
                        .find(|run| run.session.fox.as_deref() == Some(message.by.as_str()) && run.session.started <= said_at)
                        .map(|run| run.session.agent.as_str());
                    let head = self.turn_head(company, &message.by, agent, said_at, &format!("tp-said-{ix}"), now, cx);
                    let body = ai::answer(self.message_body(company, data, *ix, theme, cx));
                    let actions = self.turn_actions(company, data, &format!("tp-said-{ix}"), &message.by, None, &[message], None, last_bot == Some(n), None, theme, cx);
                    self.bot_message(&format!("tp-said-{ix}"), head, vec![body, actions])
                },
                Entry::Edit(ix) => {
                    let event = &data.events[*ix];
                    self.edit_row(company, data, event, &format!("tp-edit-{ix}"), now, cx)
                },
                Entry::Ask(ix) => {
                    let ask = asks[*ix];
                    let fox = ask.access.as_ref().map(|access| access.fox.clone()).unwrap_or_default();
                    let head = self.turn_head(company, &fox, None, at(&ask.created), &format!("tp-ask-{ix}"), now, cx);
                    let rows = self.ask_rows(company, ask, &format!("tp-ask-{ix}"), now, theme, cx);
                    self.bot_message(&format!("tp-ask-{ix}"), head, rows)
                },
                Entry::Mail(ix) => self.task_mail_row(company, &mail[*ix], *ix, theme, cx),
            };
            shown.push(element);
        }
        arrive::play_in(&format!("tp-thread-{}-{}-{}", company.path.display(), data.project_id, task.key), &mut shown, &posted, false, cx);
        // Your messages on their way: dimmed under the rest until the chat holds them.
        for (k, pending) in self.tp.pending.iter().filter(|pending| pending.company == company.path && pending.project == data.project_id && pending.task == task.key).enumerate() {
            shown.push(self.pending_reply(company, pending, k, theme, cx));
        }
        if shown.is_empty() {
            let who = task.fox.as_deref().and_then(|fox| company.profile(fox)).map(|fox| fox.name.clone());
            let line = match who {
                Some(name) => t!("tchat.empty_bot", name = name).into_owned(),
                None => t!("tchat.empty").into_owned(),
            };
            return div().text_sm().text_color(dim()).child(line).into_any_element();
        }
        div().w_full().flex().flex_col().gap(px(24.0)).children(shown).into_any_element()
    }

    /// One of your messages on its way: its words dimmed, "Sending…" under it, or why it
    /// wasn't sent and Retry.
    fn pending_reply(&self, company: &CompanyView, pending: &crate::shell::pages::task_page::PendingReply, k: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::shell::pages::task_page::PendingState;
        let place = if k == 0 { "tp-pending".to_string() } else { format!("tp-pending-{k}") };
        let body = div().opacity(0.55).child(self.chat_text(&format!("{place}-text"), &pending.text, Some(company), theme, cx)).into_any_element();
        let line = match &pending.state {
            PendingState::Failed(why) => {
                let id = pending.id;
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_1()
                    .text_size(px(12.0))
                    .text_color(crate::shell::atoms::glyphs::Glyph::Failed.color(theme))
                    .child(t!("tchat.not_sent", why = why).into_owned())
                    .child(probed(
                        format!("{place}-retry"),
                        div()
                            .id(SharedString::from(format!("{place}-retry")))
                            .cursor_pointer()
                            .text_color(crate::tokens::brand::apricot())
                            .hover(|this| this.underline())
                            .child(t!("ch.retry").into_owned())
                            .on_click(cx.listener(move |this, _, _, cx| this.retry_pending_reply(id, cx))),
                    ))
                    .into_any_element()
            },
            _ => {
                let mark = crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Working, 12.0, format!("{place}-spin"), theme, cx);
                ai::delivery_line(mark, t!("ch.sending").into_owned(), dim())
            },
        };
        probed(place, ai::bubble(body, Some(line)))
    }

    /// A bot message: its head, then what it holds indented to its name. It is the hover group
    /// that shows an earlier answer's actions row.
    pub(in crate::shell) fn bot_message(&self, key: &str, head: AnyElement, body: Vec<AnyElement>) -> AnyElement {
        crate::shell::pages::onboarding::probed_shrink(
            key.to_string(),
            div()
                .id(SharedString::from(format!("{key}-msg")))
                .group(SharedString::from(format!("{key}-msg")))
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(head)
                // Shrinkable: a long answer wraps inside the column, never past it.
                .child(div().w_full().min_w_0().pl(px(32.0)).flex().flex_col().gap(px(12.0)).children(body)),
        )
    }

    /// Chat message `ix`'s words, then the files you attached that it names (pictures as
    /// pictures), from the task's files folder.
    fn message_body(&self, company: &CompanyView, data: &TaskPageData, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let message = &data.chat[ix];
        let text = self.chat_text(&format!("tp-msg-{ix}"), &message.text, Some(company), theme, cx);
        let dir = company
            .projects
            .iter()
            .find(|project| project.id == data.project_id)
            .map(|project| loomfox_core::task::files_dir(&loomfox_core::Project::open(project.path.clone()), &data.task));
        let named: Vec<std::path::PathBuf> = dir
            .iter()
            .flat_map(|dir| crate::shell::molecules::attachments::file_words(&message.text).into_iter().map(|word| dir.join(word)))
            .filter(|path| path.is_file())
            .collect();
        if named.is_empty() {
            return text;
        }
        div().flex().flex_col().child(text).child(self.message_files(ix, &named, theme, cx)).into_any_element()
    }

    /// A turn's head: the bot's portrait and name (each opens its page), its role, the agent it
    /// ran on (its mark and name) when known, the time.
    #[allow(clippy::too_many_arguments)]
    fn turn_head(&self, company: &CompanyView, fox: &str, agent: Option<&str>, when: u64, key: &str, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let profile = company.profile(fox);
        // Never the id itself: one no bot has, or a line Loomfox kept no record of, says so.
        let name = profile.map(|fox| fox.name.clone()).unwrap_or_else(|| loomfox_core::fox::shown_name(&company.path, fox));
        let face = self.bot_link(format!("{key}-face"), fox, LinkLook::Face, fox_avatar(&name, profile.and_then(|fox| fox.portrait.as_ref()), 24.0), cx);
        let name = self.bot_link(format!("{key}-name"), fox, LinkLook::Name, name, cx);
        let agent = agent.filter(|agent| !agent.is_empty());
        let role = profile.and_then(|fox| fox.role.clone());
        let by = agent.map(|agent| {
            let label = self.agent_label(agent);
            (crate::shell::atoms::logos::agent_glyph(agent, &label, 13.0), label)
        });
        ai::message_head_by(face, name, role, by, (when > 0).then(|| clock(when, now)))
    }

    /// One bot turn: its head and trace, folded to its summary when it is an earlier one, then
    /// its answer and the working row or the actions.
    #[allow(clippy::too_many_arguments)]
    fn turn_view(
        &self,
        company: &CompanyView,
        data: &TaskPageData,
        turn: &BotTurn,
        trace: &Trace,
        view: &DispatchView,
        asks: &[&Approval],
        latest: bool,
        last_bot: bool,
        now: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("tp-t{}-{}", turn.run, turn.turn);
        let items: Vec<&Item> = trace.turn_items(turn.turn).map(|(_, item, _)| item).collect();
        let last_of_run = turn.turn + 1 == trace.turns.len();
        let running = last_of_run && matches!(turn_of(view), Turn::Working { .. });
        let answers: Vec<&Message> = turn.answers.iter().map(|ix| &data.chat[*ix]).collect();
        let answered_at = answers.first().and_then(|message| loomfox_core::time::parse_rfc3339(&message.ts));
        // An answered turn is done even when a step in it failed; its run's end (failed, cut
        // off) tells of its last turn only. What still says running once it's over never will.
        let end = (last_of_run && !view.live).then(|| view.session.as_ref().and_then(|session| model::RunEnd::of(&session.outcome()))).flatten();
        let state = model::turn_state(items.iter().copied(), running, !answers.is_empty(), end);
        let mut body: Vec<AnyElement> = Vec::new();
        // The command it waits to run, once its agent asks.
        let request = self.asked_command(company, view, now).filter(|_| last_of_run);
        let before = request.map(|_| crate::shell::organisms::run_trace::before_asked(trace.clone()));
        let steps_shown = before.as_ref().unwrap_or(trace);
        let rows = |this: &Self, cx: &mut Context<Self>| this.turn_rows(company, data, turn, steps_shown, view, asks, running, &key, now, theme, cx);
        // Its rows sit 28px apart, with no gap; the answer stands off them.
        let mut did: Vec<AnyElement> = Vec::new();
        if running || latest {
            did.extend(rows(self, cx));
        } else {
            let steps = model::steps(items.iter().copied());
            let thought = items.iter().find_map(|item| match item {
                Item::Thinking { secs, .. } => *secs,
                _ => None,
            });
            let (label, took) = model::summary(steps, model::turn_took(trace, turn.turn, answered_at), state, answered_at.is_some(), thought);
            let dim = model::line_dim(model::failed_steps(items.iter().copied()), state, took);
            let open = self.ai_open(&key, false);
            let mark = self.ai_mark(&key, state, CIRCLE_CHECK, theme, cx);
            did.push(self.ai_line(&key, true, open, mark, state, words(label, None, dim), false, cx));
            if open {
                let inner = rows(self, cx);
                did.push(ai::kids(inner));
            }
        }
        if !running {
            // What the turn changed, whether or not its steps are opened.
            let worktree = view.session.as_ref().and_then(|session| session.worktree.clone());
            did.extend(self.changed_rows(&trace.changed(Some(turn.turn)), worktree.as_deref(), false, &key, theme, cx));
        }
        body.push(div().w_full().min_w_0().flex().flex_col().children(did).into_any_element());
        if last_of_run {
            let card = match request {
                Some(item) => Some(self.approval_card(company, item, now, theme, cx)),
                None => self.question_card(company, view, trace, &format!("{key}-ask"), theme, cx),
            };
            body.extend(card.map(|card| probed("tp-asks", card)));
        }
        for ix in &turn.answers {
            body.push(ai::answer(self.message_body(company, data, *ix, theme, cx)));
        }
        if running {
            let step = trace.turn_plan(turn.turn).and_then(|plan| {
                plan.iter().position(|step| step.state == PlanState::InProgress).map(|on| t!("tchat.step_of", n = on + 1, total = plan.len()).into_owned())
            });
            let stop = view.session.as_ref().and_then(|session| company.home.runs.iter().find(|run| run.file == session.file)).cloned().map(|stop| {
                self.co.esc_stops.borrow_mut().push(stop.file.clone());
                crate::shell::molecules::chat::stop_with_esc(probed(
                    "tp-stop",
                    ai::pill("tp-stop".into(), t!("tchat.stop").to_string(), false, true).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stop_run(stop.clone(), cx);
                        cx.notify();
                    })),
                ))
                .into_any_element()
            });
            body.push(self.ai_working(&key, now.saturating_sub(turn.start), step, stop, theme, cx));
        } else if state == State::Failed {
            let text = answers.iter().map(|message| message.text.as_str()).collect::<Vec<_>>().join("\n\n");
            let copied = self.turn_copied(company, turn, trace, view, &text, state);
            let mut buttons = Vec::new();
            if !text.is_empty() {
                buttons.push(self.copy_pill(&format!("{key}-copy"), "Copy", COPY, text, false, cx));
            }
            // Every step of the turn, folded ones too, with the answer and status line.
            let said = copied.said(if copied.all == copied.steps { "steps" } else { "all" });
            buttons.push(self.copy_pill_saying(&format!("{key}-copylog"), "Copy log", FILE_TEXT, copied.all, false, Some(said), cx));
            body.push(div().flex().items_center().gap(px(8.0)).children(buttons).into_any_element());
        } else if !answers.is_empty() {
            let text = answers.iter().map(|message| message.text.as_str()).collect::<Vec<_>>().join("\n\n");
            let copied = self.turn_copied(company, turn, trace, view, &text, state);
            body.push(self.turn_actions(company, data, &key, &turn.fox, view.session.as_ref().map(|session| session.id.clone()), &answers, Some(turn.start), last_bot, Some(copied), theme, cx));
        }
        if !running && let Some(worktree) = view.session.as_ref().and_then(|session| session.worktree.clone()) {
            let id = data.task.id.clone().unwrap_or_else(|| data.task.key.clone());
            let at = RestoreAt { events: data.events.clone(), task: Some(id.clone()), title: data.task.title.clone(), folder: t!("tchat.folder_of", id = id).into_owned() };
            for (sha, subject) in model::checkpoints(items.iter().copied()) {
                body.extend(self.checkpoint_rows(company, &at, &turn.fox, &worktree, &sha, &subject, &format!("{key}-c{sha}"), cx));
            }
        }
        let head = self.turn_head(company, &turn.fox, Some(data.runs[turn.run].session.agent.as_str()), turn.start, &key, now, cx);
        self.bot_message(&key, head, body)
    }

    /// After a Restore or Undo: the company, the task page's lines and a channel's restores again.
    fn after_restore(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
        self.refresh_task_chat(cx);
        if let Some(company) = self.current_company().map(|company| company.path.clone()) {
            self.ch.restores = channel_restores(&company);
        }
    }

    /// A commit the bot made in its folder this turn: "Theo committed Add the failing test ·
    /// a3f9c21" with Restore and Copy sha. Restore asks first, then saves the folder's state (a
    /// branch, and a stash for work not committed) and resets it to the commit; the row then
    /// reads "Restored to a3f9c21" with Undo. Neither happens while a run works there. `at`
    /// says where the row is (a task's thread or a channel) and holds its restore lines.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn checkpoint_rows(
        &self,
        company: &CompanyView,
        at: &RestoreAt,
        fox: &str,
        worktree: &std::path::Path,
        sha: &str,
        subject: &str,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        use loomfox_core::checkpoint::{self, Saved};
        let name = company.fox_name(fox);
        let live = live_in(company, worktree);
        // Restored to this commit, and not taken back nor restored elsewhere since.
        let restores: Vec<(&activity::Event, Saved)> = at
            .events
            .iter()
            .filter(|event| event.task == at.task && (event.verb == verb::RESTORED || event.verb == verb::UNRESTORED))
            .filter_map(|event| Some((event, Saved::parse(event.detail.as_deref()?)?)))
            .collect();
        let restored = restores.last().filter(|(event, saved)| event.verb == verb::RESTORED && saved.sha == sha).map(|(_, saved)| saved.clone());
        let (event_task, title, folder) = (at.task.clone(), at.title.clone(), at.folder.clone());
        let dim_text: gpui::Hsla = gpui::rgb(0xAAA9AD).into();
        let mark = icon(GIT_COMMIT_VERTICAL).size(px(14.0)).text_color(dim_text).into_any_element();
        let line = |said: AnyElement, actions: Vec<AnyElement>| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .min_h(px(24.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(dim_text)
                // The mark stays with its words when the actions wrap under them (a narrow thread).
                .child(div().min_w_0().max_w_full().flex().items_center().gap(px(10.0)).child(mark).child(said))
                .children(actions)
                .child(div().flex_1().min_w(px(12.0)).h(px(1.0)).bg(gpui::rgb(0x232326)))
                .into_any_element()
        };
        let sha_word = |sha: &str| div().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(11.5)).child(sha.to_string()).into_any_element();
        let mut rows = Vec::new();
        let (company_path, path) = (company.path.clone(), worktree.to_path_buf());
        let event_of = move |verb: &str, fox: Option<&str>, detail: String| activity::Event { task: event_task.clone(), title: Some(title.clone()), ..activity::Event::new(verb).fox(fox).detail(detail) };
        if let Some(saved) = restored {
            let said = div().flex().items_center().gap(px(4.0)).child(t!("tchat.restored_to").to_string()).child(sha_word(sha)).into_any_element();
            let (key_undo, live) = (key.to_string(), live.clone());
            let undo = probed(
                format!("{key}-undo"),
                ai::pill(format!("{key}-undo"), t!("common.undo").to_string(), false, true).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let stamp = restore_stamp();
                    match checkpoint::undo(&path, &saved, &stamp, live.as_deref()) {
                        Ok(()) => {
                            this.ch.restore_said.remove(&key_undo);
                            activity::append(&company_path, &event_of(verb::UNRESTORED, None, saved.detail()));
                            this.after_restore(cx);
                        },
                        Err(why) => {
                            this.ch.restore_said.insert(key_undo.clone(), why);
                        },
                    }
                    cx.notify();
                })),
            );
            rows.push(line(said, vec![undo]));
        } else {
            let said = div().flex().items_center().gap(px(4.0)).min_w_0().child(div().min_w_0().truncate().child(t!("tchat.committed", name = name, subject = subject).to_string())).child(div().flex_none().child(sha_word(sha))).into_any_element();
            let ask = format!("{key}-ask");
            let asking = self.ai_open(&ask, false);
            let (busy, key_busy) = (live.clone(), key.to_string());
            let restore = probed(
                format!("{key}-restore"),
                ai::pill(format!("{key}-restore"), t!("tchat.restore").to_string(), false, true).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    // A run working in the folder now: said at once, before any question.
                    match &busy {
                        Some(name) => {
                            this.ch.restore_said.insert(key_busy.clone(), t!("tchat.restore_busy", name = name).into_owned());
                        },
                        None => {
                            this.ch.restore_said.remove(&key_busy);
                            this.ch.trace_open.insert(ask.clone(), true);
                        },
                    }
                    cx.notify();
                })),
            );
            let copy = self.copy_pill(&format!("{key}-copy"), "Copy sha", COPY, sha.to_string(), true, cx);
            rows.push(line(said, vec![restore, copy]));
            if asking {
                let ask = format!("{key}-ask");
                let cancel = {
                    let ask = ask.clone();
                    probed(
                        format!("{key}-cancel"),
                        ai::pill(format!("{key}-cancel"), t!("common.cancel").to_string(), false, false).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.ch.trace_open.insert(ask.clone(), false);
                            cx.notify();
                        })),
                    )
                };
                let (key_go, sha_go, fox_go, live) = (key.to_string(), sha.to_string(), fox.to_string(), live.clone());
                let go = probed(
                    format!("{key}-confirm"),
                    ai::pill(format!("{key}-confirm"), t!("tchat.restore").to_string(), true, false).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.ch.trace_open.insert(ask.clone(), false);
                        let stamp = restore_stamp();
                        match checkpoint::restore(&path, &sha_go, &stamp, live.as_deref()) {
                            Ok(saved) => {
                                this.ch.restore_said.remove(&key_go);
                                activity::append(&company_path, &event_of(verb::RESTORED, Some(&fox_go), saved.detail()));
                                this.after_restore(cx);
                            },
                            Err(why) => {
                                this.ch.restore_said.insert(key_go.clone(), why);
                            },
                        }
                        cx.notify();
                    })),
                );
                rows.push(self.ai_item_card(
                    &format!("{key}-card"),
                    GIT_COMMIT_VERTICAL,
                    t!("tchat.reset_q", folder = folder, sha = sha).into_owned(),
                    t!("tchat.reset_line").into_owned(),
                    vec![cancel, go],
                ));
            }
        }
        if let Some(why) = self.ch.restore_said.get(key) {
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(brand::fox_orange())
                    .child(icon(CIRCLE_DOT).size(px(12.0)).flex_none().text_color(brand::fox_orange()))
                    .child(div().min_w_0().child(why.clone()))
                    .into_any_element(),
            );
        }
        rows
    }

    /// An expanded turn's rows, by time: Received, then its items (a plan step's under it),
    /// its detail changes and its folder asks.
    #[allow(clippy::too_many_arguments)]
    fn turn_rows(
        &self,
        company: &CompanyView,
        data: &TaskPageData,
        turn: &BotTurn,
        trace: &Trace,
        view: &DispatchView,
        asks: &[&Approval],
        running: bool,
        key: &str,
        now: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let worktree = view.session.as_ref().and_then(|session| session.worktree.clone());
        let at_of = |ix: usize| trace.meta.get(ix).and_then(|meta| meta.at).unwrap_or(turn.start);
        let mut rows: Vec<(u64, Vec<AnyElement>)> = Vec::new();
        let received = icon(INBOX).size(px(14.0)).text_color(gpui::rgb(0xAAA9AD)).into_any_element();
        rows.push((turn.start, vec![self.ai_line(&format!("{key}-recv"), false, false, received, State::Done, words(t!("tchat.received"), None, Some(clock(turn.start, now))), false, cx)]));
        // While it works, what it changed last shows its lines.
        let newest = running.then(|| newest_edit(trace, Some(turn.turn))).flatten();
        let item_rows = |this: &Self, ix: usize, cx: &mut Context<Self>| -> Vec<AnyElement> {
            this.trace_item(company, view, &trace.items[ix], newest == Some(ix), &format!("{key}-{ix}"), worktree.as_deref(), theme, cx)
        };
        for row in model::rows(trace, turn.turn) {
            match row {
                Row::Item(ix) => {
                    let shown = item_rows(self, ix, cx);
                    rows.push((at_of(ix), shown));
                },
                Row::Group { step, items } => {
                    let group_key = format!("{key}-g{step}");
                    let members: Vec<&Item> = items.iter().map(|ix| &trace.items[*ix]).collect();
                    let mut state = model::state_of(members.iter().copied());
                    if state == State::Running && !running {
                        state = State::Stopped;
                    }
                    let title = model::group_title(trace, turn.turn, step, state == State::Running);
                    let count = crate::shell::templates::companies::plural(model::steps(members.iter().copied()), "step", "steps");
                    // Open while its turn runs (its steps are the news), or when one failed.
                    let open = self.ai_open(&group_key, running || state == State::Failed);
                    let mark = self.ai_mark(&group_key, state, LIST, theme, cx);
                    let mut shown = vec![self.ai_line(&group_key, true, open, mark, state, words(title, None, Some(count)), false, cx)];
                    if open {
                        let inner: Vec<AnyElement> = items.iter().flat_map(|ix| item_rows(self, *ix, cx)).collect();
                        shown.push(ai::kids(inner));
                    }
                    rows.push((at_of(items[0]), shown));
                },
            }
        }
        for ix in &turn.edits {
            let event = &data.events[*ix];
            let when = loomfox_core::time::parse_rfc3339(&event.ts).unwrap_or(turn.start);
            rows.push((when, vec![self.edit_row(company, data, event, &format!("{key}-e{ix}"), now, cx)]));
        }
        for ix in &turn.asks {
            let ask = asks[*ix];
            let when = ask.decided_at.as_deref().or(Some(ask.created.as_str())).and_then(loomfox_core::time::parse_rfc3339).unwrap_or(turn.start).max(turn.start);
            rows.push((when, self.ask_rows(company, ask, &format!("{key}-k{ix}"), now, theme, cx)));
        }
        rows.sort_by_key(|(when, _)| *when);
        rows.into_iter().flat_map(|(_, row)| row).collect()
    }

    /// A folder ask: "Let Mira work in contribution’s folder?" with Not now and Allow while it
    /// waits (and that nothing runs until you answer), else the row it left ("Allowed to work in
    /// contribution’s folder · by you · 06:04"). Allow is yours to press: nothing here grants it.
    fn ask_rows(&self, company: &CompanyView, ask: &Approval, key: &str, now: u64, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(access) = &ask.access else { return Vec::new() };
        let name = company.profile(&access.fox).map(|fox| fox.name.clone()).unwrap_or_else(|| access.fox.clone());
        let decided = match ask.status {
            Status::Pending | Status::Snoozed => None,
            status => {
                let at = ask.decided_at.as_deref().and_then(loomfox_core::time::parse_rfc3339).map(|at| clock(at, now)).unwrap_or_default();
                Some((status == Status::Approved, at))
            },
        };
        match model::access_shown(&name, &access.agent, &access.place, decided) {
            AccessShown::Card { title, line } => {
                let n = ask.n;
                let not_now = probed(
                    format!("{key}-not-now"),
                    ai::pill(format!("{key}-not-now"), t!("tchat.not_now").to_string(), false, false).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.decide(n, Status::Declined, None, cx);
                    })),
                );
                let allow = probed(
                    format!("{key}-allow"),
                    ai::pill(format!("{key}-allow"), t!("tchat.allow").to_string(), true, false).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.decide(n, Status::Approved, None, cx);
                    })),
                );
                let note = div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(brand::fox_orange())
                    .child(icon(CIRCLE_DOT).size(px(12.0)).text_color(brand::fox_orange()))
                    .child(t!("tchat.nothing_runs").to_string())
                    .into_any_element();
                let _ = theme;
                vec![self.ai_item_card(key, LOCK, title, line, vec![not_now, allow]), note]
            },
            AccessShown::Row { words: said, dim: by, allowed } => {
                let mark = icon(if allowed { LOCK } else { CIRCLE_X }).size(px(14.0)).text_color(gpui::rgb(0xAAA9AD)).into_any_element();
                vec![self.ai_line(key, false, false, mark, State::Done, words(said, None, Some(by)), false, cx)]
            },
        }
    }

    /// "Mira updated the description · 06:31", open on what changed.
    fn edit_row(&self, company: &CompanyView, data: &TaskPageData, event: &activity::Event, key: &str, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let who = if event.by == GOD { t!("common.you").into_owned() } else { company.profile(&event.by).map(|fox| fox.name.clone()).unwrap_or_else(|| event.by.clone()) };
        let what = match event.detail.as_deref() {
            Some("title") => t!("tchat.renamed", who = who).into_owned(),
            Some("description") => t!("tchat.updated_field", who = who, field = t!("tchat.field_description")).into_owned(),
            Some(detail) => t!("tchat.updated_field", who = who, field = detail).into_owned(),
            None => t!("tchat.updated", who = who).into_owned(),
        };
        let when = loomfox_core::time::parse_rfc3339(&event.ts).map(|at| clock(at, now));
        let changes: Vec<&loomfox_core::task::Edit> = data.detail_edits.iter().filter(|edit| edit.ts == event.ts).collect();
        let more = !changes.is_empty();
        let open = self.ai_open(key, more);
        let mark = icon(PENCIL).size(px(14.0)).text_color(gpui::rgb(0xAAA9AD)).into_any_element();
        let line = self.ai_line(key, more, open, mark, State::Done, words(what, None, when), false, cx);
        if !(open && more) {
            return line;
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(line)
            .children(changes.iter().enumerate().map(|(n, edit)| self.diff_card(&format!("{key}-d{n}"), edit)))
            .into_any_element()
    }

    /// A detail change as lines gone (struck, red) and come (green), under the field's name and
    /// how many lines changed.
    fn diff_card(&self, key: &str, edit: &loomfox_core::task::Edit) -> AnyElement {
        let (lines, count) = model::edit_diff(&edit.before, &edit.after);
        let field = match edit.field.as_str() {
            "title" => t!("tchat.title").into_owned(),
            "description" => t!("tchat.description").into_owned(),
            other => other.to_string(),
        };
        let rows = lines.into_iter().enumerate().map(|(n, (mark, text))| {
            let (bg, color, mark_color) = match mark {
                '-' => (Some(gpui::rgba(0xF26D6D17)), gpui::rgb(0xD99A9A), brand::failed()),
                '+' => (Some(gpui::rgba(0x9FD8A814)), gpui::rgb(0xD6ECD9), gpui::rgb(0x9FD8A8).into()),
                _ => (None, gpui::rgb(0xCFCFD2), dim()),
            };
            div()
                .flex()
                .items_start()
                .py(px(2.0))
                .when_some(bg, |this, bg| this.bg(bg))
                .child(div().flex_none().w(px(22.0)).flex().justify_center().text_color(mark_color).child(match mark {
                    '-' => "−",
                    '+' => "+",
                    _ => "",
                }))
                .child(div().flex_1().min_w_0().pr(px(12.0)).text_color(color).when(mark == '-', |this| this.line_through()).child(
                    crate::shell::organisms::selectable_text::text(&self.ch.select, format!("{key}-{n}"), gpui::StyledText::new(SharedString::from(text))),
                ))
        });
        probed(
            key.to_string(),
            div()
                .w_full()
                .rounded(px(14.0))
                .bg(ai::well())
                .overflow_hidden()
                .text_size(px(13.0))
                .line_height(px(20.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px(px(12.0))
                        .py(px(9.0))
                        .border_b_1()
                        .border_color(gpui::rgb(0x232326))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(gpui::rgb(0xAAA9AD))
                        .child(field.to_string())
                        .child(div().flex_1())
                        .child(div().font_weight(FontWeight::NORMAL).font_features(crate::tokens::fonts::numeric()).child(count)),
                )
                .child(div().py(px(4.0)).flex().flex_col().children(rows)),
        )
    }

    /// The row under your message `ix`: answered and how long it took, or where it stands now
    /// (sending, got, working, held), from the bot's own signals.
    #[allow(clippy::too_many_arguments)]
    fn your_line(
        &self,
        company: &CompanyView,
        data: &TaskPageData,
        turns: &[BotTurn],
        traces: &[Trace],
        views: &[DispatchView],
        ix: usize,
        now: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let message = &data.chat[ix];
        let sent = loomfox_core::time::parse_rfc3339(&message.ts)?;
        let ok: gpui::Hsla = gpui::rgb(0xAAA9AD).into();
        let still = |glyph: &'static [u8], color: gpui::Hsla| icon(glyph).size(px(12.0)).text_color(color).into_any_element();
        // Still working on it: a word it said on the way is not yet the answer.
        let newest = !data.chat[ix + 1..].iter().any(|other| other.by == GOD);
        let taken = data
            .runs
            .iter()
            .filter(|run| matches!(run.session.status.as_deref(), Some("working")) && !run.session.exited)
            .filter_map(|run| run.session.turn_started)
            .filter(|at| *at + 2 >= sent)
            .max();
        if newest
            && self.tp.sent.as_ref().is_none_or(|sent_now| sent_now.task != data.task.key || sent_now.at + 2 < sent)
            && let Some(got) = taken
        {
            let fox = data.task.fox.clone().unwrap_or_default();
            let name = company.profile(&fox).map(|fox| fox.name.clone()).unwrap_or(fox);
            return Some(ai::delivery_line(still(CHECK, ok), t!("tchat.got", name = name, at = clock(got, now)).into_owned(), ok));
        }
        // Answered: the first bot message after it.
        if let Some(answer) = data.chat[ix + 1..].iter().find(|other| other.by != GOD).and_then(|other| loomfox_core::time::parse_rfc3339(&other.ts))
            && let Some(words) = model::answered_words(sent, answer)
        {
            return Some(ai::delivery_line(still(CIRCLE_CHECK, ok), words, ok));
        }
        // Only the newest message of yours says where it stands now.
        if data.chat[ix + 1..].iter().any(|other| other.by == GOD) {
            return None;
        }
        let task = &data.task;
        let fox = self.tp.sent.as_ref().filter(|sent| sent.task == task.key).map(|sent| sent.fox.clone()).or_else(|| task.fox.clone())?;
        let name = company.profile(&fox).map(|fox| fox.name.clone()).unwrap_or_else(|| fox.clone());
        let held = company.home.approvals.iter().any(|ask| {
            ask.kind == Kind::Access
                && matches!(ask.status, Status::Pending)
                && ask.access.as_ref().is_some_and(|access| access.fox == fox && access.task.as_deref() == Some(task.key.as_str()))
        });
        if held {
            return Some(ai::delivery_line(still(CIRCLE_DOT, brand::fox_orange()), t!("tchat.held_ok", name = name).into_owned(), brand::fox_orange()));
        }
        let spin = |cx: &mut Context<Self>| crate::shell::molecules::chat::spin(format!("tp-you-{ix}-spin"), theme, cx);
        let working = |since: u64, cx: &mut Context<Self>| {
            let words = t!("brief.is_working", name = name, elapsed = model::elapsed(now.saturating_sub(since))).into_owned();
            let live = crate::shell::organisms::ai::trace::live_text();
            let words = crate::shell::molecules::chat::live_words(&format!("tp-you-{ix}"), words, live, false, cx);
            Some(ai::delivery_line_of(spin(cx), words, live))
        };
        if let Some(sent_now) = self.tp.sent.as_ref().filter(|sent_now| sent_now.task == task.key && sent_now.at + 2 >= sent) {
            return match delivery(sent_now, &data.chat, &data.runs) {
                Delivery::Sending => Some(ai::delivery_line(still(CIRCLE_DASHED, dim()), t!("tchat.sending").into_owned(), dim())),
                Delivery::Queued => Some(ai::delivery_line(still(CLOCK, dim()), t!("task.gets_turn_end", name = name).into_owned(), dim())),
                Delivery::AfterDraft => {
                    Some(ai::delivery_line(still(CIRCLE_DOT, brand::fox_orange()), t!("task.gets_after_draft", name = name).into_owned(), brand::fox_orange()))
                },
                Delivery::AfterAnswer => Some(ai::delivery_line(still(CLOCK, dim()), t!("task.after_answer", name = name).into_owned(), dim())),
                Delivery::Received => {
                    let got = data.runs.iter().filter_map(|run| run.session.turn_started).filter(|at| *at + 2 >= sent).max().unwrap_or(sent);
                    Some(ai::delivery_line(still(CHECK, ok), t!("tchat.got", name = name, at = clock(got, now)).into_owned(), ok))
                },
                Delivery::Working { since, .. } => working(since, cx),
                Delivery::Held(why) => {
                    let why = why.trim_end_matches('.');
                    let words = if why.starts_with(&name) { t!("tchat.held", why = why).into_owned() } else { t!("tchat.held_not_woken", name = name, why = why).into_owned() };
                    Some(ai::delivery_line(still(CIRCLE_DOT, brand::fox_orange()), words, brand::fox_orange()))
                },
                Delivery::Answered => None,
            };
        }
        // Opened later: a turn of its bot that began after it says it got it.
        let turn = turns.iter().find(|turn| turn.fox == fox && turn.start + 2 >= sent)?;
        let last_of_run = turn.turn + 1 == traces[turn.run].turns.len();
        if last_of_run && matches!(turn_of(&views[turn.run]), Turn::Working { .. }) {
            return working(turn.start, cx);
        }
        Some(ai::delivery_line(still(CHECK, ok), t!("tchat.got", name = name, at = clock(turn.start, now)).into_owned(), ok))
    }

    /// Copy, Good, Bad and Retry under an answer, as 28px ghost circles with tooltips. Good and
    /// Bad are kept in the company's activity; Retry sends your message before it again.
    #[allow(clippy::too_many_arguments)]
    fn turn_actions(
        &self,
        company: &CompanyView,
        data: &TaskPageData,
        key: &str,
        fox: &str,
        session: Option<String>,
        answers: &[&Message],
        start: Option<u64>,
        latest: bool,
        copied: Option<model::Copied>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let task = &data.task;
        let id = task.id.clone().unwrap_or_else(|| task.key.clone());
        let text = answers.iter().map(|message| message.text.as_str()).collect::<Vec<_>>().join("\n\n");
        let first = answers.first().map(|message| message.ts.clone()).unwrap_or_default();
        let before = start.unwrap_or_else(|| loomfox_core::time::parse_rfc3339(&first).unwrap_or(0));
        let retry = data
            .chat
            .iter()
            .rev()
            .find(|message| message.by == GOD && loomfox_core::time::parse_rfc3339(&message.ts).is_some_and(|at| at <= before + 2))
            .map(|message| message.text.clone());
        let rating = rated(&data.events, &id, &first);
        let mut row: Vec<AnyElement> = Vec::new();
        for action in model::actions(!text.is_empty(), false, latest, retry.is_some()) {
            let name = format!("{key}-{}", action.tip().to_lowercase().replace(' ', "-"));
            let element = match action {
                // With a turn's steps to give: Copy answer, Copy steps, Copy all.
                Action::Copy => match copied.clone() {
                    Some(copied) => self.post_copy_menu(key, &text, copied, theme, cx),
                    None => self.ai_copy(key, text.clone(), theme, cx),
                },
                Action::Good | Action::Bad => {
                    let good = action == Action::Good;
                    let on = rating == Some(good);
                    let glyph = match (good, on) {
                        (true, true) => THUMBS_UP_FILLED,
                        (true, false) => THUMBS_UP,
                        (false, true) => THUMBS_DOWN_FILLED,
                        (false, false) => THUMBS_DOWN,
                    };
                    let (company_path, id, title, fox) = (company.path.clone(), id.clone(), task.title.clone(), fox.to_string());
                    let said = match &session {
                        Some(session) => format!("{first} {session}"),
                        None => first.clone(),
                    };
                    let button = ai::icon_button(name.clone(), glyph, on).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let word = if on { "cleared" } else if good { "good" } else { "bad" };
                        let event = activity::Event::new(verb::RATED).task(Some(id.clone()), &title).fox(Some(&fox)).detail(format!("{word} {said}"));
                        activity::append(&company_path, &event);
                        this.reload(cx);
                        this.refresh_task_chat(cx);
                        cx.notify();
                    }));
                    probed(name.clone(), ai::tip(format!("{name}-tip"), action.label(), button))
                },
                Action::Retry => {
                    let again = retry.clone().unwrap_or_default();
                    let button = ai::icon_button(name.clone(), REFRESH_CCW, false).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.retry_task_message(&again, window, cx);
                    }));
                    probed(name.clone(), ai::tip(format!("{name}-tip"), action.label(), button))
                },
            };
            row.push(element);
        }
        let group = SharedString::from(format!("{key}-msg"));
        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .ml(px(-6.0))
            .when(!latest, |this| this.invisible().group_hover(group, |style| style.visible()))
            .children(row)
            .into_any_element()
    }
    /// What the task's run is on while it works, for the brief's live line: the plan step it is
    /// on ("Writing docs/pr-checklist.md") and "step 4 of 7", from its newest turn's plan.
    pub(in crate::shell) fn live_step(&self, company: &CompanyView, data: &TaskPageData, file: &std::path::Path) -> (Option<String>, Option<String>) {
        let Some(ix) = data.runs.iter().rposition(|run| run.session.file == file) else { return (None, None) };
        let trace = trace_of(&self.task_run_view(company, data, ix));
        let Some(turn) = trace.turns.len().checked_sub(1) else { return (None, None) };
        let Some(plan) = trace.turn_plan(turn) else { return (None, None) };
        match plan.iter().position(|step| step.state == PlanState::InProgress) {
            Some(on) => (Some(plan[on].active.clone().unwrap_or_else(|| plan[on].text.clone())), Some(t!("tchat.step_of", n = on + 1, total = plan.len()).into_owned())),
            None => (None, None),
        }
    }

    /// A pill that copies `text`, saying Copied for a moment.
    /// What Copy gives for bot turn `turn`: its answer `text`, every step of the turn and its
    /// status line (bot, agent, model, run, cost, how it ended).
    fn turn_copied(&self, company: &CompanyView, turn: &BotTurn, trace: &Trace, view: &DispatchView, text: &str, state: State) -> model::Copied {
        let name = company.profile(&turn.fox).map(|fox| fox.name.clone()).unwrap_or_else(|| turn.fox.clone());
        let ended = company.home.channel_runs.iter().find(|run| run.n == view.n);
        let state = match state {
            State::Running => "working",
            State::Done => "done",
            State::Failed => "failed",
            State::Stopped => "interrupted",
        };
        let status = model::copy_status(&[
            Some(name),
            view.session.as_ref().map(|session| session.agent.clone()),
            trace.context.as_ref().map(|context| context.model.clone()),
            view.session.as_ref().map(|session| format!("session {}", session.id)),
            Some(ended.map(crate::shell::organisms::chat_cards::run_total_line).unwrap_or_else(|| format!("Run {}", view.n))),
            Some(state.to_string()),
        ]);
        model::turn_copy(trace, Some(turn.turn), text, &status)
    }

    fn copy_pill(&self, name: &str, label: &'static str, glyph: &'static [u8], text: String, small: bool, cx: &mut Context<Self>) -> AnyElement {
        self.copy_pill_saying(name, label, glyph, text, small, None, cx)
    }

    /// [`copy_pill`](Self::copy_pill) that says `said` in a toast once it copied.
    #[allow(clippy::too_many_arguments)]
    fn copy_pill_saying(&self, name: &str, label: &'static str, glyph: &'static [u8], text: String, small: bool, said: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let done = crate::shell::atoms::changes::confirm_label(name, label, "Copied", cx) == "Copied";
        // `label` is the English word; the pill says it in the app's language.
        let shown = match (done, label) {
            (true, _) => t!("tchat.copied"),
            (false, "Copy log") => t!("tchat.copy_log"),
            (false, "Copy sha") => t!("tchat.copy_sha"),
            (false, _) => t!("tchat.copy"),
        };
        let mark = name.to_string();
        probed(
            name.to_string(),
            ai::pill(name.to_string(), shown.to_string(), false, small)
                .child(icon(if done { CIRCLE_CHECK } else { glyph }).size(px(if small { 12.0 } else { 14.0 })).text_color(if small { gpui::rgb(0xAAA9AD) } else { gpui::rgb(0xE8E7EA) }))
                .flex_row_reverse()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    crate::shell::atoms::changes::mark(&mark);
                    match &said {
                        Some(said) => this.flash(said.clone(), cx),
                        None => cx.notify(),
                    }
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rating(detail: &str, ts: &str) -> activity::Event {
        activity::Event { ts: ts.into(), by: GOD.into(), verb: verb::RATED.into(), task: Some("OPN-3".into()), detail: Some(detail.into()), ..Default::default() }
    }

    #[test]
    fn the_latest_rating_of_an_answer_wins() {
        let answer = "2026-12-13T06:05:00Z";
        let events = vec![rating(&format!("good {answer}"), "1"), rating("bad 2026-12-13T05:00:00Z", "2")];
        assert_eq!(rated(&events, "OPN-3", answer), Some(true));
        let events = vec![rating(&format!("good {answer} 2026-12-13-060200-0ab1c2"), "1"), rating(&format!("bad {answer} 2026-12-13-060200-0ab1c2"), "2")];
        assert_eq!(rated(&events, "OPN-3", answer), Some(false));
        let events = vec![rating(&format!("good {answer}"), "1"), rating(&format!("cleared {answer}"), "2")];
        assert_eq!(rated(&events, "OPN-3", answer), None);
        assert_eq!(rated(&events, "OPN-4", answer), None, "another task's rating");
    }

    fn mail_at(at: &str) -> Mail {
        Mail {
            id: "m1".into(),
            from: "worker:mira".into(),
            from_name: "Mira".into(),
            to: GOD.into(),
            kind: loomfox_core::mail::Kind::Done,
            subject: "Re: Task OPN-4".into(),
            body: "Answered in the OPN-4 chat.".into(),
            reply_to: None,
            task: Some("OPN-4".into()),
            interrupt: false,
            about: None,
            answered: false,
            at: at.into(),
            file: Default::default(),
            verified: true,
            origin: None,
        }
    }

    /// A bot's mail sits in the thread at its time: under the turn it came after, above your
    /// newer message and the turn that answers it, never under everything.
    #[test]
    fn mail_lands_between_the_turns_around_its_time() {
        let at = |ts: &str| loomfox_core::time::parse_rfc3339(ts).unwrap();
        let mail = [mail_at("2026-12-13T17:56:10Z")];
        let mut entries = vec![
            (at("2026-12-14T02:06:00Z"), Entry::Turn(1)),
            (at("2026-12-14T02:05:58Z"), Entry::Yours(1)),
            (at("2026-12-13T17:55:00Z"), Entry::Turn(0)),
            (at("2026-12-13T17:54:40Z"), Entry::Yours(0)),
        ];
        entries.extend(mail_entries(&mail));
        in_order(&mut entries);
        let order: Vec<Entry> = entries.into_iter().map(|(_, entry)| entry).collect();
        assert_eq!(order, [Entry::Yours(0), Entry::Turn(0), Entry::Mail(0), Entry::Yours(1), Entry::Turn(1)]);
    }

    /// Mail sent the second its turn began still reads under that turn; your message that second
    /// still leads both.
    #[test]
    fn mail_at_a_turns_second_follows_it() {
        let mail = [mail_at("2026-12-13T17:55:00Z")];
        let when = loomfox_core::time::parse_rfc3339("2026-12-13T17:55:00Z").unwrap();
        let mut entries = vec![(when, Entry::Turn(0)), (when, Entry::Yours(0))];
        entries.extend(mail_entries(&mail));
        in_order(&mut entries);
        let order: Vec<Entry> = entries.into_iter().map(|(_, entry)| entry).collect();
        assert_eq!(order, [Entry::Yours(0), Entry::Turn(0), Entry::Mail(0)]);
    }

    /// Mail whose time can't be read goes last rather than first.
    #[test]
    fn mail_with_no_time_goes_last() {
        let mail = [mail_at("")];
        let mut entries = vec![(10, Entry::Turn(0))];
        entries.extend(mail_entries(&mail));
        in_order(&mut entries);
        assert_eq!(entries.last().map(|(_, entry)| *entry), Some(Entry::Mail(0)));
    }
}
