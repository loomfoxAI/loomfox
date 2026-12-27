//! One session tab's terminal: a process in a PTY (loomfox-term) drawn with GPUI.
//!
//! The grid is painted on a canvas: cell backgrounds as quads, then text in runs of one style.
//! Each run starts at its column, and characters outside ASCII are painted one by one at their
//! own column, so a fallback font with other advances can't push the rest of the row out of line.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, FontStyle, FontWeight, Hsla,
    KeyDownEvent, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent,
    SharedString, StrikethroughStyle, TextAlign, TextRun, UnderlineStyle, Window, canvas, div, fill, outline, point,
    prelude::*, px, size,
};
use loomfox_agents::SessionStatus;
use loomfox_agents::catalog::AgentSpec;
use loomfox_agents::front::{FrontTracker, Look, title_status};
use loomfox_agents::session::{SessionEvent, SessionFile, Tail};
use loomfox_term::{
    CellSnapshot, CursorShape, GridSize, KeyInput, Link, MouseModifiers, MouseReport, Palette, ProgramState, Rgb, Snapshot,
    TermColor, TermEvent, Terminal, encode_mouse, key_to_bytes,
};

const FONT_SIZE: f32 = 13.0;
const LINE_HEIGHT: f32 = 20.0;
/// Room around the grid: wider at the sides than above and below.
const PADDING_X: f32 = 20.0;
const PADDING_Y: f32 = 16.0;
/// After a burst of output, wait this long before the next redraw, so a flood of output
/// redraws at most ~120 times a second.
const REDRAW_THROTTLE: Duration = Duration::from_millis(8);
/// How often a tab reads its session file for new statuses.
const SESSION_POLL: Duration = Duration::from_millis(400);

/// What a tab runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    /// The user's login shell.
    Shell,
    /// An agent CLI, started through the login shell so it is found on the user's PATH even
    /// when the app was opened from Finder.
    Agent(AgentSpec),
}

/// Where a tab records its session: a new file in the project's `sessions/`.
pub struct Record {
    pub file: SessionFile,
    pub fox: Option<String>,
    pub company: Option<String>,
    pub project: Option<String>,
    /// The task the tab works on: its number, or `old-{folder}`.
    pub task: Option<String>,
    /// The agent's last argument is its first prompt.
    pub prompt_arg: bool,
}

/// A tab's session file, followed for the statuses the agent's hooks append.
struct Session {
    path: PathBuf,
    tail: Tail,
    reported: Option<SessionStatus>,
    detail: Option<String>,
    /// Loomfox ended its program because its folder went (its task merged, its project removed):
    /// the kill that follows is not the program failing, and nothing it says after counts.
    folder_gone: bool,
    /// Messages from other agents waiting for this one (a dispatch's mailbox), and when that was
    /// last looked at. The looking happens off the UI thread, one check at a time.
    waiting: usize,
    /// It waits for what you typed and haven't sent.
    behind_draft: bool,
    mail_checked: Option<Instant>,
    watch: std::sync::Arc<std::sync::Mutex<loomfox_core::dispatch::MailWatch>>,
    checking: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// A session file followed for its statuses.
fn followed(path: PathBuf) -> Session {
    Session {
        tail: Tail::new(&path),
        path,
        reported: None,
        detail: None,
        folder_gone: false,
        waiting: 0,
        behind_draft: false,
        mail_checked: None,
        watch: Default::default(),
        checking: Default::default(),
    }
}

impl Session {
    /// Reads what was appended to its file since: the last status and whether its folder went.
    /// Whether what the tab shows of it changed.
    fn read_tail(&mut self) -> bool {
        let mut changed = false;
        for record in self.tail.poll() {
            changed |= self.take(record.event);
        }
        changed
    }

    fn take(&mut self, event: SessionEvent) -> bool {
        match event {
            // A program going down with its folder still runs its last hook ("SessionEnd").
            SessionEvent::Status { .. } if self.folder_gone => false,
            SessionEvent::Status { status, detail } => {
                let changed = self.reported != Some(status) || self.detail != detail;
                self.reported = Some(status);
                self.detail = detail;
                changed
            },
            SessionEvent::Exit { how, .. } if how.as_deref() == Some(loomfox_core::run_end::How::FolderGone.word()) => {
                !std::mem::replace(&mut self.folder_gone, true)
            },
            SessionEvent::Resumed { .. } | SessionEvent::Restarted { .. } => std::mem::take(&mut self.folder_gone),
            _ => false,
        }
    }
}

/// How a tab's program ended, as the tab reads it: `exit` as it came, but for one Loomfox ended
/// because its folder went. The code of that kill (129) says nothing about its work: it is done
/// when its turn was over, else cut off.
fn exit_read(exit: Option<Option<i32>>, folder_gone: bool, reported: Option<SessionStatus>) -> Option<Option<i32>> {
    match exit {
        Some(_) if folder_gone => Some(matches!(reported, Some(SessionStatus::Ready | SessionStatus::Idle)).then_some(0)),
        exit => exit,
    }
}

/// How often a tab looks at its agent's mailbox.
const MAIL_CHECK: Duration = Duration::from_secs(2);

/// The tab's process ended; the shell refreshes git status then.
pub struct Exited;

/// The grid's first cell and a cell's width, as last painted.
type GridPlace = (Point<Pixels>, Pixels);

pub struct TerminalView {
    terminal: Option<Terminal>,
    /// Why the process could not start.
    error: Option<String>,
    launch: Launch,
    session: Option<Session>,
    /// Shown as the title until the program sets one.
    name: String,
    focus: FocusHandle,
    mono: SharedString,
    palette: Palette,
    /// Scroll distance smaller than a line, kept for the next wheel event.
    scroll_remainder: f32,
    /// Where the grid was last painted (its first cell) and a cell's width, to turn mouse
    /// positions into cells.
    grid: Rc<Cell<Option<GridPlace>>>,
    /// The button held down, as last reported to the program.
    held: Option<loomfox_term::MouseButton>,
    /// The cell of the last reported move, so a move within a cell isn't sent again.
    last_cell: Option<(u16, u16)>,
    /// Where the mouse last was over the terminal.
    pointer: Option<Point<Pixels>>,
    /// The link under the mouse while Command is held: underlined, and opened on click.
    link: Option<Link>,
    /// The session host's id for the program, when the host runs it.
    host_id: Option<u64>,
    /// The connection to the host that runs it: when that host goes away, the program went
    /// with it.
    host: Option<std::sync::Arc<crate::host::client::Host>>,
    /// The tab runs its program itself (no host): its session file is counted live
    /// ([`crate::data::app_session_started`]) until the program ends.
    own_session: Option<PathBuf>,
    /// Images dropped here, newest first (at most four), for the pane header's chips.
    recent_images: Vec<PathBuf>,
    /// Why the last drop was refused.
    drop_notice: Option<String>,
    /// A one-off command (an installer), not a tab: its end isn't followed by tab advice.
    one_off: bool,
    /// When this tab was opened (Unix seconds): a row's age without a session file.
    opened: u64,
    /// For a shell: the agent the user started in it, while it runs in front.
    front: Option<AgentSpec>,
    /// When the program last printed other than the echo of a key, and when a key was last
    /// typed: a shell's front agent counts as working while it prints.
    printed: Option<Instant>,
    typed: Option<Instant>,
    /// How the front agent is doing without hooks (its status reports, screen, title and
    /// output), and how the last one ended once it left.
    front_tracker: FrontTracker,
    /// The status last announced with [`StatusChanged`].
    shown: SessionStatus,
    /// The program rang the bell since [`Self::take_bell`] last looked.
    bell: bool,
    /// Notified when only the screen changed. Drawn (as nothing) inside this view, so new output
    /// redraws this view even where it is cached (a Code tab), and output in a hidden tab redraws
    /// nothing, though panels observe this view for its status.
    screen: Entity<Screen>,
    /// Its program went with the session host and comes back only when you open it
    /// ([`Resume`]): until then it is idle, with nothing running.
    waiting: bool,
    /// An agent started here that hasn't drawn anything yet: the tab says it is starting.
    starting: bool,
}

/// See [`TerminalView::screen`].
struct Screen;

impl Render for Screen {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().absolute().size_0()
    }
}

