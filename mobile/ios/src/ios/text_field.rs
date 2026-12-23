use gpui::{div, prelude::*, px, App, Entity, Focusable, SharedString, Window};

use crate::icons::{icon, CIRCLE_X};
use crate::ios::kit::{is_dark, text};
use crate::theme::ActiveTheme;
use crate::ui::input::TextInput;

/// How a [`TextField`] is drawn.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum TextFieldStyle {
    /// `.roundedBorder`: a gray rounded box, on its own in a screen.
    #[default]
    Rounded,
    /// No box, for a row inside an `ios::list::ListSection`.
    Plain,
}

/// A one-line iOS text field. Editing, selection and the keyboard come from the `TextInput`
/// entity you pass in; make it `bare()`:
///
/// ```ignore
/// let email = cx.new(|cx| TextInput::new(cx).placeholder("Email").bare());
/// TextField::new(email.clone()).label("Email")
/// ```
#[derive(IntoElement)]
pub struct TextField {
    input: Entity<TextInput>,
    style: TextFieldStyle,
    label: Option<SharedString>,
    clear_button: bool,
}

impl TextField {
    pub fn new(input: Entity<TextInput>) -> Self {
        Self { input, style: TextFieldStyle::default(), label: None, clear_button: true }
    }

    pub fn style(mut self, style: TextFieldStyle) -> Self {
        self.style = style;
        self
    }

    /// A label to the left of the field, as in a form row (usually with `Plain`).
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// The ⓧ button that clears the text while it isn't empty. On by default.
    pub fn clear_button(mut self, show: bool) -> Self {
        self.clear_button = show;
        self
    }
}

impl RenderOnce for TextField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let rounded = self.style == TextFieldStyle::Rounded;
        let fill = theme.foreground.opacity(if is_dark(theme) { 0.14 } else { 0.06 });
        let focus = self.input.read(cx).focus_handle(cx);
        let has_text = !self.input.read(cx).text().is_empty();
        let focused = focus.is_focused(window);
        let clear = (self.clear_button && has_text && focused).then(|| {
            let input = self.input.clone();
            div()
                .id("text-field-clear")
                .flex_none()
                .size(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(icon(CIRCLE_X).size(px(17.0)).text_color(theme.muted_foreground.opacity(0.7)))
                .on_click(move |_, window, cx| {
                    input.update(cx, |input, cx| input.set_text("", window, cx));
                })
        });

        div()
            .id("text-field")
            .w_full()
            .min_h(px(44.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .when(rounded, |this| this.px(px(12.0)).rounded(px(10.0)).bg(fill))
            .when(!rounded, |this| this.px(px(16.0)))
            .text_size(px(text::BODY))
            .cursor_text()
            // A tap anywhere in the row puts the cursor in the field, as UITextField does.
            .on_click(move |_, window, cx| window.focus(&focus, cx))
            .children(self.label.map(|label| {
                div().flex_none().w(px(96.0)).text_color(theme.foreground).child(label)
            }))
            .child(div().flex_1().min_w_0().child(self.input))
            .children(clear)
    }
}

/// A multi-line iOS text view: notes, messages, descriptions. Pass a `bare()` `TextInput` made
/// with `multi_line(rows)`.
#[derive(IntoElement)]
pub struct TextView {
    input: Entity<TextInput>,
    style: TextFieldStyle,
}

impl TextView {
    pub fn new(input: Entity<TextInput>) -> Self {
        Self { input, style: TextFieldStyle::default() }
    }

    pub fn style(mut self, style: TextFieldStyle) -> Self {
        self.style = style;
        self
    }
}

impl RenderOnce for TextView {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let fill = theme.foreground.opacity(if is_dark(theme) { 0.14 } else { 0.06 });
        let focus = self.input.read(cx).focus_handle(cx);
        div()
            .id("text-view")
            .w_full()
            .py(px(11.0))
            .px(px(if self.style == TextFieldStyle::Rounded { 12.0 } else { 16.0 }))
            .when(self.style == TextFieldStyle::Rounded, |this| this.rounded(px(10.0)).bg(fill))
            .text_size(px(text::BODY))
            .cursor_text()
            .on_click(move |_, window, cx| window.focus(&focus, cx))
            .child(self.input)
    }
}
