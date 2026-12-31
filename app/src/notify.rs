//! Notifications across the whole app, as plain data: the six levels and where each one goes
//! (the top bar's bell, a toast, a macOS banner, the Dock's count), the bell's tabs, rows and
//! grouping by task, and the toast stack. What the items are is read from real signals by the
//! shell (`shell/organisms/notify_center.rs`): what waits on you, the companies' activity logs,
//! and app updates. Nothing here draws, so it is tested without a window.
//!
//! How loud a notification is depends on whether you need to act, never on the mode it came
//! from. Only Needs you counts: the bell's badge, the Dock and the menu bar show the same
//! number.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const FILE: &str = "notifications.json";
/// How many read keys are remembered.
const KEEP_READ: usize = 1000;
/// How many toasts are drawn at once; the rest wait behind "+N more".
pub const MAX_TOASTS: usize = 3;
/// A row's buttons: never more than two, the safe one last.
pub const MAX_ACTIONS: usize = 2;
pub const REVIEW_TOAST: Duration = Duration::from_secs(6);
pub const DONE_TOAST: Duration = Duration::from_secs(4);
/// How far back the activity logs are read for the bell.
pub const HISTORY_SECS: i64 = 7 * 24 * 60 * 60;

/// How much a notification asks of you, most urgent first. The task status tokens give each
/// its colour and glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// A bot asks you something, wants approval, or needs a sign-in.
    NeedsYou,
    /// A task failed, a run was interrupted or stopped without reporting.
    Failed,
    /// A bot hit its budget and paused; 80% warns first.
    Paused,
    /// Work is ready for you to look at.
    Review,
    /// A task finished.
    Done,
    /// Account and app news.
    Info,
}

/// How long a toast stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastLife {
    /// Until you act or dismiss it.
    Sticky,
    /// This long, paused while the pointer is on it.
    Timed(Duration),
}

/// When a level posts a macOS banner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Banner {
    /// Always, with its buttons (the alert style).
    Actions,
    /// Only while Loomfox isn't the app in front.
    Background,
}

/// The shape of each level's channels when Settings has them on (the matrix decides whether).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    pub toast: ToastLife,
    pub banner: Banner,
    /// It counts on the bell, the Dock and the menu bar.
    pub badge: bool,
    /// Marked Time Sensitive, so it may break through Focus.
    pub time_sensitive: bool,
}

impl Level {
    /// The rules board's table: everything lands in the bell; these are the other channels.
    pub fn route(self) -> Route {
        let (toast, banner) = match self {
            Level::NeedsYou | Level::Failed | Level::Paused => (ToastLife::Sticky, Banner::Actions),
            Level::Review => (ToastLife::Timed(REVIEW_TOAST), Banner::Background),
            Level::Done | Level::Info => (ToastLife::Timed(DONE_TOAST), Banner::Background),
        };
        Route { toast, banner, badge: self == Level::NeedsYou, time_sensitive: self == Level::NeedsYou }
    }

    /// Needs you, Failed and Paused are drawn with a coloured edge and keep their buttons in
    /// the toast.
    pub fn alert(self) -> bool {
        matches!(self, Level::NeedsYou | Level::Failed | Level::Paused)
    }
}

/// The bell's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    All,
    NeedsYou,
    Tasks,
    App,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::All, Tab::NeedsYou, Tab::Tasks, Tab::App];

    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Tab::All => t!("notify.tab_all"),
            Tab::NeedsYou => t!("notify.tab_needs_you"),
            Tab::Tasks => t!("notify.tab_tasks"),
            Tab::App => t!("notify.tab_app"),
        }
    }

    pub fn probe(self) -> &'static str {
        match self {
            Tab::All => "all",
            Tab::NeedsYou => "needs",
            Tab::Tasks => "tasks",
            Tab::App => "app",
        }
    }

    pub fn shows<A>(self, item: &Item<A>) -> bool {
        match self {
            Tab::All => true,
            Tab::NeedsYou => item.level == Level::NeedsYou,
            Tab::Tasks => !item.app,
            Tab::App => item.app,
        }
    }
}

