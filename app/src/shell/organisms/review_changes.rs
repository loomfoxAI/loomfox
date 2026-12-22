//! What the right panel and Review changes know about a worktree's work, read off the UI thread:
//! its changes against its base (files, lines, +/−), its uncommitted files, its checks, and the
//! actions on them (commit, ask the bot to commit, request changes, merge).
//!
//! The centre shows Review changes in place of the tabs while it is on for a worktree:
//! [`Shell::review_active`], [`Shell::toggle_review`] and [`Shell::review_body`] are what the
//! centre calls; [`Shell::diff_totals`] gives the header its +/−.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, Entity, Focusable, Window, prelude::*};
use loomfox_core::checks::{Check, Outcome};
use loomfox_core::review::ReviewFile;

use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::organisms::diff_view::{DiffEvent, DiffView, Mode, Summary};
use crate::tabs::Tab;
use crate::ui::input::TextInput;

/// How old a worktree's reading may get before it is read again.
const STALE: Duration = Duration::from_secs(5);
/// How long one check may run.
const CHECK_TIMEOUT: Duration = Duration::from_secs(600);

/// One worktree, as last read.
#[derive(Clone, Default)]
pub(in crate::shell) struct Work {
    /// The branch it is compared with.
    pub base: String,
    /// Its changes against `base`, committed or not, new files included.
    pub files: Vec<ReviewFile>,
    /// Uncommitted files and their letters (`M`, `A`, `D`, `U`).
    pub changes: Vec<(char, String)>,
    /// Commits on its branch not on `base`.
    pub ahead: Option<usize>,
    /// The bot's done report, if it left one.
    pub report: Option<String>,
    pub error: Option<String>,
    /// Why its uncommitted files couldn't be read (git status failed).
    pub changes_error: Option<String>,
    /// Where it stood when read: HEAD's commit and the tree of its working files. Merge
    /// acts on that reading only, never on a worktree that moved since.
    pub at: Option<Spot>,
    /// For a task's worktree: what merging `at` puts on its base ([`loomfox_core::task::merge_shown`]),
    /// which `files` shows. Merge goes ahead only on this, and only if it reads the same again.
    pub shown: Option<loomfox_core::task::MergeShown>,
}

/// A worktree's HEAD commit and the tree its working files make: what Merge binds to.
pub(in crate::shell) type Spot = loomfox_core::task::Reviewed;

/// Where `dir` stands now. Off the UI thread: it runs git. Any part it can't read is an error,
/// and an error refuses Merge.
pub(in crate::shell) fn spot_now(dir: &Path) -> Result<Spot, String> {
    let head = loomfox_core::git::head(dir).ok_or_else(|| format!("Couldn't read HEAD in {}.", dir.display()))?;
    Ok(Spot { head, tree: loomfox_core::git::work_tree_id(dir)? })
}

/// Merge binds to a reading only if it read cleanly (no diff or status error) and nothing
/// moved while it was taken (`after`: where the worktree stood once it was read).
pub(in crate::shell) fn settle_spot(work: &mut Work, after: Option<Spot>) {
    if work.error.is_some() || work.changes_error.is_some() || work.at != after {
        work.at = None;
        work.shown = None;
    }
}

/// Why Merge may not go ahead on what was shown: nothing read yet, or the worktree moved since.
pub(in crate::shell) fn merge_refusal(shown: Option<&Spot>, now: Result<&Spot, &str>) -> Option<String> {
    match (shown, now) {
        (None, _) => Some(t!("diff.merge_unread").into_owned()),
        (_, Err(error)) => Some(t!("diff.merge_unchecked", error = error).into_owned()),
        (Some(shown), Ok(now)) if shown != now => Some(t!("diff.merge_moved").into_owned()),
        _ => None,
    }
}

/// What Source control shows for a worktree's uncommitted files, as Review changes does for
/// its diff: loading until the first read lands, "Nothing uncommitted" only after a read
/// found none, and why when the read failed.
pub(in crate::shell) fn source_control_state(work: Option<&Work>) -> crate::shell::organisms::diff_view::DiffState {
    crate::shell::organisms::diff_view::diff_state(work.is_some(), work.and_then(|work| work.changes_error.as_deref()), work.map_or(0, |work| work.changes.len()))
}

