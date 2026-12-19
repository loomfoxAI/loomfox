//! macOS only: banners in Notification Center, posted straight to UserNotifications so they
//! carry what GPUI's `SystemNotification` can't: a subtitle (company · task), a thread per task
//! (macOS stacks a busy bot's banners as one), Time Sensitive for Needs you, and buttons that
//! act. Permission is asked the first time something needs you, never at launch.
//!
//! GPUI's delegate (installed by `App::on_system_notification_response` at startup) still
//! receives every click and button press by the request's identifier, which is the banner's
//! tag. Nothing posts through GPUI with buttons: it replaces the whole category set.
//!
//! Calls go through one worker thread, as GPUI's do: the notification service can take its
//! time, and the UI thread never waits on it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::Bool;
use objc2_foundation::{NSArray, NSBundle, NSError, NSSet, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotificationAction,
    UNNotificationActionOptions, UNNotificationCategory, UNNotificationCategoryOptions, UNNotificationInterruptionLevel,
    UNNotificationRequest, UNNotificationSettings, UNUserNotificationCenter,
};

use crate::notify::Permission;

/// One banner. `tag` is its identity: posting the same tag replaces it, and a click answers
/// with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Banner {
    pub tag: String,
    pub title: String,
    /// "Kitsune Studio · KIT-13".
    pub subtitle: String,
    pub body: String,
    /// Banners of one thread (one task) stack together.
    pub thread: String,
    pub time_sensitive: bool,
    /// Buttons: (id, label, brings Loomfox to the front).
    pub actions: Vec<(String, String, bool)>,
    /// Ask for permission first if it hasn't been asked yet (only Needs you does).
    pub ask: bool,
}

enum Command {
    Post(Banner),
    Dismiss(String),
    /// You pressed Turn on: macOS's prompt, now.
    Ask,
}

const NOT_ASKED: u8 = 0;
const ALLOWED: u8 = 1;
const DENIED: u8 = 2;
const UNAVAILABLE: u8 = 3;
/// Not known yet: the worker reads it first thing.
const UNKNOWN: u8 = 4;

static STATUS: AtomicU8 = AtomicU8::new(UNKNOWN);
/// macOS's prompt is up, waiting on you.
static ASKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WORKER: OnceLock<Option<Mutex<mpsc::Sender<Command>>>> = OnceLock::new();

/// What macOS said about Loomfox's notifications, as last read.
pub fn permission() -> Permission {
    worker();
    match STATUS.load(Ordering::Relaxed) {
        ALLOWED => Permission::Allowed,
        DENIED => Permission::Denied,
        UNAVAILABLE => Permission::Unavailable,
        _ => Permission::NotAsked,
    }
}

/// Asks macOS for permission now (its prompt shows once). Only from your press of Turn on,
/// never at launch.
pub fn ask() {
    // No bundle (a dev build): nothing to ask, and nothing waits.
    if worker().is_none() {
        return;
    }
    ASKING.store(true, Ordering::Relaxed);
    send(Command::Ask);
}

/// macOS's prompt is up ("Waiting for macOS…").
pub fn asking() -> bool {
    ASKING.load(Ordering::Relaxed)
}

pub fn post(banner: Banner) {
    send(Command::Post(banner));
}

pub fn dismiss(tag: &str) {
    send(Command::Dismiss(tag.to_string()));
}

fn send(command: Command) {
    if let Some(worker) = worker()
        && let Ok(worker) = worker.lock()
    {
        let _ = worker.send(command);
    }
}

fn worker() -> Option<&'static Mutex<mpsc::Sender<Command>>> {
    WORKER
        .get_or_init(|| {
            // Checks never post; UserNotifications aborts outside an app bundle (`cargo run`).
            if cfg!(test) || cfg!(feature = "screenshot") || NSBundle::mainBundle().bundleIdentifier().is_none() {
                STATUS.store(UNAVAILABLE, Ordering::Relaxed);
                return None;
            }
            let (sender, receiver) = mpsc::channel::<Command>();
            let spawned = std::thread::Builder::new().name("loomfox-banners".into()).spawn(move || {
                let mut center = autoreleasepool(|_| Center::new());
                autoreleasepool(|_| center.read_status());
                for command in receiver {
                    autoreleasepool(|_| match command {
                        Command::Post(banner) => center.post(banner),
                        Command::Dismiss(tag) => center.dismiss(&tag),
                        Command::Ask => {
                            if STATUS.load(Ordering::Relaxed) == NOT_ASKED {
                                center.ask();
                            }
                            ASKING.store(false, Ordering::Relaxed);
                        },
                    });
                }
            });
            if spawned.is_err() {
                STATUS.store(UNAVAILABLE, Ordering::Relaxed);
                return None;
            }
            Some(Mutex::new(sender))
        })
        .as_ref()
}

