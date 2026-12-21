//! What the bridge keeps: its secret (the Mac's static Noise key is derived from it) and the
//! phones paired with it, as one record in a [`Vault`]. A build signed with a team ID keeps
//! it in a Keychain item ([`crate::keychain`]); an unsigned build, tests and screenshot runs keep
//! it in memory. With the Keychain, changes are serialised by a lock file in Loomfox's private
//! state folder, and when each phone last connected is kept beside it in `seen.json` (not
//! trusted: only shown), so a connection doesn't rewrite the record. A store in memory keeps
//! those in memory too and never touches the disk.
//!
//! Limit: a program running as you can read, change or put back an older copy of the record,
//! and so pair a phone of its own. That same program can already run anything you can. See
//! docs/BRIDGE.md.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// The bridge's folder in Loomfox's private state folder: its lock file and `seen.json`.
/// `LOOMFOX_STATE_DIR` counts only in debug builds and tests.
pub fn dir() -> Option<PathBuf> {
    let from_env = cfg!(debug_assertions).then(|| std::env::var_os("LOOMFOX_STATE_DIR")).flatten().filter(|dir| !dir.is_empty()).map(PathBuf::from);
    Some(from_env.or_else(loomfox_core::platform::state_dir)?.join("bridge"))
}

/// What Settings › Phones says when the item isn't one Loomfox made for itself.
pub const TAMPERED: &str = "Phone pairing is turned off because Loomfox can't read its paired phones in the Keychain. Remove all phones to reset.";

/// How long a change waits for another Loomfox's change before giving up.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// A bigger seen.json is ignored (it is only shown).
const SEEN_MAX: u64 = 64 * 1024;

/// What a [`Vault`] holds now.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum Read {
    /// Nothing yet: made on first use.
    #[default]
    Missing,
    /// A record Loomfox can't read (tests: an unreadable record).
    Tampered,
    Kept(Vec<u8>),
}

/// Where the bridge keeps its one record.
pub trait Vault: Send + Sync {
    fn read(&self) -> Result<Read, String>;
    /// Replaces the record, making it if there is none.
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
    /// Tests: a vault already holding `read`.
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

/// Never prints the record: it holds the secret the Mac's key comes from.
impl std::fmt::Debug for Read {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Read::Missing => f.write_str("Missing"),
            Read::Tampered => f.write_str("Tampered"),
            Read::Kept(bytes) => write!(f, "Kept(<{} bytes>)", bytes.len()),
        }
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
    /// The key derived from the bridge's secret.
    fn from_secret(secret: &[u8; 32]) -> Self {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret).expect("HMAC takes any key length");
        mac.update(b"loomfox-bridge/noise-static");
        let private: [u8; 32] = mac.finalize().into_bytes().into();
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
    /// When it last connected (RFC 3339), and over what ("Wi-Fi", "Tailscale"): from
    /// `seen.json`, never part of the record.
    #[serde(skip)]
    pub seen: String,
    #[serde(skip)]
    pub via: String,
}

/// When a phone last connected, and over what.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Seen {
    at: String,
    via: String,
}

/// The record: version 1.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    v: u32,
    secret: String,
    phones: Vec<Phone>,
}

/// How the bridge's record stands, for Settings › Phones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing paired yet, or phones paired.
    Ready,
    /// A record Loomfox can't read: pairing is off until you remove all phones.
    Tampered,
}

/// The bridge's record, shared by the app and its listener. One change at a time.
pub struct Store {
    vault: Box<dyn Vault>,
    /// The bridge's private folder (`phones.lock` and `seen.json`), or None for a store kept
    /// wholly in memory, which never touches the disk.
    dir: Option<PathBuf>,
    changing: Mutex<()>,
    /// seen.json's stand-in for a store with no folder.
    seen_here: Mutex<HashMap<String, Seen>>,
    /// Counts resets, so a pairing begun before one can tell (see [`Store::add_if`]).
    generation: std::sync::atomic::AtomicU64,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

impl Store {
    /// The record in `vault`, its lock and `seen.json` in `dir` ([`dir`]).
    pub fn new(vault: impl Vault + 'static, dir: PathBuf) -> Arc<Self> {
        Self::make(Box::new(vault), Some(dir))
    }

    /// A store wholly in memory (unsigned builds, screenshot runs): the record, the lock and
    /// when phones were seen. One process only, and nothing on disk.
    pub fn in_memory(vault: MemoryVault) -> Arc<Self> {
        Self::make(Box::new(vault), None)
    }

