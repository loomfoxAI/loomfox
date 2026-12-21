//! How the app reaches the session host, kept to this user: a Unix domain socket in a folder
//! only the user can open, and a check of each peer's user. macOS and Linux (`unix.rs`) use a
//! 0700 folder, a 0600 socket and the peer's uid. Windows (`windows.rs`) uses an AF_UNIX socket
//! too (Windows 10 1803 and later, through `uds_windows`), in a folder whose access list names
//! only this user, and compares the peer process's user SID with ours.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::process::Command;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as sys;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as sys;

/// A listening socket, and one connection.
pub use sys::{Listener, Stream};

/// Makes `dir` if needed, only this user's, and refuses one that isn't a real folder of ours.
pub fn prepare_dir(dir: &Path) -> io::Result<()> {
    sys::prepare_dir(dir)
}

/// Whether `path` (a file or folder, not a link) is this user's alone, the way OpenSSH checks a
/// private key: on Unix owned by this user with no group or other permissions; on Windows owned
/// by this user (or SYSTEM or Administrators), with an access list that allows only this user,
/// SYSTEM and Administrators.
/// The check is made on what was opened, never following a link, not on the path.
pub fn only_this_user(path: &Path) -> io::Result<bool> {
    sys::only_this_user(&sys::open_any(path)?)
}

/// Opens `path` as `options` say, never following a link and refusing anything but a plain
/// file. A file it makes is this user's alone (0600; on Windows, what its folder's access list
/// says).
pub fn open_plain(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    sys::no_follow(options);
    let file = options.open(path)?;
    if !sys::is_plain(&file)? {
        return Err(io::Error::other("isn't a plain file"));
    }
    Ok(file)
}

/// Opens `path` to read if it is a plain file of this user's alone ([`only_this_user`], asked of
/// the opened file, so one swapped in afterwards is never the one read).
pub fn open_private(path: &Path) -> io::Result<File> {
    let file = open_plain(path, OpenOptions::new().read(true))?;
    if !sys::only_this_user(&file)? {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "others can read it, or it isn't yours"));
    }
    Ok(file)
}

/// Whether `path` is a real folder (not a link) this user owns, whoever else can open it.
pub fn own_folder(path: &Path) -> io::Result<bool> {
    let folder = sys::open_any(path)?;
    Ok(folder.metadata()?.is_dir() && sys::owned(&folder)?)
}

/// Whether `path` still names the open `file`: not deleted since, nor another put in its place.
pub fn still_at(file: &File, path: &Path) -> io::Result<bool> {
    match sys::open_any(path) {
        Ok(there) => Ok(sys::identity(file)? == sys::identity(&there)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Renames `from` onto `to`, replacing it. [`sync_dir`] then makes it last.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    sys::replace(from, to)
}

/// Makes the renames and deletes in `dir` last through a power loss.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    sys::sync_dir(dir)
}

/// Takes `lock` for this process's lifetime (it is released when the process exits). `None`
/// when another process holds it.
pub fn try_lock(lock: &Path) -> io::Result<Option<File>> {
    sys::try_lock(lock)
}

/// Listens at `socket`. `publish` runs just before the socket appears there, and nobody ever
/// sees it with wider access than this user's.
pub fn listen(socket: &Path, publish: impl FnOnce() -> io::Result<()>) -> io::Result<Listener> {
    sys::listen(socket, publish)
}

pub fn connect(socket: &Path) -> io::Result<Stream> {
    Stream::connect(socket)
}

/// Whether the peer runs as this user.
pub fn same_user(stream: &Stream) -> bool {
    sys::same_user(stream)
}

/// Starts `command` apart from this process (its own session; on Windows no console), so it
/// outlives the app.
pub fn detach(command: &mut Command) -> &mut Command {
    sys::detach(command)
}
