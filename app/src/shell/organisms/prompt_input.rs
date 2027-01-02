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
    pub fn new(placeholder: impl Into<gpui::SharedString>, cx: &mut Context<Shell>) -> Self {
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
    /// New task: a task drafted at the chat's right, from what is typed.
    pub new_task: Option<Action>,
}

/// Who answers, for the footer: their faces, then the words ("Fern answers"). When the footer
/// is too tight for the words beside the pills, only the faces show (the words as the tip).
pub(in crate::shell) struct WhoLine {
    pub faces: Vec<AnyElement>,
    pub words: String,
}

thread_local! {
    /// Per box (its `id`): whether its who line shows only faces, and how wide its words were
    /// when last shown (to know when they fit again).
    static TIGHT: std::cell::RefCell<std::collections::HashMap<&'static str, (bool, f32)>> = Default::default();
}

/// Whether box `id`'s who line shows only faces.
fn faces_only(id: &'static str) -> bool {
    TIGHT.with(|tight| tight.borrow().get(id).is_some_and(|(only, _)| *only))
}

/// After a frame: from the footer's parts (attach, who, the pills' group, and the pills
/// themselves), whether the words still fit. Too tight (the pills wrapped, or under 12px to
/// spare) hides them; room for them again with 24px to spare shows them. A change redraws.
fn settle(id: &'static str, who_words: Option<f32>, group: gpui::Bounds<gpui::Pixels>, pills: &[gpui::Bounds<gpui::Pixels>], window: &mut Window) {
    let Some(first) = pills.first() else { return };
    let wrapped = pills.iter().any(|pill| pill.origin.y > first.origin.y + px(4.0));
    let used = pills.iter().filter(|pill| pill.origin.y <= first.origin.y + px(4.0)).map(|pill| pill.right()).fold(first.left(), |a, b| a.max(b)) - first.left();
    let spare = f32::from(group.size.width - used);
    let changed = TIGHT.with(|tight| {
        let mut tight = tight.borrow_mut();
        let (only, words) = tight.get(id).copied().unwrap_or((false, 0.0));
        let words = who_words.unwrap_or(words);
        let now = if only { wrapped || spare < words + 24.0 } else { wrapped || spare < 12.0 };
        tight.insert(id, (now, words));
        now != only
    });
    if changed {
        window.refresh();
    }
}

thread_local! {
    /// Per box: the width its pills' group had last frame.
    static GROUP: std::cell::RefCell<std::collections::HashMap<&'static str, f32>> = Default::default();
}

/// The width of box `id`'s pills' group (last frame's, else what the pills span).
fn window_group_width(id: &'static str, spanned: gpui::Bounds<gpui::Pixels>) -> gpui::Pixels {
    GROUP.with(|width| width.borrow().get(id).copied()).map(px).unwrap_or(spanned.size.width)
}

/// The box: `id` prefixes its probes (`{id}-attach`, `{id}-send`, `{id}-file-{n}`, `{id}-mic`).
/// `who` is the line naming who answers. An answer on its way never stops you sending: what you
/// send overrides it.
/// Built from the shared composer parts (molecules::composer).
pub(in crate::shell) fn prompt_input(
    id: &'static str,
    input: &PromptInput,
    who: Option<WhoLine>,
    actions: PromptActions,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    use crate::shell::molecules::composer;
    let muted_fg = theme.muted_foreground;
    let can_send = !input.is_empty(cx) || (actions.add.is_some() && !input.files.is_empty());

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
            composer::attach_menu(id, menu.open, theme, move |open, window, cx| change(open, window, cx), Rc::new(move |window, cx| files(window, cx)), Rc::new(move |window, cx| screenshot(window, cx)), None, menu.new_task.clone())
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
            "ds" => "ds-send",
            "dsc" => "dsc-send",
            "ds-reply" => "ds-reply-send",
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
        .child({
            // Who answers on the left; the pills, mic and send on the right, wrapping onto more
            // rows (right-aligned) when they don't fit. A tight footer shows only the faces.
            // A line with no faces keeps its words.
            let only = faces_only(id) && who.as_ref().is_some_and(|who| !who.faces.is_empty());
            let who = who.map(|who| {
                let words = who.words.clone();
                let line = composer::who_line(who.faces, if only { String::new() } else { who.words }, theme);
                let line = if only { Tooltip::new((id, 4usize), words).trigger(line).into_any_element() } else { line.into_any_element() };
                probed(format!("{id}-who"), line)
            });
            let count = pickers.len() + 2;
            composer::footer()
                .children(attach)
                .child(div().flex_none().flex().children(who))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .items_center()
                        .gap_2()
                        .children(pickers)
                        .child(mic)
                        .child(send)
                        .on_children_prepainted(move |bounds, window, _| {
                            if bounds.len() == count {
                                let group = bounds.iter().fold(bounds[0], |a, b| a.union(b));
                                // The group's own width: what it spans plus what its row leaves.
                                settle(id, None, gpui::Bounds { origin: group.origin, size: gpui::size(window_group_width(id, group), group.size.height) }, &bounds, window);
                            }
                        }),
                )
                .on_children_prepainted(move |bounds, _, _| {
                    // [attach?, who?, group]: the group's real width, for the pills' prepaint next frame.
                    if let Some(group) = bounds.last() {
                        GROUP.with(|width| width.borrow_mut().insert(id, f32::from(group.size.width)));
                    }
                    if let Some(who) = bounds.len().checked_sub(2).and_then(|at| bounds.get(at)).filter(|_| !only) {
                        TIGHT.with(|tight| tight.borrow_mut().entry(id).or_insert((false, 0.0)).1 = f32::from(who.size.width));
                    }
                })
        })
        .into_any_element()
}
