//! Companies mode › Needs you. Two tabs: Open (what waits on you now) and History (what you
//! decided, and the replies you read). Open has two groups: "Waiting on you" (approvals, access,
//! questions: what holds a run, oldest first) and "Replies to read" (what holds nothing, newest
//! first). Each row says what is asked in plain words, who asks (their portrait), what is held
//! and for how long, and carries its own buttons. A wide window shows the selected item in a
//! preview pane beside the list: its full text, the quoted original, the answer box and the
//! note. A narrow one shows the list only; selecting a row opens its full page.
//!
//! Keys: J / K select, ↵ opens the full page (the approval, reply or task page), ⌘↵ does the
//! main action, E marks a reply read, 1 / 2 pick an option of a question. While an answer box
//! has focus the letters are typing, ↵ and ⌘↵ send, and an IME composing is left alone.
//!
//! Nothing here decides, answers or marks read by itself: each button calls what the full pages
//! call (`decide_here`, `answer_session`, `send_reply`, `got_it`).

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use gpui::{AnyElement, Context, Entity, FocusHandle, FontWeight, SharedString, Window, div, prelude::*, px};
use loomfox_core::approval::{Approval, Kind, Status};
use loomfox_core::fox::GOD;
use loomfox_core::mail::{Kind as MailKind, Mail};

use crate::data::{CompanyView, RunView, TaskRow};
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::foxes::{LinkLook, fox_badge};
use crate::shell::molecules::task_state::glyph_badge;
use crate::shell::pages::approval_detail::{clock, step_task, worker_of};
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{
    PAGE_X,
    Need, NeedAction, NeedParts, Page, error_line, mail_about, mail_excerpt, mail_sender, probed_wide, quiet, run_need_title,
};
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, CLOCK, LINK, LOCK, MESSAGE_SQUARE, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::TextInput;
use crate::ui::kbd::Kbd;
use crate::ui::tabs::Tabs;

/// Under this window width the list stands alone and a row opens its page.
pub(in crate::shell) const PREVIEW_MIN_WIDTH: f32 = 1100.0;
/// The preview pane's width.
const PREVIEW: f32 = 560.0;
/// What "Let Reed choose" sends: the bot decides, and knows you said so.
pub(in crate::shell) const LET_CHOOSE: &str = "Your call. Choose whichever you think is best.";

/// Whether the window is wide enough for the preview pane.
pub(in crate::shell) fn shows_preview(width: f32) -> bool {
    width >= PREVIEW_MIN_WIDTH
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum NyTab {
    #[default]
    Open,
    History,
}

/// What an item is, stably: not its place in the list, and not its motion key (which changes
/// when a question on an approval is answered).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum ItemId {
    Approval(u32),
    Run(PathBuf),
    Mail(String),
    Memory(u32),
    Budget(String),
    Setup(PathBuf),
    Cloud(loomfox_core::cloud_computer::Alert),
    /// A move from the command line, by its move id.
    Terminal(String),
}

/// Needs you's own state.
#[derive(Default)]
pub(in crate::shell) struct NyUi {
    /// Takes the page's keys while no box is being typed in.
    pub focus: Option<FocusHandle>,
    pub tab: NyTab,
    /// The selected item; the row at `at` when it is gone.
    pub selected: Option<ItemId>,
    pub at: usize,
    /// The answer box for the selected question or reply.
    pub input: RefCell<Option<(ItemId, Entity<TextInput>)>>,
    /// The option of the selected question that is picked.
    pub picked: Option<usize>,
    /// Focus the answer box on the next draw.
    pub focus_input: Cell<bool>,
    /// What happened to the last answer sent from here.
    pub notice: Option<String>,
    /// Open's chip: which kind of item the list shows.
    pub filter: NyFilter,
    /// The move from the command line the settle delay last started for: Yes and Not me wait
    /// until it has stood selected and unchanged that long.
    pub terminal_seen: Option<TerminalMove>,
}

/// Open's filter chips: everything, or only access requests, decisions or replies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum NyFilter {
    #[default]
    All,
    Access,
    Decisions,
    Replies,
}

impl NyFilter {
    const ALL: [NyFilter; 4] = [Self::All, Self::Access, Self::Decisions, Self::Replies];

    /// Which chip `row` counts under (besides All).
    fn of(row: &Row) -> NyFilter {
        if row.approval == Some(Kind::Access) {
            Self::Access
        } else if row.group == Group::Replies {
            Self::Replies
        } else {
            Self::Decisions
        }
    }

    fn keeps(self, row: &Row) -> bool {
        self == Self::All || Self::of(row) == self
    }

    fn label(self) -> String {
        match self {
            Self::All => t!("needs.chip_all"),
            Self::Access => t!("needs.chip_access"),
            Self::Decisions => t!("needs.chip_decisions"),
            Self::Replies => t!("needs.chip_replies"),
        }
        .into_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Group {
    Waiting,
    Replies,
}

/// What a button does.
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub(in crate::shell) enum Act {
    Decide(u32, Status),
    /// Select the row and put the cursor in its answer box (a narrow window opens its page).
    Answer,
    /// "Let Reed choose": send the bot's own call back to it.
    Choose,
    MarkRead(Mail),
    Do(NeedAction),
}

#[derive(Clone)]
pub(in crate::shell) struct Btn {
    pub label: String,
    pub act: Act,
}

/// Where an inline answer goes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(in crate::shell) enum Target {
    Run(PathBuf),
    Mail(String),
}

#[derive(Clone)]
pub(in crate::shell) struct Inline {
    pub target: Target,
    /// The options the agent offered, when it offered them.
    pub options: Vec<String>,
    /// "Sends to Reed in OPN-1".
    pub sends: String,
}

/// What the preview shows between the text and the answer.
#[derive(Clone)]
pub(in crate::shell) enum Card {
    None,
    Task { id: Option<String>, title: String, bot: Option<String>, project: Option<String>, step: Option<(u32, usize)> },
    Access { what: String, who: String, who_id: String, scope: String },
    Said { text: String },
}

#[derive(Clone)]
pub(in crate::shell) struct Row {
    pub id: ItemId,
    pub key: String,
    pub group: Group,
    pub who_id: Option<String>,
    pub who: String,
    pub portrait: Option<PathBuf>,
    /// What is asked, in plain words.
    pub ask: String,
    /// "Reed's approval", "Access", "Reed's question".
    pub kind: String,
    pub task_id: Option<String>,
    pub detail: String,
    /// "Theo's run is held".
    pub held: Option<String>,
    /// How long it has waited: "38m".
    pub wait: String,
    pub asked_at: Option<u64>,
    /// A reply's first words.
    pub snippet: Option<String>,
    pub primary: Btn,
    pub secondary: Option<Btn>,
    pub inline: Option<Inline>,
    pub page: Page,
    pub open: NeedAction,
    // The preview.
    pub head: String,
    pub body: String,
    pub quote: Option<(String, String)>,
    pub card: Card,
    pub held_now: Option<String>,
    pub behind: Option<(SharedString, String)>,
    pub page_label: SharedString,
    /// Which approval kind it is, for the keys that differ (R: Request changes).
    pub approval: Option<Kind>,
    /// A move from the command line: Yes and Not me, drawn only in the wide window's detail,
    /// beside the move in full. The row's own button only opens it.
    pub terminal: Option<TerminalAnswer>,
}

/// What the detail shows for a move from the command line, and its two answers. Built only by
/// `terminal_row`: nothing else can say a move was you.
#[derive(Clone)]
pub(in crate::shell) struct TerminalAnswer {
    pub shown: TerminalMove,
    pub yes: Btn,
    pub no: Btn,
}

impl Need<'_> {
    /// What the item is, stably.
    pub(in crate::shell) fn id(&self) -> ItemId {
        match self {
            Need::Approval(item) => ItemId::Approval(item.n),
            Need::Question(run) => ItemId::Run(run.file.clone()),
            Need::Mail(mail) => ItemId::Mail(mail.id.clone()),
            Need::Memory(run) => ItemId::Memory(run.n),
            Need::Budget(fox) => ItemId::Budget(fox.id.clone()),
            Need::Setup(failed) => ItemId::Setup(failed.path.clone()),
            Need::Cloud(alert) => ItemId::Cloud(*alert),
            Need::Terminal(event) => ItemId::Terminal(event.mv.clone().unwrap_or_default()),
        }
    }

    /// Whether a run or a bot is stopped until you answer: approvals, access, questions, a
    /// memory clash, a bot at its budget, a failed setup. A reply, a report or a note holds
    /// nothing, so it is not counted on the sidebar's badge.
    pub(in crate::shell) fn holds(&self) -> bool {
        match self {
            Need::Mail(mail) => mail.kind == MailKind::Question,
            // A move already made: nothing waits on the answer.
            Need::Terminal(_) => false,
            Need::Approval(_) | Need::Question(_) | Need::Memory(_) | Need::Budget(_) | Need::Setup(_) | Need::Cloud(_) => true,
        }
    }
}

fn name_of(company: &CompanyView, id: &str) -> String {
    if id == GOD {
        return t!("common.you").into_owned();
    }
    company.fox_name(id)
}

/// A task by its short id or key, over every project.
fn task_named<'a>(company: &'a CompanyView, name: &str) -> Option<&'a TaskRow> {
    company.task_rows().filter_map(|row| row.task.as_ref()).find(|task| task.id.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(name)) || task.key == name)
}

/// Where a handle in a held message's "to" goes, in words: "Theo", "the whole team".
fn recipient_words(company: &CompanyView, to: &str) -> String {
    let to = to.trim();
    if to == "@company" || to.is_empty() {
        return t!("needs.whole_team").into_owned();
    }
    if let Some(n) = to.strip_prefix("dispatch:").and_then(|n| n.parse::<u32>().ok()) {
        return match company.home.dispatches.iter().find(|run| run.n == n).and_then(|run| run.worker.clone()) {
            Some(worker) => name_of(company, &worker),
            None => t!("needs.run_n", n = n).into_owned(),
        };
    }
    if let Some(id) = to.strip_prefix("worker:") {
        return name_of(company, id);
    }
    if let Some(project) = to.strip_prefix("@project:") {
        return t!("needs.project_sessions", project = project).into_owned();
    }
    to.to_string()
}

/// "Let Theo start OPN-1", "Mira needs your OK to work in #contribution's folder": what an
/// approval asks, from its kind, task and requester, never its raw filed title ("Message
/// dispatch:11: Task 1: …"), which the preview quotes instead.
pub(in crate::shell) fn plain_ask(company: &CompanyView, item: &Approval) -> String {
    let who = name_of(company, &item.requested_by);
    if let Some(ask) = item.access.as_ref().filter(|_| item.kind == Kind::Access) {
        let who = name_of(company, &ask.fox);
        let place = if ask.place.is_empty() { ask.target.clone() } else { ask.place.clone() };
        return match ask.kind {
            // One request for the folder, naming every bot that waits on it.
            loomfox_core::approval::AccessKind::FolderTrust if !ask.also.is_empty() => {
                t!("needs.folder_many", who = waiting_names(company, ask), place = place).into_owned()
            },
            loomfox_core::approval::AccessKind::FolderTrust => t!("needs.folder_one", who = who, place = place).into_owned(),
            loomfox_core::approval::AccessKind::Command => t!("needs.ok_run", who = who, target = loomfox_core::approval::command::first_line(&ask.target)).into_owned(),
            loomfox_core::approval::AccessKind::Git if ask.problem == "certificate" => t!("needs.git_cert", who = who, target = ask.target).into_owned(),
            loomfox_core::approval::AccessKind::Git if ask.problem == "ssh_key" => t!("needs.git_ssh", who = who, target = ask.target).into_owned(),
            loomfox_core::approval::AccessKind::Git => t!("needs.sign_in_git", who = who).into_owned(),
            loomfox_core::approval::AccessKind::Macos => t!("needs.macos_out", who = who, folder = ask.problem, place = ask.place).into_owned(),
        };
    }
    if let Some(held) = &item.mail {
        return t!("needs.let_message", who = who, to = recipient_words(company, &held.to)).into_owned();
    }
    if loomfox_core::decided::starts_task(item) {
        let task = step_task(company, item).map(|(_, task)| task);
        let what = match task.and_then(|task| task.id.clone()) {
            Some(id) => id,
            None => format!("“{}”", short(&loomfox_core::decided::task_title(item), 60)),
        };
        return match worker_of(company, item) {
            Some(fox) => t!("needs.let_start", who = company.fox_name(&fox.id), what = what).into_owned(),
            None => t!("needs.let_start", who = who, what = what).into_owned(),
        };
    }
    match (item.kind, &item.hire) {
        (Kind::Hire, Some(hire)) => return t!("needs.let_hire", who = who, name = hire.name).into_owned(),
        (Kind::Browser, _) if item.browser.as_ref().is_some_and(|step| step.action == "signin") => {
            return t!("needs.sign_in", who = who).into_owned();
        },
        _ => {},
    }
    crate::shell::pages::approval_detail::heading(item).to_string()
}

/// "Sends to Reed in OPN-4": under an inline answer box.
fn sends_to(who: &str, task: Option<&str>) -> String {
    match task {
        Some(id) => t!("needs.sends_to_in", who = who, id = id),
        None => t!("needs.sends_to", who = who),
    }
    .into_owned()
}

fn short(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    format!("{}…", cut.trim_end())
}

/// The task that waits behind task `id`: those that list it as a dependency and aren't done.
pub(in crate::shell) fn behind_task(company: &CompanyView, id: &str) -> Option<String> {
    use loomfox_core::task::TaskStatus;
    let waiting: Vec<&TaskRow> = company
        .task_rows()
        .filter_map(|row| row.task.as_ref())
        .filter(|task| !matches!(task.status, TaskStatus::Done | TaskStatus::Discarded) && task.deps.iter().any(|dep| dep.eq_ignore_ascii_case(id)))
        .collect();
    let first = waiting.first()?;
    let name = first.id.clone().unwrap_or_else(|| first.key.clone());
    Some(if waiting.len() > 1 {
        t!("needs.behind_task_more", name = name, title = first.title, more = waiting.len() - 1, id = id).into_owned()
    } else {
        t!("needs.behind_task", name = name, title = first.title, id = id).into_owned()
    })
}

/// The steps of the plan an approval belongs to that wait behind it.
fn behind_steps(company: &CompanyView, item: &Approval, now: u64) -> Option<String> {
    let step = item.step?;
    let later: Vec<u32> = loomfox_core::approval::plan_steps(&company.home.approvals, item)
        .into_iter()
        .filter(|other| other.step.is_some_and(|at| at > step) && other.waiting(now))
        .filter_map(|other| other.step)
        .collect();
    match later.len() {
        0 => None,
        1 => Some(t!("needs.behind_step", step = later[0]).into_owned()),
        _ => Some(t!("needs.behind_steps", count = later.len()).into_owned()),
    }
}

/// A fixed button.
fn btn(label: impl Into<String>, act: Act) -> Btn {
    Btn { label: label.into(), act }
}

/// "Nadia, Reed and Theo": the bots waiting on a folder request.
fn waiting_names(company: &CompanyView, ask: &loomfox_core::approval::AccessRequest) -> String {
    let names: Vec<String> = ask.waiters().into_iter().map(|waiter| company.fox_name(&waiter.fox)).collect();
    loomfox_core::approval::join_names(&names)
}

