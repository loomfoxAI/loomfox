//! What a conversation shows besides its posts' text: the cards under a post (one width, at most
//! two actions), your post before the channel has it, a woken bot's live line, and the rows
//! that stand in for posts while they load. Channels, your notes and DMs share these.

use gpui::{Animation, AnimationExt, AnyElement, App, Div, FontWeight, Hsla, SharedString, div, prelude::*, px};

use crate::shell::atoms::glyphs::Glyph;
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::motion;

/// Every card in a conversation is this wide at most.
pub(in crate::shell) const CARD_WIDTH: f32 = 560.0;

/// A card's frame: its border and fill say what it is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum CardTone {
    Plain,
    /// It waits on you: a question, an approval, a hire.
    Attention,
    /// Something broke.
    Failed,
    /// Something runs now.
    Live,
}

/// The frame every card shares: at most [`CARD_WIDTH`], a hairline border, rounded, padded.
pub(in crate::shell) fn card(tone: CardTone, theme: &Theme) -> Div {
    let (border, fill) = match tone {
        CardTone::Plain => (theme.border, brand::panel_raised()),
        CardTone::Attention => (brand::fox_orange().opacity(0.45), brand::fox_orange().opacity(0.06)),
        CardTone::Failed => (brand::failed().opacity(0.45), brand::panel_raised()),
        CardTone::Live => (brand::working().opacity(0.35), brand::panel_raised()),
    };
    div()
        .mt_2()
        .w_full()
        .min_w_0()
        .max_w(px(CARD_WIDTH))
        .px_3()
        .py(px(10.0))
        .rounded_lg()
        .border_1()
        .border_color(border)
        .bg(fill)
}

/// A card's title and the mono line under it (each plain or selectable text).
pub(in crate::shell) fn card_text(title: impl IntoElement, line: Option<AnyElement>, theme: &Theme) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(div().text_sm().truncate().child(title))
        .children(line.map(|line| div().text_xs().text_color(theme.muted_foreground).truncate().child(line)))
}

/// A round mark with one character on it (× for a failure, $ for money), in `color`.
pub(in crate::shell) fn round_mark(text: &'static str, color: Hsla) -> AnyElement {
    div()
        .flex_none()
        .size(px(16.0))
        .rounded_full()
        .bg(color)
        .text_color(brand::ink())
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.0))
        .font_weight(FontWeight::EXTRA_BOLD)
        .child(text)
        .into_any_element()
}

/// "12s", "2m", "1h 4m": how long something has gone on, for the live lines.
pub(in crate::shell) fn short_elapsed(secs: u64) -> String {
    match secs {
        0..60 => t!("turn.secs", s = secs).into_owned(),
        60..3600 => t!("time.minutes", n = secs / 60).into_owned(),
        _ => match (secs / 3600, secs % 3600 / 60) {
            (hours, 0) => t!("time.hours", n = hours).into_owned(),
            (hours, minutes) => t!("bot.took_hm", h = hours, m = minutes).into_owned(),
        },
    }
}

/// Where a bot woken by your mention is, before its first word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Waking {
    /// Its run is starting: its agent has said nothing yet.
    Starting,
    /// Its agent has begun and named no step: how long since its run started, in seconds.
    Thinking(u64),
    /// Its session runs a step its hooks named: how long it has run, and the step.
    Working(u64, String),
}

/// A woken bot's state: starting until its agent has begun (`talking`), then thinking since its
/// run started (`since`), or working once its live session names the step it runs (`detail`).
pub(in crate::shell) fn waking(talking: bool, since: u64, detail: Option<&str>, now: u64) -> Waking {
    let secs = now.saturating_sub(since);
    match detail.map(str::trim).filter(|detail| !detail.is_empty()) {
        Some(detail) => Waking::Working(secs, detail.to_string()),
        None if talking => Waking::Thinking(secs),
        None => Waking::Starting,
    }
}

/// The line for [`Waking`]: "Starting up · reading #shop-launch" (or the thread), "Thinking ·
/// 12s", "Working for 2m".
pub(in crate::shell) fn waking_words(state: &Waking, place: &str) -> String {
    match state {
        Waking::Starting => t!("turn.starting", place = place).into_owned(),
        Waking::Thinking(secs) => t!("turn.thinking", time = short_elapsed(*secs)).into_owned(),
        Waking::Working(secs, _) => t!("turn.working_for", time = short_elapsed(*secs)).into_owned(),
    }
}

