//! Lists whose rows come, go and move with motion: a row that arrives comes in 8px down with a
//! fade, a row that leaves closes its space up, and a row that moves (to another group, say)
//! slides from where it was (FLIP: drawn at its new place, offset back to its old one, then let
//! go). Only a change of the list's rows plays: a page that opens, scrolls or reflows draws
//! still, and a list seen for the first time never animates.
//!
//! Under Reduce Motion, rows that arrive only fade, and leaving and moving are instant.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    AnimationExt, AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    ParentElement, Pixels, Styled, Window, canvas, div, point, px,
};

use crate::shell::atoms::changes::paced;
use crate::ui::motion;

/// How far an arriving row starts below its place.
const ARRIVE: f32 = 8.0;

/// A row's place under its list's top as drawn, the frame it was drawn in, and the move it is
/// playing (from how far off, since when).
type Place = (f32, u64, Option<(f32, Instant)>);

#[derive(Default)]
struct ListMemory {
    /// The rows at the last draw, in order; None before the first.
    keys: Option<Vec<String>>,
    /// Each row's height as last drawn, for the space it leaves.
    heights: HashMap<String, f32>,
    /// When each row arrived, while its entrance plays.
    arrived: HashMap<String, Instant>,
    /// Rows gone, with where they were, their height and when they left.
    leaving: Vec<(String, usize, f32, Instant)>,
    /// The rows changed since the last layout: the next one may move them (FLIP).
    reordered: bool,
    /// Counts layouts, so a row knows whether it was drawn in the one before.
    frame: u64,
    /// Each row's place under the list's top as drawn, the frame it was drawn in, and the move
    /// it is playing (from how far off, since when).
    places: HashMap<String, Place>,
}

thread_local! {
    static LISTS: RefCell<HashMap<String, ListMemory>> = RefCell::default();
    /// The list being laid out, and where its top is.
    static SCOPE: RefCell<Option<(String, Pixels, u64, bool)>> = const { RefCell::new(None) };
}

/// `rows` (each with a key unique in the list) as a column, with their arrivals, departures
/// and moves animated. `list` names the list for good (include what it belongs to, the company
/// say, so switching it never plays as a change).
pub(crate) fn motion_list(list: &str, rows: Vec<(String, AnyElement)>, cx: &App) -> AnyElement {
    motion_list_gap(list, rows, 0.0, cx)
}

/// [`motion_list`] with `gap` px between rows.
pub(crate) fn motion_list_gap(list: &str, rows: Vec<(String, AnyElement)>, gap: f32, cx: &App) -> AnyElement {
    motion_list_from(list, rows.into_iter().map(|(key, row)| (key, None, row)).collect(), gap, cx)
}

/// [`motion_list_gap`] where a row may name another row it comes from (a pinned copy of a
/// post, say): a new row whose origin was drawn last time slides from the origin's place
/// instead of coming in 8px down. Under Reduce Motion it fades in where it is.
pub(crate) fn motion_list_from(list: &str, rows: Vec<(String, Option<String>, AnyElement)>, gap: f32, cx: &App) -> AnyElement {
    motion_column(list, rows, gap, false, cx)
}

/// [`motion_list_gap`] for a column held by its bottom edge (toasts in a corner): a row that
/// comes in on top leaves the rows under it where they are, since their places are measured
/// from the bottom.
pub(crate) fn motion_stack(list: &str, rows: Vec<(String, AnyElement)>, gap: f32, cx: &App) -> AnyElement {
    motion_column(list, rows.into_iter().map(|(key, row)| (key, None, row)).collect(), gap, true, cx)
}

