//! Windows.

use std::path::Path;
use std::time::UNIX_EPOCH;

/// Windows can't stop a console program from outside the way SIGSTOP does.
pub fn pause_group(_pid: u32, _paused: bool) {}

pub fn entry_id(path: &Path) -> Option<(u64, u64)> {
    loomfox_core::platform::file_id(path).map(|id| (0, id as u64))
}

pub fn exe_id(path: &Path) -> Option<(u64, u64, u64, i64, i64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let id = loomfox_core::platform::file_id(path)? as u64;
    Some((0, id, meta.len(), modified.as_secs() as i64, i64::from(modified.subsec_nanos())))
}

pub fn trash_context() -> trash::TrashContext {
    trash::TrashContext::default()
}
