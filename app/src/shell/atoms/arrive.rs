//! Messages arriving in a chat (a DM, a channel, a thread, a task's chat): a post that came just
//! now fades in and rises 7px over `motion::ENTER` on the ease-out curve. Your own post is there
//! at once, with a quick fade. A bot's answer that takes the place of its "Thinking" row starts
//! part way in, so the row hands over to it without a blank frame.
//!
//! Only arrivals play. The posts a chat shows when it opens, history loaded above, a company
//! switch, scrolling and redraws all draw still: a list that wasn't drawn in the render before
//! counts as opened, and a new post plays only below every post already known.
//!
//! The rows keep no element id of their own, so nothing inside them (a shimmer, a spinner)
//! restarts when the entrance ends. Under Reduce Motion an arrival only fades, briefly.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, IntoElement, ParentElement, Styled, canvas, div, px};

use crate::shell::atoms::changes::paced;
use crate::ui::motion;

/// How far an arriving post starts below its place.
pub(crate) const RISE_BY: f32 = 7.0;
/// How far an answer that takes its busy row's place rises (it starts part way in).
const HANDOFF_BY: f32 = 4.0;
/// Where an answer that takes its busy row's place starts fading from: never a blank frame.
const HANDOFF_FROM: f32 = 0.35;
/// Where your own post's quick fade starts.
const QUICK_FROM: f32 = 0.5;

/// How a row comes in when it arrives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    /// Someone else's post: it fades in and rises.
    Rise,
    /// Your own: it is there at once, with a quick fade.
    Quick,
}

/// How one arrival plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Arrival {
    at: Instant,
    entry: Entry,
    /// It took the place of a busy row that went in the same frame.
    handoff: bool,
}

#[derive(Default)]
struct Memory {
    known: HashSet<String>,
    /// The render it was last drawn in (see [`next_render`]).
    drawn: u64,
    /// It showed a busy row ("Thinking", "Drafting") then.
    busy: bool,
    arriving: HashMap<String, Arrival>,
}

thread_local! {
    static RENDER: Cell<u64> = const { Cell::new(0) };
    static LISTS: RefCell<HashMap<String, Memory>> = RefCell::default();
}

/// Counts the window's renders: a list not drawn in the render before this one was just opened
/// (or shown again), and its posts are already there, not arriving.
pub(crate) fn next_render() {
    RENDER.with(|render| render.set(render.get() + 1));
}

/// Which render this is (see [`next_render`]): for other motions that must not play when what
/// they follow is drawn again after a while away.
pub(crate) fn render() -> u64 {
    RENDER.with(Cell::get)
}

/// This frame's arrivals in one list.
#[derive(Default)]
pub(crate) struct Arrivals {
    rows: HashMap<String, Arrival>,
    reduced: bool,
}

/// Which of `rows` (each list's rows in order, with how each comes in) arrive now. `list` names
/// the list for good (with its company, so a switch never plays). `busy`: a bot's busy row shows
/// in it this frame; the post that comes as the busy row goes takes its place.
pub(crate) fn arrivals(list: &str, rows: &[(String, Entry)], busy: bool, cx: &App) -> Arrivals {
    let render = RENDER.with(Cell::get);
    let now = Instant::now();
    let reduced = motion::reduced(cx);
    let rows = LISTS.with(|lists| {
        let mut lists = lists.borrow_mut();
        let memory = lists.entry(list.to_string()).or_default();
        let opened = memory.drawn == 0 || memory.drawn + 1 < render;
        let handoff = memory.busy && !busy;
        let new = if opened { Vec::new() } else { arriving(&memory.known, rows) };
        if opened {
            memory.arriving.clear();
        }
        for (key, entry) in new {
            memory.arriving.insert(key.clone(), Arrival { at: now, entry, handoff: handoff && entry == Entry::Rise });
        }
        memory.known.extend(rows.iter().map(|(key, _)| key.clone()));
        memory.drawn = render;
        memory.busy = busy;
        memory.arriving.retain(|key, arrival| now.duration_since(arrival.at) < length(arrival.entry, reduced) && rows.iter().any(|(row, _)| row == key));
        memory.arriving.clone()
    });
    Arrivals { rows, reduced }
}

