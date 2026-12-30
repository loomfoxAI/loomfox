//! The middle of the Code view: the selected row's tabs in panes, after Orca's tab groups.
//! Each pane has its own tab strip (‹ › when its tabs overflow, + for a new tab, ⋯ for the
//! pane); panes split right or down, from a tab's menu or by dragging a tab to a pane's edge,
//! and the seams between them drag. Dragging a tab onto a strip reorders it or moves it there.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Context, DragMoveEvent, Entity, FontWeight, Hsla, MouseButton, Pixels, Point, Render,
    ScrollHandle, Window, div, point, prelude::*, px, relative, rgba,
};

use crate::shell::{Shell, TabSet, status_icon, tab_mark};
use crate::shell::molecules::foxes;
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_LEFT, CHEVRON_RIGHT, COLUMNS_2, ELLIPSIS, IMAGE, MAIL, PLAY, PLUS, X, icon};
use crate::panes::{Axis, Edge, Layout, Node, PaneId};
use crate::tabs::{Mark, OpenTab, Tab};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::dialog::Dialog;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem, Submenu};
use crate::ui::input::TextInput;
use crate::ui::popover::{Align, Side};
use crate::ui::tooltip::Tooltip;

/// The tab strip's height.
pub(in crate::shell) const STRIP: f32 = 42.0;
/// Tab widths: a tab is as wide as its title, up to the most.
const TAB_MIN: f32 = 72.0;
const TAB_MAX: f32 = 200.0;
/// A pane narrower than this shows Run as its icon alone.
const NARROW_PANE: f32 = 480.0;

fn narrow(width: f32) -> bool {
    width < NARROW_PANE
}
/// Drop targets, as Orca's (blue-500).
const DROP_FILL: u32 = 0x3b82f633;
const DROP_LINE: u32 = 0x3b82f680;
const DROP_BAR: u32 = 0x3b82f6ff;

/// A tab being dragged.
#[derive(Clone)]
pub(in crate::shell) struct DraggedTab {
    path: PathBuf,
    pane: PaneId,
    ix: usize,
    title: String,
    mark: Mark,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app: &App = cx;
        let theme = crate::tokens::theme::ActiveTheme::theme(app).clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .max_w(px(240.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.accent)
            .text_xs()
            .text_color(theme.foreground)
            .shadow_md()
            .child(tab_mark(&self.mark, &theme))
            .child(div().min_w_0().truncate().child(self.title.clone()))
    }
}

/// A seam being dragged: the path to its split from the layout's root.
#[derive(Clone)]
struct DraggedSeam(Vec<u8>);

impl Render for DraggedSeam {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Where a dragged tab would land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::shell) enum Target {
    /// Into the strip of pane, before tab `ix` (its length for the end).
    Strip(PaneId, usize),
    /// Onto a pane, joining it or splitting it.
    Pane(PaneId, Edge),
}

pub(in crate::shell) struct RenameTab {
    pub open: bool,
    pub pane: PaneId,
    pub ix: usize,
    pub name: Entity<TextInput>,
}

/// A strip's scroll position and the tab it last scrolled to.
type StripScroll = (ScrollHandle, Option<usize>);

pub(in crate::shell) struct PanesUi {
    pub target: Option<Target>,
    /// The tab whose menu is open, and the pane whose ⋯ menu is.
    pub tab_menu: Option<(PaneId, usize)>,
    pub pane_menu: Option<PaneId>,
    pub rename: RenameTab,
    /// Each pane's strip scroll, and the tab last scrolled into view.
    scroll: RefCell<HashMap<(PathBuf, PaneId), StripScroll>>,
    /// Each pane's width as last drawn: a narrow pane's strip shows Run as its icon alone.
    widths: std::rc::Rc<RefCell<HashMap<PaneId, f32>>>,
    /// Rows whose layout was saved and is getting its tabs back.
    restoring: HashSet<PathBuf>,
    /// A layout changed and isn't saved yet (saved once a drag ends).
    pub dirty: HashSet<PathBuf>,
}

impl PanesUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            target: None,
            tab_menu: None,
            pane_menu: None,
            rename: RenameTab {
                open: false,
                pane: 0,
                ix: 0,
                name: cx.new(|cx| TextInput::new(cx).placeholder(t!("tabs.rename_placeholder"))),
            },
            scroll: RefCell::default(),
            widths: std::rc::Rc::default(),
            restoring: HashSet::new(),
            dirty: HashSet::new(),
        }
    }
}

/// The saved-layout key of a terminal tab: its session file. Every terminal tab you haven't
/// closed is kept by it, so an app that starts again shows it, or shows it waiting to resume
/// when its program went with the host (`Shell::restore_saved`).
pub(in crate::shell) const SESSION_KEY: &str = "session:";

/// What keeps a tab's place across a relaunch: its session (terminals) or its file.
pub(in crate::shell) fn tab_key(tab: &OpenTab, cx: &App) -> Option<String> {
    match &tab.tab {
        Tab::Terminal(view) => view.read(cx).session_path().map(|file| format!("{SESSION_KEY}{}", file.display())),
        Tab::Viewer(view) => Some(format!("file:{}", view.read(cx).path().display())),
        Tab::Markdown(view) => Some(format!("file:{}", view.read(cx).path().display())),
        _ => None,
    }
}

impl Shell {
    // Opening and closing.

