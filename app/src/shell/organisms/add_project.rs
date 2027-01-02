//! Companies mode's Add a project: the sidebar's "+" items that make one project without
//! leaving the page. Open a folder links the folder the Mac's own picker returns at once and says
//! so in a toast (Open project, Undo); Clone from a git repo clones into the company's projects
//! folder with its steps shown, going on in the background when closed; New empty project makes
//! a git repo, with its channel and, if asked, a private GitHub repo. Each new project is marked
//! New in the sidebar until it is opened. Lead bot and git hooks are set later on its page.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{AnyElement, Context, Entity, Focusable, FontWeight, PathPromptOptions, SharedString, Window, div, prelude::*, px};
use loomfox_core::git::{self, CloneStep};
use loomfox_core::project::{self, NewProject, ProjectKind, Source};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::dialog::Dialog;
use crate::ui::input::{InputEvent, TextInput};

/// How long the added toast stays.
const TOAST_FOR: std::time::Duration = std::time::Duration::from_secs(15);

/// The bottom-right toast after a project is added (or why it wasn't).
#[derive(Clone)]
pub(in crate::shell) struct AddToast {
    pub seq: u64,
    pub company: PathBuf,
    /// The project Open project goes to.
    pub id: Option<String>,
    pub title: String,
    pub line: String,
    /// The projects Undo takes away again (Open a folder, or a whole import): only their links
    /// and waiting sessions, never a folder. Empty: no Undo.
    pub undo: Vec<String>,
    pub ok: bool,
}

/// A clone's steps as git reports them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct CloneProgress {
    pub found: bool,
    pub branch: Option<String>,
    pub percent: Option<u8>,
    pub mb: Option<f64>,
    pub copied: bool,
}

impl CloneProgress {
    /// Takes in one `git clone --progress` line.
    pub fn take(&mut self, line: &str) {
        match git::clone_step(line) {
            Some(CloneStep::Found) => self.found = true,
            Some(CloneStep::Copying { percent, mb }) => {
                self.found = true;
                self.percent = Some(percent);
                if mb.is_some() {
                    self.mb = mb;
                }
            },
            Some(CloneStep::Unpacking) => {
                self.found = true;
                self.percent = Some(100);
                self.copied = true;
            },
            None => {},
        }
    }

    /// Copying files' second line: "62% · 48 MB".
    pub fn copying_line(&self) -> Option<String> {
        let percent = self.percent?;
        Some(match self.mb {
            Some(mb) if mb >= 1.0 => t!("add.copy_mb", percent = percent, mb = mb.round() as u64).into(),
            Some(_) => t!("add.copy_under_mb", percent = percent).into(),
            None => format!("{percent}%"),
        })
    }
}

/// One clone, running or finished.
pub(in crate::shell) struct CloneRun {
    pub url: String,
    pub name: String,
    pub progress: Arc<Mutex<CloneProgress>>,
    pub stop: Arc<AtomicBool>,
    /// The project it made, once linked.
    pub done: Option<String>,
}

pub(in crate::shell) struct AddUi {
    /// Projects added from here, by (company folder, id): marked New until opened.
    pub new_ids: HashSet<(PathBuf, String)>,
    pub toast: Option<AddToast>,
    pub toast_seq: u64,
    pub clone_open: bool,
    pub clone_url: Entity<TextInput>,
    pub clone: Option<CloneRun>,
    pub clone_error: Option<String>,
    pub empty_open: bool,
    pub empty_name: Entity<TextInput>,
    pub empty_channel: bool,
    pub empty_github: bool,
    /// GitHub is connected for this globe (gh signed in, and allowed): the GitHub row shows.
    pub github_ready: bool,
    pub empty_busy: bool,
    pub empty_error: Option<String>,
    /// Return in the two fields, once the sheets have a window to listen in.
    submits: Vec<gpui::Subscription>,
    /// Import existing projects.
    pub import: crate::shell::organisms::import_projects::ImportUi,
}

