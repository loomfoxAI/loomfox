//! A worktree's changes against its base, read for review. Two forms share it:
//!
//! - the "Form.tsx · diff" tab ([`Mode::Tab`]): a stepper bar (File ‹ 1 of 3 ›, Change ‹ 2 of 7 ›
//!   and a strip of the files), then every file's hunks, the current change outlined; long files
//!   fold to one line until expanded;
//! - Review changes ([`Mode::Full`]), shown in the centre in place of the tabs: the bar with
//!   Unified / Split and how many files are viewed, the bot's summary and checks, each file with
//!   a Viewed box (only the current one open), comments on lines, and Request changes / Commit /
//!   Merge into main at the bottom;
//! - the Merge form's ([`Mode::Merge`]): every file of the merge it binds, read only, each one
//!   folding up from its header, in a column the form scrolls.
//!
//! Lines, hunks and changes come from [`loomfox_core::review`]; viewed files and comments are
//! kept in the worktree's git folder by the same module.

use std::collections::HashSet;
use std::path::PathBuf;

use gpui::{
    AnyElement, App, Context, Div, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, KeyDownEvent, ScrollHandle,
    SharedString, Stateful, Window, div, prelude::*, px, rgb,
};
use loomfox_core::review::{self, Comment, DiffLine, LineKind, Notes, ReviewFile};

use crate::shell::atoms::glyphs::Glyph;
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_DOWN, CHEVRON_LEFT, CHEVRON_RIGHT, CHEVRON_UP, icon};
use crate::tokens::theme::{ActiveTheme, Theme};
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::input::TextInput;

/// Which form the view takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Tab,
    Full,
    Merge,
}

/// What the view asks of the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffEvent {
    /// Send the comments to the bot that made the changes.
    RequestChanges(String),
    Commit,
    Merge,
}

/// What the view shows for its reading. "No changes" only ever follows a finished read that
/// found none: until the first read lands it is loading, and a read that failed says why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffState {
    /// The first read is on its way.
    Loading,
    /// The read failed and there is no earlier diff to show: why.
    Error(String),
    /// A finished read found no changes.
    Empty,
    /// There are changes to show (a re-read on its way keeps them shown).
    Changes,
    /// The last read failed, and the diff shown is an earlier one: why. It stays shown, marked,
    /// and nothing acts on it (Merge, Viewed) until a read works again.
    Stale(String),
}

/// Whether Merge and Viewed may act on what is shown: only a diff the last read gave.
pub fn can_act(state: &DiffState) -> bool {
    *state == DiffState::Changes
}

/// [`DiffState`] from what is known: whether a read has finished, its error, and how many
/// files it found (or an earlier one did).
pub fn diff_state(read: bool, error: Option<&str>, files: usize) -> DiffState {
    match (files, read, error) {
        (1.., true, Some(error)) => DiffState::Stale(error.to_string()),
        (1.., _, _) => DiffState::Changes,
        (0, false, _) => DiffState::Loading,
        (0, true, Some(error)) => DiffState::Error(error.to_string()),
        (0, true, None) => DiffState::Empty,
    }
}

/// The line over a diff whose re-read failed: the error's own full stop is dropped, as the
/// sentence goes on after it.
fn stale_line(base: &str, error: &str) -> String {
    t!("diff.stale", base = base, error = error.trim_end().trim_end_matches('.')).into_owned()
}

/// The bot's own words on the work, with its checks, for the top of Review changes.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub name: String,
    pub portrait: Option<PathBuf>,
    pub text: String,
    /// Each check: its shape and words ("Tests 41/41").
    pub checks: Vec<(Glyph, String)>,
}

/// A file this long or longer folds in the tab until it is expanded or current.
const FOLD_LINES: usize = 40;

/// In the Merge form, files open until this many lines are shown; the rest start folded, each
/// still saying how many changes and lines it holds (never left out).
const MERGE_OPEN_LINES: usize = 3_000;

/// How many lines a file's hunks show.
pub fn line_count(file: &ReviewFile) -> usize {
    file.hunks.iter().map(|hunk| hunk.lines.len()).sum()
}

pub struct DiffView {
    mode: Mode,
    /// The worktree, where notes are kept; none for a diff with nowhere to keep them.
    dir: Option<PathBuf>,
    base: String,
    files: Vec<ReviewFile>,
    /// A read of the worktree has finished (`files` is what it found), and why it failed.
    read: bool,
    error: Option<String>,
    notes: Notes,
    /// The current file, and the current change across all files.
    file: usize,
    change: usize,
    split: bool,
    expanded: HashSet<usize>,
    /// The Merge form's files folded up to their header.
    collapsed: HashSet<usize>,
    /// The line a comment is being written on: file, line, old side.
    draft: Option<(String, u32, bool)>,
    draft_input: gpui::Entity<TextInput>,
    summary: Option<Summary>,
    /// Who made the changes, for "Request changes from Fern".
    who: Option<String>,
    focus: FocusHandle,
    mono: SharedString,
    scroll: ScrollHandle,
}

impl EventEmitter<DiffEvent> for DiffView {}

