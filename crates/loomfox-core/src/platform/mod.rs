//! The few things Loomfox does differently on Windows: where home and the app's state live,
//! the local clock's offset, a file's identity, process groups, links and executable bits.
//! Each is one function here; `unix.rs` keeps what macOS and Linux always did and `windows.rs`
//! is the Windows side, so callers never need a `#[cfg]` of their own.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as sys;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as sys;
#[cfg(windows)]
pub use windows::system_program;

/// The home folder as the environment gives it: `HOME`; on Windows `HOME` when set, else
/// `USERPROFILE`. Callers filter out an empty value as before.
pub fn home() -> Option<OsString> {
    sys::home()
}

/// The app's own state folder (the session host, trusted repos, update state):
/// `~/Library/Application Support/Loomfox`; on Windows `%LOCALAPPDATA%\Loomfox`.
pub fn state_dir() -> Option<PathBuf> {
    sys::state_dir()
}

/// This user's home as the system gives it (the password database on macOS and Linux), never
/// `$HOME`; from the environment on Windows.
pub fn system_home() -> Option<PathBuf> {
    sys::passwd_home()
}

/// Where a supervisor running as root (`loomfox-machine` on a Cloud computer) names the state
/// folder of the user it runs Loomfox as; it counts only while it and its folder are root's
/// alone ([`trusted_state_dir`]).
pub const SYSTEM_STATE_FILE: &str = "/etc/loomfox-state-dir";

