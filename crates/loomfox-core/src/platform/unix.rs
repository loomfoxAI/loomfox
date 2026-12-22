//! macOS and Linux: what Loomfox always did.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

pub fn home() -> Option<OsString> {
    std::env::var_os("HOME")
}

pub fn app_support(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        return home.join("Library/Application Support");
    }
    std::env::var_os("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".config"))
}

pub fn state_dir() -> Option<PathBuf> {
    home().filter(|home| !home.is_empty()).map(|home| PathBuf::from(home).join("Library/Application Support/Loomfox"))
}

pub fn catch_stop() {
    extern "C" fn on_stop(_: libc::c_int) {
        super::STOP.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    // A program inherits the signal mask of the thread that started it (Rust's Command keeps it),
    // and the app starts the session host from its background threads, which block most signals:
    // with SIGTERM blocked, Stop would never arrive. Nothing stays blocked here, and the threads
    // and programs this one starts from now on inherit that.
    // SAFETY: pthread_sigmask only reads the empty set.
    unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &no_signals(), std::ptr::null_mut()) };
    for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGINT] {
        // SAFETY: the handler only stores to an atomic, which is safe in a signal handler.
        unsafe { libc::signal(signal, on_stop as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
}

/// The empty signal set.
fn no_signals() -> libc::sigset_t {
    // SAFETY: sigemptyset initialises the zeroed set.
    unsafe {
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        none
    }
}

pub fn command(program: &OsStr) -> Command {
    let mut command = Command::new(program);
    let none = no_signals();
    // SAFETY: runs in the child between fork and exec, and only calls sigprocmask, which is
    // async-signal-safe, on a set made before the fork.
    unsafe {
        command.pre_exec(move || {
            if libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
}

pub fn with_signals_unblocked<T>(start: impl FnOnce() -> T) -> T {
    // SAFETY: zeroed is a valid set for pthread_sigmask to write the old mask into.
    let mut blocked: libc::sigset_t = unsafe { std::mem::zeroed() };
    // SAFETY: pthread_sigmask reads the empty set and writes this thread's old mask.
    let changed = unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &no_signals(), &mut blocked) } == 0;
    let out = start();
    if changed {
        // SAFETY: restores the mask read above.
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &blocked, std::ptr::null_mut()) };
    }
    out
}

pub struct RawStdin(Option<libc::termios>);

impl RawStdin {
    pub fn enter() -> Self {
        // SAFETY: tcgetattr writes into `saved` for stdin; fails cleanly when stdin isn't a tty.
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut saved) } != 0 {
            return Self(None);
        }
        let mut raw = saved;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO);
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        // SAFETY: `raw` was initialised from `saved` for stdin.
        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) } != 0 {
            return Self(None);
        }
        Self(Some(saved))
    }
}

impl Drop for RawStdin {
    fn drop(&mut self) {
        if let Some(saved) = self.0.take() {
            // SAFETY: restores the termios captured from stdin in `enter`.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &saved) };
        }
    }
}

pub fn local_offset(at: u64) -> i64 {
    let Ok(time) = libc::time_t::try_from(at) else { return 0 };
    // SAFETY: localtime_r writes only into `tm`, which lives on this stack frame.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&time, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff
    }
}

pub fn file_id(path: &Path) -> Option<i64> {
    Some(std::fs::symlink_metadata(path).ok()?.ino() as i64)
}

/// `path`, a file or a folder, opened to read without following a link; a pipe there can't hang it.
pub fn open_any(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}

/// What tells one open file from another: its device and inode.
pub fn identity(file: &std::fs::File) -> io::Result<(u64, u64)> {
    let meta = file.metadata()?;
    Ok((meta.dev(), meta.ino()))
}

pub fn own_group(command: &mut Command) -> &mut Command {
    command.process_group(0)
}

pub fn spawn_detached(command: &mut Command) -> io::Result<Child> {
    own_group(command).spawn()
}