/// Its uncommitted files, as git status gives them, or why it couldn't.
fn read_changes(dir: &Path, work: &mut Work) {
    match loomfox_core::git::file_statuses(dir) {
        Ok(changes) => work.changes = changes,
        Err(error) => work.changes_error = Some(error),
    }
}

/// One check's state in one worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum CheckState {
    Running,
    Done(Outcome),
}

pub(in crate::shell) struct RightUi {
    pub commit_message: Entity<TextInput>,
    pub work: HashMap<PathBuf, Work>,
    /// When each worktree was last asked for (render asks; a spawned read answers).
    pub asked: RefCell<HashMap<PathBuf, Instant>>,
    /// Worktrees being read now: one read at a time each.
    pub reading: RefCell<std::collections::HashSet<PathBuf>>,
    /// Review changes, by worktree, while it is on.
    pub full: HashMap<PathBuf, Entity<DiffView>>,
    /// Diff tabs opened from Source control, by worktree.
    pub tabs: Vec<(PathBuf, gpui::WeakEntity<DiffView>)>,
    /// Each worktree's checks: the configured ones and how each last went, and the changes they ran on.
    pub checks: HashMap<PathBuf, Vec<(Check, CheckState)>>,
    pub checked_at: HashMap<PathBuf, u64>,
    /// Commit / ask / request: busy, and what went wrong or what happened.
    pub busy: bool,
    pub notice: Option<String>,
    pub error: Option<String>,
}

impl RightUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            commit_message: cx.new(|cx| TextInput::new(cx).multi_line(2).placeholder("Commit message")),
            work: HashMap::new(),
            asked: RefCell::new(HashMap::new()),
            reading: RefCell::new(std::collections::HashSet::new()),
            full: HashMap::new(),
            tabs: Vec::new(),
            checks: HashMap::new(),
            checked_at: HashMap::new(),
            busy: false,
            notice: None,
            error: None,
        }
    }
}

/// Whether Review changes on a worktree should close: its row is gone, or its folder is.
fn review_gone(row: Option<&crate::data::WorktreeRow>) -> bool {
    row.is_none_or(|row| !row.exists)
}

/// What a new diff view starts from: the worktree's last reading and true, or nothing read yet
/// and false (it shows loading until the read lands, never "No changes").
fn known_work(work: Option<&Work>) -> (Work, bool) {
    (work.cloned().unwrap_or_default(), work.is_some())
}

/// A fingerprint of a worktree's whole diff, so checks run again only when it changed.
fn diff_key(files: &[ReviewFile]) -> u64 {
    files.iter().fold(files.len() as u64, |key, file| key.rotate_left(7) ^ file.fingerprint)
}

/// The words a check shows after its name: its command, then its last line when it says more.
pub(in crate::shell) fn check_line(check: &Check, state: &CheckState) -> String {
    match state {
        CheckState::Running => check.command.clone(),
        CheckState::Done(outcome) if outcome.last_line.is_empty() => check.command.clone(),
        CheckState::Done(outcome) => format!("{} · {}", check.command, outcome.last_line),
    }
}

/// A check's shape and its word.
pub(in crate::shell) fn check_glyph(state: &CheckState) -> (Glyph, &'static str) {
    match state {
        CheckState::Running => (Glyph::Working, "Running"),
        CheckState::Done(outcome) if outcome.passed => (Glyph::Done, "Passed"),
        CheckState::Done(outcome) if outcome.timed_out => (Glyph::Interrupted, "Timed out"),
        CheckState::Done(_) => (Glyph::Failed, "Failed"),
    }
}

impl Shell {
    /// The worktree's project folder, repository and base branch, and the bot it belongs to.
    fn work_parts(&self, path: &Path) -> Option<(PathBuf, PathBuf, Option<String>, Option<String>)> {
        let company = self.company_view()?;
        let row = company.rows.iter().find(|row| row.path == path)?;
        let project = company.projects.get(row.project)?;
        let repo = project.repo.clone()?;
        let base = row.task.as_ref().and_then(|task| task.base.clone());
        Some((project.path.clone(), repo, base, row.fox.clone()))
    }