/// The app's state folder for the records of who wrote what, trusted repositories and the
/// folder a session host serves: `LOOMFOX_STATE_DIR`, else [`state_dir`]. Release builds
/// resolve it once to its real path and keep it for the life of the process, so what is checked
/// is what is written. Only the folder the system names ([`is_system_state_dir`]) holds records
/// that count in a release build.
pub fn trusted_state_dir() -> Option<PathBuf> {
    let named = || std::env::var_os("LOOMFOX_STATE_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from).or_else(state_dir);
    if cfg!(debug_assertions) {
        return named();
    }
    static PINNED: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    PINNED
        .get_or_init(|| {
            let dir = named()?;
            let _ = std::fs::create_dir_all(&dir);
            Some(std::fs::canonicalize(&dir).unwrap_or(dir))
        })
        .clone()
}

/// Whether the state folder ([`trusted_state_dir`]) is the one the system names: the folder root
/// names in [`SYSTEM_STATE_FILE`], else the one in this user's home as the password database
/// gives it (macOS and Linux), never `$HOME` or `LOOMFOX_STATE_DIR`. A release session host
/// vouches only on it; elsewhere it serves (an isolated test run) and vouches for nothing.
/// Always true in debug builds (tests).
pub fn is_system_state_dir() -> bool {
    if cfg!(debug_assertions) {
        return true;
    }
    let real = |dir: PathBuf| std::fs::canonicalize(&dir).unwrap_or(dir);
    match (trusted_state_dir(), sys::system_state_dir()) {
        (Some(dir), Some(system)) => real(dir) == real(system),
        _ => false,
    }
}

/// Where desktop apps keep their settings for `home`: `~/Library/Application Support` on a Mac,
/// `%APPDATA%` on Windows, `$XDG_CONFIG_HOME` or `~/.config` elsewhere.
pub fn app_support(home: &Path) -> PathBuf {
    sys::app_support(home)
}

/// The local clock's offset from UTC at `at` (seconds since the epoch), in seconds.
pub fn local_offset(at: u64) -> i64 {
    sys::local_offset(at)
}

/// A number naming the file at `path` itself (not a link's target) for as long as it exists:
/// its inode; on Windows its volume serial and file index.
pub fn file_id(path: &Path) -> Option<i64> {
    sys::file_id(path)
}

/// `path`, a file or a folder, opened to read without following a link.
pub fn open_any(path: &Path) -> io::Result<std::fs::File> {
    sys::open_any(path)
}

/// Whether `path` still names the open `file`: not deleted since, nor another put in its place. A
/// lock on `file` keeps others out only while it does.
pub fn still_at(file: &std::fs::File, path: &Path) -> io::Result<bool> {
    match sys::open_any(path) {
        Ok(there) => Ok(sys::identity(file)? == sys::identity(&there)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Whether a process with this id is running now (a pid can be reused, so only as good as
/// the pid is fresh). Zero never is.
pub fn process_alive(pid: u32) -> bool {
    pid != 0 && sys::process_alive(pid)
}

/// When the process with this id started, in a form only good for comparing with itself (it
/// differs between systems, and between starts of the computer). None when it can't be told.
pub fn process_born(pid: u32) -> Option<String> {
    if pid == 0 { None } else { sys::process_born(pid) }
}

/// `pid` and the processes it was started under, nearest first, up to the system's first
/// process (which isn't listed), at most 64. Only `pid` where parents can't be told (Windows).
pub fn lineage(pid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut at = pid;
    while at > 1 && out.len() < 64 && !out.contains(&at) {
        out.push(at);
        match sys::parent_of(at) {
            Some(parent) => at = parent,
            None => break,
        }
    }
    out
}

/// The session (`setsid`) the process `pid` is in: the id of the process that leads it. None
/// where it can't be told.
pub fn session_of(pid: u32) -> Option<u32> {
    if pid == 0 { None } else { sys::session_of(pid) }
}

/// The arguments the process `pid` was started with, its program first, as the kernel keeps
/// them. None where they can't be read (Windows, or a process that ended).
pub fn args_of(pid: u32) -> Option<Vec<String>> {
    if pid == 0 { None } else { sys::args_of(pid) }
}

/// Whether this process was started, however far down, under a Loomfox session host
/// (`loomfox session-host` or `loomfox-app session-host`): then it runs in one of the host's
/// sessions, whatever its environment says. Told from the kernel's own record of its parents and
/// its session leader's, and their arguments, never from a variable. None when that can't be
/// told: a parent whose parent can't be read before the chain reaches the system's first
/// process, a Loomfox program whose arguments can't be read, or Windows, where neither is read.
pub fn under_a_session_host() -> Option<bool> {
    under_a_session_host_of(std::process::id())
}

/// [`under_a_session_host`], for the process `me` (the session host asks it of a caller, by the
/// pid the kernel gives for its socket).
pub fn under_a_session_host_of(me: u32) -> Option<bool> {
    // A process can leave its parents (its own parent ends, and it is the first process's), but
    // not its session without `setsid`: its session leader's parents are walked too. A leader
    // that can't be read is as a parent that can't be.
    if me <= 1 {
        return None;
    }
    let mut under = host_among_parents(me)?;
    match sys::session_of(me) {
        Some(leader) if leader > 1 && leader != me => under |= host_among_parents_of_leader(leader)?,
        _ => {},
    }
    Some(under)
}

/// [`host_among_parents`] for a session leader: the leader itself is looked at first.
fn host_among_parents_of_leader(leader: u32) -> Option<bool> {
    sys::parent_of(leader)?;
    Some(is_session_host(leader)? || host_among_parents(leader)?)
}

/// The names a Loomfox program's file has: the command line, the app, the app's bundle.
const HOSTS: [&str; 3] = ["loomfox", "loomfox-app", "Loomfox"];

fn a_host_name(path: &Path) -> bool {
    path.file_name().is_some_and(|name| HOSTS.contains(&name.to_string_lossy().trim_end_matches(".exe")))
}

/// Whether `pid` is a Loomfox session host, as far as can be told, for "is this inside a
/// host?" (so it counts broadly): run as `session-host`, by a file named as a Loomfox program or
/// with a first argument that says so. None for a Loomfox program whose arguments can't be read.
/// Only another user's process (as root's `login` is) may keep its arguments from us: its short
/// name says it is no host.
fn is_session_host(pid: u32) -> Option<bool> {
    // The kernel's short name for the file it runs comes first: what isn't a Loomfox program's
    // is no host, without reading its arguments (most of a chain, every time a caller is told).
    if sys::name_of(pid).is_some_and(|name| !name.is_empty() && !loomfox_named(&name)) {
        return Some(false);
    }
    match args_of(pid) {
        Some(args) => {
            let named = args.first().is_some_and(|program| a_host_name(Path::new(program))) || sys::exe_of(pid).is_some_and(|exe| a_host_name(&exe));
            Some(named && args.get(1).map(String::as_str) == Some("session-host"))
        },
        None => {
            let name = sys::name_of(pid)?;
            if name.is_empty() || loomfox_named(&name) { None } else { Some(false) }
        },
    }
}

/// Whether the kernel's short name for a program (at most 15 or 16 bytes) may be a Loomfox
/// program's.
fn loomfox_named(name: &str) -> bool {
    name.starts_with("loomfox") || name.starts_with("Loomfox")
}

/// Whether `pid` is a Loomfox session host that may say who a process is ([`vouching_host_of`]):
/// the file it runs, as the kernel resolved it (never its first argument or its name), is one
/// of Loomfox's own programs ([`loomfox_programs`]), run as `session-host`. False when either
/// can't be read.
fn is_verified_host(pid: u32) -> bool {
    loomfox_programs().iter().any(|program| runs_file(pid, program)) && args_of(pid).is_some_and(|args| args.get(1).map(String::as_str) == Some("session-host"))
}

/// The files Loomfox's own programs are, as this one finds them: itself; the command line and
/// the app next to it; the app of the bundle it is in (the command line is
/// `Contents/Resources/bin/loomfox`, the app `Contents/MacOS/loomfox-app`); on a Mac, the app
/// installed in `/Applications`. Compared as files on disk ([`runs_file`]), so a copy made
/// elsewhere, whatever its name, is none of them.
pub fn loomfox_programs() -> &'static [PathBuf] {
    static PROGRAMS: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    PROGRAMS.get_or_init(|| {
        let suffix = std::env::consts::EXE_SUFFIX;
        let (cli, app) = (format!("loomfox{suffix}"), format!("loomfox-app{suffix}"));
        let mut programs = Vec::new();
        if let Some(exe) = std::env::current_exe().ok().and_then(|exe| std::fs::canonicalize(exe).ok()) {
            if let Some(dir) = exe.parent() {
                programs.push(dir.join(&cli));
                programs.push(dir.join(&app));
                if let Some(contents) = dir.parent().and_then(Path::parent).filter(|contents| contents.ends_with("Contents")) {
                    programs.push(contents.join("MacOS").join(&app));
                    programs.push(contents.join("Resources/bin").join(&cli));
                }
            }
            programs.insert(0, exe);
        }
        if cfg!(target_os = "macos") {
            programs.push(PathBuf::from("/Applications/Loomfox.app/Contents/MacOS").join(&app));
        }
        programs.retain(|path| path.is_file());
        programs.dedup();
        programs
    })
}

/// The session host that may say which session the process `me` is in: the outermost one among
/// its parents (else among its session leader's), a verified Loomfox program
/// ([`is_verified_host`]), so a host a bot starts inside its own session never vouches for what
/// runs under it. None when there is none, or when a parent can't be read before the chain
/// reaches the system's first process (it fails closed).
pub fn vouching_host_of(me: u32) -> Option<u32> {
    let chain = |from: u32, with_self: bool| -> Option<Vec<u32>> {
        let mut out = if with_self { vec![from] } else { Vec::new() };
        let mut at = from;
        for _ in 0..64 {
            let parent = sys::parent_of(at)?;
            if parent <= 1 {
                return Some(out);
            }
            out.push(parent);
            at = parent;
        }
        None
    };
    let parents = chain(me, false)?;
    let leader = sys::session_of(me).filter(|leader| *leader > 1 && *leader != me);
    let leaders = match leader {
        Some(leader) => chain(leader, true)?,
        None => Vec::new(),
    };
    vouching_of(&parents, &leaders, is_session_host, is_verified_host)
}

/// [`vouching_host_of`] over the chain of `parents` (nearest first) and the session leader's
/// (`leaders`, the leader first): the outermost process that is (or may be: `host` is None) a
/// session host, of the parents, else of the leader's, if `verified` says it is a real one.
fn vouching_of(parents: &[u32], leaders: &[u32], host: impl Fn(u32) -> Option<bool>, verified: impl Fn(u32) -> bool) -> Option<u32> {
    let outermost = |chain: &[u32]| chain.iter().rev().copied().find(|pid| host(*pid) != Some(false));
    outermost(parents).or_else(|| outermost(leaders)).filter(|pid| verified(*pid))
}

/// Whether a session host is among `pid`'s parents, up to the system's first process. None when
/// a parent can't be read before then, or can't be told from a host ([`is_session_host`]).
fn host_among_parents(pid: u32) -> Option<bool> {
    let mut at = pid;
    for _ in 0..64 {
        let parent = sys::parent_of(at)?;
        if parent <= 1 {
            return Some(false);
        }
        at = parent;
        if is_session_host(at)? {
            return Some(true);
        }
    }
    None
}

/// Whether the process `pid` left the processes that started it: its parent is the system's
/// first process (its own ended, or it forked twice), or it leads a session of its own
/// (`setsid`). Such a process may be anything a session's program left running, so outside
/// every session it is told from nothing; None when that can't be read.
pub fn cut_loose(pid: u32) -> Option<bool> {
    if pid <= 1 {
        return None;
    }
    let parent = sys::parent_of(pid)?;
    Some(parent <= 1 || sys::session_of(pid) == Some(pid))
}

/// The file the process `pid` runs, as the kernel resolved it. None where it can't be read.
pub fn exe_of(pid: u32) -> Option<PathBuf> {
    if pid == 0 { None } else { sys::exe_of(pid) }
}

/// Whether the process `pid` runs the very file `program` is: the file the kernel holds for it
/// ([`exe_identity`]) against `program` on disk, never by a path, its name or its arguments.
pub fn runs_file(pid: u32, program: &Path) -> bool {
    match (exe_identity(pid), std::fs::metadata(program)) {
        (Some(running), Ok(meta)) => running == file_key(&meta),
        _ => false,
    }
}

/// The file the process `pid` runs, as the kernel holds it (device and inode on macOS and
/// Linux): the same while the file is moved or replaced at its path, another once the process
/// runs another program. None where it can't be read (Windows, another user's process, a file
/// deleted since).
pub fn exe_identity(pid: u32) -> Option<(u64, u64)> {
    if pid == 0 { None } else { sys::exe_identity(pid) }
}

/// Whether the process `pid` runs in a sandbox: Seatbelt on macOS (the fence Loomfox puts
/// around agents among them); false where none is told.
pub fn is_sandboxed(pid: u32) -> bool {
    pid != 0 && sys::is_sandboxed(pid)
}

/// The app's own program files among [`loomfox_programs`] (`loomfox-app`).
pub fn app_programs() -> Vec<&'static Path> {
    let app = format!("loomfox-app{}", std::env::consts::EXE_SUFFIX);
    loomfox_programs().iter().filter(|path| path.file_name().is_some_and(|name| *name == *app)).map(PathBuf::as_path).collect()
}

/// The `loomfox-app` subcommands an agent runs (its hooks and wrappers): a process running the
/// app's file with one of these is no app.
pub const HELPER_COMMANDS: [&str; 4] = ["hook", "shim", "which-real", "hook-settings"];

/// Whether the process `pid` is the app: it runs one of the app's own files ([`app_programs`])
/// and none of its helper subcommands ([`HELPER_COMMANDS`]), its arguments read.
pub fn runs_the_app(pid: u32) -> bool {
    let apps = app_programs();
    apps.iter().any(|app| runs_file(pid, app)) && args_of(pid).is_some_and(|args| !args.get(1).is_some_and(|command| HELPER_COMMANDS.contains(&command.as_str())))
}

/// Programs that start a terminal or a login for you, by the kernel's short name for them: what
/// runs below one of them (and no process cut loose on the way) was started from a terminal.
/// Shells and terminal multiplexers aren't among them.
const TERMINALS: [&str; 10] = ["login", "sshd", "sshd-session", "Terminal", "gnome-terminal-", "konsole", "xterm", "kgx", "ptyxis", "systemd"];

/// Whether `pid` starts terminals or logins for you: another user's process (root's `login`,
/// `sshd`), the app ([`runs_the_app`]), or a terminal program ([`TERMINALS`]) whose file is the
/// system's own (in folders only root may change).
fn is_anchor(pid: u32) -> bool {
    if my_uid().is_some_and(|me| sys::uid_of(pid).is_some_and(|uid| uid != me)) || runs_the_app(pid) {
        return true;
    }
    let terminal = sys::name_of(pid).is_some_and(|name| TERMINALS.contains(&name.as_str()));
    terminal && sys::exe_of(pid).is_some_and(|exe| system_file(&exe) && runs_file(pid, &exe))
}

#[cfg(unix)]
fn my_uid() -> Option<u32> {
    // SAFETY: geteuid only reads this process's own user.
    Some(unsafe { libc::geteuid() })
}

#[cfg(not(unix))]
fn my_uid() -> Option<u32> {
    None
}

/// Whether `path` and every folder above it are root's and writable by no one else.
#[cfg(unix)]
fn system_file(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    path.is_absolute() && path.ancestors().all(|at| std::fs::symlink_metadata(at).is_ok_and(|meta| meta.uid() == 0 && meta.mode() & 0o022 == 0))
}

#[cfg(not(unix))]
fn system_file(_path: &Path) -> bool {
    false
}

/// Whether the process `pid` may start a session host that vouches ([`crate::host_start`]): no
/// session host is among its parents or its session leader's, and it is the app
/// ([`runs_the_app`]) or was started from a terminal, a login or the app with nothing cut loose
/// on the way, itself included ([`cut_loose`], [`anchored`]), every parent read. Debug builds
/// (tests, run by a test rather than from a terminal) don't ask for the terminal.
pub fn may_start_vouching(pid: u32) -> bool {
    if under_a_session_host_of(pid) != Some(false) {
        return false;
    }
    runs_the_app(pid) || (cut_loose(pid) == Some(false) && (cfg!(debug_assertions) || anchored(pid) == Some(true)))
}

/// Whether the process `pid` was started from a terminal, a login or the app, with nothing cut
/// loose on the way ([`cut_loose`]): going up from it (and from its session leader), a process
/// that starts terminals ([`is_anchor`]) comes before any whose parent is the system's first
/// process. None when a parent can't be read before one or the other (it fails closed).
pub fn anchored(pid: u32) -> Option<bool> {
    anchored_with(pid, &|_| false)
}

/// [`anchored`], with `also` naming more processes that start terminals (tests name their own).
pub fn anchored_with(pid: u32, also: &dyn Fn(u32) -> bool) -> Option<bool> {
    let walk = |from: u32| -> Option<bool> {
        let mut at = from;
        for _ in 0..64 {
            if also(at) || is_anchor(at) {
                return Some(true);
            }
            let parent = sys::parent_of(at)?;
            if parent <= 1 {
                return Some(false);
            }
            at = parent;
        }
        None
    };
    if pid <= 1 {
        return None;
    }
    if !walk(pid)? {
        return Some(false);
    }
    match sys::session_of(pid) {
        Some(leader) if leader > 1 && leader != pid => walk(leader),
        _ => Some(true),
    }
}

#[cfg(unix)]
fn file_key(meta: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

#[cfg(not(unix))]
fn file_key(meta: &std::fs::Metadata) -> (u64, u64) {
    (meta.len(), meta.modified().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |at| at.as_nanos() as u64))
}

/// Whether a process seen before still runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Running {
    Yes,
    No,
    CantTell,
}

/// Whether the process that had the id `pid` and started at `born` ([`process_born`]) still runs,
/// and not another one that has its id by now.
pub fn still_running(pid: u32, born: Option<&str>) -> Running {
    if !process_alive(pid) {
        return Running::No;
    }
    match (born, process_born(pid)) {
        (Some(then), Some(now)) if then == now => Running::Yes,
        (Some(_), Some(_)) => Running::No,
        // It may have ended between the two looks.
        _ if !process_alive(pid) => Running::No,
        _ => Running::CantTell,
    }
}

/// Starts `command` in a process group of its own, so [`kill_group`] ends what it starts too.
pub fn own_group(command: &mut Command) -> &mut Command {
    sys::own_group(command)
}

/// Starts `command` apart from this process's group and terminal job, so it outlives the
/// terminal closing (a Stop cleanup request). Falls back to [`own_group`] if an outer job on
/// Windows disallows breakaway.
pub fn spawn_detached(command: &mut Command) -> io::Result<Child> {
    sys::spawn_detached(command)
}

/// A [`Command`] for `program` that starts it with no signal blocked. A program inherits the
/// signal mask of the thread that starts it (Rust's `Command` keeps it), and the app's
/// background threads block most signals: without this, what the app starts from them (git,
/// `open`, an installer, the session host) would ignore SIGTERM and Ctrl-C. Every program
/// Loomfox starts is made here.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    sys::command(program.as_ref())
}

/// Runs `start` with this thread's signals unblocked, then blocks again what was blocked: for
/// what starts a program without a [`Command`] of ours (a terminal's PTY), so the program
/// starts with no signal blocked, as [`command`]'s do.
pub fn with_signals_unblocked<T>(start: impl FnOnce() -> T) -> T {
    sys::with_signals_unblocked(start)
}

static STOP: AtomicBool = AtomicBool::new(false);
static STOP_DONE: AtomicBool = AtomicBool::new(false);

/// From now on, Stop doesn't end this program: closing its terminal (SIGHUP; on Windows the
/// console's close event), SIGTERM and Ctrl-C only set [`stop_requested`], and the program tidies
/// up, calls [`stop_done`] and exits.
pub fn catch_stop() {
    sys::catch_stop()
}

/// Whether Stop came since [`catch_stop`].
pub fn stop_requested() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// The program has tidied up after Stop (Windows ends it as soon as this is said, or after a few
/// seconds).
pub fn stop_done() {
    STOP_DONE.store(true, Ordering::SeqCst)
}

/// Puts standard input into noncanonical mode (no kernel line-length cap, so long pastes arrive
/// whole) and restores its previous mode on drop. Does nothing when standard input isn't a
/// terminal.
pub struct RawStdin {
    _guard: sys::RawStdin,
}

impl RawStdin {
    pub fn enter() -> Self {
        Self { _guard: sys::RawStdin::enter() }
    }
}

/// Kills the process group led by `pid` (started with [`own_group`]); on Windows the process
/// tree under `pid`.
pub fn kill_group(pid: u32) {
    sys::kill_group(pid)
}

/// Makes `link` point at `target` (a file or a folder). Windows makes symlinks only with
/// Developer Mode or admin rights; without them it copies `target` there instead (a folder's
/// symlinks are skipped, as [`crate::fs::copy_fresh`] does).
pub fn link_or_copy(target: &Path, link: &Path) -> io::Result<()> {
    sys::link_or_copy(target, link)
}

/// Makes `link` a symbolic link to `target`, and never a copy: on Windows, without Developer
/// Mode or admin rights, this fails ("Can't copy a link on Windows without Developer Mode").
pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    sys::symlink(target, link)
}

