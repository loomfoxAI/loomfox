//! The phone helper: the phone listener ([`crate::listen`]) without the app's window, so a phone
//! reaches this computer after the app quits. It runs as a service of yours ([`unit`]), started
//! at sign-in, and is the app's own program started as `loomfox-app phone-helper`, so the
//! release's signature covers it and the system's firewall sees the same app.
//!
//! - **One listener.** Whoever starts first holds the state folder's `phone-listener.lock`:
//!   the helper waits while the app listens, and the app talks to the helper ([`control`]) while
//!   the helper does. With no helper on, the app listens as before.
//! - **Nothing new for a phone.** The helper serves the same [`crate::Service`] through the same
//!   listener: the same Noise IK handshake, the same requests, the same limits and backoff, and
//!   every action as [`loomfox_host::actions::Caller::Phone`].
//! - **The port opens only when needed**, as with the app: while a phone is paired or a code is
//!   shown.
//! - **Its record** (`phone-helper.json`: installed, on or off) is in Loomfox's private state
//!   folder, a file of yours alone, never in a folder a bot writes to.
//! - **Sleep.** While a bot is working it keeps the computer from idle sleep ([`awake`]).

pub mod awake;
pub mod control;
pub mod forget;
pub mod unit;

use std::io::Read;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use loomfox_host::actions::Env;
use loomfox_host::local_socket;
use serde::{Deserialize, Serialize};

use crate::listen::{self, Listener};
use crate::store::{self, Store};
use crate::tailscale::{self, Tailnet};

use self::awake::Inhibit;
use self::control::{Ask, Status};

/// What [`serve`] says when another helper runs for this state folder.
pub const ANOTHER_HELPER: &str = "Another phone helper is running.";

/// The most app connections served at once.
const MAX_CLIENTS: usize = 8;

/// How often the helper looks at whether a phone is paired (it reads the key files).
const PHONES_EVERY: Duration = Duration::from_secs(3);
/// How often it asks Tailscale how it stands.
const TAILNET_EVERY: Duration = Duration::from_secs(30);
/// How often it looks at whether a bot is working.
const WORKING_EVERY: Duration = Duration::from_secs(15);

/// The helper's files, in Loomfox's private state folder (beside `bridge/`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub state: PathBuf,
    /// The app talks to it here.
    pub socket: PathBuf,
    /// Held by the one helper that runs.
    pub lock: PathBuf,
    /// Installed, and on or off.
    pub record: PathBuf,
}

impl Paths {
    pub fn new(state: &Path) -> Self {
        Self { state: state.to_path_buf(), socket: state.join("phone-helper.sock"), lock: state.join("phone-helper.lock"), record: state.join("phone-helper.json") }
    }

    /// For the state folder the bridge uses ([`store::dir`]'s parent).
    pub fn system() -> Option<Self> {
        Some(Self::new(store::dir()?.parent()?))
    }

    pub fn client(&self) -> control::Client {
        control::Client::new(&self.socket)
    }
}

/// What Loomfox installed: the helper is set up as a service, on or off.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// Started at sign-in and running (true), or turned off in Settings.
    pub on: bool,
    /// The program the service starts.
    pub program: String,
    /// When it was installed (RFC 3339).
    pub installed: String,
}

/// The record, if there is one Loomfox can trust: a plain file of yours alone. A record others
/// could have written reads as none, so the app listens itself.
pub fn record(paths: &Paths) -> Option<Record> {
    let file = loomfox_host::private_files::open_private(&paths.record).ok()?;
    let mut text = String::new();
    file.take(64 * 1024).read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}

/// Writes the record, yours alone, all at once.
pub fn write_record(paths: &Paths, record: &Record) -> Result<(), String> {
    loomfox_host::private_files::prepare_dir(&paths.state).map_err(|error| format!("{}: {error}", paths.state.display()))?;
    let scratch = paths.state.join(".phone-helper.json.tmp");
    let _ = std::fs::remove_file(&scratch);
    let mut file = loomfox_host::private_files::open_plain(&scratch, std::fs::OpenOptions::new().write(true).create_new(true)).map_err(|error| format!("{}: {error}", scratch.display()))?;
    let json = serde_json::to_vec_pretty(record).map_err(|error| error.to_string())?;
    std::io::Write::write_all(&mut file, &json).and_then(|()| file.sync_all()).map_err(|error| format!("{}: {error}", scratch.display()))?;
    drop(file);
    loomfox_host::private_files::replace(&scratch, &paths.record).map_err(|error| format!("{}: {error}", paths.record.display()))?;
    let _ = loomfox_host::private_files::sync_dir(&paths.state);
    Ok(())
}