/// Row `key` of `list` is there already: it draws still when it comes. For your own post taking
/// the place of the row that showed it on its way, so it never fades in a second time.
pub(crate) fn settle(list: &str, key: &str) {
    LISTS.with(|lists| {
        lists.borrow_mut().entry(list.to_string()).or_default().known.insert(key.to_string());
    });
}

/// [`arrivals`] for rows already built into `body`: `at` gives each one's place in it, key
/// and entry, in order. Rows not named there (day lines, cards) draw as they are.
pub(crate) fn play_in(list: &str, body: &mut [AnyElement], at: &[(usize, String, Entry)], busy: bool, cx: &App) {
    let rows: Vec<(String, Entry)> = at.iter().map(|(_, key, entry)| (key.clone(), *entry)).collect();
    let arrivals = arrivals(list, &rows, busy, cx);
    if arrivals.rows.is_empty() {
        return;
    }
    for (ix, key, _) in at {
        if let Some(slot) = body.get_mut(*ix) {
            let row = std::mem::replace(slot, div().into_any_element());
            *slot = arrivals.row(key, row);
        }
    }
}

/// The rows of `rows` that arrive: new, and below every row already `known` (history loaded
/// above the posts you have is not an arrival).
fn arriving(known: &HashSet<String>, rows: &[(String, Entry)]) -> Vec<(String, Entry)> {
    let last_known = rows.iter().rposition(|(key, _)| known.contains(key));
    rows.iter()
        .enumerate()
        .filter(|(ix, (key, _))| last_known.is_none_or(|last| *ix > last) && !known.contains(key))
        .map(|(_, row)| row.clone())
        .collect()
}

/// How long an entrance plays.
fn length(entry: Entry, reduced: bool) -> Duration {
    match (entry, reduced) {
        (Entry::Quick, _) | (_, true) => paced(motion::REDUCED),
        (Entry::Rise, false) => paced(motion::ENTER),
    }
}

/// Where an arrival is `t` (0 → 1, linear) into its entrance: how far below its place it is
/// drawn, and its opacity.
fn entrance(entry: Entry, handoff: bool, reduced: bool, t: f32) -> (f32, f32) {
    let t = t.clamp(0.0, 1.0);
    match entry {
        Entry::Quick => (0.0, QUICK_FROM + (1.0 - QUICK_FROM) * t),
        Entry::Rise if reduced => (0.0, if handoff { HANDOFF_FROM + (1.0 - HANDOFF_FROM) * t } else { t }),
        Entry::Rise => {
            let eased = motion::ease_out(t);
            if handoff {
                (HANDOFF_BY * (1.0 - eased), HANDOFF_FROM + (1.0 - HANDOFF_FROM) * eased)
            } else {
                (RISE_BY * (1.0 - eased), eased)
            }
        },
    }
}

impl Arrivals {
    /// `element` as row `key` draws it this frame: still, or partway into its entrance.
    pub(crate) fn row(&self, key: &str, element: AnyElement) -> AnyElement {
        let Some(arrival) = self.rows.get(key) else { return element };
        let length = length(arrival.entry, self.reduced);
        let elapsed = arrival.at.elapsed();
        if elapsed >= length {
            return element;
        }
        let (below, opacity) = entrance(arrival.entry, arrival.handoff, self.reduced, elapsed.as_secs_f32() / length.as_secs_f32());
        // Drawn from the time it arrived, each frame asked for while it plays: no element id,
        // so what is inside keeps its own animations' state when the entrance ends.
        // A full-width column, as the list's own, so the row lays out as it will stay.
        div()
            .relative()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .top(px(below))
            .opacity(opacity)
            .child(element)
            .child(canvas(|_, window, _| window.request_animation_frame(), |_, _, _, _| {}).absolute().size_0())
            .into_any_element()
    }

