//! The app's side of the session host (see [`super`]).

use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use loomfox_term::lanes::{Lane, Priority};
use loomfox_term::{Backend, Feed, GridSize, SpawnSpec, Terminal};
use serde_json::{Value, json};

use crate::server::{Paths, prepare_dir};
use crate::transport::{self, Stream};
use crate::{Frame, Info, VERSION, kind, size_json};

/// How long a request waits for the host's answer.
const REPLY: Duration = Duration::from_secs(5);

type Reply = Sender<Result<Info, String>>;
/// A spawn waiting for its reply: the new terminal's lane, its id once known, and the caller.
type Spawning = (Sender<Fed>, Arc<OnceLock<u64>>, Reply);

/// What a terminal's lane is given, in order.
enum Fed {
    Output(Vec<u8>),
    Replay(Vec<u8>),
    Exited(Option<i32>),
}

/// Starts a terminal's lane: its output is parsed on a thread of its own, so a busy session
/// never holds up another's screen, or this connection's reader ([`loomfox_term::lanes`]).
fn start_lane(mut feed: Feed, lane: Lane) -> Sender<Fed> {
    let (queue, fed) = mpsc::channel::<Fed>();
    std::thread::spawn(move || {
        let mut priority = Priority::default();
        for item in fed {
            let _core = lane.work(&mut priority);
            match item {
                Fed::Output(bytes) => feed.output(&bytes),
                Fed::Replay(bytes) => feed.replay(&bytes),
                Fed::Exited(code) => {
                    feed.exited(code);
                    break;
                },
            }
        }
    });
    queue
}

#[derive(Default)]
struct Routes {
    /// Each session's lane, where its output goes.
    feeds: HashMap<u64, Sender<Fed>>,
    /// Spawns waiting for their `Spawned` reply, by token: the new terminal's lane and id.
    spawning: HashMap<u64, Spawning>,
    lists: VecDeque<Sender<Vec<Info>>>,
    next_token: u64,
    /// The host went away.
    closed: bool,
}