    fn make(vault: Box<dyn Vault>, dir: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self { vault, dir, changing: Mutex::new(()), seen_here: Mutex::default(), generation: std::sync::atomic::AtomicU64::new(0) })
    }

    /// Holds the bridge's lock file (shared by every Loomfox process) and this store's own
    /// lock while `run` reads and writes, so no change is lost to another made meanwhile.
    fn locked<T>(&self, run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let _changing = self.changing.lock().unwrap_or_else(|poison| poison.into_inner());
        let Some(dir) = &self.dir else { return run() };
        platform::private_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        let lock = platform::open_private(&dir.join("phones.lock")).map_err(|error| format!("{}: {error}", dir.display()))?;
        // Waits at most LOCK_WAIT, so a stuck holder can't freeze a caller for good.
        let deadline = std::time::Instant::now() + LOCK_WAIT;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
                Err(std::fs::TryLockError::WouldBlock) => return Err(format!("{}: another Loomfox is changing the paired phones.", dir.display())),
                Err(std::fs::TryLockError::Error(error)) => return Err(format!("{}: {error}", dir.display())),
            }
        }
        let out = run();
        drop(lock);
        out
    }

    fn seen_file(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|dir| dir.join("seen.json"))
    }

    /// `seen.json`: shown only, so one that can't be read is just empty.
    fn seen_all(&self) -> HashMap<String, Seen> {
        let Some(file) = self.seen_file() else {
            return self.seen_here.lock().unwrap_or_else(|poison| poison.into_inner()).clone();
        };
        if std::fs::symlink_metadata(&file).is_ok_and(|meta| meta.len() > SEEN_MAX) {
            return HashMap::new();
        }
        read_private(&file).ok().flatten().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    /// The record, None when there is none yet. A record that can't be read is [`TAMPERED`]:
    /// never "no phones", which a write afterwards would make true.
    fn load(&self) -> Result<Option<Kept>, String> {
        match self.vault.read()? {
            Read::Missing => Ok(None),
            Read::Tampered => Err(TAMPERED.into()),
            Read::Kept(bytes) => {
                let kept: Kept = serde_json::from_slice(&bytes).map_err(|_| TAMPERED.to_string())?;
                if kept.v != 1 || unhex32(&kept.secret).is_none() {
                    return Err(TAMPERED.into());
                }
                Ok(Some(kept))
            },
        }
    }

    fn save(&self, kept: &Kept) -> Result<(), String> {
        self.vault.write(&serde_json::to_vec(kept).map_err(|error| error.to_string())?)
    }

    /// Reads, changes and writes the record. `change` gets the record (a new one, with a new
    /// secret, if there is none, and whether it is new) and says whether to write it.
    fn change<T>(&self, change: impl FnOnce(&mut Kept, bool) -> (T, bool)) -> Result<T, String> {
        self.locked(|| {
            let (mut kept, new) = match self.load()? {
                Some(kept) => (kept, false),
                None => {
                    let mut secret = [0u8; 32];
                    getrandom::fill(&mut secret).map_err(|error| error.to_string())?;
                    (Kept { v: 1, secret: hex(&secret), phones: Vec::new() }, true)
                },
            };
            let (out, write) = change(&mut kept, new);
            if write {
                self.save(&kept)?;
            }
            Ok(out)
        })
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
        self.change(|kept, new| (unhex32(&kept.secret), new))?.map(|secret| MacKey::from_secret(&secret)).ok_or_else(|| TAMPERED.to_string())
    }

    /// Every paired phone.
    pub fn list(&self) -> Result<Vec<Phone>, String> {
        let mut phones = self.load()?.map(|kept| kept.phones).unwrap_or_default();
        let seen = self.seen_all();
        for phone in &mut phones {
            if let Some(seen) = seen.get(&phone.key) {
                phone.seen.clone_from(&seen.at);
                phone.via.clone_from(&seen.via);
            }
        }
        Ok(phones)
    }

    /// The phone with static key `key`, if it is paired.
    pub fn find(&self, key: &[u8; 32]) -> Option<Phone> {
        // The record alone: seen.json is never read on the way to authorising a phone.
        let key = hex(key);
        self.load().ok()??.phones.into_iter().find(|phone| phone.key == key)
    }

    /// Pairs the phone with `key`: added, or its name updated if it was paired already.
    pub fn add(&self, key: &[u8; 32], name: &str) -> Result<Phone, String> {
        self.add_if(key, name, || true)?.ok_or_else(|| "not paired".into())
    }

    /// Pairs the phone only if `still()` holds, asked under the lock right before it is
    /// written: nothing is written and then taken back. None when it didn't.
    pub fn add_if(&self, key: &[u8; 32], name: &str, still: impl FnOnce() -> bool) -> Result<Option<Phone>, String> {
        let phone = Phone { key: hex(key), name: clean_name(name), paired: loomfox_core::time::now(), seen: String::new(), via: String::new() };
        self.change(|kept, _| {
            if !still() {
                return (None, false);
            }
            kept.phones.retain(|each| each.key != phone.key);
            kept.phones.push(phone.clone());
            (Some(phone.clone()), true)
        })
    }

    /// How many times the record was reset (in this process).
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Signs out the phone with key `key` (hex). True when it was paired.
    pub fn remove(&self, key: &str) -> Result<bool, String> {
        let removed = self.change(|kept, _| {
            let before = kept.phones.len();
            kept.phones.retain(|each| each.key != key);
            let removed = kept.phones.len() != before;
            (removed, removed)
        })?;
        if removed {
            // Its last-seen goes too, so pairing it again starts fresh.
            let _ = self.locked(|| {
                let mut seen = self.seen_all();
                if seen.remove(key).is_some() {
                    self.put_seen(seen)?;
                }
                Ok(())
            });
        }
        Ok(removed)
    }

    fn put_seen(&self, seen: HashMap<String, Seen>) -> Result<(), String> {
        match self.seen_file() {
            Some(file) => write_private(&file, &serde_json::to_string_pretty(&seen).map_err(|error| error.to_string())?),
            None => {
                *self.seen_here.lock().unwrap_or_else(|poison| poison.into_inner()) = seen;
                Ok(())
            },
        }
    }

    /// Notes that the phone with `key` connected now, over `via`. A phone signed out meanwhile
    /// stays signed out.
    pub fn seen(&self, key: &[u8; 32], via: &str) {
        let key = hex(key);
        let _ = self.locked(|| {
            let paired: Vec<String> = self.load()?.map(|kept| kept.phones.into_iter().map(|phone| phone.key).collect()).unwrap_or_default();
            if !paired.contains(&key) {
                return Ok(());
            }
            let mut seen = self.seen_all();
            seen.retain(|each, _| paired.contains(each));
            seen.insert(key, Seen { at: loomfox_core::time::now(), via: via.to_string() });
            self.put_seen(seen)
        });
    }

    /// Remove all phones: deletes the record (tampered or not). The next pairing makes a new
    /// one, with a new Mac key.
    pub fn reset(&self) -> Result<(), String> {
        self.locked(|| {
            // Counted first: a pairing that checks after this sees it, even if the delete fails.
            self.generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.vault.reset()?;
            match self.seen_file() {
                Some(file) => {
                    let _ = std::fs::remove_file(file);
                },
                None => self.seen_here.lock().unwrap_or_else(|poison| poison.into_inner()).clear(),
            }
            Ok(())
        })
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
        // A link put where the folder goes is refused, never followed.
        if !std::fs::symlink_metadata(dir)?.file_type().is_dir() {
            return Err(std::io::Error::other("isn't a plain folder"));
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }

    #[cfg(not(unix))]
    pub fn private_dir(dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        if !std::fs::symlink_metadata(dir)?.file_type().is_dir() {
            return Err(std::io::Error::other("isn't a plain folder"));
        }
        Ok(())
    }

    /// Opens never follow a link in the file's place.
    #[cfg(unix)]
    fn no_follow(options: &mut std::fs::OpenOptions) {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }

    #[cfg(not(unix))]
    fn no_follow(_options: &mut std::fs::OpenOptions) {}

    /// `file` opened for locking, made readable by you alone if new.
    pub fn open_private(file: &Path) -> std::io::Result<std::fs::File> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        no_follow(&mut options);
        let opened = options.open(file)?;
        if !opened.metadata()?.file_type().is_file() {
            return Err(std::io::Error::other("isn't a plain file"));
        }
        Ok(opened)
    }

    pub fn write_new_private(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        no_follow(&mut options);
        let mut out = options.open(file)?;
        out.write_all(bytes)?;
        out.sync_all()
    }
}