    /// Whether `key` arrives this frame (for the checks).
    #[cfg(test)]
    fn plays(&self, key: &str) -> bool {
        self.rows.contains_key(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(names: &[&str]) -> Vec<(String, Entry)> {
        names.iter().map(|name| (name.to_string(), Entry::Rise)).collect()
    }

    fn known(names: &[&str]) -> HashSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn only_posts_below_the_known_ones_arrive() {
        let have = known(&["a", "b"]);
        let new: Vec<String> = arriving(&have, &keys(&["a", "b", "c"])).into_iter().map(|(key, _)| key).collect();
        assert_eq!(new, ["c"]);
        // History loaded above what you have stays still.
        assert!(arriving(&have, &keys(&["y", "z", "a", "b"])).is_empty());
        // Nothing known yet (the list was empty): everything below is new.
        assert_eq!(arriving(&HashSet::new(), &keys(&["a"])).len(), 1);
    }

    #[test]
    fn an_arrival_rises_into_place_and_your_post_is_there_at_once() {
        let (below, opacity) = entrance(Entry::Rise, false, false, 0.0);
        assert_eq!((below, opacity), (RISE_BY, 0.0));
        assert!((6.0..=8.0).contains(&RISE_BY));
        let (below, opacity) = entrance(Entry::Rise, false, false, 1.0);
        assert!(below.abs() < 1e-3 && (opacity - 1.0).abs() < 1e-3);
        // Ease-out: most of the way by half time.
        assert!(entrance(Entry::Rise, false, false, 0.5).1 > 0.8);
        // Yours never moves and starts half seen.
        assert_eq!(entrance(Entry::Quick, false, false, 0.0), (0.0, QUICK_FROM));
        // Under Reduce Motion nothing moves.
        assert_eq!(entrance(Entry::Rise, false, true, 0.3).0, 0.0);
    }

    #[test]
    fn an_answer_taking_its_busy_rows_place_never_starts_blank() {
        let (below, opacity) = entrance(Entry::Rise, true, false, 0.0);
        assert!(opacity >= HANDOFF_FROM && below <= HANDOFF_BY);
        assert!(entrance(Entry::Rise, true, true, 0.0).1 >= HANDOFF_FROM);
    }

    #[gpui::test]
    fn a_chat_opening_plays_nothing_then_new_posts_arrive(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let list = "test-open";
            next_render();
            assert!(!arrivals(list, &keys(&["a", "b"]), false, cx).plays("a"));
            next_render();
            let now = arrivals(list, &keys(&["a", "b", "c"]), false, cx);
            assert!(now.plays("c") && !now.plays("b"));
            // A redraw mid-entrance keeps it playing from when it came.
            next_render();
            assert!(arrivals(list, &keys(&["a", "b", "c"]), false, cx).plays("c"));
            // Shown again after a while away (not drawn in the render before): it opens still.
            next_render();
            next_render();
            assert!(!arrivals(list, &keys(&["a", "b", "c", "d"]), false, cx).plays("d"));
        });
    }

    #[gpui::test]
    fn the_answer_that_ends_a_busy_row_is_a_handoff(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let list = "test-handoff";
            next_render();
            arrivals(list, &[("you".into(), Entry::Quick), ("busy".into(), Entry::Rise)], true, cx);
            next_render();
            let now = arrivals(list, &[("you".into(), Entry::Quick), ("reply".into(), Entry::Rise)], false, cx);
            assert!(now.rows.get("reply").is_some_and(|arrival| arrival.handoff));
        });
    }

    /// Your post that takes the place of the row that showed it on its way draws still: it was
    /// on screen already, so it never fades in again. Anything after it still arrives.
    #[gpui::test]
    fn a_settled_post_of_yours_draws_still(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let list = "test-settle";
            next_render();
            arrivals(list, &keys(&["a"]), false, cx);
            settle(list, "mine");
            next_render();
            assert!(!arrivals(list, &[("a".into(), Entry::Rise), ("mine".into(), Entry::Quick)], false, cx).plays("mine"));
            next_render();
            assert!(arrivals(list, &[("a".into(), Entry::Rise), ("mine".into(), Entry::Quick), ("reply".into(), Entry::Rise)], false, cx).plays("reply"));
        });
    }
}
