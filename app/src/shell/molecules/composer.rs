//! The composer every chat box is made of (channel, thread, a task's chat, a DM, a Reply), after
//! the AI Elements boards (aiel-composer-*) and hyuskui's Prompt Input: an 18px-cornered box on
//! input/50, a row of attachment chips, the text, and a footer with + (attach menu), who answers,
//! the pills of the one bot that answers, and a 32px send circle.
//!
//! Pills (context, model, effort) show only where ONE bot answers (task chat, DM, Reply);
//! a channel's box has none, as several bots may answer it.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, FontWeight, IntoElement, Pixels, RenderOnce, SharedString, Window, anchored, deferred, div,
    prelude::*, px,
};
use loomfox_core::run_trace::ContextUse;

use crate::shell::molecules::attachments::{describe, is_image};
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{ARROW_UP, FILE_TEXT, IMAGE, MONITOR, PLUS, SQUARE_CHECK, X, icon};
use crate::tokens::theme::Theme;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::{Align, Side, placement};

/// A click or menu choice; it gets the window and app.
pub(in crate::shell) type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a menu choice or chip does on the page: it gets the page, the window and its context.
pub(in crate::shell) type PageAct = Box<dyn Fn(&mut crate::shell::Shell, &mut Window, &mut gpui::Context<crate::shell::Shell>)>;

/// Ink on the send circle (the board's #160C04).
fn ink() -> gpui::Hsla {
    gpui::rgb(0x160C04).into()
}

/// The box itself: radius 18, input at 50%, a border that lights while it is the drop target.
pub(in crate::shell) fn frame(theme: &Theme) -> gpui::Div {
    div().w_full().flex().flex_col().rounded(px(18.0)).border_1().border_color(theme.border).bg(theme.input.opacity(0.5))
}

/// The text area's place: at least 64px tall, 12px padding.
pub(in crate::shell) fn text_area(id: String, input: impl IntoElement) -> AnyElement {
    probed(id, div().w_full().min_h(px(64.0)).p_3().child(input))
}

/// The footer row: px 10, pt 6, pb 8.
pub(in crate::shell) fn footer() -> gpui::Div {
    div().flex().items_center().gap_2().px(px(10.0)).pt(px(6.0)).pb_2()
}

/// The row of attachment chips above the text (nothing when there are none).
pub(in crate::shell) fn chips_row(chips: Vec<AnyElement>) -> Option<AnyElement> {
    (!chips.is_empty()).then(|| div().flex().flex_wrap().gap_2().px(px(10.0)).pt_2().pb(px(6.0)).children(chips).into_any_element())
}

