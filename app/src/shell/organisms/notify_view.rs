//! The top bar's bell in every mode, its popover, and the toasts, as the Notifications boards
//! draw them. One inbox across all companies and modes; the badge counts only what needs you.
//! Code's panel bell stays as it is (Activity for that project).
//!
//! The popover: All / Needs you / Tasks / App with their counts, All companies, Mark all read,
//! the gear (Settings › Notifications), what needs you first and then the rest by day, with a
//! line between them rather than a caption over each. Up and Down pick a row, Return opens it,
//! Left and Right change the tab, Escape closes.
//!
//! Toasts sit bottom right, newest on top and Needs you pinned first, three at most; "+N more"
//! opens the bell.
//!
//! Every change moves, briefly: the popover grows out of the bell and closes faster; a tab or
//! company switch crossfades the list; rows and toasts arrive, leave and close up with
//! [`list_motion`]. A button that acts in place (Approve, Allow) shows what it did in its row
//! for `notify_center::OUTCOME_HOLD`, then the row fades and its space closes; one that fails keeps its row
//! and says why. Rows resolved elsewhere leave the same way. The badge pops in, ticks and
//! shrinks out. Under Reduce Motion only fades remain; the outcome's hold stays.

use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt, AnyElement, App, Context, ElementId, FontWeight, HighlightStyle, Hsla, KeyDownEvent, MouseDownEvent, SharedString,
    StyledText, Window, deferred, div, hsla, prelude::*, px, relative, rgb, svg,
};

use crate::notify::{self, Item, Level, Listing, Row, Tab, Toast};
use crate::shell::Shell;
use crate::shell::atoms::changes::{self, paced};
use crate::shell::atoms::list_motion::{motion_list, motion_stack};
use crate::shell::molecules::foxes::fox_badge;
use crate::shell::organisms::notify_center::{Act, Leaving, Phase, leave_lengths, leave_phase};
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::settings_page::SettingsSection;
use crate::tokens::brand;
use crate::tokens::icons::{BELL, BELL_FILLED, CHECK, CHEVRON_DOWN, CIRCLE_FADING_ARROW_UP, EYE, MOON, SETTINGS, X, icon};
use crate::tokens::theme::Theme;
use crate::ui::motion;
use crate::ui::popover::Transition;

/// The popover grows out of the bell this fast, and closes faster.
const POP_OPEN: Duration = Duration::from_millis(180);
const POP_CLOSE: Duration = Duration::from_millis(120);
/// How far the popover (toward the bell) and a leaving toast (back down) travel.
const POP_SHIFT: f32 = 4.0;
const TOAST_DROP: f32 = 8.0;

/// How far in a fade of `length` is, `at` after it began: 0 → 1, eased out.
fn faded_in(at: Instant, length: Duration) -> f32 {
    motion::ease_out((at.elapsed().as_secs_f32() / length.as_secs_f32().max(1e-3)).min(1.0))
}

/// A leaving row's opacity in `phase`.
fn leave_opacity(phase: Phase) -> f32 {
    match phase {
        Phase::Holding => 1.0,
        Phase::Exiting(t) => 1.0 - t,
        Phase::Gone => 0.0,
    }
}

/// How far a leaving toast has dropped back the way it came, in `phase`: none under Reduce Motion.
fn toast_drop(phase: Phase, reduced: bool) -> f32 {
    match phase {
        Phase::Holding => 0.0,
        Phase::Exiting(t) => motion::slide(TOAST_DROP, 1.0 - t, reduced),
        Phase::Gone => motion::slide(TOAST_DROP, 0.0, reduced),
    }
}

/// The popover's open and close: [`POP_OPEN`] in and [`POP_CLOSE`] out on the entrance curve;
/// under Reduce Motion the short plain fade both ways.
fn pop_transition(reduced: bool) -> Transition {
    if reduced {
        Transition { enter: paced(motion::REDUCED), exit: paced(motion::REDUCED), easing: |t| t }
    } else {
        Transition { enter: paced(POP_OPEN), exit: paced(POP_CLOSE), easing: motion::ease_out }
    }
}

/// The badge's size (as a share of its own) and opacity `t` (0 → 1) into popping in, or into
/// shrinking out when `out`: Reduce Motion keeps its size and only fades.
fn badge_pop(t: f32, out: bool, reduced: bool) -> (f32, f32) {
    let shown = if out { 1.0 - t } else { motion::ease_out(t) };
    let size = if reduced { 1.0 } else { 0.5 + 0.5 * shown };
    (size, shown)
}

/// How the badge moves this frame: popping in (`Some(false)`, 0 → n) or shrinking out
/// (`Some(true)`, n → 0) while that change is recent (`recent_in` / `recent_out`: within the
/// entrance / the exit), else not at all. Drawn first it stands still.
fn badge_motion(count: usize, change: &changes::Change<usize>, recent_in: bool, recent_out: bool) -> Option<bool> {
    if !change.changed() {
        return None;
    }
    match (count, change.previous.unwrap_or(0)) {
        (0, 0) => None,
        (0, _) => recent_out.then_some(true),
        (_, 0) => recent_in.then_some(false),
        _ => None,
    }
}

