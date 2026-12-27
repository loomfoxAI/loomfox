//! The phone helper from the app (`loomfox_bridge::helper`): installing it, turning it on and off,
//! repairing and removing it, and how it stands, for Settings › Computers & phones and setup's
//! phone step.
//!
//! - **One listener.** While the helper is installed and on, the app never listens itself:
//!   Show code, Sign out and Remove all phones go to the helper ([`helper_client`]). With no
//!   helper on, the app listens as before.
//! - **Off the UI thread.** Every read (the record, the socket, Tailscale's answer through the
//!   helper, the network's addresses) and every change runs on the background executor. The
//!   state shown is the last one read: once at launch, then every few seconds while Computers &
//!   phones or the phone step is open.
//! - **An updated app.** A helper of another build is started again once per launch; one whose
//!   service names another program is installed again so it runs this one. Turning it on and
//!   the restart read back the program the service starts (`helper::starts_as_installed`), so
//!   only this app's checked program is ever started.
//! - **Screenshot builds** never touch the system's services or Tailscale: a made-up helper
//!   (`LOOMFOX_SCREENSHOT_HELPER`) stands in.

use std::cell::Cell;
use std::ffi::OsString;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{AnyElement, Context, FontWeight, IntoElement, ParentElement, Styled, div, px};
use loomfox_bridge::helper::control::{self, Status};
use loomfox_bridge::helper::unit::{self, Os, Runner, Unit};
use loomfox_bridge::helper::{self, Paths, Record};
use loomfox_bridge::tailscale::{self, Tailnet};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::settings_page::SettingsSection;
use crate::tokens::brand;
use crate::tokens::icons::{CIRCLE_ALERT, CIRCLE_CHECK, CIRCLE_DASHED, MONITOR, MOON, NETWORK, WIFI, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::{Modal, ModalTransition};
use crate::ui::switch::Switch;

/// How long an install, a repair or turning it on waits for the helper to answer.
const READY: Duration = Duration::from_secs(15);
/// How often the helper is asked how it stands while its page or step is open.
const WATCH_EVERY: Duration = Duration::from_secs(3);
/// After the helper is turned off or removed it can hold the listener's lock a few seconds
/// more (it asks Tailscale one last time); the app's own listener waits this long for it.
pub(in crate::shell) const TAKE_OVER: Duration = Duration::from_secs(15);

/// How the helper stands, as last read.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) enum Helper {
    /// Not installed: the app listens itself.
    NotInstalled,
    /// Installed and turned off: the app listens itself.
    Off,
    /// Installed, on, and it answers.
    Running(Box<Status>),
    /// Installed and on, but it doesn't answer (why).
    NotRunning(String),
}

/// One read of the helper and of how a phone reaches this computer.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct Probe {
    pub helper: Helper,
    pub record: Option<Record>,
    /// The program its service starts, read back from the service's file; None when it isn't
    /// installed or the file can't be read.
    pub service: Option<PathBuf>,
    /// This computer's home network addresses (not its tailnet ones).
    pub addresses: Vec<IpAddr>,
    /// Linux: whether the helper keeps running while you're signed out.
    pub lingers: Option<bool>,
}

impl Probe {
    pub fn running(&self) -> Option<&Status> {
        match &self.helper {
            Helper::Running(status) => Some(status),
            _ => None,
        }
    }

    pub fn installed(&self) -> bool {
        self.helper != Helper::NotInstalled
    }
}

/// A change to the helper running off the UI thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Busy {
    Installing,
    TurningOn,
    TurningOff,
    Uninstalling,
    /// Starting it again (or installing it again) after the app was updated.
    Updating(Update),
}

/// What setup's phone step picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum PhoneChoice {
    Cloud,
    ThisComputer,
    NotNow,
}

impl PhoneChoice {
    pub const ALL: [PhoneChoice; 3] = [PhoneChoice::Cloud, PhoneChoice::ThisComputer, PhoneChoice::NotNow];

    pub fn key(self) -> &'static str {
        match self {
            PhoneChoice::Cloud => "cloud",
            PhoneChoice::ThisComputer => "this_computer",
            PhoneChoice::NotNow => "not_now",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|choice| choice.key() == key)
    }
}

/// Settings › Computers & phones' helper state, and the phone step's.
#[derive(Default)]
pub(in crate::shell) struct HelperUi {
    pub probe: Option<Probe>,
    pub busy: Option<Busy>,
    /// Why the last change failed.
    pub error: Option<String>,
    probing: Cell<bool>,
    watching: Cell<bool>,
    /// Counts changes: a read started before one is dropped when it lands.
    changes: Cell<u64>,
    /// The build check runs once per launch.
    checked_build: bool,
    pub confirm_uninstall: bool,
}

impl HelperUi {
    /// How many helper changes began or ended so far.
    pub fn changes(&self) -> u64 {
        self.changes.get()
    }

    /// Whether the helper has (or is taking) the phones: the app's own listener must not start.
    pub fn taking_over(&self) -> bool {
        matches!(self.busy, Some(Busy::Installing | Busy::TurningOn | Busy::Updating(_))) || self.probe.as_ref().is_some_and(|probe| probe.running().is_some())
    }
}

/// How the helper stands after a change, when the change alone says so: off, or not installed.
/// None: read it again to know (it runs, or turning it off failed).
pub(in crate::shell) fn after_change(busy: Busy, ok: bool) -> Option<Helper> {
    match (busy, ok) {
        (Busy::TurningOff, true) | (Busy::TurningOn, false) | (Busy::Updating(Update::Restart), false) => Some(Helper::Off),
        (Busy::Uninstalling, true) | (Busy::Installing, false) | (Busy::Updating(Update::Reinstall), false) => Some(Helper::NotInstalled),
        _ => None,
    }
}

/// What to do about a running helper after the app changed: nothing, start it again (another
/// build of the same program), or install it again (its service starts another program).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Update {
    None,
    Restart,
    Reinstall,
}

/// `service` is the program the service's file names (None: it can't be read), `exe` this app's.
pub(in crate::shell) fn update_for(status: &Status, record: Option<&Record>, service: Option<&Path>, exe: &Path, build: &str) -> Update {
    if record.is_some() && !helper::starts_as_installed(service.ok_or(""), record, exe) {
        return Update::Reinstall;
    }
    if status.build != build { Update::Restart } else { Update::None }
}

/// One step of the program's path, as [`check_location`] needs it (Unix: `lstat`). Windows
/// never makes one outside tests.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) struct Stat {
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub dir: bool,
}

/// Why the helper won't be installed from where the app is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Unstable {
    /// macOS: the disk image it came on, or a copy macOS moved aside to open (App Translocation).
    DiskImage,
    /// A temporary folder, which anyone may write to or the system may empty.
    Temporary,
    /// This folder (or the program) can be changed by someone other than you or the system.
    OthersCanChange(PathBuf),
    /// This step couldn't be looked at, so it counts as unsafe.
    Unchecked(PathBuf),
    /// Windows: not in a folder programs are installed in (`%ProgramFiles%`,
    /// `%ProgramFiles(x86)%`, `%LOCALAPPDATA%\Programs`).
    NotProgramFolder,
}

/// The temporary folders every Unix system has, as named (their real paths come from the caller).
const UNIX_TEMP: [&str; 5] = ["/tmp", "/var/tmp", "/private/tmp", "/private/var/tmp", "/dev/shm"];
/// macOS's `admin` group: its members can become root already, so a folder it may change (such
/// as /Applications, root:admin 0775) is as safe as one only the system may change.
const MAC_ADMIN_GID: u32 = 80;
const GROUP_WRITE: u32 = 0o020;
const OTHER_WRITE: u32 = 0o002;
const STICKY: u32 = 0o1000;

