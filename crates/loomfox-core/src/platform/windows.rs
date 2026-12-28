//! Windows.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx,
};
use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

pub fn home() -> Option<OsString> {
    std::env::var_os("HOME").filter(|home| !home.is_empty()).or_else(|| std::env::var_os("USERPROFILE"))
}

pub fn app_support(home: &Path) -> PathBuf {
    std::env::var_os("APPDATA").filter(|dir| !dir.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Roaming"))
}

pub fn state_dir() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().filter(|home| !home.is_empty()).map(|home| PathBuf::from(home).join("AppData").join("Local")))?;
    Some(local.join("Loomfox"))
}

/// The home folder, from the environment on Windows.
pub fn passwd_home() -> Option<PathBuf> {
    home().filter(|home| !home.is_empty()).map(PathBuf::from)
}

/// [`state_dir`]: on Windows from the environment as well.
pub fn system_state_dir() -> Option<PathBuf> {
    state_dir()
}

pub fn catch_stop() {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    unsafe extern "system" fn on_stop(_: u32) -> windows_sys::core::BOOL {
        super::STOP.store(true, Ordering::SeqCst);
        // Windows ends the program when this returns, so wait (briefly) for it to tidy up.
        let until = Instant::now() + Duration::from_secs(4);
        while !super::STOP_DONE.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        1
    }
    // SAFETY: the handler only touches atomics and sleeps.
    unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(on_stop), 1) };
}

pub struct RawStdin(Option<(windows_sys::Win32::Foundation::HANDLE, u32)>);

// SAFETY: a console standard-input handle may be restored from any thread.
unsafe impl Send for RawStdin {}

impl RawStdin {
    pub fn enter() -> Self {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Console::{
            ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
        };
        // SAFETY: STD_INPUT_HANDLE is a standard handle id; GetConsoleMode fails cleanly on pipes.
        let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Self(None);
        }
        let mut saved = 0u32;
        if unsafe { GetConsoleMode(handle, &mut saved) } == 0 {
            return Self(None);
        }
        let raw = saved & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT);
        if unsafe { SetConsoleMode(handle, raw) } == 0 {
            return Self(None);
        }
        Self(Some((handle, saved)))
    }
}

impl Drop for RawStdin {
    fn drop(&mut self) {
        if let Some((handle, saved)) = self.0.take() {
            // SAFETY: restores the console mode captured in `enter`.
            unsafe { windows_sys::Win32::System::Console::SetConsoleMode(handle, saved) };
        }
    }
}

pub fn local_offset(at: u64) -> i64 {
    use chrono::{Offset, TimeZone};
    let Ok(at) = i64::try_from(at) else { return 0 };
    chrono::Local.timestamp_opt(at, 0).single().map_or(0, |time| i64::from(time.offset().fix().local_minus_utc()))
}

pub fn file_id(path: &Path) -> Option<i64> {
    // Opened for no access at all, only to ask what it is; a folder needs BACKUP_SEMANTICS and
    // a link is asked about itself (OPEN_REPARSE_POINT), as `symlink_metadata` would.
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    // SAFETY: the handle is open for the call; the struct is plain data written by it.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return None;
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some((index ^ (u64::from(info.dwVolumeSerialNumber) << 32)) as i64)
}

/// `path`, a file or a folder, opened to read without following a link.
pub fn open_any(path: &Path) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).open(path)
}

/// What tells one open file from another: its volume and its 128-bit file id.
pub fn identity(file: &std::fs::File) -> io::Result<(u64, [u8; 16])> {
    // SAFETY: a plain struct of numbers, for which all zeroes is a value.
    let mut id: FILE_ID_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open for the call, and `id` is sized for the class asked.
    let ok = unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), FileIdInfo, (&mut id as *mut FILE_ID_INFO).cast(), size_of::<FILE_ID_INFO>() as u32) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((id.VolumeSerialNumber, id.FileId.Identifier))
}

/// Windows has no signal mask to inherit.
pub fn command(program: &OsStr) -> Command {
    Command::new(program)
}

pub fn with_signals_unblocked<T>(start: impl FnOnce() -> T) -> T {
    start()
}

/// Its own process group, and no console window flashing up when the app starts it.
pub fn own_group(command: &mut Command) -> &mut Command {
    command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
}

/// Breaks away from the terminal's Job Object so a Stop cleanup request survives the host's kill;
/// falls back to [`own_group`] if an outer job forbids breakaway.
pub fn spawn_detached(command: &mut Command) -> io::Result<Child> {
    const ERROR_ACCESS_DENIED: i32 = 5;
    command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
    match command.spawn() {
        Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED) => own_group(command).spawn(),
        result => result,
    }
}

