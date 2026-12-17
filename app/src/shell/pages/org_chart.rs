//! The org chart: a top-down tree with You on top, each worker centered over the workers who
//! report to it, joined by thin lines, on a faint grid. A hire waiting for you hangs by a dashed
//! line; a worker with a broken reporting line stands apart with the fix one click away. Live
//! tasks hang under their worker as small cards. Each worker has a + below it on hover and a ⋯
//! menu, a manager's row ends in a dashed "Hire for …'s team" slot, and dropping one card on
//! another changes who it reports to. A wide chart scrolls; the zoom control scales it.

use std::collections::HashMap;

use gpui::{AnyElement, Context, Div, FontWeight, Hsla, SharedString, Window, canvas, div, img, prelude::*, px, rgb};
use loomfox_core::approval::{Kind, Status};
use loomfox_core::fox::{self, GOD};

use crate::shell::templates::companies::{Page, WorkerState, error_line, worker_state};
use crate::shell::pages::onboarding::probed;
use crate::shell::organisms::org_move::drop_target;
use crate::shell::organisms::org_side;
use crate::shell::{Shell, glyph_mark};
use crate::tokens::brand;
use crate::data::{CompanyView, FoxView};
use crate::tokens::icons::{ELLIPSIS, PLUS, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::dialog::Dialog;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem, Submenu};
use crate::ui::popover::{Align, Side};
use crate::ui::tooltip::Tooltip;

pub(in crate::shell) const NODE_W: f32 = 248.0;
/// A worker with a broken line: room for "No manager · can't take tasks".
#[cfg(test)]
const LOOSE_W: f32 = 290.0;
pub(in crate::shell) const NODE_H: f32 = 70.0;
pub(in crate::shell) const GAP_X: f32 = 40.0;
/// From the bottom of a row (and what hangs under it) to the top of the next.
const ROW_GAP: f32 = 72.0;
pub(in crate::shell) const LINE: f32 = 2.0;
const PAD: f32 = 32.0;
/// What hangs under a node starts this far below it.
const BELOW_GAP: f32 = 8.0;
const NOTE_H: f32 = 18.0;
/// An org chart card: a 30px face, the name with its role, and a line of up to two rows.
pub(in crate::shell) const ORG_W: f32 = 172.0;
pub(in crate::shell) const ORG_H: f32 = 68.0;
/// The chart is never drawn smaller than this to fit its card.
const MIN_SCALE: f32 = 0.5;
/// The dots behind the chart.
const DOT: f32 = 14.0;
/// The + under a hovered card, with its dark ring.
const ADD: f32 = 26.0;
const ADD_RING: f32 = 4.0;
/// The grid behind the chart: a fine one, and a stronger line every fifth.
const GRID: f32 = 24.0;
const GRID_MAJOR: f32 = 120.0;

pub(in crate::shell) fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

pub(in crate::shell) fn line_color() -> Hsla {
    hex(0x303032)
}

/// The dashed, broken-line brown of a hire waiting for you and a worker with no manager.
pub(in crate::shell) fn waiting_color() -> Hsla {
    hex(0x6a4430)
}

/// The org chart's lines.
fn stem_color() -> Hsla {
    hex(0x3a3a3d)
}

pub(in crate::shell) fn node_bg() -> Hsla {
    hex(0x161618)
}

fn cream() -> Hsla {
    hex(0xfff5df)
}

/// A node to place: who it reports to (`None`: You), or `loose` when its line is broken and
/// it stands apart with no line up.
#[derive(Clone, Debug)]
pub(in crate::shell) struct Item {
    pub id: String,
    pub parent: Option<String>,
    pub loose: bool,
    pub w: f32,
    /// How tall what hangs under it is (task cards, a note), 0 for nothing.
    pub below: f32,
    pub dashed: bool,
}

/// A line: a box `w` × `h` at (`x`, `y`), dashed or solid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::shell) struct Segment {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub dashed: bool,
}

#[derive(Debug, Default)]
pub(in crate::shell) struct Layout {
    /// You's top left (its width is [`NODE_W`]).
    pub you: (f32, f32),
    /// Each item's top left, by its index in the items.
    pub at: Vec<(f32, f32)>,
    pub segments: Vec<Segment>,
    pub width: f32,
    pub height: f32,
}

/// The sizes a chart is laid out with: its nodes, the gaps between them and the lines.
#[derive(Clone, Copy, Debug)]
pub(in crate::shell) struct Metrics {
    pub node_w: f32,
    pub node_h: f32,
    pub gap_x: f32,
    /// From the bottom of a row (and what hangs under it) to the top of the next.
    pub row_gap: f32,
    pub pad: f32,
    pub line: f32,
}

impl Metrics {
    /// A workflow's chart: roomy cards.
    pub(in crate::shell) const WORKFLOW: Metrics =
        Metrics { node_w: NODE_W, node_h: NODE_H, gap_x: GAP_X, row_gap: ROW_GAP, pad: PAD, line: LINE };
    /// The org chart: compact cards, a 22px stem down to a 1px bus and 22px down again.
    pub(in crate::shell) const ORG: Metrics =
        Metrics { node_w: ORG_W, node_h: ORG_H, gap_x: 14.0, row_gap: 44.0, pad: 0.0, line: 1.0 };
}

/// Places You and `items` as a tree, top-down, each node centered over the nodes under it.
/// Rows are shared by depth; a row is as tall as the tallest thing hanging under its nodes.
/// Loose workers (and anyone under them) go to the right of You's tree, one row down.
pub(in crate::shell) fn layout(items: &[Item]) -> Layout {
    layout_with(items, &Metrics::WORKFLOW)
}