impl DiffView {
    /// A view of the worktree `dir`'s changes against `base`: `read` when a read has finished
    /// (`files` and `error` are what it found), else it shows the changes loading until
    /// [`Self::set_read`]. Its notes are loaded from the worktree's git folder.
    #[allow(clippy::too_many_arguments)]
    pub fn for_worktree(
        mode: Mode,
        dir: PathBuf,
        base: String,
        files: Vec<ReviewFile>,
        read: bool,
        error: Option<String>,
        mono: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::empty(mode, mono, cx);
        view.notes = review::load_notes(&dir);
        view.dir = Some(dir);
        view.base = base;
        view.files = files;
        view.read = read;
        view.error = error;
        view
    }

    /// The Merge form's view of exactly `files`, as read: nothing kept, no comments, nothing to
    /// act on. Files past [`MERGE_OPEN_LINES`] start folded.
    pub fn for_merge(base: String, files: Vec<ReviewFile>, mono: SharedString, cx: &mut Context<Self>) -> Self {
        let mut view = Self::empty(Mode::Merge, mono, cx);
        let mut open = 0;
        for (ix, file) in files.iter().enumerate() {
            open += line_count(file);
            if open > MERGE_OPEN_LINES && ix > 0 {
                view.collapsed.insert(ix);
            }
        }
        view.base = base;
        view.files = files;
        view.read = true;
        view
    }

    /// Whether the Merge form's file `ix` is folded up to its header.
    pub fn is_collapsed(&self, ix: usize) -> bool {
        self.collapsed.contains(&ix)
    }

