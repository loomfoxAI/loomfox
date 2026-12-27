//! What the app remembers about how things are shown: per company, the Projects section's fold,
//! the manual project order and the view options. It lives in the app's own folder, never in
//! the company folder (it is how this app shows a company, not part of the company).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// `LOOMFOX_STATE_DIR` if set; else `~/Library/Application Support/Loomfox`. Tests keep nothing,
/// and screenshot builds keep nothing unless given a folder, so checks never touch the user's.
pub fn state_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    if let Some(dir) = std::env::var_os("LOOMFOX_STATE_DIR").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if cfg!(feature = "screenshot") {
        return None;
    }
    loomfox_core::platform::state_dir()
}

/// Reads `name` from the state folder, else the default.
pub fn read<T: for<'de> Deserialize<'de> + Default>(name: &str) -> T {
    state_dir()
        .and_then(|dir| std::fs::read(dir.join(name)).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes `value` as `name` in the state folder (replaced whole, never half-written).
pub fn write<T: Serialize>(name: &str, value: &T) {
    let Some(dir) = state_dir() else { return };
    let Ok(bytes) = serde_json::to_vec_pretty(value) else { return };
    if let Err(error) =
        std::fs::create_dir_all(&dir).and_then(|_| loomfox_core::fs::write_atomic(&dir.join(name), &bytes))
    {
        eprintln!("loomfox: could not save {name}: {error}");
    }
}

const FILE: &str = "ui.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UiState {
    /// By company folder.
    #[serde(default)]
    pub companies: BTreeMap<String, CompanyUi>,
    /// How each row's tabs are split into panes, by the row's folder (one pane isn't kept).
    #[serde(default)]
    pub layouts: BTreeMap<String, crate::panes::Saved>,
    /// The session file of every terminal tab open, by its row's folder: the tabs you haven't
    /// closed, which an app that starts again shows, or starts again in place when the session
    /// host lost them.
    #[serde(default)]
    pub open_sessions: BTreeMap<String, Vec<String>>,
    /// Quick commands the user has seen and run, by project folder: each command whole, as
    /// [`crate::commands::Command::key`]. Kept here, not in the project, so a changed
    /// `commands.toml` can't approve itself.
    #[serde(default)]
    pub approved_commands: BTreeMap<String, std::collections::BTreeSet<String>>,
    /// First-run setup, once it has been finished or skipped. None: never; the full-window setup
    /// shows (or, for someone who used Loomfox before setup existed, the Finish setup card).
    #[serde(default)]
    pub setup: Option<SetupRecord>,
    /// View menu choices and File › Open Recent.
    #[serde(default)]
    pub view: AppView,
    /// Where the window was last left, to reopen it there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<crate::window_state::SavedWindow>,
    /// The user's own name and portrait, from setup's first step.
    #[serde(default, skip_serializing_if = "Profile::is_empty")]
    pub profile: Profile,
    /// Settings › Notifications.
    #[serde(default)]
    pub notifications: NotificationSettings,
    /// Worktrees (by folder) whose agents send no notifications: Mute Notifications on a row.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub muted: std::collections::BTreeSet<String>,
    /// Settings › Globes.
    #[serde(default, skip_serializing_if = "GlobePrefs::is_default")]
    pub globes: GlobePrefs,
    /// The one-time notice about securing the tailnet was put away (Settings › Computers &
    /// phones).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tailnet_notice_seen: bool,
}

/// Settings › Globes: when each globe was last opened here, and which one a launch opens. Kept
/// with the app, not in `globe.toml`: it is how this Mac uses the globes, and a globe folder can
/// be moved or synced to another Mac.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobePrefs {
    /// Seconds since the epoch, by account.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub opened: BTreeMap<String, u64>,
    pub launch: LaunchGlobe,
}

