//! Needs you's approval page: who asks and what for, what approving does (requester → the task
//! → who does it, when that is known), the plan it is a step of with the other steps filed with
//! it, who gets the work and the approval's details beside it, and the decision at the bottom:
//! a note, Approve (⌘↵), Request changes (R, then ⌘↵ to send or Esc), Ask the one who asks (Q,
//! then ⌘↵ to send or Esc: the approval stays waiting, and their answer shows above the
//! decision), Decline, and approving every waiting step of the plan at once. A decided approval
//! shows what happened instead. ‹ › and J / K step through what waits on you.
//!
//! Only what the files hold is shown: nothing here makes a task, sends a note or predicts an id.

use std::cell::Cell;
use std::path::Path;

use gpui::{AnyElement, Context, Div, Entity, FocusHandle, Focusable, FontWeight, Hsla, Window, div, prelude::*, px};
use loomfox_core::approval::{Approval, Carried, Kind, Status};
use loomfox_core::fox::GOD;

use crate::data::{CompanyView, FoxView, TaskRow};
use crate::shell::Shell;
use crate::shell::molecules::foxes::LinkLook;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::foxes::{fox_badge, you_avatar};
use crate::shell::molecules::task_state::glyph_badge;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{Page, dollars, error_line, limit_usd, manager_name, probed_wide, quiet};
use crate::tokens::brand;
use crate::tokens::icons::{ARROW_RIGHT, CHECK, CHEVRON_LEFT, CHEVRON_RIGHT, FOLDER, SQUARE, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::kbd::Kbd;
use crate::ui::popover::Side;

/// The approval page's own state.
/// How far an Allow on a folder request reaches, narrowest first: you pick a wider one on the
/// request's page, on purpose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FolderLevel {
    /// The bots waiting, in this folder only.
    #[default]
    Folder,
    /// The bots waiting, in all the company's channel folders.
    Bots,
    /// Every bot of the company, now and later.
    Everyone,
}

#[derive(Default)]
pub(in crate::shell) struct DetailUi {
    /// The chat a request was opened from (its card or its toast), by its number: its page's
    /// Back goes there, and so does answering it.
    pub came_from: Option<(u32, Page)>,
    /// The page's focus: it takes J / K, R, ⌘↵ and Esc.
    pub focus: Option<FocusHandle>,
    /// Focus the page on its next draw (it was just opened, or stepped to).
    pub focus_next: Cell<bool>,
    /// The note for the approval shown, by its number: kept as its decision note.
    pub note: Option<(u32, Entity<TextInput>)>,
    /// Request changes is open: the note says what should change.
    pub changes: bool,
    /// Ask is open: the note is a question for the one who asks; sending decides nothing.
    pub asking: bool,
    /// The Project row's Link… menu is open.
    pub project_open: bool,
    /// The folder request (by its number) whose Allow you chose to make wider than the folder
    /// it names; any other is for only the bots waiting on it, in that folder.
    pub folder_level: Option<(u32, FolderLevel)>,
    /// The decision being made is the page's own Allow button: the only one that can carry the
    /// choice of every bot.
    pub deciding_here: bool,
    /// The page's Always allow button is the decision being made: a rule for that bot and that
    /// exact command, as well as this call.
    pub always_here: bool,
    /// How your last question on an approval reached the one who asks, by its number:
    /// "Reed was woken to read it".
    pub reached: std::collections::HashMap<u32, String>,
    /// A file it names, open in the viewer over the page.
    pub file: Option<Entity<crate::shell::organisms::viewer::FileViewer>>,
    /// The decisions in flight, and the key guard after each.
    pub decisions: DecideGuard,
}

/// How long after a decision a key or button press waits before it decides again. Deciding
/// moves the selection on to the next request, so a quick second press would otherwise decide
/// a request you never saw.
pub(in crate::shell) const DECIDE_GUARD_MS: u64 = 400;

/// Decisions in flight, by company folder and approval number, and when the last one was made.
/// Every decision passes [`Self::begin`] (a repeat while one is in flight is dropped); presses
/// also wait [`DECIDE_GUARD_MS`] after the last one ([`Self::ready`]). Times are milliseconds
/// from any fixed point, passed in.
#[derive(Default)]
pub(in crate::shell) struct DecideGuard {
    in_flight: std::collections::HashSet<(std::path::PathBuf, u32)>,
    last: Option<u64>,
}

impl DecideGuard {
    /// Starts deciding approval `n` of `company`: false (decide nothing) while it already is.
    pub fn begin(&mut self, company: &Path, n: u32, now: u64) -> bool {
        let fresh = self.in_flight.insert((company.to_path_buf(), n));
        if fresh {
            self.last = Some(now);
        }
        fresh
    }

    /// The decision on approval `n` of `company` landed (or failed): the guard runs from now.
    pub fn finish(&mut self, company: &Path, n: u32, now: u64) {
        if self.in_flight.remove(&(company.to_path_buf(), n)) {
            self.last = Some(now);
        }
    }

    /// Whether approval `n` of `company` is being decided: its buttons show it and wait.
    pub fn busy(&self, company: &Path, n: u32) -> bool {
        self.in_flight.contains(&(company.to_path_buf(), n))
    }

    /// Starts the guard again from `now`: something new to answer was just put in front of you.
    pub fn settle(&mut self, now: u64) {
        self.last = Some(now);
    }

    /// Whether a press may decide now: the guard after the last decision has run out.
    pub fn ready(&self, now: u64) -> bool {
        self.last.is_none_or(|last| now.saturating_sub(last) >= DECIDE_GUARD_MS)
    }
}

/// A command request a bot's agent filed through its permission hook: its own buttons (Allow
/// once, Deny), no folder choices.
pub(in crate::shell) fn command_ask(item: &Approval) -> Option<&loomfox_core::approval::AccessRequest> {
    item.access.as_ref().filter(|ask| item.kind == Kind::Access && ask.kind == loomfox_core::approval::AccessKind::Command)
}

/// Now, in milliseconds, for [`DecideGuard`].
pub(in crate::shell) fn now_ms() -> u64 {
    #[cfg(test)]
    if let Some(ms) = test_clock::now() {
        return ms;
    }
    wall_ms()
}

fn wall_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

/// In tests the press guard's clock can stand still and be moved on by hand, so a press lands
/// at the time the test says, however long a loaded machine took to get there. Each test runs
/// on its own thread, so one test's clock never touches another's.
#[cfg(test)]
pub(in crate::shell) mod test_clock {
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<Option<u64>> = const { Cell::new(None) };
    }

    /// Stops the clock where it is now (once; later calls leave it where it stands).
    pub fn freeze() {
        NOW.with(|now| {
            if now.get().is_none() {
                now.set(Some(super::wall_ms()));
            }
        });
    }

    /// Moves the stopped clock on by `ms`, stopping it first if it runs.
    pub fn advance(ms: u64) {
        freeze();
        NOW.with(|now| now.set(now.get().map(|at| at + ms)));
    }

    pub(super) fn now() -> Option<u64> {
        NOW.with(Cell::get)
    }
}

/// Where your questions on a waiting approval stand, for its pill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum QuestionState {
    /// Asked, and the one who asks is mid-turn: "Reed is answering".
    Answering,
    /// Asked; no turn of theirs is going yet.
    Asked,
    /// Every question has its answer.
    Answered,
}

/// Whether you can ask the one who asks before deciding: a bot asked (not you, a run with no
/// bot, or a workflow) and it still waits.
pub(in crate::shell) fn can_ask(item: &Approval) -> bool {
    item.kind != Kind::Access
        && !item.status.decided()
        && item.workflow.is_none()
        && item.requested_by != GOD
        && loomfox_core::approval::requester_words(&item.requested_by).is_none()
}

/// A file an approval names, as its chip shows it: where it is (the names are relative to the
/// company folder), its name, and whether it is there.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct FileChip {
    pub path: std::path::PathBuf,
    pub name: String,
    pub exists: bool,
}

pub(in crate::shell) fn file_chip(company: &std::path::Path, file: &str) -> FileChip {
    let path = company.join(file);
    let name = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_else(|| file.to_string());
    let exists = path.exists();
    FileChip { path, name, exists }
}

/// Whether the in-app viewer shows `path` (a picture or text); else it is shown in Finder.
pub(in crate::shell) fn opens_in_viewer(path: &std::path::Path) -> bool {
    use crate::shell::organisms::viewer::{Content, load};
    path.is_file() && matches!(load(path), Content::Text { .. } | Content::Image)
}

/// A step that starts a task, as a goal's plan files them ("Start: …").
fn starts_task(item: &Approval) -> bool {
    loomfox_core::decided::starts_task(item)
}

/// What followed the decision ([`loomfox_core::decided::follow_up`]), as the approval records
/// it: the task made and who has it, or that the one who asked was told, and why a run didn't
/// start. None before anything followed (or when nothing does). `name` gives a fox's name.
fn follow_up_line(item: &Approval, task: Option<&str>, name: &dyn Fn(&str) -> String) -> Option<String> {
    let asker = name(&item.requested_by);
    let step = starts_task(item);
    let mut line = match (item.status, task, item.assignee.as_deref()) {
        (Status::Approved, Some(task), Some(assignee)) if step => {
            let assignee = name(assignee);
            let mut line = t!("appr.made_gave", asker = asker, task = task, assignee = assignee).into_owned();
            if item.not_started.is_none() {
                line.push_str(&t!("appr.started_on_it", assignee = assignee));
            }
            if item.told.is_some() {
                line.push_str(&t!("appr.note_went_also", who = asker));
            }
            line
        },
        _ => {
            let told = item.told.as_deref().map(name)?;
            let noted = item.decision_note.is_some();
            match item.status {
                Status::ChangesRequested if step && noted => t!("appr.told_note_wait", who = told).into_owned(),
                Status::ChangesRequested if step => t!("appr.told_wait", who = told).into_owned(),
                Status::Approved if step => t!("appr.nobody_given", who = told).into_owned(),
                Status::Approved => t!("appr.note_went", who = told).into_owned(),
                _ if noted => t!("appr.told_note", who = told).into_owned(),
                _ => t!("appr.told", who = told).into_owned(),
            }
        },
    };
    if let Some(why) = &item.not_started {
        line.push_str(&t!("appr.nothing_started", why = why));
    }
    Some(line)
}

/// Your earlier answers that didn't go through, one line each, oldest first; None when there
/// were none.
fn approval_tries(item: &Approval, now: u64, theme: &Theme) -> Option<AnyElement> {
    if item.tries.is_empty() {
        return None;
    }
    let lines = item.tries.iter().map(|each| {
        let at = loomfox_core::time::parse_rfc3339(&each.at).map(|at| clock(at, now)).unwrap_or_default();
        div().text_size(px(13.0)).text_color(theme.muted_foreground).child(t!("appr.tried_before", at = at, why = sentence(&plain_reason(&each.reason))).into_owned())
    });
    Some(probed_wide("approval-tries", div().flex().flex_col().gap(px(4.0)).children(lines)).into_any_element())
}

/// How far your answer got when it isn't all done, in words: still going, didn't go through
/// (who didn't get the message, and whose mailbox failed), or not known. None once it is done.
/// `name` gives a mailbox's owner by its handle (`worker:theo`).
pub(in crate::shell) fn carried_line(item: &Approval, name: &dyn Fn(&str) -> String) -> Option<String> {
    let carried = item.carried();
    let missing: Vec<String> = item
        .outcome
        .as_ref()
        .map(|outcome| outcome.to.iter().filter(|to| !outcome.sent.contains(to)).map(|handle| name(handle)).collect())
        .unwrap_or_default();
    let mut line = match carried {
        Carried::Done => return None,
        Carried::Doing => t!("appr.carrying").into_owned(),
        // Sent one at a time, in order: the first not sent is the one that failed.
        Carried::Failed if !missing.is_empty() => {
            t!("appr.not_got", who = crate::shell::templates::companies::and_list(&missing), first = missing[0]).into_owned()
        },
        Carried::Failed => t!("appr.not_through_plain").into_owned(),
        Carried::Unknown => t!("appr.unknown").into_owned(),
        Carried::CantCheck => t!("appr.cant_check").into_owned(),
    };
    if carried != Carried::Failed
        && let Some((sent, all)) = loomfox_core::approval::outcome::sent_of(item)
    {
        line.push(' ');
        line.push_str(&t!("appr.sent_of", sent = sent, all = all));
    }
    Some(line)
}

/// The error behind an answer that didn't go through (a file by its name), for the small line
/// under the plain words. None unless it failed.
pub(in crate::shell) fn carried_detail(item: &Approval) -> Option<String> {
    let outcome = item.outcome.as_ref().filter(|_| item.carried() == Carried::Failed)?;
    Some(plain_reason(&outcome.reason)).filter(|reason| !reason.trim().is_empty())
}

/// The owner of a mailbox, by its handle: a bot's name, "you", or the handle itself.
pub(in crate::shell) fn mailbox_owner(company: &CompanyView, handle: &str) -> String {
    match loomfox_core::mail::Mailbox::parse(handle) {
        Some(loomfox_core::mail::Mailbox::Worker(id)) => company.profile(&id).map(|fox| fox.name.clone()).unwrap_or(id),
        Some(loomfox_core::mail::Mailbox::God) => t!("common.you").into_owned(),
        _ => handle.to_string(),
    }
}

/// The pill of an answered approval: its status once what follows is done, else how far that
/// got ("Didn't go through", "Being carried out", "Not sure it went through").
pub(in crate::shell) fn outcome_glyph(item: &Approval) -> (Glyph, String) {
    match item.carried() {
        Carried::Done => status_glyph(item.status),
        Carried::Doing => (Glyph::Working, t!("appr.pill_doing").into_owned()),
        Carried::Failed => (Glyph::Failed, t!("appr.pill_failed").into_owned()),
        Carried::Unknown | Carried::CantCheck => (Glyph::Interrupted, t!("appr.pill_unsure").into_owned()),
    }
}

/// `text` ending as a sentence does, so another can follow it.
fn sentence(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() || text.ends_with(['.', '!', '?', '。']) { text.to_string() } else { format!("{text}.") }
}

