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
use loomfox_bridge::helper::forget::{self, HelperReset};
use loomfox_bridge::helper::{self, ANOTHER_HELPER, Options, Paths, awake, control};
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

/// The address the helper's listener is bound to now.
fn bound(client: &helper::control::Client) -> std::net::SocketAddr {
    client.status().unwrap().bound[0].parse().unwrap()
}

/// Waits up to two seconds for `test` to hold: well inside the five seconds the listener gives
/// a silent connection before it ends it, so only a stop, not that timeout, passes.
fn soon(what: &str, test: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !test() {
        assert!(Instant::now() < deadline, "not within 2 seconds: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Connections that never prove themselves: a bare TCP one and one past the WebSocket upgrade,
/// both held open and silent.
fn unproven(at: std::net::SocketAddr) -> (std::net::TcpStream, tungstenite::WebSocket<std::net::TcpStream>) {
    let bare = std::net::TcpStream::connect(at).unwrap();
    let upgraded = std::net::TcpStream::connect(at).unwrap();
    let (socket, _) = tungstenite::client(format!("ws://{at}/"), upgraded).unwrap();
    (bare, socket)
}

/// Whether the listener has let go of `bare`, `socket` and its port.
fn all_closed(at: std::net::SocketAddr, bare: &std::net::TcpStream, socket: &tungstenite::WebSocket<std::net::TcpStream>) -> bool {
    use std::io::Read;
    let ended = |stream: &std::net::TcpStream| {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
        let mut byte = [0u8; 1];
        matches!((&*stream).read(&mut byte), Ok(0)) || matches!((&*stream).read(&mut byte), Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset)
    };
    ended(bare) && ended(socket.get_ref()) && std::net::TcpStream::connect_timeout(&at, Duration::from_millis(200)).is_err()
}

#[test]
fn connections_that_never_prove_themselves_do_not_keep_the_port_open() {
    let computer = computer();
    let _running = run_helper(&computer);
    let client = computer.paths.client();
    helper::wait_ready(&computer.paths, Duration::from_secs(5)).unwrap();
    let code = client.show_code().unwrap();
    let at = bound(&client);
    let (bare, socket) = unproven(at);
    // No phone paired, and now no code: nothing to keep the port open for.
    drop(code);
    soon("the port closes with unproven connections open", || !client.status().unwrap().listening);
    soon("the connections end and the port refuses", || all_closed(at, &bare, &socket));
    assert!(computer.store.list().unwrap().is_empty());
}

#[test]
fn tampered_key_files_stop_the_listener_whatever_is_open() {
    let computer = computer();
    let _running = run_helper(&computer);
    let client = computer.paths.client();
    helper::wait_ready(&computer.paths, Duration::from_secs(5)).unwrap();
    let code = client.show_code().unwrap();
    let keys = Keys::generate().unwrap();
    let (mut link, _) = Link::pair(&PairCode::parse(&code.uri).unwrap(), &keys, "Test phone").unwrap();
    // A paired phone's link, a code shown and held, and connections that never prove themselves.
    let _held = client.show_code().unwrap();
    let at = bound(&client);
    let (bare, socket) = unproven(at);
    assert!(client.status().unwrap().listening);

    std::fs::write(computer.store.dir().unwrap().join("mac_key"), "not a key\n").unwrap();
    soon("the listener stops", || !client.status().unwrap().listening);
    assert_eq!(client.status().unwrap().error.as_deref(), Some(store::TAMPERED));
    soon("every connection ends and the port refuses", || all_closed(at, &bare, &socket));
    assert!(link.call(loomfox_bridge::proto::Request::Companies {}).is_err(), "the phone is cut off");
}

/// A listener of the app's whose pairings stop at `burned` and `added` (after the burn, and
/// after the record is written or refused) until the test lets them go.
struct Paused {
    listener: Arc<Listener>,
    at: std::sync::mpsc::Receiver<String>,
    go: std::sync::mpsc::Sender<()>,
}

fn paused(computer: &Computer) -> Paused {
    let (tell, at) = std::sync::mpsc::channel::<String>();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (tell, wait) = (Mutex::new(tell), Mutex::new(wait));
    let pause: listen::Pause = Arc::new(move |at: &str| {
        if at == "burned" || at == "added" {
            let _ = tell.lock().unwrap().send(at.to_string());
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(10));
        }
    });
    let config = Config { root: computer.root.clone(), store: computer.store.clone(), addrs: vec![IpAddr::from([127, 0, 0, 1])], port: 0, follow_network: false, tailnet: None, pause: Some(pause) };
    Paused { listener: Arc::new(Listener::start(config, NoEnv).unwrap()), at, go }
}

impl Paused {
    fn next(&self) -> String {
        self.at.recv_timeout(Duration::from_secs(10)).unwrap()
    }
}

#[test]
fn a_pairing_counts_from_its_burn_until_its_record_is_written_or_refused() {
    let computer = computer();
    let paused = paused(&computer);
    assert!(!paused.listener.pairing());

    // Written.
    let pair = PairCode::parse(&paused.listener.show_code().unwrap().0).unwrap();
    let phone = std::thread::spawn(move || Link::pair(&pair, &Keys::generate().unwrap(), "Test phone").map(|_| ()));
    assert_eq!(paused.next(), "burned");
    assert!(paused.listener.pairing(), "the code is used and the record not written yet");
    assert!(!paused.listener.code_shown());
    paused.go.send(()).unwrap();
    assert_eq!(paused.next(), "added");
    assert!(!paused.listener.pairing());
    assert_eq!(computer.store.list().unwrap().len(), 1);
    paused.go.send(()).unwrap();
    assert!(phone.join().unwrap().is_ok());

    // Refused: the key files go bad between the burn and the write.
    let pair = PairCode::parse(&paused.listener.show_code().unwrap().0).unwrap();
    let phone = std::thread::spawn(move || Link::pair(&pair, &Keys::generate().unwrap(), "Late phone").map(|_| ()));
    assert_eq!(paused.next(), "burned");
    assert!(paused.listener.pairing());
    std::fs::write(computer.store.dir().unwrap().join("mac_key"), "not a key\n").unwrap();
    paused.go.send(()).unwrap();
    assert_eq!(paused.next(), "added");
    assert!(!paused.listener.pairing(), "a refused write counts no more");
    paused.go.send(()).unwrap();
    assert!(phone.join().unwrap().is_err());
    assert_eq!(computer.store.list().unwrap_err(), store::TAMPERED);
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

    /// Turned off after its last start: every start boots out the job before it, so only a
    /// `disable` and a `bootout` after the last `bootstrap` count.
    fn stopped(&self) -> bool {
        let ran = self.ran.lock().unwrap();
        let after = ran.iter().rposition(|command| command == "bootstrap").map_or(0, |at| at + 1);
        ran[after..].iter().any(|command| command == "disable") && ran[after..].iter().any(|command| command == "bootout")
    }
}

impl Runner for Starts {
    fn run(&self, _program: &str, args: &[String]) -> Result<Ran, String> {
        assert_ne!(args[0], "kickstart", "a start registers the job again, never starts the loaded one");
        self.ran.lock().unwrap().push(args[0].clone());
        if args[0] == "bootstrap" {
            self.on_at_start.lock().unwrap().push(helper::in_use(&self.paths));
            if self.fail {
                return Ok(Ran { ok: false, out: "Bootstrap failed: 5: Input/output error".into() });
            }
        }
        Ok(Ran { ok: true, out: String::new() })
    }
}

/// Runs nothing: writes a service's definition without starting it.
struct Quiet;

impl Runner for Quiet {
    fn run(&self, _program: &str, _args: &[String]) -> Result<Ran, String> {
        Ok(Ran { ok: true, out: String::new() })
    }
}

#[test]
fn turning_it_on_says_on_before_the_service_starts_it() {
    let computer = computer();
    let unit = mac_unit(&computer);
    unit.install(&Quiet).unwrap();
    helper::write_record(&computer.paths, &helper::Record { on: false, program: unit.program.to_string_lossy().into_owned(), installed: String::new() }).unwrap();
    // The helper exits cleanly when the record says off, and a clean exit isn't started again.
    let starts = Starts::new(&computer.paths, false);
    let _ = helper::set_on(&unit, &starts, &computer.paths, true, Duration::from_millis(200));
    assert!(!starts.on_at_start.lock().unwrap().is_empty());
    assert!(starts.on_at_start.lock().unwrap().iter().all(|on| *on), "started while the record said off");
    // A service that won't start leaves it off, so the app listens itself.
    helper::write_record(&computer.paths, &helper::Record { on: false, program: unit.program.to_string_lossy().into_owned(), installed: String::new() }).unwrap();
    let failing = Starts::new(&computer.paths, true);
    assert!(helper::set_on(&unit, &failing, &computer.paths, true, Duration::from_millis(200)).is_err());
    assert!(!helper::in_use(&computer.paths));
}

#[test]
fn a_helper_that_never_answers_is_turned_off_again() {
    let computer = computer();
    let unit = mac_unit(&computer);
    let record = helper::Record { on: false, program: unit.program.to_string_lossy().into_owned(), installed: String::new() };
    unit.install(&Quiet).unwrap();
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

/// A helper that hangs: its socket takes every connection and never answers.
struct Hung {
    _tmp: tempfile::TempDir,
    socket: PathBuf,
    done: Arc<AtomicBool>,
}

impl Hung {
    fn new() -> Self {
        let tmp = short_tmp();
        let socket = tmp.path().join("hung.sock");
        let listener = loomfox_host::local_socket::listen(&socket, || Ok(())).unwrap();
        listener.set_nonblocking(true).unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let stopping = done.clone();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            while !stopping.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => held.push(stream),
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        Hung { _tmp: tmp, socket, done }
    }

    fn client(&self) -> control::Client {
        control::Client::new(&self.socket).waiting(Duration::from_millis(300))
    }
}

impl Drop for Hung {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
    }
}

/// Pairs a phone through the helper: its keys and its link.
fn pair_through(client: &control::Client, name: &str) -> (Keys, Link, PairCode) {
    let code = client.show_code().unwrap();
    let pair = PairCode::parse(&code.uri).unwrap();
    let keys = Keys::generate().unwrap();
    let (link, _) = Link::pair(&pair, &keys, name).unwrap();
    (keys, link, pair)
}

/// A helper that hangs, or is gone while the record still says it is in use, can't keep a phone
/// signed out: the app's own store loses it first, the helper refuses it at once and cuts its
/// link at its next look at the list.
#[test]
fn a_hung_or_missing_helper_still_signs_a_phone_out() {
    let computer = computer();
    let _running = run_helper(&computer);
    let client = computer.paths.client();
    helper::wait_ready(&computer.paths, Duration::from_secs(5)).unwrap();
    helper::write_record(&computer.paths, &helper::Record { on: true, ..Default::default() }).unwrap();
    // The app's store is its own, as in another process: nothing is shared in memory.
    let app = store::Store::new(computer.paths.state.join("bridge"));
    let (kept, _kept_link, _) = pair_through(&client, "Kept phone");
    let (gone, mut gone_link, code) = pair_through(&client, "Lost phone");
    let (missing, mut missing_link, _) = pair_through(&client, "Old phone");
    eventually("all three connected", || client.status().unwrap().connected.len() == 3);

    let hung = Hung::new();
    let started = Instant::now();
    let signed = forget::sign_out(&app, &hung.client(), &store::hex(&gone.public));
    assert_eq!(signed.removed, Ok(true));
    assert!(signed.helper.is_some(), "the hung helper never answered");
    assert!(started.elapsed() < Duration::from_secs(5));
    // No socket at all, with the record still saying in use.
    let nowhere = control::Client::new(computer.paths.state.join("nowhere.sock"));
    let signed = forget::sign_out(&app, &nowhere, &store::hex(&missing.public));
    assert_eq!(signed.removed, Ok(true));
    assert!(signed.helper.as_deref().is_some_and(|why| why.contains("isn't running")), "{signed:?}");
    assert!(helper::in_use(&computer.paths), "the record still says in use");

    let listed: Vec<String> = app.list().unwrap().into_iter().map(|phone| phone.key).collect();
    assert_eq!(listed, [store::hex(&kept.public)]);
    eventually("the helper cuts both links by itself", || client.status().unwrap().connected == vec![store::hex(&kept.public)]);
    assert!(gone_link.call(loomfox_bridge::proto::Request::Companies {}).is_err());
    assert!(missing_link.call(loomfox_bridge::proto::Request::Companies {}).is_err());
    assert_eq!(Link::connect(&code.routes(), &code.mac_key, &gone, "Lost phone").err(), Some(loomfox_link::Failure::Refused), "and refused when it comes back");
    helper::remove_record(&computer.paths).unwrap();
}

/// The keeper's sweep cuts links only and never writes the store: a phone removed elsewhere
/// is cut, and one that paired again in between keeps its new record and its link.
#[test]
fn cutting_unlisted_phones_never_touches_the_list() {
    let computer = computer();
    let listener = app_listener(&computer).unwrap();
    let (uri, _) = listener.show_code().unwrap();
    let keys = Keys::generate().unwrap();
    let (mut link, _) = Link::pair(&PairCode::parse(&uri).unwrap(), &keys, "Test phone").unwrap();
    let key = store::hex(&keys.public);
    eventually("connected", || listener.connected() == vec![key.clone()]);
    // Removed and paired again by another process before the sweep: nothing changes.
    computer.store.remove(&key).unwrap();
    let again = computer.store.add(&keys.public, "Test phone").unwrap();
    listener.cut_unlisted();
    assert_eq!(computer.store.list().unwrap().into_iter().map(|phone| phone.paired).collect::<Vec<_>>(), [again.paired], "its new record stays");
    assert!(link.call(loomfox_bridge::proto::Request::Companies {}).is_ok(), "and its link");
    // Removed for good: its link goes, and the list isn't written.
    computer.store.remove(&key).unwrap();
    listener.cut_unlisted();
    assert!(listener.connected().is_empty());
    assert!(link.call(loomfox_bridge::proto::Request::Companies {}).is_err());
}

/// A store change that fails leaves the phone listed, and says it wasn't removed, even when
/// the helper is gone too. A key that isn't paired claims nothing.
#[cfg(unix)]
#[test]
fn a_sign_out_the_store_refuses_says_the_phone_stays() {
    use std::os::unix::fs::PermissionsExt;
    let computer = computer();
    let key = Keys::generate().unwrap();
    computer.store.add(&key.public, "Test phone").unwrap();
    let bridge = computer.paths.state.join("bridge");
    let nowhere = control::Client::new(computer.paths.state.join("nowhere.sock"));
    // A folder you can read but not write: the line can't be taken out.
    std::fs::set_permissions(&bridge, std::fs::Permissions::from_mode(0o500)).unwrap();
    let signed = forget::sign_out(&computer.store, &nowhere, &store::hex(&key.public));
    std::fs::set_permissions(&bridge, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(signed.removed.is_err(), "{signed:?}");
    assert_eq!(computer.store.list().unwrap().len(), 1, "still paired");
    assert_eq!(forget::sign_out(&computer.store, &nowhere, &store::hex(&key.public)).removed, Ok(true));
    assert_eq!(forget::sign_out(&computer.store, &nowhere, &store::hex(&key.public)).removed, Ok(false));
}

/// Remove all phones with a helper that hangs: the store is reset first, the helper's service is
/// stopped so no listener keeps the old key, and the next key is new.
#[test]
fn a_hung_helper_is_stopped_by_remove_all_phones() {
    let computer = computer();
    let launchd = Launchd { options: Mutex::new(Some(options(&computer, Arc::default(), Awake::default()))), running: Mutex::new(None), ran: AtomicUsize::new(0), fail: false };
    let unit = mac_unit(&computer);
    helper::install(&unit, &launchd, &computer.paths, Duration::from_secs(5)).unwrap();
    let client = computer.paths.client();
    let (_keys, mut link, before) = pair_through(&client, "Test phone");
    let app = store::Store::new(computer.paths.state.join("bridge"));

    let hung = Hung::new();
    let reset = forget::reset(&app, &hung.client(), || forget::stop(&unit, &launchd, &computer.paths), forget::GONE_WITHIN);
    assert!(matches!(reset.helper, HelperReset::Stopped(_)), "{reset:?}");
    assert_eq!(reset.store, Ok(()));
    assert!(app.list().unwrap().is_empty());
    assert!(!helper::in_use(&computer.paths), "the record says off: the app listens itself");
    eventually("the helper stopped", || client.status().is_err());
    assert!(link.call(loomfox_bridge::proto::Request::Companies {}).is_err(), "its listener went with it");
    assert_ne!(app.mac_key().unwrap().public, before.mac_key, "a new key");
    helper::uninstall(&unit, &launchd, &computer.paths).unwrap();
}

/// No helper socket, and its service won't stop either: the store is reset all the same, the
/// answer says the helper may still hold the old key, and pairing stays off until a helper start
/// finishes the reset.
#[test]
fn remove_all_phones_says_when_the_helper_cant_be_stopped() {
    let computer = computer();
    let keys = Keys::generate().unwrap();
    computer.store.add(&keys.public, "Test phone").unwrap();
    let old = computer.store.mac_key().unwrap().public;
    let nowhere = control::Client::new(computer.paths.state.join("nowhere.sock"));
    let stopped = AtomicBool::new(false);
    let reset = forget::reset(
        &computer.store,
        &nowhere,
        || {
            stopped.store(true, Ordering::SeqCst);
            Err("launchctl disable: Operation not permitted".into())
        },
        Duration::from_millis(300),
    );
    assert!(stopped.load(Ordering::SeqCst), "it tried to stop the service");
    assert!(matches!(&reset.helper, HelperReset::Stuck { stopped, .. } if stopped.contains("not permitted")), "{reset:?}");
    assert_eq!(reset.store, Ok(()));
    assert!(computer.store.listed_anyway().unwrap().is_empty());
    assert!(computer.store.reset_pending(), "pairing stays off");
    assert_eq!(computer.store.list().unwrap_err(), store::TAMPERED);
    // The helper's next start finishes it: nothing holds the listener now.
    let _running = run_helper(&computer);
    helper::wait_ready(&computer.paths, Duration::from_secs(5)).unwrap();
    assert!(!computer.store.reset_pending());
    assert_ne!(computer.store.mac_key().unwrap().public, old);
    // A helper that answers is never stopped.
    let reset = forget::reset(&computer.store, &computer.paths.client(), || panic!("stopped a helper that answered"), Duration::from_millis(300));
    assert_eq!(reset, forget::Reset { store: Ok(()), helper: HelperReset::Done });
}

/// A stop that says it worked while a listener still holds the lock (the helper's process
/// lives on) is not counted as stopped. The store is reset a second time all the same, no phone
/// is left, and pairing stays off: the old listener's code pairs nothing, and nothing else pairs
/// until a reset is done with the lock free.
#[test]
fn a_stop_that_leaves_the_listener_running_is_stuck() {
    let computer = computer();
    let keys = Keys::generate().unwrap();
    computer.store.add(&keys.public, "Test phone").unwrap();
    // The hung helper's listener, still holding phone-listener.lock, with a code shown.
    let still = app_listener(&computer).unwrap();
    let (uri, _) = still.show_code().unwrap();
    let hung = Hung::new();
    let started = Instant::now();
    let reset = forget::reset(&computer.store, &hung.client(), || Ok(()), Duration::from_millis(400));
    assert!(matches!(&reset.helper, HelperReset::Stuck { asked: control::Unanswered::NoAnswer(_), stopped } if stopped.contains("still holds")), "{reset:?}");
    assert_eq!(reset.store, Ok(()), "no phone is left");
    assert!(started.elapsed() >= Duration::from_millis(400), "it waited for the lock");
    assert!(computer.store.listed_anyway().unwrap().is_empty());
    assert!(computer.store.reset_pending());
    // Pairing is refused: through the old listener's code, and anywhere else.
    assert!(Link::pair(&PairCode::parse(&uri).unwrap(), &Keys::generate().unwrap(), "Late phone").is_err());
    assert!(computer.store.listed_anyway().unwrap().is_empty(), "the old listener paired nothing");
    assert!(computer.store.add(&Keys::generate().unwrap().public, "Other phone").is_err());
    // Not finished while it holds the lock; the second Remove all phones (the helper is off now,
    // so the app resets alone) doesn't take the mark away either.
    assert_eq!(forget::finish_reset(&computer.store), Some(Err(forget::STILL_LISTENING.into())));
    assert_eq!(forget::reset_alone(&computer.store), Err(forget::STILL_LISTENING.into()));
    assert!(computer.store.reset_pending());
    // Once it lets go, the next start finishes it, and pairing works again.
    drop(still);
    assert_eq!(forget::finish_reset(&computer.store), Some(Ok(())));
    assert!(!computer.store.reset_pending());
    assert_eq!(forget::finish_reset(&computer.store), None, "nothing left to finish");
    let listener = app_listener(&computer).unwrap();
    let (uri, _) = listener.show_code().unwrap();
    let phone = Keys::generate().unwrap();
    let _link = Link::pair(&PairCode::parse(&uri).unwrap(), &phone, "New phone").unwrap();
    assert_eq!(computer.store.list().unwrap().iter().map(|phone| phone.key.clone()).collect::<Vec<_>>(), vec![store::hex(&phone.public)]);
    drop(listener);
    // And a stop counts once nothing holds the lock.
    let reset = forget::reset(&computer.store, &hung.client(), || Ok(()), Duration::from_secs(2));
    assert!(matches!(reset.helper, HelperReset::Stopped(control::Unanswered::NoAnswer(_))), "{reset:?}");
    assert_eq!(reset.store, Ok(()));
    assert!(!computer.store.reset_pending());
}

/// A listener started before another process's Remove all phones still has the old key and its
/// code: the reset generation moved on disk, so the phone it pairs is never kept.
#[test]
fn a_listener_from_before_another_processs_reset_pairs_nothing() {
    let computer = computer();
    let old = app_listener(&computer).unwrap();
    let (uri, _) = old.show_code().unwrap();
    // Another process: a store of its own on the same files.
    store::Store::new(computer.store.dir().unwrap().to_path_buf()).reset().unwrap();
    assert!(!computer.store.reset_pending());
    assert!(Link::pair(&PairCode::parse(&uri).unwrap(), &Keys::generate().unwrap(), "Late phone").is_err());
    assert!(computer.store.list().unwrap().is_empty());
    assert!(!computer.store.dir().unwrap().join("mac_key").exists(), "not even a new key is written");
}

/// A helper that answers Remove all phones with an error is stopped too, and the answer says
/// it answered (not that it was silent).
#[test]
fn a_helper_that_fails_remove_all_phones_is_stopped_and_said_to_have_failed() {
    let computer = computer();
    let failing = short_tmp();
    let socket = failing.path().join("failing.sock");
    let listener = loomfox_host::local_socket::listen(&socket, || Ok(())).unwrap();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut line = String::new();
            let _ = std::io::BufRead::read_line(&mut std::io::BufReader::new(&stream), &mut line);
            let _ = std::io::Write::write_all(&mut stream, b"{\"error\":\"disk full\"}\n");
        }
    });
    let reset = forget::reset(&computer.store, &control::Client::new(&socket), || Ok(()), Duration::from_secs(2));
    assert_eq!(reset.helper, HelperReset::Stopped(control::Unanswered::Failed("disk full".into())));
}

