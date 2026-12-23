//! Alerts when a bot needs you (boards v1-push-1, v1-push-2). Loomfox Cloud sends the push; the
//! alert says only who ("Mira needs you"), and tapping it opens that need with Needs you
//! underneath, so Back goes to the list.
//!
//! The push service that receives Cloud's message needs the app's Firebase project, which it
//! doesn't have yet. Everything after it is here: the alert, its tap, and opening the need.

use gpui::{Context, Window};

use crate::app::{Root, Tab};
use crate::jvm;
use crate::view::NeedExt;

impl Root {
    /// Opens the need an alert was tapped for, once the computer has listed it. A need that is
    /// gone by then (answered on the computer) leaves you on Needs you.
    pub fn take_alert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tapped) = jvm::alert_taken() {
            self.alert_open = Some((tapped, std::time::Instant::now()));
        }
        let Some(((computer, need), since)) = self.alert_open.clone() else { return };
        let Some(ix) = self.computers.iter().position(|known| known.mac.computer.key == computer) else {
            self.alert_open = None;
            return;
        };
        if self.pairing.is_some() {
            return;
        }
        let found = self.computers[ix].needs.iter().find(|listed| listed.key() == need).cloned();
        match found {
            Some(listed) => {
                self.alert_open = None;
                self.thread = None;
                self.task_open = None;
                self.settings_open = false;
                self.archived_open = false;
                self.tab = Tab::Needs;
                self.open(ix, listed, window, cx);
            },
            // Asked again every few seconds: give the first answers a moment before giving up.
            None if since.elapsed() > std::time::Duration::from_secs(15) => {
                self.alert_open = None;
                self.tab = Tab::Needs;
                cx.notify();
            },
            None => {},
        }
    }
}

/// Debug builds only: an alert posted through a file, standing in for Cloud's push on the
/// emulator. The file holds "who<TAB>computer key<TAB>need key", the need key as Needs you
/// keys it ("me/oc/command/1"):
/// `adb shell "run-as si.loomfox.mobile sh -c 'cat > files/.alert && mv files/.alert files/test-alert'" < alert.txt`.
pub fn test_alert() {
    #[cfg(debug_assertions)]
    {
        let Some(dir) = gpui_mobile::android::jni::android_app().and_then(|app| app.internal_data_path()) else { return };
        let path = dir.join("test-alert");
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let _ = std::fs::remove_file(&path);
        let mut parts = text.trim().splitn(3, '\t');
        if let (Some(who), Some(computer), Some(need)) = (parts.next(), parts.next(), parts.next()) {
            jvm::alert_show(who, computer, need);
        }
    }
}
