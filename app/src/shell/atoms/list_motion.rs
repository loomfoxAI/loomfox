//! Lists whose rows come, go and move with motion: a row that arrives comes in 8px down with a
//! fade, a row that leaves closes its space up, and a row that moves (to another group, say)
//! slides from where it was (FLIP: drawn at its new place, offset back to its old one, then let
//! go). Only a change of the list's rows plays: a page that opens, scrolls or reflows draws
//! still, and a list seen for the first time never animates.
//!
//! Under Reduce Motion, rows that arrive only fade, and leaving and moving are instant.
//!
//! A board ([`board_scope`] around lists drawn with [`motion_board_list`]) lets a row move from
//! one list to another: it lifts, slides across to its new place over [`CROSS`] and settles,
//! drawn above the other lists while it goes. Only a row that changes list (or is let go of, see
//! [`board_launch`]) moves across: the board opening, scrolling, resizing or reflowing draws still.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{
    AnimationExt, AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    ParentElement, Pixels, Point, Size, Styled, Window, canvas, div, point, px,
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

/// How long a row takes to cross a board: the reference's 0.55s on power2.inOut.
pub(crate) const CROSS: Duration = Duration::from_millis(550);
/// How long a row takes to lift before it goes.
const LIFT_IN: Duration = Duration::from_millis(150);
/// How long it takes to settle, from [`SETTLE_EARLY`] before it lands.
const SETTLE: Duration = Duration::from_millis(200);
const SETTLE_EARLY: Duration = Duration::from_millis(100);
/// How long something waiting to be measured (a row come in from another list, a row let go of)
/// may wait before it no longer moves: a row drawn much later draws still.
const STALE: Duration = Duration::from_millis(1500);

/// A row crossing a board: from how far off (x, y), since when, and whether it started lifted
/// (let go of mid-drag, it is already up).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cross {
    from: (f32, f32),
    at: Instant,
    lifted: bool,
}

#[derive(Default)]
struct BoardMemory {
    /// The render ([`crate::shell::atoms::arrive::render`]) it was last drawn in.
    drawn: u64,
    /// Which list each row was in at the last render, and in this one so far.
    was: HashMap<String, String>,
    now: HashMap<String, String>,
    /// Its lists, so a board shown again forgets them too.
    lists: HashSet<String>,
    /// Rows that came in from another list, waiting to be measured where they are now.
    pending: HashMap<String, Instant>,
    /// Rows let go of at a point (window coordinates, their top left), waiting to be measured.
    launches: HashMap<String, (Point<Pixels>, Instant)>,
    crossing: HashMap<String, Cross>,
    /// Each row's place under the board's top left as drawn, and the frame it was drawn in.
    places: HashMap<String, (f32, f32, u64)>,
    sizes: HashMap<String, Size<Pixels>>,
    /// Counts the board's layouts.
    frame: u64,
}

thread_local! {
    static LISTS: RefCell<HashMap<String, ListMemory>> = RefCell::default();
    /// The list being laid out, and where its top is.
    static SCOPE: RefCell<Option<(String, Pixels, u64, bool)>> = const { RefCell::new(None) };
    static BOARDS: RefCell<HashMap<String, BoardMemory>> = RefCell::default();
    /// The board being laid out, where its top left is, and its frame.
    static BOARD: RefCell<Option<(String, Point<Pixels>, u64)>> = const { RefCell::new(None) };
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
    motion_column(list, None, rows, gap, false, cx)
}

/// [`motion_list_gap`] for a column held by its bottom edge (toasts in a corner): a row that
/// comes in on top leaves the rows under it where they are, since their places are measured
/// from the bottom.
pub(crate) fn motion_stack(list: &str, rows: Vec<(String, AnyElement)>, gap: f32, cx: &App) -> AnyElement {
    motion_column(list, None, rows.into_iter().map(|(key, row)| (key, None, row)).collect(), gap, true, cx)
}

