//! Small motions that follow a value as it changes between frames: a status icon crossfading,
//! a count ticking, a badge popping in. Each is keyed by name; the first frame a key is seen
//! draws still (loading a page never animates), and only a real change of the value plays.
//!
//! The motions run on `motion::SPRING`, which keeps its velocity when a change interrupts one
//! still playing, so a quick second change retargets instead of jumping. Under Reduce Motion the
//! fades stay and anything that moves holds its place.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;

use gpui::prelude::FluentBuilder;
use gpui::{AnimationExt, AnyElement, App, IntoElement, ParentElement, SpringAnimation, Styled, div, px};

use crate::ui::motion;

/// How many times slower motions play: 1, or `LOOMFOX_SLOW_MOTION` in screenshot builds, so
/// the checks can take frames of a motion as short as an exit.
pub(crate) fn pace() -> f32 {
    static PACE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *PACE.get_or_init(|| {
        if !cfg!(feature = "screenshot") {
            return 1.0;
        }
        std::env::var("LOOMFOX_SLOW_MOTION").ok().and_then(|value| value.parse::<f32>().ok()).filter(|pace| *pace >= 1.0).unwrap_or(1.0)
    })
}

/// `duration` at [`pace`].
pub(crate) fn paced(duration: std::time::Duration) -> std::time::Duration {
    duration.mul_f32(pace())
}

/// `motion::SPRING` at [`pace`]: as critically damped, settling that many times slower.
pub(crate) fn spring() -> gpui::SpringConfig {
    let pace = pace();
    if pace == 1.0 { motion::SPRING } else { gpui::SpringConfig::new(900.0 / (pace * pace), 60.0 / pace, 1.0) }
}

/// What [`watch`] knows of a value: the one before it, and how many times it changed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change<T> {
    pub previous: Option<T>,
    pub generation: u32,
}

impl<T> Change<T> {
    /// Changed at least once since it was first drawn.
    pub fn changed(&self) -> bool {
        self.generation > 0
    }
}

struct Entry<T> {
    value: T,
    change: Change<T>,
    at: std::time::Instant,
}

thread_local! {
    static WATCHED: RefCell<HashMap<String, Box<dyn Any>>> = RefCell::default();
}

/// Notes `value` under `key` and says how it has changed. A key seen first is unchanged.
pub(crate) fn watch<T: Clone + PartialEq + 'static>(key: &str, value: &T) -> Change<T> {
    WATCHED.with(|watched| {
        let mut watched = watched.borrow_mut();
        let entry = watched.get_mut(key).and_then(|entry| entry.downcast_mut::<Entry<T>>());
        match entry {
            Some(entry) => {
                if entry.value != *value {
                    let old = std::mem::replace(&mut entry.value, value.clone());
                    entry.change = Change { previous: Some(old), generation: entry.change.generation + 1 };
                    entry.at = std::time::Instant::now();
                }
                entry.change.clone()
            },
            None => {
                let change = Change { previous: None, generation: 0 };
                watched.insert(key.to_string(), Box::new(Entry { value: value.clone(), change: change.clone(), at: std::time::Instant::now() }));
                change
            },
        }
    })
}

/// Whether `key`'s value (of type `T`) changed within `within`: for a motion that plays once
/// per change and must not replay when its element is drawn again later (a page reopened).
pub(crate) fn recent<T: 'static>(key: &str, within: std::time::Duration) -> bool {
    WATCHED.with(|watched| {
        watched
            .borrow()
            .get(key)
            .and_then(|entry| entry.downcast_ref::<Entry<T>>())
            .is_some_and(|entry| entry.change.generation > 0 && entry.at.elapsed() < within)
    })
}

/// Scopes seen, and when each item came (None: there when its scope was first seen).
type Arrivals = (std::collections::HashSet<String>, HashMap<String, Option<std::time::Instant>>);

thread_local! {
    /// Scopes seen (a channel's posts), and for each item that came after its scope was first
    /// seen, when it came.
    static ARRIVALS: RefCell<Arrivals> = RefCell::default();
}

/// Notes the items (`ids`) a scope shows: those already there the first time the scope is seen
/// are not arrivals; any that show up later are, from the moment they do.
pub(crate) fn note_items<'a>(scope: &str, ids: impl IntoIterator<Item = &'a str>) {
    ARRIVALS.with(|arrivals| {
        let (scopes, came) = &mut *arrivals.borrow_mut();
        let first = scopes.insert(scope.to_string());
        for id in ids {
            let key = format!("{scope}\u{1f}{id}");
            // Seen with its scope: there from the start, so it never arrived.
            came.entry(key).or_insert_with(|| (!first).then(std::time::Instant::now));
        }
    })
}