/// One attachment: a 32px tile (the picture, or a file glyph), its name, its kind and size, and
/// a 24px remove button. `open` (a picture's preview) is the tile's and name's click.
/// With a `note`, the note takes the place of the kind and size, in the warning colour: why the
/// one who answers can't open this file ("Grok can't answer here"), so it never fails
/// silently.
pub(in crate::shell) fn chip_noted(id: String, file: &Path, note: Option<String>, theme: &Theme, open: Option<Handler>, remove: Handler) -> AnyElement {
    let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let tile = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(32.0))
        .rounded(px(10.0))
        .overflow_hidden()
        .bg(theme.muted)
        .map(|tile| {
            if is_image(file) {
                tile.child(gpui::img(file.to_path_buf()).size(px(32.0)).object_fit(gpui::ObjectFit::Cover))
            } else {
                tile.child(icon(FILE_TEXT).size(px(16.0)).text_color(theme.muted_foreground))
            }
        });
    let text = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(div().truncate().text_size(px(12.0)).line_height(px(15.0)).font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(name))
        .child(match note {
            Some(note) => probed(format!("{id}-note"), div().truncate().text_size(px(11.5)).line_height(px(15.0)).text_color(crate::tokens::brand::fox_orange()).child(note)),
            None => div().truncate().text_size(px(11.5)).line_height(px(15.0)).text_color(theme.muted_foreground).child(describe(file)).into_any_element(),
        });
    let hover = theme.muted;
    let body = div()
        .id(SharedString::from(format!("{id}-body")))
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(10.0))
        .child(tile)
        .child(text)
        .when_some(open, |this, open| this.cursor_pointer().on_click(move |_, window, cx| open(window, cx)));
    probed(
        id.clone(),
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .min_w(px(160.0))
            .max_w(px(280.0))
            .pl(px(6.0))
            .pr(px(8.0))
            .py(px(6.0))
            .rounded(px(18.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(body)
            .child(probed(
                format!("{id}-x"),
                div()
                    .id(SharedString::from(format!("{id}-remove")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(24.0))
                    .rounded_full()
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .child(icon(X).size(px(14.0)).text_color(theme.muted_foreground))
                    .on_click(move |_, window, cx| remove(window, cx)),
            )),
    )
}

/// The chips for held `files`, each removable by its index.
pub(in crate::shell) fn chips(id: &str, files: &[PathBuf], theme: &Theme, open: impl Fn(usize) -> Option<Handler>, remove: impl Fn(usize) -> Handler) -> Option<AnyElement> {
    chips_noted(id, files, |_| None, theme, open, remove)
}

/// [`chips`], each with the note `note` gives its file ([`chip_noted`]).
pub(in crate::shell) fn chips_noted(
    id: &str,
    files: &[PathBuf],
    note: impl Fn(&Path) -> Option<String>,
    theme: &Theme,
    open: impl Fn(usize) -> Option<Handler>,
    remove: impl Fn(usize) -> Handler,
) -> Option<AnyElement> {
    chips_row(files.iter().enumerate().map(|(ix, file)| chip_noted(format!("{id}-file-{ix}"), file, note(file), theme, open(ix), remove(ix))).collect())
}

/// The files a sent message came with: pictures as pictures, other files as chips, each
/// showing the file in its folder when clicked.
pub(in crate::shell) fn message_files(id: &str, files: &[PathBuf], theme: &Theme) -> Option<AnyElement> {
    (!files.is_empty()).then(|| {
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .mt_1()
            .children(files.iter().enumerate().map(|(k, path)| {
                let key = format!("{id}-file-{k}");
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let reveal = path.clone();
                let tile = if is_image(path) {
                    div().w(px(160.0)).h(px(120.0)).rounded_lg().overflow_hidden().border_1().border_color(theme.border).child(gpui::img(path.clone()).size_full().object_fit(gpui::ObjectFit::Cover))
                } else {
                    div().px_2().py_0p5().rounded_md().border_1().border_color(theme.border).bg(brand::panel_raised()).text_xs().child(name)
                };
                probed(
                    key.clone(),
                    div().id(SharedString::from(key)).cursor_pointer().child(tile).on_click(move |_, _, _| crate::shell::organisms::projects::reveal(&reveal)),
                )
            }))
            .into_any_element()
    })
}

/// The send circle: 32px in the app's orange, dimmed while there is nothing to send.
pub(in crate::shell) fn send_circle(id: &'static str, enabled: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    probed(
        id,
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(32.0))
            .rounded_full()
            .bg(brand::fox_orange())
            .text_color(ink())
            .when(!enabled, |this| this.opacity(0.45))
            .when(enabled, |this| this.cursor_pointer().hover(|style| style.opacity(0.9)).on_click(on_click))
            .child(icon(ARROW_UP).size(px(16.0)).text_color(ink())),
    )
}

