//! Debug builds only: what the screen shows, for the emulator screen tests (`ci/screens.py`).
//!
//! GPUI draws plain text without an accessibility node, so `uiautomator dump` sees an empty
//! window. Instead each frame notes which screen it is, the words the shared pieces drew (titles,
//! cards, rows, buttons, lines) and where its buttons, rows and cards sit, and writes them to
//! `files/test-screen` as JSON whenever they change. A test reads it with
//! `adb shell run-as si.loomfox.mobile cat files/test-screen`.
//!
//! In release builds every function here does nothing and `target` adds no element.

use gpui::{AnyElement, SharedString};

#[cfg(debug_assertions)]
mod on {
    use std::cell::RefCell;

    use gpui::{Bounds, Pixels};
    use serde::Serialize;

    #[derive(Default, Serialize, PartialEq)]
    pub struct Frame {
        pub screen: String,
        pub scale: f32,
        /// Sheets and dialogs drawn, opening, open or closing.
        pub overlays: u32,
        /// Of those, how many are still sliding or fading: their buttons are not where they will rest.
        pub moving: u32,
        pub texts: Vec<String>,
        pub targets: Vec<Target>,
    }

    /// A tappable thing and its middle, in screen pixels (what `adb shell input tap` takes).
    #[derive(Serialize, PartialEq)]
    pub struct Target {
        pub id: String,
        pub x: i32,
        pub y: i32,
        pub w: i32,
        pub h: i32,
    }

    thread_local! {
        pub static NOW: RefCell<Frame> = RefCell::default();
        static WRITTEN: RefCell<(u64, Option<Frame>)> = const { RefCell::new((0, None)) };
    }

    pub fn place(id: &str, bounds: Bounds<Pixels>, scale: f32) {
        let px = |value: Pixels| (f32::from(value) * scale).round() as i32;
        let target = Target {
            id: id.to_string(),
            x: px(bounds.origin.x + bounds.size.width / 2.),
            y: px(bounds.origin.y + bounds.size.height / 2.),
            w: px(bounds.size.width),
            h: px(bounds.size.height),
        };
        NOW.with_borrow_mut(|frame| frame.targets.push(target));
    }

    pub fn flush(scale: f32) {
        let mut frame = NOW.take();
        frame.scale = scale;
        WRITTEN.with_borrow_mut(|(seq, last)| {
            if last.as_ref() == Some(&frame) {
                return;
            }
            *seq += 1;
            let Some(dir) = gpui_mobile::android::jni::android_app().and_then(|app| app.internal_data_path()) else { return };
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

/// Names the screen on show. The last call in a frame wins, so a page drawn inside another
/// (pairing inside the root) names itself after it. Release builds never call `id`.
pub fn screen<S: Into<String>>(id: impl FnOnce() -> S) {
    #[cfg(debug_assertions)]
    {
        let id = id().into();
        on::NOW.with_borrow_mut(|frame| frame.screen = id);
    }
    #[cfg(not(debug_assertions))]
    let _ = id;
}

/// Notes a sheet or dialog on screen, including one still sliding or fading away.
pub fn overlay() {
    #[cfg(debug_assertions)]
    on::NOW.with_borrow_mut(|frame| frame.overlays += 1);
}

/// Notes that a sheet or dialog drawn this frame is still sliding or fading, so a test waits
/// until it rests before tapping what is on it.
pub fn moving() {
    #[cfg(debug_assertions)]
    on::NOW.with_borrow_mut(|frame| frame.moving += 1);
}

/// Notes words the screen shows.
pub fn say(text: impl AsRef<str>) {
    #[cfg(debug_assertions)]
    {
        let text = text.as_ref().trim();
        if !text.is_empty() {
            on::NOW.with_borrow_mut(|frame| frame.texts.push(text.to_string()));
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = text;
}

/// `say` for words made only to be noted: release builds never call `text`.
pub fn say_with<S: AsRef<str>>(text: impl FnOnce() -> S) {
    #[cfg(debug_assertions)]
    say(text());
    #[cfg(not(debug_assertions))]
    let _ = text;
}

/// An invisible child that notes where its parent sits, under `id`, so a test can tap it. Goes
/// in with `.children(probe::target(|| ..))`; release builds get nothing and never call `id`.
pub fn target<S: Into<SharedString>>(id: impl FnOnce() -> S) -> Option<AnyElement> {
    #[cfg(debug_assertions)]
    {
        use gpui::{IntoElement, Styled, canvas};
        let id: SharedString = id().into();
        Some(
            canvas(move |bounds, window, _| on::place(&id, bounds, window.scale_factor()), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .into_any_element(),
        )
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = id;
        None
    }
}

/// The root's last child: painted after every target has been placed, it writes the frame.
pub fn end() -> Option<AnyElement> {
    #[cfg(debug_assertions)]
    {
        use gpui::{IntoElement, Styled, canvas};
        Some(canvas(|_, _, _| {}, |_, _, window, _| on::flush(window.scale_factor())).absolute().into_any_element())
    }
    #[cfg(not(debug_assertions))]
    None
}
