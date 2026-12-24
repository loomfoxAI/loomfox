use std::rc::Rc;

use gpui::{div, prelude::*, px, App, ClickEvent, ElementId, FontWeight, Hsla, SharedString, Window};

use crate::icons::icon;
use crate::ios::kit::{is_dark, system, text};
use crate::theme::ActiveTheme;

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// SwiftUI's button styles.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum ButtonStyle {
    /// `.borderedProminent`: the tint, with white text. For the main action on a screen.
    #[default]
    Filled,
    /// `.bordered` with a tint: a light wash of the tint, with tinted text.
    Tinted,
    /// `.bordered`: a gray fill, with tinted text.
    Gray,
    /// `.borderless`: tinted text only, as in navigation bars and lists.
    Plain,
    /// Loomfox's second button: a dark fill with an edge, in the text color.
    Bordered,
}

/// `.controlSize`: how tall the button is.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum ButtonSize {
    /// 28pt, for inline actions.
    Small,
    /// 34pt.
    #[default]
    Medium,
    /// 50pt, full-width actions at the bottom of a screen.
    Large,
}

/// An iOS button. Tinted iOS blue by default; `destructive` turns it red.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<&'static [u8]>,
    style: ButtonStyle,
    size: ButtonSize,
    tint: Option<Hsla>,
    destructive: bool,
    disabled: bool,
    full_width: bool,
    grow: bool,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            style: ButtonStyle::default(),
            size: ButtonSize::default(),
            tint: None,
            destructive: false,
            disabled: false,
            full_width: false,
            grow: false,
            on_click: None,
        }
    }

    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.style = style;
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// An icon before the label.
    pub fn icon(mut self, icon: &'static [u8]) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn tint(mut self, color: impl Into<Hsla>) -> Self {
        self.tint = Some(color.into());
        self
    }

    /// The destructive role: red, for actions that delete or discard.
    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Stretch across the container, as a large button at the bottom of a screen does.
    pub fn full_width(mut self, full: bool) -> Self {
        self.full_width = full;
        self
    }

    /// Shares a row's width with the other growing buttons.
    pub fn grow(mut self, grow: bool) -> Self {
        self.grow = grow;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let tint = if self.destructive {
            system::red()
        } else {
            self.tint.unwrap_or_else(system::blue)
        };
        let gray = theme.foreground.opacity(if is_dark(theme) { 0.16 } else { 0.08 });
        let edge = self.style == ButtonStyle::Bordered;
        let (bg, fg) = match self.style {
            ButtonStyle::Filled => (Some(tint), theme.primary_foreground),
            ButtonStyle::Bordered => (Some(theme.secondary), if self.destructive { tint } else { theme.foreground }),
            ButtonStyle::Tinted => (Some(tint.opacity(if is_dark(theme) { 0.24 } else { 0.15 })), tint),
            ButtonStyle::Gray => (Some(gray), tint),
            ButtonStyle::Plain => (None, tint),
        };
        let (height, pad, font, radius, icon_size) = match self.size {
            ButtonSize::Small => (28.0, 10.0, text::SUBHEADLINE, 14.0, 15.0),
            // Loomfox's buttons are pills: 38pt in cards, 50pt at the foot of a page.
            ButtonSize::Medium => (38.0, 14.0, 14.5, 19.0, 17.0),
            ButtonSize::Large => (50.0, 20.0, text::BODY, 25.0, 20.0),
        };
        let interactive = !self.disabled && self.on_click.is_some();
        // Loomfox: noted for the Simulator screen tests; a disabled button's id ends in ~off.
        crate::probe::say(&self.label);
        let probe = crate::probe::target(|| if interactive { self.id.to_string() } else { format!("{}~off", self.id) });

        div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .h(px(height))
            .px(px(if self.style == ButtonStyle::Plain { 0.0 } else { pad }))
            .when(self.full_width, |this| this.w_full())
            .when(self.grow, |this| this.flex_1())
            .when(edge, |this| this.border_1().border_color(theme.border))
            .rounded(px(radius))
            .when_some(bg, |this, bg| this.bg(bg))
            .text_size(px(font))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg)
            .when(self.disabled, |this| this.opacity(0.35))
            .when(interactive, |this| this.cursor_pointer().active(|style| style.opacity(0.6)))
            .children(self.icon.map(|data| icon(data).size(px(icon_size)).text_color(fg)))
            .child(self.label)
            .children(probe)
            .when_some(self.on_click.filter(|_| interactive), |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
    }
}
