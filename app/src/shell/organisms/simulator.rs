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
use loomfox_core::simulator::{
    self as sim, AppInfo, Backend, Device, Input, IosProject, Level, LogLine, Orientation, Rect, Running, Screen,
};

use crate::tokens::brand;
use crate::tokens::icons::{
    CAMERA, CHEVRON_DOWN, HOUSE, KEYBOARD, LINK, MOON, MOUSE_POINTER_CLICK, PLAY, ROTATE_CW, SMARTPHONE, SUN,
    TERMINAL, VIDEO, icon,
};
use crate::tokens::theme::ActiveTheme;
use crate::ui::input::{InputEvent, TextInput};

/// Time between screen captures. Each capture also waits for the previous one to finish.
const FRAME_INTERVAL: Duration = Duration::from_millis(250);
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

    fn note(&mut self, text: impl Into<String>) {
        self.log.push(LogLine { time: sim::clock(loomfox_core::time::now_secs()), text: text.into(), level: Level::Info });
        let extra = self.log.len().saturating_sub(LOG_KEEP);
        self.log.drain(..extra);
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
            loop {
                let (shoot, id) = (backend.clone(), udid.clone());
                let shot = cx.background_executor().spawn(async move { shoot.screenshot(&id) }).await;
                let frame = shot.as_ref().ok().and_then(|png| decode(png));
                let alive = this.update(cx, |this, cx| {
                    match (frame, shot) {
                        (Some(frame), _) => {
                            if let Some(old) = this.frame.replace(frame) {
                                this.stale.push(old);
                            }
                            if this.status.as_deref().is_some_and(|status| status.ends_with('…')) {
                                this.status = None;
                            }
                        },
                        (None, Err(error)) => this.status = Some(format!("No screen yet: {error}")),
                        (None, Ok(_)) => this.status = Some("Couldn't read the screen image.".into()),
                    }
                    cx.notify();
                });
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

    fn stream_logs(&mut self, process: String, cx: &mut Context<Self>) {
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
        if !self.idb {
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
        if !self.composing.is_empty() || modifiers.platform || modifiers.control || modifiers.alt {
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

fn project_name(project: &IosProject) -> String {
    project.path.file_stem().map(|stem| stem.to_string_lossy().to_string()).unwrap_or_default()
}

/// Where a worktree's simulator builds go: outside it, so the build never shows in its diff.
fn derived_dir(dir: &std::path::Path) -> PathBuf {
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
        self.idb && self.device.is_some()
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
        for old in self.stale.drain(..) {
            cx.drop_image(old, Some(window));
        }
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let root = div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::tab_key))
            .relative()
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
            .child(
                div()
                    .ml_auto()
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
                    .child("You · driving"),
            );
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
                        .child(SharedString::from(if self.status.is_some() { "Starting…" } else { "Off" })),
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
            .child(side);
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
                    .when_some(self.status.clone(), |this, status| this.child(div().ml_auto().min_w_0().truncate().child(status))),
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
