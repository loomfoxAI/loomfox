//! What the bridge keeps on the Mac, in Loomfox's own state folder (`LOOMFOX_STATE_DIR`, else
//! the app's), never in the Loomfox folder an agent can write: the Mac's static key and the
//! phones paired with it. Both are readable by you alone (0600, in a 0700 folder).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The bridge's folder: `bridge` in the state folder.
pub fn dir() -> Option<PathBuf> {
    let state = std::env::var_os("LOOMFOX_STATE_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from).or_else(loomfox_core::platform::state_dir)?;
    Some(state.join("bridge"))
}

/// The Mac's static key pair (Curve25519), made the first time it is needed.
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

#[derive(Serialize, Deserialize)]
struct KeyFile {
    private: String,
    public: String,
}

impl MacKey {
    /// The key kept in `dir`, else a new one written there.
    pub fn load_or_make(dir: &Path) -> Result<Self, String> {
        let file = dir.join("mac-key.json");
        if let Some(text) = read_private(&file)? {
            let kept: KeyFile = serde_json::from_str(&text).map_err(|_| "The bridge's key file can't be read.".to_string())?;
            let private = unhex32(&kept.private).ok_or("The bridge's key file can't be read.")?;
            let public = unhex32(&kept.public).ok_or("The bridge's key file can't be read.")?;
            return Ok(Self { private, public });
        }
        let pair = snow::Builder::new(crate::proto::NOISE.parse().map_err(|_| "Noise pattern")?).generate_keypair().map_err(|error| error.to_string())?;
        let private: [u8; 32] = pair.private.as_slice().try_into().map_err(|_| "key length")?;
        let public: [u8; 32] = pair.public.as_slice().try_into().map_err(|_| "key length")?;
        write_private(&file, &serde_json::to_string(&KeyFile { private: hex(&private), public: hex(&public) }).map_err(|error| error.to_string())?)?;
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
    /// When it last connected (RFC 3339), and over what ("Wi-Fi", "Tailscale").
    #[serde(default)]
    pub seen: String,
    #[serde(default)]
    pub via: String,
}

/// The phones paired with this Mac, kept in `phones.json`.
#[derive(Clone, Debug)]
pub struct Phones {
    file: PathBuf,
}

impl Phones {
    pub fn in_dir(dir: &Path) -> Self {
        Self { file: dir.join("phones.json") }
    }

    /// Every paired phone. A file that can't be read is an error, never "no phones": that
    /// would let a write afterwards drop every pairing.
    pub fn list(&self) -> Result<Vec<Phone>, String> {
        match read_private(&self.file)? {
            Some(text) => serde_json::from_str(&text).map_err(|_| "The list of paired phones can't be read.".to_string()),
            None => Ok(Vec::new()),
        }
    }

    /// The phone with static key `key`, if it is paired.
    pub fn find(&self, key: &[u8; 32]) -> Option<Phone> {
        let key = hex(key);
        self.list().ok()?.into_iter().find(|phone| phone.key == key)
    }

    /// Holds the list's lock (shared by every thread and process that writes it) while `change`
    /// reads and rewrites it, so no write puts back a phone another one signed out.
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
        let key = hex(key);
        let name = clean_name(name);
        self.change(|phones| {
        let phone = Phone { key: key.clone(), name, paired: loomfox_core::time::now(), seen: String::new(), via: String::new() };
        phones.retain(|each| each.key != key);
        phones.push(phone.clone());
        Ok((phone, true))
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

    #[test]
    fn the_key_is_made_once_and_kept_private() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let first = MacKey::load_or_make(&dir).unwrap();
        let again = MacKey::load_or_make(&dir).unwrap();
        assert_eq!(first.public, again.public);
        assert_eq!(first.private, again.private);
        assert!(!format!("{first:?}").contains(&hex(&first.private)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join("mac-key.json")).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
            // Opened up to others: refused, never used.
            std::fs::set_permissions(dir.join("mac-key.json"), std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(MacKey::load_or_make(&dir).is_err());
        }
    }

    #[test]
    fn phones_are_added_seen_and_signed_out() {
        let tmp = tempfile::tempdir().unwrap();
        let phones = Phones::in_dir(tmp.path());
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