pub fn remove_record(paths: &Paths) -> Result<(), String> {
    match std::fs::remove_file(&paths.record) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", paths.record.display())),
    }
}

/// Whether the app should talk to a helper instead of listening itself: one is installed and on.
pub fn in_use(paths: &Paths) -> bool {
    record(paths).is_some_and(|record| record.on)
}

/// Installs the helper (or repairs it) and turns it on, then waits up to `wait` for it to
/// answer as this build. Only that answer counts as success, never a command's exit code. On
/// failure nothing is left: the record and the service are removed, so the app listens itself.
pub fn install(unit: &unit::Unit, runner: &dyn unit::Runner, paths: &Paths, wait: Duration) -> Result<Status, String> {
    let record = Record { on: true, program: unit.program.to_string_lossy().into_owned(), installed: loomfox_core::time::rfc3339(std::time::SystemTime::now()) };
    let done = write_record(paths, &record).and_then(|()| unit.install(runner)).and_then(|()| wait_ready(paths, wait));
    if done.is_err() {
        let _ = unit.uninstall(runner);
        let _ = remove_record(paths);
    }
    done
}

/// Whether an installed helper may be started as it is: its definition (read back from the file,
/// [`unit::Unit::installed_program`]) and its record both name `program`, the program the caller
/// checked is in a place that stays yours. Anything else (another copy, one that can't be read,
/// no record) is installed again from `program` instead, so only a checked program ever starts.
pub fn starts_as_installed(installed: Result<&Path, &str>, record: Option<&Record>, program: &Path) -> bool {
    installed.is_ok_and(|installed| installed == program) && record.is_some_and(|record| Path::new(&record.program) == program)
}

/// Turns an installed helper on (waiting for it to answer) or off. `unit.program` must be one the
/// caller checked: on installs the helper again from it when the service or the record names
/// another program ([`starts_as_installed`]).
pub fn set_on(unit: &unit::Unit, runner: &dyn unit::Runner, paths: &Paths, on: bool, wait: Duration) -> Result<Option<Status>, String> {
    if on && !starts_as_installed(unit.installed_program().as_deref().map_err(String::as_str), record(paths).as_ref(), &unit.program) {
        return install(unit, runner, paths, wait).map(Some);
    }
    let mut record = record(paths).ok_or("The phone helper isn't installed.")?;
    if !on {
        // The record first: the app listens itself from now on, whatever the service does.
        record.on = false;
        write_record(paths, &record)?;
        unit.set_on(runner, false)?;
        return Ok(None);
    }
    // The record first: a helper the service starts while it still says off exits cleanly, and
    // a clean exit isn't started again.
    record.on = true;
    write_record(paths, &record)?;
    let done = unit.set_on(runner, true).and_then(|()| wait_ready(paths, wait));
    if done.is_err() {
        turn_off_after_failure(unit, runner, paths);
    }
    done.map(Some)
}

/// Starts the helper again (another build of the same program) and waits up to `wait` for it
/// to answer as this build. On failure it is turned off, so the app listens itself; its
/// service and record stay, for Repair or the switch. `unit.program` must be one the caller
/// checked: when the service or the record names another program, it is installed again from
/// that one instead ([`starts_as_installed`]), and a failure removes it, as [`install`]'s does.
pub fn restart(unit: &unit::Unit, runner: &dyn unit::Runner, paths: &Paths, wait: Duration) -> Result<Status, String> {
    if !starts_as_installed(unit.installed_program().as_deref().map_err(String::as_str), record(paths).as_ref(), &unit.program) {
        return install(unit, runner, paths, wait);
    }
    let done = unit.restart(runner).and_then(|()| wait_ready(paths, wait));
    if done.is_err() {
        turn_off_after_failure(unit, runner, paths);
    }
    done
}

/// A helper that didn't come up: the record says off first (the app takes the phones back),
/// then the service is stopped, so a late start exits cleanly.
fn turn_off_after_failure(unit: &unit::Unit, runner: &dyn unit::Runner, paths: &Paths) {
    if let Some(mut record) = record(paths) {
        record.on = false;
        let _ = write_record(paths, &record);
    }
    let _ = unit.set_on(runner, false);
}

