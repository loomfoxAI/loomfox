//! A prompt box: what to ask for, files to send with it, who will answer, and send. After
//! hyuskui's Prompt Input example (registry/examples/ai/prompt_input.rs): its input/50 fill and
//! 18px corners, attachment cards with a remove button, + on the left and send on the right,
//! Return to send and Shift-Return for a new line. Voice is shown but not offered yet.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{AnyElement, App, Context, Entity, FontWeight, KeyDownEvent, Window, div, prelude::*, px};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::tokens::icons::{ARROW_UP, FILE_TEXT, MIC, PLUS, X, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::TextInput;
use crate::ui::textarea::Textarea;
use crate::ui::tooltip::Tooltip;

/// A prompt box's own state: its text and attached files.
pub(in crate::shell) struct PromptInput {
    pub text: Entity<TextInput>,
    pub files: Vec<PathBuf>,
}

impl PromptInput {
    pub fn new(placeholder: &'static str, cx: &mut Context<Shell>) -> Self {
        Self { text: cx.new(|cx| Textarea::new(cx).multi_line(3).placeholder(placeholder).bare()), files: Vec::new() }
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.text.read(cx).text().trim().is_empty()
    }
}

/// A prompt box action: it gets the window and app.
pub(in crate::shell) type Action = Rc<dyn Fn(&mut Window, &mut App)>;
/// Removing an attached file: its index too.
pub(in crate::shell) type Remove = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// What a prompt box does when used. Each gets the window and app; `remove` gets the index of
/// the file to drop.
pub(in crate::shell) struct PromptActions {
    /// Attach files; a box without it has no + button.
    pub attach: Option<Action>,
    pub remove: Remove,
    pub send: Action,
    /// Pills before the mic and send, such as a DM's model and effort.
    pub pickers: Vec<AnyElement>,
}

/// The box: `id` prefixes its probes (`{id}-attach`, `{id}-send`, `{id}-file-{n}`, `{id}-mic`).
/// `who` is the pill naming who answers; `busy` disables sending while an answer is on its way.
pub(in crate::shell) fn prompt_input(
    id: &'static str,
    input: &PromptInput,
    who: Option<String>,
    busy: bool,
    actions: PromptActions,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let (fg, muted_fg, muted, border, bg) =
        (theme.foreground, theme.muted_foreground, theme.muted, theme.border, theme.background);
    let can_send = !busy && !input.is_empty(cx);

    let chips = input.files.iter().enumerate().map(|(ix, file)| {
        let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let remove = actions.remove.clone();
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .min_w(px(160.0))
            .p(px(6.0))
            .rounded(px(18.0))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(32.0))
                    .rounded(px(10.0))
                    .bg(muted)
                    .child(icon(FILE_TEXT).size(px(16.0)).text_color(fg)),
            )
            .child(div().flex_1().min_w_0().truncate().line_height(px(15.0)).child(name))
            .child(probed(
                format!("{id}-file-{ix}"),
                div()
                    .id((id, ix))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(24.0))
                    .rounded_full()
                    .cursor_pointer()
                    .hover(move |style| style.bg(muted))
                    .child(icon(X).size(px(16.0)).text_color(fg))
                    .on_click(move |_, window, cx| remove(ix, window, cx)),
            ))
    });
    let has_files = !input.files.is_empty();

    let attach = actions.attach.clone().map(|attach| {
        probed(
            format!("{id}-attach"),
            Button::new((id, 1usize), "")
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Md)
                .icon_only()
                .rounded_full()
                .leading(icon(PLUS).size(px(16.0)).text_color(muted_fg))
                .on_click(move |_, window, cx| attach(window, cx)),
        )
    });
    // Dictation into this box (see `platform::start_dictation`): speak, and the words land here.
    let focus = gpui::Focusable::focus_handle(input.text.read(cx), cx);
    let mic = probed(
        format!("{id}-mic"),
        Tooltip::new((id, 2usize), "Dictate").trigger(
            Button::new((id, 3usize), "")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Md)
                .icon_only()
                .rounded_full()
                .leading(icon(MIC).size(px(16.0)).text_color(muted_fg))
                .on_click(move |_, window, cx| {
                    window.focus(&focus, cx);
                    window.defer(cx, |_, _| crate::platform::start_dictation());
                }),
        ),
    );
    let send = actions.send.clone();
    let send = Button::new((id, 4usize), "")
        .size(ButtonSize::Md)
        .icon_only()
        .rounded_full()
        .disabled(!can_send)
        .leading(icon(ARROW_UP).size(px(16.0)).text_color(theme.primary_foreground))
        .on_click(move |_, window, cx| send(window, cx));
    let who = who.map(|who| {
        div()
            .h(px(32.0))
            .flex()
            .items_center()
            .px_3()
            .rounded_full()
            .border_1()
            .border_color(border)
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted_fg)
            .child(who)
    });

    let on_enter = actions.send.clone();
    let pickers = actions.pickers;
    let text = input.text.clone();
    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(18.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .bg(theme.input.opacity(0.5))
        // Return sends and Shift-Return breaks the line.
        .capture_key_down(move |event: &KeyDownEvent, window, cx| {
            let keystroke = &event.keystroke;
            // While an IME is composing (Korean, Japanese) Return is the IME's: it commits.
            if keystroke.key == "enter" && !keystroke.modifiers.shift && !text.read(cx).is_composing() {
                cx.stop_propagation();
                if can_send {
                    on_enter(window, cx);
                }
            }
        })
        .when(has_files, |this| this.child(div().flex().flex_wrap().gap_2().px(px(10.0)).pt_2().pb(px(6.0)).children(chips)))
        .child(probed(format!("{id}-text"), div().w_full().min_h(px(64.0)).p_3().child(input.text.clone())))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px(px(10.0))
                .pt(px(6.0))
                .pb_2()
                .children(attach)
                .child(div().flex_1())
                .children(who)
                .children(pickers)
                .child(probed(format!("{id}-mic"), mic))
                .child(probed(format!("{id}-send"), send)),
        )
        .into_any_element()
}
