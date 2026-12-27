//! Terminals for session tabs.
//!
//! A [`Terminal`] runs one program in a PTY and keeps its screen with `alacritty_terminal`
//! (Apache-2.0). The UI reads a [`Snapshot`] of the visible cells, sends input with
//! [`Terminal::write`], and redraws when [`Terminal::events`] yields. Nothing here comes from
//! Zed's GPL `terminal` or `terminal_view` crates.

mod color;
mod host_pty;
mod keys;
pub mod lanes;
mod links;
mod mouse;
pub mod program_status;

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{CursorShape as VteCursorShape, Processor};

pub use color::{Palette, Rgb, TermColor, rgb};
pub use host_pty::{HostPty, PtyExit, PtyInput, PtyOutput, PtyProcess};
pub use keys::{KeyInput, key_to_bytes};
pub use links::{Link, is_openable};
pub use mouse::{MouseButton, MouseMode, MouseModifiers, MouseReport, MouseTracking, encode_mouse};
pub use program_status::{BlockedKind, ProgramState, ProgramStatus};

/// What to run, and where.
#[derive(Clone, Debug, Default)]
pub struct SpawnSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: HashMap<String, String>,
    /// A title to show until the program sets one.
    pub title: Option<String>,
}

/// The terminal's size: the grid and the pixel size of one cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Default for GridSize {
    fn default() -> Self {
        Self { cols: 80, rows: 24, cell_width: 8, cell_height: 16 }
    }
}

impl GridSize {
    fn window_size(self) -> WindowSize {
        WindowSize {
            num_lines: self.rows.max(1),
            num_cols: self.cols.max(1),
            cell_width: self.cell_width,
            cell_height: self.cell_height,
        }
    }

    fn term_size(self) -> TermSize {
        TermSize::new(self.cols.max(1) as usize, self.rows.max(1) as usize)
    }
}

/// Something the UI may want to react to. Every variant means "redraw".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TermEvent {
    /// New output.
    Wakeup,
    /// The program set its title (OSC 0/2). `None` resets it.
    Title(Option<String>),
    /// The program rang the bell (BEL). Never sent for replayed output.
    Bell,
    /// The program in front reported its status (OSC 7501, see [`program_status`]); `None` once
    /// it stopped reporting or ended without a result. Only for [`Terminal::remote`], whose
    /// output passes through a [`Feed`].
    ProgramStatus(Option<ProgramStatus>),
    /// The shell said a command finished (OSC 133 D), with its exit code when it gave one.
    /// Only shells with prompt marks send this; Loomfox adds none.
    CommandFinished(Option<i32>),
    /// The program exited. `None` if it was killed by a signal.
    Exited(Option<i32>),
}

/// A PTY owned by another process (the session host): where input, resizes and kills go.
/// The output comes back through the [`Feed`] [`Terminal::remote`] returns.
pub trait Backend: Send + Sync {
    /// Input the terminal itself sends: answers to the program's queries.
    fn input(&self, bytes: Vec<u8>);
    /// Input the user typed or pasted here. When several apps show one program, only the one
    /// typed into last answers its queries.
    fn typed(&self, bytes: Vec<u8>) {
        self.input(bytes);
    }
    /// Input Loomfox sends on its own (a first prompt), not typed by you: never counted as an
    /// answer to a prompt on screen, and held by a host while its program is at a trust prompt.
    fn inject(&self, bytes: Vec<u8>) {
        self.input(bytes);
    }
    fn resize(&self, size: GridSize);
    fn kill(&self);
}

/// Where a terminal's input goes: its own PTY loop, or a [`Backend`].
#[derive(Clone)]
enum Io {
    Local(EventLoopSender),
    Remote(Arc<dyn Backend>),
}

impl Io {
    fn input(&self, bytes: Vec<u8>) {
        match self {
            Io::Local(sender) => {
                let _ = sender.send(Msg::Input(bytes.into()));
            },
            Io::Remote(backend) => backend.input(bytes),
        }
    }
}

/// Forwards alacritty's events to the UI's channel, and answers the PTY for it.
#[derive(Clone)]
struct Listener {
    events: async_channel::Sender<TermEvent>,
    pty: Arc<FairMutex<Option<Io>>>,
    /// Set while old output is replayed: queries in it (cursor position, colours, device
    /// attributes) must not be answered into the live program as if typed.
    replaying: Arc<std::sync::atomic::AtomicBool>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let event = match event {
            Event::Wakeup => TermEvent::Wakeup,
            Event::Title(title) => TermEvent::Title(Some(title)),
            Event::ResetTitle => TermEvent::Title(None),
            // A bell in old output rang long ago.
            Event::Bell if self.replaying.load(std::sync::atomic::Ordering::SeqCst) => return,
            Event::Bell => TermEvent::Bell,
            Event::ChildExit(status) => TermEvent::Exited(status.code()),
            // Replies to queries such as cursor position reports.
            Event::PtyWrite(text) => {
                if self.replaying.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                if let Some(io) = self.pty.lock().as_ref() {
                    io.input(text.into_bytes());
                }
                return;
            },
            _ => return,
        };
        // The channel is unbounded, so this only fails once the UI dropped the terminal.
        let _ = self.events.try_send(event);
    }
}

