//! macOS only: the Dock icon's badge, which key AppKit is handling, and sounds.

use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSEventType, NSSound};
use objc2_foundation::NSString;

pub fn set_dock_badge(count: Option<usize>) {
    // Screenshot runs draw offscreen with no Dock icon of their own.
    if cfg!(feature = "screenshot") {
        return;
    }
    // AppKit is main-thread only; the app calls this from its UI thread.
    let Some(mtm) = MainThreadMarker::new() else { return };
    let label = count.filter(|count| *count > 0).map(|count| NSString::from_str(&count.to_string()));
    NSApplication::sharedApplication(mtm).dockTile().setBadgeLabel(label.as_deref());
}

/// True while AppKit is handling a plain Return (or keypad Enter) key press: no Shift, Option,
/// Command or Control. An input method that commits its text on Return often keeps the key, so
/// a text box asks this to tell "Return committed the syllable" from any other commit.
pub fn handling_plain_return() -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(event) = NSApplication::sharedApplication(mtm).currentEvent() else { return false };
    if event.r#type() != NSEventType::KeyDown || !matches!(event.keyCode(), 36 | 76) {
        return false;
    }
    let held = NSEventModifierFlags::Shift | NSEventModifierFlags::Option | NSEventModifierFlags::Command | NSEventModifierFlags::Control;
    !event.modifierFlags().intersects(held)
}

/// The soft click a chat app makes when your message goes: the system's "Pop", quietly.
pub fn play_sent_sound() {
    let name = NSString::from_str("Pop");
    if let Some(sound) = NSSound::soundNamed(&name) {
        sound.setVolume(0.35);
        sound.play();
    }
}

thread_local! {
    /// The notice sound playing, kept alive until the next one (a sound freed mid-play stops).
    static NOTICE_SOUND: std::cell::RefCell<Option<objc2::rc::Retained<NSSound>>> = const { std::cell::RefCell::new(None) };
}

/// Plays a notification type's sound once, at the system's volume: a system sound by name, or
/// the user's file. A file that is gone or not a sound plays nothing.
pub fn play_notice_sound(sound: &crate::ui_state::NoticeSound) {
    use crate::ui_state::NoticeSound;
    let sound = match sound {
        NoticeSound::None => return,
        NoticeSound::Named(name) => NSSound::soundNamed(&NSString::from_str(crate::activity::system_sound(name))),
        NoticeSound::File(path) => {
            let Some(path) = path.to_str() else { return };
            NSSound::initWithContentsOfFile_byReference(NSSound::alloc(), &NSString::from_str(path), true)
        },
    };
    let Some(sound) = sound else { return };
    NOTICE_SOUND.with(|playing| {
        if let Some(previous) = playing.borrow_mut().take() {
            previous.stop();
        }
        // A named sound is shared: the sent sound leaves "Pop" at 0.35, and `play` does nothing
        // on one already playing.
        sound.stop();
        sound.setLoops(false);
        sound.setVolume(1.0);
        sound.play();
        *playing.borrow_mut() = Some(sound);
    });
}

/// Starts the system's dictation into the focused text box, as Edit › Start Dictation does.
/// macOS asks for the microphone the first time; the words come in through the box's input
/// method, like typed text.
pub fn start_dictation() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: a valid selector; nil target and sender send it up the responder chain, which
    // AppKit's NSApplication answers.
    unsafe {
        app.sendAction_to_from(objc2::sel!(startDictation:), None, None);
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
}

/// Privacy & Security › Accessibility lets Loomfox in (read only: no prompt).
pub fn accessibility_trusted() -> bool {
    // SAFETY: takes nothing and only reads the process's trust.
    unsafe { AXIsProcessTrusted() }
}

/// Privacy & Security › Screen Recording lets Loomfox in (preflight: no prompt).
pub fn screen_recording_allowed() -> bool {
    // SAFETY: takes nothing and only reads the permission.
    unsafe { CGPreflightScreenCaptureAccess() }
}
