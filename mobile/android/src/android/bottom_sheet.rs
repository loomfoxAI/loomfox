use std::rc::Rc;

use gpui::{
    anchored, canvas, deferred, div, point, prelude::*, px, AnyElement, App, Bounds, ElementId, FontWeight,
    Pixels, SharedString, Window, HitboxBehavior
};

use crate::android::kit::{
    clock, colors, listen_for_drag, modal_focus, on_back, safe_area, scrim, shape, text, DragInput, DragPhase,
    DragState, Motion, TypeScale,
};
use crate::theme::mark_overlay;

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// Flicked down faster than this (dp per second), the sheet closes wherever it is.
const FLING: f32 = 900.0;

struct SheetState {
    /// How far below its resting place the sheet is, in dp.
    offset: Motion,
    /// The sheet's height, from the last layout.
    height: Option<f32>,
    was_open: bool,
    drag_from: f32,
    /// A finger or the mouse holds the sheet.
    dragging: bool,
}

/// A modal bottom sheet: a panel that rises from the bottom edge over a dimmed page, as tall as its
/// content. Drag the handle down, tap outside or press Back to close it. The parent owns `open`
/// and sets it to false in `on_dismiss`.
#[derive(IntoElement)]
pub struct BottomSheet {
    id: ElementId,
    open: bool,
    title: Option<SharedString>,
    subtitle: Option<SharedString>,
    content: Vec<AnyElement>,
    on_dismiss: Option<Handler>,
}

impl BottomSheet {
    pub fn new(id: impl Into<ElementId>, open: bool) -> Self {
        Self { id: id.into(), open, title: None, subtitle: None, content: Vec::new(), on_dismiss: None }
    }

