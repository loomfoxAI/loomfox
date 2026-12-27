//! A side panel's left edge as a resize handle (the task page's panel, boards tdc-panel-hover,
//! tdc-panel-drag and tdc-panel-wide). A 9px hit area centred on the panel's 1px border:
//!
//! - hover, after 150ms (so passing the mouse does not flash it): a 3px line, a 32px grip pill
//!   level with the pointer, and the col-resize cursor; after 600ms still, the tooltip "Drag to
//!   resize · Double-click to reset";
//! - drag: a lighter line, the grip filled, and a readout by the pointer ("384 px", "280 px ·
//!   min", "560 px · max"); the panel reflows live;
//! - double-click resets the width; focused (Tab), ←/→ move the edge 16px and Home resets.
//!
//! The handle owns only its own looks; the width lives with whoever shows the panel, which
//! hears [`EdgeEvent`]s and hands the width and row back through [`PanelEdge::frame`].

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Context, EventEmitter, FocusHandle, FontWeight, KeyDownEvent, MouseButton, MouseMoveEvent, Window, div, prelude::*,
    px, rgb,
};

use crate::ui_state::{PanelLimit, TASK_PANEL_STEP, clamp_task_panel_width, panel_readout};

/// The hit area's width, centred on the panel's border.
pub(in crate::shell) const EDGE_HIT_W: f32 = 9.0;
/// How far the hit area reaches left of the panel's border.
const EDGE_OUT: f32 = 4.0;
/// How long the pointer rests on the edge before it lights.
pub(in crate::shell) const EDGE_LIGHT_AFTER: Duration = Duration::from_millis(150);
/// How long the pointer stays still before the tooltip names the gestures.
pub(in crate::shell) const EDGE_TIP_AFTER: Duration = Duration::from_millis(600);
const GRIP_H: f32 = 32.0;

/// What the handle asks of the panel's owner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::shell) enum EdgeEvent {
    /// The width while dragging (already within its limits): show it, don't save it yet.
    Resized(f32),
    /// Keep this width (a drag ended, or ←/→); None: back to the default (double-click, Home).
    Committed(Option<f32>),
}

/// What is dragged: the edge itself.
#[derive(Clone, Copy, Debug)]
pub(in crate::shell) struct DraggedPanelEdge;

/// Nothing follows the pointer: the panel itself reflows, and the readout sits by the edge.
struct NoGhost;

impl Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(in crate::shell) struct PanelEdge {
    /// The width shown now, the chat-and-panel row's width and whether the panel lies over the
    /// chat: set by the owner each frame (cells, so setting them never redraws).
    width: Rc<Cell<f32>>,
    row: Rc<Cell<f32>>,
    over: Rc<Cell<bool>>,
    hovered: bool,
    lit: bool,
    tip: bool,
    /// The pointer's height on the edge, for the grip and the tooltip.
    y: f32,
    /// Bumped on each hover change (and `still` on each move too), so an old timer finds
    /// itself stale.
    stamp: u64,
    still: u64,
    /// While dragging: the panel's right edge (fixed for the drag) and the width with the limit
    /// it hit.
    drag: Option<(f32, f32, Option<PanelLimit>)>,
    focus: FocusHandle,
}

impl EventEmitter<EdgeEvent> for PanelEdge {}

impl PanelEdge {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            width: Rc::new(Cell::new(crate::ui_state::TASK_PANEL_WIDTH)),
            row: Rc::new(Cell::new(0.0)),
            over: Rc::new(Cell::new(false)),
            hovered: false,
            lit: false,
            tip: false,
            y: 0.0,
            stamp: 0,
            still: 0,
            drag: None,
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    /// The owner's frame: the width shown, the row's width and whether the panel is over the
    /// chat. Read from cells, so this may be called while drawing.
    pub fn frame(&self, width: f32, row: f32, over: bool) {
        self.width.set(width);
        self.row.set(row);
        self.over.set(over);
    }

    fn clamp(&self, width: f32) -> (f32, Option<PanelLimit>) {
        clamp_task_panel_width(width, self.row.get(), self.over.get())
    }