/// How the cursor is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Beam,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorSnapshot {
    pub col: usize,
    /// Row on screen, 0 at the top.
    pub row: usize,
    pub shape: CursorShape,
}

/// One cell as the UI draws it. `fg` and `bg` are already swapped for inverse video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellSnapshot {
    pub c: char,
    pub fg: TermColor,
    pub bg: TermColor,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    /// Drawn faint (SGR 2), as agents draw the hint in an empty prompt.
    pub dim: bool,
    /// The first half of a double-width character; the next cell is its spacer.
    pub wide: bool,
    /// The second half of a double-width character: draw nothing.
    pub spacer: bool,
    /// The OSC 8 hyperlink on this cell: 0 for none, else its place in [`Snapshot::links`]
    /// plus one.
    pub link: u16,
}

impl Default for CellSnapshot {
    fn default() -> Self {
        Self {
            c: ' ',
            fg: TermColor::Foreground,
            bg: TermColor::Background,
            bold: false,
            italic: false,
            underline: false,
            strikeout: false,
            dim: false,
            wide: false,
            spacer: false,
            link: 0,
        }
    }
}

/// The visible screen.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub cols: usize,
    pub rows: Vec<Vec<CellSnapshot>>,
    /// `None` while scrolled away from the bottom or hidden by the program.
    pub cursor: Option<CursorSnapshot>,
    /// Lines scrolled back from the bottom.
    pub display_offset: usize,
    /// DECCKM, for [`key_to_bytes`].
    pub app_cursor: bool,
    /// The URIs of the OSC 8 hyperlinks on screen, one per link: see [`CellSnapshot::link`].
    pub links: Vec<String>,
    /// For each row, whether it soft-wraps into the next.
    pub wrapped: Vec<bool>,
}

