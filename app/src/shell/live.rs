//! Changes made outside the app show up in it: the Loomfox folder is watched (tasks, foxes,
//! projects, companies, and designs' records in the state folder), and the session host is asked for new sessions, so a task created and
//! an agent launched from the `loomfox` CLI appear as a sidebar row and a tab in it.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::Context;
use notify::{RecursiveMode, Watcher};

use super::Shell;

/// How often the app looks for folder changes (batched) and for new host sessions.
const TICK: Duration = Duration::from_millis(500);
const SESSIONS_EVERY: u32 = 3;
/// How often runs are settled against the host's word even when nothing seemed to change
/// (every 15s): a safety net under the watcher and the host's exits.
const SETTLE_EVERY: u32 = 30;
/// How often task states are worked out again from the clock alone (every 60s), so one that
/// goes quiet reads "No update in 1h" without a file changing.
const REDERIVE_EVERY: u32 = 120;

/// Whether a change at `path` can change what the app shows. The code in repositories and task
/// folders and git's files change all the time and don't. Session files (`sessions/*.jsonl`:
/// a turn ending, a question, an exit) and run records (`sessions/runs/*.toml`: a run ending)
/// do: the many writes of a busy session are batched into one reload per tick.
pub(super) fn relevant(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else { return false };
    let parts: Vec<&str> = rel.iter().filter_map(|part| part.to_str()).collect();
    if parts.contains(&".git") {
        return false;
    }
    let ext = |name: &str, ext: &str| Path::new(name).extension().is_some_and(|found| found == ext);
    match parts.iter().position(|part| *part == "projects") {
        // Inside a project: its task files, project.toml, session files and run records (and the
        // project folder itself).
        Some(ix) => match &parts[ix + 1..] {
            [] | [_] | [_, "project.toml"] | [_, "tasks", ..] => true,
            [_, "sessions", file] => ext(file, "jsonl"),
            [_, "sessions", "runs", file] => ext(file, "toml"),
            _ => false,
        },
        None => true,
    }
}

