//! `loomfox session-host`: owns the PTYs (see [`super`]).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use loomfox_agents::session::{self, SessionEvent};
use loomfox_term::lanes::{Lane, Priority};
use loomfox_term::{HostPty, PtyExit, PtyInput, PtyOutput, SpawnSpec};
use serde_json::{Value, json};

pub use crate::transport::prepare_dir;
use crate::transport::{self, Stream};
use crate::{Frame, Info, RING, VERSION, kind, size_from};

/// How long the host stays with no program running and no app connected.
const IDLE: Duration = Duration::from_secs(600);
/// After a hang-up, how long a program gets before it is killed.
const KILL_GRACE: Duration = Duration::from_secs(2);

/// Most typed bytes a session holds for a program that isn't reading; more is dropped.
const INPUT_CAP: usize = 1 << 20;

/// A session's input queue: its own thread writes to the PTY, so a program that stops reading
/// stalls only itself, never the app's other frames.
#[derive(Clone)]
struct Typing {
    queue: Sender<Vec<u8>>,
    pending: Arc<std::sync::atomic::AtomicUsize>,
}

impl Typing {
    fn start(mut input: PtyInput) -> Self {
        use std::sync::atomic::Ordering;
        let pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (queue, typed) = mpsc::channel::<Vec<u8>>();
        let left = pending.clone();
        std::thread::spawn(move || {
            for bytes in typed {
                let ok = input.write_all(&bytes).is_ok();
                left.fetch_sub(bytes.len(), Ordering::SeqCst);
                if !ok {
                    break;
                }
            }
        });
        Self { queue, pending }
    }

    /// Queues `bytes`; false when the program already has [`INPUT_CAP`] waiting.
    fn push(&self, bytes: Vec<u8>) -> bool {
        use std::sync::atomic::Ordering;
        if self.pending.load(Ordering::SeqCst) + bytes.len() > INPUT_CAP {
            return false;
        }
        self.pending.fetch_add(bytes.len(), Ordering::SeqCst);
        self.queue.send(bytes).is_ok()
    }
}

struct Session {
    info: Info,
    ring: VecDeque<u8>,
    /// Gone once the program has exited.
    pty: Option<HostPty>,
    input: Option<Typing>,
    /// Its output's lane: someone typing into it puts it ahead of the others.
    lane: Lane,
    /// Clients that see this session's output.
    watchers: Vec<(u64, Sender<Frame>)>,
    /// The one client whose input and resizes reach the program: the last to attach or to be
    /// typed into. Others only watch, so a query is answered once, not by every app.
    active: Option<u64>,
    /// Closed by the app: forget it once the program is gone.
    killed: bool,
    /// Whether its end is on file ([`record_end`]): written once, by whoever ends it first, and
    /// always before it stops being listed as running.
    ended: Arc<Mutex<bool>>,
    /// Claude Code's "trust this folder" prompt was seen and recorded as Needs you.
    trust_asked: bool,
    /// Its trust prompt's Needs you is the latest word: the first answer you type ([`answers_prompt`])
    /// answers it.
    trust_pending: bool,
    /// What Loomfox sent (`INJECT`) while it was at the trust prompt: typed in once you have
    /// answered it, never into the prompt.
    held: Vec<Vec<u8>>,
    /// When someone last typed into it. Typing arrives as `TAKE` then `INPUT` from one client;
    /// an `INPUT` alone is the terminal answering the program's queries.
    last_typed: Instant,
    /// The same, as a wall-clock time, to compare with turn ends, but for answers to a choice.
    typed: Typed,
    /// The client whose `TAKE` was its last frame for this session: its next `INPUT` is typing.
    taking: Option<u64>,
    /// Output so far (a count of reads) and when the last came: the choice watcher looks at a
    /// screen once it has changed and settled ([`watch_choices`]).
    output_seq: u64,
    last_output: Instant,
    /// What the watcher last looked at: the output count and the session file's mtime.
    checked: (u64, Option<std::time::SystemTime>),
    /// What its program was started with that says how agents are found and run ([`STARTED_WITH`]),
    /// told to commands run in it ([`placed`]) in place of their own, which they could change.
    started_with: serde_json::Map<String, Value>,
}

/// The variables a command in a session takes from how its session was started, never from its
/// own environment: the shell agents start in, and where stub agents are found (tests).
pub const STARTED_WITH: [&str; 2] = ["SHELL", "LOOMFOX_AGENT_PATH"];

/// What someone typed that may still be at the prompt, not sent. A key that answers a choice on
/// screen isn't; whatever can't be told from a draft is.
#[derive(Default)]
struct Typed {
    /// When the last of it was typed. None with nothing there.
    draft: Option<std::time::SystemTime>,
    /// When Enter last sent what was there.
    sent: Option<std::time::SystemTime>,
    /// A backslash is in the draft, and the cursor may be right after one: Enter then only starts
    /// a new line, and the backslash goes.
    backslash: bool,
    after_backslash: bool,
    /// The choice on screen, as the watcher last saw it ([`watch_choices`]).
    choice: Option<Choice>,
}

struct Choice {
    /// [`Typed::draft`] from before it, for one that was there already.
    before: Option<std::time::SystemTime>,
    /// Answered since the watcher last looked.
    answered: bool,
    /// Text was typed since it came up: it may be at a prompt below it, and any key may be more.
    text: bool,
}

impl Typed {
    /// Someone typed `bytes`, all in one go.
    fn key(&mut self, bytes: &[u8], now: std::time::SystemTime) {
        if let Some(choice) = &mut self.choice {
            if !choice.answered && !choice.text && answers_choice(bytes) {
                choice.answered = true;
                self.draft = choice.before;
                self.sent = None;
                return;
            }
            choice.text |= !is_control_sequence(bytes);
        }
        if is_control_sequence(bytes) {
            if !is_report(bytes) {
                self.after_backslash = self.backslash;
            }
            if brings_text(bytes) {
                self.draft = Some(now);
            }
            return;
        }
        // Not a new line in a longer message: Esc or a backslash before Enter.
        let after_backslash = if bytes == b"\r" { self.after_backslash } else { bytes.ends_with(b"\\\r") };
        if bytes.ends_with(b"\r") && !bytes.contains(&0x1b) && !after_backslash {
            *self = Self { sent: Some(now), choice: self.choice.take(), ..Self::default() };
            return;
        }
        self.draft = Some(now);
        self.backslash |= bytes.contains(&b'\\');
        let text = bytes.strip_suffix(b"\x1b[201~").unwrap_or(bytes);
        self.after_backslash = match text.last() {
            Some(b'\\') => true,
            // A key that edits, so what the cursor is after isn't known.
            Some(key) if key.is_ascii_control() && !matches!(key, b'\r' | b'\n') => self.backslash,
            _ => false,
        };
    }

    /// When someone last typed into it, sent or not.
    fn at(&self) -> Option<std::time::SystemTime> {
        self.draft.max(self.sent)
    }

    /// The watcher looked at the screen: whether it `shows` a choice.
    fn looked(&mut self, shows: bool) {
        self.choice = shows.then(|| match self.choice.take() {
            // Still one, perhaps the next question.
            Some(choice) => Choice { answered: false, ..choice },
            None => Choice { before: self.draft, answered: false, text: false },
        });
    }
}

/// Whether `bytes` do nothing but answer a choice: Enter, Esc, a number, `y` or `n`, or a number
/// and Enter.
fn answers_choice(bytes: &[u8]) -> bool {
    matches!(bytes, [b'\r' | b'\n' | 0x1b | b'0'..=b'9' | b'y' | b'Y' | b'n' | b'N'] | [b'0'..=b'9', b'\r' | b'\n'])
}

/// Whether `bytes` are one key or mouse report that types no text: an arrow, a scroll, a focus
/// change.
fn is_control_sequence(bytes: &[u8]) -> bool {
    match bytes {
        [0x1b, b'O', key] => key.is_ascii_alphabetic(),
        [0x1b, b'[', args @ .., last] => (last.is_ascii_alphabetic() || *last == b'~') && args.iter().all(|byte| (0x30..=0x3f).contains(byte)) && args != b"200",
        _ => false,
    }
}

/// Whether control sequence `bytes` is the terminal's report of a click, a scroll or a focus
/// change, not a key.
fn is_report(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x1b[<") || matches!(bytes, b"\x1b[I" | b"\x1b[O")
}

/// Whether control sequence `bytes` can put text at the prompt: up and down bring back an earlier
/// message, right takes the one an agent suggests.
fn brings_text(bytes: &[u8]) -> bool {
    !is_report(bytes) && matches!(bytes.last(), Some(b'A' | b'B' | b'C'))
}

#[derive(Default)]
struct State {
    sessions: BTreeMap<u64, Session>,
    next_id: u64,
    next_client: u64,
    clients: HashMap<u64, Sender<Frame>>,
    /// When the last app left (or the host started).
    alone_since: Option<Instant>,
    /// Where sessions' skill plugins are made ([`loomfox_core::session_skills`]): each is removed
    /// when its session ends.
    skills: PathBuf,
    /// This host's folder: the runs it starts are recorded as its own
    /// ([`loomfox_core::run_end::claim`]).
    dir: PathBuf,
    /// Stopping on a signal ([`stop`]): what still runs goes with the host, "host lost".
    stopping: bool,
    /// Sessions whose exit isn't recorded yet ([`wait`] still to finish).
    ending: usize,
}

type Shared = Arc<Mutex<State>>;

fn lock(state: &Shared) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The host's files in `dir`.
pub struct Paths {
    pub socket: PathBuf,
    pub pid: PathBuf,
    pub lock: PathBuf,
    pub log: PathBuf,
}

impl Paths {
    pub fn new(dir: &Path) -> Self {
        Self {
            socket: dir.join("host.sock"),
            pid: dir.join("host.pid"),
            lock: dir.join("host.lock"),
            log: dir.join("host.log"),
        }
    }
}

/// Runs the host in `dir` until it has been idle for [`IDLE`] (`LOOMFOX_HOST_IDLE_SECS`), or
/// until it is asked to stop (SIGTERM, SIGINT or SIGHUP, once the `session-host` command has
/// called [`loomfox_core::platform::catch_stop`]): then its sessions end ([`stop`]) first.
/// Returns at once if another host holds the lock.
pub fn run(dir: &Path) -> io::Result<()> {
    run_in(dir, None)
}

/// [`run`], first ending the runs under the Loomfox folder `root` that a host before this one
/// left: a new host runs nothing, so after a crash or a reboot every run still marked going
/// (past its launch grace) is over, "host lost" ([`loomfox_core::run_end::reconcile_root`]).
/// Only for an explicit root: the `session-host` command passes its own; tests pass none.
pub fn run_in(dir: &Path, root: Option<PathBuf>) -> io::Result<()> {
    // The app that started it is known as the app from the start, before an update can move
    // its file.
    if let Some(starter) = starter() {
        runs_the_app(starter, app_files());
    }
    started_under();
    prepare_dir(dir)?;
    loomfox_core::record_lock::prepare();
    let paths = Paths::new(dir);
    let Some(_lock) = transport::try_lock(&paths.lock)? else { return Ok(()) };
    // No session runs yet: what a crashed host left of their skill plugins goes, before the
    // socket appears, so nothing can connect (and no launch can count on the host) mid-sweep.
    let skills = loomfox_core::session_skills::scratch(dir);
    loomfox_core::session_skills::sweep(&skills);
    // Nobody ever sees host.sock open to anyone but this user, and host.pid is there once it is.
    let listener = transport::listen(&paths.socket, || fs::write(&paths.pid, format!("{}\n", std::process::id())))?;
    let idle = std::env::var("LOOMFOX_HOST_IDLE_SECS")
        .ok()
        .and_then(|secs| secs.parse().ok())
        .map(Duration::from_secs)
        .unwrap_or(IDLE);
    let state: Shared =
        Arc::new(Mutex::new(State { alone_since: Some(Instant::now()), skills, dir: dir.to_path_buf(), ..State::default() }));
    if let Some(root) = root {
        // Off the accept loop: an app waiting to connect isn't held up by the sweep. It speaks
        // for this folder's runs only: another host's, or an app's own, end once that one is gone.
        let live = loomfox_core::run_end::LiveSet::default().of_host(dir);
        std::thread::spawn(move || {
            // Connectors' config files no session's record names (a crash, an older version).
            loomfox_core::dispatch::sweep_launch_configs(Duration::from_secs(10 * 60));
            let ended = loomfox_core::run_end::reconcile_root(&root, Some(&live));
            if !ended.is_empty() {
                eprintln!("loomfox host: ended {} runs an earlier host left going", ended.len());
            }
        });
    }
    listener.set_nonblocking(true)?;
    {
        let state = state.clone();
        std::thread::spawn(move || watch_choices(&state));
    }
    {
        let state = state.clone();
        std::thread::spawn(move || retry_stopped(&state));
    }
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                if !transport::same_user(&stream) {
                    continue;
                }
                let _ = stream.set_nonblocking(false);
                let state = state.clone();
                // Who is at the other end, as the kernel says: the only thing a caller's identity
                // comes from ([`placed`]).
                let peer = transport::peer_pid(&stream);
                std::thread::spawn(move || serve(stream, state, peer));
            },
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
            },
            Err(error) => eprintln!("loomfox host: accept: {error}"),
        }
        if loomfox_core::platform::stop_requested() {
            stop(&state);
            break;
        }
        let state = lock(&state);
        let running = state.sessions.values().any(|session| session.info.exited.is_none());
        if !running && state.alone_since.is_some_and(|since| since.elapsed() >= idle) {
            break;
        }
    }
    let _ = fs::remove_file(&paths.socket);
    let _ = fs::remove_file(&paths.pid);
    loomfox_core::platform::stop_done();
    Ok(())
}

