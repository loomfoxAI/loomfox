//! A message list's scroll (a channel, a thread, a DM, your notes). It follows what arrives
//! down while you are at the bottom, never pulls you out of history, and keeps how far you have
//! read for the "N new messages" bar, the New line and the jump to the latest.
//!
//! GPUI's `scroll_to_bottom()` goes to the bottom of the next frame only. A post you send shows
//! as a "Sending…" row, which goes once the post is written, and the post itself appears a
//! read of the channel later: one bottom asked for at send time is long spent by then, and the
//! post landed below the fold. So the list decides on every frame, from what it draws.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, Bounds, Pixels, ScrollHandle, Window, point, px};

/// Within this of the bottom you are at the bottom: what arrives follows you down.
pub(in crate::shell) const NEAR_BOTTOM: f32 = 80.0;
/// Where the New line lands when the list goes to it: this far under the top, below the bar.
const LINE_MARGIN: f32 = 56.0;

/// Whether a list scrolled `scrolled` down of `max` goes down to what just arrived: always for
/// your own message, else only when you were at the bottom or near it.
pub(in crate::shell) fn follows(scrolled: f32, max: f32, yours: bool) -> bool {
    yours || max - scrolled <= NEAR_BOTTOM
}

/// Whether the list still sticks to its bottom this frame, given whether it stuck last frame
/// (`pinned`), how far down it was then (`last`) and is now (`scrolled`) of `max`. Only your
/// scrolling up lets go: what grows under a stuck list (a bot's steps, its answer, a card that
/// takes room below the list) moves the bottom away from it without moving it, and it follows.
/// Scrolling back to the bottom sticks again.
pub(in crate::shell) fn sticks(pinned: bool, last: f32, scrolled: f32, max: f32) -> bool {
    if max - scrolled <= 1.0 {
        return true;
    }
    pinned && scrolled >= last - 1.0
}

/// "3", or "10+" past nine.
pub(in crate::shell) fn count_words(n: usize) -> String {
    if n > 9 { "10+".to_string() } else { n.to_string() }
}

/// The bar's words: "3 new messages since 09:40", "since yesterday at 09:40", "since Dec 3 at
/// 09:40". `offset` is the local time's from UTC, in seconds.
pub(in crate::shell) fn new_messages_line(n: usize, first: u64, now: u64, offset: i64) -> String {
    let what = if n == 1 { "new message" } else { "new messages" };
    let local = (first as i64 + offset).max(0) as u64;
    let (_, time) = loomfox_core::time::civil(local);
    let clock = time.get(..5).unwrap_or_default();
    let day = crate::shell::organisms::home_work::day_word_at(first, now, offset);
    let since = if day == "today" { clock.to_string() } else { format!("{day} at {clock}") };
    format!("{} {what} since {since}", count_words(n))
}

/// What one frame of a list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) struct Frame {
    /// Others' messages after what you read: how many, and when the first came (the bar).
    pub unread: usize,
    pub first: Option<u64>,
    /// The New line goes above the first of others' messages after this.
    pub line: Option<u64>,
    /// Up in the history: the jump to the latest shows.
    pub scrolled_up: bool,
    /// Just came back to the bottom with something unread: the page counts as read now.
    pub read: bool,
}

/// A list's scroll handle (give it to its `ScrollArea`) and what it knows of the list. Clones
/// share it, so a listener can keep one.
#[derive(Clone, Default)]
pub(in crate::shell) struct ChatScroll {
    pub handle: ScrollHandle,
    state: Rc<RefCell<State>>,
}

#[derive(Default)]
struct State {
    /// The list drawn last (a channel, a thread's first post, a worker).
    key: Option<String>,
    /// What its rows were, to tell when one came or went.
    rows: u64,
    /// You read everything up to here (Unix seconds).
    seen: u64,
    line: Option<u64>,
    /// Go to the New line once it is laid out (opening a list with unread messages).
    jump: bool,
    /// The New line's top within the content, as last laid out.
    line_top: Option<Pixels>,
    /// You scrolled up into the history since the list opened or you last read it.
    away: bool,
    /// The handle's offsets are this list's (not the one shown before it).
    settled: bool,
    /// You just sent something: go down to it whoever else posted meanwhile.
    yours: bool,
    /// The list sticks to its bottom: what grows under it follows, until you scroll up.
    pinned: bool,
    /// How far down it was scrolled last frame, to tell your scrolling up from the list growing.
    last: f32,
}