/// The row of an approval or access request.
fn approval_row(company: &CompanyView, item: &Approval, parts: NeedParts, now: u64) -> Row {
    let access = item.access.as_ref().filter(|_| item.kind == Kind::Access);
    let who_id = access.map(|ask| ask.fox.clone()).unwrap_or_else(|| item.requested_by.clone());
    // `need_parts` names them by the shared rule (`fox_name`), never by a bot's own profile.
    let who = parts.who.clone();
    let portrait = company.profile(&who_id).and_then(|fox| fox.portrait.clone()).or(parts.portrait.clone());
    let asked_at = loomfox_core::time::parse_rfc3339(&item.created);
    let ask = plain_ask(company, item);
    let linked = step_task(company, item);
    // The bot's task a folder request holds up: its own, else the one it is doing.
    let doing = access.and_then(|ask| {
        ask.task
            .as_deref()
            .and_then(|key| task_named(company, key))
            .or_else(|| {
                company
                    .task_rows()
                    .filter(|row| row.fox.as_deref() == Some(ask.fox.as_str()))
                    .filter_map(|row| row.task.as_ref())
                    .find(|task| task.status == loomfox_core::task::TaskStatus::Doing)
            })
    });
    let task = linked.as_ref().map(|(_, task)| *task).or(doing);
    // Several bots wait on one folder request: their words are plural.
    let many = access.is_some_and(|ask| !ask.also.is_empty());
    let assignee = worker_of(company, item).map(|fox| company.fox_name(&fox.id));
    let (kind, detail, held) = match access {
        Some(ask) => (
            t!("needs.access").into_owned(),
            t!("needs.agent_asked", agent = ask.agent, verb = access_verb(ask)).into_owned(),
            if many { t!("needs.many_held", who = who).into_owned() } else { t!("needs.next_step_held", who = who).into_owned() },
        ),
        None => (
            t!("needs.whose_approval", who = who).into_owned(),
            task.map(|task| task.title.clone()).unwrap_or_else(|| item.summary.clone()),
            match (&assignee, &item.hire, &item.mail) {
                _ if item.can_retry() => t!("needs.head_unfinished", who = who).into_owned(),
                (Some(name), _, _) if loomfox_core::decided::starts_task(item) => t!("needs.run_held", who = name).into_owned(),
                (_, Some(hire), _) => t!("needs.cant_join", name = hire.name).into_owned(),
                (_, _, Some(_)) => t!("needs.message_held").into_owned(),
                _ => t!("needs.request_held", who = who).into_owned(),
            },
        ),
    };
    let task_id = task.and_then(|task| task.id.clone().or_else(|| Some(task.key.clone())));
    let wait = asked_at.map(|at| crate::i18n::age(now.saturating_sub(at))).unwrap_or_default();
    let command = access.is_some_and(|ask| ask.kind == loomfox_core::approval::AccessKind::Command);
    // Your answer stopped short: its page says how far it got, and has Try again.
    let unfinished = item.can_retry();
    let (primary, secondary) = if unfinished {
        (btn(t!("needs.open"), Act::Do(NeedAction::ReadFirst(item.n))), None)
    } else if command && crate::shell::templates::companies::command_to_read(item) {
        (btn(t!("needs.read_first"), Act::Do(NeedAction::ReadFirst(item.n))), Some(btn(t!("needs.deny"), Act::Decide(item.n, Status::Declined))))
    } else if command {
        (btn(t!("needs.allow_once"), Act::Decide(item.n, Status::Approved)), Some(btn(t!("needs.deny"), Act::Decide(item.n, Status::Declined))))
    } else if crate::shell::pages::access_blockers::blocker_ask(item).is_some() {
        (btn(t!("needs.fix"), Act::Do(NeedAction::ReadFirst(item.n))), Some(btn(t!("needs.not_now"), Act::Decide(item.n, Status::Declined))))
    } else if item.kind == Kind::Access {
        (btn(t!("needs.allow"), Act::Decide(item.n, Status::Approved)), Some(btn(t!("needs.not_now"), Act::Decide(item.n, Status::Declined))))
    } else {
        (btn(parts.action, Act::Decide(item.n, Status::Approved)), Some(btn(t!("needs.decline"), Act::Decide(item.n, Status::Declined))))
    };
    let head = match access {
        _ if unfinished => t!("needs.head_unfinished", who = who).into_owned(),
        Some(_) if many => t!("needs.head_access_many", who = who).into_owned(),
        Some(_) => t!("needs.head_access", who = who).into_owned(),
        None if item.kind == Kind::Decision && !loomfox_core::decided::starts_task(item) && item.mail.is_none() => t!("needs.head_asks", who = who).into_owned(),
        None => approval_phrase(item, &who),
    };
    let body = if let Some(line) = crate::shell::pages::approval_detail::carried_line(item, &|handle| crate::shell::pages::approval_detail::mailbox_owner(company, handle)).filter(|_| unfinished) {
        line
    } else if !item.summary.trim().is_empty() {
        item.summary.trim().to_string()
    } else if let Some(ask) = access {
        ask.why.clone()
    } else {
        item.on_approval.lines().next().unwrap_or_default().trim().to_string()
    };
    // The text as it was filed, when the ask above is not it: a held message quotes its subject.
    let quote = match &item.mail {
        Some(held) => Some((
            t!("needs.whose_message", who = name_of(company, &item.requested_by), to = held.to.trim()).into_owned(),
            if held.subject.trim().is_empty() { held.body.trim().to_string() } else { held.subject.trim().to_string() },
        )),
        None if item.title.trim() != ask && access.is_none() && !loomfox_core::decided::starts_task(item) => Some((t!("needs.as_written", who = who).into_owned(), item.title.trim().to_string())),
        None => None,
    };
    let card = match access {
        Some(ask) if !ask.also.is_empty() => Card::Access {
            what: access_title(ask),
            who: waiting_names(company, ask),
            who_id: ask.fox.clone(),
            scope: t!("needs.folder_scope").into_owned(),
        },
        Some(ask) => Card::Access {
            what: access_title(ask),
            who: format!(
                "{}{} · {}{}",
                who,
                company.profile(&ask.fox).and_then(|fox| fox.role.clone()).map(|role| format!(" · {}", crate::shell::organisms::workflow_chat::role_label(&role))).unwrap_or_default(),
                ask.agent,
                filed_by(company, item, ask).map(|filer| format!(" · {filer}")).unwrap_or_default()
            ),
            who_id: ask.fox.clone(),
            scope: match ask.kind {
                loomfox_core::approval::AccessKind::FolderTrust => t!("needs.folder_scope").into_owned(),
                _ => ask.target.clone(),
            },
        },
        None => match task {
            Some(task) => Card::Task {
                id: task.id.clone(),
                title: task.title.clone(),
                bot: assignee.clone().and_then(|_| worker_of(company, item).map(|fox| fox.id.clone())),
                project: linked.as_ref().and_then(|(project, _)| company.projects.iter().find(|each| each.id == *project).map(|each| each.name.clone())),
                step: item.step.map(|step| (step, loomfox_core::approval::plan_steps(&company.home.approvals, item).len())),
            },
            None => Card::None,
        },
    };
    let held_now = Some(match (access, &assignee) {
        (Some(_), _) if many => t!("needs.held_each", who = who).into_owned(),
        (Some(_), _) => match task {
            Some(task) => t!("needs.next_step_in", who = who, id = task.id.clone().unwrap_or_else(|| task.key.clone()), title = task.title).into_owned(),
            None => t!("needs.next_step", who = who).into_owned(),
        },
        (None, Some(name)) if loomfox_core::decided::starts_task(item) => t!("needs.run_idle", who = name).into_owned(),
        _ if unfinished => t!("needs.unfinished_held").into_owned() + ".",
        _ => held.clone() + ".",
    });
    let behind = match (access, task_id.as_deref()) {
        (Some(_), id) => Some((
            t!("needs.if_you_wait").into(),
            match (id.and_then(|id| behind_task(company, id)), many) {
                (Some(line), true) => t!("needs.wait_but_many", who = who, line = line).into_owned(),
                (Some(line), false) => t!("needs.wait_but", who = who, line = line).into_owned(),
                (None, true) => t!("needs.wait_free_many", who = who).into_owned(),
                (None, false) => t!("needs.wait_free", who = who).into_owned(),
            },
        )),
        (None, id) => id.and_then(|id| behind_task(company, id)).or_else(|| behind_steps(company, item, now)).map(|line| (t!("needs.behind_it").into(), line)),
    };
    Row {
        id: ItemId::Approval(item.n),
        key: Need::Approval(item).key(),
        group: Group::Waiting,
        who_id: Some(who_id),
        who,
        portrait,
        ask,
        kind,
        task_id,
        detail,
        held: Some(held),
        wait,
        asked_at,
        snippet: None,
        primary,
        secondary,
        inline: None,
        page: parts.open,
        open: parts.act,
        head,
        body,
        quote,
        card,
        held_now,
        behind,
        page_label: if access.is_some() { t!("needs.open_access_page").into() } else { t!("needs.open_approval_page").into() },
        approval: Some(item.kind),
        terminal: None,
    }
}

fn approval_phrase(item: &Approval, who: &str) -> String {
    match item.kind {
        Kind::Hire => t!("needs.head_hire", who = who),
        Kind::Publish => t!("needs.head_post", who = who),
        _ => t!("needs.head_approve", who = who),
    }
    .into_owned()
}

fn access_verb(ask: &loomfox_core::approval::AccessRequest) -> String {
    use loomfox_core::approval::AccessKind;
    match ask.kind {
        AccessKind::FolderTrust => t!("needs.verb_folder").into_owned(),
        AccessKind::Command => t!("needs.verb_run", target = loomfox_core::approval::command::first_line(&ask.target)).into_owned(),
        AccessKind::Git if ask.problem == "certificate" => t!("needs.verb_git_cert", target = ask.target).into_owned(),
        AccessKind::Git => t!("needs.verb_git").into_owned(),
        AccessKind::Macos => t!("needs.verb_macos", folder = ask.problem).into_owned(),
    }
}

fn access_title(ask: &loomfox_core::approval::AccessRequest) -> String {
    use loomfox_core::approval::AccessKind;
    let place = if ask.place.is_empty() { ask.target.clone() } else { ask.place.clone() };
    match ask.kind {
        AccessKind::FolderTrust => t!("needs.title_folder", place = place).into_owned(),
        AccessKind::Command => t!("needs.title_run", target = loomfox_core::approval::command::first_line(&ask.target)).into_owned(),
        AccessKind::Git if ask.problem == "certificate" => t!("needs.title_git_cert", target = ask.target).into_owned(),
        AccessKind::Git => t!("needs.title_git", target = ask.target).into_owned(),
        AccessKind::Macos => t!("needs.title_macos", folder = ask.problem).into_owned(),
    }
}

/// The row of a session that asks you something.
fn run_row(company: &CompanyView, run: &RunView, parts: NeedParts, now: u64) -> Row {
    use loomfox_core::task_state::TaskState;
    let who_id = run.fox.clone();
    let who = who_id.as_deref().map(|id| name_of(company, id)).unwrap_or_else(|| run.agent.clone());
    let asked = match &run.state {
        TaskState::NeedsYou { question, .. } => question.clone(),
        _ => String::new(),
    };
    let since = match &run.state {
        TaskState::NeedsYou { since, .. } => *since,
        _ => run.last,
    };
    let replies = crate::shell::pages::task_page::quick_replies(&asked);
    let ask = match (&replies, asked.trim().is_empty()) {
        (Some((plain, _)), _) => plain.to_string(),
        (None, false) => crate::shell::organisms::markdown::plain_line(&asked),
        (None, true) => run_need_title(run, &who, now),
    };
    let task = run.task_key.as_deref().and_then(|key| task_named(company, key)).or_else(|| run.task.as_deref().and_then(|name| task_named(company, name)));
    let task_id = task.and_then(|task| task.id.clone().or_else(|| Some(task.key.clone())));
    let answerable = run.task_key.is_some() && (parts.action.as_ref() == t!("needs.answer") || parts.action.as_ref() == t!("needs.reply")) && matches!(run.state, TaskState::NeedsYou { .. });
    let options: Vec<String> = replies.map(|(_, options)| options.into_iter().map(str::to_string).collect()).unwrap_or_default();
    let (primary, secondary, inline) = if answerable {
        (
            btn(t!("needs.answer"), Act::Answer),
            Some(btn(t!("needs.let_choose", who = who), Act::Choose)),
            Some(Inline {
                target: Target::Run(run.file.clone()),
                options,
                sends: sends_to(&who, task_id.as_deref()),
            }),
        )
    } else {
        (btn(parts.action, Act::Do(parts.act.clone())), None, None)
    };
    let behind = task_id.as_deref().and_then(|id| behind_task(company, id)).map(|line| (t!("needs.behind_it").into(), line));
    Row {
        id: ItemId::Run(run.file.clone()),
        key: Need::Question(run).key(),
        group: Group::Waiting,
        who_id,
        who: who.clone(),
        portrait: parts.portrait.clone(),
        ask: ask.clone(),
        kind: t!("needs.whose_question", who = who).into_owned(),
        task_id: task_id.clone(),
        detail: task.map(|task| task.title.clone()).unwrap_or_default(),
        held: Some(t!("needs.run_paused", who = who).into_owned()),
        wait: crate::i18n::age(now.saturating_sub(since)),
        asked_at: Some(since),
        snippet: None,
        primary,
        secondary,
        inline,
        page: parts.open,
        open: parts.act,
        head: t!("needs.head_asks", who = who).into_owned(),
        body: String::new(),
        quote: None,
        card: Card::None,
        held_now: Some(match &task_id {
            Some(id) => t!("needs.run_on", who = who, id = id).into_owned(),
            None => t!("needs.whose_run", who = who).into_owned(),
        }),
        behind,
        page_label: t!("needs.open_task_page").into(),
        approval: None,
        terminal: None,
    }
}

/// The row of a message to you: a question holds the bot's run; anything else is a reply to read.
fn mail_row(company: &CompanyView, mail: &Mail, parts: NeedParts, now: u64) -> Row {
    let who = mail_sender(mail);
    let bot = Shell::mail_bot(company, mail);
    let who_id = bot.map(|fox| fox.id.clone());
    let portrait = bot.and_then(|fox| fox.portrait.clone());
    let at = loomfox_core::time::parse_rfc3339(&mail.at);
    let wait = at.map(|at| crate::i18n::age(now.saturating_sub(at))).unwrap_or_default();
    let holds = mail.kind == MailKind::Question;
    let ask = mail_about(mail);
    let task = mail.task.as_deref().and_then(|name| task_named(company, name));
    let task_id = mail.task.clone();
    let (primary, secondary, inline) = (
        btn(if holds { t!("needs.answer") } else { t!("needs.reply") }, Act::Answer),
        Some(if holds { btn(t!("needs.let_choose", who = who), Act::Choose) } else { btn(t!("needs.mark_read"), Act::MarkRead(mail.clone())) }),
        Some(Inline {
            target: Target::Mail(mail.id.clone()),
            options: Vec::new(),
            sends: sends_to(&who, task_id.as_deref()),
        }),
    );
    Row {
        id: ItemId::Mail(mail.id.clone()),
        key: Need::Mail(mail).key(),
        group: if holds { Group::Waiting } else { Group::Replies },
        who_id,
        who: who.clone(),
        portrait,
        ask,
        kind: if holds { t!("needs.whose_question", who = who).into_owned() } else { t!("needs.whose_reply", who = who).into_owned() },
        task_id,
        detail: task.map(|task| task.title.clone()).unwrap_or_default(),
        held: holds.then(|| t!("needs.run_paused", who = who).into_owned()),
        wait,
        asked_at: at,
        snippet: Some(mail_excerpt(&mail.body)),
        primary,
        secondary,
        inline,
        page: parts.open,
        open: parts.act,
        head: if holds { t!("needs.head_asks", who = who).into_owned() } else { t!("needs.head_wrote", who = who).into_owned() },
        body: String::new(),
        quote: None,
        card: Card::Said { text: mail.body.trim().to_string() },
        held_now: holds.then(|| t!("needs.whose_run", who = who).into_owned()),
        behind: None,
        page_label: t!("needs.open_reply_page").into(),
        approval: None,
        terminal: None,
    }
}

/// Memory clashes, budgets and failed setups: the rows the old inbox listed, in the new frame.
fn other_row(need: &Need, parts: NeedParts) -> Row {
    Row {
        id: need.id(),
        key: need.key(),
        group: Group::Waiting,
        who_id: None,
        who: parts.who.clone(),
        portrait: parts.portrait.clone(),
        ask: parts.title.clone(),
        kind: match need {
            Need::Budget(_) => t!("needs.kind_budget").into_owned(),
            Need::Memory(_) => t!("needs.kind_memory").into_owned(),
            Need::Cloud(loomfox_core::cloud_computer::Alert::Cap) => t!("needs.kind_cap").into_owned(),
            Need::Cloud(loomfox_core::cloud_computer::Alert::Payment) => t!("needs.kind_payment").into_owned(),
            _ => t!("co.setup").into_owned(),
        },
        task_id: None,
        detail: parts.line.clone(),
        held: None,
        wait: String::new(),
        asked_at: None,
        snippet: None,
        primary: btn(parts.action, Act::Do(parts.act.clone())),
        secondary: None,
        inline: None,
        page: parts.open,
        open: parts.act,
        head: parts.who,
        body: parts.line,
        quote: None,
        card: Card::None,
        held_now: None,
        behind: None,
        page_label: t!("needs.open_it").into(),
        approval: None,
        terminal: None,
    }
}

/// A status word for a status's or a status verb's name: "Done", "To do".
fn status_word(name: &str) -> String {
    match name {
        "todo" => t!("act.status_todo"),
        "doing" | "started" => t!("act.status_doing"),
        "review" => t!("act.status_review"),
        "done" => t!("act.status_done"),
        "discarded" => t!("act.status_discarded"),
        other => return other.to_string(),
    }
    .into_owned()
}

