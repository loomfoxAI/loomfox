//! One edit of a record (an approval) at a time, among the app, the session host and every
//! `loomfox` command, those bots run too: whoever holds the record's lock reads it, changes it and
//! writes it back, so no edit writes over another.
//!
//! The locks are a fixed set of files in Loomfox's state folder (`locks/`), never beside the
//! records in the company folder. They are only ever opened to read, which is enough to lock them:
//! a bot in a sandbox that can't write in that folder locks them too. The app and the session host
//! make them ahead ([`prepare`]), and nothing here deletes or replaces one.
//!
//! Two records can share a lock file, so a thread holds one lock at most: what an edit sets off
//! (mail, a hire, another record) comes after its lock is let go. The one exception is a last
//! lock ([`RecordLock::take_last`]): a file of its own, which may be taken while a record's lock
//! is held, and under which nothing else is taken, so no two threads can wait for each other.
//!
//! A record you change in an editor isn't locked: an edit of Loomfox's at that very moment can
//! still replace yours, or yours its.

use std::cell::Cell;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::platform::{self, RealPath};

/// How many lock files there are: enough that two busy companies rarely share one.
const FILES: u8 = 64;
/// How long an edit waits for another. One takes milliseconds, so past this its holder is stuck.
const WAIT: Duration = Duration::from_secs(5);
/// The same on the app's drawing thread ([`wait_briefly_on_this_thread`]), for all it edits in
/// [`CLICK`]: a click that changes ten records waits this long once, not ten times.
const BRIEF: Duration = Duration::from_millis(100);
const CLICK: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_millis(10);

thread_local! {
    /// On the app's drawing thread: since when, and how long it has waited of its [`BRIEF`].
    static WAITED: Cell<Option<(Option<Instant>, Duration)>> = const { Cell::new(None) };
    /// Whether this thread holds a lock.
    static HELD: Cell<bool> = const { Cell::new(false) };
    /// Whether this thread holds a last lock ([`RecordLock::take_last`]).
    static LAST: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// A test on this thread sees what a release build does with a lock taken where it may not be.
    static AS_RELEASE: Cell<bool> = const { Cell::new(false) };
}

/// A lock taken where it may not be (`it` is true) could wait for itself, or two threads for each
/// other: a mistake in the code, which debug builds stop on. Release builds go on, and the lock
/// is refused at once without waiting.
fn a_mistake(it: bool, said: &str) {
    #[cfg(test)]
    if AS_RELEASE.get() {
        return;
    }
    debug_assert!(!it, "{said}");
}

/// The records with a last lock ([`RecordLock::take_last`]), each its `locks/{name}.lock`.
const LAST_LOCKS: &[&str] = &["command-rules", "launch-servers", "program-rules"];

/// Edits on this thread give up after a tenth of a second between them, enough for another's
/// ordinary save: the app's window is drawn on it.
pub fn wait_briefly_on_this_thread() {
    WAITED.set(Some((None, Duration::ZERO)));
}

/// How long an edit on this thread may wait now.
fn may_wait() -> Duration {
    let Some((since, waited)) = WAITED.get() else { return WAIT };
    if since.is_some_and(|since| since.elapsed() < CLICK) {
        return BRIEF.saturating_sub(waited);
    }
    WAITED.set(Some((Some(Instant::now()), Duration::ZERO)));
    BRIEF
}

fn note_wait(wait: Duration) {
    if let Some((since, waited)) = WAITED.get() {
        WAITED.set(Some((since, waited + wait)));
    }
}

/// The lock on one record, until dropped.
#[derive(Debug)]
#[must_use = "the record is locked only while this is held"]
pub struct RecordLock {
    file: File,
    /// A last lock ([`RecordLock::take_last`]).
    last: bool,
}

