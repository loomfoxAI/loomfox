//! Terminal tabs that outlive their programs and the session host. Every terminal tab you
//! haven't closed is kept (`UiState::open_sessions`, by its session file): its row stays, with
//! its final state, until you press Close. A tab whose program went with the host (killed, a
//! logout, a reboot, an update's swap) waits in its place, idle, with nothing running; when you
//! open it (its row, its tab, a click or a key in it) it starts again on the host answering now
//! ([`loomfox_host::recover`]): the same session and run, its agent resuming its own
//! conversation, no prompt sent. Nothing here starts a new run or a session you closed. A row
//! whose folder went (its task merged) keeps its sessions too, each as it ended: none can resume
//! in a folder that is gone.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{AnyElement, App, AppContext, Context, Entity, div, prelude::*, px};
use loomfox_term::GridSize;

use crate::shell::Shell;
use crate::shell::organisms::terminal_view::{Launch, TerminalView};
use crate::tokens::brand;
use crate::tokens::theme::Theme;

impl Shell {
    /// Saves which session file each row's terminal tabs show, when that changed.
    pub(in crate::shell) fn save_open_sessions(&mut self, cx: &App) {
        let mut open: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (path, layout) in &self.tab_sets {
            let files: Vec<String> = layout
                .tabs()
                .filter_map(|tab| tab.terminal())
                .filter_map(|view| view.read(cx).session_path().map(|file| file.to_string_lossy().into_owned()))
                .collect();
            if !files.is_empty() {
                open.insert(path.to_string_lossy().into_owned(), files);
            }
        }
        if open != self.projects.state.open_sessions {
            self.projects.state.open_sessions = open;
            self.projects.state.save();
        }
    }

    /// Every terminal tab whose program went with the host that ran it waits in its place,
    /// idle, until you open it. Run when a new host answers.
    pub(in crate::shell) fn recover_lost(&mut self, cx: &mut Context<Self>) {
        let Some(host) = crate::host::shared() else { return };
        let Ok(listed) = host.list() else { return };
        let lost: Vec<Entity<TerminalView>> = self
            .tab_sets
            .values()
            .flat_map(|layout| layout.tabs())
            .filter_map(|tab| tab.terminal())
            .filter(|view| {
                let view = view.read(cx);
                let elsewhere = view.host_key().is_some_and(|(pid, _)| pid != host.host_pid);
                view.lost_with_host()
                    && elsewhere
                    && view.session_path().is_some_and(|file| loomfox_host::recover::to_recover(file, &listed))
            })
            .cloned()
            .collect();
        for view in lost {
            view.update(cx, |view, cx| view.wait_to_resume(cx));
        }
        cx.notify();
    }

    /// Starts again the session the waiting tab `view` shows, on the host answering now, when
    /// you open it. One the host runs now, or that ended otherwise meanwhile, isn't started.
    pub(in crate::shell) fn resume_waiting(&mut self, view: &Entity<TerminalView>, cx: &mut Context<Self>) {
        let Some(file) = view.read(cx).is_waiting().then(|| view.read(cx).session_path().map(Path::to_path_buf)).flatten() else {
            return;
        };
        let Some(host) = crate::host::shared() else { return };
        let Ok(listed) = host.list() else { return };
        if !loomfox_host::recover::lost_with_host(&file) {
            let why = t!("term.session_ended").into_owned();
            view.update(cx, |view, cx| view.resume_failed(why, cx));
            return;
        }
        if !loomfox_host::recover::to_recover(&file, &listed) {
            return;
        }
        match loomfox_host::recover::respawn(&host, &file, &self.agents.specs, GridSize::default()) {
            Ok((terminal, info, _)) => {
                // Not ended again by a settle before the host next lists it.
                crate::data::host_session_started(&file);
                // The host's new session is this tab's, never a second tab of its own.
                self.seen_sessions.insert((host.host_pid, info.id));
                view.update(cx, |view, cx| view.resume_with(&host, terminal, &info, cx));
            },
            // Resumed meanwhile by its bot's mail or a wake (`pick_up` shows it in this tab), or
            // being resumed elsewhere right now: the tab waits as it was.
            Err(why) if why == loomfox_host::recover::RUNS_AGAIN || why == loomfox_host::recover::BUSY => {},
            Err(why) => {
                eprintln!("loomfox: {} wasn't started again: {why}", file.display());
                view.update(cx, |view, cx| view.resume_failed(why, cx));
            },
        }
        cx.notify();
    }

