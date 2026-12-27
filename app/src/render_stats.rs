//! `LOOMFOX_RENDER_STATS=1`: counts each view's renders and prints the counts of the last second
//! to stderr, once a second, so a view drawn again for nothing (an idle loop that notifies) shows
//! up. Off (the default) it costs one load of a cached flag per render.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static ON: OnceLock<bool> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);
static COUNTS: Mutex<BTreeMap<&'static str, u64>> = Mutex::new(BTreeMap::new());

fn on() -> bool {
    *ON.get_or_init(|| std::env::var_os("LOOMFOX_RENDER_STATS").is_some_and(|value| value != "0"))
}

/// Counts one render of the view called `view`.
pub fn hit(view: &'static str) {
    if !on() {
        return;
    }
    if let Ok(mut counts) = COUNTS.lock() {
        *counts.entry(view).or_default() += 1;
    }
    if !STARTED.swap(true, Ordering::Relaxed) {
        std::thread::spawn(report);
    }
}

fn report() {
    let start = Instant::now();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let counts = COUNTS.lock().map(|mut counts| std::mem::take(&mut *counts)).unwrap_or_default();
        let line: Vec<String> = counts.iter().map(|(view, n)| format!("{view}={n}")).collect();
        eprintln!("render-stats t={}s {}", start.elapsed().as_secs(), line.join(" "));
    }
}