/// The round outlined + that opens the attach menu: Photos & Files (⌘U), Screenshot, then
/// Mention a bot (@) where there is one to mention, then New task where a chat can draft one
/// at its right. 192 wide, above the button, Esc closes.
#[allow(clippy::too_many_arguments)]
pub(in crate::shell) fn attach_menu(
    id: &'static str,
    open: bool,
    theme: &Theme,
    on_open_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    files: Handler,
    screenshot: Handler,
    mention: Option<Handler>,
    new_task: Option<Handler>,
) -> AnyElement {
    let (fg, muted, accent) = (theme.foreground, theme.muted_foreground, theme.accent);
    let trigger = probed(
        format!("{id}-attach"),
        div()
            .id(SharedString::from(format!("{id}-plus")))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(32.0))
            .rounded_full()
            .border_1()
            .border_color(gpui::rgb(0x303032))
            .cursor_pointer()
            .text_color(muted)
            .hover(move |style| style.bg(accent).text_color(fg))
            .when(open, |this| this.bg(accent).text_color(fg))
            .child(icon(PLUS).size(px(16.0)).text_color(muted)),
    );
    let mut menu = DropdownMenu::new(SharedString::from(format!("{id}-attach-menu")), open)
        .side(Side::Top)
        .align(Align::Start)
        .width(px(192.0))
        .trigger(trigger)
        .on_open_change(on_open_change)
        .item(MenuItem::new("Photos & Files").icon(icon(IMAGE).size(px(16.0)).text_color(muted)).shortcut("⌘U").on_select(move |_, window, cx| files(window, cx)))
        .item(MenuItem::new("Screenshot").icon(icon(MONITOR).size(px(16.0)).text_color(muted)).on_select(move |_, window, cx| screenshot(window, cx)));
    if let Some(mention) = mention {
        menu = menu.separator().item(
            MenuItem::new("Mention a bot")
                .icon(div().flex().flex_none().items_center().justify_center().size(px(16.0)).text_sm().text_color(muted).child("@"))
                .shortcut("@")
                .on_select(move |_, window, cx| mention(window, cx)),
        );
    }
    if let Some(new_task) = new_task {
        menu = menu.separator().item(
            MenuItem::new(t!("tasks.new_task").into_owned())
                .icon(icon(SQUARE_CHECK).size(px(16.0)).text_color(muted))
                .on_select(move |_, window, cx| new_task(window, cx)),
        );
    }
    probed(format!("{id}-attach-menu"), menu.into_any_element())
}

/// Who answers: their faces (18px, overlapping) and the words, "Mira answers".
pub(in crate::shell) fn who_line(faces: Vec<AnyElement>, words: String, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap_2()
        .text_color(theme.muted_foreground)
        .child(div().flex().flex_none().items_center().children(faces.into_iter().enumerate().map(|(ix, face)| div().flex_none().when(ix > 0, |this| this.ml(px(-4.0))).child(face))))
        .child(div().min_w_0().truncate().whitespace_nowrap().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).child(words))
}

/// A 32px pill. `name` is a muted caption before the value ("Effort Medium"); `filled` is the
/// context pill's look, the others are outlined.
pub(in crate::shell) fn pill(name: Option<String>, value: String, filled: bool, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .h(px(32.0))
        .px_3()
        .rounded_full()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .when(filled, |this| this.bg(theme.muted))
        .when(!filled, |this| this.border_1().border_color(theme.border))
        .children(name.map(|name| div().text_color(theme.muted_foreground).child(name)))
        .child(value)
}

/// "10.7k": thousands with one decimal, under a thousand as is.
fn thousands(n: u64) -> String {
    if n >= 1000 { format!("{:.1}k", n as f64 / 1000.0) } else { n.to_string() }
}

/// "128k" for a window: whole thousands.
fn window_words(n: u64) -> String {
    if n >= 1000 { format!("{}k", n / 1000) } else { n.to_string() }
}

/// What the context card lists: (label, tokens) for the numbers its session reported (cached is
/// left out when none).
pub(in crate::shell) fn context_rows(context: &ContextUse) -> Vec<(&'static str, u64)> {
    let mut rows = vec![("Input", context.input)];
    if context.cached > 0 {
        rows.push(("Cached", context.cached));
    }
    rows.push(("Output", context.output));
    rows
}

