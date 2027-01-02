//! Import existing projects, from the + menu in Companies and Code mode: many at once, from the repos in a folder
//! of yours or from what another coding app knows ([`loomfox_core::import`]). Each comes in linked
//! where it is; the other app is only read. Sessions that come with them wait in Code mode as
//! Idle (or Done) rows under their project and resume their own conversation when opened, never
//! by themselves.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AnyElement, Context, Entity, FontWeight, PathPromptOptions, SharedString, Window, div, prelude::*, px};
use loomfox_core::import::{self, FoundProject, Outcome, Roots, Scan, Waiting};

use crate::shell::Shell;
use crate::shell::pages::onboarding::{pill_button, probed};
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, CHEVRON_LEFT, FOLDER, GIT_BRANCH, LAYOUT_GRID, SEARCH, SQUARE_TERMINAL, TRIANGLE_ALERT, X, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::dialog::Dialog;
use crate::ui::input::TextInput;

/// The folders scan's key among [`ImportUi::scans`]; the apps go by their importer's id.
const FOLDERS: &str = "folders";
/// Session lines a project shows on the From another app sheet before "and N more".
const SESSION_LINES: usize = 3;
/// The dialog's own padding, which the lists bleed through to its edges.
const PAD: f32 = 24.0;
/// The sources sheet: 760 wide, less its padding, two cards and the gap between.
const CARD_W: f32 = (760.0 - 2.0 * PAD - 12.0) / 2.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum Step {
    #[default]
    Sources,
    Folders,
    FromApp,
    Done,
}

/// What a scan found, with the folders that already are projects of the company (by name), and
/// where each shown session ran (its branch, else its folder's name), read off the UI thread so
/// drawing the sheet never runs git.
#[derive(Clone, Debug)]
pub(in crate::shell) enum Seen {
    Looking,
    NotFound,
    Found { projects: Vec<FoundProject>, note: Option<String>, already: HashMap<PathBuf, String>, places: HashMap<PathBuf, String> },
    Failed(String),
}

#[derive(Default)]
pub(in crate::shell) struct ImportUi {
    pub open: bool,
    pub step: Step,
    /// The folder Folders on this Mac looks in.
    pub dir: Option<PathBuf>,
    /// Each scan by key: [`FOLDERS`] or an importer's id.
    pub scans: HashMap<String, Seen>,
    /// What is ticked, by scan key. Nothing is ticked until you tick it.
    pub ticked: HashMap<String, HashSet<PathBuf>>,
    /// Find a project: filters the picking sheets' lists by name or folder.
    pub search: Option<Entity<TextInput>>,
    /// Each installed app's own icon, by importer id, read off the UI thread once.
    pub icons: HashMap<String, Arc<gpui::Image>>,
    /// The app picked on From another app.
    pub app: Option<String>,
    /// Bring open sessions too.
    pub sessions: bool,
    pub busy: bool,
    pub error: Option<String>,
    /// The last import: who it came from, and what it did.
    pub done: Option<(String, Outcome)>,
    /// Each project's sessions waiting in Code mode, by its folder (read once, then on change).
    pub waiting: RefCell<HashMap<PathBuf, Vec<Waiting>>>,
}

/// "today", "yesterday", "Tuesday" this week, else "in October".
pub(in crate::shell) fn when_words(then: u64, now: u64) -> String {
    let (at, today) = (loomfox_core::time::local(then), loomfox_core::time::local(now));
    let days = now.saturating_sub(then) / 86_400;
    if at.date == today.date {
        return t!("import.when.today").into();
    }
    if days < 2 && today.weekday == (at.weekday + 1) % 7 {
        return t!("import.when.yesterday").into();
    }
    if days < 7 {
        let key = format!("import.when.weekday_{}", at.weekday % 7);
        return t!(&key).into();
    }
    let month = at.date.get(5..7).and_then(|month| month.parse::<usize>().ok()).unwrap_or(1);
    let key = format!("import.when.month_{}", (month.saturating_sub(1) % 12) + 1);
    t!("import.when.in_month", month = t!(&key)).into()
}

/// "1 project", "3 projects": `import.{noun}_one` / `_other` in the app's language.
fn count(n: usize, noun: &str) -> String {
    crate::i18n::count(n, &format!("import.{noun}"))
}

/// The word under each app on the left: "5 projects", "14 folders", "9 recent".
fn app_count(id: &str, n: usize) -> String {
    match id {
        "claude-code" => count(n, "folders"),
        "cursor" => t!("import.recent", count = n).into(),
        _ => count(n, "projects"),
    }
}

/// Whether the app brings sessions along.
fn has_sessions(id: &str) -> bool {
    matches!(id, "orca" | "paseo" | "claude-code")
}

/// The app bundle an importer reads from, when the app has one (Claude Code is a command).
fn bundle_name(id: &str) -> Option<&'static str> {
    Some(match id {
        "orca" => "Orca.app",
        "paseo" => "Paseo.app",
        "cursor" => "Cursor.app",
        "conductor" => "Conductor.app",
        _ => return None,
    })
}

/// The `.icns` file an app bundle names as its icon (`CFBundleIconFile` in its Info.plist).
fn bundle_icon_file(bundle: &Path) -> Option<PathBuf> {
    let output = std::process::Command::new("plutil")
        .args(["-extract", "CFBundleIconFile", "raw", "-o", "-"])
        .arg(bundle.join("Contents/Info.plist"))
        .output()
        .ok()?;
    let name = String::from_utf8(output.stdout).ok()?.trim().to_string();
    if !output.status.success() || name.is_empty() || name.contains('/') {
        return None;
    }
    let file = if name.ends_with(".icns") { name } else { format!("{name}.icns") };
    Some(bundle.join("Contents/Resources").join(file)).filter(|path| path.is_file())
}

/// Each installed app's own icon as a small PNG, by importer id: found in `/Applications` or
/// `~/Applications` and converted with `sips` through a temporary file (macOS only).
fn app_icons(roots: &Roots) -> HashMap<String, Arc<gpui::Image>> {
    let mut icons = HashMap::new();
    if !cfg!(target_os = "macos") {
        return icons;
    }
    for importer in import::importers() {
        let id = importer.id();
        let Some(name) = bundle_name(id) else { continue };
        let Some(icns) = [roots.apps.join(name), roots.home.join("Applications").join(name)]
            .iter()
            .find_map(|bundle| bundle_icon_file(bundle))
        else {
            continue;
        };
        let png = std::env::temp_dir().join(format!("loomfox-app-icon-{}-{id}.png", std::process::id()));
        let made = std::process::Command::new("sips")
            .args(["-s", "format", "png", "-Z", "64"])
            .arg(&icns)
            .arg("--out")
            .arg(&png)
            .output()
            .is_ok_and(|output| output.status.success());
        let bytes = made.then(|| std::fs::read(&png).ok()).flatten();
        let _ = std::fs::remove_file(&png);
        if let Some(bytes) = bytes {
            icons.insert(id.to_string(), Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)));
        }
    }
    icons
}

/// Whether `project` matches what is typed in Find a project: its name or folder, any case.
fn matches(project: &FoundProject, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || project.name.to_lowercase().contains(&query)
        || project.path.to_string_lossy().to_lowercase().contains(&query)
}

