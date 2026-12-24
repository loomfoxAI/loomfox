use std::rc::Rc;

use gpui::{anchored, deferred, div, point, prelude::*, px, App, ElementId, FontWeight, SharedString, Window};

use crate::ios::kit::{clock, grouped_surface, pressed, scrim, system, text, Motion};
use crate::theme::{mark_overlay, ActiveTheme};

type Handler = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

struct Action {
    label: SharedString,
    destructive: bool,
    handler: Handler,
}

struct ActionSheetState {
    shown: Motion,
    was_open: bool,
}

/// A set of choices that slides up from the bottom, like UIAlertController's action sheet:
/// an optional title and message, the actions, and Cancel on its own below them. Choosing an
/// action runs it and then `on_dismiss`; Cancel and tapping outside only dismiss.
#[derive(IntoElement)]
pub struct ActionSheet {
    id: ElementId,
    open: bool,
    title: Option<SharedString>,
    message: Option<SharedString>,
    actions: Vec<Action>,
    cancel: SharedString,
    on_dismiss: Option<Handler>,
}

impl ActionSheet {
    pub fn new(id: impl Into<ElementId>, open: bool) -> Self {
        Self {
            id: id.into(),
            open,
            title: None,
            message: None,
            actions: Vec::new(),
            cancel: "Cancel".into(),
            on_dismiss: None,
        }
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn message(mut self, message: impl Into<SharedString>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn action(mut self, label: impl Into<SharedString>, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.actions.push(Action { label: label.into(), destructive: false, handler: Rc::new(handler) });
        self
    }

    /// An action in red, for things that delete or discard.
    pub fn destructive_action(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push(Action { label: label.into(), destructive: true, handler: Rc::new(handler) });
        self
    }

    /// The Cancel button's label.
    pub fn cancel_label(mut self, label: impl Into<SharedString>) -> Self {
        self.cancel = label.into();
        self
    }

    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ActionSheet {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = self.open;
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| ActionSheetState {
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
        let bottom = crate::ios::kit::safe_area(window, cx).bottom.max(px(8.0));
        let surface = grouped_surface(theme);
        let press = pressed(theme);
        let dismiss = self.on_dismiss.clone();
        let count = self.actions.len();
        let has_heading = self.title.is_some() || self.message.is_some();

        // Loomfox: noted for the Simulator screen tests.
        if moving {
            crate::probe::moving();
        }
        if let Some(text) = &self.title {
            crate::probe::say(text);
        }
        if let Some(text) = &self.message {
            crate::probe::say(text);
        }
        let button = |id: ElementId, label: SharedString, color, bold: bool, handler: Handler| {
            crate::probe::say(&label);
            let probe = crate::probe::target(|| format!("action-{label}"));
            div()
                .id(id)
                .h(px(57.0))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(text::TITLE3))
                .text_color(color)
                .when(bold, |this| this.font_weight(FontWeight::SEMIBOLD))
                .active(move |style| style.bg(press))
                .child(label)
                .children(probe)
                .on_click(move |_, window, cx| handler(window, cx))
        };
        let close = {
            let dismiss = dismiss.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                if let Some(dismiss) = dismiss.as_ref() {
                    dismiss(window, cx)
                }
            }) as Handler
        };

        let heading = has_heading.then(|| {
            div()
                .w_full()
                .px(px(16.0))
                .py(px(14.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .text_center()
                .text_color(theme.muted_foreground)
                .children(self.title.map(|title| {
                    div().text_size(px(text::FOOTNOTE)).font_weight(FontWeight::SEMIBOLD).child(title)
                }))
                .children(self.message.map(|message| div().text_size(px(text::FOOTNOTE)).child(message)))
        });

        let actions = self.actions.into_iter().enumerate().map(|(ix, action)| {
            let close = close.clone();
            let run = action.handler.clone();
            let color = if action.destructive { system::red() } else { system::tint() };
            div()
                .w_full()
                .when(ix > 0 || has_heading, |this| this.border_t(px(0.5)).border_color(theme.border))
                .child(button(
                    ElementId::NamedInteger("action".into(), ix as u64),
                    action.label,
                    color,
                    false,
                    Rc::new(move |window, cx| {
                        run(window, cx);
                        close(window, cx);
                    }),
                ))
        });

        let panel = div()
            .w_full()
            .px(px(8.0))
            .pb(bottom)
            .flex()
            .flex_col()
            .gap(px(8.0))
            // Slides up from below the screen.
            .relative()
            .top(px((1.0 - shown) * 420.0))
            .when(count > 0 || has_heading, |this| {
                this.child(
                    div()
                        .id("action-sheet-group")
                        .occlude()
                        .w_full()
                        .rounded(px(14.0))
                        .overflow_hidden()
                        .bg(surface)
                        .flex()
                        .flex_col()
                        .children(heading)
                        .children(actions),
                )
            })
            .child(
                div().id("action-sheet-cancel").occlude().w_full().rounded(px(14.0)).overflow_hidden().bg(surface).child(
                    button("cancel".into(), self.cancel, system::tint(), true, close.clone()),
                ),
            );

        let layer = div()
            .w(viewport.width)
            .h(viewport.height)
            .relative()
            .flex()
            .flex_col()
            .justify_end()
            .child(
                div()
                    .id("action-sheet-scrim")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(scrim(shown))
                    .on_click(move |_, window, cx| close(window, cx)),
            )
            .child(panel);

        div().id(self.id).child(deferred(anchored().position(point(px(0.0), px(0.0))).child(layer)).with_priority(2))
    }
}