/// The "8% context" pill with its hover card (10.7k / 128k, a bar, and the rows), from a real
/// session's usage. None when the session's model has no known window or it has reported nothing.
pub(in crate::shell) fn context_pill(id: &str, context: &ContextUse, session_line: String, theme: &Theme) -> Option<AnyElement> {
    let percent = context.percent()?;
    let window = context.window?;
    Some(probed(
        format!("{id}-context"),
        ContextHover {
            id: SharedString::from(format!("{id}-context-hover")),
            trigger: pill(None, format!("{percent}% context"), true, theme).font_features(crate::tokens::fonts::numeric()).into_any_element(),
            card: ContextCard { used: context.used(), window, rows: context_rows(context), line: session_line, theme: theme.clone() },
        }
        .into_any_element(),
    ))
}

/// The card: Context and "10.7k / 128k", an 8px bar, then the rows and where the numbers come from.
#[derive(Clone)]
struct ContextCard {
    used: u64,
    window: u64,
    rows: Vec<(&'static str, u64)>,
    line: String,
    theme: Theme,
}

impl ContextCard {
    fn render(self) -> gpui::Div {
        let theme = self.theme;
        let percent = (self.used as f32 * 100.0 / self.window.max(1) as f32).clamp(0.0, 100.0);
        let row = |label: &'static str, tokens: u64| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .line_height(px(20.0))
                .child(div().text_color(theme.muted_foreground).child(label))
                .child(div().font_features(crate::tokens::fonts::numeric()).child(thousands(tokens)))
        };
        div()
            .w(px(256.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p_3()
            .rounded(px(14.0))
            .border_1()
            .border_color(theme.border)
            .bg(gpui::rgb(0x161618))
            .text_sm()
            .text_color(theme.foreground)
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .line_height(px(20.0))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Context"))
                    .child(div().text_color(theme.muted_foreground).font_features(crate::tokens::fonts::numeric()).child(format!("{} / {}", thousands(self.used), window_words(self.window)))),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(8.0))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.muted)
                    .child(div().absolute().left_0().top_0().bottom_0().w(gpui::relative(percent / 100.0)).rounded_full().bg(brand::fox_orange())),
            )
            .child(div().flex().flex_col().children(self.rows.iter().map(|(label, tokens)| row(label, *tokens))))
            .child(div().text_xs().text_color(theme.muted_foreground).child(self.line))
    }
}

/// The pill and, while the pointer rests on it, the card above (aligned to its right edge).
#[derive(IntoElement)]
struct ContextHover {
    id: SharedString,
    trigger: AnyElement,
    card: ContextCard,
}

#[derive(Default)]
struct HoverState {
    hovered: bool,
    bounds: Option<Bounds<Pixels>>,
}

impl RenderOnce for ContextHover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| HoverState::default());
        let (hovered, bounds) = {
            let state = state.read(cx);
            (state.hovered, state.bounds)
        };
        let card = bounds.filter(|_| hovered).map(|bounds| {
            let (anchor, corner, offset) = placement(Side::Top, Align::End);
            deferred(anchored().attach(bounds, corner).anchor(anchor).offset(offset).snap_to_window_with_margin(px(8.0)).child(self.card.render())).with_priority(3)
        });
        let hover_state = state.clone();
        div()
            .flex()
            .on_children_prepainted({
                let state = state.clone();
                move |bounds, _, cx| {
                    state.update(cx, |state, cx| {
                        let first = bounds.first().copied();
                        if state.bounds != first {
                            state.bounds = first;
                            cx.notify();
                        }
                    });
                }
            })
            .id(self.id)
            .child(div().id("context-trigger").on_hover(move |hovered, _, cx| hover_state.update(cx, |state, cx| {
                state.hovered = *hovered;
                cx.notify();
            })).child(self.trigger))
            .children(card)
    }
}