impl GlobePrefs {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Settings › Globes › When Loomfox opens.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LaunchGlobe {
    /// The globe used last.
    #[default]
    Last,
    /// Always this globe (by account), else the one used last.
    Always(String),
    /// The switcher opens over the rail at launch.
    Ask,
}

/// Settings › Notifications: where each type goes besides the bell (a toast, a macOS banner),
/// its sound, quiet hours, and the per-company and per-task overrides. Defaults are the
/// Settings board's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    pub enabled: bool,
    /// macOS banners for Needs you (the matrix's Needs you row).
    pub needs_input: bool,
    /// macOS banners for failures (the matrix's Failures row).
    pub task_complete: bool,
    pub terminal_bell: bool,
    /// Nothing for the tab you are looking at while the window is in front.
    pub suppress_focused: bool,
    /// The Needs-you count on the Dock. Stored under a new name: the old `dock_badge` counted
    /// unread worktrees and was off by default, so an older value says nothing about this one.
    #[serde(rename = "dock_needs_you")]
    pub dock_badge: bool,
    /// Nothing reaches the system's notifications until it is turned off again (the menu bar
    /// fox's Do Not Disturb, and Settings).
    pub do_not_disturb: bool,
    /// Sound: notices play their type's sound, at the system's volume.
    pub sound: bool,
    /// The sound for Needs you, Failures (a failed run) and Done (a finished turn).
    pub needs_you_sound: NoticeSound,
    pub failures_sound: NoticeSound,
    pub done_sound: NoticeSound,
    pub budgets_sound: NoticeSound,
    pub review_sound: NoticeSound,
    pub app_sound: NoticeSound,
    /// The matrix's Toast column, a row each.
    pub toast_needs_you: bool,
    pub toast_failures: bool,
    pub toast_budgets: bool,
    pub toast_review: bool,
    pub toast_done: bool,
    pub toast_app: bool,
    /// The matrix's macOS column for the rows that have no older switch.
    pub macos_budgets: bool,
    pub macos_review: bool,
    pub macos_done: bool,
    pub macos_app: bool,
    /// Quiet hours, every day: from and to as minutes after midnight.
    pub quiet_hours: bool,
    pub quiet_from: u16,
    pub quiet_to: u16,
    /// Needs you still comes through quiet hours and macOS Focus (Time Sensitive). Do Not
    /// Disturb holds it all the same.
    pub break_through: bool,
    /// Per company, by its folder: Default, Needs you only or Muted.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub companies: std::collections::BTreeMap<String, crate::notify::CompanyMode>,
    /// Per task ("Notify me"), by [`crate::notify::task_key`]; a task not here follows the
    /// matrix.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub tasks: std::collections::BTreeMap<String, crate::notify::TaskMode>,
    /// "Tell me when it's done": these tasks' next Done comes through, then the ask is gone.
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub tell_done: std::collections::BTreeSet<String>,
}

impl NotificationSettings {
    /// A level's row in the matrix: its toast and macOS switches.
    pub fn channels(&self, level: crate::notify::Level) -> crate::notify::Channels {
        use crate::notify::{Channels, Level};
        let (toast, macos) = match level {
            Level::NeedsYou => (self.toast_needs_you, self.needs_input),
            Level::Failed => (self.toast_failures, self.task_complete),
            Level::Paused => (self.toast_budgets, self.macos_budgets),
            Level::Review => (self.toast_review, self.macos_review),
            Level::Done => (self.toast_done, self.macos_done),
            Level::Info => (self.toast_app, self.macos_app),
        };
        Channels { toast, macos }
    }

    /// The matrix's switches for `level`: (toast, macOS).
    pub fn channels_mut(&mut self, level: crate::notify::Level) -> (&mut bool, &mut bool) {
        use crate::notify::Level;
        match level {
            Level::NeedsYou => (&mut self.toast_needs_you, &mut self.needs_input),
            Level::Failed => (&mut self.toast_failures, &mut self.task_complete),
            Level::Paused => (&mut self.toast_budgets, &mut self.macos_budgets),
            Level::Review => (&mut self.toast_review, &mut self.macos_review),
            Level::Done => (&mut self.toast_done, &mut self.macos_done),
            Level::Info => (&mut self.toast_app, &mut self.macos_app),
        }
    }

    /// A level's sound.
    pub fn sound_of(&self, level: crate::notify::Level) -> &NoticeSound {
        use crate::notify::Level;
        match level {
            Level::NeedsYou => &self.needs_you_sound,
            Level::Failed => &self.failures_sound,
            Level::Paused => &self.budgets_sound,
            Level::Review => &self.review_sound,
            Level::Done => &self.done_sound,
            Level::Info => &self.app_sound,
        }
    }

    pub fn sound_of_mut(&mut self, level: crate::notify::Level) -> &mut NoticeSound {
        use crate::notify::Level;
        match level {
            Level::NeedsYou => &mut self.needs_you_sound,
            Level::Failed => &mut self.failures_sound,
            Level::Paused => &mut self.budgets_sound,
            Level::Review => &mut self.review_sound,
            Level::Done => &mut self.done_sound,
            Level::Info => &mut self.app_sound,
        }
    }

    /// Whether quiet hours are on at `minute` (after local midnight).
    pub fn quiet_at(&self, minute: u16) -> bool {
        self.quiet_hours && crate::notify::in_quiet_hours(self.quiet_from, self.quiet_to, minute)
    }
}

/// A notification type's sound: none, one of the system's by the name Settings shows (see
/// [`crate::activity::system_sound`]), or a sound file of the user's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoticeSound {
    None,
    Named(String),
    File(std::path::PathBuf),
}

impl NoticeSound {
    pub fn named(name: &str) -> Self {
        Self::Named(name.to_string())
    }

    /// What the picker shows: the name, or the file's name.
    pub fn label(&self) -> String {
        match self {
            Self::None => "None".into(),
            Self::Named(name) => name.clone(),
            Self::File(path) => path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned()),
        }
    }
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            needs_input: true,
            task_complete: true,
            terminal_bell: false,
            suppress_focused: true,
            dock_badge: true,
            do_not_disturb: false,
            sound: true,
            needs_you_sound: NoticeSound::named("Chime"),
            failures_sound: NoticeSound::named("Bonk"),
            done_sound: NoticeSound::named("Pop"),
            budgets_sound: NoticeSound::named("Tink"),
            review_sound: NoticeSound::None,
            app_sound: NoticeSound::None,
            toast_needs_you: true,
            toast_failures: true,
            toast_budgets: true,
            toast_review: true,
            toast_done: true,
            toast_app: true,
            macos_budgets: true,
            macos_review: false,
            macos_done: false,
            macos_app: false,
            quiet_hours: false,
            quiet_from: 22 * 60,
            quiet_to: 8 * 60,
            break_through: true,
            companies: Default::default(),
            tasks: Default::default(),
            tell_done: Default::default(),
        }
    }
}

