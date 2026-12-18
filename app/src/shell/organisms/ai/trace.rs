//! The pieces a bot's turn is drawn from, after hyuskui's AI Elements (Message, Trace, Terminal,
//! Test Results, Stack Trace, Confirmation, Checkpoint, Suggestion), in Loomfox's colours: a
//! trace line (a 28px row: chevron, mark, words), the guide its nested rows hang from, a command's
//! output panel, your message as a muted bubble with the line under it, a turn's header, the
//! working row, the actions under an answer, an Item card, a checkpoint marker and suggestion
//! chips. They draw what they are given; [`super::model`] decides what that is.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt, AnyElement, App, ClipboardItem, Context, FontWeight, Hsla, SharedString, StyledText, Transformation, div,
    percentage, prelude::*, px,
};

use loomfox_core::run_trace::State;

use crate::shell::Shell;
use crate::shell::organisms::selectable_text;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_RIGHT, CIRCLE_CHECK, icon};
use crate::tokens::theme::Theme;
use crate::ui::motion;
use crate::ui::popover::cubic_bezier;

/// The boards' greys: words a step says (dim) and the guide nested rows hang from.
pub(in crate::shell) fn dim() -> Hsla {
    gpui::rgb(0x8E8D91).into()
}

/// A trace line's words when done.
pub(in crate::shell) fn ink() -> Hsla {
    gpui::rgb(0xE8E7EA).into()
}

/// Your bubble, and the fill of chips and inline code.
pub(in crate::shell) fn muted_fill() -> Hsla {
    gpui::rgb(0x1E1E21).into()
}

/// Outputs, diffs and the composer: the input fill at half.
pub(in crate::shell) fn well() -> Hsla {
    gpui::rgb(0x141416).into()
}

fn guide() -> Hsla {
    gpui::rgb(0x232326).into()
}

/// How long a chevron takes to turn, on `cubic-bezier(0.4, 0, 0.2, 1)`.
const TURN: Duration = Duration::from_millis(150);
/// Your message rises this far while it fades in, over [`RISE`].
const RISE_BY: f32 = 10.0;
const RISE: Duration = Duration::from_millis(260);

/// A list's messages drawn so far, and when the new ones began rising.
type Risen = (Vec<String>, HashMap<String, Instant>);

thread_local! {
    /// When each chevron was last turned, while its turn plays.
    static TURNED: RefCell<HashMap<String, Instant>> = RefCell::default();
    /// Each list's messages drawn so far, and when the new ones began rising (see [`rising`]).
    static RISEN: RefCell<HashMap<String, Risen>> = RefCell::default();
}

/// A trace line's words: the bold part, a command or path in mono after it, then the dim part.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) struct Words {
    pub bold: String,
    pub mono: Option<String>,
    pub dim: Option<String>,
}

pub(in crate::shell) fn words(bold: impl Into<String>, mono: Option<String>, dim: Option<String>) -> Words {
    Words { bold: bold.into(), mono, dim }
}

/// A line's colour for its state: running amber, failed red, done in ink.
pub(in crate::shell) fn state_color(state: State) -> Hsla {
    match state {
        State::Running => brand::working(),
        State::Failed => brand::failed(),
        State::Done | State::Stopped => ink(),
    }
}

/// The chevron: right when folded, down when open, turning in 150ms after a click (at once under
/// Reduce Motion). Empty space when there is nothing under the row.
fn chevron(key: &str, more: bool, open: bool, cx: &App) -> AnyElement {
    let slot = div().flex_none().w(px(16.0)).flex().justify_center().text_color(dim());
    if !more {
        return slot.into_any_element();
    }
    let turned = TURNED.with(|turned| turned.borrow().get(key).copied()).filter(|at| at.elapsed() < TURN);
    let (from, to) = if open { (0.0, 0.25) } else { (0.25, 0.0) };
    // An svg takes no colour from its parent.
    let mark = icon(CHEVRON_RIGHT).size(px(14.0)).text_color(dim());
    let mark = match turned.filter(|_| !motion::reduced(cx)) {
        Some(at) => {
            // A new id per turn, so each click plays once.
            let id = SharedString::from(format!("{key}-chev-{:?}", at));
            mark.with_animation(id, Animation::new(TURN).with_easing(|t| cubic_bezier(0.4, 0.0, 0.2, 1.0, t)), move |mark, t| {
                mark.with_transformation(Transformation::rotate(percentage(from + (to - from) * t)))
            })
            .into_any_element()
        },
        None => mark.with_transformation(Transformation::rotate(percentage(to))).into_any_element(),
    };
    slot.child(mark).into_any_element()
}