/// One notification. `A` is what its buttons and its row do (the shell's own type; tests use
/// anything).
#[derive(Clone, Debug, PartialEq)]
pub struct Item<A> {
    /// Stable for as long as the thing it is about: the same key is the same notification
    /// everywhere (the bell's row, a toast, the macOS banner's tag).
    pub key: String,
    pub level: Level,
    /// The company it is in, by folder, and its name (empty for the app's own).
    pub company: PathBuf,
    pub company_name: String,
    /// Who: a bot's name, in bold at the start of the line ("Scout"); the app for its news.
    pub who: String,
    pub portrait: Option<PathBuf>,
    /// App and account news: a square tile, no bot face, in the App tab.
    pub app: bool,
    /// The rest of the line, verb first: "wants to publish “Winter drop” to YouTube".
    pub text: String,
    /// Where: project, then any more words ("resets Dec 15"); the task's id goes last.
    pub place: Vec<String>,
    pub task_id: Option<String>,
    /// The task by (project id, key), when it is about one: opening its page reads it.
    pub task: Option<(String, String)>,
    /// What was asked, quoted under the line.
    pub quote: Option<String>,
    /// A message to you (an @mention): it gets through a company's mute.
    pub mention: bool,
    /// A bot asking for your OK to work in a folder or channel: its banner says so in the title.
    pub access: bool,
    /// Rows with the same group (a task) collapse into one: "Fern · 3 updates on …".
    pub group: Option<String>,
    /// The task's title, for the group's line.
    pub group_title: Option<String>,
    /// This update in a few words, for a group's list: "Done: export".
    pub step: String,
    /// Unix seconds.
    pub at: i64,
    /// At most [`MAX_ACTIONS`], the main one first.
    pub actions: Vec<(String, A)>,
    /// What clicking the row does.
    pub open: Option<A>,
}

impl<A> Item<A> {
    /// The line as one string, for a banner's title and the tests.
    pub fn line(&self) -> String {
        let joined = self.text.starts_with('’') || self.text.starts_with('\'') || self.text.starts_with('님');
        match (self.who.is_empty(), joined) {
            (true, _) => self.text.clone(),
            (false, true) => format!("{}{}", self.who, self.text),
            (false, false) => format!("{} {}", self.who, self.text),
        }
    }
}

/// What the bell lists: one notification, or several on one task.
#[derive(Debug, PartialEq)]
pub enum Row<'a, A> {
    One(&'a Item<A>),
    /// Newest first.
    Group(Vec<&'a Item<A>>),
}

impl<'a, A> Row<'a, A> {
    pub fn newest(&self) -> &'a Item<A> {
        match self {
            Row::One(item) => item,
            Row::Group(items) => items[0],
        }
    }

    pub fn items(&self) -> Vec<&'a Item<A>> {
        match self {
            Row::One(item) => vec![*item],
            Row::Group(items) => items.clone(),
        }
    }

    pub fn key(&self) -> String {
        match self {
            Row::One(item) => item.key.clone(),
            Row::Group(items) => format!("group:{}", items[0].group.clone().unwrap_or_default()),
        }
    }
}

/// Levels whose rows on one task collapse into one: nothing you act on is hidden in a group.
fn groups(level: Level) -> bool {
    matches!(level, Level::Review | Level::Done | Level::Info)
}

/// The bell's list for `tab` (and one company, or all): what needs you first, then today's
/// rows, then earlier ones, newest first in each. Updates on one task collapse into one row.
pub struct Listing<'a, A> {
    pub needs: Vec<Row<'a, A>>,
    pub today: Vec<Row<'a, A>>,
    pub earlier: Vec<Row<'a, A>>,
}

impl<A> Listing<'_, A> {
    pub fn len(&self) -> usize {
        self.needs.len() + self.today.len() + self.earlier.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// `date` says which local day a time is on ("2026-12-13"); `today` is today's.
pub fn listing<'a, A>(
    items: &'a [Item<A>],
    tab: Tab,
    company: Option<&std::path::Path>,
    today: &str,
    date: impl Fn(i64) -> String,
) -> Listing<'a, A> {
    let mut shown: Vec<&Item<A>> = items
        .iter()
        .filter(|item| tab.shows(item))
        .filter(|item| company.is_none_or(|company| item.app || item.company == company))
        .collect();
    shown.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.key.cmp(&b.key)));
    let mut listing = Listing { needs: Vec::new(), today: Vec::new(), earlier: Vec::new() };
    for item in shown {
        let list = if item.level == Level::NeedsYou {
            &mut listing.needs
        } else if date(item.at) == today {
            &mut listing.today
        } else {
            &mut listing.earlier
        };
        let joins = groups(item.level).then_some(item.group.as_ref()).flatten();
        let found = joins.and_then(|group| {
            list.iter_mut().find(|row| {
                let newest = row.newest();
                groups(newest.level) && newest.group.as_ref() == Some(group)
            })
        });
        match found {
            Some(row) => {
                let mut members = row.items();
                members.push(item);
                *row = Row::Group(members);
            },
            None => list.push(Row::One(item)),
        }
    }
    listing
}

