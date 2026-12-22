//! What the phone keeps between launches, in the Keychain, on this device only: its own key
//! pair, and once paired, the computer it trusts (its pinned key, name and addresses).

use std::net::SocketAddr;

use loomfox_link::Keys;
use loomfox_link::code::hex;
use security_framework::access_control::{ProtectionMode, SecAccessControl};
use security_framework::passwords::{PasswordOptions, delete_generic_password, generic_password, set_generic_password_options};
use serde::{Deserialize, Serialize};

const SERVICE: &str = "si.loomfox.mobile";
const KEYS: &str = "phone-key";
const PAIRED: &str = "paired-computer";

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

pub fn paired() -> Option<Paired> {
    read(PAIRED).and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

pub fn set_paired(mac_key: &[u8; 32], name: &str, addrs: &[SocketAddr]) -> Result<(), String> {
    let paired = Paired { key: hex(mac_key), name: name.into(), addrs: addrs.to_vec() };
    write(PAIRED, &serde_json::to_vec(&paired).map_err(|error| error.to_string())?)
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