/// A banner's buttons: (identifier, title, whether it brings Loomfox to the front).
type Buttons = Vec<(String, String, bool)>;

struct Center {
    center: Retained<UNUserNotificationCenter>,
    /// Every set of buttons registered so far, by its category's identifier: macOS replaces
    /// the whole set whenever one is added.
    categories: HashMap<Buttons, (String, Retained<UNNotificationCategory>)>,
}

impl Center {
    fn new() -> Self {
        Self { center: UNUserNotificationCenter::currentNotificationCenter(), categories: HashMap::new() }
    }

    /// Reads whether banners are allowed, waiting a moment for the answer.
    fn read_status(&mut self) {
        let (tell, told) = mpsc::channel::<u8>();
        let block = RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
            // SAFETY: the system passes a valid settings object for the call.
            let status = unsafe { settings.as_ref() }.authorizationStatus();
            let _ = tell.send(match status {
                UNAuthorizationStatus::NotDetermined => NOT_ASKED,
                UNAuthorizationStatus::Denied => DENIED,
                _ => ALLOWED,
            });
        });
        self.center.getNotificationSettingsWithCompletionHandler(&block);
        let status = told.recv_timeout(Duration::from_secs(5)).unwrap_or(NOT_ASKED);
        STATUS.store(status, Ordering::Relaxed);
    }

    /// Asks for permission (macOS shows its prompt once), waiting for the answer.
    fn ask(&mut self) {
        let (tell, told) = mpsc::channel::<bool>();
        let block = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
            let _ = tell.send(granted.as_bool());
        });
        self.center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &block,
        );
        // The prompt waits on the person; banners queue behind it meanwhile.
        match told.recv_timeout(Duration::from_secs(300)) {
            Ok(true) => STATUS.store(ALLOWED, Ordering::Relaxed),
            Ok(false) => STATUS.store(DENIED, Ordering::Relaxed),
            Err(_) => self.read_status(),
        }
    }

    fn post(&mut self, banner: Banner) {
        let status = STATUS.load(Ordering::Relaxed);
        if status == NOT_ASKED && banner.ask {
            self.ask();
        }
        if STATUS.load(Ordering::Relaxed) != ALLOWED {
            return;
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&banner.title));
        if !banner.subtitle.is_empty() {
            content.setSubtitle(&NSString::from_str(&banner.subtitle));
        }
        content.setBody(&NSString::from_str(&banner.body));
        if !banner.thread.is_empty() {
            content.setThreadIdentifier(&NSString::from_str(&banner.thread));
        }
        // Without the Time Sensitive entitlement macOS treats it as an ordinary banner.
        if banner.time_sensitive {
            content.setInterruptionLevel(UNNotificationInterruptionLevel::TimeSensitive);
        }
        if !banner.actions.is_empty() {
            let category = self.category(&banner.actions);
            content.setCategoryIdentifier(&NSString::from_str(&category));
        }
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&banner.tag), &content, None);
        let done = RcBlock::new(|error: *mut NSError| {
            // SAFETY: when non-null, `error` is a valid NSError for the call.
            if let Some(error) = unsafe { error.as_ref() } {
                eprintln!("loomfox: banner not posted: {}", error.localizedDescription());
            }
        });
        self.center.addNotificationRequest_withCompletionHandler(&request, Some(&done));
    }

    fn category(&mut self, actions: &[(String, String, bool)]) -> String {
        if let Some((identifier, _)) = self.categories.get(actions) {
            return identifier.clone();
        }
        let identifier = format!("loomfox-banner-{}", self.categories.len());
        let buttons: Vec<Retained<UNNotificationAction>> = actions
            .iter()
            .map(|(id, label, foreground)| {
                let options = if *foreground { UNNotificationActionOptions::Foreground } else { UNNotificationActionOptions::empty() };
                UNNotificationAction::actionWithIdentifier_title_options(&NSString::from_str(id), &NSString::from_str(label), options)
            })
            .collect();
        let category = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
            &NSString::from_str(&identifier),
            &NSArray::from_retained_slice(&buttons),
            &NSArray::new(),
            UNNotificationCategoryOptions::empty(),
        );
        self.categories.insert(actions.to_vec(), (identifier.clone(), category));
        let all: Vec<Retained<UNNotificationCategory>> = self.categories.values().map(|(_, category)| category.clone()).collect();
        self.center.setNotificationCategories(&NSSet::from_retained_slice(&all));
        identifier
    }

    fn dismiss(&self, tag: &str) {
        let tags = NSArray::from_retained_slice(&[NSString::from_str(tag)]);
        self.center.removePendingNotificationRequestsWithIdentifiers(&tags);
        self.center.removeDeliveredNotificationsWithIdentifiers(&tags);
    }
}