/// What an OSC 7501 state means for a tab. `idle` after work reads as done for a front agent
/// ([`FrontTracker`]).
fn program_status(state: ProgramState) -> SessionStatus {
    match state {
        ProgramState::Working => SessionStatus::Working,
        ProgramState::Blocked => SessionStatus::NeedsYou,
        ProgramState::Done => SessionStatus::Ready,
        ProgramState::Error => SessionStatus::Failed,
        ProgramState::Idle => SessionStatus::Idle,
    }
}

/// Output this soon after a key is taken as its echo, not the agent at work.
const ECHO: Duration = Duration::from_millis(400);
/// An agent that printed this recently is working.
const PRINTING: Duration = Duration::from_millis(2500);

impl EventEmitter<Exited> for TerminalView {}

/// What the tab's agent last reported changed (a turn started or ended).
pub struct StatusChanged;

impl EventEmitter<StatusChanged> for TerminalView {}

/// A tab waiting to resume was opened (a click or a key in it): its session starts again now.
pub struct Resume;

impl EventEmitter<Resume> for TerminalView {}

impl TerminalView {
    pub fn new(
        launch: Launch,
        cwd: PathBuf,
        env: HashMap<String, String>,
        record: Option<Record>,
        meta: serde_json::Value,
        mono: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        let session_path = record.as_ref().map(|record| record.file.path.clone());
        let agent = match &launch {
            Launch::Shell => None,
            Launch::Agent(agent) => Some(agent),
        };
        let plan = crate::host::launch::plan(agent, cwd, env, session_path.as_deref());
        let context = crate::host::launch::Context {
            session_id: record.as_ref().map(|record| record.file.id.clone()).unwrap_or_default(),
            session_path: session_path.clone(),
            fox: record.as_ref().and_then(|record| record.fox.clone()),
            company: record.as_ref().and_then(|record| record.company.clone()),
            project: record.as_ref().and_then(|record| record.project.clone()),
            task: record.as_ref().and_then(|record| record.task.clone()),
            prompt_arg: record.as_ref().is_some_and(|record| record.prompt_arg),
        };
        if let Err(error) = crate::host::launch::record_start(&plan, &context) {
            eprintln!("loomfox: could not write its session file: {error}");
        }
        let session = session_path.clone().map(followed);
        // The session host keeps the program running past this app (quit, update); without
        // one, the tab runs it itself. The shell's meta (the row's folder and fox) gains what
        // runs and the session file.
        let mut meta = meta;
        for (key, value) in crate::host::launch::meta(&plan, &context).as_object().into_iter().flatten() {
            if key != "worktree" && key != "fox" {
                meta[key] = value.clone();
            }
        }
        let crate::host::launch::Plan { spec, name, .. } = plan;
        let hosted = crate::host::shared().and_then(|host| match host.spawn(&spec, GridSize::default(), meta) {
            Ok((terminal, info)) => Some((terminal, info.id, host)),
            Err(error) => {
                eprintln!("loomfox: the session host couldn't start {name} ({error}); running it here");
                None
            },
        });
        let (terminal, host) = match hosted {
            Some((terminal, id, host)) => (Ok(terminal), Some((id, host))),
            None => {
                // Its run is this app's: a host that starts meanwhile leaves it to this app.
                if let Some(path) = &session_path {
                    loomfox_core::run_end::claim(path, loomfox_core::run_end::app_owner());
                }
                // Started with no signal blocked, whichever thread this is ([`with_signals_unblocked`]).
                //
                // [`with_signals_unblocked`]: loomfox_core::platform::with_signals_unblocked
                let terminal = loomfox_core::platform::with_signals_unblocked(|| Terminal::spawn(spec, GridSize::default()));
                (terminal.map_err(|error| t!("term.could_not_start", name = name, error = error).into_owned()), None)
            },
        };
        let own = (host.is_none() && terminal.is_ok()).then(|| session_path.clone()).flatten();
        let started = terminal.is_ok();
        let agent = matches!(launch, Launch::Agent(_));
        let mut view = Self::with_terminal(terminal, launch, session, name, mono, cx);
        // Until its agent first draws, the tab says it is starting.
        view.starting = agent && started;
        if let Some(path) = &own {
            crate::data::app_session_started(path);
        }
        view.own_session = own;
        if let Some((id, host)) = host {
            view.host_id = Some(id);
            view.host = Some(host);
        } else if !started && let Some(path) = &session_path {
            // Its program never started: its run (if it is one) ends now, not on a later sweep.
            loomfox_core::run_end::end_session(path, loomfox_core::run_end::How::SpawnFailed);
        }
        view
    }

    /// A one-off `script` in the login shell (`$SHELL -lc`), run by this app rather than the
    /// session host, with no session file: an agent's installer, shown while it runs.
    pub fn command(
        name: String,
        script: String,
        cwd: PathBuf,
        env: HashMap<String, String>,
        mono: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        let (program, args) = crate::host::launch::script_command(script);
        let spec = loomfox_term::SpawnSpec {
            program,
            args,
            cwd,
            env,
            title: None,
        };
        let terminal = loomfox_core::platform::with_signals_unblocked(|| Terminal::spawn(spec, GridSize::default()))
            .map_err(|error| t!("term.could_not_start", name = name, error = error).into_owned());
        let mut view = Self::with_terminal(terminal, Launch::Shell, None, name, mono, cx);
        view.one_off = true;
        view
    }

    /// A tab for a session the host kept from an earlier app: its output so far, then what
    /// follows. Its session file already has its start.
    pub fn restore(
        host: &std::sync::Arc<crate::host::client::Host>,
        info: &crate::host::Info,
        launch: Launch,
        mono: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = info.meta["name"].as_str().unwrap_or(&info.program).to_string();
        let terminal = host.attach(info).map_err(|error| t!("term.could_not_show", name = name, error = error).into_owned());
        Self::hosted(host, terminal, info, launch, mono, cx)
    }

    /// A tab for the session the host runs as `info`, shown by `terminal`.
    pub fn hosted(
        host: &std::sync::Arc<crate::host::client::Host>,
        terminal: Result<Terminal, String>,
        info: &crate::host::Info,
        launch: Launch,
        mono: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = info.meta["name"].as_str().unwrap_or(&info.program).to_string();
        let session = info.meta["session"].as_str().map(PathBuf::from).map(followed);
        let mut view = Self::with_terminal(terminal, launch, session, name, mono, cx);
        view.host_id = Some(info.id);
        view.host = Some(host.clone());
        view
    }

    /// A tab for a session whose program ended while no app showed it: no terminal, its final
    /// state from its file, until you close it.
    pub fn ended(file: PathBuf, launch: Launch, name: String, why: String, mono: SharedString, cx: &mut Context<Self>) -> Self {
        Self::with_terminal(Err(why), launch, Some(followed(file)), name, mono, cx)
    }

    /// A tab for a session whose program went with the session host: idle, with nothing
    /// running, until you open it ([`Resume`]).
    pub fn waiting(file: PathBuf, launch: Launch, name: String, mono: SharedString, cx: &mut Context<Self>) -> Self {
        let mut view = Self::with_terminal(Err(String::new()), launch, Some(followed(file)), name, mono, cx);
        view.error = None;
        view.waiting = true;
        view
    }

    /// Its program went with the host: it waits, idle, keeping what it last showed, until you
    /// open it.
    pub fn wait_to_resume(&mut self, cx: &mut Context<Self>) {
        self.waiting = true;
        self.host_id = None;
        cx.notify();
    }