/// The popover's footer: what is holding notifications back, if anything.
fn quiet_note(settings: &crate::ui_state::NotificationSettings) -> Option<String> {
    let clock = |minutes: u16| format!("{:02}:{:02}", minutes / 60, minutes % 60);
    if settings.do_not_disturb {
        Some(t!("notify.dnd_on").into_owned())
    } else if settings.quiet_hours {
        Some(t!("notify.quiet_hours", from = clock(settings.quiet_from), to = clock(settings.quiet_to)).into_owned())
    } else {
        None
    }
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// The boards' greys.
const POP_BG: u32 = 0x161618;
const ROW_HOVER: u32 = 0x1b1b1e;
const LINE: u32 = 0x303032;
const MUTED: u32 = 0xAAA9AD;
const CAPTION: u32 = 0x8E8D91;
const REVIEW: u32 = 0x8AB4FF;
const FAILED: u32 = 0xF07A6A;
const INFO: u32 = 0x6B6A70;

/// A level's glyph: its colour, and what it shows.
fn glyph(level: Level, size: f32) -> AnyElement {
    let (fill, mark): (Hsla, AnyElement) = match level {
        Level::NeedsYou => (brand::fox_orange(), text_mark("?", size)),
        Level::Failed => (hex(FAILED), icon(X).size(px(size * 0.62)).text_color(brand::ink()).into_any_element()),
        Level::Paused => (hex(FAILED), text_mark("$", size * 0.8)),
        Level::Review => (hex(REVIEW), icon(EYE).size(px(size * 0.62)).text_color(brand::ink()).into_any_element()),
        Level::Done => (brand::cream(), icon(CHECK).size(px(size * 0.62)).text_color(brand::ink()).into_any_element()),
        Level::Info => (hex(INFO), div().text_size(px(size * 0.55)).font_weight(FontWeight::EXTRA_BOLD).text_color(brand::cream()).child("i").into_any_element()),
    };
    div().flex_none().size(px(size)).rounded_full().bg(fill).flex().items_center().justify_center().child(mark).into_any_element()
}

fn text_mark(mark: &'static str, size: f32) -> AnyElement {
    div().text_size(px(size * 0.69)).font_weight(FontWeight::EXTRA_BOLD).text_color(brand::ink()).child(mark).into_any_element()
}

/// Who: the bot's face with the level's glyph on its corner; the app's news a square tile. Once
/// a button has done what it asked (`done`: since when), the glyph crossfades to a check.
fn face<A>(item: &Item<A>, done: Option<(Instant, bool)>) -> AnyElement {
    if item.app {
        return div()
            .flex_none()
            .size(px(30.0))
            .rounded(px(6.0))
            .bg(hex(0x232326))
            .flex()
            .items_center()
            .justify_center()
            .child(icon(CIRCLE_FADING_ARROW_UP).size(px(16.0)).text_color(brand::apricot()))
            .into_any_element();
    }
    let portrait = match item.who.is_empty() {
        true => div().size(px(30.0)).rounded_full().bg(hex(0x232326)).into_any_element(),
        false => fox_badge(&item.who, item.portrait.as_ref(), 30.0),
    };
    let corner = match done {
        None => glyph(item.level, 16.0),
        Some((at, reduced)) => {
            let length = paced(if reduced { motion::REDUCED } else { motion::ENTER });
            let fade = move |this: gpui::Div, out: bool| {
                this.absolute().top_0().left_0().with_animation(
                    ElementId::Name(format!("notify-glyph-{at:?}-{out}").into()),
                    Animation::new(length),
                    move |this, _| {
                        let t = faded_in(at, length);
                        this.opacity(if out { 1.0 - t } else { t })
                    },
                )
            };
            div()
                .relative()
                .size(px(16.0))
                .child(fade(div().child(glyph(item.level, 16.0)), true))
                .child(fade(div().child(glyph(Level::Done, 16.0)), false))
                .into_any_element()
        },
    };
    div()
        .flex_none()
        .relative()
        .size(px(30.0))
        .child(portrait)
        .child(div().absolute().right(px(-4.0)).bottom(px(-4.0)).rounded_full().border_2().border_color(hex(POP_BG)).child(corner))
        .into_any_element()
}

/// What a button did ("Approved"), in place of the buttons: it fades in and holds.
fn outcome_line(word: gpui::SharedString, at: Instant, reduced: bool) -> AnyElement {
    let length = paced(if reduced { motion::REDUCED } else { motion::ENTER });
    div()
        .mt(px(9.0))
        .h(px(28.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(brand::cream())
        .child(icon(CHECK).size(px(13.0)).text_color(brand::cream()))
        .child(word)
        .with_animation(ElementId::Name(format!("notify-outcome-{at:?}").into()), Animation::new(length), move |this, _| {
            this.opacity(faded_in(at, length))
        })
        .into_any_element()
}

/// Why a button's action failed, under its buttons: the row stays.
fn failure_line(error: &str) -> AnyElement {
    div().mt(px(6.0)).text_size(px(12.0)).line_height(px(16.0)).text_color(hex(FAILED)).child(error.to_string()).into_any_element()
}

/// `element` fading out (and, for a toast, dropping back) as `leaving` goes.
fn leaving_wrap(element: AnyElement, leaving: &Leaving, toast: bool, reduced: bool) -> AnyElement {
    let (outcome, at) = (leaving.outcome.is_some(), leaving.at);
    let (hold, exit) = leave_lengths(outcome, reduced);
    div()
        .relative()
        .w_full()
        .child(element)
        .with_animation(ElementId::Name(format!("notify-leave-{at:?}").into()), Animation::new(hold + exit), move |this, _| {
            let phase = leave_phase(outcome, at.elapsed(), reduced);
            let this = this.opacity(leave_opacity(phase));
            if toast { this.top(px(toast_drop(phase, reduced))) } else { this }
        })
        .into_any_element()
}

/// "**Scout** wants to publish …": the name bold in cream, the rest after it.
fn line<A>(item: &Item<A>, theme: &Theme) -> AnyElement {
    let text = item.line();
    let bold = HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), color: Some(brand::cream()), ..Default::default() };
    let name = if item.who.is_empty() { 0 } else { item.who.len() };
    div()
        .text_size(px(13.5))
        .line_height(px(18.0))
        .text_color(theme.foreground)
        .child(StyledText::new(text).with_highlights(vec![(0..name, bold)]))
        .into_any_element()
}

/// Where: project and more, then the task's id.
fn place<A>(item: &Item<A>) -> AnyElement {
    let mut parts: Vec<AnyElement> = Vec::new();
    for (ix, part) in item.place.iter().enumerate() {
        if ix > 0 {
            parts.push(div().text_color(hex(0x4a4a4e)).child("·").into_any_element());
        }
        parts.push(div().child(part.clone()).into_any_element());
    }
    if let Some(id) = &item.task_id {
        if !parts.is_empty() {
            parts.push(div().text_color(hex(0x4a4a4e)).child("·").into_any_element());
        }
        parts.push(crate::shell::atoms::task_key::task_key(id.clone(), px(11.5)).into_any_element());
    }
    div().mt(px(3.0)).flex().flex_wrap().items_center().gap(px(6.0)).text_size(px(12.0)).text_color(hex(MUTED)).children(parts).into_any_element()
}

/// A button as the boards draw them: the first one white, the rest outlined; "ghost" ones
/// (Later, Open Spend) bare.
fn button(id: SharedString, label: &str, primary: bool, cx: &mut Context<Shell>, on_click: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static) -> AnyElement {
    let ghost = label == t!("notify.later") || label == t!("notify.open_spend");
    let lead = (label == t!("needs.approve") || label == t!("needs.approve_hire")).then_some(CHECK);
    div()
        .id(id.clone())
        .h(px(28.0))
        .px(px(if ghost { 6.0 } else { 12.0 }))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded(px(8.0))
        .border_1()
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        // Pressed: a step darker at once, before what it does shows.
        .map(|this| {
            if primary {
                this.bg(hex(0xF6F5F4))
                    .border_color(hex(0xF6F5F4))
                    .text_color(brand::ink())
                    .hover(|style| style.opacity(0.9))
                    .active(|style| style.bg(hex(0xD9D8D6)).border_color(hex(0xD9D8D6)).opacity(1.0))
            } else if ghost {
                this.border_color(gpui::transparent_black())
                    .text_color(hex(MUTED))
                    .hover(|style| style.text_color(hex(0xF6F5F4)))
                    .active(|style| style.bg(hex(0x232326)))
            } else {
                this.bg(hex(ROW_HOVER))
                    .border_color(hex(LINE))
                    .text_color(hex(0xF6F5F4))
                    .hover(|style| style.bg(hex(0x232326)))
                    .active(|style| style.bg(hex(0x2c2c30)))
            }
        })
        .when_some(lead, |this, lead| this.child(icon(lead).size(px(13.0)).text_color(if primary { brand::ink() } else { hex(0xF6F5F4) })))
        .child(label.to_string())
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            on_click(this, window, cx);
        }))
        .into_any_element()
}