/// The task a move from the command line is about, from the company's loaded records: the
/// worktree row (its bot) and the task. None when its record doesn't have the line's title and
/// bot: such a move isn't asked about at all.
pub(in crate::shell) fn terminal_task<'a>(company: &'a CompanyView, event: &loomfox_core::activity::Event) -> Option<(&'a crate::data::WorktreeRow, &'a TaskRow)> {
    let id = event.task.as_deref()?;
    company
        .task_rows()
        .find_map(|row| row.task.as_ref().filter(|task| task.id.as_deref() == Some(id)).map(|task| (row, task)))
        .filter(|(row, task)| event.title.as_deref() == Some(task.title.as_str()) && event.fox == row.fox)
}

/// What a move shows, every part from the task's record and escaped by the shared rule: its
/// short id, title, bot (name and portrait), the status it left → the one it reached, and when.
/// An ask from the command line shows what it comes to (`ask`), read from the records it names.
#[derive(Clone, PartialEq)]
pub(in crate::shell) struct TerminalMove {
    pub event: loomfox_core::activity::Event,
    pub id: String,
    pub title: String,
    pub bot: Option<(String, Option<PathBuf>)>,
    pub moved: String,
    pub to: String,
    pub at: Option<u64>,
    pub ask: Option<AskWords>,
}

/// An ask from the command line in words, every part escaped by the shared rule: its one-line
/// question, the facts under it (kind and who asked, from → to, the folder it reaches, what is
/// known of an answer cut short) and the text it carries in full (an approval's, a soul, a note).
#[derive(Clone, PartialEq)]
pub(in crate::shell) struct AskWords {
    pub shown: loomfox_core::activity::AskShown,
    pub question: String,
    pub facts: Vec<String>,
    pub body: String,
}

/// A bot's name for `id` (you for GOD), as the company's records have it; an id they don't
/// have reads as an unknown bot, never as itself.
fn who_words(company: &CompanyView, id: &str) -> String {
    let shown = loomfox_core::visible::escaped;
    match id {
        GOD => t!("common.you").into_owned(),
        loomfox_core::approval::YOU_FROM_TERMINAL => t!("common.you_from_terminal").into_owned(),
        "" => t!("needs.ask_no_one").into_owned(),
        id => shown(&company.fox_name(id)),
    }
}

/// "filed by Mira": who filed an access request, when that is not the bot it lets in (another
/// bot's post may have called it). None when the bot asked for itself.
pub(in crate::shell) fn filed_by(company: &CompanyView, item: &Approval, ask: &loomfox_core::approval::AccessRequest) -> Option<String> {
    (item.requested_by != ask.fox).then(|| t!("co.filed_by", who = name_of(company, &item.requested_by)).into_owned())
}

impl AskWords {
    fn of(company: &CompanyView, ask: &loomfox_core::activity::AskShown) -> Self {
        let shown = loomfox_core::visible::escaped;
        let target = shown(&ask.target);
        // A bot act names the bot by its id, as Loomfox recorded it, never by its own words.
        let bot = shown(&company.fox_name(&ask.id));
        let n = shown(&ask.id);
        let money = |cents: &str| cents.parse::<u64>().map(|cents| format!("${}.{:02}", cents / 100, cents % 100)).unwrap_or_else(|_| t!("needs.ask_no_budget").into_owned());
        let after = ask.after.as_deref().unwrap_or_default();
        let before = ask.before.as_deref().unwrap_or_default();
        let question = match ask.act {
            "decide" => match after {
                "approved" => t!("needs.ask_approve", n = n, title = target),
                "changes_requested" => t!("needs.ask_changes", n = n, title = target),
                _ => t!("needs.ask_decline", n = n, title = target),
            },
            "retry" => t!("needs.ask_retry", n = n, title = target),
            "snooze" => t!("needs.ask_snooze", n = n, title = target, until = shown(after)),
            "trust_repo" => t!("needs.ask_trust_repo", project = target),
            "land_on_main" if after == "true" => t!("needs.ask_land_on", project = target),
            "land_on_main" => t!("needs.ask_land_off", project = target),
            "reports_to" => t!("needs.ask_reports_to", bot = bot, to = who_words(company, after)),
            "budget" => t!("needs.ask_budget", bot = bot, usd = money(after)),
            "soul" if ask.body.trim().is_empty() => t!("needs.ask_soul_remove", bot = bot),
            "soul" => t!("needs.ask_soul", bot = bot),
            _ => t!("needs.ask_grant_folders", bot = bot),
        }
        .into_owned();
        let mut facts = Vec::new();
        if let (Some(kind), Some(asker)) = (ask.kind, ask.asker.as_deref()) {
            let who = match asker {
                loomfox_core::channel::UNVERIFIED => loomfox_core::channel::UNVERIFIED_NAME.to_string(),
                asker => who_words(company, asker),
            };
            facts.push(t!("appr.kind_from", kind = crate::shell::pages::approval_detail::kind_word(kind), who = who).into_owned());
        }
        if let Some(place) = ask.place.as_deref() {
            facts.push(t!("needs.ask_place", place = shown(place)).into_owned());
        }
        match ask.act {
            "reports_to" => facts.push(t!("needs.ask_from_to", from = who_words(company, before), to = who_words(company, after)).into_owned()),
            "budget" => facts.push(t!("needs.ask_from_to", from = money(before), to = money(after)).into_owned()),
            "grant_folders" if before == "true" => facts.push(t!("needs.ask_has_folders").into_owned()),
            _ => {},
        }
        if let Some(warning) = &ask.warning {
            facts.push(shown(warning));
        }
        if !ask.files.is_empty() {
            facts.push(t!("needs.ask_files", files = ask.files.iter().map(|file| shown(file)).collect::<Vec<_>>().join(", ")).into_owned());
        }
        // An approval's text, then your note; a soul alone.
        let body = match (ask.act, ask.before.as_deref()) {
            ("decide", Some(note)) if !note.is_empty() => format!("{}\n\n{}", ask.body, t!("needs.ask_note", note = note)),
            _ => ask.body.clone(),
        };
        Self { shown: ask.clone(), question, facts, body: body.lines().map(shown).collect::<Vec<_>>().join("\n") }
    }
}

impl TerminalMove {
    pub(in crate::shell) fn of(company: &CompanyView, event: &loomfox_core::activity::Event) -> Option<Self> {
        if event.ask.is_some() {
            let ask = company.home.terminal_asks.get(event.mv.as_deref()?)?;
            let words = AskWords::of(company, ask);
            return Some(Self {
                event: event.clone(),
                id: String::new(),
                title: words.question.clone(),
                bot: None,
                moved: String::new(),
                to: String::new(),
                at: loomfox_core::time::parse_rfc3339(&event.ts),
                ask: Some(words),
            });
        }
        let (row, task) = terminal_task(company, event)?;
        let shown = loomfox_core::visible::escaped;
        let bot = row.fox.as_deref().map(|fox| (shown(&company.fox_name(fox)), company.profile(fox).and_then(|profile| profile.portrait.clone())));
        Some(Self {
            event: event.clone(),
            id: shown(task.id.as_deref().unwrap_or_default()),
            title: shown(&task.title),
            bot,
            moved: format!("{} → {}", status_word(event.from.as_deref().unwrap_or_default()), status_word(&event.verb)),
            to: status_word(&event.verb),
            at: loomfox_core::time::parse_rfc3339(&event.ts),
            ask: None,
        })
    }

    /// "4m ago", or "just now".
    fn ago(&self, now: u64) -> String {
        match self.at {
            Some(at) if now.saturating_sub(at) >= 60 => t!("time.ago", age = loomfox_core::time::age(at, now)).into_owned(),
            _ => t!("time.just_now").into_owned(),
        }
    }
}

/// What a move from the command line asks, as `(title, line)`: "OPN-5 moved to Done from
/// Terminal. Was this you?", and its task, bot, statuses and when.
pub(in crate::shell) fn terminal_words(shown: &TerminalMove, now: u64) -> (String, String) {
    if let Some(ask) = &shown.ask {
        let mut line = ask.facts.first().cloned().unwrap_or_default();
        line = if line.is_empty() { shown.ago(now) } else { format!("{line} · {}", shown.ago(now)) };
        return (ask.question.clone(), line);
    }
    let title = t!("needs.terminal_one", task = shown.id, to = shown.to).into_owned();
    let mut line = t!("needs.terminal_move", task = shown.id, title = shown.title, from_to = shown.moved, when = shown.ago(now)).into_owned();
    if let Some((bot, _)) = &shown.bot {
        line = format!("{line} · {bot}");
    }
    (title, line)
}

/// The move in full, as plain text (never Markdown): its task and bot, from → to and when, then
/// why Loomfox asks.
fn terminal_card(shown: &TerminalMove, now: u64, theme: &Theme) -> AnyElement {
    let when = match shown.at {
        Some(at) => format!("{} · {}", clock(at, now), shown.ago(now)),
        None => String::new(),
    };
    if let Some(ask) = &shown.ask {
        return ask_card(ask, when, theme);
    }
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .max_w(px(620.0))
        .child(probed_wide(
            "ny-pv-move",
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .text_size(px(14.0))
                        .line_height(px(21.0))
                        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(shown.id.clone()))
                        .child(div().flex_1().min_w_0().child(shown.title.clone())),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(12.5))
                        .text_color(theme.muted_foreground)
                        .child(div().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(shown.moved.clone()))
                        .child(when)
                        .when_some(shown.bot.clone(), |this, (name, portrait)| {
                            this.child("·").child(fox_badge(&name, portrait.as_ref(), 16.0)).child(name)
                        }),
                ),
        ))
        .child(div().pt(px(4.0)).text_size(px(13.0)).line_height(px(20.0)).text_color(theme.muted_foreground).child(t!("needs.terminal_why").into_owned()))
        .into_any_element()
}

/// An ask from the command line in full, as plain text (never Markdown): the facts, the text it
/// carries, when, then why Loomfox asks.
fn ask_card(ask: &AskWords, when: String, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .max_w(px(620.0))
        .child(probed_wide(
            "ny-pv-ask",
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme.border)
                .children(ask.facts.iter().map(|fact| div().text_size(px(13.5)).line_height(px(20.0)).text_color(theme.foreground).child(fact.clone())))
                .when(!ask.body.is_empty(), |this| {
                    this.child(div().pt(px(4.0)).text_size(px(13.5)).line_height(px(21.0)).text_color(theme.foreground).whitespace_normal().children(ask.body.lines().map(|line| div().min_h(px(21.0)).child(line.to_string()))))
                })
                .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(when)),
        ))
        .child(div().pt(px(4.0)).text_size(px(13.0)).line_height(px(20.0)).text_color(theme.muted_foreground).child(t!("needs.ask_why").into_owned()))
        .into_any_element()
}

/// A move from the command line, one item each. The row only opens (selects) it; Yes and Not
/// me are in `terminal`, which only the wide window's detail draws, beside the move in full.
fn terminal_row(company: &CompanyView, need: &Need, event: &loomfox_core::activity::Event, parts: NeedParts, now: u64) -> Option<Row> {
    let shown = TerminalMove::of(company, event)?;
    let asked_at = shown.at;
    let open = NeedAction::OpenTerminal(event.mv.clone().unwrap_or_default());
    Some(Row {
        id: need.id(),
        key: need.key(),
        group: Group::Waiting,
        who_id: Some(GOD.to_string()),
        who: parts.who.clone(),
        portrait: None,
        ask: parts.title.clone(),
        kind: t!("needs.kind_terminal").into_owned(),
        // The line names the task already.
        task_id: None,
        detail: parts.line.clone(),
        held: None,
        wait: asked_at.map(|at| loomfox_core::time::age(at, now)).unwrap_or_default(),
        asked_at,
        snippet: None,
        primary: btn(t!("needs.open"), Act::Do(open.clone())),
        secondary: None,
        inline: None,
        page: parts.open,
        open,
        head: t!("needs.kind_terminal").into_owned(),
        // The move is drawn from `terminal` as plain text, never as Markdown.
        body: String::new(),
        quote: None,
        card: Card::None,
        held_now: None,
        behind: None,
        page_label: t!("needs.open_it").into(),
        approval: None,
        terminal: Some(TerminalAnswer {
            yes: btn(if shown.ask.is_some() { t!("needs.ask_yes") } else { t!("needs.terminal_yes_one") }, Act::Do(NeedAction::ConfirmTerminal(event.clone()))),
            no: btn(t!("needs.terminal_no"), Act::Do(NeedAction::DeclineTerminal(event.clone()))),
            shown,
        }),
    })
}

/// The rows of everything waiting on you: "Waiting on you" first, oldest first (what has no
/// time last), then "Replies to read", newest first. `parts` gives the buttons and page the
/// old rows had, which this keeps for what has no row of its own.
pub(in crate::shell) fn rows(company: &CompanyView, needs: &[Need], now: u64, parts: &dyn Fn(&Need) -> NeedParts) -> Vec<Row> {
    let mut rows: Vec<Row> = needs
        .iter()
        .filter_map(|need| match need {
            Need::Approval(item) => Some(approval_row(company, item, parts(need), now)),
            Need::Question(run) => Some(run_row(company, run, parts(need), now)),
            Need::Mail(mail) => Some(mail_row(company, mail, parts(need), now)),
            Need::Terminal(event) => terminal_row(company, need, event, parts(need), now),
            _ => Some(other_row(need, parts(need))),
        })
        .collect();
    // Stable: the list's own order breaks ties.
    rows.sort_by_key(|row| match row.group {
        Group::Waiting => (0, row.asked_at.unwrap_or(u64::MAX)),
        Group::Replies => (1, u64::MAX - row.asked_at.unwrap_or(0)),
    });
    rows
}

/// The item that is selected: the one chosen, else the row now where it was (when it was
/// answered or decided), else the first.
pub(in crate::shell) fn resolve(rows: &[Row], selected: Option<&ItemId>, at: usize) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    selected.and_then(|id| rows.iter().position(|row| row.id == *id)).or(Some(at.min(rows.len() - 1)))
}

/// What a key does on Needs you.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum NyKey {
    Next,
    Prev,
    /// ↵: the full page.
    OpenPage,
    /// ⌘↵ (and ↵ in the answer box): the main action.
    Main,
    MarkRead,
    Pick(usize),
    /// R on an approval: Request changes, on its page.
    Changes,
    /// Esc in a box: back to the list's keys.
    Leave,
}

/// The key `keystroke` is. `typing`: a box has focus; `composing`: an IME is composing in it.
pub(in crate::shell) fn key_for(keystroke: &gpui::Keystroke, typing: bool, composing: bool) -> Option<NyKey> {
    if composing {
        return None;
    }
    let mods = &keystroke.modifiers;
    match keystroke.key.as_str() {
        "enter" if mods.platform => Some(NyKey::Main),
        "enter" if typing => crate::ui::input::sends_message(keystroke, false).then_some(NyKey::Main),
        "enter" if !mods.modified() => Some(NyKey::OpenPage),
        "escape" if typing => Some(NyKey::Leave),
        key if !typing && !mods.modified() => match key {
            "j" => Some(NyKey::Next),
            "k" => Some(NyKey::Prev),
            "e" => Some(NyKey::MarkRead),
            "r" => Some(NyKey::Changes),
            digit if digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit() && digit != "0" => Some(NyKey::Pick((digit.as_bytes()[0] - b'1') as usize)),
            _ => None,
        },
        _ => None,
    }
}

/// What a decision's button says while it is under way.
pub(in crate::shell) fn busy_label(kind: Option<Kind>) -> std::borrow::Cow<'static, str> {
    if kind == Some(Kind::Access) { t!("needs.allowing") } else { t!("needs.deciding") }
}