/// Who uses this app: shown where a label would otherwise say "You" (the top of the org chart,
/// the Code sidebar's own row, "reports to …").
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    /// The light that stands for them (never a fox: fox portraits are for workers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light: Option<crate::shell::atoms::lights::Light>,
}

impl Profile {
    pub fn is_empty(&self) -> bool {
        self.name.trim().is_empty() && self.light.is_none()
    }
}

/// What the View menu sets, and the recent projects File › Open Recent lists.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppView {
    pub sidebar: bool,
    pub files_panel: bool,
    pub status_bar: bool,
    /// The fox in the macOS menu bar (View › Show in Menu Bar).
    pub menu_bar_icon: bool,
    /// UI zoom: 1.0 is actual size.
    pub zoom: f32,
    /// Project folders, newest first.
    pub recent: Vec<String>,
    /// The globe the window shows, by account (`globes/{account}/`). None: the first one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub globe: Option<String>,
    /// The mode the window was last in, `companies` or `code` (the top nav's pick). Opening
    /// restores it; None until one is made, when the path chosen at setup decides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_mode: Option<String>,
    /// The company shown (its folder), the page open in Companies mode (`Page::key`) and the
    /// row selected in Code mode (its folder): where launch puts you back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_company: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_page: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_row: Option<String>,
    /// The width the user dragged a channel's thread panel to. None: [`THREAD_WIDTH`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_width: Option<f32>,
    /// A task page's panel (properties, description, sessions) beside its chat: ] or the
    /// header's panel button. Kept across tasks and launches; nothing else turns it off.
    pub task_panel: bool,
    /// The width the user dragged a task page's panel to, for every task and the next launch.
    /// None: [`TASK_PANEL_WIDTH`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_panel_width: Option<f32>,
    /// Settings › General › Language. Automatic follows the system's preferred languages.
    #[serde(skip_serializing_if = "crate::i18n::Language::is_automatic")]
    pub language: crate::i18n::Language,
}

impl Default for AppView {
    fn default() -> Self {
        Self {
            sidebar: true,
            files_panel: true,
            status_bar: true,
            menu_bar_icon: true,
            zoom: 1.0,
            recent: Vec::new(),
            globe: None,
            last_mode: None,
            last_company: None,
            last_page: None,
            last_row: None,
            thread_width: None,
            task_panel: true,
            task_panel_width: None,
            language: crate::i18n::Language::Automatic,
        }
    }
}

/// A task page's panel: its default width (double-click or Home resets to it), the least and
/// most it is dragged to, the narrowest the centre column gets beside it, and how far ←/→ move
/// its edge.
pub const TASK_PANEL_WIDTH: f32 = 320.0;
pub const TASK_PANEL_MIN: f32 = 280.0;
pub const TASK_PANEL_MAX: f32 = 560.0;
pub const TASK_CENTRE_MIN: f32 = 480.0;
pub const TASK_PANEL_STEP: f32 = 16.0;

/// Where a dragged task panel's width stopped, when it did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelLimit {
    Min,
    Max,
}

/// The panel's most in a chat-and-panel row `row` wide: [`TASK_PANEL_MAX`], less on a narrow
/// window so the centre keeps [`TASK_CENTRE_MIN`]; never under [`TASK_PANEL_MIN`]. Over the chat
/// (`over`, a row too narrow for both) it may take the row.
pub fn task_panel_max(row: f32, over: bool) -> f32 {
    let room = if over { row } else { row - TASK_CENTRE_MIN };
    room.clamp(TASK_PANEL_MIN, TASK_PANEL_MAX)
}

/// `width` kept between the least and the most [`task_panel_max`] allows, with the limit it hit.
/// A row not laid out yet (0) only applies the fixed limits.
pub fn clamp_task_panel_width(width: f32, row: f32, over: bool) -> (f32, Option<PanelLimit>) {
    let width = if width.is_finite() { width } else { TASK_PANEL_WIDTH };
    let max = if row > 0.0 { task_panel_max(row, over) } else { TASK_PANEL_MAX };
    if width <= TASK_PANEL_MIN {
        (TASK_PANEL_MIN, Some(PanelLimit::Min))
    } else if width >= max {
        (max, Some(if max <= TASK_PANEL_MIN { PanelLimit::Min } else { PanelLimit::Max }))
    } else {
        (width, None)
    }
}

