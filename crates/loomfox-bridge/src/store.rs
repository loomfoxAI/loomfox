//! What the bridge keeps, the way OpenSSH keeps keys, the same on every system: this
//! computer's private key in `bridge/mac_key` (like `id_ed25519`) and the paired phones in
//! `bridge/authorized_phones` (like `authorized_keys`, one line per phone), both in a folder
//! only you can open and refused when anyone else can read them or they aren't yours. Changes
//! are serialised by `bridge/phones.lock`, and when each phone last connected is kept beside
//! them in `seen.json` (not trusted: only shown), so a connection doesn't rewrite the list.
//! Tests and screenshot runs keep it all in memory ([`Store::in_memory`]).
//!
//! Limit, as with SSH: a program running as you can read or edit these files, and so pair a
//! phone of its own. That same program can already run anything you can. Remove all phones
//! makes a new key, so every phone (any planted one too) must pair again. See docs/BRIDGE.md.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

/// The bridge's folder in Loomfox's private state folder: its key, its phones, its lock file
/// and `seen.json`.
/// `LOOMFOX_STATE_DIR` counts only in debug builds and tests.
pub fn dir() -> Option<PathBuf> {
    let from_env = cfg!(debug_assertions).then(|| std::env::var_os("LOOMFOX_STATE_DIR")).flatten().filter(|dir| !dir.is_empty()).map(PathBuf::from);
    Some(from_env.or_else(loomfox_core::platform::state_dir)?.join("bridge"))
}

/// What Settings › Phones says when the key or the phone list can't be trusted.
pub const TAMPERED: &str = "Phone pairing is turned off because its key files can be read by others or are damaged. Remove all phones to reset.";

/// Added to a failed Remove all phones that couldn't write its mark either. Pairing may be off all
/// the same, but another change can still turn it on again, so it always says this.
const STILL_PAIRED: &str = "Phones paired before may still be let in.";

/// The private key's file and the paired phones' file, in [`dir`].
const KEY_FILE: &str = "mac_key";
const PHONES_FILE: &str = "authorized_phones";
/// There while Remove all phones is under way, and left there if it fails: pairing stays off
/// until one succeeds.
const RESET_FILE: &str = "reset_pending";
/// How many times Remove all phones got as far as deleting the files, so a pairing begun before
/// one (in any process) can tell ([`Store::add_if`]). None there reads as 0.
const GENERATION_FILE: &str = "reset_generation";
const LOCK_FILE: &str = "phones.lock";
/// Bigger key or phone files are refused.
const FILE_MAX: u64 = 256 * 1024;

/// How long a change waits for another Loomfox's change before giving up.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// A bigger seen.json is ignored (it is only shown).
const SEEN_MAX: u64 = 64 * 1024;

/// A step of Remove all phones or of pairing. `store_model.rs` checks every order these can happen
/// in: when a step is added, moved or removed here, the model must change with it. Its test runs
/// real changes step by step through [`step`], and fails when the two differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    TakeBack,
    Mark,
    Lock,
    DeleteKey,
    DeleteList,
    Sweep,
    Decide,
    MakePrivate,
    Relock,
    Count,
    Flush,
    Unmark,
    Leave,
    ReadFolder,
    ReadMark,
    ReadKey,
    ReadList,
    Ready,
    WriteList,
    WriteKey,
}

/// Called right before each [`Step`]. Does nothing outside tests.
#[cfg(not(test))]
fn step(_: Step) -> Result<(), String> {
    Ok(())
}
#[cfg(test)]
use model::step;

#[cfg(not(test))]
fn lock_wait() -> std::time::Duration {
    LOCK_WAIT
}
#[cfg(test)]
use model::lock_wait;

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
    /// `lock` is the lock it runs under, if there is one. `marked` is whether the last try at the
    /// mark that turns pairing off left one there. `unmark`: the mark goes once the reset is
    /// done (false keeps pairing off until a later reset).
    fn reset(&self, lock: Option<&mut Lock>, marked: &Cell<bool>, unmark: bool) -> Result<(), String>;
}

/// A record held in memory: tests and screenshot runs.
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

    fn reset(&self, _: Option<&mut Lock>, _: &Cell<bool>, _: bool) -> Result<(), String> {
        *self.kept.lock().unwrap_or_else(|poison| poison.into_inner()) = Read::Missing;
        Ok(())
    }
}

/// Never prints the record: it holds the Mac's private key.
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
    /// Its Apple push token, hex, when it has alerts on: kept beside the record, never in it,
    /// and dropped with the phone. Alerts carry only "Mira needs you".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alert: Option<String>,
}

/// The record: version 1.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    v: u32,
    /// The Mac's private key, hex.
    mac_private: String,
    phones: Vec<Phone>,
}

/// The record as two files in the bridge's folder, OpenSSH style (see the module docs).
struct Files {
    dir: PathBuf,
}