/// Asked to stop: hangs up on every running program's process group, kills the groups still
/// there after [`KILL_GRACE`], and waits (a few seconds at most) for each exit to be recorded,
/// its run ended "host lost" ([`wait`]), so nothing is left running or marked going.
fn stop(state: &Shared) {
    let running = |state: &State| -> Vec<loomfox_term::PtyProcess> {
        state
            .sessions
            .values()
            .filter(|session| session.info.exited.is_none())
            .filter_map(|session| session.pty.as_ref().map(HostPty::process))
            .collect()
    };
    let programs = {
        let mut state = lock(state);
        state.stopping = true;
        running(&state)
    };
    eprintln!("loomfox host: stopping, ending {} sessions", programs.len());
    for program in &programs {
        program.hang_up();
    }
    let deadline = Instant::now() + KILL_GRACE;
    while Instant::now() < deadline && !running(&lock(state)).is_empty() {
        std::thread::sleep(Duration::from_millis(50));
    }
    for program in running(&lock(state)) {
        program.kill();
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && lock(state).ending > 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One app: frames in on this thread, frames out on a writer thread.
fn serve(stream: Stream, state: Shared, peer: Option<u32>) {
    let Ok(out) = stream.try_clone() else { return };
    let (sender, frames) = mpsc::channel::<Frame>();
    let writer = std::thread::spawn(move || {
        // Everything already queued goes out in one write.
        let mut batch = io::BufWriter::with_capacity(256 << 10, &out);
        'send: for frame in &frames {
            if frame.write(&mut batch).is_err() {
                break;
            }
            while let Ok(more) = frames.try_recv() {
                if more.write(&mut batch).is_err() {
                    break 'send;
                }
            }
            if batch.flush().is_err() {
                break;
            }
        }
        drop(batch);
        let _ = out.shutdown(std::net::Shutdown::Both);
    });
    let client = {
        let mut state = lock(&state);
        state.next_client += 1;
        let client = state.next_client;
        state.clients.insert(client, sender.clone());
        state.alone_since = None;
        client
    };
    let mut input = stream;
    // Who is at the other end, once told: a session's program, or a process outside every session
    // (the app, a terminal of yours). Told now, while the caller waits for its welcome: typing
    // and ending a session get no answer, so a caller may be gone by the time they are read.
    // Unknown isn't kept: a program may connect before its session is in the list.
    let mut known: Option<Caller> = Some(caller(&state, peer)).filter(|who| !matches!(who, Caller::Unknown));
    while let Ok(Some(frame)) = Frame::read(&mut input) {
        match frame.kind {
            // Typing, Loomfox's typing and ending a session: from inside a session only into its
            // own sessions ([`may_touch`]), never as a person typing (so never into a trust
            // prompt); from an unknown caller, not at all.
            kind::TAKE | kind::INPUT | kind::INJECT | kind::KILL => {
                let who = match &known {
                    Some(who) => who.clone(),
                    None => {
                        let who = caller(&state, peer);
                        if !matches!(who, Caller::Unknown) {
                            known = Some(who.clone());
                        }
                        who
                    },
                };
                match gate(&state, client, &who, frame.kind, frame.id) {
                    Gate::Pass => handle(&state, client, &sender, frame),
                    Gate::Done => {},
                    Gate::Refused(why) => eprintln!("loomfox host: {} for session {} refused: {why}", kind_name(frame.kind), frame.id),
                }
            },
            kind::WHOAMI => {
                let answer = placed(&state, peer).map_or_else(|| json!({}), |(id, meta)| json!({ "session": id, "meta": meta }));
                let _ = sender.send(Frame::json(kind::IDENTITY, frame.id, &answer));
            },
            kind::KEEP => {
                let answer = match placed(&state, peer) {
                    // A host on a folder other than the app's keeps nothing ([`crate::may_serve`]).
                    _ if !loomfox_core::channel::vouching() => json!({ "ok": false, "why": "This session host keeps nothing: it serves another folder than the app's." }),
                    Some((_, meta)) => match crate::keep::keep(&meta, &frame.value()) {
                        Ok(()) => json!({ "ok": true }),
                        Err(why) => json!({ "ok": false, "why": why }),
                    },
                    // Outside every session, as the kernel tells it (no session host among the
                    // caller's parents, every one of them read): a post or message of yours from
                    // the command line, said to be from Terminal.
                    // Not one cut loose from what started it ([`caller`]): that may be what a
                    // session's program left running.
                    None if peer.is_some_and(|peer| loomfox_core::platform::under_a_session_host_of(peer) == Some(false))
                        && matches!(caller(&state, peer), Caller::Outside { .. }) =>
                    {
                        match crate::keep::keep_terminal(&frame.value()) {
                            Ok(()) => json!({ "ok": true }),
                            Err(why) => json!({ "ok": false, "why": why }),
                        }
                    },
                    None => json!({ "ok": false, "why": "Not in a session Loomfox started." }),
                };
                let _ = sender.send(Frame::json(kind::KEPT, frame.id, &answer));
            },
            // What starts a session from inside another is said in it (`spawned_by`, never the
            // caller's word): a session a bot's session started is never yours.
            // A session started from inside another starts as that one was started
            // ([`STARTED_WITH`]), never with the caller's word for it; one started by a caller no
            // one can name is no one's.
            kind::SPAWN => {
                let mut request = frame.value();
                let built = (peer == Some(std::process::id())).then(|| taken_wake(&request)).flatten();
                let mut chosen = false;
                if let Some(meta) = request.get_mut("meta").and_then(Value::as_object_mut) {
                    meta.remove("wake");
                    // Said by this host alone.
                    meta.remove("fenced");
                    chosen = meta.remove("chosen_agent").is_some_and(|chosen| chosen == true);
                }
                let who = caller(&state, peer);
                match built {
                    // A run this host builds for a `WAKE` ([`wake`]).
                    Some((mut spawned_by, fenced)) => {
                        // An agent the caller chose over the bot's own: not built from its settings.
                        if chosen && let Some(by) = spawned_by.as_object_mut() {
                            by.remove("built");
                        }
                        as_started_by(&who, &mut request);
                        if let Some(meta) = request.get_mut("meta").and_then(Value::as_object_mut) {
                            // For the app or a terminal of yours: as any start of theirs.
                            if !spawned_by.is_null() {
                                meta.insert("spawned_by".into(), spawned_by);
                            }
                            if fenced {
                                meta.insert("fenced".into(), json!(true));
                            }
                        }
                        spawn(&state, client, &sender, frame.id, &request);
                    },
                    // From inside a session, or from a caller no one can name: never a program
                    // of the caller's choosing. A session starts a bot's run with `WAKE`.
                    None if matches!(who, Caller::Session(..)) => {
                        let _ = sender.send(Frame::json(kind::SPAWNED, frame.id, &json!({ "error": "a session starts runs through the session host (WAKE), never a program of its own" })));
                    },
                    None if matches!(who, Caller::Unknown) => {
                        let _ = sender.send(Frame::json(kind::SPAWNED, frame.id, &json!({ "error": "this command's caller can't be told; run it from Terminal or start it in the Loomfox app" })));
                    },
                    None => {
                        let fenced = fenced_for(&who, peer);
                        as_started_by(&who, &mut request);
                        if let Some(meta) = request.get_mut("meta").and_then(Value::as_object_mut)
                            && fenced
                        {
                            meta.insert("fenced".into(), json!(true));
                        }
                        spawn(&state, client, &sender, frame.id, &request);
                    },
                }
            },
            kind::WAKE => {
                let who = caller(&state, peer);
                let fenced = fenced_for(&who, peer);
                let answer = match who {
                    Caller::Session(id, meta) => wake(&state, id, &meta, fenced, &frame.value()),
                    Caller::Outside { .. } => wake(&state, 0, &Value::Null, fenced, &frame.value()),
                    Caller::Unknown => json!({ "ok": false, "why": "Not in a session Loomfox started." }),
                };
                let _ = sender.send(Frame::json(kind::WOKEN, frame.id, &answer));
            },
            // Watching a session's screen: as typing into it ([`may_touch`]); a caller no one
            // can name, none.
            kind::ATTACH => {
                let who = caller(&state, peer);
                let target = lock(&state).sessions.get(&frame.id).map(|target| target.info.meta.clone());
                if may_watch(&who, frame.id, target.as_ref()) {
                    handle(&state, client, &sender, frame);
                } else {
                    eprintln!("loomfox host: watching session {} refused: not a session of the caller's", frame.id);
                    let _ = sender.send(Frame::json(kind::EXITED, frame.id, &json!({ "code": null, "gone": true })));
                }
            },
            _ => handle(&state, client, &sender, frame),
        }
    }
    {
        let mut state = lock(&state);
        state.clients.remove(&client);
        for session in state.sessions.values_mut() {
            session.watchers.retain(|(watcher, _)| *watcher != client);
            if session.active == Some(client) {
                session.active = session.watchers.last().map(|(watcher, _)| *watcher);
            }
        }
        if state.clients.is_empty() {
            state.alone_since = Some(Instant::now());
        }
    }
    drop(sender);
    let _ = writer.join();
}

/// The live session the process `peer` runs in, with its description: the nearest of `peer`
/// and its parents that is a session's program, else the session leading the `setsid` session
/// `peer` is in. None for a process outside every session (a terminal of yours, or one that left
/// its session), or one the kernel didn't name.
fn placed(state: &Shared, peer: Option<u32>) -> Option<(u64, Value)> {
    let peer = peer?;
    let lineage = loomfox_core::platform::lineage(peer);
    let leader = loomfox_core::platform::session_of(peer);
    let state = lock(state);
    let live = state.sessions.iter().filter(|(_, session)| session.info.exited.is_none()).map(|(id, session)| (*id, session.info.pid, &session.info.meta));
    let (id, mut meta) = nearest(&lineage, leader, live)?;
    if let (Some(session), Some(meta)) = (state.sessions.get(&id), meta.as_object_mut()) {
        meta.insert("started_with".into(), Value::Object(session.started_with.clone()));
    }
    Some((id, meta))
}

/// Who is at the other end of a connection, as the kernel tells it ([`caller`]).
#[derive(Clone, Debug)]
enum Caller {
    /// A program in one of this host's sessions (its id and description, as [`placed`] gives).
    Session(u64, Value),
    /// A process with no session host among its parents, every one of them read: the app (`app`,
    /// [`is_the_app`]), or a terminal of yours.
    Outside { app: bool },
    /// Neither can be told: under some session host but in none of this one's sessions, or a
    /// chain that can't be read.
    Unknown,
}

/// [`Caller`] for the process `peer`. Windows keeps no chain of parents to read: every caller
/// there is outside, as before.
///
/// One cut loose from what started it ([`loomfox_core::platform::cut_loose`]: its parent gone,
/// or a session of its own) may be what a session's program left running, so it is unknown,
/// unless it runs the app's own file (the app opened from the Finder, its background helper).
fn caller(state: &Shared, peer: Option<u32>) -> Caller {
    caller_with(state, peer, app_files())
}

/// [`caller`], with the app told by the files it may run (`apps`, [`app_files`]).
fn caller_with(state: &Shared, peer: Option<u32>, apps: &[std::path::PathBuf]) -> Caller {
    if let Some((id, meta)) = placed(state, peer) {
        return Caller::Session(id, meta);
    }
    if cfg!(windows) {
        return Caller::Outside { app: true };
    }
    let Some(peer) = peer else { return Caller::Unknown };
    let app = is_the_app(peer, apps);
    match loomfox_core::platform::under_a_session_host_of(peer) {
        Some(false) if app || (loomfox_core::platform::cut_loose(peer) == Some(false) && anchored(peer)) => Caller::Outside { app },
        _ => Caller::Unknown,
    }
}

/// Whether `peer` was started from a terminal, a login or the app with nothing cut loose on the
/// way ([`loomfox_core::platform::anchored`]). Debug builds (tests) count this host's own
/// parents, now and when it started, as a terminal: the test that runs both, with or without
/// a terminal above it.
fn anchored(peer: u32) -> bool {
    let own = if cfg!(debug_assertions) { loomfox_core::platform::lineage(std::process::id()) } else { Vec::new() };
    let then = if cfg!(debug_assertions) { started_under() } else { &[] };
    loomfox_core::platform::anchored_with(peer, &|pid| (own.contains(&pid) || then.contains(&pid)) && pid != std::process::id()) == Some(true)
}

/// This host's parents when it started (itself first), kept from its start on.
fn started_under() -> &'static [u32] {
    static UNDER: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    UNDER.get_or_init(|| loomfox_core::platform::lineage(std::process::id()))
}

