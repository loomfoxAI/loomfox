use std::rc::Rc;

use gpui::{
    div, prelude::*, px, AnimationExt, App, ElementId, FontWeight, SharedString, SpringAnimation, SpringConfig,
    Window,
};

use crate::android::kit::{colors, safe_area, text, TypeScale};
use crate::icons::icon;

type SelectHandler = Rc<dyn Fn(&usize, &mut Window, &mut App) + 'static>;

/// The selected pill widens out from the icon's center.
const PILL: SpringConfig = SpringConfig::new(500.0, 40.0, 1.0);

/// One destination: an outlined icon, the filled icon it switches to when selected, a label and an
/// optional badge.
pub struct NavigationItem {
    icon: &'static [u8],
    selected_icon: &'static [u8],
    label: SharedString,
    badge: Option<SharedString>,
}

impl NavigationItem {
    /// `icon` is drawn when the item isn't selected, `selected_icon` (usually the filled symbol) when it is.
    pub fn new(icon: &'static [u8], selected_icon: &'static [u8], label: impl Into<SharedString>) -> Self {
        Self { icon, selected_icon, label: label.into(), badge: None }
    }

    /// A small count on the icon, such as unread messages.
    pub fn badge(mut self, badge: impl Into<SharedString>) -> Self {
        self.badge = Some(badge.into());
        self
    }
}

/// Three to five destinations along the bottom of the screen. The selected one gets its filled icon
/// in a pill. It sits over the gesture bar: put it last in a full-height column. The parent owns
/// `selected` and changes it in `on_select`.
#[derive(IntoElement)]
pub struct NavigationBar {
    id: ElementId,
    items: Vec<NavigationItem>,
    selected: usize,
    on_select: Option<SelectHandler>,
}

impl NavigationBar {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), items: Vec::new(), selected: 0, on_select: None }
    }

    pub fn item(mut self, item: NavigationItem) -> Self {
        self.items.push(item);
        self
    }

    pub fn selected(mut self, index: usize) -> Self {
        self.selected = index;
        self
    }

    pub fn on_select(mut self, handler: impl Fn(&usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for NavigationBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let bottom = safe_area(window, cx).bottom;
        let selected_ix = self.selected;
        let on_select = self.on_select;

        div()
            .id(self.id)
            .flex_none()
            .w_full()
            .pb(bottom)
            .bg(c.surface_container)
            .font_family(text::FONT)
            .child(
                div().h(px(64.0)).flex().children(self.items.into_iter().enumerate().map(|(ix, item)| {
                    let selected = ix == selected_ix;
                    let (fg, layer) = if selected {
                        (c.on_secondary_container, c.on_secondary_container)
                    } else {
                        (c.on_surface_variant, c.on_surface)
                    };
                    let group: SharedString = format!("android-nav-{ix}").into();
                    let on_select = on_select.clone();
                    let pill_fill = c.secondary_container;
                    // Loomfox: noted for the emulator screen tests (debug builds only, see probe.rs).
                    crate::probe::say(&item.label);
                    let probe = crate::probe::target(|| format!("tab-{}", item.label));
                    div()
                        .id(ix)
                        .relative()
                        .children(probe)
                        .group(group.clone())
                        .flex_1()
                        .min_w_0()
                        .py(px(6.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.0))
                        .cursor_pointer()
                        .child(
                            div()
                                .relative()
                                .w(px(56.0))
                                .h(px(32.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    // The selected pill, drawn first so the icon and badge sit on it.
                                    div().absolute().inset_0().with_spring(
                                        ("android-nav-pill", ix),
                                        SpringAnimation::new(PILL).to(selected),
                                        move |this, phase| {
                                            let t = phase.interpolate(0.0, 1.0).max(0.0);
                                            let width = 56.0 * t.min(1.05);
                                            this.child(
                                                div()
                                                    .absolute()
                                                    .top_0()
                                                    .left(px((56.0 - width) / 2.0))
                                                    .w(px(width))
                                                    .h(px(32.0))
                                                    .rounded(px(16.0))
                                                    .bg(pill_fill.opacity(t.min(1.0))),
                                            )
                                        },
                                    ),
                                )
                                .child(
                                    // The hover and press layer covers the pill.
                                    div()
                                        .id("layer")
                                        .absolute()
                                        .inset_0()
                                        .rounded(px(16.0))
                                        .group_hover(group.clone(), |s| s.bg(layer.opacity(0.08)))
                                        .group_active(group, |s| s.bg(layer.opacity(0.10))),
                                )
                                .child(
                                    icon(if selected { item.selected_icon } else { item.icon })
                                        .size(px(24.0))
                                        .text_color(fg),
                                )
                                .children(item.badge.map(|badge| {
                                    div()
                                        .absolute()
                                        .left(px(28.0))
                                        .top(px(2.0))
                                        .min_w(px(16.0))
                                        .h(px(16.0))
                                        .px(px(4.0))
                                        .rounded_full()
                                        // Loomfox: counts are fox orange, like every count in the app.
                                        .bg(c.primary)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .type_scale(text::LABEL_SMALL)
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(c.on_primary)
                                        .child(badge)
                                })),
                        )
                        .child(
                            div()
                                .type_scale(text::LABEL_MEDIUM)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(fg)
                                .truncate()
                                .child(item.label),
                        )
                        .when_some(on_select, |this, handler| {
                            this.on_click(move |_, window, cx| handler(&ix, window, cx))
                        })
                })),
            )
    }
}
