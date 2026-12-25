use std::rc::Rc;

use gpui::{
    anchored, canvas, deferred, div, point, prelude::*, px, AnyElement, App, Bounds, ElementId, FontWeight,
    SharedString, Size, Window, HitboxBehavior
};

use crate::ios::kit::{
    clock, grouped_surface, listen_for_drag, scrim, system, text, DragInput, DragPhase, DragState, Motion,
    SPRING_BOUNCY,
};
use crate::theme::{mark_overlay, ActiveTheme};

type Handler = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// The heights a [`Sheet`] can rest at, like UISheetPresentationController's detents.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Detent {
    /// About half the screen.
    Medium,
    /// Nearly the whole screen, leaving the status bar and a sliver of the page above.
    Large,
}

struct SheetState {
    offset: Motion,
    was_open: bool,
    drag_from: f32,
}

/// A card that slides up from the bottom over a dimmed page. Drag its handle to move between
/// detents or down to dismiss; tapping the dimmed page dismisses it too. The parent owns `open`
/// and sets it to false in `on_dismiss`.
#[derive(IntoElement)]
pub struct Sheet {
    id: ElementId,
    open: bool,
    detents: Vec<Detent>,
    title: Option<SharedString>,
    leading: Option<(SharedString, Handler)>,
    trailing: Option<(SharedString, Handler)>,
    content: Option<AnyElement>,
    on_dismiss: Option<Handler>,
    haptics: bool,
}

impl Sheet {
    pub fn new(id: impl Into<ElementId>, open: bool) -> Self {
        Self {
            id: id.into(),
            open,
            detents: vec![Detent::Large],
            title: None,
            leading: None,
            trailing: None,
            content: None,
            on_dismiss: None,
            haptics: true,
        }
    }

    /// Where the sheet can rest, in the order it opens to them. The first is where it opens.
    pub fn detents(mut self, detents: impl IntoIterator<Item = Detent>) -> Self {
        self.detents = detents.into_iter().collect();
        if self.detents.is_empty() {
            self.detents.push(Detent::Large);
        }
        self
    }

    /// A centered title in the sheet's header.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// A text button on the left of the header, such as Cancel.
    pub fn leading(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.leading = Some((label.into(), Rc::new(handler)));
        self
    }

    /// A bold text button on the right of the header, such as Done.
    pub fn trailing(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.trailing = Some((label.into(), Rc::new(handler)));
        self
    }

    pub fn child(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }

    /// Plays a light tap when a drag lets the sheet settle on another detent, through
    /// `crate::ui::haptics`. On by default.
    pub fn haptics(mut self, haptics: bool) -> Self {
        self.haptics = haptics;
        self
    }
}

/// The offsets of each detent and of the closed position, measured down from the large detent.
fn offsets(detents: &[Detent], viewport: Size<gpui::Pixels>, top: f32) -> (Vec<f32>, f32, f32) {
    let height = viewport.height.as_f32();
    let large = height - top - 10.0;
    let at = |detent: &Detent| match detent {
        Detent::Large => 0.0,
        Detent::Medium => (large - height * 0.5).max(0.0),
    };
    (detents.iter().map(at).collect(), large + 24.0, large)
}

