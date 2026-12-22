//! The iOS Simulator behind Mobile tabs: the devices `xcrun simctl` knows, their screens, and
//! input through Meta's `idb` (`idb ui tap`, `swipe`, `text`, `key`, `button`). simctl alone
//! can show a screen but can't touch it, so without `idb` a tab only mirrors the device.
//!
//! Everything that runs a program goes through [`Backend`], so tests use a fake and never boot
//! a simulator. [`Xcrun`] is the real one. The rest is plain data: parsing simctl's and idb's
//! JSON, finding an Xcode project to build, and mapping a point on the mirrored screen to the
//! device's own points ([`to_device`]).

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

use serde_json::Value;

use crate::approval::{self, Approval, Kind, NewApproval, Scope, SimulatorAsk, Status};

/// A simulator device, as `xcrun simctl list devices available -j` lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub udid: String,
    pub name: String,
    /// "iOS 18.6"
    pub runtime: String,
    pub booted: bool,
}

/// The available devices in `xcrun simctl list devices available -j`, booted first, then by
/// runtime (newest first) and name.
pub fn parse_devices(json: &str) -> Vec<Device> {
    let Ok(value) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    let Some(runtimes) = value.get("devices").and_then(Value::as_object) else { return Vec::new() };
    let mut devices = Vec::new();
    for (runtime, list) in runtimes {
        // com.apple.CoreSimulator.SimRuntime.iOS-18-6 → iOS 18.6
        let short = runtime.rsplit('.').next().unwrap_or(runtime);
        let runtime = match short.split_once('-') {
            Some((os, version)) => format!("{os} {}", version.replace('-', ".")),
            None => short.to_string(),
        };
        for device in list.as_array().into_iter().flatten() {
            if device.get("isAvailable").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            let field = |key: &str| device.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
            devices.push(Device { udid: field("udid"), name: field("name"), runtime: runtime.clone(), booted: field("state") == "Booted" });
        }
    }
    devices.sort_by(|a, b| {
        b.booted
            .cmp(&a.booted)
            .then_with(|| version_key(&b.runtime).cmp(&version_key(&a.runtime)))
            .then(a.name.cmp(&b.name))
    });
    devices
}

fn version_key(runtime: &str) -> (String, Vec<u32>) {
    let (os, version) = runtime.split_once(' ').unwrap_or((runtime, ""));
    (os.to_string(), version.split('.').filter_map(|part| part.parse().ok()).collect())
}

/// "26.4" from `xcodebuild -version` ("Xcode 26.4\nBuild version 17E192").
pub fn parse_xcode_version(text: &str) -> Option<String> {
    let line = text.lines().find(|line| line.starts_with("Xcode "))?;
    Some(line.trim_start_matches("Xcode ").trim().to_string()).filter(|version| !version.is_empty())
}

/// The virtual devices `emulator -list-avds` prints, one per line (its own notices start with
/// "INFO" or similar and have spaces; an AVD name has none).
pub fn parse_avds(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.contains(char::is_whitespace) && !line.contains('|'))
        .map(String::from)
        .collect()
}

/// A device's screen in points, upright (portrait), and how many pixels make a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
}

/// The screen `idb describe --json` reports (`screen_dimensions`).
pub fn parse_idb_describe(json: &str) -> Option<Screen> {
    let value: Value = serde_json::from_str(json).ok()?;
    let screen = value.get("screen_dimensions")?;
    let number = |key: &str| screen.get(key).and_then(Value::as_f64).map(|n| n as f32);
    let scale = number("density").filter(|scale| *scale > 0.0)?;
    let width = number("width_points").or_else(|| number("width").map(|width| width / scale))?;
    let height = number("height_points").or_else(|| number("height").map(|height| height / scale))?;
    (width > 0.0 && height > 0.0).then_some(Screen { width, height, scale })
}

/// The screen from a screenshot's size when idb can't say: iPads and the iPhone SE draw two
/// pixels a point, other current iPhones three. The screenshot may be turned; the screen is
/// upright.
pub fn guess_screen(name: &str, pixels: (f32, f32)) -> Screen {
    let scale = if name.contains("iPad") || name.contains("SE") { 2.0 } else { 3.0 };
    let (short, long) = if pixels.0 <= pixels.1 { pixels } else { (pixels.1, pixels.0) };
    Screen { width: short / scale, height: long / scale, scale }
}

/// Which way the device is turned, as quarter turns clockwise from upright.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    #[default]
    Portrait,
    /// Turned a quarter clockwise (Rotate right, ⌘→).
    Right,
    UpsideDown,
    /// Turned a quarter counterclockwise.
    Left,
}

impl Orientation {
    pub fn quarter_turns(self) -> u8 {
        match self {
            Self::Portrait => 0,
            Self::Right => 1,
            Self::UpsideDown => 2,
            Self::Left => 3,
        }
    }

    fn from_turns(turns: u8) -> Self {
        match turns % 4 {
            0 => Self::Portrait,
            1 => Self::Right,
            2 => Self::UpsideDown,
            _ => Self::Left,
        }
    }

    /// One more quarter clockwise.
    pub fn turned_right(self) -> Self {
        Self::from_turns(self.quarter_turns() + 1)
    }

    pub fn sideways(self) -> bool {
        matches!(self, Self::Right | Self::Left)
    }
}

/// A rectangle, in whatever units its caller uses.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Where an image of `image` (width, height) is drawn inside `area` when fitted whole and
/// centered (object-fit: contain), as the stage draws the screen.
pub fn fit_contain(area: Rect, image: (f32, f32)) -> Rect {
    if image.0 <= 0.0 || image.1 <= 0.0 || area.width <= 0.0 || area.height <= 0.0 {
        return Rect { x: area.x, y: area.y, width: 0.0, height: 0.0 };
    }
    let scale = (area.width / image.0).min(area.height / image.1);
    let (width, height) = (image.0 * scale, image.1 * scale);
    Rect { x: area.x + (area.width - width) / 2.0, y: area.y + (area.height - height) / 2.0, width, height }
}

/// The device point under `point` on the mirrored screen drawn at `shown`, in idb's terms:
/// points of the upright screen, from its top left. `turned` is which way the picture on the
/// stage is turned from upright (simctl's screenshot shows the screen as the user sees it).
/// None outside the picture.
pub fn to_device(point: (f32, f32), shown: Rect, screen: Screen, turned: Orientation) -> Option<(f32, f32)> {
    if shown.width <= 0.0 || shown.height <= 0.0 {
        return None;
    }
    let u = (point.0 - shown.x) / shown.width;
    let v = (point.1 - shown.y) / shown.height;
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }
    // The picture is the upright screen turned clockwise: turn the point back.
    let (pu, pv) = match turned {
        Orientation::Portrait => (u, v),
        Orientation::Right => (v, 1.0 - u),
        Orientation::UpsideDown => (1.0 - u, 1.0 - v),
        Orientation::Left => (1.0 - v, u),
    };
    let round = |n: f32| (n * 10.0).round() / 10.0;
    Some((round(pu * screen.width), round(pv * screen.height)))
}

/// Which way a screenshot of `pixels` is turned, given the way the user last turned it:
/// an upright-shaped picture is upright or upside down, a wide one is turned left or right.
pub fn picture_turn(pixels: (f32, f32), asked: Orientation) -> Orientation {
    let wide = pixels.0 > pixels.1;
    match (wide, asked.sideways()) {
        (true, true) | (false, false) => asked,
        (true, false) => Orientation::Right,
        (false, true) => Orientation::Portrait,
    }
}

