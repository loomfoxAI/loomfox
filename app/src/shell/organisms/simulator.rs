//! Mobile tabs: an iOS Simulator device, mirrored by polling `simctl io <udid> screenshot` and
//! driven through `idb` (`loomfox_core::simulator`). With no device picked the tab lists the
//! simulators (and Android emulators, listed only). On a device: a toolbar (device, Home,
//! Rotate, Dark, Screenshot, Record video, Run, Open link), the stage where a click is a tap, a
//! drag a swipe and typing goes to the app, the side panel's key hints, and the app's log.
//! Without idb the tab only mirrors the screen and says how to install it.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable,
    ImageSource, KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent, ObjectFit, Pixels, RenderImage,
    SharedString, Task, UTF16Selection, Window, canvas, div, img, prelude::*, px,
};
use loomfox_core::approval::Scope;
use loomfox_core::simulator::{
    self as sim, AppInfo, Backend, Control, Device, Input, IosProject, Level, LogLine, Orientation, Rect, Running, Screen,
};

use crate::shell::molecules::foxes::{fox_avatar, fox_badge};
use crate::shell::organisms::browser::Driver;

use crate::tokens::brand;
use crate::tokens::icons::{
    CAMERA, CHECK, CHEVRON_DOWN, CIRCLE_X, HOUSE, KEYBOARD, LINK, LOADER_CIRCLE, MOON, MOUSE_POINTER_CLICK, PAUSE, PLAY,
    ROTATE_CW, SMARTPHONE, SUN, TERMINAL, VIDEO, icon,
};
use crate::tokens::theme::ActiveTheme;
use crate::ui::input::{InputEvent, TextInput};

/// Time between screen captures. Each capture also waits for the previous one to finish.
const FRAME_INTERVAL: Duration = Duration::from_millis(250);
/// How often the steps' times ("now", "2m") are checked; they read in whole minutes.
const STEP_TICK: Duration = Duration::from_secs(15);

/// Takes away a passing status (one that ends in "…"), as a frame does: whether there was one.
fn clear_passing(status: &mut Option<String>) -> bool {
    let passing = status.as_deref().is_some_and(|status| status.ends_with('…'));
    if passing {
        *status = None;
    }
    passing
}

/// Whether `shot` is the same picture as the last one taken; remembers it if not. A failed
/// shot never counts as the same.
fn same_shot(last: &mut Option<Vec<u8>>, shot: &Result<Vec<u8>, String>) -> bool {
    let Ok(png) = shot else {
        *last = None;
        return false;
    };
    if last.as_ref() == Some(png) {
        return true;
    }
    *last = Some(png.clone());
    false
}
/// The log lines the strip shows.
const LOG_ROWS: usize = 4;
/// The log lines kept.
const LOG_KEEP: usize = 500;
/// A press that moves less than this (stage pixels) is a tap.
const TAP_SLOP: f32 = 6.0;
/// The page that explains making an Android virtual device.
const ANDROID_HELP: &str = "https://developer.android.com/studio/run/managing-avds";

/// The real simulator, made once: finding idb means asking the login shell for its PATH.
fn shared_backend() -> Arc<dyn Backend> {
    static BACKEND: OnceLock<Arc<dyn Backend>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            let path = loomfox_agents::catalog::login_path().or_else(|| std::env::var("PATH").ok()).unwrap_or_default();
            Arc::new(sim::Xcrun::new(&path))
        })
        .clone()
}

/// Where the tab is: the folder its row runs in (to find an app to build) and where its
/// screenshots and videos go, with how to say that ("the task", "booking/screenshots").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub dir: Option<PathBuf>,
    pub saves: Option<PathBuf>,
    pub saves_words: String,
    /// The row is a task's: screenshots go to the task.
    pub task: bool,
}

impl Place {
    /// Where a tab in `row` is: its folder `dir` (None when missing), and the task's files for
    /// a task row of the project at `project`, else `dir/screenshots`.
    pub fn for_row(row: &crate::data::WorktreeRow, project: Option<&std::path::Path>, dir: Option<PathBuf>) -> Self {
        let task = row.task.as_ref().zip(project).and_then(|(task, project)| {
            let project = loomfox_core::Project::open(project.to_path_buf());
            loomfox_core::task::get(&project, &[], &task.key).ok().map(|task| loomfox_core::task::files_dir(&project, &task))
        });
        match (task, dir) {
            (Some(files), dir) => Self { dir, saves: Some(files), saves_words: "the task".into(), task: true },
            (None, Some(dir)) => {
                let saves = dir.join("screenshots");
                let folder = dir.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
                let saves_words = format!("{folder}/screenshots");
                Self { dir: Some(dir), saves: Some(saves), saves_words, task: false }
            },
            (None, None) => Self::default(),
        }
    }
}

/// Your answer on a bot's simulator approval, from the card in its Mobile tab: Allow for this
/// task, Allow once (a scope), or Don't allow (None).
pub struct SimAnswer(pub u32, pub Option<Scope>);

impl gpui::EventEmitter<SimAnswer> for SimulatorView {}

/// A bot's simulator approval waiting on you, as the tab's card shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Asking {
    pub n: u32,
    /// "Fern wants to use the iPhone 16 Pro simulator"
    pub heading: String,
    /// "For “Build the booking form” in fern/booking-form"
    pub place: Option<String>,
    pub will: Vec<String>,
    /// An action that asks every time: no "Allow for this task", no "Still asks you first".
    pub reask: bool,
    pub why: String,
}

/// A step a bot took, for its list in the side panel.
#[derive(Clone, Debug, PartialEq)]
pub struct BotStep {
    pub text: String,
    pub detail: Option<String>,
    pub at: u64,
    pub state: StepState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Running,
    Done,
    Failed,
}

/// What the device list shows.
#[derive(Default)]
struct Picker {
    devices: Option<Vec<Device>>,
    xcode: Option<String>,
    avds: Vec<String>,
    error: Option<String>,
}

/// A press on the stage, until it is let go.
#[derive(Clone, Copy)]
struct Press {
    at: (f32, f32),
    since: Instant,
}

/// What a press on the stage was, from where it went down to where it came up (stage pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gesture {
    Tap((f32, f32)),
    Swipe { from: (f32, f32), to: (f32, f32), secs: f32 },
}

/// A short press that hardly moved is a tap where it was let go; anything else a swipe that
/// lasts as long as the drag did.
pub fn gesture(down: (f32, f32), up: (f32, f32), held: Duration) -> Gesture {
    let moved = ((up.0 - down.0).powi(2) + (up.1 - down.1).powi(2)).sqrt();
    if moved < TAP_SLOP {
        Gesture::Tap(up)
    } else {
        Gesture::Swipe { from: down, to: up, secs: held.as_secs_f32().clamp(0.1, 2.0) }
    }
}

pub struct SimulatorView {
    backend: Option<Arc<dyn Backend>>,
    place: Place,
    picker: Picker,
    device: Option<Device>,
    /// The device switcher under the toolbar's device button is open.
    switching: bool,
    /// The tab booted the device, so it shuts it down when closed.
    booted_here: bool,
    frame: Option<Arc<RenderImage>>,
    /// Frames replaced since the last paint, to free from the GPU.
    stale: Vec<Arc<RenderImage>>,
    status: Option<String>,
    /// idb is installed: the stage takes taps and typing.
    idb: bool,
    screen: Option<Screen>,
    /// Which way the user turned the device.
    turned: Orientation,
    dark: Option<bool>,
    /// The screen picture's bounds on the window, from its last paint.
    shown: Rc<Cell<Option<Bounds<Pixels>>>>,
    press: Option<Press>,
    /// Text the input method is composing (a Korean syllable before it is done).
    composing: String,
    inputs: Option<async_channel::Sender<Input>>,
    recording: Option<(Box<dyn Running>, PathBuf)>,
    project: Option<IosProject>,
    app: Option<AppInfo>,
    building: bool,
    log: Vec<LogLine>,
    /// The app's log is streaming (else the strip says "Nothing running").
    app_running: bool,
    log_stream: Option<Box<dyn Running>>,
    link: Entity<TextInput>,
    linking: bool,
    /// Which bot holds which device (by udid), for "Fern is using it".
    holders: HashMap<String, String>,
    /// The bot this tab belongs to, when `loomfox simulator` drives it.
    driver: Option<Driver>,
    portrait: Option<PathBuf>,
    control: Control,
    asking: Option<Asking>,
    steps: Vec<BotStep>,
    /// The bot's last touch, in device points, and what it touched.
    touch: Option<((f32, f32), String)>,
    /// How long ago each shown step was, as last drawn ("now", "2m").
    times_drawn: Vec<String>,
    /// Draws the steps again when their times move on.
    _tick: Option<Task<()>>,
    /// Hands the input back to you when the bot has been quiet a while.
    _release: Option<Task<()>>,
    focus: FocusHandle,
    stage: FocusHandle,
    _poll: Option<Task<()>>,
    _inputs: Option<Task<()>>,
    _logs: Option<Task<()>>,
}

