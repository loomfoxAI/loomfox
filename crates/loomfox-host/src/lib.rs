//! The session host: one background process per user that owns the session tabs' PTYs, so a
//! tab's program keeps running when the app quits or updates, and the next app shows it again.
//!
//! `loomfox session-host` listens on `host.sock` in [`dir`] (`LOOMFOX_HOST_DIR`, else
//! `~/Library/Application Support/Loomfox`): the folder is 0700, the socket 0600, and a client
//! whose user id isn't ours is dropped. `host.lock` (flock) keeps it to one host, `host.pid`
//! names it and `host.log` takes its errors. It keeps each session's last 2 MB of output, and
//! leaves when no program runs and no app has been connected for 10 minutes.
//!
//! The app ([`client`]) lists the sessions when it starts and shows each in a tab again: the
//! host replays the saved output into the tab's screen, then streams new output. The host
//! parses nothing; it moves bytes. Each session carries the app's description of its tab
//! (`meta`: kind, agent, fox, title, session file) and the host appends the exit line to the
//! session file when the program ends.
//!
//! Frames are `u32 length | u8 kind | u64 session id | body`, the body JSON or raw bytes; the
//! first exchange is `Hello`/`Welcome` with [`VERSION`].

pub mod browser;
pub mod simulator;
pub mod client;
pub mod actions;
pub mod agent_launch;
pub mod decided;
pub mod launch;
mod keep;
pub mod recover;
pub mod server;
pub mod settle;
pub mod shims;
pub mod summon;
mod transport;

/// Folders and files for this user alone: what host.sock's folder gets, for others (the phone
/// bridge's key files) to use too.
pub mod private_files {
    pub use crate::transport::{only_this_user, open_plain, open_private, own_folder, prepare_dir, replace, sync_dir};
}

/// A socket for this user alone, as host.sock is: in a folder only the user can open, with
/// each peer's user checked. The phone helper's control socket uses it too.
pub mod local_socket {
    pub use crate::transport::{Listener, Stream, connect, detach, listen, same_user, try_lock};
}
pub mod upgrade;
pub mod wake;

use std::io::{self, Read, Write};
use std::path::PathBuf;

use loomfox_term::GridSize;
use serde_json::{Value, json};

/// The protocol version. A new app may meet an older host after an update: change this only
/// with a fallback for the older one.
pub const VERSION: u64 = 1;
/// The build this program is (`0.1.3+eb2bf9b`, see build.rs), said next to [`VERSION`] in
/// `Hello` and `Welcome`: an app meeting a host of another build marks it stale, not broken, and
/// swaps it at a quiet moment.
pub const BUILD: &str = env!("LOOMFOX_BUILD_ID");

/// The build a host says it is: [`BUILD`], or `LOOMFOX_HOST_BUILD` for tests standing in for
/// another build (empty: none, as hosts from before builds were in the handshake).
pub fn host_build() -> Option<String> {
    match std::env::var("LOOMFOX_HOST_BUILD") {
        Ok(build) if build.is_empty() => None,
        Ok(build) => Some(build),
        Err(_) => Some(BUILD.to_string()),
    }
}

/// Output kept per session for replay.
pub const RING: usize = 2 << 20;
const MAX_FRAME: usize = RING + (1 << 20);

/// Frame kinds.
pub mod kind {
    pub const HELLO: u8 = 1;
    pub const LIST: u8 = 2;
    pub const SPAWN: u8 = 3;
    pub const ATTACH: u8 = 4;
    pub const INPUT: u8 = 5;
    pub const RESIZE: u8 = 6;
    pub const KILL: u8 = 7;
    /// This app becomes the one whose input reaches the session (it was typed into).
    pub const TAKE: u8 = 8;
    /// Input `loomfox` types in for an agent (mail): taken like `TAKE` + `INPUT`, but not counted
    /// as a person typing. Sent only to a host that reports `input_idle_ms`, which knows it.
    pub const INJECT: u8 = 9;
    /// Which session is the caller in? Told from the process at the other end of the socket
    /// (its pid, its parents, its `setsid` session), never from what it says. Answered with
    /// `IDENTITY`. Only to a host whose `WELCOME` says `identity`.
    pub const WHOAMI: u8 = 10;
    /// Keep a record the caller wrote (`{"channel": dir, "post": {...}}`), when it is the
    /// caller's own: answered with `KEPT` (`{"ok": bool, "why": …}`).
    pub const KEEP: u8 = 11;
    /// Start (or resume) a bot's run for the caller's session (`{"op": "start", …}` or
    /// `{"op": "resume_for_mail", …}`, [`crate::summon::run_wake`]): the host builds the run
    /// from the bot's own settings; the caller says only what it is for. Answered with `WOKEN`.
    pub const WAKE: u8 = 12;

    pub const WELCOME: u8 = 101;
    pub const SESSIONS: u8 = 102;
    pub const SPAWNED: u8 = 103;
    pub const REPLAY: u8 = 104;
    pub const OUTPUT: u8 = 105;
    pub const EXITED: u8 = 106;
    pub const IDENTITY: u8 = 107;
    pub const KEPT: u8 = 108;
    pub const WOKEN: u8 = 109;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub id: u64,
    pub body: Vec<u8>,
}

impl Frame {
    pub fn new(kind: u8, id: u64, body: Vec<u8>) -> Self {
        Self { kind, id, body }
    }

    pub fn json(kind: u8, id: u64, value: &Value) -> Self {
        Self::new(kind, id, value.to_string().into_bytes())
    }