impl ChatScroll {
    /// Decides this frame's scroll for the list `key`, drawn with `rows` (anything that changes
    /// when a row comes or goes). `newest_yours`: the last row is yours. `arrivals`: when each
    /// of others' messages came, oldest first. `opened`: what you had read when the page opened.
    pub fn frame(&self, key: &str, rows: u64, newest_yours: bool, arrivals: &[u64], opened: u64, now: u64) -> Frame {
        let mut state = self.state.borrow_mut();
        // The last frame's: the list as you saw it before this one.
        let scrolled = -f32::from(self.handle.offset().y);
        let max = f32::from(self.handle.max_offset().y);
        if state.key.as_deref() != Some(key) {
            let unread = loomfox_core::unread::count(arrivals, opened);
            *state = State { key: Some(key.to_string()), rows, seen: opened, jump: unread > 0, last: scrolled, ..State::default() };
            if unread > 0 {
                state.line = Some(opened);
            } else {
                state.pinned = true;
                self.handle.scroll_to_bottom();
            }
            state.settled = true;
            return Frame { unread, first: arrivals.iter().copied().find(|at| *at > opened), line: state.line, ..Frame::default() };
        }
        // Opened with unread messages: to the New line, once a frame has laid it out.
        let mut jumped = false;
        if state.jump && let Some(top) = state.line_top {
            state.jump = false;
            jumped = true;
            // `state` is borrowed here: `scroll_to` leaves it alone.
            state.pinned = false;
            self.scroll_to(top);
        }
        let settled = state.settled && !state.jump && !jumped;
        let pinned = settled && sticks(state.pinned, state.last, scrolled, max);
        state.pinned = pinned;
        state.last = scrolled;
        let mut followed = false;
        if rows != state.rows {
            state.rows = rows;
            let yours = newest_yours || std::mem::take(&mut state.yours);
            if !state.jump && (pinned || follows(scrolled, max, yours)) {
                state.pinned = true;
                self.handle.scroll_to_bottom();
                followed = true;
                if yours {
                    // Writing in a list reads it, as in any chat.
                    state.seen = now;
                    state.away = false;
                }
            }
        } else if pinned {
            // Stays at the bottom while what is there grows (a picture loading, a bot's steps).
            self.handle.scroll_to_bottom();
        }
        let up = settled && max - scrolled > NEAR_BOTTOM && !followed && !pinned;
        if up {
            state.away = true;
        }
        let mut unread = loomfox_core::unread::count(arrivals, state.seen);
        if unread > 0 && state.line.is_none() {
            state.line = Some(state.seen);
        }
        let mut read = false;
        // Back at the bottom: from the history, or followed down to what just came.
        if unread > 0 && settled && !up && (state.away || followed) {
            state.seen = now;
            state.away = false;
            unread = 0;
            read = true;
        }
        Frame { unread, first: arrivals.iter().copied().find(|at| *at > state.seen), line: state.line, scrolled_up: up, read }
    }

    /// You sent something to this list: it goes down to it.
    pub fn yours(&self) {
        let mut state = self.state.borrow_mut();
        state.yours = true;
        state.jump = false;
        state.pinned = true;
        self.handle.scroll_to_bottom();
    }

    /// Mark as read: the bar and the New line go.
    pub fn mark_read(&self, now: u64) {
        let mut state = self.state.borrow_mut();
        state.seen = now;
        state.line = None;
        state.away = false;
    }

    /// The jump to the latest: to the bottom, everything read.
    pub fn to_latest(&self, now: u64) {
        let mut state = self.state.borrow_mut();
        state.seen = now;
        state.away = false;
        state.pinned = true;
        self.handle.scroll_to_bottom();
    }

    /// The bar: to the New line, a little under the top so the bar doesn't cover it.
    pub fn to_line(&self, window: &mut Window) {
        let top = self.state.borrow().line_top;
        match top {
            Some(top) => {
                self.state.borrow_mut().pinned = false;
                self.scroll_to(top);
                window.refresh();
            },
            None => self.state.borrow_mut().jump = true,
        }
    }

    /// Scrolls so `top` sits just under the bar. Never borrows `state`: `frame` holds it.
    fn scroll_to(&self, top: Pixels) {
        let max = self.handle.max_offset().y;
        let y = (top - px(LINE_MARGIN)).max(px(0.0)).min(max);
        let x = self.handle.offset().x;
        self.handle.set_offset(point(x, -y));
    }