/// The readout beside a dragged panel edge: "384 px", or "280 px · min" / "560 px · max" at a
/// limit.
pub fn panel_readout(width: f32, limit: Option<PanelLimit>) -> String {
    let px = width.round() as i32;
    match limit {
        Some(PanelLimit::Min) => format!("{px} px · min"),
        Some(PanelLimit::Max) => format!("{px} px · max"),
        None => format!("{px} px"),
    }
}

/// A channel's thread panel at its default width, and the least it is dragged to.
pub const THREAD_WIDTH: f32 = 400.0;
pub const THREAD_MIN_WIDTH: f32 = 360.0;
/// The most of the page a dragged thread panel takes; the channel keeps the rest.
const THREAD_MAX_SHARE: f32 = 0.6;

/// `width` kept between the least and 60% of `page` (the channel's page), so the channel is
/// never squeezed out. A page too narrow for the least keeps the least.
pub fn clamp_thread_width(width: f32, page: f32) -> f32 {
    if !width.is_finite() {
        return THREAD_WIDTH;
    }
    width.clamp(THREAD_MIN_WIDTH, (page * THREAD_MAX_SHARE).max(THREAD_MIN_WIDTH))
}

/// Zoom steps: View › Zoom In / Zoom Out move along these. Zoom scales text and rem-sized
/// spacing; much of the layout is in points, so past 120% text no longer fits its rows.
pub const ZOOMS: [f32; 4] = [0.9, 1.0, 1.1, 1.2];

impl AppView {
    /// The next zoom step up (`by` = 1) or down (`by` = -1).
    pub fn zoom_step(&self, by: i32) -> f32 {
        let at = ZOOMS.iter().position(|zoom| (zoom - self.zoom).abs() < 0.01).unwrap_or(1) as i32;
        ZOOMS[(at + by).clamp(0, ZOOMS.len() as i32 - 1) as usize]
    }

    /// Puts `folder` first in the recent list (ten kept).
    pub fn note_recent(&mut self, folder: String) -> bool {
        if self.recent.first() == Some(&folder) {
            return false;
        }
        self.recent.retain(|path| path != &folder);
        self.recent.insert(0, folder);
        self.recent.truncate(10);
        true
    }
}

impl UiState {
    /// Forgets pane layouts and quick-command approvals for folders that are gone (a removed
    /// or trashed project, a merged task). Returns whether anything changed.
    pub fn prune_missing(&mut self) -> bool {
        let before = (self.layouts.len(), self.approved_commands.len(), self.muted.len());
        self.layouts.retain(|path, _| std::path::Path::new(path).exists());
        self.approved_commands.retain(|path, _| std::path::Path::new(path).exists());
        self.muted.retain(|path| std::path::Path::new(path).exists());
        before != (self.layouts.len(), self.approved_commands.len(), self.muted.len())
    }
}

/// How first-run setup ended.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetupRecord {
    /// `completed`, `skipped` (Skip setup, after its confirm) or `existing` (set by Loomfox for
    /// someone who used it before setup existed).
    pub outcome: String,
    /// Steps passed over without finishing them, by name.
    pub skipped: Vec<String>,
    /// What brought the user to Loomfox, from the first step: `entrepreneur` (Companies opens at
    /// launch) or `coder` (Code). Changed in Settings › Setup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// How the user reaches this computer from a phone, from the phone step: `cloud` (Loomfox
    /// Cloud, signed in to later), `this_computer` (the phone helper) or `not_now`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
}

impl SetupRecord {
    pub const ENTREPRENEUR: &str = "entrepreneur";
    pub const CODER: &str = "coder";
}

impl UiState {
    pub fn load() -> Self {
        read(FILE)
    }

    pub fn save(&self) {
        write(FILE, self)
    }
}

/// What a bot's DM asks its next turn to use; None: what the bot is set to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DmPick {
    /// A model (`""`: the agent's own default).
    pub model: Option<String>,
    /// An effort level (`""`: the agent's own).
    pub effort: Option<String>,
    /// Another agent than the bot's own, chosen in its DM only, with its model and effort (task
    /// chats and replies run on their session's agent and never read it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<OtherAgent>,
}