/// [`motion_list_gap`] as one of `board`'s lists (see [`board_scope`]): a row that was in
/// another of its lists at the last draw crosses over from there instead of coming in. Keys are
/// unique across the board. Under Reduce Motion it only fades in, where it is.
pub(crate) fn motion_board_list(board: &str, list: &str, rows: Vec<(String, AnyElement)>, gap: f32, cx: &App) -> AnyElement {
    board_begin(board);
    BOARDS.with(|boards| {
        boards.borrow_mut().entry(board.to_string()).or_default().lists.insert(list.to_string());
    });
    motion_column(list, Some(board), rows.into_iter().map(|(key, row)| (key, None, row)).collect(), gap, false, cx)
}

/// `child`, the lists of `board` (drawn with [`motion_board_list`]) laid out in it: a row that
/// moves from one to another is measured from its top left, so scrolling the board moves
/// nothing. Put it inside what scrolls.
pub(crate) fn board_scope(board: &str, child: impl IntoElement) -> AnyElement {
    BoardScope { board: board.to_string(), child: Some(child.into_any_element()) }.into_any_element()
}

/// A row of `board` let go of with its top left at `from` (window coordinates): wherever it is
/// drawn next (its new list, or back in its old one), it slides there from `from`, lifted, and
/// settles. Nothing under Reduce Motion.
pub(crate) fn board_launch(board: &str, key: &str, from: Point<Pixels>, reduced: bool) {
    if reduced {
        return;
    }
    BOARDS.with(|boards| {
        boards.borrow_mut().entry(board.to_string()).or_default().launches.insert(key.to_string(), (from, Instant::now()));
    });
}

/// How far `key` is lifted (0 → 1) while it crosses `board`: up over [`LIFT_IN`], then down
/// again as it lands. The row's look follows it (a wider frame, a shadow); 0 when still.
pub(crate) fn board_lift(board: &str, key: &str) -> f32 {
    BOARDS.with(|boards| {
        let boards = boards.borrow();
        let Some(memory) = boards.get(board) else { return 0.0 };
        match memory.crossing.get(key) {
            Some(cross) => lift_at(cross.at.elapsed(), cross.lifted),
            None => memory.pending.get(key).map_or(0.0, |at| lift_at(at.elapsed(), false)),
        }
    })
}

/// `key`'s size as last drawn on `board`.
pub(crate) fn board_size(board: &str, key: &str) -> Option<Size<Pixels>> {
    BOARDS.with(|boards| boards.borrow().get(board).and_then(|memory| memory.sizes.get(key).copied()))
}

/// Starts `board`'s render: what its rows were in at the last one becomes what they were in. A
/// board not drawn in the render before was just opened (or shown again): it forgets its rows
/// and its lists' too, so nothing that changed while it was away plays.
fn board_begin(board: &str) {
    let render = crate::shell::atoms::arrive::render();
    let forget = BOARDS.with(|boards| {
        let mut boards = boards.borrow_mut();
        let memory = boards.entry(board.to_string()).or_default();
        if memory.drawn == render {
            return Vec::new();
        }
        let fresh = memory.drawn + 1 != render;
        memory.drawn = render;
        memory.was = std::mem::take(&mut memory.now);
        memory.pending.retain(|_, at| at.elapsed() < paced(STALE));
        memory.launches.retain(|_, (_, at)| at.elapsed() < paced(STALE));
        if !fresh {
            return Vec::new();
        }
        let lists = memory.lists.drain().collect();
        *memory = BoardMemory { drawn: render, ..BoardMemory::default() };
        lists
    });
    if !forget.is_empty() {
        LISTS.with(|lists| {
            let mut lists = lists.borrow_mut();
            for list in forget {
                lists.remove(&list);
            }
        });
    }
}

/// How lifted a crossing row is `elapsed` in: up over [`LIFT_IN`] (power1.out), unless it
/// started up, then down over [`SETTLE`] from [`SETTLE_EARLY`] before it lands.
fn lift_at(elapsed: Duration, lifted: bool) -> f32 {
    let quad_out = |t: f32| 1.0 - (1.0 - t) * (1.0 - t);
    let up = if lifted { 1.0 } else { quad_out((elapsed.as_secs_f32() / paced(LIFT_IN).as_secs_f32()).min(1.0)) };
    let settle = paced(CROSS).saturating_sub(paced(SETTLE_EARLY));
    let down = match elapsed.checked_sub(settle) {
        Some(into) => 1.0 - quad_out((into.as_secs_f32() / paced(SETTLE).as_secs_f32()).min(1.0)),
        None => 1.0,
    };
    up.min(down).max(0.0)
}

