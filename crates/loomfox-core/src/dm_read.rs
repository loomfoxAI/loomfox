//! What a DM call may read: a private copy of the conversation's attachments.
//!
//! The DM's `files/` folder is shared ground: another session or bot could plant a link in it,
//! and a read grant for the folder would follow that link out of the company. So a call never
//! gets the shared folder. It gets a fresh folder the app controls (`<state>/dm-read/<unique>/`,
//! mode 0700) holding copies of the files the conversation's turns name, plain files only, and
//! the prompt names the copies. The folder is removed when the call ends ([`DmRead`]'s drop), and
//! [`sweep`] clears what a crash left.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use crate::workflow_chat::{self, Turn};

/// The folder under the state folder that holds the private copies.
const FOLDER: &str = "dm-read";

/// How old a leftover folder is before [`sweep`] removes it.
pub const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// A private folder of copied attachments, removed when this is dropped (the call is over).
#[derive(Debug)]
pub struct DmRead {
    dir: PathBuf,
}

impl DmRead {
    /// The folder to grant Read for: a real path with no glob characters.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for DmRead {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What a call with attachments is made from.
#[derive(Debug)]
pub struct Prepared {
    /// The private folder, or None when no file could be copied (a no-tools call).
    pub read: Option<DmRead>,
    /// The turns with each copied file's path replaced by its copy, and skipped files left out.
    pub turns: Vec<Turn>,
    /// Names of files that weren't copied: a link, a folder, something else, or gone.
    pub skipped: Vec<String>,
}

impl Prepared {
    /// The line shown when files were skipped.
    pub fn skipped_line(&self, who: &str) -> Option<String> {
        match self.skipped.as_slice() {
            [] => None,
            [one] => Some(format!("{who} couldn't open {one}: it isn't a plain file.")),
            many => Some(format!("{who} couldn't open {}: they aren't plain files.", many.join(", "))),
        }
    }
}

/// Copies the files `turns` name out of `fox`'s `files/` folder (under `company`) into a new
/// private folder under `state`. `Ok(None)` when no turn carries files. `Err` when the source
/// folder or the private one isn't safe: the call then goes without files.
pub fn prepare(state: &Path, company: &Path, fox: &str, turns: &[Turn]) -> Result<Option<Prepared>, String> {
    if !turns.iter().any(|turn| !turn.files.is_empty()) {
        return Ok(None);
    }
    let source = workflow_chat::files_dir(company, fox);
    // The folder itself must be a real folder inside the company; what is IN it is checked per file.
    let source = crate::platform::real_dir_inside(company, &source).ok_or("the folder of the files isn't safe to read")?;
    let root = state.join(FOLDER);
    DirBuilder::new().recursive(true).create(&root).map_err(|error| format!("{}: {error}", root.display()))?;
    // From here the guard removes the folder on any early return.
    let mut guard = DmRead { dir: new_private_dir(&root)? };
    // The grant names the real path, as every grant does.
    guard.dir = crate::platform::safe_read_grant(&root, &guard.dir).ok_or("the private folder isn't safe to share")?;

    let (mut copied, mut skipped): (Vec<(PathBuf, PathBuf)>, Vec<String>) = (Vec::new(), Vec::new());
    for file in turns.iter().flat_map(|turn| &turn.files) {
        if copied.iter().any(|(from, _)| from == file) {
            continue;
        }
        // A turn's file list is read from disk: only names directly in the DM's own folder count.
        let name = match (file.parent(), file.file_name()) {
            (Some(parent), Some(name)) if parent == workflow_chat::files_dir(company, fox) => name.to_owned(),
            _ => {
                skipped.push(file.display().to_string());
                continue;
            },
        };
        let copy = guard.dir.join(&name);
        match copy_plain(&source.join(&name), &copy) {
            Ok(()) => copied.push((file.clone(), copy)),
            Err(_) => {
                let _ = std::fs::remove_file(&copy);
                skipped.push(name.to_string_lossy().into_owned());
            },
        }
    }
    skipped.dedup();
    let turns = turns
        .iter()
        .map(|turn| Turn {
            files: turn.files.iter().filter_map(|file| copied.iter().find(|(from, _)| from == file).map(|(_, copy)| copy.clone())).collect(),
            ..turn.clone()
        })
        .collect();
    let read = (!copied.is_empty()).then_some(guard);
    Ok(Some(Prepared { read, turns, skipped }))
}

/// Makes a new empty folder under `root`, readable by this user only.
fn new_private_dir(root: &Path) -> Result<PathBuf, String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|since| since.as_nanos()).unwrap_or_default();
    let dir = root.join(format!("{}-{nanos:x}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    // Not recursive: a folder that exists already is an error, never shared.
    builder.create(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    Ok(dir)
}

/// Copies the contents of `from` to the new file `to`, only when `from` is a plain file: a link
/// (even one that points at a plain file), a folder or anything else is refused. The file is
/// opened without following a link and checked again once open, so swapping it after the first
/// look gains nothing.
fn copy_plain(from: &Path, to: &Path) -> io::Result<()> {
    let refuse = || io::Error::new(io::ErrorKind::InvalidInput, "not a plain file");
    if !std::fs::symlink_metadata(from)?.file_type().is_file() {
        return Err(refuse());
    }
    let mut open = OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK: a pipe swapped in after the look must not hang the open.
        open.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut source: File = open.open(from)?;
    let meta = source.metadata()?;
    if !meta.file_type().is_file() {
        return Err(refuse());
    }
    // A hard link to a file elsewhere (a secret) looks like a plain file; app-saved attachments
    // are fresh copies with one link. Unix only: std has no stable link count on Windows.
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&meta) > 1 {
        return Err(refuse());
    }
    let mut create = OpenOptions::new();
    create.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut create, 0o600);
    io::copy(&mut source, &mut create.open(to)?)?;
    Ok(())
}