/// Why something didn't go through, as the page says it: a file named by its name, never its
/// whole path.
pub(in crate::shell) fn plain_reason(reason: &str) -> String {
    reason
        .split(' ')
        .map(|word| {
            let bare = word.trim_end_matches([':', ',', '.', ')']);
            let path = std::path::Path::new(bare);
            if bare.len() > 1 && (bare.starts_with('/') || bare.starts_with('~') || path.is_absolute()) {
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                format!("{name}{}", &word[bare.len()..])
            } else {
                word.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What the page's heading reads: the title, without "Start: " on a step that starts a task
/// (the line above says so).
pub(in crate::shell) fn heading(item: &Approval) -> &str {
    if starts_task(item) { item.title.strip_prefix("Start: ").unwrap_or(&item.title) } else { &item.title }
}

/// What the one who asks wants, after their name: "wants a task started", "wants to publish".
pub(in crate::shell) fn asks_phrase(item: &Approval) -> String {
    let key = match item.kind {
        Kind::Publish => "appr.wants_publish",
        Kind::Hire => "appr.wants_hire",
        Kind::Budget => "appr.wants_budget",
        Kind::Connector => "appr.wants_connector",
        Kind::Access => "appr.wants_access",
        Kind::Simulator => "appr.wants_simulator",
        Kind::Browser if item.browser.as_ref().is_some_and(|step| step.action == "signin") => "appr.wants_signin",
        Kind::Browser => "appr.wants_browser",
        Kind::Decision if item.mail.is_some() => "appr.wants_message",
        Kind::Decision if item.workflow.is_some() => "appr.wants_workflow",
        Kind::Decision if starts_task(item) => "appr.wants_task",
        Kind::Decision => "appr.wants_decision",
    };
    t!(key).into_owned()
}

pub(in crate::shell) fn kind_word(kind: Kind) -> String {
    let key = match kind {
        Kind::Publish => "appr.kind_publish",
        Kind::Hire => "home.hire",
        Kind::Budget => "needs.kind_budget",
        Kind::Decision => "appr.kind_decision",
        Kind::Browser => "home.browser",
        Kind::Connector => "appr.kind_connector",
        Kind::Access => "needs.access",
        Kind::Simulator => "home.simulator",
    };
    t!(key).into_owned()
}

/// The approve button's word for a kind ([`Kind::approve_label`]), in the app's language.
fn approve_word(kind: Kind) -> String {
    let key = match kind {
        Kind::Publish => "appr.approve_publish",
        Kind::Hire => "needs.approve_hire",
        Kind::Budget => "appr.approve_raise",
        Kind::Decision => "needs.approve",
        Kind::Browser | Kind::Access => "needs.allow",
        Kind::Connector => "needs.connect",
        Kind::Simulator => "needs.allow_task",
    };
    t!(key).into_owned()
}

/// "Let Mira's Claude Code work in the #contribution folder": an access request's heading.
pub(in crate::shell) fn access_heading(item: &Approval, who: &str) -> Option<String> {
    let ask = item.access.as_ref().filter(|_| item.kind == Kind::Access)?;
    // A group, a git or a macOS block: its own title says what is wrong.
    if !ask.also.is_empty() || matches!(ask.kind, loomfox_core::approval::AccessKind::Git | loomfox_core::approval::AccessKind::Macos | loomfox_core::approval::AccessKind::Command) {
        return Some(item.title.clone());
    }
    Some(t!("appr.access_heading", who = who, agent = ask.agent, place = ask.place).into_owned())
}

/// What ‹ › and J / K step through: the approvals waiting on you, oldest first as Needs you
/// lists them, with the one shown kept in its place even once decided.
pub(in crate::shell) fn step_order(approvals: &[Approval], current: u32, now: u64) -> Vec<u32> {
    let mut order: Vec<u32> = approvals.iter().filter(|item| item.needs_you(now) || item.n == current).map(|item| item.n).collect();
    order.sort_unstable();
    order.dedup();
    order
}

/// The item before or after `current` in `order`; None at either end.
pub(in crate::shell) fn neighbour<T: PartialEq + Clone>(order: &[T], current: &T, forward: bool) -> Option<T> {
    let at = order.iter().position(|each| each == current)?;
    if forward { order.get(at + 1).cloned() } else { at.checked_sub(1).and_then(|at| order.get(at).cloned()) }
}

/// The approval's status as a shape and its word, for its pill.
pub(in crate::shell) fn status_glyph(status: Status) -> (Glyph, String) {
    let (glyph, key) = match status {
        Status::Pending => (Glyph::NeedsYou, "needs.waiting_for_you"),
        Status::Approved => (Glyph::Done, "appr.approved"),
        Status::ChangesRequested => (Glyph::Review, "appr.changes_asked"),
        Status::Declined => (Glyph::Idle, "appr.declined"),
        Status::Snoozed => (Glyph::Paused, "appr.snoozed"),
    };
    (glyph, t!(key).into_owned())
}

/// `05:36` on the local clock within the last day; `Dec 12 23:36` before that. Never the raw
/// date: "waiting 25m" beside it says how long ago.
pub(in crate::shell) fn clock(secs: u64, now: u64) -> String {
    let (at, today) = (loomfox_core::time::local(secs), loomfox_core::time::local(now));
    clock_words(&at.date, &at.hm, &today.date, now.saturating_sub(secs))
}

fn clock_words(date: &str, hm: &str, today: &str, age: u64) -> String {
    const DAY: u64 = 86_400;
    if date == today || age < DAY {
        return hm.to_string();
    }
    let month = date.get(5..7).and_then(|month| month.parse::<usize>().ok()).filter(|month| (1..=12).contains(month));
    let day = date.get(8..10).and_then(|day| day.parse::<u32>().ok());
    match (month, day) {
        (Some(month), Some(day)) => {
            let key = format!("time.month_{month}");
            format!("{} {hm}", t!("time.month_day", month = t!(&key), day = day))
        },
        _ => hm.to_string(),
    }
}

/// The bot who gets the work: the one the approval names, else (for a step filed before steps
/// named one) a hired bot its "on approval" line gives it to ("… gives it to Nadia."), else
/// the hire, browser step or connector's bot.
pub(in crate::shell) fn worker_of<'a>(company: &'a CompanyView, item: &Approval) -> Option<&'a FoxView> {
    if let Some(fox) = item
        .assignee
        .as_deref()
        .or(item.hire.as_ref().map(|hire| hire.fox.as_str()))
        .or(item.browser.as_ref().map(|step| step.fox.as_str()))
        .or(item.connector.as_ref().map(|ask| ask.fox.as_str()))
        .and_then(|id| company.profile(id))
    {
        return Some(fox);
    }
    let line = item.on_approval.as_str();
    company.profiles.iter().filter(|fox| !fox.pending && !fox.name.is_empty()).find(|fox| {
        line.match_indices(fox.name.as_str()).any(|(at, _)| {
            let before = line[..at].trim_end();
            let after = line[at + fox.name.len()..].chars().next();
            before.ends_with(" to") && after.is_none_or(|ch| !ch.is_alphanumeric())
        })
    })
}

/// The task an approval names (`task`), by its key or short id, over every project.
pub(in crate::shell) fn linked_task<'a>(company: &'a CompanyView, item: &Approval) -> Option<(String, &'a TaskRow)> {
    let key = item.task.as_deref()?;
    company.task_rows().find_map(|row| {
        let task = row.task.as_ref()?;
        let project = company.projects.get(row.project)?;
        // The short id (`OPN-1`), the key, or the task's bare number (`1`).
        let named = task.id.as_deref() == Some(key) || task.key == key || key.parse::<u32>().ok().is_some_and(|n| task.n == Some(n));
        let in_project = item.project.as_deref().is_none_or(|id| id == project.id);
        (named && in_project).then(|| (project.id.clone(), task))
    })
}

/// The task a step became: the one it links, else (approved, made by hand by the one who
/// asked) the task titled after it. An approval's title can be filed cut short; the task keeps
/// all of it.
pub(in crate::shell) fn step_task<'a>(company: &'a CompanyView, item: &Approval) -> Option<(String, &'a TaskRow)> {
    linked_task(company, item).or_else(|| {
        if item.status != Status::Approved {
            return None;
        }
        let title = loomfox_core::decided::task_title(item);
        if title.is_empty() {
            return None;
        }
        company.task_rows().find_map(|row| {
            let task = row.task.as_ref()?;
            let project = company.projects.get(row.project)?;
            let in_project = item.project.as_deref().is_none_or(|id| id == project.id);
            (in_project && task.title.starts_with(&title)).then(|| (project.id.clone(), task))
        })
    })
}

pub(in crate::shell) fn kv_row(key: impl Into<gpui::SharedString>, value: impl IntoElement, theme: &Theme) -> [AnyElement; 2] {
    [
        div().text_color(theme.muted_foreground).child(key.into()).into_any_element(),
        div().min_w_0().flex().items_center().gap(px(7.0)).child(value).into_any_element(),
    ]
}

pub(in crate::shell) fn kv(rows: Vec<[AnyElement; 2]>) -> Div {
    let mut grid = div().flex().flex_col().gap(px(10.0)).text_size(px(13.0));
    for [key, value] in rows {
        // Top-aligned: a value that wraps (a long folder) keeps its label on its first line.
        grid = grid.child(div().flex().items_start().gap(px(10.0)).child(div().w(px(96.0)).flex_none().child(key)).child(div().flex_1().min_w_0().child(value)));
    }
    grid
}

pub(in crate::shell) fn link_text(id: &'static str, label: impl Into<gpui::SharedString>) -> gpui::Stateful<Div> {
    div().id(id).flex_none().cursor_pointer().text_color(brand::apricot()).hover(|this| this.underline()).child(label.into())
}

pub(in crate::shell) fn rule(theme: &Theme) -> Div {
    div().h(px(1.0)).w_full().bg(theme.border)
}

impl Shell {
    /// Opens approval `n`: a fresh note for it, Request changes closed, and the page focused
    /// for its keys.
    pub(in crate::shell) fn open_approval_detail(&mut self, n: u32, cx: &mut Context<Self>) {
        let who = self
            .current_company()
            .and_then(|company| company.home.approvals.iter().find(|item| item.n == n).map(|item| self.asker_name(company, item)))
            .unwrap_or_else(|| "them".into());
        if self.co.nyd.note.as_ref().is_none_or(|(at, _)| *at != n) {
            let input = cx.new(|cx| TextInput::new(cx).multi_line(2).placeholder(t!("needs.add_note_for", who = who).into_owned()));
            self.co.nyd.note = Some((n, input));
        }
        self.co.nyd.changes = false;
        self.co.nyd.asking = false;
        self.co.nyd.project_open = false;
        self.co.nyd.focus_next.set(true);
    }

    pub(in crate::shell) fn asker_name(&self, company: &CompanyView, item: &Approval) -> String {
        // A folder several bots wait on: all of them.
        if let Some(ask) = item.access.as_ref().filter(|ask| item.kind == Kind::Access && !ask.also.is_empty()) {
            let names: Vec<String> = ask.waiters().into_iter().map(|waiter| company.fox_name(&waiter.fox)).collect();
            return loomfox_core::approval::join_names(&names);
        }
        loomfox_core::approval::requester_words(&item.requested_by)
            .or_else(|| company.profile(&item.requested_by).map(|fox| fox.name.clone()))
            .unwrap_or_else(|| item.requested_by.clone())
    }

    /// The page's focus, taken when it was just opened (from [`Self::companies_mode`]).
    pub(in crate::shell) fn focus_approval_detail(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.co.nyd.focus_next.replace(false)
            && let Some(focus) = &self.co.nyd.focus
        {
            window.focus(focus, cx);
        }
    }

    fn note_text(&self, n: u32, cx: &Context<Self>) -> Option<String> {
        let (at, input) = self.co.nyd.note.as_ref()?;
        let text = input.read(cx).text().trim().to_string();
        (*at == n && !text.is_empty()).then_some(text)
    }

