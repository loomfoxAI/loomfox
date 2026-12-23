use gpui::{
    div, prelude::*, px, AnyElement, App, ClickEvent, ElementId, FontWeight, Hsla, SharedString, Window,
};

use crate::icons::{icon, CHEVRON_RIGHT};
use crate::ios::kit::{grouped_background, grouped_surface, pressed, text, MIN_TAP};
use crate::theme::ActiveTheme;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// An inset grouped list, like Settings: sections of rounded cells on a grouped background.
/// Put it in a vertically scrolling container; it doesn't scroll on its own.
#[derive(IntoElement, Default)]
pub struct List {
    sections: Vec<AnyElement>,
}

impl List {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn section(mut self, section: ListSection) -> Self {
        self.sections.push(section.into_any_element());
        self
    }
}

impl RenderOnce for List {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .w_full()
            // Fills a scrolling page, so the grouped background reaches the bottom.
            .min_h_full()
            .flex()
            .flex_col()
            .gap(px(35.0))
            .py(px(20.0))
            .bg(grouped_background(cx.theme()))
            .children(self.sections)
    }
}

/// A group of rows with an optional header above and footer below, drawn as one rounded cell
/// with hairlines between rows.
#[derive(IntoElement, Default)]
pub struct ListSection {
    header: Option<SharedString>,
    footer: Option<SharedString>,
    rows: Vec<(AnyElement, f32)>,
}

impl ListSection {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shown above the section in small capitals.
    pub fn header(mut self, header: impl Into<SharedString>) -> Self {
        self.header = Some(header.into());
        self
    }

    /// Explanatory text under the section.
    pub fn footer(mut self, footer: impl Into<SharedString>) -> Self {
        self.footer = Some(footer.into());
        self
    }

    pub fn row(mut self, row: ListRow) -> Self {
        let inset = row.separator_inset();
        self.rows.push((row.into_any_element(), inset));
        self
    }

    /// Any element as a row, such as a text field; hairlines start 16pt in.
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.rows.push((child.into_any_element(), 16.0));
        self
    }
}

impl RenderOnce for ListSection {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let count = self.rows.len();
        let separator = theme.border;
        let rows = self.rows.into_iter().enumerate().map(|(ix, (row, inset))| {
            div().relative().child(row).when(ix + 1 < count, |this| {
                // A hairline under each row but the last, starting where the text does.
                this.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(px(inset))
                        .right_0()
                        .h(px(0.5))
                        .bg(separator),
                )
            })
        });

        div()
            .w_full()
            .px(px(16.0))
            .flex()
            .flex_col()
            .when_some(self.header, |this, header| {
                this.child(
                    div()
                        .px(px(16.0))
                        .pb(px(7.0))
                        .text_size(px(text::FOOTNOTE))
                        .text_color(theme.muted_foreground)
                        .child(header.to_uppercase()),
                )
            })
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .rounded(px(10.0))
                    .overflow_hidden()
                    .bg(grouped_surface(theme))
                    .children(rows),
            )
            .when_some(self.footer, |this, footer| {
                this.child(
                    div()
                        .px(px(16.0))
                        .pt(px(7.0))
                        .text_size(px(text::FOOTNOTE))
                        .line_height(px(18.0))
                        .text_color(theme.muted_foreground)
                        .child(footer),
                )
            })
    }
}

/// A list row: an optional icon tile, a title (and subtitle), and on the right a value, a
/// control such as a switch, and a disclosure chevron. At least 44pt tall.
#[derive(IntoElement)]
pub struct ListRow {
    id: ElementId,
    title: SharedString,
    subtitle: Option<SharedString>,
    icon: Option<(&'static [u8], Hsla)>,
    value: Option<SharedString>,
    trailing: Option<AnyElement>,
    chevron: bool,
    destructive: bool,
    tinted: bool,
    on_click: Option<ClickHandler>,
}

impl ListRow {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: None,
            icon: None,
            value: None,
            trailing: None,
            chevron: false,
            destructive: false,
            tinted: false,
            on_click: None,
        }
    }

    pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// A white icon on a rounded tile of `color`, as in Settings. See `kit::system` for colors.
    pub fn icon(mut self, icon: &'static [u8], color: impl Into<Hsla>) -> Self {
        self.icon = Some((icon, color.into()));
        self
    }

    /// Secondary text on the right, such as the current choice.
    pub fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = Some(value.into());
        self
    }

    /// A control on the right, such as `ios::switch::Switch`.
    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    /// Shows ›, for rows that open another screen.
    pub fn chevron(mut self, chevron: bool) -> Self {
        self.chevron = chevron;
        self
    }

    /// A red title, for actions such as Sign Out.
    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    /// A title in the accent color, for actions such as Add Account.
    pub fn tinted(mut self, tinted: bool) -> Self {
        self.tinted = tinted;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    fn separator_inset(&self) -> f32 {
        // 16pt margin, plus a 29pt tile and 12pt gap when there's an icon.
        if self.icon.is_some() { 57.0 } else { 16.0 }
    }
}

impl RenderOnce for ListRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let title_color = if self.destructive {
            theme.destructive
        } else if self.tinted {
            crate::ios::kit::system::blue()
        } else {
            theme.foreground
        };
        let interactive = self.on_click.is_some();

        div()
            .id(self.id)
            .w_full()
            .min_h(px(MIN_TAP))
            .pl(px(16.0))
            .pr(px(if self.chevron { 14.0 } else { 16.0 }))
            .py(px(if self.subtitle.is_some() { 8.0 } else { 0.0 }))
            .flex()
            .items_center()
            .gap(px(12.0))
            .text_size(px(text::BODY))
            .when(interactive, |this| this.cursor_pointer().active(|style| style.bg(pressed(theme))))
            .when_some(self.icon, |this, (data, color)| {
                this.child(
                    div()
                        .flex_none()
                        .size(px(29.0))
                        .rounded(px(7.0))
                        .bg(color)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(data).size(px(18.0)).text_color(gpui::white())),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_color(title_color).line_height(px(22.0)).truncate().child(self.title))
                    .when_some(self.subtitle, |this, subtitle| {
                        this.child(
                            div()
                                .text_size(px(text::SUBHEADLINE))
                                .line_height(px(20.0))
                                .text_color(theme.muted_foreground)
                                .child(subtitle),
                        )
                    }),
            )
            .when_some(self.value, |this, value| {
                this.child(div().flex_none().text_color(theme.muted_foreground).child(value))
            })
            .children(self.trailing)
            .when(self.chevron, |this| {
                this.child(
                    icon(CHEVRON_RIGHT)
                        .size(px(17.0))
                        .text_color(theme.muted_foreground.opacity(0.6)),
                )
            })
            .when_some(self.on_click, |this, handler| this.on_click(handler))
            .font_weight(FontWeight::NORMAL)
    }
}
