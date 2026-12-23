//! The Mobile v1 boards' colours and the few shapes every screen shares, built on hyuskui's
//! Button and the Android kit. Everything is Inter; nothing here is monospace.

// The boards' whole palette and button set: not every screen uses every one.
#![allow(dead_code)]

use gpui::{AnyElement, Div, FontWeight, Hsla, SharedString, div, prelude::*, px, rgb};

use crate::icons::icon;
use crate::ui::button::{Button, ButtonVariant};

// Colours from the boards.
pub const PAGE: u32 = 0x0B0B0C;
pub const CARD: u32 = 0x141416;
pub const CARD_EDGE: u32 = 0x232326;
pub const FIELD_EDGE: u32 = 0x2A2A2D;
pub const RAISED: u32 = 0x1A1A1D;
pub const TEXT: u32 = 0xF6F5F4;
pub const BODY: u32 = 0xE8E7EA;
pub const SOFT: u32 = 0xC9C8CC;
pub const MUTED: u32 = 0xAAA9AD;
pub const DIM: u32 = 0x8E8D91;
pub const OK: u32 = 0xFFF5DF;
pub const ORANGE: u32 = 0xFF9A4B;
pub const ON_ORANGE: u32 = 0x160C04;
pub const LINK: u32 = 0xFFC28C;
pub const RUN: u32 = 0xF5B83D;
pub const REVIEW: u32 = 0x8AB4FF;
pub const BAD: u32 = 0xF26D6D;
pub const BUBBLE: u32 = 0x1E1E21;
pub const LINE: u32 = 0x1A1A1C;
pub const SHEET: u32 = 0x161618;

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// The orange pill (`.btn.pri.big`): 50 tall, the full width.
pub fn primary(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id, label).variant(ButtonVariant::Default).rounded_full().height(px(50.)).full_width().label_size(px(17.), FontWeight::SEMIBOLD)
}

/// The dark pill (`.btn.big`).
pub fn secondary(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id, label).variant(ButtonVariant::Secondary).rounded_full().height(px(50.)).full_width().label_size(px(17.), FontWeight::SEMIBOLD)
}

/// The quiet text button (`.btn.q.big`): 44 tall.
pub fn quiet(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id, label).variant(ButtonVariant::Ghost).rounded_full().height(px(44.)).full_width().label_size(px(17.), FontWeight::SEMIBOLD)
}

/// A card's pill (`.acts .btn`): 44 tall, 14.5 semibold.
pub fn small(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, primary: bool) -> Button {
    Button::new(id, label)
        .variant(if primary { ButtonVariant::Default } else { ButtonVariant::Secondary })
        .rounded_full()
        .height(px(44.))
        .padding_x(px(14.))
        .label_size(px(14.5), FontWeight::SEMIBOLD)
}

/// The rounded square that leads a result screen (`.medal`).
pub fn medal(data: &'static [u8], tint: u32) -> Div {
    div()
        .size(px(64.))
        .rounded(px(18.))
        .bg(color(CARD))
        .border_1()
        .border_color(color(FIELD_EDGE))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(data).size(px(28.)).text_color(color(tint)))
}

/// A result screen's middle (`.state`): the medal, a heading and a line, centred.
pub fn state(data: &'static [u8], tint: u32, heading: impl Into<SharedString>, line: impl Into<SharedString>) -> Div {
    let (heading, line): (SharedString, SharedString) = (heading.into(), line.into());
    crate::probe::say(&heading);
    crate::probe::say(&line);
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.))
        .px(px(32.))
        .text_center()
        .child(medal(data, tint))
        .child(div().text_size(px(22.)).line_height(px(28.)).font_weight(FontWeight::BOLD).text_color(color(TEXT)).child(heading))
        .child(div().text_size(px(15.5)).line_height(px(22.)).text_color(color(MUTED)).child(line))
}

/// The buttons pinned at the bottom (`.botbar`), above Android's navigation bar.
pub fn bottom_bar(bottom_inset: gpui::Pixels, children: Vec<AnyElement>) -> Div {
    div().flex_none().w_full().pt(px(14.)).px(px(16.)).pb(bottom_inset + px(16.)).flex().flex_col().gap(px(9.)).bg(color(PAGE)).children(children)
}

/// The quiet line under a group (`.foot`).
pub fn foot(text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    crate::probe::say(&text);
    div().text_size(px(13.)).line_height(px(18.)).text_color(color(DIM)).child(text)
}

/// What a bottom bar stays above: the keyboard while it's up, else the gesture bar.
pub fn bottom_inset(window: &gpui::Window, cx: &gpui::App) -> gpui::Pixels {
    let keyboard = crate::jvm::keyboard() / window.scale_factor();
    crate::touch::safe_area(window, cx).bottom.max(px(keyboard))
}
