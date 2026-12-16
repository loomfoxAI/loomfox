//! A task state's shape: one 14px glyph per state, so a state reads without its colour. Each is
//! one SVG that `svg()` tints; the dark marks inside (?, !, ×, the check, the stop square) are
//! cut out of the shape, so what shows through is the row behind it. The shapes, words and
//! colours are the task-state tokens (the TaskStates board): every surface draws a status with
//! these and says the same word.

use gpui::Hsla;
use loomfox_core::task_state::TaskState;

use crate::tokens::brand;
use crate::tokens::theme::Theme;

/// The shapes, one per [`TaskState`] (Unverified has two: no fresh word, and after a restart).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Glyph {
    Queued,
    Working,
    Monitoring,
    NoUpdate,
    AfterRestart,
    NeedsYou,
    Stopped,
    Interrupted,
    Failed,
    Review,
    Done,
    /// Waiting on other work: Queued's hollow circle, a word of its own.
    WaitingOn,
    Paused,
    Idle,
}

impl Glyph {
    pub(crate) fn of(state: &TaskState) -> Glyph {
        match state {
            TaskState::Queued | TaskState::NoSession => Glyph::Queued,
            TaskState::Working { .. } => Glyph::Working,
            TaskState::Monitoring { .. } => Glyph::Monitoring,
            TaskState::Unverified { after_restart: false, .. } => Glyph::NoUpdate,
            TaskState::Unverified { after_restart: true, .. } => Glyph::AfterRestart,
            TaskState::Unheard { .. } => Glyph::NoUpdate,
            TaskState::NeedsYou { .. } => Glyph::NeedsYou,
            TaskState::StoppedNoReport { .. } => Glyph::Stopped,
            TaskState::Interrupted { .. } => Glyph::Interrupted,
            TaskState::Failed { .. } => Glyph::Failed,
            TaskState::Review => Glyph::Review,
            TaskState::Done => Glyph::Done,
            TaskState::WaitingOnYou { .. } => Glyph::NeedsYou,
            TaskState::WaitingOn { .. } => Glyph::WaitingOn,
            TaskState::Paused { .. } => Glyph::Paused,
            // Nothing runs and nothing waits: as quiet as a bot with nothing to do.
            TaskState::Idle => Glyph::Idle,
        }
    }

    /// A session's status as a task state's shape.
    pub(crate) fn of_status(status: loomfox_agents::SessionStatus) -> Glyph {
        use loomfox_agents::SessionStatus;
        match status {
            SessionStatus::Working => Glyph::Working,
            SessionStatus::NeedsYou => Glyph::NeedsYou,
            SessionStatus::Failed => Glyph::Failed,
            SessionStatus::Ready => Glyph::Done,
            SessionStatus::Idle => Glyph::Idle,
        }
    }

    /// A workflow run's status as a task state's shape: running works, waiting for you needs
    /// you, and its word is the shape's.
    pub(crate) fn of_run(status: loomfox_core::workflow_run::Status) -> Glyph {
        use loomfox_core::workflow_run::Status;
        match status {
            Status::Running => Glyph::Working,
            Status::WaitingYou => Glyph::NeedsYou,
            Status::Paused => Glyph::Paused,
            Status::Failed => Glyph::Failed,
            Status::Stopped => Glyph::Stopped,
            Status::Done => Glyph::Done,
        }
    }

    /// An Activity chip's shape (All has none).
    pub(crate) fn of_filter(filter: crate::activity::Filter) -> Option<Glyph> {
        use crate::activity::Filter;
        match filter {
            Filter::All => None,
            Filter::NeedsYou => Some(Glyph::NeedsYou),
            Filter::Working => Some(Glyph::Working),
            Filter::Failed => Some(Glyph::Failed),
            Filter::Done => Some(Glyph::Done),
        }
    }