    fn set_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.hovered == hovered {
            return;
        }
        self.hovered = hovered;
        self.stamp += 1;
        if !hovered {
            self.lit = false;
            self.tip = false;
            cx.notify();
            return;
        }
        let stamp = self.stamp;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(EDGE_LIGHT_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                if this.hovered && this.stamp == stamp {
                    this.lit = true;
                    cx.notify();
                }
            });
        })
        .detach();
        self.wait_for_tip(cx);
    }

    /// The tooltip shows once the pointer has rested on the edge for [`EDGE_TIP_AFTER`].
    fn wait_for_tip(&mut self, cx: &mut Context<Self>) {
        self.still += 1;
        let stamp = self.still;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(EDGE_TIP_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                if this.hovered && this.still == stamp && this.drag.is_none() {
                    this.tip = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn pointer_moved(&mut self, event: &MouseMoveEvent, top: f32, window: &Window, cx: &mut Context<Self>) {
        let y = f32::from(event.position.y) - top;
        let moved = y != self.y;
        self.y = y;
        let had_tip = self.tip;
        if self.hovered && self.drag.is_none() {
            self.tip = false;
            self.wait_for_tip(cx);
        }
        // The grip follows the pointer only while it shows; before the edge lights, or moving
        // across the edge, nothing on screen changes.
        let shown = self.lit || self.drag.is_some() || self.focus.is_focused(window);
        if had_tip || (moved && shown) {
            cx.notify();
        }
    }

    fn drag_to(&mut self, x: f32, left: f32, y: f32, cx: &mut Context<Self>) {
        // The panel's right edge doesn't move during a drag: the width is how far the pointer is
        // from it.
        let right = match self.drag {
            Some((right, ..)) => right,
            None => left + EDGE_OUT + self.width.get(),
        };
        let (width, limit) = self.clamp(right - x);
        self.y = y;
        self.tip = false;
        if self.drag.map(|(_, was, was_limit)| (was, was_limit)) != Some((width, limit)) {
            self.drag = Some((right, width, limit));
            self.width.set(width);
            cx.emit(EdgeEvent::Resized(width));
            cx.notify();
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if let Some((_, width, _)) = self.drag.take() {
            cx.emit(EdgeEvent::Committed(Some(width)));
            cx.notify();
        }
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let width = self.width.get();
        let to = match event.keystroke.key.as_str() {
            // The edge is on the panel's left: moving it left widens the panel.
            "left" => Some(Some(self.clamp(width + TASK_PANEL_STEP).0)),
            "right" => Some(Some(self.clamp(width - TASK_PANEL_STEP).0)),
            "home" => Some(None),
            _ => None,
        };
        if let Some(to) = to {
            if let Some(width) = to {
                self.width.set(width);
            }
            cx.emit(EdgeEvent::Committed(to));
            cx.stop_propagation();
            cx.notify();
        }
    }
}

impl Render for PanelEdge {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("PanelEdge");
        let dragging = self.drag.is_some();
        let focused = self.focus.is_focused(window);
        let shown = self.lit || dragging || focused;
        // The board's colours: #4a4a4e lit, #AAA9AD while dragging.
        let line = if dragging { rgb(0xAAA9AD) } else { rgb(0x4a4a4e) };
        // Keyboard focus puts the grip in the middle; the pointer puts it level with itself.
        let y = if self.hovered || dragging { self.y } else { f32::MAX };
        let top = Rc::new(Cell::new(0.0f32));
        let top_at = top.clone();
        let readout = self.drag.map(|(_, width, limit)| panel_readout(width, limit));
        // A light pill left of the edge, level with the pointer: the readout while dragging,
        // else the tooltip.
        let pill = |child: gpui::AnyElement, y: f32| {
            div()
                .absolute()
                .right(px(EDGE_HIT_W + 4.0))
                .top(px((y - 11.0).max(4.0)))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(7.0))
                .bg(rgb(0xF6F5F4))
                .text_color(rgb(0x0B0B0C))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .shadow_md()
                .child(child)
        };
        let tip = (self.tip && !dragging).then(|| {
            pill(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child("Drag to resize")
                    .child(div().font_weight(FontWeight::NORMAL).text_color(rgb(0x55545a)).child("Double-click to reset"))
                    .into_any_element(),
                self.y,
            )
        });
        div()
            .id("tp-panel-edge")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-EDGE_OUT))
            .w(px(EDGE_HIT_W))
            .track_focus(&self.focus)
            .cursor_col_resize()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.set_hovered(*hovered, cx)))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| this.pointer_moved(event, top_at.get(), window, cx)))
            .on_drag(DraggedPanelEdge, |_, _, _, cx| cx.new(|_| NoGhost))
            .on_drag_move(cx.listener(move |this, event: &gpui::DragMoveEvent<DraggedPanelEdge>, _, cx| {
                let y = f32::from(event.event.position.y - event.bounds.origin.y);
                this.drag_to(f32::from(event.event.position.x), f32::from(event.bounds.origin.x), y, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                if event.click_count() >= 2 {
                    this.drag = None;
                    cx.emit(EdgeEvent::Committed(None));
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key(event, cx)))
            .child(
                // Where the edge is on screen, for the pointer's height on it.
                gpui::canvas(
                    move |bounds, _, _| {
                        top.set(f32::from(bounds.origin.y));
                        crate::probe::record("tp-panel-edge", bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when(shown, |this| {
                let height = window.viewport_size().height;
                let grip_y = if y == f32::MAX { f32::from(height) / 2.0 - GRIP_H } else { y - GRIP_H / 2.0 };
                this.child(div().absolute().top_0().bottom_0().left(px(3.0)).w(px(3.0)).rounded(px(2.0)).bg(line)).child(
                    div()
                        .absolute()
                        .left(px(1.0))
                        .top(px(grip_y.max(0.0)))
                        .w(px(7.0))
                        .h(px(GRIP_H))
                        .rounded_full()
                        .border_1()
                        .border_color(if dragging { rgb(0xAAA9AD) } else { rgb(0x3a3a3d) })
                        .bg(if dragging { rgb(0xAAA9AD) } else { rgb(0x2a2a2d) }),
                )
            })
            .children(readout.map(|readout| pill(div().child(readout).into_any_element(), self.y)))
            .children(tip)
    }
}

impl gpui::Focusable for PanelEdge {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl crate::shell::Shell {
    /// Keeps the width the task panel's edge sets: live while dragging, saved to ui.json when a
    /// drag ends, ←/→ move it, or a double-click or Home resets it.
    pub(in crate::shell) fn wire_task_panel_edge(&mut self, cx: &mut Context<Self>) {
        let events = cx.subscribe(&self.tp.edge, |this, _, event: &EdgeEvent, cx| {
            match event {
                EdgeEvent::Resized(width) => this.projects.state.view.task_panel_width = Some(*width),
                EdgeEvent::Committed(width) => {
                    this.projects.state.view.task_panel_width = *width;
                    this.projects.state.save();
                },
            }
            cx.notify();
        });
        self._subscriptions.push(events);
    }

    /// The task panel's width now: the one dragged to (or the default), within its limits for
    /// the row it is in.
    pub(in crate::shell) fn tp_panel_w(&self) -> f32 {
        let saved = self.projects.state.view.task_panel_width.unwrap_or(crate::ui_state::TASK_PANEL_WIDTH);
        let over = self.tp_narrow();
        clamp_task_panel_width(saved, self.tp.body_w.get(), over).0
    }

    /// The panel with its resize edge on its left border.
    pub(in crate::shell) fn tp_panel_with_edge(&self, panel: gpui::AnyElement, cx: &App) -> gpui::AnyElement {
        self.tp.edge.read(cx).frame(self.tp_panel_w(), self.tp.body_w.get(), self.tp_narrow());
        div().relative().flex_none().h_full().child(panel).child(self.tp.edge.clone()).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, Modifiers, TestAppContext, point};

    /// A row 1114 wide (a 1440 window) with a panel at its right: the edge on the panel's left.
    struct Page {
        edge: Entity<PanelEdge>,
        width: Rc<Cell<f32>>,
        heard: Rc<std::cell::RefCell<Vec<EdgeEvent>>>,
    }

    const ROW: f32 = 1114.0;

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let width = self.width.get();
            self.edge.read(cx).frame(width, ROW, false);
            div().size_full().flex().child(div().flex_1()).child(div().relative().w(px(width)).h_full().child(self.edge.clone()))
        }
    }

    fn page(cx: &mut TestAppContext) -> (Entity<Page>, &mut gpui::VisualTestContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let edge = cx.new(PanelEdge::new);
            let width = Rc::new(Cell::new(320.0));
            let heard: Rc<std::cell::RefCell<Vec<EdgeEvent>>> = Default::default();
            let (w, h) = (width.clone(), heard.clone());
            cx.subscribe(&edge, move |_, _, event: &EdgeEvent, cx| {
                h.borrow_mut().push(*event);
                match event {
                    EdgeEvent::Resized(width) | EdgeEvent::Committed(Some(width)) => w.set(*width),
                    EdgeEvent::Committed(None) => w.set(crate::ui_state::TASK_PANEL_WIDTH),
                }
                cx.notify();
            })
            .detach();
            Page { edge, width, heard }
        });
        cx.simulate_resize(gpui::size(px(ROW), px(800.0)));
        cx.run_until_parked();
        (view, cx)
    }

    fn edge_x(view: &Entity<Page>, cx: &mut gpui::VisualTestContext) -> f32 {
        ROW - view.read_with(cx, |page, _| page.width.get())
    }

    #[gpui::test]
    fn hovering_lights_the_edge_after_a_pause_and_then_names_the_gestures(cx: &mut TestAppContext) {
        let (view, cx) = page(cx);
        let edge = view.read_with(cx, |page, _| page.edge.clone());
        let x = edge_x(&view, cx);
        cx.simulate_mouse_move(point(px(x), px(400.0)), None, Modifiers::none());
        cx.run_until_parked();
        assert!(edge.read_with(cx, |edge, _| edge.hovered && !edge.lit), "not lit at once: passing the mouse doesn't flash it");
        cx.executor().advance_clock(EDGE_LIGHT_AFTER);
        cx.run_until_parked();
        assert!(edge.read_with(cx, |edge, _| edge.lit && !edge.tip));
        cx.executor().advance_clock(EDGE_TIP_AFTER);
        cx.run_until_parked();
        assert!(edge.read_with(cx, |edge, _| edge.tip), "the tooltip after a still pause");
        cx.simulate_mouse_move(point(px(x - 200.0), px(400.0)), None, Modifiers::none());
        cx.run_until_parked();
        assert!(edge.read_with(cx, |edge, _| !edge.hovered && !edge.lit && !edge.tip));
    }

    /// The pointer moving on the edge redraws it only when the grip, which follows the pointer,
    /// shows: not before the edge lights, and not for a move across the edge.
    #[gpui::test]
    fn moving_on_the_edge_redraws_only_what_follows_the_pointer(cx: &mut TestAppContext) {
        let (view, cx) = page(cx);
        let edge = view.read_with(cx, |page, _| page.edge.clone());
        let x = edge_x(&view, cx);
        cx.simulate_mouse_move(point(px(x), px(400.0)), None, Modifiers::none());
        cx.run_until_parked();
        let drawn = Rc::new(Cell::new(0));
        let counter = drawn.clone();
        cx.update(|_, cx| cx.observe(&edge, move |_, _| counter.set(counter.get() + 1)).detach());
        for y in [410.0, 420.0, 430.0] {
            cx.simulate_mouse_move(point(px(x), px(y)), None, Modifiers::none());
        }
        assert_eq!(drawn.get(), 0, "not lit yet: nothing shows the pointer's height");
        cx.executor().advance_clock(EDGE_LIGHT_AFTER);
        cx.run_until_parked();
        let lit = drawn.get();
        assert_eq!(lit, 1, "lighting redraws once");
        cx.simulate_mouse_move(point(px(x + 2.0), px(430.0)), None, Modifiers::none());
        assert_eq!(drawn.get(), lit, "across the edge, the grip stays put");
        cx.simulate_mouse_move(point(px(x), px(440.0)), None, Modifiers::none());
        assert_eq!(drawn.get(), lit + 1, "the grip follows the pointer");
    }

    #[gpui::test]
    fn dragging_resizes_live_within_the_limits_and_commits_on_release(cx: &mut TestAppContext) {
        let (view, cx) = page(cx);
        let edge = view.read_with(cx, |page, _| page.edge.clone());
        let x = edge_x(&view, cx);
        cx.simulate_mouse_move(point(px(x), px(300.0)), None, Modifiers::none());
        cx.simulate_mouse_down(point(px(x), px(300.0)), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(point(px(x - 30.0), px(300.0)), Some(MouseButton::Left), Modifiers::none());
        cx.simulate_mouse_move(point(px(ROW - 384.0), px(300.0)), Some(MouseButton::Left), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |page, _| page.width.get()), 384.0, "the panel follows the pointer");
        assert_eq!(edge.read_with(cx, |edge, _| edge.drag.map(|(_, width, limit)| panel_readout(width, limit))), Some("384 px".into()));
        // Far left: it stops at 560 and says so.
        cx.simulate_mouse_move(point(px(100.0), px(300.0)), Some(MouseButton::Left), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(edge.read_with(cx, |edge, _| edge.drag.map(|(_, width, limit)| panel_readout(width, limit))), Some("560 px · max".into()));
        cx.simulate_mouse_up(point(px(100.0), px(300.0)), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let heard = view.read_with(cx, |page, _| page.heard.borrow().clone());
        assert_eq!(heard.last(), Some(&EdgeEvent::Committed(Some(560.0))), "saved once, on release: {heard:?}");
        assert!(heard[..heard.len() - 1].iter().all(|event| matches!(event, EdgeEvent::Resized(_))), "nothing saved mid-drag");
        assert!(edge.read_with(cx, |edge, _| edge.drag.is_none()));
    }

    #[gpui::test]
    fn a_double_click_resets_and_the_keyboard_moves_the_edge(cx: &mut TestAppContext) {
        let (view, cx) = page(cx);
        let edge = view.read_with(cx, |page, _| page.edge.clone());
        view.read_with(cx, |page, _| page.width.set(480.0));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let x = edge_x(&view, cx);
        cx.simulate_event(gpui::MouseDownEvent { position: point(px(x), px(200.0)), button: MouseButton::Left, modifiers: Modifiers::none(), click_count: 1, first_mouse: false });
        cx.simulate_event(gpui::MouseUpEvent { position: point(px(x), px(200.0)), button: MouseButton::Left, modifiers: Modifiers::none(), click_count: 1 });
        cx.simulate_event(gpui::MouseDownEvent { position: point(px(x), px(200.0)), button: MouseButton::Left, modifiers: Modifiers::none(), click_count: 2, first_mouse: false });
        cx.simulate_event(gpui::MouseUpEvent { position: point(px(x), px(200.0)), button: MouseButton::Left, modifiers: Modifiers::none(), click_count: 2 });
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |page, _| page.width.get()), 320.0, "double-click resets to 320");
        let focus = edge.read_with(cx, |edge, _| edge.focus.clone());
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.simulate_keystrokes("left left");
        assert_eq!(view.read_with(cx, |page, _| page.width.get()), 352.0, "← widens by 16 each");
        cx.simulate_keystrokes("right");
        assert_eq!(view.read_with(cx, |page, _| page.width.get()), 336.0);
        cx.simulate_keystrokes("home");
        assert_eq!(view.read_with(cx, |page, _| page.heard.borrow().last().copied()), Some(EdgeEvent::Committed(None)));
        assert_eq!(view.read_with(cx, |page, _| page.width.get()), 320.0);
    }
}