/// How long a crossing plays, its settle included.
fn cross_life() -> Duration {
    paced(CROSS).saturating_sub(paced(SETTLE_EARLY)) + paced(SETTLE)
}

/// Where a crossing row is drawn, `elapsed` into its move from `from` off: power2.inOut (a
/// cubic in-out) to none over [`CROSS`].
fn cross_offset(from: (f32, f32), elapsed: Duration) -> (f32, f32) {
    let t = (elapsed.as_secs_f32() / paced(CROSS).as_secs_f32()).min(1.0);
    let eased = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
    (from.0 * (1.0 - eased), from.1 * (1.0 - eased))
}

fn motion_column(list: &str, board: Option<&str>, rows: Vec<(String, Option<String>, AnyElement)>, gap: f32, bottom: bool, cx: &App) -> AnyElement {
    let reduced = motion::reduced(cx);
    let origins: HashMap<String, String> =
        rows.iter().filter_map(|(key, origin, _)| origin.clone().map(|origin| (key.clone(), origin))).collect();
    let rows: Vec<(String, AnyElement)> = rows.into_iter().map(|(key, _, row)| (key, row)).collect();
    let now = Instant::now();
    let keys: Vec<String> = rows.iter().map(|(key, _)| key.clone()).collect();
    // Rows that were in another of the board's lists at its last draw: they cross over.
    let crossed: HashSet<String> = match board {
        Some(board) => BOARDS.with(|boards| {
            let mut boards = boards.borrow_mut();
            let memory = boards.entry(board.to_string()).or_default();
            let mut crossed = HashSet::new();
            for key in &keys {
                if memory.was.get(key).is_some_and(|was| was != list) && !reduced {
                    memory.pending.insert(key.clone(), now);
                    crossed.insert(key.clone());
                }
                memory.now.insert(key.clone(), list.to_string());
            }
            crossed
        }),
        None => HashSet::new(),
    };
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
                if crossed.contains(key.as_str()) {
                    continue;
                }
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
        out.push(Flip { list: list.to_string(), board: board.map(str::to_string), key, origin, child: Some(row) }.into_any_element());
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
    /// The board it is on, if any: it may cross from another of its lists.
    board: Option<String>,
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

/// The board's lists: tells their rows where its top left is, so a row crossing between them
/// is measured from it.
struct BoardScope {
    board: String,
    child: Option<AnyElement>,
}

impl Element for BoardScope {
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
        let frame = BOARDS.with(|boards| {
            let mut boards = boards.borrow_mut();
            let memory = boards.entry(self.board.clone()).or_default();
            memory.frame += 1;
            memory.frame
        });
        let outer = BOARD.with(|board| board.replace(Some((self.board.clone(), bounds.origin, frame))));
        child.prepaint(window, cx);
        BOARD.with(|board| *board.borrow_mut() = outer);
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, child: &mut AnyElement, _: &mut (), window: &mut Window, cx: &mut App) {
        child.paint(window, cx);
    }
}

