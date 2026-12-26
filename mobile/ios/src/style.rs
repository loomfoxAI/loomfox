//! The pieces the Mobile v1 boards share: their colours, a bot's face, status pills, cards and
//! the way times read. Buttons, lists, sheets and bars are hyuskui's (`crate::ios`).

// Shared by every screen; not each uses every piece.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{Div, FontWeight, Hsla, Image, ObjectFit, SharedString, Stateful, div, img, prelude::*, px, rgb, rgba};

use crate::icons::{self, icon};

// Colours from the boards.
pub const PAGE: u32 = 0x0B0B0C;
pub const TEXT: u32 = 0xF6F5F4;
pub const BODY: u32 = 0xE8E7EA;
pub const SOFT: u32 = 0xC9C8CC;
pub const MUTED: u32 = 0xAAA9AD;
pub const FAINT: u32 = 0x8E8D91;
pub const CARD: u32 = 0x141416;
pub const CARD_EDGE: u32 = 0x232326;
pub const FIELD_EDGE: u32 = 0x2A2A2D;
pub const BUTTON: u32 = 0x1A1A1D;
pub const BUTTON_EDGE: u32 = 0x303032;
pub const ATTENTION: u32 = 0xFF9A4B;
pub const ON_ATTENTION: u32 = 0x160C04;
pub const LINK: u32 = 0xFFC28C;
pub const DOING: u32 = 0xF5B83D;
pub const REVIEW: u32 = 0x8AB4FF;
pub const DONE: u32 = 0xFFF5DF;
pub const BAD: u32 = 0xF26D6D;

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// A bot's face: its portrait, or the first letter of its name on the fox colour, as on the
/// desktop.
pub fn face(name: &str, portrait: Option<Arc<Image>>, size: f32) -> Div {
    let radius = px((size / 4.0).round());
    let frame = div().flex_none().size(px(size)).rounded(radius).overflow_hidden();
    match portrait {
        Some(image) => frame.child(img(image).size_full().object_fit(ObjectFit::Cover)),
        None => frame
            .bg(rgba(0xFF9A4B29))
            .border_1()
            .border_color(rgba(0xFF9A4B59))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(size * 0.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(LINK))
            .child(name.chars().next().map(|first| first.to_uppercase().to_string()).unwrap_or_default()),
    }
}

/// How a status pill is tinted.
#[derive(Clone, Copy)]
pub enum Tone {
    Plain,
    Attention,
    Doing,
    Review,
    Done,
}

impl Tone {
    pub fn hex(self) -> u32 {
        match self {
            Tone::Plain => MUTED,
            Tone::Attention => ATTENTION,
            Tone::Doing => DOING,
            Tone::Review => REVIEW,
            Tone::Done => DONE,
        }
    }
}

/// A status pill ("Waiting for you", "Doing").
pub fn pill(label: impl Into<SharedString>, tone: Tone, mark: Option<&'static [u8]>) -> Div {
    let label = label.into();
    crate::probe::say(&label);
    let tint = color(tone.hex());
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(9.0))
        .py(px(2.0))
        .rounded_full()
        .border_1()
        .border_color(tint.opacity(if matches!(tone, Tone::Done) { 0.35 } else { 0.5 }))
        .text_size(px(12.5))
        .line_height(px(16.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(tint)
        .children(mark.map(|mark| icon(mark).size(px(12.0)).text_color(tint)))
        .child(label)
}

/// A card in a list.
pub fn card(id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    let id = id.into();
    div().children(crate::probe::target(|| id.to_string())).id(id).flex().flex_col().gap(px(10.0)).p(px(14.0)).rounded(px(16.0)).bg(rgb(CARD)).border_1().border_color(rgb(CARD_EDGE))
}

/// A grouped box (`.grp`).
pub fn group() -> Div {
    div().flex().flex_col().rounded(px(14.0)).bg(rgb(CARD)).border_1().border_color(rgb(CARD_EDGE)).overflow_hidden()
}

/// A command as the agent would run it (`.cmd`). The command is shown in the UI font, like
/// every other label around it.
pub fn command(text: impl Into<SharedString>, large: bool) -> Div {
    let text = visible(&text.into());
    crate::probe::say(&text);
    div()
        .flex()
        .items_start()
        .gap(px(8.0))
        .bg(rgb(PAGE))
        .border_1()
        .border_color(rgb(FIELD_EDGE))
        .rounded(px(11.0))
        .px(px(if large { 12.0 } else { 11.0 }))
        .py(px(if large { 11.0 } else { 9.0 }))
        .text_size(px(if large { 15.5 } else { 14.5 }))
        .line_height(px(if large { 22.0 } else { 20.0 }))
        .font_weight(FontWeight::MEDIUM)
        .child(div().pt(px(2.0)).child(icon(icons::SQUARE_TERMINAL).text_color(rgb(FAINT))))
        .child(div().flex_1().min_w_0().child(text))
}

/// Whether `text` holds anything that would not show as itself, by the Mac's own rule.
pub fn hides_anything(text: &str) -> bool {
    loomfox_link::visible::hides_anything(text)
}

/// `text` with every control and invisible character drawn as its code, so a command shows
/// all it holds ([`loomfox_link::visible::shown`]). Line breaks stay line breaks.
pub fn visible(text: &str) -> SharedString {
    loomfox_link::visible::shown(text).into()
}

/// A small grey line with an icon (`.where`).
pub fn where_line(mark: &'static [u8], text: impl Into<SharedString>) -> Div {
    let text = text.into();
    crate::probe::say(&text);
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(13.0))
        .line_height(px(18.0))
        .text_color(rgb(FAINT))
        .child(icon(mark).size(px(14.0)).text_color(rgb(FAINT)))
        .child(text)
}

