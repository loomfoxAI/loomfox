//! Records of what the app, or the session host for a bot's own session, wrote: kept in Loomfox's
//! state folder, never the company folder bots can write. Mail, task chat, activity and
//! approvals are read as their files say, then count as written by who they name only when a
//! record here matches them ([`is_kept`]). A record is an item's id and digest, in a small file
//! named by the id under `kept/<kind>/<folder key>/`, or a line of `<folder key>.log` for
//! activity and task chat; the folder key
//! ([`crate::fs::folder_key`]) changes when the folder is made again, so old records never vouch
//! for a new folder at the same path.
//!
//! A process that vouches ([`crate::channel::vouch_for_own_posts`]: the app, the session host)
//! writes records itself. The command line asks the session host ([`keep_through`]), which
//! tells the caller's session from the kernel and keeps an item only as that session's own.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// What a record is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Mail,
    Chat,
    Activity,
    /// Who asked for an approval, and what.
    Request,
    /// Your decision on an approval.
    Decision,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mail => "mail",
            Self::Chat => "chat",
            Self::Activity => "activity",
            Self::Request => "request",
            Self::Decision => "decision",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Mail, Self::Chat, Self::Activity, Self::Request, Self::Decision].into_iter().find(|kind| kind.as_str() == text)
    }
}

/// Where every record is: `kept/` in the state folder, the same for every thread of a process
/// (a thread a test points at a state folder of its own still reads what another wrote). Debug
/// builds take `LOOMFOX_KEPT_DIR`, so a test and the commands it runs share one.
fn root() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("LOOMFOX_KEPT_DIR").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let state = crate::platform::trusted_state_dir()?;
    Some(state.join("kept"))
}

/// [`root`], for tests that run commands: what to give them as `LOOMFOX_KEPT_DIR`.
pub fn root_dir() -> Option<PathBuf> {
    root()
}

/// The folder of `kind`'s records for the folder `scope` (a company, a project's tasks).
fn dir(kind: Kind, scope: &Path) -> Option<PathBuf> {
    let key = crate::fs::folder_key(scope)?;
    Some(root()?.join(kind.as_str()).join(key))
}

/// Kinds with a record for every line of a long file (activity, task chat) are kept as one log
/// per folder, `<folder key>.log`, one `id digest` line each, read in one go; the others as a
/// file per id, as one item is looked up at a time.
fn logged(kind: Kind) -> bool {
    matches!(kind, Kind::Activity | Kind::Chat)
}

fn log_file(kind: Kind, scope: &Path) -> Option<PathBuf> {
    Some(dir(kind, scope)?.with_extension("log"))
}