impl AddUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        let clone_url = cx.new(|cx| TextInput::new(cx).bare().placeholder("github.com/owner/repo"));
        let empty_name = cx.new(|cx| TextInput::new(cx).placeholder("booking-widget"));
        // The labels that follow what is typed.
        cx.observe(&clone_url, |_, _, cx| cx.notify()).detach();
        cx.observe(&empty_name, |_, _, cx| cx.notify()).detach();
        Self {
            new_ids: HashSet::new(),
            toast: None,
            toast_seq: 0,
            clone_open: false,
            clone_url,
            clone: None,
            clone_error: None,
            empty_open: false,
            empty_name,
            empty_channel: true,
            empty_github: false,
            github_ready: false,
            empty_busy: false,
            empty_error: None,
            submits: Vec::new(),
            import: Default::default(),
        }
    }
}

/// "owner/repo" from a clone link, for the sheet's line.
fn repo_path(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let mut parts = url.rsplit(['/', ':']);
    let repo = parts.next().filter(|part| !part.is_empty())?;
    let owner = parts.next().filter(|part| !part.is_empty() && !part.contains('.'))?;
    Some(format!("{owner}/{repo}"))
}

/// A link someone may type without its scheme ("github.com/owner/repo") made one git can clone.
fn clone_url(typed: &str) -> String {
    let typed = typed.trim();
    let bare_host = typed.split('/').next().is_some_and(|host| host.contains('.') && !host.contains(':') && !host.contains('@'));
    if bare_host && !typed.starts_with('/') { format!("https://{typed}") } else { typed.to_string() }
}

/// The toast's second line for a linked folder: in Code mode a git repo's shell is open in it.
fn linked_line(path: &Path, branch: Option<&str>, kind: ProjectKind, code: bool) -> String {
    let at = crate::shell::display_path(path);
    let what: String = match (kind, branch) {
        (ProjectKind::Code, Some(branch)) => t!("add.git_repo_on", branch = branch).into(),
        (ProjectKind::Code, None) => t!("add.git_repo").into(),
        (ProjectKind::Folder, _) => t!("add.folder_not_git").into(),
    };
    if code && kind == ProjectKind::Code {
        return t!("add.linked_shell_open", at = at, what = what).into();
    }
    t!("add.linked_give_lead", at = at, what = what).into()
}

/// "Alex’s company’s": the company's name as a possessive.
fn possessive(name: &str) -> String {
    if name.ends_with('s') { t!("common.possessive_s", name = name).into() } else { t!("common.possessive", name = name).into() }
}

