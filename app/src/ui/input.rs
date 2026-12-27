//! A text field built on GPUI's `EntityInputHandler`, so typing, IME composition (Korean,
//! Japanese, Chinese), selection, clipboard and cursor movement go through the platform text
//! input path, including GPUI's web IME bridge.
//!
//! Unlike most hyuskui components this one is stateful: the text, selection and focus live in
//! an `Entity<TextInput>` that your view creates once and keeps:
//!
//! ```ignore
//! let email = cx.new(|cx| TextInput::new(cx).placeholder("Email"));
//! cx.subscribe(&email, |this, input, event: &InputEvent, cx| { /* ... */ }).detach();
//! let text = email.read(cx).text();
//! ```

use std::{ops::Range, time::Duration};

use gpui::{
    div, fill, point, prelude::*, px, relative, size, AnimationExt, App, AvailableSpace, Bounds,
    ClipboardItem, ContentMask, Context, CursorStyle, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId,
    InspectorElementId, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, SharedString, SpringAnimation, SpringConfig, Style,
    Task, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
};

use crate::theme::ActiveTheme;

const BLINK_INTERVAL: Duration = Duration::from_millis(500);
const CURSOR_WIDTH: Pixels = px(1.5);
/// What a password shows in place of each character.
const MASK: char = '•';
/// shadcn's 150ms `transition-[color,box-shadow]` as a critically damped spring.
const FOCUS_SPRING: SpringConfig = SpringConfig::new(900.0, 60.0, 1.0);

#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    /// The text changed: typing, paste, IME composition or `set_text`.
    Change(SharedString),
    /// Enter was pressed in a single-line input.
    Submit(SharedString),
}

/// Which shadcn style a framed input is drawn in.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum InputStyle {
    /// base-nova, shadcn's current docs: 32px, `rounded-lg`, 10px padding, no shadow.
    #[default]
    Nova,
    /// new-york-v4, which shadcn's blocks still render: 36px, `rounded-md`, 12px padding and a
    /// `shadow-xs`.
    NewYork,
    /// rhea, the style of shadcn's AI elements and drawers: a 32px `input/50` pill
    /// (`rounded-2xl`) with no visible border and a `ring/30` focus ring.
    Rhea,
}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    multi_line: bool,
    rows: usize,
    disabled: bool,
    invalid: bool,
    bare: bool,
    /// Single-line text sits in the middle of the field while it fits.
    centered: bool,
    style: InputStyle,
    font_size: Option<Pixels>,
    password: bool,
    is_selecting: bool,
    scroll_x: Pixels,
    layout: Option<TextLayout>,
    cursor_visible: bool,
    blink_task: Option<Task<()>>,
    /// Edit › Undo / Redo: the text and selection before each edit (a run of typed characters
    /// is one step).
    undo: Vec<(SharedString, Range<usize>)>,
    redo: Vec<(SharedString, Range<usize>)>,
    typing: bool,
    /// Ranges of the text drawn in another color on a tinted background (a chat box's
    /// @-mentions), as (range, text color, background).
    highlights: Vec<(Range<usize>, gpui::Hsla, gpui::Hsla)>,
}

/// Undo steps kept per field.
const UNDO_LIMIT: usize = 200;