/// A DM's choice of an agent other than the bot's own: its id, model and effort.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OtherAgent {
    pub agent: String,
    /// A model (`""`: the agent's own default).
    pub model: String,
    /// An effort level (`""`: the agent's own).
    pub effort: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompanyUi {
    /// The model and effort each bot's DM was last given, by bot id.
    pub dm_picks: BTreeMap<String, DmPick>,
    pub workers_collapsed: bool,
    pub workers: WorkerOptions,
    pub projects_collapsed: bool,
    /// Project ids in the order the user put them (Manual order). Others follow in folder order.
    pub order: Vec<String>,
    pub view: ViewOptions,
    /// The "is ready to work" setup card on Home was hidden.
    pub setup_hidden: bool,
    /// Projects (by id) folded to their header in the sidebar.
    pub collapsed_projects: std::collections::BTreeSet<String>,
    /// Projects (by id) opened in the sidebar to show their worktrees. One holding the selected
    /// worktree opens too, unless folded by hand.
    pub open_projects: std::collections::BTreeSet<String>,
    /// View › Show hidden projects: hidden projects are listed, dimmed.
    pub show_hidden: bool,
    /// View › Show archived worktrees, in every project.
    pub show_archived_all: bool,
    /// Sidebar groups, in order. A project is in one at most; an empty group is dropped.
    pub groups: Vec<ProjectGroup>,
    /// Projects (by id) whose worktrees made outside Loomfox are hidden.
    pub hide_outside: std::collections::BTreeSet<String>,
    /// Projects (by id) whose archived tasks are listed (after Done).
    pub show_archived: std::collections::BTreeSet<String>,
    /// View options › Layout: on, the flat task list with messages on top; off, each worktree
    /// as a card with its agents. (Named for the bell that used to switch it, so saved
    /// choices still load.)
    pub notify: bool,
    /// The Activity view's options.
    pub activity: ActivityOptions,
    /// When you last opened each channel, your notes and each Direct conversation (Unix
    /// seconds), by unread key (see `loomfox_core::unread`).
    pub read: BTreeMap<String, u64>,
    /// When unread counting began for this company: what nothing was opened since counts from.
    pub read_since: u64,
    /// Skill answers in your notes pinned to the top, by post id, newest pin first.
    pub pinned: Vec<String>,
    /// The Tasks page's view, grouping and filters.
    pub tasks: TasksOptions,
}

/// How the Tasks page lays its tasks out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TasksLayout {
    #[default]
    Board,
    List,
}

/// What the Tasks page groups its tasks by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TasksGroup {
    #[default]
    Status,
    Bot,
    Project,
    Goal,
}

impl TasksGroup {
    pub const ALL: [TasksGroup; 4] = [Self::Status, Self::Bot, Self::Project, Self::Goal];

    pub fn label(self) -> String {
        let key = match self {
            Self::Status => "tasks.status",
            Self::Bot => "tasks.bot",
            Self::Project => "appr.project",
            Self::Goal => "tasks.goal",
        };
        t!(key).into_owned()
    }
}

/// The Tasks page's view, grouping and filters, kept per company. An empty filter list lets
/// every task through.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TasksOptions {
    pub layout: TasksLayout,
    pub group: TasksGroup,
    /// Project ids.
    pub projects: Vec<String>,
    /// Bot ids (`GOD` for you).
    pub bots: Vec<String>,
    /// Goal numbers.
    pub goals: Vec<u32>,
    pub labels: Vec<String>,
    /// Only tasks given to you.
    pub mine: bool,
    /// Only tasks that need you.
    pub needs_you: bool,
    /// Archived and cancelled tasks are shown too.
    pub show_hidden: bool,
}

/// A named, foldable heading over some projects in the sidebar (how the app shows a company,
/// not part of it).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectGroup {
    pub name: String,
    pub collapsed: bool,
    /// Project ids, in order.
    pub projects: Vec<String>,
}

impl CompanyUi {
    /// The group holding project `id`.
    pub fn group_of(&self, id: &str) -> Option<usize> {
        self.groups.iter().position(|group| group.projects.iter().any(|p| p == id))
    }

    /// Moves project `id` into group `to` (None: out of every group). A group left empty stays
    /// until it is ungrouped.
    pub fn move_to_group(&mut self, id: &str, to: Option<usize>) {
        let target = to.and_then(|ix| self.groups.get(ix)).map(|group| group.name.clone());
        for group in &mut self.groups {
            group.projects.retain(|p| p != id);
        }
        if let Some(name) = target
            && let Some(group) = self.groups.iter_mut().find(|group| group.name == name)
        {
            group.projects.push(id.to_string());
        }
    }

    /// A new empty group after the others, named `name`; returns its index.
    pub fn new_group(&mut self, name: &str) -> usize {
        self.groups.push(ProjectGroup { name: name.trim().to_string(), collapsed: false, projects: Vec::new() });
        self.groups.len() - 1
    }

    /// Drops group `ix`; its projects stay, in no group.
    pub fn ungroup(&mut self, ix: usize) {
        if ix < self.groups.len() {
            self.groups.remove(ix);
        }
    }

    /// A new group holding just project `id`, after the others, named `name` (the project's
    /// name, to edit at once). Returns its index.
    pub fn new_group_from(&mut self, id: &str, name: &str) -> usize {
        let at = self.new_group(name);
        self.move_to_group(id, Some(at));
        at
    }

    /// Renames group `ix`; a blank name keeps the old one.
    pub fn rename_group(&mut self, ix: usize, name: &str) {
        let name = name.trim();
        if let Some(group) = self.groups.get_mut(ix)
            && !name.is_empty()
        {
            group.name = name.to_string();
        }
    }
}

/// How tasks are grouped under each project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GroupBy {
    None,
    #[default]
    Status,
    Fox,
}

/// The order of projects in the sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProjectOrder {
    #[default]
    Manual,
    Name,
    Recent,
}

/// The Workers section's options.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkerOptions {
    /// Foxes with nothing running and nothing in Doing or Review listed too.
    pub show_idle: bool,
    pub sort: WorkerSort,
    /// Each fox's share of its weekly budget, not only the 80% warning.
    pub show_budget: bool,
}