/// Stops the helper and removes its service and record.
pub fn uninstall(unit: &unit::Unit, runner: &dyn unit::Runner, paths: &Paths) -> Result<(), String> {
    unit.uninstall(runner)?;
    remove_record(paths)
}

/// Waits up to `wait` for the helper to answer as this build ([`loomfox_host::BUILD`]).
pub fn wait_ready(paths: &Paths, wait: Duration) -> Result<Status, String> {
    let deadline = Instant::now() + wait;
    let client = paths.client();
    loop {
        let last = match client.status() {
            Ok(status) if status.build == loomfox_host::BUILD => return Ok(status),
            Ok(status) => format!("The phone helper runs another build ({}).", status.build),
            Err(error) => error,
        };
        if Instant::now() >= deadline {
            return Err(last);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// What [`serve`] needs.
pub struct Options {
    /// The folder of globes.
    pub root: PathBuf,
    pub store: Arc<Store>,
    pub paths: Paths,
    /// The addresses to listen on ([`listen::addresses`]).
    pub addrs: Arc<dyn Fn() -> Vec<IpAddr> + Send + Sync>,
    pub port: u16,
    pub follow_network: bool,
    /// Asks Tailscale how it stands ([`tailscale::ask`]); None: never asked. The listener asks
    /// it too, while it runs, to know who on the tailnet is yours.
    pub tailnet: Option<listen::AskTailnet>,
    /// Whether a bot is working now.
    pub working: Arc<dyn Fn() -> bool + Send + Sync>,
    pub awake: Box<dyn Inhibit>,
    /// How often it looks at what to do; tests make it short.
    pub tick: Duration,
}

/// The listener, kept while it is needed.
struct Keeper<E> {
    root: PathBuf,
    store: Arc<Store>,
    addrs: Arc<dyn Fn() -> Vec<IpAddr> + Send + Sync>,
    port: u16,
    follow_network: bool,
    ask_tailnet: Option<listen::AskTailnet>,
    env: E,
    listener: Mutex<Option<Arc<Listener>>>,
    /// Starts, stops and resets, one at a time.
    changing: Mutex<()>,
    error: Mutex<Option<String>>,
    /// What Tailscale said last while no listener ran (one that runs asks it itself).
    tailnet: Mutex<Option<Tailnet>>,
    /// Counts codes shown: a code is cancelled when its app connection closes, unless another
    /// was shown (or it was cancelled) since.
    code: AtomicU64,
    awake: AtomicBool,
}

impl<E: Env + Clone + Send + Sync + 'static> Keeper<E> {
    fn current(&self) -> Option<Arc<Listener>> {
        self.listener.lock().unwrap_or_else(|poison| poison.into_inner()).clone()
    }

    /// The listener, started if it isn't running.
    fn start(&self) -> Result<Arc<Listener>, String> {
        let _changing = self.changing.lock().unwrap_or_else(|poison| poison.into_inner());
        self.start_locked()
    }

    /// Starts the listener if needed and shows a new code, with nothing stopping it in between.
    fn show_code(&self) -> Result<(Arc<Listener>, String, Instant), String> {
        let _changing = self.changing.lock().unwrap_or_else(|poison| poison.into_inner());
        let listener = self.start_locked()?;
        let (uri, expires) = listener.show_code()?;
        Ok((listener, uri, expires))
    }

    fn start_locked(&self) -> Result<Arc<Listener>, String> {
        if let Some(listener) = self.current() {
            return Ok(listener);
        }
        let config = listen::Config { root: self.root.clone(), store: self.store.clone(), addrs: (self.addrs)(), port: self.port, follow_network: self.follow_network, tailnet: self.ask_tailnet.clone(), pause: None };
        let started = Listener::start(config, self.env.clone());
        *self.error.lock().unwrap_or_else(|poison| poison.into_inner()) = started.as_ref().err().cloned();
        let listener = Arc::new(started?);
        *self.listener.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(listener.clone());
        Ok(listener)
    }

    /// Stops the listener unless a code is shown, a phone is being paired, or a phone is paired
    /// now. A phone pairing has used the code before its record is written, and must not be cut
    /// off in between. Connections that haven't proved themselves never keep it: anyone on the
    /// network can open one.
    fn stop_if_idle(&self) {
        let _changing = self.changing.lock().unwrap_or_else(|poison| poison.into_inner());
        let Some(listener) = self.current() else { return };
        // In this order: a code goes when it is burned, and the pairing count is raised before
        // that is seen; it drops once the record is written, which the list then shows.
        let busy = listener.code_shown() || listener.pairing();
        drop(listener);
        if busy || matches!(self.store.list(), Ok(phones) if !phones.is_empty()) {
            return;
        }
        self.stop_locked();
    }

    /// Stops the listener at once when the key files read as tampered with, whatever is open
    /// or shown: nothing can be paired or let in then. Read again here, under the lock Remove
    /// all phones takes, so a reset that has just finished isn't undone.
    fn stop_if_tampered(&self) {
        let _changing = self.changing.lock().unwrap_or_else(|poison| poison.into_inner());
        if matches!(self.store.list(), Err(error) if error == store::TAMPERED) {
            self.stop_locked();
        }
    }

    fn stop_locked(&self) {
        let listener = self.listener.lock().unwrap_or_else(|poison| poison.into_inner()).take();
        drop(listener);
    }

    /// Starts the listener while a phone is paired or a code is shown, stops it otherwise.
    fn keep(&self) {
        // A Remove all phones left unfinished (this helper couldn't be stopped then) is finished
        // as soon as no listener holds the lock: this one stops at once while the mark is there.
        if self.store.reset_pending() {
            let _changing = self.changing.lock().unwrap_or_else(|poison| poison.into_inner());
            if self.current().is_none() {
                let _ = forget::finish_reset(&self.store);
            }
        }
        let code = self.current().is_some_and(|listener| listener.code_shown());
        // A phone removed from the store by someone else (the app, while this helper hung) loses
        // its links now, not only at its next request.
        if let Some(listener) = self.current() {
            listener.cut_unlisted();
        }
        match self.store.list() {
            Ok(phones) if !phones.is_empty() || code => {
                if self.current().is_none() {
                    let _ = self.start();
                }
            },
            Ok(_) => {
                *self.error.lock().unwrap_or_else(|poison| poison.into_inner()) = None;
                self.stop_if_idle();
            },
            Err(error) => {
                let tampered = error == store::TAMPERED;
                *self.error.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(error);
                if tampered {
                    self.stop_if_tampered();
                } else if !code {
                    self.stop_if_idle();
                }
            },
        }
    }

    fn set_tailnet(&self, tailnet: Tailnet) {
        *self.tailnet.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(tailnet);
    }

    /// What Tailscale said last: the listener's, while one runs.
    fn tailnet(&self) -> Option<Tailnet> {
        match self.current() {
            Some(listener) => Some(listener.tailnet()),
            None => self.tailnet.lock().unwrap_or_else(|poison| poison.into_inner()).clone(),
        }
    }

    fn status(&self) -> Status {
        let listener = self.current();
        let (routes, bound, connected, code) = match &listener {
            Some(listener) => {
                let (addrs, hosts) = listener.routes();
                let routes = addrs.iter().map(ToString::to_string).chain(hosts).collect();
                (routes, listener.bound().iter().map(ToString::to_string).collect(), listener.connected(), listener.code_shown())
            },
            None => (Vec::new(), Vec::new(), Vec::new(), false),
        };
        Status {
            build: loomfox_host::BUILD.to_string(),
            pid: std::process::id(),
            listening: listener.is_some(),
            bound,
            routes,
            connected,
            code,
            tailnet: self.tailnet(),
            error: self.error.lock().unwrap_or_else(|poison| poison.into_inner()).clone(),
            awake: self.awake.load(Ordering::SeqCst),
        }
    }

    /// One app connection: one request, one answer. A code shown lasts until it closes.
    fn answer(&self, stream: &local_socket::Stream) {
        let Some(ask) = control::read_ask(stream) else { return };
        let answered = match ask {
            Ask::Status => serde_json::to_value(self.status()).map_err(|error| error.to_string()),
            Ask::ShowCode => {
                match self.show_code() {
                    Ok((listener, uri, expires)) => {
                        let mine = self.code.fetch_add(1, Ordering::SeqCst) + 1;
                        let secs = expires.saturating_duration_since(Instant::now()).as_secs();
                        if control::answer(stream, Ok(serde_json::json!({ "uri": uri, "secs": secs }))).is_err() {
                            listener.cancel_code();
                            return;
                        }
                        // Not held while it waits, so stopping the listener stops it now.
                        let held = Arc::downgrade(&listener);
                        drop(listener);
                        // Until the app lets go of it (or quits): nothing more is read from it.
                        let _ = stream.set_read_timeout(None);
                        let mut rest = [0u8; 64];
                        while matches!((&*stream).read(&mut rest), Ok(n) if n > 0) {}
                        if self.code.load(Ordering::SeqCst) == mine
                            && let Some(listener) = held.upgrade()
                        {
                            listener.cancel_code();
                        }
                        return;
                    },
                    Err(error) => Err(error),
                }
            },
            Ask::CancelCode => {
                self.code.fetch_add(1, Ordering::SeqCst);
                if let Some(listener) = self.current() {
                    listener.cancel_code();
                }
                Ok(serde_json::Value::Null)
            },
            Ask::SignOut { key } => match self.current() {
                Some(listener) => listener.sign_out(&key),
                None => self.store.remove(&key),
            }
            .map(serde_json::Value::Bool),
            Ask::Reset => {
                let _changing = self.changing.lock().unwrap_or_else(|poison| poison.into_inner());
                self.code.fetch_add(1, Ordering::SeqCst);
                // The listener goes with the old key: the next one makes a new key.
                let listener = self.listener.lock().unwrap_or_else(|poison| poison.into_inner()).take();
                let reset = match &listener {
                    Some(listener) => listener.reset(),
                    None => self.store.reset(),
                };
                drop(listener);
                reset.map(|()| serde_json::Value::Null)
            },
        };
        let _ = control::answer(stream, answered);
    }
}

/// Runs the helper until `stop` says so: serves the app on [`Paths::socket`], keeps the listener
/// while it is needed, asks Tailscale every half minute, and holds off idle sleep while a bot
/// works. Fails at once with [`ANOTHER_HELPER`] when another helper runs for this state folder.
pub fn serve<E: Env + Clone + Send + Sync + 'static>(options: Options, env: E, stop: &(dyn Fn() -> bool + Sync)) -> Result<(), String> {
    let Options { root, store, paths, addrs, port, follow_network, tailnet, working, mut awake, tick } = options;
    loomfox_host::private_files::prepare_dir(&paths.state).map_err(|error| format!("{}: {error}", paths.state.display()))?;
    let Some(_lock) = local_socket::try_lock(&paths.lock).map_err(|error| format!("{}: {error}", paths.lock.display()))? else {
        return Err(ANOTHER_HELPER.into());
    };
    let socket = local_socket::listen(&paths.socket, || Ok(())).map_err(|error| format!("{}: {error}", paths.socket.display()))?;
    socket.set_nonblocking(true).map_err(|error| error.to_string())?;
    store.tidy();
    let _ = forget::finish_reset(&store);
    let keeper = Arc::new(Keeper {
        root,
        store,
        addrs,
        port,
        follow_network,
        ask_tailnet: tailnet.clone(),
        env,
        listener: Mutex::new(None),
        changing: Mutex::new(()),
        error: Mutex::new(None),
        tailnet: Mutex::new(None),
        code: AtomicU64::new(0),
        awake: AtomicBool::new(false),
    });
    let done = Arc::new(AtomicBool::new(false));

    // The app's questions.
    let serving = {
        let (keeper, done) = (keeper.clone(), done.clone());
        std::thread::spawn(move || {
            let clients = Arc::new(AtomicUsize::new(0));
            while !done.load(Ordering::SeqCst) {
                match socket.accept() {
                    Ok((stream, _)) => {
                        if !local_socket::same_user(&stream) || clients.load(Ordering::SeqCst) >= MAX_CLIENTS {
                            continue;
                        }
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                        clients.fetch_add(1, Ordering::SeqCst);
                        let (keeper, clients) = (keeper.clone(), clients.clone());
                        std::thread::spawn(move || {
                            keeper.answer(&stream);
                            clients.fetch_sub(1, Ordering::SeqCst);
                        });
                    },
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                    Err(_) => std::thread::sleep(Duration::from_millis(200)),
                }
            }
        })
    };

    // Tailscale, which can take seconds to answer, on a thread of its own.
    let asking = tailnet.map(|ask| {
        let (keeper, done) = (keeper.clone(), done.clone());
        std::thread::spawn(move || {
            let mut asked: Option<Instant> = None;
            while !done.load(Ordering::SeqCst) {
                // While a listener runs it asks itself (asking here too would run two at once),
                // and once it stops this asks at once.
                if keeper.current().is_some() {
                    asked = None;
                } else if asked.is_none_or(|at| at.elapsed() >= TAILNET_EVERY) {
                    keeper.set_tailnet(ask().tailnet);
                    asked = Some(Instant::now());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    });

    let mut phones_at: Option<Instant> = None;
    let mut working_at: Option<Instant> = None;
    while !stop() {
        if phones_at.is_none_or(|at| at.elapsed() >= PHONES_EVERY.min(tick * 3)) {
            keeper.keep();
            phones_at = Some(Instant::now());
        }
        if working_at.is_none_or(|at| at.elapsed() >= WORKING_EVERY.min(tick * 3)) {
            keeper.awake.store(awake.set(working()), Ordering::SeqCst);
            working_at = Some(Instant::now());
        }
        std::thread::sleep(tick);
    }
    done.store(true, Ordering::SeqCst);
    awake.set(false);
    let _ = serving.join();
    if let Some(asking) = asking {
        let _ = asking.join();
    }
    let listener = keeper.listener.lock().unwrap_or_else(|poison| poison.into_inner()).take();
    drop(listener);
    let _ = std::fs::remove_file(&paths.socket);
    Ok(())
}

/// Whether a bot is working now: a session the host runs whose hooks last said `working`.
pub fn bots_working(env: &loomfox_host::actions::HostEnv) -> bool {
    env.live().iter().filter_map(|file| loomfox_core::usage::read_session(file, "")).any(|session| !session.exited && session.status.as_deref() == Some("working"))
}

/// What a bot's agent session puts in the environment of everything it starts. The service
/// starts the helper with arguments only, so none of these comes from launchd, Task Scheduler
/// or systemd.
pub const SESSION_VARS: [&str; 3] = ["LOOMFOX_SESSION", "LOOMFOX_HOST_DIR", "LOOMFOX_FOX"];

/// Whether an environment (`var` looks a name up) is one a session handed down: any of
/// [`SESSION_VARS`] set and not empty.
pub fn from_a_session(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    SESSION_VARS.iter().any(|name| var(name).is_some_and(|value| !value.is_empty()))
}

/// `loomfox-app phone-helper [--root DIR] [--host-dir DIR]`: what the service starts. Returns the
/// exit code. It refuses to run inside a bot's agent session, and does nothing unless Loomfox
/// installed it and it is on; only then does it vouch for the posts it writes as you
/// ([`loomfox_core::channel::vouch_for_own_posts`]). Debug builds also take `--state-dir` and
/// `--home`, so a test install runs in a home of its own.
pub fn run(args: &[String]) -> i32 {
    // Its environment can only say so; its parents, as the kernel keeps them, say so whatever
    // the environment does. Read before its own arguments set any of it.
    if from_a_session(|name| std::env::var_os(name)) || loomfox_core::platform::under_a_session_host() == Some(true) {
        eprintln!("loomfox phone-helper: only Loomfox starts the phone helper, never a bot's agent.");
        return 3;
    }
    let mut set: Vec<(&str, String)> = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let var = match arg.as_str() {
            "--root" => "LOOMFOX_ROOT",
            "--host-dir" => "LOOMFOX_HOST_DIR",
            "--state-dir" if cfg!(debug_assertions) => "LOOMFOX_STATE_DIR",
            "--home" if cfg!(debug_assertions) => "HOME",
            other => {
                eprintln!("loomfox phone-helper: unknown argument {other}");
                return 2;
            },
        };
        let Some(value) = args.next() else {
            eprintln!("loomfox phone-helper: {arg} needs a folder");
            return 2;
        };
        set.push((var, value.clone()));
    }
    for (var, value) in set {
        // SAFETY: at the start of the helper, before it starts any thread.
        unsafe { std::env::set_var(var, value) };
    }
    let Some(paths) = Paths::system() else {
        eprintln!("loomfox phone-helper: no state folder");
        return 1;
    };
    if !in_use(&paths) {
        // Not installed (or turned off): nothing to do, and a clean exit isn't started again.
        return 0;
    }
    let Some(root) = std::env::var_os("LOOMFOX_ROOT").filter(|root| !root.is_empty()).map(PathBuf::from).or_else(loomfox_core::Loomfox::default_root) else {
        eprintln!("loomfox phone-helper: no Loomfox folder");
        return 1;
    };
    let Some(dir) = store::dir() else { return 1 };
    // It writes your phone's posts as you, as the window's listener does: only now, past every
    // refusal, does it vouch for them.
    loomfox_core::channel::vouch_for_own_posts();
    // Debug builds (tests, whose bots come and go) leave records of hired bots to the test.
    if !cfg!(debug_assertions) {
        loomfox_core::kept::migrate_hired(&loomfox_core::kept::roots_served(Some(root.clone())));
    }
    loomfox_core::platform::catch_stop();
    let finder = tailscale::Finder::system();
    let host = loomfox_host::actions::HostEnv::new();
    let working_env = host.clone();
    let options = Options {
        root,
        store: Store::new(dir),
        paths,
        addrs: Arc::new(listen::addresses),
        port: crate::proto::PORT,
        follow_network: true,
        tailnet: Some(Arc::new(move || tailscale::ask(&finder, tailscale::TIMEOUT))),
        working: Arc::new(move || bots_working(&working_env)),
        awake: Box::new(awake::System::default()),
        tick: Duration::from_millis(500),
    };
    match serve(options, host, &loomfox_core::platform::stop_requested) {
        Ok(()) => 0,
        Err(error) if error == ANOTHER_HELPER => 0,
        Err(error) => {
            eprintln!("loomfox phone-helper: {error}");
            1
        },
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    /// An environment holding only `vars`.
    fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let vars: Vec<(String, OsString)> = vars.iter().map(|(name, value)| ((*name).to_string(), OsString::from(value))).collect();
        move |name| vars.iter().find(|(each, _)| each == name).map(|(_, value)| value.clone())
    }

    /// Records every command (all succeed) and the service's file as it was when each ran.
    struct Capture {
        file: PathBuf,
        ran: Mutex<Vec<(String, Option<Vec<u8>>)>>,
    }

    impl unit::Runner for Capture {
        fn run(&self, program: &str, args: &[String]) -> Result<unit::Ran, String> {
            self.ran.lock().unwrap().push((format!("{program} {}", args.join(" ")), std::fs::read(&self.file).ok()));
            Ok(unit::Ran { ok: true, out: String::new() })
        }
    }

    impl Capture {
        fn lines(&self) -> Vec<String> {
            self.ran.lock().unwrap().iter().map(|(line, _)| line.clone()).collect()
        }
    }

    /// A program in a temporary folder, and the checked one, as each system names them.
    fn programs(os: unit::Os, tmp: &Path) -> (PathBuf, PathBuf) {
        let checked = match os {
            unit::Os::Windows => PathBuf::from(r"C:\Program Files\Loomfox\loomfox-app.exe"),
            _ => PathBuf::from("/Applications/Loomfox.app/Contents/MacOS/loomfox-app"),
        };
        (tmp.join("tmp/old copy/loomfox-app"), checked)
    }

    fn service(os: unit::Os, tmp: &Path, program: &Path) -> unit::Unit {
        unit::Unit {
            os,
            home: tmp.join("home"),
            state: tmp.join("state"),
            program: program.to_path_buf(),
            args: vec!["--root".into(), "/Users/ren/loomfox".into()],
            label: unit::LABEL.into(),
            uid: 501,
            user: r"STUDIO\ren".into(),
            config_home: None,
        }
    }

    /// The commands [`unit::Unit::install`] runs for `unit`, and the one that starts it.
    fn install_commands(unit: &unit::Unit) -> (Vec<String>, usize) {
        let file = unit.file().display().to_string();
        match unit.os {
            unit::Os::Mac => (vec!["launchctl bootout gui/501/si.loomfox.phone-helper".into(), "launchctl enable gui/501/si.loomfox.phone-helper".into(), format!("launchctl bootstrap gui/501 {file}")], 2),
            unit::Os::Windows => (vec![format!("schtasks /Create /TN si.loomfox.phone-helper /XML {file} /F"), "schtasks /Run /TN si.loomfox.phone-helper".into()], 0),
            unit::Os::Linux => (
                vec![
                    "systemctl --user daemon-reload".into(),
                    "systemctl --user enable --now si-loomfox-phone-helper.service".into(),
                    "systemctl --user restart si-loomfox-phone-helper.service".into(),
                ],
                0,
            ),
        }
    }

    /// A service (and a record) naming a program in a temporary folder is never started: turning
    /// it on and the restart after an update write it again from the checked program and start
    /// that, on every system. Either one stale is enough; both fine, it is started as it is.
    #[test]
    fn a_service_naming_another_program_is_installed_again_not_started() {
        for os in [unit::Os::Mac, unit::Os::Windows, unit::Os::Linux] {
            for restart in [false, true] {
                for (file_stale, record_stale) in [(true, true), (true, false), (false, true), (false, false)] {
                    let tmp = tempfile::tempdir().unwrap();
                    let (old, checked) = programs(os, tmp.path());
                    let paths = Paths::new(&tmp.path().join("state"));
                    let quiet = Capture { file: PathBuf::new(), ran: Mutex::default() };
                    service(os, tmp.path(), if file_stale { &old } else { &checked }).install(&quiet).unwrap();
                    let program = if record_stale { &old } else { &checked };
                    write_record(&paths, &Record { on: true, program: program.to_string_lossy().into_owned(), installed: String::new() }).unwrap();

                    let unit = service(os, tmp.path(), &checked);
                    let stub = Capture { file: unit.file(), ran: Mutex::default() };
                    // No helper answers here, so each fails once it has started one.
                    let done = if restart { super::restart(&unit, &stub, &paths, Duration::ZERO).map(drop) } else { set_on(&unit, &stub, &paths, true, Duration::ZERO).map(drop) };
                    assert!(done.is_err(), "{os:?}");
                    let ran = stub.lines();
                    let case = format!("{os:?}, restart {restart}, file stale {file_stale}, record stale {record_stale}: {ran:#?}");
                    if !file_stale && !record_stale {
                        // Started as it is: no definition written.
                        let first = match (os, restart) {
                            (unit::Os::Mac, false) => "launchctl enable gui/501/si.loomfox.phone-helper",
                            (unit::Os::Mac, true) => "launchctl kickstart -k gui/501/si.loomfox.phone-helper",
                            (unit::Os::Windows, false) => "schtasks /Change /TN si.loomfox.phone-helper /ENABLE",
                            (unit::Os::Windows, true) => "schtasks /End /TN si.loomfox.phone-helper",
                            (unit::Os::Linux, false) => "systemctl --user enable --now si-loomfox-phone-helper.service",
                            (unit::Os::Linux, true) => "systemctl --user restart si-loomfox-phone-helper.service",
                        };
                        assert_eq!(ran[0], first, "{case}");
                        assert!(record(&paths).is_some(), "{case}: a failed start keeps the service, for Repair");
                        continue;
                    }
                    let (install, starts) = install_commands(&unit);
                    assert_eq!(ran[..install.len()], install[..], "{case}");
                    // What the start found: the definition written again from the checked program.
                    let written = stub.ran.lock().unwrap()[starts].1.clone().expect("the definition was there");
                    std::fs::create_dir_all(unit.file().parent().unwrap()).unwrap();
                    std::fs::write(unit.file(), &written).unwrap();
                    assert_eq!(unit.installed_program(), Ok(checked.clone()), "{case}");
                    let text = String::from_utf8_lossy(&written).replace('\0', "");
                    assert!(!text.contains("old copy"), "{case}");
                    assert!(record(&paths).is_none(), "{case}: a failed install leaves nothing");
                }
            }
        }
    }

    #[test]
    fn a_helper_starts_as_installed_only_when_its_service_and_record_name_the_checked_program() {
        let checked = Path::new("/Applications/Loomfox.app/Contents/MacOS/loomfox-app");
        let other = Path::new("/private/tmp/x/loomfox-app");
        let names = |program: &Path| Record { on: true, program: program.to_string_lossy().into_owned(), installed: String::new() };
        assert!(starts_as_installed(Ok(checked), Some(&names(checked)), checked));
        assert!(!starts_as_installed(Ok(other), Some(&names(checked)), checked));
        assert!(!starts_as_installed(Ok(checked), Some(&names(other)), checked));
        assert!(!starts_as_installed(Err("unreadable"), Some(&names(checked)), checked));
        assert!(!starts_as_installed(Ok(checked), None, checked));
        // Compared as written, never resolved: a link to it is another program.
        assert!(!starts_as_installed(Ok(Path::new("/Applications/Loomfox.app/Contents/MacOS/../MacOS/loomfox-app")), Some(&names(checked)), checked));
    }

    #[test]
    fn a_helper_started_from_a_session_refuses() {
        assert!(!from_a_session(env(&[])), "the service starts it with arguments only");
        assert!(!from_a_session(env(&[("LOOMFOX_ROOT", "/Users/ren/loomfox"), ("LOOMFOX_STATE_DIR", "/Users/ren/state"), ("HOME", "/Users/ren")])));
        for name in SESSION_VARS {
            assert!(from_a_session(env(&[(name, "x")])), "{name}");
            assert!(!from_a_session(env(&[(name, "")])), "an empty {name} says nothing");
        }
        assert!(from_a_session(env(&[("LOOMFOX_HOST_DIR", "/Users/ren/elsewhere"), ("LOOMFOX_FOX", "mira")])));
    }
}
