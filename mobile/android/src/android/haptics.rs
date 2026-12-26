//! Android haptics behind `crate::ui::haptics`, so the Android set's switches, swipe rows, time
//! picker and QR scanner play the feedback Android's own widgets play. Install it once at startup:
//!
//! ```ignore
//! crate::ui::haptics::init(crate::android::haptics::Vibrator, cx);
//! ```
//!
//! A small Java class, `dev.hyuskui.haptics.HyuskuiHaptics`, plays each one on the UI thread with
//! `View.performHapticFeedback` and the closest `HapticFeedbackConstants` (CONFIRM, REJECT,
//! TOGGLE_ON, SEGMENT_TICK, GESTURE_THRESHOLD_ACTIVATE, CLOCK_TICK, ...), which follows the Touch
//! feedback setting and needs no permission. A warning, and success or error before Android 11,
//! have no constant and use the vibrator's predefined effects, which need the VIBRATE permission.
//! See /docs/android/haptics for the Java file and the manifest line.
#![cfg(target_os = "android")]

use gpui::App;
use gpui_mobile::android::jni as host;
use jni::JValue;

use crate::ui::haptics::{Feedback, Haptics, Impact, Notification};

const CLASS: &str = "dev.hyuskui.haptics.HyuskuiHaptics";

/// Plays haptics through the activity's window and, where Android has no constant, the vibrator.
#[derive(Clone, Copy, Default)]
pub struct Vibrator;

impl Haptics for Vibrator {
    fn play(&self, feedback: Feedback, _cx: &mut App) {
        // Kinds and styles as HyuskuiHaptics.java reads them.
        let (kind, style) = match feedback {
            Feedback::Impact(style) => (
                0,
                match style {
                    Impact::Light => 0,
                    Impact::Medium => 1,
                    Impact::Heavy => 2,
                    Impact::Soft => 3,
                    Impact::Rigid => 4,
                },
            ),
            Feedback::Selection => (1, 0),
            Feedback::Notification(Notification::Success) => (2, 0),
            Feedback::Notification(Notification::Warning) => (2, 1),
            Feedback::Notification(Notification::Error) => (2, 2),
            Feedback::Toggle(on) => (3, on as i32),
            Feedback::Threshold(crossed) => (4, crossed as i32),
        };
        let result = host::with_env(|env| {
            let activity = host::activity(env)?;
            let class = host::find_app_class(env, CLASS)?;
            env.call_static_method(
                &class,
                jni::jni_str!("play"),
                jni::jni_sig!("(Landroid/app/Activity;II)V"),
                &[JValue::Object(&activity), JValue::Int(kind), JValue::Int(style)],
            )
            .map(|_| ())
            .map_err(|e| {
                env.exception_clear();
                e.to_string()
            })
        });
        if let Err(e) = result {
            log::error!("Haptics: {e}. Is HyuskuiHaptics.java in the app?");
        }
    }
}
