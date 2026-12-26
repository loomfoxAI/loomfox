//! Keeping the computer from idle sleep while a bot is working, the way `caffeinate -i` does:
//! macOS an IOPMAssertion (PreventUserIdleSystemSleep), Windows `SetThreadExecutionState`
//! (ES_SYSTEM_REQUIRED, held by a thread of its own), Linux `systemd-inhibit --what=idle`, or
//! nothing where that is missing. The screen still sleeps and the lid still closes it.

/// Holds or lets go of the hold on idle sleep.
pub trait Inhibit: Send {
    /// Holds (`on`) or lets go; true when it holds after.
    fn set(&mut self, on: bool) -> bool;
}

/// Never holds (tests, and systems with no way to).
#[derive(Default)]
pub struct Never;

impl Inhibit for Never {
    fn set(&mut self, _on: bool) -> bool {
        false
    }
}

/// This system's way.
#[derive(Default)]
pub struct System {
    held: Option<sys::Held>,
}

impl Inhibit for System {
    fn set(&mut self, on: bool) -> bool {
        match (on, self.held.is_some()) {
            (true, false) => self.held = sys::hold(),
            (false, true) => self.held = None,
            _ => {},
        }
        self.held.is_some()
    }
}

/// What the hold says it is for, where the system shows it (`pmset -g assertions`).
#[cfg(not(windows))]
const WHY: &str = "Loomfox: a bot is working";

#[cfg(target_os = "macos")]
mod sys {
    use std::ffi::{CString, c_char, c_void};

    type CFStringRef = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(alloc: *const c_void, text: *const c_char, encoding: u32) -> CFStringRef;
        fn CFRelease(value: *const c_void);
    }
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(kind: CFStringRef, level: u32, name: CFStringRef, id: *mut u32) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }
    const UTF8: u32 = 0x0800_0100;
    const LEVEL_ON: u32 = 255;

    pub struct Held(u32);

    fn cf(text: &str) -> Option<CFStringRef> {
        let text = CString::new(text).ok()?;
        // SAFETY: a NUL-terminated UTF-8 string; the result is released by the caller.
        let made = unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8) };
        (!made.is_null()).then_some(made)
    }

    pub fn hold() -> Option<Held> {
        let kind = cf("PreventUserIdleSystemSleep")?;
        let Some(name) = cf(super::WHY) else {
            // SAFETY: made above, released once.
            unsafe { CFRelease(kind) };
            return None;
        };
        let mut id = 0u32;
        // SAFETY: two valid CFStrings and a place for the id; both strings released after.
        let made = unsafe { IOPMAssertionCreateWithName(kind, LEVEL_ON, name, &mut id) };
        // SAFETY: each made above, released once.
        unsafe {
            CFRelease(kind);
            CFRelease(name);
        }
        (made == 0).then_some(Held(id))
    }

    impl Drop for Held {
        fn drop(&mut self) {
            // SAFETY: an id IOPMAssertionCreateWithName gave, released once.
            unsafe { IOPMAssertionRelease(self.0) };
        }
    }
}

#[cfg(windows)]
mod sys {
    use std::sync::mpsc;

    use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

    /// The state belongs to the thread that set it, so a thread holds it until told to stop.
    pub struct Held(Option<mpsc::Sender<()>>);

    pub fn hold() -> Option<Held> {
        let (stop, stopped) = mpsc::channel::<()>();
        let (held, holding) = mpsc::channel::<bool>();
        std::thread::spawn(move || {
            // SAFETY: plain flags; the call only marks this thread's need.
            let ok = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) } != 0;
            let _ = held.send(ok);
            let _ = stopped.recv();
            // SAFETY: as above; clears this thread's need.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        });
        holding.recv().ok().filter(|ok| *ok).map(|_| Held(Some(stop)))
    }

    impl Drop for Held {
        fn drop(&mut self) {
            if let Some(stop) = self.0.take() {
                let _ = stop.send(());
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod sys {
    use std::process::{Child, Command, Stdio};

    /// `systemd-inhibit … sleep infinity`, ended to let go.
    pub struct Held(Child);

    pub fn hold() -> Option<Held> {
        let child = Command::new("systemd-inhibit")
            .args(["--what=idle", "--who=Loomfox", &format!("--why={}", super::WHY), "--mode=block", "sleep", "infinity"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        Some(Held(child))
    }

    impl Drop for Held {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn holds_and_lets_go_on_macos() {
        let listed = || String::from_utf8_lossy(&std::process::Command::new("/usr/bin/pmset").args(["-g", "assertions"]).output().unwrap().stdout).contains(WHY);
        let mut awake = System::default();
        assert!(awake.set(true));
        assert!(awake.set(true), "holding twice is holding once");
        assert!(listed(), "pmset lists the hold");
        assert!(!awake.set(false));
        assert!(!listed(), "and no longer once let go");
    }

    #[test]
    fn never_holds() {
        assert!(!Never.set(true));
    }
}
