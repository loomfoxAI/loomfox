//! The host's sessions held against what they belong to, so nothing it lists outlives its
//! session: an exited program is recorded as ended and forgotten, a program whose folder is gone
//! is ended and killed. The app runs this on the sessions it picks up as tabs. Ending is not
//! closing: the session file keeps its last state, and the app keeps a row you hadn't closed
//! (`restore_saved`), as it ended, until you press Close.

use std::path::{Path, PathBuf};

use loomfox_core::run_end::{self, How, LiveSet};

use crate::Info;
use crate::client::Host;

/// The session files of `sessions`' running programs.
pub fn live_set(sessions: &[Info]) -> LiveSet {
    LiveSet::new(live_files(sessions))
}

/// The session files of `sessions`' running programs, as listed.
pub fn live_files(sessions: &[Info]) -> Vec<PathBuf> {
    sessions.iter().filter(|info| info.exited.is_none()).filter_map(|info| info.meta["session"].as_str().map(PathBuf::from)).collect()
}

/// Settles `sessions` (as the host listed them) and returns those that still stand: running,
/// in a folder that is there. One whose program exited has its end recorded (as the host did
/// when it exited; this changes nothing then) and is forgotten in the host. A running one whose
/// folder is gone (its task merged, its project removed or trashed) is ended "folder gone"
/// (never "closed", so it keeps the state it last reported), then killed: nothing runs or
/// starts again in a folder that is gone.
pub fn settle(host: &Host, sessions: Vec<Info>) -> Vec<Info> {
    sessions
        .into_iter()
        .filter(|info| {
            let file = info.meta["session"].as_str().map(Path::new);
            if let Some(code) = info.exited {
                if let Some(file) = file {
                    run_end::end_session(file, How::Exited(code));
                }
                let _ = host.kill_session(info.id);
                return false;
            }
            let folder = info.meta["worktree"].as_str().map(Path::new);
            if folder.is_some_and(|folder| !folder.is_dir()) {
                if let Some(file) = file {
                    run_end::end_session(file, How::FolderGone);
                }
                let _ = host.kill_session(info.id);
                return false;
            }
            true
        })
        .collect()
}