/// A hardware button, as `idb ui button` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Home,
    Lock,
    SideButton,
    Siri,
}

impl Button {
    pub fn idb(self) -> &'static str {
        match self {
            Self::Home => "HOME",
            Self::Lock => "LOCK",
            Self::SideButton => "SIDE_BUTTON",
            Self::Siri => "SIRI",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().replace(['-', ' '], "_").as_str() {
            "home" => Some(Self::Home),
            "lock" => Some(Self::Lock),
            "side" | "side_button" => Some(Self::SideButton),
            "siri" => Some(Self::Siri),
            _ => None,
        }
    }
}

/// One thing done to the device's screen, in device points.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Tap { x: f32, y: f32 },
    Swipe { from: (f32, f32), to: (f32, f32), secs: f32 },
    Text(String),
    /// A USB HID key code (Return 40, Backspace 42…).
    Key(u32),
    Button(Button),
}

/// The `idb` arguments for `input` on device `udid`.
pub fn idb_args(udid: &str, input: &Input) -> Vec<String> {
    let n = |value: f32| format!("{}", value.round() as i64);
    let mut args: Vec<String> = vec!["ui".into()];
    match input {
        Input::Tap { x, y } => args.extend(["tap".into(), "--udid".into(), udid.into(), n(*x), n(*y)]),
        Input::Swipe { from, to, secs } => args.extend([
            "swipe".into(),
            "--udid".into(),
            udid.into(),
            n(from.0),
            n(from.1),
            n(to.0),
            n(to.1),
            "--duration".into(),
            format!("{:.2}", secs.clamp(0.05, 5.0)),
        ]),
        // `--` keeps text that starts with a dash from reading as a flag.
        Input::Text(text) => args.extend(["text".into(), "--udid".into(), udid.into(), "--".into(), text.clone()]),
        Input::Key(code) => args.extend(["key".into(), "--udid".into(), udid.into(), code.to_string()]),
        Input::Button(button) => args.extend(["button".into(), "--udid".into(), udid.into(), button.idb().into()]),
    }
    args
}

/// The HID key code for a key GPUI names, for keys that aren't text: Return, Backspace,
/// Delete, Tab and the arrows. Text keys come through the text input instead.
pub fn key_code(key: &str) -> Option<u32> {
    Some(match key {
        "enter" => 40,
        "backspace" => 42,
        "tab" => 43,
        "delete" => 76,
        "right" => 79,
        "left" => 80,
        "down" => 81,
        "up" => 82,
        _ => return None,
    })
}

/// How a log line reads in the strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

/// One line of the app's log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    /// "10:41:07"
    pub time: String,
    pub text: String,
    pub level: Level,
}

/// A line of `log stream --style compact`:
/// `2026-12-14 10:41:07.123 E  KitsuneBooking[4121:1a2b] [com.kitsune:net] Slot fetch failed`.
/// Errors and faults are errors; a message that says "warning" is a warning (os_log has no
/// warning level of its own). The header and filter lines are skipped.
pub fn parse_log_line(line: &str) -> Option<LogLine> {
    let mut parts = line.split_whitespace();
    let date = parts.next()?;
    let clock = parts.next()?;
    let kind = parts.next()?;
    if date.len() != 10 || !date.as_bytes()[4].eq(&b'-') || clock.len() < 8 {
        return None;
    }
    // What follows the process[pid:tid] and an optional [subsystem:category].
    let after_kind = line.find(kind).map(|at| &line[at + kind.len()..]).unwrap_or_default().trim_start();
    let after_process = after_kind.split_once("] ").map(|(_, rest)| rest).unwrap_or(after_kind);
    let message = match after_process.strip_prefix('[') {
        Some(tagged) => tagged.split_once("] ").map(|(_, rest)| rest).unwrap_or(after_process),
        None => after_process,
    }
    .trim();
    let level = match kind {
        "E" | "F" => Level::Error,
        _ if message.to_ascii_lowercase().contains("warning") => Level::Warning,
        _ => Level::Info,
    };
    Some(LogLine { time: clock[..8].to_string(), text: message.to_string(), level })
}

/// "10:41:07" on the local clock, for lines the tab writes itself.
pub fn clock(secs: u64) -> String {
    let shifted = (secs as i64 + crate::time::local_offset(secs)).max(0) as u64 % 86_400;
    format!("{:02}:{:02}:{:02}", shifted / 3600, shifted / 60 % 60, shifted % 60)
}

/// An Xcode project or workspace in a worktree, to build for the simulator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IosProject {
    pub path: PathBuf,
    pub workspace: bool,
}

/// Folders a project search never goes into.
const SKIP: &[&str] = &["node_modules", "Pods", "DerivedData", "build", "target", "Carthage", "vendor"];

/// The Xcode project in `dir`, or one folder down (`ios/`, as an Expo or React Native app has
/// it): a workspace before a project, as CocoaPods wants. None when there is none.
pub fn find_ios_project(dir: &Path) -> Option<IosProject> {
    let look = |dir: &Path| -> Option<IosProject> {
        let mut found: Vec<IosProject> = crate::list_dir(dir)
            .into_iter()
            .filter(|entry| entry.is_dir)
            .filter_map(|entry| {
                let workspace = entry.name.ends_with(".xcworkspace");
                (workspace || entry.name.ends_with(".xcodeproj")).then_some(IosProject { path: entry.path, workspace })
            })
            .collect();
        found.sort_by(|a, b| b.workspace.cmp(&a.workspace).then(a.path.cmp(&b.path)));
        found.into_iter().next()
    };
    look(dir).or_else(|| {
        let mut subdirs: Vec<_> = crate::list_dir(dir)
            .into_iter()
            .filter(|entry| entry.is_dir && !entry.name.starts_with('.') && !SKIP.contains(&entry.name.as_str()))
            .filter(|entry| !entry.name.ends_with(".xcodeproj") && !entry.name.ends_with(".xcworkspace"))
            .collect();
        // `ios/` first: that is where a cross-platform app keeps its Xcode project.
        subdirs.sort_by_key(|entry| (entry.name != "ios", entry.name.clone()));
        subdirs.iter().find_map(|entry| look(&entry.path))
    })
}

/// The scheme to build from `xcodebuild -list -json`: the one named like the project, else
/// the first that isn't a test or a Pods target.
pub fn pick_scheme(json: &str) -> Option<String> {
    let value: Value = serde_json::from_str(json).ok()?;
    let inner = value.get("workspace").or_else(|| value.get("project"))?;
    let name = inner.get("name").and_then(Value::as_str).unwrap_or_default();
    let schemes: Vec<&str> = inner.get("schemes")?.as_array()?.iter().filter_map(Value::as_str).collect();
    schemes
        .iter()
        .find(|scheme| **scheme == name)
        .or_else(|| schemes.iter().find(|scheme| !scheme.ends_with("Tests") && !scheme.starts_with("Pods")))
        .map(|scheme| scheme.to_string())
}

/// What a built `.app` says about itself (its Info.plist, as `plutil -convert json` prints it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppInfo {
    pub bundle_id: String,
    /// "Kitsune Booking"
    pub name: String,
    /// "0.4"
    pub version: String,
    /// The process name logs are filtered by.
    pub executable: String,
}

pub fn parse_app_info(json: &str) -> Option<AppInfo> {
    let value: Value = serde_json::from_str(json).ok()?;
    let field = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let bundle_id = field("CFBundleIdentifier");
    if bundle_id.is_empty() {
        return None;
    }
    let executable = field("CFBundleExecutable");
    let name = [field("CFBundleDisplayName"), field("CFBundleName"), executable.clone()]
        .into_iter()
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| bundle_id.clone());
    Some(AppInfo { bundle_id, name, version: field("CFBundleShortVersionString"), executable })
}