/// Where each session a project shows ran: its branch, else its folder's name.
fn session_places(projects: &[FoundProject]) -> HashMap<PathBuf, String> {
    projects
        .iter()
        .flat_map(|project| project.sessions.iter().take(SESSION_LINES))
        .map(|session| {
            let place = loomfox_core::git::current_branch(&session.cwd)
                .unwrap_or_else(|| session.cwd.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default());
            (session.cwd.clone(), place)
        })
        .collect()
}

/// The agent's name for a session line.
fn agent_name(agent: &str) -> &'static str {
    match agent {
        "codex" => "Codex",
        _ => "Claude Code",
    }
}

/// The sessions line on the done sheet.
fn waiting_line(imported: &[import::Imported]) -> Option<String> {
    let with: Vec<&import::Imported> = imported.iter().filter(|made| made.sessions > 0).collect();
    let total: usize = with.iter().map(|made| made.sessions).sum();
    if total == 0 {
        return None;
    }
    let under = under_words(&with);
    Some(if total == 1 { t!("import.waits_one", under = under) } else { t!("import.waits_other", count = total, under = under) }.into())
}

/// Code mode's toast after an import, which it shows in place of the done sheet: its title, and
/// where the sessions wait (or that the projects are just linked), with what wasn't imported.
fn code_import_toast(from: &str, outcome: &Outcome) -> (String, String) {
    let imported = &outcome.imported;
    let title = t!("import.imported_from", projects = count(imported.len(), "projects"), from = from).into();
    let with: Vec<&import::Imported> = imported.iter().filter(|made| made.sessions > 0).collect();
    let total: usize = with.iter().map(|made| made.sessions).sum();
    let one = imported.len() == 1;
    let mut line: String = match with.as_slice() {
        [] if one => t!("import.linked_one").into(),
        [] => t!("import.linked_other").into(),
        with => {
            let under = under_words(with);
            match (one, total == 1) {
                (true, true) => t!("import.toast_its_session", under = under),
                (false, true) => t!("import.toast_their_session", under = under),
                (true, false) => t!("import.toast_its_sessions", count = total, under = under),
                (false, false) => t!("import.toast_their_sessions", count = total, under = under),
            }
            .into()
        },
    };
    match outcome.failed.as_slice() {
        [] => {},
        [(path, why)] => {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            line.push_str(&t!("import.one_failed", name = name, why = why));
        },
        failed => line.push_str(&t!("import.some_failed", count = failed.len())),
    }
    (title, line)
}

/// Where imported sessions wait: "clinic-portal", "a and b", "3 projects".
fn under_words(with: &[&import::Imported]) -> String {
    match with {
        [one] => one.name.clone(),
        [a, b] => t!("import.a_and_b", a = a.name, b = b.name).into(),
        many => count(many.len(), "projects"),
    }
}

/// A row's line on the done sheet: "Linked at ~/code/x · 3 worktrees · 2 sessions ready to resume".
fn done_line(made: &import::Imported) -> String {
    let mut line: String = t!("import.linked_at", path = crate::shell::display_path(&made.path)).into();
    if made.worktrees > 0 {
        line.push_str(&format!(" · {}", count(made.worktrees, "worktrees")));
    }
    if made.sessions > 0 {
        line.push_str(&format!(" · {}", count(made.sessions, "ready_sessions")));
    }
    line
}