/// The round icon button in a bar (`.ib`): the Settings gear.
pub fn bar_button(id: &'static str, mark: &'static [u8]) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(36.0))
        .rounded_full()
        .bg(rgb(BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(icon(mark).size(px(19.0)).text_color(rgb(TEXT)))
        .children(crate::probe::target(|| id))
}

/// A centred empty or problem state (`.state`): a medal, a heading and a line.
pub fn state(mark: &'static [u8], tint: u32, heading: impl Into<SharedString>, line: impl Into<SharedString>) -> Div {
    let (heading, line) = (heading.into(), line.into());
    crate::probe::say(&heading);
    crate::probe::say(&line);
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.0))
        .px(px(32.0))
        .pt(px(120.0))
        .child(
            div()
                .size(px(64.0))
                .rounded(px(18.0))
                .bg(rgb(CARD))
                .border_1()
                .border_color(rgb(FIELD_EDGE))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(mark).size(px(28.0)).text_color(rgb(tint))),
        )
        .child(div().text_size(px(22.0)).line_height(px(28.0)).font_weight(FontWeight::BOLD).text_center().child(heading))
        .child(div().text_size(px(15.5)).line_height(px(22.0)).text_color(rgb(MUTED)).text_center().child(line))
}

/// The line under a large title (`.lsub`), with its dot.
pub fn subtitle(dot: u32, text: impl Into<SharedString>) -> Div {
    let text = text.into();
    crate::probe::say(&text);
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(16.0))
        .pt(px(2.0))
        .text_size(px(14.0))
        .line_height(px(20.0))
        .text_color(rgb(MUTED))
        .child(div().flex_none().size(px(7.0)).rounded_full().bg(rgb(dot)))
        .child(div().truncate().child(text))
}

/// Seconds since the epoch, now.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_secs()).unwrap_or_default()
}

/// Seconds since the epoch of an RFC 3339 time ("2026-12-23T09:42:00Z", or with an offset).
pub fn parse_time(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let num = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hour, minute, second) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    // Days from civil, Howard Hinnant's algorithm.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let mut secs = days * 86_400 + hour * 3600 + minute * 60 + second;
    let rest = text.get(19..).unwrap_or_default().trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    if let Some(sign) = rest.chars().next().filter(|c| *c == '+' || *c == '-') {
        let hours = rest.get(1..3).and_then(|h| h.parse::<i64>().ok()).unwrap_or(0);
        let minutes = rest.get(4..6).and_then(|m| m.parse::<i64>().ok()).unwrap_or(0);
        let offset = hours * 3600 + minutes * 60;
        secs -= if sign == '+' { offset } else { -offset };
    }
    u64::try_from(secs).ok()
}