/// An id is a file name: letters, digits, `-`, `_` and `.`, not starting with a dot.
fn plain(id: &str) -> bool {
    !id.is_empty() && id.len() <= 200 && !id.starts_with('.') && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A digest of `value` as JSON: what a record holds, so a copy edited afterwards matches none.
pub fn digest(value: &impl Serialize) -> String {
    use sha2::Digest;
    let text = serde_json::to_string(value).unwrap_or_default();
    sha2::Sha256::digest(text.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Writes the record, in a process that vouches; nothing otherwise. The first record of an id
/// stays, unless `replace` (a decision the app changes, as a browser step taken).
fn write(kind: Kind, scope: &Path, id: &str, digest: &str, replace: bool) {
    if !crate::channel::vouching() || !plain(id) {
        return;
    }
    mark_began();
    if logged(kind) {
        // The first line of an id is the one read; several writers append whole lines.
        if let Some(log) = log_file(kind, scope)
            && log.parent().is_some_and(|parent| std::fs::create_dir_all(parent).is_ok())
        {
            let _ = crate::fs::append_line(&log, format!("{id} {digest}\n").as_bytes());
        }
        return;
    }
    let Some(dir) = dir(kind, scope) else { return };
    let file = dir.join(id);
    if !replace && std::fs::symlink_metadata(&file).is_ok() {
        return;
    }
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = crate::write_atomic(&file, digest.as_bytes());
    }
}

/// Keeps `id` with `digest` as this vouching process writes it (the host, for its caller's own
/// session). Nothing in a process that doesn't vouch.
pub fn keep_vouched(kind: Kind, scope: &Path, id: &str, digest: &str) {
    write(kind, scope, id, digest, false);
}

/// [`keep_vouched`], over a record already there: for a decision, which the app may change.
pub(crate) fn replace_vouched(kind: Kind, scope: &Path, id: &str, digest: &str) {
    write(kind, scope, id, digest, true);
}

/// Keeps what this process just wrote: itself when it vouches, else through the session host
/// ([`keep_through`]) with `item`, the whole of it, from which the host works out the record
/// again after checking who it is by. Best effort: an item that isn't kept reads as unverified.
pub(crate) fn keep(kind: Kind, scope: &Path, id: &str, digest: &str, item: &serde_json::Value) {
    if crate::channel::vouching() {
        write(kind, scope, id, digest, false);
    } else if let Some(keeper) = KEEPER.get() {
        let _ = keeper(kind, scope, item);
    }
}

/// [`keep`], over a record already there: who asked for an approval may change as it waits (a
/// folder ask names the first bot still waiting).
pub(crate) fn keep_replacing(kind: Kind, scope: &Path, id: &str, digest: &str, item: &serde_json::Value) {
    if crate::channel::vouching() {
        write(kind, scope, id, digest, true);
    } else if let Some(keeper) = KEEPER.get() {
        let _ = keeper(kind, scope, item);
    }
}

/// How a process that doesn't vouch (the command line) has what it wrote kept: the session host
/// is asked. Set once, at start.
pub fn keep_through(keeper: fn(Kind, &Path, &serde_json::Value) -> bool) {
    let _ = KEEPER.set(keeper);
}

static KEEPER: std::sync::OnceLock<fn(Kind, &Path, &serde_json::Value) -> bool> = std::sync::OnceLock::new();

/// Whether `id` was kept with `digest` for `scope`.
pub fn is_kept(kind: Kind, scope: &Path, id: &str, digest: &str) -> bool {
    if logged(kind) {
        return all(kind, scope).get(id).is_some_and(|kept| kept == digest);
    }
    plain(id) && dir(kind, scope).and_then(|dir| crate::read_regular(&dir.join(id))).is_some_and(|kept| kept == digest)
}

/// Every id kept for `scope`, with its digest: for a whole file's worth at once.
pub fn all(kind: Kind, scope: &Path) -> std::collections::HashMap<String, String> {
    if logged(kind) {
        let text = log_file(kind, scope).and_then(|log| crate::read_regular(&log)).unwrap_or_default();
        let mut kept = std::collections::HashMap::new();
        for (id, digest) in text.lines().filter_map(|line| line.split_once(' ')) {
            kept.entry(id.to_string()).or_insert_with(|| digest.to_string());
        }
        return kept;
    }
    let Some(dir) = dir(kind, scope) else { return Default::default() };
    crate::list_dir(&dir)
        .into_iter()
        .filter(|entry| !entry.is_dir && plain(&entry.name))
        .filter_map(|entry| Some((entry.name, crate::read_regular(&entry.path)?)))
        .collect()
}

/// When Loomfox began keeping records here (RFC 3339): what is older was written before it
/// could, so its absence of a record says nothing. None until the first record.
pub fn began() -> Option<String> {
    crate::read_regular(&root()?.join("began")).map(|text| text.trim().to_string()).filter(|text| !text.is_empty())
}

fn mark_began() {
    let Some(root) = root() else { return };
    let file = root.join("began");
    if std::fs::symlink_metadata(&file).is_err() && std::fs::create_dir_all(&root).is_ok() {
        let _ = crate::write_atomic(&file, crate::time::now().as_bytes());
    }
}

/// Which messages a company's mailboxes (`scope`, the company) handed over: `taken` when one was delivered, not when it
/// was put back because it couldn't be. Kept with the records, never in the box a bot can move
/// files in, so a message moved back to waiting by hand is delivered once only ([`delivered`]).
pub(crate) fn note_delivery(scope: &Path, id: &str, taken: bool) {
    let Some(file) = delivery_log(scope) else { return };
    if !plain(id) {
        return;
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let line = format!("{} {id}\n", if taken { "take" } else { "back" });
    let _ = crate::fs::append_line(&file, line.as_bytes());
}

/// The ids `scope` delivered and didn't put back ([`note_delivery`]).
pub(crate) fn delivered(scope: &Path) -> std::collections::HashSet<String> {
    let text = delivery_log(scope).and_then(|file| crate::read_regular(&file)).unwrap_or_default();
    let mut out = std::collections::HashSet::new();
    for (what, id) in text.lines().filter_map(|line| line.split_once(' ')) {
        match what {
            "take" => out.insert(id.to_string()),
            _ => out.remove(id),
        };
    }
    out
}

fn delivery_log(scope: &Path) -> Option<PathBuf> {
    let key = crate::fs::folder_key(scope)?;
    Some(root()?.join("delivered").join(format!("{key}.log")))
}

/// Marks bot `fox` of `company` as a hire waiting for you, with the records, never in the bot's
/// own folder: it waits until your decision on its hire clears the mark ([`clear_hiring`]),
/// whatever its `fox.toml` or the approval's file says. Any process may mark: a mark only takes
/// trust away.
pub(crate) fn mark_hiring(company: &Path, fox: &str) {
    let Some(dir) = hiring_dir(company) else { return };
    if plain(fox) && std::fs::create_dir_all(&dir).is_ok() {
        let _ = crate::write_atomic(&dir.join(fox), b"");
    }
}

/// Clears [`mark_hiring`]'s mark: you decided the hire (only a process that vouches clears it).
pub(crate) fn clear_hiring(company: &Path, fox: &str) {
    if crate::channel::vouching()
        && plain(fox)
        && let Some(dir) = hiring_dir(company)
    {
        let _ = std::fs::remove_file(dir.join(fox));
    }
}

/// The bots of `company` marked as hires waiting for you ([`mark_hiring`]).
pub(crate) fn hiring(company: &Path) -> std::collections::HashSet<String> {
    let Some(dir) = hiring_dir(company) else { return Default::default() };
    crate::list_dir(&dir).into_iter().filter(|entry| !entry.is_dir && plain(&entry.name)).map(|entry| entry.name).collect()
}

fn hiring_dir(company: &Path) -> Option<PathBuf> {
    let key = crate::fs::folder_key(company)?;
    Some(root()?.join("hiring").join(key))
}

/// Keeps that bot `fox` of `company` is hired: you hired it in the app, or it was hired when
/// these records began ([`migrate_hired`]). By its folder as it is on disk ([`hire_key`]), so
/// a folder made outside the app (or one put in its place) has none and waits as a hire
/// ([`hired`]). Only a process that vouches keeps one.
pub(crate) fn note_hired(company: &Path, fox: &str) {
    if !crate::channel::vouching() || !plain(fox) {
        return;
    }
    let Ok(folder) = crate::fox::fox_dir(company, fox) else { return };
    let (Some(dir), Some(key)) = (hired_dir(company), hire_key(&folder)) else { return };
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = crate::write_atomic(&dir.join(key), fox.as_bytes());
    }
}

/// Drops [`note_hired`]'s record of bot `fox`'s folder as it is now: it was fired, and only
/// you bring it back.
pub(crate) fn forget_hired(company: &Path, fox: &str) {
    if crate::channel::vouching()
        && plain(fox)
        && let Ok(folder) = crate::fox::fox_dir(company, fox)
        && let (Some(dir), Some(key)) = (hired_dir(company), hire_key(&folder))
    {
        let _ = std::fs::remove_file(dir.join(key));
    }
}

/// Keeps the identity of bot `fox`'s folder as [`crate::fire::fire`] moved it to `moved` (its
/// inode and birth time, which a move keeps), so bringing it back ([`brought_back_as_fired`])
/// counts it hired only when the very folder comes back.
pub(crate) fn note_fired(company: &Path, fox: &str, moved: &Path) {
    if !crate::channel::vouching() || !plain(fox) {
        return;
    }
    let (Some(dir), Some(which)) = (fired_dir(company), folder_identity(moved)) else { return };
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = crate::write_atomic(&dir.join(fox), which.as_bytes());
    }
}

/// Whether the folder of bot `fox` in `company` now is the one [`note_fired`] kept, and drops
/// that record.
pub(crate) fn brought_back_as_fired(company: &Path, fox: &str) -> bool {
    let Some(dir) = fired_dir(company).filter(|_| plain(fox)) else { return false };
    let file = dir.join(fox);
    let kept = crate::read_regular(&file);
    let now = crate::fox::fox_dir(company, fox).ok().and_then(|folder| folder_identity(&folder));
    let _ = std::fs::remove_file(&file);
    kept.is_some_and(|kept| Some(kept.trim()) == now.as_deref())
}

fn fired_dir(company: &Path) -> Option<PathBuf> {
    let key = hire_key(company)?;
    Some(root()?.join("fired").join(key))
}

/// The folder at `path` itself, wherever it is moved on the same disk: its inode and birth time.
fn folder_identity(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok().filter(std::fs::Metadata::is_dir)?;
    #[cfg(unix)]
    let which = {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{:?}", meta.ino(), meta.created().ok())
    };
    #[cfg(not(unix))]
    let which = format!("{:?}", meta.created().ok()?);
    Some(which)
}

/// The folders (as [`hire_key`] names them) of `company`'s hired bots, each with the id it was
/// hired as
/// ([`note_hired`]); None until these records began ([`migrate_hired`]), when every bot is as
/// its `fox.toml` says. Once they began, a company whose records can't be found has none.
pub(crate) fn hired(company: &Path) -> Option<std::collections::HashMap<String, String>> {
    if !began_hiring() {
        return None;
    }
    let Some(dir) = hired_dir(company) else { return Some(Default::default()) };
    Some(
        crate::list_dir(&dir)
            .into_iter()
            .filter(|entry| !entry.is_dir && plain(&entry.name))
            .filter_map(|entry| Some((entry.name.clone(), crate::read_regular(&dir.join(&entry.name))?.trim().to_string())))
            .collect(),
    )
}

fn hired_dir(company: &Path) -> Option<PathBuf> {
    let key = hire_key(company)?;
    Some(root()?.join("hired").join(key))
}

/// A key for the folder at `path` for records of hired bots: its real path, inode and birth
/// time, as [`crate::fs::folder_key`] but without the device number, which the system may give
/// a disk anew when it is mounted again: a lost key here would stop the whole team.
pub(crate) fn hire_key(path: &Path) -> Option<String> {
    let real = std::fs::canonicalize(path).ok()?;
    let meta = std::fs::metadata(&real).ok().filter(std::fs::Metadata::is_dir)?;
    #[cfg(unix)]
    let which = {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{:?}", meta.ino(), meta.created().ok())
    };
    #[cfg(not(unix))]
    let which = format!("{:?}", meta.created().ok()?);
    let text = format!("{}\n{which}", real.display());
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    Some(format!("{hash:016x}"))
}

/// The mark that [`migrate_hired`] ran, one for the whole state folder: from then on a bot is
/// hired only with a record, wherever its folder is.
fn began_file() -> Option<PathBuf> {
    Some(root()?.join("hired").join("began"))
}

#[cfg(not(test))]
fn began_hiring() -> bool {
    began_file().is_some_and(|file| std::fs::symlink_metadata(file).is_ok())
}

/// In this crate's tests, whose threads share one state folder, records began only for the
/// test that ran [`migrate_hired`].
#[cfg(test)]
fn began_hiring() -> bool {
    BEGAN_HERE.with(std::cell::Cell::get)
}

#[cfg(test)]
thread_local! {
    static BEGAN_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The Loomfox folders a process's state folder serves, for [`migrate_hired`]: `root` (where it
/// runs now), `~/loomfox` in `$HOME`, and `loomfox` in your home as the system gives it, which
/// the state folder of a release build is in whatever `$HOME` says.
pub fn roots_served(root: Option<PathBuf>) -> Vec<PathBuf> {
    roots_of(root, crate::Loomfox::default_root(), crate::platform::system_home().map(|home| home.join("loomfox")))
}

fn roots_of(root: Option<PathBuf>, home: Option<PathBuf>, system: Option<PathBuf>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for root in [root, home, system].into_iter().flatten() {
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

/// Once, by a process that vouches: keeps every bot hired now in every company under each of
/// `roots` (Loomfox folders, which may not be there yet; give every one this state folder
/// serves, so none is left without records) as hired ([`note_hired`]), but not one still
/// waiting for you (its `fox.toml`, a hiring mark, or a hire approval that waits), then marks
/// that records of hired bots began. From then on a bot folder with no record waits as a hire,
/// whatever its `fox.toml` says.
pub fn migrate_hired(roots: &[PathBuf]) {
    let Some(marker) = began_file() else { return };
    if !crate::channel::vouching() || began_hiring() {
        return;
    }
    for loomfox in roots.iter().filter_map(|root| crate::Loomfox::open(root).ok()) {
        for company in loomfox.globes().iter().flat_map(crate::Globe::companies) {
            let waiting: std::collections::HashSet<String> = crate::approval::list(&company.path)
                .into_iter()
                .filter(|item| item.kind == crate::approval::Kind::Hire && !item.status.decided())
                .filter_map(|item| item.hire.map(|hire| hire.fox))
                .collect();
            for fox in company.foxes() {
                if !fox.pending && !waiting.contains(&fox.id) {
                    note_hired(&company.path, &fox.id);
                }
            }
        }
    }
    #[cfg(test)]
    {
        let _ = &marker;
        BEGAN_HERE.with(|began| began.set(true));
    }
    #[cfg(not(test))]
    if marker.parent().is_some_and(|dir| std::fs::create_dir_all(dir).is_ok()) {
        let _ = crate::write_atomic(&marker, crate::time::now().as_bytes());
    }
}

/// Removes `id`'s record: its item is gone.
pub(crate) fn forget(kind: Kind, scope: &Path, id: &str) {
    if crate::channel::vouching()
        && plain(id)
        && let Some(dir) = dir(kind, scope)
    {
        let _ = std::fs::remove_file(dir.join(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_vouches_only_for_its_own_digest_and_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path().join("co");
        std::fs::create_dir_all(&company).unwrap();
        let mine = digest(&("a", 1));
        keep_vouched(Kind::Mail, &company, "m1", &mine);
        assert!(is_kept(Kind::Mail, &company, "m1", &mine));
        assert!(!is_kept(Kind::Mail, &company, "m1", &digest(&("a", 2))), "an edited copy");
        assert!(!is_kept(Kind::Chat, &company, "m1", &mine), "another kind");
        keep_vouched(Kind::Mail, &company, "m1", &digest(&("b", 1)));
        assert!(is_kept(Kind::Mail, &company, "m1", &mine), "the first record of an id stays");
        for id in ["../x", ".hidden", "a/b", ""] {
            keep_vouched(Kind::Mail, &company, id, &mine);
            assert!(!is_kept(Kind::Mail, &company, id, &mine), "{id}");
        }
        // The folder made again at the same path: nothing kept for the old one counts.
        std::fs::remove_dir_all(&company).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        std::fs::create_dir_all(&company).unwrap();
        assert!(!is_kept(Kind::Mail, &company, "m1", &mine));
        // A logged kind: the first line of an id is the one that counts.
        keep_vouched(Kind::Activity, &company, "a1", &mine);
        keep_vouched(Kind::Activity, &company, "a1", &digest(&("b", 1)));
        assert!(is_kept(Kind::Activity, &company, "a1", &mine) && all(Kind::Activity, &company).len() == 1);
        assert!(!is_kept(Kind::Chat, &company, "a1", &mine));
    }

    /// Once records of hired bots begin, a bot is hired only with one: the bots hired then keep
    /// working, but a folder a bot makes itself, one put in a hired bot's place and a hire still
    /// waiting all wait for you, whatever their `fox.toml` says. Your hire in the app records it.
    #[test]
    fn a_bot_is_hired_only_with_a_record_once_they_begin() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("loomfox");
        let globe = root.join("globes/demo");
        std::fs::create_dir_all(&globe).unwrap();
        let company = crate::project::create_company(&globe, "Kitsune Studio").unwrap();
        let bot = |id: &str, extra: &str| {
            let dir = company.join("foxes").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n{extra}")).unwrap();
        };
        let pending = || crate::Company::open(&company).unwrap().foxes().into_iter().map(|fox| (fox.id, fox.pending)).collect::<std::collections::BTreeMap<_, _>>();
        bot("ren", "");
        bot("sora", "status = \"pending\"\n");
        bot("kit", "");
        let filed = crate::approval::create(&company, &crate::approval::NewApproval {
            kind: crate::approval::Kind::Hire,
            title: "Hire Kit".into(),
            requested_by: crate::fox::GOD.into(),
            hire: Some(crate::approval::Hire { fox: "kit".into(), name: "Kit".into(), ..Default::default() }),
            ..Default::default()
        })
        .unwrap();
        // Before: as each fox.toml says.
        assert!(!pending()["kit"]);
        migrate_hired(std::slice::from_ref(&root));
        assert_eq!(pending(), [("kit".into(), true), ("ren".into(), false), ("sora".into(), true)].into(), "the hire that waits isn't hired by the move");
        // A bot's own folder, and one put in Ren's place: waiting.
        bot("mira", "");
        std::fs::rename(company.join("foxes/ren"), tmp.path().join("ren-old")).unwrap();
        bot("ren", "");
        assert_eq!((pending()["mira"], pending()["ren"]), (true, true));
        migrate_hired(std::slice::from_ref(&root));
        assert!(pending()["mira"], "it runs once");
        // Each waits with a hire for you to decide, filed once.
        crate::approval::ask_unasked_hires(&company);
        crate::approval::ask_unasked_hires(&company);
        let asked = |fox: &str| crate::approval::list(&company).into_iter().filter(|item| item.hire.as_ref().is_some_and(|hire| hire.fox == fox)).count();
        assert_eq!((asked("mira"), asked("ren"), asked("kit")), (1, 1, 1));
        let mira = crate::approval::list(&company).into_iter().find(|item| item.hire.as_ref().is_some_and(|hire| hire.fox == "mira")).unwrap();
        assert_eq!(crate::approval::requester_words(&mira.requested_by).as_deref(), Some(crate::channel::UNVERIFIED_NAME));
        // A bot can't lead or be handed work while it waits; your no sends its folder away.
        assert!(crate::org::set_company_lead(&company, Some("mira")).is_err());
        crate::approval::decide(&company, &mira, crate::approval::Status::Declined, None, Some(&tmp.path().join("Trash"))).unwrap();
        assert!(!company.join("foxes/mira").exists());
        // Your yes hires Kit; a bot you make in the app is hired.
        crate::approval::decide(&company, &filed, crate::approval::Status::Approved, None, None).unwrap();
        assert!(!pending()["kit"]);
        crate::fox::create_fox(&company, &crate::fox::NewFox { id: "nadia".into(), name: "Nadia".into(), role: "Writer".into(), ..Default::default() }).unwrap();
        assert!(!pending()["nadia"]);
        // The whole Loomfox folder moved aside and its folders moved back into a new one: the
        // hired stay hired, and nothing planted joins.
        std::fs::rename(&root, tmp.path().join("aside")).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::rename(tmp.path().join("aside/globes"), root.join("globes")).unwrap();
        bot("pia", "");
        migrate_hired(std::slice::from_ref(&root));
        assert_eq!((pending()["nadia"], pending()["pia"]), (false, true));
        // A bot fired and then made again in its place by a bot waits; you bring it back hired.
        let fired = crate::fire::fire(&crate::Company::open(&company).unwrap(), "nadia", &crate::fire::Plan { successor: crate::fox::GOD.into(), new_lead: None }, &tmp.path().join("Trash"), None).unwrap();
        bot("nadia", "");
        assert!(pending()["nadia"]);
        std::fs::remove_dir_all(company.join("foxes/nadia")).unwrap();
        crate::fire::undo(&crate::Company::open(&company).unwrap(), &fired, &tmp.path().join("Trash")).unwrap();
        assert!(!pending()["nadia"]);
    }

    /// A record counts only for a plain folder in `foxes/`, under the id it was kept for; a bot
    /// brought back from firing is hired only as the very folder firing moved; a declined hire
    /// loses its record, so its folder put back later waits.
    #[test]
    fn a_hire_record_counts_only_for_its_own_folder_and_id() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("loomfox");
        let globe = root.join("globes/demo");
        std::fs::create_dir_all(&globe).unwrap();
        let company = crate::project::create_company(&globe, "Kitsune Studio").unwrap();
        let bot = |id: &str| {
            let dir = company.join("foxes").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n")).unwrap();
        };
        let pending = |id: &str| crate::fox::waits_as_hire(&company, id);
        let trash = tmp.path().join("Trash");
        bot("ren");
        bot("kit");
        migrate_hired(std::slice::from_ref(&root));
        assert!(!pending("ren") && !pending("kit"));
        // A link to Ren's folder under another id, and Kit's record holding another id.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(company.join("foxes/ren"), company.join("foxes/mira")).unwrap();
            assert!(pending("mira"));
            std::fs::remove_file(company.join("foxes/mira")).unwrap();
        }
        let key = hire_key(&company.join("foxes/kit")).unwrap();
        let record = hired_dir(&company).unwrap().join(&key);
        std::fs::write(&record, "ren").unwrap();
        assert!(pending("kit"));
        std::fs::write(&record, "kit").unwrap();
        assert!(!pending("kit"));
        // Fired, its folder in the Trash swapped for another: brought back, it waits.
        let fired = crate::fire::fire(&crate::Company::open(&company).unwrap(), "kit", &crate::fire::Plan { successor: crate::fox::GOD.into(), new_lead: Some("ren".into()) }, &trash, None).unwrap();
        let swapped = tmp.path().join("kit-copy");
        std::fs::create_dir_all(&swapped).unwrap();
        for entry in std::fs::read_dir(&fired.moved_to).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                std::fs::copy(entry.path(), swapped.join(entry.file_name())).unwrap();
            }
        }
        std::fs::remove_dir_all(&fired.moved_to).unwrap();
        std::fs::rename(&swapped, &fired.moved_to).unwrap();
        crate::fire::undo(&crate::Company::open(&company).unwrap(), &fired, &trash).unwrap();
        assert!(pending("kit"));
        // Ren, hired, marks itself pending and is declined: put back by hand, it still waits.
        std::fs::write(company.join("foxes/ren/fox.toml"), "name = \"ren\"\nreports_to = \"GOD\"\nstatus = \"pending\"\n").unwrap();
        crate::approval::ask_unasked_hires(&company);
        let ask = crate::approval::list(&company).into_iter().find(|item| item.hire.as_ref().is_some_and(|hire| hire.fox == "ren")).unwrap();
        crate::approval::decide(&company, &ask, crate::approval::Status::Declined, None, Some(&trash)).unwrap();
        let gone = crate::list_dir(&trash).into_iter().find(|entry| entry.name.starts_with("fox-ren")).unwrap();
        std::fs::rename(trash.join(&gone.name), company.join("foxes/ren")).unwrap();
        std::fs::write(company.join("foxes/ren/fox.toml"), "name = \"ren\"\nreports_to = \"GOD\"\n").unwrap();
        assert!(pending("ren"));
    }

    /// The folders records begin for always hold the one in your home as the system gives it,
    /// whatever `LOOMFOX_ROOT` and `$HOME` say.
    #[test]
    fn records_begin_in_your_own_loomfox_folder_too() {
        let (fixture, home, yours) = (PathBuf::from("/tmp/fixture"), PathBuf::from("/tmp/home/loomfox"), PathBuf::from("/Users/ren/loomfox"));
        assert_eq!(roots_of(Some(fixture.clone()), Some(home.clone()), Some(yours.clone())), [fixture.clone(), home, yours.clone()]);
        assert_eq!(roots_of(Some(yours.clone()), Some(yours.clone()), Some(yours.clone())), std::slice::from_ref(&yours));
        assert!(roots_of(None, None, Some(yours.clone())).contains(&yours));
    }

    /// Records begin for every Loomfox folder the state folder serves at once, so the bots of
    /// one not open at the start never wait; a hire sent back for changes is asked once.
    #[test]
    fn records_begin_for_every_folder_at_once_and_a_hire_sent_back_stays_asked() {
        let tmp = tempfile::tempdir().unwrap();
        let company = |root: &str| {
            let globe = tmp.path().join(root).join("globes/demo");
            std::fs::create_dir_all(&globe).unwrap();
            let company = crate::project::create_company(&globe, "Kitsune Studio").unwrap();
            let dir = company.join("foxes/ren");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("fox.toml"), "name = \"Ren\"\nreports_to = \"GOD\"\n").unwrap();
            company
        };
        let (fixture, yours) = (company("fixture"), company("loomfox"));
        migrate_hired(&[tmp.path().join("fixture"), tmp.path().join("loomfox"), tmp.path().join("missing")]);
        for company in [&fixture, &yours] {
            assert!(!crate::Company::open(company).unwrap().foxes()[0].pending);
        }
        let filed = crate::approval::create(&yours, &crate::approval::NewApproval {
            kind: crate::approval::Kind::Hire,
            title: "Hire Kit".into(),
            requested_by: "ren".into(),
            hire: Some(crate::approval::Hire { fox: "kit".into(), name: "Kit".into(), ..Default::default() }),
            ..Default::default()
        })
        .unwrap();
        let dir = yours.join("foxes/kit");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fox.toml"), "name = \"Kit\"\nreports_to = \"GOD\"\nstatus = \"pending\"\n").unwrap();
        crate::approval::decide(&yours, &filed, crate::approval::Status::ChangesRequested, Some("A lower budget"), None).unwrap();
        crate::approval::ask_unasked_hires(&yours);
        assert_eq!(crate::approval::list(&yours).len(), 1, "no second hire for Kit");
    }
}
