//! A bot's answer in a channel, as the AI Elements board draws it: its run folded to one line
//! above the answer ("Ran 4 steps · 38s"; "Running 2 steps · 22s" with Stop while it works),
//! the run's rows under it when opened, a checkpoint row for each commit the run made, and the
//! suggestion chips under a thread's answers.

use gpui::{AnyElement, Context, div, prelude::*, px};

use loomfox_core::run_trace::{State, Trace};

use super::model::{self, Suggestion};
use super::task_chat::RestoreAt;
use super::trace::{self as ai, words};
use crate::data::{CompanyView, DispatchView, Turn};
use crate::shell::Shell;
use loomfox_core::channel::Post;
use crate::shell::pages::onboarding::probed;
use crate::tokens::icons::CIRCLE_CHECK;
use crate::tokens::theme::Theme;

/// The folded line over a bot's answer, worked out from its run's trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct AnswerLine {
    /// The turn the answer came in, which the line counts and opens to; None when the trace has
    /// no turn then (all of it is listed).
    pub turn: Option<usize>,
    pub state: State,
    /// "Ran 4 steps", "Running 2 steps".
    pub label: String,
    /// "1 failed · 12s": its failed steps and how long that turn took to the answer.
    pub dim: Option<String>,
}

/// Run `run`'s line over the answer it posted at `answered`: that one turn of its session (a bot
/// that lives for hours answers in many turns), its steps, how long it took to the answer, and
/// its state by [`model::turn_state`]: an answered turn is done even when a step in it failed.
/// The run as a whole (its whole time, tokens and cost) is the footer's, "Run 7 total · …".
pub(in crate::shell) fn answer_line(run: &DispatchView, trace: &Trace, answered: Option<u64>, now: u64) -> AnswerLine {
    let last = trace.turns.len().checked_sub(1);
    let turn = match answered {
        Some(at) => model::window_of(&trace.turns, at),
        None => last,
    };
    let items: Vec<&loomfox_core::run_trace::Item> = match turn {
        Some(turn) => trace.turn_items(turn).map(|(_, item, _)| item).collect(),
        None => trace.items.iter().collect(),
    };
    let last_turn = turn.is_none() || turn == last;
    let working = last_turn && run.live && matches!(crate::shell::organisms::run_trace::turn_of(run), Turn::Working { .. });
    // Its run's end tells of this turn only when nothing came after it.
    let end = (last_turn && !run.live).then(|| run.session.as_ref().and_then(|session| model::RunEnd::of(&session.outcome()))).flatten();
    let state = model::turn_state(items.iter().copied(), working, answered.is_some(), end);
    let steps = model::steps(items.iter().copied());
    let took = match (turn, working) {
        (Some(turn), false) => model::turn_took(trace, turn, answered),
        (Some(turn), true) => Some(now.saturating_sub(trace.turns[turn])).filter(|secs| *secs > 0),
        (None, _) => {
            let end = if working { Some(now) } else { answered.or(run.ended) };
            end.map(|end| end.saturating_sub(run.started)).filter(|secs| *secs > 0)
        },
    };
    let (label, took) = model::summary(steps, took, state, answered.is_some(), None);
    let dim = model::line_dim(model::failed_steps(items.iter().copied()), state, took);
    AnswerLine { turn, state, label, dim }
}