impl Files {
    /// `name`'s lines that aren't blank or comments. None when there is no file; an error when
    /// it isn't a plain file of yours alone, or is too big.
    fn lines(&self, name: &str) -> Result<Option<Vec<String>>, ()> {
        let text = read_private(&self.dir.join(name), FILE_MAX).map_err(|_| ())?;
        Ok(text.map(|text| text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')).map(String::from).collect()))
    }
}

impl Files {
    /// Deletes the key, the list and any scratch files. Every one is tried, whatever fails.
    fn clear(&self) -> Result<(), String> {
        let done = step(Step::DeleteKey).and_then(|()| remove(&self.dir.join(KEY_FILE)));
        let done = done.and(step(Step::DeleteList).and_then(|()| remove(&self.dir.join(PHONES_FILE))));
        done.and(step(Step::Sweep).and_then(|()| sweep(&self.dir)))
    }
}

impl Vault for Files {
    fn read(&self) -> Result<Read, String> {
        // The folder first, as for a change: one others can open vouches for nothing in it.
        step(Step::ReadFolder)?;
        if missing(&self.dir) {
            return Ok(Read::Missing);
        }
        if !loomfox_host::private_files::only_this_user(&self.dir).unwrap_or(false) {
            return Ok(Read::Tampered);
        }
        step(Step::ReadMark)?;
        if !missing(&self.dir.join(RESET_FILE)) {
            return Ok(Read::Tampered);
        }
        step(Step::ReadKey)?;
        let Ok(key) = self.lines(KEY_FILE) else { return Ok(Read::Tampered) };
        // No key yet: a new one is made, with no phones (any old list goes with the old key).
        let Some(key) = key else { return Ok(Read::Missing) };
        let [mac_private] = key.as_slice() else { return Ok(Read::Tampered) };
        if unhex32(mac_private).is_none() {
            return Ok(Read::Tampered);
        }
        step(Step::ReadList)?;
        let Ok(lines) = self.lines(PHONES_FILE) else { return Ok(Read::Tampered) };
        let mut phones = Vec::new();
        for line in lines.unwrap_or_default() {
            // "<key> <paired> <name>": the name is the rest of the line.
            let mut parts = line.splitn(3, ' ');
            let (Some(key), Some(paired), Some(name)) = (parts.next(), parts.next(), parts.next()) else { return Ok(Read::Tampered) };
            if unhex32(key).is_none() || loomfox_core::time::parse_rfc3339(paired).is_none() {
                return Ok(Read::Tampered);
            }
            phones.push(Phone { key: key.to_string(), name: clean_name(name), paired: paired.to_string(), seen: String::new(), via: String::new() });
        }
        let kept = Kept { v: 1, mac_private: mac_private.clone(), phones };
        Ok(Read::Kept(serde_json::to_vec(&kept).map_err(|error| error.to_string())?))
    }

    fn write(&self, data: &[u8]) -> Result<(), String> {
        let kept: Kept = serde_json::from_slice(data).map_err(|error| error.to_string())?;
        let mut phones = String::from("# Phones paired with this computer: key, when paired, name. Delete a line to sign that phone out.\n");
        for phone in &kept.phones {
            phones.push_str(&format!("{} {} {}\n", phone.key, phone.paired, clean_name(&phone.name)));
        }
        // The list first: a new key is never written beside an old list.
        step(Step::WriteList)?;
        write_private(&self.dir.join(PHONES_FILE), &phones)?;
        let key = format!("# Loomfox phone link: this computer's private key. Keep it to yourself.\n{}\n", kept.mac_private);
        step(Step::WriteKey)?;
        if read_private(&self.dir.join(KEY_FILE), FILE_MAX).ok().flatten().as_deref() != Some(key.as_str()) {
            write_private(&self.dir.join(KEY_FILE), &key)?;
        }
        Ok(())
    }

    /// Runs under the lock, with the reset marked ([`mark_reset`]). The folder is made private
    /// only once the old files are gone: stopped anywhere, it reads as [`Read::Tampered`].
    fn reset(&self, lock: Option<&mut Lock>, left: &Cell<bool>, unmark: bool) -> Result<(), String> {
        // Marked again now the lock is held: another Loomfox's reset may have finished and taken
        // the mark away meanwhile. One that can't be written (a full disk) doesn't stop the
        // deletes, which are what matters.
        let marked = mark(&self.dir);
        left.set(marked.is_ok());
        self.clear().map_err(|error| match &marked {
            Ok(()) => error,
            Err(mark) => format!("{error}; {mark}"),
        })?;
        step(Step::Decide)?;
        if marked.is_err() && !loomfox_host::private_files::only_this_user(&self.dir).unwrap_or(false) {
            // The old files are gone, but nothing would keep pairing off if they were put back
            // while the folder is made private. Left open to others, it does so itself.
            return Ok(());
        }
        step(Step::MakePrivate)?;
        loomfox_host::private_files::prepare_dir(&self.dir).map_err(|error| format!("{}: {error}", self.dir.display()))?;
        // Until now others may have been able to take the mark away or put old files back.
        left.set(mark(&self.dir).is_ok());
        #[cfg(test)]
        tests::BEFORE_KEEP.with_borrow_mut(|run| run.take().map(|run| run()));
        // Or the lock file, so another Loomfox may be changing the files under one of its own.
        // From here on nobody else can: once it is done, what it wrote back goes too.
        if let Some(lock) = lock {
            lock.keep()?;
        }
        // Counted before the deletes: a pairing of another process that began before this
        // reset is refused from here on. One that can't be counted still deletes, but leaves
        // the mark, so pairing stays off.
        let counted = step(Step::Count).and_then(|()| count_reset(&self.dir));
        self.clear()?;
        counted?;
        // The deletes (and the count) reach the disk before the mark goes. A failed flush is
        // reported, but doesn't keep pairing off: the files are gone.
        let synced = step(Step::Flush).and_then(|()| loomfox_host::private_files::sync_dir(&self.dir).map_err(|error| format!("{}: {error}", self.dir.display())));
        if !unmark {
            return synced;
        }
        step(Step::Unmark)?;
        remove(&self.dir.join(RESET_FILE))?;
        synced
    }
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
    /// A store in memory: counts its resets, as [`GENERATION_FILE`] does on disk.
    generation: std::sync::atomic::AtomicU64,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

impl Store {
    /// The key, the phones, the lock and `seen.json`, all in `dir` ([`dir`]).
    pub fn new(dir: PathBuf) -> Arc<Self> {
        Self::make(Box::new(Files { dir: dir.clone() }), Some(dir))
    }

    /// A store wholly in memory (tests, screenshot runs): the record, the lock and when phones
    /// were seen. One process only, and nothing on disk.
    pub fn in_memory(vault: MemoryVault) -> Arc<Self> {
        Self::make(Box::new(vault), None)
    }

    /// The bridge's folder, or None for a store kept wholly in memory.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    fn make(vault: Box<dyn Vault>, dir: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self { vault, dir, changing: Mutex::new(()), seen_here: Mutex::default(), generation: std::sync::atomic::AtomicU64::new(0) })
    }

    /// Holds the bridge's lock file (shared by every Loomfox process) and this store's own
    /// lock while `run` reads and writes, so no change is lost to another made meanwhile.
    /// A folder others can open is refused ([`TAMPERED`]), like the files in it.
    fn locked<T>(&self, run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        self.locked_in(private_dir, |_| run())
    }

    /// [`Store::locked`], with the folder made ready by `ready`.
    fn locked_in<T>(&self, ready: impl FnOnce(&Path) -> Result<(), String>, run: impl FnOnce(Option<&mut Lock>) -> Result<T, String>) -> Result<T, String> {
        let _changing = self.changing.lock().unwrap_or_else(|poison| poison.into_inner());
        let Some(dir) = &self.dir else { return run(None) };
        ready(dir)?;
        step(Step::Lock)?;
        run(Some(&mut Lock::take(dir)?))
    }

    fn seen_file(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|dir| dir.join("seen.json"))
    }

    /// `seen.json`: shown only, so one that can't be read is just empty.
    fn seen_all(&self) -> HashMap<String, Seen> {
        let Some(file) = self.seen_file() else {
            return self.seen_here.lock().unwrap_or_else(|poison| poison.into_inner()).clone();
        };
        read_private(&file, SEEN_MAX).ok().flatten().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    /// The record, None when there is none yet. A record that can't be read is [`TAMPERED`]:
    /// never "no phones", which a write afterwards would make true.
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

    /// Reads, changes and writes the record. `change` gets the record (a new one, with a new
    /// key, if there is none, and whether it is new) and says whether to write it.
    ///
    /// Written means renamed into place. A folder that then can't be flushed is no error here: a
    /// power loss could only undo a new key or a pairing, and that phone pairs again.
    /// [`Store::remove`] and [`Store::reset`], whose loss would let a phone back in, do report it.
    fn change<T>(&self, change: impl FnOnce(&mut Kept, bool) -> (T, bool)) -> Result<T, String> {
        self.change_synced(change).map(|(out, _)| out)
    }

    /// [`Store::change`], with whether the change will also last through a power loss.
    fn change_synced<T>(&self, change: impl FnOnce(&mut Kept, bool) -> (T, bool)) -> Result<(T, Result<(), String>), String> {
        self.locked(|| {
            let (mut kept, new) = match self.load()? {
                Some(kept) => (kept, false),
                None => {
                    let mut private = [0u8; 32];
                    getrandom::fill(&mut private).map_err(|error| error.to_string())?;
                    (Kept { v: 1, mac_private: hex(&private), phones: Vec::new() }, true)
                },
            };
            let (out, write) = change(&mut kept, new);
            let mut synced = Ok(());
            if write {
                self.save(&kept)?;
                synced = self.sync();
            }
            Ok((out, synced))
        })
    }

    /// Makes the renames and deletes in the folder last through a power loss.
    fn sync(&self) -> Result<(), String> {
        let Some(dir) = &self.dir else { return Ok(()) };
        loomfox_host::private_files::sync_dir(dir).map_err(|error| format!("{}: changed, but a power loss could undo it: {error}", dir.display()))
    }

    /// At launch: deletes the scratch files a crash left behind (one can hold the private key).
    /// Makes nothing, and leaves a folder it can't trust to Remove all phones.
    pub fn tidy(&self) {
        if let Some(dir) = self.dir.as_ref().filter(|dir| dir.exists()) {
            let _ = self.locked(|| sweep(dir).and(self.sync()));
        }
    }

    /// How the record stands.
    pub fn state(&self) -> Result<State, String> {
        match self.load() {
            Ok(_) => Ok(State::Ready),
            Err(error) if error == TAMPERED => Ok(State::Tampered),
            Err(error) => Err(error),
        }
    }

    /// The Mac's key, made (with the record) the first time.
    pub fn mac_key(&self) -> Result<MacKey, String> {
        self.change(|kept, new| (unhex32(&kept.mac_private), new))?.map(MacKey::from_private).ok_or_else(|| TAMPERED.to_string())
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
        self.add_checked(key, name, None, || true)?.ok_or_else(|| "not paired".into())
    }

    /// Pairs the phone only if no reset happened since [`Store::generation`] said `generation`
    /// (in this process or any other) and `still()` holds, both asked under the lock right before
    /// it is written: nothing is written and then taken back, not even a new key. None when it
    /// didn't.
    pub fn add_if(&self, key: &[u8; 32], name: &str, generation: u64, still: impl FnOnce() -> bool) -> Result<Option<Phone>, String> {
        self.add_checked(key, name, Some(generation), still)
    }

    fn add_checked(&self, key: &[u8; 32], name: &str, generation: Option<u64>, still: impl FnOnce() -> bool) -> Result<Option<Phone>, String> {
        let phone = Phone { key: hex(key), name: clean_name(name), paired: loomfox_core::time::now(), seen: String::new(), via: String::new() };
        self.change(|kept, _| {
            // A generation that can't be read counts as moved.
            if generation.is_some_and(|generation| self.generation().ok() != Some(generation)) || !still() {
                return (None, false);
            }
            kept.phones.retain(|each| each.key != phone.key);
            kept.phones.push(phone.clone());
            (Some(phone.clone()), true)
        })
    }

    /// How many times the record was reset, by any process: [`GENERATION_FILE`], 0 when there
    /// is none (or no folder yet). A file that isn't yours alone or can't be read is an error,
    /// so nothing pairs until Remove all phones writes a new one.
    pub fn generation(&self) -> Result<u64, String> {
        let Some(dir) = &self.dir else { return Ok(self.generation.load(std::sync::atomic::Ordering::SeqCst)) };
        read_generation(dir)
    }

    /// Whether a Remove all phones is unfinished ([`RESET_FILE`] is there): pairing is off until
    /// one finishes. Never for a store in memory.
    pub fn reset_pending(&self) -> bool {
        self.dir.as_ref().is_some_and(|dir| !missing(&dir.join(RESET_FILE)))
    }

    /// Whether `bridge/` is a folder of yours alone (a store in memory always is). One others can
    /// open is left to Remove all phones, never reset by itself.
    pub fn private(&self) -> bool {
        self.dir.as_ref().is_none_or(|dir| loomfox_host::private_files::only_this_user(dir).unwrap_or(false))
    }

    /// The phones still listed, read even while a reset is unfinished (when [`Store::list`]
    /// refuses): a missing list is none.
    pub fn listed_anyway(&self) -> Result<Vec<String>, String> {
        let Some(dir) = &self.dir else { return self.list().map(|phones| phones.into_iter().map(|phone| phone.key).collect()) };
        let lines = Files { dir: dir.clone() }.lines(PHONES_FILE).map_err(|()| format!("{} can't be read.", dir.join(PHONES_FILE).display()))?;
        Ok(lines.unwrap_or_default().into_iter().map(|line| line.split(' ').next().unwrap_or_default().to_string()).collect())
    }

    /// Signs out the phone with key `key` (hex). True when it was paired.
    pub fn remove(&self, key: &str) -> Result<bool, String> {
        let (removed, synced) = self.change_synced(|kept, _| {
            let before = kept.phones.len();
            kept.phones.retain(|each| each.key != key);
            let removed = kept.phones.len() != before;
            (removed, removed)
        })?;
        let mut forgotten = Ok(());
        if removed {
            // Its last-seen goes too, so pairing it again starts fresh. Its push token with it:
            // a token left behind is said, since alerts() still skips it.
            let gone = self.locked(|| {
                let mut seen = self.seen_all();
                match seen.remove(key) {
                    Some(each) => match self.put_seen(seen) {
                        Err(error) if each.alert.is_some() => Err(error),
                        _ => Ok(()),
                    },
                    None => Ok(()),
                }
            });
            if let Err(error) = gone {
                forgotten = Err(format!("The phone is removed, but its alert token wasn't: {error}"));
            }
        }
        synced.and(forgotten).map(|()| removed)
    }

    fn put_seen(&self, seen: HashMap<String, Seen>) -> Result<(), String> {
        match self.seen_file() {
            Some(file) => {
                write_private(&file, &serde_json::to_string_pretty(&seen).map_err(|error| error.to_string())?)?;
                // Only shown, so one lost to a power loss is no error.
                let _ = self.sync();
                Ok(())
            },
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
            let alert = seen.get(&key).and_then(|each| each.alert.clone());
            seen.insert(key, Seen { at: loomfox_core::time::now(), via: via.to_string(), alert });
            self.put_seen(seen)
        });
    }

    /// Notes the push token of the phone with `key` (None: alerts off). A phone signed out
    /// meanwhile keeps none.
    pub fn set_alert(&self, key: &[u8; 32], token: Option<String>) -> Result<(), String> {
        let key = hex(key);
        if token.as_ref().is_some_and(|token| token.is_empty() || token.len() > 200 || !token.bytes().all(|byte| byte.is_ascii_hexdigit())) {
            return Err("That isn't a push token.".into());
        }
        self.locked(|| {
            let paired: Vec<String> = self.load()?.map(|kept| kept.phones.into_iter().map(|phone| phone.key).collect()).unwrap_or_default();
            if !paired.contains(&key) {
                return Ok(());
            }
            let mut seen = self.seen_all();
            seen.entry(key).or_default().alert = token;
            self.put_seen(seen)
        })
    }

    /// The push tokens of the phones with alerts on, for Loomfox Cloud to send "Mira needs you".
    pub fn alerts(&self) -> Vec<String> {
        // Only phones still paired: none at all when the record is missing or tampered with.
        let paired: Vec<String> = match self.load() {
            Ok(Some(kept)) => kept.phones.into_iter().map(|phone| phone.key).collect(),
            _ => return Vec::new(),
        };
        let mut tokens: Vec<String> = self.seen_all().into_iter().filter(|(key, _)| paired.contains(key)).filter_map(|(_, each)| each.alert).collect();
        tokens.sort();
        tokens
    }

    /// Remove all phones: deletes the key and the list (tampered or not), like changing a host
    /// key. The next pairing makes a new key, so every phone must pair again. Its steps, and
    /// those of [`Store::add`], are modelled in `store_model.rs`, which must change with them.
    pub fn reset(&self) -> Result<(), String> {
        self.reset_marked(true)
    }

    /// [`Store::reset`], but the mark stays, so pairing stays off until a later reset finishes:
    /// for Remove all phones while a phone helper that may still pair is running.
    pub fn reset_keeping_mark(&self) -> Result<(), String> {
        self.reset_marked(false)
    }

    fn reset_marked(&self, unmark: bool) -> Result<(), String> {
        // Marked before waiting for the lock, so pairing is off from here on, and stays off if
        // anything below fails. The one change that takes back a folder others can open.
        let marked = Cell::new(false);
        let done = self.locked_in(|dir| mark_reset(dir, &marked), |lock| {
            // Counted first: a pairing that checks after this sees it, even if the delete fails.
            self.generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let done = self.vault.reset(lock, &marked, unmark);
            // Push tokens are in seen.json: one left behind is said (alerts() skips it anyway).
            let forgotten = match self.seen_file() {
                Some(file) => remove(&file).map_err(|error| format!("The phones are removed, but not their alert tokens: {error}")),
                None => {
                    self.seen_here.lock().unwrap_or_else(|poison| poison.into_inner()).clear();
                    Ok(())
                },
            };
            done.and(step(Step::Leave).and_then(|()| self.sync())).and(forgotten)
        });
        // Said whatever the files look like now: a pairing under way may yet write old phones back.
        done.map_err(|error| if marked.get() { error } else { format!("{error} {STILL_PAIRED}") })
    }
}

/// A phone's name as shown: one line, at most 40 characters, with no control characters and none
/// that print as nothing or reorder the text around them (zero-width, bidi overrides).
pub fn clean_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control() && !loomfox_core::visible::invisible(*c)).take(40).collect();
    let name = name.trim();
    if name.is_empty() { "Phone".into() } else { name.to_string() }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 32 bytes from exactly 64 lowercase hex digits, as [`hex`] writes them.
