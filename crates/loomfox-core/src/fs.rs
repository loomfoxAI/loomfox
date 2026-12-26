use std::path::{Path, PathBuf};

/// A key for the folder at `path` as it is now: its real path, and which folder on disk it is
/// (device and inode; the creation time on Windows). A folder removed and made again at the
/// same path gets another key, so records kept for the old one never vouch for the new one.
/// None for a folder that isn't there.
pub(crate) fn folder_key(path: &Path) -> Option<String> {
    let real = std::fs::canonicalize(path).ok()?;
    let meta = std::fs::metadata(&real).ok().filter(std::fs::Metadata::is_dir)?;
    // An inode can be reused, so its birth time goes in too where the system keeps one.
    #[cfg(unix)]
    let which = {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}:{:?}", meta.dev(), meta.ino(), meta.created().ok())
    };
    #[cfg(not(unix))]
    let which = format!("{:?}", meta.created().ok()?);
    let text = format!("{}\n{which}", real.display());
    // FNV-1a: stable across runs, unlike the std hasher.
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    Some(format!("{hash:016x}"))
}

/// One entry of a folder listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

/// The entries of `dir`, folders first, then by name. Hidden entries (`.DS_Store`, `.git`, ...)
/// are skipped. A missing or unreadable folder lists as empty.
pub fn list_dir(dir: &Path) -> Vec<DirEntry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<DirEntry> = read
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if name.starts_with('.') {
                return None;
            }
            // Follows symlinks, so a linked folder lists as a folder.
            let is_dir = entry.path().is_dir();
            Some(DirEntry { name, path: entry.path(), is_dir })
        })
        .collect();
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    entries
}

/// Writes `bytes` to `path` without following a symlink there: the bytes go to a new temporary
/// file in the same folder (created exclusively), are synced, and the file is renamed over
/// `path`. A symlink at `path` is replaced, never written through. A regular file keeps its
/// permissions; a new file gets the usual 0644 rather than the temporary file's 0600.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    let permissions = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Some(meta.permissions()),
        _ => default_permissions(),
    };
    if let Some(permissions) = permissions {
        file.as_file().set_permissions(permissions)?;
    }
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    // Only a plain, writable file is worth waiting for: a read-only one, a folder or a link
    // (junction) at the path is refused at once.
    let held_only = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta.file_type().is_file() && !meta.permissions().readonly(),
        Err(_) => true,
    };
    let mut tries = 0;
    loop {
        match file.persist(path) {
            Ok(_) => return Ok(()),
            // Windows refuses the rename while another program has the file open without
            // sharing deletes, as a virus scanner or the indexer does for a moment right
            // after a file is written: try again for up to a second.
            Err(error)
                if cfg!(windows) && held_only && error.error.kind() == std::io::ErrorKind::PermissionDenied && tries < 20 =>
            {
                tries += 1;
                file = error.file;
                std::thread::sleep(std::time::Duration::from_millis(50));
            },
            Err(error) => return Err(error.error),
        }
    }
}

#[cfg(unix)]
fn default_permissions() -> Option<std::fs::Permissions> {
    use std::os::unix::fs::PermissionsExt;
    Some(std::fs::Permissions::from_mode(0o644))
}

#[cfg(not(unix))]
fn default_permissions() -> Option<std::fs::Permissions> {
    None
}

/// Appends `bytes` to the regular file at `path` in one write, creating it (mode 0600) when
/// there is none. Anything at `path` that isn't a regular file is refused, a symlink included,
/// so a link planted in a cloned project can't send the write somewhere else. The open itself
/// doesn't follow a link either (`O_NOFOLLOW`), so the check can't be raced, and doesn't wait on
/// a FIFO swapped in (`O_NONBLOCK`).
pub fn append_line(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let refuse = || std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{} is not a regular file", path.display()));
    if std::fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_file()) {
        return Err(refuse());
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).mode(0o600);
    }
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(refuse());
    }
    file.write_all(bytes)
}

/// The text of `path` if it is a regular file (not a symlink) that reads as UTF-8.
pub fn read_regular(path: &Path) -> Option<String> {
    std::fs::symlink_metadata(path).ok().filter(|meta| meta.file_type().is_file())?;
    std::fs::read_to_string(path).ok()
}