/// Each tab's count of rows (as listed, so a group counts once), for `company` or all.
pub fn counts<A>(items: &[Item<A>], company: Option<&std::path::Path>, today: &str, date: impl Fn(i64) -> String) -> [(Tab, usize); 4] {
    Tab::ALL.map(|tab| (tab, listing(items, tab, company, today, &date).len()))
}

/// The number on the bell, the Dock and the menu bar: what waits on you, in every company.
pub fn badge<A>(items: &[Item<A>]) -> usize {
    items.iter().filter(|item| item.level.route().badge).count()
}

/// What the bell remembers between launches: which notifications you have read.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Store {
    /// Oldest first.
    #[serde(default)]
    pub read: Vec<String>,
}

impl Store {
    pub fn load() -> Self {
        crate::ui_state::read(FILE)
    }

    pub fn save(&self) {
        crate::ui_state::write(FILE, self)
    }

    pub fn is_read(&self, key: &str) -> bool {
        self.read.iter().any(|read| read == key)
    }

    /// Marks `keys` read; whether any was new. The newest [`KEEP_READ`] are kept.
    pub fn mark_read<'a>(&mut self, keys: impl IntoIterator<Item = &'a str>) -> bool {
        let mut changed = false;
        for key in keys {
            if !self.is_read(key) {
                self.read.push(key.to_string());
                changed = true;
            }
        }
        if self.read.len() > KEEP_READ {
            let extra = self.read.len() - KEEP_READ;
            self.read.drain(..extra);
        }
        changed
    }
}

/// What changed since the last look: keys new now, and keys gone (resolved: an approval
/// decided, a question answered, a budget raised, wherever it was done).
pub fn diff<'a>(before: &BTreeSet<String>, now: impl IntoIterator<Item = &'a str>) -> (Vec<String>, Vec<String>) {
    let now: BTreeSet<&str> = now.into_iter().collect();
    let added = now.iter().filter(|key| !before.contains(**key)).map(|key| key.to_string()).collect();
    let gone = before.iter().filter(|key| !now.contains(key.as_str())).cloned().collect();
    (added, gone)
}

/// What decides whether a new notification interrupts you, besides its level's route.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moment {
    /// Do Not Disturb: everything waits in the bell, Needs you too.
    pub dnd: bool,
    /// Quiet hours: the rest wait in the bell.
    pub quiet: bool,
    /// Needs you comes through the quiet anyway (Settings' "Needs you can break through").
    pub break_through: bool,
    /// You are looking at what it is about (its task's page, its session): a Done toast would
    /// tell you what you just saw.
    pub watching: bool,
    /// Loomfox is the app in front.
    pub in_front: bool,
}

/// The quiet holds it in the bell.
fn held(level: Level, moment: Moment) -> bool {
    moment.dnd || (moment.quiet && !(level == Level::NeedsYou && moment.break_through))
}

/// Whether `minute` (after local midnight) falls in quiet hours from `from` to `to`, which may
/// run past midnight. Equal ends are no quiet hours at all.
pub fn in_quiet_hours(from: u16, to: u16, minute: u16) -> bool {
    match from.cmp(&to) {
        std::cmp::Ordering::Equal => false,
        std::cmp::Ordering::Less => (from..to).contains(&minute),
        std::cmp::Ordering::Greater => minute >= from || minute < to,
    }
}

/// A row of Settings' matrix: whether a type gets a toast, and a macOS banner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Channels {
    pub toast: bool,
    pub macos: bool,
}

/// Settings' override for a whole company.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompanyMode {
    #[default]
    Default,
    NeedsYouOnly,
    Muted,
}

impl CompanyMode {
    pub const ALL: [CompanyMode; 3] = [CompanyMode::Default, CompanyMode::NeedsYouOnly, CompanyMode::Muted];

    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            CompanyMode::Default => t!("notify.company_default"),
            CompanyMode::NeedsYouOnly => t!("notify.company_needs_you_only"),
            CompanyMode::Muted => t!("notify.company_muted"),
        }
    }
}

/// A task's "Notify me". A task without one follows Settings' matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskMode {
    /// Every update, macOS banners for reviews and finished work too.
    All,
    /// Approvals, questions and failures; reviews and finished work stay in the bell.
    NeedsAndFailures,
    /// Nothing, even when it needs you: the bell only.
    Mute,
}

