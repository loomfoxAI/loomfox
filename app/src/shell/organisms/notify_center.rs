//! The top bar's notifications, from the Shell's side: what the items are (read from real
//! signals only), what changed since the last look, and what each button does. The model and
//! its rules are in [`crate::notify`]; the bell, its popover and the toasts are drawn in
//! `notify_view.rs`.
//!
//! Where items come from:
//! - what waits on you, as Needs you lists it ([`Shell::all_needs`]): approvals, questions,
//!   messages, memory to settle, budgets at a hard stop, failed Setup tabs. These are state:
//!   once one is resolved anywhere (here, Needs you, a banner, the CLI) it is gone, and so are
//!   its toast and its banner;
//! - each company's activity log (`activity.jsonl`): failed, interrupted and stopped runs,
//!   reviews, finished tasks, budget warnings and hires. Nothing you did yourself (`by` is you)
//!   notifies you back;
//! - a new build of Loomfox, ready to restart into.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{App, Context, FocusHandle, Window};
use loomfox_core::approval::{Kind, Status};
use loomfox_core::fox::GOD;
use loomfox_core::task_state::TaskState;

use crate::data::{CompanyView, RunView};
use crate::notify::{self, Item, Level, Moment, Post, Store, Tab, Toasts};
use crate::shell::templates::companies::{
    Need, NeedAction, Page, budget_raise, dollars, limit_usd, mail_about, mail_sender, run_need_actions, run_need_title,
};
use crate::shell::{CODE_MODE, COMPANIES_MODE, Shell};

/// How often a timed toast's line moves.
const TICK: Duration = Duration::from_millis(100);

pub(in crate::shell) struct NotifyUi {
    /// The bell's popover is open.
    pub open: bool,
    pub tab: Tab,
    /// One company's notifications, or all (None).
    pub company: Option<PathBuf>,
    /// The All companies menu is open.
    pub company_menu: bool,
    /// The row picked with the arrow keys.
    pub highlight: Option<usize>,
    pub focus: FocusHandle,
    pub store: Store,
    /// The keys at the last look. None before the first, which posts nothing: what already
    /// waited when Loomfox opened is in the bell, not thrown at you again.
    pub known: Option<BTreeSet<String>>,
    pub toasts: Toasts,
    /// New requests that read the same as a toast on screen ([`notify::looks_same`]): each
    /// toasts once the one before it goes, so none waits unseen.
    pub folded: BTreeSet<String>,
    /// Banners posted, by tag: taken back when what they are about is resolved or read.
    pub banners: BTreeSet<String>,
    /// Rows drawn while the popover was open: read once it closes.
    pub shown: BTreeSet<String>,
    pub ticking: bool,
    /// The task page's Notify me menu is open, its focus, and the entry picked with the arrow
    /// keys (Default, the three modes, then Tell me when it's done).
    pub task_menu: bool,
    pub task_focus: FocusHandle,
    pub task_highlight: Option<usize>,
    /// Rows and toasts on their way out: done here (with what was done), or resolved elsewhere.
    pub leaving: Vec<Leaving>,
    /// What went wrong when a button acted in place, by key: shown on its row, which stays.
    pub failed: BTreeMap<String, String>,
    /// The popover's opening and closing.
    pub presence: crate::ui::popover::Presence,
    /// Counts openings, so each opening's list is new to its motion (a list seen first is still).
    pub opens: u32,
    /// Counts the times the toasts were hidden by the popover, likewise.
    pub toast_era: u32,
    /// When the tab or the company filter last changed: the list crossfades.
    pub swapped: Option<Instant>,
    /// The rows the open popover drew last, and the toasts in their order: what goes from
    /// them unasked (resolved elsewhere) leaves with the same exit.
    pub drawn: Vec<Item<Act>>,
    pub drawn_toasts: Vec<Item<Act>>,
    /// Mark all read: when, and the dots it took, which fade.
    pub read_all: Option<(Instant, BTreeSet<String>)>,
}

/// How long what a button did ("Approved") holds in its row before the row goes.
pub(in crate::shell) const OUTCOME_HOLD: Duration = Duration::from_millis(750);

/// A row (or toast) on its way out, drawn from what it was.
#[derive(Clone)]
pub(in crate::shell) struct Leaving {
    pub item: Item<Act>,
    /// What was done, held in place first; None when it went elsewhere and only leaves.
    pub outcome: Option<gpui::SharedString>,
    pub at: Instant,
    /// Its place in the toast stack, when it was a toast.
    pub toast: Option<usize>,
}

/// Where a leaving row is in its way out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::shell) enum Phase {
    /// Showing what was done, still in place.
    Holding,
    /// Fading out, this far (0 → 1).
    Exiting(f32),
    /// Gone: its list closes its space.
    Gone,
}

/// The hold and the fade out of a leaving row, at [`changes::paced`] pace.
pub(in crate::shell) fn leave_lengths(outcome: bool, reduced: bool) -> (Duration, Duration) {
    use crate::shell::atoms::changes::paced;
    let hold = if outcome { paced(OUTCOME_HOLD) } else { Duration::ZERO };
    let exit = paced(if reduced { crate::ui::motion::REDUCED } else { crate::ui::motion::EXIT });
    (hold, exit)
}

/// Where a leaving row is `elapsed` after it began to leave. The hold carries what was done, so
/// it stays under Reduce Motion; only the fade gets shorter.
pub(in crate::shell) fn leave_phase(outcome: bool, elapsed: Duration, reduced: bool) -> Phase {
    let (hold, exit) = leave_lengths(outcome, reduced);
    if elapsed < hold {
        Phase::Holding
    } else if elapsed < hold + exit {
        Phase::Exiting((elapsed - hold).as_secs_f32() / exit.as_secs_f32())
    } else {
        Phase::Gone
    }
}

/// How a button that acted in place on `item` went. Done (no `error`): its row starts leaving,
/// showing `outcome` first. Failed: nothing leaves, and the row says why. Whether it leaves.
pub(in crate::shell) fn settle(
    failed: &mut BTreeMap<String, String>,
    leaving: &mut Vec<Leaving>,
    item: Item<Act>,
    outcome: Option<gpui::SharedString>,
    toast: Option<usize>,
    error: Option<String>,
    now: Instant,
) -> bool {
    if let Some(error) = error {
        failed.insert(item.key.clone(), error);
        return false;
    }
    failed.remove(&item.key);
    leaving.retain(|other| other.item.key != item.key);
    leaving.push(Leaving { item, outcome, at: now, toast });
    true
}

/// What a button that acts in place says it did, as its row shows before it goes.
fn outcome_word(act: &Act) -> Option<gpui::SharedString> {
    match act {
        Act::Need(_, NeedAction::Approve(_)) => Some(t!("notify.approved").into()),
        Act::Need(_, NeedAction::Allow(_) | NeedAction::AlwaysAllow(_)) => Some(t!("notify.allowed").into()),
        Act::Need(_, NeedAction::Raise(..)) => Some(t!("notify.budget_raised").into()),
        Act::Need(_, NeedAction::Read(_)) => Some(t!("notify.marked_read").into()),
        _ => None,
    }
}