/// A connection to the session host.
pub struct Host {
    out: Mutex<Stream>,
    /// Frames to write, in order, on the writer thread: sending never waits on the socket.
    queue: Sender<Frame>,
    routes: Arc<Mutex<Routes>>,
    pub host_pid: u32,
    /// The host's build as its `Welcome` said it; None from a host older than builds in the
    /// handshake.
    pub build: Option<String>,
    /// The host's folder, where this connected: another connection to the same host opens there.
    pub dir: PathBuf,
    /// [`Host::close`] was called: the connection ending is this side's doing.
    closing: std::sync::atomic::AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Host {
    /// Connects to the host in `dir`, starting one (this executable, `session-host`) if none
    /// answers.
    pub fn connect_or_start(dir: &Path) -> io::Result<Arc<Self>> {
        if let Ok(host) = Self::connect(dir) {
            return Ok(host);
        }
        start(dir)?;
        wait_for_host(dir)
    }

    /// Connects to a running host in `dir` and checks it speaks [`VERSION`].
    pub fn connect(dir: &Path) -> io::Result<Arc<Self>> {
        Self::over(transport::connect(&Paths::new(dir).socket)?, dir)
    }

    /// [`connect`](Self::connect) over `stream`, already open (and checked) to the host in `dir`.
    fn over(mut stream: transport::Stream, dir: &Path) -> io::Result<Arc<Self>> {
        stream.set_read_timeout(Some(REPLY))?;
        Frame::json(kind::HELLO, 0, &json!({ "version": VERSION, "build": crate::BUILD })).write(&mut stream)?;
        let welcome = Frame::read(&mut stream)?
            .filter(|frame| frame.kind == kind::WELCOME)
            .ok_or_else(|| io::Error::other("no welcome from the session host"))?
            .value();
        if welcome["version"].as_u64() != Some(VERSION) {
            return Err(io::Error::other(format!("session host speaks version {}", welcome["version"])));
        }
        stream.set_read_timeout(None)?;
        let routes = Arc::new(Mutex::new(Routes::default()));
        let mut input = io::BufReader::with_capacity(256 << 10, stream.try_clone()?);
        let reader_routes = routes.clone();
        std::thread::spawn(move || {
            while let Ok(Some(frame)) = Frame::read(&mut input) {
                route(&reader_routes, frame);
            }
            let mut routes = lock(&reader_routes);
            routes.closed = true;
            for feed in routes.feeds.values() {
                let _ = feed.send(Fed::Exited(None));
            }
            routes.feeds.clear();
            for (_, _, reply) in routes.spawning.drain().map(|(_, value)| value) {
                let _ = reply.send(Err("the session host went away".into()));
            }
            routes.lists.clear();
        });
        let host_pid = welcome["pid"].as_u64().unwrap_or(0) as u32;
        let build = welcome["build"].as_str().map(str::to_string);
        let (queue, frames) = mpsc::channel::<Frame>();
        let mut writer = stream.try_clone()?;
        std::thread::spawn(move || {
            for frame in frames {
                if frame.write(&mut writer).is_err() {
                    break;
                }
            }
        });
        Ok(Arc::new(Self { out: Mutex::new(stream), queue, routes, host_pid, build, dir: dir.to_path_buf(), closing: Default::default() }))
    }

    /// Disconnects: the host keeps the sessions for the next app.
    pub fn close(&self) {
        self.closing.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = lock(&self.out).shutdown(std::net::Shutdown::Both);
    }

    /// The connection has ended (the host went away, or [`close`](Self::close)).
    pub fn is_closed(&self) -> bool {
        lock(&self.routes).closed
    }

    /// The host went away without this side closing: its programs went with it (a crash, a
    /// kill), and the terminals it fed were told they exited, though nothing said how.
    pub fn went_away(&self) -> bool {
        self.is_closed() && !self.closing.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn send(&self, frame: Frame) -> io::Result<()> {
        self.queue.send(frame).map_err(|_| io::Error::other("the session host went away"))
    }

    /// Input as the terminal itself sends it (not typed), for tests.
    #[cfg(test)]
    pub fn send_input_for_test(&self, id: u64, bytes: &[u8]) {
        let _ = self.send(Frame::new(kind::INPUT, id, bytes.to_vec()));
    }

    /// Types `bytes` into session `id` from a client that attached to it (the CLI's `send`):
    /// this connection takes the input first, and gives it back to the app by disconnecting.
    pub fn type_into(&self, id: u64, bytes: &[u8]) -> io::Result<()> {
        self.send(Frame::new(kind::TAKE, id, Vec::new()))?;
        self.send(Frame::new(kind::INPUT, id, bytes.to_vec()))
    }

    /// Types `bytes` into session `id` on `loomfox`'s behalf, not counted as someone typing. Only
    /// for a host that reports `input_idle_ms` (an older one ignores it).
    pub fn inject(&self, id: u64, bytes: &[u8]) -> io::Result<()> {
        self.send(Frame::new(kind::INJECT, id, bytes.to_vec()))
    }

    /// Ends session `id`'s program, as closing its tab does.
    pub fn kill_session(&self, id: u64) -> io::Result<()> {
        self.send(Frame::new(kind::KILL, id, Vec::new()))
    }

    /// The host's sessions, oldest first.
    pub fn list(&self) -> io::Result<Vec<Info>> {
        let (sender, answer) = mpsc::channel();
        lock(&self.routes).lists.push_back(sender);
        self.send(Frame::new(kind::LIST, 0, Vec::new()))?;
        answer.recv_timeout(REPLY).map_err(|_| io::Error::other("no session list from the session host"))
    }

    /// Starts `spec` in the host, described to later apps by `meta`, and shows it in a new
    /// terminal of `size`.
    pub fn spawn(self: &Arc<Self>, spec: &SpawnSpec, size: GridSize, meta: Value) -> io::Result<(Terminal, Info)> {
        let id = Arc::new(OnceLock::new());
        let lane = Lane::default();
        lane.opened();
        let backend = Arc::new(Remote { host: self.clone(), id: id.clone(), lane: lane.clone() });
        let (terminal_parts, answer, token) = {
            let mut routes = lock(&self.routes);
            if routes.closed {
                return Err(io::Error::other("the session host went away"));
            }
            routes.next_token += 1;
            let token = routes.next_token;
            // The pid is only known from the reply; the terminal is made first so no output is
            // missed, and given the pid below.
            let (terminal, feed) = Terminal::remote(backend, 0, &spec.program, size);
            let (sender, answer) = mpsc::channel();
            routes.spawning.insert(token, (start_lane(feed, lane), id, sender));
            (terminal, answer, token)
        };
        let mut meta = meta;
        // A run the session host builds for a session's `WAKE`, in its own process: said so.
        if let Some(secret) = WAKE_SECRET.with(|cell| cell.borrow().clone())
            && meta.is_object()
        {
            meta["wake"] = json!(secret);
        }
        let request = json!({
            "program": spec.program,
            "args": spec.args,
            "cwd": spec.cwd.to_string_lossy(),
            "env": spec.env,
            "size": size_json(size),
            "meta": meta,
        });
        self.send(Frame::json(kind::SPAWN, token, &request))?;
        let info = answer
            .recv_timeout(REPLY)
            .map_err(|_| io::Error::other("no answer from the session host"))?
            .map_err(io::Error::other)?;
        Ok((terminal_parts.with_pid(info.pid), info))
    }

    /// Shows session `info` in a new terminal: its saved output, then what follows.
    pub fn attach(self: &Arc<Self>, info: &Info) -> io::Result<Terminal> {
        let id = Arc::new(OnceLock::from(info.id));
        let lane = Lane::default();
        lane.opened();
        let backend = Arc::new(Remote { host: self.clone(), id, lane: lane.clone() });
        let (mut terminal, feed) = Terminal::remote(backend, info.pid, &info.program, info.size);
        if let Some(code) = info.exited {
            terminal.apply(&loomfox_term::TermEvent::Exited(code));
        }
        lock(&self.routes).feeds.insert(info.id, start_lane(feed, lane));
        self.send(Frame::new(kind::ATTACH, info.id, Vec::new()))?;
        Ok(terminal)
    }
}

fn route(routes: &Mutex<Routes>, frame: Frame) {
    let mut routes = lock(routes);
    match frame.kind {
        kind::SESSIONS => {
            let list = frame.value().as_array().map(|list| list.iter().filter_map(Info::from_json).collect());
            if let Some(sender) = routes.lists.pop_front() {
                let _ = sender.send(list.unwrap_or_default());
            }
        },
        kind::SPAWNED => {
            let Some((feed, id, reply)) = routes.spawning.remove(&frame.id) else { return };
            let value = frame.value();
            match Info::from_json(&value["info"]) {
                Some(info) => {
                    let _ = id.set(info.id);
                    routes.feeds.insert(info.id, feed);
                    let _ = reply.send(Ok(info));
                },
                None => {
                    let error = value["error"].as_str().unwrap_or("the session host could not start it");
                    let _ = reply.send(Err(error.to_string()));
                },
            }
        },
        kind::REPLAY => {
            if let Some(feed) = routes.feeds.get(&frame.id) {
                let _ = feed.send(Fed::Replay(frame.body));
            }
        },
        kind::OUTPUT => {
            if let Some(feed) = routes.feeds.get(&frame.id) {
                let _ = feed.send(Fed::Output(frame.body));
            }
        },
        kind::EXITED => {
            if let Some(feed) = routes.feeds.remove(&frame.id) {
                let _ = feed.send(Fed::Exited(frame.value()["code"].as_i64().map(|code| code as i32)));
            }
        },
        _ => {},
    }
}

/// A terminal's way to its session in the host.
struct Remote {
    host: Arc<Host>,
    /// Set once the host has answered the spawn.
    id: Arc<OnceLock<u64>>,
    /// Its output's lane: typing into it puts it ahead of the others.
    lane: Lane,
}

impl Backend for Remote {
    fn input(&self, bytes: Vec<u8>) {
        if let Some(id) = self.id.get() {
            let _ = self.host.send(Frame::new(kind::INPUT, *id, bytes));
        }
    }

    fn typed(&self, bytes: Vec<u8>) {
        self.lane.typed();
        if let Some(id) = self.id.get() {
            let _ = self.host.send(Frame::new(kind::TAKE, *id, Vec::new()));
            let _ = self.host.send(Frame::new(kind::INPUT, *id, bytes));
        }
    }

    fn inject(&self, bytes: Vec<u8>) {
        if let Some(id) = self.id.get() {
            let _ = self.host.send(Frame::new(kind::INJECT, *id, bytes));
        }
    }

    fn resize(&self, size: GridSize) {
        if let Some(id) = self.id.get() {
            let _ = self.host.send(Frame::json(kind::RESIZE, *id, &size_json(size)));
        }
    }

    fn kill(&self) {
        if let Some(id) = self.id.get() {
            lock(&self.host.routes).feeds.remove(id);
            let _ = self.host.send(Frame::new(kind::KILL, *id, Vec::new()));
        }
    }
}

/// How long a [`Link`] waits before trying again to reach a host that went away; each try that
/// fails doubles it, up to [`RETRY_MAX`], so a host that can't start never stalls the app.
pub const RETRY: Duration = Duration::from_secs(2);
pub const RETRY_MAX: Duration = Duration::from_secs(60);

/// What starts a session host for a folder.
pub type Starter = Box<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

/// A connection to the session host that comes back: once the host has gone away, the next
/// [`get`](Self::get) connects again, starting a host when none answers, at most every
/// [`RETRY`]. Each new connection bumps [`generation`](Self::generation), so whoever holds it
/// knows to look at the new host's sessions and settle the runs the old one took with it.
pub struct Link {
    dir: std::path::PathBuf,
    start: Option<Starter>,
    state: Mutex<LinkState>,
}

#[derive(Default)]
struct LinkState {
    host: Option<Arc<Host>>,
    tried: Option<Instant>,
    wait: Duration,
    generation: u64,
}

impl Link {
    /// A link to the host in `dir`, started (this executable, `session-host`) when none answers.
    pub fn new(dir: &Path) -> Self {
        Self::with_starter(dir, Some(Box::new(|dir: &Path| start(dir))))
    }

    /// A link that starts hosts with `start`, or never (`None`: only connects).
    pub fn with_starter(dir: &Path, start: Option<Starter>) -> Self {
        Self { dir: dir.to_path_buf(), start, state: Mutex::new(LinkState::default()) }
    }

    /// The connection, made again if the host went away (and it's been [`RETRY`] since the
    /// last try). None while no host can be reached.
    pub fn get(&self) -> Option<Arc<Host>> {
        let mut state = lock(&self.state);
        if let Some(host) = state.host.as_ref().filter(|host| !host.is_closed()) {
            return Some(host.clone());
        }
        if state.tried.is_some_and(|at| at.elapsed() < state.wait.max(RETRY)) {
            return None;
        }
        state.tried = Some(Instant::now());
        let host = match Host::connect(&self.dir) {
            Ok(host) => Ok(host),
            Err(error) => match &self.start {
                Some(start) => start(&self.dir).and_then(|()| wait_for_host(&self.dir)),
                None => Err(error),
            },
        };
        match host {
            Ok(host) => {
                state.generation += 1;
                state.host = Some(host.clone());
                state.wait = RETRY;
                Some(host)
            },
            Err(error) => {
                state.wait = (state.wait * 2).clamp(RETRY, RETRY_MAX);
                if state.host.take().is_some() || state.generation == 0 {
                    eprintln!("loomfox: no session host in {} ({error})", self.dir.display());
                }
                None
            },
        }
    }

    /// How many connections it has made: a change means a new host to settle against.
    pub fn generation(&self) -> u64 {
        lock(&self.state).generation
    }

    /// The pid of the host answering in its folder now, without starting one (None: none
    /// answers). A connection can end with its host still alive: compare with the old pid.
    pub fn probe(&self) -> Option<u32> {
        let host = Host::connect(&self.dir).ok()?;
        host.close();
        Some(host.host_pid)
    }

    /// The host this link last reached went away, and none answers yet.
    pub fn is_lost(&self) -> bool {
        lock(&self.state).host.as_ref().is_none_or(|host| host.is_closed())
    }
}

/// Connects to the host just started in `dir`, waiting up to 5 seconds for it to listen.
fn wait_for_host(dir: &Path) -> io::Result<Arc<Host>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match Host::connect(dir) {
            Ok(host) => return Ok(host),
            Err(error) if Instant::now() >= deadline => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// The session this process runs in, as the host in `dir` tells it from the kernel (this
/// process, its parents, its `setsid` session): its host id and its description (`fox`,
/// `session`, …). None outside every session, with no host, or with a host too old to tell.
/// What the environment says (`LOOMFOX_FOX`, `LOOMFOX_SESSION`) never counts here.
pub fn whoami(dir: &Path) -> Option<(u64, Value)> {
    match ask_once(dir, kind::WHOAMI, &json!({}), kind::IDENTITY) {
        Ok(answer) => Some((answer["session"].as_u64()?, answer["meta"].clone())),
        // A host from before `WHOAMI` (left running over an install, until it is swapped at a
        // quiet moment) lists its sessions' programs: this process is placed among them by its
        // own parents, as the kernel keeps them. Nothing it was started with is told.
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            let probe = transport::connect(&Paths::new(dir).socket).ok()?;
            if !started_under(&probe) {
                return None;
            }
            // The list comes over the very connection just checked: one opened again could reach
            // another listener at the folder by then.
            let host = Host::over(probe, dir).ok()?;
            let listed = host.list();
            host.close();
            let listed = listed.ok()?;
            let me = std::process::id();
            let lineage = loomfox_core::platform::lineage(me);
            let leader = loomfox_core::platform::session_of(me);
            let live = listed.iter().filter(|info| info.exited.is_none()).map(|info| (info.id, info.pid, &info.meta));
            crate::server::nearest(&lineage, leader, live)
        },
        Err(_) => None,
    }
}

/// Asks the host in `dir` to keep `post`, written in the channel whose folder is `channel`,
/// as this process's session's own (`KEEP`): it does only when the post is by that session's
/// bot. Whether it was kept.
pub fn keep_post(dir: &Path, channel: &Path, post: &Value) -> Result<(), String> {
    let answer = ask_once(dir, kind::KEEP, &json!({ "kind": "post", "channel": channel, "post": post }), kind::KEPT).map_err(|error| error.to_string())?;
    if answer["ok"].as_bool() == Some(true) { Ok(()) } else { Err(answer["why"].as_str().unwrap_or("The session host kept nothing.").to_string()) }
}

/// Asks the host in `dir` to keep `item` (mail, a task chat message, an activity line, an
/// approval request: `kind`) as this process's session's own, as [`keep_post`] does a post.
pub fn keep_item(dir: &Path, kind: &str, item: &Value) -> Result<(), String> {
    let mut body = item.clone();
    let object = body.as_object_mut().ok_or("Nothing to keep.")?;
    object.insert("kind".into(), kind.into());
    let answer = ask_once(dir, kind::KEEP, &body, kind::KEPT).map_err(|error| error.to_string())?;
    if answer["ok"].as_bool() == Some(true) { Ok(()) } else { Err(answer["why"].as_str().unwrap_or("The session host kept nothing.").to_string()) }
}

/// Asks the host in `dir` to keep a post or message of yours from the command line outside every
/// session (`body`, as [`keep_post`] and [`keep_item`] send them, its `origin` saying Terminal).
/// The host keeps it only when the kernel says this process has no session host among its
/// parents. Any host may be asked: this process wasn't started under one, and one that isn't
/// Loomfox's keeps nothing that counts, so a "yes" from it changes nothing.
pub fn keep_terminal(dir: &Path, body: &Value) -> Result<(), String> {
    let answer = ask_on(dir, kind::KEEP, body, kind::KEPT, false).map_err(|error| error.to_string())?;
    if answer["ok"].as_bool() == Some(true) { Ok(()) } else { Err(answer["why"].as_str().unwrap_or("The session host kept nothing.").to_string()) }
}

/// One question on a connection of its own: `HELLO`, then `ask`, then the first `reply`. Fails
/// for a host whose `WELCOME` doesn't say `identity` (it would never answer).
fn ask_once(dir: &Path, ask: u8, body: &Value, reply: u8) -> io::Result<Value> {
    ask_on(dir, ask, body, reply, true)
}

std::thread_local! {
    /// While the session host builds a run for a session's `WAKE` on this thread
    /// ([`crate::server`]): the secret its `SPAWN` carries, so the host knows the run is its own.
    pub(crate) static WAKE_SECRET: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// How long a `WAKE` may take: a run's start waits for its agent before typing the prompt.
const WAKE_REPLY: Duration = Duration::from_secs(120);

/// A session host from before `WAKE` ([`wake`]).
#[derive(Debug)]
struct OldHost;

impl std::fmt::Display for OldHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("this session host is from before an update")
    }
}

impl std::error::Error for OldHost {}

/// Why a [`wake`] started nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotWoken {
    pub why: String,
    /// The session host is from before `WAKE`: it starts runs the way it did before.
    pub old_host: bool,
}