fn motion_column(list: &str, rows: Vec<(String, Option<String>, AnyElement)>, gap: f32, bottom: bool, cx: &App) -> AnyElement {
    let reduced = motion::reduced(cx);
    let origins: HashMap<String, String> =
        rows.iter().filter_map(|(key, origin, _)| origin.clone().map(|origin| (key.clone(), origin))).collect();
    let rows: Vec<(String, AnyElement)> = rows.into_iter().map(|(key, _, row)| (key, row)).collect();
    let now = Instant::now();
    let keys: Vec<String> = rows.iter().map(|(key, _)| key.clone()).collect();
    let (arrived, leaving) = LISTS.with(|lists| {
        let mut lists = lists.borrow_mut();
        let memory = lists.entry(list.to_string()).or_default();
        if let Some(before) = memory.keys.take() {
            // Rows that stay changed order, or rows came in above others: those move (FLIP).
            // Rows that only left don't: their space closes up under the rows below.
            let stayed: Vec<&String> = before.iter().filter(|key| keys.contains(key)).collect();
            let kept: Vec<&String> = keys.iter().filter(|key| before.contains(key)).collect();
            if stayed != kept || keys.len() > kept.len() {
                memory.reordered = true;
            }
            for key in keys.iter().filter(|key| !before.contains(key)) {
                // One from a row that was there moves from it (see `Flip`) instead.
                if reduced || !origins.get(key).is_some_and(|origin| before.contains(origin)) {
                    memory.arrived.insert(key.clone(), now);
                }
            }
            for (ix, key) in before.iter().enumerate().filter(|(_, key)| !keys.contains(key)) {
                memory.arrived.remove(key);
                if let Some(height) = memory.heights.get(key).copied().filter(|_| !reduced) {
                    memory.leaving.push((key.clone(), ix, height, now));
                }
            }
        }
        memory.keys = Some(keys.clone());
        let entrance = if reduced { paced(motion::REDUCED) } else { paced(motion::ENTER) };
        memory.arrived.retain(|_, at| now.duration_since(*at) < entrance);
        memory.leaving.retain(|(key, _, _, at)| now.duration_since(*at) < paced(motion::EXIT) && !keys.contains(key));
        (memory.arrived.clone(), memory.leaving.clone())
    });
    let mut out: Vec<AnyElement> = Vec::with_capacity(rows.len() + leaving.len());
    for (key, row) in rows {
        let measure = {
            let (list, key) = (list.to_string(), key.clone());
            move |bounds: Vec<Bounds<Pixels>>, _: &mut Window, _: &mut App| {
                if let Some(bounds) = bounds.first() {
                    LISTS.with(|lists| {
                        if let Some(memory) = lists.borrow_mut().get_mut(&list) {
                            memory.heights.insert(key.clone(), f32::from(bounds.size.height));
                        }
                    });
                }
            }
        };
        let row = div().on_children_prepainted(measure).child(row);
        let length = if reduced { paced(motion::REDUCED) } else { paced(motion::ENTER) };
        let row = match arrived.get(&key).map(Instant::elapsed).filter(|ago| *ago < length) {
            Some(ago) => {
                // Timed from when it arrived, each frame asked for while it plays, so a redraw
                // mid-entrance never restarts it. No element id: the row inside stays the same
                // element when the entrance ends, so a press held across that moment lands.
                let t = (ago.as_secs_f32() / length.as_secs_f32()).min(1.0);
                let t = if reduced { t } else { motion::ease_out(t) };
                div()
                    .relative()
                    .top(px(motion::slide(ARRIVE, t, reduced)))
                    .opacity(t)
                    .child(row)
                    .child(canvas(|_, window, _| window.request_animation_frame(), |_, _, _, _| {}).absolute().size_0())
                    .into_any_element()
            },
            None => row.into_any_element(),
        };
        let origin = origins.get(&key).cloned();
        out.push(Flip { list: list.to_string(), key, origin, child: Some(row) }.into_any_element());
    }
    for (key, ix, height, at) in leaving {
        let space = div().flex_none().with_animation(ElementId::Name(format!("leave-{list}-{key}").into()), gpui::Animation::new(paced(motion::EXIT)), move |this, _| {
            let t = motion::ease_out((at.elapsed().as_secs_f32() / paced(motion::EXIT).as_secs_f32()).min(1.0));
            // Its gap closes with it, so the rows under it end where they will stay.
            this.h(px(height * (1.0 - t))).mt(px(-gap * t))
        });
        out.insert(ix.min(out.len()), space.into_any_element());
    }
    Scope { list: list.to_string(), child: Some(div().flex().flex_col().gap(px(gap)).children(out).into_any_element()), reduced, bottom }
        .into_any_element()
}

/// The list's column: tells its rows where its top (or, held by its bottom, its bottom) is, so
/// a row's place doesn't change when the page scrolls.
struct Scope {
    list: String,
    child: Option<AnyElement>,
    reduced: bool,
    bottom: bool,
}

impl Element for Scope {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, AnyElement) {
        let mut child = self.child.take().unwrap_or_else(|| div().into_any_element());
        (child.request_layout(window, cx), child)
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, child: &mut AnyElement, window: &mut Window, cx: &mut App) {
        let (frame, moves) = LISTS.with(|lists| {
            let mut lists = lists.borrow_mut();
            let memory = lists.entry(self.list.clone()).or_default();
            memory.frame += 1;
            (memory.frame, std::mem::take(&mut memory.reordered) && !self.reduced)
        });
        let edge = if self.bottom { bounds.bottom() } else { bounds.origin.y };
        let outer = SCOPE.with(|scope| scope.replace(Some((self.list.clone(), edge, frame, moves))));
        child.prepaint(window, cx);
        SCOPE.with(|scope| *scope.borrow_mut() = outer);
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, child: &mut AnyElement, _: &mut (), window: &mut Window, cx: &mut App) {
        child.paint(window, cx);
    }
}