/// What History lists: what you decided and the replies you read, newest first.
pub(in crate::shell) enum Past<'a> {
    Decided(&'a Approval),
    Read(&'a Mail),
}

pub(in crate::shell) fn history(company: &CompanyView) -> Vec<(u64, Past<'_>)> {
    let mut out: Vec<(u64, Past)> = company
        .home
        .approvals
        .iter()
        .filter(|item| item.status.decided())
        .map(|item| (item.decided_at.as_deref().and_then(loomfox_core::time::parse_rfc3339).unwrap_or(0), Past::Decided(item)))
        .collect();
    out.extend(
        company
            .home
            .read_mail
            .iter()
            .filter(|mail| !crate::shell::pages::reply_page::answers_question(company, mail))
            .map(|mail| (loomfox_core::time::parse_rfc3339(&mail.at).unwrap_or(0), Past::Read(mail))),
    );
    out.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    out
}

/// What an answer says: the option picked, then the note.
pub(in crate::shell) fn answer_text(options: &[String], picked: Option<usize>, note: &str) -> String {
    let option = picked.and_then(|at| options.get(at)).map(String::as_str).unwrap_or_default();
    let note = note.trim();
    match (option.is_empty(), note.is_empty()) {
        (true, _) => note.to_string(),
        (false, true) => option.to_string(),
        (false, false) => format!("{option}\n{note}"),
    }
}

impl Shell {
    /// Yes (`yours`) or Not me on a move from the command line, as Needs you's detail showed
    /// it. Only this click answers, and only once the move has stood selected and unchanged for
    /// the settle delay ([`Self::ny_settle_terminal`]); then it is checked, now, against its
    /// line ([`loomfox_core::activity::confirm_terminal`]), and left as it is if that changed or
    /// was answered already.
    ///
    /// An ask from the command line is checked the same way, and its yes counts only while what
    /// it comes to, read again now, is what the detail showed ([`loomfox_core::activity::confirm_ask`]);
    /// then the app does it, as from its own buttons.
    pub(in crate::shell) fn answer_terminal(&mut self, event: &loomfox_core::activity::Event, yours: bool, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        let now_ms = crate::shell::pages::approval_detail::now_ms();
        let rows = self.ny_rows(cx);
        let shown = rows.iter().filter_map(|row| row.terminal.as_ref()).map(|terminal| terminal.shown.clone()).find(|shown| shown.event == *event);
        if shown.is_none() || self.co.ny.terminal_seen != shown {
            // Not the move the delay ran for, or it reads differently now: it starts again.
            self.ny_settle_terminal(cx);
            return;
        }
        let Some(shown) = shown else { return };
        if !self.co.nyd.decisions.ready(now_ms) {
            return;
        }
        let now = loomfox_core::time::now_secs();
        let answered = match (&shown.ask, yours) {
            (Some(ask), true) => loomfox_core::activity::confirm_ask(&company, event, &ask.shown, now).map(Some),
            (None, true) => loomfox_core::activity::confirm_terminal(&company, event, now).map(|()| None),
            (_, false) => loomfox_core::activity::decline_terminal(&company, event, now).map(|()| None),
        };
        // The move that takes its place waits the delay too.
        self.co.nyd.decisions.settle(now_ms);
        self.co.ny.notice = match &answered {
            Err(_) if shown.ask.is_some() => Some(t!("needs.ask_changed").into_owned()),
            Err(_) => Some(t!("needs.terminal_changed").into_owned()),
            Ok(_) => None,
        };
        if let Ok(Some(confirmed)) = answered {
            self.do_terminal_ask(company, confirmed, cx);
        }
        self.reload(cx);
        cx.notify();
    }

    /// Does what an ask from the command line asked, once you said yes to it: a decision on an
    /// approval through the app's own decision, as its buttons make it; anything else directly.
    fn do_terminal_ask(&mut self, company: PathBuf, confirmed: loomfox_core::activity::Confirmed, cx: &mut Context<Self>) {
        use loomfox_core::activity::TerminalAct;
        let failed = |why: String| t!("needs.ask_failed", why = why).into_owned();
        match &confirmed.act {
            // On the approval as it was checked against the card (never read again): folder
            // requests and other grants are never asked here (`TerminalAct::shown`), so this is
            // the app's own decision as its buttons make it.
            TerminalAct::Decide { n, status, note, .. } => match &confirmed.approval {
                Some(item) if item.n == *n && !loomfox_core::activity::asked_on_its_page(item) => {
                    self.decide_verified(company, item, *status, note.as_deref(), cx);
                },
                _ => self.co.ny.notice = Some(t!("needs.ask_changed").into_owned()),
            },
            TerminalAct::Retry { n } => match confirmed.approval.clone() {
                Some(item) if item.n == *n => self.retry_item(company, item, cx),
                _ => self.co.ny.notice = Some(t!("needs.ask_changed").into_owned()),
            },
            act => {
                if let Err(why) = act.apply(&company, &confirmed.shown) {
                    self.co.ny.notice = Some(failed(why));
                }
            },
        }
    }

    /// Restarts the settle delay when the selected item is a move from the command line it
    /// hasn't run for: newly selected, or its line changed. Runs on every selection and every
    /// read shown while Needs you is open.
    pub(in crate::shell) fn ny_settle_terminal(&mut self, cx: &mut Context<Self>) {
        let rows = self.ny_rows(cx);
        let shown = self.ny_selected_ix(&rows).and_then(|ix| rows[ix].terminal.as_ref()).map(|terminal| terminal.shown.clone());
        if shown != self.co.ny.terminal_seen {
            if shown.is_some() {
                self.co.nyd.decisions.settle(crate::shell::pages::approval_detail::now_ms());
            }
            self.co.ny.terminal_seen = shown;
        }
    }

    /// Everything waiting on you as rows.
    fn ny_rows(&self, cx: &gpui::App) -> Vec<Row> {
        let Some(company) = self.current_company() else { return Vec::new() };
        let now = loomfox_core::time::now_secs();
        let needs = self.all_needs(company, now, cx);
        let filter = self.co.ny.filter;
        rows(company, &needs, now, &|need| self.need_parts(company, need, now)).into_iter().filter(|row| filter.keeps(row)).collect()
    }

    fn ny_selected_ix(&self, rows: &[Row]) -> Option<usize> {
        resolve(rows, self.co.ny.selected.as_ref(), self.co.ny.at)
    }

    /// Keeps a selection, and the boxes the selected item needs, as the list changes.
    pub(in crate::shell) fn ny_sync(&mut self, cx: &mut Context<Self>) {
        let rows = self.ny_rows(cx);
        let Some(ix) = self.ny_selected_ix(&rows) else {
            self.co.ny.selected = None;
            return;
        };
        let row = &rows[ix];
        if self.co.ny.selected.as_ref() != Some(&row.id) {
            self.co.ny.picked = None;
            self.co.ny.notice = None;
        }
        self.co.ny.selected = Some(row.id.clone());
        self.co.ny.at = ix;
        if let ItemId::Approval(n) = row.id
            && self.co.nyd.note.as_ref().is_none_or(|(at, _)| *at != n)
        {
            // The approval's own note, as its page has; its focus stays on this page.
            self.open_approval_detail(n, cx);
            self.co.nyd.focus_next.set(false);
        }
        if row.inline.is_some() && self.co.ny.input.borrow().as_ref().is_none_or(|(at, _)| *at != row.id) {
            let placeholder = if row.inline.as_ref().is_some_and(|inline| !inline.options.is_empty()) { t!("needs.add_note") } else { t!("needs.write_answer") };
            let input = cx.new(|cx| TextInput::new(cx).multi_line(3).bare().placeholder(placeholder));
            *self.co.ny.input.borrow_mut() = Some((row.id.clone(), input));
        }
        self.ny_settle_terminal(cx);
    }

    /// Open on a move from the command line (the row, ⌘↵, Home, a toast or a banner): Needs
    /// you with it selected. It answers nothing.
    pub(in crate::shell) fn ny_open_terminal(&mut self, mv: String, cx: &mut Context<Self>) {
        if self.co.page != Page::Inbox {
            self.go(Page::Inbox, cx);
        }
        self.co.ny.tab = NyTab::Open;
        if !matches!(self.co.ny.filter, NyFilter::All | NyFilter::Decisions) {
            self.co.ny.filter = NyFilter::All;
        }
        self.ny_select(ItemId::Terminal(mv), cx);
    }

    fn ny_select(&mut self, id: ItemId, cx: &mut Context<Self>) {
        self.co.ny.selected = Some(id);
        self.co.ny.picked = None;
        self.co.ny.notice = None;
        self.co.error = None;
        self.ny_sync(cx);
        cx.notify();
    }

    /// Selects row `row` (from 0), for the screenshot checks.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn ny_select_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let rows = self.ny_rows(cx);
        if let Some(found) = rows.get(row) {
            self.ny_select(found.id.clone(), cx);
        }
    }

    fn ny_move(&mut self, forward: bool, cx: &mut Context<Self>) {
        let rows = self.ny_rows(cx);
        let Some(at) = self.ny_selected_ix(&rows) else { return };
        let next = if forward { (at + 1).min(rows.len() - 1) } else { at.saturating_sub(1) };
        self.ny_select(rows[next].id.clone(), cx);
    }

    fn ny_typing(&self, window: &Window, cx: &gpui::App) -> (bool, bool) {
        let boxes: Vec<Entity<TextInput>> = self
            .co
            .ny
            .input
            .borrow()
            .iter()
            .map(|(_, input)| input.clone())
            .chain(self.co.nyd.note.iter().map(|(_, input)| input.clone()))
            .collect();
        let typing = boxes.iter().any(|input| input.read(cx).is_focused(window));
        let composing = boxes.iter().any(|input| input.read(cx).is_composing());
        (typing, composing)
    }

    fn ny_input_text(&self, cx: &gpui::App) -> String {
        self.co.ny.input.borrow().as_ref().map(|(_, input)| input.read(cx).text().to_string()).unwrap_or_default()
    }

    /// What a key does, for the keys test and the page: the key, with the box state read.
    fn ny_key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.co.ny.tab != NyTab::Open {
            return;
        }
        let (typing, composing) = self.ny_typing(window, cx);
        // Another box (or a terminal) has the keys: none of them is the list's.
        if !typing && crate::shell::molecules::attachments::typing(window) {
            return;
        }
        let Some(key) = key_for(&event.keystroke, typing, composing) else { return };
        self.ny_run_key(key, window, cx);
        cx.stop_propagation();
    }

    pub(in crate::shell) fn ny_run_key(&mut self, key: NyKey, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.ny_rows(cx);
        let Some(at) = self.ny_selected_ix(&rows) else { return };
        let row = rows[at].clone();
        match key {
            NyKey::Next => self.ny_move(true, cx),
            NyKey::Prev => self.ny_move(false, cx),
            NyKey::OpenPage => self.open_need(row.page.clone(), row.open.clone(), window, cx),
            // A decision moves the selection on: a second ⌘↵ too soon after it would decide the
            // request that took its place, unseen. Answers are sent as before.
            NyKey::Main if row.inline.is_none() && !self.co.nyd.decisions.ready(crate::shell::pages::approval_detail::now_ms()) => {},
            NyKey::Main => self.ny_main(&row, window, cx),
            NyKey::MarkRead => {
                if let (Group::Replies, Act::MarkRead(mail)) = (row.group, row.secondary.as_ref().map(|btn| btn.act.clone()).unwrap_or(Act::Answer)) {
                    self.ny_act(&row, Act::MarkRead(mail), window, cx);
                }
            },
            NyKey::Pick(n) => {
                if row.inline.as_ref().is_some_and(|inline| n < inline.options.len()) {
                    self.co.ny.picked = Some(n);
                    cx.notify();
                }
            },
            NyKey::Changes => {
                // Not on an answer that stopped short: it has only Open (no second button).
                if let (ItemId::Approval(n), Some(kind)) = (&row.id, row.approval)
                    && !matches!(kind, Kind::Browser | Kind::Access | Kind::Simulator)
                    && row.secondary.is_some()
                {
                    self.go(Page::Approval(*n), cx);
                    self.open_detail_changes(window, cx);
                }
            },
            NyKey::Leave => {
                if let Some(focus) = self.co.ny.focus.clone() {
                    window.focus(&focus, cx);
                }
                cx.notify();
            },
        }
    }

    /// ⌘↵: the item's main action.
    fn ny_main(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        match (&row.inline, &row.primary.act) {
            (Some(_), _) => self.ny_send(row, cx),
            (None, act) => self.ny_act(row, act.clone(), window, cx),
        }
    }

    /// Sends the answer written (and the option picked) to who asked.
    fn ny_send(&mut self, row: &Row, cx: &mut Context<Self>) {
        let Some(inline) = row.inline.clone() else { return };
        let text = answer_text(&inline.options, self.co.ny.picked, &self.ny_input_text(cx));
        if text.is_empty() {
            // Nothing to send yet: the cursor goes where the answer is written.
            self.co.ny.focus_input.set(true);
            cx.notify();
            return;
        }
        let input = self.co.ny.input.borrow().as_ref().map(|(_, input)| input.clone());
        match &inline.target {
            Target::Run(file) => match self.answer_session(file, &text) {
                Ok(notice) => {
                    self.co.error = None;
                    self.co.ny.notice = Some(notice);
                    if let Some(input) = input {
                        input.update(cx, |input, cx| input.prefill("", cx));
                    }
                },
                Err(error) => self.co.error = Some(error),
            },
            Target::Mail(id) => {
                let Some(input) = input else { return };
                input.update(cx, |input, cx| input.prefill(text.clone(), cx));
                // The reply page's own send: the composer it reads is this box for now.
                self.rp.input = Some((id.clone(), input.clone()));
                self.send_reply(id, cx);
                input.update(cx, |input, cx| input.prefill("", cx));
            },
        }
        self.co.ny.picked = None;
        // The answered row leaves once the folder is read again.
        self.reload_then(cx, |this, _, cx| this.ny_sync(cx));
        cx.notify();
    }

    fn ny_act(&mut self, row: &Row, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            Act::Decide(n, status) => {
                self.ny_select(row.id.clone(), cx);
                self.decide_here(n, status, cx);
                self.ny_sync(cx);
            },
            Act::Answer => {
                if shows_preview(f32::from(window.viewport_size().width)) {
                    self.ny_select(row.id.clone(), cx);
                    self.co.ny.focus_input.set(true);
                    cx.notify();
                } else {
                    self.open_need(row.page.clone(), row.open.clone(), window, cx);
                }
            },
            Act::Choose => {
                match &row.inline {
                    Some(Inline { target: Target::Run(file), .. }) => match self.answer_session(file, LET_CHOOSE) {
                        Ok(notice) => {
                            self.co.error = None;
                            self.co.ny.notice = Some(notice);
                        },
                        Err(error) => self.co.error = Some(error),
                    },
                    Some(Inline { target: Target::Mail(id), .. }) => {
                        let who = row.who.clone();
                        let input = self.reply_input(id, &who, cx);
                        input.update(cx, |input, cx| input.prefill(LET_CHOOSE, cx));
                        self.send_reply(id, cx);
                    },
                    None => {},
                }
                self.reload_then(cx, |this, _, cx| this.ny_sync(cx));
                cx.notify();
            },
            Act::MarkRead(mail) => {
                self.got_it(&mail.id, cx);
                self.ny_sync(cx);
            },
            Act::Do(action) => self.need_action(action, window, cx),
        }
    }

    /// Needs you's page.
    pub(in crate::shell) fn needs_you_page(&self, company: &CompanyView, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let needs = self.all_needs(company, now, cx);
        let all = rows(company, &needs, now, &|need| self.need_parts(company, need, now));
        let filter = self.co.ny.filter;
        let rows: Vec<Row> = all.iter().filter(|row| filter.keeps(row)).cloned().collect();
        let wide = shows_preview(f32::from(window.viewport_size().width));
        let tab = self.co.ny.tab;
        let tabs = Tabs::new("ny-tabs", if tab == NyTab::Open { 0 } else { 1 })
            .tab(if all.is_empty() { t!("needs.tab_open").into_owned() } else { t!("needs.tab_open_n", count = all.len()).into_owned() })
            .tab(t!("needs.tab_history").into_owned())
            .on_select(cx.listener(|this, ix: &usize, _, cx| {
                this.co.ny.tab = if *ix == 0 { NyTab::Open } else { NyTab::History };
                cx.notify();
            }));
        let header = div()
            .flex_none()
            .h(px(57.0))
            .px(px(PAGE_X))
            .flex()
            .items_center()
            .gap(px(14.0))
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_size(px(17.0)).font_weight(FontWeight::SEMIBOLD).child(t!("co.needs_you")))
            .child(div().flex_1())
            .child(probed("ny-tabs", tabs));
        let body = match tab {
            NyTab::History => self.ny_history(company, theme, cx),
            NyTab::Open if all.is_empty() => self.ny_empty(company, now, theme, cx),
            NyTab::Open => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.ny_chips(&all, theme, cx))
                .child(if rows.is_empty() {
                    div().px(px(PAGE_X)).py(px(20.0)).child(quiet(&t!("needs.chip_none"), theme)).into_any_element()
                } else {
                    self.ny_open(company, &needs, &rows, wide, now, theme, window, cx)
                })
                .into_any_element(),
        };
        div()
            .id("ny-page")
            .when_some(self.co.ny.focus.as_ref(), |this, focus| this.track_focus(focus))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "escape" {
                    this.ny_key(event, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| this.ny_key(event, window, cx)))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .when_some(self.co.error.clone(), |this, error| this.child(div().px(px(PAGE_X)).pt_2().child(error_line(error, theme))))
            .children(self.other_globes_waiting(theme, cx))
            .child(body)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn ny_open(&self, company: &CompanyView, needs: &[Need], rows: &[Row], wide: bool, now: u64, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.ny_selected_ix(rows);
        let waiting = rows.iter().filter(|row| row.group == Group::Waiting).count();
        let replies = rows.len() - waiting;
        let mut items: Vec<(String, AnyElement)> = Vec::new();
        let mut shown = None;
        for (ix, row) in rows.iter().enumerate() {
            if shown != Some(row.group) {
                shown = Some(row.group);
                let (name, count, hint, glyph) = match row.group {
                    Group::Waiting => (t!("needs.group_waiting").into(), waiting, t!("needs.group_waiting_hint").into(), Glyph::Paused),
                    Group::Replies => (t!("needs.group_replies").into(), replies, t!("needs.group_replies_hint").into(), Glyph::Review),
                };
                items.push((format!("ny-head-{name}"), self.ny_group_head(name, count, hint, glyph, theme, cx)));
            }
            items.push((row.key.clone(), self.ny_row(ix, row, selected == Some(ix), wide, theme, cx)));
        }
        let list = crate::ui::scroll_area::ScrollArea::new("ny-list-scroll")
            .flex_1()
            .min_h_0()
            .child(crate::shell::atoms::list_motion::motion_list(&format!("ny-{}", company.path.display()), items, cx));
        let list = div().flex_1().min_w_0().min_h_0().flex().flex_col().child(list);
        let preview = selected.filter(|_| wide).map(|ix| {
            let need = needs.iter().find(|need| need.id() == rows[ix].id);
            self.ny_preview(company, &rows[ix], need, now, theme, window, cx)
        });
        let footer = self.ny_footer(waiting, replies, wide, theme);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().flex().child(list).children(preview))
            .child(footer)
            .into_any_element()
    }

    /// "6 things are waiting for you · 4 are access, 2 are decisions", then the chips All /
    /// Access / Decisions / Replies with their counts.
    fn ny_chips(&self, all: &[Row], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let count = |filter: NyFilter| all.iter().filter(|row| filter.keeps(row)).count();
        let (access, decisions) = (count(NyFilter::Access), count(NyFilter::Decisions));
        let summary = t!("needs.chip_summary", count = all.len(), access = access, decisions = decisions).into_owned();
        let chosen = self.co.ny.filter;
        probed(
            "ny-chips",
            div()
                .flex_none()
                .px(px(PAGE_X))
                .py(px(12.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .children(NyFilter::ALL.into_iter().map(|filter| {
                    let id = format!("ny-chip-{filter:?}").to_lowercase();
                    probed(
                        id.clone(),
                        Button::new(gpui::SharedString::from(id), format!("{} {}", filter.label(), count(filter)))
                            .size(ButtonSize::Compact)
                            .rounded_full()
                            .variant(if filter == chosen { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.co.ny.filter = filter;
                                this.co.ny.selected = None;
                                this.co.ny.at = 0;
                                cx.notify();
                            })),
                    )
                }))
                .child(div().flex_1())
                .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(summary)),
        )
        .into_any_element()
    }

    fn ny_group_head(&self, name: SharedString, count: usize, hint: SharedString, glyph: Glyph, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        probed(
            format!("ny-group-{count}-{name}"),
            div()
                .w_full()
                .h(px(36.0))
                .px(px(PAGE_X))
                .flex()
                .items_center()
                .gap(px(8.0))
                .bg(brand::panel())
                .border_t_1()
                .border_color(theme.border)
                .text_size(px(13.0))
                .child(crate::shell::glyph_mark(glyph, 13.0, format!("ny-group-{name}"), theme, cx))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                .child(div().text_color(theme.muted_foreground).child(count.to_string()))
                .child(div().flex_1())
                .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(hint)),
        )
        .into_any_element()
    }

    fn ny_face(&self, row: &Row, size: f32, cx: &mut Context<Self>) -> AnyElement {
        let face = fox_badge(&row.who, row.portrait.as_ref(), size);
        match &row.who_id {
            Some(id) => self.bot_link(format!("ny-face-{}", row.key), id, LinkLook::Face, face, cx),
            None => face,
        }
    }

    /// Always allow for the connector a command request's MCP call goes to, when it is offered
    /// ([`crate::shell::templates::companies::always_label`]): beside Allow once.
    fn ny_always(&self, row: &Row) -> Option<Btn> {
        let ItemId::Approval(n) = &row.id else { return None };
        let item = self.company_view()?.home.approvals.iter().find(|item| item.n == *n)?;
        let label = crate::shell::templates::companies::always_label(item)?;
        Some(btn(label, Act::Do(NeedAction::AlwaysAllow(*n))))
    }

    /// What the connector its Always allow is for reaches ([`crate::shell::templates::companies::always_reaches`]).
    fn ny_reaches(&self, row: &Row) -> Option<String> {
        let ItemId::Approval(n) = &row.id else { return None };
        let item = self.company_view()?.home.approvals.iter().find(|item| item.n == *n)?;
        crate::shell::templates::companies::always_reaches(item, false)
    }

    fn ny_row(&self, ix: usize, row: &Row, selected: bool, wide: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = row.id.clone();
        let page = (row.page.clone(), row.open.clone());
        let replies = row.group == Group::Replies;
        let sub = div()
            .flex()
            .gap(px(6.0))
            .items_baseline()
            .text_size(px(12.5))
            .text_color(theme.muted_foreground)
            .overflow_hidden()
            .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(theme.foreground.opacity(0.85)).child(row.kind.clone()))
            .when_some(row.task_id.clone(), |this, id| {
                this.child("·").child(crate::shell::atoms::task_key::task_key(id, px(11.5)))
            })
            .when(!row.detail.is_empty(), |this| this.child(div().min_w_0().truncate().child(row.detail.clone())));
        let meta = if replies {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(12.5))
                .text_color(theme.muted_foreground)
                .when_some(row.task_id.clone(), |this, id| this.child(crate::shell::atoms::task_key::task_key(id, px(11.5))))
                .child(icon(CLOCK).size(px(12.0)).text_color(theme.muted_foreground))
                .child(t!("time.ago", age = row.wait))
        } else {
            // What gives way when the row is narrow or the held text long: the text (cut with an
            // ellipsis), never the buttons beside it.
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.5))
                .when_some(row.held.clone(), |this, held| {
                    this.child(div().flex_none().child(crate::shell::glyph_mark(Glyph::Paused, 13.0, format!("ny-held-{ix}"), theme, cx)))
                        .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_color(brand::fox_orange()).child(held))
                })
                .when(!row.wait.is_empty(), |this| {
                    this.child(
                        div().flex_none().flex().items_center().gap(px(4.0)).text_color(theme.muted_foreground).child(icon(CLOCK).size(px(12.0)).text_color(theme.muted_foreground)).child(row.wait.clone()),
                    )
                })
        };
        // A decision still under way (a folder Allow runs off the UI thread): the button says so
        // and takes no second press.
        let deciding = match (&row.primary.act, self.current_company()) {
            (Act::Decide(n, _), Some(company)) => self.co.nyd.decisions.busy(&company.path, *n),
            _ => false,
        };
        let primary = {
            let (row_c, act) = (row.clone(), row.primary.act.clone());
            let label = if deciding { busy_label(row.approval).into_owned() } else { row.primary.label.clone() };
            // Keyed by the item, not its place: when a decided row leaves, the one taking its place
            // must not inherit its pressed button.
            let mut button = Button::new(SharedString::from(format!("ny-primary-{}", row.key)), label).size(ButtonSize::Sm).disabled(deciding);
            if deciding {
                button = button.leading(crate::shell::glyph_mark(Glyph::Working, 12.0, format!("ny-deciding-{ix}"), theme, cx));
            } else if replies || (wide && !selected) {
                // Beside the detail pane, only the row you're on keeps the filled button; the
                // rest stay outlined, so one action leads the screen.
                button = button.variant(ButtonVariant::Outline);
            } else if selected && wide {
                button = button.trailing(Kbd::new("⌘↵"));
            }
            probed(
                format!("ny-primary-{ix}"),
                button.on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.ny_act(&row_c, act.clone(), window, cx);
                })),
            )
        };
        let secondary = row.secondary.clone().map(|second| {
            let row_c = row.clone();
            probed(
                format!("ny-secondary-{ix}"),
                Button::new(SharedString::from(format!("ny-secondary-{}", row.key)), second.label.clone())
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.ny_act(&row_c, second.act.clone(), window, cx);
                    })),
            )
        });
        let three = self.ny_always(row).is_some();
        let always = self.ny_always(row).map(|always| {
            let row_c = row.clone();
            probed(
                format!("ny-always-{ix}"),
                Button::new(SharedString::from(format!("ny-always-{}", row.key)), always.label.clone())
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .disabled(deciding)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.ny_act(&row_c, always.act.clone(), window, cx);
                    })),
            )
        });
        let buttons = div().flex_none().flex().items_center().gap(px(6.0)).ml_auto().child(primary).children(always).children(secondary);
        probed_wide(
            format!("ny-row-{ix}"),
            div()
                .id(("ny-row", ix))
                .relative()
                .w_full()
                .px(px(PAGE_X))
                .pt(px(13.0))
                .pb(px(12.0))
                .flex()
                .gap(px(14.0))
                .items_start()
                .cursor_pointer()
                .border_t_1()
                .border_color(theme.border)
                .when(selected && wide, |this| this.bg(theme.accent.opacity(0.6)))
                .hover(|this| this.bg(theme.accent.opacity(0.4)))
                .when(selected && wide, |this| {
                    this.child(div().absolute().left_0().top_0().bottom_0().w(px(2.0)).bg(brand::fox_orange()))
                })
                .child(self.ny_face(row, 32.0, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(div().min_w_0().truncate().text_size(px(14.0)).font_weight(if replies { FontWeight::MEDIUM } else { FontWeight::SEMIBOLD }).child(row.ask.clone()))
                        .when(!replies, |this| this.child(sub))
                        .when_some(row.snippet.clone().filter(|_| replies), |this, snippet| {
                            this.child(div().text_size(px(12.5)).line_height(px(17.0)).text_color(theme.muted_foreground).max_h(px(36.0)).overflow_hidden().child(snippet))
                        })
                        // Three buttons don't fit beside the wait: they get their own line.
                        .map(|this| {
                            if three {
                                this.child(div().mt(px(3.0)).min_h(px(20.0)).flex().items_center().child(meta)).child(div().mt(px(6.0)).flex().items_center().child(buttons))
                            } else {
                                this.child(div().mt(px(3.0)).min_h(px(28.0)).flex().items_center().child(meta).child(buttons))
                            }
                        })
                        .children(self.ny_reaches(row).map(|reaches| probed(format!("ny-reaches-{ix}"), div().text_size(px(12.0)).text_color(theme.muted_foreground).whitespace_normal().child(reaches)))),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if shows_preview(f32::from(window.viewport_size().width)) {
                        this.ny_select(id.clone(), cx);
                    } else {
                        this.open_need(page.0.clone(), page.1.clone(), window, cx);
                    }
                })),
        )
    }

    fn ny_footer(&self, waiting: usize, replies: usize, wide: bool, theme: &Theme) -> AnyElement {
        let key = |keys: &'static str, what: std::borrow::Cow<'static, str>| {
            div().flex().items_center().gap(px(6.0)).child(Kbd::new(keys)).child(what)
        };
        div()
            .flex_none()
            .px(px(PAGE_X))
            .py(px(10.0))
            .flex()
            .items_center()
            .gap(px(16.0))
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(12.5))
            .text_color(theme.muted_foreground)
            .child(
                div().flex().items_center().gap(px(4.0)).child(Kbd::new("J")).child(Kbd::new("K")).child(div().ml(px(2.0)).child(t!("needs.key_move"))),
            )
            .child(key("↵", if wide { t!("needs.key_open_page") } else { t!("needs.key_open") }))
            .child(key("⌘↵", if wide { t!("needs.key_main_action_long") } else { t!("needs.key_main_action") }))
            .child(key("E", t!("needs.key_mark_read")))
            .when(wide, |this| this.child(div().ml_auto().child(t!("needs.footer_counts", waiting = waiting, replies = replies))))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn ny_preview(&self, company: &CompanyView, row: &Row, need: Option<&Need>, now: u64, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let item = match need {
            Some(Need::Approval(item)) => Some(*item),
            _ => None,
        };
        let asked = row.asked_at.map(|at| t!("needs.asked_waiting", at = clock(at, now), wait = row.wait).into_owned());
        let status = (row.group == Group::Waiting).then(|| glyph_badge(Glyph::NeedsYou, t!("needs.waiting_for_you").into_owned(), format!("ny-{}", row.key), theme, cx));
        let head = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(self.ny_face(row, 32.0, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.5))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(row.head.clone()))
                    .when_some(asked.or_else(|| (!row.wait.is_empty()).then(|| t!("time.ago", age = row.wait).into_owned())), |this, line| {
                        this.child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(line))
                    }),
            )
            .children(status);
        let card = match &row.card {
            Card::None => None,
            Card::Task { id, title, bot, project, step } => {
                let fox = bot.as_deref().and_then(|id| company.profile(id));
                let agent = fox.map(|fox| self.runs_on_label(fox));
                Some(self.ny_card(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_size(px(12.5))
                                .text_color(theme.muted_foreground)
                                .when_some(id.clone(), |this, id| this.child(crate::shell::atoms::task_key::task_key(id, px(12.0))))
                                .child(div().flex_1())
                                .when_some(fox, |this, fox| {
                                    let name = company.fox_name(&fox.id);
                                    this.child(fox_badge(&name, fox.portrait.as_ref(), 18.0))
                                        .child(name)
                                        .when_some(agent, |this, agent| this.child("·").child(agent))
                                }),
                        )
                        .child(div().text_size(px(14.0)).line_height(px(21.0)).font_weight(FontWeight::MEDIUM).child(title.clone()))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .text_size(px(12.0))
                                .text_color(theme.muted_foreground)
                                .when_some(project.clone(), |this, project| this.child(ny_chip(project, theme)))
                                .when_some(*step, |this, (step, of)| this.child(ny_chip(t!("needs.step_of", step = step, of = of).into_owned(), theme))),
                        ),
                    theme,
                ))
            },
            Card::Access { what, who, who_id, scope } => {
                let fox = company.profile(who_id);
                let key = |name: SharedString, value: AnyElement| {
                    div().flex().items_center().gap(px(12.0)).child(div().w(px(80.0)).text_color(theme.muted_foreground).child(name)).child(value)
                };
                Some(self.ny_card(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(icon(LOCK).size(px(13.0)).text_color(theme.muted_foreground))
                                .child(div().text_size(px(14.0)).font_weight(FontWeight::MEDIUM).child(what.clone())),
                        )
                        .child(div().h(px(1.0)).bg(theme.border))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .text_size(px(13.0))
                                .child(key(
                                    t!("needs.who").into(),
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .children(fox.map(|fox| fox_badge(&company.fox_name(&fox.id), fox.portrait.as_ref(), 18.0)))
                                        .child(who.clone())
                                        .into_any_element(),
                                ))
                                .child(key(t!("needs.scope").into(), div().child(scope.clone()).into_any_element())),
                        ),
                    theme,
                ))
            },
            // A bot's words as task chat shows them: Markdown, links and mentions, selectable.
            Card::Said { text } => {
                let key = format!("ny-said-{}", row.key);
                let words = self.chat_text(&key, text, Some(company), theme, cx);
                let words = crate::shell::organisms::selectable_text::area(&self.ch.select, key, words, cx);
                Some(self.ny_card(div().min_w_0().text_size(px(14.0)).line_height(px(22.0)).child(words), theme))
            },
        };
        let quote = row.quote.clone().map(|(label, text)| {
            self.ny_card(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(icon(MESSAGE_SQUARE).size(px(13.0)).mt(px(2.0)).text_color(theme.muted_foreground))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .text_size(px(13.5))
                            .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(label))
                            .child(div().child(format!("“{}”", crate::shell::organisms::markdown::plain_line(&text)))),
                    ),
                theme,
            )
        });
        let line = |glyph: AnyElement, label: SharedString, text: String| {
            div()
                .flex()
                .gap(px(10.0))
                .items_start()
                .text_size(px(13.5))
                .line_height(px(20.0))
                .child(div().pt(px(3.0)).child(glyph))
                .child(div().flex_1().min_w_0().flex().gap(px(4.0)).child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(t!("needs.label_colon", label = label))).child(div().flex_1().min_w_0().child(text)))
        };
        let held = row.held_now.clone().map(|text| line(crate::shell::glyph_mark(Glyph::Paused, 13.0, "ny-pv-held", theme, cx), t!("needs.held_now").into(), text));
        let behind = row.behind.clone().map(|(label, text)| line(icon(LINK).size(px(13.0)).text_color(brand::fox_orange()).into_any_element(), label, text));
        // A long message scrolls here; the buttons below stay put.
        let mut column = div()
            // Keyed per item, so the next one opens at its top.
            .id(SharedString::from(format!("ny-pv-column-{}", row.key)))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .px(px(28.0))
            .pt(px(24.0))
            .pb(px(20.0))
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(head)
            .child(probed_wide("ny-pv-title", div().text_size(px(22.0)).line_height(px(29.0)).font_weight(FontWeight::SEMIBOLD).child(row.ask.clone())))
            .when(!row.body.is_empty(), |this| {
                let key = format!("ny-body-{}", row.key);
                let words = self.chat_text(&key, &row.body, Some(company), theme, cx);
                let words = crate::shell::organisms::selectable_text::area(&self.ch.select, key, words, cx);
                this.child(div().min_w_0().text_size(px(14.5)).line_height(px(23.0)).max_w(px(620.0)).child(words))
            })
            .children(card)
            .children(quote)
            .children(row.terminal.as_ref().map(|terminal| terminal_card(&terminal.shown, now, theme)));
        // A question: its options as cards, then the answer box.
        if let Some(inline) = &row.inline {
            for (n, option) in inline.options.iter().enumerate() {
                let on = self.co.ny.picked == Some(n);
                let option_text = option.clone();
                column = column.child(probed(
                    format!("ny-option-{n}"),
                    div()
                        .id(("ny-option", n))
                        .w_full()
                        .flex()
                        .items_start()
                        .gap(px(12.0))
                        .px(px(14.0))
                        .py(px(12.0))
                        .rounded(px(11.0))
                        .border_1()
                        .border_color(if on { brand::fox_orange() } else { theme.border })
                        .when(on, |this| this.bg(brand::fox_orange().opacity(0.06)))
                        .cursor_pointer()
                        .child(
                            div()
                                .mt(px(2.0))
                                .size(px(16.0))
                                .flex_none()
                                .rounded_full()
                                .border_2()
                                .border_color(if on { brand::fox_orange() } else { theme.muted_foreground.opacity(0.6) })
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(on, |this| this.child(div().size(px(6.0)).rounded_full().bg(brand::fox_orange()))),
                        )
                        .child(div().flex_1().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child(option_text))
                        .child(Kbd::new((n + 1).to_string()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.co.ny.picked = Some(n);
                            cx.notify();
                        })),
                ));
            }
            if let Some((_, input)) = self.co.ny.input.borrow().clone().filter(|(at, _)| *at == row.id) {
                let focused = input.read(cx).is_focused(window);
                if self.co.ny.focus_input.replace(false) {
                    window.focus(&gpui::Focusable::focus_handle(&input, cx), cx);
                }
                column = column.child(probed_wide(
                    "ny-answer",
                    div()
                        .w_full()
                        .min_h(px(76.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(if focused { brand::fox_orange() } else { theme.border })
                        .child(input),
                ));
            }
        }
        column = column.children(held).children(behind);
        // Your answer stopped short: its page has Try again; nothing more to answer here.
        let unfinished = item.is_some_and(Approval::can_retry);
        // Approval: the note, then its buttons; the rest of the answer is below.
        let note = match (&row.id, item) {
            (ItemId::Approval(n), Some(item)) if item.kind != Kind::Access && !unfinished => {
                self.co.nyd.note.as_ref().filter(|(at, _)| at == n).map(|(_, input)| {
                    // The field's own border, as on the approval page: no second box around it.
                    probed_wide("ny-note", div().w_full().child(input.clone()))
                })
            },
            _ => None,
        };
        let primary = {
            let (row_c, act) = (row.clone(), row.primary.act.clone());
            let label = match (&row.inline, &row.id) {
                (Some(_), _) if row.group == Group::Waiting => t!("needs.send_answer").into_owned(),
                (Some(_), _) => t!("needs.send_reply").into_owned(),
                (None, ItemId::Approval(_)) => row.primary.label.clone(),
                _ => row.primary.label.clone(),
            };
            probed(
                "ny-pv-primary",
                Button::new("ny-pv-primary", label)
                    .size(ButtonSize::Lg)
                    .when(!unfinished, |this| this.leading(icon(CHECK).size(px(14.0)).text_color(brand::ink())))
                    .trailing(Kbd::new("⌘↵"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if row_c.inline.is_some() {
                            this.ny_send(&row_c, cx);
                        } else {
                            this.ny_act(&row_c, act.clone(), window, cx);
                        }
                    })),
            )
        };
        let changes = match (&row.id, row.approval) {
            (ItemId::Approval(n), Some(kind)) if !matches!(kind, Kind::Browser | Kind::Access | Kind::Simulator) && !unfinished => {
                let n = *n;
                Some(probed(
                    "ny-pv-changes",
                    Button::new("ny-pv-changes", if item.is_some_and(|item| item.workflow.is_some()) { t!("co.send_back") } else { t!("co.request_changes") })
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Lg)
                        .trailing(Kbd::new("R"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.go(Page::Approval(n), cx);
                            this.open_detail_changes(window, cx);
                        })),
                ))
            },
            _ => None,
        };
        let secondary = row.secondary.clone().map(|second| {
            let row_c = row.clone();
            let ghost = row.inline.is_none() || row.group == Group::Replies && matches!(second.act, Act::MarkRead(_));
            probed(
                "ny-pv-secondary",
                Button::new("ny-pv-secondary", second.label.clone())
                    .variant(if ghost { ButtonVariant::Ghost } else { ButtonVariant::Outline })
                    .size(ButtonSize::Lg)
                    .on_click(cx.listener(move |this, _, window, cx| this.ny_act(&row_c, second.act.clone(), window, cx))),
            )
        });
        let open = {
            let (page, act) = (row.page.clone(), row.open.clone());
            probed(
                "ny-pv-open",
                Button::new("ny-pv-open", row.page_label.clone())
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Sm)
                    .trailing(Kbd::new("↵"))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_need(page.clone(), act.clone(), window, cx))),
            )
        };
        // Moves from the command line: Yes and Not me here only, under every move in full, in
        // place of the row's Open. No key answers them.
        let (primary, secondary) = match &row.terminal {
            Some(terminal) => {
                let (yes, no) = (terminal.yes.clone(), terminal.no.clone());
                let (row_yes, row_no) = (row.clone(), row.clone());
                (
                    probed(
                        "ny-pv-terminal-yes",
                        Button::new("ny-pv-terminal-yes", yes.label.clone())
                            .size(ButtonSize::Lg)
                            .leading(icon(CHECK).size(px(14.0)).text_color(brand::ink()))
                            .on_click(cx.listener(move |this, _, window, cx| this.ny_act(&row_yes, yes.act.clone(), window, cx))),
                    ),
                    Some(probed(
                        "ny-pv-terminal-no",
                        Button::new("ny-pv-terminal-no", no.label.clone())
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Lg)
                            .on_click(cx.listener(move |this, _, window, cx| this.ny_act(&row_no, no.act.clone(), window, cx))),
                    )),
                )
            },
            None => (primary, secondary),
        };
        let always = self.ny_always(row).filter(|_| row.terminal.is_none()).map(|always| {
            let row_c = row.clone();
            probed(
                "ny-pv-always",
                Button::new("ny-pv-always", always.label.clone())
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Lg)
                    .on_click(cx.listener(move |this, _, window, cx| this.ny_act(&row_c, always.act.clone(), window, cx))),
            )
        });
        let reaches = self.ny_reaches(row).filter(|_| row.terminal.is_none()).map(|reaches| probed("ny-pv-reaches", div().text_size(px(12.5)).text_color(theme.muted_foreground).whitespace_normal().child(reaches)));
        let mut actions = div().flex().items_center().gap(px(8.0)).child(primary).children(changes).children(always).children(secondary);
        if let Some(inline) = &row.inline {
            actions = actions.child(div().ml_auto().text_size(px(12.5)).text_color(theme.muted_foreground).child(inline.sends.clone()));
        }
        let bottom = div()
            .flex_none()
            .px(px(28.0))
            .pb(px(20.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .children(note)
            .child(actions)
            .children(reaches)
            .when_some(self.co.ny.notice.clone(), |this, notice| this.child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(notice)))
            .child(div().flex().justify_end().child(open));
        div()
            .w(px(PREVIEW))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .child(column)
            .child(bottom)
            .into_any_element()
    }

    fn ny_card(&self, content: impl IntoElement, theme: &Theme) -> AnyElement {
        div().w_full().px(px(16.0)).py(px(14.0)).rounded(px(12.0)).border_1().border_color(theme.border).bg(brand::panel_raised()).child(content).into_any_element()
    }

    /// Nothing waits: who is doing what, and the way to History.
    fn ny_empty(&self, company: &CompanyView, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::shell::organisms::home_work::{row_state, task_run};
        let bots: Vec<_> = company.profiles.iter().filter(|fox| !fox.pending).collect();
        let mut working = 0;
        let rows: Vec<AnyElement> = bots
            .iter()
            .enumerate()
            .map(|(ix, fox)| {
                let task = company
                    .task_rows()
                    .filter(|row| row.fox.as_deref() == Some(fox.id.as_str()))
                    .filter_map(|row| row.task.as_ref())
                    .find(|task| task.status == loomfox_core::task::TaskStatus::Doing);
                let state = task.map(|task| row_state(company, task, now));
                let face = state.as_ref().map(|state| state.face(now));
                let running = face.as_ref().is_some_and(|face| face.running);
                working += usize::from(running);
                let since = task.and_then(|task| company.task_rows().find(|row| row.task.as_ref().is_some_and(|other| std::ptr::eq(other, task)))).and_then(|row| {
                    let project = company.projects.get(row.project)?;
                    task_run(company, &project.id, &task?.key).map(|run| run.started)
                });
                let status = match (&face, since) {
                    (Some(face), Some(since)) if running => format!("{} {}", face.label, crate::i18n::age(now.saturating_sub(since))),
                    (Some(face), _) => face.label.clone(),
                    (None, _) => t!("session.state.idle").into_owned(),
                };
                let line = match task {
                    Some(task) => format!("{} {}", task.id.clone().unwrap_or_else(|| task.key.clone()), task.title),
                    None => t!("needs.nothing_assigned").into_owned(),
                };
                probed_wide(
                    format!("ny-meanwhile-{ix}"),
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .px(px(4.0))
                        .py(px(10.0))
                        .when(ix > 0, |this| this.border_t_1().border_color(theme.border))
                        .child(fox_badge(&fox.name, fox.portrait.as_ref(), 28.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).child(fox.name.clone()))
                                .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).truncate().child(line)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(12.5))
                                .text_color(if running { brand::working() } else { theme.muted_foreground })
                                .children(state.as_ref().map(|state| crate::shell::state_glyph(state, 13.0, format!("ny-meanwhile-{ix}"), theme, cx)))
                                .child(status),
                        ),
                )
            })
            .collect();
        let idle = bots.len() - working;
        let decided = history(company).len();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .px(px(PAGE_X))
            .child(
                div()
                    .w(px(620.0))
                    .flex()
                    .flex_col()
                    .gap(px(24.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .items_start()
                            .child(
                                div()
                                    .size(px(44.0))
                                    .rounded(px(11.0))
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(brand::panel_raised())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(CHECK).size(px(15.0)).text_color(theme.foreground)),
                            )
                            .child(div().text_size(px(24.0)).font_weight(FontWeight::SEMIBOLD).child(t!("needs.nothing_needs_you")))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .line_height(px(24.0))
                                    .text_color(theme.muted_foreground)
                                    .child(if bots.is_empty() {
                                        t!("needs.empty_no_bots").into_owned()
                                    } else {
                                        t!("needs.empty_bots").into_owned()
                                    }),
                            ),
                    )
                    .when(!rows.is_empty(), |this| {
                        this.child(
                            div()
                                .w_full()
                                .px(px(16.0))
                                .pt(px(6.0))
                                .pb(px(8.0))
                                .rounded(px(12.0))
                                .border_1()
                                .border_color(theme.border)
                                .bg(brand::panel_raised())
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .px(px(4.0))
                                        .pt(px(10.0))
                                        .pb(px(8.0))
                                        .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child(t!("needs.meanwhile")))
                                        .child(div().flex_1())
                                        .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("needs.working_idle", working = working, idle = idle))),
                                )
                                .children(rows),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .text_size(px(13.0))
                            .text_color(theme.muted_foreground)
                            .child(if decided == 0 { t!("needs.nothing_decided").into_owned() } else { t!("needs.in_history", count = decided).into_owned() })
                            .child(probed(
                                "ny-open-history",
                                Button::new("ny-open-history", t!("needs.open_history")).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| {
                                    this.co.ny.tab = NyTab::History;
                                    cx.notify();
                                })),
                            )),
                    ),
            )
            .into_any_element()
    }

    /// What you decided and the replies you read, newest first.
    fn ny_history(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        let past = history(company);
        if past.is_empty() {
            return div().px(px(PAGE_X)).py(px(24.0)).child(quiet(&t!("needs.nothing_decided"), theme)).into_any_element();
        }
        let rows: Vec<AnyElement> = past
            .into_iter()
            .enumerate()
            .map(|(ix, (at, past))| {
                let when = if at == 0 { String::new() } else { clock(at, now) };
                match past {
                    Past::Decided(item) => self.decided_row(ix, company, item, theme, cx),
                    Past::Read(mail) => {
                        let who = mail_sender(mail);
                        let id = mail.id.clone();
                        probed_wide(
                            format!("ny-history-{ix}"),
                            div()
                                .id(("ny-history", ix))
                                .w_full()
                                .cursor_pointer()
                                .hover(|this| this.bg(theme.accent))
                                .child(crate::shell::templates::companies::list_row(
                                    fox_badge(&who, None, 28.0),
                                    &mail_about(mail),
                                    &t!("needs.read_at", who = who, when = when),
                                    theme,
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Reply(id.clone()), cx))),
                        )
                    },
                }
            })
            .collect();
        crate::ui::scroll_area::ScrollArea::new("ny-history-scroll")
            .flex_1()
            .min_h_0()
            .child(div().px(px(PAGE_X)).py(px(20.0)).max_w(px(960.0)).child(crate::shell::templates::companies::card(rows, theme)))
            .into_any_element()
    }
}