impl Shell {
    /// Run `run`'s line over the answer it posted at `answered`: folded unless you open it,
    /// with Stop while it works when `stop`.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn answer_trace(
        &self,
        company: &CompanyView,
        run: &DispatchView,
        trace: &Trace,
        answered: Option<u64>,
        stop: bool,
        copied: Option<&model::Copied>,
        key: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let now = loomfox_core::time::now_secs();
        let line = answer_line(run, trace, answered, now);
        let open = self.ai_open(key, false);
        let mark = self.ai_mark(key, line.state, CIRCLE_CHECK, theme, cx);
        let more = !trace.is_empty();
        let working = line.state == State::Running;
        let row = self.ai_line(key, more, open, mark, line.state, words(line.label, None, line.dim), false, cx);
        // While it works: Stop, at the line's end.
        let stop = (working && stop)
            .then(|| run.session.as_ref().and_then(|session| company.home.runs.iter().find(|view| view.file == session.file)).cloned())
            .flatten()
            .map(|stop| {
                self.co.esc_stops.borrow_mut().push(stop.file.clone());
                crate::shell::molecules::chat::stop_with_esc(probed(
                    format!("{key}-stop"),
                    ai::pill(format!("{key}-stop"), t!("ch.stop").to_string(), false, true).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stop_run(stop.clone(), cx);
                        cx.notify();
                    })),
                ))
            });
        let mut out = vec![div().flex().items_center().gap(px(8.0)).child(row).children(stop).into_any_element()];
        if open && let Some(rows) = self.trace_view_of(company, run, trace, line.turn, copied, key, theme, cx) {
            out.push(ai::kids(vec![rows]));
        }
        // The files its turn changed stay named with its steps folded; while it works, opened
        // steps say it already.
        if !(working && open) {
            let worktree = run.session.as_ref().and_then(|session| session.worktree.clone());
            out.extend(self.changed_rows(&trace.changed(line.turn), worktree.as_deref(), working, key, theme, cx));
        }
        // One block: its rows sit together whatever gap the answer's parts have.
        vec![div().w_full().min_w_0().flex().flex_col().children(out).into_any_element()]
    }

    /// A checkpoint row for each commit run `run` made in its folder, once it isn't working.
    /// `place` names the folder in Restore's question ("contribution's folder").
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn answer_checkpoints(&self, company: &CompanyView, run: &DispatchView, trace: &Trace, channel: &str, place: &str, key: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let working = run.live && matches!(crate::shell::organisms::run_trace::turn_of(run), Turn::Working { .. });
        let Some(worktree) = run.session.as_ref().and_then(|session| session.worktree.clone()).filter(|_| !working) else { return Vec::new() };
        let Some(fox) = run.worker.clone() else { return Vec::new() };
        let at = RestoreAt { events: self.ch.restores.clone(), task: None, title: format!("#{channel}"), folder: t!("ch.folder_of", place = place).into_owned() };
        model::checkpoints(trace.items.iter())
            .into_iter()
            .flat_map(|(sha, subject)| self.checkpoint_rows(company, &at, &fox, &worktree, &sha, &subject, &format!("{key}-c{sha}"), cx))
            .collect()
    }

    /// The chips under a thread's answers (`replies`, oldest first), each sent in one click:
    /// "Start OPN-1 with Theo" for a task an answer names that hasn't started (posts "@Theo
    /// start OPN-1" in the thread), and "Make this a task" for the newest finished answer. None
    /// while no bot has finished one.
    pub(in crate::shell) fn answer_chips(&self, company: &CompanyView, channel: &str, root: &str, replies: &[&Post], cx: &mut Context<Self>) -> Option<AnyElement> {
        // Finished answers only: a run still working may say more.
        let working = |post: &Post| post.run.is_some_and(|n| company.home.dispatches.iter().any(|run| run.n == n && run.live && matches!(crate::shell::organisms::run_trace::turn_of(run), Turn::Working { .. })));
        let answers: Vec<(&str, &str)> =
            replies.iter().filter(|post| company.profile(&post.by).is_some() && !working(post)).map(|post| (post.id.as_str(), post.text.as_str())).collect();
        let row_of = |id: &str| company.task_rows().filter_map(|row| row.task.as_ref().map(|task| (row, task))).find(|(_, task)| task.id.as_deref() == Some(id));
        let task_of = |id: &str| row_of(id).map(|(_, task)| task);
        let unstarted = |id: &str| {
            let task = row_of(id)?;
            (task.1.status == loomfox_core::task::TaskStatus::Todo).then(|| task.0.fox.clone()).flatten()
        };
        // An answer made into a task, or naming one already under way, has its task.
        let made = self.ch.data.as_ref().map(|data| &data.made);
        let tasked = |post: &str, text: &str| {
            made.is_some_and(|made| made.get(post).is_some_and(|ids| ids.iter().any(|id| task_of(id).is_some())))
                || loomfox_core::channel::task_ids(text).iter().any(|id| task_of(id).is_some_and(|task| task.status != loomfox_core::task::TaskStatus::Todo))
        };
        let chips = model::suggestions(&answers, &unstarted, &tasked);
        if chips.is_empty() {
            return None;
        }
        let row = chips.into_iter().enumerate().map(|(ix, chip)| {
            let name = format!("ch-chip-{ix}");
            let element = match chip {
                Suggestion::Start { id, fox } => {
                    let who = company.profile(&fox).map(|profile| profile.name.clone()).unwrap_or_else(|| fox.clone());
                    let (channel, root, text) = (channel.to_string(), root.to_string(), format!("@{who} start {id}"));
                    ai::pill(name.clone(), t!("ch.start_with", id = id, who = who).into_owned(), false, false).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.post_text(channel.clone(), text.clone(), Some(root.clone()), None, cx);
                    }))
                },
                Suggestion::MakeTask { post } => {
                    let found = replies.iter().find(|reply| reply.id == post).map(|reply| (*reply).clone());
                    let channel = channel.to_string();
                    ai::icon_pill(name.clone(), crate::tokens::icons::SQUARE_CHECK, t!("ch.make_task_pill").to_string(), false).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(post) = &found {
                            this.task_from_answer(&channel, post, window, cx);
                        }
                    }))
                },
            };
            probed(name, element)
        });
        Some(div().id("ch-chips").mt_1().flex().gap_2().overflow_x_scroll().children(row).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::organisms::run_trace::{earlier, listed};
    use loomfox_core::run_trace::{Item, Meta};

    fn call(target: &str, state: State) -> Item {
        Item::Call {
            id: target.into(),
            tool: "Bash".into(),
            target: target.into(),
            description: None,
            secs: Some(1),
            output: None,
            state,
            ask: None,
            tests: None,
            log: None,
            exit: None,
        }
    }

    /// A bot's session that lives for hours and answers many times: turns at 0s, 4h and 4h 47m,
    /// a failed command in the second, the answer at 4h 47m 12s, then its program exits clean.
    fn long_session() -> (DispatchView, Trace) {
        let think = || Item::Thinking { secs: Some(1), text: String::new(), state: State::Done };
        let mut trace = Trace { turns: vec![1_000, 15_400, 18_220], ..Default::default() };
        let mut push = |item: Item, turn: usize, at: u64| {
            trace.items.push(item);
            trace.meta.push(Meta { at: Some(at), turn, step: None, lines: None });
        };
        // 40 rows before the answer's turn, a failed one among them.
        for n in 0..20 {
            push(think(), 0, 1_001 + n);
            push(call(&format!("early {n}"), State::Done), 0, 1_001 + n);
        }
        push(call("cat > /tmp/notes", State::Failed), 1, 15_401);
        push(think(), 2, 18_221);
        push(call("loomfox task --help", State::Done), 2, 18_222);
        let run = DispatchView {
            n: 7,
            started: 1_000,
            ended: Some(1_000 + 10 * 3600 + 39 * 60),
            live: false,
            session: Some(loomfox_core::usage::Session { started: 1_000, exited: true, exit_how: Some("host_lost".into()), status: Some("idle".into()), ..Default::default() }),
            ..Default::default()
        };
        (run, trace)
    }

    #[test]
    fn an_answer_line_counts_and_times_its_own_turn_and_is_done_though_the_run_had_a_failed_step() {
        let (run, trace) = long_session();
        let answered = 18_232;
        let line = answer_line(&run, &trace, Some(answered), answered + 99_999);
        assert_eq!(line.turn, Some(2), "the turn the answer came in");
        assert_eq!(line.state, State::Done, "it answered: never failed for a failed step, here or in an earlier turn");
        assert_eq!(line.label, "Ran 1 step");
        assert_eq!(line.dim.as_deref(), Some("12s"), "that turn to its answer, not the session's 4h 47m");
        // What the line opens to lists exactly what it counts.
        let rows = listed(&trace, line.turn);
        assert_eq!(model::steps(rows.iter().map(|(_, item)| *item)), 1);
        // The whole session as one line (no turn to scope to) still adds up: the steps the
        // "earlier steps" row folds and the steps listed make the line's count.
        let all = listed(&trace, None);
        let shown = 8;
        let (hidden, visible) = all.split_at(all.len() - shown);
        let total = model::steps(all.iter().map(|(_, item)| *item));
        let hidden_steps = model::steps(hidden.iter().map(|(_, item)| *item));
        assert_eq!(hidden_steps + model::steps(visible.iter().map(|(_, item)| *item)), total);
        assert_eq!(earlier(hidden.iter().map(|(_, item)| *item)), format!("{hidden_steps} earlier steps"));
        assert_eq!(earlier([Item::Thinking { secs: None, text: String::new(), state: State::Done }].iter()), "Earlier thinking");
    }

    #[test]
    fn an_answer_line_with_a_failed_step_says_so_in_muted_words_and_an_unanswered_cut_off_turn_is_interrupted() {
        let (run, mut trace) = long_session();
        // The failed command is in the answer's turn now.
        trace.meta[40].turn = 2;
        trace.meta[40].at = Some(18_221);
        let line = answer_line(&run, &trace, Some(18_232), 99_999);
        assert_eq!((line.state, line.label.as_str(), line.dim.as_deref()), (State::Done, "Ran 2 steps", Some("1 failed · 12s")));
        // No answer in the chat, its host gone before the turn ended: interrupted, not failed.
        let mut cut = run.clone();
        cut.session = Some(loomfox_core::usage::Session { started: 1_000, exited: true, exit_how: Some("host_lost".into()), status: Some("working".into()), ..Default::default() });
        let line = answer_line(&cut, &trace, None, 99_999);
        assert_eq!(line.state, State::Stopped);
        assert!(line.dim.as_deref().is_some_and(|dim| dim.starts_with("1 failed · interrupted")), "{:?}", line.dim);
        // No answer and its program failed: failed.
        let mut failed = run.clone();
        failed.session = Some(loomfox_core::usage::Session { started: 1_000, exited: true, exit_code: Some(1), ..Default::default() });
        assert_eq!(answer_line(&failed, &trace, None, 99_999).state, State::Failed);
    }
}
