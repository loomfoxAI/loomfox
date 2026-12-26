use std::rc::Rc;

use gpui::{canvas, div, prelude::*, px, AnyElement, App, ElementId, Hsla, ScrollHandle, SharedString, Window};

use crate::android::kit::{colors, safe_area, text, TypeScale};
use crate::icons::icon;

type Handler = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

const SMALL_HEIGHT: f32 = 64.0;
/// The large bar: a 56dp row of buttons, then the title row (44 + 8 + 12).
const LARGE_HEIGHT: f32 = 120.0;

struct Action {
    id: ElementId,
    icon: &'static [u8],
    handler: Handler,
}

enum Trailing {
    Button(Action),
    Element(AnyElement),
}

/// The bar at the top of a screen: a navigation button, the title and up to a few actions.
///
/// Given content with `child`, it becomes the whole screen: the content scrolls under the bar, and
/// a `large` title starts big under the buttons and shrinks into the bar as the page scrolls. Without
/// content it is just the 64dp bar, to put at the top of your own column.
#[derive(IntoElement)]
pub struct TopAppBar {
    id: ElementId,
    title: SharedString,
    large: bool,
    navigation: Option<Action>,
    actions: Vec<Trailing>,
    content: Vec<AnyElement>,
    // Loomfox: the boards' titles are bold.
    weight: gpui::FontWeight,
    // Loomfox: an element in the navigation button's place (the company pill).
    lead: Option<AnyElement>,
}

impl TopAppBar {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            large: false,
            navigation: None,
            actions: Vec::new(),
            content: Vec::new(),
            weight: gpui::FontWeight::NORMAL,
            lead: None,
        }
    }

    /// The title's weight (Loomfox's boards set their titles bold).
    pub fn title_weight(mut self, weight: gpui::FontWeight) -> Self {
        self.weight = weight;
        self
    }

    /// Opens with a 36dp title under the buttons that shrinks into the bar as the content scrolls.
    pub fn large(mut self, large: bool) -> Self {
        self.large = large;
        self
    }

    /// An element where the navigation button goes, for a page with no way back (Loomfox's
    /// company pill).
    pub fn lead(mut self, lead: impl IntoElement) -> Self {
        self.lead = Some(lead.into_any_element());
        self
    }

    /// The button before the title, usually `symbols::ARROW_BACK`.
    pub fn navigation(mut self, icon: &'static [u8], handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.navigation = Some(Action { id: "app-bar-navigation".into(), icon, handler: Rc::new(handler) });
        self
    }

    /// An icon button at the end of the bar, such as search.
    pub fn action(
        mut self,
        id: impl Into<ElementId>,
        icon: &'static [u8],
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push(Trailing::Button(Action { id: id.into(), icon, handler: Rc::new(handler) }));
        self
    }

    /// Your own element at the end of the bar, 48dp wide: an [`icon_button`] wrapped in a menu or
    /// a tooltip, for example.
    pub fn action_element(mut self, element: impl IntoElement) -> Self {
        self.actions.push(Trailing::Element(element.into_any_element()));
        self
    }

    /// Content that scrolls under the bar.
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.content.push(child.into_any_element());
        self
    }
}

