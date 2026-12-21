//! How the app reaches the session host, kept to this user: a Unix domain socket in a folder
//! only the user can open, and a check of each peer's user. macOS and Linux (`unix.rs`) use a
//! 0700 folder, a 0600 socket and the peer's uid. Windows (`windows.rs`) uses an AF_UNIX socket
//! too (Windows 10 1803 and later, through `uds_windows`), in a folder whose access list names
//! only this user, and compares the peer process's user SID with ours.

use std::fs::File;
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
pub fn only_this_user(path: &Path) -> io::Result<bool> {
    sys::only_this_user(path)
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
