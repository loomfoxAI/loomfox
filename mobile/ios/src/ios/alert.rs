use std::rc::Rc;

use gpui::{anchored, deferred, div, point, prelude::*, px, App, ElementId, FontWeight, SharedString, Window};

use crate::ios::kit::{clock, grouped_surface, pressed, system, text, Motion};
use crate::theme::{mark_overlay, ActiveTheme};

type Handler = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// What an [`Alert`] button does, which sets its look.
#[derive(Clone, Copy, PartialEq)]
pub enum AlertRole {
    Default,
    /// Bold; there is at most one, and it goes last (or left of a pair, as iOS does).
    Cancel,
    /// Red, for actions that delete or discard.
    Destructive,
}

struct AlertButton {
    label: SharedString,
    role: AlertRole,
    handler: Option<Handler>,
}

struct AlertState {
    shown: Motion,
    was_open: bool,
}

/// UIAlertController's alert: a small card in the middle of a dimmed screen with a title, a
/// message and one to a few buttons. Two buttons sit side by side; more stack. Every button
/// closes the alert through `on_dismiss` after running its own handler.
#[derive(IntoElement)]
pub struct Alert {
    id: ElementId,
    open: bool,
    title: SharedString,
    message: Option<SharedString>,
    buttons: Vec<AlertButton>,
    on_dismiss: Option<Handler>,
}

impl Alert {
    pub fn new(id: impl Into<ElementId>, open: bool, title: impl Into<SharedString>) -> Self {
        Self { id: id.into(), open, title: title.into(), message: None, buttons: Vec::new(), on_dismiss: None }
    }

    pub fn message(mut self, message: impl Into<SharedString>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn button(
        mut self,
        label: impl Into<SharedString>,
        role: AlertRole,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.buttons.push(AlertButton { label: label.into(), role, handler: Some(Rc::new(handler)) });
        self
    }

    /// A Cancel button that only closes the alert.
    pub fn cancel(mut self, label: impl Into<SharedString>) -> Self {
        self.buttons.push(AlertButton { label: label.into(), role: AlertRole::Cancel, handler: None });
        self
    }

    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Alert {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = self.open;
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| AlertState {
            shown: Motion::new(0.0),
            was_open: false,
        });
        let now = clock(cx);
        let (shown, moving) = state.update(cx, |state, _| {
            if open != state.was_open {
                state.shown.animate_to(if open { 1.0 } else { 0.0 });
                state.was_open = open;
            }
            let moving = state.shown.tick(now);
            (state.shown.value(), moving)
        });
        if moving {
            window.request_animation_frame();
        }
        if !open && !moving && shown < 0.01 {
            return div().id(self.id);
        }
        mark_overlay(cx);

        let theme = cx.theme();
        let viewport = window.viewport_size();
        let surface = grouped_surface(theme);
        let separator = theme.border;
        let press = pressed(theme);
        let dismiss = self.on_dismiss.clone();

        // iOS puts Cancel on the left of a pair and last in a stack.
        let mut buttons = self.buttons;
        let side_by_side = buttons.len() == 2;
        if let Some(ix) = buttons.iter().position(|b| b.role == AlertRole::Cancel) {
            let cancel = buttons.remove(ix);
            if side_by_side {
                buttons.insert(0, cancel);
            } else {
                buttons.push(cancel);
            }
        }
        let count = buttons.len();
        // Loomfox: noted for the Simulator screen tests.
        if moving {
            crate::probe::moving();
        }
        crate::probe::say(&self.title);
        if let Some(message) = &self.message {
            crate::probe::say(message);
        }
        let buttons = buttons.into_iter().enumerate().map(|(ix, button)| {
            crate::probe::say(&button.label);
            let probe = crate::probe::target(|| format!("alert-{}", button.label));
            let dismiss = dismiss.clone();
            let color = if button.role == AlertRole::Destructive { system::red() } else { system::tint() };
            let handler = button.handler.clone();
            div()
                .id(ix)
                .h(px(44.0))
                .flex()
                .items_center()
                .justify_center()
                .when(side_by_side, |this| this.flex_1())
                .when(!side_by_side, |this| this.w_full())
                .when(ix > 0, |this| {
                    if side_by_side {
                        this.border_l(px(0.5)).border_color(separator)
                    } else {
                        this.border_t(px(0.5)).border_color(separator)
                    }
                })
                .cursor_pointer()
                .active(move |style| style.bg(press))
                .text_size(px(text::BODY))
                .text_color(color)
                .when(button.role == AlertRole::Cancel, |this| this.font_weight(FontWeight::SEMIBOLD))
                .child(button.label)
                .children(probe)
                .on_click(move |_, window, cx| {
                    if let Some(handler) = &handler {
                        handler(window, cx);
                    }
                    if let Some(dismiss) = &dismiss {
                        dismiss(window, cx);
                    }
                })
        });

        // Zooms in from 1.1 as it fades in, like UIAlertController.
        let scale = 1.0 + 0.1 * (1.0 - shown);
        let width = 270.0 * scale;
        let card = div()
            .id("alert-card")
            .occlude()
            .w(px(width))
            .rounded(px(14.0))
            .overflow_hidden()
            .bg(surface)
            .opacity(shown.clamp(0.0, 1.0))
            .text_color(theme.foreground)
            .child(
                div()
                    .px(px(16.0))
                    .pt(px(19.0))
                    .pb(px(17.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .text_center()
                    .child(div().text_size(px(text::BODY)).font_weight(FontWeight::SEMIBOLD).child(self.title))
                    .children(self.message.map(|message| {
                        div().text_size(px(text::FOOTNOTE)).line_height(px(18.0)).child(message)
                    })),
            )
            .when(count > 0, |this| {
                this.child(
                    div()
                        .flex()
                        .when(!side_by_side, |this| this.flex_col())
                        .border_t(px(0.5))
                        .border_color(separator)
                        .children(buttons),
                )
            });

        let layer = div()
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(0.2 * shown.clamp(0.0, 1.0)))
            .child(div().id("alert-scrim").absolute().inset_0().occlude())
            .child(card);

        div().id(self.id).child(deferred(anchored().position(point(px(0.0), px(0.0))).child(layer)).with_priority(2))
    }
}
