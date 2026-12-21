//! What the bridge keeps: the Mac's static key and the phones paired with it, together in ONE
//! place ([`Vault`]) and never in a plain file. On a Mac signed with a Developer ID that is one
//! Keychain item the app makes for itself ([`crate::keychain`]); elsewhere (an unsigned build,
//! tests, screenshot runs) it is memory, gone when the app quits.
//!
//! With no copy on disk there is nothing to put back: signing a phone out rewrites the item,
//! and an older list can't return.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

/// What Settings › Phones says when the item isn't one Loomfox made for itself.
pub const TAMPERED: &str = "Phone pairing is turned off because its Keychain item was changed by another app. Remove all phones to reset.";

/// What a [`Vault`] holds now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Read {
    /// Nothing yet: made on first use.
    #[default]
    Missing,
    /// Something Loomfox didn't make for itself (another program made it or can read it).
    Tampered,
    Kept(Vec<u8>),
}

/// Where the bridge keeps its one record.
pub trait Vault: Send + Sync {
    fn read(&self) -> Result<Read, String>;
    /// Replaces the record, making it (trusting this app alone) if there is none. Refused when
    /// the record is [`Read::Tampered`].
    fn write(&self, data: &[u8]) -> Result<(), String>;
    /// Removes the record, tampered or not: every phone is signed out and the Mac gets a new key.
    fn reset(&self) -> Result<(), String>;
}

/// A record held in memory: unsigned builds, tests and screenshot runs.
#[derive(Default)]
pub struct MemoryVault {
    kept: Mutex<Read>,
}

impl MemoryVault {
    /// Tests: what another program left in the Keychain.
    #[doc(hidden)]
    pub fn holding(read: Read) -> Self {
        Self { kept: Mutex::new(read) }
    }
}

impl Vault for MemoryVault {
    fn read(&self) -> Result<Read, String> {
        Ok(self.kept.lock().unwrap_or_else(|poison| poison.into_inner()).clone())
    }

    fn write(&self, data: &[u8]) -> Result<(), String> {
        let mut kept = self.kept.lock().unwrap_or_else(|poison| poison.into_inner());
        if *kept == Read::Tampered {
            return Err(TAMPERED.into());
        }
        *kept = Read::Kept(data.to_vec());
        Ok(())
    }

    fn reset(&self) -> Result<(), String> {
        *self.kept.lock().unwrap_or_else(|poison| poison.into_inner()) = Read::Missing;
        Ok(())
    }
}

/// The Mac's static key pair (Curve25519).
#[derive(Clone)]
pub struct MacKey {
    pub private: [u8; 32],
    pub public: [u8; 32],
}

impl std::fmt::Debug for MacKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacKey").field("public", &hex(&self.public)).finish_non_exhaustive()
    }
}

impl MacKey {
    fn from_private(private: [u8; 32]) -> Self {
        Self { private, public: curve25519_dalek::MontgomeryPoint::mul_base_clamped(private).to_bytes() }
    }
}

/// A phone paired with this Mac.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phone {
    /// Its static public key, hex: what it is known by.
    pub key: String,
    /// Its name as it gave it ("iPhone").
    pub name: String,
    /// When it was paired (RFC 3339).
    pub paired: String,
    /// When it last connected (RFC 3339), and over what ("Wi-Fi", "Tailscale").
    #[serde(default)]
    pub seen: String,
    #[serde(default)]
    pub via: String,
}

/// The record: version 1.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    v: u32,
    mac_private: String,
    phones: Vec<Phone>,
}

/// How the bridge's record stands, for Settings › Phones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing paired yet, or phones paired.
    Ready,
    /// Not Loomfox's own (or it can't be read): pairing is off until you remove all phones.
    Tampered,
}

/// The bridge's record, shared by the app and its listener. One change at a time.
pub struct Store {
    vault: Box<dyn Vault>,
    changing: Mutex<()>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

impl Store {
    pub fn new(vault: impl Vault + 'static) -> Arc<Self> {
        Arc::new(Self { vault: Box::new(vault), changing: Mutex::new(()) })
    }

