//! Where a task stands, drawn the same on every screen: the badge (its shape and name in a
//! pill), the line under a task (its shape and words) and the words on its buttons. The state
//! itself comes from [`loomfox_core::task_state`]; nothing here decides it.

use gpui::{AnyElement, App, Hsla, SharedString, div, prelude::*, px};
use loomfox_core::task_state::{Action, TaskState, Tone};

use crate::shell::atoms::glyphs::Glyph;
use crate::shell::pages::onboarding::probed;
use crate::tokens::theme::Theme;

/// The state's colour: its shape's (amber working, orange waits on you, red failed, blue in
/// review, warm white done, grey quiet).
pub(in crate::shell) fn state_color(state: &TaskState, theme: &Theme) -> Hsla {
    Glyph::of(state).color(theme)
}

/// The badge: the state's shape and name in a pill of its colour (`badge-{id}-{shape}`).
pub(in crate::shell) fn state_badge(state: &TaskState, id: impl Into<SharedString>, theme: &Theme, cx: &App) -> AnyElement {
    glyph_badge(Glyph::of(state), badge_word(state), id, theme, cx)
}

/// A state's badge word in the app's language: "Waiting on KTS-4", else its shape's word.
pub(in crate::shell) fn badge_word(state: &TaskState) -> SharedString {
    let glyph = Glyph::of(state);
    match state {
        TaskState::WaitingOn { on } => t!("home.badge_waiting_on", on = on).into_owned().into(),
        _ if glyph.word() == state.name() => glyph.label(),
        _ => state.badge_word().into(),
    }
}

/// [`state_badge`] from a shape and its words, where there is no task state to hand (a bot's
/// status, a run's outcome, a workflow step). `word` is the shape's [`Glyph::word`] unless it
/// says more ("Waiting on KTS-4").
pub(in crate::shell) fn glyph_badge(
    glyph: Glyph,
    word: impl Into<SharedString>,
    id: impl Into<SharedString>,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let id: SharedString = id.into();
    let color = glyph.color(theme);
    let quiet = glyph.quiet();
    probed(
        format!("badge-{id}-{}", glyph.name()),
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.0))
            .px(px(8.0))
            .h(px(22.0))
            .rounded_full()
            .border_1()
            .border_color(if quiet { theme.border } else { color.opacity(0.5) })
            .text_xs()
            .whitespace_nowrap()
            .text_color(if quiet { theme.muted_foreground } else { color })
            .child(crate::shell::glyph_mark(glyph, 12.0, format!("badge-{id}"), theme, cx))
            .child(word.into()),
    )
}

/// A shape and its word with no pill, for a table cell or a picker row.
pub(in crate::shell) fn glyph_word(
    glyph: Glyph,
    word: impl Into<SharedString>,
    id: impl Into<SharedString>,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let id: SharedString = id.into();
    let color = glyph.color(theme);
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.0))
        .whitespace_nowrap()
        .text_color(if glyph.quiet() { theme.muted_foreground } else { color })
        .child(probed(format!("mark-{id}-{}", glyph.name()), crate::shell::glyph_mark(glyph, 12.0, format!("mark-{id}"), theme, cx)))
        .child(word.into())
        .into_any_element()
}

/// The line under a task: its shape, then `text` (else the state's own words). The words take
/// the state's colour when it waits on you, failed or is in review; otherwise they stay muted.
pub(in crate::shell) fn state_line(
    state: &TaskState,
    text: Option<String>,
    id: impl Into<SharedString>,
    now: u64,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let id: SharedString = id.into();
    let face = state.face(now);
    let colored = matches!(face.tone, Tone::Attention | Tone::Failed | Tone::Review) || (text.is_none() && face.tone == Tone::Live);
    let glyph = Glyph::of(state);
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .min_w_0()
        .child(probed(format!("line-{id}-{}", glyph.name()), crate::shell::glyph_mark(glyph, 12.0, format!("line-{id}"), theme, cx)))
        .child(
            div()
                .min_w_0()
                .text_size(px(12.5))
                .truncate()
                .text_color(if colored { state_color(state, theme) } else { theme.muted_foreground })
                .child(text.unwrap_or_else(|| crate::i18n::state_line(state, now))),
        )
        .into_any_element()
}

/// A past run's outcome as a task-state shape and word: Done (its program ended cleanly),
/// Ended (you closed it: history only, it says nothing of its task), Interrupted (cut off mid-work, or lost with the host), Stopped (its turn
/// ended and it is gone), Failed (with its exit code).
pub(in crate::shell) fn run_outcome(session: &loomfox_core::usage::Session) -> (Glyph, String) {
    let outcome = session.outcome();
    match outcome.as_str() {
        "completed" => (Glyph::Done, Glyph::Done.label().to_string()),
        "closed by you" => (Glyph::Idle, t!("session.ended").into_owned()),
        "stopped" | "interrupted" => (Glyph::Interrupted, Glyph::Interrupted.label().to_string()),
        "ended" => (Glyph::Stopped, Glyph::Stopped.label().to_string()),
        failed => (Glyph::Failed, failed.replacen("failed", Glyph::Failed.word(), 1)),
    }
}

