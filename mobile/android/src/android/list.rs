use std::rc::Rc;

use gpui::{div, prelude::*, px, AnyElement, App, ElementId, FontWeight, Pixels, SharedString, Window};

use crate::android::kit::{colors, group_corners, shape, text, Colors, TypeScale};
use crate::icons::icon;

type Handler = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// Something that can be a row of a [`ListGroup`]: it takes the corners its place in the group
/// gives it (large outside the group, small between rows).
pub trait GroupRow {
    fn into_group_row(self, index: usize, count: usize) -> AnyElement;
}

/// A settings-style list: groups of rows on the page, 16dp apart, with a 16dp margin.
#[derive(IntoElement, Default)]
pub struct List {
    groups: Vec<ListGroup>,
}

impl List {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn group(mut self, group: ListGroup) -> Self {
        self.groups.push(group);
        self
    }
}

impl RenderOnce for List {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .px(px(16.0))
            .pt(px(8.0))
            .pb(px(16.0))
            .children(self.groups)
    }
}

/// Rows joined 2dp apart, with 20dp corners outside the group and 4dp corners between rows, as in
/// Android's own Settings. The page shows through the gaps; there are no dividers.
#[derive(IntoElement, Default)]
pub struct ListGroup {
    rows: Vec<Box<dyn FnOnce(usize, usize) -> AnyElement>>,
}

impl ListGroup {
    pub fn new() -> Self {
        Self::default()
    }

    /// A [`ListItem`], or any other [`GroupRow`] such as a swipe-to-dismiss row.
    pub fn item(mut self, row: impl GroupRow + 'static) -> Self {
        self.rows.push(Box::new(move |index, count| row.into_group_row(index, count)));
        self
    }
}

impl RenderOnce for ListGroup {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let count = self.rows.len();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(shape::ROW_GAP))
            .children(self.rows.into_iter().enumerate().map(|(index, row)| row(index, count)))
    }
}

enum Leading {
    None,
    Icon(&'static [u8]),
    Avatar(SharedString),
}

enum Trailing {
    None,
    Text(SharedString),
    Element(AnyElement),
}

/// One row: an optional icon or avatar, a label with supporting text under it, and an optional
/// trailing value or control such as an `android::switch::Switch`. There is no chevron.
pub struct ListItem {
    id: ElementId,
    label: SharedString,
    supporting: Option<SharedString>,
    leading: Leading,
    trailing: Trailing,
    selected: bool,
    disabled: bool,
    on_click: Option<Handler>,
}

impl ListItem {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            supporting: None,
            leading: Leading::None,
            trailing: Trailing::None,
            selected: false,
            disabled: false,
            on_click: None,
        }
    }

    /// A second line under the label, such as the setting's current value.
    pub fn supporting(mut self, text: impl Into<SharedString>) -> Self {
        self.supporting = Some(text.into());
        self
    }

    /// A 20dp icon before the label, such as one of `android::kit::symbols`.
    pub fn icon(mut self, icon: &'static [u8]) -> Self {
        self.leading = Leading::Icon(icon);
        self
    }

    /// A round 40dp avatar with an initial, for people and accounts.
    pub fn avatar(mut self, initial: impl Into<SharedString>) -> Self {
        self.leading = Leading::Avatar(initial.into());
        self
    }

    /// A short value at the end of the row, such as a time.
    pub fn trailing_text(mut self, text: impl Into<SharedString>) -> Self {
        self.trailing = Trailing::Text(text.into());
        self
    }

    /// A control at the end of the row, such as a switch.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Trailing::Element(element.into_any_element());
        self
    }

    /// Fills the row with the secondary container color, for the page's main switch.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// The row with explicit corners: top-left, top-right, bottom-right, bottom-left.
    pub fn render_with_corners(self, corners: [Pixels; 4], pressed: [Pixels; 4], cx: &App) -> gpui::Stateful<gpui::Div> {
        let c = colors(cx);
        let (fill, label_color) = if self.selected {
            (c.secondary_container, c.on_secondary_container)
        } else {
            (c.surface, c.on_surface)
        };
        let layer = if self.selected { c.on_secondary_container } else { c.on_surface };
        let interactive = self.on_click.is_some() && !self.disabled;
        let [tl, tr, br, bl] = corners;
        let [ptl, ptr, pbr, pbl] = pressed;

        let leading = match self.leading {
            Leading::None => None,
            Leading::Icon(data) => Some(
                div()
                    .flex_none()
                    .w(px(20.0))
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .child(icon(data).size(px(20.0)).text_color(c.on_surface_variant))
                    .into_any_element(),
            ),
            Leading::Avatar(initial) => Some(avatar(initial, &c).into_any_element()),
        };
        let trailing = match self.trailing {
            Trailing::None => None,
            Trailing::Text(value) => Some(
                div()
                    .flex_none()
                    .type_scale(text::LABEL_LARGE)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c.on_surface_variant)
                    .child(value)
                    .into_any_element(),
            ),
            Trailing::Element(element) => Some(div().flex_none().child(element).into_any_element()),
        };

        div()
            .id(self.id)
            .w_full()
            .min_h(px(48.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .py(px(10.0))
            .px(px(16.0))
            .font_family(text::FONT)
            .rounded_tl(tl)
            .rounded_tr(tr)
            .rounded_br(br)
            .rounded_bl(bl)
            .bg(fill)
            .when(self.disabled, |this| this.opacity(0.38))
            .when(interactive, |this| {
                this.cursor_pointer()
                    .hover(|s| s.bg(Colors::layered(fill, layer, 0.08)))
                    .active(|s| {
                        // Pressed rows round their inner corners, the Expressive shape morph.
                        s.bg(Colors::layered(fill, layer, 0.10))
                            .rounded_tl(ptl)
                            .rounded_tr(ptr)
                            .rounded_br(pbr)
                            .rounded_bl(pbl)
                    })
            })
            .children(leading)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(32.0))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(
                        div()
                            .type_scale(text::BODY_LARGE)
                            .text_color(label_color)
                            .truncate()
                            .child(self.label),
                    )
                    .children(self.supporting.map(|supporting| {
                        div()
                            .type_scale(text::BODY_MEDIUM)
                            .text_color(c.on_surface_variant)
                            .truncate()
                            .child(supporting)
                    })),
            )
            .children(trailing)
            .when_some(self.on_click.filter(|_| interactive), |this, handler| {
                this.on_click(move |_, window, cx| handler(window, cx))
            })
    }
}

impl GroupRow for ListItem {
    fn into_group_row(self, index: usize, count: usize) -> AnyElement {
        let inner = if self.selected { shape::ROW_PRESSED_RADIUS } else { shape::ROW_RADIUS };
        let corners = group_corners(index, count, inner);
        let pressed = group_corners(index, count, shape::ROW_PRESSED_RADIUS);
        RowElement { item: self, corners, pressed }.into_any_element()
    }
}

/// Defers reading the colors to render time.
#[derive(IntoElement)]
struct RowElement {
    item: ListItem,
    corners: [Pixels; 4],
    pressed: [Pixels; 4],
}

impl RenderOnce for RowElement {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.item.render_with_corners(self.corners, self.pressed, cx)
    }
}

/// A round 40dp avatar with an initial on the secondary container color.
pub fn avatar(initial: impl Into<SharedString>, c: &Colors) -> gpui::Div {
    div()
        .flex_none()
        .size(px(40.0))
        .rounded_full()
        .bg(c.secondary_container)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(16.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c.on_secondary_container)
        .child(initial.into())
}