pub fn unhex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut out = [0u8; 32];
    for (ix, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[ix * 2..ix * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// `file`'s text, None when there is no file. Refused when it is a link, isn't yours, anyone
/// else can read it (as OpenSSH refuses such a key) or it is over `max` bytes. All of it is asked
/// of the opened file, so one swapped in meanwhile isn't read.
fn read_private(file: &Path, max: u64) -> Result<Option<String>, String> {
    use std::io::Read as _;
    let opened = match loomfox_host::private_files::open_private(file) {
        Ok(opened) => opened,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", file.display())),
    };
    let mut text = String::new();
    opened.take(max + 1).read_to_string(&mut text).map_err(|error| format!("{}: {error}", file.display()))?;
    if text.len() as u64 > max {
        return Err(format!("{} is too big.", file.display()));
    }
    Ok(Some(text))
}

/// A number no other scratch name of this process has.
fn next() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Writes `text` to `file` atomically, readable by you alone. The caller holds the lock (which
/// checked the folder) and flushes the folder afterwards ([`Store::sync`]).
fn write_private(file: &Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    let name = file.file_name().and_then(|name| name.to_str()).unwrap_or("file");
    let tmp = file.with_file_name(format!(".{name}.{}.{}.tmp", std::process::id(), next()));
    let written = loomfox_host::private_files::open_plain(&tmp, std::fs::OpenOptions::new().write(true).create_new(true)).and_then(|mut out| {
        out.write_all(text.as_bytes())?;
        out.sync_all()
    });
    written.and_then(|()| loomfox_host::private_files::replace(&tmp, file)).map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {error}", file.display())
    })
}

fn remove(file: &Path) -> Result<(), String> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {error}", file.display())),
        _ => Ok(()),
    }
}

