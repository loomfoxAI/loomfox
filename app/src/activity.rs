//! The sidebar's bell opens Activity: one live row per agent tab, as Orca's. What each row
//! says and whether it is unread comes from the activity log: agents that need you, agents that
//! finished a turn, tasks moved to Review, merges that failed and sessions that ended in an
//! error. The newest 200 events are kept in the app's own folder (see
//! [`crate::ui_state::state_dir`]). Everything here is plain data, so it is tested without a
//! window.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use loomfox_agents::SessionStatus;
use serde::{Deserialize, Serialize};

use crate::ui_state::{ActivityGroup, ActivityOptions, NotificationSettings, NoticeSound};

const FILE: &str = "activity.json";
/// How many events are kept.
pub const KEEP: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// An agent asks for a person: a permission prompt or a question.
    NeedsYou,
    /// An agent finished its turn.
    Finished,
    /// A task moved to Review.
    Review,
    /// A merge stopped on a conflict or an error.
    MergeFailed,
    /// A session's program ended with an error.
    Failed,
}

/// The inbox's state chips: All, Needs you, Working, Failed, Done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    NeedsYou,
    Working,
    Failed,
    Done,
}

impl Filter {
    pub const ALL: [Filter; 5] = [Filter::All, Filter::NeedsYou, Filter::Working, Filter::Failed, Filter::Done];

    /// The filter in the app's language, for what the user reads (`label` names its id).
    pub fn text(self) -> std::borrow::Cow<'static, str> {
        match self {
            Filter::All => t!("activity.filter_all"),
            Filter::NeedsYou => t!("session.state.needs_you"),
            Filter::Working => t!("session.state.working"),
            Filter::Done => t!("session.state.done"),
            Filter::Failed => t!("session.state.failed"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::NeedsYou => "Needs you",
            Filter::Working => "Working",
            Filter::Done => "Done",
            Filter::Failed => "Failed",
        }
    }