    /// The word a pill says beside the shape: the state's name (Stopped short for Stopped
    /// without reporting), capitalised as on every badge.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Glyph::Queued => "Queued",
            Glyph::Working => "Working",
            Glyph::Monitoring => "Monitoring",
            Glyph::NoUpdate => "No update",
            Glyph::AfterRestart => "After restart",
            Glyph::NeedsYou => "Needs you",
            Glyph::Stopped => "Stopped",
            Glyph::Interrupted => "Interrupted",
            Glyph::Failed => "Failed",
            Glyph::Review => "In review",
            Glyph::Done => "Done",
            Glyph::WaitingOn => "Waiting on",
            Glyph::Paused => "Paused",
            Glyph::Idle => "Idle",
        }
    }

    /// [`Glyph::word`] in the app's language, for what the user reads (`word` stays the English
    /// name the code compares against).
    pub(crate) fn label(self) -> gpui::SharedString {
        let key = match self {
            Glyph::Queued => "session.state.queued",
            Glyph::Working => "session.state.working",
            Glyph::Monitoring => "session.state.monitoring",
            Glyph::NoUpdate => "session.state.no_update",
            Glyph::AfterRestart => "session.state.after_restart",
            Glyph::NeedsYou => "session.state.needs_you",
            Glyph::Stopped => "session.state.stopped",
            Glyph::Interrupted => "session.state.interrupted",
            Glyph::Failed => "session.state.failed",
            Glyph::Review => "session.state.review",
            Glyph::Done => "session.state.done",
            Glyph::WaitingOn => "session.state.waiting_on",
            Glyph::Paused => "session.state.paused",
            Glyph::Idle => "session.state.idle",
        };
        t!(key).into()
    }

    /// Nothing happens and nothing is wrong: grey shape, muted words.
    pub(crate) fn quiet(self) -> bool {
        matches!(self, Glyph::Queued | Glyph::NoUpdate | Glyph::AfterRestart | Glyph::WaitingOn | Glyph::Paused | Glyph::Idle)
    }

    /// Amber at work, orange waiting on you, red failed, blue in review, warm white done, grey
    /// quiet.
    pub(crate) fn color(self, _theme: &Theme) -> Hsla {
        self.tint()
    }

    /// [`color`](Self::color), where no theme is to hand: the tokens are the same in both.
    pub(crate) fn tint(self) -> Hsla {
        match self {
            glyph if glyph.quiet() => brand::quiet(),
            Glyph::Working | Glyph::Monitoring => brand::working(),
            Glyph::NeedsYou | Glyph::Stopped | Glyph::Interrupted => brand::fox_orange(),
            Glyph::Failed => brand::failed(),
            Glyph::Review => brand::review(),
            _ => brand::done(),
        }
    }

    /// The still shape (Working's is the spinner's ring, Monitoring's its dot and ring).
    pub(crate) fn svg(self) -> &'static [u8] {
        match self {
            Glyph::Queued => QUEUED,
            Glyph::Working => crate::tokens::icons::LOADER_CIRCLE,
            Glyph::Monitoring => MONITORING,
            Glyph::NoUpdate => NO_UPDATE,
            Glyph::AfterRestart => AFTER_RESTART,
            Glyph::NeedsYou => NEEDS_YOU,
            Glyph::Stopped => STOPPED,
            Glyph::Interrupted => INTERRUPTED,
            Glyph::Failed => FAILED,
            Glyph::Review => REVIEW,
            Glyph::Done => DONE,
            Glyph::WaitingOn => QUEUED,
            Glyph::Paused => PAUSED,
            Glyph::Idle => IDLE,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Glyph::Queued => "queued",
            Glyph::Working => "working",
            Glyph::Monitoring => "monitoring",
            Glyph::NoUpdate => "no-update",
            Glyph::AfterRestart => "after-restart",
            Glyph::NeedsYou => "needs-you",
            Glyph::Stopped => "stopped",
            Glyph::Interrupted => "interrupted",
            Glyph::Failed => "failed",
            Glyph::Review => "review",
            Glyph::Done => "done",
            Glyph::WaitingOn => "waiting-on",
            Glyph::Paused => "paused",
            Glyph::Idle => "idle",
        }
    }
}

macro_rules! glyph {
    ($body:expr) => {
        concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 14 14">"#, $body, "</svg>").as_bytes()
    };
}

/// A filled shape with a mark cut out of it.
macro_rules! cut {
    ($shape:literal, $mark:literal) => {
        glyph!(concat!(
            r##"<defs><mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="14" height="14"><rect width="14" height="14" fill="#fff"/>"##,
            $mark,
            r#"</mask></defs><g mask="url(#m)">"#,
            $shape,
            "</g>"
        ))
    };
}

