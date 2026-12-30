//! The "+" new-tab menu (search, quick actions, agents with a Run as submenu) and the
//! Agent settings dialog, with the agent list they share.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, Bounds, Context, Div, Entity, Focusable, FontWeight, KeyDownEvent, MouseDownEvent, Pixels,
    SharedString, Window, anchored, deferred, div, point, prelude::*, px,
};
use loomfox_agents::catalog::{self, AgentSpec};
use loomfox_core::agents::{AgentEntry, AgentsFile, agent_id};

use crate::shell::{NewTabKind, Shell};
use crate::tokens::brand;
use crate::tokens::icons::{
    CHEVRON_DOWN, CHEVRON_RIGHT, COMMAND, DIAMOND, FILE, FILE_TEXT, GLOBE, PENCIL, PLUS, SEARCH, SETTINGS, SMARTPHONE, SPARKLES, TERMINAL,
    TRASH, icon,
};
use crate::search::{self, Candidate, Group};
use crate::shell::organisms::terminal_view::Launch;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::TextInput;
use crate::ui::label::Label;
use crate::ui::switch::{Switch, SwitchSize};
use crate::ui::tooltip::Tooltip;

const MENU_WIDTH: f32 = 360.0;
const SUBMENU_WIDTH: f32 = 250.0;
const ROW: f32 = 36.0;
/// Heights above the agent list, so the submenu lines up with its row.
const SEARCH_HEIGHT: f32 = 48.0;
/// Bots the Run as submenu lists before "All N bots…".
const FIRST_BOTS: usize = 4;
/// How many of the project's designs the menu lists before you search.
const MENU_DESIGNS: usize = 5;
const QUICK_HEIGHT: f32 = 44.0;
const LIST_PADDING: f32 = 4.0;
/// Files indexed for search: a cap, so a big folder can't stall the menu.
const FILE_LIMIT: usize = 2000;

/// The agents of the selected company's globe: `agents.toml`, and where each binary is.
pub(in crate::shell) struct Agents {
    pub globe: Option<PathBuf>,
    pub file: AgentsFile,
    /// Why `agents.toml` couldn't be read or written.
    pub error: Option<String>,
    pub specs: Vec<AgentSpec>,
    /// Command → where it was found on the login shell's PATH.
    pub found: HashMap<String, Option<PathBuf>>,
    pub detected: bool,
    /// The login shell's PATH, read once.
    pub path: Option<String>,
    /// The agent ⌘⌥T starts. Kept for this run only.
    pub last: Option<String>,
}

impl Agents {
    pub fn new() -> Self {
        Self {
            globe: None,
            file: AgentsFile::default(),
            error: None,
            specs: catalog::agents(&AgentsFile::default()),
            found: HashMap::new(),
            detected: false,
            path: None,
            last: None,
        }
    }

    pub fn location(&self, spec: &AgentSpec) -> Option<&PathBuf> {
        self.found.get(&spec.command).and_then(Option::as_ref)
    }

    /// The agents the menu offers: on, and found.
    pub fn available(&self) -> Vec<AgentSpec> {
        self.specs.iter().filter(|spec| spec.enabled && self.location(spec).is_some()).cloned().collect()
    }

    /// Agents switched on in settings whose command isn't on the PATH.
    pub fn missing(&self) -> Vec<AgentSpec> {
        if !self.detected {
            return Vec::new();
        }
        self.specs.iter().filter(|spec| spec.enabled && self.location(spec).is_none()).cloned().collect()
    }

    /// The last agent started, else the best recommended one installed, else the first
    /// installed ([`catalog::default_agent`], as the command and the host pick).
    pub fn default_agent(&self) -> Option<AgentSpec> {
        catalog::default_agent(&self.specs, &self.found, self.last.as_deref())
    }

    /// The agent id a worker runs: its own, else [`Self::default_agent`]'s; empty when it has
    /// none and no agent is installed.
    pub fn worker_agent(&self, own: &str) -> String {
        match own.trim() {
            "" => self.default_agent().map(|spec| spec.id).unwrap_or_default(),
            own => own.to_string(),
        }
    }

    pub fn spec(&self, id: &str) -> Option<&AgentSpec> {
        self.specs.iter().find(|spec| spec.id == id)
    }

    /// What to say when no agent is installed.
    pub fn no_agent(&self) -> String {
        catalog::no_agent_message(&self.specs)
    }

    /// The agent to badge as recommended ([`catalog::recommended`]).
    pub fn recommended(&self) -> Option<&AgentSpec> {
        catalog::recommended(&self.specs, &self.found)
    }

    /// The agents a worker can be set to run, as the bot page and Hire list them: the installed
    /// ones (custom agents included), in catalog order, as the + menu offers them; `current`
    /// too when it isn't installed, so a worker's choice always shows. Before detection
    /// finishes, every agent switched on.
    pub fn for_workers(&self, current: &str) -> Vec<AgentSpec> {
        self.specs
            .iter()
            .filter(|spec| spec.id == current || (spec.enabled && (!self.detected || self.location(spec).is_some())))
            .cloned()
            .collect()
    }
}

pub(in crate::shell) struct FileEntry {
    pub name: String,
    /// The folder, relative to the company.
    pub dir: String,
    pub path: PathBuf,
}

pub(in crate::shell) struct Menu {
    pub open: bool,
    pub search: Entity<TextInput>,
    pub highlight: usize,
    /// The agent whose submenu is open.
    pub submenu: Option<String>,
    pub run_as: Option<String>,
    /// Other agent CLIs (the ones not installed) shown under their row.
    pub others: bool,
    /// The submenu lists every bot, not only the first few.
    pub all_bots: bool,
    /// The company's files, as last indexed (kept between openings, and indexed again off the
    /// UI thread each time the menu opens).
    pub files: Vec<FileEntry>,
    /// The company `files` are of.
    pub files_of: Option<PathBuf>,
    /// The company whose files are being indexed now.
    pub indexing: Option<PathBuf>,
    /// The `+` button's bounds, so clicking it toggles instead of closing and reopening.
    pub trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The menu bar's items that applied when the menu opened: (menu path, action).
    pub commands: Vec<(String, Box<dyn gpui::Action>)>,
}

pub(in crate::shell) struct AgentSettings {
    pub open: bool,
    pub name: Entity<TextInput>,
    pub command: Entity<TextInput>,
    pub args: Entity<TextInput>,
    /// "Model for Codex workers": typed, then Save.
    pub codex_model: Entity<TextInput>,
    /// "Ollama for bots": the server's address, typed, then Save.
    pub ollama_host: Entity<TextInput>,
    /// "Devin cloud": the API key, typed (shown as dots), then Save.
    pub devin_key: Entity<TextInput>,
    /// What the last Save, Check or Forget said.
    pub devin_note: Option<String>,
    /// The custom agent being edited.
    pub editing: Option<String>,
    pub error: Option<String>,
}

/// Something the menu can do, in display order.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) enum Item {
    Agent(String),
    /// One of the selected project's designs, by id: opens it as a Design tab.
    Design(String),
    /// The project has no designs: a line saying where to make one (no link: modes change only
    /// from the top bar).
    NoDesigns,
    Settings,
    /// Set up Loomfox…: the first-run setup flow.
    Setup,
    /// A tab: its row, pane and index.
    Tab(PathBuf, crate::panes::PaneId, usize),
    File(usize),
    /// A menu bar command, by index into `Menu::commands`.
    Command(usize),
    Run(String),
}

