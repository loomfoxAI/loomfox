//! What the bridge keeps on the Mac: the phones paired with it, in Loomfox's own state folder
//! (never the Loomfox folder an agent can write), readable by you alone (0600, in a 0700
//! folder). Bots run as you, so the file alone isn't trusted: every entry carries a MAC keyed
//! by a secret only the Loomfox app can read ([`Keystore`]: the macOS Keychain), and entries
//! without a valid one are ignored. The Mac's own Noise key is derived from that secret too,
//! so it is never written to disk.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// The bridge's folder: `bridge` in the state folder. `LOOMFOX_STATE_DIR` counts only in debug
/// builds and tests; a release app always uses its own state folder, so nothing that can set
/// its environment can point it at a list of phones of its own.
pub fn dir() -> Option<PathBuf> {
    let from_env = cfg!(debug_assertions).then(|| std::env::var_os("LOOMFOX_STATE_DIR")).flatten().filter(|dir| !dir.is_empty()).map(PathBuf::from);
    Some(from_env.or_else(loomfox_core::platform::state_dir)?.join("bridge"))
}

/// Where the bridge's secret lives: 32 random bytes, made the first time, that only the
/// Loomfox app can read. The app keeps it in the macOS Keychain; tests use [`TestKeystore`].
pub trait Keystore: Send + Sync {
    fn secret(&self) -> Result<[u8; 32], String>;

    /// Asks again after a failure, when you act (Show code).
    fn retry(&self) {}
}

/// A fixed secret held in memory, for tests and screenshot runs.
#[doc(hidden)]
pub struct TestKeystore(pub [u8; 32]);

impl Keystore for TestKeystore {
    fn secret(&self) -> Result<[u8; 32], String> {
        Ok(self.0)
    }
}

fn derive(secret: &[u8; 32], label: &[u8]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret).expect("HMAC takes any key length");
    mac.update(label);
    mac.finalize().into_bytes().into()
}

/// The Mac's static key pair (Curve25519), derived from the bridge's secret.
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
    pub fn from(keystore: &dyn Keystore) -> Result<Self, String> {
        let private = derive(&keystore.secret()?, b"loomfox-bridge/noise-static");
        let public = curve25519_dalek::MontgomeryPoint::mul_base_clamped(private).to_bytes();
        Ok(Self { private, public })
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
    /// When it last connected (RFC 3339), and over what ("Wi-Fi", "Tailscale"). Not covered by
    /// the MAC: only what is shown changes with them.
    #[serde(default)]
    pub seen: String,
    #[serde(default)]
    pub via: String,
    /// HMAC-SHA256 over the key, name and pairing time, hex.
    #[serde(default)]
    pub mac: String,
}

/// The phones paired with this Mac, kept in `phones.json`.
#[derive(Clone)]
pub struct Phones {
    file: PathBuf,
    keystore: Arc<dyn Keystore>,
}

impl std::fmt::Debug for Phones {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Phones").field("file", &self.file).finish_non_exhaustive()
    }
}

impl Phones {
    pub fn in_dir(dir: &Path, keystore: Arc<dyn Keystore>) -> Self {
        Self { file: dir.join("phones.json"), keystore }
    }

