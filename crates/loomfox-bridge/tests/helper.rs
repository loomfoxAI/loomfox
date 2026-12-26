//! The phone helper end to end, in scratch folders: it serves the app on its socket, opens the
//! listener only when needed, pairs a phone with the phone apps' own client, signs it out and
//! removes all phones; one listener per state folder whether the app or the helper starts first;
//! a code dies with the app's connection; install waits for the helper's answer and leaves
//! nothing behind when it fails. The service commands are a stand-in: nothing here touches the
//! system's services. Listens on 127.0.0.1, port 0, only.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use loomfox_bridge::helper::unit::{Os, Ran, Runner, Unit};
use loomfox_bridge::helper::{self, ANOTHER_HELPER, Options, Paths, awake};
use loomfox_bridge::listen::{self, Config, Listener};
use loomfox_bridge::{NoEnv, store};
use loomfox_link::{Keys, Link, PairCode};

/// One scratch home, state and host folder for this test binary.
fn state() -> &'static Path {
    static STATE: OnceLock<tempfile::TempDir> = OnceLock::new();
    STATE
        .get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            for sub in ["home", "state", "host"] {
                std::fs::create_dir_all(dir.path().join(sub)).unwrap();
            }
            // SAFETY: set once, before any listener thread starts reading them.
            unsafe {
                std::env::set_var("HOME", dir.path().join("home"));
                std::env::set_var("LOOMFOX_STATE_DIR", dir.path().join("state"));
                std::env::set_var("LOOMFOX_HOST_DIR", dir.path().join("host"));
            }
            dir
        })
        .path()
}

/// Socket paths are limited to about 100 bytes: under /tmp on Unix.
fn short_tmp() -> tempfile::TempDir {
    if cfg!(unix) { tempfile::Builder::new().prefix("lfh").tempdir_in("/tmp").unwrap() } else { tempfile::tempdir().unwrap() }
}

/// A computer of its own: a Loomfox folder with one company and its state folder.
struct Computer {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    paths: Paths,
    store: Arc<store::Store>,
}

fn computer() -> Computer {
    state();
    let tmp = short_tmp();
    let root = tmp.path().join("lf");
    let co = root.join("globes/me/companies/kitsune");
    let fox = co.join("foxes/mira");
    std::fs::create_dir_all(&fox).unwrap();
    std::fs::write(fox.join("fox.toml"), "name = \"Mira\"\nreports_to = \"GOD\"\n").unwrap();
    std::fs::write(co.join("company.toml"), "name = \"Kitsune Studio\"\n").unwrap();
    let state = tmp.path().join("s");
    let store = store::Store::new(state.join("bridge"));
    Computer { _tmp: tmp, root, paths: Paths::new(&state), store }
}

/// Counts holds on idle sleep.
#[derive(Clone, Default)]
struct Awake(Arc<AtomicBool>);

impl awake::Inhibit for Awake {
    fn set(&mut self, on: bool) -> bool {
        self.0.store(on, Ordering::SeqCst);
        on
    }
}