/// Removes the folders under `state` that a call left behind: older than `older_than`.
pub fn sweep(state: &Path, older_than: Duration) {
    let Ok(entries) = std::fs::read_dir(state.join(FOLDER)) else { return };
    for entry in entries.flatten() {
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
        // A link is never followed: it is removed as the link it is, or left.
        let old = meta.modified().ok().and_then(|at| at.elapsed().ok()).is_some_and(|age| age >= older_than);
        if old && meta.file_type().is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A state folder, and a company with `direct/mira/files` holding `a.txt`.
    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let scratch = tempfile::tempdir().unwrap();
        let (state, company) = (scratch.path().join("state"), scratch.path().join("co"));
        std::fs::create_dir_all(workflow_chat::files_dir(&company, "mira")).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(workflow_chat::files_dir(&company, "mira").join("a.txt"), "hello").unwrap();
        (scratch, state, company)
    }

    fn turn_with(company: &Path, names: &[&str]) -> Turn {
        let files = names.iter().map(|name| workflow_chat::files_dir(company, "mira").join(name)).collect();
        Turn { by: crate::fox::GOD.into(), text: "see".into(), files, ..Turn::default() }
    }

    #[test]
    fn a_normal_file_is_copied_and_its_path_rewritten() {
        let (_scratch, state, company) = setup();
        let prepared = prepare(&state, &company, "mira", &[turn_with(&company, &["a.txt"])]).unwrap().unwrap();
        let read = prepared.read.as_ref().unwrap();
        let copy = &prepared.turns[0].files[0];
        assert_eq!(copy, &read.dir().join("a.txt"));
        assert_eq!(std::fs::read_to_string(copy).unwrap(), "hello");
        assert!(prepared.skipped.is_empty());
    }

    #[test]
    fn no_files_means_no_folder() {
        let (_scratch, state, company) = setup();
        let plain = Turn { text: "hi".into(), ..Turn::default() };
        assert!(prepare(&state, &company, "mira", &[plain]).unwrap().is_none());
        assert!(!state.join(FOLDER).exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_inside_files_is_not_copied_and_not_readable() {
        let (scratch, state, company) = setup();
        let secret = scratch.path().join("secret.txt");
        std::fs::write(&secret, "outside").unwrap();
        let files = workflow_chat::files_dir(&company, "mira");
        std::os::unix::fs::symlink(&secret, files.join("planted.txt")).unwrap();
        std::os::unix::fs::symlink(scratch.path(), files.join("up")).unwrap();
        std::fs::create_dir(files.join("sub")).unwrap();
        let turn = turn_with(&company, &["a.txt", "planted.txt", "up", "sub", "gone.txt"]);
        let prepared = prepare(&state, &company, "mira", &[turn]).unwrap().unwrap();
        let dir = prepared.read.as_ref().unwrap().dir().to_path_buf();
        assert_eq!(prepared.skipped, ["planted.txt", "up", "sub", "gone.txt"]);
        assert_eq!(prepared.turns[0].files, [dir.join("a.txt")]);
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|entry| entry.file_name()).collect();
        assert_eq!(names, ["a.txt"]);
        assert!(!dir.join("planted.txt").exists());
        let line = prepared.skipped_line("Mira").unwrap();
        assert!(line.starts_with("Mira couldn't open planted.txt, up, sub, gone.txt: they aren't plain files."), "{line}");
    }

    #[cfg(unix)]
    #[cfg(unix)]
    #[test]
    fn a_hard_linked_file_is_skipped_and_a_normal_one_still_copied() {
        let (scratch, state, company) = setup();
        let files = workflow_chat::files_dir(&company, "mira");
        let secret = scratch.path().join("secret.txt");
        std::fs::write(&secret, "s3cret").unwrap();
        std::fs::hard_link(&secret, files.join("hard.txt")).unwrap();
        let prepared = prepare(&state, &company, "mira", &[turn_with(&company, &["hard.txt", "a.txt"])]).unwrap().unwrap();
        assert_eq!(prepared.turns[0].files.len(), 1, "only the normal file is copied");
        assert_eq!(std::fs::read_to_string(&prepared.turns[0].files[0]).unwrap(), "hello");
        let line = prepared.skipped_line("Mira").unwrap();
        assert!(line.contains("hard.txt") && line.contains("isn't a plain file"), "{line}");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_plain_file_is_refused_and_a_listed_path_elsewhere_is_ignored() {
        let (scratch, state, company) = setup();
        let files = workflow_chat::files_dir(&company, "mira");
        std::os::unix::fs::symlink(files.join("a.txt"), files.join("alias.txt")).unwrap();
        let mut turn = turn_with(&company, &["alias.txt"]);
        turn.files.push(scratch.path().join("elsewhere.txt"));
        let prepared = prepare(&state, &company, "mira", &[turn]).unwrap().unwrap();
        assert!(prepared.read.is_none(), "nothing copied means no grant");
        assert_eq!(prepared.skipped.len(), 2);
        assert!(prepared.skipped_line("Mira").is_some());
        assert_eq!(std::fs::read_dir(state.join(FOLDER)).unwrap().count(), 0, "the empty folder went");
    }

    #[cfg(unix)]
    #[test]
    fn a_files_folder_that_is_a_link_is_refused() {
        let (scratch, state, company) = setup();
        let files = workflow_chat::files_dir(&company, "mira");
        let outside = scratch.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("a.txt"), "outside").unwrap();
        std::fs::remove_dir_all(&files).unwrap();
        std::os::unix::fs::symlink(&outside, &files).unwrap();
        assert!(prepare(&state, &company, "mira", &[turn_with(&company, &["a.txt"])]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_is_private_and_removed_after_the_call() {
        use std::os::unix::fs::PermissionsExt;
        let (_scratch, state, company) = setup();
        let prepared = prepare(&state, &company, "mira", &[turn_with(&company, &["a.txt"])]).unwrap().unwrap();
        let dir = prepared.read.as_ref().unwrap().dir().to_path_buf();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(dir.join("a.txt")).unwrap().permissions().mode() & 0o777, 0o600);
        drop(prepared);
        assert!(!dir.exists());
    }

    #[test]
    fn a_stale_folder_is_swept_and_a_fresh_one_stays() {
        let (_scratch, state, _company) = setup();
        let (old, fresh) = (state.join(FOLDER).join("old"), state.join(FOLDER).join("fresh"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::write(old.join("a.txt"), "x").unwrap();
        let two_days = SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
        // Windows opens a folder only with FILE_FLAG_BACKUP_SEMANTICS, and setting its time
        // needs FILE_WRITE_ATTRIBUTES; `File::open` there is refused (os error 5).
        let mut open = OpenOptions::new();
        #[cfg(unix)]
        open.read(true);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(std::os::windows::fs::OpenOptionsExt::access_mode(&mut open, 0x100), 0x0200_0000);
        open.open(&old).unwrap().set_modified(two_days).unwrap();
        sweep(&state, STALE_AFTER);
        assert!(!old.exists());
        assert!(fresh.exists());
        sweep(&state, Duration::ZERO);
        assert!(!fresh.exists());
    }

    /// The call's real argv grants the private folder, never `direct/{bot}/files`.
    #[test]
    fn the_argv_grants_the_private_folder_not_the_shared_one() {
        let (_scratch, state, company) = setup();
        let prepared = prepare(&state, &company, "mira", &[turn_with(&company, &["a.txt"])]).unwrap().unwrap();
        let dir = prepared.read.as_ref().unwrap().dir();
        let args = crate::hire::one_shot_args_reading(&crate::agents::CLAUDE, "", Some(dir)).unwrap();
        let shared = crate::platform::real_path(workflow_chat::files_dir(&company, "mira")).unwrap();
        assert!(args.contains(&format!("--add-dir={}", dir.display())));
        assert!(args.contains(&format!("--allowedTools=Read({}/**)", crate::platform::claude_rule_root(dir).unwrap())));
        assert!(!args.iter().any(|arg| arg.contains(shared.to_str().unwrap())));
        let prompt = workflow_chat::chat_prompt("Acme", "Mira", &prepared.turns, "");
        assert!(prompt.contains(dir.to_str().unwrap()) && !prompt.contains(shared.to_str().unwrap()), "{prompt}");
    }
}