/// [`layout`] with the given sizes.
pub(in crate::shell) fn layout_with(items: &[Item], m: &Metrics) -> Layout {
    let index: HashMap<&str, usize> = items.iter().enumerate().map(|(ix, item)| (item.id.as_str(), ix)).collect();
    // Children of You (key None) and of each item. An unknown manager makes a loose root.
    let mut children: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
    let mut roots: Vec<usize> = Vec::new();
    for (ix, item) in items.iter().enumerate() {
        match (&item.parent, item.loose) {
            (_, true) => roots.push(ix),
            (None, false) => children.entry(None).or_default().push(ix),
            (Some(parent), false) => match index.get(parent.as_str()) {
                Some(&p) if p != ix => children.entry(Some(p)).or_default().push(ix),
                _ => roots.push(ix),
            },
        }
    }
    // Depths, top-down; anything not reached (a reporting loop) becomes a loose root.
    let mut depth: Vec<Option<usize>> = vec![None; items.len()];
    fn mark(
        node: Option<usize>,
        d: usize,
        children: &HashMap<Option<usize>, Vec<usize>>,
        depth: &mut Vec<Option<usize>>,
    ) {
        for &child in children.get(&node).into_iter().flatten() {
            if depth[child].is_none() {
                depth[child] = Some(d);
                mark(Some(child), d + 1, children, depth);
            }
        }
    }
    mark(None, 1, &children, &mut depth);
    for root in roots.clone() {
        if depth[root].is_none() {
            depth[root] = Some(1);
            mark(Some(root), 2, &children, &mut depth);
        }
    }
    for ix in 0..items.len() {
        if depth[ix].is_none() {
            roots.push(ix);
            depth[ix] = Some(1);
            mark(Some(ix), 2, &children, &mut depth);
        }
    }
    // Keep only tree edges (each node under the parent that reached it first).
    let kids = |node: Option<usize>, d: usize| -> Vec<usize> {
        children.get(&node).into_iter().flatten().copied().filter(|&child| depth[child] == Some(d + 1)).collect()
    };
    let rows = depth.iter().flatten().max().copied().unwrap_or(0) + 1;
    let mut below = vec![0.0f32; rows];
    for (ix, item) in items.iter().enumerate() {
        let d = depth[ix].unwrap_or(1);
        below[d] = below[d].max(item.below);
    }
    let mut top = vec![m.pad; rows];
    for d in 1..rows {
        top[d] = top[d - 1] + m.node_h + below[d - 1] + m.row_gap;
    }
    // Each subtree's width.
    fn span(
        m: &Metrics,
        node: Option<usize>,
        d: usize,
        items: &[Item],
        kids: &dyn Fn(Option<usize>, usize) -> Vec<usize>,
        memo: &mut HashMap<Option<usize>, f32>,
    ) -> f32 {
        let own = node.map(|ix| items[ix].w).unwrap_or(m.node_w);
        let under = kids(node, d);
        let total: f32 = under.iter().map(|&child| span(m, Some(child), d + 1, items, kids, memo)).sum::<f32>()
            + m.gap_x * under.len().saturating_sub(1) as f32;
        let width = own.max(total);
        memo.insert(node, width);
        width
    }
    let mut spans: HashMap<Option<usize>, f32> = HashMap::new();
    let mut out = Layout { at: vec![(0.0, 0.0); items.len()], ..Default::default() };
    #[allow(clippy::too_many_arguments)]
    fn place(
        m: &Metrics,
        node: Option<usize>,
        d: usize,
        left: f32,
        items: &[Item],
        kids: &dyn Fn(Option<usize>, usize) -> Vec<usize>,
        spans: &HashMap<Option<usize>, f32>,
        top: &[f32],
        out: &mut Layout,
    ) {
        let width = spans[&node];
        let own = node.map(|ix| items[ix].w).unwrap_or(m.node_w);
        let mut x = left + (width - own) / 2.0;
        let put = |x: f32, out: &mut Layout| match node {
            Some(ix) => out.at[ix] = (x, top[d]),
            None => out.you = (x, top[d]),
        };
        put(x, out);
        let under = kids(node, d);
        if under.is_empty() {
            return;
        }
        let total: f32 = under.iter().map(|child| spans[&Some(*child)]).sum::<f32>() + m.gap_x * (under.len() - 1) as f32;
        let mut at = left + (width - total) / 2.0;
        let mut centers = Vec::new();
        for &child in &under {
            place(m, Some(child), d + 1, at, items, kids, spans, top, out);
            centers.push((out.at[child].0 + items[child].w / 2.0, items[child].dashed));
            at += spans[&Some(child)] + m.gap_x;
        }
        // Over the middle of its first and last report, staying inside its own span.
        if let (Some(first), Some(last)) = (centers.first(), centers.last()) {
            x = ((first.0 + last.0) / 2.0 - own / 2.0).clamp(left, left + width - own);
            put(x, out);
        }
        // Down from the manager, across a bus, down to each worker.
        let from = x + own / 2.0;
        let bottom = top[d] + m.node_h;
        let child_top = top[d + 1];
        let bus = child_top - m.row_gap / 2.0;
        let straight = centers.len() == 1 && (centers[0].0 - from).abs() < 0.5;
        if straight {
            out.segments.push(Segment {
                x: from - m.line / 2.0,
                y: bottom,
                w: m.line,
                h: child_top - bottom,
                dashed: centers[0].1,
            });
            return;
        }
        out.segments.push(Segment { x: from - m.line / 2.0, y: bottom, w: m.line, h: bus - bottom, dashed: false });
        let low = centers.iter().map(|c| c.0).fold(from, f32::min);
        let high = centers.iter().map(|c| c.0).fold(from, f32::max);
        out.segments.push(Segment {
            x: low - m.line / 2.0,
            y: bus - m.line / 2.0,
            w: high - low + m.line,
            h: m.line,
            dashed: false,
        });
        for (center, dashed) in centers {
            out.segments.push(Segment { x: center - m.line / 2.0, y: bus, w: m.line, h: child_top - bus, dashed });
        }
    }
    let tree = span(m, None, 0, items, &kids, &mut spans);
    place(m, None, 0, m.pad, items, &kids, &spans, &top, &mut out);
    let mut left = m.pad + tree + m.gap_x * 2.0;
    for &root in &roots {
        if depth[root] != Some(1) || spans.contains_key(&Some(root)) {
            continue;
        }
        let width = span(m, Some(root), 1, items, &kids, &mut spans);
        place(m, Some(root), 1, left, items, &kids, &spans, &top, &mut out);
        left += width + m.gap_x * 2.0;
    }
    out.width = left - m.gap_x * 2.0 + m.pad;
    out.height = top[rows - 1] + m.node_h + below[rows - 1] + m.pad;
    out
}