impl std::fmt::Display for NotWoken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl From<NotWoken> for String {
    fn from(not: NotWoken) -> String {
        not.why
    }
}

/// Asks the session host this process was started under to start (or resume) a bot's run for
/// this session (`WAKE`, [`crate::summon::run_wake`]): it builds the run from the bot's own
/// settings. Its answer (`{"ok": true, …}`), else why not.
pub fn wake(dir: &Path, request: &Value) -> Result<Value, NotWoken> {
    let answer = ask_for(dir, kind::WAKE, request, kind::WOKEN, true, WAKE_REPLY).map_err(|error| NotWoken {
        why: format!("The session host didn't start it ({error})"),
        old_host: error.get_ref().is_some_and(|inner| inner.is::<OldHost>()),
    })?;
    if answer["ok"] == true {
        Ok(answer)
    } else {
        Err(NotWoken { why: answer["why"].as_str().unwrap_or("The session host didn't start it.").to_string(), old_host: false })
    }
}

/// [`ask_once`]; `placed`: only of a host this process was started under.
fn ask_on(dir: &Path, ask: u8, body: &Value, reply: u8, placed: bool) -> io::Result<Value> {
    ask_for(dir, ask, body, reply, placed, REPLY)
}

/// [`ask_on`], waiting at most `wait` for the answer.
fn ask_for(dir: &Path, ask: u8, body: &Value, reply: u8, placed: bool, wait: Duration) -> io::Result<Value> {
    let mut stream = transport::connect(&Paths::new(dir).socket)?;
    // Any program can listen at a folder the caller names: only the host this process was
    // started under (its parents, or its session's) can say which session it is in.
    if placed && !started_under(&stream) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "this session host didn't start this process"));
    }
    stream.set_read_timeout(Some(REPLY))?;
    Frame::json(kind::HELLO, 0, &json!({ "version": VERSION, "build": crate::BUILD })).write(&mut stream)?;
    let welcome = Frame::read(&mut stream)?.filter(|frame| frame.kind == kind::WELCOME).ok_or_else(|| io::Error::other("no welcome from the session host"))?.value();
    if welcome["version"].as_u64() != Some(VERSION) || welcome["identity"].as_bool() != Some(true) {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "this session host can't tell who is calling"));
    }
    if ask == kind::WAKE && welcome["wake"].as_bool() != Some(true) {
        return Err(io::Error::new(io::ErrorKind::Unsupported, OldHost));
    }
    Frame::json(ask, 0, body).write(&mut stream)?;
    stream.set_read_timeout(Some(wait))?;
    while let Some(frame) = Frame::read(&mut stream)? {
        if frame.kind == reply {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            return Ok(frame.value());
        }
    }
    Err(io::Error::other("the session host went away"))
}