/// Sets `path`'s Unix mode bits (`0o755`, `0o600`, …). Windows has none: nothing to do.
pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    sys::set_mode(path, mode)
}

/// Whether `path` is a file this user can run: an execute bit; on Windows any file (the
/// extension is chosen by [`executable_names`]).
pub fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && sys::runnable(&meta))
}

/// Whether a file with this metadata runs as a program (as [`is_executable`] tells).
pub(crate) fn runnable(meta: &std::fs::Metadata) -> bool {
    sys::runnable(meta)
}

/// The file names `command` may have on disk: itself; on Windows also with each `PATHEXT`
/// extension (`claude.exe`, `codex.cmd`) when it has none of its own.
pub fn executable_names(command: &str) -> Vec<String> {
    sys::executable_names(command)
}

/// `path` with every link followed, as `std::fs::canonicalize` gives it, but on Windows
/// without the `\\?\` prefix when the plain form names the same file: git and most programs
/// can't use verbatim paths.
pub fn real_path(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let real = std::fs::canonicalize(path)?;
    Ok(if cfg!(windows) { plain_path(real) } else { real })
}

/// Characters that widen a Claude Code permission rule such as `Read(//dir/**)`.
pub const GLOB_CHARS: [char; 8] = ['*', '?', '[', ']', '{', '}', '(', ')'];