fn actions(item: &Item<Act>, place: &'static str, ix: usize, cx: &mut Context<Shell>) -> Option<AnyElement> {
    if item.actions.is_empty() {
        return None;
    }
    let buttons: Vec<AnyElement> = item
        .actions
        .iter()
        .take(notify::MAX_ACTIONS)
        .enumerate()
        .map(|(n, (label, _))| {
            let key = item.key.clone();
            let id = SharedString::from(format!("{place}-act-{ix}-{n}"));
            probed(format!("{place}-act-{ix}-{n}"), button(id, label, n == 0 && item.level.alert(), cx, move |this, window, cx| {
                this.notice_act(&key, Some(n), window, cx)
            }))
        })
        .collect();
    Some(div().mt(px(9.0)).flex().gap(px(6.0)).children(buttons).into_any_element())
}

impl Shell {
    /// The bell in the top bar: filled with the count while something needs you, an outline
    /// when nothing does; orange while its popover is open.
    pub(in crate::shell) fn top_bell(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.notify.open;
        let count = self.notice_badge(cx);
        let color = if on { brand::ink() } else { hex(MUTED) };
        let bell = if count > 0 {
            svg().data(BELL_FILLED).flex_none().size(px(16.0)).text_color(color).into_any_element()
        } else {
            icon(BELL).size(px(16.0)).text_color(color).into_any_element()
        };
        let label = match count {
            0 => t!("notify.title").into_owned(),
            1 => t!("notify.title_needs_one").into_owned(),
            n => t!("notify.title_needs_other", count = n).into_owned(),
        };
        let button = div()
            .id("top-bell")
            .relative()
            .flex_none()
            .size(px(30.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.0))
            .cursor_pointer()
            .when(on, |this| this.bg(brand::fox_orange()))
            .when(!on, |this| this.hover(|style| style.bg(hex(0x232326))))
            .child(bell)
            .children(self.bell_badge(count, on, cx))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_notices(window, cx)));
        let _ = theme;
        crate::ui::tooltip::Tooltip::new("top-bell-tip", label).trigger(probed("top-bell", button)).into_any_element()
    }

    /// The bell's count: it pops in when something comes to need you, ticks as the number
    /// changes, and shrinks out (still showing the last number) when nothing does. Drawn first,
    /// it stands still.
    fn bell_badge(&self, count: usize, on: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        const KEY: &str = "top-bell-badge";
        let reduced = motion::reduced(cx);
        let change = changes::watch(KEY, &count);
        let before = change.previous.unwrap_or(0);
        let (enter, exit) = (paced(if reduced { motion::REDUCED } else { motion::ENTER }), paced(if reduced { motion::REDUCED } else { motion::EXIT }));
        let pop = badge_motion(count, &change, changes::recent::<usize>(KEY, enter), changes::recent::<usize>(KEY, exit));
        if count == 0 && pop.is_none() {
            return None;
        }
        // Shrinking out keeps the number it had: never a 0.
        let digits = if count == 0 { before.to_string().into_any_element() } else { changes::tick("top-bell", count, cx) };
        let pill = div()
            .min_w(px(16.0))
            .h(px(16.0))
            .px(px(4.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(if on { brand::cream() } else { brand::fox_orange() })
            .border_2()
            .border_color(hex(0x101011))
            .text_size(px(10.0))
            .font_weight(FontWeight::BOLD)
            .text_color(brand::ink())
            .child(digits);
        let badge = match pop {
            None => pill.into_any_element(),
            Some(out) => {
                let length = if out { exit } else { enter };
                let generation = change.generation;
                // GPUI can't scale: the pill's own size changes, centred in its place.
                div()
                    .h(px(16.0))
                    .min_w(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(pill.with_animation(ElementId::Name(format!("{KEY}-{generation}").into()), Animation::new(length), move |this, t| {
                        let (size, opacity) = badge_pop(t, out, reduced);
                        this.min_w(px(16.0 * size)).h(px(16.0 * size)).px(px(4.0 * size)).text_size(px(10.0 * size)).opacity(opacity)
                    }))
                    .into_any_element()
            },
        };
        Some(div().absolute().top(px(-3.0)).right(px(-5.0)).child(probed("top-bell-count", badge)).into_any_element())
    }

    pub(in crate::shell) fn toggle_notices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.notify.open {
            self.close_notices(cx);
        } else {
            self.notify.open = true;
            // A new opening: its list is drawn still, and the toasts it hides start over too.
            self.notify.opens += 1;
            self.notify.toast_era += 1;
            self.notify.drawn.clear();
            self.notify.drawn_toasts.clear();
            self.notify.swapped = None;
            self.notify.company_menu = false;
            self.notify.highlight = None;
            window.focus(&self.notify.focus, cx);
        }
        cx.notify();
    }

    /// Closes the popover: what it showed is read now.
    pub(in crate::shell) fn close_notices(&mut self, cx: &mut Context<Self>) {
        if !self.notify.open {
            return;
        }
        self.notify.open = false;
        self.notify.company_menu = false;
        let shown: Vec<String> = std::mem::take(&mut self.notify.shown).into_iter().collect();
        self.read_notices(&shown, cx);
        self.refocus = true;
        cx.notify();
    }

    fn mark_all_notices_read(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<String> = self
            .notice_items(cx)
            .into_iter()
            .filter(|item| self.notify.company.as_ref().is_none_or(|company| item.app || &item.company == company))
            .map(|item| item.key)
            .collect();
        // Their dots fade rather than blink out.
        let unread: std::collections::BTreeSet<String> = keys.iter().filter(|key| !self.notify.store.is_read(key)).cloned().collect();
        self.notify.read_all = Some((Instant::now(), unread));
        self.read_notices(&keys, cx);
    }

    fn set_notice_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if tab != self.notify.tab {
            self.notify.swapped = Some(Instant::now());
        }
        self.notify.tab = tab;
        self.notify.highlight = None;
        cx.notify();
    }

    /// Drops what has finished leaving.
    fn prune_leaving(&mut self, cx: &App) {
        let reduced = motion::reduced(cx);
        self.notify.leaving.retain(|leaving| leave_phase(leaving.outcome.is_some(), leaving.at.elapsed(), reduced) != Phase::Gone);
    }

    /// What the bell lists: every notification there is, and those still leaving that have
    /// already gone from it (they hold their place until they have).
    fn bell_items(&mut self, cx: &App) -> Vec<Item<Act>> {
        self.prune_leaving(cx);
        let mut items = self.notice_items(cx);
        let ghosts: Vec<Item<Act>> =
            self.notify.leaving.iter().filter(|leaving| !items.iter().any(|item| item.key == leaving.item.key)).map(|leaving| leaving.item.clone()).collect();
        items.extend(ghosts);
        items
    }

    fn notice_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<String> = {
            let items = self.bell_items(cx);
            let listing = self.notice_listing(&items);
            listing.needs.iter().chain(&listing.today).chain(&listing.earlier).map(Row::key).collect()
        };
        let tab_ix = Tab::ALL.iter().position(|tab| *tab == self.notify.tab).unwrap_or(0);
        match event.keystroke.key.as_str() {
            "escape" => {
                if self.notify.company_menu {
                    self.notify.company_menu = false;
                    cx.notify();
                } else {
                    self.close_notices(cx);
                }
            },
            "down" if !rows.is_empty() => {
                self.notify.highlight = Some(self.notify.highlight.map_or(0, |ix| (ix + 1).min(rows.len() - 1)));
                cx.notify();
            },
            "up" if !rows.is_empty() => {
                self.notify.highlight = Some(self.notify.highlight.map_or(0, |ix| ix.saturating_sub(1)));
                cx.notify();
            },
            "enter" => {
                if let Some(key) = self.notify.highlight.and_then(|ix| rows.get(ix)).cloned() {
                    self.notice_act(&key, None, window, cx);
                }
            },
            "left" => self.set_notice_tab(Tab::ALL[(tab_ix + Tab::ALL.len() - 1) % Tab::ALL.len()], cx),
            "right" => self.set_notice_tab(Tab::ALL[(tab_ix + 1) % Tab::ALL.len()], cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn notice_listing<'a>(&self, items: &'a [Item<Act>]) -> Listing<'a, Act> {
        let today = loomfox_core::time::local(loomfox_core::time::now_secs()).date;
        notify::listing(items, self.notify.tab, self.notify.company.as_deref(), &today, |at| loomfox_core::time::local(at.max(0) as u64).date)
    }

    /// The bell's popover, over every mode.
    pub(in crate::shell) fn notice_popover(&mut self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let reduced = motion::reduced(cx);
        let frame = self.notify.presence.update(self.notify.open, pop_transition(reduced), window, cx);
        if !frame.visible() {
            return None;
        }
        // Closing: drawn as it was while it fades, touching nothing.
        let closing = !self.notify.open;
        let real = self.notice_items(cx);
        if !closing {
            // Rows that went unasked (resolved elsewhere) leave the way an approved one does.
            let gone: Vec<Item<Act>> = self
                .notify
                .drawn
                .iter()
                .filter(|drawn| !real.iter().any(|item| item.key == drawn.key) && !self.notify.leaving.iter().any(|leaving| leaving.item.key == drawn.key))
                .cloned()
                .collect();
            for item in gone {
                self.leave_notice(item, None, None, cx);
            }
            self.notify.drawn = real.clone();
        }
        let items = self.bell_items(cx);
        let today = loomfox_core::time::local(loomfox_core::time::now_secs()).date;
        let date = |at: i64| loomfox_core::time::local(at.max(0) as u64).date;
        // The counts say what is there now, not what is still leaving.
        let counts = notify::counts(&real, self.notify.company.as_deref(), &today, date);
        let listing = self.notice_listing(&items);
        let now = loomfox_core::time::now_secs() as i64;
        // Header: the title, Mark all read and the gear.
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pt(px(14.0))
            .pb(px(8.0))
            .pl(px(18.0))
            .pr(px(14.0))
            .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(t!("notify.title")))
            .child(div().flex_1())
            .child(probed(
                "notify-read-all",
                div()
                    .id("notify-read-all")
                    .h(px(28.0))
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hex(MUTED))
                    .hover(|style| style.text_color(hex(0xF6F5F4)))
                    .child(icon(CHECK).size(px(14.0)).text_color(hex(MUTED)))
                    .child(t!("notify.mark_all_read"))
                    .on_click(cx.listener(|this, _, _, cx| this.mark_all_notices_read(cx))),
            ))
            .child(probed(
                "notify-settings",
                crate::ui::tooltip::Tooltip::new("notify-settings-tip", t!("notify.settings")).trigger(
                    div()
                        .id("notify-settings")
                        .size(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .text_color(hex(MUTED))
                        .hover(|style| style.text_color(hex(0xF6F5F4)))
                        .child(icon(SETTINGS).size(px(15.0)).text_color(hex(MUTED)))
                        .on_click(cx.listener(|this, _, window, cx| this.open_notice_settings(window, cx))),
                ),
            ));
        // Tabs with their counts, and the company filter.
        let tabs: Vec<AnyElement> = counts
            .iter()
            .map(|(tab, count)| {
                let tab = *tab;
                let on = tab == self.notify.tab;
                probed(
                    format!("notify-tab-{}", tab.probe()),
                    div()
                        .id(SharedString::from(format!("notify-tab-{}", tab.probe())))
                        .px(px(8.0))
                        .pt(px(10.0))
                        .pb(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .border_b_2()
                        .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if on { hex(0xF6F5F4) } else { hex(MUTED) })
                        .hover(|style| style.text_color(hex(0xF6F5F4)))
                        .child(tab.label())
                        .child(div().text_size(px(11.0)).text_color(if on { brand::fox_orange() } else { hex(CAPTION) }).child(count.to_string()))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_notice_tab(tab, cx))),
                )
            })
            .collect();
        let company_label = self
            .notify
            .company
            .as_ref()
            .and_then(|path| self.companies.iter().find(|company| &company.path == path))
            .map(|company| company.name.clone())
            .unwrap_or_else(|| t!("notify.all_companies").into());
        let filter = probed(
            "notify-company",
            div()
                .id("notify-company")
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .text_size(px(12.0))
                .text_color(hex(CAPTION))
                .hover(|style| style.text_color(hex(0xF6F5F4)))
                .child(company_label)
                .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(hex(CAPTION)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.notify.company_menu = !this.notify.company_menu;
                    cx.notify();
                })),
        );
        let tab_row = div().flex().items_end().gap(px(2.0)).px(px(10.0)).border_b_1().border_color(hex(LINE)).children(tabs).child(div().flex_1()).child(
            div().pb(px(10.0)).pr(px(4.0)).child(filter),
        );
        // The list: what needs you, then today, then earlier, a line between them.
        let mut list: Vec<(String, AnyElement)> = Vec::new();
        let mut shown: Vec<String> = Vec::new();
        let mut ix = 0;
        for (n, rows) in [&listing.needs, &listing.today, &listing.earlier].into_iter().enumerate() {
            if rows.is_empty() {
                continue;
            }
            if !list.is_empty() {
                list.push((format!("sep-{n}"), div().mx(px(12.0)).my(px(6.0)).h(px(1.0)).bg(hex(LINE)).into_any_element()));
            }
            for row in rows {
                shown.extend(row.items().iter().map(|item| item.key.clone()));
                shown.push(row.key());
                list.push((row.key(), self.notice_row(row, ix, n == 2, now, theme, cx)));
                ix += 1;
            }
        }
        if listing.is_empty() {
            list.push(("empty".into(), self.notice_empty(theme)));
        }
        // The picked row stays on the row that took the place of one that left.
        if let Some(lit) = self.notify.highlight
            && ix > 0
            && lit >= ix
        {
            self.notify.highlight = Some(ix - 1);
        }
        if !closing {
            self.notify.shown.extend(shown);
        }
        // Named for this opening, tab and company: each starts still, and only what changes
        // while it is open moves.
        let name = format!(
            "notify-bell-{}-{}-{}",
            self.notify.opens,
            self.notify.tab.probe(),
            self.notify.company.as_ref().map(|path| path.display().to_string()).unwrap_or_default()
        );
        let list = motion_list(&name, list, cx);
        // A tab or company switch crossfades the list in place: never a slide.
        let swap = paced(motion::REDUCED);
        let list = match self.notify.swapped.filter(|at| at.elapsed() < swap) {
            Some(at) => div()
                .child(list)
                .with_animation(ElementId::Name(format!("notify-swap-{at:?}").into()), Animation::new(swap), move |this, _| this.opacity(faded_in(at, swap)))
                .into_any_element(),
            None => list,
        };
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(14.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(hex(LINE))
            .text_size(px(12.0))
            .text_color(hex(CAPTION))
            .when_some(quiet_note(self.notification_settings()), |this, note| {
                this.child(icon(MOON).size(px(13.0)).text_color(hex(CAPTION))).child(note)
            })
            .child(div().flex_1())
            .child(probed(
                "notify-footer-settings",
                div()
                    .id("notify-footer-settings")
                    .cursor_pointer()
                    .text_color(hex(0xF6F5F4))
                    .hover(|style| style.text_color(brand::fox_orange()))
                    .child(t!("notify.settings"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_notice_settings(window, cx))),
            ));
        let company_menu = self.notify.company_menu.then(|| self.notice_company_menu(cx));
        let panel = div()
            .id("notify-popover")
            .occlude()
            .track_focus(&self.notify.focus)
            .on_key_down(cx.listener(Self::notice_key))
            .relative()
            .w(px(440.0))
            .max_h(window.viewport_size().height.min(px(882.0)) - px(62.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(14.0))
            .border_1()
            .border_color(hex(LINE))
            .bg(hex(POP_BG))
            .shadow_lg()
            .child(header)
            .child(tab_row)
            .child(
                div()
                    .id("notify-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(6.0))
                    .py(px(2.0))
                    .child(list),
            )
            .child(footer)
            .children(company_menu);
        // The dim below the top bar closes it; the bell toggles it. Closing, it lets clicks through.
        let dim = div().id("notify-dim").absolute().top(px(48.0)).left_0().right_0().bottom_0().bg(hsla(240.0 / 360.0, 0.04, 0.045, 0.55));
        let dim = match closing {
            true => dim,
            false => dim.occlude().on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_notices(cx))),
        };
        // It grows out of the bell above it: GPUI can't scale, so it comes from a little
        // nearer the bell as it fades in, and goes back there closing.
        let shift = motion::slide(POP_SHIFT, frame.value, reduced);
        let overlay = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .opacity(frame.value.clamp(0.0, 1.0))
            .child(dim)
            .child(div().absolute().top(px(50.0 - shift)).right(px(86.0 - shift / 2.0)).child(probed("notify-popover", panel)));
        Some(deferred(overlay).with_priority(5).into_any_element())
    }

    fn notice_company_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut options: Vec<(String, Option<std::path::PathBuf>)> = vec![(t!("notify.all_companies").into(), None)];
        options.extend(self.companies.iter().map(|company| (company.name.clone(), Some(company.path.clone()))));
        let rows: Vec<AnyElement> = options
            .into_iter()
            .enumerate()
            .map(|(ix, (name, path))| {
                let on = self.notify.company == path;
                probed(
                    format!("notify-company-{ix}"),
                    div()
                        .id(("notify-company-row", ix))
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .hover(|style| style.bg(hex(0x232326)))
                        .child(div().flex_1().child(name))
                        .when(on, |this| this.child(icon(CHECK).size(px(13.0)).text_color(brand::fox_orange())))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.notify.company != path {
                                this.notify.swapped = Some(Instant::now());
                            }
                            this.notify.company = path.clone();
                            this.notify.company_menu = false;
                            this.notify.highlight = None;
                            cx.notify();
                        })),
                )
            })
            .collect();
        div()
            .id("notify-company-menu")
            .occlude()
            .absolute()
            .top(px(88.0))
            .right(px(12.0))
            .w(px(220.0))
            .p(px(4.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(hex(LINE))
            .bg(hex(ROW_HOVER))
            .shadow_lg()
            .flex()
            .flex_col()
            .children(rows)
            .into_any_element()
    }

    fn open_notice_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_notices(cx);
        self.open_settings_section(SettingsSection::Notifications, window, cx);
    }

    /// Nothing to list: on Needs you, what the bots are doing meanwhile.
    fn notice_empty(&self, theme: &Theme) -> AnyElement {
        let text = match self.notify.tab {
            Tab::NeedsYou => {
                let doing: usize = self
                    .companies
                    .iter()
                    .filter(|company| self.notify.company.as_ref().is_none_or(|path| &company.path == path))
                    .map(|company| company.home.doing)
                    .sum();
                match doing {
                    0 => t!("notify.empty_needs").into_owned(),
                    1 => t!("notify.empty_needs_working_one").into_owned(),
                    n => t!("notify.empty_needs_working_other", count = n).into_owned(),
                }
            },
            Tab::App => t!("notify.empty_app").into_owned(),
            Tab::All | Tab::Tasks => t!("notify.empty_all").into_owned(),
        };
        probed(
            "notify-empty",
            div().w_full().px(px(20.0)).py(px(40.0)).flex().justify_center().text_size(px(13.0)).text_color(theme.muted_foreground).child(text),
        )
    }

    /// One row: who and glyph, the line, where, a question quoted, up to two buttons, the time
    /// and the unread dot. A task's several updates are one row with each update listed.
    #[allow(clippy::too_many_arguments)]
    fn notice_row(&self, row: &Row<Act>, ix: usize, earlier: bool, now: i64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let item = row.newest();
        let members = row.items();
        let reduced = motion::reduced(cx);
        let unread = members.iter().any(|member| !self.notify.store.is_read(&member.key));
        // Mark all read: the dots it took fade out.
        let dot_fade = self.notify.read_all.as_ref().filter(|(at, keys)| {
            !unread && at.elapsed() < paced(motion::EXIT) && members.iter().any(|member| keys.contains(&member.key))
        });
        let dot_fade = dot_fade.map(|(at, _)| *at);
        // Leaving: every one of its notifications is (a task's updates go together).
        let leaving = members
            .iter()
            .map(|member| self.notify.leaving.iter().find(|leaving| leaving.item.key == member.key))
            .collect::<Option<Vec<&Leaving>>>()
            .and_then(|all| all.into_iter().max_by_key(|leaving| leaving.at));
        let done = leaving.and_then(|leaving| leaving.outcome.clone().map(|word| (word, leaving.at)));
        let failed = self.notify.failed.get(&item.key).filter(|_| leaving.is_none());
        let lit = self.notify.highlight == Some(ix);
        let key = row.key();
        let time = if earlier && now - item.at < 2 * 86_400 && now - item.at >= 3600 {
            t!("time.yesterday").into_owned()
        } else {
            crate::activity::ago(item.at, now)
        };
        let mut body = div().flex_1().min_w_0().flex().flex_col();
        match row {
            Row::One(_) => {
                body = body.child(line(item, theme)).child(place(item));
                if let Some(quote) = &item.quote {
                    body = body.child(
                        div()
                            .mt(px(7.0))
                            .px(px(9.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(hex(0x2a2a2d))
                            .bg(hex(0x101011))
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .text_color(hex(0xF6F5F4))
                            .child(quote.clone()),
                    );
                }
                // Only what you act on keeps its buttons in the bell. Once one has done what it
                // asked, what it did takes their place.
                match &done {
                    Some((word, at)) => body = body.child(outcome_line(word.clone(), *at, reduced)),
                    None if item.level.alert() => {
                        body = body.children(actions(item, "notify", ix, cx)).children(failed.map(|error| failure_line(error)));
                    },
                    None => {},
                }
            },
            Row::Group(items) => {
                let title = item.group_title.clone().unwrap_or_default();
                let same = items.iter().all(|other| other.who == item.who);
                let summary = Item {
                    text: if same { t!("notify.group_same", count = items.len(), title = title).into_owned() } else { t!("notify.group", count = items.len(), title = title).into_owned() },
                    who: if same { item.who.clone() } else { String::new() },
                    ..(*item).clone()
                };
                let steps: Vec<AnyElement> = items
                    .iter()
                    .map(|other| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(glyph(other.level, 12.0))
                            .child(if other.step.is_empty() { other.line() } else { other.step.clone() })
                            .into_any_element()
                    })
                    .collect();
                body = body.child(line(&summary, theme)).child(place(item)).child(
                    div().mt(px(8.0)).ml(px(2.0)).pl(px(10.0)).border_l_1().border_color(hex(LINE)).flex().flex_col().gap(px(4.0)).text_size(px(12.0)).text_color(hex(MUTED)).children(steps),
                );
            },
        }
        let row_el = div()
            .id(("notify-row", ix))
            .relative()
            .w_full()
            .flex()
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(11.0))
            .rounded(px(10.0))
            .cursor_pointer()
            .when(lit, |this| this.bg(hex(ROW_HOVER)))
            .hover(|style| style.bg(hex(ROW_HOVER)))
            .when(unread, |this| this.child(div().absolute().left(px(3.0)).top(px(20.0)).size(px(5.0)).rounded_full().bg(brand::fox_orange())))
            .when_some(dot_fade, |this, at| {
                let length = paced(motion::EXIT);
                this.child(
                    div().absolute().left(px(3.0)).top(px(20.0)).size(px(5.0)).rounded_full().bg(brand::fox_orange()).with_animation(
                        ElementId::Name(format!("notify-dot-{key}-{at:?}").into()),
                        Animation::new(length),
                        move |this, _| this.opacity(1.0 - faded_in(at, length)),
                    ),
                )
            })
            .child(face(item, done.as_ref().map(|(_, at)| (*at, reduced))))
            .child(body)
            .child(div().flex_none().text_size(px(12.0)).text_color(hex(CAPTION)).child(time))
            .on_click(cx.listener(move |this, _, window, cx| this.notice_act(&key, None, window, cx)));
        let row_el = match leaving {
            Some(leaving) => leaving_wrap(row_el.into_any_element(), leaving, false, reduced),
            None => row_el.into_any_element(),
        };
        probed(format!("notify-row-{ix}"), row_el)
    }

    /// The toasts, bottom right; "+N more" opens the bell. They come in from the corner, leave
    /// back the way they came (faster), and the rest close up.
    pub(in crate::shell) fn notice_toasts(&mut self, theme: &Theme, code_footer: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.notify.open {
            // Hidden by the popover: what they were is forgotten, so coming back plays nothing.
            self.notify.drawn_toasts.clear();
            return None;
        }
        self.prune_leaving(cx);
        let reduced = motion::reduced(cx);
        let items = self.notice_items(cx);
        let (shown, more) = self.notify.toasts.visible();
        let shown: Vec<Toast> = shown.into_iter().cloned().collect();
        let live: Vec<(Toast, Item<Act>)> =
            shown.into_iter().filter_map(|toast| items.iter().find(|item| item.key == toast.key).cloned().map(|item| (toast, item))).collect();
        // A toast that went unasked (it timed out, was read or resolved elsewhere) leaves from
        // where it was.
        let gone: Vec<(usize, Item<Act>)> = self
            .notify
            .drawn_toasts
            .iter()
            .enumerate()
            .filter(|(_, drawn)| !live.iter().any(|(_, item)| item.key == drawn.key) && !self.notify.leaving.iter().any(|leaving| leaving.item.key == drawn.key))
            .map(|(ix, item)| (ix, item.clone()))
            .collect();
        for (ix, item) in gone {
            self.leave_notice(item, None, Some(ix), cx);
        }
        self.notify.drawn_toasts = live.iter().map(|(_, item)| item.clone()).collect();
        let now = Instant::now();
        let mut cards: Vec<(String, AnyElement)> = Vec::new();
        for (ix, (toast, item)) in live.iter().enumerate() {
            cards.push((item.key.clone(), self.toast_card(ix, item, Some(toast), None, now, theme, cx)));
        }
        let mut leaving: Vec<Leaving> = self
            .notify
            .leaving
            .iter()
            .filter(|leaving| leaving.toast.is_some() && !live.iter().any(|(_, item)| item.key == leaving.item.key))
            .cloned()
            .collect();
        leaving.sort_by_key(|leaving| leaving.toast);
        for (n, leaving) in leaving.iter().enumerate() {
            let card = self.toast_card(100 + n, &leaving.item, None, Some(leaving), now, theme, cx);
            let card = leaving_wrap(card, leaving, true, reduced);
            let at = leaving.toast.unwrap_or(0).min(cards.len());
            cards.insert(at, (leaving.item.key.clone(), card));
        }
        if more > 0 {
            cards.push((
                "more".into(),
                div()
                    .flex()
                    .justify_end()
                    .child(probed(
                        "toast-more",
                        div()
                            .id("toast-more")
                            .occlude()
                            .h(px(28.0))
                            .px(px(12.0))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .border_1()
                            .border_color(hex(0x3A3A3D))
                            .bg(hex(ROW_HOVER))
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .hover(|style| style.bg(hex(0x232326)))
                            .child(t!("notify.more", count = more))
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_notices(window, cx))),
                    ))
                    .into_any_element(),
            ));
        }
        if cards.is_empty() {
            return None;
        }
        let list = motion_stack(&format!("notify-toasts-{}", self.notify.toast_era), cards, 10.0, cx);
        let stack = div()
            .absolute()
            .right(px(20.0))
            .bottom(px(if code_footer { 44.0 } else { 20.0 }))
            .w(px(380.0))
            .child(list)
            .child(crate::shell::organisms::design_canvas::covering(self.ds.canvas.clone()));
        Some(deferred(stack).with_priority(3).into_any_element())
    }

    /// One toast: who, the line, where and its buttons (or what they did), and ×. `toast` is
    /// its timer, None while it leaves.
    #[allow(clippy::too_many_arguments)]
    fn toast_card(&self, ix: usize, item: &Item<Act>, toast: Option<&Toast>, leaving: Option<&Leaving>, now: Instant, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let reduced = motion::reduced(cx);
        let key = item.key.clone();
        let hover_key = item.key.clone();
        let close_key = item.key.clone();
        let edge = match item.level {
            Level::NeedsYou => Some(brand::fox_orange().opacity(0.55)),
            Level::Failed | Level::Paused => Some(hex(FAILED).opacity(0.55)),
            _ => None,
        };
        let done = leaving.and_then(|leaving| leaving.outcome.clone().map(|word| (word, leaving.at)));
        let failed = self.notify.failed.get(&item.key).filter(|_| leaving.is_none());
        let spent = toast.map(|toast| toast.spent(now)).unwrap_or(0.0);
        let timed = toast.is_some_and(|toast| toast.total.is_some());
        let card = div()
            .id(("notify-toast", ix))
            .occlude()
            .relative()
            .w(px(380.0))
            .flex()
            .gap(px(10.0))
            .p(px(12.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(edge.unwrap_or(hex(0x3A3A3D)))
            .bg(hex(ROW_HOVER))
            .shadow_lg()
            .overflow_hidden()
            .cursor_pointer()
            .child(face(item, done.as_ref().map(|(_, at)| (*at, reduced))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(line(item, theme))
                    .child(place(item))
                    .map(|this| match done {
                        Some((word, at)) => this.child(outcome_line(word, at, reduced)),
                        None => this.children(actions(item, "toast", ix, cx)).children(failed.map(|error| failure_line(error))),
                    }),
            )
            .child(probed(
                format!("toast-close-{ix}"),
                div()
                    .id(("toast-close", ix))
                    .flex_none()
                    .size(px(20.0))
                    .flex()
                    .justify_center()
                    .text_color(hex(CAPTION))
                    .hover(|style| style.text_color(hex(0xF6F5F4)))
                    .child(icon(X).size(px(14.0)).text_color(hex(CAPTION)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dismiss_toast(&close_key, cx);
                    })),
            ))
            .when(timed && item.level == Level::Review, |this| {
                this.child(div().absolute().left_0().bottom_0().h(px(2.0)).w(relative(1.0 - spent)).bg(hex(REVIEW)))
            })
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.notify.toasts.hover(&hover_key, *hovered, Instant::now());
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.notice_act(&key, None, window, cx)));
        probed(format!("toast-{ix}"), card.into_any_element())
    }

    /// ×: a toast goes. What needs you stays in the bell; anything else counts as seen.
    fn dismiss_toast(&mut self, key: &str, cx: &mut Context<Self>) {
        let level = self.notify.toasts.list.iter().find(|toast| toast.key == key).map(|toast| toast.level);
        self.notify.toasts.remove(key);
        if level.is_some_and(|level| level != Level::NeedsYou) {
            self.read_notices(&[key.to_string()], cx);
        }
        cx.notify();
    }
}