impl Shell {
    /// The org chart page: its header, the chart card (the status strip over the tree) and the
    /// latest workflow run under it, with the selected bot's panel on the right.
    pub(in crate::shell) fn org_page(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut items: Vec<Item> = company
            .profiles
            .iter()
            .map(|fox| {
                let state = worker_state(fox, &company.home);
                let note = matches!(state, WorkerState::Pending | WorkerState::NoManager);
                let parent = (fox.reports_to != GOD && !fox.reports_to.is_empty()).then(|| fox.reports_to.clone());
                Item {
                    id: fox.id.clone(),
                    parent,
                    loose: state == WorkerState::NoManager,
                    w: ORG_W,
                    below: if note { BELOW_GAP + NOTE_H } else { 0.0 },
                    dashed: fox.pending,
                }
            })
            .collect();
        // No bots: a dashed "Hire your first bot" node under You.
        let empty = items.is_empty();
        if empty {
            items.push(Item { id: String::new(), parent: None, loose: false, w: ORG_W, below: 0.0, dashed: true });
        }
        let m = Metrics::ORG;
        let tree = layout_with(&items, &m);
        // A chart wider than its card is drawn smaller, to fit.
        let (view_w, _) = self.co.org_view.get();
        let scale = fit_scale(tree.width, view_w);
        let k = move |value: f32| px(value * scale);
        let selected = org_side::selected_worker(self.co.org_selected.as_deref(), company);
        let selected_id = selected.map(|fox| fox.id.clone());
        // A bot held over the chart, and the card under it. A drag let go elsewhere leaves the
        // fields behind; only a live drag counts.
        let held = self.co.org_drag.as_ref().filter(|_| cx.has_active_drag()).and_then(|(id, over)| company.profile(id).map(|fox| (fox, over.clone())));
        let dragging = held.as_ref().map(|(fox, _)| fox.id.clone());
        let over = held.as_ref().and_then(|(fox, over)| over.clone().filter(|to| drop_target(company, &fox.id, to)));
        let just_moved = self.co.org_undo.as_ref().map(|undo| undo.id.clone());

        let segments = tree.segments.iter().map(|segment| {
            let line = div().absolute().left(k(segment.x)).top(k(segment.y));
            if segment.dashed {
                // A vertical dashed line: the left border of an empty box.
                line.w(px(0.0)).h(k(segment.h)).border_l(px(1.0)).border_dashed().border_color(waiting_color())
            } else {
                line.w(k(segment.w).max(px(1.0))).h(k(segment.h).max(px(1.0))).bg(stem_color())
            }
        });

        let you_target = over.as_deref() == Some(GOD);
        let you_dim = dragging.as_ref().is_some_and(|id| !drop_target(company, id, GOD));
        let you = div()
            .id("org-you")
            .absolute()
            .left(k(tree.you.0))
            .top(k(tree.you.1))
            .w(k(ORG_W))
            .h(k(ORG_H))
            .flex()
            .items_center()
            .gap(k(10.0))
            .px(k(11.0))
            .rounded(k(10.0))
            .border_1()
            .border_color(line_color())
            .bg(node_bg())
            .child(self.user_avatar(30.0 * scale, theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(k(3.0))
                    .child(name_row(
                        if self.user_label() == "You" { t!("common.you").into_owned() } else { self.user_label() },
                        (self.user_label() != "You").then(|| t!("common.you").into_owned()),
                        scale,
                        theme,
                    ))
                    .child(div().text_size(k(12.5)).text_color(theme.muted_foreground).child(t!("org.approves_runs").to_string())),
            )
            .when(you_target, |this| this.border_2().border_color(brand::fox_orange()).bg(hex(0x1f1610)).shadow(drop_ring()).child(drop_chip(t!("bots.reports_to_you").to_string(), scale)))
            .when(you_dim, |this| this.opacity(0.38))
            .on_drag_move::<OrgDrag>(cx.listener(|this, event: &gpui::DragMoveEvent<OrgDrag>, _, cx| this.drag_over(event, GOD, cx)))
            .on_drop(cx.listener(|this, drag: &OrgDrag, window, cx| this.drop_on(&drag.id, GOD, window, cx)));

        let mut nodes: Vec<AnyElement> = Vec::new();
        let mut hanging: Vec<AnyElement> = Vec::new();
        for (ix, fox) in company.profiles.iter().enumerate() {
            let (x, y) = tree.at[ix];
            let state = worker_state(fox, &company.home);
            let role = fox.role.as_deref().filter(|role| !role.is_empty()).map(crate::shell::organisms::workflow_chat::role_label);
            let line = org_side::node_line(fox, company);
            let color = match line.glyph {
                Some(glyph) if glyph.quiet() => theme.muted_foreground,
                Some(glyph) => glyph.color(theme),
                None if state == WorkerState::NoManager => brand::fox_orange(),
                None => brand::apricot(),
            };
            let id = fox.id.clone();
            let drop_to = fox.id.clone();
            let hired = !fox.pending;
            let pending = fox.pending;
            let selected = selected_id.as_deref() == Some(fox.id.as_str());
            // While a bot is held: its own card is a dashed space, a card it can drop on lights
            // up under it, and a card it can't go under (its own reports) fades.
            let lifted = dragging.as_deref() == Some(fox.id.as_str());
            let target = over.as_deref() == Some(fox.id.as_str());
            let dim = dragging.as_ref().is_some_and(|id| !lifted && (fox.pending || reports_up_to(&company.profiles, &fox.id, id)));
            let just = just_moved.as_deref() == Some(fox.id.as_str());
            let group: SharedString = format!("org-group-{ix}").into();
            let node = div()
                .id(("org-node", ix))
                .relative()
                .w(k(ORG_W))
                .h(k(ORG_H))
                .flex()
                .items_center()
                .gap(k(10.0))
                .px(k(11.0))
                .rounded(k(10.0))
                .border_1()
                .border_color(match state {
                    WorkerState::Pending | WorkerState::NoManager => waiting_color(),
                    _ => line_color(),
                })
                .when(fox.pending, |this| this.border_dashed())
                .bg(if fox.pending { hex(0x1a1410) } else { node_bg() })
                .when(selected, |this| this.border_color(brand::fox_orange()).bg(hex(0x1f1610)))
                .when(!selected, |this| this.hover(|this| this.border_color(hex(0x4a4a4e))))
                .when(matches!(state, WorkerState::Paused | WorkerState::OverBudget), |this| this.opacity(0.8))
                .when(just, |this| this.border_color(brand::fox_orange()).shadow(just_ring()))
                .when(lifted, |this| this.border_dashed().border_color(hex(0x4a4a4e)).bg(gpui::transparent_black()))
                .when(target, |this| this.border_2().border_color(brand::fox_orange()).bg(hex(0x1f1610)).shadow(drop_ring()))
                .when(dim, |this| this.opacity(0.38))
                .cursor_pointer()
                .child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .gap(k(10.0))
                        .when(lifted, |this| this.invisible())
                        .child(org_face(fox, 30.0 * scale))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(k(3.0))
                                .child(name_row(fox.name.clone(), role.clone(), scale, theme))
                                .child(
                                    div()
                                        .flex()
                                        .items_start()
                                        .gap(k(7.0))
                                        .min_w_0()
                                        .text_size(k(12.5))
                                        .line_height(k(16.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(color)
                                        .children(line.glyph.map(|glyph| {
                                            div().flex_none().mt(k(2.0)).child(glyph_mark(glyph, 12.0 * scale, format!("org-node-glyph-{ix}"), theme, cx))
                                        }))
                                        .child(div().min_w_0().line_clamp(2).text_ellipsis().child(line.text)),
                                ),
                        )
                        // A handle to drag by, over the card's right edge: on hover, and on every
                        // card while a bot is held.
                        .when(hired, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .right(k(6.0))
                                    .top(k(ORG_H / 2.0 - 6.0))
                                    .invisible()
                                    .group_hover(group.clone(), |this| this.visible())
                                    .when(dragging.is_some() || just, |this| this.visible())
                                    .child(grip(scale)),
                            )
                        }),
                )
                .when(target, |this| this.child(drop_chip(t!("org.drop_reports_to", name = fox.name).to_string(), scale)))
                // The ⋯ menu shows on hover, over the card's top right.
                .when(hired, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top(k(4.0))
                            .right(k(4.0))
                            .invisible()
                            .group_hover(group.clone(), |this| this.visible())
                            .when(self.co.org_menu.as_deref() == Some(fox.id.as_str()), |this| this.visible())
                            .child(self.org_menu(Some(ix), company, fox, scale, cx)),
                    )
                })
                .when(hired, |this| {
                    let from = crate::shell::templates::companies::manager_name(company, fox);
                    let drag = OrgDrag { id: fox.id.clone(), fox: fox.clone(), role: role.clone(), from };
                    let focus = self.co.org_focus.clone();
                    let over_id = fox.id.clone();
                    this.on_drag(drag, move |drag: &OrgDrag, _, window, cx| {
                        // Esc reaches the page while the bot is held.
                        if let Some(focus) = &focus {
                            window.focus(focus, cx);
                        }
                        cx.new(|_| drag.clone())
                    })
                    .on_drag_move::<OrgDrag>(cx.listener(move |this, event: &gpui::DragMoveEvent<OrgDrag>, _, cx| this.drag_over(event, &over_id, cx)))
                    .on_drop(cx.listener(move |this, drag: &OrgDrag, window, cx| this.drop_on(&drag.id, &drop_to, window, cx)))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    // A hire waiting for you has no panel to show yet: its page says what's next.
                    if pending {
                        this.co.worker_tab = crate::shell::pages::bot_page::BotTab::Profile;
                        return this.go(Page::Worker(id.clone()), cx);
                    }
                    if this.co.org_selected.as_deref() != Some(id.as_str()) {
                        this.co.org_answer = None;
                        this.co.org_notice = None;
                    }
                    this.co.org_selected = Some(id.clone());
                    cx.notify();
                }));
            // On hover, a + under the card: hire someone who reports to this bot.
            let ring = ADD + ADD_RING * 2.0;
            let add = (hired && dragging.is_none()).then(|| {
                let under = fox.id.clone();
                let plus = div()
                    .id(("org-add", ix))
                    .size(k(ring))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border(k(ADD_RING))
                    .border_color(node_bg())
                    .bg(hex(0xf6f5f4))
                    .cursor_pointer()
                    .active(|this| this.opacity(0.85))
                    .child(icon(PLUS).size(k(12.0)).text_color(hex(0x0b0b0c)))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.hire_under(&under, window, cx)));
                div()
                    .absolute()
                    .left(k(ORG_W / 2.0 - ring / 2.0))
                    .top(k(ORG_H - ring / 2.0))
                    .invisible()
                    .group_hover(group.clone(), |this| this.visible())
                    .child(probed(
                        format!("org-add-{ix}"),
                        Tooltip::new(("org-add-tip", ix), t!("bots.hire_under", name = fox.name).to_string()).side(Side::Bottom).trigger(plus),
                    ))
            });
            nodes.push(
                div()
                    .group(group)
                    .absolute()
                    .left(k(x))
                    .top(k(y))
                    .w(k(ORG_W))
                    .h(k(ORG_H + ring / 2.0))
                    .child(probed(format!("org-node-{ix}"), node))
                    .children(add)
                    .into_any_element(),
            );

            // Under a hire waiting for you, or a bot with no manager: the one-click next step.
            let below_top = y + ORG_H + BELOW_GAP;
            let link = |text: String| {
                div()
                    .text_size(k(12.0))
                    .text_color(brand::apricot())
                    .cursor_pointer()
                    .hover(|this| this.text_color(brand::fox_orange()))
                    .child(text)
            };
            let under = |child: AnyElement| {
                div().absolute().left(k(x)).top(k(below_top)).w(k(ORG_W)).flex().justify_center().child(child).into_any_element()
            };
            match state {
                WorkerState::Pending => {
                    let hire = company.home.approvals.iter().find(|approval| {
                        approval.kind == Kind::Hire
                            && approval.status != Status::Approved
                            && approval.hire.as_ref().is_some_and(|hire| hire.fox == fox.id)
                    });
                    if let Some(n) = hire.map(|approval| approval.n) {
                        let link = link(t!("org.review_hire").into_owned())
                            .id(("org-hire", ix))
                            .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx)));
                        hanging.push(under(probed(format!("org-hire-{ix}"), link)));
                    }
                },
                WorkerState::NoManager => {
                    hanging.push(under(self.reports_picker(ix, company, fox, link(t!("org.choose_manager", name = fox.name).into_owned()), cx)));
                },
                _ => {},
            }
        }

        if empty {
            let (x, y) = tree.at[0];
            let hire = div()
                .id("org-hire-first")
                .w(k(ORG_W))
                .h(k(ORG_H))
                .flex()
                .items_center()
                .justify_center()
                .gap(k(8.0))
                .rounded(k(10.0))
                .border_1()
                .border_dashed()
                .border_color(waiting_color())
                .text_size(k(13.5))
                .text_color(brand::apricot())
                .cursor_pointer()
                .hover(|this| this.text_color(brand::fox_orange()).border_color(brand::fox_orange()))
                .child(icon(PLUS).size(k(14.0)).text_color(brand::apricot()))
                .child(t!("org.hire_first").to_string())
                .on_click(cx.listener(|this, _, window, cx| this.open_new_fox(window, cx)));
            nodes.push(div().absolute().left(k(x)).top(k(y)).child(probed("org-hire-first", hire)).into_any_element());
        }

        // The tree, centred in the card; its width is measured so a wide chart can fit.
        let view = self.co.org_view.clone();
        let chart = div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(k(tree.width))
                    .h(k(tree.height))
                    .children(segments)
                    .child(probed("org-you", you))
                    .children(hanging)
                    .children(nodes),
            );
        let measured = div()
            .w_full()
            .on_children_prepainted(move |bounds, window, _| {
                if let Some(bounds) = bounds.first() {
                    let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    if view.get().0 != size.0 {
                        view.set(size);
                        window.refresh();
                    }
                }
            })
            .child(chart);
        let card = div()
            .relative()
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .p(px(18.0))
            .pb(px(22.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(line_color())
            .bg(node_bg())
            .overflow_hidden()
            .child(dots())
            .when(!empty, |this| this.child(div().mb(px(18.0)).child(self.org_status_strip(company, theme, cx))))
            .child(measured)
            .children(held.as_ref().map(|(fox, _)| self.org_move_hint(company, fox, over.as_deref(), theme)));

        let toast = self.co.org_undo.as_ref().and_then(|undo| self.org_undo_toast(company, undo, theme, cx));
        let panel = match &held {
            Some((fox, over)) => Some(self.org_move_panel(company, fox, over.as_deref(), theme)),
            None => selected.map(|fox| self.org_panel(company, fox, theme, cx)),
        };
        // The panel runs the page's full height, beside the header and the chart.
        div()
            .id("org-page")
            .when_some(self.co.org_focus.as_ref(), |this, focus| this.track_focus(focus))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| this.org_key(event, window, cx)))
            .flex_1()
            .w_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.org_header(company, theme, cx))
                    .child(
                        div()
                            .id("org-content")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .when_some(self.co.error.clone(), |this, error| this.child(div().px_4().py_3().child(error_line(error, theme))))
                            .child(probed("org-chart", card))
                            .children(self.org_workflow_strip(company, theme, cx)),
                    )
                    .children(toast),
            )
            .children(panel)
            .into_any_element()
    }

    /// "Org chart & workflows", how many bots and workflows, New workflow and New bot.
    fn org_header(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let bots = company.profiles.iter().filter(|fox| !fox.pending).count();
        let waiting = company.profiles.iter().filter(|fox| fox.pending).count();
        let summary = [(bots, "org.bots"), (waiting, "org.waiting_approval"), (company.workflows.len(), "org.workflows")]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, key)| crate::i18n::count(n, key))
            .collect::<Vec<_>>()
            .join(" · ");
        div()
            .flex_none()
            .h(px(64.0))
            .px(px(22.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .border_b_1()
            .border_color(line_color())
            .child(
                div()
                    .flex_none()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cream())
                    .child(t!("org.title").to_string()),
            )
            // The summary gives way (truncates) before the actions do.
            .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(theme.muted_foreground).child(summary))
            .child(probed(
                "org-new-workflow",
                Button::new("org-new-workflow", t!("org.new_workflow").to_string())
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(|this, _, window, cx| this.new_workflow(window, cx))),
            ))
            .child(probed(
                "org-new-worker",
                org_side::action_pill("org-new-worker", t!("org.new_bot").to_string(), true)
                    .h(px(34.0))
                    .px(px(14.0))
                    .text_size(px(13.5))
                    .on_click(cx.listener(|this, _, window, cx| this.open_new_fox(window, cx))),
            ))
    }

    /// The reporting-line picker, opened from `trigger`: You, then every worker that isn't
    /// this one or under it.
    fn reports_picker(
        &self,
        ix: usize,
        company: &CompanyView,
        fox: &FoxView,
        trigger: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.co.reports_menu.as_deref() == Some(fox.id.as_str());
        let trigger = probed(format!("org-reports-{ix}"), trigger.id(("org-reports", ix)));
        // Workers under this one can't become its manager.
        let mut under: Vec<String> = vec![fox.id.clone()];
        loop {
            let more: Vec<String> = company
                .profiles
                .iter()
                .filter(|other| under.contains(&other.reports_to) && !under.contains(&other.id))
                .map(|other| other.id.clone())
                .collect();
            if more.is_empty() {
                break;
            }
            under.extend(more);
        }
        let id = fox.id.clone();
        let mut menu = DropdownMenu::new(("org-reports-menu", ix), open)
            .side(Side::Bottom)
            .align(Align::Center)
            .width(px(220.0))
            .trigger(trigger)
            .on_open_change(cx.listener({
                let id = id.clone();
                move |this, open: &bool, _, cx| {
                    this.co.reports_menu = open.then(|| id.clone());
                    cx.notify();
                }
            }))
            .label(t!("org.reports_to_label", name = fox.name).to_string());
        let mut options: Vec<(String, String)> = vec![(GOD.to_string(), t!("common.you").into_owned())];
        options.extend(
            company
                .profiles
                .iter()
                .filter(|other| !under.contains(&other.id) && !other.pending && other.blocked.is_none())
                .map(|other| (other.id.clone(), other.name.clone())),
        );
        for (to, name) in options {
            let checked = fox.reports_to == to;
            let id = id.clone();
            menu = menu.item(MenuItem::new(name).checked(checked).on_select(cx.listener(move |this, _, _, cx| {
                this.co.reports_menu = None;
                let Some(company) = this.current_company().map(|company| company.path.clone()) else { return };
                this.co.error = loomfox_core::fox::set_reports_to(&company, &id, &to).err();
                this.reload(cx);
                cx.notify();
            })));
        }
        div().on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(menu).into_any_element()
    }
}