impl TaskMode {
    pub const ALL: [TaskMode; 3] = [TaskMode::All, TaskMode::NeedsAndFailures, TaskMode::Mute];

    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            TaskMode::All => t!("notify.task_all"),
            TaskMode::NeedsAndFailures => t!("notify.task_needs_failures"),
            TaskMode::Mute => t!("notify.task_mute"),
        }
    }

    pub fn line(self) -> std::borrow::Cow<'static, str> {
        match self {
            TaskMode::All => t!("notify.task_all_line"),
            TaskMode::NeedsAndFailures => t!("notify.task_needs_failures_line"),
            TaskMode::Mute => t!("notify.task_mute_line"),
        }
    }
}

/// How Settings knows a task: its company's folder, project and key.
pub fn task_key(company: &std::path::Path, project: &str, key: &str) -> String {
    format!("{}#{project}#{key}", company.display())
}

/// What a new notification is, for [`reach`]: its level, the overrides that apply to it, and
/// whether it is a message to you (an @mention).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ask {
    pub level: Level,
    pub company: CompanyMode,
    pub task: Option<TaskMode>,
    /// "Tell me when it's done" is on for its task.
    pub tell_done: bool,
    pub mention: bool,
}

/// Which channels besides the bell a new notification may use: the matrix's row, then the
/// company's and the task's overrides. A muted task stops everything; a muted company (or one
/// set to Needs you only) lets @mentions through.
pub fn reach(row: Channels, ask: Ask) -> Channels {
    const NONE: Channels = Channels { toast: false, macos: false };
    if ask.task == Some(TaskMode::Mute) {
        return NONE;
    }
    let company_lets = match ask.company {
        CompanyMode::Default => true,
        CompanyMode::NeedsYouOnly => ask.level == Level::NeedsYou || ask.mention,
        CompanyMode::Muted => ask.mention,
    };
    if ask.tell_done && ask.level == Level::Done {
        return Channels { toast: true, macos: true };
    }
    if !company_lets {
        return NONE;
    }
    match (ask.task, ask.level) {
        (Some(TaskMode::NeedsAndFailures), Level::Review | Level::Done | Level::Info) => NONE,
        (Some(TaskMode::All), Level::Review | Level::Done) => Channels { toast: true, macos: true },
        _ => row,
    }
}

/// Whether a new notification of `level` gets a toast now.
pub fn toasts(level: Level, moment: Moment) -> bool {
    if held(level, moment) {
        return false;
    }
    !(level == Level::Done && moment.watching)
}

/// Whether it gets a macOS banner now (before Settings' own switches).
pub fn banners(level: Level, moment: Moment) -> bool {
    if held(level, moment) {
        return false;
    }
    match level.route().banner {
        Banner::Actions => true,
        Banner::Background => !moment.in_front,
    }
}

/// The system's answer about banners, as far as Loomfox knows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Permission {
    /// Not asked yet: Loomfox asks the first time a bot needs you, not at install.
    #[default]
    NotAsked,
    Allowed,
    Denied,
    /// No bundle (a dev build), or not macOS: nothing can be posted.
    Unavailable,
}

/// What to do about a banner of `level` given the permission: post it, ask first (then post),
/// or drop it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Post {
    Now,
    AskFirst,
    Never,
}

pub fn post(level: Level, permission: Permission) -> Post {
    match permission {
        Permission::Allowed => Post::Now,
        Permission::NotAsked if level == Level::NeedsYou => Post::AskFirst,
        Permission::NotAsked | Permission::Denied | Permission::Unavailable => Post::Never,
    }
}

/// Whether two requests read the same on a toast: in one company, from one bot, with the same
/// words (a bot's calls to one tool at once, whose differences only their pages show).
pub fn looks_same<A>(a: &Item<A>, b: &Item<A>) -> bool {
    a.access && b.access && a.key != b.key && a.level == b.level && a.company == b.company && a.who == b.who && a.text == b.text && a.place == b.place
}

/// One toast on screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub key: String,
    pub level: Level,
    /// For a timed toast: how long it has left, and since when it has been counting down
    /// (None while the pointer is on it).
    pub left: Option<Duration>,
    pub since: Option<Instant>,
    pub total: Option<Duration>,
}

impl Toast {
    /// How far its timer line has run, 0 to 1 (0 for a sticky one).
    pub fn spent(&self, now: Instant) -> f32 {
        let (Some(left), Some(total)) = (self.left, self.total) else { return 0.0 };
        let running = self.since.map(|since| now.saturating_duration_since(since)).unwrap_or_default();
        let left = left.saturating_sub(running);
        if total.is_zero() { 1.0 } else { 1.0 - left.as_secs_f32() / total.as_secs_f32() }
    }
}

