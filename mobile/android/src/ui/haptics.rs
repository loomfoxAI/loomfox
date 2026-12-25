//! Haptics: one API for the taps and bumps a phone plays under the finger, over UIKit's feedback
//! generators on iOS and Android's haptic feedback constants.
//!
//! Install a backend once at startup with [`init`], then play feedback from anywhere:
//!
//! ```ignore
//! crate::ui::haptics::init(crate::ios::haptics::Taptic, cx); // or android::haptics::Vibrator
//! crate::ui::haptics::notification(Notification::Success, cx);
//! ```
//!
//! Until a backend is installed every call does nothing, so desktop and web builds can call the
//! same functions. The iOS and Android sets already play the feedback their platform plays (a
//! switch flipping, a segment changing, a swipe passing its action point); each of those
//! components takes `.haptics(false)` to stay quiet, and [`set_enabled`] silences the whole app,
//! for example from a setting.

use std::rc::Rc;

use gpui::{App, Global};

/// A physical bump, as for a collision or a snap into place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Impact {
    Light,
    Medium,
    Heavy,
    /// Duller and more spread out than Light.
    Soft,
    /// Sharper and shorter than Heavy.
    Rigid,
}

/// The outcome of a task the person started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notification {
    Success,
    Warning,
    Error,
}

/// Every kind of feedback a backend plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feedback {
    Impact(Impact),
    /// A value changed, such as a segment, a picker wheel or a stepper.
    Selection,
    Notification(Notification),
    /// A switch turned on (true) or off. Android has its own toggle haptics; iOS plays a light
    /// impact, as UISwitch does.
    Toggle(bool),
    /// A drag reached the point where letting go acts (true), or backed out of it (false), such as
    /// a swipe row's full-swipe or a dismissable row.
    Threshold(bool),
}

/// Plays feedback on one platform. Backends are fire and forget: a device without a haptic
/// engine, or a person who turned system haptics off, simply feels nothing.
pub trait Haptics: 'static {
    fn play(&self, feedback: Feedback, cx: &mut App);
}

struct Installed {
    backend: Option<Rc<dyn Haptics>>,
    enabled: bool,
}

impl Global for Installed {}

/// Installs the backend that plays feedback, once at startup.
pub fn init(backend: impl Haptics, cx: &mut App) {
    let enabled = cx.try_global::<Installed>().is_none_or(|installed| installed.enabled);
    cx.set_global(Installed { backend: Some(Rc::new(backend)), enabled });
}

/// Turns every haptic in the app off (false) or back on. On by default.
pub fn set_enabled(enabled: bool, cx: &mut App) {
    let backend = cx.try_global::<Installed>().and_then(|installed| installed.backend.clone());
    cx.set_global(Installed { backend, enabled });
}

/// Whether the app has haptics on, as [`set_enabled`] last left them. True by default, even
/// before a backend is installed.
pub fn enabled(cx: &App) -> bool {
    cx.try_global::<Installed>().is_none_or(|installed| installed.enabled)
}

/// Plays `feedback` if a backend is installed and haptics are on.
pub fn play(feedback: Feedback, cx: &mut App) {
    let Some(installed) = cx.try_global::<Installed>() else { return };
    if !installed.enabled {
        return;
    }
    if let Some(backend) = installed.backend.clone() {
        backend.play(feedback, cx);
    }
}

/// UIImpactFeedbackGenerator's bump, or the nearest Android click.
pub fn impact(style: Impact, cx: &mut App) {
    play(Feedback::Impact(style), cx);
}

/// The light tick of a value changing.
pub fn selection(cx: &mut App) {
    play(Feedback::Selection, cx);
}

/// A task succeeded, needs attention, or failed.
pub fn notification(kind: Notification, cx: &mut App) {
    play(Feedback::Notification(kind), cx);
}

/// A switch turned on or off.
pub fn toggle(on: bool, cx: &mut App) {
    play(Feedback::Toggle(on), cx);
}

/// A drag crossed its action point (true) or backed out of it (false).
pub fn threshold(crossed: bool, cx: &mut App) {
    play(Feedback::Threshold(crossed), cx);
}