/// [`GENERATION_FILE`] in `dir`: 0 when there is none.
fn read_generation(dir: &Path) -> Result<u64, String> {
    let file = dir.join(GENERATION_FILE);
    match read_private(&file, 64)? {
        None => Ok(0),
        Some(text) => text.trim().parse().map_err(|_| format!("{} is damaged.", file.display())),
    }
}

/// Counts a reset in `dir`, all at once (a scratch file flushed, then renamed into place; the
/// caller flushes the folder). One that can't be read is replaced by a number no listener could
/// have read from it.
fn count_reset(dir: &Path) -> Result<(), String> {
    let next = match read_generation(dir) {
        Ok(now) => now.wrapping_add(1),
        Err(_) => {
            let mut bytes = [0u8; 8];
            getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
            u64::from_le_bytes(bytes) | 1
        },
    };
    write_private(&dir.join(GENERATION_FILE), &format!("{next}\n"))
}

/// Deletes the scratch files [`write_private`] left in `dir` when Loomfox stopped partway. The
/// caller holds the lock, so none is still being written.
fn sweep(dir: &Path) -> Result<(), String> {
    let mut done = Ok(());
    for entry in std::fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))? {
        let entry = entry.map_err(|error| format!("{}: {error}", dir.display()))?;
        let name = entry.file_name();
        let ours = name.to_str().is_some_and(|name| {
            name.ends_with(".tmp") && [KEY_FILE, PHONES_FILE, GENERATION_FILE, "seen.json"].iter().any(|file| name.strip_prefix('.').and_then(|name| name.strip_prefix(file)).is_some_and(|rest| rest.starts_with('.')))
        });
        if ours {
            done = done.and(remove(&entry.path()));
        }
    }
    done
}