// The chart's actions: each card's ⋯ menu, hiring under a worker, and changing who a worker
// reports to or taking it out of the company.
impl Shell {
    /// A ⋯ menu for a bot: its page, role and title, Reports to ›, hiring under it, Pause or
    /// Resume, and Remove from the company. On the chart's card `ix` (Some), or on the side
    /// panel (None), each opening on its own.
    pub(in crate::shell) fn org_menu(&self, ix: Option<usize>, company: &CompanyView, fox: &FoxView, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let k = move |value: f32| px(value * scale);
        // The panel's menu is kept apart from the card's, so only the one clicked opens.
        let key = match ix {
            Some(_) => fox.id.clone(),
            None => format!("panel:{}", fox.id),
        };
        let open = self.co.org_menu.as_deref() == Some(key.as_str());
        let trigger = match ix {
            Some(ix) => probed(
                format!("org-more-{ix}"),
                div()
                    .id(("org-more", ix))
                    .flex_none()
                    .size(k(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(k(6.0))
                    .bg(hex(0x232326))
                    .cursor_pointer()
                    .hover(|this| this.bg(hex(0x2c2c30)))
                    .child(icon(ELLIPSIS).size(k(14.0)).text_color(brand::apricot())),
            ),
            None => probed(
                "org-panel-more",
                Button::new("org-panel-more", "")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .icon_only()
                    .leading(icon(ELLIPSIS).size(px(14.0)).text_color(cream())),
            ),
        };
        let name = fox.name.clone();
        let id = fox.id.clone();
        // You, then every worker that isn't this one or under it.
        let you = match self.user_label().as_str() {
            "You" => t!("common.you").into_owned(),
            name => t!("org.name_you", name = name).into_owned(),
        };
        let mut managers: Vec<(String, String)> = vec![(GOD.to_string(), you)];
        managers.extend(
            company
                .profiles
                .iter()
                .filter(|other| !other.pending && other.blocked.is_none() && !reports_up_to(&company.profiles, &other.id, &fox.id))
                .map(|other| (other.id.clone(), other.name.clone())),
        );
        let manager = match crate::shell::templates::companies::manager_name(company, fox).as_str() {
            "You" => t!("tasks.you_lower").into_owned(),
            name => name.to_string(),
        };
        let mut reports = Submenu::new(t!("org.drop_reports_to", name = manager).to_string()).width(px(200.0));
        for (to, label) in managers {
            let checked = fox.reports_to == to;
            let id = id.clone();
            reports = reports.item(MenuItem::new(label).checked(checked).on_select(cx.listener(move |this, _, window, cx| {
                this.co.org_menu = None;
                this.move_manager(&id, &to, window, cx);
            })));
        }
        let paused = fox.paused_reason.is_some();
        let menu = DropdownMenu::new(("org-menu", ix.unwrap_or(usize::MAX)), open)
            .side(Side::Bottom)
            .align(if ix.is_some() { Align::Start } else { Align::End })
            .width(px(250.0))
            .trigger(trigger)
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.co.org_menu = open.then(|| key.clone());
                cx.notify();
            }))
            .item(MenuItem::new(t!("bots.open_page", name = name).to_string()).on_select(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    this.co.org_menu = None;
                    this.co.worker_tab = crate::shell::pages::bot_page::BotTab::Profile;
                    this.go(Page::Worker(id.clone()), cx);
                }
            })))
            .item(MenuItem::new(t!("bots.edit_profile").to_string()).on_select(cx.listener({
                let id = id.clone();
                move |this, _, window, cx| {
                    this.co.org_menu = None;
                    this.open_profile(id.clone(), window, cx);
                }
            })))
            .submenu(reports)
            .item(MenuItem::new(t!("bots.hire_under", name = name).to_string()).on_select(cx.listener({
                let id = id.clone();
                move |this, _, window, cx| {
                    this.co.org_menu = None;
                    this.hire_under(&id, window, cx);
                }
            })))
            .separator()
            .item(MenuItem::new(if paused { t!("bots.resume", name = name) } else { t!("bots.pause", name = name) }.to_string()).on_select(
                cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| {
                        this.co.org_menu = None;
                        if paused { this.resume(&id, cx) } else { this.pause_worker(&id, cx) }
                    }
                }),
            ))
            .item(MenuItem::new(t!("bots.remove", name = name).to_string()).destructive(true).on_select(cx.listener(
                move |this, _, _, cx| {
                    this.co.org_menu = None;
                    this.co.org_remove = Some((id.clone(), true));
                    cx.notify();
                },
            )));
        // The card opens the worker's page on a click; the menu keeps its clicks.
        div()
            .when(ix.is_some(), |this| this.ml_auto())
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(menu)
            .into_any_element()
    }

    /// Hire worker, reporting to `id`.
    pub(in crate::shell) fn hire_under(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_hire(Some(id.to_string()), window, cx);
    }

    /// A card dropped on another (or on You): `id` reports to `to` at once, with Undo. A drop
    /// where it can't go does nothing, and a circle says why.
    fn drop_on(&mut self, id: &str, to: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.co.org_drag = None;
        let Some(company) = self.current_company() else { return };
        if !drop_target(company, id, to) {
            if let Some(refusal) = loop_refusal(company, id, to).filter(|_| id != to) {
                self.co.error = Some(refusal);
            }
            cx.notify();
            return;
        }
        self.move_manager(id, to, window, cx);
    }

    /// The held bot is over `target`'s card, or has left it.
    fn drag_over(&mut self, event: &gpui::DragMoveEvent<OrgDrag>, target: &str, cx: &mut Context<Self>) {
        let id = event.drag(cx).id.clone();
        let inside = event.bounds.contains(&event.event.position);
        let current = self.co.org_drag.as_ref().filter(|(held, _)| *held == id).map(|(_, over)| over.clone());
        let over = current.clone().flatten();
        let next = if inside {
            Some(target.to_string())
        } else if over.as_deref() == Some(target) {
            None
        } else {
            over
        };
        if current != Some(next.clone()) {
            self.co.org_drag = Some((id, next));
            cx.notify();
        }
    }

    /// Esc lets go of a held bot; ⌘Z puts the last move back while Undo shows.
    fn org_key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        if keys.key == "escape" && cx.has_active_drag() && self.co.org_drag.is_some() {
            cx.stop_active_drag(window);
            self.co.org_drag = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let focused = self.co.org_focus.as_ref().is_some_and(|focus| focus.is_focused(window));
        if keys.key == "z" && keys.modifiers.platform && !keys.modifiers.shift && focused && self.co.org_undo.is_some() {
            cx.stop_propagation();
            self.undo_move(cx);
        }
    }

    /// Pause {name}: its agent sessions stop until Resume.
    pub(in crate::shell) fn pause_worker(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        match fox::set_paused_reason(&company, id, Some("manual")) {
            Ok(()) => self.set_worker_paused(id, true, cx),
            Err(error) => self.co.error = Some(error),
        }
        self.reload(cx);
        cx.notify();
    }

    /// Takes worker `id` out of the company: its reports move up to its manager, its open tasks
    /// go back to that manager with their branches kept, its sessions end, and its folder goes to
    /// the company archive (`keep`) or the Trash.
    fn remove_worker(&mut self, id: &str, keep: bool, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let sessions: Vec<String> = company
            .home
            .runs
            .iter()
            .filter(|run| run.fox.as_deref() == Some(id))
            .map(|run| run.file.to_string_lossy().into_owned())
            .collect();
        let core = loomfox_core::Company {
            id: company.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            name: company.name.clone(),
            path: company.path.clone(),
        };
        let trash = loomfox_core::project::trash_dir();
        match loomfox_core::org::remove(&core, id, keep, trash.as_deref()) {
            Ok(_) => {
                self.co.error = None;
                self.workers.paused.remove(id);
                end_sessions(sessions, cx);
            },
            Err(error) => self.co.error = Some(error),
        }
        self.reload(cx);
        cx.notify();
    }

    /// The org chart's confirmation: Remove {name} from the company?
    pub(in crate::shell) fn org_dialogs(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div().child(self.remove_dialog(theme, cx)).into_any_element()
    }

    fn remove_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let company = self.current_company();
        let target = self.co.org_remove.clone();
        let fox = target.as_ref().and_then(|(id, _)| company.and_then(|company| company.profile(id)));
        let keep = target.as_ref().is_some_and(|(_, keep)| *keep);
        let (name, body) = match (company, fox) {
            (Some(company), Some(fox)) => (fox.name.clone(), remove_words(company, fox)),
            _ => (String::new(), String::new()),
        };
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("org-remove-footer-", &bounds))
            .child(Button::new("org-remove-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Ghost).on_click(cx.listener(
                |this, _, _, cx| {
                    this.co.org_remove = None;
                    cx.notify();
                },
            )))
            .child(Button::new("org-remove-confirm", t!("org.remove_button", name = name).to_string()).variant(ButtonVariant::Destructive).on_click(
                cx.listener(|this, _, _, cx| {
                    if let Some((id, keep)) = this.co.org_remove.take() {
                        this.remove_worker(&id, keep, cx);
                    }
                }),
            ));
        Dialog::new("org-remove", fox.is_some())
            .width(px(420.0))
            .title(t!("org.remove_title", name = name).to_string())
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.co.org_remove = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().text_sm().line_height(gpui::relative(1.5)).text_color(theme.muted_foreground).child(body))
                    .child(probed(
                        "org-remove-keep",
                        Checkbox::new("org-remove-keep", keep)
                            .label(t!("org.keep_archive", name = name).to_string())
                            .on_toggle(cx.listener(|this, on: &bool, _, cx| {
                                if let Some((_, keep)) = this.co.org_remove.as_mut() {
                                    *keep = *on;
                                }
                                cx.notify();
                            })),
                    )),
            )
            .footer(footer)
            .into_any_element()
    }

}

