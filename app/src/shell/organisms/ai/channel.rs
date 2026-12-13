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
        key: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let now = loomfox_core::time::now_secs();
        let working = run.live && matches!(run.turn(), Turn::Working { .. });
        let mut state = model::state_of(trace.items.iter());
        if working {
            state = State::Running;
        } else if state == State::Running {
            state = State::Stopped;
        }
        let steps = model::steps(trace.items.iter());
        let start = trace.turns.first().copied().unwrap_or(run.started);
        let end = if working { Some(now) } else { answered.or(run.ended) };
        let took = end.map(|end| end.saturating_sub(start)).filter(|secs| *secs > 0);
        let (label, took) = model::summary(steps, took, state, answered.is_some(), None);
        let open = self.ai_open(key, false);
        let mark = self.ai_mark(key, state, CIRCLE_CHECK, theme, cx);
        let more = !trace.is_empty();
        let line = self.ai_line(key, more, open, mark, state, words(label, None, took), false, cx);
        // While it works: Stop, at the line's end.
        let stop = (working && stop)
            .then(|| run.session.as_ref().and_then(|session| company.home.runs.iter().find(|view| view.file == session.file)).cloned())
            .flatten()
            .map(|stop| {
                probed(
                    format!("{key}-stop"),
                    ai::pill(format!("{key}-stop"), "Stop", false, true).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.co.stop = Some(stop.clone());
                        cx.notify();
                    })),
                )
            });
        let mut out = vec![div().flex().items_center().gap(px(8.0)).child(line).children(stop).into_any_element()];
        if open && let Some(rows) = self.trace_view(company, run, trace, key, theme, cx) {
            out.push(ai::kids(vec![rows]));
        }
        out
    }

    /// A checkpoint row for each commit run `run` made in its folder, once it isn't working.
    /// `place` names the folder in Restore's question ("contribution's folder").
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn answer_checkpoints(&self, company: &CompanyView, run: &DispatchView, trace: &Trace, channel: &str, place: &str, key: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let working = run.live && matches!(run.turn(), Turn::Working { .. });
        let Some(worktree) = run.session.as_ref().and_then(|session| session.worktree.clone()).filter(|_| !working) else { return Vec::new() };
        let Some(fox) = run.worker.clone() else { return Vec::new() };
        let at = RestoreAt { events: self.ch.restores.clone(), task: None, title: format!("#{channel}"), folder: format!("{place}'s folder") };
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
        let working = |post: &Post| post.run.is_some_and(|n| company.home.dispatches.iter().any(|run| run.n == n && run.live && matches!(run.turn(), Turn::Working { .. })));
        let answers: Vec<(&str, &str)> =
            replies.iter().filter(|post| company.profile(&post.by).is_some() && !working(post)).map(|post| (post.id.as_str(), post.text.as_str())).collect();
        let unstarted = |id: &str| {
            let task = company.task_rows().filter_map(|row| row.task.as_ref().map(|task| (row, task))).find(|(_, task)| task.id.as_deref() == Some(id))?;
            (task.1.status == loomfox_core::task::TaskStatus::Todo).then(|| task.0.fox.clone()).flatten()
        };
        let chips = model::suggestions(&answers, &unstarted);
        if chips.is_empty() {
            return None;
        }
        let row = chips.into_iter().enumerate().map(|(ix, chip)| {
            let name = format!("ch-chip-{ix}");
            let element = match chip {
                Suggestion::Start { id, fox } => {
                    let who = company.profile(&fox).map(|profile| profile.name.clone()).unwrap_or_else(|| fox.clone());
                    let (channel, root, text) = (channel.to_string(), root.to_string(), format!("@{who} start {id}"));
                    ai::pill(name.clone(), format!("Start {id} with {who}"), false, false).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.post_text(channel.clone(), text.clone(), Some(root.clone()), None, cx);
                    }))
                },
                Suggestion::MakeTask { post } => {
                    let found = replies.iter().find(|reply| reply.id == post).map(|reply| (*reply).clone());
                    let channel = channel.to_string();
                    ai::pill(name.clone(), "Make this a task", false, false).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(post) = &found {
                            this.task_from_answer(&channel, post, cx);
                        }
                    }))
                },
            };
            probed(name, element)
        });
        Some(div().id("ch-chips").mt_1().flex().gap_2().overflow_x_scroll().children(row).into_any_element())
    }
}
