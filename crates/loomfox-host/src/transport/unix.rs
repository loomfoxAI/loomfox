//! macOS and Linux.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

pub use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};

/// Makes `dir` (0700) if needed and refuses one that isn't a real folder of ours.
pub fn prepare_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if !meta.is_dir() || meta.uid() != uid {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not our folder", dir.display())));
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

pub fn only_this_user(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path)?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    Ok(!meta.file_type().is_symlink() && meta.uid() == uid && meta.mode() & 0o077 == 0)
}

pub fn try_lock(lock: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(lock)?;
    // SAFETY: flock on a descriptor we own; it is released when the process exits.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Ok(None);
    }
    Ok(Some(file))
}

/// The socket is bound under a scratch name, made 0600 and only then moved into place, so
/// nobody ever sees it with the umask's mode.
pub fn listen(socket: &Path, publish: impl FnOnce() -> io::Result<()>) -> io::Result<Listener> {
    let fresh = socket.with_extension("sock.new");
    let _ = fs::remove_file(&fresh);
    let listener = Listener::bind(&fresh)?;
    fs::set_permissions(&fresh, fs::Permissions::from_mode(0o600))?;
    publish()?;
    fs::rename(&fresh, socket)?;
    Ok(listener)
}

/// Whether the peer runs as this user.
#[cfg(not(target_os = "linux"))]
pub fn same_user(stream: &Stream) -> bool {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: getpeereid writes two ids for a connected socket we own.
    let ok = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0;
    // SAFETY: geteuid has no preconditions.
    ok && uid == unsafe { libc::geteuid() }
}

/// Whether the peer runs as this user (Linux has SO_PEERCRED instead of getpeereid).
#[cfg(target_os = "linux")]
pub fn same_user(stream: &Stream) -> bool {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED writes one ucred of `len` bytes for a connected socket we own.
    let ok = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    } == 0;
    // SAFETY: geteuid has no preconditions.
    ok && cred.uid == unsafe { libc::geteuid() }
}

pub fn detach(command: &mut Command) -> &mut Command {
    // SAFETY: setsid is async-signal-safe and only detaches the child from our session. The
    // signal mask it would inherit from the spawning thread is cleared by
    // `loomfox_core::platform::command`, which made `command`.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })
    }
}