/// Whether a search is looking for setup ("setup", "onboarding", "skill", "install", ...).
fn matches_setup(query: &str) -> bool {
    const WORDS: [&str; 8] = ["set up", "setup", "onboarding", "skill", "install", "loomfox", "command line", "path"];
    let query = query.trim().to_lowercase();
    query.chars().count() >= 3 && WORDS.iter().any(|word| word.starts_with(&query) || query.starts_with(word))
}

/// Lists the company folder for search, skipping hidden entries, code checkouts and sessions.
pub(in crate::shell) fn index_files(root: &Path) -> Vec<FileEntry> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in loomfox_core::list_dir(&dir) {
            if files.len() >= FILE_LIMIT {
                return files;
            }
            if entry.is_dir {
                if !matches!(entry.name.as_str(), "repo" | "worktrees" | "sessions") {
                    stack.push(entry.path);
                }
                continue;
            }
            let dir = entry
                .path
                .parent()
                .and_then(|parent| parent.strip_prefix(root).ok())
                .map(|rel| rel.display().to_string())
                .unwrap_or_default();
            files.push(FileEntry { name: entry.name, dir, path: entry.path });
        }
    }
    files
}

/// A stand-in agent mark: one or two letters on a tile in the agent's hue. Not a logo.
pub(in crate::shell) fn agent_mark(id: &str, name: &str, size: f32) -> Div {
    crate::shell::atoms::logos::agent_mark(id, name, size)
}


/// A shortcut hint such as ⌘⌥T.
fn hint(keys: &str, theme: &Theme) -> Div {
    div().flex_none().text_xs().text_color(theme.muted_foreground).child(keys.to_string())
}

// Agents: loading agents.toml and finding binaries.
impl Shell {
    /// Loads the selected company's globe `agents.toml` when the globe changed.
    pub(in crate::shell) fn sync_agents(&mut self, cx: &mut Context<Self>) {
        let globe = self.current_company().map(|company| company.globe.clone());
        if globe == self.agents.globe {
            return;
        }
        self.agents.globe = globe.clone();
        let (file, error) = match globe.as_deref().map(|globe| AgentsFile::load(&AgentsFile::path(globe))) {
            Some(Ok(file)) => (file, None),
            Some(Err(error)) => (AgentsFile::default(), Some(error)),
            None => (AgentsFile::default(), None),
        };
        self.agents.file = file;
        self.agents.error = error;
        self.agents.specs = catalog::agents(&self.agents.file);
        self.detect_agents(cx);
    }

    /// Finds each agent's binary on the login shell's PATH, off the UI thread. The PATH is read
    /// once; `LOOMFOX_AGENT_PATH` replaces it (for tests and screenshots).
    pub(in crate::shell) fn detect_agents(&mut self, cx: &mut Context<Self>) {
        let specs = self.agents.specs.clone();
        let cached = self.agents.path.clone();
        let task = cx.background_executor().spawn(async move {
            let path = cached
                .or_else(|| std::env::var("LOOMFOX_AGENT_PATH").ok())
                .or_else(catalog::login_path)
                .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());
            let found = catalog::detect(&specs, &path);
            (path, found)
        });
        cx.spawn(async move |this, cx| {
            let (path, found) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.agents.path = Some(path);
                this.agents.found = found;
                this.refresh_plans(false, cx);
                this.agents.detected = true;
                cx.notify();
            });
        })
        .detach();
    }

    /// Writes `agents.toml` and applies it.
    fn save_agents(&mut self, cx: &mut Context<Self>) {
        let Some(globe) = self.agents.globe.clone() else { return };
        self.agents.error = self.agents.file.save(&AgentsFile::path(&globe)).err();
        self.agents.specs = catalog::agents(&self.agents.file);
        self.detect_agents(cx);
        cx.notify();
    }
}

// Starting things.
impl Shell {
    /// Starts `spec` in the worktree at `path`, running as `fox`.
    pub(in crate::shell) fn start_agent(
        &mut self,
        spec: AgentSpec,
        fox: Option<String>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.agents.last = Some(spec.id.clone());
        self.close_menu(cx);
        self.open_tab(&path, Launch::Agent(spec), fox, cx);
        self.select_worktree(Some(path), window, cx);
    }

    /// ⌘⌥T.
    pub(in crate::shell) fn start_last_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(spec), Some(path)) = (self.agents.default_agent(), self.selected.clone()) else { return };
        let fox = self.selected_row().and_then(|row| row.fox.clone());
        self.start_agent(spec, fox, path, window, cx);
    }

    fn run_command(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.new_tab(Launch::Shell, window, cx);
        if let Some(view) = self.active_tab().and_then(crate::tabs::OpenTab::terminal) {
            view.read(cx).type_text(&format!("{text}\r"));
        }
    }

    /// Shows a file in the Files panel: opens its folders and marks it.
    pub(in crate::shell) fn reveal(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.right_tab = 0;
        self.files.update(cx, |files, cx| files.reveal(&path, cx));
        cx.notify();
    }
}