impl Shell {
    /// Opens Import existing projects at its first sheet, and looks at every source.
    pub(in crate::shell) fn open_import_sheet(&mut self, cx: &mut Context<Self>) {
        let ui = &mut self.projects.add.import;
        ui.open = true;
        ui.step = Step::Sources;
        ui.error = None;
        ui.sessions = true;
        ui.ticked.clear();
        match &ui.search {
            Some(search) => search.update(cx, |input, cx| input.prefill("", cx)),
            None => {
                let search = cx.new(|cx| TextInput::new(cx).bare().placeholder(t!("import.find")));
                cx.observe(&search, |_, _, cx| cx.notify()).detach();
                self.projects.add.import.search = Some(search);
            },
        }
        let ui = &mut self.projects.add.import;
        if ui.dir.is_none() {
            let home = Roots::real().map(|roots| roots.home);
            ui.dir = home.map(|home| if home.join("code").is_dir() { home.join("code") } else { home });
        }
        self.scan_source(FOLDERS.to_string(), cx);
        for importer in import::importers() {
            self.scan_source(importer.id().to_string(), cx);
        }
        if self.projects.add.import.icons.is_empty() {
            let job = cx.background_executor().spawn(async move { Roots::real().map(|roots| app_icons(&roots)).unwrap_or_default() });
            cx.spawn(async move |this, cx| {
                let icons = job.await;
                let _ = this.update(cx, |this, cx| {
                    this.projects.add.import.icons = icons;
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Looks at one source off the UI thread: the folder, or an app.
    fn scan_source(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        let dir = self.projects.add.import.dir.clone();
        self.projects.add.import.scans.insert(key.clone(), Seen::Looking);
        let job_key = key.clone();
        let job = cx.background_executor().spawn(async move {
            let scan = if job_key == FOLDERS {
                match dir {
                    Some(dir) if dir.is_dir() => Ok(Scan::Found { projects: import::scan_folders(&dir), note: None }),
                    _ => Ok(Scan::NotFound),
                }
            } else {
                match (import::importer(&job_key), Roots::real()) {
                    (Some(importer), Some(roots)) => importer.scan(&roots),
                    _ => Ok(Scan::NotFound),
                }
            };
            match scan {
                Ok(Scan::NotFound) => Seen::NotFound,
                Ok(Scan::Found { projects, note }) => {
                    let already = projects
                        .iter()
                        .filter_map(|project| import::already(&company, &project.path).map(|name| (project.path.clone(), name)))
                        .collect();
                    let places = session_places(&projects);
                    Seen::Found { projects, note, already, places }
                },
                Err(error) => Seen::Failed(error),
            }
        });
        cx.spawn(async move |this, cx| {
            let found = job.await;
            let _ = this.update(cx, |this, cx| {
                this.projects.add.import.scans.insert(key, found);
                cx.notify();
            });
        })
        .detach();
    }

    fn import_go(&mut self, step: Step, cx: &mut Context<Self>) {
        let ui = &mut self.projects.add.import;
        ui.step = step;
        ui.error = None;
        if step == Step::FromApp && ui.app.is_none() {
            // The first app that has something, else the first.
            let first = import::importers()
                .into_iter()
                .map(|importer| importer.id().to_string())
                .find(|id| matches!(ui.scans.get(id), Some(Seen::Found { projects, .. }) if !projects.is_empty()));
            ui.app = first.or_else(|| import::importers().first().map(|importer| importer.id().to_string()));
        }
        cx.notify();
    }

    /// Change…: the folder picker, then a new look.
    fn change_import_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(String::from(t!("import.choose_folder")).into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                this.projects.add.import.dir = Some(path);
                this.scan_source(FOLDERS.to_string(), cx);
            });
        })
        .detach();
    }

    fn toggle_import(&mut self, key: &str, path: PathBuf, cx: &mut Context<Self>) {
        let ticked = self.projects.add.import.ticked.entry(key.to_string()).or_default();
        if !ticked.remove(&path) {
            ticked.insert(path);
        }
        cx.notify();
    }

    /// The scan key the sheet shows, and the projects ticked in it (in found order).
    fn import_picked(&self) -> (String, Vec<FoundProject>) {
        let ui = &self.projects.add.import;
        let key = match ui.step {
            Step::Folders => FOLDERS.to_string(),
            _ => ui.app.clone().unwrap_or_default(),
        };
        let ticked = ui.ticked.get(&key);
        let picked = match ui.scans.get(&key) {
            Some(Seen::Found { projects, already, .. }) => projects
                .iter()
                .filter(|project| !already.contains_key(&project.path) && ticked.is_some_and(|ticked| ticked.contains(&project.path)))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        (key, picked)
    }

    /// Import N projects: links each ticked folder, then the done sheet. In Code mode there is no
    /// done sheet: the sheet closes on the first project (the one with sessions, if any) open
    /// in the sidebar with its You row selected, and a toast with Undo says it.
    fn import_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (key, mut picked) = self.import_picked();
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        if picked.is_empty() || self.projects.add.import.busy {
            return;
        }
        let ui = &mut self.projects.add.import;
        let from = if key == FOLDERS {
            ui.dir.as_deref().map(crate::shell::display_path).unwrap_or_default()
        } else {
            import::importer(&key).map(|importer| importer.name().to_string()).unwrap_or_default()
        };
        let sessions = key != FOLDERS && has_sessions(&key) && ui.sessions;
        // A folder that isn't a repo has no row to resume in: its sessions stay behind.
        for project in &mut picked {
            if !project.repo {
                project.sessions.clear();
            }
        }
        ui.busy = true;
        ui.error = None;
        cx.notify();
        let job_from = from.clone();
        let code = self.mode == crate::shell::CODE_MODE;
        let job_company = company.clone();
        let job = cx.background_executor().spawn(async move { import::import(&job_company, &picked, sessions, &job_from) });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.reload(cx);
                for made in &outcome.imported {
                    this.projects.add.new_ids.insert((company.clone(), made.id.clone()));
                }
                let ui = &mut this.projects.add.import;
                ui.busy = false;
                ui.waiting.borrow_mut().clear();
                if outcome.imported.is_empty() {
                    ui.error = Some(match outcome.failed.first() {
                        Some((_, why)) => why.clone(),
                        None => t!("import.nothing_imported").into(),
                    });
                } else if code {
                    ui.open = false;
                    let (title, line) = code_import_toast(&from, &outcome);
                    let first = outcome.imported.iter().find(|made| made.sessions > 0).or(outcome.imported.first()).map(|made| made.id.clone());
                    let undo = outcome.imported.iter().map(|made| made.id.clone()).collect();
                    if let Some(first) = &first {
                        this.land_on_project(first, window, cx);
                    }
                    let toast = crate::shell::organisms::add_project::AddToast { seq: 0, company: company.clone(), id: first, title, line, undo, ok: true };
                    this.show_add_toast(toast, cx);
                } else {
                    ui.done = Some((from, outcome));
                    ui.step = Step::Done;
                }
                // What is a project now shows so on the sheets.
                let keys: Vec<String> = this.projects.add.import.scans.keys().cloned().collect();
                for key in keys {
                    this.scan_source(key, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn close_import(&mut self, cx: &mut Context<Self>) {
        self.projects.add.import.open = false;
        cx.notify();
    }

    /// The sessions brought into the project at `project_dir` that wait to be opened.
    pub(in crate::shell) fn waiting_sessions(&self, project_dir: &Path) -> Vec<Waiting> {
        let ui = &self.projects.add.import;
        if let Some(known) = ui.waiting.borrow().get(project_dir) {
            return known.clone();
        }
        let read = import::waiting(project_dir);
        ui.waiting.borrow_mut().insert(project_dir.to_path_buf(), read.clone());
        read
    }

    /// Opens a waiting session: its agent resumes its own conversation in the folder it ran in,
    /// in a tab on the project's main row; it waits no more.
    pub(in crate::shell) fn open_waiting(&mut self, ix: usize, waiting: Waiting, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.current_company().and_then(|company| company.projects.get(ix)).cloned() else { return };
        let Some(main) = project.repo.clone() else { return };
        let spec = self
            .agents
            .specs
            .iter()
            .find(|spec| spec.id == waiting.agent)
            .cloned()
            .or_else(|| loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == waiting.agent));
        let Some(mut spec) = spec else {
            eprintln!("loomfox: {} isn't set up in Settings › Agents", waiting.agent);
            return;
        };
        let (args, resumed) = loomfox_host::launch::resume_args(spec.caps, &spec.args, Some(&waiting.conversation));
        if !resumed {
            eprintln!("loomfox: {} can't resume this conversation", spec.name);
            return;
        }
        spec.args = args;
        let cwd = if waiting.cwd.is_dir() { waiting.cwd.clone() } else { main.clone() };
        self.select_worktree(Some(main.clone()), window, cx);
        self.open_tab_in(&main, Some(cwd), crate::shell::organisms::terminal_view::Launch::Agent(spec), None, None, cx);
        self.forget_waiting(&project.path, &waiting.conversation, cx);
    }

    /// A waiting session closed (or opened): its row goes; nothing on disk but the list changes.
    pub(in crate::shell) fn forget_waiting(&mut self, project_dir: &Path, conversation: &str, cx: &mut Context<Self>) {
        if let Err(error) = import::forget(project_dir, conversation) {
            eprintln!("loomfox: {error}");
        }
        self.projects.add.import.waiting.borrow_mut().remove(project_dir);
        cx.notify();
    }

    /// The sheets, one at a time.
    pub(in crate::shell) fn import_sheet(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ui = &self.projects.add.import;
        let (width, header, body, footer) = match ui.step {
            Step::Sources => self.sources_sheet(theme, cx),
            Step::Folders => self.folders_sheet(theme, cx),
            Step::FromApp => self.app_sheet(theme, cx),
            Step::Done => self.done_sheet(theme, cx),
        };
        let mut dialog = Dialog::new("import-sheet", ui.open)
            .width(px(width))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.close_import(cx);
                }
            }))
            .child(div().w_full().min_w_0().flex().flex_col().child(header).child(body));
        if let Some(footer) = footer {
            dialog = dialog.footer(footer);
        }
        dialog.into_any_element()
    }

    /// A sheet's title and line, with the back arrow on the sheets after the first.
    fn import_header(&self, title: String, line: String, back: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_start()
            .gap(px(12.0))
            .pb(px(14.0))
            .when(back, |this| {
                this.child(probed(
                    "import-back",
                    div()
                        .id("import-back")
                        .flex_none()
                        .size(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|style| style.bg(brand::panel_raised()))
                        .on_click(cx.listener(|this, _, _, cx| this.import_go(Step::Sources, cx)))
                        .child(icon(CHEVRON_LEFT).size(px(14.0)).text_color(theme.foreground)),
                ))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(line)),
            )
            .into_any_element()
    }