/// Whether the program at the other end of `stream` is the session host this process was
/// started under: the outermost among its parents (or its session leader's), a verified
/// Loomfox program, as the kernel keeps them ([`loomfox_core::platform::vouching_host_of`]). A
/// host a bot starts inside its session, or a listener at a folder it names, never is. On
/// Windows, where no parents are read, any of them is one of its parents as before.
fn started_under(stream: &transport::Stream) -> bool {
    let Some(peer) = transport::peer_pid(stream).filter(|pid| *pid > 1) else { return false };
    let me = std::process::id();
    if cfg!(windows) {
        let mut chain = loomfox_core::platform::lineage(me);
        if let Some(leader) = loomfox_core::platform::session_of(me).filter(|leader| *leader > 1) {
            chain.extend(loomfox_core::platform::lineage(leader));
        }
        return chain.contains(&peer);
    }
    loomfox_core::platform::vouching_host_of(me) == Some(peer)
}

/// Starts this executable as the session host for `dir` ([`start_host`]).
fn start(dir: &Path) -> io::Result<()> {
    start_host(dir, &std::env::current_exe()?)
}

/// Starts `program session-host` for `dir`, in its own session so it outlives this app, with
/// its errors in `host.log`. A release build hands it a one-time ticket on its standard input
/// ([`loomfox_core::host_start`]), which it needs to vouch for what it keeps; debug builds
/// (tests) never write one into a state folder unless told to keep the release rules
/// ([`crate::release_rules`]).
/// Whether this process may hand the host it starts a ticket to vouch
/// ([`loomfox_core::platform::may_start_vouching`]), on the state folder the system names
/// ([`loomfox_core::platform::is_system_state_dir`]); the command line only with no `LOOMFOX_`
/// variable set (debug builds, whose tests set their own, don't ask).
fn may_issue_ticket() -> bool {
    let me = std::process::id();
    if !loomfox_core::platform::is_system_state_dir() || !loomfox_core::platform::may_start_vouching(me) {
        return false;
    }
    loomfox_core::platform::runs_the_app(me) || cfg!(debug_assertions) || !std::env::vars_os().any(|(key, _)| key.to_string_lossy().starts_with("LOOMFOX_"))
}

