//! A prompt box: what to ask for, files to send with it, who will answer, and send. After
//! hyuskui's Prompt Input example (registry/examples/ai/prompt_input.rs): its input/50 fill and
//! 18px corners, attachment cards with a remove button, + on the left and send on the right,
//! Return to send and Shift-Return for a new line. Voice is shown but not offered yet.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{AnyElement, App, Context, Entity, KeyDownEvent, Window, div, prelude::*, px};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::tokens::icons::{MIC, PLUS, icon};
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
/// `who` is the line naming who answers; `busy` disables sending while an answer is on its way.
/// Built from the shared composer parts (molecules::composer).
pub(in crate::shell) fn prompt_input(
    id: &'static str,
    input: &PromptInput,
    who: Option<AnyElement>,
    busy: bool,
    actions: PromptActions,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    use crate::shell::molecules::composer;
    let muted_fg = theme.muted_foreground;
    let can_send = !busy && !input.is_empty(cx);

    let remove = actions.remove.clone();
    let chips = composer::chips(id, &input.files, theme, |_| None, |ix| {
        let remove = remove.clone();
        Rc::new(move |window, cx| remove(ix, window, cx))
    });

    let attach = actions.attach.clone().map(|attach| {
        probed(
            format!("{id}-attach"),
            div()
                .id((id, 1usize))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(32.0))
                .rounded_full()
                .border_1()
                .border_color(gpui::rgb(0x303032))
                .cursor_pointer()
                .hover(|style| style.bg(theme.accent))
                .child(icon(PLUS).size(px(16.0)).text_color(muted_fg))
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
    let send = composer::send_circle(
        // Probe ids are static: one per box this is built for.
        match id {
            "dm" => "dm-send",
            _ => "wf-describe-send",
        },
        can_send,
        move |_, window, cx| send(window, cx),
    );

    let on_enter = actions.send.clone();
    let pickers = actions.pickers;
    let text = input.text.clone();
    composer::frame(theme)
        // Return sends and Shift-Return (or Option-Return) breaks the line, as in a channel.
        .capture_key_down(move |event: &KeyDownEvent, window, cx| {
            // While an IME is composing (Korean, Japanese) Return is the IME's: it commits.
            if crate::ui::input::sends_message(&event.keystroke, text.read(cx).is_composing()) {
                cx.stop_propagation();
                if can_send {
                    on_enter(window, cx);
                }
            }
        })
        .children(chips)
        .child(composer::text_area(format!("{id}-text"), input.text.clone()))
        .child(
            composer::footer()
                .children(attach)
                .child(div().min_w_0().flex().children(who))
                .child(div().flex_1())
                .children(pickers)
                .child(mic)
                .child(send),
        )
        .into_any_element()
}