#[cfg(test)]
thread_local! {
    static NO_WATCHER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// For a test on this thread: the Loomfox folder isn't watched, so a change only shows when the
/// test reloads. The watcher's events come from the OS on its own thread, at a time no test
/// controls; a test counting draws must not see a refresh it didn't ask for.
#[cfg(test)]
pub(in crate::shell) fn no_watcher_on_this_thread() {
    NO_WATCHER.with(|off| off.set(true));
}

#[cfg(test)]
fn watching() -> bool {
    !NO_WATCHER.with(std::cell::Cell::get)
}

#[cfg(not(test))]
fn watching() -> bool {
    true
}

impl Shell {
    /// Task states again from the clock, without a reload; redrawn while any run is listed, as
    /// its "No update in 1h" and "Interrupted 2h ago" read the clock too.
    fn rederive(&mut self, cx: &mut Context<Self>) {
        let changed = crate::data::rederive(&mut self.companies);
        if changed || self.companies.iter().any(|company| !company.home.runs.is_empty()) {
            cx.notify();
        }
    }

    pub(super) fn follow_changes(&mut self, cx: &mut Context<Self>) {
        let dirty = Arc::new(AtomicBool::new(false));
        if let Some(root) = self.root.clone().filter(|_| watching()) {
            let flag = dirty.clone();
            let watch_root = root.clone();
            // Designs' records (comments, a bot's reply the session host wrote) are kept in the
            // state folder, not under the root: watched too, by their real path as events say it.
            let records = loomfox_core::design::records::dir().and_then(|dir| {
                std::fs::create_dir_all(&dir).ok()?;
                std::fs::canonicalize(&dir).ok()
            });
            let watch_records = records.clone();
            let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if let Ok(event) = event
                    && event.paths.iter().any(|path| relevant(&watch_root, path) || watch_records.as_ref().is_some_and(|dir| path.starts_with(dir)))
                {
                    flag.store(true, Ordering::Relaxed);
                }
            });
            match watcher {
                Ok(mut watcher) => match watcher.watch(&root, RecursiveMode::Recursive) {
                    Ok(()) => {
                        if let Some(dir) = &records
                            && let Err(error) = watcher.watch(dir, RecursiveMode::Recursive)
                        {
                            eprintln!("loomfox: not watching {} ({error})", dir.display());
                        }
                        self._watcher = Some(watcher);
                    },
                    Err(error) => eprintln!("loomfox: not watching {} ({error})", root.display()),
                },
                Err(error) => eprintln!("loomfox: no folder watcher ({error})"),
            }
        }
        cx.spawn(async move |this, cx| {
            let mut tick = 0u32;
            loop {
                cx.background_executor().timer(TICK).await;
                tick = tick.wrapping_add(1);
                if this.update(cx, |this, cx| this.watch_sessions(cx)).is_err() {
                    return;
                }
                if dirty.swap(false, Ordering::Relaxed) && this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    return;
                }
                if tick.is_multiple_of(REDERIVE_EVERY) && this.update(cx, |this, cx| this.rederive(cx)).is_err() {
                    return;
                }
                if !tick.is_multiple_of(SESSIONS_EVERY) {
                    continue;
                }
                // The host, connected again (and started again) if it went away. Connecting may
                // wait for a new host to listen: off the UI thread.
                let listed = cx
                    .background_executor()
                    .spawn(async move {
                        let host = crate::host::shared()?;
                        let stale = crate::host::upgrade::stale(&host);
                        let list = host.list();
                        let quiet = list.as_ref().is_ok_and(|listed| crate::host::upgrade::quiet(listed));
                        Some((host.host_pid, crate::host::generation(), list, (stale, quiet)))
                    })
                    .await;
                let gone = this
                    .update(cx, |this, cx| {
                        let Some((pid, generation, Ok(sessions), (stale, quiet))) = listed else {
                            // No word from the host: what it runs is unknown, not what it last
                            // said. Its sessions go Unknown, then Unreachable (see data.rs).
                            // Re-derived each time (it reads no file), so Unknown turns Unreachable
                            // once its grace is up, not at the next minute's re-derive.
                            crate::data::host_unknown();
                            if crate::data::rederive(&mut this.companies) {
                                cx.notify();
                            }
                            if tick.is_multiple_of(SETTLE_EVERY) {
                                this.settle_runs(cx);
                            }
                            return;
                        };
                        // A program the host stopped running changes where its task stands.
                        let changed = crate::data::set_host_sessions(&sessions);
                        // A new host (the old one went away): the runs the old one took with it
                        // are settled against this one's list.
                        let reconnected = std::mem::replace(&mut this.host_generation, generation) != generation;
                        if reconnected {
                            // Only sessions a tab still shows stay seen: one whose tab lost
                            // its connection (the same host, still running it) is shown again.
                            let held: std::collections::HashSet<(u32, u64)> = this
                                .tab_sets
                                .values()
                                .flat_map(|set| set.tabs())
                                .filter_map(|tab| tab.terminal())
                                .filter_map(|view| view.read(cx).exit().is_none().then(|| view.read(cx).host_key()).flatten())
                                .collect();
                            this.seen_sessions.retain(|key| held.contains(key));
                            // What went with the old host waits in place, to resume on this one
                            // when opened.
                            this.recover_lost(cx);
                        }
                        let new = sessions.iter().any(|info| !this.seen_sessions.contains(&(pid, info.id)));
                        if changed || reconnected || tick.is_multiple_of(SETTLE_EVERY) {
                            this.settle_runs(cx);
                        }
                        if changed && !new {
                            this.refresh(cx);
                        }
                        if new {
                            // Its task row may be new too.
                            this.refresh(cx);
                        }
                        // Every listed session is settled (an exited one forgotten, one whose
                        // folder went killed), and the new ones shown.
                        if this.pick_up(sessions, false, cx) || new {
                            cx.notify();
                        }
                        // A host of another build: swapped once nothing is working or asking.
                        this.note_host_build(pid, stale, quiet, cx);
                    })
                    .is_err();
                if gone {
                    return;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::relevant;

    #[test]
    fn only_changes_that_show_count() {
        let root = Path::new("/l");
        let project = "/l/globes/demo/companies/kitsune_studio/projects/booking";
        for path in [
            "/l/globes/demo/companies/kitsune_studio/company.toml".to_string(),
            "/l/globes/demo/companies/kitsune_studio/foxes/ren/fox.toml".into(),
            "/l/globes/demo/companies/kitsune_studio/projects/payments".into(),
            format!("{project}/project.toml"),
            format!("{project}/tasks/5-add-sms-reminders.md"),
        ] {
            assert!(relevant(root, Path::new(&path)), "{path}");
        }
        // A session's file and its run's record: a turn, a question, an exit, an end.
        for path in [format!("{project}/sessions/2026-12-04-101500-a1b2c3.jsonl"), format!("{project}/sessions/runs/4.toml")] {
            assert!(relevant(root, Path::new(&path)), "{path}");
        }
        for path in [
            format!("{project}/repo/src/server.js"),
            format!("{project}/work/5-add-sms-reminders/reminders.js"),
            format!("{project}/sessions/runs/4.memory-base.md"),
            format!("{project}/sessions/2026-12-04-101500-a1b2c3.jsonl.prompt"),
            format!("{project}/worktrees/kit-booking-calendar/calendar.js"),
            "/l/globes/demo/companies/kitsune_studio/foxes/ren/.git/index".into(),
            "/elsewhere/project.toml".into(),
        ] {
            assert!(!relevant(root, Path::new(&path)), "{path}");
        }
    }
}