    /// Waiting to be opened before its session starts again.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// The session started again on `host` as `info`: this tab shows it from now on.
    pub fn resume_with(
        &mut self,
        host: &std::sync::Arc<crate::host::client::Host>,
        terminal: Terminal,
        info: &crate::host::Info,
        cx: &mut Context<Self>,
    ) {
        Self::follow(&terminal, cx);
        self.terminal = Some(terminal);
        self.error = None;
        self.waiting = false;
        self.host_id = Some(info.id);
        self.host = Some(host.clone());
        cx.notify();
    }

    /// It couldn't start again: the tab says why, until you close it.
    pub fn resume_failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.waiting = false;
        self.terminal = None;
        self.error = Some(why);
        cx.notify();
    }

    /// Applies what `terminal` sends (output, title, bell, exit) to this view as it comes.
    fn follow(terminal: &Terminal, cx: &mut Context<Self>) {
        let events = terminal.events();
        cx.spawn(async move |this, cx| {
            while let Ok(first) = events.recv().await {
                let mut batch = vec![first];
                while let Ok(event) = events.try_recv() {
                    batch.push(event);
                }
                let applied = this.update(cx, |view, cx| {
                    if view.starting && batch.iter().any(|event| matches!(event, TermEvent::Wakeup | TermEvent::Exited(_))) {
                        view.starting = false;
                        cx.notify();
                    }
                    if batch.iter().any(|event| matches!(event, TermEvent::Wakeup))
                        && view.typed.is_none_or(|at| at.elapsed() >= ECHO)
                    {
                        view.printed = Some(Instant::now());
                    }
                    if let Some(terminal) = view.terminal.as_mut() {
                        batch.iter().for_each(|event| terminal.apply(event));
                    }
                    for event in &batch {
                        match event {
                            TermEvent::Bell => view.bell = true,
                            TermEvent::CommandFinished(code) => view.front_tracker.finished(*code),
                            _ => {},
                        }
                    }
                    // The front agent's own report or title moved: look again now, not at
                    // the next foreground check.
                    if view.front.is_some()
                        && batch.iter().any(|event| matches!(event, TermEvent::ProgramStatus(_) | TermEvent::Title(_)))
                    {
                        view.look_at_front();
                    }
                    if let Some(code) = batch.iter().find_map(|event| match event {
                        TermEvent::Exited(code) => Some(*code),
                        _ => None,
                    }) {
                        view.record_exit(code);
                        cx.emit(Exited);
                    }
                    let shown = view.shown;
                    view.announce_status(cx);
                    // Only new output: redraw where the screen shows, not every panel that
                    // reads this view.
                    if view.shown == shown && batch.iter().all(|event| matches!(event, TermEvent::Wakeup)) {
                        view.screen.update(cx, |_, cx| cx.notify());
                    } else {
                        cx.notify();
                    }
                });
                if applied.is_err() {
                    break;
                }
                cx.background_executor().timer(REDRAW_THROTTLE).await;
            }
        })
        .detach();
    }

    /// A tab showing `terminal`, which a test feeds by hand.
    #[cfg(test)]
    pub(in crate::shell) fn fed(terminal: Terminal, cx: &mut Context<Self>) -> Self {
        Self::with_terminal(Ok(terminal), Launch::Shell, None, "sh".into(), "".into(), cx)
    }

    fn with_terminal(
        terminal: Result<Terminal, String>,
        launch: Launch,
        session: Option<Session>,
        name: String,
        mono: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        let (terminal, error) = match terminal {
            Ok(terminal) => (Some(terminal), None),
            Err(error) => (None, Some(error)),
        };
        if let Some(terminal) = &terminal {
            Self::follow(terminal, cx);
        }
        if session.is_some() {
            // Follow the statuses the agent's hooks append.
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(SESSION_POLL).await;
                    if this.update(cx, |view, cx| view.poll_session(cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        Self {
            terminal,
            error,
            launch,
            session,
            name,
            focus: cx.focus_handle(),
            screen: cx.new(|_| Screen),
            // The grid needs equal-width cells: the one place the app keeps a monospace font.
            mono: { let _ = mono; crate::tokens::fonts::code(cx) },
            palette: Palette::loomfox(),
            scroll_remainder: 0.0,
            grid: Rc::default(),
            held: None,
            last_cell: None,
            pointer: None,
            link: None,
            host_id: None,
            host: None,
            own_session: None,
            recent_images: Vec::new(),
            drop_notice: None,
            one_off: false,
            front: None,
            printed: None,
            typed: None,
            front_tracker: FrontTracker::default(),
            shown: SessionStatus::Idle,
            bell: false,
            opened: loomfox_core::time::now_secs(),
            waiting: false,
            starting: false,
        }
    }

    /// Pastes `text` (bracketed, when the program asked for that), so nothing in it runs.
    pub fn paste_text(&self, text: &str) {
        if let Some(terminal) = &self.terminal {
            terminal.paste(text);
        }
    }

    /// Images dropped here, newest first.
    pub fn recent_images(&self) -> &[PathBuf] {
        &self.recent_images
    }

    /// Why the last drop was refused, if it was.
    pub fn drop_notice(&self) -> Option<&str> {
        self.drop_notice.as_deref()
    }

    /// Puts dropped files' paths in as one paste (bracketed when the program asked for it):
    /// shell-quoted, images raw (see [`crate::file_drop`]). A name with control characters
    /// that the program can't take safely is refused with a notice instead.
    pub fn drop_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let Some(terminal) = &self.terminal else { return };
        let refs: Vec<&std::path::Path> = paths.iter().map(PathBuf::as_path).collect();
        let receiver = match self.launch {
            Launch::Shell => crate::file_drop::Receiver::login_shell(),
            Launch::Agent(_) => crate::file_drop::Receiver::Other,
        };
        match crate::file_drop::text(&refs, receiver) {
            Ok(text) => {
                terminal.paste(&text);
                self.drop_notice = None;
            },
            Err(notice) => {
                self.drop_notice = Some(notice);
                cx.notify();
                return;
            },
        }
        for path in paths.iter().filter(|path| crate::file_drop::is_image(path)) {
            self.recent_images.retain(|seen| seen != path);
            self.recent_images.insert(0, path.clone());
        }
        self.recent_images.truncate(4);
        cx.notify();
    }

    /// What the terminal shows.
    #[cfg(feature = "screenshot")]
    pub fn screen_text(&self) -> Option<String> {
        self.terminal.as_ref().map(|terminal| terminal.snapshot().text())
    }

    /// Its program went with the session host that ran it: a host that no longer answers.
    pub fn lost_with_host(&self) -> bool {
        !self.waiting
            && self.terminal.as_ref().is_some_and(|terminal| terminal.exit().is_some()) && self.host.as_ref().is_some_and(|host| host.went_away())
    }

    /// The session host's id for this tab's program, if the host runs it.
    #[cfg(feature = "screenshot")]
    pub fn host_id(&self) -> Option<u64> {
        self.host_id
    }

    /// Which host runs this tab's program and its id there: (host pid, session id).
    pub fn host_key(&self) -> Option<(u32, u64)> {
        Some((self.host.as_ref()?.host_pid, self.host_id?))
    }

    fn record_exit(&mut self, code: Option<i32>) {
        let hosted = self.terminal.as_ref().is_some_and(Terminal::is_remote);
        if let Some(path) = self.own_session.take() {
            crate::data::app_session_ended(&path);
        }
        if let Some(session) = &mut self.session {
            // What was appended before the exit still counts: its last status, and why it ended.
            session.read_tail();
            // The session host ends the programs it runs; if the host itself went away, its
            // programs went with it and nobody else will say so.
            if hosted {
                // The connection can end with the host alive (then the program is too): only a
                // host no longer answering, or another one in its place, took it along.
                if let Some(host) = self.host.as_ref().filter(|host| host.went_away())
                    && crate::host::probe() != Some(host.host_pid)
                {
                    loomfox_core::run_end::end_session(&session.path, loomfox_core::run_end::How::HostLost);
                }
                return;
            }
            loomfox_core::run_end::end_session(&session.path, loomfox_core::run_end::How::Exited(code));
            // A Devin tab's settings copy: what was changed in the tab goes back to the user's config.
            loomfox_agents::devin::finish_session(&session.path);
        }
    }

    fn poll_session(&mut self, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let changed = session.read_tail();
        use std::sync::atomic::Ordering;
        if session.mail_checked.is_none_or(|at| at.elapsed() >= MAIL_CHECK) && !session.checking.swap(true, Ordering::AcqRel) {
            session.mail_checked = Some(Instant::now());
            let (watch, checking, path) = (session.watch.clone(), session.checking.clone(), session.path.clone());
            let between_turns = matches!(session.reported, Some(SessionStatus::Ready | SessionStatus::Idle));
            // Counted off the UI thread; mail that waited is typed in again once the agent is
            // between turns and the keys have been quiet a while.
            let check = cx.background_executor().spawn(async move {
                let count = || watch.lock().map(|mut watch| watch.waiting(&path)).unwrap_or(0);
                let mut waiting = count();
                let mut behind_draft = false;
                if waiting > 0
                    && between_turns
                    && let Some(dir) = crate::host::dir()
                {
                    match crate::host::wake::deliver_after(&dir, &path, false, crate::host::wake::RETRY_QUIET) {
                        crate::host::wake::Delivery::Typed(_) => waiting = count(),
                        crate::host::wake::Delivery::Waiting(_, why) => behind_draft = why == crate::host::wake::DRAFT,
                        crate::host::wake::Delivery::Nothing => {},
                    }
                }
                checking.store(false, Ordering::Release);
                (waiting, behind_draft)
            });
            cx.spawn(async move |this, cx| {
                let (waiting, behind_draft) = check.await;
                let _ = this.update(cx, |view, cx| {
                    if let Some(session) = &mut view.session
                        && (session.waiting, session.behind_draft) != (waiting, behind_draft)
                    {
                        session.waiting = waiting;
                        session.behind_draft = behind_draft;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if changed {
            self.shown = self.status();
            cx.emit(StatusChanged);
            cx.notify();
        }
    }

    /// Sends [`StatusChanged`] when [`Self::status`] differs from the last one sent.
    fn announce_status(&mut self, cx: &mut Context<Self>) {
        let status = self.status();
        if status != self.shown {
            self.shown = status;
            cx.emit(StatusChanged);
        }
    }

    /// Whether the program rang the bell (BEL) since the last call; clears it. Bells in output
    /// replayed from the session host don't count.
    pub fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.bell)
    }

    /// Counts the mail waiting now rather than at the next check: another tab just finished a
    /// turn, and the mail it sent should show as its check does.
    pub fn check_mail_now(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.session {
            session.mail_checked = None;
        }
        self.poll_session(cx);
    }

    /// Messages from other agents waiting for this one: typed in when it is between turns and
    /// nobody is typing, else at the end of its turn.
    pub fn waiting_mail(&self) -> usize {
        self.session.as_ref().map_or(0, |session| session.waiting)
    }

    /// For screenshots: `count` messages wait for what is typed here. Nothing is sent or read.
    #[cfg(feature = "screenshot")]
    pub fn screenshot_mail_waits(&mut self, count: usize, cx: &mut Context<Self>) {
        let session = self.session.get_or_insert_with(|| followed(PathBuf::new()));
        // Never looked up again, which would find none.
        session.checking.store(true, std::sync::atomic::Ordering::Release);
        session.waiting = count;
        session.behind_draft = true;
        cx.notify();
    }

    /// What to say while mail waits for what you typed here and haven't sent.
    fn mail_behind_draft(&self) -> Option<String> {
        self.session.as_ref().filter(|session| session.behind_draft && session.waiting > 0).map(|session| crate::i18n::count(session.waiting, "term.mail_waits"))
    }

    pub fn launch(&self) -> &Launch {
        &self.launch
    }

    /// A shell's program, while it runs, and not a one-off: what [`crate::foreground`] looks at.
    pub fn shell_pid(&self) -> Option<u32> {
        let terminal = self.terminal.as_ref()?;
        (self.launch == Launch::Shell && !self.one_off && terminal.exit().is_none() && terminal.pid() > 0)
            .then(|| terminal.pid())
    }

    /// Whether this runs one command (a Setup tab) rather than a shell or an agent.
    pub fn is_one_off(&self) -> bool {
        self.one_off
    }

    /// The agent running in front in this shell, if one is.
    pub fn front_agent(&self) -> Option<&AgentSpec> {
        self.front.as_ref()
    }

    /// Sets [`Self::front_agent`] and looks at what it is doing (see [`FrontTracker`]); when it
    /// leaves, records how it ended. True when the agent or its status changed, which is also
    /// announced with [`StatusChanged`].
    pub fn set_front_agent(&mut self, front: Option<AgentSpec>, cx: &mut Context<Self>) -> bool {
        let changed = self.front.as_ref().map(|spec| &spec.id) != front.as_ref().map(|spec| &spec.id);
        if changed {
            if self.front.is_some() {
                self.front_tracker.left();
            }
            if front.is_some() {
                self.front_tracker.started();
            }
        }
        self.front = front;
        if self.front.is_some() {
            self.look_at_front();
        }
        let before = self.shown;
        self.announce_status(cx);
        changed || self.shown != before
    }

    /// One look at the front agent: its OSC 7501 report, a choice on screen, its title and
    /// whether it printed lately.
    fn look_at_front(&mut self) {
        let Some(terminal) = &self.terminal else { return };
        let look = Look {
            program: terminal.program_status().map(|status| program_status(status.state)),
            asking: crate::host::wake::shows_choice(&terminal.snapshot().text()),
            title: terminal.program_title().and_then(title_status),
            printing: self.printed.is_some_and(|at| at.elapsed() < PRINTING),
        };
        self.front_tracker.look(look);
    }

    /// The program's own title (OSC 0/2), if it set one.
    pub fn program_title(&self) -> Option<&str> {
        self.terminal.as_ref().and_then(|terminal| terminal.program_title()).filter(|title| !title.trim().is_empty())
    }

    /// When this tab was opened, in Unix seconds.
    pub fn opened(&self) -> u64 {
        self.opened
    }

    /// The program's own title (OSC 0/2), else the program name.
    pub fn title(&self) -> String {
        self.terminal
            .as_ref()
            .and_then(|terminal| terminal.program_title())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(&self.name)
            .to_string()
    }

    /// The process exit first, then what the agent's hooks reported, then what the program
    /// reported itself (OSC 7501), then running (idle for a shell at its prompt, working for an
    /// agent or a one-off command). A shell with an agent typed into it (no hooks) shows that
    /// agent's status, and once it left, how it ended (done or failed).
    pub fn status(&self) -> SessionStatus {
        if self.waiting {
            return SessionStatus::Idle;
        }
        // Its program couldn't be started or shown: failed (the tab offers Close), never a
        // question nobody is asking.
        let Some(terminal) = &self.terminal else {
            return SessionStatus::Failed;
        };
        let reported = self.session.as_ref().and_then(|session| session.reported);
        let shell = self.launch == Launch::Shell && !self.one_off;
        if shell
            && terminal.exit().is_none()
            && let Some(front) = self.front_tracker.status(self.front.is_some())
        {
            // The session host marks a choice on screen as needs you in the session file.
            return if reported == Some(SessionStatus::NeedsYou) && self.front.is_some() { SessionStatus::NeedsYou } else { front };
        }
        let program = (!shell).then(|| terminal.program_status()).flatten().map(|status| program_status(status.state));
        SessionStatus::effective(shell, reported.or(program), self.exit())
    }

    /// The non-zero exit code behind a failed status, when known: the tab's program's, or for a
    /// shell the agent that ran in front of it (only shells with prompt marks, OSC 133 D, say).
    pub fn failed_exit_code(&self) -> Option<i32> {
        if self.waiting {
            return None;
        }
        self.terminal.as_ref()?;
        self.exit().flatten().or_else(|| self.front_tracker.exit_code()).filter(|code| *code != 0)
    }

    /// How the program ended: `None` while it runs, `Some(code)` after (`code` is `None` for a
    /// signal). One ended because its folder went reads as [`exit_read`] says.
    pub fn exit(&self) -> Option<Option<i32>> {
        if self.waiting {
            return None;
        }
        let exit = self.terminal.as_ref().and_then(|terminal| terminal.exit());
        exit_read(exit, self.folder_gone(), self.session.as_ref().and_then(|session| session.reported))
    }

    /// Whether Loomfox ended its program because its folder went (its task merged, its project
    /// removed): its session file says how it stands, not the kill's exit code.
    pub fn folder_gone(&self) -> bool {
        self.session.as_ref().is_some_and(|session| session.folder_gone)
    }

    /// What the agent said with its last status, such as Claude's notification message.
    pub fn status_detail(&self) -> Option<&str> {
        self.session.as_ref().and_then(|session| session.detail.as_deref())
    }

    pub fn session_path(&self) -> Option<&std::path::Path> {
        self.session.as_ref().map(|session| session.path.as_path())
    }

    /// Sends `text` on Loomfox's behalf (a first prompt), not as your typing: the host holds it
    /// while the program is at a trust prompt.
    pub fn inject_text(&self, text: &str) {
        if let Some(terminal) = &self.terminal {
            terminal.inject(text.as_bytes().to_vec());
        }
    }

    /// [`Self::paste_text`] on Loomfox's behalf ([`Self::inject_text`]).
    pub fn inject_paste(&self, text: &str) {
        if let Some(terminal) = &self.terminal {
            terminal.inject_paste(text);
        }
    }

    /// Whether the screen shows an agent's folder-trust prompt now (which only you answer).
    pub fn at_trust_prompt(&self) -> bool {
        self.terminal.as_ref().is_some_and(|terminal| loomfox_host::server::asks_trust(terminal.snapshot().text().as_bytes()).is_some())
    }

    /// Types `text` into the program, as if typed.
    pub fn type_text(&self, text: &str) {
        if let Some(terminal) = &self.terminal {
            terminal.write(text.as_bytes().to_vec());
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting {
            cx.emit(Resume);
            return;
        }
        self.typed = Some(Instant::now());
        let Some(terminal) = &self.terminal else {
            return;
        };
        // Typing scrolls the view back down to the end, which a program that doesn't echo
        // never redraws.
        if terminal.scrolled_back() {
            cx.notify();
        }
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if modifiers.platform {
            // Everything else with Command stays with the app (Cmd+T, Cmd+W, Cmd+K, ...).
            match keystroke.key.as_str() {
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        terminal.paste(&text);
                        cx.stop_propagation();
                    }
                },
                "c" => {
                    if let Some(text) = terminal.selection_text() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        cx.stop_propagation();
                    }
                },
                _ => {},
            }
            return;
        }
        let input = KeyInput {
            key: &keystroke.key,
            key_char: keystroke.key_char.as_deref(),
            ctrl: modifiers.control,
            alt: modifiers.alt,
            shift: modifiers.shift,
            platform: false,
        };
        if let Some(bytes) = key_to_bytes(&input, terminal.app_cursor()) {
            terminal.write(bytes);
            cx.stop_propagation();
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(terminal) = &self.terminal else {
            return;
        };
        let delta = event.delta.pixel_delta(px(LINE_HEIGHT)).y;
        self.scroll_remainder += f32::from(delta) / LINE_HEIGHT;
        let lines = self.scroll_remainder.trunc();
        if lines != 0.0 {
            self.scroll_remainder -= lines;
            // A program tracking the mouse gets the wheel instead of the scrollback.
            let wheel = if lines > 0.0 { MouseReport::WheelUp } else { MouseReport::WheelDown };
            if !event.modifiers.shift && terminal.mouse_mode().wants(wheel) {
                for _ in 0..(lines.abs() as usize).min(10) {
                    self.report(wheel, event.position, event.modifiers);
                }
                return;
            }
            // Scrolling up (positive delta) goes back into history.
            if terminal.scroll(lines as i32) {
                cx.notify();
            }
        }
    }
}

impl TerminalView {
    /// The zero-based cell under `position`, clamped to the grid.
    fn cell_at(&self, position: Point<Pixels>) -> Option<(u16, u16)> {
        let (origin, cell_width) = self.grid.get()?;
        let size = self.terminal.as_ref()?.size();
        let col = (f32::from(position.x - origin.x) / f32::from(cell_width)).floor().max(0.0) as u16;
        let row = (f32::from(position.y - origin.y) / LINE_HEIGHT).floor().max(0.0) as u16;
        Some((col.min(size.cols.saturating_sub(1)), row.min(size.rows.saturating_sub(1))))
    }

    /// Sends `report` to the program if it tracks the mouse. Shift keeps the mouse local, as
    /// in other terminals. Returns whether it was sent.
    fn report(&mut self, report: MouseReport, position: Point<Pixels>, modifiers: Modifiers) -> bool {
        let Some(terminal) = &self.terminal else { return false };
        let mode = terminal.mouse_mode();
        if modifiers.shift || !mode.wants(report) {
            return false;
        }
        let Some((col, row)) = self.cell_at(position) else { return false };
        if matches!(report, MouseReport::Move(_)) && self.last_cell == Some((col, row)) {
            return true;
        }
        self.last_cell = Some((col, row));
        let mods = MouseModifiers { shift: false, alt: modifiers.alt, ctrl: modifiers.control };
        if let Some(bytes) = encode_mouse(report, col, row, mods, mode.sgr) {
            terminal.write(bytes);
        }
        true
    }

    /// The cell under `position`, or `None` outside the grid.
    fn cell_in_grid(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
        let (origin, cell_width) = self.grid.get()?;
        let size = self.terminal.as_ref()?.size();
        let col = f32::from(position.x - origin.x) / f32::from(cell_width);
        let row = f32::from(position.y - origin.y) / LINE_HEIGHT;
        let inside = col >= 0.0 && row >= 0.0 && col < f32::from(size.cols) && row < f32::from(size.rows);
        inside.then_some((col as usize, row as usize))
    }

    /// The openable link under `position`.
    fn link_under(&self, position: Point<Pixels>) -> Option<Link> {
        let (col, row) = self.cell_in_grid(position)?;
        self.terminal.as_ref()?.snapshot().link_at(row, col)
    }

    /// Follows the mouse for Command-hover: the link under it is underlined while Command is
    /// held, as in iTerm, Ghostty and VS Code.
    fn hover_link(&mut self, position: Option<Point<Pixels>>, modifiers: Modifiers, cx: &mut Context<Self>) {
        self.pointer = position;
        let link = position.filter(|_| modifiers.platform).and_then(|position| self.link_under(position));
        if link != self.link {
            self.link = link;
            cx.notify();
        }
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.waiting {
            cx.emit(Resume);
            return;
        }
        // Command-click opens a link in the browser, even while the program tracks the mouse;
        // the program never sees that click.
        if event.button == MouseButton::Left
            && event.modifiers.platform
            && let Some(link) = self.link_under(event.position)
        {
            cx.open_url(&link.uri);
            cx.stop_propagation();
            return;
        }
        let Some(button) = term_button(event.button) else { return };
        if self.report(MouseReport::Press(button), event.position, event.modifiers) {
            self.held = Some(button);
            cx.stop_propagation();
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(button) = term_button(event.button) else { return };
        if self.held.take().is_some() && self.report(MouseReport::Release(button), event.position, event.modifiers) {
            cx.stop_propagation();
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.hover_link(Some(event.position), event.modifiers, cx);
        let held = self.held.filter(|_| event.pressed_button.is_some());
        self.report(MouseReport::Move(held), event.position, event.modifiers);
    }
}

fn term_button(button: MouseButton) -> Option<loomfox_term::MouseButton> {
    match button {
        MouseButton::Left => Some(loomfox_term::MouseButton::Left),
        MouseButton::Middle => Some(loomfox_term::MouseButton::Middle),
        MouseButton::Right => Some(loomfox_term::MouseButton::Right),
        _ => None,
    }
}

impl TerminalView {
    /// The tab is going away (closed, or the app quits) while its process runs: the process is
    /// hung up on, so its session file gets an exit line. Only once. A program in the session
    /// host keeps running when the app quits, and the host writes its exit line.
    pub fn record_hangup(&mut self) {
        let running = self.terminal.as_ref().is_some_and(|terminal| terminal.exit().is_none() && !terminal.is_remote());
        if let Some(path) = self.own_session.take() {
            crate::data::app_session_ended(&path);
        }
        if running && let Some(session) = self.session.take() {
            // Its program goes with this app.
            loomfox_core::run_end::end_session(&session.path, loomfox_core::run_end::How::HostLost);
            loomfox_agents::devin::finish_session(&session.path);
        }
    }
}

impl TerminalView {
    /// The tab was closed: end its program (in the session host too). Its session file says
    /// first that you closed it (its exit line's `how: closed`, and its run ended as closed by
    /// you), so the hang-up that follows isn't read as a crash or a missing report, now or after a restart.
    pub fn close(&mut self) {
        // [`Self::end`] ends a session whose program runs; one that already exited is closed by
        // you too (its exit line gains `how: closed`), so it leaves Needs you.
        let exited = self.terminal.as_ref().is_none_or(|terminal| terminal.exit().is_some());
        if exited && let Some(session) = &self.session {
            loomfox_core::run_end::end_session(&session.path, loomfox_core::run_end::How::Closed);
        }
        self.end(loomfox_core::run_end::How::Closed);
    }

    /// Ends its program, recorded as `how` (closed by you, its folder gone) first.
    pub fn end(&mut self, how: loomfox_core::run_end::How) {
        let running = self.terminal.as_ref().is_some_and(|terminal| terminal.exit().is_none());
        if running && let Some(session) = &self.session {
            loomfox_core::run_end::end_session(&session.path, how);
        }
        if let Some(path) = self.own_session.take() {
            crate::data::app_session_ended(&path);
        }
        if let Some(terminal) = &self.terminal {
            terminal.kill();
        }
    }

    /// Pauses (`true`) or resumes the program and everything it started (its process group).
    /// Only a program leading its own group (as a PTY's does, after `setsid`): never Loomfox's
    /// group nor the session host's, nor a pid not yet known.
    pub fn set_paused(&self, paused: bool) {
        let Some(terminal) = &self.terminal else { return };
        if terminal.exit().is_some() {
            return;
        }
        crate::platform::pause_group(terminal.pid(), paused);
    }

    /// The program's pid and the screen's text, for logs.
    pub fn describe(&self) -> Option<(u32, String)> {
        self.terminal.as_ref().map(|terminal| (terminal.pid(), terminal.snapshot().text()))
    }
}

impl Drop for TerminalView {
    fn drop(&mut self) {
        self.record_hangup();
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("TerminalView");
        let background = hsla(self.palette.background);
        let root = div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .min_w_0()
            .size_full()
            .bg(background)
            .map(|root| if self.link.is_some() { root.cursor_pointer() } else { root.cursor_text() })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                this.hover_link(this.pointer, event.modifiers, cx);
            }))
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                if !*hovered {
                    this.hover_link(None, window.modifiers(), cx);
                }
            }))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                this.drop_paths(paths.paths(), cx);
                window.focus(&this.focus, cx);
            }))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll(cx.listener(Self::on_scroll));
        // Edit › Copy only with a selection, Paste with a running program; Undo, Cut and Select
        // All have no meaning in a terminal, so they stay greyed out here.
        let selected = self.terminal.as_ref().is_some_and(|terminal| terminal.selection_text().is_some());
        let running = self.terminal.as_ref().is_some_and(|terminal| terminal.exit().is_none());
        let root = root
            .when(selected, |root| {
                root.on_action(cx.listener(|this, _: &crate::app_menu::CopySelection, _, cx| {
                    if let Some(text) = this.terminal.as_ref().and_then(|terminal| terminal.selection_text()) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }))
            })
            .when(running, |root| {
                root.on_action(cx.listener(|this, _: &crate::app_menu::Paste, _, cx| {
                    if let (Some(terminal), Some(text)) =
                        (&this.terminal, cx.read_from_clipboard().and_then(|item| item.text()))
                    {
                        terminal.paste(&text);
                    }
                }))
            });

        // In the UI font: these are Loomfox's words, not the program's.
        let resume_line = self.waiting.then(|| match &self.launch {
            Launch::Agent(spec) => t!("term.resume_agent", agent = spec.name).into_owned(),
            Launch::Shell => t!("term.resume_shell").into_owned(),
        });
        if self.terminal.is_none()
            && let Some(line) = resume_line.clone()
        {
            return root.child(
                div()
                    .px(px(PADDING_X))
                    .py(px(PADDING_Y))
                    .text_size(px(FONT_SIZE))
                    .text_color(hsla(self.palette.ansi[8]))
                    .child(line),
            );
        }
        if let Some(error) = &self.error {
            return root.child(
                div()
                    .px(px(PADDING_X))
                    .py(px(PADDING_Y))
                    .font_family(self.mono.clone())
                    .text_size(px(FONT_SIZE))
                    .text_color(hsla(self.palette.ansi[3]))
                    .child(error.clone()),
            );
        }

        let view = cx.entity();
        let focused = self.focus.is_focused(window);
        let exit = self.terminal.as_ref().and_then(|terminal| terminal.exit());
        let mono = self.mono.clone();
        let palette = self.palette.clone();
        let grid = self.grid.clone();
        let one_off = self.one_off;
        let folder_gone = self.folder_gone();
        let exit_line = exit.map(|code| match code {
            _ if folder_gone => t!("term.folder_gone").into_owned(),
            Some(code) if one_off => t!("term.finished_code", code = code).into_owned(),
            None if one_off => t!("term.stopped_signal").into_owned(),
            Some(code) => {
                t!("term.exited_code", code = code).into_owned()
            },
            None => t!("term.exited_signal").into_owned(),
        });
        // Waiting to resume, it shows what it last showed and how to go on.
        let exit_line = resume_line.or(exit_line);
        // Yours to act on: in the waiting orange the chat's line has, not the dim exit grey.
        let draft_line = exit_line.is_none().then(|| self.mail_behind_draft()).flatten();
        // In the UI font, over the empty grid: Loomfox's words while the agent comes up.
        let starting = (self.starting && exit.is_none()).then(|| {
            let theme = crate::tokens::theme::ActiveTheme::theme(&**cx).clone();
            let agent = match &self.launch {
                Launch::Agent(spec) => spec.name.clone(),
                Launch::Shell => self.name.clone(),
            };
            crate::shell::pages::onboarding::probed(
                "term-starting",
                div()
                    .absolute()
                    .top(px(PADDING_Y))
                    .left(px(PADDING_X))
                    .flex()
                    .items_center()
                    .gap_2()
                    .font_family(crate::tokens::fonts::SANS)
                    .text_size(px(13.0))
                    .text_color(theme.muted_foreground)
                    .child(crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Working, 14.0, "term-starting", &theme, cx))
                    .child(t!("term.starting_agent", agent = agent).into_owned()),
            )
        });
        root.flex()
            .flex_col()
            .relative()
            .child(
                canvas(
                    move |bounds, window, cx| prepaint(&view, &mono, bounds, window, cx),
                    // No cursor once the program is gone.
                    move |bounds, frame, window, cx| {
                        grid.set(Some((bounds.origin + point(px(PADDING_X), px(PADDING_Y)), frame.cell_width)));
                        paint(frame, &palette, focused, exit.is_some(), bounds, window, cx)
                    },
                )
                .flex_1()
                .min_h_0()
                .w_full(),
            )
            .when_some(exit_line, |this, line| {
                this.child(
                    div()
                        .flex_none()
                        .px(px(PADDING_X))
                        .py_1()
                        .border_t_1()
                        .border_color(hsla(self.palette.ansi[0]))
                        .text_xs()
                        .text_color(hsla(self.palette.ansi[8]))
                        .child(line),
                )
            })
            .when_some(draft_line, |this, line| {
                this.child(crate::shell::pages::onboarding::probed(
                    "term-mail-waits",
                    div()
                        .flex_none()
                        .w_full()
                        .px(px(PADDING_X))
                        .py(px(6.0))
                        .border_t_1()
                        .border_color(hsla(self.palette.ansi[0]))
                        .font_family(crate::tokens::fonts::SANS)
                        .text_size(px(13.0))
                        .text_color(crate::tokens::brand::fox_orange())
                        .child(line),
                ))
            })
            .children(starting)
            // In the tree as a view, so notifying it marks this view to be drawn again.
            .child(self.screen.clone())
    }
}