impl SimulatorView {
    pub fn new(place: Place, window: &mut Window, cx: &mut Context<Self>) -> Self {
        #[cfg(feature = "screenshot")]
        if let Some(fake) = std::env::var("LOOMFOX_SCREENSHOT_SIM_FAKE").ok().filter(|fake| !fake.is_empty()) {
            return Self::with_backend(place, Some(screenshot_fake(&fake)), window, cx);
        }
        Self::with_backend(place, None, window, cx)
    }

    /// A tab on `backend` (the real simulator when None).
    pub fn with_backend(place: Place, backend: Option<Arc<dyn Backend>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dir = place.dir.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let backend = backend.unwrap_or_else(shared_backend);
                    let devices = backend.devices();
                    let xcode = backend.xcode();
                    let avds = backend.avds();
                    let project = dir.as_deref().and_then(sim::find_ios_project);
                    (backend, devices, xcode, avds, project)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (backend, devices, xcode, avds, project) = loaded;
                this.idb = backend.has_idb();
                this.backend = Some(backend);
                match devices {
                    Ok(devices) => this.picker.devices = Some(devices),
                    Err(error) => {
                        this.picker.devices = Some(Vec::new());
                        this.picker.error = Some(format!("xcrun simctl failed: {error}"));
                    },
                }
                this.picker.xcode = xcode;
                this.picker.avds = avds;
                this.project = project;
                cx.notify();
            });
        })
        .detach();
        let link = cx.new(|cx| TextInput::new(cx).placeholder("A link to open in the app, like kitsune://book"));
        cx.subscribe_in(&link, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::Submit(url) = event {
                this.open_link(url.to_string(), window, cx);
            }
        })
        .detach();
        Self {
            backend: None,
            place,
            picker: Picker::default(),
            device: None,
            switching: false,
            booted_here: false,
            frame: None,
            stale: Vec::new(),
            status: None,
            idb: false,
            screen: None,
            turned: Orientation::Portrait,
            dark: None,
            shown: Rc::new(Cell::new(None)),
            press: None,
            composing: String::new(),
            inputs: None,
            recording: None,
            project: None,
            app: None,
            building: false,
            log: Vec::new(),
            app_running: false,
            log_stream: None,
            link,
            linking: false,
            holders: HashMap::new(),
            driver: None,
            portrait: None,
            control: Control::You,
            asking: None,
            steps: Vec::new(),
            touch: None,
            times_drawn: Vec::new(),
            _tick: None,
            _release: None,
            focus: cx.focus_handle(),
            stage: cx.focus_handle(),
            _poll: None,
            _inputs: None,
            _logs: None,
        }
    }

    pub fn title(&self) -> String {
        self.device.as_ref().map(|device| device.name.clone()).unwrap_or_else(|| "Mobile".into())
    }

    /// A tab that `driver` (a bot, through `loomfox simulator`) drives.
    pub fn for_bot(driver: Driver, portrait: Option<PathBuf>, place: Place, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self::new(place, window, cx);
        view.driver = Some(driver);
        view.portrait = portrait;
        view
    }

    pub fn driver(&self) -> Option<Driver> {
        self.driver.clone()
    }

    pub fn set_task(&mut self, task: Option<String>) {
        if let Some(driver) = self.driver.as_mut() {
            driver.task = task;
        }
    }

    /// The simulator, once the tab has found it.
    pub fn backend(&self) -> Option<Arc<dyn Backend>> {
        self.backend.clone()
    }

    pub fn devices(&self) -> Option<Vec<Device>> {
        self.picker.devices.clone()
    }

    pub fn device(&self) -> Option<&Device> {
        self.device.as_ref()
    }

    /// A picture of the device is showing.
    pub fn live(&self) -> bool {
        self.frame.is_some()
    }

    /// The Xcode project in the tab's folder, if it has one.
    pub fn project(&self) -> Option<&IosProject> {
        self.project.as_ref()
    }

    pub fn app(&self) -> Option<&AppInfo> {
        self.app.as_ref()
    }

    pub fn control(&self) -> &Control {
        &self.control
    }

    /// Which bot uses which device (udid → bot name), for the device list.
    pub fn set_holders(&mut self, holders: HashMap<String, String>, cx: &mut Context<Self>) {
        if self.holders != holders {
            self.holders = holders;
            cx.notify();
        }
    }

    pub fn set_asking(&mut self, asking: Option<Asking>, cx: &mut Context<Self>) {
        if self.asking != asking {
            self.asking = asking;
            cx.notify();
        }
    }

    /// Shows `device` in the toolbar, off, while the bot waits for your answer.
    pub fn show_waiting(&mut self, device: Device, cx: &mut Context<Self>) {
        if self.device.is_none() {
            self.device = Some(device);
            cx.notify();
        }
    }

    /// The bot's next step starts: it drives, unless you took over.
    pub fn bot_step(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(name) = self.driver.as_ref().filter(|driver| driver.fox.is_some()).map(|driver| driver.name.clone()) else {
            return Ok(());
        };
        self.control.bot_step(&name)?;
        self.press = None;
        self._release = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BOT_QUIET).await;
            let _ = this.update(cx, |this, cx| {
                if matches!(this.control, Control::Bot(_)) {
                    this.control = Control::You;
                    this.touch = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
        Ok(())
    }

    /// Adds a step to the bot's list, running; returns its place.
    pub fn push_step(&mut self, text: String, detail: Option<String>, cx: &mut Context<Self>) -> usize {
        self.steps.push(BotStep { text, detail, at: loomfox_core::time::now_secs(), state: StepState::Running });
        if self._tick.is_none() {
            self._tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(STEP_TICK).await;
                    if this.update(cx, |this, cx| this.tick(loomfox_core::time::now_secs(), cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        cx.notify();
        self.steps.len() - 1
    }

    pub fn rename_step(&mut self, ix: usize, text: String, cx: &mut Context<Self>) {
        if let Some(step) = self.steps.get_mut(ix) {
            step.text = text;
            cx.notify();
        }
    }

    /// The step is done (with its detail, when it has a new one) or failed with why.
    pub fn finish_step(&mut self, ix: usize, outcome: Result<Option<String>, String>, cx: &mut Context<Self>) {
        if let Some(step) = self.steps.get_mut(ix) {
            match outcome {
                Ok(detail) => {
                    step.state = StepState::Done;
                    if detail.is_some() {
                        step.detail = detail;
                    }
                },
                Err(error) => {
                    step.state = StepState::Failed;
                    step.detail = Some(error);
                },
            }
        }
        cx.notify();
    }

    /// Marks the bot's last touch, for the tag on the screen.
    pub fn bot_touch(&mut self, point: (f32, f32), label: String, cx: &mut Context<Self>) {
        self.touch = Some((point, label));
        cx.notify();
    }

    /// The app the bot built and installed: Run and its log follow it.
    pub fn set_app(&mut self, info: AppInfo, cx: &mut Context<Self>) {
        self.app = Some(info);
        cx.notify();
    }

    /// A line of the tab's own in the log strip ("Simulator is off").
    pub fn log_note(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.log.last().is_none_or(|line| line.text != text) {
            self.log.push(LogLine { time: sim::clock(loomfox_core::time::now_secs()), text: text.into(), level: Level::Info });
            cx.notify();
        }
    }

    /// The last log lines, for the bot's answer.
    pub fn log_tail(&self, lines: usize) -> Vec<LogLine> {
        self.log.iter().rev().take(lines).rev().cloned().collect()
    }


    #[cfg(feature = "screenshot")]
    pub fn take_over_now(&mut self, cx: &mut Context<Self>) {
        self.control.take_over();
        cx.notify();
    }

    fn take_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.control.take_over();
        window.focus(&self.stage, cx);
        cx.notify();
    }

    fn give_back(&mut self, cx: &mut Context<Self>) {
        self.control.give_back();
        self.press = None;
        cx.notify();
    }

    fn note(&mut self, text: impl Into<String>) {
        self.log.push(LogLine { time: sim::clock(loomfox_core::time::now_secs()), text: text.into(), level: Level::Info });
        let extra = self.log.len().saturating_sub(LOG_KEEP);
        self.log.drain(..extra);
    }

    /// Shows a new screen picture (or why there is none). A cached tab is drawn only when it
    /// notifies, so each new frame does.
    pub(crate) fn land_shot(&mut self, shot: Result<Vec<u8>, String>, cx: &mut Context<Self>) {
        match (shot.as_ref().ok().and_then(|png| decode(png)), shot) {
            (Some(frame), _) => {
                if let Some(old) = self.frame.replace(frame) {
                    self.stale.push(old);
                }
                clear_passing(&mut self.status);
            },
            (None, Err(error)) => self.status = Some(format!("No screen yet: {error}")),
            (None, Ok(_)) => self.status = Some("Couldn't read the screen image.".into()),
        }
        cx.notify();
    }

    /// How long ago each step shown was, at `now`.
    fn step_times(&self, now: u64) -> Vec<String> {
        self.steps.iter().rev().take(STEP_ROWS).rev().map(|step| ago(now, step.at)).collect()
    }

    /// Draws the steps again if their times read differently at `now` than when last drawn:
    /// nothing else notifies as time passes.
    pub(crate) fn tick(&mut self, now: u64, cx: &mut Context<Self>) {
        if self.step_times(now) != self.times_drawn {
            cx.notify();
        }
    }

    /// Boots `device` if needed, then shows its screen.
    pub fn choose(&mut self, device: Device, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else { return };
        self.leave_device();
        let udid = device.udid.clone();
        let needs_boot = !device.booted;
        self.status = Some(if needs_boot { format!("Starting {}…", device.name) } else { "Connecting…".into() });
        self.note(if needs_boot { format!("Starting {}", device.name) } else { format!("{} is on", device.name) });
        self.device = Some(device);
        self.booted_here = needs_boot;
        self.switching = false;
        self.turned = Orientation::Portrait;
        self.start_inputs(backend.clone(), udid.clone(), cx);
        cx.notify();
        self._poll = Some(cx.spawn(async move |this, cx| {
            if needs_boot {
                let (boot, id) = (backend.clone(), udid.clone());
                if let Err(error) = cx.background_executor().spawn(async move { boot.boot(&id) }).await {
                    let _ = this.update(cx, |this, cx| {
                        this.status = Some(format!("Couldn't start it: {error}"));
                        this.booted_here = false;
                        cx.notify();
                    });
                    return;
                }
            }
            let (ask, id) = (backend.clone(), udid.clone());
            let (screen, dark) = cx.background_executor().spawn(async move { (ask.screen(&id), ask.dark(&id)) }).await;
            let _ = this.update(cx, |this, cx| {
                this.screen = screen;
                this.dark = dark;
                cx.notify();
            });
            let mut last = None;
            loop {
                let (shoot, id) = (backend.clone(), udid.clone());
                let shot = cx.background_executor().spawn(async move { shoot.screenshot(&id) }).await;
                // A still screen: the same picture again, nothing to decode or redraw, unless a
                // passing status ("Starting…") is up, which a frame takes away.
                if same_shot(&mut last, &shot) {
                    let alive = this.update(cx, |this, cx| {
                        if this.frame.is_some() && clear_passing(&mut this.status) {
                            cx.notify();
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                    cx.background_executor().timer(FRAME_INTERVAL).await;
                    continue;
                }
                let alive = this.update(cx, |this, cx| this.land_shot(shot, cx));
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(FRAME_INTERVAL).await;
            }
        }));
    }

    #[cfg(feature = "screenshot")]
    pub fn choose_named(&mut self, needle: &str, cx: &mut Context<Self>) -> Option<String> {
        let device = self.picker.devices.as_ref()?.iter().find(|device| device.name.contains(needle))?.clone();
        let name = device.name.clone();
        self.choose(device, cx);
        Some(name)
    }

    /// Sends input to the device one at a time, in order; typed letters that queue up go as
    /// one `idb ui text`.
    fn start_inputs(&mut self, backend: Arc<dyn Backend>, udid: String, cx: &mut Context<Self>) {
        let (send, inputs) = async_channel::unbounded::<Input>();
        self.inputs = Some(send);
        self._inputs = Some(cx.spawn(async move |this, cx| {
            while let Ok(first) = inputs.recv().await {
                let mut batch = vec![first];
                while let Ok(next) = inputs.try_recv() {
                    batch.push(next);
                }
                for input in merge_text(batch) {
                    let (send, id) = (backend.clone(), udid.clone());
                    let done = cx.background_executor().spawn(async move { send.input(&id, &input) }).await;
                    if let Err(error) = done {
                        let alive = this.update(cx, |this, cx| {
                            this.status = Some(error);
                            cx.notify();
                        });
                        if alive.is_err() {
                            return;
                        }
                    }
                }
            }
        }));
    }

    fn send(&mut self, input: Input, cx: &mut Context<Self>) {
        if let Control::Bot(bot) = &self.control {
            self.status = Some(format!("Your input is paused while {bot} drives. Take over to use it."));
            cx.notify();
            return;
        }
        if !self.idb {
            self.status = Some(sim::IDB_MISSING.into());
            cx.notify();
            return;
        }
        if let Some(inputs) = &self.inputs {
            let _ = inputs.try_send(input);
        }
    }

    /// Runs `job` on the device in the background; its error goes on the status line, and
    /// `done` runs with its result on success.
    fn on_device<T: Send + 'static>(
        &mut self,
        job: impl FnOnce(&dyn Backend, &str) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (Some(backend), Some(device)) = (self.backend.clone(), self.device.clone()) else { return };
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { job(backend.as_ref(), &device.udid) }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(value) => done(this, value, cx),
                    Err(error) => this.status = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn home(&mut self, cx: &mut Context<Self>) {
        self.send(Input::Button(sim::Button::Home), cx);
    }

    fn rotate(&mut self, cx: &mut Context<Self>) {
        self.on_device(|backend, udid| backend.rotate(udid), |this, (), _| this.turned = this.turned.turned_right(), cx);
    }

    fn toggle_dark(&mut self, cx: &mut Context<Self>) {
        let dark = !self.dark.unwrap_or(false);
        self.on_device(move |backend, udid| backend.set_dark(udid, dark), move |this, (), _| this.dark = Some(dark), cx);
    }

    /// The folder this tab builds from: a bot's task row, worked out by the app.
    pub fn worktree(&self) -> Option<&std::path::Path> {
        self.place.dir.as_deref()
    }

    /// Where this tab's screenshots go: the task's files, else the row's `screenshots/`.
    pub fn saves(&self) -> Option<&std::path::Path> {
        self.place.saves.as_deref()
    }

    /// Where a screenshot or video goes: the task's files, else the row's `screenshots/`.
    fn save_path(&self, ext: &str) -> Option<PathBuf> {
        let device = self.device.as_ref()?;
        let stamp = sim::clock(loomfox_core::time::now_secs()).replace(':', ".");
        Some(self.place.saves.as_ref()?.join(format!("{} {stamp}.{ext}", device.name)))
    }

    fn save_screenshot(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.save_path("png") else {
            self.status = Some("This tab has no folder to save into.".into());
            cx.notify();
            return;
        };
        let words = self.place.saves_words.clone();
        let file = path.clone();
        self.on_device(
            move |backend, udid| {
                let png = backend.screenshot(udid)?;
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
                }
                std::fs::write(&file, png).map_err(|error| error.to_string())
            },
            move |this, (), _| {
                let name = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
                this.status = Some(format!("Screenshot saved to {words}: {name}"));
                this.note(format!("Screenshot saved to {words}"));
            },
            cx,
        );
    }

    fn toggle_recording(&mut self, cx: &mut Context<Self>) {
        if let Some((mut running, path)) = self.recording.take() {
            let words = self.place.saves_words.clone();
            self.status = Some("Finishing the video…".into());
            cx.notify();
            cx.spawn(async move |this, cx| {
                // simctl finishes the file after the interrupt; that can take a few seconds.
                cx.background_executor().spawn(async move { running.stop() }).await;
                let _ = this.update(cx, |this, cx| {
                    let name = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
                    this.status = Some(format!("Video saved to {words}: {name}"));
                    this.note(format!("Video saved to {words}"));
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let Some(path) = self.save_path("mov") else {
            self.status = Some("This tab has no folder to save into.".into());
            cx.notify();
            return;
        };
        let file = path.clone();
        self.on_device(
            move |backend, udid| {
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
                }
                backend.record(udid, &file)
            },
            move |this, running, _| {
                this.recording = Some((running, path));
                this.status = Some("Recording. Press Record video again to stop.".into());
            },
            cx,
        );
    }

    fn open_link(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let url = url.trim().to_string();
        if url.is_empty() {
            return;
        }
        self.linking = false;
        window.focus(&self.stage, cx);
        let shown = url.clone();
        self.on_device(move |backend, udid| backend.open_url(udid, &url), move |this, (), _| this.note(format!("Opened {shown}")), cx);
    }

    /// Builds the worktree's app for the device, installs it, launches it and streams its log.
    fn run_app(&mut self, cx: &mut Context<Self>) {
        let (Some(project), Some(dir)) = (self.project.clone(), self.place.dir.clone()) else { return };
        if self.building {
            return;
        }
        self.building = true;
        self.status = Some("Building…".into());
        self.note(format!("Building {}", project_name(&project)));
        cx.notify();
        let derived = derived_dir(&dir);
        let (Some(backend), Some(device)) = (self.backend.clone(), self.device.clone()) else { return };
        cx.spawn(async move |this, cx| {
            let built = cx
                .background_executor()
                .spawn(async move {
                    let udid = device.udid.as_str();
                    let app = backend.build(&project, udid, &derived)?;
                    let info = backend.app_info(&app)?;
                    backend.install(udid, &app)?;
                    backend.launch(udid, &info.bundle_id)?;
                    Ok::<_, String>(info)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.building = false;
                match built {
                    Ok(info) => {
                        this.status = None;
                        this.note(format!("Built, installed and launched {} {}", info.name, info.version));
                        this.stream_logs(info.executable.clone(), cx);
                        this.app = Some(info);
                    },
                    Err(error) => {
                        this.note(error.clone());
                        this.status = Some(error);
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn stream_logs(&mut self, process: String, cx: &mut Context<Self>) {
        let (Some(backend), Some(device)) = (self.backend.clone(), self.device.clone()) else { return };
        if process.is_empty() {
            return;
        }
        self.log_stream = None;
        let (send, lines) = async_channel::unbounded::<String>();
        match backend.logs(&device.udid, &process, Box::new(move |line| {
            let _ = send.send_blocking(line);
        })) {
            Ok(running) => {
                self.log_stream = Some(running);
                self.app_running = true;
            },
            Err(error) => {
                self.status = Some(format!("No app log: {error}"));
                return;
            },
        }
        self._logs = Some(cx.spawn(async move |this, cx| {
            while let Ok(line) = lines.recv().await {
                let Some(line) = sim::parse_log_line(&line) else { continue };
                let alive = this.update(cx, |this, cx| {
                    this.log.push(line);
                    let extra = this.log.len().saturating_sub(LOG_KEEP);
                    this.log.drain(..extra);
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Leaves the device shown: stops its log, recording and input, and shuts it down when
    /// this tab started it.
    fn leave_device(&mut self) {
        if let Some((mut running, _)) = self.recording.take() {
            std::thread::spawn(move || running.stop());
        }
        self.log_stream = None;
        self._logs = None;
        self.app_running = false;
        self.inputs = None;
        self._inputs = None;
        self._poll = None;
        self.shut_down_if_ours();
        if let Some(frame) = self.frame.take() {
            self.stale.push(frame);
        }
        self.screen = None;
        self.dark = None;
        self.press = None;
        self.composing.clear();
    }

    fn back_to_list(&mut self, cx: &mut Context<Self>) {
        self.leave_device();
        self.device = None;
        self.switching = false;
        self.status = None;
        cx.notify();
    }

    fn shut_down_if_ours(&mut self) {
        if self.booted_here
            && let (Some(device), Some(backend)) = (&self.device, self.backend.clone())
        {
            let udid = device.udid.clone();
            std::thread::spawn(move || backend.shutdown(&udid));
            self.booted_here = false;
        }
    }

    /// The device point under a window position, if it is on the screen picture.
    fn device_point(&self, at: gpui::Point<Pixels>) -> Option<(f32, f32)> {
        let frame = self.frame.as_ref()?;
        let bounds = self.shown.get()?;
        let size = frame.size(0);
        let pixels = (size.width.0 as f32, size.height.0 as f32);
        let area = Rect {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
        };
        let shown = sim::fit_contain(area, pixels);
        let name = self.device.as_ref().map(|device| device.name.as_str()).unwrap_or_default();
        let screen = self.screen.unwrap_or_else(|| sim::guess_screen(name, pixels));
        sim::to_device((f32::from(at.x), f32::from(at.y)), shown, screen, sim::picture_turn(pixels, self.turned))
    }

    fn stage_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.stage, cx);
        self.switching = false;
        if !self.idb || !self.control.yours() {
            return;
        }
        self.press = Some(Press { at: (f32::from(event.position.x), f32::from(event.position.y)), since: Instant::now() });
        cx.stop_propagation();
    }

    fn stage_up(&mut self, event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(press) = self.press.take() else { return };
        let up = (f32::from(event.position.x), f32::from(event.position.y));
        let point = |at: (f32, f32)| self.device_point(gpui::point(px(at.0), px(at.1)));
        let input = match gesture(press.at, up, press.since.elapsed()) {
            Gesture::Tap(at) => point(at).map(|(x, y)| Input::Tap { x, y }),
            Gesture::Swipe { from, to, secs } => match (point(from), point(clamp_to(self, to))) {
                (Some(from), Some(to)) => Some(Input::Swipe { from, to, secs }),
                _ => None,
            },
        };
        if let Some(input) = input {
            self.send(input, cx);
        }
    }

    /// Keys while the stage has the keyboard: Esc gives it back to Loomfox; Return, Backspace,
    /// Tab and the arrows go to the app as keys (letters come through the text input).
    fn stage_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if !self.composing.is_empty() || modifiers.platform || modifiers.control || modifiers.alt || !self.control.yours() {
            return;
        }
        if keystroke.key == "escape" {
            window.focus(&self.focus, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Some(code) = sim::key_code(&keystroke.key) {
            self.send(Input::Key(code), cx);
            cx.stop_propagation();
        }
    }

    /// The tab's shortcuts, wherever its focus is: ⇧⌘H Home, ⌘S Screenshot, ⌘→ Rotate, ⌘R Run.
    fn tab_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if self.device.is_none() || !modifiers.platform || modifiers.control || modifiers.alt {
            return;
        }
        let handled = match (keystroke.key.as_str(), modifiers.shift) {
            ("h", true) => {
                self.home(cx);
                true
            },
            ("s", false) => {
                self.save_screenshot(cx);
                true
            },
            ("right", false) => {
                self.rotate(cx);
                true
            },
            ("r", false) if self.project.is_some() => {
                self.run_app(cx);
                true
            },
            _ => false,
        };
        if handled {
            let _ = window;
            cx.stop_propagation();
        }
    }
}

/// A swipe that ends past the picture's edge ends on the edge.
fn clamp_to(view: &SimulatorView, at: (f32, f32)) -> (f32, f32) {
    let (Some(frame), Some(bounds)) = (view.frame.as_ref(), view.shown.get()) else { return at };
    let size = frame.size(0);
    let area = Rect {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
    };
    let shown = sim::fit_contain(area, (size.width.0 as f32, size.height.0 as f32));
    (at.0.clamp(shown.x, shown.x + shown.width), at.1.clamp(shown.y, shown.y + shown.height))
}

/// Joins typed text that queued up into one input, keeping everything in order.
pub fn merge_text(inputs: Vec<Input>) -> Vec<Input> {
    let mut out: Vec<Input> = Vec::new();
    for input in inputs {
        match (out.last_mut(), input) {
            (Some(Input::Text(text)), Input::Text(more)) => text.push_str(&more),
            (_, input) => out.push(input),
        }
    }
    out
}

pub fn project_name(project: &IosProject) -> String {
    project.path.file_stem().map(|stem| stem.to_string_lossy().to_string()).unwrap_or_default()
}

/// Where a worktree's simulator builds go: outside it, so the build never shows in its diff.
pub fn derived_dir(dir: &std::path::Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    dir.hash(&mut hasher);
    std::env::temp_dir().join("loomfox-sim-build").join(format!("{:016x}", hasher.finish()))
}

/// A made-up simulator for screenshot runs (`LOOMFOX_SCREENSHOT_SIM_FAKE`): `noidb` leaves idb
/// out, `android` adds an emulator. Its screen is a plain light page.
#[cfg(feature = "screenshot")]
fn screenshot_fake(mode: &str) -> Arc<dyn Backend> {
    let device = |udid: &str, name: &str, booted: bool| Device { udid: udid.into(), name: name.into(), runtime: "iOS 18.6".into(), booted };
    let mut png = Vec::new();
    let page = image::RgbaImage::from_fn(393, 852, |_, y| if y < 120 { image::Rgba([0xfb, 0xf7, 0xf0, 0xff]) } else { image::Rgba([0xf3, 0xee, 0xe6, 0xff]) });
    let _ = image::DynamicImage::ImageRgba8(page).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png);
    Arc::new(sim::Fake {
        devices: vec![
            device("A", "iPhone 16 Pro", true),
            device("B", "iPhone SE (3rd generation)", false),
            device("C", "iPhone 16 Pro Max", false),
            device("D", "iPad Air 13-inch (M3)", false),
        ],
        avds: if mode.contains("android") { vec!["Medium_Phone_API_36.1".into()] } else { Vec::new() },
        idb: !mode.contains("noidb"),
        screen: Some(Screen { width: 393.0, height: 852.0, scale: 1.0 }),
        frame: Some(png),
        label: Some("10:30".into()),
        ..sim::Fake::default()
    })
}

/// A PNG as the BGRA image GPUI draws.
fn decode(png: &[u8]) -> Option<Arc<RenderImage>> {
    let mut rgba = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.into_rgba8();
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
}

impl Drop for SimulatorView {
    fn drop(&mut self) {
        self.leave_device();
    }
}

impl Focusable for SimulatorView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Typing on the stage: composed text (an IME's) waits until it is done, then goes to the app.
impl EntityInputHandler for SimulatorView {
    fn text_for_range(
        &mut self,
        _range: std::ops::Range<usize>,
        actual: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let len = self.composing.encode_utf16().count();
        actual.replace(0..len);
        Some(self.composing.clone())
    }

    fn selected_text_range(&mut self, _ignore: bool, _window: &mut Window, _cx: &mut Context<Self>) -> Option<UTF16Selection> {
        let len = self.composing.encode_utf16().count();
        Some(UTF16Selection { range: len..len, reversed: false })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        (!self.composing.is_empty()).then(|| 0..self.composing.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let text = std::mem::take(&mut self.composing);
        if !text.is_empty() {
            self.send(Input::Text(text), cx);
        }
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing.clear();
        let text: String = text.chars().filter(|ch| !ch.is_control()).collect();
        if !text.is_empty() {
            self.send(Input::Text(text), cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        text: &str,
        _selected: Option<std::ops::Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = text.to_string();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range: std::ops::Range<usize>,
        element: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // The input method's candidates open at the bottom of the screen picture.
        let bounds = self.shown.get().unwrap_or(element);
        Some(Bounds::new(gpui::point(bounds.origin.x, bounds.origin.y + bounds.size.height), gpui::size(px(1.0), px(18.0))))
    }

    fn character_index_for_point(&mut self, _point: gpui::Point<Pixels>, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.idb && self.device.is_some() && self.control.yours()
    }
}

/// A hover label for a toolbar button.
struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .border_1()
            .border_color(gpui::rgb(0x303032))
            .bg(gpui::rgb(0x1c1c1f))
            .text_size(px(12.0))
            .text_color(brand::done())
            .child(self.0.clone())
    }
}

fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

impl SimulatorView {
    /// No device yet: which phone this tab should show.
    fn render_picker(&self, theme: &crate::tokens::theme::Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let muted = theme.muted_foreground;
        let toolbar = div()
            .flex_none()
            .h(px(44.0))
            .px(px(14.0))
            .flex()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD).child("Pick a device"))
            .child(div().ml_auto().text_size(px(12.5)).text_color(muted).child("Opens in this tab"));
        let group = |id: &'static str, title: &'static str, note: Option<String>, rows: Vec<gpui::AnyElement>| {
            div()
                .id(id)
                .flex()
                .flex_col()
                .border_1()
                .border_color(theme.border)
                .rounded(px(11.0))
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(12.0))
                        .py(px(9.0))
                        .bg(brand::panel())
                        .border_b_1()
                        .border_color(theme.border)
                        .text_size(px(12.5))
                        .text_color(muted)
                        .child(icon(SMARTPHONE).size(px(14.0)).text_color(muted))
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.foreground).child(title))
                        .children(note),
                )
                .children(rows)
        };
        let status = |on: bool, words: String| {
            div()
                .ml_auto()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(muted)
                .child(div().size(px(7.0)).rounded_full().bg(if on { brand::success() } else { gpui::rgb(0x5c5b60).into() }))
                .child(words)
        };
        let row = |name: String, small: String| {
            div()
                .flex()
                .items_center()
                .gap(px(11.0))
                .px(px(12.0))
                .py(px(10.0))
                .border_t_1()
                .border_color(gpui::rgb(0x1a1a1d))
                .text_size(px(13.0))
                .child(icon(SMARTPHONE).text_color(muted))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .min_w_0()
                        .child(div().truncate().child(name))
                        .child(div().text_size(px(12.0)).text_color(muted).child(small)),
                )
        };
        let ios: Vec<gpui::AnyElement> = match &self.picker.devices {
            None => vec![div().p(px(12.0)).text_size(px(13.0)).text_color(muted).child("Looking for simulators…").into_any_element()],
            Some(devices) if devices.is_empty() => vec![
                div()
                    .p(px(12.0))
                    .text_size(px(13.0))
                    .text_color(muted)
                    .child(
                        self.picker
                            .error
                            .clone()
                            .unwrap_or_else(|| "No simulators. Add one in Xcode › Settings › Components.".into()),
                    )
                    .into_any_element(),
            ],
            Some(devices) => devices
                .iter()
                .enumerate()
                .map(|(ix, device)| {
                    let pick = device.clone();
                    let words = match (device.booted, self.holders.get(&device.udid)) {
                        (true, Some(bot)) => format!("On · {bot} is using it"),
                        (false, Some(bot)) => format!("Off · {bot} is using it"),
                        (true, None) => "On".into(),
                        (false, None) => "Off".into(),
                    };
                    row(device.name.clone(), device.runtime.clone())
                        .id(("sim-device", ix))
                        .cursor_pointer()
                        .hover(|style| style.bg(brand::panel_raised()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.choose(pick.clone(), cx);
                            window.focus(&this.stage, cx);
                        }))
                        .child(status(device.booted, words))
                        .into_any_element()
                })
                .collect(),
        };
        let android: Vec<gpui::AnyElement> = if self.picker.avds.is_empty() {
            vec![
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .p(px(12.0))
                    .text_size(px(13.0))
                    .text_color(muted)
                    .child(icon(crate::tokens::icons::INFO).text_color(muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(gpui::StyledText::new("No Android emulator found. Install Android Studio and make a virtual device; it shows up here.").with_highlights([(
                                0.."No Android emulator found.".len(),
                                gpui::HighlightStyle { color: Some(theme.foreground), font_weight: Some(gpui::FontWeight::SEMIBOLD), ..Default::default() },
                            )])),
                    )
                    .child(pill_button("sim-android-help", "How to set it up", theme).on_click(cx.listener(|_, _, _, cx| {
                        if !(cfg!(feature = "screenshot") && std::env::var_os("LOOMFOX_SCREENSHOT").is_some()) {
                            cx.open_url(ANDROID_HELP);
                        }
                    })))
                    .into_any_element(),
            ]
        } else {
            self.picker
                .avds
                .iter()
                .map(|avd| row(avd.replace('_', " "), "Android".into()).child(status(false, "Listed only for now".into())).into_any_element())
                .collect()
        };
        let xcode = self.picker.xcode.clone().map(|version| format!("from Xcode {version}"));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(
                div().id("sim-list").flex_1().min_h_0().overflow_y_scroll().px(px(28.0)).py(px(20.0)).child(
                    div()
                        .max_w(px(640.0))
                        .flex()
                        .flex_col()
                        .gap(px(18.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(15.0))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(brand::done())
                                        .child("Which phone should this tab show?"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(muted)
                                        .child("A device that is off is started, and shut down again when this tab closes."),
                                ),
                        )
                        .child(group("sim-ios", "iOS simulators", xcode, ios))
                        .child(group("sim-android", "Android emulators", None, android)),
                ),
            )
            .into_any_element()
    }
}

impl SimulatorView {
    /// Who drives, on the right of the toolbar: "You · driving", "Fern · driving" with Take
    /// over, "Fern · waiting for you", or "You · driving" with Give back to Fern.
    fn render_driver(&self, theme: &crate::tokens::theme::Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let bot_pill = |name: &str, words: &str, portrait: Option<&PathBuf>| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(7.0))
                .pl(px(3.0))
                .pr(px(10.0))
                .py(px(3.0))
                .rounded_full()
                .border_1()
                .border_color(gpui::rgb(0x6a4430))
                .bg(gpui::rgb(0x1f1610))
                .text_size(px(12.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(gpui::rgb(0xffc28c))
                .child(fox_badge(name, portrait, 22.0))
                .child(format!("{name} · {words}"))
        };
        let you = || {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(7.0))
                .px(px(10.0))
                .py(px(3.0))
                .rounded_full()
                .border_1()
                .border_color(gpui::rgb(0x3a3a3d))
                .bg(gpui::rgb(0x161618))
                .text_size(px(12.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(div().size(px(6.0)).rounded_full().bg(theme.foreground))
                .child("You · driving")
        };
        let row = div().ml_auto().flex_none().flex().items_center().gap(px(8.0));
        let name = self.driver.as_ref().filter(|driver| driver.fox.is_some()).map(|driver| driver.name.clone());
        match (&self.control, name) {
            (_, Some(name)) if self.asking.is_some() => row.child(bot_pill(&name, "waiting for you", self.portrait.as_ref()).opacity(0.8)),
            (Control::Bot(bot), _) => row
                .child(bot_pill(bot, "driving", self.portrait.as_ref()))
                .child(drive_button("sim-take-over", "Take over".into(), false).on_click(cx.listener(|this, _, window, cx| this.take_over(window, cx)))),
            (Control::TakenOver(bot), _) => row.child(you()).child(
                drive_button("sim-give-back", format!("Give back to {bot}").into(), false).on_click(cx.listener(|this, _, _, cx| this.give_back(cx))),
            ),
            _ => row.child(you()),
        }
        .into_any_element()
    }

    /// The bot's touch on the screen: a ring where it touched and "Fern tapped 10:30" above.
    fn render_touch(&self, pixels: gpui::Size<gpui::DevicePixels>) -> Option<gpui::AnyElement> {
        let ((point, label), bounds) = (self.touch.as_ref()?, self.shown.get()?);
        let name = self.driver.as_ref()?.name.clone();
        let pixels = (pixels.width.0 as f32, pixels.height.0 as f32);
        let area = Rect { x: 0.0, y: 0.0, width: f32::from(bounds.size.width), height: f32::from(bounds.size.height) };
        let shown = sim::fit_contain(area, pixels);
        let device = self.device.as_ref().map(|device| device.name.as_str()).unwrap_or_default();
        let screen = self.screen.unwrap_or_else(|| sim::guess_screen(device, pixels));
        let (x, y) = sim::from_device(*point, shown, screen, sim::picture_turn(pixels, self.turned));
        let words = if label.is_empty() { format!("{name} tapped here") } else { format!("{name} tapped {label}") };
        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .absolute()
                        .left(px(x - 15.0))
                        .top(px(y - 15.0))
                        .size(px(30.0))
                        .rounded_full()
                        .bg(gpui::rgba(0xff9a4b47))
                        .border_2()
                        .border_color(gpui::rgb(0xff9a4b)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px((x - 26.0).max(4.0)))
                        .top(px((y - 36.0).max(4.0)))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .pl(px(3.0))
                        .pr(px(8.0))
                        .py(px(3.0))
                        .rounded_full()
                        .border_1()
                        .border_color(gpui::rgb(0x303032))
                        .bg(gpui::rgb(0x161618))
                        .shadow_md()
                        .whitespace_nowrap()
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(gpui::rgb(0xf6f5f4))
                        .child(fox_badge(&name, self.portrait.as_ref(), 16.0))
                        .child(words),
                )
                .into_any_element(),
        )
    }

    /// "Fern’s steps": what the bot did in this tab, newest last, and who has the input.
    fn render_steps(&self, name: &str, now: u64, theme: &crate::tokens::theme::Theme) -> gpui::Div {
        let muted = theme.muted_foreground;
        let row = |glyph: Option<&'static [u8]>, color: gpui::Hsla, text: String, detail: Option<String>, at: u64| {
            div()
                .flex()
                .items_start()
                .gap(px(9.0))
                .py(px(6.0))
                .border_b_1()
                .border_color(gpui::rgb(0x1a1a1d))
                .text_size(px(12.5))
                .child(match glyph {
                    Some(glyph) => div().pt(px(1.0)).flex_none().child(icon(glyph).size(px(14.0)).text_color(color)),
                    None => div().pt(px(1.0)).flex_none().child(icon(LOADER_CIRCLE).size(px(14.0)).text_color(brand::apricot())),
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(text)
                        .when_some(detail, |this, detail| this.child(div().mt(px(2.0)).text_size(px(11.5)).text_color(muted).child(detail))),
                )
                .child(div().flex_none().text_size(px(11.5)).text_color(gpui::rgb(0x6e6d72)).font_features(crate::tokens::fonts::numeric()).child(ago(now, at)))
        };
        let mut steps = div().flex().flex_col().gap(px(2.0));
        for step in self.steps.iter().rev().take(STEP_ROWS).rev() {
            steps = steps.child(match step.state {
                StepState::Running => row(None, muted, step.text.clone(), step.detail.clone(), step.at),
                StepState::Done => row(Some(CHECK), gpui::rgb(0x7ad9a0).into(), step.text.clone(), step.detail.clone(), step.at),
                StepState::Failed => row(Some(CIRCLE_X), brand::failed(), step.text.clone(), step.detail.clone(), step.at),
            });
        }
        if self.asking.is_some() {
            steps = steps.child(row(None, muted, "Waiting for you".into(), Some("to use the simulator".into()), now));
        }
        let note = match &self.control {
            Control::TakenOver(bot) => Some(format!("You have the simulator. {bot} waits; give it back when you are done and {bot} picks up.")),
            _ if self.asking.is_some() => None,
            _ => Some(format!("Your mouse and keyboard wait while {name} drives. Take over any time; {name} stops and picks up when you hand it back.")),
        };
        div()
            .w(px(250.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .text_size(px(13.0))
            .when(self.asking.is_some(), |this| this.opacity(0.5))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(brand::done()).child(format!("{name}\u{2019}s steps")))
            .child(steps)
            .when_some(note, |this, note| this.child(div().text_size(px(12.5)).line_height(gpui::relative(1.45)).text_color(muted).child(note)))
    }

    /// The bot's first ask in a task, over the stage: what it will do, what still asks you,
    /// why, and the three answers.
    fn render_ask(&self, asking: &Asking, theme: &crate::tokens::theme::Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let muted = theme.muted_foreground;
        let n = asking.n;
        let name = self.driver.as_ref().map(|driver| driver.name.clone()).unwrap_or_default();
        let item = |glyph: &'static [u8], color: gpui::Hsla, text: String, dim: bool| {
            div()
                .flex()
                .gap(px(9.0))
                .text_size(px(13.0))
                .line_height(gpui::relative(1.4))
                .when(dim, |this| this.text_color(muted))
                .child(div().pt(px(2.0)).flex_none().child(icon(glyph).size(px(14.0)).text_color(color)))
                .child(div().flex_1().min_w_0().child(text))
        };
        let list = |items: Vec<gpui::Div>| div().flex().flex_col().gap(px(7.0)).children(items);
        let label = |text: String| div().text_size(px(12.0)).text_color(muted).child(text);
        let answer = |id: &'static str, text: &'static str, primary: bool| drive_button(id, text.into(), primary).px(px(14.0)).py(px(8.0));
        let mut card = div()
            .id("sim-ask")
            .w(px(420.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .px(px(18.0))
            .pt(px(18.0))
            .pb(px(16.0))
            .rounded(px(14.0))
            .border_1()
            .border_color(gpui::rgb(0x303032))
            .bg(gpui::rgb(0x161618))
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(11.0))
                    .child(fox_avatar(&name, self.portrait.as_ref(), 34.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(brand::done()).line_height(gpui::relative(1.3)).child(asking.heading.clone()))
                            .when_some(asking.place.clone(), |this, place| this.child(div().mt(px(3.0)).text_size(px(12.5)).text_color(muted).child(place))),
                    ),
            )
            .child(label(format!("{name} will")))
            .child(list(asking.will.iter().map(|text| item(CHECK, gpui::rgb(0x7ad9a0).into(), text.clone(), false)).collect()));
        if !asking.reask {
            card = card.child(label("Still asks you first".into())).child(list(
                ["Erasing the simulator, or changing its location, privacy or sign-in", "Installing or opening any other app"]
                    .into_iter()
                    .map(|text| item(CIRCLE_X, muted, text.into(), true))
                    .collect(),
            ));
        }
        if !asking.why.is_empty() {
            card = card.child(
                div()
                    .px(px(11.0))
                    .py(px(9.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(gpui::rgb(0x232326))
                    .bg(gpui::rgb(0x101011))
                    .text_size(px(12.5))
                    .line_height(gpui::relative(1.45))
                    .text_color(muted)
                    .child(gpui::StyledText::new(format!("Why: {}", asking.why)).with_highlights([(
                        0..4,
                        gpui::HighlightStyle { color: Some(theme.foreground), font_weight: Some(gpui::FontWeight::SEMIBOLD), ..Default::default() },
                    )])),
            );
        }
        let mut buttons = div().flex().items_center().gap(px(8.0));
        if !asking.reask {
            buttons = buttons.child(answer("sim-ask-task", "Allow for this task", true).on_click(cx.listener(move |_, _, _, cx| cx.emit(SimAnswer(n, Some(Scope::Task))))));
        }
        buttons = buttons
            .child(answer("sim-ask-once", "Allow once", asking.reask).on_click(cx.listener(move |_, _, _, cx| cx.emit(SimAnswer(n, Some(Scope::Once))))))
            .child(answer("sim-ask-no", "Don\u{2019}t allow", false).ml_auto().on_click(cx.listener(move |_, _, _, cx| cx.emit(SimAnswer(n, None)))));
        div()
            .id("sim-veil")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0505069e))
            .occlude()
            .child(
                card.child(buttons)
                    .child(div().text_size(px(11.5)).text_color(gpui::rgb(0x6e6d72)).child("Also in Needs you and the bell. Answer in any of them.")),
            )
            .into_any_element()
    }
}

/// How long after a bot's last step your mouse and keyboard reach the device again.
const BOT_QUIET: Duration = Duration::from_secs(120);

/// How many of a bot's steps the side panel lists.
const STEP_ROWS: usize = 6;

/// "now", "2m", "1h": how long ago a step started.
fn ago(now: u64, at: u64) -> String {
    match now.saturating_sub(at) {
        secs if secs < 60 => "now".into(),
        secs if secs < 3600 => format!("{}m", secs / 60),
        secs => format!("{}h", secs / 3600),
    }
}

/// A round button by the driver pill (the board's `.ab`, `.sb.pri` when primary).
fn drive_button(id: &'static str, label: SharedString, primary: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .min_h(px(30.0))
        .px(px(11.0))
        .py(px(5.0))
        .flex()
        .items_center()
        .rounded_full()
        .border_1()
        .text_size(px(12.5))
        .font_weight(if primary { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::MEDIUM })
        .cursor_pointer()
        .when(primary, |this| this.bg(gpui::rgb(0xf6f5f4)).border_color(gpui::rgb(0xf6f5f4)).text_color(gpui::rgb(0x0b0b0c)))
        .when(!primary, |this| {
            this.border_color(gpui::rgb(0x3a3a3d)).text_color(gpui::rgb(0xf6f5f4)).hover(|style| style.border_color(gpui::rgb(0x5a5a5e)))
        })
        .child(label)
}

/// A rounded outline button (the board's `.sb`).
fn pill_button(id: &'static str, label: &'static str, theme: &crate::tokens::theme::Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(11.0))
        .py(px(5.0))
        .rounded_full()
        .border_1()
        .border_color(gpui::rgb(0x303032))
        .text_size(px(12.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(|style| style.border_color(gpui::rgb(0x4a4a4e)))
        .child(label)
}

impl Render for SimulatorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("SimulatorView");
        let now = loomfox_core::time::now_secs();
        self.times_drawn = self.step_times(now);
        for old in self.stale.drain(..) {
            cx.drop_image(old, Some(window));
        }
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let root = div()
            .track_focus(&self.focus)
            .debug_selector(|| "simulator-view".into())
            .on_key_down(cx.listener(Self::tab_key))
            .relative()
            // Full size: a cached tab is laid out on its own in its bounds.
            .size_full()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(gpui::rgb(0x0b0b0c))
            .font_family(crate::tokens::fonts::SANS);
        let Some(device) = self.device.clone() else {
            return root.child(self.render_picker(&theme, cx)).into_any_element();
        };
        let icon_button = |id: &'static str, glyph: &'static [u8], label: String, on: bool| {
            div()
                .id(id)
                .flex_none()
                .size(px(30.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .when(on, |this| this.bg(gpui::rgb(0x1d1d20)))
                .hover(|style| style.bg(gpui::rgb(0x1d1d20)))
                .tooltip(tip(label))
                .child(icon(glyph).text_color(if on { brand::done() } else { muted }))
        };
        let dark = self.dark.unwrap_or(false);
        let recording = self.recording.is_some();
        let app_name = self.app.as_ref().map(|app| (app.name.clone(), format!("{} debug", app.version).trim().to_string()));
        let project_name = self.project.as_ref().map(project_name);
        let toolbar = div()
            .flex_none()
            .h(px(44.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .overflow_hidden()
            .border_b_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .child(
                div()
                    .id("sim-switch")
                    .flex_none()
                    .h(px(28.0))
                    .mr(px(6.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(gpui::rgb(0x303032))
                    .bg(brand::panel_raised())
                    .cursor_pointer()
                    .hover(|style| style.border_color(gpui::rgb(0x4a4a4e)))
                    .text_size(px(12.5))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.switching = !this.switching;
                        cx.notify();
                    }))
                    .child(icon(SMARTPHONE).size(px(14.0)).text_color(muted))
                    .child(device.name.clone())
                    .child(div().text_size(px(12.0)).text_color(muted).child(device.runtime.clone()))
                    .child(icon(CHEVRON_DOWN).size(px(14.0)).text_color(gpui::rgb(0x6e6d72))),
            )
            .child(
                icon_button("sim-home", HOUSE, "Home (⇧⌘H)".into(), false).on_click(cx.listener(|this, _, _, cx| this.home(cx))),
            )
            .child(
                icon_button("sim-rotate", ROTATE_CW, "Rotate (⌘→)".into(), false)
                    .on_click(cx.listener(|this, _, _, cx| this.rotate(cx))),
            )
            .child(
                icon_button("sim-dark", if dark { SUN } else { MOON }, if dark { "Switch to light" } else { "Switch to dark" }.into(), dark)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_dark(cx))),
            )
            .child(
                icon_button("sim-shot", CAMERA, "Screenshot (⌘S)".into(), false)
                    .on_click(cx.listener(|this, _, _, cx| this.save_screenshot(cx))),
            )
            .child(
                icon_button("sim-record", VIDEO, if recording { "Stop recording" } else { "Record video" }.into(), recording)
                    .when(recording, |this| {
                        this.child(div().absolute().top(px(6.0)).right(px(6.0)).size(px(6.0)).rounded_full().bg(brand::failed()))
                    })
                    .relative()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_recording(cx))),
            )
            .when_some(project_name, |this, project_name| {
                let (name, small) = app_name.clone().unwrap_or((project_name, String::new()));
                let building = self.building;
                this.child(div().flex_none().w(px(1.0)).h(px(18.0)).mx(px(4.0)).bg(gpui::rgb(0x303032)))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .text_size(px(13.0))
                            .child(name)
                            .when(!small.is_empty(), |this| this.child(div().text_size(px(12.0)).text_color(muted).child(small))),
                    )
                    .child(
                        div()
                            .id("sim-run")
                            .flex_none()
                            .ml(px(6.0))
                            .h(px(28.0))
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(gpui::rgb(0x303032))
                            .bg(brand::panel_raised())
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .when(!building, |this| this.cursor_pointer().hover(|style| style.border_color(gpui::rgb(0x4a4a4e))))
                            .when(building, |this| this.text_color(muted))
                            .tooltip(tip("Build, install and launch (⌘R)"))
                            .on_click(cx.listener(|this, _, _, cx| this.run_app(cx)))
                            .child(icon(PLAY).size(px(14.0)).text_color(if building { muted } else { theme.foreground }))
                            .child(if building { "Building…" } else { "Run" }),
                    )
            })
            .child(
                icon_button("sim-link", LINK, "Open a link in the app".into(), self.linking).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.linking = !this.linking;
                        if this.linking {
                            let focus = this.link.read(cx).focus_handle(cx);
                            window.focus(&focus, cx);
                        }
                        cx.notify();
                    },
                )),
            )
            .child(self.render_driver(&theme, cx));
        let link_row = self.linking.then(|| {
            div()
                .flex_none()
                .h(px(40.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .child(icon(LINK).size(px(14.0)).text_color(muted))
                .child(div().flex_1().min_w_0().child(self.link.clone()))
                .child(pill_button("sim-link-open", "Open", &theme).on_click(cx.listener(|this, _, window, cx| {
                    let url = this.link.read(cx).text().to_string();
                    this.open_link(url, window, cx);
                })))
        });
        let setup = (!self.idb).then(|| {
            div()
                .flex_none()
                .h(px(34.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(theme.border)
                .text_size(px(12.5))
                .text_color(muted)
                .child(icon(TERMINAL).size(px(14.0)).text_color(muted))
                .child(div().flex_1().min_w_0().truncate().child(sim::IDB_MISSING))
                .child(pill_button("sim-idb-copy", "Copy", &theme).on_click(cx.listener(|this, _, _, cx| {
                    let command = sim::IDB_MISSING.split_once(": ").map(|(_, command)| command).unwrap_or(sim::IDB_MISSING);
                    cx.write_to_clipboard(ClipboardItem::new_string(command.to_string()));
                    this.status = Some("Copied. Run it in a terminal, then open this tab again.".into());
                    cx.notify();
                })))
        });
        let stage_focused = self.stage.is_focused(window);
        let entity = cx.entity();
        let stage_handle = self.stage.clone();
        let shown = self.shown.clone();
        let screen = match &self.frame {
            Some(frame) => {
                let size = frame.size(0);
                let ratio = (size.width.0 as f32 + 18.0) / (size.height.0 as f32 + 18.0).max(1.0);
                div()
                    .h_full()
                    .max_w_full()
                    .aspect_ratio(ratio)
                    .p(px(9.0))
                    .rounded(px(38.0))
                    .bg(gpui::rgb(0x050505))
                    .border_1()
                    .border_color(if stage_focused { gpui::rgb(0x6e6d72) } else { gpui::rgb(0x3a3a3e) })
                    .shadow_lg()
                    .child(
                        div()
                            .id("sim-screen")
                            .relative()
                            .size_full()
                            .when(self.idb, |this| this.cursor_pointer())
                            .on_mouse_down(MouseButton::Left, cx.listener(Self::stage_down))
                            .on_mouse_up(MouseButton::Left, cx.listener(Self::stage_up))
                            .child(img(ImageSource::Render(frame.clone())).size_full().rounded(px(30.0)).object_fit(ObjectFit::Contain))
                            .children(self.render_touch(frame.size(0)))
                            .child(
                                canvas(
                                    move |bounds, _, _| shown.set(Some(bounds)),
                                    move |bounds, _, window, cx| {
                                        window.handle_input(&stage_handle, ElementInputHandler::new(bounds, entity), cx);
                                    },
                                )
                                .absolute()
                                .inset_0(),
                            ),
                    )
                    .into_any_element()
            },
            None => div()
                .h_full()
                .aspect_ratio(196.0 / 408.0)
                .p(px(9.0))
                .rounded(px(38.0))
                .bg(gpui::rgb(0x050505))
                .border_1()
                .border_color(gpui::rgb(0x3a3a3e))
                .child(
                    div()
                        .size_full()
                        .rounded(px(30.0))
                        .bg(gpui::rgb(0x0d0d0f))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.0))
                        .text_color(gpui::rgb(0x5c5b60))
                        .child(SharedString::from(if self.status.is_some() && self.asking.is_none() { "Starting…" } else { "Off" })),
                )
                .into_any_element(),
        };
        let key = |glyph: &'static [u8], what: &'static str, keys: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(9.0))
                .text_size(px(12.5))
                .child(icon(glyph).size(px(14.0)).text_color(muted))
                .child(what)
                .child(
                    div()
                        .ml_auto()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(5.0))
                        .border_1()
                        .border_color(gpui::rgb(0x303032))
                        .bg(gpui::rgb(0x141416))
                        .text_size(px(11.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(muted)
                        .font_features(crate::tokens::fonts::numeric())
                        .child(keys),
                )
        };
        let side = div()
            .w(px(250.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .text_size(px(13.0))
            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(brand::done()).child("Use it like a phone"))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(muted)
                    .child(if self.idb {
                        "Your pointer is your finger. What you type goes to the app."
                    } else {
                        "This tab shows the screen. Install idb (the line above) to tap and type in it."
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(key(MOUSE_POINTER_CLICK, "Click to tap, drag to swipe", "Click"))
                    .child(key(KEYBOARD, "Type into the app", "Keyboard"))
                    .child(key(HOUSE, "Home", "⇧⌘H"))
                    .child(key(CAMERA, if self.place.task { "Screenshot to the task" } else { "Screenshot to this folder" }, "⌘S")),
            )
            .child(div().text_size(px(12.5)).text_color(muted).child("Press Esc to give the keyboard back to Loomfox."));
        let bot = self.driver.as_ref().filter(|driver| driver.fox.is_some()).map(|driver| driver.name.clone());
        let side = match &bot {
            Some(name) if self.asking.is_some() || !self.steps.is_empty() || self.control != Control::You => {
                self.render_steps(name, now, &theme).into_any_element()
            },
            _ => side.into_any_element(),
        };
        let paused = matches!(self.control, Control::Bot(_)).then(|| {
            div()
                .absolute()
                .left(px(24.0))
                .bottom(px(16.0))
                .flex()
                .items_center()
                .gap(px(7.0))
                .px(px(10.0))
                .py(px(5.0))
                .rounded_full()
                .border_1()
                .border_color(gpui::rgb(0x232326))
                .bg(gpui::rgb(0x141416))
                .text_size(px(12.0))
                .text_color(muted)
                .child(icon(PAUSE).size(px(13.0)).text_color(muted))
                .child("Your input is paused")
        });
        let veil = self.asking.as_ref().map(|asking| self.render_ask(asking, &theme, cx));
        let stage = div()
            .id("sim-stage")
            .track_focus(&self.stage)
            .on_key_down(cx.listener(Self::stage_key))
            .flex_1()
            .min_h_0()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(28.0))
            .px(px(24.0))
            .py(px(18.0))
            .child(div().h_full().min_w_0().flex().items_center().justify_center().child(screen))
            .child(side)
            .children(paused)
            .children(veil);
        let errors = self.log.iter().filter(|line| line.level == Level::Error).count();
        let warnings = self.log.iter().filter(|line| line.level == Level::Warning).count();
        let plural = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
        let rows: Vec<_> = self.log.iter().rev().take(LOG_ROWS).rev().cloned().collect();
        let logs = div()
            .flex_none()
            .border_t_1()
            .border_color(theme.border)
            .bg(gpui::rgb(0x0d0d0e))
            .font_features(crate::tokens::fonts::numeric())
            .child(
                div()
                    .h(px(32.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .border_b_1()
                    .border_color(gpui::rgb(0x1a1a1d))
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(icon(TERMINAL).size(px(14.0)).text_color(muted))
                            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.foreground).child("Logs")),
                    )
                    .when(self.app_running, |this| {
                        let name = self.app.as_ref().map(|app| app.name.clone()).unwrap_or_default();
                        this.child(name)
                            .child(div().text_color(if errors == 0 { gpui::rgb(0x7fc8a9).into() } else { brand::failed() }).child(plural(errors, "error")))
                            .when(warnings > 0, |this| this.child(div().text_color(brand::apricot()).child(plural(warnings, "warning"))))
                    })
                    .when(!self.app_running, |this| this.child("Nothing running"))
                    .when_some(self.status.clone(), |this, status| this.child(div().ml_auto().min_w_0().truncate().child(status)))
                    .when_some(bot.clone().filter(|_| self.status.is_none()), |this, name| {
                        this.child(div().ml_auto().flex_none().child(format!("{name} reads these too")))
                    }),
            )
            .child(div().py(px(4.0)).children(rows.into_iter().map(|line| {
                div()
                    .flex()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .py(px(3.0))
                    .text_size(px(12.0))
                    .text_color(match line.level {
                        Level::Info => gpui::rgb(0xc9c8cc).into(),
                        Level::Warning => brand::apricot(),
                        Level::Error => brand::failed(),
                    })
                    .overflow_hidden()
                    .child(div().flex_none().text_color(gpui::rgb(0x6e6d72)).child(line.time))
                    .child(div().min_w_0().truncate().child(line.text))
            })));
        let switcher = self.switching.then(|| {
            let devices = self.picker.devices.clone().unwrap_or_default();
            div()
                .id("sim-switcher")
                .absolute()
                .top(px(40.0))
                .left(px(10.0))
                .w(px(320.0))
                .max_h(px(360.0))
                .overflow_y_scroll()
                .py_1()
                .rounded(px(10.0))
                .border_1()
                .border_color(gpui::rgb(0x303032))
                .bg(gpui::rgb(0x161618))
                .shadow_lg()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.switching = false;
                    cx.notify();
                }))
                .children(devices.into_iter().enumerate().map(|(ix, other)| {
                    let current = other.udid == device.udid;
                    let pick = other.clone();
                    div()
                        .id(("sim-switch-device", ix))
                        .mx_1()
                        .px_2()
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(13.0))
                        .cursor_pointer()
                        .when(current, |this| this.bg(gpui::rgb(0x1d1d20)))
                        .hover(|style| style.bg(gpui::rgb(0x1d1d20)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.switching = false;
                            if pick.udid != this.device.as_ref().map(|device| device.udid.clone()).unwrap_or_default() {
                                this.choose(pick.clone(), cx);
                            }
                            window.focus(&this.stage, cx);
                            cx.notify();
                        }))
                        .child(div().flex_1().min_w_0().truncate().child(other.name.clone()))
                        .child(div().text_size(px(12.0)).text_color(muted).child(other.runtime.clone()))
                })
                .chain(std::iter::once(
                    div()
                        .id("sim-switch-list")
                        .mx_1()
                        .mt_1()
                        .px_2()
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .text_size(px(12.5))
                        .text_color(muted)
                        .cursor_pointer()
                        .hover(|style| style.bg(gpui::rgb(0x1d1d20)))
                        .on_click(cx.listener(|this, _, _, cx| this.back_to_list(cx)))
                        .child("All devices…"),
                )))
        });
        root.child(toolbar)
            .children(link_row)
            .children(setup)
            .child(stage)
            .child(logs)
            .children(switcher)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_screen_is_not_drawn_again() {
        let mut last = None;
        let shot = |bytes: &[u8]| Ok::<Vec<u8>, String>(bytes.to_vec());
        assert!(!super::same_shot(&mut last, &shot(b"a")), "the first picture is drawn");
        assert!(super::same_shot(&mut last, &shot(b"a")), "the same picture again is not");
        assert!(!super::same_shot(&mut last, &shot(b"b")), "a new picture is");
        assert!(!super::same_shot(&mut last, &Err("gone".into())), "a failed shot is shown");
        assert!(!super::same_shot(&mut last, &shot(b"b")), "and the picture after it drawn again");
    }

    #[test]
    fn a_frame_takes_away_only_a_passing_status() {
        let mut status = Some("Starting…".to_string());
        assert!(super::clear_passing(&mut status));
        assert_eq!(status, None);
        assert!(!super::clear_passing(&mut status), "nothing to take away");
        let mut error = Some("No screen yet: gone".to_string());
        assert!(!super::clear_passing(&mut error));
        assert!(error.is_some(), "an error stays");
    }

    #[test]
    fn a_short_press_is_a_tap_and_a_drag_a_swipe() {
        assert_eq!(gesture((10.0, 10.0), (12.0, 13.0), Duration::from_millis(80)), Gesture::Tap((12.0, 13.0)));
        assert_eq!(
            gesture((10.0, 300.0), (10.0, 100.0), Duration::from_millis(250)),
            Gesture::Swipe { from: (10.0, 300.0), to: (10.0, 100.0), secs: 0.25 }
        );
        // A flick still lasts long enough for the app to see it.
        assert_eq!(
            gesture((0.0, 0.0), (0.0, 50.0), Duration::from_millis(5)),
            Gesture::Swipe { from: (0.0, 0.0), to: (0.0, 50.0), secs: 0.1 }
        );
    }

    #[test]
    fn queued_typing_goes_as_one_text_in_order() {
        let merged = merge_text(vec![
            Input::Text("he".into()),
            Input::Text("llo".into()),
            Input::Key(40),
            Input::Text("한".into()),
            Input::Text("글".into()),
        ]);
        assert_eq!(merged, [Input::Text("hello".into()), Input::Key(40), Input::Text("한글".into())]);
    }

    #[test]
    fn builds_go_outside_the_worktree() {
        let dir = PathBuf::from("/co/projects/booking/work/3");
        let derived = derived_dir(&dir);
        assert!(!derived.starts_with(&dir));
        assert_eq!(derived, derived_dir(&dir), "the same worktree builds in the same place");
        assert_ne!(derived, derived_dir(std::path::Path::new("/co/projects/booking/repo")));
    }
}