/// A standard icon button: a 24dp icon in a 48dp target, with a round 40dp hover and press layer.
pub fn icon_button(
    id: impl Into<ElementId>,
    data: &'static [u8],
    color: Hsla,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    let group: SharedString = format!("android-icon-button-{id:?}").into();
    // Loomfox: noted for the emulator screen tests (debug builds only, see probe.rs).
    let probe = crate::probe::target(|| id.to_string());
    div()
        .relative()
        .children(probe)
        .id(id)
        .group(group.clone())
        .flex_none()
        .size(px(48.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(
            div()
                .id("layer")
                .size(px(40.0))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .group_hover(group.clone(), |s| s.bg(color.opacity(0.08)))
                .group_active(group, |s| s.bg(color.opacity(0.10)))
                .child(icon(data).size(px(24.0)).text_color(color)),
        )
        .on_click(move |_, window, cx| handler(window, cx))
}

impl RenderOnce for TopAppBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Loomfox: noted for the emulator screen tests (debug builds only, see probe.rs).
        crate::probe::say(&self.title);
        let c = colors(cx);
        let top = safe_area(window, cx).top;
        let page = !self.content.is_empty();
        let large = self.large && page;
        let scroll = window
            .use_keyed_state((self.id.clone(), "scroll"), cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();

        // 0 while expanded, 1 once the title has shrunk into the bar.
        let collapse = if large {
            ((-scroll.offset().y).as_f32() / (LARGE_HEIGHT - SMALL_HEIGHT)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let height = SMALL_HEIGHT + (LARGE_HEIGHT - SMALL_HEIGHT) * (1.0 - collapse);
        let lerp = |a: f32, b: f32| a + (b - a) * collapse;
        let (size, line_height) = (
            lerp(text::DISPLAY_SMALL.0, text::TITLE_LARGE.0),
            lerp(text::DISPLAY_SMALL.1, text::TITLE_LARGE.1),
        );
        let title_left = lerp(16.0, if self.navigation.is_some() { 56.0 } else { 16.0 });
        let title_top = lerp(64.0, (SMALL_HEIGHT - text::TITLE_LARGE.1) / 2.0);
        let title_right = lerp(16.0, 4.0 + 48.0 * self.actions.len() as f32 + 4.0);
        // A lead (a company pill, a back link) owns the bar's left: the title fades out before it
        // would shrink under it.
        let title_opacity = if self.lead.is_some() { (1.0 - collapse * 1.6).max(0.0) } else { 1.0 };

        let bar = div()
            .flex_none()
            .w_full()
            .pt(top)
            .bg(c.surface_container)
            .font_family(text::FONT)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(height))
                    .child(
                        div()
                            .absolute()
                            .left(px(title_left))
                            .right(px(title_right))
                            .top(px(title_top))
                            .type_scale((size, line_height))
                            .opacity(title_opacity)
                            .font_weight(self.weight)
                            .text_color(c.on_surface)
                            .truncate()
                            .child(self.title),
                    )
                    .child(
                        // Buttons sit on the 64dp bar's center line, 4dp from the edges.
                        div()
                            .absolute()
                            .top(px(8.0))
                            .left(px(4.0))
                            .right(px(4.0))
                            .flex()
                            .items_center()
                            .children(self.navigation.map(|nav| {
                                let handler = nav.handler;
                                icon_button(nav.id, nav.icon, c.on_surface, move |window, cx| handler(window, cx))
                            }))
                            .children(self.lead.map(|lead| div().pl(px(12.0)).child(lead)))
                            .child(div().flex_1())
                            .children(self.actions.into_iter().map(|action| match action {
                                Trailing::Button(action) => {
                                    let handler = action.handler;
                                    icon_button(action.id, action.icon, c.on_surface_variant, move |window, cx| {
                                        handler(window, cx)
                                    })
                                    .into_any_element()
                                }
                                Trailing::Element(element) => element,
                            })),
                    ),
            );

        if !page {
            return div().id(self.id).child(bar);
        }

        let content_top = top.as_f32() + if large { LARGE_HEIGHT } else { SMALL_HEIGHT };
        // Pad for the gesture bar only when the page reaches the bottom of the screen: above a
        // navigation bar, the navigation bar does that. Measured each frame, so it follows layout.
        let at_bottom = window.use_keyed_state((self.id.clone(), "at-bottom"), cx, |_, _| true);
        let bottom = if *at_bottom.read(cx) { safe_area(window, cx).bottom } else { px(0.0) };
        let measure = canvas(|_, _, _| {}, move |bounds, _, window, cx| {
            let reaches = bounds.bottom() >= window.viewport_size().height - px(1.0);
            if *at_bottom.read(cx) != reaches {
                at_bottom.update(cx, |at_bottom, _| *at_bottom = reaches);
                window.refresh();
            }
        })
        .absolute()
        .inset_0();
        div()
            .id(self.id)
            .relative()
            .size_full()
            .bg(c.surface_container)
            .child(
                div()
                    .id("app-bar-content")
                    .size_full()
                    .overflow_y_scroll()
                    // Scrolling redraws the view, which shrinks the title.
                    .track_scroll(&scroll)
                    .pt(px(content_top))
                    .pb(bottom)
                    .children(self.content),
            )
            .child(measure)
            .child(
                div()
                    .id("app-bar")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    // Taps on the bar stay on it; scrolls still move the page under it.
                    .block_mouse_except_scroll()
                    .child(bar),
            )
    }
}

/// The page color behind lists and app bars, for screens that build their own layout.
pub fn page_background(cx: &App) -> Hsla {
    colors(cx).surface_container
}