/// A row that slides from where it was drawn last when the list's rows change.
struct Flip {
    list: String,
    key: String,
    /// The row it comes from, when new: it slides from there.
    origin: Option<String>,
    child: Option<AnyElement>,
}

/// Where a moving row is drawn, `elapsed` into its move from `from` px off: eases to 0.
fn flip_offset(from: f32, elapsed: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / paced(motion::ENTER).as_secs_f32()).min(1.0);
    from * (1.0 - motion::ease_out(t))
}

impl Element for Flip {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, AnyElement) {
        let mut child = self.child.take().unwrap_or_else(|| div().into_any_element());
        (child.request_layout(window, cx), child)
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, child: &mut AnyElement, window: &mut Window, cx: &mut App) {
        let scope = SCOPE.with(|scope| scope.borrow().clone()).filter(|(list, ..)| *list == self.list);
        let Some((_, top, frame, moves)) = scope else {
            child.prepaint(window, cx);
            return;
        };
        let now = Instant::now();
        let place = f32::from(bounds.origin.y - top);
        let offset = LISTS.with(|lists| {
            let mut lists = lists.borrow_mut();
            let memory = lists.entry(self.list.clone()).or_default();
            // A new row with an origin starts from where the origin was drawn.
            let entry = memory.places.get(&self.key).copied().or_else(|| {
                self.origin.as_ref().and_then(|origin| memory.places.get(origin)).map(|(drawn, seen, _)| (*drawn, *seen, None))
            });
            let playing = entry.and_then(|(_, _, play)| play).filter(|(from, at)| flip_offset(*from, now.duration_since(*at)) != 0.0);
            let mut play = playing;
            if let Some((drawn, seen, _)) = entry
                && moves
                && seen + 1 == frame
                && (drawn - place).abs() > 0.5
            {
                // From where it shows now (mid-move, too), so a second change never jumps.
                play = Some((drawn - place, now));
            }
            let offset = play.map(|(from, at)| flip_offset(from, now.duration_since(at))).unwrap_or(0.0);
            memory.places.insert(self.key.clone(), (place + offset, frame, play.filter(|_| offset != 0.0)));
            offset
        });
        if offset != 0.0 {
            window.request_animation_frame();
        }
        window.with_element_offset(point(px(0.0), px(offset)), |window| child.prepaint(window, cx));
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, child: &mut AnyElement, _: &mut (), window: &mut Window, cx: &mut App) {
        child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list of rows to press, each telling which was pressed.
    struct Rows {
        keys: Vec<&'static str>,
        pressed: Vec<&'static str>,
    }

    impl gpui::Render for Rows {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            use gpui::InteractiveElement;
            use gpui::StatefulInteractiveElement;
            let rows = self
                .keys
                .iter()
                .map(|key| {
                    let key = *key;
                    let row = div()
                        .id(key)
                        .debug_selector(move || format!("row-{key}"))
                        .h(px(40.0))
                        .w(px(200.0))
                        .on_click(cx.listener(move |this, _, _, _| this.pressed.push(key)))
                        .into_any_element();
                    (key.to_string(), row)
                })
                .collect();
            div().size_full().child(motion_list("test-press", rows, cx))
        }
    }

    #[gpui::test]
    fn a_press_held_while_a_new_row_settles_still_lands(cx: &mut gpui::TestAppContext) {
        let (rows, cx) = cx.add_window_view(|_, _| Rows { keys: vec!["a"], pressed: Vec::new() });
        cx.run_until_parked();
        rows.update(cx, |rows, cx| {
            rows.keys.push("b");
            cx.notify();
        });
        cx.run_until_parked();
        let row = cx.debug_bounds("row-b").expect("the new row, coming in");
        cx.simulate_mouse_down(row.center(), gpui::MouseButton::Left, gpui::Modifiers::default());
        // Past its entrance.
        std::thread::sleep(paced(motion::ENTER) * 2);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let row = cx.debug_bounds("row-b").expect("the row, settled");
        cx.simulate_mouse_up(row.center(), gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(rows.read_with(cx, |rows, _| rows.pressed.clone()), ["b"]);
    }

    #[test]
    fn a_move_eases_from_its_old_place_to_none() {
        assert_eq!(flip_offset(-40.0, Duration::ZERO), -40.0);
        assert_eq!(flip_offset(-40.0, motion::ENTER), 0.0);
        let mid = flip_offset(-40.0, motion::ENTER / 2);
        // Ease-out: most of the way there by half time, never past it.
        assert!(mid > -10.0 && mid < 0.0, "{mid}");
    }
}