    fn sources_sheet(&self, theme: &Theme, cx: &mut Context<Self>) -> (f32, AnyElement, AnyElement, Option<AnyElement>) {
        let ui = &self.projects.add.import;
        let company = self.current_company().map(|company| company.name.clone()).unwrap_or_default();
        let header = self.import_header(
            t!("import.title").into(),
            t!("import.subtitle", company = company).into(),
            false,
            theme,
            cx,
        );
        let chip = |text: String| {
            div()
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(999.0))
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .font_features(crate::tokens::fonts::numeric())
                .text_color(theme.foreground)
                .child(text)
        };
        let dir = ui.dir.as_deref().map(crate::shell::display_path).unwrap_or_else(|| "~/code".into());
        let folders_chip: String = match ui.scans.get(FOLDERS) {
            Some(Seen::Found { projects, .. }) => {
                let repos = projects.iter().filter(|project| project.repo).count();
                t!("import.repos_in", repos = count(repos, "repos"), dir = dir).into()
            },
            Some(Seen::Looking) | None => t!("import.looking_in_dir", dir = dir).into(),
            _ => t!("import.nothing_in_dir", dir = dir).into(),
        };
        let mut apps: Vec<AnyElement> = Vec::new();
        let mut looking = false;
        for importer in import::importers() {
            match ui.scans.get(importer.id()) {
                Some(Seen::Found { projects, .. }) if !projects.is_empty() => {
                    apps.push(chip(format!("{} · {}", importer.name(), projects.len())).into_any_element());
                },
                Some(Seen::Looking) | None => looking = true,
                _ => {},
            }
        }
        if apps.is_empty() {
            apps.push(chip(if looking { t!("import.looking").into() } else { t!("import.no_apps").into() }).into_any_element());
        }
        let card = |id: &'static str, glyph: &'static [u8], title: std::borrow::Cow<'static, str>, line: std::borrow::Cow<'static, str>, chips: Vec<AnyElement>, step: Step| {
            // Half the sheet each: text wraps only in a box of known width. The probe sits on the
            // title (a wrapper around the card would size it to its text).
            div()
                    .id(id)
                    .w(px(CARD_W))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .p(px(16.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(brand::panel_raised())
                    .cursor_pointer()
                    .hover(|style| style.border_color(brand::fox_orange()))
                    .on_click(cx.listener(move |this, _, _, cx| this.import_go(step, cx)))
                    .child(
                        div()
                            .size(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.0))
                            .bg(theme.background)
                            .child(icon(glyph).size(px(16.0)).text_color(theme.foreground)),
                    )
                    .child(probed(id, div().w_full().pt(px(4.0)).text_base().font_weight(FontWeight::SEMIBOLD).child(title)))
                    .child(div().w_full().text_sm().text_color(theme.muted_foreground).child(line))
                    .child(div().pt(px(10.0)).mt_auto().flex().flex_wrap().gap(px(6.0)).children(chips))
        };
        let body = div()
            .w_full()
            .pt(px(16.0))
            .border_t_1()
            .border_color(theme.border)
            .flex()
            .gap(px(12.0))
            .child(card(
                "import-folders-card",
                FOLDER,
                t!("import.folders_on_mac"),
                t!("import.folders_card_line"),
                vec![chip(folders_chip).into_any_element()],
                Step::Folders,
            ))
            .child(card(
                "import-app-card",
                LAYOUT_GRID,
                t!("import.from_app"),
                t!("import.from_app_card_line"),
                apps,
                Step::FromApp,
            ))
            .into_any_element();
        (760.0, header, body, None)
    }

