//! Gives a test binary a home folder of its own, before any of its tests run. Loomfox's code finds
//! your Claude settings, its state folder (launch records, the `claude` and `codex` wrappers) and
//! its session host from the environment, so a test calling it in process would otherwise read
//! and write yours.
//!
//! A test binary gets it by calling [`assert_isolated`] in a test, which also links this crate in.

use std::path::{Path, PathBuf};

/// What else points at real folders, or says the tests run inside a Loomfox session.
const CLEARED: [&str; 16] = [
    "LOOMFOX_STATE_DIR",
    "LOOMFOX_ROOT",
    "LOOMFOX_HOST_DIR",
    "LOOMFOX_SKILLS_HOME",
    "LOOMFOX_BIN_DIR",
    "LOOMFOX_COMPANY",
    "LOOMFOX_FOX",
    "LOOMFOX_TASK",
    "LOOMFOX_SESSION",
    "LOOMFOX_HOOKED",
    "LOOMFOX_SHIMS",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "ZDOTDIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

/// This process's home folder.
fn home() -> PathBuf {
    std::env::temp_dir().join(format!("loomfox-test-home-{}", std::process::id()))
}

#[ctor::ctor(unsafe)]
fn isolate() {
    let home = home();
    // One left by an earlier process of this number.
    let _ = std::fs::remove_dir_all(&home);
    // Stops here rather than run the tests on the real home folder.
    if let Err(error) = std::fs::create_dir_all(&home) {
        eprintln!("loomfox-testenv: {}: {error}", home.display());
        std::process::abort();
    }
    // SAFETY: before main, so no other thread reads the environment.
    unsafe {
        std::env::set_var("HOME", &home);
        // Where Windows keeps an app's state.
        std::env::set_var("LOCALAPPDATA", home.join("AppData"));
        for name in CLEARED {
            std::env::remove_var(name);
        }
        atexit(clean);
    }
}

unsafe extern "C" {
    fn atexit(run: extern "C" fn()) -> std::ffi::c_int;
}

extern "C" fn clean() {
    let _ = std::fs::remove_dir_all(home());
}

/// Fails unless this process's home folder is its own.
pub fn assert_isolated() {
    assert_eq!(std::env::var_os("HOME").as_deref().map(Path::new), Some(home().as_path()));
    assert!(home().is_dir());
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_test_process_has_a_home_of_its_own() {
        super::assert_isolated();
        for name in super::CLEARED {
            assert!(std::env::var_os(name).is_none(), "{name}");
        }
    }
}