impl Shell {
    /// Return in the link field clones; in the name field it makes the project.
    fn listen_for_return(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.projects.add.submits.is_empty() {
            return;
        }
        let url = self.projects.add.clone_url.clone();
        let name = self.projects.add.empty_name.clone();
        let clone = cx.subscribe_in(&url, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::Submit(_) = event {
                this.start_clone(window, cx);
            }
        });
        let make = cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::Submit(_) = event {
                this.make_empty_project(window, cx);
            }
        });
        self.projects.add.submits = vec![clone, make];
    }

    fn add_company(&self) -> Option<(PathBuf, String)> {
        self.current_company().map(|company| (company.path.clone(), company.name.clone()))
    }

    /// Whether project `id` of the current company was just added here.
    pub(in crate::shell) fn project_is_new(&self, id: &str) -> bool {
        self.current_company().is_some_and(|company| self.projects.add.new_ids.contains(&(company.path.clone(), id.to_string())))
    }

    /// Opening a project takes its New mark away.
    pub(in crate::shell) fn seen_new_project(&mut self, id: &str) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        self.projects.add.new_ids.remove(&(company, id.to_string()));
    }

    pub(in crate::shell) fn show_add_toast(&mut self, mut toast: AddToast, cx: &mut Context<Self>) {
        self.projects.add.toast_seq += 1;
        let seq = self.projects.add.toast_seq;
        toast.seq = seq;
        self.projects.add.toast = Some(toast);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.projects.add.toast.as_ref().is_some_and(|toast| toast.seq == seq) {
                    this.projects.add.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reloads the companies, marks `id` New and says it was added.
    fn project_added(&mut self, company: PathBuf, id: String, title: String, line: String, undo: bool, cx: &mut Context<Self>) {
        self.reload(cx);
        self.projects.add.new_ids.insert((company.clone(), id.clone()));
        let undo = if undo { vec![id.clone()] } else { Vec::new() };
        self.show_add_toast(AddToast { seq: 0, company, id: Some(id), title, line, undo, ok: true }, cx);
    }

    /// Code mode lands on project `id`: it opens in the sidebar with its You row selected, which
    /// opens a shell there. A folder project (no repo) has no row to select.
    pub(in crate::shell) fn land_on_project(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.current_company().and_then(|company| company.projects.iter().find(|project| project.id == id)).and_then(|project| project.repo.clone()) else {
            return;
        };
        let id = id.to_string();
        self.update_company_ui(
            move |ui| {
                ui.collapsed_projects.remove(&id);
                ui.open_projects.insert(id);
            },
            cx,
        );
        let row = self.row_path(&repo).unwrap_or(repo);
        self.select_worktree(Some(row), window, cx);
    }

    /// Open a folder in Companies mode: the Mac's folder picker, then [`Shell::link_folder`].
    pub(in crate::shell) fn open_folder_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "screenshot")]
        if let Some(path) = std::env::var_os("LOOMFOX_SCREENSHOT_PICK_FOLDER") {
            self.link_folder(PathBuf::from(path), window, cx);
            return;
        }
        let company = self.current_company().map(|company| company.name.clone()).unwrap_or_default();
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(String::from(t!("add.choose_folder", company = company)).into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.link_folder(path, window, cx));
        })
        .detach();
    }

    /// Links `path` as a project of the current company at once, named for the folder: a git
    /// repo's top folder as code, anything else as a folder. The page stays; a toast says it.
    /// A folder that already is a project says which one. The repository's hooks stay off.
    /// In Code mode it then lands on the project ([`Shell::land_on_project`]), as on an existing one.
    pub(in crate::shell) fn link_folder(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some((company, _)) = self.add_company() else { return };
        let code = self.mode == crate::shell::CODE_MODE;
        let job = cx.background_executor().spawn(async move {
            let folder = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            if let Some(taken) = project::linked_to(&company, &path) {
                return (company, Err((folder, Some(taken.id), t!("add.already_project", name = taken.name).into())));
            }
            // A repository's top folder is code; a folder inside one, or any other, is a folder.
            let real = |dir: &Path| loomfox_core::platform::RealPath::real_path(dir).ok();
            let top = git::top_level(&path).and_then(|top| real(&top));
            let kind = if top.is_some() && top == real(&path) { ProjectKind::Code } else { ProjectKind::Folder };
            let name = project::free_name(&folder, &project::listed(&company));
            let new = NewProject { name, kind, source: Source::Existing(path.clone()), lead: None, trust_hooks: false };
            match project::create_project(&company, &new, &mut |_| {}) {
                Ok(made) => {
                    let at = made.external.clone().unwrap_or(path);
                    let branch = (made.kind == ProjectKind::Code).then(|| git::current_branch(&at)).flatten();
                    let line = linked_line(&at, branch.as_deref(), made.kind, code);
                    (company, Ok((made.id, made.name, line)))
                },
                Err(error) => (company, Err((folder, None, error))),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (company, result) = job.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((id, name, line)) => {
                    this.project_added(company, id.clone(), t!("add.added", name = name).into(), line, true, cx);
                    if code {
                        this.land_on_project(&id, window, cx);
                    }
                },
                Err((folder, id, error)) => {
                    let title = if id.is_some() { String::from(t!("add.already_here", folder = folder)) } else { String::from(t!("add.wasnt_added", folder = folder)) };
                    if let Some(id) = id.as_deref().filter(|_| code) {
                        this.land_on_project(id, window, cx);
                    }
                    this.show_add_toast(AddToast { seq: 0, company, id, title, line: error, undo: Vec::new(), ok: false }, cx);
                },
            });
        })
        .detach();
    }

    /// Undo on the toast: the shells open in those projects close, their waiting sessions and
    /// links go; the folders stay as they are.
    fn undo_added(&mut self, cx: &mut Context<Self>) {
        let Some(toast) = self.projects.add.toast.take() else { return };
        if toast.undo.is_empty() {
            return;
        }
        let places: Vec<(PathBuf, Option<PathBuf>)> = self
            .companies
            .iter()
            .find(|company| company.path == toast.company)
            .map(|company| {
                company.projects.iter().filter(|project| toast.undo.contains(&project.id)).map(|project| (project.path.clone(), project.repo.clone())).collect()
            })
            .unwrap_or_default();
        let shown: Vec<PathBuf> = self
            .tab_sets
            .keys()
            .filter(|path| places.iter().any(|(dir, repo)| crate::shell::organisms::code_sidebar::in_project(path, dir, repo.as_deref())))
            .cloned()
            .collect();
        for path in shown {
            if let Some(set) = self.tab_sets.remove(&path) {
                for tab in set.panes.into_values().flat_map(|pane| pane.tabs) {
                    if let Some(view) = tab.terminal() {
                        view.update(cx, |view, _| view.close());
                    }
                }
            }
            if self.selected.as_ref() == Some(&path) {
                self.selected = None;
            }
        }
        for id in &toast.undo {
            self.projects.add.new_ids.remove(&(toast.company.clone(), id.clone()));
            self.projects.add.import.waiting.borrow_mut().clear();
        }
        match loomfox_core::import::undo(&toast.company, &toast.undo) {
            Ok(()) => self.reload(cx),
            Err(error) => {
                self.reload(cx);
                self.show_add_toast(AddToast { seq: 0, company: toast.company, id: None, title: t!("add.couldnt_undo").into(), line: error, undo: Vec::new(), ok: false }, cx);
            },
        }
        cx.notify();
    }

    fn open_added(&mut self, id: &str, cx: &mut Context<Self>) {
        self.projects.add.toast = None;
        self.projects.add.clone_open = false;
        self.open_project_page(id, cx);
    }

    /// The toast, bottom right.
    pub(in crate::shell) fn add_toast(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = self.projects.add.toast.clone()?;
        let mut actions = div().flex().gap(px(8.0)).pt(px(8.0));
        let open_shown = toast.id.is_some() && self.mode != crate::shell::CODE_MODE;
        let has_actions = open_shown || !toast.undo.is_empty();
        // A project page is Companies mode's: Code mode's toast never jumps there.
        if let Some(id) = toast.id.clone().filter(|_| self.mode != crate::shell::CODE_MODE) {
            actions = actions.child(probed(
                "add-toast-open",
                Button::new("add-toast-open", t!("add.open_project")).variant(ButtonVariant::Outline).on_click(cx.listener(move |this, _, _, cx| {
                    this.open_added(&id, cx);
                })),
            ));
        }
        if !toast.undo.is_empty() {
            actions = actions.child(probed(
                "add-toast-undo",
                Button::new("add-toast-undo", t!("common.undo")).variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| this.undo_added(cx))),
            ));
        }
        let mark = if toast.ok {
            crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Done, 16.0, "add-toast-mark", theme, cx)
        } else {
            icon(crate::tokens::icons::TRIANGLE_ALERT).size(px(16.0)).text_color(brand::fox_orange()).into_any_element()
        };
        let card = probed(
            "add-toast",
            div()
                .id("add-toast")
                .occlude()
                .w_full()
                .flex()
                .gap(px(12.0))
                .p(px(14.0))
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .shadow_lg()
                .child(div().flex_none().pt(px(1.0)).child(mark))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(toast.title.clone()))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(toast.line.clone()))
                        .when(has_actions, |this| this.child(actions)),
                ),
        );
        // Above the Code status bar there.
        let lift = if self.mode == crate::shell::CODE_MODE { 44.0 } else { 20.0 };
        let row = div().absolute().right(px(20.0)).bottom(px(lift)).w(px(412.0)).child(card).child(crate::shell::organisms::design_canvas::covering(self.ds.canvas.clone()));
        Some(gpui::deferred(row).with_priority(3).into_any_element())
    }

    // Clone from a git repo.

    /// Opens the clone sheet: a clone still going shows where it is.
    pub(in crate::shell) fn open_clone_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.listen_for_return(window, cx);
        let add = &mut self.projects.add;
        add.clone_open = true;
        let running = add.clone.as_ref().is_some_and(|run| run.done.is_none());
        if !running {
            add.clone = None;
            add.clone_error = None;
            add.clone_url.update(cx, |input, cx| input.set_text("", window, cx));
        }
        let handle = self.projects.add.clone_url.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn start_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.add.clone.as_ref().is_some_and(|run| run.done.is_none()) {
            return;
        }
        let Some((company, _)) = self.add_company() else { return };
        let typed = self.projects.add.clone_url.read(cx).text().to_string();
        let url = clone_url(&typed);
        let Some(base) = crate::shell::organisms::tasks::repo_name(&url) else {
            self.projects.add.clone_error = Some(t!("add.paste_link").into());
            cx.notify();
            return;
        };
        let name = project::free_name(&base, &project::listed(&company));
        let progress = Arc::new(Mutex::new(CloneProgress::default()));
        let stop = Arc::new(AtomicBool::new(false));
        self.projects.add.clone_error = None;
        self.projects.add.clone = Some(CloneRun {
            url: url.clone(),
            name: name.clone(),
            progress: progress.clone(),
            stop: stop.clone(),
            done: None,
        });
        cx.notify();
        let shared = progress.clone();
        let job = cx.background_executor().spawn({
            let (company, url) = (company.clone(), url.clone());
            async move {
                let branch = git::remote_head(&url).map_err(|error| loomfox_core::github::clone_error(&url, &error))?;
                if let Ok(mut seen) = shared.lock() {
                    seen.found = true;
                    seen.branch = branch;
                }
                let new = NewProject { name, kind: ProjectKind::Code, source: Source::Clone(url.clone()), lead: None, trust_hooks: false };
                project::create_project_until(
                    &company,
                    &new,
                    &mut |line| {
                        if let Ok(mut seen) = shared.lock() {
                            seen.take(line);
                        }
                    },
                    &stop,
                )
                .map_err(|error| if error == git::CLONE_STOPPED { error } else { loomfox_core::github::clone_error(&url, &error) })
            }
        });
        // The steps, a few times a second, until it ends.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                let going = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.projects.add.clone.as_ref().is_some_and(|run| Arc::ptr_eq(&run.progress, &progress) && run.done.is_none())
                    })
                    .unwrap_or(false);
                if !going {
                    return;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let add = &mut this.projects.add;
                match result {
                    Ok(made) => {
                        let shown = add.clone_open;
                        if let Some(run) = &mut add.clone {
                            run.done = Some(made.id.clone());
                            if let Ok(mut seen) = run.progress.lock() {
                                seen.copied = true;
                                seen.percent = Some(100);
                            }
                        }
                        this.reload(cx);
                        this.projects.add.new_ids.insert((company.clone(), made.id.clone()));
                        // Closed while it ran: the toast says it's done.
                        if !shown {
                            let line = t!("add.cloned_line").to_string();
                            this.show_add_toast(AddToast { seq: 0, company, id: Some(made.id), title: t!("add.added", name = made.name).into(), line, undo: Vec::new(), ok: true }, cx);
                        }
                    },
                    Err(error) => {
                        add.clone = None;
                        if error != git::CLONE_STOPPED {
                            add.clone_error = Some(error);
                            if !add.clone_open {
                                let title = t!("add.clone_didnt_finish").to_string();
                                this.show_add_toast(AddToast { seq: 0, company, id: None, title, line: this.projects.add.clone_error.clone().unwrap_or_default(), undo: Vec::new(), ok: false }, cx);
                            }
                        }
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stop_clone(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = &self.projects.add.clone {
            run.stop.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn close_clone_sheet(&mut self, cx: &mut Context<Self>) {
        self.projects.add.clone_open = false;
        // A finished clone is forgotten; a running one goes on.
        if self.projects.add.clone.as_ref().is_some_and(|run| run.done.is_some()) {
            self.projects.add.clone = None;
        }
        cx.notify();
    }

    pub(in crate::shell) fn clone_sheet(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let add = &self.projects.add;
        let company = self.current_company().map(|company| company.name.clone()).unwrap_or_default();
        let run = add.clone.as_ref();
        let typed = add.clone_url.read(cx).text().to_string();
        let shown_url = run.map(|run| run.url.clone()).unwrap_or_else(|| clone_url(&typed));
        let what = repo_path(&shown_url).unwrap_or_else(|| t!("add.a_repo").into());
        let line = match run {
            Some(run) if run.done.is_some() => String::from(t!("add.cloned_into", what = what, company = possessive(&company))),
            Some(_) => String::from(t!("add.cloning_into", what = what, company = possessive(&company))),
            None => String::from(t!("add.paste_cloned_into", company = possessive(&company))),
        };
        let running = run.is_some_and(|run| run.done.is_none());
        let field = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .pl(px(14.0))
            .pr(px(6.0))
            .py(px(6.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .child(icon(crate::tokens::icons::LINK).size(px(14.0)).flex_none().text_color(theme.muted_foreground))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(crate::shell::templates::companies::probed_wide("clone-url", div().w_full().child(add.clone_url.clone()))),
            )
            .child(probed(
                "clone-go",
                Button::new("clone-go", t!("add.clone")).variant(ButtonVariant::Outline).disabled(running || typed.trim().is_empty()).on_click(
                    cx.listener(|this, _, window, cx| this.start_clone(window, cx)),
                ),
            ));
        let mut body = div().flex().flex_col().gap(px(12.0)).child(field);
        if let Some(run) = run {
            let seen = run.progress.lock().map(|seen| seen.clone()).unwrap_or_default();
            let linked = run.done.is_some();
            let found_line = seen.branch.clone();
            let copying_line = seen.copying_line();
            let steps = [
                (t!("add.found_repo"), seen.found, !seen.found, found_line),
                (t!("add.copying_files"), seen.copied || linked, seen.found && !seen.copied && !linked, copying_line),
                (t!("add.link_as_project", name = run.name), linked, seen.copied && !linked, None),
            ];
            let rows = steps.into_iter().enumerate().map(|(ix, (title, done, now, sub))| {
                let mark = if done {
                    div()
                        .size(px(18.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(brand::success().opacity(0.18))
                        .child(icon(CHECK).size(px(11.0)).text_color(brand::success()))
                        .into_any_element()
                } else if now {
                    crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Working, 18.0, format!("clone-step-{ix}"), theme, cx)
                } else {
                    div().size(px(18.0)).flex().items_center().justify_center().child(div().size(px(6.0)).rounded_full().bg(theme.muted_foreground)).into_any_element()
                };
                probed(
                    format!("clone-step-{ix}"),
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .py(px(8.0))
                        .when(ix > 0, |this| this.border_t_1().border_color(theme.border))
                        .child(div().flex_none().child(mark))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(if done || now { theme.foreground } else { theme.muted_foreground }).child(title))
                                .children(sub.map(|sub| div().text_xs().text_color(theme.muted_foreground).child(sub))),
                        ),
                )
            });
            body = body.child(div().flex().flex_col().children(rows));
        }
        if let Some(error) = add.clone_error.clone() {
            body = body.child(crate::shell::organisms::tasks::error_box(error, theme));
        }
        let done = run.and_then(|run| run.done.clone());
        let open = match done {
            Some(id) => {
                let this = cx.entity().downgrade();
                probed(
                    "clone-open",
                    crate::shell::pages::onboarding::pill_button("clone-open", t!("add.open_project").into(), false, move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.projects.add.clone = None;
                            this.open_added(&id, cx);
                        });
                    }),
                )
            },
            None => probed("clone-open", Button::new("clone-open", t!("add.open_project")).disabled(true)),
        };
        let footer = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(div().flex_1().min_w_0().text_xs().text_color(theme.muted_foreground).child(t!("add.cloning_background")))
            .child(probed(
                "clone-stop",
                Button::new("clone-stop", t!("add.stop")).variant(ButtonVariant::Outline).disabled(!running).on_click(cx.listener(|this, _, _, cx| this.stop_clone(cx))),
            ))
            .child(open);
        Dialog::new("clone-sheet", add.clone_open)
            .width(px(560.0))
            .title(t!("plus.clone_git_repo"))
            .description(line)
            .initial_focus(add.clone_url.read(cx).focus_handle(cx))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.close_clone_sheet(cx);
                }
            }))
            .child(body)
            .footer(footer)
            .into_any_element()
    }

    // New empty project.

    /// Opens New empty project; the GitHub row shows once gh is found signed in for this globe.
    pub(in crate::shell) fn open_empty_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.listen_for_return(window, cx);
        let add = &mut self.projects.add;
        add.empty_open = true;
        add.empty_channel = true;
        add.empty_github = false;
        add.empty_busy = false;
        add.empty_error = None;
        add.empty_name.update(cx, |input, cx| input.set_text("", window, cx));
        let handle = add.empty_name.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
        let Some(globe) = self.clone_globe() else { return };
        let checking = cfg!(feature = "screenshot") && std::env::var_os("LOOMFOX_SCREENSHOT").is_some();
        let job = cx.background_executor().spawn(async move {
            if checking {
                return std::env::var_os("LOOMFOX_SCREENSHOT_GITHUB").is_some();
            }
            matches!(loomfox_core::github::check(&globe), loomfox_core::github::Access::Ready(_))
        });
        cx.spawn(async move |this, cx| {
            let ready = job.await;
            let _ = this.update(cx, |this, cx| {
                this.projects.add.github_ready = ready;
                cx.notify();
            });
        })
        .detach();
    }

    fn make_empty_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.add.empty_busy {
            return;
        }
        let Some((company, _)) = self.add_company() else { return };
        let name = self.projects.add.empty_name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.projects.add.empty_error = Some(t!("add.name_the_project").into());
            cx.notify();
            return;
        }
        let channel = self.projects.add.empty_channel.then(|| loomfox_core::channel::clean_name(&name)).filter(|channel| !channel.is_empty());
        if let Some(taken) = channel.as_ref().filter(|channel| loomfox_core::channel::get(&company, channel).is_some()) {
            self.projects.add.empty_error = Some(t!("add.channel_taken", channel = taken).into());
            cx.notify();
            return;
        }
        let github = self.projects.add.empty_github && self.projects.add.github_ready;
        self.projects.add.empty_busy = true;
        self.projects.add.empty_error = None;
        cx.notify();
        let job = cx.background_executor().spawn({
            let company = company.clone();
            async move {
                let new = NewProject { name, kind: ProjectKind::Code, source: Source::Init, lead: None, trust_hooks: false };
                let made = project::create_project(&company, &new, &mut |_| {})?;
                let mut said = vec![String::from(t!("add.made_repo_at", id = made.id))];
                let mut problems: Vec<String> = Vec::new();
                if let Some(channel) = channel {
                    let new = loomfox_core::channel::NewChannel { name: channel, project: Some(made.id.clone()), ..Default::default() };
                    match loomfox_core::channel::create(&company, &new) {
                        Ok(made_channel) => {
                            // Bots allowed in the company's channel folders may work in this one too.
                            if let (Some(open), Some(claude_json)) = (loomfox_core::Company::open(&company), loomfox_core::folder_trust::user_claude_json())
                                && let Err(error) = loomfox_core::folder_trust::channel_created(&open, &made_channel, &claude_json)
                            {
                                eprintln!("loomfox: {error}");
                            }
                            said.push(t!("add.with_channel", channel = made_channel.name).into());
                        },
                        Err(error) => problems.push(t!("add.channel_not_made", error = error).into()),
                    }
                }
                if github && let Some(repo) = made.repo() {
                    match loomfox_core::github::create_private(&made.id, &repo) {
                        Ok(_) => said.push(t!("add.and_private_github").into()),
                        Err(error) => problems.push(t!("add.not_on_github", error = error).into()),
                    }
                }
                let mut line = format!("{}.", said.join(", "));
                if problems.is_empty() {
                    line.push_str(&t!("add.nothing_runs_sentence"));
                } else {
                    line.push(' ');
                    line.push_str(&problems.join(" "));
                }
                Ok::<_, String>((made.id, made.name, line))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.projects.add.empty_busy = false;
                match result {
                    Ok((id, name, line)) => {
                        this.projects.add.empty_open = false;
                        this.project_added(company, id, t!("add.added", name = name).into(), line, false, cx);
                    },
                    Err(error) => this.projects.add.empty_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::shell) fn empty_sheet(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let add = &self.projects.add;
        let company = self.current_company();
        let company_name = company.map(|company| company.name.clone()).unwrap_or_default();
        let typed = add.empty_name.read(cx).text().trim().to_string();
        let shown = if typed.is_empty() { "booking-widget".to_string() } else { typed.clone() };
        let id = company.map(|company| project::next_id(&company.path, &shown)).unwrap_or_default();
        let channel = loomfox_core::channel::clean_name(&shown);
        let section = || div().py(px(12.0)).border_t_1().border_color(theme.border);
        let check_row = |id: &'static str, on: bool, title: String, line: std::borrow::Cow<'static, str>, toggle: fn(&mut Shell)| {
            probed(
                id,
                div()
                    .id(id)
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        toggle(this);
                        cx.notify();
                    }))
                    .child(div().pt(px(1.0)).child(Checkbox::new(SharedString::from(format!("{id}-box")), on)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(line)),
                    ),
            )
        };
        let name_field = div().child(crate::shell::templates::companies::probed_wide("empty-sheet-name", div().w_full().child(add.empty_name.clone())));
        let body = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .pb(px(12.0))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("add.name")))
                    .child(name_field)
                    .child(div().text_xs().text_color(theme.muted_foreground).child(t!("add.folder_is", id = id))),
            )
            .child(section().child(check_row(
                "empty-sheet-channel",
                add.empty_channel,
                if channel.is_empty() { t!("add.make_channel").into() } else { t!("add.make_channel_named", channel = channel).into() },
                t!("add.channel_help"),
                |this| this.projects.add.empty_channel = !this.projects.add.empty_channel,
            )))
            .when(add.github_ready, |this| {
                this.child(section().child(check_row(
                    "empty-sheet-github",
                    add.empty_github,
                    t!("add.also_github").into(),
                    t!("add.github_help"),
                    |this| this.projects.add.empty_github = !this.projects.add.empty_github,
                )))
            })
            .when_some(add.empty_error.clone(), |this, error| this.child(crate::shell::organisms::tasks::error_box(error, theme)));
        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_1().min_w_0().text_xs().text_color(theme.muted_foreground).child(t!("add.nothing_runs")))
            .child(probed(
                "empty-sheet-cancel",
                Button::new("empty-sheet-cancel", t!("common.cancel")).variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| {
                    this.projects.add.empty_open = false;
                    cx.notify();
                })),
            ))
            .child({
                let this = cx.entity().downgrade();
                probed(
                    "empty-sheet-make",
                    crate::shell::pages::onboarding::pill_button(
                        "empty-sheet-make",
                        if add.empty_busy { t!("add.making") } else { t!("add.make_project") }.to_string(),
                        false,
                        move |_, window, cx| {
                            let _ = this.update(cx, |this, cx| this.make_empty_project(window, cx));
                        },
                    ),
                )
            });
        Dialog::new("empty-sheet", add.empty_open)
            .width(px(560.0))
            .title(t!("plus.new_empty_project"))
            .description(t!("add.empty_description", company = company_name))
            .initial_focus(add.empty_name.read(cx).focus_handle(cx))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.projects.add.empty_open = false;
                    cx.notify();
                }
            }))
            .child(body)
            .footer(footer)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_steps_follow_gits_lines() {
        let mut seen = CloneProgress::default();
        seen.take("Cloning into '/c/projects/booking/repo'...");
        assert!(seen.found && seen.percent.is_none());
        seen.take("Receiving objects:  62% (797/1284), 48.00 MiB | 5.10 MiB/s");
        assert_eq!(seen.copying_line().as_deref(), Some("62% · 48 MB"));
        seen.take("Receiving objects: 100% (1284/1284), done.");
        assert_eq!(seen.copying_line().as_deref(), Some("100% · 48 MB"), "the size seen last stays");
        assert!(!seen.copied);
        seen.take("Resolving deltas: 100% (25/25), done.");
        assert!(seen.copied);
    }

    #[test]
    fn a_link_without_its_scheme_still_clones() {
        assert_eq!(clone_url("github.com/kitsune/booking"), "https://github.com/kitsune/booking");
        assert_eq!(clone_url(" https://github.com/kitsune/booking.git "), "https://github.com/kitsune/booking.git");
        assert_eq!(clone_url("git@github.com:kitsune/booking.git"), "git@github.com:kitsune/booking.git");
        assert_eq!(clone_url("/Users/me/code/booking"), "/Users/me/code/booking");
        assert_eq!(repo_path("https://github.com/kitsune/booking.git").as_deref(), Some("kitsune/booking"));
        assert_eq!(repo_path("git@github.com:kitsune/booking.git").as_deref(), Some("kitsune/booking"));
    }

    #[test]
    fn the_toast_says_where_it_is_linked_and_on_what() {
        let line = linked_line(Path::new("/work/kitsune-booking"), Some("main"), ProjectKind::Code, false);
        assert_eq!(line, "Linked at /work/kitsune-booking, a git repo on main. Give it a lead bot or a task when you’re ready.");
        assert!(linked_line(Path::new("/work/notes"), None, ProjectKind::Folder, false).contains("a folder, not a git repo"));
        // In Code mode a shell is open in the repo.
        let line = linked_line(Path::new("/work/kitsune-booking"), Some("main"), ProjectKind::Code, true);
        assert_eq!(line, "Linked at /work/kitsune-booking, a git repo on main. A shell is open in it.");
        assert!(!linked_line(Path::new("/work/notes"), None, ProjectKind::Folder, true).contains("shell"));
        assert_eq!(possessive("Alex’s company"), "Alex’s company’s");
        assert_eq!(possessive("Kilns"), "Kilns’");
    }
}