/// What `paint` needs: the screen and the cell size it was laid out with.
struct Frame {
    snapshot: Option<Snapshot>,
    font: gpui::Font,
    cell_width: Pixels,
}

/// Measures a cell, resizes the PTY to fit `bounds`, and takes the screen.
fn prepaint(
    view: &Entity<TerminalView>,
    mono: &SharedString,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Frame {
    let font = gpui::font(mono.clone());
    let text_system = window.text_system();
    let font_id = text_system.resolve_font(&font);
    let cell_width =
        text_system.advance(font_id, px(FONT_SIZE), 'm').map(|advance| advance.width).unwrap_or(px(FONT_SIZE * 0.6));
    let usable = size(bounds.size.width - px(PADDING_X * 2.0), bounds.size.height - px(PADDING_Y * 2.0));
    let cols = (f32::from(usable.width) / f32::from(cell_width)).floor().max(1.0) as u16;
    let rows = (f32::from(usable.height) / LINE_HEIGHT).floor().max(1.0) as u16;
    let mut link_moved = false;
    let snapshot = view.update(cx, |view, _| {
        let terminal = view.terminal.as_mut()?;
        terminal.resize(GridSize {
            cols,
            rows,
            cell_width: f32::from(cell_width).round() as u16,
            cell_height: LINE_HEIGHT as u16,
        });
        let mut snapshot = terminal.snapshot();
        // The hovered link is looked up again on the new screen, so it follows the output.
        if view.link.is_some() {
            let cell = view.pointer.and_then(|position| view.cell_in_grid(position));
            let link = cell.and_then(|(col, row)| snapshot.link_at(row, col));
            link_moved = link != view.link;
            view.link = link;
        }
        if let Some(link) = &view.link {
            for (row, cells) in snapshot.rows.iter_mut().enumerate() {
                for (col, cell) in cells.iter_mut().enumerate() {
                    cell.underline |= link.contains(row, col);
                }
            }
        }
        Some(snapshot)
    });
    // The pointer shape comes from the link render saw: drawn again once this frame is done, as
    // a notify while drawing schedules nothing (and nothing else may draw a cached tab).
    if link_moved {
        let view = view.clone();
        cx.defer(move |cx| view.update(cx, |_, cx| cx.notify()));
    }
    Frame { snapshot, font, cell_width }
}

fn paint(
    frame: Frame,
    palette: &Palette,
    focused: bool,
    exited: bool,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(snapshot) = frame.snapshot else {
        return;
    };
    let cell_width = frame.cell_width;
    let line_height = px(LINE_HEIGHT);
    let origin = bounds.origin + point(px(PADDING_X), px(PADDING_Y));
    let cell_origin = |col: usize, row: usize| origin + point(cell_width * col as f32, line_height * row as f32);

    // Backgrounds: one quad per run of cells with the same non-default background.
    for (row, cells) in snapshot.rows.iter().enumerate() {
        let mut col = 0;
        while col < cells.len() {
            let bg = cells[col].bg;
            let start = col;
            while col < cells.len() && cells[col].bg == bg {
                col += 1;
            }
            if bg != TermColor::Background {
                let quad = Bounds::new(cell_origin(start, row), size(cell_width * (col - start) as f32, line_height));
                window.paint_quad(fill(quad, hsla(palette.resolve(bg))));
            }
        }
    }

    // The cursor goes under the text, so a block cursor's character is painted on top of it.
    let cursor = snapshot.cursor.filter(|_| !exited);
    if let Some(cursor) = cursor {
        let at = cell_origin(cursor.col, cursor.row);
        let wide = snapshot.rows.get(cursor.row).and_then(|row| row.get(cursor.col)).is_some_and(|cell| cell.wide);
        let width = if wide { cell_width * 2.0 } else { cell_width };
        let color = hsla(palette.cursor);
        let quad = match cursor.shape {
            CursorShape::Block if focused => fill(Bounds::new(at, size(width, line_height)), color),
            CursorShape::Block => outline(Bounds::new(at, size(width, line_height)), color, gpui::BorderStyle::Solid),
            CursorShape::Beam => fill(Bounds::new(at, size(px(2.0), line_height)), color),
            CursorShape::Underline => {
                fill(Bounds::new(at + point(px(0.0), line_height - px(2.0)), size(width, px(2.0))), color)
            },
        };
        window.paint_quad(quad);
    }

    for (row, cells) in snapshot.rows.iter().enumerate() {
        let solid_cursor_col = cursor
            .filter(|cursor| focused && cursor.row == row && cursor.shape == CursorShape::Block)
            .map(|cursor| cursor.col);
        let mut col = 0;
        while col < cells.len() {
            let cell = cells[col];
            if cell.spacer || (cell.c == ' ' && !cell.underline && !cell.strikeout) {
                col += 1;
                continue;
            }
            // A run: same style, ASCII only, not crossing the solid cursor.
            let start = col;
            let mut text = String::new();
            if cell.c.is_ascii() && Some(col) != solid_cursor_col {
                while col < cells.len()
                    && same_style(&cells[col], &cell)
                    && cells[col].c.is_ascii()
                    && !cells[col].spacer
                    && Some(col) != solid_cursor_col
                {
                    text.push(cells[col].c);
                    col += 1;
                }
            } else {
                text.push(cell.c);
                col += 1;
            }
            let trimmed = if cell.underline || cell.strikeout { text.as_str() } else { text.trim_end() };
            if trimmed.is_empty() {
                continue;
            }
            let on_cursor = Some(start) == solid_cursor_col;
            let color = if on_cursor { hsla(palette.background) } else { hsla(palette.resolve(cell.fg)) };
            paint_run(trimmed, &cell, color, &frame.font, cell_origin(start, row), line_height, window, cx);
        }
    }
}

fn same_style(a: &CellSnapshot, b: &CellSnapshot) -> bool {
    a.fg == b.fg && a.bold == b.bold && a.italic == b.italic && a.underline == b.underline && a.strikeout == b.strikeout
}

#[allow(clippy::too_many_arguments)]
fn paint_run(
    text: &str,
    cell: &CellSnapshot,
    color: Hsla,
    font: &gpui::Font,
    origin: gpui::Point<Pixels>,
    line_height: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let mut font = font.clone();
    if cell.bold {
        font.weight = FontWeight::BOLD;
    }
    if cell.italic {
        font.style = FontStyle::Italic;
    }
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: cell.underline.then_some(UnderlineStyle { thickness: px(1.0), color: Some(color), wavy: false }),
        strikethrough: cell.strikeout.then_some(StrikethroughStyle { thickness: px(1.0), color: Some(color) }),
    };
    let line = window.text_system().shape_line(SharedString::from(text.to_string()), px(FONT_SIZE), &[run], None);
    let _ = line.paint(origin, line_height, TextAlign::Left, None, window, cx);
}