/// What a run said, as its card and row show it: why it failed, in plain words
/// ([`Session::failure`](loomfox_core::usage::Session::failure)), else its agent's last sentence.
/// Never a raw status: an ended run's trust-prompt detail says nothing more than its failure.
pub(in crate::shell) fn run_said(session: &loomfox_core::usage::Session) -> Option<String> {
    session.failure().or_else(|| {
        session
            .detail
            .clone()
            .filter(|detail| detail.trim().contains(' '))
            .filter(|detail| !(session.exited && loomfox_core::usage::is_trust_detail(detail)))
            // Its last words may be Markdown; a card or row shows them as plain words.
            .map(|detail| crate::shell::organisms::markdown::plain_line(&detail))
    })
}

/// A state's action as its button says it.
pub(in crate::shell) fn action_label(action: Action) -> SharedString {
    match action {
        Action::Answer => t!("needs.answer"),
        Action::Reply => t!("needs.reply"),
        Action::Review => t!("needs.review"),
        Action::MarkDone => t!("needs.mark_done"),
        Action::OpenTerminal => t!("activity.open_terminal"),
        Action::Stop => t!("co.stop"),
        Action::CheckIn => t!("home.check_in"),
        Action::Resume => t!("co.resume"),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::{action_label, run_said};
    use loomfox_core::task_state::{Action, TaskState};

    #[test]
    fn an_old_run_stopped_at_the_trust_prompt_never_shows_trust_answered() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("2026-12-12-193507-761b78.jsonl");
        std::fs::write(
            &file,
            concat!(
                r#"{"ts":"2026-12-12T19:35:07Z","event":"start","agent":"claude","fox":"mira"}"#, "\n",
                r#"{"ts":"2026-12-12T19:35:08Z","event":"status","status":"needs_you","detail":"Claude Code asks you to trust this folder once"}"#, "\n",
                r#"{"ts":"2026-12-12T19:35:08Z","event":"status","status":"idle","detail":"trust answered"}"#, "\n",
                r#"{"ts":"2026-12-12T19:35:39Z","event":"exit","code":1}"#, "\n",
            ),
        )
        .unwrap();
        let session = loomfox_core::usage::read_session(&file, "").unwrap();
        let said = run_said(&session).unwrap();
        assert_eq!(said, "Stopped at Claude Code's folder-trust question: this folder wasn't allowed yet.");
        assert!(!said.contains("trust answered"));
    }

    #[test]
    fn every_row_button_has_its_word() {
        let now = 1_800_000_000;
        let states = [
            (TaskState::Working { detail: None }, Some("Stop")),
            (TaskState::Unverified { since: now - 7200, after_restart: false }, Some("Check in")),
            (TaskState::Review, Some("Review")),
            (TaskState::NeedsYou { question: String::new(), since: now }, Some("Answer")),
            (TaskState::Done, None),
            (TaskState::Paused { reason: Some("manual".into()) }, Some("Resume")),
            (TaskState::WaitingOnYou { reason: String::new() }, Some("Answer")),
            (TaskState::WaitingOn { on: "KTS-4".into() }, None),
            (TaskState::Idle, None),
        ];
        for (state, word) in states {
            assert_eq!(state.row_action(now).map(action_label).as_deref(), word, "{state:?}");
        }
        assert_eq!(&*action_label(Action::MarkDone), "Mark done");
    }

    /// A run's outcome says the token's word: never completed, blocked or ended.
    #[test]
    fn run_outcomes_say_the_token_words() {
        use super::run_outcome;
        use crate::shell::atoms::glyphs::Glyph;
        let session = |exited: bool, exit_code: Option<i32>, status: &str| loomfox_core::usage::Session {
            exited,
            exit_code,
            status: Some(status.into()),
            ..Default::default()
        };
        assert_eq!(run_outcome(&session(true, Some(0), "ready")), (Glyph::Done, "Done".into()));
        // A question on a session that is over is not shown as needing you.
        assert_eq!(run_outcome(&session(false, None, "needs_you")), (Glyph::Stopped, "Stopped".into()));
        let closed = loomfox_core::usage::Session { exit_how: Some("closed".into()), ..session(true, None, "needs_you") };
        assert_eq!(run_outcome(&closed), (Glyph::Idle, "Ended".into()));
        let marked = loomfox_core::usage::Session { closed: true, ..session(true, None, "working") };
        assert_eq!(run_outcome(&marked), (Glyph::Idle, "Ended".into()));
        assert_eq!(run_outcome(&session(true, None, "working")), (Glyph::Interrupted, "Interrupted".into()));
        assert_eq!(run_outcome(&session(false, None, "ready")), (Glyph::Stopped, "Stopped".into()));
        assert_eq!(run_outcome(&session(true, Some(2), "working")), (Glyph::Failed, "Failed (exit 2)".into()));
        assert_eq!(run_outcome(&session(false, None, "failed")), (Glyph::Failed, "Failed".into()));
    }
}