/// Whether nothing at all is at `path` (a dangling link is something).
fn missing(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// Turns pairing off in `dir` until a reset succeeds. The folder must be a real one of yours. One
/// opened up to others is left as open as it is: made private now, the old files in it would be
/// trusted.
fn mark_reset(dir: &Path, marked: &Cell<bool>) -> Result<(), String> {
    if missing(dir) {
        private_dir(dir)?;
    }
    if !loomfox_host::private_files::own_folder(dir).unwrap_or(false) {
        return Err(format!("{} isn't a folder of yours.", dir.display()));
    }
    // Yours alone, but perhaps not for you to write in (0500): then neither the mark nor the
    // deletes would work, and the old files stay trusted. It is trusted already, so giving
    // you back your own access trusts nothing new. If that fails, what comes next says so.
    let take_back = step(Step::TakeBack).is_ok();
    if take_back && loomfox_host::private_files::only_this_user(dir).unwrap_or(false) {
        let _ = loomfox_host::private_files::prepare_dir(dir);
    }
    // One that can't be written doesn't stop the reset, which tries again ([`Files::reset`]).
    marked.set(mark(dir).is_ok());
    // Lasts through a power loss where it can; the reset itself reports a failed flush.
    let _ = loomfox_host::private_files::sync_dir(dir);
    Ok(())
}

/// Puts [`RESET_FILE`] in `dir`. Whatever is there already serves.
fn mark(dir: &Path) -> Result<(), String> {
    step(Step::Mark)?;
    #[cfg(test)]
    if tests::DISK_FULL.get() {
        return Err("the disk is full (test)".into());
    }
    let file = dir.join(RESET_FILE);
    match loomfox_host::private_files::open_plain(&file, std::fs::OpenOptions::new().write(true).create_new(true)) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => Err(format!("{}: {error}", file.display())),
        _ => Ok(()),
    }
}

/// `phones.lock`, held until dropped. It keeps others out only while it is the file at that
/// path: in a folder others can write to, it can be deleted, and the next Loomfox makes its own.
pub struct Lock {
    dir: PathBuf,
    file: Option<std::fs::File>,
}

impl Lock {
    /// Waits at most [`LOCK_WAIT`], so a stuck holder can't freeze a caller for good. The file is
    /// opened again for each try, and only one still there once locked counts.
    fn take(dir: &Path) -> Result<Self, String> {
        let deadline = std::time::Instant::now() + lock_wait();
        let failed = |error: std::io::Error| format!("{}: {error}", dir.display());
        loop {
            let file = lock_file(dir)?;
            match file.try_lock() {
                Ok(()) if still_locked(&file, dir).map_err(failed)? => return Ok(Self { dir: dir.to_path_buf(), file: Some(file) }),
                Ok(()) | Err(std::fs::TryLockError::WouldBlock) => {},
                Err(std::fs::TryLockError::Error(error)) => return Err(failed(error)),
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!("{}: another Loomfox is changing the paired phones.", dir.display()));
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// Takes the lock file there now, if this one isn't it any more. This one is let go first:
    /// nobody holds one while waiting for another, so two can't wait for each other.
    fn keep(&mut self) -> Result<(), String> {
        step(Step::Relock)?;
        if self.file.as_ref().is_some_and(|file| still_locked(file, &self.dir).unwrap_or(false)) {
            return Ok(());
        }
        self.file = None;
        *self = Self::take(&self.dir)?;
        Ok(())
    }
}

fn still_locked(file: &std::fs::File, dir: &Path) -> std::io::Result<bool> {
    loomfox_core::platform::still_at(file, &dir.join(LOCK_FILE))
}

/// The lock file in `dir`, made if there is none.
fn lock_file(dir: &Path) -> Result<std::fs::File, String> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    loomfox_host::private_files::open_plain(&dir.join(LOCK_FILE), &mut options).map_err(|error| format!("{}: {error}", dir.display()))
}

/// Makes `dir` if there is none, yours alone (0700; on Windows an access list naming only you).
/// One that is there already must be yours alone as it stands: others may have been in it, so it
/// is refused ([`TAMPERED`]), not mended.
fn private_dir(dir: &Path) -> Result<(), String> {
    step(Step::Ready)?;
    if missing(dir) {
        // Made aside and renamed, so another Loomfox never sees it half made. When another made
        // it first, the rename fails and theirs is checked below. The lock file goes in before,
        // because a rename may replace a folder that is still empty.
        let aside = dir.with_file_name(format!(".bridge.{}.{}.tmp", std::process::id(), next()));
        loomfox_host::private_files::prepare_dir(&aside).map_err(|error| format!("{}: {error}", aside.display()))?;
        drop(lock_file(&aside)?);
        if let Err(error) = std::fs::rename(&aside, dir) {
            let _ = std::fs::remove_dir_all(&aside);
            if !dir.exists() {
                return Err(format!("{}: {error}", dir.display()));
            }
        }
    }
    if !loomfox_host::private_files::only_this_user(dir).unwrap_or(false) {
        return Err(TAMPERED.into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "store_model.rs"]
mod model;

#[cfg(test)]
mod tests {
    use super::*;

    /// The key file's and the phone list's text.
    fn files(dir: &Path) -> (String, String) {
        (std::fs::read_to_string(dir.join(KEY_FILE)).unwrap(), std::fs::read_to_string(dir.join(PHONES_FILE)).unwrap_or_default())
    }

    #[test]
    fn the_private_key_never_prints() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        let key = store.mac_key().unwrap();
        let read = Files { dir }.read().unwrap();
        let Read::Kept(bytes) = &read else { panic!("no record") };
        let printed = format!("{read:?} {key:?} {store:?}");
        assert!(!printed.contains(&hex(&key.private)), "{printed}");
        assert!(printed.contains(&format!("Kept(<{} bytes>)", bytes.len())));
    }

    #[test]
    fn the_key_and_the_phones_are_two_private_files_like_ssh() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        let key = store.mac_key().unwrap();
        store.add(&[7u8; 32], "Ren's iPhone").unwrap();
        let (key_file, phones) = files(&dir);
        assert!(key_file.lines().any(|line| line == hex(&key.private)), "{key_file}");
        let lines: Vec<&str> = phones.lines().filter(|line| !line.starts_with('#')).collect();
        assert_eq!(lines.len(), 1, "{phones}");
        assert!(lines[0].starts_with(&format!("{} ", hex(&[7u8; 32]))) && lines[0].ends_with(" Ren's iPhone"), "{phones}");
        for path in [dir.clone(), dir.join(KEY_FILE), dir.join(PHONES_FILE)] {
            assert!(loomfox_host::private_files::only_this_user(&path).unwrap(), "{}", path.display());
        }
        // Deleting a phone's line signs it out, as with authorized_keys.
        let kept: String = phones.lines().filter(|line| line.starts_with('#')).map(|line| format!("{line}\n")).collect();
        write_private(&dir.join(PHONES_FILE), &kept).unwrap();
        assert!(store.find(&[7u8; 32]).is_none());
        assert_eq!(store.mac_key().unwrap().public, key.public);
    }

    #[cfg(unix)]
    #[test]
    fn a_key_file_others_can_read_or_a_damaged_list_turns_pairing_off() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        store.mac_key().unwrap();
        store.add(&[7u8; 32], "Phone").unwrap();
        // Group-readable, as OpenSSH refuses an id_ed25519 that is.
        std::fs::set_permissions(dir.join(KEY_FILE), std::fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(store.state().unwrap(), State::Tampered);
        assert!(store.find(&[7u8; 32]).is_none(), "fails closed");
        assert!(store.add(&[8u8; 32], "Other").is_err());
        store.reset().unwrap();
        store.add(&[8u8; 32], "Other").unwrap();
        // A line that doesn't parse: off, never "fewer phones".
        let (_, phones) = files(&dir);
        write_private(&dir.join(PHONES_FILE), &format!("{phones}not a phone\n")).unwrap();
        assert_eq!(store.list().unwrap_err(), TAMPERED);
        // A folder others can open: off for reading and changing alike, and never mended on the
        // quiet. Only Remove all phones takes it back.
        store.reset().unwrap();
        store.add(&[8u8; 32], "Other").unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(store.find(&[8u8; 32]).is_none(), "fails closed");
        assert_eq!(store.state().unwrap(), State::Tampered);
        assert_eq!(store.add(&[9u8; 32], "Third").unwrap_err(), TAMPERED);
        assert_eq!(store.mac_key().unwrap_err(), TAMPERED);
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o755);
        store.reset().unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        store.add(&[9u8; 32], "Third").unwrap();
        // A link to the real key, or in the folder's place, is refused too.
        std::fs::rename(dir.join(KEY_FILE), tmp.path().join("key")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("key"), dir.join(KEY_FILE)).unwrap();
        assert!(store.find(&[9u8; 32]).is_none());
        store.reset().unwrap();
        store.add(&[9u8; 32], "Third").unwrap();
        std::fs::rename(&dir, tmp.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("moved"), &dir).unwrap();
        assert!(store.find(&[9u8; 32]).is_none());
        assert_eq!(store.add(&[8u8; 32], "Other").unwrap_err(), TAMPERED);
    }