impl RecordLock {
    /// Locks `record` (a file, or a folder of them edited as one), waiting for whoever holds it.
    /// An error says why it couldn't, `what` it was about ("An approval"), and then nothing may be
    /// written.
    pub fn take(record: &Path, what: &str) -> Result<Self, String> {
        // It could wait for itself, or two threads for each other: a mistake in the code.
        a_mistake(HELD.get() || LAST.get(), "this thread holds a record's lock already");
        let busy = || format!("{what} is being changed elsewhere in Loomfox, so nothing was saved. Try again.");
        if HELD.get() || LAST.get() {
            return Err(busy());
        }
        let path = lock_path(record)?;
        let failed = |error: std::io::Error| format!("Nothing was saved: {}: {error}", path.display());
        let started = Instant::now();
        let deadline = started + may_wait();
        loop {
            let file = open(&path).map_err(failed)?;
            match file.try_lock() {
                // Deleted or replaced before it was locked: a lock on nothing, so again.
                Ok(()) if platform::still_at(&file, &path).map_err(failed)? => {
                    HELD.set(true);
                    note_wait(started.elapsed());
                    return Ok(Self { file, last: false });
                },
                Ok(()) | Err(TryLockError::WouldBlock) => {},
                Err(TryLockError::Error(error)) => return Err(failed(error)),
            }
            if Instant::now() >= deadline {
                note_wait(started.elapsed());
                return Err(busy());
            }
            std::thread::sleep(RETRY);
        }
    }
}

impl RecordLock {
    /// Locks record `name` (one of [`LAST_LOCKS`]) with a lock file of its own, never one a record
    /// shares, waiting as [`take`](Self::take) does. It may be taken while this thread holds one
    /// record's lock; while it is held this thread takes no other.
    pub fn take_last(name: &str, what: &str) -> Result<Self, String> {
        debug_assert!(LAST_LOCKS.contains(&name), "{name} has no last lock");
        a_mistake(LAST.get(), "this thread holds a last lock already");
        let busy = || format!("{what} is being changed elsewhere in Loomfox, so nothing was saved. Try again.");
        if LAST.get() {
            return Err(busy());
        }
        let path = dir().ok_or("No folder for Loomfox's own settings: set HOME.")?.join(format!("{name}.lock"));
        let failed = |error: std::io::Error| format!("Nothing was saved: {}: {error}", path.display());
        let started = Instant::now();
        let deadline = started + may_wait();
        loop {
            let file = open(&path).map_err(failed)?;
            match file.try_lock() {
                Ok(()) if platform::still_at(&file, &path).map_err(failed)? => {
                    LAST.set(true);
                    note_wait(started.elapsed());
                    return Ok(Self { file, last: true });
                },
                Ok(()) | Err(TryLockError::WouldBlock) => {},
                Err(TryLockError::Error(error)) => return Err(failed(error)),
            }
            if Instant::now() >= deadline {
                note_wait(started.elapsed());
                return Err(busy());
            }
            std::thread::sleep(RETRY);
        }
    }
}

impl RecordLock {
    /// The lock if nobody has it right now, without waiting, and without counting towards a
    /// click's wait: for tidying that can as well happen next time.
    pub fn try_take(record: &Path) -> Option<Self> {
        if HELD.get() || LAST.get() {
            return None;
        }
        let path = lock_path(record).ok()?;
        let file = open(&path).ok()?;
        match file.try_lock() {
            Ok(()) if platform::still_at(&file, &path).unwrap_or(false) => {
                HELD.set(true);
                Some(Self { file, last: false })
            },
            _ => None,
        }
    }
}

impl Drop for RecordLock {
    fn drop(&mut self) {
        if self.last {
            LAST.set(false);
        } else {
            HELD.set(false);
        }
        // Said, not left to closing it: a program being started may hold a copy for a moment.
        let _ = self.file.unlock();
    }
}

/// Makes the lock files that aren't there yet, so a bot in a sandbox finds them. One that can't be
/// made is said by the edit that needs it.
pub fn prepare() {
    if let Some(dir) = dir() {
        for n in 0..FILES {
            let _ = make(&file(&dir, n));
        }
        for name in LAST_LOCKS {
            let _ = make(&dir.join(format!("{name}.lock")));
        }
    }
}

fn dir() -> Option<PathBuf> {
    crate::git::state_file("locks")
}

fn file(dir: &Path, n: u8) -> PathBuf {
    dir.join(format!("{n:02}.lock"))
}

fn make(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap_or(path))?;
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}

/// Opens the lock file, to read only; made first if there is none.
fn open(path: &Path) -> std::io::Result<File> {
    match platform::open_any(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            make(path)?;
            platform::open_any(path)
        },
        opened => opened,
    }
}