    /// Whether an agent row with `status` is listed under this chip.
    pub fn shows(self, status: SessionStatus) -> bool {
        match self {
            Filter::All => true,
            Filter::NeedsYou => status == SessionStatus::NeedsYou,
            Filter::Working => status == SessionStatus::Working,
            Filter::Done => matches!(status, SessionStatus::Ready | SessionStatus::Idle),
            Filter::Failed => status == SessionStatus::Failed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub id: u64,
    /// Unix seconds.
    pub at: i64,
    pub kind: Kind,
    /// The company folder it happened in.
    pub company: String,
    /// The row's folder: a task's, or a project's repository.
    pub path: PathBuf,
    pub project: String,
    /// The task's title, for a task.
    pub task: Option<String>,
    /// A fox id.
    pub fox: Option<String>,
    /// The agent's name ("Claude Code").
    pub agent: Option<String>,
    /// What happened, in a sentence.
    pub text: String,
    #[serde(default)]
    pub read: bool,
    /// The agent row it belongs to ([`Thread::key`]); none for a worktree's own events (Review,
    /// a failed merge), which count for every agent in that worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
}

impl Event {
    fn belongs_to(&self, key: &str, path: &std::path::Path) -> bool {
        match &self.thread {
            Some(thread) => thread == key,
            None => self.path == path,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Log {
    #[serde(default)]
    pub events: Vec<Event>,
    #[serde(default)]
    pub next_id: u64,
    /// Rows marked unread by hand (Mark Unread), by [`Thread::key`].
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub marked_unread: BTreeSet<String>,
    /// Rows taken off the list (Clear from List, Clear completed) and when: one comes back
    /// once something newer happens in it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cleared: BTreeMap<String, i64>,
}

impl Log {
    pub fn load() -> Self {
        crate::ui_state::read(FILE)
    }

    pub fn save(&self) {
        crate::ui_state::write(FILE, self)
    }

    /// Adds `event` (its id and time are set here), keeping the newest [`KEEP`].
    pub fn push(&mut self, mut event: Event) {
        self.next_id += 1;
        event.id = self.next_id;
        event.at = now();
        self.events.push(event);
        if self.events.len() > KEEP {
            let extra = self.events.len() - KEEP;
            self.events.drain(..extra);
        }
    }

    /// Drops events of projects whose folder is gone. Returns whether any were dropped.
    pub fn prune_missing_projects(&mut self) -> bool {
        let before = self.events.len();
        self.events.retain(|event| {
            // `project` is the display name; the folder comes from the row's path. A folder of the
            // user's own outside the company is kept while it is there.
            let projects = std::path::Path::new(&event.company).join("projects");
            match event.path.strip_prefix(&projects).ok().and_then(|rest| rest.components().next()) {
                Some(id) => projects.join(id).is_dir(),
                None => event.path.exists(),
            }
        });
        before != self.events.len()
    }

    pub fn mark_all_read(&mut self, company: &str) {
        for event in self.events.iter_mut().filter(|event| event.company == company) {
            event.read = true;
        }
    }

    /// The newest event of the row `key` in worktree `path`.
    pub fn latest(&self, key: &str, path: &std::path::Path) -> Option<&Event> {
        self.events.iter().rev().find(|event| event.belongs_to(key, path))
    }

    /// Whether the row has an unread event, or was marked unread.
    pub fn thread_unread(&self, key: &str, path: &std::path::Path) -> bool {
        self.marked_unread.contains(key) || self.events.iter().any(|event| !event.read && event.belongs_to(key, path))
    }

    pub fn mark_thread_read(&mut self, key: &str, path: &std::path::Path) {
        self.marked_unread.remove(key);
        for event in self.events.iter_mut().filter(|event| event.belongs_to(key, path)) {
            event.read = true;
        }
    }

    pub fn mark_thread_unread(&mut self, key: &str) {
        self.marked_unread.insert(key.to_string());
    }

    /// Takes the row off the list (and reads it) until something newer than `at` happens in it.
    /// The newest [`KEEP`] are remembered.
    pub fn clear_thread(&mut self, key: &str, path: &std::path::Path, at: i64) {
        self.mark_thread_read(key, path);
        self.cleared.insert(key.to_string(), at);
        while self.cleared.len() > KEEP {
            let Some(oldest) = self.cleared.iter().min_by_key(|(_, at)| **at).map(|(key, _)| key.clone()) else { break };
            self.cleared.remove(&oldest);
        }
    }

    /// Whether a row last active at `at` stays off the list.
    pub fn is_cleared(&self, key: &str, at: i64) -> bool {
        self.cleared.get(key).is_some_and(|cleared| *cleared >= at)
    }
}

/// One agent tab as Activity lists it: its live status, and what the log says about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    /// The tab's session file when it has one (it outlives the app), else the tab itself.
    pub key: String,
    /// The worktree it runs in.
    pub path: PathBuf,
    pub project: String,
    pub project_id: String,
    /// The worktree's name: its task, its worker's folder or its branch.
    pub worktree: String,
    /// The agent's id (its logo) and name.
    pub agent_id: String,
    pub agent: String,
    pub title: String,
    pub status: SessionStatus,
    /// Its last message: what it asked, how its turn ended.
    pub detail: String,
    /// When it last changed (Unix seconds).
    pub at: i64,
    pub unread: bool,
}

/// The bell's counts, as Orca's: agents that need you and agents at work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Badge {
    pub needs: usize,
    pub working: usize,
    pub unread: usize,
}

impl Badge {
    pub fn of(threads: &[Thread]) -> Self {
        let mut badge = Badge::default();
        for thread in threads {
            match thread.status {
                SessionStatus::NeedsYou => badge.needs += 1,
                SessionStatus::Working => badge.working += 1,
                _ => {},
            }
            badge.unread += usize::from(thread.unread);
        }
        badge
    }

    /// The tooltip's second line: "Needs You: N", else "Working: N", else nothing.
    pub fn summary(self) -> Option<String> {
        if self.needs > 0 {
            Some(t!("activity.summary_needs", count = self.needs).into())
        } else if self.working > 0 {
            Some(t!("activity.summary_working", count = self.working).into())
        } else {
            None
        }
    }
}

/// The rows to list, newest first: the chip, the options' filters, the search, and nothing
/// cleared.
pub fn visible(threads: &[Thread], filter: Filter, options: &ActivityOptions, query: &str, log: &Log) -> Vec<Thread> {
    let query = query.trim().to_lowercase();
    let mut shown: Vec<Thread> = threads
        .iter()
        .filter(|thread| filter.shows(thread.status))
        .filter(|thread| !options.unread_only || thread.unread)
        .filter(|thread| options.projects.is_empty() || options.projects.contains(&thread.project_id))
        .filter(|thread| {
            query.is_empty()
                || [&thread.title, &thread.detail, &thread.agent, &thread.worktree, &thread.project]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&query))
        })
        .filter(|thread| !log.is_cleared(&thread.key, thread.at))
        .cloned()
        .collect();
    shown.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.key.cmp(&b.key)));
    shown
}

