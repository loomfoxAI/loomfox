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
    /// Files dropped on the box or pasted as a picture; with it the box can send only files.
    pub add: Option<Add>,
    /// The + as a menu (Photos & Files, Screenshot) instead of a button that picks at once.
    pub menu: Option<AttachMenu>,
    /// Why the one who answers can't open a held file, shown on its chip (None: it can).
    pub note: Option<Note>,
}

/// A held file's note ([`PromptActions::note`]).
pub(in crate::shell) type Note = Rc<dyn Fn(&std::path::Path) -> Option<String>>;

/// Files added to the box.
pub(in crate::shell) type Add = Rc<dyn Fn(Vec<PathBuf>, &mut Window, &mut App)>;

/// How the + menu asks to open or close.
pub(in crate::shell) type OpenChange = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

/// The + menu's state: whether it is open, how it asks to open or close, and Screenshot.
pub(in crate::shell) struct AttachMenu {
    pub open: bool,
    pub on_open_change: OpenChange,
    pub screenshot: Action,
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
    let can_send = !busy && (!input.is_empty(cx) || (actions.add.is_some() && !input.files.is_empty()));

    let remove = actions.remove.clone();
    let note = actions.note.clone();
    let chips = composer::chips_noted(id, &input.files, move |file| note.as_ref().and_then(|note| note(file)), theme, |_| None, |ix| {
        let remove = remove.clone();
        Rc::new(move |window, cx| remove(ix, window, cx))
    });

    let attach = actions.attach.clone().map(|attach| match actions.menu.as_ref() {
        Some(menu) => {
            let change = menu.on_open_change.clone();
            let (files, screenshot) = (attach.clone(), menu.screenshot.clone());
            composer::attach_menu(id, menu.open, theme, move |open, window, cx| change(open, window, cx), Rc::new(move |window, cx| files(window, cx)), Rc::new(move |window, cx| screenshot(window, cx)), None)
        },
        None => probed(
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
        ),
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
    let (add, add_drop, open_files) = (actions.add.clone(), actions.add.clone(), actions.attach.clone());
    let pickers = actions.pickers;
    let text = input.text.clone();
    composer::frame(theme)
        // The same keys as every box: Return sends (⇧↵ breaks the line, an IME's Return is its
        // own), ⌘V with a picture attaches it, ⌘U picks files, Esc leaves.
        .capture_key_down(move |event: &KeyDownEvent, window, cx| {
            use crate::shell::molecules::attachments::{self, BoxKey};
            let (composing, focused) = (text.read(cx).is_composing(), text.read(cx).is_focused(window));
            match attachments::box_key(&event.keystroke, composing, focused, event.keystroke.modifiers.secondary(cx)) {
                Some(BoxKey::Send) => {
                    cx.stop_propagation();
                    if can_send {
                        on_enter(window, cx);
                    }
                },
                Some(BoxKey::PastePicture) if add.is_some() => {
                    if let Some(Ok(path)) = attachments::clipboard_picture(cx) {
                        cx.stop_propagation();
                        if let Some(add) = &add {
                            add(vec![path], window, cx);
                        }
                    }
                },
                Some(BoxKey::Attach) => {
                    if let Some(open) = &open_files {
                        cx.stop_propagation();
                        open(window, cx);
                    }
                },
                Some(BoxKey::Leave) => {
                    cx.stop_propagation();
                    window.blur(cx);
                },
                _ => {},
            }
        })
        // Files dropped on the box attach as + does.
        .when(add_drop.is_some(), |this| {
            let add = add_drop.clone();
            this.on_drop(move |paths: &gpui::ExternalPaths, window, cx| {
                if let Some(add) = &add {
                    add(paths.paths().to_vec(), window, cx);
                }
            })
            .drag_over::<gpui::ExternalPaths>(|style, _, _, _| style.border_color(crate::tokens::brand::fox_orange()))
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