    pub fn toggle_collapsed(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&ix) {
            self.collapsed.insert(ix);
        }
        cx.notify();
    }

    fn empty(mode: Mode, mono: SharedString, cx: &mut Context<Self>) -> Self {
        Self {
            mode,
            dir: None,
            base: String::new(),
            files: Vec::new(),
            read: false,
            error: None,
            notes: Notes::default(),
            file: 0,
            change: 0,
            split: false,
            expanded: HashSet::new(),
            collapsed: HashSet::new(),
            draft: None,
            draft_input: cx.new(|cx| TextInput::new(cx).multi_line(2).placeholder("Leave a comment")),
            summary: None,
            who: None,
            focus: cx.focus_handle(),
            mono,
            scroll: ScrollHandle::new(),
        }
    }

    /// "Form.tsx · diff": the current file's.
    pub fn title(&self) -> String {
        match self.files.get(self.file) {
            Some(file) => format!("{} · diff", loomfox_core::visible::escaped(file_name(&file.path))),
            None => "Changes".into(),
        }
    }

    /// What the view shows: loading, an error, no changes, or the changes.
    pub fn state(&self) -> DiffState {
        diff_state(self.read, self.error.as_deref(), self.files.len())
    }

    /// A finished read of the same worktree: its base, its files and why it failed. The current
    /// file stays current when it is still there. A failed re-read keeps the diff already shown, marked stale.
    pub fn set_read(&mut self, base: String, files: Vec<ReviewFile>, error: Option<String>, cx: &mut Context<Self>) {
        self.read = true;
        self.error = error;
        if !base.is_empty() {
            self.base = base;
        }
        if self.error.is_some() && files.is_empty() && !self.files.is_empty() {
            cx.notify();
            return;
        }
        let current = self.files.get(self.file).map(|file| file.path.clone());
        self.files = files;
        self.file = current.and_then(|path| self.files.iter().position(|file| file.path == path)).unwrap_or(0);
        self.change = self.change.min(self.change_count().saturating_sub(1));
        if let Some(dir) = &self.dir {
            self.notes = review::load_notes(dir);
        }
        cx.notify();
    }

    pub fn set_summary(&mut self, summary: Option<Summary>, who: Option<String>, cx: &mut Context<Self>) {
        self.summary = summary;
        self.who = who;
        cx.notify();
    }

    /// Makes `path` the current file, its first change the current change.
    pub fn show_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(ix) = self.files.iter().position(|file| file.path == path) {
            self.go_file(ix, cx);
        }
    }

    pub fn files(&self) -> &[ReviewFile] {
        &self.files
    }

    pub fn comment_count(&self) -> usize {
        self.notes.comments.len()
    }

    fn change_count(&self) -> usize {
        self.files.iter().map(|file| file.changes.len()).sum()
    }

    /// The file and its own change index of global change `n`.
    fn locate_change(&self, n: usize) -> Option<(usize, usize)> {
        let mut left = n;
        for (ix, file) in self.files.iter().enumerate() {
            if left < file.changes.len() {
                return Some((ix, left));
            }
            left -= file.changes.len();
        }
        None
    }

    fn first_change_of(&self, file: usize) -> usize {
        self.files.iter().take(file).map(|file| file.changes.len()).sum()
    }

    fn go_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.files.len() {
            return;
        }
        self.file = ix;
        self.change = self.first_change_of(ix).min(self.change_count().saturating_sub(1));
        self.scroll.scroll_to_top_of_item(self.scroll_index(ix));
        cx.notify();
    }

    fn go_change(&mut self, n: usize, cx: &mut Context<Self>) {
        if let Some((file, _)) = self.locate_change(n) {
            self.change = n;
            self.file = file;
            self.scroll.scroll_to_top_of_item(self.scroll_index(file));
            cx.notify();
        }
    }

    /// The scrolled column's child that holds file `ix`: the summary card comes first in Review
    /// changes.
    fn scroll_index(&self, ix: usize) -> usize {
        ix + usize::from(self.mode == Mode::Full && self.summary.is_some())
    }

    fn viewed_count(&self) -> usize {
        self.files.iter().filter(|file| self.notes.is_viewed(file)).count()
    }

    fn toggle_viewed(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !can_act(&self.state()) {
            return;
        }
        let Some(file) = self.files.get(ix) else { return };
        let viewed = !self.notes.is_viewed(file);
        self.notes.set_viewed(file, viewed);
        self.save();
        // Marking the current file viewed moves on to the next one not viewed yet.
        if viewed
            && ix == self.file
            && let Some(next) = (0..self.files.len()).map(|step| (ix + 1 + step) % self.files.len()).find(|next| !self.notes.is_viewed(&self.files[*next]))
        {
            self.go_file(next, cx);
        }
        cx.notify();
    }

    fn save(&self) {
        if let Some(dir) = &self.dir
            && let Err(error) = review::save_notes(dir, &self.notes)
        {
            eprintln!("loomfox: review notes: {error}");
        }
    }

    fn start_comment(&mut self, path: String, line: u32, old_side: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.dir.is_none() {
            return;
        }
        self.draft = Some((path, line, old_side));
        self.draft_input.update(cx, |input, cx| input.prefill("", cx));
        let focus = self.draft_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn add_comment(&mut self, cx: &mut Context<Self>) {
        let text = self.draft_input.read(cx).text().trim().to_string();
        let Some((path, line, old_side)) = self.draft.take() else { return };
        if !text.is_empty() {
            self.notes.comments.push(Comment { path, line, old_side, text, at: loomfox_core::time::now() });
            self.save();
        }
        cx.notify();
    }

    fn remove_comment(&mut self, at: String, cx: &mut Context<Self>) {
        self.notes.comments.retain(|comment| comment.at != at);
        self.save();
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.is_some() {
            return;
        }
        let keys = &event.keystroke;
        match (keys.key.as_str(), keys.modifiers.alt) {
            ("[", false) => self.go_file(self.file.saturating_sub(1), cx),
            ("]", false) => self.go_file(self.file + 1, cx),
            ("up", true) => self.go_change(self.change.saturating_sub(1), cx),
            ("down", true) => self.go_change(self.change + 1, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

/// A file's mode change in its header's words: what Merge would make executable or a link
/// is said, never only in the diff text. A link's target is shown escaped.
pub(in crate::shell) fn mode_label(mode: &review::ModeChange) -> String {
    match mode {
        review::ModeChange::NewExecutable => t!("diff.mode_new_executable").into_owned(),
        review::ModeChange::NowExecutable => t!("diff.mode_now_executable").into_owned(),
        review::ModeChange::NoLongerExecutable => t!("diff.mode_no_longer_executable").into_owned(),
        review::ModeChange::SymlinkTo(target) => t!("diff.mode_symlink", target = loomfox_core::visible::escaped(target)).into_owned(),
        review::ModeChange::NoLongerSymlink => t!("diff.mode_no_longer_symlink").into_owned(),
        review::ModeChange::SymlinkToExecutable => t!("diff.mode_symlink_to_executable").into_owned(),
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

// Colours of the board's diff: green and red washes under light text, blue hunk headers.
pub(in crate::shell) fn added_bg() -> Hsla {
    Hsla { a: 0.09, ..brand::success() }
}
pub(in crate::shell) fn removed_bg() -> Hsla {
    Hsla { a: 0.09, ..rgb(0xf07a6a).into() }
}
pub(in crate::shell) fn added_fg() -> Hsla {
    rgb(0xb9f0cf).into()
}
pub(in crate::shell) fn removed_fg() -> Hsla {
    rgb(0xf8b7ad).into()
}
fn number_fg() -> Hsla {
    rgb(0x5c5b60).into()
}
fn minus_fg() -> Hsla {
    rgb(0xf07a6a).into()
}
fn header_bg() -> Hsla {
    rgb(0x161618).into()
}

/// `M`, `A`, `D` in the editors' colours.
fn letter_color(letter: char) -> Hsla {
    match letter {
        'A' | 'U' => brand::success(),
        'D' => minus_fg(),
        _ => brand::apricot(),
    }
}

/// "+12 −2" in green and red.
pub(in crate::shell) fn plus_minus(added: usize, removed: usize, size: f32) -> Div {
    div()
        .flex()
        .gap(px(6.0))
        .text_size(px(size))
        .when(added > 0 || removed == 0, |this| this.child(div().text_color(brand::success()).child(format!("+{added}"))))
        .when(removed > 0, |this| this.child(div().text_color(minus_fg()).child(format!("−{removed}"))))
}

/// A bordered square button with a chevron, for the steppers.
fn step_button(id: impl Into<gpui::ElementId>, glyph: &'static [u8], theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(26.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .border_1()
        .border_color(theme.border)
        .bg(header_bg())
        .cursor_pointer()
        .hover(|this| this.bg(brand::panel_raised()))
        .child(icon(glyph).size(px(13.0)).text_color(theme.foreground))
}

impl Focusable for DiffView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DiffView {
    fn file_stepper(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let total = self.files.len();
        let (prev, next) = (self.file.saturating_sub(1), self.file + 1);
        let label = match self.mode {
            Mode::Tab => div()
                .px_1()
                .child(div().flex().gap_1().child(div().font_weight(FontWeight::SEMIBOLD).text_color(brand::done()).child(format!("{}", self.file + 1))).child(format!("of {total}"))),
            Mode::Full | Mode::Merge => div().px_1().text_color(theme.foreground).child(format!("File {}/{total}", self.file + 1)),
        };
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .when(self.mode == Mode::Tab, |this| this.child(div().mr(px(2.0)).text_color(brand::quiet()).child("File")))
            .child(step_button("diff-file-prev", CHEVRON_LEFT, theme).on_click(cx.listener(move |this, _, _, cx| this.go_file(prev, cx))))
            .child(label.text_color(theme.foreground))
            .child(step_button("diff-file-next", CHEVRON_RIGHT, theme).on_click(cx.listener(move |this, _, _, cx| this.go_file(next, cx))))
    }

    fn change_stepper(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let total = self.change_count();
        let at = if total == 0 { 0 } else { self.change + 1 };
        let (prev, next) = (self.change.saturating_sub(1), self.change + 1);
        let label = match self.mode {
            Mode::Tab => div()
                .px_1()
                .flex()
                .gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(brand::done()).child(format!("{at}")))
                .child(format!("of {total}")),
            Mode::Full | Mode::Merge => div().px_1().child(format!("Change {at}/{total}")),
        };
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .when(self.mode == Mode::Tab, |this| this.child(div().mr(px(2.0)).text_color(brand::quiet()).child("Change")))
            .child(step_button("diff-change-prev", CHEVRON_UP, theme).on_click(cx.listener(move |this, _, _, cx| this.go_change(prev, cx))))
            .child(label.text_color(theme.foreground))
            .child(step_button("diff-change-next", CHEVRON_DOWN, theme).on_click(cx.listener(move |this, _, _, cx| this.go_change(next, cx))))
    }

    /// The tab's bar: steppers, then a chip per file, then the keys.
    fn tab_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let chips = self.files.iter().enumerate().map(|(ix, file)| {
            let on = ix == self.file;
            div()
                .id(("diff-chip", ix))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(if on { rgb(0x3a3a3d).into() } else { gpui::transparent_black() })
                .when(on, |this| this.bg(rgb(0x1b1b1e)))
                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                .text_size(px(12.0))
                .text_color(if on { theme.foreground } else { theme.muted_foreground })
                .cursor_pointer()
                .child(loomfox_core::visible::escaped(file_name(&file.path)))
                .child(plus_minus(file.added, file.removed, 12.0))
                .on_click(cx.listener(move |this, _, _, cx| this.go_file(ix, cx)))
        }).collect::<Vec<_>>();
        div()
            .flex_none()
            .h(px(42.0))
            .px_3()
            .flex()
            .items_center()
            .gap(px(10.0))
            .border_b_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .text_size(px(12.5))
            .text_color(theme.muted_foreground)
            .whitespace_nowrap()
            .overflow_hidden()
            .child(self.file_stepper(theme, cx))
            .child(div().w(px(1.0)).h(px(18.0)).bg(theme.border))
            .child(self.change_stepper(theme, cx))
            .child(div().flex_1().min_w_0().ml(px(6.0)).flex().gap(px(4.0)).overflow_hidden().children(chips))
            .child(div().flex_none().text_size(px(11.5)).text_color(brand::idle()).child("[ ] files · ⌥↑↓ changes"))
    }

    /// Review changes' bar: what is reviewed against what, Unified / Split, the steppers and
    /// how many files are viewed.
    fn full_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (added, removed) = review::totals(&self.files);
        let files = self.files.len();
        let segment = |id: &'static str, label: &'static str, on: bool, split: bool, cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(10.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .when(on, |this| this.bg(rgb(0x2a2a2d)).text_color(theme.foreground).font_weight(FontWeight::SEMIBOLD))
                .when(!on, |this| this.text_color(theme.muted_foreground))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.split = split;
                    cx.notify();
                }))
        };
        div()
            .flex_none()
            .h(px(46.0))
            .px_5()
            .flex()
            .items_center()
            .gap(px(10.0))
            .border_b_1()
            .border_color(theme.border)
            .text_size(px(13.0))
            .text_color(theme.muted_foreground)
            .whitespace_nowrap()
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(brand::done()).child("Review changes"))
            .when(self.read || files > 0, |this| {
                this.child(format!("→ {} · {files} file{}", self.base, if files == 1 { "" } else { "s" })).child(plus_minus(added, removed, 13.0))
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .p(px(2.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme.border)
                    .text_size(px(12.5))
                    .child(segment("diff-unified", "Unified", !self.split, false, cx))
                    .child(segment("diff-split", "Split", self.split, true, cx)),
            )
            .child(self.file_stepper(theme, cx))
            .child(self.change_stepper(theme, cx))
            .child(div().text_color(theme.muted_foreground).child(format!("{}/{files} viewed", self.viewed_count())))
    }

    fn summary_card(&self, summary: &Summary, theme: &Theme, cx: &App) -> AnyElement {
        let chips = summary.checks.iter().enumerate().map(|(ix, (glyph, words))| {
            crate::shell::molecules::task_state::glyph_badge(*glyph, words.clone(), format!("review-check-{ix}"), theme, cx)
        });
        div()
            .mx_5()
            .mt_4()
            .p_4()
            .flex()
            .gap_3()
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(rgb(0x121214))
            .child(div().flex_none().child(crate::shell::molecules::foxes::fox_avatar(&summary.name, summary.portrait.as_ref(), 32.0)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(brand::done()).child(format!("{}’s summary", summary.name)))
                    // The report is markdown: bold, headings and lists drawn, not shown as marks.
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .text_size(px(13.5))
                            .text_color(theme.foreground)
                            .children(crate::shell::organisms::markdown::render_text_compact(&summary.text, "review-summary", cx)),
                    )
                    .when(!summary.checks.is_empty(), |this| this.child(div().pt_1().flex().flex_wrap().gap(px(6.0)).children(chips))),
            )
            .into_any_element()
    }

    /// A file's header: letter, path, +/−, and Viewed.
    fn file_header(&self, ix: usize, file: &ReviewFile, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let viewed = self.notes.is_viewed(file);
        let full = self.mode == Mode::Full;
        let merge = self.mode == Mode::Merge;
        let viewed_control = if merge {
            // Folds the file up to this header, or opens it again.
            let glyph = if self.is_collapsed(ix) { CHEVRON_RIGHT } else { CHEVRON_DOWN };
            div().flex().items_center().child(icon(glyph).size(px(14.0)).text_color(theme.muted_foreground)).into_any_element()
        } else if full {
            div()
                .child(
                    Checkbox::new(("diff-viewed", ix), viewed)
                        .label("Viewed")
                        .disabled(!can_act(&self.state()))
                        .on_toggle(cx.listener(move |this, _: &bool, _, cx| this.toggle_viewed(ix, cx))),
                )
                .into_any_element()
        } else {
            div()
                .id(("diff-viewed", ix))
                .text_size(px(12.0))
                .text_color(if viewed { theme.muted_foreground } else { brand::quiet() })
                .cursor_pointer()
                .hover(|this| this.text_color(theme.foreground))
                .child(if viewed { "Viewed" } else { "Mark viewed" })
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_viewed(ix, cx)))
                .into_any_element()
        };
        div()
            .id(("diff-file", ix))
            .flex()
            .items_center()
            .gap(px(8.0))
            .px_4()
            .py(px(8.0))
            .bg(header_bg())
            .border_b_1()
            .border_color(theme.border)
            .when(!full && !merge, |this| this.border_t_1())
            .when(merge && self.is_collapsed(ix), |this| this.border_b_0())
            .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
            .text_size(px(12.5))
            .text_color(theme.foreground)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.mode == Mode::Merge {
                    this.toggle_collapsed(ix, cx);
                } else {
                    this.go_file(ix, cx);
                }
            }))
            .child(div().w(px(10.0)).text_color(letter_color(file.letter)).child(file.letter.to_string()))
            .child(div().min_w_0().whitespace_normal().child(loomfox_core::visible::escaped(&file.path)))
            .child(plus_minus(file.added, file.removed, 12.5))
            .children(file.mode.as_ref().map(|mode| div().min_w_0().whitespace_normal().text_color(brand::apricot()).child(mode_label(mode))))
            .child(div().flex_1())
            .child(div().font_family(crate::tokens::fonts::SANS).text_size(px(12.0)).child(viewed_control))
    }

    /// One unified line: its numbers (two columns in Review changes, the new one in the tab),
    /// the mark and the text.
    #[allow(clippy::too_many_arguments)]
    fn line_row(&self, file: &ReviewFile, key: usize, line: &DiffLine, current: bool, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        // Both line numbers, except in the tab.
        let full = self.mode != Mode::Tab;
        let (bg, fg, mark) = match line.kind {
            LineKind::Added => (Some(added_bg()), added_fg(), "+"),
            LineKind::Removed => (Some(removed_bg()), removed_fg(), "-"),
            LineKind::Context => (None, theme.foreground, " "),
        };
        let mark_color = match line.kind {
            LineKind::Added => brand::success(),
            LineKind::Removed => minus_fg(),
            LineKind::Context => theme.foreground,
        };
        let number = |n: Option<u32>| div().w(px(40.0)).pr(px(10.0)).flex().justify_end().text_color(number_fg()).child(n.map(|n| n.to_string()).unwrap_or_default());
        let (path, at, old_side) = (file.path.clone(), line.new.or(line.old).unwrap_or(0), line.new.is_none());
        let commentable = self.dir.is_some();
        div()
            .id(("diff-line", key))
            .flex()
            // A line wraps, never clips: what a reviewer can't see would still land.
            .min_h(px(21.0))
            .items_start()
            .font_family(self.mono.clone())
            .text_size(px(12.5))
            .line_height(px(21.0))
            .when_some(bg, |this, bg| this.bg(bg))
            .when(current && self.mode == Mode::Tab, |this| this.border_l(px(3.0)).border_color(brand::fox_orange()))
            .child(
                div()
                    .id(("diff-gutter", key))
                    .flex_none()
                    .flex()
                    .when(commentable, |this| {
                        this.cursor_pointer().hover(|this| this.bg(rgb(0x1d1d20))).on_click(cx.listener(move |this, _, window, cx| {
                            this.start_comment(path.clone(), at, old_side, window, cx)
                        }))
                    })
                    .when(full, |this| this.child(number(line.old)).child(number(line.new)))
                    .when(!full, |this| this.child(number(line.new.or(line.old)))),
            )
            .child(div().flex_none().w(px(14.0)).text_color(mark_color).child(mark))
            .child(div().flex_1().min_w_0().whitespace_normal().text_color(fg).child(line.text.clone()))
    }

    /// A comment under its line, or the box to write one.
    fn comment_box(&self, comment: Option<&Comment>, line: u32, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(13.0))
            .child(crate::shell::molecules::foxes::fox_badge("You", None, 16.0))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child("You"))
            .child(div().text_color(theme.muted_foreground).child(format!("· line {line}")));
        let body = match comment {
            Some(comment) => {
                let at = comment.at.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(head.child(
                        div()
                            .id(SharedString::from(format!("diff-comment-remove-{at}")))
                            .ml_auto()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .cursor_pointer()
                            .hover(|this| this.text_color(theme.foreground))
                            .child("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_comment(at.clone(), cx))),
                    ))
                    .child(div().text_size(px(13.5)).text_color(theme.foreground).child(comment.text.clone()))
            },
            None => div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(head)
                .child(self.draft_input.clone())
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.0))
                        .child(Button::new("diff-comment-cancel", "Cancel").variant(ButtonVariant::Outline).rounded_full().on_click(cx.listener(
                            |this, _, _, cx| {
                                this.draft = None;
                                cx.notify();
                            },
                        )))
                        .child(
                            Button::new("diff-comment-add", "Add comment")
                                .rounded_full()
                                .on_click(cx.listener(|this, _, _, cx| this.add_comment(cx))),
                        ),
                ),
        };
        div()
            .py(px(10.0))
            .px(px(12.0))
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .font_family(crate::tokens::fonts::SANS)
                    .child(body),
            )
            .into_any_element()
    }

    /// File `ix`'s lines: hunk headers, lines, the current change marked, comments under their
    /// lines.
    fn file_body(&self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let file = &self.files[ix];
        let mut out: Vec<AnyElement> = Vec::new();
        if file.binary {
            out.push(div().px_4().py_2().text_sm().text_color(theme.muted_foreground).child("A binary file: no lines to show.").into_any_element());
            return out;
        }
        let current = self.locate_change(self.change).filter(|(file, _)| *file == ix).map(|(_, n)| file.changes[n]);
        let comments = self.notes.comments_on(&file.path);
        let total = self.change_count();
        if self.split && self.mode == Mode::Full {
            return self.split_body(ix, theme, cx);
        }
        for (h, hunk) in file.hunks.iter().enumerate() {
            let pad = if self.mode == Mode::Tab { 58.0 } else { 98.0 };
            out.push(
                div()
                    .h(px(21.0))
                    .flex()
                    .items_center()
                    .pl(px(pad))
                    .bg(rgb(0x13131c))
                    .font_family(self.mono.clone())
                    .text_size(px(12.5))
                    .text_color(brand::review())
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(hunk.header.clone())
                    .into_any_element(),
            );
            for (l, line) in hunk.lines.iter().enumerate() {
                let in_current = self.mode != Mode::Merge && current.is_some_and(|(ch, from, to)| ch == h && (from..=to).contains(&l));
                let key = ix * 1_000_000 + h * 10_000 + l;
                let mut row = self.line_row(file, key, line, in_current, theme, cx);
                if self.mode == Mode::Tab && current.is_some_and(|(ch, from, _)| ch == h && from == l) {
                    row = row.relative().child(
                        div()
                            .absolute()
                            .right(px(10.0))
                            .top(px(2.0))
                            .px(px(8.0))
                            .rounded_full()
                            .bg(brand::fox_orange())
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.background)
                            .font_family(crate::tokens::fonts::SANS)
                            .child(format!("change {} of {total}", self.change + 1)),
                    );
                }
                out.push(row.into_any_element());
                let (number, old_side) = (line.new.or(line.old).unwrap_or(0), line.new.is_none());
                for comment in comments.iter().filter(|c| c.line == number && c.old_side == old_side) {
                    out.push(self.comment_box(Some(comment), number, theme, cx));
                }
                if self.draft.as_ref().is_some_and(|(path, at, old)| *path == file.path && *at == number && *old == old_side) {
                    out.push(self.comment_box(None, number, theme, cx));
                }
            }
        }
        out
    }

    /// Split: the old side on the left, the new on the right, removed and added runs side by side.
    fn split_body(&self, ix: usize, theme: &Theme, _cx: &mut Context<Self>) -> Vec<AnyElement> {
        let file = &self.files[ix];
        let mono = self.mono.clone();
        let half = |line: Option<&DiffLine>| {
            let (bg, fg) = match line.map(|line| line.kind) {
                Some(LineKind::Added) => (Some(added_bg()), added_fg()),
                Some(LineKind::Removed) => (Some(removed_bg()), removed_fg()),
                _ => (None, theme.foreground),
            };
            div()
                .flex_1()
                .min_w_0()
                .flex()
                // Wraps, never clips (as in the unified view).
                .min_h(px(21.0))
                .items_start()
                .line_height(px(21.0))
                .when_some(bg, |this, bg| this.bg(bg))
                .child(
                    div()
                        .flex_none()
                        .w(px(40.0))
                        .pr(px(10.0))
                        .flex()
                        .justify_end()
                        .text_color(number_fg())
                        .child(line.and_then(|line| if line.kind == LineKind::Added { line.new } else { line.old.or(line.new) }).map(|n| n.to_string()).unwrap_or_default()),
                )
                .child(div().flex_1().min_w_0().whitespace_normal().text_color(fg).child(line.map(|line| line.text.clone()).unwrap_or_default()))
        };
        let mut out = Vec::new();
        for hunk in &file.hunks {
            out.push(
                div()
                    .h(px(21.0))
                    .flex()
                    .items_center()
                    .pl(px(54.0))
                    .bg(rgb(0x13131c))
                    .font_family(mono.clone())
                    .text_size(px(12.5))
                    .text_color(brand::review())
                    .whitespace_nowrap()
                    .child(hunk.header.clone())
                    .into_any_element(),
            );
            let lines = &hunk.lines;
            let mut i = 0;
            while i < lines.len() {
                if lines[i].kind == LineKind::Context {
                    out.push(
                        div()
                            .flex()
                            .font_family(mono.clone())
                            .text_size(px(12.5))
                            .whitespace_nowrap()
                            .child(half(Some(&lines[i])))
                            .child(half(Some(&lines[i])))
                            .into_any_element(),
                    );
                    i += 1;
                    continue;
                }
                let removed: Vec<&DiffLine> = lines[i..].iter().take_while(|line| line.kind == LineKind::Removed).collect();
                let after = i + removed.len();
                let added: Vec<&DiffLine> = lines[after..].iter().take_while(|line| line.kind == LineKind::Added).collect();
                for row in 0..removed.len().max(added.len()) {
                    out.push(
                        div()
                            .flex()
                            .font_family(mono.clone())
                            .text_size(px(12.5))
                            .whitespace_nowrap()
                            .child(half(removed.get(row).copied()))
                            .child(div().w(px(1.0)).bg(theme.border))
                            .child(half(added.get(row).copied()))
                            .into_any_element(),
                    );
                }
                i = after + added.len();
            }
        }
        out
    }

    fn folded(&self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let file = &self.files[ix];
        let lines: usize = file.hunks.iter().map(|hunk| hunk.lines.len()).sum();
        let changes = file.changes.len();
        div()
            .id(("diff-fold", ix))
            .h(px(24.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .pl(px(44.0))
            .bg(rgb(0x121214))
            .font_features(crate::tokens::fonts::numeric())
            .text_size(px(12.5))
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .child(format!("{changes} change{} · {lines} lines ·", if changes == 1 { "" } else { "s" }))
            .child(div().text_color(brand::apricot()).child("Expand"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.expanded.insert(ix);
                this.collapsed.remove(&ix);
                cx.notify();
            }))
            .into_any_element()
    }

    fn files_column(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        for (ix, file) in self.files.iter().enumerate() {
            let mut section = div().flex().flex_col().child(self.file_header(ix, file, theme, cx));
            match self.mode {
                Mode::Full => {
                    section = section.mx_5().mt_3().rounded(px(10.0)).border_1().border_color(theme.border).overflow_hidden();
                    if ix == self.file && !self.notes.is_viewed(file) {
                        section = section.child(div().flex().flex_col().pb_1().bg(theme.background).children(self.file_body(ix, theme, cx)));
                    }
                },
                Mode::Merge => {
                    section = section.rounded(px(10.0)).border_1().border_color(theme.border).overflow_hidden();
                    if self.is_collapsed(ix) {
                        section = section.child(self.folded(ix, theme, cx));
                    } else {
                        section = section.child(div().flex().flex_col().pb_1().bg(theme.background).children(self.file_body(ix, theme, cx)));
                    }
                },
                Mode::Tab => {
                    let lines: usize = file.hunks.iter().map(|hunk| hunk.lines.len()).sum();
                    if lines >= FOLD_LINES && ix != self.file && !self.expanded.contains(&ix) {
                        section = section.child(self.folded(ix, theme, cx));
                    } else {
                        section = section.children(self.file_body(ix, theme, cx));
                    }
                },
            }
            out.push(section.into_any_element());
        }
        out
    }

    /// The bottom of Review changes: how many comments, and what to do with the work.
    fn actions(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let merge = can_act(&self.state());
        let comments = self.comment_count();
        let who = self.who.clone();
        let request = who.as_ref().map(|who| format!("Request changes from {who}")).unwrap_or_else(|| "Request changes".into());
        div()
            .flex_none()
            .h(px(56.0))
            .px_5()
            .flex()
            .items_center()
            .gap(px(8.0))
            .border_t_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .child(div().flex_1().text_size(px(13.0)).text_color(theme.muted_foreground).child(match comments {
                0 => "No comments. Click a line number to comment on it.".to_string(),
                1 => "1 comment".to_string(),
                n => format!("{n} comments"),
            }))
            .when(who.is_some(), |this| {
                this.child(
                    Button::new("review-request", request)
                        .variant(ButtonVariant::Outline)
                        .rounded_full()
                        .disabled(comments == 0)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let text = this.notes.as_request();
                            cx.emit(DiffEvent::RequestChanges(text));
                        })),
                )
            })
            .child(
                Button::new("review-commit", "Commit")
                    .variant(ButtonVariant::Outline)
                    .rounded_full()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DiffEvent::Commit))),
            )
            .child(
                // The way in: a light pill, as the board's primary button.
                div()
                    .id("review-merge")
                    .h(px(32.0))
                    .px(px(14.0))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .bg(theme.foreground)
                    .text_color(theme.background)
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(merge, |this| this.cursor_pointer().hover(|this| this.bg(brand::done())))
                    .when(!merge, |this| this.opacity(0.4))
                    .child(format!("Merge into {}", self.base))
                    .on_click(cx.listener(|this, _, _, cx| {
                        // Never on a diff the last read couldn't confirm.
                        if can_act(&this.state()) {
                            cx.emit(DiffEvent::Merge);
                        }
                    })),
            )
    }
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("DiffView");
        let theme = cx.theme().clone();
        if self.mode == Mode::Merge {
            // A plain column the form scrolls: no bar, no focus of its own, so Enter, Tab and
            // Escape stay the form's.
            let base = if self.base.is_empty() { t!("diff.its_base").into_owned() } else { self.base.clone() };
            if self.files.is_empty() {
                return div().text_sm().text_color(theme.muted_foreground).child(t!("diff.no_changes", base = base).into_owned());
            }
            return div().flex().flex_col().gap_2().children(self.files_column(&theme, cx));
        }
        let bar = match self.mode {
            Mode::Tab => self.tab_bar(&theme, cx),
            Mode::Full | Mode::Merge => self.full_bar(&theme, cx),
        };
        let root = div()
            .track_focus(&self.focus)
            .key_context("DiffView")
            .on_key_down(cx.listener(Self::on_key))
            .debug_selector(|| "diff-view".into())
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .child(bar);
        let base = if self.base.is_empty() { t!("diff.its_base").into_owned() } else { self.base.clone() };
        let mut stale = None;
        match self.state() {
            DiffState::Changes => {},
            // The earlier diff stays, marked: what the read said, and that Merge waits.
            DiffState::Stale(error) => {
                stale = Some(
                    div()
                        .id("diff-stale")
                        .flex_none()
                        .px_5()
                        .py(px(8.0))
                        .border_b_1()
                        .border_color(theme.border)
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(stale_line(&base, &error)),
                );
            },
            // The shape of a diff until the real one lands: never a false "No changes".
            DiffState::Loading => {
                let bars: &[(f32, f32)] = &[(0.32, 12.0), (0.9, 10.0), (0.75, 10.0), (0.84, 10.0), (0.4, 12.0), (0.88, 10.0), (0.62, 10.0)];
                return root.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .px_5()
                        .py_4()
                        .flex()
                        .flex_col()
                        .gap(px(16.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(crate::shell::glyph_mark(Glyph::Working, 13.0, "diff-reading", &theme, cx))
                                .child(t!("diff.reading", base = base).into_owned()),
                        )
                        .child(crate::shell::atoms::waiting::placeholder("diff-reading", bars, 10.0, cx)),
                );
            },
            DiffState::Error(error) => {
                return root.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .px_5()
                        .text_sm()
                        .child(div().text_color(theme.foreground).child(t!("diff.read_failed", base = base).into_owned()))
                        .child(div().text_color(theme.muted_foreground).child(error)),
                );
            },
            DiffState::Empty => {
                return root.child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(t!("diff.no_changes", base = base).into_owned()),
                );
            },
        }
        let summary = (self.mode == Mode::Full).then(|| self.summary.clone()).flatten();
        let mut column: Vec<AnyElement> = Vec::new();
        if let Some(summary) = &summary {
            column.push(self.summary_card(summary, &theme, cx));
        }
        column.extend(self.files_column(&theme, cx));
        column.push(div().h(px(16.0)).into_any_element());
        root.when_some(stale, |this, line| this.child(line)).child(
            div()
                .id("diff-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .flex()
                .flex_col()
                .children(column),
        )
        .when(self.mode == Mode::Full, |this| this.child(self.actions(&theme, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::{DiffState, can_act, diff_state, file_name, stale_line};

    /// A git error that ends in a full stop doesn't make "use.." in the sentence around it.
    #[test]
    fn a_stale_reads_error_keeps_one_full_stop() {
        let line = stale_line("main", loomfox_core::git::NOT_A_REPO);
        assert!(!line.contains(".."), "{line}");
        assert!(line.starts_with("Couldn't read the changes against main again: This folder isn't a git repository Loomfox can use. "), "{line}");
        assert!(stale_line("main", "git failed").contains("again: git failed. This"));
    }

    #[test]
    fn no_changes_only_follows_a_finished_read() {
        // Still reading: loading, never "No changes".
        assert_eq!(diff_state(false, None, 0), DiffState::Loading);
        // A finished read that found nothing.
        assert_eq!(diff_state(true, None, 0), DiffState::Empty);
        // A failed read with nothing shown before: why, not "No changes".
        assert_eq!(diff_state(true, Some("not a git repository"), 0), DiffState::Error("not a git repository".into()));
        // Changes: shown, and kept shown while a re-read runs or after one fails.
        assert_eq!(diff_state(true, None, 3), DiffState::Changes);
        assert_eq!(diff_state(false, None, 3), DiffState::Changes);
    }

    #[test]
    fn a_failed_re_read_keeps_the_old_diff_marked_and_blocks_merge() {
        let stale = diff_state(true, Some("git failed"), 3);
        assert_eq!(stale, DiffState::Stale("git failed".into()));
        assert!(!can_act(&stale), "Merge and Viewed wait for a read that works");
        assert!(can_act(&diff_state(true, None, 3)));
        for state in [DiffState::Loading, DiffState::Empty, DiffState::Error("x".into())] {
            assert!(!can_act(&state));
        }
    }

    #[test]
    fn a_tab_is_named_by_its_file() {
        assert_eq!(file_name("src/booking/Form.tsx"), "Form.tsx");
        assert_eq!(file_name("README.md"), "README.md");
    }
}