    fn mac_of(&self, phone: &Phone) -> Result<Hmac<Sha256>, String> {
        let key = derive(&self.keystore.secret()?, b"loomfox-bridge/phones");
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key).map_err(|error| error.to_string())?;
        for field in [&phone.key, &phone.name, &phone.paired] {
            mac.update(&(field.len() as u64).to_be_bytes());
            mac.update(field.as_bytes());
        }
        Ok(mac)
    }

    fn signed(&self, mut phone: Phone) -> Result<Phone, String> {
        phone.mac = hex(&self.mac_of(&phone)?.finalize().into_bytes());
        Ok(phone)
    }

    fn genuine(&self, phone: &Phone) -> Result<bool, String> {
        let Some(given) = unhex32(&phone.mac) else { return Ok(false) };
        Ok(self.mac_of(phone)?.verify_slice(&given).is_ok())
    }

    /// Every paired phone Loomfox itself wrote. One without a valid MAC (planted or changed by
    /// something else) is left out and logged. A file that can't be read, or no secret, is an
    /// error, never "no phones": that would let a write afterwards drop every pairing.
    pub fn list(&self) -> Result<Vec<Phone>, String> {
        let Some(text) = read_private(&self.file)? else { return Ok(Vec::new()) };
        let all: Vec<Phone> = serde_json::from_str(&text).map_err(|_| "The list of paired phones can't be read.".to_string())?;
        let mut out = Vec::new();
        for phone in all {
            if self.genuine(&phone)? {
                out.push(phone);
            } else {
                log_ignored(&phone.key);
            }
        }
        Ok(out)
    }

    /// The phone with static key `key`, if it is paired.
    pub fn find(&self, key: &[u8; 32]) -> Option<Phone> {
        let key = hex(key);
        self.list().ok()?.into_iter().find(|phone| phone.key == key)
    }

    /// Holds the list's lock (shared by every thread and process that writes it) while `change`
    /// reads and rewrites it, so no write puts back a phone another one signed out. Entries
    /// that aren't genuine are dropped by the rewrite.
    fn change<T>(&self, change: impl FnOnce(&mut Vec<Phone>) -> Result<(T, bool), String>) -> Result<T, String> {
        let dir = self.file.parent().ok_or("No folder.")?;
        platform::private_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        let lock = platform::open_private(&dir.join("phones.lock")).map_err(|error| format!("{}: {error}", dir.display()))?;
        lock.lock().map_err(|error| format!("{}: {error}", dir.display()))?;
        let mut phones = self.list()?;
        let (out, changed) = change(&mut phones)?;
        if changed {
            self.save(&phones)?;
        }
        drop(lock);
        Ok(out)
    }

    /// Pairs the phone with `key`: added, or its name updated if it was paired already.
    pub fn add(&self, key: &[u8; 32], name: &str) -> Result<Phone, String> {
        let phone = self.signed(Phone { key: hex(key), name: clean_name(name), paired: loomfox_core::time::now(), seen: String::new(), via: String::new(), mac: String::new() })?;
        self.change(|phones| {
            phones.retain(|each| each.key != phone.key);
            phones.push(phone.clone());
            Ok((phone.clone(), true))
        })
    }

    /// Signs out the phone with key `key` (hex). True when it was paired.
    pub fn remove(&self, key: &str) -> Result<bool, String> {
        self.change(|phones| {
            let before = phones.len();
            phones.retain(|each| each.key != key);
            let removed = phones.len() != before;
            Ok((removed, removed))
        })
    }

    /// Notes that the phone with `key` connected now, over `via`.
    /// A phone signed out meanwhile stays signed out.
    pub fn seen(&self, key: &[u8; 32], via: &str) {
        let key = hex(key);
        let _ = self.change(|phones| {
            let Some(phone) = phones.iter_mut().find(|each| each.key == key) else { return Ok(((), false)) };
            phone.seen = loomfox_core::time::now();
            phone.via = via.to_string();
            Ok(((), true))
        });
    }

    fn save(&self, phones: &[Phone]) -> Result<(), String> {
        write_private(&self.file, &serde_json::to_string_pretty(phones).map_err(|error| error.to_string())?)
    }
}

/// Logs an entry without a valid MAC, once per key per run (the list is re-read twice a
/// second).
fn log_ignored(key: &str) {
    static LOGGED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut logged = LOGGED.lock().unwrap_or_else(|poison| poison.into_inner());
    if !logged.iter().any(|each| each == key) && logged.len() < 64 {
        logged.push(key.to_string());
        eprintln!("loomfox bridge: ignored a paired phone Loomfox didn't write ({})", short(key));
    }
}

/// The first 8 hex digits of a key, for logs.
pub fn short(key: &str) -> String {
    key.chars().filter(char::is_ascii_hexdigit).take(8).collect()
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

/// `file`'s text, None when there is no file. Refused when it is a link or anyone else can
/// read it.
fn read_private(file: &Path) -> Result<Option<String>, String> {
    let meta = match std::fs::symlink_metadata(file) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", file.display())),
    };
    if !meta.file_type().is_file() {
        return Err(format!("{} isn't a plain file.", file.display()));
    }
    if !platform::private(&meta) {
        return Err(format!("{} can be read by others: Loomfox won't use it.", file.display()));
    }
    std::fs::read_to_string(file).map(Some).map_err(|error| format!("{}: {error}", file.display()))
}

/// Writes `text` to `file` atomically, readable by you alone, in a folder only you can open.
fn write_private(file: &Path, text: &str) -> Result<(), String> {
    let dir = file.parent().ok_or("No folder.")?;
    platform::private_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{}.{}.{n}.tmp", file.file_name().and_then(|name| name.to_str()).unwrap_or("file"), std::process::id()));
    platform::write_new_private(&tmp, text.as_bytes()).map_err(|error| format!("{}: {error}", tmp.display()))?;
    std::fs::rename(&tmp, file).map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {error}", file.display())
    })
}

/// Files only you can read: Unix modes here; elsewhere the user's own profile folder.
mod platform {
    use std::io::Write;
    use std::path::Path;

    #[cfg(unix)]
    pub fn private(meta: &std::fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        meta.mode() & 0o077 == 0
    }

    #[cfg(not(unix))]
    pub fn private(_meta: &std::fs::Metadata) -> bool {
        true
    }