/// The strict stop used for a helper that has to be gone: a bootout that fails is an error,
/// where turning the helper off in Settings lets it pass.
#[test]
fn the_strict_stop_needs_its_bootout_to_work() {
    let computer = computer();
    let unit = mac_unit(&computer);
    helper::write_record(&computer.paths, &helper::Record { on: true, program: unit.program.to_string_lossy().into_owned(), installed: String::new() }).unwrap();
    struct NoBootout;
    impl Runner for NoBootout {
        fn run(&self, _program: &str, args: &[String]) -> Result<Ran, String> {
            Ok(Ran { ok: args[0] != "bootout", out: if args[0] == "bootout" { "Boot-out failed: 5: Input/output error".into() } else { String::new() } })
        }
    }
    let error = forget::stop(&unit, &NoBootout, &computer.paths).unwrap_err();
    assert!(error.contains("bootout"), "{error}");
    assert!(!helper::in_use(&computer.paths), "the record says off first");
    helper::write_record(&computer.paths, &helper::Record { on: true, program: unit.program.to_string_lossy().into_owned(), installed: String::new() }).unwrap();
    assert!(helper::set_on(&unit, &NoBootout, &computer.paths, false, Duration::from_secs(1)).is_ok());
    helper::remove_record(&computer.paths).unwrap();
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