/// The lock file for `record`, by the hash of its real path: its folder's, and its own name (the
/// file itself is replaced at each edit).
fn lock_path(record: &Path) -> Result<PathBuf, String> {
    use sha2::Digest;
    let folder = record.parent().and_then(|folder| folder.real_path().ok()).ok_or_else(|| format!("{}: its folder is gone.", record.display()))?;
    let key = folder.join(record.file_name().unwrap_or_default());
    let hash = sha2::Sha256::digest(key.to_string_lossy().as_bytes());
    let dir = dir().ok_or("No folder for Loomfox's own settings: set HOME.")?;
    Ok(file(&dir, hash[0] % FILES))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_record_has_one_lock_however_it_is_reached() {
        let dir = tempfile::tempdir().unwrap();
        // Its own locks: tests running beside it share none of them.
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        // Names enough that sharing a file by chance can't pass for the same path.
        for n in 0..12 {
            let folder = dir.path().join(format!("Co{n}"));
            std::fs::create_dir(&folder).unwrap();
            let path = lock_path(&folder.join("approvals")).unwrap();
            assert_eq!(path, lock_path(&folder.join(format!("../Co{n}/approvals"))).unwrap());
            // Where names differ only by case (macOS, Windows), a path typed in another case too.
            if dir.path().join(format!("co{n}")).exists() {
                assert_eq!(path, lock_path(&dir.path().join(format!("co{n}/approvals"))).unwrap());
            }
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&folder, dir.path().join(format!("link{n}"))).unwrap();
                assert_eq!(path, lock_path(&dir.path().join(format!("link{n}/approvals"))).unwrap());
            }
        }
    }

    #[test]
    fn tidying_tries_once_and_leaves_a_click_its_whole_wait() {
        let dir = tempfile::tempdir().unwrap();
        // Its own locks: tests running beside it share none of them.
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let record = dir.path().join("1-a.md");
        let held = open(&lock_path(&record).unwrap()).unwrap();
        held.lock().unwrap();
        wait_briefly_on_this_thread();
        let started = Instant::now();
        assert!(RecordLock::try_take(&record).is_none());
        assert!(started.elapsed() < RETRY * 5, "{:?}", started.elapsed());
        // The click after it still waits its whole tenth of a second.
        let started = Instant::now();
        RecordLock::take(&record, "An approval").unwrap_err();
        assert!(started.elapsed() >= BRIEF, "{:?}", started.elapsed());
        held.unlock().unwrap();
        drop(held);
        let taken = RecordLock::try_take(&record).expect("free");
        assert!(RecordLock::try_take(&record).is_none(), "this thread holds it");
        drop(taken);
        assert!(RecordLock::try_take(&record).is_some());
    }

    #[test]
    fn a_lock_held_too_long_is_an_error_and_one_let_go_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        // Its own locks: tests running beside it share none of them.
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let record = dir.path().join("1-a.md");
        let held = open(&lock_path(&record).unwrap()).unwrap();
        held.lock().unwrap();
        wait_briefly_on_this_thread();
        let started = Instant::now();
        let refused = RecordLock::take(&record, "An approval").unwrap_err();
        assert_eq!(refused, "An approval is being changed elsewhere in Loomfox, so nothing was saved. Try again.");
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        // The other records of one click don't wait again.
        let again = Instant::now();
        for _ in 0..20 {
            assert!(RecordLock::take(&record, "An approval").is_err());
        }
        assert!(started.elapsed() > CLICK || again.elapsed() < Duration::from_millis(500), "{:?}", again.elapsed());
        // Said, as `RecordLock` says it: a program another test starts may hold a copy of the
        // file for a moment after it is closed.
        held.unlock().unwrap();
        drop(held);
        drop(RecordLock::take(&record, "An approval").unwrap());
        drop(RecordLock::take(&record, "An approval").unwrap());
    }

    #[test]
    fn a_last_lock_is_taken_under_a_records_and_held_for_one_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        // Its own locks: tests running beside it share none of them.
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let record = RecordLock::take(&dir.path().join("1-a.md"), "An approval").unwrap();
        let last = RecordLock::take_last("command-rules", "Always allow").unwrap();
        let state = dir.path().join("state");
        let other = std::thread::spawn(move || {
            crate::git::use_trust_file_on_this_thread(state.join("trusted-repos.toml"));
            wait_briefly_on_this_thread();
            RecordLock::take_last("command-rules", "Always allow").unwrap_err()
        });
        assert_eq!(other.join().unwrap(), "Always allow is being changed elsewhere in Loomfox, so nothing was saved. Try again.");
        drop(last);
        drop(record);
        // Let go, both may be taken again, in either order.
        let last = RecordLock::take_last("command-rules", "Always allow").unwrap();
        drop(last);
        drop(RecordLock::take(&dir.path().join("1-a.md"), "An approval").unwrap());
    }

    #[test]
    fn in_a_release_build_a_lock_under_a_last_lock_is_refused_at_once() {
        let dir = tempfile::tempdir().unwrap();
        // Its own locks: tests running beside it share none of them.
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        AS_RELEASE.set(true);
        let busy = "Always allow is being changed elsewhere in Loomfox, so nothing was saved. Try again.";
        let last = RecordLock::take_last("command-rules", "Always allow").unwrap();
        let started = Instant::now();
        assert_eq!(RecordLock::take(&dir.path().join("1-a.md"), "Always allow").unwrap_err(), busy);
        assert_eq!(RecordLock::take_last("command-rules", "Always allow").unwrap_err(), busy);
        assert!(RecordLock::try_take(&dir.path().join("1-a.md")).is_none());
        // Refused, not waited for: a wait would be the whole WAIT.
        assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());
        drop(last);
        // The last lock was kept until let go, and nothing else was left held.
        drop(RecordLock::take(&dir.path().join("1-a.md"), "An approval").unwrap());
        drop(RecordLock::take_last("command-rules", "Always allow").unwrap());
        AS_RELEASE.set(false);
    }

    #[test]
    #[should_panic(expected = "holds a record's lock already")]
    fn an_edit_under_a_last_lock_is_a_mistake() {
        let dir = tempfile::tempdir().unwrap();
        // Its own locks: tests running beside it share none of them.
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let _last = RecordLock::take_last("command-rules", "Always allow").unwrap();
        let _ = RecordLock::take(&dir.path().join("1-a.md"), "An approval");
    }

    #[test]
    #[should_panic(expected = "holds a record's lock already")]
    fn an_edit_inside_another_is_a_mistake() {
        let dir = tempfile::tempdir().unwrap();
        // Its own locks: tests running beside it share none of them.
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let record = dir.path().join("1-a.md");
        let _held = RecordLock::take(&record, "An approval").unwrap();
        let _ = RecordLock::take(&dir.path().join("2-b.md"), "An approval");
    }

    /// On every system: a file opened only to read is locked for one at a time, and one put in its
    /// place is locked instead.
    #[test]
    fn a_file_opened_to_read_is_enough_to_lock() {
        let dir = tempfile::tempdir().unwrap();
        // Its own locks: tests running beside it share none of them.
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        prepare();
        let path = lock_path(&dir.path().join("1-a.md")).unwrap();
        let held = platform::open_any(&path).unwrap();
        held.lock().unwrap();
        assert!(matches!(platform::open_any(&path).unwrap().try_lock(), Err(TryLockError::WouldBlock)));
        held.unlock().unwrap();
        platform::open_any(&path).unwrap().try_lock().unwrap();
        assert!(platform::still_at(&held, &path).unwrap());
        std::fs::rename(&path, path.with_extension("old")).unwrap();
        assert!(!platform::still_at(&held, &path).unwrap());
        drop(RecordLock::take(&dir.path().join("1-a.md"), "An approval").unwrap());
    }

    /// As in a bot's sandbox: nothing can be made in the state folder, or written there.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cant_be_written_locks_with_the_files_there_and_refuses_without() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        // Its own locks: tests running beside it share none of them.
        crate::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let record = dir.path().join("1-a.md");
        prepare();
        let path = lock_path(&record).unwrap();
        let folder = path.parent().unwrap().to_path_buf();
        let allow = |path: &Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        allow(&path, 0o400);
        allow(&folder, 0o500);
        let taken = RecordLock::take(&record, "An approval");
        assert!(taken.is_ok() && open(&path).unwrap().try_lock().is_err());
        drop(taken);
        allow(&folder, 0o700);
        std::fs::remove_file(&path).unwrap();
        allow(&folder, 0o500);
        let refused = RecordLock::take(&record, "An approval");
        allow(&folder, 0o700);
        // Root is refused nothing.
        if unsafe { libc::geteuid() } != 0 {
            assert!(refused.is_err_and(|why| why.starts_with("Nothing was saved")));
        }
    }
}