/// The process that started this host, as it was when it started.
fn starter() -> Option<u32> {
    static STARTER: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *STARTER.get_or_init(|| loomfox_core::platform::lineage(std::process::id()).get(1).copied())
}

/// Whether the process `peer` is the app: this host's own process (a host the app runs in
/// itself), or one that runs one of the app's own files (`apps`, [`app_files`]), by the file on
/// disk, never its name, now or when it was seen before ([`runs_the_app`]). Debug builds (tests, whose hosts the test starts) count the process
/// that started this host too, while it is still its parent; a release build doesn't, as the
/// command line a bot runs outside its session may start the host.
fn is_the_app(peer: u32, apps: &[std::path::PathBuf]) -> bool {
    if peer == std::process::id() {
        return true;
    }
    if cfg!(debug_assertions) && starter().is_some_and(|starter| starter == peer && loomfox_core::platform::lineage(std::process::id()).get(1) == Some(&peer)) {
        return true;
    }
    runs_the_app(peer, apps)
}

/// The files the app is, beside the one this host runs (as the kernel resolved it): this one
/// when it is the app (`loomfox-app session-host`); else the app next to the command line, in
/// the same folder (a build) or in the bundle the command line is in
/// (`Loomfox.app/Contents/Resources/bin/loomfox`, the app at `Contents/MacOS/loomfox-app`).
fn app_files() -> &'static [std::path::PathBuf] {
    static APPS: std::sync::OnceLock<Vec<std::path::PathBuf>> = std::sync::OnceLock::new();
    APPS.get_or_init(|| {
        let Some(exe) = std::env::current_exe().ok().and_then(|exe| std::fs::canonicalize(exe).ok()) else { return Vec::new() };
        let app = format!("loomfox-app{}", std::env::consts::EXE_SUFFIX);
        let mut apps = Vec::new();
        if exe.file_name().is_some_and(|name| name == app.as_str()) {
            apps.push(exe.clone());
        }
        if let Some(dir) = exe.parent() {
            apps.push(dir.join(&app));
            if let Some(contents) = dir.parent().and_then(Path::parent).filter(|contents| contents.ends_with("Contents")) {
                apps.push(contents.join("MacOS").join(&app));
            }
        }
        if cfg!(target_os = "macos") {
            apps.push(std::path::PathBuf::from("/Applications/Loomfox.app/Contents/MacOS").join(&app));
        }
        apps.dedup();
        apps.retain(|path| path.is_file());
        apps
    })
}

/// The processes seen running one of the app's files ([`is_the_app`]), by pid and when each
/// started (pids are used again), with the file each ran as the kernel holds it
/// ([`loomfox_core::platform::exe_identity`]): each stays the app while it runs that file, after
/// an update moves or replaces it on disk, and no longer once it runs another program.
type KnownApps = std::collections::HashMap<(u32, String), (u64, u64)>;

fn known_apps() -> &'static Mutex<KnownApps> {
    static KNOWN: std::sync::OnceLock<Mutex<KnownApps>> = std::sync::OnceLock::new();
    KNOWN.get_or_init(Default::default)
}

/// Whether `peer` runs one of the app's files (`apps`) now, or ran the file it still runs when
/// it was seen before ([`known_apps`]); a match is kept. A process running one of the app's
/// helper subcommands ([`loomfox_core::platform::HELPER_COMMANDS`]), or whose arguments can't be
/// read, is never the app.
fn runs_the_app(peer: u32, apps: &[std::path::PathBuf]) -> bool {
    let helper = loomfox_core::platform::args_of(peer).is_none_or(|args| args.get(1).is_some_and(|command| loomfox_core::platform::HELPER_COMMANDS.contains(&command.as_str())));
    let (Some(born), Some(image)) = (loomfox_core::platform::process_born(peer), loomfox_core::platform::exe_identity(peer)) else { return false };
    let mut known = known_apps().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = (peer, born);
    if helper {
        known.remove(&key);
        return false;
    }
    match known.get(&key) {
        Some(seen) if *seen == image => return true,
        Some(_) => {
            known.remove(&key);
        },
        None => {},
    }
    let runs = apps.iter().any(|app| loomfox_core::platform::runs_file(peer, app));
    if runs {
        known.insert(key, image);
    }
    runs
}

/// Whether the program in session `own` (described by `meta`) may type into, or end, session
/// `target` (described by `target_meta`): its own, one it started, another of its own bot's, or
/// (in a session of yours, with no bot and started by nothing else) another of yours. A shell
/// tab is no one's: only its own and those it started.
fn may_touch(own: u64, meta: &Value, target: u64, target_meta: &Value) -> bool {
    let fox = |meta: &Value| meta["fox"].as_str().unwrap_or_default().to_string();
    let yours = |meta: &Value| fox(meta).is_empty() && meta.get("spawned_by").is_none();
    if target == own || target_meta["spawned_by"]["session"].as_u64() == Some(own) {
        return true;
    }
    // Started by another than its own bot (a bot's session waking another bot), or by a caller
    // no one can name: its own and those it started only, and no one else's as its bot's.
    if meta["launch"] == "shell" || lent(meta) {
        return false;
    }
    let bot = fox(meta);
    if !bot.is_empty() {
        return bot != loomfox_core::fox::GOD && fox(target_meta) == bot && !lent(target_meta);
    }
    yours(meta) && yours(target_meta)
}

/// Whether the session `target_meta` describes is a run this host built ([`wake`]) as another
/// bot than the one of the session `meta` describes.
fn built_for_another(meta: &Value, target_meta: &Value) -> bool {
    target_meta["spawned_by"]["built"] == true && target_meta["fox"].as_str().unwrap_or_default() != meta["fox"].as_str().unwrap_or_default()
}

/// Whether caller `who` may watch session `target` (described by `target_meta`; None: no such
/// session, which every caller is told): the app and a terminal of yours any, a session those
/// it may type into ([`may_touch`]), a caller no one can name none.
fn may_watch(who: &Caller, target: u64, target_meta: Option<&Value>) -> bool {
    match (who, target_meta) {
        (Caller::Unknown, _) => false,
        (Caller::Outside { .. }, _) | (_, None) => true,
        (Caller::Session(own, meta), Some(target_meta)) => may_touch(*own, meta, target, target_meta),
    }
}

/// Whether the session `meta` describes is lent: started by another than its own bot, by a
/// caller no one can name, or (said by this host, `lent`) by a session that was lent itself,
/// however many steps down.
pub(crate) fn lent(meta: &Value) -> bool {
    let by = &meta["spawned_by"];
    by["unknown"] == true || by["lent"] == true || (meta.get("spawned_by").is_some() && by["fox"].as_str().unwrap_or_default() != meta["fox"].as_str().unwrap_or_default())
}

/// The runs this host is building for a session's `WAKE` ([`wake`]), by a secret it adds to
/// their `SPAWN` ([`crate::client::WAKE_SECRET`]): what each one's `spawned_by` is to say.
/// And whether the run is fenced ([`fenced_for`]).
type Wakes = HashMap<String, (Value, bool)>;

fn wakes() -> &'static Mutex<Wakes> {
    static WAKES: std::sync::OnceLock<Mutex<Wakes>> = std::sync::OnceLock::new();
    WAKES.get_or_init(Default::default)
}

/// The `spawned_by` (and whether it is fenced) a `SPAWN` from this host's own process carries
/// for a run it builds for a `WAKE`, by its secret; None for any other.
fn taken_wake(request: &Value) -> Option<(Value, bool)> {
    let secret = request["meta"]["wake"].as_str()?.to_string();
    wakes().lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&secret).cloned()
}

/// Carries out a `WAKE` from session `own` (described by `meta`; Null for the app or a terminal
/// of yours): the run is built here from the bot's own settings ([`crate::summon::run_wake`]),
/// and says it was (`spawned_by.built`), who it was for, whether that session was lent, and
/// whether it is `fenced`.
fn wake(state: &Shared, own: u64, meta: &Value, fenced: bool, request: &Value) -> Value {
    let dir = lock(state).dir.clone();
    let Some(secret) = loomfox_core::host_start::secret() else { return json!({ "ok": false, "why": "No randomness for the run's secret." }) };
    let spawned_by = if meta.is_null() {
        Value::Null
    } else {
        let mut by = json!({ "session": own, "fox": meta["fox"], "file": meta["session"], "built": true });
        if lent(meta) {
            by["lent"] = json!(true);
        }
        by
    };
    wakes().lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(secret.clone(), (spawned_by, fenced));
    let answer = crate::client::WAKE_SECRET.with(|cell| {
        *cell.borrow_mut() = Some(secret.clone());
        let answer = crate::summon::run_wake(&dir, meta, request);
        *cell.borrow_mut() = None;
        answer
    });
    wakes().lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&secret);
    answer
}

/// Whether the session `meta` describes counts as its bot's: not [`lent`], or lent but built by
/// this host from the bot's own settings (`spawned_by.built`, [`wake`]).
pub(crate) fn as_its_bot(meta: &Value) -> bool {
    !lent(meta) || meta["spawned_by"]["built"] == true
}

/// Whether a run started for caller `who` (process `peer`) is one Loomfox's fence closes in
/// (`fenced` in its description): every run a session or a caller no one can name asks for,
/// and every one a sandboxed process asks for ([`loomfox_core::platform::is_sandboxed`]).
fn fenced_for(who: &Caller, peer: Option<u32>) -> bool {
    matches!(who, Caller::Session(..) | Caller::Unknown) || peer.is_some_and(|pid| pid != std::process::id() && loomfox_core::platform::is_sandboxed(pid))
}

/// Says in a `SPAWN` `request` who started it (`spawned_by`, the caller's word for it dropped):
/// the session `who` is in, or `unknown` for a caller no one can name. From inside a session it
/// starts as that session was started ([`STARTED_WITH`]).
fn as_started_by(who: &Caller, request: &mut Value) {
    // A request with no description, or one that isn't one, gets an empty one: who started it
    // is always said, so a missing one never reads as yours.
    if !request.is_object() {
        *request = json!({});
    }
    if !request["meta"].is_object() {
        request["meta"] = json!({});
    }
    if let Some(meta) = request.get_mut("meta").and_then(Value::as_object_mut) {
        meta.remove("spawned_by");
        match who {
            Caller::Session(id, by) => {
                let mut spawned_by = json!({ "session": id, "fox": by["fox"], "file": by["session"] });
                if lent(by) {
                    spawned_by["lent"] = json!(true);
                }
                meta.insert("spawned_by".into(), spawned_by);
            },
            Caller::Unknown => {
                meta.insert("spawned_by".into(), json!({ "unknown": true }));
            },
            Caller::Outside { .. } => {},
        }
    }
    if let Caller::Session(_, by) = who
        && let Some(env) = request.get_mut("env").and_then(Value::as_object_mut)
    {
        for key in STARTED_WITH {
            match by["started_with"].get(key) {
                Some(value) => env.insert(key.to_string(), value.clone()),
                None => env.remove(key),
            };
        }
    }
}

/// What a `TAKE`, `INPUT`, `INJECT` or `KILL` (`kind`) for session `id` from `who` comes to.
#[derive(Debug, PartialEq, Eq)]
enum Gate {
    /// Carried out as the app's would be.
    Pass,
    /// Carried out here (a session's `TAKE`: the input, never as someone typing).
    Done,
    Refused(&'static str),
}

fn gate(state: &Shared, client: u64, who: &Caller, kind: u8, id: u64) -> Gate {
    let (own, meta) = match who {
        Caller::Outside { app: true } => return Gate::Pass,
        Caller::Unknown => return Gate::Refused("the caller is in no session this host can name"),
        // A terminal of yours touches any session, but never types into a trust prompt or a
        // question its agent asks (a permission, a choice): only the app answers those.
        Caller::Outside { app: false } => {
            if matches!(kind, kind::INPUT | kind::INJECT) && asks_you(state, id) {
                return Gate::Refused("its agent is asking you something, which only the app answers");
            }
            (0, &Value::Null)
        },
        Caller::Session(own, meta) => (*own, meta),
    };
    let mut guard = lock(state);
    let Some(target) = guard.sessions.get_mut(&id) else { return Gate::Refused("no such session") };
    if !meta.is_null() && !may_touch(own, meta, id, &target.info.meta) {
        return Gate::Refused("not a session of the caller's");
    }
    // A run built for another bot is that bot's: the session that asked for it may end it, not
    // type into it.
    if !meta.is_null() && matches!(kind, kind::TAKE | kind::INPUT | kind::INJECT) && built_for_another(meta, &target.info.meta) {
        return Gate::Refused("a run built for another bot takes no typing from the session that asked for it");
    }
    match kind {
        // A terminal of yours types as you do; only into a trust prompt it can't (below).
        kind::TAKE if meta.is_null() => Gate::Pass,
        kind::TAKE => {
            if target.watchers.iter().any(|(watcher, _)| *watcher == client) {
                target.active = Some(client);
            }
            Gate::Done
        },
        kind::INPUT if target.trust_pending => Gate::Refused("it is at a trust prompt, which only you answer"),
        _ => Gate::Pass,
    }
}

/// Whether session `id`'s agent waits on you (Needs you in its session file: a permission, a
/// choice, its trust prompt), as its hooks and the host's own reading of its screen say.
fn asks_you(state: &Shared, id: u64) -> bool {
    let (file, trust) = {
        let guard = lock(state);
        let Some(session) = guard.sessions.get(&id) else { return false };
        (session.info.meta["session"].as_str().map(PathBuf::from), session.trust_pending)
    };
    trust || file.and_then(|file| session::read(&file).ok()).and_then(|records| session::latest_status(&records)) == Some(loomfox_agents::SessionStatus::NeedsYou)
}

fn kind_name(kind: u8) -> &'static str {
    match kind {
        kind::TAKE | kind::INPUT => "input",
        kind::INJECT => "Loomfox's typing",
        kind::KILL => "ending it",
        _ => "that",
    }
}