/// The helper's service starts this program at every sign-in, so it must be one nobody else can
/// swap. `exe` is its real path (no links), `temp` the real paths of the temporary folders, `me`
/// your user id, `stat` looks at one step of the path, and `var` an environment variable (Windows'
/// program folders, [`windows_program_folders`]). Always strict; tests and debug runs skip it only
/// at the app's call site ([`stable_location`]).
///
/// - Unix: never from a temporary folder; on macOS never from a disk image or App Translocation.
///   Every step, the program included, must be yours or root's, and nobody else may write to it.
///   A world-writable folder with the sticky bit owned by root (`/Users/Shared`) is let through,
///   since nobody can replace what you put in it; temporary folders are refused above all the
///   same. On macOS a folder the `admin` group may write to is let through too.
/// - Windows: only from inside a folder programs are installed in ([`in_program_folder`]); every
///   other place is refused. Access lists aren't read: those folders' own keep others out.
pub(in crate::shell) fn check_location(os: Os, exe: &Path, temp: &[PathBuf], me: u32, stat: &dyn Fn(&Path) -> Option<Stat>, var: &dyn Fn(&str) -> Option<OsString>) -> Result<(), Unstable> {
    if os == Os::Windows {
        return if in_program_folder(&exe.to_string_lossy(), &windows_program_folders(var)) { Ok(()) } else { Err(Unstable::NotProgramFolder) };
    }
    if os == Os::Mac && (exe.starts_with("/Volumes") || exe.components().any(|part| part.as_os_str() == "AppTranslocation")) {
        return Err(Unstable::DiskImage);
    }
    let fixed = UNIX_TEMP.iter().map(PathBuf::from);
    if temp.iter().cloned().chain(fixed).any(|dir| !dir.as_os_str().is_empty() && exe.starts_with(&dir)) {
        return Err(Unstable::Temporary);
    }
    for step in exe.ancestors().filter(|step| !step.as_os_str().is_empty()) {
        let Some(at) = stat(step) else { return Err(Unstable::Unchecked(step.to_path_buf())) };
        let others = || Err(Unstable::OthersCanChange(step.to_path_buf()));
        if at.uid != me && at.uid != 0 {
            return others();
        }
        if at.mode & OTHER_WRITE != 0 && !(at.dir && at.mode & STICKY != 0 && at.uid == 0) {
            return others();
        }
        if at.mode & GROUP_WRITE != 0 && at.mode & OTHER_WRITE == 0 && !(os == Os::Mac && at.gid == MAC_ADMIN_GID) {
            return others();
        }
    }
    Ok(())
}

/// The real paths of this computer's temporary folders (Unix): the fixed ones and the system's
/// (`std::env::temp_dir`).
fn temp_dirs() -> Vec<PathBuf> {
    use loomfox_core::platform::RealPath;
    let mut dirs: Vec<PathBuf> = UNIX_TEMP.iter().map(PathBuf::from).collect();
    dirs.push(std::env::temp_dir());
    let real: Vec<PathBuf> = dirs.iter().filter_map(|dir| dir.real_path().ok()).collect();
    dirs.extend(real);
    dirs
}

/// The folders Windows installs programs in, as `var` names them: `%ProgramFiles%`,
/// `%ProgramFiles(x86)%` and `%LOCALAPPDATA%\Programs`. One whose variable is missing or empty is
/// left out.
pub(in crate::shell) fn windows_program_folders(var: &dyn Fn(&str) -> Option<OsString>) -> Vec<String> {
    let var = |name: &str| var(name).map(|value| value.to_string_lossy().into_owned()).filter(|value| !value.is_empty());
    let mut folders: Vec<String> = ["ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(|name| var(name)).collect();
    folders.extend(var("LOCALAPPDATA").map(|local| format!("{}\\Programs", local.trim_end_matches(['\\', '/']))));
    folders
}

/// A Windows path's steps, lower-cased, after any `\\?\` prefix: None unless it starts with a
/// drive and has none of `.`, `..`, a stream (`:`), or a trailing dot or space, which a real path
/// never has. A network path (UNC) is None too.
fn windows_steps(path: &str) -> Option<Vec<String>> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let mut steps = path.split(['\\', '/']);
    let drive = steps.next()?;
    if !(drive.len() == 2 && drive.as_bytes()[0].is_ascii_alphabetic() && drive.as_bytes()[1] == b':') {
        return None;
    }
    let mut out = vec![drive.to_lowercase()];
    for step in steps.filter(|step| !step.is_empty()) {
        if step == "." || step == ".." || step.contains(':') || step.ends_with(['.', ' ']) {
            return None;
        }
        out.push(step.to_lowercase());
    }
    Some(out)
}

/// Whether the Windows path `exe` is inside one of `folders` ([`windows_program_folders`]),
/// compared step by step, ignoring case. A folder that is a bare drive or isn't a real path counts
/// for nothing.
pub(in crate::shell) fn in_program_folder(exe: &str, folders: &[String]) -> bool {
    let Some(exe) = windows_steps(exe) else { return false };
    folders.iter().filter_map(|folder| windows_steps(folder)).any(|folder| folder.len() >= 2 && exe.len() > folder.len() && exe.starts_with(&folder))
}

/// [`windows_program_folders`]' variables, each folder by its real path where it has one (8.3
/// names and links resolved, as the program's own path is).
fn real_program_var(name: &str) -> Option<OsString> {
    use loomfox_core::platform::RealPath;
    let value = std::env::var_os(name)?;
    Some(PathBuf::from(&value).real_path().map(PathBuf::into_os_string).unwrap_or(value))
}

#[cfg(unix)]
fn real_stat(path: &Path) -> Option<Stat> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some(Stat { mode: meta.mode(), uid: meta.uid(), gid: meta.gid(), dir: meta.is_dir() })
}

/// Never asked: Windows checks the program folders instead.
#[cfg(not(unix))]
fn real_stat(_: &Path) -> Option<Stat> {
    None
}

/// Tests and debug builds run from scratch folders (often under /private/tmp), so there
/// `LOOMFOX_HELPER_ANY_PLACE=1` skips the check. A release build never reads it.
fn any_place() -> bool {
    cfg!(any(test, debug_assertions)) && std::env::var_os("LOOMFOX_HELPER_ANY_PLACE").is_some_and(|on| on == "1")
}

/// What the person is told when the app's place won't do.
fn unstable_reason(os: Os) -> String {
    if os == Os::Mac { t!("helper.move_first").into_owned() } else { t!("helper.unsafe_place").into_owned() }
}

/// The helper is installed only from a place the app stays and nobody else can change
/// ([`check_location`]): for Install helper, Repair, turning it on, and the reinstall after an
/// update. A path that can't be resolved fails too.
pub(in crate::shell) fn stable_location(os: Os, exe: &Path) -> Result<(), String> {
    use loomfox_core::platform::RealPath;
    if any_place() {
        return Ok(());
    }
    let exe = exe.real_path().map_err(|_| unstable_reason(os))?;
    let (me, _) = unit::this_user();
    check_location(os, &exe, &temp_dirs(), me, &real_stat, &real_program_var).map_err(|_| unstable_reason(os))
}

/// [`stable_location`] for this app's own program. Runs off the UI thread.
fn this_location() -> Result<(), String> {
    if cfg!(feature = "screenshot") {
        return Ok(());
    }
    stable_location(Os::THIS, &this_exe()?)
}

/// Where the service starts the helper, and with what.
pub(in crate::shell) struct Place<'a> {
    pub os: Os,
    pub exe: &'a Path,
    pub root: &'a Path,
    pub paths: &'a Paths,
    pub home: &'a Path,
    pub host_dir: Option<&'a Path>,
    /// A debug build also names its state folder and home (a release helper refuses them).
    pub debug: bool,
}