    /// A session the host runs again that a tab here waits for (its bot got mail or a wake, and
    /// it was resumed in place): that tab shows it, never a second tab. Whether one did.
    pub(in crate::shell) fn adopt_waiting(
        &mut self,
        host: &std::sync::Arc<crate::host::client::Host>,
        info: &crate::host::Info,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(file) = info.meta["session"].as_str().map(|file| canonical(Path::new(file))) else { return false };
        let waiting = self
            .tab_sets
            .values()
            .flat_map(|layout| layout.tabs())
            .filter_map(|tab| tab.terminal())
            .find(|view| view.read(cx).is_waiting() && view.read(cx).session_path().is_some_and(|path| canonical(path) == file))
            .cloned();
        let Some(view) = waiting else { return false };
        match host.attach(info) {
            Ok(terminal) => {
                // Not ended again by a settle before the host next lists it.
                crate::data::host_session_started(&file);
                view.update(cx, |view, cx| view.resume_with(host, terminal, info, cx))
            },
            Err(error) => {
                let name = info.meta["name"].as_str().unwrap_or(&info.program);
                let why = t!("term.could_not_show", name = name, error = error).into_owned();
                view.update(cx, |view, cx| view.resume_failed(why, cx))
            },
        }
        cx.notify();
        true
    }

    /// At start, after the tabs the host still runs are shown: the other tabs you hadn't closed.
    /// One whose program went with the host waits in its place, idle, until you open it; one
    /// whose program ended shows how it ended, until you close it.
    pub(in crate::shell) fn restore_saved(&mut self, cx: &mut Context<Self>) {
        let Some(host) = crate::host::shared() else { return };
        // What the host runs is shown by `pick_up`, never started again: without its word,
        // nothing is.
        let Ok(listed) = host.list() else { return };
        let shown: HashSet<PathBuf> = self
            .tab_sets
            .values()
            .flat_map(|layout| layout.tabs())
            .filter_map(|tab| tab.terminal())
            .filter_map(|view| view.read(cx).session_path().map(canonical))
            .collect();
        let rows: HashSet<PathBuf> =
            self.companies.iter().flat_map(|company| company.task_rows().map(|row| row.path.clone())).collect();
        for (row, files) in self.projects.state.open_sessions.clone() {
            let path = PathBuf::from(row);
            let is_row = rows.contains(&path);
            for file in files.iter().map(PathBuf::from) {
                if shown.contains(&canonical(&file)) {
                    continue;
                }
                let Some(session) = loomfox_core::usage::read_session(&file, "") else { continue };
                let waits = match saved_in(&path, is_row, &file, &session, &listed) {
                    Saved::Skip => continue,
                    Saved::Waits => true,
                    Saved::Ended => false,
                };
                let launch = crate::shell::launch_of(Some(session.agent.as_str()), None);
                let fox = session.fox.clone().filter(|fox| !fox.is_empty());
                let name = match &launch {
                    Launch::Agent(spec) => spec.name.clone(),
                    Launch::Shell => "Terminal".to_string(),
                };
                let mono = self.mono.clone();
                let view = if waits {
                    cx.new(|cx| TerminalView::waiting(file.clone(), launch, name, mono, cx))
                } else {
                    let why = ended_line(&session);
                    cx.new(|cx| TerminalView::ended(file.clone(), launch, name, why, mono, cx))
                };
                self.add_terminal_tab(&path, view, fox, cx);
            }
        }
    }

    /// The host's word on its build, each time it lists its sessions: one of another build is
    /// swapped once nothing is working or asking, and until then the status bar offers it.
    /// `quiet`: by the host's own list, nothing it runs is working or asking
    /// ([`loomfox_host::upgrade::quiet`]); the app's view of its sessions must agree.
    pub(in crate::shell) fn note_host_build(&mut self, pid: u32, stale: bool, quiet: bool, cx: &mut Context<Self>) {
        let stale = (stale && !self.host_swapped).then_some(pid);
        if std::mem::replace(&mut self.stale_host, stale) != stale {
            cx.notify();
        }
        if stale.is_some() && quiet && crate::data::all_quiet(&self.companies) {
            self.swap_host(cx);
        }
    }