/// Three dots that brighten in turn (still under Reduce Motion): something is on its way.
pub(in crate::shell) fn dots(key: &str, theme: &Theme, cx: &App) -> AnyElement {
    let reduced = motion::reduced(cx);
    let color = theme.muted_foreground;
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(3.0))
        .children((0..3).map(|n| {
            let dot = div().size(px(5.0)).rounded_full().bg(color);
            if reduced {
                return dot.opacity(0.6).into_any_element();
            }
            dot.with_animation(
                SharedString::from(format!("dots-{key}-{n}")),
                Animation::new(std::time::Duration::from_millis(1200)).repeat(),
                move |dot, t| {
                    // Each dot a little later than the one before, bright at 40% of its turn.
                    let t = (t - n as f32 * 0.125).rem_euclid(1.0);
                    let lit = if t < 0.4 { t / 0.4 } else if t < 0.8 { 1.0 - (t - 0.4) / 0.4 } else { 0.0 };
                    dot.opacity(0.25 + 0.75 * lit)
                },
            )
            .into_any_element()
        }))
        .into_any_element()
}

/// The spinner of the Working state, for a live line.
pub(in crate::shell) fn spin(id: impl Into<SharedString>, theme: &Theme, cx: &App) -> AnyElement {
    crate::shell::glyph_mark(Glyph::Working, 10.0, id, theme, cx)
}

/// A bot's row with no post yet: its face, its name and the AI tag, and `line` under them.
pub(in crate::shell) fn bot_row(face: AnyElement, name: impl IntoElement, line: impl IntoElement, theme: &Theme) -> Div {
    bot_row_with(face, name, None, line, theme)
}

/// [`bot_row`] with `pill` after the AI tag (how full its context is).
pub(in crate::shell) fn bot_row_with(face: AnyElement, name: impl IntoElement, pill: Option<AnyElement>, line: impl IntoElement, theme: &Theme) -> Div {
    div()
        .flex()
        .items_start()
        .gap_3()
        .px_2()
        .py_1()
        .child(face)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(div().text_xs().px_1().rounded_sm().border_1().border_color(theme.border).text_color(theme.muted_foreground).child("AI"))
                        .children(pill),
                )
                .child(line),
        )
}

/// Rows shaped like posts, shimmering, while a conversation's posts load: never a blank page.
pub(in crate::shell) fn loading_posts(key: &str, cx: &App) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_3()
        .children([0.7, 0.45, 0.6].into_iter().enumerate().map(|(n, width)| {
            div()
                .flex()
                .items_start()
                .gap_3()
                .px_2()
                .py_1()
                .child(div().flex_none().size(px(28.0)).rounded(px(7.0)).bg(brand::idle().opacity(0.3)))
                .child(div().flex_1().min_w_0().flex().flex_col().pt_0p5().child(div().w_full().child(crate::shell::atoms::waiting::placeholder(
                    &format!("{key}-{n}"),
                    &[(0.18, 10.0), (width, 12.0)],
                    6.0,
                    cx,
                ))))
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_long_reads_short() {
        assert_eq!(short_elapsed(12), "12s");
        assert_eq!(short_elapsed(125), "2m");
        assert_eq!(short_elapsed(3600), "1h");
        assert_eq!(short_elapsed(3600 + 4 * 60 + 9), "1h 4m");
        assert_eq!(short_elapsed(0), "0s");
        assert_eq!(short_elapsed(59), "59s");
        assert_eq!(short_elapsed(3599), "59m");
    }

    #[test]
    fn a_woken_bot_starts_then_thinks_then_works() {
        assert_eq!(waking(false, 88, None, 100), Waking::Starting);
        assert_eq!(waking(true, 88, None, 100), Waking::Thinking(12));
        assert_eq!(waking(true, 88, Some("  "), 100), Waking::Thinking(12));
        assert_eq!(waking(true, 0, Some("running cargo test"), 120), Waking::Working(120, "running cargo test".into()));
        assert_eq!(waking_words(&Waking::Starting, "#shop-launch"), "Starting up · reading #shop-launch");
        assert_eq!(waking_words(&Waking::Thinking(12), "#x"), "Thinking · 12s");
        assert_eq!(waking_words(&Waking::Working(120, "x".into()), "#x"), "Working for 2m");
    }
}
