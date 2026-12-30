//! The Files panel, after Orca's file explorer: a toolbar (root, Collapse All, Refresh, ⋯), a
//! Names | Contents switch, a lazy virtualized tree with git letters, ignored files greyed and
//! the active tab's file revealed, keys (arrows, Enter, type-ahead), a right-click menu with
//! inline New/Rename, and live updates for the open folders. The model is [`crate::files`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla, KeyDownEvent,
    ScrollStrategy, Subscription, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use notify::{RecursiveMode, Watcher};

use crate::tokens::brand;
use crate::commands::shown;
use crate::files::{self, Entry, Query, Results, Row};
use crate::tokens::icons::{
    CHEVRON_DOWN, CHEVRON_RIGHT, CHEVRONS_UP_DOWN, ELLIPSIS, FILE, FOLDER, FOLDER_OPEN, REFRESH_CCW, icon,
};
use crate::tokens::theme::{ActiveTheme, Theme};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::Dialog;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::popover::{Align, Side};
use crate::ui::tooltip::Tooltip;

const ROW: f32 = 26.0;
/// Type-ahead forgets what was typed after this long.
const TYPE_AHEAD: Duration = Duration::from_millis(900);
/// How often changes on disk are picked up.
const TICK: Duration = Duration::from_millis(500);

pub enum FilesEvent {
    /// Open a file, at a line (1-based) when it came from a search result, moving focus to its
    /// tab unless it was clicked in the tree (which keeps the keys for the tree).
    Open(PathBuf, Option<usize>, bool),
}

#[derive(Clone, Copy, PartialEq)]
enum InlineKind {
    NewFile,
    NewFolder,
    Rename,
}

/// A name being typed into the tree: a new entry in a folder, or a rename.
struct Inline {
    kind: InlineKind,
    /// The folder for a new entry, the entry for a rename.
    at: PathBuf,
    input: Entity<TextInput>,
    error: Option<String>,
    /// Enter and edits in the field; dropped with it.
    _submit: Subscription,
}

/// A line of the tree as drawn: an entry, or the inline name field.
enum Line {
    Row(Row),
    Input(usize),
}

/// The repositories the panel may read git statuses for (project code and task folders), and
/// the projects' own repositories, which task checkouts must belong to.
#[derive(Clone, Default, PartialEq)]
pub struct Known {
    pub repos: Vec<PathBuf>,
    pub managed: Vec<PathBuf>,
}

pub struct FilesPanel {
    company: Option<PathBuf>,
    /// The selected row's code folder, and whether the panel shows it instead of the company.
    code: Option<PathBuf>,
    on_code: bool,
    expanded: HashSet<PathBuf>,
    known: Known,
    status_running: bool,
    status_again: bool,
    listings: HashMap<PathBuf, Vec<Entry>>,
    dotfiles: bool,
    show_ignored: bool,
    letters: HashMap<PathBuf, char>,
    ignored: Vec<PathBuf>,
    contents: bool,
    filter: Entity<TextInput>,
    matches: Option<Vec<PathBuf>>,
    /// The Names filter stopped at `files::MAX_FILES` files.
    names_truncated: bool,
    filter_collapsed: HashSet<PathBuf>,
    filter_cancel: Arc<AtomicBool>,
    query: Entity<TextInput>,
    include: Entity<TextInput>,
    exclude: Entity<TextInput>,
    case: bool,
    word: bool,
    regex: bool,
    results: Result<Results, String>,
    searching: bool,
    search_cancel: Arc<AtomicBool>,
    closed_results: HashSet<PathBuf>,
    selected: Option<PathBuf>,
    /// The file last revealed for the active tab, so it's revealed once per change.
    revealed: Option<PathBuf>,
    scroll: UniformListScrollHandle,
    results_scroll: UniformListScrollHandle,
    focus: FocusHandle,
    typed: (String, Instant),
    menu: Option<PathBuf>,
    more_open: bool,
    root_open: bool,
    inline: Option<Inline>,
    confirm_delete: Option<PathBuf>,
    notice: Option<String>,
    /// Folders changed on disk since the last tick.
    dirty: Arc<Mutex<HashSet<PathBuf>>>,
    watcher: Option<notify::RecommendedWatcher>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FilesEvent> for FilesPanel {}

impl Focusable for FilesPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FilesPanel {
    /// Its inputs' placeholders in the app's language, after Settings › General › Language.
    pub fn relabel(&mut self, cx: &mut Context<Self>) {
        let inputs = [
            (self.filter.clone(), t!("files.find_files")),
            (self.query.clone(), t!("common.search")),
            (self.include.clone(), t!("files.include")),
            (self.exclude.clone(), t!("files.exclude")),
        ];
        for (input, text) in inputs {
            input.update(cx, |input, cx| input.set_placeholder(text, cx));
        }
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| TextInput::new(cx).placeholder(t!("files.find_files")));
        let query = cx.new(|cx| TextInput::new(cx).placeholder(t!("common.search")));
        let include = cx.new(|cx| TextInput::new(cx).placeholder(t!("files.include")));
        let exclude = cx.new(|cx| TextInput::new(cx).placeholder(t!("files.exclude")));
        let mut subscriptions = vec![cx.subscribe(&filter, |this: &mut Self, _, event: &InputEvent, cx| {
            if let InputEvent::Change(_) = event {
                this.run_filter(cx);
            }
        })];
        for input in [&query, &include, &exclude] {
            subscriptions.push(cx.subscribe(input, |this: &mut Self, _, event: &InputEvent, cx| {
                if let InputEvent::Change(_) = event {
                    this.run_search(cx);
                }
            }));
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |this, cx| this.pick_up_changes(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            company: None,
            code: None,
            on_code: false,
            expanded: HashSet::new(),
            known: Known::default(),
            status_running: false,
            status_again: false,
            listings: HashMap::new(),
            dotfiles: false,
            show_ignored: true,
            letters: HashMap::new(),
            ignored: Vec::new(),
            contents: false,
            filter,
            matches: None,
            names_truncated: false,
            filter_collapsed: HashSet::new(),
            filter_cancel: Arc::default(),
            query,
            include,
            exclude,
            case: false,
            word: false,
            regex: false,
            results: Ok(Results::default()),
            searching: false,
            search_cancel: Arc::default(),
            closed_results: HashSet::new(),
            selected: None,
            revealed: None,
            scroll: UniformListScrollHandle::new(),
            results_scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            typed: (String::new(), Instant::now()),
            menu: None,
            more_open: false,
            root_open: false,
            inline: None,
            confirm_delete: None,
            notice: None,
            dirty: Arc::default(),
            watcher: None,
            _subscriptions: subscriptions,
        }
    }