/// A helper running on a thread; stopped when dropped.
struct Running {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<Result<(), String>>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Running {
    fn stop(mut self) -> Result<(), String> {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap()
    }
}

fn options(computer: &Computer, working: Arc<AtomicBool>, awake: Awake) -> Options {
    Options {
        root: computer.root.clone(),
        store: computer.store.clone(),
        paths: computer.paths.clone(),
        addrs: Arc::new(|| vec![IpAddr::from([127, 0, 0, 1])]),
        port: 0,
        follow_network: false,
        tailnet: None,
        working: Arc::new(move || working.load(Ordering::SeqCst)),
        awake: Box::new(awake),
        tick: Duration::from_millis(20),
    }
}

fn run_helper(computer: &Computer) -> Running {
    run_with(options(computer, Arc::default(), Awake::default()))
}

fn run_with(options: Options) -> Running {
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let thread = std::thread::spawn(move || helper::serve(options, NoEnv, &move || stopping.load(Ordering::SeqCst)));
    Running { stop, thread: Some(thread) }
}

/// Waits up to five seconds for `test` to hold.
fn eventually(what: &str, test: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !test() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn app_listener(computer: &Computer) -> Result<Listener, String> {
    let config = Config { root: computer.root.clone(), store: computer.store.clone(), addrs: vec![IpAddr::from([127, 0, 0, 1])], port: 0, follow_network: false, tailnet: None, pause: None };
    Listener::start(config, NoEnv)
}

#[test]
fn the_helper_pairs_a_phone_and_signs_it_out() {
    let computer = computer();
    let running = run_helper(&computer);
    let client = computer.paths.client();
    let status = helper::wait_ready(&computer.paths, Duration::from_secs(5)).unwrap();
    assert_eq!(status.build, loomfox_host::BUILD);
    assert!(!status.listening, "nothing paired and no code: the port stays closed");

    let code = client.show_code().unwrap();
    assert!(code.left > Duration::from_secs(9 * 60), "{:?}", code.left);
    let status = client.status().unwrap();
    assert!(status.listening && status.code, "{status:?}");
    let pair = PairCode::parse(&code.uri).unwrap();
    let keys = Keys::generate().unwrap();
    let (mut link, _) = Link::pair(&pair, &keys, "Test phone").unwrap();
    assert_eq!(computer.store.list().unwrap().len(), 1);
    eventually("the phone shows as connected", || client.status().unwrap().connected == vec![store::hex(&keys.public)]);
    assert!(link.call(loomfox_bridge::proto::Request::Companies {}).is_ok());
    // `about` says where the computer can be reached now (no tailnet here: Tailscale was never asked).
    let about: loomfox_link::view::About = serde_json::from_value(link.call(loomfox_bridge::proto::Request::About {}).unwrap()).unwrap();
    assert_eq!(about.revision, loomfox_link::view::REVISION);
    assert_eq!(about.routes, vec![link.at().to_string()]);

    // The code was used: putting it away (the app's connection closing) changes nothing.
    drop(code);
    assert!(client.sign_out(&store::hex(&keys.public)).unwrap());
    assert!(link.call(loomfox_bridge::proto::Request::Companies {}).is_err(), "cut off at once");
    assert!(computer.store.list().unwrap().is_empty());
    eventually("the port closes with no phone left", || !client.status().unwrap().listening);
    running.stop().unwrap();
    assert!(!computer.paths.socket.exists(), "the socket goes with the helper");
}

#[test]
fn a_code_dies_with_the_apps_connection() {
    let computer = computer();
    let _running = run_helper(&computer);
    let client = computer.paths.client();
    helper::wait_ready(&computer.paths, Duration::from_secs(5)).unwrap();
    let first = client.show_code().unwrap();
    // A new code replaces it; the old connection closing then cancels nothing.
    let second = client.show_code().unwrap();
    drop(first);
    std::thread::sleep(Duration::from_millis(200));
    assert!(client.status().unwrap().code, "the newer code still works");
    let pair = PairCode::parse(&second.uri).unwrap();
    drop(second);
    eventually("the code is cancelled", || !client.status().unwrap().code);
    assert!(Link::pair(&pair, &Keys::generate().unwrap(), "Late phone").is_err(), "a cancelled code pairs nothing");
    assert!(computer.store.list().unwrap().is_empty());
}

#[test]
fn one_listener_when_the_app_listens_first() {
    let computer = computer();
    let app = app_listener(&computer).unwrap();
    let _running = run_helper(&computer);
    let client = computer.paths.client();
    helper::wait_ready(&computer.paths, Duration::from_secs(5)).unwrap();
    assert_eq!(client.show_code().unwrap_err(), listen::ANOTHER);
    // A phone paired through the app: the helper would listen for it, and says why it can't.
    let pair = PairCode::parse(&app.show_code().unwrap().0).unwrap();
    let (link, _) = Link::pair(&pair, &Keys::generate().unwrap(), "Test phone").unwrap();
    drop(link);
    eventually("the helper says the app listens", || client.status().unwrap().error.as_deref() == Some(listen::ANOTHER));
    assert!(!client.status().unwrap().listening);
    // The app lets go: the helper takes it by itself, for the phone paired.
    drop(app);
    eventually("the helper listens", || client.status().unwrap().listening);
    assert_eq!(client.status().unwrap().error, None);
    let code = client.show_code().unwrap();
    assert_eq!(app_listener(&computer).err().as_deref(), Some(listen::ANOTHER), "and now the app can't");
    drop(code);
}

#[test]
fn one_listener_when_the_helper_listens_first_and_the_app_takes_over() {
    let computer = computer();
    let running = run_helper(&computer);
    let client = computer.paths.client();
    helper::wait_ready(&computer.paths, Duration::from_secs(5)).unwrap();
    let code = client.show_code().unwrap();
    assert_eq!(app_listener(&computer).err().as_deref(), Some(listen::ANOTHER));
    drop(code);
    // The helper stops (turned off, uninstalled): the app listens itself again.
    running.stop().unwrap();
    assert!(app_listener(&computer).is_ok());
}

#[test]
fn one_listener_under_a_race() {
    let computer = computer();
    let computer = Arc::new(computer);
    let started = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(std::sync::Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (computer, started, gate) = (computer.clone(), started.clone(), gate.clone());
            std::thread::spawn(move || {
                gate.wait();
                let listener = app_listener(&computer);
                let ok = listener.is_ok();
                started.lock().unwrap().push(listener);
                ok
            })
        })
        .collect();
    let won = threads.into_iter().map(|thread| thread.join().unwrap()).filter(|ok| *ok).count();
    assert_eq!(won, 1, "exactly one listener");
    for refused in started.lock().unwrap().iter().filter_map(|listener| listener.as_ref().err()) {
        assert_eq!(refused, listen::ANOTHER);
    }
}

#[test]
fn a_second_helper_for_the_same_state_folder_steps_aside() {
    let computer = computer();
    let _first = run_helper(&computer);
    helper::wait_ready(&computer.paths, Duration::from_secs(5)).unwrap();
    let second = run_helper(&computer);
    assert_eq!(second.stop().unwrap_err(), ANOTHER_HELPER);
    assert!(computer.paths.client().status().is_ok(), "the first still answers");
}

#[test]
fn remove_all_phones_through_the_helper_gives_a_new_key() {
    let computer = computer();
    let _running = run_helper(&computer);
    let client = computer.paths.client();
    helper::wait_ready(&computer.paths, Duration::from_secs(5)).unwrap();
    let code = client.show_code().unwrap();
    let before = PairCode::parse(&code.uri).unwrap();
    let keys = Keys::generate().unwrap();
    let (mut link, _) = Link::pair(&before, &keys, "Test phone").unwrap();
    drop(code);
    client.reset().unwrap();
    assert!(link.call(loomfox_bridge::proto::Request::Companies {}).is_err(), "cut off");
    assert!(computer.store.list().unwrap().is_empty());
    let after = PairCode::parse(&client.show_code().unwrap().uri).unwrap();
    assert_ne!(after.mac_key, before.mac_key, "the next code carries a new key");
}

#[test]
fn it_holds_off_sleep_only_while_a_bot_works() {
    let computer = computer();
    let working = Arc::new(AtomicBool::new(false));
    let awake = Awake::default();
    let held = awake.0.clone();
    let running = run_with(options(&computer, working.clone(), awake));
    let client = computer.paths.client();
    helper::wait_ready(&computer.paths, Duration::from_secs(5)).unwrap();
    assert!(!client.status().unwrap().awake);
    working.store(true, Ordering::SeqCst);
    eventually("it holds", || held.load(Ordering::SeqCst) && client.status().unwrap().awake);
    working.store(false, Ordering::SeqCst);
    eventually("it lets go", || !held.load(Ordering::SeqCst) && !client.status().unwrap().awake);
    working.store(true, Ordering::SeqCst);
    eventually("it holds again", || held.load(Ordering::SeqCst));
    running.stop().unwrap();
    assert!(!held.load(Ordering::SeqCst), "and lets go when it stops");
}

#[test]
fn the_record_is_yours_alone_or_nothing() {
    let computer = computer();
    assert!(!helper::in_use(&computer.paths));
    helper::write_record(&computer.paths, &helper::Record { on: true, program: "/x".into(), installed: String::new() }).unwrap();
    assert!(helper::in_use(&computer.paths));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&computer.paths.record).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // One others could have written is not trusted.
        std::fs::set_permissions(&computer.paths.record, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!helper::in_use(&computer.paths));
        std::fs::set_permissions(&computer.paths.record, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::fs::write(&computer.paths.record, "not json").unwrap();
    assert!(!helper::in_use(&computer.paths));
    helper::remove_record(&computer.paths).unwrap();
    helper::remove_record(&computer.paths).unwrap();
}

/// launchctl as a stand-in: `bootstrap` starts the helper on a thread (as launchd would start
/// the program), `bootout` stops it. `fail` makes `bootstrap` fail.
struct Launchd {
    options: Mutex<Option<Options>>,
    running: Mutex<Option<Running>>,
    ran: AtomicUsize,
    fail: bool,
}

impl Runner for Launchd {
    fn run(&self, program: &str, args: &[String]) -> Result<Ran, String> {
        assert_eq!(program, "launchctl");
        self.ran.fetch_add(1, Ordering::SeqCst);
        match args[0].as_str() {
            "bootstrap" if self.fail => return Ok(Ran { ok: false, out: "Bootstrap failed: 5: Input/output error".into() }),
            "bootstrap" => {
                if let Some(options) = self.options.lock().unwrap().take() {
                    *self.running.lock().unwrap() = Some(run_with(options));
                }
            },
            "bootout" => drop(self.running.lock().unwrap().take()),
            _ => {},
        }
        Ok(Ran { ok: true, out: String::new() })
    }
}

fn mac_unit(computer: &Computer) -> Unit {
    Unit {
        os: Os::Mac,
        home: computer.paths.state.join("home"),
        state: computer.paths.state.clone(),
        program: PathBuf::from("/Applications/Loomfox.app/Contents/MacOS/loomfox-app"),
        args: Vec::new(),
        label: "si.loomfox.phone-helper.test".into(),
        uid: 501,
        user: String::new(),
        config_home: None,
    }
}

#[test]
fn install_waits_for_the_helper_to_answer_and_uninstall_removes_everything() {
    let computer = computer();
    let launchd = Launchd { options: Mutex::new(Some(options(&computer, Arc::default(), Awake::default()))), running: Mutex::new(None), ran: AtomicUsize::new(0), fail: false };
    let unit = mac_unit(&computer);
    let status = helper::install(&unit, &launchd, &computer.paths, Duration::from_secs(5)).unwrap();
    assert_eq!(status.build, loomfox_host::BUILD);
    assert!(unit.file().is_file());
    assert!(helper::in_use(&computer.paths));
    // Off: the record says so first, so the app listens itself; the helper is stopped.
    assert_eq!(helper::set_on(&unit, &launchd, &computer.paths, false, Duration::from_secs(5)).unwrap(), None);
    assert!(!helper::in_use(&computer.paths));
    assert!(helper::record(&computer.paths).is_some(), "still installed");
    eventually("it stopped", || computer.paths.client().status().is_err());
    helper::uninstall(&unit, &launchd, &computer.paths).unwrap();
    assert!(!unit.file().exists(), "the unit file is gone");
    assert!(helper::record(&computer.paths).is_none());
}

#[test]
fn a_failed_install_leaves_nothing_behind() {
    let computer = computer();
    let launchd = Launchd { options: Mutex::new(None), running: Mutex::new(None), ran: AtomicUsize::new(0), fail: true };
    let unit = mac_unit(&computer);
    let error = helper::install(&unit, &launchd, &computer.paths, Duration::from_secs(1)).unwrap_err();
    assert!(error.contains("Input/output error"), "{error}");
    assert!(!unit.file().exists());
    assert!(helper::record(&computer.paths).is_none(), "the app listens itself, as before");
    // A service that starts but never answers is a failure too, not a success.
    let silent = Launchd { options: Mutex::new(None), running: Mutex::new(None), ran: AtomicUsize::new(0), fail: false };
    let error = helper::install(&unit, &silent, &computer.paths, Duration::from_millis(500)).unwrap_err();
    assert!(error.contains("isn't running"), "{error}");
    assert!(!unit.file().exists() && helper::record(&computer.paths).is_none());
}

/// launchctl as a stand-in that notes whether the record said on when the service was started.
struct Starts {
    paths: Paths,
    on_at_start: Mutex<Vec<bool>>,
    fail: bool,
    ran: Mutex<Vec<String>>,
}

impl Starts {
    fn new(paths: &Paths, fail: bool) -> Self {
        Starts { paths: paths.clone(), on_at_start: Mutex::default(), fail, ran: Mutex::default() }
    }