impl RenderOnce for Sheet {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let viewport = window.viewport_size();
        let top = crate::ios::kit::safe_area(window, cx).top.as_f32();
        let bottom = crate::ios::kit::safe_area(window, cx).bottom;
        let (rests, closed, large_height) = offsets(&self.detents, viewport, top);
        let open_at = rests[0];

        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| SheetState {
            offset: Motion::new(closed),
            was_open: false,
            drag_from: 0.0,
        });
        let drag = window.use_keyed_state((self.id.clone(), "drag"), cx, |_, _| DragState::default());
        let now = clock(cx);
        let open = self.open;
        let (offset, moving) = state.update(cx, |state, _| {
            if open && !state.was_open {
                state.offset.jump(closed);
                state.offset.animate_to(open_at);
            } else if !open && state.was_open {
                state.offset.animate_to(closed);
            } else if !open && state.offset.is_settled() {
                // Resting closed: follow the window's height, which is 0 on the web's first frame.
                state.offset.jump(closed);
            }
            state.was_open = open;
            let moving = state.offset.tick(now);
            (state.offset.value(), moving)
        });
        if moving {
            window.request_animation_frame();
        }
        let showing = open || moving || offset < closed - 1.0;
        if !showing {
            return div().id(self.id);
        }
        mark_overlay(cx);
        // Loomfox: noted for the Simulator screen tests.
        if moving {
            crate::probe::moving();
        }

        let theme = cx.theme();
        let dim = ((closed - offset) / (closed - open_at).max(1.0)).clamp(0.0, 1.0);
        let dismiss = self.on_dismiss.clone();
        let haptics = self.haptics;
        let tint = system::tint();

        let button = |id: &'static str, (label, handler): (SharedString, Handler), bold: bool| {
            div()
                .id(id)
                .h(px(44.0))
                .px(px(16.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(text::BODY))
                .text_color(tint)
                .when(bold, |this| this.font_weight(FontWeight::SEMIBOLD))
                .child(label)
                .on_click(move |_, window, cx| handler(window, cx))
        };
        let has_header = self.title.is_some() || self.leading.is_some() || self.trailing.is_some();
        let (has_leading, has_trailing) = (self.leading.is_some(), self.trailing.is_some());
        let header = div()
            .relative()
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .child(
                // The grabber.
                div().w_full().h(px(16.0)).flex().justify_center().pt(px(5.0)).child(
                    div().w(px(36.0)).h(px(5.0)).rounded_full().bg(theme.muted_foreground.opacity(0.35)),
                ),
            )
            .when(has_header, |this| {
                this.child(
                    div()
                        .relative()
                        .h(px(40.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().children(self.leading.map(|item| button("sheet-leading", item, false))))
                        .child(div().children(self.trailing.map(|item| button("sheet-trailing", item, true))))
                        .children(self.title.map(|title| {
                            div()
                                .absolute()
                                .left(px(96.0))
                                .right(px(96.0))
                                .flex()
                                .justify_center()
                                .text_size(px(text::BODY))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(div().truncate().child(title))
                        })),
                )
            })
            .child({
                // Drags that start on the header move the sheet; the buttons stay buttons.
                let state = state.clone();
                let dismiss = dismiss.clone();
                let rests = rests.clone();
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds: Bounds<gpui::Pixels>, hitbox, window, _| {
                        let button_width = px(96.0);
                        let mut exclude = Vec::new();
                        if has_leading {
                            exclude.push(Bounds::new(bounds.origin, gpui::size(button_width, bounds.size.height)));
                        }
                        if has_trailing {
                            exclude.push(Bounds::new(
                                point(bounds.right() - button_width, bounds.top()),
                                gpui::size(button_width, bounds.size.height),
                            ));
                        }
                        listen_for_drag(
                            hitbox,
                            exclude,
                            DragInput::TouchAndMouse,
                            drag,
                            move |update, window, cx| {
                                let dy = update.offset.y.as_f32();
                                let dismissed = state.update(cx, |state, cx| match update.phase {
                                    DragPhase::Start => {
                                        state.drag_from = state.offset.value();
                                        state.offset.follow(state.drag_from, 0.0);
                                        false
                                    }
                                    DragPhase::Move => {
                                        let mut next = state.drag_from + dy;
                                        // Past the large detent the sheet resists, like a rubber band.
                                        if next < 0.0 {
                                            next = -(-next).powf(0.7);
                                        }
                                        state.offset.follow(next, update.velocity.y);
                                        false
                                    }
                                    DragPhase::End => {
                                        // Aim where the throw would carry it, then pick the nearest rest.
                                        let projected = state.offset.value() + update.velocity.y * 0.2;
                                        let target = rests
                                            .iter()
                                            .copied()
                                            .chain([closed])
                                            .min_by(|a, b| {
                                                (a - projected).abs().total_cmp(&(b - projected).abs())
                                            })
                                            .unwrap_or(open_at);
                                        // The rest the drag started from: a tap when it settles on another.
                                        let from = rests.iter().copied().min_by(|a, b| {
                                            (a - state.drag_from).abs().total_cmp(&(b - state.drag_from).abs())
                                        });
                                        if haptics && target != closed && from.is_some_and(|from| from != target) {
                                            crate::ui::haptics::impact(crate::ui::haptics::Impact::Light, cx);
                                        }
                                        state.offset.animate_with(target, SPRING_BOUNCY);
                                        state.offset.release(target, update.velocity.y);
                                        target == closed
                                    }
                                });
                                if dismissed && let Some(dismiss) = dismiss.as_ref() {
                                    dismiss(window, cx);
                                }
                                window.refresh();
                            },
                            window,
                        );
                    },
                )
                .absolute()
                .inset_0()
            });

        let panel_top = viewport.height.as_f32() - large_height + offset;
        let layer = div()
            .w(viewport.width)
            .h(viewport.height)
            .relative()
            .child(
                div()
                    .id("sheet-scrim")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(scrim(dim))
                    .when_some(dismiss, |this, dismiss| this.on_click(move |_, window, cx| dismiss(window, cx))),
            )
            .child(
                div()
                    .id("sheet-panel")
                    .occlude()
                    .absolute()
                    .left_0()
                    .w_full()
                    .top(px(panel_top))
                    .h(px(large_height + 40.0))
                    .pb(bottom)
                    .rounded_t(px(10.0))
                    .overflow_hidden()
                    .bg(grouped_surface(theme))
                    .text_color(theme.foreground)
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(
                        div()
                            .id("sheet-content")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(self.content),
                    ),
            );

        div().id(self.id).child(deferred(anchored().position(point(px(0.0), px(0.0))).child(layer)).with_priority(2))
    }
}