    /// Adds `tab` to the row at `path`: where its saved layout had it while that row's tabs are
    /// being restored, else in the focused pane.
    pub(in crate::shell) fn push_tab(&mut self, path: &Path, tab: OpenTab, cx: &App) {
        let key = path.to_string_lossy().to_string();
        let saved = self.projects.state.layouts.get(&key).cloned();
        if !self.tab_sets.contains_key(path)
            && let Some(saved) = saved.as_ref().filter(|saved| !saved.is_trivial())
            && self.restoring_now
        {
            self.tab_sets.insert(path.to_path_buf(), Layout::restore(saved));
            self.panes.restoring.insert(path.to_path_buf());
        }
        let layout = self.tab_sets.entry(path.to_path_buf()).or_default();
        match saved.filter(|_| self.panes.restoring.contains(path)) {
            Some(saved) => {
                let tab_key = tab_key(&tab, cx);
                layout.place(&saved, tab_key.as_deref(), tab, |tab| self::tab_key(tab, cx));
            },
            None => layout.focused_mut().push(tab),
        }
    }

    /// Restoring is done: panes no tab came back to close.
    pub(in crate::shell) fn finish_restore(&mut self) {
        for path in std::mem::take(&mut self.panes.restoring) {
            if let Some(layout) = self.tab_sets.get_mut(&path) {
                layout.prune();
            }
        }
    }

    /// Writes the layouts that changed, unless a drag is still going.
    pub(in crate::shell) fn save_layouts(&mut self, cx: &App) {
        if self.panes.dirty.is_empty() || cx.has_active_drag() {
            return;
        }
        for path in std::mem::take(&mut self.panes.dirty) {
            let key = path.to_string_lossy().to_string();
            match self.tab_sets.get(&path).map(|layout| layout.save(|tab| tab_key(tab, cx))) {
                Some(saved) if !saved.is_trivial() => {
                    self.projects.state.layouts.insert(key, saved);
                },
                _ => {
                    self.projects.state.layouts.remove(&key);
                },
            }
        }
        self.projects.state.save();
    }

    fn changed_layout(&mut self) {
        if let Some(path) = self.selected.clone() {
            self.panes.dirty.insert(path);
        }
    }

    /// Ends what a closed tab ran.
    fn end_tab(tab: &OpenTab, cx: &mut App) {
        if let Some(view) = tab.terminal() {
            view.update(cx, |view, _| view.close());
        }
    }