/// A program in System32 by its full path (`%SystemRoot%\\System32\\name`): a bare name would
/// be looked up in this program's own folder and the working folder first, where anyone
/// could have put one.
pub fn system_program(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").filter(|root| !root.is_empty()).unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root).join("System32").join(name)
}

/// The process that started `pid`, from a snapshot of the process list. Windows keeps a
/// parent's id after the parent ends, and ids are reused, so a "parent" that started after `pid`
/// is another process with that id: None then.
pub fn parent_of(pid: u32) -> Option<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    // SAFETY: the snapshot handle opened here is closed here; `entry` is ours, with its size set
    // as the calls require.
    let parent = unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            if entry.th32ProcessID == pid {
                found = Some(entry.th32ParentProcessID);
                break;
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        found
    }?;
    let born = |pid: u32| process_born(pid).and_then(|time| time.parse::<u64>().ok());
    match (born(parent), born(pid)) {
        (Some(then), Some(now)) if then <= now => Some(parent),
        _ => None,
    }
}

pub fn session_of(_pid: u32) -> Option<u32> {
    None
}

/// Not read on Windows: [`super::under_a_session_host`] can't tell there.
pub fn exe_of(_pid: u32) -> Option<PathBuf> {
    None
}

/// Not read on Windows, as [`exe_of`].
pub fn exe_identity(_pid: u32) -> Option<(u64, u64)> {
    None
}

/// Not read on Windows, as [`exe_of`].
pub fn uid_of(_pid: u32) -> Option<u32> {
    None
}

/// Not told on Windows, as [`exe_of`].
pub fn is_sandboxed(_pid: u32) -> bool {
    false
}

pub fn args_of(_pid: u32) -> Option<Vec<String>> {
    None
}

/// Not read on Windows, as [`args_of`].
pub fn name_of(_pid: u32) -> Option<String> {
    None
}

pub fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: a handle opened here is closed here; a pid that names nothing gives null.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code) != 0;
        CloseHandle(handle);
        ok && code == STILL_ACTIVE as u32
    }
}

/// The process's creation time.
pub fn process_born(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut born, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: a handle opened here is closed here; the four times are ours and outlive the call.
    let ok = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let ok = GetProcessTimes(handle, &mut born, &mut exit, &mut kernel, &mut user) != 0;
        CloseHandle(handle);
        ok
    };
    ok.then(|| (u64::from(born.dwHighDateTime) << 32 | u64::from(born.dwLowDateTime)).to_string())
}

pub fn kill_group(pid: u32) {
    let _ = command(system_program("taskkill.exe").as_os_str())
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

pub fn link_or_copy(target: &Path, link: &Path) -> io::Result<()> {
    // Symlinks need Developer Mode or admin rights: a copy does instead.
    make_link(target, link).or_else(|_| crate::fs::copy_fresh(target, link))
}

pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
    make_link(target, link).map_err(|error| match error.raw_os_error() {
        Some(ERROR_PRIVILEGE_NOT_HELD) => io::Error::other("Can't copy a link on Windows without Developer Mode"),
        _ => error,
    })
}

/// A file or folder link, by what `target` is (a relative target is read from `link`'s folder).
fn make_link(target: &Path, link: &Path) -> io::Result<()> {
    let resolved = link.parent().map_or_else(|| target.to_path_buf(), |dir| dir.join(target));
    if resolved.is_dir() {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}

pub fn set_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

pub fn runnable(_meta: &std::fs::Metadata) -> bool {
    true
}

pub fn executable_names(command: &str) -> Vec<String> {
    if Path::new(command).extension().is_some() {
        return vec![command.to_string()];
    }
    let pathext = std::env::var("PATHEXT").ok().filter(|value| !value.is_empty());
    pathext
        .as_deref()
        .unwrap_or(".COM;.EXE;.BAT;.CMD")
        .split(';')
        .filter(|ext| !ext.is_empty())
        .map(|ext| format!("{command}{}", ext.to_ascii_lowercase()))
        .collect()
}

#[cfg(not(test))]
pub fn secret(_service: &str, _account: &str) -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(not(test))]
pub fn set_secret(_service: &str, _account: &str, _secret: &str) -> Result<(), String> {
    Err("Saved passwords need the macOS Keychain for now.".into())
}

#[cfg(not(test))]
pub fn delete_secret(_service: &str, _account: &str) -> Result<(), String> {
    Ok(())
}