/// Status headings in the order they matter.
fn status_heading(status: SessionStatus) -> (u8, std::borrow::Cow<'static, str>) {
    match status {
        SessionStatus::NeedsYou => (0, t!("session.state.needs_you")),
        SessionStatus::Working => (1, t!("session.state.working")),
        SessionStatus::Failed => (2, t!("session.state.failed")),
        SessionStatus::Ready | SessionStatus::Idle => (3, t!("session.state.done")),
    }
}

/// `threads` (already in order) under Group by's headings; None is one group without one.
/// Other groups keep the order of their newest row.
pub fn group(threads: Vec<Thread>, by: ActivityGroup) -> Vec<(String, Vec<Thread>)> {
    let heading = |thread: &Thread| -> String {
        match by {
            ActivityGroup::None => String::new(),
            ActivityGroup::Status => status_heading(thread.status).1.to_string(),
            ActivityGroup::Project => thread.project.clone(),
            ActivityGroup::Worktree => thread.worktree.clone(),
            ActivityGroup::Agent => thread.agent.clone(),
        }
    };
    let mut groups: Vec<(String, Vec<Thread>)> = Vec::new();
    for thread in threads {
        let name = heading(&thread);
        match groups.iter_mut().find(|(heading, _)| *heading == name) {
            Some((_, rows)) => rows.push(thread),
            None => groups.push((name, vec![thread])),
        }
    }
    if by == ActivityGroup::Status {
        groups.sort_by_key(|(_, rows)| status_heading(rows[0].status).0);
    }
    groups
}

/// Rows whose status counts as done, for Clear completed.
pub fn completed(thread: &Thread) -> bool {
    matches!(thread.status, SessionStatus::Ready | SessionStatus::Idle)
}

/// What a notification is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    NeedsInput,
    Complete,
    Failed,
    Bell,
    /// Settings' Send test notification: always sent.
    Test,
}

impl Notice {
    pub fn title(self) -> &'static str {
        match self {
            Notice::NeedsInput => "Agent needs input",
            Notice::Complete => "Agent task complete",
            Notice::Failed => "Agent failed",
            Notice::Bell => "Terminal bell",
            Notice::Test => "Loomfox notifications are on",
        }
    }
}

/// Whether `notice` reaches the system's notifications: its setting is on, Do Not Disturb is
/// off, the worktree isn't muted, and (with Suppress while focused) it isn't the tab you are looking at.
pub fn should_notify(settings: &NotificationSettings, notice: Notice, muted: bool, looked_at: bool) -> bool {
    if notice == Notice::Test {
        return true;
    }
    let wanted = match notice {
        Notice::NeedsInput => settings.needs_input,
        Notice::Failed => settings.task_complete,
        // A finished turn: the matrix's Done row.
        Notice::Complete => settings.macos_done,
        Notice::Bell => settings.terminal_bell,
        Notice::Test => true,
    };
    settings.enabled && !settings.do_not_disturb && wanted && !muted && !(settings.suppress_focused && looked_at)
}

/// The sound picker's list, as Settings › Notifications shows it (then "Add your own…").
pub const SOUND_CHOICES: [&str; 6] = ["Chime", "Glass", "Ping", "Pop", "Purr", "Tink"];

/// How long after one notice's sound another stays quiet, unless it is more urgent.
pub const SOUND_WINDOW: std::time::Duration = std::time::Duration::from_millis(1500);