    pub fn value(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let mut bytes = Vec::with_capacity(13 + self.body.len());
        bytes.extend_from_slice(&((9 + self.body.len()) as u32).to_be_bytes());
        bytes.push(self.kind);
        bytes.extend_from_slice(&self.id.to_be_bytes());
        bytes.extend_from_slice(&self.body);
        out.write_all(&bytes)
    }

    /// The next frame, or `None` at the end of the stream.
    pub fn read(input: &mut impl Read) -> io::Result<Option<Self>> {
        let mut len = [0; 4];
        match input.read_exact(&mut len) {
            Ok(()) => {},
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        }
        let len = u32::from_be_bytes(len) as usize;
        if !(9..=MAX_FRAME).contains(&len) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("bad frame length {len}")));
        }
        let mut rest = vec![0; len];
        input.read_exact(&mut rest)?;
        let id = u64::from_be_bytes(rest[1..9].try_into().unwrap_or_default());
        Ok(Some(Self { kind: rest[0], id, body: rest[9..].to_vec() }))
    }
}

/// What the host knows about a session.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub id: u64,
    pub pid: u32,
    pub program: String,
    pub size: GridSize,
    /// `None` while running; `Some(code)` once exited (`code` is `None` after a signal).
    pub exited: Option<Option<i32>>,
    /// The app's description of the tab.
    pub meta: Value,
    /// How long since someone last typed into it, in ms: keystrokes and pastes, including
    /// `loomfox agent send`, but not the terminal's own answers or mail typed in with `INJECT`.
    /// None from a host too old to say.
    pub input_idle_ms: Option<u64>,
    /// When someone last typed into it, in ms since the Unix epoch; `Some(0)` if nobody has.
    /// Compared with the agent's last turn end: typing after it is a draft not yet sent. None
    /// from a host too old to say.
    pub last_input_ms: Option<u64>,
    /// Whether something typed may still be at its prompt, not sent, whenever it was typed. None
    /// from a host too old to say.
    pub draft: Option<bool>,
    /// When someone last sent what they typed (Enter), as [`Self::last_input_ms`] says when.
    pub sent_ms: Option<u64>,
    /// At its agent's folder-trust prompt, which only you answer: nothing Loomfox sends is typed
    /// in until then (`INJECT` is held, and callers check this first).
    pub at_trust: bool,
}

impl Info {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "pid": self.pid,
            "program": self.program,
            "size": size_json(self.size),
            "exited": self.exited.map(|code| json!({ "code": code })),
            "meta": self.meta,
            "input_idle_ms": self.input_idle_ms,
            "last_input_ms": self.last_input_ms,
            "draft": self.draft,
            "sent_ms": self.sent_ms,
            "at_trust": self.at_trust,
        })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let exited = match &value["exited"] {
            Value::Null => None,
            exit => Some(exit["code"].as_i64().map(|code| code as i32)),
        };
        Some(Self {
            id: value["id"].as_u64()?,
            pid: value["pid"].as_u64()? as u32,
            program: value["program"].as_str()?.to_string(),
            size: size_from(&value["size"])?,
            exited,
            meta: value["meta"].clone(),
            input_idle_ms: value["input_idle_ms"].as_u64(),
            last_input_ms: value["last_input_ms"].as_u64(),
            draft: value["draft"].as_bool(),
            sent_ms: value["sent_ms"].as_u64(),
            at_trust: value["at_trust"].as_bool().unwrap_or(false),
        })
    }
}

pub fn size_json(size: GridSize) -> Value {
    json!({ "cols": size.cols, "rows": size.rows, "cell_width": size.cell_width, "cell_height": size.cell_height })
}

pub fn size_from(value: &Value) -> Option<GridSize> {
    let field = |key: &str| value[key].as_u64().and_then(|n| u16::try_from(n).ok());
    Some(GridSize {
        cols: field("cols")?.max(1),
        rows: field("rows")?.max(1),
        cell_width: field("cell_width")?,
        cell_height: field("cell_height")?,
    })
}

/// Where the host keeps its socket: `LOOMFOX_HOST_DIR`, else the app's state folder
/// ([`loomfox_core::platform::trusted_state_dir`]: `~/Library/Application Support/Loomfox`,
/// `%LOCALAPPDATA%\\Loomfox` on Windows).
pub fn dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("LOOMFOX_HOST_DIR").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    loomfox_core::platform::trusted_state_dir()
}

/// Whether `loomfox session-host` may serve `dir`, and whether it vouches there (keeps what
/// sessions write as their own, writes Loomfox's notes): never inside a Loomfox session, nor
/// where who started it can't be told (the kernel's chain of its parents can't all be read).
///
/// A release build vouches only when a Loomfox program started it on purpose ([`proven`]: the
/// one-time ticket its starter issued, [`loomfox_core::host_start`], and a starter still running
/// that runs this very program), and only for the app's own state folder
/// ([`loomfox_core::platform::trusted_state_dir`]) when it is the one the system names
/// ([`loomfox_core::platform::is_system_state_dir`]). Debug builds (tests, which run hosts on
/// folders of their own) always vouch, unless told to keep the release rules
/// ([`release_rules`]). On Windows, where no parents are read, the folder decides.
pub fn may_serve(dir: &std::path::Path) -> Result<bool, &'static str> {
    // First, while what started it still runs.
    let release = release_rules();
    let proven = !release || proven();
    if !cfg!(windows) {
        // Started apart from the program that started it, which may still be ending: its chain
        // reads once that program is gone.
        let mut under = loomfox_core::platform::under_a_session_host();
        for _ in 0..40 {
            if under.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            under = loomfox_core::platform::under_a_session_host();
        }
        match under {
            Some(false) => {},
            Some(true) => return Err("refused inside a Loomfox session"),
            None => return Err("refused: what started it can't be told"),
        }
    }
    if !release {
        return Ok(true);
    }
    let system = loomfox_core::platform::is_system_state_dir();
    let vouching = system && vouches(dir, loomfox_core::platform::trusted_state_dir().as_deref(), proven);
    if !vouching {
        // In `host.log`: why what it keeps counts for nothing.
        eprintln!(
            "loomfox session-host: keeps nothing that counts: {}",
            if !proven {
                "no Loomfox program started it with a ticket of its own"
            } else if !system {
                "its state folder is not the one the system names"
            } else {
                "this is not the app's own state folder"
            }
        );
    }
    Ok(vouching)
}