    /// Closes tab `ix` of pane `pane` in the selected row; a pane left empty closes.
    pub(in crate::shell) fn close_tab_in(&mut self, pane: PaneId, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout_mut() else { return };
        let split = layout.is_split();
        if let Some(tab) = layout.take(pane, ix) {
            Self::end_tab(&tab, cx);
        }
        if split {
            self.changed_layout();
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Closes the tabs of pane `pane` that `which` picks (by index), keeping the others.
    fn close_tabs_where(
        &mut self,
        pane: PaneId,
        which: impl Fn(usize) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tabs) = self.layout().and_then(|layout| layout.pane(pane)).map(|pane| pane.tabs.len()) else {
            return;
        };
        // From the end, so the indices left to close stay right.
        for ix in (0..tabs).rev().filter(|ix| which(*ix)) {
            let Some(layout) = self.layout_mut() else { return };
            if let Some(tab) = layout.pane_mut(pane).and_then(|pane| pane.remove(ix)) {
                Self::end_tab(&tab, cx);
            }
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Closes pane `pane` and everything in it.
    pub(in crate::shell) fn close_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout_mut() else { return };
        for tab in layout.close_pane(pane) {
            Self::end_tab(&tab, cx);
        }
        self.changed_layout();
        self.focus_active(window, cx);
        cx.notify();
    }

    /// A new pane beside `pane` with a new terminal in it.
    pub(in crate::shell) fn split_pane(&mut self, pane: PaneId, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout_mut() else { return };
        if layout.split(pane, axis, true).is_none() {
            return;
        }
        self.changed_layout();
        self.new_tab(crate::shell::organisms::terminal_view::Launch::Shell, window, cx);
    }

    /// Moves tab `ix` of `from` to `to` (see [`Layout::move_tab`]).
    fn move_tab(&mut self, from: PaneId, ix: usize, to: PaneId, edge: Edge, index: Option<usize>, cx: &mut App) {
        let Some(layout) = self.layout_mut() else { return };
        if layout.move_tab(from, ix, to, edge, index) {
            self.changed_layout();
        }
        let _ = cx;
    }

    pub(in crate::shell) fn focus_pane(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        if let Some(layout) = self.layout_mut()
            && layout.focused != pane
            && layout.pane(pane).is_some()
        {
            layout.focused = pane;
            cx.notify();
        }
    }

    pub(in crate::shell) fn activate_in(&mut self, pane: PaneId, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(layout) = self.layout_mut()
            && let Some(tabs) = layout.pane_mut(pane)
            && ix < tabs.tabs.len()
        {
            tabs.active = ix;
            layout.focused = pane;
        }
        // Opening a tab whose session went with the host starts it again.
        if let Some(view) = self.active_tab().and_then(|tab| tab.terminal()).filter(|view| view.read(cx).is_waiting()).cloned() {
            self.resume_waiting(&view, cx);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    // Drawing.

    /// The selected row's panes.
    pub(in crate::shell) fn panes_view(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(layout) = self.layout() else {
            // No tabs yet: one empty pane, so + is where it always is.
            return self.pane_view(&Layout::new(), 0, theme, cx);
        };
        let root = layout.root.clone();
        self.node_view(layout, &root, Vec::new(), theme, cx)
    }

    fn node_view(
        &self,
        layout: &TabSet,
        node: &Node,
        at: Vec<u8>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Node::Split { axis, ratio, first, second } = node else {
            let Node::Leaf(id) = node else { unreachable!() };
            return self.pane_view(layout, *id, theme, cx);
        };
        let (axis, ratio) = (*axis, *ratio);
        let row = axis == Axis::Row;
        let child = |node: &Node, step: u8, share: f32, cx: &mut Context<Self>| {
            let mut path = at.clone();
            path.push(step);
            div()
                .flex_grow(1.0)
                .flex_shrink(1.0)
                .flex_basis(relative(share))
                .min_w_0()
                .min_h_0()
                .flex()
                .child(self.node_view(layout, node, path, theme, cx))
        };
        let first = child(first, 0, ratio, cx);
        let second = child(second, 1, 1.0 - ratio, cx);
        let seam_path = at.clone();
        let drag_path = at.clone();
        // A 1px line, grabbed 7px into the pane after it (as Orca's thin seams).
        let seam = div()
            .flex_none()
            .relative()
            .bg(theme.border)
            .when(row, |this| this.w(px(1.0)).h_full())
            .when(!row, |this| this.h(px(1.0)).w_full())
            .on_children_prepainted({
                let name = format!("seam-{}", at.iter().map(|step| step.to_string()).collect::<String>());
                move |bounds, _, _| {
                    if let Some(bounds) = bounds.first() {
                        crate::probe::record(name.clone(), *bounds);
                    }
                }
            })
            .child(
                div()
                    .id(("seam", seam_hash(&at)))
                    .absolute()
                    .when(row, |this| this.top_0().bottom_0().left(px(-1.0)).w(px(8.0)).cursor_col_resize())
                    .when(!row, |this| this.left_0().right_0().top(px(-7.0)).h(px(8.0)).cursor_row_resize())
                    .hover(|style| style.bg(Hsla::from(rgba(DROP_LINE))))
                    .on_drag(DraggedSeam(seam_path), |seam, _, _, cx| cx.new(|_| seam.clone())),
            );
        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .when(row, |this| this.flex_row())
            .when(!row, |this| this.flex_col())
            .on_drag_move::<DraggedSeam>(cx.listener(move |this, event: &DragMoveEvent<DraggedSeam>, _, cx| {
                if event.drag(cx).0 != drag_path {
                    return;
                }
                let (bounds, at) = (event.bounds, event.event.position);
                let ratio = if row {
                    (at.x - bounds.left()) / bounds.size.width
                } else {
                    (at.y - bounds.top()) / bounds.size.height
                };
                if let Some(layout) = this.layout_mut() {
                    layout.set_ratio(&drag_path, ratio);
                }
                this.changed_layout();
                cx.notify();
            }))
            .child(first)
            .child(seam)
            .child(second)
            .into_any_element()
    }

    fn pane_view(&self, layout: &TabSet, id: PaneId, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let split = layout.is_split();
        let focused = layout.focused == id;
        let Some(tabs) = layout.pane(id) else { return div().into_any_element() };
        let path = self.selected.clone().unwrap_or_default();
        let handle = self.strip_scroll(&path, id, tabs.active);
        let target = self.panes.target.filter(|_| cx.has_active_drag());
        // A file tab's path bar starts at the project's folder and carries its git letter.
        let mut fresh = false;
        match tabs.active_tab().map(|tab| &tab.tab) {
            Some(Tab::Viewer(viewer)) => {
                let base = self.selected_row().and_then(|row| self.project_of(row)).map(|project| project.path.clone());
                let letter = tabs.active_tab().and_then(|tab| self.file_letter(tab, cx));
                fresh = viewer.update(cx, |viewer, _| viewer.set_context(base, letter));
            },
            // Its look and whether its page shows were handed over earlier in this draw.
            Some(Tab::Browser(browser)) => fresh = browser.read(cx).stale(),
            // The design canvas let show again (back in front, a menu closed) is placed again by
            // its paint, so the Design tab is drawn afresh.
            Some(Tab::Design(_)) => fresh = self.ds.canvas.read(cx).stale(),
            _ => {},
        }
        let body = match tabs.active_tab() {
            Some(tab) => div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .flex_col()
                .children(self.terminal_header(id, tabs.active, tab, split, theme, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .flex()
                        .debug_selector(move || format!("tab-body-{id}"))
                        .child(tab_body(tab, fresh)),
                )
                .into_any_element(),
            None => div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.background)
                .text_color(theme.muted_foreground)
                .child(t!("tabs.no_tabs"))
                .into_any_element(),
        };
        let overlay = match target {
            Some(Target::Pane(pane, edge)) if pane == id => Some(drop_overlay(edge)),
            _ => None,
        };
        let strip_handle = handle.clone();
        let pane = div()
            .id(("pane", id as usize))
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .when(split && !focused, |this| this.opacity(0.95))
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| this.focus_pane(id, cx)))
            .on_drag_move::<DraggedTab>(cx.listener(move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                let (bounds, at) = (event.bounds, event.event.position);
                if !bounds.contains(&at) {
                    // Left this pane for somewhere that takes no drop.
                    let here = match this.panes.target {
                        Some(Target::Strip(pane, _) | Target::Pane(pane, _)) => pane == id,
                        None => false,
                    };
                    if here {
                        this.panes.target = None;
                        cx.notify();
                    }
                    return;
                }
                let target = drop_target(id, bounds, at, &strip_handle);
                if this.panes.target != Some(target) {
                    this.panes.target = Some(target);
                    cx.notify();
                }
            }))
            .child(self.strip(id, tabs, focused, split, &handle, target, theme, cx))
            .child(body)
            .children(overlay)
            // Over everything while a tab is dragged, so the drop lands here and not in the
            // terminal underneath.
            .when(cx.has_active_drag(), |this| {
                this.child(div().id(("pane-drop", id as usize)).absolute().inset_0().on_drop::<DraggedTab>(
                    cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                        let target = this.panes.target.take();
                        if this.selected.as_ref() != Some(&dragged.path) {
                            return;
                        }
                        match target {
                            Some(Target::Strip(to, index)) => {
                                this.move_tab(dragged.pane, dragged.ix, to, Edge::Center, Some(index), cx)
                            },
                            Some(Target::Pane(to, edge)) => this.move_tab(dragged.pane, dragged.ix, to, edge, None, cx),
                            None => {},
                        }
                        this.focus_active(window, cx);
                        cx.notify();
                    }),
                ))
            });
        let widths = self.panes.widths.clone();
        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .on_children_prepainted(move |bounds, window, _| {
                if let Some(bounds) = bounds.first() {
                    crate::probe::record(format!("pane-{id}"), *bounds);
                    let width = f32::from(bounds.size.width);
                    let before = widths.borrow_mut().insert(id, width);
                    // Drawn again once at the new width, so the strip fits it.
                    if before.is_none_or(|before| narrow(before) != narrow(width)) {
                        window.refresh();
                    }
                }
            })
            .child(pane)
            .into_any_element()
    }

    /// Pane `id`'s strip scroll, keeping its active tab in view when that changes.
    fn strip_scroll(&self, path: &Path, id: PaneId, active: usize) -> ScrollHandle {
        let mut map = self.panes.scroll.borrow_mut();
        let (handle, shown) = map.entry((path.to_path_buf(), id)).or_insert_with(|| (ScrollHandle::new(), None));
        if *shown != Some(active) {
            handle.scroll_to_item(active);
            *shown = Some(active);
        }
        handle.clone()
    }

    #[allow(clippy::too_many_arguments)]
    fn strip(
        &self,
        id: PaneId,
        pane: &crate::panes::Pane<OpenTab>,
        focused: bool,
        split: bool,
        handle: &ScrollHandle,
        target: Option<Target>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = self.selected.clone().unwrap_or_default();
        let count = pane.tabs.len();
        // The active tab is never wider than the strip shows, so its mail count and close stay in
        // view: its title gives way.
        let room = f32::from(handle.bounds().size.width);
        let tabs: Vec<AnyElement> = (0..count)
            .map(|ix| self.tab_view(&path, id, pane, ix, focused, split, target, room, theme, cx))
            .collect();
        let overflow = f32::from(handle.max_offset().x) > 1.0;
        let offset = f32::from(handle.offset().x);
        let max = f32::from(handle.max_offset().x);
        let arrow = |left: bool, cx: &mut Context<Self>| {
            let handle = handle.clone();
            let enabled = if left { offset < -1.0 } else { -offset < max - 2.0 };
            Tooltip::new(
                ("strip-arrow", (id as usize) * 2 + usize::from(left)),
                if left { t!("tabs.scroll_left") } else { t!("tabs.scroll_right") },
            )
            .trigger(
                div()
                    .on_children_prepainted(move |bounds, _, _| {
                        if let Some(bounds) = bounds.first() {
                            let name = if left { "strip-left" } else { "strip-right" };
                            crate::probe::record(format!("{name}-{id}"), *bounds);
                        }
                    })
                    .child(
                        div()
                            .id(("strip-arrow-button", (id as usize) * 2 + usize::from(left)))
                            .flex_none()
                            .w(px(20.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .when(enabled, |this| this.cursor_pointer().hover(|style| style.bg(brand::panel_raised())))
                            .when(!enabled, |this| this.opacity(0.4))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let width = f32::from(handle.bounds().size.width);
                                let step = (0.75 * width).max(120.0);
                                let now = handle.offset();
                                let max = f32::from(handle.max_offset().x);
                                let x = if left { f32::from(now.x) + step } else { f32::from(now.x) - step };
                                handle.set_offset(point(px(x.clamp(-max, 0.0)), now.y));
                                cx.notify();
                            }))
                            .child(
                                icon(if left { CHEVRON_LEFT } else { CHEVRON_RIGHT })
                                    .size(px(14.0))
                                    .text_color(theme.muted_foreground),
                            ),
                    ),
            )
            .into_any_element()
        };
        let end_bar = matches!(target, Some(Target::Strip(pane, at)) if pane == id && at == count && count > 0);
        div()
            .flex_none()
            .h(px(STRIP))
            .flex()
            .items_center()
            .bg(brand::panel())
            .border_b_1()
            .border_color(theme.border)
            .when(overflow, |this| this.child(arrow(true, cx)))
            .child(
                div()
                    .id(("strip", id as usize))
                    .flex_shrink(1.0)
                    .min_w_0()
                    .h_full()
                    .flex()
                    .overflow_x_scroll()
                    .track_scroll(handle)
                    .children(tabs)
                    .when(end_bar, |this| {
                        this.child(div().flex_none().w(px(2.0)).h_full().bg(Hsla::from(rgba(DROP_BAR))))
                    }),
            )
            .when(overflow, |this| this.child(arrow(false, cx)))
            .child(self.new_tab_button(focused, theme, cx))
            .child(div().flex_1())
            .child(self.commands_button(id, self.panes.widths.borrow().get(&id).is_some_and(|width| narrow(*width)), theme, cx))
            .child(self.pane_menu(id, split, theme, cx))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn tab_view(
        &self,
        path: &Path,
        id: PaneId,
        pane: &crate::panes::Pane<OpenTab>,
        ix: usize,
        focused: bool,
        split: bool,
        target: Option<Target>,
        room: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = &pane.tabs[ix];
        let selected = ix == pane.active;
        let (title, status, mark) = (self.tab_bar_title(view, path, cx), view.status(cx), view.mark(cx));
        let face = view.terminal().zip(self.current_company()).map(|(terminal, company)| {
            self.terminal_face(company, view.fox.as_deref(), terminal.read(cx), loomfox_core::time::now_secs())
        });
        let waiting = view.terminal().map_or(0, |terminal| terminal.read(cx).waiting_mail());
        let bar = matches!(target, Some(Target::Strip(pane, at)) if pane == id && at == ix);
        let dragged = DraggedTab { path: path.to_path_buf(), pane: id, ix, title: title.clone(), mark: mark.clone() };
        let card = TabCard::new(view, &title, self, cx);
        // Each part of the tab (status, icon, title, close) is probed, `ptab-{pane}-{ix}-{part}`,
        // and as `tab-{ix}-{part}` in the focused pane.
        let tab = div()
            .on_children_prepainted(move |bounds, _, _| {
                crate::probe::record_all(&format!("ptab-{id}-{ix}-"), &bounds);
                if focused {
                    crate::probe::record_all(&format!("tab-{ix}-"), &bounds);
                }
            })
            .id(("session-tab", (id as usize) << 16 | ix))
            .relative()
            .flex_none()
            .min_w(px(TAB_MIN))
            .max_w(px(if selected && room >= TAB_MIN { room.min(TAB_MAX) } else { TAB_MAX }))
            // Fixed, not full: inside a menu's trigger the tab has no full height to fill.
            .h(px(STRIP - 2.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .pl(px(10.0))
            .pr(px(6.0))
            .border_r_1()
            .border_color(gpui::rgb(0x232326))
            .text_size(px(13.0))
            .cursor_pointer()
            // The selected tab: the terminal's black, underlined in fox orange.
            .when(selected, |this| {
                this.bg(theme.background).when(focused || !split, |this| {
                    this.child(div().absolute().left_0().right_0().bottom(px(-2.0)).h(px(2.0)).bg(brand::fox_orange()))
                })
            })
            .when(!selected, |this| {
                this.text_color(theme.muted_foreground).hover(|style| style.bg(brand::panel_raised()))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.activate_in(id, ix, window, cx)))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_tab_in(id, ix, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    this.panes.tab_menu = Some((id, ix));
                    cx.notify();
                }),
            )
            .on_drag(dragged, |tab, _, _, cx| cx.new(|_| tab.clone()))
            .tooltip(move |_, cx| cx.new(|_| card.clone()).into())
            // A session's tab shows its own state's shape, as its sidebar row does.
            .when_some(status, |this, status| match &face {
                Some((glyph, _)) => this.child(crate::shell::glyph_mark(*glyph, 12.0, format!("tab-{id}-{ix}"), theme, cx)),
                None => this.child(status_icon(status, format!("tab-{id}-{ix}"), cx)),
            })
            .child(tab_mark(&mark, theme))
            // Room for the mail count drawn over the title's end, so the name isn't hidden.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(waiting > 0, |this| this.pr(px(match waiting {
                        0..=9 => 32.0,
                        10..=99 => 38.0,
                        _ => 44.0,
                    })))
                    .child(title),
            )
            .child(
                div()
                    .id(("close-tab", (id as usize) << 16 | ix))
                    .flex_none()
                    .size(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .hover(|style| style.bg(theme.accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_tab_in(id, ix, window, cx);
                    }))
                    .child(icon(X).size(px(12.0)).text_color(theme.muted_foreground)),
            )
            .when(bar, |this| {
                this.child(div().absolute().top_0().bottom_0().left_0().w(px(2.0)).bg(Hsla::from(rgba(DROP_BAR))))
            })
            // Last, and placed over the title's end, so the parts before it keep their probes.
            .when(waiting > 0, |this| {
                this.child(
                    div()
                        .absolute()
                        .right(px(26.0))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_1()
                        .bg(if selected { theme.background } else { brand::panel() })
                        .text_size(px(10.0))
                        .text_color(brand::fox_orange())
                        .child(icon(MAIL).size(px(11.0)).text_color(brand::fox_orange()))
                        .child(waiting.to_string())
                        .on_children_prepainted(move |bounds, _, _| {
                            if let Some(first) = bounds.first() {
                                crate::probe::record(format!("ptab-{id}-{ix}-mail"), *first);
                            }
                        }),
                )
            });
        let probed = div().flex_none().h_full().child(tab);
        if self.panes.tab_menu == Some((id, ix)) {
            return self.tab_menu(id, ix, view, pane.tabs.len(), split, probed.into_any_element(), cx);
        }
        probed.into_any_element()
    }

    /// A tab's menu (right-click), after Orca's tab context menus.
    #[allow(clippy::too_many_arguments)]
    fn tab_menu(
        &self,
        id: PaneId,
        ix: usize,
        tab: &OpenTab,
        count: usize,
        split: bool,
        trigger: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let close_menu = |this: &mut Shell| this.panes.tab_menu = None;
        let alone = count < 2;
        let mut to_split = Submenu::new(t!("tabs.move_to_split")).width(px(160.0));
        for (label, edge) in [("tabs.edge_right", Edge::Right), ("tabs.edge_left", Edge::Left), ("tabs.edge_down", Edge::Bottom), ("tabs.edge_up", Edge::Top)] {
            to_split = to_split.item(MenuItem::new(t!(label)).disabled(alone).on_select(cx.listener(
                move |this, _, window, cx| {
                    close_menu(this);
                    this.move_tab(id, ix, id, edge, None, cx);
                    this.focus_active(window, cx);
                    cx.notify();
                },
            )));
        }
        let other = self.layout().and_then(|layout| layout.next_pane(id));
        let file = match &tab.tab {
            Tab::Viewer(view) => Some(view.read(cx).path().to_path_buf()),
            Tab::Markdown(view) => Some(view.read(cx).path().to_path_buf()),
            _ => None,
        };
        let mut menu = DropdownMenu::new(("tab-menu", (id as usize) << 16 | ix), true)
            .side(Side::Bottom)
            .align(Align::Start)
            .width(px(208.0))
            .trigger(trigger)
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                if !*open {
                    this.panes.tab_menu = None;
                    cx.notify();
                }
            }))
            .submenu(to_split);
        if tab.terminal().is_some() {
            menu = menu
                .item(MenuItem::new(t!("tabs.split_terminal_right")).on_select(cx.listener(move |this, _, window, cx| {
                    close_menu(this);
                    this.split_pane(id, Axis::Row, window, cx);
                })))
                .item(MenuItem::new(t!("tabs.split_terminal_down")).on_select(cx.listener(move |this, _, window, cx| {
                    close_menu(this);
                    this.split_pane(id, Axis::Column, window, cx);
                })));
        }
        menu = menu.item(MenuItem::new(t!("tabs.move_other_pane")).disabled(other.is_none()).on_select(cx.listener(
            move |this, _, window, cx| {
                close_menu(this);
                if let Some(other) = other {
                    this.move_tab(id, ix, other, Edge::Center, None, cx);
                }
                this.focus_active(window, cx);
                cx.notify();
            },
        )));
        menu = menu
            .separator()
            .item(MenuItem::new(t!("tabs.close")).on_select(cx.listener(move |this, _, window, cx| {
                close_menu(this);
                this.close_tab_in(id, ix, window, cx);
            })))
            .item(MenuItem::new(t!("tabs.close_others")).disabled(alone).on_select(cx.listener(move |this, _, window, cx| {
                close_menu(this);
                this.close_tabs_where(id, |other| other != ix, window, cx);
            })))
            .item(MenuItem::new(t!("tabs.close_right")).disabled(ix + 1 >= count).on_select(cx.listener(
                move |this, _, window, cx| {
                    close_menu(this);
                    this.close_tabs_where(id, |other| other > ix, window, cx);
                },
            )));
        menu = self.branch_menu_items(menu, cx);
        if split {
            menu = menu.separator().item(MenuItem::new(t!("tabs.close_split")).destructive(true).icon_svg(X).on_select(
                cx.listener(move |this, _, window, cx| {
                    close_menu(this);
                    this.close_pane(id, window, cx);
                }),
            ));
        }
        menu =
            menu.separator().item(MenuItem::new(t!("tabs.change_title")).on_select(cx.listener(move |this, _, window, cx| {
                close_menu(this);
                this.open_rename_tab(id, ix, window, cx);
            })));
        if let Some(file) = file {
            let copy = file.clone();
            menu = menu
                .separator()
                .item(MenuItem::new(t!("files.copy_path")).on_select(cx.listener(move |this, _, _, cx| {
                    close_menu(this);
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.to_string_lossy().to_string()));
                    cx.notify();
                })))
                .item(MenuItem::new(t!("files.reveal_in_finder")).on_select(cx.listener(move |this, _, _, cx| {
                    close_menu(this);
                    crate::shell::organisms::projects::reveal(&file);
                    cx.notify();
                })));
        }
        menu.into_any_element()
    }

    /// The pane's ⋯: split it, or close it when there are others.
    fn pane_menu(&self, id: PaneId, split: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.panes.pane_menu == Some(id);
        let trigger = div()
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(bounds) = bounds.first() {
                    crate::probe::record(format!("pane-menu-{id}"), *bounds);
                }
            })
            .px_1()
            .child(
                Tooltip::new(("pane-menu-tip", id as usize), t!("tabs.pane_actions")).trigger(
                    div()
                        .id(("pane-menu-button", id as usize))
                        .size(px(24.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(brand::panel_raised()))
                        .child(icon(ELLIPSIS).size(px(16.0)).text_color(theme.muted_foreground)),
                ),
            );
        let close_menu = |this: &mut Shell| this.panes.pane_menu = None;
        let mut menu = DropdownMenu::new(("pane-menu", id as usize), open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(200.0))
            .trigger(trigger)
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.panes.pane_menu = open.then_some(id);
                cx.notify();
            }))
            .item(MenuItem::new(t!("tabs.split_right")).on_select(cx.listener(move |this, _, window, cx| {
                close_menu(this);
                this.split_pane(id, Axis::Row, window, cx);
            })))
            .item(MenuItem::new(t!("tabs.split_down")).on_select(cx.listener(move |this, _, window, cx| {
                close_menu(this);
                this.split_pane(id, Axis::Column, window, cx);
            })));
        // The project's quick commands, as Orca's pane menu lists them.
        let commands = self.quick_commands();
        if !commands.is_empty() {
            menu = menu.separator().label(t!("tabs.quick_commands"));
            for command in commands {
                let label = command.label.clone();
                menu = menu.item(MenuItem::new(label).icon_svg(PLAY).on_select(cx.listener(
                    move |this, _, window, cx| {
                        close_menu(this);
                        this.run_quick(id, command.clone(), window, cx);
                    },
                )));
            }
        }
        menu = self.branch_menu_items(menu, cx);
        if split {
            menu = menu.separator().item(MenuItem::new(t!("tabs.close_split")).destructive(true).icon_svg(X).on_select(
                cx.listener(move |this, _, window, cx| {
                    close_menu(this);
                    this.close_pane(id, window, cx);
                }),
            ));
        }
        menu.into_any_element()
    }

    // Rename.

    fn open_rename_tab(&mut self, pane: PaneId, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self.layout().and_then(|layout| layout.pane(pane)?.tabs.get(ix)).map(|tab| tab.title(cx))
        else {
            return;
        };
        self.panes.rename.open = true;
        self.panes.rename.pane = pane;
        self.panes.rename.ix = ix;
        self.panes.rename.name.update(cx, |input, cx| input.set_text(&title, window, cx));
        let handle = gpui::Focusable::focus_handle(self.panes.rename.name.read(cx), cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn confirm_rename_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.panes.rename.name.read(cx).text().trim().to_string();
        let (pane, ix) = (self.panes.rename.pane, self.panes.rename.ix);
        if let Some(tab) = self.layout_mut().and_then(|layout| layout.pane_mut(pane)?.tabs.get_mut(ix)) {
            // An empty name goes back to the program's own title.
            tab.name = (!name.is_empty()).then_some(name);
        }
        self.panes.rename.open = false;
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(in crate::shell) fn rename_tab_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.panes.rename;
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("rename-tab-footer-", &bounds))
            .child(Button::new("rename-tab-cancel", t!("common.cancel")).variant(ButtonVariant::Outline).on_click(cx.listener(
                |this, _, _, cx| {
                    this.panes.rename.open = false;
                    cx.notify();
                },
            )))
            .child(
                Button::new("rename-tab-save", t!("common.save"))
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_rename_tab(window, cx))),
            );
        Dialog::new("rename-tab", form.open)
            .width(px(380.0))
            .title(t!("tabs.change_title"))
            .description(t!("tabs.title_help"))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.panes.rename.open = false;
                    cx.notify();
                }
            }))
            .child(form.name.clone())
            .footer(footer)
            .into_any_element()
    }
}

