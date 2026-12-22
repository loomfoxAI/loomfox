//! Agent sessions: a fox running a CLI agent (Claude Code, Codex, ...) on a worktree.
//!
//! The app runs each session in a PTY through `loomfox-term`. This crate has the agents it can
//! start ([`catalog`]), the session record format ([`session`]) and the hook mode agents report
//! their state through ([`hook`]).

pub mod catalog;
pub mod devin;
pub mod devin_cloud;
pub mod front;
pub mod hook;
pub mod jobs;
pub mod mcp;
pub mod plugins;
pub mod session;

/// Where a session stands, in the order the UI sorts them: what needs you first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    /// Waiting on a person: a question, a permission prompt, a review.
    NeedsYou,
    /// It failed: the program ended with an error or a signal, or the agent said its turn
    /// failed (Claude Code's `StopFailure` hook, an OSC 7501 `error` report).
    Failed,
    /// The agent is running.
    Working,
    /// Finished and ready to look at.
    Ready,
    /// Nothing happening.
    Idle,
}

impl SessionStatus {
    /// From the process alone: running is working, a clean exit is ready, anything else
    /// (a failure, a signal) failed. `exit` is `None` while running and `Some(code)` after,
    /// with `code` `None` when a signal ended it.
    pub fn from_exit(exit: Option<Option<i32>>) -> Self {
        match exit {
            None => SessionStatus::Working,
            Some(Some(0)) => SessionStatus::Ready,
            Some(_) => SessionStatus::Failed,
        }
    }

    /// What a tab shows. The process exit wins (0 is ready, anything else failed). While it
    /// runs, the agent's latest reported status counts; without one, a shell sitting at a
    /// prompt is idle and an agent is working.
    pub fn effective(is_shell: bool, reported: Option<SessionStatus>, exit: Option<Option<i32>>) -> Self {
        if exit.is_some() {
            return Self::from_exit(exit);
        }
        match reported {
            Some(status) => status,
            None if is_shell => SessionStatus::Idle,
            None => SessionStatus::Working,
        }
    }

    /// The status a worktree shows for its sessions: the most urgent one, idle with none.
    pub fn most_urgent(statuses: impl IntoIterator<Item = SessionStatus>) -> Self {
        statuses.into_iter().min().unwrap_or(SessionStatus::Idle)
    }

    /// Wants a person to look: needs you, or failed.
    pub fn needs_attention(self) -> bool {
        matches!(self, SessionStatus::NeedsYou | SessionStatus::Failed)
    }

    pub fn label(self) -> &'static str {
        match self {
            SessionStatus::NeedsYou => "needs you",
            SessionStatus::Failed => "failed",
            SessionStatus::Working => "working",
            SessionStatus::Ready => "ready",
            SessionStatus::Idle => "idle",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_sort_needs_you_first() {
        use SessionStatus::*;
        let mut statuses = [Idle, Ready, Failed, NeedsYou, Working];
        statuses.sort();
        assert_eq!(statuses, [NeedsYou, Failed, Working, Ready, Idle]);
        assert!(NeedsYou.needs_attention() && Failed.needs_attention());
        assert!(!Working.needs_attention() && !Ready.needs_attention() && !Idle.needs_attention());
    }

    #[test]
    fn status_from_process_exit() {
        assert_eq!(SessionStatus::from_exit(None), SessionStatus::Working);
        assert_eq!(SessionStatus::from_exit(Some(Some(0))), SessionStatus::Ready);
        assert_eq!(SessionStatus::from_exit(Some(Some(127))), SessionStatus::Failed);
        assert_eq!(SessionStatus::from_exit(Some(None)), SessionStatus::Failed);
    }

    #[test]
    fn effective_status_precedence() {
        use SessionStatus::*;
        assert_eq!(SessionStatus::effective(true, None, None), Idle);
        assert_eq!(SessionStatus::effective(false, None, None), Working);
        assert_eq!(SessionStatus::effective(false, Some(NeedsYou), None), NeedsYou);
        assert_eq!(SessionStatus::effective(false, Some(Ready), None), Ready);
        // The process exit beats whatever the agent said last.
        assert_eq!(SessionStatus::effective(false, Some(Working), Some(Some(0))), Ready);
        assert_eq!(SessionStatus::effective(false, Some(Ready), Some(Some(1))), Failed);
        assert_eq!(SessionStatus::effective(true, None, Some(None)), Failed);
    }

    #[test]
    fn statuses_serialize_snake_case() {
        assert_eq!(serde_json::to_string(&SessionStatus::NeedsYou).unwrap(), "\"needs_you\"");
        assert_eq!(serde_json::to_string(&SessionStatus::Failed).unwrap(), "\"failed\"");
    }

    #[test]
    fn most_urgent_status_wins() {
        let statuses = [SessionStatus::Ready, SessionStatus::Working, SessionStatus::NeedsYou];
        assert_eq!(SessionStatus::most_urgent(statuses), SessionStatus::NeedsYou);
        assert_eq!(SessionStatus::most_urgent([]), SessionStatus::Idle);
    }
}

#[cfg(test)]
mod testenv {
    #[test]
    fn tests_never_use_your_home_folder() {
        loomfox_testenv::assert_isolated();
    }
}
