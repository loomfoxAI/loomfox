use std::rc::Rc;

use gpui::{div, prelude::*, px, App, ElementId, FontWeight, Hsla, SharedString, Window};

use crate::icons::icon;
use crate::ios::kit::{bar_background, system};
use crate::theme::ActiveTheme;

type SelectHandler = Rc<dyn Fn(&usize, &mut Window, &mut App) + 'static>;

/// One tab: an icon over a short label, with an optional badge count.
pub struct Tab {
    icon: &'static [u8],
    label: SharedString,
    badge: Option<SharedString>,
}

impl Tab {
    pub fn new(icon: &'static [u8], label: impl Into<SharedString>) -> Self {
        Self { icon, label: label.into(), badge: None }
    }

    /// A red badge on the icon, such as an unread count.
    pub fn badge(mut self, badge: impl Into<SharedString>) -> Self {
        self.badge = Some(badge.into());
        self
    }
}

/// The bar of tabs along the bottom of an iOS app. It sits on top of the home indicator area:
/// put it last in a full-height column. The parent owns `selected` and changes it in `on_select`.
#[derive(IntoElement)]
pub struct TabBar {
    id: ElementId,
    tabs: Vec<Tab>,
    selected: usize,
    tint: Option<Hsla>,
    on_select: Option<SelectHandler>,
}

impl TabBar {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), tabs: Vec::new(), selected: 0, tint: None, on_select: None }
    }

    pub fn tab(mut self, tab: Tab) -> Self {
        self.tabs.push(tab);
        self
    }

    pub fn selected(mut self, index: usize) -> Self {
        self.selected = index;
        self
    }

    /// The selected tab's color. Defaults to iOS system blue.
    pub fn tint(mut self, color: impl Into<Hsla>) -> Self {
        self.tint = Some(color.into());
        self
    }

    pub fn on_select(mut self, handler: impl Fn(&usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for TabBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let tint = self.tint.unwrap_or_else(system::blue);
        let idle = theme.muted_foreground.opacity(0.85);
        // Above the home indicator on iPhones without a home button.
        let bottom = crate::ios::kit::safe_area(window, cx).bottom;

        div()
            .id(self.id)
            .flex_none()
            .w_full()
            .pb(bottom)
            .bg(bar_background(theme))
            .border_t(px(0.5))
            .border_color(theme.border)
            .flex()
            .children(self.tabs.into_iter().enumerate().map(|(ix, tab)| {
                let color = if ix == self.selected { tint } else { idle };
                let handler = self.on_select.clone();
                // Loomfox: noted for the Simulator screen tests, by the tab's first word.
                let probe = crate::probe::target(|| format!("tab-{}", tab.label.split_whitespace().next().unwrap_or_default()));
                div()
                    .id(ix)
                    .children(probe)
                    .flex_1()
                    .h(px(49.0))
                    .pt(px(7.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .child(
                        div().relative().child(icon(tab.icon).size(px(24.0)).text_color(color)).when_some(
                            tab.badge,
                            |this, badge| {
                                this.child(
                                    div()
                                        .absolute()
                                        .top(px(-3.0))
                                        .left(px(14.0))
                                        .min_w(px(18.0))
                                        .h(px(18.0))
                                        .px(px(5.0))
                                        .rounded_full()
                                        .bg(tint)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::BOLD)
                                        // Loomfox's badge: the tint, with dark text.
                                        .text_color(gpui::rgb(0x160C04))
                                        .child(badge),
                                )
                            },
                        ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color)
                            .child(tab.label),
                    )
                    .when_some(handler, |this, handler| {
                        this.on_click(move |_, window, cx| handler(&ix, window, cx))
                    })
            }))
    }
}