/// How long ago `id` came into `scope` (see [`note_items`]), if it came within `within`.
pub(crate) fn arrived(scope: &str, id: &str, within: std::time::Duration) -> Option<std::time::Duration> {
    ARRIVALS.with(|arrivals| {
        let (_, came) = &*arrivals.borrow();
        came.get(&format!("{scope}\u{1f}{id}")).copied().flatten().map(|at| at.elapsed()).filter(|ago| *ago < within)
    })
}

/// How long a confirmation ("Copied", "Saved …") stays before it goes: the lead's spec.
pub(crate) const HOLD: std::time::Duration = std::time::Duration::from_millis(1200);

thread_local! {
    /// When each action was last done, and whether a redraw is set for when its confirmation ends.
    static MARKS: RefCell<HashMap<String, (std::time::Instant, bool)>> = RefCell::default();
}

/// Notes that the action `key` was just done (a copy, a save), for [`confirm_label`] and
/// [`confirmation`].
pub(crate) fn mark(key: &str) {
    MARKS.with(|marks| marks.borrow_mut().insert(key.to_string(), (std::time::Instant::now(), false)));
}

/// How long ago `key` was [`mark`]ed, while that is under `within`; and if it is, a redraw is
/// set (once per mark) for when `within` runs out, so what showed it goes on its own.
fn since<V: 'static>(key: &str, within: std::time::Duration, cx: &mut gpui::Context<V>) -> Option<std::time::Duration> {
    let (ago, schedule) = MARKS.with(|marks| {
        let mut marks = marks.borrow_mut();
        let (at, scheduled) = marks.get_mut(key)?;
        let ago = at.elapsed();
        if ago >= within {
            return None;
        }
        let schedule = !*scheduled;
        *scheduled = true;
        Some((ago, schedule))
    })?;
    if schedule {
        let wait = within - ago;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }
    Some(ago)
}

/// A button's label: `done` for [`HOLD`] after `key` was [`mark`]ed, then `normal` again.
pub(crate) fn confirm_label<V: 'static>(key: &str, normal: &'static str, done: &'static str, cx: &mut gpui::Context<V>) -> &'static str {
    if since(key, paced(HOLD), cx).is_some() { done } else { normal }
}

/// A confirmation shown after `key` was [`mark`]ed: it fades in, holds for [`HOLD`], fades out,
/// and is gone. Under Reduce Motion its fades are the short reduced ones.
pub(crate) fn confirmation<V: 'static>(key: &str, element: impl IntoElement, cx: &mut gpui::Context<V>) -> Option<AnyElement> {
    let (fade_in, fade_out) =
        if motion::reduced(cx) { (motion::REDUCED, motion::REDUCED) } else { (motion::ENTER, motion::EXIT) };
    let (fade_in, hold, fade_out) = (paced(fade_in), paced(HOLD), paced(fade_out));
    let total = fade_in + hold + fade_out;
    let ago = since(key, total, cx)?;
    let generation = MARKS.with(|marks| marks.borrow().get(key).map(|(at, _)| *at))?;
    Some(
        div()
            .child(element)
            .with_animation(
                gpui::ElementId::Name(format!("confirm-{key}-{generation:?}").into()),
                gpui::Animation::new(total - ago),
                move |this, t| {
                    let at = ago + (total - ago).mul_f32(t);
                    this.opacity(confirm_opacity(at, fade_in, hold, fade_out))
                },
            )
            .into_any_element(),
    )
}

/// `element`, fading in if `key` was [`mark`]ed just now: a result that stays (it has an action
/// beside it) comes in like a confirmation but doesn't go.
pub(crate) fn fade_in_after<V: 'static>(key: &str, element: impl IntoElement, cx: &mut gpui::Context<V>) -> AnyElement {
    let length = paced(if motion::reduced(cx) { motion::REDUCED } else { motion::ENTER });
    let Some(ago) = since(key, length, cx) else { return element.into_any_element() };
    // Drawn from when it was marked, each frame asked for while it plays. No element id: what
    // it wraps stays the same element when the fade ends, so a press held across that moment
    // on the action beside it lands.
    div()
        .opacity(motion::ease_out(ago.as_secs_f32() / length.as_secs_f32()))
        .child(element)
        .child(gpui::canvas(|_, window, _| window.request_animation_frame(), |_, _, _, _| {}).absolute().size_0())
        .into_any_element()
}