fn hsla(color: Rgb) -> Hsla {
    gpui::rgb(((color.r as u32) << 16) | ((color.g as u32) << 8) | color.b as u32).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::atoms::glyphs::Glyph;
    use crate::shell::organisms::code_sidebar::session_face;

    /// A wheel past the bottom of the scrollback (or a trackpad's momentum running on there)
    /// moves nothing, so it doesn't redraw the window; one into the history does.
    #[gpui::test]
    fn a_wheel_past_the_end_of_the_scrollback_redraws_nothing(cx: &mut gpui::TestAppContext) {
        use gpui::{ScrollDelta, ScrollEvent, point, px};
        // A program in another process, fed here: no PTY thread to wake the test's executor.
        struct Mute;
        impl loomfox_term::Backend for Mute {
            fn input(&self, _: Vec<u8>) {}
            fn resize(&self, _: GridSize) {}
            fn kill(&self) {}
        }
        cx.update(crate::tokens::theme::init);
        let (terminal, mut feed) = Terminal::remote(std::sync::Arc::new(Mute), 1, "sh", GridSize::default());
        let lines: String = (1..=200).map(|n| format!("{n}\r\n")).collect();
        feed.output(lines.as_bytes());
        let (view, cx) = cx.add_window_view(|_, cx| TerminalView::with_terminal(Ok(terminal), Launch::Shell, None, "sh".into(), "Menlo".into(), cx));
        cx.run_until_parked();
        let drawn = Rc::new(std::cell::Cell::new(0));
        let counter = drawn.clone();
        cx.update(|_, cx| cx.observe(&view, move |_, _| counter.set(counter.get() + 1)).detach());
        let wheel = |lines: f32| ScrollEvent { position: point(px(100.0), px(100.0)), delta: ScrollDelta::Lines(point(0.0, lines)), ..Default::default() };
        for _ in 0..10 {
            cx.simulate_event(wheel(-3.0));
        }
        assert_eq!(drawn.get(), 0, "already at the bottom");
        cx.simulate_event(wheel(3.0));
        assert_eq!(drawn.get(), 1, "back into the history");
    }

    /// Typing brings a view scrolled back down to the end: it is drawn again there, even for a
    /// program that doesn't echo (a cached tab is drawn again only when notified).
    #[gpui::test]
    fn typing_while_scrolled_back_redraws_at_the_end(cx: &mut gpui::TestAppContext) {
        use gpui::{ScrollDelta, ScrollEvent, point, px};
        struct Mute;
        impl loomfox_term::Backend for Mute {
            fn input(&self, _: Vec<u8>) {}
            fn resize(&self, _: GridSize) {}
            fn kill(&self) {}
        }
        cx.update(crate::tokens::theme::init);
        let (terminal, mut feed) = Terminal::remote(std::sync::Arc::new(Mute), 1, "sh", GridSize::default());
        let lines: String = (1..=200).map(|n| format!("{n}\r\n")).collect();
        feed.output(lines.as_bytes());
        let (view, cx) = cx.add_window_view(|_, cx| TerminalView::with_terminal(Ok(terminal), Launch::Shell, None, "sh".into(), "Menlo".into(), cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.simulate_event(ScrollEvent { position: point(px(100.0), px(100.0)), delta: ScrollDelta::Lines(point(0.0, 3.0)), ..Default::default() });
        let drawn = Rc::new(std::cell::Cell::new(0));
        let counter = drawn.clone();
        cx.update(|_, cx| cx.observe(&view, move |_, _| counter.set(counter.get() + 1)).detach());
        cx.simulate_keystrokes("a");
        assert_eq!(drawn.get(), 1, "drawn at the end");
        assert!(!view.read_with(cx, |view, _| view.terminal.as_ref().unwrap().scrolled_back()));
        cx.simulate_keystrokes("b");
        assert_eq!(drawn.get(), 1, "at the end already: the echo redraws it");
    }

    /// Output scrolls a Command-hovered link out from under a still pointer: the view is drawn
    /// again for its pointer shape, though only the screen was notified for the output.
    #[gpui::test]
    fn a_link_scrolled_away_under_the_pointer_redraws_the_view(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, point, px};
        struct Mute;
        impl loomfox_term::Backend for Mute {
            fn input(&self, _: Vec<u8>) {}
            fn resize(&self, _: GridSize) {}
            fn kill(&self) {}
        }
        cx.update(crate::tokens::theme::init);
        let (terminal, mut feed) = Terminal::remote(std::sync::Arc::new(Mute), 1, "sh", GridSize::default());
        feed.output(b"https://example.com/docs\r\n");
        let (view, cx) = cx.add_window_view(|_, cx| TerminalView::with_terminal(Ok(terminal), Launch::Shell, None, "sh".into(), "Menlo".into(), cx));
        cx.run_until_parked();
        cx.simulate_mouse_move(point(px(PADDING_X + 4.0), px(PADDING_Y + LINE_HEIGHT / 2.0)), None, Modifiers::command());
        cx.run_until_parked();
        assert!(view.read_with(cx, |view, _| view.link.is_some()), "the link under the pointer");
        let drawn = Rc::new(std::cell::Cell::new(0));
        let counter = drawn.clone();
        cx.update(|_, cx| cx.observe(&view, move |_, _| counter.set(counter.get() + 1)).detach());
        let lines: String = (1..=80).map(|n| format!("{n}\r\n")).collect();
        feed.output(lines.as_bytes());
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
        assert!(view.read_with(cx, |view, _| view.link.is_none()), "scrolled away");
        assert_eq!(drawn.get(), 1, "drawn again with the text pointer");
    }

    /// A task merged with its session open: Loomfox ends the program as its folder goes, and the
    /// kill's code (129) and its last hook don't make a finished session read as failed.
    #[test]
    fn a_session_whose_folder_went_keeps_its_last_state() {
        let status = |status, detail: &str| SessionEvent::Status { status, detail: Some(detail.into()) };
        let exit = |how: &str| SessionEvent::Exit { code: None, how: Some(how.into()) };
        let read = |events: Vec<SessionEvent>| {
            let mut session = followed(PathBuf::from("/none.jsonl"));
            events.into_iter().for_each(|event| {
                session.take(event);
            });
            let exit = exit_read(Some(Some(129)), session.folder_gone, session.reported);
            let shown = SessionStatus::effective(false, session.reported, exit);
            (shown, session_face(None, shown, exit, exit.flatten().filter(|code| *code != 0), None, false, 0).0)
        };
        let done = status(SessionStatus::Ready, "Stop");
        let merged = vec![done.clone(), exit("folder_gone"), status(SessionStatus::Idle, "SessionEnd")];
        assert_eq!(read(merged), (SessionStatus::Ready, Glyph::Done));
        // Cut off mid-turn: interrupted, not done.
        assert_eq!(read(vec![status(SessionStatus::Working, "PreToolUse"), exit("folder_gone")]).1, Glyph::Interrupted);
        // A program that went by itself still says how.
        assert_eq!(read(vec![done.clone(), exit("exited")]), (SessionStatus::Failed, Glyph::Failed));
        // Still running: nothing ended.
        assert_eq!(exit_read(None, true, Some(SessionStatus::Ready)), None);
    }
}