    /// The folder shown.
    pub fn root(&self) -> Option<PathBuf> {
        if self.on_code { self.code.clone().or(self.company.clone()) } else { self.company.clone() }
    }

    /// Follows the shell: the company, the selected row's code folder, and the active tab's file
    /// (revealed when it changes). Does nothing when nothing changed; true when something did.
    pub fn sync(
        &mut self,
        company: Option<PathBuf>,
        code: Option<PathBuf>,
        active: Option<PathBuf>,
        known: Known,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut changed = false;
        if known != self.known {
            self.known = known;
            self.refresh_status(cx);
            changed = true;
        }
        let before = self.root();
        if company != self.company {
            self.company = company;
            self.on_code = false;
            changed = true;
        }
        let code = code.filter(|code| code.is_dir());
        if code != self.code {
            self.code = code;
            changed = true;
        }
        if self.root() != before {
            self.reset_root(cx);
        }
        if active != self.revealed {
            self.revealed = active.clone();
            if let Some(path) = active {
                self.reveal(&path, cx);
            }
            changed = true;
        }
        changed
    }

    fn reset_root(&mut self, cx: &mut Context<Self>) {
        self.expanded.clear();
        self.listings.clear();
        self.letters.clear();
        self.ignored.clear();
        self.selected = None;
        self.inline = None;
        self.menu = None;
        // A company opens on its projects.
        if !self.on_code
            && let Some(root) = self.root()
        {
            self.expanded.insert(root.join("projects"));
        }
        self.watch();
        self.refresh_status(cx);
        self.run_filter(cx);
        self.run_search(cx);
        cx.notify();
    }

