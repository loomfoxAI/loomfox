//! Sign out and Remove all phones while the phone helper is in use, failing closed: the shared
//! store (`authorized_phones`, `mac_key`) changes first, in the app's own process, and only then
//! is the helper asked to cut the links it holds. A helper that hangs or is gone can never keep a
//! phone the person removed: its listener rereads the store at every handshake and every request,
//! and its keeper cuts links of phones no longer listed. A helper that doesn't answer Remove all
//! phones is stopped, so no listener keeps the old key.

use crate::store::Store;

use super::control::Client;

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
    /// It didn't answer (why), so its service was stopped.
    Stopped(String),
    /// It didn't answer, and stopping it failed too: a listener may still hold the old key.
    Stuck { asked: String, stopped: String },
}

/// What became of Remove all phones.
#[derive(Debug, PartialEq, Eq)]
pub struct Reset {
    pub store: Result<(), String>,
    pub helper: HelperReset,
}

/// Remove all phones: `store` is reset first, then the helper is asked to drop its listener and
/// key. When it doesn't answer, `stop` stops its service, and the store is reset once more: a
/// pairing the helper had under way when it hung can't see this process's reset, and may have
/// written a phone back before it stopped.
pub fn reset(store: &Store, client: &Client, stop: impl FnOnce() -> Result<(), String>) -> Reset {
    // Its result is settled below: by the helper's own reset of the same files, or by the second.
    let _ = store.reset();
    let helper = match client.reset() {
        Ok(()) => HelperReset::Done,
        Err(asked) => match stop() {
            Ok(()) => HelperReset::Stopped(asked),
            Err(stopped) => HelperReset::Stuck { asked, stopped },
        },
    };
    let store = match helper {
        // It answered only once its own reset of the same files was done.
        HelperReset::Done => Ok(()),
        // After the helper stopped (or failed to): a phone it wrote back meanwhile goes too.
        _ => store.reset(),
    };
    Reset { store, helper }
}
