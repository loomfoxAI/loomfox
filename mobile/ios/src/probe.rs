//! Debug builds only: what the screen shows, for the Simulator screen tests (`ci/screens.py`), and
//! a way for them to tap and type.
//!
//! GPUI draws plain text without accessibility elements, and `simctl` can't tap. So each frame
//! notes which screen it is, the words the checks need and where its buttons, rows and cards
//! sit, and writes them as JSON to `Library/test-screen` in the app's data container whenever
//! they change. A test reads it straight from `xcrun simctl get_app_container <udid>
//! si.loomfox.mobile data`. The same contract as the Android app's probe.
//!
//! The test acts by writing `Library/test-command` there: one command a line, read and removed
//! within 50 ms. `tap x y` and `scroll x y dy` (points) and `type text` go through GPUI's own
//! touch, scroll and text input; `tap-when id` taps target `id` the moment a frame shows it;
//! `code text` hands the pairing screen a code, since the Simulator has no camera; `redraw`
//! only redraws.
//!
//! In release builds every function here does nothing and `target` adds no element.

use gpui::{AnyElement, App, SharedString, Window};

#[cfg(debug_assertions)]
mod on {
    use std::cell::RefCell;
    use std::path::PathBuf;

    use gpui::{Bounds, Pixels};
    use serde::Serialize;

    #[derive(Default, Serialize, PartialEq, Clone)]
    pub struct Frame {
        pub screen: String,
        /// The window, in points: taps and targets use points too.
        pub width: f32,
        pub height: f32,
        /// Sheets and dialogs drawn, opening, open or closing.
        pub overlays: u32,
        /// Of those, and of pages sliding in or out, how many are still moving: their buttons
        /// are not where they will rest.
        pub moving: u32,
        pub texts: Vec<String>,
        pub targets: Vec<Target>,
    }

    /// A tappable thing and its middle, in points.
    #[derive(Serialize, PartialEq, Clone)]
    pub struct Target {
        pub id: String,
        pub x: f32,
        pub y: f32,
        pub w: f32,
        pub h: f32,
        /// Whether its middle is inside what its scroller shows: a row scrolled under a bar or
        /// off the screen is still placed, but a tap there lands on something else.
        pub shown: bool,
    }

    /// What names the screen: the page on show, a page that covers it, and the sheet or dialog
    /// over them.
    #[derive(Default)]
    pub struct Names {
        pub page: String,
        pub cover: Option<String>,
        pub over: Option<String>,
    }