/// Why `id` can't report to `to`, when `to` already reports (up the chart) to `id`.
pub(in crate::shell) fn loop_refusal(company: &CompanyView, id: &str, to: &str) -> Option<String> {
    if to == GOD || !reports_up_to(&company.profiles, to, id) {
        return None;
    }
    let name = |id: &str| company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string());
    Some(if to == id {
        t!("org.loop_self", name = name(id)).into_owned()
    } else {
        t!("org.loop", to = name(to), id = name(id)).into_owned()
    })
}

/// What removing `fox` does, in a few sentences: where its tasks and reports go.
fn remove_words(company: &CompanyView, fox: &FoxView) -> String {
    let manager = crate::shell::templates::companies::manager_name(company, fox);
    let manager = if manager == "You" { t!("tasks.you_lower").into_owned() } else { manager };
    let name = &fox.name;
    let tasks = company
        .task_rows()
        .filter(|row| {
            row.fox.as_deref() == Some(fox.id.as_str())
                && row.task.as_ref().is_some_and(|task| {
                    !matches!(task.status, loomfox_core::task::TaskStatus::Done | loomfox_core::task::TaskStatus::Discarded)
                })
        })
        .count();
    let mut words = t!("org.remove_stops", name = name).into_owned();
    match tasks {
        0 => {},
        1 => words.push_str(&t!("org.remove_task_one", name = name, manager = manager)),
        n => words.push_str(&t!("org.remove_task_other", name = name, count = n, manager = manager)),
    }
    let reports: Vec<String> =
        company.profiles.iter().filter(|other| other.reports_to == fox.id).map(|other| other.name.clone()).collect();
    if !reports.is_empty() {
        words.push_str(&t!("org.remove_reports", names = crate::shell::templates::companies::and_list(&reports), manager = manager));
    }
    words
}