/// How long ago, short: "now", "4m", "2h", "3d".
pub fn ago(text: &str) -> String {
    let Some(then) = parse_time(text) else { return String::new() };
    let secs = now().saturating_sub(then);
    match secs {
        0..60 => "now".into(),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// The phone's offset from UTC at `secs`, in seconds.
fn local_offset(secs: u64) -> i64 {
    let time = secs as libc::time_t;
    // SAFETY: localtime_r writes only into `out`, which lives for the call.
    unsafe {
        let mut out: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&time, &mut out).is_null() { 0 } else { out.tm_gmtoff }
    }
}

/// The time of day on the phone's clock, like "9:42".
pub fn clock(text: &str) -> String {
    parse_time(text).map(clock_at).unwrap_or_default()
}

/// The time of day on the phone's clock at `then`.
pub fn clock_at(then: u64) -> String {
    let local = then as i64 + local_offset(then);
    let day = local.rem_euclid(86_400);
    format!("{}:{:02}", day / 3600, (day % 3600) / 60)
}

/// "9:42" today, "Mon" this week, else "Dec 3": how a list row dates its newest message.
pub fn when(text: &str) -> String {
    let Some(then) = parse_time(text) else { return String::new() };
    let offset = local_offset(then);
    let day = |secs: u64| (secs as i64 + offset).div_euclid(86_400);
    let (that, today) = (day(then), day(now()));
    if that == today {
        return clock(text);
    }
    if today - that < 7 {
        // 1970-01-01 was a Thursday.
        const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
        return DAYS[that.rem_euclid(7) as usize].into();
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let month = text.get(5..7).and_then(|m| m.parse::<usize>().ok()).unwrap_or(1);
    let date = text.get(8..10).and_then(|d| d.parse::<u32>().ok()).unwrap_or(1);
    format!("{} {date}", MONTHS[month.clamp(1, 12) - 1])
}

/// Names joined for a sentence: "Mira", "Mira and Reed", "Mira, Nadia, Reed and Theo".
pub fn and_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `child` over the whole window, above everything else: for a sheet or alert a page opens.
pub fn overlay(window: &gpui::Window, child: impl IntoElement) -> gpui::AnyElement {
    let size = window.viewport_size();
    gpui::deferred(gpui::anchored().position(gpui::point(px(0.0), px(0.0))).child(div().w(size.width).h(size.height).relative().child(child))).with_priority(1).into_any_element()
}

/// The day of `text` in words: "today", "yesterday", else like "3 Dec".
pub fn day(text: &str) -> String {
    let Some(then) = parse_time(text) else { return String::new() };
    let offset = local_offset(then);
    let day = |secs: u64| (secs as i64 + offset).div_euclid(86_400);
    match day(now()) - day(then) {
        0 => "today".into(),
        1 => "yesterday".into(),
        _ => {
            const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
            let month = text.get(5..7).and_then(|m| m.parse::<usize>().ok()).unwrap_or(1);
            let date = text.get(8..10).and_then(|d| d.parse::<u32>().ok()).unwrap_or(1);
            format!("{date} {}", MONTHS[month.clamp(1, 12) - 1])
        },
    }
}

/// How fast a bar follows the keyboard: critically damped and quicker than UIKit's default
/// spring, close to the keyboard's own slide.
const KEYBOARD_SPRING: gpui::SpringConfig = gpui::SpringConfig::new(500.0, 44.7, 1.0);

/// The keyboard's height as the bars above it see it, eased toward where iOS says it is going.
struct KeyboardLift(crate::touch::Motion);

impl Default for KeyboardLift {
    fn default() -> Self {
        Self(crate::touch::Motion::new(0.0))
    }
}

impl gpui::Global for KeyboardLift {}

/// How far the keyboard covers the window from the bottom, in points, 0 while it's down. iOS
/// gives only where the keyboard ends up, so the value eases there and asks for frames until it
/// does.
pub fn keyboard(window: &mut gpui::Window, cx: &mut gpui::App) -> gpui::Pixels {
    let target = window.insets().ime.bottom.as_f32().max(0.0);
    let now = crate::touch::clock(cx);
    let lift = &mut cx.default_global::<KeyboardLift>().0;
    if lift.target() != target {
        lift.animate_with(target, KEYBOARD_SPRING);
    }
    lift.tick(now);
    let value = lift.value();
    if !lift.is_settled() {
        window.request_animation_frame();
        // The screen tests wait for it, so they never tap where a bar is still sliding.
        crate::probe::moving();
    }
    px(value.max(0.0))
}

/// The bottom padding of a bar holding a text field: `rest` over the home indicator, or `gap`
/// above the keyboard while it's up. The keyboard's height already counts the home indicator.
pub fn above_keyboard(rest: f32, gap: f32, window: &mut gpui::Window, cx: &mut gpui::App) -> gpui::Pixels {
    px(rest).max(keyboard(window, cx) + px(gap))
}