    /// Stops the stale host (off the UI thread: it can take [`STOP_GRACE`]); the next look at
    /// the host starts one of this build, and what went with the old one starts again in place
    /// ([`Self::recover_lost`]).
    ///
    /// [`STOP_GRACE`]: loomfox_host::upgrade::STOP_GRACE
    pub(in crate::shell) fn swap_host(&mut self, cx: &mut Context<Self>) {
        if self.stale_host.take().is_none() || self.host_swapped {
            return;
        }
        self.host_swapped = true;
        cx.notify();
        cx.background_executor()
            .spawn(async move {
                let (Some(dir), Some(host)) = (crate::host::dir(), crate::host::shared()) else { return };
                match loomfox_host::upgrade::retire(&dir, &host, loomfox_host::upgrade::STOP_GRACE) {
                    Ok(how) => eprintln!("loomfox: session host {} of build {:?} stopped ({how:?})", host.host_pid, host.build),
                    Err(error) => eprintln!("loomfox: the session host wasn't swapped ({error})"),
                }
            })
            .detach();
    }

    /// "Finish update: sessions resume when opened": the host is of another build and something
    /// is working or asking, so it waits; a click swaps it now, and what it ran waits in place.
    pub(in crate::shell) fn restart_chip(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.stale_host?;
        Some(
            div()
                .id("restart-sessions-chip")
                .flex_none()
                .flex()
                .items_center()
                .px_2()
                .h(px(22.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|style| style.bg(brand::panel_raised()))
                .text_color(theme.foreground)
                .child(t!("term.finish_update"))
                .on_click(cx.listener(|this, _, _, cx| this.swap_host(cx)))
                .into_any_element(),
        )
    }
}

/// What a tab you hadn't closed, that the host doesn't show, comes back as at start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Saved {
    /// One you closed, or one the host runs (`pick_up` shows that): no tab here.
    Skip,
    /// Its program went with the host: idle, until you open it.
    Waits,
    /// Its program ended: how, until you close it.
    Ended,
}

/// [`saved_as`] for a tab of row `row` (`is_row`: a company still lists it). A row whose folder
/// went while it is still a row (its task merged) keeps its sessions as they ended, each Ended
/// whatever its file says last (a host killed mid-turn left no exit line), never Waits: nothing
/// starts in a folder that is gone. A folder no company lists any more (its project removed):
/// no tab.
fn saved_in(row: &Path, is_row: bool, file: &Path, session: &loomfox_core::usage::Session, listed: &[crate::host::Info]) -> Saved {
    if !row.is_dir() && !is_row {
        return Saved::Skip;
    }
    // Where its program ran: its own folder, else the row's (an older file names none).
    let folder = session.worktree.as_deref().unwrap_or(row);
    if folder.is_dir() {
        saved_as(file, session, listed)
    } else if session.closed {
        Saved::Skip
    } else {
        Saved::Ended
    }
}

fn saved_as(file: &Path, session: &loomfox_core::usage::Session, listed: &[crate::host::Info]) -> Saved {
    let lost = loomfox_host::recover::to_recover(file, listed);
    if session.closed || (loomfox_core::run_end::exit_line(file).is_none() && !lost) {
        Saved::Skip
    } else if lost {
        Saved::Waits
    } else {
        Saved::Ended
    }
}

