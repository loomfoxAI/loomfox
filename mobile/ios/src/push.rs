//! Alerts from Loomfox Cloud: this phone registers with Apple for remote notifications, and a
//! tap on one ("Mira needs you") opens what Mira waits on (`v1-push-1-lock`, `v1-push-2-landed`).
//!
//! The alert carries only that line: no command, folder or company. The details come from the
//! computer after the tap, over the paired, encrypted link.
//!
//! Registering needs the `aps-environment` entitlement, which only an Apple Developer team's
//! provisioning profile grants. Without it iOS refuses, and [`state`] says why. `xcrun simctl
//! push` still delivers a test alert to the Simulator, so the tap path is tested without Apple.

use std::sync::Mutex;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{MainThreadOnly, define_class, msg_send, sel};
use objc2_foundation::{NSData, NSError};
use objc2_user_notifications::{UNNotification, UNNotificationPresentationOptions, UNNotificationResponse, UNUserNotificationCenter, UNUserNotificationCenterDelegate};

/// Where registering with Apple stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Registered {
    Waiting,
    /// The device token, hex, for Loomfox Cloud to address this phone.
    Token(String),
    /// Why iOS refused, such as a missing `aps-environment` entitlement.
    Refused(String),
}

static STATE: Mutex<Option<Registered>> = Mutex::new(None);
static TAPPED: Mutex<Option<String>> = Mutex::new(None);

pub fn state() -> Registered {
    STATE.lock().ok().and_then(|state| state.clone()).unwrap_or(Registered::Waiting)
}

/// The line of the alert you tapped, once: "Mira needs you".
pub fn take_tapped() -> Option<String> {
    TAPPED.lock().ok().and_then(|mut tapped| tapped.take())
}

/// Who an alert's line names: "Mira" in "Mira needs you".
pub fn who(line: &str) -> Option<&str> {
    line.strip_suffix(" needs you").map(str::trim).filter(|name| !name.is_empty())
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class has no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LoomfoxNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(&self, _center: &UNUserNotificationCenter, response: &UNNotificationResponse, done: &block2::DynBlock<dyn Fn()>) {
            let body = response.notification().request().content().body().to_string();
            if let Ok(mut tapped) = TAPPED.lock() {
                *tapped = Some(body);
            }
            done.call(());
        }

        // Open: the alert shows as a banner too, the badge on Needs you already counts it.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(&self, _center: &UNUserNotificationCenter, _notification: &UNNotification, done: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
            done.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,));
        }
    }
);

thread_local! {
    static KEPT: std::cell::RefCell<Option<Retained<Delegate>>> = const { std::cell::RefCell::new(None) };
}

unsafe extern "C-unwind" fn registered(_this: &AnyObject, _sel: Sel, _app: &AnyObject, token: &NSData) {
    let hex: String = token.to_vec().iter().map(|byte| format!("{byte:02x}")).collect();
    eprintln!("alerts: registered with Apple");
    if let Ok(mut state) = STATE.lock() {
        *state = Some(Registered::Token(hex));
    }
}

unsafe extern "C-unwind" fn refused(_this: &AnyObject, _sel: Sel, _app: &AnyObject, error: &NSError) {
    let why = error.localizedDescription().to_string();
    eprintln!("alerts: Apple refused: {why}");
    if let Ok(mut state) = STATE.lock() {
        *state = Some(Registered::Refused(why));
    }
}

/// Listens for taps on alerts, and asks Apple for this phone's device token. Call once, on the
/// main thread, after launch.
pub fn start(mtm: objc2::MainThreadMarker) {
    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(mtm), init] };
    let center = UNUserNotificationCenter::currentNotificationCenter();
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    KEPT.with(|kept| *kept.borrow_mut() = Some(delegate));

    let Some(app_class) = AnyClass::get(c"UIApplication") else { return };
    let app: Option<Retained<AnyObject>> = unsafe { msg_send![app_class, sharedApplication] };
    let Some(app) = app else { return };
    let app_delegate: Option<Retained<AnyObject>> = unsafe { msg_send![&*app, delegate] };
    // GPUI's app delegate answers Apple's callbacks; teach it the two about the token.
    if let Some(app_delegate) = app_delegate {
        let class = app_delegate.class() as *const AnyClass as *mut AnyClass;
        unsafe {
            objc2::ffi::class_addMethod(
                class,
                sel!(application:didRegisterForRemoteNotificationsWithDeviceToken:),
                std::mem::transmute::<unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSData), objc2::runtime::Imp>(registered),
                c"v@:@@".as_ptr(),
            );
            objc2::ffi::class_addMethod(
                class,
                sel!(application:didFailToRegisterForRemoteNotificationsWithError:),
                std::mem::transmute::<unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSError), objc2::runtime::Imp>(refused),
                c"v@:@@".as_ptr(),
            );
        }
    }
    let _: () = unsafe { msg_send![&*app, registerForRemoteNotifications] };
}