/// The newest `.app` a simulator build left in `products` (`Build/Products/Debug-iphonesimulator`).
pub fn built_app(products: &Path) -> Option<PathBuf> {
    crate::list_dir(products)
        .into_iter()
        .filter(|entry| entry.is_dir && entry.name.ends_with(".app"))
        .max_by_key(|entry| std::fs::metadata(&entry.path).and_then(|meta| meta.modified()).ok())
        .map(|entry| entry.path)
}

/// Actions that ask the user every time, whatever was allowed for the task: erasing the
/// simulator, changing its location, privacy or sign-in, and installing an app from anywhere
/// but the bot's own worktree.
pub const REASK: &[(&str, &str)] = &[
    ("erase", "Erase the simulator"),
    ("location", "Change the simulator's location"),
    ("privacy", "Change the simulator's privacy settings"),
    ("signin", "Sign in on the simulator"),
    ("install-other", "Install an app from outside its worktree"),
    ("launch-other", "Open an app it didn't build, like Settings"),
];

pub fn reasks(action: &str) -> bool {
    REASK.iter().any(|(key, _)| *key == action)
}

/// A simulator step a bot wants to take, for [`gate`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub fox: String,
    pub task: Option<String>,
    pub project: Option<String>,
    /// `use` for an ordinary step (boot, tap, type, screenshot, install from its worktree…),
    /// or a [`REASK`] key.
    pub action: String,
    pub device: String,
    pub udid: String,
    /// What a re-asked step is about: "Install /tmp/Other.app".
    pub detail: String,
    /// The bot's reason, shown on the card.
    pub why: String,
}

/// What [`gate`] decided.
#[derive(Clone, Debug, PartialEq)]
pub enum Gate {
    /// Go ahead; `approval` is the grant it used.
    Go { approval: Option<u32> },
    Waiting(Box<Approval>),
    Refused(String),
}

/// Whether approved item `item` lets `request` go: a task grant covers every ordinary step in
/// its task, never a re-asked one; a once grant covers one step, of its own action. An answer
/// with no scope recorded (approved from Needs you, whose button says "Allow for this task")
/// is a task grant for an ordinary step and a once grant for a re-asked one.
/// An ask's detail as it is stored: only characters that read as themselves (letters, digits,
/// printable ASCII and spaces), at most 300 characters. Anything else could make it read as
/// something it isn't: control, format and direction-changing characters, line separators.
fn clean_detail(text: &str) -> String {
    let shown = |c: char| c.is_alphanumeric() || c.is_ascii_graphic() || c == ' ';
    text.chars().filter(|c| shown(*c)).take(300).collect()
}

pub fn grants(item: &Approval, request: &Request) -> bool {
    let Some(ask) = item.simulator.as_ref() else { return false };
    if item.kind != Kind::Simulator || item.status != Status::Approved || ask.fox != request.fox || item.task != request.task {
        return false;
    }
    let scope = ask.scope.unwrap_or(if reasks(&ask.action) { Scope::Once } else { Scope::Task });
    match scope {
        Scope::Task => !reasks(&request.action) && !reasks(&ask.action),
        // A re-asked action is approved for exactly what it named: this app, this link.
        Scope::Once => !ask.used && ask.action == request.action && (!reasks(&ask.action) || ask.detail == clean_detail(&request.detail)),
    }
}

/// Decides one simulator step of `request.fox`. Your own sessions (`GOD`) go ahead. A bot's
/// first step in a task asks you (one approval, "Allow for this task" or "Allow once"); a
/// re-asked action asks every time. Without a grant it files an approval (or points at the one
/// waiting); one you declined in the last day is refused rather than asked again.
pub fn gate(company: &Path, request: &Request) -> Result<Gate, String> {
    if request.fox == crate::fox::GOD {
        return Ok(Gate::Go { approval: None });
    }
    // A re-ask is approved for exactly the app or link it names, so that name must be shown
    // whole: refused when it couldn't be.
    if reasks(&request.action) && clean_detail(&request.detail) != request.detail {
        return Ok(Gate::Refused("That app or link is too long, or has control characters, to show for approval.".into()));
    }
    let now = crate::time::now_secs();
    let mine: Vec<Approval> = approval::list(company)
        .into_iter()
        .filter(|item| item.kind == Kind::Simulator && item.task == request.task)
        .filter(|item| item.simulator.as_ref().is_some_and(|ask| ask.fox == request.fox))
        .collect();
    if let Some(item) = mine.iter().rev().find(|item| grants(item, request)) {
        let once = item.simulator.as_ref().and_then(|ask| ask.scope).unwrap_or(Scope::Task) == Scope::Once
            || item.simulator.as_ref().is_some_and(|ask| reasks(&ask.action));
        if once {
            approval::mark_simulator_used(item)?;
        }
        return Ok(Gate::Go { approval: Some(item.n) });
    }
    let detail = clean_detail(&request.detail);
    let action_of = |item: &Approval| item.simulator.as_ref().map(|ask| ask.action.clone()).unwrap_or_default();
    // The same ask: one waiting for exactly this app or link.
    let same = |item: &Approval| {
        let action = action_of(item);
        let asked = item.simulator.as_ref().map(|ask| ask.detail.as_str()).unwrap_or_default();
        if reasks(&request.action) { action == request.action && asked == detail } else { !reasks(&action) }
    };
    // A decline holds for the whole action, whatever app or link the next try names, so a bot
    // can't ask again by naming another one.
    let same_kind = |item: &Approval| {
        let action = action_of(item);
        if reasks(&request.action) { action == request.action } else { !reasks(&action) }
    };
    if let Some(item) = mine.iter().rev().find(|item| item.waiting(now) && same(item)) {
        return Ok(Gate::Waiting(Box::new(item.clone())));
    }
    let since = now.saturating_sub(crate::browser::DECLINED_SECS);
    let declined = mine.iter().rev().find(|item| {
        matches!(item.status, Status::Declined | Status::ChangesRequested)
            && same_kind(item)
            && item.decided_at.as_deref().and_then(crate::time::parse_rfc3339).is_some_and(|at| at >= since)
    });
    if let Some(item) = declined {
        return Ok(Gate::Refused(format!("The user didn't allow the simulator in approval #{}.", item.n)));
    }
    let device = if request.device.is_empty() { "a".to_string() } else { format!("the {}", request.device) };
    let title = match REASK.iter().find(|(key, _)| *key == request.action) {
        Some((_, words)) => words.to_string(),
        None => format!("Use {device} simulator"),
    };
    let made = approval::create(
        company,
        &NewApproval {
            kind: Kind::Simulator,
            title,
            summary: clean_detail(if request.detail.is_empty() { &request.why } else { &request.detail }),
            on_approval: "The bot drives the simulator. Take over any time from its Mobile tab.".into(),
            requested_by: request.fox.clone(),
            project: request.project.clone(),
            task: request.task.clone(),
            simulator: Some(SimulatorAsk {
                fox: request.fox.clone(),
                device: request.device.clone(),
                udid: request.udid.clone(),
                action: request.action.clone(),
                detail: clean_detail(&request.detail),
                why: clean_detail(&request.why),
                scope: None,
                used: false,
            }),
            ..NewApproval::default()
        },
    )?;
    Ok(Gate::Waiting(Box::new(made)))
}