    /// Reads `path` again off the UI thread if its reading is missing or old. Called from render.
    pub(in crate::shell) fn want_work(&self, path: &Path, cx: &mut Context<Self>) {
        let fresh = self.right.asked.borrow().get(path).is_some_and(|at| at.elapsed() < STALE);
        if fresh || self.right.reading.borrow().contains(path) {
            return;
        }
        let Some((project_dir, repo, base, _)) = self.work_parts(path) else { return };
        let Some(company) = self.company_view() else { return };
        let row = company.rows.iter().find(|row| row.path == path).cloned();
        // A task's folder that is gone (merged, cleared, not started) has nothing to read: asking
        // would only bring back "isn't a git repository".
        if row.as_ref().is_some_and(|row| !row.exists) {
            return;
        }
        let foxes = company.foxes.clone();
        self.right.asked.borrow_mut().insert(path.to_path_buf(), Instant::now());
        self.right.reading.borrow_mut().insert(path.to_path_buf());
        let dir = path.to_path_buf();
        let job = cx.background_executor().spawn(async move {
            let mut work = Work { at: spot_now(&dir).ok(), ..Work::default() };
            let base = base.or_else(|| loomfox_core::git::default_base(&repo)).unwrap_or_else(|| "main".into());
            work.base = base.clone();
            if dir == repo {
                // Your own checkout: nothing to compare it with but its uncommitted files.
                read_changes(&dir, &mut work);
                return work;
            }
            let task_key = row.as_ref().and_then(|row| row.task.as_ref()).map(|task| task.key.clone());
            let project = loomfox_core::Project::open(project_dir);
            let task = task_key.and_then(|key| loomfox_core::task::get(&project, &foxes, &key).ok());
            match (&task, &work.at) {
                // A task's worktree: what merging it would put on its base, from objects (as
                // Merge checks and commits it), so what is read is what merges.
                (Some(task), Some(at)) => match loomfox_core::task::merge_shown(&project, task, at) {
                    Ok(shown) => {
                        work.files = shown.files.iter().map(loomfox_core::review::read_file).collect();
                        work.shown = Some(shown);
                    },
                    Err(error) => work.error = Some(error),
                },
                // Not a task (nothing merges from here), or no spot read (Merge refuses).
                _ => match loomfox_core::review::read(&dir, &base) {
                    Ok(files) => work.files = files,
                    Err(error) => work.error = Some(error),
                },
            }
            read_changes(&dir, &mut work);
            work.ahead = loomfox_core::git::ahead_of(&dir, &base, "HEAD");
            if let Some(task) = &task {
                let report = loomfox_core::orchestrate::report_file(&project, task);
                work.report = std::fs::read_to_string(report).ok().map(|text| text.trim().to_string()).filter(|text| !text.is_empty());
            }
            settle_spot(&mut work, spot_now(&dir).ok());
            work
        });
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let work = job.await;
            let _ = this.update(cx, |this, cx| {
                this.take_work(path, work, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn take_work(&mut self, path: PathBuf, mut work: Work, cx: &mut Context<Self>) {
        self.right.reading.borrow_mut().remove(&path);
        // Fresh from when it landed. One forgotten while it ran (a Merge refused) stays
        // forgotten, so the next render reads it again.
        self.right.asked.borrow_mut().entry(path.clone()).and_modify(|at| *at = Instant::now());
        // A re-read that failed keeps the files read before, marked stale by its error.
        if work.changes_error.is_some()
            && let Some(before) = self.right.work.get(&path)
        {
            work.changes = before.changes.clone();
        }
        if let Some(view) = self.right.full.get(&path) {
            view.update(cx, |view, cx| view.set_read(work.base.clone(), work.files.clone(), work.error.clone(), cx));
        }
        self.right.tabs.retain(|(_, view)| view.upgrade().is_some());
        for (_, view) in self.right.tabs.iter().filter(|(dir, _)| *dir == path) {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.set_read(work.base.clone(), work.files.clone(), work.error.clone(), cx));
            }
        }
        self.right.work.insert(path.clone(), work);
        // An empty message commits as the task's title: say so.
        if self.selected.as_ref() == Some(&path) {
            let title = self.company_view().and_then(|company| company.rows.iter().find(|row| row.path == path)?.task.as_ref().map(|task| task.title.clone()));
            let placeholder = title.unwrap_or_else(|| "Commit message".into());
            self.right.commit_message.update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        }
        self.update_summary(&path, cx);
        self.maybe_run_checks(&path, false, cx);
    }

    /// The worktree's lines added and removed against its base, new files included: what the
    /// header's Review changes shows. None until read, or for your own checkout.
    pub(in crate::shell) fn diff_totals(&self, path: &Path) -> Option<(usize, usize)> {
        let work = self.right.work.get(path)?;
        (!work.files.is_empty()).then(|| loomfox_core::review::totals(&work.files))
    }

    /// Forgets what was read in the worktree at `path` and closes its Review changes: its
    /// folder is gone (merged, cleared), so its last diff and checks no longer stand.
    pub(in crate::shell) fn forget_work(&mut self, path: &Path) {
        self.right.full.remove(path);
        self.right.work.remove(path);
        self.right.asked.borrow_mut().remove(path);
        self.right.checks.remove(path);
        self.right.checked_at.remove(path);
    }

    /// After a read of the folder: Review changes closes for a worktree whose folder went away
    /// (a merge from the command line, the storage rule), so Merge never acts on a stale diff.
    pub(in crate::shell) fn close_gone_reviews(&mut self) {
        let rows: Vec<&crate::data::WorktreeRow> = self.companies.iter().flat_map(|company| company.rows.iter()).collect();
        let gone: Vec<PathBuf> = self.right.full.keys().filter(|path| review_gone(rows.iter().copied().find(|row| &row.path == *path))).cloned().collect();
        for path in gone {
            self.forget_work(&path);
        }
    }

    pub(in crate::shell) fn review_active(&self, path: &Path) -> bool {
        self.right.full.contains_key(path)
    }

    /// Review changes on or off for the worktree at `path`.
    pub(in crate::shell) fn toggle_review(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.right.full.remove(&path).is_some() {
            cx.notify();
            return;
        }
        // Read fresh below: a diff already read stays shown meanwhile, else it shows loading.
        let (work, read) = known_work(self.right.work.get(&path));
        let mono = self.mono.clone();
        let dir = path.clone();
        let view = cx.new(|cx| DiffView::for_worktree(Mode::Full, dir, work.base.clone(), work.files.clone(), read, work.error.clone(), mono, cx));
        self.watch_diff(&view, path.clone(), window, cx);
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.right.full.insert(path.clone(), view);
        self.update_summary(&path, cx);
        // Read it fresh.
        self.right.asked.borrow_mut().remove(&path);
        self.want_work(&path, cx);
        cx.notify();
    }

    /// Review changes for the worktree at `path`, for the centre to show instead of its tabs.
    pub(in crate::shell) fn review_body(&self, path: &Path) -> Option<AnyElement> {
        self.right.full.get(path).map(|view| view.clone().into_any_element())
    }

    /// A diff tab for the worktree at `path` (from a Changes row), opened at `file`.
    pub(in crate::shell) fn open_diff_tab(&mut self, path: PathBuf, file: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let (work, read) = known_work(self.right.work.get(&path));
        let mono = self.mono.clone();
        let dir = path.clone();
        let view = cx.new(|cx| DiffView::for_worktree(Mode::Tab, dir, work.base.clone(), work.files.clone(), read, work.error.clone(), mono, cx));
        // Not read yet: ask for it now, so the tab doesn't wait on the panel's next draw.
        if !read {
            self.want_work(&path, cx);
        }
        if let Some(file) = file {
            view.update(cx, |view, cx| view.show_file(&file, cx));
        }
        self.watch_diff(&view, path.clone(), window, cx);
        self.right.tabs.push((path, view.downgrade()));
        self.open_view_tab(Tab::Diff(view), window, cx);
    }

    fn watch_diff(&mut self, view: &Entity<DiffView>, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Its title follows the current file.
        cx.observe(view, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(view, window, move |this, _, event: &DiffEvent, _window, cx| match event {
            DiffEvent::RequestChanges(text) => this.post_to_task(&path, text.clone(), "Sent your comments.", cx),
            DiffEvent::Commit => this.commit_work(path.clone(), cx),
            DiffEvent::Merge => this.merge_as_read(path.clone(), cx),
        })
        .detach();
    }

    /// Merge, bound to the diff last shown: where the worktree stood when read is checked
    /// against where it stands now, and Merge opens only if nothing moved. Else it says so and
    /// reads the worktree again, so you merge what you looked at.
    pub(in crate::shell) fn merge_as_read(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let shown = self.right.work.get(&path).and_then(|work| work.at.clone());
        let read = self.right.work.get(&path).and_then(|work| work.shown.clone());
        let dir = path.clone();
        let job = cx.background_spawn(async move { spot_now(&dir) });
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let now = job.await;
            let _ = cx.update_window(window, |_, window, cx| {
                let _ = this.update(cx, |this, cx| this.merge_checked(path, shown, read, now, window, cx));
            });
        })
        .detach();
    }

    fn merge_checked(
        &mut self,
        path: PathBuf,
        shown: Option<Spot>,
        read: Option<loomfox_core::task::MergeShown>,
        now: Result<Spot, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match merge_refusal(shown.as_ref(), now.as_ref().map_err(String::as_str)) {
            None => self.open_merge_reviewed(path, shown, read, window, cx),
            Some(why) => {
                self.right.error = Some(why.clone());
                self.flash(why, cx);
                // Read it again now, so what is shown is what Merge would take.
                self.right.asked.borrow_mut().remove(&path);
                self.want_work(&path, cx);
                cx.notify();
            },
        }
    }

    /// The bot's summary and the checks, at the top of Review changes.
    fn update_summary(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(view) = self.right.full.get(path).cloned() else { return };
        let fox = self.work_parts(path).and_then(|(_, _, _, fox)| fox);
        let company = self.company_view();
        let profile = fox.as_deref().and_then(|fox| company?.profile(fox));
        let name = fox.as_deref().map(|fox| crate::shell::molecules::foxes::display(profile, fox));
        let report = self.right.work.get(path).and_then(|work| work.report.clone());
        let checks: Vec<(Glyph, String)> = self
            .right
            .checks
            .get(path)
            .map(|checks| {
                checks
                    .iter()
                    .map(|(check, state)| {
                        let (glyph, _) = check_glyph(state);
                        (glyph, check.title())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let summary = match (&name, report) {
            (Some(name), Some(text)) => Some(Summary { name: name.clone(), portrait: profile.and_then(|p| p.portrait.clone()), text, checks }),
            _ => None,
        };
        view.update(cx, |view, cx| view.set_summary(summary, name, cx));
    }

    /// Posts `text` into the worktree's task chat, where its bot reads it.
    pub(in crate::shell) fn post_to_task(&mut self, path: &Path, text: String, done: &str, cx: &mut Context<Self>) {
        let Some(company) = self.company_view() else { return };
        let Some(row) = company.rows.iter().find(|row| row.path == path) else { return };
        let Some(project) = company.projects.get(row.project) else { return };
        let Some(key) = row.task.as_ref().map(|task| task.key.clone()) else {
            self.right.error = Some("Only a bot's worktree has a bot to ask.".into());
            cx.notify();
            return;
        };
        let project = loomfox_core::Project::open(project.path.clone());
        let result = loomfox_core::task::get(&project, &company.foxes, &key)
            .and_then(|task| loomfox_core::task::post(&project, &task, loomfox_core::fox::GOD, &text).map(|_| ()));
        match result {
            Ok(()) => {
                self.right.notice = Some(done.to_string());
                self.right.error = None;
            },
            Err(error) => self.right.error = Some(error),
        }
        cx.notify();
    }

    /// Commits every change in the worktree with the panel's message (else the task's title).
    pub(in crate::shell) fn commit_work(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let typed = self.right.commit_message.read(cx).text().trim().to_string();
        let title = self.company_view().and_then(|company| company.rows.iter().find(|row| row.path == path)?.task.as_ref().map(|task| task.title.clone()));
        let Some(message) = Some(typed).filter(|text| !text.is_empty()).or(title) else {
            self.right.error = Some("Write a commit message first.".into());
            cx.notify();
            return;
        };
        self.right.busy = true;
        self.right.error = None;
        self.right.notice = None;
        cx.notify();
        let dir = path.clone();
        let job = cx.background_executor().spawn(async move { loomfox_core::git::commit_all(&dir, &message) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.right.busy = false;
                match result {
                    Ok(()) => {
                        this.right.notice = Some("Committed.".into());
                        this.right.commit_message.update(cx, |input, cx| input.prefill("", cx));
                    },
                    Err(error) => this.right.error = Some(error),
                }
                this.right.asked.borrow_mut().remove(&path);
                this.want_work(&path, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs the worktree's checks: by itself (`asked` false) only in a trusted repository and
    /// when its changes differ from the last run; on a click always.
    pub(in crate::shell) fn maybe_run_checks(&mut self, path: &Path, asked: bool, cx: &mut Context<Self>) {
        let Some((project_dir, repo, _, _)) = self.work_parts(path) else { return };
        let configured = loomfox_core::checks::configured(&project_dir);
        if configured.is_empty() {
            self.right.checks.remove(path);
            return;
        }
        let key = self.right.work.get(path).map(|work| diff_key(&work.files)).unwrap_or(0);
        let running = self.right.checks.get(path).is_some_and(|checks| checks.iter().any(|(_, state)| *state == CheckState::Running));
        if running {
            return;
        }
        if !asked {
            let same = self.right.checked_at.get(path) == Some(&key)
                && self.right.checks.get(path).is_some_and(|checks| checks.iter().map(|(c, _)| c).eq(configured.iter()));
            if same || !loomfox_core::git::trusted(&repo) {
                // Keep showing what is configured, never run.
                let entry = self.right.checks.entry(path.to_path_buf()).or_default();
                if !entry.iter().map(|(c, _)| c).eq(configured.iter()) {
                    *entry = Vec::new();
                }
                return;
            }
        }
        self.right.checked_at.insert(path.to_path_buf(), key);
        self.right.checks.insert(path.to_path_buf(), configured.iter().map(|check| (check.clone(), CheckState::Running)).collect());
        for (ix, check) in configured.into_iter().enumerate() {
            let dir = path.to_path_buf();
            let job = cx.background_executor().spawn(async move { loomfox_core::checks::run(&dir, &check, CHECK_TIMEOUT) });
            let path = path.to_path_buf();
            cx.spawn(async move |this, cx| {
                let outcome = job.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(entry) = this.right.checks.get_mut(&path).and_then(|checks| checks.get_mut(ix)) {
                        entry.1 = CheckState::Done(outcome);
                    }
                    this.update_summary(&path, cx);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Screenshots: the right panel at `tab`; with `file`, a diff tab at it; `full`, Review
    /// changes on for the selected worktree (its changes read first).
    #[cfg(feature = "screenshot")]
    pub(crate) fn show_right_tab(&mut self, tab: usize, file: Option<String>, full: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.right_tab = tab.min(crate::shell::organisms::right_panel::MCP_TAB);
        if self.right_tab == crate::shell::organisms::right_panel::MCP_TAB {
            self.mcp_opened(cx);
        }
        let Some(path) = self.selected.clone() else { return };
        if (full || file.is_some())
            && let Some((_, repo, base, _)) = self.work_parts(&path)
        {
            {
                let base = base.or_else(|| loomfox_core::git::default_base(&repo)).unwrap_or_else(|| "main".into());
                let work = Work {
                    files: loomfox_core::review::read(&path, &base).unwrap_or_default(),
                    changes: loomfox_core::git::file_statuses(&path).unwrap_or_default(),
                    ahead: loomfox_core::git::ahead_of(&path, &base, "HEAD"),
                    base,
                    ..Default::default()
                };
                self.right.work.insert(path.clone(), work);
            }
        }
        if full {
            if !self.review_active(&path) {
                self.toggle_review(path.clone(), window, cx);
            }
            if let (Some(file), Some(view)) = (file, self.right.full.get(&path)) {
                view.update(cx, |view, cx| view.show_file(&file, cx));
            }
        } else if let Some(file) = file {
            self.open_diff_tab(path, Some(file), window, cx);
        }
        cx.notify();
    }

    /// The configured checks of the worktree at `path`, whether they ran yet or not.
    pub(in crate::shell) fn configured_checks(&self, path: &Path) -> Vec<Check> {
        self.work_parts(path).map(|(project_dir, ..)| loomfox_core::checks::configured(&project_dir)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::organisms::diff_view::{DiffState, diff_state};

    /// What a view opened on the worktree would show first.
    fn opens_as(work: Option<&Work>) -> DiffState {
        let (work, read) = known_work(work);
        diff_state(read, work.error.as_deref(), work.files.len())
    }

    #[test]
    fn review_changes_opens_loading_until_the_worktree_is_read() {
        // Never read: loading, not "No changes".
        assert_eq!(opens_as(None), DiffState::Loading);
        // Read, and nothing changed: the empty state is true.
        assert_eq!(opens_as(Some(&Work { base: "main".into(), ..Work::default() })), DiffState::Empty);
        // Read, and the read failed: why.
        let failed = Work { error: Some("unknown revision main".into()), ..Work::default() };
        assert_eq!(opens_as(Some(&failed)), DiffState::Error("unknown revision main".into()));
    }

    fn row(exists: bool) -> crate::data::WorktreeRow {
        crate::data::WorktreeRow {
            project: 0,
            kind: loomfox_core::WorktreeKind::Linked,
            fox: None,
            label: String::new(),
            path: PathBuf::from("/p/work/1-x"),
            exists,
            task: None,
        }
    }

    /// Review changes closes once its worktree's folder is gone (merged here or from the
    /// command line), so Merge can't act on the diff read before.
    #[test]
    fn review_changes_closes_when_its_folder_is_gone() {
        assert!(!review_gone(Some(&row(true))));
        assert!(review_gone(Some(&row(false))));
        assert!(review_gone(None));
    }

    fn outcome(passed: bool, timed_out: bool, last: &str) -> CheckState {
        CheckState::Done(Outcome { passed, code: Some(i32::from(!passed)), last_line: last.into(), timed_out })
    }

    #[test]
    fn checks_read_as_command_then_last_line() {
        let check = Check { name: "tests".into(), command: "pnpm test".into() };
        assert_eq!(check_line(&check, &CheckState::Running), "pnpm test");
        assert_eq!(check_line(&check, &outcome(true, false, "12 passed")), "pnpm test · 12 passed");
        assert_eq!(check_line(&check, &outcome(true, false, "")), "pnpm test");
    }

    #[test]
    fn checks_take_the_task_state_shapes() {
        assert_eq!(check_glyph(&CheckState::Running), (Glyph::Working, "Running"));
        assert_eq!(check_glyph(&outcome(true, false, "")), (Glyph::Done, "Passed"));
        assert_eq!(check_glyph(&outcome(false, false, "")), (Glyph::Failed, "Failed"));
        assert_eq!(check_glyph(&outcome(false, true, "")), (Glyph::Interrupted, "Timed out"));
    }

    /// Source control's uncommitted files: loading, then empty only after a read found none,
    /// and why when git status failed (the files of an earlier read kept, marked).
    #[test]
    fn a_reading_with_an_error_or_a_move_binds_no_merge() {
        let spot = Spot { head: "a1".into(), tree: "t1".into() };
        let read = |error: Option<&str>, changes_error: Option<&str>| Work {
            at: Some(spot.clone()),
            error: error.map(str::to_string),
            changes_error: changes_error.map(str::to_string),
            ..Work::default()
        };
        let mut clean = read(None, None);
        settle_spot(&mut clean, Some(spot.clone()));
        assert_eq!(clean.at, Some(spot.clone()));
        for (mut work, after) in [
            (read(Some("unknown revision main"), None), Some(spot.clone())),
            (read(None, Some("index.lock exists")), Some(spot.clone())),
            (read(None, None), Some(Spot { head: "a2".into(), tree: "t1".into() })),
            (read(None, None), None),
        ] {
            settle_spot(&mut work, after);
            assert_eq!(work.at, None);
            assert!(merge_refusal(work.at.as_ref(), Ok(&spot)).is_some(), "refused: nothing to merge against");
        }
    }

    #[test]
    fn source_control_says_loading_empty_or_why() {
        assert_eq!(source_control_state(None), DiffState::Loading);
        assert_eq!(source_control_state(Some(&Work::default())), DiffState::Empty);
        let failed = Work { changes_error: Some("not a git repository".into()), ..Work::default() };
        assert_eq!(source_control_state(Some(&failed)), DiffState::Error("not a git repository".into()));
        let changed = Work { changes: vec![('M', "src/a.rs".into())], ..Work::default() };
        assert_eq!(source_control_state(Some(&changed)), DiffState::Changes);
        let stale = Work { changes_error: Some("index.lock exists".into()), ..changed };
        assert_eq!(source_control_state(Some(&stale)), DiffState::Stale("index.lock exists".into()));
    }

    fn git(dir: &Path, args: &[&str]) {
        let done = std::process::Command::new("git")
            .args(["-c", "user.name=Loomfox Test", "-c", "user.email=test@loomfox.invalid", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(done.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&done.stderr));
    }

    /// The bug: Merge took whatever the branch held when pressed, not the diff you looked at.
    #[test]
    fn merge_is_refused_once_head_or_the_worktree_moved_since_the_read() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git(repo, &["add", "."]);
        git(repo, &["commit", "-q", "-m", "one"]);
        let shown = spot_now(repo).unwrap();
        // Nothing moved: Merge goes ahead.
        assert_eq!(merge_refusal(Some(&shown), Ok(&spot_now(repo).unwrap())), None);
        // Nothing read yet, or the check failed: refused, saying why.
        assert!(merge_refusal(None, Ok(&shown)).is_some());
        assert!(merge_refusal(Some(&shown), Err("git failed")).unwrap().contains("git failed"));
        // A new commit (the bot went on working): refused.
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        git(repo, &["commit", "-q", "-am", "two"]);
        let moved = spot_now(repo).unwrap();
        assert_ne!(moved.head, shown.head);
        assert_eq!(merge_refusal(Some(&shown), Ok(&moved)), Some(t!("diff.merge_moved").into_owned()));
        // Read again: Merge goes ahead; then a new file moves it again.
        assert_eq!(merge_refusal(Some(&moved), Ok(&spot_now(repo).unwrap())), None);
        std::fs::write(repo.join("b.txt"), "new\n").unwrap();
        assert!(merge_refusal(Some(&moved), Ok(&spot_now(repo).unwrap())).is_some());
        // Not a git folder: an error, and so no Merge.
        assert!(spot_now(&repo.join("nowhere")).is_err());
    }

    /// The bug: a digest of sizes and times missed an edit that kept both.
    #[test]
    fn a_same_size_edit_with_its_time_put_back_still_counts_as_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git(repo, &["add", "."]);
        git(repo, &["commit", "-q", "-m", "one"]);
        // Uncommitted, then reviewed.
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        let file = repo.join("a.txt");
        let at = std::fs::metadata(&file).unwrap().modified().unwrap();
        let shown = spot_now(repo).unwrap();
        // The same size, its modified time put back.
        std::fs::write(&file, "six\n").unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(at).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), at);
        let now = spot_now(repo).unwrap();
        assert_eq!(now.head, shown.head);
        assert_ne!(now.tree, shown.tree, "its contents changed");
        assert!(merge_refusal(Some(&shown), Ok(&now)).is_some());
        // A symlink's target counts too.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("a.txt", repo.join("link")).unwrap();
            let linked = spot_now(repo).unwrap();
            std::fs::remove_file(repo.join("link")).unwrap();
            std::os::unix::fs::symlink("b.txt", repo.join("link")).unwrap();
            assert_ne!(spot_now(repo).unwrap().tree, linked.tree);
        }
    }
}