impl NotifyUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            open: false,
            tab: Tab::All,
            company: None,
            company_menu: false,
            highlight: None,
            focus: cx.focus_handle(),
            store: Store::load(),
            known: None,
            toasts: Toasts::default(),
            folded: BTreeSet::new(),
            banners: BTreeSet::new(),
            shown: BTreeSet::new(),
            ticking: false,
            task_menu: false,
            task_focus: cx.focus_handle(),
            task_highlight: None,
            leaving: Vec::new(),
            failed: BTreeMap::new(),
            presence: crate::ui::popover::Presence::default(),
            opens: 0,
            toast_era: 0,
            swapped: None,
            drawn: Vec::new(),
            drawn_toasts: Vec::new(),
            read_all: None,
        }
    }
}

/// What a notification's button (or its row) does.
#[derive(Clone)]
pub(in crate::shell) enum Act {
    /// What Needs you's button does, for the company at this folder.
    Need(PathBuf, NeedAction),
    /// What clicking a Needs you row does: its page, or its session.
    OpenNeed(PathBuf, Page, NeedAction),
    /// A task's page: (company, project id, task key).
    OpenTask(PathBuf, String, String),
    OpenSpend(PathBuf),
    /// A run's log: its session in Code, the run on its bot's Runs tab in Companies.
    OpenLog(PathBuf, RunView),
    /// Restart into the new build, or not now (its build id).
    Restart,
    Later(String),
    ReleaseNotes,
}

/// The banner tag for a notification key.
fn tag(key: &str) -> String {
    format!("loomfox:{key}")
}

/// The first letter in lower case, for "wants to publish …".
fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The first day of the month after `month` (`yyyy-mm`), as "Jan 1": when a monthly budget
/// starts again.
pub(in crate::shell) fn resets(month: &str) -> Option<String> {
    let (_, m) = month.split_once('-')?;
    let m: usize = m.parse().ok()?;
    (1..=12).contains(&m).then(|| {
        let key = format!("time.month_{}", m % 12 + 1);
        t!("notify.resets", month = t!(&key)).into_owned()
    })
}

/// A task of `company` by its short id: (project id, key, title).
fn task_by_id<'a>(company: &'a CompanyView, id: &str) -> Option<(&'a str, &'a str, &'a str)> {
    company.task_ids.iter().find_map(|((project, key), (short, title))| {
        (short.as_deref() == Some(id)).then_some((project.as_str(), key.as_str(), title.as_str()))
    })
}

fn project_name(company: &CompanyView, id: &str) -> Option<String> {
    company.projects.iter().find(|project| project.id == id).map(|project| project.name.clone())
}

/// Who did something, by the log's `by`: a bot's name, else the words as written.
fn name_of(company: &CompanyView, id: &str) -> String {
    company.fox_name(id)
}

/// A run's state is one Failed lists (from the activity log), not one that asks you.
fn failure(state: &TaskState) -> bool {
    matches!(state, TaskState::Failed { .. } | TaskState::Interrupted { .. } | TaskState::StoppedNoReport { .. })
}

impl Shell {
    /// Every notification there is now, every company's and the app's.
    pub(in crate::shell) fn notice_items(&self, cx: &App) -> Vec<Item<Act>> {
        let now = loomfox_core::time::now_secs();
        let mut items = Vec::new();
        for company in &self.companies {
            self.need_items(company, now, cx, &mut items);
            event_items(company, now as i64, &mut items);
        }
        // The Cloud computer belongs to the account, not a company: one item, in every company's bell.
        if let Some(alert) = self.cloud_alert() {
            let (who, text, line) = self.cloud_need_words(alert);
            let action = match alert {
                loomfox_core::cloud_computer::Alert::Cap => t!("cloud.raise_cap"),
                loomfox_core::cloud_computer::Alert::Payment => t!("cloud.update_card"),
            };
            items.push(Item {
                key: format!("app#{}", alert.key()),
                level: Level::NeedsYou,
                company: PathBuf::new(),
                company_name: String::new(),
                who,
                portrait: None,
                app: true,
                text,
                place: vec![line],
                task_id: None,
                task: None,
                quote: None,
                mention: false,
                access: false,
                group: None,
                group_title: None,
                step: String::new(),
                at: now as i64,
                actions: vec![(action.into_owned(), Act::Need(PathBuf::new(), NeedAction::Cloud(alert)))],
                open: Some(Act::OpenNeed(PathBuf::new(), Page::Home, NeedAction::Cloud(alert))),
            });
        }
        if let Some(ready) = &self.updates.ready {
            items.push(Item {
                key: format!("app#update:{}", ready.id),
                level: Level::Info,
                company: PathBuf::new(),
                company_name: String::new(),
                who: format!("Loomfox {}", ready.version),
                portrait: None,
                app: true,
                text: t!("notify.update_ready").into(),
                place: vec![t!("notify.update_ready_line").into()],
                task_id: None,
                task: None,
                quote: None,
                mention: false,
                access: false,
                group: None,
                group_title: None,
                step: String::new(),
                at: now as i64,
                actions: vec![(t!("notify.restart_now").into(), Act::Restart), (t!("notify.later").into(), Act::Later(ready.id.clone()))],
                open: Some(Act::ReleaseNotes),
            });
        }
        items
    }