impl Flip {
    /// On a board: starts the row crossing over if it came from another list (or was let go
    /// of), and says how far off its place it is drawn while it crosses. None when it doesn't.
    fn cross(&self, bounds: &Bounds<Pixels>) -> Option<(f32, f32)> {
        let board = self.board.as_ref()?;
        let (_, origin, frame) = BOARD.with(|scope| scope.borrow().clone()).filter(|(name, ..)| name == board)?;
        let place = (f32::from(bounds.origin.x - origin.x), f32::from(bounds.origin.y - origin.y));
        BOARDS.with(|boards| {
            let mut boards = boards.borrow_mut();
            let memory = boards.entry(board.clone()).or_default();
            let now = Instant::now();
            if let Some((from, _)) = memory.launches.remove(&self.key) {
                memory.pending.remove(&self.key);
                let from = (f32::from(from.x - bounds.origin.x), f32::from(from.y - bounds.origin.y));
                memory.crossing.insert(self.key.clone(), Cross { from, at: now, lifted: true });
            } else if memory.pending.remove(&self.key).is_some()
                && let Some((x, y, seen)) = memory.places.get(&self.key).copied()
                && seen + 1 == frame
                && ((x - place.0).abs() > 0.5 || (y - place.1).abs() > 0.5)
            {
                // From where it shows now (mid-crossing, too), so a second change never jumps.
                memory.crossing.insert(self.key.clone(), Cross { from: (x - place.0, y - place.1), at: now, lifted: false });
            }
            let cross = memory.crossing.get(&self.key).copied().filter(|cross| cross.at.elapsed() < cross_life());
            let offset = cross.map_or((0.0, 0.0), |cross| cross_offset(cross.from, cross.at.elapsed()));
            if cross.is_none() {
                memory.crossing.remove(&self.key);
            }
            memory.places.insert(self.key.clone(), (place.0 + offset.0, place.1 + offset.1, frame));
            memory.sizes.insert(self.key.clone(), bounds.size);
            cross.map(|_| offset)
        })
    }
}

