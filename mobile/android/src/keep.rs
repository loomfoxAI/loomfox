//! What the phone keeps between launches, sealed by a Keystore key (Keep.java) in the
//! no-backup folder: its own Noise key pair, and the computers it trusts, each with the key it
//! pinned when it paired (like `known_hosts`), its name and the addresses to try. One phone can
//! pair with several computers, so they are a list.

use std::net::SocketAddr;

use loomfox_link::Keys;
use loomfox_link::code::{hex, unhex32};
use serde::{Deserialize, Serialize};

use crate::jvm;

const KEYS: &str = "phone-key";
const COMPUTERS: &str = "computers";

/// A computer this phone is paired with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Computer {
    /// Its public key, hex: pinned at pairing.
    pub key: String,
    pub name: String,
    /// The address that answered last comes first.
    pub addrs: Vec<SocketAddr>,
}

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
    let mut all = computers();
    match all.iter_mut().find(|kept| kept.key == computer.key) {
        Some(kept) => *kept = computer,
        None => all.push(computer),
    }
    save(&all)
}

/// Puts the address that answered first, so the next connection tries it first.
pub fn reached(key: &str, at: SocketAddr) {
    let mut all = computers();
    let Some(computer) = all.iter_mut().find(|kept| kept.key == key) else { return };
    if computer.addrs.first() == Some(&at) {
        return;
    }
    computer.addrs.retain(|addr| *addr != at);
    computer.addrs.insert(0, at);
    if let Err(error) = save(&all) {
        log::error!("keep: {error}");
    }
}

/// Forgets a computer: it signed this phone out, or you did.
pub fn forget(key: &str) -> Result<(), String> {
    let mut all = computers();
    all.retain(|kept| kept.key != key);
    save(&all)
}

impl Computer {
    /// The key the computer proves itself with.
    pub fn mac_key(&self) -> Option<[u8; 32]> {
        unhex32(&self.key)
    }
}

fn save(all: &[Computer]) -> Result<(), String> {
    jvm::keep_write(COMPUTERS, &serde_json::to_string(all).map_err(|error| error.to_string())?)
}