impl Default for WorkerOptions {
    fn default() -> Self {
        Self { show_idle: true, sort: WorkerSort::Status, show_budget: false }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkerSort {
    /// Needs you, then working, then the rest; ties by name.
    #[default]
    Status,
    Name,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewOptions {
    pub group: GroupBy,
    pub project_order: ProjectOrder,
    /// Done tasks listed in full rather than folded into "Done · N".
    pub show_done: bool,
    /// Folders from before tasks left out.
    pub hide_legacy: bool,
    /// Only these projects (by id); empty for all.
    pub projects: Vec<String>,
    /// Only tasks for this fox; `GOD` for the user's own (no fox, and their shells). Set by
    /// selecting a worker.
    pub fox: Option<String>,
}

/// How the Activity view groups its agents (Orca's choices).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActivityGroup {
    #[default]
    None,
    Status,
    Project,
    Worktree,
    Agent,
}

/// Activity options: Filters and View, as Orca's menu has them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityOptions {
    pub unread_only: bool,
    /// Only these projects (by id); empty for all.
    pub projects: Vec<String>,
    pub group: ActivityGroup,
    /// One line per agent.
    pub compact: bool,
    pub show_search: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thread_width_is_kept_between_the_least_and_sixty_percent_of_the_page() {
        assert_eq!(clamp_thread_width(200.0, 1200.0), THREAD_MIN_WIDTH);
        assert_eq!(clamp_thread_width(500.0, 1200.0), 500.0);
        assert_eq!(clamp_thread_width(1100.0, 1200.0), 720.0);
        assert_eq!(clamp_thread_width(900.0, 500.0), THREAD_MIN_WIDTH, "a narrow page keeps the least");
        assert_eq!(clamp_thread_width(f32::NAN, 1200.0), THREAD_WIDTH);
    }

    #[test]
    fn the_task_panel_keeps_its_limits_and_the_centre_its_480() {
        // 1440 wide: the row is about 1114, so the most is 560.
        assert_eq!(clamp_task_panel_width(384.0, 1114.0, false), (384.0, None));
        assert_eq!(clamp_task_panel_width(900.0, 1114.0, false), (560.0, Some(PanelLimit::Max)));
        assert_eq!(clamp_task_panel_width(100.0, 1114.0, false), (280.0, Some(PanelLimit::Min)));
        // A narrower window: the most shrinks so the centre keeps 480.
        assert_eq!(clamp_task_panel_width(560.0, 900.0, false), (420.0, Some(PanelLimit::Max)));
        // 1000 wide (row ~674, still beside the chat at 660+): only the least fits.
        assert_eq!(clamp_task_panel_width(320.0, 674.0, false), (280.0, Some(PanelLimit::Min)));
        assert_eq!(clamp_task_panel_width(320.0, 660.0, false).0, 280.0);
        // Over the chat (a row under 660) it may take more of the row.
        assert_eq!(clamp_task_panel_width(480.0, 620.0, true), (480.0, None));
        assert_eq!(clamp_task_panel_width(900.0, 620.0, true), (560.0, Some(PanelLimit::Max)));
        assert_eq!(clamp_task_panel_width(f32::NAN, 1114.0, false), (TASK_PANEL_WIDTH, None));
        assert_eq!(clamp_task_panel_width(500.0, 0.0, false), (500.0, None), "not laid out yet");
        assert_eq!(panel_readout(383.6, None), "384 px");
        assert_eq!(panel_readout(280.0, Some(PanelLimit::Min)), "280 px · min");
        assert_eq!(panel_readout(560.0, Some(PanelLimit::Max)), "560 px · max");
    }

    #[test]
    fn panel_widths_round_trip_through_ui_json_and_are_absent_until_dragged() {
        struct WidthCase {
            field: &'static str,
            width: f32,
            old_json: &'static str,
            set: fn(&mut UiState, Option<f32>),
            get: fn(&UiState) -> Option<f32>,
        }
        let cases = [
            WidthCase {
                field: "task_panel_width",
                width: 480.0,
                old_json: r#"{"view":{"task_panel":true}}"#,
                set: |s, v| s.view.task_panel_width = v,
                get: |s| s.view.task_panel_width,
            },
            WidthCase {
                field: "thread_width",
                width: 540.0,
                old_json: r#"{"view":{"zoom":1.1}}"#,
                set: |s, v| s.view.thread_width = v,
                get: |s| s.view.thread_width,
            },
        ];
        for case in cases {
            let mut state = UiState::default();
            assert!(!serde_json::to_string(&state).unwrap().contains(case.field));
            (case.set)(&mut state, Some(case.width));
            let back: UiState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
            assert_eq!((case.get)(&back), Some(case.width));
            let old: UiState = serde_json::from_str(case.old_json).unwrap();
            assert_eq!((case.get)(&old), None);
        }
    }

    #[test]
    fn the_task_panel_is_open_until_hidden_and_stays_as_left_through_ui_json() {
        let mut state = UiState::default();
        assert!(state.view.task_panel, "open by default");
        let old: UiState = serde_json::from_str(r#"{"view":{"zoom":1.1}}"#).unwrap();
        assert!(old.view.task_panel, "a ui.json from before the setting opens it");
        state.view.task_panel = false;
        let back: UiState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(!back.view.task_panel, "hidden stays hidden after a restart");
    }

    #[test]
    fn a_group_is_made_moved_into_and_kept_until_ungrouped() {
        let mut ui = CompanyUi::default();
        assert_eq!(ui.new_group_from("site", "Site"), 0);
        assert_eq!(ui.new_group_from("api", " API "), 1);
        assert_eq!(ui.groups[1].name, "API");
        assert_eq!(ui.group_of("site"), Some(0));
        ui.rename_group(0, "Client work");
        ui.rename_group(0, "  ");
        assert_eq!(ui.groups[0].name, "Client work", "a blank name keeps the old one");
        ui.move_to_group("api", Some(0));
        assert_eq!(ui.groups.len(), 2, "API stays, empty, until ungrouped");
        assert!(ui.groups[1].projects.is_empty());
        assert_eq!(ui.groups[0].projects, ["site", "api"]);
        assert_eq!(ui.new_group("Experiments"), 2);
        ui.ungroup(1);
        assert_eq!(ui.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Client work", "Experiments"]);
        ui.ungroup(0);
        assert_eq!(ui.group_of("site"), None, "ungrouping keeps the projects, in no group");
        ui.ungroup(7);
        assert_eq!(ui.groups.len(), 1, "a group that isn't there is no change");
    }

    #[test]
    fn the_last_mode_is_kept_and_an_old_file_has_none() {
        let view = AppView { last_mode: Some("code".into()), ..AppView::default() };
        let json = serde_json::to_string(&view).unwrap();
        let back: AppView = serde_json::from_str(&json).unwrap();
        assert_eq!(back.last_mode.as_deref(), Some("code"));
        let old: AppView = serde_json::from_str(r#"{"sidebar":true}"#).unwrap();
        assert_eq!(old.last_mode, None);
        assert!(!serde_json::to_string(&AppView::default()).unwrap().contains("last_mode"));
    }

    #[test]
    fn layouts_and_approvals_of_gone_folders_are_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().to_string_lossy().to_string();
        let gone = dir.path().join("booking").to_string_lossy().to_string();
        let mut state = UiState::default();
        state.approved_commands.insert(here.clone(), ["npm test".to_string()].into());
        state.approved_commands.insert(gone.clone(), ["npm test".to_string()].into());
        assert!(state.prune_missing());
        assert_eq!(state.approved_commands.keys().collect::<Vec<_>>(), vec![&here]);
        assert!(!state.prune_missing());
        assert!(!dir.path().join("booking").exists());
    }

    #[test]
    fn a_setup_record_without_a_path_still_loads() {
        let old: UiState = serde_json::from_str(r#"{"setup":{"outcome":"completed","skipped":[]}}"#).unwrap();
        assert_eq!(old.setup.as_ref().map(|setup| (setup.outcome.as_str(), setup.path.clone())), Some(("completed", None)));
        let text = serde_json::to_string(&old).unwrap();
        assert!(!text.contains("path"));
        let mut state = old;
        state.setup.as_mut().unwrap().path = Some(SetupRecord::CODER.into());
        let back: UiState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(back.setup.unwrap().path.as_deref(), Some("coder"));
    }

    #[test]
    fn a_setup_record_without_a_phone_choice_still_loads() {
        let old: UiState = serde_json::from_str(r#"{"setup":{"outcome":"completed","skipped":["Agents"],"path":"coder"}}"#).unwrap();
        let setup = old.setup.clone().unwrap();
        assert_eq!((setup.phone, setup.path.as_deref(), setup.skipped.len()), (None, Some("coder"), 1));
        assert!(!serde_json::to_string(&old).unwrap().contains("phone"));
        let mut state = old;
        state.setup.as_mut().unwrap().phone = Some("this_computer".into());
        let back: UiState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(back.setup.unwrap().phone.as_deref(), Some("this_computer"));
    }

    #[test]
    fn the_active_globe_is_kept_and_old_states_still_load() {
        let old: UiState = serde_json::from_str(r#"{"view":{"sidebar":false,"zoom":1.0}}"#).unwrap();
        assert_eq!(old.view.globe, None);
        assert!(!old.view.sidebar);
        assert!(!serde_json::to_string(&old).unwrap().contains("globe"));
        let mut state = old;
        state.view.globe = Some("client-work".into());
        let back: UiState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(back.view.globe.as_deref(), Some("client-work"));
    }

    #[test]
    fn globe_choices_default_to_the_last_used_and_round_trip() {
        let old: UiState = serde_json::from_str(r#"{"view":{"globe":"personal"}}"#).unwrap();
        assert_eq!(old.globes.launch, LaunchGlobe::Last);
        assert!(!serde_json::to_string(&old).unwrap().contains("globes"));
        let mut state = old;
        state.globes.launch = LaunchGlobe::Always("client-work".into());
        state.globes.opened.insert("personal".into(), 1_700_000_000);
        let text = serde_json::to_string(&state).unwrap();
        assert!(text.contains(r#""launch":{"always":"client-work"}"#), "{text}");
        let back: UiState = serde_json::from_str(&text).unwrap();
        assert_eq!(back.globes, state.globes);
        let ask: GlobePrefs = serde_json::from_str(r#"{"launch":"ask"}"#).unwrap();
        assert_eq!(ask.launch, LaunchGlobe::Ask);
    }

    #[test]
    fn a_state_without_a_profile_still_loads() {
        let old: UiState = serde_json::from_str(r#"{"setup":{"outcome":"completed","skipped":[]}}"#).unwrap();
        assert!(old.profile.is_empty());
        assert!(!serde_json::to_string(&old).unwrap().contains("profile"));
        let mut state = old;
        let light = Some(crate::shell::atoms::lights::Light { form: crate::shell::atoms::lights::Form::Ring, hue: 210 });
        state.profile = Profile { name: "Alex Kim".into(), light };
        let back: UiState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(back.profile, Profile { name: "Alex Kim".into(), light });
    }

    #[test]
    fn options_round_trip() {
        let mut view = ViewOptions::default();
        assert_eq!((view.group, view.project_order), (GroupBy::Status, ProjectOrder::Manual));
        view.fox = Some("ren".into());
        view.hide_legacy = true;
        view.show_done = true;
        let mut state = UiState::default();
        state.companies.insert("/l/c".into(), CompanyUi { view: view.clone(), ..Default::default() });
        let text = serde_json::to_string(&state).unwrap();
        let back: UiState = serde_json::from_str(&text).unwrap();
        assert_eq!(back.companies["/l/c"].view, view);
        // Missing fields take their defaults, so older files still load.
        let old: CompanyUi = serde_json::from_str(r#"{"projects_collapsed":true}"#).unwrap();
        assert_eq!((old.projects_collapsed, old.view.group), (true, GroupBy::Status));
        assert!(old.workers.show_idle && !old.workers_collapsed);
        assert_eq!(state_dir(), None, "tests keep nothing");
    }

    #[test]
    fn activity_options_notifications_and_mutes_round_trip() {
        let mut state = UiState::default();
        assert!(state.notifications.enabled && state.notifications.suppress_focused);
        assert!(!state.notifications.terminal_bell, "off by default, as Orca's");
        assert!(state.notifications.dock_badge, "the Dock shows what needs you");
        let older: NotificationSettings = serde_json::from_str(r#"{"dock_badge":false}"#).unwrap();
        assert!(older.dock_badge, "the old unread-worktrees switch doesn't turn the Needs-you count off");
        let activity = ActivityOptions {
            unread_only: true,
            projects: vec!["site".into()],
            group: ActivityGroup::Worktree,
            compact: true,
            show_search: true,
        };
        state.companies.insert("/l/c".into(), CompanyUi { activity: activity.clone(), notify: true, ..Default::default() });
        state.notifications.dock_badge = false;
        state.muted.insert("/l/c/projects/site/work/1-fix".into());
        let back: UiState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(back.companies["/l/c"].activity, activity);
        assert!(back.companies["/l/c"].notify, "the cards/list choice keeps its old name");
        assert!(!back.notifications.dock_badge);
        assert_eq!(back.muted, state.muted);
        // Older files load with the defaults, and a muted folder that is gone is forgotten.
        let old: UiState = serde_json::from_str(r#"{"companies":{"/l/c":{"notify":true}}}"#).unwrap();
        assert_eq!(old.companies["/l/c"].activity, ActivityOptions::default());
        assert_eq!(old.notifications, NotificationSettings::default());
        let mut pruned = back;
        assert!(pruned.prune_missing());
        assert!(pruned.muted.is_empty());
    }

    #[test]
    fn notification_sounds_default_and_round_trip() {
        let on = NotificationSettings::default();
        assert!(on.sound, "Sound is on by default");
        assert_eq!(on.needs_you_sound, NoticeSound::named("Chime"));
        assert_eq!(on.failures_sound, NoticeSound::named("Bonk"));
        assert_eq!(on.done_sound, NoticeSound::named("Pop"));
        // A ui.json from before sounds keeps its toggles and gets the default sounds.
        let old: NotificationSettings = serde_json::from_str(r#"{"enabled":true,"needs_input":false,"dock_badge":true}"#).unwrap();
        assert!(!old.needs_input && old.dock_badge && old.sound);
        assert_eq!(old.needs_you_sound, NoticeSound::named("Chime"));
        let picked = NotificationSettings {
            sound: false,
            needs_you_sound: NoticeSound::File("/sounds/Ding.aiff".into()),
            failures_sound: NoticeSound::None,
            ..on
        };
        let json = serde_json::to_string(&picked).unwrap();
        assert!(json.contains(r#""failures_sound":"none""#) && json.contains(r#""file":"/sounds/Ding.aiff""#), "{json}");
        assert_eq!(serde_json::from_str::<NotificationSettings>(&json).unwrap(), picked);
        assert_eq!(picked.needs_you_sound.label(), "Ding.aiff");
        assert_eq!(NoticeSound::None.label(), "None");
    }
}
