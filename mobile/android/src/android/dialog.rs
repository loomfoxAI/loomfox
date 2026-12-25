use std::rc::Rc;

use gpui::{
    anchored, deferred, div, point, prelude::*, px, AnyElement, App, ElementId, Pixels, SharedString, Window,
};

use crate::android::kit::{
    clock, colors, modal_focus, on_back, scrim, shape, text, text_button, Motion, TypeScale, SPRING,
};
use crate::icons::icon;
use crate::theme::mark_overlay;

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

struct DialogState {
    /// 0 closed, 100 open: Motion settles within half a unit, so a 0 to 1 range would snap halfway.
    shown: Motion,
    was_open: bool,
}

/// A basic dialog, only for decisions that must interrupt: an optional icon, a centered headline,
/// supporting text and text buttons. Put the safe choice first; it sits on the left. Tapping
/// outside or pressing Back calls `on_dismiss`. The parent owns `open`.
#[derive(IntoElement)]
pub struct Dialog {
    id: ElementId,
    open: bool,
    icon: Option<&'static [u8]>,
    headline: Option<SharedString>,
    body: Option<SharedString>,
    actions: Vec<(SharedString, Handler, bool)>,
    on_dismiss: Option<Handler>,
}

impl Dialog {
    pub fn new(id: impl Into<ElementId>, open: bool) -> Self {
        Self { id: id.into(), open, icon: None, headline: None, body: None, actions: Vec::new(), on_dismiss: None }
    }

    /// A 24dp icon above the headline, such as `symbols::DELETE`.
    pub fn icon(mut self, icon: &'static [u8]) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn headline(mut self, headline: impl Into<SharedString>) -> Self {
        self.headline = Some(headline.into());
        self
    }

    pub fn body(mut self, body: impl Into<SharedString>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// A text button at the bottom right. Add the safe choice (Cancel) first.
    pub fn action(mut self, label: impl Into<SharedString>, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.actions.push((label.into(), Rc::new(handler), false));
        self
    }

    /// A text button in the error colour, for a choice that erases something for good.
    pub fn destructive_action(mut self, label: impl Into<SharedString>, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.actions.push((label.into(), Rc::new(handler), true));
        self
    }

    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Dialog {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        // Loomfox: noted for the emulator screen tests (debug builds only, see probe.rs).
        if self.open {
            self.headline.iter().chain(self.body.iter()).for_each(crate::probe::say);
        }
        let surface = DialogSurface::new(self.id, self.open).width(px(312.0));
        let surface = match self.on_dismiss {
            Some(dismiss) => surface.on_dismiss(move |window, cx| dismiss(window, cx)),
            None => surface,
        };
        surface
            .child(
                div()
                    .pt(px(24.0))
                    .px(px(24.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(16.0))
                    .children(self.icon.map(|data| icon(data).size(px(24.0)).text_color(c.secondary)))
                    .children(self.headline.map(|headline| {
                        div()
                            .w_full()
                            .type_scale(text::HEADLINE_SMALL)
                            .text_color(c.on_surface)
                            .text_center()
                            .child(headline)
                    }))
                    .children(self.body.map(|body| {
                        div().w_full().type_scale(text::BODY_MEDIUM).text_color(c.on_surface_variant).child(body)
                    })),
            )
            .child(DialogActions(self.actions))
    }
}

/// The row of text buttons at the bottom right of a dialog, in the order given.
pub fn dialog_actions<F: Fn(&mut Window, &mut App) + 'static>(
    actions: impl IntoIterator<Item = (SharedString, F)>,
) -> impl IntoElement {
    DialogActions(actions.into_iter().map(|(label, handler)| (label, Rc::new(handler) as Handler, false)).collect())
}

#[derive(IntoElement)]
// Loomfox: each action says whether it is destructive (drawn in the error colour).
struct DialogActions(Vec<(SharedString, Handler, bool)>);

impl RenderOnce for DialogActions {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        div()
            .pt(px(20.0))
            .pr(px(24.0))
            .pb(px(20.0))
            .pl(px(8.0))
            .flex()
            .justify_end()
            .gap(px(8.0))
            .children(self.0.into_iter().enumerate().map(move |(ix, (label, handler, destructive))| {
                text_button(("dialog-action", ix), label, if destructive { c.error } else { c.primary }, move |window, cx| handler(window, cx))
            }))
    }
}

/// The modal surface every Android dialog is drawn on: the scrim, a 28dp-cornered panel in the
/// middle of the screen that rises in as it fades, Back and outside taps calling `on_dismiss`, and
/// a closing panel that no longer answers taps. Fill it with `child`. The parent owns `open`.
/// [`Dialog`], the date picker and the time picker are built on it.
#[derive(IntoElement)]
pub struct DialogSurface {
    id: ElementId,
    open: bool,
    width: Pixels,
    children: Vec<AnyElement>,
    on_dismiss: Option<Handler>,
}

impl DialogSurface {
    pub fn new(id: impl Into<ElementId>, open: bool) -> Self {
        Self { id: id.into(), open, width: px(312.0), children: Vec::new(), on_dismiss: None }
    }

    /// The panel's width; it never comes closer than 24dp to the screen's sides.
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for DialogSurface {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for DialogSurface {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| DialogState {
            shown: Motion::new(0.0),
            was_open: false,
        });
        let now = clock(cx);
        let open = self.open;
        let (shown, moving) = state.update(cx, |state, _| {
            if open != state.was_open {
                state.shown.animate_with(if open { 100.0 } else { 0.0 }, SPRING);
            }
            state.was_open = open;
            let moving = state.shown.tick(now);
            (state.shown.value().clamp(0.0, 100.0) / 100.0, moving)
        });
        if moving {
            window.request_animation_frame();
        }
        if !open && shown < 0.01 && !moving {
            return div().id(self.id);
        }
        mark_overlay(cx);
        // Loomfox: noted for the emulator screen tests (debug builds only, see probe.rs).
        if moving {
            crate::probe::moving();
        }

        let c = colors(cx);
        let viewport = window.viewport_size();
        let dismiss = self.on_dismiss.clone();

        let panel = div()
            .id("dialog-panel")
            .occlude()
            .w(self.width)
            .max_w(viewport.width - px(48.0))
            // Rises a little as it fades in.
            .mt(px((1.0 - shown) * 24.0))
            .opacity(shown)
            .rounded(px(shape::DIALOG_RADIUS))
            .bg(c.surface_container_high)
            .flex()
            .flex_col()
            .children(self.children);

        let focus = modal_focus((self.id.clone(), "focus"), open, window, cx);
        let layer = div()
            .id("dialog-layer")
            .track_focus(&focus)
            .w(viewport.width)
            .h(viewport.height)
            .relative()
            .font_family(text::FONT)
            .child(
                div()
                    .id("dialog-scrim")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(scrim(shown))
                    .when_some(dismiss.clone().filter(|_| open), |this, dismiss| {
                        this.on_click(move |_, window, cx| dismiss(window, cx))
                    }),
            )
            .child(div().absolute().inset_0().flex().items_center().justify_center().child(panel))
            // Closing, its buttons no longer answer, so a second tap can't run an action twice.
            .when(!open, |this| this.child(div().id("dialog-closing").absolute().inset_0().occlude()));

        let layer = on_back(layer, dismiss.filter(|_| open));
        div().id(self.id).child(deferred(anchored().position(point(px(0.0), px(0.0))).child(layer)).with_priority(2))
    }
}