    thread_local! {
        pub static NOW: RefCell<(Frame, Names)> = RefCell::default();
        pub static WRITTEN: RefCell<(u64, Option<Frame>)> = const { RefCell::new((0, None)) };
        pub static CODE: RefCell<Option<String>> = const { RefCell::new(None) };
        pub static TAP_WHEN: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    /// The app's data container, where the test reads and writes.
    pub fn dir() -> Option<PathBuf> {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library"))
    }

    pub fn place(id: &str, bounds: Bounds<Pixels>, mask: Bounds<Pixels>) {
        let target = Target {
            id: id.to_string(),
            x: f32::from(bounds.origin.x + bounds.size.width / 2.),
            y: f32::from(bounds.origin.y + bounds.size.height / 2.),
            w: f32::from(bounds.size.width),
            h: f32::from(bounds.size.height),
            shown: mask.contains(&bounds.center()),
        };
        NOW.with_borrow_mut(|(frame, _)| frame.targets.push(target));
    }

    pub fn flush(width: f32, height: f32) {
        let (mut frame, names) = NOW.take();
        let page = names.cover.unwrap_or(names.page);
        frame.screen = match names.over {
            Some(over) => format!("{page}+{over}"),
            None => page,
        };
        frame.width = width;
        frame.height = height;
        WRITTEN.with_borrow_mut(|(seq, last)| {
            if last.as_ref() == Some(&frame) {
                return;
            }
            *seq += 1;
            let Some(dir) = dir() else { return };
            let mut json = serde_json::to_value(&frame).unwrap_or_default();
            json["seq"] = (*seq).into();
            // Written whole, then renamed, so a test never reads half a frame.
            let part = dir.join(".test-screen");
            if std::fs::write(&part, json.to_string()).is_ok() {
                let _ = std::fs::rename(&part, dir.join("test-screen"));
            }
            *last = Some(frame);
        });
    }
}

/// Starts a frame: what the last one noted is dropped.
pub fn begin() {
    #[cfg(debug_assertions)]
    on::NOW.take();
}

/// Names the page on show. A pushed page on a stack names itself as it draws.
pub fn page(id: impl AsRef<str>) {
    #[cfg(debug_assertions)]
    on::NOW.with_borrow_mut(|(_, names)| names.page = id.as_ref().to_string());
    #[cfg(not(debug_assertions))]
    let _ = id;
}

/// Names a page drawn over the stacks, such as Settings: it wins over the page under it.
pub fn cover(id: &str) {
    #[cfg(debug_assertions)]
    on::NOW.with_borrow_mut(|(_, names)| names.cover = Some(id.to_string()));
    #[cfg(not(debug_assertions))]
    let _ = id;
}

/// Names the sheet or dialog open over the page: the screen reads `page+id`.
pub fn over(id: &str) {
    #[cfg(debug_assertions)]
    on::NOW.with_borrow_mut(|(_, names)| names.over = Some(id.to_string()));
    #[cfg(not(debug_assertions))]
    let _ = id;
}

/// Notes a sheet or dialog on screen, including one still sliding or fading away.
pub fn overlay() {
    #[cfg(debug_assertions)]
    on::NOW.with_borrow_mut(|(frame, _)| frame.overlays += 1);
}

/// Notes something still sliding or fading, so a test waits until it rests before tapping.
pub fn moving() {
    #[cfg(debug_assertions)]
    on::NOW.with_borrow_mut(|(frame, _)| frame.moving += 1);
}

/// Notes words the screen shows.
pub fn say(text: impl AsRef<str>) {
    #[cfg(debug_assertions)]
    {
        let text = text.as_ref().trim();
        if !text.is_empty() {
            on::NOW.with_borrow_mut(|(frame, _)| frame.texts.push(text.to_string()));
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = text;
}

/// `say`, handing the words back to draw: `.child(probe::noted(text))`.
pub fn noted<T: AsRef<str>>(text: T) -> T {
    say(text.as_ref());
    text
}

/// An invisible child that notes where its parent sits, under `id`, so a test can tap it. Goes
/// in with `.children(probe::target(|| ..))`; release builds get nothing and never call `id`.
pub fn target<S: Into<SharedString>>(id: impl FnOnce() -> S) -> Option<AnyElement> {
    #[cfg(debug_assertions)]
    {
        use gpui::{IntoElement, Styled, canvas};
        let id: SharedString = id().into();
        Some(canvas(move |bounds, window, _| on::place(&id, bounds, window.content_mask().bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full().into_any_element())
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = id;
        None
    }
}

/// An invisible child that notes `text` only while its parent shows: its middle inside what
/// clips it (a large title scrolled under the bar doesn't count). Goes in like [`target`].
pub fn shown(text: impl Into<SharedString>) -> Option<AnyElement> {
    #[cfg(debug_assertions)]
    {
        use gpui::{IntoElement, Styled, canvas};
        let text: SharedString = text.into();
        Some(
            canvas(
                move |bounds, window, _| {
                    if window.content_mask().bounds.contains(&bounds.center()) {
                        say(&text);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
        )
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = text;
        None
    }
}

/// The root's last child: painted after every target has been placed, it writes the frame.
pub fn end() -> Option<AnyElement> {
    #[cfg(debug_assertions)]
    {
        use gpui::{IntoElement, Styled, canvas};
        Some(
            canvas(|_, _, _| {}, |_, _, window, _| {
                let size = window.viewport_size();
                on::flush(f32::from(size.width), f32::from(size.height))
            })
            .absolute()
            .into_any_element(),
        )
    }
    #[cfg(not(debug_assertions))]
    None
}

/// A pairing code the test handed over, once.
pub fn take_code() -> Option<String> {
    #[cfg(debug_assertions)]
    return on::CODE.take();
    #[cfg(not(debug_assertions))]
    None
}

/// Starts reading the test's commands, in debug builds.
pub fn listen(window: &Window, cx: &App) {
    #[cfg(debug_assertions)]
    window
        .spawn(cx, async move |cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                if cx.update(run).is_err() {
                    break;
                }
            }
        })
        .detach();
    #[cfg(not(debug_assertions))]
    let _ = (window, cx);
}

#[cfg(debug_assertions)]
fn run(window: &mut Window, cx: &mut App) {
    use gpui::{point, px};

    // A tap waiting for its target: as soon as the last frame written shows it.
    if let Some(id) = on::TAP_WHEN.with_borrow(Clone::clone) {
        let found = on::WRITTEN.with_borrow(|(_, last)| last.as_ref().and_then(|frame| frame.targets.iter().find(|target| target.id == id).map(|target| (target.x, target.y))));
        if let Some((x, y)) = found {
            on::TAP_WHEN.take();
            tap(window, cx, point(px(x), px(y)));
        }
    }
    let Some(dir) = on::dir() else { return };
    let path = dir.join("test-command");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let _ = std::fs::remove_file(&path);
    for line in text.lines() {
        let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
        let numbers: Vec<f32> = rest.split_whitespace().filter_map(|part| part.parse().ok()).collect();
        match (verb, numbers.as_slice()) {
            ("tap", [x, y]) => tap(window, cx, point(px(*x), px(*y))),
            ("scroll", [x, y, dy]) => {
                use gpui::{PlatformInput, ScrollDelta, ScrollEvent, TouchPhase};
                let event = ScrollEvent { position: point(px(*x), px(*y)), delta: ScrollDelta::Pixels(point(px(0.), px(*dy))), touch_phase: TouchPhase::Moved, ..Default::default() };
                window.dispatch_event(PlatformInput::Scroll(event), cx);
            },
            ("type", _) => {
                let keystroke = gpui::Keystroke { modifiers: Default::default(), key: rest.to_string(), key_char: Some(rest.to_string()) };
                window.dispatch_keystroke(keystroke, cx);
            },
            ("tap-when", _) => on::TAP_WHEN.set(Some(rest.to_string())),
            ("code", _) => on::CODE.set(Some(rest.to_string())),
            // Every command ends in a redraw.
            ("redraw", _) => {},
            _ => eprintln!("probe: no such command: {line}"),
        }
    }
    window.refresh();
}

/// A finger down and up at `at`, through GPUI's touch recogniser as a real tap goes.
#[cfg(debug_assertions)]
fn tap(window: &mut Window, cx: &mut App, at: gpui::Point<gpui::Pixels>) {
    use gpui::{PlatformInput, TouchEvent, TouchId, TouchPhase};
    use std::sync::atomic::{AtomicU64, Ordering};
    // Far from the platform's own ids, and never reused.
    static NEXT: AtomicU64 = AtomicU64::new(1 << 48);
    let id = TouchId(NEXT.fetch_add(1, Ordering::Relaxed));
    for phase in [TouchPhase::Started, TouchPhase::Ended] {
        window.dispatch_event(PlatformInput::Touch(TouchEvent { id, phase, position: at, predicted_position: None, force: None }), cx);
    }
}
