//! What the app does differently on Windows (the rest is in `loomfox_core::platform`): pausing
//! a tab's program, which file an entry or executable is, and the Trash. `unix.rs` keeps what
//! macOS and Linux always did; `windows.rs` is the Windows side. Notifications and the Dock's
//! badge are macOS only (`macos.rs`); elsewhere they do nothing.

use std::path::Path;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as sys;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as sys;

#[cfg(target_os = "macos")]
mod macos;

/// SIGSTOPs (or SIGCONTs) the process group `pid` leads, as a paused tab does. Only a program
/// leading its own group (as a PTY's does, after `setsid`): never Loomfox's group nor the
/// session host's, nor a pid not yet known. Windows has no such signals: nothing happens.
pub fn pause_group(pid: u32, paused: bool) {
    sys::pause_group(pid, paused)
}

/// Which directory entry `path` is (not following a link): device and inode; on Windows the
/// volume serial and file index.
pub fn entry_id(path: &Path) -> Option<(u64, u64)> {
    sys::entry_id(path)
}

/// Which file an executable is: device, inode, size and modification time (seconds and
/// nanoseconds).
pub fn exe_id(path: &Path) -> Option<(u64, u64, u64, i64, i64)> {
    sys::exe_id(path)
}

/// Where a deleted file goes: the Trash (on macOS through the file manager API, not Finder
/// through AppleScript, so there is no automation prompt); the Recycle Bin on Windows.
pub fn trash_context() -> trash::TrashContext {
    sys::trash_context()
}

#[cfg(target_os = "macos")]
mod banners;
#[cfg(target_os = "macos")]
pub use banners::Banner;

/// A banner for platforms without them: posted nowhere.
#[cfg(not(target_os = "macos"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Banner {
    pub tag: String,
    pub title: String,
    pub subtitle: String,
    pub body: String,
    pub thread: String,
    pub time_sensitive: bool,
    pub actions: Vec<(String, String, bool)>,
    pub ask: bool,
}

/// Posts a banner to Notification Center (macOS, from the app bundle only: run from `cargo run`
/// nothing shows). The same `tag` replaces an earlier one; a click answers with it.
pub fn post_banner(banner: Banner) {
    #[cfg(target_os = "macos")]
    banners::post(banner);
    #[cfg(not(target_os = "macos"))]
    let _ = banner;
}

/// Takes the banner with `tag` out of Notification Center.
pub fn dismiss_banner(tag: &str) {
    #[cfg(target_os = "macos")]
    banners::dismiss(tag);
    #[cfg(not(target_os = "macos"))]
    let _ = tag;
}

/// Whether banners may be posted, as macOS last said.
pub fn banner_permission() -> crate::notify::Permission {
    // Screenshots of Settings show the permission as `LOOMFOX_SCREENSHOT_PERMISSION` says.
    #[cfg(feature = "screenshot")]
    if let Some(value) = std::env::var_os("LOOMFOX_SCREENSHOT_PERMISSION") {
        use crate::notify::Permission;
        return match value.to_str() {
            Some("allowed") => Permission::Allowed,
            Some("denied") => Permission::Denied,
            Some("not-asked") => Permission::NotAsked,
            _ => Permission::Unavailable,
        };
    }
    #[cfg(target_os = "macos")]
    return banners::permission();
    #[cfg(not(target_os = "macos"))]
    crate::notify::Permission::Unavailable
}

/// You pressed Turn on: macOS's notification prompt, now (never at launch).
pub fn ask_banner_permission() {
    #[cfg(target_os = "macos")]
    banners::ask();
}

/// macOS's notification prompt is up.
pub fn asking_banner_permission() -> bool {
    #[cfg(feature = "screenshot")]
    if std::env::var_os("LOOMFOX_SCREENSHOT_ASKING").is_some() {
        return true;
    }
    #[cfg(target_os = "macos")]
    return banners::asking();
    #[cfg(not(target_os = "macos"))]
    false
}

/// What macOS's Privacy & Security lets Loomfox do: Accessibility and Screen Recording. None
/// where there is no such setting (not macOS).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Privacy {
    pub accessibility: Option<bool>,
    pub screen_recording: Option<bool>,
}

/// Reads [`Privacy`] without asking: neither check shows a prompt.
pub fn privacy() -> Privacy {
    #[cfg(feature = "screenshot")]
    if let Some(value) = std::env::var_os("LOOMFOX_SCREENSHOT_PRIVACY") {
        let value = value.to_string_lossy().into_owned();
        return Privacy { accessibility: Some(value.contains("ax")), screen_recording: Some(value.contains("screen")) };
    }
    #[cfg(target_os = "macos")]
    return Privacy { accessibility: Some(macos::accessibility_trusted()), screen_recording: Some(macos::screen_recording_allowed()) };
    #[cfg(not(target_os = "macos"))]
    Privacy::default()
}

/// A plain banner: `title` and `body`. `ask`: macOS's permission prompt may show for it (only
/// what needs you, and Settings' test, ask).
pub fn notify(tag: &str, title: &str, body: &str, ask: bool) {
    post_banner(Banner { tag: tag.into(), title: title.into(), body: body.into(), ask, ..Banner::default() });
}

/// True while the key being handled is a plain Return (macOS: AppKit's current event; elsewhere
/// never). See `macos::handling_plain_return`.
#[cfg(target_os = "macos")]
pub fn handling_plain_return() -> bool {
    macos::handling_plain_return()
}

#[cfg(not(target_os = "macos"))]
pub fn handling_plain_return() -> bool {
    false
}

/// The sound your message makes as it goes (macOS only; silent offscreen).
pub fn play_sent_sound() {
    #[cfg(target_os = "macos")]
    if !cfg!(feature = "screenshot") {
        macos::play_sent_sound();
    }
}

/// A notification type's sound, or a picker's preview (macOS only; silent offscreen).
pub fn play_notice_sound(sound: &crate::ui_state::NoticeSound) {
    #[cfg(target_os = "macos")]
    if !cfg!(feature = "screenshot") {
        macos::play_notice_sound(sound);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = sound;
}

/// Starts the system's dictation into the focused text box (macOS only; nothing offscreen).
pub fn start_dictation() {
    #[cfg(target_os = "macos")]
    if !cfg!(feature = "screenshot") {
        macos::start_dictation();
    }
}

/// The number on the Dock icon; None takes it off.
#[cfg(target_os = "macos")]
pub fn set_dock_badge(count: Option<usize>) {
    macos::set_dock_badge(count)
}

#[cfg(not(target_os = "macos"))]
pub fn set_dock_badge(_count: Option<usize>) {}