/// What a host the command line starts to vouch runs with: a cleared environment with only the
/// system's home, a standard `PATH`, the user, the language and the temporary folder; debug
/// builds keep the rest (tests) but drop what changes how programs load.
fn clean_env(command: &mut std::process::Command, dir: &Path) {
    let keep = ["USER", "LOGNAME", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR"];
    if cfg!(debug_assertions) {
        for (key, _) in std::env::vars_os() {
            let key = key.to_string_lossy().into_owned();
            if key.starts_with("DYLD_") || key.starts_with("LD_") || key == "SHELL" {
                command.env_remove(key);
            }
        }
        return;
    }
    let kept: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().filter(|(key, _)| keep.contains(&key.to_string_lossy().as_ref())).collect();
    command.env_clear().envs(kept).env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin").env("LOOMFOX_HOST_DIR", dir);
    if let Some(home) = loomfox_core::platform::system_home() {
        command.env("HOME", home);
    }
}

pub fn start_host(dir: &Path, program: &Path) -> io::Result<()> {
    prepare_dir(dir)?;
    let paths = Paths::new(dir);
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.log)
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());
    let mut command = loomfox_core::platform::command(program);
    command
        .arg("session-host")
        .env("LOOMFOX_HOST_DIR", dir)
        // The app's own update switches mean nothing to the programs the host starts.
        .env_remove("LOOMFOX_UPDATE_AUTO")
        .env_remove("LOOMFOX_UPDATED_FROM")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    let ticket = if crate::release_rules() && may_issue_ticket() { loomfox_core::platform::trusted_state_dir().and_then(|state| loomfox_core::host_start::issue(&state)) } else { None };
    command.env_remove(loomfox_core::host_start::VAR);
    if ticket.is_some() {
        if !loomfox_core::platform::runs_the_app(std::process::id()) {
            clean_env(&mut command, dir);
        }
        command.env(loomfox_core::host_start::VAR, "1").stdin(Stdio::piped());
    }
    let mut child = transport::detach(&mut command).spawn()?;
    if let (Some(ticket), Some(mut stdin)) = (ticket, child.stdin.take()) {
        // Closed as it goes: the host reads to its end.
        let _ = io::Write::write_all(&mut stdin, ticket.as_bytes());
    }
    // Reap it if it exits at once (another host won the lock); otherwise it lives on alone.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A stand-in host at `listener` that welcomes every client and lists one session, `id`.
    fn fake_host(listener: transport::Listener, id: u64) {
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                std::thread::spawn(move || {
                    while let Ok(Some(frame)) = Frame::read(&mut stream) {
                        let answer = match frame.kind {
                            kind::HELLO => Frame::json(kind::WELCOME, 0, &json!({ "version": VERSION })),
                            kind::LIST => {
                                let info = Info {
                                    id,
                                    pid: 1,
                                    program: "zsh".into(),
                                    size: GridSize { cols: 80, rows: 24, cell_width: 8, cell_height: 16 },
                                    exited: None,
                                    meta: json!({}),
                                    input_idle_ms: None,
                                    last_input_ms: None,
                                    draft: None,
                                    sent_ms: None,
                                    at_trust: false,
                                };
                                Frame::json(kind::SESSIONS, 0, &json!([info.to_json()]))
                            },
                            _ => continue,
                        };
                        if answer.write(&mut stream).is_err() {
                            return;
                        }
                    }
                });
            }
        });
    }

    /// The host a stream was checked against is the one that answers on it: another listener
    /// put at the folder's socket after the check is never asked.
    #[test]
    fn a_checked_stream_is_the_one_asked() {
        let dir = tempfile::Builder::new().prefix("lfh").tempdir_in("/tmp").unwrap();
        let socket = Paths::new(dir.path()).socket;
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        fake_host(transport::Listener::bind(&socket).unwrap(), 1);
        let checked = transport::connect(&socket).unwrap();
        // Someone else takes the socket's place between the check and the ask.
        std::fs::remove_file(&socket).unwrap();
        fake_host(transport::Listener::bind(&socket).unwrap(), 2);
        let host = Host::over(checked, dir.path()).unwrap();
        assert_eq!(host.list().unwrap().iter().map(|info| info.id).collect::<Vec<_>>(), [1]);
        host.close();
        // A connection opened again reaches the newcomer, which is why it is not used.
        let again = Host::connect(dir.path()).unwrap();
        assert_eq!(again.list().unwrap().iter().map(|info| info.id).collect::<Vec<_>>(), [2]);
        again.close();
    }
}