/// A budget bar's fill (`share` of the track, 0..1, in `color`): a new value springs to its
/// place, and crossing 90% tints the fill amber once. Drawn first it stands still.
pub(crate) fn meter_fill(key: &str, share: f32, radius: f32, color: gpui::Hsla, cx: &App) -> AnyElement {
    let over = share >= 0.9;
    let crossed = watch(&format!("meter-90-{key}"), &over);
    let flash = over
        && crossed.changed()
        && !motion::reduced(cx)
        && recent::<bool>(&format!("meter-90-{key}"), paced(motion::ENTER * 2));
    let playback = if motion::reduced(cx) { gpui::SpringPlayback::Completed } else { gpui::SpringPlayback::default() };
    let fill = div()
        .h_full()
        .rounded(px(radius))
        .bg(color)
        .relative()
        .overflow_hidden()
        .when(flash, |this| {
            this.child(
                div().absolute().inset_0().bg(crate::tokens::brand::working()).with_animation(
                    gpui::ElementId::Name(format!("meter-tint-{key}-{}", crossed.generation).into()),
                    gpui::Animation::new(paced(motion::ENTER * 2)),
                    |this, t| this.opacity(1.0 - motion::ease_out(t)),
                ),
            )
        });
    div()
        .h_full()
        .w_full()
        .child(fill.with_spring(
            gpui::ElementId::Name(format!("meter-{key}").into()),
            SpringAnimation::new(spring()).to(share.clamp(0.0, 1.0)).playback(playback),
            |this, share| this.w(gpui::relative(share.clamp(0.0, 1.0))),
        ))
        .into_any_element()
}

/// A confirmation's opacity `at` into its showing: up over `fade_in`, 1 through `hold`, down
/// over `fade_out`.
fn confirm_opacity(at: std::time::Duration, fade_in: std::time::Duration, hold: std::time::Duration, fade_out: std::time::Duration) -> f32 {
    if at < fade_in {
        motion::ease_out(at.as_secs_f32() / fade_in.as_secs_f32())
    } else if at < fade_in + hold {
        1.0
    } else {
        1.0 - ((at - fade_in - hold).as_secs_f32() / fade_out.as_secs_f32()).min(1.0)
    }
}

/// What [`swapped`] keeps of a value: it now, the one before and when it changed, and the
/// render it was last drawn in.
struct Swap<T> {
    value: T,
    previous: Option<(T, std::time::Instant)>,
    drawn: u64,
}

thread_local! {
    static SWAPS: RefCell<HashMap<String, Box<dyn Any>>> = RefCell::default();
}

/// Notes `value` under `key` and, while it changed less than `within` ago, gives the one before
/// and how long ago. Only a change between two renders in a row counts: a key seen first, or
/// drawn again after renders without it (its page shown again), takes its value still.
pub(crate) fn swapped<T: Clone + PartialEq + 'static>(key: &str, value: &T, within: std::time::Duration) -> Option<(T, std::time::Duration)> {
    let render = crate::shell::atoms::arrive::render();
    SWAPS.with(|swaps| {
        let mut swaps = swaps.borrow_mut();
        let entry = swaps.get_mut(key).and_then(|entry| entry.downcast_mut::<Swap<T>>());
        let Some(entry) = entry else {
            swaps.insert(key.to_string(), Box::new(Swap { value: value.clone(), previous: None, drawn: render }));
            return None;
        };
        let seen = entry.drawn == render || entry.drawn + 1 == render;
        entry.drawn = render;
        if entry.value != *value {
            let old = std::mem::replace(&mut entry.value, value.clone());
            entry.previous = seen.then(|| (old, std::time::Instant::now()));
        } else {
            // Equal as far as the change goes; the rest of it (what it says) kept up to date.
            entry.value = value.clone();
            if !seen {
                entry.previous = None;
            }
        }
        entry.previous.as_ref().map(|(old, at)| (old.clone(), at.elapsed())).filter(|(_, ago)| *ago < within)
    })
}

/// A count that rolls, as a board's column headers do: when it changes the old number goes up
/// 6px and fades over 150ms while the new one comes up from 6px below over 200ms, from 120ms in.
/// Under Reduce Motion both only fade. Drawn first, or shown again, it stands still.
pub(crate) fn roll(key: &str, n: usize, cx: &App) -> AnyElement {
    use std::time::Duration;
    const BY: f32 = 6.0;
    let (out, in_at, in_for) = (paced(Duration::from_millis(150)), paced(Duration::from_millis(120)), paced(Duration::from_millis(200)));
    let Some((old, ago)) = swapped(&format!("roll-{key}"), &n, in_at + in_for) else {
        return div().child(n.to_string()).into_any_element();
    };
    let reduced = motion::reduced(cx);
    let quad_out = |t: f32| 1.0 - (1.0 - t) * (1.0 - t);
    let gone = quad_out((ago.as_secs_f32() / out.as_secs_f32()).min(1.0));
    let come = quad_out((ago.saturating_sub(in_at).as_secs_f32() / in_for.as_secs_f32()).min(1.0));
    let by = if reduced { 0.0 } else { BY };
    div()
        .relative()
        .child(div().relative().top(px(by * (1.0 - come))).opacity(come).child(n.to_string()))
        .child(div().absolute().top(px(-by * gone)).left_0().opacity(1.0 - gone).child(old.to_string()))
        .child(gpui::canvas(|_, window, _| window.request_animation_frame(), |_, _, _, _| {}).absolute().size_0())
        .into_any_element()
}