/// Whether `app` is inside `worktree`, after resolving links and `..` in both: a bot installs
/// from its own worktree without asking again.
pub fn inside(worktree: &Path, app: &Path) -> bool {
    match (std::fs::canonicalize(worktree), std::fs::canonicalize(app)) {
        (Ok(worktree), Ok(app)) => app.starts_with(worktree),
        _ => false,
    }
}

/// Who drives a Mobile tab: you, a bot, or you after taking it over from a bot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Control {
    #[default]
    You,
    Bot(String),
    TakenOver(String),
}

/// What a bot is told when you have taken the simulator over.
pub fn took_over(name: &str) -> String {
    format!("The user took over the simulator from {name}. Wait until they give it back, then run the step again.")
}

impl Control {
    /// A bot's step starts: it drives, unless you took over from it.
    pub fn bot_step(&mut self, name: &str) -> Result<(), String> {
        match self {
            Self::TakenOver(bot) => Err(took_over(bot)),
            _ => {
                *self = Self::Bot(name.to_string());
                Ok(())
            },
        }
    }

    pub fn take_over(&mut self) {
        if let Self::Bot(bot) = self {
            *self = Self::TakenOver(std::mem::take(bot));
        }
    }

    pub fn give_back(&mut self) {
        if let Self::TakenOver(bot) = self {
            *self = Self::Bot(std::mem::take(bot));
        }
    }

    /// Your mouse and keyboard reach the device.
    pub fn yours(&self) -> bool {
        !matches!(self, Self::Bot(_))
    }

    /// The bot it is about, driving or taken over from.
    pub fn bot(&self) -> Option<&str> {
        match self {
            Self::You => None,
            Self::Bot(bot) | Self::TakenOver(bot) => Some(bot),
        }
    }
}

/// Where on the picture `shown` device point `point` is: [`to_device`] the other way, for the
/// tag at a bot's last touch.
pub fn from_device(point: (f32, f32), shown: Rect, screen: Screen, turned: Orientation) -> (f32, f32) {
    let (pu, pv) = (point.0 / screen.width.max(1.0), point.1 / screen.height.max(1.0));
    let (u, v) = match turned {
        Orientation::Portrait => (pu, pv),
        Orientation::Right => (1.0 - pv, pu),
        Orientation::UpsideDown => (1.0 - pu, 1.0 - pv),
        Orientation::Left => (pv, 1.0 - pu),
    };
    (shown.x + u * shown.width, shown.y + v * shown.height)
}

/// The accessibility label `idb ui describe-point --json` gives for what is under a point.
pub fn parse_described_label(json: &str) -> Option<String> {
    let value: Value = serde_json::from_str(json).ok()?;
    ["AXLabel", "AXValue", "title"]
        .iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty()).map(String::from))
}

/// Something running that stops when asked or dropped: a log stream, a recording.
pub trait Running: Send {
    fn stop(&mut self);
}

/// How a Mobile tab and `loomfox simulator` reach the simulator.
pub trait Backend: Send + Sync {
    fn devices(&self) -> Result<Vec<Device>, String>;
    /// Xcode's version, for the device list: "26.4".
    fn xcode(&self) -> Option<String>;
    /// Android virtual devices, when the Android emulator is installed.
    fn avds(&self) -> Vec<String>;
    /// `idb` is installed, so the tab can tap and type.
    fn has_idb(&self) -> bool;
    fn boot(&self, udid: &str) -> Result<(), String>;
    fn shutdown(&self, udid: &str) -> Result<(), String>;
    /// The screen, as PNG bytes.
    fn screenshot(&self, udid: &str) -> Result<Vec<u8>, String>;
    /// Dark appearance is on (None when the runtime doesn't say).
    fn dark(&self, udid: &str) -> Option<bool>;
    fn set_dark(&self, udid: &str, dark: bool) -> Result<(), String>;
    fn open_url(&self, udid: &str, url: &str) -> Result<(), String>;
    /// The screen in points, from idb.
    fn screen(&self, udid: &str) -> Option<Screen>;
    fn input(&self, udid: &str, input: &Input) -> Result<(), String>;
    /// What is under a device point, in words (its accessibility label), from idb.
    fn describe_point(&self, udid: &str, point: (f32, f32)) -> Option<String>;
    /// Turns the device a quarter clockwise.
    fn rotate(&self, udid: &str) -> Result<(), String>;
    /// Records the screen to `path` until stopped.
    fn record(&self, udid: &str, path: &Path) -> Result<Box<dyn Running>, String>;
    /// Streams `process`'s log lines to `line` until stopped.
    fn logs(&self, udid: &str, process: &str, line: Box<dyn Fn(String) + Send>) -> Result<Box<dyn Running>, String>;
    /// Builds `project` for the device into `derived`, and returns the `.app`.
    fn build(&self, project: &IosProject, udid: &str, derived: &Path) -> Result<PathBuf, String>;
    fn app_info(&self, app: &Path) -> Result<AppInfo, String>;
    fn install(&self, udid: &str, app: &Path) -> Result<(), String>;
    fn launch(&self, udid: &str, bundle_id: &str) -> Result<(), String>;
}

/// The first `name` on `path` (a PATH value) that can run.
fn find_on(path: &str, name: &str) -> Option<PathBuf> {
    path.split(crate::platform::PATH_SEPARATOR)
        .filter(|dir| !dir.is_empty() && Path::new(dir).is_absolute())
        .flat_map(|dir| crate::platform::executable_names(name).into_iter().map(move |name| Path::new(dir).join(name)))
        .find(|candidate| crate::platform::is_executable(candidate))
}

/// The real simulator: `xcrun simctl`, `idb` and the Android `emulator`, found on the PATH it
/// is given (the user's login shell's: an app opened from the Dock has a short one).
pub struct Xcrun {
    idb: Option<PathBuf>,
    emulator: Option<PathBuf>,
}

impl Xcrun {
    pub fn new(path: &str) -> Self {
        let home = crate::platform::home().map(PathBuf::from);
        let emulator = find_on(path, "emulator")
            .or_else(|| {
                std::env::var_os("ANDROID_HOME").map(PathBuf::from).map(|sdk| sdk.join("emulator").join("emulator"))
            })
            .or_else(|| home.map(|home| home.join("Library/Android/sdk/emulator/emulator")))
            .filter(|path| crate::platform::is_executable(path));
        Self { idb: find_on(path, "idb"), emulator }
    }

    fn simctl(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        run(crate::platform::command("xcrun").arg("simctl").args(args))
    }

    fn idb(&self, args: &[String]) -> Result<Vec<u8>, String> {
        let idb = self.idb.as_ref().ok_or(IDB_MISSING)?;
        run(crate::platform::command(idb).args(args))
    }
}

/// What a tab and a bot are told when idb isn't installed.
pub const IDB_MISSING: &str = "Install idb to tap and type: brew install facebook/fb/idb-companion && pipx install fb-idb";

fn run(command: &mut std::process::Command) -> Result<Vec<u8>, String> {
    let output = command.stdin(Stdio::null()).output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if error.is_empty() { format!("exited with {}", output.status) } else { error })
    }
}

/// A child process that ends when stopped: with SIGINT first when `interrupt` (simctl's
/// recordVideo finishes its file only then), else killed.
struct Process {
    child: Option<Child>,
    // Windows has no SIGINT: there the child is always killed.
    #[cfg_attr(not(unix), allow(dead_code))]
    interrupt: bool,
}