    fn note_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.co.nyd.note.as_ref().is_some_and(|(_, input)| input.read(cx).is_focused(window))
    }

    /// Decides approval `n` from its page (or a Needs you row), with the note. A press within
    /// [`DECIDE_GUARD_MS`] of the last decision is dropped: it was meant for the request just
    /// decided, not the one that took its place.
    pub(in crate::shell) fn decide_here(&mut self, n: u32, status: Status, cx: &mut Context<Self>) {
        if !self.co.nyd.decisions.ready(now_ms()) {
            return;
        }
        let note = self.note_text(n, cx);
        if status == Status::ChangesRequested && note.is_none() {
            self.co.error = Some(t!("co.say_change").into());
            cx.notify();
            return;
        }
        self.co.nyd.changes = false;
        self.co.nyd.asking = false;
        // Read before deciding: the chat it was opened from, to go back to once it is answered.
        let came_from = self.co.nyd.came_from.clone().filter(|(at, _)| *at == n).map(|(_, page)| page);
        self.co.nyd.deciding_here = true;
        // The press was checked above.
        self.decide_step(n, status, note.as_deref(), cx);
        self.co.nyd.deciding_here = false;
        let under_way = self.current_company().is_some_and(|company| self.co.nyd.decisions.busy(&company.path, n));
        // Answered (or a folder's Allow on its way), it goes back to that chat, at its live turn.
        let answered = under_way || (self.co.error.is_none() && self.current_company().and_then(|company| company.home.approvals.iter().find(|item| item.n == n)).is_none_or(|item| item.status != Status::Pending));
        if answered && let Some(page) = came_from {
            self.back_to_chat(page, cx);
            return;
        }
        if self.co.error.is_none()
            && let Some((_, input)) = &self.co.nyd.note
        {
            input.update(cx, |input, cx| input.prefill("", cx));
        }
    }

    /// Back to the chat a request was opened from, scrolled to its newest turn.
    pub(in crate::shell) fn back_to_chat(&mut self, page: Page, cx: &mut Context<Self>) {
        self.co.nyd.came_from = None;
        let now = loomfox_core::time::now_secs();
        let dm = matches!(page, Page::Direct(_));
        self.go(page, cx);
        // Everything in it read, so its first frame goes to the bottom, not the New line.
        self.ch.opened.1 = now;
        if dm { &self.direct.scroll } else { &self.ch.scroll }.to_latest(now);
    }

    /// Opens request `n`'s page from the chat on screen: its Back, and answering it, come back here.
    pub(in crate::shell) fn open_approval_from_chat(&mut self, n: u32, cx: &mut Context<Self>) {
        let from = self.co.page.clone();
        self.go(Page::Approval(n), cx);
        if matches!(from, Page::Channel(_) | Page::Direct(_)) && self.co.page == Page::Approval(n) {
            self.co.nyd.came_from = Some((n, from));
        }
    }

    /// Always allow: this call, and from now on every bot runs the programs it names unasked.
    /// Only offered where a rule can cover the command ([`AccessRequest::always`]).
    pub(in crate::shell) fn always_allow_here(&mut self, n: u32, cx: &mut Context<Self>) {
        self.co.nyd.always_here = true;
        self.decide_here(n, Status::Approved, cx);
        self.co.nyd.always_here = false;
    }

    /// Approves every step of `n`'s plan still waiting on you, each with the note.
    fn approve_plan(&mut self, n: u32, cx: &mut Context<Self>) {
        if !self.co.nyd.decisions.ready(now_ms()) {
            return;
        }
        let Some(company) = self.current_company() else { return };
        let Some(item) = company.home.approvals.iter().find(|item| item.n == n) else { return };
        let steps = loomfox_core::approval::waiting_steps(&company.home.approvals, item, loomfox_core::time::now_secs());
        let note = self.note_text(n, cx);
        let mut failed = None;
        for step in steps {
            self.decide_step(step, Status::Approved, note.as_deref(), cx);
            failed = failed.or(self.co.error.take());
        }
        self.co.error = failed;
        cx.notify();
    }

    fn step_approval(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Page::Approval(n) = self.co.page else { return };
        self.step_need(&crate::shell::pages::reply_page::NeedItem::Approval(n), forward, cx);
    }

    pub(in crate::shell) fn open_detail_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, input)) = self.co.nyd.note.clone() else { return };
        self.co.nyd.changes = true;
        self.co.nyd.asking = false;
        input.update(cx, |input, cx| input.set_placeholder(t!("co.what_change"), cx));
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Ask (Q): the note becomes your question for the one who asks.
    pub(in crate::shell) fn open_detail_ask(&mut self, who: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, input)) = self.co.nyd.note.clone() else { return };
        self.co.nyd.asking = true;
        self.co.nyd.changes = false;
        input.update(cx, |input, cx| input.set_placeholder(t!("appr.ask_placeholder", who = who).into_owned(), cx));
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Sends the note as your question on approval `n`: kept with it (still waiting for you)
    /// and mailed to the one who asks, who is woken with it when no run of theirs is live.
    fn ask_here(&mut self, n: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.note_text(n, cx) else {
            self.co.error = Some(t!("appr.write_question").into());
            cx.notify();
            return;
        };
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        let result = loomfox_core::Company::open(&path).ok_or_else(|| t!("co.company_gone").into_owned()).and_then(|company| {
            let item = loomfox_core::approval::get(&path, &n.to_string())?;
            let (_, reach) = loomfox_core::decided::ask(&company, &item, &text, &crate::shell::live_session_files())?;
            Ok((company, reach))
        });
        match result {
            Ok((company, reach)) => {
                self.co.error = None;
                self.co.nyd.reached.remove(&n);
                if let Some((_, input)) = &self.co.nyd.note {
                    input.update(cx, |input, cx| input.prefill("", cx));
                }
                self.close_detail_changes(window, cx);
                self.reach_bot(company, reach, cx, move |this, words, _| {
                    this.co.nyd.reached.insert(n, words);
                });
            },
            Err(error) => self.co.error = Some(error),
        }
        self.reload(cx);
        cx.notify();
    }

    fn close_detail_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.co.nyd.changes = false;
        self.co.nyd.asking = false;
        if let Some((n, input)) = self.co.nyd.note.clone() {
            let who = self
                .current_company()
                .and_then(|company| company.home.approvals.iter().find(|item| item.n == n).map(|item| self.asker_name(company, item)))
                .unwrap_or_default();
            input.update(cx, |input, cx| input.set_placeholder(t!("needs.add_note_for", who = who).into_owned(), cx));
        }
        if let Some(focus) = &self.co.nyd.focus {
            window.focus(focus, cx);
        }
        cx.notify();
    }

    /// The page's keys. ⌘↵ and Esc are caught before the note (a note of several lines takes
    /// Enter); J, K and R only when the note isn't being typed in.
    fn approval_key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Page::Approval(n) = self.co.page else { return };
        let Some(item) = self.current_company().and_then(|company| company.home.approvals.iter().find(|item| item.n == n)).cloned() else { return };
        let keys = &event.keystroke;
        let composing = self.co.nyd.note.as_ref().is_some_and(|(_, input)| input.read(cx).is_composing());
        let plain = !keys.modifiers.platform && !keys.modifiers.control && !keys.modifiers.alt;
        let open = item.waiting(loomfox_core::time::now_secs()) || item.status == Status::Snoozed;
        // Folder access: Enter (or ⌘↵) is Allow, also once set aside with Not now.
        let command = command_ask(&item).is_some();
        // A git or macOS block: ⌘↵ (or ↵ outside the note) is its first button.
        let blocker = crate::shell::pages::access_blockers::blocker_ask(&item).filter(|_| item.status == Status::Pending).map(|ask| ask.kind);
        if keys.key == "enter" && !composing && (keys.modifiers.platform || !self.note_focused(window, cx)) {
            match blocker {
                Some(loomfox_core::approval::AccessKind::Git) => return self.retry_git_here(n, false, cx),
                Some(_) if self.macos_allows(n) => return self.start_again_here(n, window, cx),
                Some(_) => return self.open_macos_settings(cx),
                None => {},
            }
        }
        let folder_open = item.kind == Kind::Access && item.status != Status::Approved && !command && blocker.is_none();
        let command_open = command && item.waiting(loomfox_core::time::now_secs());
        match keys.key.as_str() {
            // A command: ⌘↵ (or ↵ outside the note) is Allow once; A is Always allow, when it is
            // offered; D is Deny. A and D never fire while a text box has focus.
            "a" if command_open && command_ask(&item).is_some_and(|ask| (ask.always || !ask.connector.is_empty() || !ask.tool_rule.is_empty()) && !ask.hash.is_empty()) && plain && !keys.modifiers.shift && !composing && !crate::shell::molecules::attachments::typing(window) => {
                self.always_allow_here(n, cx)
            },
            "enter" if command_open && !composing && (keys.modifiers.platform || !self.note_focused(window, cx)) => {
                self.decide_here(n, Status::Approved, cx);
            },
            "d" if command_open && plain && !keys.modifiers.shift && !crate::shell::molecules::attachments::typing(window) => self.decide_here(n, Status::Declined, cx),
            "enter" if folder_open && !composing && (keys.modifiers.platform || !self.note_focused(window, cx)) => {
                self.decide_here(n, Status::Approved, cx);
            },
            // A question is a message: ↵ sends it, as in chat. Deciding stays on ⌘↵ (a plain ↵
            // in the note must never approve).
            "enter" if open && self.co.nyd.asking && crate::ui::input::sends_message(keys, composing) => self.ask_here(n, window, cx),
            "enter" if keys.modifiers.platform && !composing && open && item.kind != Kind::Browser => {
                let status = if self.co.nyd.changes { Status::ChangesRequested } else { Status::Approved };
                self.decide_here(n, status, cx);
            },
            "escape" if (self.co.nyd.changes || self.co.nyd.asking) && !composing => self.close_detail_changes(window, cx),
            // An open access request: Esc is Not now, as its button says.
            "escape" if item.kind == Kind::Access && !command && item.waiting(loomfox_core::time::now_secs()) && !composing => {
                self.decide_here(n, Status::Declined, cx);
            },
            "escape" if self.co.nyd.project_open => {
                self.co.nyd.project_open = false;
                cx.notify();
            },
            key if plain && !keys.modifiers.shift && !crate::shell::molecules::attachments::typing(window) => match key {
                "j" => self.step_approval(true, cx),
                "k" => self.step_approval(false, cx),
                "r" if open && !matches!(item.kind, Kind::Browser | Kind::Access) => self.open_detail_changes(window, cx),
                "q" if open && can_ask(&item) => {
                    let who = self.current_company().map(|company| self.asker_name(company, &item)).unwrap_or_default();
                    self.open_detail_ask(&who, window, cx);
                },
                _ => return,
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    /// An approval's page; see the module's comment.
    pub(in crate::shell) fn approval_page(&self, company: &CompanyView, n: u32, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = company.home.approvals.iter().find(|item| item.n == n) else {
            return crate::shell::templates::companies::page_scroll("approval-scroll", div().child(quiet(&t!("appr.gone"), theme)));
        };
        let now = loomfox_core::time::now_secs();
        let who = self.asker_name(company, item);
        let main = div()
            .id("approval-main")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.approval_top_bar(company, item, &who, now, theme, cx))
            .child(
                crate::ui::scroll_area::ScrollArea::new("approval-scroll")
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(860.0))
                            .px(px(32.0))
                            .pt(px(28.0))
                            .pb(px(24.0))
                            .flex()
                            .flex_col()
                            .gap(px(26.0))
                            .when_some(self.co.error.clone(), |this, error| this.child(error_line(error, theme)))
                            .child(self.approval_header(company, item, &who, now, theme, cx))
                            .children(self.approval_effect(company, item, &who, theme))
                            .children(self.approval_folder(item, theme))
                            .children(self.approval_hire(company, item, theme))
                            .children(self.review_line(item, theme, cx))
                            .children(self.approval_plan(company, item, &who, now, theme, cx)),
                    ),
            )
            // What you asked and the answers stay in sight, right above the decision.
            .child(
                div()
                    .w_full()
                    .max_w(px(860.0))
                    .px(px(32.0))
                    .pb(px(24.0))
                    .pt(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .children(self.approval_questions(company, item, &who, now, theme, cx))
                    .children(approval_tries(item, now, theme))
                    .child(self.approval_decision(company, item, &who, now, theme, cx)),
            );
        div()
            .id("approval-page")
            .when_some(self.co.nyd.focus.as_ref(), |this, focus| this.track_focus(focus))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                // Esc closes an open file first.
                if event.keystroke.key == "escape" && this.co.nyd.file.is_some() {
                    this.co.nyd.file = None;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.keystroke.key == "enter" || event.keystroke.key == "escape" {
                    this.approval_key(event, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| this.approval_key(event, window, cx)))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, cx| {
                // A click on the page (not in the note) gives its keys back.
                if let Some(focus) = this.co.nyd.focus.clone()
                    && !this.note_focused(window, cx)
                {
                    window.focus(&focus, cx);
                }
            }))
            .flex_1()
            .min_h_0()
            .flex()
            .child(main)
            .child(self.approval_rail(company, item, &who, now, theme, cx))
            .child(self.approval_file_dialog(theme, cx))
            .into_any_element()
    }

    /// Opens a file the approval names: in the viewer over the page when it shows that kind,
    /// else in Finder. Neither changes the mode.
    fn open_approval_file(&mut self, path: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if opens_in_viewer(&path) {
            let mono = crate::tokens::fonts::mono(cx);
            let viewer = cx.new(|cx| crate::shell::organisms::viewer::FileViewer::new(path, mono, cx));
            let handle = viewer.read(cx).focus_handle(cx);
            self.co.nyd.file = Some(viewer);
            window.focus(&handle, cx);
        } else {
            crate::shell::organisms::projects::reveal(&path);
        }
        cx.notify();
    }

    /// The open file, over the page: Esc or a click outside closes it.
    fn approval_file_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let file = self.co.nyd.file.clone();
        let title = file.as_ref().map(|viewer| viewer.read(cx).title()).unwrap_or_default();
        let shown = file.as_ref().map(|viewer| viewer.read(cx).path().to_path_buf());
        let footer = div()
            .flex()
            .gap_2()
            .children(shown.map(|path| {
                probed(
                    "approval-file-reveal",
                    Button::new("approval-file-reveal", t!("appr.show_in_finder"))
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(move |_, _, _| crate::shell::organisms::projects::reveal(&path)),
                )
            }))
            .child(probed(
                "approval-file-close",
                Button::new("approval-file-close", t!("appr.close")).size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| {
                    this.co.nyd.file = None;
                    cx.notify();
                })),
            ));
        crate::ui::dialog::Dialog::new("approval-file", file.is_some())
            .width(px(820.0))
            .title(title)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.co.nyd.file = None;
                    cx.notify();
                }
            }))
            .children(file.map(|viewer| probed("approval-file-view", div().h(px(520.0)).flex().flex_col().rounded(px(8.0)).border_1().border_color(theme.border).overflow_hidden().child(viewer))))
            .footer(footer)
            .into_any_element()
    }

    /// "← Needs you / Decision from Reed", and "1 of 2 ‹ › J / K".
    fn approval_top_bar(&self, company: &CompanyView, item: &Approval, who: &str, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let me = crate::shell::pages::reply_page::NeedItem::Approval(item.n);
        let order = crate::shell::pages::reply_page::needs_order(company, &me, now);
        let at = order.iter().position(|each| *each == me).map(|at| at + 1).unwrap_or(0);
        let (back, next) = (neighbour(&order, &me, false), neighbour(&order, &me, true));
        let step = |id: &'static str, glyph: &'static [u8], target: Option<crate::shell::pages::reply_page::NeedItem>, cx: &mut Context<Self>| {
            probed(
                id,
                Button::new(id, "")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .icon_only()
                    .leading(icon(glyph).size(px(12.0)).text_color(theme.foreground))
                    .disabled(target.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(target) = target.clone() {
                            this.go(target.page(), cx);
                        }
                    })),
            )
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.0))
            .px(px(32.0))
            .py(px(12.0))
            .border_b_1()
            .border_color(theme.border)
            .text_size(px(13.0))
            .child({
                // Back to the chat it was opened from, named: "Back to Mira", "Back to #launch".
                let chat = self.co.nyd.came_from.as_ref().filter(|(at, _)| *at == item.n).map(|(_, page)| page.clone());
                let label = match &chat {
                    Some(page) => t!("ch.back_to", name = chat_name(company, page)).into_owned(),
                    None => t!("co.needs_you").into_owned(),
                };
                probed(
                    "approval-back",
                    link_text("approval-back", label)
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_color(theme.foreground)
                        .font_weight(FontWeight::MEDIUM)
                        .child(icon(CHEVRON_LEFT).size(px(14.0)).text_color(theme.foreground))
                        .on_click(cx.listener(move |this, _, _, cx| match chat.clone() {
                            Some(page) => this.back_to_chat(page, cx),
                            None => this.go(Page::Inbox, cx),
                        })),
                )
            })
            .child(div().text_color(theme.muted_foreground).child("/"))
            .child(div().text_color(theme.muted_foreground).child(if item.kind == Kind::Access {
                t!("appr.access_for", who = who).into_owned()
            } else {
                t!("appr.kind_from", kind = kind_word(item.kind), who = who).into_owned()
            }))
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(theme.muted_foreground)
                    .child(probed("approval-position", div().child(t!("appr.position", at = at, total = order.len()))))
                    .child(step("approval-prev", CHEVRON_LEFT, back, cx))
                    .child(step("approval-next", CHEVRON_RIGHT, next, cx))
                    .child(div().ml(px(4.0)).text_xs().child("J / K")),
            )
            .into_any_element()
    }

    /// The face and "Reed wants a task started · asked 05:36 · waiting 12m", the status, the
    /// whole title and the summary.
    fn approval_header(&self, company: &CompanyView, item: &Approval, who: &str, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let portrait = company.profile(&item.requested_by).and_then(|fox| fox.portrait.clone());
        let asked = loomfox_core::time::parse_rfc3339(&item.created);
        let mut line = vec![asks_phrase(item)];
        // An access request: "Mira · Claude Code asked 07:11 · waiting 3m".
        if let (Some(ask), Some(asked)) = (item.access.as_ref().filter(|_| item.kind == Kind::Access), asked) {
            line = vec![t!("appr.agent_asked_at", agent = ask.agent, at = clock(asked, now)).into_owned()];
            line.push(if item.waiting(now) { t!("appr.waiting_for", age = crate::i18n::age(now.saturating_sub(asked))).into_owned() } else { t!("appr.answered").into_owned() });
        } else if let Some(asked) = asked {
            line.push(t!("appr.asked_at", at = clock(asked, now)).into_owned());
            if item.waiting(now) {
                line.push(t!("appr.waiting_for", age = crate::i18n::age(now.saturating_sub(asked))).into_owned());
            }
        }
        let (glyph, word) = outcome_glyph(item);
        let word = match self.question_state(company, item) {
            Some(QuestionState::Answering) => t!("appr.word_answering", word = word, who = who).into_owned(),
            Some(QuestionState::Asked) => t!("appr.word_asked", word = word, who = who).into_owned(),
            Some(QuestionState::Answered) => t!("appr.word_answered", word = word).into_owned(),
            None => word,
        };
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            // With no room beside the line (Korean at 900), the pill goes under it, never over it.
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(240.0))
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(self.bot_link("approval-face", &item.requested_by, LinkLook::Face, fox_badge(who, portrait.as_ref(), 28.0), cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.5))
                                    .flex()
                                    .gap(px(4.0))
                                    .child(self.bot_link("approval-name", &item.requested_by, LinkLook::Name, div().flex_none().font_weight(FontWeight::SEMIBOLD).child(who.to_string()), cx))
                                    .child(div().flex_1().min_w_0().text_color(theme.muted_foreground).child(line.join(" · "))),
                            ),
                    )
                    .child(glyph_badge(glyph, word, format!("approval-{}", item.n), theme, cx)),
            )
            .child(probed_wide(
                "approval-title",
                div().text_size(px(24.0)).line_height(px(31.0)).font_weight(FontWeight::SEMIBOLD).child(
                    access_heading(item, who).unwrap_or_else(|| crate::shell::pages::reply_page::full_title(item, step_task(company, item).map(|(_, task)| task))),
                ),
            ))
            // What the bot wrote, as task chat shows it: Markdown, selectable.
            .when(!item.summary.is_empty(), |this| {
                let key = format!("approval-summary-{}", item.n);
                let words = self.chat_text(&key, &item.summary, Some(company), theme, cx);
                let words = crate::shell::organisms::selectable_text::area(&self.ch.select, key, words, cx);
                this.child(div().min_w_0().text_size(px(15.5)).line_height(px(25.0)).max_w(px(640.0)).child(words))
            })
            .when(!item.body.trim().is_empty(), |this| {
                let key = format!("approval-body-{}", item.n);
                let words = self.chat_text(&key, item.body.trim(), Some(company), theme, cx);
                let words = crate::shell::organisms::selectable_text::area(&self.ch.select, key, words, cx);
                this.child(div().min_w_0().text_sm().text_color(theme.muted_foreground).max_w(px(640.0)).child(words))
            })
            .into_any_element()
    }

    /// What approving does: the strip requester → the task → who does it when all three are
    /// known, else what the one who asked wrote; then the risks and the deadline in a sentence.
    fn approval_effect(&self, company: &CompanyView, item: &Approval, who: &str, theme: &Theme) -> Option<AnyElement> {
        if matches!(item.kind, Kind::Hire | Kind::Access) {
            return None;
        }
        let assignee = item.assignee.as_deref().and_then(|id| company.profile(id));
        let strip = match assignee.filter(|_| starts_task(item)) {
            Some(fox) => {
                let node = |face: AnyElement, name: String, sub: String| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .min_w_0()
                        .child(face)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(name))
                                .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).truncate().child(sub)),
                        )
                };
                let arrow = || icon(ARROW_RIGHT).size(px(16.0)).flex_none().text_color(theme.muted_foreground);
                let task = linked_task(company, item);
                let task_name = task.as_ref().map(|(_, task)| task.id.clone().unwrap_or_else(|| task.title.clone())).unwrap_or_else(|| t!("appr.new_task").into_owned());
                let place = item.channel.as_deref().map(|channel| t!("appr.task_in_channel", channel = channel.trim_start_matches('#')).into_owned()).unwrap_or_else(|| t!("appr.task_on_board").into_owned());
                let requester = company.profile(&item.requested_by);
                let box_face = div()
                    .size(px(34.0))
                    .flex_none()
                    .rounded(px(9.0))
                    .border_1()
                    .border_dashed()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(SQUARE).size(px(16.0)).text_color(theme.muted_foreground))
                    .into_any_element();
                Some(probed_wide(
                    "approval-flow",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(14.0))
                        .px(px(18.0))
                        .py(px(16.0))
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(brand::panel())
                        .child(node(fox_badge(who, requester.and_then(|fox| fox.portrait.as_ref()), 34.0), who.to_string(), t!("appr.makes_task").into_owned()))
                        .child(arrow())
                        .child(node(box_face, task_name, place))
                        .child(arrow())
                        .child(node(fox_badge(&fox.name, fox.portrait.as_ref(), 34.0), t!("appr.gets_it", name = fox.name).into_owned(), self.runs_on_label(fox))),
                ))
            },
            None if !item.on_approval.is_empty() => {
                Some(probed_wide("approval-on-approval", div().text_size(px(14.5)).line_height(px(22.0)).child(item.on_approval.clone())))
            },
            None => None,
        };
        let deadline = item.decide_by.as_deref().and_then(loomfox_core::time::parse_rfc3339);
        let risks_line = match (item.risks.is_empty(), deadline) {
            (true, None) => t!("appr.no_risks_no_deadline", who = who).into_owned(),
            (true, Some(by)) => t!("appr.no_risks_by", who = who, day = crate::shell::organisms::home_work::day_word(by, loomfox_core::time::now_secs())).into_owned(),
            (false, None) => t!("appr.no_deadline_dot").into_owned(),
            (false, Some(by)) => t!("appr.decide_by_dot", day = crate::shell::organisms::home_work::day_word(by, loomfox_core::time::now_secs())).into_owned(),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .children(strip)
                .when(!item.risks.is_empty(), |this| {
                    this.child(probed_wide(
                        "approval-risks",
                        div()
                            .px(px(14.0))
                            .py(px(10.0))
                            .rounded(px(10.0))
                            .border_1()
                            .border_color(brand::fox_orange().opacity(0.35))
                            .text_size(px(13.5))
                            .child(item.risks.clone()),
                    ))
                })
                .child(probed_wide("approval-risk-line", div().pl(px(2.0)).text_size(px(12.5)).text_color(theme.muted_foreground).child(risks_line)))
                .into_any_element(),
        )
    }

    /// An access request's facts: the folder, and what allowing means, one line each.
    fn approval_folder(&self, item: &Approval, theme: &Theme) -> Option<AnyElement> {
        if let Some(ask) = command_ask(item) {
            // Nothing left to show of what it ran (an old request Loomfox kept nothing of): no
            // empty "$" box, its title says it.
            return (!ask.target.is_empty()).then(|| self.approval_command(item, ask, theme));
        }
        let ask = item.access.as_ref().filter(|_| item.kind == Kind::Access)?;
        let path = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .child(icon(FOLDER).size(px(14.0)).text_color(theme.muted_foreground))
            .child(div().flex_1().min_w_0().text_size(px(13.0)).font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).child(crate::shell::display_path(Path::new(&ask.target))))
            // A channel's own folder: Loomfox made it, and there is no code in it.
            .when(ask.project.is_none(), |this| {
                this.child(
                    div()
                        .flex_none()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(t!("appr.made_by_loomfox")),
                )
            });
        // The lines say what the chosen level does, not only the one folder's.
        let level = (item.status == Status::Pending && ask.project.is_none())
            .then(|| self.co.nyd.folder_level.filter(|(at, _)| *at == item.n).map(|(_, level)| level))
            .flatten()
            .unwrap_or_default();
        let company = self.current_company().map(|company| company.name.clone()).unwrap_or_default();
        let means: Vec<_> = item.on_approval.lines().filter(|line| !line.trim().is_empty()).map(|line| match level {
            FolderLevel::Folder => line.to_string(),
            _ if line.starts_with("Their agents may read and write files in this one folder.") => match level {
                FolderLevel::Bots => "Their agents may read and write files in all of this company's channel folders. They never reach above them.".to_string(),
                _ => format!("Every bot in {company}, those hired later too, may read and write files in all of the company's channel folders. They never reach above them."),
            },
            _ => line.replace("Only that one entry changes.", "One entry changes for each channel folder."),
        })
        .map(|line| {
            div()
                .flex()
                .gap(px(10.0))
                .child(icon(CHECK).size(px(14.0)).mt(px(3.0)).text_color(theme.muted_foreground))
                .child(div().flex_1().min_w_0().text_size(px(14.0)).line_height(px(21.0)).child(line.trim().to_string()))
        })
        .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(20.0))
                .child(probed_wide("approval-folder-path", path))
                .when(!means.is_empty(), |this| this.child(probed_wide(
                    "approval-folder-means",
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child(t!("appr.allowing_means")))
                        .children(means),
                )))
                .into_any_element(),
        )
    }

    /// A command request's facts: what it runs, whole, and where.
    fn approval_command(&self, item: &Approval, ask: &loomfox_core::approval::AccessRequest, theme: &Theme) -> AnyElement {
        // All of it, as the agent asked, line by line: nothing is cut.
        let bash = ask.tool == "Bash" || ask.tool.is_empty();
        // What doesn't print as itself shows escaped, so what you read is what runs.
        let lines: Vec<String> = ask
            .target
            .split('\n')
            .map(loomfox_core::visible::escaped)
            .enumerate()
            .map(|(ix, line)| if bash && ix == 0 { format!("$ {line}") } else { line })
            .collect();
        let place = [Some(ask.place.clone()).filter(|place| !place.is_empty()), item.task.clone().map(|task| t!("appr.cmd_task", task = task).into_owned())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        probed_wide(
            "approval-command",
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .child(
                    div()
                        .id("approval-command-text")
                        .max_h(px(360.0))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .text_size(px(14.0))
                        .font_family(crate::tokens::fonts::SANS)
                        .text_color(theme.foreground)
                        .children(lines.into_iter().map(|line| div().whitespace_normal().child(if line.is_empty() { " ".to_string() } else { line }))),
                )
                .when(!place.is_empty(), |this| this.child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(place))),
        )
        .into_any_element()
    }

    /// "Claude Code" for what the bot runs on: its own agent, else the default.
    pub(in crate::shell) fn runs_on_label(&self, fox: &FoxView) -> String {
        if fox.agent.is_empty() { self.agents.default_agent().map(|spec| spec.name).unwrap_or_else(|| t!("appr.default_agent").into_owned()) } else { self.agent_label(&fox.agent) }
    }

    /// A hire's proposed bot: who, why, its skills, connectors and budget.
    fn approval_hire(&self, company: &CompanyView, item: &Approval, theme: &Theme) -> Option<AnyElement> {
        let hire = item.hire.as_ref()?;
        let manager = if hire.reports_to == GOD || hire.reports_to.is_empty() {
            t!("common.you").into_owned()
        } else {
            company.profile(&hire.reports_to).map(|fox| fox.name.clone()).unwrap_or(hire.reports_to.clone())
        };
        let hired = company.profile(&hire.fox);
        let list = |items: &[String]| if items.is_empty() { t!("appr.none").into_owned() } else { items.join(", ") };
        Some(probed_wide(
            "approval-hire",
            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .px(px(18.0))
                .py(px(16.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .child(fox_badge(&hire.name, hired.and_then(|fox| fox.portrait.as_ref()), 40.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(hire.name.clone()))
                                .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!(
                                    "appr.role_reports",
                                    role = crate::shell::organisms::workflow_chat::role_label(&hire.role),
                                    manager = manager
                                ))),
                        ),
                )
                .when(!hire.why.is_empty() && hire.why != item.summary, |this| this.child(div().text_size(px(14.0)).child(hire.why.clone())))
                .child(kv(vec![
                    kv_row(t!("co.skills"), list(&hire.skills), theme),
                    kv_row(t!("co.connectors"), list(&hire.connectors), theme),
                    kv_row(t!("needs.kind_budget"), hire.budget_usd.map(|usd| t!("home.a_month", usd = dollars(usd)).into_owned()).unwrap_or_else(|| t!("appr.none_set").into_owned()), theme),
                ]))
                .when(item.status == Status::Pending, |this| {
                    this.child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("appr.until_approve", name = hire.name)))
                }),
        ))
    }

    /// "Step 2 of Reed's plan for #contribution" and every step filed with it, each with how
    /// it stands. Nothing for an approval filed alone.
    pub(in crate::shell) fn approval_plan(&self, company: &CompanyView, item: &Approval, who: &str, now: u64, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let steps = loomfox_core::approval::plan_steps(&company.home.approvals, item);
        if steps.len() < 2 {
            return None;
        }
        let place = steps.iter().position(|step| step.n == item.n)? + 1;
        let channel = item.channel.as_deref().map(|channel| channel.trim_start_matches('#').to_string());
        let title = match &channel {
            Some(channel) => t!("appr.plan_step_channel", step = place, who = who, channel = channel).into_owned(),
            None => t!("appr.plan_step", step = place, who = who).into_owned(),
        };
        let mut rows = div().flex().flex_col().p(px(4.0)).rounded(px(12.0)).border_1().border_color(theme.border);
        for (ix, step) in steps.iter().enumerate() {
            let current = step.n == item.n;
            let fox = step.assignee.as_deref().and_then(|id| company.profile(id));
            let task = step_task(company, step);
            let title = crate::shell::pages::reply_page::full_title(step, task.as_ref().map(|(_, task)| *task));
            let (glyph, word, words): (Glyph, String, String) = match step.status {
                _ if step.waiting(now) && current => (Glyph::NeedsYou, t!("needs.waiting_for_you").into_owned(), t!("appr.becomes_task").into_owned()),
                _ if step.waiting(now) => (Glyph::NeedsYou, t!("needs.waiting_for_you").into_owned(), t!("appr.also_waiting").into_owned()),
                Status::Approved => match &task {
                    // The task's live state, as its card and Home show it (never its bare
                    // board status: "To do" beside "Queued" for one task).
                    Some((_, task)) => {
                        let state = crate::shell::organisms::home_work::row_state(company, task, now);
                        (Glyph::of(&state), crate::shell::molecules::task_state::badge_word(&state).to_string(), task.id.clone().unwrap_or_else(|| task.title.clone()))
                    },
                    None => {
                        let words = match step.decided_at.as_deref().and_then(loomfox_core::time::parse_rfc3339) {
                            Some(at) => t!("appr.you_approved_ago", ago = crate::i18n::ago(at, now)).into_owned(),
                            None => t!("appr.you_approved").into_owned(),
                        };
                        (Glyph::Done, t!("appr.approved").into_owned(), words)
                    },
                },
                Status::ChangesRequested => (Glyph::Review, t!("appr.changes_asked").into_owned(), t!("appr.you_asked_changes").into_owned()),
                Status::Declined => (Glyph::Idle, t!("appr.declined").into_owned(), t!("appr.you_declined").into_owned()),
                Status::Snoozed => (Glyph::Paused, t!("appr.snoozed").into_owned(), t!("appr.snoozed_lower").into_owned()),
                Status::Pending => (Glyph::NeedsYou, t!("needs.waiting_for_you").into_owned(), t!("appr.also_waiting").into_owned()),
            };
            let sub = match fox {
                Some(fox) => format!("{} · {words}", fox.name),
                None => words,
            };
            let n = step.n;
            let right: AnyElement = if step.waiting(now) && !current {
                probed(format!("approval-step-review-{ix}"), link_text("approval-step-review", t!("needs.review")).id(("approval-step-review", ix)).on_click(cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx))))
            } else {
                glyph_badge(glyph, word, format!("approval-step-{ix}"), theme, cx)
            };
            rows = rows.child(probed_wide(
                format!("approval-step-{ix}"),
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.0))
                    .px(px(14.0))
                    .py(px(12.0))
                    .rounded(px(10.0))
                    .when(ix > 0 && !current, |this| this.border_t_1().border_color(theme.border))
                    .when(current, |this| this.bg(brand::fox_orange().opacity(0.07)).border_1().border_color(brand::fox_orange().opacity(0.45)))
                    .child(div().pt(px(2.0)).child(crate::shell::glyph_mark(glyph, 14.0, format!("approval-step-mark-{ix}"), theme, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(div().text_size(px(13.5)).when(current, |this| this.font_weight(FontWeight::MEDIUM)).child(title))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .text_size(px(12.5))
                                    .text_color(theme.muted_foreground)
                                    .children(fox.map(|fox| fox_badge(&fox.name, fox.portrait.as_ref(), 16.0)))
                                    .child(sub),
                            ),
                    )
                    .child(right),
            ));
        }
        Some(probed_wide(
            "approval-plan",
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(10.0))
                        .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(title))
                        .children(channel.map(|channel| {
                            let label = t!("appr.open_channel", channel = channel).into_owned();
                            div().ml_auto().child(probed(
                                "approval-open-channel",
                                link_text("approval-open-channel", label).text_size(px(13.0)).on_click(cx.listener(move |this, _, _, cx| this.open_channel(&channel, cx))),
                            ))
                        })),
                )
                .child(rows),
        ))
    }

    /// The note and the buttons while it waits on you; what happened once decided.
    fn approval_decision(&self, company: &CompanyView, item: &Approval, who: &str, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let n = item.n;
        // Its decision is under way (a folder Allow runs off the UI thread).
        let deciding = self.co.nyd.decisions.busy(&company.path, n);
        if item.status.decided() {
            return self.approval_outcome(company, item, now, theme, cx);
        }
        // Folder access has nothing to say back: no note.
        let note = self.co.nyd.note.as_ref().filter(|(at, _)| *at == n && item.kind != Kind::Access).map(|(_, input)| input.clone());
        let changes = self.co.nyd.changes;
        let asking = self.co.nyd.asking;
        let note_box = note.map(|input| {
            probed_wide(
                "approval-note",
                div()
                    .w_full()
                    .rounded(px(10.0))
                    .when(asking, |this| this.border_1().border_color(brand::fox_orange()))
                    .when(changes, |this| this.border_1().border_color(brand::review()).shadow(vec![gpui::BoxShadow {
                        color: brand::review().opacity(0.18),
                        offset: gpui::point(px(0.0), px(0.0)),
                        blur_radius: px(0.0),
                        spread_radius: px(3.0),
                        inset: false,
                    }]))
                    .child(input),
            )
        });
        let snoozed = item.snoozed_until.as_deref().and_then(loomfox_core::time::parse_rfc3339).filter(|_| item.status == Status::Snoozed);
        let buttons = if asking {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(probed(
                    "approval-send-ask",
                    Button::new("approval-send-ask", t!("appr.ask_who", who = who))
                        .trailing(Kbd::new("⌘↵"))
                        .on_click(cx.listener(move |this, _, window, cx| this.ask_here(n, window, cx))),
                ))
                .child(probed(
                    "approval-cancel-ask",
                    Button::new("approval-cancel-ask", t!("common.cancel"))
                        .variant(ButtonVariant::Ghost)
                        .trailing(Kbd::new("esc"))
                        .on_click(cx.listener(|this, _, window, cx| this.close_detail_changes(window, cx))),
                ))
                .child(div().flex_1().min_w_0().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("appr.answers_here", who = who)))
        } else if changes {
            let send = if item.workflow.is_some() { t!("co.send_back").into_owned() } else { t!("home.send_to", name = who).into_owned() };
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(probed(
                    "approval-send-changes",
                    // Request changes is blue, as the note's ring is: not the orange of Approve.
                    div()
                        .id("approval-send-changes")
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(36.0))
                        .px(px(16.0))
                        .rounded(px(9.0))
                        .cursor_pointer()
                        .bg(brand::review())
                        .hover(|this| this.opacity(0.9))
                        .text_color(brand::ink())
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(send)
                        .child(Kbd::new("⌘↵"))
                        .on_click(cx.listener(move |this, _, _, cx| this.decide_here(n, Status::ChangesRequested, cx))),
                ))
                .child(probed(
                    "approval-cancel-changes",
                    Button::new("approval-cancel-changes", t!("common.cancel"))
                        .variant(ButtonVariant::Ghost)
                        .trailing(Kbd::new("esc"))
                        .on_click(cx.listener(|this, _, window, cx| this.close_detail_changes(window, cx))),
                ))
        } else if let Some(ask) = crate::shell::pages::access_blockers::blocker_ask(item).filter(|_| item.status == Status::Pending) {
            self.blocker_buttons(item, ask, theme, cx)
        } else if let Some(ask) = command_ask(item) {
            let checked = Some(&ask.hash).filter(|hash| !hash.is_empty());
            let always = checked.is_some() && ask.always;
            // Or Always allow for the connector this call goes to: every tool of it, this call too.
            let connector = (checked.is_some() && !ask.always && !ask.connector.is_empty()).then(|| ask.connector_name.clone());
            // Or for every call of the agent's own tool this is (an edit, a web fetch).
            let tool_rule = (checked.is_some() && !ask.always && connector.is_none() && !ask.tool_rule.is_empty()).then(|| ask.tool_rule.clone());
            let programs = program_names(&ask.programs);
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(probed(
                            "card-approve",
                            if deciding {
                                Button::new("card-approve", t!("needs.allowing")).leading(crate::shell::glyph_mark(Glyph::Working, 14.0, "card-approve-busy", theme, cx)).disabled(true)
                            } else {
                                // One Loomfox can't check (no record of its call) can only be denied.
                                Button::new("card-approve", t!("needs.allow_once"))
                                    .leading(icon(CHECK).size(px(14.0)).text_color(brand::ink()))
                                    .trailing(Kbd::new("⌘↵"))
                                    .disabled(checked.is_none())
                                    .on_click(cx.listener(move |this, _, _, cx| this.decide_here(n, Status::Approved, cx)))
                            },
                        ))
                        .when(always || connector.is_some() || tool_rule.is_some(), |this| {
                            let label = match (&connector, &tool_rule) {
                                (Some(name), _) => t!("needs.always_allow_connector", name = name).into_owned(),
                                (None, Some(tool)) => crate::shell::templates::companies::tool_always_label(tool, &ask.tool_folder),
                                (None, None) => t!("needs.always_allow_programs", programs = programs).into_owned(),
                            };
                            this.child(probed(
                                "card-always",
                                Button::new("card-always", label)
                                    .variant(ButtonVariant::Outline)
                                    .disabled(deciding)
                                    .trailing(Kbd::new("A"))
                                    .on_click(cx.listener(move |this, _, _, cx| this.always_allow_here(n, cx))),
                            ))
                        })
                        .child(probed(
                            "card-decline",
                            Button::new("card-decline", t!("needs.deny"))
                                .variant(ButtonVariant::Outline)
                                .disabled(deciding)
                                .trailing(Kbd::new("D"))
                                .on_click(cx.listener(move |this, _, _, cx| this.decide_here(n, Status::Declined, cx))),
                        )),
                )
                // What a connector's Always allow reaches: its URL or command, as the bot was started with it.
                .when(connector.is_some() && !ask.connector_shown.is_empty(), |this| {
                    this.child(probed("card-reaches", div().text_size(px(12.5)).text_color(theme.muted_foreground).whitespace_normal().child(t!("ch.reaches", what = loomfox_core::visible::escaped(&ask.connector_shown)).into_owned())))
                })
                .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(match checked {
                    Some(_) if connector.is_some() => t!("appr.cmd_footnote_connector", who = who, name = connector.as_deref().unwrap_or_default()).into_owned(),
                    Some(_) if tool_rule.is_some() => t!("appr.cmd_footnote_tool", who = who, what = crate::shell::templates::companies::tool_always_label(tool_rule.as_deref().unwrap_or_default(), &ask.tool_folder)).into_owned(),
                    Some(_) if always => always_footnote(&ask.programs),
                    // Why there is no Always allow, in a line.
                    // Not a shell command: none is offered for this one (the connector is read-only or
                    // Ask first, or the run loads your own setup).
                    Some(_) if ask.tool != "Bash" => t!("appr.cmd_footnote", who = who).into_owned(),
                    Some(_) => {
                        let why = if ask.tool != "Bash" {
                            t!("appr.cmd_always_shell")
                        } else if ask.covered {
                            t!("appr.cmd_always_denied")
                        } else if !ask.plain {
                            t!("appr.cmd_always_no")
                        } else {
                            t!("appr.cmd_always_elsewhere")
                        };
                        format!("{} {why}", t!("appr.cmd_footnote", who = who))
                    },
                    None => t!("appr.cmd_unchecked").into_owned(),
                }))
        } else if item.kind == Kind::Access {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(probed(
                    "card-approve",
                    if deciding {
                        Button::new("card-approve", t!("needs.allowing")).leading(crate::shell::glyph_mark(Glyph::Working, 14.0, "card-approve-busy", theme, cx)).disabled(true)
                    } else {
                        Button::new("card-approve", t!("needs.allow"))
                            .leading(icon(CHECK).size(px(14.0)).text_color(brand::ink()))
                            .trailing(Kbd::new("⌘↵"))
                            .on_click(cx.listener(move |this, _, _, cx| this.decide_here(n, Status::Approved, cx)))
                    },
                ))
                .child(probed(
                    "card-decline",
                    Button::new("card-decline", t!("needs.not_now"))
                        .variant(ButtonVariant::Outline)
                        .disabled(deciding)
                        .trailing(Kbd::new("esc"))
                        .on_click(cx.listener(move |this, _, _, cx| this.decide_here(n, Status::Declined, cx))),
                ))
                .child(div().flex_1().min_w_0().text_right().text_size(px(12.5)).text_color(theme.muted_foreground).child(
                    if item.access.as_ref().is_some_and(|ask| ask.post.is_some()) {
                        t!("appr.not_now_message", who = who).into_owned()
                    } else {
                        t!("appr.not_now_run", who = who).into_owned()
                    },
                ))
        } else if item.kind == Kind::Browser {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(probed(
                    "card-approve",
                    Button::new("card-approve", if item.browser.as_ref().is_some_and(|step| step.action == "signin") { t!("needs.signed_in") } else { t!("needs.allow_once") })
                        .on_click(cx.listener(move |this, _, _, cx| this.decide_here(n, Status::Approved, cx))),
                ))
                .child(probed(
                    "card-take-over",
                    Button::new("card-take-over", t!("home.take_over"))
                        .variant(ButtonVariant::Outline)
                        .on_click(cx.listener(move |this, _, window, cx| this.take_over_browser(n, window, cx))),
                ))
                .child(probed(
                    "card-decline",
                    Button::new("card-decline", t!("home.deny")).variant(ButtonVariant::Ghost).on_click(cx.listener(move |this, _, _, cx| this.decide_here(n, Status::Declined, cx))),
                ))
        } else {
            let waiting = loomfox_core::approval::waiting_steps(&company.home.approvals, item, now).len();
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(probed(
                    "card-approve",
                    Button::new("card-approve", approve_word(item.kind))
                        .leading(icon(CHECK).size(px(14.0)).text_color(brand::ink()))
                        .trailing(Kbd::new("⌘↵"))
                        .on_click(cx.listener(move |this, _, _, cx| this.decide_here(n, Status::Approved, cx))),
                ))
                .when(can_ask(item), |this| {
                    let label = if item.answered() { t!("appr.ask_follow_up").into_owned() } else { t!("appr.ask_who", who = who).into_owned() };
                    let asker = who.to_string();
                    this.child(probed(
                        "card-ask",
                        Button::new("card-ask", label)
                            .variant(ButtonVariant::Outline)
                            .trailing(Kbd::new("Q"))
                            .on_click(cx.listener(move |this, _, window, cx| this.open_detail_ask(&asker, window, cx))),
                    ))
                })
                .child(probed(
                    "card-changes",
                    Button::new("card-changes", if item.workflow.is_some() { t!("co.send_back") } else { t!("co.request_changes") })
                        .variant(ButtonVariant::Outline)
                        .trailing(Kbd::new("R"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_detail_changes(window, cx))),
                ))
                .child(probed(
                    "card-decline",
                    Button::new("card-decline", t!("needs.decline")).variant(ButtonVariant::Ghost).on_click(cx.listener(move |this, _, _, cx| this.decide_here(n, Status::Declined, cx))),
                ))
                .when(item.open_question().is_some(), |this| {
                    this.child(div().flex_1().min_w_0().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("appr.decide_or_wait", who = who)))
                })
                .when(waiting >= 2, |this| {
                    this.child(div().ml_auto().child(probed(
                        "approval-approve-plan",
                        Button::new("approval-approve-plan", t!("appr.approve_plan", who = who, count = waiting))
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(move |this, _, _, cx| this.approve_plan(n, cx))),
                    )))
                })
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .children(snoozed.map(|until| {
                div().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("appr.snoozed_until", at = clock(until, now)))
            }))
            .children(note_box)
            .children(self.folder_scope(company, item, who, theme, cx))
            .child(buttons)
            .into_any_element()
    }

    /// An open folder request's choice of how far Allow reaches: the bots waiting on it, in this
    /// folder only (the default), those bots in all the company's channel folders, or every bot
    /// of the company, which you pick on purpose.
    fn folder_scope(&self, company: &CompanyView, item: &Approval, who: &str, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ask = item.access.as_ref().filter(|ask| {
            item.kind == Kind::Access && ask.kind == loomfox_core::approval::AccessKind::FolderTrust && item.status == Status::Pending && ask.project.is_none()
        })?;
        let n = item.n;
        let level = self.co.nyd.folder_level.filter(|(at, _)| *at == n).map(|(_, level)| level).unwrap_or_default();
        let waiting: Vec<String> = ask.waiters().into_iter().map(|waiter| company.fox_name(&waiter.fox)).collect();
        let (names, whose) = match waiting.len() {
            1 => (who.to_string(), t!("appr.whose_agent", who = who, agent = ask.agent).into_owned()),
            _ => (loomfox_core::approval::join_names(&waiting), loomfox_core::approval::join_names(&waiting)),
        };
        let folder_text = t!("appr.scope_folder", whose = whose, folder = crate::shell::templates::companies::folder_words(&ask.place)).into_owned();
        let bots_text = t!("appr.scope_bots", names = names).into_owned();
        let every_text = t!("appr.scope_every", company = company.name).into_owned();
        let radio = |id: &'static str, to: FolderLevel, text: String, cx: &mut Context<Self>| {
            let on = level == to;
            probed_wide(
                id,
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(px(13.5))
                    .cursor_pointer()
                    .when(!on, |this| this.text_color(theme.muted_foreground))
                    .child(
                        div()
                            .flex_none()
                            .size(px(14.0))
                            .rounded_full()
                            .border_1()
                            .border_color(if on { brand::fox_orange() } else { theme.border })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(on, |this| this.child(div().size(px(6.0)).rounded_full().bg(brand::fox_orange()))),
                    )
                    .child(div().flex_1().min_w_0().child(text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.co.nyd.folder_level = Some((n, to));
                        cx.notify();
                    })),
            )
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .px(px(16.0))
                .py(px(14.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .child(radio("approval-scope-folder", FolderLevel::Folder, folder_text, cx))
                .child(radio("approval-scope-bots", FolderLevel::Bots, bots_text, cx))
                .child(radio("approval-scope-every", FolderLevel::Everyone, every_text, cx))
                .into_any_element(),
        )
    }

    /// What happened: "You approved this at 05:48." with your note, what Loomfox did because
    /// of it, and the task it names.
    fn approval_outcome(&self, company: &CompanyView, item: &Approval, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if command_ask(item).is_some() {
            return self.command_outcome(company, item, now, theme, cx);
        }
        if item.kind == Kind::Access {
            return self.folder_outcome(company, item, now, theme, cx);
        }
        let at = item.decided_at.as_deref().and_then(loomfox_core::time::parse_rfc3339).map(|at| clock(at, now));
        let key = match (item.status, at.is_some()) {
            (Status::Approved, true) => "appr.outcome_approved_at",
            (Status::Approved, false) => "appr.outcome_approved",
            (Status::ChangesRequested, true) => "appr.outcome_changes_at",
            (Status::ChangesRequested, false) => "appr.outcome_changes",
            (_, true) => "appr.outcome_declined_at",
            (_, false) => "appr.outcome_declined",
        };
        let mut text = t!(key, at = at.unwrap_or_default()).into_owned();
        let carried = item.carried();
        // Only what deciding itself does (`approval::decide` and the app's decide), and only
        // once it is all done.
        match (item.status, item.kind) {
            _ if carried != Carried::Done => {},
            (Status::Approved, Kind::Hire) => {
                if let Some(hire) = &item.hire {
                    text.push_str(&t!("appr.joined", name = hire.name));
                }
            },
            (Status::Declined, Kind::Hire) => {
                if let Some(hire) = &item.hire {
                    text.push_str(&t!("appr.folder_trashed", name = hire.name));
                }
            },
            (Status::Approved, Kind::Connector) => {
                if let Some(ask) = &item.connector {
                    let name = company.profile(&ask.fox).map(|fox| fox.name.clone()).unwrap_or_else(|| ask.fox.clone());
                    text.push_str(&t!("appr.has_connector", name = name, id = ask.id, access = ask.access));
                }
            },
            (Status::Approved, _) if item.mail.is_some() => text.push_str(&t!("appr.message_out")),
            _ => {},
        }
        let task = linked_task(company, item);
        let name = |id: &str| company.fox_name(id);
        let followed = follow_up_line(item, task.as_ref().and_then(|(_, task)| task.id.as_deref()).or(item.task.as_deref()), &name);
        let short = carried_line(item, &|handle| mailbox_owner(company, handle));
        let detail = carried_detail(item);
        let glyph = match carried {
            Carried::Done => status_glyph(item.status).0,
            Carried::Doing => Glyph::Working,
            Carried::Failed => Glyph::Failed,
            Carried::Unknown | Carried::CantCheck => Glyph::Interrupted,
        };
        let n = item.n;
        let retry = item.can_retry().then(|| {
            let label = if carried == Carried::Failed { t!("appr.try_again") } else { t!("appr.try_again_anyway") };
            let busy = self.co.nyd.decisions.busy(&company.path, n);
            probed(
                "approval-try-again",
                Button::new("approval-try-again", label)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.retry_approval(n, cx))),
            )
        });
        let open_task = task.map(|(project, task)| {
            let key = task.key.clone();
            let label = match task.id.clone() {
                Some(id) => t!("appr.open_id", id = id).into_owned(),
                None => t!("appr.open_task").into_owned(),
            };
            probed(
                "approval-open-task",
                Button::new("approval-open-task", label)
                    .variant(ButtonVariant::Outline)
                    .on_click(cx.listener(move |this, _, window, cx| this.open_task_page(&project, &key, window, cx))),
            )
        });
        let buttons: Vec<AnyElement> = retry.into_iter().chain(open_task).collect();
        // The status icon, then the words with the buttons under them: nothing beside the words
        // takes their room on a narrow page.
        probed_wide(
            "approval-outcome",
            div()
                .flex()
                .items_start()
                .gap(px(12.0))
                .px(px(16.0))
                .py(px(14.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(match carried {
                    Carried::Done | Carried::Doing => brand::done().opacity(0.22),
                    _ => brand::review().opacity(0.4),
                })
                .bg(brand::panel_raised())
                .child(div().flex_none().mt(px(3.0)).child(crate::shell::glyph_mark(glyph, 14.0, "approval-outcome-mark", theme, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(div().text_size(px(14.0)).font_weight(FontWeight::MEDIUM).child(text))
                        .when_some(short, |this, line| {
                            this.child(probed_wide("approval-carried", div().text_size(px(13.0)).child(line)))
                        })
                        .when_some(detail, |this, line| {
                            this.child(probed_wide(
                                "approval-carried-detail",
                                div().text_size(px(12.0)).text_color(theme.muted_foreground).child(line),
                            ))
                        })
                        .when_some(followed, |this, line| {
                            this.child(probed_wide("approval-follow-up", div().text_size(px(13.0)).child(line)))
                        })
                        .when_some(item.decision_note.clone(), |this, note| {
                            this.child(div().text_size(px(13.0)).text_color(theme.muted_foreground).child(t!("appr.your_note", note = note)))
                        })
                        .when(!buttons.is_empty(), |this| this.child(div().mt(px(8.0)).flex().flex_wrap().gap(px(8.0)).children(buttons))),
                ),
        )
    }

    /// A bot's card beside a page: face, name, role and manager, what it does now, what it runs
    /// on, and its spend this month with the meter.
    /// A folder-access item you answered: allowed (the bot can work there), or set aside with Not
    /// now, which still has Allow.
    /// What came of a command request: allowed once, denied, timed out
    /// or let go when the agent stopped waiting.
    fn command_outcome(&self, company: &CompanyView, item: &Approval, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let who = self.asker_name(company, item);
        let at = item.decided_at.as_deref().and_then(loomfox_core::time::parse_rfc3339).map(|at| clock(at, now)).unwrap_or_default();
        let note = item.decision_note.clone().unwrap_or_default();
        let text = match (item.status, note.as_str()) {
            (Status::Approved, loomfox_core::approval::ALWAYS_ALLOWED) => match command_ask(item).map(|ask| ask.connector_name.as_str()).filter(|name| !name.is_empty()) {
                Some(name) => t!("appr.cmd_always_connector", at = at, who = who, name = name).into_owned(),
                None if command_ask(item).is_some_and(|ask| ask.tool != "Bash") => t!("appr.cmd_always_tool", at = at, who = who).into_owned(),
                None => t!("appr.cmd_always", at = at, who = who).into_owned(),
            },
            (Status::Approved, _) => t!("appr.cmd_once", at = at, who = who).into_owned(),
            (_, loomfox_core::approval::command::DENIED) => t!("appr.cmd_denied", at = at, who = who).into_owned(),
            (_, note) if note.starts_with(loomfox_core::approval::command::TIMED_OUT) => t!("appr.cmd_timed_out", why = note).into_owned(),
            (_, loomfox_core::approval::command::GONE) => t!("appr.cmd_gone", who = who).into_owned(),
            (Status::Pending, _) if !item.waiting(now) => t!("appr.cmd_timed_out", why = loomfox_core::approval::command::timed_out_note(9)).into_owned(),
            _ => t!("appr.cmd_denied", at = at, who = who).into_owned(),
        };
        let (glyph, _) = status_glyph(item.status);
        probed_wide(
            "approval-outcome",
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .px(px(16.0))
                .py(px(14.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .child(crate::shell::glyph_mark(glyph, 14.0, "approval-outcome-mark", theme, cx))
                .child(div().flex_1().min_w_0().text_size(px(14.0)).child(text)),
        )
        .into_any_element()
    }

    fn folder_outcome(&self, company: &CompanyView, item: &Approval, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let n = item.n;
        let at = item.decided_at.as_deref().and_then(loomfox_core::time::parse_rfc3339).map(|at| clock(at, now)).unwrap_or_default();
        let who = self.asker_name(company, item);
        let allowed = item.status == Status::Approved;
        let ask = item.access.clone().unwrap_or_default();
        let recorded = if ask.agent == "Codex" {
            t!("appr.codex_flag").into_owned()
        } else {
            t!("appr.recorded_trusted", agent = ask.agent).into_owned()
        };
        let next = if ask.post.is_some() {
            t!("appr.starting_again", who = who).into_owned()
        } else if ask.prompt.is_some() {
            t!("appr.run_starting", who = who).into_owned()
        } else {
            t!("appr.can_work_now", who = who, folder = crate::shell::templates::companies::folder_words(&ask.place)).into_owned()
        };
        let text = if allowed {
            t!("appr.you_allowed", folder = crate::shell::templates::companies::folder_words(&ask.place), at = at, recorded = recorded, next = next).into_owned()
        } else if item.decision_note.as_deref() == Some(loomfox_core::approval::NOT_NOW) {
            t!("appr.you_not_now", at = at, who = who).into_owned()
        } else {
            item.decision_note.clone().unwrap_or_else(|| t!("appr.closed").into_owned())
        };
        let still_open = !allowed && item.decision_note.as_deref() == Some(loomfox_core::approval::NOT_NOW);
        probed_wide(
            "approval-outcome",
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .px(px(16.0))
                .py(px(14.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(if allowed { brand::done().opacity(0.22) } else { theme.border })
                .bg(brand::panel_raised())
                .child(crate::shell::glyph_mark(if allowed { Glyph::Done } else { Glyph::Paused }, 14.0, "approval-outcome-mark", theme, cx))
                .child(div().flex_1().min_w_0().text_size(px(14.0)).font_weight(FontWeight::MEDIUM).child(text))
                .when(still_open, |this| {
                    let deciding = self.co.nyd.decisions.busy(&company.path, n);
                    this.child(probed(
                        "card-approve",
                        if deciding {
                            Button::new("card-approve", t!("needs.allowing")).leading(crate::shell::glyph_mark(Glyph::Working, 14.0, "card-approve-busy", theme, cx)).disabled(true)
                        } else {
                            Button::new("card-approve", t!("needs.allow"))
                                .trailing(Kbd::new("⌘↵"))
                                .on_click(cx.listener(move |this, _, _, cx| this.decide_here(n, Status::Approved, cx)))
                        },
                    ))
                })
                .when_some(item.channel.clone().filter(|_| allowed), |this, channel| {
                    let label = t!("appr.open_channel", channel = channel).into_owned();
                    this.child(probed(
                        "approval-open-channel",
                        Button::new("approval-open-channel", label)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .on_click(cx.listener(move |this, _, _, cx| this.open_channel(&channel, cx))),
                    ))
                }),
        )
    }

    pub(in crate::shell) fn bot_card(&self, company: &CompanyView, fox: &FoxView, probe: &'static str, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let role = fox.role.clone().filter(|role| !role.is_empty()).map(|role| crate::shell::organisms::workflow_chat::role_label(&role));
        let reports = match manager_name(company, fox).as_str() {
            "You" => t!("home.reports_to_you").into_owned(),
            name => t!("home.reports_to", name = name).into_owned(),
        };
        let sub = role.map(|role| format!("{role} · {reports}")).unwrap_or(reports);
        let spent = company.home.spend_by_fox.get(&fox.id).copied().unwrap_or(0.0);
        let limit = limit_usd(fox);
        let spend = match limit {
            Some(limit) => t!("appr.spend_of", spent = dollars(spent), limit = dollars(limit)).into_owned(),
            None => t!("appr.spend_month", spent = dollars(spent)).into_owned(),
        };
        let share = limit.filter(|limit| *limit > 0.0).map(|limit| (spent / limit).clamp(0.0, 1.0) as f32);
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(self.bot_link(format!("{probe}-face"), &fox.id, LinkLook::Face, fox_badge(&fox.name, fox.portrait.as_ref(), 40.0), cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(self.bot_link(
                                format!("{probe}-name"),
                                &fox.id,
                                LinkLook::Name,
                                div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child(fox.name.clone()),
                                cx,
                            ))
                            .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(sub)),
                    ),
            )
            .child(probed_wide(
                probe,
                kv(vec![
                    kv_row(t!("appr.now"), crate::shell::organisms::org_side::node_line(fox, company).text, theme),
                    kv_row(t!("appr.runs_on"), self.runs_on_label(fox), theme),
                    kv_row(t!("notify.spend"), spend, theme),
                ]),
            ))
            .children(share.map(|share| meter(share, theme)))
    }

    /// Where your questions on `item` stand: None when nothing was asked or it is decided.
    pub(in crate::shell) fn question_state(&self, company: &CompanyView, item: &Approval) -> Option<QuestionState> {
        if item.questions.is_empty() || item.status.decided() {
            return None;
        }
        if item.answered() {
            return Some(QuestionState::Answered);
        }
        Some(match crate::shell::pages::reply_page::bot_turn(company, &item.requested_by) {
            crate::data::Turn::Working { .. } => QuestionState::Answering,
            _ => QuestionState::Asked,
        })
    }

    /// What you asked before deciding and the answers, above the decision: "You 07:01 · Is
    /// this for local or remote on PR?", then Reed's answer, or Reed at work on it.
    fn approval_questions(&self, company: &CompanyView, item: &Approval, who: &str, now: u64, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if item.questions.is_empty() {
            return None;
        }
        let asker = company.profile(&item.requested_by);
        let face = || fox_badge(who, asker.and_then(|fox| fox.portrait.as_ref()), 24.0);
        let when = |at: &str| loomfox_core::time::parse_rfc3339(at).map(|at| clock(at, now)).unwrap_or_default();
        let row = |face: AnyElement, name: String, meta: String, body: AnyElement| {
            div()
                .flex()
                .items_start()
                .gap(px(12.0))
                .child(face)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(8.0))
                                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(name))
                                .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(meta)),
                        )
                        .child(body),
                )
        };
        let turn = crate::shell::pages::reply_page::bot_turn(company, &item.requested_by);
        let mut thread = div().flex().flex_col().gap(px(16.0)).px(px(18.0)).py(px(16.0)).rounded(px(12.0)).border_1().border_color(theme.border).bg(brand::panel());
        for (ix, question) in item.questions.iter().enumerate() {
            thread = thread.child(probed_wide(
                format!("approval-question-{ix}"),
                row(you_avatar(24.0, theme), t!("common.you").into_owned(), when(&question.at), div().text_size(px(14.5)).line_height(px(23.0)).child(question.text.clone()).into_any_element()),
            ));
            let answer = match (&question.answer, turn) {
                (Some(answer), _) => row(
                    face(),
                    who.to_string(),
                    question.answered_at.as_deref().map(when).unwrap_or_default(),
                    div().text_size(px(14.5)).line_height(px(23.0)).child(answer.clone()).into_any_element(),
                ),
                (None, crate::data::Turn::Working { since }) => row(
                    face(),
                    who.to_string(),
                    t!("appr.reading_question").into_owned(),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(13.0))
                        .text_color(brand::fox_orange())
                        .child(crate::shell::glyph_mark(Glyph::Working, 13.0, format!("approval-answering-{ix}"), theme, cx))
                        .child(t!("appr.working_for", age = crate::i18n::age(now.saturating_sub(since))))
                        .into_any_element(),
                ),
                (None, _) => {
                    let reached = self.co.nyd.reached.get(&item.n).cloned().filter(|_| ix + 1 == item.questions.len());
                    row(
                        face(),
                        who.to_string(),
                        t!("appr.not_answered").into_owned(),
                        div().text_size(px(13.0)).text_color(theme.muted_foreground).child(reached.unwrap_or_else(|| t!("appr.gets_question", who = who).into_owned())).into_any_element(),
                    )
                },
            };
            thread = thread.child(probed_wide(format!("approval-answer-{ix}"), answer));
        }
        Some(probed_wide("approval-questions", thread))
    }

    /// Beside the page: who gets the work, the approval's details, and nothing invented.
    fn approval_rail(&self, company: &CompanyView, item: &Approval, who: &str, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        // Who gets the work; for an approval that names nobody, the one who asks.
        let worker = worker_of(company, item).or_else(|| company.profile(&item.requested_by));
        let worker_block = worker.map(|fox| self.bot_card(company, fox, "approval-worker", theme, cx));
        let asker = company.profile(&item.requested_by);
        let asked_by = div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(self.bot_link("approval-asker-face", &item.requested_by, LinkLook::Face, fox_badge(who, asker.and_then(|fox| fox.portrait.as_ref()), 18.0), cx))
            .child(
                div().flex().gap_1().child(self.bot_link("approval-asker-name", &item.requested_by, LinkLook::Name, who.to_string(), cx)).children(
                    asker
                        .and_then(|fox| fox.role.clone())
                        .filter(|role| !role.is_empty())
                        .map(|role| format!("· {}", crate::shell::organisms::workflow_chat::role_label(&role))),
                ),
            );
        if let Some(ask) = item.access.as_ref().filter(|_| item.kind == Kind::Access) {
            return self.access_rail(company, item, ask, worker_block, theme, cx);
        }
        let mut rows = vec![kv_row(t!("appr.asked_by"), asked_by, theme), kv_row(t!("appr.kind"), kind_word(item.kind), theme)];
        if let Some(step) = &item.browser {
            if !step.detail.is_empty() {
                rows.push(kv_row(t!("appr.step"), step.detail.clone(), theme));
            }
            if !step.url.is_empty() {
                rows.push(kv_row(t!("appr.page"), div().truncate().child(step.url.clone()), theme));
            }
        }
        if let Some(channel) = item.channel.as_deref().map(|channel| channel.trim_start_matches('#').to_string()) {
            let label = format!("# {channel}");
            rows.push(kv_row(
                t!("appr.channel"),
                probed("approval-channel", link_text("approval-channel", label).on_click(cx.listener(move |this, _, _, cx| this.open_channel(&channel, cx)))),
                theme,
            ));
        }
        rows.push(kv_row(t!("appr.project"), self.approval_project(company, item, theme, cx), theme));
        // The task's page, when the company has it: "OPN-1 · Reproduce the…", the whole title
        // on hover.
        match step_task(company, item) {
            Some((project, row)) => {
                let key = row.key.clone();
                let label = match &row.id {
                    Some(id) => format!("{id} · {}", row.title),
                    None => row.title.clone(),
                };
                let link = link_text("approval-task", label)
                    .flex_shrink(1.0)
                    .min_w_0()
                    .truncate()
                    .on_click(cx.listener(move |this, _, window, cx| this.open_task_page(&project, &key, window, cx)));
                let value = div().min_w_0().overflow_hidden().child(crate::ui::tooltip::Tooltip::new("approval-task-tip", row.title.clone()).trigger(link));
                rows.push(kv_row(t!("appr.task"), probed_wide("approval-task", value), theme));
            },
            None => {
                if let Some(task) = &item.task {
                    rows.push(kv_row(t!("appr.task"), div().truncate().child(task.clone()), theme));
                }
            },
        }
        if !item.files.is_empty() {
            let chips = item.files.iter().enumerate().map(|(ix, file)| {
                let chip = file_chip(&company.path, file);
                let full = crate::shell::display_path(&chip.path);
                let path = chip.path.clone();
                let body = div()
                    .id(("approval-file", ix))
                    .max_w_full()
                    .px_2()
                    .py(px(1.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .text_xs()
                    .truncate()
                    .when(chip.exists, |this| {
                        this.cursor_pointer().hover(|this| this.border_color(theme.ring)).on_click(cx.listener(move |this, _, window, cx| {
                            this.open_approval_file(path.clone(), window, cx)
                        }))
                    })
                    .when(!chip.exists, |this| this.text_color(theme.muted_foreground))
                    .child(if chip.exists { chip.name.clone() } else { t!("appr.file_missing", name = chip.name).into_owned() });
                let tip = if chip.exists { full } else { t!("appr.file_gone", path = full).into_owned() };
                probed(
                    format!("approval-file-{ix}"),
                    crate::ui::tooltip::Tooltip::new(("approval-file-tip", ix), tip).trigger(body),
                )
            });
            rows.push(kv_row(t!("appr.files"), div().flex().flex_wrap().gap_1().children(chips), theme));
        }
        let open = item.waiting(now) || item.status == Status::Snoozed;
        let deadline = item.decide_by.as_deref().and_then(loomfox_core::time::parse_rfc3339);
        let by = deadline.map(|by| {
            let word = crate::shell::organisms::home_work::day_word(by, now);
            let mut chars = word.chars();
            chars.next().map(|first| first.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
        });
        let n = item.n;
        rows.push(kv_row(
            t!("appr.decide_by"),
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(div().when(by.is_none(), |this| this.text_color(theme.muted_foreground)).child(by.unwrap_or_else(|| t!("appr.no_deadline").into_owned())))
                .when(open && item.status != Status::Snoozed && item.kind != Kind::Access, |this| {
                    this.child(div().text_color(theme.muted_foreground).child("·")).child(probed(
                        "approval-snooze",
                        link_text("approval-snooze", t!("appr.snooze")).on_click(cx.listener(move |this, _, _, cx| this.snooze_approval(n, cx))),
                    ))
                }),
            theme,
        ));
        div()
            .id("approval-rail")
            .w(px(320.0))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .px(px(20.0))
            .py(px(22.0))
            .flex()
            .flex_col()
            .gap(px(22.0))
            .children(worker_block.map(|block| block.into_any_element()))
            .when(worker.is_some(), |this| this.child(rule(theme)))
            .child(probed_wide("approval-details", kv(rows)))
            .when(can_ask(item) || !item.questions.is_empty(), |this| {
                this.child(rule(theme)).child(div().text_size(px(12.5)).line_height(px(19.0)).text_color(theme.muted_foreground).child(
                    t!("appr.questions_stay"),
                ))
            })
            .into_any_element()
    }

    /// An access request's rail: the bot, then what kind of access, which agent, where it was
    /// asked and what waits on it.
    fn access_rail(
        &self,
        company: &CompanyView,
        item: &Approval,
        ask: &loomfox_core::approval::AccessRequest,
        worker_block: Option<Div>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // One bot: its card and agent. Several wait on the folder: each bot with its agent.
        let group = !ask.also.is_empty();
        let bots = group.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .children(ask.waiters().into_iter().enumerate().map(|(ix, waiter)| {
                    let fox = company.profile(&waiter.fox);
                    let name = fox.map(|fox| fox.name.clone()).unwrap_or_else(|| waiter.fox.clone());
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(self.bot_link(format!("approval-waiter-{ix}-face"), &waiter.fox, LinkLook::Face, fox_badge(&name, fox.and_then(|fox| fox.portrait.as_ref()), 28.0), cx))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(self.bot_link(format!("approval-waiter-{ix}"), &waiter.fox, LinkLook::Name, name, cx))
                                .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(waiter.agent.clone())),
                        )
                }))
        });
        let worker_block = if group { None } else { worker_block };
        let mut rows = vec![kv_row(t!("appr.kind"), t!("co.access_kind", kind = ask.kind.words()).into_owned(), theme)];
        if !group {
            rows.push(kv_row(t!("appr.agent"), ask.agent.clone(), theme));
        }
        match item.channel.as_deref().map(|channel| channel.trim_start_matches('#').to_string()) {
            Some(channel) => {
                let label = format!("# {channel}");
                rows.push(kv_row(
                    t!("appr.asked_in"),
                    probed("approval-channel", link_text("approval-channel", label).on_click(cx.listener(move |this, _, _, cx| this.open_channel(&channel, cx)))),
                    theme,
                ));
            },
            None => rows.push(kv_row(t!("appr.asked_in"), ask.place.clone(), theme)),
        }
        let waiting = if item.status == Status::Approved { t!("appr.nothing").into_owned() } else { ask.why.clone() };
        rows.push(kv_row(t!("appr.waiting"), div().flex_1().min_w_0().child(waiting), theme));
        if ask.kind == loomfox_core::approval::AccessKind::Command {
            if !ask.tool.is_empty() {
                rows.push(kv_row(t!("appr.tool"), ask.tool.clone(), theme));
            }
            // Whatever else the call asks for (a timeout, the sandbox off): shown, never hidden.
            if !ask.extra.is_empty() {
                rows.push(kv_row(t!("appr.cmd_options"), div().flex_1().min_w_0().child(loomfox_core::visible::escaped(&ask.extra)), theme));
            }
            if !ask.cwd.is_empty() {
                rows.push(kv_row(t!("appr.cmd_cwd"), div().flex_1().min_w_0().child(loomfox_core::visible::escaped(&ask.cwd)), theme));
            }
            let now = loomfox_core::time::now_secs();
            if item.waiting(now)
                && let Some(at) = ask.expires.as_deref().and_then(loomfox_core::time::parse_rfc3339)
            {
                rows.push(kv_row(t!("appr.times_out"), t!("appr.times_out_in", age = crate::i18n::age(at.saturating_sub(now))).into_owned(), theme));
            }
        }
        let wide = item.status == Status::Pending && ask.project.is_none() && self.co.nyd.folder_level.is_some_and(|(at, level)| at == item.n && level != FolderLevel::Folder);
        let note = match (group, ask.agent == "Codex", wide) {
            (true, _, false) => t!("appr.note_group_one"),
            (true, _, true) => t!("appr.note_group_each"),
            (false, true, false) => t!("appr.note_claude_one"),
            (false, true, true) => t!("appr.note_claude_each"),
            (false, false, false) => t!("appr.note_codex_one"),
            (false, false, true) => t!("appr.note_codex_each"),
        };
        let _ = company;
        div()
            .id("approval-rail")
            .w(px(320.0))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .px(px(20.0))
            .py(px(22.0))
            .flex()
            .flex_col()
            .gap(px(22.0))
            .children(worker_block.map(|block| block.into_any_element()))
            .children(bots.map(|bots| probed_wide("approval-waiters", bots)))
            .child(rule(theme))
            .child(probed_wide("approval-details", kv(rows)))
            // The agents' trust note is about folder trust only.
            .when(crate::shell::pages::access_blockers::blocker_ask(item).is_none() && command_ask(item).is_none(), |this| {
                this.child(rule(theme)).child(div().text_size(px(12.5)).line_height(px(19.0)).text_color(theme.muted_foreground).child(note))
            })
            .into_any_element()
    }

    /// The Project row: its name, else "None linked", with Link… to pick one (or unlink).
    fn approval_project(&self, company: &CompanyView, item: &Approval, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let current = item.project.as_deref().map(|id| company.projects.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_else(|| id.to_string()));
        let n = item.n;
        let trigger = probed("approval-link-project", link_text("approval-link-project", if current.is_some() { t!("appr.change") } else { t!("appr.link") }));
        let mut menu = DropdownMenu::new("approval-project-menu", self.co.nyd.project_open)
            .side(Side::Bottom)
            .width(px(220.0))
            .trigger(trigger)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.co.nyd.project_open = *open;
                cx.notify();
            }));
        for project in company.projects.iter().filter(|project| !project.hidden) {
            let id = project.id.clone();
            menu = menu.item(MenuItem::new(project.name.clone()).checked(item.project.as_deref() == Some(id.as_str())).on_select(cx.listener(
                move |this, _, _, cx| this.link_approval_project(n, Some(id.clone()), cx),
            )));
        }
        if current.is_some() {
            menu = menu.item(MenuItem::new(t!("appr.unlink")).on_select(cx.listener(move |this, _, _, cx| this.link_approval_project(n, None, cx))));
        }
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(div().when(current.is_none(), |this| this.text_color(theme.muted_foreground)).child(current.unwrap_or_else(|| t!("appr.none_linked").into_owned())))
            .child(div().text_color(theme.muted_foreground).child("·"))
            .child(menu)
            .into_any_element()
    }

    fn link_approval_project(&mut self, n: u32, project: Option<String>, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        let result = loomfox_core::approval::get(&company, &n.to_string()).and_then(|item| loomfox_core::approval::set_project(&item, project.as_deref()));
        self.co.error = result.err();
        self.co.nyd.project_open = false;
        self.reload(cx);
        cx.notify();
    }
}

