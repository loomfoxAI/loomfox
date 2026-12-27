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
    let state = std::env::var_os("LOOMFOX_STATE_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from).or_else(crate::platform::state_dir)?;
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
}