pub fn process_alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else { return false };
    // SAFETY: signal 0 sends nothing; it only checks the process exists. EPERM means it does
    // (another user's).
    unsafe { libc::kill(pid, 0) == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

/// The start time the kernel keeps, to the microsecond.
#[cfg(target_os = "macos")]
pub fn process_born(pid: u32) -> Option<String> {
    let pid = i32::try_from(pid).ok()?;
    let size = i32::try_from(size_of::<libc::proc_bsdinfo>()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    // SAFETY: the kernel writes at most `size` bytes into `info`, which is that big; it is read
    // only when all of it was written.
    let info = unsafe {
        if libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) != size {
            return None;
        }
        info.assume_init()
    };
    Some(format!("{}.{:06}", info.pbi_start_tvsec, info.pbi_start_tvusec))
}

/// Clock ticks from the computer's start to the process's, with which start of the computer.
#[cfg(target_os = "linux")]
pub fn process_born(pid: u32) -> Option<String> {
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The second field is the program's name in brackets, which can hold spaces and brackets. The
    // start is field 22, so the 20th after it.
    let ticks = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?;
    Some(format!("{} {ticks}", boot.trim()))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn process_born(_pid: u32) -> Option<String> {
    None
}

pub fn kill_group(pid: u32) {
    // killpg, not `/bin/kill -KILL -<pid>`: procps-ng's kill (Ubuntu 24.04) reads `-<pid>` after a
    // signal as another option and kills nothing. Never group 0 or 1, nor our own group.
    let Ok(group) = i32::try_from(pid) else { return };
    // SAFETY: getpgid and killpg only read their arguments; no memory is touched.
    if group <= 1 || group == unsafe { libc::getpgid(0) } {
        return;
    }
    unsafe { libc::killpg(group, libc::SIGKILL) };
}

pub fn link_or_copy(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

pub fn runnable(meta: &std::fs::Metadata) -> bool {
    meta.permissions().mode() & 0o111 != 0
}

pub fn executable_names(command: &str) -> Vec<String> {
    vec![command.to_string()]
}

/// macOS keeps saved passwords in the login Keychain, as generic passwords.
#[cfg(all(target_os = "macos", not(test)))]
pub fn secret(service: &str, account: &str) -> Result<Option<String>, String> {
    match security_framework::passwords::get_generic_password(service, account) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| "The saved password isn't text.".into()),
        Err(error) if error.code() == security_framework_sys::base::errSecItemNotFound => Ok(None),
        Err(error) => Err(format!("The Keychain didn't hand over the password ({error}).")),
    }
}

#[cfg(all(target_os = "macos", not(test)))]
pub fn set_secret(service: &str, account: &str, secret: &str) -> Result<(), String> {
    security_framework::passwords::set_generic_password(service, account, secret.as_bytes())
        .map_err(|error| format!("The Keychain didn't save the password ({error})."))
}

#[cfg(all(target_os = "macos", not(test)))]
pub fn delete_secret(service: &str, account: &str) -> Result<(), String> {
    match security_framework::passwords::delete_generic_password(service, account) {
        Err(error) if error.code() != security_framework_sys::base::errSecItemNotFound => {
            Err(format!("The Keychain didn't delete the password ({error})."))
        },
        _ => Ok(()),
    }
}

#[cfg(all(not(target_os = "macos"), not(test)))]
pub fn secret(_service: &str, _account: &str) -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(all(not(target_os = "macos"), not(test)))]
pub fn set_secret(_service: &str, _account: &str, _secret: &str) -> Result<(), String> {
    Err("Saved passwords need the macOS Keychain for now.".into())
}

#[cfg(all(not(target_os = "macos"), not(test)))]
pub fn delete_secret(_service: &str, _account: &str) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_hang_up_is_caught_as_stop() {
        super::super::catch_stop();
        assert!(!super::super::stop_requested());
        // SAFETY: raise only sends a signal to this process, which now catches it.
        unsafe { libc::raise(libc::SIGHUP) };
        assert!(super::super::stop_requested());
    }

    /// Runs `start` on a thread that blocks every signal, as the app's background threads do.
    fn from_a_blocking_thread<T: Send>(start: impl FnOnce() -> T + Send) -> T {
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    // SAFETY: sigfillset fills `all`; pthread_sigmask only reads it, for this thread.
                    unsafe {
                        let mut all: libc::sigset_t = std::mem::zeroed();
                        libc::sigfillset(&mut all);
                        libc::pthread_sigmask(libc::SIG_BLOCK, &all, std::ptr::null_mut());
                    }
                    start()
                })
                .join()
                .unwrap()
        })
    }

    /// Sends `child` SIGTERM and says whether it ended of it within three seconds (else kills it).
    fn ends_on_sigterm(mut child: std::process::Child) -> bool {
        use std::os::unix::process::ExitStatusExt;
        // SAFETY: kill only sends a signal to the child started above.
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if let Some(status) = child.try_wait().unwrap() {
                return status.signal() == Some(libc::SIGTERM);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
        false
    }

    #[test]
    fn a_program_started_from_a_thread_that_blocks_signals_gets_sigterm() {
        let started = from_a_blocking_thread(|| super::super::command("sleep").arg("30").spawn().unwrap());
        assert!(ends_on_sigterm(started), "a program from `command` ignored SIGTERM");
        let pty_like = from_a_blocking_thread(|| {
            super::super::with_signals_unblocked(|| std::process::Command::new("sleep").arg("30").spawn().unwrap())
        });
        assert!(ends_on_sigterm(pty_like), "a program started in `with_signals_unblocked` ignored SIGTERM");
        // What these guard against: a plain Command from such a thread keeps SIGTERM blocked.
        let plain = from_a_blocking_thread(|| std::process::Command::new("sleep").arg("30").spawn().unwrap());
        assert!(!ends_on_sigterm(plain), "a plain Command no longer inherits the blocked mask");
    }

    #[test]
    fn with_signals_unblocked_blocks_again_what_was_blocked() {
        let still = from_a_blocking_thread(|| {
            super::super::with_signals_unblocked(|| ());
            // SAFETY: zeroed is a valid set to read this thread's mask into.
            let mut now: libc::sigset_t = unsafe { std::mem::zeroed() };
            unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut now) };
            unsafe { libc::sigismember(&now, libc::SIGTERM) == 1 }
        });
        assert!(still, "the thread's mask was left changed");
    }
}