    /// The record, None when there is none yet. A record that isn't Loomfox's own, or can't be
    /// read, is [`TAMPERED`]: never "no phones", which a write afterwards would make true.
    fn load(&self) -> Result<Option<Kept>, String> {
        match self.vault.read()? {
            Read::Missing => Ok(None),
            Read::Tampered => Err(TAMPERED.into()),
            Read::Kept(bytes) => {
                let kept: Kept = serde_json::from_slice(&bytes).map_err(|_| TAMPERED.to_string())?;
                if kept.v != 1 || unhex32(&kept.mac_private).is_none() {
                    return Err(TAMPERED.into());
                }
                Ok(Some(kept))
            },
        }
    }

    fn save(&self, kept: &Kept) -> Result<(), String> {
        self.vault.write(&serde_json::to_vec(kept).map_err(|error| error.to_string())?)
    }

    /// Reads, changes and writes the record (made with a new Mac key if there is none).
    fn change<T>(&self, change: impl FnOnce(&mut Kept) -> (T, bool)) -> Result<T, String> {
        let _changing = self.changing.lock().unwrap_or_else(|poison| poison.into_inner());
        let (mut kept, new) = match self.load()? {
            Some(kept) => (kept, false),
            None => {
                let mut private = [0u8; 32];
                getrandom::fill(&mut private).map_err(|error| error.to_string())?;
                (Kept { v: 1, mac_private: hex(&private), phones: Vec::new() }, true)
            },
        };
        let (out, changed) = change(&mut kept);
        if changed || new {
            self.save(&kept)?;
        }
        Ok(out)
    }

    /// How the record stands. A Keychain that won't answer is an error.
    pub fn state(&self) -> Result<State, String> {
        match self.load() {
            Ok(_) => Ok(State::Ready),
            Err(error) if error == TAMPERED => Ok(State::Tampered),
            Err(error) => Err(error),
        }
    }

    /// The Mac's key, made (with the record) the first time.
    pub fn mac_key(&self) -> Result<MacKey, String> {
        self.change(|kept| (unhex32(&kept.mac_private), false))?.map(MacKey::from_private).ok_or_else(|| TAMPERED.to_string())
    }

    /// Every paired phone.
    pub fn list(&self) -> Result<Vec<Phone>, String> {
        Ok(self.load()?.map(|kept| kept.phones).unwrap_or_default())
    }

    /// The phone with static key `key`, if it is paired.
    pub fn find(&self, key: &[u8; 32]) -> Option<Phone> {
        let key = hex(key);
        self.list().ok()?.into_iter().find(|phone| phone.key == key)
    }

    /// Pairs the phone with `key`: added, or its name updated if it was paired already.
    pub fn add(&self, key: &[u8; 32], name: &str) -> Result<Phone, String> {
        let phone = Phone { key: hex(key), name: clean_name(name), paired: loomfox_core::time::now(), seen: String::new(), via: String::new() };
        self.change(|kept| {
            kept.phones.retain(|each| each.key != phone.key);
            kept.phones.push(phone.clone());
            (phone.clone(), true)
        })
    }

    /// Signs out the phone with key `key` (hex). True when it was paired.
    pub fn remove(&self, key: &str) -> Result<bool, String> {
        self.change(|kept| {
            let before = kept.phones.len();
            kept.phones.retain(|each| each.key != key);
            let removed = kept.phones.len() != before;
            (removed, removed)
        })
    }

    /// Notes that the phone with `key` connected now, over `via`. A phone signed out meanwhile
    /// stays signed out.
    pub fn seen(&self, key: &[u8; 32], via: &str) {
        let key = hex(key);
        let _ = self.change(|kept| {
            let Some(phone) = kept.phones.iter_mut().find(|each| each.key == key) else { return ((), false) };
            phone.seen = loomfox_core::time::now();
            phone.via = via.to_string();
            ((), true)
        });
    }