impl Snapshot {
    /// The screen as plain text, one line per row with trailing spaces trimmed.
    pub fn text(&self) -> String {
        self.rows
            .iter()
            .map(|row| {
                let line: String = row.iter().filter(|cell| !cell.spacer).map(|cell| cell.c).collect();
                line.trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// A program running in a PTY, and its screen.
pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    pty: Io,
    events: async_channel::Receiver<TermEvent>,
    size: GridSize,
    pid: u32,
    program: String,
    spec_title: Option<String>,
    title: Option<String>,
    exit: Option<Option<i32>>,
    program_status: Option<ProgramStatus>,
}

impl Terminal {
    /// Starts `spec.program` in a new PTY of `size`.
    pub fn spawn(spec: SpawnSpec, size: GridSize) -> io::Result<Self> {
        let mut env = spec.env.clone();
        env.entry("TERM".into()).or_insert_with(|| "xterm-256color".into());
        env.entry("COLORTERM".into()).or_insert_with(|| "truecolor".into());
        let options = tty::Options {
            shell: Some(tty::Shell::new(spec.program.clone(), spec.args.clone())),
            working_directory: Some(spec.cwd.clone()),
            // Keep the last output of a program that exits right away.
            drain_on_exit: true,
            env,
            #[cfg(target_os = "windows")]
            escape_args: true,
        };
        let pty = tty::new(&options, size.window_size(), 0)?;
        let pid = child_pid(&pty);

        let (sender, events) = async_channel::unbounded();
        let pty_slot = Arc::new(FairMutex::new(None));
        let listener = Listener { events: sender, pty: pty_slot.clone(), replaying: Arc::default() };
        let config = Config { scrolling_history: 10_000, ..Config::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &size.term_size(), listener.clone())));
        let event_loop = EventLoop::new(term.clone(), listener, pty, true, false)?;
        let channel = Io::Local(event_loop.channel());
        *pty_slot.lock() = Some(channel.clone());
        event_loop.spawn();

        let program = std::path::Path::new(&spec.program)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or(spec.program.clone());
        Ok(Self {
            term,
            pty: channel,
            events,
            size,
            pid,
            program,
            spec_title: spec.title,
            title: None,
            exit: None,
            program_status: None,
        })
    }

    /// A terminal for a program running in another process's PTY (`pid`, started as
    /// `program`): its screen is kept here from the output given to the returned [`Feed`].
    /// Dropping it leaves the program running; [`Terminal::kill`] stops it.
    pub fn remote(backend: Arc<dyn Backend>, pid: u32, program: &str, size: GridSize) -> (Self, Feed) {
        let (sender, events) = async_channel::unbounded();
        let io = Io::Remote(backend);
        let replaying = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pty = Arc::new(FairMutex::new(Some(io.clone())));
        let listener = Listener { events: sender.clone(), pty: pty.clone(), replaying: replaying.clone() };
        let config = Config { scrolling_history: 10_000, ..Config::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &size.term_size(), listener)));
        let program = std::path::Path::new(program)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or(program.to_string());
        let feed = Feed {
            term: term.clone(),
            parser: Processor::new(),
            events: sender,
            replaying,
            pty,
            scanner: program_status::Scanner::default(),
            program_root: program_status::ProgramRoot::default(),
        };
        let terminal = Self {
            term,
            pty: io,
            events,
            size,
            pid,
            program,
            spec_title: None,
            title: None,
            exit: None,
            program_status: None,
        };
        (terminal, feed)
    }

    /// Events from the PTY thread. Await `recv()` to know when to redraw, then call
    /// [`Terminal::apply`] for each event.
    pub fn events(&self) -> async_channel::Receiver<TermEvent> {
        self.events.clone()
    }

    /// Records a title, a program status or an exit from `event`.
    pub fn apply(&mut self, event: &TermEvent) {
        match event {
            TermEvent::Title(title) => self.title = title.clone(),
            TermEvent::ProgramStatus(status) => self.program_status = status.clone(),
            TermEvent::Exited(code) => self.exit = Some(*code),
            TermEvent::Wakeup | TermEvent::Bell | TermEvent::CommandFinished(_) => {},
        }
    }

    /// Drains pending events without waiting and applies them. Returns how many there were.
    pub fn poll(&mut self) -> usize {
        let mut count = 0;
        while let Ok(event) = self.events.try_recv() {
            self.apply(&event);
            count += 1;
        }
        count
    }

    /// Sends input to the program. Typing scrolls back to the bottom, as in most terminals.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let bytes = bytes.into();
        if bytes.is_empty() || self.exit.is_some() {
            return;
        }
        {
            let mut term = self.term.lock();
            if term.grid().display_offset() != 0 {
                term.scroll_display(Scroll::Bottom);
            }
        }
        match &self.pty {
            Io::Remote(backend) => backend.typed(bytes),
            local => local.input(bytes),
        }
    }

    /// Sends `bytes` on Loomfox's behalf, not as your typing ([`Backend::inject`]).
    pub fn inject(&self, bytes: impl Into<Vec<u8>>) {
        let bytes = bytes.into();
        if bytes.is_empty() || self.exit.is_some() {
            return;
        }
        match &self.pty {
            Io::Remote(backend) => backend.inject(bytes),
            local => local.input(bytes),
        }
    }

    /// [`Self::paste`] on Loomfox's behalf ([`Self::inject`]).
    pub fn inject_paste(&self, text: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.inject(paste_bytes(text, bracketed));
    }

    /// Pastes `text`, wrapped in bracketed-paste markers when the program asked for them.
    pub fn paste(&self, text: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.write(paste_bytes(text, bracketed));
    }

    pub fn resize(&mut self, size: GridSize) {
        if size == self.size || size.cols == 0 || size.rows == 0 {
            return;
        }
        self.size = size;
        self.term.lock().resize(size.term_size());
        match &self.pty {
            Io::Local(sender) => {
                let _ = sender.send(Msg::Resize(size.window_size()));
            },
            Io::Remote(backend) => backend.resize(size),
        }
    }

    pub fn size(&self) -> GridSize {
        self.size
    }

    /// Scrolls the view by `lines`: positive goes back into history. False when it didn't move
    /// (already at the top or the bottom), so there is nothing to redraw.
    pub fn scroll(&self, lines: i32) -> bool {
        if lines == 0 {
            return false;
        }
        let mut term = self.term.lock();
        let before = term.grid().display_offset();
        term.scroll_display(Scroll::Delta(lines));
        term.grid().display_offset() != before
    }

    /// Whether the view is scrolled back from the end, which typing brings it down to.
    pub fn scrolled_back(&self) -> bool {
        self.term.lock().grid().display_offset() != 0
    }

    /// Whether the program switched arrows to application mode (DECCKM), for [`key_to_bytes`].
    pub fn app_cursor(&self) -> bool {
        self.term.lock().mode().contains(TermMode::APP_CURSOR)
    }

    /// The mouse events the program asked for, if any.
    pub fn mouse_mode(&self) -> MouseMode {
        let term = self.term.lock();
        let mode = term.mode();
        let tracking = if mode.contains(TermMode::MOUSE_MOTION) {
            MouseTracking::Motion
        } else if mode.contains(TermMode::MOUSE_DRAG) {
            MouseTracking::Drag
        } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
            MouseTracking::Click
        } else {
            MouseTracking::Off
        };
        MouseMode { tracking, sgr: mode.contains(TermMode::SGR_MOUSE) }
    }

    /// The visible screen, read under the terminal's lock.
    pub fn snapshot(&self) -> Snapshot {
        let term = self.term.lock();
        let content = term.renderable_content();
        let cols = term.columns();
        let lines = term.screen_lines();
        let offset = content.display_offset as i32;
        let mut rows = vec![vec![CellSnapshot::default(); cols]; lines];
        let mut wrapped = vec![false; lines];
        let mut links = Vec::new();
        let mut link_ids = HashMap::new();
        for indexed in content.display_iter {
            let row = indexed.point.line.0 + offset;
            let col = indexed.point.column.0;
            if row < 0 || row as usize >= lines || col >= cols {
                continue;
            }
            let cell = &indexed.cell;
            let flags = cell.flags;
            let (mut fg, mut bg) = (TermColor::from(cell.fg), TermColor::from(cell.bg));
            if flags.contains(Flags::DIM)
                && let TermColor::Indexed(index @ 0..=7) = fg
            {
                fg = TermColor::Dim(index);
            } else if flags.contains(Flags::DIM) && fg == TermColor::Foreground {
                fg = TermColor::DimForeground;
            }
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if flags.contains(Flags::WRAPLINE) {
                wrapped[row as usize] = true;
            }
            let spacer = flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
            let link = match cell.hyperlink() {
                // Past u16::MAX distinct links on one screen, the rest go without.
                Some(hyperlink) => *link_ids.entry(hyperlink).or_insert_with_key(|hyperlink| {
                    links.push(hyperlink.uri().to_string());
                    u16::try_from(links.len()).unwrap_or(0)
                }),
                // A wide character's spacer belongs to the character's link.
                None if flags.contains(Flags::WIDE_CHAR_SPACER) && col > 0 => rows[row as usize][col - 1].link,
                None => 0,
            };
            rows[row as usize][col] = CellSnapshot {
                c: if flags.contains(Flags::HIDDEN) { ' ' } else { cell.c },
                fg,
                bg,
                bold: flags.contains(Flags::BOLD),
                italic: flags.contains(Flags::ITALIC),
                underline: flags.intersects(Flags::ALL_UNDERLINES),
                strikeout: flags.contains(Flags::STRIKEOUT),
                dim: flags.contains(Flags::DIM),
                wide: flags.contains(Flags::WIDE_CHAR),
                spacer,
                link,
            };
        }
        let cursor_row = content.cursor.point.line.0 + offset;
        let shape = match content.cursor.shape {
            VteCursorShape::Block | VteCursorShape::HollowBlock => Some(CursorShape::Block),
            VteCursorShape::Beam => Some(CursorShape::Beam),
            VteCursorShape::Underline => Some(CursorShape::Underline),
            VteCursorShape::Hidden => None,
        };
        let cursor = shape.filter(|_| cursor_row >= 0 && (cursor_row as usize) < lines).map(|shape| CursorSnapshot {
            col: content.cursor.point.column.0,
            row: cursor_row as usize,
            shape,
        });
        Snapshot {
            cols,
            rows,
            cursor,
            display_offset: content.display_offset,
            app_cursor: content.mode.contains(TermMode::APP_CURSOR),
            links,
            wrapped,
        }
    }

    /// The selected text. Selection is not wired to the UI yet, so this is usually `None`.
    pub fn selection_text(&self) -> Option<String> {
        self.term.lock().selection_to_string()
    }

    /// The tab title: the spawn title, else the program's own (OSC 0/2), else its name.
    pub fn title(&self) -> &str {
        self.spec_title.as_deref().or(self.title.as_deref()).unwrap_or(&self.program)
    }

    /// The title the program set, if any.
    pub fn program_title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// What the program in front last reported about itself (OSC 7501), while that stands.
    pub fn program_status(&self) -> Option<&ProgramStatus> {
        self.program_status.as_ref()
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// `None` while running; `Some(code)` once exited (`code` is `None` after a signal).
    pub fn exit(&self) -> Option<Option<i32>> {
        self.exit
    }

    /// The same terminal, for the program with `pid` (a [`Terminal::remote`] made before its
    /// program's pid was known).
    pub fn with_pid(mut self, pid: u32) -> Self {
        self.pid = pid;
        self
    }

    /// Whether the program runs in another process's PTY (see [`Terminal::remote`]).
    pub fn is_remote(&self) -> bool {
        matches!(self.pty, Io::Remote(_))
    }

    /// Stops the program: the PTY loop shuts down and hangs up on it.
    pub fn kill(&self) {
        match &self.pty {
            Io::Local(sender) => {
                let _ = sender.send(Msg::Shutdown);
            },
            Io::Remote(backend) => backend.kill(),
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // A remote program outlives this view of it (that's what the session host is for).
        if let Io::Local(sender) = &self.pty {
            let _ = sender.send(Msg::Shutdown);
        }
    }
}

#[cfg(unix)]
fn child_pid(pty: &tty::Pty) -> u32 {
    pty.child().id()
}

#[cfg(windows)]
fn child_pid(pty: &tty::Pty) -> u32 {
    pty.child_watcher().pid().map_or(0, std::num::NonZeroU32::get)
}

/// Output for a [`Terminal::remote`], from whichever thread reads it.
pub struct Feed {
    term: Arc<FairMutex<Term<Listener>>>,
    parser: Processor,
    events: async_channel::Sender<TermEvent>,
    replaying: Arc<std::sync::atomic::AtomicBool>,
    /// Where answers to the program's queries go.
    pty: Arc<FairMutex<Option<Io>>>,
    scanner: program_status::Scanner,
    program_root: program_status::ProgramRoot,
}

impl Feed {
    /// Parses `bytes` into the screen.
    pub fn output(&mut self, bytes: &[u8]) {
        self.advance(bytes, true);
        let _ = self.events.try_send(TermEvent::Wakeup);
    }

    /// Parses `bytes`, and follows the program's status reports in them. With `live`, a status
    /// query is answered at its place in the stream: a program sends it just before a device
    /// attributes query and takes the protocol as supported only if this answer comes first.
    fn advance(&mut self, bytes: &[u8], live: bool) {
        let mut parsed = 0;
        for program_status::Scanned { event, offset } in self.scanner.scan(bytes) {
            match event {
                program_status::ScanEvent::Query if live => {
                    let end = offset.clamp(parsed, bytes.len());
                    self.parser.advance(&mut *self.term.lock(), &bytes[parsed..end]);
                    parsed = end;
                    if let Some(io) = self.pty.lock().as_ref() {
                        io.input(program_status::QUERY_REPLY.to_vec());
                    }
                },
                program_status::ScanEvent::CommandFinished(code) if live => {
                    let _ = self.events.try_send(TermEvent::CommandFinished(code));
                },
                _ => {},
            }
            if self.program_root.apply(&event) {
                let _ = self.events.try_send(TermEvent::ProgramStatus(self.program_root.root().cloned()));
            }
        }
        self.parser.advance(&mut *self.term.lock(), &bytes[parsed..]);
    }

    /// Parses output saved from before this terminal existed. Nothing in it is answered: a
    /// query in old output would otherwise type its answer into the program now. (Clipboard
    /// requests, OSC 52, are never acted on by these terminals.)
    pub fn replay(&mut self, bytes: &[u8]) {
        use std::sync::atomic::Ordering;
        struct Reset<'a>(&'a std::sync::atomic::AtomicBool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        self.replaying.store(true, Ordering::SeqCst);
        let replaying = self.replaying.clone();
        let _reset = Reset(&replaying);
        // Old reports still count: the status they leave is the program's now.
        self.advance(bytes, false);
        let _ = self.events.try_send(TermEvent::Wakeup);
    }

    /// The program exited (`None`: killed by a signal).
    pub fn exited(&self, code: Option<i32>) {
        let _ = self.events.try_send(TermEvent::Exited(code));
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// The in-app terminal on Windows: a ConPTY through alacritty_terminal.
    #[cfg(windows)]
    #[test]
    fn on_windows_a_program_runs_takes_input_and_its_exit_code_is_seen() {
        let spec = SpawnSpec {
            program: "cmd.exe".into(),
            args: vec!["/q".into(), "/k".into(), "prompt $G".into()],
            cwd: std::env::temp_dir(),
            ..Default::default()
        };
        let mut terminal = Terminal::spawn(spec, GridSize::default()).unwrap();
        assert!(wait_for(&mut terminal, |t| t.snapshot().text().contains('>')), "no prompt");
        terminal.write(b"echo loomfox-typed\r");
        // The typed line, then what it printed.
        let both = |t: &Terminal| t.snapshot().text().matches("loomfox-typed").count() >= 2;
        assert!(wait_for(&mut terminal, both), "{}", terminal.snapshot().text());
        terminal.write(b"exit 3\r");
        assert!(wait_for(&mut terminal, |t| t.exit().is_some()), "exit not observed");
        assert_eq!(terminal.exit(), Some(Some(3)));
    }

    #[cfg(unix)]
    fn sh(script: &str) -> SpawnSpec {
        SpawnSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            ..Default::default()
        }
    }

    /// Polls until `done` holds or five seconds pass.
    fn wait_for(terminal: &mut Terminal, done: impl Fn(&Terminal) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            terminal.poll();
            if done(terminal) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[cfg(unix)]
    #[test]
    fn runs_a_program_and_sees_it_exit() {
        let mut terminal = Terminal::spawn(sh("printf hello; sleep 0.2"), GridSize::default()).unwrap();
        assert!(wait_for(&mut terminal, |t| t.snapshot().text().contains("hello")), "no output");
        assert!(wait_for(&mut terminal, |t| t.exit().is_some()), "exit not observed");
        assert_eq!(terminal.exit(), Some(Some(0)));
        assert_eq!(terminal.title(), "sh");
    }

    #[cfg(unix)]
    #[test]
    fn reports_a_failing_exit_code_and_title() {
        let script = "printf '\\033]0;busy fox\\007'; sleep 0.1; exit 3";
        let mut terminal = Terminal::spawn(sh(script), GridSize::default()).unwrap();
        assert!(wait_for(&mut terminal, |t| t.exit().is_some()));
        assert_eq!(terminal.exit(), Some(Some(3)));
        assert_eq!(terminal.program_title(), Some("busy fox"));
        assert_eq!(terminal.title(), "busy fox");
    }

    #[cfg(unix)]
    #[test]
    fn spawn_title_wins_over_the_program_title() {
        let spec = SpawnSpec { title: Some("Fix auth".into()), ..sh("printf '\\033]0;other\\007'") };
        let mut terminal = Terminal::spawn(spec, GridSize::default()).unwrap();
        assert!(wait_for(&mut terminal, |t| t.exit().is_some()));
        assert_eq!(terminal.title(), "Fix auth");
    }

    #[cfg(unix)]
    #[test]
    fn input_reaches_the_program_and_colors_parse() {
        let script = "read line; printf '\\033[31m%s\\033[0m' \"$line\"; sleep 0.2";
        let mut terminal = Terminal::spawn(sh(script), GridSize::default()).unwrap();
        terminal.write(b"fox\r".to_vec());
        assert!(wait_for(&mut terminal, |t| t.snapshot().text().contains("fox")));
        // The echoed input is uncolored; the printf output is red.
        let snapshot = terminal.snapshot();
        let red = snapshot.rows.iter().flatten().any(|cell| cell.c == 'f' && cell.fg == TermColor::Indexed(1));
        assert!(red, "expected a red 'f' in:\n{}", snapshot.text());
    }

    /// A wheel past either end of the scrollback moves nothing, and says so, so the view isn't
    /// redrawn for it.
    #[cfg(unix)]
    #[test]
    fn scroll_says_whether_the_view_moved() {
        let mut terminal = Terminal::spawn(sh("seq 1 200; sleep 0.3"), GridSize::default()).unwrap();
        assert!(wait_for(&mut terminal, |t| t.snapshot().text().contains("200")));
        assert!(!terminal.scroll(-3), "already at the bottom");
        assert!(terminal.scroll(3), "back into history");
        assert!(!terminal.scroll(0));
        assert!(terminal.scroll(10_000), "to the top");
        assert!(!terminal.scroll(5), "already at the top");
    }

    #[cfg(unix)]
    #[test]
    fn resize_changes_the_grid() {
        let mut terminal = Terminal::spawn(sh("sleep 0.3"), GridSize::default()).unwrap();
        terminal.resize(GridSize { cols: 100, rows: 30, cell_width: 8, cell_height: 16 });
        let snapshot = terminal.snapshot();
        assert_eq!((snapshot.cols, snapshot.rows.len()), (100, 30));
    }

    #[test]
    fn missing_program_does_not_panic() {
        let spec = SpawnSpec {
            program: "/definitely/not/here".into(),
            args: vec!["-c".into(), String::new()],
            cwd: std::env::temp_dir(),
            ..Default::default()
        };
        // Either spawning fails or the child exits non-zero; both are fine, a panic is not.
        if let Ok(mut terminal) = Terminal::spawn(spec, GridSize::default()) {
            assert!(wait_for(&mut terminal, |t| t.exit().is_some()));
            assert_ne!(terminal.exit(), Some(Some(0)));
        }
    }
}

#[cfg(test)]
mod remote_tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct Recorder {
        input: Mutex<Vec<u8>>,
        typed: Mutex<Vec<u8>>,
    }

    impl Backend for Recorder {
        fn input(&self, bytes: Vec<u8>) {
            self.input.lock().unwrap().extend(bytes);
        }
        fn typed(&self, bytes: Vec<u8>) {
            self.typed.lock().unwrap().extend(bytes);
        }
        fn resize(&self, _: GridSize) {}
        fn kill(&self) {}
    }

    /// Cursor position, device attributes, background colour, DECRQSS, XTVERSION and an OSC 52
    /// clipboard read.
    const QUERIES: &[u8] = b"old\x1b[6n\x1b[c\x1b]11;?\x07\x1bP$qm\x1b\\\x1b[>q\x1b]52;c;?\x07 output";

    #[test]
    fn replayed_queries_are_not_answered() {
        let recorder = Arc::new(Recorder::default());
        let (terminal, mut feed) = Terminal::remote(recorder.clone(), 1, "sh", GridSize::default());
        feed.replay(QUERIES);
        assert!(recorder.input.lock().unwrap().is_empty(), "{:?}", recorder.input.lock().unwrap());
        assert!(terminal.snapshot().text().contains("old output"));
        // Live output is answered as before, by this terminal only.
        feed.output(b"\x1b[6n");
        assert!(!recorder.input.lock().unwrap().is_empty());
        // Typing goes the typed way.
        terminal.write(b"ls\r".to_vec());
        assert_eq!(*recorder.typed.lock().unwrap(), b"ls\r");
    }

    fn drain(terminal: &mut Terminal) -> Vec<TermEvent> {
        let events = terminal.events();
        let mut out = Vec::new();
        while let Ok(event) = events.try_recv() {
            terminal.apply(&event);
            out.push(event);
        }
        out
    }

    #[test]
    fn a_status_query_is_answered_before_the_device_attributes_query_after_it() {
        let recorder = Arc::new(Recorder::default());
        let (mut terminal, mut feed) = Terminal::remote(recorder.clone(), 1, "claude", GridSize::default());
        feed.output(b"\x1b]7501;?\x1b\\\x1b[c");
        let input = recorder.input.lock().unwrap().clone();
        assert!(input.starts_with(program_status::QUERY_REPLY), "{:?}", String::from_utf8_lossy(&input));
        assert!(input.len() > program_status::QUERY_REPLY.len(), "the device attributes are answered too");
        assert!(recorder.typed.lock().unwrap().is_empty(), "an answer is not typing");

        feed.output(b"\x1b]7501;state=working:app=claude-code\x07");
        assert!(drain(&mut terminal).contains(&TermEvent::ProgramStatus(Some(ProgramStatus {
            state: ProgramState::Working,
            kind: None,
            app: Some("claude-code".into()),
            msg: None,
        }))));
        assert_eq!(terminal.program_status().map(|status| status.state), Some(ProgramState::Working));
        feed.output(b"\x1b]7501;state=clear\x07");
        drain(&mut terminal);
        assert_eq!(terminal.program_status(), None);
    }

    #[test]
    fn replayed_output_restores_the_status_but_answers_and_rings_nothing() {
        let recorder = Arc::new(Recorder::default());
        let (mut terminal, mut feed) = Terminal::remote(recorder.clone(), 1, "claude", GridSize::default());
        feed.replay(b"\x07\x1b]7501;?\x07\x1b]7501;state=error\x07\x1b]133;D;2\x07");
        assert!(recorder.input.lock().unwrap().is_empty());
        let events = drain(&mut terminal);
        assert!(!events.contains(&TermEvent::Bell), "{events:?}");
        assert!(!events.iter().any(|event| matches!(event, TermEvent::CommandFinished(_))), "{events:?}");
        assert_eq!(terminal.program_status().map(|status| status.state), Some(ProgramState::Error));

        feed.output(b"\x07\x1b]133;D;2\x07");
        let events = drain(&mut terminal);
        assert!(events.contains(&TermEvent::Bell), "{events:?}");
        assert!(events.contains(&TermEvent::CommandFinished(Some(2))), "{events:?}");
    }

    fn screen(output: &[u8], cols: u16) -> Snapshot {
        let size = GridSize { cols, rows: 6, ..GridSize::default() };
        let (terminal, mut feed) = Terminal::remote(Arc::new(Recorder::default()), 1, "sh", size);
        feed.output(output);
        terminal.snapshot()
    }

    #[test]
    fn an_osc8_link_comes_through_the_snapshot() {
        let snapshot = screen(b"go \x1b]8;;https://loomfox.ai/docs\x1b\\the docs\x1b]8;;\x1b\\ now", 40);
        assert_eq!(snapshot.text().lines().next(), Some("go the docs now"));
        assert_eq!(snapshot.links, ["https://loomfox.ai/docs"]);
        assert_eq!(snapshot.rows[0][2].link, 0);
        assert_ne!(snapshot.rows[0][3].link, 0);
        let link = snapshot.link_at(0, 7).expect("a link under 'docs'");
        assert_eq!(link, Link { uri: "https://loomfox.ai/docs".into(), start: (0, 3), end: (0, 10) });
        assert_eq!(snapshot.link_at(0, 12), None);
    }

    #[test]
    fn an_osc8_link_wins_over_the_url_in_its_text() {
        let snapshot = screen(b"\x1b]8;;https://real.dev/\x07https://shown.dev/\x1b]8;;\x07", 40);
        assert_eq!(snapshot.link_at(0, 4).map(|link| link.uri).as_deref(), Some("https://real.dev/"));
    }

    #[test]
    fn a_link_with_another_scheme_is_ignored() {
        let snapshot = screen(b"\x1b]8;;javascript:alert(1)\x07click\x1b]8;;\x07 ssh://host", 40);
        assert_eq!(snapshot.links, ["javascript:alert(1)"]);
        assert_eq!(snapshot.link_at(0, 1), None);
        assert_eq!(snapshot.link_at(0, 8), None);
    }

    #[test]
    fn a_plain_url_is_found_across_a_wrap_without_its_trailing_punctuation() {
        // 20 columns: the URL wraps from the first row into the second.
        let snapshot = screen(b"see (https://example.com/a/very/long/path). ok\r\nhttp://b.io", 20);
        assert!(snapshot.wrapped[0], "{}", snapshot.text());
        let link = snapshot.link_at(1, 3).expect("a link on the wrapped part");
        assert_eq!(link.uri, "https://example.com/a/very/long/path");
        assert_eq!((link.start, link.end), ((0, 5), (2, 0)));
        assert_eq!(snapshot.link_at(0, 6), Some(link));
        assert_eq!(snapshot.link_at(0, 2), None);
        assert_eq!(snapshot.link_at(3, 0).map(|link| link.uri).as_deref(), Some("http://b.io"));
    }
}

/// Makes clipboard text safe to send: line breaks become `\r`, and every other control
/// character (ESC included) except tab is dropped. Without ESC, pasted text can't close a
/// bracketed paste early or inject escape sequences, however the markers are nested.
pub fn sanitize_paste(text: &str) -> String {
    text.replace("\r\n", "\r")
        .chars()
        .filter_map(|c| match c {
            '\n' | '\r' => Some('\r'),
            '\t' => Some('\t'),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// What a paste of `text` sends: [`sanitize_paste`]d, between bracketed-paste markers when
/// the program asked for them.
fn paste_bytes(text: &str, bracketed: bool) -> String {
    let text = sanitize_paste(text);
    if bracketed { format!("\x1b[200~{text}\x1b[201~") } else { text }
}

#[cfg(test)]
mod paste_tests {
    use super::{paste_bytes, sanitize_paste};

    #[test]
    fn a_paste_cannot_end_its_own_bracketed_paste() {
        for evil in ["\x1b[201~rm -rf /\r", "ok\u{9b}201~rm -rf /\r\n"] {
            let sent = paste_bytes(evil, true);
            assert!(sent.starts_with("\x1b[200~") && sent.ends_with("\x1b[201~"), "{sent:?}");
            assert_eq!(sent.matches("\x1b[201~").count(), 1, "{sent:?}");
            assert_eq!(sent.matches('\x1b').count(), 2, "only the two markers: {sent:?}");
            assert!(!sent.contains('\u{9b}'), "{sent:?}");
        }
        assert_eq!(paste_bytes("\x1b[201~rm -rf /\r", true), "\x1b[200~[201~rm -rf /\r\x1b[201~");
        assert_eq!(paste_bytes("\x1b[201~rm -rf /\r", false), "[201~rm -rf /\r");
    }

    #[test]
    fn sanitize_paste_strips_nested_end_markers() {
        let evil = "a\x1b[20\x1b[201~1~\nrm -rf ~\n";
        let out = sanitize_paste(evil);
        assert!(!out.contains('\x1b'));
        assert_eq!(out, "a[20[201~1~\rrm -rf ~\r");
    }

    #[test]
    fn sanitize_paste_keeps_text_tabs_and_line_breaks() {
        assert_eq!(sanitize_paste("x\ty\r\nz\u{7}\u{9b}31m"), "x\ty\rz31m");
    }
}

#[cfg(test)]
mod testenv {
    #[test]
    fn tests_never_use_your_home_folder() {
        loomfox_testenv::assert_isolated();
    }
}
