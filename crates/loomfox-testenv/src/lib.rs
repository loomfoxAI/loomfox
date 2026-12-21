//! Gives a test binary a home folder of its own, before any of its tests run. Loomfox's code finds
//! your Claude settings, its state folder (launch records, the `claude` and `codex` wrappers), its
//! session host and `~/loomfox` from the environment, so a test calling it in process would
//! otherwise read and write yours.
//!
//! A test binary gets it by calling [`assert_isolated`] in a test, which also links this crate in;
//! a test here fails when one doesn't. When the binary ends, it fails if the wrappers or launch
//! records under the real home folder gained anything from a test.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// What else points at real folders. Every `LOOMFOX_*` variable goes too: with none set, all of
/// Loomfox's folders are under the home folder.
const CLEARED: [&str; 5] = ["CLAUDE_CONFIG_DIR", "CODEX_HOME", "ZDOTDIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME"];

/// In the real state folder: the files tests have written there.
const WATCHED: [&str; 4] = ["shims/claude", "shims/codex", "launch-dirs.json", "launch-bots.json"];

struct Real {
    homes: Vec<PathBuf>,
    states: Vec<PathBuf>,
    /// What [`traces`] found before any test ran.
    before: BTreeSet<String>,
}

static REAL: OnceLock<Real> = OnceLock::new();

/// This process's home folder.
fn home() -> PathBuf {
    std::env::temp_dir().join(format!("loomfox-test-home-{}", std::process::id()))
}

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

#[ctor::ctor(unsafe)]
fn isolate() {
    let homes: Vec<PathBuf> = [var("HOME"), var("USERPROFILE")].into_iter().flatten().collect();
    let mut states: Vec<PathBuf> = homes.iter().map(|home| home.join("Library/Application Support/Loomfox")).collect();
    states.extend(var("LOCALAPPDATA").map(|local| local.join("Loomfox")));
    states.extend(var("LOOMFOX_STATE_DIR"));
    let before = traces(&states, &marks());
    let _ = REAL.set(Real { homes, states, before });

    let home = home();
    // One left by an earlier process of this number.
    let _ = std::fs::remove_dir_all(&home);
    // Stops here rather than run the tests on the real home folder.
    if let Err(error) = std::fs::create_dir_all(&home) {
        eprintln!("loomfox-testenv: {}: {error}", home.display());
        std::process::abort();
    }
    let cleared: Vec<_> = std::env::vars_os().map(|(name, _)| name).filter(|name| name.to_string_lossy().starts_with("LOOMFOX_")).collect();
    // SAFETY: before main, so no other thread reads the environment.
    unsafe {
        for name in cleared {
            std::env::remove_var(name);
        }
        for name in CLEARED {
            std::env::remove_var(name);
        }
        std::env::set_var("HOME", &home);
        std::env::set_var("USERPROFILE", &home);
        // Where Windows keeps an app's state.
        std::env::set_var("LOCALAPPDATA", home.join("AppData"));
        atexit(finish);
    }
}

unsafe extern "C" {
    fn atexit(run: extern "C" fn()) -> std::ffi::c_int;
    fn _exit(code: std::ffi::c_int) -> !;
}

extern "C" fn finish() {
    let _ = std::fs::remove_dir_all(home());
    let Some(real) = REAL.get() else { return };
    let new = traces(&real.states, &marks()).difference(&real.before).count();
    if new > 0 {
        // What was written isn't printed: it is in the user's own files.
        eprintln!("loomfox-testenv: a test wrote to the real Loomfox state folder ({new} new entries in {}).", WATCHED.join(", "));
        // SAFETY: ends the process at once; `exit` can't be called while exiting.
        unsafe { _exit(1) }
    }
}

/// What only a test's writing names: the temporary folder and the build folder this ran from.
fn marks() -> Vec<String> {
    let build = std::env::current_exe().ok().and_then(|exe| exe.ancestors().find(|dir| dir.join("CACHEDIR.TAG").is_file()).map(Path::to_path_buf));
    let mut marks = Vec::new();
    for dir in [Some(std::env::temp_dir()), build].into_iter().flatten() {
        let dir = dir.to_string_lossy().trim_end_matches(['/', '\\']).to_string();
        // As JSON writes a Windows path.
        marks.push(dir.replace('\\', "\\\\"));
        marks.push(dir);
    }
    marks
}