/// Ends the session host's sessions for these session files, off the UI thread. A session that
/// already ended is fine.
fn end_sessions(files: Vec<String>, cx: &mut Context<Shell>) {
    let Some(host) = crate::host::shared() else { return };
    if files.is_empty() {
        return;
    }
    cx.background_executor()
        .spawn(async move {
            let Ok(sessions) = host.list() else { return };
            for info in sessions {
                let file = info.meta.get("session").and_then(|v| v.as_str()).map(str::to_string);
                if info.exited.is_none() && file.is_some_and(|file| files.contains(&file)) {
                    let _ = host.kill_session(info.id);
                }
            }
        })
        .detach();
}

/// A worker's face on the chart: its portrait, else its initial on cream (dashed while it
/// waits for your approval).
pub(in crate::shell) fn org_badge(fox: &FoxView, scale: f32) -> AnyElement {
    org_face(fox, 32.0 * scale)
}

/// [`org_badge`] `size` across.
pub(in crate::shell) fn org_face(fox: &FoxView, size: f32) -> AnyElement {
    let scale = size / 32.0;
    let radius = px(6.0 * scale);
    let size = px(size);
    if let Some(portrait) = &fox.portrait {
        return img(portrait.clone()).flex_none().size(size).rounded(radius).into_any_element();
    }
    let initial: String = fox.name.chars().take(1).collect::<String>().to_uppercase();
    let badge = div()
        .flex_none()
        .size(size)
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius)
        .text_size(px(14.0 * scale))
        .font_weight(FontWeight::SEMIBOLD);
    if fox.pending {
        badge.border_1().border_dashed().border_color(waiting_color()).text_color(brand::apricot())
    } else {
        badge.bg(cream()).text_color(hex(0x1a1410))
    }
    .child(initial)
    .into_any_element()
}