#[cfg(test)]
mod tests {
    /// One vault seen by several stores, as two Loomfox processes see one Keychain item.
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

    #[test]
    fn the_secret_never_prints() {
        let tmp = tempfile::tempdir().unwrap();
        let vault = Arc::new(MemoryVault::default());
        let store = Store::new(Shared(vault.clone()), tmp.path().join("bridge"));
        let key = store.mac_key().unwrap();
        let Read::Kept(bytes) = vault.read().unwrap() else { panic!("no record") };
        let kept: Kept = serde_json::from_slice(&bytes).unwrap();
        let printed = format!("{:?} {:?} {key:?}", vault.read().unwrap(), Read::Kept(bytes.clone()));
        assert!(!printed.contains(&kept.secret), "{printed}");
        assert!(!printed.contains(&hex(&key.private)), "{printed}");
        assert!(printed.contains(&format!("Kept(<{} bytes>)", bytes.len())));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_lock_or_seen_file_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(MemoryVault::default(), dir.clone());
        let key = [9u8; 32];
        store.add(&key, "Phone").unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::write(&elsewhere, "{}").unwrap();
        // seen.json as a link: not read, and a connection replaces the link rather than
        // writing through it.
        std::os::unix::fs::symlink(&elsewhere, dir.join("seen.json")).unwrap();
        assert_eq!(store.list().unwrap()[0].via, "");
        store.seen(&key, "Wi-Fi");
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "{}");
        assert!(std::fs::symlink_metadata(dir.join("seen.json")).unwrap().file_type().is_file());
        // The lock file as a link: changes are refused.
        std::fs::remove_file(dir.join("phones.lock")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join("phones.lock")).unwrap();
        assert!(store.add(&[8u8; 32], "Other").is_err());
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "{}");
    }

    #[test]
    fn a_store_in_memory_works_with_no_folder() {
        // It has no folder to write to: the lock and when phones were seen stay in memory.
        let store = Store::in_memory(MemoryVault::default());
        assert!(store.dir.is_none());
        let key = [5u8; 32];
        store.mac_key().unwrap();
        store.add(&key, "Phone").unwrap();
        store.seen(&key, "Tailscale");
        assert_eq!(store.list().unwrap()[0].via, "Tailscale");
        assert!(store.remove(&hex(&key)).unwrap());
        store.seen(&key, "Wi-Fi");
        store.add(&key, "Phone").unwrap();
        assert_eq!(store.list().unwrap()[0].via, "", "a phone signed out leaves no seen entry behind");
        store.reset().unwrap();
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn two_stores_on_one_record_lose_no_change() {
        // Each store has its own in-process lock, so only the shared lock file keeps one
        // store's change from overwriting the other's.
        let vault = Arc::new(MemoryVault::default());
        let tmp = tempfile::tempdir().unwrap();
        let stores: Vec<_> = (0..2).map(|_| Store::new(Shared(vault.clone()), tmp.path().join("bridge"))).collect();
        std::thread::scope(|scope| {
            for (n, store) in stores.iter().enumerate() {
                scope.spawn(move || {
                    for i in 0..25u8 {
                        let mut key = [0u8; 32];
                        key[0] = n as u8;
                        key[1] = i;
                        store.add(&key, "Phone").unwrap();
                    }
                });
            }
        });
        assert_eq!(stores[0].list().unwrap().len(), 50);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_test_build_is_not_signed_so_it_never_uses_the_keychain() {
        // A cargo test binary is ad-hoc signed, with no team.
        assert!(!crate::keychain::signed());
    }
    use super::*;

    #[test]
    fn the_macs_key_is_made_once_and_works_in_a_handshake() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(MemoryVault::default(), tmp.path().join("bridge"));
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
    fn phones_are_added_seen_and_signed_out() {
        let vault = Arc::new(MemoryVault::default());
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(Shared(vault.clone()), tmp.path().join("bridge"));
        let key = [7u8; 32];
        assert!(store.find(&key).is_none());
        store.add(&key, "Ren's\niPhone").unwrap();
        assert_eq!(store.find(&key).unwrap().name, "Ren'siPhone");
        let before = vault.read().unwrap();
        // A connection is noted beside the record, never in it.
        store.seen(&key, "Wi-Fi");
        assert_eq!(store.list().unwrap()[0].via, "Wi-Fi");
        assert_eq!(vault.read().unwrap(), before);
        assert!(store.remove(&hex(&key)).unwrap());
        assert!(!store.remove(&hex(&key)).unwrap());
        assert!(store.find(&key).is_none());
        assert_ne!(vault.read().unwrap(), before);
        // A stale seen.json brings nobody back.
        assert!(store.list().unwrap().is_empty());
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
    fn an_unreadable_record_turns_pairing_off_until_reset() {
        for left in [Read::Tampered, Read::Kept(b"garbage".to_vec()), Read::Kept(br#"{"v":2,"secret":"","phones":[]}"#.to_vec())] {
            let tmp = tempfile::tempdir().unwrap();
            let store = Store::new(MemoryVault::holding(left.clone()), tmp.path().join("bridge"));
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