/// Whether `text` names a test's folder: one of `marks`, or a path in `/tmp`, where the tests with
/// a session host keep it (a socket's path must be short).
fn from_a_test(text: &str, marks: &[String]) -> bool {
    text.starts_with("/tmp/") || text.starts_with("/private/tmp/") || marks.iter().any(|mark| text.contains(mark.as_str()))
}

/// The quoted texts in the [`WATCHED`] files of `states` that are [`from_a_test`]. Only these
/// count, so the Loomfox you use may write there while tests run.
fn traces(states: &[PathBuf], marks: &[String]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for file in states.iter().flat_map(|state| WATCHED.map(|name| state.join(name))) {
        let text = std::fs::read(&file).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
        found.extend(text.split(['"', '\'']).filter(|part| from_a_test(part, marks)).map(|part| format!("{}: {part}", file.display())));
    }
    found
}

/// Fails unless this process's home folder is a temporary one.
pub fn assert_isolated() {
    let real = REAL.get().expect("isolated before main");
    let home = var("HOME").expect("a home folder");
    assert!(home.starts_with(std::env::temp_dir()), "the home folder is not a temporary one");
    assert!(!real.homes.contains(&home), "the home folder is the real one");
}

/// Fails unless each folder Loomfox's code found is a temporary one. `None`, for no such folder,
/// passes.
pub fn assert_temporary<const N: usize>(folders: [Option<PathBuf>; N]) {
    assert_isolated();
    for (at, folder) in folders.into_iter().enumerate() {
        // The path isn't printed: it would be the user's own.
        assert!(folder.is_none_or(|folder| folder.starts_with(std::env::temp_dir())), "folder {at} is not a temporary one");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_process_has_a_home_of_its_own() {
        assert_isolated();
        assert_eq!(var("HOME"), Some(home()));
        assert!(home().is_dir());
        assert!(CLEARED.iter().all(|name| std::env::var_os(name).is_none()));
        assert!(!std::env::vars_os().any(|(name, _)| name.to_string_lossy().starts_with("LOOMFOX_")));
    }

    #[test]
    fn only_what_a_test_wrote_counts() {
        let state = home().join("a-state-folder");
        std::fs::create_dir_all(state.join("shims")).unwrap();
        let states = [state.clone()];
        let marks = ["/build/x".to_string()];
        std::fs::write(state.join("launch-dirs.json"), r#"{"/Users/you/a.jsonl":"/Users/you/site"}"#).unwrap();
        assert!(traces(&states, &marks).is_empty(), "your own launches");
        std::fs::write(state.join("launch-dirs.json"), r#"{"/tmp/lfdAb1/a.jsonl":"/private/tmp/lfdAb1/site"}"#).unwrap();
        assert_eq!(traces(&states, &marks).len(), 2, "a host test's folder");
        std::fs::write(state.join("shims/claude"), "exec '/build/x/debug/loomfox' shim claude \"$@\"").unwrap();
        assert_eq!(traces(&states, &marks).len(), 3);
    }

    /// Every test binary of the workspace links this crate, so a new one can't run on your home.
    #[test]
    fn every_test_binary_is_isolated() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut crates: Vec<PathBuf> = std::fs::read_dir(root.join("crates")).unwrap().map(|entry| entry.unwrap().path()).collect();
        crates.push(root.join("app"));
        let mut roots = Vec::new();
        for krate in crates.iter().filter(|krate| !krate.ends_with("loomfox-testenv")) {
            roots.extend(["src/lib.rs", "src/main.rs"].map(|file| krate.join(file)));
            for dir in ["src/bin", "tests"] {
                roots.extend(std::fs::read_dir(krate.join(dir)).into_iter().flatten().map(|entry| entry.unwrap().path()).filter(|file| file.extension().is_some_and(|kind| kind == "rs")));
            }
        }
        roots.retain(|file| file.is_file());
        assert!(roots.len() >= 11, "found only {}", roots.len());
        for file in roots {
            assert!(std::fs::read_to_string(&file).unwrap().contains("loomfox_testenv::assert_"), "{} needs a test calling loomfox_testenv::assert_isolated()", file.display());
        }
    }
}