    /// What waits on you in `company`, as notifications.
    fn need_items(&self, company: &CompanyView, now: u64, cx: &App, items: &mut Vec<Item<Act>>) {
        let co = company.path.clone();
        for need in self.all_needs(company, now, cx) {
            let parts = self.need_parts(company, &need, now);
            let key = format!("{}#{}", co.display(), need.key());
            let base = Item {
                key,
                level: Level::NeedsYou,
                company: co.clone(),
                company_name: company.name.clone(),
                who: parts.who.clone(),
                portrait: parts.portrait.clone(),
                app: false,
                text: String::new(),
                place: Vec::new(),
                task_id: None,
                task: None,
                quote: None,
                mention: false,
                access: false,
                group: None,
                group_title: None,
                step: String::new(),
                at: now as i64,
                actions: Vec::new(),
                open: Some(Act::OpenNeed(co.clone(), parts.open.clone(), parts.act.clone())),
            };
            let item = match &need {
                // One for the whole account, after the companies (`notice_items`).
                Need::Cloud(_) => continue,
                Need::Approval(approval) => {
                    let mut text = match approval.kind {
                        Kind::Publish | Kind::Hire | Kind::Connector | Kind::Browser | Kind::Simulator => t!("notify.wants_to", what = lower_first(&approval.title)).into_owned(),
                        // "Mira needs your OK to work in #contribution", with what it waits on.
                        Kind::Access => match &approval.access {
                            // "Nadia wants to run git push origin task/2".
                            // The name is beside it already: "Mira · wants to run date -u".
                            Some(ask) if ask.kind == loomfox_core::approval::AccessKind::Command && !ask.target.is_empty() => {
                                t!("notify.wants_run", target = loomfox_core::approval::command::first_line(&ask.target)).into_owned()
                            },
                            Some(ask) if ask.kind == loomfox_core::approval::AccessKind::Command => {
                                approval.title.strip_prefix(parts.who.as_str()).map(|rest| rest.trim_start().to_string()).unwrap_or_else(|| approval.title.clone())
                            },
                            Some(ask) if ask.also.is_empty() => t!("notify.needs_ok_one", place = ask.place).into_owned(),
                            Some(ask) => t!("notify.needs_ok_many", place = ask.place).into_owned(),
                            None => approval.title.clone(),
                        },
                        // A bot's message held for your OK: who to, about what, in words.
                        Kind::Decision if approval.mail.is_some() => {
                            let mail = approval.mail.as_ref().expect("checked");
                            let open = loomfox_core::Company::open(&company.path);
                            let to = open.as_ref().map_or_else(|| mail.to.clone(), |open| loomfox_core::orchestrate::to_words(open, &mail.to));
                            let subject = open.as_ref().map_or_else(|| mail.subject.clone(), |open| loomfox_core::orchestrate::plain_subject(open, &mail.subject));
                            if subject.trim().is_empty() { t!("notify.asks_to_message", to = to).into_owned() } else { t!("notify.asks_to_message_about", to = to, subject = subject).into_owned() }
                        },
                        Kind::Budget | Kind::Decision => t!("notify.needs_decision", title = approval.title).into_owned(),
                    };
                    // Answered what you asked: the same item, with the answer; a held message,
                    // what it says.
                    let answer = approval.questions.iter().rev().find_map(|asked| asked.answer.as_deref()).map(quoted);
                    let said = approval.mail.as_ref().filter(|_| approval.kind == Kind::Decision && answer.is_none()).map(|mail| quoted(&mail.body));
                    if answer.is_some() {
                        text = t!("notify.answered_on", title = approval.title).into_owned();
                    }
                    let task = match (&approval.project, &approval.task) {
                        (Some(project), Some(key)) => Some((project.clone(), key.clone())),
                        _ => None,
                    };
                    let task_id = task.as_ref().and_then(|task| company.task_ids.get(task)).and_then(|(id, _)| id.clone());
                    let mut place: Vec<String> = approval.project.as_deref().and_then(|id| project_name(company, id)).into_iter().collect();
                    if let Some(channel) = &approval.channel {
                        place.push(format!("# {channel}"));
                    }
                    let at = loomfox_core::time::parse_rfc3339(&approval.created).unwrap_or(now) as i64;
                    let mut actions = vec![(parts.action.to_string(), Act::Need(co.clone(), parts.act.clone()))];
                    actions.push(match &task {
                        Some((project, key)) => (t!("notify.open_task").into(), Act::OpenTask(co.clone(), project.clone(), key.clone())),
                        None => (t!("notify.open").into(), Act::OpenNeed(co.clone(), parts.open.clone(), parts.act.clone())),
                    });
                    // Always allow in Open's place: the toast itself opens it.
                    if let Some(label) = crate::shell::templates::companies::always_label(approval) {
                        actions.truncate(1);
                        actions.push((label, Act::Need(co.clone(), NeedAction::AlwaysAllow(approval.n))));
                    }
                    let at = approval.questions.iter().rev().find_map(|asked| asked.answered_at.as_deref()).and_then(loomfox_core::time::parse_rfc3339).map_or(at, |at| at as i64);
                    // An access request: under it, what waits on your answer.
                    if let Some(ask) = approval.access.as_ref().filter(|_| approval.kind == Kind::Access) {
                        place = vec![match (ask.also.is_empty(), ask.post.is_some()) {
                            _ if ask.kind == loomfox_core::approval::AccessKind::Command => t!("notify.cmd_paused", agent = ask.agent, place = ask.place, why = ask.why).into_owned(),
                            (true, true) => t!("notify.asks_once_message", agent = ask.agent).into_owned(),
                            (true, false) => t!("notify.asks_once_run", agent = ask.agent).into_owned(),
                            (false, _) => t!("notify.one_answer_all").into_owned(),
                        }];
                    }
                    // What its Always allow is for: the server a connector reaches, the file a change is to.
                    if let Some(reaches) = crate::shell::templates::companies::always_reaches(approval, false) {
                        place.push(reaches);
                    }
                    Item { text, quote: answer.or(said), place, task_id, task, at, actions, access: approval.kind == Kind::Access, ..base }
                },
                Need::Question(run) => {
                    if failure(&run.state) {
                        // The activity log says it, with Open log; see `event_items`.
                        continue;
                    }
                    let (text, quote) = match &run.state {
                        TaskState::NeedsYou { question, .. } if !question.is_empty() => (t!("notify.asked_question").into_owned(), Some(quoted(question))),
                        TaskState::NeedsYou { .. } | TaskState::WaitingOnYou { .. } => (t!("notify.waiting_answer").into_owned(), None),
                        _ => {
                            let title = run_need_title(run, &parts.who, now);
                            // English "Mira asks: …" loses "Mira "; Korean "Mira님이 …" keeps "님이 …", joined to the name.
                            (title.strip_prefix(parts.who.as_str()).map(|rest| rest.trim_start().to_string()).unwrap_or(title), None)
                        },
                    };
                    let task = run.task_key.clone().map(|key| (run.project.clone(), key));
                    let task_id = task.as_ref().and_then(|task| company.task_ids.get(task)).and_then(|(id, _)| id.clone());
                    let place = project_name(company, &run.project).into_iter().collect();
                    // Answer takes you to the session: the agent's own prompt is answered there,
                    // never from a notification.
                    let answer = run_need_actions(run, now).into_iter().next();
                    let mut actions: Vec<(String, Act)> =
                        answer.map(|(label, act)| (label.to_string(), Act::Need(co.clone(), act))).into_iter().collect();
                    if let Some((project, key)) = &task {
                        actions.push((t!("notify.open_task").into(), Act::OpenTask(co.clone(), project.clone(), key.clone())));
                    }
                    let open = Some(Act::Need(co.clone(), NeedAction::Answer((*run).clone())));
                    Item { text, quote, place, task_id, task, at: run.last as i64, actions, open, ..base }
                },
                Need::Mail(mail) => {
                    use loomfox_core::mail::Kind as MailKind;
                    let about = mail_about(mail);
                    let (level, text) = match mail.kind {
                        // A note from Loomfox itself: what happened, as the line.
                        _ if mail.from == GOD => (Level::NeedsYou, about.clone()),
                        MailKind::Question => (Level::NeedsYou, t!("notify.asked_question").into_owned()),
                        MailKind::Reply => (Level::NeedsYou, t!("notify.replied").into_owned()),
                        MailKind::Message => (Level::NeedsYou, t!("notify.sent_message").into_owned()),
                        MailKind::Done => (Level::Done, t!("notify.finished_about", about = about).into_owned()),
                    };
                    let words = if mail.body.trim().is_empty() { about } else { quoted(&mail.body) };
                    let quote = (level == Level::NeedsYou).then_some(words);
                    let at = loomfox_core::time::parse_rfc3339(&mail.at).unwrap_or(now) as i64;
                    let found = mail.task.as_deref().and_then(|id| task_by_id(company, id));
                    let task = found.map(|(project, key, _)| (project.to_string(), key.to_string()));
                    let place = found.and_then(|(project, _, _)| project_name(company, project)).into_iter().collect();
                    let task_id = found.and(mail.task.clone());
                    let actions = vec![(parts.action.to_string(), Act::Need(co.clone(), parts.act.clone()))];
                    Item { level, who: mail_sender(mail), text, quote, mention: level == Level::NeedsYou, place, task_id, task, at, actions, ..base }
                },
                Need::Memory(_) => Item {
                    text: t!("notify.settle_memory").into(),
                    actions: vec![(parts.action.to_string(), Act::Need(co.clone(), parts.act.clone()))],
                    ..base
                },
                Need::Budget(fox) => {
                    let limit = limit_usd(fox).unwrap_or_default();
                    let spent = company.home.spend_by_fox.get(&fox.id).copied().unwrap_or(limit);
                    let ask = fox.budget.is_some_and(|budget| budget.on_limit == loomfox_core::usage::OnLimit::Ask);
                    let text = if ask {
                        t!("notify.asks_spend", spent = dollars(spent), limit = dollars(limit)).into_owned()
                    } else {
                        t!("notify.paused_budget", spent = dollars(spent), limit = dollars(limit)).into_owned()
                    };
                    let mut place = vec![t!("notify.spend").into_owned()];
                    place.extend(resets(&company.home.month));
                    let first = if ask {
                        (parts.action.to_string(), Act::Need(co.clone(), parts.act.clone()))
                    } else {
                        (t!("notify.raise_budget").into_owned(), Act::Need(co.clone(), NeedAction::Raise(fox.id.clone(), budget_raise(fox.budget))))
                    };
                    let actions = vec![first, (t!("notify.open_spend").into(), Act::OpenSpend(co.clone()))];
                    // A pause that started this month: when it was written, else now.
                    let at = company
                        .home
                        .feed
                        .iter()
                        .find(|event| event.verb == loomfox_core::activity::verb::BUDGET_PAUSED && event.fox.as_deref() == Some(fox.id.as_str()))
                        .and_then(|event| loomfox_core::time::parse_rfc3339(&event.ts))
                        .unwrap_or(now) as i64;
                    Item { level: Level::Paused, text, place, at, actions, ..base }
                },
                // Answered on Needs you only, never from a toast or a banner: those open it.
                Need::Terminal(event) => {
                    let at = loomfox_core::time::parse_rfc3339(&event.ts).unwrap_or(now) as i64;
                    let open = Act::OpenNeed(co.clone(), parts.open.clone(), parts.act.clone());
                    Item { text: parts.title.clone(), place: vec![parts.line.clone()], at, actions: vec![(t!("notify.open").into(), open)], ..base }
                },
                Need::Setup(failed) => Item {
                    level: Level::Failed,
                    who: String::new(),
                    text: t!("notify.setup_failed", task = failed.task).into_owned(),
                    place: vec![parts.line.clone()],
                    actions: vec![(parts.action.to_string(), Act::Need(co.clone(), parts.act.clone()))],
                    open: Some(Act::Need(co.clone(), parts.act.clone())),
                    ..base
                },
            };
            items.push(item);
        }
    }