/// The helper's service: the app's own program, started as `phone-helper` with the folders it
/// must use, since the service doesn't have the app's environment.
pub(in crate::shell) fn unit_for(place: &Place) -> Unit {
    let path = |path: &Path| path.to_string_lossy().into_owned();
    let mut args = vec!["--root".to_string(), path(place.root)];
    if let Some(dir) = place.host_dir {
        args.extend(["--host-dir".to_string(), path(dir)]);
    }
    if place.debug {
        args.extend(["--state-dir".to_string(), path(&place.paths.state), "--home".to_string(), path(place.home)]);
    }
    let (uid, user) = unit::this_user();
    Unit {
        os: place.os,
        home: place.home.to_path_buf(),
        state: place.paths.state.clone(),
        program: place.exe.to_path_buf(),
        args,
        label: unit::label(&place.paths.state),
        uid,
        user,
        config_home: std::env::var_os("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty()).map(PathBuf::from),
    }
}

/// This app's executable, as the service should start it.
fn this_exe() -> Result<PathBuf, String> {
    use loomfox_core::platform::RealPath;
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    Ok(exe.real_path().unwrap_or(exe))
}

/// The service for this app and this computer. One that installs (or repairs) the service
/// needs the app in a place it stays ([`stable_location`]); one that stops or removes it doesn't.
fn this_unit(root: Option<&Path>, paths: &Paths, installs: bool) -> Result<Unit, String> {
    let root = root.ok_or_else(|| t!("helper.no_root").into_owned())?;
    let home = loomfox_core::platform::home().map(PathBuf::from).ok_or_else(|| t!("helper.no_home").into_owned())?;
    let exe = this_exe()?;
    if installs {
        stable_location(Os::THIS, &exe)?;
    }
    let host_dir = loomfox_host::dir();
    Ok(unit_for(&Place { os: Os::THIS, exe: &exe, root, paths, home: &home, host_dir: host_dir.as_deref(), debug: cfg!(debug_assertions) }))
}

/// The system's service commands. Never in tests or screenshot builds.
fn runner() -> Result<Box<dyn Runner>, String> {
    if cfg!(test) || cfg!(feature = "screenshot") {
        return Err("This build never touches the system's services.".into());
    }
    Ok(Box::new(unit::SystemRunner::new()?))
}

fn paths() -> Result<Paths, String> {
    Paths::system().ok_or_else(|| t!("phones.no_state").into_owned())
}

/// The helper, when it is installed and on: phone actions go to it, not to a listener of the
/// app's. Never in screenshot builds, whose phones are in memory.
pub(in crate::shell) fn helper_client() -> Option<control::Client> {
    if cfg!(feature = "screenshot") || cfg!(test) {
        return None;
    }
    Paths::system().filter(helper::in_use).map(|paths| paths.client())
}

/// Reads how the helper stands. Runs off the UI thread.
fn probe_now() -> Probe {
    if cfg!(feature = "screenshot") {
        return fake::probe();
    }
    let addresses = home_addresses(loomfox_bridge::listen::addresses());
    let Ok(paths) = paths() else {
        return Probe { helper: Helper::NotInstalled, record: None, service: None, addresses, lingers: None };
    };
    let record = helper::record(&paths);
    let helper = match &record {
        None => Helper::NotInstalled,
        Some(record) if !record.on => Helper::Off,
        Some(_) => match paths.client().status() {
            Ok(status) => Helper::Running(Box::new(status)),
            Err(error) => Helper::NotRunning(error),
        },
    };
    // Naming the service needs no checked place; only its file is read.
    let unit = record.as_ref().and_then(|_| this_unit(Some(Path::new("/")), &paths, false).ok());
    let service = unit.as_ref().and_then(|unit| unit.installed_program().ok());
    let lingers = if Os::THIS == Os::Linux { unit.and_then(|unit| runner().ok().and_then(|runner| unit.lingers(&*runner))) } else { None };
    Probe { helper, record, service, addresses, lingers }
}

/// The addresses a phone on the same network reaches: not the tailnet's.
pub(in crate::shell) fn home_addresses(addresses: Vec<IpAddr>) -> Vec<IpAddr> {
    addresses.into_iter().filter(|ip| !tailscale::in_tailnet(*ip) && !ip.is_loopback()).collect()
}

/// Installs (or repairs) the helper and waits for it to answer. Runs off the UI thread.
fn install_now(root: Option<PathBuf>) -> Result<Status, String> {
    if cfg!(feature = "screenshot") {
        return fake::install();
    }
    let paths = paths()?;
    let unit = this_unit(root.as_deref(), &paths, true)?;
    helper::install(&unit, &*runner()?, &paths, READY)
}

fn set_on_now(root: Option<PathBuf>, on: bool) -> Result<(), String> {
    if cfg!(feature = "screenshot") {
        return fake::set_on(on);
    }
    let paths = paths()?;
    // Turning it on starts the program the service names, so it must be this app's, in a place
    // that stays: one that names another (in the file or the record) is installed again from it.
    let unit = this_unit(root.as_deref(), &paths, on)?;
    helper::set_on(&unit, &*runner()?, &paths, on, READY).map(drop)
}

/// Stops a helper that didn't answer Remove all phones (or failed it): its record says off and
/// its service is stopped, every step required ([`forget::stop`]). Runs off the UI thread.
pub(in crate::shell) fn stop_helper_now(root: Option<PathBuf>) -> Result<(), String> {
    if cfg!(feature = "screenshot") {
        return fake::set_on(false);
    }
    let paths = paths()?;
    // Stopping uses only the service's name, never the program's place.
    let unit = this_unit(Some(root.as_deref().unwrap_or(Path::new("/"))), &paths, false)?;
    helper::forget::stop(&unit, &*runner()?, &paths)
}

fn uninstall_now(root: Option<PathBuf>) -> Result<(), String> {
    if cfg!(feature = "screenshot") {
        return fake::uninstall();
    }
    let paths = paths()?;
    // Removing uses only the service's name and file.
    let unit = this_unit(Some(root.as_deref().unwrap_or(Path::new("/"))), &paths, false)?;
    helper::uninstall(&unit, &*runner()?, &paths)
}

/// Brings the helper up to this app: starts it again, or installs it again.
fn update_now(root: Option<PathBuf>, update: Update) -> Result<Status, String> {
    let paths = paths()?;
    // A restart may install it again too (its service names another program), so both check
    // this app's place.
    let unit = this_unit(root.as_deref(), &paths, update != Update::None)?;
    let runner = runner()?;
    match update {
        Update::None => paths.client().status(),
        Update::Restart => helper::restart(&unit, &*runner, &paths, READY),
        Update::Reinstall => helper::install(&unit, &*runner, &paths, READY),
    }
}

impl Shell {
    /// Whether the helper's page or setup's phone step is on screen.
    fn helper_shown(&self) -> bool {
        (self.agent_settings.open && self.settings_section() == SettingsSection::Devices)
            || (self.onboarding.open && self.setup_kind() == crate::shell::pages::onboarding::PHONE)
    }

    /// Reads how the helper stands off the UI thread (once at a time), then redraws. At launch,
    /// and while the helper is shown ([`Self::watch_helper`]).
    pub(crate) fn refresh_helper(&self, cx: &mut Context<Self>) {
        if self.phones.helper.probing.replace(true) {
            return;
        }
        let changes = self.phones.helper.changes.get();
        cx.spawn(async move |this, cx| {
            let probe = cx.background_executor().spawn(async move { probe_now() }).await;
            let _ = this.update(cx, |this, cx| {
                this.phones.helper.probing.set(false);
                // A change since the read began: the read may be from before it.
                if this.phones.helper.changes.get() != changes || this.phones.helper.busy.is_some() {
                    return;
                }
                // The same as the last read, and nothing set going: nothing to redraw.
                let changed = this.phones.helper.probe.as_ref() != Some(&probe);
                this.phones.helper.probe = Some(probe);
                this.update_helper_once(cx);
                if changed || this.phones.helper.busy.is_some() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reads the helper every few seconds while it is shown; stops when it isn't.
    pub(in crate::shell) fn watch_helper(&self, cx: &mut Context<Self>) {
        if self.phones.helper.watching.replace(true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                let shown = this.update(cx, |this, cx| {
                    let shown = this.helper_shown();
                    if shown {
                        this.refresh_helper(cx);
                    } else {
                        this.phones.helper.watching.set(false);
                    }
                    shown
                });
                if !matches!(shown, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(WATCH_EVERY).await;
            }
        })
        .detach();
    }

    /// Once per launch: a helper of another build (the app was updated) is started again, and
    /// one whose service starts another program is installed again. A restart that fails
    /// leaves it off (the switch turns it on again); a reinstall that fails leaves it removed
    /// (Install helper sets it up again). Either way the app takes the phones back and says why.
    fn update_helper_once(&mut self, cx: &mut Context<Self>) {
        if self.phones.helper.checked_build || cfg!(feature = "screenshot") {
            return;
        }
        let Some(probe) = &self.phones.helper.probe else { return };
        let Some(status) = probe.running() else { return };
        self.phones.helper.checked_build = true;
        let Ok(exe) = this_exe() else { return };
        let update = update_for(status, probe.record.as_ref(), probe.service.as_deref(), &exe, loomfox_host::BUILD);
        if update == Update::None {
            return;
        }
        let root = self.root.clone();
        self.begin_helper_change(Busy::Updating(update));
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    // A reinstall points the service at this program and a restart starts it again:
                    // both refused before anything changes when it is in a place others can
                    // change. The helper keeps running as it is.
                    this_location()?;
                    Ok::<_, String>(update_now(root, update).map(drop))
                })
                .await;
            let _ = this.update(cx, |this, cx| match done {
                Ok(done) => this.end_helper_change(done, cx),
                Err(why) => this.refuse_helper_change(t!("helper.update_refused", error = why).into_owned(), None, cx),
            });
        })
        .detach();
    }

    /// A change refused before it touched anything (the app is in a place others can change):
    /// the helper stands as it did, the app keeps its listener, and the reason is shown.
    fn refuse_helper_change(&mut self, why: String, listener: Option<std::sync::Arc<loomfox_bridge::listen::Listener>>, cx: &mut Context<Self>) {
        self.phones.helper.busy = None;
        self.phones.helper.changes.set(self.phones.helper.changes.get() + 1);
        self.phones.helper.error = Some(why);
        if let Some(listener) = listener {
            // Its code went off screen with the change.
            listener.cancel_code();
            if self.phones.listener.is_none() {
                self.phones.listener = Some(listener);
            } else {
                cx.background_executor().spawn(async move { drop(listener) }).detach();
            }
        }
        self.refresh_helper(cx);
        self.phones_changed();
        cx.notify();
    }

    /// After Remove all phones stopped a helper that didn't answer: it stands off now, so the
    /// app takes the phones back.
    pub(in crate::shell) fn helper_turned_off(&mut self, cx: &mut Context<Self>) {
        self.phones.helper.changes.set(self.phones.helper.changes.get() + 1);
        if let Some(probe) = self.phones.helper.probe.as_mut() {
            probe.helper = Helper::Off;
            probe.record.iter_mut().for_each(|record| record.on = false);
        }
        self.refresh_helper(cx);
    }

    fn begin_helper_change(&mut self, busy: Busy) {
        self.phones.helper.busy = Some(busy);
        self.phones.helper.error = None;
        self.phones.helper.changes.set(self.phones.helper.changes.get() + 1);
    }

    /// After a change: reads the helper again, and the app listens itself again if the helper
    /// doesn't (a failed install, off, removed) and a phone is paired.
    fn end_helper_change(&mut self, done: Result<(), String>, cx: &mut Context<Self>) {
        let busy = self.phones.helper.busy.take();
        self.phones.helper.changes.set(self.phones.helper.changes.get() + 1);
        let ok = done.is_ok();
        if let Err(error) = done {
            self.phones.helper.error = Some(match busy {
                Some(Busy::Updating(Update::Restart)) => t!("helper.restart_failed", error = error).into_owned(),
                Some(Busy::Updating(Update::Reinstall)) => t!("helper.reinstall_failed", error = error).into_owned(),
                _ => error,
            });
        }
        // How it stands now, as far as the change says, before the next read: so the app takes
        // the phones back at once from a helper turned off, removed or failed.
        if let (Some(busy), Some(probe)) = (busy, self.phones.helper.probe.as_mut())
            && let Some(helper) = after_change(busy, ok)
        {
            match helper {
                Helper::NotInstalled => probe.record = None,
                _ => probe.record.iter_mut().for_each(|record| record.on = false),
            }
            probe.helper = helper;
        }
        self.refresh_helper(cx);
        if !cfg!(feature = "screenshot") {
            self.start_phone_link_waiting(TAKE_OVER, cx);
        }
        self.phones_changed();
        cx.notify();
    }

    /// Stops the app's own listener (off the UI thread) so the helper can take its lock, then
    /// runs `change` there. Used to install (or repair) the helper and to turn it on.
    fn hand_to_helper(&mut self, busy: Busy, change: impl FnOnce() -> Result<(), String> + Send + 'static, cx: &mut Context<Self>) {
        if self.phones.helper.busy.is_some() || self.phones.busy {
            return;
        }
        self.begin_helper_change(busy);
        // A code the app shows goes with its listener.
        self.phones.code = None;
        let listener = self.phones.listener.take();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    // Both start the program the service names: refused before anything changes
                    // when it is in a place others can change, and the app keeps listening.
                    if let Err(why) = this_location() {
                        return Err((why, listener));
                    }
                    drop(listener);
                    Ok(change())
                })
                .await;
            let _ = this.update(cx, |this, cx| match done {
                Ok(done) => this.end_helper_change(done, cx),
                Err((why, listener)) => this.refuse_helper_change(why, listener, cx),
            });
        })
        .detach();
        cx.notify();
    }

    /// Install helper, Repair and Try again: installs the helper and waits for it to answer.
    pub(in crate::shell) fn install_helper(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.hand_to_helper(Busy::Installing, move || install_now(root).map(drop), cx);
    }

    /// The on/off switch. Off stops the service; the app listens itself again.
    fn set_helper_on(&mut self, on: bool, cx: &mut Context<Self>) {
        let root = self.root.clone();
        if on {
            self.hand_to_helper(Busy::TurningOn, move || set_on_now(root, true), cx);
            return;
        }
        if self.phones.helper.busy.is_some() {
            return;
        }
        self.begin_helper_change(Busy::TurningOff);
        // The helper's code (if any) goes with it.
        self.phones.code = None;
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { set_on_now(root, false) }).await;
            let _ = this.update(cx, |this, cx| this.end_helper_change(done, cx));
        })
        .detach();
        cx.notify();
    }

    fn uninstall_helper(&mut self, cx: &mut Context<Self>) {
        self.phones.helper.confirm_uninstall = false;
        if self.phones.helper.busy.is_some() {
            return;
        }
        let root = self.root.clone();
        self.begin_helper_change(Busy::Uninstalling);
        self.phones.code = None;
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { uninstall_now(root) }).await;
            let _ = this.update(cx, |this, cx| this.end_helper_change(done, cx));
        })
        .detach();
        cx.notify();
    }

    pub(in crate::shell) fn open_tailscale_download(&mut self, cx: &mut Context<Self>) {
        // Checks never open the browser.
        if !cfg!(feature = "screenshot") {
            cx.open_url(tailscale::DOWNLOAD);
        }
    }

    /// Settings › Computers & phones: the helper's card, above the phones.
    pub(in crate::shell) fn helper_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        self.watch_helper(cx);
        let ui = &self.phones.helper;
        let probe = ui.probe.as_ref();
        let (line, on): (String, Option<bool>) = match (ui.busy, probe.map(|probe| &probe.helper)) {
            (Some(Busy::Installing), _) => (t!("helper.installing").into_owned(), None),
            (Some(Busy::TurningOn), _) => (t!("helper.turning_on").into_owned(), Some(true)),
            (Some(Busy::TurningOff), _) => (t!("helper.turning_off").into_owned(), Some(false)),
            (Some(Busy::Uninstalling), _) => (t!("helper.uninstalling").into_owned(), None),
            (Some(Busy::Updating(_)), _) => (t!("helper.updating").into_owned(), Some(true)),
            (None, None) => (t!("helper.checking").into_owned(), None),
            (None, Some(Helper::NotInstalled)) => (t!("helper.not_installed").into_owned(), None),
            (None, Some(Helper::Off)) => (t!("helper.off").into_owned(), Some(false)),
            (None, Some(Helper::Running(_))) => (t!("helper.running").into_owned(), Some(true)),
            (None, Some(Helper::NotRunning(_))) => (t!("helper.not_running").into_owned(), Some(true)),
        };
        let busy = ui.busy.is_some();
        let installed = probe.is_some_and(Probe::installed);
        let control: AnyElement = match probe.map(|probe| &probe.helper) {
            _ if matches!(ui.busy, Some(Busy::Installing | Busy::Uninstalling)) => Button::new("helper-wait", t!("helper.wait").to_string()).variant(ButtonVariant::Outline).disabled(true).into_any_element(),
            Some(Helper::NotInstalled) => probed(
                "helper-install",
                Button::new("helper-install", t!("helper.install").to_string()).disabled(busy || self.phones.busy).on_click(cx.listener(|this, _, _, cx| this.install_helper(cx))),
            ),
            Some(Helper::NotRunning(_)) if !busy => probed(
                "helper-repair",
                Button::new("helper-repair", t!("helper.repair").to_string()).disabled(self.phones.busy).on_click(cx.listener(|this, _, _, cx| this.install_helper(cx))),
            ),
            None => div().into_any_element(),
            _ => probed(
                "helper-switch",
                Switch::new("helper-switch", on.unwrap_or(false)).disabled(busy).on_toggle(cx.listener(|this, on: &bool, _, cx| this.set_helper_on(*on, cx))),
            ),
        };
        let title = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(t!("helper.title").to_string()))
            .child(div().text_sm().text_color(theme.muted_foreground).child(line));
        let head = div()
            .flex()
            .items_center()
            .gap(px(28.0))
            .child(
                div()
                    .flex_none()
                    .size(px(56.0))
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(MONITOR).size(px(26.0)).text_color(theme.muted_foreground)),
            )
            .child(title)
            .child(control);
        // A helper that doesn't answer says so in its line, with Repair; the socket's own error
        // adds nothing a person can act on.
        let error = ui.error.clone().map(|error| div().text_sm().text_color(theme.destructive).child(error));
        let reach = probe.filter(|_| !busy).and_then(|probe| probe.running().map(|status| (probe, status))).map(|(probe, status)| self.reach_lines(probe, status, theme, cx));
        let lingers = probe.filter(|probe| probe.installed() && probe.lingers == Some(false)).map(|_| line_with(MOON, t!("helper.no_linger").into_owned(), theme));
        let awake = probe.and_then(Probe::running).filter(|status| status.awake).map(|_| line_with(MOON, t!("helper.awake").into_owned(), theme));
        let uninstall = (installed && !matches!(ui.busy, Some(Busy::Installing | Busy::Uninstalling))).then(|| {
            // The ghost button's text lines up with the lines above it.
            div().flex().ml(px(-12.0)).child(probed(
                "helper-uninstall",
                Button::new("helper-uninstall", t!("helper.uninstall").to_string())
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Sm)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.phones.helper.confirm_uninstall = true;
                        cx.notify();
                    })),
            ))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .px(px(24.0))
            .py(px(22.0))
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(head)
            .children(error)
            .children(reach)
            .children(lingers)
            .children(awake)
            .children(uninstall)
            .children(ui.confirm_uninstall.then(|| self.uninstall_dialog(theme, cx)))
            .into_any_element()
    }

    /// How a phone reaches this computer: its home network addresses, and Tailscale.
    pub(in crate::shell) fn reach_lines(&self, probe: &Probe, status: &Status, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let wifi = if probe.addresses.is_empty() {
            t!("helper.no_wifi").into_owned()
        } else {
            t!("helper.wifi", addresses = probe.addresses.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")).into_owned()
        };
        let (tailnet, download) = match &status.tailnet {
            None => (t!("helper.tailscale_checking").into_owned(), false),
            Some(Tailnet::Running { name: Some(name), .. }) => (t!("helper.tailscale_on", name = name).into_owned(), false),
            Some(Tailnet::Running { ips, name: None, .. }) => (t!("helper.tailscale_on", name = ips.first().map(ToString::to_string).unwrap_or_default()).into_owned(), false),
            Some(Tailnet::Missing) => (t!("helper.tailscale_missing").into_owned(), true),
            Some(tailnet @ Tailnet::Stopped { .. }) if tailnet.signed_out() => (t!("helper.tailscale_signed_out").into_owned(), true),
            Some(Tailnet::Stopped { .. }) => (t!("helper.tailscale_stopped").into_owned(), true),
            Some(Tailnet::Unknown { .. }) => (t!("helper.tailscale_unknown").into_owned(), false),
        };
        let get = download.then(|| {
            probed(
                "helper-get-tailscale",
                Button::new("helper-get-tailscale", t!("helper.get_tailscale").to_string())
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(|this, _, _, cx| this.open_tailscale_download(cx))),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .pt(px(4.0))
            .child(line_with(WIFI, wifi, theme))
            .child(div().flex().items_center().gap(px(12.0)).child(div().flex_1().min_w_0().child(line_with(NETWORK, tailnet, theme))).children(get))
            .into_any_element()
    }

    /// Uninstall helper's confirm sheet, as Cancel Pro's.
    fn uninstall_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let panel = div()
            .w(px(440.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .p(px(24.0))
            .rounded(px(14.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(t!("helper.uninstall_title").to_string()))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t!("helper.uninstall_line").to_string())),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(probed(
                        "helper-uninstall-keep",
                        Button::new("helper-uninstall-keep", t!("helper.keep").to_string()).variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, _, cx| {
                            this.phones.helper.confirm_uninstall = false;
                            cx.notify();
                        })),
                    ))
                    .child(probed(
                        "helper-uninstall-yes",
                        Button::new("helper-uninstall-yes", t!("helper.uninstall").to_string())
                            .variant(ButtonVariant::Destructive)
                            .on_click(cx.listener(|this, _, _, cx| this.uninstall_helper(cx))),
                    )),
            );
        Modal::new("helper-uninstall-confirm", true)
            .scrim_color(gpui::black().opacity(0.55))
            .transition(ModalTransition::DIALOG_NEW_YORK)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.phones.helper.confirm_uninstall = false;
                    cx.notify();
                }
            }))
            .panel(panel)
            .into_any_element()
    }

    /// Setup's phone step, under its cards: what the choice picked means, and for This computer
    /// the install's progress, then how a phone reaches this computer and a code to pair one.
    pub(in crate::shell) fn phone_choice_detail(&self, choice: Option<PhoneChoice>, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.watch_helper(cx);
        let ui = &self.phones.helper;
        let probe = ui.probe.as_ref();
        let detail = match choice? {
            PhoneChoice::Cloud => line_with(CIRCLE_CHECK, t!("setup.phone_cloud_picked").into_owned(), theme),
            PhoneChoice::NotNow => line_with(CIRCLE_CHECK, t!("setup.phone_later_picked").into_owned(), theme),
            PhoneChoice::ThisComputer => match (ui.busy, probe.and_then(|probe| probe.running().map(|status| (probe, status)))) {
                (Some(Busy::Installing), _) => status_line(CIRCLE_DASHED, t!("setup.phone_installing").into_owned(), brand::fox_orange(), theme),
                (Some(_), _) => status_line(CIRCLE_DASHED, t!("helper.checking").into_owned(), theme.muted_foreground, theme),
                (None, Some((probe, status))) => div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(status_line(CIRCLE_CHECK, t!("setup.phone_running").into_owned(), brand::fox_orange(), theme))
                    .child(self.reach_lines(probe, status, theme, cx))
                    .child(self.pair_card(false, theme, cx))
                    .into_any_element(),
                (None, _) if ui.error.is_some() => div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(status_line(CIRCLE_ALERT, t!("setup.phone_failed").into_owned(), theme.destructive, theme))
                    .children(ui.error.clone().map(|error| div().pl(px(26.0)).text_sm().text_color(theme.muted_foreground).child(error)))
                    .into_any_element(),
                (None, _) => line_with(MONITOR, t!("setup.phone_this_picked").into_owned(), theme),
            },
        };
        Some(detail)
    }
}