    /// The footer of the picking sheets: its note, Cancel and Import N projects.
    fn import_footer(&self, note: Option<String>, n: Option<usize>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.projects.add.import.busy;
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_1().min_w_0().text_xs().text_color(theme.muted_foreground).children(note))
            .child(probed(
                "import-cancel",
                Button::new("import-cancel", t!("common.cancel")).variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| this.close_import(cx))),
            ))
            .when_some(n, |this, n| {
                let label: String = if busy { t!("import.importing").into() } else { t!("import.import_n", projects = count(n, "projects")).into() };
                let shell = cx.entity().downgrade();
                this.child(probed(
                    "import-go",
                    pill_button("import-go", label, false, move |_, window, cx| {
                        let _ = shell.update(cx, |this, cx| this.import_now(window, cx));
                    })
                    .when(n == 0, |this| this.opacity(0.5)),
                ))
            })
            .into_any_element()
    }

    /// A ticked row: its box, name, lines under it and a chip at the right; greyed when it
    /// already is a project.
    #[allow(clippy::too_many_arguments)]
    fn pick_row(
        &self,
        key: &str,
        n: usize,
        project: &FoundProject,
        already: Option<&String>,
        sub: String,
        lines: Vec<AnyElement>,
        chip: Option<(Option<&'static [u8]>, String)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = already.is_none()
            && self.projects.add.import.ticked.get(key).is_some_and(|ticked| ticked.contains(&project.path));
        let (key_owned, path) = (key.to_string(), project.path.clone());
        let chip = chip.map(|(glyph, text)| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .font_features(crate::tokens::fonts::numeric())
                .text_color(theme.foreground)
                .children(glyph.map(|glyph| icon(glyph).size(px(11.0)).text_color(theme.muted_foreground)))
                .child(text)
        });
        let id = SharedString::from(format!("import-row-{n}"));
        let row = div()
            .id(id.clone())
            .flex()
            .items_start()
            .gap(px(12.0))
            .px(px(PAD))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.border)
            .when(already.is_some(), |this| this.opacity(0.5))
            .when(already.is_none(), |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(brand::panel_raised()))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_import(&key_owned, path.clone(), cx)))
            })
            .child(div().pt(px(2.0)).child(Checkbox::new(SharedString::from(format!("import-box-{n}")), on).disabled(already.is_some())))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(project.name.clone()))
                    .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).truncate().child(sub))
                    .children(lines),
            )
            .children(chip);
        crate::shell::templates::companies::probed_wide(id.to_string(), row)
    }

    /// The scrolling list of found folders; a line saying so when Find a project matches none.
    fn pick_list(&self, rows: Vec<AnyElement>, id: &'static str, max: f32, theme: &Theme) -> AnyElement {
        let rows = if rows.is_empty() { vec![self.quiet_line(&t!("import.no_match"), theme)] } else { rows };
        div().id(id).max_h(px(max)).overflow_y_scroll().flex().flex_col().children(rows).into_any_element()
    }

    /// What is typed in Find a project.
    fn import_query(&self, cx: &gpui::App) -> String {
        self.projects.add.import.search.as_ref().map(|search| search.read(cx).text().to_string()).unwrap_or_default()
    }

    /// The folders the list of scan `key` shows that can be ticked: matching Find a project and
    /// not a project yet.
    fn import_shown(&self, key: &str, cx: &gpui::App) -> Vec<PathBuf> {
        let query = self.import_query(cx);
        match self.projects.add.import.scans.get(key) {
            Some(Seen::Found { projects, already, .. }) => projects
                .iter()
                .filter(|project| !already.contains_key(&project.path) && matches(project, &query))
                .map(|project| project.path.clone())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Tick all: ticks every folder the list shows; Untick all when they all are.
    fn tick_all(&mut self, key: &str, cx: &mut Context<Self>) {
        let shown = self.import_shown(key, cx);
        let ticked = self.projects.add.import.ticked.entry(key.to_string()).or_default();
        if shown.iter().all(|path| ticked.contains(path)) {
            for path in &shown {
                ticked.remove(path);
            }
        } else {
            ticked.extend(shown);
        }
        cx.notify();
    }

    /// Find a project, above a picking sheet's list, with Tick all at its right.
    fn import_search(&self, key: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(search) = self.projects.add.import.search.clone() else { return div().into_any_element() };
        let shown = self.import_shown(key, cx);
        let ticked = self.projects.add.import.ticked.get(key);
        let all = !shown.is_empty() && shown.iter().all(|path| ticked.is_some_and(|ticked| ticked.contains(path)));
        let label: String = if all { t!("import.untick_all").into() } else { t!("import.tick_all").into() };
        let key = key.to_string();
        let button = (!shown.is_empty()).then(|| {
            probed(
                "import-all",
                Button::new("import-all", label)
                    .variant(ButtonVariant::Outline)
                    .on_click(cx.listener(move |this, _, _, cx| this.tick_all(&key, cx))),
            )
        });
        crate::shell::templates::companies::probed_wide(
            "import-search",
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(PAD))
                .py(px(8.0))
                .border_t_1()
                .border_color(theme.border)
                .child(icon(SEARCH).size(px(14.0)).text_color(theme.muted_foreground))
                .child(div().flex_1().min_w_0().text_sm().child(search))
                .children(button),
        )
    }

    fn folders_sheet(&self, theme: &Theme, cx: &mut Context<Self>) -> (f32, AnyElement, AnyElement, Option<AnyElement>) {
        let ui = &self.projects.add.import;
        let company = self.current_company().map(|company| company.name.clone()).unwrap_or_default();
        let header = self.import_header(
            t!("import.folders_on_mac").into(),
            t!("import.folders_sub", company = company).into(),
            true,
            theme,
            cx,
        );
        let dir = ui.dir.as_deref().map(crate::shell::display_path).unwrap_or_default();
        let ticked = self.import_picked().1.len();
        let (rows, found_line): (Vec<AnyElement>, String) = match ui.scans.get(FOLDERS) {
            Some(Seen::Found { projects, already, .. }) => {
                let query = self.import_query(cx);
                let rows = projects
                    .iter()
                    .enumerate()
                    .filter(|(_, project)| matches(project, &query))
                    .map(|(n, project)| {
                        let taken = already.get(&project.path);
                        let sub = match taken {
                            Some(name) => t!("import.already_project", name = name).into(),
                            None if !project.repo => t!("import.folder_not_repo").into(),
                            None if project.worktrees.is_empty() => crate::shell::display_path(&project.path),
                            None => format!(
                                "{} · {}",
                                crate::shell::display_path(&project.path),
                                count(project.worktrees.len(), "worktrees")
                            ),
                        };
                        let chip = project.branch.clone().filter(|_| taken.is_none()).map(|branch| (Some(GIT_BRANCH), branch));
                        self.pick_row(FOLDERS, n, project, taken, sub, Vec::new(), chip, theme, cx)
                    })
                    .collect();
                (rows, t!("import.found_ticked", found = projects.len(), ticked = ticked).into())
            },
            Some(Seen::Looking) | None => (vec![self.quiet_line(&t!("import.looking"), theme)], String::new()),
            Some(Seen::Failed(error)) => (vec![self.quiet_line(error, theme)], String::new()),
            Some(Seen::NotFound) => (vec![self.quiet_line(&t!("import.folder_gone"), theme)], String::new()),
        };
        let looking = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .px(px(PAD))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.border)
            .text_sm()
            .child(div().text_color(theme.muted_foreground).child(t!("import.looking_in")))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(dir))
            .child(probed(
                "import-change-dir",
                Button::new("import-change-dir", t!("import.change"))
                    .variant(ButtonVariant::Outline)
                    .on_click(cx.listener(|this, _, window, cx| this.change_import_dir(window, cx))),
            ))
            .child(div().ml_auto().text_color(theme.muted_foreground).font_features(crate::tokens::fonts::numeric()).child(found_line));
        let body = div()
            .mx(px(-PAD))
            .flex()
            .flex_col()
            .child(looking)
            .child(self.import_search(FOLDERS, theme, cx))
            .child(self.pick_list(rows, "import-folder-list", 400.0, theme))
            .when_some(ui.error.clone(), |this, error| this.child(div().px(px(PAD)).pt(px(10.0)).child(crate::shell::organisms::tasks::error_box(error, theme))))
            .into_any_element();
        let footer = self.import_footer(
            Some(t!("import.worktrees_note").into()),
            Some(ticked),
            theme,
            cx,
        );
        (720.0, header, body, Some(footer))
    }

    fn quiet_line(&self, text: &str, theme: &Theme) -> AnyElement {
        div().px(px(PAD)).py(px(14.0)).text_sm().text_color(theme.muted_foreground).child(text.to_string()).into_any_element()
    }

    fn app_sheet(&self, theme: &Theme, cx: &mut Context<Self>) -> (f32, AnyElement, AnyElement, Option<AnyElement>) {
        let ui = &self.projects.add.import;
        let header = self.import_header(
            t!("import.from_app").into(),
            t!("import.from_app_sub").into(),
            true,
            theme,
            cx,
        );
        let picked_id = ui.app.clone().unwrap_or_default();
        // The apps, on the left.
        let apps: Vec<AnyElement> = import::importers()
            .into_iter()
            .enumerate()
            .map(|(n, importer)| {
                let id = importer.id().to_string();
                let (words, missing): (String, bool) = match ui.scans.get(&id) {
                    Some(Seen::Found { projects, .. }) => (app_count(&id, projects.len()), false),
                    Some(Seen::NotFound) => (t!("import.not_found").into(), true),
                    Some(Seen::Failed(_)) => (t!("import.couldnt_read").into(), true),
                    Some(Seen::Looking) | None => (t!("import.looking").into(), false),
                };
                let on = id == picked_id;
                let letters: String = match importer.id() {
                    "claude-code" => "C".into(),
                    "cursor" => "Cu".into(),
                    "conductor" => "Co".into(),
                    _ => importer.name().chars().take(1).collect(),
                };
                // The installed app's own icon; else the agent's mark Loomfox ships (Claude
                // Code, Cursor); else its letters.
                let mark: AnyElement = match (ui.icons.get(&id), importer.id()) {
                    (Some(image), _) => gpui::img(image.clone()).flex_none().size(px(26.0)).rounded(px(6.0)).into_any_element(),
                    (None, "claude-code") => crate::shell::atoms::logos::agent_mark("claude", importer.name(), 26.0).into_any_element(),
                    (None, "cursor") => crate::shell::atoms::logos::agent_mark("cursor-agent", importer.name(), 26.0).into_any_element(),
                    _ => div()
                        .flex_none()
                        .size(px(26.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.0))
                        .bg(theme.background)
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if missing { theme.muted_foreground } else { brand::fox_orange() })
                        .child(letters)
                        .into_any_element(),
                };
                crate::shell::templates::companies::probed_wide(
                    format!("import-app-{id}"),
                    div()
                        .id(("import-app", n))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(10.0))
                        .py(px(9.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .when(on, |this| this.bg(brand::panel_raised()))
                        .hover(|style| style.bg(brand::panel_raised()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.projects.add.import.app = Some(id.clone());
                            this.projects.add.import.error = None;
                            cx.notify();
                        }))
                        .child(div().flex_none().when(missing, |this| this.opacity(0.5)).child(mark))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if missing { theme.muted_foreground } else { theme.foreground })
                                .child(importer.name()),
                        )
                        .child(div().flex_none().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(words)),
                )
            })
            .collect();
        let left = div()
            .w(px(260.0))
            .flex_none()
            .p(px(10.0))
            .border_r_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(apps);
        let name = import::importer(&picked_id).map(|importer| importer.name()).unwrap_or_default();
        let (right, note, n) = match ui.scans.get(&picked_id) {
            Some(Seen::Found { projects, note, already, places }) if !projects.is_empty() => {
                self.app_projects(&picked_id, name, projects, note.clone(), already, places, theme, cx)
            },
            Some(Seen::Found { note, .. }) => {
                let text = note.clone().unwrap_or_else(|| t!("import.no_projects_to_bring", name = name).into());
                (self.app_missing(&picked_id, name, Some(text), theme, cx), Some(t!("import.nothing_from_missing").into()), None)
            },
            Some(Seen::NotFound) | Some(Seen::Failed(_)) => {
                (self.app_missing(&picked_id, name, None, theme, cx), Some(t!("import.nothing_from_missing").into()), None)
            },
            Some(Seen::Looking) | None => (self.quiet_line(&t!("import.looking"), theme), None, None),
        };
        let body = div()
            .mx(px(-PAD))
            .border_t_1()
            .border_color(theme.border)
            .flex()
            .child(left)
            .child(div().flex_1().min_w_0().flex().flex_col().child(right).when_some(ui.error.clone(), |this, error| {
                this.child(div().px(px(PAD)).pb(px(10.0)).child(crate::shell::organisms::tasks::error_box(error, theme)))
            }))
            .into_any_element();
        let footer = self.import_footer(note, n, theme, cx);
        (940.0, header, body, Some(footer))
    }

    /// An app's projects to tick, with its sessions under each.
    #[allow(clippy::too_many_arguments)]
    fn app_projects(
        &self,
        id: &str,
        name: &str,
        projects: &[FoundProject],
        note: Option<String>,
        already: &HashMap<PathBuf, String>,
        places: &HashMap<PathBuf, String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<String>, Option<usize>) {
        let now = loomfox_core::time::now_secs();
        let total = projects.len();
        let intro_rest = match id {
            "claude-code" => t!("import.intro_claude", folders = count(total, "folders")),
            "cursor" => t!("import.intro_cursor", count = total),
            "paseo" => t!("import.intro_paseo", projects = count(total, "projects")),
            // Over Code mode the sessions resume right here.
            _ if self.mode == crate::shell::CODE_MODE => t!("import.intro_code", projects = count(total, "projects")),
            _ => t!("import.intro_companies", projects = count(total, "projects")),
        };
        let intro = div()
            .px(px(PAD))
            .py(px(12.0))
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(div().child(gpui::StyledText::new(format!("{name}{intro_rest}")).with_highlights([(
                0..name.len(),
                gpui::HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), color: Some(theme.foreground), ..Default::default() },
            )])));
        let query = self.import_query(cx);
        let rows: Vec<AnyElement> = projects
            .iter()
            .enumerate()
            .filter(|(_, project)| matches(project, &query))
            .map(|(n, project)| {
                let taken = already.get(&project.path);
                let path = crate::shell::display_path(&project.path);
                let (sub, chip, lines) = match id {
                    "claude-code" => {
                        let last = project.last.map(|last| String::from(t!("import.last_when", when = when_words(last, now)))).unwrap_or_default();
                        let talks = count(project.conversations, "conversations");
                        match taken {
                            Some(project_name) => (format!("{path}{last}"), Some((None, t!("import.already_project", name = project_name).into())), Vec::new()),
                            None if !project.repo => (format!("{path} · {talks}"), Some((None, t!("import.not_a_repo").into())), Vec::new()),
                            None => (format!("{path}{last}"), Some((None, talks)), Vec::new()),
                        }
                    },
                    "cursor" => {
                        let opened = project.last.map(|last| when_words(last, now)).unwrap_or_default();
                        let sub: String = if project.repo {
                            t!("import.path_opened", path = path, when = opened).into()
                        } else {
                            t!("import.path_not_repo_opened", path = path, when = opened).into()
                        };
                        (sub, taken.map(|name| (None, t!("import.already_project", name = name).into())), Vec::new())
                    },
                    _ => {
                        let lines = if taken.is_some() { Vec::new() } else { self.app_project_lines(project, places, theme) };
                        (path, taken.map(|name| (None, t!("import.already_project", name = name).into())), lines)
                    },
                };
                self.pick_row(id, n, project, taken, sub, lines, chip, theme, cx)
            })
            .collect();
        let sessions_toggle = has_sessions(id).then(|| {
            let on = self.projects.add.import.sessions;
            crate::shell::templates::companies::probed_wide(
                "import-sessions",
                div()
                    .id("import-sessions")
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    .px(px(PAD))
                    .py(px(12.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.projects.add.import.sessions = !this.projects.add.import.sessions;
                        cx.notify();
                    }))
                    .child(div().pt(px(1.0)).child(Checkbox::new("import-sessions-box", on)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t!("import.bring_sessions")))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(t!("import.bring_sessions_help")),
                            ),
                    ),
            )
        });
        let skipped = projects.iter().filter(|project| already.contains_key(&project.path)).count();
        let footer_note: Option<String> = match id {
            "claude-code" => Some(t!("import.note_claude").into()),
            "cursor" => Some(t!("import.note_cursor").into()),
            "paseo" => Some(t!("import.note_paseo").into()),
            _ if skipped == 1 => Some(t!("import.skipped_one").into()),
            _ if skipped > 1 => Some(t!("import.skipped_other", count = skipped).into()),
            _ => None,
        };
        let footer_note = match (footer_note, note) {
            (Some(a), Some(b)) => Some(format!("{a} {b}")),
            (a, b) => a.or(b),
        };
        let ticked = self.import_picked().1.len();
        let right = div()
            .flex()
            .flex_col()
            .child(intro)
            .child(self.import_search(id, theme, cx))
            .child(self.pick_list(rows, "import-app-list", 380.0, theme))
            .children(sessions_toggle)
            .into_any_element();
        (right, footer_note, Some(ticked))
    }

    /// Under an Orca or Paseo project: its worktrees, and each session that would come.
    fn app_project_lines(&self, project: &FoundProject, places: &HashMap<PathBuf, String>, theme: &Theme) -> Vec<AnyElement> {
        let line = |mark: AnyElement, text: String| {
            div()
                .pt(px(4.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_xs()
                .text_color(theme.foreground)
                .child(div().flex_none().w(px(12.0)).flex().justify_center().child(mark))
                .child(div().min_w_0().truncate().child(text))
                .into_any_element()
        };
        let dot = |color: gpui::Hsla| div().size(px(6.0)).rounded(px(3.0)).bg(color).into_any_element();
        let branch = || icon(GIT_BRANCH).size(px(11.0)).text_color(theme.muted_foreground).into_any_element();
        let mut out = Vec::new();
        out.push(match project.worktrees.len() {
            0 => line(branch(), t!("import.branch_only", branch = project.branch.as_deref().unwrap_or("main")).into()),
            n => line(branch(), format!("{}: {}", count(n, "worktrees"), project.worktrees.join(", "))),
        });
        if project.sessions.is_empty() {
            out.push(line(dot(theme.muted_foreground), t!("import.no_open_sessions").into()));
        }
        for session in project.sessions.iter().take(SESSION_LINES) {
            let place = places.get(&session.cwd).cloned().unwrap_or_default();
            let (color, tail) = if session.done {
                (brand::success(), t!("import.session_finished"))
            } else {
                (brand::fox_orange(), t!("import.session_resumes"))
            };
            out.push(line(dot(color), t!("import.session_line", agent = agent_name(&session.agent), place = place, tail = tail).into()));
        }
        if project.sessions.len() > SESSION_LINES {
            out.push(line(div().into_any_element(), t!("import.and_more", count = project.sessions.len() - SESSION_LINES).into()));
        }
        out
    }

    /// An app that isn't on this Mac (or has nothing to read): where to go instead.
    fn app_missing(&self, id: &str, name: &str, text: Option<String>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let text = text.unwrap_or_else(|| {
            if id == "conductor" { t!("import.missing_workspaces", name = name) } else { t!("import.missing_projects", name = name) }.into()
        });
        let found = matches!(self.projects.add.import.scans.get(id), Some(Seen::Found { .. }));
        let key = id.to_string();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(PAD))
                    .py(px(12.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t!("import.pick_another")),
            )
            .child(
                div()
                    .px(px(32.0))
                    .py(px(28.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .when(!found, |this| this.child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(t!("import.not_on_mac", name = name))))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(text))
                    .child(
                        div()
                            .pt(px(8.0))
                            .flex()
                            .gap(px(8.0))
                            .child(probed(
                                "import-missing-folders",
                                Button::new("import-missing-folders", t!("import.folders_on_mac"))
                                    .variant(ButtonVariant::Outline)
                                    .on_click(cx.listener(|this, _, _, cx| this.import_go(Step::Folders, cx))),
                            ))
                            .child(probed(
                                "import-look-again",
                                Button::new("import-look-again", t!("import.look_again"))
                                    .variant(ButtonVariant::Outline)
                                    .on_click(cx.listener(move |this, _, _, cx| this.scan_source(key.clone(), cx))),
                            )),
                    ),
            )
            .into_any_element()
    }

    fn done_sheet(&self, theme: &Theme, cx: &mut Context<Self>) -> (f32, AnyElement, AnyElement, Option<AnyElement>) {
        let Some((from, outcome)) = &self.projects.add.import.done else {
            return (560.0, div().into_any_element(), div().into_any_element(), None);
        };
        let header = self.import_header(
            t!("import.imported_from", projects = count(outcome.imported.len(), "projects"), from = from).into(),
            t!("import.done_line").into(),
            false,
            theme,
            cx,
        );
        let row = |glyph: &'static [u8], ok: bool, name: String, line: String| {
            div()
                .flex()
                .items_start()
                .gap(px(12.0))
                .px(px(PAD))
                .py(px(10.0))
                .border_t_1()
                .border_color(theme.border)
                .child(
                    div()
                        .mt(px(2.0))
                        .flex_none()
                        .size(px(18.0))
                        .rounded(px(9.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(if ok { brand::success().opacity(0.18) } else { theme.destructive.opacity(0.18) })
                        .child(icon(glyph).size(px(11.0)).text_color(if ok { brand::success() } else { theme.destructive })),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(name))
                        .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(line)),
                )
                .into_any_element()
        };
        let mut rows: Vec<AnyElement> = outcome.imported.iter().map(|made| row(CHECK, true, made.name.clone(), done_line(made))).collect();
        rows.extend(outcome.failed.iter().map(|(path, why)| {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            row(TRIANGLE_ALERT, false, name, why.clone())
        }));
        let waiting = waiting_line(&outcome.imported).map(|line| {
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .px(px(PAD))
                .py(px(12.0))
                .border_t_1()
                .border_color(theme.border)
                .text_sm()
                .child(icon(SQUARE_TERMINAL).size(px(14.0)).text_color(theme.muted_foreground))
                .child(div().min_w_0().child(line))
        });
        let body = div()
            .mx(px(-PAD))
            .flex()
            .flex_col()
            .child(self.pick_list(rows, "import-done-list", 360.0, theme))
            .children(waiting)
            .into_any_element();
        let from_app = import::importers().iter().any(|importer| importer.name() == from);
        let note = from_app.then(|| String::from(t!("import.app_unchanged", from = from)));
        let shell = cx.entity().downgrade();
        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_1().min_w_0().text_xs().text_color(theme.muted_foreground).children(note))
            .child(probed(
                "import-more",
                Button::new("import-more", t!("import.import_more"))
                    .variant(ButtonVariant::Outline)
                    .on_click(cx.listener(|this, _, _, cx| this.import_go(Step::Sources, cx))),
            ))
            .child(probed(
                "import-done",
                pill_button("import-done", t!("import.done").into(), false, move |_, _, cx| {
                    let _ = shell.update(cx, |this, cx| this.close_import(cx));
                }),
            ))
            .into_any_element();
        (640.0, header, body, Some(footer))
    }

    /// A session brought from another app, waiting under its project in Code mode: Idle (or
    /// Done), resumed only when you click it; × lets it go.
    pub(in crate::shell) fn waiting_row(&self, ix: usize, n: usize, waiting: &Waiting, nested: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let glyph = if waiting.done { crate::shell::atoms::glyphs::Glyph::Done } else { crate::shell::atoms::glyphs::Glyph::Idle };
        let name = agent_name(&waiting.agent);
        // Nested under You it names where it resumes only when that isn't your checkout.
        let main = self.current_company().and_then(|company| company.projects.get(ix)).and_then(|project| project.repo.clone());
        let place = (!nested || main.as_deref() != Some(waiting.cwd.as_path())).then(|| {
            loomfox_core::git::current_branch(&waiting.cwd)
                .unwrap_or_else(|| waiting.cwd.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default())
        });
        let id = ix * 1000 + n;
        let group = SharedString::from(format!("waiting-{id}"));
        let open = waiting.clone();
        let project_dir = self.current_company().and_then(|company| company.projects.get(ix)).map(|project| project.path.clone());
        let conversation = waiting.conversation.clone();
        probed(
            format!("waiting-{ix}-{n}-{}", glyph.name()),
            div()
                .id(("left-waiting", id))
                .group(group.clone())
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(|style| style.bg(brand::panel_raised()))
                .on_click(cx.listener(move |this, _, window, cx| this.open_waiting(ix, open.clone(), window, cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .min_w_0()
                        .child(div().flex_none().child(crate::shell::organisms::menu::agent_mark(&waiting.agent, name, 13.0)))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(brand::cream()).child(name))
                        .child(
                            div()
                                .id(("left-waiting-close", id))
                                .flex_none()
                                .invisible()
                                .group_hover(group, |style| style.visible())
                                .size(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.0))
                                .hover(|style| style.bg(theme.background))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(dir) = &project_dir {
                                        this.forget_waiting(dir, &conversation, cx);
                                    }
                                }))
                                .child(icon(X).size(px(12.0)).text_color(theme.muted_foreground)),
                        ),
                )
                .child(
                    div()
                        .pl(px(20.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .min_w_0()
                        .text_xs()
                        .child(crate::shell::glyph_mark(glyph, 12.0, format!("waiting-{id}"), theme, cx))
                        // One line in a narrow sidebar: where it resumes beats which app it came from.
                        .child(div().flex_1().min_w_0().truncate().text_color(theme.muted_foreground).child(match place {
                            Some(place) => format!("{} · {place}", glyph.label()),
                            None => t!("import.waiting_from", state = glyph.label(), from = waiting.from).into(),
                        })),
                ),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(name: &str, worktrees: usize, sessions: usize) -> import::Imported {
        import::Imported { id: name.into(), name: name.into(), path: PathBuf::from(format!("/Users/a/code/{name}")), worktrees, sessions }
    }

    #[test]
    fn code_mode_lands_with_a_toast_that_says_where_the_sessions_wait() {
        let outcome = |imported: Vec<import::Imported>| Outcome { imported, ..Default::default() };
        let three = outcome(vec![made("kitsune-booking", 1, 2), made("slot-api", 0, 0), made("admin-site", 1, 0)]);
        assert_eq!(
            code_import_toast("Orca", &three),
            (
                "3 projects imported from Orca".to_string(),
                "Their 2 sessions wait under kitsune-booking as Idle rows. Click one to resume it; nothing runs until you do.".to_string()
            )
        );
        let one = outcome(vec![made("kitsune-booking", 0, 1)]);
        assert_eq!(
            code_import_toast("Orca", &one).1,
            "Its session waits under kitsune-booking as an Idle row. Click it to resume it; nothing runs until you do."
        );
        let none = outcome(vec![made("slot-api", 0, 0), made("admin-site", 0, 0)]);
        assert_eq!(code_import_toast("~/code", &none).1, "They’re linked where they are. Nothing runs until you open one.");
        let mut failed = outcome(vec![made("slot-api", 0, 0)]);
        failed.failed.push((PathBuf::from("/code/notes"), "No such folder.".into()));
        assert!(code_import_toast("Orca", &failed).1.ends_with("notes wasn’t imported: No such folder."));
    }

    #[test]
    fn the_done_sheet_says_where_the_sessions_wait() {
        assert_eq!(waiting_line(&[made("slot-api", 0, 0)]), None);
        assert_eq!(
            waiting_line(&[made("kitsune-booking", 3, 2), made("slot-api", 0, 0)]).as_deref(),
            Some("The 2 sessions wait in Code mode under kitsune-booking, as Idle rows. Switch with Code at the top.")
        );
        assert_eq!(
            waiting_line(&[made("a", 0, 1), made("b", 0, 1), made("c", 0, 1)]).as_deref(),
            Some("The 3 sessions wait in Code mode under 3 projects, as Idle rows. Switch with Code at the top.")
        );
        assert!(done_line(&made("kitsune-booking", 3, 2)).ends_with(" · 3 worktrees · 2 sessions ready to resume"));
        assert!(done_line(&made("admin-site", 1, 0)).ends_with(" · 1 worktree"));
    }

    #[test]
    fn find_a_project_matches_its_name_or_folder_in_any_case() {
        let found = FoundProject {
            path: PathBuf::from("/Users/a/code/kitsune-booking"),
            name: "Booking".into(),
            repo: true,
            branch: None,
            worktrees: Vec::new(),
            sessions: Vec::new(),
            conversations: 0,
            last: None,
        };
        assert!(matches(&found, ""));
        assert!(matches(&found, " book "));
        assert!(matches(&found, "KITSUNE"));
        assert!(!matches(&found, "slot-api"));
    }

    /// A company and a folder with three repos in it, scanned on Folders on this Mac.
    #[gpui::test]
    fn nothing_is_ticked_until_you_tick_it_and_find_narrows_the_list(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/opn");
        std::fs::create_dir_all(company.join("projects")).unwrap();
        std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
        let code = dir.path().join("code");
        for name in ["kitsune-booking", "slot-api", "admin-site"] {
            std::fs::create_dir_all(code.join(name).join(".git")).unwrap();
        }
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        shell.update_in(cx, |shell, window, cx| {
            shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
            let search = cx.new(|cx| TextInput::new(cx).bare());
            let ui = &mut shell.projects.add.import;
            (ui.open, ui.step, ui.dir, ui.search) = (true, Step::Folders, Some(code.clone()), Some(search));
            shell.scan_source(FOLDERS.to_string(), cx);
        });
        cx.run_until_parked();
        let picked = |shell: &gpui::Entity<Shell>, cx: &mut gpui::VisualTestContext| shell.read_with(cx, |shell, _| shell.import_picked().1.len());
        shell.read_with(cx, |shell, _| {
            assert!(matches!(shell.projects.add.import.scans.get(FOLDERS), Some(Seen::Found { projects, .. }) if projects.len() == 3));
        });
        assert_eq!(picked(&shell, cx), 0, "nothing is ticked to start");
        assert!(cx.debug_bounds("import-search").is_some(), "Find a project is drawn");
        shell.update_in(cx, |shell, window, cx| {
            let search = shell.projects.add.import.search.clone().unwrap();
            window.focus(&gpui::Focusable::focus_handle(search.read(cx), cx), cx);
        });
        cx.simulate_input("SLOT");
        cx.run_until_parked();
        assert_eq!(shell.read_with(cx, |shell, cx| shell.import_query(cx)), "SLOT");
        assert!(cx.debug_bounds("import-row-0").is_none() && cx.debug_bounds("import-row-2").is_some(), "only slot-api is listed");
        shell.update_in(cx, |shell, _, cx| shell.toggle_import(FOLDERS, code.join("slot-api"), cx));
        assert_eq!(picked(&shell, cx), 1);
        // Tick all ticks every folder the list shows; again, it unticks them.
        shell.update_in(cx, |shell, window, cx| {
            shell.projects.add.import.search.clone().unwrap().update(cx, |input, cx| input.set_text("", window, cx));
        });
        cx.run_until_parked();
        let bounds = cx.debug_bounds("import-all").expect("Tick all is drawn");
        cx.simulate_click(bounds.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(picked(&shell, cx), 3, "all three ticked");
        let bounds = cx.debug_bounds("import-all").unwrap();
        cx.simulate_click(bounds.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(picked(&shell, cx), 0, "Untick all");
    }

    /// An app's icon is the file its Info.plist names, with or without `.icns`; a bundle with
    /// no such file has none.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_app_icon_is_the_file_its_info_plist_names() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = |name: &str, icon: &str| {
            let app = dir.path().join(name);
            std::fs::create_dir_all(app.join("Contents/Resources")).unwrap();
            let plist = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleIconFile</key><string>{icon}</string></dict></plist>\n");
            std::fs::write(app.join("Contents/Info.plist"), plist).unwrap();
            app
        };
        let orca = bundle("Orca.app", "icon.icns");
        std::fs::write(orca.join("Contents/Resources/icon.icns"), b"icns").unwrap();
        assert_eq!(bundle_icon_file(&orca), Some(orca.join("Contents/Resources/icon.icns")));
        let paseo = bundle("Paseo.app", "AppIcon");
        std::fs::write(paseo.join("Contents/Resources/AppIcon.icns"), b"icns").unwrap();
        assert_eq!(bundle_icon_file(&paseo), Some(paseo.join("Contents/Resources/AppIcon.icns")));
        assert_eq!(bundle_icon_file(&bundle("Gone.app", "missing.icns")), None);
        assert_eq!(bundle_icon_file(&dir.path().join("None.app")), None);
    }

    #[test]
    fn times_read_as_words() {
        let now = loomfox_core::time::now_secs();
        assert_eq!(when_words(now, now), "today");
        assert!(when_words(now - 40 * 86_400, now).starts_with("in "));
    }
}