/// The system sound (in `/System/Library/Sounds`) a picker name plays. macOS has no Chime or
/// Bonk: Chime plays Glass and Bonk plays Basso.
pub fn system_sound(name: &str) -> &str {
    match name {
        "Chime" => "Glass",
        "Bonk" => "Basso",
        other => other,
    }
}

impl Notice {
    /// Which goes first when several notices sound at once: Needs you, then Failures, then the rest.
    fn urgency(self) -> u8 {
        match self {
            Notice::NeedsInput => 2,
            Notice::Failed => 1,
            _ => 0,
        }
    }
}

/// The sound `notice` plays: only when it is posted ([`should_notify`]), Sound is on and its
/// type has one. A finished turn sounds while the Done row has a toast or a banner (its banner
/// is off by default, its sound isn't). The bell and the test have none.
pub fn sound_for(settings: &NotificationSettings, notice: Notice, muted: bool, looked_at: bool) -> Option<&NoticeSound> {
    let done = NotificationSettings { macos_done: settings.toast_done || settings.macos_done, ..settings.clone() };
    let settings_for = if notice == Notice::Complete { &done } else { settings };
    if !settings.sound || !should_notify(settings_for, notice, muted, looked_at) {
        return None;
    }
    notice_sound(settings, notice)
}

/// `notice`'s type's sound, if it has one (whether or not it would be posted).
pub fn notice_sound(settings: &NotificationSettings, notice: Notice) -> Option<&NoticeSound> {
    let sound = match notice {
        Notice::NeedsInput => &settings.needs_you_sound,
        Notice::Failed => &settings.failures_sound,
        Notice::Complete => &settings.done_sound,
        Notice::Bell | Notice::Test => return None,
    };
    (*sound != NoticeSound::None).then_some(sound)
}