    /// The badge's number: what waits on you, in every company.
    pub(in crate::shell) fn notice_badge(&self, cx: &App) -> usize {
        notify::badge(&self.notice_items(cx))
    }

    /// The task you are looking at: its page in Companies, its worktree in Code.
    fn watched_task(&self) -> Option<(PathBuf, String, String)> {
        let company = self.current_company()?;
        if self.agent_settings.open {
            return None;
        }
        if self.mode == COMPANIES_MODE && self.co.page == Page::Task {
            let (project, key) = self.tp.target.clone()?;
            return Some((company.path.clone(), project, key));
        }
        if self.mode == CODE_MODE {
            let path = self.selected.as_ref()?;
            let row = company.rows.iter().find(|row| &row.path == path)?;
            let task = row.task.as_ref()?;
            let project = company.projects.get(row.project)?;
            return Some((company.path.clone(), project.id.clone(), task.key.clone()));
        }
        None
    }

    /// Takes a new look: what is new gets its toast, banner and sound; what went (resolved
    /// anywhere) or was read takes its toast and banner with it. The task you are looking at is
    /// read. Runs after every reload and on the sessions' tick.
    pub(in crate::shell) fn sync_notices(&mut self, cx: &mut Context<Self>) {
        let items = self.notice_items(cx);
        let watched = self.watched_task();
        let watched_keys: Vec<&str> = items
            .iter()
            .filter(|item| {
                watched.as_ref().is_some_and(|(company, project, key)| {
                    item.company == *company && item.task.as_ref().is_some_and(|(p, k)| p == project && k == key)
                })
            })
            // What waits on you stays unread until it is dealt with.
            .filter(|item| item.level != Level::NeedsYou)
            .map(|item| item.key.as_str())
            .collect();
        if self.notify.store.mark_read(watched_keys) {
            self.notify.store.save();
        }
        let keys: BTreeSet<String> = items.iter().map(|item| item.key.clone()).collect();
        // A failure is shown while its notification is there.
        self.notify.failed.retain(|key, _| keys.contains(key));
        let mut sounds = Vec::new();
        let mut changed = false;
        if let Some(before) = self.notify.known.take() {
            let (added, gone) = notify::diff(&before, keys.iter().map(String::as_str));
            for key in &gone {
                changed |= self.notify.toasts.remove(key);
                self.take_banner(key);
            }
            let settings = self.notification_settings().clone();
            let moment = Moment {
                dnd: settings.do_not_disturb,
                quiet: settings.quiet_at(local_minute()),
                break_through: settings.break_through,
                watching: false,
                in_front: cx.active_window().is_some(),
            };
            let now = Instant::now();
            let mut told = Vec::new();
            for key in added {
                let Some(item) = items.iter().find(|item| item.key == key) else { continue };
                if self.notify.store.is_read(&key) {
                    continue;
                }
                // Shown already, word for word: it toasts when that one goes.
                if self.notify.toasts.has_twin(item, &items) {
                    self.notify.folded.insert(key.clone());
                    continue;
                }
                let watching = watched.as_ref().is_some_and(|(company, project, task)| {
                    item.company == *company && item.task.as_ref().is_some_and(|(p, k)| p == project && k == task)
                });
                let moment = Moment { watching, ..moment };
                let task = item.task.as_ref().map(|(project, key)| notify::task_key(&item.company, project, key));
                let tell_done = task.as_ref().is_some_and(|task| settings.tell_done.contains(task));
                let ask = notify::Ask {
                    level: item.level,
                    company: settings.companies.get(&item.company.display().to_string()).copied().unwrap_or_default(),
                    task: task.as_ref().and_then(|task| settings.tasks.get(task)).copied(),
                    tell_done,
                    mention: item.mention,
                };
                let reach = notify::reach(settings.channels(item.level), ask);
                let mut loud = false;
                if reach.toast && notify::toasts(item.level, moment) {
                    self.notify.toasts.push(&item.key, item.level, now);
                    changed = true;
                    loud = true;
                }
                if settings.enabled && reach.macos && notify::banners(item.level, moment) {
                    let time_sensitive = settings.break_through && item.level.route().time_sensitive;
                    loud |= self.post_item_banner(item, &items, time_sensitive);
                }
                if loud {
                    sounds.push(item.level);
                }
                // "Tell me when it's done" is one-shot.
                if tell_done && item.level == Level::Done {
                    told.extend(task);
                }
            }
            if !told.is_empty() {
                self.change_notifications(cx, |settings| told.iter().for_each(|task| {
                    settings.tell_done.remove(task);
                }));
            }
        }
        // A folded request whose twin went: its turn.
        self.notify.folded.retain(|key| keys.contains(key) && !self.notify.store.is_read(key));
        for key in self.notify.folded.clone() {
            let Some(item) = items.iter().find(|item| item.key == key) else { continue };
            if !self.notify.toasts.has_twin(item, &items) {
                self.notify.folded.remove(&key);
                self.notify.toasts.push(&key, item.level, Instant::now());
                changed = true;
            }
        }
        // Read anywhere: its toast and banner go too.
        let read: Vec<String> = self.notify.toasts.list.iter().filter(|toast| self.notify.store.is_read(&toast.key)).map(|toast| toast.key.clone()).collect();
        for key in read {
            changed |= self.notify.toasts.remove(&key);
            self.take_banner(&key);
        }
        self.notify.known = Some(keys);
        if self.notification_settings().sound
            && let Some(level) = sounds.into_iter().min()
        {
            self.play_level_sound(level);
        }
        let badge = notify::badge(&items);
        self.set_notice_dock(badge);
        self.tick_toasts(cx);
        if changed {
            cx.notify();
        }
    }