/// Whether `path` has a character that would widen a permission rule built from it.
pub fn has_glob_chars(path: &Path) -> bool {
    path.as_os_str().as_encoded_bytes().iter().any(|&b| matches!(b, b'*' | b'?' | b'[' | b']' | b'{' | b'}' | b'(' | b')'))
}

/// `path` as text when it is a plain absolute path: on Unix one that starts with `/`; on
/// Windows a drive path (`C:\x\y`) with no `\\?\` or UNC prefix, no `/`, and no `.` or `..`
/// part. None otherwise: such a path is never handed to an agent as a grant.
pub fn plain_absolute(path: &Path) -> Option<&str> {
    let text = path.to_str()?;
    if cfg!(windows) { windows_drive_path(text).then_some(text) } else { text.starts_with('/').then_some(text) }
}

/// `path` as a Claude Code permission-rule path from the filesystem root, for `Read({rule}/**)`:
/// `//co/x` for `/co/x`, and on Windows `//c/co/x` for `C:\co\x` (Claude Code matches
/// Windows paths in POSIX form, `C:\Users\alice` as `/c/Users/alice`). None when `path`
/// isn't [`plain_absolute`].
pub fn claude_rule_root(path: &Path) -> Option<String> {
    let text = plain_absolute(path)?;
    if cfg!(windows) { windows_rule_root(text) } else { Some(format!("/{text}")) }
}