    thread_local! {
        /// Makes [`mark`] fail on this thread, as a full disk does while deletes still work.
        pub(super) static DISK_FULL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Run once by a reset on this thread, when it has just made the folder private.
        pub(super) static BEFORE_KEEP: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    }

    #[test]
    fn a_reset_whose_mark_cant_be_written_still_deletes_the_old_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        let pair = || {
            let old = store.mac_key().unwrap().public;
            store.add(&[7u8; 32], "Phone").unwrap();
            old
        };
        let gone = || !dir.join(KEY_FILE).exists() && !dir.join(PHONES_FILE).exists() && store.find(&[7u8; 32]).is_none();
        // A private folder: the reset is whole.
        let old = pair();
        DISK_FULL.set(true);
        store.reset().unwrap();
        assert!(gone());
        assert_eq!(store.state().unwrap(), State::Ready);
        assert_ne!(store.mac_key().unwrap().public, old);
        // A delete fails too: the error says both.
        pair();
        let stuck = dir.join(".mac_key.1.0.tmp");
        std::fs::create_dir(&stuck).unwrap();
        let error = store.reset().unwrap_err();
        assert!(error.contains("the disk is full") && error.contains(".mac_key.1.0.tmp"), "{error}");
        assert!(store.find(&[7u8; 32]).is_none());
        std::fs::remove_dir(&stuck).unwrap();
        // One opened up to others: emptied, but left as it is, so pairing stays off until a reset
        // that can leave its mark.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let old = pair();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            store.reset().unwrap();
            assert!(gone());
            assert_off(&store);
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o755);
            DISK_FULL.set(false);
            assert_reset(&store, &dir, &old);
        }
    }

    #[test]
    fn a_reset_marks_again_once_it_holds_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        store.add(&[7u8; 32], "Phone").unwrap();
        let old = store.mac_key().unwrap().public;
        let stuck = dir.join(".mac_key.1.0.tmp");
        std::thread::scope(|scope| {
            let lock = Lock::take(&dir).unwrap();
            let waiting = scope.spawn(|| store.reset());
            while missing(&dir.join(RESET_FILE)) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            // Another Loomfox's reset ends here: it takes the mark both share.
            remove(&dir.join(RESET_FILE)).unwrap();
            std::fs::create_dir(&stuck).unwrap();
            drop(lock);
            assert!(waiting.join().unwrap().is_err());
        });
        assert_off(&store);
        std::fs::remove_dir(&stuck).unwrap();
        assert_reset(&store, &dir, &old);
    }

    /// Only yours, but you can't write in it: the mark and the deletes would both fail.
    #[cfg(unix)]
    #[test]
    fn a_reset_takes_back_a_private_folder_you_cant_write_in() {
        use std::os::unix::fs::PermissionsExt;
        for mode in [0o500, 0o400] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("bridge");
            let store = Store::new(dir.clone());
            let old = store.mac_key().unwrap().public;
            store.add(&[7u8; 32], "Phone").unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
            assert_reset(&store, &dir, &old);
            assert!(Store::new(dir.clone()).find(&[7u8; 32]).is_none(), "{mode:o}");
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }

    /// The same on Windows: an access list naming only you, but only to read.
    #[cfg(windows)]
    #[test]
    fn a_reset_takes_back_a_private_folder_you_cant_write_in() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        let old = store.mac_key().unwrap().public;
        store.add(&[7u8; 32], "Phone").unwrap();
        let user = std::env::var("USERNAME").unwrap();
        let read_only = std::process::Command::new("icacls").arg(&dir).args(["/inheritance:r", "/grant:r", &format!("{user}:(OI)(CI)RX")]).output().unwrap();
        assert!(read_only.status.success(), "{}", String::from_utf8_lossy(&read_only.stdout));
        assert!(std::fs::write(dir.join("probe"), "").is_err(), "can't be written in");
        assert!(store.find(&[7u8; 32]).is_some(), "still trusted: yours alone");
        assert_reset(&store, &dir, &old);
        assert!(Store::new(dir).find(&[7u8; 32]).is_none());
    }

    #[test]
    fn a_failed_reset_that_leaves_pairing_on_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        let old = store.mac_key().unwrap().public;
        store.add(&[7u8; 32], "Phone").unwrap();
        // No mark, and no turn at the lock to delete anything.
        let lock = Lock::take(&dir).unwrap();
        DISK_FULL.set(true);
        let error = store.reset().unwrap_err();
        assert!(store.find(&[7u8; 32]).is_some() && error.ends_with(STILL_PAIRED), "{error}");
        // It says so even with the list gone for now: a pairing that read it may write it back.
        let list = std::fs::read_to_string(dir.join(PHONES_FILE)).unwrap();
        std::fs::remove_file(dir.join(PHONES_FILE)).unwrap();
        let error = store.reset().unwrap_err();
        assert!(error.ends_with(STILL_PAIRED), "{error}");
        write_private(&dir.join(PHONES_FILE), &list).unwrap();
        // With the mark there, pairing is off, and nothing says otherwise.
        DISK_FULL.set(false);
        let error = store.reset().unwrap_err();
        assert!(!error.contains(STILL_PAIRED), "{error}");
        assert_off(&store);
        drop(lock);
        assert_reset(&store, &dir, &old);
    }

    /// Another Loomfox's lock file in place of the one there, already held: put there in one
    /// step, so nobody waiting can take it first.
    fn replace_lock(dir: &Path) -> std::fs::File {
        let new = dir.join("new.lock");
        let lock = std::fs::File::create(&new).unwrap();
        lock.try_lock().unwrap();
        std::fs::rename(&new, dir.join(LOCK_FILE)).unwrap();
        lock
    }

    /// Whoever waits for a lock file that is then deleted waits for the one in its place.
    #[test]
    fn a_deleted_lock_file_lets_no_waiter_in() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        store.add(&[7u8; 32], "Phone").unwrap();
        let first = Lock::take(&dir).unwrap();
        let waiter = std::thread::spawn({
            let store = Store::new(dir.clone());
            move || store.add(&[8u8; 32], "Other").map(|_| ())
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        let second = replace_lock(&dir);
        drop(first);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(!waiter.is_finished() && store.list().unwrap().len() == 1, "it changed the files while another held the lock");
        drop(second);
        waiter.join().unwrap().unwrap();
        assert_eq!(store.list().unwrap().len(), 2);
    }

    /// Another user deletes the lock file during a reset, so a second Loomfox, which read the old
    /// files, writes them back under a lock of its own. The reset waits for it, and they go.
    #[test]
    fn a_reset_outlasts_a_change_under_another_lock_file() {
        for lets_go in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("bridge");
            let store = Store::new(dir.clone());
            let old = store.mac_key().unwrap().public;
            store.add(&[7u8; 32], "Phone").unwrap();
            let (at, held) = (dir.clone(), std::sync::Arc::new(Mutex::new(None)));
            let keep = held.clone();
            let files = [KEY_FILE, PHONES_FILE].map(|name| (dir.join(name), std::fs::read_to_string(dir.join(name)).unwrap()));
            BEFORE_KEEP.set(Some(Box::new(move || {
                let other = replace_lock(&at);
                if !lets_go {
                    *keep.lock().unwrap() = Some(other);
                    return;
                }
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    for (file, text) in files {
                        write_private(&file, &text).unwrap();
                    }
                    drop(other);
                });
            })));
            let done = store.reset();
            if lets_go {
                done.unwrap();
                // Long enough for a change the reset didn't wait for to land.
                std::thread::sleep(std::time::Duration::from_millis(800));
                assert!(store.list().unwrap().is_empty() && store.find(&[7u8; 32]).is_none(), "the old phone is let in after a reset that worked");
            } else {
                // The other never finishes: no success, and pairing stays off.
                assert!(done.unwrap_err().contains("another Loomfox"));
                assert_off(&store);
                held.lock().unwrap().take();
            }
            assert_reset(&store, &dir, &old);
        }
    }

    /// A folder whose permissions can't be given back: locked in Finder, say.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_reset_of_a_locked_folder_says_phones_may_still_be_let_in() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        let old = store.mac_key().unwrap().public;
        store.add(&[7u8; 32], "Phone").unwrap();
        let flag = |flag: &str| assert!(std::process::Command::new("/usr/bin/chflags").arg(flag).arg(&dir).status().unwrap().success());
        flag("uchg");
        let (reset, found) = (store.reset(), store.find(&[7u8; 32]));
        flag("nouchg");
        let error = reset.unwrap_err();
        assert!(found.is_some() && error.ends_with(STILL_PAIRED), "{error}");
        assert_reset(&store, &dir, &old);
    }

    /// Pairing is off, and phone 7 (paired before) isn't let in.
    fn assert_off(store: &Store) {
        assert_eq!(store.state().unwrap(), State::Tampered);
        assert!(store.find(&[7u8; 32]).is_none(), "authorises nobody");
        assert_eq!(store.list().unwrap_err(), TAMPERED);
    }

    /// Resets that succeed: a private folder, a new key and nobody paired.
    fn assert_reset(store: &Store, dir: &Path, old: &[u8; 32]) {
        store.reset().unwrap();
        assert!(!dir.join(RESET_FILE).exists());
        assert!(loomfox_host::private_files::only_this_user(dir).unwrap());
        assert!(store.list().unwrap().is_empty());
        assert_ne!(store.mac_key().unwrap().public, *old);
        store.add(&[8u8; 32], "Other").unwrap();
    }

    /// Makes the next reset of a folder fail, and gives back what clears the way again.
    type Hinder<'a> = &'a dyn Fn(&Path) -> Box<dyn FnOnce()>;

    #[test]
    fn a_reset_that_fails_leaves_pairing_off() {
        let held = |dir: &Path| {
            let lock = Lock::take(dir).unwrap();
            Box::new(move || drop(lock)) as Box<dyn FnOnce()>
        };
        let lock_is_a_folder = |dir: &Path| {
            let lock = dir.join("phones.lock");
            std::fs::remove_file(&lock).unwrap();
            std::fs::create_dir(&lock).unwrap();
            Box::new(move || std::fs::remove_dir(lock).unwrap()) as Box<dyn FnOnce()>
        };
        // A scratch file's name on a folder: that delete fails.
        let undeletable = |dir: &Path| {
            let stuck = dir.join(".mac_key.1.0.tmp");
            std::fs::create_dir(&stuck).unwrap();
            Box::new(move || std::fs::remove_dir(stuck).unwrap()) as Box<dyn FnOnce()>
        };
        let ways: [Hinder; 3] = [&held, &lock_is_a_folder, &undeletable];
        for opened_up in [false, true] {
            for (n, way) in ways.iter().enumerate() {
                let tmp = tempfile::tempdir().unwrap();
                let dir = tmp.path().join("bridge");
                let store = Store::new(dir.clone());
                let old = store.mac_key().unwrap().public;
                store.add(&[7u8; 32], "Phone").unwrap();
                if opened_up {
                    #[cfg(unix)]
                    std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
                    #[cfg(not(unix))]
                    continue;
                }
                let clear = way(&dir);
                assert!(store.reset().is_err(), "way {n}");
                assert_off(&store);
                // Another Loomfox, or this one restarted, sees the same.
                assert_off(&Store::new(dir.clone()));
                clear();
                assert_off(&store);
                assert_eq!(store.add(&[8u8; 32], "Other").unwrap_err(), TAMPERED);
                assert_eq!(store.mac_key().unwrap_err(), TAMPERED);
                assert_reset(&store, &dir, &old);
            }
        }
    }

    #[test]
    fn a_file_over_the_cap_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        store.add(&[7u8; 32], "Phone").unwrap();
        let (_, phones) = files(&dir);
        let padded = |len: u64| format!("{phones}#{}", "x".repeat(len as usize - phones.len() - 1));
        write_private(&dir.join(PHONES_FILE), &padded(FILE_MAX)).unwrap();
        assert!(store.find(&[7u8; 32]).is_some());
        write_private(&dir.join(PHONES_FILE), &padded(FILE_MAX + 1)).unwrap();
        assert!(store.find(&[7u8; 32]).is_none());
        assert_eq!(store.state().unwrap(), State::Tampered);
    }

    #[test]
    fn scratch_files_a_crash_left_go_at_launch_and_on_reset() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        store.tidy();
        assert!(!dir.exists(), "tidying makes nothing");
        store.add(&[7u8; 32], "Phone").unwrap();
        let left = [".mac_key.1.0.tmp", ".authorized_phones.1.1.tmp", ".seen.json.1.2.tmp"].map(|name| dir.join(name));
        let leave = || left.iter().for_each(|file| std::fs::write(file, "secret").unwrap());
        let gone = || left.iter().all(|file| !file.exists());
        std::fs::write(dir.join("notes.tmp"), "not ours").unwrap();
        leave();
        store.tidy();
        assert!(gone());
        assert!(store.find(&[7u8; 32]).is_some(), "the phones stay");
        leave();
        store.reset().unwrap();
        assert!(gone());
        assert!(dir.join("notes.tmp").exists());
    }

    #[test]
    fn hex_is_64_lowercase_digits_and_names_show_as_they_read() {
        assert_eq!(unhex32(&"0a".repeat(32)), Some([10u8; 32]));
        for bad in ["0A".repeat(32), "+a".repeat(32), "0a".repeat(31), "0a".repeat(33), format!("{} ", "0a".repeat(31) + "0")] {
            assert!(unhex32(&bad).is_none(), "{bad}");
        }
        assert_eq!(clean_name("\u{202e}Ren\u{200b}'s\u{2066} \u{feff}iPhone\u{7}"), "Ren's iPhone");
        assert_eq!(clean_name("\u{200b}\u{202e}"), "Phone");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_lock_or_seen_file_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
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
        let tmp = tempfile::tempdir().unwrap();
        let stores: Vec<_> = (0..2).map(|_| Store::new(tmp.path().join("bridge"))).collect();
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


    #[test]
    fn two_stores_making_the_folder_at_once_share_one() {
        for _ in 0..100 {
            let tmp = tempfile::tempdir().unwrap();
            let stores: Vec<_> = (0..4).map(|_| Store::new(tmp.path().join("bridge"))).collect();
            let start = std::sync::Barrier::new(stores.len());
            let keys: Vec<[u8; 32]> = std::thread::scope(|scope| {
                let made: Vec<_> = stores.iter().map(|store| scope.spawn(|| { start.wait(); store.mac_key().unwrap().public })).collect();
                made.into_iter().map(|key| key.join().unwrap()).collect()
            });
            assert!(keys.iter().all(|key| *key == keys[0]));
            assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1, "no folder left aside");
        }
    }

    #[test]
    fn the_macs_key_is_made_once_and_works_in_a_handshake() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().join("bridge"));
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
        // Remove all phones: a new key, like a new host key, and no phone from before.
        store.add(&[7u8; 32], "Phone").unwrap();
        store.reset().unwrap();
        assert_ne!(store.mac_key().unwrap().public, one.public);
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn phones_are_added_seen_and_signed_out() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        let key = [7u8; 32];
        assert!(store.find(&key).is_none());
        store.add(&key, "Ren's\niPhone").unwrap();
        assert_eq!(store.find(&key).unwrap().name, "Ren'siPhone");
        let before = files(&dir);
        // A connection is noted beside the list, never in it.
        store.seen(&key, "Wi-Fi");
        assert_eq!(store.list().unwrap()[0].via, "Wi-Fi");
        assert_eq!(files(&dir), before);
        assert!(store.remove(&hex(&key)).unwrap());
        assert!(!store.remove(&hex(&key)).unwrap());
        assert!(store.find(&key).is_none());
        assert_ne!(files(&dir), before);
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
        for left in [Read::Tampered, Read::Kept(b"garbage".to_vec()), Read::Kept(br#"{"v":2,"mac_private":"","phones":[]}"#.to_vec())] {
            let store = Store::in_memory(MemoryVault::holding(left.clone()));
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

    #[test]
    fn a_pairing_from_before_another_processs_reset_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let listening = Store::new(dir.clone());
        // No file yet, as in an install from before generations: 0.
        assert_eq!(listening.generation(), Ok(0));
        listening.mac_key().unwrap();
        let began = listening.generation().unwrap();
        // Another process resets the same files with a store of its own.
        let other = Store::new(dir.clone());
        other.reset().unwrap();
        assert_eq!(other.generation(), Ok(began + 1));
        assert_eq!(listening.generation(), Ok(began + 1), "read from the disk, not counted here");
        assert_eq!(listening.add_if(&[8u8; 32], "Late", began, || true), Ok(None));
        assert!(listening.list().unwrap().is_empty());
        assert!(!dir.join(KEY_FILE).exists(), "a refused pairing writes nothing, not even a new key");
        // A pairing that began after the reset is kept, by either store.
        let now = listening.generation().unwrap();
        assert!(listening.add_if(&[9u8; 32], "Now", now, || true).unwrap().is_some());
        assert_eq!(other.list().unwrap().len(), 1);
    }

    #[test]
    fn the_reset_generation_is_a_private_file_written_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        store.add(&[7u8; 32], "iPhone").unwrap();
        store.reset().unwrap();
        store.reset().unwrap();
        let file = dir.join(GENERATION_FILE);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "2\n");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
        // No scratch file is left beside it, and a crash's leftover one is swept.
        let names = || std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        assert!(!names().iter().any(|name| name.ends_with(".tmp")), "{:?}", names());
        write_private(&dir.join(format!(".{GENERATION_FILE}.1.1.tmp")), "9\n").unwrap();
        store.tidy();
        assert!(!names().iter().any(|name| name.ends_with(".tmp")), "{:?}", names());
        // A damaged one: nothing pairs, and Remove all phones writes a new one.
        std::fs::write(&file, "garbage\n").unwrap();
        assert!(store.generation().is_err());
        assert_eq!(store.add_if(&[8u8; 32], "Late", 2, || true), Ok(None));
        store.reset().unwrap();
        let now = store.generation().unwrap();
        assert!(store.add_if(&[8u8; 32], "Now", now, || true).unwrap().is_some());
    }

    #[test]
    fn a_reset_keeping_its_mark_leaves_pairing_off_until_a_full_one() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bridge");
        let store = Store::new(dir.clone());
        store.add(&[7u8; 32], "iPhone").unwrap();
        store.reset_keeping_mark().unwrap();
        assert!(store.reset_pending());
        assert!(store.listed_anyway().unwrap().is_empty());
        assert_eq!(store.list().unwrap_err(), TAMPERED);
        assert!(store.add(&[8u8; 32], "Late").is_err());
        assert_eq!(store.generation(), Ok(1), "counted all the same");
        store.reset().unwrap();
        assert!(!store.reset_pending());
        store.add(&[8u8; 32], "Now").unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
    }
}
