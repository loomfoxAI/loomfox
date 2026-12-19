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

/// A chat's Stop with "esc" beside it: Esc stops the bot's turn too (see `Shell::escape_stops`).
pub(in crate::shell) fn stop_with_esc(stop: impl IntoElement) -> Div {
    div().flex().flex_none().items_center().gap(px(6.0)).child(crate::ui::kbd::Kbd::new("esc")).child(stop)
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

/// One loop of a live line: its dots go round twice and the light crosses its words once.
const LIVE_LOOP: std::time::Duration = std::time::Duration::from_millis(2000);
/// Under Reduce Motion a live line breathes, this slowly, instead.
const BREATH: std::time::Duration = std::time::Duration::from_millis(2400);

/// The animation id of live line `key`: the key alone, so the elapsed time ticking, the words
/// changing ("Thinking" to "Working") and every redraw keep the one loop going.
pub(in crate::shell) fn live_id(key: &str) -> SharedString {
    SharedString::from(format!("live-{key}"))
}

/// Dot `n` of three, `t` into a loop: its opacity and how far it lifts (px). Each bumps up in
/// turn and rests between, never out of sight.
fn wave(n: usize, t: f32) -> (f32, f32) {
    let phase = (t * 2.0 - n as f32 * 0.14).rem_euclid(1.0);
    let lit = if phase < 0.6 { (std::f32::consts::PI * phase / 0.6).sin().powi(2) } else { 0.0 };
    (0.3 + 0.65 * lit, 2.0 * lit)
}

/// How lit the character at `at` (0 first, 1 last) is, `t` into a loop: a soft band of light
/// crosses the words from left to right, from just off one end to just off the other.
fn sweep(at: f32, t: f32) -> f32 {
    const BAND: f32 = 0.28;
    let middle = -BAND + t * (1.0 + 2.0 * BAND);
    let near = 1.0 - ((at - middle).abs() / BAND).min(1.0);
    near * near * (3.0 - 2.0 * near)
}

/// A live line's opacity under Reduce Motion, `t` into a breath: slow, and never out.
fn breath(t: f32) -> f32 {
    0.55 + 0.45 * (0.5 - 0.5 * (std::f32::consts::TAU * t).cos())
}

/// `base` lit up by `lit` (0 → 1) toward white: the shimmer's light on the words.
fn lighten(base: Hsla, lit: f32) -> Hsla {
    let top = (base.l + 0.32).min(0.97);
    Hsla { l: base.l + (top - base.l) * lit, s: base.s * (1.0 - 0.3 * lit), ..base }
}

/// `words` in `base` with the light `t` into its sweep (see [`sweep`]).
fn swept(words: &str, base: Hsla, t: f32) -> gpui::StyledText {
    let count = words.chars().count().max(1) as f32;
    let runs: Vec<(std::ops::Range<usize>, gpui::HighlightStyle)> = words
        .char_indices()
        .enumerate()
        .map(|(n, (at, ch))| {
            let lit = sweep((n as f32 + 0.5) / count, t);
            (at..at + ch.len_utf8(), gpui::HighlightStyle { color: Some(lighten(base, lit)), ..Default::default() })
        })
        .collect();
    gpui::StyledText::new(SharedString::from(words.to_string())).with_highlights(runs)
}

/// What a bot is doing as it works on its answer ("Thinking · 12s", "Drafting · 8s", "Working
/// for 2m"), in `base`, with a light that crosses the words, and before them, with `dots`,
/// three dots that rise in a wave. One loop under [`live_id`]`(key)` that nothing restarts;
/// under Reduce Motion the line breathes slowly instead.
pub(in crate::shell) fn live_words(key: &str, words: String, base: Hsla, dots: bool, cx: &App) -> AnyElement {
    let dot_color = lighten(base, 1.0);
    let row = div().flex().items_center().gap_2().min_w_0();
    if motion::reduced(cx) {
        return row
            .with_animation(live_id(key), Animation::new(crate::shell::atoms::changes::paced(BREATH)).repeat(), move |row, t| {
                row.opacity(breath(t))
                    .when(dots, |row| row.child(dot_row(|_| (0.7, 0.0), dot_color)))
                    .child(div().min_w_0().truncate().text_color(base).child(words.clone()))
            })
            .into_any_element();
    }
    row.with_animation(live_id(key), Animation::new(crate::shell::atoms::changes::paced(LIVE_LOOP)).repeat(), move |row, t| {
        row.when(dots, |row| row.child(dot_row(|n| wave(n, t), dot_color))).child(div().min_w_0().truncate().child(swept(&words, base, t)))
    })
    .into_any_element()
}

/// Three 5px dots, each at `at(n)`'s opacity and lift.
fn dot_row(at: impl Fn(usize) -> (f32, f32), color: Hsla) -> Div {
    div().flex_none().flex().items_center().gap(px(3.0)).h(px(12.0)).children((0..3).map(|n| {
        let (opacity, lift) = at(n);
        div().relative().top(px(-lift)).size(px(5.0)).rounded_full().bg(color).opacity(opacity)
    }))
}

/// [`live_words`] in the muted ink, after its dots: the line of a bot that thinks.
pub(in crate::shell) fn live_line(key: &str, words: String, theme: &Theme, cx: &App) -> AnyElement {
    live_words(key, words, theme.muted_foreground, true, cx)
}

/// The spinner of the Working state, for a live line. Under Reduce Motion, where the ring holds
/// still, it breathes instead, so a live line is never frozen.
pub(in crate::shell) fn spin(id: impl Into<SharedString>, theme: &Theme, cx: &App) -> AnyElement {
    let id: SharedString = id.into();
    let ring = crate::shell::glyph_mark(Glyph::Working, 10.0, id.clone(), theme, cx);
    if !motion::reduced(cx) {
        return ring;
    }
    div()
        .flex_none()
        .child(ring)
        .with_animation(live_id(&format!("{id}-breath")), Animation::new(crate::shell::atoms::changes::paced(BREATH)).repeat(), |ring, t| ring.opacity(breath(t)))
        .into_any_element()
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

    #[test]
    fn the_live_lines_id_is_its_key_alone() {
        // The elapsed time and the words are not in it: a tick never restarts the loop.
        assert_eq!(live_id("dm-busy-mira"), live_id("dm-busy-mira"));
        assert_eq!(live_id("dm-busy-mira").as_ref(), "live-dm-busy-mira");
        let thinking = waking_words(&Waking::Thinking(12), "#x");
        let later = waking_words(&Waking::Thinking(13), "#x");
        assert_ne!(thinking, later);
        assert!(!live_id("dm-busy-mira").contains("12") && !live_id("dm-busy-mira").contains("13"));
    }

    #[test]
    fn the_dot_wave_stays_in_sight_and_moves() {
        let samples: Vec<(f32, f32)> = (0..=100).map(|i| wave(0, i as f32 / 100.0)).collect();
        assert!(samples.iter().all(|(opacity, _)| *opacity >= 0.3 - 1e-6 && *opacity <= 0.95 + 1e-6));
        let (low, high) = samples.iter().fold((1.0f32, 0.0f32), |(low, high), (opacity, _)| (low.min(*opacity), high.max(*opacity)));
        assert!(high - low > 0.6, "a swing you can see: {low}..{high}");
        assert!(samples.iter().any(|(_, lift)| *lift > 1.5));
        // The dots go in turn, and the loop joins up with itself.
        assert!(wave(0, 0.15).0 > wave(2, 0.15).0);
        assert!((wave(1, 0.0).0 - wave(1, 1.0).0).abs() < 1e-4);
    }

    #[test]
    fn the_light_crosses_the_words_once_a_loop() {
        // Off the words at both ends of the loop, so it joins up without a jump.
        assert!(sweep(0.0, 0.0) < 0.05 && sweep(1.0, 1.0) < 0.05);
        assert!(sweep(0.0, 0.2) > 0.5);
        assert!(sweep(1.0, 0.8) > 0.5);
        assert!(sweep(0.5, 0.5) > 0.99);
        // The words stay readable: the light only brightens them.
        let base = Hsla { h: 0.0, s: 0.0, l: 0.6, a: 1.0 };
        assert!(lighten(base, 0.0) == base && lighten(base, 1.0).l > base.l + 0.25);
    }

    #[test]
    fn under_reduce_motion_the_line_breathes_and_never_goes_out() {
        let samples: Vec<f32> = (0..=40).map(|i| breath(i as f32 / 40.0)).collect();
        assert!(samples.iter().all(|opacity| *opacity >= 0.55 - 1e-6));
        let (low, high) = samples.iter().fold((1.0f32, 0.0f32), |(low, high), opacity| (low.min(*opacity), high.max(*opacity)));
        assert!(high - low > 0.4, "never frozen: {low}..{high}");
    }
}