/// The Notify me menu's last entry, Tell me when it's done.
const TELL: usize = 4;

impl Shell {
    fn choose_task_notify(&mut self, task: &str, choose: Option<notify::TaskMode>, cx: &mut Context<Self>) {
        let task = task.to_string();
        self.change_notifications(cx, |settings| match choose {
            Some(mode) => {
                settings.tasks.insert(task, mode);
            },
            None => {
                settings.tasks.remove(&task);
            },
        });
    }

    fn toggle_tell_done(&mut self, task: &str, cx: &mut Context<Self>) {
        let task = task.to_string();
        self.change_notifications(cx, |settings| {
            if !settings.tell_done.remove(&task) {
                settings.tell_done.insert(task);
            }
        });
    }

    /// Up and Down pick an entry, Return chooses it, Escape closes the menu.
    fn task_notify_key(&mut self, event: &KeyDownEvent, task: &str, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => {
                self.notify.task_menu = false;
                self.notify.task_highlight = None;
            },
            "down" => self.notify.task_highlight = Some(self.notify.task_highlight.map_or(0, |ix| (ix + 1).min(TELL))),
            "up" => self.notify.task_highlight = Some(self.notify.task_highlight.map_or(0, |ix| ix.saturating_sub(1))),
            "enter" => match self.notify.task_highlight {
                Some(TELL) => self.toggle_tell_done(task, cx),
                Some(0) => self.choose_task_notify(task, None, cx),
                Some(ix) => self.choose_task_notify(task, notify::TaskMode::ALL.get(ix - 1).copied(), cx),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The task page's "Notify me": how much this task tells you, always showing the current
    /// choice so it is never a hidden mute. A task never set follows Settings.
    ///
    /// `compact`: only the bell and the chevron, where the header is too narrow for the words
    /// beside the task's title; a muted task keeps its words.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn task_notify_button(&self, company: &std::path::Path, project: &str, key: &str, id: &str, compact: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let task = notify::task_key(company, project, key);
        let settings = self.notification_settings();
        let mode = settings.tasks.get(&task).copied();
        let tell_done = settings.tell_done.contains(&task);
        let open = self.notify.task_menu;
        let lit = self.notify.task_highlight;
        let label = match mode {
            Some(mode) => t!("notify.notify_me", mode = mode.label()).into_owned(),
            None => t!("notify.notify_me", mode = t!("notify.company_default")).into_owned(),
        };
        let muted = mode == Some(notify::TaskMode::Mute);
        let keys_task = task.clone();
        // The keys live on the always-drawn button, so the menu answers them from its first frame.
        let trigger = div()
            .id("tp-notify")
            .track_focus(&self.notify.task_focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if this.notify.task_menu {
                    this.task_notify_key(event, &keys_task, cx);
                } else if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.notify.task_menu = true;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .h(px(26.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(if open { brand::fox_orange() } else { theme.border })
            .cursor_pointer()
            .text_xs()
            .text_color(theme.foreground)
            .hover(|style| style.border_color(theme.ring))
            .child(icon(if muted { BELL } else { BELL_FILLED }).size(px(13.0)).text_color(if muted { theme.muted_foreground } else { brand::fox_orange() }))
            .when(!compact || muted, |this| this.child(label))
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let option = |ix: usize, title: std::borrow::Cow<'static, str>, line: std::borrow::Cow<'static, str>, on: bool, choose: Option<notify::TaskMode>, cx: &mut Context<Self>| {
            let task = task.clone();
            probed(
                format!("tp-notify-{ix}"),
                div()
                    .id(("tp-notify-option", ix))
                    .w_full()
                    .flex()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .when(on, |this| this.bg(hex(0x26262a)))
                    .when(lit == Some(ix), |this| this.bg(hex(0x2c2c30)))
                    .hover(|style| style.bg(hex(0x232326)))
                    .child(div().flex_none().w(px(14.0)).pt(px(2.0)).when(on, |this| this.child(icon(CHECK).size(px(13.0)).text_color(brand::fox_orange()))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(title))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(line)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_task_notify(&task, choose, cx))),
            )
        };
        let mut rows = vec![option(0, t!("notify.company_default"), t!("notify.default_line"), mode.is_none(), None, cx)];
        for (ix, choice) in notify::TaskMode::ALL.into_iter().enumerate() {
            rows.push(option(ix + 1, choice.label(), choice.line(), mode == Some(choice), Some(choice), cx));
        }
        let tell = {
            let task = task.clone();
            probed(
                "tp-notify-done",
                div()
                    .id("tp-notify-done")
                    .w_full()
                    .flex()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .when(muted, |this| this.opacity(0.5))
                    .when(lit == Some(TELL), |this| this.bg(hex(0x2c2c30)))
                    .hover(|style| style.bg(hex(0x232326)))
                    .child(div().flex_none().w(px(14.0)).pt(px(2.0)).when(tell_done, |this| this.child(icon(CHECK).size(px(13.0)).text_color(brand::fox_orange()))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(t!("notify.tell_done")))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(t!("notify.tell_done_line"))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_tell_done(&task, cx))),
            )
        };
        let body = div()
            .w(px(300.0))
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(div().px(px(10.0)).pt(px(4.0)).pb(px(6.0)).text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(t!("notify.notify_me_about", id = id)))
            .children(rows)
            .child(div().my(px(4.0)).mx(px(4.0)).h(px(1.0)).bg(theme.border))
            .child(tell);
        crate::ui::popover::Popover::new("tp-notify-menu", open)
            .side(crate::ui::popover::Side::Bottom)
            .align(crate::ui::popover::Align::End)
            .width(px(300.0))
            .padded(false)
            .initial_focus(self.notify.task_focus.clone())
            .on_open_change(cx.listener(|this, open: &bool, window, cx| {
                this.notify.task_menu = *open;
                this.notify.task_highlight = None;
                if *open {
                    window.focus(&this.notify.task_focus, cx);
                }
                cx.notify();
            }))
            .trigger(probed("tp-notify", trigger))
            .when(open, |this| this.child(body))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_badge_stands_still_drawn_first_and_pops_only_on_a_change() {
        // First draw of a count: nothing plays, recent or not.
        let first = changes::watch("test-bell-badge", &3usize);
        assert_eq!(badge_motion(3, &first, true, true), None);
        // 3 → 0: it shrinks out while that is recent, showing the 3 it had.
        let gone = changes::watch("test-bell-badge", &0usize);
        assert_eq!(gone.previous, Some(3));
        assert_eq!(badge_motion(0, &gone, true, true), Some(true));
        assert_eq!(badge_motion(0, &gone, true, false), None, "then it is gone");
        // 0 → 1 pops in; 1 → 2 only ticks.
        let back = changes::watch("test-bell-badge", &1usize);
        assert_eq!(badge_motion(1, &back, true, true), Some(false));
        let more = changes::watch("test-bell-badge", &2usize);
        assert_eq!(badge_motion(2, &more, true, true), None);
        // A 0 seen first draws nothing at all.
        let none = changes::watch("test-bell-badge-empty", &0usize);
        assert_eq!(badge_motion(0, &none, true, true), None);
    }

    #[test]
    fn reduce_motion_moves_nothing_and_keeps_the_fades() {
        // The popover: no travel, a plain short fade both ways.
        assert_eq!(motion::slide(POP_SHIFT, 0.0, true), 0.0);
        let reduced = pop_transition(true);
        assert_eq!((reduced.enter, reduced.exit), (motion::REDUCED, motion::REDUCED));
        let full = pop_transition(false);
        assert!(full.exit < full.enter, "it closes faster than it opens");
        assert!(full.enter <= Duration::from_millis(200));
        // A leaving toast fades but doesn't drop back.
        assert_eq!(toast_drop(Phase::Exiting(0.5), true), 0.0);
        assert!(toast_drop(Phase::Exiting(0.5), false) > 0.0);
        assert_eq!(toast_drop(Phase::Holding, false), 0.0);
        assert_eq!(leave_opacity(Phase::Exiting(0.5)), 0.5);
        // The badge keeps its size and only fades.
        assert_eq!(badge_pop(0.5, false, true).0, 1.0);
        assert!(badge_pop(0.0, false, false).0 < 1.0);
        assert_eq!(badge_pop(1.0, true, false).1, 0.0);
    }
}