/// Turns `key`'s chevron from now (see [`chevron`]).
fn mark_turned(key: &str) {
    TURNED.with(|turned| {
        let mut turned = turned.borrow_mut();
        turned.retain(|_, at| at.elapsed() < TURN);
        turned.insert(key.to_string(), Instant::now());
    });
}

/// Rows hang under their parent from a 1px guide, indented to its words.
pub(in crate::shell) fn kids(children: Vec<AnyElement>) -> AnyElement {
    div()
        .ml(px(7.0))
        .pl(px(16.0))
        .pt(px(2.0))
        .pb(px(6.0))
        .border_l_1()
        .border_color(guide())
        .flex()
        .flex_col()
        .gap(px(6.0))
        .children(children)
        .into_any_element()
}

/// Your message: a muted bubble at the end of the column, its line (delivery) under it.
pub(in crate::shell) fn bubble(body: AnyElement, line: Option<AnyElement>) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(6.0))
        .child(
            div()
                .max_w(relative_width(0.76))
                .px(px(14.0))
                .py(px(9.0))
                .rounded(px(18.0))
                .bg(muted_fill())
                .text_size(px(14.0))
                .line_height(px(20.0))
                .text_color(gpui::rgb(0xF6F5F4))
                .child(body),
        )
        .children(line)
        .into_any_element()
}

fn relative_width(share: f32) -> gpui::DefiniteLength {
    gpui::relative(share)
}

/// The line under your message: a mark, then words, in its tone's colour.
pub(in crate::shell) fn delivery_line(mark: AnyElement, words: String, color: Hsla) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.0))
        .line_height(px(16.0))
        .font_weight(FontWeight::MEDIUM)
        .font_features(crate::tokens::fonts::numeric())
        .text_color(color)
        .max_w_full()
        .child(div().flex_none().child(mark))
        // A long reason (held: why) wraps in the column instead of running past its edge.
        .child(div().min_w_0().child(words))
        .into_any_element()
}

/// A bot's turn's head: its portrait, its name, its role, who wrote it after the role (the
/// agent's mark, then its words: "Fern  Engineer  [mark] Codex · gpt-5-codex"), and when the
/// turn began in mono.
pub(in crate::shell) fn message_head_by(face: AnyElement, name: AnyElement, role: Option<String>, by: Option<(AnyElement, String)>, time: Option<String>) -> AnyElement {
    let role = role.filter(|role| !role.is_empty());
    // The agent's mark separates the role from its words, on one row or two.
    let by = by.map(|(mark, words)| div().flex().flex_none().items_center().gap(px(5.0)).child(mark).child(words));
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.5))
        .text_color(dim())
        .child(div().flex_none().child(face))
        .child(div().flex_none().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(gpui::rgb(0xF6F5F4)).child(name))
        // Role and who wrote it wrap onto a second row in a narrow column; a role too long for
        // its row on its own ends in …, so it never runs under the time.
        .child(div().flex().flex_1().flex_wrap().items_center().gap_x(px(8.0)).min_w_0().children(role.map(|role| div().min_w_0().truncate().debug_selector(|| "head-role".into()).child(role))).children(by))
        .children(time.map(|time| div().flex_none().debug_selector(|| "head-time".into()).font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(11.5)).child(time)))
        .into_any_element()
}

/// A paragraph of a bot's answer: 14 on a 22.75 line.
pub(in crate::shell) fn answer(body: AnyElement) -> AnyElement {
    div().w_full().min_w_0().max_w(px(640.0)).text_size(px(14.0)).line_height(px(22.75)).text_color(ink()).child(body).into_any_element()
}