/// The scale that fits a chart `width` wide into `view` (1 until the view is measured, never
/// above 1 nor below [`MIN_SCALE`]).
pub(in crate::shell) fn fit_scale(width: f32, view: f32) -> f32 {
    if view <= 0.0 || width <= view { 1.0 } else { (view / width).max(MIN_SCALE) }
}

/// "Fern  Frontend": a name, then its role small and muted.
fn name_row(name: impl Into<SharedString>, role: Option<String>, scale: f32, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .items_baseline()
        .gap(px(6.0 * scale))
        .min_w_0()
        .whitespace_nowrap()
        .child(div().flex_none().text_size(px(13.5 * scale)).font_weight(FontWeight::SEMIBOLD).text_color(hex(0xf6f5f4)).child(name.into()))
        .children(role.map(|role| div().min_w_0().truncate().text_size(px(12.5 * scale)).text_color(theme.muted_foreground).child(role)))
        .into_any_element()
}

/// The dotted ground of the chart card.
fn dots() -> AnyElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            let color = hex(0x2a2a2d);
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let mut y = DOT / 2.0;
            while y < h {
                let mut x = DOT / 2.0;
                while x < w {
                    let at = gpui::point(bounds.origin.x + px(x - 0.75), bounds.origin.y + px(y - 0.75));
                    window.paint_quad(gpui::fill(gpui::Bounds::new(at, gpui::size(px(1.5), px(1.5))), color).corner_radii(px(0.75)));
                    x += DOT;
                }
                y += DOT;
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// The faint grid behind the chart: a line every [`GRID`], a stronger one every [`GRID_MAJOR`].
pub(in crate::shell) fn grid() -> AnyElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            let (minor, major) = (hex(0x18181a), hex(0x202023));
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let origin = bounds.origin;
            let mut line = |x: f32, y: f32, lw: f32, lh: f32, color: Hsla| {
                let at = gpui::point(origin.x + px(x), origin.y + px(y));
                window.paint_quad(gpui::fill(gpui::Bounds::new(at, gpui::size(px(lw), px(lh))), color));
            };
            let mut x = 0.0;
            while x < w {
                let major_line = (x % GRID_MAJOR).abs() < 0.5;
                line(x, 0.0, 1.0, h, if major_line { major } else { minor });
                x += GRID;
            }
            let mut y = 0.0;
            while y < h {
                let major_line = (y % GRID_MAJOR).abs() < 0.5;
                line(0.0, y, w, 1.0, if major_line { major } else { minor });
                y += GRID;
            }
        },
    )
    .absolute()
    .size_full()
    .into_any_element()
}

/// A bot card being dragged onto another, to change who it reports to.
#[derive(Clone)]
pub(in crate::shell) struct OrgDrag {
    id: String,
    fox: FoxView,
    role: Option<String>,
    /// Its manager's name now.
    from: String,
}

impl Render for OrgDrag {
    /// The card follows the pointer: its face, name and role, and whom it is moving from.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(ORG_W))
            .flex()
            .items_center()
            .gap(px(10.0))
            .px(px(11.0))
            .py(px(9.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(brand::fox_orange())
            .bg(hex(0x1b1b1e))
            .shadow_lg()
            .cursor_grabbing()
            .relative()
            .pr(px(22.0))
            .child(org_face(&self.fox, 30.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(6.0))
                            .whitespace_nowrap()
                            .child(div().flex_none().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(hex(0xf6f5f4)).child(self.fox.name.clone()))
                            .children(self.role.clone().map(|role| div().min_w_0().truncate().text_size(px(12.5)).text_color(hex(0xaaa9ad)).child(role))),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(hex(0xaaa9ad))
                            .child(t!("org.moving_from", name = if self.from == "You" { t!("tasks.you_lower").into_owned() } else { self.from.clone() }).to_string()),
                    ),
            )
            .child(div().absolute().right(px(8.0)).top(px(25.0)).child(grip(1.0)))
    }
}