/// Whether a host starts and vouches by the rules of a release build ([`may_serve`],
/// [`client::start_host`]): always in one; in a debug build only with `LOOMFOX_RELEASE_RULES`
/// set, so tests can run them on folders of their own.
pub fn release_rules() -> bool {
    !cfg!(debug_assertions) || std::env::var_os("LOOMFOX_RELEASE_RULES").is_some_and(|on| !on.is_empty())
}

/// Whether a host serving `served` vouches there: only `proven` ([`may_serve`]), and only for
/// the state folder `state`, both as their real paths.
pub fn vouches(served: &std::path::Path, state: Option<&std::path::Path>, proven: bool) -> bool {
    let real = |path: &std::path::Path| std::fs::canonicalize(path).ok();
    proven && state.and_then(real).is_some_and(|state| Some(state) == real(served))
}

/// Whether this host was started on purpose by a Loomfox program: it was handed a ticket that
/// program issued ([`loomfox_core::host_start::redeem`]), on a standard input that is no
/// terminal, and what started it still runs and runs this very file (never by its name). A host
/// whose starter is gone (it was left to the system's first process) is not.
#[cfg(unix)]
fn proven() -> bool {
    use std::io::Read;
    let Some(state) = loomfox_core::platform::trusted_state_dir() else { return false };
    if std::env::var_os(loomfox_core::host_start::VAR).is_none() || unsafe { libc::isatty(0) } == 1 {
        return false;
    }
    let mut ticket = String::new();
    if std::io::stdin().lock().take(loomfox_core::host_start::MAX_LEN).read_to_string(&mut ticket).is_err() {
        return false;
    }
    // In `host.log`: it was handed one.
    eprintln!("loomfox session-host: handed a start ticket");
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() } as u32;
    // The ticket is spent either way; it counts only from a starter that runs this very file
    // and may start a host that vouches, as it checked itself.
    let redeemed = loomfox_core::host_start::redeem(&state, &ticket);
    let starter = parent > 1 && std::env::current_exe().is_ok_and(|exe| loomfox_core::platform::runs_file(parent, &exe)) && loomfox_core::platform::may_start_vouching(parent);
    redeemed && starter
}

#[cfg(not(unix))]
fn proven() -> bool {
    true
}