impl TextInput {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            // A tab stop, so Tab and Shift-Tab move through a form's fields.
            focus_handle: cx.focus_handle().tab_stop(true),
            content: SharedString::default(),
            placeholder: SharedString::default(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            multi_line: false,
            rows: 1,
            disabled: false,
            invalid: false,
            bare: false,
            centered: false,
            style: InputStyle::Nova,
            font_size: None,
            password: false,
            is_selecting: false,
            scroll_x: px(0.),
            layout: None,
            cursor_visible: true,
            blink_task: None,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            highlights: Vec::new(),
        }
    }

    /// Remembers the text before an edit, for Undo.
    fn remember(&mut self, typing: bool) {
        if !(typing && self.typing) {
            self.undo.push((self.content.clone(), self.selected_range.clone()));
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
        }
        self.typing = typing;
        self.redo.clear();
    }

    fn restore(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some((content, range)) = from.pop() else {
            return;
        };
        to.push((self.content.clone(), self.selected_range.clone()));
        self.content = content;
        self.selected_range = range;
        self.selection_reversed = false;
        self.marked_range = None;
        self.typing = false;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(InputEvent::Change(self.content.clone()));
        cx.notify();
    }

    fn copy_selection(&mut self, cut: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.password || self.selected_range.is_empty() {
            return;
        }
        let text = self.content[self.selected_range.clone()].to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        if cut {
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// The placeholder it shows while empty.
    #[cfg(test)]
    pub fn placeholder_text(&self) -> SharedString {
        self.placeholder.clone()
    }

    /// Changes the placeholder after the input is made.
    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    /// Initial text; the cursor starts at its end.
    pub fn default_value(mut self, text: impl Into<SharedString>) -> Self {
        self.content = self.sanitize(&text.into()).into();
        self.undo.clear();
        self.redo.clear();
        self.typing = false;
        self.selected_range = self.content.len()..self.content.len();
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self.focus_handle = self.focus_handle.tab_stop(!disabled);
        self
    }

    /// Draws the destructive border, like `aria-invalid` in shadcn/ui.
    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// Wraps text and accepts Enter as a newline. `rows` sets the minimum height.
    pub fn multi_line(mut self, rows: usize) -> Self {
        self.multi_line = true;
        self.rows = rows.max(1);
        self
    }

    /// Drops the border, padding and focus ring so a wrapper (like `InputGroup`) can draw them.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// Centers single-line text in the field (a name under a portrait); text wider than the
    /// field scrolls as usual.
    pub fn centered(mut self) -> Self {
        self.centered = true;
        self
    }

    /// Draw the field in another shadcn style, such as [`InputStyle::NewYork`] for blocks.
    pub fn style(mut self, style: InputStyle) -> Self {
        self.style = style;
        self
    }

    /// Drops or restores the field's own frame after creation; `InputGroup` uses it so a field
    /// made without `bare()` doesn't draw a second border inside the group.
    pub fn set_bare(&mut self, bare: bool) {
        self.bare = bare;
    }

    pub fn is_bare(&self) -> bool {
        self.bare
    }

    /// The style the field is drawn in, for a wrapper that draws the frame itself.
    pub fn input_style(&self) -> InputStyle {
        self.style
    }

    /// Text larger or smaller than the default 14px, such as a big amount field. The line, and
    /// the framed field around it, grow to fit larger text.
    pub fn font_size(mut self, size: Pixels) -> Self {
        self.font_size = Some(size);
        self
    }

    /// Shows each character as a dot, like `<input type="password">`, and keeps it off the
    /// clipboard. Single line only.
    pub fn password(mut self) -> Self {
        self.password = true;
        self.multi_line = false;
        self
    }

    /// Draws these byte ranges of the text in `color` on `background` (a chat box's
    /// @-mentions). Ranges past the text or off a character boundary are skipped.
    pub fn set_highlights(&mut self, highlights: Vec<(Range<usize>, gpui::Hsla, gpui::Hsla)>, cx: &mut Context<Self>) {
        if self.highlights != highlights {
            self.highlights = highlights;
            cx.notify();
        }
    }

    /// A composition (Korean, Japanese…) committed by Return: the input method often keeps
    /// the key, so the box never hears it and a chat box needs Return twice to send. Pass it on
    /// once the commit lands. Multi-line boxes only (a single-line field could submit twice),
    /// and only if the key didn't reach the box after all (the text is still what was committed).
    fn return_after_commit(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multi_line || !crate::platform::handling_plain_return() {
            return;
        }
        let committed = self.content.clone();
        let this = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let unchanged = this.upgrade().is_some_and(|this| {
                let input = this.read(cx);
                input.content == committed && input.marked_range.is_none() && input.focus_handle.is_focused(window)
            });
            if unchanged && let Ok(enter) = gpui::Keystroke::parse("enter") {
                window.dispatch_keystroke(enter, cx);
            }
        });
    }

    /// True while an IME is composing (Korean, Japanese…): Enter then belongs to the IME.
    pub fn is_composing(&self) -> bool {
        self.marked_range.is_some()
    }

    pub fn text(&self) -> SharedString {
        self.content.clone()
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub fn is_invalid(&self) -> bool {
        self.invalid
    }

    pub fn is_multi_line(&self) -> bool {
        self.multi_line
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    pub fn set_text(
        &mut self,
        text: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.content = self.sanitize(&text.into()).into();
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(InputEvent::Change(self.content.clone()));
        cx.notify();
    }

    /// Selects all the text, so typing replaces it.
    pub fn select_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        self.selection_changed(window, cx);
    }

    /// Puts `text` in a field that isn't being typed in (no window needed), caret at the end.
    pub fn prefill(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.content = self.sanitize(&text.into()).into();
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        cx.emit(InputEvent::Change(self.content.clone()));
        cx.notify();
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            self.focus_handle = self.focus_handle.clone().tab_stop(!disabled);
            cx.notify();
        }
    }

    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        if self.invalid != invalid {
            self.invalid = invalid;
            cx.notify();
        }
    }

    /// A single-line field has nowhere to show a newline, so pasted or IME-inserted line
    /// breaks become spaces, as in a browser `<input>`.
    fn sanitize(&self, text: &str) -> String {
        if self.multi_line {
            text.replace("\r\n", "\n")
        } else {
            text.replace("\r\n", " ").replace(['\n', '\r'], " ")
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys pressed mid-composition belong to the IME (a Korean backspace removes a jamo,
        // not a syllable), so let them reach the platform untouched.
        if self.disabled || self.marked_range.is_some() {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        let secondary = modifiers.secondary(cx);
        let is_mac = cx.platform_info().is_mac();
        let by_word = if is_mac { modifiers.alt } else { modifiers.control };
        let by_line = is_mac && modifiers.platform;
        let shift = modifiers.shift;
        let cursor = self.cursor_offset();

        let handled = match event.keystroke.key.as_str() {
            "left" => {
                let target = if by_line {
                    self.line_start(cursor)
                } else if by_word {
                    self.previous_word_start(cursor)
                } else if !shift && !self.selected_range.is_empty() {
                    self.selected_range.start
                } else {
                    self.previous_boundary(cursor)
                };
                self.move_or_select(target, shift, window, cx);
                true
            }
            "right" => {
                let target = if by_line {
                    self.line_end(cursor)
                } else if by_word {
                    self.next_word_end(cursor)
                } else if !shift && !self.selected_range.is_empty() {
                    self.selected_range.end
                } else {
                    self.next_boundary(cursor)
                };
                self.move_or_select(target, shift, window, cx);
                true
            }
            "up" | "down" => {
                let down = event.keystroke.key == "down";
                let target = if by_line {
                    if down { self.content.len() } else { 0 }
                } else {
                    self.vertical_target(cursor, down)
                };
                self.move_or_select(target, shift, window, cx);
                true
            }
            "home" => {
                self.move_or_select(self.line_start(cursor), shift, window, cx);
                true
            }
            "end" => {
                self.move_or_select(self.line_end(cursor), shift, window, cx);
                true
            }
            "backspace" => {
                if self.selected_range.is_empty() {
                    let target = if by_line {
                        self.line_start(cursor)
                    } else if by_word {
                        self.previous_word_start(cursor)
                    } else {
                        self.previous_boundary(cursor)
                    };
                    self.select_to(target, window, cx);
                }
                self.replace_text_in_range(None, "", window, cx);
                true
            }
            "delete" => {
                if self.selected_range.is_empty() {
                    let target = if by_word {
                        self.next_word_end(cursor)
                    } else {
                        self.next_boundary(cursor)
                    };
                    self.select_to(target, window, cx);
                }
                self.replace_text_in_range(None, "", window, cx);
                true
            }
            "enter" => {
                if self.multi_line {
                    self.replace_text_in_range(None, "\n", window, cx);
                } else {
                    cx.emit(InputEvent::Submit(self.content.clone()));
                }
                true
            }
            "a" if secondary => {
                self.selected_range = 0..self.content.len();
                self.selection_reversed = false;
                self.selection_changed(window, cx);
                true
            }
            // A password never reaches the clipboard, as in a browser's password field.
            "c" | "x" if secondary && self.password => true,
            "c" | "x" if secondary => {
                if !self.selected_range.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.content[self.selected_range.clone()].to_string(),
                    ));
                    if event.keystroke.key == "x" {
                        self.replace_text_in_range(None, "", window, cx);
                    }
                }
                true
            }
            // Native platforms read the clipboard synchronously. The web can't, so there the
            // key is left alone and the browser's `paste` event reaches `EntityInputHandler::paste`.
            "v" if secondary => match cx.read_from_clipboard().and_then(|item| item.text()) {
                Some(text) => {
                    self.replace_text_in_range(None, &text, window, cx);
                    true
                }
                None => false,
            },
            _ => false,
        };

        if handled {
            cx.stop_propagation();
        }
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        window.request_virtual_keyboard();
        let offset = self.index_for_mouse_position(event.position);
        match event.click_count {
            2 => {
                self.selected_range = self.word_range_at(offset);
                self.selection_reversed = false;
                self.selection_changed(window, cx);
            }
            count if count >= 3 => {
                self.selected_range = self.line_start(offset)..self.line_end(offset);
                self.selection_reversed = false;
                self.selection_changed(window, cx);
            }
            _ => {
                self.is_selecting = true;
                self.move_or_select(offset, event.modifiers.shift, window, cx);
            }
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn move_or_select(&mut self, offset: usize, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        if select {
            self.select_to(offset, window, cx);
        } else {
            self.selected_range = offset..offset;
            self.selection_reversed = false;
            self.selection_changed(window, cx);
        }
    }

    fn select_to(&mut self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.selection_changed(window, cx);
    }

    fn selection_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_selection_changed(&self.focus_handle);
        self.restart_blink(cx);
        cx.notify();
    }

    /// Keeps the cursor solid while the user is acting, then resumes blinking.
    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.cursor_visible = true;
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let alive = this.update(cx, |this, cx| {
                    this.cursor_visible = !this.cursor_visible;
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        match (&self.layout, self.content.is_empty()) {
            (Some(layout), false) => self
                .from_display(layout.index_for_position(position - layout.origin))
                .min(self.content.len()),
            _ => 0,
        }
    }

    fn vertical_target(&self, offset: usize, down: bool) -> usize {
        let fallback = if down { self.content.len() } else { 0 };
        let Some(layout) = self.layout.as_ref().filter(|_| !self.content.is_empty() && !self.password) else {
            return fallback;
        };
        let position = layout.position_for_index(offset);
        let y = if down {
            position.y + layout.line_height * 1.5
        } else {
            position.y - layout.line_height * 0.5
        };
        if y < px(0.) || y >= layout.height() {
            return fallback;
        }
        layout
            .index_for_position(point(position.x, y))
            .min(self.content.len())
    }

    /// Where `offset` into the content falls in the shaped text, which for a password is one
    /// dot per character.
    fn to_display(&self, offset: usize) -> usize {
        if !self.password {
            return offset;
        }
        self.content[..offset].chars().count() * MASK.len_utf8()
    }

    /// The content offset for an offset into the shaped text.
    fn from_display(&self, offset: usize) -> usize {
        if !self.password {
            return offset;
        }
        let chars = offset / MASK.len_utf8();
        self.content.char_indices().nth(chars).map_or(self.content.len(), |(ix, _)| ix)
    }

    fn display_range(&self, range: &Range<usize>) -> Range<usize> {
        self.to_display(range.start)..self.to_display(range.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content[..offset]
            .char_indices()
            .next_back()
            .map_or(0, |(ix, _)| ix)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content[offset..]
            .chars()
            .next()
            .map_or(self.content.len(), |ch| offset + ch.len_utf8())
    }

    fn previous_word_start(&self, offset: usize) -> usize {
        self.content[..offset]
            .trim_end_matches(|ch: char| !ch.is_alphanumeric())
            .trim_end_matches(char::is_alphanumeric)
            .len()
    }

    fn next_word_end(&self, offset: usize) -> usize {
        let rest = self.content[offset..]
            .trim_start_matches(|ch: char| !ch.is_alphanumeric())
            .trim_start_matches(char::is_alphanumeric);
        self.content.len() - rest.len()
    }

    fn word_range_at(&self, offset: usize) -> Range<usize> {
        let start = self.content[..offset]
            .trim_end_matches(char::is_alphanumeric)
            .len();
        let end = self.content.len()
            - self.content[offset..]
                .trim_start_matches(char::is_alphanumeric)
                .len();
        start..end
    }

    fn line_start(&self, offset: usize) -> usize {
        self.content[..offset].rfind('\n').map_or(0, |ix| ix + 1)
    }

    fn line_end(&self, offset: usize) -> usize {
        self.content[offset..]
            .find('\n')
            .map_or(self.content.len(), |ix| offset + ix)
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        let start = self.offset_from_utf16(range_utf16.start);
        start..self.offset_from_utf16(range_utf16.end).max(start)
    }

    fn splice(&mut self, range: &Range<usize>, new_text: &str) {
        self.content =
            (self.content[..range.start].to_owned() + new_text + &self.content[range.end..]).into();
    }
}

impl EventEmitter<InputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        self.selection_changed(window, cx);
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let committed = self.marked_range.take().is_some();
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
        if committed {
            self.return_after_commit(window, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let new_text = self.sanitize(new_text);
        // A composition's text was remembered when it started.
        if self.marked_range.is_none() {
            let typing = range.is_empty()
                && new_text.chars().count() == 1
                && !new_text.contains(char::is_whitespace);
            self.remember(typing);
        }

        let committed = self.marked_range.is_some();
        self.splice(&range, &new_text);
        let cursor = range.start + new_text.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        self.restart_blink(cx);
        cx.emit(InputEvent::Change(self.content.clone()));
        cx.notify();
        if committed {
            self.return_after_commit(window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        if self.marked_range.is_none() {
            self.remember(false);
        }
        let new_text = self.sanitize(new_text);

        self.splice(&range, &new_text);
        self.marked_range =
            (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        window.notify_text_input_changed(&self.focus_handle);
        self.restart_blink(cx);
        cx.emit(InputEvent::Change(self.content.clone()));
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.display_range(&self.range_from_utf16(&range_utf16));
        let start = layout.position_for_index(range.start);
        let end = layout.position_for_index(range.end);
        Some(Bounds::from_corners(
            layout.origin + start,
            layout.origin + point(end.x, end.y + layout.line_height),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        let range = self.display_range(&self.range_from_utf16(&range_utf16));
        self.layout
            .as_ref()
            .map(|layout| layout.selection_rects(&range))
            .unwrap_or_default()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        let offset = self
            .from_display(layout.index_for_position(point - layout.origin))
            .min(self.content.len());
        Some(self.offset_to_utf16(offset))
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        !self.disabled
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("TextInput");
        let focused = self.focus_handle.is_focused(window);
        // The blink timer only runs while focused in the active window, so idle inputs never
        // schedule frames. Paused, the caret stays drawn.
        if focused && !self.disabled && window.is_window_active() {
            if self.blink_task.is_none() {
                self.restart_blink(cx);
            }
        } else {
            self.blink_task = None;
            self.cursor_visible = true;
        }

        let theme = cx.theme();
        let dark = theme.background.l < 0.5;
        // shadcn's nova input: `border-input`, `focus-visible:border-ring` and a 3px ring of
        // `ring/50`. An invalid field keeps a destructive border and ring whether or not it is
        // focused (`aria-invalid:ring-3`).
        let (idle_border, focus_border) = if self.invalid {
            let border = if dark { theme.destructive.opacity(0.5) } else { theme.destructive };
            (border, border)
        } else {
            (theme.input, theme.ring)
        };
        let ring = if self.invalid {
            theme.destructive.opacity(if dark { 0.4 } else { 0.2 })
        } else {
            theme.ring.opacity(0.5)
        };
        let invalid = self.invalid;
        // Transparent in light mode; `dark:bg-input/30`, and `disabled:bg-input/50` (`/80` in
        // dark mode) while disabled.
        let new_york = self.style == InputStyle::NewYork;
        let rhea = self.style == InputStyle::Rhea;
        let (idle_border, ring) = if rhea && !self.invalid {
            (gpui::transparent_black(), theme.ring.opacity(0.3))
        } else {
            (idle_border, ring)
        };
        let fill = if rhea {
            theme.input.opacity(theme.input.a * 0.5)
        } else if self.disabled && !new_york {
            theme.input.opacity(if dark { 0.8 } else { 0.5 })
        } else if dark {
            theme.input.opacity(0.3)
        } else if new_york {
            // new-york's field is transparent over a `shadow-xs`; GPUI fills a shadow's whole
            // shape, so the field takes the page color instead.
            theme.background
        } else {
            gpui::transparent_black()
        };
        let radius = if new_york {
            theme.radius_md()
        } else if rhea {
            theme.radius_2xl()
        } else {
            theme.radius_lg()
        };
        let foreground = theme.foreground;
        let (height, pad_x) = if new_york { (px(36.), px(12.)) } else { (px(32.), px(10.)) };
        let chrome = !self.bare;
        // new-york's and rhea's `text-base md:text-sm`: 16px text in windows narrower than 768px.
        let narrow = (new_york || rhea) && window.viewport_size().width < px(768.);
        let font_size = self.font_size.unwrap_or(px(if narrow { 16. } else { 14. }));
        // The text is clipped to its line, so a line shorter than the font cuts off the tails of
        // g, p and y. 14px text has shadcn's 20px line; larger text keeps that proportion.
        let line_height = (font_size * 1.4).round().max(px(20.));
        // The border and 4px above and below the text, with 2px to spare.
        let height = height.max(line_height + px(12.));

        div()
            .key_context("TextInput")
            .track_focus(&self.focus_handle)
            .relative()
            .w_full()
            .text_size(font_size)
            .line_height(line_height)
            .text_color(foreground)
            // `textarea`: `min-h-16`, 8px above and below the text.
            .when(self.multi_line, |this| {
                this.when(chrome, |this| this.min_h(px(64.)).py_2())
            })
            // `input`: 32px tall with 4px above and below the text.
            .when(!self.multi_line, |this| {
                this.flex()
                    .items_center()
                    .when(chrome, |this| this.h(height).py_1())
            })
            .when(chrome, |this| this.px(pad_x).bg(fill).rounded(radius).border_1())
            .when(chrome && new_york && !dark, |this| {
                this.shadow(vec![gpui::BoxShadow {
                    color: gpui::black().opacity(0.05),
                    offset: gpui::point(px(0.), px(1.)),
                    blur_radius: px(2.),
                    spread_radius: px(0.),
                    inset: false,
                }])
            })
            .when(self.disabled, |this| this.opacity(0.5).cursor_not_allowed())
            .when(!self.disabled, |this| {
                // Edit menu items, each only while it applies (macOS greys out the rest).
                let selected = !self.selected_range.is_empty() && !self.password;
                this.when(!self.undo.is_empty(), |this| {
                    this.on_action(cx.listener(|this, _: &crate::app_menu::Undo, window, cx| {
                        this.restore(true, window, cx)
                    }))
                })
                .when(!self.redo.is_empty(), |this| {
                    this.on_action(cx.listener(|this, _: &crate::app_menu::Redo, window, cx| {
                        this.restore(false, window, cx)
                    }))
                })
                .when(selected, |this| {
                    this.on_action(cx.listener(|this, _: &crate::app_menu::Cut, window, cx| {
                        this.copy_selection(true, window, cx)
                    }))
                    .on_action(cx.listener(
                        |this, _: &crate::app_menu::CopySelection, window, cx| {
                            this.copy_selection(false, window, cx)
                        },
                    ))
                })
                .on_action(cx.listener(|this, _: &crate::app_menu::Paste, window, cx| {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        this.replace_text_in_range(None, &text, window, cx);
                    }
                }))
                .when(!self.content.is_empty(), |this| {
                    this.on_action(cx.listener(|this, _: &crate::app_menu::SelectAll, window, cx| {
                        this.selected_range = 0..this.content.len();
                        this.selection_reversed = false;
                        this.selection_changed(window, cx);
                    }))
                })
                .cursor(CursorStyle::IBeam)
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
            })
            .child(TextElement {
                input: cx.entity(),
            })
            // The border color and focus ring ease in and out.
            .with_spring(
                "focus-ring",
                SpringAnimation::new(FOCUS_SPRING).to(focused && !self.disabled),
                move |this, phase| {
                    if !chrome {
                        return this;
                    }
                    let focus = phase.interpolate_clamped(0.0, 1.0);
                    let border = phase.interpolate_clamped(idle_border, focus_border);
                    let amount = if invalid { 1.0 } else { focus };
                    this.border_color(border)
                        .when(amount > 0.01, |this| this.child(focus_ring(radius, ring.opacity(amount))))
                },
            )
    }
}

/// shadcn's `ring-3`: a 3px band just outside the border. It is drawn as a border of its own
/// rather than a box shadow, because GPUI fills a shadow's whole shape and the field behind
/// the text is transparent.
pub fn focus_ring(radius: Pixels, color: gpui::Hsla) -> gpui::Div {
    // The parent's 1px border sits inside its bounds, so the ring starts 1px further out
    // from the element's own padding edge.
    div()
        .absolute()
        .top(px(-4.))
        .left(px(-4.))
        .right(px(-4.))
        .bottom(px(-4.))
        .rounded(radius + px(3.))
        .border(px(3.))
        .border_color(color)
}

/// The shaped text from the last paint, kept for hit-testing and IME geometry.
struct TextLayout {
    /// One entry per hard line; each may soft-wrap into several rows.
    lines: Vec<WrappedLine>,
    line_starts: Vec<usize>,
    line_height: Pixels,
    /// Window position of the text's top-left, already shifted by `scroll_x`.
    origin: Point<Pixels>,
    scroll_x: Pixels,
    wrap_width: Option<Pixels>,
}

impl TextLayout {
    fn new(lines: Vec<WrappedLine>, line_height: Pixels, wrap_width: Option<Pixels>) -> Self {
        let mut line_starts = Vec::with_capacity(lines.len());
        let mut start = 0;
        for line in &lines {
            line_starts.push(start);
            start += line.len() + 1;
        }
        Self {
            lines,
            line_starts,
            line_height,
            origin: point(px(0.), px(0.)),
            scroll_x: px(0.),
            wrap_width,
        }
    }

    fn height(&self) -> Pixels {
        self.lines
            .iter()
            .fold(px(0.), |height, line| height + line.size(self.line_height).height)
    }

    fn width(&self) -> Pixels {
        self.lines
            .iter()
            .fold(px(0.), |width, line| width.max(line.width()))
    }

    fn line_top(&self, line_ix: usize) -> Pixels {
        self.lines[..line_ix]
            .iter()
            .fold(px(0.), |top, line| top + line.size(self.line_height).height)
    }

    /// Relative to the text origin.
    fn position_for_index(&self, offset: usize) -> Point<Pixels> {
        let line_ix = self
            .line_starts
            .partition_point(|&start| start <= offset)
            .saturating_sub(1);
        let Some(line) = self.lines.get(line_ix) else {
            return point(px(0.), px(0.));
        };
        let local = (offset - self.line_starts[line_ix]).min(line.len());
        let position = line
            .position_for_index(local, self.line_height)
            .unwrap_or(point(line.width(), px(0.)));
        point(position.x, position.y + self.line_top(line_ix))
    }

    /// `position` is relative to the text origin; points past the text clamp to its edges.
    fn index_for_position(&self, position: Point<Pixels>) -> usize {
        let mut top = px(0.);
        for (line_ix, line) in self.lines.iter().enumerate() {
            let height = line.size(self.line_height).height;
            if position.y < top + height || line_ix + 1 == self.lines.len() {
                let local = point(
                    position.x.max(px(0.)),
                    (position.y - top).max(px(0.)).min(height - px(1.)),
                );
                let offset = match line.closest_index_for_position(local, self.line_height) {
                    Ok(offset) | Err(offset) => offset,
                };
                return self.line_starts[line_ix] + offset;
            }
            top += height;
        }
        0
    }

    /// Window-space rectangles covering `range`, one per visual row.
    fn selection_rects(&self, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
        let start = self.position_for_index(range.start);
        let end = self.position_for_index(range.end);
        let line_height = self.line_height;
        let right = self.wrap_width.unwrap_or_else(|| self.width());
        let rect = |left: Pixels, top: Pixels, right: Pixels, bottom: Pixels| {
            Bounds::from_corners(
                self.origin + point(left, top),
                self.origin + point(right, bottom),
            )
        };
        if start.y == end.y {
            return vec![rect(start.x, start.y, end.x, end.y + line_height)];
        }
        let mut rects = vec![rect(start.x, start.y, right, start.y + line_height)];
        if end.y > start.y + line_height {
            rects.push(rect(px(0.), start.y + line_height, right, end.y));
        }
        rects.push(rect(px(0.), end.y, end.x, end.y + line_height));
        rects
    }
}

/// Paints the text, selection and cursor and registers the input handler with the window.
struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    layout: Option<TextLayout>,
    selections: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
}

/// The text to shape (content, or the placeholder when empty) with runs that color the
/// selection and underline IME-marked text, the way a native field shows composition.
fn display_text_and_runs(input: &TextInput, window: &Window, cx: &App) -> (SharedString, Vec<TextRun>) {
    let style = window.text_style();
    let theme = cx.theme();
    let run = |len: usize, color| TextRun {
        len,
        font: style.font(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    if input.content.is_empty() {
        let placeholder = input.placeholder.clone();
        return (placeholder.clone(), vec![run(placeholder.len(), theme.muted_foreground)]);
    }

    let text: SharedString = if input.password {
        MASK.to_string().repeat(input.content.chars().count()).into()
    } else {
        input.content.clone()
    };
    let len = text.len();
    let selection = if input.focus_handle.is_focused(window) {
        input.display_range(&input.selected_range)
    } else {
        0..0
    };
    let marked = input.display_range(&input.marked_range.clone().unwrap_or(0..0));
    let mut cuts = vec![0, len, selection.start, selection.end, marked.start, marked.end];
    let highlights: Vec<_> = if input.password {
        Vec::new()
    } else {
        input
            .highlights
            .iter()
            .filter(|(range, ..)| range.start < range.end && range.end <= len && text.is_char_boundary(range.start) && text.is_char_boundary(range.end))
            .cloned()
            .collect()
    };
    for (range, ..) in &highlights {
        cuts.push(range.start);
        cuts.push(range.end);
    }
    cuts.sort_unstable();
    cuts.dedup();

    let runs = cuts
        .windows(2)
        .map(|pair| {
            let start = pair[0];
            let selected = selection.contains(&start);
            let mut text_run = run(
                pair[1] - start,
                if selected { theme.primary_foreground } else { style.color },
            );
            if !selected && let Some((_, color, background)) = highlights.iter().find(|(range, ..)| range.contains(&start)) {
                text_run.color = *color;
                text_run.background_color = Some(*background);
            }
            if marked.contains(&start) {
                text_run.underline = Some(UnderlineStyle {
                    color: Some(style.color),
                    thickness: px(1.),
                    wavy: false,
                });
            }
            text_run
        })
        .collect();
    (text, runs)
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let line_height = window.line_height();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if !input.multi_line {
            style.size.height = line_height.into();
            return (window.request_layout(style, [], cx), ());
        }

        // A textarea grows with its content, so its height depends on how the text wraps at
        // the width layout gives it.
        let min_height = line_height * input.rows as f32;
        let (text, runs) = display_text_and_runs(input, window, cx);
        let font_size = window.text_style().font_size.to_pixels(window.rem_size());
        let layout_id = window.request_measured_layout(style, move |known, available, window, _| {
            let wrap_width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let height = window
                .text_system()
                .shape_text(text.clone(), font_size, &runs, wrap_width, None)
                .map(|lines| {
                    lines
                        .iter()
                        .fold(px(0.), |height, line| height + line.size(line_height).height)
                })
                .unwrap_or(line_height);
            size(wrap_width.unwrap_or(px(0.)), height.max(min_height))
        });
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let (text, runs) = display_text_and_runs(input, window, cx);
        let font_size = window.text_style().font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let wrap_width = input.multi_line.then_some(bounds.size.width);
        let lines = window
            .text_system()
            .shape_text(text, font_size, &runs, wrap_width, None)
            .map(|lines| lines.into_vec())
            .unwrap_or_default();
        let mut layout = TextLayout::new(lines, line_height, wrap_width);

        let cursor = if input.content.is_empty() { 0 } else { input.to_display(input.cursor_offset()) };
        let cursor_position = layout.position_for_index(cursor);

        // Single-line text scrolls horizontally just enough to keep the cursor in view.
        if !input.multi_line {
            let visible = bounds.size.width - CURSOR_WIDTH;
            let mut scroll_x = input.scroll_x;
            if cursor_position.x - scroll_x > visible {
                scroll_x = cursor_position.x - visible;
            }
            if cursor_position.x < scroll_x {
                scroll_x = cursor_position.x;
            }
            layout.scroll_x = scroll_x
                .min((layout.width() - visible).max(px(0.)))
                .max(px(0.));
        }
        let inset = if input.centered && !input.multi_line {
            ((bounds.size.width - CURSOR_WIDTH - layout.width()) / 2.).max(px(0.))
        } else {
            px(0.)
        };
        layout.origin = point(bounds.origin.x + inset - layout.scroll_x, bounds.origin.y);

        let theme = cx.theme();
        let focused = input.focus_handle.is_focused(window);
        let selections = if focused && !input.selected_range.is_empty() && !input.content.is_empty() {
            layout
                .selection_rects(&input.display_range(&input.selected_range))
                .into_iter()
                .map(|rect| fill(rect, theme.primary))
                .collect()
        } else {
            Vec::new()
        };
        let cursor = (focused && input.cursor_visible && input.selected_range.is_empty()).then(|| {
            fill(
                Bounds::new(layout.origin + cursor_position, size(CURSOR_WIDTH, line_height)),
                theme.foreground,
            )
        });

        PrepaintState {
            layout: Some(layout),
            selections,
            cursor,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        let Some(layout) = prepaint.layout.take() else {
            return;
        };

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for selection in prepaint.selections.drain(..) {
                window.paint_quad(selection);
            }
            let mut top = layout.origin.y;
            for line in &layout.lines {
                line.paint(
                    point(layout.origin.x, top),
                    layout.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .ok();
                top += line.size(layout.line_height).height;
            }
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        });

        self.input.update(cx, |input, _| {
            input.scroll_x = layout.scroll_x;
            input.layout = Some(layout);
        });
    }
}

/// A chat box's Return, the same in every composer: ↵ and ⌘↵ send; ⇧↵ and ⌥↵ (and ⌃↵) reach the
/// box, which breaks the line. Never while an IME composes (Korean, Japanese…): Return there
/// commits the syllable.
pub fn sends_message(keystroke: &gpui::Keystroke, composing: bool) -> bool {
    let keys = &keystroke.modifiers;
    keystroke.key == "enter" && !composing && !keys.shift && !keys.alt && !keys.control
}

#[cfg(test)]
mod tests {
    use super::sends_message;

    fn key(text: &'static str) -> gpui::Keystroke {
        gpui::Keystroke::parse(text).unwrap()
    }

    #[test]
    fn return_sends_and_shift_return_breaks_the_line() {
        assert!(sends_message(&key("enter"), false), "↵ sends");
        assert!(sends_message(&key("cmd-enter"), false), "⌘↵ sends");
        assert!(!sends_message(&key("shift-enter"), false), "⇧↵ adds a new line");
        assert!(!sends_message(&key("alt-enter"), false), "⌥↵ adds a new line");
        assert!(!sends_message(&key("ctrl-enter"), false));
        assert!(!sends_message(&key("a"), false));
        // Korean IME composing: Return commits the syllable, never sends.
        assert!(!sends_message(&key("enter"), true));
        assert!(!sends_message(&key("cmd-enter"), true));
    }

    /// The text is clipped to its line, so the line has to be taller than the font's g and y.
    #[gpui::test]
    fn the_field_grows_to_fit_its_font_size(cx: &mut gpui::TestAppContext) {
        use super::*;

        struct Fields(Vec<(&'static str, gpui::Entity<TextInput>)>);
        impl Render for Fields {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().children(
                    self.0.iter().map(|(name, input)| div().debug_selector(|| name.to_string()).child(input.clone())),
                )
            }
        }

        cx.update(|cx| cx.set_global(crate::theme::Theme::light()));
        let (_, cx) = cx.add_window_view(|_, cx| {
            Fields(vec![
                ("framed-14", cx.new(TextInput::new)),
                ("framed-20", cx.new(|cx| TextInput::new(cx).font_size(px(20.0)))),
                ("bare-24", cx.new(|cx| TextInput::new(cx).font_size(px(24.0)).bare())),
            ])
        });
        cx.run_until_parked();
        let mut height = |name: &'static str| f32::from(cx.debug_bounds(name).unwrap().size.height);

        assert_eq!(height("framed-14"), 32.0);
        // Text needs about 1.3 times its size; a frame adds 4px of padding and 1px of border each side.
        assert!(height("framed-20") >= 20.0 * 1.3 + 10.0);
        assert!(height("bare-24") >= 24.0 * 1.3);
    }
}
