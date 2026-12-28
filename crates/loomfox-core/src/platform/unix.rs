//! macOS and Linux: what Loomfox always did.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;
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
    home().filter(|home| !home.is_empty()).map(|home| state_in(Path::new(&home)))
}

fn state_in(home: &Path) -> PathBuf {
    home.join("Library/Application Support/Loomfox")
}

/// The state folder a supervisor running as root names (a Cloud computer:
/// [`super::SYSTEM_STATE_FILE`]), else [`state_dir`] in the home the password database gives this
/// process's user, never `$HOME`.
pub fn system_state_dir() -> Option<PathBuf> {
    named_by_root(Path::new(super::SYSTEM_STATE_FILE)).or_else(passwd_state_dir)
}

/// The folder `file` names, while it and its folder are root's alone (owned by root, writable by
/// no one else, never a link); else None.
pub fn named_by_root(file: &Path) -> Option<PathBuf> {
    let alone = |path: &Path, dir: bool| {
        std::fs::symlink_metadata(path).is_ok_and(|meta| (if dir { meta.is_dir() } else { meta.is_file() }) && meta.uid() == 0 && meta.mode() & 0o022 == 0)
    };
    if !alone(file.parent()?, true) || !alone(file, false) {
        return None;
    }
    let named = PathBuf::from(std::fs::read_to_string(file).ok()?.trim());
    named.is_absolute().then_some(named)
}

fn passwd_state_dir() -> Option<PathBuf> {
    passwd_home().map(|home| state_in(&home))
}