/// The Loomfox folder whose runs a starting host settles: `LOOMFOX_ROOT`, else `~/loomfox`.
pub fn data_root() -> Option<PathBuf> {
    std::env::var_os("LOOMFOX_ROOT").filter(|root| !root.is_empty()).map(PathBuf::from).or_else(loomfox_core::Loomfox::default_root)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host vouches only when it was started on purpose, and only for the state folder, as
    /// their real paths.
    #[test]
    fn a_host_vouches_only_proven_and_only_on_the_state_folder() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let other = dir.path().join("other");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        assert!(vouches(&state, Some(&state), true));
        assert!(vouches(&state.join("../state"), Some(&state), true));
        assert!(!vouches(&state, Some(&state), false), "started by no Loomfox program, or its starter is gone");
        assert!(!vouches(&other, Some(&state), true), "a folder of a bot's choosing");
        assert!(!vouches(&state, None, true));
        assert!(!vouches(&dir.path().join("missing"), Some(&dir.path().join("missing")), true));
    }

    #[test]
    fn frames_round_trip() {
        let frames = [
            Frame::json(kind::HELLO, 0, &json!({ "version": VERSION })),
            Frame::new(kind::INPUT, 7, b"ls\r".to_vec()),
            Frame::new(kind::OUTPUT, u64::MAX, Vec::new()),
        ];
        let mut bytes = Vec::new();
        for frame in &frames {
            frame.write(&mut bytes).unwrap();
        }
        let mut input = bytes.as_slice();
        for frame in &frames {
            assert_eq!(Frame::read(&mut input).unwrap().as_ref(), Some(frame));
        }
        assert_eq!(Frame::read(&mut input).unwrap(), None);
        // A length beyond the limit is refused rather than allocated.
        let mut huge = Vec::new();
        huge.extend_from_slice(&u32::MAX.to_be_bytes());
        assert!(Frame::read(&mut huge.as_slice()).is_err());
    }

    #[test]
    fn info_round_trips() {
        let info = Info {
            id: 3,
            pid: 4242,
            program: "zsh".into(),
            size: GridSize { cols: 120, rows: 40, cell_width: 8, cell_height: 18 },
            exited: Some(None),
            meta: json!({ "launch": "shell", "fox": "ren" }),
            input_idle_ms: Some(1500),
            last_input_ms: Some(1_765_000_000_000),
            draft: Some(true),
            sent_ms: Some(1_764_000_000_000),
            at_trust: false,
        };
        // An older host says nothing: unknown, never "idle".
        let mut old = info.to_json();
        old.as_object_mut().unwrap().remove("input_idle_ms");
        old.as_object_mut().unwrap().remove("last_input_ms");
        old.as_object_mut().unwrap().remove("draft");
        assert_eq!(Info::from_json(&old).unwrap().draft, None);
        assert_eq!(Info::from_json(&old).unwrap().input_idle_ms, None);
        assert_eq!(Info::from_json(&old).unwrap().last_input_ms, None);
        assert_eq!(Info::from_json(&info.to_json()), Some(info.clone()));
        let running = Info { exited: None, ..info.clone() };
        assert_eq!(Info::from_json(&running.to_json()), Some(running));
        let exited = Info { exited: Some(Some(2)), ..info };
        assert_eq!(Info::from_json(&exited.to_json()), Some(exited));
    }

    // The host on a thread of this process, running cmd.exe in a ConPTY.
    #[cfg(windows)]
    mod live_windows {
        use std::path::{Path, PathBuf};
        use std::time::{Duration, Instant};

        use loomfox_term::{SpawnSpec, Terminal};

        use super::*;
        use crate::client::Host;
        use crate::server;

        fn host() -> (tempfile::TempDir, PathBuf) {
            let dir = tempfile::Builder::new().prefix("lfh").tempdir().unwrap();
            let path = dir.path().join("h");
            let run = path.clone();
            std::thread::spawn(move || server::run(&run).unwrap());
            let socket = path.join("host.sock");
            let deadline = Instant::now() + Duration::from_secs(10);
            while !socket.exists() {
                assert!(Instant::now() < deadline, "the host never listened");
                std::thread::sleep(Duration::from_millis(10));
            }
            (dir, path)
        }

        fn cmd(args: &[&str]) -> SpawnSpec {
            SpawnSpec {
                program: "cmd.exe".into(),
                args: args.iter().map(|arg| arg.to_string()).collect(),
                cwd: std::env::temp_dir(),
                ..Default::default()
            }
        }

        fn wait_for(what: &str, done: impl Fn() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !done() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn screen(terminal: &Terminal) -> String {
            terminal.snapshot().text()
        }

        fn exited(host: &Host, id: u64) -> Option<Option<i32>> {
            host.list().unwrap().into_iter().find(|session| session.id == id).and_then(|session| session.exited)
        }

        fn connect(dir: &Path) -> std::sync::Arc<Host> {
            Host::connect(dir).unwrap()
        }

        #[test]
        fn a_program_runs_in_a_conpty_and_its_exit_is_seen() {
            let (_tmp, dir) = host();
            let app = connect(&dir);
            let (terminal, info) = app.spawn(&cmd(&["/c", "echo loomfox-hi"]), GridSize::default(), json!({})).unwrap();
            assert!(info.pid > 0);
            wait_for("its output", || screen(&terminal).contains("loomfox-hi"));
            wait_for("its exit", || exited(&app, info.id).is_some());
            assert_eq!(exited(&app, info.id), Some(Some(0)));
        }

        /// The last thing a program prints reaches the app before its exit does (the app
        /// drops output that comes after).
        #[test]
        fn a_programs_last_output_arrives_before_its_exit() {
            let (_tmp, dir) = host();
            let app = connect(&dir);
            for round in 0..3 {
                let (mut terminal, info) =
                    app.spawn(&cmd(&["/c", "echo loomfox-last"]), GridSize::default(), json!({})).unwrap();
                // The terminal takes in what the host sent, in order, as it is polled.
                let deadline = Instant::now() + Duration::from_secs(15);
                while terminal.exit().is_none() {
                    assert!(
                        Instant::now() < deadline,
                        "round {round}: no exit after 15s; the host lists it as {:?}; screen: {:?}",
                        exited(&app, info.id),
                        screen(&terminal)
                    );
                    terminal.poll();
                    std::thread::sleep(Duration::from_millis(20));
                }
                assert_eq!(terminal.exit(), Some(Some(0)));
                assert!(screen(&terminal).contains("loomfox-last"), "round {round}: {:?}", screen(&terminal));
            }
        }

        #[test]
        fn typing_reaches_the_program_and_closing_the_tab_ends_it() {
            let (_tmp, dir) = host();
            let app = connect(&dir);
            let (terminal, info) = app.spawn(&cmd(&["/q", "/k", "prompt $g"]), GridSize::default(), json!({})).unwrap();
            terminal.write(b"echo got-%OS%\r".to_vec());
            wait_for("the typed line", || screen(&terminal).contains("got-Windows_NT"));
            // A second app sees the same session, replayed.
            let other = connect(&dir);
            let watching = other.attach(&info).unwrap();
            wait_for("the replay", || screen(&watching).contains("got-Windows_NT"));
            terminal.kill();
            wait_for("the session to go", || app.list().unwrap().iter().all(|session| session.id != info.id));
        }
    }

    // The host on a thread of this process, running /bin/sh.
    #[cfg(unix)]
    mod live {
        use std::os::unix::fs::PermissionsExt;
        use std::path::{Path, PathBuf};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use loomfox_term::{SpawnSpec, Terminal};

        use super::*;
        use crate::client::Host;
        use crate::server;

        /// The two flood tests hold this for writing and every other live test for reading: the
        /// lanes share one gate per process, so a flood in one test would hold up the others'
        /// reads and make their timings measure the flood instead of what they test.
        static FLOODS: std::sync::RwLock<()> = std::sync::RwLock::new(());

        enum Turn {
            Shared(#[allow(dead_code)] std::sync::RwLockReadGuard<'static, ()>),
            Alone(#[allow(dead_code)] std::sync::RwLockWriteGuard<'static, ()>),
        }

        /// A test's host folder, plus its turn among the live tests.
        struct Live {
            dir: tempfile::TempDir,
            _turn: Turn,
        }

        impl Live {
            fn path(&self) -> &Path {
                self.dir.path()
            }
        }

        /// A host running on a thread of this test process, in a short temporary folder (socket
        /// paths are limited to 104 bytes).
        fn host() -> (Live, PathBuf) {
            let turn = Turn::Shared(FLOODS.read().unwrap_or_else(|poisoned| poisoned.into_inner()));
            start(turn)
        }

        /// A host for a test that floods every lane, run while no other live test is.
        fn flood_host() -> (Live, PathBuf) {
            let turn = Turn::Alone(FLOODS.write().unwrap_or_else(|poisoned| poisoned.into_inner()));
            start(turn)
        }

        fn start(turn: Turn) -> (Live, PathBuf) {
            let dir = tempfile::Builder::new().prefix("lfh").tempdir_in("/tmp").unwrap();
            let path = dir.path().join("h");
            let run = path.clone();
            std::thread::spawn(move || server::run(&run).unwrap());
            let socket = path.join("host.sock");
            let deadline = Instant::now() + Duration::from_secs(5);
            while !socket.exists() {
                assert!(Instant::now() < deadline, "the host never listened");
                std::thread::sleep(Duration::from_millis(10));
            }
            (Live { dir, _turn: turn }, path)
        }

        fn sh(script: &str, meta: Value) -> (SpawnSpec, Value) {
            let spec = SpawnSpec {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
                cwd: std::env::temp_dir(),
                ..Default::default()
            };
            (spec, meta)
        }

        fn wait_for(what: &str, done: impl Fn() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(30);
            while !done() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn screen(terminal: &Terminal) -> String {
            terminal.snapshot().text()
        }

        fn alive(pid: u32) -> bool {
            // SAFETY: signal 0 only checks that the process exists.
            unsafe { libc::kill(pid as i32, 0) == 0 }
        }

        fn connect(dir: &Path) -> Arc<Host> {
            Host::connect(dir).unwrap()
        }

        #[test]
        fn the_socket_is_ours_alone() {
            let (_tmp, dir) = host();
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&dir.join("host.sock")), 0o600);
            let pid = std::fs::read_to_string(dir.join("host.pid")).unwrap();
            assert_eq!(pid.trim(), std::process::id().to_string());
            // A second host on the same folder steps aside rather than taking the socket.
            server::run(&dir).unwrap();
            assert!(dir.join("host.sock").exists());
            assert_eq!(connect(&dir).host_pid, std::process::id());
        }

        /// A task merged (its worktree removed) while its agent still ran: settle ends that
        /// program "folder gone", never "closed", and forgets it in the host. Its file keeps its
        /// last state (Done) for the row the app keeps until you press Close.
        #[test]
        fn settle_ends_a_program_whose_folder_went_without_closing_it() {
            let (tmp, dir) = host();
            let app = connect(&dir);
            let worktree = tmp.path().join("wt");
            std::fs::create_dir_all(&worktree).unwrap();
            let file = tmp.path().join("session.jsonl");
            let lines = [
                json!({"ts": "2026-12-16T10:15:00Z", "event": "start", "session": "s1", "agent": "claude", "worktree": worktree.to_string_lossy()}),
                json!({"ts": "2026-12-16T10:20:00Z", "event": "status", "status": "ready", "detail": "Stop"}),
            ];
            std::fs::write(&file, lines.iter().map(|line| format!("{line}\n")).collect::<String>()).unwrap();
            let meta = json!({"session": file.to_string_lossy(), "worktree": worktree.to_string_lossy()});
            let (spec, meta) = sh("sleep 30", meta);
            let (_terminal, info) = app.spawn(&spec, GridSize::default(), meta).unwrap();
            let listed = app.list().unwrap();
            assert_eq!(settle::settle(&app, listed).len(), 1, "its folder is there: it stands");

            std::fs::remove_dir_all(&worktree).unwrap();
            let listed = app.list().unwrap();
            assert!(settle::settle(&app, listed).is_empty());
            wait_for("the host to forget it", || app.list().unwrap().iter().all(|session| session.id != info.id));
            // The host writes its own word on the kill just after it forgets the session.
            let until = std::time::Instant::now() + Duration::from_secs(1);
            while std::time::Instant::now() < until {
                assert!(!loomfox_core::usage::closed_by_you(&file), "{}", std::fs::read_to_string(&file).unwrap());
                std::thread::sleep(Duration::from_millis(20));
            }
            let session = loomfox_core::usage::read_session(&file, "").unwrap();
            assert!(session.exited && !session.closed);
            assert_eq!(session.exit_how.as_deref(), Some("folder_gone"));
            assert_eq!(session.status.as_deref(), Some("ready"), "its last state stays");
        }

        #[test]
        fn typing_counts_as_someone_at_the_keys_and_mail_typed_in_does_not() {
            let (_tmp, dir) = host();
            let app = connect(&dir);
            let (spec, meta) = sh("while read line; do echo got-$line; done", json!({}));
            let (terminal, info) = app.spawn(&spec, GridSize::default(), meta).unwrap();
            let idle = |host: &Arc<Host>| host.list().unwrap().into_iter().find(|s| s.id == info.id).unwrap().input_idle_ms;
            std::thread::sleep(Duration::from_millis(300));
            assert!(idle(&app).unwrap() >= 250, "a fresh session has had nobody typing");
            let typed_at = |host: &Arc<Host>| host.list().unwrap().into_iter().find(|s| s.id == info.id).unwrap().last_input_ms;
            assert_eq!(typed_at(&app), Some(0));

            // Mail typed in by `loomfox` reaches the program without counting as typing.
            let other = connect(&dir);
            let _watching = other.attach(&info).unwrap();
            other.inject(info.id, b"mail\r").unwrap();
            wait_for("the injected line", || screen(&terminal).contains("got-mail"));
            assert!(idle(&app).unwrap() >= 250);
            assert_eq!(typed_at(&app), Some(0));

            // A person typing in the app resets it.
            terminal.write(b"me\r".to_vec());
            wait_for("the typed line", || screen(&terminal).contains("got-me"));
            assert!(u128::from(idle(&app).unwrap()) < crate::wake::QUIET_FOR.as_millis());
            let typed_at = app.list().unwrap().into_iter().find(|s| s.id == info.id).unwrap().last_input_ms.unwrap();
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
            assert!(typed_at > 0 && now - typed_at < 5_000, "the host says when the typing was");
            terminal.kill();
        }

        #[test]
        fn a_new_app_gets_the_session_back_with_its_output() {
            let (_tmp, dir) = host();
            let first = connect(&dir);
            let (spec, meta) = sh("echo before-$$; read line; echo got-$line; sleep 30", json!({ "fox": "ren" }));
            let (terminal, info) = first.spawn(&spec, GridSize::default(), meta).unwrap();
            assert!(info.pid > 0 && terminal.pid() == info.pid);
            wait_for("first output", || screen(&terminal).contains("before-"));
            // The app goes away (quit or update): the program keeps running.
            drop(terminal);
            first.close();
            std::thread::sleep(Duration::from_millis(100));
            assert!(alive(info.pid));

            let second = connect(&dir);
            let sessions = second.list().unwrap();
            assert_eq!(sessions.len(), 1);
            assert_eq!(sessions[0].pid, info.pid);
            assert_eq!(sessions[0].meta, json!({ "fox": "ren" }));
            let terminal = second.attach(&sessions[0]).unwrap();
            wait_for("replayed output", || screen(&terminal).contains(&format!("before-{}", info.pid)));
            // Input reaches the same program.
            terminal.write(b"again\r".to_vec());
            wait_for("the answer", || screen(&terminal).contains("got-again"));
            terminal.kill();
        }

        #[test]
        fn closing_a_window_leaves_its_sessions_running_for_the_next_one() {
            let (tmp, dir) = host();
            let record = tmp.path().join("session.jsonl");
            let app = connect(&dir);
            let (spec, meta) =
                sh("echo first; read line; echo got-$line; sleep 30", json!({ "session": record.to_string_lossy() }));
            let (terminal, info) = app.spawn(&spec, GridSize::default(), meta).unwrap();
            wait_for("first output", || screen(&terminal).contains("first"));
            // The window's tabs go away while the app (and its connection) stays.
            drop(terminal);
            std::thread::sleep(Duration::from_millis(200));
            assert!(alive(info.pid));
            let sessions = app.list().unwrap();
            assert_eq!((sessions.len(), sessions[0].exited), (1, None));
            assert!(!std::fs::read_to_string(&record).unwrap_or_default().contains(r#""event":"exit""#));
            // A new window in the same app attaches again and talks to the same program.
            let terminal = app.attach(&sessions[0]).unwrap();
            wait_for("replayed output", || screen(&terminal).contains("first"));
            terminal.write(b"back\r".to_vec());
            wait_for("the answer", || screen(&terminal).contains("got-back"));
            terminal.kill();
        }

        #[test]
        fn only_the_app_last_typed_into_answers_the_program() {
            let (_tmp, dir) = host();
            let first = connect(&dir);
            let (spec, meta) = sh("while read line; do echo got-$line; done", json!({}));
            let (one, info) = first.spawn(&spec, GridSize::default(), meta).unwrap();
            let second = connect(&dir);
            let two = second.attach(&second.list().unwrap()[0]).unwrap();
            // The attach goes out on the second app's own connection: once it answers a list,
            // the host has taken the attach that came before it on that connection.
            second.list().unwrap();
            // The second app attached last: the first only watches, and its stray input (say,
            // an answer to a query) is dropped.
            first.send_input_for_test(info.id, b"stray\r");
            two.write(b"second\r".to_vec());
            wait_for("the second app's line", || screen(&one).contains("got-second"));
            assert!(!screen(&two).contains("got-stray"));
            // Typing into the first app makes it the one that answers.
            one.write(b"first\r".to_vec());
            wait_for("the first app's line", || screen(&two).contains("got-first"));
            one.kill();
        }

        #[test]
        fn killing_a_session_ends_it_and_records_the_exit() {
            let (tmp, dir) = host();
            let record = tmp.path().join("session.jsonl");
            // Its launch wrote the start line.
            std::fs::write(&record, "{\"ts\":\"t\",\"event\":\"start\"}\n").unwrap();
            let app = connect(&dir);
            let (spec, meta) = sh("sleep 30", json!({ "session": record.to_string_lossy() }));
            let (terminal, info) = app.spawn(&spec, GridSize::default(), meta).unwrap();
            assert!(alive(info.pid));
            terminal.kill();
            wait_for("the program to end", || !alive(info.pid));
            wait_for("the session to be forgotten", || app.list().unwrap().is_empty());
            let lines = std::fs::read_to_string(&record).unwrap();
            assert!(lines.contains(r#""event":"exit""#) && lines.contains(r#""code":null"#), "{lines}");
            // Closed, not crashed: the line says so, once.
            assert!(lines.contains(r#""how":"closed""#), "{lines}");
            assert_eq!(lines.matches(r#""event":"exit""#).count(), 1, "{lines}");
        }

        #[test]
        fn the_host_records_how_a_program_exited() {
            let (tmp, dir) = host();
            let record = tmp.path().join("session.jsonl");
            std::fs::write(&record, "{\"ts\":\"t\",\"event\":\"start\"}\n").unwrap();
            let app = connect(&dir);
            let (spec, meta) = sh("echo bye; exit 3", json!({ "session": record.to_string_lossy() }));
            let (mut terminal, _) = app.spawn(&spec, GridSize::default(), meta).unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while terminal.exit().is_none() {
                assert!(Instant::now() < deadline, "timed out waiting for the exit");
                terminal.poll();
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(terminal.exit(), Some(Some(3)));
            assert!(screen(&terminal).contains("bye"));
            wait_for("the exit line", || {
                std::fs::read_to_string(&record).is_ok_and(|text| text.contains(r#""code":3"#))
            });
            // The exited session stays listed (for an app that wasn't there) until closed.
            let sessions = app.list().unwrap();
            assert_eq!(sessions[0].exited, Some(Some(3)));
        }

        #[test]
        fn a_sessions_skill_plugin_goes_when_it_ends_and_leftovers_when_the_host_starts() {
            let tmp = tempfile::Builder::new().prefix("lfh").tempdir_in("/tmp").unwrap();
            let dir = tmp.path().join("h");
            let scratch = loomfox_core::session_skills::scratch(&dir);
            // Left by a host that crashed: gone once a host starts.
            std::fs::create_dir_all(scratch.join("skills-kit-old/skills")).unwrap();
            // (Older than a launch's own plugin, which the sweep keeps.)
            let old = std::time::SystemTime::now() - loomfox_core::session_skills::FRESH * 2;
            std::fs::File::open(scratch.join("skills-kit-old")).unwrap().set_modified(old).unwrap();
            // Made by the launch that is starting this host: kept.
            std::fs::create_dir_all(scratch.join("skills-ren-s0/skills")).unwrap();
            let run = dir.clone();
            std::thread::spawn(move || server::run(&run).unwrap());
            wait_for("the host to listen", || dir.join("host.sock").exists());
            assert!(!scratch.join("skills-kit-old").exists(), "swept before listening");
            assert!(scratch.join("skills-ren-s0").exists(), "a fresh plugin is kept");
            let app = connect(&dir);
            let plugin = scratch.join("skills-ren-s1");
            std::fs::create_dir_all(plugin.join("skills")).unwrap();
            let record = tmp.path().join("s1.jsonl");
            let (spec, meta) = sh("exit 0", json!({ "session": record.to_string_lossy() }));
            app.spawn(&spec, GridSize::default(), meta).unwrap();
            wait_for("the plugin to go with its session", || !plugin.exists());
        }

        #[test]
        fn a_program_that_isnt_reading_stalls_only_itself() {
            let (_tmp, dir) = host();
            let app = connect(&dir);
            // Raw mode, as an agent runs, and busy: its terminal takes about 1 KB, then waits.
            let (spec, meta) = sh("stty raw -echo; sleep 5", json!({}));
            let (_stuck, stuck) = app.spawn(&spec, GridSize::default(), meta).unwrap();
            let (spec, meta) = sh("stty -echo; cat", json!({}));
            let (terminal, other) = app.spawn(&spec, GridSize::default(), meta).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            app.type_into(stuck.id, &vec![b'x'; 64 << 10]).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            let sent = Instant::now();
            // A second paste and a list: neither waits on the stuck program.
            let lines: Vec<u8> = b"pasted line of code\r".iter().copied().cycle().take(20 * 3000).collect();
            app.type_into(other.id, &lines).unwrap();
            app.type_into(other.id, b"still here\r").unwrap();
            assert!(sent.elapsed() < Duration::from_millis(500), "sending waited on the stuck program");
            assert!(app.list().is_ok());
            wait_for("the other tab's echo", || screen(&terminal).contains("still here"));
            assert!(sent.elapsed() < Duration::from_secs(3), "the other tab waited {:?}", sent.elapsed());
        }

        #[test]
        fn typing_stays_quick_while_eight_agents_flood_output() {
            let (_tmp, dir) = flood_host();
            let app = connect(&dir);
            let (spec, meta) = sh("stty -echo; cat", json!({}));
            let (shell, _) = app.spawn(&spec, GridSize::default(), meta).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            // Eight agents dumping a build log as fast as they can, each in its own lane.
            let flood = "yes 'compiling loomfox \x1b[32mok\x1b[0m \x1b[1mcrate\x1b[22m done' | head -c 8000000; sleep 3";
            let floods: Vec<_> = (0..8)
                .map(|_| {
                    let (spec, meta) = sh(flood, json!({}));
                    app.spawn(&spec, GridSize::default(), meta).unwrap().0
                })
                .collect();
            std::thread::sleep(Duration::from_millis(200));
            let mut slowest = Duration::ZERO;
            for probe in 0..10 {
                let token = format!("probe{probe}z");
                let typed = Instant::now();
                shell.write(format!("{token}\r").into_bytes());
                wait_for("the echo", || screen(&shell).contains(&token));
                slowest = slowest.max(typed.elapsed());
                std::thread::sleep(Duration::from_millis(30));
            }
            // One thread parsing every tab in turn took about a second here.
            assert!(slowest < Duration::from_millis(250), "typing waited {slowest:?} behind the flood");
            drop(floods);
        }

        #[test]
        fn opening_a_tab_during_a_flood_shows_its_screen_at_once() {
            let (_tmp, dir) = flood_host();
            let app = connect(&dir);
            let (spec, meta) = sh("printf 'Pick one?\\n> 1. Add to them\\n'; sleep 30", json!({}));
            let (quiet, info) = app.spawn(&spec, GridSize::default(), meta).unwrap();
            wait_for("the quiet tab's screen", || screen(&quiet).contains("Add to them"));
            let flood = "yes 'compiling loomfox \x1b[32mok\x1b[0m \x1b[1mcrate\x1b[22m done'";
            let floods: Vec<_> = (0..8)
                .map(|_| {
                    let (spec, meta) = sh(flood, json!({}));
                    app.spawn(&spec, GridSize::default(), meta).unwrap().0
                })
                .collect();
            std::thread::sleep(Duration::from_millis(300));
            // A second app opens the quiet tab while every other lane floods.
            let other = connect(&dir);
            let opened = Instant::now();
            let terminal = other.attach(&info).unwrap();
            wait_for("the opened tab's screen", || screen(&terminal).contains("Add to them"));
            let took = opened.elapsed();
            for flood in &floods {
                flood.kill();
            }
            quiet.kill();
            assert!(took < Duration::from_millis(300), "the opened tab's screen took {took:?}");
        }

        #[test]
        fn a_trust_prompt_drawn_in_pieces_after_much_output_is_seen() {
            let (tmp, dir) = host();
            let app = connect(&dir);
            let record = tmp.path().join("s.jsonl");
            std::fs::write(&record, "").unwrap();
            // 3 MB first (more than the saved 2 MB), then the prompt over three reads.
            // It stays alive until the test has seen the prompt: a fixed sleep let a slow reader
            // (a loaded machine) lose the session before it had read the prompt.
            let seen = tmp.path().join("seen");
            let script = format!(
                "yes 'compiling foo \x1b[32mok\x1b[0m' | head -c 3000000; \
                printf '\x1b[2J Quick safety check\r\n \x1b[36m❯\x1b[0m 1. Yes,'; sleep 0.3; \
                printf '\x1b[1C I\x1b[1Ctrust'; sleep 0.3; printf ' this\x1b[3;5Hfolder\r\n'; \
                while [ ! -e '{}' ]; do sleep 0.05; done",
                seen.display()
            );
            let (spec, meta) = sh(&script, json!({ "session": record.to_string_lossy() }));
            app.spawn(&spec, GridSize::default(), meta).unwrap();
            // That it is seen at all; how much each read scans is pinned without a clock by
            // server::tests (the window is the new bytes and a short tail, whatever was saved).
            wait_for("Needs you for the trust prompt", || {
                std::fs::read_to_string(&record).unwrap_or_default().contains(server::TRUST_DETAIL)
            });
            std::fs::write(&seen, "").unwrap();
        }

        #[test]
        fn nothing_but_your_typing_reaches_or_answers_a_trust_prompt() {
            let (tmp, dir) = host();
            let app = connect(&dir);
            let record = tmp.path().join("s.jsonl");
            std::fs::write(&record, "").unwrap();
            let got = tmp.path().join("got");
            // A stand-in Claude Code at its trust prompt: whatever reaches it is kept.
            let script = format!(
                "printf ' Quick safety check\r\n \x1b[36m❯\x1b[0m 1. Yes, I trust this folder\r\n   2. No, exit\r\n'; \
                 while read line; do echo \"$line\" >> '{}'; echo got-$line; done",
                got.display()
            );
            let (spec, meta) = sh(&script, json!({ "session": record.to_string_lossy() }));
            let (terminal, info) = app.spawn(&spec, GridSize::default(), meta).unwrap();
            wait_for("Needs you for the trust prompt", || std::fs::read_to_string(&record).unwrap_or_default().contains(server::TRUST_DETAIL));
            // The terminal's own answer to a query (a cursor report) is not you answering, and
            // Loomfox's mail is held: neither types into the prompt.
            app.send_input_for_test(info.id, b"\x1b[1;1R");
            app.inject(info.id, b"\x1b[200~hi everyone\x1b[201~\r").unwrap();
            // A mouse report from the tab (moving over it) is not an answer either.
            terminal.write(b"\x1b[<35;5;5M".to_vec());
            let listed = app.list().unwrap();
            assert!(listed.iter().any(|listed| listed.id == info.id && listed.at_trust), "the host says it is at the trust prompt");
            std::thread::sleep(Duration::from_millis(300));
            assert!(!std::fs::read_to_string(&got).unwrap_or_default().contains("hi everyone"), "mail went into the prompt");
            assert!(!std::fs::read_to_string(&record).unwrap().contains("trust answered"), "a query reply or the mouse answered the prompt");
            // You type in the tab: that answers it, and the held mail goes in after.
            terminal.write(b"1\r".to_vec());
            wait_for("your answer", || screen(&terminal).contains("got-"));
            wait_for("answered", || std::fs::read_to_string(&record).unwrap_or_default().contains("trust answered"));
            assert!(app.list().unwrap().iter().any(|listed| listed.id == info.id && !listed.at_trust));
            wait_for("the held mail, after your answer", || std::fs::read_to_string(&got).unwrap_or_default().contains("hi everyone"));
            terminal.kill();
        }
    }
}

#[cfg(test)]
mod testenv {
    #[test]
    fn tests_never_use_your_home_folder() {
        loomfox_testenv::assert_temporary([crate::dir(), crate::data_root(), crate::shims::dir(), loomfox_core::platform::state_dir()]);
    }
}

/// Tests stand in for the app, which vouches for what it writes as you or Loomfox; set before
/// any test runs, so none depends on another having run first.
#[cfg(test)]
#[ctor::ctor(unsafe)]
fn vouch_in_tests() {
    loomfox_core::channel::vouch_for_own_posts();
}