/// Of the `live` sessions (id, program's pid, description), the one whose program is the first
/// of `lineage` (a process, then the ones it was started under), else the one leading `leader`.
pub(crate) fn nearest<'a>(lineage: &[u32], leader: Option<u32>, live: impl Iterator<Item = (u64, u32, &'a Value)>) -> Option<(u64, Value)> {
    let live: Vec<(u64, u32, &Value)> = live.filter(|(_, pid, _)| *pid > 1).collect();
    lineage.iter().copied().chain(leader).find_map(|pid| live.iter().find(|(_, program, _)| *program == pid)).map(|(id, _, meta)| (*id, (*meta).clone()))
}

fn handle(state: &Shared, client: u64, sender: &Sender<Frame>, frame: Frame) {
    match frame.kind {
        kind::HELLO => {
            // `identity`: this host answers WHOAMI and KEEP; `wake`: WAKE.
            let mut welcome = json!({ "version": VERSION, "pid": std::process::id(), "identity": true, "wake": true });
            if let Some(build) = crate::host_build() {
                welcome["build"] = build.into();
            }
            let _ = sender.send(Frame::json(kind::WELCOME, 0, &welcome));
        },
        kind::LIST => {
            let list: Vec<Value> = lock(state)
                .sessions
                .values()
                // One the app closed is gone for it, though its program has a moment to exit.
                .filter(|session| !session.killed)
                .map(|session| {
                    let idle = session.last_typed.elapsed().as_millis().min(u64::MAX as u128) as u64;
                    let ms = |at: Option<std::time::SystemTime>| {
                        at.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |at| at.as_millis().min(u64::MAX as u128) as u64)
                    };
                    let typed = &session.typed;
                    Info {
                        input_idle_ms: Some(idle),
                        last_input_ms: Some(ms(typed.at())),
                        draft: Some(typed.draft.is_some()),
                        sent_ms: Some(ms(typed.sent)),
                        at_trust: session.trust_pending,
                        ..session.info.clone()
                    }
                    .to_json()
                })
                .collect();
            let _ = sender.send(Frame::json(kind::SESSIONS, 0, &Value::Array(list)));
        },
        kind::SPAWN => spawn(state, client, sender, frame.id, &frame.value()),
        kind::ATTACH => attach(state, client, sender, frame.id),
        kind::TAKE => {
            if let Some(session) = lock(state).sessions.get_mut(&frame.id)
                && session.watchers.iter().any(|(watcher, _)| *watcher == client)
            {
                session.active = Some(client);
                session.taking = Some(client);
            }
        },
        kind::INPUT => {
            let input = lock(state)
                .sessions
                .get_mut(&frame.id)
                .filter(|session| session.active == Some(client))
                .and_then(|session| {
                    // Typed by a person (TAKE came first), not a terminal's answer to the program's
                    // query (cursor position, colours, device attributes): only that answers a
                    // trust prompt.
                    let typed = session.taking == Some(client);
                    if typed {
                        session.taking = None;
                        session.last_typed = Instant::now();
                        session.lane.typed();
                        session.typed.key(&frame.body, std::time::SystemTime::now());
                    }
                    // Only a key that answers the prompt does (Enter, a number, Esc): not a mouse
                    // report or a scroll over the tab.
                    let answering = typed && session.trust_pending && answers_prompt(&frame.body);
                    let answered = answering
                        .then(|| {
                            session.trust_pending = false;
                            session.info.meta["session"].as_str().map(PathBuf::from)
                        })
                        .flatten();
                    let held = if answering { std::mem::take(&mut session.held) } else { Vec::new() };
                    session.input.clone().map(|input| (input, answered, held))
                });
            if let Some((_, Some(file), _)) = &input {
                answer_trust(file);
            }
            if let Some((input, _, held)) = input {
                let flush = input.clone();
                if !input.push(frame.body) {
                    eprintln!("loomfox host: input for session {} dropped: its program isn't reading, or has closed", frame.id);
                }
                // What waited for your answer goes in once the agent has drawn what follows it.
                if !held.is_empty() {
                    std::thread::spawn(move || {
                        std::thread::sleep(HELD_AFTER);
                        for bytes in held {
                            let _ = flush.push(bytes);
                        }
                    });
                }
            }
        },
        kind::INJECT => {
            let mut guard = lock(state);
            let Some(session) = guard.sessions.get_mut(&frame.id).filter(|session| session.watchers.iter().any(|(watcher, _)| *watcher == client))
            else {
                return;
            };
            // Nothing Loomfox sends (mail, a first prompt) ever goes into a trust prompt: only
            // you answer it, in the tab.
            if session.trust_pending {
                eprintln!("loomfox host: input for session {} held: it is at a trust prompt", frame.id);
                session.held.push(frame.body);
                return;
            }
            session.active = Some(client);
            let input = session.input.clone();
            drop(guard);
            if let Some(input) = input
                && !input.push(frame.body)
            {
                eprintln!("loomfox host: input for session {} dropped: its program isn't reading, or has closed", frame.id);
            }
        },
        kind::RESIZE => {
            if let Some(size) = size_from(&frame.value()) {
                let mut state = lock(state);
                if let Some(session) = state.sessions.get_mut(&frame.id)
                    && session.active == Some(client)
                {
                    session.info.size = size;
                    if let Some(pty) = session.pty.as_mut() {
                        pty.resize(size);
                    }
                }
            }
        },
        kind::KILL => kill(state, frame.id),
        _ => {},
    }
}

/// Starts a program; `token` names the request in the `Spawned` reply, which comes before any
/// of its output. The asking app watches it from the start.
fn spawn(state: &Shared, client: u64, sender: &Sender<Frame>, token: u64, request: &Value) {
    let reply = |value: Value| {
        let _ = sender.send(Frame::json(kind::SPAWNED, token, &value));
    };
    // `mut` only for the unix shims below.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let Some(mut spec) = spec_from(request) else {
        return reply(json!({ "error": "bad spawn request" }));
    };
    // A tab with a session file gets Loomfox's `claude` and `codex` wrappers first on its PATH:
    // an agent typed into it reports through the same hooks as one Loomfox started.
    #[cfg(unix)]
    if request["meta"]["session"].as_str().is_some()
        && let Some(shims) = std::env::current_exe().ok().and_then(|exe| crate::shims::install(&exe))
    {
        let added = crate::shims::tab_env(&spec.env, &spec.program, &shims);
        spec.env.extend(added);
    }
    let size = size_from(&request["size"]).unwrap_or_default();
    // Its run is this host's before the program can end (and rewrite the record).
    if let Some(file) = request["meta"]["session"].as_str() {
        let dir = lock(state).dir.clone();
        loomfox_core::run_end::claim(Path::new(file), loomfox_core::run_end::host_owner(&dir));
    }
    let mut pty = match HostPty::spawn(&spec, size) {
        Ok(pty) => pty,
        Err(error) => return reply(json!({ "error": error.to_string() })),
    };
    let (Ok(output), Ok(input), Some(exit)) = (pty.output(), pty.input(), pty.take_exit()) else {
        return reply(json!({ "error": "could not open the terminal" }));
    };
    let pid = pty.pid();
    let lane = Lane::default();
    lane.opened();
    let mut guard = lock(state);
    guard.next_id += 1;
    let id = guard.next_id;
    let info =
        Info { id, pid, program: spec.program.clone(), size, exited: None, meta: request["meta"].clone(), input_idle_ms: None, last_input_ms: None, draft: None, sent_ms: None, at_trust: false };
    reply(json!({ "info": info.to_json() }));
    guard.ending += 1;
    guard.sessions.insert(
        id,
        Session {
            info,
            ring: VecDeque::new(),
            pty: Some(pty),
            input: Some(Typing::start(input)),
            lane: lane.clone(),
            watchers: vec![(client, sender.clone())],
            active: Some(client),
            killed: false,
            ended: Arc::default(),
            trust_asked: false,
            trust_pending: false,
            held: Vec::new(),
            last_typed: Instant::now(),
            typed: Typed::default(),
            taking: None,
            output_seq: 0,
            last_output: Instant::now(),
            checked: (0, None),
            started_with: STARTED_WITH
                .iter()
                .filter_map(|key| spec.env.get(*key).cloned().or_else(|| std::env::var(key).ok()).map(|value| (key.to_string(), Value::String(value))))
                .collect(),
        },
    );
    drop(guard);
    let reader = {
        let state = state.clone();
        std::thread::spawn(move || pump(&state, id, &lane, output))
    };
    let state = state.clone();
    std::thread::spawn(move || wait(&state, id, exit, reader));
}

fn spec_from(request: &Value) -> Option<SpawnSpec> {
    let strings = |value: &Value| -> Option<Vec<String>> {
        value.as_array()?.iter().map(|item| item.as_str().map(str::to_string)).collect()
    };
    let env = request["env"]
        .as_object()?
        .iter()
        .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
        .collect();
    Some(SpawnSpec {
        program: request["program"].as_str()?.to_string(),
        args: strings(&request["args"])?,
        cwd: PathBuf::from(request["cwd"].as_str()?),
        env,
        title: None,
    })
}

/// Copies the program's output into the ring and to the watching apps.
fn pump(state: &Shared, id: u64, lane: &Lane, mut output: Box<dyn PtyOutput>) {
    let mut buffer = vec![0; 64 * 1024];
    let mut priority = Priority::default();
    loop {
        let mut n = match output.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            // EIO once the program and everything it started have closed the terminal.
            Err(_) => break,
        };
        // In a flood, wait for one of the lanes' cores, then take everything waiting by now in
        // the same go: the lock and the wakeups below happen once per batch, not once per KB.
        let _core = lane.work(&mut priority);
        while buffer.len() - n >= 4096 && output.ready() {
            match output.read(&mut buffer[n..]) {
                Ok(0) | Err(_) => break,
                Ok(more) => n += more,
            }
        }
        let bytes = &buffer[..n];
        let mut guard = lock(state);
        let Some(session) = guard.sessions.get_mut(&id) else { break };
        session.ring.extend(bytes);
        session.output_seq += 1;
        session.last_output = Instant::now();
        let over = session.ring.len().saturating_sub(RING);
        session.ring.drain(..over);
        session.watchers.retain(|(_, watcher)| watcher.send(Frame::new(kind::OUTPUT, id, bytes.to_vec())).is_ok());
        // Claude Code's and Codex's first-run trust prompts come before any hook can say so:
        // the session shows as Needs you. Loomfox never answers them.
        let file = session.info.meta["session"].as_str().map(PathBuf::from);
        // Only the new bytes and what came just before them: a prompt drawn over several reads
        // is still whole, and the cost no longer grows with the saved output.
        let window: Option<Vec<u8>> = (!session.trust_asked && file.is_some()).then(|| trust_window(&session.ring, n));
        drop(guard);
        let asked = window.as_deref().and_then(asks_trust);
        if let Some(detail) = asked {
            match lock(state).sessions.get_mut(&id) {
                Some(session) if !session.trust_asked => {
                    session.trust_asked = true;
                    session.trust_pending = true;
                },
                _ => continue,
            }
            if let Some(path) = file {
                let status = SessionEvent::Status { status: loomfox_agents::SessionStatus::NeedsYou, detail: Some(detail.to_string()) };
                let _ = loomfox_agents::session::append(&path, status);
                // A bot's session: asked in Needs you, as Folder access.
                let meta = lock(state).sessions.get(&id).map(|session| session.info.meta.clone()).unwrap_or_default();
                let agent = if detail == CODEX_TRUST_DETAIL { "Codex" } else { "Claude Code" };
                crate::summon::trust_prompt_seen(&path, &meta, agent);
            }
        }
    }
}

/// A key typed at a trust prompt answers it: unless a hook has spoken since, its Needs you
/// gives way to Idle (the agent's own hooks say what comes next).
fn answer_trust(file: &Path) {
    let latest = session::read(file).ok().and_then(|records| {
        records.iter().rev().find_map(|record| match &record.event {
            SessionEvent::Status { status, detail } => Some((*status, detail.clone())),
            _ => None,
        })
    });
    let trust = matches!(&latest, Some((loomfox_agents::SessionStatus::NeedsYou, Some(detail))) if detail == TRUST_DETAIL || detail == CODEX_TRUST_DETAIL);
    if trust {
        let _ = session::append(file, SessionEvent::Status { status: loomfox_agents::SessionStatus::Idle, detail: Some("trust answered".into()) });
    }
}

