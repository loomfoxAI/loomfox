//! What the phone keeps between launches, in the Keychain, on this device only: its own key
//! pair, and once paired, the computers it trusts (each one's pinned key, name and addresses).

use std::net::SocketAddr;

use loomfox_link::Keys;
use loomfox_link::code::hex;
use security_framework::access_control::{ProtectionMode, SecAccessControl};
use security_framework::passwords::{PasswordOptions, delete_generic_password, generic_password, set_generic_password_options};
use serde::{Deserialize, Serialize};

const SERVICE: &str = "si.loomfox.mobile";
const KEYS: &str = "phone-key";
/// Where the first build kept its one computer.
const PAIRED: &str = "paired-computer";
const COMPUTERS: &str = "paired-computers";
const ALERTS: &str = "alerts";
const READ: &str = "read-marks";
const PLACE: &str = "company";

/// The computer this phone is paired with.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Paired {
    /// Its public key, hex: pinned like `known_hosts`.
    pub key: String,
    pub name: String,
    pub addrs: Vec<SocketAddr>,
}

/// The phone's key pair, made and kept the first time it is asked for.
pub fn keys() -> Result<Keys, String> {
    if let Some(private) = read(KEYS).and_then(|bytes| <[u8; 32]>::try_from(bytes.as_slice()).ok()) {
        let public = read(&format!("{KEYS}.public")).and_then(|bytes| <[u8; 32]>::try_from(bytes.as_slice()).ok());
        if let Some(public) = public {
            return Ok(Keys { private, public });
        }
    }
    let keys = Keys::generate()?;
    write(&format!("{KEYS}.public"), &keys.public)?;
    write(KEYS, &keys.private)?;
    Ok(keys)
}

/// The computers this phone is paired with, first paired first.
pub fn computers() -> Vec<Paired> {
    if let Some(all) = read(COMPUTERS).and_then(|bytes| serde_json::from_slice::<Vec<Paired>>(&bytes).ok()) {
        return all;
    }
    read(PAIRED).and_then(|bytes| serde_json::from_slice::<Paired>(&bytes).ok()).into_iter().collect()
}

/// Keeps computer `mac_key` (paired again, it replaces the one kept).
pub fn set_paired(mac_key: &[u8; 32], name: &str, addrs: &[SocketAddr]) -> Result<(), String> {
    let paired = Paired { key: hex(mac_key), name: name.into(), addrs: addrs.to_vec() };
    let mut all = computers();
    match all.iter_mut().find(|each| each.key == paired.key) {
        Some(kept) => *kept = paired,
        None => all.push(paired),
    }
    save(&all)
}

/// Forgets computer `key`, as after signing this phone out of it.
/// With the last one gone, the phone's key pair goes too: pairing again starts afresh.
pub fn forget(key: &str) -> Result<(), String> {
    let mut all = computers();
    all.retain(|each| each.key != key);
    save(&all)?;
    if all.is_empty() {
        for account in [KEYS.to_string(), format!("{KEYS}.public")] {
            match delete_generic_password(SERVICE, &account) {
                Ok(()) => {},
                // errSecItemNotFound: nothing kept.
                Err(error) if error.code() == -25300 => {},
                Err(error) => return Err(format!("The key pair stays in the Keychain: {error}")),
            }
        }
    }
    Ok(())
}

/// Whether you want an alert when a bot needs you. On unless turned off.
pub fn alerts_on() -> bool {
    read(ALERTS).is_none_or(|bytes| bytes != b"off")
}

pub fn set_alerts_on(on: bool) {
    if let Err(error) = write(ALERTS, if on { b"on" } else { b"off" }) {
        eprintln!("alerts: {error}");
    }
}

/// When you last read each channel and DM, by its key: the phone's own unread counts.
pub fn read_marks() -> std::collections::HashMap<String, u64> {
    read(READ).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub fn set_read_marks(marks: &std::collections::HashMap<String, u64>) {
    if let Ok(bytes) = serde_json::to_vec(marks)
        && let Err(error) = write(READ, &bytes)
    {
        eprintln!("read marks: {error}");
    }
}

/// The company Chats and Tasks show: its computer's key and the company's key.
pub fn place() -> Option<(String, String)> {
    read(PLACE).and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

pub fn set_place(computer: &str, company: &str) {
    if let Ok(bytes) = serde_json::to_vec(&(computer, company)) {
        let _ = write(PLACE, &bytes);
    }
}

fn save(all: &[Paired]) -> Result<(), String> {
    write(COMPUTERS, &serde_json::to_vec(all).map_err(|error| error.to_string())?)?;
    let _ = delete_generic_password(SERVICE, PAIRED);
    Ok(())
}

fn read(account: &str) -> Option<Vec<u8>> {
    generic_password(PasswordOptions::new_generic_password(SERVICE, account)).ok()
}

fn write(account: &str, bytes: &[u8]) -> Result<(), String> {
    let _ = delete_generic_password(SERVICE, account);
    let mut options = PasswordOptions::new_generic_password(SERVICE, account);
    // This device only, readable once unlocked after a restart: never in backups or on a new
    // phone, which must pair again.
    let access = SecAccessControl::create_with_protection(Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly), 0).map_err(|error| error.to_string())?;
    options.set_access_control(access);
    set_generic_password_options(bytes, options).map_err(|error| format!("The Keychain refused to keep the pairing: {error}"))
}