const QUEUED: &[u8] = glyph!(r##"<circle cx="7" cy="7" r="5.5" fill="none" stroke="#fff" stroke-width="1.5"/>"##);
const NO_UPDATE: &[u8] =
    glyph!(r##"<circle cx="7" cy="7" r="5.5" fill="none" stroke="#fff" stroke-width="1.5" stroke-dasharray="2.2 2.2"/>"##);
const AFTER_RESTART: &[u8] = glyph!(
    r##"<path d="M11.5 7A4.5 4.5 0 1 1 9.9 3.6" fill="none" stroke="#fff" stroke-width="1.5" stroke-linecap="round"/><path d="M10.4 1.3v2.8H7.6" fill="none" stroke="#fff" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"##
);
/// Monitoring's dot; its ring is [`MONITOR_RING`], drawn over it (and pulsing).
pub(crate) const MONITOR_DOT: &[u8] = glyph!(r##"<circle cx="7" cy="7" r="2" fill="#fff"/>"##);
pub(crate) const MONITOR_RING: &[u8] =
    glyph!(r##"<circle cx="7" cy="7" r="5.5" fill="none" stroke="#fff" stroke-width="1.5"/>"##);
const MONITORING: &[u8] = glyph!(
    r##"<circle cx="7" cy="7" r="2" fill="#fff"/><circle cx="7" cy="7" r="5.5" fill="none" stroke="#fff" stroke-width="1.5"/>"##
);
const NEEDS_YOU: &[u8] = cut!(
    r##"<circle cx="7" cy="7" r="6" fill="#fff"/>"##,
    r##"<path d="M5.4 5.4a1.7 1.7 0 1 1 2.3 1.6c-.5.2-.7.5-.7 1v.3" fill="none" stroke="#000" stroke-width="1.4" stroke-linecap="round"/><circle cx="7" cy="10.3" r=".8" fill="#000"/>"##
);
const STOPPED: &[u8] = cut!(
    r##"<rect x="2" y="2" width="10" height="10" rx="2.5" fill="#fff"/>"##,
    r##"<rect x="5" y="5" width="4" height="4" rx=".8" fill="#000"/>"##
);
const INTERRUPTED: &[u8] = cut!(
    r##"<path d="M7 1.6 12.8 12H1.2z" fill="#fff" stroke="#fff" stroke-width="1" stroke-linejoin="round"/>"##,
    r##"<path d="M7 5.2v3.2" stroke="#000" stroke-width="1.5" stroke-linecap="round"/><circle cx="7" cy="10.2" r=".8" fill="#000"/>"##
);
const FAILED: &[u8] = cut!(
    r##"<circle cx="7" cy="7" r="6" fill="#fff"/>"##,
    r##"<path d="M4.8 4.8l4.4 4.4M9.2 4.8l-4.4 4.4" stroke="#000" stroke-width="1.5" stroke-linecap="round"/>"##
);
const REVIEW: &[u8] = glyph!(
    r##"<circle cx="7" cy="7" r="5.5" fill="none" stroke="#fff" stroke-width="1.5"/><path d="M7 3.2a3.8 3.8 0 0 1 0 7.6z" fill="#fff"/>"##
);
const PAUSED: &[u8] = glyph!(
    r##"<rect x="3.8" y="3" width="2.2" height="8" rx=".7" fill="#fff"/><rect x="8" y="3" width="2.2" height="8" rx=".7" fill="#fff"/>"##
);
const IDLE: &[u8] = glyph!(r##"<path d="M3.5 7h7" stroke="#fff" stroke-width="1.6" stroke-linecap="round"/>"##);
const DONE: &[u8] = cut!(
    r##"<circle cx="7" cy="7" r="6" fill="#fff"/>"##,
    r##"<path d="M4.4 7.2l1.8 1.8 3.5-3.6" fill="none" stroke="#000" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"##
);

#[cfg(test)]
mod tests {
    use loomfox_core::task_state::{Kind, TaskState};

    use super::Glyph;

    /// Every state has a shape of its own, as every state has a label.
    #[test]
    fn every_state_has_its_own_glyph() {
        let examples = [
            TaskState::Queued,
            TaskState::NoSession,
            TaskState::Working { detail: None },
            TaskState::NeedsYou { question: String::new(), since: 0 },
            TaskState::StoppedNoReport { since: 0, last_message: None },
            TaskState::Monitoring { commands: vec!["npm run dev".into()] },
            TaskState::Failed { why: "exit 1".into(), since: 0 },
            TaskState::Interrupted { since: 0 },
            TaskState::Unverified { since: 0, after_restart: false },
            TaskState::Unverified { since: 0, after_restart: true },
            TaskState::Review,
            TaskState::Done,
            TaskState::WaitingOnYou { reason: String::new() },
            TaskState::Unheard { since: 0 },
            TaskState::WaitingOn { on: "KTS-4".into() },
            TaskState::Paused { reason: None },
            TaskState::Idle,
        ];
        for kind in Kind::ALL {
            assert!(examples.iter().any(|state| state.kind() == kind), "no example of {kind:?}");
        }
        let glyphs: std::collections::HashSet<Glyph> = examples.iter().map(Glyph::of).collect();
        // Queued and no agent on it share the hollow circle, a task waiting on you takes the
        // question and nothing heard takes No update's; every other state has its own.
        assert_eq!(glyphs.len(), examples.len() - 3);
        assert_eq!(Glyph::of(&examples[12]), Glyph::NeedsYou);
        // Each glyph's word is its state's name.
        for state in &examples {
            let glyph = Glyph::of(state);
            match state {
                TaskState::NoSession => assert_eq!(glyph.word(), "Queued"),
                TaskState::StoppedNoReport { .. } => assert_eq!(glyph.word(), "Stopped"),
                state => assert_eq!(glyph.word(), state.name(), "{state:?}"),
            }
        }
        for glyph in glyphs {
            let svg = std::str::from_utf8(glyph.svg()).unwrap();
            assert!(svg.contains("<svg") || glyph == Glyph::Working, "{glyph:?}");
            assert!(!glyph.name().is_empty());
        }
    }
}