// The menu.
impl Shell {
    pub(in crate::shell) fn toggle_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.open {
            self.close_menu(cx);
        } else {
            self.open_menu(window, cx);
        }
    }

    pub(in crate::shell) fn open_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Every menu command is reachable from here too; editing ones act on the search field
        // itself, so they're left out.
        self.menu.commands = self
            .menu_bar_items()
            .into_iter()
            .filter(|(path, action)| {
                let editing = path.starts_with("Edit › ") && !path.contains("Find");
                !editing && path != "View › Search" && window.is_action_available(action.as_ref(), cx)
            })
            .collect();
        self.menu.open = true;
        self.menu.highlight = 0;
        self.menu.submenu = None;
        self.menu.others = false;
        self.menu.all_bots = false;
        // The files found last time show at once; they are indexed again off the UI thread.
        let company = self.current_company().map(|company| company.path.clone());
        if self.menu.files_of != company {
            self.menu.files.clear();
            self.menu.files_of = None;
        }
        if let Some(company) = company {
            self.index_menu_files(company, cx);
        }
        self.menu.search.update(cx, |input, cx| input.set_text("", window, cx));
        let handle = self.menu.search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Indexes `company`'s files for the menu off the UI thread (once at a time per company);
    /// they replace the ones shown when it lands, if that company is still the one shown.
    pub(in crate::shell) fn index_menu_files(&mut self, company: PathBuf, cx: &mut Context<Self>) {
        if self.menu.indexing.as_ref() == Some(&company) {
            return;
        }
        self.menu.indexing = Some(company.clone());
        let job = {
            let company = company.clone();
            cx.background_spawn(async move { index_files(&company) })
        };
        cx.spawn(async move |this, cx| {
            let files = job.await;
            let _ = this.update(cx, |this, cx| this.menu_files_indexed(company, files, cx));
        })
        .detach();
    }

    /// `company`'s files were indexed: shown if it is still the company shown.
    pub(in crate::shell) fn menu_files_indexed(&mut self, company: PathBuf, files: Vec<FileEntry>, cx: &mut Context<Self>) {
        if self.menu.indexing.as_ref() == Some(&company) {
            self.menu.indexing = None;
        }
        if self.current_company().map(|current| &current.path) != Some(&company) {
            return;
        }
        // The highlight stays where it was: rows above the files are unchanged.
        self.menu.files = files;
        self.menu.files_of = Some(company);
        cx.notify();
    }

    pub(in crate::shell) fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu.open = false;
        self.menu.submenu = None;
        cx.notify();
    }

    pub(in crate::shell) fn query(&self, cx: &App) -> String {
        self.menu.search.read(cx).text().trim().to_string()
    }

    /// The menu's rows, in order: agents then Agent settings, or the search results then Run.
    pub(in crate::shell) fn menu_items(&self, cx: &App) -> Vec<Item> {
        let query = self.query(cx);
        if query.is_empty() {
            let mut items: Vec<Item> = self.agents.available().into_iter().map(|spec| Item::Agent(spec.id)).collect();
            let designs = self.menu_designs();
            if designs.is_empty() && crate::data::designs_on() && self.selected_row().is_some() {
                items.push(Item::NoDesigns);
            }
            items.extend(designs.into_iter().take(MENU_DESIGNS).map(|(id, _)| Item::Design(id)));
            items.push(Item::Settings);
            return items;
        }
        let (candidates, tabs) = self.candidates(cx);
        let designs = self.menu_designs();
        let mut items: Vec<Item> = search::rank(&query, &candidates)
            .into_iter()
            .map(|hit| match hit.group {
                Group::Tabs => {
                    let (path, pane, ix) = tabs[hit.index].clone();
                    Item::Tab(path, pane, ix)
                },
                Group::Agents => Item::Agent(self.agents.available()[hit.index].id.clone()),
                Group::Designs => Item::Design(designs[hit.index].0.clone()),
                Group::Files => Item::File(hit.index),
                Group::Commands => Item::Command(hit.index),
            })
            .collect();
        if matches_setup(&query) {
            items.push(Item::Setup);
        }
        items.push(Item::Run(query));
        items
    }

    /// Search candidates, and the (worktree, tab index) behind each tab candidate.
    fn candidates(&self, cx: &App) -> (Vec<Candidate>, Vec<(PathBuf, crate::panes::PaneId, usize)>) {
        let mut candidates = Vec::new();
        let mut tabs = Vec::new();
        for row in self.rows() {
            let Some(set) = self.tab_sets.get(&row.path) else { continue };
            for pane in set.order() {
                for (ix, tab) in set.panes[&pane].tabs.iter().enumerate() {
                    candidates.push(Candidate {
                        group: Group::Tabs,
                        label: tab.title(cx),
                        detail: self.row_name(row),
                        index: tabs.len(),
                    });
                    tabs.push((row.path.clone(), pane, ix));
                }
            }
        }
        for (ix, spec) in self.agents.available().iter().enumerate() {
            candidates.push(Candidate {
                group: Group::Agents,
                label: spec.name.clone(),
                detail: spec.command.clone(),
                index: ix,
            });
        }
        for (ix, (_, name)) in self.menu_designs().into_iter().enumerate() {
            candidates.push(Candidate { group: Group::Designs, label: name, detail: String::new(), index: ix });
        }
        for (ix, (path, _)) in self.menu.commands.iter().enumerate() {
            let (menu, name) = path.rsplit_once(" › ").unwrap_or(("", path));
            candidates.push(Candidate {
                group: Group::Commands,
                label: name.trim_end_matches('…').to_string(),
                detail: menu.to_string(),
                index: ix,
            });
        }
        for (ix, file) in self.menu.files.iter().enumerate() {
            candidates.push(Candidate {
                group: Group::Files,
                label: file.name.clone(),
                detail: file.dir.clone(),
                index: ix,
            });
        }
        (candidates, tabs)
    }

    /// "booking · ren", or "booking · you" for your shell.
    fn row_name(&self, row: &crate::data::WorktreeRow) -> String {
        let project = self.current_company().and_then(|company| company.projects.get(row.project));
        let company = self.current_company();
        let who = match (&row.fox, company) {
            (Some(fox), Some(company)) => company.fox_name(fox),
            (Some(fox), None) => fox.clone(),
            (None, _) => "you".into(),
        };
        format!("{} · {who}", project.map(|p| p.name.as_str()).unwrap_or(""))
    }

    pub(in crate::shell) fn agent(&self, id: &str) -> Option<AgentSpec> {
        self.agents.specs.iter().find(|spec| spec.id == id).cloned()
    }

    /// The selected row's project's designs, newest first, as (id, name): none while Designs is
    /// off.
    fn menu_designs(&self) -> Vec<(String, String)> {
        let (Some(company), Some(project)) = (self.current_company(), self.selected_row().and_then(|row| self.project_of(row))) else { return Vec::new() };
        company.designs.iter().filter(|view| view.design.project == project.id).map(|view| (view.design.id.clone(), view.design.name.clone())).collect()
    }

    fn activate(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        match item {
            Item::Design(id) => self.open_design_tab(&id, window, cx),
            Item::Agent(id) => {
                let (Some(spec), Some(path)) = (self.agent(&id), self.selected.clone()) else { return };
                let fox = self.selected_row().and_then(|row| row.fox.clone());
                self.start_agent(spec, fox, path, window, cx);
            },
            Item::Settings => self.open_agent_settings(cx),
            Item::NoDesigns => {},
            Item::Setup => self.open_setup(0, window, cx),
            Item::Tab(path, pane, ix) => {
                self.close_menu(cx);
                if let Some(set) = self.tab_sets.get_mut(&path)
                    && let Some(tabs) = set.pane_mut(pane)
                {
                    tabs.active = ix;
                    set.focused = pane;
                }
                self.select_worktree(Some(path), window, cx);
            },
            Item::File(ix) => {
                if let Some(path) = self.menu.files.get(ix).map(|file| file.path.clone()) {
                    self.reveal(path.clone(), cx);
                    if path.is_file() {
                        self.close_menu(cx);
                        self.open_file(path, window, cx);
                    }
                }
            },
            Item::Command(ix) => {
                let Some(action) = self.menu.commands.get(ix).map(|(_, action)| action.boxed_clone()) else { return };
                self.close_menu(cx);
                window.dispatch_action(action, cx);
            },
            Item::Run(text) => self.run_command(text, window, cx),
        }
    }

    #[cfg(feature = "screenshot")]
    pub(in crate::shell) fn open_submenu_for(&mut self, id: &str, cx: &mut Context<Self>) {
        self.open_submenu(id.to_string(), cx);
    }

    fn open_submenu(&mut self, id: String, cx: &mut Context<Self>) {
        if self.menu.submenu.as_deref() == Some(id.as_str()) {
            self.menu.submenu = None;
        } else {
            self.menu.run_as = self.selected_row().and_then(|row| row.fox.clone());
            self.menu.submenu = Some(id);
        }
        cx.notify();
    }

    /// Arrows, Enter, Escape and →/← for the submenu. Runs before the search field sees them.
    fn menu_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.menu_items(cx);
        let count = items.len().max(1);
        match event.keystroke.key.as_str() {
            "down" => self.menu.highlight = (self.menu.highlight + 1) % count,
            "up" => self.menu.highlight = (self.menu.highlight + count - 1) % count,
            "enter" => {
                if let Some(item) = items.get(self.menu.highlight).cloned() {
                    self.activate(item, window, cx);
                }
            },
            "escape" => {
                if self.menu.submenu.take().is_none() {
                    self.close_menu(cx);
                    self.focus_active(window, cx);
                }
            },
            "right" => match items.get(self.menu.highlight) {
                Some(Item::Agent(id)) if self.query(cx).is_empty() => {
                    let id = id.clone();
                    self.menu.submenu = None;
                    self.open_submenu(id, cx);
                },
                _ => return,
            },
            "left" if self.menu.submenu.is_some() => self.menu.submenu = None,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The `+` button with the menu anchored under it.
    /// The + after a pane's tabs; its menu opens in the focused pane.
    pub(in crate::shell) fn new_tab_button(&self, focused: bool, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let trigger = self.menu.trigger.clone();
        let button = Button::new("new-session", "")
            .variant(if self.menu.open { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
            .size(ButtonSize::Sm)
            .icon_only()
            .leading(icon(PLUS).size(px(14.0)).text_color(theme.muted_foreground))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_menu(window, cx)));
        div()
            .flex_none()
            .px_1()
            .relative()
            .on_children_prepainted(move |bounds, _, _| {
                if !focused {
                    return;
                }
                if let Some(bounds) = bounds.first() {
                    crate::probe::record("plus", *bounds);
                }
                trigger.set(bounds.first().copied())
            })
            .child(button)
            .when(self.menu.open && focused, |this| {
                this.child(
                    div().absolute().top_0().left_0().child(
                        deferred(
                            anchored()
                                .anchor(Anchor::TopLeft)
                                // With the submenu open to the left, the menu itself stays put.
                                .offset(point(
                                    px(if self.menu.submenu.is_some() { -SUBMENU_WIDTH } else { 4.0 }),
                                    px(36.0),
                                ))
                                .snap_to_window_with_margin(px(8.0))
                                .child(self.menu_overlay(theme, cx)),
                        )
                        .with_priority(3),
                    ),
                )
            })
    }

    fn menu_overlay(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let trigger = self.menu.trigger.clone();
        let items = self.menu_items(cx);
        let query = self.query(cx);
        let panel = |width: f32| {
            div()
                .occlude()
                .w(px(width))
                .flex()
                .flex_col()
                .rounded(px(10.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .shadow_lg()
                .text_sm()
        };

        let search = div()
            .h(px(SEARCH_HEIGHT))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(theme.border)
            .child(icon(SEARCH).size(px(14.0)).text_color(theme.muted_foreground))
            .child(div().flex_1().min_w_0().child(self.menu.search.clone()));

        let quick =
            |id: &'static str, glyph: &'static [u8], tip: SharedString, kind: NewTabKind, cx: &mut Context<Shell>| {
                Tooltip::new(SharedString::from(format!("{id}-tip")), tip).trigger(
                    Button::new(id, "")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Sm)
                        .icon_only()
                        .leading(icon(glyph).size(px(15.0)).text_color(theme.foreground))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_new_tab_kind(kind, window, cx))),
                )
            };
        let quick_row = div()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("menu-quick-", &bounds))
            .h(px(QUICK_HEIGHT))
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                Tooltip::new("menu-new-terminal-tip", t!("plus.terminal_tip")).trigger(
                    Button::new("menu-new-terminal", "")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Sm)
                        .icon_only()
                        .leading(icon(TERMINAL).size(px(15.0)).text_color(theme.foreground))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_menu(cx);
                            this.new_tab(Launch::Shell, window, cx);
                        })),
                ),
            )
            .child(quick("menu-browser", GLOBE, t!("plus.browser").into(), NewTabKind::Browser, cx))
            .child(quick("menu-new-file", FILE_TEXT, t!("plus.markdown_file").into(), NewTabKind::Markdown, cx))
            .child(quick("menu-mobile", SMARTPHONE, t!("plus.mobile").into(), NewTabKind::Mobile, cx))
            .child(div().flex_1())
            .child(
                Tooltip::new("menu-settings-tip", t!("plus.agent_settings_tip")).trigger(
                    Button::new("menu-settings", "")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Sm)
                        .icon_only()
                        .leading(icon(SETTINGS).size(px(15.0)).text_color(theme.muted_foreground))
                        .on_click(cx.listener(|this, _, _, cx| this.open_agent_settings(cx))),
                ),
            );

        let list = if query.is_empty() { self.agent_list(&items, theme, cx) } else { self.results(&items, theme, cx) };

        let mut menu = panel(MENU_WIDTH).child(search);
        if query.is_empty() {
            menu = menu.child(quick_row);
        }
        menu = menu.child(list);

        // The submenu sits beside its row: rows are a fixed height below fixed headers.
        let submenu = self.menu.submenu.clone().and_then(|id| {
            let row = items.iter().position(|item| item == &Item::Agent(id.clone()))?;
            let top = SEARCH_HEIGHT + QUICK_HEIGHT + LIST_PADDING + row as f32 * ROW - 6.0;
            Some(div().mt(px(top.max(0.0))).child(panel(SUBMENU_WIDTH).child(self.submenu(&id, theme, cx))))
        });

        // The submenu opens to the menu's left, toward the tabs.
        div()
            .flex()
            .flex_row_reverse()
            .items_start()
            .gap_1()
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if trigger.get().is_some_and(|bounds| bounds.contains(&event.position)) {
                    return;
                }
                this.close_menu(cx);
            }))
            .capture_key_down(cx.listener(Self::menu_key))
            .child(menu)
            .children(submenu)
            .into_any_element()
    }

    fn row_base(&self, id: impl Into<gpui::ElementId>, highlighted: bool, theme: &Theme) -> gpui::Stateful<Div> {
        div()
            .id(id)
            .h(px(ROW))
            .mx_1()
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(6.0))
            .cursor_pointer()
            .when(highlighted, |this| this.bg(theme.accent))
            .hover(|style| style.bg(theme.accent))
    }

    fn agent_list(&self, items: &[Item], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let last = self.agents.default_agent().map(|spec| spec.id);
        let mut rows: Vec<AnyElement> = Vec::new();
        if !self.agents.detected {
            rows.push(
                div()
                    .h(px(ROW))
                    .px_3()
                    .flex()
                    .items_center()
                    .text_color(theme.muted_foreground)
                    .child(t!("plus.looking_for_agents"))
                    .into_any_element(),
            );
        } else if !items.iter().any(|item| matches!(item, Item::Agent(_))) {
            rows.push(
                div()
                    .h(px(ROW))
                    .px_3()
                    .flex()
                    .items_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(t!("plus.no_agents"))
                    .into_any_element(),
            );
        }
        for (ix, item) in items.iter().enumerate() {
            let highlighted = ix == self.menu.highlight;
            match item {
                Item::Agent(id) => {
                    let Some(spec) = self.agent(id) else { continue };
                    let open = self.menu.submenu.as_deref() == Some(id.as_str());
                    let id_click = id.clone();
                    let id_sub = id.clone();
                    rows.push(
                        self.row_base(SharedString::from(format!("agent-{id}")), highlighted || open, theme)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.activate(Item::Agent(id_click.clone()), window, cx)
                            }))
                            .child(agent_mark(&spec.id, &spec.name, 18.0))
                            .child(div().flex_1().min_w_0().truncate().child(spec.name.clone()))
                            .when(last.as_deref() == Some(id.as_str()), |this| this.child(hint("⌘⌥T", theme)))
                            .child(
                                div()
                                    .id(SharedString::from(format!("agent-more-{id}")))
                                    .flex_none()
                                    .size(px(22.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.0))
                                    .hover(|style| style.bg(brand::panel()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.open_submenu(id_sub.clone(), cx);
                                    }))
                                    .child(icon(CHEVRON_RIGHT).size(px(14.0)).text_color(theme.muted_foreground)),
                            )
                            .into_any_element(),
                    );
                },
                Item::Design(id) => {
                    // The project's designs come under the agents, past a line.
                    if !matches!(items.get(ix.wrapping_sub(1)), Some(Item::Design(_))) {
                        rows.extend(self.missing_rows(theme, cx));
                        rows.push(div().my_1().h(px(1.0)).bg(theme.border).into_any_element());
                    }
                    rows.push(self.design_row(SharedString::from(format!("menu-design-{id}")), id, highlighted, theme, cx).into_any_element());
                },
                Item::NoDesigns => {
                    rows.extend(self.missing_rows(theme, cx));
                    rows.push(div().my_1().h(px(1.0)).bg(theme.border).into_any_element());
                    rows.push(
                        div()
                            .debug_selector(|| "menu-no-designs".into())
                            .min_h(px(ROW))
                            .mx_1()
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_color(theme.muted_foreground)
                            .child(div().size(px(18.0)).flex_none().flex().items_center().justify_center().child(icon(DIAMOND).size(px(14.0)).text_color(theme.muted_foreground)))
                            .child(div().flex_1().min_w_0().child(t!("plus.no_designs")))
                            .into_any_element(),
                    );
                },
                Item::Settings => {
                    // Agents not installed come with the agents, above any designs.
                    if !matches!(items.get(ix.wrapping_sub(1)), Some(Item::Design(_) | Item::NoDesigns)) {
                        rows.extend(self.missing_rows(theme, cx));
                    }
                    rows.push(div().my_1().h(px(1.0)).bg(theme.border).into_any_element());
                    rows.push(
                        self.row_base("agent-settings-row", highlighted, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.open_agent_settings(cx)))
                            .child(icon(SETTINGS).size(px(15.0)).text_color(theme.muted_foreground))
                            .child(div().flex_1().text_color(theme.muted_foreground).child(t!("plus.agent_settings")))
                            .into_any_element(),
                    );
                },
                _ => {},
            }
        }
        div()
            .py(px(LIST_PADDING))
            .flex()
            .flex_col()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("menu-row-", &bounds))
            .children(rows)
            .into_any_element()
    }

    /// A design to open as a tab: the diamond and its name.
    fn design_row(&self, row_id: SharedString, id: &str, highlighted: bool, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let name = self.current_company().and_then(|company| company.designs.iter().find(|view| view.design.id == id)).map(|view| view.design.name.clone()).unwrap_or_default();
        let open = id.to_string();
        let probe = format!("menu-design-{id}");
        self.row_base(row_id, highlighted, theme)
            .debug_selector(move || probe.clone())
            .on_click(cx.listener(move |this, _, window, cx| this.activate(Item::Design(open.clone()), window, cx)))
            .child(div().size(px(18.0)).flex_none().flex().items_center().justify_center().child(icon(DIAMOND).size(px(14.0)).text_color(theme.muted_foreground)))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(t!("tabs.kind_design")))
    }

    /// Agents that aren't installed, dimmed. Hovering shows the install line; clicking opens its
    /// Install sheet.
    fn missing_rows(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let missing = self.agents.missing();
        if missing.is_empty() {
            return Vec::new();
        }
        // One row, Other agent CLIs, that shows them under it.
        let open = self.menu.others;
        let mut rows = vec![
            self.row_base("other-agents", false, theme)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu.others = !this.menu.others;
                    cx.notify();
                }))
                .child(
                    div()
                        .size(px(18.0))
                        .flex_none()
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(theme.muted_foreground),
                )
                .child(div().flex_1().child(t!("plus.other_agent_clis")))
                .child(icon(if open { CHEVRON_DOWN } else { CHEVRON_RIGHT }).size(px(14.0)).text_color(theme.muted_foreground))
                .into_any_element(),
        ];
        if !open {
            return rows;
        }
        for spec in missing {
            let install = spec.install.clone().unwrap_or_else(|| t!("plus.put_on_path", command = spec.command).into());
            let installable = catalog::install_method(&spec.id).is_some();
            let id = spec.id.clone();
            rows.push(
                Tooltip::new(SharedString::from(format!("missing-tip-{}", spec.id)), install)
                    .trigger(
                        div()
                            .id(SharedString::from(format!("agent-missing-{}", spec.id)))
                            .h(px(26.0))
                            .mx_1()
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.accent))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_menu(cx);
                                this.open_install(&id, cx);
                            }))
                            .child(div().opacity(0.4).child(agent_mark(&spec.id, &spec.name, 16.0)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.muted_foreground.opacity(0.7))
                                    .child(spec.name.clone()),
                            )
                            .child(
                                div().text_xs().text_color(theme.muted_foreground.opacity(0.7)).child(if installable {
                                    t!("plus.install")
                                } else {
                                    t!("plus.not_installed")
                                }),
                            ),
                    )
                    .into_any_element(),
            );
        }
        rows
    }

    fn results(&self, items: &[Item], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut group: Option<Group> = None;
        let mut indexing_shown = false;
        let available = self.agents.available();
        for (ix, item) in items.iter().enumerate() {
            let highlighted = ix == self.menu.highlight;
            let this_group = match item {
                Item::Tab(..) => Some(Group::Tabs),
                Item::Agent(_) => Some(Group::Agents),
                Item::File(_) => Some(Group::Files),
                Item::Command(_) => Some(Group::Commands),
                Item::Design(_) => Some(Group::Designs),
                _ => None,
            };
            if this_group.is_some() && this_group != group {
                group = this_group;
                rows.push(
                    div()
                        .px_3()
                        .pt_2()
                        .pb_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(this_group.map(Group::heading).unwrap_or_default())
                        .into_any_element(),
                );
            }
            // Files still being indexed for the first time: they come below what matched already.
            if this_group.is_none() && !indexing_shown && self.menu.files.is_empty() && self.menu.indexing.is_some() {
                indexing_shown = true;
                rows.push(self.indexing_row(theme, cx));
            }
            if this_group.is_none() && ix > 0 {
                rows.push(div().my_1().h(px(1.0)).bg(theme.border).into_any_element());
            }
            let item_click = item.clone();
            let row = self
                .row_base(("menu-result", ix), highlighted, theme)
                .on_click(cx.listener(move |this, _, window, cx| this.activate(item_click.clone(), window, cx)));
            let row = match item {
                Item::Tab(path, pane, tab) => {
                    let title = self
                        .tab_sets
                        .get(path)
                        .and_then(|set| set.pane(*pane)?.tabs.get(*tab))
                        .map(|tab| tab.title(cx))
                        .unwrap_or_default();
                    let worktree = self.rows().iter().find(|row| &row.path == path).map(|row| self.row_name(row));
                    row.child(icon(TERMINAL).size(px(14.0)).text_color(theme.muted_foreground))
                        .child(div().flex_none().child(title))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(worktree.unwrap_or_default()),
                        )
                },
                Item::Agent(id) => {
                    let name = available.iter().find(|spec| &spec.id == id).map(|spec| spec.name.clone());
                    row.child(agent_mark(id, name.as_deref().unwrap_or(id), 18.0))
                        .child(div().flex_1().child(name.unwrap_or_default()))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(t!("plus.start")))
                },
                Item::File(file) => {
                    let Some(file) = self.menu.files.get(*file) else { continue };
                    row.child(icon(FILE).size(px(14.0)).text_color(theme.muted_foreground))
                        .child(div().flex_none().max_w(px(150.0)).truncate().child(file.name.clone()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(file.dir.clone()),
                        )
                },
                Item::Command(ix) => {
                    let (path, action) = &self.menu.commands[*ix];
                    let (menu, name) = path.rsplit_once(" › ").unwrap_or(("", path));
                    let key = window_keys(action.as_ref(), cx);
                    row.child(icon(COMMAND).size(px(14.0)).text_color(theme.muted_foreground))
                        .child(div().flex_none().child(name.to_string()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(menu.replace(" › ", " ▸ ")),
                        )
                        .child(div().text_xs().text_color(theme.muted_foreground).child(key))
                },
                Item::Design(id) => {
                    let name = self.current_company().and_then(|company| company.designs.iter().find(|view| view.design.id == *id)).map(|view| view.design.name.clone()).unwrap_or_default();
                    row.child(icon(DIAMOND).size(px(14.0)).text_color(theme.muted_foreground)).child(div().flex_1().min_w_0().truncate().child(name))
                },
                Item::Run(text) => row
                    .child(icon(TERMINAL).size(px(14.0)).text_color(brand::apricot()))
                    .child(div().flex_1().min_w_0().truncate().child(t!("plus.run_in_terminal", command = text))),
                Item::Settings | Item::NoDesigns => row,
                Item::Setup => row
                    .child(icon(SPARKLES).size(px(14.0)).text_color(brand::apricot()))
                    .child(div().flex_1().child(t!("plus.set_up_loomfox")))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(t!("plus.set_up_line"))),
            };
            rows.push(row.into_any_element());
        }
        div().py(px(LIST_PADDING)).flex().flex_col().children(rows).into_any_element()
    }

    /// The Files group while the company's files are indexed: a turning ring and a line.
    fn indexing_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        crate::shell::pages::onboarding::probed(
            "menu-indexing",
            div()
                .px_3()
                .py(px(6.0))
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Working, 12.0, "menu-indexing", theme, cx))
                .child(t!("plus.indexing_files").into_owned()),
        )
    }

    /// "Claude, as a bot": this worktree's bot first, then the project's, then the rest (the first
    /// few, then All N bots…), and No bot, plain Claude. Choosing one starts the agent right
    /// away, in this worktree, as that bot; a bot past its budget's alert shows how far.
    fn submenu(&self, id: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let company = self.current_company();
        let spec_name = self.agent(id).map(|spec| spec.name.clone()).unwrap_or_else(|| id.to_string());
        let row = self.selected_row();
        let here = row.and_then(|row| row.fox.clone());
        let open_here = self.layout().map_or(0, |set| set.tabs().count());
        let project = row.map(|row| row.project);
        let on_project: Vec<String> =
            self.rows().iter().filter(|row| Some(row.project) == project).filter_map(|row| row.fox.clone()).collect();
        let budgets = self.bot_budgets();
        let mut bots: Vec<String> = company.map(|company| company.foxes.clone()).unwrap_or_default();
        bots.sort_by_key(|fox| (Some(fox) != here.as_ref(), !on_project.contains(fox)));
        let total = bots.len();
        if !self.menu.all_bots {
            bots.truncate(FIRST_BOTS);
        }
        let choice = |ix: usize, fox: Option<String>, face: AnyElement, label: String, hint: Option<String>, cx: &mut Context<Self>| {
            let spec_id = id.to_string();
            let highlighted = self.menu.run_as == fox;
            self.row_base(("run-as", ix), highlighted, theme)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let (Some(spec), Some(project)) = (this.agent(&spec_id), project) else { return };
                    this.close_menu(cx);
                    this.run_as(project, fox.clone(), window, cx, move |this, folder, fox, window, cx| {
                        this.start_agent(spec, fox, folder, window, cx)
                    });
                }))
                .child(face)
                .child(div().flex_1().truncate().child(label))
                .when_some(hint, |this, hint| this.child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(hint)))
                .into_any_element()
        };
        let mut rows: Vec<AnyElement> = bots
            .into_iter()
            .enumerate()
            .map(|(ix, fox)| {
                let profile = company.and_then(|c| c.profile(&fox));
                let portrait = profile.and_then(|p| p.portrait.clone());
                let name = crate::shell::molecules::foxes::display(profile, &fox);
                let budget = budgets.iter().find(|bot| bot.id == fox).filter(|bot| bot.warns).and_then(|bot| bot.percent);
                let hint = if Some(&fox) == here.as_ref() {
                    Some(t!("plus.this_worktree_open", count = open_here).into())
                } else {
                    budget.map(|pct| format!("{pct}%"))
                };
                let face = crate::shell::molecules::foxes::fox_avatar(&name, portrait.as_ref(), 20.0);
                choice(ix + 1, Some(fox), face, name, hint, cx)
            })
            .collect();
        if total > FIRST_BOTS && !self.menu.all_bots {
            rows.push(
                div()
                    .id("run-as-all")
                    .mx_1()
                    .px_2()
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.accent).text_color(theme.foreground))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menu.all_bots = true;
                        cx.notify();
                    }))
                    .child(t!("plus.all_bots", count = total))
                    .into_any_element(),
            );
        }
        rows.push(div().my_1().mx_2().h(px(1.0)).bg(theme.border).into_any_element());
        let plain = div()
            .size(px(20.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(icon(TERMINAL).size(px(14.0)).text_color(theme.muted_foreground))
            .into_any_element();
        rows.push(choice(0, None, plain, t!("plus.no_bot_plain", agent = spec_name).into(), None, cx));
        div()
            .py(px(LIST_PADDING))
            .flex()
            .flex_col()
            .child(div().px_3().pt_2().pb_1().text_sm().font_weight(FontWeight::MEDIUM).child(t!("plus.as_a_bot", agent = spec_name)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("submenu-row-", &bounds))
                    .children(rows),
            )
            .into_any_element()
    }
}