    /// Posts `item`'s banner (one per task for updates on it). Whether it was posted.
    fn post_item_banner(&mut self, item: &Item<Act>, items: &[Item<Act>], time_sensitive: bool) -> bool {
        let permission = crate::platform::banner_permission();
        let ask = match notify::post(item.level, permission) {
            Post::Now => false,
            Post::AskFirst => true,
            Post::Never => return false,
        };
        let mut subtitle = vec![item.company_name.clone()];
        subtitle.extend(item.task_id.clone());
        let subtitle = subtitle.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
        let line = item.line();
        let (title, body) = match item.level {
            // An access request: "Mira needs your OK to work in #contribution".
            Level::NeedsYou if !item.who.is_empty() && item.access => (line.clone(), sentence(&item.place.join(" "))),
            Level::NeedsYou if !item.who.is_empty() => {
                let what = item.quote.clone().unwrap_or_else(|| capitalized(&item.text));
                (t!("notify.who_needs_you", who = item.who).into_owned(), sentence(&what))
            },
            _ => match line.split_once(": ") {
                Some((head, rest)) => (head.to_string(), sentence(&capitalized(rest))),
                None => (line.clone(), sentence(&item.place.join(" · "))),
            },
        };
        // Updates on one task are one banner, its thread the task.
        let group: Vec<&Item<Act>> = match &item.group {
            Some(group) if !item.level.alert() => items.iter().filter(|other| other.group.as_ref() == Some(group)).collect(),
            _ => Vec::new(),
        };
        let (key, title, body) = if group.len() > 1 {
            let steps: Vec<String> = group.iter().map(|other| other.step.clone()).filter(|step| !step.is_empty()).collect();
            (format!("group:{}", item.group.clone().unwrap_or_default()), t!("notify.who_updates", who = item.who, count = group.len()).into_owned(), sentence(&steps.join(". ")))
        } else {
            (item.key.clone(), title, body)
        };
        let actions = if item.level.route().banner == notify::Banner::Actions {
            item.actions
                .iter()
                .take(notify::MAX_ACTIONS)
                .enumerate()
                .map(|(ix, (label, act))| (format!("a{ix}"), label.clone(), foreground(act)))
                .collect()
        } else {
            Vec::new()
        };
        let thread = item.group.clone().unwrap_or_else(|| item.company.display().to_string());
        crate::platform::post_banner(crate::platform::Banner {
            tag: tag(&key),
            title,
            subtitle,
            body,
            thread,
            time_sensitive,
            actions,
            ask,
        });
        self.notify.banners.insert(key);
        true
    }

    fn take_banner(&mut self, key: &str) {
        if self.notify.banners.remove(key) {
            crate::platform::dismiss_banner(&tag(key));
        }
    }

    /// The Dock's number: what needs you, when Settings shows it.
    fn set_notice_dock(&mut self, badge: usize) {
        let settings = self.notification_settings();
        let count = (settings.enabled && settings.dock_badge && badge > 0).then_some(badge);
        if self.activity.dock != Some(count) {
            self.activity.dock = Some(count);
            crate::platform::set_dock_badge(count);
        }
    }