    fn stopped(&self) -> bool {
        self.ran.lock().unwrap().iter().any(|command| command == "bootout")
    }
}

impl Runner for Starts {
    fn run(&self, _program: &str, args: &[String]) -> Result<Ran, String> {
        self.ran.lock().unwrap().push(args[0].clone());
        if matches!(args[0].as_str(), "bootstrap" | "kickstart") {
            self.on_at_start.lock().unwrap().push(helper::in_use(&self.paths));
            if self.fail {
                return Ok(Ran { ok: false, out: "Bootstrap failed: 5: Input/output error".into() });
            }
        }
        Ok(Ran { ok: true, out: String::new() })
    }
}

#[test]
fn turning_it_on_says_on_before_the_service_starts_it() {
    let computer = computer();
    let unit = mac_unit(&computer);
    helper::write_record(&computer.paths, &helper::Record { on: false, program: unit.program.to_string_lossy().into_owned(), installed: String::new() }).unwrap();
    // The helper exits cleanly when the record says off, and a clean exit isn't started again.
    let starts = Starts::new(&computer.paths, false);
    let _ = helper::set_on(&unit, &starts, &computer.paths, true, Duration::from_millis(200));
    assert!(!starts.on_at_start.lock().unwrap().is_empty());
    assert!(starts.on_at_start.lock().unwrap().iter().all(|on| *on), "started while the record said off");
    // A service that won't start leaves it off, so the app listens itself.
    helper::write_record(&computer.paths, &helper::Record { on: false, ..Default::default() }).unwrap();
    let failing = Starts::new(&computer.paths, true);
    assert!(helper::set_on(&unit, &failing, &computer.paths, true, Duration::from_millis(200)).is_err());
    assert!(!helper::in_use(&computer.paths));
}

#[test]
fn a_helper_that_never_answers_is_turned_off_again() {
    let computer = computer();
    let unit = mac_unit(&computer);
    let record = helper::Record { on: false, program: unit.program.to_string_lossy().into_owned(), installed: String::new() };
    helper::write_record(&computer.paths, &record).unwrap();
    // The service starts, but nothing ever answers on the socket.
    let silent = Starts::new(&computer.paths, false);
    assert!(helper::set_on(&unit, &silent, &computer.paths, true, Duration::from_millis(300)).is_err());
    assert!(!helper::in_use(&computer.paths), "the record says off, so the app takes the phones back");
    assert!(silent.stopped(), "the service is stopped too");
    assert!(helper::record(&computer.paths).is_some(), "still installed, for Repair or the switch");
    // The same after an update's restart.
    helper::write_record(&computer.paths, &helper::Record { on: true, ..record }).unwrap();
    let silent = Starts::new(&computer.paths, false);
    assert!(helper::restart(&unit, &silent, &computer.paths, Duration::from_millis(300)).is_err());
    assert!(!helper::in_use(&computer.paths) && silent.stopped());
    assert!(helper::record(&computer.paths).is_some());
}

#[test]
fn tests_never_use_your_home_folder() {
    state();
    loomfox_testenv::assert_temporary([loomfox_host::dir(), loomfox_host::shims::dir()]);
}

/// The helper is the app's program, which vouches for what it writes as you or Loomfox.
#[ctor::ctor(unsafe)]
fn vouch() {
    loomfox_core::channel::vouch_for_own_posts();
}
