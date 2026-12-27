//! Opt-in render counts, to find views that redraw when nothing changed. With
//! `LOOMFOX_RENDER_STATS=1`, each view's `render` is counted, and at the first render a second or
//! more after the last report the rates go to stderr (`loomfox: renders/s over 1.0s Shell=12.0
//! TerminalView=3.0`). A quiet window prints nothing. Off, [`count`] is one atomic load.
//!
//! The window draws from the Shell down on every frame, so `Shell` is also the frame count.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// 0: not read yet, 1: off, 2: on.
static STATE: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static COUNTS: RefCell<Tally> = RefCell::new(Tally { since: Instant::now(), counts: BTreeMap::new(), total: BTreeMap::new() });
}

struct Tally {
    since: Instant,
    /// This second's counts.
    counts: BTreeMap<&'static str, u64>,
    /// Every count since the start, for tests.
    total: BTreeMap<&'static str, u64>,
}

fn enabled() -> bool {
    match STATE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => {
            let on = std::env::var_os("LOOMFOX_RENDER_STATS").is_some_and(|value| !value.is_empty() && value != "0");
            STATE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        },
    }
}

/// One render of `view`. Call first thing in `Render::render`.
pub fn count(view: &'static str) {
    if !enabled() {
        return;
    }
    COUNTS.with(|counts| {
        let mut counts = counts.borrow_mut();
        *counts.counts.entry(view).or_default() += 1;
        *counts.total.entry(view).or_default() += 1;
        let elapsed = counts.since.elapsed();
        if elapsed >= Duration::from_secs(1) {
            // Over the time since the last report, which is longer than a second after a quiet spell.
            let secs = elapsed.as_secs_f64();
            let line: Vec<String> = counts.counts.iter().map(|(view, n)| format!("{view}={:.1}", *n as f64 / secs)).collect();
            eprintln!("loomfox: renders/s over {secs:.1}s {}", line.join(" "));
            counts.counts.clear();
            counts.since = Instant::now();
        }
    });
}

/// Counts from now on, whatever the environment says.
#[cfg(test)]
pub fn enable() {
    STATE.store(2, Ordering::Relaxed);
}

/// How many times `view` rendered on this thread since the start.
#[cfg(test)]
pub fn total(view: &str) -> u64 {
    COUNTS.with(|counts| counts.borrow().total.get(view).copied().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    #[test]
    fn counts_each_view_once_enabled() {
        super::enable();
        let before = super::total("Probe");
        super::count("Probe");
        super::count("Probe");
        assert_eq!(super::total("Probe"), before + 2);
        assert_eq!(super::total("Nobody"), 0);
    }
}