    /// A title under the handle, such as who or what the actions are for.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// A line under the title.
    pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// The sheet's content, such as an `android::list::ListGroup` of actions.
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.content.push(child.into_any_element());
        self
    }

    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for BottomSheet {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let viewport = window.viewport_size();
        let bottom = safe_area(window, cx).bottom;
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| SheetState {
            offset: Motion::new(10_000.0),
            height: None,
            was_open: false,
            drag_from: 0.0,
            dragging: false,
        });
        let drag = window.use_keyed_state((self.id.clone(), "drag"), cx, |_, _| DragState::default());
        let now = clock(cx);
        let open = self.open;
        // Closed is just below the bottom edge: the sheet's height, or the screen's before it's measured.
        let (offset, closed, moving) = state.update(cx, |state, _| {
            let closed = state.height.unwrap_or(viewport.height.as_f32()) + 8.0;
            if open && !state.was_open {
                state.dragging = false;
                // From below the edge, or from wherever a close was interrupted.
                if state.offset.is_settled() {
                    state.offset.jump(closed);
                }
                state.offset.animate_to(0.0);
            } else if open && !state.dragging && state.offset.target() != 0.0 {
                // Dragged down, but the parent kept it open.
                state.offset.animate_to(0.0);
            } else if !open && state.was_open {
                state.offset.animate_to(closed);
            } else if !open && state.offset.is_settled() {
                state.offset.jump(closed);
            }
            state.was_open = open;
            let moving = state.offset.tick(now);
            (state.offset.value(), closed, moving)
        });
        if moving {
            window.request_animation_frame();
        }
        if !(open || moving || offset < closed - 1.0) {
            return div().id(self.id);
        }
        mark_overlay(cx);
        // Loomfox: noted for the emulator screen tests (debug builds only, see probe.rs).
        if moving {
            crate::probe::moving();
        }
        self.title.iter().chain(self.subtitle.iter()).for_each(crate::probe::say);

        let c = colors(cx);
        let dim = (1.0 - offset / closed.max(1.0)).clamp(0.0, 1.0);
        let dismiss = self.on_dismiss.clone();

        let header = div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .child(
                // The drag handle.
                div()
                    .h(px(36.0))
                    .flex()
                    .justify_center()
                    .pt(px(16.0))
                    .child(div().w(px(32.0)).h(px(4.0)).rounded(px(2.0)).bg(c.on_surface_variant)),
            )
            .when(self.title.is_some() || self.subtitle.is_some(), |this| {
                this.child(
                    div()
                        .px(px(24.0))
                        .pb(px(16.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(self.title.map(|title| {
                            div()
                                .type_scale(text::TITLE_LARGE)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.on_surface)
                                .child(title)
                        }))
                        .children(self.subtitle.map(|subtitle| {
                            div().type_scale(text::BODY_MEDIUM).text_color(c.on_surface_variant).child(subtitle)
                        })),
                )
            })
            .when(open, |this| {
                // Drags that start on the handle or the title move the sheet.
                let state = state.clone();
                let dismiss = dismiss.clone();
                let dismissible = dismiss.is_some();
                this.child(canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |_, hitbox, window, _| {
                        listen_for_drag(
                            hitbox,
                            Vec::new(),
                            DragInput::TouchAndMouse,
                            drag,
                            move |update, window, cx| {
                                let dy = update.offset.y.as_f32();
                                let dismissed = state.update(cx, |state, _| match update.phase {
                                    DragPhase::Start => {
                                        state.dragging = true;
                                        state.drag_from = state.offset.value();
                                        state.offset.follow(state.drag_from, 0.0);
                                        false
                                    }
                                    DragPhase::Move => {
                                        let mut next = state.drag_from + dy;
                                        // Above its resting place the sheet resists.
                                        if next < 0.0 {
                                            next = -(-next).powf(0.6);
                                        }
                                        state.offset.follow(next, update.velocity.y);
                                        false
                                    }
                                    DragPhase::End => {
                                        state.dragging = false;
                                        let height = state.height.unwrap_or(400.0);
                                        // Without on_dismiss the parent can't close it, so it stays.
                                        let close = dismissible
                                            && (update.velocity.y > FLING
                                                || (state.offset.value() > height * 0.4
                                                    && update.velocity.y > -FLING));
                                        let target = if close { height + 8.0 } else { 0.0 };
                                        state.offset.release(target, update.velocity.y);
                                        close
                                    }
                                });
                                if dismissed {
                                    if let Some(dismiss) = dismiss.as_ref() {
                                        dismiss(window, cx);
                                    }
                                }
                                window.refresh();
                            },
                            window,
                        );
                    },
                )
                .absolute()
                .inset_0())
            });

        let measure = {
            let state = state.clone();
            canvas(
                |_, _, _| {},
                move |bounds: Bounds<Pixels>, _, _, cx| {
                    let height = bounds.size.height.as_f32();
                    state.update(cx, |state, _| state.height = Some(height));
                },
            )
            .absolute()
            .inset_0()
        };

        let focus = modal_focus((self.id.clone(), "focus"), open, window, cx);
        let layer = div()
            .id("bottom-sheet-layer")
            .track_focus(&focus)
            .w(viewport.width)
            .h(viewport.height)
            .relative()
            .font_family(text::FONT)
            .child(
                div()
                    .id("bottom-sheet-scrim")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(scrim(dim))
                    .when_some(dismiss.clone().filter(|_| open), |this, dismiss| {
                        this.on_click(move |_, window, cx| dismiss(window, cx))
                    }),
            )
            .child(
                div()
                    .id("bottom-sheet")
                    .occlude()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(-offset.max(0.0)))
                    .max_h(viewport.height - safe_area(window, cx).top - px(48.0))
                    // Pulled above its resting place, it stretches rather than leaving a gap.
                    .pb(bottom + px((-offset).max(0.0)))
                    .rounded_t(px(shape::SHEET_RADIUS))
                    .bg(c.surface_container_low)
                    .flex()
                    .flex_col()
                    .child(measure)
                    .child(header)
                    .child(
                        div()
                            .id("bottom-sheet-content")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(16.0))
                            .pb(px(16.0))
                            .children(self.content),
                    ),
            )
            // Closing, it no longer answers taps.
            .when(!open, |this| this.child(div().id("bottom-sheet-closing").absolute().inset_0().occlude()));

        let layer = on_back(layer, dismiss.filter(|_| open));
        div().id(self.id).child(deferred(anchored().position(point(px(0.0), px(0.0))).child(layer)).with_priority(2))
    }
}