impl Running for Process {
    fn stop(&mut self) {
        let Some(mut child) = self.child.take() else { return };
        #[cfg(unix)]
        if self.interrupt {
            // SAFETY: kill(2) on our own child's pid; it may have exited, which only fails.
            unsafe {
                libc::kill(child.id() as libc::pid_t, libc::SIGINT);
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                if let Ok(Some(_)) = child.try_wait() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Backend for Xcrun {
    fn devices(&self) -> Result<Vec<Device>, String> {
        let json = self.simctl(&["list", "devices", "available", "-j"])?;
        Ok(parse_devices(&String::from_utf8_lossy(&json)))
    }

    fn xcode(&self) -> Option<String> {
        let out = run(crate::platform::command("xcodebuild").arg("-version")).ok()?;
        parse_xcode_version(&String::from_utf8_lossy(&out))
    }

    fn avds(&self) -> Vec<String> {
        let Some(emulator) = &self.emulator else { return Vec::new() };
        run(crate::platform::command(emulator).arg("-list-avds"))
            .map(|out| parse_avds(&String::from_utf8_lossy(&out)))
            .unwrap_or_default()
    }

    fn has_idb(&self) -> bool {
        self.idb.is_some()
    }

    fn boot(&self, udid: &str) -> Result<(), String> {
        self.simctl(&["bootstatus", udid, "-b"]).map(|_| ())
    }

    fn shutdown(&self, udid: &str) -> Result<(), String> {
        self.simctl(&["shutdown", udid]).map(|_| ())
    }

    fn screenshot(&self, udid: &str) -> Result<Vec<u8>, String> {
        // simctl's `-` (stdout) target is taken as a file name in the working directory, so it
        // writes to a temp file and reads that back.
        let file = tempfile::Builder::new().prefix("loomfox-sim-").suffix(".png").tempfile().map_err(|error| error.to_string())?;
        let target = file.path().to_string_lossy().to_string();
        self.simctl(&["io", udid, "screenshot", "--type=png", &target])?;
        std::fs::read(file.path()).map_err(|error| error.to_string())
    }

    fn dark(&self, udid: &str) -> Option<bool> {
        let out = self.simctl(&["ui", udid, "appearance"]).ok()?;
        match String::from_utf8_lossy(&out).trim() {
            "dark" => Some(true),
            "light" => Some(false),
            _ => None,
        }
    }

    fn set_dark(&self, udid: &str, dark: bool) -> Result<(), String> {
        self.simctl(&["ui", udid, "appearance", if dark { "dark" } else { "light" }]).map(|_| ())
    }

    fn open_url(&self, udid: &str, url: &str) -> Result<(), String> {
        self.simctl(&["openurl", udid, url]).map(|_| ())
    }

    fn screen(&self, udid: &str) -> Option<Screen> {
        let out = self.idb(&["describe".into(), "--json".into(), "--udid".into(), udid.into()]).ok()?;
        parse_idb_describe(&String::from_utf8_lossy(&out))
    }

    fn input(&self, udid: &str, input: &Input) -> Result<(), String> {
        self.idb(&idb_args(udid, input)).map(|_| ())
    }

    fn describe_point(&self, udid: &str, point: (f32, f32)) -> Option<String> {
        let (x, y) = (format!("{}", point.0.round() as i64), format!("{}", point.1.round() as i64));
        let out = self.idb(&["ui".into(), "describe-point".into(), "--json".into(), "--udid".into(), udid.into(), x, y]).ok()?;
        parse_described_label(&String::from_utf8_lossy(&out))
    }

    fn rotate(&self, udid: &str) -> Result<(), String> {
        // Neither simctl nor idb turns a device: the Simulator app's Device › Rotate Right does,
        // for the device it shows. It needs Loomfox allowed under Accessibility.
        run(crate::platform::command("open").args(["-g", "-a", "Simulator", "--args", "-CurrentDeviceUDID", udid]))?;
        let script = r#"tell application "System Events" to tell process "Simulator" to click menu item "Rotate Right" of menu "Device" of menu bar 1"#;
        run(crate::platform::command("osascript").args(["-e", script])).map(|_| ()).map_err(|error| {
            if error.contains("assistive") || error.contains("not allowed") || error.contains("1002") {
                "Rotate goes through the Simulator app: allow Loomfox in System Settings › Privacy & Security › Accessibility.".into()
            } else {
                error
            }
        })
    }

    fn record(&self, udid: &str, path: &Path) -> Result<Box<dyn Running>, String> {
        let child = crate::platform::command("xcrun")
            .args(["simctl", "io", udid, "recordVideo", "--codec=h264", "--force"])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;
        Ok(Box::new(Process { child: Some(child), interrupt: true }))
    }

    fn logs(&self, udid: &str, process: &str, line: Box<dyn Fn(String) + Send>) -> Result<Box<dyn Running>, String> {
        let predicate = format!("process == \"{}\"", process.replace(['"', '\\'], ""));
        let mut child = crate::platform::command("xcrun")
            .args(["simctl", "spawn", udid, "log", "stream", "--style", "compact", "--level", "info", "--predicate", &predicate])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;
        let stdout = child.stdout.take().ok_or("No log output.")?;
        std::thread::Builder::new()
            .name("sim-logs".into())
            .spawn(move || {
                for text in BufReader::new(stdout).lines().map_while(Result::ok) {
                    line(text);
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Box::new(Process { child: Some(child), interrupt: false }))
    }

    fn build(&self, project: &IosProject, udid: &str, derived: &Path) -> Result<PathBuf, String> {
        let flag = if project.workspace { "-workspace" } else { "-project" };
        let list = run(crate::platform::command("xcodebuild").arg("-list").arg("-json").arg(flag).arg(&project.path))?;
        let scheme = pick_scheme(&String::from_utf8_lossy(&list)).ok_or("The Xcode project has no scheme to build.")?;
        run(crate::platform::command("xcodebuild")
            .arg(flag)
            .arg(&project.path)
            .args(["-scheme", &scheme, "-configuration", "Debug", "-destination", &format!("id={udid}"), "-derivedDataPath"])
            .arg(derived)
            .arg("build"))
        .map_err(|error| {
            // xcodebuild's last lines say what failed.
            let tail: Vec<&str> = error.lines().rev().take(3).collect();
            format!("The build failed: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" "))
        })?;
        built_app(&derived.join("Build/Products/Debug-iphonesimulator")).ok_or_else(|| "The build made no app.".into())
    }

    fn app_info(&self, app: &Path) -> Result<AppInfo, String> {
        let out = run(crate::platform::command("plutil").args(["-convert", "json", "-o", "-"]).arg(app.join("Info.plist")))?;
        parse_app_info(&String::from_utf8_lossy(&out)).ok_or_else(|| "The app's Info.plist has no bundle id.".into())
    }

    fn install(&self, udid: &str, app: &Path) -> Result<(), String> {
        self.simctl(&["install", udid, &app.to_string_lossy()]).map(|_| ())
    }

    fn launch(&self, udid: &str, bundle_id: &str) -> Result<(), String> {
        self.simctl(&["launch", "--terminate-running-process", udid, bundle_id]).map(|_| ())
    }
}

/// A backend for tests: devices and screens it is given, and a record of everything asked.
#[derive(Default)]
pub struct Fake {
    pub devices: Vec<Device>,
    pub avds: Vec<String>,
    pub idb: bool,
    pub screen: Option<Screen>,
    pub log_lines: Vec<String>,
    /// The screen, as PNG bytes.
    pub frame: Option<Vec<u8>>,
    /// What `describe_point` says is under any point.
    pub label: Option<String>,
    /// What was asked, in order: "boot A", "input A Tap…".
    pub calls: std::sync::Mutex<Vec<String>>,
}

impl Fake {
    fn note(&self, call: String) {
        self.calls.lock().unwrap_or_else(|poison| poison.into_inner()).push(call);
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap_or_else(|poison| poison.into_inner()).clone()
    }
}

struct Stopped;

impl Running for Stopped {
    fn stop(&mut self) {}
}

impl Backend for Fake {
    fn devices(&self) -> Result<Vec<Device>, String> {
        Ok(self.devices.clone())
    }

    fn xcode(&self) -> Option<String> {
        Some("26.4".into())
    }

    fn avds(&self) -> Vec<String> {
        self.avds.clone()
    }

    fn has_idb(&self) -> bool {
        self.idb
    }

    fn boot(&self, udid: &str) -> Result<(), String> {
        self.note(format!("boot {udid}"));
        Ok(())
    }

    fn shutdown(&self, udid: &str) -> Result<(), String> {
        self.note(format!("shutdown {udid}"));
        Ok(())
    }

    fn screenshot(&self, udid: &str) -> Result<Vec<u8>, String> {
        self.note(format!("screenshot {udid}"));
        self.frame.clone().ok_or_else(|| "no screen in tests".into())
    }

    fn dark(&self, _udid: &str) -> Option<bool> {
        Some(false)
    }

    fn set_dark(&self, udid: &str, dark: bool) -> Result<(), String> {
        self.note(format!("dark {udid} {dark}"));
        Ok(())
    }

    fn open_url(&self, udid: &str, url: &str) -> Result<(), String> {
        self.note(format!("openurl {udid} {url}"));
        Ok(())
    }

    fn screen(&self, _udid: &str) -> Option<Screen> {
        self.screen
    }

    fn input(&self, udid: &str, input: &Input) -> Result<(), String> {
        if !self.idb {
            return Err(IDB_MISSING.into());
        }
        self.note(format!("input {udid} {input:?}"));
        Ok(())
    }

    fn describe_point(&self, _udid: &str, _point: (f32, f32)) -> Option<String> {
        self.label.clone()
    }

    fn rotate(&self, udid: &str) -> Result<(), String> {
        self.note(format!("rotate {udid}"));
        Ok(())
    }

    fn record(&self, udid: &str, path: &Path) -> Result<Box<dyn Running>, String> {
        self.note(format!("record {udid} {}", path.display()));
        Ok(Box::new(Stopped))
    }

    fn logs(&self, udid: &str, process: &str, line: Box<dyn Fn(String) + Send>) -> Result<Box<dyn Running>, String> {
        self.note(format!("logs {udid} {process}"));
        for text in &self.log_lines {
            line(text.clone());
        }
        Ok(Box::new(Stopped))
    }

    fn build(&self, project: &IosProject, udid: &str, derived: &Path) -> Result<PathBuf, String> {
        self.note(format!("build {} {udid}", project.path.display()));
        Ok(derived.join("App.app"))
    }

    fn app_info(&self, _app: &Path) -> Result<AppInfo, String> {
        Ok(AppInfo { bundle_id: "com.example.app".into(), name: "Example".into(), version: "1.0".into(), executable: "Example".into() })
    }

    fn install(&self, udid: &str, app: &Path) -> Result<(), String> {
        self.note(format!("install {udid} {}", app.display()));
        Ok(())
    }

    fn launch(&self, udid: &str, bundle_id: &str) -> Result<(), String> {
        self.note(format!("launch {udid} {bundle_id}"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_simctl_devices() {
        let json = r#"{"devices":{
            "com.apple.CoreSimulator.SimRuntime.iOS-17-5":[{"udid":"A","name":"iPhone 15 Pro","state":"Booted","isAvailable":true}],
            "com.apple.CoreSimulator.SimRuntime.iOS-18-6":[
                {"udid":"B","name":"iPhone 16 Pro","state":"Shutdown","isAvailable":true},
                {"udid":"C","name":"iPad Air","state":"Shutdown","isAvailable":false}]}}"#;
        let devices = parse_devices(json);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0], Device { udid: "A".into(), name: "iPhone 15 Pro".into(), runtime: "iOS 17.5".into(), booted: true });
        assert_eq!(devices[1].runtime, "iOS 18.6");
        assert!(parse_devices("not json").is_empty());
        assert!(parse_devices(r#"{"devices":{}}"#).is_empty());
    }

    #[test]
    fn reads_xcode_and_android_lists() {
        assert_eq!(parse_xcode_version("Xcode 26.4\nBuild version 17E192\n").as_deref(), Some("26.4"));
        assert_eq!(parse_xcode_version("xcode-select: error"), None);
        assert_eq!(parse_avds("Medium_Phone_API_36.1\nPixel_9\n"), ["Medium_Phone_API_36.1", "Pixel_9"]);
        assert!(parse_avds("INFO    | Storing crashdata in: /tmp\n\n").is_empty());
    }

    #[test]
    fn reads_the_screen_idb_describes() {
        let json = r#"{"screen_dimensions":{"width":1179,"height":2556,"density":3.0,"width_points":393,"height_points":852}}"#;
        assert_eq!(parse_idb_describe(json), Some(Screen { width: 393.0, height: 852.0, scale: 3.0 }));
        let pixels_only = r#"{"screen_dimensions":{"width":750,"height":1334,"density":2.0}}"#;
        assert_eq!(parse_idb_describe(pixels_only), Some(Screen { width: 375.0, height: 667.0, scale: 2.0 }));
        assert_eq!(parse_idb_describe("{}"), None);
        assert_eq!(guess_screen("iPhone 16 Pro", (2556.0, 1179.0)), Screen { width: 393.0, height: 852.0, scale: 3.0 });
        assert_eq!(guess_screen("iPhone SE (3rd generation)", (750.0, 1334.0)).scale, 2.0);
    }

    #[test]
    fn fits_the_screen_inside_the_stage() {
        // A tall picture in a square area: full height, centered across.
        let fit = fit_contain(Rect { x: 10.0, y: 20.0, width: 400.0, height: 400.0 }, (100.0, 200.0));
        assert_eq!(fit, Rect { x: 110.0, y: 20.0, width: 200.0, height: 400.0 });
        assert_eq!(fit_contain(Rect { x: 0.0, y: 0.0, width: 10.0, height: 10.0 }, (0.0, 5.0)).width, 0.0);
    }

    #[test]
    fn maps_a_click_on_the_stage_to_device_points() {
        let screen = Screen { width: 393.0, height: 852.0, scale: 3.0 };
        let upright = Rect { x: 100.0, y: 50.0, width: 196.5, height: 426.0 };
        // The middle is the middle; the corners are the corners.
        assert_eq!(to_device((198.25, 263.0), upright, screen, Orientation::Portrait), Some((196.5, 426.0)));
        assert_eq!(to_device((100.0, 50.0), upright, screen, Orientation::Portrait), Some((0.0, 0.0)));
        assert_eq!(to_device((296.5, 476.0), upright, screen, Orientation::Portrait), Some((393.0, 852.0)));
        // Half-size picture: a stage point is two device points.
        assert_eq!(to_device((110.0, 60.0), upright, screen, Orientation::Portrait), Some((20.0, 20.0)));
        assert_eq!(to_device((99.0, 60.0), upright, screen, Orientation::Portrait), None, "left of the picture");
        assert_eq!(to_device((150.0, 477.0), upright, screen, Orientation::Portrait), None, "below it");
    }

    #[test]
    fn maps_points_on_a_turned_screen_back_to_upright() {
        let screen = Screen { width: 400.0, height: 800.0, scale: 2.0 };
        let wide = Rect { x: 0.0, y: 0.0, width: 800.0, height: 400.0 };
        let tall = Rect { x: 0.0, y: 0.0, width: 400.0, height: 800.0 };
        // Turned right: the screen's top edge is on the picture's right side, its top left
        // corner at the picture's top right.
        assert_eq!(to_device((800.0, 0.0), wide, screen, Orientation::Right), Some((0.0, 0.0)));
        assert_eq!(to_device((0.0, 0.0), wide, screen, Orientation::Right), Some((0.0, 800.0)));
        assert_eq!(to_device((800.0, 100.0), wide, screen, Orientation::Right), Some((100.0, 0.0)));
        // Turned left: the top edge is on the left side, its top left corner bottom left.
        assert_eq!(to_device((0.0, 400.0), wide, screen, Orientation::Left), Some((0.0, 0.0)));
        assert_eq!(to_device((800.0, 400.0), wide, screen, Orientation::Left), Some((0.0, 800.0)));
        assert_eq!(to_device((0.0, 300.0), wide, screen, Orientation::Left), Some((100.0, 0.0)));
        // Upside down: everything flips.
        assert_eq!(to_device((400.0, 800.0), tall, screen, Orientation::UpsideDown), Some((0.0, 0.0)));
        assert_eq!(to_device((300.0, 700.0), tall, screen, Orientation::UpsideDown), Some((100.0, 100.0)));
        // Four turns right is upright again.
        let mut turned = Orientation::Portrait;
        for _ in 0..4 {
            turned = turned.turned_right();
        }
        assert_eq!(turned, Orientation::Portrait);
    }

    #[test]
    fn the_pictures_shape_says_whether_it_is_turned() {
        assert_eq!(picture_turn((1179.0, 2556.0), Orientation::Portrait), Orientation::Portrait);
        assert_eq!(picture_turn((2556.0, 1179.0), Orientation::Left), Orientation::Left);
        // The app turned itself sideways: Right until the user says otherwise.
        assert_eq!(picture_turn((2556.0, 1179.0), Orientation::Portrait), Orientation::Right);
        // An app that stays upright after a turn.
        assert_eq!(picture_turn((1179.0, 2556.0), Orientation::Right), Orientation::Portrait);
        assert_eq!(picture_turn((1179.0, 2556.0), Orientation::UpsideDown), Orientation::UpsideDown);
    }

    #[test]
    fn builds_idb_commands() {
        assert_eq!(idb_args("U", &Input::Tap { x: 196.4, y: 425.6 }), ["ui", "tap", "--udid", "U", "196", "426"]);
        assert_eq!(
            idb_args("U", &Input::Swipe { from: (10.0, 700.0), to: (10.0, 100.0), secs: 0.3 }),
            ["ui", "swipe", "--udid", "U", "10", "700", "10", "100", "--duration", "0.30"]
        );
        assert_eq!(idb_args("U", &Input::Text("-x hi".into())), ["ui", "text", "--udid", "U", "--", "-x hi"]);
        assert_eq!(idb_args("U", &Input::Key(40)), ["ui", "key", "--udid", "U", "40"]);
        assert_eq!(idb_args("U", &Input::Button(Button::Home)), ["ui", "button", "--udid", "U", "HOME"]);
        assert_eq!(Button::parse("Side button"), Some(Button::SideButton));
        assert_eq!(Button::parse("volume"), None);
        assert_eq!(key_code("enter"), Some(40));
        assert_eq!(key_code("a"), None);
    }

    #[test]
    fn reads_log_stream_lines() {
        let line = "2026-12-14 10:41:07.123 Df KitsuneBooking[4121:1a2b] [com.kitsune:app] KitsuneBooking launched · pid 4121";
        assert_eq!(
            parse_log_line(line),
            Some(LogLine { time: "10:41:07".into(), text: "KitsuneBooking launched · pid 4121".into(), level: Level::Info })
        );
        let error = "2026-12-14 10:41:09.000 E  KitsuneBooking[4121:1a2b] Slot fetch failed";
        assert_eq!(parse_log_line(error).map(|line| (line.level, line.text)), Some((Level::Error, "Slot fetch failed".into())));
        let warning = "2026-12-14 10:41:23.500 I  KitsuneBooking[4121:1a2b] [com.kitsune:form] Warning: email still empty";
        assert_eq!(parse_log_line(warning).map(|line| line.level), Some(Level::Warning));
        assert_eq!(parse_log_line("Filtering the log data using \"process == \\\"X\\\"\""), None);
        assert_eq!(parse_log_line("Timestamp               Ty Process[PID:TID]"), None);
    }

    #[test]
    fn finds_an_xcode_project_to_run() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find_ios_project(dir.path()), None);
        std::fs::create_dir_all(dir.path().join("node_modules/x/X.xcodeproj")).unwrap();
        assert_eq!(find_ios_project(dir.path()), None, "never inside node_modules");
        std::fs::create_dir_all(dir.path().join("ios/Kitsune.xcodeproj")).unwrap();
        std::fs::create_dir_all(dir.path().join("ios/Kitsune.xcworkspace")).unwrap();
        assert_eq!(find_ios_project(dir.path()), Some(IosProject { path: dir.path().join("ios/Kitsune.xcworkspace"), workspace: true }));
        std::fs::create_dir_all(dir.path().join("App.xcodeproj")).unwrap();
        assert_eq!(find_ios_project(dir.path()), Some(IosProject { path: dir.path().join("App.xcodeproj"), workspace: false }));
    }

    #[test]
    fn picks_a_scheme_and_reads_the_built_app() {
        let json = r#"{"project":{"name":"Kitsune","schemes":["KitsuneTests","Kitsune"],"targets":[]}}"#;
        assert_eq!(pick_scheme(json).as_deref(), Some("Kitsune"));
        let workspace = r#"{"workspace":{"name":"App","schemes":["Pods-App","AppTests","Booking"]}}"#;
        assert_eq!(pick_scheme(workspace).as_deref(), Some("Booking"));
        let info = r#"{"CFBundleIdentifier":"studio.kitsune.booking","CFBundleDisplayName":"Kitsune Booking","CFBundleShortVersionString":"0.4","CFBundleExecutable":"KitsuneBooking"}"#;
        assert_eq!(
            parse_app_info(info),
            Some(AppInfo { bundle_id: "studio.kitsune.booking".into(), name: "Kitsune Booking".into(), version: "0.4".into(), executable: "KitsuneBooking".into() })
        );
        assert_eq!(parse_app_info(r#"{"CFBundleName":"X"}"#), None);
    }

    #[test]
    fn the_fake_backend_refuses_input_without_idb() {
        let fake = Fake::default();
        assert_eq!(fake.input("U", &Input::Tap { x: 1.0, y: 1.0 }), Err(IDB_MISSING.into()));
        let fake = Fake { idb: true, ..Fake::default() };
        fake.input("U", &Input::Button(Button::Home)).unwrap();
        assert_eq!(fake.calls(), ["input U Button(Home)"]);
    }

    fn approve(company: &Path, n: u32, scope: Option<Scope>) {
        let item = approval::get(company, &n.to_string()).unwrap();
        if let Some(scope) = scope {
            approval::set_simulator_scope(&item, scope).unwrap();
        }
        approval::decide(company, &approval::get(company, &n.to_string()).unwrap(), Status::Approved, None, None).unwrap();
    }

    fn step(action: &str, task: &str) -> Request {
        Request {
            fox: "fern".into(),
            task: Some(task.into()),
            action: action.into(),
            device: "iPhone 16 Pro".into(),
            why: "Check the booking flow on a phone.".into(),
            ..Request::default()
        }
    }

    fn waiting(gate: Gate) -> u32 {
        match gate {
            Gate::Waiting(item) => item.n,
            other => panic!("expected an approval, got {other:?}"),
        }
    }

    #[test]
    fn allow_for_this_task_covers_the_task_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let n = waiting(gate(company, &step("use", "3")).unwrap());
        let item = approval::get(company, &n.to_string()).unwrap();
        assert_eq!((item.kind, item.title.as_str()), (Kind::Simulator, "Use the iPhone 16 Pro simulator"));
        assert_eq!(item.simulator.as_ref().map(|ask| ask.why.as_str()), Some("Check the booking flow on a phone."));
        // Asking again points at the same approval.
        assert_eq!(waiting(gate(company, &step("use", "3")).unwrap()), n);
        approve(company, n, Some(Scope::Task));
        for _ in 0..3 {
            assert_eq!(gate(company, &step("use", "3")).unwrap(), Gate::Go { approval: Some(n) });
        }
        // Another task asks again; so does every re-asked action in this one.
        assert_ne!(waiting(gate(company, &step("use", "4")).unwrap()), n);
        for (action, words) in REASK {
            let asked = waiting(gate(company, &step(action, "3")).unwrap());
            assert_eq!(approval::get(company, &asked.to_string()).unwrap().title, *words);
        }
        // Another bot has no grant.
        let rae = Request { fox: "rae".into(), ..step("use", "3") };
        assert!(matches!(gate(company, &rae).unwrap(), Gate::Waiting(_)));
    }

    #[test]
    fn allow_once_is_one_step_and_reasked_actions_ask_every_time() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let n = waiting(gate(company, &step("use", "3")).unwrap());
        approve(company, n, Some(Scope::Once));
        assert_eq!(gate(company, &step("use", "3")).unwrap(), Gate::Go { approval: Some(n) });
        let again = waiting(gate(company, &step("use", "3")).unwrap());
        assert_ne!(again, n, "a once grant is spent");
        // A re-asked action approved from Needs you (no scope) is still one step.
        let erase = waiting(gate(company, &step("erase", "3")).unwrap());
        approve(company, erase, None);
        assert_eq!(gate(company, &step("erase", "3")).unwrap(), Gate::Go { approval: Some(erase) });
        assert!(matches!(gate(company, &step("erase", "3")).unwrap(), Gate::Waiting(_)));
        // Even "for this task" on a re-asked action doesn't make it a task grant.
        let install = waiting(gate(company, &step("install-other", "3")).unwrap());
        approve(company, install, Some(Scope::Task));
        assert!(matches!(gate(company, &step("use", "3")).unwrap(), Gate::Waiting(_)));
        // A re-asked action is approved for exactly what it named.
        let open = |detail: &str| Request { detail: detail.into(), ..step("launch-other", "3") };
        let settings = waiting(gate(company, &open("Open com.apple.Preferences")).unwrap());
        let other = waiting(gate(company, &open("Open com.apple.mobilesafari")).unwrap());
        assert_ne!(other, settings, "a different app is its own ask, not the waiting one");
        approve(company, settings, None);
        assert!(matches!(gate(company, &open("Open com.apple.mobilesafari")).unwrap(), Gate::Waiting(_)));
        assert_eq!(gate(company, &open("Open com.apple.Preferences")).unwrap(), Gate::Go { approval: Some(settings) });
        // Declining one holds for every app it might name next, for a day.
        approval::decide(company, &approval::get(company, &other.to_string()).unwrap(), Status::Declined, None, None).unwrap();
        assert!(matches!(gate(company, &open("Open com.apple.Maps")).unwrap(), Gate::Refused(_)));
        // What can't be shown whole isn't asked for.
        let long = format!("Open https://example.com/{}", "a".repeat(400));
        assert!(matches!(gate(company, &open(&long)).unwrap(), Gate::Refused(_)));
        assert!(matches!(gate(company, &open("Open kitsune://book\u{202e}x")).unwrap(), Gate::Refused(_)));
        for hidden in ["\u{2028}", "\u{061c}", "\u{e000}", "\u{00ad}", "\t"] {
            assert!(matches!(gate(company, &open(&format!("Open kitsune://book{hidden}x"))).unwrap(), Gate::Refused(_)), "{hidden:?}");
        }
        let accented = Request { detail: "Install /Users/Mira/Café Apps/Kitsune.app".into(), ..step("install-other", "3") };
        assert!(matches!(gate(company, &accented).unwrap(), Gate::Waiting(_)), "letters with accents read as themselves");
    }

    #[test]
    fn a_declined_ask_is_refused_for_a_day_and_your_sessions_never_ask() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let n = waiting(gate(company, &step("use", "3")).unwrap());
        approval::decide(company, &approval::get(company, &n.to_string()).unwrap(), Status::Declined, None, None).unwrap();
        assert!(matches!(gate(company, &step("use", "3")).unwrap(), Gate::Refused(_)));
        let you = Request { fox: crate::fox::GOD.into(), ..step("erase", "3") };
        assert_eq!(gate(company, &you).unwrap(), Gate::Go { approval: None });
    }

    #[test]
    fn take_over_pauses_the_bot_until_given_back() {
        let mut control = Control::default();
        assert!(control.yours());
        control.bot_step("Fern").unwrap();
        assert_eq!(control, Control::Bot("Fern".into()));
        assert!(!control.yours(), "your input is paused while Fern drives");
        control.take_over();
        assert!(control.yours());
        assert_eq!(control.bot_step("Fern"), Err(took_over("Fern")));
        assert_eq!(control.bot(), Some("Fern"));
        control.give_back();
        assert_eq!(control, Control::Bot("Fern".into()));
        control.bot_step("Fern").unwrap();
        // Taking over from nobody does nothing.
        let mut idle = Control::You;
        idle.take_over();
        idle.give_back();
        assert_eq!(idle, Control::You);
    }

    #[test]
    fn installs_only_from_inside_the_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("work");
        std::fs::create_dir_all(worktree.join("build/App.app")).unwrap();
        std::fs::create_dir_all(dir.path().join("Other.app")).unwrap();
        assert!(inside(&worktree, &worktree.join("build/App.app")));
        assert!(!inside(&worktree, &worktree.join("../Other.app")), "`..` leaves the worktree");
        assert!(!inside(&worktree, &dir.path().join("Other.app")));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("Other.app"), worktree.join("Linked.app")).unwrap();
            assert!(!inside(&worktree, &worktree.join("Linked.app")), "a link out of the worktree");
        }
        assert!(!inside(&worktree, &worktree.join("missing.app")));
    }

    #[test]
    fn a_device_point_maps_back_onto_the_picture() {
        let screen = Screen { width: 400.0, height: 800.0, scale: 2.0 };
        let shown = Rect { x: 10.0, y: 20.0, width: 800.0, height: 400.0 };
        for turned in [Orientation::Right, Orientation::Left] {
            let at = from_device((100.0, 300.0), shown, screen, turned);
            assert_eq!(to_device(at, shown, screen, turned), Some((100.0, 300.0)));
        }
        let tall = Rect { x: 0.0, y: 0.0, width: 200.0, height: 400.0 };
        assert_eq!(from_device((200.0, 400.0), tall, screen, Orientation::Portrait), (100.0, 200.0));
        assert_eq!(parse_described_label(r#"{"AXLabel":"10:30","type":"Button"}"#).as_deref(), Some("10:30"));
        assert_eq!(parse_described_label(r#"{"AXLabel":"","AXValue":null}"#), None);
    }
}