/// How far a spring toward `generation` still has to go, 1 → 0, as an animator sees it.
fn left(generation: u32, value: f32) -> f32 {
    (generation as f32 - value).clamp(0.0, 1.0)
}

/// A count that ticks: when it changes, the new digits come in from 4px below (above, when it
/// falls) with a fade. Still under Reduce Motion, apart from the fade.
pub(crate) fn tick(key: &str, n: usize, cx: &App) -> AnyElement {
    const RISE: f32 = 4.0;
    let change = watch(&format!("tick-{key}"), &n);
    let up = change.previous.is_none_or(|old| n >= old);
    let distance = if motion::reduced(cx) { 0.0 } else if up { RISE } else { -RISE };
    let generation = change.generation;
    div()
        .relative()
        .child(n.to_string())
        .with_spring(format!("tick-{key}"), SpringAnimation::new(spring()).to(generation as f32), move |this, value| {
            let left = left(generation, value);
            this.top(px(distance * left)).opacity(1.0 - left)
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_seen_first_is_unchanged_and_each_change_counts_once() {
        let first = watch("test-status", &"idle");
        assert_eq!(first, Change { previous: None, generation: 0 });
        assert!(!first.changed());
        // Drawn again unchanged: still nothing to play.
        assert_eq!(watch("test-status", &"idle").generation, 0);
        let working = watch("test-status", &"working");
        assert_eq!(working, Change { previous: Some("idle"), generation: 1 });
        // The next frames keep the change (so its motion plays out), not a new one.
        assert_eq!(watch("test-status", &"working"), working);
        assert_eq!(watch("test-status", &"ready"), Change { previous: Some("working"), generation: 2 });
        // Keys don't share.
        assert_eq!(watch("test-other", &"ready").generation, 0);
    }

    /// Only a change between two renders in a row plays; a value drawn again after renders
    /// without it (its page shown again) takes the new value still.
    #[test]
    fn a_swap_plays_only_between_renders_in_a_row() {
        use crate::shell::atoms::arrive::next_render;
        let long = std::time::Duration::from_secs(60);
        next_render();
        assert_eq!(swapped("test-swap", &3usize, long), None, "seen first");
        next_render();
        assert_eq!(swapped("test-swap", &2usize, long).map(|(old, _)| old), Some(3));
        // Still playing on the next render.
        next_render();
        assert_eq!(swapped("test-swap", &2usize, long).map(|(old, _)| old), Some(3));
        // Away for a render, then changed: still.
        next_render();
        next_render();
        assert_eq!(swapped("test-swap", &5usize, long), None);
        next_render();
        assert_eq!(swapped("test-swap", &5usize, std::time::Duration::ZERO), None, "nothing left to play");
    }

    #[test]
    fn only_items_that_come_after_their_scope_is_seen_arrive() {
        note_items("ch-a", ["p1", "p2"]);
        assert!(arrived("ch-a", "p1", std::time::Duration::from_secs(1)).is_none());
        note_items("ch-a", ["p1", "p2", "p3"]);
        assert!(arrived("ch-a", "p3", std::time::Duration::from_secs(1)).is_some());
        assert!(arrived("ch-a", "p2", std::time::Duration::from_secs(1)).is_none());
        // Past its window it no longer counts.
        assert!(arrived("ch-a", "p3", std::time::Duration::ZERO).is_none());
    }

    #[test]
    fn a_confirmation_fades_in_holds_and_fades_out() {
        let ms = std::time::Duration::from_millis;
        let o = |at| confirm_opacity(ms(at), ms(220), ms(1200), ms(154));
        assert_eq!(o(0), 0.0);
        assert!(o(110) > 0.5 && o(110) < 1.0);
        assert_eq!(o(220), 1.0);
        assert_eq!(o(1400), 1.0);
        assert!(o(1497) > 0.0 && o(1497) < 1.0);
        assert_eq!(o(1574), 0.0);
    }

    #[test]
    fn a_change_plays_from_all_left_to_none() {
        assert_eq!(left(1, 0.0), 1.0);
        assert_eq!(left(1, 1.0), 0.0);
        assert!((left(2, 1.5) - 0.5).abs() < 1e-6);
        // Never past its ends, however the spring moves.
        assert_eq!(left(1, 1.2), 0.0);
        assert_eq!(left(3, 0.0), 1.0);
    }
}