/// An agent, model or effort pill: a logo (`lead`: the agent's or the model maker's mark), a
/// `name` caption (effort), the value and a chevron, 32px, outlined.
pub(in crate::shell) fn picker_pill(id: String, lead: Option<AnyElement>, name: Option<String>, value: String, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let hover = theme.accent;
    let pill = match lead {
        Some(lead) => div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h(px(32.0))
            .pl(px(8.0))
            .pr_3()
            .rounded_full()
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground)
            .border_1()
            .border_color(theme.border)
            .child(lead)
            .child(value),
        None => pill(name, value, false, theme),
    };
    pill.gap_1p5()
        .child(icon(crate::tokens::icons::CHEVRON_DOWN).size(px(14.0)).text_color(theme.muted_foreground))
        .id(SharedString::from(id))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_lists_what_the_session_reported() {
        let context = ContextUse { model: "claude-sonnet-4".into(), input: 8_400, cached: 0, output: 1_300, window: Some(128_000) };
        assert_eq!(context_rows(&context), [("Input", 8_400), ("Output", 1_300)]);
        let cached = ContextUse { cached: 1_000, ..context.clone() };
        assert_eq!(context_rows(&cached), [("Input", 8_400), ("Cached", 1_000), ("Output", 1_300)]);
        assert_eq!(thousands(10_700), "10.7k");
        assert_eq!(thousands(980), "980");
        assert_eq!(window_words(128_000), "128k");
    }

    /// Pills (context, model, effort) belong to boxes where ONE bot answers; a channel's box,
    /// which several bots may answer, builds none.
    #[test]
    fn a_channels_box_has_no_pills() {
        let channels = include_str!("../pages/channels.rs");
        let code = channels.split("#[cfg(test)]").next().unwrap();
        assert!(!code.contains("bot_pickers(") && !code.contains("self.context_of("));
        for single in [include_str!("../pages/task_page.rs"), include_str!("../pages/reply_page.rs"), include_str!("../organisms/workflow_chat.rs")] {
            assert!(single.contains("bot_pickers("));
        }
    }

    /// The pill's percent and card come from the session's own numbers; with no known window
    /// there is nothing honest to show, so no pill.
    #[test]
    fn the_context_pill_hides_without_a_window() {
        let theme = crate::tokens::theme::Theme::dark();
        let known = ContextUse { model: "claude-sonnet-4".into(), input: 8_400, cached: 6_000, output: 1_300, window: Some(200_000) };
        assert_eq!(known.percent(), Some(8));
        assert!(context_pill("tp", &known, "Mira's Claude Code session for OPN-1.".into(), &theme).is_some());
        let unknown = ContextUse { window: None, ..known };
        assert!(context_pill("tp", &unknown, String::new(), &theme).is_none());
    }

    /// A window holding only the + menu, open or closed as its own state says.
    struct Attaching {
        open: bool,
    }

    impl gpui::Render for Attaching {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let this = cx.entity().downgrade();
            let noop: Handler = Rc::new(|_, _| {});
            div().size_full().p_4().pt(px(300.0)).child(attach_menu(
                "test",
                self.open,
                &Theme::dark(),
                move |open, _, cx| {
                    let open = *open;
                    let _ = this.update(cx, |this, cx| {
                        this.open = open;
                        cx.notify();
                    });
                },
                noop.clone(),
                noop,
                None,
                None,
            ))
        }
    }

    /// Esc closes the + menu when focus is still on the + that was clicked (the menu panel takes
    /// focus only a couple of frames after it opens).
    #[gpui::test]
    fn escape_closes_the_attach_menu(cx: &mut gpui::TestAppContext) {
        cx.update(crate::tokens::theme::init);
        let (view, cx) = cx.add_window_view(|_, _| Attaching { open: false });
        cx.run_until_parked();
        cx.simulate_click(gpui::point(px(32.0), px(316.0)), gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(view.read_with(cx, |view, _| view.open), "a click on + opens the menu");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!view.read_with(cx, |view, _| view.open), "Esc closes it");
    }
}