impl Shell {
    /// Over a terminal, when its pane is split or images were dropped on it (as Orca's pane
    /// title bar): the recent images as chips, which open in a tab, then new tab, split right
    /// and close.
    fn terminal_header(
        &self,
        id: PaneId,
        ix: usize,
        tab: &OpenTab,
        split: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let view = tab.terminal()?;
        let images = view.read(cx).recent_images().to_vec();
        let notice = view.read(cx).drop_notice().map(str::to_string);
        if !split && images.is_empty() && notice.is_none() {
            return None;
        }
        let button = |name: &'static str, glyph: &'static [u8]| {
            div()
                .id((name, id as usize))
                .size(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .cursor_pointer()
                .hover(|style| style.bg(brand::panel_raised()))
                .child(icon(glyph).size(px(13.0)).text_color(theme.muted_foreground))
        };
        let tip = |name: &'static str, text: std::borrow::Cow<'static, str>| Tooltip::new((name, id as usize), text);
        let chips = images.into_iter().enumerate().map(|(n, path)| {
            // Escaped, so a bidi or zero-width character in a name can't disguise it.
            let name = crate::commands::shown(&path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default());
            let full = crate::commands::shown(&crate::shell::display_path(&path));
            let chip = div()
                .id(("image-chip", (id as usize) << 8 | n))
                .flex_none()
                .max_w(px(128.0))
                .h(px(18.0))
                .px_1p5()
                .flex()
                .items_center()
                .gap_1()
                .rounded(px(4.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .cursor_pointer()
                .text_xs()
                .text_color(theme.muted_foreground)
                .hover(|style| style.bg(brand::panel_raised()))
                .child(icon(IMAGE).size(px(11.0)).flex_none().text_color(theme.muted_foreground))
                .child(div().truncate().child(name))
                .on_click(cx.listener(move |this, _, window, cx| this.open_file(path.clone(), window, cx)));
            Tooltip::new(("image-chip-tip", (id as usize) << 8 | n), full).trigger(chip)
        });
        let close_tip = if split { t!("tabs.close_pane") } else { t!("tabs.close_tab") };
        Some(
            div()
                .flex_none()
                .h(px(24.0))
                .px_2()
                .flex()
                .items_center()
                .gap_1()
                .bg(brand::panel())
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .overflow_hidden()
                        .on_children_prepainted(move |bounds, _, _| {
                            crate::probe::record_all(&format!("image-chip-{id}-"), &bounds)
                        })
                        .children(chips)
                        .when_some(notice, |this, notice| {
                            this.child(div().min_w_0().truncate().text_xs().text_color(theme.destructive).child(notice))
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .on_children_prepainted(move |bounds, _, _| {
                            crate::probe::record_all(&format!("pane-header-{id}-"), &bounds)
                        })
                        .child(tip("hdr-new-tip", t!("tabs.new_terminal_tab")).trigger(button("hdr-new", PLUS).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.focus_pane(id, cx);
                                this.new_tab(crate::shell::organisms::terminal_view::Launch::Shell, window, cx);
                            }),
                        )))
                        .child(tip("hdr-split-tip", t!("tabs.split_terminal_right_tip")).trigger(
                            button("hdr-split", COLUMNS_2).on_click(
                                cx.listener(move |this, _, window, cx| this.split_pane(id, Axis::Row, window, cx)),
                            ),
                        ))
                        .child(tip("hdr-close-tip", close_tip).trigger(button("hdr-close", X).on_click(cx.listener(
                            move |this, _, window, cx| {
                                if split {
                                    this.close_pane(id, window, cx)
                                } else {
                                    this.close_tab_in(id, ix, window, cx)
                                }
                            },
                        )))),
                )
                .into_any_element(),
        )
    }

    /// A file tab's git status letter and its colour (Orca's dark theme): `M` amber, `A` and
    /// `U` green, `D` red, `R` and `C` teal.
    fn file_letter(&self, tab: &OpenTab, cx: &App) -> Option<(&'static str, Hsla)> {
        let path = match &tab.tab {
            Tab::Viewer(view) => view.read(cx).path().to_path_buf(),
            Tab::Markdown(view) => view.read(cx).path().to_path_buf(),
            _ => return None,
        };
        let (letter, color) = match self.file_status.get(&path)? {
            'M' => ("M", 0xe2c08d),
            'A' => ("A", 0x81b88b),
            'D' => ("D", 0xc74e39),
            'R' => ("R", 0x73c991),
            'C' => ("C", 0x73c991),
            'U' => ("U", 0x73c991),
            _ => return None,
        };
        Some((letter, Hsla::from(gpui::rgb(color))))
    }
}

/// A tab's content. Every kind is cached: output in one pane, or anything else redrawing the
/// window, doesn't draw the other tabs again. Each is drawn again when it notifies, a view it
/// holds notifies (a terminal's screen, a text box, a Mobile tab's new frame), its pane moves or
/// changes size (a Browser tab's native page is placed again then), or the window is refreshed
/// (focus, zoom, language). `fresh`: what it shows changed just now, mid-draw, where a notify
/// comes too late for this frame, so it is drawn afresh.
fn tab_body(tab: &OpenTab, fresh: bool) -> AnyElement {
    if fresh {
        return tab.view().into_any_element();
    }
    tab.view().cached(gpui::StyleRefinement::default().size_full()).into_any_element()
}

/// Where a tab dragged to `at` over pane `id` (drawn in `bounds`) would land: the strip
/// reorders (before the tab whose middle is past the pointer), the rest per [`Edge::at`].
fn drop_target(id: PaneId, bounds: gpui::Bounds<Pixels>, at: Point<Pixels>, strip: &ScrollHandle) -> Target {
    let x = (at.x - bounds.left()) / bounds.size.width;
    let in_strip = at.y < bounds.top() + px(STRIP);
    let body = bounds.size.height - px(STRIP);
    let body_y = (!in_strip && body > px(0.0)).then(|| (at.y - bounds.top() - px(STRIP)) / body);
    match Edge::at(x, body_y) {
        Some(edge) => Target::Pane(id, edge),
        None => {
            let mut index = 0;
            while let Some(tab) = strip.bounds_for_item(index) {
                if at.x < tab.center().x {
                    break;
                }
                index += 1;
            }
            Target::Strip(id, index)
        },
    }
}

/// The blue drop zone over a pane: all of it to join, its half on that side to split.
fn drop_overlay(edge: Edge) -> AnyElement {
    let zone = div()
        .absolute()
        .rounded(px(4.0))
        .border_2()
        .border_color(Hsla::from(rgba(DROP_LINE)))
        .bg(Hsla::from(rgba(DROP_FILL)));
    let zone = match edge {
        Edge::Center => zone.top(px(STRIP)).bottom_0().left_0().right_0(),
        Edge::Left => zone.top_0().bottom_0().left_0().w(relative(0.5)),
        Edge::Right => zone.top_0().bottom_0().right_0().w(relative(0.5)),
        Edge::Top => zone.top(px(STRIP)).left_0().right_0().h(relative(0.5)),
        Edge::Bottom => zone.bottom_0().left_0().right_0().h(relative(0.5)),
    };
    zone.when(edge != Edge::Center, |this| {
        this.child(
            div()
                .absolute()
                .bottom_2()
                .left_2()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(2.0))
                .bg(Hsla::from(rgba(DROP_BAR)))
                .text_size(px(11.0))
                .text_color(gpui::white())
                .child(t!("tabs.new_split")),
        )
    })
    .into_any_element()
}