/// How a session ended, in a tab's words: "exited with code 2", "finished".
/// How a session that won't resume ended, and what to do with its tab.
fn ended_line(session: &loomfox_core::usage::Session) -> String {
    match session.exit_code {
        Some(0) | None if session.exited => t!("term.session_finished").into_owned(),
        Some(code) => t!("term.session_exited", code = code).into_owned(),
        None => t!("term.session_ended").into_owned(),
    }
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use serde_json::{Value, json};

    /// A session file for a tab in `dir`'s `repo` folder, with `start` (its agent) then `more`.
    fn session_file(dir: &Path, agent: &str, more: &[Value]) -> PathBuf {
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let file = dir.join("sessions").join("2026-12-16-101500-7dcf40.jsonl");
        let conversation = "c1b1655d-422d-4fba-9721-7b6a0b21bf37";
        let mut lines = vec![
            json!({"ts": "2026-12-16T10:15:00Z", "event": "start", "session": "2026-12-16-101500-7dcf40", "agent": agent,
                "fox": null, "company": "Kitsune Studio", "project": "forge", "task": null,
                "worktree": repo.to_string_lossy(), "cmd": format!("'{agent}' --settings '{{}}'")}),
            json!({"ts": "2026-12-16T10:15:01Z", "event": "transcript", "path": format!("/p/{conversation}.jsonl")}),
            json!({"ts": "2026-12-16T10:20:00Z", "event": "status", "status": "working", "detail": "UserPromptSubmit"}),
        ];
        lines.extend(more.iter().cloned());
        std::fs::write(&file, lines.iter().map(|line| format!("{line}\n")).collect::<String>()).unwrap();
        file
    }

    fn host_lost() -> Value {
        json!({"ts": "2026-12-16T11:00:00Z", "event": "exit", "code": null, "how": "host_lost"})
    }

    /// What the host answering now runs: `file`'s session, still going.
    fn running(file: &Path) -> crate::host::Info {
        crate::host::Info {
            id: 7,
            pid: 4242,
            program: "claude".into(),
            size: GridSize::default(),
            exited: None,
            meta: json!({"session": file.to_string_lossy()}),
            input_idle_ms: None,
            last_input_ms: None,
            draft: None,
            sent_ms: None,
            at_trust: false,
        }
    }

    fn saved(file: &Path, listed: &[crate::host::Info]) -> Saved {
        saved_as(file, &loomfox_core::usage::read_session(file, "").unwrap(), listed)
    }

    /// Quit, then the host goes too (killed with SIGKILL: no exit line; stopped with SIGTERM,
    /// a logout or an update's swap: "host lost"), then Loomfox opens: each row comes back,
    /// waiting, its agent's resume ready (`--resume` and its conversation) and nothing started.
    /// One you closed doesn't come back; one the new host runs is shown by it, never twice;
    /// one that ended by itself shows how.
    #[test]
    fn rows_lost_with_the_host_come_back_waiting_to_resume_their_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let killed = session_file(&dir.path().join("killed"), "claude", &[]);
        let stopped = session_file(&dir.path().join("stopped"), "claude", &[host_lost()]);
        for file in [&killed, &stopped] {
            assert_eq!(saved(file, &[]), Saved::Waits, "{}", file.display());
            let plan = loomfox_host::recover::plan(file, &loomfox_agents::catalog::builtins()).unwrap();
            assert!(plan.restored, "resumes its own conversation, not a fresh run");
            assert_eq!(plan.plan.args[..2], ["--resume".to_string(), "c1b1655d-422d-4fba-9721-7b6a0b21bf37".to_string()]);
            // Deciding started nothing: the file still ends as the host left it.
            assert!(!std::fs::read_to_string(file).unwrap().contains("\"resumed\""));
        }
        assert_eq!(saved(&killed, &[running(&killed)]), Saved::Skip, "the host runs it: shown by pick_up");
        // The settle at start ends the killed one's run as the host's loss: still waiting.
        loomfox_core::run_end::end_session(&killed, loomfox_core::run_end::How::HostLost);
        assert!(loomfox_host::recover::lost_with_host(&killed));
        assert_eq!(saved(&killed, &[]), Saved::Waits);

        let shell = session_file(&dir.path().join("shell"), "shell", &[host_lost()]);
        assert_eq!(saved(&shell, &[]), Saved::Waits);
        let plan = loomfox_host::recover::plan(&shell, &[]).unwrap();
        assert_eq!(plan.plan.spec.cwd, dir.path().join("shell").join("repo").canonicalize().unwrap(), "a shell comes back in its folder");

        let closed = session_file(&dir.path().join("closed"), "claude", &[json!({"ts": "2026-12-16T10:30:00Z", "event": "closed"})]);
        assert_eq!(saved(&closed, &[]), Saved::Skip);
        let done = session_file(&dir.path().join("done"), "claude", &[json!({"ts": "2026-12-16T10:30:00Z", "event": "exit", "code": 0})]);
        assert_eq!(saved(&done, &[]), Saved::Ended);
    }

    /// A task merged (its worktree removed), then Loomfox quits and opens again: each of its
    /// sessions comes back as it ended (Done), never waiting to resume nor skipped, whether its
    /// program exited, the host ended it "folder gone", or the host was killed with it (no exit
    /// line). Only Close takes it away; a folder no company lists any more brings nothing back.
    #[test]
    fn rows_of_a_merged_task_come_back_as_they_ended() {
        let dir = tempfile::tempdir().unwrap();
        let ready = json!({"ts": "2026-12-16T10:25:00Z", "event": "status", "status": "ready", "detail": "Stop"});
        let exited = session_file(&dir.path().join("exited"), "claude", &[ready.clone(), json!({"ts": "2026-12-16T10:30:00Z", "event": "exit", "code": 0})]);
        let ended = session_file(
            &dir.path().join("ended"),
            "claude",
            &[ready.clone(), json!({"ts": "2026-12-16T10:30:00Z", "event": "exit", "code": null, "how": "folder_gone"})],
        );
        let killed = session_file(&dir.path().join("killed"), "claude", std::slice::from_ref(&ready));
        let lost = session_file(&dir.path().join("lost"), "claude", &[ready.clone(), host_lost()]);
        let closed = session_file(&dir.path().join("closed"), "claude", &[ready, json!({"ts": "2026-12-16T10:30:00Z", "event": "closed"})]);
        let row = |file: &Path| file.parent().unwrap().parent().unwrap().join("repo");
        for file in [&exited, &ended, &killed, &lost, &closed] {
            std::fs::remove_dir_all(row(file)).unwrap();
        }
        let in_row = |file: &Path, is_row: bool| saved_in(&row(file), is_row, file, &loomfox_core::usage::read_session(file, "").unwrap(), &[]);
        for file in [&exited, &ended, &killed, &lost] {
            assert_eq!(in_row(file, true), Saved::Ended, "{}", file.display());
            assert!(!loomfox_host::recover::lost_with_host(file), "never resumed in a folder that is gone: {}", file.display());
            let session = loomfox_core::usage::read_session(file, "").unwrap();
            let facts = loomfox_core::task_state::SessionFacts {
                session: &session,
                liveness: loomfox_core::task_state::Liveness::Gone,
                open_jobs: Vec::new(),
                turn_runs: None,
            };
            let state = loomfox_core::task_state::of_session(&facts, 0, session.last + 3600);
            assert_eq!(state, loomfox_core::task_state::TaskState::Done, "keeps its last state: {}", file.display());
            assert_eq!(in_row(file, false), Saved::Skip, "its project is gone: {}", file.display());
        }
        assert_eq!(in_row(&closed, true), Saved::Skip, "one you closed doesn't come back");
    }

    /// A waiting tab reads as idle with nothing running; a key in it asks to resume (the Shell
    /// starts it then), and nothing else does.
    #[gpui::test]
    fn a_waiting_tab_is_idle_and_resumes_only_when_opened(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = session_file(dir.path(), "claude", &[host_lost()]);
        let launch = crate::shell::launch_of(Some("claude"), None);
        let (view, cx) = cx.add_window_view(|_, cx| TerminalView::waiting(file.clone(), launch, "Claude Code".into(), "".into(), cx));
        let asked = std::rc::Rc::new(std::cell::Cell::new(0));
        let heard = asked.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, _: &crate::shell::organisms::terminal_view::Resume, _| heard.set(heard.get() + 1)).detach()
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(view.is_waiting());
            assert_eq!((view.status(), view.exit(), view.lost_with_host()), (loomfox_agents::SessionStatus::Idle, None, false));
            let (glyph, words) = crate::shell::organisms::code_sidebar::session_face(None, view.status(), view.exit(), None, None, false, 0);
            assert_eq!((glyph, words.as_str()), (crate::shell::atoms::glyphs::Glyph::Idle, "Idle"));
        });
        assert_eq!(asked.get(), 0, "shown is not opened");
        cx.update(|window, cx| window.focus(&gpui::Focusable::focus_handle(view.read(cx), cx), cx));
        cx.simulate_keystrokes("a");
        assert_eq!(asked.get(), 1);
        assert!(view.read_with(cx, |view, _| view.is_waiting()), "the Shell starts it, not the tab");
    }
}