    #[cfg(unix)]
    pub fn private_dir(dir: &Path) -> std::io::Result<()> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }

    #[cfg(not(unix))]
    pub fn private_dir(dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)
    }

    /// `file` opened for locking, made readable by you alone if new.
    pub fn open_private(file: &Path) -> std::io::Result<std::fs::File> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(file)
    }

    pub fn write_new_private(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut out = options.open(file)?;
        out.write_all(bytes)?;
        out.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keystore(byte: u8) -> Arc<dyn Keystore> {
        Arc::new(TestKeystore([byte; 32]))
    }

    #[test]
    fn the_macs_key_comes_from_the_secret_and_nothing_is_written() {
        let one = MacKey::from(&TestKeystore([1; 32])).unwrap();
        assert_eq!(one.public, MacKey::from(&TestKeystore([1; 32])).unwrap().public);
        assert_ne!(one.public, MacKey::from(&TestKeystore([2; 32])).unwrap().public);
        assert!(!format!("{one:?}").contains(&hex(&one.private)));
        // It is a real key pair: a Noise handshake with it works.
        let builder = || snow::Builder::new(crate::proto::NOISE.parse().unwrap());
        let phone = builder().generate_keypair().unwrap();
        let mut init = builder().local_private_key(&phone.private).unwrap().remote_public_key(&one.public).unwrap().build_initiator().unwrap();
        let mut resp = builder().local_private_key(&one.private).unwrap().build_responder().unwrap();
        let mut buf = [0u8; 256];
        let mut out = [0u8; 256];
        let n = init.write_message(b"hi", &mut buf).unwrap();
        let read = resp.read_message(&buf[..n], &mut out).unwrap();
        assert_eq!(&out[..read], b"hi");
    }

    #[test]
    fn a_planted_or_changed_phone_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let phones = Phones::in_dir(tmp.path(), keystore(3));
        phones.add(&[7u8; 32], "iPhone").unwrap();
        assert_eq!(phones.list().unwrap().len(), 1);
        let file = tmp.path().join("phones.json");
        let mut all: Vec<Phone> = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let write = |all: &[Phone]| {
            std::fs::write(&file, serde_json::to_string(all).unwrap()).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
        };
        // Planted: an agent's own key, with no MAC or a made-up one.
        let planted = Phone { key: hex(&[8u8; 32]), name: "Mine".into(), paired: "2026-12-21T00:00:00Z".into(), seen: String::new(), via: String::new(), mac: String::new() };
        all.push(planted.clone());
        all.push(Phone { mac: hex(&[0u8; 32]), ..planted.clone() });
        write(&all);
        assert_eq!(phones.list().unwrap().iter().map(|phone| phone.name.as_str()).collect::<Vec<_>>(), vec!["iPhone"]);
        assert!(phones.find(&[8u8; 32]).is_none());
        // Changed: a renamed phone, or a real MAC moved onto another key.
        let mut renamed = all[0].clone();
        renamed.name = "Renamed".into();
        let mut moved = all[0].clone();
        moved.key = hex(&[9u8; 32]);
        write(&[renamed, moved]);
        assert!(phones.list().unwrap().is_empty());
        // Signed with another Mac's secret.
        let other = Phones::in_dir(tmp.path(), keystore(4));
        other.add(&[7u8; 32], "iPhone").unwrap();
        assert!(phones.list().unwrap().is_empty());
        // What was shown is still right: seen and via don't count.
        phones.add(&[7u8; 32], "iPhone").unwrap();
        phones.seen(&[7u8; 32], "Tailscale");
        assert_eq!(phones.find(&[7u8; 32]).unwrap().via, "Tailscale");
    }

    #[test]
    fn phones_are_added_seen_and_signed_out() {
        let tmp = tempfile::tempdir().unwrap();
        let phones = Phones::in_dir(tmp.path(), keystore(1));
        let key = [7u8; 32];
        assert!(phones.find(&key).is_none());
        phones.add(&key, "Ren's\niPhone").unwrap();
        assert_eq!(phones.find(&key).unwrap().name, "Ren'siPhone");
        phones.seen(&key, "Wi-Fi");
        assert_eq!(phones.find(&key).unwrap().via, "Wi-Fi");
        assert!(phones.remove(&hex(&key)).unwrap());
        assert!(!phones.remove(&hex(&key)).unwrap());
        assert!(phones.find(&key).is_none());
        // Many writers at once: none puts back a phone another signed out.
        let other = [9u8; 32];
        phones.add(&other, "Pixel").unwrap();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| phones.seen(&other, "Tailscale"));
            }
            scope.spawn(|| assert!(phones.remove(&hex(&other)).unwrap()));
        });
        assert!(phones.find(&other).is_none());
        // A list that can't be read is an error, not an empty list.
        std::fs::write(tmp.path().join("phones.json"), "garbage").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(tmp.path().join("phones.json"), std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert!(phones.list().is_err());
        assert!(phones.add(&key, "x").is_err());
    }
}