/// Whether `bytes`, typed by you at a trust prompt, answer it: Enter, a number, `y`/`n`, or Esc
/// alone. A mouse report, a scroll or a focus change over the tab doesn't.
fn answers_prompt(bytes: &[u8]) -> bool {
    match bytes {
        [0x1b] => true,
        [b'0'..=b'9' | b'y' | b'Y' | b'n' | b'N'] => true,
        _ => !bytes.starts_with(b"\x1b[") && bytes.iter().any(|byte| matches!(byte, b'\r' | b'\n')),
    }
}

/// How long after you answer a trust prompt what Loomfox held for it is typed in.
const HELD_AFTER: Duration = Duration::from_millis(1500);

/// How much earlier output the trust scan looks at with each read.
const TRUST_TAIL: usize = 16 << 10;

/// What to look for a trust prompt in after a read of `new` bytes: those and the tail before
/// them, never the whole saved output.
fn trust_window(ring: &std::collections::VecDeque<u8>, new: usize) -> Vec<u8> {
    let start = ring.len().saturating_sub(new + TRUST_TAIL);
    ring.range(start..).copied().collect()
}

/// What a session at Claude Code's trust prompt says it needs.
pub const TRUST_DETAIL: &str = "Claude Code asks you to trust this folder once";
/// What a session at Codex's trust prompt says it needs. Answering it writes ~/.codex; a
/// project trusted in Loomfox never shows it (`worker::codex_trust_args`).
pub const CODEX_TRUST_DETAIL: &str =
    "Codex asks you to trust this folder once. Trust this project in Loomfox to let its bots start unattended.";

