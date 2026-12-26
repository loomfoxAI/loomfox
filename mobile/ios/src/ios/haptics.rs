//! UIKit's feedback generators behind `crate::ui::haptics`, so the iOS set's switches, sheets and
//! the rest play the Taptic Engine as UIKit does. Install it once at startup:
//!
//! ```ignore
//! crate::ui::haptics::init(crate::ios::haptics::Taptic::new(), cx);
//! ```
//!
//! Loomfox: hyuskui's version calls a small Swift file. This one talks to the same generators
//! through objc2, so the build needs no swiftc. It makes each generator once, at startup, and
//! prepares it then and again after each play, so the engine is ready for the next tap.
#![cfg(target_os = "ios")]

use gpui::App;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};

use crate::ui::haptics::{Feedback, Haptics, Impact, Notification};

/// Plays haptics with UIImpactFeedbackGenerator, UISelectionFeedbackGenerator and
/// UINotificationFeedbackGenerator. Make it on the main thread.
pub struct Taptic {
    /// One impact generator per style, in UIImpactFeedbackStyle order: light, medium, heavy,
    /// soft, rigid.
    impacts: Vec<Retained<AnyObject>>,
    selection: Retained<AnyObject>,
    notification: Retained<AnyObject>,
}

impl Taptic {
    pub fn new() -> Self {
        // SAFETY: plain UIKit initialisers, on the main thread where the app runs.
        let (impacts, selection, notification) = unsafe {
            let impacts: Vec<Retained<AnyObject>> = (0..5isize)
                .map(|style| {
                    let blank: Allocated<AnyObject> = msg_send![class!(UIImpactFeedbackGenerator), alloc];
                    let generator: Retained<AnyObject> = msg_send![blank, initWithStyle: style];
                    generator
                })
                .collect();
            let selection: Retained<AnyObject> = msg_send![class!(UISelectionFeedbackGenerator), new];
            let notification: Retained<AnyObject> = msg_send![class!(UINotificationFeedbackGenerator), new];
            (impacts, selection, notification)
        };
        for generator in impacts.iter().chain([&selection, &notification]) {
            prepare(generator);
        }
        Self { impacts, selection, notification }
    }

    fn impact(&self, style: Impact) {
        let ix = match style {
            Impact::Light => 0,
            Impact::Medium => 1,
            Impact::Heavy => 2,
            Impact::Soft => 3,
            Impact::Rigid => 4,
        };
        let generator = &self.impacts[ix];
        // SAFETY: impactOccurred takes no arguments and returns nothing.
        unsafe {
            let _: () = msg_send![generator, impactOccurred];
        }
        prepare(generator);
    }
}

fn prepare(generator: &AnyObject) {
    // SAFETY: every UIFeedbackGenerator answers prepare.
    unsafe {
        let _: () = msg_send![generator, prepare];
    }
}

impl Haptics for Taptic {
    fn play(&self, feedback: Feedback, _cx: &mut App) {
        match feedback {
            Feedback::Impact(style) => self.impact(style),
            Feedback::Selection => {
                // SAFETY: selectionChanged takes no arguments and returns nothing.
                unsafe {
                    let _: () = msg_send![&*self.selection, selectionChanged];
                }
                prepare(&self.selection);
            }
            Feedback::Notification(kind) => {
                // UINotificationFeedbackType: success 0, warning 1, error 2.
                let kind: isize = match kind {
                    Notification::Success => 0,
                    Notification::Warning => 1,
                    Notification::Error => 2,
                };
                // SAFETY: notificationOccurred: takes an NSInteger and returns nothing.
                unsafe {
                    let _: () = msg_send![&*self.notification, notificationOccurred: kind];
                }
                prepare(&self.notification);
            }
            // UISwitch plays a light impact both ways.
            Feedback::Toggle(_) => self.impact(Impact::Light),
            // Mail's full swipe: a firm bump on the way in, a lighter one backing out.
            Feedback::Threshold(true) => self.impact(Impact::Medium),
            Feedback::Threshold(false) => self.impact(Impact::Light),
        }
    }
}