/// A stable small number for a seam's element id.
fn seam_hash(path: &[u8]) -> usize {
    path.iter().fold(1usize, |hash, step| hash * 2 + usize::from(*step))
}

/// A tab's hover card: its title in full, what it is, and where it runs.
#[derive(Clone)]
struct TabCard {
    title: String,
    detail: Option<String>,
    program: String,
}

impl TabCard {
    fn new(tab: &OpenTab, title: &str, shell: &Shell, cx: &App) -> Self {
        let who = tab.fox.as_ref().map(|fox| {
            let profile = shell.current_company().and_then(|company| company.profile(fox));
            foxes::display(profile, fox)
        });
        let (program, detail) = match &tab.tab {
            Tab::Terminal(view) => {
                let view = view.read(cx);
                let program = match view.launch() {
                    crate::shell::organisms::terminal_view::Launch::Shell => t!("tabs.kind_shell").to_string(),
                    crate::shell::organisms::terminal_view::Launch::Agent(agent) => agent.name.clone(),
                };
                let status = view.status().label();
                let mut detail = view.status_detail().map(str::to_string).unwrap_or_else(|| status.to_string());
                if let Some(waiting) = waiting_words(view.waiting_mail()) {
                    detail = format!("{detail} · {waiting}");
                }
                (program, Some(detail))
            },
            Tab::Viewer(view) => (t!("tabs.kind_file").into(), Some(crate::shell::display_path(view.read(cx).path()))),
            Tab::Markdown(view) => (t!("tabs.kind_markdown").into(), Some(crate::shell::display_path(view.read(cx).path()))),
            Tab::Diff(_) => (t!("tabs.kind_changes").into(), None),
            Tab::Browser(_) => (t!("plus.browser").into(), None),
            Tab::Simulator(_) => (t!("tabs.kind_mobile").into(), None),
            Tab::Design(_) => (t!("tabs.kind_design").into(), None),
        };
        let program = match who {
            Some(who) => format!("{program} · {who}"),
            None => program,
        };
        Self { title: title.to_string(), detail, program }
    }
}

impl Render for TabCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("TabCard");
        let app: &App = cx;
        let theme = crate::tokens::theme::ActiveTheme::theme(app).clone();
        // A set width: text only wraps (and is measured wrapped) inside a definite width.
        div()
            .w(px(320.0))
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.card)
            .text_color(theme.card_foreground)
            .shadow_md()
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(self.title.clone()))
            .when_some(self.detail.clone(), |this, detail| {
                this.child(div().text_xs().text_color(theme.muted_foreground).child(detail))
            })
            .child(div().text_xs().text_color(theme.muted_foreground).child(self.program.clone()))
    }
}

/// "1 message waiting", for a tab whose agent has mail it hasn't been given yet.
fn waiting_words(waiting: usize) -> Option<String> {
    match waiting {
        0 => None,
        n => Some(crate::i18n::count(n, "tabs.waiting")),
    }
}
