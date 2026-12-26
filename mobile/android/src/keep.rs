//! What the phone keeps between launches, sealed by a Keystore key (Keep.java) in the
//! no-backup folder: its own Noise key pair, and the computers it trusts, each with the key it
//! pinned when it paired (like `known_hosts`), its name and the routes to try (addresses and
//! MagicDNS names, the one that answered last first). One phone can pair with several
//! computers, so they are a list.

use std::sync::Mutex;

use loomfox_link::code::{hex, unhex32};
use loomfox_link::{Keys, Route};
use serde::{Deserialize, Serialize};

use crate::jvm;

const KEYS: &str = "phone-key";
const COMPUTERS: &str = "computers";

/// A computer this phone is paired with, kept as both phone apps keep it: a pairing kept by an
/// older build (addresses only, no names) still loads.
pub use loomfox_link::Paired as Computer;

/// Held while the computers kept are read and written again: pairing, each computer's link
/// thread and signing out all change them.
static COMPUTERS_LOCK: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize)]
struct KeptKeys {
    private: String,
    public: String,
}

/// The phone's key pair, made and kept the first time it is asked for.
pub fn keys() -> Result<Keys, String> {
    if let Some(kept) = jvm::keep_read(KEYS).and_then(|text| serde_json::from_str::<KeptKeys>(&text).ok())
        && let (Some(private), Some(public)) = (unhex32(&kept.private), unhex32(&kept.public))
    {
        return Ok(Keys { private, public });
    }
    let keys = Keys::generate()?;
    let kept = KeptKeys { private: hex(&keys.private), public: hex(&keys.public) };
    jvm::keep_write(KEYS, &serde_json::to_string(&kept).map_err(|error| error.to_string())?)?;
    Ok(keys)
}

/// The computers this phone is paired with, in the order they were paired.
pub fn computers() -> Vec<Computer> {
    jvm::keep_read(COMPUTERS).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Adds a computer, or updates it when the phone paired with it before.
pub fn add_computer(computer: Computer) -> Result<(), String> {
    let _lock = COMPUTERS_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
    let mut all = computers();
    match all.iter_mut().find(|kept| kept.key == computer.key) {
        Some(kept) => *kept = computer,
        None => all.push(computer),
    }
    save(&all)
}

/// Keeps `routes` for computer `key`, the first (the one that answered last) tried first next
/// time. A computer forgotten meanwhile stays forgotten.
pub fn set_routes(key: &str, routes: &[Route]) {
    let _lock = COMPUTERS_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
    let mut all = computers();
    let Some(computer) = all.iter_mut().find(|kept| kept.key == key) else { return };
    let before = computer.clone();
    computer.set_routes(routes);
    if *computer != before
        && let Err(error) = save(&all)
    {
        log::error!("keep: {error}");
    }
}

/// Forgets a computer: it signed this phone out, or you did.
pub fn forget(key: &str) -> Result<(), String> {
    let _lock = COMPUTERS_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
    let mut all = computers();
    all.retain(|kept| kept.key != key);
    save(&all)
}

fn save(all: &[Computer]) -> Result<(), String> {
    jvm::keep_write(COMPUTERS, &serde_json::to_string(all).map_err(|error| error.to_string())?)
}