/// The stack, newest first.
#[derive(Clone, Debug, Default)]
pub struct Toasts {
    pub list: Vec<Toast>,
}

impl Toasts {
    pub fn push(&mut self, key: &str, level: Level, now: Instant) {
        self.remove(key);
        let total = match level.route().toast {
            ToastLife::Sticky => None,
            ToastLife::Timed(life) => Some(life),
        };
        self.list.insert(0, Toast { key: key.to_string(), level, left: total, since: total.map(|_| now), total });
    }

    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.list.len();
        self.list.retain(|toast| toast.key != key);
        before != self.list.len()
    }

    /// The pointer is on toast `key` (or left it): its timer holds still meanwhile.
    pub fn hover(&mut self, key: &str, on: bool, now: Instant) {
        for toast in self.list.iter_mut().filter(|toast| toast.key == key) {
            let Some(left) = toast.left else { continue };
            match (on, toast.since) {
                (true, Some(since)) => {
                    toast.left = Some(left.saturating_sub(now.saturating_duration_since(since)));
                    toast.since = None;
                },
                (false, None) => toast.since = Some(now),
                _ => {},
            }
        }
    }

    /// Drops timed toasts whose time is up. Whether any went.
    pub fn expire(&mut self, now: Instant) -> bool {
        let before = self.list.len();
        self.list.retain(|toast| match (toast.left, toast.since) {
            (Some(left), Some(since)) => now.saturating_duration_since(since) < left,
            _ => true,
        });
        before != self.list.len()
    }

    /// A timed toast is counting down: the stack needs a tick.
    pub fn ticking(&self) -> bool {
        self.list.iter().any(|toast| toast.left.is_some() && toast.since.is_some())
    }

    /// Whether a toast already on screen reads the same as `item` ([`looks_same`]), out of
    /// `items`: then `item` waits for it to go instead of showing it twice.
    pub fn has_twin<A>(&self, item: &Item<A>, items: &[Item<A>]) -> bool {
        self.list.iter().any(|toast| toast.key != item.key && items.iter().any(|other| other.key == toast.key && looks_same(other, item)))
    }

    /// What is drawn: up to [`MAX_TOASTS`], Needs you pinned to the top, newest first within
    /// each; and how many more wait.
    pub fn visible(&self) -> (Vec<&Toast>, usize) {
        let mut order: Vec<&Toast> = self.list.iter().filter(|toast| toast.level == Level::NeedsYou).collect();
        order.extend(self.list.iter().filter(|toast| toast.level != Level::NeedsYou));
        let more = order.len().saturating_sub(MAX_TOASTS);
        order.truncate(MAX_TOASTS);
        (order, more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(key: &str, level: Level, at: i64) -> Item<&'static str> {
        Item {
            key: key.into(),
            level,
            company: PathBuf::from("/c/kitsune"),
            company_name: "Kitsune Studio".into(),
            who: "Fern".into(),
            portrait: None,
            app: false,
            text: "finished it".into(),
            place: vec!["Channel launch".into()],
            task_id: None,
            task: None,
            quote: None,
            mention: false,
            access: false,
            group: None,
            group_title: None,
            step: String::new(),
            at,
            actions: Vec::new(),
            open: None,
        }
    }

    /// Requests that read the same toast once: the next shows when the one on screen goes.
    #[test]
    fn requests_that_read_the_same_toast_one_at_a_time() {
        let now = Instant::now();
        let ask = |key: &str| Item { access: true, text: "wants to run mcp__sume__estimate_image_cost…".into(), ..item(key, Level::NeedsYou, 1) };
        let items = vec![ask("co#approval-1"), ask("co#approval-2"), Item { who: "Reed".into(), ..ask("co#approval-3") }, item("co#done-4", Level::NeedsYou, 1)];
        let mut toasts = Toasts::default();
        assert!(!toasts.has_twin(&items[0], &items));
        toasts.push(&items[0].key, Level::NeedsYou, now);
        assert!(!toasts.has_twin(&items[0], &items), "itself is no twin");
        assert!(toasts.has_twin(&items[1], &items), "the same words from the same bot wait");
        assert!(!toasts.has_twin(&items[2], &items), "another bot's shows");
        assert!(!toasts.has_twin(&items[3], &items), "only requests fold");
        toasts.remove(&items[0].key);
        assert!(!toasts.has_twin(&items[1], &items), "its turn once the first goes");
    }

    fn day(at: i64) -> String {
        if at >= 1000 { "today".into() } else { "before".into() }
    }

    #[test]
    fn each_level_goes_where_the_rules_board_says() {
        let needs = Level::NeedsYou.route();
        assert_eq!((needs.toast, needs.banner, needs.badge, needs.time_sensitive), (ToastLife::Sticky, Banner::Actions, true, true));
        for level in [Level::Failed, Level::Paused] {
            let route = level.route();
            assert_eq!((route.toast, route.banner, route.badge, route.time_sensitive), (ToastLife::Sticky, Banner::Actions, false, false));
        }
        let review = Level::Review.route();
        assert_eq!((review.toast, review.banner, review.badge), (ToastLife::Timed(Duration::from_secs(6)), Banner::Background, false));
        // Done and app news have no macOS banner unless Settings turns one on: then a quiet one.
        let done = Level::Done.route();
        assert_eq!((done.toast, done.banner, done.badge), (ToastLife::Timed(Duration::from_secs(4)), Banner::Background, false));
        let info = Level::Info.route();
        assert_eq!((info.toast, info.banner, info.badge), (ToastLife::Timed(Duration::from_secs(4)), Banner::Background, false));
        assert!(Level::NeedsYou.alert() && Level::Failed.alert() && Level::Paused.alert());
        assert!(!Level::Review.alert() && !Level::Done.alert() && !Level::Info.alert());
    }

    #[test]
    fn only_needs_you_counts_on_the_badge() {
        let items = [item("a", Level::NeedsYou, 1), item("b", Level::Failed, 2), item("c", Level::NeedsYou, 3), item("d", Level::Paused, 4)];
        assert_eq!(badge(&items), 2);
        assert_eq!(badge::<&str>(&[]), 0);
    }

    #[test]
    fn updates_on_one_task_collapse_but_what_you_act_on_never_does() {
        let task = |key: &str, level, at| Item { group: Some("kit-7".into()), ..item(key, level, at) };
        let items = [
            task("done-1", Level::Done, 1500),
            task("review", Level::Review, 1400),
            task("done-2", Level::Done, 1300),
            task("failed", Level::Failed, 1200),
            item("other", Level::Done, 1100),
            task("old", Level::Done, 10),
            Item { app: true, ..item("update", Level::Info, 1600) },
            item("needs", Level::NeedsYou, 5),
        ];
        let listing = listing(&items, Tab::All, None, "today", day);
        // Needs you is first whatever its age.
        assert_eq!(listing.needs.len(), 1);
        let keys: Vec<String> = listing.today.iter().map(Row::key).collect();
        assert_eq!(keys, ["update", "group:kit-7", "failed", "other"]);
        match &listing.today[1] {
            Row::Group(members) => {
                let keys: Vec<&str> = members.iter().map(|item| item.key.as_str()).collect();
                assert_eq!(keys, ["done-1", "review", "done-2"]);
            },
            Row::One(_) => panic!("the task's updates should be one row"),
        }
        // Earlier days are listed apart, and a group never reaches across them.
        assert_eq!(listing.earlier.iter().map(Row::key).collect::<Vec<_>>(), ["old"]);
    }

    #[test]
    fn tabs_count_rows_and_filter_by_company() {
        let items = [
            item("a", Level::NeedsYou, 1500),
            Item { company: PathBuf::from("/c/den"), ..item("b", Level::NeedsYou, 1400) },
            item("c", Level::Failed, 1300),
            Item { app: true, company: PathBuf::new(), ..item("d", Level::Info, 1200) },
        ];
        let all = counts(&items, None, "today", day);
        assert_eq!(all, [(Tab::All, 4), (Tab::NeedsYou, 2), (Tab::Tasks, 3), (Tab::App, 1)]);
        // One company: its rows, and the app's news still.
        let kitsune = counts(&items, Some(std::path::Path::new("/c/kitsune")), "today", day);
        assert_eq!(kitsune, [(Tab::All, 3), (Tab::NeedsYou, 1), (Tab::Tasks, 2), (Tab::App, 1)]);
        let needs = listing(&items, Tab::NeedsYou, None, "today", day);
        assert_eq!((needs.needs.len(), needs.today.len(), needs.earlier.len()), (2, 0, 0));
        assert!(listing(&items[2..3], Tab::NeedsYou, None, "today", day).is_empty());
    }

    #[test]
    fn the_line_reads_verb_first_after_the_name() {
        assert_eq!(item("a", Level::Done, 0).line(), "Fern finished it");
        assert_eq!(Item { who: "Reed".into(), text: "’s task failed: 2 of 41 tests".into(), ..item("b", Level::Failed, 0) }.line(), "Reed’s task failed: 2 of 41 tests");
        assert_eq!(Item { who: String::new(), text: "Setup failed in booking".into(), ..item("c", Level::Failed, 0) }.line(), "Setup failed in booking");
    }

    #[test]
    fn resolving_anywhere_shows_as_gone_keys() {
        let before: BTreeSet<String> = ["approval-1", "question-a", "ev-3"].into_iter().map(String::from).collect();
        let (added, gone) = diff(&before, ["question-a", "ev-3", "approval-2"]);
        assert_eq!(added, ["approval-2"]);
        assert_eq!(gone, ["approval-1"]);
        let (added, gone) = diff(&before, before.iter().map(String::as_str));
        assert!(added.is_empty() && gone.is_empty());
    }

    #[test]
    fn read_keys_are_remembered_and_capped() {
        let mut store = Store::default();
        assert!(store.mark_read(["a", "b"]));
        assert!(!store.mark_read(["a"]), "already read");
        assert!(store.is_read("b") && !store.is_read("c"));
        let many: Vec<String> = (0..KEEP_READ + 10).map(|n| format!("k{n}")).collect();
        store.mark_read(many.iter().map(String::as_str));
        assert_eq!(store.read.len(), KEEP_READ);
        assert!(!store.is_read("a"), "the oldest go first");
        assert!(store.is_read(&format!("k{}", KEEP_READ + 9)));
    }

    #[test]
    fn quiet_time_holds_all_but_needs_you_and_done_is_quiet_for_what_you_watch() {
        let quiet = Moment { quiet: true, break_through: true, ..Moment::default() };
        assert!(toasts(Level::NeedsYou, quiet) && banners(Level::NeedsYou, quiet));
        let sealed = Moment { break_through: false, ..quiet };
        assert!(!toasts(Level::NeedsYou, sealed) && !banners(Level::NeedsYou, sealed), "no break-through: Needs you waits too");
        let dnd = Moment { dnd: true, break_through: true, ..Moment::default() };
        assert!(!toasts(Level::NeedsYou, dnd) && !banners(Level::NeedsYou, dnd), "Do Not Disturb holds Needs you as well");
        for level in [Level::Failed, Level::Paused, Level::Review, Level::Done, Level::Info] {
            assert!(!toasts(level, quiet) && !banners(level, quiet), "{level:?} waits in the bell");
        }
        let watching = Moment { watching: true, ..Moment::default() };
        assert!(!toasts(Level::Done, watching));
        assert!(toasts(Level::Failed, watching), "only Done is quiet for a run you watch");
        let front = Moment { in_front: true, ..Moment::default() };
        assert!(!banners(Level::Review, front) && banners(Level::Review, Moment::default()), "review: only in the background");
        assert!(banners(Level::Failed, front) && !banners(Level::Done, front) && banners(Level::Done, Moment::default()));
    }

    #[test]
    fn quiet_hours_may_run_past_midnight() {
        let (ten_pm, eight_am) = (22 * 60, 8 * 60);
        assert!(in_quiet_hours(ten_pm, eight_am, 23 * 60) && in_quiet_hours(ten_pm, eight_am, 7 * 60 + 59));
        assert!(in_quiet_hours(ten_pm, eight_am, ten_pm) && !in_quiet_hours(ten_pm, eight_am, eight_am));
        assert!(!in_quiet_hours(ten_pm, eight_am, 12 * 60));
        assert!(in_quiet_hours(13 * 60, 14 * 60, 13 * 60 + 30) && !in_quiet_hours(13 * 60, 14 * 60, 15 * 60));
        assert!(!in_quiet_hours(9 * 60, 9 * 60, 9 * 60), "equal ends: never quiet");
    }

    #[test]
    fn companies_and_tasks_narrow_the_matrix_and_mentions_get_through_all_but_a_muted_task() {
        let on = Channels { toast: true, macos: true };
        let toast_only = Channels { toast: true, macos: false };
        let none = Channels::default();
        let ask = |level, company, task| Ask { level, company, task, tell_done: false, mention: false };
        // Default: the matrix's row.
        assert_eq!(reach(toast_only, ask(Level::Review, CompanyMode::Default, None)), toast_only);
        // Needs you only: just Needs you; Muted: nothing.
        assert_eq!(reach(on, ask(Level::NeedsYou, CompanyMode::NeedsYouOnly, None)), on);
        assert_eq!(reach(on, ask(Level::Failed, CompanyMode::NeedsYouOnly, None)), none);
        assert_eq!(reach(on, ask(Level::NeedsYou, CompanyMode::Muted, None)), none);
        // An @mention gets through the company's settings, never a muted task.
        let mention = |company, task| Ask { mention: true, ..ask(Level::NeedsYou, company, task) };
        assert_eq!(reach(on, mention(CompanyMode::Muted, None)), on);
        assert_eq!(reach(on, mention(CompanyMode::Default, Some(TaskMode::Mute))), none);
        // Needs you & failures keeps reviews and finished work in the bell.
        assert_eq!(reach(on, ask(Level::Review, CompanyMode::Default, Some(TaskMode::NeedsAndFailures))), none);
        assert_eq!(reach(on, ask(Level::Failed, CompanyMode::Default, Some(TaskMode::NeedsAndFailures))), on);
        // All updates: reviews and finished work get banners even where the matrix has none.
        assert_eq!(reach(toast_only, ask(Level::Done, CompanyMode::Default, Some(TaskMode::All))), on);
        // Tell me when it's done: its Done comes through whatever else is set, but a muted task.
        let told = |company, task| Ask { tell_done: true, ..ask(Level::Done, company, task) };
        assert_eq!(reach(none, told(CompanyMode::Muted, Some(TaskMode::NeedsAndFailures))), on);
        assert_eq!(reach(on, told(CompanyMode::Default, Some(TaskMode::Mute))), none);
        assert_eq!(task_key(std::path::Path::new("/c/kit"), "launch", "7-x"), "/c/kit#launch#7-x");
    }

    #[test]
    fn permission_is_asked_on_the_first_needs_you_only() {
        assert_eq!(post(Level::NeedsYou, Permission::NotAsked), Post::AskFirst);
        assert_eq!(post(Level::Failed, Permission::NotAsked), Post::Never, "a failure never asks");
        assert_eq!(post(Level::Done, Permission::Allowed), Post::Now);
        assert_eq!(post(Level::NeedsYou, Permission::Denied), Post::Never);
        assert_eq!(post(Level::NeedsYou, Permission::Unavailable), Post::Never);
    }

    #[test]
    fn the_stack_pins_needs_you_and_keeps_three() {
        let now = Instant::now();
        let mut stack = Toasts::default();
        stack.push("needs", Level::NeedsYou, now);
        stack.push("failed", Level::Failed, now);
        stack.push("done", Level::Done, now);
        stack.push("review", Level::Review, now);
        let (shown, more) = stack.visible();
        assert_eq!(shown.iter().map(|toast| toast.key.as_str()).collect::<Vec<_>>(), ["needs", "review", "done"]);
        assert_eq!(more, 1);
        // The same key again moves to the top instead of stacking twice.
        stack.push("failed", Level::Failed, now);
        assert_eq!(stack.list.len(), 4);
        assert_eq!(stack.visible().0[1].key, "failed");
        assert!(stack.remove("needs") && !stack.remove("needs"));
    }

    #[test]
    fn timed_toasts_expire_and_hovering_holds_them() {
        let start = Instant::now();
        let mut stack = Toasts::default();
        stack.push("review", Level::Review, start);
        stack.push("done", Level::Done, start);
        stack.push("needs", Level::NeedsYou, start);
        assert!(stack.ticking());
        // The pointer rests on the review toast at 2 s.
        stack.hover("review", true, start + Duration::from_secs(2));
        assert!(stack.expire(start + Duration::from_secs(5)), "done is up at 4 s");
        assert_eq!(stack.list.iter().map(|toast| toast.key.as_str()).collect::<Vec<_>>(), ["needs", "review"]);
        // Held: 4 s left whatever the clock says, until the pointer leaves.
        assert!(!stack.expire(start + Duration::from_secs(60)));
        let review = stack.list.iter().find(|toast| toast.key == "review").unwrap();
        assert!((review.spent(start + Duration::from_secs(60)) - 1.0 / 3.0).abs() < 0.01);
        stack.hover("review", false, start + Duration::from_secs(60));
        assert!(!stack.expire(start + Duration::from_secs(63)));
        assert!(stack.expire(start + Duration::from_secs(64)));
        assert_eq!(stack.list.len(), 1, "sticky stays");
        assert!(!stack.ticking());
        assert_eq!(stack.list[0].spent(start + Duration::from_secs(99)), 0.0);
    }
}