/// The home the password database gives this process's user, never `$HOME`.
pub fn passwd_home() -> Option<PathBuf> {
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: getpwuid_r writes the entry into `entry`, its strings into `buffer` (of the length
    // given), and `found` points at `entry` or is null; nothing is kept past this call.
    let failed = unsafe { libc::getpwuid_r(libc::getuid(), &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut found) };
    if failed != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    // SAFETY: pw_dir points at a NUL-terminated string inside `buffer`, still alive here.
    let home = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
    let home = Path::new(OsStr::from_bytes(home.to_bytes()));
    home.is_absolute().then(|| home.to_path_buf())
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

/// `pid`'s `kinfo_proc` (`sysctl` `KERN_PROC_PID`), which the kernel gives for any process, one
/// of another user's too (`proc_pidinfo` doesn't: `login` is root's): its parent and its name.
/// Read at the struct's fixed offsets, as the libc crate has no `kinfo_proc` for macOS: 648
/// bytes, `kp_proc.p_comm` at 243 and `kp_eproc.e_ppid` at 560 on both x86_64 and arm64.
#[cfg(target_os = "macos")]
fn kinfo(pid: u32) -> Option<(u32, String)> {
    const SIZE: usize = 648;
    const COMM: usize = 243;
    const COMM_LEN: usize = 17;
    const PPID: usize = 560;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, i32::try_from(pid).ok()?];
    let mut buffer = [0u8; SIZE];
    let mut size: libc::size_t = SIZE;
    // SAFETY: the kernel writes at most `size` bytes into `buffer`, and says how many it wrote.
    unsafe {
        if libc::sysctl(mib.as_mut_ptr(), 4, buffer.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
    }
    // No such process: the kernel writes nothing.
    if size != SIZE {
        return None;
    }
    let ppid = i32::from_ne_bytes(buffer[PPID..PPID + 4].try_into().ok()?);
    let comm = &buffer[COMM..COMM + COMM_LEN];
    let comm = &comm[..comm.iter().position(|byte| *byte == 0).unwrap_or(COMM_LEN)];
    Some((u32::try_from(ppid).ok()?, String::from_utf8_lossy(comm).into_owned()))
}

/// The user `pid` runs as (its effective user): `kp_eproc.e_ucred.cr_uid`, at 420 in the
/// `kinfo_proc` [`kinfo`] reads, any user's process.
#[cfg(target_os = "macos")]
pub fn uid_of(pid: u32) -> Option<u32> {
    const SIZE: usize = 648;
    const UID: usize = 420;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, i32::try_from(pid).ok()?];
    let mut buffer = [0u8; SIZE];
    let mut size: libc::size_t = SIZE;
    // SAFETY: as in `kinfo`.
    unsafe {
        if libc::sysctl(mib.as_mut_ptr(), 4, buffer.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
    }
    if size != SIZE {
        return None;
    }
    Some(u32::from_ne_bytes(buffer[UID..UID + 4].try_into().ok()?))
}

/// The user `pid` runs as: the owner of `/proc/<pid>`.
#[cfg(target_os = "linux")]
pub fn uid_of(pid: u32) -> Option<u32> {
    std::fs::metadata(format!("/proc/{pid}")).ok().map(|meta| meta.uid())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn uid_of(_pid: u32) -> Option<u32> {
    None
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    /// `<sandbox.h>`'s check (libSystem): nonzero when the process runs in a sandbox. With no
    /// operation and `SANDBOX_FILTER_NONE`, whether it is sandboxed at all.
    fn sandbox_check(pid: libc::pid_t, operation: *const libc::c_char, filter: libc::c_int, ...) -> libc::c_int;
}

/// Whether `pid` runs in a sandbox (Seatbelt): `sandbox_check` with no operation.
#[cfg(target_os = "macos")]
pub fn is_sandboxed(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: no operation and no filter argument: the call reads nothing of ours.
    unsafe { sandbox_check(pid, std::ptr::null(), 0) != 0 }
}

/// Not told here: no sandbox the kernel names per process.
#[cfg(not(target_os = "macos"))]
pub fn is_sandboxed(_pid: u32) -> bool {
    false
}

/// `struct proc_regioninfo` and `struct proc_regionwithpathinfo` of `<sys/proc_info.h>`, which
/// the libc crate this builds with doesn't have yet.
#[cfg(target_os = "macos")]
#[repr(C)]
struct RegionInfo {
    pri_protection: u32,
    pri_max_protection: u32,
    pri_inheritance: u32,
    pri_flags: u32,
    pri_offset: u64,
    pri_behavior: u32,
    pri_user_wired_count: u32,
    pri_user_tag: u32,
    pri_pages_resident: u32,
    pri_pages_shared_now_private: u32,
    pri_pages_swapped_out: u32,
    pri_pages_dirtied: u32,
    pri_ref_count: u32,
    pri_shadow_depth: u32,
    pri_share_mode: u32,
    pri_private_pages_resident: u32,
    pri_shared_pages_resident: u32,
    pri_obj_id: u32,
    pri_depth: u32,
    pri_address: u64,
    pri_size: u64,
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct RegionWithPath {
    prp_prinfo: RegionInfo,
    prp_vip: libc::vnode_info_path,
}

#[cfg(target_os = "macos")]
const PROC_PIDREGIONPATHINFO: libc::c_int = 8;

/// The file `pid` runs, as the kernel holds it (device and inode): the vnode of the region its
/// program is mapped from (`PROC_PIDREGIONPATHINFO`), the one named as [`exe_of`] names it. It
/// stays the same when the file is moved or another put at its path, and changes when the
/// process runs another program. None for another user's process, or a file deleted since.
#[cfg(target_os = "macos")]
pub fn exe_identity(pid: u32) -> Option<(u64, u64)> {
    let want = exe_of(pid)?;
    let pid = i32::try_from(pid).ok()?;
    let size = i32::try_from(size_of::<RegionWithPath>()).ok()?;
    let mut address: u64 = 0;
    for _ in 0..4096 {
        let mut info = std::mem::MaybeUninit::<RegionWithPath>::zeroed();
        // SAFETY: the kernel writes at most `size` bytes into `info`, which is that big; it is
        // read only when all of it was written.
        let info = unsafe {
            if libc::proc_pidinfo(pid, PROC_PIDREGIONPATHINFO, address, info.as_mut_ptr().cast(), size) != size {
                return None;
            }
            info.assume_init()
        };
        // SAFETY: the kernel ends the path with a NUL within the array (zeroed above).
        let path = unsafe { std::ffi::CStr::from_ptr(info.prp_vip.vip_path.as_ptr().cast()) };
        if path.to_bytes() == want.as_os_str().as_bytes() {
            let stat = info.prp_vip.vip_vi.vi_stat;
            return Some((stat.vst_dev as u64, stat.vst_ino));
        }
        let next = info.prp_prinfo.pri_address.saturating_add(info.prp_prinfo.pri_size);
        if next <= address {
            return None;
        }
        address = next;
    }
    None
}

/// The file `pid` runs, as the kernel holds it: `/proc/<pid>/exe` itself (never the path it
/// reads as), which stays the file the process runs when it is moved or replaced.
#[cfg(target_os = "linux")]
pub fn exe_identity(pid: u32) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(format!("/proc/{pid}/exe")).ok()?;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn exe_identity(_pid: u32) -> Option<(u64, u64)> {
    None
}

/// The process that started `pid`, as the kernel keeps it.
#[cfg(target_os = "macos")]
pub fn parent_of(pid: u32) -> Option<u32> {
    kinfo(pid).map(|(ppid, _)| ppid)
}

/// The short name the kernel keeps for `pid`'s program (at most 16 bytes), any user's.
#[cfg(target_os = "macos")]
pub fn name_of(pid: u32) -> Option<String> {
    kinfo(pid).map(|(_, name)| name)
}

/// The short name the kernel keeps for `pid`'s program (`/proc/<pid>/comm`).
#[cfg(target_os = "linux")]
pub fn name_of(pid: u32) -> Option<String> {
    Some(std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?.trim_end().to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn name_of(_pid: u32) -> Option<String> {
    None
}

/// The process that started `pid`: the fourth field of `/proc/<pid>/stat`.
#[cfg(target_os = "linux")]
pub fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn parent_of(_pid: u32) -> Option<u32> {
    None
}

/// The arguments `pid` was started with, its program first, as the kernel keeps them
/// (`KERN_PROCARGS2`: argc, the executable's path, then the arguments, each NUL-ended).
#[cfg(target_os = "macos")]
pub fn args_of(pid: u32) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, i32::try_from(pid).ok()?];
    let mut size: libc::size_t = 0;
    // SAFETY: the first call only reads the size needed; the second writes at most `size` bytes
    // into a buffer of that size.
    unsafe {
        if libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
    }
    let mut buffer = vec![0u8; size];
    // SAFETY: as above.
    unsafe {
        if libc::sysctl(mib.as_mut_ptr(), 3, buffer.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
    }
    buffer.truncate(size);
    let argc = usize::try_from(i32::from_ne_bytes(buffer.get(..4)?.try_into().ok()?)).ok()?;
    let rest = &buffer[4..];
    // The executable's path, then NUL padding, then argv.
    let path_end = rest.iter().position(|byte| *byte == 0)?;
    let args_start = path_end + rest[path_end..].iter().position(|byte| *byte != 0)?;
    let args: Vec<String> = rest[args_start..].split(|byte| *byte == 0).take(argc).map(|arg| String::from_utf8_lossy(arg).into_owned()).collect();
    (args.len() == argc).then_some(args)
}

/// The arguments `pid` was started with, its program first (`/proc/<pid>/cmdline`).
#[cfg(target_os = "linux")]
pub fn args_of(pid: u32) -> Option<Vec<String>> {
    let bytes = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    Some(bytes.split(|byte| *byte == 0).filter(|arg| !arg.is_empty()).map(|arg| String::from_utf8_lossy(arg).into_owned()).collect())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn args_of(_pid: u32) -> Option<Vec<String>> {
    None
}

/// The file `pid` runs, as the kernel resolved it when it started (`proc_pidpath`): never what
/// its arguments say.
#[cfg(target_os = "macos")]
pub fn exe_of(pid: u32) -> Option<PathBuf> {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: proc_pidpath writes at most `buffer.len()` bytes and returns how many.
    let written = unsafe { libc::proc_pidpath(i32::try_from(pid).ok()?, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let written = usize::try_from(written).ok().filter(|written| *written > 0)?;
    buffer.truncate(written);
    Some(PathBuf::from(<OsString as std::os::unix::ffi::OsStringExt>::from_vec(buffer)))
}

/// The file `pid` runs (`/proc/<pid>/exe`).
#[cfg(target_os = "linux")]
pub fn exe_of(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn exe_of(_pid: u32) -> Option<PathBuf> {
    None
}

pub fn session_of(pid: u32) -> Option<u32> {
    let pid = i32::try_from(pid).ok()?;
    // SAFETY: getsid only reads its argument.
    let sid = unsafe { libc::getsid(pid) };
    u32::try_from(sid).ok().filter(|sid| *sid > 0)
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
