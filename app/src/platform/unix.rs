//! macOS and Linux.

use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub fn pause_group(pid: u32, paused: bool) {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return };
    if pid <= 1 {
        return;
    }
    // SAFETY: plain syscalls on a pid; no memory is shared.
    unsafe {
        let group = libc::getpgid(pid);
        if group != pid || group == libc::getpgrp() {
            return;
        }
        libc::killpg(group, if paused { libc::SIGSTOP } else { libc::SIGCONT });
    }
}

pub fn entry_id(path: &Path) -> Option<(u64, u64)> {
    std::fs::symlink_metadata(path).ok().map(|meta| (meta.dev(), meta.ino()))
}

pub fn exe_id(path: &Path) -> Option<(u64, u64, u64, i64, i64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino(), meta.size(), meta.mtime(), meta.mtime_nsec()))
}

pub fn trash_context() -> trash::TrashContext {
    #[allow(unused_mut)]
    let mut context = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        context.set_delete_method(DeleteMethod::NsFileManager);
    }
    context
}