fn has_dot_segment(bytes: &[u8]) -> bool {
    let mut start = 0;
    let mut i = 0;
    while i <= bytes.len() {
        if i == bytes.len() || bytes[i] == b'\\' {
            let part = &bytes[start..i];
            if part == b"." || part == b".." {
                return true;
            }
            start = i + 1;
        }
        i += 1;
    }
    false
}

/// Whether `text` is `X:\` followed by plain parts separated by `\`.
fn windows_drive_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\'
        && !bytes.contains(&b'/')
        && !has_dot_segment(&bytes[3..])
}

/// [`claude_rule_root`] for a Windows drive path: `C:\co\x` as `//c/co/x`.
fn windows_rule_root(text: &str) -> Option<String> {
    if !windows_drive_path(text) {
        return None;
    }
    let drive = text[..1].to_ascii_lowercase();
    let rest: Vec<&str> = text[3..].split('\\').filter(|part| !part.is_empty()).collect();
    Some(if rest.is_empty() { format!("//{drive}") } else { format!("//{drive}/{}", rest.join("/")) })
}

/// The real path of `dir` when it lies under `company_root` with no link in `dir` or any folder
/// between and its real path stays inside the company's real path; None otherwise.
pub fn real_dir_inside(company_root: &Path, dir: &Path) -> Option<PathBuf> {
    let below = dir.strip_prefix(company_root).ok()?;
    let mut walk = company_root.to_path_buf();
    for part in below.components() {
        // A `..` could climb out after the link checks have passed.
        let std::path::Component::Normal(part) = part else { return None };
        walk.push(part);
        if !std::fs::symlink_metadata(&walk).ok()?.file_type().is_dir() {
            return None;
        }
    }
    let (real, root) = (real_path(dir).ok()?, real_path(company_root).ok()?);
    real.starts_with(&root).then_some(real)
}

/// The path to hand an agent a read grant for `dir`, or None when sharing it isn't safe: `dir`
/// must pass [`real_dir_inside`] (under `company_root`, no link on the way) and its real path
/// must have no glob characters. The answer is the real path, never `dir` as given: a caller
/// that gets None makes the call without the grant. This checks the path TO the folder only;
/// entries inside it can still be links, so a folder others write into is copied first
/// ([`crate::dm_read`]).
pub fn safe_read_grant(company_root: &Path, dir: &Path) -> Option<PathBuf> {
    real_dir_inside(company_root, dir).filter(|real| !has_glob_chars(real))
}

/// [`real_path`] as a method, in place of `Path::canonicalize`.
pub trait RealPath {
    fn real_path(&self) -> io::Result<PathBuf>;
}

impl RealPath for Path {
    fn real_path(&self) -> io::Result<PathBuf> {
        real_path(self)
    }
}

/// `\\?\C:\x` as `C:\x` and `\\?\UNC\host\share` as `\\host\share`, when nothing in the
/// path needs the verbatim form (it is short enough and has no `.`/`..` or trailing dots or
/// spaces that a plain path would normalise away).
fn plain_path(path: PathBuf) -> PathBuf {
    const MAX_PATH: usize = 260;
    let Some(text) = path.to_str() else { return path };
    let plain = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
        && rest.as_bytes()[0].is_ascii_alphabetic()
    {
        rest.to_string()
    } else {
        return path;
    };
    let tame = |part: &str| part != "." && part != ".." && !part.ends_with('.') && !part.ends_with(' ');
    if plain.len() < MAX_PATH && plain.split('\\').skip(1).filter(|part| !part.is_empty()).all(tame) {
        PathBuf::from(plain)
    } else {
        path
    }
}