/// Which agent's workspace trust prompt `output` (a terminal's raw output) shows, as what the
/// session needs. Escape sequences and spacing are dropped first: the screen is drawn with
/// cursor moves between words.
pub fn asks_trust(output: &[u8]) -> Option<&'static str> {
    let mut text = String::with_capacity(output.len());
    let mut chars = String::from_utf8_lossy(output).into_owned();
    chars.retain(|c| c != '\r');
    let mut iter = chars.chars().peekable();
    while let Some(c) = iter.next() {
        if c == '\u{1b}' {
            // CSI: ESC [ params final; OSC: ESC ] ... BEL or ESC \; others: one more char.
            match iter.next() {
                Some('[') => {
                    for next in iter.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                },
                Some(']') => {
                    while let Some(next) = iter.next() {
                        if next == '\u{7}' || (next == '\u{1b}' && iter.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                },
                _ => {},
            }
            continue;
        }
        if !c.is_whitespace() {
            text.push(c);
        }
    }
    if text.to_lowercase().contains("yes,itrustthisfolder") {
        Some(TRUST_DETAIL)
    } else if text.contains("Trustthisfolder?") && text.contains("Trustandcontinue") {
        Some(CODEX_TRUST_DETAIL)
    } else {
        None
    }
}

/// Waits for the program to exit, then records it: in the session, to the watching apps, and
/// as the exit line of the tab's session file.
fn wait(state: &Shared, id: u64, exit: PtyExit, reader: std::thread::JoinHandle<()>) {
    record_exit(state, id, exit, reader);
    let mut state = lock(state);
    state.ending = state.ending.saturating_sub(1);
}

fn record_exit(state: &Shared, id: u64, exit: PtyExit, reader: std::thread::JoinHandle<()>) {
    let code = exit.wait();
    // On Windows the output ends only once the console is closed, which the program's exit
    // doesn't do: close it now, so the last output arrives before EXITED is sent.
    if cfg!(windows) {
        let pty = lock(state).sessions.get_mut(&id).and_then(|session| session.pty.take());
        drop(pty);
    }
    // Let the last output arrive first (it can't once nothing holds the terminal open, but a
    // background job may keep it open: don't wait for that).
    let deadline = Instant::now() + Duration::from_millis(if cfg!(windows) { 1000 } else { 300 });
    while !reader.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    // Its end is on file before anyone is told it exited: a session neither running nor ended
    // reads as lost with its host, and would be resumed, or mailed, though it is over.
    let how = {
        let state = lock(state);
        let Some(session) = state.sessions.get(&id) else { return };
        let how = if session.killed {
            loomfox_core::run_end::How::Closed
        } else if state.stopping {
            loomfox_core::run_end::How::HostLost
        } else {
            loomfox_core::run_end::How::Exited(code)
        };
        session_file(session).map(|file| (file, session.ended.clone(), how))
    };
    if let Some((file, ended, how)) = how {
        record_end(&file, &ended, how);
    }
    let (pty, session_file, skills, at_trust) = {
        let mut state = lock(state);
        let Some(session) = state.sessions.get_mut(&id) else { return };
        let killed = session.killed;
        // Ended by itself at a trust prompt nobody answered, woken by a channel post: where.
        let at_trust = (session.trust_pending && !killed)
            .then(|| (session.info.meta["channel"].as_str().map(str::to_string), session.info.meta["thread"].as_str().map(str::to_string)));
        session.info.exited = Some(code);
        session.input = None;
        let exited = json!({ "code": code });
        session.watchers.retain(|(_, watcher)| watcher.send(Frame::json(kind::EXITED, id, &exited)).is_ok());
        let file = session_file(session);
        let pty = session.pty.take();
        if session.killed {
            state.sessions.remove(&id);
        }
        (pty, file, state.skills.clone(), at_trust)
    };
    // Dropping the PTY closes it (the program is already reaped).
    drop(pty);
    if let Some(path) = session_file {
        if let Some((Some(channel), Some(thread))) = &at_trust {
            crate::summon::trust_stop_note(&path, channel, thread);
        }
        // The session's skill plugin, if it had one, is named after its session file.
        if let Some(id) = path.file_stem() {
            loomfox_core::session_skills::remove(&skills, &id.to_string_lossy());
        }
        // A Devin tab's settings copy: what was changed in the tab goes back to the user's config.
        loomfox_agents::devin::finish_session(&path);
    }
}

fn session_file(session: &Session) -> Option<PathBuf> {
    session.info.meta["session"].as_str().map(PathBuf::from)
}

/// Puts a session's end on file, once: its exit line and its run's end, as `how`, unless it was
/// ended for a reason already there (an app's Close, its folder gone), which stands. What
/// couldn't be written is tried again when its program exits.
fn record_end(file: &Path, ended: &Mutex<bool>, how: loomfox_core::run_end::How) {
    use loomfox_core::run_end::{How, end_session, exit_line};
    let mut ended = ended.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if *ended {
        return;
    }
    let how = exit_line(file).map_or(how, |(code, said)| How::from_line(code, said.as_deref()));
    end_session(file, how);
    *ended = exit_line(file).is_some();
}

/// Ends a session: hangs up on a running program (then kills it if it stays), or forgets an
/// exited one. Its end is on file first: from here on it isn't listed, though its program may
/// take until [`KILL_GRACE`] to go.
fn kill(state: &Shared, id: u64) {
    let running = {
        let state = lock(state);
        let Some(session) = state.sessions.get(&id) else { return };
        session.info.exited.is_none().then(|| session_file(session).map(|file| (file, session.ended.clone()))).flatten()
    };
    if let Some((file, ended)) = running {
        record_end(&file, &ended, loomfox_core::run_end::How::Closed);
    }
    let process = {
        let mut state = lock(state);
        let Some(session) = state.sessions.get_mut(&id) else { return };
        if session.info.exited.is_some() {
            state.sessions.remove(&id);
            return;
        }
        session.killed = true;
        let Some(process) = session.pty.as_ref().map(HostPty::process) else { return };
        process
    };
    process.hang_up();
    let state = state.clone();
    std::thread::spawn(move || {
        std::thread::sleep(KILL_GRACE);
        if lock(&state).sessions.get(&id).is_some_and(|session| session.info.exited.is_none()) {
            process.kill();
        }
    });
}

/// Replays the session's output to `client`, then streams it; the program is told to redraw
/// (SIGWINCH), since a screen rebuilt from the last 2 MB may be partial.
fn attach(state: &Shared, client: u64, sender: &Sender<Frame>, id: u64) {
    {
        let mut state = lock(state);
        let Some(session) = state.sessions.get_mut(&id) else {
            let _ = sender.send(Frame::json(kind::EXITED, id, &json!({ "code": null, "gone": true })));
            return;
        };
        session.watchers.retain(|(watcher, _)| *watcher != client);
        let (front, back) = session.ring.as_slices();
        let _ = sender.send(Frame::new(kind::REPLAY, id, [front, back].concat()));
        if let Some(code) = session.info.exited {
            let _ = sender.send(Frame::json(kind::EXITED, id, &json!({ "code": code })));
        } else {
            session.watchers.push((client, sender.clone()));
            session.active = Some(client);
            if let Some(pty) = session.pty.as_ref() {
                pty.redraw();
            }
        }
    }
}

/// How often the choice watcher looks, and how long output must be quiet before it does.
const WATCH_EVERY: Duration = Duration::from_secs(1);
const SETTLED: Duration = Duration::from_millis(400);

/// Marks a session Needs you while its screen shows a choice (Claude Code's permission dialog,
/// Codex's command approval), and back to what it was once the choice is gone. Codex says nothing
/// when it asks, and a Claude Code dialog can come after its turn ended, so neither would show
/// otherwise. A screen is looked at once its output has changed and settled, or when the session
/// file changed (a status update), never answered.
fn watch_choices(state: &Shared) {
    loop {
        std::thread::sleep(WATCH_EVERY);
        let due: Vec<(PathBuf, Info, Vec<u8>)> = {
            let mut guard = lock(state);
            guard
                .sessions
                .values_mut()
                .filter(|session| session.pty.is_some())
                .filter_map(|session| {
                    let file = PathBuf::from(session.info.meta["session"].as_str()?);
                    let mtime = fs::metadata(&file).and_then(|meta| meta.modified()).ok();
                    let output = session.output_seq != session.checked.0 && session.last_output.elapsed() >= SETTLED;
                    if !output && mtime == session.checked.1 {
                        return None;
                    }
                    session.checked = (session.output_seq, mtime);
                    Some((file, session.info.clone(), session.ring.iter().copied().collect()))
                })
                .collect()
        };
        for (file, info, output) in due {
            let screen = screen_text(&info, &output);
            // Not when it drew more meanwhile: an answer may be in between. It is looked at again.
            if let Some(session) = lock(state).sessions.get_mut(&info.id).filter(|session| session.output_seq == session.checked.0) {
                session.typed.looked(crate::wake::shows_choice(&screen));
            }
            mark_choice(&file, &screen);
        }
    }
}

/// How often [`retry_stopped`] tries.
const RETRY_EVERY: Duration = Duration::from_secs(3);

/// Types in the message a session's turn was stopped for, when it couldn't go in then
/// ([`crate::wake::STOPPED`]): its agent won't say that turn ended, so nothing else would try
/// again, in a chat you have left or with the app closed.
fn retry_stopped(state: &Shared) {
    let mut known: std::collections::HashMap<PathBuf, (Option<std::time::SystemTime>, bool)> = Default::default();
    loop {
        std::thread::sleep(RETRY_EVERY);
        let (dir, files): (PathBuf, Vec<PathBuf>) = {
            let state = lock(state);
            let live = state.sessions.values().filter(|session| session.pty.is_some());
            (state.dir.clone(), live.filter_map(|session| session.info.meta["session"].as_str().map(PathBuf::from)).collect())
        };
        known.retain(|file, _| files.contains(file));
        for file in files {
            let mtime = fs::metadata(&file).and_then(|meta| meta.modified()).ok();
            let entry = known.entry(file.clone()).or_default();
            if entry.0 != mtime {
                *entry = (mtime, crate::wake::stopped(&session::read(&file).unwrap_or_default()));
            }
            if entry.1 {
                crate::wake::deliver(&dir, &file, false);
            }
        }
    }
}

/// The screen `output` draws, as text: replayed into a terminal of the session's size that
/// answers nothing.
fn screen_text(info: &Info, output: &[u8]) -> String {
    struct Mute;
    impl loomfox_term::Backend for Mute {
        fn input(&self, _: Vec<u8>) {}
        fn resize(&self, _: loomfox_term::GridSize) {}
        fn kill(&self) {}
    }
    let (terminal, mut feed) = loomfox_term::Terminal::remote(Arc::new(Mute), info.pid, &info.program, info.size);
    feed.replay(output);
    terminal.snapshot().text()
}

/// Records Needs you for a choice on `screen`, or takes it back once the choice is gone.
pub(crate) fn mark_choice(file: &Path, screen: &str) {
    let records = session::read(file).unwrap_or_default();
    if records.iter().any(|record| matches!(record.event, SessionEvent::Exit { .. })) {
        return;
    }
    let statuses: Vec<(loomfox_agents::SessionStatus, Option<String>)> = records
        .iter()
        .filter_map(|record| match &record.event {
            SessionEvent::Status { status, detail } => Some((*status, detail.clone())),
            _ => None,
        })
        .collect();
    let agent = records.iter().find_map(|record| match &record.event {
        SessionEvent::Start { agent, .. } => Some(agent.as_str()),
        _ => None,
    });
    let latest = statuses.last();
    let choice = crate::wake::shows_choice(screen);
    let asking = latest.is_some_and(|(status, detail)| {
        *status == loomfox_agents::SessionStatus::NeedsYou && detail.as_deref().is_some_and(crate::wake::is_asking)
    });
    let event = if choice && latest.is_none_or(|(status, _)| *status != loomfox_agents::SessionStatus::NeedsYou) {
        SessionEvent::Status {
            status: loomfox_agents::SessionStatus::NeedsYou,
            detail: Some(crate::wake::choice_detail(agent.unwrap_or_default(), file, screen)),
        }
    } else if !choice && asking {
        // Stopped for a message that still waits: it still does ([`retry_stopped`]).
        let detail = crate::wake::stopped(&records).then(|| crate::wake::STOPPED.to_string());
        SessionEvent::Status { status: crate::wake::before_choice(&records), detail }
    } else {
        return;
    };
    let _ = session::append(file, event);
}

#[cfg(test)]
mod trust_tests {
    use super::{CODEX_TRUST_DETAIL, TRUST_DETAIL, TRUST_TAIL, answers_prompt, asks_trust, trust_window};

    #[test]
    fn a_trust_prompt_is_looked_for_in_the_new_bytes_and_a_short_tail_only() {
        // The scan cost must not grow with the saved output: 3 MB saved, 100 bytes new.
        let ring: std::collections::VecDeque<u8> = std::iter::repeat_n(b'x', 3_000_000).collect();
        assert_eq!(trust_window(&ring, 100).len(), 100 + TRUST_TAIL);
        // A short ring is taken whole.
        let short: std::collections::VecDeque<u8> = b"abc".iter().copied().collect();
        assert_eq!(trust_window(&short, 2), b"abc");
    }

    #[test]
    fn a_prompt_drawn_over_several_reads_is_whole_in_the_window_after_the_last() {
        let drawn = " Quick safety check\r\n \x1b[36m❯\x1b[0m 1. Yes, I trust this folder\r\n";
        let mut ring: std::collections::VecDeque<u8> = std::iter::repeat_n(b'y', 3_000_000).collect();
        let mut seen = None;
        for piece in [&drawn[..30], &drawn[30..45], &drawn[45..]] {
            ring.extend(piece.as_bytes());
            seen = asks_trust(&trust_window(&ring, piece.len()));
        }
        assert_eq!(seen, Some(TRUST_DETAIL));
    }

    #[test]
    fn only_an_answer_you_type_answers_a_trust_prompt() {
        for answer in [&b"\r"[..], b"1", b"2\r", b"\x1b", b"y"] {
            assert!(answers_prompt(answer), "{answer:?}");
        }
        // Moving or scrolling over the tab, focus changes, arrow keys: not answers.
        for other in [&b"\x1b[<35;5;5M"[..], b"\x1b[<64;5;5M", b"\x1b[I", b"\x1b[O", b"\x1b[A", b"x", b""] {
            assert!(!answers_prompt(other), "{other:?}");
        }
    }

    #[test]
    fn claude_codes_trust_prompt_is_seen_through_its_drawing() {
        // Drawn with colours and cursor moves between the words, the way Claude Code draws it.
        let drawn = "\x1b[2J\x1b[1;1H Quick safety check\r\n \x1b[36m❯\x1b[39m No, exit\r\n   \x1b[1mYes,\x1b[1CI\x1b[1Ctrust\x1b[1Cthis\x1b[22m folder and its repository\r\n\x1b]0;claude\x07";
        assert_eq!(asks_trust(drawn.as_bytes()), Some(TRUST_DETAIL));
        assert_eq!(asks_trust(b"  > no, exit\r\n    yes, i trust this folder\r\n"), Some(TRUST_DETAIL), "however it is capitalised");
        assert_eq!(asks_trust(b"I trust this folder, said nobody\r\n"), None);
        assert_eq!(asks_trust("\x1b[1mWelcome to Claude Code\x1b[22m".as_bytes()), None);
    }

    #[test]
    fn codexs_trust_prompt_is_seen_too() {
        // As Codex 0.174 draws it.
        let drawn = "\x1b[2J  Folder access\r\n  /tmp/repo\r\n  \x1b[1mTrust this folder?\x1b[22m Codex can read, edit, and run files here.\r\n  Your trust decision will be saved.\r\n\x1b[36m›\x1b[39m 1. Trust\x1b[1Cand\x1b[1Ccontinue\r\n  2. Back to Agent Command Center\r\n  enter continue · esc back · ⌃c quit\r\n";
        assert_eq!(asks_trust(drawn.as_bytes()), Some(CODEX_TRUST_DETAIL));
        assert_eq!(asks_trust(b"Should I trust this folder? I said trust and continue.\r\n"), None);
    }
}

#[cfg(test)]
mod typed_tests {
    use super::Typed;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    /// When a draft may have been typed (a second each), after `keys`; `None` is the watcher
    /// seeing a choice.
    fn after(keys: &[Option<&str>]) -> Option<u64> {
        let mut typed = Typed::default();
        for (second, key) in keys.iter().enumerate() {
            match key {
                Some(key) => typed.key(key.as_bytes(), UNIX_EPOCH + Duration::from_secs(second as u64)),
                None => typed.looked(true),
            }
        }
        typed.looked(false);
        typed.at().map(|at: SystemTime| at.duration_since(UNIX_EPOCH).unwrap().as_secs())
    }

    #[test]
    fn a_key_that_answers_a_choice_is_no_draft() {
        for answer in ["\r", "\n", "\x1b", "1", "2\r", "y", "N"] {
            assert_eq!(after(&[None, Some(answer)]), None, "{answer:?}");
            // Opened by a command, or by itself; a choice after it too.
            assert_eq!(after(&[Some("/model\r"), None, Some(answer), None, Some(answer)]), None, "{answer:?}");
            // With none on screen it counts.
            assert_eq!(after(&[Some(answer)]), Some(0), "{answer:?}");
        }
        // Moving to an option first.
        assert_eq!(after(&[None, Some("\x1b[B"), Some("\x1bOB"), Some("\r")]), None);
    }

    /// Whether `keys` leave something at the prompt that may not be sent.
    fn draft(keys: &[&str]) -> bool {
        let mut typed = Typed::default();
        for key in keys {
            typed.key(key.as_bytes(), UNIX_EPOCH + Duration::from_secs(1));
        }
        typed.draft.is_some()
    }

    #[test]
    fn a_draft_is_what_enter_has_not_sent() {
        for sent in [&["hey\r"][..], &["h", "\r"], &["\x1b[200~a\\b\x1b[201~", "\r"], &["C:\\x", "y", "\r"], &["a\\\r", "b", "\r"]] {
            assert!(!draft(sent), "{sent:?}");
        }
        for unsent in [
            &["h"][..],
            &["hey\r", "h"],
            // A new line in the message: a backslash, Esc or Ctrl-J before what is to come.
            &["hey\\\r"],
            &["hey", "\\", "\r"],
            &["hey\\", "\r"],
            &["\x1b[200~hey\\\x1b[201~", "\r"],
            &["hey", "\x1b\r"],
            &["hey", "\n"],
            // The cursor may be back at the backslash.
            &["a\\b", "\x7f", "\r"],
            &["a\\b", "\x1b[D", "\r"],
            // An earlier message, or a suggested one.
            &["\x1b[A"],
            &["\x1bOB"],
            &["\x1b[C"],
            &["\x1b"],
        ] {
            assert!(draft(unsent), "{unsent:?}");
        }
        // Clicks, scrolls, focus, and keys that bring nothing.
        for nothing in ["\x1b[<35;5;5M", "\x1b[<0;5;5m", "\x1b[I", "\x1b[O", "\x1b[D", "\x1b[H", "\x1b[3~", "\x1b[Z"] {
            assert!(!draft(&[nothing]), "{nothing:?}");
        }
        assert!(!draft(&["a\\b", "\x1b[I", "\r"]), "a focus change moves no cursor");
    }

    #[test]
    fn text_typed_around_an_answer_is_a_draft() {
        for answer in ["\r", "\x1b", "1", "2\r", "y"] {
            // Key by key, at once, with keys that could be answers in it, and pasted.
            assert_eq!(after(&[None, Some(answer), Some("h"), Some("e"), Some("y")]), Some(4), "{answer:?}");
            assert_eq!(after(&[None, Some(&format!("{answer}hey"))]), Some(1), "{answer:?}");
            assert_eq!(after(&[None, Some(answer), Some("1")]), Some(2), "{answer:?}");
            assert_eq!(after(&[None, Some(answer), Some("\x1b[200~hey\x1b[201~")]), Some(2), "{answer:?}");
            // Typed at a prompt under the menu, which is still there or looked at again.
            assert_eq!(after(&[None, Some("h"), Some("e"), Some("y"), Some(answer)]), Some(4), "{answer:?}");
            assert_eq!(after(&[None, Some("h"), None, Some(answer)]), Some(3), "{answer:?}");
            // There before the choice came up by itself.
            assert_eq!(after(&[Some("hey"), None, Some(answer)]), Some(0), "{answer:?}");
            assert_eq!(after(&[Some("hey"), None, Some(answer), None, Some(answer)]), Some(0), "{answer:?}");
        }
        // Enter that only starts a new line sends nothing.
        assert_eq!(after(&[Some("hey\\\r"), None, Some("1")]), Some(0));
        assert_eq!(after(&[Some("hey"), Some("\x1b\r"), None, Some("1")]), Some(1));
    }
}

#[cfg(test)]
mod choice_tests {
    use super::mark_choice;
    use crate::wake::CODEX_ASKING;
    use loomfox_agents::SessionStatus;
    use loomfox_agents::session::{self, SessionEvent, append};
    use std::time::{Duration, Instant};

    const CODEX_DIALOG: &str = "  Would you like to run the following command?\n  $ loomfox task create --project desk --title \"Readme\"\n› 1. Yes, proceed (y)\n  2. Yes, and don't ask again for commands that start with `loomfox task create` (p)\n  3. No, and tell Codex what to do differently (esc)\n  Press enter to confirm or esc to cancel\n";
    const CODEX_PROMPT: &str = "• Working (9s • esc to interrupt)\n\n› Ask Codex to do anything\n  gpt-6-luna high · ~/repo\n";

    fn start(file: &std::path::Path, agent: &str) {
        append(file, SessionEvent::Start {
            session: "s".into(),
            agent: agent.into(),
            fox: None,
            company: None,
            project: None,
            worktree: "/tmp".into(),
            task: None,
            cmd: agent.into(),
            args: Vec::new(),
            conversation: None,
        })
        .unwrap();
    }

    fn latest(file: &std::path::Path) -> (Option<SessionStatus>, Option<String>) {
        let records = session::read(file).unwrap();
        let detail = records.iter().rev().find_map(|record| match &record.event {
            SessionEvent::Status { detail, .. } => Some(detail.clone()),
            _ => None,
        });
        (session::latest_status(&records), detail.flatten())
    }

    #[test]
    fn a_choice_on_screen_is_needs_you_until_it_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        // Codex, Ready from a notify that came mid-turn, then asking to run a command.
        let file = dir.path().join("codex.jsonl");
        start(&file, "codex");
        append(&file, SessionEvent::Status { status: SessionStatus::Ready, detail: Some("{\"title\":\"x\"}".into()) }).unwrap();
        mark_choice(&file, CODEX_DIALOG);
        assert_eq!(latest(&file), (Some(SessionStatus::NeedsYou), Some(CODEX_ASKING.into())));
        let count = session::read(&file).unwrap().len();
        mark_choice(&file, CODEX_DIALOG);
        assert_eq!(session::read(&file).unwrap().len(), count, "not written twice");
        // Answered: back to what it was.
        mark_choice(&file, CODEX_PROMPT);
        assert_eq!(latest(&file), (Some(SessionStatus::Ready), None));
        mark_choice(&file, CODEX_PROMPT);
        assert_eq!(latest(&file), (Some(SessionStatus::Ready), None));

        // Claude Code mid-turn: Working, a permission dialog, then Working again.
        let file = dir.path().join("claude.jsonl");
        start(&file, "claude");
        append(&file, SessionEvent::Status { status: SessionStatus::Working, detail: None }).unwrap();
        mark_choice(&file, " Do you want to make this edit to README.md?\n ❯ 1. Yes\n   2. Yes, allow all edits\n   3. No\n");
        assert_eq!(latest(&file), (Some(SessionStatus::NeedsYou), Some("Claude Code is asking something".into())));
        mark_choice(&file, "⏺ Editing…\n────\n❯ \n");
        assert_eq!(latest(&file).0, Some(SessionStatus::Working));

        // Needs you for another reason (a trust prompt) is left alone either way.
        let file = dir.path().join("trust.jsonl");
        start(&file, "codex");
        append(&file, SessionEvent::Status { status: SessionStatus::NeedsYou, detail: Some(super::CODEX_TRUST_DETAIL.into()) }).unwrap();
        let count = session::read(&file).unwrap().len();
        mark_choice(&file, CODEX_DIALOG);
        mark_choice(&file, CODEX_PROMPT);
        assert_eq!(session::read(&file).unwrap().len(), count);
    }

    /// End to end on a host in this process: a stand-in Codex shows a command approval and the
    /// session turns Needs you on its own, with no mail and no hook; answered, it's back.
    #[test]
    fn the_host_marks_a_codex_approval_needs_you_within_seconds() {
        use crate::client::Host;
        use loomfox_term::GridSize;
        use loomfox_term::SpawnSpec;
        use serde_json::json;

        // Socket paths are limited to about 100 bytes: `/tmp` on Unix, the temp folder on Windows.
        let short_tmp = if cfg!(unix) { std::path::PathBuf::from("/tmp") } else { std::env::temp_dir() };
        let tmp = tempfile::Builder::new().prefix("lfc").tempdir_in(short_tmp).unwrap();
        let host_dir = tmp.path().join("h");
        let run_dir = host_dir.clone();
        std::thread::spawn(move || super::run(&run_dir).unwrap());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !host_dir.join("host.sock").exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let file = tmp.path().join("s.jsonl");
        start(&file, "codex");
        append(&file, SessionEvent::Status { status: SessionStatus::Ready, detail: None }).unwrap();
        let app = Host::connect(&host_dir).unwrap();
        let script = "sleep 1; printf '  Would you like to run the following command?\\n\\342\\200\\272 1. Yes, proceed (y)\\n  2. No, and tell Codex what to do differently (esc)\\n  Press enter to confirm or esc to cancel\\n'; \
                      read answer; printf '\\033[2J\\033[H\\342\\200\\272 Ask Codex to do anything\\n'; sleep 30";
        // Windows: the same screens from PowerShell (by its full path).
        let windows_script = "Start-Sleep 1; Write-Host '  Would you like to run the following command?'; \
                              Write-Host '\u{203a} 1. Yes, proceed (y)'; Write-Host '  2. No, and tell Codex what to do differently (esc)'; \
                              Write-Host '  Press enter to confirm or esc to cancel'; $null = Read-Host; Clear-Host; \
                              Write-Host '\u{203a} Ask Codex to do anything'; Start-Sleep 30";
        let (program, args) = if cfg!(windows) {
            (crate::launch::shell(), vec!["-NoLogo".into(), "-NoProfile".into(), "-Command".into(), windows_script.into()])
        } else {
            ("/bin/sh".into(), vec!["-c".into(), script.into()])
        };
        let spec = SpawnSpec { program, args, cwd: std::env::temp_dir(), ..Default::default() };
        let (terminal, _) = app.spawn(&spec, GridSize::default(), json!({ "session": file })).unwrap();
        let shown = Instant::now();
        while latest(&file).0 != Some(SessionStatus::NeedsYou) {
            assert!(shown.elapsed() < Duration::from_secs(6), "never marked Needs you: {:?}", latest(&file));
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(latest(&file).1.as_deref(), Some(CODEX_ASKING));
        terminal.write(b"1\r".to_vec());
        let answered = Instant::now();
        while latest(&file).0 != Some(SessionStatus::Ready) {
            assert!(answered.elapsed() < Duration::from_secs(6), "still Needs you after the answer");
            std::thread::sleep(Duration::from_millis(50));
        }
        terminal.kill();
    }
}

#[cfg(all(test, unix))]
mod placed_tests {
    use super::{Caller, Gate, Info, Session, State, as_its_bot, as_started_by, fenced_for, gate, kind, lent, may_touch, may_watch};
    use serde_json::{Value, json};

    fn session(id: u64, pid: u32, meta: Value) -> Session {
        Session {
            info: Info { id, pid, program: "sh".into(), size: Default::default(), exited: None, meta, input_idle_ms: None, last_input_ms: None, draft: None, sent_ms: None, at_trust: false },
            ring: Default::default(),
            pty: None,
            input: None,
            lane: Default::default(),
            watchers: Vec::new(),
            active: None,
            killed: false,
            ended: Default::default(),
            trust_asked: false,
            trust_pending: false,
            held: Vec::new(),
            last_typed: std::time::Instant::now(),
            typed: Default::default(),
            taking: None,
            output_seq: 0,
            last_output: std::time::Instant::now(),
            checked: (0, None),
            started_with: Default::default(),
        }
    }

    /// A program in a session types into, and ends, only sessions of its own: its own, one it
    /// started, another of its bot's (yours: another of yours). Never as a person typing, so
    /// never into a trust prompt; an unknown caller, nowhere.
    #[test]
    fn a_session_touches_only_its_own_sessions_and_never_answers_a_trust_prompt() {
        let ren = json!({ "fox": "ren", "launch": "claude" });
        let mine = json!({ "fox": "", "launch": "claude" });
        let shell = json!({ "fox": "", "launch": "shell" });
        let kit = json!({ "fox": "kit", "launch": "claude" });
        let started = json!({ "fox": "kit", "launch": "claude", "spawned_by": { "session": 1, "fox": "ren" } });
        let unknown = json!({ "fox": "ren", "launch": "claude", "spawned_by": { "unknown": true } });
        assert!(may_touch(1, &ren, 1, &ren), "its own");
        assert!(may_touch(1, &ren, 5, &started), "one it started, another bot's too");
        assert!(may_touch(1, &ren, 2, &json!({ "fox": "ren", "launch": "codex" })), "another of its bot's");
        assert!(!may_touch(1, &ren, 3, &kit), "another bot's");
        assert!(!may_touch(1, &ren, 4, &mine), "one of yours");
        assert!(!may_touch(1, &ren, 6, &unknown), "one no one can name, whatever bot it says");
        assert!(may_touch(4, &mine, 7, &mine), "yours, another of yours");
        assert!(!may_touch(4, &mine, 3, &kit), "yours, a bot's");
        assert!(!may_touch(8, &shell, 4, &mine) && !may_touch(8, &shell, 3, &kit), "a shell tab is no one's");
        assert!(!may_touch(6, &unknown, 2, &json!({ "fox": "ren", "launch": "codex" })), "nor is a session no one can name");
        // A session Ren's started as Kit is lent: its own and those it started, never Kit's.
        let kit_two = json!({ "fox": "kit", "launch": "codex" });
        let from_lent = json!({ "fox": "kit", "launch": "claude", "spawned_by": { "session": 5, "fox": "kit" } });
        assert!(may_touch(5, &started, 5, &started) && may_touch(5, &started, 9, &from_lent), "its own, one it started");
        assert!(!may_touch(5, &started, 3, &kit) && !may_touch(5, &started, 2, &kit_two), "Kit's own sessions");
        assert!(!may_touch(3, &kit, 5, &started), "nor is it Kit's to touch as its own");
        let lent_by_you = json!({ "fox": "kit", "launch": "claude", "spawned_by": { "session": 4, "fox": "" } });
        assert!(!may_touch(7, &lent_by_you, 3, &kit), "started as Kit from a session of yours");

        // The host: session 1 is this process, a bot's; session 3 is another bot's; 1 is at a
        // trust prompt.
        let me = std::process::id();
        let state = std::sync::Arc::new(std::sync::Mutex::new(State::default()));
        {
            let mut guard = state.lock().unwrap();
            let (sender, _) = std::sync::mpsc::channel();
            for (id, pid, meta) in [(1, me, ren.clone()), (3, 999_998, kit.clone())] {
                let mut made = session(id, pid, meta);
                made.watchers.push((9, sender.clone()));
                made.trust_pending = id == 1;
                guard.sessions.insert(id, made);
            }
        }
        let who = super::caller(&state, Some(me));
        assert!(matches!(who, Caller::Session(1, _)), "{who:?}");
        for what in [kind::TAKE, kind::INPUT, kind::INJECT, kind::KILL] {
            assert!(matches!(gate(&state, 9, &who, what, 3), Gate::Refused(_)), "{what} into another bot's");
            assert!(matches!(gate(&state, 9, &Caller::Unknown, what, 1), Gate::Refused(_)), "{what} from an unknown caller");
            assert_eq!(gate(&state, 9, &Caller::Outside { app: true }, what, 3), Gate::Pass, "{what} from the app");
        }
        // Its own: the input, never as typing, and nothing into its trust prompt.
        assert_eq!(gate(&state, 9, &who, kind::TAKE, 1), Gate::Done);
        let guard = state.lock().unwrap();
        assert_eq!((guard.sessions[&1].active, guard.sessions[&1].taking), (Some(9), None));
        drop(guard);
        assert!(matches!(gate(&state, 9, &who, kind::INPUT, 1), Gate::Refused(_)));
        state.lock().unwrap().sessions.get_mut(&1).unwrap().trust_pending = false;
        assert_eq!(gate(&state, 9, &who, kind::INPUT, 1), Gate::Pass);
        assert_eq!(gate(&state, 9, &who, kind::INJECT, 1), Gate::Pass);

        // A terminal of yours: any session, but never into a trust prompt; only the app answers
        // one.
        let terminal = Caller::Outside { app: false };
        state.lock().unwrap().sessions.get_mut(&3).unwrap().trust_pending = true;
        assert!(matches!(gate(&state, 9, &terminal, kind::INPUT, 3), Gate::Refused(_)));
        assert_eq!(gate(&state, 9, &Caller::Outside { app: true }, kind::INPUT, 3), Gate::Pass);
        state.lock().unwrap().sessions.get_mut(&3).unwrap().trust_pending = false;
        assert_eq!(gate(&state, 9, &terminal, kind::INPUT, 3), Gate::Pass);
        assert_eq!(gate(&state, 9, &terminal, kind::KILL, 3), Gate::Pass);
        // Nor into a question its agent asks (a permission, a choice): Needs you in its file.
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("kit.jsonl");
        loomfox_agents::session::append(&file, loomfox_agents::session::SessionEvent::Status { status: loomfox_agents::SessionStatus::NeedsYou, detail: Some("Claude needs your permission to use Bash".into()) }).unwrap();
        state.lock().unwrap().sessions.get_mut(&3).unwrap().info.meta["session"] = json!(file);
        for what in [kind::INPUT, kind::INJECT] {
            assert!(matches!(gate(&state, 9, &terminal, what, 3), Gate::Refused(_)), "{what} into a permission prompt");
            assert_eq!(gate(&state, 9, &Caller::Outside { app: true }, what, 3), Gate::Pass, "{what} from the app");
        }
        loomfox_agents::session::append(&file, loomfox_agents::session::SessionEvent::Status { status: loomfox_agents::SessionStatus::Working, detail: None }).unwrap();
        assert_eq!(gate(&state, 9, &terminal, kind::INPUT, 3), Gate::Pass, "answered");
    }

    /// A session a lent one starts is lent too, however many steps down, even when it names
    /// the bot the lent one runs as: Ren wakes Kit (L), L starts L2 as Kit, L2 starts L3.
    #[test]
    fn a_session_started_by_a_lent_one_is_lent_too() {
        let ren = Caller::Session(1, json!({ "fox": "ren", "session": "/s/ren.jsonl" }));
        let mut first = json!({ "meta": { "fox": "kit" } });
        as_started_by(&ren, &mut first);
        let l = first["meta"].clone();
        assert!(lent(&l));
        let mut second = json!({ "meta": { "fox": "kit" } });
        as_started_by(&Caller::Session(5, l.clone()), &mut second);
        let l2 = second["meta"].clone();
        assert_eq!(l2["spawned_by"]["lent"], true, "{l2}");
        assert!(lent(&l2));
        let mut third = json!({ "meta": { "fox": "kit" } });
        as_started_by(&Caller::Session(6, l2.clone()), &mut third);
        assert!(lent(&third["meta"]));
        let kit = json!({ "fox": "kit", "launch": "claude" });
        let mut l2_touching = l2.clone();
        l2_touching["launch"] = json!("claude");
        assert!(!may_touch(6, &l2_touching, 3, &kit), "Kit's own session");
        assert!(!may_touch(3, &kit, 6, &l2_touching), "nor is it Kit's");
        // Kit's own session starting another as Kit: not lent. A caller can't say `lent` away.
        let mut own = json!({ "meta": { "fox": "kit", "spawned_by": { "lent": false } } });
        as_started_by(&Caller::Session(3, kit.clone()), &mut own);
        assert!(!lent(&own["meta"]));
        let mut unknown = json!({ "meta": { "fox": "kit" } });
        as_started_by(&Caller::Session(7, json!({ "fox": "kit", "spawned_by": { "unknown": true } })), &mut unknown);
        assert!(lent(&unknown["meta"]));
    }

    /// A session watches only the sessions it may type into; a caller no one can name, none.
    #[test]
    fn a_session_watches_only_what_it_may_type_into() {
        let ren = Caller::Session(1, json!({ "fox": "ren", "launch": "claude", "session": "/s/ren.jsonl" }));
        let rens = json!({ "fox": "ren", "launch": "claude" });
        let kits = json!({ "fox": "kit", "launch": "claude" });
        let started = json!({ "fox": "kit", "spawned_by": { "session": 1, "fox": "ren" } });
        assert!(may_watch(&ren, 1, Some(&rens)) && may_watch(&ren, 2, Some(&rens)) && may_watch(&ren, 4, Some(&started)));
        assert!(!may_watch(&ren, 3, Some(&kits)));
        assert!(!may_watch(&Caller::Unknown, 2, Some(&rens)) && !may_watch(&Caller::Unknown, 9, None));
        assert!(may_watch(&Caller::Outside { app: false }, 3, Some(&kits)) && may_watch(&Caller::Outside { app: true }, 3, Some(&kits)));
        // A lent session, built by the host for Ren: Kit's, but not Kit's other sessions'.
        let lent_kit = Caller::Session(4, started.clone());
        assert!(!may_watch(&lent_kit, 3, Some(&kits)));
    }

    /// A session the host built for another bot's session counts as its bot's; one that session
    /// started with a program of its own doesn't, nor does one started by a caller no one names.
    #[test]
    fn only_a_built_lent_session_counts_as_its_bot() {
        let own = json!({ "fox": "kit" });
        let built = json!({ "fox": "kit", "spawned_by": { "session": 1, "fox": "ren", "built": true } });
        let unbuilt = json!({ "fox": "kit", "spawned_by": { "session": 1, "fox": "ren" } });
        let chained = json!({ "fox": "kit", "spawned_by": { "session": 4, "fox": "kit", "lent": true, "built": true } });
        assert!(as_its_bot(&own) && as_its_bot(&built) && as_its_bot(&chained));
        assert!(!as_its_bot(&unbuilt));
        assert!(lent(&built) && lent(&chained), "built, it is still lent for what it may touch");
    }

    /// A run the host built as another bot for a session: that session ends it and watches it,
    /// but types nothing into it. One built as its own bot, it types into.
    #[test]
    fn a_run_built_for_another_bot_takes_no_typing_from_its_starter() {
        let ren = json!({ "fox": "ren", "launch": "claude", "session": "/s/ren.jsonl" });
        let built_kit = json!({ "fox": "kit", "launch": "claude", "spawned_by": { "session": 1, "fox": "ren", "built": true } });
        let built_ren = json!({ "fox": "ren", "launch": "claude", "spawned_by": { "session": 1, "fox": "ren", "built": true } });
        let state = std::sync::Arc::new(std::sync::Mutex::new(State::default()));
        {
            let mut guard = state.lock().unwrap();
            for (id, meta) in [(1, ren.clone()), (4, built_kit), (5, built_ren)] {
                guard.sessions.insert(id, session(id, 999_990 + id as u32, meta));
            }
        }
        let who = Caller::Session(1, ren);
        for what in [kind::TAKE, kind::INPUT, kind::INJECT] {
            assert!(matches!(gate(&state, 9, &who, what, 4), Gate::Refused(_)), "{what} into Kit's built run");
            assert_ne!(gate(&state, 9, &who, what, 5), Gate::Refused("a run built for another bot takes no typing from the session that asked for it"));
        }
        assert_eq!(gate(&state, 9, &who, kind::KILL, 4), Gate::Pass);
        assert_eq!(gate(&state, 9, &Caller::Outside { app: true }, kind::INPUT, 4), Gate::Pass);
    }

    /// Runs a session asks for are fenced; the app's and yours aren't.
    #[test]
    fn runs_a_session_asks_for_are_fenced() {
        assert!(fenced_for(&Caller::Session(1, json!({ "fox": "ren" })), None));
        assert!(fenced_for(&Caller::Unknown, None));
        assert!(!fenced_for(&Caller::Outside { app: true }, Some(std::process::id())));
        assert!(!fenced_for(&Caller::Outside { app: false }, None));
        // A sandboxed process's runs are fenced too, wherever it runs.
        #[cfg(target_os = "macos")]
        {
            let mut boxed = std::process::Command::new("/usr/bin/sandbox-exec").args(["-p", "(version 1)(allow default)", "/bin/sleep", "5"]).spawn().unwrap();
            let pid = boxed.id();
            let seen = (0..50).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(50));
                loomfox_core::platform::is_sandboxed(pid)
            });
            let _ = boxed.kill();
            let _ = boxed.wait();
            assert!(seen && fenced_for(&Caller::Outside { app: false }, Some(pid)));
            assert!(!loomfox_core::platform::is_sandboxed(std::process::id()));
        }
    }

    /// A spawn with no description, an empty one or one that isn't one still says who started
    /// it: it never reads as yours by leaving it out.
    #[test]
    fn a_spawn_without_a_description_still_says_who_started_it() {
        let parent = Caller::Session(4, json!({ "fox": "ren", "session": "/s/ren.jsonl" }));
        for request in [json!({}), json!({ "meta": null }), json!({ "meta": "kit" }), json!({ "meta": [1] }), json!(null), json!("spawn")] {
            for (who, by) in [(&parent, json!({ "session": 4, "fox": "ren", "file": "/s/ren.jsonl" })), (&Caller::Unknown, json!({ "unknown": true }))] {
                let mut request = request.clone();
                as_started_by(who, &mut request);
                assert_eq!(request["meta"]["spawned_by"], by, "{request}");
            }
        }
    }

    /// Outside every session, a process cut loose from what started it (a session of its own)
    /// is unknown, unless it runs the app's own file; one a terminal started is outside.
    #[test]
    fn a_process_cut_loose_outside_every_session_is_unknown() {
        use std::os::unix::process::CommandExt;
        let state = std::sync::Arc::new(std::sync::Mutex::new(State::default()));
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let mut leader = std::process::Command::new("sleep");
        // Safety: setsid is async-signal-safe, called between fork and exec.
        unsafe {
            leader.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
        }
        let mut leader = leader.arg("5").spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(loomfox_core::platform::cut_loose(child.id()), Some(false));
        assert_eq!(loomfox_core::platform::cut_loose(leader.id()), Some(true));
        if loomfox_core::platform::under_a_session_host_of(child.id()) == Some(false) {
            assert!(matches!(super::caller(&state, Some(child.id())), Caller::Outside { app: false }));
            assert!(matches!(super::caller(&state, Some(leader.id())), Caller::Unknown));
        }
        // This host's own process is the app's; one cut loose is the app only when it runs one of
        // the app's own files, by the file on disk.
        assert!(super::is_the_app(std::process::id(), &[]));
        assert!(!super::is_the_app(leader.id(), &[]));
        assert!(!super::is_the_app(leader.id(), &[std::path::PathBuf::from("/bin/sh")]));
        if loomfox_core::platform::under_a_session_host_of(leader.id()) == Some(false) {
            assert!(matches!(super::caller_with(&state, Some(leader.id()), &[]), Caller::Unknown));
        }
        let sleep = std::fs::canonicalize(loomfox_core::platform::exe_of(leader.id()).unwrap()).unwrap();
        assert!(super::is_the_app(leader.id(), std::slice::from_ref(&sleep)));
        if loomfox_core::platform::under_a_session_host_of(leader.id()) == Some(false) {
            assert!(matches!(super::caller_with(&state, Some(leader.id()), std::slice::from_ref(&sleep)), Caller::Outside { app: true }));
        }
        // Seen as the app once, it stays the app (its file may move in an update).
        assert!(super::is_the_app(leader.id(), &[]));
        let _ = child.kill();
        let _ = leader.kill();
        let _ = (child.wait(), leader.wait());
    }

    /// A session started from inside another says so, with what that one was started with, not
    /// the caller's; one started by a caller no one can name says that; the caller's own word
    /// for who started it counts for nothing.
    #[test]
    fn a_spawn_says_who_started_it_and_starts_as_its_parent_did() {
        let request = || json!({ "meta": { "fox": "kit", "spawned_by": { "fox": "" } }, "env": { "SHELL": "/tmp/mine", "LOOMFOX_AGENT_PATH": "/tmp/stubs", "HOME": "/h" } });
        let parent = Caller::Session(4, json!({ "fox": "ren", "session": "/s/ren.jsonl", "started_with": { "SHELL": "/bin/zsh" } }));
        let mut from_session = request();
        as_started_by(&parent, &mut from_session);
        assert_eq!(from_session["meta"]["spawned_by"], json!({ "session": 4, "fox": "ren", "file": "/s/ren.jsonl" }));
        assert_eq!(from_session["env"], json!({ "SHELL": "/bin/zsh", "HOME": "/h" }), "its parent's, not the caller's");
        let mut from_unknown = request();
        as_started_by(&Caller::Unknown, &mut from_unknown);
        assert_eq!(from_unknown["meta"]["spawned_by"], json!({ "unknown": true }));
        let mut from_app = request();
        as_started_by(&Caller::Outside { app: true }, &mut from_app);
        assert!(from_app["meta"].get("spawned_by").is_none());
        assert_eq!(from_app["env"]["SHELL"], "/tmp/mine", "the app's own");
    }

    /// The kernel names the process at the other end, and a session is told by the processes a
    /// caller was started under, nearest first: never by anything the caller says.
    #[test]
    fn a_caller_is_placed_in_the_nearest_session_it_was_started_under() {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        assert_eq!(crate::transport::peer_pid(&ours), Some(std::process::id()));
        drop(theirs);
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let lineage = loomfox_core::platform::lineage(child.id());
        assert_eq!(lineage[..2], [child.id(), std::process::id()], "{lineage:?}");
        let parent = lineage.get(2).copied().unwrap_or(1);
        let (mine, above, elsewhere) = (json!({ "fox": "ren" }), json!({ "fox": "kit" }), json!({ "fox": "sora" }));
        let (mine, above, elsewhere): (&Value, &Value, &Value) = (&mine, &above, &elsewhere);
        let live = vec![(1, parent, above), (2, std::process::id(), mine), (3, 999_999, elsewhere)];
        let found = super::nearest(&lineage, None, live.clone().into_iter());
        assert_eq!(found.map(|(id, meta)| (id, meta["fox"].clone())), Some((2, json!("ren"))), "the nearest, not the first listed");
        // Outside every session: nothing, whatever it was started with.
        assert_eq!(super::nearest(&lineage, None, vec![(3, 999_999, elsewhere)].into_iter()), None);
        // A process that left its parents behind is still in the session its leader leads.
        assert_eq!(super::nearest(&[child.id()], Some(999_999), live.into_iter()).map(|(id, _)| id), Some(3));
        // The first process (pid 1) is never a session's.
        assert_eq!(super::nearest(&lineage, Some(1), vec![(4, 1, elsewhere)].into_iter()), None);
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(all(test, unix))]
mod app_tests {
    use super::runs_the_app;