// Agent settings.
impl Shell {
    /// "Devin cloud": the API key Devin cloud workers sign in with, kept in the Keychain. The
    /// Keychain is only read when asked (Check), never just to draw the section.
    fn devin_cloud_settings(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let settings = &self.agent_settings;
        let button = |id: &'static str, label: &'static str, ghost: bool| {
            Button::new(id, label).variant(if ghost { ButtonVariant::Ghost } else { ButtonVariant::Default }).size(ButtonSize::Sm)
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_3()
            .pb_3()
            .border_b_1()
            .border_color(theme.border)
            .child(div().font_weight(FontWeight::MEDIUM).child("Devin cloud"))
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "Devin (cloud) bots run tasks as sessions in Devin's cloud. They sign in with a Devin API key (a service user's key or a personal access token), kept in the Keychain.",
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(280.0)).child(crate::shell::pages::onboarding::probed("settings-devin-key", settings.devin_key.clone())))
                    .child(crate::shell::pages::onboarding::probed(
                        "settings-devin-key-save",
                        button("settings-devin-key-save", "Save", false).on_click(cx.listener(|this, _, window, cx| {
                            let typed = this.agent_settings.devin_key.read(cx).text().to_string();
                            this.agent_settings.devin_note = Some(match loomfox_core::devin_cloud::save_api_key(&typed) {
                                Ok(()) => {
                                    this.agent_settings.devin_key.update(cx, |input, cx| input.set_text(String::new(), window, cx));
                                    "Saved in the Keychain.".to_string()
                                },
                                Err(error) => error,
                            });
                            cx.notify();
                        })),
                    ))
                    .child(crate::shell::pages::onboarding::probed(
                        "settings-devin-key-check",
                        button("settings-devin-key-check", "Check", true).on_click(cx.listener(|this, _, _, cx| this.check_devin_key(cx))),
                    ))
                    .child(crate::shell::pages::onboarding::probed(
                        "settings-devin-key-forget",
                        button("settings-devin-key-forget", "Forget", true).on_click(cx.listener(|this, _, _, cx| {
                            this.agent_settings.devin_note = Some(match loomfox_core::devin_cloud::forget_api_key() {
                                Ok(()) => "Forgot the saved key.".to_string(),
                                Err(error) => error,
                            });
                            cx.notify();
                        })),
                    )),
            )
            .children(settings.devin_note.clone().map(|note| div().text_xs().text_color(theme.muted_foreground).child(note)))
    }

    /// Reads the saved key and asks Devin whose it is, off the UI thread.
    fn check_devin_key(&mut self, cx: &mut Context<Self>) {
        use loomfox_agents::devin_cloud::{Client, Curl, api_base};
        self.agent_settings.devin_note = Some("Checking…".into());
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let Some((key, _)) = loomfox_core::devin_cloud::api_key()? else {
                return Ok("No key saved yet.".to_string());
            };
            let client = Client::connect(Curl, &api_base(), &key, loomfox_core::devin_cloud::org_override())?;
            Ok::<_, String>(format!("The key works: sessions start in {}.", client.org))
        });
        cx.spawn(async move |this, cx| {
            let said = task.await.unwrap_or_else(|error| error);
            let _ = this.update(cx, |this, cx| {
                this.agent_settings.devin_note = Some(said);
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::shell) fn open_agent_settings(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.agent_settings.open = true;
        self.agent_settings.error = None;
        self.onboarding.settings_page = false;
        self.projects.settings_project = None;
        // Pick up agents installed since the PATH was read.
        self.agents.path = None;
        self.detect_agents(cx);
        cx.notify();
    }

    fn set_agent_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        self.agents.file.set_enabled(id, enabled);
        self.save_agents(cx);
    }

    fn edit_agent(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.agents.file.entry(id).cloned() else { return };
        let settings = &mut self.agent_settings;
        settings.editing = Some(entry.id.clone());
        let name = entry.name.unwrap_or(entry.id);
        settings.name.update(cx, |input, cx| input.set_text(name, window, cx));
        settings.command.update(cx, |input, cx| input.set_text(entry.command.unwrap_or_default(), window, cx));
        settings.args.update(cx, |input, cx| input.set_text(entry.args.join(" "), window, cx));
        cx.notify();
    }

    fn remove_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        self.agents.file.remove(id);
        if self.agent_settings.editing.as_deref() == Some(id) {
            self.agent_settings.editing = None;
        }
        self.save_agents(cx);
    }

    /// Adds the custom agent in the form, or saves the one being edited.
    fn save_custom_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.agent_settings.name.read(cx).text().trim().to_string();
        let command = self.agent_settings.command.read(cx).text().trim().to_string();
        let args: Vec<String> =
            self.agent_settings.args.read(cx).text().split_whitespace().map(str::to_string).collect();
        if name.is_empty() || command.is_empty() {
            self.agent_settings.error = Some("Enter a name and a command.".into());
            cx.notify();
            return;
        }
        let id = match self.agent_settings.editing.clone() {
            Some(id) => id,
            None => {
                let id = agent_id(&name);
                if id.is_empty() || self.agents.specs.iter().any(|spec| spec.id == id) {
                    self.agent_settings.error = Some(format!("An agent called “{name}” already exists."));
                    cx.notify();
                    return;
                }
                id
            },
        };
        let enabled = self.agents.file.entry(&id).is_none_or(|entry| entry.enabled);
        self.agents.file.upsert(AgentEntry { id, name: Some(name), command: Some(command), args, enabled, model: None });
        self.agent_settings.editing = None;
        self.agent_settings.error = None;
        for input in [&self.agent_settings.name, &self.agent_settings.command, &self.agent_settings.args] {
            input.update(cx, |input, cx| input.set_text("", window, cx));
        }
        self.save_agents(cx);
    }

    /// agents.toml, as Settings › Agents names it.
    pub(in crate::shell) fn agents_file(&self) -> String {
        self.agents
            .globe
            .as_deref()
            .map(|globe| crate::shell::display_path(&AgentsFile::path(globe)))
            .unwrap_or_else(|| "agents.toml".into())
    }

    /// Settings › Agents: each agent with its switch, then Add agent.
    pub(in crate::shell) fn agents_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let mut installs: HashMap<String, AnyElement> = self
            .agents
            .specs
            .iter()
            .filter(|spec| spec.builtin && self.agents.detected && self.agents.location(spec).is_none())
            .map(|spec| spec.id.clone())
            .collect::<Vec<_>>()
            .into_iter()
            .map(|id| {
                let control = self.install_control("settings-agent", &id, theme, cx);
                (id, control)
            })
            .collect();
        let rows = self.agents.specs.iter().map(|spec| {
            let status = match (self.agents.detected, self.agents.location(spec)) {
                (false, _) => ("Looking…".to_string(), theme.muted_foreground),
                (true, Some(path)) => (format!("Found at {}", crate::shell::display_path(path)), theme.muted_foreground),
                (true, None) => ("Not installed".to_string(), brand::apricot()),
            };
            let mut command = spec.command.clone();
            for arg in &spec.args {
                command.push(' ');
                command.push_str(arg);
            }
            if !spec.env.is_empty() {
                let env: Vec<String> = spec.env.iter().map(|(key, value)| format!("{key}={value}")).collect();
                command = format!("{} {command}", env.join(" "));
            }
            let toggle_id = spec.id.clone();
            let toggle_this = this.clone();
            let edit_id = spec.id.clone();
            let remove_id = spec.id.clone();
            let probe = format!("settings-{}-", spec.id);
            div()
                .flex()
                .items_center()
                .gap_3()
                .on_children_prepainted(move |bounds, _, _| crate::probe::record_all(&probe, &bounds))
                .py_2()
                .border_b_1()
                .border_color(theme.border)
                .child(agent_mark(&spec.id, &spec.name, 24.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().font_weight(FontWeight::MEDIUM).child(spec.name.clone()))
                                .when(!spec.builtin, |this| {
                                    this.child(div().text_xs().text_color(theme.muted_foreground).child("custom"))
                                }),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                .text_color(theme.muted_foreground)
                                .child(command),
                        )
                        .child(div().truncate().text_xs().text_color(status.1).child(status.0)),
                )
                .children(installs.remove(&spec.id))
                .when(!spec.builtin, |this| {
                    this.child(
                        Button::new(SharedString::from(format!("edit-{}", spec.id)), "")
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Sm)
                            .icon_only()
                            .leading(icon(PENCIL).size(px(14.0)).text_color(theme.muted_foreground))
                            .on_click(cx.listener(move |this, _, window, cx| this.edit_agent(&edit_id, window, cx))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("remove-{}", spec.id)), "")
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Sm)
                            .icon_only()
                            .leading(icon(TRASH).size(px(14.0)).text_color(theme.muted_foreground))
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_agent(&remove_id, cx))),
                    )
                })
                .child(
                    Switch::new(SharedString::from(format!("enable-{}", spec.id)), spec.enabled)
                        .size(SwitchSize::Sm)
                        .on_toggle(move |on, _, cx| {
                            let id = toggle_id.clone();
                            let _ = toggle_this.update(cx, |shell, cx| shell.set_agent_enabled(&id, *on, cx));
                        }),
                )
        });
        let settings = &self.agent_settings;
        let field = |label: &'static str, input: AnyElement| {
            div().flex_1().flex().flex_col().gap_1().child(Label::new(label)).child(input)
        };
        let form = div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_3()
            .child(div().font_weight(FontWeight::MEDIUM).child(if settings.editing.is_some() {
                "Edit agent"
            } else {
                "Add agent"
            }))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(field("Name", crate::shell::pages::onboarding::probed("agent-name", settings.name.clone())))
                    .child(field("Command", crate::shell::pages::onboarding::probed("agent-command", settings.command.clone())))
                    .child(field("Args (optional)", settings.args.clone().into_any_element())),
            )
            .when_some(settings.error.clone().or(self.agents.error.clone()), |this, error| {
                this.child(div().text_xs().text_color(theme.destructive).child(error))
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(crate::shell::pages::onboarding::probed(
                        "agent-save",
                        crate::shell::pages::onboarding::pill_button(
                            "agent-save",
                            if settings.editing.is_some() { "Save agent" } else { "Add agent" }.to_string(),
                            false,
                            cx.listener(|this, _, window, cx| this.save_custom_agent(window, cx)),
                        ),
                    ))
                    .when(settings.editing.is_some(), |this| {
                        this.child(
                            Button::new("agent-edit-cancel", "Cancel edit")
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Sm)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.agent_settings.editing = None;
                                    cx.notify();
                                })),
                        )
                    }),
            );
        let rows: Vec<_> = rows.collect();
        // Interactive Codex always loads the user's ~/.codex config; a model from here keeps a
        // model set there that this account can't run from stopping every Codex worker.
        let saved = self.agents.file.worker_model("codex");
        let codex = div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_3()
            .pb_3()
            .border_b_1()
            .border_color(theme.border)
            .child(div().font_weight(FontWeight::MEDIUM).child("Model for Codex bots"))
            .child(div().text_xs().text_color(theme.muted_foreground).child(match &saved {
                Some(model) => format!("Codex bots with no model of their own run {model}."),
                None => "Not set: Codex bots with no model of their own use your Codex default model.".to_string(),
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(280.0)).child(crate::shell::pages::onboarding::probed("settings-codex-model", settings.codex_model.clone())))
                    .child(crate::shell::pages::onboarding::probed(
                        "settings-codex-model-save",
                        Button::new("settings-codex-model-save", "Save").size(ButtonSize::Sm).on_click(cx.listener(|this, _, window, cx| {
                            let model = this.agent_settings.codex_model.read(cx).text().trim().to_string();
                            if model.is_empty() {
                                return;
                            }
                            this.agents.file.set_worker_model("codex", &model);
                            this.agent_settings.codex_model.update(cx, |input, cx| input.set_text(String::new(), window, cx));
                            this.save_agents(cx);
                        })),
                    ))
                    .when(saved.is_some(), |this| {
                        this.child(crate::shell::pages::onboarding::probed(
                            "settings-codex-model-clear",
                            Button::new("settings-codex-model-clear", "Clear").variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.agents.file.set_worker_model("codex", "");
                                    this.save_agents(cx);
                                }),
                            ),
                        ))
                    }),
            );
        // Where bots that run on Ollama send their work: set only here, never by a bot or a
        // template. Another computer gets a plain warning.
        let host = self.agents.file.ollama_host();
        let shown = host.clone().unwrap_or_else(|| loomfox_core::ollama::DEFAULT_HOST.to_string());
        let remote = !loomfox_core::ollama::is_loopback(&shown);
        let ollama = div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_3()
            .pb_3()
            .border_b_1()
            .border_color(theme.border)
            .child(div().font_weight(FontWeight::MEDIUM).child(t!("settings.ollama_title").to_string()))
            .child(div().text_xs().text_color(theme.muted_foreground).child(match &host {
                Some(host) => t!("settings.ollama_set", host = host).to_string(),
                None => t!("settings.ollama_default", host = shown).to_string(),
            }))
            .when(remote, |this| {
                this.child(crate::shell::pages::onboarding::probed(
                    "settings-ollama-remote",
                    div().text_xs().text_color(brand::apricot()).child(t!("settings.ollama_remote", host = shown).to_string()),
                ))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(280.0)).child(crate::shell::pages::onboarding::probed("settings-ollama-host", settings.ollama_host.clone())))
                    .child(crate::shell::pages::onboarding::probed(
                        "settings-ollama-host-save",
                        Button::new("settings-ollama-host-save", t!("settings.ollama_save").to_string()).size(ButtonSize::Sm).on_click(cx.listener(|this, _, window, cx| {
                            let host = this.agent_settings.ollama_host.read(cx).text().trim().to_string();
                            if host.is_empty() {
                                return;
                            }
                            match this.agents.file.set_ollama_host(&host) {
                                Ok(()) => {
                                    this.agent_settings.ollama_host.update(cx, |input, cx| input.set_text(String::new(), window, cx));
                                    this.save_agents(cx);
                                },
                                Err(error) => {
                                    this.agents.error = Some(error);
                                    cx.notify();
                                },
                            }
                        })),
                    ))
                    .when(host.is_some(), |this| {
                        this.child(crate::shell::pages::onboarding::probed(
                            "settings-ollama-host-clear",
                            Button::new("settings-ollama-host-clear", t!("settings.ollama_clear").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(
                                cx.listener(|this, _, _, cx| {
                                    let _ = this.agents.file.set_ollama_host("");
                                    this.save_agents(cx);
                                }),
                            ),
                        ))
                    }),
            );
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("agent-row-", &bounds))
                    .children(rows),
            )
            .child(codex)
            .child(ollama)
            .child(self.devin_cloud_settings(theme, cx))
            .child(form)
            .into_any_element()
    }
}