/// Whether `path` is a regular file, not following a symlink.
pub fn is_regular_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

/// Copies a file or folder to `target`. Symlinks inside are skipped, so a link can't pull in
/// files from elsewhere, and every target is created fresh (`create_dir`, `create_new`), so
/// nothing is written through a link at the target.
pub fn copy_fresh(source: &Path, target: &Path) -> std::io::Result<()> {
    let kind = std::fs::symlink_metadata(source)?.file_type();
    if kind.is_dir() {
        std::fs::create_dir(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy_fresh(&entry.path(), &target.join(entry.file_name()))?;
        }
    } else if kind.is_file() {
        let mut from = std::fs::File::open(source)?;
        let mut to = std::fs::OpenOptions::new().write(true).create_new(true).open(target)?;
        std::io::copy(&mut from, &mut to)?;
    }
    Ok(())
}

#[cfg(test)]
mod append_tests {
    use super::append_line;

    #[test]
    fn appends_to_regular_files_and_creates_them_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log.jsonl");
        append_line(&path, b"one\n").unwrap();
        append_line(&path, b"two\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn refuses_symlinks_dangling_or_not_and_leaves_the_target_alone() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("secret");
        std::fs::write(&target, "keep\n").unwrap();
        let link = dir.path().join("chat.jsonl");
        crate::platform::symlink(&target, &link).unwrap();
        assert!(append_line(&link, b"evil\n").is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep\n");

        let dangling = dir.path().join("dangling.jsonl");
        let nowhere = outside.path().join("nowhere");
        crate::platform::symlink(&nowhere, &dangling).unwrap();
        assert!(append_line(&dangling, b"evil\n").is_err());
        assert!(!nowhere.exists(), "a dangling link must not create its target");

        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        assert!(append_line(&folder, b"x\n").is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{mkdir, write};

    #[test]
    fn lists_folders_first_and_skips_hidden() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "b.txt", "");
        write(dir.path(), "a.txt", "");
        write(dir.path(), ".DS_Store", "");
        mkdir(dir.path(), "z");
        mkdir(dir.path(), ".git");
        let names: Vec<(String, bool)> =
            list_dir(dir.path()).into_iter().map(|entry| (entry.name, entry.is_dir)).collect();
        assert_eq!(names, [("z".into(), true), ("a.txt".into(), false), ("b.txt".into(), false)]);
    }

    /// A program holding the file open without sharing deletes, as a virus scanner does for a
    /// moment: the write waits for it instead of failing with "Access is denied".
    #[cfg(windows)]
    #[test]
    fn write_atomic_waits_out_a_scanner_holding_the_file() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x1;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("project.toml");
        std::fs::write(&path, "old").unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&path).unwrap();
        // Holding it, a plain replace is refused, as on the CI runner.
        let blocked = tempfile::NamedTempFile::new_in(dir.path()).unwrap().persist(&path);
        assert_eq!(blocked.unwrap_err().error.kind(), std::io::ErrorKind::PermissionDenied);
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            drop(held);
        });
        write_atomic(&path, b"new").unwrap();
        release.join().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        // A read-only file or a folder fails at once: nothing to wait for.
        let mut readonly = std::fs::metadata(&path).unwrap().permissions();
        readonly.set_readonly(true);
        std::fs::set_permissions(&path, readonly).unwrap();
        let started = std::time::Instant::now();
        assert!(write_atomic(&path, b"newer").is_err());
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        assert!(write_atomic(&folder, b"x").is_err());
        assert!(started.elapsed() < std::time::Duration::from_millis(500), "{:?}", started.elapsed());
    }

    #[test]
    fn write_atomic_replaces_a_symlink_instead_of_following_it() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.txt");
        std::fs::write(&outside, "keep").unwrap();
        let inside = dir.path().join("in");
        std::fs::create_dir(&inside).unwrap();
        let link = inside.join("file.txt");
        crate::platform::symlink(&outside, &link).unwrap();
        assert_eq!(read_regular(&link), None);
        write_atomic(&link, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
        assert_eq!(read_regular(&link).as_deref(), Some("new"));
        let names: Vec<String> = list_dir(&inside).into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["file.txt"], "no temporary file left behind");
    }

    #[test]
    fn missing_folder_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(list_dir(&dir.path().join("missing")).is_empty());
    }
}