/// A line of small text after an icon.
fn line_with(glyph: &'static [u8], text: String, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(10.0))
        .text_sm()
        .child(div().pt(px(2.0)).child(icon(glyph).size(px(15.0)).text_color(theme.muted_foreground)))
        .child(div().flex_1().min_w_0().child(text))
        .into_any_element()
}

/// A line of how something stands: its icon in `color`.
fn status_line(glyph: &'static [u8], text: String, color: gpui::Hsla, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .child(icon(glyph).size(px(16.0)).text_color(color))
        .child(text)
        .into_any_element()
}

/// The made-up helper of screenshot builds (`LOOMFOX_SCREENSHOT_HELPER`): no service, no
/// socket, no Tailscale. `none` (the default) is not installed, `installed` (or
/// `tailscale-running`) runs with Tailscale on, `tailscale-missing` and `tailscale-stopped` run
/// without it, `off` is turned off, `not-running` doesn't answer, `failed` fails its install, and
/// `installing` never finishes one.
mod fake {
    use super::*;
    use std::sync::Mutex;

    fn state() -> &'static Mutex<String> {
        static STATE: std::sync::OnceLock<Mutex<String>> = std::sync::OnceLock::new();
        STATE.get_or_init(|| Mutex::new(std::env::var("LOOMFOX_SCREENSHOT_HELPER").ok().filter(|state| !state.is_empty()).unwrap_or_else(|| "none".into())))
    }

    fn now() -> String {
        state().lock().unwrap_or_else(|poison| poison.into_inner()).clone()
    }

    fn set(to: &str) {
        *state().lock().unwrap_or_else(|poison| poison.into_inner()) = to.into();
    }

    fn status(tailnet: Option<Tailnet>) -> Status {
        Status { build: loomfox_host::BUILD.into(), pid: 4242, tailnet, ..Default::default() }
    }

    pub fn probe() -> Probe {
        let running = |tailnet| Helper::Running(Box::new(status(Some(tailnet))));
        let helper = match now().as_str() {
            "installed" | "tailscale-running" => running(Tailnet::Running { ips: vec![IpAddr::from([100, 101, 102, 103])], name: Some("studio-mac.tail4f2a.ts.net".into()), owner: Some("you@example.com".into()) }),
            "tailscale-missing" => running(Tailnet::Missing),
            "tailscale-stopped" => running(Tailnet::Stopped { backend: "NeedsLogin".into() }),
            "off" => Helper::Off,
            "not-running" => Helper::NotRunning("The phone helper isn't running (No such file or directory (os error 2)).".into()),
            _ => Helper::NotInstalled,
        };
        let record = (helper != Helper::NotInstalled).then(|| Record { on: helper != Helper::Off, program: "/Applications/Loomfox.app/Contents/MacOS/loomfox-app".into(), installed: String::new() });
        let service = record.as_ref().map(|record| PathBuf::from(&record.program));
        Probe { helper, record, service, addresses: vec![IpAddr::from([192, 168, 1, 24])], lingers: None }
    }

    pub fn install() -> Result<Status, String> {
        match now().as_str() {
            "installing" => {
                std::thread::sleep(Duration::from_secs(3600));
                Err("Still installing.".into())
            },
            "failed" => {
                std::thread::sleep(Duration::from_millis(300));
                Err("launchctl bootstrap: Bootstrap failed: 5: Input/output error".into())
            },
            _ => {
                std::thread::sleep(Duration::from_millis(600));
                set("installed");
                Ok(status(None))
            },
        }
    }

    pub fn set_on(on: bool) -> Result<(), String> {
        set(if on { "installed" } else { "off" });
        Ok(())
    }

    pub fn uninstall() -> Result<(), String> {
        set("none");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(build: &str) -> Status {
        Status { build: build.into(), ..Default::default() }
    }

    fn record(program: &str) -> Record {
        Record { on: true, program: program.into(), installed: String::new() }
    }

    const EXE: &str = "/Applications/Loomfox.app/Contents/MacOS/loomfox-app";

    #[test]
    fn an_updated_app_restarts_or_reinstalls_its_helper() {
        let exe = Path::new(EXE);
        let moved = "/Users/ren/Downloads/Loomfox.app/Contents/MacOS/loomfox-app";
        assert_eq!(update_for(&status("b1"), Some(&record(EXE)), Some(exe), exe, "b1"), Update::None);
        // Another build of the same program: started again.
        assert_eq!(update_for(&status("b0"), Some(&record(EXE)), Some(exe), exe, "b1"), Update::Restart);
        // Its record or its service's file names another program (the app moved), or the file
        // can't be read: installed again, even of this build.
        assert_eq!(update_for(&status("b1"), Some(&record(moved)), Some(exe), exe, "b1"), Update::Reinstall);
        assert_eq!(update_for(&status("b1"), Some(&record(EXE)), Some(Path::new(moved)), exe, "b1"), Update::Reinstall);
        assert_eq!(update_for(&status("b0"), Some(&record(EXE)), None, exe, "b1"), Update::Reinstall);
        assert_eq!(update_for(&status("b0"), None, None, exe, "b1"), Update::Restart);
    }

    const ME: u32 = 501;
    const ROOT: u32 = 0;

    /// A made-up file system: each path's mode and owner. Paths not listed can't be looked at.
    fn fs(entries: &[(&str, u32, u32, u32)]) -> impl Fn(&Path) -> Option<Stat> {
        let entries: Vec<(PathBuf, Stat)> = entries.iter().map(|(path, mode, uid, gid)| (PathBuf::from(path), Stat { mode: *mode, uid: *uid, gid: *gid, dir: mode & 0o40000 != 0 })).collect();
        move |path| entries.iter().find(|(at, _)| at == path).map(|(_, stat)| *stat)
    }

    const DIR: u32 = 0o40000;
    const FILE: u32 = 0o100000;

    /// A clean Linux install: /usr/lib/loomfox/loomfox-app, all root's and 0755.
    fn linux_clean() -> Vec<(&'static str, u32, u32, u32)> {
        vec![("/", DIR | 0o755, ROOT, 0), ("/usr", DIR | 0o755, ROOT, 0), ("/usr/lib", DIR | 0o755, ROOT, 0), ("/usr/lib/loomfox", DIR | 0o755, ROOT, 0), ("/usr/lib/loomfox/loomfox-app", FILE | 0o755, ROOT, 0)]
    }

    fn check(os: Os, exe: &str, entries: &[(&str, u32, u32, u32)]) -> Result<(), Unstable> {
        check_location(os, Path::new(exe), &[PathBuf::from("/private/var/folders/x/T")], ME, &fs(entries), &|_| None)
    }

    fn with(mut entries: Vec<(&'static str, u32, u32, u32)>, path: &'static str, mode: u32, uid: u32, gid: u32) -> Vec<(&'static str, u32, u32, u32)> {
        entries.retain(|(at, ..)| *at != path);
        entries.push((path, mode, uid, gid));
        entries
    }

    #[test]
    fn linux_installs_only_from_folders_nobody_else_can_change() {
        const EXE: &str = "/usr/lib/loomfox/loomfox-app";
        assert_eq!(check(Os::Linux, EXE, &linux_clean()), Ok(()));
        // A folder in the path the group (not root's) may write to.
        assert_eq!(check(Os::Linux, EXE, &with(linux_clean(), "/usr/lib/loomfox", DIR | 0o775, ROOT, 100)), Err(Unstable::OthersCanChange("/usr/lib/loomfox".into())));
        // Anyone may write to it.
        assert_eq!(check(Os::Linux, EXE, &with(linux_clean(), "/usr/lib", DIR | 0o757, ROOT, 0)), Err(Unstable::OthersCanChange("/usr/lib".into())));
        // The program itself.
        assert_eq!(check(Os::Linux, EXE, &with(linux_clean(), EXE, FILE | 0o777, ROOT, 0)), Err(Unstable::OthersCanChange(EXE.into())));
        // Even root's own group may not write to it: only macOS's admin group is let through.
        assert_eq!(check(Os::Linux, EXE, &with(linux_clean(), "/usr/lib/loomfox", DIR | 0o775, ROOT, 0)), Err(Unstable::OthersCanChange("/usr/lib/loomfox".into())));
        // Another user's folder.
        assert_eq!(check(Os::Linux, EXE, &with(linux_clean(), "/usr/lib/loomfox", DIR | 0o755, 1002, 1002)), Err(Unstable::OthersCanChange("/usr/lib/loomfox".into())));
        // A step that can't be looked at counts as unsafe.
        let missing: Vec<_> = linux_clean().into_iter().filter(|(at, ..)| *at != "/usr").collect();
        assert_eq!(check(Os::Linux, EXE, &missing), Err(Unstable::Unchecked("/usr".into())));
        // A world-writable folder with the sticky bit, owned by root, lets your own files through;
        // the same folder of another user's, or without the sticky bit, doesn't.
        let shared = vec![("/", DIR | 0o755, ROOT, 0), ("/srv", DIR | 0o1777, ROOT, 0), ("/srv/loomfox", DIR | 0o755, ME, ME), ("/srv/loomfox/loomfox-app", FILE | 0o755, ME, ME)];
        assert_eq!(check(Os::Linux, "/srv/loomfox/loomfox-app", &shared), Ok(()));
        assert!(check(Os::Linux, "/srv/loomfox/loomfox-app", &with(shared.clone(), "/srv", DIR | 0o1777, 1002, 0)).is_err());
        assert!(check(Os::Linux, "/srv/loomfox/loomfox-app", &with(shared, "/srv", DIR | 0o777, ROOT, 0)).is_err());
        // Temporary folders, sticky and root's as they are, are refused all the same.
        let temp = vec![("/", DIR | 0o755, ROOT, 0), ("/tmp", DIR | 0o1777, ROOT, 0), ("/tmp/x", DIR | 0o755, ME, ME), ("/tmp/x/loomfox-app", FILE | 0o755, ME, ME)];
        assert_eq!(check(Os::Linux, "/tmp/x/loomfox-app", &temp), Err(Unstable::Temporary));
        for dir in ["/var/tmp/x/loomfox-app", "/dev/shm/loomfox-app", "/private/tmp/x/loomfox-app"] {
            assert_eq!(check(Os::Linux, dir, &linux_clean()), Err(Unstable::Temporary), "{dir}");
        }
        // By whole steps, not by text: /tmpfoo isn't /tmp.
        assert_ne!(check(Os::Linux, "/tmpfoo/loomfox-app", &[]), Err(Unstable::Temporary));
        // Not a Mac: /Volumes is a folder like any other.
        let volumes = vec![("/", DIR | 0o755, ROOT, 0), ("/Volumes", DIR | 0o755, ROOT, 0), ("/Volumes/data", DIR | 0o755, ME, ME), ("/Volumes/data/loomfox-app", FILE | 0o755, ME, ME)];
        assert_eq!(check(Os::Linux, "/Volumes/data/loomfox-app", &volumes), Ok(()));
    }

    #[test]
    fn a_home_install_of_yours_is_fine() {
        const EXE: &str = "/home/me/Applications/loomfox/loomfox-app";
        let home = vec![
            ("/", DIR | 0o755, ROOT, 0),
            ("/home", DIR | 0o755, ROOT, 0),
            ("/home/me", DIR | 0o750, ME, ME),
            ("/home/me/Applications", DIR | 0o755, ME, ME),
            ("/home/me/Applications/loomfox", DIR | 0o755, ME, ME),
            (EXE, FILE | 0o755, ME, ME),
        ];
        assert_eq!(check(Os::Linux, EXE, &home), Ok(()));
        assert!(check(Os::Linux, EXE, &with(home, "/home/me/Applications", DIR | 0o775, ME, ME)).is_err(), "your group may write to it");
    }

    #[test]
    fn a_mac_installs_only_from_where_the_app_stays() {
        const APP: &str = "/Applications/Loomfox.app/Contents/MacOS/loomfox-app";
        // /Applications is root:admin 0775 on every Mac; the app dragged in is yours.
        let mac = vec![
            ("/", DIR | 0o755, ROOT, 0),
            ("/Applications", DIR | 0o775, ROOT, 80),
            ("/Applications/Loomfox.app", DIR | 0o755, ME, 80),
            ("/Applications/Loomfox.app/Contents", DIR | 0o755, ME, 80),
            ("/Applications/Loomfox.app/Contents/MacOS", DIR | 0o755, ME, 80),
            (APP, FILE | 0o755, ME, 80),
        ];
        assert_eq!(check(Os::Mac, APP, &mac), Ok(()));
        // The admin group counts only on a Mac, and only for the group bit.
        assert!(check(Os::Linux, APP, &mac).is_err());
        assert!(check(Os::Mac, APP, &with(mac.clone(), "/Applications", DIR | 0o775, ROOT, 20)).is_err(), "the staff group may write to it");
        assert!(check(Os::Mac, APP, &with(mac.clone(), "/Applications/Loomfox.app", DIR | 0o777, ME, 80)).is_err());
        assert_eq!(check(Os::Mac, "/Volumes/Loomfox/Loomfox.app/Contents/MacOS/loomfox-app", &mac), Err(Unstable::DiskImage));
        assert_eq!(check(Os::Mac, "/private/var/folders/x/T/AppTranslocation/1234/d/Loomfox.app/Contents/MacOS/loomfox-app", &mac), Err(Unstable::DiskImage));
        // The system's temporary folder (as given) and the fixed ones.
        assert_eq!(check(Os::Mac, "/private/var/folders/x/T/Loomfox.app/Contents/MacOS/loomfox-app", &mac), Err(Unstable::Temporary));
        assert_eq!(check(Os::Mac, "/private/tmp/Loomfox.app/Contents/MacOS/loomfox-app", &mac), Err(Unstable::Temporary));
        // ~/Applications, yours.
        let home = vec![
            ("/", DIR | 0o755, ROOT, 0),
            ("/Users", DIR | 0o755, ROOT, 80),
            ("/Users/ren", DIR | 0o750, ME, 20),
            ("/Users/ren/Applications", DIR | 0o755, ME, 20),
            ("/Users/ren/Applications/Loomfox.app", DIR | 0o755, ME, 20),
            ("/Users/ren/Applications/Loomfox.app/Contents", DIR | 0o755, ME, 20),
            ("/Users/ren/Applications/Loomfox.app/Contents/MacOS", DIR | 0o755, ME, 20),
            ("/Users/ren/Applications/Loomfox.app/Contents/MacOS/loomfox-app", FILE | 0o755, ME, 20),
        ];
        assert_eq!(check(Os::Mac, "/Users/ren/Applications/Loomfox.app/Contents/MacOS/loomfox-app", &home), Ok(()));
    }

    /// A Windows environment holding only `vars`.
    fn windows_env(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| vars.iter().find(|(each, _)| *each == name).map(|(_, value)| OsString::from(value))
    }

    const WINDOWS: &[(&str, &str)] = &[("ProgramFiles", r"C:\Program Files"), ("ProgramFiles(x86)", r"C:\Program Files (x86)"), ("LOCALAPPDATA", r"C:\Users\ren\AppData\Local"), ("TEMP", r"C:\Users\ren\AppData\Local\Temp")];

    /// Plain strings, so the same paths are checked on every system.
    #[test]
    fn windows_installs_only_from_its_program_folders() {
        let check = |exe: &str, vars: &'static [(&'static str, &'static str)]| check_location(Os::Windows, Path::new(exe), &[], ME, &|_| None, &windows_env(vars));
        for exe in [
            r"C:\Program Files\Loomfox\loomfox-app.exe",
            r"C:\Program Files (x86)\Loomfox\loomfox-app.exe",
            r"C:\Users\ren\AppData\Local\Programs\Loomfox\loomfox-app.exe",
            // As a real path reads, and in any case.
            r"\\?\C:\Program Files\Loomfox\loomfox-app.exe",
            r"c:\PROGRAM FILES\Loomfox\loomfox-app.exe",
            "C:/Users/ren/AppData/Local/Programs/Loomfox/loomfox-app.exe",
        ] {
            assert_eq!(check(exe, WINDOWS), Ok(()), "{exe}");
        }
        for exe in [
            r"C:\Users\ren\Desktop\Loomfox\loomfox-app.exe",
            r"C:\Users\ren\Downloads\Loomfox-0.1.7-windows-x64\loomfox-app.exe",
            r"C:\Users\ren\AppData\Local\Temp\Loomfox\loomfox-app.exe",
            r"C:\Windows\Temp\loomfox-app.exe",
            // By whole steps, not by text.
            r"C:\Program FilesX\Loomfox\loomfox-app.exe",
            r"C:\Users\ren\AppData\Local\ProgramsX\loomfox-app.exe",
            // Steps that climb out, or a name Windows would trim.
            r"C:\Program Files\..\Users\ren\Downloads\loomfox-app.exe",
            r"C:\Program Files\.\Loomfox\loomfox-app.exe",
            r"C:\Program Files.\Loomfox\loomfox-app.exe",
            r"C:\Program Files\Loomfox\loomfox-app.exe:hidden",
            // The folder itself, another drive, a network path, a relative one.
            r"C:\Program Files\loomfox-app.exe\..",
            r"D:\Program Files\Loomfox\loomfox-app.exe",
            r"\\server\share\Program Files\Loomfox\loomfox-app.exe",
            r"\\?\UNC\server\share\Loomfox\loomfox-app.exe",
            r"Program Files\Loomfox\loomfox-app.exe",
            "/tmp/loomfox-app.exe",
        ] {
            assert_eq!(check(exe, WINDOWS), Err(Unstable::NotProgramFolder), "{exe}");
        }
        assert_eq!(check(r"C:\Program Files", WINDOWS), Err(Unstable::NotProgramFolder), "the folder itself");
        // A variable that isn't there (or is empty) names no folder.
        assert_eq!(check(r"C:\Program Files\Loomfox\loomfox-app.exe", &[("LOCALAPPDATA", r"C:\Users\ren\AppData\Local")]), Err(Unstable::NotProgramFolder));
        assert_eq!(check(r"C:\Users\ren\AppData\Local\Programs\Loomfox\loomfox-app.exe", &[("ProgramFiles", r"C:\Program Files"), ("LOCALAPPDATA", "")]), Err(Unstable::NotProgramFolder));
        // One set to a bare drive, a relative folder or one with `..` lets nothing through.
        for root in [r"C:\", "C:", r"Program Files", r"C:\Program Files\.."] {
            let folders = windows_program_folders(&|name| (name == "ProgramFiles").then(|| OsString::from(root)));
            assert!(!in_program_folder(r"C:\Program Files\Loomfox\loomfox-app.exe", &folders), "{root}");
        }
        assert_eq!(windows_program_folders(&windows_env(WINDOWS)), [r"C:\Program Files", r"C:\Program Files (x86)", r"C:\Users\ren\AppData\Local\Programs"]);
    }

    #[test]
    fn a_program_that_isnt_there_is_refused() {
        // Fails closed: its real path can't be found, so nothing is installed from it.
        assert!(stable_location(Os::THIS, Path::new("/nowhere/Loomfox.app/Contents/MacOS/loomfox-app")).is_err());
    }

    #[test]
    fn the_service_names_its_folders_and_a_release_names_no_debug_ones() {
        let paths = Paths::new(Path::new("/Users/ren/Library/Application Support/Loomfox"));
        let place = |debug| Place { os: Os::Mac, exe: Path::new(EXE), root: Path::new("/Users/ren/loomfox"), paths: &paths, home: Path::new("/Users/ren"), host_dir: Some(Path::new("/Users/ren/Library/Application Support/Loomfox")), debug };
        let release = unit_for(&place(false));
        assert_eq!(release.program, Path::new(EXE));
        assert_eq!(release.args, ["--root", "/Users/ren/loomfox", "--host-dir", "/Users/ren/Library/Application Support/Loomfox"]);
        let debug = unit_for(&place(true));
        assert_eq!(&debug.args[4..], ["--state-dir", "/Users/ren/Library/Application Support/Loomfox", "--home", "/Users/ren"]);
        assert_eq!(debug.state, paths.state);
    }

    #[test]
    fn a_phone_on_wifi_never_gets_a_tailnet_address() {
        let addresses = vec![IpAddr::from([192, 168, 1, 24]), IpAddr::from([100, 101, 102, 103]), IpAddr::from([127, 0, 0, 1])];
        assert_eq!(home_addresses(addresses), [IpAddr::from([192, 168, 1, 24])]);
    }

    #[test]
    fn the_app_takes_the_phones_back_from_a_helper_turned_off_removed_or_failed() {
        let stands = |busy, ok| after_change(busy, ok).map(|helper| matches!(helper, Helper::Off));
        // Some(true): off; Some(false): not installed; None: read it again.
        assert_eq!(stands(Busy::TurningOff, true), Some(true));
        assert_eq!(stands(Busy::TurningOn, false), Some(true));
        assert_eq!(stands(Busy::Updating(Update::Restart), false), Some(true));
        assert_eq!(stands(Busy::Uninstalling, true), Some(false));
        assert_eq!(stands(Busy::Installing, false), Some(false));
        assert_eq!(stands(Busy::Updating(Update::Reinstall), false), Some(false));
        for busy in [Busy::Installing, Busy::TurningOn, Busy::Updating(Update::Restart)] {
            assert_eq!(stands(busy, true), None, "{busy:?} runs it: the next read says so");
        }
        assert_eq!(stands(Busy::TurningOff, false), None);
        // After any of these nothing holds the phones back from the app's own listener.
        for (busy, ok) in [(Busy::TurningOff, true), (Busy::Uninstalling, true), (Busy::Updating(Update::Reinstall), false)] {
            let ui = HelperUi { probe: Some(Probe { helper: after_change(busy, ok).unwrap(), record: None, service: None, addresses: Vec::new(), lingers: None }), ..Default::default() };
            assert!(!ui.taking_over(), "{busy:?}");
        }
    }

    #[test]
    fn tests_never_touch_the_services() {
        assert!(runner().is_err());
        assert!(helper_client().is_none());
    }

    #[test]
    fn a_choice_reads_back() {
        for choice in PhoneChoice::ALL {
            assert_eq!(PhoneChoice::from_key(choice.key()), Some(choice));
        }
        assert_eq!(PhoneChoice::from_key("someday"), None);
    }

    #[test]
    fn the_helper_takes_over_while_it_installs_or_runs() {
        let mut ui = HelperUi::default();
        assert!(!ui.taking_over());
        ui.busy = Some(Busy::Installing);
        assert!(ui.taking_over());
        ui.busy = None;
        ui.probe = Some(Probe { helper: Helper::Running(Box::new(status("b"))), record: None, service: None, addresses: Vec::new(), lingers: None });
        assert!(ui.taking_over());
        ui.probe = Some(Probe { helper: Helper::Off, record: None, service: None, addresses: Vec::new(), lingers: None });
        assert!(!ui.taking_over());
    }
}