/// A thin bar of `share` (0 to 1) of the bot's budget spent.
pub(in crate::shell) fn meter(share: f32, theme: &Theme) -> AnyElement {
    let fill: Hsla = brand::apricot();
    div()
        .h(px(4.0))
        .w_full()
        .rounded(px(2.0))
        .bg(theme.muted)
        .overflow_hidden()
        .child(div().h_full().rounded(px(2.0)).bg(fill).w(gpui::relative(share.max(0.01))))
        .into_any_element()
}

/// A chat's name, as Back says it: the bot's for a DM, "#launch" for a channel.
fn chat_name(company: &CompanyView, page: &Page) -> String {
    match page {
        Page::Direct(id) => company.fox_name(id),
        Page::Channel(name) => format!("#{name}"),
        _ => String::new(),
    }
}

/// What Always allow for `programs` lets bots run, and what still asks, under its button.
fn always_footnote(programs: &[String]) -> String {
    match programs {
        [one] if one == "gh" => t!("appr.cmd_footnote_always_gh").into_owned(),
        [one] if one == "loomfox" => t!("appr.cmd_footnote_always_loomfox").into_owned(),
        _ => t!("appr.cmd_footnote_always", programs = program_names(programs)).into_owned(),
    }
}

/// "gh", "gh and loomfox", "gh, jq and loomfox": the programs an Always allow button names.
pub(in crate::shell) fn program_names(programs: &[String]) -> String {
    match programs {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => t!("needs.programs_and", rest = rest.join(", "), last = last).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Presses from any entry point (here the one the bell, browser cards, task and bot pages
    /// use), on the real Shell.
    mod presses {
        use super::*;
        use gpui::TestAppContext;

        /// A Loomfox folder with one company and two plain decisions waiting on you.
        fn root() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("loomfox");
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(company.join("approvals")).unwrap();
            std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
            std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
            for n in [1, 2] {
                std::fs::write(
                    company.join(format!("approvals/{n}-x.md")),
                    format!("+++\nkind = \"decision\"\ntitle = \"Pick a name {n}\"\nrequested_by = \"GOD\"\nstatus = \"pending\"\ncreated = \"2026-12-13T05:3{n}:00Z\"\n+++\n"),
                )
                .unwrap();
            }
            (dir, root, company)
        }

        fn status(company: &Path, n: u32) -> Status {
            loomfox_core::approval::get(company, &n.to_string()).unwrap().status
        }

        #[gpui::test]
        fn a_second_press_right_after_a_decision_is_dropped_wherever_it_comes_from(cx: &mut TestAppContext) {
            let (_dir, root, company) = root();
            crate::shell::pages::approval_detail::test_clock::freeze();
            cx.update(crate::tokens::theme::init);
            let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            let pressed = shell.update_in(cx, |shell, _, cx| {
                let first = shell.press_decide_in(company.clone(), 1, Status::Approved, None, cx);
                // The next request took its place: a press now was meant for the first.
                let second = shell.press_decide_in(company.clone(), 2, Status::Approved, None, cx);
                (first, second)
            });
            assert_eq!(pressed, (true, false));
            assert_eq!(status(&company, 1), Status::Approved);
            assert_eq!(status(&company, 2), Status::Pending, "the second press decided nothing");
            // Once the guard has run out, a press is deliberate.
            crate::shell::pages::approval_detail::test_clock::advance(DECIDE_GUARD_MS);
            assert!(shell.update_in(cx, |shell, _, cx| shell.press_decide_in(company.clone(), 2, Status::Declined, None, cx)));
            assert_eq!(status(&company, 2), Status::Declined);
        }
    }

    #[test]
    fn a_decision_in_flight_takes_no_second_and_presses_wait_out_the_guard() {
        let (co, other) = (Path::new("/c/oc"), Path::new("/c/shop"));
        let mut guard = DecideGuard::default();
        // Nothing decided yet: a press may decide.
        assert!(guard.ready(0));
        assert!(guard.begin(co, 3, 1_000));
        // The same approval again while it is in flight: dropped, and it shows as busy.
        assert!(!guard.begin(co, 3, 1_010));
        assert!(guard.busy(co, 3));
        // The same number in another company is another approval.
        assert!(!guard.busy(other, 3));
        // Presses wait out the guard from the start of the decision...
        assert!(!guard.ready(1_000 + DECIDE_GUARD_MS - 1));
        // ...and again from when it lands (a folder Allow lands later, off the UI thread).
        guard.finish(co, 3, 2_000);
        assert!(!guard.busy(co, 3));
        assert!(!guard.ready(2_000 + DECIDE_GUARD_MS - 1));
        assert!(guard.ready(2_000 + DECIDE_GUARD_MS));
        // Done, it may be decided again (Allow after Not now).
        assert!(guard.begin(co, 3, 3_000));
        // Approve all steps: one decision after another, none refused by the press guard.
        guard.finish(co, 3, 3_000);
        for step in 4..8 {
            assert!(guard.begin(co, step, 3_001));
            guard.finish(co, step, 3_001);
        }
        // A finish for what was not in flight leaves the guard alone.
        guard.finish(co, 99, 9_000);
        assert!(guard.ready(3_001 + DECIDE_GUARD_MS));
    }

    /// A file chip names the file relative to the company, says when it is gone, and opens
    /// text and pictures in the viewer (anything else is shown in Finder).
    #[test]
    fn file_chips_resolve_paths_against_the_company() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("kitsune");
        std::fs::create_dir_all(company.join("scripts")).unwrap();
        std::fs::write(company.join("scripts/ep15.md"), "# Episode 15\n").unwrap();
        std::fs::write(company.join("cover.bin"), [0u8, 159, 146, 150]).unwrap();

        let chip = file_chip(&company, "scripts/ep15.md");
        assert_eq!(chip, FileChip { path: company.join("scripts/ep15.md"), name: "ep15.md".into(), exists: true });
        assert!(opens_in_viewer(&chip.path));

        let gone = file_chip(&company, "notes/old.txt");
        assert_eq!((gone.name.as_str(), gone.exists), ("old.txt", false));
        assert!(!opens_in_viewer(&gone.path));

        assert!(!opens_in_viewer(&file_chip(&company, "cover.bin").path), "a binary file goes to Finder");
        assert!(!opens_in_viewer(&file_chip(&company, "scripts").path), "so does a folder");
    }

    fn item(n: u32, status: Status) -> Approval {
        Approval {
            n,
            stem: format!("{n}-step"),
            kind: Kind::Decision,
            title: format!("Start: Step {n}"),
            summary: String::new(),
            on_approval: String::new(),
            risks: String::new(),
            requested_by: "reed".into(),
            channel: Some("contribution".into()),
            project: None,
            task: None,
            files: Vec::new(),
            decide_by: None,
            status,
            snoozed_until: None,
            asked: None,
            decision_note: None,
            decided_at: None,
            created: "2026-12-13T05:36:00Z".into(),
            hire: None,
            mail: None,
            workflow: None,
            browser: None,
            connector: None,
            access: None,
            simulator: None,
            plan: Some("k".into()),
            step: Some(n),
            assignee: None,
            told: None,
            not_started: None,
            questions: Vec::new(),
            outcome: None,
            tries: Vec::new(),
            body: String::new(),
            file: std::path::PathBuf::new(),
            verified: true,
        }
    }

    /// "asked 23:36" the same day or within a day, "Dec 10 23:36" before; never the raw
    /// 2026-12-12T23:36 stamp.
    #[test]
    fn times_read_as_a_clock() {
        assert_eq!(clock_words("2026-12-12", "23:36", "2026-12-12", 600), "23:36");
        assert_eq!(clock_words("2026-12-12", "23:36", "2026-12-13", 3_600), "23:36");
        assert_eq!(clock_words("2026-12-10", "23:36", "2026-12-13", 3 * 86_400), "Dec 10 23:36");
    }

    #[test]
    fn j_and_k_step_through_what_waits_oldest_first() {
        let approvals = vec![item(6, Status::Pending), item(4, Status::Approved), item(2, Status::Pending), item(5, Status::Pending)];
        let order = step_order(&approvals, 5, 0);
        assert_eq!(order, [2, 5, 6], "decided ones are skipped");
        assert_eq!(neighbour(&order, &5, true), Some(6));
        assert_eq!(neighbour(&order, &5, false), Some(2));
        assert_eq!(neighbour(&order, &6, true), None);
        assert_eq!(neighbour(&order, &2, false), None);
        // The one shown keeps its place once decided, so J goes on from it.
        assert_eq!(step_order(&approvals, 4, 0), [2, 4, 5, 6]);
        assert_eq!(neighbour(&step_order(&approvals, 4, 0), &4, true), Some(5));
    }

    #[test]
    fn a_start_step_reads_as_a_task_started_without_its_prefix() {
        let step = item(5, Status::Pending);
        assert_eq!(heading(&step), "Step 5");
        assert_eq!(asks_phrase(&step), "wants a task started");
        let plain = Approval { title: "Pick a launch date".into(), plan: None, ..item(1, Status::Pending) };
        assert_eq!((heading(&plain), asks_phrase(&plain).as_str()), ("Pick a launch date", "wants a decision"));
        let publish = Approval { kind: Kind::Publish, title: "Start: the show".into(), plan: None, ..item(2, Status::Pending) };
        assert_eq!(heading(&publish), "Start: the show", "only a decision drops it");
        assert_eq!(asks_phrase(&publish), "wants to publish");
    }

    #[test]
    fn the_outcome_says_only_what_followed() {
        let name = |id: &str| format!("{}{}", id[..1].to_uppercase(), &id[1..]);
        let approved = Approval { assignee: Some("theo".into()), ..item(5, Status::Approved) };
        assert_eq!(follow_up_line(&approved, None, &name), None, "nothing followed yet");
        let made = Approval { task: Some("CON-5".into()), ..approved.clone() };
        assert_eq!(follow_up_line(&made, Some("CON-5"), &name).unwrap(), "Reed made CON-5 and gave it to Theo. Theo started on it.");
        let paused = Approval { not_started: Some("Theo is paused".into()), ..made };
        assert_eq!(follow_up_line(&paused, Some("CON-5"), &name).unwrap(), "Reed made CON-5 and gave it to Theo. Nothing started: Theo is paused.");
        let nobody = Approval { told: Some("reed".into()), ..item(6, Status::Approved) };
        assert_eq!(follow_up_line(&nobody, None, &name).unwrap(), "Nobody could be given it, so Reed was told to make it a task.");
        let changes = Approval { told: Some("reed".into()), decision_note: Some("Split it.".into()), ..item(7, Status::ChangesRequested) };
        assert_eq!(follow_up_line(&changes, None, &name).unwrap(), "Reed was told, with your note. Nothing starts until a new step is filed.");
        let declined = Approval { told: Some("reed".into()), ..item(8, Status::Declined) };
        assert_eq!(follow_up_line(&declined, None, &name).unwrap(), "Reed was told.");
    }
    /// An answer that stopped short says how far it got, never a whole path, and nothing about
    /// what didn't happen.
    #[test]
    fn an_answer_cut_short_says_how_far_it_got_in_plain_words() {
        use loomfox_core::approval::outcome::State;
        use loomfox_core::approval::Outcome;
        assert_eq!(plain_reason("/var/tmp/x/co/trash: File exists (os error 17)"), "trash: File exists (os error 17)");
        assert_eq!(plain_reason("Theo is paused."), "Theo is paused.");
        let failed = Outcome { state: State::Failed, reason: "/Users/me/co/mail/worker-c: Not a directory".into(), to: vec!["a".into(), "b".into(), "c".into()], sent: vec!["a".into(), "b".into()], ..Outcome::default() };
        let item = Approval { outcome: Some(failed.clone()), ..item(9, Status::Approved) };
        let name = |handle: &str| handle.to_uppercase();
        assert_eq!(carried_line(&item, &name).unwrap(), "C didn’t get it: Loomfox couldn’t open C’s mailbox.");
        assert_eq!(carried_detail(&item).unwrap(), "worker-c: Not a directory");
        assert_eq!(outcome_glyph(&item), (Glyph::Failed, "Didn’t go through".to_string()));
        let two = Outcome { sent: vec!["a".into()], ..failed.clone() };
        let item = Approval { outcome: Some(two), ..item };
        assert_eq!(carried_line(&item, &name).unwrap(), "B and C didn’t get it: Loomfox couldn’t open B’s mailbox.");
        // Begun by a Loomfox that is gone.
        let gone = Outcome { state: State::Doing, pid: 0x7fff_fff0, born: Some("long ago".into()), ..failed };
        let item = Approval { outcome: Some(gone), ..item };
        assert!(carried_line(&item, &name).unwrap().starts_with("Loomfox stopped partway"));
        assert_eq!(outcome_glyph(&item).1, "Not sure it went through");
        assert_eq!(carried_line(&Approval { outcome: None, ..item.clone() }, &name), None);
        assert_eq!(outcome_glyph(&Approval { outcome: None, ..item }).1, "Approved");
    }
}