/// Which of `keys` (a list's messages, as drawn this frame) rise in now, and since when: one
/// that was not there last time starts rising, and keeps rising for [`RISE`]. The first draw of
/// a list rises nothing.
pub(in crate::shell) fn rising(list: &str, keys: &[String]) -> HashMap<String, Instant> {
    RISEN.with(|risen| {
        let mut risen = risen.borrow_mut();
        let Some(seen) = risen.get_mut(list) else {
            risen.insert(list.to_string(), (keys.to_vec(), HashMap::new()));
            return HashMap::new();
        };
        let (known, started) = seen;
        for key in keys {
            if !known.contains(key) {
                known.push(key.clone());
                started.insert(key.clone(), Instant::now());
            }
        }
        started.retain(|_, at| at.elapsed() < RISE);
        started.clone()
    })
}

/// Rises `element` 10px while it fades in over 260ms from `since` (see [`rising`]); under Reduce
/// Motion it only fades, briefly.
pub(in crate::shell) fn rise_in(key: &str, since: Option<Instant>, element: AnyElement, cx: &App) -> AnyElement {
    let Some(since) = since else { return element };
    let reduced = motion::reduced(cx);
    let length = if reduced { motion::REDUCED } else { RISE };
    if since.elapsed() >= length {
        return element;
    }
    div()
        .relative()
        .child(element)
        .with_animation(
            SharedString::from(format!("rise-{key}-{since:?}")),
            Animation::new(length).with_easing(|t| cubic_bezier(0.16, 1.0, 0.3, 1.0, t)),
            move |this, t| this.top(px(motion::slide(RISE_BY, t, reduced))).opacity(t),
        )
        .into_any_element()
}

/// A 28px round ghost button with a 16px icon (wrap it in [`tip`] for its tooltip).
pub(in crate::shell) fn icon_button(id: String, glyph: &'static [u8], on: bool) -> gpui::Stateful<gpui::Div> {
    // An svg takes no colour from its parent: it lights up through the button's group.
    let group = SharedString::from(format!("{id}-btn"));
    div()
        .id(SharedString::from(id))
        .group(group.clone())
        .flex_none()
        .size(px(28.0))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(if on { brand::cream() } else { dim() })
        .hover(|this| this.bg(muted_fill()).text_color(gpui::rgb(0xF6F5F4)))
        .active(|this| this.top(px(1.0)))
        .child(icon(glyph).size(px(16.0)).text_color(if on { brand::cream() } else { dim() }).group_hover(group, |this| this.text_color(gpui::rgb(0xF6F5F4))))
}

/// `trigger` with its tooltip.
pub(in crate::shell) fn tip(id: String, words: impl Into<SharedString>, trigger: impl IntoElement) -> AnyElement {
    crate::ui::tooltip::Tooltip::new(SharedString::from(id), words).trigger(trigger).into_any_element()
}