    /// Remove all phones: deletes the record (tampered or not). The next pairing makes a new
    /// one, with a new Mac key.
    pub fn reset(&self) -> Result<(), String> {
        let _changing = self.changing.lock().unwrap_or_else(|poison| poison.into_inner());
        self.vault.reset()
    }
}

/// A phone's name as shown: one line, at most 40 characters, no control characters.
pub fn clean_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    let name = name.trim();
    if name.is_empty() { "Phone".into() } else { name.to_string() }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn unhex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (ix, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[ix * 2..ix * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_macs_key_is_made_once_and_works_in_a_handshake() {
        let store = Store::new(MemoryVault::default());
        let one = store.mac_key().unwrap();
        assert_eq!(one.public, store.mac_key().unwrap().public);
        assert!(!format!("{one:?}").contains(&hex(&one.private)));
        let builder = || snow::Builder::new(crate::proto::NOISE.parse().unwrap());
        let phone = builder().generate_keypair().unwrap();
        let mut init = builder().local_private_key(&phone.private).unwrap().remote_public_key(&one.public).unwrap().build_initiator().unwrap();
        let mut resp = builder().local_private_key(&one.private).unwrap().build_responder().unwrap();
        let (mut buf, mut out) = ([0u8; 256], [0u8; 256]);
        let n = init.write_message(b"hi", &mut buf).unwrap();
        let read = resp.read_message(&buf[..n], &mut out).unwrap();
        assert_eq!(&out[..read], b"hi");
        // Remove all phones: a new key.
        store.reset().unwrap();
        assert_ne!(store.mac_key().unwrap().public, one.public);
    }

    #[test]
    fn phones_are_added_seen_and_signed_out_and_an_old_copy_cant_return() {
        let vault = Arc::new(MemoryVault::default());
        struct Shared(Arc<MemoryVault>);
        impl Vault for Shared {
            fn read(&self) -> Result<Read, String> {
                self.0.read()
            }
            fn write(&self, data: &[u8]) -> Result<(), String> {
                self.0.write(data)
            }
            fn reset(&self) -> Result<(), String> {
                self.0.reset()
            }
        }
        let store = Store::new(Shared(vault.clone()));
        let key = [7u8; 32];
        assert!(store.find(&key).is_none());
        store.add(&key, "Ren's\niPhone").unwrap();
        assert_eq!(store.find(&key).unwrap().name, "Ren'siPhone");
        store.seen(&key, "Wi-Fi");
        assert_eq!(store.find(&key).unwrap().via, "Wi-Fi");
        let before = vault.read().unwrap();
        assert!(store.remove(&hex(&key)).unwrap());
        assert!(!store.remove(&hex(&key)).unwrap());
        assert!(store.find(&key).is_none());
        // The record is the only copy: what was signed out is gone from it, and there is no
        // file for anything to put back.
        assert_ne!(vault.read().unwrap(), before);
        // Many changes at once: none puts back a phone another signed out.
        let other = [9u8; 32];
        store.add(&other, "Pixel").unwrap();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| store.seen(&other, "Tailscale"));
            }
            scope.spawn(|| assert!(store.remove(&hex(&other)).unwrap()));
        });
        assert!(store.find(&other).is_none());
    }

    #[test]
    fn a_record_another_program_made_turns_pairing_off_until_reset() {
        for left in [Read::Tampered, Read::Kept(b"garbage".to_vec()), Read::Kept(br#"{"v":2,"mac_private":"","phones":[]}"#.to_vec())] {
            let store = Store::new(MemoryVault::holding(left.clone()));
            assert_eq!(store.state().unwrap(), State::Tampered, "{left:?}");
            assert_eq!(store.list().unwrap_err(), TAMPERED);
            assert!(store.mac_key().is_err());
            assert!(store.add(&[7u8; 32], "Mine").is_err());
            assert!(store.find(&[7u8; 32]).is_none());
            // Remove all phones: a fresh record of Loomfox's own.
            store.reset().unwrap();
            assert_eq!(store.state().unwrap(), State::Ready);
            store.mac_key().unwrap();
            store.add(&[7u8; 32], "iPhone").unwrap();
            assert_eq!(store.list().unwrap().len(), 1);
        }
    }
}