/// Of the notices that sounded together (`batch`), the one to play: the most urgent, unless a
/// sound played within [`SOUND_WINDOW`] (`last`, when and for what) that was at least as urgent.
pub fn coalesce_sound(
    last: Option<(std::time::Instant, Notice)>,
    batch: &[Notice],
    now: std::time::Instant,
) -> Option<Notice> {
    let pick = batch.iter().copied().max_by_key(|notice| notice.urgency())?;
    match last {
        Some((at, played)) if now.saturating_duration_since(at) < SOUND_WINDOW && played.urgency() >= pick.urgency() => None,
        _ => Some(pick),
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}

/// The inbox's time column: [`loomfox_core::time::short_age`].
pub fn ago(at: i64, now: i64) -> String {
    loomfox_core::time::short_age((now - at).max(0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_of_a_gone_project_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().to_string_lossy().to_string();
        std::fs::create_dir_all(dir.path().join("projects/booking")).unwrap();
        let mut log = Log::default();
        // Display names differ from the folders: the folder decides.
        for (id, name) in [("booking", "Clinic bookings"), ("clinic-portal", "Clinic portal")] {
            log.push(Event {
                company: company.clone(),
                project: name.into(),
                path: dir.path().join("projects").join(id).join("repo"),
                ..event(&company, Kind::Finished)
            });
        }
        let outside = dir.path().join("own-folder");
        std::fs::create_dir(&outside).unwrap();
        log.push(Event { company: company.clone(), path: outside, ..event(&company, Kind::Finished) });
        log.push(Event { company: company.clone(), path: dir.path().join("gone"), ..event(&company, Kind::Finished) });
        assert!(log.prune_missing_projects());
        assert_eq!(log.events.len(), 2);
        assert_eq!(log.events[0].project, "Clinic bookings");
        assert!(log.events[1].path.ends_with("own-folder"));
        assert!(!dir.path().join("projects/clinic-portal").exists());
    }

    fn event(company: &str, kind: Kind) -> Event {
        Event {
            id: 0,
            at: 0,
            kind,
            company: company.into(),
            path: PathBuf::from("/l/booking/work/1-fix-the-calendar"),
            project: "booking".into(),
            task: Some("Fix the booking calendar's time zones".into()),
            fox: Some("ren".into()),
            agent: Some("Claude Code".into()),
            text: "Claude Code needs your permission to run npm test".into(),
            read: false,
            thread: None,
        }
    }

    #[test]
    fn the_log_keeps_the_newest_and_counts_unread_per_company() {
        let mut log = Log::default();
        for _ in 0..KEEP + 5 {
            log.push(event("/c/kitsune", Kind::NeedsYou));
        }
        log.push(event("/c/den", Kind::Failed));
        assert_eq!(log.events.len(), KEEP);
        assert_eq!(log.events.last().unwrap().id, KEEP as u64 + 6);
        let unread = |log: &Log, company: &str| log.events.iter().filter(|e| e.company == company && !e.read).count();
        assert_eq!((unread(&log, "/c/kitsune"), unread(&log, "/c/den")), (KEEP - 1, 1));
        log.mark_all_read("/c/kitsune");
        assert_eq!((unread(&log, "/c/kitsune"), unread(&log, "/c/den")), (0, 1));
    }

    #[test]
    fn chips_and_times_read_like_the_inbox() {
        assert!(Filter::Done.shows(SessionStatus::Ready) && Filter::Done.shows(SessionStatus::Idle));
        assert!(Filter::Failed.shows(SessionStatus::Failed) && !Filter::Failed.shows(SessionStatus::NeedsYou));
        assert!(Filter::NeedsYou.shows(SessionStatus::NeedsYou) && !Filter::NeedsYou.shows(SessionStatus::Working));
        assert!(Filter::All.shows(SessionStatus::Working));
        assert!(Filter::Working.shows(SessionStatus::Working) && !Filter::Working.shows(SessionStatus::Ready));
        assert_eq!([ago(100, 130), ago(0, 300), ago(0, 7_200), ago(0, 172_800)], ["now", "5m", "2h", "2d"]);
    }

    fn thread(key: &str, status: SessionStatus, at: i64) -> Thread {
        Thread {
            key: key.into(),
            path: PathBuf::from(format!("/l/site/work/{key}")),
            project: "Site".into(),
            project_id: "site".into(),
            worktree: format!("Task {key}"),
            agent_id: "claude".into(),
            agent: "Claude Code".into(),
            title: format!("Fix {key}"),
            status,
            detail: String::new(),
            at,
            unread: false,
        }
    }

    #[test]
    fn the_bell_counts_needs_you_before_working() {
        let mut threads =
            vec![thread("a", SessionStatus::Working, 1), thread("b", SessionStatus::Working, 2), thread("c", SessionStatus::Ready, 3)];
        let badge = Badge::of(&threads);
        assert_eq!((badge.needs, badge.working, badge.unread), (0, 2, 0));
        assert_eq!(badge.summary().as_deref(), Some("Working: 2"));
        threads.push(thread("d", SessionStatus::NeedsYou, 4));
        let badge = Badge::of(&threads);
        assert_eq!(badge.summary().as_deref(), Some("Needs You: 1"));
        assert_eq!(Badge::of(&[thread("e", SessionStatus::Idle, 0)]).summary(), None);
    }

    #[test]
    fn rows_filter_by_chip_unread_project_search_and_clearing() {
        let mut threads = vec![
            thread("a", SessionStatus::NeedsYou, 10),
            thread("b", SessionStatus::Ready, 30),
            thread("c", SessionStatus::Failed, 20),
        ];
        threads[1].unread = true;
        threads[2].project_id = "api".into();
        threads[2].detail = "ended with code 2".into();
        let mut log = Log::default();
        let all = ActivityOptions::default();
        let keys = |rows: Vec<Thread>| rows.into_iter().map(|row| row.key).collect::<Vec<_>>();
        assert_eq!(keys(visible(&threads, Filter::All, &all, "", &log)), ["b", "c", "a"], "newest first");
        assert_eq!(keys(visible(&threads, Filter::Done, &all, "", &log)), ["b"]);
        assert_eq!(keys(visible(&threads, Filter::Failed, &all, "", &log)), ["c"]);
        let unread = ActivityOptions { unread_only: true, ..Default::default() };
        assert_eq!(keys(visible(&threads, Filter::All, &unread, "", &log)), ["b"]);
        let api = ActivityOptions { projects: vec!["api".into()], ..Default::default() };
        assert_eq!(keys(visible(&threads, Filter::All, &api, "", &log)), ["c"]);
        assert_eq!(keys(visible(&threads, Filter::All, &all, " CODE 2", &log)), ["c"], "search reads the message too");
        log.clear_thread("b", &threads[1].path, 30);
        assert_eq!(keys(visible(&threads, Filter::All, &all, "", &log)), ["c", "a"]);
        threads[1].at = 31;
        assert_eq!(keys(visible(&threads, Filter::All, &all, "", &log)), ["b", "c", "a"], "something newer brings it back");
    }

    #[test]
    fn rows_group_by_status_project_worktree_and_agent() {
        let mut threads = vec![
            thread("a", SessionStatus::Ready, 40),
            thread("b", SessionStatus::NeedsYou, 30),
            thread("c", SessionStatus::Working, 20),
            thread("d", SessionStatus::Idle, 10),
        ];
        threads[2].project = "API".into();
        threads[3].agent = "Codex".into();
        threads[3].worktree = "Task a".into();
        let heads = |groups: Vec<(String, Vec<Thread>)>| {
            groups.into_iter().map(|(name, rows)| (name, rows.len())).collect::<Vec<_>>()
        };
        assert_eq!(heads(group(threads.clone(), ActivityGroup::None)), [(String::new(), 4)]);
        assert_eq!(
            heads(group(threads.clone(), ActivityGroup::Status)),
            [("Needs you".into(), 1), ("Working".into(), 1), ("Done".into(), 2)]
        );
        assert_eq!(heads(group(threads.clone(), ActivityGroup::Project)), [("Site".into(), 3), ("API".into(), 1)]);
        assert_eq!(heads(group(threads.clone(), ActivityGroup::Worktree))[0], ("Task a".into(), 2));
        assert_eq!(heads(group(threads, ActivityGroup::Agent)), [("Claude Code".into(), 3), ("Codex".into(), 1)]);
    }

    #[test]
    fn unread_follows_the_rows_events_and_marks() {
        let mut log = Log::default();
        let path = PathBuf::from("/l/booking/work/1-fix-the-calendar");
        log.push(Event { thread: Some("s1".into()), ..event("/c/k", Kind::NeedsYou) });
        // A worktree's own event (Review) counts for each agent in it.
        log.push(event("/c/k", Kind::Review));
        assert!(log.thread_unread("s1", &path) && log.thread_unread("s2", &path));
        assert!(!log.thread_unread("s3", std::path::Path::new("/elsewhere")), "s1's event is only s1's");
        assert_eq!(log.latest("s2", &path).map(|event| event.kind), Some(Kind::Review));
        log.mark_thread_read("s1", &path);
        assert!(!log.thread_unread("s1", &path) && !log.thread_unread("s2", &path));
        log.mark_thread_unread("s2");
        assert!(log.thread_unread("s2", &path) && !log.thread_unread("s1", &path));
        log.clear_thread("s2", &path, 5);
        assert!(!log.thread_unread("s2", &path) && log.is_cleared("s2", 5) && !log.is_cleared("s2", 6));
        // Older files, without the marks, still load.
        let old: Log = serde_json::from_str(r#"{"events":[],"next_id":3}"#).unwrap();
        assert_eq!(old.next_id, 3);
    }

    #[test]
    fn notifications_follow_settings_mutes_and_focus() {
        let on = NotificationSettings::default();
        assert!(should_notify(&on, Notice::NeedsInput, false, false));
        assert!(should_notify(&on, Notice::Failed, false, false), "failures go with task complete");
        assert!(!should_notify(&on, Notice::Bell, false, false), "the bell is off by default");
        assert!(!should_notify(&on, Notice::Complete, true, false), "a muted worktree is quiet");
        assert!(!should_notify(&on, Notice::NeedsInput, false, true), "not for the tab you look at");
        let loud = NotificationSettings { suppress_focused: false, ..on.clone() };
        assert!(should_notify(&loud, Notice::NeedsInput, false, true));
        let off = NotificationSettings { enabled: false, ..on.clone() };
        assert!(!should_notify(&off, Notice::NeedsInput, false, false));
        assert!(should_notify(&off, Notice::Test, true, true), "the test always goes");
        let quiet = NotificationSettings { task_complete: false, ..on.clone() };
        assert!(!should_notify(&quiet, Notice::Failed, false, false));
        assert!(!should_notify(&on, Notice::Complete, false, false), "a finished turn has no banner unless the Done row asks");
        let done = NotificationSettings { macos_done: true, ..on.clone() };
        assert!(should_notify(&done, Notice::Complete, false, false));
        let dnd = NotificationSettings { do_not_disturb: true, ..on };
        assert!(!should_notify(&dnd, Notice::NeedsInput, false, false), "Do Not Disturb holds everything");
        assert!(should_notify(&dnd, Notice::Test, false, false), "but the test still goes");
    }

    #[test]
    fn sounds_play_only_for_posted_notices() {
        let on = NotificationSettings::default();
        assert_eq!(sound_for(&on, Notice::NeedsInput, false, false), Some(&NoticeSound::named("Chime")));
        assert_eq!(sound_for(&on, Notice::Failed, false, false), Some(&NoticeSound::named("Bonk")));
        assert_eq!(sound_for(&on, Notice::Complete, false, false), Some(&NoticeSound::named("Pop")));
        assert_eq!(sound_for(&on, Notice::Test, false, false), None, "the test has no sound");
        let bell = NotificationSettings { terminal_bell: true, ..on.clone() };
        assert_eq!(sound_for(&bell, Notice::Bell, false, false), None, "the bell has no row");
        assert_eq!(sound_for(&on, Notice::NeedsInput, true, false), None, "a muted worktree is quiet");
        assert_eq!(sound_for(&on, Notice::NeedsInput, false, true), None, "so is the tab you look at");
        let dnd = NotificationSettings { do_not_disturb: true, ..on.clone() };
        assert_eq!(sound_for(&dnd, Notice::NeedsInput, false, false), None, "Do Not Disturb silences it");
        let off = NotificationSettings { enabled: false, ..on.clone() };
        assert_eq!(sound_for(&off, Notice::Failed, false, false), None);
        let quiet = NotificationSettings { toast_done: false, ..on.clone() };
        assert_eq!(sound_for(&quiet, Notice::Complete, false, false), None, "a type that is off is silent");
        let mute = NotificationSettings { sound: false, ..on.clone() };
        assert_eq!(sound_for(&mute, Notice::NeedsInput, false, false), None, "the Sound switch");
        let none = NotificationSettings { done_sound: NoticeSound::None, ..on };
        assert_eq!(sound_for(&none, Notice::Complete, false, false), None);
    }

    #[test]
    fn sounds_together_play_the_most_urgent_once() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let all = [Notice::Complete, Notice::NeedsInput, Notice::Failed];
        assert_eq!(coalesce_sound(None, &all, now), Some(Notice::NeedsInput));
        assert_eq!(coalesce_sound(None, &[Notice::Complete, Notice::Failed], now), Some(Notice::Failed));
        assert_eq!(coalesce_sound(None, &[], now), None);
        let just = Some((now, Notice::Failed));
        let soon = now + Duration::from_millis(800);
        assert_eq!(coalesce_sound(just, &[Notice::Complete], soon), None, "inside the window");
        assert_eq!(coalesce_sound(just, &[Notice::Failed], soon), None, "as urgent: still one sound");
        assert_eq!(coalesce_sound(just, &[Notice::NeedsInput], soon), Some(Notice::NeedsInput), "more urgent goes through");
        assert_eq!(coalesce_sound(just, &[Notice::Complete], now + SOUND_WINDOW), Some(Notice::Complete), "after the window");
    }

    #[test]
    fn picker_names_are_system_sounds() {
        // /System/Library/Sounds on macOS 15 and 26.
        const SYSTEM: [&str; 14] =
            ["Basso", "Blow", "Bottle", "Frog", "Funk", "Glass", "Hero", "Morse", "Ping", "Pop", "Purr", "Sosumi", "Submarine", "Tink"];
        assert_eq!(system_sound("Chime"), "Glass");
        assert_eq!(system_sound("Bonk"), "Basso");
        assert_eq!(system_sound("Tink"), "Tink");
        for name in SOUND_CHOICES.iter().chain(&["Bonk"]) {
            assert!(SYSTEM.contains(&system_sound(name)), "{name} has no system sound");
        }
    }
}