use gpui::App;

/// The keys bound to `action` everywhere, as a menu shows them ("⇧⌘N"), or nothing.
fn window_keys(action: &dyn gpui::Action, cx: &App) -> String {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    keymap
        .bindings_for_action(action)
        .next()
        .map(|binding| {
            binding
                .keystrokes()
                .iter()
                .map(|k| crate::app_menu::shortcut_text(&k.unparse(gpui::OperatingSystem::Mac)))
                .collect::<String>()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The agents of a globe whose agents.toml adds `local` (command `llm`), with `on` found.
    fn agents(on: &[&str]) -> Agents {
        let mut file = AgentsFile::default();
        file.upsert(AgentEntry { id: "local".into(), name: Some("Local".into()), command: Some("llm".into()), args: vec![], enabled: true, model: None });
        let mut agents = Agents::new();
        agents.specs = catalog::agents(&file);
        agents.found = agents.specs.iter().map(|spec| (spec.command.clone(), on.contains(&spec.command.as_str()).then(|| PathBuf::from("/bin")))).collect();
        agents.detected = true;
        agents.file = file;
        agents
    }

    #[test]
    fn workers_choose_from_the_registrys_installed_agents() {
        let ids = |list: Vec<AgentSpec>| list.into_iter().map(|spec| spec.id).collect::<Vec<_>>();
        let found = agents(&["gemini", "llm"]);
        // Installed ones only, custom agents included, in catalog order.
        assert_eq!(ids(found.for_workers("gemini")), ["gemini", "local"]);
        // A worker's own agent shows even when it isn't installed.
        assert_eq!(ids(found.for_workers("codex")), ["codex", "gemini", "local"]);
        // The default and the badge come from the catalog: no Claude Code here, so Gemini CLI.
        assert_eq!(found.default_agent().map(|spec| spec.id).as_deref(), Some("gemini"));
        assert_eq!(found.recommended().map(|spec| spec.id.as_str()), Some("gemini"));
        assert_eq!(found.worker_agent(""), "gemini");
        assert_eq!(found.worker_agent("local"), "local");
        // Nothing installed: no default, and the message names the one to start with.
        let none = agents(&[]);
        assert_eq!(none.worker_agent(""), "");
        assert!(none.no_agent().contains("Claude Code is the one to start with"), "{}", none.no_agent());
        // The last one started wins while it is installed.
        let mut last = agents(&["claude", "llm"]);
        assert_eq!(last.default_agent().map(|spec| spec.id).as_deref(), Some("claude"));
        last.last = Some("local".into());
        assert_eq!(last.default_agent().map(|spec| spec.id).as_deref(), Some("local"));
        // Before detection, every agent switched on is offered.
        let mut early = agents(&[]);
        early.detected = false;
        assert_eq!(early.for_workers("").len(), early.specs.len());
    }
}