impl Element for Flip {
    type RequestLayoutState = AnyElement;
    /// Drawn later, above the rest (it is crossing a board).
    type PrepaintState = bool;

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

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, child: &mut AnyElement, window: &mut Window, cx: &mut App) -> bool {
        let scope = SCOPE.with(|scope| scope.borrow().clone()).filter(|(list, ..)| *list == self.list);
        let Some((_, top, frame, moves)) = scope else {
            child.prepaint(window, cx);
            return false;
        };
        let now = Instant::now();
        let place = f32::from(bounds.origin.y - top);
        if let Some((x, y)) = self.cross(&bounds) {
            // Its list remembers it where it is, so a later move inside it starts from there.
            LISTS.with(|lists| {
                if let Some(memory) = lists.borrow_mut().get_mut(&self.list) {
                    memory.places.insert(self.key.clone(), (place, frame, None));
                }
            });
            window.request_animation_frame();
            // Above the other lists while it crosses them, still clipped to what scrolls.
            let child = std::mem::replace(child, div().into_any_element());
            let at = window.element_offset() + point(px(x), px(y));
            window.defer_draw(child, at, 0, Some(window.content_mask()));
            return true;
        }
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
        false
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, child: &mut AnyElement, deferred: &mut bool, window: &mut Window, cx: &mut App) {
        if !*deferred {
            child.paint(window, cx);
        }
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

    /// Two lists side by side on a board, 200px wide each, with rows to move between them.
    struct Board {
        left: Vec<&'static str>,
        right: Vec<&'static str>,
        /// Whether the board is drawn at all (its page open).
        shown: bool,
        width: f32,
    }

    impl gpui::Render for Board {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            use gpui::InteractiveElement;
            crate::shell::atoms::arrive::next_render();
            if !self.shown {
                return div().size_full();
            }
            let rows = |keys: &[&'static str]| -> Vec<(String, AnyElement)> {
                keys.iter()
                    .map(|key| {
                        let key = *key;
                        (key.to_string(), div().debug_selector(move || format!("card-{key}")).h(px(40.0)).w_full().into_any_element())
                    })
                    .collect()
            };
            let column = |list: &str, keys: &[&'static str]| div().w(px(self.width)).flex_none().child(motion_board_list("test-board", list, rows(keys), 8.0, cx));
            div().size_full().child(board_scope("test-board", div().flex().gap(px(20.0)).child(column("test-board-a", &self.left)).child(column("test-board-b", &self.right))))
        }
    }

    fn x_of(cx: &mut gpui::VisualTestContext, key: &str) -> f32 {
        let name: &'static str = Box::leak(format!("card-{key}").into_boxed_str());
        f32::from(cx.debug_bounds(name).expect("drawn").origin.x)
    }

    /// Opens the board, then moves `x` from the left list to the right one (after `between`).
    fn moved(cx: &mut gpui::TestAppContext, reduced: bool, between: impl FnOnce(&mut Board)) -> (gpui::Entity<Board>, &mut gpui::VisualTestContext) {
        cx.update(|cx| cx.set_reduce_motion(reduced));
        let (board, cx) = cx.add_window_view(|_, _| Board { left: vec!["x", "y"], right: vec!["z"], shown: true, width: 200.0 });
        cx.run_until_parked();
        board.update(cx, |board, cx| {
            between(board);
            board.left.retain(|key| *key != "x");
            board.right.insert(0, "x");
            cx.notify();
        });
        cx.run_until_parked();
        (board, cx)
    }

    /// A row that changes list crosses the board: drawn first where it was (above the lists),
    /// then at its new place once the crossing has played.
    #[gpui::test]
    fn a_row_that_changes_list_crosses_from_where_it_was(cx: &mut gpui::TestAppContext) {
        let (_, cx) = moved(cx, false, |_| {});
        let (start, right) = (x_of(cx, "x"), x_of(cx, "z"));
        assert!(start < right - 150.0, "it starts over the left list: {start} vs {right}");
        std::thread::sleep(cross_life() + Duration::from_millis(50));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(x_of(cx, "x"), x_of(cx, "z"), "then it is in its new list");
    }

    /// The board shown again after renders without it: what changed while away draws still.
    #[gpui::test]
    fn a_board_shown_again_draws_still(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(false));
        let (board, cx) = cx.add_window_view(|_, _| Board { left: vec!["x", "y"], right: vec!["z"], shown: true, width: 200.0 });
        cx.run_until_parked();
        board.update(cx, |board, cx| {
            board.shown = false;
            cx.notify();
        });
        cx.run_until_parked();
        board.update(cx, |board, cx| {
            board.shown = true;
            board.left.retain(|key| *key != "x");
            board.right.insert(0, "x");
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(x_of(cx, "x"), x_of(cx, "z"));
    }

    /// Lists that only get wider move nothing across: only a change of list does.
    #[gpui::test]
    fn a_wider_board_moves_nothing_across(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(false));
        let (board, cx) = cx.add_window_view(|_, _| Board { left: vec!["x", "y"], right: vec!["z"], shown: true, width: 200.0 });
        cx.run_until_parked();
        board.update(cx, |board, cx| {
            board.width = 260.0;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(x_of(cx, "z"), 260.0 + 20.0, "the right list's row is at its new place at once");
        assert_eq!(board_lift("test-board", "z"), 0.0);
    }

    /// Under Reduce Motion a row that changes list is at its new place at once (it only fades in).
    #[gpui::test]
    fn under_reduce_motion_a_change_of_list_is_instant(cx: &mut gpui::TestAppContext) {
        let (_, cx) = moved(cx, true, |_| {});
        assert_eq!(x_of(cx, "x"), x_of(cx, "z"));
        assert_eq!(board_lift("test-board", "x"), 0.0);
        cx.update(|_, cx| cx.set_reduce_motion(false));
    }

    #[test]
    fn a_crossing_lifts_slides_in_out_and_settles() {
        let ms = Duration::from_millis;
        assert_eq!(cross_offset((-300.0, 40.0), Duration::ZERO), (-300.0, 40.0));
        assert_eq!(cross_offset((-300.0, 40.0), CROSS), (0.0, 0.0));
        // In-out: a quarter in it has gone far less than a quarter of the way; half in, half.
        assert!(cross_offset((-300.0, 0.0), CROSS / 4).0 < -250.0);
        assert!((cross_offset((-300.0, 0.0), CROSS / 2).0 + 150.0).abs() < 0.01);
        assert_eq!(lift_at(Duration::ZERO, false), 0.0);
        assert_eq!(lift_at(ms(150), false), 1.0);
        assert_eq!(lift_at(Duration::ZERO, true), 1.0, "let go of mid-drag, it is already up");
        assert_eq!(lift_at(ms(400), false), 1.0);
        assert!(lift_at(ms(550), false) > 0.0 && lift_at(ms(550), false) < 1.0, "settling as it lands");
        assert_eq!(lift_at(ms(650), false), 0.0);
        assert_eq!(cross_life(), ms(650));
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