/// Six dots: a card can be dragged by them.
fn grip(scale: f32) -> AnyElement {
    let dot = || div().size(px(3.0 * scale)).rounded_full().bg(hex(0x8e8d91));
    let column = || div().flex().flex_col().gap(px(3.0 * scale)).child(dot()).child(dot()).child(dot());
    div().flex().gap(px(3.0 * scale)).opacity(0.7).child(column()).child(column()).into_any_element()
}

/// "Reports to Ash", over the top of the card a held bot would drop on.
fn drop_chip(text: impl Into<SharedString>, scale: f32) -> AnyElement {
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(-13.0 * scale))
        .flex()
        .justify_center()
        .child(
            div()
                .px(px(9.0 * scale))
                .py(px(3.0 * scale))
                .rounded_full()
                .bg(brand::fox_orange())
                .text_size(px(11.5 * scale))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hex(0x0b0b0c))
                .whitespace_nowrap()
                .child(text.into()),
        )
        .into_any_element()
}

/// The soft orange ring round a card a held bot would drop on.
fn drop_ring() -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow { color: gpui::hsla(0.074, 1.0, 0.65, 0.18), offset: gpui::point(px(0.0), px(0.0)), blur_radius: px(0.0), spread_radius: px(4.0), inset: false }]
}

/// The fainter ring round the card that just moved.
fn just_ring() -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow { color: gpui::hsla(0.074, 1.0, 0.65, 0.12), offset: gpui::point(px(0.0), px(0.0)), blur_radius: px(0.0), spread_radius: px(5.0), inset: false }]
}

/// Whether `to` is `id` or reports, up the chart, to `id`.
pub(in crate::shell) fn reports_up_to(profiles: &[FoxView], to: &str, id: &str) -> bool {
    let mut at = to.to_string();
    let mut seen = std::collections::HashSet::new();
    while at != GOD && !at.is_empty() && seen.insert(at.clone()) {
        if at == id {
            return true;
        }
        match profiles.iter().find(|fox| fox.id == at) {
            Some(fox) => at = fox.reports_to.clone(),
            None => break,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, parent: Option<&str>) -> Item {
        Item { id: id.into(), parent: parent.map(Into::into), loose: false, w: NODE_W, below: 0.0, dashed: false }
    }

    fn center(layout: &Layout, ix: usize, items: &[Item]) -> f32 {
        layout.at[ix].0 + items[ix].w / 2.0
    }

    #[test]
    fn managers_sit_centered_over_their_reports_a_row_up() {
        let items = vec![
            item("reed", None),
            item("piper", Some("reed")),
            item("ash", Some("reed")),
            item("wren", Some("piper")),
            item("scout", Some("piper")),
        ];
        let tree = layout(&items);
        // You over Reed, Reed over Piper and Ash, Piper over Wren and Scout.
        assert_eq!(tree.you.0 + NODE_W / 2.0, center(&tree, 0, &items));
        assert_eq!(center(&tree, 0, &items), (center(&tree, 1, &items) + center(&tree, 2, &items)) / 2.0);
        assert_eq!(center(&tree, 1, &items), (center(&tree, 3, &items) + center(&tree, 4, &items)) / 2.0);
        assert!(tree.at[0].1 > tree.you.1 && tree.at[1].1 > tree.at[0].1 && tree.at[3].1 > tree.at[1].1);
        assert_eq!(tree.at[1].1, tree.at[2].1);
        // Siblings never overlap: nodes keep their width.
        assert!(tree.at[3].0 + NODE_W + GAP_X <= tree.at[4].0 + 0.01);
        assert!(tree.at[1].0 + NODE_W < tree.at[2].0);
    }

    #[test]
    fn a_waiting_hire_hangs_by_a_dashed_line_and_a_loose_worker_by_none() {
        let mut hire = item("yuki", Some("mika"));
        hire.dashed = true;
        let mut fern = item("fern", None);
        fern.loose = true;
        fern.w = LOOSE_W;
        let items = vec![item("mika", None), hire, fern];
        let tree = layout(&items);
        let dashed: Vec<&Segment> = tree.segments.iter().filter(|segment| segment.dashed).collect();
        assert_eq!(dashed.len(), 1);
        assert_eq!(dashed[0].y + dashed[0].h, tree.at[1].1);
        // Fern stands to the right of You's tree, with no line reaching it.
        assert!(tree.at[2].0 > tree.at[0].0 + NODE_W);
        let fern_center = center(&tree, 2, &items);
        assert!(!tree.segments.iter().any(|s| s.x <= fern_center && fern_center <= s.x + s.w.max(LINE)));
        assert!(tree.width >= tree.at[2].0 + LOOSE_W);
    }

    #[test]
    fn rows_make_room_for_what_hangs_under_them() {
        let mut busy = item("ren", None);
        busy.below = 120.0;
        let items = vec![busy, item("sora", Some("ren"))];
        let tree = layout(&items);
        assert!(tree.at[1].1 >= tree.at[0].1 + NODE_H + 120.0 + ROW_GAP - 0.01);
        assert!(tree.height >= tree.at[1].1 + NODE_H);
    }

    #[test]
    fn a_chart_wider_than_its_card_is_drawn_smaller_to_fit() {
        assert_eq!(fit_scale(800.0, 0.0), 1.0, "not measured yet");
        assert_eq!(fit_scale(600.0, 800.0), 1.0, "never larger than life");
        assert!((fit_scale(1000.0, 800.0) - 0.8).abs() < 1e-6);
        assert_eq!(fit_scale(4000.0, 800.0), MIN_SCALE);
        // The org chart's compact cards: four side by side fit a 780px card at full size.
        let mut items = vec![item("morgan", None)];
        items.extend(["a", "b", "c", "d"].map(|id| Item { w: ORG_W, ..item(id, Some("morgan")) }));
        items[0].w = ORG_W;
        let tree = layout_with(&items, &Metrics::ORG);
        assert!(tree.width <= 4.0 * ORG_W + 3.0 * 14.0 + 0.01);
        assert_eq!(fit_scale(tree.width, 780.0), 1.0);
    }

    #[test]
    fn a_reporting_loop_still_shows_everyone_once() {
        let items = vec![item("a", Some("b")), item("b", Some("a")), item("c", None)];
        let tree = layout(&items);
        let mut xs: Vec<(i64, i64)> = tree.at.iter().map(|(x, y)| (*x as i64, *y as i64)).collect();
        xs.sort();
        xs.dedup();
        assert_eq!(xs.len(), 3);
    }
}