/// A pill button: 28 tall (24 for `small`), rounded, a hairline border; `primary` fills it orange.
pub(in crate::shell) fn pill(id: String, label: impl Into<SharedString>, primary: bool, small: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(id))
        .flex_none()
        .h(px(if small { 24.0 } else { 28.0 }))
        .px(px(if small { 10.0 } else { 12.0 }))
        .rounded_full()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(if small { 12.0 } else { 13.0 }))
        .font_weight(if primary { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
        .whitespace_nowrap()
        .cursor_pointer()
        .border_1()
        .when(primary, |this| this.border_color(brand::fox_orange()).bg(brand::fox_orange()).text_color(gpui::rgb(0x160C04)).hover(|this| this.opacity(0.85)))
        .when(!primary, |this| {
            this.border_color(gpui::rgb(0x303032)).text_color(if small { gpui::rgb(0xAAA9AD) } else { gpui::rgb(0xF6F5F4) }).hover(|this| this.bg(muted_fill()))
        })
        .child(label.into())
}

impl Shell {
    /// Whether trace row `key` is open: your click, else `default`.
    pub(in crate::shell) fn ai_open(&self, key: &str, default: bool) -> bool {
        self.ch.trace_open.get(key).copied().unwrap_or(default)
    }

    /// The mark for a state: the spinner while it runs, else `still`, red when it failed.
    pub(in crate::shell) fn ai_mark(&self, key: &str, state: State, still: &'static [u8], theme: &Theme, cx: &App) -> AnyElement {
        match state {
            State::Running => crate::shell::molecules::chat::spin(format!("{key}-spin"), theme, cx),
            State::Failed => icon(still).size(px(14.0)).text_color(brand::failed()).into_any_element(),
            State::Done | State::Stopped => icon(still).size(px(14.0)).text_color(gpui::rgb(0xAAA9AD)).into_any_element(),
        }
    }

    /// A trace line: the chevron (when `more`), the mark, then the words; 28 tall, its words in its
    /// state's colour. A click on a line with more opens or folds it. `small` for nested rows.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn ai_line(
        &self,
        key: &str,
        more: bool,
        open: bool,
        mark: AnyElement,
        state: State,
        words: Words,
        small: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = state_color(state);
        let piece = |part: &str, text: String| selectable_text::text(&self.ch.select, format!("{key}-{part}"), StyledText::new(SharedString::from(text)));
        let label = div()
            .min_w_0()
            .flex()
            .items_baseline()
            .gap(px(5.0))
            .overflow_hidden()
            .child(div().flex_none().whitespace_nowrap().child(piece("b", words.bold)))
            .children(words.mono.map(|mono| {
                div().min_w_0().truncate().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(12.6)).child(piece("m", mono))
            }));
        let row = div()
            .id(SharedString::from(key.to_string()))
            .min_h(px(28.0))
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(if small { 13.5 } else { 14.0 }))
            .line_height(px(20.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color)
            .child(chevron(key, more, open, cx))
            .child(div().flex_none().w(px(16.0)).flex().items_center().justify_center().child(mark))
            .child(label)
            .children(words.dim.map(|dim_words| {
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(dim())
                    .font_features(crate::tokens::fonts::numeric())
                    .child(piece("d", dim_words))
            }));
        let row = if more {
            let toggle = key.to_string();
            row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let now = !this.ai_open(&toggle, open);
                this.ch.trace_open.insert(toggle.clone(), now);
                mark_turned(&toggle);
                cx.notify();
            }))
        } else {
            row
        };
        // Shrinkable, so a long command ends in … beside a Stop pill instead of pushing it out.
        crate::shell::pages::onboarding::probed_shrink(key.to_string(), row)
    }

    /// A command's output in its panel: mono 12 on 19.5, at most 256 tall, 14px corners; the
    /// lines that say what went wrong in red when it failed.
    pub(in crate::shell) fn ai_output(&self, key: &str, text: &str, failed: bool) -> AnyElement {
        let highlights = if failed {
            crate::shell::organisms::run_trace::error_lines(text)
                .into_iter()
                .map(|range| (range, gpui::HighlightStyle { color: Some(brand::failed()), ..Default::default() }))
                .collect()
        } else {
            Vec::new()
        };
        // Lines stay whole: the panel scrolls down and sideways, and never widens the column.
        div()
            .id(SharedString::from(format!("{key}-out")))
            .w_full()
            .max_h(px(256.0))
            .overflow_scroll()
            .flex()
            .rounded(px(14.0))
            .bg(well())
            .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
            .text_size(px(12.0))
            .line_height(px(19.5))
            .text_color(gpui::rgb(0xCFCFD2))
            .child(div().flex_none().p(px(12.0)).whitespace_nowrap().child(selectable_text::text(
                &self.ch.select,
                format!("{key}-out"),
                StyledText::new(SharedString::from(text.to_string())).with_highlights(highlights),
            )))
            .into_any_element()
    }

    /// The working row that closes a running turn: the spinner, "Working 1m 48s", "· step 3 of
    /// 4" when its plan says, and Stop.
    pub(in crate::shell) fn ai_working(&self, key: &str, secs: u64, step: Option<String>, stop: Option<AnyElement>, theme: &Theme, cx: &App) -> AnyElement {
        probed(
            format!("{key}-working"),
            div()
                .min_h(px(32.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .pr(px(4.0))
                .child(crate::shell::molecules::chat::spin(format!("{key}-working-spin"), theme, cx))
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .font_features(crate::tokens::fonts::numeric())
                        .text_color(brand::working())
                        .child(format!("Working {}", super::model::elapsed(secs))),
                )
                .children(step.map(|step| div().min_w_0().truncate().text_size(px(13.0)).text_color(dim()).font_features(crate::tokens::fonts::numeric()).child(format!("· {step}"))))
                .child(div().flex_1())
                .children(stop),
        )
    }

    /// Copy, as a 28px icon button that turns into a check for a moment.
    pub(in crate::shell) fn ai_copy(&self, key: &str, text: String, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = format!("{key}-copy");
        let done = crate::shell::atoms::changes::confirm_label(&name, "Copy", "Copied", cx) == "Copied";
        let mark = name.clone();
        let _ = theme;
        let button = icon_button(name.clone(), if done { CIRCLE_CHECK } else { crate::tokens::icons::COPY }, false).on_click(cx.listener(move |_, _, _, cx| {
            cx.stop_propagation();
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            crate::shell::atoms::changes::mark(&mark);
            cx.notify();
        }));
        probed(name.clone(), tip(format!("{name}-tip"), if done { "Copied" } else { "Copy" }, button))
    }

    /// An Item card (Confirmation): the mark in its tile, the title and its line, then actions;
    /// orange-edged while it waits on you. Its actions wrap under the words where it is narrow.
    pub(in crate::shell) fn ai_item_card(&self, key: &str, glyph: &'static [u8], title: String, line: String, actions: Vec<AnyElement>) -> AnyElement {
        probed(
            key.to_string(),
            div()
                .max_w(px(600.0))
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(12.0))
                .py(px(12.0))
                .pl(px(14.0))
                .pr(px(12.0))
                .rounded(px(18.0))
                .border_1()
                .border_color(brand::fox_orange().opacity(0.45))
                .bg(gpui::rgb(0x0F0F11))
                .child(
                    div()
                        .flex_none()
                        .size(px(32.0))
                        .rounded(px(10.0))
                        .bg(muted_fill())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(glyph).size(px(16.0)).text_color(brand::fox_orange())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(14.0)).line_height(px(20.0)).font_weight(FontWeight::SEMIBOLD).text_color(gpui::rgb(0xF6F5F4)).child(selectable_text::text(
                            &self.ch.select,
                            format!("{key}-title"),
                            StyledText::new(SharedString::from(title)),
                        )))
                        .child(div().text_size(px(12.5)).line_height(px(18.0)).text_color(gpui::rgb(0xAAA9AD)).child(selectable_text::text(
                            &self.ch.select,
                            format!("{key}-line"),
                            StyledText::new(SharedString::from(line)),
                        ))),
                )
                .child(div().flex_none().flex().items_center().gap(px(8.0)).children(actions)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A turn's head in a column `width` wide, with a role too long for it.
    struct Head {
        width: f32,
    }

    impl gpui::Render for Head {
        fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
            let face = div().size(px(24.0)).into_any_element();
            let name = div().child("Mira").into_any_element();
            let by = (div().size(px(13.0)).into_any_element(), "Claude Code".to_string());
            div().w(px(self.width)).child(message_head_by(face, name, Some("Frontend engineer and design reviewer".into()), Some(by), Some("22:10".into())))
        }
    }

    /// The bug where a long role ran into the time: the role ends before the time starts, and
    /// the time keeps its whole width at the column's end.
    #[gpui::test]
    fn a_long_role_never_covers_the_time(cx: &mut gpui::TestAppContext) {
        for width in [300.0, 360.0, 420.0] {
            let (_, cx) = cx.add_window_view(move |_, _| Head { width });
            cx.run_until_parked();
            let role = cx.debug_bounds("head-role").expect("the role is drawn");
            let time = cx.debug_bounds("head-time").expect("the time is drawn");
            assert!(role.right() <= time.left(), "at {width}: role {role:?} runs into the time {time:?}");
            assert!(f32::from(time.right()) <= width + 0.5, "at {width}: the time {time:?} stays in the column");
        }
    }
}
