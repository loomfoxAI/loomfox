//! Sign out and Remove all phones while the phone helper is in use, failing closed: the shared
//! store (`authorized_phones`, `mac_key`) changes first, in the app's own process, and only then
//! is the helper asked to cut the links it holds. A helper that hangs or is gone can never keep a
//! phone the person removed: its listener rereads the store at every handshake and every request,
//! and its keeper cuts links of phones no longer listed (never writing the store). A helper that
//! doesn't answer Remove all phones, or fails it, is stopped, and counts as stopped only once it
//! has let go of the phone listener's lock, so no listener keeps the old key.

use std::path::Path;
use std::time::{Duration, Instant};

use loomfox_host::local_socket;

use crate::listen;
use crate::store::Store;

use super::Paths;
use super::control::{Client, Unanswered};
use super::unit::{Runner, Unit};

/// What became of a sign-out.
#[derive(Debug, PartialEq, Eq)]
pub struct SignedOut {
    /// Ok(true): it was paired and is gone; Ok(false): it wasn't paired. Err: it is still in the
    /// list (why). A change that removed the phone but then failed to flush or to forget its push
    /// token says so in `warning` instead.
    pub removed: Result<bool, String>,
    pub warning: Option<String>,
    /// Why the helper didn't cut its links, if it didn't. The phone is removed all the same: the
    /// helper refuses it at its next request and cuts it at its next look at the list.
    pub helper: Option<String>,
}

/// Signs the phone with `key` (hex) out of `store`, then asks the helper to cut its links.
pub fn sign_out(store: &Store, client: &Client, key: &str) -> SignedOut {
    let stored = store.remove(key);
    // Asked whatever the store said: the helper cuts live links even for a key already gone, and
    // its own removal may succeed where this one failed.
    let asked = client.sign_out(key);
    let still_listed = || store.list().map(|phones| phones.iter().any(|phone| phone.key == key));
    let (removed, warning) = match (&stored, &asked) {
        (Ok(removed), Ok(theirs)) => (Ok(*removed || *theirs), None),
        (Ok(removed), Err(_)) => (Ok(*removed), None),
        // remove() also fails after the line is gone (the folder's flush, the push token): only
        // a key still in the list counts as not removed.
        // The helper removed it: its answer covers a failure here.
        (Err(_), Ok(true)) => (Ok(true), None),
        (Err(error), _) => match still_listed() {
            Ok(false) => (Ok(true), Some(error.clone())),
            Ok(true) => (Err(error.clone()), None),
            Err(read) => (Err(format!("{error} ({read})")), None),
        },
    };
    SignedOut { removed, warning, helper: asked.err() }
}

/// What the helper did about Remove all phones.
#[derive(Debug, PartialEq, Eq)]
pub enum HelperReset {
    /// It answered: its listener and its old key are gone.
    Done,
    /// It didn't answer, or answered with an error (why), so its service was stopped, and it is
    /// gone: nothing holds the phone listener's lock any more.
    Stopped(Unanswered),
    /// The same, but stopping it failed, or it still holds the listener after the stop: a
    /// listener may still have the old key.
    Stuck { asked: Unanswered, stopped: String },
}

/// What became of Remove all phones.
#[derive(Debug, PartialEq, Eq)]
pub struct Reset {
    pub store: Result<(), String>,
    pub helper: HelperReset,
}

/// How long Remove all phones waits for a stopped helper to let go of the listener.
pub const GONE_WITHIN: Duration = Duration::from_secs(5);

/// Remove all phones: `store` is reset first, then the helper is asked to drop its listener and
/// key. When it doesn't (no answer, or an error), `stop` stops its service, and only once nothing
/// holds `phone-listener.lock` (within `wait`) is the store reset once more and the helper counted
/// as stopped: a pairing the helper had under way can't see this process's reset, and may have
/// written a phone back before it stopped. A stop that "worked" while the lock is still held is
/// [`HelperReset::Stuck`].
pub fn reset(store: &Store, client: &Client, stop: impl FnOnce() -> Result<(), String>, wait: Duration) -> Reset {
    let first = store.reset();
    let helper = match client.reset_or_why() {
        Ok(()) => HelperReset::Done,
        Err(asked) => match stop().and_then(|()| listener_gone(store, wait)) {
            Ok(()) => HelperReset::Stopped(asked),
            Err(stopped) => HelperReset::Stuck { asked, stopped },
        },
    };
    let store = match helper {
        // It answered only once its own reset of the same files was done.
        HelperReset::Done => Ok(()),
        // After the helper is gone: a phone it wrote back meanwhile goes too.
        HelperReset::Stopped(_) => store.reset(),
        HelperReset::Stuck { .. } => first,
    };
    Reset { store, helper }
}

/// Waits up to `wait` until nothing holds the phone listener's lock in `store`'s state folder
/// (a store in memory has none). The lock is let go at once.
fn listener_gone(store: &Store, wait: Duration) -> Result<(), String> {
    let Some(lock) = store.dir().and_then(Path::parent).map(|state| state.join(listen::LOCK_FILE)) else { return Ok(()) };
    let deadline = Instant::now() + wait;
    loop {
        match local_socket::try_lock(&lock) {
            Ok(Some(held)) => {
                drop(held);
                return Ok(());
            },
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Ok(None) => return Err("The phone helper still holds the phone listener after it was stopped.".into()),
            Err(error) => return Err(format!("{}: {error}", lock.display())),
        }
    }
}

/// Turns a helper that has to be gone off: its record says off first (the app takes the phones
/// back), then its service is stopped, every step of it required ([`Unit::stop`]).
pub fn stop(unit: &Unit, runner: &dyn Runner, paths: &Paths) -> Result<(), String> {
    let mut record = super::record(paths).ok_or("The phone helper isn't installed.")?;
    record.on = false;
    super::write_record(paths, &record)?;
    unit.stop(runner)
}