    /// For the New line's `on_children_prepainted`: keeps where it is in the content, and asks
    /// for the next frame when the list opened with unread messages goes there.
    pub fn line_probe(&self) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
        let this = self.clone();
        move |bounds, window, _| {
            let Some(line) = bounds.first() else { return };
            // Laid out where the scroll put it: back to where it sits in the content.
            let top = line.top() - this.handle.bounds().top() - this.handle.offset().y;
            let jump = {
                let mut state = this.state.borrow_mut();
                state.line_top = Some(top);
                state.jump
            };
            if jump {
                // Mid-frame the offset is spent: the next frame's list goes there.
                window.on_next_frame(|window, _| window.refresh());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_onto_unread_messages_goes_to_the_new_line_without_a_double_borrow() {
        // Opened with a message that came after what you'd read: it waits for the New line.
        let scroll = ChatScroll::default();
        let first = scroll.frame("dm-reed", 2, false, &[200], 100, 300);
        assert_eq!(first.unread, 1);
        assert_eq!(first.line, Some(100));
        // A frame laid the New line out (its probe), then the next frame goes there. This
        // panicked with "already borrowed" when the jump borrowed the state `frame` held.
        scroll.state.borrow_mut().line_top = Some(px(500.0));
        scroll.frame("dm-reed", 2, false, &[200], 100, 301);
        let state = scroll.state.borrow();
        assert!(!state.jump, "it went to the line once");
        assert!(!state.pinned, "going up to the line lets go of the bottom");
    }

    #[test]
    fn your_own_message_always_follows() {
        assert!(follows(0.0, 2_000.0, true));
    }

    #[test]
    fn others_messages_follow_only_from_near_the_bottom() {
        assert!(follows(2_000.0, 2_000.0, false));
        assert!(follows(1_930.0, 2_000.0, false));
        assert!(!follows(1_900.0, 2_000.0, false));
        assert!(!follows(0.0, 2_000.0, false));
        // A list too short to scroll is always at its bottom.
        assert!(follows(0.0, 0.0, false));
    }

    #[test]
    fn a_stuck_list_follows_what_grows_under_it() {
        // At the bottom of 1000: stuck.
        assert!(sticks(false, 1_000.0, 1_000.0, 1_000.0));
        // A bot's steps added 45px, then 90px more, then the review card took 110px below the
        // list: the bottom moved off without the list moving. It still sticks, however far.
        assert!(sticks(true, 1_000.0, 1_000.0, 1_045.0));
        assert!(sticks(true, 1_000.0, 1_000.0, 1_245.0));
    }

    #[test]
    fn scrolling_up_lets_go_and_the_bottom_sticks_again() {
        // You scrolled up 5px from the bottom: let go, nothing pulls you down.
        assert!(!sticks(true, 1_000.0, 995.0, 1_000.0));
        // Let go, the list grows: still let go.
        assert!(!sticks(false, 995.0, 995.0, 1_200.0));
        // Back at the bottom: stuck again.
        assert!(sticks(false, 995.0, 1_200.0, 1_200.0));
    }

    #[test]
    fn counts_past_nine_read_ten_plus() {
        assert_eq!(count_words(1), "1");
        assert_eq!(count_words(9), "9");
        assert_eq!(count_words(10), "10+");
        assert_eq!(count_words(42), "10+");
    }

    #[test]
    fn the_bar_says_how_many_and_since_when() {
        // 2026-12-13 09:40 UTC, and the next day's noon.
        let first = 1_797_154_800;
        let today = first + 3_600;
        assert_eq!(new_messages_line(1, first, today, 0), "1 new message since 09:40");
        assert_eq!(new_messages_line(3, first, today, 0), "3 new messages since 09:40");
        assert_eq!(new_messages_line(12, first, today, 0), "10+ new messages since 09:40");
        assert_eq!(new_messages_line(2, first, first + 86_400, 0), "2 new messages since yesterday at 09:40");
        assert_eq!(new_messages_line(2, first, first + 5 * 86_400, 0), "2 new messages since Dec 13 at 09:40");
        // In local time.
        assert_eq!(new_messages_line(2, first, today, 3_600), "2 new messages since 10:40");
    }

    #[test]
    fn a_list_opens_at_its_first_unread_message_and_counts_them() {
        let scroll = ChatScroll::default();
        let frame = scroll.frame("launch", 1, false, &[100, 200, 300], 150, 400);
        assert_eq!(frame, Frame { unread: 2, first: Some(200), line: Some(150), scrolled_up: false, read: false });
        // Nothing unread: no bar and no line.
        let frame = scroll.frame("other", 1, false, &[100], 150, 400);
        assert_eq!(frame, Frame::default());
    }

    #[test]
    fn mark_as_read_hides_the_bar_and_the_line() {
        let scroll = ChatScroll::default();
        scroll.frame("launch", 1, false, &[100, 200], 50, 400);
        scroll.mark_read(400);
        let frame = scroll.frame("launch", 1, false, &[100, 200], 50, 400);
        assert_eq!((frame.unread, frame.line), (0, None));
    }

    #[test]
    fn your_message_reads_the_list() {
        let scroll = ChatScroll::default();
        scroll.frame("launch", 1, false, &[100, 200], 50, 400);
        scroll.yours();
        let frame = scroll.frame("launch", 2, true, &[100, 200], 50, 400);
        assert_eq!(frame.unread, 0);
    }
}