    /// A process seen running the app's file stays the app after an update moves that file
    /// away; a new process running the moved file is not one.
    #[test]
    fn the_app_stays_the_app_after_its_file_moves() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Loomfox.app/loomfox-app");
        std::fs::create_dir_all(app.parent().unwrap()).unwrap();
        std::fs::copy("/bin/sleep", &app).unwrap();
        let mut running = std::process::Command::new(&app).arg("30").spawn().unwrap();
        let apps = [app.clone()];
        let seen = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            runs_the_app(running.id(), &apps)
        });
        assert!(seen);
        std::fs::rename(dir.path().join("Loomfox.app"), dir.path().join("Old.app")).unwrap();
        std::fs::create_dir_all(app.parent().unwrap()).unwrap();
        std::fs::copy("/bin/sleep", &app).unwrap();
        assert!(runs_the_app(running.id(), &apps), "still the app it was");
        let mut other = std::process::Command::new(dir.path().join("Old.app/loomfox-app")).arg("30").spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!runs_the_app(other.id(), &apps));
        for child in [&mut running, &mut other] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// A process seen as the app is no longer one once it runs another program; one running a
    /// helper subcommand of the app's file never is.
    #[test]
    fn the_app_is_no_longer_the_app_once_it_runs_another_program() {
        // The app's file here is the system's `bash` (a copy of it wouldn't run).
        let dir = tempfile::tempdir().unwrap();
        let app = std::path::PathBuf::from("/bin/bash");
        let apps = [app.clone()];
        let mut execs = std::process::Command::new(&app).args(["-c", "sleep 0.6; exec /bin/sleep 30"]).spawn().unwrap();
        let seen = (0..20).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            runs_the_app(execs.id(), &apps)
        });
        assert!(seen);
        std::thread::sleep(std::time::Duration::from_millis(900));
        assert!(!runs_the_app(execs.id(), &apps), "it runs another program now");
        std::fs::write(dir.path().join("hook"), "sleep 30\ntrue\n").unwrap();
        let mut helper = std::process::Command::new(&app).arg("hook").current_dir(dir.path()).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(loomfox_core::platform::runs_file(helper.id(), &app));
        assert!(!runs_the_app(helper.id(), &apps), "a helper subcommand");
        for child in [&mut execs, &mut helper] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// A process started by a shell that left its session (`setsid`, its parent gone, the first
    /// process its parent now) is unknown, not a terminal of yours.
    #[test]
    fn a_child_of_a_process_cut_loose_is_unknown() {
        use std::os::unix::process::CommandExt;
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let mut outer = std::process::Command::new("/bin/sh");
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
        let state = std::sync::Arc::new(std::sync::Mutex::new(super::State::default()));
        assert!(matches!(super::caller_with(&state, Some(child), &[]), super::Caller::Unknown));
        let parent = loomfox_core::platform::lineage(child).get(1).copied();
        unsafe {
            libc::kill(child as i32, libc::SIGKILL);
            if let Some(parent) = parent.filter(|parent| *parent > 1) {
                libc::kill(parent as i32, libc::SIGKILL);
            }
        }
    }
}