    /// Watches the root; changes are kept as the folders they happened in, and only open
    /// folders are listed again (see [`Self::pick_up_changes`]).
    fn watch(&mut self) {
        self.watcher = None;
        let Some(root) = self.root() else { return };
        let dirty = self.dirty.clone();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else { return };
            let mut dirty = dirty.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            for path in event.paths {
                if let Some(at) = path.components().position(|part| part.as_os_str() == ".git") {
                    // Only the index or HEAD moving can change letters: noted as `{top}/.git`.
                    if path.file_name().is_some_and(|name| name == "index" || name == "HEAD") {
                        dirty.insert(path.components().take(at + 1).collect());
                    }
                } else if let Some(parent) = path.parent() {
                    dirty.insert(parent.to_path_buf());
                }
            }
        });
        if let Ok(mut watcher) = watcher
            && watcher.watch(&root, RecursiveMode::Recursive).is_ok()
        {
            self.watcher = Some(watcher);
        }
    }

    fn pick_up_changes(&mut self, cx: &mut Context<Self>) {
        let changed: Vec<PathBuf> = {
            let mut dirty = self.dirty.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            dirty.drain().collect()
        };
        if changed.is_empty() {
            return;
        }
        let Some(root) = self.root() else { return };
        let mut shown = false;
        for dir in &changed {
            if *dir == root || self.expanded.contains(dir) {
                self.listings.remove(dir);
                shown = true;
            }
        }
        // Letters change only inside a repository whose statuses are read (anywhere in it: a
        // folder takes its children's letter), or when its index or HEAD moves. Agents writing
        // session logs elsewhere don't rerun git.
        let targets = files::status_targets(&root, &self.known.repos, &self.expanded);
        let in_repo = |dir: &PathBuf| match dir.file_name() {
            Some(name) if name == ".git" => {
                dir.parent().is_some_and(|top| self.known.repos.iter().any(|repo| repo == top))
            },
            _ => targets.iter().any(|top| dir.starts_with(top)),
        };
        if changed.iter().any(in_repo) {
            self.refresh_status(cx);
        }
        if shown {
            cx.notify();
        }
    }

    fn listing(&mut self, dir: &Path) -> Vec<Entry> {
        let dotfiles = self.dotfiles;
        self.listings.entry(dir.to_path_buf()).or_insert_with(|| files::list(dir, dotfiles)).clone()
    }

    /// Git letters and ignored paths for the root's repository and the repositories inside the
    /// open folders, read in the background.
    fn refresh_status(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root() else { return };
        // One run at a time, so an older result never lands after a newer one; a change during
        // a run runs it once more.
        if self.status_running {
            self.status_again = true;
            return;
        }
        self.status_running = true;
        // Only repositories Loomfox made or was given: a repository found while browsing could
        // run programs from its own config, so its files are shown without letters.
        let repos = files::status_targets(&root, &self.known.repos, &self.expanded);
        let managed = self.known.managed.clone();
        let task = cx.background_executor().spawn(async move {
            let mut changes = Vec::new();
            let mut ignored = Vec::new();
            let mut seen = HashSet::new();
            for dir in repos {
                if !files::git_dir_ok(&dir, &managed) {
                    continue;
                }
                let Some(status) = files::repo_status(&dir) else { continue };
                if seen.insert(status.changes.clone()) {
                    changes.extend(status.changes);
                    ignored.extend(status.ignored);
                }
            }
            (files::with_folders(&root, &changes), ignored)
        });
        cx.spawn(async move |this, cx| {
            let (letters, ignored) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.letters = letters;
                this.ignored = ignored;
                this.status_running = false;
                if std::mem::take(&mut this.status_again) {
                    this.refresh_status(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn is_ignored(&self, path: &Path) -> bool {
        self.ignored.iter().any(|ignored| path.starts_with(ignored))
    }

    fn filter_words(&self, cx: &App) -> Vec<String> {
        files::filter_words(&self.filter.read(cx).text())
    }

    /// Runs the Names filter in the background; a newer one cancels it.
    fn run_filter(&mut self, cx: &mut Context<Self>) {
        self.filter_cancel.store(true, Ordering::Relaxed);
        let words = self.filter_words(cx);
        let Some(root) = self.root().filter(|_| !words.is_empty()) else {
            self.matches = None;
            cx.notify();
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.filter_cancel = cancel.clone();
        let dotfiles = self.dotfiles;
        let task = cx.background_executor().spawn(async move {
            let found = files::find_names(&root, &words, dotfiles, files::MAX_FILES, &cancel);
            (!cancel.load(Ordering::Relaxed)).then_some(found)
        });
        cx.spawn(async move |this, cx| {
            if let Some(found) = task.await {
                let _ = this.update(cx, |this, cx| {
                    (this.matches, this.names_truncated) = (Some(found.0), found.1);
                    this.filter_collapsed.clear();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn search_query(&self, cx: &App) -> Query {
        Query {
            text: self.query.read(cx).text().to_string(),
            case: self.case,
            word: self.word,
            regex: self.regex,
            include: self.include.read(cx).text().to_string(),
            exclude: self.exclude.read(cx).text().to_string(),
        }
    }

    /// Runs the Contents search in the background; a newer one cancels it.
    fn run_search(&mut self, cx: &mut Context<Self>) {
        self.search_cancel.store(true, Ordering::Relaxed);
        let query = self.search_query(cx);
        let Some(root) = self.root().filter(|_| !query.text.is_empty()) else {
            self.results = Ok(Results::default());
            self.searching = false;
            cx.notify();
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.search_cancel = cancel.clone();
        self.searching = true;
        let dotfiles = self.dotfiles;
        let task = cx.background_executor().spawn(async move {
            let results = files::search(&root, &query, dotfiles, &cancel);
            (!cancel.load(Ordering::Relaxed)).then_some(results)
        });
        cx.spawn(async move |this, cx| {
            if let Some(results) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.results = results;
                    this.searching = false;
                    this.closed_results.clear();
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// The tree's lines: the Names filter's when it has words, else the open folders', with the
    /// inline name field where a new entry goes.
    fn lines(&mut self, cx: &App) -> Vec<Line> {
        let Some(root) = self.root() else { return Vec::new() };
        let rows = if !self.filter_words(cx).is_empty() {
            let matches = self.matches.clone().unwrap_or_default();
            files::filtered_rows(&root, &matches, &self.filter_collapsed)
        } else {
            // Load what's missing first, so drawing reads only the cache.
            for dir in std::iter::once(root.clone()).chain(self.expanded.iter().cloned().collect::<Vec<_>>()) {
                self.listing(&dir);
            }
            let listings = &self.listings;
            files::rows(&root, &self.expanded, &|dir| listings.get(dir).cloned().unwrap_or_default())
        };
        let rows: Vec<Row> = rows.into_iter().filter(|row| self.show_ignored || !self.is_ignored(&row.path)).collect();
        let mut lines: Vec<Line> = Vec::with_capacity(rows.len() + 1);
        let new_in =
            self.inline.as_ref().filter(|inline| inline.kind != InlineKind::Rename).map(|inline| inline.at.clone());
        if new_in.as_ref() == Some(&root) {
            lines.push(Line::Input(0));
        }
        for row in rows {
            let here = new_in.as_ref() == Some(&row.path);
            let depth = row.depth;
            lines.push(Line::Row(row));
            if here {
                lines.push(Line::Input(depth + 1));
            }
        }
        lines
    }

    /// Opens the folders above `path` and selects it, scrolled into view.
    /// Edit › Find (file names) and Find in Files (contents): switches and focuses the search.
    pub fn search(&mut self, contents: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.contents = contents;
        let input = if contents { &self.query } else { &self.filter };
        input.update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
        cx.notify();
    }

    pub fn reveal(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(root) = self.root().filter(|root| path.starts_with(root) && path != root) else { return };
        for folder in path.ancestors().skip(1) {
            if folder == root {
                break;
            }
            self.expanded.insert(folder.to_path_buf());
        }
        self.selected = Some(path.to_path_buf());
        let lines = self.lines(cx);
        if let Some(ix) = lines.iter().position(|line| matches!(line, Line::Row(row) if row.path == path)) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn toggle(&mut self, path: &Path, cx: &mut Context<Self>) {
        if !self.filter_words(cx).is_empty() {
            if !self.filter_collapsed.remove(path) {
                self.filter_collapsed.insert(path.to_path_buf());
            }
        } else if !self.expanded.remove(path) {
            self.expanded.insert(path.to_path_buf());
            self.refresh_status(cx);
        }
        cx.notify();
    }

    fn activate(&mut self, row: &Row, focus_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(row.path.clone());
        window.focus(&self.focus, cx);
        if row.is_dir {
            self.toggle(&row.path, cx);
        } else {
            cx.emit(FilesEvent::Open(row.path.clone(), None, focus_tab));
        }
        cx.notify();
    }

    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.expanded.clear();
        if let Some(matches) = &self.matches {
            self.filter_collapsed = matches.iter().filter_map(|path| path.parent().map(Path::to_path_buf)).collect();
        }
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.listings.clear();
        self.refresh_status(cx);
        self.run_filter(cx);
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) || self.inline.is_some() {
            return;
        }
        let rows: Vec<Row> = self
            .lines(cx)
            .into_iter()
            .filter_map(|line| match line {
                Line::Row(row) => Some(row),
                Line::Input(_) => None,
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        let at = self.selected.as_ref().and_then(|selected| rows.iter().position(|row| &row.path == selected));
        let keys = &event.keystroke;
        let select = |this: &mut Self, ix: usize, cx: &mut Context<Self>| {
            this.selected = Some(rows[ix].path.clone());
            this.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            cx.notify();
        };
        match keys.key.as_str() {
            "down" => select(self, at.map_or(0, |ix| (ix + 1).min(rows.len() - 1)), cx),
            "up" => select(self, at.map_or(0, |ix| ix.saturating_sub(1)), cx),
            "right" => {
                if let Some(ix) = at.filter(|&ix| rows[ix].is_dir) {
                    if rows[ix].open {
                        if rows.get(ix + 1).is_some_and(|next| next.depth > rows[ix].depth) {
                            select(self, ix + 1, cx);
                        }
                    } else {
                        self.toggle(&rows[ix].path.clone(), cx);
                    }
                }
            },
            "left" => {
                if let Some(ix) = at {
                    if rows[ix].is_dir && rows[ix].open {
                        self.toggle(&rows[ix].path.clone(), cx);
                    } else if let Some(parent) = (0..ix).rev().find(|&up| rows[up].depth < rows[ix].depth) {
                        select(self, parent, cx);
                    }
                }
            },
            "enter" => {
                if let Some(ix) = at {
                    let row = rows[ix].clone();
                    self.activate(&row, true, window, cx);
                }
            },
            "escape" => self.typed.0.clear(),
            "f2" => {
                if let Some(ix) = at {
                    self.start_inline(InlineKind::Rename, rows[ix].path.clone(), window, cx);
                }
            },
            "backspace" | "delete" if keys.modifiers.platform => {
                if let Some(ix) = at {
                    self.confirm_delete = Some(rows[ix].path.clone());
                    cx.notify();
                }
            },
            _ => {
                let Some(typed) = keys.key_char.as_ref().filter(|text| {
                    !keys.modifiers.platform && !keys.modifiers.control && text.chars().all(|c| !c.is_control())
                }) else {
                    return;
                };
                if self.typed.1.elapsed() > TYPE_AHEAD {
                    self.typed.0.clear();
                }
                self.typed.0.push_str(typed);
                self.typed.1 = Instant::now();
                let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
                if let Some(ix) = files::type_ahead(&names, at, &self.typed.0) {
                    select(self, ix, cx);
                }
            },
        }
        cx.stop_propagation();
    }

    fn start_inline(&mut self, kind: InlineKind, at: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = (kind == InlineKind::Rename)
            .then(|| at.file_name().map(|name| name.to_string_lossy().into_owned()))
            .flatten()
            .unwrap_or_default();
        let input = cx.new(|cx| TextInput::new(cx).bare().default_value(name).font_size(px(13.0)));
        let submit =
            cx.subscribe_in(&input, window, |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submit(_) => this.commit_inline(window, cx),
                InputEvent::Change(_) => {
                    if let Some(inline) = &mut this.inline {
                        inline.error = None;
                    }
                },
            });
        if kind != InlineKind::Rename {
            self.expanded.insert(at.clone());
        }
        input.update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
        self.inline = Some(Inline { kind, at, input, error: None, _submit: submit });
        self.menu = None;
        cx.notify();
    }

    fn commit_inline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inline) = &self.inline else { return };
        let name = inline.input.read(cx).text().trim().to_string();
        let done = match inline.kind {
            InlineKind::NewFile => files::new_file(&inline.at, &name),
            InlineKind::NewFolder => files::new_folder(&inline.at, &name),
            InlineKind::Rename => files::rename(&inline.at, &name),
        };
        match done {
            Ok(path) => {
                let parent = path.parent().map(Path::to_path_buf);
                if let Some(parent) = parent {
                    self.listings.remove(&parent);
                }
                let opens = inline.kind == InlineKind::NewFile;
                self.inline = None;
                self.selected = Some(path.clone());
                window.focus(&self.focus, cx);
                self.refresh_status(cx);
                if opens {
                    cx.emit(FilesEvent::Open(path, None, true));
                }
            },
            Err(error) => {
                if let Some(inline) = &mut self.inline {
                    inline.error = Some(error);
                }
            },
        }
        cx.notify();
    }

    fn cancel_inline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inline = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(parent) = path.parent() {
            self.listings.remove(parent);
        }
        self.refresh_status(cx);
        cx.notify();
    }
}

fn run_open(args: &[&std::ffi::OsStr]) {
    if let Err(error) = loomfox_core::platform::command("/usr/bin/open").args(args).spawn() {
        eprintln!("loomfox: could not run open: {error}");
    }
}

/// A git letter's colour, as file tabs show them.
pub fn letter_color(letter: char) -> Option<Hsla> {
    let rgb = match letter {
        'M' => 0xe2c08d,
        'A' => 0x81b88b,
        'D' => 0xc74e39,
        'R' | 'C' | 'U' => 0x73c991,
        _ => return None,
    };
    Some(Hsla::from(gpui::rgb(rgb)))
}

fn copy_text(text: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
}

impl Render for FilesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("FilesPanel");
        let theme = cx.theme().clone();
        let Some(root) = self.root() else { return div().into_any_element() };
        div()
            // Full size, not only a flex child: cached, it is laid out on its own in its bounds.
            .size_full()
            .flex_1()
            .min_h_0()
            .debug_selector(|| "files-panel".into())
            .flex()
            .flex_col()
            .child(self.toolbar(&root, &theme, cx))
            .child(self.switch(&theme, cx))
            .child(if self.contents {
                self.contents_view(&root, &theme, cx)
            } else {
                self.names_view(&root, &theme, window, cx)
            })
            .children(self.delete_dialog(&theme, cx))
            .into_any_element()
    }
}

impl FilesPanel {
    fn small_button(&self, id: &'static str, glyph: &'static [u8], theme: &Theme) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .size(px(22.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .cursor_pointer()
            .hover(|style| style.bg(brand::panel_raised()))
            .child(icon(glyph).size(px(14.0)).text_color(theme.muted_foreground))
    }

    fn toolbar(&self, root: &Path, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let title = div()
            .id("files-root")
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .text_xs()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(div().truncate().child(shown(&name)))
            .when(self.code.is_some(), |this| {
                this.cursor_pointer().child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground))
            });
        let title: AnyElement = match (&self.company, &self.code) {
            (Some(company), Some(code)) => {
                let company_name =
                    company.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let code_name = code.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                DropdownMenu::new("files-root-menu", self.root_open)
                    .side(Side::Bottom)
                    .align(Align::Start)
                    .width(px(240.0))
                    .trigger(title)
                    .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                        this.root_open = *open;
                        cx.notify();
                    }))
                    .label(t!("files.show_files_of"))
                    .item(MenuItem::new(t!("files.company_of", name = shown(&company_name))).radio(!self.on_code).on_select(
                        cx.listener(|this, _, _, cx| {
                            this.root_open = false;
                            if this.on_code {
                                this.on_code = false;
                                this.reset_root(cx);
                            }
                        }),
                    ))
                    .item(MenuItem::new(t!("files.task_code_of", name = shown(&code_name))).radio(self.on_code).on_select(
                        cx.listener(|this, _, _, cx| {
                            this.root_open = false;
                            if !this.on_code {
                                this.on_code = true;
                                this.reset_root(cx);
                            }
                        }),
                    ))
                    .into_any_element()
            },
            _ => title.into_any_element(),
        };
        let reveal = root.to_path_buf();
        let copy = root.to_path_buf();
        let more = DropdownMenu::new("files-more-menu", self.more_open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(220.0))
            .trigger(self.small_button("files-more", ELLIPSIS, theme))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.more_open = *open;
                cx.notify();
            }))
            .item(MenuItem::new(t!("files.show_dotfiles")).checked(self.dotfiles).on_select(cx.listener(|this, _, _, cx| {
                this.more_open = false;
                this.dotfiles = !this.dotfiles;
                this.refresh(cx);
                this.run_search(cx);
            })))
            .item(MenuItem::new(t!("files.show_ignored")).checked(self.show_ignored).on_select(cx.listener(
                |this, _, _, cx| {
                    this.more_open = false;
                    this.show_ignored = !this.show_ignored;
                    this.run_filter(cx);
                    cx.notify();
                },
            )))
            .separator()
            .item(MenuItem::new(t!("files.reveal_in_finder")).on_select(cx.listener(move |this, _, _, cx| {
                this.more_open = false;
                run_open(&[reveal.as_os_str()]);
                cx.notify();
            })))
            .item(MenuItem::new(t!("files.copy_path")).on_select(cx.listener(move |this, _, _, cx| {
                this.more_open = false;
                copy_text(copy.to_string_lossy().into_owned(), cx);
                cx.notify();
            })));
        div()
            .flex_none()
            .h(px(30.0))
            // The panel heading's inset (Files), so the root, the switch and the filter line up.
            .pl_4()
            .pr_1p5()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("files-root-", &bounds))
                    .child(title),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("files-tool-", &bounds))
                    .child(
                        Tooltip::new("files-collapse-tip", t!("files.collapse_all")).trigger(
                            self.small_button("files-collapse", CHEVRONS_UP_DOWN, theme)
                                .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
                        ),
                    )
                    .child(
                        Tooltip::new("files-refresh-tip", t!("files.refresh")).trigger(
                            self.small_button("files-refresh", REFRESH_CCW, theme)
                                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                        ),
                    )
                    .child(more),
            )
            .into_any_element()
    }

    fn switch(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        // Names / Contents: the chosen one filled in fox orange, as Code mode's boards draw it.
        let tab = |id: &'static str, label: gpui::SharedString, on: bool| {
            div()
                .id(id)
                .flex_1()
                .h(px(30.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .text_size(px(13.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .cursor_pointer()
                .when(on, |this| this.bg(brand::fox_orange()).text_color(theme.background))
                .when(!on, |this| this.text_color(theme.foreground).hover(|this| this.bg(brand::panel_raised())))
                .child(label)
        };
        div()
            .flex_none()
            .mx_4()
            .mb_2()
            .p(px(3.0))
            .flex()
            .rounded(px(9.0))
            .border_1()
            .border_color(theme.border)
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("files-mode-", &bounds))
            .child(tab("files-names", t!("files.names").into(), !self.contents).on_click(cx.listener(|this, _, window, cx| {
                this.contents = false;
                this.filter.update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
                cx.notify();
            })))
            .child(tab("files-contents", t!("files.contents").into(), self.contents).on_click(cx.listener(|this, _, window, cx| {
                this.contents = true;
                this.query.update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
                cx.notify();
            })))
            .into_any_element()
    }

    fn names_view(&mut self, root: &Path, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let lines = self.lines(cx);
        let filtering = !self.filter_words(cx).is_empty();
        let empty = if filtering && self.matches.as_ref().is_some_and(Vec::is_empty) {
            Some(if self.names_truncated {
                t!("files.no_names_match_truncated")
            } else {
                t!("files.no_names_match")
            })
        } else if !filtering && lines.is_empty() {
            Some(t!("files.folder_empty"))
        } else if filtering && self.names_truncated {
            Some(t!("files.matches_truncated"))
        } else {
            None
        };
        let count = lines.len();
        let lines = std::rc::Rc::new(lines);
        let root = root.to_path_buf();
        let list = uniform_list(
            "files-tree",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                let theme = cx.theme().clone();
                range.map(|ix| this.line(ix, &lines[ix], &root, &theme, window, cx)).collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1();
        let _ = window;
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().flex_none().px_4().pb_2().child(self.filter.clone()))
            .child(
                div()
                    .id("files-tree-area")
                    .track_focus(&self.focus)
                    .key_context("FilesTree")
                    .on_key_down(cx.listener(Self::on_key))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(list),
            )
            .children(
                empty.map(|text| {
                    div().flex_none().px_3().py_2().text_xs().text_color(theme.muted_foreground).child(text)
                }),
            )
            .children(
                self.notice
                    .clone()
                    .map(|text| div().flex_none().px_3().py_1().text_xs().text_color(theme.destructive).child(text)),
            )
            .into_any_element()
    }

    fn line(
        &mut self,
        ix: usize,
        line: &Line,
        root: &Path,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The first level starts at the panel heading's inset (16), as the root row does.
        let indent = |depth: usize| px(16.0 + depth as f32 * 12.0);
        let row = match line {
            Line::Input(depth) => return self.inline_field(*depth, theme, window, cx),
            Line::Row(row) => row.clone(),
        };
        if let Some(inline) =
            self.inline.as_ref().filter(|inline| inline.kind == InlineKind::Rename && inline.at == row.path)
        {
            let _ = inline;
            return self.inline_field(row.depth, theme, window, cx);
        }
        let letter = self.letters.get(&row.path).copied();
        let color = letter.and_then(letter_color);
        let ignored = self.is_ignored(&row.path);
        let selected = self.selected.as_ref() == Some(&row.path);
        let focused = self.focus.is_focused(window);
        let glyph = match (row.is_dir, row.open) {
            (true, true) => FOLDER_OPEN,
            (true, false) => FOLDER,
            _ => FILE,
        };
        let name_color = if ignored { theme.muted_foreground.opacity(0.6) } else { color.unwrap_or(theme.foreground) };
        let click_row = row.clone();
        let right_row = row.path.clone();
        let element = div()
            .id(("files-row", ix))
            .flex_1()
            .min_w_0()
            .h(px(ROW))
            .flex()
            .items_center()
            .gap_1()
            .pl(indent(row.depth))
            .pr_2()
            .cursor_pointer()
            .when(selected, |this| this.bg(if focused { theme.accent } else { brand::panel_raised() }))
            .hover(|style| style.bg(brand::panel_raised()))
            .child(match row.is_dir {
                true => icon(if row.open { CHEVRON_DOWN } else { CHEVRON_RIGHT })
                    .size(px(12.0))
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .into_any_element(),
                false => div().w(px(12.0)).flex_none().into_any_element(),
            })
            .child(icon(glyph).size(px(14.0)).flex_none().text_color(if ignored {
                theme.muted_foreground.opacity(0.6)
            } else {
                theme.muted_foreground
            }))
            // Names in mono, folders ending in `/`, as Code mode's boards list them.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .ml_1()
                    .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                    .text_size(px(12.5))
                    .text_color(name_color)
                    .child(if row.is_dir { format!("{}/", shown(&row.name)) } else { shown(&row.name).to_string() }),
            )
            .children(letter.map(|letter| {
                div()
                    .flex_none()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(name_color)
                    .child(letter.to_string())
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.activate(&click_row, false, window, cx)))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.selected = Some(right_row.clone());
                    this.menu = Some(right_row.clone());
                    window.focus(&this.focus, cx);
                    cx.notify();
                }),
            );
        let element = if self.menu.as_ref() == Some(&row.path) {
            self.row_menu(&row, root, element.into_any_element(), cx)
        } else {
            element.into_any_element()
        };
        div()
            .w_full()
            .flex()
            .on_children_prepainted(move |bounds, _, _| crate::probe::record_all(&format!("files-row-{ix}-"), &bounds))
            .child(element)
            .into_any_element()
    }

    fn inline_field(&self, depth: usize, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(inline) = &self.inline else { return div().into_any_element() };
        let glyph = if inline.kind == InlineKind::NewFolder { FOLDER } else { FILE };
        let _ = window;
        div()
            .id("files-inline")
            .w_full()
            .h(px(ROW))
            .flex()
            .items_center()
            .gap_1()
            .pl(px(10.0 + depth as f32 * 12.0 + 13.0))
            .pr_2()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel_inline(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(icon(glyph).size(px(14.0)).flex_none().text_color(theme.muted_foreground))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(21.0))
                    .px_1()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(if inline.error.is_some() { theme.destructive } else { brand::fox_orange() })
                    .bg(theme.background)
                    .child(inline.input.clone()),
            )
            .when_some(inline.error.clone(), |this, error| {
                this.child(Tooltip::new("files-inline-error", error.clone()).trigger(
                    div().id("files-inline-error-dot").size(px(8.0)).flex_none().rounded_full().bg(theme.destructive),
                ))
            })
            .into_any_element()
    }

    fn row_menu(&self, row: &Row, root: &Path, trigger: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let path = row.path.clone();
        let folder =
            if row.is_dir { path.clone() } else { path.parent().map(Path::to_path_buf).unwrap_or(root.to_path_buf()) };
        let relative = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
        let close = |this: &mut Self| this.menu = None;
        let (open, ide, reveal, copy, rename, duplicate, delete) =
            (path.clone(), path.clone(), path.clone(), path.clone(), path.clone(), path.clone(), path.clone());
        let (new_file, new_folder) = (folder.clone(), folder);
        let is_dir = row.is_dir;
        DropdownMenu::new(("files-row-menu", path.to_string_lossy().len()), true)
            .full_width(true)
            .side(Side::Bottom)
            .align(Align::Start)
            .width(px(220.0))
            .trigger(trigger)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.menu = None;
                    cx.notify();
                }
            }))
            .item(MenuItem::new(t!("common.open")).disabled(is_dir).on_select(cx.listener(move |this, _, _, cx| {
                close(this);
                cx.emit(FilesEvent::Open(open.clone(), None, true));
                cx.notify();
            })))
            .item(MenuItem::new(t!("files.open_default")).on_select(cx.listener(move |this, _, _, cx| {
                close(this);
                run_open(&[ide.as_os_str()]);
                cx.notify();
            })))
            .item(MenuItem::new(t!("files.reveal_in_finder")).on_select(cx.listener(move |this, _, _, cx| {
                close(this);
                run_open(&["-R".as_ref(), reveal.as_os_str()]);
                cx.notify();
            })))
            .separator()
            .item(MenuItem::new(t!("files.copy_path")).on_select(cx.listener(move |this, _, _, cx| {
                close(this);
                copy_text(copy.to_string_lossy().into_owned(), cx);
                cx.notify();
            })))
            .item(MenuItem::new(t!("files.copy_relative")).on_select(cx.listener(move |this, _, _, cx| {
                close(this);
                copy_text(relative.clone(), cx);
                cx.notify();
            })))
            .separator()
            .item(MenuItem::new(t!("files.new_file")).on_select(cx.listener(move |this, _, window, cx| {
                this.start_inline(InlineKind::NewFile, new_file.clone(), window, cx);
            })))
            .item(MenuItem::new(t!("files.new_folder")).on_select(cx.listener(move |this, _, window, cx| {
                this.start_inline(InlineKind::NewFolder, new_folder.clone(), window, cx);
            })))
            .item(MenuItem::new(t!("files.rename")).on_select(cx.listener(move |this, _, window, cx| {
                this.start_inline(InlineKind::Rename, rename.clone(), window, cx);
            })))
            .item(MenuItem::new(t!("files.duplicate")).on_select(cx.listener(move |this, _, _, cx| {
                close(this);
                match files::duplicate(&duplicate) {
                    Ok(copy) => {
                        this.notice = None;
                        this.selected = Some(copy);
                    },
                    Err(error) => this.notice = Some(error),
                }
                this.changed(&duplicate.clone(), cx);
            })))
            .separator()
            .item(MenuItem::new(t!("files.move_to_trash_dots")).destructive(true).on_select(cx.listener(move |this, _, _, cx| {
                close(this);
                this.confirm_delete = Some(delete.clone());
                cx.notify();
            })))
            .into_any_element()
    }

    fn delete_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let path = self.confirm_delete.clone()?;
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let kind = if path.is_dir() { "folder" } else { "file" };
        let root = self.root()?;
        let footer = div()
            .flex()
            .gap_2()
            .justify_end()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("files-delete-", &bounds))
            .child(
                Button::new("files-delete-cancel", t!("common.cancel"))
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_delete = None;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("files-delete-confirm", t!("files.move_to_trash"))
                    .variant(ButtonVariant::Destructive)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm_delete = None;
                        match files::trash(&path, &root) {
                            Ok(()) => this.notice = None,
                            Err(error) => this.notice = Some(error),
                        }
                        this.changed(&path.clone(), cx);
                    })),
            );
        let _ = theme;
        Some(
            Dialog::new("files-delete", true)
                .title(t!("files.trash_title", name = shown(&name)))
                .description(if kind == "folder" { t!("files.trash_folder_line") } else { t!("files.trash_file_line") })
                .width(px(380.0))
                .footer(footer)
                .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                    if !*open {
                        this.confirm_delete = None;
                        cx.notify();
                    }
                }))
                .into_any_element(),
        )
    }

    fn toggle_button(
        id: &'static str,
        label: &'static str,
        tip: gpui::SharedString,
        on: bool,
        flip: fn(&mut Self),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Tooltip::new((id, 1usize), tip)
            .trigger(
                div()
                    .id(id)
                    .h(px(20.0))
                    .min_w(px(22.0))
                    .px_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .when(on, |this| this.bg(theme.accent).text_color(theme.foreground))
                    .when(!on, |this| this.text_color(theme.muted_foreground))
                    .hover(|style| style.bg(brand::panel_raised()))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        flip(this);
                        this.run_search(cx);
                    })),
            )
            .into_any_element()
    }

    fn contents_view(&mut self, root: &Path, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let toggles = div()
            .flex()
            .items_center()
            .gap_0p5()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("files-search-toggle-", &bounds))
            .child(Self::toggle_button(
                "files-case",
                "Aa",
                t!("files.match_case").into(),
                self.case,
                |this| this.case = !this.case,
                theme,
                cx,
            ))
            .child(Self::toggle_button(
                "files-word",
                "ab",
                t!("files.whole_word").into(),
                self.word,
                |this| this.word = !this.word,
                theme,
                cx,
            ))
            .child(Self::toggle_button(
                "files-regex",
                ".*",
                t!("files.regex").into(),
                self.regex,
                |this| this.regex = !this.regex,
                theme,
                cx,
            ));
        let summary = match &self.results {
            Err(error) => div().text_color(theme.destructive).child(error.clone()),
            Ok(_) if self.query.read(cx).text().is_empty() => div(),
            Ok(_) if self.searching => div().child(t!("files.searching")),
            Ok(results) if results.files.is_empty() => div().child(t!("files.no_results")),
            Ok(results) => div().child(t!(
                "files.results",
                results = crate::i18n::count(results.matches, "files.results"),
                files = crate::i18n::count(results.files.len(), "files.in_files"),
                truncated = if results.truncated { t!("files.stopped_early") } else { "".into() }
            )),
        };
        // Flattened: a header per file, then its lines unless closed.
        let mut items: Vec<(PathBuf, Option<files::Hit>, usize)> = Vec::new();
        if let Ok(results) = &self.results {
            for file in &results.files {
                items.push((file.path.clone(), None, file.hits.len()));
                if !self.closed_results.contains(&file.path) {
                    items.extend(file.hits.iter().map(|hit| (file.path.clone(), Some(hit.clone()), 0)));
                }
            }
        }
        let count = items.len();
        let items = std::rc::Rc::new(items);
        let root = root.to_path_buf();
        let list = uniform_list(
            "files-results",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let theme = cx.theme().clone();
                range
                    .map(|ix| {
                        div()
                            .on_children_prepainted(move |bounds, _, _| {
                                crate::probe::record_all(&format!("files-result-{ix}-"), &bounds)
                            })
                            .child(this.result_line(ix, &items[ix], &root, &theme, cx))
                            .into_any_element()
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.results_scroll)
        .flex_1();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("files-search-field-", &bounds))
                    .child(
                        div()
                            .relative()
                            .child(self.query.clone())
                            .child(div().absolute().right(px(4.0)).top(px(6.0)).child(toggles)),
                    )
                    .child(self.include.clone())
                    .child(self.exclude.clone())
                    .child(
                        div()
                            .h(px(20.0))
                            .flex()
                            .items_center()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(summary),
                    ),
            )
            .child(div().flex_1().min_h_0().flex().flex_col().child(list))
            .into_any_element()
    }

    fn result_line(
        &mut self,
        ix: usize,
        item: &(PathBuf, Option<files::Hit>, usize),
        root: &Path,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (path, hit, count) = item;
        let path = path.clone();
        match hit {
            None => {
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let folder = path
                    .parent()
                    .and_then(|parent| parent.strip_prefix(root).ok())
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let closed = self.closed_results.contains(&path);
                let color = self.letters.get(&path).copied().and_then(letter_color).unwrap_or(theme.foreground);
                div()
                    .id(("files-result-file", ix))
                    .h(px(ROW))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .cursor_pointer()
                    .hover(|style| style.bg(brand::panel_raised()))
                    .child(
                        icon(if closed { CHEVRON_RIGHT } else { CHEVRON_DOWN })
                            .size(px(12.0))
                            .flex_none()
                            .text_color(theme.muted_foreground),
                    )
                    .child(icon(FILE).size(px(13.0)).flex_none().text_color(theme.muted_foreground))
                    .child(
                        div().flex_none().max_w(px(170.0)).truncate().text_sm().text_color(color).child(shown(&name)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(shown(&folder)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .rounded_full()
                            .bg(brand::panel_raised())
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(count.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.closed_results.remove(&path) {
                            this.closed_results.insert(path.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            },
            Some(hit) => {
                let line = hit.line;
                // The line in pieces, matches highlighted.
                let mut pieces: Vec<AnyElement> = Vec::new();
                let mut at = 0;
                for range in &hit.ranges {
                    if range.start > at {
                        pieces.push(div().child(hit.text[at..range.start].to_string()).into_any_element());
                    }
                    pieces.push(
                        div()
                            .bg(brand::fox_orange().opacity(0.28))
                            .rounded(px(2.0))
                            .text_color(theme.foreground)
                            .child(hit.text[range.clone()].to_string())
                            .into_any_element(),
                    );
                    at = range.end;
                }
                if at < hit.text.len() {
                    pieces.push(div().child(hit.text[at..].to_string()).into_any_element());
                }
                div()
                    .id(("files-result-line", ix))
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl(px(30.0))
                    .pr_2()
                    .cursor_pointer()
                    .hover(|style| style.bg(brand::panel_raised()))
                    .child(
                        div()
                            .flex_none()
                            .w(px(28.0))
                            .text_right()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(line.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .whitespace_nowrap()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .children(pieces),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(FilesEvent::Open(path.clone(), Some(line), true))))
                    .into_any_element()
            },
        }
    }
}