/// Removes a file or a link (on Windows a link to a folder is removed as a folder), never
/// what a link points at.
pub fn remove_link(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(_) if cfg!(windows) && std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) => {
            std::fs::remove_dir(path)
        },
        result => result,
    }
}

/// What separates the folders of a `PATH` value.
pub const PATH_SEPARATOR: char = if cfg!(windows) { ';' } else { ':' };

/// The command's own file name in a bin folder: `loomfox`; `loomfox.exe` on Windows.
pub fn exe_name(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// Whether `command` names a path (has a separator) rather than a name to look up on `PATH`.
pub fn is_path_like(command: &str) -> bool {
    command.contains('/') || (cfg!(windows) && command.contains('\\'))
}

/// A saved password from the system's password store (the macOS Keychain), by service and
/// account. `Ok(None)`: none is saved.
pub fn secret(service: &str, account: &str) -> Result<Option<String>, String> {
    #[cfg(test)]
    return Ok(fake_secrets::get(service, account));
    #[cfg(not(test))]
    sys::secret(service, account)
}

/// Saves a password in the system's password store, replacing one saved before.
pub fn set_secret(service: &str, account: &str, secret: &str) -> Result<(), String> {
    #[cfg(test)]
    {
        fake_secrets::set(service, account, Some(secret));
        Ok(())
    }
    #[cfg(not(test))]
    sys::set_secret(service, account, secret)
}

/// Deletes a saved password; none saved is fine.
pub fn delete_secret(service: &str, account: &str) -> Result<(), String> {
    #[cfg(test)]
    {
        fake_secrets::set(service, account, None);
        Ok(())
    }
    #[cfg(not(test))]
    sys::delete_secret(service, account)
}

/// Tests never touch the real Keychain.
#[cfg(test)]
mod fake_secrets {
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static SAVED: RefCell<HashMap<(String, String), String>> = RefCell::default();
    }

    pub fn get(service: &str, account: &str) -> Option<String> {
        SAVED.with(|saved| saved.borrow().get(&(service.to_string(), account.to_string())).cloned())
    }

    pub fn set(service: &str, account: &str, secret: Option<&str>) {
        SAVED.with(|saved| {
            let key = (service.to_string(), account.to_string());
            match secret {
                Some(secret) => saved.borrow_mut().insert(key, secret.to_string()),
                None => saved.borrow_mut().remove(&key),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    /// A company with `direct/mira/files`, and a folder outside it.
    fn grant_setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let scratch = tempfile::tempdir().unwrap();
        let company = scratch.path().join("co");
        let outside = scratch.path().join("outside");
        std::fs::create_dir_all(company.join("direct/mira/files")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        (scratch, company, outside)
    }

    #[test]
    fn a_plain_folder_in_the_company_is_granted_by_its_real_path() {
        let (_scratch, company, _) = grant_setup();
        let files = company.join("direct/mira/files");
        assert_eq!(super::safe_read_grant(&company, &files), Some(real_path(&files).unwrap()));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_or_above_the_folder_is_never_granted() {
        let (_scratch, company, outside) = grant_setup();
        // The files folder is itself a link out of the company.
        std::fs::remove_dir(company.join("direct/mira/files")).unwrap();
        std::os::unix::fs::symlink(&outside, company.join("direct/mira/files")).unwrap();
        assert_eq!(super::safe_read_grant(&company, &company.join("direct/mira/files")), None);
        // A parent is a link, even one that stays inside the company.
        let (_scratch, company, outside) = grant_setup();
        std::fs::create_dir(outside.join("files")).unwrap();
        std::fs::remove_dir_all(company.join("direct/mira")).unwrap();
        std::os::unix::fs::symlink(&outside, company.join("direct/mira")).unwrap();
        assert_eq!(super::safe_read_grant(&company, &company.join("direct/mira/files")), None);
        std::fs::remove_file(company.join("direct/mira")).unwrap();
        std::os::unix::fs::symlink(company.join("direct"), company.join("direct/mira")).unwrap();
        assert_eq!(super::safe_read_grant(&company, &company.join("direct/mira/files")), None);
    }

    #[test]
    fn a_folder_outside_the_company_is_never_granted() {
        let (_scratch, company, outside) = grant_setup();
        assert_eq!(super::safe_read_grant(&company, &outside), None);
        assert_eq!(super::safe_read_grant(&company, &company.join("direct/../../outside")), None);
    }

    #[cfg(unix)]
    #[test]
    fn glob_characters_are_never_granted() {
        for odd in ["a*b", "a?b", "a[b", "a]b", "a{b", "a}b", "a(b", "a)b"] {
            let (_scratch, company, _) = grant_setup();
            let files = company.join("direct").join(odd).join("files");
            std::fs::create_dir_all(&files).unwrap();
            assert_eq!(super::safe_read_grant(&company, &files), None, "{odd}");
        }
    }

    #[test]
    fn a_windows_drive_path_becomes_claude_codes_posix_rule_form() {
        assert_eq!(super::windows_rule_root(r"C:\Users\mina\loomfox\dm-read\1-a-0").as_deref(), Some("//c/Users/mina/loomfox/dm-read/1-a-0"));
        assert_eq!(super::windows_rule_root(r"d:\x\").as_deref(), Some("//d/x"));
        assert_eq!(super::windows_rule_root(r"C:\").as_deref(), Some("//c"));
        for refused in [r"\\?\C:\x", r"\\server\share\x", r"\co\x", r"C:x", r"C:/x", r"C:\x\..\y", r"C:\.\y", "/co/x", "co"] {
            assert_eq!(super::windows_rule_root(refused), None, "{refused}");
        }
    }

    #[test]
    fn a_plain_absolute_path_is_a_rule_from_the_root() {
        if cfg!(windows) {
            assert_eq!(super::claude_rule_root(Path::new(r"C:\co\files")).as_deref(), Some("//c/co/files"));
            assert_eq!(super::claude_rule_root(Path::new("/co/files")), None);
        } else {
            assert_eq!(super::claude_rule_root(Path::new("/co/files")).as_deref(), Some("//co/files"));
        }
        assert_eq!(super::claude_rule_root(Path::new("files")), None);
    }

    #[test]
    fn verbatim_paths_are_made_plain_only_when_that_names_the_same_file() {
        let plain = |text: &str| super::plain_path(PathBuf::from(text)).to_string_lossy().into_owned();
        assert_eq!(plain(r"\\?\C:\Users\mina\loomfox"), r"C:\Users\mina\loomfox");
        assert_eq!(plain(r"\\?\UNC\server\share\x"), r"\\server\share\x");
        assert_eq!(plain(r"\\?\C:\odd.\x"), r"\\?\C:\odd.\x");
        assert_eq!(plain(r"\\?\Volume{1234}\x"), r"\\?\Volume{1234}\x");
        let long = format!(r"\\?\C:\{}", "a".repeat(300));
        assert_eq!(plain(&long), long);
        assert_eq!(plain("/Users/mina"), "/Users/mina");
    }

    use super::*;

    #[test]
    fn a_file_keeps_its_id_and_another_file_has_another() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        std::fs::write(&one, "1").unwrap();
        std::fs::write(&two, "2").unwrap();
        assert!(file_id(&one).is_some());
        assert_eq!(file_id(&one), file_id(&one));
        assert_ne!(file_id(&one), file_id(&two));
        // A folder has one too (the trust key is a repository's .git folder).
        assert!(file_id(dir.path()).is_some());
        assert_eq!(file_id(&dir.path().join("missing")), None);
    }

    #[test]
    fn a_link_or_its_copy_reads_as_the_target() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("skills/review");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "review").unwrap();
        let linked = dir.path().join("plugin/review");
        std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
        link_or_copy(&skill, &linked).unwrap();
        assert_eq!(std::fs::read_to_string(linked.join("SKILL.md")).unwrap(), "review");
        let file = dir.path().join("plugin/notes.md");
        link_or_copy(&skill.join("SKILL.md"), &file).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "review");
    }

    #[test]
    fn the_local_offset_is_a_real_time_zone() {
        let offset = local_offset(1_765_000_000);
        assert!((-14 * 3600..=14 * 3600).contains(&offset), "{offset}");
        assert_eq!(offset % 60, 0);
    }

    #[test]
    fn program_names_and_paths() {
        assert_eq!(exe_name("loomfox"), format!("loomfox{}", std::env::consts::EXE_SUFFIX));
        assert!(is_path_like("/usr/local/bin/claude"));
        assert!(!is_path_like("claude"));
        let names = executable_names("claude");
        if cfg!(windows) {
            assert!(names.contains(&"claude.exe".to_string()), "{names:?}");
            assert!(!names.contains(&"claude".to_string()));
            assert_eq!(executable_names("claude.exe"), ["claude.exe"]);
            assert!(is_path_like(r"C:\Tools\claude.exe"));
        } else {
            assert_eq!(names, ["claude"]);
        }
    }

    #[test]
    fn home_and_the_state_folder() {
        // Whatever the machine, the state folder is named for Loomfox.
        if let Some(dir) = state_dir() {
            assert!(dir.ends_with("Loomfox"), "{}", dir.display());
        }
        if cfg!(windows) {
            assert!(home().is_some_and(|home| !home.is_empty()), "USERPROFILE is always set");
        }
    }

    #[test]
    fn a_group_started_apart_is_ended_with_what_it_started() {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("ping");
            command.args(["-n", "30", "127.0.0.1"]);
            command
        } else {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "sleep 30"]);
            command
        };
        command.stdout(std::process::Stdio::null());
        let mut child = own_group(&mut command).spawn().unwrap();
        kill_group(child.id());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            assert!(std::time::Instant::now() < deadline, "the group outlived kill_group");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// The file a process runs is the one the kernel holds: moved, or another put at its path,
    /// it is still the file it runs (and not the new one); a process that runs another program
    /// runs that one.
    #[cfg(unix)]
    #[test]
    fn a_process_runs_the_file_the_kernel_holds_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("prog");
        std::fs::copy("/bin/sleep", &program).unwrap();
        let mut child = Command::new(&program).arg("30").spawn().unwrap();
        let seen = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            runs_file(child.id(), &program)
        });
        assert!(seen);
        let moved = dir.path().join("moved");
        std::fs::rename(&program, &moved).unwrap();
        std::fs::copy("/bin/sleep", &program).unwrap();
        assert!(runs_file(child.id(), &moved), "the file it runs, moved");
        assert!(!runs_file(child.id(), &program), "another file put at its old path");
        let _ = child.kill();
        let _ = child.wait();
        // A shell that runs another program in its place runs that one.
        let mut execs = Command::new("/bin/bash").args(["-c", "sleep 0.5; exec /bin/sleep 30"]).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(runs_file(execs.id(), Path::new("/bin/bash")));
        let ran = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            runs_file(execs.id(), Path::new("/bin/sleep"))
        });
        assert!(ran && !runs_file(execs.id(), Path::new("/bin/bash")));
        let _ = execs.kill();
        let _ = execs.wait();
    }

    /// A process whose chain reaches the system's first process before a terminal, a login or
    /// the app is not anchored: one started by a process cut loose, and one cut loose itself.
    #[cfg(unix)]
    #[test]
    fn a_process_below_one_cut_loose_is_not_anchored() {
        use std::os::unix::process::CommandExt;
        // `sh` leads a session of its own (setsid) and its parent ends, so the first process
        // takes it; then its child runs.
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let mut outer = Command::new("/bin/sh");
        outer.arg("-c").arg(format!("/bin/sh -c 'sleep 30 & echo $! > {}; wait' & exit 0", pidfile.display()));
        // Safety: setsid is async-signal-safe, called between fork and exec.
        unsafe {
            outer.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
        }
        outer.status().unwrap();
        let child = (0..200)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(20));
                std::fs::read_to_string(&pidfile).ok().and_then(|text| text.trim().parse::<u32>().ok())
            })
            .unwrap();
        // Its parent is the reparented shell, not the first process.
        let parent = sys::parent_of(child).unwrap();
        assert!(parent > 1);
        assert_eq!(cut_loose(child), Some(false), "the child itself isn't cut loose");
        assert_eq!(anchored(child), Some(false), "but one above it is");
        unsafe {
            libc::kill(child as i32, libc::SIGKILL);
            libc::kill(parent as i32, libc::SIGKILL);
        }
    }

    /// A state folder named in a file counts only while the file and its folder are root's alone.
    #[cfg(unix)]
    #[test]
    fn a_state_folder_named_by_anyone_but_root_is_not_taken() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state-dir");
        std::fs::write(&file, "/somewhere/else\n").unwrap();
        assert_eq!(sys::named_by_root(&file), None);
        assert_eq!(sys::named_by_root(Path::new("/nonexistent/loomfox/state-dir")), None);
    }

    /// A host is told by the file it runs on disk, never its name: a program copied to a file
    /// named `loomfox` is none of Loomfox's, while this very program is.
    #[cfg(unix)]
    #[test]
    fn a_copy_named_loomfox_is_no_loomfox_program() {
        let me = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(loomfox_programs().first(), Some(&me));
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("loomfox");
        std::fs::copy("/bin/sleep", &copy).unwrap();
        let mut child = Command::new(&copy).arg("30").spawn().unwrap();
        let named = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            exe_of(child.id()).is_some_and(|exe| a_host_name(&exe))
        });
        assert!(named, "its file is named as a Loomfox program's");
        assert!(!loomfox_programs().iter().any(|program| runs_file(child.id(), program)));
        assert!(!is_verified_host(child.id()));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn a_detached_command_runs_and_exits() {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/c", "exit 0"]);
            command
        } else {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "exit 0"]);
            command
        };
        let status = spawn_detached(&mut command).unwrap().wait().unwrap();
        assert!(status.success());
    }

    /// The kernel names every parent of this test, another user's too (root's `login` under
    /// Terminal), up to the system's first process, and none of them is a session host: so a
    /// command run here is told outside every session, not an unknown caller.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_process_outside_loomfox_is_told_outside_every_session() {
        let chain = lineage(std::process::id());
        assert!(chain.len() > 1, "{chain:?}");
        assert!(chain.iter().skip(1).all(|pid| sys::name_of(*pid).is_some_and(|name| !name.is_empty())), "{chain:?}");
        assert_eq!(under_a_session_host(), Some(false), "{chain:?}");
    }

    /// Only the outermost session host above a process may say who it is, and only a verified
    /// one: a host started inside a session (or a look-alike that can't be told from one) never.
    #[test]
    fn only_the_outermost_verified_host_vouches() {
        // 10 runs the CLI; 20 is a host a bot started in its session; 30 is the app's host.
        let host = |pid: u32| match pid {
            20 | 30 => Some(true),
            25 => None,
            _ => Some(false),
        };
        let real = |pid: u32| pid == 30 || pid == 20;
        assert_eq!(vouching_of(&[11, 20, 21, 30, 31], &[], host, real), Some(30), "the outermost, not the nearest");
        assert_eq!(vouching_of(&[11, 20, 21], &[], host, real), Some(20));
        assert_eq!(vouching_of(&[11, 20, 21, 30], &[], host, |pid| pid == 20), None, "the outermost isn't verified: none");
        assert_eq!(vouching_of(&[11, 20, 25], &[], host, real), None, "one that can't be told from a host, above it: none");
        assert_eq!(vouching_of(&[11, 12], &[40, 30, 41], host, real), Some(30), "else the session leader's");
        assert_eq!(vouching_of(&[11, 12], &[], host, real), None);
        // A plain process here has none.
        assert_eq!(vouching_host_of(std::process::id()), None);
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(9)]
    fn windows_drive_path_rejects_traversal_and_forward_slashes() {
        let len: usize = kani::any();
        kani::assume(len <= 7);
        let raw: [u8; 7] = kani::any();
        for &b in &raw[..len] {
            kani::assume(b < 128);
        }
        // SAFETY: every byte in raw[..len] is assumed < 128 (valid ASCII UTF-8).
        let text = unsafe { std::str::from_utf8_unchecked(&raw[..len]) };
        let valid = windows_drive_path(text);
        if valid {
            assert!(text.len() >= 3);
            assert!(text.as_bytes()[0].is_ascii_alphabetic());
            assert_eq!(text.as_bytes()[1], b':');
            assert_eq!(text.as_bytes()[2], b'\\');
            assert!(!text.as_bytes().contains(&b'/'));
            assert!(!has_dot_segment(&text.as_bytes()[3..]));
        }
    }

    #[kani::proof]
    #[kani::unwind(8)]
    fn has_glob_chars_matches_glob_table() {
        let len: usize = kani::any();
        kani::assume(len <= 6);
        let raw: [u8; 6] = kani::any();
        for &b in &raw[..len] {
            kani::assume(b < 128);
        }
        // SAFETY: every byte in raw[..len] is assumed < 128 (valid ASCII UTF-8).
        let text = unsafe { std::str::from_utf8_unchecked(&raw[..len]) };
        let expected = text.bytes().any(|b| matches!(b, b'*' | b'?' | b'[' | b']' | b'{' | b'}' | b'(' | b')'));
        assert_eq!(has_glob_chars(Path::new(text)), expected);
    }
}