fn ny_chip(text: impl Into<SharedString>, theme: &Theme) -> AnyElement {
    div().px(px(8.0)).py(px(2.0)).rounded(px(6.0)).bg(theme.accent.opacity(0.5)).text_color(theme.foreground.opacity(0.85)).child(text.into()).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = "m18f0a0126e63e9889b37";
    const OLDER: &str = "m18f0a0ae58edb5384a26";
    const ASKS: &str = "m18f0a0ae58edb5384a27";

    fn write(path: std::path::PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// An approval Reed asked for. One waiting is kept as Reed's, as Loomfox keeps the asking
    /// when Reed's session files it; a decided one is from before Loomfox kept records.
    fn approval(co: &std::path::Path, n: u32, meta: &str) {
        write(co.join(format!("approvals/{n}-x.md")), &format!("+++\n{meta}+++\n"));
        if meta.contains("status = \"pending\"") {
            loomfox_core::approval::keep_request(co, &format!("{n}-x"), "reed", loomfox_core::approval::Kind::Decision).unwrap();
        }
    }

    fn mail(co: &std::path::Path, id: &str, kind: &str, at: &str, subject: &str, sub: &str) {
        let text = format!(
            "id = \"{id}\"\nfrom = \"worker:reed\"\nfrom_name = \"Reed\"\nto = \"GOD\"\ntype = \"{kind}\"\nsubject = \"{subject}\"\nbody = \"The fetch failed.\"\ninterrupt = false\nat = \"{at}\"\n"
        );
        write(co.join(format!("mail/god/{sub}/17971-{id}.toml")), &text);
    }

    /// Reed and Theo, two pending approvals (5 older than 6), a held message, a decided one, a
    /// question from Reed, and two replies.
    fn company() -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let co = root.path().join("globes/demo/companies/oc");
        for (id, name) in [("reed", "Reed"), ("theo", "Theo")] {
            write(co.join(format!("foxes/{id}/fox.toml")), &format!("name = \"{name}\"\nreports_to = \"GOD\"\n"));
        }
        let start = |n: u32, created: &str| {
            approval(
                &co,
                n,
                &format!("kind = \"decision\"\ntitle = \"Start: Reproduce the issue {n}\"\nrequested_by = \"reed\"\nstatus = \"pending\"\ncreated = \"{created}\"\nassignee = \"theo\"\n"),
            );
        };
        start(6, "2026-12-13T05:50:00Z");
        start(5, "2026-12-13T05:36:00Z");
        approval(
            &co,
            7,
            "kind = \"decision\"\ntitle = \"Message dispatch:11: Task 1: your issue is biome#7814\"\nrequested_by = \"reed\"\nstatus = \"pending\"\ncreated = \"2026-12-13T05:55:00Z\"\n[mail]\nfrom = \"worker:reed\"\nfrom_name = \"Reed\"\nsubject = \"Task 1: your issue is biome#7814\"\nbody = \"Go.\"\nto = \"worker:theo\"\n",
        );
        approval(
            &co,
            8,
            "kind = \"decision\"\ntitle = \"Start: done\"\nrequested_by = \"reed\"\nstatus = \"approved\"\ndecided_at = \"2026-12-13T05:40:00Z\"\ncreated = \"2026-12-13T05:00:00Z\"\n",
        );
        mail(&co, REPLY, "reply", "2026-12-13T05:52:00Z", "Reed started OPN-1 with Theo", "new");
        mail(&co, OLDER, "reply", "2026-12-13T05:30:00Z", "Reed confirmed forge only", "new");
        mail(&co, ASKS, "question", "2026-12-13T05:20:00Z", "Which issue first?", "new");
        (root, co)
    }

    fn parts(need: &Need) -> NeedParts {
        NeedParts {
            who: "x".into(),
            portrait: None,
            title: "t".into(),
            line: "l".into(),
            action: "Approve".into(),
            open: Page::Inbox,
            act: match need {
                Need::Approval(item) => NeedAction::Approve(item.n),
                Need::Mail(mail) => NeedAction::Reply((*mail).clone()),
                _ => unreachable!(),
            },
        }
    }

    fn load(root: &std::path::Path) -> CompanyView {
        crate::data::load(Some(root.to_path_buf())).into_iter().next().unwrap()
    }

    const NOW: u64 = 1_797_000_000;

    #[test]
    fn what_holds_work_comes_first_oldest_first_then_replies_newest_first() {
        let (root, _) = company();
        let company = load(root.path());
        let needs = crate::shell::templates::companies::needs(&company, NOW * 2);
        let list = rows(&company, &needs, NOW * 2, &parts);
        let order: Vec<(Group, ItemId)> = list.iter().map(|row| (row.group, row.id.clone())).collect();
        assert_eq!(
            order,
            [
                (Group::Waiting, ItemId::Mail(ASKS.into())),
                (Group::Waiting, ItemId::Approval(5)),
                (Group::Waiting, ItemId::Approval(6)),
                (Group::Waiting, ItemId::Approval(7)),
                (Group::Replies, ItemId::Mail(REPLY.into())),
                (Group::Replies, ItemId::Mail(OLDER.into())),
            ]
        );
    }

    #[test]
    fn the_badge_counts_only_what_holds_work() {
        let (root, _) = company();
        let company = load(root.path());
        let needs = crate::shell::templates::companies::needs(&company, NOW * 2);
        assert_eq!(needs.len(), 6);
        assert_eq!(needs.iter().filter(|need| need.holds()).count(), 4, "three approvals and a question; replies hold nothing");
    }

    #[test]
    fn a_bots_session_waiting_on_a_command_request_isnt_a_second_item() {
        let (root, _) = company();
        let mut company = load(root.path());
        let before = crate::shell::templates::companies::needs(&company, NOW * 2).len();
        let state = loomfox_core::task_state::TaskState::NeedsYou { question: String::new(), since: NOW };
        let session = loomfox_core::usage::Session { id: "s1".into(), agent: "claude".into(), file: "/nowhere/s1.jsonl".into(), ..Default::default() };
        let run = |detail: String| crate::data::RunView {
            file: session.file.clone(),
            worktree: None,
            fox: Some("theo".into()),
            project: "app".into(),
            task: None,
            task_key: None,
            agent: "claude".into(),
            started: NOW,
            last: NOW,
            needs_you: true,
            state: state.clone(),
            reachable: true,
            detail: Some(detail),
            usd: 0.0,
            status: None,
            session: session.clone(),
            open_jobs: Vec::new(),
        };
        // A question of its own is an item; waiting on its command request is not a second one.
        company.home.runs = vec![run("Which port?".into())];
        assert_eq!(crate::shell::templates::companies::needs(&company, NOW * 2).len(), before + 1);
        // Its detail alone proves nothing (the session file is the bot's): with no pending request
        // of that bot from that session, it stays a question.
        company.home.runs = vec![run(loomfox_core::approval::command::waiting_detail("date -u"))];
        assert_eq!(crate::shell::templates::companies::needs(&company, NOW * 2).len(), before + 1);
        let model = company.home.approvals.iter().find(|item| item.waiting(NOW * 2)).unwrap().clone();
        let request = |session: &str| loomfox_core::approval::Approval {
            n: 900,
            kind: loomfox_core::approval::Kind::Access,
            status: loomfox_core::approval::Status::Pending,
            requested_by: "theo".into(),
            access: Some(loomfox_core::approval::AccessRequest {
                kind: loomfox_core::approval::AccessKind::Command,
                fox: "theo".into(),
                target: "date -u".into(),
                session: Some(session.into()),
                ..Default::default()
            }),
            ..model.clone()
        };
        company.home.approvals.push(request("/nowhere/other.jsonl"));
        assert_eq!(crate::shell::templates::companies::needs(&company, NOW * 2).len(), before + 2, "another session's request: still a question");
        company.home.approvals.pop();
        company.home.approvals.push(request("/nowhere/s1.jsonl"));
        let needs = crate::shell::templates::companies::needs(&company, NOW * 2);
        assert_eq!(needs.len(), before + 1, "the request is the item, not its session too");
        assert!(!needs.iter().any(|need| matches!(need, Need::Question(_))));
    }

    /// A bot named like another, or like someone Loomfox shows for others, is never named by
    /// its own profile on a card: every name goes through the shared rule, and a bot act names
    /// the bot Loomfox recorded, whatever its free text says.
    #[test]
    fn a_card_names_bots_by_the_shared_rule_not_their_profiles() {
        let (root, co) = company();
        for (id, name) in [("copycat", "Theo"), ("posing", "Loomfox"), ("hidden", "Mi\u{200B}ra")] {
            write(co.join(format!("foxes/{id}/fox.toml")), &format!("name = \"{name}\"\nreports_to = \"GOD\"\n"));
        }
        let company = load(root.path());
        let unverified = loomfox_core::channel::UNVERIFIED_NAME;
        assert_eq!(who_words(&company, "reed"), "Reed");
        assert_eq!(who_words(&company, "copycat"), unverified, "copies Theo's name");
        assert_eq!(who_words(&company, "theo"), unverified, "shares its name with a copy");
        assert_eq!(who_words(&company, "posing"), unverified, "a reserved name");
        assert_eq!(who_words(&company, "nobody"), loomfox_core::fox::UNKNOWN_NAME);
        assert!(!who_words(&company, "hidden").contains('\u{200B}'), "escaped by the shared rule");
        for (act, after) in [("reports_to", Some("reed".to_string())), ("budget", Some("500".to_string())), ("soul", None), ("grant_folders", None)] {
            let ask = loomfox_core::activity::AskShown { act, target: "Reed".into(), id: "posing".into(), after: after.clone(), body: "Be kind.".into(), ..Default::default() };
            let question = AskWords::of(&company, &ask).question;
            assert!(question.contains(unverified) && !question.starts_with("Make Reed") && !question.contains("Reed's"), "{act}: {question}");
        }
        let model = company.home.approvals.iter().find(|item| item.waiting(NOW * 2)).unwrap().clone();
        let mut item = loomfox_core::approval::Approval {
            n: 901,
            kind: Kind::Access,
            requested_by: "reed".into(),
            access: Some(loomfox_core::approval::AccessRequest {
                kind: loomfox_core::approval::AccessKind::Command,
                fox: "copycat".into(),
                target: "date -u".into(),
                ..Default::default()
            }),
            ..model
        };
        assert_eq!(plain_ask(&company, &item), format!("{unverified} wants to run date -u"));
        let ask = item.access.clone().unwrap();
        assert_eq!(filed_by(&company, &item, &ask).as_deref(), Some("filed by Reed"), "filed by one bot for another: both are said");
        item.requested_by = "copycat".into();
        assert_eq!(filed_by(&company, &item, &ask), None, "a bot asking for itself is said once");
    }

    #[test]
    fn a_command_row_offers_always_allow_for_its_programs() {
        let (root, _) = company();
        let company = load(root.path());
        let model = company.home.approvals.iter().find(|item| item.waiting(NOW * 2)).unwrap().clone();
        let request = |n: u32, programs: &[&str]| loomfox_core::approval::Approval {
            n,
            kind: Kind::Access,
            status: Status::Pending,
            requested_by: "theo".into(),
            access: Some(loomfox_core::approval::AccessRequest {
                kind: loomfox_core::approval::AccessKind::Command,
                fox: "theo".into(),
                target: "gh pr view 3 && loomfox task show 2".into(),
                hash: "h".into(),
                cwd_usual: true,
                always: !programs.is_empty(),
                programs: programs.iter().map(|program| program.to_string()).collect(),
                ..Default::default()
            }),
            ..model.clone()
        };
        let label = crate::shell::templates::companies::always_label;
        assert_eq!(label(&request(910, &["gh", "loomfox"])).as_deref(), Some("Always allow gh and loomfox"));
        assert_eq!(label(&request(912, &["gh", "jq", "loomfox"])).as_deref(), Some("Always allow gh, jq and loomfox"));
        assert_eq!(label(&request(911, &[])), None);
    }

    #[test]
    fn a_start_step_and_a_held_message_read_in_plain_words() {
        let (root, _) = company();
        let company = load(root.path());
        let ask = |n: u32| plain_ask(&company, company.home.approvals.iter().find(|item| item.n == n).unwrap());
        assert_eq!(ask(5), "Let Theo start “Reproduce the issue 5”");
        assert_eq!(ask(7), "Let Reed message Theo");
        let needs = crate::shell::templates::companies::needs(&company, NOW * 2);
        let list = rows(&company, &needs, NOW * 2, &parts);
        let held = list.iter().find(|row| row.id == ItemId::Approval(7)).unwrap();
        assert!(!held.ask.contains("dispatch"));
        assert_eq!(held.quote.as_ref().map(|(_, text)| text.as_str()), Some("Task 1: your issue is biome#7814"), "the raw text is kept for the preview");
    }

    #[test]
    fn history_holds_what_was_decided_and_what_was_read() {
        let (root, co) = company();
        let company = load(root.path());
        assert!(history(&company).iter().all(|(_, past)| matches!(past, Past::Decided(item) if item.n == 8)));
        // Mark read persists: the reply is gone from Open and listed in History after a reload.
        let reply = company.home.mail.iter().find(|mail| mail.id == REPLY).unwrap();
        loomfox_core::mail::mark_read(reply).unwrap();
        let company = load(root.path());
        let needs = crate::shell::templates::companies::needs(&company, NOW * 2);
        assert!(!needs.iter().any(|need| matches!(need, Need::Mail(mail) if mail.id == REPLY)));
        assert!(history(&company).iter().any(|(_, past)| matches!(past, Past::Read(mail) if mail.id == REPLY)));
        assert!(co.join("mail/god/cur").read_dir().unwrap().count() == 1);
    }

    #[test]
    fn keys_map_as_the_footer_says() {
        let key = |text: &'static str, typing, composing| key_for(&gpui::Keystroke::parse(text).unwrap(), typing, composing);
        assert_eq!(key("j", false, false), Some(NyKey::Next));
        assert_eq!(key("k", false, false), Some(NyKey::Prev));
        assert_eq!(key("enter", false, false), Some(NyKey::OpenPage));
        assert_eq!(key("cmd-enter", false, false), Some(NyKey::Main));
        assert_eq!(key("e", false, false), Some(NyKey::MarkRead));
        assert_eq!(key("2", false, false), Some(NyKey::Pick(1)));
        // Typing: letters are letters, ↵ and ⌘↵ send, ⇧↵ breaks the line.
        assert_eq!(key("j", true, false), None);
        assert_eq!(key("e", true, false), None);
        assert_eq!(key("enter", true, false), Some(NyKey::Main));
        assert_eq!(key("shift-enter", true, false), None);
        // An IME composing owns every key.
        assert_eq!(key("enter", true, true), None);
        assert_eq!(key("cmd-enter", true, true), None);
    }

    #[test]
    fn a_narrow_window_has_no_preview() {
        assert!(shows_preview(1440.0));
        assert!(shows_preview(PREVIEW_MIN_WIDTH));
        assert!(!shows_preview(1040.0));
    }

    #[test]
    fn the_selection_follows_the_item_and_falls_to_its_place_when_it_goes() {
        let (root, _) = company();
        let company = load(root.path());
        let needs = crate::shell::templates::companies::needs(&company, NOW * 2);
        let list = rows(&company, &needs, NOW * 2, &parts);
        assert_eq!(resolve(&list, Some(&ItemId::Approval(6)), 0), Some(2));
        assert_eq!(resolve(&list, Some(&ItemId::Approval(99)), 3), Some(3));
        assert_eq!(resolve(&list, None, 99), Some(list.len() - 1));
        assert_eq!(resolve(&[], None, 0), None);
    }

    /// What a press decides: the approval of the row seen selected, and nothing while the
    /// guard after the last decision runs (the selection has moved on to a row not yet seen).
    fn pressed(list: &[Row], selected: &ItemId, at: usize, guard: &crate::shell::pages::approval_detail::DecideGuard, now: u64) -> Option<u32> {
        if !guard.ready(now) {
            return None;
        }
        let row = &list[resolve(list, Some(selected), at)?];
        match row.primary.act {
            Act::Decide(n, _) => Some(n),
            _ => None,
        }
    }

    #[test]
    fn a_decision_lands_on_the_row_seen_and_a_quick_second_press_is_dropped() {
        use crate::shell::pages::approval_detail::{DECIDE_GUARD_MS, DecideGuard};
        let (root, co) = company();
        let list = |company: &CompanyView| rows(company, &crate::shell::templates::companies::needs(company, NOW * 2), NOW * 2, &parts);
        let before = list(&load(root.path()));
        // Approval 5 is selected: the press decides 5, never the row under it.
        let at = resolve(&before, Some(&ItemId::Approval(5)), 0).unwrap();
        let next = before[at + 1].id.clone();
        let mut guard = DecideGuard::default();
        let t0 = 10_000;
        assert_eq!(pressed(&before, &ItemId::Approval(5), at, &guard, t0), Some(5));
        assert!(guard.begin(&co, 5, t0));
        // A repeat while it is in flight is dropped.
        assert!(!guard.begin(&co, 5, t0 + 5));
        assert!(guard.busy(&co, 5));
        let item = loomfox_core::approval::get(&co, "5").unwrap();
        loomfox_core::approval::decide(&co, &item, Status::Approved, None, None).unwrap();
        guard.finish(&co, 5, t0 + 40);
        assert!(!guard.busy(&co, 5));
        // The row has gone and the selection falls to the one that took its place.
        let after = list(&load(root.path()));
        assert!(after.iter().all(|row| row.id != ItemId::Approval(5)));
        assert_eq!(after[resolve(&after, Some(&ItemId::Approval(5)), at).unwrap()].id, next);
        // A second press right after decides nothing: it was meant for 5.
        assert_eq!(pressed(&after, &ItemId::Approval(5), at, &guard, t0 + 100), None);
        assert_eq!(pressed(&after, &ItemId::Approval(5), at, &guard, t0 + 40 + DECIDE_GUARD_MS - 1), None);
        // Once the guard has run out the press is deliberate: the row now shown.
        let shown = match next {
            ItemId::Approval(n) => Some(n),
            _ => None,
        };
        assert_eq!(pressed(&after, &ItemId::Approval(5), at, &guard, t0 + 40 + DECIDE_GUARD_MS), shown);
    }

    #[test]
    fn an_answer_is_the_option_then_the_note() {
        let options = vec!["biome#7814".to_string(), "biome#7802".to_string()];
        assert_eq!(answer_text(&options, Some(0), " Keep it short. "), "biome#7814\nKeep it short.");
        assert_eq!(answer_text(&options, Some(1), ""), "biome#7802");
        assert_eq!(answer_text(&options, None, "Your call"), "Your call");
        assert_eq!(answer_text(&options, None, ""), "");
    }

    const MV: &str = "0123456789abcdef0123456789abcdef";
    const MV2: &str = "fedcba9876543210fedcba9876543210";

    /// A move of task `id` ("Ship it", Mira's) from the command line, as `loomfox` writes it.
    fn cli_move(id: &str, mv: &str, verb: &str, from: &str) -> loomfox_core::activity::Event {
        loomfox_core::activity::Event {
            ts: loomfox_core::time::now(),
            by: GOD.into(),
            verb: verb.into(),
            task: Some(id.into()),
            title: Some("Ship it".into()),
            fox: Some("mira".into()),
            detail: Some(loomfox_core::activity::TERMINAL.into()),
            mv: Some(mv.into()),
            from: Some(from.into()),
            ..Default::default()
        }
    }

    /// A company with Mira (named `mira_name`) and her task OPN-1 "Ship it" in a folder
    /// project, and the moves `lines` makes of it from the command line: (dir, root, company).
    fn terminal_root_with(mira_name: &str, lines: &dyn Fn(&str) -> Vec<loomfox_core::activity::Event>) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        // Kept moves go to the app's state folder: the test's own.
        loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let root = dir.path().join("loomfox");
        let co = root.join("globes/demo/companies/opn");
        let folder = co.join("projects/forge");
        std::fs::create_dir_all(&folder).unwrap();
        write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n");
        write(co.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n");
        write(co.join("foxes/mira/fox.toml"), &format!("name = \"{mira_name}\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n"));
        write(folder.join("project.toml"), "name = \"forge\"\nkind = \"folder\"\n");
        let project = loomfox_core::Project::open(folder);
        let made = loomfox_core::task::create(&project, &loomfox_core::task::NewTask { title: "Ship it".into(), fox: Some("mira".into()), ..Default::default() }).unwrap();
        for event in lines(made.id.as_deref().unwrap()) {
            loomfox_core::activity::append(&co, &event);
        }
        (dir, root, co)
    }

    /// One move of OPN-1 to Done, waiting.
    fn terminal_root() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let made = terminal_root_with("Mira", &|id| vec![cli_move(id, MV, loomfox_core::activity::verb::DONE, "todo")]);
        assert_eq!(waiting(&made.2), 1, "asked about");
        made
    }

    fn waiting(co: &std::path::Path) -> usize {
        loomfox_core::activity::pending_terminal(co, loomfox_core::time::now_secs()).len()
    }

    /// The app on Needs you, `width` wide.
    fn open_inbox(cx: &mut gpui::TestAppContext, root: std::path::PathBuf, width: f32) -> (gpui::Entity<Shell>, &mut gpui::VisualTestContext) {
        // The press guard's clock stands still until a test moves it ([`settle`]).
        crate::shell::pages::approval_detail::test_clock::freeze();
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        cx.simulate_resize(gpui::size(px(width), px(900.0)));
        shell.update_in(cx, |shell, window, cx| {
            shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
            shell.go(Page::Inbox, cx);
        });
        cx.run_until_parked();
        (shell, cx)
    }

    fn click(cx: &mut gpui::VisualTestContext, name: &'static str) {
        let bounds = cx.debug_bounds(name).unwrap_or_else(|| panic!("{name} is drawn"));
        cx.simulate_click(bounds.center(), gpui::Modifiers::default());
        cx.run_until_parked();
    }

    /// Past the settle delay.
    /// The press guard runs out: its clock moves on exactly the guard, however long the test took.
    fn settle() {
        crate::shell::pages::approval_detail::test_clock::advance(crate::shell::pages::approval_detail::DECIDE_GUARD_MS);
    }

    fn terminal_rows(shell: &gpui::Entity<Shell>, cx: &mut gpui::VisualTestContext) -> Vec<Row> {
        shell.read_with(cx, |shell, cx| shell.ny_rows(cx)).into_iter().filter(|row| row.terminal.is_some()).collect()
    }

    /// The row's button and ⌘↵ only open the move; Yes is in the wide detail alone, under the
    /// move drawn in full as plain text, with its bot from the task's record.
    #[gpui::test]
    fn only_the_detail_beside_the_move_can_say_yes(cx: &mut gpui::TestAppContext) {
        let (_dir, root, co) = terminal_root();
        let (shell, cx) = open_inbox(cx, root, 1440.0);
        assert!(cx.debug_bounds("ny-secondary-0").is_none(), "no Not me on the row");
        click(cx, "ny-primary-0");
        assert_eq!(waiting(&co), 1, "Open answers nothing");
        assert_eq!(shell.read_with(cx, |shell, _| shell.co.ny.selected.clone()), Some(ItemId::Terminal(MV.into())));
        settle();
        shell.update_in(cx, |shell, window, cx| shell.ny_run_key(NyKey::Main, window, cx));
        cx.run_until_parked();
        assert_eq!(waiting(&co), 1, "⌘↵ answers nothing");
        let rows = terminal_rows(&shell, cx);
        assert!(rows[0].body.is_empty(), "no Markdown built from what a bot can write");
        assert_eq!(rows[0].ask, "OPN-1 moved to Done from Terminal. Was this you?");
        assert!(rows[0].detail.starts_with("OPN-1 Ship it: To do → Done, ") && rows[0].detail.ends_with(" · Mira"), "{}", rows[0].detail);
        assert!(cx.debug_bounds("ny-pv-move").is_some(), "the move in full");
        assert!(cx.debug_bounds("ny-pv-terminal-no").is_some());
        settle();
        click(cx, "ny-pv-terminal-yes");
        assert_eq!(waiting(&co), 0);
        assert!(loomfox_core::activity::recent(&co, 1).remove(0).yours, "kept as yours");
    }

    /// Two moves are two items, each with its own Yes and Not me: no answer covers a move
    /// that isn't on screen.
    #[gpui::test]
    fn each_move_is_its_own_item(cx: &mut gpui::TestAppContext) {
        let (_dir, root, co) = terminal_root_with("Mira", &|id| {
            vec![cli_move(id, MV, loomfox_core::activity::verb::REVIEW, "todo"), cli_move(id, MV2, loomfox_core::activity::verb::DONE, "review")]
        });
        let (shell, cx) = open_inbox(cx, root, 1440.0);
        let rows = terminal_rows(&shell, cx);
        let ids: Vec<ItemId> = rows.iter().map(|row| row.id.clone()).collect();
        assert_eq!(ids, [ItemId::Terminal(MV.into()), ItemId::Terminal(MV2.into())]);
        for row in &rows {
            let shown = &row.terminal.as_ref().unwrap().shown.event;
            let only = |act: &Act| matches!(act, Act::Do(NeedAction::ConfirmTerminal(event) | NeedAction::DeclineTerminal(event)) if event == shown);
            let answer = row.terminal.as_ref().unwrap();
            assert!(only(&answer.yes.act) && only(&answer.no.act), "its own move only");
        }
        shell.update_in(cx, |shell, _, cx| shell.ny_open_terminal(MV.into(), cx));
        settle();
        click(cx, "ny-pv-terminal-yes");
        assert_eq!(loomfox_core::activity::pending_terminal(&co, loomfox_core::time::now_secs()).iter().filter_map(|event| event.mv.clone()).collect::<Vec<_>>(), [MV2.to_string()]);
    }

    /// Yes waits the settle delay after the move is selected, and again when its line changes
    /// under it.
    #[gpui::test]
    fn yes_waits_until_the_move_has_stood_still(cx: &mut gpui::TestAppContext) {
        let (_dir, root, co) = terminal_root();
        let (shell, cx) = open_inbox(cx, root, 1440.0);
        shell.update_in(cx, |shell, _, cx| shell.ny_open_terminal(MV.into(), cx));
        cx.run_until_parked();
        click(cx, "ny-pv-terminal-yes");
        assert_eq!(waiting(&co), 1, "too soon after it was selected");
        // The line is rewritten in place (same move id, a new time): the delay starts again.
        settle();
        let file = co.join("activity.jsonl");
        let text = std::fs::read_to_string(&file).unwrap();
        let line = text.lines().find(|line| line.contains(MV)).unwrap().to_string();
        let mut event: loomfox_core::activity::Event = serde_json::from_str(&line).unwrap();
        event.ts = loomfox_core::time::rfc3339(std::time::SystemTime::now() - std::time::Duration::from_secs(120));
        std::fs::write(&file, text.replace(&line, &serde_json::to_string(&event).unwrap())).unwrap();
        shell.update(cx, |shell, cx| shell.reload(cx));
        cx.run_until_parked();
        click(cx, "ny-pv-terminal-yes");
        assert_eq!(waiting(&co), 1, "too soon after it changed");
        // One millisecond short of the delay still waits; the delay itself answers.
        crate::shell::pages::approval_detail::test_clock::advance(crate::shell::pages::approval_detail::DECIDE_GUARD_MS - 1);
        click(cx, "ny-pv-terminal-yes");
        assert_eq!(waiting(&co), 1, "a millisecond short of the delay");
        crate::shell::pages::approval_detail::test_clock::advance(1);
        click(cx, "ny-pv-terminal-yes");
        assert_eq!(waiting(&co), 0);
    }

    /// An ask from the command line (a budget for Mira) is one item: shown in full, done only by
    /// Yes, do it on its detail, as it was shown, once. Changed under the card, the yes waits
    /// the delay again and then does what it now shows, never what it showed before.
    #[gpui::test]
    fn an_ask_is_done_only_by_its_yes_as_shown(cx: &mut gpui::TestAppContext) {
        let (_dir, root, co) = terminal_root_with("Mira", &|_| Vec::new());
        let budget = || loomfox_core::Company::open(&co).unwrap().foxes().into_iter().find(|fox| fox.id == "mira").and_then(|fox| fox.budget).map(|budget| budget.limit);
        let asked = loomfox_core::activity::ask_from_terminal(&co, loomfox_core::activity::TerminalAct::Budget { fox: "mira".into(), cents: 2_000 }).unwrap();
        let mv = asked.mv.clone().unwrap();
        let (shell, cx) = open_inbox(cx, root, 1440.0);
        let rows = terminal_rows(&shell, cx);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].ask, "Set Mira's monthly budget to $20.00?");
        let words = rows[0].terminal.as_ref().unwrap().shown.ask.clone().unwrap();
        assert_eq!(words.facts, ["no budget → $20.00"]);
        click(cx, "ny-primary-0");
        assert!(cx.debug_bounds("ny-pv-ask").is_some(), "the ask in full");
        assert_eq!(budget(), None, "Open does nothing");
        // Changed under the card: the yes waits again, then sets what is shown now.
        settle();
        loomfox_core::fox::set_monthly_budget(&co, "mira", 7.0).unwrap();
        shell.update(cx, |shell, cx| shell.reload(cx));
        cx.run_until_parked();
        click(cx, "ny-pv-terminal-yes");
        assert_eq!(budget(), Some(700), "too soon after it changed");
        assert_eq!(terminal_rows(&shell, cx)[0].terminal.as_ref().unwrap().shown.ask.as_ref().unwrap().facts, ["$7.00 → $20.00"]);
        settle();
        click(cx, "ny-pv-terminal-yes");
        assert_eq!(budget(), Some(2_000));
        assert!(terminal_rows(&shell, cx).is_empty());
        assert!(loomfox_core::activity::pending_terminal(&co, loomfox_core::time::now_secs()).iter().all(|event| event.mv.as_deref() != Some(mv.as_str())));
    }

    /// A narrow window has no detail: the move can be opened, never answered.
    #[gpui::test]
    fn a_narrow_window_only_opens_the_moves(cx: &mut gpui::TestAppContext) {
        let (_dir, root, co) = terminal_root();
        let (_shell, cx) = open_inbox(cx, root, 900.0);
        assert!(cx.debug_bounds("ny-pv-terminal-yes").is_none());
        assert!(cx.debug_bounds("ny-secondary-0").is_none());
        click(cx, "ny-primary-0");
        assert_eq!(waiting(&co), 1, "Open answers nothing");
        assert!(cx.debug_bounds("ny-pv-terminal-yes").is_none());
    }

    /// Everywhere else the item shows (Home, the bell, banners, the fox menu) it gets
    /// `need_parts`'s action, and that only opens Needs you. Yes and Not me are built in
    /// `terminal_row` only.
    #[gpui::test]
    fn home_and_notices_only_open_the_moves(cx: &mut gpui::TestAppContext) {
        let (_dir, root, co) = terminal_root();
        let (shell, cx) = open_inbox(cx, root, 1440.0);
        settle();
        shell.update_in(cx, |shell, window, cx| {
            shell.go(Page::Home, cx);
            let now = loomfox_core::time::now_secs();
            let company = shell.current_company().unwrap();
            let needs = crate::shell::templates::companies::needs(company, now);
            let need = needs.iter().find(|need| matches!(need, Need::Terminal(_))).expect("asked about");
            let parts = shell.need_parts(company, need, now);
            assert!(matches!(&parts.act, NeedAction::OpenTerminal(mv) if mv == MV));
            assert_eq!(parts.action.as_ref(), t!("needs.open").as_ref());
            shell.need_action(parts.act, window, cx);
        });
        cx.run_until_parked();
        assert_eq!(waiting(&co), 1);
        assert_eq!(shell.read_with(cx, |shell, _| (shell.co.page.clone(), shell.co.ny.selected.clone())), (Page::Inbox, Some(ItemId::Terminal(MV.into()))));
        let rows = terminal_rows(&shell, cx);
        let answers = |act: &Act| matches!(act, Act::Do(NeedAction::ConfirmTerminal(_) | NeedAction::DeclineTerminal(_)));
        assert!(!answers(&rows[0].primary.act) && rows[0].secondary.as_ref().is_none_or(|btn| !answers(&btn.act)));
        assert!(!matches!(rows[0].open, NeedAction::ConfirmTerminal(_) | NeedAction::DeclineTerminal(_)));
    }

    /// What is shown comes from the records and through the shared escape: a bot's name that
    /// hides characters shows them, one with bidi controls is said as unverified (`fox_name`);
    /// a task whose own title hides them isn't asked about.
    #[test]
    fn what_a_move_shows_prints_as_itself() {
        let (_dir, root, _) = terminal_root_with("Mi\u{200b}ra", &|id| vec![cli_move(id, MV, loomfox_core::activity::verb::DONE, "todo")]);
        let company = load(&root);
        let event = company.home.terminal_moves.first().expect("asked about").clone();
        let shown = TerminalMove::of(&company, &event).unwrap();
        assert_eq!(shown.bot.as_ref().map(|(name, _)| name.as_str()), Some("Mi\\u{200b}ra"));
        let (_dir, root, _) = terminal_root_with("Mi\u{200b}ra\u{202e}", &|id| vec![cli_move(id, MV, loomfox_core::activity::verb::DONE, "todo")]);
        let company = load(&root);
        let event = company.home.terminal_moves.first().expect("asked about").clone();
        let shown = TerminalMove::of(&company, &event).unwrap();
        assert_eq!(shown.bot.as_ref().map(|(name, _)| name.as_str()), Some(loomfox_core::channel::UNVERIFIED_NAME));
        assert_eq!((shown.id.as_str(), shown.title.as_str(), shown.moved.as_str()), ("OPN-1", "Ship it", "To do → Done"));
        // The line says another bot than the task's record: not asked about.
        let (_dir, root, co) = terminal_root_with("Mira", &|id| vec![loomfox_core::activity::Event { fox: Some("reed".into()), ..cli_move(id, MV, loomfox_core::activity::verb::DONE, "todo") }]);
        assert_eq!(waiting(&co), 0);
        assert!(load(&root).home.terminal_moves.is_empty());
        for hidden in ["\u{202e}", "\u{200b}", "\u{2028}"] {
            let (_dir, root, co) = terminal_root_with("Mira", &|id| vec![cli_move(id, MV, loomfox_core::activity::verb::DONE, "todo")]);
            let folder = co.join("projects/forge");
            let project = loomfox_core::Project::open(folder);
            let task = loomfox_core::task::list(&project, &[], &|id: &str| id.to_string()).remove(0);
            let title = format!("Ship{hidden} it");
            loomfox_core::task::edit(&project, &task, Some(&title), None, None, GOD).unwrap();
            loomfox_core::activity::append(&co, &loomfox_core::activity::Event { title: Some(title), ..cli_move("OPN-1", MV2, loomfox_core::activity::verb::DONE, "todo") });
            assert_eq!(waiting(&co), 0, "{hidden:?}");
            assert!(load(&root).home.terminal_moves.is_empty());
        }
    }
}