    /// Keeps timed toasts counting down: a tick while one is.
    fn tick_toasts(&mut self, cx: &mut Context<Self>) {
        if self.notify.ticking || !self.notify.toasts.ticking() {
            return;
        }
        self.notify.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let going = this.update(cx, |this, cx| {
                    this.notify.toasts.expire(Instant::now());
                    cx.notify();
                    let going = this.notify.toasts.ticking();
                    if !going {
                        this.notify.ticking = false;
                    }
                    going
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// A notification's key: the bell's rows, the toasts and the banners all know it by this.
    fn notice_by_key(&self, key: &str, cx: &App) -> Option<Item<Act>> {
        let items = self.notice_items(cx);
        match key.strip_prefix("group:") {
            Some(group) => items.into_iter().filter(|item| item.group.as_deref() == Some(group)).max_by_key(|item| item.at),
            None => items.into_iter().find(|item| item.key == key),
        }
    }

    /// Reads `keys`: their dots go, and their toasts and banners with them.
    pub(in crate::shell) fn read_notices(&mut self, keys: &[String], cx: &mut Context<Self>) {
        if self.notify.store.mark_read(keys.iter().map(String::as_str)) {
            self.notify.store.save();
        }
        for key in keys {
            self.notify.toasts.remove(key);
            self.take_banner(key);
            if let Some(group) = key.strip_prefix("group:") {
                let members: Vec<String> = self.notice_items(cx).into_iter().filter(|item| item.group.as_deref() == Some(group)).map(|item| item.key).collect();
                if self.notify.store.mark_read(members.iter().map(String::as_str)) {
                    self.notify.store.save();
                }
            }
        }
        cx.notify();
    }

    /// A notification's button `ix`, or its row (None), from the bell, a toast or a banner:
    /// done, then read everywhere.
    pub(in crate::shell) fn notice_act(&mut self, key: &str, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.notice_by_key(key, cx) else { return };
        let act = match ix {
            Some(ix) => item.actions.get(ix).map(|(_, act)| act.clone()),
            None => item.open.clone().or_else(|| item.actions.first().map(|(_, act)| act.clone())),
        };
        // A button that only acts (Approve, Allow, Raise budget) answers where it was pressed:
        // the row shows what was done, then goes. If it fails, the row stays with why.
        if let Some(act) = act.clone().filter(|act| !foreground(act)) {
            let toast = match self.notify.open {
                true => None,
                false => self.notify.toasts.visible().0.iter().position(|toast| toast.key == item.key),
            };
            let outcome = outcome_word(&act);
            self.co.error = None;
            self.run_notice_act(act, window, cx);
            let error = self.co.error.clone();
            if settle(&mut self.notify.failed, &mut self.notify.leaving, item.clone(), outcome.clone(), toast, error, Instant::now()) {
                self.redraw_after_leaving(outcome.is_some(), cx);
                self.read_notices(&[key.to_string(), item.key.clone()], cx);
            }
            self.sync_notices(cx);
            cx.notify();
            return;
        }
        self.close_notices(cx);
        self.read_notices(&[key.to_string(), item.key.clone()], cx);
        if let Some(act) = act {
            self.run_notice_act(act, window, cx);
        }
        self.sync_notices(cx);
    }

    /// `item` leaves its row (and its toast, at `toast`): it shows `outcome` for
    /// [`OUTCOME_HOLD`] if there is one, then fades, then its list closes its space.
    pub(in crate::shell) fn leave_notice(&mut self, item: Item<Act>, outcome: Option<gpui::SharedString>, toast: Option<usize>, cx: &mut Context<Self>) {
        settle(&mut self.notify.failed, &mut self.notify.leaving, item, outcome.clone(), toast, None, Instant::now());
        self.redraw_after_leaving(outcome.is_some(), cx);
    }

    /// A redraw once a row that began leaving now has gone, so its list closes the space.
    fn redraw_after_leaving(&mut self, outcome: bool, cx: &mut Context<Self>) {
        let (hold, exit) = leave_lengths(outcome, crate::ui::motion::reduced(cx));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(hold + exit + Duration::from_millis(16)).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// The screenshots' toast stack: the newest `count` notifications toasted as if they had just
    /// come in. No banner, no sound.
    #[cfg(feature = "screenshot")]
    pub(crate) fn screenshot_toasts(&mut self, count: usize, cx: &mut Context<Self>) {
        let mut items = self.notice_items(cx);
        items.sort_by_key(|item| std::cmp::Reverse(item.at));
        let now = Instant::now();
        for item in items.iter().take(count).rev() {
            self.notify.toasts.push(&item.key, item.level, now);
        }
        cx.notify();
    }

    /// A banner was clicked (`action`: None) or one of its buttons pressed.
    pub fn notice_response(&mut self, tag: &str, action: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = tag.strip_prefix("loomfox:") else { return };
        let ix = action.and_then(|action| action.strip_prefix('a')).and_then(|ix| ix.parse().ok());
        self.notice_act(key, ix, window, cx);
    }

    fn company_ix(&self, path: &Path) -> Option<usize> {
        self.companies.iter().position(|company| company.path == path)
    }

    /// The company at `path` shown, in the mode you are in.
    fn notice_company(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.company_ix(path).filter(|ix| *ix != self.company) {
            self.select_company(ix, window, cx);
        }
    }

    fn run_notice_act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            // The Cloud computer is the account's: no company to show.
            Act::Need(_, NeedAction::Cloud(alert)) => self.cloud_need_action(alert, cx),
            Act::OpenNeed(_, _, NeedAction::Cloud(_)) => self.open_cloud_details(window, cx),
            // Approving never needs the company on screen.
            Act::Need(company, NeedAction::Approve(n)) => self.decide_in(company, n, Status::Approved, None, cx),
            Act::Need(company, NeedAction::AlwaysAllow(n)) => self.always_allow_connector(company, n, cx),
            // These answer in place, in the mode you are in: a session (Code shows it, Companies
            // its task), a budget, a done report.
            Act::Need(company, act @ (NeedAction::Answer(_) | NeedAction::OpenTab(..) | NeedAction::Raise(..) | NeedAction::Allow(_) | NeedAction::Read(_) | NeedAction::MarkDone(_))) => {
                self.notice_company(&company, window, cx);
                self.need_action(act, window, cx);
            },
            // A reply box, a bot's memory, a task's page: Companies, as the menu bar's fox does.
            Act::Need(company, act) => {
                self.show_company_for_notice(&company, window, cx);
                // Review on a request's toast: Back, and answering it, go to the chat it came from.
                let chat = match &act {
                    NeedAction::ReadFirst(n) => self.company_view().and_then(|view| view.home.approvals.iter().find(|item| item.n == *n)).and_then(chat_of).map(|chat| (*n, chat)),
                    _ => None,
                };
                self.need_action(act, window, cx);
                if let Some((n, chat)) = chat.filter(|(n, _)| self.co.page == Page::Approval(*n)) {
                    self.co.nyd.came_from = Some((n, chat));
                }
            },
            Act::OpenNeed(company, page, act) => {
                self.show_company_for_notice(&company, window, cx);
                let chat = match &page {
                    Page::Approval(n) => self.company_view().and_then(|view| view.home.approvals.iter().find(|item| item.n == *n)).and_then(chat_of).map(|chat| (*n, chat)),
                    _ => None,
                };
                self.open_need(page, act, window, cx);
                // A request opened from its toast: Back, and answering it, go to the chat it came from.
                if let Some((n, chat)) = chat.filter(|(n, _)| self.co.page == Page::Approval(*n)) {
                    self.co.nyd.came_from = Some((n, chat));
                }
            },
            Act::OpenTask(company, project, key) => {
                self.show_company_for_notice(&company, window, cx);
                self.open_task_page(&project, &key, window, cx);
            },
            Act::OpenSpend(company) => {
                self.show_company_for_notice(&company, window, cx);
                self.go(Page::Spend, cx);
            },
            Act::OpenLog(company, run) => {
                if self.mode == CODE_MODE {
                    self.notice_company(&company, window, cx);
                    self.need_action(NeedAction::Answer(run), window, cx);
                } else {
                    self.show_company_for_notice(&company, window, cx);
                    match (run.fox.clone(), run.task_key.clone()) {
                        (Some(fox), _) => self.open_run_on_bot_page(&fox, run.file.clone(), cx),
                        (None, Some(key)) => self.open_task_page(&run.project, &key, window, cx),
                        (None, None) => self.open_project_page(&run.project.clone(), cx),
                    }
                }
            },
            Act::Restart => self.apply_update(cx),
            Act::Later(id) => self.hide_update_card(id, cx),
            Act::ReleaseNotes => self.open_release_notes(window, cx),
        }
    }

    /// Companies mode on the company at `path`: the top bar's bell is part of the top nav, so it
    /// may take you there as the menu bar's fox does.
    fn show_company_for_notice(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != COMPANIES_MODE {
            self.set_mode(COMPANIES_MODE, window, cx);
        }
        self.notice_company(path, window, cx);
    }

    /// Whether the top bar's notifications already speak for the agent tab whose session is
    /// `session`: a session the companies know asks through Needs you, and a task's session
    /// fails through its task. Code's own notices leave those out, so nothing sounds twice.
    pub(in crate::shell) fn notices_cover(&self, session: &Path, needs: bool) -> bool {
        self.companies.iter().any(|company| {
            company
                .home
                .runs
                .iter()
                .chain(&company.home.ended)
                .any(|run| run.file == session && (needs || run.task_key.is_some()))
        })
    }
}

/// Minutes since local midnight, for quiet hours.
fn local_minute() -> u16 {
    let hm = loomfox_core::time::local(loomfox_core::time::now_secs()).hm;
    let (h, m) = hm.split_once(':').unwrap_or(("0", "0"));
    h.parse::<u16>().unwrap_or(0) * 60 + m.parse::<u16>().unwrap_or(0)
}

/// A banner button that shows something brings Loomfox to the front; one that only acts
/// (Approve, Raise budget) works from the banner.
fn foreground(act: &Act) -> bool {
    !matches!(act, Act::Need(_, NeedAction::Approve(_) | NeedAction::AlwaysAllow(_) | NeedAction::Raise(..) | NeedAction::Allow(_) | NeedAction::Read(_)) | Act::Later(_))
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `text` ending in a full stop.
/// The longest quote a bell row or a notification shows.
const QUOTE_CHARS: usize = 280;

/// What a bot wrote, for a bell row and a notification's body: plain words with the Markdown
/// stripped (no `#`, `**` or backticks), cut to [`QUOTE_CHARS`].
fn quoted(text: &str) -> String {
    crate::shell::organisms::markdown::clip(&crate::shell::organisms::markdown::plain_line(text), QUOTE_CHARS)
}

fn sentence(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() || text.ends_with(['.', '?', '!', '…']) { text.to_string() } else { format!("{text}.") }
}

/// What the activity log of `company` has for you: its events of the last week that you didn't
/// cause, newest first.
fn event_items(company: &CompanyView, now: i64, items: &mut Vec<Item<Act>>) {
    use loomfox_core::activity::verb;
    let co = company.path.clone();
    let live: BTreeSet<&str> = items.iter().filter(|item| item.company == co).map(|item| item.key.as_str()).collect();
    let mut out = Vec::new();
    for event in &company.home.feed {
        // Never for your own actions.
        if event.by == GOD {
            continue;
        }
        let Some(at) = loomfox_core::time::parse_rfc3339(&event.ts).map(|at| at as i64) else { continue };
        if now - at > notify::HISTORY_SECS {
            break;
        }
        let fox = event.fox.clone().unwrap_or_else(|| event.by.clone());
        let who = name_of(company, &fox);
        let portrait = company.profile(&fox).and_then(|profile| profile.portrait.clone());
        let task = event.task.as_deref().and_then(|id| task_by_id(company, id));
        let title = event.title.clone().or_else(|| task.map(|(_, _, title)| title.to_string())).unwrap_or_default();
        let open_task = task.map(|(project, key, _)| Act::OpenTask(co.clone(), project.to_string(), key.to_string()));
        let mut place: Vec<String> = task.and_then(|(project, _, _)| project_name(company, project)).into_iter().collect();
        let (level, text, step, actions): (Level, String, String, Vec<(String, Act)>) = match event.verb.as_str() {
            verb::FAILED | verb::INTERRUPTED | verb::STOPPED => {
                let text = match event.verb.as_str() {
                    verb::FAILED => match event.detail.as_deref().filter(|why| !why.is_empty()) {
                        Some(why) => t!("notify.task_failed_why", why = why).into_owned(),
                        None => t!("notify.task_failed").into_owned(),
                    },
                    verb::INTERRUPTED => t!("notify.task_interrupted").into_owned(),
                    _ => t!("notify.task_stopped").into_owned(),
                };
                let run = task.and_then(|(project, key, _)| {
                    company
                        .home
                        .runs
                        .iter()
                        .chain(&company.home.ended)
                        .filter(|run| run.project == project && run.task_key.as_deref() == Some(key))
                        .max_by_key(|run| run.last)
                });
                let mut actions = Vec::new();
                if let Some(run) = run {
                    actions.push((t!("notify.open_log").into_owned(), Act::OpenLog(co.clone(), run.clone())));
                }
                actions.extend(open_task.clone().map(|open| (t!("notify.open_task").into_owned(), open)));
                (Level::Failed, text, t!("notify.step_failed", title = title).into_owned(), actions)
            },
            verb::REVIEW => (
                Level::Review,
                t!("notify.finished_review", title = title).into_owned(),
                t!("notify.step_review", title = title).into_owned(),
                open_task.clone().map(|open| (t!("notify.review_changes").into_owned(), open)).into_iter().collect(),
            ),
            verb::DONE => (
                Level::Done,
                t!("notify.finished_title", title = title).into_owned(),
                t!("notify.step_done", title = title).into_owned(),
                open_task.clone().map(|open| (t!("notify.open").into_owned(), open)).into_iter().collect(),
            ),
            verb::BUDGET_ALERT => {
                place = vec![t!("notify.spend").into_owned()];
                place.extend(resets(&company.home.month));
                let used = event.detail.clone().unwrap_or_default();
                (Level::Paused, t!("notify.passed_budget", used = used).into_owned(), String::new(), vec![(t!("notify.open_spend").into_owned(), Act::OpenSpend(co.clone()))])
            },
            verb::HIRED => {
                place = vec![t!("notify.hired_by", who = name_of(company, &event.by)).into_owned()];
                (Level::Info, t!("notify.joined", company = company.name).into_owned(), String::new(), Vec::new())
            },
            _ => continue,
        };
        let key = format!("{}#ev:{}:{}:{}", co.display(), event.ts, event.verb, event.task.clone().unwrap_or(fox.clone()));
        if live.contains(key.as_str()) {
            continue;
        }
        out.push(Item {
            key,
            level,
            company: co.clone(),
            company_name: company.name.clone(),
            who,
            portrait,
            app: false,
            text,
            place,
            task_id: event.task.clone().filter(|_| task.is_some()),
            task: task.map(|(project, key, _)| (project.to_string(), key.to_string())),
            quote: None,
            mention: false,
            access: false,
            group: event.task.as_ref().map(|id| format!("{}#task:{id}", co.display())),
            group_title: (!title.is_empty()).then_some(title),
            step,
            at,
            open: open_task.or_else(|| actions.first().map(|(_, act)| act.clone())),
            actions,
        });
    }
    items.extend(out);
}

/// The chat a request came from: its channel, or the DM of the bot that asked when it came
/// from no channel, task or project.
fn chat_of(item: &loomfox_core::approval::Approval) -> Option<Page> {
    match (&item.channel, &item.task, &item.project) {
        (Some(channel), _, _) => Some(Page::Channel(channel.clone())),
        (None, None, None) if !item.requested_by.is_empty() => Some(Page::Direct(item.requested_by.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loomfox_core::activity::{Event, verb};

    fn company(events: Vec<Event>) -> CompanyView {
        let mut company = CompanyView {
            name: "Kitsune Studio".into(),
            path: PathBuf::from("/c/kitsune"),
            // Bots named by their ids, as a bot with no name in its folder is.
            profiles: ["fern", "reed", "scout", "wren"].map(|id| crate::data::FoxView { id: id.into(), name: id.into(), ..Default::default() }).to_vec(),
            ..CompanyView::default()
        };
        company.task_ids.insert(("launch".into(), "7-thumbnails".into()), (Some("KIT-7".into()), "Thumbnail set".into()));
        company.home.feed = events;
        company.home.month = "2026-12".into();
        company
    }

    fn event(by: &str, what: &str, task: Option<&str>, ts: &str) -> Event {
        Event { ts: ts.into(), by: by.into(), verb: what.into(), task: task.map(str::to_string), fox: Some(by.into()), ..Event::default() }
    }

    const NOW: &str = "2026-12-13T10:00:00Z";

    fn now() -> i64 {
        loomfox_core::time::parse_rfc3339(NOW).unwrap() as i64
    }

    #[test]
    fn a_quote_is_plain_words_cut_short() {
        assert_eq!(quoted("# Ranked issues\n\nIt is **15 commits behind**, run `git fetch`."), "Ranked issues · It is 15 commits behind, run git fetch.");
        let long = quoted(&format!("**{}**", "word ".repeat(100).trim_end()));
        assert!(long.ends_with('…') && long.chars().count() <= QUOTE_CHARS + 1 && !long.contains('*'), "{long}");
    }

    #[test]
    fn your_own_actions_never_notify_you() {
        let company = company(vec![
            event(GOD, verb::DONE, Some("KIT-7"), "2026-12-13T09:00:00Z"),
            event(GOD, verb::REVIEW, Some("KIT-7"), "2026-12-13T08:00:00Z"),
            event("fern", verb::DONE, Some("KIT-7"), "2026-12-13T07:00:00Z"),
        ]);
        let mut items = Vec::new();
        event_items(&company, now(), &mut items);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].who, "fern");
        assert_eq!(items[0].level, Level::Done);
        assert_eq!(items[0].line(), "fern finished “Thumbnail set”");
        assert_eq!(items[0].task, Some(("launch".into(), "7-thumbnails".into())));
        assert_eq!(items[0].task_id.as_deref(), Some("KIT-7"));
    }

    #[test]
    fn the_log_gives_each_level_and_groups_by_task() {
        let mut failed = event("reed", verb::FAILED, Some("KIT-7"), "2026-12-13T09:30:00Z");
        failed.detail = Some("2 of 41 tests".into());
        let mut alert = event("wren", verb::BUDGET_ALERT, None, "2026-12-13T09:20:00Z");
        alert.detail = Some("80%".into());
        let company = company(vec![
            failed,
            event("fern", verb::REVIEW, Some("KIT-7"), "2026-12-13T09:10:00Z"),
            alert,
            event("fern", verb::STARTED, Some("KIT-7"), "2026-12-13T09:00:00Z"),
            event("scout", verb::HIRED, None, "2026-12-13T08:00:00Z"),
            // Older than a week: not in the bell.
            event("fern", verb::DONE, Some("KIT-7"), "2026-12-01T08:00:00Z"),
        ]);
        let mut items = Vec::new();
        event_items(&company, now(), &mut items);
        let levels: Vec<Level> = items.iter().map(|item| item.level).collect();
        assert_eq!(levels, [Level::Failed, Level::Review, Level::Paused, Level::Info]);
        assert_eq!(items[0].line(), "reed’s task failed: 2 of 41 tests");
        assert_eq!(items[0].actions.iter().map(|(label, _)| label.as_str()).collect::<Vec<_>>(), ["Open task"], "no run: no log to open");
        assert_eq!(items[2].line(), "wren passed 80% of its budget");
        assert_eq!(items[2].place, ["Spend", "resets Jan 1"]);
        assert_eq!(items[3].place, ["Hired by scout"]);
        assert_eq!(items[0].group, items[1].group, "one task, one group");
        assert!(items.iter().all(|item| item.actions.len() <= notify::MAX_ACTIONS));
    }

    fn approval_item() -> Item<Act> {
        Item {
            key: "/c/kitsune#approval:3".into(),
            level: Level::NeedsYou,
            company: PathBuf::from("/c/kitsune"),
            company_name: "Kitsune Studio".into(),
            who: "scout".into(),
            portrait: None,
            app: false,
            text: "wants to publish Episode 15".into(),
            place: Vec::new(),
            task_id: None,
            task: None,
            quote: None,
            mention: false,
            access: false,
            group: None,
            group_title: None,
            step: String::new(),
            at: 0,
            actions: vec![("Approve".into(), Act::Need(PathBuf::from("/c/kitsune"), NeedAction::Approve(3)))],
            open: None,
        }
    }

    #[test]
    fn an_approved_row_holds_its_outcome_then_fades_then_goes() {
        let ms = Duration::from_millis;
        let (hold, exit) = leave_lengths(true, false);
        assert_eq!(hold, OUTCOME_HOLD);
        assert!((ms(600)..=ms(900)).contains(&hold), "the outcome holds 600–900ms");
        assert!(exit <= ms(300), "nothing moves for longer than 300ms");
        assert_eq!(leave_phase(true, Duration::ZERO, false), Phase::Holding);
        assert_eq!(leave_phase(true, hold - ms(1), false), Phase::Holding, "still there until the hold ends");
        assert!(matches!(leave_phase(true, hold + exit / 2, false), Phase::Exiting(t) if t > 0.4 && t < 0.6));
        assert_eq!(leave_phase(true, hold + exit, false), Phase::Gone, "then removed");
        // Resolved elsewhere: no hold, it only leaves.
        assert!(matches!(leave_phase(false, Duration::ZERO, false), Phase::Exiting(t) if t == 0.0));
        assert_eq!(leave_phase(false, exit, false), Phase::Gone);
    }

    #[test]
    fn reduce_motion_keeps_the_outcome_and_only_shortens_the_fade() {
        let (hold, exit) = leave_lengths(true, true);
        assert_eq!(hold, OUTCOME_HOLD, "the hold carries what was done");
        assert_eq!(exit, crate::ui::motion::REDUCED);
        assert_eq!(leave_phase(true, hold - Duration::from_millis(1), true), Phase::Holding);
    }

    #[test]
    fn a_failed_action_keeps_its_row_and_says_why() {
        let (mut failed, mut leaving) = (BTreeMap::new(), Vec::new());
        let item = approval_item();
        let now = Instant::now();
        let left = settle(&mut failed, &mut leaving, item.clone(), Some("Approved".into()), None, Some("Approval 3 was already decided".into()), now);
        assert!(!left, "a failure never exits");
        assert!(leaving.is_empty());
        assert_eq!(failed.get(&item.key).map(String::as_str), Some("Approval 3 was already decided"));
        // Tried again and done: the reason goes, the row leaves showing what was done.
        assert!(settle(&mut failed, &mut leaving, item.clone(), Some("Approved".into()), Some(0), None, now));
        assert!(failed.is_empty());
        assert_eq!(leaving.len(), 1);
        assert_eq!(leaving[0].outcome, Some("Approved".into()));
        assert_eq!(leaving[0].toast, Some(0));
        // Once only: settling again replaces it rather than adding a second.
        assert!(settle(&mut failed, &mut leaving, item, Some("Approved".into()), None, None, now));
        assert_eq!(leaving.len(), 1);
    }

    #[test]
    fn only_buttons_that_act_in_place_hold_an_outcome() {
        let co = PathBuf::from("/c/kitsune");
        assert_eq!(outcome_word(&Act::Need(co.clone(), NeedAction::Approve(3))).as_deref(), Some("Approved"));
        assert_eq!(outcome_word(&Act::Need(co.clone(), NeedAction::Allow("wren".into()))).as_deref(), Some("Allowed"));
        let approve = Act::Need(co.clone(), NeedAction::Approve(3));
        assert!(!foreground(&approve), "Approve answers in place");
        assert!(foreground(&Act::OpenSpend(co)), "opening a page closes the bell as before");
    }

    #[test]
    fn budgets_reset_on_the_first_of_next_month() {
        assert_eq!(resets("2026-12").as_deref(), Some("resets Jan 1"));
        assert_eq!(resets("2026-03").as_deref(), Some("resets Apr 1"));
        assert_eq!(resets("nope"), None);
        assert_eq!(resets("2026-13"), None);
    }

    #[test]
    fn banner_words_read_as_sentences() {
        assert_eq!(sentence("2 of 41 tests failed"), "2 of 41 tests failed.");
        assert_eq!(sentence("Ready?"), "Ready?");
        assert_eq!(capitalized("wants to publish it"), "Wants to publish it");
        assert_eq!(lower_first("Publish Episode 15"), "publish Episode 15");
    }
}
